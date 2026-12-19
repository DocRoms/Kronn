// KT-2542 — the `[kronn-scope: …]` notes Kronn writes in a room when a project
// is opened, asked for, removed or a request declined, read back so the thread words them
// in the interface's language. The stored English stays: agents read it. A note
// this parser does not recognise word for word is shown as written.
import type { CodeEdit, DiscussionMessage } from '../types/generated';

export type ScopeActor =
  | { kind: 'human' }
  | { kind: 'level'; level: string | null }
  | { kind: 'name'; name: string };

export type ScopeTarget = { kind: 'all' } | { kind: 'general' } | { kind: 'project'; name: string };

/** One agent of a `code` grant: it edits the project, or why not. */
export interface ScopeAgent { label: string; edit: CodeEdit | null }

/** `write` is the general resources' grant, `code` a project's. */
export type ScopeGrantAccess = 'read' | 'plan' | 'code' | 'write';

/** What an agent asks for, in its own words: `by`, `name` and `reason` stay as written. */
export type ScopeRequestAccess = 'read' | 'plan' | 'code';

export type ScopeNote =
  | { kind: 'grant'; actor: ScopeActor; access: ScopeGrantAccess; target: ScopeTarget; agents: ScopeAgent[] }
  | { kind: 'request'; by: string; access: ScopeRequestAccess; name: string; reason: string }
  | { kind: 'revoke'; actor: ScopeActor; target: ScopeTarget }
  | { kind: 'decline'; actor: ScopeActor; name: string };

// The labels `agent_settings_label` gives (backend/src/agents/runner.rs).
const LABELS = ['Claude Code', 'Codex', 'OpenCode', 'Vibe', 'Gemini CLI', 'Kiro', 'GitHub Copilot', 'Ollama', 'LiteLLM', 'NVIDIA', 'Custom'];

// `cannot_edit_because` (backend/src/db/discussion_scope.rs), word for word.
const WHY: readonly (readonly [CodeEdit, (label: string) => string])[] = [
  ['codex_sandbox', () => "this host has no sandbox for it, so it edits nothing below Full access; raise its level in the room's Access panel"],
  ['http_tools', () => "it reaches this room's own project only"],
  ['full_level_required', () => "Kronn cannot confine its shell, so it starts only with Full access; raise the room's level"],
  ['no_sandbox', () => "this host has no sandbox, so below Full access it has Kronn's tools only; raise its level in the room's Access panel"],
  ['not_enabled', label => `it is not enabled; a human enables it in Settings › Agents and models › ${label}`],
  ['no_file_tools', () => 'its model uses no file tools'],
];

const ACCESS: readonly (readonly [ScopeGrantAccess, string])[] = [
  ['read', 'read'],
  ['plan', "plan (planning in Kronn's tools; its files stay read-only)"],
  ['code', "code (the agent edits its checkout like its own, and the room may run task workers there with that project's credentials)"],
  ['write', 'write'],
];

const OWN_CREDENTIALS = " — credentials and API configs stay this room's own project's";
const NO_CREDENTIALS = " — no project's credentials or API configs";

function actorOf(text: string): ScopeActor | null {
  if (!text) return null;
  if (text === 'human') return { kind: 'human' };
  if (text === 'trust level') return { kind: 'level', level: null };
  const level = /^trust level (standard|trusted|full)$/.exec(text);
  return level ? { kind: 'level', level: level[1] } : { kind: 'name', name: text };
}

/** Who granted or revoked, as the interface names it; a person's pseudo stays as written. */
export function scopeActorName(t: (key: string) => string, text: string): string {
  const actor = actorOf(text);
  if (actor?.kind === 'human') return t('disc.humanAuthor');
  if (actor?.kind !== 'level') return text;
  return actor.level ? t(`trust.level.${actor.level}`) : t('disc.scopeNote.anyLevel');
}

function targetOf(text: string): ScopeTarget | null {
  if (text === 'every project') return { kind: 'all' };
  if (text === 'the general resources (seen by every project)') return { kind: 'general' };
  return text ? { kind: 'project', name: text } : null;
}

