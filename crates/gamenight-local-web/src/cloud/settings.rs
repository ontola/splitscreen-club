//! Typed settings adapter. No model output becomes code or process arguments.
use super::discovery::Selection;
use crate::{daemon, SharedState};
#[cfg(test)]
use futures_util::SinkExt;
use futures_util::StreamExt;
use gamenight_protocol::{
    ClientMessage, GameId, GameSettings, PartySnapshot, PlayerId, ServerMessage, SessionId,
    SessionInfo, SettingKind, SettingScope, SettingValue, SettingsAction,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Command {
    pub action: SettingsAction,
    pub instance: SessionId,
    pub expected_revision: u64,
    #[serde(default)]
    pub values: BTreeMap<String, SettingValue>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GameCommand {
    pub text: String,
}

/// Prefer the active session unless a particular game was requested.
fn session_for<'a>(party: &'a PartySnapshot, game: Option<&str>) -> Option<&'a SessionInfo> {
    party
        .active_session
        .iter()
        .chain(&party.warm_session)
        .find(|session| game.is_none_or(|id| session.game.0 == id))
}

/// What the running game understands in plain text, if it declared that.
pub(crate) fn commands(party: &PartySnapshot) -> Option<Value> {
    let session = session_for(party, None)?;
    let declared = party.commands.iter().find(|c| c.game == session.game)?;
    Some(
        json!({"game":declared.game,"description":declared.description,"examples":declared.examples}),
    )
}

pub(crate) fn controls(party: &PartySnapshot) -> Option<Value> {
    controls_for(party, None)
}

/// Like [`controls`], for `game`, so a phone can set up a game before it
/// starts. A game that is not being played or warmed up but declared its
/// settings before (tonight or on an earlier night) answers with the nil
/// session and `"waiting": true`: changes wait for it to start.
pub(crate) fn controls_for(party: &PartySnapshot, game: Option<&str>) -> Option<Value> {
    let live = session_for(party, game);
    let (game, instance) = match live {
        Some(session) if party.connected_games.contains(&session.game) => {
            (session.game.0.as_str(), session.id)
        }
        Some(_) => return None,
        None => (game?, SessionId::waiting()),
    };
    let entry = party.settings.iter().find(|s| s.game.0 == game)?;
    let settings = setting_items(entry, None)?;
    let mut controls = json!({"game":game,"instance":instance,"revision":entry.revision,
        "can_undo":entry.can_undo,"settings":settings});
    if live.is_none() {
        controls["waiting"] = json!(true);
    }
    Some(controls)
}

/// Values and declarations must belong to the same scope. A missing value
/// makes the whole set incomplete, so never offer a partial set of controls.
fn setting_items(
    entry: &GameSettings,
    player: Option<PlayerId>,
) -> Option<serde_json::Map<String, Value>> {
    let (scope, values) = match player {
        Some(id) => (SettingScope::Player, entry.players.get(&id)?),
        None => (SettingScope::Party, &entry.values),
    };
    let mut items = serde_json::Map::new();
    for spec in entry.specs.iter().filter(|s| s.scope == scope) {
        items.insert(spec.key.clone(), setting_item(spec, values.get(&spec.key)?));
    }
    (!items.is_empty()).then_some(items)
}

fn setting_item(spec: &gamenight_protocol::SettingSpec, value: &SettingValue) -> Value {
    let mut item = json!({"label":spec.label,"description":spec.description.as_deref().unwrap_or_default(),
        "value":value,"applies":"See game description"});
    match &spec.kind {
        SettingKind::Number { min, max, .. } => {
            item["kind"] = json!("number");
            item["min"] = json!(min);
            item["max"] = json!(max);
            item["integer"] = json!(true);
        }
        SettingKind::Toggle { .. } => {
            item["kind"] = json!("toggle");
        }
        SettingKind::Choice { options, .. } => {
            item["kind"] = json!("choice");
            item["options"] = json!(options);
        }
    }
    item
}

