//! Local party controls; only public playlist metadata crosses HTTP.
use crate::{daemon, SharedState};
use axum::{extract::State, http::StatusCode, Json};
use gamenight_protocol::{ClientMessage, GameId, PartySnapshot, PlaylistSnapshot};
use serde::{Deserialize, Serialize};

pub(crate) fn is_up_next(party: &PartySnapshot, game: &GameId) -> bool {
    party
        .warming
        .as_ref()
        .is_some_and(|entry| &entry.game == game)
        || party
            .warm_session
            .as_ref()
            .is_some_and(|session| &session.game == game)
}

pub(crate) async fn queue_next(
    ws: &mut daemon::DaemonWs,
    game: &GameId,
) -> Result<PartySnapshot, StatusCode> {
    let command = ClientMessage::QueueNext { game: game.clone() };
    daemon::update_playlist(ws, command, |party| is_up_next(party, game)).await
}

#[derive(Deserialize)]
pub(crate) struct MoveRequest {
    expected: PlaylistSnapshot,
    from: usize,
    #[serde(default)]
    to: Option<usize>,
    #[serde(default)]
    remove: bool,
}
#[derive(Debug, Serialize)]
pub(crate) struct View {
    playlist: PlaylistSnapshot,
    playing: Option<GameId>,
    next: Option<GameId>,
}
impl From<PartySnapshot> for View {
    fn from(party: PartySnapshot) -> Self {
        Self {
            playlist: party.playlist,
            playing: party.active_session.map(|s| s.game),
            next: party
                .warm_session
                .map(|s| s.game)
                .or_else(|| party.warming.map(|e| e.game)),
        }
    }
}
pub(crate) async fn get(State(state): State<SharedState>) -> Result<Json<View>, StatusCode> {
    Ok(Json(daemon::party(&state).await?.into()))
}

pub(crate) async fn move_entry(
    State(state): State<SharedState>,
    Json(request): Json<MoveRequest>,
) -> Result<Json<View>, StatusCode> {
    let addr = state.lock().unwrap().daemon_addr.clone();
    tokio::time::timeout(daemon::REPLY_TIMEOUT * 3, async {
        let (mut ws, party) = daemon::connect_at(&addr).await?;
        edit(&mut ws, party.playlist, request).await.map(Json)
    })
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
}

/// Local and cloud edits use the playlist on the same connection that
/// received the welcome. The daemon checks the expected version again.
pub(crate) async fn edit(
    ws: &mut daemon::DaemonWs,
    current: PlaylistSnapshot,
    request: MoveRequest,
) -> Result<View, StatusCode> {
    let MoveRequest {
        expected,
        from,
        to,
        remove,
    } = request;
    if current != expected {
        return Err(StatusCode::CONFLICT);
    }
    let mut target = current.entries;
    if from >= target.len() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let moved = target.remove(from);
    let command = match (remove, to) {
        (false, Some(to)) if to <= target.len() => {
            target.insert(to, moved);
            ClientMessage::MovePlaylistEntry { expected, from, to }
        }
        (true, None) => ClientMessage::RemovePlaylistEntry {
            expected,
            index: from,
        },
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    // Autoplay may top the queue up after the edit.
    daemon::update_playlist(ws, command, |party| {
        party.playlist.entries.starts_with(&target)
    })
    .await
    .map(View::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gamenight_protocol::{GameId, SessionId, SessionInfo, SessionPhase};

    #[test]
    fn ready_game_stays_up_next_after_warming_metadata_disappears() {
        let mut party = gamenight_core::GameNight::default().snapshot();
        party.warm_session = Some(SessionInfo {
            id: SessionId::new(),
            game: GameId::new("tank"),
            phase: SessionPhase::Ready,
            progress: None,
            progress_label: None,
            diagnostics: Default::default(),
        });
        assert!(party.warming.is_none());
        assert_eq!(View::from(party).next, Some(GameId::new("tank")));
    }
}
