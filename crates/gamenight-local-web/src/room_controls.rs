//! What a linked phone may do to the room over the LAN: see which games this
//! host can play, add one to the end of the queue, play or start one next,
//! and change the match settings of the current or next game.
//!
//! A phone proves who it is with its profile id, which this server bound to a
//! party member when the phone signed in (like `/api/profiles/:id/*` and the
//! phone screens). It never names a player itself, so it can only act as the
//! character it is driving.
use crate::{
    cloud::{discovery, settings, Seat},
    daemon, playlist, SharedState,
};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use futures_util::{SinkExt, StreamExt};
use gamenight_protocol::{ClientMessage, GameId, PartySnapshot, ServerMessage};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

/// The seat the player bound to `profile` sits in, if they are still seated.
pub(crate) fn seat(state: &SharedState, party: &PartySnapshot, profile: &str) -> Option<Seat> {
    let local = state.lock().ok()?;
    let id = *local.bindings.get(profile)?;
    let seat = party
        .seats
        .iter()
        .find(|s| s.occupant.player_id() == Some(id))?;
    Some(Seat {
        index: seat.index,
        player: id.0.to_string(),
        revision: *local.link_revisions.get(&id).unwrap_or(&0),
    })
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
    let party = daemon::party(&state).await?;
    seat(&state, &party, &query.profile).ok_or(StatusCode::FORBIDDEN)?;
    let title = |id: &str| {
        party
            .library
            .iter()
            .find(|g| g.id.0 == id)
            .map(|g| g.title.clone())
            .or_else(|| {
                party
                    .installs
                    .iter()
                    .find(|i| i.game.0 == id)
                    .map(|i| i.title.clone())
            })
    };
    let mut view = discovery::snapshot(&party, &None);
    let games: Vec<Value> = view["games"]
        .as_array_mut()
        .map(std::mem::take)
        .unwrap_or_default()
        .into_iter()
        .map(|g| {
            let id = g["id"].as_str().unwrap_or_default();
            json!({"id": id, "title": title(id), "selectable": g["selectable"], "state": g["state"], "failure": g["failure"]})
        })
        .collect();
    Ok(Json(json!({ "games": games })))
}

