//! The library's routes (KT-2074). Every one of them goes through [`Caller`]: what it
//! may read and where it may write are decided there and nowhere else.

use std::io::SeekFrom;

use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use ts_rs::TS;

use crate::core::asset_store::{self, AssetRefusal, Incoming, Received};
use crate::core::bridge_token::{AgentMark, BridgeCaller, ReadScope};
use crate::db::assets::{self, AssetFilter, NewAsset, Origin, Viewer};
use crate::db::discussion_sessions::{self, SessionCredential};
use crate::models::{
    ApiErrorCode, ApiResponse, Asset, AssetAdded, AssetDetails, AssetExport, AssetLimits,
    AssetPage, AssetSelection, AssetSelectionFacts, AssetSort, AssetSourceKind, AssetTagCount,
    AssetUsage, AssetUse, AssetsDeleted, OlderGenerations, OlderImport,
};
use crate::AppState;

type Bridge = Option<Extension<BridgeCaller>>;
type Scope = Option<Extension<ReadScope>>;
type Refused<T> = ApiResponse<T>;

/// Who calls, as far as the library is concerned.
#[derive(Clone)]
pub struct Caller {
    bridge: Option<BridgeCaller>,
    scope: Option<ReadScope>,
    marker: AgentMark,
}

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Caller {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _: &S,
    ) -> Result<Self, Self::Rejection> {
        // Attached by the auth middleware, which reads the headers.
        Ok(Self {
            bridge: parts.extensions.get().cloned(),
            scope: parts.extensions.get().cloned(),
            marker: parts.extensions.get().cloned().map(Extension),
        })
    }
}

impl Caller {
    pub fn new(bridge: Bridge, scope: Scope, marker: AgentMark) -> Self {
        Self {
            bridge: bridge.map(|Extension(caller)| caller),
            scope: scope.map(|Extension(scope)| scope),
            marker,
        }
    }

    pub fn is_agent(&self) -> bool {
        self.bridge.is_some() || self.marker.is_some()
    }

    /// A person, or an agent a person let act as they would.
    pub fn is_owner(&self) -> bool {
        match &self.bridge {
            Some(caller) => caller.full_access,
            None => self.marker.is_none(),
        }
    }

    pub fn person() -> Self {
        Self {
            bridge: None,
            scope: None,
            marker: None,
        }
    }

    /// A native agent, with what its launch may reach.
    pub fn native(discussion: String, project: Option<String>, full_access: bool) -> Self {
        Self {
            bridge: Some(BridgeCaller {
                token_id: String::new(),
                project,
                own_discussions: vec![discussion.clone()],
                own_run: None,
                agent: None,
                room_agent_of: vec![discussion],
                own_execution: None,
                own_sessions: Vec::new(),
                full_access,
            }),
            scope: None,
            marker: None,
        }
    }

    pub fn is_in_discussion(&self, discussion: &str) -> bool {
        match &self.bridge {
            Some(caller) => caller.own_discussions.iter().any(|own| own == discussion),
            None => self.discussion().as_deref() == Some(discussion),
        }
    }

    pub fn discussion(&self) -> Option<String> {
        match (&self.bridge, &self.marker) {
            (Some(caller), _) => caller.launch_discussion().map(str::to_string),
            (None, Some(Extension(marker))) => marker.discussion_id.clone(),
            (None, None) => None,
        }
    }

    fn reads_project(&self, project: &str) -> bool {
        match (&self.bridge, &self.scope) {
            (None, _) => true,
            (Some(caller), _) if caller.full_access => true,
            (Some(caller), scope) => {
                caller.project.as_deref() == Some(project)
                    || scope.as_ref().is_some_and(|s| s.reach.reads(project))
            }
        }
    }

    /// General is read by everyone.
    fn reads(&self, asset: &Asset) -> bool {
        asset
            .project_id
            .as_deref()
            .is_none_or(|project| self.reads_project(project))
    }

    fn viewer(&self, asked: Option<&str>) -> Viewer {
        match &self.bridge {
            None => Viewer::Owner,
            Some(caller) if caller.full_access => Viewer::Owner,
            Some(caller) => Viewer::Agent {
                projects: caller
                    .project
                    .iter()
                    .map(String::as_str)
                    .chain(asked)
                    .filter(|project| self.reads_project(project))
                    .map(str::to_string)
                    .collect(),
                discussions: caller.own_discussions.clone(),
            },
        }
    }

    /// A content already in General keeps what other discussions said of it to themselves.
    fn sees_added(&self, mut added: AssetAdded) -> AssetAdded {
        let viewer = self.viewer(added.asset.project_id.as_deref());
        assets::redact(&mut added.asset, &viewer);
        added
    }

    /// Where this caller's files go: an agent's own project, or General when it has none.
    /// A person, and an agent at full access, name the space.
    pub fn space(&self, conn: &Connection, asked: Option<&str>) -> anyhow::Result<Option<String>> {
        let asked = asked.map(str::trim).filter(|project| !project.is_empty());
        let own = match (&self.bridge, &self.marker) {
            (Some(caller), _) => caller.project.clone(),
            (None, Some(Extension(marker))) => match &marker.discussion_id {
                Some(discussion) => assets::project_of_discussion(conn, discussion)?,
                None => None,
            },
            (None, None) => None,
        };
        let free = self.bridge.as_ref().is_none_or(|c| c.full_access);
        match asked {
            None => Ok(own),
            Some(project) if own.as_deref() == Some(project) => Ok(own),
            Some(project) if free => {
                let known = conn
                    .query_row(
                        "SELECT 1 FROM projects WHERE id = ?1",
                        [project],
                        |_| Ok(()),
                    )
                    .optional()?;
                anyhow::ensure!(known.is_some(), OutOfReach);
                Ok(Some(project.to_string()))
            }
            Some(_) => anyhow::bail!(OutOfReach),
        }
    }

