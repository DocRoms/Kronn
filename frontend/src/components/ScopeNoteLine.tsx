// KT-2542 — a room's access note (a project opened, asked for or removed, a
// request declined) in the interface's language, from the note Kronn stored in English.
import { useT } from '../lib/I18nContext';
import type { ScopeActor, ScopeAgent, ScopeGrantAccess, ScopeNote, ScopeRequestAccess, ScopeTarget } from '../lib/scopeNote';
import './ScopeNoteLine.css';

type T = (key: string, ...args: (string | number)[]) => string;

function actorText(t: T, actor: ScopeActor) {
  if (actor.kind === 'human') return t('disc.scopeNote.by', t('disc.humanAuthor'));
  if (actor.kind === 'name') return t('disc.scopeNote.by', actor.name);
  return actor.level ? t('disc.scopeNote.byLevel', t(`trust.level.${actor.level}`)) : t('disc.scopeNote.byAnyLevel');
}

function targetText(t: T, target: ScopeTarget) {
  if (target.kind === 'all') return t('access.projects.all');
  return target.kind === 'general' ? t('access.projects.general') : target.name;
}

function grantedText(t: T, access: ScopeGrantAccess) {
  if (access === 'read') return t('disc.scopeNote.grantedRead');
  return access === 'plan' ? t('disc.scopeNote.grantedPlan') : t('disc.codeAccessGranted');
}

function requestedText(t: T, access: ScopeRequestAccess) {
  if (access === 'read') return t('disc.scopeNote.requestedRead');
  return access === 'plan' ? t('disc.scopeNote.requestedPlan') : t('disc.scopeNote.requestedCode');
}

function credentialsText(t: T, access: ScopeGrantAccess) {
  if (access === 'write') return t('disc.scopeNote.noCredentials');
  return access === 'code' ? t('disc.codeAccessScope') : t('disc.scopeNote.ownCredentials');
}

function AgentLine({ agent, t }: { agent: ScopeAgent; t: T }) {
  return (
    <li data-edit={agent.edit ?? 'edits'}>
      <strong>{agent.label}</strong>{' '}
      {agent.edit ? t(`access.projects.agents.${agent.edit}`) : t('disc.scopeNote.edits')}
    </li>
  );
}

export function ScopeNoteLine({ note }: { note: ScopeNote }) {
  const { t } = useT();
  // The agent's name, the project it named and its reason stay as it wrote them.
  if (note.kind === 'request') {
    return (
      <div className="disc-scope-note" data-testid="scope-note" data-kind="request">
        <p>
          <strong>{t('disc.scopeNote.quoted', note.name)}</strong> · {requestedText(t, note.access)} · {t('disc.scopeNote.by', note.by)} · {t('disc.scopeNote.waiting')}
        </p>
        <p>{note.reason}</p>
      </div>
    );
  }
  const by = actorText(t, note.actor);
  if (note.kind === 'decline') {
    return (
      <p className="disc-scope-note" data-testid="scope-note" data-kind="decline">
        <strong>{t('disc.scopeNote.quoted', note.name)}</strong> · {t('disc.scopeDeclined')} · {by}
      </p>
    );
  }
  const target = targetText(t, note.target);
  if (note.kind === 'revoke') {
    return (
      <p className="disc-scope-note" data-testid="scope-note" data-kind="revoke">
        <strong>{target}</strong> · {t('disc.scopeRevoked')} · {by}
      </p>
    );
  }
  const head = <><strong>{target}</strong> · {grantedText(t, note.access)} · {by}</>;
  const credentials = <p>{credentialsText(t, note.access)}</p>;
  // An ordinary grant folds; one an agent cannot use stays open.
  if (note.agents.length > 0 && note.agents.every(agent => agent.edit === null)) {
    return (
      <details className="disc-scope-note" data-testid="scope-note" data-kind="grant">
        <summary className="cursor-pointer">{head} · {note.agents.map(agent => agent.label).join(', ')}</summary>
        {credentials}
      </details>
    );
  }
  return (
    <div className="disc-scope-note" data-testid="scope-note" data-kind="grant">
      <p>{head}</p>
      {note.agents.length > 0 && <ul>{note.agents.map(agent => <AgentLine key={agent.label} agent={agent} t={t} />)}</ul>}
      {credentials}
    </div>
  );
}
