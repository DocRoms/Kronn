// KT-2451 — the access sentences shown outside a room's panel say what each
// agent family is really held by, in French and in English; the Spanish and
// Chinese lines keep the level names and drop the removed per-agent switch.
import { describe, it, expect, beforeAll } from 'vitest';
import { loadLocale, t } from '../i18n';
import { restrictedAgentsText } from '../accessRows';
import en from '../i18n/locales/en';
import es from '../i18n/locales/es';
import fr from '../i18n/locales/fr';
import zh from '../i18n/locales/zh';

beforeAll(async () => {
  await Promise.all((['fr', 'en', 'es', 'zh'] as const).map(locale => loadLocale(locale)));
});

const WORDS = {
  fr: {
    'config.restrictedStep': "Cet agent n'est pas en Accès complet : il ne pourra pas modifier de fichiers.",
    'config.restrictedAgentLink': "Modifier l'accès du workflow",
    'config.fullAccessForcedInContainer': 'Sous Docker, Codex tourne sans confinement à tous les niveaux : son bac à sable ne fonctionne pas dans le conteneur ; les projets ouverts en lecture ne sont protégés que par une consigne.',
    'wf.blockerReason.native_full_access_required': "l'agent doit être activé",
    'access.restricted.codexContainer': 'Sous Docker, Codex tourne sans confinement à tous les niveaux : il peut modifier les projets ouverts en lecture.',
  },
  en: {
    'config.restrictedStep': 'This agent is not at Full access: it cannot edit files.',
    'config.restrictedAgentLink': "Change the workflow's access",
    'config.fullAccessForcedInContainer': "Under Docker, Codex runs unconfined at every level: its sandbox does not work in the container; projects opened for reading are protected by an instruction only.",
    'wf.blockerReason.native_full_access_required': 'the agent must be enabled',
    'access.restricted.codexContainer': 'Under Docker, Codex runs unconfined at every level: it can edit projects opened for reading.',
  },
} as const;

