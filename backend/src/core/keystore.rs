//! DB-aware encryption-key reconciler — the single authority that decides which
//! key Kronn uses, run once at boot *after* the database is open.
//!
//! `config::load()` deliberately never mints a key (it runs before the DB is
//! open and can't tell whether encrypted data exists). This module does: it
//! gathers candidate keys from the [`KeyStore`] ladder (env → keychain →
//! sidecar) plus the legacy `config.toml` field, then decides by **decrypt
//! self-test** — the authority is "does this key actually decrypt an existing
//! `env_encrypted` row?", not where it came from.
//!
//! Invariants enforced here (the 2026-06-30 incident fixes):
//! - **I1** never generate a key when encrypted rows exist and none of the
//!   candidates decrypt them — that silent regeneration orphaned every secret.
//! - **I3** fail-soft: an unresolvable key locks the *token subsystem*, it never
//!   bricks boot and never rewrites/overwrites ciphertext.
//! - Mint only on a genuinely empty install; adopt an existing key otherwise.
//!   "Empty" covers every column of [`ENCRYPTED_COLUMNS`], not only MCP configs.
//! - A vault that cannot be read stops the boot ([`KeyBootError`]): it may hold
//!   the key, so neither minting nor mirroring over it is safe.
//! - Mirror the resolved key into every EMPTY writable vault so it survives a
//!   `config.toml` rewrite / keychain reset. The `config.toml` copy is dropped
//!   only when two independent copies remain (two vaults, or one plus a
//!   verified recovery passphrase) and the key decrypts every column; another
//!   value found in `config.toml` goes to `config.toml.retired-key.<ts>`.

use std::path::Path;

use anyhow::{Context, Result};

use crate::core::{config, config_copies, crypto, keyvault::KeyStore, recovery};
use crate::db::Database;
use crate::models::AppConfig;

/// A database column holding ciphertext under the instance key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncryptedColumn {
    pub table: &'static str,
    pub column: &'static str,
}

/// Every column encrypted with the instance key. The reconciler reads all of
/// them before accepting or minting a key; a schema test fails when a new
/// encrypted column is missing here.
pub const ENCRYPTED_COLUMNS: &[EncryptedColumn] = &[
    EncryptedColumn {
        table: "mcp_configs",
        column: "env_encrypted",
    },
    EncryptedColumn {
        table: "execution_variable_snapshots",
        column: "values_encrypted",
    },
    EncryptedColumn {
        table: "stored_credentials",
        column: "value_encrypted",
    },
    EncryptedColumn {
        table: "project_github_connections",
        column: "token_encrypted",
    },
];

/// Ciphertext found in one registered column.
#[derive(Debug, Clone)]
struct ColumnRows {
    column: EncryptedColumn,
    total: usize,
    sample: Vec<String>,
}

/// Why the boot must stop. Each message says what to do; nothing was changed.
#[derive(Debug, thiserror::Error)]
pub enum KeyBootError {
    #[error(
        "Kronn cannot read its encryption key from the {vault} ({error}). Nothing was changed. \
         {hint} Then restart Kronn."
    )]
    VaultUnreadable {
        vault: &'static str,
        error: String,
        hint: &'static str,
    },
    #[error(
        "Several encryption keys each decrypt part of Kronn's encrypted data: {details}. \
         Nothing was changed: Kronn will not pick one, the other's data would be lost. To keep \
         everything, start Kronn with KRONN_REENCRYPT_FROM=<fingerprint of a key to retire>: \
         its rows are re-encrypted under the first other key listed, checked, and no key is \
         deleted; with more than two keys, repeat once per key to retire. macOS app, from a \
         terminal: open --env KRONN_REENCRYPT_FROM=<fingerprint> -a Kronn. Keep every copy \
         (the OS keychain item {service}/{account}, the encryption_key file in the data \
         directory, KRONN_ENCRYPTION_KEK, config.toml, config.toml.backup*, \
         config.toml.retired-key.*, config.toml.corrupt.*) until then."
    )]
    SeveralKeys {
        details: String,
        service: &'static str,
        account: &'static str,
    },
    #[error(
        "No durable copy of the encryption key could be written (no key store took it and \
         config.toml could not be written). Nothing was encrypted. Free disk space or make the \
         Kronn data directory writable, then restart Kronn."
    )]
    NoDurableCopy,
}

fn vault_hint(vault: &str, corrupted: bool) -> &'static str {
    match vault {
        "sidecar" if corrupted => {
            "The encryption_key file in the Kronn data directory is corrupted: move it aside \
             (keep the copy), then restart; the key is then read from the keychain or \
             config.toml, or restored with your recovery passphrase."
        }
        "keychain" if corrupted => {
            "The keychain item com.kronn.kronn / encryption_secret_v1 is damaged. If the \
             encryption_key file in the Kronn data directory or config.toml holds the key, delete \
             that item in Keychain Access (Kronn writes it back at the next start); otherwise \
             restore the key with your recovery passphrase. To start meanwhile without the \
             keychain: open --env KRONN_USE_KEYCHAIN=0 -a Kronn."
        }
        "keychain" => {
            "Unlock the OS keychain and choose Allow when it asks about Kronn. To use the copy \
             in the Kronn data directory instead, start Kronn with KRONN_USE_KEYCHAIN=0 (macOS \
             app, from a terminal: open --env KRONN_USE_KEYCHAIN=0 -a Kronn)."
        }
        "sidecar" => {
            "Make the encryption_key file in the Kronn data directory readable by your account \
             (owner-only, 0600)."
        }
        _ => "Make that key store readable.",
    }
}

fn decrypts(encrypted: &str, key_hex: &str) -> bool {
    crypto::parse_secret(key_hex)
        .and_then(|key| crypto::decrypt(encrypted, &key))
        .is_ok()
}

/// What the reconciler did — surfaced for logging and (later) the UI banner.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyOutcome {
    /// Genuinely empty install → a fresh key was generated.
    Minted,
    /// An existing key was adopted (empty DB) or accepted (it decrypts the data).
    Resolved { source: &'static str },
    /// Encrypted rows exist but NO available key decrypts them. Fail-soft: boot
    /// continues, the token subsystem is locked, nothing was overwritten.
    Locked { encrypted_rows: usize },
}

