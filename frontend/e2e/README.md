# Kronn E2E tests (Playwright)

Tests end-to-end qui pilotent un vrai navigateur (Chromium headless) contre Vite + le backend Rust.

## Quick start

```bash
# Depuis la racine du dépôt, après compilation du backend
tmp=$(mktemp -d)
pid=$(KRONN_E2E_DEV_UI_PORT=5174 scripts/e2e-sandbox-backend.sh "$tmp/data" 61140)
export VITE_DEV_PORT=5174 KRONN_VITE_BACKEND_URL=http://127.0.0.1:61140
make test-e2e          # ou: cd frontend && pnpm test:e2e
make test-e2e-ui       # UI Playwright (debug visuel, headed)
kill "$pid"
```

Vite dev server est auto-spawné par Playwright (cf. `playwright.config.ts::webServer`). Le backend doit tourner séparément.

Choisissez un port Vite libre pour éviter de réutiliser un serveur relié à votre instance
personnelle. Playwright exige une URL explicite. Pour un backend de test déjà lancé
sur le port 3146, utilisez la commande suivante depuis `frontend`.

```bash
VITE_DEV_PORT=5174 \
KRONN_VITE_BACKEND_URL=http://127.0.0.1:3146 \
pnpm test:e2e
```

### Navigateurs Playwright (⚠ après chaque bump de version)

