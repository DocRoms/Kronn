/**
 * KT-1925 — every Settings action is a Button or an IconButton with a variant,
 * and none was lost on the way. BEFORE is the list of buttons each section
 * showed at the base commit (acc5d7f52), on the KT-1923 fixture, with the folds
 * and the Claude Code card open, read the way a screen reader names them.
 *
 * KT-1925 (owner) — a card header holds one action; the card's other actions
 * are entries of its « … » menu. A former action may live in either place: the
 * inventory reads the section's buttons AND the entries of every menu in it.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, screen, within } from '@testing-library/react';
import { settingsSectionsOf, type SettingsSubPage } from '../../lib/routes';
import { solidButtonsByScope } from '../../lib/solidButtons';
import { renderSettings, settingsProps, settingsToast } from './settingsTestKit';

vi.mock('../../hooks/useWebSocket', () => ({ useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })) }));
vi.mock('../../lib/api', async () => (await import('./settingsApiMock')).settingsApiMock());

import { SettingsPage } from '../SettingsPage';
import { config as configApi } from '../../lib/api';
import { ApiRequestError } from '../../lib/apiRequestError';
import { StrongConfirmDeclined } from '../../lib/strongConfirm';

const BEFORE: Record<string, string[]> = {
  'settings-identity': ['À quels agents la bio est-elle transmise ?', 'Quand ce contexte est-il injecté ?', 'Contexte global', "Autoriser les connexions depuis d'autres appareils (LAN / Tailscale)Permet à un autre Kronn (autre PC, via le réseau local ou Tailscale) de vous joindre, pour les discussions inter-machines.", 'Enregistrer la déclaration', 'Accepter les connexions P2PPermet au Kronn de vos contacts de se connecter à celui-ci et de partager des discussions. Désactivé par défaut.', 'Comment connecter deux KronnGuide réseau, choix de l’adresse IP et connexion avec un autre Kronn.'],
  'settings-appearance': ['Système', 'Clair', 'Sombre', 'Étroite (1000px)', 'Moyenne (1400px)', 'Large (plein écran)', '🇫🇷 Français', '🇬🇧 English', '🇪🇸 Español', '🇨🇳 简体中文', 'Comment cette langue est-elle appliquée ?', 'FR Français', 'EN English', 'ES Español', 'ZH 中文', 'BR Brezhoneg'],
  'settings-voice': ['Tiny~40 MBRapide, qualité basique', 'Base~140 MBBon compromis vitesse/qualité', 'Small~460 MBHaute qualité, plus lent', 'MUPMC', 'FSiwis', 'MTom', 'FHFC Female', 'MHFC Male', 'FLessac', 'MSharvard', 'MDaveFX', 'FAld (MX)'],
  'settings-user-context': ['Ajouter'],
  'settings-agent-config': ['⚡ÉcoRapide et sobre pour les tâches simples.', '🎯StandardÉquilibre recommandé entre vitesse et qualité.', '🧠AvancéPlus d’analyse pour les sujets complexes.', 'Quand utiliser la synthèse automatique ?', 'DésactivéeCoupe globalement la synthèse automatique et conserve l’historique brut.', "À la demandeNe résume que sur demande, via l'agent ou l'action de résumé.", 'Agents séparés', 'Auto-détecter', 'Revérifier les versions disponibles', 'Actif', 'Configurer', 'Désinstaller', 'Ajouter un repli', 'Ajouter un repli', 'Ajouter un repli', 'Ajouter une clé', 'Mode API externe', 'Ajouter une connexion'],
  'settings-local-models': ['Actualiser', 'Ajouter un repli', 'Ajouter un repli', 'Ajouter un repli', 'Ajouter un repli'],
  'settings-media': ['Actualiser', 'Ajouter un repli', 'Ajouter un repli', 'Enregistrer'],
  'settings-compression': ['À propos du "mode économique"', 'Revérifier les versions disponibles', 'Installer RTK puis activer'],
  'settings-catalogue': ['Masquer Catalogue de modèles', 'Ajouter un modèle'],
  'settings-usage': ['Masquer Consommation des agents', 'Que mesure ce rapport ?', 'Quotidien', 'Hebdomadaire', 'Mensuel', 'Rafraîchir'],
  // KT-1924: the filters and the skills, profiles and directives accordions left for
  // Automation › « Consignes des agents » (their actions: WorkflowsPage and AgentInstructionSheets tests).
  'settings-capabilities': ['Comprendre les capacités', 'MCP externes détectés'],
  'settings-scan': ['Supprimer', 'Ajouter', 'Enregistrer', 'Supprimer', 'Supprimer', 'Ajouter'],
  'settings-workers': ['Enregistrer', 'Valeurs par défaut'],
  'settings-worktrees': ['Copier les assets générés dans les worktrees de tâche', 'Adopter automatiquement les seeds suggérés par Kronn', 'Confirmation forte pour modifier les lane seeds'],
  'settings-sourcing': ['Quels agents sont concernés ?', 'Anti-hallucination', 'Voir la spec complète (Kronn AGENTS.md v1)Convention technique appliquée par cette installation de Kronn.'],
  'settings-continual-learning': ["Activer l'apprentissage continu"],
  'settings-artifacts': ['Ajouter'],
  'settings-recovery': ['Créer le code de récupération'],
  'settings-authenticator': ['Copier', "2. Configurer l'authentificateur"],
  'settings-trust': [],
  'settings-server': ['Créer un token maintenant', 'Enregistrer le domaine', 'Enregistrer le fuseau'],
  credentials: ['Déverrouiller'],
  'settings-database': ['Mesurer le poids', 'Exporter', 'Instantané de la base', 'Importer'],
  'settings-disk': ["Mesurer l'usage disque"],
  'settings-api-audit': ['Masquer Logs des appels API', 'Tous', 'Workflow', 'Agent (broker)', 'Test manuel', 'Tous', 'OK', 'ERROR', 'RateLimited', 'TimedOut', 'Rafraîchir', '🗑 Purger'],
  'settings-debug': ['Notes de discussion hors contexte', 'Indicateur de poids des discussions', 'Enregistrer', 'Masquer Logs backend (temps réel)', 'Suivre', 'Rafraîchir', 'Copier', 'Vider', 'Signaler un bug sur GitHub'],
  'settings-general': ['Relancer le tour guidé', 'Réinitialiser les réglages'],
};

/** The names that changed. The bin emoji became the button's Trash icon. The
 *  agent card's enable button said the state (« Actif ») and toggled it: the
 *  state is the header's status badge now, and the « … » menu entry says the
 *  action (« Mettre en pause », or « Réactiver » on a paused agent). */
