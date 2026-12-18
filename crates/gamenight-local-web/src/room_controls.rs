//! What a linked phone may do to the room over the LAN: see which games this
//! host can play, add one to the end of the queue, play or start one next,
//! and change the match settings of the current or next game.
//!
//! A phone proves who it is with its profile id, which this server bound to a
//! party member when the phone signed in (like `/api/profiles/:id/*` and the
//! phone screens). It never names a player itself, so it can only act as the
//! character it is driving.
use crate::{
    cloud::{discovery, settings},
    daemon, playlist, SharedState,
};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
#[cfg(test)]
use futures_util::SinkExt;
use futures_util::StreamExt;
use gamenight_protocol::{ClientMessage, GameId, PartySnapshot, PlayerId, ServerMessage};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

/// LAN requests identify a local profile. Keep the player ID typed here.
pub(crate) fn linked_player(
    state: &SharedState,
    party: &PartySnapshot,
    profile: &str,
) -> Option<PlayerId> {
    let player = *state.lock().ok()?.bindings.get(profile)?;
    party
        .seats
        .iter()
        .any(|seat| seat.occupant.player_id() == Some(player))
        .then_some(player)
}

async fn connect_player(
    state: &SharedState,
    profile: &str,
) -> Result<(daemon::DaemonWs, PartySnapshot, PlayerId), StatusCode> {
    let (ws, party) = daemon::connect(state).await?;
    let player = linked_player(state, &party, profile).ok_or(StatusCode::FORBIDDEN)?;
    Ok((ws, party, player))
}

async fn player_party(
    state: &SharedState,
    profile: &str,
) -> Result<(PartySnapshot, PlayerId), StatusCode> {
    let party = daemon::party(state).await?;
    let player = linked_player(state, &party, profile).ok_or(StatusCode::FORBIDDEN)?;
    Ok((party, player))
}

#[derive(Deserialize)]
pub struct ProfileQuery {
    profile: String,
    /// For settings: this game instead of the one on screen, when it is
    /// being played or warmed up.
    #[serde(default)]
    game: Option<String>,
}

