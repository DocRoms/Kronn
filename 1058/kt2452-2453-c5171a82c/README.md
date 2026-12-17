# KT-2452 / KT-2453: final captures

- **BEFORE:** `611c42282`, main and the PR's base. My Vite served a `git archive` of that frontend.
- **AFTER:** `c5171a82c`, the lane head. My Vite served the worktree at that commit.
- **Shots:** light and dark, at 1440 and 390 px; the UI is in French. Each view has `-before-` and `-after-` files named `<view>-<before|after>-<light|dark>-<1440|390>.png`.

Main is 98 commits behind the head (the whole 0.15.4 lot). Differences outside the four fixes come from those commits: the import dialog's hint text, the agent chip in the launch dialog, and the Artifacts page opening its only Artifact at 390 px.

## Setup

- **Backend:** my own sandbox from `scripts/e2e-sandbox-backend.sh` on port 3471, with its own throwaway `KRONN_DATA_DIR`. The same backend served both sides.
  - The binary is a copy of the debug build of the integration PR #1058 evaluation. This lane does not change the backend.
- **Vite:** my own on port 5471, with its PID and working directory checked before each pass.
- **Fictional data:**
  - project `atlas-web`: Node, no `Cargo.toml`; the sandbox's `GET …/lane-warm/rust-roots` answers `[]`;
  - project `orbit-core`: a `Cargo.toml` at its root; the same read answers `["."]`;
  - rooms « Atlas: checkout revamp » (task KT-1) and « Orbit: sync worker » (task KT-2), both on Codex;
  - room « Atlas: copy review », created on « Northwind AI » `@northwind`, then switched to « Relay One » `@relay`;
  - the default « Ma Todo » Artifact the backend creates on first run.
- **Writes blocked:** every non-GET request was answered in the browser and never reached the backend.
  - Blocked and logged: only `PUT /api/ui-preferences`.
  - Answered locally: `POST /api/orchestration/tool/workers`, with one fictional, available Codex worker (the sandbox has no CLI agent); and `POST /api/model-catalogs/refresh`, with the sandbox's own entry read by GET.
- **GitHub:** answered locally with a fictional connection (account `atlas-demo`). The sandbox has no `gh`, and the host's real account must not appear in a shot.
  - `GET …/github` answers « available but off » with a machine token.
  - `POST …/github/scope` was held, then answered with a fine-grained scope on `atlas-demo/atlas-web`.
- **Held reads:**
  - `GET …/lane-warm/rust-roots` was held in the browser for the `launch-validations-node-held` shot, then passed to the backend.
  - The scope refresh was held for the `github-dialog-held` shot.
- **At 390 px:**
  - The script closed the discussions sidebar with its own « Fermer la barre latérale des discussions » button when it covered the room.
  - On the head, it opened the Artifacts list with « Ouvrir la liste », which holds the import button.

## Path check: no machine path in any shot

Before every screenshot, the capture script reads the page text in every frame: `document.title`, `innerText`, and every `title` and `aria-label` attribute. A shot fails if that text contains the user's name, the tool's name, or a home, temporary or scratch folder of the capture machine.

1. **Checking the existing shots.** I replayed the existing 64 shots' flow against a sandbox set up as they were, with the fictional repos at their first local path, running the check without taking shots.
   - 48 shots passed: every view except the GitHub dialog, on both sides.
   - 16 failed: `github-dialog-held-*` and `github-dialog-ready-*`, in all 8 runs. The project page prints each project's folder, in the header and in the sidebar.
2. **Retaking the 16.**
   - The fictional repos were registered again, in a fresh sandbox, under a neutral temporary folder: `/var/folders/<random>/T/kronn-demo/atlas-web` and `…/orbit-core`.
   - The 16 shots were retaken there with the check enforced, and all 16 pass.
   - The folder was removed afterwards.

| View | BEFORE (4 runs) | AFTER (4 runs) | Shots |
|---|---|---|---|
| `launch-validations-node-held` | PASS | PASS | first pass, kept |
| `launch-model-list` | PASS | PASS | first pass, kept |
| `launch-validations-node` | PASS | PASS | first pass, kept |
| `launch-validations-cargo` | PASS | PASS | first pass, kept |
| `chat-header` | PASS | PASS | first pass, kept |
| `github-dialog-held` | FAIL, then PASS | FAIL, then PASS | retaken |
| `github-dialog-ready` | FAIL, then PASS | FAIL, then PASS | retaken |
| `import-dialog` | PASS | PASS | first pass, kept |

The retaken shots come from another sandbox, so their project ID chips differ from the other views'. Their focus records match the first pass; they are in `notes-final-before-retake.txt` and `notes-final-after-retake.txt`.

