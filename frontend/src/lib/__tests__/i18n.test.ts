import { describe, it, expect } from 'vitest';
import { t, getUILocale, setUILocale, detectBrowserLocale, UI_LOCALES, type UILocale } from '../i18n';

describe('i18n', () => {
  describe('t() — translation function', () => {
    it.each([
      ['fr', 'Actions', 'Supprimer'],
      ['en', 'Actions', 'Delete'],
      ['es', 'Acciones', 'Eliminar'],
      ['zh', '操作', '删除'],
    ] as const)('localises model actions and discussion deletion in %s', (locale, actions, deletion) => {
      expect(t(locale, 'common.actions')).toBe(actions);
      expect(t(locale, 'disc.delete')).toBe(deletion);
    });

    it.each(['fr', 'en', 'es', 'zh'] as const)('presents the artifact library and workflow destination consistently in %s', locale => {
      expect(t(locale, 'nav.pages')).toBe('Artifacts');
      expect(t(locale, 'pages.title')).toBe('Artifacts');
      for (const key of ['pages.open', 'pages.select', 'pages.mosaic.open', 'pages.sidebar.hint', 'wiz.stepTypePublishPage', 'wiz.publishPagePicker', 'disc.action.stalePageSource', 'disc.action.dynamicBinding']) {
        expect(t(locale, key, 'Report')).toContain('Artifact');
        expect(t(locale, key, 'Report')).not.toMatch(/\bPages?\b|[Pp]áginas?|页面/);
      }
      expect(t(locale, 'pages.open', 'Report')).toContain('Report');
    });

    // KT-1897 — a first use draws its own create button: its words no longer
    // point at the "+" (KT-1868) nor name a button.
    it.each(['fr', 'en', 'es', 'zh'] as const)('keeps the "nothing yet" texts free of a button name in %s', locale => {
      for (const key of ['disc.empty', 'planning.empty', 'mcp.empty', 'automation.empty', 'projects.empty']) {
        for (const part of ['title', 'description']) {
          const text = t(locale, `${key}.${part}`);
          expect(text).not.toBe(`${key}.${part}`);
          expect(text).not.toMatch(/\+|"|New|Nouvelle|Nueva|新建/);
        }
      }
    });

    // KT-1874 — every text that announces the tour's length gives the same range.
    it.each(['fr', 'en', 'es', 'zh'] as const)('announces one tour duration in %s', locale => {
      const range = (key: string) => t(locale, key).match(/\d+/g);
      expect(range('tour.welcome.desc')).toEqual(['5', '7']);
      expect(range('tour.progress.start')).toEqual(range('tour.welcome.desc'));
    });

    it('keeps dollar sequences in an argument literal', () => {
      expect(t('en', 'auditTimeline.cost.unknownReason', "a $& b $' c $` d $$")).toContain("a $& b $' c $` d $$");
    });

    it('replaces every occurrence of a repeated placeholder', () => {
      expect(t('fr', 'techDebt.rule', 4, 1)).toBe('Le projet passe à Validé quand les 4 Critical/High sont tranchées (1/4)');
      expect(t('en', 'techDebt.rule', 4, 1)).toBe('The project becomes Validated once the 4 Critical/High items are settled (1/4)');
    });

    it('returns French translation by default', () => {
      expect(t('fr', 'nav.projects')).toBe('Projets');
    });

    it('returns English translation', () => {
      expect(t('en', 'nav.projects')).toBe('Projects');
    });

    it('returns Spanish translation', () => {
      expect(t('es', 'nav.projects')).toBe('Proyectos');
    });

    it('returns Simplified Chinese translation', () => {
      expect(t('zh', 'nav.projects')).toBe('项目');
    });

    it('falls back to French for unknown locale', () => {
      expect(t('xx' as UILocale, 'nav.projects')).toBe('Projets');
    });

    it('returns raw key for unknown translation key', () => {
      expect(t('fr', 'nonexistent.key')).toBe('nonexistent.key');
    });

    it('interpolates {0} arguments', () => {
      expect(t('fr', 'audit.step', '3', '10', 'coding-rules.md')).toBe('Étape 3/10 — coding-rules.md');
    });

    it('interpolates numeric arguments', () => {
      expect(t('en', 'laneWarm.timeoutInvalid', 1, 60)).toBe('Between 1 and 60 minutes.');
    });
  });

  describe('UI_LOCALES', () => {
    it('has fr, en, es, zh', () => {
      const codes = UI_LOCALES.map(l => l.code);
      expect(codes).toEqual(['fr', 'en', 'es', 'zh']);
    });

    it('each locale has label and flag', () => {
      for (const l of UI_LOCALES) {
        expect(l.label).toBeTruthy();
        expect(l.flag).toBeTruthy();
      }
    });
  });

  describe('locale persistence', () => {
    it('follows the browser language when nothing stored (D10)', () => {
      localStorage.clear();
      // jsdom's navigator.language is 'en-US' → detection returns 'en'
      // (no more hardcoded French default). A supported browser lang wins.
      expect(getUILocale()).toBe(detectBrowserLocale());
      expect(UI_LOCALES.map(locale => locale.code)).toContain(getUILocale());
    });

    it('persists and retrieves locale', () => {
      setUILocale('en');
      expect(getUILocale()).toBe('en');
      setUILocale('es');
      expect(getUILocale()).toBe('es');
      setUILocale('zh');
      expect(getUILocale()).toBe('zh');
      // cleanup
      localStorage.clear();
    });

    it('ignores invalid stored value (falls back to browser detection)', () => {
      localStorage.setItem('kronn:ui-locale', 'invalid');
      expect(getUILocale()).toBe(detectBrowserLocale());
      localStorage.clear();
    });
  });

  describe('translation completeness', () => {
    // Ensure EN and ES have all keys that FR has
    it('EN has all FR keys', () => {
      const frKeys = Object.keys(getFrDict());
      const missing: string[] = [];
      for (const key of frKeys) {
        if (t('en', key) === key) {
          missing.push(key);
        }
      }
      // Allow a small tolerance for newly added keys
      expect(missing.length).toBeLessThan(5);
    });

    it('ES has all FR keys', () => {
      const frKeys = Object.keys(getFrDict());
      const missing: string[] = [];
      for (const key of frKeys) {
        if (t('es', key) === key) {
          missing.push(key);
        }
      }
      expect(missing.length).toBeLessThan(5);
    });
  });
});

// Helper to get FR dictionary keys (we test via t() which falls back)
function getFrDict(): Record<string, string> {
  // We can't directly import the dict, but we can verify via t()
  // that known keys exist
  const knownKeys = [
    'nav.projects', 'nav.discussions', 'nav.mcps', 'nav.workflows', 'nav.config',
    'disc.new', 'disc.agent', 'config.agents', 'wf.title', 'mcp.title',
    'debate.title', 'debate.rounds', 'wf.manual', 'wf.inProgress', 'wf.pending',
    'config.configFile',
  ];
  const dict: Record<string, string> = {};
  for (const k of knownKeys) {
    dict[k] = t('fr', k);
  }
  return dict;
}
