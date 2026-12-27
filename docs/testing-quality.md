# Testing and quality

Kronn treats tests as release evidence, not as an approximate health signal.
Never publish hard-coded test counts in this document: the suite changes often
and the runner's final summary is the source of truth.

## Mandatory contract

- Every behavior change includes a regression test that fails without the
  change.
- Tests assert user-visible behavior or a durable protocol invariant, not
  component implementation details.
- A flaky test is a defect. Fix its synchronization or isolation; do not add
  sleeps, retries or a looser assertion to make it green.
- Frontend API mocks must match the generated Rust DTOs. Rust models remain the
  type source of truth; regenerate TypeScript with `make typegen`.
- All commands in the release gate must pass before a tag is created.

## Reviewing a worker delivery

Record the exact delivered HEAD and run checks after the final test/fixture
edits. A passing Vitest run does not type-check its fixtures: also run the
frontend TypeScript build check (`tsc -b`) on that same HEAD. Locale parity
alone cannot detect a key absent from every dictionary; the i18n lint also
checks literal `t(...)` usages against the shipped keys. Reuse an existing
label where its meaning matches instead of inventing a second spelling.
`[src: file: frontend/scripts/lint-i18n.mjs:104-164]`

With multiple worktrees sharing a Cargo target directory, verify the crate
path and the selected regression-test count. A filtered command that succeeds
with zero tests is not evidence for that regression; a prior worktree's result
must not be attached to a different delivered HEAD. Resolve any stale-artifact
ambiguity before approving, without deleting another worker's shared cache.

For filter controls used by a memoized request callback, test changing only
that filter while keeping the query and other inputs unchanged. Changing the
query as well can rebuild the callback and hide a missing filter dependency.
`[src: file: frontend/src/components/__tests__/GlobalSearchPanel.test.tsx:170-188#global-search-scope]`

## Release gate

Run from the repository root unless a working directory is shown.

