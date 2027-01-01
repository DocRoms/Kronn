use axum::{
    extract::{Path, Query, State},
    Json,
};
use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

use crate::models::{
    ApiErrorCode, ApiResponse, CreateLivePageDataset, CreateLivePageRequest,
    LinkLivePageDiscussionRequest, LivePage, LivePageDataset, LivePageDiscussionRelation,
    LivePageRevision, PublishLivePageRequest, UpdateLivePageHtmlRequest, UpdateLivePageRequest,
};
use crate::AppState;

const INVALID_SLUG_MESSAGE: &str = "Artifact slug must contain lowercase ASCII letters, digits and single '-' separators, and must not look like a page id";

/// Not a product limit: Kronn lets a Page weigh what its author wants. This
/// only stops a runaway writer from buffering gigabytes before SQLite refuses
/// them. Every path a Page travels fits it with room for JSON escaping and
/// datasets: the 64 MiB body limit of the write routes and the nginx gateway,
/// the 64 MiB bridge buffer of Kronn-launched agents and the 64 MiB artifact
/// bundle (#252). One path stays lower on purpose: the MCP bridge reads one
/// JSON-RPC request of at most 8 MiB (KT-1139), so an MCP agent writes a Page
/// of up to about 8 MiB in one call; heavier Pages come through the UI, an
/// import or the native tools.
pub const PAGE_HTML_SAFETY_BYTES: usize = 24 * 1024 * 1024;
/// Weight grades shown in the UI and sent as a write notice (#252).
pub const PAGE_HTML_HEAVY_BYTES: usize = 1024 * 1024;
pub const PAGE_HTML_VERY_HEAVY_BYTES: usize = 4 * 1024 * 1024;

pub fn validate_page_html(html: &str) -> Result<(), String> {
    if html.trim().is_empty() {
        return Err("Artifact HTML must be non-empty".into());
    }
    if html.len() > PAGE_HTML_SAFETY_BYTES {
        return Err(format!(
            "Artifact HTML is {}, above the {} safety bound",
            format_megabytes(html.len()),
            format_megabytes(PAGE_HTML_SAFETY_BYTES)
        ));
    }
    Ok(())
}

/// The notice a successful write carries when the HTML is heavy, for the
/// agent (`kronn_notice`); the Pages UI grades `html_size_bytes` itself.
pub(crate) fn page_html_weight_notice(bytes: usize) -> Option<String> {
    let advice = "consider optimizing it: WebP images, data moved to datasets, minification";
    if bytes > PAGE_HTML_VERY_HEAVY_BYTES {
        Some(format!(
            "Artifact HTML is {}: very heavy, {advice}.",
            format_megabytes(bytes)
        ))
    } else if bytes > PAGE_HTML_HEAVY_BYTES {
        Some(format!(
            "Artifact HTML is {}: heavy, {advice}.",
            format_megabytes(bytes)
        ))
    } else {
        None
    }
}

/// Base64 files above this in one write of data are accepted, and said (#893).
const EMBEDDED_DATA_NOTICE_BYTES: usize = 1024 * 1024;

pub(crate) fn embedded_data_notice<'a>(
    values: impl IntoIterator<Item = &'a serde_json::Value>,
) -> Option<String> {
    let bytes: usize = values
        .into_iter()
        .map(crate::core::page_split::embedded)
        .sum();
    (bytes > EMBEDDED_DATA_NOTICE_BYTES).then(|| {
        format!(
            "This data holds {} of files in base64, sent whole at each opening of the Artifact. \
             Put them in the library (asset_add) and store `kronn-asset:<id>` instead: a picture, a \
             sound or a video names it in `src`.",
            format_megabytes(bytes)
        )
    })
}

/// Binary megabytes, as the Pages UI prints them.
fn format_megabytes(bytes: usize) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

pub async fn capability(
    State(state): State<AppState>,
) -> Json<ApiResponse<crate::models::LivePagesCapability>> {
    match state
        .db
        .with_read_conn(crate::db::live_pages::pages_capability)
        .await
    {
        Ok(value) => Json(ApiResponse::ok(value)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to read Artifacts capability: {error}"),
        )),
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct ListLivePagesQuery {
    pub project_id: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ListLivePagesQuery>,
) -> Json<ApiResponse<Vec<LivePage>>> {
    let project_id = query.project_id.filter(|id| !id.trim().is_empty());
    match state
        .db
        .with_read_conn(move |conn| match project_id {
            Some(project_id) => {
                crate::db::live_pages::list_live_pages_for_project(conn, &project_id)
            }
            None => crate::db::live_pages::list_live_pages(conn),
        })
        .await
    {
        Ok(pages) => Json(ApiResponse::ok(pages)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to list Artifacts: {error}"),
        )),
    }
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<crate::models::LivePageDetail>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::live_pages::get_live_page(conn, &id))
        .await
    {
        Ok(Some(page)) => Json(ApiResponse::ok(page)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to load Artifact: {error}"),
        )),
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct LivePageDataQuery {
    /// The data revision the reader holds. Kept as text: a value that does
    /// not parse gets the full state rather than a refusal.
    pub since: Option<String>,
    /// The HTML revision id the reader shows.
    pub revision: Option<String>,
}

