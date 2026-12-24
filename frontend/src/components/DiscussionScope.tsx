// KT-1270, KT-2103 — what a room reaches besides its own project: the projects
// opened to it (Lecture or Modification), the grants from before (tasks only,
// every project, the general resources) as removable lines, the agents'
// requests, and the header chip that shows the access in force.
import { useCallback, useEffect, useState, type MouseEvent } from 'react';
import { Link, useInRouterContext } from 'react-router';
import { Globe2, Link2, ShieldCheck } from 'lucide-react';
import { discussions as discussionsApi } from '../lib/api';
import { userError } from '../lib/userError';
import { useT } from '../lib/I18nContext';
import { formatResourceDate } from '../lib/formatResourceDate';
import { scopeActorName } from '../lib/scopeNote';
import { AGENT_LABELS } from '../lib/constants';
import { ACCESS_LEVEL_ANCHOR, settingsSectionPath } from '../lib/routes';
import { ACCESS_LEVEL_CHANGED, ACCESS_RANK, accessLevelTone, useAccessLevel } from '../hooks/useAccessLevel';
import type { ToastFn } from '../hooks/useToast';
import type {
  AgentAccessView, DiscussionProjectGrant, DiscussionScope, DiscussionScopeRequest, LeftOutProject, Project, RoomAgentCodeAccess, ScopeAccess,
  TrustScopeView,
} from '../types/generated';
import { Button } from './ui/Button';
import { Notice } from './ui/Notice';
import { Select } from './ui/Select';
import { StatusBadge } from './ui/StatusBadge';
import './DiscussionScope.css';
import './AccessLevel.css';
import './ui/visuallyHidden.css';

const SCOPE_CHANGED = 'kronn:discussion-scope-changed';
const POLL_MS = 20_000;

/** What a human opens a project in: `code` writes in the project's repository. */
type OpenAccess = Extract<ScopeAccess, 'read' | 'code'>;

const isGeneral = (grant: DiscussionProjectGrant) => grant.source === 'general';

type T = (key: string, ...args: (string | number)[]) => string;

function announce(discussionId: string) {
  window.dispatchEvent(new CustomEvent(SCOPE_CHANGED, { detail: discussionId }));
}

/** The room's scope, refreshed on a timer (agents file requests at any time)
 *  and whenever this page changes it. */
function useDiscussionScope(discussionId: string) {
  // Keyed by room: switching rooms never shows the previous room's scope.
  const [loaded, setLoaded] = useState<{ id: string; scope: DiscussionScope | null } | null>(null);
  const refresh = useCallback(() => {
    // A failed read, even a synchronous one, shows nothing rather than breaking the header.
    Promise.resolve()
      .then(() => discussionsApi.scope(discussionId))
      .then(scope => setLoaded({ id: discussionId, scope: scope ?? null }))
      .catch(() => setLoaded({ id: discussionId, scope: null }));
  }, [discussionId]);
  const scope = loaded?.id === discussionId ? loaded.scope : null;
  useEffect(() => {
    refresh();
    const timer = window.setInterval(refresh, POLL_MS);
    const onChange = (event: Event) => {
      if ((event as CustomEvent<string>).detail === discussionId) refresh();
    };
    window.addEventListener(SCOPE_CHANGED, onChange);
    window.addEventListener(ACCESS_LEVEL_CHANGED, refresh);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener(SCOPE_CHANGED, onChange);
      window.removeEventListener(ACCESS_LEVEL_CHANGED, refresh);
    };
  }, [discussionId, refresh]);
  return { scope, refresh };
}

/** KT-1971 — what a Claude Code launch of the room leaves closed (its sandbox
 *  carries only so many), read for the current inputs only: `checking` until
 *  their own answer arrives, `failed` when it does not, `off` where nothing is
 *  read (`fingerprint` undefined). */
type LeftOut =
  | { state: 'off' }
  | { state: 'checking' }
  | { state: 'failed' }
  | { state: 'ready'; projects: LeftOutProject[] };

/** The room as it is when `project` is null, else with it granted at `access`.
 *  Read again when the grants change; an answer for older inputs is dropped. */
