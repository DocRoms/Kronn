// KT-1879 — the glossary and the French register, checked on the locale files.
//
// Existing labels are not rewritten here: `terms-baseline.json` records each
// label that already uses a synonym (hash of its text + what it breaks), and
// the check fails only on a new label, or on a touched one, that does. The
// French register (KT-2144) has no baseline: any « tu » form fails.

import { describe, expect, it } from 'vitest';
// @ts-expect-error no declaration file for the check script
import * as termsRaw from '../../../scripts/i18n-terms.mjs';
import glossaryJson from '../i18n/glossary.json';
import baselineJson from '../i18n/terms-baseline.json';
import { dictionaries } from '../i18n/testing';

type Dicts = Record<string, Record<string, string>>;
type Baseline = {
  version: number;
  counts: Record<string, Record<string, Record<string, number>>>;
  labels: Record<string, Record<string, string[]>>;
};
type Failure = { locale: string; key: string; reason: 'new' | 'touched' | 'new-violation' | 'register' | 'unknown-key'; violations: string[] };
type Report = { failures: Failure[]; resolved: string[]; counts: Baseline['counts'] };
type Glossary = typeof glossaryJson;

const terms = termsRaw as {
  LOCALES: string[];
  hashLabel: (text: string) => string;
  compileGlossary: (g: unknown) => unknown;
  validateGlossary: (g: unknown) => string[];
  findViolations: (compiled: unknown, locale: string, text: string, key?: string) => string[];
  buildBaseline: (args: { dictionaries: Dicts; glossary: unknown; previous?: Baseline; acceptNew?: boolean }) => Baseline;
  checkTerms: (args: { dictionaries: Dicts; glossary: unknown; baseline: Baseline }) => Report;
  serializeBaseline: (b: Baseline) => string;
  formatReport: (r: Report) => string;
};

const glossary = glossaryJson as Glossary;
const compiled = terms.compileGlossary(glossary);
const violations = (locale: string, text: string) => terms.findViolations(compiled, locale, text);

