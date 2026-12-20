//! Joining, claiming and unlinking a studio profile. LAN and cloud pickups
//! use the same checks as a browser claim and wait for the same confirmation.
use crate::{daemon, SharedState};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use gamenight_protocol::{ClientMessage, PartySnapshot, PlayerId};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::time::timeout;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub username: String,
    #[serde(default = "default_skin_color")]
    pub skin_color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_color: Option<String>,
    /// Serialized artwork decoded by [`gamenight_protocol::Avatar`].
    pub avatar: String,
}

/// The stable identity behind a studio profile id, from which games get a
/// per-game `profile_key`: the account for a cloud profile, so it is the same
/// on every host, otherwise the local profile. Room guests have none.
fn profile_identity(id: &str) -> Option<String> {
    if id.starts_with("cloud_guest") || id.is_empty() {
        None
    } else if let Some(account) = id.strip_prefix("cloud_") {
        Some(format!("account:{account}"))
    } else {
        Some(format!("local:{id}"))
    }
}

fn default_skin_color() -> String {
    "#f5e9be".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinSessionRequest {
    #[serde(default)]
    pub link_revision: u64,
    /// The player to apply this profile to, instead of adding a new one.
    ///
    /// Comes from the `?claim=<player_id>` on the QR floating above a
    /// character's head in the lobby: that body already exists and is
    /// already driven by someone's controller, so joining again would strand
    /// a second, bodiless party member (a controller-less player never
    /// spawns — see the lobby's `match_plugin_for_seats`). Claiming renames and
    /// recolors the character you walked up to instead.
    #[serde(default)]
    pub claim: Option<PlayerId>,
    /// The seat to apply this profile to, resolved to its occupant at the
    /// moment of the claim.
    ///
    /// Preferred over `claim`: seat indices are stable, whereas player ids
    /// are cleared whenever the lobby process restarts. A QR printed minutes
    /// ago still points at the right chair, where an id-bearing one would
    /// have quietly aimed at a deleted player.
    #[serde(default)]
    pub seat: Option<u8>,
}

pub(crate) async fn get(
    Path(id): Path<String>,
    State(state): State<SharedState>,
) -> Result<Json<Profile>, StatusCode> {
    let state = state.lock().unwrap();
    state
        .profiles
        .get(&id)
        .cloned()
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

pub(crate) async fn save(
    State(state): State<SharedState>,
    Json(profile): Json<Profile>,
) -> Result<Json<Profile>, StatusCode> {
    let mut state = state.lock().unwrap();
    if state.memory.profiles.contains_key(&profile.id) {
        state
            .memory
            .set(&profile, true)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    state.profiles.insert(profile.id.clone(), profile.clone());
    Ok(Json(profile))
}

fn seat_of(party: &PartySnapshot, player: PlayerId) -> Option<u8> {
    party
        .seats
        .iter()
        .find(|seat| seat.occupant.player_id() == Some(player))
        .map(|seat| seat.index)
}

pub(crate) async fn session(
    Path(id): Path<String>,
    State(state): State<SharedState>,
) -> Result<Json<Value>, StatusCode> {
    let party = daemon::party(&state).await?;
    let title = |game: &gamenight_protocol::GameId| {
        party
            .library
            .iter()
            .find(|meta| &meta.id == game)
            .map(|meta| meta.title.clone())
            .unwrap_or_else(|| game.0.clone())
    };
    let current = party.active_session.as_ref().map(|session| {
        json!({
            "game": session.game, "title": title(&session.game), "phase": session.phase
        })
    });
    let next = party
        .warm_session
        .as_ref()
        .map(|session| title(&session.game))
        .or_else(|| party.warming.as_ref().map(|entry| entry.title.clone()));
    let local = state.lock().unwrap();
    let player = local
        .bindings
        .get(&id)
        .and_then(|bound| party.players.iter().find(|p| p.id == *bound));
    Ok(Json(json!({
        "linked": player.is_some(),
        "player_id": player.map(|p| p.id),
        "link_revision": player.and_then(|p| local.link_revisions.get(&p.id)).copied().unwrap_or(0),
        "waiting": local.local_room.waiting(&id),
        "remembered": local.memory.profiles.contains_key(&id),
        "main_player": local.memory.main_profile.as_ref() == Some(&id),
        "player_name": player.map(|p| &p.name),
        "seat": player.and_then(|p| seat_of(&party, p.id)),
        "players": party.players.len(),
        "current": current,
        "next": next
    })))
}

pub(crate) async fn unlink(
    Path(id): Path<PlayerId>,
    State(state): State<SharedState>,
) -> StatusCode {
    let addr = {
        let mut local = state.lock().unwrap();
        tracing::info!("player {id:?} unlinked by its phone (Leave): it gets a guest name");
        local.bindings.retain(|_, player| *player != id);
        *local.link_revisions.entry(id).or_default() += 1;
        local.daemon_addr.clone()
    };
    if anonymize_player(&addr, id).await {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::BAD_GATEWAY
    }
}

const GUEST_NAMES: [&str; 8] = [
    "Rocket", "Panda", "Pickle", "Tiger", "Comet", "Disco", "Pixel", "Mango",
];

/// A guest name for a player whose profile left: one nobody else at the table
/// has (Joep, 20 December: two players were both "Disco"), and not the
/// player's own old name, starting at `start` in the list. With every name
/// taken, a number tells them apart.
fn guest_name(taken: &[&str], own: &str, start: usize) -> String {
    let free = |n: &str| !taken.contains(&n) && n != own;
    if let Some(name) = (0..GUEST_NAMES.len())
        .map(|k| GUEST_NAMES[(start + k) % GUEST_NAMES.len()])
        .find(|n| free(n))
    {
        return name.to_string();
    }
    let base = GUEST_NAMES[start % GUEST_NAMES.len()];
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|n| free(n))
        .expect("a free number")
}

#[cfg(test)]
mod guest_tests {
    use super::*;

    #[test]
    fn guest_names_are_unique_at_the_table() {
        assert_eq!(guest_name(&["Disco"], "Joep", 5), "Pixel");
        assert_eq!(
            guest_name(&[], "Panda", 1),
            "Pickle",
            "never the player's own old name"
        );
        let all: Vec<&str> = GUEST_NAMES.to_vec();
        assert_eq!(guest_name(&all, "Joep", 5), "Disco 2");
        for start in 0..16 {
            let mut table: Vec<String> = vec!["Panda".into(), "Pixel".into(), "Disco".into()];
            let name = guest_name(
                &table.iter().map(String::as_str).collect::<Vec<_>>(),
                "Maarten",
                start,
            );
            assert!(!table.contains(&name));
            table.push(name);
        }
    }
}

pub(crate) async fn anonymize_player(addr: &str, player_id: PlayerId) -> bool {
    let deadline = daemon::REPLY_TIMEOUT * 2;
    let result = timeout(deadline, async {
        let (mut ws, party) = daemon::connect_at(addr).await.ok()?;
        let player = party.players.iter().find(|p| p.id == player_id)?;
        let taken: Vec<&str> = party
            .players
            .iter()
            .filter(|p| p.id != player_id)
            .map(|p| p.name.as_str())
            .collect();
        let name = guest_name(
            &taken,
            &player.name,
            uuid::Uuid::new_v4().as_bytes()[0] as usize,
        );
        tracing::info!(
            "player {player_id:?} was {:?}, now guest {name:?}",
            player.name
        );
        let skin_color = default_skin_color();
        daemon::send(
            &mut ws,
            ClientMessage::SetPlayerProfile {
                player_id,
                profile: None,
            },
        )
        .await
        .ok()?;
        let guest = Appearance {
            name: &name,
            avatar: "",
            skin_color: &skin_color,
        };
        guest
            .update_name_and_avatar(&mut ws, player_id)
            .await
            .ok()?;
        guest
            .set_skin_and_confirm(&mut ws, player_id, deadline)
            .await
            .ok()?;
        let _ = ws.close(None).await;
        Some(())
    })
    .await;
    matches!(result, Ok(Some(())))
}

#[derive(Serialize)]
pub(crate) struct LinkedPlayer {
    player: String,
    player_id: PlayerId,
    claimed: Option<PlayerId>,
    seat: Option<u8>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum JoinOutcome {
    Joined(LinkedPlayer),
    Claimed(LinkedPlayer),
    NoSuchSeat {
        seat: u8,
        message: &'static str,
    },
    Unlinked {
        message: &'static str,
    },
    AlreadySignedIn {
        player_id: PlayerId,
        seat: Option<u8>,
        message: &'static str,
    },
}

pub(crate) async fn join(
    Path(id): Path<String>,
    State(state): State<SharedState>,
    Json(request): Json<JoinSessionRequest>,
) -> Result<Json<JoinOutcome>, StatusCode> {
    join_session(&state, &id, request).await.map(Json)
}

/// A pickup must claim the specified player. The browser also receives
/// non-error outcomes (e.g. a stale link) that require another scan.
pub(crate) async fn claim(
    state: &SharedState,
    profile: &str,
    player: PlayerId,
    link_revision: u64,
) -> Result<(), StatusCode> {
    let request = JoinSessionRequest {
        claim: Some(player),
        seat: None,
        link_revision,
    };
    match join_session(state, profile, request).await? {
        JoinOutcome::Claimed(_) => Ok(()),
        _ => Err(StatusCode::CONFLICT),
    }
}

async fn join_session(
    state: &SharedState,
    id: &str,
    request: JoinSessionRequest,
) -> Result<JoinOutcome, StatusCode> {
    // Limit the full exchange, including writes and closing the socket.
    timeout(daemon::REPLY_TIMEOUT * 3, join_or_claim(state, id, request))
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
}

async fn join_or_claim(
    state: &SharedState,
    id: &str,
    request: JoinSessionRequest,
) -> Result<JoinOutcome, StatusCode> {
    let (profile, addr) = {
        let local = state.lock().unwrap();
        let profile = local
            .profiles
            .get(id)
            .cloned()
            .ok_or(StatusCode::NOT_FOUND)?;
        (profile, local.daemon_addr.clone())
    };
    let mut ws = timeout(daemon::REPLY_TIMEOUT, daemon::open_overlay(&addr))
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)??;
    let party = daemon::read_welcome(&mut ws).await?;

    // A seat from the QR code takes priority, even when it is now empty.
    let target = match request.seat {
        Some(seat) => {
            let Some(occupant) = party
                .seats
                .iter()
                .find(|s| s.index == seat)
                .and_then(|s| s.occupant.player_id())
            else {
                tracing::warn!(seat, "claim for a seat nobody is sitting in");
                return Ok(JoinOutcome::NoSuchSeat {
                    seat,
                    message: "Nobody is on that seat any more — stand on the pad and scan again.",
                });
            };
            Some(occupant)
        }
        None => request.claim,
    };
    let appearance = Appearance {
        name: &profile.username,
        avatar: &profile.avatar,
        skin_color: &profile.skin_color,
    };
    let player_id = if let Some(player_id) = target {
        if !party.players.iter().any(|p| p.id == player_id) {
            return Err(StatusCode::NOT_FOUND);
        }
        {
            let local = state.lock().unwrap();
            let revision = local.link_revisions.get(&player_id).copied().unwrap_or(0);
            if request.link_revision != revision {
                return Ok(JoinOutcome::Unlinked {
                    message: "This controller was unlinked. Scan its new QR code to sign in again.",
                });
            }
            // Autosaves can reclaim this player. A stale binding to someone
            // who left the party must not prevent a new claim.
            if let Some(&held) = local.bindings.get(id) {
                if held != player_id && party.players.iter().any(|p| p.id == held) {
                    tracing::info!(profile = %id, ?held, ?player_id, "refusing a second seat for one profile");
                    return Ok(JoinOutcome::AlreadySignedIn {
                        player_id: held,
                        seat: seat_of(&party, held),
                        message: "You're already signed in on another character. Leave that one first, or use a different phone.",
                    });
                }
            }
        }
        if let Some(color) = profile.preferred_color.clone() {
            daemon::send(&mut ws, ClientMessage::SetPlayerColor { player_id, color }).await?;
        }
        appearance
            .update_name_and_avatar(&mut ws, player_id)
            .await?;
        player_id
    } else {
        let existing = party.players.iter().map(|p| p.id).collect();
        daemon::send(
            &mut ws,
            ClientMessage::JoinParty {
                name: profile.username.clone(),
                seat: None,
                color: profile.preferred_color.clone(),
                avatar: Some(profile.avatar.clone()),
                library: Vec::new(),
            },
        )
        .await?;
        daemon::wait_for_new_player(&mut ws, &existing).await?
    };

    if let Some(identity) = profile_identity(id) {
        daemon::send(
            &mut ws,
            ClientMessage::SetPlayerProfile {
                player_id,
                profile: Some(identity),
            },
        )
        .await?;
    }
    appearance
        .set_skin_and_confirm(&mut ws, player_id, daemon::REPLY_TIMEOUT)
        .await?;
    {
        let mut local = state.lock().unwrap();
        local.bindings.insert(id.to_owned(), player_id);
        if local.cloud.is_none() {
            local
                .memory
                .linked(&profile, None)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            local.local_room.main_profile = local.memory.main_profile.clone();
        }
    }
    let _ = ws.close(None).await;
    let linked = LinkedPlayer {
        player: profile.username,
        player_id,
        claimed: target,
        seat: request.seat,
    };
    Ok(if target.is_some() {
        JoinOutcome::Claimed(linked)
    } else {
        JoinOutcome::Joined(linked)
    })
}

/// Profile fields visible on the character, including an unlinked guest.
struct Appearance<'a> {
    name: &'a str,
    avatar: &'a str,
    skin_color: &'a str,
}

impl Appearance<'_> {
    async fn update_name_and_avatar(
        &self,
        ws: &mut daemon::DaemonWs,
        player_id: PlayerId,
    ) -> Result<(), daemon::DaemonError> {
        daemon::send(
            ws,
            ClientMessage::RenamePlayer {
                player_id,
                name: self.name.to_owned(),
            },
        )
        .await?;
        daemon::send(
            ws,
            ClientMessage::SetPlayerAvatar {
                player_id,
                avatar: self.avatar.to_owned(),
            },
        )
        .await
    }

    /// A flush only confirms that we wrote to the socket. Wait until one
    /// snapshot shows all three fields together before recording the link.
    async fn set_skin_and_confirm(
        &self,
        ws: &mut daemon::DaemonWs,
        player_id: PlayerId,
        deadline: std::time::Duration,
    ) -> Result<(), daemon::DaemonError> {
        daemon::send(
            ws,
            ClientMessage::SetPlayerSkinColor {
                player_id,
                skin_color: self.skin_color.to_owned(),
            },
        )
        .await?;
        daemon::read_matching(ws, deadline, |message| match message {
            gamenight_protocol::ServerMessage::PartyState { party } => party
                .players
                .iter()
                .any(|player| {
                    player.id == player_id
                        && player.name == self.name
                        && player.avatar.as_deref().unwrap_or_default() == self.avatar
                        && player.skin_color.as_deref() == Some(self.skin_color)
                })
                .then_some(()),
            _ => None,
        })
        .await
    }
}