/** `{label} …` at the start of `text`: the label and what follows it. */
function labelled(text: string): [string, string] | null {
  const label = LABELS.find(each => text.startsWith(`${each} `));
  return label ? [label, text.slice(label.length + 1)] : null;
}

/** A reason at the start of `text`: its edit and what follows it. */
function reason(label: string, text: string): [CodeEdit, string] | null {
  for (const [edit, why] of WHY) {
    if (text.startsWith(why(label))) return [edit, text.slice(why(label).length)];
  }
  return null;
}

/** `. Who edits it now: A yes; B no, why…` and the asker's `. C cannot edit it yet: why, or ask…`. */
function agentsOf(text: string): ScopeAgent[] | null {
  const agents: ScopeAgent[] = [];
  let rest = text;
  if (rest.startsWith('. Who edits it now: ')) {
    rest = rest.slice('. Who edits it now: '.length);
    for (;;) {
      const head = labelled(rest);
      if (!head) return null;
      const [label, after] = head;
      if (after.startsWith('yes')) {
        agents.push({ label, edit: null });
        rest = after.slice('yes'.length);
      } else if (after.startsWith('no, ')) {
        const why = reason(label, after.slice('no, '.length));
        if (!why) return null;
        agents.push({ label, edit: why[0] });
        rest = why[1];
      } else {
        return null;
      }
      if (!rest.startsWith('; ')) break;
      rest = rest.slice(2);
    }
  }
  if (rest.startsWith('. ')) {
    const head = labelled(rest.slice(2));
    if (!head || !head[1].startsWith('cannot edit it yet: ')) return null;
    const why = reason(head[0], head[1].slice('cannot edit it yet: '.length));
    if (!why || why[1] !== ', or ask an agent that edits it') return null;
    agents.push({ label: head[0], edit: why[0] });
    rest = '';
  }
  return rest === '' ? agents : null;
}

function grantOf(body: string): ScopeNote | null {
  for (const [access, words] of ACCESS) {
    const at = body.indexOf(` granted ${words} access to `);
    if (at <= 0) continue;
    const actor = actorOf(body.slice(0, at));
    const rest = body.slice(at + ` granted ${words} access to `.length);
    const credentials = access === 'write' ? NO_CREDENTIALS : OWN_CREDENTIALS;
    const end = rest.indexOf(credentials);
    const target = end > 0 ? targetOf(rest.slice(0, end)) : null;
    const agents = end > 0 ? agentsOf(rest.slice(end + credentials.length)) : null;
    if (!actor || !target || !agents || (access !== 'code' && agents.length > 0)) return null;
    if ((access === 'write') !== (target.kind === 'general')) return null;
    return { kind: 'grant', actor, access, target, agents };
  }
  return null;
}

/** The note Kronn wrote for this message, or `null` for anything else. */
export function parseScopeNote(msg: Pick<DiscussionMessage, 'role' | 'id' | 'content'>): ScopeNote | null {
  if (msg.role !== 'System' || !msg.content.startsWith('[kronn-scope: ') || !msg.content.endsWith(']')) return null;
  const body = msg.content.slice('[kronn-scope: '.length, -1);
  if (msg.id.startsWith('scope-grant:')) return grantOf(body);
  if (msg.id.startsWith('scope-revoke:')) {
    const at = body.indexOf(" revoked this room's access to ");
    const actor = at > 0 ? actorOf(body.slice(0, at)) : null;
    const target = at > 0 ? targetOf(body.slice(at + " revoked this room's access to ".length)) : null;
    return actor && target ? { kind: 'revoke', actor, target } : null;
  }
  if (msg.id.startsWith('scope-request:')) {
    const request = /^(.+?) asks for (read|plan|code) access to “(.+?)”: ([\s\S]*) — waiting for a human$/.exec(body);
    return request
      ? { kind: 'request', by: request[1], access: request[2] as ScopeRequestAccess, name: request[3], reason: request[4] }
      : null;
  }
  if (msg.id.startsWith('scope-decline:')) {
    const decline = /^(.+?) declined the access request to “(.+)”$/s.exec(body);
    const actor = decline ? actorOf(decline[1]) : null;
    return decline && actor ? { kind: 'decline', actor, name: decline[2] } : null;
  }
  return null;
}