## Screens

| # | View | Files | BEFORE (main) | AFTER (head) |
|---|---|---|---|---|
| 1 | Launch dialog: the model list opened, then 7 s for one plan-panel poll | `launch-model-list-*` | The poll closes the list; the focus is on « Fermer » | The list is still open; the focus stays on « Modèle » |
| 2a | Launch dialog, Node project, while the Rust-roots read is held | `launch-validations-node-held-*` | Main does not read the roots: the cargo text and the placeholder « ex. cargo fmt --check » show at once | No hint at all and no placeholder (2 reads held, the dev build's double effect) |
| 2b | Same dialog, once read | `launch-validations-node-*` | The cargo text and placeholder | « le formateur, le linter et les tests ciblés propres au projet … », with no placeholder |
| 3 | Launch dialog, project with a Cargo root, once read | `launch-validations-cargo-*` | The cargo text, the same for every project | The cargo text and the placeholder « ex. cargo fmt --check » |
| 4 | Chat header of a room switched to another Custom connection | `chat-header-*` | « Custom · modèle par défaut » | « @relay · relay/free » |
| 5a | GitHub connect dialog, opened by keyboard, scope refresh held | `github-dialog-held-*` | The focus is on the body, outside the modal: the opener turned disabled | The focus is on the dialog itself |
| 5b | Same dialog once the scope is read | `github-dialog-ready-*` | Focus ring on « Utiliser ma connexion gh » | Focus ring on « Utiliser ma connexion gh » |
| 5c | Import dialog, opened by keyboard | `import-dialog-*` | The focus ring stays on the opener « + » behind the backdrop: the dialog focused its hidden file input | Focus ring on « Choisir un fichier », inside the dialog |

## Keyboard fixes: what the shots show, and what only the tests show

The rings come from opening by keyboard (Tab to the opener, then Enter), so `:focus-visible` applies. They are visible in 5b and 5c on both sides.

In 5a, neither side shows a ring:
- before, the focus is on the body;
- after, it is on the dialog root, which has no outline by design (`.gh-dialog:focus { outline: none }`).

For 5a, the proof is the recorded `document.activeElement` in `notes-final.txt` and the tests below. The busy state after a connect click was not captured; it is covered by test only.

- `frontend/src/components/project/__tests__/ProjectGithubRow.test.tsx`
  - « holds the focus on the dialog during the scope refresh, then gives it to « Utiliser gh » unless the user moved »
  - « holds the focus on the dialog while a connect disables the clicked control »
  - « brings the focus back into the dialog after a refused connect »
  - `GithubConnectDialog` « closes with the latest onCancel after a re-render »
- `frontend/src/components/__tests__/ArtifactImportDialog.test.tsx`
  - « opens with the focus on its visible file button, inside the dialog »
  - « wraps Tab and Shift+Tab between its first and last enabled controls »

`document.activeElement` (tag, test id, text) for each run, both sides, is in `notes-final.txt`. The full per-run records are in `notes-final-before.txt` and `notes-final-after.txt`: texts, placeholders, Rust-roots reads, header label and Tab counts.

## Console errors, per page and run

| Page | BEFORE (4 runs) | AFTER (4 runs) |
|---|---|---|
| Plan room, Node project (launch dialog) | 0 | 0 |
| Plan room, Cargo project (launch dialog) | 0 | 0 |
| Room switched to a Custom connection (chat header) | 0 | 0 |
| Project overview (GitHub connect dialog) | 0 | 0 |
| Artifacts (import dialog) | 2 per run | 2 per run |

On the Artifacts page, both errors in every run are the same page error:

> Failed to read the 'localStorage' property from 'Window': The document is sandboxed and lacks the 'allow-same-origin' flag.

They come from the capture tooling, not from Kronn.
- The capture script's Playwright init script writes `localStorage`, and Playwright runs it in every frame, including the sandboxed frame of the default « Ma Todo » Artifact. There it throws before Kronn's KT-2198 storage shim exists.
- A plain Chromium with a fresh profile and no init script shows 0 errors on the head, on main and on 0.15.3.
- With the init script renamed through `sourceURL`, both stacks read `at capture-harness-init.js:4:7`.
- In the plain browser, « Ma Todo » adds an item, ticks it, and keeps it after a reload.

## Files

- 64 PNG files: 8 views × 2 themes × 2 widths × BEFORE/AFTER.
- `notes-final.txt`: `document.activeElement` per run, both sides.
- `notes-final-before-retake.txt`, `notes-final-after-retake.txt`: the same records for the 16 retaken GitHub shots.
- `notes-final-before.txt`, `notes-final-after.txt`: everything each pass measured, the console errors with their messages, and the requests answered or blocked in the browser.