/// What changed on a Page since the reader's revision: the changed datasets
/// only, or the full state when the publication journal has a gap.
pub async fn data(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<LivePageDataQuery>,
) -> Json<ApiResponse<crate::models::LivePageDataDelta>> {
    let since = query
        .since
        .and_then(|value| value.trim().parse::<u64>().ok());
    let revision = query.revision.filter(|value| !value.is_empty());
    match state
        .db
        .with_read_conn(move |conn| {
            crate::db::live_pages::read_live_page_data(conn, &id, since, revision.as_deref())
        })
        .await
    {
        Ok(Some(delta)) => Json(ApiResponse::ok(delta)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to load Artifact data: {error}"),
        )),
    }
}

pub async fn revisions(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<crate::models::LivePageRevisionSummary>>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::live_pages::list_live_page_revisions(conn, &id))
        .await
    {
        Ok(revisions) if revisions.is_empty() => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Ok(revisions) => Json(ApiResponse::ok(revisions)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to load Artifact revisions: {error}"),
        )),
    }
}

/// GET /api/pages/{id}/revisions/{revision_id}: one revision with its HTML,
/// for the comparison the history list no longer carries (#252).
pub async fn revision(
    State(state): State<AppState>,
    Path((id, revision_id)): Path<(String, String)>,
) -> Json<ApiResponse<LivePageRevision>> {
    match state
        .db
        .with_read_conn(move |conn| {
            crate::db::live_pages::get_live_page_revision(conn, &id, &revision_id)
        })
        .await
    {
        Ok(Some(revision)) => Json(ApiResponse::ok(revision)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact revision not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to load Artifact revision: {error}"),
        )),
    }
}

pub async fn workflows(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<crate::models::LivePageWorkflowLink>>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::live_pages::list_live_page_workflows(conn, &id))
        .await
    {
        Ok(Some(workflows)) => Json(ApiResponse::ok(workflows)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to load Artifact workflows: {error}"),
        )),
    }
}

/// GET /api/pages/:id/resources — the Quick Prompts and skills behind the
/// Page, with each lane's version (KT-1450).
pub async fn resources(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<crate::models::LivePageResource>>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::live_pages::list_live_page_resources(conn, &id))
        .await
    {
        Ok(Some(resources)) => Json(ApiResponse::ok(resources)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to load Artifact resources: {error}"),
        )),
    }
}

pub async fn publications(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<crate::models::LivePagePublication>>> {
    match state
        .db
        .with_read_conn(move |conn| {
            crate::db::live_pages::list_live_page_publications(conn, &id, 3)
        })
        .await
    {
        Ok(Some(publications)) => Json(ApiResponse::ok(publications)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to load Artifact publications: {error}"),
        )),
    }
}

pub async fn discussions(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<crate::models::LivePageDiscussionLink>>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::live_pages::list_live_page_discussions(conn, &id))
        .await
    {
        Ok(Some(discussions)) => Json(ApiResponse::ok(discussions)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to load Artifact discussions: {error}"),
        )),
    }
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(mut request): Json<UpdateLivePageRequest>,
) -> Json<ApiResponse<crate::models::LivePageDetail>> {
    if let Some(title) = request.title.take() {
        request.title = match normalize_page_title(&title) {
            Ok(title) => Some(title),
            Err(message) => {
                return Json(ApiResponse::err_coded(ApiErrorCode::Validation, message));
            }
        };
    }
    if let Some(slug) = request.slug.take() {
        let slug = slug.trim().to_string();
        if !valid_slug(&slug) {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Validation,
                INVALID_SLUG_MESSAGE,
            ));
        }
        request.slug = Some(slug);
    }
    match state
        .db
        .with_conn(move |conn| crate::db::live_pages::update_live_page(conn, &id, &request))
        .await
    {
        Ok(Some(page)) => Json(ApiResponse::ok(page)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error)
            if error.is::<crate::db::live_pages::SlugUnavailable>()
                || error.to_string().contains("live_pages.slug") =>
        {
            Json(ApiResponse::err_coded(
                ApiErrorCode::Conflict,
                crate::db::live_pages::SlugUnavailable.to_string(),
            ))
        }
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to update Artifact: {error}"),
        )),
    }
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<()>> {
    match state
        .db
        .with_conn(move |conn| {
            crate::db::page_files::delete_page(conn, &crate::core::asset_store::root()?, &id)
        })
        .await
    {
        Ok(true) => Json(ApiResponse::ok(())),
        Ok(false) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to delete Artifact: {error}"),
        )),
    }
}

