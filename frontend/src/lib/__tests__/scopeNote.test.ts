import { describe, it, expect } from 'vitest';
import { parseScopeNote } from '../scopeNote';

// Notes as the backend writes them (db/discussion_scope.rs, discussion_scope_grants.rs).
const CODE = "code (the agent edits its checkout like its own, and the room may run task workers there with that project's credentials)";
const OWN = " — credentials and API configs stay this room's own project's";
const note = (id: string, body: string, role: 'System' | 'Agent' = 'System') =>
  ({ id, role, content: `[kronn-scope: ${body}]` });

describe('parseScopeNote', () => {
  it('reads a read grant and its actor', () => {
    expect(parseScopeNote(note('scope-grant:1', `Camille granted read access to atelier-demo${OWN}`))).toEqual({
      kind: 'grant', actor: { kind: 'name', name: 'Camille' }, access: 'read',
      target: { kind: 'project', name: 'atelier-demo' }, agents: [],
    });
  });

  it('reads every agent of a code grant, with the reason of each one that cannot edit', () => {
    const body = `human granted ${CODE} access to atelier-demo${OWN}. Who edits it now: Claude Code yes; `
      + 'Codex no, this host has no sandbox for it, so it edits nothing below Full access; raise its level in the room\'s Access panel; '
      + 'Ollama no, its model uses no file tools; '
      + 'OpenCode no, it is not enabled; a human enables it in Settings › Agents and models › OpenCode'
      + '. Gemini CLI cannot edit it yet: Kronn cannot confine its shell, so it starts only with Full access; raise the room\'s level, or ask an agent that edits it';
    const parsed = parseScopeNote(note('scope-grant:2', body));
    expect(parsed).toMatchObject({ kind: 'grant', actor: { kind: 'human' }, access: 'code' });
    expect(parsed?.kind === 'grant' && parsed.agents).toEqual([
      { label: 'Claude Code', edit: null },
      { label: 'Codex', edit: 'codex_sandbox' },
      { label: 'Ollama', edit: 'no_file_tools' },
      { label: 'OpenCode', edit: 'not_enabled' },
      { label: 'Gemini CLI', edit: 'full_level_required' },
    ]);
  });

  it('reads the general resources, a plan grant on every project, a revoke and a decline', () => {
    expect(parseScopeNote(note('scope-grant:3', "trust level full granted write access to the general resources (seen by every project) — no project's credentials or API configs")))
      .toMatchObject({ access: 'write', actor: { kind: 'level', level: 'full' }, target: { kind: 'general' } });
    expect(parseScopeNote(note('scope-grant:4', `human granted plan (planning in Kronn's tools; its files stay read-only) access to every project${OWN}`)))
      .toMatchObject({ access: 'plan', target: { kind: 'all' } });
    expect(parseScopeNote(note('scope-revoke:5', "trust level revoked this room's access to atelier-demo")))
      .toEqual({ kind: 'revoke', actor: { kind: 'level', level: null }, target: { kind: 'project', name: 'atelier-demo' } });
    expect(parseScopeNote(note('scope-decline:6', 'Camille declined the access request to “atelier-demo”')))
      .toEqual({ kind: 'decline', actor: { kind: 'name', name: 'Camille' }, name: 'atelier-demo' });
  });

  it('reads a request, keeping the agent\'s own words as written', () => {
    expect(parseScopeNote(note('scope-request:11', '@ClaudeCode asks for code access to “registre”: lire “a”: b — waiting for a human')))
      .toEqual({ kind: 'request', by: '@ClaudeCode', access: 'code', name: 'registre', reason: 'lire “a”: b' });
  });

  it('leaves alone what Kronn did not write word for word', () => {
    expect(parseScopeNote(note('scope-grant:7', `human granted ${CODE} access to atelier-demo${OWN}. Who edits it now: Codex no, read-only`))).toBeNull();
    expect(parseScopeNote(note('scope-request:8', 'Claude Code asks for read access to atelier-demo'))).toBeNull();
    expect(parseScopeNote(note('scope-grant:9', `human granted read access to atelier-demo${OWN}`, 'Agent'))).toBeNull();
    expect(parseScopeNote(note('msg-10', `human granted read access to atelier-demo${OWN}`))).toBeNull();
  });
});
