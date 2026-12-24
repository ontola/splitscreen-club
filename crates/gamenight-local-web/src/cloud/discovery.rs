//! Optional cloud discovery adapter. The local daemon remains the authority for
//! availability, installation and process control; cloud requests contain IDs only.
use super::Seat;
use crate::{daemon, playlist, SharedState};
use gamenight_protocol::{
    ClientMessage, GameId, GameMeta, InstallState, InstallStatus, PartySnapshot, SessionPhase,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Deserialize)]
pub(crate) struct Selection {
    #[serde(default)]
    pub command: Option<super::settings::Command>,
    #[serde(default)]
    pub edit: Option<Value>,
    /// A plain-text request for the running game (see `declare_commands`).
    #[serde(default)]
    pub game_command: Option<super::settings::GameCommand>,
    pub id: String,
    pub game: String,
    pub seat: Seat,
    pub expires: u64,
    /// Start the game right away instead of only making it the next one up.
    #[serde(default)]
    pub start: bool,
}

pub(crate) fn snapshot(party: &PartySnapshot, acknowledged: &Option<String>) -> Value {
    let mut snapshot = json!({
        "controls": super::settings::controls(party),
        "commands": super::settings::commands(party),
        "session": party.active_session,
        "playlist": party.playlist,
        "current": party.active_session.as_ref().or(party.warm_session.as_ref()).map(|s| &s.game),
        "next": party.warming.as_ref().map(|s| &s.game).or_else(|| party.warm_session.as_ref().map(|s| &s.game)),
        "acknowledged": acknowledged
    });
    snapshot["games"] = games(party, GameView::Cloud);
    snapshot
}

/// The cloud resolves titles from its catalog. LAN phones need the local
/// title, but never receive launch instructions, host paths or raw errors.
#[derive(Clone, Copy)]
pub(crate) enum GameView {
    Cloud,
    Phone,
}

/// One pick needs only its own library and install records, even in a room
/// with a large catalog or many declared settings.
pub(crate) fn is_selectable(party: &PartySnapshot, id: &str) -> bool {
    let install = party
        .installs
        .iter()
        .find(|i| i.game.0 == id)
        .filter(|i| !not_on_this_host(i));
    match party.library.iter().find(|game| game.id.0 == id) {
        Some(game) => can_play(party, game, install),
        None => install.is_some(),
    }
}

fn can_play(party: &PartySnapshot, game: &GameMeta, install: Option<&InstallStatus>) -> bool {
    game.fits_party(&party.playing_seats(), &party.phones)
        && (game.launch.is_some() || party.connected_games.contains(&game.id) || install.is_some())
}

/// Keep library order, followed by downloads that have no library entry yet.
/// The first install record wins, just as in an individual lookup.
pub(crate) fn games(party: &PartySnapshot, view: GameView) -> Value {
    let mut installs = HashMap::new();
    for install in &party.installs {
        installs.entry(&install.game).or_insert(install);
    }
    let mut games = Vec::with_capacity(party.library.len());
    let mut listed = HashSet::new();
    for game in &party.library {
        listed.insert(&game.id);
        let install = installs
            .get(&game.id)
            .copied()
            .filter(|i| !not_on_this_host(i));
        let selectable = can_play(party, game, install);
        let issue = party.game_issues.iter().find(|issue| issue.game == game.id);
        let mut state = if selectable {
            "available"
        } else {
            "unavailable"
        };
        let mut percent = None;
        if game.launch.is_none() && !party.connected_games.contains(&game.id) {
            if let Some(install) = install {
                state = install_state(install.state);
                percent = install.percent;
            }
        }
        if party.warming.as_ref().is_some_and(|s| s.game == game.id) && install.is_none() {
            state = "loading";
        }
        if let Some(session) = party.warm_session.as_ref().filter(|s| s.game == game.id) {
            state = if session.phase == SessionPhase::Ready {
                "ready"
            } else {
                "loading"
            };
            percent = session.progress;
        }
        if party
            .active_session
            .as_ref()
            .is_some_and(|s| s.game == game.id)
        {
            state = "playing";
        }
        if issue.is_some() {
            state = "stopped";
            percent = None;
        }
        let failure = install.and_then(install_failure);
        games.push(match view {
            GameView::Cloud => json!({"id":game.id, "selectable":selectable, "state":state, "percent":percent, "issue":issue, "failure":failure}),
            GameView::Phone => json!({"id":game.id, "title":game.title, "selectable":selectable, "state":state, "failure":failure}),
        });
    }
    for install in &party.installs {
        if !listed.insert(&install.game) {
            continue;
        }
        let selectable = !not_on_this_host(install);
        let (state, percent) = if selectable {
            (install_state(install.state), install.percent)
        } else {
            ("unavailable", None)
        };
        let failure = install_failure(install);
        games.push(match view {
            GameView::Cloud => json!({"id":install.game, "selectable":selectable, "state":state, "percent":percent, "failure":failure}),
            GameView::Phone => json!({"id":install.game, "title":install.title, "selectable":selectable, "state":state, "failure":failure}),
        });
    }
    Value::Array(games)
}

