# Security Policy

## Supported Versions

Kronn is in active pre-1.0 development. Security fixes are applied to:

- The **latest minor release**: the minor line of the most recent release
  tag on GitHub, whatever its number.
- The `main` branch.

Older minor versions do not receive backported fixes. Upgrade to the
latest tag for security updates.

| Version | Supported          |
| ------- | ------------------ |
| Latest minor release (newest `x.y.*` tag) | :white_check_mark: |
| Any older minor release | :x: |

## Reporting a Vulnerability

**Please do not open a public GitHub issue for security reports.** Public
issues are indexed by search engines and notify everyone watching the
repo before a fix is available.

Instead, use **GitHub's private security advisories**:

➡️ [Report a vulnerability](https://github.com/DocRoms/Kronn/security/advisories/new)

This route is private, read by the maintainers only, and lets us
coordinate a fix and a coordinated disclosure with you.

### What to include

A useful report contains:

- Affected version (output of `kronn --version` or the release tag).
- A minimal reproduction or steps to trigger the issue.
- The impact you observed (information disclosure, RCE, auth bypass,
  data loss, denial of service…).
- Your suggested severity (Low / Medium / High / Critical), if you have
  one.
- Whether the issue is already public anywhere.

### What you can expect

- **Acknowledgement** within 5 business days.
- **Initial assessment** within 10 business days, including a target fix
  window.
- **Fix + advisory** published together once the patch ships. The
  advisory will credit you (unless you ask to remain anonymous).

We aim to ship security fixes in the next patch release. For Critical
issues with a working exploit, we may ship an out-of-band patch.

## Scope

In scope:

- The Kronn backend binary (Rust / Axum).
- The Kronn frontend (React, served by the backend).
- The desktop bundles (Tauri / packaged builds).
- The default MCP servers and templates shipped with Kronn.

Out of scope:

- Third-party AI providers (Anthropic, OpenAI, Google…) — report to the
  vendor.
- Third-party MCP servers the user installs themselves.
- Self-hosted misconfigurations where a user deliberately exposes the
  backend port without authentication on a public network.
- Findings from automated scanners without a working proof of concept.

## Hardening notes (for self-hosting)

Kronn is designed to run locally or on a trusted network. If you expose
it beyond `localhost`:

- Always enable authentication (`auth_enabled`) and put it behind a
  reverse proxy with TLS.
- Treat the encrypted vault directory (`~/.kronn`) as a secret — back
  it up but don't store it on shared drives.
- Audit the MCP servers you install: an MCP server runs with the same
  filesystem access as the agent it serves.

These are not vulnerabilities in Kronn itself, but they're the most
common ways a Kronn deployment ends up exposed.

## Known residual risks

- **Windows desktop build — project writes are check-then-write.** On
  macOS and Linux the writes Kronn makes inside a project through its
  rooted primitive (docs, native agent files, templates, seeds, the audit
  state folder, and the writers that run right after an agent that the
  document below lists: the placeholder and audit-date fills, the remit guard,
  the step guard, the anti-hallucination section, the tech-debt index and
  decisions, the ADR settlement, the cross-audit outputs, the document
  repair, the provenance record, the reconciliation) go through directory
  file descriptors opened with `O_NOFOLLOW`; the files they read back into
  the project are read the same way, so a folder swapped for a symlink while
  Kronn works is never written through nor copied from. The local git
  exclude and the lane seed marker, written after an agent, do not follow
  git's `commondir` / `gitdir:` pointers nor a task lane's `.git` file: the
  exclude of the audited project is a plain `<repo>/.git/info/exclude`, a
  lane's rule goes to the common git directory resolved from the registered
  checkout (never from the lane), and the lane's git directory is the one the registered checkout recorded
  (a lane whose pointer was moved is refused). Only the `.kronn/` rule of
  worktree creation and the MCP settings route still follow git's answer;
  neither runs after an agent. This is not every write nor every read: the
  by-path exceptions are listed in the document below (among them the files a
  spawned `git` or an agent writes, the root agent pointers, skills and
  profiles, the audit-cancel cleanup, the copy of untracked files into a new
  worktree, a few read-only views, counters and a file size that read by path
  and write nothing from it, and the settings and context-file routes
  (`learning_doc`, `context_files`, `mcp_scanner`), which do not run right
  after an agent). Windows has no such primitive in use:
  Kronn checks the path for links, then writes it. A folder swapped for a
  link in that window is not excluded. Creating a symlink on Windows needs
  elevated rights or developer mode, so Kronn accepts this rather than
  refusing to write there. A rooted primitive for Windows is tracked as
  KT-1609 (planned for 0.15.4; 0.15.3 ships without it). Any other platform
  that is neither unix nor Windows refuses these writes. Details:
  `docs/operations/fs-guard-rooted-writes.md`.
- **Without an authenticator, an agent on the same machine can read Kronn's
  secrets through the local API.** While no authenticator is enrolled (the
  default), a command an agent runs on the machine can call Kronn's API on
  the loopback address directly, for example
  `curl 127.0.0.1:<port>/api/config/export`, and get Kronn's whole export,
  plugin arguments in clear included. Kronn refuses this read through the
  agents' MCP `api_call` tool and with a bridge token; a raw loopback request
  is not refused. Enrolling an authenticator in Settings › Security closes
  it.