    fn writes(&self, asset: &Asset) -> bool {
        match &self.bridge {
            None => true,
            Some(caller) => caller.full_access || caller.project == asset.project_id,
        }
    }

    pub fn name(&self) -> String {
        match &self.bridge {
            Some(caller) => caller
                .agent
                .as_ref()
                .map_or_else(|| "agent".into(), |agent| format!("{:?}", agent.agent_type)),
            None if self.marker.is_some() => "agent".into(),
            None => "user".into(),
        }
    }
}

/// Whether this launch may write files: what is exported is asked for to be written.
pub fn launch_writes(scope: &Scope) -> bool {
    scope
        .as_ref()
        .is_some_and(|Extension(scope)| scope.grant.scope.writes_files)
}

/// The session a joined command line proves with the credential it holds, with its agent
/// and its discussion.
fn proven(
    conn: &Connection,
    caller: &Caller,
    credential: Option<&SessionCredential>,
) -> anyhow::Result<Option<(i64, String, String)>> {
    let session = match credential {
        Some(credential) if caller.is_agent() => {
            discussion_sessions::launch_owner(conn, Some(credential), None)?
        }
        _ => None,
    };
    let Some(session) = session else {
        return Ok(None);
    };
    Ok(Some(conn.query_row(
        "SELECT id, agent_type, disc_id FROM discussion_sessions WHERE id = ?1",
        [session],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?))
}

/// Who brings a file in. Without a proof it is still added, by an agent nobody can name.
fn sign(
    conn: &Connection,
    caller: &Caller,
    credential: Option<&SessionCredential>,
    creator: &mut String,
    origin: &mut Origin,
) -> anyhow::Result<()> {
    let Some((session, agent, room)) = proven(conn, caller, credential)? else {
        return Ok(());
    };
    *creator = agent;
    // What a generation says of itself is not replaced by who kept its file.
    if origin.kind != AssetSourceKind::MediaJob {
        origin.cli_session = Some(session);
        origin.discussion_id.get_or_insert(room);
    }
    Ok(())
}

#[derive(Debug)]
struct OutOfReach;

impl std::fmt::Display for OutOfReach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("that project is not one this caller may write in")
    }
}

impl std::error::Error for OutOfReach {}

/// A refusal of the store as the interface can say it, or an internal failure.
pub fn refusal<T: serde::Serialize>(error: &anyhow::Error) -> Refused<T> {
    let text = error.to_string();
    let with = |code: ApiErrorCode, params: &[(&str, String)]| {
        ApiResponse::err_coded(code, text.clone()).with_error_params(
            params
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect(),
        )
    };
    match error.downcast_ref::<AssetRefusal>() {
        Some(AssetRefusal::Empty) => with(ApiErrorCode::AssetInvalid, &[]),
        Some(AssetRefusal::FileTooLarge { limit_mb }) => with(
            ApiErrorCode::AssetTooLarge,
            &[("limit", limit_mb.to_string())],
        ),
        Some(AssetRefusal::SpaceFull { used_mb, limit_mb }) => with(
            ApiErrorCode::AssetSpaceFull,
            &[
                ("used", used_mb.to_string()),
                ("limit", limit_mb.to_string()),
            ],
        ),
        Some(AssetRefusal::DiskFull { min_free_mb }) => with(
            ApiErrorCode::AssetDiskFull,
            &[("free", min_free_mb.to_string())],
        ),
        None if error.downcast_ref::<OutOfReach>().is_some() => {
            with(ApiErrorCode::AssetMissing, &[])
        }
        None => {
            tracing::warn!(target: "kronn::assets", "library request failed: {error:#}");
            with(ApiErrorCode::AssetFailed, &[])
        }
    }
}

/// Another project's file answers like one that does not exist.
fn missing<T: serde::Serialize>() -> Refused<T> {
    ApiResponse::err_coded(ApiErrorCode::AssetMissing, "no such file in the library")
}

pub fn person_only<T: serde::Serialize>(what: &str) -> Refused<T> {
    ApiResponse::err_coded(
        ApiErrorCode::AssetPersonOnly,
        format!("only a person {what}"),
    )
}

pub async fn limits(state: &AppState) -> AssetLimits {
    state.config.read().await.asset_limits.unwrap_or_default()
}

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    /// A project id, or `general`. Absent: everything this caller reads.
    space: Option<String>,
    q: Option<String>,
    #[serde(rename = "type")]
    media_type: Option<String>,
    source: Option<String>,
    tag: Option<String>,
    min_size: Option<u64>,
    max_size: Option<u64>,
    since_days: Option<u32>,
    used: Option<AssetUse>,
    sort: Option<AssetSort>,
    limit: Option<usize>,
    cursor: Option<String>,
    page: Option<usize>,
}

