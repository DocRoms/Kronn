//! A file of the library, ready to be written in a project (KT-2728). The bytes go to the
//! caller, which writes them where it works: the server never guesses which copy of a
//! project that is.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use tokio::sync::Semaphore;
use ts_rs::TS;

use crate::api::assets::{self, Caller};
use crate::core::asset_store;
use crate::core::bridge_token::{AgentMark, BridgeCaller, ReadScope};
use crate::core::picture_export::{export, Format, Wanted, MAX_SIDE};
use crate::models::{ApiErrorCode, ApiResponse, Asset};
use crate::AppState;

/// A picture is decoded in memory: two at a time.
static CONVERSIONS: Semaphore = Semaphore::const_new(2);

#[derive(Debug, Default, Deserialize, TS)]
#[ts(export)]
pub struct ExportAssetRequest {
    /// `webp`, `png` or `jpeg`. Absent: the file as it is, unless a size is asked.
    #[serde(default)]
    pub format: Option<String>,
    /// Pixels. With both, the picture fits inside; its proportions are kept.
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// 1 to 100, 85 by default; WebP at 100 loses nothing.
    #[serde(default)]
    pub quality: Option<u8>,
    /// Absent: what the generation was asked.
    #[serde(default)]
    pub seamless: Option<bool>,
}

fn refused(status: StatusCode, code: ApiErrorCode, message: &str) -> Response {
    (status, Json(ApiResponse::<()>::err_coded(code, message))).into_response()
}

fn wanted(asset: &Asset, request: &ExportAssetRequest) -> Result<Option<Wanted>, String> {
    let sides = [request.width, request.height];
    if sides
        .iter()
        .flatten()
        .any(|side| *side == 0 || *side > MAX_SIDE)
    {
        return Err(format!("width and height go from 1 to {MAX_SIDE}"));
    }
    if request.quality.is_some_and(|q| !(1..=100).contains(&q)) {
        return Err("quality goes from 1 to 100".into());
    }
    let own = Format::of(&asset.media_type);
    let asked = match request.format.as_deref() {
        None => own,
        Some(name) => Some(Format::parse(name).ok_or("format is webp, png or jpeg".to_string())?),
    };
    let unchanged = sides == [None, None]
        && request.quality.is_none()
        && (request.format.is_none() || asked == own);
    if unchanged {
        return Ok(None);
    }
    match (asked, own) {
        (Some(format), Some(_)) => Ok(Some(Wanted {
            format,
            width: request.width,
            height: request.height,
            quality: request.quality,
            seamless: request.seamless.unwrap_or(asset.seamless),
        })),
        _ => Err(format!(
            "only a PNG, JPEG or WebP picture is converted; this file is {}. Leave out \
             format, width, height and quality to take it as it is",
            asset.media_type
        )),
    }
}

/// POST /api/assets/{id}/export
pub async fn export_route(
    State(state): State<AppState>,
    bridge: Option<Extension<BridgeCaller>>,
    scope: Option<Extension<ReadScope>>,
    marker: AgentMark,
    Path(id): Path<String>,
    Json(request): Json<ExportAssetRequest>,
) -> Response {
    // It is asked for to be written: a launch that edits no file gets no file.
    let writes = scope
        .as_ref()
        .is_some_and(|Extension(scope)| scope.grant.scope.writes_files);
    if bridge.is_some() && !writes {
        return refused(
            StatusCode::FORBIDDEN,
            ApiErrorCode::AssetReadOnly,
            "this launch may not write files in the project",
        );
    }
    let caller = Caller::new(bridge, scope, marker);
    let asset = match assets::readable(&state, &caller, &id).await {
        Ok(Some(asset)) => asset,
        Ok(None) => {
            return refused(
                StatusCode::NOT_FOUND,
                ApiErrorCode::AssetMissing,
                "no such file in the library",
            )
        }
        Err(error) => return internal(&error),
    };
    // Its type was read from its bytes: nothing a tool would run leaves this way.
    if !asset_store::placed_in_a_project(&asset.media_type) {
        return refused(
            StatusCode::BAD_REQUEST,
            ApiErrorCode::AssetInvalid,
            "only pictures, sounds, videos, 3D models and PDF files are exported to a project",
        );
    }
    let wanted = match wanted(&asset, &request) {
        Ok(wanted) => wanted,
        Err(message) => {
            return refused(
                StatusCode::BAD_REQUEST,
                ApiErrorCode::AssetInvalid,
                &message,
            )
        }
    };
    let path = match asset_store::root().and_then(|r| asset_store::path_of(&r, &asset.sha256)) {
        Ok(path) => path,
        Err(error) => return internal(&error),
    };
    let Some(wanted) = wanted else {
        return match tokio::fs::File::open(path).await {
            Ok(file) => answer(
                &asset.media_type,
                asset.size,
                &[],
                Body::from_stream(tokio_util::io::ReaderStream::new(file)),
            ),
            Err(error) => internal(&error.into()),
        };
    };
    let Ok(_turn) = CONVERSIONS.acquire().await else {
        return internal(&anyhow::anyhow!("no conversion can start"));
    };
    let done = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(path)?;
        export(&bytes, wanted)
    })
    .await;
    match done {
        Ok(Ok(done)) => answer(
            wanted.format.media_type(),
            done.bytes.len() as u64,
            &[
                ("x-kronn-width", Some(done.width)),
                ("x-kronn-height", Some(done.height)),
                ("x-kronn-quality", done.quality.map(u32::from)),
            ],
            Body::from(done.bytes),
        ),
        Ok(Err(error)) => refused(
            StatusCode::BAD_REQUEST,
            ApiErrorCode::AssetInvalid,
            &format!("{error:#}"),
        ),
        Err(error) => internal(&error.into()),
    }
}

fn internal(error: &anyhow::Error) -> Response {
    let answer = assets::refusal::<()>(error);
    (StatusCode::INTERNAL_SERVER_ERROR, Json(answer)).into_response()
}

/// `applied`: what the conversion really used, for the caller to report.
fn answer(
    media_type: &str,
    size: u64,
    applied: &[(&'static str, Option<u32>)],
    body: Body,
) -> Response {
    let mut response = body.into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(media_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment"),
    );
    for (name, value) in applied {
        if let Some(value) = value {
            headers.insert(*name, HeaderValue::from(*value));
        }
    }
    response
}
