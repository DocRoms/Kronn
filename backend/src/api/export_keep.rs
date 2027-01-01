//! KT-2580 — an export in which its owner keeps some of the masked values.
//!
//! The screen first reads what can be kept, by place ([`preview`]); the export
//! itself ([`export_kept`]) names that very content and selection in its path,
//! so the code, or the grant it buys, holds for nothing else.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::api::export_file::{
    failed, keep_forbidden, keep_needs_authenticator, keep_refused, ExportFile,
};
use crate::api::strong_confirm::{is_enrolled, Strong};
use crate::core::export_keep::{keep, offer};
use crate::models::{
    AcceptDataFormats, ApiResponse, ExportKeepPreview, ExportKeepRequest, ExportQuery, ExportedKind,
};
use crate::AppState;

/// POST /api/exports/preview — a masked export and its masked values, by place,
/// read at once: the summary, the choices and the approval are of one content.
pub async fn preview(
    State(state): State<AppState>,
    strong: Strong,
    headers: HeaderMap,
    Json(request): Json<ExportKeepRequest>,
) -> Result<Json<ApiResponse<ExportKeepPreview>>, Response> {
    only_the_screen(&strong, &headers)?;
    let enrolled = is_enrolled().await?;
    let file = export_file(&state, &request).await?;
    let content = serde_json::from_str(&file.body).map_err(failed)?;
    // Without an authenticator nothing can be kept, whatever was chosen before.
    let asked = if enrolled {
        selection(&request)
    } else {
        BTreeSet::new()
    };
    let offer = offer(&content, &file.originals, &asked);
    let data = state
        .db
        .with_dedicated_read_conn(move |conn| crate::db::data_export::offered(conn, &content))
        .await
        .map_err(failed)?;
    Ok(Json(ApiResponse::ok(ExportKeepPreview {
        offer,
        filename: file.filename,
        content: file.body,
        enrolled,
        data,
    })))
}

/// POST /api/exports/formats — the file left: the formats Kronn read from the values, shown with
/// it, become those of their datasets (KT-1820).
pub async fn accept_formats(
    State(state): State<AppState>,
    strong: Strong,
    headers: HeaderMap,
    Json(request): Json<AcceptDataFormats>,
) -> Result<Json<ApiResponse<u32>>, Response> {
    only_the_screen(&strong, &headers)?;
    let accepted = state.db.with_conn(move |conn| {
        let tx = conn.unchecked_transaction()?;
        let mut accepted = 0;
        for format in &request.formats {
            let page = &format.choice.page_id;
            let kept = crate::db::repository_bundles::restating(&tx, page, || {
                crate::db::data_export::accept(&tx, &format.choice, &format.seen)
            })?;
            accepted += u32::from(kept);
        }
        tx.commit()?;
        Ok(accepted)
    });
    Ok(Json(ApiResponse::ok(accepted.await.map_err(failed)?)))
}

/// POST /api/exports/{approval}/kept — the file, the chosen values in clear.
/// The gate has spent a code, or confirmed one still valid, before this runs.
pub async fn export_kept(
    State(state): State<AppState>,
    Path(approval): Path<String>,
    strong: Strong,
    headers: HeaderMap,
    Json(request): Json<ExportKeepRequest>,
) -> Result<Response, Response> {
    only_the_screen(&strong, &headers)?;
    // The gate spends a proof on every call of this route once an authenticator
    // is enrolled: no proof means there was none, whatever is enrolled by now.
    if !strong.proven() {
        return Err(keep_needs_authenticator());
    }
    let mut file = export_file(&state, &request).await?;
    let mut content = serde_json::from_str(&file.body).map_err(failed)?;
    keep(
        &mut content,
        &file.originals,
        &selection(&request),
        &approval,
    )
    .map_err(keep_refused)?;
    if let Some(field) = crate::core::bundle_folder::root_field(&content) {
        crate::db::repository_bundles::exported_as(&content, field);
    }
    file.body = serde_json::to_string_pretty(&content).map_err(failed)?;
    let mut response = file.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

/// An agent or a script reads an export by its own route, which hides the names
/// it may not see.
fn only_the_screen(strong: &Strong, headers: &HeaderMap) -> Result<(), Response> {
    let by_agent = headers.contains_key(crate::core::bridge_token::AGENT_MARKER_HEADER);
    if by_agent || !strong.from_screen() {
        return Err(keep_forbidden());
    }
    Ok(())
}

fn selection(request: &ExportKeepRequest) -> BTreeSet<String> {
    request.keep.iter().cloned().collect()
}

/// The file the download of the same object gives.
async fn export_file(
    state: &AppState,
    request: &ExportKeepRequest,
) -> Result<ExportFile, Response> {
    let id = request.id.clone();
    let query = ExportQuery {
        exclude: request.exclude.join(","),
        include: request.include.join(","),
        data: Some(request.data.clone()),
        ..Default::default()
    };
    match request.kind {
        ExportedKind::Page => {
            let (bundle, originals) = super::artifact_portability::masked_bundle(state, id, &query)
                .await
                .map_err(failed)?;
            let slug = bundle.artifact.slug.clone();
            ExportFile::of(&slug, "kronn-artifact.json", &bundle, originals)
        }
        ExportedKind::Workflow => {
            let limits = crate::api::workflows::EXPORT_LIMITS;
            crate::api::workflows::workflow_export_file(state, id, false, None, &query, limits)
                .await
        }
        ExportedKind::QuickPrompt => {
            crate::api::quick_prompts::quick_prompt_export_file(state, id).await
        }
        ExportedKind::QuickApi => crate::api::quick_apis::quick_api_export_file(state, id).await,
        ExportedKind::QuickExec => crate::api::quick_execs::quick_exec_export_file(state, id).await,
    }
}