/// GET /api/assets
pub async fn list(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Query(query): Query<ListQuery>,
) -> Json<ApiResponse<AssetPage>> {
    let caller = Caller::new(bridge, scope, marker);
    if query.used.is_some() && caller.is_agent() {
        return Json(person_only("sees where the files of the library are used"));
    }
    let asked = query
        .space
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let project = asked.filter(|space| *space != "general");
    let spaces = match (asked, project) {
        (_, Some(project)) if !caller.reads_project(project) => return Json(missing()),
        (_, Some(project)) => Some(vec![Some(project.to_string())]),
        (Some(_), None) => Some(vec![None]),
        // An agent searches its project and General, whatever else it may name in `space`.
        (None, None) if caller.is_agent() => {
            let agent = caller.clone();
            let own = state
                .db
                .with_read_conn(move |conn| agent.space(conn, None))
                .await;
            match own {
                Ok(own) => Some(own.map(Some).into_iter().chain([None]).collect()),
                Err(error) => return Json(refusal(&error)),
            }
        }
        (None, None) => None,
    };
    let source = match query.source.as_deref().filter(|source| !source.is_empty()) {
        None => None,
        Some(source) => match AssetSourceKind::parse(source) {
            Some(kind) => Some(kind),
            None => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::AssetInvalid,
                    format!("unknown source « {source} »"),
                ))
            }
        },
    };
    let viewer = caller.viewer(project);
    let filter = AssetFilter {
        spaces,
        query: query.q,
        media_type: query.media_type,
        source,
        tag: query.tag,
        min_size: query.min_size,
        max_size: query.max_size,
        since_days: query.since_days,
        used: query.used,
        sort: query.sort.unwrap_or_default(),
        limit: query.limit.unwrap_or(50),
        cursor: query.cursor,
        page: query.page,
    };
    let found = state
        .db
        .with_read_conn(move |conn| assets::list(conn, &filter, &viewer))
        .await;
    Json(match found {
        Ok(page) => ApiResponse::ok(page),
        Err(error) => refusal(&error),
    })
}

/// The file, when this caller may read it.
pub async fn readable(
    state: &AppState,
    caller: &Caller,
    id: &str,
) -> anyhow::Result<Option<Asset>> {
    let id = id.to_string();
    let found = state
        .db
        .with_read_conn(move |conn| assets::get(conn, &id))
        .await?;
    Ok(found.filter(|asset| caller.reads(asset)).map(|mut asset| {
        let viewer = caller.viewer(asset.project_id.as_deref());
        assets::redact(&mut asset, &viewer);
        asset
    }))
}

/// GET /api/assets/{id}
pub async fn read(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Path(id): Path<String>,
) -> Json<ApiResponse<Asset>> {
    let caller = Caller::new(bridge, scope, marker);
    Json(match readable(&state, &caller, &id).await {
        Ok(Some(asset)) => ApiResponse::ok(asset),
        Ok(None) => missing(),
        Err(error) => refusal(&error),
    })
}

/// GET /api/assets/{id}/details — the file, and where each of its origins is.
pub async fn details(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Path(id): Path<String>,
) -> Json<ApiResponse<AssetDetails>> {
    let caller = Caller::new(bridge, scope, marker);
    let asset = match readable(&state, &caller, &id).await {
        Ok(Some(asset)) => asset,
        Ok(None) => return Json(missing()),
        Err(error) => return Json(refusal(&error)),
    };
    // The rest names discussions and folders this caller may not know.
    let whole = matches!(caller.viewer(None), Viewer::Owner);
    let checking = match compare(&state, &asset, whole).await {
        Ok(checking) => checking,
        Err(error) => return Json(refusal(&error)),
    };
    let found = state
        .db
        .with_read_conn(move |conn| {
            let origins = assets::origins(conn, &asset)?;
            let (discussions, spaces, exports) = if whole {
                (
                    assets::discussions_with(conn, &asset.sha256)?,
                    assets::other_spaces(conn, &asset)?,
                    assets::exports(conn, &asset.id)?,
                )
            } else {
                Default::default()
            };
            Ok(AssetDetails {
                asset,
                origins,
                discussions,
                checking,
                spaces,
                exports,
            })
        })
        .await;
    Json(match found {
        Ok(details) => ApiResponse::ok(details),
        Err(error) => refusal(&error),
    })
}

/// What one request reads of the attachments that may be this file. A larger file is
/// read alone.
const COMPARED_BYTES: u64 = 256 * 1_000_000;

/// Read the attachments of the same size that were never compared. `true`: some remain.
async fn compare(state: &AppState, asset: &Asset, whole: bool) -> anyhow::Result<bool> {
    if !whole {
        return Ok(false);
    }
    let (wanted, size) = (asset.clone(), asset.size);
    let files = state
        .db
        .with_read_conn(move |conn| assets::to_compare(conn, &wanted))
        .await?;
    if files.is_empty() {
        return Ok(false);
    }
    let (hashes, remain) =
        tokio::task::spawn_blocking(move || compare_files(files, size, COMPARED_BYTES)).await?;
    state
        .db
        .with_conn(move |conn| assets::note_hashes(conn, &hashes))
        .await?;
    Ok(remain)
}

