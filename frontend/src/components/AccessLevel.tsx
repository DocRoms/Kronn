// KT-2103 — the one "Accès" setting: the level of a scope, where it comes
// from, and each agent's level in force with its own exception. A raise asks
// for a confirmation, and for the authenticator code when one is enrolled.
import { useEffect, useRef, useState } from 'react';
import { trust as trustApi, trustAgents, type TrustAgentScope } from '../lib/api';
import { AGENT_LABELS } from '../lib/constants';
import { agentLevelText, agentOrigin, fullOnly } from '../lib/accessRows';
import { useT } from '../lib/I18nContext';
import { useLockExpiry } from '../hooks/useLockExpiry';
import {
  ACCESS_LEVELS, ACCESS_RANK, accessLevelTone, useAccessLevel, type AccessTarget,
} from '../hooks/useAccessLevel';
import { useAccessRaise, type AccessWrite } from '../hooks/useAccessRaise';
import type { ToastFn } from '../hooks/useToast';
import type {
  AgentAccessView, AgentType, NeverCovered, TrustLevel, TrustOverview, TrustScope,
} from '../types/generated';
import { TRUST_PROOF_SECTION, TrustSectionLink } from './TrustLevel';
import { ConfirmDialog } from './ui/ConfirmDialog';
import { Field } from './ui/Field';
import { Menu, type MenuItem } from './ui/Menu';
import { Notice } from './ui/Notice';
import { Select, type SelectOption } from './ui/Select';
import { StatusBadge } from './ui/StatusBadge';
import './AccessLevel.css';

type T = (key: string, ...args: (string | number)[]) => string;

const INHERIT = 'inherit';

const levelName = (t: T, level: TrustLevel) => t(`trust.level.${level}`);
const agentName = (agent: AgentType) => AGENT_LABELS[agent] ?? agent;

function sourceName(t: T, source: TrustScope) {
  if (source === 'room') return t('access.source.room');
  return source === 'workflow' ? t('access.source.workflow') : t('access.source.instance');
}

/** Where the scope's level comes from: its own setting, or a wider one. */
/** Where a room's or a workflow's level comes from. The default access has no
 *  origin to name: it is the level the others inherit (KT-2335). */
function scopeOrigin(t: T, scope: AccessTarget['scope'], inherited: boolean, source: TrustScope) {
  if (scope === 'instance') return null;
  if (inherited) {
    return source === 'workflow' ? t('access.origin.inherited.workflow') : t('access.origin.inherited.instance');
  }
  return scope === 'room' ? t('access.origin.own.room') : t('access.origin.own.workflow');
}

function resetLabel(t: T, scope: AccessTarget['scope']) {
  if (scope === 'room') return t('access.agent.reset.room');
  return scope === 'workflow' ? t('access.agent.reset.workflow') : t('access.agent.reset.instance');
}

/** The sentence naming the missing vault protection, or null when it holds. */
function vaultGap(t: T, { sandbox, proof }: TrustOverview, compact = false) {
  if (!sandbox || sandbox.protected) return null;
  if (!sandbox.protect_vault) return compact ? t('trust.control.vaultOff') : t('trust.panel.vaultOff');
  if (proof.in_docker && !sandbox.available) {
    return compact ? t('trust.control.containerUnavailable') : t('trust.vault.containerUnavailable');
  }
  return compact ? t('trust.control.vaultUnavailable') : t('trust.panel.vaultUnavailable', sandbox.reason ?? '');
}

/** What stays reachable to what a level approves (it is the owner's machine). */
const REACHABLE = [
  'projectDatabases', 'network', 'kronnApi', 'otherRepositories', 'cliCredentials',
] as const;
/** What the OS sandbox closes to every command a level approves (KT-2295: the
 *  container and VM runtimes too, unless a project reopens Docker). */
const CLOSED = ['kronnData', 'runtimes'] as const;
/** What no level approves only while the sandbox closes Kronn's data: its
 *  secrets, and the authenticator seed a code is made from. */
const SANDBOX_BOUND: readonly NeverCovered[] = ['credentials', 'trust_settings'];

/** One list of the raise confirmation, folded under its title. */
function RaiseLimit({ id, title, items }: { id: string; title: string; items: { key: string; text: string }[] }) {
  return (
    <details className="access-raise-limit" data-testid={`access-raise-${id}`}>
      <summary>{title}</summary>
      <ul>
        {items.map(item => <li key={item.key} data-item={item.key}>{item.text}</li>)}
      </ul>
    </details>
  );
}