pub async fn link_discussion(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<LinkLivePageDiscussionRequest>,
) -> Json<ApiResponse<Vec<crate::models::LivePageDiscussionLink>>> {
    let discussion_id = request.discussion_id.trim().to_string();
    if discussion_id.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "discussion_id is required",
        ));
    }
    let relation = request
        .relation
        .unwrap_or(LivePageDiscussionRelation::Attached);
    let page_id = id.clone();
    match state
        .db
        .with_conn(move |conn| {
            crate::db::live_pages::link_live_page_discussion(conn, &id, &discussion_id, relation)
        })
        .await
    {
        Ok(true) => match state
            .db
            .with_read_conn(move |conn| {
                crate::db::live_pages::list_live_page_discussions(conn, &page_id)
            })
            .await
        {
            Ok(Some(links)) => Json(ApiResponse::ok(links)),
            Ok(None) => Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Artifact not found",
            )),
            Err(error) => Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("Unable to reload Artifact discussions: {error}"),
            )),
        },
        Ok(false) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error) if error.to_string().contains("FOREIGN KEY constraint") => Json(
            ApiResponse::err_coded(ApiErrorCode::NotFound, "Discussion not found"),
        ),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to link Artifact discussion: {error}"),
        )),
    }
}

pub async fn unlink_discussion(
    State(state): State<AppState>,
    Path((id, discussion_id)): Path<(String, String)>,
) -> Json<ApiResponse<()>> {
    match state
        .db
        .with_conn(move |conn| {
            crate::db::live_pages::unlink_live_page_discussion(conn, &id, &discussion_id)
        })
        .await
    {
        Ok(true) => Json(ApiResponse::ok(())),
        Ok(false) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact discussion link not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to unlink Artifact discussion: {error}"),
        )),
    }
}

pub async fn update_html(
    state: State<AppState>,
    id: Path<String>,
    request: Json<UpdateLivePageHtmlRequest>,
) -> Json<ApiResponse<LivePageRevision>> {
    Json(save_html(state, id, request).await.0)
}

/// A save refused for a stale base: the revision the Page has now, if any.
struct HtmlConflict(Option<String>);

/// The answer of an HTML save and, when it was refused for a stale base,
/// the conflict it names.
async fn save_html(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateLivePageHtmlRequest>,
) -> (ApiResponse<LivePageRevision>, Option<HtmlConflict>) {
    let refused = |message: String| {
        (
            ApiResponse::err_coded(ApiErrorCode::Validation, message),
            None,
        )
    };
    if request.html.is_none()
        && request.files.is_empty()
        && request.from_revision_id.is_none()
        && request.media.is_none()
    {
        return refused(
            "nothing to change: give `html`, `files`, `media` or `from_revision_id`".into(),
        );
    }
    if let Some(Err(message)) = request.html.as_deref().map(validate_page_html) {
        return refused(message);
    }
    let (limits, kept) = {
        let config = state.config.read().await;
        (
            config.asset_limits.unwrap_or_default(),
            config.server.page_revisions_kept,
        )
    };
    match state
        .db
        .with_conn(move |conn| {
            let root = crate::core::asset_store::root()?;
            let store = crate::db::page_files::Store {
                root: &root,
                limits,
            };
            let edit = crate::db::live_pages::RevisionEdit {
                html: request.html.as_deref(),
                files: &request.files,
                media: request.media,
                agent: request.created_by_agent.as_deref(),
                base: request.base_revision_id.as_deref(),
                from: request.from_revision_id.as_deref(),
                made: &[],
                whole: None,
            };
            let tx = conn.unchecked_transaction()?;
            let saved = crate::db::live_pages::save_revision_in(&tx, &id, &edit, Some(store))?;
            tx.commit()?;
            crate::db::page_history::after_save(conn, &root, &saved.page_id, kept);
            Ok(saved)
        })
        .await
    {
        Ok(revision) => {
            let notice = page_html_weight_notice(revision.html.len());
            (ApiResponse::ok(revision).with_notice(notice), None)
        }
        Err(error) if error.is::<crate::db::page_files::PageFileRefusal>() => {
            refused(error.to_string())
        }
        Err(error) if error.to_string().contains("Artifact not found") => (
            ApiResponse::err_coded(ApiErrorCode::NotFound, "Artifact not found"),
            None,
        ),
        Err(error) => match error.downcast_ref::<crate::db::live_pages::HtmlRevisionConflict>() {
            Some(conflict) => (
                ApiResponse::err_coded(ApiErrorCode::Conflict, error.to_string()),
                Some(HtmlConflict(conflict.0.clone())),
            ),
            None => (
                ApiResponse::err_coded(
                    ApiErrorCode::Internal,
                    format!("Unable to update Artifact HTML: {error}"),
                ),
                None,
            ),
        },
    }
}

