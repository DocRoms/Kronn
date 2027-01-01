//! An export ready to download, every secret masked, with what the masks took
//! out: what `GET …/export` answers, and what an export that keeps values
//! (KT-2580) starts from.

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::core::export_keep::{KeepRefusal, Originals};
use crate::models::{ApiErrorCode, ApiResponse};

pub struct ExportFile {
    pub filename: String,
    pub body: String,
    pub originals: Originals,
}

impl ExportFile {
    /// `envelope` as a file named after `name`, then `suffix`.
    pub fn of(
        name: &str,
        suffix: &str,
        envelope: &impl serde::Serialize,
        originals: Originals,
    ) -> Result<Self, Response> {
        let name: String = name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        Ok(Self {
            filename: format!("{name}.{suffix}"),
            body: serde_json::to_string_pretty(envelope).map_err(failed)?,
            originals,
        })
    }
}

impl IntoResponse for ExportFile {
    fn into_response(self) -> Response {
        (
            [
                (header::CONTENT_TYPE, "application/json".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    crate::api::attachment::attachment(&self.filename),
                ),
            ],
            self.body,
        )
            .into_response()
    }
}

/// The 500 of an export that could not be built.
pub fn failed(error: impl std::fmt::Display) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
}

fn coded(status: StatusCode, code: ApiErrorCode, message: &str) -> Response {
    let body = Json(ApiResponse::<()>::err_coded(code, message));
    (status, body).into_response()
}

/// An export that cannot hold all its object needs.
pub fn too_heavy(message: &str) -> Response {
    coded(
        StatusCode::PAYLOAD_TOO_LARGE,
        ApiErrorCode::ArtifactExport,
        message,
    )
}

/// Keeping a value is its owner's act, made on the export screen.
pub fn keep_forbidden() -> Response {
    coded(
        StatusCode::FORBIDDEN,
        ApiErrorCode::ExportKeepForbidden,
        "Only the user can keep a masked value in an export, on the export screen",
    )
}

/// An export refused for the values it was asked to keep.
pub fn keep_refused(refusal: KeepRefusal) -> Response {
    let (status, code) = match refusal {
        KeepRefusal::Nothing => (StatusCode::BAD_REQUEST, ApiErrorCode::ExportKeepUnknown),
        KeepRefusal::Changed => (StatusCode::CONFLICT, ApiErrorCode::ExportKeepChanged),
    };
    coded(status, code, &refusal.to_string())
}

/// No value is kept without the code of an authenticator.
pub fn keep_needs_authenticator() -> Response {
    coded(
        StatusCode::FORBIDDEN,
        ApiErrorCode::NotEnrolled,
        "Set up the authenticator before keeping a masked value in an export",
    )
}
