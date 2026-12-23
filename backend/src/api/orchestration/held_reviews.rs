//! Propose held reviews after the last blocking card disappears.
use crate::AppState;

/// A card can vanish without being answered (an edit deletes the reply that
/// held it): the reviews it held are proposed now rather than at the next restart.
pub async fn release_held_reviews_in_room(state: &AppState, discussion_id: &str) {
    let room = discussion_id.to_string();
    let held = state
        .db
        .with_read_conn(move |conn| {
            crate::db::orchestration::held_reviews_released_in_room(conn, &room)
        })
        .await;
    match held {
        Ok(held) => wake_released_reviews(state, held).await,
        Err(error) => {
            tracing::warn!(discussion_id, %error, "held reviews not read after a decision card was removed");
        }
    }
}

pub async fn wake_released_reviews(state: &AppState, held: Vec<String>) {
    for exec_id in held {
        // Posted once per attempt: the wake's notice id and dispatch key are fixed.
        if let Err(error) = super::wake_recovered_principal(&state.db, &exec_id).await {
            tracing::warn!(execution_id = %exec_id, %error, "review not proposed after its decision card was released");
        }
    }
}