/// The hashes taken within `budget` bytes, and whether files remain. Each one tried is
/// settled, so that the next request goes on instead of starting again.
fn compare_files(
    files: Vec<(String, String)>,
    size: u64,
    budget: u64,
) -> (Vec<(String, String)>, bool) {
    let (mut hashes, mut read) = (Vec::new(), 0u64);
    for (file, path) in files {
        let path = std::path::Path::new(&path);
        // One that is gone costs nothing, and is looked for again another time.
        if !path.is_file() {
            continue;
        }
        if read > 0 && read.saturating_add(size) > budget {
            return (hashes, true);
        }
        read = read.saturating_add(size.max(1));
        let hash = asset_store::hash_of(path, size).ok().flatten();
        hashes.push((file, hash.unwrap_or_default()));
    }
    (hashes, false)
}

/// A place as the bridge writes it: `a/b.webp`, under the folder it names.
fn is_place(folder: &str, path: &str) -> bool {
    let drive = |text: &str| text.as_bytes().get(1) == Some(&b':');
    let rooted = matches!(folder.as_bytes(), [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic());
    (folder.starts_with('/') || folder.starts_with("\\\\") || rooted)
        && !path.contains('\\')
        && !drive(path)
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// What the writer of an exported file says of it.
#[derive(Deserialize)]
pub struct AssetWritten {
    folder: String,
    path: String,
    size: u64,
    media_type: String,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    session_credential: Option<SessionCredential>,
}

/// POST /api/assets/{id}/exported — the file is written; keep where.
pub async fn exported(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Path(id): Path<String>,
    Json(written): Json<AssetWritten>,
) -> Json<ApiResponse<()>> {
    if bridge.is_some() && !launch_writes(&scope) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::AssetReadOnly,
            "this launch may not write files in the project",
        ));
    }
    let shown =
        |text: &str| !text.is_empty() && text.len() <= 4_096 && !text.chars().any(char::is_control);
    if !(shown(&written.folder)
        && shown(&written.path)
        && shown(&written.media_type)
        && is_place(&written.folder, &written.path)
        && i64::try_from(written.size).is_ok())
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::AssetInvalid,
            "folder, path and media_type are the ones of the written file",
        ));
    }
    let caller = Caller::new(bridge, scope, marker);
    match readable(&state, &caller, &id).await {
        Ok(Some(_)) => {}
        Ok(None) => return Json(missing()),
        Err(error) => return Json(refusal(&error)),
    }
    let kept = state
        .db
        .with_conn(move |conn| {
            let session = proven(conn, &caller, written.session_credential.as_ref())?;
            let (creator, cli_session) = match session {
                Some((session, agent, _)) => (agent, Some(session)),
                None => (caller.name(), None),
            };
            assets::note_export(
                conn,
                &id,
                &AssetExport {
                    project_name: None,
                    folder: written.folder,
                    path: written.path,
                    media_type: written.media_type,
                    size: written.size,
                    width: written.width,
                    height: written.height,
                    creator,
                    cli_session,
                    times: 1,
                    exported_at: Utc::now().to_rfc3339(),
                },
            )
        })
        .await;
    Json(match kept {
        Ok(()) => ApiResponse::ok(()),
        Err(error) => refusal(&error),
    })
}

#[derive(Debug, Default, Deserialize)]
pub struct OlderQuery {
    /// A project id, or `general`. Absent: every space.
    space: Option<String>,
}

async fn older_files(
    state: &AppState,
    query: OlderQuery,
) -> anyhow::Result<(Vec<assets::OlderFile>, OlderGenerations)> {
    let space = query.space.filter(|space| !space.is_empty());
    let known = state
        .db
        .with_read_conn(move |conn| {
            let space = space.as_deref();
            assets::older(
                conn,
                space.map(|space| (space != "general").then_some(space)),
            )
        })
        .await?;
    let (there, missing) = tokio::task::spawn_blocking(move || {
        let (mut there, mut missing) = (Vec::new(), 0);
        for file in known {
            let size = match std::fs::metadata(&file.disk_path) {
                Ok(details) if details.is_file() => details.len(),
                _ => {
                    missing += 1;
                    continue;
                }
            };
            let content = file.maybe_of.as_ref().and_then(|_| {
                asset_store::hash_of(std::path::Path::new(&file.disk_path), size)
                    .ok()
                    .flatten()
            });
            there.push((file, size, content));
        }
        (there, missing)
    })
    .await?;
    state
        .db
        .with_conn(move |conn| {
            let mut found = OlderGenerations {
                missing,
                ..Default::default()
            };
            let mut offered = Vec::new();
            for (file, size, content) in there {
                if let (Some(job), Some(content)) = (&file.maybe_of, &content) {
                    if assets::settle(conn, job, &file.file_id, content)? {
                        continue;
                    }
                }
                found.files += 1;
                found.bytes += size;
                offered.push(file);
            }
            Ok((offered, found))
        })
        .await
}

/// GET /api/assets/older
pub async fn older(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Query(query): Query<OlderQuery>,
) -> Json<ApiResponse<OlderGenerations>> {
    if Caller::new(bridge, scope, marker).is_agent() {
        return Json(person_only("brings older generations into the library"));
    }
    Json(match older_files(&state, query).await {
        Ok((_, found)) => ApiResponse::ok(found),
        Err(error) => refusal(&error),
    })
}

