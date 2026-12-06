// KT-1916 — counted labels read correctly for 0, 1 and 2 in the four locales.
//
// Every label below went through the real locale dictionary and `tPlural`
// (the one plural mechanism). French uses the singular for 0 and 1, English and
// Spanish the plural for 0, Chinese has no plural: one form, no appended "s".

import { beforeAll, describe, expect, it } from 'vitest';
import { loadLocale, t, tPlural, type UILocale } from '../i18n';

type Pair = [singular: string, plural: string];
interface Label { key: string; fr: Pair; en: Pair; es: Pair; zh: string }

// Which form of the pair each count takes, written out per locale.
const FORM_AT: Record<UILocale, [number, number, number]> = {
  fr: [0, 0, 1],
  en: [1, 0, 1],
  es: [1, 0, 1],
  zh: [0, 0, 0],
};
const COUNTS = [0, 1, 2] as const;

const LABELS: Label[] = [
  { key: 'git.commits', fr: ['{0} commit', '{0} commits'], en: ['{0} commit', '{0} commits'], es: ['{0} commit', '{0} commits'], zh: '{0} 个提交' },
  { key: 'wiz.refs.count', fr: ['{0} référence', '{0} références'], en: ['{0} reference', '{0} references'], es: ['{0} referencia', '{0} referencias'], zh: '{0} 个引用' },
  { key: 'pages.datasetCount', fr: ['{0} dataset', '{0} datasets'], en: ['{0} dataset', '{0} datasets'], es: ['{0} conjunto de datos', '{0} conjuntos de datos'], zh: '{0} 个数据集' },
  { key: 'projects.master.results', fr: ['{0} projet', '{0} projets'], en: ['{0} project', '{0} projects'], es: ['{0} proyecto', '{0} proyectos'], zh: '{0} 个项目' },
  { key: 'automation.skill.projectCount', fr: ['{0} projet', '{0} projets'], en: ['{0} project', '{0} projects'], es: ['{0} proyecto', '{0} proyectos'], zh: '{0} 个项目' },
  { key: 'audit.staleSections', fr: ['{0} section obsolète', '{0} sections obsolètes'], en: ['{0} stale section', '{0} stale sections'], es: ['{0} sección obsoleta', '{0} secciones obsoletas'], zh: '{0} 个过时部分' },
  { key: 'disc.batchReviewQuestions', fr: ['{0} question', '{0} questions'], en: ['{0} question', '{0} questions'], es: ['{0} pregunta', '{0} preguntas'], zh: '{0} 个问题' },
  { key: 'disc.note.showMore', fr: ['Afficher {0} note de plus', 'Afficher {0} notes de plus'], en: ['Show {0} more note', 'Show {0} more notes'], es: ['Mostrar {0} nota más', 'Mostrar {0} notas más'], zh: '再显示 {0} 条备注' },
  { key: 'qa.vars', fr: ['{0} variable', '{0} variables'], en: ['{0} variable', '{0} variables'], es: ['{0} variable', '{0} variables'], zh: '{0} 个变量' },
  { key: 'skills.history.openLabel', fr: ['{0} version', '{0} versions'], en: ['{0} version', '{0} versions'], es: ['{0} versión', '{0} versiones'], zh: '{0} 个版本' },
  { key: 'wf.produced.title', fr: ['{0} branche préservée', '{0} branches préservées'], en: ['{0} preserved branch', '{0} preserved branches'], es: ['{0} rama preservada', '{0} ramas preservadas'], zh: '{0} 个保留分支' },
  { key: 'wiz.quickstart.stepsCount', fr: ['{0} étape', '{0} étapes'], en: ['{0} step', '{0} steps'], es: ['{0} paso', '{0} pasos'], zh: '{0} 步骤' },
  { key: 'collection.archiveSuccess', fr: ['{0} tâche archivée', '{0} tâches archivées'], en: ['{0} task archived', '{0} tasks archived'], es: ['{0} tarea archivada', '{0} tareas archivadas'], zh: '已归档 {0} 个任务' },
  { key: 'ollama.pullSummaryUpdates', fr: ['{0} mise à jour disponible', '{0} mises à jour disponibles'], en: ['{0} update available', '{0} updates available'], es: ['{0} actualización disponible', '{0} actualizaciones disponibles'], zh: '{0} 个更新可用' },
  { key: 'mcp.portability.exportDone', fr: ['{0} plugin exporté', '{0} plugins exportés'], en: ['{0} plugin exported', '{0} plugins exported'], es: ['{0} plugin exportado', '{0} plugins exportados'], zh: '已导出 {0} 个插件' },
  { key: 'audit.fillPlaceholders', fr: ['Compléter ({0} étape)', 'Compléter ({0} étapes)'], en: ['Fill ({0} step)', 'Fill ({0} steps)'], es: ['Completar ({0} paso)', 'Completar ({0} pasos)'], zh: '填写（{0} 个步骤）' },
  { key: 'ollama.pullSummaryActive', fr: ['{0} téléchargement en cours', '{0} téléchargements en cours'], en: ['{0} download in progress', '{0} downloads in progress'], es: ['{0} descarga en curso', '{0} descargas en curso'], zh: '{0} 个下载进行中' },
  { key: 'wf.runs.groupFailed', fr: ['{0} échec', '{0} échecs'], en: ['{0} failed', '{0} failed'], es: ['{0} fallida', '{0} fallidas'], zh: '{0} 个失败' },
  { key: 'planning.liveCheckCount', fr: ['{0} vérification en direct en attente', '{0} vérifications en direct en attente'], en: ['{0} live check pending', '{0} live checks pending'], es: ['{0} verificación en vivo pendiente', '{0} verificaciones en vivo pendientes'], zh: '{0} 个待执行的集成后实时检查' },
  { key: 'techDebt.bulk.done', fr: ['{0} TD tranchée', '{0} TD tranchées'], en: ['{0} item settled', '{0} items settled'], es: ['{0} TD decidida', '{0} TD decididas'], zh: '已决定 {0} 项' },
  // KT-1916 — the former One/Many key pairs and plain « {0} things » labels.
  { key: 'disc.compare.count', fr: ['{0} résultat', '{0} résultats'], en: ['{0} result', '{0} results'], es: ['{0} resultado', '{0} resultados'], zh: '{0} 个结果' },
  { key: 'mcp.rescanCreated', fr: ['{0} configuration sera créée', '{0} configurations seront créées'], en: ['{0} configuration will be created', '{0} configurations will be created'], es: ['Se creará {0} configuración', 'Se crearán {0} configuraciones'], zh: '将创建 {0} 个配置' },
  { key: 'agentPicker.moreModels', fr: ['{0} modèle de plus : précisez la recherche', '{0} modèles de plus : précisez la recherche'], en: ['{0} more model: refine the search', '{0} more models: refine the search'], es: ['{0} modelo más: precisa la búsqueda', '{0} modelos más: precisa la búsqueda'], zh: '还有 {0} 个模型：请细化搜索' },
  { key: 'config.workers.currentRounds', fr: ['Actuel : {0} tour', 'Actuel : {0} tours'], en: ['Current: {0} round', 'Current: {0} rounds'], es: ['Actual: {0} ronda', 'Actual: {0} rondas'], zh: '当前：{0} 轮' },
  { key: 'wf.watch.failing', fr: ['{0} poll en échec de suite', '{0} polls en échec de suite'], en: ['{0} failed poll in a row', '{0} failed polls in a row'], es: ['{0} consulta fallida seguida', '{0} consultas fallidas seguidas'], zh: '连续 {0} 次轮询失败' },
  { key: 'config.dbUsage.otherTables', fr: ['{0} autre table', '{0} autres tables'], en: ['{0} other table', '{0} other tables'], es: ['otra {0} tabla', 'otras {0} tablas'], zh: '其他 {0} 个表' },
  { key: 'run.preview.items', fr: ['{0} élément', '{0} éléments'], en: ['{0} item', '{0} items'], es: ['{0} elemento', '{0} elementos'], zh: '{0} 项' },
  { key: 'wf.runs.groupSummary', fr: ['{0} exécution', '{0} exécutions'], en: ['{0} run', '{0} runs'], es: ['{0} ejecución', '{0} ejecuciones'], zh: '{0} 个运行' },
];