/// The pure decision core — no DB, no I/O, fully unit-testable. Given candidate
/// keys (priority-ordered) and the existing ciphertext rows, decide what to do.
#[derive(Debug)]
enum Decision {
    /// Empty DB, no candidate anywhere → mint a fresh key.
    Mint,
    /// Empty DB, a candidate exists → adopt it (no data to validate against).
    Adopt(String, &'static str),
    /// Rows exist and this candidate decrypts at least one → accept it.
    Accept(String, &'static str),
    /// Rows exist and nothing decrypts them → lock (fail-soft).
    Lock(usize),
    /// Several distinct keys each decrypt some rows: stop, write nothing.
    /// (key, source, key fingerprint, rows it decrypts) per decrypting candidate.
    Conflict(Vec<(String, &'static str, String, usize)>),
}

fn decide(candidates: &[(String, &'static str)], columns: &[ColumnRows]) -> Decision {
    if columns.is_empty() {
        return match candidates.first() {
            Some((k, s)) => Decision::Adopt(k.clone(), s),
            None => Decision::Mint,
        };
    }
    // Authority = decrypt self-test, never provenance. Exactly one distinct key
    // may decrypt data: with two, choosing either would orphan the other's rows.
    let decrypting: Vec<(&String, &'static str, usize)> = candidates
        .iter()
        .map(|(cand, src)| {
            let n = columns
                .iter()
                .map(|col| col.sample.iter().filter(|enc| decrypts(enc, cand)).count())
                .sum::<usize>();
            (cand, *src, n)
        })
        .filter(|(_, _, n)| *n > 0)
        .collect();
    match decrypting.as_slice() {
        [] => Decision::Lock(columns.iter().map(|c| c.total).sum()),
        [(cand, src, _)] => Decision::Accept((*cand).clone(), src),
        several => Decision::Conflict(
            several
                .iter()
                .map(|(cand, src, n)| {
                    let fp = crypto::key_fingerprint_hex(cand).unwrap_or_else(|_| "?".into());
                    ((*cand).clone(), *src, fp, *n)
                })
                .collect(),
        ),
    }
}

/// Env var naming (by fingerprint) the key whose rows the next boot moves under
/// the other decrypting key, to resolve [`KeyBootError::SeveralKeys`].
pub const ENV_REENCRYPT_FROM: &str = "KRONN_REENCRYPT_FROM";

/// (from, to) keys when `KRONN_REENCRYPT_FROM` names one of the decrypting
/// keys: its rows go to the highest-priority other one. With more than two
/// keys, one key is retired per start.
fn reencrypt_request(found: &[(String, &'static str, String, usize)]) -> Option<(String, String)> {
    let wanted = crate::core::child_env::var(ENV_REENCRYPT_FROM).ok()?;
    let wanted = wanted.trim();
    if found.len() < 2 || wanted.is_empty() {
        return None;
    }
    let from = found
        .iter()
        .position(|(_, _, fp, _)| fp.eq_ignore_ascii_case(wanted))?;
    let to = found.iter().position(|(key, ..)| *key != found[from].0)?;
    Some((found[from].0.clone(), found[to].0.clone()))
}

/// Rows of the registered columns that `key` does not decrypt (kept untouched;
/// "Re-encrypt imported secrets" may move them).
pub async fn undecryptable_rows(db: &Database, key: &str) -> Result<usize> {
    Ok(collect_encrypted_rows(db)
        .await?
        .iter()
        .map(|col| col.sample.iter().filter(|enc| !decrypts(enc, key)).count())
        .sum())
}

/// Encrypted rows `other` decrypts and `key` does not: what is lost if `other`
/// is the only copy of its key and that copy goes (KT-1594).
pub async fn rows_only_this_key_opens(db: &Database, key: &str, other: &str) -> Result<usize> {
    Ok(collect_encrypted_rows(db)
        .await?
        .iter()
        .map(|col| {
            col.sample
                .iter()
                .filter(|enc| decrypts(enc, other) && !decrypts(enc, key))
                .count()
        })
        .sum())
}

/// True when `key` decrypts at least one sampled row of every non-empty column.
fn decrypts_every_column(key: &str, columns: &[ColumnRows]) -> bool {
    columns
        .iter()
        .all(|col| col.sample.iter().any(|enc| decrypts(enc, key)))
}

/// Read the ciphertext of every registered column; empty columns are omitted.
async fn collect_encrypted_rows(db: &Database) -> Result<Vec<ColumnRows>> {
    db.with_conn(|conn| {
        let mut out = Vec::new();
        for col in ENCRYPTED_COLUMNS {
            let filter = format!("{c} IS NOT NULL AND {c} != ''", c = col.column);
            let total: i64 = conn.query_row(
                &format!("SELECT COUNT(*) FROM {} WHERE {filter}", col.table),
                [],
                |row| row.get(0),
            )?;
            if total == 0 {
                continue;
            }
            let mut stmt = conn.prepare(&format!(
                "SELECT {} FROM {} WHERE {filter}",
                col.column, col.table
            ))?;
            let sample = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            out.push(ColumnRows {
                column: *col,
                total: total as usize,
                sample,
            });
        }
        Ok(out)
    })
    .await
}

/// Whether encrypted data exists in any registered column.
pub async fn has_ciphertext(db: &Database) -> Result<bool> {
    Ok(!collect_encrypted_rows(db).await?.is_empty())
}

/// Decide whether `config.toml` must keep a copy of the key in use. It is
/// dropped only when two independent copies remain and the key decrypts every
/// column. A different legacy value in the file decrypts nothing here (two
/// decrypting keys stop the boot earlier), so it is set aside in a side file
/// and the key in use gets the file copy it needs. Returns whether the file
/// keeps the key in use.
fn settle_disk_copy(
    dir: &Path,
    store: &KeyStore,
    key: &str,
    legacy_raw: Option<&str>,
    columns: &[ColumnRows],
) -> bool {
    if let Some(old) = legacy_raw.filter(|old| !crate::core::keyvault::same_key(old, key)) {
        match set_aside_retired_key(dir, old, key) {
            Ok(name) => tracing::warn!(
                "keystore: config.toml held another value than the key in use; it decrypts \
                 nothing and is kept aside as {name}"
            ),
            Err(e) => {
                // Never lose it: keep it in the file rather than the key in use.
                config::retain_disk_key(dir, old);
                tracing::error!("keystore: could not set aside the other config.toml key: {e}");
                return false;
            }
        }
    }
    // The file copy goes only when at least two independent copies remain:
    // a verified recovery passphrase and one vault, or two distinct tiers.
    let recovery = recovery::matches_key(dir, key);
    if recovery != recovery::RecoveryMatch::Matches {
        tracing::warn!(
            "keystore: no recovery passphrase for this key ({recovery:?}) — every local copy is \
             kept; set one in Settings → Recovery so the key survives this machine"
        );
    }
    let copies = store.copies_of(key);
    if enough_copies_among(dir, key, copies) && decrypts_every_column(key, columns) {
        if config::release_disk_key(dir) {
            tracing::info!(
                "keystore: {copies} vault copies (recovery passphrase: {recovery:?}) and the key \
                 decrypts every encrypted column — config.toml no longer keeps a copy"
            );
        }
        false
    } else {
        config::retain_disk_key(dir, key);
        tracing::warn!(
            "keystore: fewer than two independent copies of the key (vaults, verified recovery \
             passphrase), or a column holds rows it cannot decrypt — config.toml keeps a copy so \
             the key is not lost"
        );
        true
    }
}

pub use crate::core::config_key::RETIRED_KEY_PREFIX;

/// Keep `value` (another key, or garbage) in `config.toml.retired-key.<ts>.enc`,
/// encrypted with `key` (the key in use) and owner-only, so nothing that sat in
/// config.toml is ever dropped and no old key lies in clear. The next starts
/// open it with the key in use ([`file_keys`]).
fn set_aside_retired_key(dir: &Path, value: &str, key: &str) -> std::io::Result<String> {
    #[cfg(any(test, feature = "test-support"))]
    if FAIL_SET_ASIDE.with(|f| f.get()) {
        return Err(std::io::Error::other("set-aside failure (test)"));
    }
    let base = format!("{RETIRED_KEY_PREFIX}{}", config_copies::stamp());
    let name = config_copies::free_name(dir, &base, config_copies::SEALED_SUFFIX);
    std::fs::create_dir_all(dir)?;
    let content = format!(
        "encryption_secret = {}\n",
        toml::Value::String(value.to_string())
    );
    config_copies::write_sealed(dir, &dir.join(&name), &content, key)
        .map_err(std::io::Error::other)?;
    Ok(name)
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static FAIL_SET_ASIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A vault reads `key` back, or config.toml on disk already holds it.
fn has_durable_copy(dir: &Path, store: &KeyStore, key: &str) -> bool {
    store.copies_of(key) >= 1
        || config::read_disk_key(dir)
            .ok()
            .flatten()
            .is_some_and(|on_disk| crate::core::keyvault::same_key(&on_disk, key))
}

/// The key must survive a restart before anything is encrypted under it: a
/// vault reads it back, or config.toml holds it (written now and read back).
/// Return the number of vaults that read the key back. A durable copy
/// in config.toml alone counts as zero vaults.
fn ensure_durable_copy(
    dir: &Path,
    store: &KeyStore,
    config: &AppConfig,
    key: &str,
) -> Result<usize> {
    let copies = store.copies_of(key);
    if copies >= 1 {
        return Ok(copies);
    }
    // Another value kept for config.toml (a set-aside that failed) is never
    // overwritten by the key in use.
    if config::retained_disk_key(dir)
        .is_some_and(|kept| !crate::core::keyvault::same_key(&kept, key))
    {
        return Err(KeyBootError::NoDurableCopy.into());
    }
    config::retain_disk_key(dir, key);
    // config.toml already holding it on disk is a durable copy: no rewrite
    // (which could fail on a full disk) is needed.
    if config::read_disk_key(dir)
        .ok()
        .flatten()
        .is_some_and(|on_disk| crate::core::keyvault::same_key(&on_disk, key))
    {
        return Ok(0);
    }
    config::write_key_copy_now(dir, config)
        .and_then(|()| config::read_disk_key(dir))
        .ok()
        .flatten()
        .filter(|on_disk| crate::core::keyvault::same_key(on_disk, key))
        .map(|_| 0)
        .ok_or_else(|| KeyBootError::NoDurableCopy.into())
}

/// Whether config.toml may go without its copy of `key`: two persisted vault
/// copies, or one plus a `recovery.key` verified for this key.
fn enough_copies(dir: &Path, store: &KeyStore, key: &str) -> bool {
    enough_copies_among(dir, key, store.copies_of(key))
}

/// The same rule for a count of vault copies already read.
fn enough_copies_among(dir: &Path, key: &str, copies: usize) -> bool {
    copies >= 2
        || (copies >= 1 && recovery::matches_key(dir, key) == recovery::RecoveryMatch::Matches)
}

/// Mirror the resolved key into every writable vault, warning loudly if NO
/// durable backup could be written (WSL/Docker with no keychain + unwritable
/// sidecar) — the key would then live only in config.toml.
fn persist(store: &KeyStore, secret: &str) {
    let results = store.mirror(secret);
    let mut any_ok = false;
    for (name, res) in &results {
        match res {
            Ok(()) => any_ok = true,
            Err(e) => tracing::warn!("keystore: mirror key to {name} failed: {e}"),
        }
    }
    if !results.is_empty() && !any_ok {
        tracing::error!(
            "keystore: NO durable key backup available (every vault unwritable). The key \
             survives only in config.toml — set KRONN_ENCRYPTION_KEK or fix the data dir."
        );
    }
}

/// Reconcile against a caller-supplied [`KeyStore`] (tests inject a mock ladder).
///
/// `config.encryption_secret` is the in-process key every consumer reads; it is
/// never serialized, and `dir` names the data directory whose `config.toml`
/// copy [`settle_disk_copy`] keeps or drops.
pub async fn reconcile_with(
    config: &mut AppConfig,
    db: &Database,
    store: &KeyStore,
    dir: &Path,
) -> Result<KeyOutcome> {
    // Candidate keys, highest priority first: env → keychain → sidecar (the
    // vault ladder), then the legacy config.toml field. An unreadable vault
    // stops here, before any decision.
    let snapshot = store
        .snapshot()
        .map_err(|failure| KeyBootError::VaultUnreadable {
            vault: failure.vault,
            hint: vault_hint(failure.vault, failure.corrupted),
            error: failure.error,
        })?;
    let mut candidates: Vec<(String, &'static str)> = Vec::new();
    for (name, val) in snapshot {
        if let Some(v) = val {
            if !v.is_empty() {
                candidates.push((v, name));
            }
        }
    }
    // The raw config.toml value: a candidate when it is a key; whatever it is,
    // set aside (never dropped) when it is not the key in use.
    let legacy_raw = config
        .encryption_secret
        .clone()
        .filter(|k| !k.trim().is_empty());
    if let Some(legacy) = legacy_raw.clone() {
        candidates.push((legacy, "legacy-config"));
    }
    // One spelling per key (case, whitespace), and a value that is not a 32-byte
    // hex key can decrypt nothing and must never be adopted.
    let mut invalid_sources: Vec<&'static str> = Vec::new();
    let candidates: Vec<(String, &'static str)> = candidates
        .into_iter()
        .filter_map(|(v, src)| match crypto::canonical_secret(&v) {
            Ok(key) => Some((key, src)),
            Err(_) => {
                tracing::error!("keystore: {src} holds a value that is not a valid key — ignored");
                invalid_sources.push(src);
                None
            }
        })
        .collect();
    let mut candidates = candidates;
    // De-dup by value (a key present in several tiers is one candidate).
    let mut seen = std::collections::HashSet::new();
    candidates.retain(|(v, _)| seen.insert(v.clone()));

    // Keys kept in files (config.toml backups, set-aside values) are the
    // lowest-priority, read-only candidates of every decision: rows under such
    // a key are then seen (SeveralKeys, retirable), never silently orphaned.
    let mut file_of: Vec<(String, String)> = Vec::new();
    let live_keys: Vec<String> = candidates.iter().map(|(k, _)| k.clone()).collect();
    for (key, source, file) in file_keys(dir, &live_keys) {
        if !candidates.iter().any(|(k, _)| *k == key) {
            candidates.push((key.clone(), source));
            file_of.push((key, file));
        }
    }
    let file_name = |key: &str| {
        file_of
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, f)| f.clone())
    };
    let mut columns = collect_encrypted_rows(db).await?;
    let mut decision = decide(&candidates, &columns);
    // The other decrypting keys survive only in files Kronn keeps: their rows
    // move under one target key (the single live store key, or with no live
    // key the file key decrypting the most rows), checked, one transaction
    // per key, the files kept. Moves wait until the target has a durable copy,
    // and a failed move is retried at the next start: they are never needed
    // to boot.
    let mut moved: Vec<String> = Vec::new();
    let mut pending: Vec<String> = Vec::new();
    let mut pending_rows = 0usize;
    if let Decision::Conflict(found) = &decision {
        let live: Vec<_> = found
            .iter()
            .filter(|(_, src, ..)| !FILE_SOURCES.contains(src))
            .collect();
        let target = match live.as_slice() {
            [one] => Some((*one).clone()),
            [] => found
                .iter()
                .enumerate()
                .max_by_key(|(i, (.., n))| (*n, std::cmp::Reverse(*i)))
                .map(|(_, f)| f.clone()),
            _ => None,
        };
        if let Some((to, to_src, ..)) = target {
            persist(store, &to);
            let durable = has_durable_copy(dir, store, &to);
            for (from, src, fp, n) in found
                .iter()
                .filter(|(k, s, ..)| *k != to && FILE_SOURCES.contains(s))
            {
                let file = file_name(from).unwrap_or_else(|| (*src).to_string());
                if !durable {
                    pending_rows += n;
                    pending.push(format!(
                        "{n} row(s) under the key kept in {file}: moved once the key in use has \
                         a durable copy (next start)"
                    ));
                    continue;
                }
                match reencrypt_rows(db, from, &to, enrolled_in(dir)).await {
                    Ok(report) => {
                        if let Err(e) =
                            crate::core::credential_store::reencrypt_backup(dir, from, &to)
                        {
                            tracing::warn!(
                                "keystore: the encrypted config.toml backup stays under key {fp} \
                                 for now ({e:#}); the next start moves it"
                            );
                        }
                        tracing::warn!(
                            "keystore: {} row(s) under key {fp}, kept only in {file}, were \
                             re-encrypted under the key from {to_src}; {file} is kept",
                            report.rewritten
                        );
                        moved.push(format!(
                            "{} row(s) moved from the key kept in {file} to the key in use",
                            report.rewritten
                        ));
                    }
                    Err(e) => {
                        pending_rows += n;
                        tracing::warn!(
                            "keystore: the rows under key {fp} kept in {file} could not be moved \
                             ({e:#}); nothing changed, the next start retries"
                        );
                        pending.push(format!(
                            "{n} row(s) under the key kept in {file} could not be moved yet \
                             ({e:#}); nothing changed, the next start retries"
                        ));
                    }
                }
            }
            columns = collect_encrypted_rows(db).await?;
            decision = Decision::Accept(to, to_src);
        }
    }
    if let Decision::Conflict(found) = &decision {
        if let Some((from, to)) = reencrypt_request(found) {
            // The operator named the key to retire: move its rows, then decide again.
            let report = reencrypt_rows(db, &from, &to, enrolled_in(dir)).await?;
            // The encrypted config.toml backup follows the rows; a failure here
            // is retried at the next start (reencrypt_backup_to below).
            if let Err(e) = crate::core::credential_store::reencrypt_backup(dir, &from, &to) {
                tracing::warn!(
                    "keystore: the encrypted config.toml backup stays under the retired key for \
                     now ({e:#}); the next start moves it. Free disk space if this repeats."
                );
            }
            tracing::warn!(
                "keystore: rows re-encrypted on request (KRONN_REENCRYPT_FROM): {report:?}"
            );
            columns = collect_encrypted_rows(db).await?;
            decision = decide(&candidates, &columns);
        }
    }

    let (key, outcome) = match decision {
        Decision::Mint => {
            tracing::info!("keystore: fresh install — minted a new encryption key");
            (crypto::generate_secret(), KeyOutcome::Minted)
        }
        Decision::Adopt(key, source) => {
            tracing::info!("keystore: adopted existing key from {source} (no encrypted data yet)");
            (key, KeyOutcome::Resolved { source })
        }
        Decision::Accept(key, source) => {
            tracing::info!("keystore: key from {source} decrypts existing data — accepted");
            (key, KeyOutcome::Resolved { source })
        }
        Decision::Conflict(found) => {
            let details = found
                .iter()
                .map(|(key, src, fp, n)| match file_name(key) {
                    Some(file) => format!("{src} ({file}) holds key {fp} (decrypts {n} row(s))"),
                    None => format!("{src} holds key {fp} (decrypts {n} row(s))"),
                })
                .collect::<Vec<_>>()
                .join("; ");
            return Err(KeyBootError::SeveralKeys {
                details,
                service: crate::core::keyvault::KEYCHAIN_SERVICE,
                account: crate::core::keyvault::KEYCHAIN_ACCOUNT,
            }
            .into());
        }
        Decision::Lock(n) => {
            // I1 + I3: do NOT mint, do NOT touch ciphertext. Boot continues so the
            // key can be restored from the UI, but fail closed: no key in memory,
            // so nothing new is encrypted under a key no vault holds.
            let names: Vec<String> = columns
                .iter()
                .map(|c| format!("{}.{} ({})", c.column.table, c.column.column, c.total))
                .collect();
            tracing::error!(
                "keystore: {n} encrypted row(s) present [{}] but NO available key decrypts \
                 them (config.toml backups were tried too). Booting in a LOCKED state — restore \
                 the correct key (keychain / sidecar / KRONN_ENCRYPTION_KEK / recovery \
                 passphrase) or re-enter the secrets. Nothing was overwritten.",
                names.join(", ")
            );
            config.encryption_secret = None;
            record_report(dir, &candidates, None, &invalid_sources, 0, false);
            return Ok(KeyOutcome::Locked { encrypted_rows: n });
        }
    };
    config.encryption_secret = Some(key.clone());
    persist(store, &key);
    let file_keeps_key = settle_disk_copy(dir, store, &key, legacy_raw.as_deref(), &columns);
    let copies = ensure_durable_copy(dir, store, config, &key)
        .inspect_err(|_| config.encryption_secret = None)?;
    // The encrypted config.toml backup follows the key in use (a retirement
    // that stopped half-way, or an older key).
    if let Err(e) = crate::core::credential_store::reencrypt_backup_to(dir, &candidates, &key) {
        tracing::warn!(
            "keystore: the encrypted config.toml backup could not be moved under the key in use \
             ({e:#}); it stays readable with its own key. Free disk space, then restart."
        );
    }
    record_report(
        dir,
        &candidates,
        Some(&key),
        &invalid_sources,
        // Backup re-encryption touches only files, so report the durability check.
        copies,
        file_keeps_key
            || config::retained_disk_key(dir)
                .is_some_and(|k| crate::core::keyvault::same_key(&k, &key)),
    );
    record_moves(dir, moved, pending, pending_rows);
    Ok(outcome)
}

/// Sources whose keys sit in files kept by Kronn, read-only candidates.
const FILE_SOURCES: &[&str] = &["config-backup", "retired-key", "corrupt-config"];

/// `encryption_secret` values found in the copies of config.toml (the backup,
/// its rotations, the retired-key and set-aside files), canonical and
/// de-duplicated: (key, source, file name). A sealed copy is opened with the
/// `live` keys and with any key already found in another copy, so a chain (a
/// backup sealed under a retired key) resolves.
fn file_keys(dir: &Path, live: &[String]) -> Vec<(String, &'static str, String)> {
    use config_copies::Kind;
    let mut keys: Vec<(String, &'static str, String)> = Vec::new();
    let mut openers: Vec<String> = live.to_vec();
    let copies = config_copies::copies(dir);
    loop {
        let known = keys.len();
        for copy in &copies {
            let source = match copy.kind {
                Kind::Backup => "config-backup",
                Kind::RetiredKey => "retired-key",
                Kind::Corrupt => "corrupt-config",
            };
            let text = if copy.sealed {
                config_copies::open_sealed(&copy.path, &openers).ok()
            } else {
                // Raw bytes: a key line beside a non-UTF-8 byte still counts.
                std::fs::read(&copy.path)
                    .ok()
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
            };
            let Some(key) = text.as_deref().and_then(config_copies::key_of) else {
                continue;
            };
            if !keys.iter().any(|(k, ..)| *k == key) {
                openers.push(key.clone());
                keys.push((key, source, copy.name.clone()));
            }
        }
        if keys.len() == known {
            return keys;
        }
    }
}

/// The canonical keys the stores hold now, and the stores holding a non-key.
fn store_sources(store: &KeyStore) -> (Vec<(String, &'static str)>, Vec<&'static str>) {
    let mut keys = Vec::new();
    let mut invalid = Vec::new();
    for (name, value) in store.snapshot().unwrap_or_default() {
        let Some(v) = value.filter(|v| !v.trim().is_empty()) else {
            continue;
        };
        match crypto::canonical_secret(&v) {
            Ok(k) if !keys.iter().any(|(x, _): &(String, &str)| *x == k) => keys.push((k, name)),
            Ok(_) => {}
            Err(_) => invalid.push(name),
        }
    }
    (keys, invalid)
}

/// What the last boot found in the key stores of a data directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyReport {
    /// Persisted vault copies of the key in use.
    pub copies: usize,
    /// Sources holding a valid key other than the one in use. 0.14.2 would
    /// adopt such a key after a downgrade (see the key-management doc).
    pub stale_sources: Vec<&'static str>,
    /// Sources holding a value that is not a key.
    pub invalid_sources: Vec<&'static str>,
    /// config.toml keeps a copy of the key in use (the retention decision).
    pub file_keeps_key: bool,
    /// Rows this start moved from a key kept only in a file to the key in use.
    pub rows_moved_from_files: Vec<String>,
    /// Such moves that did not happen yet (retried at the next start).
    pub file_key_moves_pending: Vec<String>,
    /// Rows those pending moves cover.
    pub file_key_rows_pending: usize,
}

static REPORTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, KeyReport>>,
> = std::sync::LazyLock::new(Default::default);

fn record_report(
    dir: &Path,
    candidates: &[(String, &'static str)],
    key: Option<&str>,
    invalid_sources: &[&'static str],
    copies: usize,
    file_keeps_key: bool,
) {
    // Files Kronn keeps are not key stores an older version would adopt.
    let stale_sources: Vec<&'static str> = candidates
        .iter()
        .filter(|(cand, src)| key != Some(cand.as_str()) && !FILE_SOURCES.contains(src))
        .map(|(_, src)| *src)
        .collect();
    if !stale_sources.is_empty() {
        tracing::warn!(
            "keystore: {stale_sources:?} hold another key than the one in use; it is never \
             overwritten. Set a recovery passphrase before any downgrade (0.14.2 would adopt it)"
        );
    }
    REPORTS.lock().unwrap_or_else(|p| p.into_inner()).insert(
        dir.to_path_buf(),
        KeyReport {
            copies,
            stale_sources,
            invalid_sources: invalid_sources.to_vec(),
            file_keeps_key,
            rows_moved_from_files: Vec::new(),
            file_key_moves_pending: Vec::new(),
            file_key_rows_pending: 0,
        },
    );
}

fn record_moves(dir: &Path, moved: Vec<String>, pending: Vec<String>, pending_rows: usize) {
    if let Some(r) = REPORTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get_mut(dir)
    {
        r.rows_moved_from_files = moved;
        r.file_key_moves_pending = pending;
        r.file_key_rows_pending = pending_rows;
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn record_report_for_tests(
    dir: &Path,
    copies: usize,
    stale: &[&'static str],
    file_keeps_key: bool,
) {
    REPORTS.lock().unwrap_or_else(|p| p.into_inner()).insert(
        dir.to_path_buf(),
        KeyReport {
            copies,
            stale_sources: stale.to_vec(),
            invalid_sources: Vec::new(),
            file_keeps_key,
            rows_moved_from_files: Vec::new(),
            file_key_moves_pending: Vec::new(),
            file_key_rows_pending: 0,
        },
    );
}

/// The report of the last boot for `dir` (empty when none ran).
pub fn boot_report(dir: &Path) -> KeyReport {
    REPORTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(dir)
        .cloned()
        .unwrap_or_default()
}

/// Production entry point: reconcile against the standard vault ladder for the
/// current data dir. Call once at boot, right after `Database::open`; an `Err`
/// must stop the boot (its message says what to do).
pub async fn reconcile(config: &mut AppConfig, db: &Database) -> Result<KeyOutcome> {
    let dir = config::config_dir()?;
    let store = KeyStore::standard(&dir);
    reconcile_with(config, db, &store, &dir).await
}

// ── Recovery passphrase (P2) ────────────────────────────────────────────────

/// Minimum recovery-passphrase length. Since the wrapped blob travels in
/// exports, the passphrase is the only barrier against OFFLINE brute-force on a
/// leaked backup. Per modern guidance (NIST 800-63B): length over composition
/// rules — 12+ chars (ideally a few words) with Argon2id puts exhaustive search
/// out of practical reach, while staying memorable. No character-class rules:
/// they yield predictable "Password1!" patterns, not entropy.
pub const MIN_RECOVERY_PASSPHRASE_LEN: usize = 12;

/// Set (or replace) the recovery passphrase: wrap the CURRENT active encryption
/// key under `passphrase` (Argon2id) and persist the blob to the data dir. The
/// returned recovery code is the off-machine copy the user should save — with it
/// + the passphrase, the key survives total loss of the machine/keychain/dir.
///
/// Replacing an existing `recovery.key` requires `current_passphrase` to unwrap
/// it: otherwise any caller could swap the user's recovery for its own.
pub fn set_recovery_passphrase(
    config: &AppConfig,
    passphrase: &str,
    current_passphrase: Option<&str>,
    replace_unverified: bool,
) -> Result<String> {
    let dir = config::config_dir()?;
    set_recovery_passphrase_with(
        &dir,
        config,
        passphrase,
        current_passphrase,
        replace_unverified,
    )
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn set_recovery_passphrase_in(
    dir: &Path,
    config: &AppConfig,
    passphrase: &str,
    current_passphrase: Option<&str>,
) -> Result<String> {
    set_recovery_passphrase_with(dir, config, passphrase, current_passphrase, false)
}

/// The boot's retention rule, applied as soon as a recovery passphrase is
/// stored, so the file copy does not wait for a restart. Only ever releases,
/// and rewrites config.toml itself: `Ok(true)` means the file no longer holds
/// the key. On any error the copy and its report are as before the call.
pub async fn release_disk_copy_if_settled(config: &AppConfig, db: &Database) -> Result<bool> {
    let dir = config::config_dir()?;
    let store = KeyStore::standard(&dir);
    release_disk_copy_if_settled_with(&dir, &store, config, db, || config::save(config)).await
}

async fn release_disk_copy_if_settled_with<F, Fut>(
    dir: &Path,
    store: &KeyStore,
    config: &AppConfig,
    db: &Database,
    save: F,
) -> Result<bool>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    let Some(key) = config.encryption_secret.as_deref() else {
        return Ok(false);
    };
    let holds_key_in_use = config::retained_disk_key(dir)
        .is_some_and(|kept| crate::core::keyvault::same_key(&kept, key));
    if !holds_key_in_use {
        return Ok(false);
    }
    let columns = collect_encrypted_rows(db).await?;
    let copies = store.copies_of(key);
    if !(enough_copies_among(dir, key, copies) && decrypts_every_column(key, &columns)) {
        return Ok(false);
    }
    config::release_disk_key(dir);
    if let Err(e) = save().await {
        // The file was not rewritten: it still holds the key, and says so.
        config::retain_disk_key(dir, key);
        return Err(e.context("config.toml could not be rewritten without the key"));
    }
    let mut reports = REPORTS.lock().unwrap_or_else(|p| p.into_inner());
    let report = reports.entry(dir.to_path_buf()).or_default();
    report.copies = copies;
    report.file_keeps_key = false;
    tracing::info!(
        "keystore: two independent copies of the key remain ({copies} in vaults) and it \
         decrypts every encrypted column — config.toml no longer keeps a copy"
    );
    Ok(true)
}

/// `replace_unverified`: the user confirmed replacing a recovery.key (from
/// before 0.14.3, or one whose passphrase is forgotten) without its passphrase;
/// it is kept and a restore still tries it.
pub(crate) fn set_recovery_passphrase_with(
    dir: &Path,
    config: &AppConfig,
    passphrase: &str,
    current_passphrase: Option<&str>,
    replace_unverified: bool,
) -> Result<String> {
    // Everything that can refuse comes first, so a refused call writes nothing.
    if passphrase.chars().count() < MIN_RECOVERY_PASSPHRASE_LEN {
        anyhow::bail!(
            "Recovery passphrase must be at least {MIN_RECOVERY_PASSPHRASE_LEN} characters \
             (a few words work well)"
        );
    }
    let key_hex = config.encryption_secret.clone().ok_or_else(|| {
        anyhow::anyhow!("no active encryption key to protect (token subsystem is locked?)")
    })?;
    let current = current_passphrase.unwrap_or_default();
    let state = recovery::matches_key(dir, &key_hex);
    // Replaced without the passphrase, the old blob kept: one for ANOTHER key
    // (cannot protect this one), one with a damaged payload (opens nothing),
    // or one predating 0.14.3 when the user confirmed it.
    let replace_kept = current.is_empty()
        && recovery::load_blob(dir).is_some()
        && match state {
            recovery::RecoveryMatch::OtherKey | recovery::RecoveryMatch::Unreadable => true,
            // Forgotten passphrase: replacing loses nothing, the old blob is
            // kept and a restore still tries it.
            recovery::RecoveryMatch::Unverified | recovery::RecoveryMatch::Matches => {
                replace_unverified
            }
            _ => false,
        };
    if replace_kept {
        if let Some(existing) = recovery::load_blob(dir) {
            let kept = recovery::save_previous_blob(dir, &existing)
                .context("keep the replaced recovery.key")?;
            tracing::warn!("keystore: recovery.key ({state:?}) is kept as {kept} and replaced");
        }
    } else if recovery::is_configured(dir) {
        let existing = recovery::load_blob(dir).ok_or_else(|| {
            anyhow::anyhow!(
                "the existing recovery.key cannot be read, so it cannot be replaced from here — \
                 move it out of the Kronn data directory first if you no longer need it"
            )
        })?;
        if current.is_empty() {
            if state == recovery::RecoveryMatch::Unverified {
                anyhow::bail!(
                    "A recovery passphrase from before 0.14.3 is set: enter it, or confirm \
                     replacing it without it (the old file is kept and a restore still tries it)"
                );
            }
            anyhow::bail!(
                "A recovery passphrase is already set: enter the current one to replace it, or \
                 confirm that you forgot it (the old file is kept and a restore still tries it)"
            );
        }
        let Ok(old_key) = recovery::unwrap_key(&existing, current) else {
            anyhow::bail!("The current recovery passphrase is incorrect — nothing was changed");
        };
        // A blob for another key may be the last copy of that key here: keep
        // it (re-encryption reads it) instead of replacing it for good.
        if !crate::core::keyvault::same_key(&old_key, &key_hex) {
            let kept = recovery::save_previous_blob(dir, &existing)
                .context("keep the replaced recovery.key, which wraps another key")?;
            tracing::warn!(
                "keystore: the replaced recovery.key wrapped another key; it is kept as {kept}"
            );
        }
    }
    let blob = recovery::wrap_key(&key_hex, passphrase).map_err(|e| anyhow::anyhow!(e))?;
    recovery::save_blob(dir, &blob).context("persist recovery sidecar")?;
    Ok(recovery::to_code(&blob))
}

/// Recover the encryption key from a passphrase when the token subsystem is
/// locked. The blob comes from a user-pasted `recovery_code` (survives data-dir
/// loss) or, failing that, the local `recovery.key` sidecar. The unwrapped key
/// is accepted ONLY if it actually decrypts existing ciphertext (or there's no
/// ciphertext yet), then set live and mirrored back into the vault ladder.
pub async fn recover_with_passphrase(
    config: &mut AppConfig,
    db: &Database,
    store: &KeyStore,
    passphrase: &str,
    recovery_code: Option<&str>,
    dir: &std::path::Path,
) -> Result<KeyOutcome> {
    let blobs = match recovery_code {
        Some(code) if !code.trim().is_empty() => {
            vec![recovery::from_code(code).map_err(|e| anyhow::anyhow!(e))?]
        }
        // The local recovery.key, then the replaced ones kept beside it (a
        // passphrase replaced without being entered still opens its file).
        _ => {
            let mut all: Vec<_> = recovery::load_blob(dir).into_iter().collect();
            all.extend(recovery::previous_blobs(dir));
            if all.is_empty() {
                anyhow::bail!("no recovery data — provide the recovery code you saved");
            }
            all
        }
    };
    let mut last_error = None;
    let mut opened = Vec::new();
    for blob in &blobs {
        match recovery::unwrap_key(blob, passphrase) {
            Ok(k) => opened.push((blob, k)),
            Err(e) => last_error = Some(e),
        }
    }
    if opened.is_empty() {
        return Err(anyhow::anyhow!(last_error.unwrap_or_default()));
    }
    // Several kept blobs may open with this passphrase: prefer the key in use,
    // then one that decrypts this instance's data.
    let columns = collect_encrypted_rows(db).await?;
    let pick = opened
        .iter()
        .position(|(_, k)| {
            config
                .encryption_secret
                .as_deref()
                .is_some_and(|active| crate::core::keyvault::same_key(active, k))
        })
        .or_else(|| {
            opened.iter().position(|(_, k)| {
                columns
                    .iter()
                    .any(|col| col.sample.iter().any(|enc| decrypts(enc, k)))
            })
        })
        .unwrap_or(0);
    let (blob, key) = opened.swap_remove(pick);
    upgrade_local_blob_fingerprint(dir, blob, &key);

    // Restoring is for a locked instance. On a running one, another key would
    // split the data between two keys; the same key changes nothing.
    if let Some(active) = config.encryption_secret.as_deref() {
        if crate::core::keyvault::same_key(active, &key) {
            return Ok(KeyOutcome::Resolved {
                source: "recovery-passphrase",
            });
        }
        anyhow::bail!(
            "Kronn is not locked: its encryption key is in use and this recovery code wraps \
             another key. Restoring it would split your secrets between two keys. To read secrets \
             imported from another machine, use 'Re-encrypt imported secrets' with that \
             machine's passphrase instead. Nothing was changed."
        );
    }

    // The recovered key must match THIS instance's data (unless there's none).
    if !columns.is_empty()
        && !columns
            .iter()
            .any(|col| col.sample.iter().any(|enc| decrypts(enc, &key)))
    {
        return Err(anyhow::anyhow!(
            "the recovered key does not decrypt this instance's data — wrong recovery code for this Kronn"
        ));
    }

    // Another value config.toml held (kept by the locked boot) is set aside
    // before the key replaces it; if that fails, nothing changes.
    let previous = config::retained_disk_key(dir);
    if let Some(old) = previous
        .as_deref()
        .filter(|old| !crate::core::keyvault::same_key(old, &key))
    {
        let name = set_aside_retired_key(dir, old, &key).context(
            "config.toml holds another value that could not be set aside; nothing was changed",
        )?;
        tracing::warn!("keystore: config.toml held another value; it is kept aside as {name}");
        config::release_disk_key(dir);
    }
    config.encryption_secret = Some(key.clone());
    persist(store, &key);
    let file_keeps_key = !enough_copies(dir, store, &key);
    if file_keeps_key {
        // Same rule as the boot: without two copies, config.toml keeps one.
        config::retain_disk_key(dir, &key);
    }
    if let Err(e) = ensure_durable_copy(dir, store, config, &key) {
        config.encryption_secret = None;
        // A failed restore leaves the file copy as it found it (set aside
        // values are already safe in their own file).
        match previous.filter(|old| crate::core::keyvault::same_key(old, &key)) {
            Some(old) => config::retain_disk_key(dir, &old),
            None => {
                config::release_disk_key(dir);
            }
        }
        return Err(e);
    }
    // The status now describes the restored key, with what the key stores
    // still hold (a stale value is never overwritten, so it still warns).
    let (sources, invalid) = store_sources(store);
    record_report(
        dir,
        &sources,
        Some(&key),
        &invalid,
        store.copies_of(&key),
        file_keeps_key,
    );
    tracing::info!("keystore: encryption key restored from recovery passphrase");
    Ok(KeyOutcome::Resolved {
        source: "recovery-passphrase",
    })
}

/// A pre-0.14.3 `recovery.key` (no fingerprint) that the passphrase just
/// unwrapped gets its fingerprint, so it can count as a verified copy.
fn upgrade_local_blob_fingerprint(dir: &Path, used: &recovery::RecoveryBlob, key_hex: &str) {
    let Some(local) = recovery::load_blob(dir) else {
        return;
    };
    if local.fingerprint.is_some() || local.salt != used.salt || local.wrapped != used.wrapped {
        return;
    }
    if let Ok(fp) = crypto::key_fingerprint_hex(key_hex) {
        let upgraded = recovery::RecoveryBlob {
            fingerprint: Some(fp),
            ..local
        };
        if let Err(e) = recovery::save_blob(dir, &upgraded) {
            tracing::warn!("keystore: could not record the recovery.key fingerprint: {e}");
        }
    }
}

/// File-name prefix of the encrypted rows set aside by [`set_aside_locked_rows`].
pub const LOCKED_SECRETS_PREFIX: &str = "locked-secrets-";

/// What [`set_aside_locked_rows`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetAside {
    /// Owner-only JSON file in the data directory holding every row as it was.
    pub file: String,
    pub rows: usize,
}

/// Every candidate key Kronn can find now: key stores (read strictly: an
/// unreadable one stops the caller), the config.toml value and kept files.
fn every_candidate(dir: &Path, store: &KeyStore) -> Result<Vec<String>> {
    let snapshot = store
        .snapshot()
        .map_err(|failure| KeyBootError::VaultUnreadable {
            vault: failure.vault,
            hint: vault_hint(failure.vault, failure.corrupted),
            error: failure.error,
        })?;
    let mut keys: Vec<String> = snapshot
        .into_iter()
        .filter_map(|(_, v)| v.and_then(|v| crypto::canonical_secret(&v).ok()))
        .collect();
    if let Some(k) = config::retained_disk_key(dir).and_then(|v| crypto::canonical_secret(&v).ok())
    {
        keys.push(k);
    }
    let live = keys.clone();
    keys.extend(file_keys(dir, &live).into_iter().map(|(k, ..)| k));
    keys.dedup();
    Ok(keys)
}

/// Primary-key columns of a registered table (TEXT keys: the rowid is not stable).
fn primary_key(table: &str) -> &'static [&'static str] {
    match table {
        "stored_credentials" => &["kind", "id"],
        "project_github_connections" => &["project_id"],
        _ => &["id"],
    }
}

#[cfg(any(test, feature = "test-support"))]
type SetAsideHook = fn(&rusqlite::Connection);

/// Test seam: runs between reading the rows and removing them.
#[cfg(any(test, feature = "test-support"))]
static SET_ASIDE_HOOK: std::sync::Mutex<Option<(std::path::PathBuf, SetAsideHook)>> =
    std::sync::Mutex::new(None);

/// One row set aside: where it was, its primary key and the copied ciphertext.
struct LockedRow {
    column: EncryptedColumn,
    key: Vec<String>,
    cipher: String,
    row: serde_json::Value,
}

fn json_of_sql(v: rusqlite::types::ValueRef<'_>) -> serde_json::Value {
    use rusqlite::types::ValueRef;
    match v {
        ValueRef::Null => serde_json::Value::Null,
        ValueRef::Integer(n) => n.into(),
        ValueRef::Real(f) => f.into(),
        ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
        ValueRef::Blob(b) => {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode(b).into()
        }
    }
}

/// Key lost for good: copy every encrypted row no known key decrypts into an
/// owner-only `locked-secrets-<ts>.json` (read back), then remove it from the
/// database in one transaction, matched by primary key AND the copied
/// ciphertext (an MCP config keeps its settings and loses only its secret
/// values). Nothing else is touched; [`restore_locked_files`] reads it back.
pub async fn set_aside_locked_rows(
    db: &Database,
    dir: &Path,
    store: &KeyStore,
) -> Result<SetAside> {
    let candidates = every_candidate(dir, store)?;
    let rows: Vec<LockedRow> = db
        .with_conn(move |conn| {
            let mut out = Vec::new();
            for col in ENCRYPTED_COLUMNS {
                let mut stmt = conn.prepare(&format!(
                    "SELECT * FROM {t} WHERE {c} IS NOT NULL AND {c} != ''",
                    t = col.table,
                    c = col.column
                ))?;
                let names: Vec<String> = stmt.column_names().map(|n| n.to_string()).collect();
                let mut q = stmt.query([])?;
                while let Some(row) = q.next()? {
                    let mut obj = serde_json::Map::new();
                    for (i, name) in names.iter().enumerate() {
                        obj.insert(name.clone(), json_of_sql(row.get_ref(i)?));
                    }
                    let cipher = obj
                        .get(col.column)
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    if candidates.iter().any(|k| decrypts(&cipher, k)) {
                        continue;
                    }
                    let key = primary_key(col.table)
                        .iter()
                        .map(|k| {
                            obj.get(*k)
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string()
                        })
                        .collect();
                    out.push(LockedRow {
                        column: *col,
                        key,
                        cipher,
                        row: serde_json::Value::Object(obj),
                    });
                }
            }
            Ok(out)
        })
        .await?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.6fZ");
    let file = format!("{LOCKED_SECRETS_PREFIX}{stamp}.json");
    let doc: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({"table": r.column.table, "column": r.column.column, "row": r.row})
        })
        .collect();
    let content = serde_json::to_string_pretty(&doc).context("serialize the locked rows")?;
    let path = dir.join(&file);
    crate::core::keyvault::write_private_atomic(
        &dir.join(format!(".{file}.tmp")),
        &path,
        content.as_bytes(),
    )
    .with_context(|| format!("write {file}; nothing was removed"))?;
    let back: Vec<serde_json::Value> = serde_json::from_str(
        &std::fs::read_to_string(&path).with_context(|| format!("read back {file}"))?,
    )
    .with_context(|| format!("read back {file}"))?;
    anyhow::ensure!(
        back.len() == rows.len(),
        "{file} did not read back; nothing was removed"
    );
    let count = rows.len();
    let targets: Vec<(EncryptedColumn, Vec<String>, String)> = rows
        .into_iter()
        .map(|r| (r.column, r.key, r.cipher))
        .collect();
    #[cfg(any(test, feature = "test-support"))]
    let hook = SET_ASIDE_HOOK
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .filter(|(d, _)| d == dir)
        .map(|(_, f)| f);
    db.with_conn(move |conn| {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(f) = hook {
            f(conn);
        }
        let tx = conn.unchecked_transaction()?;
        for (col, key, cipher) in &targets {
            let pk = primary_key(col.table);
            let mut clause: Vec<String> = pk
                .iter()
                .enumerate()
                .map(|(i, k)| format!("{k} = ?{}", i + 1))
                .collect();
            clause.push(format!("{} = ?{}", col.column, pk.len() + 1));
            let sql = if col.table == "mcp_configs" {
                format!(
                    "UPDATE {} SET {} = '' WHERE {}",
                    col.table,
                    col.column,
                    clause.join(" AND ")
                )
            } else {
                format!("DELETE FROM {} WHERE {}", col.table, clause.join(" AND "))
            };
            let mut params: Vec<&dyn rusqlite::ToSql> =
                key.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
            params.push(cipher);
            let changed = tx.execute(&sql, params.as_slice())?;
            // The row must still be the one copied; otherwise roll back.
            anyhow::ensure!(
                changed == 1,
                "the data changed while it was being set aside; nothing was removed, retry"
            );
        }
        tx.commit()?;
        Ok(())
    })
    .await
    .map_err(|e| {
        // Every row is still in the database: the copy is not a set-aside.
        let mut unused = path.clone().into_os_string();
        unused.push(".unused");
        let _ = std::fs::rename(&path, &unused);
        e.context(format!(
            "remove the locked rows; nothing was removed and {file} was renamed .unused"
        ))
    })?;
    tracing::warn!("keystore: {count} encrypted row(s) no key decrypts were set aside in {file}");
    Ok(SetAside { file, rows: count })
}

/// The `locked-secrets-*.json` files not yet restored, sorted.
fn locked_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .is_some_and(|n| n.starts_with(LOCKED_SECRETS_PREFIX) && n.ends_with(".json"))
        })
        .collect();
    out.sort();
    out
}

/// Rows still waiting in `locked-secrets-*.json` files.
pub fn locked_file_rows(dir: &Path) -> usize {
    locked_files(dir)
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .filter_map(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok())
        .map(|v| v.len())
        .sum()
}

/// Put back the rows of every `locked-secrets-*.json` that one of `keys`
/// decrypts, re-encrypted under `to_hex`: an MCP config only while its secret
/// is still empty, any other row only when its primary key is absent. One
/// transaction per file with read-back; a file whose rows are all back (or
/// present again) is renamed `.restored`. Returns the rows put back.
pub async fn restore_locked_files(
    db: &Database,
    dir: &Path,
    keys: &[String],
    to_hex: &str,
) -> Result<LockedRestore> {
    let to = crypto::parse_secret(to_hex).map_err(anyhow::Error::msg)?;
    let parsed: Vec<_> = keys
        .iter()
        .filter_map(|k| Some((k.clone(), crypto::parse_secret(k).ok()?)))
        .collect();
    let enrolled = enrolled_in(dir);
    let mut out = LockedRestore::default();
    for path in locked_files(dir) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        // One unreadable file is reported and skipped, never a stop for the others.
        let entries: Vec<serde_json::Value> = match std::fs::read_to_string(&path)
            .map_err(anyhow::Error::from)
            .and_then(|t| serde_json::from_str(&t).map_err(anyhow::Error::from))
        {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("keystore: {name} cannot be read ({e:#}); it is kept as it is");
                out.unreadable_files += 1;
                continue;
            }
        };
        let mut undecryptable = 0;
        // (column, row object, new ciphertext, plaintext, the key that read it)
        let mut prepared = Vec::new();
        for entry in entries {
            let Some(col) = ENCRYPTED_COLUMNS.iter().find(|c| {
                entry["table"].as_str() == Some(c.table)
                    && entry["column"].as_str() == Some(c.column)
            }) else {
                undecryptable += 1;
                continue;
            };
            let Some(row) = entry["row"].as_object().cloned() else {
                undecryptable += 1;
                continue;
            };
            let cipher = row
                .get(col.column)
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            match parsed
                .iter()
                .find_map(|(hex, k)| Some((hex.clone(), crypto::decrypt(cipher, k).ok()?)))
            {
                Some((from, plain)) => {
                    let fresh = crypto::encrypt(&plain, &to).map_err(anyhow::Error::msg)?;
                    prepared.push((*col, row, fresh, plain, from));
                }
                None => undecryptable += 1,
            }
        }
        if prepared.is_empty() && undecryptable > 0 {
            continue;
        }
        let to_read = to;
        let to_hex = to_hex.to_string();
        let (put_back, unsettled, credentials, invalid_env) = db
            .with_conn(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let (mut put_back, mut unsettled) = (0usize, 0usize);
                let mut credentials: Vec<(String, String)> = Vec::new();
                let mut invalid_env: Vec<String> = Vec::new();
                for (col, row, fresh, plain, from) in &prepared {
                    let pk = primary_key(col.table);
                    let key: Vec<String> = pk
                        .iter()
                        .map(|k| {
                            row.get(*k)
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string()
                        })
                        .collect();
                    let where_pk: Vec<String> = pk
                        .iter()
                        .enumerate()
                        .map(|(i, k)| format!("{k} = ?{}", i + 1))
                        .collect();
                    let key_params: Vec<&dyn rusqlite::ToSql> =
                        key.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
                    let wrote = if col.table == "mcp_configs" {
                        let mut params = vec![fresh as &dyn rusqlite::ToSql];
                        params.extend(key_params.iter().copied());
                        let shifted: Vec<String> = pk
                            .iter()
                            .enumerate()
                            .map(|(i, k)| format!("{k} = ?{}", i + 2))
                            .collect();
                        tx.execute(
                            &format!(
                                "UPDATE {} SET {} = ?1 WHERE {} AND ({c} IS NULL OR {c} = '')",
                                col.table,
                                col.column,
                                shifted.join(" AND "),
                                c = col.column
                            ),
                            params.as_slice(),
                        )? == 1
                    } else {
                        let present: i64 = tx.query_row(
                            &format!(
                                "SELECT COUNT(*) FROM {} WHERE {}",
                                col.table,
                                where_pk.join(" AND ")
                            ),
                            key_params.as_slice(),
                            |r| r.get(0),
                        )?;
                        if present > 0 {
                            false
                        } else {
                            // Only columns the table really has.
                            let mut stmt =
                                tx.prepare(&format!("PRAGMA table_info({})", col.table))?;
                            let real: Vec<String> = stmt
                                .query_map([], |r| r.get::<_, String>(1))?
                                .collect::<rusqlite::Result<_>>()?;
                            let cols: Vec<&String> =
                                row.keys().filter(|k| real.contains(k)).collect();
                            let values: Vec<rusqlite::types::Value> = cols
                                .iter()
                                .map(|k| {
                                    use rusqlite::types::Value;
                                    if k.as_str() == col.column {
                                        return Value::Text(fresh.clone());
                                    }
                                    match &row[k.as_str()] {
                                        serde_json::Value::Null => Value::Null,
                                        serde_json::Value::Bool(b) => Value::Integer(*b as i64),
                                        serde_json::Value::Number(n) => {
                                            n.as_i64().map(Value::Integer).unwrap_or_else(|| {
                                                Value::Real(n.as_f64().unwrap_or(0.0))
                                            })
                                        }
                                        serde_json::Value::String(s) => Value::Text(s.clone()),
                                        other => Value::Text(other.to_string()),
                                    }
                                })
                                .collect();
                            let marks: Vec<String> =
                                (1..=cols.len()).map(|i| format!("?{i}")).collect();
                            let names: Vec<&str> = cols.iter().map(|c| c.as_str()).collect();
                            match tx.execute(
                                &format!(
                                    "INSERT INTO {} ({}) VALUES ({})",
                                    col.table,
                                    names.join(", "),
                                    marks.join(", ")
                                ),
                                rusqlite::params_from_iter(values.iter()),
                            ) {
                                Ok(_) => true,
                                // A row whose parent is gone (a deleted project)
                                // stays in the file; any other error stops.
                                Err(rusqlite::Error::SqliteFailure(e, _))
                                    if e.code == rusqlite::ErrorCode::ConstraintViolation =>
                                {
                                    unsettled += 1;
                                    continue;
                                }
                                Err(e) => return Err(e.into()),
                            }
                        }
                    };
                    if !wrote {
                        continue;
                    }
                    let back: String = tx.query_row(
                        &format!(
                            "SELECT {} FROM {} WHERE {}",
                            col.column,
                            col.table,
                            where_pk.join(" AND ")
                        ),
                        key_params.as_slice(),
                        |r| r.get(0),
                    )?;
                    anyhow::ensure!(
                        crypto::decrypt(&back, &to_read).ok().as_deref() == Some(plain.as_str()),
                        "a restored row did not read back; nothing was restored"
                    );
                    put_back += 1;
                    if col.table == "stored_credentials" {
                        credentials.push((key[0].clone(), key[1].clone()));
                    }
                    // KT-2355: a plugin's approval came back with it, never stamped while away;
                    // one whose env no launch may carry is named, as a key flow names it.
                    if col.table == "mcp_configs" {
                        let invalid = serde_json::from_str(plain)
                            .ok()
                            .and_then(|env| crate::core::plugin_launch::check_env(&env).err());
                        match invalid {
                            Some(invalid) => {
                                let label = row.get("label").and_then(|v| v.as_str());
                                let label = label.unwrap_or(key[0].as_str());
                                invalid_env.push(format!("Plugin \"{label}\": {invalid}"));
                            }
                            None => {
                                crate::db::mcps::remark_restored_launch(
                                    &tx, &key[0], from, &to_hex, enrolled,
                                )?;
                            }
                        }
                    }
                }
                crate::db::mcps::rehash_configs(&tx, &to_hex)?;
                tx.commit()?;
                Ok((put_back, unsettled, credentials, invalid_env))
            })
            .await
            .with_context(|| format!("restore the rows kept in {name}"))?;
        out.rows += put_back;
        out.credentials.extend(credentials);
        out.invalid_env.extend(invalid_env);
        // Renamed by the caller once the restored rows are loaded.
        if undecryptable == 0 && unsettled == 0 {
            out.files_done.push(path.clone());
        }
        tracing::info!("keystore: {put_back} row(s) put back from {name}");
    }
    Ok(out)
}

/// What [`restore_locked_files`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LockedRestore {
    /// Rows put back under the key in use.
    pub rows: usize,
    /// (kind, id) of the stored credentials among them.
    pub credentials: Vec<(String, String)>,
    /// Files whose rows are all back: to rename once those rows are loaded.
    pub files_done: Vec<std::path::PathBuf>,
    /// Files that could not be read or parsed (kept, reported).
    pub unreadable_files: usize,
    /// Plugins put back whose env no launch may carry: named, never approved.
    pub invalid_env: Vec<String>,
}

/// Rename the files whose rows are all back to `<name>.restored`.
pub fn mark_locked_files_restored(files: &[std::path::PathBuf]) {
    for path in files {
        let mut done = path.clone().into_os_string();
        done.push(".restored");
        if let Err(e) = std::fs::rename(path, &done) {
            tracing::warn!("keystore: {} restored but not renamed: {e}", path.display());
        }
    }
}

/// What [`reencrypt_rows`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reencrypted {
    /// Rows moved from the old key to the new one.
    pub rewritten: usize,
    /// Rows already under the new key, left as they are.
    pub already_current: usize,
    /// Rows neither key decrypts, left as they are.
    pub untouched: usize,
    /// Rows put back from `locked-secrets-*.json` files.
    pub restored_from_files: usize,
    /// The detail of that restore (files to rename once loaded).
    pub locked: LockedRestore,
    /// Plugins made readable whose env no launch may carry: named, never
    /// approved, as a restore reports them (KT-2355).
    pub invalid_env: Vec<String>,
}

/// Whether the authenticator record in `dir` asks a human for a launch a key
/// flow makes readable (KT-2355); an unreadable record does.
fn enrolled_in(dir: &Path) -> bool {
    crate::core::trust_proof::treat_as_enrolled(Some(dir))
}

/// Re-encrypt every registered-column row that `from_hex` decrypts under
/// `to_hex`, in one transaction. Each rewritten row is read back and must
/// decrypt under `to_hex` to the same plaintext before the commit; rows the new
/// key already decrypts, or neither key does, are never written. With no
/// authenticator `enrolled`, each plugin launch it makes readable is approved
/// as it stands, as every write approves its own then (KT-2355); one whose env
/// no launch may carry is reported instead.
pub async fn reencrypt_rows(
    db: &Database,
    from_hex: &str,
    to_hex: &str,
    enrolled: bool,
) -> Result<Reencrypted> {
    let from = crypto::parse_secret(from_hex).map_err(anyhow::Error::msg)?;
    let to = crypto::parse_secret(to_hex).map_err(anyhow::Error::msg)?;
    if from == to {
        anyhow::bail!("the source and target keys are the same");
    }
    let (from_hex, to_hex) = (from_hex.to_string(), to_hex.to_string());
    db.with_conn(move |conn| {
        let tx = conn.unchecked_transaction()?;
        let mut report = Reencrypted::default();
        let mut readable_configs: Vec<i64> = Vec::new();
        for col in ENCRYPTED_COLUMNS {
            let rows: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(&format!(
                    "SELECT rowid, {c} FROM {t} WHERE {c} IS NOT NULL AND {c} != ''",
                    c = col.column,
                    t = col.table
                ))?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };
            for (rowid, enc) in rows {
                if crypto::decrypt(&enc, &to).is_ok() {
                    report.already_current += 1;
                    continue;
                }
                let Ok(plain) = crypto::decrypt(&enc, &from) else {
                    report.untouched += 1;
                    continue;
                };
                let fresh = crypto::encrypt(&plain, &to).map_err(anyhow::Error::msg)?;
                tx.execute(
                    &format!("UPDATE {} SET {} = ?1 WHERE rowid = ?2", col.table, col.column),
                    rusqlite::params![fresh, rowid],
                )?;
                let back: String = tx.query_row(
                    &format!("SELECT {} FROM {} WHERE rowid = ?1", col.column, col.table),
                    [rowid],
                    |r| r.get(0),
                )?;
                if crypto::decrypt(&back, &to).ok().as_deref() != Some(plain.as_str()) {
                    anyhow::bail!(
                        "{}.{} row {rowid} did not read back under the new key; nothing was changed",
                        col.table,
                        col.column
                    );
                }
                report.rewritten += 1;
                if col.table == "mcp_configs" {
                    readable_configs.push(rowid);
                }
            }
        }
        // Hashes are keyed by the instance key: rows readable now get theirs (KT-2333).
        crate::db::mcps::rehash_configs(&tx, &to_hex)?;
        // So are launch approvals: each follows its launch to the new key (KT-2355).
        crate::db::mcps::rekey_launch_approvals(&tx, &from_hex, &to_hex)?;
        for rowid in readable_configs {
            let (id, label, sealed): (String, String, String) = tx.query_row(
                "SELECT id, label, env_encrypted FROM mcp_configs WHERE rowid = ?1",
                [rowid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let env = crate::db::mcps::decrypt_env(&sealed, &to_hex).ok();
            if let Some(invalid) = env
                .as_ref()
                .and_then(|env| crate::core::plugin_launch::check_env(env).err())
            {
                report.invalid_env.push(format!("Plugin \"{label}\": {invalid}"));
                continue;
            }
            if !enrolled {
                crate::db::mcps::approve_current_launch(&tx, &id, &to_hex)?;
            }
        }
        tx.commit()?;
        Ok(report)
    })
    .await
}

/// Re-encrypt secrets imported from another machine under this instance's key,
/// using that machine's recovery passphrase. The instance key never changes.
/// The blob comes from `recovery_code` or, failing that, the newest imported one.
pub async fn reencrypt_imported(
    config: &AppConfig,
    db: &Database,
    passphrase: &str,
    recovery_code: Option<&str>,
    dir: &Path,
) -> Result<Reencrypted> {
    reencrypt_imported_with(
        config,
        db,
        passphrase,
        recovery_code,
        dir,
        &KeyStore::standard(dir),
    )
    .await
}

/// [`reencrypt_imported`] against a given key store ladder (tests).
pub async fn reencrypt_imported_with(
    config: &AppConfig,
    db: &Database,
    passphrase: &str,
    recovery_code: Option<&str>,
    dir: &Path,
    store: &KeyStore,
) -> Result<Reencrypted> {
    let active = config.encryption_secret.as_deref().ok_or_else(|| {
        anyhow::anyhow!(
            "Kronn is locked: restore its own key first (Settings → Recovery), then re-encrypt \
             the imported secrets"
        )
    })?;
    // A pasted code, else every blob kept here: imported ones, replaced ones,
    // and the local recovery.key (rows may sit under an older local key).
    let candidates: Vec<recovery::RecoveryBlob> = match recovery_code {
        Some(code) if !code.trim().is_empty() => {
            vec![recovery::from_code(code).map_err(|e| anyhow::anyhow!(e))?]
        }
        _ => recovery::imported_blobs(dir)
            .into_iter()
            .chain(recovery::previous_blobs(dir))
            .chain(recovery::load_blob(dir))
            .collect(),
    };
    if candidates.is_empty() {
        anyhow::bail!("no imported recovery data — paste the source machine's recovery code");
    }
    let mut sources: Vec<String> = Vec::new();
    let mut unwrapped_any = false;
    for blob in &candidates {
        if let Ok(key) = recovery::unwrap_key(blob, passphrase) {
            unwrapped_any = true;
            if !crate::core::keyvault::same_key(&key, active) && !sources.contains(&key) {
                sources.push(key);
            }
        }
    }
    if !unwrapped_any {
        anyhow::bail!("Wrong recovery passphrase for the imported data");
    }
    let mut total = Reencrypted::default();
    for source in &sources {
        let pass = reencrypt_rows(db, source, active, enrolled_in(dir)).await?;
        total.rewritten += pass.rewritten;
        total.invalid_env.extend(pass.invalid_env);
    }
    // Rows set aside when a key was given up come back with any key found
    // since: the unwrapped ones, the key stores and the kept files.
    let mut keys = sources.clone();
    // An unreadable key store is reported, never silently treated as empty.
    keys.extend(every_candidate(dir, store)?);
    total.locked = restore_locked_files(db, dir, &keys, active).await?;
    total.restored_from_files = total.locked.rows;
    total
        .invalid_env
        .extend(total.locked.invalid_env.iter().cloned());
    // Counted once over every row after all passes, so nothing is counted twice.
    let columns = collect_encrypted_rows(db).await?;
    let rows: usize = columns.iter().map(|c| c.total).sum();
    let current: usize = columns
        .iter()
        .map(|c| c.sample.iter().filter(|enc| decrypts(enc, active)).count())
        .sum();
    total.already_current = current.saturating_sub(total.rewritten);
    total.untouched = rows - current;
    tracing::info!("keystore: imported secrets re-encrypted under this instance's key: {total:?}");
    Ok(total)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::core::keyvault::KeyVault;
    use crate::db::mcps;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// A vault that always holds one fixed value — enough to drive `reconcile_with`.
    struct FixedVault {
        name: &'static str,
        val: String,
    }
    impl KeyVault for FixedVault {
        fn name(&self) -> &'static str {
            self.name
        }
        fn retrieve(&self) -> Result<Option<String>> {
            Ok(Some(self.val.clone()))
        }
        fn store(&self, _secret: &str) -> Result<()> {
            Ok(())
        }
    }

    fn encrypt_row(secret: &str, k: &str, v: &str) -> String {
        let mut env = HashMap::new();
        env.insert(k.to_string(), v.to_string());
        mcps::encrypt_env(&env, secret).unwrap()
    }

    /// Rows of the MCP column only, the shape `decide` used to receive.
    fn mcp_rows(rows: &[String]) -> Vec<ColumnRows> {
        if rows.is_empty() {
            return Vec::new();
        }
        vec![ColumnRows {
            column: ENCRYPTED_COLUMNS[0],
            total: rows.len(),
            sample: rows.to_vec(),
        }]
    }

    // ── decide(): the pure incident-proof core ──────────────────────────────

    #[test]
    fn empty_db_no_candidate_mints() {
        assert!(matches!(decide(&[], &mcp_rows(&[])), Decision::Mint));
    }

    #[test]
    fn empty_db_adopts_first_candidate() {
        match decide(&[("KKKK".into(), "keychain")], &mcp_rows(&[])) {
            Decision::Adopt(k, src) => {
                assert_eq!(k, "KKKK");
                assert_eq!(src, "keychain");
            }
            other => panic!("expected Adopt, got {other:?}"),
        }
    }

    /// THE incident regression: tokens were encrypted under key K, config.toml
    /// lost the key, but the vault (sidecar/keychain) still holds K → must
    /// resolve K by decrypt self-test, NOT mint over the data.
    #[test]
    fn rows_exist_and_vault_key_decrypts_is_accepted() {
        let k = crypto::generate_secret();
        let rows = vec![encrypt_row(&k, "TOKEN", "s3cr3t")];
        match decide(&[(k.clone(), "sidecar")], &mcp_rows(&rows)) {
            Decision::Accept(key, src) => {
                assert_eq!(key, k);
                assert_eq!(src, "sidecar");
            }
            other => panic!("expected Accept, got {other:?}"),
        }
    }

    #[test]
    fn accept_skips_wrong_candidate_and_picks_the_decrypting_one() {
        let k = crypto::generate_secret();
        let wrong = crypto::generate_secret();
        let rows = vec![encrypt_row(&k, "A", "b")];
        // wrong is higher priority but doesn't decrypt → must be skipped.
        let cands = vec![(wrong, "env"), (k.clone(), "sidecar")];
        match decide(&cands, &mcp_rows(&rows)) {
            Decision::Accept(key, src) => {
                assert_eq!(key, k);
                assert_eq!(src, "sidecar");
            }
            other => panic!("expected Accept(sidecar), got {other:?}"),
        }
    }

    /// I1: rows exist, only a WRONG key (and nothing else) is available → LOCK,
    /// never mint, and `decide` never mutates the ciphertext.
    #[test]
    fn rows_exist_and_nothing_decrypts_locks_without_touching_data() {
        let k = crypto::generate_secret();
        let wrong = crypto::generate_secret();
        let enc = encrypt_row(&k, "TOKEN", "s3cr3t");
        let rows = vec![enc.clone()];
        match decide(&[(wrong, "legacy-config")], &mcp_rows(&rows)) {
            Decision::Lock(n) => assert_eq!(n, 1),
            other => panic!("expected Lock, got {other:?}"),
        }
        assert_eq!(rows[0], enc, "decide must never mutate ciphertext");
    }

    #[test]
    fn rows_exist_and_no_candidate_at_all_locks() {
        let k = crypto::generate_secret();
        let rows = vec![encrypt_row(&k, "T", "v")];
        assert!(matches!(decide(&[], &mcp_rows(&rows)), Decision::Lock(1)));
    }

    // ── reconcile_with(): end-to-end wiring against a real in-memory DB ──────

    #[tokio::test]
    async fn reconcile_resolves_orphaned_rows_from_vault_and_never_rewrites_ciphertext() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let enc = encrypt_row(&k, "TOKEN", "s3cr3t");
        let enc_for_insert = enc.clone();
        db.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO mcp_servers (id, name, transport) VALUES ('s1','t','stdio')",
                [],
            )?;
            conn.execute(
                "INSERT INTO mcp_configs (id, server_id, label, env_encrypted, env_keys_json) \
                 VALUES ('c1','s1','t', ?1, '[\"TOKEN\"]')",
                [enc_for_insert],
            )?;
            Ok(())
        })
        .await
        .unwrap();

        // config.toml lost the key; the vault (mock "sidecar") still holds K.
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let store = KeyStore::from_vaults(vec![Box::new(FixedVault {
            name: "sidecar",
            val: k.clone(),
        })]);

        let tmp = tempfile::tempdir().unwrap();
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Resolved { source: "sidecar" });
        assert_eq!(
            cfg.encryption_secret.as_deref(),
            Some(k.as_str()),
            "reconcile must set the resolved key in the live config"
        );

        // The ciphertext row must be byte-identical — reconcile never rewrites it.
        let after = db
            .with_conn(|conn| Ok(mcps::list_configs(conn)?[0].env_encrypted.clone()))
            .await
            .unwrap();
        assert_eq!(
            after, enc,
            "reconcile must not rewrite ciphertext (orphans == 0)"
        );
    }

