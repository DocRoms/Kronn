//! One file of an Artifact, read from outside its frame (KT-2521).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::core::page_files::INDEX;
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct FileQuery {
    path: String,
    /// Absent: the revision shown now.
    revision: Option<String>,
}

/// GET /api/pages/{id}/files?path=…&revision=… — the bytes. Named by page, revision and
/// path only, never by content: a page reads its own files, and with `kronn-asset:<id>` a
/// file of the library of its project or of General.
pub async fn content(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(asked): Query<FileQuery>,
    headers: HeaderMap,
) -> Response {
    let pinned = asked.revision.is_some();
    let found = state
        .db
        .with_read_conn(move |conn| {
            crate::db::page_files::find(conn, &id, asked.revision.as_deref(), &asked.path)
        })
        .await;
    let served = match found {
        // Its source: this route never hands a page to run.
        Ok(Some(crate::db::page_files::Found::Index(html))) => {
            return (
                [
                    ("content-type", "text/plain; charset=utf-8"),
                    ("x-content-type-options", "nosniff"),
                    ("cache-control", "private, no-cache"),
                ],
                html,
            )
                .into_response()
        }
        Ok(Some(crate::db::page_files::Found::File(file))) => {
            let name = file.path.rsplit('/').next().unwrap_or(INDEX);
            super::assets::serve_content(name, &file.media_type, &file.sha256, &headers)
                .await
                .map(|mut response| {
                    // The same address shows another content after the next revision.
                    if !pinned {
                        response.headers_mut().insert(
                            axum::http::header::CACHE_CONTROL,
                            axum::http::HeaderValue::from_static("private, no-cache"),
                        );
                    }
                    response
                })
        }
        Ok(None) => return (StatusCode::NOT_FOUND, "no such file").into_response(),
        Err(error) => Err(error),
    };
    served.unwrap_or_else(|error| {
        tracing::warn!(target: "kronn::pages", "page file unreadable: {error:#}");
        (StatusCode::NOT_FOUND, "the file is missing on disk").into_response()
    })
}
