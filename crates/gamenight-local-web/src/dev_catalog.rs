//! Opt-in adapter for previewing a separately supplied catalog UI locally.
use crate::{cloud::discovery, daemon, room_controls, SharedState};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct Request {
    #[serde(default)]
    profile: String,
    #[serde(default)]
    game: String,
}
fn require_preview() -> Result<(), StatusCode> {
    if std::env::var_os("GAMENIGHT_DEV_CATALOG_DIR").is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(())
}

pub async fn status(
    State(state): State<SharedState>,
    Query(request): Query<Request>,
) -> Result<Json<Value>, StatusCode> {
    require_preview()?;
    let party = daemon::party(&state).await?;
    if room_controls::linked_player(&state, &party, &request.profile).is_none() {
        return Ok(Json(json!({"status":"none"})));
    }
    Ok(Json(
        json!({"status":"connected","room_code":"Local","players":party.seats.iter().filter(|s|s.occupant.player_id().is_some()).count(),"fresh":true,"discovery":discovery::snapshot(&party,&None)}),
    ))
}
pub async fn next(
    State(state): State<SharedState>,
    Json(request): Json<Request>,
) -> Result<Json<Value>, StatusCode> {
    require_preview()?;
    room_controls::play_next(&state, &request.profile, &request.game, false).await?;
    Ok(Json(json!({"selection":null})))
}