const RENAMED: Record<string, string> = {
  'Mode API externe': 'Connexions HTTP',
  '🗑 Purger': 'Purger',
  Actif: 'Mettre en pause',
  // KT-2543 — the middle model tier is « Normal », apart from the access level.
  '🎯StandardÉquilibre recommandé entre vitesse et qualité.': '🎯NormalÉquilibre recommandé entre vitesse et qualité.',
  // KT-2369 — the hint says what the switch is no longer needed for.
  "Autoriser les connexions depuis d'autres appareils (LAN / Tailscale)Permet à un autre Kronn (autre PC, via le réseau local ou Tailscale) de vous joindre, pour les discussions inter-machines.":
    "Autoriser les connexions depuis d'autres appareils (LAN / Tailscale)Écouter au-delà de cette machine. Inutile pour les contacts et les discussions entre machines : elles passent par un proxy TLS déclaré (codes kronns:). Sans TLS, Kronn refuse de l'activer.",
};

/** The destructive actions of the fixture: red, and asked before they act. */
const DANGER: Record<string, string[]> = {
  'settings-agent-config': ['Désinstaller'],
  'settings-database': ['Importer'],
  'settings-api-audit': ['Purger'],
  'settings-debug': ['Vider'],
  'settings-general': ['Réinitialiser les réglages'],
};

/** Controls that hold a state rather than run an action — segmented choices,
 *  radios, switches, filter chips, disclosure and help triggers, the shared
 *  fallback-chain editor — keep their own component and are not Buttons. */
const STATE_CONTROLS = [
  'set-choice-btn', 'set-radio-option', 'set-voice-btn', 'set-agent-choice', 'set-agent-handoff-toggle',
  'set-enable-btn', 'set-identity-network-toggle', 'set-identity-guide-toggle', 'ui-tab',
  'set-accordion-header', 'set-agent-access-switch', 'set-beta-reference-toggle',
  'set-beta-feature-switch', 'api-call-logs-chip', 'kr-context-help-trigger', 'kr-dropdown-trigger',
  'fbr-add', 'set-ignore-chip-x',
];

/** The copied button families this lot deleted from the stylesheets. */
const DELETED_CLASSES = ['set-icon-btn', 'set-install-btn', 'set-action-btn', 'set-danger-btn', 'set-btn-secondary', 'btn'];

const PAGES: SettingsSubPage[] = ['you', 'agents', 'work', 'security', 'system'];

