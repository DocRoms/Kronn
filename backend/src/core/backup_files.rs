//! KT-2141 — the database copies Kronn leaves on disk: scheduled and manual
//! backups, pre-upgrade copies, and what an interrupted copy left behind.
//!
//! On 28/11 a 1.8 TB disk had 2.6 GB free: eight `.kronn-auto-*.db.partial`
//! directories (130 GB, the oldest three weeks old) that nothing ever removed,
//! and seven full backups of a 24 GB base. This module names those files,
//! bounds the scheduled ones by count and by bytes, sweeps the leftovers at
//! boot, and lists everything for the disk report and its purge.
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Utc};

use crate::core::db_reclaim::MAINTENANCE_LOCK;

/// Prefix + extension for scheduled backup files (distinct enough to prune
/// safely without touching unrelated files in a shared dir).
pub const BACKUP_PREFIX: &str = "kronn-auto-";
pub const BACKUP_EXT: &str = "db";
/// What a copy writes into before its rename: `.<name>.partial/`.
pub const PARTIAL_SUFFIX: &str = ".partial";

const GIB: u64 = 1024 * 1024 * 1024;
/// Default byte budget of the scheduled backups (`KRONN_BACKUP_MAX_GIB`).
pub const DEFAULT_BACKUP_MAX_GIB: u64 = 20;

/// Where scheduled backups go: `KRONN_BACKUP_DIR` if set (operator points this
/// at a bind-mounted host dir OUTSIDE the data volume), else `<data_dir>/backups`
/// (same place as the manual backup — in-volume, logged as a warning). Returns
/// `(dir, is_external)`.
pub fn resolve_backup_dir(data_dir: &Path) -> (PathBuf, bool) {
    match crate::core::child_env::var("KRONN_BACKUP_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
    {
        Some(dir) => (PathBuf::from(dir.trim()), true),
        None => (data_dir.join("backups"), false),
    }
}

/// Timestamped backup filename for a given instant.
pub fn backup_filename(now: DateTime<Utc>) -> String {
    format!(
        "{BACKUP_PREFIX}{}.{BACKUP_EXT}",
        now.format("%Y%m%d-%H%M%S")
    )
}

/// True when `name` is one of our scheduled backup files.
pub fn is_backup_name(name: &str) -> bool {
    name.starts_with(BACKUP_PREFIX) && name.ends_with(&format!(".{BACKUP_EXT}"))
}

/// Parse an env var, falling back to `default` when unset. A SET but
/// unparseable value warns instead of silently defaulting.
pub fn env_or_default<T: std::str::FromStr + std::fmt::Display>(var: &str, default: T) -> T {
    match crate::core::child_env::var(var) {
        Ok(s) => s.trim().parse().unwrap_or_else(|_| {
            tracing::warn!(target: "backup", "{var}={s:?} is not a valid number — using default {default}");
            default
        }),
        Err(_) => default,
    }
}

/// How many scheduled backups are kept, and how many bytes they may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupRetention {
    pub keep: usize,
    /// `0` = no byte bound.
    pub max_bytes: u64,
}

impl BackupRetention {
    /// `KRONN_BACKUP_KEEP` (default 7) and `KRONN_BACKUP_MAX_GIB` (default 20).
    pub fn from_env() -> Self {
        Self {
            keep: env_or_default("KRONN_BACKUP_KEEP", 7),
            max_bytes: env_or_default("KRONN_BACKUP_MAX_GIB", DEFAULT_BACKUP_MAX_GIB)
                .saturating_mul(GIB),
        }
    }
}

/// Free bytes a backup must leave on its volume: `server.disk_critical_gib`,
/// the floor under which Kronn already refuses to provision a worktree.
pub fn backup_floor_bytes() -> u64 {
    crate::core::worktree::configured_disk_thresholds()
        .1
        .saturating_mul(GIB)
}

/// The size of a file or of a directory tree, in bytes.
fn tree_bytes(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::read_dir(path)
            .map(|entries| entries.flatten().map(|e| tree_bytes(&e.path())).sum())
            .unwrap_or(0),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

/// Delete the oldest scheduled backups in `dir` until at most `keep` remain
/// and they hold at most `max_bytes` (`0` = no byte bound). The newest one is
/// always kept: a budget smaller than one backup must not leave none. Only
/// touches files matching our prefix/ext. Returns how many were removed.
pub fn prune_backups(dir: &Path, retention: BackupRetention) -> usize {
    let mut ours: Vec<(PathBuf, u64)> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(is_backup_name)
            })
            .map(|p| {
                let bytes = tree_bytes(&p);
                (p, bytes)
            })
            .collect(),
        Err(e) => {
            tracing::warn!(target: "backup", "cannot list backup dir {}: {e} — pruning skipped", dir.display());
            return 0;
        }
    };
    // Newest first: the timestamped names sort chronologically.
    ours.sort_by(|a, b| b.0.cmp(&a.0));
    let mut held = 0u64;
    let mut removed = 0;
    for (index, (path, bytes)) in ours.into_iter().enumerate() {
        let over_count = index >= retention.keep;
        let over_bytes = retention.max_bytes > 0 && index > 0 && held + bytes > retention.max_bytes;
        if !over_count && !over_bytes {
            held += bytes;
            continue;
        }
        match remove_with_companions(&path) {
            Ok(()) => removed += 1,
            // A permissions problem on an external KRONN_BACKUP_DIR would
            // otherwise accumulate backups unbounded while logging success.
            Err(e) => tracing::warn!(target: "backup", "failed to prune {}: {e}", path.display()),
        }
    }
    removed
}