function useLeftOut(
  discussionId: string, fingerprint: string | undefined, project: string | null, access: ScopeAccess,
): LeftOut {
  const key = `${discussionId}\n${fingerprint ?? ''}\n${project ?? ''}\n${access}`;
  const [loaded, setLoaded] = useState<{ key: string; projects: LeftOutProject[] | null } | null>(null);
  useEffect(() => {
    if (fingerprint === undefined) return;
    let live = true;
    Promise.resolve()
      .then(() => discussionsApi.scopeLeftOut(discussionId, project ? { project_id: project, access } : null))
      .then(projects => { if (live) setLoaded({ key, projects: Array.isArray(projects) ? projects : [] }); })
      .catch(() => { if (live) setLoaded({ key, projects: null }); });
    return () => { live = false; };
  }, [discussionId, fingerprint, project, access, key]);
  if (fingerprint === undefined) return { state: 'off' };
  if (loaded?.key !== key) return { state: 'checking' };
  return loaded.projects ? { state: 'ready', projects: loaded.projects } : { state: 'failed' };
}

/** The first names, quoted, then how many more. */
const NAMED_LEFT_OUT = 6;

function useNameList() {
  const { t, tp, locale } = useT();
  return (list: string[]) => {
    const shown = list.slice(0, NAMED_LEFT_OUT).map(name => t('collection.confirm.itemName', name));
    if (list.length > shown.length) shown.push(tp('collection.confirm.more', list.length - shown.length));
    return new Intl.ListFormat(locale, { style: 'long', type: 'conjunction' }).format(shown);
  };
}

/** What a grant of project `own` would leave closed to Claude Code besides
 *  `already` (project ids: two projects may share a name), said before it is
 *  saved, `own` itself first; a check that failed says so instead of nothing. */
function LeftOutIfGranted({ preview, already, own, testId }: { preview: LeftOut; already: string[]; own: string; testId: string }) {
  const { t, tp } = useT();
  const names = useNameList();
  if (preview.state === 'failed') {
    return <Notice tone="warning" testId={testId}>{t('access.projects.leftOutUnchecked')}</Notice>;
  }
  if (preview.state !== 'ready') return null;
  const added = preview.projects.filter(project => !already.includes(project.project_id));
  const others = added.filter(project => project.project_id !== own);
  if (added.length === 0) return null;
  return (
    <Notice tone="warning" testId={testId}>
      {others.length < added.length && t('access.projects.leftOutIfOpenedSelf')}
      {others.length < added.length && others.length > 0 && ' '}
      {others.length > 0 && tp('access.projects.leftOutIfOpened', others.length, names(others.map(project => project.name)))}
    </Notice>
  );
}

function projectName(projects: Project[], id: string | null | undefined, fallback?: string | null) {
  if (!id) return fallback ?? '?';
  return projects.find(project => project.id === id)?.name ?? fallback ?? id;
}

function grantLabel(t: T, projects: Project[], grant: DiscussionProjectGrant) {
  if (isGeneral(grant)) return t('access.projects.general');
  if (grant.project_id === null) return t('access.projects.all');
  return projectName(projects, grant.project_id, grant.project_name);
}

function accessLabel(t: T, access: ScopeAccess) {
  if (access === 'code') return t('access.projects.write');
  return access === 'plan' ? t('access.projects.plan') : t('access.projects.read');
}

/** What the level lets the agent do, said before it is granted. */
function accessAllows(t: T, access: ScopeAccess) {
  if (access === 'code') return t('disc.scopeCodeAllows');
  return access === 'plan' ? t('disc.scopePlanAllows') : t('disc.scopeReadAllows');
}

function asks(t: T, access: ScopeAccess, project: string) {
  if (access === 'code') return t('access.requests.asks.code', project);
  return access === 'plan' ? t('access.requests.asks.plan', project) : t('access.requests.asks.read', project);
}

/** The agents an exception holds below the scope's own level. */
function agentsBelow(view: TrustScopeView): AgentAccessView[] {
  const room = ACCESS_RANK[view.effective.level];
  return (view.agents ?? []).filter(row => row.exception && ACCESS_RANK[row.level] < room);
}

/** Header chip: the level in force for the room, a wide reach (every project,
 *  the general resources) written out, and the requests waiting. One button,
 *  it opens the room's « Accès » panel. */
/** KT-2185 — the count of the access requests waiting, on the « Accès » rail entry. */
export function DiscussionAccessPendingBadge({ discussionId }: { discussionId: string }) {
  const { scope } = useDiscussionScope(discussionId);
  const pending = (scope?.requests ?? []).filter(request => request.status === 'pending').length;
  return pending > 0 ? <span data-testid="access-rail-pending">{pending}</span> : null;
}

