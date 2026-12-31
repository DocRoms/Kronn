#!/usr/bin/env node
/**
 * i18n key lint — verifies translation parity across every shipped UI locale.
 *
 * Catches three classes of bugs:
 *
 *   1. Key in `t('foo')` but missing from `fr` → runtime fallback to the
 *      key itself, broken UX (sees "qp.compareAgents.button" instead of
 *      "Comparer sur 7 agents installés").
 *   2. Key in `fr` but missing from another locale → users of that locale
 *      see the key string instead of a translation.
 *   3. Key declared in a locale but unused anywhere in the source → dead
 *      weight, gets imported into the bundle. Reported as a warning, not
 *      an error (some keys are used dynamically via `t(\`prefix.${kind}\`)`).
 *
 * It also refuses the old plural spellings (KT-1916): "item(s)", "{{plural}}",
 * `…One` / `…Many` / `…Plural` twin keys, and a plain English "{0} things" label
 * that is not on the reviewed allowlist below. A counted label is `<key>.one` +
 * `<key>.other`, read with tp().
 *
 * Usage:
 *   node frontend/scripts/lint-i18n.mjs
 *   pnpm run lint:i18n
 *
 * Exits non-zero on missing keys; warnings only for unused keys.
 */
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(fileURLToPath(import.meta.url), '..', '..');
const SRC = join(ROOT, 'src');
const I18N_DIR = join(SRC, 'lib', 'i18n', 'locales');
const LOCALES = ['fr', 'en', 'es', 'zh'];

// ── 1. Parse locale dictionaries ──────────────────────────────────────────
// Each locale is a `const fr: TranslationDict = { ... };` block. We walk
// its dedicated lazy module and slice out the block by its declaration line +
// the matching closing `};` at column 0.
function extractLocaleBlock(name) {
  const i18nText = readFileSync(join(I18N_DIR, `${name}.ts`), 'utf-8');
  const startMatch = i18nText.match(new RegExp(`^const ${name}: TranslationDict = \\{`, 'm'));
  if (!startMatch) throw new Error(`Locale '${name}' not found`);
  const startIdx = startMatch.index + startMatch[0].length;
  // Find the matching `};` line in the original text (line at column 0).
  // The dict bodies are flat key:value entries — there's no nested `}`
  // outside string literals — so the simplest correct scan is "first `};\n`
  // at column 0 after startIdx". This sidesteps the brittle depth-counting
  // approach which was tripped by `}` characters inside translation
  // strings (e.g. an `{0}` placeholder followed by some other char).
  const tail = i18nText.slice(startIdx);
  const endMatch = tail.match(/\n};\n/);
  if (!endMatch) throw new Error(`Locale '${name}' block has no closing brace`);
  return tail.slice(0, endMatch.index);
}

function keysIn(block) {
  // `'key.name':` or `"key.name":` at line start (with leading whitespace tolerated).
  // Translation keys are namespaced (and therefore contain a dot). Requiring
  // that dot avoids mistaking JSON examples embedded in multiline prompts for
  // dictionary entries.
  const keys = new Set();
  const re = /^[\t ]+(['"])([^'"\n]*\.[^'"\n]*)\1:/gm;
  let m;
  while ((m = re.exec(block))) keys.add(m[2]);
  return keys;
}

// An entry written at column 0 is skipped by `keysIn` above, so the key looks
// undefined everywhere at lint time while working fine at runtime. Report it
// instead of letting it hide a genuinely missing translation.
function unindentedEntries(block) {
  const found = [];
  const re = /^(['"])([^'"\n]*\.[^'"\n]*)\1[\t ]*:/gm;
  let m;
  while ((m = re.exec(block))) found.push(m[2]);
  return found;
}

const localeBlocks = Object.fromEntries(LOCALES.map(locale => [locale, extractLocaleBlock(locale)]));
const localeKeys = Object.fromEntries(LOCALES.map(locale => [locale, keysIn(localeBlocks[locale])]));

// ── 2. Parity check ──────────────────────────────────────────────────────
// FR is the reference (most complete historically). Every key in FR must
// also exist in every other shipped locale.
const errors = [];
const ref = localeKeys.fr;
for (const lang of LOCALES) {
  for (const k of unindentedEntries(localeBlocks[lang])) {
    errors.push(`[indent] '${k}' is declared at column 0 in ${lang} — indent it, or the parity check never sees it`);
  }
}
for (const lang of LOCALES.filter(locale => locale !== 'fr')) {
  const set = localeKeys[lang];
  for (const k of ref) {
    if (!set.has(k)) errors.push(`[parity] '${k}' present in fr but missing from ${lang}`);
  }
  // Reverse direction — keys defined in en/es but not in fr are also
  // suspect (typo? old key never deleted from fr but added to en?).
  for (const k of set) {
    if (!ref.has(k)) errors.push(`[parity] '${k}' present in ${lang} but missing from fr`);
  }
}