/// [`prune_backups`] by count only.
pub fn prune_old_backups(dir: &Path, keep_n: usize) -> usize {
    prune_backups(
        dir,
        BackupRetention {
            keep: keep_n,
            max_bytes: 0,
        },
    )
}

/// A database file with the `-wal`, `-shm` and `-journal` a reader left.
fn remove_with_companions(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        return std::fs::remove_dir_all(path);
    }
    std::fs::remove_file(path)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let companion = PathBuf::from(format!("{}{suffix}", path.display()));
        if companion.exists() {
            std::fs::remove_file(companion)?;
        }
    }
    Ok(())
}

/// What a database copy on disk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum BackupKind {
    /// A scheduled backup (`kronn-auto-*.db`), pruned by count and bytes.
    Auto,
    /// A backup made from Settings (`kronn-*.db`), kept until deleted.
    Manual,
    /// The copy taken before a migration (`kronn.db.backup`, `kronn.db.pre-*`).
    PreMigration,
    /// What an interrupted copy left: a `.partial` directory, a staging file,
    /// a journal whose backup is gone.
    Partial,
}

/// One database copy, as the disk report lists it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BackupFile {
    pub name: String,
    pub path: String,
    pub kind: BackupKind,
    /// With its `-wal`/`-shm` companions, or the whole `.partial` tree.
    pub bytes: u64,
    pub modified_at: Option<DateTime<Utc>>,
}

/// The kind of `name` in the backup dir (`in_data_dir` false) or beside the
/// database (`true`); `None` for a file that is not a database copy.
fn classify(name: &str, in_data_dir: bool, siblings: &[String]) -> Option<BackupKind> {
    if in_data_dir {
        return if name == "kronn.db.backup.tmp" {
            Some(BackupKind::Partial)
        } else if name == "kronn.db.backup" || name.starts_with("kronn.db.pre-") {
            (!["-wal", "-shm", "-journal"]
                .iter()
                .any(|suffix| name.ends_with(suffix)))
            .then_some(BackupKind::PreMigration)
        } else {
            None
        };
    }
    if name.starts_with(".kronn") && name.ends_with(&format!(".{BACKUP_EXT}{PARTIAL_SUFFIX}")) {
        return Some(BackupKind::Partial);
    }
    if let Some(base) = name.strip_suffix("-journal") {
        // A hot journal beside its backup is part of it; alone, it is waste.
        return (name.starts_with("kronn-") && !siblings.iter().any(|s| s == base))
            .then_some(BackupKind::Partial);
    }
    if is_backup_name(name) {
        return Some(BackupKind::Auto);
    }
    (name.starts_with("kronn") && name.ends_with(&format!(".{BACKUP_EXT}")))
        .then_some(BackupKind::Manual)
}

fn list_dir(dir: &Path, in_data_dir: bool) -> Vec<BackupFile> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    let mut files: Vec<BackupFile> = names
        .iter()
        .filter_map(|name| {
            let kind = classify(name, in_data_dir, &names)?;
            let path = dir.join(name);
            let companions: u64 = ["-wal", "-shm"]
                .iter()
                .map(|suffix| tree_bytes(Path::new(&format!("{}{suffix}", path.display()))))
                .sum();
            let modified_at = std::fs::symlink_metadata(&path)
                .and_then(|meta| meta.modified())
                .ok()
                .map(DateTime::<Utc>::from);
            Some(BackupFile {
                name: name.clone(),
                path: path.to_string_lossy().to_string(),
                kind,
                bytes: tree_bytes(&path) + companions,
                modified_at,
            })
        })
        .collect();
    files.sort_by(|a, b| b.modified_at.cmp(&a.modified_at).then(a.name.cmp(&b.name)));
    files
}