/// POST /api/pages/{id}/split — what is heavy in the HTML and the data of an Artifact goes to
/// files; without `apply`, only what would move is answered.
pub async fn split(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<crate::models::SplitLivePageRequest>,
) -> Json<ApiResponse<crate::models::LivePageSplit>> {
    let (limits, kept) = {
        let config = state.config.read().await;
        (
            config.asset_limits.unwrap_or_default(),
            config.server.page_revisions_kept,
        )
    };
    let done = state
        .db
        .with_conn(move |conn| {
            let root = crate::core::asset_store::root()?;
            let split = crate::db::page_split::split_page(
                conn,
                &root,
                limits,
                &id,
                request.seen.as_deref(),
                request.created_by_agent.as_deref(),
                crate::db::page_split::Mode {
                    apply: request.apply,
                    data: request.data.unwrap_or(false),
                },
            )?;
            if split.revision.is_some() {
                crate::db::page_history::after_save(conn, &root, &id, kept);
            }
            let page = crate::db::live_pages::get_live_page_summary(conn, &id)?;
            Ok((split, page))
        })
        .await;
    match done {
        Ok((split, page)) => {
            let data_moved = split.datasets.iter().any(|dataset| dataset.files > 0);
            if let Some(page) = page.filter(|_| split.revision.is_some() && data_moved) {
                let _ = state
                    .ws_broadcast
                    .send(crate::models::WsMessage::LivePageDataChanged {
                        page_id: page.id,
                        data_revision: page.data_revision,
                    });
            }
            Json(ApiResponse::ok(split))
        }
        Err(error) => {
            let code = if error.to_string() == "Artifact not found" {
                ApiErrorCode::NotFound
            } else if error.is::<crate::db::live_pages::HtmlRevisionConflict>() {
                ApiErrorCode::Conflict
            } else {
                // The limits and the disk space, in words.
                ApiErrorCode::Validation
            };
            Json(ApiResponse::err_coded(code, error.to_string()))
        }
    }
}

/// The 409 of an HTML save: the usual envelope and the revision to save over.
#[derive(serde::Serialize)]
struct HtmlConflictAnswer {
    #[serde(flatten)]
    envelope: ApiResponse<LivePageRevision>,
    current_revision_id: Option<String>,
}

/// `PUT /api/pages/{id}/html`: a save refused for a stale base answers 409
/// and names the Page's current revision in `current_revision_id`.
pub async fn update_html_route(
    state: State<AppState>,
    id: Path<String>,
    request: Json<UpdateLivePageHtmlRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    match save_html(state, id, request).await {
        (envelope, Some(HtmlConflict(current_revision_id))) => (
            axum::http::StatusCode::CONFLICT,
            Json(HtmlConflictAnswer {
                envelope,
                current_revision_id,
            }),
        )
            .into_response(),
        (envelope, None) => Json(envelope).into_response(),
    }
}

