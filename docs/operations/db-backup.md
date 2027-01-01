# DB backup runbook

## What's at risk

`~/.config/kronn/kronn.db` (or `$KRONN_DATA_DIR/kronn.db`) holds
**every** Kronn artefact:

- Discussions + messages
- Workflows + runs + step results
- MCP configs + encrypted env vars
- Skills, profiles, directives
- Quick prompts, quick APIs
- Token usage history

A disk corruption, accidental `rm`, or partial write during a power
loss = **lost forever** without a copy.

## Built-in backups

Kronn writes three kinds of copies. The scheduled one is built from the
environment by `[src: file: backend/src/core/backup.rs#BackupScheduler]`;
the manual one is `[src: file: backend/src/api/setup.rs#db_backup]`;
the pre-migration one is described below.

| Copy | When | Where |
|------|------|-------|
| Scheduled | every `KRONN_BACKUP_INTERVAL_HOURS` (default 24, `0` disables), keeps `KRONN_BACKUP_KEEP` (default 7) within `KRONN_BACKUP_MAX_GIB` (default 20) | `KRONN_BACKUP_DIR`, else `<data_dir>/backups/kronn-auto-*.db` |
| Manual | Settings → Database → Backup (`POST /api/db/backup`) | `<data_dir>/backups/kronn-*.db` |
| Pre-migration | at boot, only when a migration is pending | `<data_dir>/kronn.db.backup` |

Scheduled and manual copies use `VACUUM INTO` on their own read-only
connection (`snapshot_database`). It reads one WAL snapshot, so the write
connection keeps committing during the copy, and it skips free pages, so a
copy is the size of the live data rather than of the file. While it runs the
WAL cannot be checkpointed past that snapshot and grows with the writes made
meanwhile. A paged `backup.step(N)` was rejected: from another connection it
restarts whenever the writer commits between two steps, so a large copy on a
busy instance may never finish, and from the write connection it freezes every
writer. The copy is staged in an owner-only `.<name>.partial` directory,
synced, then renamed, and it is refused with a log line naming the free and
needed space when the target disk lacks room (live data + 10 % + 512 MB).

KT-2141 — copies filled a disk on their own. Now:

- **Nothing is left behind.** The staging directory is removed when the copy
  fails, returns early or panics. At boot, under the maintenance lock, Kronn
  sweeps what an interrupted process left: `.kronn*.db.partial` directories,
  orphan `-journal` files of a copy, and `kronn.db.backup.tmp`.
  `[src: file: backend/src/core/backup_files.rs#sweep_partials]`
- **A free-space floor.** A copy is refused when the disk would keep less than
  `server.disk_critical_gib` (5 GiB) once it is written. The refusal is logged
  and shown in Settings → Disk until the next successful copy.
  `[src: file: backend/src/core/backup.rs#snapshot_database_checked]`
- **A byte budget.** After each copy, the oldest copies go past
  `KRONN_BACKUP_KEEP` or once all of them exceed `KRONN_BACKUP_MAX_GIB`, with
  their `-wal`/`-shm` files. The newest copy always stays, even alone over the
  budget. `[src: file: backend/src/core/backup_files.rs#prune_backups]`
- **Visible and purgeable.** `GET /api/maintenance/disk` lists every copy (scheduled,
  manual, pre-migration) and every leftover, with the policy and the last refusal.
  `POST /api/maintenance/disk/backups/purge` (`paths`, `confirm: true`) deletes named
  ones, each looked up again first; a leftover is refused while a copy is running.
  Both purge routes are human only (not on `BRIDGE_ROUTES`).
  `[src: file: backend/src/core/backup_files.rs#purge]`

The pre-migration copy is a file copy of the checkpointed database to
`kronn.db.backup.tmp`, synced, then renamed over `kronn.db.backup`. If the
disk lacks room or the copy fails, boot stops before any migration with a
message saying so. `KRONN_MIGRATION_BACKUP=0` upgrades without a backup; use
it only after taking a copy by hand. `[src: file: backend/src/db/migrations.rs#backup_before_migration]`
The copy is taken only when a migration is pending, after the WAL is folded in
and pinned. `[src: file: backend/src/db/migrations.rs:1800-1812#has_pending]`

## Run retention and compaction

Step outputs are almost all of a workflow run's weight, and `workflow_runs`
was 9.2 GB of a 10 GB base. Two mechanisms keep it bounded.
`[src: file: backend/src/db/run_retention.rs#compact_run_payloads_chunk]`
`[src: file: backend/src/db/run_retention.rs#delete_runs_chunk]`
`[src: file: backend/src/core/run_retention.rs#FIRST_PASS_DELAY]`