/// Every database copy: the backup dir's, then the pre-upgrade ones beside
/// `db_path`. The backup dir may be the data dir's own `backups/`.
pub(crate) fn list_backups(db_path: &Path) -> Vec<BackupFile> {
    let data_dir = db_path.parent().unwrap_or(Path::new("."));
    let (dir, _) = resolve_backup_dir(data_dir);
    let mut files = list_dir(&dir, false);
    if dir != data_dir.join("backups") {
        files.extend(list_dir(&data_dir.join("backups"), false));
    }
    files.extend(list_dir(data_dir, true));
    files
}

/// KT-2141 — remove what interrupted copies left behind. Called at boot,
/// under the maintenance lock, so no copy of this process is under way. Returns
/// the removed paths.
pub(crate) fn sweep_partials(db_path: &Path) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for file in list_backups(db_path) {
        if file.kind != BackupKind::Partial {
            continue;
        }
        let path = PathBuf::from(&file.path);
        match remove_with_companions(&path) {
            Ok(()) => {
                tracing::info!(target: "backup", "removed {} ({} MB) left by an interrupted copy", path.display(), file.bytes / (1024 * 1024));
                removed.push(path);
            }
            Err(e) => tracing::warn!(target: "backup", "cannot remove {}: {e}", path.display()),
        }
    }
    removed
}

/// Sweep the leftovers once, at boot, in the background. Spawned in BOTH
/// binaries next to the run retention.
pub fn spawn_boot_sweep(db_path: PathBuf) {
    if db_path.to_string_lossy() == ":memory:" {
        return;
    }
    tokio::spawn(async move {
        let _maintenance = MAINTENANCE_LOCK.lock().await;
        let _ = tokio::task::spawn_blocking(move || sweep_partials(&db_path)).await;
    });
}

/// Why the last backup was refused, until one succeeds.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BackupRefusal {
    pub at: DateTime<Utc>,
    pub reason: String,
}

static LAST_REFUSAL: Mutex<Option<BackupRefusal>> = Mutex::new(None);

/// Record a refused backup (`Some`) or clear it after a success (`None`).
pub fn record_refusal(reason: Option<String>) {
    let mut last = LAST_REFUSAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *last = reason.map(|reason| BackupRefusal {
        at: Utc::now(),
        reason,
    });
}

pub fn last_refusal() -> Option<BackupRefusal> {
    LAST_REFUSAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// The backups section of the disk report.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BackupInventory {
    pub dir: String,
    /// `KRONN_BACKUP_DIR` points outside the data volume.
    pub external: bool,
    /// Newest first.
    pub files: Vec<BackupFile>,
    pub total_bytes: u64,
    /// Of those, what interrupted copies left.
    pub partial_bytes: u64,
    pub keep: u64,
    /// `0` = no byte bound.
    pub max_bytes: u64,
    /// Free space a backup must leave on its volume.
    pub min_free_bytes: u64,
    pub last_refusal: Option<BackupRefusal>,
}

pub fn inventory(db_path: &Path) -> BackupInventory {
    let data_dir = db_path.parent().unwrap_or(Path::new("."));
    let (dir, external) = resolve_backup_dir(data_dir);
    let files = list_backups(db_path);
    let retention = BackupRetention::from_env();
    BackupInventory {
        dir: dir.to_string_lossy().to_string(),
        external,
        total_bytes: files.iter().map(|f| f.bytes).sum(),
        partial_bytes: files
            .iter()
            .filter(|f| f.kind == BackupKind::Partial)
            .map(|f| f.bytes)
            .sum(),
        files,
        keep: retention.keep as u64,
        max_bytes: retention.max_bytes,
        min_free_bytes: backup_floor_bytes(),
        last_refusal: last_refusal(),
    }
}

/// One named copy the purge removed, or why it did not.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BackupPurgeItem {
    pub path: String,
    pub purged: bool,
    pub bytes: u64,
    pub reason: Option<String>,
}

