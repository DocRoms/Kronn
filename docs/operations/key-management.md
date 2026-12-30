# Key management (encryption key, credentials, recovery)

Since 0.14.3 (KT-1007), `config.toml` holds no secret once the boot migration
has run. This page says where each secret lives, what the boot does with it,
and how to recover.

## Where secrets live

| Secret | Location |
|---|---|
| Encryption key (AES-256-GCM, hex) | Vault ladder: `KRONN_ENCRYPTION_KEK` env → OS keychain (macOS / Windows release builds) → `encryption_key` sidecar (`0600`) in the data directory. `config.toml` keeps a copy until two independent copies exist (see step 3). |
| Provider keys, External API connection keys | `stored_credentials` table (`kind = provider_key`), encrypted with the instance key |
| API auth token (`server.auth_token`) | `stored_credentials` table (`kind = auth_token`) |
| MCP env values, execution-variable snapshots, per-project GitHub tokens | `mcp_configs.env_encrypted`, `execution_variable_snapshots.values_encrypted`, `project_github_connections.token_encrypted` |
| Recovery blob | `recovery.key` (`0600`): the key wrapped under the recovery passphrase (Argon2id), plus the key's fingerprint in clear so Kronn can tell which key it recovers without the passphrase |
| Imported recovery blobs | `recovery.imported-<timestamp>.key` (`0600`): another machine's blob carried by an import, never replacing `recovery.key` |
| Replaced recovery blobs | `recovery.previous-<timestamp>.key` (`0600`): a `recovery.key` that wrapped another key than the one in use, kept when it is replaced |

Keys are compared, counted and fingerprinted in one spelling (lower-case hex,
no surrounding whitespace): `ABCD…` in the env and `abcd…` in the sidecar are
one key. A value with non-hex or multi-byte characters is rejected without
ever panicking the boot. The recovery blob stores the fingerprint plus a
checksum binding it to the wrapped payload, so a damaged payload never counts
as a verified copy.

