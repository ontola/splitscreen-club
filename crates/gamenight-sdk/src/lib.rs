//! GameNight SDK for games written in Rust.
//!
//! The integration contract is deliberately tiny — the goal is a working
//! integration in under an hour:
//!
//! 1. [`GameNight::connect`] with your game id.
//! 2. Loop on [`GameNight::next_event`].
//! 3. On [`GameEvent::Prepare`]: load assets, map the given seats, then call
//!    [`GameNight::ready`]. Do **not** show anything yet.
//! 4. On [`GameEvent::ControllerFrame`]: match host controller tokens to seats.
//!    Never infer ownership from your engine's device order.
//! 5. On [`GameEvent::Start`]: you are live — start the match instantly.
//! 6. When the match ends, call [`GameNight::finished`] and keep rendering
//!    until [`GameEvent::Dispose`], then tear the session down.
//!
//! Everything else (party membership, playlists, voting, transitions) is the
//! daemon's problem, not yours.
//!
//! ```no_run
//! # use gamenight_sdk::{GameNight, GameEvent};
//! # async fn run() -> Result<(), gamenight_sdk::SdkError> {
//! let mut gn = GameNight::connect("my-game", None).await?;
//! while let Some(event) = gn.next_event().await? {
//!     match event {
//!         GameEvent::Prepare { session, seats, .. } => {
//!             // load level, bind inputs to `seats`...
//!             gn.ready(session).await?;
//!         }
//!         GameEvent::Start { .. } => { /* go! */ }
//!         GameEvent::Dispose { .. } => break,
//!         _ => {}
//!     }
//! }
//! # Ok(()) }
//! ```

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tracing::debug;

use gamenight_protocol::{
    ClientMessage, ControllerState, GameId, MusicBeat, PartySnapshot, Player, Role, Seat,
    ServerMessage, SessionId, SettingSpec, SettingValue, DEFAULT_ADDR, ENV_ADDR, ENV_GAMENIGHT,
    ENV_GAME_ID, ENV_TOKEN, PROTOCOL_VERSION,
};

#[derive(Debug, thiserror::Error)]
pub enum SdkError {
    #[error("websocket error: {0}")]
    WebSocket(Box<tokio_tungstenite::tungstenite::Error>),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("daemon rejected: {0}")]
    Rejected(String),
}

impl From<tokio_tungstenite::tungstenite::Error> for SdkError {
    fn from(e: tokio_tungstenite::tungstenite::Error) -> Self {
        SdkError::WebSocket(Box::new(e))
    }
}

/// Session, party and input events in the order a game receives them.
#[derive(Debug, Clone, PartialEq)]
pub enum GameEvent {
    /// The resident lobby's latest physical input, keyed by the opaque
    /// controller tokens in `Seat::controller`. An empty list releases every
    /// device. Do not match these IDs to an engine's joystick order.
    ControllerFrame {
        controllers: Vec<ControllerState>,
    },
    /// Apply live presence and (when opted in) roster changes without restarting.
    PartyUpdated {
        session: SessionId,
        seats: Vec<Seat>,
        players: Vec<Player>,
        presence: Vec<gamenight_protocol::PlayerPresence>,
    },
    /// The same players changed name, colour, face or `profile_key` (a
    /// profile picked up in the lobby). Update them in the running match;
    /// never restart over it.
    PlayersUpdated {
        session: SessionId,
        players: Vec<Player>,
    },