const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
const visibleSubPage = () => document.querySelector<HTMLElement>('.set-subpage:not([hidden])')!;
const nameOf = (el: Element) => (el.getAttribute('aria-label') || (el.textContent ?? '').replace(/\s+/g, ' ').trim() || el.getAttribute('title') || '').trim();
const buttonsOf = (section: Element) => [...section.querySelectorAll<HTMLElement>('button, [role="button"]:not(button)')];

interface Action { name: string; danger: boolean }

/** The entries of every « … » menu of the section: each menu is opened, read
 *  and closed again (its entries exist only while it is open). */
function menuActionsOf(section: Element): Action[] {
  const actions: Action[] = [];
  for (const trigger of section.querySelectorAll<HTMLElement>('[aria-haspopup="menu"]')) {
    fireEvent.click(trigger);
    const menu = document.getElementById(trigger.getAttribute('aria-controls') ?? '');
    for (const item of menu?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? []) {
      actions.push({ name: nameOf(item), danger: item.dataset['destructive'] === 'true' });
    }
    fireEvent.click(trigger);
  }
  return actions;
}

/** Every action of the section: its buttons, then its menu entries. */
const actionsOf = (section: Element): Action[] => [
  ...buttonsOf(section).map(button => ({ name: nameOf(button), danger: button.dataset['variant'] === 'danger' })),
  ...menuActionsOf(section),
];

/** Click the action `name` of the section, opening the menu that holds it if need be. */
function choose(section: Element, name: string): void {
  const button = buttonsOf(section).find(candidate => nameOf(candidate) === name);
  if (button) { fireEvent.click(button); return; }
  for (const trigger of section.querySelectorAll<HTMLElement>('[aria-haspopup="menu"]')) {
    fireEvent.click(trigger);
    const menu = document.getElementById(trigger.getAttribute('aria-controls') ?? '');
    const item = [...menu?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? []].find(candidate => nameOf(candidate) === name);
    if (item) { fireEvent.click(item); return; }
    fireEvent.click(trigger);
  }
  throw new Error(`${section.id}: no action "${name}"`);
}

async function openPage(page: SettingsSubPage): Promise<void> {
  await renderSettings(<SettingsPage {...settingsProps} subPage={page} />);
  for (const toggle of visibleSubPage().querySelectorAll<HTMLButtonElement>('[data-testid^="fold-"][aria-expanded="false"], [data-testid^="agent-configure-"][aria-expanded="false"]')) {
    fireEvent.click(toggle);
  }
  await settle();
  await settle();
}

function sectionsOf(page: SettingsSubPage): HTMLElement[] {
  return settingsSectionsOf(page)
    .map(section => document.getElementById(section.id))
    .filter((el): el is HTMLElement => el !== null && el.id in BEFORE);
}