const agentScope = (target: AccessTarget): TrustAgentScope =>
  target.scope === 'instance' ? { scope: 'instance' } : { scope: target.scope, id: target.id };

/** One agent: its level in force, where it comes from, and its menu. */
function AgentAccess({
  row, scope, busy, onSet, onReset, t,
}: {
  row: AgentAccessView;
  scope: AccessTarget['scope'];
  busy: boolean;
  onSet: (level: TrustLevel) => void;
  onReset: () => void;
  t: T;
}) {
  // An exception of this very scope is the only one this control can change back.
  const ownException = row.exception && row.source === scope;
  // `row.level` is what launches get, not what a stored row says: choosing the
  // level shown is still a write the server judges (a pin, or nothing).
  const items: MenuItem[] = ACCESS_LEVELS.map(level => ({
    id: level,
    label: t('access.agent.setLevel', levelName(t, level)),
    disabled: busy,
    onSelect: () => onSet(level),
  }));
  if (ownException) {
    items.push({ id: 'reset', label: resetLabel(t, scope), disabled: busy, onSelect: onReset });
  }
  return (
    <li className="access-agent" data-testid={`access-agent-${row.agent}`} data-exception={row.exception}>
      <span className="access-agent-name">{agentName(row.agent)}</span>
      <span className="access-agent-level">
        <StatusBadge tone={accessLevelTone(row.level)}>
          {agentLevelText(t, row)}
        </StatusBadge>
      </span>
      <span className="access-agent-origin" data-testid={`access-agent-origin-${row.agent}`}>{agentOrigin(t, row)}</span>
      <span className="access-agent-menu">
        <Menu
          label={t('access.agent.menu', agentName(row.agent))}
          items={items}
          size="sm"
          triggerTestId={`access-agent-menu-${row.agent}`}
        />
      </span>
      {fullOnly(row) && (
        <span className="access-agent-note" data-testid={`access-agent-full-only-${row.agent}`}>
          {t('access.agent.fullOnly', agentName(row.agent))}
        </span>
      )}
    </li>
  );
}

/** The raise confirmation: what the level changes and its risk, what stays
 *  reachable, what the OS sandbox keeps closed, what no level approves, the
 *  vault it leaves open, and the authenticator code when one is enrolled (a
 *  link to enrol one otherwise). A reset names no level: the server measured
 *  that it raises an agent. */