const expected = (locale: UILocale, label: Label, count: 0 | 1 | 2): string => {
  const form = FORM_AT[locale][count];
  const text = locale === 'zh' ? label.zh : label[locale][form];
  return text.replace('{0}', String(count));
};

describe.each(['fr', 'en', 'es', 'zh'] as const)('counted labels (%s)', locale => {
  beforeAll(async () => { await loadLocale(locale); });

  for (const label of LABELS) {
    it(`${label.key} reads right for 0, 1 and 2`, () => {
      for (const count of COUNTS) {
        expect(tPlural(locale, label.key, count)).toBe(expected(locale, label, count));
      }
    });
  }

  it('never appends an "s" suffix nor a "(s)" marker', () => {
    for (const label of LABELS) {
      for (const count of COUNTS) {
        const text = tPlural(locale, label.key, count);
        expect(text).not.toMatch(/\((?:s|es)\)/);
        expect(text).not.toContain('{{plural}}');
        expect(text).not.toContain('{0}');
      }
    }
  });
});

describe('Chinese counted labels', () => {
  beforeAll(async () => { await loadLocale('zh'); });

  it('use one form: 0, 1 and 2 differ only by the number', () => {
    for (const label of LABELS) {
      const [zero, one, two] = COUNTS.map(count => tPlural('zh', label.key, count));
      expect(one).toBe(zero.replace('0', '1'));
      expect(two).toBe(zero.replace('0', '2'));
      expect(/[A-Za-z]s\b/.test(one.replace('TD', ''))).toBe(false);
    }
  });
});