export function DiscussionAccessChip({ discussionId, open = false, onOpen }: { discussionId: string; open?: boolean; onOpen?: () => void }) {
  const { t, tp } = useT();
  const { view } = useAccessLevel({ scope: 'room', id: discussionId });
  const { scope } = useDiscussionScope(discussionId);
  if (!view) return null;
  const level = view.effective.level;
  const pending = (scope?.requests ?? []).filter(request => request.status === 'pending').length;
  const wide = (scope?.grants ?? []).some(grant => grant.project_id === null);
  const levelText = t(`trust.level.${level}`);
  const below = agentsBelow(view).map(row => t('access.chip.agentBelow', AGENT_LABELS[row.agent] ?? row.agent, t(`trust.level.${row.level}`)));
  return (
    <button
      type="button"
      className="access-chip"
      title={below.length > 0 ? below.join('\n') : undefined}
      data-level={level}
      data-wide={wide}
      aria-expanded={open}
      onClick={onOpen}
      data-testid="access-chip"
    >
      <StatusBadge tone={wide ? 'danger' : accessLevelTone(level)} icon={<ShieldCheck />}>
        <span className="ui-visually-hidden">{t('access.chip.prefix')}</span>
        <span className="access-chip-text">{wide ? t('access.chip.labelWide', levelText) : levelText}</span>
        {below.length > 0 && (
          <span className="access-chip-text" data-testid="access-chip-below">
            {' · '}{below.length === 1 ? below[0] : tp('access.chip.agentsBelow', below.length)}
          </span>
        )}
      </StatusBadge>
      {pending > 0 && (
        <span className="access-chip-pending" data-testid="access-chip-pending">{tp('access.chip.pending', pending)}</span>
      )}
    </button>
  );
}

const edits = (access: RoomAgentCodeAccess) => access.edit === 'opened' || access.edit === 'unconfined';

/** Agent settings, where a native agent is enabled. A plain link outside the
 *  app's router (a test, an embed). */
function AgentSettingsLink({ children }: { children: string }) {
  const path = settingsSectionPath('settings-agent-config');
  return useInRouterContext()
    ? <Link className="disc-scope-agent-link" to={path}>{children}</Link>
    : <a className="disc-scope-agent-link" href={path}>{children}</a>;
}

function LevelLink({ children }: { children: string }) {
  const follow = (event: MouseEvent<HTMLAnchorElement>) => {
    const target = document.getElementById(ACCESS_LEVEL_ANCHOR);
    if (!target) return;
    event.preventDefault();
    target.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
    target.querySelector<HTMLElement>('button, select, input')?.focus({ preventScroll: true });
  };
  return <a className="disc-scope-agent-link" href={`#${ACCESS_LEVEL_ANCHOR}`} onClick={follow}>{children}</a>;
}

/** What a human changes so the agent edits: its level, or its activation. */
function AgentRemedy({ edit, label, t }: { edit: RoomAgentCodeAccess['edit']; label: string; t: T }) {
  if (edit === 'codex_sandbox' || edit === 'no_sandbox' || edit === 'full_level_required') {
    return <>{' '}<LevelLink>{t('access.projects.agents.openLevel')}</LevelLink></>;
  }
  if (edit === 'not_enabled') {
    return <>{' '}<AgentSettingsLink>{t('access.projects.agents.openSettings', label)}</AgentSettingsLink></>;
  }
  return null;
}

/** KT-2102 — what a project opened in Modification gives each agent of the
 *  room as it runs now: who edits it, and for the others why not. */
function CodeAccess({ access, t }: { access: RoomAgentCodeAccess[]; t: T }) {
  const { tp } = useT();
  if (access.length === 0) return null;
  const editors = access.filter(edits).length;
  return (
    <details className="disc-scope-agents" data-testid="disc-scope-agents" open={editors < access.length}>
      <summary>
        <StatusBadge tone={editors === 0 ? 'danger' : editors < access.length ? 'warning' : 'success'}>
          {editors === 0 ? t('access.projects.agents.none') : tp('access.projects.agents.some', editors, access.length)}
        </StatusBadge>
      </summary>
      <ul>
        {access.map(({ agent, edit }) => {
          const label = AGENT_LABELS[agent] ?? agent;
          return (
            <li key={agent} data-edit={edit} data-testid={`disc-scope-agent-${agent}`}>
              <span className="disc-scope-agent-dot" aria-hidden="true" />
              <span>
                <strong>{label}</strong>{' '}{t(`access.projects.agents.${edit}`)}
                <AgentRemedy edit={edit} label={label} t={t} />
              </span>
            </li>
          );
        })}
      </ul>
    </details>
  );
}