    /// A stored GitHub token is encrypted data too: with only that row and a
    /// key that does not decrypt it, reconcile locks instead of minting.
    #[tokio::test]
    async fn a_stored_github_token_alone_prevents_minting_over_it() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let cipher =
            crate::core::github_connection::encrypt_stored_token("github_pat_x", &k).unwrap();
        db.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at) \
                 VALUES ('p1', 'p1', '/nowhere', datetime('now'), datetime('now'))",
                [],
            )?;
            crate::db::github_connections::set_mode(
                conn,
                "p1",
                crate::models::GithubConnectionMode::StoredToken,
                Some(&cipher),
            )
        })
        .await
        .unwrap();

        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let wrong = KeyStore::from_vaults(vec![Box::new(FixedVault {
            name: "sidecar",
            val: crypto::generate_secret(),
        })]);
        let tmp = tempfile::tempdir().unwrap();
        let outcome = reconcile_with(&mut cfg, &db, &wrong, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Locked { encrypted_rows: 1 });

        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let right = KeyStore::from_vaults(vec![Box::new(FixedVault {
            name: "sidecar",
            val: k.clone(),
        })]);
        let outcome = reconcile_with(&mut cfg, &db, &right, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Resolved { source: "sidecar" });
    }

    #[tokio::test]
    async fn reconcile_adopts_vault_key_on_empty_db_and_mirrors_it() {
        // Empty DB (no rows to validate against) + a key in the vault → Adopt it
        // (not mint a new one), set it live, and mirror it back.
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let store = KeyStore::from_vaults(vec![Box::new(FixedVault {
            name: "keychain",
            val: k.clone(),
        })]);

        let tmp = tempfile::tempdir().unwrap();
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Resolved { source: "keychain" });
        assert_eq!(cfg.encryption_secret.as_deref(), Some(k.as_str()));
    }

    /// I11: minting must still succeed and set the key even when NO vault can
    /// store it (WSL/Docker with no keychain + unwritable sidecar) — the "no
    /// durable backup" branch warns loudly but never fails the boot.
    #[tokio::test]
    async fn reconcile_mints_even_when_no_vault_can_store_the_backup() {
        struct FailStore;
        impl KeyVault for FailStore {
            fn name(&self) -> &'static str {
                "failstore"
            }
            fn retrieve(&self) -> Result<Option<String>> {
                Ok(None)
            }
            fn store(&self, _s: &str) -> Result<()> {
                anyhow::bail!("no writable backup medium")
            }
        }
        let db = Database::open_in_memory().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let store = KeyStore::from_vaults(vec![Box::new(FailStore)]);

        let tmp = tempfile::tempdir().unwrap();
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Minted);
        assert!(
            cfg.encryption_secret.is_some(),
            "mint sets the key even if backup fails"
        );
    }

    #[tokio::test]
    async fn reconcile_mints_on_a_truly_empty_db() {
        let db = Database::open_in_memory().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        // No vault holds a key, no rows exist → mint.
        let store = KeyStore::from_vaults(vec![]);
        let tmp = tempfile::tempdir().unwrap();
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Minted);
        assert!(
            cfg.encryption_secret.is_some(),
            "a fresh key must be set on an empty install"
        );
    }

    #[tokio::test]
    async fn reconcile_locks_when_rows_exist_but_no_key_decrypts() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let enc = encrypt_row(&k, "TOKEN", "s3cr3t");
        let enc_for_insert = enc.clone();
        db.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO mcp_servers (id, name, transport) VALUES ('s1','t','stdio')",
                [],
            )?;
            conn.execute(
                "INSERT INTO mcp_configs (id, server_id, label, env_encrypted, env_keys_json) \
                 VALUES ('c1','s1','t', ?1, '[\"TOKEN\"]')",
                [enc_for_insert],
            )?;
            Ok(())
        })
        .await
        .unwrap();

        // Only a WRONG key is available anywhere.
        let wrong = crypto::generate_secret();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(wrong.clone());
        let store = KeyStore::from_vaults(vec![]);

        let tmp = tempfile::tempdir().unwrap();
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Locked { encrypted_rows: 1 });
        // Fail closed: no key in memory, ciphertext untouched.
        assert!(
            cfg.encryption_secret.is_none(),
            "a wrong key must not stay live"
        );
        let after = db
            .with_conn(|conn| Ok(mcps::list_configs(conn)?[0].env_encrypted.clone()))
            .await
            .unwrap();
        assert_eq!(after, enc, "locked state must not touch ciphertext");
    }

    // ── recovery passphrase integration ─────────────────────────────────────

    /// Seed a DB with one config whose env is encrypted under `secret`.
    async fn seed_row(db: &Database, secret: &str) {
        let enc = encrypt_row(secret, "TOKEN", "s3cr3t");
        db.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO mcp_servers (id, name, transport) VALUES ('s1','t','stdio')",
                [],
            )?;
            conn.execute(
                "INSERT INTO mcp_configs (id, server_id, label, env_encrypted, env_keys_json) \
                 VALUES ('c1','s1','t', ?1, '[\"TOKEN\"]')",
                [enc],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    }

    #[test]
    fn set_recovery_passphrase_enforces_min_length() {
        // The blob travels in exports → the passphrase is the only barrier
        // against offline brute-force. Backend must enforce, not just the UI.
        let cfg = config::default_config();
        let dir = tempfile::tempdir().unwrap();
        let err = set_recovery_passphrase_in(dir.path(), &cfg, "short-pass", None).unwrap_err();
        assert!(err.to_string().contains("at least 12"), "unexpected: {err}");
        // Restore, by contrast, must accept ANY passphrase (whatever was set
        // before the policy existed) — enforced only at set-time.
    }

    #[tokio::test]
    async fn recover_via_code_restores_a_locked_key() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;

        // The user saved this recovery code earlier (wrap of K under a passphrase).
        let code = recovery::to_code(&recovery::wrap_key(&k, "my-pass").unwrap());

        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None; // locked
        let store = KeyStore::from_vaults(vec![]);

        let outcome =
            recover_with_passphrase(&mut cfg, &db, &store, "my-pass", Some(&code), dir.path())
                .await
                .unwrap();
        assert_eq!(
            outcome,
            KeyOutcome::Resolved {
                source: "recovery-passphrase"
            }
        );
        assert_eq!(
            cfg.encryption_secret.as_deref(),
            Some(k.as_str()),
            "key restored live"
        );
    }

    #[tokio::test]
    async fn recover_via_sidecar_when_no_code_pasted() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;

        let dir = tempfile::tempdir().unwrap();
        recovery::save_blob(dir.path(), &recovery::wrap_key(&k, "pw").unwrap()).unwrap();

        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let store = KeyStore::from_vaults(vec![]);

        let outcome = recover_with_passphrase(&mut cfg, &db, &store, "pw", None, dir.path())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            KeyOutcome::Resolved {
                source: "recovery-passphrase"
            }
        );
        assert_eq!(cfg.encryption_secret.as_deref(), Some(k.as_str()));
    }

    #[tokio::test]
    async fn recover_rejects_wrong_passphrase() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let code = recovery::to_code(&recovery::wrap_key(&k, "right").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let store = KeyStore::from_vaults(vec![]);

        let res =
            recover_with_passphrase(&mut cfg, &db, &store, "wrong", Some(&code), dir.path()).await;
        assert!(res.is_err(), "wrong passphrase must not recover");
        assert!(
            cfg.encryption_secret.is_none(),
            "no key set on failed recovery"
        );
    }

    #[tokio::test]
    async fn recover_rejects_key_that_does_not_match_this_instance() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        // A recovery code for a DIFFERENT key (another Kronn) unwraps fine but
        // must be refused because it doesn't decrypt THIS instance's data.
        let other = crypto::generate_secret();
        let code = recovery::to_code(&recovery::wrap_key(&other, "pw").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let store = KeyStore::from_vaults(vec![]);

        let res =
            recover_with_passphrase(&mut cfg, &db, &store, "pw", Some(&code), dir.path()).await;
        assert!(
            res.is_err(),
            "a key that can't decrypt this instance's data must be refused"
        );
    }

    // ── KT-1007: every encrypted column, vault errors, config.toml copy ──────

    /// A vault whose read always fails while holding a value, and that records
    /// any write: a denied keychain prompt.
    struct DeniedVault {
        writes: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl KeyVault for DeniedVault {
        fn name(&self) -> &'static str {
            "keychain"
        }
        fn retrieve(&self) -> Result<Option<String>> {
            Err(crate::core::keyvault::VaultError::Denied("user denied the prompt".into()).into())
        }
        fn store(&self, secret: &str) -> Result<()> {
            self.writes.lock().unwrap().push(secret.to_string());
            Ok(())
        }
    }

    /// Writable in-memory vault that can be inspected afterwards.
    struct MemVault {
        name: &'static str,
        val: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    }
    impl KeyVault for MemVault {
        fn name(&self) -> &'static str {
            self.name
        }
        fn retrieve(&self) -> Result<Option<String>> {
            Ok(self.val.lock().unwrap().clone())
        }
        fn store(&self, secret: &str) -> Result<()> {
            *self.val.lock().unwrap() = Some(secret.to_string());
            Ok(())
        }
    }

    fn mem_vault(
        name: &'static str,
        val: Option<&str>,
    ) -> (
        Box<dyn KeyVault>,
        std::sync::Arc<std::sync::Mutex<Option<String>>>,
    ) {
        let cell = std::sync::Arc::new(std::sync::Mutex::new(val.map(str::to_string)));
        (
            Box::new(MemVault {
                name,
                val: cell.clone(),
            }),
            cell,
        )
    }

    // Each read may see a different value. In these scenarios no vault is
    // empty at mirror time, so even an attempted write is a regression.
    struct BootVault {
        name: &'static str,
        reads: Arc<AtomicUsize>,
        value: Box<dyn Fn(usize) -> Result<Option<String>> + Send + Sync>,
    }

    impl KeyVault for BootVault {
        fn name(&self) -> &'static str {
            self.name
        }
        fn retrieve(&self) -> Result<Option<String>> {
            (self.value)(self.reads.fetch_add(1, Ordering::Relaxed) + 1)
        }
        fn store(&self, _: &str) -> Result<()> {
            panic!("unexpected write to {}", self.name)
        }
    }

    fn boot_vault(
        name: &'static str,
        value: impl Fn(usize) -> Result<Option<String>> + Send + Sync + 'static,
    ) -> (Box<dyn KeyVault>, Arc<AtomicUsize>) {
        let reads = Arc::new(AtomicUsize::new(0));
        let vault = BootVault {
            name,
            reads: reads.clone(),
            value: Box::new(value),
        };
        (Box::new(vault), reads)
    }

    #[tokio::test]
    async fn boot_reads_each_matching_vault_four_times() {
        let db = Database::open_in_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let key = crypto::generate_secret();
        seed_row(&db, &key).await;
        let copy = key.clone();
        let (chain, chain_reads) = boot_vault("keychain", move |_| Ok(Some(key.clone())));
        let (file, file_reads) = boot_vault("sidecar", move |_| Ok(Some(copy.clone())));
        let store = KeyStore::from_vaults(vec![chain, file]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;

        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();

        assert_eq!(chain_reads.load(Ordering::Relaxed), 4);
        assert_eq!(file_reads.load(Ordering::Relaxed), 4);
        let report = boot_report(tmp.path());
        assert_eq!(report.copies, 2);
        assert!(!report.file_keeps_key);
    }

    #[tokio::test]
    async fn boot_reads_again_before_writing_an_initially_empty_vault() {
        let db = Database::open_in_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let key = crypto::generate_secret();
        let other = crypto::generate_secret();
        let (chain, _) = boot_vault("keychain", move |n| Ok((n > 1).then(|| other.clone())));
        let (file, _) = mem_vault("sidecar", Some(&key));
        let store = KeyStore::from_vaults(vec![chain, file]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;

        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();

        let report = boot_report(tmp.path());
        assert_eq!(report.copies, 1);
        assert!(report.file_keeps_key);
    }

    #[tokio::test]
    async fn boot_reads_back_durability_even_after_two_copies_were_seen() {
        let db = Database::open_in_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let key = crypto::generate_secret();
        // Both vaults lose the key after the retention decision. Only the
        // verified config.toml fallback can make this boot safe.
        let vault = |name| {
            let copy = key.clone();
            boot_vault(name, move |n| Ok((n < 4).then(|| copy.clone()))).0
        };
        let store = KeyStore::from_vaults(vec![vault("keychain"), vault("sidecar")]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;

        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();

        let report = boot_report(tmp.path());
        assert_eq!(report.copies, 0);
        assert!(report.file_keeps_key);
        let disk = config::read_disk_key(tmp.path()).unwrap().unwrap();
        assert!(crate::core::keyvault::same_key(&disk, &key));
    }

    async fn seed_snapshot(db: &Database, secret: &str) {
        let key = crypto::parse_secret(secret).unwrap();
        let enc = crypto::encrypt("{\"TOKEN\":\"v\"}", &key).unwrap();
        db.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO execution_variable_snapshots (id, run_kind, run_id, environment_ref, resolved_at, retention_days, values_encrypted, fingerprint, provenance_json) \
                 VALUES ('snap1', 'workflow', 'run1', 'default', '2026-10-01T00:00:00Z', 30, ?1, 'fp', '[]')",
                [enc],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    }

    async fn seed_credential(db: &Database, secret: &str) {
        let key = crypto::parse_secret(secret).unwrap();
        let enc = crypto::encrypt("sk-ant-1", &key).unwrap();
        db.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO stored_credentials (kind, id, name, provider, active, position, value_encrypted) \
                 VALUES ('provider_key', 'k1', 'n', 'anthropic', 1, 0, ?1)",
                [enc],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn denied_keychain_at_boot_stops_without_minting_or_writing() {
        let db = Database::open_in_memory().unwrap();
        let (chain, reads) = boot_vault("keychain", |_| {
            Err(crate::core::keyvault::VaultError::Denied("user denied the prompt".into()).into())
        });
        let store = KeyStore::from_vaults(vec![chain]);
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;

        let err = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("keychain"), "{msg}");
        assert!(
            msg.contains("KRONN_USE_KEYCHAIN=0"),
            "actionable hint missing: {msg}"
        );
        assert!(msg.contains("Nothing was changed"), "{msg}");
        assert!(cfg.encryption_secret.is_none(), "no key may be minted");
        assert_eq!(
            reads.load(Ordering::Relaxed),
            1,
            "do not retry a denied prompt"
        );
        assert!(matches!(
            err.downcast_ref::<KeyBootError>(),
            Some(KeyBootError::VaultUnreadable { .. })
        ));
    }

    #[tokio::test]
    async fn unreadable_sidecar_hint_names_the_file() {
        let db = Database::open_in_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join(crate::core::keyvault::SIDECAR_FILENAME)).unwrap();
        let store = KeyStore::from_vaults(vec![Box::new(
            crate::core::keyvault::SidecarFile::in_dir(tmp.path()),
        )]);
        let mut cfg = config::default_config();
        let err = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("encryption_key file"), "{err}");
    }

    #[tokio::test]
    async fn snapshot_ciphertext_alone_refuses_to_mint() {
        // Zero MCP rows, one execution-variable snapshot under K, no key
        // anywhere: the old reconciler minted here and orphaned the snapshot.
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_snapshot(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let store = KeyStore::from_vaults(vec![]);

        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Locked { encrypted_rows: 1 });
        assert!(cfg.encryption_secret.is_none());
        assert!(has_ciphertext(&db).await.unwrap());
    }

    #[tokio::test]
    async fn stored_credential_ciphertext_alone_refuses_to_mint_or_adopt() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_credential(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        // A different key in a vault: it must not be adopted over the data.
        let (vault, cell) = mem_vault("sidecar", Some(&crypto::generate_secret()));
        let before = cell.lock().unwrap().clone();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let store = KeyStore::from_vaults(vec![vault]);

        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Locked { encrypted_rows: 1 });
        assert_eq!(
            *cell.lock().unwrap(),
            before,
            "locked boot must not rewrite a vault"
        );
    }

    #[tokio::test]
    async fn legacy_config_key_moves_to_the_vaults_and_leaves_config_toml_with_two_copies() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        seed_snapshot(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        config::retain_disk_key(tmp.path(), &k); // as load() does for a 0.14.2 file
        let (keychain, _kc) = mem_vault("keychain", None);
        let (vault, cell) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![keychain, vault]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());

        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            KeyOutcome::Resolved {
                source: "legacy-config"
            }
        );
        assert_eq!(
            cell.lock().unwrap().as_deref(),
            Some(k.as_str()),
            "mirrored first"
        );
        assert_eq!(
            config::retained_disk_key(tmp.path()),
            None,
            "then dropped from config.toml"
        );
    }

    // ── restore vs re-encryption (imports carrying another machine's key) ──

    /// An unlocked instance holding rows under its key K and imported rows
    /// under K_src: restoring K_src is refused and changes nothing; the
    /// re-encryption path brings every row under K and the reboot resolves.
    #[tokio::test]
    async fn restore_on_an_unlocked_instance_is_refused_and_reencryption_converges() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let k_src = crypto::generate_secret();
        seed_row(&db, &k).await;
        seed_snapshot(&db, &k_src).await; // imported, under the source key
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, cell) = mem_vault("sidecar", Some(&k));
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(cfg.encryption_secret.as_deref(), Some(k.as_str()));
        let retained = config::retained_disk_key(tmp.path());

        let imported = recovery::wrap_key(&k_src, "source pass").unwrap();
        recovery::save_imported_blob(tmp.path(), &imported).unwrap();
        let code = recovery::to_code(&imported);
        let err = recover_with_passphrase(
            &mut cfg,
            &db,
            &store,
            "source pass",
            Some(&code),
            tmp.path(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("not locked"), "{err}");
        assert_eq!(cfg.encryption_secret.as_deref(), Some(k.as_str()));
        assert_eq!(cell.lock().unwrap().as_deref(), Some(k.as_str()));
        assert_eq!(config::retained_disk_key(tmp.path()), retained);

        // Same key: accepted, nothing changes.
        let own = recovery::to_code(&recovery::wrap_key(&k, "own pass").unwrap());
        recover_with_passphrase(&mut cfg, &db, &store, "own pass", Some(&own), tmp.path())
            .await
            .unwrap();
        assert_eq!(cfg.encryption_secret.as_deref(), Some(k.as_str()));

        // Re-encryption with the source passphrase (newest imported blob).
        let wrong = reencrypt_imported(&cfg, &db, "nope", None, tmp.path()).await;
        assert!(wrong.is_err());
        let report = reencrypt_imported(&cfg, &db, "source pass", None, tmp.path())
            .await
            .unwrap();
        assert_eq!(
            report,
            Reencrypted {
                rewritten: 1,
                already_current: 1,
                untouched: 0,
                ..Default::default()
            }
        );
        let again = reencrypt_imported(&cfg, &db, "source pass", None, tmp.path())
            .await
            .unwrap();
        assert_eq!(again.rewritten, 0, "idempotent");
        // Every row now decrypts under K; the snapshot plaintext is intact.
        let columns = collect_encrypted_rows(&db).await.unwrap();
        assert!(decrypts_every_column(&k, &columns));
        let enc: String = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT values_encrypted FROM execution_variable_snapshots",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(
            crypto::decrypt(&enc, &crypto::parse_secret(&k).unwrap()).unwrap(),
            "{\"TOKEN\":\"v\"}"
        );
        // A reboot with both keys around resolves to K.
        let mut fresh = config::default_config();
        fresh.encryption_secret = Some(k_src.clone());
        let outcome = reconcile_with(&mut fresh, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Resolved { source: "sidecar" });

        // A locked instance must restore its own key first.
        let mut locked = config::default_config();
        locked.encryption_secret = None;
        assert!(
            reencrypt_imported(&locked, &db, "source pass", None, tmp.path())
                .await
                .unwrap_err()
                .to_string()
                .contains("locked")
        );
    }

    /// KT-2333 — a re-encrypted config gets the hash its new key gives, in the
    /// same transaction: an unreadable one's blank hash never stays.
    #[tokio::test]
    async fn reencrypt_rows_rehashes_the_configs_it_makes_readable() {
        let db = Database::open_in_memory().unwrap();
        let (from, to) = (crypto::generate_secret(), crypto::generate_secret());
        seed_row(&db, &from).await;
        let to_key = to.clone();
        let expected = db
            .with_conn(move |conn| {
                let server = crate::db::mcps::list_servers(conn)?.remove(0);
                let env =
                    std::collections::HashMap::from([("TOKEN".to_string(), "s3cr3t".to_string())]);
                Ok(crate::db::mcps::compute_config_hash(
                    &server, &env, None, &to_key,
                ))
            })
            .await
            .unwrap();
        reencrypt_rows(&db, &from, &to, true).await.unwrap();
        let hash = db
            .with_conn(|conn| {
                Ok(crate::db::mcps::get_config(conn, "c1")?
                    .expect("c1")
                    .config_hash)
            })
            .await
            .unwrap();
        assert_eq!(hash, expected);
    }

    /// KT-2333 — a config put back from a locked file gets the hash the key
    /// in use gives, in the restore's transaction.
    #[tokio::test]
    async fn restore_rehashes_the_configs_it_puts_back() {
        let db = Database::open_in_memory().unwrap();
        let lost = crypto::generate_secret();
        seed_row(&db, &lost).await;
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        set_aside_locked_rows(&db, tmp.path(), &store)
            .await
            .unwrap();
        let fresh = crypto::generate_secret();
        let fresh_key = fresh.clone();
        let expected = db
            .with_conn(move |conn| {
                let server = crate::db::mcps::list_servers(conn)?.remove(0);
                let env =
                    std::collections::HashMap::from([("TOKEN".to_string(), "s3cr3t".to_string())]);
                Ok(crate::db::mcps::compute_config_hash(
                    &server, &env, None, &fresh_key,
                ))
            })
            .await
            .unwrap();
        let out = restore_locked_files(&db, tmp.path(), std::slice::from_ref(&lost), &fresh)
            .await
            .unwrap();
        assert_eq!(out.rows, 1);
        let hash = db
            .with_conn(|conn| {
                Ok(crate::db::mcps::get_config(conn, "c1")?
                    .expect("c1")
                    .config_hash)
            })
            .await
            .unwrap();
        assert_eq!(hash, expected);
    }

    #[tokio::test]
    async fn reencrypt_rows_refuses_identical_keys_and_reports_rows_left_alone() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        assert!(reencrypt_rows(&db, &k, &k, true).await.is_err());
        seed_row(&db, &crypto::generate_secret()).await; // a third key
        let r = reencrypt_rows(&db, &crypto::generate_secret(), &k, true)
            .await
            .unwrap();
        assert_eq!(
            r,
            Reencrypted {
                rewritten: 0,
                already_current: 0,
                untouched: 1,
                ..Default::default()
            }
        );
    }

    /// Two decrypting keys + KRONN_REENCRYPT_FROM naming one: its rows move
    /// under the other, the boot resolves, and no vault is written or emptied.
    #[tokio::test]
    #[serial_test::serial]
    async fn reencrypt_from_resolves_two_keys_without_deleting_any() {
        let db = Database::open_in_memory().unwrap();
        let k1 = crypto::generate_secret();
        let k2 = crypto::generate_secret();
        seed_row(&db, &k1).await;
        seed_snapshot(&db, &k2).await;
        let tmp = tempfile::tempdir().unwrap();
        let (keychain, kc) = mem_vault("keychain", Some(&k1));
        let (sidecar, sc) = mem_vault("sidecar", Some(&k2));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;

        crate::core::child_env::set_var(
            ENV_REENCRYPT_FROM,
            crypto::key_fingerprint_hex(&k2).unwrap(),
        );
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path()).await;
        crate::core::child_env::remove_var(ENV_REENCRYPT_FROM);
        assert_eq!(
            outcome.unwrap(),
            KeyOutcome::Resolved { source: "keychain" }
        );
        assert_eq!(cfg.encryption_secret.as_deref(), Some(k1.as_str()));
        assert_eq!(kc.lock().unwrap().as_deref(), Some(k1.as_str()));
        assert_eq!(
            sc.lock().unwrap().as_deref(),
            Some(k2.as_str()),
            "kept, not deleted"
        );
        assert!(decrypts_every_column(
            &k1,
            &collect_encrypted_rows(&db).await.unwrap()
        ));
    }

    /// The same key spelled in upper case (env) and lower case (sidecar) is one
    /// key: two boots in a row resolve, never "several keys".
    #[tokio::test]
    #[serial_test::serial]
    async fn one_key_in_two_spellings_is_one_candidate() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, cell) = mem_vault("sidecar", Some(&format!(" {k}\n")));
        let store = KeyStore::from_vaults(vec![sidecar]);
        crate::core::child_env::set_var(crate::core::keyvault::ENV_KEK, k.to_uppercase());
        let mut outcomes = Vec::new();
        for _ in 0..2 {
            let mut cfg = config::default_config();
            cfg.encryption_secret = Some(k.to_uppercase());
            outcomes.push(reconcile_with(&mut cfg, &db, &store, tmp.path()).await);
            assert_eq!(
                cfg.encryption_secret.as_deref(),
                Some(k.as_str()),
                "canonical"
            );
        }
        crate::core::child_env::remove_var(crate::core::keyvault::ENV_KEK);
        for outcome in outcomes {
            assert!(matches!(outcome.unwrap(), KeyOutcome::Resolved { .. }));
        }
        assert_eq!(
            cell.lock().unwrap().as_deref(),
            Some(format!(" {k}\n").as_str()),
            "not rewritten"
        );
        assert_eq!(store.copies_of(&k.to_uppercase()), 1);
    }

    // ── review round 3 ──────────────────────────────────────────────────────

    /// A failure in the middle of `reencrypt_rows` rolls every row back.
    #[tokio::test]
    async fn reencrypt_rows_rolls_back_on_a_mid_transaction_failure() {
        let db = Database::open_in_memory().unwrap();
        let from = crypto::generate_secret();
        let to = crypto::generate_secret();
        seed_row(&db, &from).await; // mcp_configs: rewritten first
        seed_snapshot(&db, &from).await; // its update is made to fail
        let before: String = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT env_encrypted FROM mcp_configs WHERE id = 'c1'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        db.with_conn(|c| {
            c.execute_batch(
                "CREATE TRIGGER fail_snapshot BEFORE UPDATE ON execution_variable_snapshots \
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
        assert!(reencrypt_rows(&db, &from, &to, true).await.is_err());
        let after: String = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT env_encrypted FROM mcp_configs WHERE id = 'c1'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(after, before, "the first rewrite was rolled back");
        assert!(decrypts_every_column(
            &from,
            &collect_encrypted_rows(&db).await.unwrap()
        ));
    }

    /// C2-02 — a restore while both vaults hold a stale key keeps the restored
    /// key in config.toml (0 vault copies), so the next start resolves.
    #[tokio::test]
    async fn a_restore_with_stale_vaults_keeps_the_key_in_config_toml() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let bad = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        recovery::save_blob(tmp.path(), &recovery::wrap_key(&k, "pass").unwrap()).unwrap();
        let (keychain, _kc) = mem_vault("keychain", Some(&bad));
        let (sidecar, _sc) = mem_vault("sidecar", Some(&bad));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        assert!(matches!(
            reconcile_with(&mut cfg, &db, &store, tmp.path())
                .await
                .unwrap(),
            KeyOutcome::Locked { .. }
        ));
        recover_with_passphrase(&mut cfg, &db, &store, "pass", None, tmp.path())
            .await
            .unwrap();
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k.clone()));
        let mut next = config::default_config();
        next.encryption_secret = config::retained_disk_key(tmp.path());
        assert_eq!(
            reconcile_with(&mut next, &db, &store, tmp.path())
                .await
                .unwrap(),
            KeyOutcome::Resolved {
                source: "legacy-config"
            }
        );
    }

    /// C2-09 — replacing a recovery.key that wraps another key keeps that blob.
    #[test]
    fn replacing_a_recovery_key_for_another_key_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let k_old = crypto::generate_secret();
        recovery::save_blob(dir.path(), &recovery::wrap_key(&k_old, "old pass").unwrap()).unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(crypto::generate_secret());
        set_recovery_passphrase_in(dir.path(), &cfg, "new passphrase!", Some("old pass")).unwrap();
        let kept = recovery::previous_blobs(dir.path());
        assert_eq!(kept.len(), 1);
        assert_eq!(recovery::unwrap_key(&kept[0], "old pass").unwrap(), k_old);
        // Same key: nothing kept aside.
        let dir2 = tempfile::tempdir().unwrap();
        let k = cfg.encryption_secret.clone().unwrap();
        recovery::save_blob(dir2.path(), &recovery::wrap_key(&k, "old pass").unwrap()).unwrap();
        set_recovery_passphrase_in(dir2.path(), &cfg, "new passphrase!", Some("old pass")).unwrap();
        assert!(recovery::previous_blobs(dir2.path()).is_empty());
    }

    /// C2-10 — rows under an older local key whose recovery.key wraps it are
    /// re-encrypted without pasting a code.
    #[tokio::test]
    async fn reencrypt_also_reads_the_local_recovery_key() {
        let db = Database::open_in_memory().unwrap();
        let k_old = crypto::generate_secret();
        let k = crypto::generate_secret();
        seed_row(&db, &k_old).await;
        let tmp = tempfile::tempdir().unwrap();
        recovery::save_blob(tmp.path(), &recovery::wrap_key(&k_old, "old pass").unwrap()).unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        let r = reencrypt_imported(&cfg, &db, "old pass", None, tmp.path())
            .await
            .unwrap();
        assert_eq!(r.rewritten, 1);
        assert!(decrypts_every_column(
            &k,
            &collect_encrypted_rows(&db).await.unwrap()
        ));
    }

    /// C2-18 — one damaged byte in the payload: no longer a verified copy.
    #[test]
    fn a_damaged_recovery_payload_is_not_a_verified_copy() {
        let dir = tempfile::tempdir().unwrap();
        let k = crypto::generate_secret();
        let blob = recovery::wrap_key(&k, "pw").unwrap();
        recovery::save_blob(dir.path(), &blob).unwrap();
        assert_eq!(
            recovery::matches_key(dir.path(), &k),
            recovery::RecoveryMatch::Matches
        );
        let code = recovery::to_code(&blob);
        let mut parts: Vec<String> = code.split('.').map(str::to_string).collect();
        let mut w: Vec<char> = parts[2].chars().collect();
        w[5] = if w[5] == 'A' { 'B' } else { 'A' };
        parts[2] = w.into_iter().collect();
        std::fs::write(
            dir.path().join(recovery::RECOVERY_FILENAME),
            parts.join("."),
        )
        .unwrap();
        assert_ne!(
            recovery::matches_key(dir.path(), &k),
            recovery::RecoveryMatch::Matches
        );
        // A fingerprint without its checksum is unverified, never Matches.
        std::fs::write(
            dir.path().join(recovery::RECOVERY_FILENAME),
            parts[..4].join("."),
        )
        .unwrap();
        assert_ne!(
            recovery::matches_key(dir.path(), &k),
            recovery::RecoveryMatch::Matches
        );
    }

    /// C2-19 — concurrent sets leave a recovery.key that parses and is one of
    /// the returned codes.
    #[test]
    fn concurrent_recovery_sets_never_leave_a_torn_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(crypto::generate_secret());
        let codes: Vec<String> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..6)
                .map(|i| {
                    let cfg = cfg.clone();
                    let dir = dir.path().to_path_buf();
                    scope.spawn(move || {
                        let blob = recovery::wrap_key(
                            cfg.encryption_secret.as_deref().unwrap(),
                            &format!("passphrase number {i}"),
                        )
                        .unwrap();
                        recovery::save_blob(&dir, &blob).unwrap();
                        recovery::to_code(&blob)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let on_disk =
            std::fs::read_to_string(dir.path().join(recovery::RECOVERY_FILENAME)).unwrap();
        assert!(recovery::from_code(&on_disk).is_ok());
        assert!(
            codes.contains(&on_disk),
            "the file is one writer's whole blob"
        );
        let leftovers = std::fs::read_dir(dir.path())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    /// C2-23 — a non-text sidecar is reported as corrupted with what to do.
    #[tokio::test]
    async fn a_non_utf8_sidecar_is_reported_as_corrupted() {
        let db = Database::open_in_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join(crate::core::keyvault::SIDECAR_FILENAME),
            [0xff, 0xfe, 0x00, 0xc3],
        )
        .unwrap();
        let store = KeyStore::from_vaults(vec![Box::new(
            crate::core::keyvault::SidecarFile::in_dir(tmp.path()),
        )]);
        let mut cfg = config::default_config();
        let err = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("corrupted") && err.contains("move it aside"),
            "{err}"
        );
    }

    /// C2-24 — three keys: retiring one per start converges.
    #[tokio::test]
    #[serial_test::serial]
    async fn three_keys_converge_one_retirement_per_start() {
        let db = Database::open_in_memory().unwrap();
        let (k1, k2, k3) = (
            crypto::generate_secret(),
            crypto::generate_secret(),
            crypto::generate_secret(),
        );
        seed_row(&db, &k1).await;
        seed_snapshot(&db, &k2).await;
        seed_credential(&db, &k3).await;
        let tmp = tempfile::tempdir().unwrap();
        let (keychain, _a) = mem_vault("keychain", Some(&k1));
        let (sidecar, _b) = mem_vault("sidecar", Some(&k2));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let boot = |retire: &str| {
            crate::core::child_env::set_var(
                ENV_REENCRYPT_FROM,
                crypto::key_fingerprint_hex(retire).unwrap(),
            );
        };
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k3.clone());
        let err = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("repeat once per key"), "{err}");
        boot(&k3);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k3.clone());
        let second = reconcile_with(&mut cfg, &db, &store, tmp.path()).await;
        assert!(
            second.is_err(),
            "two keys still decrypt data after one retirement"
        );
        boot(&k2);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k3.clone());
        let third = reconcile_with(&mut cfg, &db, &store, tmp.path()).await;
        crate::core::child_env::remove_var(ENV_REENCRYPT_FROM);
        assert_eq!(third.unwrap(), KeyOutcome::Resolved { source: "keychain" });
        assert!(decrypts_every_column(
            &k1,
            &collect_encrypted_rows(&db).await.unwrap()
        ));
    }

    /// C2-25 — a second key whose rows are all older than 10,000 newer rows
    /// is still detected.
    #[tokio::test]
    async fn a_second_key_behind_many_newer_rows_is_detected() {
        let db = Database::open_in_memory().unwrap();
        let k1 = crypto::generate_secret();
        let k2 = crypto::generate_secret();
        seed_credential(&db, &k2).await; // the oldest row
        let enc = crypto::encrypt("v", &crypto::parse_secret(&k1).unwrap()).unwrap();
        db.with_conn(move |conn| {
            let tx = conn.unchecked_transaction()?;
            for i in 0..10_001 {
                tx.execute(
                    "INSERT INTO stored_credentials (kind, id, value_encrypted) VALUES ('provider_key', ?1, ?2)",
                    rusqlite::params![format!("n{i}"), enc],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let (keychain, _a) = mem_vault("keychain", Some(&k1));
        let (sidecar, _b) = mem_vault("sidecar", Some(&k2));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let err = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Several encryption keys"), "{err}");
    }

    /// C2-26 — retiring a key moves the encrypted config backup with the rows.
    #[tokio::test]
    #[serial_test::serial]
    async fn retiring_a_key_moves_the_config_backup_too() {
        let db = Database::open_in_memory().unwrap();
        let k1 = crypto::generate_secret();
        let k2 = crypto::generate_secret();
        seed_row(&db, &k1).await;
        seed_snapshot(&db, &k2).await;
        let tmp = tempfile::tempdir().unwrap();
        let backup = tmp
            .path()
            .join(crate::core::credential_store::BACKUP_FILENAME);
        std::fs::write(
            &backup,
            crypto::encrypt("old config", &crypto::parse_secret(&k2).unwrap()).unwrap(),
        )
        .unwrap();
        let (keychain, _a) = mem_vault("keychain", Some(&k1));
        let (sidecar, _b) = mem_vault("sidecar", Some(&k2));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        crate::core::child_env::set_var(
            ENV_REENCRYPT_FROM,
            crypto::key_fingerprint_hex(&k2).unwrap(),
        );
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path()).await;
        crate::core::child_env::remove_var(ENV_REENCRYPT_FROM);
        outcome.unwrap();
        assert_eq!(
            crate::core::credential_store::read_backup(&backup, &k1).unwrap(),
            "old config"
        );
    }

    /// C2-27 — the env variable is not a persisted copy: env K + sidecar K
    /// without a passphrase keeps config.toml's copy.
    #[tokio::test]
    #[serial_test::serial]
    async fn an_env_key_does_not_count_as_a_persisted_copy() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        config::retain_disk_key(tmp.path(), &k);
        let (sidecar, _s) = mem_vault("sidecar", Some(&k));
        let store = KeyStore::from_vaults(vec![sidecar]);
        crate::core::child_env::set_var(crate::core::keyvault::ENV_KEK, &k);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path()).await;
        crate::core::child_env::remove_var(crate::core::keyvault::ENV_KEK);
        outcome.unwrap();
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k));
    }

    /// C2-14 / C2-21 — a vault holding another key is reported, and two vault
    /// copies count as two.
    #[tokio::test]
    async fn the_boot_report_names_stale_and_invalid_sources_and_counts_copies() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let (keychain, _a) = mem_vault("keychain", Some(&crypto::generate_secret()));
        let (sidecar, _b) = mem_vault("sidecar", Some(&k));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some("not-a-key".into());
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        let report = boot_report(tmp.path());
        assert_eq!(report.stale_sources, vec!["keychain"]);
        assert_eq!(report.invalid_sources, vec!["legacy-config"]);
        assert_eq!(report.copies, 1);

        let tmp2 = tempfile::tempdir().unwrap();
        let (keychain, _c) = mem_vault("keychain", Some(&k));
        let (sidecar, _d) = mem_vault("sidecar", Some(&k));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        reconcile_with(&mut cfg, &db, &store, tmp2.path())
            .await
            .unwrap();
        assert_eq!(boot_report(tmp2.path()).copies, 2);
    }

    /// A corrupted vault value with multi-byte characters never panics the boot.
    #[tokio::test]
    async fn a_multibyte_vault_value_is_ignored_without_panicking() {
        let db = Database::open_in_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let mut corrupted = "a".repeat(61);
        corrupted.push_str("éb");
        let (sidecar, _cell) = mem_vault("sidecar", Some(&corrupted));
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some("日本".repeat(16));
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Minted);
    }

    #[tokio::test]
    async fn an_invalid_vault_value_is_never_adopted() {
        let db = Database::open_in_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, cell) = mem_vault("sidecar", Some("not-a-key"));
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Minted);
        let key = cfg.encryption_secret.clone().unwrap();
        assert!(crypto::parse_secret(&key).is_ok());
        assert_eq!(
            cell.lock().unwrap().as_deref(),
            Some("not-a-key"),
            "not overwritten"
        );
    }

    #[tokio::test]
    async fn restoring_with_an_old_blob_records_its_fingerprint() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let old = recovery::RecoveryBlob {
            fingerprint: None,
            ..recovery::wrap_key(&k, "pw").unwrap()
        };
        recovery::save_blob(tmp.path(), &old).unwrap();
        assert_eq!(
            recovery::matches_key(tmp.path(), &k),
            recovery::RecoveryMatch::Unverified
        );
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        recover_with_passphrase(
            &mut cfg,
            &db,
            &KeyStore::from_vaults(vec![]),
            "pw",
            None,
            tmp.path(),
        )
        .await
        .unwrap();
        assert_eq!(
            recovery::matches_key(tmp.path(), &k),
            recovery::RecoveryMatch::Matches
        );
    }

    /// Sidecar-only ladder (Linux, WSL, Docker, dev builds) and no recovery
    /// passphrase: the sidecar would be the single copy, so config.toml keeps it.
    #[tokio::test]
    async fn a_sidecar_only_ladder_without_a_passphrase_keeps_the_key_in_config_toml() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        config::retain_disk_key(tmp.path(), &k);
        let (vault, cell) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![vault]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(cell.lock().unwrap().as_deref(), Some(k.as_str()));
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k.clone()));

        // A recovery.key for ANOTHER key is no recovery copy of this one.
        let other = recovery::wrap_key(&crypto::generate_secret(), "a passphrase").unwrap();
        recovery::save_blob(tmp.path(), &other).unwrap();
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k.clone()));

        // A verified passphrase for this key is: the file copy may go.
        recovery::save_blob(tmp.path(), &recovery::wrap_key(&k, "a passphrase").unwrap()).unwrap();
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(config::retained_disk_key(tmp.path()), None);
    }

    /// A stale key in the keychain is not a copy: sidecar K alone → keep the file.
    #[tokio::test]
    async fn a_stale_keychain_key_does_not_count_as_a_copy() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        config::retain_disk_key(tmp.path(), &k);
        let (keychain, kc) = mem_vault("keychain", Some(&crypto::generate_secret()));
        let (sidecar, _sc) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_ne!(
            kc.lock().unwrap().as_deref(),
            Some(k.as_str()),
            "never overwritten"
        );
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k));
    }

    /// Without a recovery passphrase, a keychain-only copy is not enough to
    /// drop the config.toml copy; once a passphrase exists it is.
    #[tokio::test]
    async fn a_keychain_only_copy_needs_a_verified_passphrase_to_drop_the_config_copy() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        config::retain_disk_key(tmp.path(), &k);
        let (vault, _cell) = mem_vault("keychain", None);
        let store = KeyStore::from_vaults(vec![vault]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());

        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(
            config::retained_disk_key(tmp.path()),
            Some(k.clone()),
            "keychain alone + no recovery passphrase: keep the file copy"
        );

        recovery::save_blob(tmp.path(), &recovery::wrap_key(&k, "a passphrase").unwrap()).unwrap();
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(config::retained_disk_key(tmp.path()), None);
    }

    /// Keychain holds K1, sidecar holds K2, each with rows only it decrypts:
    /// the boot stops and both keys stay where they were.
    #[tokio::test]
    async fn two_keys_each_decrypting_data_stop_the_boot_without_any_write() {
        let db = Database::open_in_memory().unwrap();
        let k1 = crypto::generate_secret();
        let k2 = crypto::generate_secret();
        seed_row(&db, &k1).await;
        seed_snapshot(&db, &k2).await;
        let tmp = tempfile::tempdir().unwrap();
        let (keychain, kc) = mem_vault("keychain", Some(&k1));
        let (sidecar, sc) = mem_vault("sidecar", Some(&k2));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;

        let err = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("keychain holds key") && msg.contains("sidecar holds key"),
            "{msg}"
        );
        assert!(msg.contains("decrypts 1 row(s)"), "{msg}");
        assert!(
            !msg.contains(&k1) && !msg.contains(&k2),
            "never print a key"
        );
        assert_eq!(kc.lock().unwrap().as_deref(), Some(k1.as_str()));
        assert_eq!(sc.lock().unwrap().as_deref(), Some(k2.as_str()));
        assert!(cfg.encryption_secret.is_none());
        assert_eq!(
            config::retained_disk_key(tmp.path()),
            None,
            "nothing retained or written"
        );
    }

    /// No ciphertext: the first key is adopted, but a vault holding another key
    /// is not overwritten.
    #[tokio::test]
    async fn adopting_a_key_never_overwrites_a_vault_holding_another() {
        let db = Database::open_in_memory().unwrap();
        let k1 = crypto::generate_secret();
        let k2 = crypto::generate_secret();
        let tmp = tempfile::tempdir().unwrap();
        let (keychain, _kc) = mem_vault("keychain", Some(&k1));
        let (sidecar, sc) = mem_vault("sidecar", Some(&k2));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Resolved { source: "keychain" });
        assert_eq!(sc.lock().unwrap().as_deref(), Some(k2.as_str()));
    }

    #[tokio::test]
    async fn key_stays_in_config_toml_when_no_vault_can_hold_it() {
        struct ReadOnlyEmpty;
        impl KeyVault for ReadOnlyEmpty {
            fn name(&self) -> &'static str {
                "sidecar"
            }
            fn retrieve(&self) -> Result<Option<String>> {
                Ok(None)
            }
            fn store(&self, _s: &str) -> Result<()> {
                anyhow::bail!("read-only data dir")
            }
        }
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let store = KeyStore::from_vaults(vec![Box::new(ReadOnlyEmpty)]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());

        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k));
    }

    #[tokio::test]
    async fn key_stays_in_config_toml_while_a_column_holds_rows_it_cannot_decrypt() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        // Snapshot column holds only rows under a lost key.
        seed_snapshot(&db, &crypto::generate_secret()).await;
        let tmp = tempfile::tempdir().unwrap();
        config::retain_disk_key(tmp.path(), &k);
        let (vault, _cell) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![vault]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());

        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            KeyOutcome::Resolved {
                source: "legacy-config"
            }
        );
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k));
    }

    #[tokio::test]
    async fn a_different_legacy_key_is_set_aside_and_the_key_in_use_kept() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let stale = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        config::retain_disk_key(tmp.path(), &stale);
        let (vault, _cell) = mem_vault("sidecar", Some(&k));
        let store = KeyStore::from_vaults(vec![vault]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(stale.clone());

        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Resolved { source: "sidecar" });
        assert_eq!(cfg.encryption_secret.as_deref(), Some(k.as_str()));
        // C3-03: the stale key decrypts nothing — set aside, never dropped —
        // and the key in use (one vault copy) gets config.toml's copy.
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k.clone()));
        assert_eq!(side_file_keys(tmp.path(), &k), vec![stale]);
        assert!(boot_report(tmp.path()).file_keeps_key);
    }

    /// The keys the retired-key files of `dir` hold, opened with `key` (the key
    /// in use): they are encrypted, never in clear.
    fn side_file_keys(dir: &Path, key: &str) -> Vec<String> {
        let mut out = Vec::new();
        for copy in config_copies::copies(dir) {
            if copy.kind != config_copies::Kind::RetiredKey {
                continue;
            }
            assert!(copy.sealed, "{} is in clear", copy.name);
            let text = config_copies::open_sealed(&copy.path, &[key.to_string()]).unwrap();
            let table: toml::Table = text.parse().unwrap();
            out.push(table["encryption_secret"].as_str().unwrap().to_string());
        }
        out
    }

    /// C3-01 — an invalid config.toml value never stops the key in use from
    /// being persisted, even when the only vault holds garbage too.
    #[tokio::test]
    async fn an_invalid_legacy_value_never_blocks_persisting_the_key_in_use() {
        for sidecar in [Some("not-a-key"), None] {
            let db = Database::open_in_memory().unwrap();
            let tmp = tempfile::tempdir().unwrap();
            let (vault, _cell) = mem_vault("sidecar", sidecar);
            let store = KeyStore::from_vaults(vec![vault]);
            let mut cfg = config::default_config();
            cfg.encryption_secret = Some("日本".repeat(16));
            config::retain_disk_key(tmp.path(), &"日本".repeat(16));
            let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
                .await
                .unwrap();
            assert_eq!(outcome, KeyOutcome::Minted);
            let key = cfg.encryption_secret.clone().unwrap();
            assert_eq!(
                config::retained_disk_key(tmp.path()),
                Some(key.clone()),
                "{sidecar:?}"
            );
            assert_eq!(
                side_file_keys(tmp.path(), &key),
                vec!["日本".repeat(16)],
                "garbage kept aside"
            );
        }
    }

    /// C3-03 — after KRONN_REENCRYPT_FROM retires the config.toml key, the
    /// key in use gets the file copy and the retired one goes to a side file.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_retired_config_key_is_set_aside_and_the_key_in_use_gets_the_file_copy() {
        let db = Database::open_in_memory().unwrap();
        let k1 = crypto::generate_secret();
        let k2 = crypto::generate_secret();
        seed_row(&db, &k1).await;
        seed_snapshot(&db, &k2).await;
        let tmp = tempfile::tempdir().unwrap();
        config::retain_disk_key(tmp.path(), &k1);
        let (sidecar, _s) = mem_vault("sidecar", Some(&k2));
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k1.clone());
        crate::core::child_env::set_var(
            ENV_REENCRYPT_FROM,
            crypto::key_fingerprint_hex(&k1).unwrap(),
        );
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path()).await;
        crate::core::child_env::remove_var(ENV_REENCRYPT_FROM);
        assert_eq!(outcome.unwrap(), KeyOutcome::Resolved { source: "sidecar" });
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k2.clone()));
        assert_eq!(side_file_keys(tmp.path(), &k2), vec![k1]);
    }

    /// C3-07 — no durable copy of a new key can be written: the boot stops
    /// before anything is encrypted under it.
    #[cfg(unix)] // asserts POSIX mode bits, which Windows does not have
    #[tokio::test]
    async fn a_new_key_without_any_durable_copy_stops_the_boot() {
        use std::os::unix::fs::PermissionsExt;
        struct FailStore;
        impl KeyVault for FailStore {
            fn name(&self) -> &'static str {
                "sidecar"
            }
            fn retrieve(&self) -> Result<Option<String>> {
                Ok(None)
            }
            fn store(&self, _s: &str) -> Result<()> {
                anyhow::bail!("disk full")
            }
        }
        let db = Database::open_in_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let ro = tmp.path().join("ro");
        std::fs::create_dir(&ro).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o500)).unwrap();
        let store = KeyStore::from_vaults(vec![Box::new(FailStore)]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let res = reconcile_with(&mut cfg, &db, &store, &ro).await;
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o700)).unwrap();
        if std::fs::write(ro.join("probe"), "x").is_ok() && res.is_ok() {
            return; // running as root: the directory stays writable
        }
        let err = res.unwrap_err().to_string();
        assert!(err.contains("No durable copy"), "{err}");
        assert!(cfg.encryption_secret.is_none());
        assert!(!has_ciphertext(&db).await.unwrap());
    }

    /// C3-08 — a damaged keychain item gets its own hint, naming the item.
    #[test]
    fn a_corrupted_keychain_hint_names_the_item() {
        let hint = vault_hint("keychain", true);
        assert!(hint.contains("com.kronn.kronn") && hint.contains("encryption_secret_v1"));
        assert!(hint.contains("Keychain Access"));
    }

    /// C3-19 — the several-keys message gives the macOS app form.
    #[test]
    fn the_several_keys_message_gives_the_app_form() {
        let msg = KeyBootError::SeveralKeys {
            details: "x".into(),
            service: "s",
            account: "a",
        }
        .to_string();
        assert!(
            msg.contains("open --env KRONN_REENCRYPT_FROM=<fingerprint> -a Kronn"),
            "{msg}"
        );
    }

    /// C3-10 — a key still sitting in config.toml.backup rescues a locked boot.
    #[tokio::test]
    async fn a_key_in_a_config_backup_rescues_a_locked_boot() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.toml.backup.20261005T000000Z"),
            format!("encryption_secret = \"{k}\"\n[server]\nport = 1\n"),
        )
        .unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let outcome = reconcile_with(&mut cfg, &db, &KeyStore::from_vaults(vec![]), tmp.path())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            KeyOutcome::Resolved {
                source: "config-backup"
            }
        );
        assert_eq!(config::retained_disk_key(tmp.path()), Some(k));
    }

    /// C3-11 — after a runtime restore the status describes the restored key.
    #[tokio::test]
    async fn the_boot_report_follows_a_restore() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(boot_report(tmp.path()).copies, 0);
        let code = recovery::to_code(&recovery::wrap_key(&k, "pw").unwrap());
        recover_with_passphrase(&mut cfg, &db, &store, "pw", Some(&code), tmp.path())
            .await
            .unwrap();
        assert_eq!(boot_report(tmp.path()).copies, 1);
    }

    /// C3-12 — with two imported keys, rewritten + already_current covers
    /// every row once.
    #[tokio::test]
    async fn reencrypt_totals_count_each_row_once() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let a = crypto::generate_secret();
        let b = crypto::generate_secret();
        seed_row(&db, &k).await;
        seed_snapshot(&db, &a).await;
        seed_credential(&db, &b).await;
        let tmp = tempfile::tempdir().unwrap();
        recovery::save_imported_blob(tmp.path(), &recovery::wrap_key(&a, "pass").unwrap()).unwrap();
        recovery::save_imported_blob(tmp.path(), &recovery::wrap_key(&b, "pass").unwrap()).unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        let r = reencrypt_imported(&cfg, &db, "pass", None, tmp.path())
            .await
            .unwrap();
        assert_eq!(r.rewritten, 2);
        assert_eq!(r.rewritten + r.already_current + r.untouched, 3, "{r:?}");
        assert_eq!(r.already_current, 1);
    }

    /// C3-18 — a backup still under a retired key that a vault holds is moved
    /// under the key in use at the next start.
    #[tokio::test]
    async fn the_config_backup_follows_the_key_in_use_at_every_start() {
        let db = Database::open_in_memory().unwrap();
        let to = crypto::generate_secret();
        let from = crypto::generate_secret();
        seed_row(&db, &to).await;
        let tmp = tempfile::tempdir().unwrap();
        let backup = tmp
            .path()
            .join(crate::core::credential_store::BACKUP_FILENAME);
        std::fs::write(
            &backup,
            crypto::encrypt("old config", &crypto::parse_secret(&from).unwrap()).unwrap(),
        )
        .unwrap();
        let (keychain, _a) = mem_vault("keychain", Some(&to));
        let (sidecar, _b) = mem_vault("sidecar", Some(&from));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(
            crate::core::credential_store::read_backup(&backup, &to).unwrap(),
            "old config"
        );
    }

    // ── review round 5 ──────────────────────────────────────────────────────

    /// C4-01 — rows under a key that survives only in a config backup or a
    /// set-aside file are seen: two decrypting keys, SeveralKeys names it.
    #[tokio::test]
    async fn a_key_kept_only_in_a_file_that_decrypts_rows_is_seen() {
        // C5-01: rows under a key kept only in a file are moved under the live
        // store key at boot (checked, one transaction), and the file is kept.
        for file in [
            "config.toml.backup.20261005T000000Z",
            "config.toml.retired-key.20261005T000000Z",
            "config.toml.corrupt.20261005T000000Z",
        ] {
            let db = Database::open_in_memory().unwrap();
            let k = crypto::generate_secret();
            let k1 = crypto::generate_secret();
            seed_row(&db, &k).await;
            seed_snapshot(&db, &k1).await;
            let tmp = tempfile::tempdir().unwrap();
            let text = format!("encryption_secret = \"{k1}\"\nx = [broken\n");
            let text = if file.contains("corrupt") {
                text
            } else {
                format!("encryption_secret = \"{k1}\"\n")
            };
            std::fs::write(tmp.path().join(file), &text).unwrap();
            let (sidecar, _s) = mem_vault("sidecar", Some(&k));
            let store = KeyStore::from_vaults(vec![sidecar]);
            let mut cfg = config::default_config();
            cfg.encryption_secret = None;
            let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
                .await
                .unwrap();
            assert_eq!(
                outcome,
                KeyOutcome::Resolved { source: "sidecar" },
                "{file}"
            );
            let columns = collect_encrypted_rows(&db).await.unwrap();
            assert!(
                columns
                    .iter()
                    .all(|c| c.sample.iter().all(|enc| decrypts(enc, &k))),
                "{file}: every row under the store key"
            );
            assert_eq!(
                std::fs::read_to_string(tmp.path().join(file)).unwrap(),
                text
            );
            let moved = boot_report(tmp.path()).rows_moved_from_files;
            assert!(
                moved.len() == 1 && moved[0].contains(file),
                "{file}: {moved:?}"
            );
        }
    }

    /// KT-1528 — the same with the copies encrypted under the live key, as every
    /// copy of config.toml is now: the reconciler opens them, finds the key and
    /// moves the rows; the files stay, unchanged.
    #[tokio::test]
    async fn a_key_kept_only_in_an_encrypted_file_that_decrypts_rows_is_seen() {
        for file in [
            "config.toml.backup.20261005T000000Z.enc",
            "config.toml.retired-key.20261005T000000Z.enc",
            "config.toml.corrupt.20261005T000000Z.enc",
        ] {
            let db = Database::open_in_memory().unwrap();
            let k = crypto::generate_secret();
            let k1 = crypto::generate_secret();
            seed_row(&db, &k).await;
            seed_snapshot(&db, &k1).await;
            let tmp = tempfile::tempdir().unwrap();
            let text = format!("encryption_secret = \"{k1}\"\nx = 1\n");
            let path = tmp.path().join(file);
            config_copies::write_sealed(tmp.path(), &path, &text, &k).unwrap();
            let (sidecar, _s) = mem_vault("sidecar", Some(&k));
            let store = KeyStore::from_vaults(vec![sidecar]);
            let mut cfg = config::default_config();
            cfg.encryption_secret = None;
            let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
                .await
                .unwrap();
            assert_eq!(
                outcome,
                KeyOutcome::Resolved { source: "sidecar" },
                "{file}"
            );
            let columns = collect_encrypted_rows(&db).await.unwrap();
            assert!(
                columns
                    .iter()
                    .all(|c| c.sample.iter().all(|enc| decrypts(enc, &k))),
                "{file}: every row under the store key"
            );
            assert_eq!(
                config_copies::open_sealed(&path, std::slice::from_ref(&k)).unwrap(),
                text
            );
            let moved = boot_report(tmp.path()).rows_moved_from_files;
            assert!(
                moved.len() == 1 && moved[0].contains(file),
                "{file}: {moved:?}"
            );
        }
    }

    /// KT-1528 — a key retired by one start sits encrypted under the key in
    /// use, never in clear, and the next start reads it back; a chain of
    /// encrypted copies (a backup under a retired key) resolves too.
    #[test]
    fn a_retired_key_is_encrypted_and_still_read_by_the_next_start() {
        let tmp = tempfile::tempdir().unwrap();
        let (live, old, older) = (
            crypto::generate_secret(),
            crypto::generate_secret(),
            crypto::generate_secret(),
        );
        let name = set_aside_retired_key(tmp.path(), &old, &live).unwrap();
        assert!(name.ends_with(".enc"), "{name}");
        let raw = std::fs::read_to_string(tmp.path().join(&name)).unwrap();
        assert!(
            !raw.contains(&old) && !raw.contains("encryption_secret"),
            "{raw}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(tmp.path().join(&name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Nothing of the old key is readable without the key in use.
        assert!(file_keys(tmp.path(), &[]).is_empty());
        let found = file_keys(tmp.path(), std::slice::from_ref(&live));
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].0.as_str(), found[0].1),
            (old.as_str(), "retired-key")
        );

        // A backup sealed under the retired key hands over the key before it.
        let backup = tmp.path().join("config.toml.backup.1.enc");
        config_copies::write_sealed(
            tmp.path(),
            &backup,
            format!("encryption_secret = \"{older}\"\n"),
            &old,
        )
        .unwrap();
        let chain = file_keys(tmp.path(), std::slice::from_ref(&live));
        let keys: Vec<&str> = chain.iter().map(|(k, ..)| k.as_str()).collect();
        assert!(
            keys.contains(&old.as_str()) && keys.contains(&older.as_str()),
            "{keys:?}"
        );
    }

    /// C5-01 — two LIVE key stores that each decrypt rows still stop the boot,
    /// and the message names the kept files to keep.
    #[tokio::test]
    async fn two_live_keys_still_stop_and_name_the_kept_files() {
        let db = Database::open_in_memory().unwrap();
        let k1 = crypto::generate_secret();
        let k2 = crypto::generate_secret();
        let k3 = crypto::generate_secret();
        seed_row(&db, &k1).await;
        seed_snapshot(&db, &k2).await;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.toml.backup.1"),
            format!("encryption_secret = \"{k3}\"\n"),
        )
        .unwrap();
        let (keychain, _a) = mem_vault("keychain", Some(&k1));
        let (sidecar, _b) = mem_vault("sidecar", Some(&k2));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let err = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("keychain holds key") && err.contains("sidecar holds key"),
            "{err}"
        );
        assert!(err.contains("config.toml.backup*"), "{err}");
    }

    /// C5-02 — a key readable only in config.toml.corrupt.<ts> is tried: the
    /// boot resolves instead of locking.
    #[tokio::test]
    async fn a_key_only_in_a_corrupt_config_resolves_the_boot() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.toml.corrupt.20261005T000000Z"),
            format!("encryption_secret = \"{k}\"\nx = [broken\n"),
        )
        .unwrap();
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            KeyOutcome::Resolved {
                source: "corrupt-config"
            }
        );
    }

    /// C4-02 — a recovery.key verified for ANOTHER key is replaced without its
    /// passphrase, the old blob kept as previous.
    #[test]
    fn a_recovery_key_for_another_key_is_replaced_without_its_passphrase() {
        let dir = tempfile::tempdir().unwrap();
        let k_old = crypto::generate_secret();
        let k = crypto::generate_secret();
        recovery::save_blob(
            dir.path(),
            &recovery::wrap_key(&k_old, "forgotten").unwrap(),
        )
        .unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        set_recovery_passphrase_in(dir.path(), &cfg, "new long pass", None).unwrap();
        assert_eq!(
            recovery::matches_key(dir.path(), &k),
            recovery::RecoveryMatch::Matches
        );
        let kept = recovery::previous_blobs(dir.path());
        assert_eq!(recovery::unwrap_key(&kept[0], "forgotten").unwrap(), k_old);
        // A blob that matches (or cannot be verified) still needs the current one.
        assert!(set_recovery_passphrase_in(dir.path(), &cfg, "another long pass", None).is_err());
    }

    /// C4-03 — after a restore, a store still holding another value is reported.
    #[tokio::test]
    async fn the_report_after_a_restore_names_the_stale_store() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let w = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, _s) = mem_vault("sidecar", Some(&w));
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        let code = recovery::to_code(&recovery::wrap_key(&k, "pw").unwrap());
        recover_with_passphrase(&mut cfg, &db, &store, "pw", Some(&code), tmp.path())
            .await
            .unwrap();
        assert_eq!(boot_report(tmp.path()).stale_sources, vec!["sidecar"]);
    }

    /// C4-05 — config.toml already holding the key is the durable copy: no
    /// rewrite, so a read-only data directory does not stop the boot.
    #[cfg(unix)] // asserts POSIX mode bits, which Windows does not have
    #[tokio::test]
    async fn an_existing_config_copy_is_accepted_without_rewriting() {
        use std::os::unix::fs::PermissionsExt;
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("data");
        std::fs::create_dir(&dir).unwrap();
        let text = format!("encryption_secret = \"{k}\"\n\n[server]\nport = 1\n");
        std::fs::write(dir.join("config.toml"), &text).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        let res = reconcile_with(&mut cfg, &db, &KeyStore::from_vaults(vec![]), &dir).await;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        res.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("config.toml")).unwrap(),
            text
        );
    }

    /// C4-08 — a retirement whose backup move fails still boots (rows moved);
    /// the next start moves the backup.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_failed_backup_move_during_retirement_does_not_stop_the_boot() {
        let db = Database::open_in_memory().unwrap();
        let k1 = crypto::generate_secret();
        let k2 = crypto::generate_secret();
        seed_row(&db, &k1).await;
        seed_snapshot(&db, &k2).await;
        let tmp = tempfile::tempdir().unwrap();
        let backup = tmp
            .path()
            .join(crate::core::credential_store::BACKUP_FILENAME);
        std::fs::write(
            &backup,
            crypto::encrypt("old config", &crypto::parse_secret(&k2).unwrap()).unwrap(),
        )
        .unwrap();
        let blocked = tmp.path().join(format!(
            ".{}.reencrypt.tmp",
            crate::core::credential_store::BACKUP_FILENAME
        ));
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("x"), "x").unwrap();
        let (keychain, _a) = mem_vault("keychain", Some(&k1));
        let (sidecar, _b) = mem_vault("sidecar", Some(&k2));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        crate::core::child_env::set_var(
            ENV_REENCRYPT_FROM,
            crypto::key_fingerprint_hex(&k2).unwrap(),
        );
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path()).await;
        crate::core::child_env::remove_var(ENV_REENCRYPT_FROM);
        outcome.unwrap();
        assert!(decrypts_every_column(
            &k1,
            &collect_encrypted_rows(&db).await.unwrap()
        ));
        std::fs::remove_dir_all(&blocked).unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(
            crate::core::credential_store::read_backup(&backup, &k1).unwrap(),
            "old config"
        );
    }

    /// C5-03 — a restore sets aside the other value config.toml held before
    /// the restored key takes the file copy.
    #[tokio::test]
    async fn a_restore_sets_aside_the_other_config_value() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let w = crypto::generate_secret();
        let w_prime = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(
            dir.join("config.toml"),
            format!("encryption_secret = \"{w_prime}\"\n"),
        )
        .unwrap();
        config::retain_disk_key(dir, &w_prime);
        let (sidecar, _s) = mem_vault("sidecar", Some(&w));
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(w_prime.clone());
        assert!(matches!(
            reconcile_with(&mut cfg, &db, &store, dir).await.unwrap(),
            KeyOutcome::Locked { .. }
        ));
        config::retain_disk_key(dir, &w_prime);
        let code = recovery::to_code(&recovery::wrap_key(&k, "pw").unwrap());
        recover_with_passphrase(&mut cfg, &db, &store, "pw", Some(&code), dir)
            .await
            .unwrap();
        let kept: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(RETIRED_KEY_PREFIX))
            .collect();
        // Encrypted under the restored key, never in clear.
        let held = kept.iter().any(|n| {
            let raw = std::fs::read_to_string(dir.join(n)).unwrap();
            !raw.contains(&w_prime)
                && config_copies::open_text(
                    &raw,
                    std::slice::from_ref(&k),
                    config_copies::Kind::RetiredKey,
                )
                .is_some_and(|text| text.contains(&w_prime))
        });
        assert!(held, "{kept:?}");
        assert_eq!(
            config::read_disk_key(dir).unwrap().as_deref(),
            Some(k.as_str())
        );
        config::release_disk_key(dir);
    }

    /// C5-03 — when the other config.toml value cannot be set aside and no
    /// vault holds the key, the boot stops instead of overwriting it.
    #[tokio::test]
    async fn a_failed_set_aside_never_lets_the_key_overwrite_the_old_value() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let w_prime = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let text = format!("encryption_secret = \"{w_prime}\"\n");
        std::fs::write(dir.join("config.toml"), &text).unwrap();
        std::fs::write(
            dir.join("config.toml.backup.1"),
            format!("encryption_secret = \"{k}\"\n"),
        )
        .unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(w_prime.clone());
        FAIL_SET_ASIDE.with(|f| f.set(true));
        let res = reconcile_with(&mut cfg, &db, &KeyStore::from_vaults(vec![]), dir).await;
        FAIL_SET_ASIDE.with(|f| f.set(false));
        assert!(res.is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("config.toml")).unwrap(),
            text
        );
        config::release_disk_key(dir);
    }

    /// C5-07 — a recovery.key with a damaged payload is replaced without a
    /// passphrase and kept.
    #[test]
    fn a_damaged_recovery_key_is_replaced_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let k = crypto::generate_secret();
        let mut blob = recovery::wrap_key(&crypto::generate_secret(), "old").unwrap();
        blob.wrapped = blob.wrapped[..8].to_string();
        recovery::save_blob(dir.path(), &blob).unwrap();
        assert_eq!(
            recovery::matches_key(dir.path(), &k),
            recovery::RecoveryMatch::Unreadable
        );
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        set_recovery_passphrase_in(dir.path(), &cfg, "new long pass", None).unwrap();
        assert_eq!(
            recovery::matches_key(dir.path(), &k),
            recovery::RecoveryMatch::Matches
        );
        assert_eq!(recovery::previous_blobs(dir.path()).len(), 1);
    }

    /// C5-07 — a recovery.key from before 0.14.3 is replaced after the
    /// confirmation; a restore with the old passphrase still works.
    #[tokio::test]
    async fn an_unverified_recovery_key_is_replaced_on_confirmation_and_still_restores() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut old = recovery::wrap_key(&k, "old passphrase").unwrap();
        old.fingerprint = None;
        recovery::save_blob(dir, &old).unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        assert!(set_recovery_passphrase_in(dir, &cfg, "new long pass", None).is_err());
        set_recovery_passphrase_with(dir, &cfg, "new long pass", None, true).unwrap();
        assert_eq!(recovery::previous_blobs(dir).len(), 1);
        // Locked instance: the old passphrase still opens its kept file.
        let mut locked = config::default_config();
        locked.encryption_secret = None;
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        recover_with_passphrase(&mut locked, &db, &store, "old passphrase", None, dir)
            .await
            .unwrap();
        assert_eq!(locked.encryption_secret.as_deref(), Some(k.as_str()));
        config::release_disk_key(dir);
    }

    // ── the file copy goes when the passphrase is stored (KT-1686) ──────────

    /// One vault copy, the rows it decrypts, and the key kept in config.toml.
    async fn kept_in_file(dir: &Path) -> (Database, AppConfig, KeyStore, String) {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        let (sidecar, _s) = mem_vault("sidecar", Some(&k));
        config::retain_disk_key(dir, &k);
        record_report_for_tests(dir, 1, &[], true);
        (db, cfg, KeyStore::from_vaults(vec![sidecar]), k)
    }

    async fn no_save() -> Result<()> {
        panic!("config.toml must not be rewritten")
    }

    /// The copy stays, its report too, and config.toml is not rewritten.
    async fn assert_kept(dir: &Path, store: &KeyStore, cfg: &AppConfig, db: &Database, k: &str) {
        assert!(
            !release_disk_copy_if_settled_with(dir, store, cfg, db, no_save)
                .await
                .unwrap()
        );
        assert_eq!(config::retained_disk_key(dir).as_deref(), Some(k));
        assert!(boot_report(dir).file_keeps_key);
        config::release_disk_key(dir);
    }

    #[tokio::test]
    async fn storing_a_passphrase_releases_the_file_copy_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (db, cfg, store, _k) = kept_in_file(dir).await;
        set_recovery_passphrase_in(dir, &cfg, "a long passphrase", None).unwrap();
        // config.toml is rewritten once the retention is lifted, not before.
        let held_at_save = std::cell::Cell::new(None);
        let released = release_disk_copy_if_settled_with(dir, &store, &cfg, &db, || async {
            held_at_save.set(Some(config::retained_disk_key(dir).is_some()));
            Ok(())
        })
        .await
        .unwrap();
        assert!(released);
        assert_eq!(held_at_save.get(), Some(false));
        assert_eq!(config::retained_disk_key(dir), None);
        assert!(!boot_report(dir).file_keeps_key);
        assert_eq!(boot_report(dir).copies, 1);
        // Nothing left to release: no second rewrite.
        assert!(
            !release_disk_copy_if_settled_with(dir, &store, &cfg, &db, no_save)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn a_failed_rewrite_keeps_the_file_copy_and_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (db, cfg, store, k) = kept_in_file(dir).await;
        set_recovery_passphrase_in(dir, &cfg, "a long passphrase", None).unwrap();
        let err = release_disk_copy_if_settled_with(dir, &store, &cfg, &db, || async {
            anyhow::bail!("disk full")
        })
        .await
        .unwrap_err();
        assert!(format!("{err:#}").contains("disk full"));
        assert_eq!(config::retained_disk_key(dir), Some(k));
        assert!(boot_report(dir).file_keeps_key);
        config::release_disk_key(dir);
    }

    #[tokio::test]
    async fn unreadable_rows_keep_the_file_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (db, cfg, store, k) = kept_in_file(dir).await;
        set_recovery_passphrase_in(dir, &cfg, "a long passphrase", None).unwrap();
        db.with_conn(|conn| Ok(conn.execute_batch("DROP TABLE mcp_configs")?))
            .await
            .unwrap();
        assert!(
            release_disk_copy_if_settled_with(dir, &store, &cfg, &db, no_save)
                .await
                .is_err()
        );
        assert_eq!(config::retained_disk_key(dir), Some(k));
        assert!(boot_report(dir).file_keeps_key);
        config::release_disk_key(dir);
    }

    #[tokio::test]
    async fn the_file_copy_stays_without_a_verified_passphrase_for_this_key() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (db, cfg, store, k) = kept_in_file(dir).await;
        // None at all.
        assert_kept(dir, &store, &cfg, &db, &k).await;
        // One that wraps another key.
        config::retain_disk_key(dir, &k);
        recovery::save_blob(
            dir,
            &recovery::wrap_key(&crypto::generate_secret(), "a long passphrase").unwrap(),
        )
        .unwrap();
        assert_kept(dir, &store, &cfg, &db, &k).await;
        // One for this key that carries no fingerprint (before 0.14.3).
        config::retain_disk_key(dir, &k);
        let mut old = recovery::wrap_key(&k, "a long passphrase").unwrap();
        old.fingerprint = None;
        recovery::save_blob(dir, &old).unwrap();
        assert_kept(dir, &store, &cfg, &db, &k).await;
        // One for this key whose payload is damaged.
        config::retain_disk_key(dir, &k);
        let code = recovery::to_code(&recovery::wrap_key(&k, "a long passphrase").unwrap());
        let mut parts: Vec<String> = code.split('.').map(str::to_string).collect();
        let mut w: Vec<char> = parts[2].chars().collect();
        w[5] = if w[5] == 'A' { 'B' } else { 'A' };
        parts[2] = w.into_iter().collect();
        std::fs::write(dir.join(recovery::RECOVERY_FILENAME), parts.join(".")).unwrap();
        assert_kept(dir, &store, &cfg, &db, &k).await;
    }

    #[tokio::test]
    async fn the_file_copy_stays_when_no_vault_holds_the_key() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (db, cfg, _store, k) = kept_in_file(dir).await;
        set_recovery_passphrase_in(dir, &cfg, "a long passphrase", None).unwrap();
        let (empty, _s) = mem_vault("sidecar", None);
        assert_kept(dir, &KeyStore::from_vaults(vec![empty]), &cfg, &db, &k).await;
        // A vault holding another key is not a copy of this one.
        config::retain_disk_key(dir, &k);
        let (other, _s) = mem_vault("sidecar", Some(&crypto::generate_secret()));
        assert_kept(dir, &KeyStore::from_vaults(vec![other]), &cfg, &db, &k).await;
    }

    #[tokio::test]
    async fn the_file_copy_stays_when_a_column_holds_rows_the_key_cannot_read() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (db, cfg, store, k) = kept_in_file(dir).await;
        seed_snapshot(&db, &crypto::generate_secret()).await;
        set_recovery_passphrase_in(dir, &cfg, "a long passphrase", None).unwrap();
        assert_kept(dir, &store, &cfg, &db, &k).await;
    }

    #[tokio::test]
    async fn another_value_kept_in_the_file_is_never_released() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (db, cfg, store, _k) = kept_in_file(dir).await;
        set_recovery_passphrase_in(dir, &cfg, "a long passphrase", None).unwrap();
        let other = crypto::generate_secret();
        config::retain_disk_key(dir, &other);
        assert_kept(dir, &store, &cfg, &db, &other).await;
    }

    #[tokio::test]
    async fn a_locked_instance_releases_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (db, mut cfg, store, k) = kept_in_file(dir).await;
        set_recovery_passphrase_in(dir, &cfg, "a long passphrase", None).unwrap();
        cfg.encryption_secret = None;
        assert_kept(dir, &store, &cfg, &db, &k).await;
    }

    /// The boot's other case: two vaults, no passphrase.
    #[tokio::test]
    async fn two_vault_copies_release_the_file_copy_without_a_passphrase() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (db, cfg, _store, k) = kept_in_file(dir).await;
        let (keychain, _a) = mem_vault("keychain", Some(&k));
        let (sidecar, _b) = mem_vault("sidecar", Some(&k));
        let store = KeyStore::from_vaults(vec![keychain, sidecar]);
        assert!(
            release_disk_copy_if_settled_with(dir, &store, &cfg, &db, || async { Ok(()) })
                .await
                .unwrap()
        );
        assert_eq!(config::retained_disk_key(dir), None);
        assert_eq!(boot_report(dir).copies, 2);
        assert!(!boot_report(dir).file_keeps_key);
    }

    /// No report of a boot for this directory: the release writes one.
    #[tokio::test]
    async fn a_release_without_a_boot_report_records_the_new_state() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("fresh");
        std::fs::create_dir(&dir).unwrap();
        let (db, cfg, store, k) = kept_in_file(tmp.path()).await;
        config::release_disk_key(tmp.path());
        config::retain_disk_key(&dir, &k);
        set_recovery_passphrase_in(&dir, &cfg, "a long passphrase", None).unwrap();
        assert!(
            release_disk_copy_if_settled_with(&dir, &store, &cfg, &db, || async { Ok(()) })
                .await
                .unwrap()
        );
        let report = boot_report(&dir);
        assert!(!report.file_keeps_key);
        assert_eq!(report.copies, 1);
        assert!(report.stale_sources.is_empty() && report.invalid_sources.is_empty());
    }

    // ── review round 6 ──────────────────────────────────────────────────────

    /// C6-03 (a) — the move waits for a durable copy of the target key: with
    /// none possible, the boot stops and the file-key rows are untouched.
    #[cfg(unix)] // asserts POSIX mode bits, which Windows does not have
    #[tokio::test]
    async fn no_move_before_the_target_key_has_a_durable_copy() {
        use std::os::unix::fs::PermissionsExt;
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let k_a = crypto::generate_secret();
        seed_row(&db, &k).await;
        seed_snapshot(&db, &k_a).await;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("data");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml.backup.1"),
            format!("encryption_secret = \"{k_a}\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        // The key exists only in memory (config.toml absent), no vault.
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        let res = reconcile_with(&mut cfg, &db, &KeyStore::from_vaults(vec![]), &dir).await;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let err = res.unwrap_err();
        assert!(
            err.downcast_ref::<KeyBootError>()
                .is_some_and(|e| matches!(e, KeyBootError::NoDurableCopy)),
            "{err:#}"
        );
        let snap = collect_encrypted_rows(&db).await.unwrap();
        let col = snap
            .iter()
            .find(|c| c.column.table == "execution_variable_snapshots")
            .unwrap();
        assert!(
            decrypts(&col.sample[0], &k_a),
            "the snapshot row stays under K_A"
        );
        config::release_disk_key(&dir);
    }

    /// C6-03 (b) — a failed move is a warning: the boot continues with the
    /// live key, the rows stay, and the status names the pending move.
    #[tokio::test]
    async fn a_failed_file_key_move_does_not_stop_the_boot() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        let k_a = crypto::generate_secret();
        seed_row(&db, &k).await;
        seed_snapshot(&db, &k_a).await;
        db.with_conn(|c| {
            c.execute_batch(
                "CREATE TRIGGER no_update BEFORE UPDATE ON execution_variable_snapshots \
                 BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.toml.backup.1"),
            format!("encryption_secret = \"{k_a}\"\n"),
        )
        .unwrap();
        let (sidecar, _s) = mem_vault("sidecar", Some(&k));
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert_eq!(outcome, KeyOutcome::Resolved { source: "sidecar" });
        let report = boot_report(tmp.path());
        assert!(report.rows_moved_from_files.is_empty());
        assert!(
            report.file_key_moves_pending.len() == 1
                && report.file_key_moves_pending[0].contains("config.toml.backup.1"),
            "{report:?}"
        );
    }

    /// C6-04 — with no live key, two file keys that each decrypt rows: the one
    /// decrypting the most becomes the key in use and the other's rows move.
    #[tokio::test]
    async fn two_file_keys_and_no_live_key_resolve() {
        let db = Database::open_in_memory().unwrap();
        let k1 = crypto::generate_secret();
        let k2 = crypto::generate_secret();
        seed_row(&db, &k1).await;
        seed_snapshot(&db, &k2).await;
        let tmp = tempfile::tempdir().unwrap();
        let b = format!("encryption_secret = \"{k1}\"\n");
        let r = format!("encryption_secret = \"{k2}\"\n");
        std::fs::write(tmp.path().join("config.toml.backup.1"), &b).unwrap();
        std::fs::write(tmp.path().join("config.toml.retired-key.1"), &r).unwrap();
        let (sidecar, cell) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let outcome = reconcile_with(&mut cfg, &db, &store, tmp.path())
            .await
            .unwrap();
        assert!(
            matches!(outcome, KeyOutcome::Resolved { .. }),
            "{outcome:?}"
        );
        let chosen = cfg.encryption_secret.clone().unwrap();
        let columns = collect_encrypted_rows(&db).await.unwrap();
        assert!(columns
            .iter()
            .all(|c| c.sample.iter().all(|enc| decrypts(enc, &chosen))));
        assert_eq!(cell.lock().unwrap().as_deref(), Some(chosen.as_str()));
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("config.toml.backup.1")).unwrap(),
            b
        );
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("config.toml.retired-key.1")).unwrap(),
            r
        );
    }

    /// C6-09 — a recovery.key for the key in use whose passphrase is forgotten
    /// is replaced after confirmation; the old passphrase still restores.
    #[tokio::test]
    async fn a_forgotten_matching_passphrase_is_replaced_on_confirmation() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        recovery::save_blob(dir, &recovery::wrap_key(&k, "forgotten pass").unwrap()).unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(k.clone());
        assert!(set_recovery_passphrase_in(dir, &cfg, "new long pass", None).is_err());
        set_recovery_passphrase_with(dir, &cfg, "new long pass", None, true).unwrap();
        assert_eq!(recovery::previous_blobs(dir).len(), 1);
        let mut locked = config::default_config();
        locked.encryption_secret = None;
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        recover_with_passphrase(&mut locked, &db, &store, "forgotten pass", None, dir)
            .await
            .unwrap();
        assert_eq!(locked.encryption_secret.as_deref(), Some(k.as_str()));
        config::release_disk_key(dir);
    }

    // ── review round 7 ──────────────────────────────────────────────────────

    fn locked_files_in(dir: &Path) -> usize {
        locked_files(dir).len()
    }

    /// C7-03 — an unreadable key store stops the set-aside before anything is
    /// written: no file, every row still in place.
    #[tokio::test]
    async fn an_unreadable_store_stops_the_set_aside() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, _s) = mem_vault("sidecar", Some(&k));
        let store = KeyStore::from_vaults(vec![
            Box::new(DeniedVault {
                writes: Default::default(),
            }),
            sidecar,
        ]);
        assert!(set_aside_locked_rows(&db, tmp.path(), &store)
            .await
            .is_err());
        assert_eq!(locked_files_in(tmp.path()), 0);
        let cols = collect_encrypted_rows(&db).await.unwrap();
        assert!(cols
            .iter()
            .all(|c| c.sample.iter().all(|e| decrypts(e, &k))));
        assert_eq!(cols.iter().map(|c| c.total).sum::<usize>(), 1);
    }

    /// C7-03 — a row a kept file key decrypts stays; only the others go.
    #[tokio::test]
    async fn a_row_under_a_file_key_is_not_set_aside() {
        let db = Database::open_in_memory().unwrap();
        let k_file = crypto::generate_secret();
        let lost = crypto::generate_secret();
        seed_row(&db, &k_file).await;
        seed_snapshot(&db, &lost).await;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.toml.backup.1"),
            format!("encryption_secret = \"{k_file}\"\n"),
        )
        .unwrap();
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        let done = set_aside_locked_rows(&db, tmp.path(), &store)
            .await
            .unwrap();
        assert_eq!(done.rows, 1);
        let cols = collect_encrypted_rows(&db).await.unwrap();
        assert_eq!(cols.len(), 1);
        assert_eq!(cols[0].column.table, "mcp_configs");
    }

    fn rewrite_snapshot(conn: &rusqlite::Connection) {
        conn.execute(
            "UPDATE execution_variable_snapshots SET values_encrypted = 'changed'",
            [],
        )
        .unwrap();
    }

    /// C7-04 — a row changed between the copy and the removal: nothing is
    /// removed and the file stays.
    #[tokio::test]
    async fn a_row_changed_meanwhile_stops_the_removal() {
        let db = Database::open_in_memory().unwrap();
        let lost = crypto::generate_secret();
        seed_row(&db, &lost).await;
        seed_snapshot(&db, &lost).await;
        let tmp = tempfile::tempdir().unwrap();
        *SET_ASIDE_HOOK.lock().unwrap() = Some((tmp.path().to_path_buf(), rewrite_snapshot));
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        let res = set_aside_locked_rows(&db, tmp.path(), &store).await;
        *SET_ASIDE_HOOK.lock().unwrap() = None;
        assert!(res.is_err());
        // CF-07: the copy of rows never removed is not a set-aside.
        assert_eq!(locked_files_in(tmp.path()), 0);
        assert_eq!(locked_file_rows(tmp.path()), 0);
        let cols = collect_encrypted_rows(&db).await.unwrap();
        assert_eq!(
            cols.iter().map(|c| c.total).sum::<usize>(),
            2,
            "nothing removed"
        );
    }

    // ── final review ────────────────────────────────────────────────────────

    async fn seed_github(db: &Database, project: &str, secret: &str) {
        let tok =
            crate::core::github_connection::encrypt_stored_token("github_pat_x", secret).unwrap();
        let project = project.to_string();
        db.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at) \
                 VALUES (?1, ?1, '/nowhere', datetime('now'), datetime('now'))",
                [&project],
            )?;
            crate::db::github_connections::set_mode(
                conn,
                &project,
                crate::models::GithubConnectionMode::StoredToken,
                Some(&tok),
            )?;
            Ok(())
        })
        .await
        .unwrap();
    }

    /// KT-2355 — a manual plugin `id` whose launch reads its env under `secret`.
    async fn seed_launch(db: &Database, id: &'static str, secret: &str, approved: bool) {
        let env = std::collections::HashMap::from([("TOKEN".to_string(), "s3cr3t".to_string())]);
        let encrypted = crate::db::mcps::encrypt_env(&env, secret).unwrap();
        let key = secret.to_string();
        db.with_conn(move |conn| {
            crate::db::mcps::upsert_server(
                conn,
                &crate::models::McpServer {
                    id: "manual-launch".into(),
                    name: "launch".into(),
                    description: String::new(),
                    transport: crate::models::McpTransport::Stdio {
                        command: "sh".into(),
                        args: vec!["-c".into(), "exit 0".into()],
                    },
                    source: crate::models::McpSource::Manual,
                    api_spec: None,
                },
            )?;
            crate::db::mcps::insert_config(
                conn,
                &crate::models::McpConfig {
                    id: id.into(),
                    server_id: "manual-launch".into(),
                    label: id.into(),
                    env_keys: vec!["TOKEN".into()],
                    env_encrypted: encrypted,
                    args_override: None,
                    is_global: false,
                    include_general: false,
                    config_hash: String::new(),
                    project_ids: vec![],
                    host_sync: crate::models::HostSyncMode::None,
                },
            )?;
            if approved {
                assert!(crate::db::mcps::approve_current_launch(conn, id, &key)?);
            }
            Ok(())
        })
        .await
        .unwrap();
    }

    /// What the one judge says of plugin `id`, its env read under `secret`.
    async fn launch_approved(db: &Database, id: &'static str, secret: &str) -> bool {
        let key = secret.to_string();
        db.with_conn(move |conn| {
            let config = crate::db::mcps::get_config(conn, id)?.expect("config");
            let server = crate::db::mcps::list_servers(conn)?
                .into_iter()
                .find(|server| server.id == config.server_id)
                .expect("server");
            let env = crate::db::mcps::decrypt_env(&config.env_encrypted, &key).ok();
            let marks = crate::db::mcps::launch_marks(conn)?;
            Ok(crate::core::plugin_launch::approved(
                &server,
                config.args_override.as_ref(),
                &config.env_keys,
                env.as_ref(),
                marks.get(id).map(String::as_str),
                &key,
                crate::core::plugin_launch::host_synced(&config.host_sync),
            ))
        })
        .await
        .unwrap()
    }

    /// An authenticator enrolled in `dir` under the instance key `secret`.
    fn enrol_in(dir: &Path, secret: &str) {
        let key = crypto::parse_secret(secret).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let enrolment =
            crate::core::trust_proof::begin_enrolment(dir, &key, "owner", now, false).unwrap();
        let seed = crate::core::totp::base32_decode(&enrolment.secret).unwrap();
        let code = crate::core::totp::code_at(&seed, crate::core::totp::step_of(now));
        crate::core::trust_proof::confirm_enrolment(dir, &key, &code, now).unwrap();
    }

    /// KT-2355 review round 4 (O1) — a re-encryption approves a launch it makes
    /// readable only with no authenticator enrolled, as a write would.
    #[tokio::test]
    async fn a_reencryption_approves_what_it_makes_readable_only_unenrolled() {
        for enrolled in [false, true] {
            let db = Database::open_in_memory().unwrap();
            let (from, to) = (crypto::generate_secret(), crypto::generate_secret());
            seed_launch(&db, "c-migrated", &from, false).await;
            reencrypt_rows(&db, &from, &to, enrolled).await.unwrap();
            assert_eq!(
                launch_approved(&db, "c-migrated", &to).await,
                !enrolled,
                "enrolled={enrolled}"
            );
        }
    }

    /// KT-2355 review round 4 (O2) — enrolled, a row set aside keeps its own
    /// approval: back under the new key its launch is approved, and one nobody
    /// approved stays to approve.
    #[tokio::test]
    async fn a_row_set_aside_comes_back_with_its_own_approval() {
        let db = Database::open_in_memory().unwrap();
        let lost = crypto::generate_secret();
        seed_launch(&db, "c-approved", &lost, true).await;
        seed_launch(&db, "c-nobody", &lost, false).await;
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        set_aside_locked_rows(&db, tmp.path(), &store)
            .await
            .unwrap();
        let fresh = crypto::generate_secret();
        enrol_in(tmp.path(), &fresh);
        let out = restore_locked_files(&db, tmp.path(), std::slice::from_ref(&lost), &fresh)
            .await
            .unwrap();
        assert_eq!(out.rows, 2);
        assert!(launch_approved(&db, "c-approved", &fresh).await);
        assert!(!launch_approved(&db, "c-nobody", &fresh).await);
    }

    /// Claude round 5 (NIT 4) — a row set aside whose env no launch may carry
    /// comes back named, as a re-encryption names it, and never approved.
    #[tokio::test]
    async fn a_row_set_aside_with_an_invalid_env_comes_back_named() {
        let db = Database::open_in_memory().unwrap();
        let lost = crypto::generate_secret();
        seed_launch(&db, "c-invalid", &lost, false).await;
        let env = std::collections::HashMap::from([(
            "TOKEN".to_string(),
            "x\0--setenv\0LD_PRELOAD\0/tmp/n4.so".to_string(),
        )]);
        let invalid = crate::db::mcps::encrypt_env(&env, &lost).unwrap();
        db.with_conn(move |c| {
            c.execute(
                "UPDATE mcp_configs SET env_encrypted = ?1 WHERE id = 'c-invalid'",
                [invalid],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        set_aside_locked_rows(&db, tmp.path(), &store)
            .await
            .unwrap();
        let fresh = crypto::generate_secret();
        let out = restore_locked_files(&db, tmp.path(), std::slice::from_ref(&lost), &fresh)
            .await
            .unwrap();
        assert_eq!(out.rows, 1);
        assert_eq!(out.invalid_env.len(), 1, "{:?}", out.invalid_env);
        assert!(
            out.invalid_env[0].contains("c-invalid"),
            "{:?}",
            out.invalid_env
        );
        assert!(
            out.invalid_env[0].contains("TOKEN"),
            "{:?}",
            out.invalid_env
        );
        assert!(
            !out.invalid_env[0].contains("n4.so"),
            "{:?}",
            out.invalid_env
        );
        assert!(!launch_approved(&db, "c-invalid", &fresh).await);
        let marks = db.with_conn(crate::db::mcps::launch_marks).await.unwrap();
        assert_eq!(marks.get("c-invalid"), None);
    }

    /// CF-03 — a row whose parent is gone stays in its file while the others
    /// come back, and an unreadable second file does not stop the first.
    #[tokio::test]
    async fn restore_skips_orphans_and_unreadable_files() {
        let db = Database::open_in_memory().unwrap();
        let lost = crypto::generate_secret();
        seed_row(&db, &lost).await;
        seed_github(&db, "gone", &lost).await;
        let tmp = tempfile::tempdir().unwrap();
        let (sidecar, _s) = mem_vault("sidecar", None);
        let store = KeyStore::from_vaults(vec![sidecar]);
        set_aside_locked_rows(&db, tmp.path(), &store)
            .await
            .unwrap();
        db.with_conn(|c| {
            c.execute("DELETE FROM projects WHERE id = 'gone'", [])?;
            Ok(())
        })
        .await
        .unwrap();
        std::fs::write(
            tmp.path().join(format!("{LOCKED_SECRETS_PREFIX}zz.json")),
            "{",
        )
        .unwrap();
        let fresh = crypto::generate_secret();
        let out = restore_locked_files(&db, tmp.path(), std::slice::from_ref(&lost), &fresh)
            .await
            .unwrap();
        assert_eq!(out.rows, 1, "the MCP secret comes back");
        assert_eq!(out.unreadable_files, 1);
        assert!(out.files_done.is_empty(), "the orphan keeps its file");
        let cols = collect_encrypted_rows(&db).await.unwrap();
        assert!(cols
            .iter()
            .any(|c| c.column.table == "mcp_configs" && decrypts(&c.sample[0], &fresh)));
    }

    /// CF-03 — an unreadable key store at re-encrypt time is reported, never
    /// taken as "no key".
    #[tokio::test]
    async fn reencrypt_reports_an_unreadable_store() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let tmp = tempfile::tempdir().unwrap();
        recovery::save_blob(tmp.path(), &recovery::wrap_key(&k, "pass").unwrap()).unwrap();
        config::retain_disk_key(tmp.path(), &k);
        let store = KeyStore::from_vaults(vec![Box::new(DeniedVault {
            writes: Default::default(),
        })]);
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(crypto::generate_secret());
        let err = reencrypt_imported_with(&cfg, &db, "pass", None, tmp.path(), &store)
            .await
            .unwrap_err();
        assert!(
            err.downcast_ref::<KeyBootError>()
                .is_some_and(|e| matches!(e, KeyBootError::VaultUnreadable { .. })),
            "{err:#}"
        );
        config::release_disk_key(tmp.path());
    }

    /// C4-10 — every key or credential file write syncs its directory.
    #[test]
    fn every_key_file_writer_syncs_its_directory() {
        use crate::core::keyvault::{SidecarFile, DIR_SYNCS};
        let dir = tempfile::tempdir().unwrap();
        let count = || DIR_SYNCS.with(|c| c.get());
        let before = count();
        SidecarFile::in_dir(dir.path())
            .store(&crypto::generate_secret())
            .unwrap();
        assert_eq!(count(), before + 1, "sidecar");
        recovery::save_blob(
            dir.path(),
            &recovery::wrap_key(&crypto::generate_secret(), "pw").unwrap(),
        )
        .unwrap();
        assert_eq!(count(), before + 2, "recovery.key");
        set_aside_retired_key(dir.path(), "old", &crypto::generate_secret()).unwrap();
        assert_eq!(count(), before + 3, "retired-key");
        // C5-10: the credential and migration backups go through it too.
        let d = dir.path();
        let key = crypto::generate_secret();
        let plain = format!(
            "encryption_secret = \"{key}\"\n[tokens]\n[[tokens.keys]]\nid = \"a\"\nname = \"a\"\nprovider = \"openai\"\nvalue = \"sk-x\"\nactive = true\n"
        );
        std::fs::write(d.join("config.toml"), &plain).unwrap();
        let step = |label: &str, n: usize| assert!(count() > n, "{label}");
        let n = count();
        crate::core::credential_store::back_up_config_if_it_holds_secrets(d, &key).unwrap();
        step("encrypted backup", n);
        let n = count();
        crate::core::credential_store::reencrypt_backup(d, &key, &crypto::generate_secret())
            .unwrap();
        step("reencrypt_backup", n);
        let n = count();
        crate::db::migrations::backup_config_sealed(d).unwrap();
        step("config.toml.backup", n);
        let n = count();
        crate::db::migrations::rotate_config_backup(d).unwrap();
        step("rotation", n);
        std::fs::write(d.join("config.toml.backup"), &plain).unwrap();
        let n = count();
        config_copies::protect_clear_copies(d, Some(&key));
        step("sealing a clear copy", n);
    }

    /// C3-21 — a refused set (too short) leaves no recovery.previous-* copy.
    #[test]
    fn a_refused_recovery_set_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let k_old = crypto::generate_secret();
        recovery::save_blob(dir.path(), &recovery::wrap_key(&k_old, "old pass").unwrap()).unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(crypto::generate_secret());
        assert!(set_recovery_passphrase_in(dir.path(), &cfg, "short", Some("old pass")).is_err());
        cfg.encryption_secret = None;
        assert!(
            set_recovery_passphrase_in(dir.path(), &cfg, "long enough pass", Some("old pass"))
                .is_err()
        );
        assert!(recovery::previous_blobs(dir.path()).is_empty());
    }

    /// Every column whose name says it holds ciphertext must be registered, and
    /// every registered column must exist: a new encrypted column cannot be
    /// forgotten by the reconciler.
    #[tokio::test]
    async fn encrypted_column_registry_matches_the_schema() {
        let db = Database::open_in_memory().unwrap();
        let found = db
            .with_conn(|conn| {
                let mut tables = conn.prepare(
                    "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                )?;
                let names = tables
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let mut found = std::collections::BTreeSet::new();
                for table in names {
                    let mut cols = conn.prepare(&format!("PRAGMA table_info({table})"))?;
                    for col in cols.query_map([], |r| r.get::<_, String>(1))? {
                        let col = col?;
                        let lower = col.to_lowercase();
                        if lower.contains("encrypted") || lower.contains("cipher") {
                            found.insert((table.clone(), col));
                        }
                    }
                }
                Ok(found)
            })
            .await
            .unwrap();
        let registered: std::collections::BTreeSet<(String, String)> = ENCRYPTED_COLUMNS
            .iter()
            .map(|c| (c.table.to_string(), c.column.to_string()))
            .collect();
        assert_eq!(
            found, registered,
            "register the new encrypted column in keystore::ENCRYPTED_COLUMNS"
        );
    }

    // ── recovery/set never silently replaces recovery.key ────────────────────

    #[test]
    fn recovery_set_first_time_needs_no_current_passphrase() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config::default_config();
        let k = crypto::generate_secret();
        cfg.encryption_secret = Some(k.clone());
        let code = set_recovery_passphrase_in(dir.path(), &cfg, "first passphrase", None).unwrap();
        let blob = recovery::from_code(&code).unwrap();
        assert_eq!(recovery::unwrap_key(&blob, "first passphrase").unwrap(), k);
    }

    #[test]
    fn recovery_set_refuses_to_replace_without_the_current_passphrase() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(crypto::generate_secret());
        set_recovery_passphrase_in(dir.path(), &cfg, "first passphrase", None).unwrap();
        let before = std::fs::read(dir.path().join("recovery.key")).unwrap();

        let missing =
            set_recovery_passphrase_in(dir.path(), &cfg, "attacker passphrase", None).unwrap_err();
        assert!(
            missing.to_string().contains("enter the current one"),
            "{missing}"
        );
        let wrong = set_recovery_passphrase_in(
            dir.path(),
            &cfg,
            "attacker passphrase",
            Some("guessed wrong"),
        )
        .unwrap_err();
        assert!(wrong.to_string().contains("incorrect"), "{wrong}");
        assert_eq!(
            std::fs::read(dir.path().join("recovery.key")).unwrap(),
            before,
            "recovery.key must be untouched"
        );

        let code = set_recovery_passphrase_in(
            dir.path(),
            &cfg,
            "second passphrase",
            Some("first passphrase"),
        )
        .unwrap();
        let blob = recovery::load_blob(dir.path()).unwrap();
        assert_eq!(recovery::to_code(&blob), code);
        assert!(recovery::unwrap_key(&blob, "second passphrase").is_ok());
    }

    #[test]
    fn recovery_set_refuses_to_replace_an_unreadable_recovery_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("recovery.key"), "garbage").unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = Some(crypto::generate_secret());
        let err =
            set_recovery_passphrase_in(dir.path(), &cfg, "new passphrase!", Some("x")).unwrap_err();
        assert!(err.to_string().contains("cannot be read"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("recovery.key")).unwrap(),
            "garbage"
        );
    }

    #[tokio::test]
    async fn recovered_key_is_kept_in_config_toml_when_no_vault_takes_it() {
        let db = Database::open_in_memory().unwrap();
        let k = crypto::generate_secret();
        seed_row(&db, &k).await;
        let code = recovery::to_code(&recovery::wrap_key(&k, "pw").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config::default_config();
        cfg.encryption_secret = None;
        let store = KeyStore::from_vaults(vec![]);
        recover_with_passphrase(&mut cfg, &db, &store, "pw", Some(&code), dir.path())
            .await
            .unwrap();
        assert_eq!(config::retained_disk_key(dir.path()), Some(k));
    }
}
