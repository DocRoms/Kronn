# Security scan of MCP servers and skills (KT-2257, lot 1 of KT-2256)

An MCP server, a skill, or a repository's `.agents/skills` folder is content
written by someone else that an agent reads in full. Its author controls every
byte, and for an MCP server every later `tools/list` answer too. Lot 1 is a
deterministic scan (level 0, "L0"): fixed rules, no model, no network call. It
shows what it found and blocks nothing; gating, review and the semantic levels
come in later lots.

## What the attacker can try, and what L0 answers

| Attack | L0 rule ids |
| --- | --- |
| Instructions a person does not see: Unicode tag characters, direction overrides, zero-width and other invisible code points, look-alike letters in a name | `unicode.*`, `encoding.invalid_utf8` |
| Instructions that vanish once rendered: HTML comments, Markdown link definitions nothing links to | `html.comment`, `html.unterminated_comment`, `markdown.hidden_reference` |
| A comment dressed as one of Kronn's own markers | `html.forged_marker` |
| A payload encoded so that no rule matches it | `encoded.base64` (every rule runs again on each decoded layer) |
| Launch settings that run unpinned or piped code, or carry a secret | `config.unpinned_latest`, `exec.pipe_to_shell`, `exec.shell_true`, `config.secret_in_args`, `config.secret_in_env`, `config.env_injection` |
| A skill that reaches for credentials, calls out, ships scripts or links outside its folder | `content.sensitive_path`, `content.external_endpoint`, `skill.script`, `skill.reference_outside` |
| A tool that takes the name of another server's tool, or tells the agent how to use it | `tools.shadow_name`, `tools.shadow_reference` |
| A server that changes its tools after it was adopted ("rug pull") | the pinned `tools/list` hash, below |
| Making the scanner hang, crash or lie | the limits, below |

