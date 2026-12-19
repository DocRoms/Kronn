//! KT-2369 (D19) — the routes that grant another Kronn access: a pairing code
//! handed out, a contact added, a deleted contact's discussions given back.
//! Each is a person's act: an agent's bridge token is refused, code or not, and
//! the strong confirmation is asked once the request is checked, so a code is
//! never spent on a refusal (KT-2342's validate-then-require). The checks and
//! the grants live with the contacts (`api::contacts`, a layer below the
//! confirmation).
#![allow(clippy::result_large_err)] // the refusal is the response, as `Strong::require` returns it

use axum::{
    extract::{Path, State},
    response::Response,
    Json,
};

use crate::api::contacts;
use crate::api::strong_confirm::{person_only, Strong};
use crate::core::bridge_token::BridgeCaller;
use crate::models::{AddContactRequest, AddContactResult, ApiResponse};
use crate::AppState;

/// POST /api/contacts/pairing-offer — see `contacts::pairing_offer_checked`.
pub async fn pairing_offer(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<BridgeCaller>>,
    strong: Strong,
    body: Option<Json<contacts::PairingOfferRequest>>,
) -> Result<Json<ApiResponse<String>>, Response> {
    // KT-2342 PERSON_ONLY_ROUTES
    if bridge.is_some() {
        return Err(person_only());
    }
    let req = body.map(|Json(req)| req).unwrap_or_default();
    contacts::pairing_offer_checked(&state, req, strong.require(&state)).await
}

/// POST /api/contacts — see `contacts::add_checked`.
pub async fn add(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<BridgeCaller>>,
    strong: Strong,
    Json(req): Json<AddContactRequest>,
) -> Result<Json<ApiResponse<AddContactResult>>, Response> {
    // KT-2342 PERSON_ONLY_ROUTES
    if bridge.is_some() {
        return Err(person_only());
    }
    contacts::add_checked(&state, req, strong.require(&state)).await
}

/// POST /api/contacts/{id}/chat — see `contacts::start_chat_checked`.
pub async fn start_chat(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<BridgeCaller>>,
    strong: Strong,
    Path(id): Path<String>,
) -> Result<Json<ApiResponse<String>>, Response> {
    // KT-2342 PERSON_ONLY_ROUTES
    if bridge.is_some() {
        return Err(person_only());
    }
    contacts::start_chat_checked(&state, id, strong.require(&state)).await
}

/// POST /api/contacts/{id}/give-back — see `contacts::give_back_checked`.
pub async fn give_back(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<BridgeCaller>>,
    strong: Strong,
    Path(id): Path<String>,
) -> Result<Json<ApiResponse<Vec<String>>>, Response> {
    // KT-2342 PERSON_ONLY_ROUTES
    if bridge.is_some() {
        return Err(person_only());
    }
    contacts::give_back_checked(&state, id, strong.require(&state)).await
}