`pnpm test:e2e` installe automatiquement le binaire requis (via
`e2e/ensure-browser.mjs` — skippé en CI où les navigateurs sont pré-cuits dans
l'image conteneur). Si tu lances `npx playwright test`
directement après un bump de `@playwright/test`, chaque spec échoue en 0ms avec
`Executable doesn't exist … chromium_headless_shell-<rev>` — ce n'est PAS un bug
de l'app : chaque version de Playwright épingle sa propre révision de navigateur
(incident 2026-07-09 : deux suites entières perdues là-dessus).

Deux pièges connus sur ce poste :
- **Download qui rampe** : l'installeur Node télécharge parfois à quelques KB/s
  alors que le CDN répond à ~4 MB/s en curl. Plan B qui marche : télécharger le
  zip directement (`https://cdn.playwright.dev/builds/cft/<browserVersion>/mac-arm64/chrome-headless-shell-mac-arm64.zip`,
  `browserVersion` dans `playwright-core/browsers.json`), le dézipper dans
  `~/Library/Caches/ms-playwright/chromium_headless_shell-<rev>/` et `touch
  INSTALLATION_COMPLETE DEPENDENCIES_VALIDATED`.
- **Dossier partiel** : un download interrompu laisse un dossier sans le binaire
  dedans — `rm -rf` le dossier de la révision avant de réinstaller.

La CI n'est pas concernée : elle utilise l'image `mcr.microsoft.com/playwright`
avec les navigateurs pré-installés (le tag doit matcher la version de
`@playwright/test` — voir le commentaire dans `ci-test.yml`).

## Architecture

```
e2e/
├── fixtures/
│   ├── api-stubs.ts          # stubBootEndpoints() — bypass /api/setup/status hang
│   └── kronn-fixture.ts      # `test` étendu : auto stubs + tour skip
├── pages/
│   ├── DashboardPage.ts      # nav top
│   ├── WorkflowsPage.ts      # tabs + headers Workflows / QP / QA
│   ├── WorkflowWizardPage.ts # wizard de création (modes, présets, steps)
│   └── SettingsPage.ts       # cards skills/directives, see-more, badges
└── specs/
    └── *.spec.ts             # tests utilisateur
```

## Conventions

### 1. Importer `test` depuis le fixture, pas depuis Playwright direct

```ts
// ✓ bon — auto-stubs + tour skip
import { test, expect } from '../fixtures/kronn-fixture';

// ✗ mauvais — l'app reste bloquée sur le splash
import { test, expect } from '@playwright/test';
```

Sauf si tu testes **explicitement** le boot flow (setup wizard, splash, retry logic) — auquel cas tu importes vanilla et tu gères toi-même.

### 2. Selectors stables : `data-tour-id` > role+name > class

| Niveau | Quand l'utiliser | Exemple |
|--------|------------------|---------|
| `data-tour-id="X"` | Best — survit aux changements de label, i18n, locale | `[data-tour-id="nav-workflows"]` |
| `getByRole(role, { name: /regex/i })` | Quand pas de testid + accessible name stable | `getByRole('button', { name: /Quick APIs/i })` |
| `.class-name` | Last resort — fragile si refactor CSS | `.set-skill-card` |

Les regex i18n (`/Workflows|Automatisation/i`) marchent pour les rares cas où on doit matcher le label visible quel que soit la locale.

### 3. Page objects > selectors inline

Si une spec a besoin d'un selector qui n'est pas dans les page objects, **ajoute-le au page object**. Les specs doivent rester déclaratives (1-2 lignes par action).

### 4. Pas de `waitForTimeout` arbitraire

Préfère `expect(...).toBeVisible({ timeout })` ou `waitFor({ state: 'visible' })`. Les `waitForTimeout` masquent les race conditions.

## Configuration notable (`playwright.config.ts`)

- **`workers: 1`** — le backend Rust hang sous charge concurrente browser. Test serial obligatoire.
- **`fullyParallel: false`** — idem.
- **`retries: 1`** — flake mitigation. Le retry réutilise le même worker pour éviter la divergence d'état.
- **`locale: 'fr-FR'`** — Kronn tourne en FR par défaut, les regex de selectors assument FR. Si tu change la locale, ajuste les regex.

## Stubs / vrais backends

Les fixtures stubbent **2 endpoints** uniquement (boot) : `/api/setup/status` + `/api/config/ui-language`. Tout le reste passe au backend réel.

Pourquoi pas tout stubber : ça forcerait à maintenir un mirror de tous les endpoints API qui drift dès qu'un dev ajoute un champ. Stub minimal + backend vivant = meilleure couverture pour le coût.

Pourquoi stubber au minimum : sans ces 2 stubs le splash hang (axum middleware mutex sous concurrent browser load — à investiguer côté backend hors scope E2E).

### Canaris avec de vrais agents

La commande E2E standard ne lance jamais un CLI agent externe : ces scénarios
dépendent des credentials, des rate limits et facturent de vrais tokens. Ils
restent disponibles comme canaris explicitement opt-in :

```bash
KRONN_REAL_AGENT_E2E=1 pnpm exec playwright test \
  e2e/specs/per-agent-mcp-introspection.spec.ts \
  e2e/specs/codex-real-introspection.spec.ts \
  e2e/specs/docroms-attachment-real.spec.ts \
  e2e/specs/audit-launch-smoke.spec.ts
```

Sans cette variable, les canaris sont signalés comme `skipped`; les scénarios
hermétiques couvrant le rendu, le routage MCP et les pièces jointes restent
actifs dans `pnpm test:e2e`.

### Specs gated by an environment variable (KT-2550)

A skipped spec is not a covered one. What each gate needs, and whether the
CI E2E job (`test-e2e` in `.github/workflows/ci-test.yml`) runs it:

| Spec | Skips unless | On CI |
|------|--------------|-------|
| `trust-levels` | `KRONN_SANDBOX_DIR` or `KRONN_DATA_DIR` (reads the backend's `human-admin-secret`) | Runs: the job writes the backend's `KRONN_DATA_DIR` to `$GITHUB_ENV`. |
| `routing-addresses` (project case) | `KRONN_REPOS_DIR` | Runs: the E2E step sets it. |
| `important-publication-authority` | `KRONN_SANDBOX_DIR` | Runs, in its own CI step: a backend from `scripts/e2e-sandbox-backend.sh` on ports 61140/61372 (`lsof` installed in the container), then only this spec; `KRONN_SANDBOX_DIR` makes `playwright.config.ts` check that sandbox for the whole run. See the isolated run below. |
| `audit-launch-smoke`, `codex-real-introspection`, `disc-cancel-recovery`, `disc-network-drop-resilience`, `docroms-attachment-real`, `per-agent-mcp-introspection` | `KRONN_REAL_AGENT_E2E=1` | Not run: real agent CLIs, credentials and billed tokens (canaries above). |
| `disc-popup-attachment-real` | none | Runs: it spends no tokens (no agent is launched) and the job has a real backend. |
| `project-scan-mcp-sync` | `CI` is unset | Not run: written for a developer's own backend, agent config folders and binaries. |
| `kt-1684-captures`, `kt-2115-captures`, `kt-2212-captures`, `kt-2212-round11-captures`, `kt-2264-captures` | `CAPTURE_DIR` (and `CAPTURE_BACKEND` for KT-2212) | Not run: screenshot passes on demand, not tests. |
| `media-generation-showcase` | `MEDIA_DISC_ID` | Not run: a capture pass over a discussion that already holds generated media. |

## Ajouter une nouvelle spec

```ts
import { test, expect } from '../fixtures/kronn-fixture';
import { DashboardPage } from '../pages/DashboardPage';
import { WorkflowsPage } from '../pages/WorkflowsPage';

test.describe('Mon scénario', () => {
  test('fait X et vérifie Y', async ({ page }) => {
    const dashboard = new DashboardPage(page);
    const workflows = new WorkflowsPage(page);
    await dashboard.goto();
    await dashboard.clickWorkflows();
    await workflows.selectKind('workflows');
    // Asserts
    await workflows.openFilters();
    await expect(workflows.kindSelect).toHaveValue('workflows');
  });
});
```

## Run isolé : droits et publication (KT-619)

`important-publication-authority.spec.ts` **enrôle des identifiants** et
**renouvelle le secret admin de publication**. Contre l'instance dans laquelle
quelqu'un travaille, ce n'est pas un test : le secret admin de l'opérateur cesse
de fonctionner et le fichier qu'il a sauvegardé devient périmé, sans rien qui le
signale. La spec refuse donc de tourner sans `KRONN_SANDBOX_DIR`, et refuse
`VITE_DEV_PORT=5173`.

```bash
# Depuis la racine du dépôt. Le script ÉCRIT le config.toml (il ne le fait pas
# produire par le backend), refuse 3140/5173, refuse un port hors bornes ou
# déjà servi, refuse un répertoire qui existe déjà — il crée le sien — et ne
# rend la main que si `/api/health` répond vraiment et que le processus qui
# tient le port est celui qu'il vient de démarrer.
cargo build --bin kronn
# KRONN_E2E_DEV_UI_PORT admits that Vite's WebSocket Origin (KT-1033); without
# it every live update (run cards, media jobs) stays silent.
PID=$(KRONN_E2E_DEV_UI_PORT=61372 scripts/e2e-sandbox-backend.sh /tmp/kronn-kt619-sandbox 61140)

cd frontend && env VITE_DEV_PORT=61372 \
  KRONN_BACKEND_URL=http://127.0.0.1:61140 \
  KRONN_SANDBOX_DIR=/tmp/kronn-kt619-sandbox \
  pnpm exec playwright test important-publication-authority

kill "$PID"   # par pid : le processus s'affiche `./target/debug/kronn`,
              # un `pkill -f` sur le chemin du worktree ne matche rien.
```

Trois pièges rencontrés pour de vrai le 12-13/09, que le script ferme :

- `KRONN_DATA_DIR=<tmp> kronn` **ne donne pas un port de sandbox**. Sans
  `config.toml`, le backend en écrit un avec le port **par défaut — 3140**,
  celui de l'instance de développement ;
- **un health check à 200 ne prouve pas que c'est votre processus qui répond.**
  Un sandbox précédent qui tient encore le port répond à tout, y compris après
  que son répertoire de données a été supprimé sous lui — et le run suivant lit
  alors un secret qui appartient à une base que plus personne ne sert ;
- **faire produire la config en démarrant le backend « quelque part où il ne
  peut pas binder » n'est pas portable.** Sur Linux tout `127/8` est local :
  la passe « sûre » aurait servi le port par défaut sur la machine de
  l'utilisateur. Le script écrit donc la config lui-même.

Le script a ses propres tests, à faux binaire — aucune instance réelle, aucun
port fixe : `scripts/tests/e2e-sandbox-backend.test.sh`.

The launcher uses an empty child environment with explicit owned data, host,
cache and temporary roots. Ambient API keys, bearer tokens, backup destinations,
proxy settings and launcher overrides are not inherited. Keychain access and
periodic backups are disabled. Directory creation is exclusive (not `mkdir -p`)
and private; an existing or concurrently created directory is never adopted.
Before any enrolment or rotation, Playwright checks the configured backend URL,
the effective `config.toml`, the separate `sandbox-owner`/`backend.pid` launcher
receipts, and the actual listening PID. Config comments are not ownership proof:
normal product startup may remove them while saving its configuration.
The publication run requires its own Vite (`--strictPort`, no server reuse).
The shell suite also runs the preflight's dependency-free Node tests.
The test server invokes the already installed Vite CLI directly; it never asks
the package manager to repair or replace dependencies during a test run. Install
dependencies separately in their owning checkout before running Playwright.

Docs export is deliberately unavailable in this publication-only fixture. An
owned executable occupies the sidecar override so resolution cannot fall back
to the operator's Python venv or desktop bundle. A nonexistent override would
still fall back. This launcher is not an OS/network security boundary: do not
dispatch real providers or qualify docs export/agent installation with it.

Vérifier avant et après avec `lsof -nP -iTCP:3140 -sTCP:LISTEN` que l'instance
de l'utilisateur est celle qui tient encore son port.

## Debug

```bash
# Mode headed (browser visible)
pnpm exec playwright test --headed

# UI Playwright (timeline + replay)
pnpm test:e2e:ui

# Single spec, debug mode (pause at breakpoints)
pnpm test:e2e:debug -- smoke.spec.ts
```

Les artifacts (screenshots / videos / traces) sont dans `test-results/` (gitignored). Trace zip dispo pour les retries via `playwright show-trace test-results/.../trace.zip`.

## CI

La suite est intégrée à `.github/workflows/ci-test.yml` avec l'image Playwright
officielle alignée sur `@playwright/test`. Le backend Rust et Vite sont démarrés
dans le job, et les artefacts de diagnostic sont conservés en cas d'échec. Les
canaris agents réels restent désactivés tant que le job ne fournit pas
explicitement `KRONN_REAL_AGENT_E2E=1` et les credentials correspondants.

## Adresses et routage (`routing-addresses.spec.ts`)

Depuis le routage côté client (React Router 8), chaque page et chaque ressource
ouverte a une adresse. `routing-addresses.spec.ts` les pilote dans un vrai
navigateur : six pages (Projets, Discussions, Planification, Automatisation,
Plugins, Configuration ; Artifacts dépend de sa capacité), l'adresse racine et
une adresse inconnue, `/discussions/<id>`, `/planning/<id>`,
`/workflows/qp/<id>`, `/projects/<id>`, précédent/suivant, rechargement, les
anciens liens `#discussion-`, `#project-`, `#config` et `#discussions/mosaic?`,
et l'ouverture dans un nouvel onglet (Ctrl/Cmd-clic et clic molette sur un
onglet de navigation, sur une discussion et sur la discussion liée d'un
Artifact, l'onglet courant ne bougeant pas). Sur Projets, la page ouvre
d'elle-même le premier projet et remplace l'adresse : la spec lit l'état réel du
backend (`GET /api/projects`) et attend l'état final, vide ou peuplé, jamais
l'adresse du premier rendu. Elle crée ce qu'elle ouvre par l'API ; le scénario
de l'adresse d'un projet a besoin de `KRONN_REPOS_DIR` (le dossier de dépôts du
lanceur bac à sable) et s'ignore sinon.

Deux pièges rencontrés en la jouant contre un bac à sable neuf :

- **Un backend vierge affiche l'assistant de première installation.** Les specs
  qui n'importent pas `kronn-fixture` (pas de stub de `/api/setup/status`)
  attendent la nav du dashboard et échouent toutes au même endroit. Marquer
  le bac à sable configuré avant de lancer la suite :

  ```bash
  curl -s -X POST -H 'Content-Type: application/json' \
    -d "{\"paths\":[\"$SANDBOX/repos\"]}" http://127.0.0.1:$PORT/api/setup/scan-paths
  curl -s -X POST http://127.0.0.1:$PORT/api/setup/complete
  ```

- **Le mode `--headed` veut le Chromium complet**, pas seulement le
  `chromium_headless_shell` que `ensure-browser.mjs` installe :
  `pnpm exec playwright install chromium`.
