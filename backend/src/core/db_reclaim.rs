//! KT-2142 — giving the pages retention frees back to the filesystem.
//!
//! Compaction and deletion only grow SQLite's free list: the file keeps its
//! size. A base in `auto_vacuum = INCREMENTAL` gives pages back in small steps
//! that never hold the write connection long. Any other base needs one full
//! `VACUUM`, which also switches it to incremental, so it is the last one.
use std::path::Path;
use std::time::Duration;

use crate::db::Database;
use crate::models::DbCompaction;

/// Serializes the operations that copy or rebuild the whole database file
/// (scheduled and manual backups, compaction): two at once would double the
/// disk they need and race for the same free space.
pub static MAINTENANCE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub use crate::db::migrations::required_free_bytes;

/// Pages given back per incremental step: 10 MiB at the default page size.
pub const INCREMENTAL_PAGES: i64 = 2_560;

/// A pass reclaims on its own once this much is free and it is a quarter of
/// the file: below that, SQLite reuses the free pages for new runs anyway.
pub const RECLAIM_MIN_FREE_BYTES: u64 = 1024 * 1024 * 1024;

/// What a full `VACUUM` rewrites per second, measured low on purpose: the
/// estimate the UI shows must not promise less than the wait.
pub const VACUUM_BYTES_PER_SEC: u64 = 100 * 1024 * 1024;

/// Bytes of the pages the database actually uses: what `VACUUM INTO` writes.
pub fn live_bytes(conn: &rusqlite::Connection) -> anyhow::Result<u64> {
    let page_size: i64 = conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    let page_count: i64 = conn.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    let free_pages: i64 = conn.query_row("PRAGMA freelist_count", [], |r| r.get(0))?;
    Ok((page_count - free_pages).max(0) as u64 * page_size.max(0) as u64)
}

/// The file's page accounting and its vacuum mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageState {
    pub page_size: u64,
    pub page_count: u64,
    pub free_pages: u64,
    /// `0` none, `1` full, `2` incremental.
    pub auto_vacuum: i64,
}

impl PageState {
    pub fn read(conn: &rusqlite::Connection) -> anyhow::Result<Self> {
        let get = |pragma: &str| -> anyhow::Result<i64> {
            Ok(conn.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get(0))?)
        };
        Ok(Self {
            page_size: get("page_size")?.max(0) as u64,
            page_count: get("page_count")?.max(0) as u64,
            free_pages: get("freelist_count")?.max(0) as u64,
            auto_vacuum: get("auto_vacuum")?,
        })
    }

    pub fn free_bytes(&self) -> u64 {
        self.free_pages * self.page_size
    }

    pub fn file_bytes(&self) -> u64 {
        self.page_count * self.page_size
    }

    pub fn live_bytes(&self) -> u64 {
        self.file_bytes().saturating_sub(self.free_bytes())
    }

    pub fn incremental(&self) -> bool {
        self.auto_vacuum == 2
    }

    /// Worth giving back without being asked.
    pub(crate) fn freed_a_lot(&self) -> bool {
        self.free_bytes() >= RECLAIM_MIN_FREE_BYTES && self.free_bytes() * 4 >= self.file_bytes()
    }

    /// Seconds a full `VACUUM` of this base should take.
    pub(crate) fn vacuum_estimate_secs(&self) -> u64 {
        (self.live_bytes() / VACUUM_BYTES_PER_SEC).max(1)
    }
}

/// Refuse a copy that would not fit, with a message the operator can act on.
pub fn ensure_free_space(dir: &Path, required: u64, available: u64) -> anyhow::Result<()> {
    if available < required {
        anyhow::bail!(
            "not enough free space in {}: the copy needs about {} MB, {} MB are free",
            dir.display(),
            required / (1024 * 1024),
            available / (1024 * 1024)
        );
    }
    Ok(())
}

/// The `.db` file and its WAL, in bytes.
pub(crate) fn file_sizes(path: &Path) -> (u64, u64) {
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    (
        size(path),
        size(Path::new(&format!("{}-wal", path.display()))),
    )
}

/// KT-984 — give the free pages back to the filesystem: `VACUUM`, then a
/// truncating checkpoint. It rewrites the live data while holding the write
/// connection, so it is refused while a workflow run is active or when the
/// disk lacks room for the rebuilt copy (temporary file plus WAL). KT-2142:
/// it also switches the base to incremental vacuum, so it is needed once.
pub async fn compact_database(db: &Database) -> anyhow::Result<DbCompaction> {
    compact_database_with(db, |path| fs2::available_space(path)).await
}

pub async fn compact_database_with(
    db: &Database,
    available_space: fn(&Path) -> std::io::Result<u64>,
) -> anyhow::Result<DbCompaction> {
    if db.path().to_string_lossy() == ":memory:" {
        anyhow::bail!("the database is in memory; there is nothing to compact");
    }
    let Ok(_maintenance) = MAINTENANCE_LOCK.try_lock() else {
        anyhow::bail!("a backup or a compaction is already running; try again when it ends");
    };
    let path = db.path().clone();
    db.with_conn(move |conn| {
        if crate::db::workflows::has_running_run(conn)? {
            anyhow::bail!("workflow runs are in progress; compact the database once they finish");
        }
        let live = live_bytes(conn)?;
        let dir = path.parent().unwrap_or(Path::new("."));
        // The rebuilt copy goes through the WAL beside the database.
        ensure_free_space(dir, required_free_bytes(live), available_space(dir)?)?;
        // SQLite builds it first in a temporary file.
        let temp = std::env::temp_dir();
        ensure_free_space(&temp, required_free_bytes(live), available_space(&temp)?)?;
        let (file_bytes_before, wal_bytes_before) = file_sizes(&path);
        let started = std::time::Instant::now();
        tracing::info!(
            target: "run_retention",
            "VACUUM started: {} MB of live data, about {} s with database writes paused",
            live / (1024 * 1024),
            (live / VACUUM_BYTES_PER_SEC).max(1)
        );
        conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;")?;
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        let (file_bytes_after, wal_bytes_after) = file_sizes(&path);
        let report = DbCompaction {
            file_bytes_before,
            wal_bytes_before,
            file_bytes_after,
            wal_bytes_after,
            duration_ms: started.elapsed().as_millis() as u64,
        };
        tracing::info!(target: "run_retention", "VACUUM done: {report:?}");
        Ok(report)
    })
    .await
}

