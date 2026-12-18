# UI text — glossary, French register, plurals

KT-1879 (design-system lot 1, decided before any label is rewritten). The
screens' texts change in the lots that touch each screen (KT-1880 to
KT-1886); this lot fixes the vocabulary, the register and the plural function,
and checks new labels against them. Pairs with
[design-tokens.md](design-tokens.md).

## Where it lives

- **Glossary:** `frontend/src/lib/i18n/glossary.json`, next to the locale
  files. One term per concept in en, fr, es and zh, the synonyms to avoid, the
  French and Chinese registers and two proposals for the homonym « principal ».
- **Baseline:** `frontend/src/lib/i18n/terms-baseline.json`: every label that
  broke a glossary term on 2026-11-21 (hash of its text + the rules it breaks)
  and the count per cluster. The registers are not in it.
- **Check:** `frontend/scripts/i18n-terms.mjs`, no dependency.
  `node frontend/scripts/i18n-terms.mjs` (or `pnpm run lint:terms` in
  `frontend/`), and the same check in vitest:
  `frontend/src/lib/__tests__/i18n-terms.test.ts`.
  `[src: file: frontend/scripts/i18n-terms.mjs:294#checkTerms]`
- **Plural:** `pluralForm()` in `frontend/src/lib/i18n/plural.ts`, read
  through `tPlural()` or `tp()` from `useT()`.
  `[src: file: frontend/src/lib/i18n/plural.ts:26#pluralForm]`
  `[src: file: frontend/src/lib/i18n.ts:112#tPlural]`

## Owner decisions

| Date | Decision |
|---|---|
| 2026-11-18 | French says « vous » everywhere. |
| KT-2148 | « Everywhere » includes the backend: messages, agent prompts and worker briefs say « vous » too; no exception. |
| 2026-12-10 | Chinese says « 您 » everywhere in the UI (KT-2341). Text Kronn sends to a model (preset step prompts, a helper's system prompt, a prompt the reader hands to an agent) is not UI: it addresses the model as it needs, and its keys are in `register.zh.allowKeys`. |
| 2026-11-18 | The tabs are named « Tâches » (en/es/zh: task, tarea, 任务) and « Réglages » (settings, ajustes, 设置). |
| 2026-11-18 | Quick API and Quick Exec are two types, API and CLI, of one family: quick actions (« actions rapides »). |
| 2026-11-20 | The agent that owns a discussion is the « agent principal » / main agent / agente principal / 主代理. « agent de discussion », « agent de la discussion » and their en/es/zh forms are synonyms the check reports. KT-1936 rewrote every label that used them; none is left in the baseline. |
| KT-2143 | The HTML report library is « Artifact » in all four locales (un Artifact, el Artifact, Artifact). « Live Page », « page live », « page vivante » and « página viva » are synonyms the check reports. Code identifiers (`live_page_*`, `page_*`, `/api/pages`) keep « page ». |

Every other concept is marked `"decided": "proposed"`: its term is the most
used one in the count of 2026-11-21, open to the owner. Changing one is a
glossary edit followed by a baseline refresh (below).

## The homonym « principal » (to settle)

The word names two roles besides the main agent. The glossary proposes a
term for each; the labels are not rewritten in KT-1879 and the check does not
enforce these yet.

| Use | Keys | Proposal (en / fr / es / zh) |
|---|---|---|
| The agent that delegates a task to a worker and reviews its delivery | `orch.approveEvidence`, `wiz.roomIdHint` | reviewing agent / agent relecteur / agente revisor / 审查代理 |
| In a shadow comparison, the step's own agent against its shadows | `wf.shadow.*`, `wf.branchMap.principal` | step agent / agent de l’étape / agente del paso / 步骤代理 |

## What the check reports

- **A synonym** of a glossary term, as a whole word: a letter, digit, `_`,
  `-`, `/` or `.` next to it means a compound, a path or an identifier
  (`cross-repo`, `/Users/vous/Repos`, `config.json`). In zh only Latin
  characters count. Inline code, fenced code, `{{templates}}` and URLs are
  skipped.
- **A « tu » form** in French (`register.fr` in the glossary):
  - the pronouns and possessives tu, te, t’, toi, ton, ta, tes,
    tien(ne)(s); « le ton », « un ton », « même ton »… (the tone) are allowed;
  - a verb joined to a pronoun, « Ajoute-le », « Donne-moi » (an « -ez » or
    « -es » ending is not reported: « Ajoutez-le »);
  - an imperative from the `imperatives` list (« Vérifie », « Choisis »…), only
    where a sentence, a list item or a clause after « : » or « — » starts:
    mid-sentence, « Kronn vérifie » is the third person.
- **« 你 »** in Chinese (`register.zh`), anywhere in a label: Chinese has no
  word boundaries, so « 你的 » and « 你好 » count too. A URL ends at its first
  non-ASCII character, so Chinese text glued to it is still checked.
- **Allowed phrases:** a concept's `allow` list holds literal, case-sensitive
  phrases; a match that overlaps one is not reported. The tab names
  « Automatisation », « Automation », « Automatización » and « serveur MCP »,
  « MCP kronn-internal »… are there, and « CLI 会话 » (a CLI session, not a
  discussion; KT-1936) and « 会话重置 » (a session reset; KT-2353).
- **A concept scoped to some labels:** a concept with `keys` (exact keys and
  `prefix.*` families, as the homonyms list them) is checked in those labels
  only, for a word that means something else elsewhere. A `*` anywhere but in
  a final `.*` is refused, and an entry that names no key of `en.ts` fails the
  check: either would switch the concept off without a word. The publication
  card (`publish.*` and the code dialog its button opens,
  `strongConfirm.do.publishRequests`, KT-2353) says « PR », never « request »
  (an HTTP request elsewhere), in English; « enviar » for the push, never any
  form of « subir » (an upload elsewhere), in Spanish; « 创建 » for opening a
  PR, never « 打开 » (opening a file or a dialog elsewhere) or « 发起 », in
  Chinese.
  `[src: file: frontend/scripts/i18n-terms.mjs:166-168#findViolations]`

For the glossary terms, it fails only on a label that is **new**, **touched**
(its text changed and it still breaks a rule) or that breaks a rule its
baseline entry does not list (the glossary grew). A recorded label left as it
is passes.

The register has **no baseline** (KT-2144, KT-2341): « vous » and « 您 »
everywhere are owner decisions, so any « tu » form or « 你 » fails, recorded
label or not. A label whose flagged word does not address the reader (the verb
« tenir », a button that Kronn « vérifie »…, a zh agent prompt) goes in
`register.<locale>.allowKeys`, its key with the reason; an entry without a
reason fails the glossary check.
`[src: file: frontend/scripts/i18n-terms.mjs:294#checkTerms]`

## Backend French (KT-2148)

French text Kronn produces says « vous », whoever reads it: a message shown in
a room, an agent prompt, a worker brief, a skill or profile under
`backend/src/`. No exception.

The lint is `every_french_literal_in_the_backend_says_vous` in
`backend/src/french_register_tests.rs` (`kronn` crate, `full-tests`). It
walks every `.rs` and `.md` file under `backend/src/`, takes each string
literal (plain, byte or raw; a markdown file line by line), keeps the ones
that read as French (an accented letter or two common French words) and
fails on a « tu » form with its `file:line`. It reports the same forms as the
front check, plus « ne » + an imperative where a clause starts and a few
forms only « tu » takes (« lis », « fais », « décris »…) anywhere outside
« je … ». A literal that opens in lower case is a fragment: its first word is
not a clause start. Inline code and `{placeholders}` are skipped.

A literal that reads as « tu » without Kronn addressing anyone (a
third-person template description, a quoted user message) goes in `ALLOWED`:
the file, a phrase of the literal and the reason. An entry without a reason,
or that matches nothing, fails the lint.
`[src: file: backend/src/french_register_tests.rs:188#ALLOWED]`

## Writing a label

- Use the glossary term, « vous » in French and « 您 » in Chinese.
- If the flagged word means something else in this label, add the exact
  phrase to the concept's `allow` list in the same change.
- Rewriting a recorded label: fix it, then
  `node frontend/scripts/i18n-terms.mjs --update-baseline`. That refresh only
  drops labels that no longer break a rule; it never records a new one.
- After a glossary change (a new synonym, a new concept), record the labels it
  now reports with `--update-baseline --accept-new`, and say so in the PR: the
  baseline diff lists them one per line.
  `[src: file: frontend/scripts/i18n-terms.mjs:269#buildBaseline]`

## Plurals

One function decides the form for every locale; a countable label stores two
forms, `<key>.one` and `<key>.other`, in **every** locale (zh too, where
`.one` is never read, so that the key parity check holds):

```ts
// fr.ts: 'projects.left.one': '{0} projet restant', 'projects.left.other': '{0} projets restants'
const { tp } = useT();
tp('projects.left', count);          // count is {0}; further arguments are {1}, {2}…
```

| Locale | `one` | `other` |
|---|---|---|
| en, es | exactly 1 | 0, 2, 1.5, … |
| fr | 0 ≤ n < 2 (0, 1, 1.5) | 2, … |
| zh | never | always |

These are the CLDR cardinal rules; CLDR's « many » (round millions in fr and
es) takes the ordinary plural. `lint-i18n.mjs` counts `tp('key', …)` as a use
of `key.one` and `key.other` and fails if either is missing.