Every encrypted column is listed in one registry, `keystore::ENCRYPTED_COLUMNS`;
a test compares it with the schema, so a new `*_encrypted` / cipher column
cannot be added without the reconciler seeing it.
[src: file: backend/src/core/keystore.rs#ENCRYPTED_COLUMNS]
[src: file: backend/src/core/keystore.rs#encrypted_column_registry_matches_the_schema]

The running process still reads `config.tokens.keys` and
`config.server.auth_token`: the boot fills them from the table, and every
`config::save` writes them back to the table (encrypted, read back) before it
writes `config.toml` without them. A failure there fails the save and leaves
the previous file untouched.
[src: file: backend/src/core/credential_store.rs#sync_for_save]
[src: file: backend/src/core/config.rs#save]

## Boot order

1. The backend takes the data-directory lock, then `config::load` reads
   `config.toml`. It never mints a key or an auth token. A missing
   `config.toml` starts from defaults **without** a key, so no random key is
   ever offered to the reconciler. Values that are not a 32-byte hex key are
   ignored as candidates. A `config.toml` that cannot be parsed is taken out
   of the way as `config.toml.corrupt.<timestamp>.enc` (`0600`): the whole
   file, encrypted with the key a key store holds. With no such key at all
   (first run: every store was read and is empty) the file is not kept: only
   its top-level `encryption_secret` line is, in
   `config.toml.corrupt.<timestamp>`. When a store cannot be read (locked
   keychain, I/O error) a key may exist, so the file is kept whole, as it is,
   in `config.toml.corrupt.<timestamp>` (`0600`) and encrypted at the next start
   that reads the stores. The move opens the file with `O_NOFOLLOW`, sets `0600`
   on that handle, renames relative to an open directory handle and checks that
   what was moved is the file it opened (device and inode); a `config.toml` that
   is a symbolic link, or that was swapped meanwhile, is not moved (a swapped
   entry is moved back).
   The key line is salvaged, and the start continues as a first run. The same applies to valid TOML that is not a Kronn
   configuration (a field of another type, a value from a newer Kronn); the
   log names the cause, and the setup wizard (`config_set_aside` in
   `GET /api/setup/status`), a dismissible app-wide notice and Settings →
   Recovery say where the file went and whether a valid key was recovered.
   Credentials of a parseable file (`[server].auth_token` with
   `auth_enabled`, `[tokens]` including the legacy single keys) join the
   credential boot; the notice says the kept file holds credentials in
   clear and can be deleted once checked.
2. The database opens, then the reconciler picks the key by decrypt
   self-test across every registered column:
   - a vault that cannot be read (denied keychain prompt, locked keychain,
     unreadable sidecar; a non-text sidecar is reported as corrupted, with
     "move it aside") **stops the boot** with a message naming the vault
     and what to do; nothing is minted or written. The desktop app shows the
     same message on its "Kronn could not start" screen (startup error →
     `wait_for_backend` → bootstrap failure panel, with Retry); for the
     keychain it says to choose Allow, or to start with
     `KRONN_USE_KEYCHAIN=0` (`open --env KRONN_USE_KEYCHAIN=0 -a Kronn`); a
     damaged keychain item (bad encoding, duplicates) is reported as such,
     naming `com.kronn.kronn` / `encryption_secret_v1` and when it may be
     deleted in Keychain Access;
   - the `encryption_secret` of `config.toml.backup.enc`, its rotated copies,
     every `config.toml.retired-key.<timestamp>.enc` and every
     `config.toml.corrupt.<timestamp>[.enc]` (salvaged line) are lowest-priority,
     read-only candidates of every decision (sources `config-backup`,
     `retired-key`, `corrupt-config`). When one live key store decrypts data
     and the other decrypting keys survive only in such files, their rows
     are re-encrypted under the live key at boot (checked by read-back, one
     transaction per key), the files are kept, and the log and
     `rows_moved_from_files` in `recovery/status` name each file. With no
     live key, the file key decrypting the most rows becomes the key in use
     and the others move under it the same way. A move waits until the
     target key has a durable copy (a vault or `config.toml` reads it back),
     and a failed move changes nothing: the boot continues and
     `file_key_moves_pending` says it is retried at the next start;
   - a key is minted only when no registered column holds ciphertext;
   - two distinct keys from live key stores that each decrypt some rows (say
     the keychain holds K1 and the sidecar K2) **stop the boot** with nothing
     written; the
     message names each source, its key fingerprint and how many rows it
     decrypts. Kronn never picks one, and never overwrites a vault that holds
     a different key than the one in use. Every row is scanned, so a second
     key whose rows are all old is still found. To keep both halves, start
     Kronn with `KRONN_REENCRYPT_FROM=<fingerprint of the key to retire>` (macOS
     app: `open --env KRONN_REENCRYPT_FROM=<fingerprint> -a Kronn`): its
     rows (and the encrypted `config.toml` backup) are re-encrypted under the
     first other key listed, in one transaction checked by read-back and
     rolled back on any failure, then the boot continues; no key copy is
     deleted. If moving the backup fails (disk full) the boot still
     continues and the next start moves it. With three or more keys, repeat once per key to retire;
   - rows exist and no key decrypts them: locked state, nothing overwritten,
     and no key in memory (fail closed: nothing new is encrypted under a key
     no vault holds). Kronn keeps running so the key can be restored from
     Settings → Recovery.
   [src: file: backend/src/core/keystore.rs#reconcile_with]
3. The resolved key is mirrored into the **empty** writable vaults; a vault
   holding another key, or whose read failed, is never written. `config.toml`
   drops its copy only when the key decrypts at least one row of every
   non-empty column **and** two independent copies remain without it: two
   persisted vaults reading the key back (keychain, sidecar), or one plus a
   `recovery.key` whose fingerprint matches the key. `KRONN_ENCRYPTION_KEK`
   is not counted: a one-off variable is not durable. A restore applies the
   same rule. A sidecar-only
   install (Linux, WSL, Docker, dev builds) without a verified passphrase
   therefore keeps the key in `config.toml`. A `recovery.key` written before
   0.14.3 has no fingerprint and does not count until the passphrase is used
   once (a restore, or replacing it in Settings → Recovery), which records
   it. Another value in `config.toml` (a retired key, or not a key at all)
   decrypts nothing at that point, so it is moved to
   `config.toml.retired-key.<timestamp>.enc` (`0600`, encrypted with the key
   in use, which opens it at the next starts) and the key in use gets the
   file copy it needs. Before anything is encrypted, the key in use must
   have a durable copy: a vault reads it back, `config.toml` already holds
   it, or `config.toml` is written with it and read back; otherwise the boot
   stops ("No durable copy of the encryption key could be written") with
   nothing encrypted. A value config.toml still holds for itself (its
   set-aside failed) is never overwritten: the boot stops the same way.
   Every key, recovery, config and config-backup file is written through one
   helper: owner-only temp, fsync, rename, then fsync of the directory.
   `GET /api/config/recovery/status` reports `matches_key`, `key_locked`,
   `key_copies_kept` (the retention rule keeps the file copy),
   `config_holds_key`, `copies`, `stale_sources` (key stores holding another
   key, never overwritten; also refreshed after a restore),
   `invalid_sources`, `locked_credentials`, `kept_recovery_blobs`,
   `credentials_unavailable`, `recovery_other_key`, `recovery_unverified`,
   `recovery_damaged`, `clear_credentials` (names of the credentials
   `config.toml` still carries in clear, never values), `set_aside_files` (each
   `config.toml.corrupt.<ts>` with its credentials, whether the owner may delete
   it, and why not), `config_set_aside`, `rows_moved_from_files`,
   `file_key_moves_pending`, `file_key_rows_pending`, `undecryptable_rows`
   and `locked_file_rows`; pending file-key moves are shown as "nothing to
   do"; Settings → Recovery shows the warnings, and the
   app-wide banner shows a locked key, `credentials_unavailable` and
   `config_set_aside`.
   [src: file: backend/src/core/keystore.rs#settle_disk_copy] [src: file: backend/src/core/keystore.rs#enough_copies] [src: file: backend/src/core/keystore.rs#decrypts_every_column] [src: file: backend/src/core/keystore.rs#persist] [src: file: backend/src/core/keyvault.rs#mirror] [src: file: backend/src/core/keystore.rs#ensure_durable_copy]
4. `credential_store::boot` loads the stored credentials, moves any still in
   `config.toml` into the table, and generates an auth token only when none
   exists anywhere. Locked key: the store stays off and `config.toml` is left
   as it is. If this step fails before loading the token while a token is
   stored, auth is locked (below), never open. The stored token row also
   records whether auth is enabled, so a lost `config.toml` does not turn
   auth off. [src: file: backend/src/core/credential_store.rs#boot] [src: file: backend/src/lib.rs:432-452#stored_auth_token_exists]

   A set-aside `config.toml.corrupt.<ts>` is never deleted by Kronn. The owner
   deletes one in Settings → Recovery (`DELETE
   /api/config/recovery/set-aside-files/{name}`, behind the strong
   confirmation), only when Kronn can prove nothing in it is lost. The rule
   is closed: every leaf value of the file is either a credential verified in
   `stored_credentials` (it decrypts with the key in use and equals the value
   of the file), or sits at a place a closed list from the config model knows
   to hold no secret (ports, flags, names, language; an address with no user
   info, query or fragment), with the type that place has. Nothing is judged by
   what a field is called: an unknown field, a non-text value at a credential
   place, the webhook URL, a theme secret or an `encryption_secret` that is not
   a valid key is never verified and blocks. A file that is not valid TOML is
   read line by line under the section it sat in; any line that does not parse
   (a header, a value with no quote, a cut string) blocks. The check is made
   again on the request, on the bytes read through the data directory without
   following a link, and the file is unlinked only if its name still names
   that file (on Windows that identity is only the size and the write time,
   see `core/rooted_io.rs`). A
   file is kept when it is a sealed (`.enc`) copy, unreadable (a link, a hard
   link, not text, too big), when the key is locked, when it holds a
   key that still opens database rows, `locked-secrets-*.json` rows or `.enc`
   files (the config backup, the preserved values, sealed copies) the key in
   use does not, or when it holds the only copy of the key in use (vault
   copies and `config.toml` are read at that moment, not taken from the boot
   report). The banner and Settings → Recovery flag
   `config_holds_key` ("key stored beside its data") and point to a recovery
   passphrase or `KRONN_ENCRYPTION_KEK`; a locked-key banner lists the
   credentials still in clear (KT-1594).

An operator-set `KRONN_AUTH_TOKEN` is read and removed from the process
environment before the database opens (`config::take_env_auth_token`). Step 4
stores it as the auth token when none is stored yet; a different stored token
wins, with a warning, as the `config.toml` one did before. While the store is
not armed (key locked), or the stored token row cannot be read, the env
token serves **this session only**: it is never written to `config.toml` nor
to the store. A later restore keeps it when no token is stored, and never
changes whether auth is enabled. Either way auth is enabled and the value
never reaches a child process: both the backend and the desktop app remove it
from their environment before any thread starts.

While the store cannot be armed, `config.toml` keeps only the credentials it
held at start: adding or changing a provider key, a connection key or the
token is refused with "the encryption key is locked", the boot key
auto-discovery is skipped, and no save writes a credential in clear.

## Auth locked

When a stored auth token exists but cannot be decrypted (key locked, or the
row is under another key) and auth is enabled, the API is **auth locked**,
not open: every route answers `423 Locked` except `/api/health` and, from a
caller on this machine (whatever `auth_strict_localhost` says: no token can be
checked), `GET /api/config/recovery/status`,
`POST /api/config/recovery/restore` and, when the key is in use and only the
token row is unreadable, `POST /api/config/auth-token/regenerate`. The JSON body carries
`error_code: "auth_locked"`, and the UI then shows a dedicated "Kronn is
locked" screen: on another machine it says to open Kronn where it runs; with
the key lost, the passphrase (and optional recovery code) form; with only the
token row unreadable, a "Set a new API token" button. A successful restore
loads the token, lifts the lock and reloads the app. A failed credential load
after a restore is reported, not answered as success. The
WebSocket gives no connection the local-frontend trust in that state. The LAN
boot guard counts the locked state as enforced auth, so an exposed install
still starts and can be recovered.

A stored row the current key cannot decrypt is never rewritten or deleted by
ordinary saves, and never blocks them. Two things replace it: setting a new
auth token (regenerate, network exposure), and a credential still present in
`config.toml` with the same id at start (the file is newer, so it wins, as in
the migration). Token, provider-key, connection-key and LiteLLM changes, and discovered keys
(route and both start-ups), are applied to the live config only once saved;
a failed save is reported, not answered as success.

## The one-time migration from 0.14.2

Safe to interrupt at any point; a rerun converges:

1. upsert table ∪ `config.toml` (the file wins on the same id);
2. read every row back and compare the decrypted values;
3. write `config.toml.pre-credential-store.enc` (`0600`): the old file,
   encrypted with the instance key. An existing backup is kept (it is the
   oldest original). The recovery passphrase restores that key, so it also
   opens this backup; no new plaintext file is written;
4. save `config.toml` without credentials;
5. encrypt every copy of `config.toml` kept in the data directory (KT-1528).
   The copy the DB migration runner writes before pending migrations is
   `config.toml.backup.enc` (`0600`): the whole file, encrypted with the
   instance key (the key stores', else the one `config.toml` holds), so no
   credential, known or not, leaves a clear value there, and a failed
   credential boot cannot leave one either. With no key to encrypt with, no
   copy is written. An existing backup with other content (an older key, say)
   is renamed `config.toml.backup.<timestamp>.enc` instead of being
   overwritten. A key change (a retirement, a restore) re-encrypts these
   copies with the shelter and the credential backup. Every credential boot,
   locked or not, also converts once what earlier versions left in clear
   (`config.toml.backup`, its rotations, `config.toml.corrupt.<timestamp>`,
   `config.toml.retired-key.<timestamp>`, and the temp files of the old
   writers): encrypted whole, the clear file removed only once the encrypted
   one is written and read back. A copy that cannot be written (full disk) is
   cut down to its `encryption_secret` line (every credential lives in the
   encrypted store, so only that key line is irreplaceable) and the encryption
   is retried at the next start; if the cut-down write fails too, the file is
   left as it is and logged once. A `config.toml.corrupt.<timestamp>` whose
   encryption fails is not cut down: a config.toml that could never be read may
   hold credentials that reached no encrypted store, so it is left whole and
   reported until the encryption succeeds. The key of a copy is decided by toml
   itself (`config::read_key`), with one rule and no guessing at a damaged file:
   (1) a text that parses gives its top-level `encryption_secret` (a string; a
   number, an array or a value under a table is not the key, and a closed
   multi-line string that spells the name is a note); (2) otherwise the LONGEST
   prefix of whole lines that parses is taken (every prefix up to the cap is
   tried and the last one that parses wins, so a multi-line array, string or
   inline table before the key, such as the `disabled_agents = [ … ]` older
   builds wrote, does not hide it; a byte-order mark on line 1 is ignored; the
   cap is 200 lines and 32 KiB, Kronn's own file being far smaller) and its
   top-level `encryption_secret` is the key when it is a real key; (3) every
   other case gives no key. No line of a damaged text is read on its own, and no
   region, table header or glued header is guessed at. The key may be spelled `"encryption_secret"`
   or with an escape: toml decodes it. A copy with no key read is kept whole,
   byte-identical, and reported (never dropped, cut down or deferred) when the
   part of the text that was not read (the text after the parsed prefix, or all of
   it when no prefix parses) spells `encryption_secret` or an escape (`\u`, `\U`,
   `\x`) that could spell it another way, and so does a copy whose top-level
   `encryption_secret` is a non-blank string that is no key (a `retired-key` file
   included). A name that only sits in the parsed prefix (blank, a number, a
   comment, under a table) holds no key and keeps nothing. A damaged text that
   never spells the name in its unread part holds no key and is dropped (or, with
   a key, sealed); a readable key with such a text after it is cut down to its key
   line. The consequence to accept: a key placed after the first damaged line (or
   past the cap) is not recovered at boot; it stays in the kept copy, reported.
   Kronn writes `encryption_secret` near the top of `config.toml` (after
   `language`, `ui_language`, `stt_model`, `disabled_agents`), so the usual damaged
   file still recovers its key. Two keys, or the same key written twice (a
   duplicate key makes the text invalid TOML), keep the copy whole, reported.
   A key name that is a secret is never printed in a notice, like a vendor-shaped
   secret, and is a credential on the save path (its entry is sheltered and not
   written back to `config.toml`, so the name does not stay in clear there). ONE
   rule decides it (`config_salvage::secret_name`), on a name of 256 characters at
   most, every clause judging the WHOLE name except where said ((c) retries every
   start, bounded by the cap): (a) a
   longer name is masked without any pattern running on it; (c) a vendor token
   shape anywhere in the name with no word-boundary anchor (`old_sk-…`,
   `myAKIA…`, `AKIA…_old`, `botxoxb-…`, `sk_live_…_old`, `sk-<uuid>`), DERIVED
   mechanically from the vendor patterns of `redact::RAW_PATTERNS` (same bodies
   and same minimum lengths, only the anchors dropped:
   `redact::name_embeds_vendor_token`); one exception: `sk-` glued to a letter
   on its left (inside an ordinary word) counts only when the match holds a decimal
   digit or a capital, as every real `sk-` key does, so `disk-cache-max-size-bytes`
   and `task-runner-max-concurrency` are shown while `oldsk-…0123…` is masked; every
   other vendor shape counts glued or not, digits or not (`myAKIA…`, `myhf_…`); (d) `bearer` or `basic` in any case
   followed by white space (any Unicode white space), `:` or `=` and 12 token
   characters or more, anywhere (`bearer token` and `basic auth` are words and
   are shown); (e) an instance key as the whole name or any piece of it, a run of
   24 hex digits, a base64 run of 32 characters with at least 4 digits, 4
   capitals and 4 lower-case letters (`enable_OAuth2_authorization_code_flow` is
   a setting name, not a blob), or a run of 40 characters or more with 4 capitals
   and 4 lower-case letters whatever its digits (a 32-byte key in base64 can hold
   three digits or none; a long camelCase name is masked too, the safe side); (b) with every non-alphanumeric character
   removed, the lengths of the hex runs that hold at least one DECIMAL digit add
   up to 32 or more (an instance key whole, in groups, `0x`-prefixed or behind a
   label, `<uuid>_<uuid>`; plain words made of `a` to `f` such as `default` or
   `added` never count; a dashless UUID and a SHA-1 are hidden too, on the safe
   side), except a name that is exactly one canonical dashed UUID (8-4-4-4-12,
   any case), alone or after a `<label>_` or `<label>-` whose own such runs add
   up to fewer than 8 in total: that is an identifier and is shown. The
   exemption waives (b), and when the label is too short to hold a key (no run of
   20 key characters) (e) judges the label only (`PROJ_<uuid>` and
   `MCP_SERVER_<uuid>` are shown); a longer label is judged with its UUID, so a key
   with few digits behind a UUID stays masked; (a), (c) and (d) still judge the whole name,
   so `sk-<uuid>`, `xoxb-<uuid>`, `bearer -<uuid>` and `AKIA…_<uuid>` stay masked. A label whose hex runs hold no decimal digit
   (`default_agent_profile_<uuid>`, `deadbee_cafebab_<uuid>`) keeps the exemption
   of (b). The price of the unanchored shapes: a name holding
   a vendor prefix after a separator or with digits (`sk-cache-max-size-bytes`,
   `task-runner-v2-max-concurrency`) is masked and sheltered too, on the safe
   side; Kronn's own settings are snake_case.
   A symbolic link or Windows reparse point is reported too, as is a file that is
   not a regular file (a FIFO would block the pass) or a file with several hard
   links, which the pass never reads through, renames over or removes. An
   unreadable `config.toml` set aside while no key exists follows the same
   policy: when the key read leaves a mention it could not use, the whole content
   is kept as `config.toml.corrupt.<timestamp>` (`0600`, reported at every start,
   encrypted once a key exists); the key-only copy is for a readable key. A TOML parse
   error of any config file is logged by kind and position only (`invalid TOML
   at line 3, column 9`), never with the offending line, which would put a key
   or a credential in the log (`redact::toml_error_summary`); that holds for
   `~/.codex/config.toml` too (the host-MCP scan, and the adopt error returned
   by the API), and for the errors `config::key_only_file` and
   `config::read_disk_key` return. The notice and the log of a value this build
   cannot read name the field and the type that was expected, never the value
   (`server.port (expected u16)`), whatever the field: a secret pasted into a
   field that is not a credential is a secret all the same
   (`config_salvage::describe_failure`). Only a known type name is kept after
   `expected` (a value containing `, expected …` echoes nothing, and a refused
   enum value says only that it is not one of the allowed values), and a key
   name that looks like a secret is shown as `<key #N>` in those notices. The pass reads
   a copy then renames over it, once at start in the single process that owns
   the data directory; a copy swapped in between is out of scope. One failure
   does not stop the others. The key lookup tells three cases apart. A key is found:
   everything is encrypted under it. The lookup stops at the first store that
   cannot be read: a lower store (a key file left behind) may hold an older key
   than the locked one above it, so it never stands in for it; a value that is
   not a key is skipped, and reported as unreadable when no store holds a valid
   one. Every store was read and none holds a
   key (proven): a clear copy is cut down to its `encryption_secret` line, or
   removed when it has none, except a `retired-key` file holding a value that is
   not a key, which is kept until a key exists to encrypt it whole. A store
   could not be read (locked keychain, I/O error): a key may exist and a copy
   may be the only readable one, so every copy is left exactly as it is (an
   unreadable `config.toml` is moved aside unchanged, `0600`) and the next
   start that reads the stores encrypts it. The raw bytes are encrypted, not a
   lossy string, and each ciphertext carries its kind of copy (backup, corrupt,
   retired-key) as AES-GCM associated data, so a sealed copy renamed or swapped
   for another kind does not open.

`credential_store::read_backup(path, key)` decrypts the backup.
[src: file: backend/src/core/credential_store.rs#read_backup]

Not migrated in this release: rows that do not decrypt with the current key
are kept untouched (logged as locked) and never deleted by later saves.

## Recovery passphrase, restore and imports

`POST /api/config/recovery/set` wraps the active key under a new passphrase.
Once it is stored, the retention rule of the boot is applied at once: when
`recovery.key` matches the key in use by its fingerprint, a vault holds a
copy and the key decrypts a row of every non-empty encrypted column,
`config.toml` is rewritten without the key and `config_holds_key` turns
false, with no restart. If the rule does not hold, the rows cannot be read
or the file cannot be rewritten, the copy stays and the status keeps saying
so; the next start applies the rule again.
When `recovery.key` already exists, the request must carry
`current_passphrase`, which must unwrap it; an unreadable `recovery.key` is
never replaced from the API (move it out of the data directory by hand).
The exceptions are a blob whose checksummed fingerprint names **another** key
(`recovery_other_key`, after a reset or a key change) and one whose payload
is damaged (`recovery_damaged`): neither can protect the key in use, so it is
replaced without a passphrase and Settings asks for none. A blob from before
0.14.3 (`recovery_unverified`), or one that matches but whose passphrase is
forgotten, needs its passphrase or an explicit confirmation
(`replace_unverified`, alias `replace_confirmed`). Every
replaced blob is kept as `recovery.previous-<timestamp>.key`, and a restore
without a pasted code tries `recovery.key` then those kept blobs, so an old
passphrase still opens its file. Concurrent sets are serialized and each
write uses its own temporary file.

`POST /api/config/recovery/restore` is for a **locked** instance. On a running
instance it is refused unless the recovered key is the one in use: restoring
another key would split the data between two keys. A successful restore
clears a credential failure recorded at start; one whose credential load
fails records it, so the status and the locked screen ask for a restart.
Another value `config.toml` held is set aside as
`config.toml.retired-key.<timestamp>.enc` (encrypted with the restored key)
before the restored key takes the file copy; if that fails, nothing changes.

An import keeps the source machine's encrypted rows and its recovery blob (as
`recovery.imported-<timestamp>.key`; `recovery.key` is untouched). To read
those secrets, `POST /api/config/recovery/reencrypt` (Plugins → "Re-encrypt
imported secrets") unwraps the source key with that machine's passphrase and
re-encrypts the rows it decrypts under this instance's key, in one
transaction with read-back; rows already under the instance key are never
written, and the instance key never changes. Stored credentials among the
rewritten rows are reloaded at once (a failed reload is recorded as above).
It also reads back every `locked-secrets-*.json` (see below) with the keys it
tries plus the key stores and kept files: each row one of them decrypts goes
back under the key in use (an MCP config only while its secret is still
empty, any other row only when its primary key is absent), one transaction
per file with read-back. A file whose rows are all back is renamed
`.restored` only once those rows are loaded; until then (or when the reload
fails) the restored credentials are kept out of every save's deletes. A row
whose parent is gone stays in its file, any other database error stops the
restore, a file that cannot be read is reported and skipped, and an
unreadable key store is reported, never taken as "no key". The toast counts
the rows put back and says how many still wait. Settings offers it whenever rows remain that a passphrase or code
can bring back (undecryptable rows the next start does not move by itself, or
`locked_file_rows`), with or without a kept blob (a pasted code works). Without a pasted code it tries
every kept blob: imported ones, replaced ones and the local `recovery.key`
(rows may sit under an older local key). The UI picks the flow itself:
restore when the key is locked, re-encrypt otherwise, and submits nothing
before it knows.

An import runs in one transaction: a failing project or MCP insert rolls it
all back, so local MCP secrets are never lost to a half import. GitHub
connections are not exported; those of projects that come back by id are
kept (the `projects` cascade no longer drops their tokens), and the report
counts the ones whose project is gone.
[src: file: backend/src/api/setup.rs#import_clear_statements]
[src: file: backend/src/db/github_connections.rs#restore_rows]

## Reset

`POST /api/setup/reset` empties every table holding ciphertext
(`ENCRYPTED_COLUMNS`) along with the other data, except the API auth token,
which a reset keeps (in memory and in the store) so a LAN-bound instance never
answers unauthenticated; a failure clears nothing and is reported. When
`config.toml` carries a needed copy of the key, it is replaced by a file
holding only that key (the next start is a first run with the same key);
otherwise it is removed. A file counts as key-only only when it holds nothing
but `encryption_secret`. The encrypted credential backup is deleted and
`config.toml.backup.enc` is set aside under a timestamped name (it may hold an
older key). A reset while the key is locked also deletes the token row, which
no key can read, then resolves the key and arms the credential store at once
(adopting a key a store holds, or minting one), as a fresh start would. This
runs on a copy of the live config in restore mode (auth is never turned on or
off), adopted only on success and only when a key results: otherwise no key
stays in memory and the previous auth (an operator session token) is kept.
Only a session token is replaced; a readable `config.toml` token is stored
like any other credential. A start never turns off an auth already on.
`config.toml` is then left for a first run, so the wizard opens.

When the key is lost for good (no passphrase, no code),
`POST /api/config/recovery/start-new-key` (locked screen and banner, behind a
confirmation; key locked; a local caller, or one with the API token, and only a
local caller while auth is locked) first reads every key store strictly (an
unreadable one stops it before anything is written), copies every encrypted
row no known key decrypts into an owner-only `locked-secrets-<timestamp>.json`
in the data directory (read back), removes those rows in one transaction,
each matched by primary key and the copied ciphertext (a row changed
meanwhile rolls everything back; an MCP config keeps its settings and loses
only its secret values), then resolves a new key as above. Discussions,
projects and workflows stay; "Re-encrypt" puts the kept rows back once the
old passphrase or code is offered. If the removal rolls back, every row is
still in the database and the file is renamed `.unused`. The new key is
adopted only once the credentials are stored (or auth is off, or a token
serves); a credential boot that fails with auth on and no token locks auth.
Keep `locked-secrets-*.json`: an export does not carry it, and says so
(`X-Kronn-Export-Warning: locked-secrets-not-exported`). The response names the file and, with auth on,
the new API token.

When the key is in use but the stored credentials fail to load at start
(disk full, unreadable `config.toml`), auth is locked and enabled (fail
closed), `recovery/status` reports `credentials_unavailable`, the locked
screen says to fix the cause and restart (with auth off, the app-wide banner
and Settings say it), and credential changes are refused with that reason.
The locked screen reads only a 423 `auth_locked` answer as a remote caller;
any other failure is retried. Settings → Recovery shows every computed warning
(another or an invalid value in a key store, a single copy without a
passphrase, stored credentials no key reads). An export bundles
`recovery.key` only when it is verified for the key in use. When it carries
encrypted MCP secrets without a verified blob, the `X-Kronn-Export-Warning`
header says why (`no-recovery-passphrase`, `key-locked`,
`recovery-not-bundled`) and Settings shows it.

## Downgrading to 0.14.2

**Set a recovery passphrase before downgrading**, and keep the code. 0.14.2
does not know the `stored_credentials` table: provider and connection keys
look absent, and it mints a new auth token in `config.toml`; on returning to
0.14.3 that file token wins over the stored one (the file is newer).

One case can lose the key in use: a key store holding another key (0.14.3
never overwrites it; Settings → Recovery and the boot log name it in
`stale_sources`) with no MCP configuration rows. 0.14.2 then sees no data to
check, adopts that other key, overwrites the sidecar with it and writes it to
`config.toml`. Only `recovery.key` (or your saved code) then holds the key in
use. A reset's key-only `config.toml` cannot be parsed by 0.14.2 either: run
the setup once in 0.14.3 before downgrading. Keep the
`config.toml.pre-credential-store.enc` backup.

## Credentials of `config.toml` that this build could not read (KT-1513)

A `config.toml` written by a newer build, or by another branch, can hold a
credential this build cannot represent: a provider key with a field it does not
know, a `[tokens]` entry it has no field for, an unreadable `auth_token`. Such a
value is never dropped. While the encrypted store is not armed it stays in
`config.toml`; once the store holds the credentials, `config.toml` no longer
carries it in clear and Kronn keeps it in `config.toml.preserved.enc` (`0600`),
encrypted with the instance key like the backup above. The load notice names
that file. A key rotation re-encrypts it with the backup, a reset deletes it
together with every `.unreadable.` copy, and a file the current key cannot open
is set aside as `config.toml.preserved.enc.unreadable.<timestamp>`, never
overwritten. A value the user sets or clears afterwards, or removes from
`config.toml` by hand, is not written back; a value they change by hand in
`config.toml` replaces the sheltered one, which is dropped. Concurrent saves
write the shelter through a temp file of their own and one at a time.
A place is treated as a credential when it, or a table above it, is named
`token(s)`, `secret(s)`, `password(s)`, `pwd`, `passphrase`, `credential(s)`,
`key`/`keys`, `auth`, `authorization`, `bearer`, `dsn` or `connection_string`
(any casing, with an optional `_v2`/`_2` suffix); `max_tokens` is a count, not
a credential.

## Testing the Keychain path from a dev build

On a routine startup with the same valid key in both vaults, Kronn reads
each vault four times. It selects a candidate, checks again before
writing, counts copies to decide whether to keep the key in `config.toml`,
then verifies durability. The boot report uses that last count. These
are vault reads in one reconciliation. The OS keychain itself is asked once
per start: Kronn keeps its answer, a refusal included, until the key is
resolved, and reads back for real anything it writes there.
[src: file: backend/src/core/keyvault.rs#SingleKeychainRead]
macOS can show two windows for that one read, one for the item and one for
the app's signature. Choose **Always Allow** in both. Measured on macOS 27.2
with an ad hoc signed build, before this change: 7 windows on the first start
after an update, 4 on the next one. An update changes the signature, so macOS
asks again after it.
[src: file: backend/src/core/keystore.rs#boot_reads_each_matching_vault_four_times]
[src: file: backend/src/core/keystore.rs#reconcile_with]

Debug builds skip the OS keychain (an unsigned binary changes identity at each
rebuild, so macOS would prompt on every restart). To exercise the keychain
path, including a denied prompt, start the dev backend with
`KRONN_USE_KEYCHAIN=1`; `KRONN_USE_KEYCHAIN=0` forces the sidecar in a release
build. Outside macOS and Windows the default is off (no keychain backend).
[src: file: backend/src/core/keyvault.rs#use_os_keychain]