describe('access sentences outside the room panel (KT-2451)', () => {
  for (const locale of ['fr', 'en'] as const) {
    it(`words each sentence as the launch enforces it in ${locale}`, () => {
      for (const [key, text] of Object.entries(WORDS[locale])) {
        expect(t(locale, key), key).toBe(text);
      }
    });

    it(`says Codex under Docker runs unconfined, beside the agents held back, in ${locale}`, () => {
      const label = (agent: string) => (agent === 'ClaudeCode' ? 'Claude Code' : agent);
      const text = restrictedAgentsText((key, ...args) => t(locale, key, ...args), ['ClaudeCode'], label, { codexInContainer: true });
      expect(text).toContain(t(locale, 'access.restricted.agent', 'Claude Code'));
      expect(text).toContain(WORDS[locale]['access.restricted.codexContainer']);
      expect(restrictedAgentsText((key, ...args) => t(locale, key, ...args), ['ClaudeCode'], label))
        .not.toContain(WORDS[locale]['access.restricted.codexContainer']);
    });
  }

  it('says an unconfined agent is unconfined, not at Full access, at every level', () => {
    expect(t('fr', 'access.projects.agents.unconfined')).toContain('(sans confinement)');
    expect(t('en', 'access.projects.agents.unconfined')).toContain('(unconfined)');
    for (const locale of [en, es, fr, zh]) {
      expect(locale['access.projects.agents.unconfined']).not.toMatch(/accès complet|full access|acceso completo|acceso total|完全访问/i);
    }
  });

  it('says what a workflow step below Accès complet can do, and what its opened projects give it', () => {
    expect(t('fr', 'access.panel.introWorkflow')).toContain("En dessous de l'Accès complet, une étape Claude Code ou Codex ne modifie des fichiers que si « Peut modifier les fichiers » est coché");
    expect(t('en', 'access.panel.introWorkflow')).toContain('Below Full access, a Claude Code or Codex step edits files only when “May edit files” is ticked');
    expect(t('fr', 'wf.scopeHint')).toContain("par les outils de Kronn");
    expect(t('en', 'wf.scopeHint')).toContain("through Kronn's tools");
    expect(t('fr', 'access.projects.titleWorkflow')).toBe('Projets que ce workflow lit ou planifie');
    expect(t('en', 'access.projects.titleWorkflow')).toBe('Projects this workflow reads or plans in');
  });

  it('names who keeps an opened project closed in the raise dialog', () => {
    expect(t('fr', 'trust.risk.room_scope_read')).toContain('Codex sous Docker');
    expect(t('en', 'trust.risk.room_scope_read')).toContain('Codex under Docker');
    expect(t('fr', 'trust.risk.host_access')).toContain('les modèles HTTP gardent les outils de fichiers de Kronn');
    expect(t('en', 'trust.risk.host_access')).toContain("HTTP models keep Kronn's file tools");
  });

  // Every sentence on what an opened project gives names the agents nothing
  // holds and Codex on a machine with no sandbox, which reads the disk as it is.
  const EXCEPTIONS = {
    fr: {
      'disc.scopeReadAllows': "Lit ce projet : ses tâches, discussions, runs et Artifacts, et ses fichiers en lecture seule (pas ses fichiers .env ni ses identifiants). Un agent en Accès complet, ou Codex sous Docker (sans confinement), n'est retenu que par une consigne ; en dessous de l'Accès complet, Codex sur une machine sans bac à sable lit le disque tel quel, secrets compris, et ne modifie rien.",
      'disc.scopePlanAllows': "Planifie dans ce projet : crée et modifie ses tâches. Ses fichiers restent en lecture seule (pas ses fichiers .env ni ses identifiants). Un agent en Accès complet, ou Codex sous Docker (sans confinement), n'est retenu que par une consigne ; en dessous de l'Accès complet, Codex sur une machine sans bac à sable lit le disque tel quel, secrets compris, et ne modifie rien.",
      'disc.scopeCodeAllows': "Planifie et modifie les fichiers de ce projet comme les siens, dans son checkout. Une fois le projet ouvert, sa ligne indique quels agents de cette discussion peuvent le modifier. Ses fichiers .env, réglages de plugins et identifiants restent fermés, ainsi que ses réglages et ses hooks Git et ses réglages d’agents (.claude, .cursor, fichiers d’instructions) ; un agent en Accès complet, ou Codex sous Docker, reçoit seulement la consigne de ne pas y toucher, et en dessous de l'Accès complet, Codex sur une machine sans bac à sable les lit tels quels et ne modifie rien.",
      'trust.risk.room_scope_read': "Un agent lit les tâches, discussions, runs et Artifacts de vos autres dépôts, et leurs fichiers en lecture seule. Leurs identifiants restent fermés aux agents confinés ; un agent passé seul en Accès complet et Codex sous Docker ne sont retenus que par une consigne, et Codex sur une machine sans bac à sable lit le disque tel quel, secrets compris.",
      'access.projects.hint': "La discussion travaille dans son projet. Ouvrez-lui d'autres projets en lecture ou en modification ; leurs identifiants et leurs réglages d'API restent fermés aux agents confinés. Un agent en Accès complet, ou Codex sous Docker, n'est retenu que par une consigne ; en dessous de l'Accès complet, Codex sur une machine sans bac à sable lit le disque tel quel, secrets compris, et ne modifie rien. Sur macOS, le shell de Claude Code et de Codex lit aussi les projets non ouverts, secrets masqués ; sous Linux avec bubblewrap, ils lui restent fermés.",
      'access.projects.agents.codex_sandbox': "le lit, ainsi que tout le disque tel quel, secrets compris, et ne modifie rien : cette machine n'a pas de bac à sable pour Codex en dessous de l'Accès complet.",
      'wf.scopeHint': "Les étapes des runs de ce workflow peuvent aussi lire ces projets par les outils de Kronn (tâches, discussions, runs, Artifacts), ou écrire leur planning ; ce périmètre n'ouvre aucun de leurs fichiers, ni leurs identifiants et réglages d’API. Une étape en Accès complet, ou Codex sous Docker, n'est retenue que par une consigne ; en dessous de l'Accès complet, Codex sur une machine sans bac à sable lit le disque tel quel, secrets compris, et ne modifie rien. Enregistrer vaut validation ; toute modification du workflow la suspend jusqu’à ce que vous revalidiez.",
      'access.restricted.codexContainerWorkflow': "Sous Docker, Codex tourne sans confinement à tous les niveaux : il peut modifier le projet de ce workflow et les autres dépôts montés dans le conteneur, et lit le disque tel quel.",
    },
    en: {
      'disc.scopeReadAllows': 'Reads this project: its tasks, discussions, runs and Artifacts, and its files read-only (not its .env files or credentials). An agent at Full access, or Codex under Docker (unconfined), is held back by an instruction only; below Full access, Codex on a machine with no sandbox reads the disk as it is, secrets included, and edits nothing.',
      'disc.scopePlanAllows': 'Plans in this project: creates and edits its tasks. Its files stay read-only (not its .env files or credentials). An agent at Full access, or Codex under Docker (unconfined), is held back by an instruction only; below Full access, Codex on a machine with no sandbox reads the disk as it is, secrets included, and edits nothing.',
      'disc.scopeCodeAllows': 'Plans and edits this project’s files like its own, in its checkout. Once the project is open, its line says which agents of the discussion can edit it. Its .env files, plugin settings and credentials stay closed, and so do its Git settings and hooks and its agent settings (.claude, .cursor, instruction files); an agent at Full access, or Codex under Docker, is only told to leave them alone, and below Full access, Codex on a machine with no sandbox reads them as they are and edits nothing.',
      'trust.risk.room_scope_read': "An agent reads your other repositories' tasks, discussions, runs and Artifacts, and their files read-only. Their credentials stay closed to confined agents; an agent raised to Full access on its own and Codex under Docker are held back by an instruction only, and Codex on a machine with no sandbox reads the disk as it is, secrets included.",
      'access.projects.hint': "The discussion works in its own project. Open other projects to it for reading or for edits; their credentials and API settings stay closed to confined agents. An agent at Full access, or Codex under Docker, is held back by an instruction only; below Full access, Codex on a machine with no sandbox reads the disk as it is, secrets included, and edits nothing. On macOS, Claude Code's and Codex's shell also reads the projects not opened, secrets hidden; on Linux with bubblewrap, they stay closed to it.",
      'access.projects.agents.codex_sandbox': 'reads it, and the whole disk as it is, secrets included, and edits nothing: this machine has no sandbox for Codex below Full access.',
      'wf.scopeHint': "The steps of this workflow's runs may also read these projects through Kronn's tools (tasks, discussions, runs, Artifacts), or write their tasks; this scope opens none of their files, nor their credentials and API settings. A step at Full access, or Codex under Docker, is held back by an instruction only; below Full access, Codex on a machine with no sandbox reads the disk as it is, secrets included, and edits nothing. Saving is your validation; any change to the workflow suspends it until you validate again.",
      'access.restricted.codexContainerWorkflow': "Under Docker, Codex runs unconfined at every level: it can edit this workflow's project and the other repositories the container mounts, and reads the disk as it is.",
    },
  } as const;

  for (const locale of ['fr', 'en'] as const) {
    it(`never promises an opened project's secrets stay closed where nothing closes them, in ${locale}`, () => {
      for (const [key, text] of Object.entries(EXCEPTIONS[locale])) {
        expect(t(locale, key), key).toBe(text);
      }
    });
  }

  it('names the same exceptions in Spanish and Chinese', () => {
    for (const locale of [es, zh]) {
      for (const key of ['disc.scopeReadAllows', 'disc.scopePlanAllows', 'disc.scopeCodeAllows', 'trust.risk.room_scope_read', 'access.projects.hint']) {
        expect(locale[key], key).toContain('Docker');
        // The hint names Codex's shell on macOS too.
        expect((locale[key].match(/Codex/g) ?? []).length, key).toBe(key === 'access.projects.hint' ? 3 : 2);
      }
      expect(locale['access.projects.hint']).toContain('bubblewrap');
      expect((locale['wf.scopeHint'].match(/Codex/g) ?? []).length).toBe(2);
      expect(locale['wf.scopeHint']).toContain('Docker');
      expect(locale['access.restricted.codexContainerWorkflow']).toContain('Docker');
    }
    expect(es['access.projects.agents.codex_sandbox']).toContain('secretos incluidos');
    expect(zh['access.projects.agents.codex_sandbox']).toContain('包括机密');
  });

  it("says an HTTP step reaches its own project through Kronn's file tools", () => {
    expect(t('fr', 'access.panel.introWorkflow')).toContain('un modèle HTTP n\'atteint que son projet, par les outils de fichiers de Kronn.');
    expect(t('en', 'access.panel.introWorkflow')).toContain("an HTTP model reaches its own project only, through Kronn's file tools.");
    expect(es['access.panel.introWorkflow']).toContain('con las herramientas de archivos de Kronn.');
    expect(zh['access.panel.introWorkflow']).toContain('Kronn 的文件工具');
  });

  it('keeps the level names and drops what no longer exists in every locale', () => {
    for (const key of ['access.projects.agents.unconfined', 'access.projects.agents.codex_sandbox', 'wf.blockerReason.native_full_access_required']) {
      expect(es[key], key).not.toMatch(/acceso completo/i);
    }
    expect(es['wf.blockerReason.native_full_access_required']).toBe('el agente debe estar activado');
    expect(zh['wf.blockerReason.native_full_access_required']).toBe('代理需要先启用');
    expect(zh['access.projects.needsProject']).not.toContain('快捷操作 和');
    for (const locale of [en, es, fr, zh]) {
      expect(locale['access.projects.agents.native_broker']).toBeUndefined();
    }
  });
});