fn install_state(state: InstallState) -> &'static str {
    match state {
        InstallState::Queued => "queued",
        InstallState::Downloading => "downloading",
        InstallState::Verifying => "verifying",
        InstallState::Extracting => "extracting",
        InstallState::Installed => "installed",
        InstallState::Failed => "failed",
    }
}

fn install_failure(install: &InstallStatus) -> Option<&'static str> {
    (install.state == InstallState::Failed).then(|| failure_hint(install.label.as_deref()))
}

/// A paid game nobody seated owns (no download grant): not this host's to
/// install, which is neither a failure to retry nor a network problem.
fn not_on_this_host(install: &InstallStatus) -> bool {
    install.state == InstallState::Failed
        && install
            .label
            .as_deref()
            .is_some_and(|label| label.to_lowercase().contains("not eligible"))
}

fn failure_hint(label: Option<&str>) -> &'static str {
    let label = label.unwrap_or_default().to_lowercase();
    if label.contains("http 402") {
        "Someone at the table needs to buy this game first."
    } else if label.contains("not eligible") {
        "Someone at the table who owns this game needs to join before it can be installed."
    } else if label.contains("space")
        || label.contains("os error 112")
        || label.contains("os error 28")
    {
        "Free some disk space on the host, then retry."
    } else if label.contains("checksum") || label.contains("sha256") {
        "The download could not be verified. Retry to fetch a fresh copy."
    } else if label.contains("http") || label.contains("network") || label.contains("timed out") {
        "The download could not be reached. Check the host's connection, then retry."
    } else {
        "The game could not be installed. Retry the download."
    }
}

impl Selection {
    pub(super) fn remaining_seconds(&self) -> Result<u64, &'static str> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if self.expires <= now {
            return Err("Request expired");
        }
        Ok(self.expires - now)
    }
}

pub(crate) async fn apply(state: &SharedState, selection: &Selection) -> bool {
    if selection.remaining_seconds().is_err() {
        return false;
    }
    tokio::time::timeout(daemon::REPLY_TIMEOUT * 3, async {
        let Ok((mut ws, party, _)) = selection.seat.connect(state).await else {
            return false;
        };
        if let Some(edit) = &selection.edit {
            let Ok(request) = serde_json::from_value(edit.clone()) else {
                return false;
            };
            return playlist::edit(&mut ws, party.playlist, request)
                .await
                .is_ok();
        }
        select_next(ws, party, &selection.game, selection.start)
            .await
            .is_ok()
    })
    .await
    .unwrap_or(false)
}