| Layer | Command | Required result |
|---|---|---|
| Version surfaces | `make check-version` | Every manifest, README, site and the first changelog release agree |
| Diff hygiene | `make check-diff` runs `git diff --check` from the merge base with `origin/main` and checks staged and unstaged changes (CI job `diff-hygiene`). It also flags edits to exported ts-rs types, including their docs. | No whitespace errors or conflict markers. For an export warning, run `make typegen` and inspect the generated diff. Only `make typegen-check` verifies freshness. |
| Rust formatting | `cd backend && cargo fmt --all -- --check` | Clean |
| Rust lint | `cd backend && cargo clippy --workspace --all-targets -- -D warnings` | Zero warnings (third-party code-generation parser notices are not clippy diagnostics) |
| Backend tests | `make test-backend` (`cd backend && cargo nextest run --workspace`: library, binary and integration tests, one process per test, with CI's runner and `backend/.config/nextest.toml`, then `cargo test --workspace --doc`) | Entire Rust suite passes |
| Backend coverage | `make test-backend-cov` (`cargo llvm-cov nextest` with CI's 83 % floors, then `scripts/check-keymgmt-coverage.sh`) | Both floors hold |
| Python helpers | `make test-python` | Entire helper suite passes |
| Shell | `make test-shell` | Entire bats suite passes |
| Frontend native TS | `cd frontend && pnpm typecheck:native` | Clean |
| Frontend legacy TS | `cd frontend && pnpm typecheck:legacy` | Clean |
| Frontend strictness | `cd frontend && pnpm typecheck:strict` | No increase per file, compiler and option |
| Frontend ESLint | `cd frontend && pnpm lint` | Zero errors; CI's pinned warning budget must not increase |
| Frontend fast lint | `cd frontend && pnpm lint:fast` | Zero warnings |
| i18n | `cd frontend && pnpm lint:i18n` | `fr`, `en`, `es` and `zh` have matching, valid keys |
| Theme tokens | `cd frontend && pnpm lint:theme` | Every text role and status colour meets its WCAG floor in every theme (light-theme status misses frozen in `src/styles/themeAuditBaseline.json`); no undefined `--kr-*`, literal white/black text on a token fill, removed `:focus-visible` ring, or off-scale stylesheet value beyond the baseline ([ui-lint-guards.md](conventions/ui-lint-guards.md)) |
| Frontend unit/integration | `make test-frontend` | Entire Vitest suite passes |
| Frontend production build | `cd frontend && pnpm build` | TypeScript and Vite build succeed |
| Browser E2E | `make test-e2e` | Entire Playwright suite passes against the expected backend fixture |

`make test-backend-lib` runs the library unit tests only: a quick loop, not
evidence for the gate. The release gate above is CI's: a local or orchestration
integration validation is `cargo fmt --check`, `cargo clippy` and targeted lib
tests (`cargo test --workspace --lib <filter>`, 3.3 min against ~20 min for the full local
`cargo test`, KT-1630 audit); a full-suite validation is flagged `full_suite_ci_owned`
(see [task orchestration](guides/task-orchestration.md#default-validations-fmt--clippy--targeted-lib-tests)). `export_bindings` is skipped locally (the default
nextest profile filters it) so the ts-rs bindings stay untouched; CI's `ci`
profile runs it and checks generated-type drift. `make install-dev-tools`
installs cargo-nextest and cargo-llvm-cov; without nextest, `make test-backend`
stops and says so rather than fall back to `cargo test`: the integration tests
share one binary and assume a process per test. Under nextest every test is its own
process: an in-process lock (`#[serial]`, `ENV_LOCK`) no longer protects a
fixed path shared with another test or another run, so a test creates its own
directory (a temporary one, or a fixed name suffixed with the process id), and
`config_dir()` without `KRONN_DATA_DIR` is a per-process temporary directory
in a unit test and in the integration binary (marked by `tests/it.rs`), never
the real install: a test reads nothing the developer enrolled or configured.
`[src: file: Makefile:352-390]` `[src: file: backend/.config/nextest.toml:1-21]`

Host MCP sync writes CLI files separately from `config_dir()`. A test that
simulates Docker with `KRONN_IN_DOCKER=1` can still rewrite the developer's
`~/.codex/config.toml` even with a temporary `KRONN_DATA_DIR`. Set
`KRONN_HOST_MCP_SYNC=0` for tests that reach plugin sync incidentally. When
testing the writes themselves, point `KRONN_HOST_HOME` at a fresh temporary
directory and restore the previous environment after the test.
`[src: file: backend/src/core/env.rs#is_docker]`
`[src: file: backend/src/core/mcp_scanner.rs#host_sync_gate]`
`[src: file: backend/src/core/mcp_scanner.rs#sync_global_cli_configs]`
`[src: file: backend/src/core/mcp_scanner.rs#host_mcp_sync_switch_leaves_every_host_cli_config_untouched]`

A local green does not prove a CI green for tests that read the machine
(installed CLIs such as LiteLLM, RTK or `npx`, the agent preflight): reproduce
a CI-only failure in `rust:1-bookworm` before concluding.

Anything rendered inside the dashboard outlet needs a router in tests: wrap the
shell with `withDashboardRoutes(shell, initialPath)` from
`src/test/routerWrapper.tsx`. It mounts the real route table on a browser
router, preloads the route chunks and resets the address after each test;
assert navigation on `window.location.pathname`.
`[src: file: frontend/src/test/routerWrapper.tsx:8-31#PRELOADED_ROUTES]` `[src: file: frontend/src/test/routerWrapper.tsx#withDashboardRoutes]`

`frontend/e2e/specs/routing-addresses.spec.ts` drives the addresses in a real
browser against a sandbox backend: the dashboard pages (Artifacts aside, as it
depends on its capability), the resources open in them, Back and Forward, a
reload, the legacy `#…` links, and new tabs on a modified or middle click. A
page that settles on its own (Projects opens its first project and replaces
the address) is checked in its final state, read from the backend, never on
its first render. It creates what it opens through the API; the project
address scenario needs `KRONN_REPOS_DIR` (the sandbox launcher's repositories
directory) and skips otherwise.

CI also checks dependency audit, generated-type drift, desktop compilation and
repository-specific Rust safety lints. `.github/workflows/ci-test.yml` is the
authoritative job graph.

Run both frontend linters: passing ESLint or TypeScript does not imply the
zero-warning Oxlint gate passes. The `with_conn` safety scanner also reads
standalone Rust test files; a `#[cfg(test)]` on their parent module does not
exclude their contents. Propagate fallible fixture setup inside the closure
and assert its result after awaiting it.
`[src: file: backend/scripts/ci/lint_with_conn_unwrap.py#find_violations]`
`[src: file: .github/workflows/ci-test.yml:551-555#with_conn]`

Supervisor cleanup must also reap live shell jobs whose PID was not yet recorded:
a termination signal can arrive between the fork and that assignment, leaving
a child alive and keeping inherited test pipes open. The shell regression injects
TERM at this boundary for both the backend and the watcher.
`[src: file: scripts/dev-backend-supervisor.sh:62-73]`
`[src: file: tests/bats/ui.bats:616-700]`

Once its traps are set, the supervisor uses no `$(...)` or `<(...)`: bash 5.2
can run a pending trap while it parses one, fail to parse the trap and drop the
signal. Command output goes through files, and the build guard and Cargo run in
the background behind `wait`, which a trap interrupts at once. A static check
and a TERM-during-build test guard both.
`[src: file: scripts/dev-backend-supervisor.sh:30-33]`
`[src: file: scripts/dev-backend-supervisor.sh:90-103]`
`[src: file: tests/bats/ui.bats:704-808]`

### Incremental TypeScript checks (KT-2609)

From `frontend/`, run `pnpm typecheck:strict` to measure unchecked index access
with both compilers. The initial counts below precede the first fixes in the
discussion, planning and automation helpers. Options can overlap, so adding
the rows would double-count some problems.

| Option | TypeScript 7 | TypeScript 6 |
| --- | ---: | ---: |
| `noUncheckedIndexedAccess` | 2,745 | 2,689 |
| `exactOptionalPropertyTypes` | 665 | 665 |
| `noPropertyAccessFromIndexSignature` | 615 | 615 |

TypeScript 7 and 6 enforce `noPropertyAccessFromIndexSignature` and
`exactOptionalPropertyTypes` through the shared `tsconfig.json`. Both checks
apply to all frontend files without per-file allowances.
Use declared fields for known keys and brackets for dynamic entries such as
`element.dataset['job']`. Validate values from external data before using them.
`[src: file: frontend/tsconfig.json:17-19]`

For `noUncheckedIndexedAccess`, `scripts/strict-types-baseline.json` groups
limits by compiler and source file. An unlisted file has a limit of zero. A reduction in one
file cannot pay for an increase in another. The checks use a fresh program for
each pass because a warm TypeScript 6 cache can change the location of a
diagnostic. `[src: file: frontend/scripts/strict-types.mjs:37-76]`

After fixing a group of modules, cover missing values with focused tests and
run `pnpm typecheck:strict --update`. Review and commit the reduced limits with
the fixes. The command refuses to write if any count grew. When both compilers
reach zero, enable `noUncheckedIndexedAccess` in `tsconfig.json`, remove its
separate measurement and file limits, then rerun both compilers.
`[src: file: frontend/scripts/strict-types.mjs:78-100]`

For `exactOptionalPropertyTypes`, test the object before serialization.
Use `not.toHaveProperty` for omitted request fields and `toStrictEqual` when
a missing value differs from `null`, `false`, zero or an empty string.
For a React prop that callers forward directly, allow explicit `undefined`
only when the component handles it like an omitted prop. For example, a
picker that only changes tiers stays static without a tier. Passing `null`
enables the picker with the agent default selected.
[src: file: frontend/src/lib/__tests__/api.test.ts:51-62]
[src: file: frontend/src/components/__tests__/AgentSwitchPicker.modes.test.tsx:120-134]

### Doc citations in CI

The citation check (`cargo test docs_citations`) is scoped on a pull request:
CI lists the paths the pull request changes and the check blocks only on the
docs among them; a pull request that changes no doc gets the result as a counted
warning. A pull request that changes `VERSION`, a push and a manual run stay
strict over every doc [src: file: backend/src/core/docs_citations.rs#CHANGED_ENV].
`make docs-reanchor` repairs moved numeric ranges before a release. A
`path#symbol` citation follows a unique definition without rewriting the document.
For a missing or ambiguous definition, check the source and correct the name or
give a verified range [src: file: backend/src/core/docs_citations.rs#check_reference].

A merge no longer bounces on them (KT-1321). When Kronn merges the target into
a task branch (the integration candidate, or the merge a worker finishes with
`task_exec_commit`), it stops before the merge commit and settles the docs
first, for any project that uses `[src: file: …]` citations. It touches only
the citation corpus the gate reads (`docs/` and `backend/docs/`, `docs/releases`
aside), never `CHANGELOG.md`, a README, templates, prompts or fixtures:

- a conflict whose two sides differ only by the line numbers of file citations
  is resolved to the target's text; any other conflict still bounces;
- every citation to a file the merge changed that the merged tree leaves broken
  is re-anchored by mapping its lines from the side it was written against (the
  branch, the target or the merge base) to the merged file, the `#symbol` having
  to lie in the mapped range. When a hunk changed the cited lines themselves,
  the occurrence of the symbol nearest the mapped position wins, under the same
  check, if it lies within `NEAREST_OCCURRENCE_LIMIT` (20) lines of it and no
  other is as near. Past that the citation is not guessed and the merge
  bounces on the doc (a worker's merge is refused, naming the citations). A
  citation to a file the merge did not change, or that held against no side, is
  left alone.

Re-anchoring reads the merged index, never the working tree, and writes only
docs the merge brought into question. When a doc it must rewrite, or a file
that doc cites, carries unstaged changes, it writes nothing and refuses
(integration: the candidate bounces; worker: `task_exec_commit` refuses and
leaves the merge as it was) rather than sweep unnamed work in progress into the
commit. A staged path that is neither the merge's nor named in `files` is
refused before any doc is touched.

The integration (KT-1669) also re-anchors on every candidate, merge conflict or
not, and for a branch that already descends from the target in a commit of its
own, so a lane's code shift never leaves citations stale in docs it did not edit.
It then compares the citations unresolved in the candidate with those unresolved
on the target: one that resolved on the target and does not now (its symbol is
gone, say) undoes the merge and sends the work back with the exact
`doc:line [src: …] reason` list, while a citation already broken on the target
never blocks. What was settled or moved is recorded on the delivery report. See
[`task-orchestration.md`](guides/task-orchestration.md).

Both land in the merge commit, which carries the sign-off of the configured git
identity and a line counting what was settled. The same step runs inside the
worker's `task_exec_commit` merge, so a worker needs no `make docs-reanchor` in
its sandbox. The make target also works there: during an unfinished merge it
maps from both sides of the merge and needs no base, and with no resolvable
target-branch merge-base it re-points unique-symbol citations instead of exiting.

## Backend CI timing SLO

The backend suite is the measured critical path and runs once, split in
three. `test-backend-build` checks formatting, compiles every library, binary
and integration test with coverage instrumentation into a nextest archive
(`cargo llvm-cov show-env` then `cargo nextest archive`), and runs the
raw-command lint. Three `test-backend-shard` jobs each run a third of the tests
from that archive (`--partition slice:N/3`, `NEXTEST_PROFILE=ci`), and
`test-backend` merges their coverage profiles against the archived binaries,
enforces the 83 % floors and the key-management per-file floors on the whole
suite, then replays the ts-rs export tests for the generated-type drift check.
Both reports pass `--workspace`: a report of the top crate alone leaves the
lower crates out, and the floors would be judged on a fraction of the backend.
An extracted test binary no longer sits under the checkout, so the shards and
the replay set `KRONN_TEMPLATES_DIR` to the repository's `templates/`.
Merging the profiles of separate archive extractions gives the same report as
a single run (checked on 2026-10-14 with a 131-test subset: identical line,
function and region totals). `make test-backend-cov` keeps the single-run
command locally. The SLO observer measures from the start of
`test-backend-build` to the end of `test-backend`, and reads the cache state
from the build. Before this layout the suite ran
twice, once in `test-backend` (`cargo test`) and once instrumented in
`test-backend-coverage`; the history below measures that older layout.
Clippy and the project-specific budget checks run in `test-backend-quality`,
in parallel, and stay blocking through `ci-quality-gates`.
Its hot cache targets the three reusable directories of the instrumented
tree (`target/llvm-cov-target/debug/{.fingerprint,build,deps}`). Pull requests
restore from the exact key or a same-OS fallback prefix; only `push` runs on
`main` save the exact compiled cache. Before saving, the workflow validates the
directories and writes a versioned marker (`.kronn-backend-cache-v3`) when a
complete bounded cache exists. Profraw files, the nextest store and other
transient trees are never archived.
The archive build compiles the crates of this repository one at a time
(`RUSTC_WORKSPACE_WRAPPER`, a file lock; dependencies stay parallel), so two
of them never share a hosted runner's 16 GB, and records the peak memory of
each compilation.
[src: file: .github/workflows/ci-test.yml:107-121#cache-backend-hot] [src: file: .github/workflows/ci-test.yml:248-289#mark-backend-cache]
[src: file: .github/workflows/ci-test.yml:213-248#archive] [src: file: .github/workflows/ci-test.yml:283-334#test-backend-shard] [src: file: .github/workflows/ci-test.yml:375-453#test-backend] [src: file: scripts/ci/backend_ci_slo.mjs#collapseBackendJobs] [src: file: scripts/ci/rustc_one_at_a_time.sh:19-30#flock]

The clippy, e2e dev-profile, release and portability caches follow the same
restore-on-pull-request, save-on-main model: Actions scopes a cache created by
a pull request to that pull request alone, and the per-repository budget is
10 GB, so private per-PR copies were evicting the one cache every branch can
read. See [actions-cache-scope](gotchas/actions-cache-scope.md).

A push to `main` only refreshes those caches. The merged tree was already
tested on its pull request, so each Rust job compiles exactly what a pull
request compiles and saves it, without running a test: the same instrumented
archive build for the backend suite (no shard, report or timing job runs),
`cargo clippy` for the clippy cache, the dev
backend build for e2e, `cargo test --lib --no-run` for portability, and the
release build. Jobs with no Rust cache are skipped on a push, and the
aggregates accept those skips only for a push. A save runs only on
`success()`: a half-built tree saved under the exact key would be restored
as a hit, and never replaced, until the next `Cargo.lock` change. The
backend save keeps its own verified `ready` marker instead.
[src: file: .github/workflows/ci-test.yml:235-247#archive] [src: file: .github/workflows/ci-test.yml:482-517#cache-clippy] [src: file: .github/workflows/ci-test.yml:823-852#cache-e2e-dev]
[src: file: .github/workflows/ci-build.yml:253-294#cache-portability] [src: file: .github/workflows/ci-build.yml:341-366#cache-release]

The backend performance observer publishes the duration for every eligible run
and reports a warning rather than failing a green functional run when a hot
run exceeds the 10-minute SLO. Cargo's repository-level `target-dir` means
these artifacts live under the root `target/`, not `backend/target/`. A
versioned sentinel and the three required artifact directories must be present
before an exact Actions cache hit is accepted. A fallback restore is published
as `partial`, useful for the current run but still excluded from exact hot
statistics. A hot request that misses every compiled cache is published as
`warmup/miss` and excluded from historical hot statistics.
Cold measurements use a unique cache key per run attempt, restore no compiled
artifacts, and are reported only for their current run. Historical hot
statistics use only successful same-branch pull-request runs whose job records
a verified restored compiled cache. The v3 key cannot restore the former
debug layout, so the first run is an explicit warmup.
[src: file: .cargo/config.toml:1-6] [src: file: scripts/ci/backend_ci_slo.mjs#main] [src: file: scripts/ci/backend_ci_slo.mjs#effectiveMeasurementMode] [src: file: scripts/ci/backend_ci_slo.mjs#comparableSuccessfulHotRuns]
[src: file: .github/workflows/ci-test.yml:136-165#verify-backend-cache] [src: file: .github/workflows/ci-test.yml:200-211#cold] [src: file: .github/workflows/ci-test.yml:1112-1158#backend-ci-performance]
The observer's Node unit test runs in the blocking `test-python` gate.
[src: file: .github/workflows/ci-test.yml:677-684#SLO]

Each shard fails its artifact step when nextest does not produce the expected
JUnit report, then uploads it as `backend-junit-N` (N = 1 to 3). nextest writes its
store under the workspace root, so the report is
`backend/target/nextest/ci/junit.xml`, not under `target/llvm-cov-target`.
[src: url: https://nexte.st/docs/configuration/reference/] To inspect the slowest
Rust tests after a green run:

```bash
gh run download <run-id> -p 'backend-junit-*' -D /tmp/kronn-backend-junit
python3 - <<'PY'
from pathlib import Path
import xml.etree.ElementTree as ET

cases = []
for report in Path("/tmp/kronn-backend-junit").glob("*/junit.xml"):
  for case in ET.parse(report).iter("testcase"):
    seconds = float(case.attrib.get("time", "0") or 0)
    cases.append((seconds, case.attrib.get("classname", ""), case.attrib.get("name", "")))
for seconds, classname, name in sorted(cases, reverse=True)[:10]:
    print(f"{seconds:8.3f}s {classname}::{name}")
PY
```

[src: file: .github/workflows/ci-test.yml:397-408#junit]

Run `CI Tests` manually with `cache_mode=hot` for a warmed compiled-artifact
measurement or `cache_mode=cold` for a current-run-only cold measurement.
Record the published job and step timing table from each run here before
comparing a change; do not combine cold measurements with historical hot
statistics or infer timings from a different runner class.

| Measurement | Run | Result | Job/step durations | Median | P95 | Consecutive SLO breaches |
| --- | --- | --- | --- | --- | --- | --- |
| Before — cold (monolithic job) | [GitHub Actions run 33354549462](https://github.com/DocRoms/Kronn/actions/runs/33354549462) | Failed at a separate flaky test; not an SLO sample | `test-backend`: 19m 46s before coverage/desktop completed; disk cleanup 1m 54s, clippy 3m 03s, library tests 14m 33s | Unavailable | Unavailable | Unavailable |
| Before — warmup (monolithic job) | [GitHub Actions run 33354667035](https://github.com/DocRoms/Kronn/actions/runs/33354667035) | Warmup evidence only; no cache-hit duration supplied | Library tests passed; coverage and desktop remained sequential, so the cache staging step could be pre-empted by the 30-minute timeout | Unavailable | Unavailable | Unavailable |
| After split, before clippy move — cold | [GitHub Actions run 33358154793](https://github.com/DocRoms/Kronn/actions/runs/33358154793) | Green | `test-backend` (format, clippy, tests, parallel coverage/quality/desktop gates); cold, no compiled-cache restore | Unavailable (single sample) | Unavailable (single sample) | 0 (not a hot sample) |
| After split, before clippy move — warmup | [GitHub Actions run 33358156450](https://github.com/DocRoms/Kronn/actions/runs/33358156450) | Green; bounded cache saved | `test-backend` warmup/miss; staged the compiled-artifact cache for a subsequent hot run | Unavailable (single sample) | Unavailable (single sample) | 0 (warmup, excluded from hot history) |
| After split, before clippy move — hot | [GitHub Actions run 33368662050](https://github.com/DocRoms/Kronn/actions/runs/33368662050) | Green; explicit compiled-cache hit | `test-backend`: **17m 41s total, still a 2m 41s SLO breach** with format + clippy + tests sharing one job | Unavailable (single sample) | Unavailable (single sample) | 1 |
| After clippy moved to `test-backend-quality` — cold | [GitHub Actions run 33378197164](https://github.com/DocRoms/Kronn/actions/runs/33378197164) | Green | `test-backend`: 17m 33s total; cold, no compiled-cache restore | Unavailable (single sample) | Unavailable (single sample) | 0 (not a hot sample) |
| After clippy moved to `test-backend-quality` — hot (cache-hit) | [GitHub Actions run 33378199511](https://github.com/DocRoms/Kronn/actions/runs/33378199511) | Green; explicit compiled-cache hit | `test-backend`: **17m 32s total, still a 2m 32s SLO breach** — `cargo test` 11m 58s, ~4m 13s overhead before the test step (checkout, cache restore, disk cleanup, toolchain install), 1m 17s staging the cache back after the test | Unavailable (single sample) | Unavailable (single sample) | 1 |
| Review warmup with conditional cleanup/staging | [GitHub Actions run 33416135756](https://github.com/DocRoms/Kronn/actions/runs/33416135756) | Timed out; cache post-step skipped | `test-backend`: 30m21s; cleanup 6m48s, `cargo test` 21m54s, staging cancelled after 1m13s; no hot cache seeded | Unavailable | Unavailable | 0 (warmup, excluded) |
| Review cold measurement | [GitHub Actions run 33416622439](https://github.com/DocRoms/Kronn/actions/runs/33416622439) | Green | `test-backend`: 16m54s; cleanup 1m16s, `cargo test` 15m22s; compiled artifacts intentionally neither restored nor saved | Unavailable (single sample) | Unavailable (single sample) | 0 (cold, excluded) |
| Direct bounded v2 cache — first warmup | [GitHub Actions run 33434235499](https://github.com/DocRoms/Kronn/actions/runs/33434235499) | Timed out while uploading the bounded cache | `cargo test` passed in 27m55s and the marker was written; the post-cache upload was cancelled after 1m41s by the former 30-minute job ceiling, so no hot cache was seeded | Unavailable | Unavailable | 0 (warmup, excluded) |
| Direct bounded v2 cache — successful warmup after seed-budget fix | [GitHub Actions run 33438929531](https://github.com/DocRoms/Kronn/actions/runs/33438929531) | Backend green; explicit warmup miss; bounded cache marker and post-job save completed (the aggregate failed only on the subsequently fixed frontend warning budget) | `test-backend`: **24m 25s total**; `cargo test` 21m 22s; bounded cache upload 2m 38s; no runner-toolchain cleanup and no debug-tree copy | Unavailable | Unavailable | 0 (warmup, excluded) |
| Direct bounded v2 cache — verified hot hit | [GitHub Actions run 33441299481](https://github.com/DocRoms/Kronn/actions/runs/33441299481) | **Green**; explicit compiled-cache hit; every functional, quality, coverage, E2E and portability gate passed | `test-backend`: **13m 16s total**; cache restore 1m 16s; `cargo fmt` 6s; `cargo test` 11m 46s; post-cache step 1s — **1m 44s below the then-current 15-minute SLO** | 13m 16s (1 sample) | 13m 16s (1 sample) | 0 |
| Direct bounded v2 cache — second verified hot hit | [GitHub Actions run 33472489642](https://github.com/DocRoms/Kronn/actions/runs/33472489642) | **Green**; explicit compiled-cache hit; every functional, quality, coverage, E2E and portability gate passed | `test-backend`: **13m 33s total**; cache restore 1m 58s; `cargo fmt` 4s; `cargo test` 11m 21s; post-cache step under 1s — **1m 27s below the then-current 15-minute SLO** | 13m 16s (2 samples) | 13m 33s (2 samples) | 0 |
| Direct bounded v2 cache — third verified hot hit | [GitHub Actions run 33474123275](https://github.com/DocRoms/Kronn/actions/runs/33474123275) | **Green**; explicit compiled-cache hit; every functional, quality, coverage, E2E and portability gate passed | `test-backend`: **13m 12s total**; cache restore 1m 13s; `cargo fmt` 4s; `cargo test` 11m 45s; post-cache step under 1s — **1m 48s below the then-current 15-minute SLO** | **13m 16s (3 samples)** | **13m 33s (3 samples)** | **0** |

The populated rows above are real Actions evidence from this task. The
17m 32s hot cache-hit run with clippy already moved out still breached the
then-current 15-minute SLO by 2m 32s, split between pre-test overhead (disk cleanup running
unconditionally even though a cache hit needs less headroom) and post-test
cache staging that re-copies artifacts `actions/cache` will not re-save on an
exact-key hit. The subsequent review warmup then proved that both costs also
prevent the first cache from ever being seeded. The v2 layout removes them
from the measured job in every mode. Runs 33438929531, 33441299481,
33472489642 and 33474123275 now prove the complete sequence: the bounded
warmup survives its post-job save, three independent subsequent runs record
verified compiled-cache hits, and the measured backend job remains between
13m 12s and 13m 33s, with a 13m 16s median and 13m 33s P95, without removing
any blocking functional or quality gate.
[src: user: 2026-08-31: review reports GitHub Actions runs 33354549462 and 33354667035]
[src: user: 2026-08-31: reassignment reports GitHub Actions runs 33358154793, 33358156450 and 33368662050]
[src: user: 2026-08-31: escalation reports GitHub Actions runs 33378197164 and 33378199511 with cargo test 11m58, pre-test overhead 4m13, post-test staging 1m17]
[src: commit: 87d41331]

Ordinary jobs in the CI workflow have a 30-minute technical timeout; the
`test-backend` merge job has 20.
`test-backend-build` has 40 minutes to let a compiled-cache miss finish compiling and,
on `main`, save its cache; verified hot runs stay subject to the independent
10-minute SLO.
The E2E job (a dev-profile backend build) and the release build have 45 minutes.
The macOS portability job has 150 minutes: its lib-test rebuild took
29m13s in [run 36912793272](https://github.com/DocRoms/Kronn/actions/runs/36912793272/job/110539336655),
then the first suite passed as the former 30-minute limit cancelled the job,
leaving the maintenance and durable-cleanup suites unexecuted; a later cold
macOS build then outlived the 45 minutes set after that (runs 38620268259 and
38595597764), and in 0.15.1 the compile alone took 73 minutes with a cache hit
(run 39784513201). The budget covers every suite and the cache saving; Windows
has 45 minutes, after finishing 17 seconds under the former 30.
The required aggregate always runs,
includes `require-ci-label`, and fails when the label is removed or any other
gate is skipped or fails. A timeout is a functional failure; the SLO observer
does not retry, sleep, or mask it. An SLO breach is a warning, while missing,
duplicate, incomplete, or contradictory measurement evidence fails the
observer instead of publishing a misleading timing.
[src: file: .github/workflows/ci-test.yml:100#timeout-minutes] [src: file: .github/workflows/ci-test.yml:417#timeout-minutes] [src: file: .github/workflows/ci-test.yml:807#timeout-minutes] [src: file: .github/workflows/ci-build.yml:254-258#timeout-minutes] [src: file: .github/workflows/ci-build.yml:357#timeout-minutes]
[src: file: .github/workflows/ci-test.yml:1059-1101#ci-quality-gates] [src: file: scripts/ci/backend_ci_slo.mjs#requireCurrentBackendJob]

## Crate size

The backend is thirty-eight crates (`docs/architecture/backend-crates.md`) because the
memory one compilation needs follows the size of its crate. Two gates keep it
so:

- `backend/scripts/ci/crate_size.py` fails the quality job when a crate
  exceeds 200 000 lines, tests included. Run it locally with
  `python3 backend/scripts/ci/crate_size.py`; it prints every crate's size.
- `backend/scripts/ci/rustc_memory.py` fails `test-backend-build` when the
  compilation of one crate peaked over 7 GB, as measured by the rustc wrapper
  during the instrumented build. A cache hit compiles nothing and passes.

A failing gate is fixed by moving modules to another crate or adding a layer
crate, not by raising the limit.

## Test placement

| Change | Primary coverage |
|---|---|
| Pure Rust function | Unit test in the same module or its sibling `*_test.rs` |
| HTTP route / persistence contract | `backend/tests/` or the relevant DB test module |
| React hook / component | Adjacent `__tests__/` suite with Testing Library |
| Cross-page browser behavior | `frontend/e2e/specs/` using stable roles or `data-*` test hooks |
| Shell helper | `tests/bats/` |
| Python MCP/helper script | Its stdlib unittest suite under `backend/scripts/` |
| Desktop sidecar bootstrap | `backend/sidecars/docs/test_build_bundle.py` plus the platform build smoke test |
| Database migration | Migration registry test plus an upgrade/backfill assertion |

Use `frontend/src/test/apiMock.ts` for the shared frontend API mock. Its
completeness guard fails when a new API export is missing. Use the extended
Playwright fixture in `frontend/e2e/fixtures/kronn-fixture.ts` unless the test
explicitly owns boot/setup behavior.

An agent's API keys are mounted only when its settings card is expanded; an
agent with nothing else to set (OpenCode, Kiro) has no Edit button. Browser
specs should call `SettingsPage.openAgentConfiguration()` before inspecting
those controls; it waits for the mounted body and leaves an already-open card
open without changing any setting.
[src: file: frontend/e2e/pages/SettingsPage.ts:19-34#openAgentConfiguration]

Media browser specs use `openMediaLauncher()` to open the current panel rail
and explicitly select the test's local provider slot. Restoring an already-open
panel must not toggle it closed; relying on the default provider could launch a
real generation instead of the test stub.

Discussion run-card coverage drives the four inline source-message actions,
not the removed attached-runs strip. Read each expanded card inside the viewport:
off-screen cards intentionally defer hydration. A real wheel gesture cancels
the initial bottom-settling window before walking earlier messages.

The Settings axe scan supplies a populated, typed usage report at the external
collector boundary and waits for its cost and filter controls before scanning.
It tests the rendered usage UI, not the `ccusage` process or private operator
history; collector timeout behavior needs separate backend coverage.

`pnpm lint:theme` measures tokens statically: in the dark themes every text
role needs 4.5:1 on the surface ramp, also on a hover chip over elevated;
elsewhere faint/dim/ghost need 3:1. Status colours need 4.5:1 in every theme
(KT-1887); the light-theme cells that missed it are frozen in a baseline, see
[ui-lint-guards.md](conventions/ui-lint-guards.md). A fallback does
not excuse an undefined `--kr-*`; component-scoped properties drop the prefix.
White or black text pinned on a `--kr-*` fill is refused in stylesheets and in
inline `style={{ }}` objects alike.
`a11y-dark-themes.spec.ts` renders the main screens and a native action card in
`dark`, `arcade`, `gotham` and `matrix`, re-measures the text axe leaves undecided behind
gradients or pseudo-elements, and walks keyboard focus. It answers every non-GET
with 503 and stubs the WebSocket, so it may run read-only against a live backend.
`[src: file: frontend/src/styles/themeAudit.ts#textFloor]` `[src: file: frontend/src/styles/themeAudit.ts#measureTextContrast]` `[src: file: frontend/src/styles/themeAudit.ts#undefinedTokenUsages]`
`[src: file: frontend/src/styles/themeAudit.ts#forcedTextOnTokenBackground]` `[src: file: frontend/src/styles/themeAudit.ts#forcedTextInInlineStyles]` `[src: file: frontend/src/styles/themeAudit.ts#undeclaredCustomProperties]`
`[src: file: frontend/e2e/specs/a11y-dark-themes.spec.ts#readOnly]` `[src: file: frontend/e2e/specs/a11y-dark-themes.spec.ts#REMEASURED]` `[src: file: frontend/e2e/specs/a11y-dark-themes.spec.ts#proposedAction]` `[src: file: frontend/e2e/specs/a11y-dark-themes.spec.ts#focusStops]`

When a disposable backend runs in a container, run browser specs with local
provider stubs in the same network namespace. Their loopback callbacks then
reach the stubs, and destructive fixture cleanup uses the backend's real local
trust boundary. Do not spoof forwarding headers or weaken authentication to
make a remote runner look local. Keep this stack free of host credentials and
production data, serialize suites sharing its database, and collect artifacts
from a dedicated output directory.

## 0.9.4 interaction regression map

- `AgentSwitchPicker` tests cover the shared agent × reasoning-tier selection.
- `MarkdownComposerTools` tests cover edit/preview tabs, help disclosure,
  Markdown insertion and emoji examples.
- `NewDiscussionForm`, `ChatInput`, `QuickPromptForm` and `WorkflowWizard`
  suites cover their integration with those shared controls.
- Workflow wizard unit and browser suites cover step types, direct navigation,
  save/cancel availability and advanced-mode progressive disclosure.
- Multi-model discussion E2E covers one placeholder and one ordered reply slot
  per durable target, including late local-model replies.
- Backend runner and discussion tests cover exact provider/model attribution,
  target-tier persistence, LiteLLM failure diagnostics and explicit MCP
  discussion routing.

## 0.9.5 reliability regression map

- `backend/src/agents/runner_test.rs` pins the leading-thinking filter across
  split chunks, unclosed private reasoning and legitimate later literal tags.
- Discussion routing tests pin independent new-discussion fan-out, explicit
  handoff markers, duplicate suppression and collaboration policy.
- `frontend/src/hooks/__tests__/useWebSocket.test.ts` pins first connect,
  reconnect resync, pong deadlines, half-open close, backoff reset, stale socket
  callbacks and unmount cleanup.
- `frontend/src/hooks/__tests__/useBackendMonitor.test.tsx` pins fast outage
  recovery plus `online` and tab-visibility probes without healthy-state noise.
- `frontend/src/pages/__tests__/DiscussionsPage.test.tsx` pins the reconnecting
  explanation, active-room resync, interrupted-run cleanup and pre-receipt send
  rollback.
- `frontend/e2e/specs/ws-reconnect.spec.ts` proves the bell's outage alert and
  its single Notifications entry appear and clear in a real browser.
- `frontend/e2e/specs/disc-send-receipt-resilience.spec.ts` proves a failed
  pre-receipt send restores the exact draft and removes the optimistic message.

## 0.9.6 reliability regression map

- `backend/src/api/disc_prompts.rs` tests pin first-turn Planning discovery,
  explicit CLI discussion targeting, native HTTP-agent instructions and Vibe's
  honest human-gated fallback.
- `backend/src/api_tests.rs` proves an HTTP agent can read a plan and create an
  idempotent task in the current discussion while Kronn owns discussion scope,
  actor identity and source-message provenance.
- `backend/sidecars/docs/test_build_bundle.py` pins Windows UCRT64 precedence,
  the dynamic `setup-msys2` install location, loader diagnostics and the rule
  that Cargo caches never archive Python/PyInstaller output. Desktop CI builds
  the sidecar before Rust,
  verifies each DMG checksum, mounts it and strictly verifies the contained
  application signature.
- The same desktop sidecar build freezes `kronn-mcp` and runs
  `backend/sidecars/mcp/smoke_bundle.py` on the target platform. Its relocated
  executable starts with an empty PATH, reports a fresh bridge fingerprint and
  makes a real MCP-to-HTTP call to an ephemeral backend. This complements the
  Rust launch/configuration tests and Python stale-bridge tests; installed-app
  Claude authentication and OS trust checks remain separate qualification.
- `WorkflowDetail.steps.test.tsx` pins the workflow step inspector's default
  Preview tab, shared focused editor, save/refresh path and draft cancellation.
- `backend/src/db/agent_dispatch.rs` pins distinct queued, claimed,
  agent-started and settled timestamps. `backend/src/workflows/batch_step.rs`
  expires a real eight-child BatchQuickPrompt under an accelerated active-time
  budget and proves that all eight dispatches settle as cancelled, none remains
  active and no discussion retains `awaiting_agent`.

## 0.9.7 reliability regression map

- Discussion-prompt, MCP-initialization and join-protocol tests pin the shared
  rich-output contract: Mermaid diagrams, sandboxed HTML previews and
  CSV/XLSX/PPTX export are discoverable by native and CLI agents without
  loading the full document-generation manual. Mermaid component tests also
  pin shared, bounded zoom controls across inline and fullscreen rendering.
- Discussion dispatch, component and browser tests pin a durable attributed
  error for an unavailable native agent, the shared model/provider diagnostic
  card, and an idempotent one-target retry anchored to the original turn. A
  failed LiteLLM target cannot replay successful Claude, Codex or Ollama
  siblings, and legacy structured 404 messages remain parseable.
- Discussion-session and peer-wait suites pin expected-room resume, credential
  rotation rollback, cursor-based peer receipts and content-free awareness.
- Workflow workspace, dispatch and restart suites pin shared ownership leases,
  inherited child references, safe terminal cleanup and stale-child cancellation.
- Template tests exercise every executing step family and reject unknown keys,
  unsupported filters and unclosed placeholders before side effects.
- LiteLLM workflow integration performs a real two-request tool loop against a
  scripted OpenAI-compatible server; catalogue tests pin project/global API and
  Quick API scope, read-only Planning and secret-free durable receipts.
- Plugin portability unit and browser tests require explicit post-import scope
  confirmation and prove the default Global choice reaches the persisted config.
- Project audit tests distinguish legacy evidence, bootstrap, completed audit,
  human attestation and validation; Context Audit tests pin persisted drift.
- `backend/sidecars/docs/test_build_bundle.py` pins Windows UCRT discovery and
  diagnostics. Desktop CI additionally rejects any incomplete or empty
  four-platform installer matrix.
- The axe browser suite scans Projects, Discussions, Plugins, Workflows and
  Settings against a zero serious/critical baseline and attaches exact targets.

The browser tests deliberately simulate network boundaries without launching a
paid agent. Unit and integration suites own transport edge cases; Playwright
owns the assembled UI contract. Restarting the CI runner's backend process from
inside a browser spec is intentionally avoided because it couples the test to
process ownership and creates a flaky global side effect.

## Serde warnings during type generation (KT-2621)

A clean `cargo build --locked` in each of `backend` and `desktop/src-tauri`
reported the same 18 declarations. Test builds may compile a crate twice.
Compare the attributes and their owners before counting diagnostics.

Eleven request fields use `optional_field` to distinguish a missing key,
a key set to null and a value. They are `CreateSkillRequest.project_id`,
`UpdateDiscussionRequest.{model,connection_id,execution_variable_retention_days}`,
`UpdateLivePageDatasetRequest.max_age_days`, `UpdatePlanningTaskRequest.{parent_id,blocked_reason}`
and `UpdateWorkflowRequest.{project_id,concurrency_key,project_scope,retention}`.
The decoder changes how the server applies the patch. The wire types stay
the same. `ShadowMergeReport.note_code` can also be missing in old reports.
The serializer writes null when no code is available, so the generated
type now accepts both omission and null. An unknown code still leaves the
English note readable.

[ts-rs 12.0.1](https://docs.rs/crate/ts-rs/12.0.1) still reports the six
input rules below. Keep the Serde checks in place. Recheck each diagnostic
when upgrading the derive macro.

| Declaration | Input handled by Serde | TypeScript contract |
| --- | --- | --- |
| `ScopeAccess::Plan` | `alias = "write"` | Emit `plan` |
| `WorkerCommitHooks::Sandboxed` | `alias = "main_checkout"` | Emit `sandboxed` |
| `SessionBudget.max_active_hours` | `alias = "max_age_hours"` | Emit `max_active_hours` |
| `DeliveryRefusal::Unknown` | `other` catches future reasons | Emit `unknown` |
| `LivePageWrite` | `try_from` permits omitted `value` only for `clear` | The normalized write always contains `value`, possibly null |
| `TaskWorkerScope` | `deny_unknown_fields` rejects extra keys in each mode | The tagged union lists each mode's keys. Structural typing cannot guarantee strict rejection of extra keys. |

Run `make typegen` and inspect the generated diff. The contract tests in
`backend/src/models/wire_contract_tests.rs`, `backend/src/core/session_budget_test.rs`
and `backend/src/workflows/shadow_merge.rs` check both JSON and the declarations.

## Useful focused commands

```bash
cd frontend
pnpm vitest run src/hooks/__tests__/useWebSocket.test.ts
pnpm vitest run src/hooks/__tests__/useBackendMonitor.test.tsx
pnpm vitest run src/pages/__tests__/DiscussionsPage.test.tsx
pnpm playwright test e2e/specs/ws-reconnect.spec.ts \
  e2e/specs/disc-send-receipt-resilience.spec.ts
```

```bash
cd backend
cargo test leading_thinking_filter
cargo test discussion
```

### Short local runs with prebuilt tests (KT-2640)

With one shared Cargo target, even a prebuilt nextest selection can wait
for Clippy to release the build lock. For a short selection, pass the same
arguments used for the prebuild, omitting `--no-run` on the second command.
From `backend/`, with your usual Cargo build limits in the environment, run

```sh
cargo nextest run --no-run --locked --lib -p kronn-models -E 'test(core::room_lang::)'
../scripts/check-prebuilt.sh --locked --lib -p kronn-models -E 'test(core::room_lang::)'
```

Skip the first command if the selection is already compiled. The helper
runs the selected tests in the foreground, then runs
`cargo clippy --workspace --locked --all-targets -- -D warnings` even if
the tests failed. It returns the first failing exit status. Both commands
inherit the same target and job budget. Hold any shared validation lock
around the pair. This gives short tests priority and leaves no background
job. The pair can take longer overall because the commands do not overlap.
On long suites the entire test run would delay lint feedback.
[src: file: scripts/check-prebuilt.sh:1-18]

## Tooling

- Node: package constraint `>=23.6.0`; CI uses Node 24.
- Package manager: the `packageManager` field pins pnpm.
- Frontend unit runner: Vitest with happy-dom and Testing Library.
- Browser runner: Playwright Chromium by default; see
  `frontend/playwright.config.ts` and `frontend/e2e/README.md`.
- Coverage: `cd frontend && pnpm test:coverage`; backend coverage runs in CI.
