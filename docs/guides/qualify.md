# Check a branch before pushing

Run `make qualify` from a clean checkout after committing your changes.
Use the normal development tools, Python 3.10 or later, the pinned pnpm,
the Bats submodules (`git submodule update --init --recursive`), jq and
`make install-dev-tools`. Set `BASE=origin/another-branch` for a stacked PR.
The default comparison is the merge base with `origin/main`.

```sh
make qualify QUALIFY_ARGS=--plan
make qualify
make qualify-status
make qualify QUALIFY_ARGS="--only fmt clippy types"
make qualify QUALIFY_ARGS="--fresh --jobs 1"
```

The plan lists the check names, directories and commands. The first run can
download dependencies, pull images and build several Rust profiles. Budget
disk space for a new build tree. With two lanes by default (one to three),
independent checks can overlap. Rust uses one lane. A failed prerequisite
skips its dependents and independent checks finish. Any failure exits nonzero.
A missing tool, a different operating system or a GitHub-only action is a
`SKIP` with a reason. Address missing prerequisites before relying on the
result. Audit databases, runner images, labels, caches, artifacts, PR-body
screenshots and the final DCO and gate decisions still depend on CI.
The local sign-off check compares each non-merge commit with its author.

Each result includes elapsed seconds. Failures show the first errors and
the end of the log. Full logs live in `target/qualify/logs` until the next
execution of that check. The command keeps Cargo outputs inside this
checkout and gives each check fresh temporary data. Use a private
`frontend/node_modules` because the install step updates it. Browser tests
use separate ports and start their own backends through
`scripts/e2e-sandbox-backend.sh`. On non-Linux hosts, Linux Clippy also
runs in Docker using the Rust image pinned in `backend/Dockerfile` and
the tracked sources. If coverage tooling is missing, nextest still runs
and the coverage checks say why they were skipped.

## Reruns

`PASS` means executed here. `REUSED` names the green commit. On a clean
tree, Rust checks can be reused from an ancestor with the same base, plan,
platform and tool versions when only UI source files changed. Shared
files, generated types, files referenced from the backend, renames from
outside the UI, or uncertainty cause a rerun. Desktop checks consume the
frontend bundle and run again. A new attempt revokes its previous green
before starting. Dirty checkouts neither consume nor store results.
Use `--fresh` after a change to the host that the tool versions cannot
describe. `--only` includes the named checks and their prerequisites.

## See who is compiling

`make qualify-status` shows waiting and running builds by branch, command,
PID and time. A waiting build names the current holders. The queue lives
under `~/.cache/kronn/build-queue` and coordinates cooperating processes
for this user across checkouts. The default allows one build per four
logical CPUs, with a minimum of one and a maximum of two. Set
`KRONN_WORKER_MAX_CONCURRENT_BUILDS` to a positive integer to override it.
If concurrent callers disagree, the smallest active limit wins. The OS
releases each process's ticket on exit.

A review or manual validation can join the same queue from its working
directory. For example, from `backend`, run
`python3 ../scripts/ci/qualify.py --build cargo check --locked`. This form
only queues the command. Keep its build directory private.

The backend uses this same queue for worker warm-ups, seed refreshes,
integration validations and recognized build commands in Quick Exec and
workflow Exec steps, including setup. **Settings → Workers** sets the
backend's limit for new tickets. Clear it to use the environment or CPU
default. Standalone qualification still reads the environment. Backend
tickets show a working directory name and a category, keeping potentially
sensitive arguments out of the queue.

Kronn recognizes direct commands such as `cargo test`, `go build` and
`npm run build`. It cannot see inside a third-party CLI, arbitrary script
or terminal. Use the wrapper above for a manual build. Lightweight worker
turns do not reserve a build slot. The capacity dashboard (KT-1690) and
task-worker priority (KT-1700) are separate from this FIFO (KT-1772).

## Sign-off checks (KT-2614)

The maintainer accepted capitalization variants of the sign-off label.
Use `git commit -s` to generate the standard trailer. The local
`signoffs` check and the pull request workflow both require the commit
author’s name and email with their original capitalization.
[src: file: scripts/ci/qualification/helpers.py:13-28#signoffs]
[src: file: .github/workflows/dco.yml:12-15#dco-check]

We compared the [0.5.0](https://github.com/christophebedard/dco-check/blob/0.5.0/dco_check/dco_check.py)
and [0.6.0](https://github.com/christophebedard/dco-check/blob/0.6.0/dco_check/dco_check.py)
commit checks on the same eight synthetic Git commits. The local regression
test repeats the 0.6.0 expectations without a network connection.
[src: file: backend/scripts/ci/test_qualification.py:91-114#test_only_the_signoff_key_is_case_insensitive]

| Commit trailer | 0.5.0 | 0.6.0 |
| --- | --- | --- |
| Standard label and matching author | Pass | Pass |
| Lowercase label | Fail | Pass |
| Mixed-case label | Fail | Pass |
| Missing sign-off | Fail | Fail |
| Different author | Fail | Fail |
| Different capitalization of the name | Fail | Fail |
| Different capitalization of the email | Fail | Fail |
| Different email with the same name | Fail | Fail |

## Changing CI

`scripts/ci/qualification/workflows.py` assigns each PR step, in order, to
a local check or a named exclusion. When a workflow changes, review the
commands, conditions and matrix, update the mapping and local plan, then
update its review digest from the drift diagnostic. Run
`python3 backend/scripts/ci/test_qualification.py`. The backend quality job
runs that test too. The digest catches a replacement even if the number
of steps stays the same.

## One test, or one screenshot

`--only` takes the name of a check, not of a test. While you work, run only
what covers your change:

```sh
cd backend && cargo nextest run --workspace --lib -E 'test(review_request)'
cd frontend && node_modules/.bin/vitest run src/pages/__tests__/Dashboard.test.tsx
cd frontend && node_modules/.bin/vitest run src/pages -t "part of a test title"
```

`test(...)` matches a part of the test's path. Check that the summary counts
at least one test: a filter that matches nothing proves nothing.

For a page of Kronn, follow
[How to capture locally](../conventions/pull-requests.md#how-to-capture-locally).