    /// Warm up: load everything for these seats, then call [`GameNight::ready`].
    Prepare {
        session: SessionId,
        seats: Vec<Seat>,
        players: Vec<Player>,
    },
    /// The transition landed on you. Start the match *now*.
    Start {
        session: SessionId,
    },
    Pause {
        session: SessionId,
    },
    Resume {
        session: SessionId,
    },
    /// Tear the session down. A new `Prepare` may follow on the same connection.
    Dispose {
        session: SessionId,
    },
    /// The party changed one of the settings you declared with
    /// [`GameNight::declare_settings`]. Apply it live when safe, or at the next
    /// round boundary. State that timing in the setting label.
    SettingChanged {
        key: String,
        value: SettingValue,
    },
    /// One player's own values for your `player`-scoped settings (defaults
    /// merged in), keyed by setting. Sent after `declare_settings`, with every
    /// `Prepare`/`PartyUpdated`, and whenever that player changes one.
    PlayerSettings {
        player_id: gamenight_protocol::PlayerId,
        values: std::collections::BTreeMap<String, SettingValue>,
    },
    /// One player's saved progress, as you last stored it with
    /// [`GameNight::save_player_data`]. Sent with every `Prepare`,
    /// `PartyUpdated` and `PlayersUpdated` for players that have any, and
    /// after each accepted save. No event means nothing saved yet.
    PlayerData {
        player_id: gamenight_protocol::PlayerId,
        data: serde_json::Value,
        revision: u64,
    },
    /// The whole party changed (host music, playlist, overlay...). Only sent
    /// after [`GameNight::emit_party_state`]. The SDK always keeps
    /// [`GameNight::party`] current; engine adapters use this
    /// to refresh their own copy, for example to follow
    /// [`PartySnapshot::now_playing`].
    PartyState {
        party: Box<PartySnapshot>,
    },
    /// The beat of the host's music changed ([`GameNight::music_beat`] keeps
    /// it): dance, pulse and spawn to it. None: no music, or no steady beat.
    MusicBeat {
        beat: Option<MusicBeat>,
    },
    /// Only ever sent to the process registered as the persistent lobby
    /// (`GAMENIGHT_GAME_ID` matching what the daemon was told via
    /// `set_lobby_game`) — `active: false` the moment some other game
    /// actually starts, so the lobby can mute itself and step out of the
    /// way; `true` once the party's back with nothing else running.
    LobbyFocus {
        active: bool,
    },
    /// A player's phone screen (see [`GameNight::declare_companion`]) sent
    /// `data`. Answer with [`GameNight::companion_message`].
    CompanionMessage {
        player_id: gamenight_protocol::PlayerId,
        data: serde_json::Value,
    },
    /// A player's phone screen opened or closed. Send that player their
    /// current view when `connected` is true.
    CompanionPresence {
        player_id: gamenight_protocol::PlayerId,
        connected: bool,
    },
    /// A player pressed one of your actions on their phone (see
    /// [`GameNight::declare_actions`]), such as "New round".
    ActionTriggered {
        key: String,
        player_id: gamenight_protocol::PlayerId,
    },
    /// A player asked for something in plain text (see
    /// [`GameNight::declare_commands`]). Answer with [`GameNight::command_result`].
    GameCommand {
        player_id: gamenight_protocol::PlayerId,
        id: String,
        text: String,
    },
}

/// A live connection from a game process to the GameNight daemon.
pub struct GameNight {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    party: PartySnapshot,
    party_events: bool,
    beat: Option<MusicBeat>,
}

impl GameNight {
    /// Was this process launched by a GameNight daemon? When true,
    /// [`GameNight::connect_from_env`] has everything it needs.
    pub fn launched_by_daemon() -> bool {
        std::env::var(ENV_GAMENIGHT).is_ok_and(|v| v == "1")
    }

    /// Connect using the environment the daemon set at launch
    /// (`GAMENIGHT_ADDR`, `GAMENIGHT_GAME_ID`, `GAMENIGHT_TOKEN`). This is
    /// what a game calls at startup when [`Self::launched_by_daemon`]; the
    /// same binary runs standalone otherwise.
    pub async fn connect_from_env() -> Result<Self, SdkError> {
        let game_id = std::env::var(ENV_GAME_ID)
            .map_err(|_| SdkError::Protocol(format!("{ENV_GAME_ID} is not set")))?;
        Self::connect(game_id, None).await
    }

