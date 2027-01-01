/**
 * KT-2203 — « Connexions à relier »: each plugin or model connection the
 * imported steps name that this Kronn lacks (or has, for another agent), with
 * the plugin it is for, the steps that use it, and a select of this Kronn's
 * connections of the same plugin, or that the use runs on (or « Configure
 * later », which leaves the steps on the file's id).
 */
import { Cpu, ExternalLink, Puzzle } from 'lucide-react';
import { usePlural } from './settings/usePlural';
import { PAGE_PATHS, settingsSectionPath } from '../lib/routes';
import {
  connectionKey as keyOf, connectionNoteText, connectionRequirement, connectionTarget, promptWithoutConnection, type ConnectionPicks,
} from '../lib/connectionImport';
import type { ConnectionImportNeed, ConnectionImportNote } from '../types/generated';
import './ConnectionImportRows.css';

const LATER = '__later';
const CHOOSE = '__choose';
const MODEL = 'model_connection';

export function ConnectionImportRows({ needs, picks, onPick, disabled, t }: {
  needs: ConnectionImportNeed[];
  picks: ConnectionPicks;
  onPick: (next: ConnectionPicks) => void;
  disabled?: boolean;
  t: (key: string, ...args: (string | number)[]) => string;
}) {
  const tp = usePlural(t);
  if (needs.length === 0) return null;
  const bound = needs.filter(need => connectionTarget(need, picks)).length;
  return (
    <section className="conn-import" data-testid="import-connections" aria-labelledby="conn-import-title">
      <header className="conn-import-head">
        <strong id="conn-import-title">{t('imp.connections.title')}</strong>
        <span className="conn-import-chip" data-complete={bound === needs.length}>
          {tp('imp.connections.count', bound, needs.length)}
        </span>
      </header>
      <ul>
        {needs.map(need => {
          const model = need.kind === MODEL;
          const plugin = model ? null : need.plugin_name ?? need.plugin;
          // A named plugin's sentences carry its name; a model connection's and
          // an unnamed plugin's have their own.
          const variant = model ? 'Model' : plugin ? '' : 'Plugin';
          const name = plugin ?? t(model ? 'imp.connections.model' : 'imp.connections.unknownPlugin');
          const target = connectionTarget(need, picks);
          const key = keyOf(need);
          const several = need.candidates.length > 1;
          const value = target ?? (several && !(key in picks) ? CHOOSE : LATER);
          const only = !need.kept && need.candidates.length === 1 && target === need.preselected && target !== null;
          // A model connection narrowed to the ones its use runs on: the
          // sentences say « compatible », others may exist here.
          const requirement = model ? connectionRequirement(need, t) : '';
          return (
            <li key={key} className="conn-import-row" data-connection={need.id} data-kind={need.kind}>
              <div className="conn-import-text">
                <span className="conn-import-tile" aria-hidden="true">{model ? <Cpu size={16} /> : <Puzzle size={16} />}</span>
                <div className="conn-import-body">
                  <strong>{name}</strong>
                  <code className="conn-import-id">{need.id}</code>
                  {need.usages.map(usage => {
                    const key = `${usage.owner_kind}:${usage.owner_id}`;
                    if (usage.steps.length > 0) {
                      // The trigger is listed with the steps: the summary says so.
                      const summary = usage.trigger
                        ? 'imp.connections.stepsAndTrigger'
                        : 'imp.connections.steps';
                      return (
                        <details key={key} className="conn-import-usage">
                          <summary>{tp(summary, usage.steps.length, usage.owner)}</summary>
                          <ol>
                            {usage.steps.map(step => <li key={step}>{step}</li>)}
                            {usage.trigger && <li>{t('imp.connections.trigger', usage.owner)}</li>}
                          </ol>
                        </details>
                      );
                    }
                    return (
                      <small key={key} className="conn-import-usage">
                        {usage.trigger
                          ? t('imp.connections.trigger', usage.owner)
                          : t(`imp.connections.usedBy.${usage.owner_kind}`, usage.owner)}
                      </small>
                    );
                  })}
                  {/* Why the local connection does not fit: another agent's, or not
                      the Decide step's decision model. */}
                  {need.local_label && (need.local_misfit?.length ? need.local_misfit : ['agent']).map(misfit => (
                    <small key={misfit} className="conn-import-hint" data-testid="import-connection-mismatch">
                      {t(misfit === 'decision' ? 'imp.connections.mismatchDecision' : 'imp.connections.mismatch', need.local_label ?? '')}
                    </small>
                  ))}
                  {need.kept && target === need.preselected && (
                    <small className="conn-import-hint" data-testid="import-connection-kept">{t('imp.connections.kept')}</small>
                  )}
                  {need.changed && (
                    <small className="conn-import-hint" data-testid="import-connection-changed">
                      {t('imp.connections.changed', need.changed.label, need.changed.now)}
                    </small>
                  )}
                  {only && <small className="conn-import-hint">
                    {requirement ? t('imp.connections.onlyCompatible', requirement) : t(`imp.connections.only${variant}`, name)}
                  </small>}
                  {!target && need.usages.flatMap(usage => usage.prompt_agent ? [
                    <small key={`prompt:${usage.owner_id}`} className="conn-import-hint" data-testid="import-connection-prompt-default">
                      {promptWithoutConnection(usage.owner, usage.prompt_agent, t)}
                    </small>,
                  ] : [])}
                  {need.candidates.length === 0 && (
                    <small className="conn-import-hint" data-testid="import-connection-none">
                      {requirement ? t('imp.connections.noneCompatible', requirement) : t(`imp.connections.none${variant}`, name)}{' '}
                      <a href={model ? settingsSectionPath('settings-agent-config') : PAGE_PATHS.mcps}
                        target="_blank" rel="noopener noreferrer">
                        {t(`imp.connections.configure${variant}`, name)}
                        <ExternalLink size={11} aria-hidden="true" />
                      </a>
                    </small>
                  )}
                </div>
              </div>
              <select
                className="conn-import-select"
                aria-label={t('imp.connections.choice', name)}
                value={value}
                disabled={disabled}
                onChange={event => {
                  const next = event.target.value;
                  onPick({ ...picks, [key]: next === LATER ? null : next });
                }}
              >
                {value === CHOOSE && <option value={CHOOSE} disabled>{t('imp.connections.choose')}</option>}
                {need.candidates.map(candidate => <option key={candidate.id} value={candidate.id}>{candidate.label}</option>)}
                <option value={LATER}>{t('imp.connections.later')}</option>
              </select>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/**
 * « Importé. Reste à configurer » — what the server stored and left to
 * configure, from its notes alone. Shared by the Artifact dialog and the
 * workflow import drawer, which both stay open on it: a toast per note would
 * be evicted by the next ones.
 */
export function ConnectionImportFollowUps({ notes, t }: {
  notes: ConnectionImportNote[];
  t: (key: string, ...args: (string | number)[]) => string;
}) {
  if (notes.length === 0) return null;
  return (
    <div className="conn-import-followups" role="status" data-testid="import-connection-followups">
      <strong>{t('imp.connections.leftTitle')}</strong>
      {/* Two workflows of the same name give the same sentence: the index keeps each row. */}
      <ul>{notes.map((note, index) => <li key={index}>{connectionNoteText(note, t)}</li>)}</ul>
    </div>
  );
}