/// POST /api/assets/older — each goes to the space of its discussion; the discussion keeps
/// its own. A full space refuses the rest of its files, not those of the others.
pub async fn import_older(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Json(asked): Json<OlderQuery>,
) -> Json<ApiResponse<OlderImport>> {
    let caller = Caller::new(bridge, scope, marker);
    if caller.is_agent() {
        return Json(person_only("brings older generations into the library"));
    }
    let files = match older_files(&state, asked).await {
        Ok((files, _)) => files,
        Err(error) => return Json(refusal(&error)),
    };
    let mut done = OlderImport::default();
    for file in files {
        let kept = keep_discussion_file(
            &state,
            &file.file_id,
            file.project_id,
            None,
            Vec::new(),
            "media".into(),
        )
        .await;
        match kept {
            Ok(Some(_)) => done.added += 1,
            Ok(None) => done.refused += 1,
            Err(error) => {
                tracing::warn!(target: "kronn::assets", file = %file.file_id, "older generation not added: {error:#}");
                done.refused += 1;
            }
        }
    }
    Json(ApiResponse::ok(done))
}

/// One byte range, `None` for the whole file, `Err` when it asks past its end. Several
/// ranges, or a header that is not one, get the whole file, as RFC 9110 allows.
fn asked_range(headers: &HeaderMap, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some((from, to)) = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().strip_prefix("bytes="))
        .filter(|value| !value.contains(','))
        .and_then(|value| value.split_once('-'))
    else {
        return Ok(None);
    };
    let number = |text: &str| text.trim().parse::<u64>().ok();
    let (first, last) = match (from.trim().is_empty(), number(from), number(to)) {
        // The last bytes.
        (true, _, Some(0)) => return Err(()),
        (true, _, Some(count)) => (size.saturating_sub(count), size.saturating_sub(1)),
        (false, Some(first), last) if to.trim().is_empty() || last.is_some() => {
            (first, last.unwrap_or(u64::MAX).min(size.saturating_sub(1)))
        }
        _ => return Ok(None),
    };
    if first >= size {
        return Err(());
    }
    // A backwards range is not one.
    Ok((first <= last).then_some((first, last)))
}

/// GET /api/assets/{id}/content
pub async fn content(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let caller = Caller::new(bridge, scope, marker);
    let asset = match readable(&state, &caller, &id).await {
        Ok(Some(asset)) => asset,
        Ok(None) => return (StatusCode::NOT_FOUND, "no such file").into_response(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    match serve_content(&asset.name, &asset.media_type, &asset.sha256, &headers).await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(target: "kronn::assets", asset = %asset.id, "content unreadable: {error:#}");
            (StatusCode::NOT_FOUND, "the file is missing on disk").into_response()
        }
    }
}

/// The bytes of one content of the store, never run by who opens them.
pub async fn serve_content(
    name: &str,
    media_type: &str,
    sha256: &str,
    headers: &HeaderMap,
) -> anyhow::Result<Response> {
    let shown = asset_store::shown_in_place(media_type);
    let etag = format!("\"{sha256}\"");
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, media_type)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        // Opened on its own, it runs nothing and loads nothing.
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'; sandbox",
        )
        .header(
            header::CONTENT_DISPOSITION,
            if shown {
                crate::api::attachment::inline(name)
            } else {
                crate::api::attachment::attachment(name)
            },
        )
        .header(header::ACCEPT_RANGES, "bytes")
        // The bytes of an id never change; the right to read them may, so no shared
        // cache keeps them.
        .header(header::CACHE_CONTROL, "private, max-age=31536000, immutable")
        .header(header::ETAG, &etag);
    let known = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains(&etag));
    if known {
        return Ok(response
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())?);
    }
    let mut file =
        tokio::fs::File::open(asset_store::path_of(&asset_store::root()?, sha256)?).await?;
    let size = file.metadata().await?.len();
    let (first, count) = match asked_range(headers, size) {
        Err(()) => {
            return Ok(response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())?)
        }
        Ok(None) => (0, size),
        Ok(Some((first, last))) => {
            response = response.status(StatusCode::PARTIAL_CONTENT).header(
                header::CONTENT_RANGE,
                format!("bytes {first}-{last}/{size}"),
            );
            (first, last - first + 1)
        }
    };
    file.seek(SeekFrom::Start(first)).await?;
    Ok(response
        .header(header::CONTENT_LENGTH, count)
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(
            file.take(count),
        )))?)
}