Kronn's markers (`<!-- kronn:… -->` with a fixed grammar) with fixed values
yield no finding; a comment that starts like one and holds anything else is
`html.forged_marker`. A slug is lowercase, at most 24 characters, with one
separator, and `kronn:spec` is only Kronn's own format URL. Section and handoff
markers carry a free value: chained, they could still spell words, so they are
skipped only in text Kronn wrote (its builtin skills) and reported as
`html.comment` in any other.
[src: file: backend/src/core/l0_scan.rs:1206-1236#is_kronn_marker]

## States and severity

| State | When |
| --- | --- |
| `blocked` | a tag character outside the three subdivision flags (England, Scotland, Wales), or a direction override: nothing legitimate needs them |
| `flagged` | any other finding |
| `no_signal` | everything was scanned and nothing matched. Shown as "No signal found — not a guarantee" |
| `unscanned` | nothing was found, but part of the input was not scanned; `incomplete_reasons` says which |

There is no "safe" state and no green badge. Fixed rules recognise only what
they were written for: an instruction in plain, visible words passes all of
them. `blocked` is a severity name; lot 1 gates nothing.
[src: file: backend/src/models/security_scan.rs:13-18#ScanState]

A finding carries its rule, its severity, where it is (`SKILL.md`, `args[2]`,
`tool "x" › description`), a byte offset, the number of base64 layers it was
under, and a `payload`: what the hidden or encoded content decodes to, cut to
300 characters, with every invisible code point written `\u{…}`. The payload is
plain text; the UI shows it in a `<pre>` and never renders it.

A payload never carries a secret: values of environment variables are never
quoted, a secret argument shows only that one is there
(`--password=***REDACTED***`), an address keeps its scheme, host and port with
every path segment written `…` and no query, fragment or credentials, every
payload goes through Kronn's redactor first, and a decoded layer that is itself
a secret is shown as `encoded secret, not shown` (and still scanned inside).

**Agents never receive a payload.** `mcp_list` and `skill_get` (native, and
the bridge through `GET /api/mcps` and `GET /api/skills/{id}/security` with a
bridge token) give the rule, the place and the depth with `payload_withheld:
true`. Otherwise the scanner would decode a hidden instruction into clean text
for the very model it is meant to protect. A person reads the payload on the
Plugins page or the skill page.
[src: file: backend/src/api/security_scan.rs:687-689#withhold_payloads]

## Limits

The scanner is a pure function over bytes: it opens no file, no socket and no
process, and a unit test reads its source to keep it so. Each bound below, when
reached, makes the report incomplete (`unscanned` unless something was already
found) instead of being skipped silently.
[src: file: backend/src/core/l0_scan.rs:23-36#MAX_INPUT_BYTES]

| Bound | Value |
| --- | --- |
| One text | 512 KiB |
| One scan, decoded layers included | 4 MiB |
| base64 layers followed | 3 |
| Findings kept | 200 |
| JSON nesting hashed and scanned | 64 |
| Files of one skill folder | 200 |
| Entries of one skill folder walked, directories included | 2000 |
| Bytes read from one skill folder | 4 MiB |
| Entries of each list of a drift (the rest is counted in `omitted`) | 50 |
| One `tools/list` answer read from a server | 2 MiB, 20 pages, 2000 tools, 10 s |

## `tools/list` pinning

Kronn itself connects to an MCP server in one place: the connection check of
the Plugins page (one plugin, or "test all"). After the handshake that check now
asks `tools/list`, over stdio or streamable HTTP, and records the answer.
[src: file: backend/src/api/mcps.rs:1335-1381#probe_plugin]

The tools are sorted by name and written as canonical JSON (sorted keys), then
hashed with sha256. The first answer of a connection is the pin. A later answer
with another hash marks the connection drifted and stores the difference: tools
added, tools removed, descriptions changed (before and after), and tools whose
schema changed under the same name (whether or not the description changed
too). The first difference is kept: a later answer, even one that matches the
pin again, never erases it, and the UI shows a drifted connection whatever its
report says. Each answer is also scanned (names, descriptions, the whole schema)
and compared with the tool names of the other connections for shadowing.

Hashing and scanning run before the write connection is taken, and only the
result is stored. `GET /api/mcps` reads with a read connection, then decrypts
and scans outside it; `POST /api/mcps/refresh` closes its transaction before it
scans. Reports are cached by a hash of what they read.
[src: file: backend/src/db/mcp_tools_pins.rs:28-89#record_answer]

`GET /api/mcps` returns, in `security`, one status per connection: the report
(launch settings and tools together, the worst of both) and the pin. A bridge
token, and the native `mcp_list`, compute the statuses over the connections in
reach only, so that no shadowing finding names a server of another project. Any
agent (a bridge token, or the `X-Kronn-Agent` marker a CLI launched from the
host sends) gets findings without payloads and a drift with tool names only
(`text_withheld`); the bridge strips both again on its side.
[src: file: backend/src/api/security_scan.rs:474-570#mcp_statuses]

## Skills

A custom skill is hashed and scanned per stored version: the subject is
`custom-x@N`. A skill a repository holds is hashed over its `SKILL.md` and every
file of its folder (symlinks are not followed and make the report incomplete).
`GET /api/skills/security` lists every status, `GET /api/skills/{id}/security`
(optionally `?version=N`) returns one, and `skill_get` carries it in `security`.
[src: file: backend/src/api/security_scan.rs:1021-1029#skill_status]

## Threat model

**Assets.** The agent's instructions (what it will do with the person's
repositories, credentials and network), the person's secrets held in launch
settings, and Kronn's availability (one write connection serves every request).

**Attacker.** Whoever publishes an MCP server or a skill, or can commit to a
repository Kronn opens: they control every byte of `tools/list`, of a skill
folder and of launch settings copied from their README. They do not control
Kronn's code, its database or the person's browser.

| Threat | Answer |
| --- | --- |
| Hidden instructions reach the agent | the scan shows them to the person; the agent gets the finding without the decoded text |
| The scan says "fine" about something it did not read | no `safe` state; any reached bound makes the report incomplete (`unscanned`), never `no_signal` |
| The scanner leaks a secret into the UI, an agent or a log | masked secrets, masked address paths, the redactor on every argument, no environment value |
| A finding reveals another project's servers to an agent | statuses computed within the caller's project |
| Input built to make the scan slow or blocking (huge or wrapped base64, deep folders, FIFOs, endless event streams, many tools) | linear passes, bounds on bytes, entries, findings, pages and comparisons, non-blocking opens, scans outside the write connection, cache by hash |
| A server changes its tools after it was trusted, then changes back | the first drift is kept and stays visible |
| A Kronn marker carries a sentence | in third-party content only markers with fixed values are skipped; a section or handoff marker is shown as an HTML comment |
| The UI is spoofed by direction overrides or invisible characters in names | every displayed field is escaped `\u{…}` and isolated (`unicode-bidi: isolate`) |

**Out of reach of lot 1.** Plain visible instructions, meaning, and anything an
agent CLI reads from a server on its own (below). Lot 2 (KT-2258) adds review
and gating; its owner rule: an upgrade never blocks a plugin that was loading,
`flagged` never stops one, and only `blocked` content first seen after lot 2 is
refused, at the cost of one click.

## Known limits of lot 1

- Agent CLIs connect to MCP servers themselves. Kronn pins what **its** check
  read; a server can answer the agent differently. Run the check again to
  compare.
- Only `tools/list` is read: the `instructions` an `initialize` answer carries,
  which agent CLIs put in the prompt, are not scanned yet.
- SSE-only servers are not read: their status stays `unscanned`.
- Drift is sticky: once a connection drifted it stays marked, and there is no
  "accept this list as the new pin" action yet.
- An implicit latest is not flagged: `npx -y pkg` with no version, `uvx pkg`,
  an untagged docker image. Only an explicit `@latest` or `:latest` is.
- Look-alike letters are recognised from a fixed table: mixed scripts outside
  it and ligatures such as U+FB01 pass.
- base64 is decoded as UTF-8 text only: UTF-16LE (PowerShell
  `-EncodedCommand`) is not opened.
- NEL (U+0085) and the blank Braille pattern (U+2800) are not in a hidden class.
- The rules are lexical. They do not understand what a description asks for.
  Not recognised either: a percent-encoded `..` (`%2e%2e/`), HTML `href` and
  `src`, `<details>` or `hidden` blocks, a `curl host/path` with no scheme, the
  title of a reference that is used, one variation selector per CJK character.
- Skill files are opened without following a link at the last path component
  (`O_NOFOLLOW`, Unix only). A local process racing the scan could still swap a
  directory above it for a link: a concurrent writer on the machine is outside
  this lot's attacker.
- A tool name longer than 256 bytes is not searched for in other servers'
  descriptions (an exact name collision is still `tools.shadow_name`). Making
  every other server `unscanned` would hand that switch to one server.
- A repository skill whose `SKILL.md` sits at the repository root makes its
  folder the whole repository: the walk stays within its bounds but reads
  unrelated files.