It replaces the three mechanisms found in the locales on 2026-11-21: `(s)` in
the text (« {0} image(s) »), a `{1}` argument the caller fills with `'s'`
(« {0} workflow{1} en cours »), and key pairs chosen in the component
(`…Plural`, `…One` / `…Many` with `=== 1` or `> 1`). Each moves to `tp()`
with the screen it belongs to.

KT-1916 moved every `(s)` label to this pair, and `lint-i18n.mjs` now **fails**
on a suffix written in the text (`item(s)`, `elemento(s)`, `{{plural}}`) and on
a `…Plural` / `.plural` twin key. Two rules for the entries:

- A sentence with several counts (« {0} tâche(s), {1} ignorée(s) ») stores one
  fragment per count, `<key>.n<i>.one` / `.other`, and a plain template `<key>`
  that receives the rendered fragments: `t(key, tp(`${key}.n0`, a), tp(`${key}.n1`, b))`.
- The verb and the pronouns of a sentence agree with the count, so the `one` and
  `other` forms may differ beyond the noun (« sera ignoré » / « seront ignorés »).

The lint also **fails** on a `…One` / `…Many` key pair (the code picking
`n === 1 ? t('xOne') : t('xMany')` is a second plural mechanism) and on a plain
« {0} things » English label. A label that never needs a pair (a name, a range, a
limit, a token amount) goes in `PLAIN_COUNT_ALLOWLIST` in `lint-i18n.mjs`, with the
reason; a count that is not the first number of the sentence moves to `{0}` in the
text (`tp(key, total, other)`), or is pre-formatted and read as `{1}`.