/** KT-2451 — a project opened in Lecture (or for its tasks) is still edited by
 *  an agent nothing holds: at Accès complet, or Codex under Docker. */
function ReadAccess({ access, t }: { access: RoomAgentCodeAccess[]; t: T }) {
  const writers = access.filter(each => each.read !== 'reads');
  if (writers.length === 0) return null;
  return (
    <div className="disc-scope-agents disc-scope-read-agents" data-testid="disc-scope-read-agents">
      <ul>
        {writers.map(({ agent, read }) => (
          <li key={agent} data-read={read}>
            <span className="disc-scope-agent-dot" aria-hidden="true" />
            <span>{t(`access.projects.readEdit.${read}`, AGENT_LABELS[agent] ?? agent)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function GrantLine({
  grant, projects, codeAccess, closedToClaude, busy, onRemove, t,
}: {
  grant: DiscussionProjectGrant;
  projects: Project[];
  codeAccess: RoomAgentCodeAccess[];
  /** KT-1971 — granted, but beyond what Claude Code's sandbox opens at once. */
  closedToClaude: boolean;
  busy: boolean;
  onRemove: () => void;
  t: T;
}) {
  const { locale } = useT();
  const name = grantLabel(t, projects, grant);
  const wide = grant.project_id === null;
  const code = grant.access === 'code' && !isGeneral(grant);
  return (
    <li className="disc-scope-row disc-scope-grant" data-all={wide} data-access={grant.access} data-testid={`disc-scope-grant-${grant.id}`}>
      <span className="disc-scope-row-main">
        {wide ? <Globe2 size={12} aria-hidden="true" /> : <Link2 size={12} aria-hidden="true" />}
        <strong>{name}</strong>
        <StatusBadge tone={grant.access === 'read' ? 'neutral' : 'warning'}>{accessLabel(t, grant.access)}</StatusBadge>
        {closedToClaude && (
          <StatusBadge tone="warning" title={t('access.projects.closedToClaudeHint')} data-testid={`disc-scope-closed-${grant.id}`}>
            {t('access.projects.closedToClaude')}
          </StatusBadge>
        )}
      </span>
      <span className="disc-scope-meta">
        {t('disc.scopeGrantedBy', scopeActorName(t, grant.granted_by), formatResourceDate(grant.granted_at, locale))}
      </span>
      <Button
        variant="ghost"
        size="sm"
        className="disc-scope-remove"
        disabled={busy}
        onClick={onRemove}
        aria-label={t('access.projects.removeNamed', name)}
      >
        {t('access.projects.remove')}
      </Button>
      {code && <CodeAccess access={codeAccess} t={t} />}
      {!code && !isGeneral(grant) && <ReadAccess access={codeAccess} t={t} />}
    </li>
  );
}

function RequestRow({
  request, projects, busy, lead, onDecide, t, discussionId, watched, leftOut,
}: {
  request: DiscussionScopeRequest;
  projects: Project[];
  busy: boolean;
  /** The first request waiting: its approval is the section's one solid action (KT-1899). */
  lead: boolean;
  onDecide: (access: ScopeAccess | null) => void;
  t: T;
  discussionId: string;
  /** The scope fingerprint when the room opens projects to a sandbox. */
  watched: string | undefined;
  /** The ids of the projects Claude Code already leaves closed. */
  leftOut: string[];
}) {
  // A name that matches no project is shown as the agent wrote it: only a decline is possible.
  const known = request.project_id !== null;
  // KT-1971 — approved as asked, what would stay closed; known before approving.
  const preview = useLeftOut(discussionId, known ? watched : undefined, request.project_id ?? null, request.access);
  const held = busy || preview.state === 'checking';
  const project = known
    ? projectName(projects, request.project_id, request.project_name)
    : `« ${request.requested_name} »`;
  return (
    <li className="disc-scope-row" data-pending="true">
      <span className="disc-scope-row-main">
        <strong>{request.requested_by}</strong>
        <span>{asks(t, request.access, project)}</span>
      </span>
      <span className="disc-scope-reason">{request.reason}</span>
      {known && <span className="disc-scope-reason" data-testid="disc-scope-allows">{accessAllows(t, request.access)}</span>}
      {!known && <span className="disc-scope-reason">{t('disc.scopeUnknownProject')}</span>}
      {known && <LeftOutIfGranted preview={preview} already={leftOut} own={request.project_id ?? ''} testId={`disc-scope-request-left-out-${request.id}`} />}
      <span className="disc-scope-actions">
        {known && request.access === 'code' && (
          <Button size="sm" variant={lead ? 'primary' : 'neutral'} disabled={held} onClick={() => onDecide('code')}>
            {t('access.requests.approveCode')}
          </Button>
        )}
        {known && request.access === 'plan' && (
          <Button size="sm" variant={lead ? 'primary' : 'neutral'} disabled={held} onClick={() => onDecide('plan')}>
            {t('access.requests.approvePlan')}
          </Button>
        )}
        {known && (
          <Button size="sm" variant={lead && request.access === 'read' ? 'primary' : 'neutral'} disabled={held} onClick={() => onDecide('read')}>
            {t('access.requests.approveRead')}
          </Button>
        )}
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => onDecide(null)}>
          {t('disc.scopeDecline')}
        </Button>
      </span>
    </li>
  );
}

function Journal({ revoked, projects, t }: { revoked: DiscussionProjectGrant[]; projects: Project[]; t: T }) {
  const { locale } = useT();
  if (revoked.length === 0) return null;
  return (
    <details className="disc-scope-journal">
      <summary>{t('disc.scopeJournal', revoked.length)}</summary>
      <ul>
        {revoked.map(grant => (
          <li key={grant.id}>
            {grantLabel(t, projects, grant)}
            {' · '}{accessLabel(t, grant.access)}{' · '}
            {t('disc.scopeRevokedBy', grant.revoked_by ? scopeActorName(t, grant.revoked_by) : '?', grant.revoked_at ? formatResourceDate(grant.revoked_at, locale) : '?')}
          </li>
        ))}
      </ul>
    </details>
  );
}

/** The projects part of the room's « Accès » section: requests waiting, the
 *  projects opened (each removable), a project to open in Lecture or
 *  Modification, and the journal of what was removed. */
export function DiscussionScopeSection({
  discussionId, primaryProjectId, projects, toast, t,
}: {
  discussionId: string;
  primaryProjectId: string | null;
  projects: Project[];
  toast: ToastFn;
  t: T;
}) {
  const { tp } = useT();
  const names = useNameList();
  const { scope, refresh } = useDiscussionScope(discussionId);
  const [project, setProject] = useState('');
  const [access, setAccess] = useState<OpenAccess>('read');
  const [busy, setBusy] = useState(false);
  // Only where the room opens projects to an agent's sandbox.
  const watched = scope && !scope.full_access_projects && primaryProjectId ? scope.fingerprint : undefined;
  const leftOut = useLeftOut(discussionId, watched, null, 'read');
  const leftOutProjects = leftOut.state === 'ready' ? leftOut.projects : [];
  const leftOutIds = leftOutProjects.map(left => left.project_id);
  const leftOutNames = leftOutProjects.map(left => left.name);
  // Nothing picked reads nothing more than the room as it is.
  const ifOpened = useLeftOut(discussionId, project ? watched : undefined, project || null, access);

  const run = async (action: () => Promise<unknown>, done: string) => {
    setBusy(true);
    try {
      await action();
      toast(done, 'success');
      announce(discussionId);
      refresh();
    } catch (error) {
      toast(userError(error), 'error');
    } finally {
      setBusy(false);
    }
  };
  const remove = (grant: DiscussionProjectGrant) => void run(
    () => discussionsApi.revokeScope(discussionId, grant.id, { reason: null }),
    t('access.projects.removed'),
  );

  const grants = scope?.grants ?? [];
  const revoked = scope?.revoked ?? [];
  const lines = (
    <ul className="disc-scope-list" aria-label={t('access.projects.title')}>
      {grants.map(grant => (
        <GrantLine
          key={grant.id}
          grant={grant}
          projects={projects}
          // KT-2451 — a room without a project launches no agent on another project.
          codeAccess={primaryProjectId ? scope?.code_access ?? [] : []}
          closedToClaude={grant.project_id !== null && leftOutIds.includes(grant.project_id)}
          busy={busy}
          t={t}
          onRemove={() => remove(grant)}
        />
      ))}
    </ul>
  );

  if (scope?.full_access_projects) {
    return (
      <div className="disc-scope" data-testid="disc-scope-section">
        <p className="disc-scope-title">{t('access.projects.full')}</p>
        <p className="disc-scope-hint">{t('access.projects.fullHint')}</p>
        {grants.length > 0 && (
          <details className="disc-scope-saved">
            <summary>{t('access.projects.saved')}</summary>
            {lines}
          </details>
        )}
        <Journal revoked={revoked} projects={projects} t={t} />
      </div>
    );
  }

  // A room without a project reads the general resources; it opens no other
  // project. A grant from before stays visible, and removable.
  if (!primaryProjectId) {
    return (
      <div className="disc-scope" data-testid="disc-scope-section">
        <p className="disc-scope-hint">{t('access.projects.needsProject')}</p>
        {grants.length > 0 && lines}
        <Journal revoked={revoked} projects={projects} t={t} />
      </div>
    );
  }

  const pending = (scope?.requests ?? []).filter(request => request.status === 'pending');
  const granted = new Set(grants.map(grant => grant.project_id));
  const candidates = projects.filter(p => p.id !== primaryProjectId && !granted.has(p.id));

  // KT-1899 — the access panel is a screen of its own beside the chat.
  return (
    <div className="disc-scope" data-testid="disc-scope-section" data-solid-scope>
      {pending.length > 0 && <p className="disc-scope-title">{t('disc.scopeRequests')}</p>}
      {pending.length > 0 && (
        <ul className="disc-scope-list" aria-label={t('disc.scopeRequests')}>
          {pending.map((request, index) => (
            <RequestRow
              key={request.id}
              request={request}
              projects={projects}
              busy={busy}
              lead={index === 0}
              t={t}
              discussionId={discussionId}
              watched={watched}
              leftOut={leftOutIds}
              onDecide={decision => void run(
                () => decision
                  ? discussionsApi.approveScopeRequest(discussionId, request.id, { access: decision })
                  : discussionsApi.declineScopeRequest(discussionId, request.id, { access: null }),
                decision ? t('disc.scopeGranted') : t('disc.scopeDeclined'),
              )}
            />
          ))}
        </ul>
      )}

      <p className="disc-scope-title">{t('access.projects.title')}</p>
      <p className="disc-scope-hint">{t('access.projects.hint')}</p>
      {grants.length > 0
        ? lines
        : <p className="disc-scope-hint" data-testid="disc-scope-none">{t('access.projects.none')}</p>}
      {leftOutNames.length > 0 && (
        <Notice tone="warning" testId="disc-scope-left-out">
          {tp('access.projects.leftOut', leftOutNames.length, names(leftOutNames))}
          {grants.some(grant => grant.access === 'code') && ` ${t('access.projects.leftOutLowerEdit')}`}
        </Notice>
      )}
      {leftOut.state === 'failed' && (
        <Notice tone="warning" testId="disc-scope-left-out">{t('access.projects.leftOutUnknown')}</Notice>
      )}

      <div className="disc-scope-add">
        <Select
          className="disc-scope-add-project"
          size="sm"
          value={project}
          placeholder={t('access.projects.pick')}
          options={candidates.map(candidate => ({ value: candidate.id, label: candidate.name }))}
          onChange={setProject}
          aria-label={t('access.projects.project')}
        />
        <Select
          className="disc-scope-add-access"
          size="sm"
          value={access}
          options={[
            { value: 'read', label: t('access.projects.read') },
            { value: 'code', label: t('access.projects.write') },
          ]}
          onChange={value => setAccess(value === 'code' ? 'code' : 'read')}
          aria-label={t('access.projects.access')}
        />
        <Button
          size="sm"
          // A waiting request outranks opening another project.
          variant={pending.length > 0 ? 'neutral' : 'primary'}
          // KT-1971 — not before the check of what it would leave closed answered.
          disabled={!project || busy || ifOpened.state === 'checking'}
          onClick={() => void run(
            () => discussionsApi.grantScope(discussionId, {
              project_id: project, all: false, general: false, access, confirm: null, expected_fingerprint: null,
            }).then(() => setProject('')),
            t('access.projects.opened'),
          )}
        >
          {t('access.projects.open')}
        </Button>
      </div>
      {/* What the picked access allows, before it is granted. */}
      <p className="disc-scope-reason disc-scope-add-allows" data-access={access} data-testid="disc-scope-add-allows">
        {accessAllows(t, access)}
      </p>
      {project && <LeftOutIfGranted preview={ifOpened} already={leftOutIds} own={project} testId="disc-scope-add-left-out" />}

      <Journal revoked={revoked} projects={projects} t={t} />
    </div>
  );
}