pub async fn create(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(request): Json<CreateLivePageRequest>,
) -> Json<ApiResponse<crate::models::LivePageDetail>> {
    let title = match normalize_page_title(&request.title) {
        Ok(title) => title,
        Err(message) => {
            return Json(ApiResponse::err_coded(ApiErrorCode::Validation, message));
        }
    };
    if let Err(message) = validate_page_html(&request.html) {
        return Json(ApiResponse::err_coded(ApiErrorCode::Validation, message));
    }
    let slug = request
        .slug
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| slugify(&title));
    if !valid_slug(&slug) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            INVALID_SLUG_MESSAGE,
        ));
    }

    let now = Utc::now();
    let page_id = Uuid::new_v4().to_string();
    let revision_id = Uuid::new_v4().to_string();
    let page = LivePage {
        id: page_id.clone(),
        project_id: request.project_id,
        title,
        slug,
        current_revision_id: revision_id.clone(),
        data_revision: 0,
        created_at: now,
        updated_at: now,
        last_published_at: None,
        pinned: false,
        archived: false,
        html_size_bytes: request.html.len() as u64,
    };
    let notice = page_html_weight_notice(request.html.len()).or_else(|| {
        embedded_data_notice(
            request
                .datasets
                .iter()
                .filter_map(|data| data.initial.as_ref()),
        )
    });
    let revision = LivePageRevision {
        id: revision_id,
        page_id: page_id.clone(),
        revision: 1,
        html: request.html,
        created_by_agent: request.created_by_agent,
        created_at: now,
        files: Vec::new(),
        media: request.media,
    };
    let mut page_for_insert = page.clone();
    let revision_for_insert = revision.clone();
    let datasets = request.datasets;
    let discussion_id = request.discussion_id;
    let source_message_id = request.source_message_id;
    if let Err(error) = state
        .db
        .with_conn(move |conn| {
            let tx = conn.unchecked_transaction()?;
            if let Some(message_id) = &source_message_id {
                let origin: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1 AND discussion_id = ?2)",
                    rusqlite::params![message_id, discussion_id], |row| row.get(0),
                )?;
                if !origin {
                    anyhow::bail!("Source message must belong to the originating discussion");
                }
                // Promoting another preview with the same title creates a new
                // Artifact. Ordinary explicit-slug creation keeps its conflict contract.
                let base = page_for_insert.slug.clone();
                while crate::db::live_pages::slug_is_taken(&tx, &page_for_insert.slug)? {
                    page_for_insert.slug = format!("{}-{}", base.chars().take(80).collect::<String>().trim_end_matches('-'), Uuid::new_v4().simple());
                }
                if page_for_insert.project_id.is_none() {
                    page_for_insert.project_id = tx.query_row("SELECT project_id FROM discussions WHERE id = ?1",
                        [&discussion_id], |row| row.get(0))?;
                }
            }
            crate::db::live_pages::create_live_page_in_transaction(
                &tx,
                &page_for_insert,
                &revision_for_insert,
                &datasets,
                discussion_id.as_deref(),
            )?;
            if let Some(message_id) = source_message_id {
                tx.execute("UPDATE live_page_discussion_links SET source_message_id = ?1 WHERE page_id = ?2 AND discussion_id = ?3",
                    rusqlite::params![message_id, page_for_insert.id, discussion_id])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    {
        let message = error.to_string();
        // Slugs are unique across projects: a token learns only that this one
        // is taken, never where.
        if error.is::<crate::db::live_pages::SlugUnavailable>()
            || (bridge.is_some() && message.contains("live_pages.slug"))
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Conflict,
                "This Artifact slug is not available; choose another",
            ));
        }
        let code = if message.starts_with("Source message") {
            ApiErrorCode::Validation
        } else if message.contains("UNIQUE constraint") || message.contains("Dataset names") {
            ApiErrorCode::Conflict
        } else {
            ApiErrorCode::Internal
        };
        return Json(ApiResponse::err_coded(
            code,
            format!("Unable to create Artifact: {error}"),
        ));
    }
    match state
        .db
        .with_read_conn(move |conn| crate::db::live_pages::get_live_page(conn, &page_id))
        .await
    {
        Ok(Some(detail)) => Json(ApiResponse::ok(detail).with_notice(notice)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            "Artifact was created but could not be reloaded",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Artifact was created but could not be reloaded: {error}"),
        )),
    }
}

pub async fn add_dataset(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(dataset): Json<CreateLivePageDataset>,
) -> Json<ApiResponse<LivePageDataset>> {
    let notice = embedded_data_notice(&dataset.initial);
    let revision = |conn: &rusqlite::Connection, page_id: &str| {
        crate::db::live_pages::get_live_page_summary(conn, page_id)
            .map(|page| page.map(|page| page.data_revision))
    };
    match state
        .db
        .with_conn(move |conn| {
            let before = revision(conn, &id)?;
            let dataset = crate::db::live_pages::add_live_page_dataset(conn, &id, &dataset)?;
            // Declaring an existing dataset again moves nothing.
            let added = revision(conn, &dataset.page_id)?.filter(|after| Some(*after) != before);
            Ok((dataset, added))
        })
        .await
    {
        Ok((dataset, added)) => {
            if let Some(data_revision) = added {
                let _ = state
                    .ws_broadcast
                    .send(crate::models::WsMessage::LivePageDataChanged {
                        page_id: dataset.page_id.clone(),
                        data_revision,
                    });
            }
            Json(ApiResponse::ok(dataset).with_notice(notice))
        }
        Err(error) if error.to_string().contains("Artifact not found") => Json(
            ApiResponse::err_coded(ApiErrorCode::NotFound, "Artifact not found"),
        ),
        Err(error) => {
            let message = error.to_string();
            let code = if message.contains("already exists with kind")
                || message.contains("UNIQUE constraint")
            {
                ApiErrorCode::Conflict
            } else if message.contains("Dataset names")
                || message.contains("max_points")
                || message.contains("max_age_days")
            {
                ApiErrorCode::Validation
            } else {
                ApiErrorCode::Internal
            };
            Json(ApiResponse::err_coded(
                code,
                format!("Unable to add dataset: {error}"),
            ))
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct DeleteLivePageDatasetQuery {
    #[serde(default)]
    pub force: bool,
}

/// What reads or writes each dataset of a Page. Human only: it names
/// workflows a bridge token may not see.
pub async fn dataset_usage(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<crate::models::LivePageDatasetUsage>>> {
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "Dataset usage is shown to a human only",
        ));
    }
    match state
        .db
        .with_read_conn(move |conn| crate::db::live_pages::list_live_page_dataset_usage(conn, &id))
        .await
    {
        Ok(Some(usage)) => Json(ApiResponse::ok(usage)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Artifact not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to read dataset usage: {error}"),
        )),
    }
}

