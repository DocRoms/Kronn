//! Test helper: the trust level a run holds is set by a human route only, and
//! `core::trust` forbids any other non-test file from calling `set_level`.
//! The owner's-browser step tests set it through this test-named file.

use crate::models::{TrustLevel, TrustScope};

pub(super) async fn set_instance_level(db: &crate::db::Database, level: TrustLevel) {
    db.with_conn(move |conn| {
        crate::db::trust::set_level(conn, TrustScope::Instance, None, level, "test")
    })
    .await
    .unwrap();
}