// A label whose other arguments follow the count, and a sentence with several counts
// (`<key>.n<i>.one` / `.other` fragments inside a plain template).
describe('counted labels with more arguments', () => {
  beforeAll(async () => { await Promise.all((['fr', 'en', 'es', 'zh'] as const).map(loadLocale)); });

  it('keeps the arguments after the count', () => {
    expect(tPlural('fr', 'imp.connections.count', 0, 3)).toBe('0 sur 3 reliée');
    expect(tPlural('en', 'imp.connections.count', 0, 3)).toBe('0 of 3 linked');
    expect(tPlural('es', 'imp.connections.count', 0, 3)).toBe('0 de 3 vinculadas');
    expect(tPlural('en', 'imp.connections.count', 1, 3)).toBe('1 of 3 linked');
  });

  it('agrees the noun with a count that is not the first number of the sentence', () => {
    expect(tPlural('en', 'techDebt.review.subtitle', 1, '2026-12-06')).toBe('Audit of 2026-12-06 · 1 item');
    expect(tPlural('en', 'techDebt.review.subtitle', 3, '2026-12-06')).toBe('Audit of 2026-12-06 · 3 items');
    expect(tPlural('en', 'auditTimeline.cost.totalFloor', 1, '4.20')).toBe('Cost ≥ 4.20 $ (1 step unknown)');
    expect(tPlural('fr', 'auditTimeline.cost.totalFloor', 2, '4,20')).toBe('Coût ≥ 4,20 $ (2 étapes inconnues)');
  });

  it('joins one counted fragment per number of a sentence', () => {
    const tally = (locale: 'fr' | 'en' | 'es' | 'zh', unchanged: number, changed: number, errors: number) => t(
      locale,
      'wf.watch.counters',
      tPlural(locale, 'wf.watch.counters.n0', unchanged),
      tPlural(locale, 'wf.watch.counters.n1', changed),
      tPlural(locale, 'wf.watch.counters.n2', errors),
    );
    expect(tally('en', 3, 1, 0)).toBe('3 unchanged · 1 changed · 0 errors');
    expect(tally('en', 0, 2, 1)).toBe('0 unchanged · 2 changed · 1 error');
    expect(tally('fr', 1, 1, 1)).toBe('1 inchangé · 1 changé · 1 erreur');
    expect(tally('fr', 2, 2, 2)).toBe('2 inchangés · 2 changés · 2 erreurs');
    expect(tally('es', 2, 1, 1)).toBe('2 sin cambios · 1 cambio · 1 error');
    expect(tally('zh', 2, 1, 1)).toBe('2 未变化 · 1 已变化 · 1 错误');
  });
});