/// `GET /api/activity?profile=…`: the room log, oldest first, for a player
/// in the room to read back what happened tonight.
pub(crate) async fn activity(
    State(state): State<SharedState>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Value>, StatusCode> {
    let party = daemon::party(&state).await?;
    seat(&state, &party, &query.profile).ok_or(StatusCode::FORBIDDEN)?;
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
    let party = daemon::party(&state).await?;
    seat(&state, &party, &query.profile).ok_or(StatusCode::FORBIDDEN)?;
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
    let (mut ws, party) = match daemon::connect(&state).await {
        Ok(connected) => connected,
        Err(status) => return status.into_response(),
    };
    let Some(seat) = seat(&state, &party, &request.profile) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Ok(uuid) = uuid::Uuid::parse_str(&seat.player) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let logged = party.activity.last().map(|e| e.id);
    let message = ClientMessage::TriggerAction {
        game: GameId(request.game),
        player_id: gamenight_protocol::PlayerId(uuid),
        key: request.key,
    };
    if ws.send(Message::Text(message.to_json())).await.is_err() {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let result = tokio::time::timeout(daemon::REPLY_TIMEOUT * 2, async {
        while let Some(Ok(message)) = ws.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            match serde_json::from_str::<ServerMessage>(&text) {
                Ok(ServerMessage::Error { message }) => return Err(message),
                // The press is in the log once the host passed it on.
                Ok(ServerMessage::PartyState { party })
                    if party.activity.last().map(|e| e.id) != logged =>
                {
                    let _ = ws.close(None).await;
                    return Ok(());
                }
                _ => {}
            }
        }
        Err("Host disconnected".to_string())
    })
    .await;
    match result {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(message)) => {
            (StatusCode::CONFLICT, Json(json!({ "error": message }))).into_response()
        }
        Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
    }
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
    let (mut ws, party) = daemon::connect(&state).await?;
    seat(&state, &party, &request.profile).ok_or(StatusCode::FORBIDDEN)?;
    let playable = discovery::snapshot(&party, &None)["games"]
        .as_array()
        .is_some_and(|games| {
            games
                .iter()
                .any(|g| g["id"] == request.game.as_str() && g["selectable"] == true)
        });
    if !playable {
        return Err(StatusCode::CONFLICT);
    }
    let game = GameId(request.game);
    ws.send(Message::Text(
        ClientMessage::QueueGame {
            game: game.clone(),
            first: false,
        }
        .to_json(),
    ))
    .await
    .map_err(|_| StatusCode::BAD_GATEWAY)?;
    tokio::time::timeout(daemon::REPLY_TIMEOUT * 2, async {
        while let Some(message) = ws.next().await {
            let Message::Text(text) = message.map_err(|_| StatusCode::BAD_GATEWAY)? else {
                continue;
            };
            match serde_json::from_str::<ServerMessage>(&text) {
                Ok(ServerMessage::PartyState { party }) if party.playlist.is_queued(&game) => {
                    let _ = ws.close(None).await;
                    return Ok(Json(party.into()));
                }
                Ok(ServerMessage::Error { .. }) => return Err(StatusCode::CONFLICT),
                _ => {}
            }
        }
        Err(StatusCode::BAD_GATEWAY)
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
    let party = daemon::party(&state).await?;
    let seat = seat(&state, &party, &request.profile).ok_or(StatusCode::FORBIDDEN)?;
    let selection = discovery::Selection {
        command: None,
        edit: None,
        game_command: None,
        id: uuid::Uuid::new_v4().to_string(),
        game: request.game,
        seat,
        expires: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            + 30,
        start: request.start,
    };
    if !discovery::apply(&state, &selection).await {
        return Err(StatusCode::CONFLICT);
    }
    playlist::get(State(state)).await
}

/// `GET /api/settings?profile=…[&game=…]`: the match settings of the game
/// being played or warmed up (or of `game`, when it is either), or `null`
/// when it declared none.
pub(crate) async fn get_settings(
    State(state): State<SharedState>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Option<Value>>, StatusCode> {
    let party = daemon::party(&state).await?;
    seat(&state, &party, &query.profile).ok_or(StatusCode::FORBIDDEN)?;
    Ok(Json(settings::controls_for(&party, query.game.as_deref())))
}

/// `GET /api/player-settings?profile=…[&game=…]`: this phone's player's own
/// settings for the game being played or warmed up (or `game`), or `null`.
pub(crate) async fn get_player_settings(
    State(state): State<SharedState>,
    Query(query): Query<ProfileQuery>,
) -> Result<Json<Option<Value>>, StatusCode> {
    let party = daemon::party(&state).await?;
    let seat = seat(&state, &party, &query.profile).ok_or(StatusCode::FORBIDDEN)?;
    let player = gamenight_protocol::PlayerId(
        uuid::Uuid::parse_str(&seat.player).map_err(|_| StatusCode::FORBIDDEN)?,
    );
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
    let party = match daemon::party(&state).await {
        Ok(party) => party,
        Err(status) => return status.into_response(),
    };
    let Some(seat) = seat(&state, &party, &request.profile) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Ok(uuid) = uuid::Uuid::parse_str(&seat.player) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let player = gamenight_protocol::PlayerId(uuid);
    let addr = state.lock().unwrap().daemon_addr.clone();
    let game = GameId(request.game.clone());
    let result = tokio::time::timeout(daemon::REPLY_TIMEOUT * 3, async {
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .map_err(|_| "Host unavailable".to_string())?;
        ws.send(Message::Text(
            ClientMessage::Hello {
                role: gamenight_protocol::Role::Overlay,
                game: None,
                token: None,
            }
            .to_json(),
        ))
        .await
        .map_err(|_| "Host disconnected".to_string())?;
        daemon::read_welcome(&mut ws)
            .await
            .map_err(|_| "Host did not reply".to_string())?;
        ws.send(Message::Text(
            ClientMessage::SetPlayerSetting {
                game: Some(game.clone()),
                player_id: player,
                key: request.key.clone(),
                value: request.value.clone(),
            }
            .to_json(),
        ))
        .await
        .map_err(|_| "Host disconnected".to_string())?;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            match serde_json::from_str::<ServerMessage>(&text) {
                Ok(ServerMessage::Error { message }) => return Err(message),
                Ok(ServerMessage::PartyState { party }) => {
                    let set = party.settings.iter().any(|s| {
                        s.game == game
                            && s.players.get(&player).and_then(|v| v.get(&request.key))
                                == Some(&request.value)
                    });
                    if set {
                        let _ = ws.close(None).await;
                        return Ok(party);
                    }
                }
                _ => {}
            }
        }
        Err("Host disconnected".to_string())
    })
    .await;
    match result {
        Ok(Ok(party)) => Json(settings::player_controls(
            &party,
            Some(&request.game),
            player,
        ))
        .into_response(),
        Ok(Err(message)) => {
            (StatusCode::CONFLICT, Json(json!({ "error": message }))).into_response()
        }
        Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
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
    let party = match daemon::party(&state).await {
        Ok(party) => party,
        Err(status) => return status.into_response(),
    };
    let Some(seat) = seat(&state, &party, &request.profile) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    match settings::control(&state, &seat, request.game.as_deref(), &request.command).await {
        Ok(()) => Json(settings::controls_for(
            &daemon::party(&state).await.unwrap_or(party),
            request.game.as_deref(),
        ))
        .into_response(),
        Err(message) => (StatusCode::CONFLICT, Json(json!({ "error": message }))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ServerState;
    use gamenight_protocol::{PlayerId, Role};
    use std::sync::{Arc, Mutex};

    async fn overlay(addr: &str) -> daemon::DaemonWs {
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        ws.send(Message::Text(
            ClientMessage::Hello {
                role: Role::Overlay,
                game: None,
                token: None,
            }
            .to_json(),
        ))
        .await
        .unwrap();
        daemon::read_welcome(&mut ws).await.unwrap();
        ws
    }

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
        let mut seated = overlay(&addr).await;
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