/// `player`'s own settings for the game being played or warmed up (or
/// `game`, when it is either), in the same item shape as [`controls_for`],
/// or `None` when it declared none.
pub(crate) fn player_controls(
    party: &PartySnapshot,
    game: Option<&str>,
    player: PlayerId,
) -> Option<Value> {
    let session = session_for(party, game)?;
    let entry = party.settings.iter().find(|s| s.game == session.game)?;
    let settings = setting_items(entry, Some(player))?;
    let title = party
        .library
        .iter()
        .find(|g| g.id == session.game)
        .map(|g| &g.title);
    Some(json!({"game": session.game, "title": title, "settings": settings}))
}

pub(crate) async fn apply(state: &SharedState, selection: &Selection) -> Result<(), String> {
    let command = selection
        .command
        .as_ref()
        .ok_or("Missing settings command")?;
    selection.remaining_seconds()?;
    tokio::time::timeout(daemon::REPLY_TIMEOUT * 3, async {
        let (ws, party, player) = selection.seat.connect(state).await?;
        control(ws, &party, player, Some(&selection.game), command).await
    })
    .await
    .map_err(|_| "Host confirmation timed out".to_string())?
}

/// Send the batch on the connection that verified the player. When the caller
/// only knows the session, resolve its game from the same welcome snapshot.
pub(crate) async fn control(
    mut ws: daemon::DaemonWs,
    party: &PartySnapshot,
    player: PlayerId,
    game: Option<&str>,
    command: &Command,
) -> Result<(), String> {
    let game = match game {
        Some(game) => GameId(game.to_string()),
        None => party
            .active_session
            .iter()
            .chain(party.warm_session.iter())
            .find(|s| s.id == command.instance)
            .map(|s| s.game.clone())
            .ok_or("That game is no longer running")?,
    };
    daemon::send(
        &mut ws,
        ClientMessage::ControlSettings {
            game: game.clone(),
            session: command.instance,
            expected_revision: command.expected_revision,
            player_id: player,
            action: command.action,
            values: command.values.clone(),
        },
    )
    .await
    .map_err(|_| "Host disconnected")?;
    while let Some(Ok(Message::Text(text))) = ws.next().await {
        match serde_json::from_str::<ServerMessage>(&text) {
            Ok(ServerMessage::Error { message }) => return Err(message),
            Ok(ServerMessage::SettingsAccepted {
                game: accepted,
                session,
                revision,
            }) if accepted == game
                && session == command.instance
                && revision == command.expected_revision + 1 =>
            {
                let _ = ws.close(None).await;
                return Ok(());
            }
            _ => {}
        }
    }
    Err("Host disconnected before confirming settings".into())
}

