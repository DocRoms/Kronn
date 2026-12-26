//! Directives API — list, create, update, delete directives.

use axum::{
    extract::{Path, State},
    Json,
};

use crate::core::directives;
use crate::models::*;
use crate::AppState;

/// GET /api/directives — list all directives (builtin + custom)
pub async fn list(_state: State<AppState>) -> Json<ApiResponse<Vec<Directive>>> {
    let all = directives::list_all_directives();
    Json(ApiResponse::ok(all))
}

/// POST /api/directives — create a custom directive
pub async fn create(
    _state: State<AppState>,
    Json(req): Json<CreateDirectiveRequest>,
) -> Json<ApiResponse<Directive>> {
    match directives::save_custom_directive(
        &req.name,
        &req.description,
        &req.icon,
        &req.category,
        &req.content,
        &req.conflicts,
    ) {
        Ok(id) => match directives::get_directive(&id) {
            Some(directive) => Json(ApiResponse::ok(directive)),
            None => Json(ApiResponse::err_coded(
                ApiErrorCode::InstructionReloadFailed,
                "Directive created but could not be loaded",
            )),
        },
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::InstructionSaveFailed,
            e,
        )),
    }
}

/// PUT /api/directives/:id — update a custom directive in place. The id
/// never changes, even when the directive is renamed.
pub async fn update(
    Path(id): Path<String>,
    _state: State<AppState>,
    Json(req): Json<CreateDirectiveRequest>,
) -> Json<ApiResponse<Directive>> {
    if !id.starts_with("custom-") {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::InstructionBuiltin,
            "Cannot modify builtin directives",
        ));
    }

    match directives::update_custom_directive(
        &id,
        &req.name,
        &req.description,
        &req.icon,
        &req.category,
        &req.content,
        &req.conflicts,
    ) {
        Ok(updated_id) => match directives::get_directive(&updated_id) {
            Some(directive) => Json(ApiResponse::ok(directive)),
            None => Json(ApiResponse::err_coded(
                ApiErrorCode::InstructionReloadFailed,
                "Directive updated but could not be loaded",
            )),
        },
        Err(e) => Json(e.response()),
    }
}

/// DELETE /api/directives/:id — delete a custom directive
pub async fn delete(Path(id): Path<String>, _state: State<AppState>) -> Json<ApiResponse<bool>> {
    match directives::delete_custom_directive(&id) {
        Ok(deleted) => Json(ApiResponse::ok(deleted)),
        Err(e) => Json(ApiResponse::err_coded(
            if id.starts_with("custom-") {
                ApiErrorCode::InstructionDeleteFailed
            } else {
                ApiErrorCode::InstructionBuiltin
            },
            e,
        )),
    }
}