/// Deletes a dataset nothing uses. A dataset still written, named or bound is
/// refused with its references; only a human may delete it anyway (`force`).
pub async fn delete_dataset(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Path((id, name)): Path<(String, String)>,
    Query(query): Query<DeleteLivePageDatasetQuery>,
) -> Json<ApiResponse<crate::models::DeleteLivePageDatasetResult>> {
    if query.force && crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "Only a human can delete a dataset that is still in use",
        ));
    }
    let force = query.force;
    let result = state
        .db
        .with_conn(move |conn| {
            crate::db::live_pages::delete_live_page_dataset(conn, &id, &name, force)
        })
        .await;
    match result {
        Ok(deleted) => {
            let _ = state
                .ws_broadcast
                .send(crate::models::WsMessage::LivePageDataChanged {
                    page_id: deleted.page_id.clone(),
                    data_revision: deleted.data_revision,
                });
            Json(ApiResponse::ok(deleted))
        }
        Err(error) => Json(dataset_error(error, "Unable to delete dataset")),
    }
}

/// Changes a dataset's retention limits; existing points are pruned at once.
/// Human only, like `clear`: pruning destroys data.
pub async fn update_dataset(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
    Path((id, name)): Path<(String, String)>,
    Json(request): Json<crate::models::UpdateLivePageDatasetRequest>,
) -> Json<ApiResponse<crate::models::UpdateLivePageDatasetResult>> {
    if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "Only a human can change a dataset's retention limits",
        ));
    }
    let result = state
        .db
        .with_conn(move |conn| {
            crate::db::live_pages::update_live_page_dataset_limits(conn, &id, &name, &request)
        })
        .await;
    match result {
        Ok(updated) => {
            if updated.points_removed > 0 {
                let _ = state
                    .ws_broadcast
                    .send(crate::models::WsMessage::LivePageDataChanged {
                        page_id: updated.dataset.page_id.clone(),
                        data_revision: updated.data_revision,
                    });
            }
            Json(ApiResponse::ok(updated))
        }
        Err(error) => Json(dataset_error(error, "Unable to update dataset")),
    }
}

fn dataset_error<T: serde::Serialize>(error: anyhow::Error, context: &str) -> ApiResponse<T> {
    let message = error.to_string();
    let code = if message == "Artifact not found"
        || error.is::<crate::db::live_pages::DatasetNotFound>()
    {
        ApiErrorCode::NotFound
    } else if error.is::<crate::db::live_pages::DatasetReferenced>() {
        ApiErrorCode::Conflict
    } else if message.contains("must be greater than zero") {
        ApiErrorCode::Validation
    } else {
        return ApiResponse::err_coded(ApiErrorCode::Internal, format!("{context}: {message}"));
    };
    ApiResponse::err_coded(code, message)
}

pub async fn publish(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<PublishLivePageRequest>,
) -> Json<ApiResponse<crate::models::PublishLivePageResult>> {
    let notice = embedded_data_notice(request.writes.iter().map(|write| &write.value));
    let result = state
        .db
        .with_conn(move |conn| crate::db::live_pages::publish_live_page(conn, &id, &request))
        .await;
    match result {
        Ok(publication) => {
            announce_page_data_changed(&state, &publication);
            Json(ApiResponse::ok(publication).with_notice(notice))
        }
        Err(error) => {
            let message = error.to_string();
            let code = if message == "Artifact not found" {
                ApiErrorCode::NotFound
            } else if message.contains("requires")
                || message.contains("Unknown dataset")
                || message.contains("must be")
                || message.contains("cannot be")
                || message.contains("missing key_field")
            {
                ApiErrorCode::Validation
            } else {
                ApiErrorCode::Internal
            };
            Json(ApiResponse::err_coded(code, message))
        }
    }
}