/// The caller has verified the player on this connection and bounds the
/// exchange. Return the confirmed party so the phone can show the new queue.
pub(crate) async fn select_next(
    mut ws: daemon::DaemonWs,
    mut party: PartySnapshot,
    game: &str,
    start: bool,
) -> Result<PartySnapshot, axum::http::StatusCode> {
    if !is_selectable(&party, game) {
        return Err(axum::http::StatusCode::CONFLICT);
    }
    let id = GameId::new(game);
    let playing =
        |party: &PartySnapshot| party.active_session.as_ref().is_some_and(|s| s.game == id);
    if start && playing(&party) {
        return Ok(party);
    }
    // Retried deliveries after a lost response must not reorder the queue.
    let failed = party
        .installs
        .iter()
        .any(|i| i.game == id && i.state == InstallState::Failed);
    if failed || !playlist::is_up_next(&party, &id) {
        party = playlist::queue_next(&mut ws, &id).await?;
    }
    if start {
        // A progress broadcast buffered before Next is not a start receipt.
        party = daemon::update_playlist(&mut ws, ClientMessage::Next, |updated| {
            playing(updated) || (updated.start_pending && playlist::is_up_next(updated, &id))
        })
        .await?;
    }
    let _ = ws.close(None).await;
    Ok(party)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use gamenight_protocol::{PlaylistEntry, Role, ServerMessage};
    use tokio_tungstenite::tungstenite::Message;

    #[test]
    fn phone_and_cloud_agree_with_selection_and_list_each_download_once() {
        let mut party = gamenight_core::GameNight::default().snapshot();
        party
            .library
            .push(serde_json::from_value(json!({"id":"local","title":"Local"})).unwrap());
        for (id, title) in [
            ("incoming", "First"),
            ("local", "Other title"),
            ("incoming", "Duplicate"),
        ] {
            party.installs.push(
                serde_json::from_value(json!({
                    "game":id, "title":title, "state":"downloading", "percent":37
                }))
                .unwrap(),
            );
        }
        let phone = games(&party, GameView::Phone);
        let cloud = games(&party, GameView::Cloud);
        assert_eq!(
            phone,
            json!([
                {"id":"local","title":"Local","state":"downloading","failure":null,"selectable":true},
                {"id":"incoming","title":"First","state":"downloading","failure":null,"selectable":true}
            ])
        );
        assert_eq!(
            cloud,
            json!([
                {"id":"local","state":"downloading","failure":null,"selectable":true,"percent":37,"issue":null},
                {"id":"incoming","state":"downloading","failure":null,"selectable":true,"percent":37}
            ])
        );
        for entry in phone.as_array().unwrap() {
            assert_eq!(
                entry["selectable"],
                is_selectable(&party, entry["id"].as_str().unwrap())
            );
        }
        assert!(!is_selectable(&party, "unknown"));
    }

    #[tokio::test]
    async fn starting_waits_for_confirmation_on_the_selection_connection() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let mut party = gamenight_core::GameNight::default().snapshot();
            let game = GameId::new("local");
            party
                .library
                .push(serde_json::from_value(json!({"id":game, "title":"Local"})).unwrap());
            party.connected_games.push(game.clone());
            let hello = ws.next().await.unwrap().unwrap().into_text().unwrap();
            assert!(matches!(
                serde_json::from_str::<ClientMessage>(&hello).unwrap(),
                ClientMessage::Hello {
                    role: Role::Overlay,
                    ..
                }
            ));
            ws.send(Message::Text(json!({"type":"welcome","protocol_version":gamenight_protocol::PROTOCOL_VERSION,"party":party}).to_string())).await.unwrap();
            let queue = ws.next().await.unwrap().unwrap().into_text().unwrap();
            assert_eq!(
                queue,
                ClientMessage::QueueNext { game: game.clone() }.to_json()
            );
            party.warming = Some(PlaylistEntry {
                game,
                title: "Local".into(),
            });
            let update = ServerMessage::PartyState {
                party: party.clone(),
            }
            .to_json();
            ws.send(Message::Text(update.clone())).await.unwrap();
            let next = ws.next().await.unwrap().unwrap().into_text().unwrap();
            assert_eq!(next, ClientMessage::Next.to_json());
            ws.send(Message::Text(update)).await.unwrap();
            party.start_pending = true;
            ws.send(Message::Text(ServerMessage::PartyState { party }.to_json()))
                .await
                .unwrap();
        });
        tokio::time::timeout(daemon::REPLY_TIMEOUT * 2, async {
            let (ws, party) = daemon::connect_at(&addr).await.unwrap();
            let updated = select_next(ws, party, "local", true).await.unwrap();
            assert!(updated.start_pending);
            server.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[test]
    fn discovery_keeps_catalog_visible_but_requires_the_current_human_range() {
        let mut night = gamenight_core::GameNight::default();
        night.set_library(vec![
            serde_json::from_value(json!({"id":"duo","title":"Duo","min_players":2,"max_players":2,"launch":{"command":"test","args":[]}})).unwrap(),
            serde_json::from_value(json!({"id":"solo-ai","title":"Solo AI","min_players":1,"max_players":4,"launch":{"command":"test","args":[]}})).unwrap(),
        ]);
        for count in 1..=3 {
            night.handle(gamenight_core::Command::JoinParty {
                name: format!("Player {count}"),
                seat: None,
                color: None,
                avatar: None,
                library: vec![],
            });
            let view = snapshot(&night.snapshot(), &None);
            assert_eq!(
                view["games"].as_array().unwrap().len(),
                2,
                "browsing never hides titles"
            );
            assert_eq!(view["games"][0]["selectable"], count == 2);
            assert_eq!(is_selectable(&night.snapshot(), "duo"), count == 2);
            assert_eq!(view["games"][1]["selectable"], true);
        }
        for player in night.snapshot().players.iter().skip(1) {
            night.handle(gamenight_core::Command::LeaveParty {
                player_id: player.id,
            });
        }
        night.handle(gamenight_core::Command::AssignSeat {
            seat: 1,
            occupant: gamenight_protocol::SeatOccupant::Ai,
        });
        assert_eq!(
            snapshot(&night.snapshot(), &None)["games"][0]["selectable"],
            false,
            "AI does not satisfy a human minimum after people leave"
        );
    }

    #[test]
    fn failed_installs_are_retryable_and_do_not_expose_host_paths() {
        let mut party = gamenight_core::GameNight::default().snapshot();
        party.installs.push(serde_json::from_value(json!({"game":"broken","title":"Broken","state":"failed","label":"HTTP error downloading https://secret.example/private?token=x"})).unwrap());
        let view = snapshot(&party, &None);
        assert_eq!(view["games"][0]["selectable"], true);
        assert_eq!(view["games"][0]["state"], "failed");
        assert!(!view.to_string().contains("secret"));
        assert!(view["games"][0]["failure"]
            .as_str()
            .unwrap()
            .contains("connection"));
    }
    #[test]
    fn paid_games_without_a_grant_are_unavailable_not_broken() {
        let mut party = gamenight_core::GameNight::default().snapshot();
        party.installs.push(serde_json::from_value(json!({"game":"paid","title":"Paid","state":"failed","label":"not eligible for background install (paid with no grant from a seated owner, or no direct download for this platform)"})).unwrap());
        party.installs.push(serde_json::from_value(json!({"game":"refused","title":"Refused","state":"failed","label":"download failed: HTTP 402 Payment Required fetching https://cdn.example/refused.zip"})).unwrap());
        let view = snapshot(&party, &None);
        assert_eq!(view["games"][0]["state"], "unavailable");
        assert!(!is_selectable(&party, "paid"));
        assert!(is_selectable(&party, "refused"));
        assert_eq!(view["games"][0]["selectable"], false);
        assert!(!view["games"][0]["failure"]
            .as_str()
            .unwrap()
            .contains("connection"));
        assert_eq!(view["games"][1]["state"], "failed");
        assert_eq!(
            view["games"][1]["failure"],
            "Someone at the table needs to buy this game first."
        );
        assert!(!view.to_string().contains("cdn.example"));
    }

    #[test]
    fn discovery_never_exports_launch_instructions() {
        let mut party = gamenight_core::GameNight::default().snapshot();
        party.library.push(serde_json::from_value(json!({"id":"local","title":"Local","launch":{"command":"/private/game","args":[],"env":{"SECRET":"private"}}})).unwrap());
        party.library[0].min_players = Some(2);
        let view = snapshot(&party, &None);
        assert_eq!(view["games"][0]["selectable"], true);
        assert!(!view.to_string().contains("private"));
        party.installs.push(
            serde_json::from_value(
                json!({"game":"incoming","title":"Incoming","state":"downloading","percent":37}),
            )
            .unwrap(),
        );
        assert_eq!(snapshot(&party, &None)["games"][1]["percent"], 37);
        party
            .library
            .push(serde_json::from_value(json!({"id":"incoming","title":"Incoming"})).unwrap());
        let view = snapshot(&party, &None);
        assert_eq!(view["games"][1]["state"], "downloading");
        assert_eq!(view["games"][1]["selectable"], true);
    }

    #[tokio::test]
    async fn selection_reaches_the_real_daemon_and_rechecks_the_seat() {
        use crate::ServerState;
        use std::sync::{Arc, Mutex};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(gamenight_daemon::run_with_library(
            listener,
            vec![serde_json::from_value(
                json!({"id":"target","title":"Target","min_players":2,"max_players":4}),
            )
            .unwrap()],
        ));
        let state = Arc::new(Mutex::new(ServerState::new(addr.clone())));
        let (mut game, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        game.send(Message::Text(
            ClientMessage::Hello {
                role: Role::Game,
                game: Some(GameId::new("target")),
                token: None,
                music_beat: false,
            }
            .to_json(),
        ))
        .await
        .unwrap();
        daemon::read_welcome(&mut game).await.unwrap();
        let (mut overlay, _) = daemon::connect(&state).await.unwrap();
        overlay
            .send(Message::Text(
                ClientMessage::JoinParty {
                    name: "Player".into(),
                    seat: Some(0),
                    color: None,
                    avatar: None,
                    library: vec![],
                }
                .to_json(),
            ))
            .await
            .unwrap();
        let player = daemon::wait_for_new_player(&mut overlay, &std::collections::HashSet::new())
            .await
            .unwrap();
        let mut selection = Selection {
            edit: None,
            game_command: None,
            start: false,
            command: None,
            id: uuid::Uuid::new_v4().to_string(),
            game: "target".into(),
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
        assert!(
            !apply(&state, &selection).await,
            "one human cannot select a two-human game"
        );
        overlay
            .send(Message::Text(
                ClientMessage::JoinParty {
                    name: "Second player".into(),
                    seat: Some(1),
                    color: None,
                    avatar: None,
                    library: vec![],
                }
                .to_json(),
            ))
            .await
            .unwrap();
        daemon::wait_for_new_player(&mut overlay, &std::collections::HashSet::from([player]))
            .await
            .unwrap();
        assert!(apply(&state, &selection).await);
        // A repeated delivery observes the existing warm target; no restart.
        assert!(apply(&state, &selection).await);
        // A player's own pick, so removing it changes the playlist even
        // though autoplay puts the shelf's only game straight back.
        overlay
            .send(Message::Text(
                ClientMessage::QueueGame {
                    game: GameId::new("target"),
                    first: false,
                }
                .to_json(),
            ))
            .await
            .unwrap();
        let view = loop {
            let axum::Json(view) = crate::playlist::get(axum::extract::State(state.clone()))
                .await
                .unwrap();
            let view = serde_json::to_value(view).unwrap();
            if view["playlist"]["queued"] == 1 {
                break view;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };
        selection.edit = Some(json!({"expected":view["playlist"],"from":0,"remove":true}));
        assert!(apply(&state, &selection).await);
        // A stale retry must not remove a different entry.
        assert!(!apply(&state, &selection).await);
        selection.edit = None;
        state.lock().unwrap().link_revisions.insert(player, 1);
        assert!(!apply(&state, &selection).await);
        selection.seat.revision = 1;
        selection.game = "not-on-host".into();
        assert!(!apply(&state, &selection).await);
        selection.game = "target".into();
        selection.expires = 0;
        assert!(!apply(&state, &selection).await);
        server.abort();
    }
}
