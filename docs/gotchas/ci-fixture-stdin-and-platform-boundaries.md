# CI fixtures must consume stdin and compile across platforms

## ACP subprocess completion

The September 8 coverage job failed in the Claude adapter's two-turn test
with `write claude prompt: Broken pipe (os error 32)`. The adapter writes the
prompt to its child's stdin, but the success fixture emitted its result and
exited without reading that pipe. Whether a small prompt fit before the child
exited was a scheduling accident, not a coverage-threshold failure.
[src: file: backend/src/acp/claude_adapter.rs:457-485#write_all]
[src: file: backend/src/acp/claude_adapter.rs:793-814#FIXTURE_BODY]
[src: url: https://github.com/DocRoms/Kronn/actions/runs/34250607216/job/102143783105]

The fixture now drains stdin before emitting its response. The existing
create/resume test sends a large Unicode prompt on both turns and retains its
session and response assertions. A prompt larger than pipe capacity exposed
the old fixture deterministically: the regression failed with the same broken
pipe before the drain was added and passed afterwards. No production write
error is swallowed, and no retry, sleep or timeout increase was added.
[src: file: backend/src/acp/claude_adapter.rs:793-814#FIXTURE_BODY]
[src: file: backend/src/acp/claude_adapter.rs:824-878#create_then_prompt_uses_session_id_then_resume_uses_resume_flag]
[src: file: backend/src/acp/claude_adapter.rs:467-484#prompt_write_failure]

## Windows compilation is not POSIX execution

The portability job compiles the complete Rust test library even when it
executes only the worktree, maintenance, orchestration and Windows-to-WSL
launch test groups. An
unconditional Unix import/chmod in the ACP fixture helper and an unconditional
Unix symlink in the source-explorer test therefore blocked that Windows job.
[src: file: .github/workflows/ci-build.yml:235-290#test-backend-portability]
[src: url: https://github.com/DocRoms/Kronn/actions/runs/34250607216/job/102143783376]

On Unix the ACP helper runs the script directly. On Windows it warms up
the fixture through a shell. The directory-link test uses each platform's
symlink operation and still fails if setup fails.
[src: file: backend/src/acp.rs:245-405#write_fixture_script]
[src: file: backend/src/api/ai_docs.rs:2150-2186#a_symlinked_directory_is_refused_however_it_is_named]

## Writing scripts in concurrent tests

Use `core::test_mode::write_executable` for scripts that tests run, including
rewrites. Use `write_executable_with_mode` to preserve a specific mode such
as `0o700`. On Unix a child process writes the file. Otherwise, a concurrent
fork can inherit the test process's open writer and Linux can reject the
next launch with `ETXTBSY`. On Windows the helper writes a regular file.
[src: file: backend/src/core/test_mode.rs:73-75#write_executable]
[src: file: backend/src/core/test_mode.rs:82-103#write_executable_with_mode]

Run `python3 scripts/ci/lint_test_executables.py` to check for direct writes
and executable permissions on the same path expression in a test function.
Review aliases and writes split across functions separately.
[src: file: scripts/ci/lint_test_executables.py:56-94#findings]

## September 13 bounded evidence

On parent `a30e9f237d5388d288424c46823c877fa97effa6` plus these three test-file
changes: 67 ACP tests and 36 source-explorer tests pass with no failures or
skips; formatting and strict all-target Clippy pass. The exact extracted helper
and symlink statements were also compiled to metadata for the already-installed
`x86_64-pc-windows-msvc` target: three compiler errors before the platform
branches, zero afterwards. This is a compile-only fragment check, not a full
backend cross-build or Windows filesystem execution.

Local immutable logs, source snapshots and receipts are under
`/private/tmp/release-013-takeover-proof.XMDShb/` (the `acp-pipe`,
`acp-adapters`, `ai-docs`, `fmt`, `clippy` and `windows-fixture` records).
Fresh full backend/frontend, coverage and Windows CI on the final integrated
release candidate remain separate requirements. The existing macOS linker
compact-unwind warning and ts-rs attribute notices are not resolved here.