    /// Connect and register as the process serving `game_id`.
    /// `addr` falls back to `GAMENIGHT_ADDR`, then the standard local
    /// address. The launch token, if present in the environment, is included
    /// automatically.
    pub async fn connect(game_id: impl Into<String>, addr: Option<&str>) -> Result<Self, SdkError> {
        let env_addr = std::env::var(ENV_ADDR).ok();
        let url = format!(
            "ws://{}",
            addr.or(env_addr.as_deref()).unwrap_or(DEFAULT_ADDR)
        );
        let (mut ws, _) = tokio_tungstenite::connect_async_with_config(&url, None, true).await?;
        let hello = ClientMessage::Hello {
            role: Role::Game,
            game: Some(GameId::new(game_id)),
            token: std::env::var(ENV_TOKEN).ok(),
            music_beat: true,
        };
        ws.send(Message::Text(hello.to_json())).await?;

        // The daemon answers hello with welcome (or an error).
        let party = loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => match parse_server(&text)? {
                    ServerMessage::Welcome {
                        protocol_version,
                        party,
                        ..
                    } => {
                        if protocol_version != PROTOCOL_VERSION {
                            return Err(SdkError::Protocol(format!(
                                "daemon speaks protocol v{protocol_version}, sdk speaks v{PROTOCOL_VERSION}"
                            )));
                        }
                        break party;
                    }
                    ServerMessage::Error { message } => return Err(SdkError::Rejected(message)),
                    other => {
                        debug!(?other, "ignoring pre-welcome message");
                    }
                },
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(e.into()),
                None => return Err(SdkError::Protocol("connection closed during hello".into())),
            }
        };
        Ok(Self {
            ws,
            party,
            party_events: false,
            beat: None,
        })
    }

    /// Also return [`GameEvent::PartyState`] from [`Self::next_event`] whenever
    /// the whole party snapshot changes. Off by default.
    pub fn emit_party_state(&mut self, on: bool) {
        self.party_events = on;
    }

    /// The party as of the last message from the daemon.
    pub fn party(&self) -> &PartySnapshot {
        &self.party
    }

    /// The beat of the host's music as last heard, with
    /// [`MusicBeat::beats_now`] to count along. None: play as if there were no music.
    pub fn music_beat(&self) -> Option<MusicBeat> {
        self.beat
    }

    /// Wait for the next game event, including host controller frames.
    /// `Ok(None)` means the daemon went away.
    pub async fn next_event(&mut self) -> Result<Option<GameEvent>, SdkError> {
        loop {
            match self.ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    let message = match parse_server(&text) {
                        Err(SdkError::Protocol(e)) if e.contains(NEWER) => {
                            debug!("skipped a message of a newer host: {e}");
                            continue;
                        }
                        message => message?,
                    };
                    let event = match message {
                        ServerMessage::PartyUpdated {
                            session,
                            seats,
                            players,
                            presence,
                        } => {
                            self.party.seats = seats.clone();
                            self.party.players = players.clone();
                            self.party.presence = presence.clone();
                            GameEvent::PartyUpdated {
                                session,
                                seats,
                                players,
                                presence,
                            }
                        }
                        ServerMessage::PlayersUpdated { session, players } => {
                            for player in &players {
                                if let Some(known) =
                                    self.party.players.iter_mut().find(|p| p.id == player.id)
                                {
                                    *known = player.clone();
                                }
                            }
                            GameEvent::PlayersUpdated { session, players }
                        }
                        ServerMessage::Prepare {
                            session,
                            seats,
                            players,
                            ..
                        } => GameEvent::Prepare {
                            session,
                            seats,
                            players,
                        },
                        ServerMessage::Start { session } => GameEvent::Start { session },
                        ServerMessage::Pause { session } => GameEvent::Pause { session },
                        ServerMessage::Resume { session } => GameEvent::Resume { session },
                        ServerMessage::Dispose { session } => GameEvent::Dispose { session },
                        ServerMessage::SettingChanged { key, value, .. } => {
                            GameEvent::SettingChanged { key, value }
                        }
                        ServerMessage::PlayerSettings {
                            player_id, values, ..
                        } => GameEvent::PlayerSettings { player_id, values },
                        ServerMessage::PlayerData {
                            player_id,
                            data,
                            revision,
                            ..
                        } => GameEvent::PlayerData {
                            player_id,
                            data,
                            revision,
                        },
                        ServerMessage::LobbyFocus { active } => GameEvent::LobbyFocus { active },
                        ServerMessage::MusicBeat { beat } => {
                            self.beat = beat;
                            GameEvent::MusicBeat { beat }
                        }
                        // Only lobbies draw it; keep the cached party in step.
                        ServerMessage::BackMenu { menu } => {
                            self.party.back_menu = menu;
                            continue;
                        }
                        ServerMessage::PartyState { party } => {
                            if !self.party_events {
                                self.party = party;
                                continue;
                            }
                            self.party = party.clone();
                            GameEvent::PartyState {
                                party: Box::new(party),
                            }
                        }
                        ServerMessage::Welcome { party, .. } => {
                            self.party = party;
                            continue;
                        }
                        ServerMessage::ControllerFrame { controllers } => {
                            GameEvent::ControllerFrame { controllers }
                        }
                        ServerMessage::SettingsAccepted { .. }
                        | ServerMessage::CommandResult { .. } => continue,
                        ServerMessage::GameCommand {
                            player_id,
                            id,
                            text,
                            ..
                        } => GameEvent::GameCommand {
                            player_id,
                            id,
                            text,
                        },
                        ServerMessage::ActionTriggered { key, player_id } => {
                            GameEvent::ActionTriggered { key, player_id }
                        }
                        ServerMessage::CompanionMessage {
                            player_id: Some(player_id),
                            data,
                            ..
                        } => GameEvent::CompanionMessage { player_id, data },
                        ServerMessage::CompanionMessage { .. } => continue,
                        ServerMessage::CompanionPresence {
                            player_id,
                            connected,
                        } => GameEvent::CompanionPresence {
                            player_id,
                            connected,
                        },
                        ServerMessage::Error { message } => {
                            return Err(SdkError::Rejected(message))
                        }
                    };
                    return Ok(Some(event));
                }
                Some(Ok(Message::Ping(p))) => {
                    let _ = self.ws.send(Message::Pong(p)).await;
                }
                Some(Ok(Message::Close(_))) | None => return Ok(None),
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(e.into()),
            }
        }
    }

    /// Opt into AFK notifications; set instant_join only if the game can insert
    /// players into the current round. Call after Prepare and before ready.
    pub async fn participation(
        &mut self,
        session: SessionId,
        instant_join: bool,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::Participation {
            session,
            instant_join,
        })
        .await
    }

    /// Report real human input, including unassigned devices. Apply deadzones
    /// before reporting and throttle held input to once per second per device.
    pub async fn controller_input(
        &mut self,
        session: SessionId,
        controller: String,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::ControllerInput {
            session: Some(session),
            controller,
        })
        .await
    }

    /// Assets loaded, controllers mapped: the session can start instantly.
    pub async fn ready(&mut self, session: SessionId) -> Result<(), SdkError> {
        self.send(&ClientMessage::Ready { session }).await
    }

    /// A round ended. Show results briefly, then start another round locally.
    /// This does not pause, hide, dispose or advance the session.
    pub async fn finished(&mut self, session: SessionId) -> Result<(), SdkError> {
        self.send(&ClientMessage::Finished { session }).await
    }

    /// Report cumulative active frame counters, at most once per ten seconds.
    pub async fn performance(
        &mut self,
        session: SessionId,
        sample: gamenight_protocol::PerformanceSample,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::Performance { session, sample })
            .await
    }

    /// Optional: say how far along warming is (0-100), so the lobby can show
    /// the party something truthful while they wait instead of an unchanging
    /// "loading". Send as often as is useful; the daemon keeps the latest.
    /// A game that loads instantly never needs to call this.
    pub async fn progress(
        &mut self,
        session: SessionId,
        percent: u8,
        label: Option<String>,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::Progress {
            session,
            percent,
            label,
        })
        .await
    }

    /// A player asked to get back to the party (a Back button, Backspace…).
    /// Pauses this session and puts the lobby back on screen.
    ///
    /// The one party command a game may send — see `ClientMessage`.
    pub async fn request_overlay(&mut self) -> Result<(), SdkError> {
        self.send(&ClientMessage::RequestOverlay).await
    }

    /// Declare the match settings the party may change (items on/off, stock
    /// count, arena…). Call once after connecting. The daemon validates
    /// every write and delivers changes as [`GameEvent::SettingChanged`];
    /// values the party already picked survive reconnects and are replayed
    /// right after this call.
    pub async fn declare_settings(&mut self, settings: Vec<SettingSpec>) -> Result<(), SdkError> {
        self.send(&ClientMessage::DeclareSettings { settings })
            .await
    }

    /// Change one player's own value of a `player`-scoped setting, for
    /// example from your character select. Answered with
    /// [`GameEvent::PlayerSettings`].
    pub async fn set_player_setting(
        &mut self,
        player_id: gamenight_protocol::PlayerId,
        key: impl Into<String>,
        value: SettingValue,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::SetPlayerSetting {
            game: None,
            player_id,
            key: key.into(),
            value,
        })
        .await
    }

    /// Save one player's own progress (unlocks, stats): any JSON up to
    /// 64 KB, kept with their profile between nights. Pass the `revision` of
    /// the last [`GameEvent::PlayerData`] you got (0 if none); a stale save
    /// is rejected so two hosts never overwrite each other. Answered with
    /// [`GameEvent::PlayerData`] carrying the new revision.
    pub async fn save_player_data(
        &mut self,
        player_id: gamenight_protocol::PlayerId,
        data: serde_json::Value,
        expected_revision: Option<u64>,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::SavePlayerData {
            player_id,
            data,
            expected_revision,
        })
        .await
    }

    /// Change one of this game's declared settings, for example from its own
    /// Start menu, so the party's apps show the same value. The daemon
    /// validates it and answers with `setting_changed`, like any other write.
    pub async fn set_setting(
        &mut self,
        key: impl Into<String>,
        value: SettingValue,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::SetSetting {
            game: None,
            key: key.into(),
            value,
        })
        .await
    }

    /// Offer a phone screen: GameNight serves `entry` (relative to the
    /// absolute directory `root`) to seated players' phones while this game
    /// is active. Call after connecting.
    pub async fn declare_companion(
        &mut self,
        root: impl Into<String>,
        entry: impl Into<String>,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::DeclareCompanion {
            root: Some(root.into()),
            entry: Some(entry.into()),
            app: None,
        })
        .await
    }

    /// Offer a native phone app instead of (or next to) a page, for phone
    /// sides a web page can't carry. The GameNight app installs and opens
    /// it; the app connects to your game by its own means.
    pub async fn declare_companion_app(
        &mut self,
        app: gamenight_protocol::CompanionApp,
        root: Option<String>,
        entry: Option<String>,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::DeclareCompanion {
            root,
            entry,
            app: Some(app),
        })
        .await
    }

    /// Accept plain-text requests ("geef me 10 End Crystal") from apps and
    /// the session assistant. `examples` are requests you understand as written.
    pub async fn declare_commands(
        &mut self,
        description: impl Into<String>,
        examples: Vec<String>,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::DeclareCommands {
            description: description.into(),
            examples,
            mcp: None,
        })
        .await
    }

    /// Offer buttons on players' phones, next to your settings, such as
    /// "New round". A press arrives as [`GameEvent::ActionTriggered`] and goes
    /// in the room log. Replaces the previous set; an empty list removes them.
    pub async fn declare_actions(
        &mut self,
        actions: Vec<gamenight_protocol::GameAction>,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::DeclareActions { actions }).await
    }

    /// Add one short line to the room log players read back on their phones.
    pub async fn room_log(
        &mut self,
        session: SessionId,
        text: impl Into<String>,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::RoomLog {
            session,
            text: text.into(),
        })
        .await
    }

    /// Answer a [`GameEvent::GameCommand`] in words for the player.
    pub async fn command_result(
        &mut self,
        id: impl Into<String>,
        ok: bool,
        message: impl Into<String>,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::CommandResult {
            id: id.into(),
            ok,
            message: message.into(),
        })
        .await
    }

    /// Send JSON to one player's phone screen, or to every phone with `None`.
    pub async fn companion_message(
        &mut self,
        player_id: Option<gamenight_protocol::PlayerId>,
        data: serde_json::Value,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::CompanionMessage {
            game: None,
            player_id,
            data,
        })
        .await
    }

    /// Vibrate the controller on one of this session's seats. `weak` is the
    /// light motor, `strong` the heavy one, both 0 to 65535; `ms` is at most
    /// 5000. Each call replaces the last for that pad; send zeros to stop.
    /// Ignored unless the session is running in front.
    pub async fn rumble(
        &mut self,
        session: SessionId,
        seat: u8,
        weak: u16,
        strong: u16,
        ms: u32,
    ) -> Result<(), SdkError> {
        self.send(&ClientMessage::Rumble {
            session,
            seat,
            weak,
            strong,
            ms: ms.min(5000),
        })
        .await
    }

    /// Send any game message the helpers above do not cover. Engine adapters
    /// (such as `gamenight-bevy`) use this to forward a queue of messages
    /// from their own thread.
    pub async fn send_message(&mut self, msg: &ClientMessage) -> Result<(), SdkError> {
        self.send(msg).await
    }

    async fn send(&mut self, msg: &ClientMessage) -> Result<(), SdkError> {
        self.ws.send(Message::Text(msg.to_json())).await?;
        Ok(())
    }
}

/// How serde words a message type (or value) this SDK's protocol lacks: a
/// newer host may say things an older game does not know.
const NEWER: &str = "unknown variant";

fn parse_server(text: &str) -> Result<ServerMessage, SdkError> {
    serde_json::from_str(text).map_err(|e| SdkError::Protocol(format!("bad server message: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_of_a_newer_host_is_told_apart_from_a_broken_one() {
        let error = |text| parse_server(text).unwrap_err().to_string();
        assert!(error(r#"{"type":"from_the_future"}"#).contains(NEWER));
        assert!(!error(r#"{"type":"start"}"#).contains(NEWER));
    }
}