describe('glossary file', () => {
  it('is valid: one term per concept in en, fr, es and zh, compilable synonyms, no term flagged as its own synonym', () => {
    expect(terms.validateGlossary(glossary)).toEqual([]);
  });

  it('records the owner decisions', () => {
    expect(glossary.register.fr.use).toBe('vous');
    expect(glossary.register.zh.use).toBe('您');
    const byId = Object.fromEntries(glossary.concepts.map(c => [c.id, c]));
    expect(byId['main-agent'].terms).toEqual({ en: 'main agent', fr: 'agent principal', es: 'agente principal', zh: '主代理' });
    expect(byId['task'].terms.fr).toBe('tâche');
    expect(byId['settings'].terms.fr).toBe('réglages');
    expect(byId['quick-action'].types).toEqual({ api: 'API', cli: 'CLI' });
  });

  it('proposes a distinct term for each use of the homonym « principal », none equal to « agent principal »', () => {
    const uses = glossary.homonyms.find(h => h.word === 'principal')!.uses;
    expect(uses.map(u => u.id)).toEqual(['reviewing-agent', 'step-agent']);
    for (const locale of terms.LOCALES as Array<'en' | 'fr' | 'es' | 'zh'>) {
      const proposals = uses.map(u => u.proposal[locale]);
      expect(new Set(proposals).size, locale).toBe(2);
      const main = glossary.concepts.find(c => c.id === 'main-agent')!.terms[locale];
      expect(proposals, locale).not.toContain(main);
    }
  });

  it('rejects a concept without a term in one locale and a synonym that does not compile', () => {
    const broken = {
      ...glossary,
      concepts: [
        { id: 'x', terms: { en: 'x', fr: 'x', es: 'x' }, synonyms: { fr: ['('] } },
        { id: 'y', terms: { en: 'run', fr: 'run', es: 'run', zh: 'run' }, synonyms: { en: ['runs?'] } },
      ],
    };
    const errors = terms.validateGlossary(broken).join('\n');
    expect(errors).toMatch(/x.*zh/);
    expect(errors).toMatch(/x.*fr.*\(/);
    expect(errors).toMatch(/y.*en.*own synonym/);
  });
});

describe('findViolations', () => {
  it('reports a synonym of a glossary term, whole words only', () => {
    expect(violations('fr', 'Ouvrir la conversation')).toEqual(['term:discussion:conversations?']);
    expect(violations('fr', 'Ouvrir la discussion')).toEqual([]);
    expect(violations('en', 'Open the room')).toEqual(['term:discussion:rooms?']);
    expect(violations('en', 'Open the bathrooms')).toEqual([]);
  });

  it('reports the owner synonyms of « agent principal » in every locale', () => {
    expect(violations('fr', "Désactiver l'agent de discussion")).toEqual(['term:main-agent:agents? de discussion']);
    expect(violations('fr', 'Ce message part à l’agent de la discussion')).toEqual(['term:main-agent:agents? de la discussion']);
    expect(violations('en', 'Disable the discussion agent')).toEqual(['term:main-agent:discussion agents?']);
    expect(violations('es', 'Desactivar el agente de la discusión')).toEqual(['term:main-agent:agentes? de la discusión']);
    expect(violations('zh', '禁用讨论代理')).toEqual(['term:main-agent:讨论代理']);
    expect(violations('fr', "Désactiver l'agent principal")).toEqual([]);
  });

  it('reports « Live Page » and its forms as a synonym of Artifact (KT-2143)', () => {
    expect(violations('en', 'Open the Live Page')).toEqual(['term:artifact:live pages?']);
    expect(violations('en', 'Two live pages')).toEqual(['term:artifact:live pages?']);
    expect(violations('fr', 'Ouvrir la Page Live')).toEqual(['term:artifact:pages? live']);
    expect(violations('fr', 'Une page vivante')).toEqual(['term:artifact:pages? vivantes?']);
    expect(violations('es', 'Abrir la Live Page')).toEqual(['term:artifact:live pages?']);
    expect(violations('zh', '打开 Live Page')).toEqual(['term:artifact:live pages?']);
    expect(violations('en', 'Open the Artifact')).toEqual([]);
    expect(violations('en', 'The live-page sandbox and live_page rows')).toEqual([]);
  });

  it('ignores paths, identifiers, hyphenated words, code and templates', () => {
    expect(violations('fr', 'Chemin : /Users/vous/Repos/mon-projet')).toEqual([]);
    expect(violations('fr', 'Contexte cross-repo et repo-map')).toEqual([]);
    expect(violations('fr', 'Lancez un dry-run')).toEqual([]);
    expect(violations('fr', 'Tapez `git worktree add` puis {{state.run}}')).toEqual([]);
    expect(violations('fr', 'Voir https://example.com/run/repo')).toEqual([]);
    expect(violations('zh', '已完成的 step_done 事件')).toEqual([]);
  });

  it('skips a match that overlaps an allowed phrase (case-sensitive)', () => {
    expect(violations('fr', 'Ouvrez l’onglet Automatisation')).toEqual([]);
    expect(violations('fr', 'Créer une automatisation')).toEqual(['term:workflow:automatisations?']);
    expect(violations('fr', 'via le MCP kronn-internal')).toEqual([]);
    expect(violations('fr', 'Les MCP liés')).toEqual(['term:plugin:MCPs?']);
    expect(violations('zh', '关闭对话框')).toEqual([]);
  });

  it('reports « tu » forms in French and nothing else, under the register rule', () => {
    expect(violations('fr', 'Décris ton besoin')).toEqual(['register:fr:ton', 'register:fr:Décris']);
    expect(violations('fr', 'Comment veux-tu décrire ton API ?')).toEqual(['register:fr:tu', 'register:fr:ton']);
    expect(violations('fr', 'Un agent relit tes réponses et te demande')).toEqual(['register:fr:te', 'register:fr:tes']);
    expect(violations('fr', 'Il t’aide')).toEqual(["register:fr:t(?=['’])"]);
    expect(violations('fr', 'Décrivez votre besoin')).toEqual([]);
    expect(violations('fr', 'Garder le même ton, régler le ton')).toEqual([]);
    expect(violations('fr', 'Tests et statuts')).toEqual([]);
    expect(violations('en', 'Tell me what you need')).toEqual([]);
  });

  it('reports a « tu » imperative where a sentence, a list item or a clause starts', () => {
    expect(violations('fr', 'Vérifie la syntaxe.')).toEqual(['register:fr:Vérifie']);
    expect(violations('fr', 'Échec. Choisis une autre version.')).toEqual(['register:fr:Choisis']);
    expect(violations('fr', 'Diagramme illisible — vérifie la syntaxe')).toEqual(['register:fr:Vérifie']);
    expect(violations('fr', 'Étapes :\n- Cherche les secrets')).toEqual(['register:fr:Cherche']);
    expect(violations('fr', 'Ouvre le workflow, puis crée-les et modifie-la.')).toEqual(["register:fr:\\p{L}+(?<!ez|es)-(?:le|la|les|en|lui|leur|moi)"]);
    expect(violations('fr', 'Kronn vérifie la syntaxe puis choisis')).toEqual([]);
    expect(violations('fr', 'Vérifiez la syntaxe, puis créez-les et dites-le.')).toEqual([]);
    expect(violations('fr', 'Les logs pré-remplis (supprime la discussion)')).toEqual([]);
  });
});

describe('checkTerms against a baseline', () => {
  const glossaryMini = {
    version: 1,
    register: { fr: { use: 'vous', forbidden: ['tu', 'ton'], allow: [] } },
    concepts: [
      {
        id: 'discussion',
        terms: { en: 'discussion', fr: 'discussion', es: 'discusión', zh: '讨论' },
        synonyms: { en: ['conversations?'], fr: ['conversations?'], es: [], zh: [] },
      },
    ],
  };
  const before: Dicts = {
    fr: { 'a.old': 'Une conversation', 'a.ok': 'Une discussion', 'a.old2': 'Deux conversations' },
    en: { 'a.old': 'A conversation', 'a.ok': 'A discussion', 'a.old2': 'Two conversations' },
    es: {}, zh: {},
  };
  const baseline = terms.buildBaseline({ dictionaries: before, glossary: glossaryMini, acceptNew: true });

  it('records each breaking label with the hash of its text, and the count per cluster', () => {
    expect(baseline.labels['fr']).toEqual({
      'a.old': [terms.hashLabel('Une conversation'), 'term:discussion:conversations?'],
      'a.old2': [terms.hashLabel('Deux conversations'), 'term:discussion:conversations?'],
    });
    expect(baseline.counts['fr']).toEqual({ discussion: { 'conversations?': 2 } });
    expect(baseline.counts['en']).toEqual({ discussion: { 'conversations?': 2 } });
  });

  it('passes while the recorded labels are untouched', () => {
    expect(terms.checkTerms({ dictionaries: before, glossary: glossaryMini, baseline }).failures).toEqual([]);
  });

  it('fails on a new label that uses a synonym or « tu »', () => {
    const after = { ...before, fr: { ...before['fr'], 'a.new': 'Nouvelle conversation', 'a.new2': 'Tu peux' } };
    const { failures } = terms.checkTerms({ dictionaries: after, glossary: glossaryMini, baseline });
    expect(failures).toEqual([
      { locale: 'fr', key: 'a.new', reason: 'new', violations: ['term:discussion:conversations?'] },
      { locale: 'fr', key: 'a.new2', reason: 'register', violations: ['register:fr:tu'] },
    ]);
  });

  it('fails on a touched label that still breaks a rule, passes once it is fixed', () => {
    const touched = { ...before, fr: { ...before['fr'], 'a.old': 'Une longue conversation' } };
    expect(terms.checkTerms({ dictionaries: touched, glossary: glossaryMini, baseline }).failures).toEqual([
      { locale: 'fr', key: 'a.old', reason: 'touched', violations: ['term:discussion:conversations?'] },
    ]);
    const fixed = { ...before, fr: { ...before['fr'], 'a.old': 'Une discussion', 'a.old2': 'Deux discussions' } };
    const report = terms.checkTerms({ dictionaries: fixed, glossary: glossaryMini, baseline });
    expect(report.failures).toEqual([]);
    expect(report.resolved).toEqual(['fr a.old', 'fr a.old2']);
  });

  it('fails when a glossary change finds a new violation in an untouched label', () => {
    const discussion = glossaryMini.concepts[0];
    const wider = { ...glossaryMini, concepts: [{ ...discussion, synonyms: { ...discussion.synonyms, fr: ['conversations?', 'une'] } }] };
    const { failures } = terms.checkTerms({ dictionaries: before, glossary: wider, baseline });
    expect(failures.map(f => [f.key, f.reason, f.violations])).toEqual([
      ['a.old', 'new-violation', ['term:discussion:conversations?', 'term:discussion:une']],
      ['a.ok', 'new', ['term:discussion:une']],
    ]);
  });

  it('refreshing the baseline without acceptNew drops resolved labels but never records a new one', () => {
    const after = { ...before, fr: { 'a.old': 'Une discussion', 'a.ok': 'Une discussion', 'a.old2': 'Deux conversations', 'a.new': 'Trois conversations' } };
    const next = terms.buildBaseline({ dictionaries: after, glossary: glossaryMini, previous: baseline });
    expect(Object.keys(next.labels['fr'])).toEqual(['a.old2']);
    expect(terms.checkTerms({ dictionaries: after, glossary: glossaryMini, baseline: next }).failures.map(f => f.key)).toEqual(['a.new']);
  });

  it('serializes one label per line, sorted, so a diff shows what changed', () => {
    const text = terms.serializeBaseline(baseline);
    expect(JSON.parse(text)).toEqual(baseline);
    expect(text).toContain(`      "a.old": ["${terms.hashLabel('Une conversation')}","term:discussion:conversations?"],\n`);
  });

  it('names the glossary, the baseline and the command in a failure report', () => {
    const after = { ...before, fr: { ...before['fr'], 'a.new': 'Nouvelle conversation' } };
    const out = terms.formatReport(terms.checkTerms({ dictionaries: after, glossary: glossaryMini, baseline }));
    expect(out).toContain("fr 'a.new' (new): term:discussion:conversations?");
    expect(out).toContain('glossary.json');
    expect(out).toContain('docs/conventions/ui-text.md');
  });
});

describe('the French register has no baseline', () => {
  const glossaryReg = {
    version: 1,
    register: {
      fr: { use: 'vous', forbidden: ['tu', 'ton'], allow: [], imperatives: ['Vérifie'], allowKeys: { 'a.desc': 'the button verifies' } },
    },
    concepts: [],
  };
  const dicts = (fr: Record<string, string>): Dicts => ({ fr, en: {}, es: {}, zh: {} });

  it('fails on a « tu » label even when the baseline records it, and never records one', () => {
    const recorded: Baseline = {
      version: 1,
      counts: {},
      labels: { fr: { 'a.tu': [terms.hashLabel('Vérifie ton besoin'), 'register:fr:ton', 'register:fr:Vérifie'] }, en: {}, es: {}, zh: {} },
    };
    const report = terms.checkTerms({ dictionaries: dicts({ 'a.tu': 'Vérifie ton besoin' }), glossary: glossaryReg, baseline: recorded });
    expect(report.failures).toEqual([
      { locale: 'fr', key: 'a.tu', reason: 'register', violations: ['register:fr:ton', 'register:fr:Vérifie'] },
    ]);
    const accepted = terms.buildBaseline({ dictionaries: dicts({ 'a.tu': 'Vérifie ton besoin' }), glossary: glossaryReg, acceptNew: true });
    expect(accepted.labels['fr']).toEqual({});
  });

  it('passes a key of the allow-list, and only that key', () => {
    const empty = terms.buildBaseline({ dictionaries: dicts({}), glossary: glossaryReg, acceptNew: true });
    const report = terms.checkTerms({
      dictionaries: dicts({ 'a.desc': 'Vérifie chaque citation.', 'a.other': 'Vérifie chaque citation.' }),
      glossary: glossaryReg,
      baseline: empty,
    });
    expect(report.failures.map(f => f.key)).toEqual(['a.other']);
  });

  it('rejects an allow-list entry without a reason', () => {
    const noReason = { ...glossary, register: { fr: { ...glossary.register.fr, allowKeys: { 'a.key': ' ' } } } };
    expect(terms.validateGlossary(noReason).join('\n')).toMatch(/allowKeys 'a.key' has no reason/);
  });

  it('fails the shipped French file once a « tu » string is put back in it', () => {
    const fr = { ...(dictionaries.fr as Record<string, string>), 'mermaid.parseError': 'Impossible de rendre ce diagramme — vérifie la syntaxe.' };
    const report = terms.checkTerms({ dictionaries: { ...(dictionaries as Dicts), fr }, glossary, baseline: baselineJson as Baseline });
    expect(report.failures).toEqual([
      { locale: 'fr', key: 'mermaid.parseError', reason: 'register', violations: ['register:fr:Vérifie'] },
    ]);
  });
});

describe('the Chinese register: « 您 », never « 你 » (KT-2341)', () => {
  it('reports « 你 » anywhere in a zh label: inside a word, and in prose glued to a URL', () => {
    expect(violations('zh', '你的项目')).toEqual(['register:zh:你']);
    expect(violations('zh', '您好！请确认你已审阅。')).toEqual(['register:zh:你']);
    expect(violations('zh', '请打开 http://127.0.0.1）以恢复你的密钥')).toEqual(['register:zh:你']);
    expect(violations('zh', 'KRONN_PUBLIC_ORIGIN=https://你的地址')).toEqual(['register:zh:你']);
    expect(violations('zh', '您好！请确认您已审阅您的项目。')).toEqual([]);
  });

  it('refuses « 你 » in a shipped zh UI label, never in an agent prompt key, and passes « 您 »', () => {
    const zh = dictionaries.zh as Record<string, string>;
    const check = (next: Record<string, string>) =>
      terms.checkTerms({ dictionaries: { ...(dictionaries as Dicts), zh: next }, glossary, baseline: baselineJson as Baseline }).failures;
    // Each allowed prompt key does say « 你 »: the allow-list is what lets it through.
    for (const key of Object.keys(glossary.register.zh.allowKeys)) expect(zh[key], key).toMatch(/你/);
    expect(check(zh)).toEqual([]);
    expect(check({ ...zh, 'trust.proof.recoveryTitle': '你的 10 个备用代码' })).toEqual([
      { locale: 'zh', key: 'trust.proof.recoveryTitle', reason: 'register', violations: ['register:zh:你'] },
    ]);
    expect(check({ ...zh, 'trust.proof.recoveryTitle': '您的 10 个备用代码' })).toEqual([]);
  });
});

describe('the shipped locales', () => {
  it('add no synonym and no « tu » beyond the recorded baseline', () => {
    const report = terms.checkTerms({ dictionaries: dictionaries as Dicts, glossary, baseline: baselineJson as Baseline });
    expect(report.failures, terms.formatReport(report)).toEqual([]);
  });

  it('keep the baseline in step: no recorded label has been fixed without refreshing it', () => {
    const report = terms.checkTerms({ dictionaries: dictionaries as Dicts, glossary, baseline: baselineJson as Baseline });
    expect(report.resolved, 'run node frontend/scripts/i18n-terms.mjs --update-baseline').toEqual([]);
  });

  it('fail once « Live Pages » is put back in a label', () => {
    const en = { ...(dictionaries.en as Record<string, string>), 'pages.title': 'Live Pages' };
    const report = terms.checkTerms({ dictionaries: { ...(dictionaries as Dicts), en }, glossary, baseline: baselineJson as Baseline });
    expect(report.failures).toEqual([
      { locale: 'en', key: 'pages.title', reason: 'new', violations: ['term:artifact:live pages?'] },
    ]);
  });

  it('records the count per cluster that the baseline holds', () => {
    const recount = terms.buildBaseline({ dictionaries: dictionaries as Dicts, glossary, previous: baselineJson as Baseline });
    expect(recount.counts).toEqual((baselineJson as Baseline).counts);
  });
});

describe('a concept that holds for some keys only (KT-2353)', () => {
  const scoped = (keys: unknown) => ({
    version: 1,
    concepts: [{ id: 'x', keys, terms: { en: 'PR', fr: 'PR', es: 'PR', zh: 'PR' }, synonyms: { en: ['requests?'] } }],
  });

  it('reports its synonyms in a listed key or a listed prefix.* family, nowhere else', () => {
    const compiledScoped = terms.compileGlossary(scoped(['publish.*', 'git.prTitle']));
    expect(terms.findViolations(compiledScoped, 'en', 'Open the request', 'publish.state.pushed')).toEqual(['term:x:requests?']);
    expect(terms.findViolations(compiledScoped, 'en', 'Open the request', 'git.prTitle')).toEqual(['term:x:requests?']);
    expect(terms.findViolations(compiledScoped, 'en', 'Open the request', 'git.prTitleHint')).toEqual([]);
    expect(terms.findViolations(compiledScoped, 'en', 'The request failed', 'api.error')).toEqual([]);
    expect(terms.findViolations(compiledScoped, 'en', 'The request failed')).toEqual([]);
  });

  it('ends a family at its dot: publish.* holds for publish.x, never for publisher.x', () => {
    const compiledScoped = terms.compileGlossary(scoped(['publish.*']));
    expect(terms.findViolations(compiledScoped, 'en', 'Open the request', 'publish.x')).toEqual(['term:x:requests?']);
    expect(terms.findViolations(compiledScoped, 'en', 'Open the request', 'publisher.x')).toEqual([]);
    expect(terms.findViolations(compiledScoped, 'en', 'Open the request', 'publish')).toEqual([]);
  });

  it('rejects keys that are not a non-empty list of keys or prefix.* families', () => {
    for (const keys of ['publish.*', [], [' '], ['publish*'], ['pub*.x'], ['publish.**']]) {
      expect(terms.validateGlossary(scoped(keys)).join('\n'), JSON.stringify(keys)).toMatch(/concept 'x': keys must be/);
    }
    expect(terms.validateGlossary(scoped(['publish.*', 'git.prTitle']))).toEqual([]);
  });

  it('fails on a keys entry that names no label, which would switch the concept off', () => {
    const dicts: Dicts = { en: { 'publish.title': 'A PR' }, fr: {}, es: {}, zh: {} };
    const empty = terms.buildBaseline({ dictionaries: dicts, glossary: scoped(['publish.*']), acceptNew: true });
    const failures = (keys: string[]) => terms.checkTerms({ dictionaries: dicts, glossary: scoped(keys), baseline: empty }).failures;
    expect(failures(['publish.*'])).toEqual([]);
    expect(failures(['pubish.*', 'publish.titl'])).toEqual([
      { locale: 'en', key: 'pubish.*', reason: 'unknown-key', violations: ['keys:x'] },
      { locale: 'en', key: 'publish.titl', reason: 'unknown-key', violations: ['keys:x'] },
    ]);
  });
});

describe('the publication card names each thing one way (KT-2353)', () => {
  const SUBIR = glossary.concepts.find(c => c.id === 'push')!.synonyms.es[0];
  const check = (locale: 'en' | 'es' | 'zh', key: string, text: string) => terms.checkTerms({
    dictionaries: { ...(dictionaries as Dicts), [locale]: { ...(dictionaries[locale] as Record<string, string>), [key]: text } },
    glossary,
    baseline: baselineJson as Baseline,
  }).failures;

  it('fails once « request » sits beside « PR » in English, « subir » beside « enviar » in Spanish, « 打开 » beside « 创建 » in Chinese', () => {
    expect(check('en', 'publish.state.pushed', 'Branches pushed, requests to open')).toEqual([
      { locale: 'en', key: 'publish.state.pushed', reason: 'new', violations: ['term:pull-request:requests?'] },
    ]);
    expect(check('es', 'publish.outcome.pushed_only', 'Rama subida, sin PR')).toEqual([
      { locale: 'es', key: 'publish.outcome.pushed_only', reason: 'new', violations: [`term:push:${SUBIR}`] },
    ]);
    expect(check('zh', 'publish.outcome.pushed_only', '分支已推送，未打开 PR')).toEqual([
      { locale: 'zh', key: 'publish.outcome.pushed_only', reason: 'new', violations: ['term:open-pr:打开'] },
    ]);
    // The same words stay free outside the card.
    expect(check('en', 'publish.state.pushed', 'Branches pushed, PRs to open')).toEqual([]);
    expect(violations('zh', '打开文件')).toEqual([]);
  });

  it('reports every form of « subir » in the card, never a compound', () => {
    const inCard = (text: string) => terms.findViolations(compiled, 'es', text, 'publish.otherForge');
    for (const text of [
      'la rama se sube', 'Rama subida', 'Kronn sube las ramas', 'la rama se subirá', 'se subió la rama',
      'suba la rama', 'Súbela', 'subirlas', 'subiendo las ramas', 'si se subiera', 'subimos', 'suben',
      // An accent the enclitics bring, two enclitics, the « os » one.
      'subírsela', 'subírtelo', 'subiéndoselo', 'subíos', 'subiros', 'súbemela',
    ]) expect(inCard(text), text).toEqual([`term:push:${SUBIR}`]);
    for (const text of ['un subagente', 'la subtarea', 'una subasta', 'el subíndice', 'Kronn envía las ramas']) {
      expect(inCard(text), text).toEqual([]);
    }
  });

  it('holds in the code dialog the Publish button opens, too', () => {
    const key = 'strongConfirm.do.publishRequests';
    expect(check('zh', key, '推送选中的分支并发起 PR')).toEqual([
      { locale: 'zh', key, reason: 'new', violations: ['term:open-pr:发起'] },
    ]);
    expect(check('en', key, 'Push the branches and open their requests')).toEqual([
      { locale: 'en', key, reason: 'new', violations: ['term:pull-request:requests?'] },
    ]);
    expect(dictionaries.en[key]).toMatch(/selected branches/);
  });

  it('names the forge to open the PR on, never « elle »', () => {
    expect(dictionaries.fr['publish.problem.unsupported_forge']).toMatch(/ouvrez la PR sur cette forge\.$/);
    expect(dictionaries.es['publish.problem.unsupported_forge']).toMatch(/abre la PR en esa forja\.$/);
    expect(dictionaries.zh['publish.problem.unsupported_forge']).toMatch(/请在该平台上创建 PR。$/);
  });

  it('says, before publishing, that the branch will be pushed, as fr, es and zh do', () => {
    expect(dictionaries.en['publish.otherForge']).toMatch(/the branch will be pushed/);
  });

  // es.ts says « tú » (« tu »/« tus » ~230 times, « usted » 5): the card does too.
  it('speaks to the reader in « tú » in Spanish, as the rest of es.ts does', () => {
    const usted = /(?<!\p{L})(?:abra|recargue|configúrelo|configúrela|vuelva|elija|pulse|introduzca|seleccione|usted)(?!\p{L})/iu;
    const formal = Object.entries(dictionaries.es as Record<string, string>)
      .filter(([key, text]) => key.startsWith('publish.') && usted.test(text))
      .map(([key]) => key);
    expect(formal).toEqual([]);
  });

  it('leaves no English in the zh audit notice shown on the same screen', () => {
    const notice = (dictionaries.zh as Record<string, string>)['audit.unauditedWarning'];
    // The agents' names in brackets are names; « AI » is the term zh uses.
    expect(notice.replace(/（[^）]*）/g, '').match(/[A-Za-z]{2,}/g)).toEqual(['AI']);
    expect(notice).toContain('所有代理');
  });
});

// KT-2326 — a quick action section names its type once: the group header,
// the empty state and the create action use the glossary term, every locale.
describe('the quick action sections', () => {
  const TERM: Record<string, RegExp> = {
    en: /quick actions?/i,
    fr: /actions? rapides?/i,
    es: /acci(?:ón|ones) rápidas?/i,
    zh: /快捷操作/,
  };
  const SECTIONS = [
    ['API', ['wf.tabQuickApis', 'automation.kindEmpty.quickApis', 'qa.new']],
    ['CLI', ['wf.tabQuickExecs', 'automation.kindEmpty.quickExecs', 'qe.new']],
  ] as const;

  it('use the glossary term and the type in the header, the empty state and the create action', () => {
    for (const locale of terms.LOCALES) {
      const dict = (dictionaries as Dicts)[locale];
      for (const [type, keys] of SECTIONS) {
        for (const key of keys) {
          const label = dict[key];
          expect(violations(locale, label), `${locale} ${key}: ${label}`).toEqual([]);
          expect(label, `${locale} ${key}`).toMatch(TERM[locale]);
          expect(label, `${locale} ${key}`).toContain(type);
        }
      }
    }
  });

  // KT-2326 (review) — the rest of these screens says it the same way: title, form, delete, sort, import.
  it('use the glossary term on the rest of the quick action screens', () => {
    const SCREENS = [
      ['API', ['automation.sort.qaLabel', 'automation.filter.qaApiLabel', 'qa.deleteConfirm', 'qa.runNoVars', 'qa.aiArchitectTitle', 'qa.importHint']],
      ['CLI', ['qe.newTitle', 'qe.editTitle', 'qe.formTitle', 'qe.deleteConfirm', 'qe.aiArchitectTitle', 'qe.importHint',
        'qe.pendingHint', 'qeActivation.missing', 'qeActivateAll.title', 'qeActivateAll.confirm', 'wf.qeApproveMissing']],
      // The workflow wizard (CollectApiData, Watch, API call, named references) and the repository kinds.
      ['API', ['wiz.collectApiHint', 'wiz.collectApiQuickApi', 'wiz.collectApiQuickApiInfo', 'wiz.collectApiSelect',
        'wiz.collectSourceQuickApi', 'wiz.stepTypeCollectApiDataHint', 'wiz.watchQuickApi', 'wiz.watchSourceQuickApi',
        'wiz.missingQuickApiReference', 'wiz.errorCollectApiConfig', 'wiz.batchApiQaPickerHint', 'wiz.refs.kind.quick_api',
        'wiz.refs.hint', 'wf.apicall.qaDetach', 'wf.apicall.qaInheritedHint', 'wf.apicall.qaPicker',
        'projects.repositoryResources.kind.quick_api']],
      // A collect step's sources are either kind: its error names both.
      ['CLI', ['wiz.collectQuickExecSaved', 'wiz.collectQuickExecSelect', 'wiz.refs.kind.quick_exec', 'wiz.refs.hint',
        'wiz.errorCollectApiConfig',
        'projects.repositoryResources.kind.quick_exec', 'projects.repositoryResources.share.purpose']],
    ] as const;
    for (const locale of terms.LOCALES) {
      const dict = (dictionaries as Dicts)[locale];
      for (const [type, keys] of SCREENS) {
        for (const key of keys) {
          const label = dict[key];
          expect(violations(locale, label), `${locale} ${key}: ${label}`).toEqual([]);
          expect(label, `${locale} ${key}`).toMatch(TERM[locale]);
          expect(label, `${locale} ${key}`).toContain(type);
        }
      }
    }
  });
});

// KT-2328 — the Automation labels the French pass found in English: no glossary
// synonym, no English word, no raw type id, in any locale but English.
describe('the Automation labels of KT-2328', () => {
  const KEYS = [
    'qp.batch.short', 'qp.batch.launch', 'wiz.preset.prGate.title', 'livePage.gate.title', 'livePage.gate.message',
    'livePage.gate.approve', 'livePage.gate.reject', 'activity.type.workflow_gate', 'wiz.execAllowlistTitle',
    'wiz.execAllowlistConfigureNow', 'wiz.stepTypeJsonDataHint', 'wiz.jsonDataHint', 'wiz.pageWrite.triggerSource',
    'wiz.decideSignalsHint', 'imp.qaTitle', 'imp.qeTitle', 'imp.qaDone', 'imp.qeDone', 'imp.globalTitle',
    'wiz.preset.dailyHostAudit.desc', 'wiz.preset.dailyHostAudit.hostListDesc', 'wiz.preset.featurePlanner.title',
    'wiz.preset.feasibilityAutopilot.title',
  ];
  const ENGLISH = /\b(?:Gate|Batch|batch|Allowlist|allowlist|trigger|hosts|BatchQuickPrompt|Page|Quick API|Quick Exec|Automation|Planner|Big-ticket|feasibility-gated)\b/;

  it('read in the glossary terms, without an English word, in French, Spanish and Chinese', () => {
    for (const locale of ['fr', 'es', 'zh']) {
      const dict = (dictionaries as Dicts)[locale];
      for (const key of KEYS) {
        const label = dict[key].replace(/`[^`]*`/g, '');
        expect(violations(locale, label), `${locale} ${key}: ${label}`).toEqual([]);
        expect(label, `${locale} ${key}`).not.toMatch(ENGLISH);
      }
    }
  });
});

// KT-2329 — a rollback step of the export dialog is named as the wizard names
// rollback steps, quoted as its sibling « Step » row.
describe('the rollback step of the export dialog', () => {
  it('uses the wizard term and the quotes of a step row', () => {
    for (const locale of terms.LOCALES) {
      const dict = (dictionaries as Dicts)[locale];
      const term = dict['wiz.rollbackTitle'].replace(/\s*[(（].*$/, '');
      const label = dict['exp.keep.rollbackStep'];
      expect(label.toLowerCase(), `${locale}: ${label}`).toContain(term.toLowerCase());
      const quotes = (text: string) => text.replace(/^.*?(\S?\s?)\{0\}(\s?\S?)$/, '$1|$2');
      expect(quotes(label), locale).toBe(quotes(dict['exp.keep.step']));
    }
  });
});
