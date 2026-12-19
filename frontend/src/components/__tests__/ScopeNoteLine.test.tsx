import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { getUILocale } from '../../lib/i18n';

const { language } = vi.hoisted(() => ({ language: { current: 'fr' } }));
vi.mock('../../lib/api', async () => {
  const real = await vi.importActual<object>('../../lib/api');
  return { ...real, config: { getUiLanguage: vi.fn(() => Promise.resolve(language.current)) } };
});

import { ScopeNoteLine } from '../ScopeNoteLine';
import { parseScopeNote, type ScopeNote } from '../../lib/scopeNote';

const CODE = "code (the agent edits its checkout like its own, and the room may run task workers there with that project's credentials)";
const OWN = " — credentials and API configs stay this room's own project's";
const parsed = (id: string, body: string) =>
  parseScopeNote({ id, role: 'System', content: `[kronn-scope: ${body}]` }) as ScopeNote;

const mixed = parsed('scope-grant:1', `human granted ${CODE} access to atelier-demo${OWN}. Who edits it now: Claude Code yes; Ollama no, its model uses no file tools`);
const decline = parsed('scope-decline:2', 'Camille declined the access request to “atelier-demo”');

async function renderIn(lang: string, note: ScopeNote) {
  language.current = lang;
  localStorage.setItem('kronn:ui-locale', lang);
  const view = render(<I18nProvider><ScopeNoteLine note={note} /></I18nProvider>);
  await waitFor(() => expect(getUILocale()).toBe(lang));
  return view;
}

describe('ScopeNoteLine', () => {
  beforeEach(() => localStorage.clear());

  it('words a grant an agent cannot use in French, open, agent by agent', async () => {
    await renderIn('fr', mixed);
    const line = screen.getByTestId('scope-note');
    expect(line.tagName).toBe('DIV');
    expect(line).toHaveTextContent('atelier-demo · Accès en écriture accordé · par humain');
    expect(line).toHaveTextContent('Claude Code le modifie.');
    expect(line).toHaveTextContent("Ollama ne l'atteint pas : ce modèle n'utilise pas d'outils de fichiers.");
    expect(line.textContent).not.toMatch(/granted|Who edits/);
  });

  it('folds a grant every agent can use, and words it in English', async () => {
    await renderIn('en', parsed('scope-grant:3', `human granted ${CODE} access to atelier-demo${OWN}. Who edits it now: Claude Code yes; Codex yes`));
    const line = screen.getByTestId('scope-note');
    expect(line.tagName).toBe('DETAILS');
    expect(line.querySelector('summary')).toHaveTextContent('atelier-demo · Write access granted · by human · Claude Code, Codex');
  });

  it('words a request around the agent\'s own reason', async () => {
    await renderIn('fr', parsed('scope-request:4', '@agent asks for read access to “archive-demo”: Relire les anciens formulaires. — waiting for a human'));
    const line = screen.getByTestId('scope-note');
    expect(line).toHaveTextContent("« archive-demo » · Accès en lecture demandé · par @agent · en attente d'un humain");
    expect(line).toHaveTextContent('Relire les anciens formulaires.');
    expect(line.textContent).not.toMatch(/asks for|waiting/);
  });

  it('words a declined request', async () => {
    await renderIn('en', decline);
    expect(screen.getByTestId('scope-note')).toHaveTextContent('« atelier-demo » · Request declined · by Camille');
  });
});