export function AccessRaiseDialog({
  raise, overview, proof, proofError, failure, onProof, onConfirm, onCancel,
}: {
  raise: AccessWrite;
  overview: TrustOverview;
  proof: string;
  proofError: string | null;
  /** A refusal shown in the dialog, when no toast carries it. */
  failure?: string | null;
  onProof: (value: string) => void;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const { t } = useT();
  const { level, agent } = raise;
  const gap = vaultGap(t, overview);
  const enrolled = overview.proof.enrolled;
  const lockedFor = overview.proof.locked_for_secs;
  // The code is what the owner types: its field takes the focus, and takes it
  // back after a refused code.
  const proofRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!proofError && !failure) return;
    proofRef.current?.focus();
    proofRef.current?.select();
  }, [proofError, failure]);
  const effects = level ? overview.effects.filter(effect => ACCESS_RANK[effect.from_level] <= ACCESS_RANK[level]) : [];
  let title: string;
  if (level) {
    title = agent ? t('access.raise.agentTitle', levelName(t, level), agentName(agent)) : t('trust.panel.title', levelName(t, level));
  } else {
    title = agent ? t('access.raise.resetAgentTitle', agentName(agent)) : t('access.raise.resetTitle');
  }
  return (
    <ConfirmDialog
      open
      title={title}
      message={level ? t(`trust.panel.intro.${level}`) : t('access.raise.resetIntro')}
      confirmLabel={level ? t('trust.panel.confirm', levelName(t, level)) : t('access.raise.resetConfirm')}
      onConfirm={onConfirm}
      onCancel={onCancel}
      {...(enrolled && { initialFocus: proofRef })}
    >
      <div className="access-raise" data-testid="access-raise" data-level={level ?? 'reset'}>
        {level && (
          <>
            <ul className="access-raise-effects" data-testid="access-raise-effects">
              {effects.map(effect => (
                <li key={effect.approval} data-approval={effect.approval} data-enforced={effect.enforced}>
                  <span className="access-raise-effect">
                    {t(`trust.effect.${effect.approval}`)}
                    {!effect.enforced && <StatusBadge tone="neutral">{t('trust.notEnforced')}</StatusBadge>}
                  </span>
                  <span className="access-raise-risk">{t(`trust.risk.${effect.approval}`)}</span>
                </li>
              ))}
            </ul>
            {/* KT-2314: folded, so a 400 px dialog keeps the code field in view. */}
            <div className="access-raise-limits" data-testid="access-raise-limits">
              <RaiseLimit
                id="reachable"
                title={t('trust.panel.reachableTitle')}
                items={REACHABLE.map(key => ({ key, text: t(`trust.panel.reachable.${key}`) }))}
              />
              {/* Without the sandbox nothing is closed: the vault warning says what opens. */}
              {!gap && (
                <RaiseLimit
                  id="closed"
                  title={t('trust.panel.closedTitle')}
                  items={CLOSED.map(key => ({ key, text: t(`trust.panel.closed.${key}`) }))}
                />
              )}
              <RaiseLimit
                id="never"
                title={t('trust.panel.neverTitle')}
                items={overview.never_covered
                  .filter(kind => !gap || !SANDBOX_BOUND.includes(kind))
                  .map(kind => ({ key: kind, text: t(`trust.never.${kind}`) }))}
              />
            </div>
          </>
        )}
        {gap && (
          <Notice tone="warning" testId="access-raise-vault-gap">
            <p>{gap}</p>
            <p>{t('access.raise.unconfined')}</p>
          </Notice>
        )}
        {enrolled ? (
          <Field label={t('trust.panel.proofLabel')} error={proofError}>
            <input
              type="text"
              inputMode="text"
              autoComplete="one-time-code"
              spellCheck={false}
              ref={proofRef}
              value={proof}
              onChange={event => onProof(event.target.value)}
              onKeyDown={event => {
                if (event.key === 'Enter' && proof.trim() !== '') {
                  event.preventDefault();
                  onConfirm();
                }
              }}
              data-testid="access-proof-input"
            />
          </Field>
        ) : (
          <p className="access-raise-note" data-testid="access-no-authenticator">
            {t('access.raise.noAuthenticator')}{' '}
            <TrustSectionLink section={TRUST_PROOF_SECTION} onFollow={onCancel} data-testid="access-raise-enrol-link">
              {t('trust.panel.proofEnrolLink')}
            </TrustSectionLink>
          </p>
        )}
        {failure && <Notice tone="danger">{failure}</Notice>}
        {enrolled && lockedFor > 0 && (
          <Notice tone="danger">{t('trust.panel.proofLocked', String(lockedFor))}</Notice>
        )}
      </div>
    </ConfirmDialog>
  );
}

/** Choose Standard, Confiance or Accès complet for a room, a workflow or the
 *  instance, and an exception per agent. Every write is sent as asked; the
 *  server judges what raises a level, and only then does the confirmation
 *  open, with the authenticator code when one is enrolled. */