/// Delete exactly the named copies. Each is looked up again now: a path the
/// listing does not give is refused, so nothing but a database copy goes. A
/// leftover is refused while a copy is under way: it may be that copy's.
pub async fn purge(db_path: &Path, paths: Vec<String>) -> Vec<BackupPurgeItem> {
    let copying = MAINTENANCE_LOCK.try_lock().is_err();
    let listed = list_backups(db_path);
    let mut items = Vec::new();
    for raw in paths {
        let Some(file) = listed.iter().find(|file| file.path == raw) else {
            items.push(BackupPurgeItem {
                path: raw,
                purged: false,
                bytes: 0,
                reason: Some("not a database copy Kronn lists: not Kronn's to delete".into()),
            });
            continue;
        };
        if copying && file.kind == BackupKind::Partial {
            items.push(BackupPurgeItem {
                path: raw,
                purged: false,
                bytes: 0,
                reason: Some("a backup or a compaction is running; try again when it ends".into()),
            });
            continue;
        }
        let path = PathBuf::from(&file.path);
        let outcome = tokio::task::spawn_blocking(move || remove_with_companions(&path)).await;
        items.push(match outcome {
            Ok(Ok(())) => BackupPurgeItem {
                path: raw,
                purged: true,
                bytes: file.bytes,
                reason: None,
            },
            Ok(Err(e)) => BackupPurgeItem {
                path: raw,
                purged: false,
                bytes: 0,
                reason: Some(e.to_string()),
            },
            Err(e) => BackupPurgeItem {
                path: raw,
                purged: false,
                bytes: 0,
                reason: Some(format!("delete failed: {e}")),
            },
        });
    }
    items
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: usize) {
        std::fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    /// KT-2141 — a copy cut short by a crash or a restart left its `.partial`
    /// directory for weeks; boot now removes it, and nothing else.
    #[test]
    #[serial_test::serial(backup_dir_env)]
    fn the_boot_sweep_removes_what_interrupted_copies_left_and_nothing_else() {
        crate::core::child_env::remove_var("KRONN_BACKUP_DIR");
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("kronn.db");
        write(&db, 10);
        write(&tmp.path().join("kronn.db.backup"), 10);
        write(&tmp.path().join("kronn.db.backup.tmp"), 10);
        let backups = tmp.path().join("backups");
        let partial = backups.join(".kronn-auto-20261108-060000.db.partial");
        std::fs::create_dir_all(&partial).unwrap();
        write(&partial.join("kronn-auto-20261108-060000.db"), 4096);
        let manual_partial = backups.join(".kronn-20261120-101010.db.partial");
        std::fs::create_dir_all(&manual_partial).unwrap();
        write(&backups.join("kronn-auto-20260707-092951.db-journal"), 512);
        write(&backups.join("kronn-auto-20261127-115607.db"), 100);
        write(&backups.join("kronn-auto-20261128-131649.db"), 100);
        write(&backups.join("kronn-auto-20261128-131649.db-journal"), 100);
        write(&backups.join("notes.txt"), 1);

        let removed = sweep_partials(&db);
        assert_eq!(removed.len(), 4, "{removed:?}");
        assert!(!partial.exists() && !manual_partial.exists());
        assert!(!backups
            .join("kronn-auto-20260707-092951.db-journal")
            .exists());
        assert!(!tmp.path().join("kronn.db.backup.tmp").exists());
        for kept in [
            db.clone(),
            tmp.path().join("kronn.db.backup"),
            backups.join("kronn-auto-20261127-115607.db"),
            backups.join("kronn-auto-20261128-131649.db"),
            backups.join("kronn-auto-20261128-131649.db-journal"),
            backups.join("notes.txt"),
        ] {
            assert!(kept.exists(), "{} is kept", kept.display());
        }
        assert!(sweep_partials(&db).is_empty());
    }

    /// KT-2141 — seven 24 GB backups held 168 GB: retention is bounded in
    /// bytes too, and the newest backup always stays.
    #[test]
    fn retention_by_bytes_keeps_the_newest_that_fit() {
        let tmp = tempfile::TempDir::new().unwrap();
        for day in 1..=5 {
            write(
                &tmp.path()
                    .join(format!("kronn-auto-2026110{day}-000000.db")),
                1000,
            );
        }
        write(&tmp.path().join("kronn-auto-20261101-000000.db-wal"), 50);
        let budget = BackupRetention {
            keep: 7,
            max_bytes: 2_500,
        };
        assert_eq!(prune_backups(tmp.path(), budget), 3);
        let mut left: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "kronn-auto-20261104-000000.db",
                "kronn-auto-20261105-000000.db"
            ],
            "the oldest go first, with their companions"
        );
        let tiny = BackupRetention {
            keep: 7,
            max_bytes: 10,
        };
        assert_eq!(prune_backups(tmp.path(), tiny), 1);
        assert!(tmp.path().join("kronn-auto-20261105-000000.db").exists());
    }

    #[tokio::test]
    #[serial_test::serial(backup_dir_env)]
    async fn the_purge_takes_only_listed_copies() {
        crate::core::child_env::remove_var("KRONN_BACKUP_DIR");
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("kronn.db");
        write(&db, 10);
        let backups = tmp.path().join("backups");
        std::fs::create_dir_all(backups.join(".kronn-auto-1.db.partial")).unwrap();
        write(&backups.join("kronn-20261120-101010.db"), 30);
        let inventory = inventory(&db);
        assert_eq!(inventory.files.len(), 2, "{inventory:?}");
        let items = purge(
            &db,
            vec![
                backups
                    .join("kronn-20261120-101010.db")
                    .to_string_lossy()
                    .to_string(),
                db.to_string_lossy().to_string(),
            ],
        )
        .await;
        assert!(items[0].purged, "{items:?}");
        assert_eq!(items[0].bytes, 30);
        assert!(!items[1].purged, "the live database is never listed");
        assert!(db.exists());
    }
}