pub fn slugify(title: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for value in title.to_lowercase().chars() {
        if value.is_ascii_alphanumeric() {
            if separator && !slug.is_empty() {
                slug.push('-');
            }
            separator = false;
            slug.push(value);
        } else {
            separator = true;
        }
    }
    if slug.is_empty() {
        format!("page-{}", &Uuid::new_v4().simple().to_string()[..8])
    } else {
        slug
    }
}

fn normalize_page_title(title: &str) -> Result<String, &'static str> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        Err("Artifact title must contain 1-200 characters")
    } else {
        Ok(title.to_string())
    }
}

/// A slug never looks like a page id: pages resolve by id or slug, and one
/// page's slug equal to another's id would make the id ambiguous.
pub fn valid_slug(slug: &str) -> bool {
    Uuid::parse_str(slug).is_err()
        && !slug.is_empty()
        && slug.len() <= 100
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .chars()
            .all(|value| value.is_ascii_lowercase() || value.is_ascii_digit() || value == '-')
}

/// GET /api/config/embed-origins: the origins every Live Page of this Kronn
/// may embed content from (`data-kronn-embed`), normalized.
pub async fn embed_origins(State(state): State<AppState>) -> Json<ApiResponse<Vec<String>>> {
    let config = state.config.read().await;
    let current = &config.embed_allowed_origins;
    Json(ApiResponse::ok(
        crate::core::embed_origins::apply_changes(current, &[], &[]).unwrap_or_default(),
    ))
}

/// Path the Docker gateway asks, through `auth_request`, for each app
/// document's `frame-src`. Open like `/api/health`: the gateway cannot present
/// the browser's credentials, and the value is the CSP header of that document.
pub const EMBED_FRAME_SRC_PATH: &str = "/api/embed-origins/frame-src";

/// Header carrying the sources; the gateway copies it into its CSP.
pub const EMBED_FRAME_SRC_HEADER: &str = "x-kronn-frame-src";

/// GET /api/embed-origins/frame-src: 204 with `X-Kronn-Frame-Src`.
pub async fn embed_frame_src(
    State(state): State<AppState>,
) -> (
    axum::http::StatusCode,
    [(&'static str, axum::http::HeaderValue); 2],
) {
    let config = state.config.read().await;
    let sources = crate::core::embed_origins::frame_src_sources(&config.embed_allowed_origins);
    drop(config);
    let value = axum::http::HeaderValue::from_str(&sources)
        .unwrap_or_else(|_| axum::http::HeaderValue::from_static("'self'"));
    (
        axum::http::StatusCode::NO_CONTENT,
        [
            (EMBED_FRAME_SRC_HEADER, value),
            (
                "cache-control",
                axum::http::HeaderValue::from_static("no-store"),
            ),
        ],
    )
}

/// Tell every open tab that the allowed sites changed: they re-read the list
/// and take down what was revoked. The event names the change, never the list.
/// Tell open views of the Page its data changed; nothing when it did not.
pub(crate) fn announce_page_data_changed(
    state: &AppState,
    publication: &crate::models::PublishLivePageResult,
) {
    if publication.content_changed || publication.points_added > 0 {
        let _ = state
            .ws_broadcast
            .send(crate::models::WsMessage::LivePageDataChanged {
                page_id: publication.page_id.clone(),
                data_revision: publication.data_revision,
            });
    }
}

pub fn announce_embed_origins_changed(state: &AppState) {
    let _ = state
        .ws_broadcast
        .send(crate::models::WsMessage::EmbedOriginsChanged);
}

fn accepts_html(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(axum::http::header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("text/html"))
}

/// Puts the host frame policy on every response of the app's static files,
/// so the browser itself refuses to frame a site that is not allowed, even
/// after a redirect. Documents lose their validators: a reload must carry the
/// current list, never a 304 for an older one.
pub async fn document_frame_policy(
    State(state): State<AppState>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::{header, HeaderValue};
    use axum::response::IntoResponse;
    if accepts_html(request.headers()) {
        request.headers_mut().remove(header::IF_NONE_MATCH);
        request.headers_mut().remove(header::IF_MODIFIED_SINCE);
    }
    let mut response = next.run(request).await;
    let sources = {
        let config = state.config.read().await;
        crate::core::embed_origins::frame_src_sources(&config.embed_allowed_origins)
    };
    let policy = crate::core::embed_origins::policy_for_sources(&sources);
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&policy).unwrap_or_else(|_| {
            HeaderValue::from_static("frame-src 'self'; child-src 'self'; worker-src 'self' blob:")
        }),
    );
    let is_html = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/html"));
    if !is_html {
        return response;
    }
    headers.remove(header::ETAG);
    headers.remove(header::LAST_MODIFIED);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // The page reads the sources its CSP was served with from this marker.
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, MAX_APP_DOCUMENT_BYTES).await else {
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "document too large",
        )
            .into_response();
    };
    let body = crate::core::embed_origins::inject_served_frame_src(&bytes, &sources)
        .map(axum::body::Body::from)
        .unwrap_or_else(|| axum::body::Body::from(bytes));
    parts.headers.remove(header::CONTENT_LENGTH);
    axum::response::Response::from_parts(parts, body)
}