- **Payload retention.** Every 6 h (first pass 10 min after boot, never
  during boot), Kronn replaces step outputs with `[Output removed by run
  retention]`, under three rules, whichever comes first:
  - `server.run_payload_retention_days` (default `0`, off): every plain run
    finished before it. Settings → Database suggests 30 days, one click.
  - KT-2142, on by default: a **scheduled** workflow (trigger `Cron`, `Tracker`
    or `Watch`) keeps the outputs of its last `server.run_payload_keep_last_runs`
    runs (default 50) and of `server.run_payload_scheduled_days` (default 30).
    These keys are new, so an existing config gets the defaults on upgrade and
    an explicit `run_payload_retention_days` is never rewritten; `0` turns a
    rule off. `[src: file: backend/src/core/run_retention.rs#run_pass]`

  The run row, its steps, statuses, timings, sizes (`output_bytes`), tokens,
  branches and links stay, so no foreign key cascade fires. It works 25 runs per
  transaction and releases the write connection between chunks.
  `payload_compacted_at` marks a trimmed run. While the user's window is off,
  the Automations page and Settings → Database show a banner with the database
  size; dismissing it is synced (`kronn:runRetentionBannerDismissed`) and it
  returns once the file passes 2 GB.
- **Workflow versions (KT-2522).** Each save of a workflow's definition is a row
  of `workflow_revisions`, its scripts and prompts stored once per content. The
  same pass keeps the last `server.workflow_revisions_kept` of each workflow
  (default 100, `0` = all), and any a kept run executed or froze for a
  sub-workflow. Deleting a workflow deletes them.
  `[src: file: backend/src/db/workflow_revisions.rs#prune]`
- **Abandoned runs settled (KT-2142).** Before trimming, an `Interrupted` run
  older than 7 days that nothing can resume is closed as `Failed`, the reason on
  its last step, the way an orphaned quota wait is: a batch, a child whose
  parent ended, a run whose worktree is gone, or a run without a worktree past
  `server.interrupted_worktree_ttl_days`. One whose worktree is still on disk is
  left to the worktree reclaim. It is then trimmed like any finished run.
  `[src: file: backend/src/db/run_retention.rs#abandoned_interrupted_runs]`
- **Step output cap (KT-2142).** When a run reaches a final status other than
  `Interrupted`, each step output over `server.run_step_output_max_kib` (default
  256, `0` = whole) is stored as its first and last halves around a note of what
  was left out; `output_bytes` keeps the real size. A run in progress, paused or
  interrupted keeps its outputs whole for its resume. New runs only.
  `[src: file: backend/src/models/workflows.rs#cap_step_output]`
- **Row deletion, opt-in.** `server.run_retention_days > 0` deletes old runs
  with the same rules and chunking. `0` (default) never deletes history.
