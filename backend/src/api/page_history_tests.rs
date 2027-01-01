use super::*;
use crate::core::bridge_token::AgentMarker;
use crate::models::KeepRevisionsRequest as Keep;

/// Two Artifacts of four revisions.
async fn kronn(home: &std::path::Path) -> AppState {
    crate::core::child_env::set_var("KRONN_DATA_DIR", home);
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    for id in ["a", "b"] {
        for number in 0..4 {
            save(&state, id, number).await;
        }
    }
    state
}

async fn save(state: &AppState, id: &'static str, number: u32) {
    if number == 0 {
        let create = move |conn: &rusqlite::Connection| {
            conn.execute(
                "INSERT INTO live_pages (id, title, slug, data_revision, created_at, updated_at)
                 VALUES (?1, ?1, ?1, 0, '2026-12-31T00:00:00Z', '2026-12-31T00:00:00Z')",
                [id],
            )?;
            Ok(())
        };
        state.db.with_conn(create).await.unwrap();
    }
    let request = serde_json::json!({ "html": format!("<h1>{number}</h1>") });
    let saved = crate::api::live_pages::update_html(
        State(state.clone()),
        Path(id.into()),
        Json(serde_json::from_value(request).unwrap()),
    );
    let saved = saved.await.0;
    assert!(saved.success, "{:?}", saved.error);
}

async fn count(state: &AppState, id: &str) -> u32 {
    let read = of_page(
        State(state.clone()),
        Path(id.into()),
        Query(Asked::default()),
    );
    read.await.0.data.unwrap().revisions
}

async fn said(state: &AppState, id: &str, kept: u32) -> crate::models::RemovableRevisions {
    let asked = Query(Asked {
        keep: Some(kept),
        ..Default::default()
    });
    let read = of_page(State(state.clone()), Path(id.into()), asked).await;
    read.0.data.unwrap().removable
}

async fn keep_all(state: &AppState, mark: AgentMark, kept: u32) -> ApiResponse<LivePagesHistory> {
    let asked = Query(Asked {
        keep: Some(kept),
        ..Default::default()
    });
    let said = of_all(State(state.clone()), asked).await.0.data.unwrap();
    let request = Json(Keep {
        kept: Some(kept),
        seen: said.removable.seen,
    });
    keep_on_all(State(state.clone()), None, mark, request)
        .await
        .0
}

#[tokio::test]
async fn the_setting_applies_at_once_and_to_every_later_save() {
    let home = tempfile::tempdir().unwrap();
    let state = kronn(home.path()).await;
    let seen = said(&state, "b", 3).await.seen;
    let own = Json(Keep {
        kept: Some(3),
        seen,
    });
    let own = keep_on_page(State(state.clone()), None, None, Path("b".into()), own);
    assert_eq!(own.await.0.data.unwrap().revisions, 3);

    let asked = Query(Asked {
        keep: Some(2),
        ..Default::default()
    });
    let said = of_all(State(state.clone()), asked).await.0.data.unwrap();
    assert_eq!((said.pages, said.revisions, said.kept), (2, 7, 0));
    assert_eq!((said.removable_pages, said.removable.revisions), (1, 2));

    let blind = Json(Keep {
        kept: Some(2),
        seen: String::new(),
    });
    let blind = keep_on_all(State(state.clone()), None, None, blind).await.0;
    assert_eq!(blind.error_code.as_deref(), Some("revisions_changed"));
    assert_eq!(state.config.read().await.server.page_revisions_kept, 0);

    let done = keep_all(&state, None, 2).await.data.unwrap();
    assert_eq!(
        (done.kept, done.revisions, done.removable.revisions),
        (2, 5, 0)
    );
    save(&state, "a", 9).await;
    save(&state, "b", 9).await;
    assert_eq!((count(&state, "a").await, count(&state, "b").await), (2, 3));
    let stored = crate::core::config::load().await.unwrap().unwrap();
    assert_eq!(stored.server.page_revisions_kept, 2);
}

#[tokio::test]
async fn an_agent_removes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let state = kronn(home.path()).await;
    let mark = || Some(Extension(AgentMarker::default()));
    assert!(!keep_all(&state, mark(), 1).await.success);
    let one = Json(Keep {
        kept: Some(1),
        seen: said(&state, "a", 1).await.seen,
    });
    let page = keep_on_page(State(state.clone()), None, mark(), Path("a".into()), one);
    assert!(!page.await.0.success);
    let asked = said(&state, "a", 1).await;
    let before = || {
        Json(RemoveRevisionsRequest {
            before: asked.before,
            seen: asked.seen.clone(),
        })
    };
    let once = remove(
        State(state.clone()),
        None,
        mark(),
        Path("a".into()),
        before(),
    );
    assert!(!once.await.0.success);
    assert_eq!(count(&state, "a").await, 4);

    let once = remove(State(state.clone()), None, None, Path("a".into()), before());
    assert_eq!(once.await.0.data.unwrap().revisions, 1);
}