/// POST /api/assets — multipart: `project_id` and `tags` (comma separated) before `file`,
/// which goes to disk as it comes.
pub async fn upload(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    mut multipart: Multipart,
) -> Json<ApiResponse<AssetAdded>> {
    let caller = Caller::new(bridge, scope, marker);
    let bad = |text: String| Json(ApiResponse::err_coded(ApiErrorCode::AssetInvalid, text));
    let (mut project, mut tags) = (None, Vec::new());
    let mut credential: Option<SessionCredential> = None;
    loop {
        let mut field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => return bad("no file in the request".into()),
            Err(error) => return bad(format!("unreadable upload: {error}")),
        };
        let field_name = field.name().unwrap_or_default().to_string();
        if field_name != "file" {
            let Ok(text) = field.text().await else {
                return bad(format!("unreadable field « {field_name} »"));
            };
            match field_name.as_str() {
                "project_id" => project = Some(text),
                "tags" => tags = text.split(',').map(str::to_string).collect(),
                "session_credential" => credential = serde_json::from_value(text.into()).ok(),
                _ => {}
            }
            continue;
        }
        let name = field.file_name().unwrap_or("file").to_string();
        let received = async {
            // Asked before a byte is received.
            let asked = project.clone();
            let space = {
                let caller = caller.clone();
                state
                    .db
                    .with_read_conn(move |conn| caller.space(conn, asked.as_deref()))
                    .await?
            };
            let mut incoming = Incoming::open(&asset_store::root()?, limits(&state).await)?;
            while let Some(chunk) = field.chunk().await? {
                incoming =
                    tokio::task::spawn_blocking(move || incoming.write(&chunk).map(|()| incoming))
                        .await??;
            }
            let received = tokio::task::spawn_blocking(move || incoming.finish()).await??;
            anyhow::Ok((space, received))
        }
        .await;
        let (space, received) = match received {
            Ok(done) => done,
            Err(error) => return Json(refusal(&error)),
        };
        let kind = if caller.is_agent() {
            AssetSourceKind::Agent
        } else {
            AssetSourceKind::Upload
        };
        let mut origin = Origin::new(kind, "");
        origin.discussion_id = caller
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.launch_discussion().map(str::to_string));
        let mut new = NewAsset {
            project_id: space,
            declared_type: declared_type(&name),
            name,
            tags,
            creator: caller.name(),
            origin,
        };
        let asking = caller.clone();
        let kept = state
            .db
            .with_conn(move |conn| {
                let proof = credential.as_ref();
                sign(conn, &asking, proof, &mut new.creator, &mut new.origin)?;
                assets::add(conn, &received, &new, Utc::now())
            })
            .await;
        return Json(match kept {
            Ok(added) => ApiResponse::ok(caller.sees_added(added)),
            Err(error) => refusal(&error),
        });
    }
}

/// The type a file name suggests; an unknown extension suggests none.
pub fn declared_type(name: &str) -> Option<String> {
    let found = crate::core::context_files::mime_from_extension(name);
    let lower = name.to_ascii_lowercase();
    let text = [".txt", ".md", ".log"]
        .iter()
        .any(|end| lower.ends_with(end));
    (found != "text/plain" || text).then(|| found.to_string())
}

/// Copy a discussion's file into the library, with what is known of its generation. The
/// discussion keeps its own.
pub async fn keep_discussion_file(
    state: &AppState,
    file_id: &str,
    space: Option<String>,
    name: Option<String>,
    tags: Vec<String>,
    creator: String,
) -> anyhow::Result<Option<AssetAdded>> {
    keep_signed(state, file_id, space, name, tags, creator, None).await
}