// ── 2b. One plural mechanism (KT-1916) ───────────────────────────────────
// A counted label is a `<key>.one` / `<key>.other` pair read with `tp(key,
// count)`. The older ways of writing a plural are refused: a suffix written in
// the text ("item(s)", "elemento(s)", "{{plural}}") and a `Plural`/`.plural`
// twin key. docs/conventions/ui-text.md
const FORBIDDEN_TEXT = [
  [/\{\{\s*plural\s*\}\}/i, '"{{plural}}" placeholder'],
  [/[\p{L}]\((?:s|es|ies|x|aux|nt|n)\)|[\p{L}]（s）/iu, 'optional plural suffix such as "item(s)"'],
];
for (const lang of LOCALES) {
  for (const line of localeBlocks[lang].split('\n')) {
    const entry = line.match(/^[\t ]+(['"])([^'"\n]*\.[^'"\n]*)\1:\s*(.*)$/);
    if (!entry) continue;
    const [, , key, value] = entry;
    for (const [re, label] of FORBIDDEN_TEXT) {
      if (re.test(value)) errors.push(`[plural] '${key}' in ${lang} uses a ${label}: write '${key}.one' and '${key}.other' and read them with tp()`);
    }
    if (/(?:Plural|\.plural|Many)$/.test(key) || (/One$/.test(key) && localeKeys[lang].has(key.replace(/One$/, 'Many')))) {
      errors.push(`[plural] '${key}' in ${lang} is a singular/plural twin key: write '<key>.one' and '<key>.other' and read them with tp()`);
    }
  }
}
// ── 3. Source usage scan ─────────────────────────────────────────────────
// Walk src/ and collect every `t('key.name')` literal. Dynamic keys
// (`t(\`prefix.${x}\`)` and `t(variable)`) are skipped — too brittle to
// guess at lint time. We log them so a human can review.
const FILE_EXT = /\.(ts|tsx|js|jsx)$/;
const SKIP_DIRS = new Set(['node_modules', 'dist', 'build', 'coverage', '.vite', '__tests__', 'test-results']);

function* walk(dir) {
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry);
    const st = statSync(full);
    if (st.isDirectory()) {
      if (SKIP_DIRS.has(entry)) continue;
      yield* walk(full);
    } else if (FILE_EXT.test(entry)) {
      yield full;
    }
  }
}