/// Bound on an app document buffered to carry the served-sources marker.
const MAX_APP_DOCUMENT_BYTES: usize = 4 * 1024 * 1024;

/// The app's built frontend, served with the host frame policy. The desktop
/// serves its documents through this, the only place they get a CSP there.
pub fn serve_app_documents(dist_dir: &std::path::Path, state: AppState) -> axum::Router {
    // The files of the build, then the app for every client-side route
    // (`/discussions/<id>`, …): a reload on a deep address is not a 404.
    let app = axum::Router::new()
        .fallback_service(crate::core::frontend_spa::frontend_spa_service(dist_dir))
        .layer(axum::middleware::from_fn_with_state(
            state,
            document_frame_policy,
        ));
    crate::core::frontend_spa::compress_scripts_and_styles(app)
}

/// POST /api/config/embed-origins: allow and revoke origins, then persist.
/// Returns the new list.
pub async fn change_embed_origins(
    State(state): State<AppState>,
    Json(change): Json<crate::models::EmbedOriginsChange>,
) -> Json<ApiResponse<Vec<String>>> {
    let mut config = state.config.write().await;
    let next = match crate::core::embed_origins::apply_changes(
        &config.embed_allowed_origins,
        &change.add,
        &change.remove,
    ) {
        Ok(next) => next,
        Err(error) => return Json(ApiResponse::err_coded(ApiErrorCode::Validation, error)),
    };
    let previous = std::mem::replace(&mut config.embed_allowed_origins, next.clone());
    if let Err(error) = crate::core::config::save(&config).await {
        config.embed_allowed_origins = previous;
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to save allowed sites: {error}"),
        ));
    }
    drop(config);
    announce_embed_origins_changed(&state);
    Json(ApiResponse::ok(next))
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "live_page_data_api_tests.rs"]
mod data_api_tests;

#[cfg(all(test, feature = "full-tests"))]
pub mod tests {
    use super::*;

    #[test]
    fn a_slug_never_looks_like_a_page_id() {
        assert!(!valid_slug("0b8f5c2e-3a7d-4f1e-9c6b-2d4e8a1f7c3b"));
        assert!(!valid_slug("0b8f5c2e3a7d4f1e9c6b2d4e8a1f7c3b"));
        assert!(valid_slug("adobe-indicators"));
    }

    #[test]
    fn slugify_is_stable_and_url_safe() {
        assert_eq!(
            slugify("Adobe — Tests & Indicateurs"),
            "adobe-tests-indicateurs"
        );
        assert!(valid_slug("adobe-tests-indicateurs"));
        assert!(!valid_slug("Adobe--tests"));
    }

    #[test]
    fn page_title_is_trimmed_and_limited_to_two_hundred_characters() {
        assert_eq!(
            normalize_page_title("  Production health  ").unwrap(),
            "Production health"
        );
        assert!(normalize_page_title("   ").is_err());
        assert!(normalize_page_title(&"é".repeat(200)).is_ok());
        assert!(normalize_page_title(&"é".repeat(201)).is_err());
    }

    #[test]
    fn page_html_has_no_size_limit_below_the_safety_bound() {
        assert!(validate_page_html("  ").is_err());
        assert!(validate_page_html(&"x".repeat(20_000_000)).is_ok());
        let error = validate_page_html(&"x".repeat(PAGE_HTML_SAFETY_BYTES + 1)).unwrap_err();
        assert!(error.contains("24.0 MB"), "{error}");
    }

    #[test]
    fn a_heavy_page_html_is_graded_in_its_notice() {
        assert_eq!(page_html_weight_notice(PAGE_HTML_HEAVY_BYTES), None);
        let heavy = page_html_weight_notice(PAGE_HTML_HEAVY_BYTES + 1).unwrap();
        assert!(heavy.contains("1.0 MB: heavy"), "{heavy}");
        let very_heavy = page_html_weight_notice(5_452_595).unwrap();
        assert!(very_heavy.contains("5.2 MB: very heavy"), "{very_heavy}");
        assert!(very_heavy.contains("datasets"), "{very_heavy}");
    }
}