- **Runs without changes (KT-1100), on by default.** A top-level run that
  succeeded without any effect is stored with `outcome = 'no_op'` and deleted
  24 h after it finished (`DEFAULT_NO_OP_RETENTION_HOURS`), with the same
  rules and chunking; its unchanged Artifact publication does not hold it, the
  publication stays with its run link cleared. Its step outputs are cut to
  2 000 characters as soon as it is classified (every step succeeded, so no
  error is cut). See [Runs without changes](#runs-without-changes-kt-1100).
  `[src: file: backend/src/workflows/run_effect.rs#NO_OP_OUTPUT_CHARS]`
  `[src: file: backend/src/core/run_retention.rs#DEFAULT_NO_OP_RETENTION_HOURS]`
- **Per-workflow retention (KT-1100).** `Workflow.retention`
  (`{no_op_hours, success_days, failure_days}`, editor card "Run retention",
  `workflow_update`) overrides each global window for its class: no-op runs,
  other successful runs, and `Partial`/`Failed`/`Cancelled`/`StoppedByGuard`
  runs. An absent window inherits, `0` keeps forever, and an unreadable
  setting keeps every run of that workflow. One purge serves both: the pass
  deletes per class, first each overriding workflow with its own window, then
  every other workflow with the global one. The purge applies it whether the
  workflow is enabled or not, so only a human sets it on a stored workflow:
  an agent's update that changes it is refused, an agent's write keeps the
  stored value in the UPDATE itself (no stale read), a `kronn/` re-import keeps
  the stored value, and an agent may set it only on a new draft, which runs
  nothing until a human enables it.
  `[src: file: backend/src/core/run_retention.rs#window_hours]`
  `[src: file: backend/src/core/run_retention.rs#run_pass]`
  `[src: file: backend/src/db/workflows.rs#retention_from_column]`

Never trimmed, whatever their age: runs that are not `Success`, `Partial`,
`Failed`, `Cancelled` or `StoppedByGuard` (so not `Running`, `Pending`,
`WaitingApproval` or `Interrupted`); batch and compare runs; runs that still
own a worktree (`workspace_path` set; cleared by the runner as soon as the
checkout is removed, by the boot janitor otherwise); children of a parent that
can still resume; and every run named by a column of `REFERENCING_COLUMNS`:
`discussions.workflow_run_id`, `compare_run_scopes`, `batch_compare_judge_runs`,
`batch_compare_evaluations`, `discussion_questions.resume_run_id`,
`workflow_step_room_activities` and `step_execution_artifacts`. A test fails
when a new foreign key to `workflow_runs` is not listed. `shared_runs.id` is
deliberately absent: every run has that card, which links to the run instead of
reading its outputs.

KT-2142 — four of those columns are `LINK_ONLY_COLUMNS`: they hold a run
against **deletion** only, and its outputs are trimmed. A parent or a run that
triggered another (`workflow_runs.parent_run_id`, `triggered_by_run_id`) keeps
the link; a Live Page renders from its publication (`datasets_json`, counts,
changed datasets) and its dataset points (`payload_json`), which keep every
value they published, so nothing is copied before trimming.
`[src: file: backend/src/db/run_retention.rs#LINK_ONLY_COLUMNS]`
Deleting a workflow is refused while one of its runs is live, paused or
interrupted with a worktree.

Trimming only grows SQLite's free list. Since KT-2142 a new base is created in
`auto_vacuum = INCREMENTAL`, and each pass then gives the free pages back with
`PRAGMA incremental_vacuum`, 10 MB per step, releasing the write connection in
between. An existing base needs one `VACUUM` to switch: the pass runs it on its
own when at least 1 GiB and a quarter of the file are free, no run is active
and the disk has room (live data + 10 % + 512 MB, in the temporary directory
and beside the base); otherwise the reason stays in the disk report.
Settings → Disk → *Compact now* (`POST /api/maintenance/disk/compact`) runs a
pass and the reclaim right away in the background, with the expected duration
(100 MB/s of live data for the `VACUUM`, measured low); `GET` on the same path
returns the progress. Settings → Database → *Compact the database*
(`POST /api/db/compact`) still runs the `VACUUM` alone.
`[src: file: backend/src/core/run_retention.rs#reclaim]`
`[src: file: backend/src/core/db_reclaim.rs#incremental_reclaim]`

The disk report (`GET /api/maintenance/disk`, `database`) gives the file, live
and free sizes, the ten workflows storing the most (`octet_length` reads record
headers, no payload), the uncompacted runs grouped by what holds them
(`not_finished`, `rated`, `worktree`, `parent_resumable`,
`referenced:<table>.<column>`, `scheduled_window`, `manual_window`), the policy
and the progress. `[src: file: backend/src/db/run_retention.rs#retention_holds]`

Migration 221 (and every other) runs once: `_migrations` keeps one receipt.
The "Running migration" lines repeated at each boot came from the schema check,
which builds an in-memory reference base; that build no longer logs them.
`[src: file: backend/src/db/migrations.rs#build_reference_schema]`

### Runs without changes (KT-1100)

A run is classified once, when a top-level linear run ends in `Success`; every
other run keeps `outcome = NULL`, which retention treats as a run with an
effect. The classification is fail-closed: `no_op` needs every step to be
neutral and the database to hold no trace of an effect.

| Step | Neutral when |
|------|--------------|
| Exec | exit 0 and a line that is exactly `KRONN_NOOP` on stdout or stderr |
| Agent | its `---STEP_OUTPUT---` envelope has `"no_change": true` (tokens spent do not matter then) |
| ApiCall | the method sent was `GET` or `HEAD` (read from the step summary) |
| CollectApiData | every source is a Quick API read with no error; a CLI source never is |
| PublishPageData | `content_changed` false, no changed dataset, no point added or removed |
| JsonData, TransformData | always |
| any other (Notify, Gate, batch, sub-workflow, trigger…) | never |

A run that owns a worktree or preserved a branch is never `no_op`, and neither
is a run with a dataset point, a publication that changed content, an
`api_call_logs` row that is not `GET`/`HEAD`, or any other row of
`REFERENCING_COLUMNS` (a discussion, a child run, a question…). A step's own
declaration is trusted for what Kronn cannot observe: an Exec or Agent that
prints the marker while writing files in the main checkout is the workflow
author's error. The run list hides no-op runs by default
(`GET /api/workflows/{id}/runs?hide_no_op=true`, same flag on `/runs/count`)
and folds a streak of them into one row when shown.

### Reading step results from another workflow (KT-2420)

A successful run can have only a preview left. When one workflow needs
another's result, use a native `SubWorkflow` and return the desired data in
the child's **last** step. The parent reads
`{{steps.<name>.data.last_output}}`. The no-op history cut skips these
children. A separate cap on stored terminal outputs still applies.
[src: file: backend/src/workflows/sub_workflow_step.rs:732-750#last_output]
[src: file: backend/src/workflows/run_effect.rs#is_candidate]

For an independent HTTP trigger, poll
`GET /api/workflows/{workflow_id}/runs/{run_id}` on the same instance.
Check the run and step statuses and inspect `step_results[i].output_truncated`
**before** parsing `output`. A true value means the result is unavailable.
The response leaves `output` empty and puts masked, display-only text in
`output_preview`. Treat this as a failed read, preserve the previous state
and report the run and step. An empty preview says nothing about whether
an issue changed. Older no-op cuts are recognised on read.
[src: file: backend/src/workflows/run_effect.rs#prepare_detail]

For recent no-op runs a shared memory buffer can serve the complete
masked result for up to 120 seconds after classification. It holds at most
16 MiB of output across the instance. Oldest entries leave first under
pressure. Polling does not renew the window. A restart loses the buffer.
SQLite keeps only the first 2,000 characters per shortened step. Historical
previews cannot be expanded. The MCP tool `workflow_run_get` also applies
its own 1,500-character display budget and uses the same preview fields.
[src: file: backend/src/state/recent_run_outputs.rs#MAX_BYTES]
[src: file: backend/src/workflows/run_effect.rs#record]
[src: file: backend/scripts/disc-introspection-mcp.py:9784-9803#output_truncated]

### Measured on a generated base

`backend/src/db/large_db_measure.rs` (ignored test, `KRONN_MEASURE_DIR`)
builds a 0.14.2-schema base of 9 950 runs, 4.1 GB of step outputs (3-10 steps,
2-60 KB outputs, one in ten 200-600 KB), runs the real code and prints the
times. Apple SSD, warm page cache, 2026-10-05:

| Step | 4 GB base |
|------|-----------|
| 0.14.2 token stats (`SUM(tokens_used)`) | 0.64 s |
| 0.14.3 token stats, workflow list | < 0.01 s |
| Pre-migration backup (APFS clones the file) | 0.02 s |
| Byte-for-byte copy (ext4 in Docker does this) | 1.2 s |
| Migrations 212 + 213 (two index builds) | 0.65 + 0.76 s |
| `VACUUM INTO` backup | 5.5 s, 4 117 MB |
| Payload retention, 7 523 runs in 301 chunks | 6.8 s, slowest chunk 0.13 s |
| `VACUUM INTO` backup after retention | 1.5 s, 833 MB |
| Compaction (`VACUUM` + checkpoint) | 4.4 s, 4 118 MB → 833 MB |

For a 10 GB base, scale by 2.5: the boot copy is instant on APFS and about
3 s warm (5-10 s cold on an SSD, minutes on a spinning disk) elsewhere; the
two index builds read the run table once each, about 3.5 s warm. The size
left after retention depends on how much history is younger than the window.

## Extra insurance: hourly snapshot via cron

SQLite's `.backup` command produces a consistent file even while the
backend has the DB open (it uses the SQLite online-backup API). One
line in cron is enough. A copy holds the whole conversation history in
clear and the credentials as AES-GCM ciphertexts (the key lives outside the
DB), so the `umask 077;` keeps each copy at `0600` and the directory below
is `0700`, like Kronn's own database and boot backups:

```bash
# crontab -e
# Hourly Kronn DB snapshot — keeps last 24 (truncated by find -mmin)
0 * * * * umask 077; sqlite3 ~/.config/kronn/kronn.db ".backup '/var/backups/kronn/kronn-$(date +\%Y\%m\%d-\%H).db'" && find /var/backups/kronn -name 'kronn-*.db' -mmin +1500 -delete
```

Steps:

```bash
# 1. Pick a backup destination on a different disk if possible
sudo mkdir -p /var/backups/kronn
sudo chown $USER:$USER /var/backups/kronn
sudo chmod 700 /var/backups/kronn

# 2. Test the command manually first
(umask 077; sqlite3 ~/.config/kronn/kronn.db ".backup '/var/backups/kronn/kronn-test.db'")
ls -la /var/backups/kronn/kronn-test.db   # size of source within a few KB, mode -rw-------
ls -ld /var/backups/kronn                 # drwx------

# 3. Wire the crontab
crontab -e
# (paste the line from above)
```

For **paranoid** setups, mirror to a second host nightly:

```bash
0 3 * * * rsync -a --delete /var/backups/kronn/ user@backup-host:/var/backups/kronn-$(hostname)/
```

## Redaction of stored credentials (KT-1656)

An agent that prints a credential file (a worker that `cat`-ed
`~/.gemini/settings.json`) leaves the secrets in the database, then in every
copy of it. Kronn masks what it stores from now on, and the upgrade masks the
vendor-shaped tokens already stored (migration 293, see
`docs/architecture/agent-vault-protection.md`), but **rotate the exposed
credentials: older backups keep the clear text.**

- **Every copy taken before the upgrade holds the tokens in clear**: the
  pre-migration copy `<data_dir>/kronn.db.backup` (taken by that very upgrade,
  just before migration 293 masks the live database), the scheduled
  `kronn-auto-*.db` and the manual `kronn-*.db` copies, and anything the hourly
  cron job above or a filesystem snapshot made. Kronn does not delete or rewrite them:
  they are the owner's restore points. Once the credentials are rotated the clear
  text in them is worthless; delete the older copies when the owner decides to, not
  before a restore point is no longer wanted.
- **One discussion known to be exposed** gets the full audit redaction (secret-named
  assignments and JSON keys too, any role, summaries, tombstones, the task
  executions of that sub-discussion), by id, on the owner's own database, once:

  ```bash
  curl -X POST http://127.0.0.1:3140/api/maintenance/redact-discussion \
    -H 'Content-Type: application/json' \
    -d '{"discussion_id": "<the id, or its first 8 characters>"}'
  ```

  The answer names the id it resolved and how many values it rewrote per
  `table.column`. A reference that matches several discussions is refused. The route
  is gated like the other destructive POSTs (local owner, or the admin token) and an
  agent's bridge token cannot call it. Take a manual backup first if the result is to
  be reversible: the rewrite is not.
- **Measuring what the insert-time redaction changes on real messages**, on a copy
  (never the live file):

  ```bash
  cp "<data_dir>/kronn.db" /tmp/kronn-measure.db   # stop Kronn or use a backup copy
  KRONN_REDACT_DB=/tmp/kronn-measure.db KRONN_REDACT_OUT=/tmp/redact-report.txt \
    cargo nextest run --lib --run-ignored only --no-capture \
      -E 'test(/insert_redaction_measure/)'
  ```

  It prints how many Agent messages the insert path would change and writes each
  changed line to the report (secrets included: keep the report where the copy is).
  `KRONN_REDACT_DIRS=<dir>:<dir>` runs the same measurement on text files cut into
  message-sized chunks.

## Restore

```bash
kronn stop
cp /var/backups/kronn/kronn-2026-05-09-15.db ~/.config/kronn/kronn.db
kronn start
```

The restored DB is consistent; Kronn's `db::migrations::run` is
idempotent so the schema converges even if the backup is from a
slightly older release.

## Don't trust filesystem snapshots alone

ZFS / Btrfs snapshots capture WAL pages mid-flight unless you
explicitly `sqlite3 .backup` first. A FS-level snapshot of an active
SQLite database may be unrecoverable without WAL replay. The
`sqlite3 .backup` API is the only way to get a guaranteed-consistent
copy without stopping the backend.

## Encrypted secrets

The AES-GCM key encrypts MCP env values, execution-variable snapshots,
provider keys and the API auth token (all in the DB since 0.14.3). It
lives in the OS keychain or the `encryption_key` sidecar, not in the DB:
a DB backup alone is unreadable without it. Set a recovery passphrase
(Settings → Recovery) and keep the recovery code off the machine — see
[key-management.md](key-management.md).

## What's NOT covered

- `~/.config/kronn/config.toml` — settings only; credentials are in
  the DB (encrypted) since 0.14.3.
- `~/.kronn/user-context/*.md` — uploaded markdown, lives outside
  the DB. Snapshot the whole `~/.kronn/` if you want belt+suspenders.
- Disc workspace dirs (`/path/to/repo/.kronn-worktrees/<disc>/`) —
  ephemeral, recreated from git on demand.

## Future work

- Auto-rotation policy (keep N hourly + M daily + K weekly).
- Optional restic / borg / etc. integration for external storage.