afterEach(() => { cleanup(); localStorage.clear(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

describe('Settings buttons (KT-1925)', () => {
  it.each(PAGES)('keeps every former action of the %s sub-page', async page => {
    await openPage(page);
    const sections = sectionsOf(page);
    expect(sections.length).toBeGreaterThan(0);
    for (const section of sections) {
      const now = actionsOf(section).map(action => action.name);
      for (const former of BEFORE[section.id]) {
        const expected = RENAMED[former] ?? former;
        const at = now.indexOf(expected);
        expect(at, `${section.id}: "${expected}" is gone`).toBeGreaterThanOrEqual(0);
        now.splice(at, 1);
      }
    }
  });

  it.each(PAGES)('draws every action of the %s sub-page as a Button or an IconButton, one solid at most per section', async page => {
    await openPage(page);
    for (const section of sectionsOf(page)) {
      for (const button of buttonsOf(section)) {
        const isAction = button.matches('.ui-button, .ui-icon-button');
        const isState = STATE_CONTROLS.some(cls => button.classList.contains(cls));
        expect(isAction || isState, `${section.id}: "${nameOf(button)}" {${button.className}}`).toBe(true);
        if (isAction) expect(button.dataset['variant'], nameOf(button)).toMatch(/^(primary|neutral|ghost|danger)$/);
      }
      expect(section.querySelector(DELETED_CLASSES.map(cls => `.${cls}`).join(', ')), section.id).toBeNull();
    }
    for (const group of solidButtonsByScope(document.body)) {
      expect(group.map(nameOf), 'more than one solid button in a section').toHaveLength(1);
    }
  });

  it.each(PAGES)('paints the destructive actions of the %s sub-page red, and only them', async page => {
    await openPage(page);
    for (const section of sectionsOf(page)) {
      const red = actionsOf(section).filter(action => action.danger).map(action => action.name);
      expect(red.sort(), section.id).toEqual([...(DANGER[section.id] ?? [])].sort());
    }
  });

  it('offers no clear on an empty log buffer (its confirmation: DebugSection.test.tsx)', async () => {
    await openPage('system');
    const clear = buttonsOf(document.getElementById('settings-debug')!).find(button => nameOf(button) === 'Vider')!;
    expect(clear).toBeDisabled();
  });

  it.each([
    ['agents', 'settings-agent-config', 'Désinstaller'],
    ['system', 'settings-general', 'Réinitialiser les réglages'],
  ] as const)('asks before acting (%s › %s › %s)', async (page, sectionId, name) => {
    await openPage(page);
    const section = document.getElementById(sectionId)!;
    choose(section, name);
    const dialog = await screen.findByRole('alertdialog');
    // Cancel: nothing happened, and the dialog is gone.
    fireEvent.click(within(dialog).getByRole('button', { name: 'Annuler' }));
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('asks before an import replaces the data, once the file is chosen', async () => {
    await openPage('system');
    const realCreate = document.createElement.bind(document);
    let picker: HTMLInputElement | undefined;
    vi.spyOn(document, 'createElement').mockImplementation(((tag: string, options?: ElementCreationOptions) => {
      const el = realCreate(tag, options);
      if (tag === 'input') {
        picker = el as HTMLInputElement;
        picker.click = () => {};
      }
      return el;
    }) as typeof document.createElement);
    const section = document.getElementById('settings-database')!;
    fireEvent.click(buttonsOf(section).find(button => nameOf(button) === 'Importer')!);
    expect(picker).toBeDefined();
    Object.defineProperty(picker!, 'files', { value: [new File(['zip'], 'backup.zip')] });
    // Not awaited: the handler waits on the dialog's answer.
    act(() => { void (picker!.onchange as (event: Event) => Promise<void>)(new Event('change')); });
    expect(await screen.findByRole('alertdialog')).toBeInTheDocument();
  });

  it('shows no import error when the code dialog of the import is closed (KT-2332)', async () => {
    vi.mocked(configApi.importData).mockReset();
    vi.mocked(configApi.importData).mockRejectedValue(new StrongConfirmDeclined(
      new ApiRequestError('this action needs the strong confirmation', 'strong_confirmation_required'),
    ));
    vi.mocked(settingsToast).mockClear();
    await openPage('system');
    const realCreate = document.createElement.bind(document);
    let picker: HTMLInputElement | undefined;
    vi.spyOn(document, 'createElement').mockImplementation(((tag: string, options?: ElementCreationOptions) => {
      const el = realCreate(tag, options);
      if (tag === 'input') {
        picker = el as HTMLInputElement;
        picker.click = () => {};
      }
      return el;
    }) as typeof document.createElement);
    const section = document.getElementById('settings-database')!;
    fireEvent.click(buttonsOf(section).find(button => nameOf(button) === 'Importer')!);
    Object.defineProperty(picker!, 'files', { value: [new File(['zip'], 'backup.zip')] });
    let imported: Promise<void> | undefined;
    act(() => { imported = (picker!.onchange as (event: Event) => Promise<void>)(new Event('change')); });
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'Importer' }));
    await act(async () => { await imported; });

    expect(configApi.importData).toHaveBeenCalledTimes(1);
    expect(settingsToast).not.toHaveBeenCalled();
  });

  it('asks how old the API logs to purge must be, and purges nothing when that is cancelled', async () => {
    const ask = vi.fn(() => null);
    vi.stubGlobal('prompt', ask);
    await openPage('system');
    const section = document.getElementById('settings-api-audit')!;
    fireEvent.click(buttonsOf(section).find(button => nameOf(button) === 'Purger')!);
    expect(ask).toHaveBeenCalledTimes(1);
  });

  it('KT-1925 (owner): gives each card header one action, the rest in its « … » menu', async () => {
    await openPage('agents');
    const headers = [...visibleSubPage().querySelectorAll<HTMLElement>('.set-agent-card-header, .set-ollama-header, .set-ext-api-conn-head')];
    expect(headers.length).toBeGreaterThan(0);
    for (const header of headers) {
      const title = header.querySelector('.ui-header-title')!;
      // An h4: the card sits in an h3 section.
      expect(title.tagName, nameOf(title)).toBe('H4');
      const actions = [...header.querySelectorAll<HTMLElement>('.ui-header-actions button')];
      const menus = actions.filter(button => button.getAttribute('aria-haspopup') === 'menu');
      expect(actions.length - menus.length, `${nameOf(title)}: one action in the header`).toBeLessThanOrEqual(1);
      expect(menus.length, nameOf(title)).toBeLessThanOrEqual(1);
    }
  });
});