export function AccessLevelControl({ target, toast, showAgents = true }: {
  target: AccessTarget;
  toast?: ToastFn;
  /** The first-run wizard hides the per-agent list while no agent is installed. */
  showAgents?: boolean;
}) {
  const { t } = useT();
  const { view } = useAccessLevel(target);
  // Without a toast (the workflow wizard), a refusal is written in the control.
  const [failure, setFailure] = useState<string | null>(null);
  const report = (message: string) => {
    if (toast) toast(message, 'error');
    else setFailure(message);
  };
  const raise = useAccessRaise({ report, onDone: () => setFailure(null) });
  const { overview, reloadOverview, pending } = raise;
  useEffect(() => { reloadOverview(); }, [reloadOverview]);
  useLockExpiry(pending ? overview?.proof.locked_for_secs ?? 0 : 0, reloadOverview);

  const setLevel = (level: TrustLevel, agent: AgentType | null) => raise.submit({
    level,
    agent,
    send: gates => {
      const request = {
        level,
        acknowledged_risks: gates?.acknowledged_risks ?? false,
        acknowledged_vault_unprotected: gates?.acknowledged_vault_unprotected ?? false,
        ...(gates?.proof !== undefined && { proof: gates.proof }),
      };
      if (agent) return trustAgents.set(agentScope(target), agent, request);
      return target.scope === 'instance'
        ? trustApi.setInstance(request)
        : trustApi.set(target.scope, target.id, request);
    },
  });

  if (!view) return null;
  const { effective, setting } = view;
  const own = setting.level ?? null;
  const scoped = target.scope !== 'instance';
  const inherited = scoped && own === null;
  const options: SelectOption[] = [
    ...(scoped ? [{
      value: INHERIT,
      label: inherited
        ? t('access.inheritWith', levelName(t, effective.level), sourceName(t, effective.source))
        : t('access.inherit'),
    }] : []),
    ...ACCESS_LEVELS.map(level => ({ value: level, label: levelName(t, level) })),
  ];
  const onSelect = (value: string) => {
    if (value === INHERIT) {
      if (target.scope !== 'instance') {
        const { scope, id } = target;
        void raise.submit({ level: null, agent: null, send: gates => trustApi.clear(scope, id, gates) });
      }
      return;
    }
    void setLevel(value as TrustLevel, null);
  };
  const agents = view.agents ?? [];
  const busy = raise.busy;
  const origin = scopeOrigin(t, target.scope, inherited, effective.source);

  return (
    <div className="access-control" data-testid={`access-control-${target.scope}`}>
      <div className="access-control-row">
        <Select
          className="access-control-select"
          aria-label={t('access.title')}
          size="sm"
          value={own ?? (scoped ? INHERIT : effective.level)}
          options={options}
          disabled={busy}
          onChange={onSelect}
          data-testid="access-level-select"
        />
        <StatusBadge tone={accessLevelTone(effective.level)}>
          {t('access.inForce', levelName(t, effective.level))}
        </StatusBadge>
      </div>
      {origin && (
        <p className="access-control-origin" data-testid="access-origin" data-state={inherited ? 'inherited' : 'own'}>
          {origin}
        </p>
      )}
      {overview && !overview.sandbox.protected && (
        <Notice tone="warning">
          {vaultGap(t, overview, true)}
        </Notice>
      )}
      {failure && <Notice tone="danger">{failure}</Notice>}
      {showAgents && agents.length > 0 && (
        <div className="access-agents" data-testid="access-agents">
          <p className="access-agents-title">{t('access.agents.title')}</p>
          <p className="access-agents-hint">{t('access.agents.hint')}</p>
          {/* One grid for every row: name, level, origin, menu. */}
          <ul className="access-agents-list">
            {agents.map(row => (
              <AgentAccess
                key={row.agent}
                row={row}
                scope={target.scope}
                busy={busy}
                t={t}
                onSet={level => void setLevel(level, row.agent)}
                onReset={() => void raise.submit({
                  level: null,
                  agent: row.agent,
                  send: gates => trustAgents.clear(agentScope(target), row.agent, gates),
                })}
              />
            ))}
          </ul>
        </div>
      )}
      {pending && overview && (
        <AccessRaiseDialog
          raise={pending}
          overview={overview}
          proof={raise.proof}
          proofError={raise.proofError}
          failure={failure}
          onProof={raise.setProof}
          onConfirm={() => void raise.confirm()}
          onCancel={raise.cancel}
        />
      )}
    </div>
  );
}

/** A new room has an id before its first dispatch. The same confirmation
 * and authenticator as the header apply here, including on an increase
 * relative to an agent exception. A failed downgrade must never launch. */
export function NewRoomAccessGate({ id, level, onReady, onStop }: {
  id: string;
  level: TrustLevel;
  onReady: () => void;
  onStop: (reason?: string) => void;
}) {
  const started = useRef(false);
  const raise = useAccessRaise({ report: onStop, onDone: onReady });
  const { pending, overview, reloadOverview, submit } = raise;
  useLockExpiry(pending ? overview?.proof.locked_for_secs ?? 0 : 0, reloadOverview);
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    void submit({
      level, agent: null,
      send: gates => trustApi.set('room', id, {
        level,
        acknowledged_risks: gates?.acknowledged_risks ?? false,
        acknowledged_vault_unprotected: gates?.acknowledged_vault_unprotected ?? false,
        ...(gates?.proof !== undefined && { proof: gates.proof }),
      }),
    });
  }, [id, level, submit]);
  if (!pending || !overview) return null;
  return (
    <AccessRaiseDialog
      raise={pending}
      overview={overview}
      proof={raise.proof}
      proofError={raise.proofError}
      onProof={raise.setProof}
      onConfirm={() => void raise.confirm()}
      onCancel={() => { if (!raise.busy) onStop(); }}
    />
  );
}