async fn keep_signed(
    state: &AppState,
    file_id: &str,
    space: Option<String>,
    name: Option<String>,
    tags: Vec<String>,
    creator: String,
    signed: Option<(Caller, SessionCredential)>,
) -> anyhow::Result<Option<AssetAdded>> {
    let id = file_id.to_string();
    let found = state
        .db
        .with_read_conn(move |conn| assets::discussion_file(conn, &id))
        .await?;
    let Some(file) = found else {
        return Ok(None);
    };
    let limits = limits(state).await;
    let path = file.disk_path;
    let received = tokio::task::spawn_blocking(move || {
        let mut reader = std::fs::File::open(&path)?;
        Received::from_reader(&asset_store::root()?, limits, &mut reader)
    })
    .await??;
    let given = name.filter(|name| !name.trim().is_empty());
    // The name this file gave its own entry. Another file with the same content proves
    // nothing about where the present name comes from.
    let automatic = given.is_some().then(|| assets::clean_name(&file.name));
    let own = file_id.to_string();
    let name = given.unwrap_or(file.name);
    let mut new = NewAsset {
        project_id: space,
        declared_type: declared_type(&name),
        name,
        tags,
        creator,
        origin: file.origin,
    };
    state
        .db
        .with_conn(move |conn| {
            if let Some((caller, proof)) = &signed {
                sign(conn, caller, Some(proof), &mut new.creator, &mut new.origin)?;
            }
            let mut added = assets::add(conn, &received, &new, Utc::now())?;
            let first = added.asset.sources.first();
            let made_it = first.is_some_and(|source| source.file_id.as_ref() == Some(&own));
            if added.already_there && made_it && automatic.as_deref() == Some(&added.asset.name) {
                let id = added.asset.id.clone();
                if let Some(named) =
                    assets::update(conn, &id, Some(&new.name), None, None, Utc::now())?
                {
                    added.asset = named;
                }
            }
            Ok(added)
        })
        .await
        .map(Some)
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct AssetFromFile {
    /// A file of a discussion: an upload, a generated picture or video.
    pub context_file_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub tags: Option<Vec<String>>,
    /// Attached by the bridge, never by a model.
    #[serde(default)]
    #[ts(skip)]
    pub session_credential: Option<SessionCredential>,
}

/// POST /api/assets/from-file — the gate has checked that the caller reads this file.
pub async fn from_file(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Json(asked): Json<AssetFromFile>,
) -> Json<ApiResponse<AssetAdded>> {
    let caller = Caller::new(bridge, scope, marker);
    let creator = caller.name();
    let (project, file) = (asked.project_id.clone(), asked.context_file_id.clone());
    let (free, asking) = (caller.bridge.is_none(), caller.clone());
    let space = state
        .db
        .with_read_conn(move |conn| match project {
            // Named by nobody, it stays where its discussion is. A launch has one project.
            None if free => assets::project_of_file(conn, &file),
            project => asking.space(conn, project.as_deref()),
        })
        .await;
    let kept = match space {
        Ok(space) => {
            let signed = asked
                .session_credential
                .map(|proof| (caller.clone(), proof));
            keep_signed(
                &state,
                &asked.context_file_id,
                space,
                asked.name,
                asked.tags.unwrap_or_default(),
                creator,
                signed,
            )
            .await
        }
        Err(error) => Err(error),
    };
    Json(match kept {
        Ok(Some(added)) => ApiResponse::ok(caller.sees_added(added)),
        Ok(None) => missing(),
        Err(error) => refusal(&error),
    })
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct AssetChange {
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub tags: Option<Vec<String>>,
}

/// PATCH /api/assets/{id}
pub async fn update(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Path(id): Path<String>,
    Json(change): Json<AssetChange>,
) -> Json<ApiResponse<Asset>> {
    let caller = Caller::new(bridge, scope, marker);
    match readable(&state, &caller, &id).await {
        Ok(Some(asset)) if caller.writes(&asset) => {}
        Ok(_) => return Json(missing()),
        Err(error) => return Json(refusal(&error)),
    }
    let changed = state
        .db
        .with_conn(move |conn| {
            assets::update(
                conn,
                &id,
                change.name.as_deref(),
                change.description.as_deref(),
                change.tags.as_deref(),
                Utc::now(),
            )
        })
        .await;
    Json(match changed {
        Ok(Some(mut asset)) => {
            let project = asset.project_id.clone();
            assets::redact(&mut asset, &caller.viewer(project.as_deref()));
            ApiResponse::ok(asset)
        }
        Ok(None) => missing(),
        Err(error) => refusal(&error),
    })
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct AssetCopy {
    /// The space to copy to; `null`: General.
    pub project_id: Option<String>,
}

/// POST /api/assets/{id}/copy
pub async fn copy(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Path(id): Path<String>,
    Json(asked): Json<AssetCopy>,
) -> Json<ApiResponse<AssetAdded>> {
    let caller = Caller::new(bridge, scope, marker);
    if caller.is_agent() {
        return Json(person_only("copies a file to another space of the library"));
    }
    let limits = limits(&state).await;
    let copied = state
        .db
        .with_conn(move |conn| {
            let space = caller.space(conn, asked.project_id.as_deref())?;
            assets::copy_to(conn, &id, space.as_deref(), "user", limits, Utc::now())
        })
        .await;
    Json(match copied {
        Ok(Some(added)) => ApiResponse::ok(added),
        Ok(None) => missing(),
        Err(error) => refusal(&error),
    })
}

/// DELETE /api/assets/{id}
pub async fn delete(
    State(state): State<AppState>,
    bridge: Bridge,
    scope: Scope,
    marker: AgentMark,
    Path(id): Path<String>,
) -> Json<ApiResponse<()>> {
    if Caller::new(bridge, scope, marker).is_agent() {
        return Json(person_only("removes a file from the library"));
    }
    let deleted = state
        .db
        .with_conn(move |conn| assets::delete(conn, &asset_store::root()?, &id))
        .await;
    Json(match deleted {
        Ok(true) => ApiResponse::ok(()),
        Ok(false) => missing(),
        Err(error) => refusal(&error),
    })
}

/// More than a screen shows, less than a mistake could ask for.
const MAX_SELECTION: usize = 1_000;

fn selection(
    caller: &Caller,
    asked: AssetSelection,
) -> Result<Vec<String>, (ApiErrorCode, String)> {
    if caller.is_agent() {
        return Err((
            ApiErrorCode::AssetPersonOnly,
            "only a person removes files from the library".into(),
        ));
    }
    let mut ids = asked.ids;
    ids.sort();
    ids.dedup();
    if ids.is_empty() || ids.len() > MAX_SELECTION {
        return Err((
            ApiErrorCode::AssetInvalid,
            format!("select between 1 and {MAX_SELECTION} files"),
        ));
    }
    Ok(ids)
}

/// POST /api/assets/selection — what these files weigh and where else they are found.
pub async fn selection_facts(
    State(state): State<AppState>,
    caller: Caller,
    Json(asked): Json<AssetSelection>,
) -> Json<ApiResponse<AssetSelectionFacts>> {
    let ids = match selection(&caller, asked) {
        Ok(ids) => ids,
        Err((code, why)) => return Json(ApiResponse::err_coded(code, why)),
    };
    let facts = state
        .db
        .with_read_conn(move |conn| assets::selection_facts(conn, &ids))
        .await;
    Json(match facts {
        Ok(facts) => ApiResponse::ok(facts),
        Err(error) => refusal(&error),
    })
}

/// POST /api/assets/delete — several files; one that stays does not keep the others.
pub async fn delete_all(
    State(state): State<AppState>,
    caller: Caller,
    Json(asked): Json<AssetSelection>,
) -> Json<ApiResponse<AssetsDeleted>> {
    let ids = match selection(&caller, asked) {
        Ok(ids) => ids,
        Err((code, why)) => return Json(ApiResponse::err_coded(code, why)),
    };
    let done = state
        .db
        .with_conn(move |conn| Ok(assets::delete_all(conn, &asset_store::root()?, &ids)))
        .await;
    Json(match done {
        Ok(done) => ApiResponse::ok(done),
        Err(error) => refusal(&error),
    })
}

#[derive(Debug, Default, Deserialize)]
pub struct TagsQuery {
    space: Option<String>,
}

/// GET /api/assets/tags — those of one space, or of every one when none is named.
pub async fn tags(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<TagsQuery>,
) -> Json<ApiResponse<Vec<AssetTagCount>>> {
    if caller.is_agent() {
        return Json(person_only("lists the tags of every project"));
    }
    let space = query.space.filter(|space| !space.is_empty());
    let found = state
        .db
        .with_read_conn(move |conn| {
            let space = space
                .as_deref()
                .map(|space| Some(space).filter(|space| *space != "general"));
            assets::tags(conn, space)
        })
        .await;
    Json(match found {
        Ok(tags) => ApiResponse::ok(tags),
        Err(error) => refusal(&error),
    })
}

#[derive(Debug, Default, Deserialize)]
pub struct UsageQuery {
    project_id: Option<String>,
}

/// GET /api/assets/usage — what one space holds, General when none is named.
pub async fn usage(
    State(state): State<AppState>,
    Query(query): Query<UsageQuery>,
) -> Json<ApiResponse<AssetUsage>> {
    let limits = limits(&state).await;
    let project = query.project_id.filter(|project| !project.is_empty());
    let used = state
        .db
        .with_read_conn(move |conn| assets::usage(conn, project.as_deref(), limits))
        .await;
    Json(match used {
        Ok(usage) => ApiResponse::ok(usage),
        Err(error) => refusal(&error),
    })
}

/// GET /api/assets/limits
pub async fn get_limits(State(state): State<AppState>) -> Json<ApiResponse<AssetLimits>> {
    Json(ApiResponse::ok(limits(&state).await))
}

/// PUT /api/assets/limits — applies at once. A limit under what a space holds removes
/// nothing: it only refuses what would come next.
pub async fn set_limits(
    State(state): State<AppState>,
    bridge: Bridge,
    marker: AgentMark,
    Json(asked): Json<AssetLimits>,
) -> Json<ApiResponse<AssetLimits>> {
    if bridge.is_some() || marker.is_some() {
        return Json(person_only("sets the limits of the library"));
    }
    if asked.file_mb == 0 || asked.scope_mb < asked.file_mb {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::AssetInvalid,
            "a file must fit in a space: the first limit is at least 1 MB and at most the second",
        ));
    }
    if asked.page_file_mb == 0 || asked.page_mb < asked.page_file_mb {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::AssetInvalid,
            "a file must fit in an Artifact: its limit is at least 1 MB and at most the Artifact's",
        ));
    }
    if !(1..=AssetLimits::MAX_PAGE_STATE_MB).contains(&asked.page_state_mb) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::AssetInvalid,
            "the save of an Artifact takes 1 to 32 MB",
        ));
    }
    let mut config = state.config.write().await;
    let mut next = config.clone();
    next.asset_limits = Some(asked);
    if let Err(error) = crate::core::config::save(&next).await {
        return Json(refusal(&error.context("the limits were not saved")));
    }
    *config = next;
    Json(ApiResponse::ok(asked))
}