/// Asks the running game for `text` as the player at `seat`, and returns
/// the game's own answer for that player.
/// A game that serves live-control tools (`GameCommands::mcp`) is changed
/// through those, with `bridge` for the model's steps.
pub(crate) async fn run_command(
    state: &SharedState,
    selection: &Selection,
    bridge: Option<&super::Bridge>,
    // Who asked (`account:<id>`): their own mod may be changed for good.
    asker: Option<&str>,
) -> Result<String, String> {
    let request = selection
        .game_command
        .as_ref()
        .ok_or("Missing game command")?;
    let remaining = selection.remaining_seconds()?;
    let routed = tokio::time::timeout(daemon::REPLY_TIMEOUT * 3, async {
        let (mut ws, party, player) = selection.seat.connect(state).await?;
        let game = session_for(&party, Some(&selection.game))
            .ok_or("That game is no longer running")?
            .game
            .clone();
        let live = party
            .commands
            .iter()
            .find(|c| c.game == game)
            .and_then(|c| c.mcp.clone());
        if let (Some(path), Some(_)) = (live, bridge) {
            let _ = ws.close(None).await;
            return Ok(Err(path));
        }
        daemon::send(
            &mut ws,
            ClientMessage::GameCommand {
                game: game.clone(),
                player_id: player,
                id: selection.id.clone(),
                text: request.text.clone(),
            },
        )
        .await
        .map_err(|_| "Host disconnected")?;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            match serde_json::from_str::<ServerMessage>(&text) {
                Ok(ServerMessage::Error { message }) => return Err(message),
                Ok(ServerMessage::CommandResult {
                    game: answered,
                    id,
                    ok,
                    message,
                }) if answered == game && id == selection.id => {
                    let _ = ws.close(None).await;
                    return if ok { Ok(Ok(message)) } else { Err(message) };
                }
                _ => {}
            }
        }
        Err("Host disconnected before the game answered".into())
    })
    .await
    .map_err(|_| "The game did not answer in time".to_string())??;
    // Ok(answer), or Err(token file) for live control.
    match (routed, bridge) {
        (Ok(answer), _) => Ok(answer),
        (Err(path), Some(bridge)) => {
            let left = remaining.saturating_sub(10);
            tokio::time::timeout(
                std::time::Duration::from_secs(left),
                super::live::run(
                    bridge,
                    &selection.id,
                    &path,
                    asker
                        .is_some_and(|a| gamenight_protocol::project::owned_by(&selection.game, a)),
                ),
            )
            .await
            .map_err(|_| "The assistant ran out of time".to_string())?
        }
        (Err(_), None) => unreachable!("live control needs the cloud bridge"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cloud::Seat, ServerState};
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_game_that_is_not_loaded_offers_its_known_settings_as_waiting() {
        let mut night = gamenight_core::GameNight::default();
        night.load_known_settings(vec![(
            GameId::new("later"),
            vec![serde_json::from_value(
                json!({"key":"items","label":"Items","kind":"toggle","default":true}),
            )
            .unwrap()],
        )]);
        let party = night.snapshot();
        assert!(controls_for(&party, None).is_none(), "nothing is playing");
        assert!(controls_for(&party, Some("unknown")).is_none());
        let later = controls_for(&party, Some("later")).unwrap();
        assert_eq!(later["waiting"], true);
        assert_eq!(later["instance"], SessionId::waiting().0.to_string());
        assert_eq!(later["settings"]["items"]["value"], true);
    }

    #[tokio::test]
    async fn plain_text_requests_reach_the_game_and_return_its_answer() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(gamenight_daemon::run_with_library(
            listener,
            vec![serde_json::from_value(json!({"id":"test","title":"Test"})).unwrap()],
        ));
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
            json!({"type":"declare_commands","description":"Ask for items","examples":["geef me 1 Bread"]})
                .to_string(),
        ))
        .await
        .unwrap();
        let (bridge, live_file, live_calls) =
            super::super::live::tests::fake_cloud_and_game().await;
        // The game answers every request with what it was asked. "go live"
        // makes it offer live-control tools from then on.
        let mcp = live_file.clone();
        let answering = tokio::spawn(async move {
            while let Some(Ok(Message::Text(text))) = game.next().await {
                if let Ok(ServerMessage::GameCommand { id, text, .. }) = serde_json::from_str(&text)
                {
                    if text == "go live" {
                        game.send(Message::Text(
                            json!({"type":"declare_commands","description":"Change the game","mcp":mcp})
                                .to_string(),
                        ))
                        .await
                        .unwrap();
                    }
                    let ok = text != "nonsense";
                    game.send(Message::Text(
                        json!({"type":"command_result","id":id,"ok":ok,"message":format!("heard {text}")})
                            .to_string(),
                    ))
                    .await
                    .unwrap();
                }
            }
        });
        let (mut overlay, _) = daemon::connect(&state).await.unwrap();
        overlay
            .send(Message::Text(
                json!({"type":"join_party","name":"Test","seat":0}).to_string(),
            ))
            .await
            .unwrap();
        let player = daemon::wait_for_new_player(&mut overlay, &Default::default())
            .await
            .unwrap();
        let party = daemon::party(&state).await.unwrap();
        assert_eq!(commands(&party).unwrap()["examples"][0], "geef me 1 Bread");
        let mut selection = Selection {
            edit: None,
            command: None,
            game_command: Some(GameCommand {
                text: "geef me 1 Bread".into(),
            }),
            start: false,
            id: "ask-1".into(),
            game: "test".into(),
            seat: Seat {
                index: 0,
                player: player.0.to_string(),
                revision: 0,
            },
            expires: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 60,
        };
        assert_eq!(
            run_command(&state, &selection, None, None).await.unwrap(),
            "heard geef me 1 Bread"
        );
        selection.id = "ask-2".into();
        selection.game_command = Some(GameCommand {
            text: "nonsense".into(),
        });
        assert_eq!(
            run_command(&state, &selection, None, None)
                .await
                .unwrap_err(),
            "heard nonsense"
        );
        selection.seat.index = 3;
        assert!(
            run_command(&state, &selection, None, None).await.is_err(),
            "wrong seat"
        );
        // A game with live control is changed through its own tools.
        selection.seat.index = 0;
        selection.id = "ask-3".into();
        selection.game_command = Some(GameCommand {
            text: "go live".into(),
        });
        run_command(&state, &selection, Some(&bridge), None)
            .await
            .unwrap();
        selection.id = "ask-4".into();
        selection.game_command = Some(GameCommand {
            text: "make it faster".into(),
        });
        assert_eq!(
            run_command(&state, &selection, Some(&bridge), None)
                .await
                .unwrap(),
            "Ik heb de snelheid verdubbeld."
        );
        assert_eq!(live_calls.lock().unwrap().len(), 1);
        answering.abort();
        server.abort();
    }

    #[tokio::test]
    async fn desktop_bridge_confirms_typed_changes_and_refuses_stale_identity() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(gamenight_daemon::run_with_library(
            listener,
            vec![serde_json::from_value(json!({"id":"test","title":"Test"})).unwrap()],
        ));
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
        game.send(Message::Text(json!({"type":"declare_settings","settings":[
            {"key":"items","label":"Items","kind":"toggle","default":true},
            {"key":"arena","label":"Arena","kind":"choice","options":["earth","moon"],"default":"earth"}
        ]}).to_string())).await.unwrap();
        let (mut overlay, _) = daemon::connect(&state).await.unwrap();
        overlay
            .send(Message::Text(
                json!({"type":"join_party","name":"Test","seat":0}).to_string(),
            ))
            .await
            .unwrap();
        let player = daemon::wait_for_new_player(&mut overlay, &Default::default())
            .await
            .unwrap();
        let party = daemon::party(&state).await.unwrap();
        let advertised = controls(&party).unwrap();
        assert_eq!(advertised["settings"]["items"]["kind"], "toggle");
        assert_eq!(
            advertised["settings"]["arena"]["options"],
            json!(["earth", "moon"])
        );
        let mut selection=Selection {
            edit:None,game_command:None,start:false,id:"batch".into(),game:"test".into(),
            seat:Seat {index:0,player:player.0.to_string(),revision:0},
            expires:std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()+60,
            command:Some(serde_json::from_value(json!({"action":"set","instance":advertised["instance"],
                "expected_revision":advertised["revision"],"values":{"items":false,"arena":"moon"}})).unwrap()),
        };
        apply(&state, &selection).await.unwrap();
        assert!(apply(&state, &selection).await.is_err(), "stale batch");
        selection.command.as_mut().unwrap().expected_revision += 1;
        selection
            .command
            .as_mut()
            .unwrap()
            .values
            .insert("arena".into(), SettingValue::Choice("invalid".into()));
        assert!(apply(&state, &selection).await.is_err(), "invalid choice");
        selection.command.as_mut().unwrap().action = SettingsAction::Undo;
        selection.command.as_mut().unwrap().values.clear();
        apply(&state, &selection).await.unwrap();
        selection.command.as_mut().unwrap().expected_revision += 1;
        state.lock().unwrap().link_revisions.insert(player, 1);
        assert!(apply(&state, &selection)
            .await
            .unwrap_err()
            .contains("link"));
        selection.seat.revision = 1;
        selection.expires = 0;
        assert!(apply(&state, &selection)
            .await
            .unwrap_err()
            .contains("expired"));
        server.abort();
    }
}