/// Give back every free page of an incremental base, [`INCREMENTAL_PAGES`] at
/// a time with `pause` between steps. Returns the bytes given back.
pub(crate) async fn incremental_reclaim(db: &Database, pause: Duration) -> anyhow::Result<u64> {
    let mut reclaimed = 0;
    loop {
        let (before, after) = db
            .with_conn(|conn| {
                let before = PageState::read(conn)?;
                if !before.incremental() || before.free_pages == 0 {
                    return Ok((before, before));
                }
                conn.execute_batch(&format!("PRAGMA incremental_vacuum({INCREMENTAL_PAGES});"))?;
                Ok((before, PageState::read(conn)?))
            })
            .await?;
        reclaimed += before.file_bytes().saturating_sub(after.file_bytes());
        if after.free_pages == 0 || after.page_count == before.page_count {
            break;
        }
        tokio::time::sleep(pause).await;
    }
    db.with_conn(|conn| {
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    })
    .await?;
    Ok(reclaimed)
}

#[cfg(all(test, feature = "full-tests"))]
pub(crate) mod tests {
    use super::*;

    /// A base as every install before KT-2142 has it: no auto-vacuum.
    pub(crate) async fn legacy_base(path: &Path) -> Database {
        let db = Database::open_path(&path.to_path_buf()).unwrap();
        let fresh = db.with_conn(PageState::read).await.unwrap();
        assert!(
            fresh.incremental(),
            "a new base starts incremental: {fresh:?}"
        );
        db.with_conn(|conn| Ok(conn.execute_batch("PRAGMA auto_vacuum = NONE; VACUUM;")?))
            .await
            .unwrap();
        drop(db);
        // Opening asks for incremental again; an existing base needs a VACUUM.
        Database::open_path(&path.to_path_buf()).unwrap()
    }

    async fn base_with_free_pages(dir: &Path) -> Database {
        let db = legacy_base(&dir.join("kronn.db")).await;
        db.with_conn(|conn| {
            conn.execute_batch(
                "CREATE TABLE filler(blob BLOB);
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 600)
                 INSERT INTO filler SELECT randomblob(16384) FROM n;
                 DELETE FROM filler WHERE rowid % 3 <> 0;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
        db
    }

    /// KT-2142 — one VACUUM switches an existing base to incremental; every
    /// later reclaim is incremental, in steps, without a rewrite.
    #[tokio::test]
    #[serial_test::serial(db_maintenance)]
    async fn the_one_vacuum_makes_every_later_reclaim_incremental() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = base_with_free_pages(tmp.path()).await;
        let state = db.with_conn(PageState::read).await.unwrap();
        assert!(!state.incremental(), "an existing base starts without it");
        assert!(state.free_pages > 300, "{state:?}");
        assert_eq!(
            incremental_reclaim(&db, Duration::ZERO).await.unwrap(),
            0,
            "nothing to step through before the switch"
        );

        compact_database(&db).await.unwrap();
        let state = db.with_conn(PageState::read).await.unwrap();
        assert!(state.incremental(), "{state:?}");
        assert_eq!(state.free_pages, 0);

        db.with_conn(|conn| {
            conn.execute_batch("DELETE FROM filler WHERE rowid % 2 = 0;")?;
            Ok(())
        })
        .await
        .unwrap();
        let freed = db.with_conn(PageState::read).await.unwrap();
        assert!(freed.free_pages > 100, "{freed:?}");
        let reclaimed = incremental_reclaim(&db, Duration::ZERO).await.unwrap();
        let after = db.with_conn(PageState::read).await.unwrap();
        assert_eq!(after.free_pages, 0, "{after:?}");
        assert_eq!(reclaimed, freed.file_bytes() - after.file_bytes());
        let (file, wal) = file_sizes(db.path());
        assert_eq!(file, after.file_bytes(), "the file itself shrank");
        assert_eq!(wal, 0);
    }

    #[test]
    fn a_pass_reclaims_on_its_own_only_past_a_gibibyte_and_a_quarter() {
        let gib_pages = RECLAIM_MIN_FREE_BYTES / 4096;
        let state = |page_count, free_pages| PageState {
            page_size: 4096,
            page_count,
            free_pages,
            auto_vacuum: 0,
        };
        assert!(state(gib_pages * 4, gib_pages).freed_a_lot());
        assert!(
            !state(gib_pages * 5, gib_pages).freed_a_lot(),
            "under a quarter"
        );
        assert!(!state(1_000, 900).freed_a_lot(), "under a GiB");
        // 22 GB of a 24 GB base, at 100 MB/s on the 2 GB left.
        let owner = PageState {
            page_size: 4096,
            page_count: 6_256_927,
            free_pages: 5_700_000,
            auto_vacuum: 0,
        };
        assert_eq!(owner.vacuum_estimate_secs(), 21);
    }
}