/// Remove what a crash left between a file and its row. Run once at start.
pub async fn sweep(state: &AppState) -> anyhow::Result<usize> {
    let root = asset_store::root()?;
    let looked = root.clone();
    let old = tokio::task::spawn_blocking(move || {
        asset_store::old_files(&looked, asset_store::ORPHAN_AGE)
    })
    .await?;
    if old.is_empty() {
        return Ok(0);
    }
    state
        .db
        .with_conn(move |conn| assets::sweep(conn, &root, &old))
        .await
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::{compare_files, is_place};

    #[test]
    fn a_request_reads_within_its_budget_and_the_next_one_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            (name.to_string(), path.to_str().unwrap().to_string())
        };
        let gone = ("gone".to_string(), "/nowhere/file".to_string());
        let files = vec![
            gone,
            file("a", b"wall"),
            file("b", b"wall"),
            file("c", b"longer"),
        ];
        let names = |hashes: &[(String, String)]| -> Vec<String> {
            hashes.iter().map(|(name, _)| name.clone()).collect()
        };
        let (hashes, remain) = compare_files(files.clone(), 4, 7);
        assert_eq!((names(&hashes), remain), (vec!["a".to_string()], true));
        assert_eq!(hashes[0].1.len(), 64);
        // Larger than the budget: read alone, never put off for ever.
        let (hashes, remain) = compare_files(files[2..].to_vec(), 4, 3);
        assert_eq!((names(&hashes), remain), (vec!["b".to_string()], true));
        // Not the size announced: settled, and never the same content.
        let (hashes, remain) = compare_files(files[3..].to_vec(), 4, 7);
        assert_eq!((hashes[0].1.as_str(), remain), ("", false));
    }

    #[test]
    fn a_place_is_a_path_under_an_absolute_folder() {
        for (folder, path) in [
            ("/code", "a/b.webp"),
            ("C:\\code", "b.webp"),
            ("/", "..b/c"),
        ] {
            assert!(is_place(folder, path), "{folder} {path}");
        }
        for (folder, path) in [
            ("code", "b.webp"),
            ("C:code", "b.webp"),
            ("/code", "/etc/b"),
            ("/code", "../b"),
            ("/code", "a/../../b"),
            ("/code", "a//b"),
            ("/code", "./b"),
            ("/code", "a\\..\\b"),
            ("/code", "C:b"),
        ] {
            assert!(!is_place(folder, path), "{folder} {path}");
        }
    }
}
