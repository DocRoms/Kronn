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
    expect(t('fr', 'access.panel.introWorkflow')).toContain("En dessous de l'Accès complet, une étape Claude Code ou Codex ne modifie aucun fichier, pas même ceux de son projet");
    expect(t('en', 'access.panel.introWorkflow')).toContain('Below Full access, a Claude Code or Codex step edits no file, not even in its own project');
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