const usedKeys = new Map(); // key → first file:line where it was used
let dynamicCount = 0;
const T_LITERAL = /\bt\(\s*['"]([\w.\-:]+)['"]/g;
// `tp('key', count)` / `tPlural(locale, 'key', count)` read `key.one` and
// `key.other` (docs/conventions/ui-text.md): both forms count as used and must exist.
const TP_LITERAL = /\b(?:tp\(|tPlural\(\s*[\w.]+\s*,)\s*['"]([\w.\-:]+)['"]/g;
const T_TEMPLATE = /\bt\(\s*`/g;
const T_VAR = /\bt\(\s*[a-zA-Z_$][\w$]*\s*[,)]/g;
for (const file of walk(SRC)) {
  if (file.startsWith(I18N_DIR)) continue; // don't self-scan dictionaries
  const text = readFileSync(file, 'utf-8');
  let m;
  T_LITERAL.lastIndex = 0;
  while ((m = T_LITERAL.exec(text))) {
    const key = m[1];
    if (!usedKeys.has(key)) {
      const line = text.slice(0, m.index).split('\n').length;
      usedKeys.set(key, `${relative(ROOT, file)}:${line}`);
    }
  }
  TP_LITERAL.lastIndex = 0;
  while ((m = TP_LITERAL.exec(text))) {
    for (const form of ['one', 'other']) {
      const key = `${m[1]}.${form}`;
      if (!usedKeys.has(key)) {
        const line = text.slice(0, m.index).split('\n').length;
        usedKeys.set(key, `${relative(ROOT, file)}:${line}`);
      }
    }
  }
  // Count dynamic usages once per file (rough proxy for "key set is broader than what we statically see").
  T_TEMPLATE.lastIndex = 0;
  T_VAR.lastIndex = 0;
  if (T_TEMPLATE.test(text) || T_VAR.test(text)) dynamicCount++;
}

// Used keys must exist in fr.
for (const [key, where] of usedKeys) {
  if (!ref.has(key)) errors.push(`[missing] '${key}' used at ${where} but not defined in any locale`);
}

// Unused keys (warn only — dynamic usages aren't tracked).
const warnings = [];
for (const k of ref) {
  if (!usedKeys.has(k)) {
    // Skip a few well-known prefixes that are routinely used dynamically
    // (kept defensively as "open" categories — we'd rather not nag).
    if (/^(agent\.[a-z_]+\.|tour\.step\.\d|nav\.\w+|wf\.step\.|qa\.[a-z_]+\.)/i.test(k)) continue;
    warnings.push(`[unused?] '${k}' defined in fr but not found via static t('…') scan`);
  }
}

// A plain English "{0} things" label reads wrong for 1 ("1 items"). Every one is
// either converted to a counted pair (`<key>.one` / `<key>.other`, read with tp())
// or listed here with the reason it never needs one. The check is blocking: a new
// label has to be one or the other, and an entry that no longer matches is stale.
// A sentence with several counts is split into `<key>.n<i>.one/.other` fragments;
// its template is exempt without a listing.
const PLAIN_COUNT_ALLOWLIST = [
  ['the {0} is a name, a path or a program, not a count (the heuristic matched a word ending in "s")', [
    'comfyui.workflows.unreachable', 'serverReason.fullAccessRequired', 'serverReason.modelNotChat', 'pages.datasetSizeTitle', 'briefing.existingLegacyExists',
    'disc.participantDetails', 'disc.participantStateDetails', 'disc.delegationExplain', 'disc.delegationOrchestrate',
    'pages.embed.reloadPendingDetail', 'exec.unmodelledApprove', 'exec.approvalNeeded', 'exec.approvalGiven',
    'qeActivation.title', 'qeActivation.hint', 'qeActivation.receives', 'qeActivation.receivesCode',
    'qeBlock.note', 'qeBlock.confirm', 'wf.qeApprove',
    'exp.cited.broughtBack', 'projects.contextAudit.history.restoreConfirm', 'readiness.reason.full_access_required',
    'readiness.reason.login_unverified', 'access.agent.setLevel', 'wf.shadow.rows.mergeTip', 'fallback.loop',
    'access.agent.fullOnly', 'access.restricted.nativeRefused', 'access.projects.readEdit.every_project',
    'access.projects.readEdit.every_project_tools', 'access.projects.readEdit.container', 'access.projects.readEdit.unconfined',
    'wf.shadow.merge.refusal.noFinder', 'wf.shadow.merge.refusal.shadowOnlyUnverified',
    'wf.shadow.merge.fault.missingStepOutput', 'wf.shadow.merge.fault.missingFile',
  ]],
  ['no counted noun: "{0} in progress" follows the number with a word that ends in "s"', [
    'activity.bell.labelRunning',
  ]],
  ['a constant of the code or the server (a limit, a minimum, a fixed window), never below 2', [
    'disc.mosaic.selection', 'projects.docker.lastLogLines', 'designSystem.demo.log.note', 'config.workers.managedRootsInvalid',
    'fallback.tooDeep', 'mcp.portability.passphrase', 'settings.recovery.tooShort', 'wf.guards.summaryDefaults',
    'refusal.workflowSaveNameLong', 'refusal.workflowSaveTooManySteps', 'refusal.workflowSaveKeepHours', 'refusal.workflowSaveKeepDays',
    'refusal.docsDirTooLong', 'refusal.instructionSkillDescriptionTooLong', 'refusal.pluginArgsLimit',
    'refusal.workflowScriptLimit', 'refusal.quickExecBatchSize', 'refusal.quickNameInvalid', 'refusal.quickModelInvalid', 'refusal.quickExecArgsInvalid', 'refusal.quickExecTimeoutInvalid',
    // A project allows 4000 bytes per hook and up to 20 linked repositories.
    'refusal.projectHookLimit', 'refusal.projectLinkedLimit',
    'settings.disk.git.paths', 'settings.disk.git.rule',
  ]],
  // KT-2377 — MAX_TITLE_LEN is 500 characters, MAX_PENDING_FILES_PER_DISCUSSION is 20.
  // The text limit is the smaller of a ceiling of at least 10,000 bytes and 3 bytes per token.
  // A joining agent's model declaration is limited to 200 characters.
  ['discussion limits that cannot equal one', [
    'refusal.peerModel',
    // Session links allow 80 characters for an agent, 512 for a session, 128 for a discussion.
    'refusal.sourceLength', 'refusal.sourceTransferLength',
    'refusal.discussionTitle', 'refusal.discussionFilePending', 'refusal.discussionFileCount', 'refusal.discussionTextLimit',
  ]],
  // KT-2340 — the scan limits of core/l0_scan.rs and api/security_scan.rs: 200 findings, 2 000
  // addresses, 3 decoding layers, 64 JSON levels, 200 skill files, 2 000 folder entries.
  ['a scan limit the backend sends as `max`, a constant of at least 3', [
    'scan.reason.too_many_findings', 'scan.reason.too_many_addresses', 'scan.reason.encoding_too_deep',
    'scan.reason.json_too_deep', 'scan.reason.too_many_files', 'scan.reason.too_many_entries',
  ]],
  // KT-2339 — PAUSE_AFTER_FAILED_RUNS in workflows/schedule_pause.rs, the runs the summary counts.
  ['the failed runs before a schedule is paused, a constant 3', [
    'wf.autoDisabled.summary.repeatedFailure',
  ]],
  ['a range ("between {0} and {1}", "{0} to {1}"): always plural', [
    'laneWarm.timeoutInvalid', 'laneWarm.validationCeilingHelp', 'laneWarm.validationCeilingInvalid', 'briefing.crossAudit.estimateTokens',
  ]],
  ['"first {0} of {1}": shown only once a list passes its limit, so the total is far above 1', [
    'projects.tasks.truncated', 'planning.truncated', 'setup.browseTruncated', 'pages.datasetPreviewLimit',
  ]],
  ['only shown when two or more are involved (a guard in the component, or a loop that needs two turns)', [
    'disc.parallelLaunchCount', 'disc.multiAgentIndependentHint', 'wf.guards.stoppedBy.loopDetection', 'qeActivateAll.overLimit',
    'disc.question.sendTogether',
  ]],
  ['a buffer capacity or a figure made of token amounts: the unit is never exactly 1', [
    'settings.debugBufferedCount', 'usage.analysis.tokensPerDollar', 'config.rtk.savings', 'wf.tokensCount',
    'wf.detail.testTokens', 'disc.tokenCostInAppSplitHint',
  ]],
];
const plainAllowed = new Map(PLAIN_COUNT_ALLOWLIST.flatMap(([reason, keys]) => keys.map(key => [key, reason])));
const plainCounted = [];
const plainFlagged = new Set();
for (const k of localeKeys.en) {
  if (/\.(one|other)$/.test(k)) continue;
  if (localeKeys.en.has(`${k}.n0.one`)) continue; // template of a fragmented sentence
  const m = localeBlocks.en.match(new RegExp(`^[\\t ]+(['"])${k.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\1:\\s*(.*)$`, 'm'));
  if (m && /(?:^|[^\w.$])\{\d\}\s+(?:[a-z-]+\s+)?[a-z]{3,}s\b/.test(m[2])) {
    plainFlagged.add(k);
    if (!plainAllowed.has(k)) plainCounted.push(k);
  }
}
for (const k of plainCounted) {
  errors.push(`[plural] '${k}' is a plain English "{0} things" label: write '${k}.one' and '${k}.other' and read them with tp(), or list it in PLAIN_COUNT_ALLOWLIST with the reason it is never 1`);
}
for (const k of plainAllowed.keys()) {
  if (!plainFlagged.has(k)) errors.push(`[plural] '${k}' is in PLAIN_COUNT_ALLOWLIST but is no longer a plain "{0} things" label: remove it from the list`);
}

// ── 4. Report ────────────────────────────────────────────────────────────
const totalKeys = ref.size;
console.log(`i18n lint — ${LOCALES.map(locale => `${locale}=${localeKeys[locale].size}`).join(', ')}`);
console.log(`Source: ${usedKeys.size} static t('…') usages across ${SRC} (+${dynamicCount} files with dynamic keys)`);

for (const e of errors) console.error(e);
for (const w of warnings.slice(0, 50)) console.warn(w);
if (warnings.length > 50) {
  console.warn(`… and ${warnings.length - 50} more unused warnings (truncated)`);
}

if (errors.length) {
  console.error(`\n✗ ${errors.length} hard error(s).`);
  process.exit(1);
}
if (warnings.length) {
  console.warn(`\n⚠ ${warnings.length} warning(s) — review for dead keys.`);
}
console.log(`\n✓ ${totalKeys} keys localised in ${LOCALES.length} languages.`);
