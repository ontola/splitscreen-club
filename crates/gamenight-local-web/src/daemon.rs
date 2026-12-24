//! Overlay connections and bounded reads at the HTTP-to-daemon boundary.
use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use gamenight_protocol::{ClientMessage, PartySnapshot, PlayerId, Role, ServerMessage};
use std::{collections::HashSet, time::Duration};
use tokio_tungstenite::{tungstenite::Message, MaybeTlsStream, WebSocketStream};

pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) type DaemonWs = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Debug)]
pub(crate) enum DaemonError {
    Timeout,
    Unavailable,
    Disconnected,
}

impl From<DaemonError> for StatusCode {
    fn from(error: DaemonError) -> Self {
        match error {
            DaemonError::Timeout => Self::GATEWAY_TIMEOUT,
            DaemonError::Unavailable | DaemonError::Disconnected => Self::BAD_GATEWAY,
        }
    }
}

pub(crate) async fn send(ws: &mut DaemonWs, command: ClientMessage) -> Result<(), DaemonError> {
    ws.send(Message::Text(command.to_json()))
        .await
        .map_err(|_| DaemonError::Disconnected)
}

/// Start an overlay without consuming the welcome. The companion stream
/// processes it alongside later updates, and cloud sync needs its store agent.
pub(crate) async fn open_overlay(addr: &str) -> Result<DaemonWs, DaemonError> {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
        .await
        .map_err(|error| {
            tracing::debug!(%addr, %error, "could not connect to the daemon");
            DaemonError::Unavailable
        })?;
    send(
        &mut ws,
        ClientMessage::Hello {
            role: Role::Overlay,
            game: None,
            token: None,
            music_beat: false,
        },
    )
    .await?;
    Ok(ws)
}

/// Use inside the caller's overall deadline, which also bounds the handshake.
pub(crate) async fn connect_at(addr: &str) -> Result<(DaemonWs, PartySnapshot), DaemonError> {
    let mut ws = open_overlay(addr).await?;
    let party = read_welcome(&mut ws).await?;
    Ok((ws, party))
}

/// Commands that change the playlist must observe the requested change,
/// not just the first broadcast. The caller bounds the entire exchange.
pub(crate) async fn update_playlist(
    ws: &mut DaemonWs,
    command: ClientMessage,
    confirmed: impl Fn(&PartySnapshot) -> bool,
) -> Result<PartySnapshot, StatusCode> {
    send(ws, command).await?;
    while let Some(message) = ws.next().await {
        let Message::Text(text) = message.map_err(|_| StatusCode::BAD_GATEWAY)? else {
            continue;
        };
        match serde_json::from_str(&text).map_err(|_| StatusCode::BAD_GATEWAY)? {
            ServerMessage::PartyState { party } if confirmed(&party) => return Ok(party),
            ServerMessage::Error { .. } => return Err(StatusCode::CONFLICT),
            _ => {}
        }
    }
    Err(StatusCode::BAD_GATEWAY)
}

pub(crate) async fn read_matching<T>(
    ws: &mut DaemonWs,
    timeout: Duration,
    select: impl Fn(ServerMessage) -> Option<T>,
) -> Result<T, DaemonError> {
    tokio::time::timeout(timeout, async {
        while let Some(message) = ws.next().await {
            match message.map_err(|_| DaemonError::Disconnected)? {
                Message::Text(text) => {
                    if let Ok(message) = serde_json::from_str(&text) {
                        if let Some(value) = select(message) {
                            return Ok(value);
                        }
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        Err(DaemonError::Disconnected)
    })
    .await
    .map_err(|_| DaemonError::Timeout)?
}

pub(crate) async fn read_welcome(ws: &mut DaemonWs) -> Result<PartySnapshot, DaemonError> {
    read_welcome_with_agent(ws).await.map(|(party, _)| party)
}

/// The welcome, with the Atomic agent of the host's player store.
pub(crate) async fn read_welcome_with_agent(
    ws: &mut DaemonWs,
) -> Result<(PartySnapshot, Option<String>), DaemonError> {
    read_matching(ws, REPLY_TIMEOUT, |message| match message {
        ServerMessage::Welcome {
            party, store_agent, ..
        } => Some((party, store_agent)),
        _ => None,
    })
    .await
}

pub(crate) async fn wait_for_new_player(
    ws: &mut DaemonWs,
    existing: &HashSet<PlayerId>,
) -> Result<PlayerId, DaemonError> {
    read_matching(ws, REPLY_TIMEOUT, |message| match message {
        ServerMessage::PartyState { party } => party
            .players
            .iter()
            .find(|player| !existing.contains(&player.id))
            .map(|player| player.id),
        _ => None,
    })
    .await
}

/// Opens an overlay connection to the daemon and reads its welcome snapshot.
pub(crate) async fn connect(
    state: &crate::SharedState,
) -> Result<(DaemonWs, PartySnapshot), StatusCode> {
    let addr = state.lock().unwrap().daemon_addr.clone();
    tokio::time::timeout(REPLY_TIMEOUT * 2, connect_at(&addr))
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map_err(StatusCode::from)
}

/// The party as it is now.
pub(crate) async fn party(state: &crate::SharedState) -> Result<PartySnapshot, StatusCode> {
    let addr = state.lock().unwrap().daemon_addr.clone();
    tokio::time::timeout(REPLY_TIMEOUT * 2, async {
        let (mut ws, party) = connect_at(&addr).await?;
        let _ = ws.close(None).await;
        Ok(party)
    })
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
}

/// Waits until the daemon's party shows exactly these linked phones.
pub(crate) async fn wait_for_phones(
    ws: &mut DaemonWs,
    phones: &[PlayerId],
) -> Result<(), DaemonError> {
    read_matching(ws, REPLY_TIMEOUT, |message| match message {
        ServerMessage::PartyState { party } => (party.phones == phones).then_some(()),
        _ => None,
    })
    .await
}