/// `GET /api/games?profile=…`: the games on this host and whether the party
/// can play each one now. Only `selectable` games can be queued.
pub(crate) async fn games(
    State(state): State<SharedState>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Value>, StatusCode> {
    let (party, _) = player_party(&state, &query.profile).await?;
    let mut view = json!({});
    view["games"] = discovery::games(&party, discovery::GameView::Phone);
    Ok(Json(view))
}

/// `GET /api/activity?profile=…`: the room log, oldest first, for a player
/// in the room to read back what happened tonight.
pub(crate) async fn activity(
    State(state): State<SharedState>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Value>, StatusCode> {
    let (party, _) = player_party(&state, &query.profile).await?;
    Ok(Json(json!({ "entries": party.activity })))
}

/// The buttons the game being played offers phones, like "New round", as
/// `{game, title, actions}`, or `null` when it offers none.
pub(crate) fn actions_for(party: &PartySnapshot) -> Option<Value> {
    let session = party.active_session.as_ref()?;
    let declared = party.actions.iter().find(|a| a.game == session.game)?;
    if declared.actions.is_empty() || !party.connected_games.contains(&session.game) {
        return None;
    }
    let title = party
        .library
        .iter()
        .find(|meta| meta.id == session.game)
        .map_or(session.game.0.as_str(), |meta| meta.title.as_str());
    Some(json!({"game": session.game, "title": title, "actions": declared.actions}))
}

/// `GET /api/actions?profile=…`: see [`actions_for`].
pub(crate) async fn get_actions(
    State(state): State<SharedState>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Option<Value>>, StatusCode> {
    let (party, _) = player_party(&state, &query.profile).await?;
    Ok(Json(actions_for(&party)))
}

#[derive(Deserialize)]
pub struct ActionRequest {
    profile: String,
    game: String,
    key: String,
}

/// `POST /api/actions`: presses one of the running game's buttons as the
/// profile's player. The host tells the game and writes it in the room log.
/// A refusal (the game moved on, no such button) is a 409 whose `error`
/// says why.
pub(crate) async fn trigger_action(
    State(state): State<SharedState>,
    Json(request): Json<ActionRequest>,
) -> Response {
    let (ws, party, player_id) = match connect_player(&state, &request.profile).await {
        Ok(connected) => connected,
        Err(status) => return status.into_response(),
    };
    let logged = party.activity.last().map(|e| e.id);
    let message = ClientMessage::TriggerAction {
        game: GameId(request.game),
        player_id,
        key: request.key,
    };
    // The press is in the log once the host passed it on.
    match confirmed_change(ws, message, daemon::REPLY_TIMEOUT * 2, |updated| {
        updated.activity.last().map(|e| e.id) != logged
    })
    .await
    {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(response) => response,
    }
}

fn conflict(message: &str) -> Response {
    (StatusCode::CONFLICT, Json(json!({ "error": message }))).into_response()
}

/// Actions and personal settings report a refusal with the daemon's own
/// explanation. Unrelated broadcasts do not confirm the change.
#[allow(clippy::result_large_err)]
async fn confirmed_change(
    mut ws: daemon::DaemonWs,
    command: ClientMessage,
    timeout: std::time::Duration,
    confirmed: impl Fn(&PartySnapshot) -> bool,
) -> Result<PartySnapshot, Response> {
    tokio::time::timeout(timeout, async {
        daemon::send(&mut ws, command)
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;
        while let Some(Ok(message)) = ws.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            match serde_json::from_str::<ServerMessage>(&text) {
                Ok(ServerMessage::Error { message }) => return Err(conflict(&message)),
                Ok(ServerMessage::PartyState { party }) if confirmed(&party) => {
                    let _ = ws.close(None).await;
                    return Ok(party);
                }
                _ => {}
            }
        }
        Err(conflict("Host disconnected"))
    })
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT.into_response())?
}

#[derive(Deserialize)]
pub struct QueueRequest {
    profile: String,
    game: String,
}

/// `POST /api/playlist/queue`: adds a game this host can play to the end of
/// the player queue, ahead of autoplay. Never starts or interrupts play. Answers with the playlist,
/// like `/api/playlist`.
pub(crate) async fn queue(
    State(state): State<SharedState>,
    Json(request): Json<QueueRequest>,
) -> Result<Json<playlist::View>, StatusCode> {
    let (mut ws, party, _) = connect_player(&state, &request.profile).await?;
    if !discovery::is_selectable(&party, &request.game) {
        return Err(StatusCode::CONFLICT);
    }
    let game = GameId(request.game);
    let command = ClientMessage::QueueGame {
        game: game.clone(),
        first: false,
    };
    tokio::time::timeout(daemon::REPLY_TIMEOUT * 2, async {
        let party =
            daemon::update_playlist(&mut ws, command, |party| party.playlist.is_queued(&game))
                .await?;
        let _ = ws.close(None).await;
        Ok(Json(party.into()))
    })
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
}

#[derive(Deserialize)]
pub struct NextRequest {
    profile: String,
    game: String,
    /// Start it right away; otherwise it only becomes the next game.
    #[serde(default)]
    start: bool,
}

/// `POST /api/playlist/next`: makes a game this host can play the next one
/// up (it starts loading), or with `start` plays it now: the current game
/// ends as soon as it has loaded. Answers with the playlist.
pub(crate) async fn next(
    State(state): State<SharedState>,
    Json(request): Json<NextRequest>,
) -> Result<Json<playlist::View>, StatusCode> {
    play_next(&state, &request.profile, &request.game, request.start)
        .await
        .map(Json)
}

pub(crate) async fn play_next(
    state: &SharedState,
    profile: &str,
    game: &str,
    start: bool,
) -> Result<playlist::View, StatusCode> {
    let (ws, party, _) = connect_player(state, profile).await?;
    tokio::time::timeout(
        daemon::REPLY_TIMEOUT * 3,
        discovery::select_next(ws, party, game, start),
    )
    .await
    .map_err(|_| StatusCode::CONFLICT)?
    .map(playlist::View::from)
    .map_err(|_| StatusCode::CONFLICT)
}

/// `GET /api/settings?profile=…[&game=…]`: the match settings of the game
/// being played or warmed up (or of `game`, when it is either), or `null`
/// when it declared none.
pub(crate) async fn get_settings(
    State(state): State<SharedState>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Option<Value>>, StatusCode> {
    let (party, _) = player_party(&state, &query.profile).await?;
    Ok(Json(settings::controls_for(&party, query.game.as_deref())))
}

/// `GET /api/player-settings?profile=…[&game=…]`: this phone's player's own
/// settings for the game being played or warmed up (or `game`), or `null`.
pub(crate) async fn get_player_settings(
    State(state): State<SharedState>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Option<Value>>, StatusCode> {
    let (party, player) = player_party(&state, &query.profile).await?;
    Ok(Json(settings::player_controls(
        &party,
        query.game.as_deref(),
        player,
    )))
}

#[derive(Deserialize)]
pub struct PlayerSettingRequest {
    profile: String,
    game: String,
    key: String,
    value: gamenight_protocol::SettingValue,
}

/// `POST /api/player-settings`: change one of the phone's player's own
/// settings. Answers with the updated settings, or a 409 whose `error` says
/// why the host refused.
pub(crate) async fn set_player_setting(
    State(state): State<SharedState>,
    Json(request): Json<PlayerSettingRequest>,
) -> Response {
    let (ws, _, player) = match connect_player(&state, &request.profile).await {
        Ok(connected) => connected,
        Err(status) => return status.into_response(),
    };
    let game = GameId(request.game);
    let command = ClientMessage::SetPlayerSetting {
        game: Some(game.clone()),
        player_id: player,
        key: request.key.clone(),
        value: request.value.clone(),
    };
    let result = confirmed_change(ws, command, daemon::REPLY_TIMEOUT * 3, |party| {
        party.settings.iter().any(|s| {
            s.game == game
                && s.players
                    .get(&player)
                    .and_then(|values| values.get(&request.key))
                    == Some(&request.value)
        })
    })
    .await;
    match result {
        Ok(party) => Json(settings::player_controls(&party, Some(&game.0), player)).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
pub struct SettingsRequest {
    profile: String,
    /// The game to change, for one that is not being played or warmed up
    /// (`command.instance` is then the nil session).
    #[serde(default)]
    game: Option<String>,
    command: settings::Command,
}

/// `POST /api/settings`: changes, undoes or keeps settings as the profile's
/// player. A refusal (a stale revision, a value out of range) is a 409 whose
/// `error` says why.
pub(crate) async fn set_settings(
    State(state): State<SharedState>,
    Json(request): Json<SettingsRequest>,
) -> Response {
    let (ws, party, player) = match connect_player(&state, &request.profile).await {
        Ok(connected) => connected,
        Err(status) => return status.into_response(),
    };
    let change = settings::control(
        ws,
        &party,
        player,
        request.game.as_deref(),
        &request.command,
    );
    match tokio::time::timeout(daemon::REPLY_TIMEOUT * 3, change).await {
        Err(_) => conflict("Host confirmation timed out"),
        Ok(Err(message)) => conflict(&message),
        Ok(Ok(())) => Json(settings::controls_for(
            &daemon::party(&state).await.unwrap_or(party),
            request.game.as_deref(),
        ))
        .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ServerState;

    use std::sync::{Arc, Mutex};

    /// A daemon with a connected game "test" that declared settings, an
    /// unplayable "elsewhere", and one seated player bound to profile "phone".
    async fn room() -> (SharedState, PlayerId, Vec<tokio::task::JoinHandle<()>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let _ = gamenight_daemon::run_with_library(
                listener,
                vec![
                    serde_json::from_value(json!({"id":"test","title":"Test"})).unwrap(),
                    serde_json::from_value(json!({"id":"elsewhere","title":"Elsewhere"})).unwrap(),
                ],
            )
            .await;
        });
        let state = Arc::new(Mutex::new(ServerState::new(addr.clone())));
        let (mut game, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        game.send(Message::Text(
            json!({"type":"hello","role":"game","game":"test"}).to_string(),
        ))
        .await
        .unwrap();
        daemon::read_welcome(&mut game).await.unwrap();
        game.send(Message::Text(
            json!({"type":"declare_settings","settings":[
                {"key":"items","label":"Items","kind":"toggle","default":true},
                {"key":"stock","label":"Stock","kind":"number","default":3,"min":1,"max":9},
                {"key":"sensitivity","label":"Sensitivity %","kind":"number","default":100,"min":40,"max":250,"scope":"player"}
            ]})
            .to_string(),
        ))
        .await
        .unwrap();
        game.send(Message::Text(
            json!({"type":"declare_actions","actions":[{"key":"new_round","label":"New round"}]})
                .to_string(),
        ))
        .await
        .unwrap();
        let (mut seated, _) = daemon::connect(&state).await.unwrap();
        seated
            .send(Message::Text(
                json!({"type":"join_party","name":"Phone","seat":0}).to_string(),
            ))
            .await
            .unwrap();
        let player = daemon::wait_for_new_player(&mut seated, &Default::default())
            .await
            .unwrap();
        state
            .lock()
            .unwrap()
            .bindings
            .insert("phone".into(), player);
        // Keep the game and the seated overlay connected for the test.
        let keep = tokio::spawn(async move {
            let _game = game;
            let _seated = seated;
            std::future::pending::<()>().await;
        });
        (state, player, vec![server, keep])
    }

    fn profile(id: &str) -> Query<ProfileQuery> {
        Query(ProfileQuery {
            profile: id.into(),
            game: None,
        })
    }

    #[tokio::test]
    async fn a_phone_changes_only_its_own_player_settings() {
        let (state, _, tasks) = room().await;
        let mut view = None;
        for _ in 0..50 {
            let Json(got) = get_player_settings(State(state.clone()), profile("phone"))
                .await
                .unwrap();
            if got.is_some() {
                view = got;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let view = view.expect("the warm game's player settings");
        assert_eq!(view["game"], "test");
        assert_eq!(view["settings"]["sensitivity"]["value"], 100);
        assert!(view["settings"].get("items").is_none());
        let Json(party) = get_settings(State(state.clone()), profile("phone"))
            .await
            .unwrap();
        assert!(party.unwrap()["settings"].get("sensitivity").is_none());
        assert_eq!(
            get_player_settings(State(state.clone()), profile("stranger"))
                .await
                .unwrap_err(),
            StatusCode::FORBIDDEN
        );

        let set = |value: i64| {
            set_player_setting(
                State(state.clone()),
                Json(PlayerSettingRequest {
                    profile: "phone".into(),
                    game: "test".into(),
                    key: "sensitivity".into(),
                    value: gamenight_protocol::SettingValue::Number(value),
                }),
            )
        };
        let response = set(150).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let updated: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(updated["settings"]["sensitivity"]["value"], 150);
        assert_eq!(set(999).await.status(), StatusCode::CONFLICT);
        for task in tasks {
            task.abort();
        }
    }

    #[tokio::test]
    async fn linked_phone_sees_playable_games_and_appends_to_the_queue() {
        let (state, _, tasks) = room().await;
        assert_eq!(
            games(State(state.clone()), profile("stranger"))
                .await
                .unwrap_err(),
            StatusCode::FORBIDDEN
        );
        let Json(view) = games(State(state.clone()), profile("phone")).await.unwrap();
        let find = |id: &str| {
            view["games"]
                .as_array()
                .unwrap()
                .iter()
                .find(|g| g["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(find("test")["selectable"], true);
        assert_eq!(find("test")["title"], "Test");
        assert_eq!(find("elsewhere")["selectable"], false);
        assert!(!view.to_string().contains("launch"));

        let add = |profile: &str, game: &str| {
            queue(
                State(state.clone()),
                Json(QueueRequest {
                    profile: profile.into(),
                    game: game.into(),
                }),
            )
        };
        let Json(after) = add("phone", "test").await.unwrap();
        let after = serde_json::to_value(after).unwrap();
        // The pick replaces the game's autoplay entry, first in the queue.
        let entries = after["playlist"]["entries"].as_array().unwrap();
        assert_eq!(after["playlist"]["queued"], 1);
        assert_eq!(entries[0]["game"], "test");
        assert_eq!(entries.iter().filter(|e| e["game"] == "test").count(), 1);
        assert_eq!(
            add("phone", "elsewhere").await.unwrap_err(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            add("phone", "not-on-host").await.unwrap_err(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            add("stranger", "test").await.unwrap_err(),
            StatusCode::FORBIDDEN
        );
        tasks.iter().for_each(|t| t.abort());
    }

    #[tokio::test]
    async fn linked_phone_plays_or_starts_a_game_next() {
        let (state, _, tasks) = room().await;
        let next = |profile: &str, game: &str, start: bool| {
            next(
                State(state.clone()),
                Json(NextRequest {
                    profile: profile.into(),
                    game: game.into(),
                    start,
                }),
            )
        };
        let Json(view) = next("phone", "test", false).await.unwrap();
        let view = serde_json::to_value(view).unwrap();
        assert_eq!(view["next"], "test");
        assert!(next("phone", "test", true).await.is_ok());
        assert_eq!(
            next("phone", "elsewhere", true).await.unwrap_err(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            next("stranger", "test", true).await.unwrap_err(),
            StatusCode::FORBIDDEN
        );
        tasks.iter().for_each(|t| t.abort());
    }

    #[tokio::test]
    async fn actions_are_only_offered_while_their_game_is_played() {
        let (state, _, tasks) = room().await;
        assert_eq!(
            get_actions(State(state.clone()), profile("stranger"))
                .await
                .unwrap_err(),
            StatusCode::FORBIDDEN
        );
        // "test" is only warmed up: nothing to press yet.
        let Json(none) = get_actions(State(state.clone()), profile("phone"))
            .await
            .unwrap();
        assert!(none.is_none());
        let press = trigger_action(
            State(state.clone()),
            Json(ActionRequest {
                profile: "phone".into(),
                game: "test".into(),
                key: "new_round".into(),
            }),
        )
        .await;
        assert_eq!(press.status(), StatusCode::CONFLICT);
        tasks.iter().for_each(|t| t.abort());
    }

    #[tokio::test]
    async fn settings_can_be_read_for_the_warm_game_by_name() {
        let (state, _, tasks) = room().await;
        let for_game = |game: &str| {
            get_settings(
                State(state.clone()),
                Query(ProfileQuery {
                    profile: "phone".into(),
                    game: Some(game.into()),
                }),
            )
        };
        let Json(Some(controls)) = for_game("test").await.unwrap() else {
            panic!("the warm game declared settings")
        };
        assert_eq!(controls["game"], "test");
        let Json(none) = for_game("elsewhere").await.unwrap();
        assert!(none.is_none());
        tasks.iter().for_each(|t| t.abort());
    }

    #[tokio::test]
    async fn linked_phone_reads_and_changes_settings_as_its_own_player() {
        let (state, player, tasks) = room().await;
        assert_eq!(
            get_settings(State(state.clone()), profile("stranger"))
                .await
                .unwrap_err(),
            StatusCode::FORBIDDEN
        );
        let Json(Some(controls)) = get_settings(State(state.clone()), profile("phone"))
            .await
            .unwrap()
        else {
            panic!("the warm game declared settings")
        };
        assert_eq!(controls["game"], "test");
        assert_eq!(controls["settings"]["items"]["kind"], "toggle");
        assert_eq!(controls["settings"]["stock"]["max"], 9);
        let request = |profile: &str, command: Value| {
            set_settings(
                State(state.clone()),
                Json(SettingsRequest {
                    game: None,
                    profile: profile.into(),
                    command: serde_json::from_value(command).unwrap(),
                }),
            )
        };
        let set = json!({"action":"set","instance":controls["instance"],
            "expected_revision":controls["revision"],"values":{"items":false,"stock":5}});
        assert_eq!(
            request("stranger", set.clone()).await.status(),
            StatusCode::FORBIDDEN
        );
        let response = request("phone", set.clone()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let Json(Some(changed)) = get_settings(State(state.clone()), profile("phone"))
            .await
            .unwrap()
        else {
            panic!("settings disappeared")
        };
        assert_eq!(changed["settings"]["items"]["value"], false);
        assert_eq!(changed["settings"]["stock"]["value"], 5);
        assert_eq!(changed["can_undo"], true);
        // A stale revision is refused, with the daemon's reason.
        let stale = request("phone", set).await;
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        let body = axum::body::to_bytes(stale.into_body(), 4096).await.unwrap();
        assert!(serde_json::from_slice::<Value>(&body).unwrap()["error"].is_string());
        // Out of range values are refused too.
        let wild = json!({"action":"set","instance":changed["instance"],
            "expected_revision":changed["revision"],"values":{"stock":50}});
        assert_eq!(request("phone", wild).await.status(), StatusCode::CONFLICT);
        let undo = json!({"action":"undo","instance":changed["instance"],
            "expected_revision":changed["revision"]});
        assert_eq!(request("phone", undo).await.status(), StatusCode::OK);
        let Json(Some(undone)) = get_settings(State(state.clone()), profile("phone"))
            .await
            .unwrap()
        else {
            panic!("settings disappeared")
        };
        assert_eq!(undone["settings"]["items"]["value"], true);
        // A relinked character no longer belongs to the phone's old link.
        state.lock().unwrap().link_revisions.insert(player, 7);
        let again = json!({"action":"set","instance":undone["instance"],
            "expected_revision":undone["revision"],"values":{"items":false}});
        assert_eq!(
            request("phone", again).await.status(),
            StatusCode::OK,
            "the binding, not a revision the phone sends, decides who it is"
        );
        tasks.iter().for_each(|t| t.abort());
    }
}
