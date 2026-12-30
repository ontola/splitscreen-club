//! The GameNight state machine.
//!
//! One struct owns the whole evening: the party (players + seats), the
//! playlist, the active session, the warm session, and the vote board.
//! It is pure — no IO, no clocks, no sockets. The daemon feeds it
//! [`Command`]s and executes the returned [`Effect`]s. That keeps every
//! transition rule unit-testable.

use std::collections::{HashMap, HashSet, VecDeque};

use gamenight_protocol::{
    GameId, GameMeta, GameSettings, InstallState, InstallStatus, MediaAction, NowPlaying,
    PartySnapshot, PlayWith, Player, PlayerId, PlaylistEntry, Seat, SeatOccupant, SessionId,
    SessionPhase, SettingSpec, SettingValue, SettingsAction, VoteOption,
};

use crate::playlist::Playlist;
use crate::session::Session;
use crate::vote::VoteBoard;

/// How long a room may sit without anyone touching a controller, a phone or
/// the overlay before it closes by itself.
pub const ROOM_CLOSES_AFTER: std::time::Duration = std::time::Duration::from_secs(3 * 60 * 60);

/// Everything that can happen to the night, from any source.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Participation {
        game: GameId,
        session: SessionId,
        instant_join: bool,
    },
    ControllerInput {
        game: Option<GameId>,
        session: Option<SessionId>,
        controller: String,
    },
    /// A controller nobody plays with pressed A while a game runs (the
    /// host's input router): seat them in the party. Games that take
    /// players live get them at once, others from the next game.
    ControllerJoin {
        controller: String,
    },
    PresenceTick {
        elapsed: std::time::Duration,
    },

    /// A game process for this title connected to the daemon.
    GameConnected {
        game: GameId,
    },
    GameDisconnected {
        game: GameId,
    },

    JoinParty {
        name: String,
        /// Preferred seat; falls back to the first free seat if taken.
        seat: Option<u8>,
        color: Option<String>,
        avatar: Option<String>,
        library: Vec<GameId>,
    },
    LeaveParty {
        player_id: PlayerId,
    },
    /// Step out of the games and keep seat, profile and controller, or step
    /// back in.
    SetBreak {
        player_id: PlayerId,
        on: bool,
    },
    /// A player on a phone only; may add a seat past the controller seats.
    JoinPhonePlayer {
        name: String,
        color: Option<String>,
        avatar: Option<String>,
    },
    /// The players whose phone is linked (see `PartySnapshot::phones`).
    SetPhones {
        players: Vec<PlayerId>,
    },
    RenamePlayer {
        player_id: PlayerId,
        name: String,
    },
    SetPlayerSkinColor {
        player_id: PlayerId,
        skin_color: String,
    },
    SetPlayerColor {
        player_id: PlayerId,
        color: String,
    },
    SetPlayerAvatar {
        player_id: PlayerId,
        avatar: String,
    },
    /// See `ClientMessage::SetPlayerProfile`.
    SetPlayerProfile {
        player_id: PlayerId,
        profile: Option<String>,
    },
    /// See `ClientMessage::SetCouchPosition`.
    SetCouchPosition {
        player_id: PlayerId,
        position: u8,
    },
    AssignSeat {
        seat: u8,
        occupant: SeatOccupant,
    },
    /// Two people trade controllers: swap the occupants of these seats.
    SwapSeats {
        a: u8,
        b: u8,
    },
    /// Physical gamepad's ordinal in the host's connected-controller list.
    BindController {
        player_id: PlayerId,
        controller: String,
    },
    SetPlaylist {
        entries: Vec<PlaylistEntry>,
    },
    /// Move an existing entry without interrupting play. Reject stale snapshots.
    MovePlaylistEntry {
        expected: gamenight_protocol::PlaylistSnapshot,
        from: usize,
        to: usize,
    },
    /// Remove one occurrence only, guarded against concurrent playlist edits.
    RemovePlaylistEntry {
        expected: gamenight_protocol::PlaylistSnapshot,
        index: usize,
    },
    /// Skip to the next game immediately, no vote.
    Next,
    /// Make this game the next one up: warm it now, transition later.
    PlayNext {
        game: GameId,
    },
    /// Change the upcoming game without starting or resuming gameplay.
    QueueNext {
        game: GameId,
    },
    /// Add a new occurrence at the end, or first among upcoming games. Never starts play.
    QueueGame {
        game: GameId,
        first: bool,
    },
    Pause,
    Resume,
    /// The party overlay came up: pause the active game.
    OverlayOpened,
    /// The overlay went away: resume, if the overlay was what paused.
    OverlayClosed,
    /// A player reached for this game directly — Cmd+Tab, a Dock click, a
    /// click on its window. See `ClientMessage::RequestStart`: the game
    /// reports what the human did, this decides what it means.
    RequestStart {
        game: GameId,
    },
    Vote {
        player_id: PlayerId,
        option: VoteOption,
    },

    /// The game finished preparing the given session.
    SessionReady {
        session: SessionId,
    },
    /// The match in the given session is over.
    SessionFinished {
        session: SessionId,
    },
    Performance {
        game: GameId,
        session: SessionId,
        sample: gamenight_protocol::PerformanceSample,
    },
    /// The game reported how far along its loading is.
    SessionProgress {
        session: SessionId,
        percent: u8,
        label: Option<String>,
    },

    /// The background installer reported on a game it's fetching. Unlike
    /// `SessionProgress` this doesn't come from a game process — there isn't
    /// one yet — but from the daemon's own downloader.
    InstallProgress {
        status: InstallStatus,
    },

    /// The host's music changed — a new track, a pause, or silence. Comes
    /// from the daemon watching the OS, not from anybody in the party; the
    /// host reaching for their own keyboard arrives here exactly like a pad
    /// press does.
    NowPlaying {
        track: Option<NowPlaying>,
    },
    /// Somebody in the party pressed pause or skip on the music.
    MediaControl {
        action: MediaAction,
    },
    /// How loud the games are next to the music (0 to 100).
    SetGameVolume {
        volume: u8,
    },

    /// A game declared (or re-declared) the match settings it exposes.
    DeclareSettings {
        game: GameId,
        settings: Vec<SettingSpec>,
    },
    /// One player turns their own knob. `game` defaults to the active game.
    SetPlayerSetting {
        game: Option<GameId>,
        player_id: PlayerId,
        key: String,
        value: SettingValue,
    },
    /// A game saves one player's own progress (see `PlayerData`).
    SavePlayerData {
        game: GameId,
        player_id: PlayerId,
        data: serde_json::Value,
        expected_revision: Option<u64>,
    },
    /// Profiles' records changed on another device and reached this host
    /// through the player store's sync: newer progress replaces tonight's,
    /// and synced setting values replace tonight's. Never sent by a client.
    PlayerStoreSynced {
        settings: PlayerSettingsStore,
        data: PlayerDataStore,
    },
    /// The party turns a knob. `game` defaults to the active game.
    SetSetting {
        game: Option<GameId>,
        key: String,
        value: SettingValue,
    },
    ControlSettings {
        game: GameId,
        session: SessionId,
        expected_revision: u64,
        player_id: PlayerId,
        action: SettingsAction,
        values: std::collections::BTreeMap<String, SettingValue>,
    },
}

impl Command {
    /// Something a person did, as opposed to a game or the host reporting
    /// in. Keeps the room open (see [`ROOM_CLOSES_AFTER`]).
    fn is_from_a_person(&self) -> bool {
        matches!(
            self,
            Command::ControllerInput { .. }
                | Command::ControllerJoin { .. }
                | Command::JoinParty { .. }
                | Command::LeaveParty { .. }
                | Command::SetBreak { .. }
                | Command::JoinPhonePlayer { .. }
                | Command::RenamePlayer { .. }
                | Command::SetPlayerSkinColor { .. }
                | Command::SetPlayerColor { .. }
                | Command::SetPlayerAvatar { .. }
                | Command::SetPlayerProfile { .. }
                | Command::SetCouchPosition { .. }
                | Command::AssignSeat { .. }
                | Command::SwapSeats { .. }
                | Command::BindController { .. }
                | Command::SetPlaylist { .. }
                | Command::MovePlaylistEntry { .. }
                | Command::RemovePlaylistEntry { .. }
                | Command::Next
                | Command::PlayNext { .. }
                | Command::QueueNext { .. }
                | Command::QueueGame { .. }
                | Command::Pause
                | Command::Resume
                | Command::OverlayOpened
                | Command::OverlayClosed
                | Command::RequestStart { .. }
                | Command::Vote { .. }
                | Command::MediaControl { .. }
                | Command::SetGameVolume { .. }
                | Command::SetPlayerSetting { .. }
                | Command::SetSetting { .. }
                | Command::ControlSettings { .. }
        )
    }
}

/// A lifecycle command the daemon must deliver to a game process.
#[derive(Debug, Clone, PartialEq)]
pub enum GameCommand {
    PartyUpdated {
        seats: Vec<Seat>,
        players: Vec<Player>,
        presence: Vec<gamenight_protocol::PlayerPresence>,
    },

    Prepare {
        seats: Vec<Seat>,
        players: Vec<Player>,
    },
    /// Same people, new details (name, colour, face, profile): apply live.
    PlayersUpdated {
        players: Vec<Player>,
    },
    Start,
    Pause,
    Resume,
    Dispose,
}

/// What the daemon must do after handling a command.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Deliver `command` to the process serving `game`.
    ToGame {
        game: GameId,
        session: SessionId,
        command: GameCommand,
    },
    /// Party state changed; broadcast a fresh snapshot to overlays.
    StateChanged,
    /// The next game needs its process: spawn it per the library's launch
    /// spec. Emitted only for games the library knows how to launch; the
    /// daemon dedupes repeats while a spawn is in flight.
    Launch { game: GameId },
    /// A match-setting value changed (or needs re-hydrating after a
    /// reconnect): deliver it to the process serving `game`, if connected.
    /// Not session-scoped — settings outlive sessions.
    SettingsAccepted {
        game: GameId,
        session: SessionId,
        revision: u64,
    },
    SettingChanged {
        game: GameId,
        key: String,
        value: SettingValue,
    },
    /// Carry out a music command on the host machine. The night keeps no
    /// music state of its own beyond what it was last told is playing — this
    /// is a message to the OS, and the next poll reports what actually
    /// happened.
    MediaControl { action: MediaAction },
    /// The party moved the crossfade: remember it.
    GameVolume { volume: u8 },
    /// The party voted to quit. The night is over.
    PartyOver,
    /// Nobody touched anything for [`ROOM_CLOSES_AFTER`]: everyone left and
    /// any game stopped. The next person to join starts a new evening.
    RoomClosed,
    /// Nobody touched anything for [`ROOM_CLOSES_AFTER`], whether or not
    /// anyone had joined: the host should quit, so a forgotten window does
    /// not keep the screen (and the computer) busy all night.
    HostIdle,
    /// Tell the lobby game whether it currently has the couch's attention.
    /// See `ServerMessage::LobbyFocus`.
    LobbyFocus { game: GameId, active: bool },
    /// Deliver one player's effective `player`-scoped values to `game`.
    PlayerSettings {
        game: GameId,
        player_id: PlayerId,
        values: std::collections::BTreeMap<String, SettingValue>,
    },
    /// Saved player settings changed: write [`GameNight::saved_player_settings`].
    PlayerSettingsStored,
    /// Deliver one player's saved progress to `game`.
    PlayerData {
        game: GameId,
        player_id: PlayerId,
        data: serde_json::Value,
        revision: u64,
    },
    /// A profile's progress for `game` changed: write
    /// [`GameNight::saved_player_data`] for that owner and game.
    PlayerDataStored { owner: String, game: GameId },
    /// The command was rejected; inform the sender only.
    Reject { reason: String },
}

/// The part of a night that outlives the host process: who sits where with
/// which controller, the queue and the chosen settings. Written just before
/// the host restarts into an update and read back by the new process, so the
/// couch comes back as it left. Sessions, votes and processes are not carried:
/// an update only happens between games.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PartyCarry {
    pub players: Vec<Player>,
    #[serde(default)]
    pub preferred_colors: HashMap<PlayerId, String>,
    #[serde(default)]
    pub profiles: HashMap<PlayerId, String>,
    #[serde(default)]
    pub player_settings: PlayerSettingsStore,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub player_data: PlayerDataStore,
    pub seats: Vec<Seat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_break: Vec<PlayerId>,
    /// The games still to come, the player queue first.
    #[serde(default)]
    pub playlist: Vec<PlaylistEntry>,
    /// How many of `playlist` players queued themselves.
    #[serde(default)]
    pub queued: usize,
    #[serde(default)]
    pub history: Vec<GameId>,
    #[serde(default)]
    pub settings: Vec<GameSettings>,
    /// The room log so far. Kept by the daemon, not the night: `carry`
    /// leaves it empty for the daemon to fill.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activity: Vec<gamenight_protocol::ActivityEntry>,
    /// Seconds since a person last did anything, so updating the host does
    /// not keep a forgotten room open.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub quiet_secs: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Players' own setting values: owner -> game -> key -> value. The owner is a
/// profile (saved between nights) or `party:<player id>` (a guest, tonight
/// only).
pub type PlayerSettingsStore = std::collections::BTreeMap<
    String,
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, SettingValue>>,
>;

/// One owner's saved progress for one game: what the game last stored, and
/// how many times it has been stored (0 = never).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SavedPlayerData {
    pub data: serde_json::Value,
    pub revision: u64,
}

/// Players' own progress: owner -> game -> data. Owners as in
/// [`PlayerSettingsStore`].
pub type PlayerDataStore =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, SavedPlayerData>>;

/// Seats including those added for phone-only players.
const MAX_SEATS: usize = 8;
/// How many playable games autoplay keeps lined up after the one on screen.
const AUTOPLAY_AHEAD: usize = 5;
/// How many played games stay in the playlist, for "played earlier tonight".
const PLAYED_KEPT: usize = 8;

#[derive(Debug)]
pub struct GameNight {
    players: Vec<Player>,
    preferred_colors: HashMap<PlayerId, String>,
    /// The profile behind each player, as the host's web server reported it.
    /// Kept out of `players` so it never reaches overlays or phones; games
    /// get a per-game key derived from it (see `profile_key`).
    profiles: HashMap<PlayerId, String>,
    /// Each owner's own setting values: owner (a profile, or `party:<id>` for
    /// a guest) -> game -> key -> value. Only explicitly chosen values.
    player_settings: PlayerSettingsStore,
    /// Each owner's saved progress per game, keyed like `player_settings`.
    player_data: PlayerDataStore,
    presence: HashMap<PlayerId, (std::time::Duration, gamenight_protocol::PresenceState)>,
    /// How long since a person last did anything: pressed a controller,
    /// joined, or changed something from a phone or the overlay.
    quiet: std::time::Duration,
    /// Players with a linked phone, as the host's web server last reported.
    phones: Vec<PlayerId>,
    participation: HashMap<SessionId, bool>,
    seats: Vec<Seat>,
    /// Players taking a break, first to sit down first. They stay in the
    /// party with their seat, but games don't see them (see `away`).
    breaks: Vec<PlayerId>,
    /// Who was on a break at any time in the active round. A game without
    /// `participation` can't follow that, and it is no reason to restart it.
    excused: HashSet<PlayerId>,
    playlist: Playlist,
    connected_games: HashSet<GameId>,
    /// Games the host will not start on its own (they crashed or were
    /// closed, see the daemon's `quit_games`). Autoplay warms something
    /// else; a player's pick still asks for them.
    held_games: HashSet<GameId>,
    active: Option<Session>,
    warm: Option<Session>,
    /// The seats the warm session was `prepare`d with. Kept so we can notice
    /// they have gone stale — the party keeps changing while a game warms,
    /// and a session prepared for one player must not be started for two.
    warm_seats: Vec<Seat>,
    active_seats: Vec<Seat>,
    warm_players: Vec<Player>,
    active_players: Vec<Player>,
    /// The profile behind each of `active_players` as the active game last
    /// heard it, so picking one up reaches the game as a new `profile_key`.
    active_profiles: HashMap<PlayerId, String>,
    // Bounded tombstones for replies already in flight when Dispose is sent.
    retired_sessions: VecDeque<SessionId>,
    history: Vec<GameId>,
    vote: VoteBoard,
    /// A transition has been requested (skip button, vote, finished game) but
    /// could not run yet because the warm session isn't ready.
    pending_transition: bool,
    /// Overrides which playlist entry to warm next (used by Replay).
    next_up: Option<usize>,
    /// The game shelf: presentation metadata for every known title.
    library: Vec<GameMeta>,
    /// Match settings per game, as declared by the games themselves. Values
    /// live here (not in the game) so they survive process reconnects.
    settings: Vec<GameSettings>,
    settings_previous: HashMap<GameId, std::collections::BTreeMap<String, SettingValue>>,
    /// The party overlay is showing (on every screen — server-authoritative).
    overlay_open: bool,
    /// The overlay is what paused the active session, so closing it resumes.
    /// Stays false for explicit pauses, which closing must not undo.
    overlay_paused: bool,
    /// The game that hosts the persistent lobby, if any — see
    /// `set_lobby_game`. Unlike every other title, this one is meant to stay
    /// resident the whole night, so its disconnecting means it actually
    /// crashed, quit, or got restarted, not that a match started elsewhere.
    lobby_game: Option<GameId>,
    preserve_lobby_party: bool,
    /// The lobby's last-notified focus state (see `sync_lobby_focus`) — lets
    /// `LobbyFocus` fire only on actual change instead of every command.
    lobby_focused: bool,
    /// Games the background installer is fetching, newest report last. Kept
    /// keyed by game rather than as a queue: the installer owns the ordering,
    /// this is only the read model of what it's doing.
    installs: Vec<InstallStatus>,
    /// The host's background music, as last reported by the daemon's watcher.
    /// Purely a read model — the music belongs to the OS, and nothing here
    /// decides anything about it.
    now_playing: Option<NowPlaying>,
    /// None on a host that can't set it.
    game_volume: Option<u8>,
}

impl Default for GameNight {
    fn default() -> Self {
        Self::new(4)
    }
}

impl GameNight {
    pub fn new(seat_count: u8) -> Self {
        Self {
            players: Vec::new(),
            preferred_colors: HashMap::new(),
            profiles: HashMap::new(),
            player_settings: PlayerSettingsStore::new(),
            player_data: PlayerDataStore::new(),
            presence: HashMap::new(),
            quiet: std::time::Duration::ZERO,
            phones: Vec::new(),
            participation: HashMap::new(),
            seats: (0..seat_count)
                .map(|index| Seat {
                    index,
                    occupant: SeatOccupant::Empty,
                    controller: None,
                })
                .collect(),
            playlist: Playlist::default(),
            connected_games: HashSet::new(),
            held_games: HashSet::new(),
            active: None,
            warm: None,
            warm_seats: Vec::new(),
            breaks: Vec::new(),
            excused: HashSet::new(),
            active_seats: Vec::new(),
            warm_players: Vec::new(),
            active_players: Vec::new(),
            active_profiles: HashMap::new(),
            retired_sessions: VecDeque::new(),
            history: Vec::new(),
            vote: VoteBoard::default(),
            pending_transition: false,
            next_up: None,
            library: Vec::new(),
            settings: Vec::new(),
            settings_previous: HashMap::new(),
            overlay_open: false,
            overlay_paused: false,
            lobby_game: None,
            preserve_lobby_party: false,
            lobby_focused: true,
            installs: Vec::new(),
            now_playing: None,
            game_volume: None,
        }
    }

    /// Declare which game (if any) hosts the persistent lobby. Its
    /// disconnecting resets the party (see `on_game_disconnected`), since
    /// it's meant to stay resident all night — a disconnect means it
    /// crashed, quit, or got restarted, and a fresh lobby process shouldn't
    /// inherit seats occupied by players it never saw join.
    pub fn set_lobby_game(&mut self, game: Option<GameId>) {
        self.lobby_game = game;
    }

    /// Replacement lobbies reconstruct their UI from snapshots. Their loss
    /// must not invalidate players, controller bindings or phone profiles.
    pub fn preserve_party_on_lobby_disconnect(&mut self) {
        self.preserve_lobby_party = true;
    }

    /// Install the game shelf (usually once, at daemon startup).
    ///
    /// Autoplay fills the queue from the shelf right away: there should
    /// always be a next game to warm, without asking the party to curate one
    /// first. Warming itself waits for `ensure_warm`.
    pub fn set_library(&mut self, library: Vec<GameMeta>) {
        self.library = library;
        if let Some(entries) = self.autoplay_entries() {
            self.apply_entries(entries, self.playlist.queued());
        }
    }

    /// The games on the shelf.
    pub fn library(&self) -> &[GameMeta] {
        &self.library
    }

    /// Put one more game on the shelf mid-night — a background install that
    /// just finished, and is playable from this moment rather than after a
    /// restart.
    ///
    /// It becomes a candidate for autoplay; the party's own queue stays as it
    /// is. A game that's somehow already on the shelf updates in place, so a
    /// re-install can't produce a duplicate shelf entry.
    pub fn add_to_library(&mut self, meta: GameMeta) -> Vec<Effect> {
        match self.library.iter_mut().find(|m| m.id == meta.id) {
            Some(existing) => *existing = meta,
            None => self.library.push(meta),
        }
        let mut fx = vec![Effect::StateChanged];
        self.refresh_autoplay(&mut fx);
        // A shelf that was empty at boot has nothing warm; the arrival of the
        // first playable game is exactly when that should change.
        self.rewarm_if_misfit(&mut fx);
        fx
    }

    /// Take a game off the shelf mid-night: a player's own project once they
    /// are no longer seated here. A game that is running stays until the
    /// round is over; the caller tries again later. Returns whether it went.
    pub fn remove_from_library(&mut self, game: &GameId) -> (bool, Vec<Effect>) {
        if self.active_session().is_some_and(|(g, _, _)| g == game) {
            return (false, Vec::new());
        }
        let before = self.library.len();
        self.library.retain(|m| &m.id != game);
        if self.library.len() == before {
            return (true, Vec::new());
        }
        let mut fx = vec![Effect::StateChanged];
        if self.warm.as_ref().is_some_and(|w| &w.game == game) {
            self.dispose_warm(&mut fx);
            self.next_up = None;
        }
        // Out of what is still to come; what was played stays in the list.
        let start = self.playlist.upcoming_start();
        let queue_end = start + self.playlist.queued();
        let mut queued = self.playlist.queued();
        let mut entries = Vec::new();
        for (index, entry) in self.playlist.entries().iter().enumerate() {
            if index >= start && &entry.game == game {
                if index < queue_end {
                    queued -= 1;
                }
                continue;
            }
            entries.push((Some(index), entry.clone()));
        }
        self.apply_entries(entries, queued);
        self.refresh_autoplay(&mut fx);
        self.rewarm_if_misfit(&mut fx);
        (true, fx)
    }

    /// Start warming whatever currently fits, if nothing is warm yet.
    ///
    /// `set_library` populates the playlist but cannot emit effects, so at
    /// boot there is a shelf and no warm session — the lobby would sit on
    /// "Nothing queued" until some game happened to connect. The daemon calls
    /// this once it is ready to act on effects.
    /// The host's games that it will not start by itself. A held game in
    /// autoplay used to stay the warm target, so the host refused to launch
    /// it and nothing else warmed: the next game always loaded cold.
    pub fn set_held_games(&mut self, held: HashSet<GameId>) -> Vec<Effect> {
        let mut fx = Vec::new();
        if held == self.held_games {
            return fx;
        }
        self.held_games = held;
        // No state broadcast of its own: the command that changed what the
        // host holds (a crash, a pick) announces the result.
        self.reconcile_warm(&mut fx);
        fx
    }

    pub fn ensure_warm(&mut self) -> Vec<Effect> {
        let mut fx = Vec::new();
        self.refresh_autoplay(&mut fx);
        self.maybe_warm(&mut fx);
        fx
    }

    /// Feed one command in, get the effects out. The only entry point.
    pub fn handle(&mut self, command: Command) -> Vec<Effect> {
        let mut fx = Vec::new();
        if command.is_from_a_person() {
            self.quiet = std::time::Duration::ZERO;
        }
        match command {
            Command::Participation {
                game,
                session,
                instant_join,
            } => {
                if self
                    .active
                    .iter()
                    .chain(self.warm.iter())
                    .any(|s| s.id == session && s.game == game)
                {
                    self.participation.insert(session, instant_join);
                    self.send_participation(&mut fx);
                } else {
                    fx.push(Effect::Reject {
                        reason: "stale participation session".into(),
                    });
                }
            }
            Command::ControllerInput {
                game,
                session,
                controller,
            } => self.on_controller_input(game, session, controller, &mut fx),
            Command::ControllerJoin { controller } => self.on_controller_join(controller, &mut fx),
            Command::PresenceTick { elapsed } => {
                if let Some(active) = &mut self.active {
                    // Bound long suspension gaps; a sleeping host is not active play.
                    let ms = elapsed.as_millis().min(2000) as u64;
                    match active.phase {
                        SessionPhase::Running => {
                            active.diagnostics.active_ms =
                                active.diagnostics.active_ms.saturating_add(ms)
                        }
                        SessionPhase::Paused => {
                            active.diagnostics.paused_ms =
                                active.diagnostics.paused_ms.saturating_add(ms)
                        }
                        _ => {}
                    }
                }
                self.tick_presence(elapsed, &mut fx);
                // Unbounded, unlike the clocks above: a host that slept for
                // two days was not played on either.
                self.quiet = self.quiet.saturating_add(elapsed);
                if self.quiet >= ROOM_CLOSES_AFTER {
                    self.quiet = std::time::Duration::ZERO;
                    self.close_room(&mut fx);
                    fx.push(Effect::HostIdle);
                }
            }
            Command::GameConnected { game } => {
                let is_lobby = self.lobby_game.as_ref() == Some(&game);
                self.connected_games.insert(game);
                self.maybe_warm(&mut fx);
                self.try_transition(&mut fx);
                fx.push(Effect::StateChanged);
                if is_lobby {
                    // A lobby process that just started knows nothing about
                    // whose screen it is, and "it'll come up focused anyway"
                    // is only half true: it comes up *in the background*,
                    // launched as the daemon's child, which is not the same
                    // thing as having the couch's attention. Say it out loud
                    // instead of leaving it to guess — by forgetting what we
                    // last told the old process, so the sync below states the
                    // current truth whichever way it falls.
                    self.lobby_focused = !(self.active.is_none() || self.overlay_open);
                }
            }
            Command::GameDisconnected { game } => self.on_game_disconnected(game, &mut fx),
            Command::JoinParty {
                name,
                seat,
                color,
                avatar,
                library,
            } => self.on_join(name, seat, color, avatar, library, &mut fx),
            Command::LeaveParty { player_id } => self.on_leave(player_id, &mut fx),
            Command::SetBreak { player_id, on } => self.on_set_break(player_id, on, &mut fx),
            Command::JoinPhonePlayer {
                name,
                color,
                avatar,
            } => {
                let free = self.seats.iter().any(|s| s.occupant.is_empty());
                if !free && self.seats.len() >= MAX_SEATS {
                    fx.push(Effect::Reject {
                        reason: "the party is full".into(),
                    });
                } else {
                    if !free {
                        self.seats.push(Seat {
                            index: self.seats.len() as u8,
                            occupant: SeatOccupant::Empty,
                            controller: None,
                        });
                    }
                    self.on_join(name, None, color, avatar, Vec::new(), &mut fx)
                }
            }
            Command::SetPhones { mut players } => {
                players.sort_by_key(|p| p.0);
                players.dedup();
                if players != self.phones {
                    self.phones = players;
                    fx.push(Effect::StateChanged);
                    // A linked phone can make a phone game playable, or a
                    // phone-only player stop counting for a controller game.
                    self.rewarm_if_misfit(&mut fx);
                }
            }
            Command::RenamePlayer { player_id, name } => {
                self.on_rename_player(player_id, name, &mut fx)
            }
            Command::SetPlayerSkinColor {
                player_id,
                skin_color,
            } => {
                if skin_color.len() != 7
                    || !skin_color.starts_with('#')
                    || !skin_color[1..].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    fx.push(Effect::Reject {
                        reason: "skin colour must be #rrggbb".into(),
                    });
                } else if let Some(p) = self.players.iter_mut().find(|p| p.id == player_id) {
                    p.skin_color = Some(skin_color);
                    fx.push(Effect::StateChanged);
                    self.rewarm_if_misfit(&mut fx);
                } else {
                    fx.push(Effect::Reject {
                        reason: "unknown player".into(),
                    });
                }
            }
            Command::SetPlayerColor { player_id, color } => {
                self.on_set_player_color(player_id, color, &mut fx)
            }
            Command::SetPlayerAvatar { player_id, avatar } => {
                self.on_set_player_avatar(player_id, avatar, &mut fx)
            }
            Command::SetPlayerProfile { player_id, profile } => {
                self.on_set_player_profile(player_id, profile, &mut fx)
            }
            Command::AssignSeat { seat, occupant } => self.on_assign_seat(seat, occupant, &mut fx),
            Command::BindController {
                player_id,
                controller,
            } => {
                if self
                    .seats
                    .iter()
                    .any(|s| s.occupant.player_id() == Some(player_id))
                {
                    for seat in &mut self.seats {
                        if seat.occupant.player_id() != Some(player_id)
                            && seat.controller.as_deref() == Some(&controller)
                        {
                            seat.controller = None;
                        }
                    }
                }
                if let Some(seat) = self
                    .seats
                    .iter_mut()
                    .find(|s| s.occupant.player_id() == Some(player_id))
                {
                    seat.controller = Some(controller);
                    self.presence.entry(player_id).or_insert((
                        std::time::Duration::ZERO,
                        gamenight_protocol::PresenceState::Active,
                    ));
                    self.rewarm_if_misfit(&mut fx);
                    fx.push(Effect::StateChanged);
                } else {
                    fx.push(Effect::Reject {
                        reason: "unknown seated player".into(),
                    });
                }
            }
            Command::SwapSeats { a, b } => self.on_swap_seats(a, b, &mut fx),
            Command::SetCouchPosition {
                player_id,
                position,
            } => self.on_set_couch_position(player_id, position, &mut fx),
            Command::SetPlaylist { entries } => self.on_set_playlist(entries, &mut fx),
            Command::MovePlaylistEntry { expected, from, to } => {
                if self.playlist.snapshot() != expected
                    || from >= expected.entries.len()
                    || to >= expected.entries.len()
                {
                    fx.push(Effect::Reject {
                        reason: "playlist changed or invalid position; refresh and try again"
                            .into(),
                    });
                } else if from == to {
                    fx.push(Effect::StateChanged);
                } else {
                    // Which entries players queued themselves, moved along.
                    let start = self.playlist.upcoming_start();
                    let queue_end = start + self.playlist.queued();
                    let mut picked: Vec<bool> = (0..expected.entries.len())
                        .map(|index| index >= start && index < queue_end)
                        .collect();
                    picked.remove(from);
                    let mut entries = expected.entries;
                    let entry = entries.remove(from);
                    entries.insert(to, entry);
                    // Track entries by their old index, including repeated games.
                    let remap = |index: usize| {
                        if index == from {
                            to
                        } else if from < to && index > from && index <= to {
                            index - 1
                        } else if to < from && index >= to && index < from {
                            index + 1
                        } else {
                            index
                        }
                    };
                    self.playlist.set_entries(entries);
                    if let Some(current) = expected.current {
                        self.playlist.set_current(remap(current));
                    }
                    // A game moved into (or right under) the player queue
                    // joins it; one moved out of it becomes autoplay.
                    let start = self.playlist.upcoming_start();
                    picked.insert(to, true);
                    let run =
                        |picked: &[bool]| picked.iter().skip(start).take_while(|p| **p).count();
                    if to < start || to >= start + run(&picked) {
                        picked[to] = false;
                    }
                    self.playlist.set_queued(run(&picked));
                    if let Some(active) = &mut self.active {
                        active.playlist_index = remap(active.playlist_index);
                    }
                    if let Some(warm) = &mut self.warm {
                        warm.playlist_index = remap(warm.playlist_index);
                    }
                    self.next_up = None;
                    if self
                        .warm
                        .as_ref()
                        .is_some_and(|warm| Some(warm.playlist_index) != self.warm_target())
                    {
                        self.dispose_warm(&mut fx);
                    }
                    self.maybe_warm(&mut fx);
                    fx.push(Effect::StateChanged);
                }
            }
            Command::RemovePlaylistEntry { expected, index } => {
                if self.playlist.snapshot() != expected || index >= expected.entries.len() {
                    fx.push(Effect::Reject {
                        reason: "playlist changed or invalid position; refresh and try again"
                            .into(),
                    });
                } else {
                    let start = self.playlist.upcoming_start();
                    let queued = self.playlist.queued();
                    let mut entries = expected.entries;
                    entries.remove(index);
                    self.dispose_warm(&mut fx);
                    self.next_up = None;
                    self.playlist.set_entries(entries);
                    if let Some(current) = expected.current.filter(|current| *current != index) {
                        let current = current - usize::from(current > index);
                        self.playlist.set_current(current);
                        let in_queue = index >= start && index < start + queued;
                        self.playlist.set_queued(queued - usize::from(in_queue));
                        if let Some(active) = &mut self.active {
                            active.playlist_index = current;
                        }
                    }
                    // Keep its successor up next even when the current case
                    // itself is removed from the middle of the shelf.
                    if expected.current == Some(index) && !self.playlist.is_empty() {
                        self.next_up = Some(index % self.playlist.entries().len());
                    }
                    // Removing the current case never interrupts its live game.
                    self.maybe_warm(&mut fx);
                    fx.push(Effect::StateChanged);
                }
            }
            Command::Next => {
                self.pending_transition = true;
                self.try_transition(&mut fx);
                fx.push(Effect::StateChanged);
            }
            Command::PlayNext { game } => self.on_play_next(game, &mut fx),
            Command::QueueNext { game } => self.select_next(game, false, &mut fx),
            Command::QueueGame { game, first } => self.enqueue(game, first, &mut fx),
            Command::Pause => self.on_pause(&mut fx),
            Command::Resume => self.on_resume(&mut fx),
            Command::OverlayOpened => self.on_overlay_opened(&mut fx),
            Command::OverlayClosed => self.on_overlay_closed(&mut fx),
            Command::RequestStart { game } => self.on_request_start(game, &mut fx),
            Command::Vote { player_id, option } => self.on_vote(player_id, option, &mut fx),
            Command::SessionReady { session } => self.on_session_ready(session, &mut fx),
            Command::SessionProgress {
                session,
                percent,
                label,
            } => self.on_session_progress(session, percent, label, &mut fx),
            Command::SessionFinished { session } => self.on_session_finished(session, &mut fx),
            Command::Performance {
                game,
                session,
                sample,
            } => {
                if let Some(active) = self.active.as_mut().filter(|s| {
                    s.id == session && s.game == game && s.phase == SessionPhase::Running
                }) {
                    if sample.valid()
                        && active.diagnostics.performance.as_ref().is_none_or(|p| {
                            sample.frames > p.frames
                                && sample.elapsed_us > p.elapsed_us
                                && sample.slow_frames >= p.slow_frames
                                && sample.max_frame_us >= p.max_frame_us
                        })
                    {
                        active.diagnostics.performance = Some(sample);
                    } else {
                        fx.push(Effect::Reject {
                            reason: "invalid or stale performance sample".into(),
                        });
                    }
                } else {
                    fx.push(Effect::Reject {
                        reason: "performance for another or inactive session".into(),
                    });
                }
            }
            Command::InstallProgress { status } => self.on_install_progress(status, &mut fx),
            Command::NowPlaying { track } => self.on_now_playing(track, &mut fx),
            Command::MediaControl { action } => self.on_media_control(action, &mut fx),
            Command::SetGameVolume { volume } => self.on_set_game_volume(volume, &mut fx),
            Command::DeclareSettings { game, settings } => {
                self.on_declare_settings(game, settings, &mut fx)
            }
            Command::ControlSettings {
                game,
                session,
                expected_revision,
                player_id,
                action,
                values,
            } => self.on_control_settings(
                game,
                session,
                expected_revision,
                player_id,
                action,
                values,
                &mut fx,
            ),
            Command::SetSetting { game, key, value } => {
                self.on_set_setting(game, key, value, &mut fx)
            }
            Command::SetPlayerSetting {
                game,
                player_id,
                key,
                value,
            } => self.on_set_player_setting(game, player_id, key, value, &mut fx),
            Command::SavePlayerData {
                game,
                player_id,
                data,
                expected_revision,
            } => self.on_save_player_data(game, player_id, data, expected_revision, &mut fx),
            Command::PlayerStoreSynced { settings, data } => {
                self.on_player_store_synced(settings, data, &mut fx)
            }
        }
        self.refresh_autoplay(&mut fx);
        if fx.iter().any(|e| matches!(e, Effect::StateChanged)) {
            self.refit_active_roster();
            self.sync_active_players(&mut fx);
            self.presence
                .retain(|id, _| self.players.iter().any(|p| p.id == *id));
            let sessions: HashSet<_> = self
                .active
                .iter()
                .chain(self.warm.iter())
                .map(|s| s.id)
                .collect();
            self.participation.retain(|id, _| sessions.contains(id));
            self.send_participation(&mut fx);
        }
        self.sync_lobby_focus(&mut fx);
        fx
    }

    fn presence_snapshot(&self) -> Vec<gamenight_protocol::PlayerPresence> {
        self.players
            .iter()
            .filter_map(|p| {
                self.presence
                    .get(&p.id)
                    .map(|(_, state)| gamenight_protocol::PlayerPresence {
                        player_id: p.id,
                        state: *state,
                    })
            })
            .collect()
    }

    /// Tell the active game when its players changed name, colour, face or
    /// profile. Those are details of the same people in the same seats, so
    /// the match keeps going: only joins, leaves and seat changes are a
    /// roster change (see `on_overlay_closed`).
    fn sync_active_players(&mut self, fx: &mut Vec<Effect>) {
        let Some(active) = &self.active else {
            return;
        };
        let players: Vec<Player> = self
            .active_players
            .iter()
            .map(|old| {
                self.players
                    .iter()
                    .find(|p| p.id == old.id)
                    .unwrap_or(old)
                    .clone()
            })
            .collect();
        let profiles = self.profiles_of(&players);
        if players == self.active_players && profiles == self.active_profiles {
            return;
        }
        fx.push(Effect::ToGame {
            game: active.game.clone(),
            session: active.id,
            command: GameCommand::PlayersUpdated {
                players: players.clone(),
            },
        });
        self.active_players = players;
        self.active_profiles = profiles;
    }

    fn profiles_of(&self, players: &[Player]) -> HashMap<PlayerId, String> {
        players
            .iter()
            .filter_map(|p| self.profiles.get(&p.id).map(|v| (p.id, v.clone())))
            .collect()
    }

    /// Keep an opted-in round's roster in step with the party without
    /// taking anyone new in: people who left lose their seat, people who
    /// traded controllers keep playing on their new one. Newcomers wait for
    /// the next round unless the game takes instant joins (then
    /// `send_participation` hands it the whole party).
    fn refit_active_roster(&mut self) {
        let Some(active) = &self.active else {
            return;
        };
        if self.participation.get(&active.id) != Some(&false) {
            return;
        }
        let playing: HashSet<PlayerId> = self.active_players.iter().map(|p| p.id).collect();
        let was_ai: HashSet<u8> = self
            .active_seats
            .iter()
            .filter(|s| s.occupant == SeatOccupant::Ai)
            .map(|s| s.index)
            .collect();
        let mut seats = self.seats_for(&active.game);
        for seat in &mut seats {
            let keep = match seat.occupant.player_id() {
                Some(id) => playing.contains(&id),
                None => seat.occupant != SeatOccupant::Ai || was_ai.contains(&seat.index),
            };
            if !keep {
                seat.occupant = SeatOccupant::Empty;
            }
        }
        self.active_seats = seats;
        let here = self.playing();
        self.active_players
            .retain(|p| here.iter().any(|q| q.id == p.id));
    }

    /// Whether the people still seated in the active round can play it.
    fn active_roster_fits(&self, game: &GameId) -> bool {
        let phones = self.playing_phones();
        let seated = self
            .active_seats
            .iter()
            .any(|s| s.occupant.player_id().is_some());
        seated
            && self
                .library
                .iter()
                .find(|m| &m.id == game)
                .is_none_or(|m| m.fits_party(&self.active_seats, &phones))
    }

    fn send_participation(&mut self, fx: &mut Vec<Effect>) {
        for session in self.active.iter().chain(self.warm.iter()) {
            if let Some(instant_join) = self.participation.get(&session.id) {
                // Non-opted-in games keep their prepared roster until next round.
                let live = *instant_join;
                let active = self.active.as_ref().is_some_and(|s| s.id == session.id);
                fx.push(Effect::ToGame {
                    game: session.game.clone(),
                    session: session.id,
                    command: GameCommand::PartyUpdated {
                        seats: if live {
                            self.seats_for(&session.game)
                        } else if active {
                            self.active_seats.clone()
                        } else {
                            self.warm_seats.clone()
                        },
                        players: self.playing(),
                        presence: self.presence_snapshot(),
                    },
                });
            }
        }
        if self
            .active
            .as_ref()
            .is_some_and(|s| self.participation.get(&s.id) == Some(&true))
        {
            self.active_seats = self.seats_for(&self.active.as_ref().unwrap().game);
            self.active_players = self.playing();
        }
    }

    fn on_controller_input(
        &mut self,
        game: Option<GameId>,
        session: Option<SessionId>,
        controller: String,
        fx: &mut Vec<Effect>,
    ) {
        // Only the foreground session may report input; warm games cannot wake
        // or join players. Controller identifiers stay bounded and canonical.
        let Some(ordinal) = controller
            .strip_prefix("ordinal:")
            .and_then(|v| v.parse::<u8>().ok())
        else {
            return;
        };
        let controller = format!("ordinal:{ordinal}");
        if let Some(game) = game {
            if !self.active.as_ref().is_some_and(|s| {
                Some(s.id) == session
                    && s.game == game
                    && s.phase == SessionPhase::Running
                    && !self.overlay_open
                    && self.participation.contains_key(&s.id)
            }) {
                return;
            }
        } else if session.is_some() {
            return;
        }
        // Activity alone never seats anyone: a stray stick or button in a
        // game only shows the join hint; A joins (`ControllerJoin`).
        let player = self
            .seats
            .iter()
            .find(|s| s.controller.as_deref() == Some(&controller))
            .and_then(|s| s.occupant.player_id());
        if let Some(id) = player {
            use gamenight_protocol::PresenceState::Active;
            let previous = self
                .presence
                .insert(id, (std::time::Duration::ZERO, Active));
            if previous.is_none_or(|(_, state)| state != Active) {
                fx.push(Effect::StateChanged);
            }
        }
    }

    fn on_controller_join(&mut self, controller: String, fx: &mut Vec<Effect>) {
        let Some(ordinal) = controller
            .strip_prefix("ordinal:")
            .and_then(|v| v.parse::<u8>().ok())
        else {
            return;
        };
        let controller = format!("ordinal:{ordinal}");
        let holder = self
            .seats
            .iter()
            .find(|s| s.controller.as_deref() == Some(&controller))
            .and_then(|s| s.occupant.player_id());
        if holder.is_some_and(|id| !self.breaks.contains(&id)) {
            return;
        }
        let can_join = self.active.as_ref().is_some_and(|s| {
            s.phase == SessionPhase::Running
                && !self.overlay_open
                && (self.participation.get(&s.id) != Some(&true)
                    || self
                        .library
                        .iter()
                        .find(|m| m.id == s.game)
                        .and_then(|m| m.max_players)
                        .is_none_or(|max| self.seated_count() < max))
        });
        if !can_join {
            return;
        }
        // Back from a break: A in the game steps back in. Also when their
        // controller switched itself off meanwhile and comes back unknown.
        let back = holder.or_else(|| {
            self.breaks.iter().copied().find(|id| {
                self.seats
                    .iter()
                    .any(|s| s.controller.is_none() && s.occupant.player_id() == Some(*id))
            })
        });
        if let Some(id) = back {
            for seat in &mut self.seats {
                if seat.occupant.player_id() == Some(id) {
                    seat.controller = Some(controller.clone());
                }
            }
            self.on_set_break(id, false, fx);
            return;
        }
        let Some(index) = self
            .seats
            .iter()
            .find(|s| s.occupant.is_empty())
            .map(|s| s.index)
        else {
            return;
        };
        self.on_join(
            format!("Player {}", index + 1),
            Some(index),
            None,
            None,
            Vec::new(),
            fx,
        );
        let seat = &mut self.seats[index as usize];
        seat.controller = Some(controller);
        let player = seat.occupant.player_id();
        self.rewarm_if_misfit(fx);
        if let Some(id) = player {
            self.presence.insert(
                id,
                (
                    std::time::Duration::ZERO,
                    gamenight_protocol::PresenceState::Active,
                ),
            );
            fx.push(Effect::StateChanged);
        }
    }

    fn tick_presence(&mut self, elapsed: std::time::Duration, fx: &mut Vec<Effect>) {
        // Legacy games cannot report activity, so their matches do not age AFK
        // clocks. Paused matches also leave the party's clocks alone.
        if !self.overlay_open
            && self.active.as_ref().is_some_and(|s| {
                s.phase != SessionPhase::Running || !self.participation.contains_key(&s.id)
            })
        {
            return;
        }
        use gamenight_protocol::PresenceState::*;
        let mut changed = false;
        for (idle, state) in self.presence.values_mut() {
            *idle = idle.saturating_add(elapsed);
            let next = if idle.as_secs() >= 75 {
                Sleeping
            } else if idle.as_secs() >= 60 {
                Warning
            } else {
                Active
            };
            changed |= next != *state;
            *state = next;
        }
        if changed {
            fx.push(Effect::StateChanged);
            if let Some(decision) = self.vote.reevaluate(&self.voters()) {
                self.apply_vote_decision(decision, fx);
            }
        }
    }

    /// Notifies the lobby game whenever whether it has the couch's
    /// attention actually changes — checked after every command rather than
    /// threaded through each of the several places `active` can change
    /// (a fresh transition, a crash rolling back to nothing warm, ...), so
    /// there's exactly one place this can drift from reality.
    fn sync_lobby_focus(&mut self, fx: &mut Vec<Effect>) {
        let Some(lobby_game) = self.lobby_game.clone() else {
            return;
        };
        // Nothing running, or the party called up the overlay: either way the
        // lobby is what the couch should be looking at. Without the overlay
        // half there is no way back from a running game short of ending it —
        // the active game keeps the screen, and "show me the party" has
        // nothing to show on.
        let should_be_focused = self.active.is_none() || self.overlay_open;
        if should_be_focused != self.lobby_focused {
            self.lobby_focused = should_be_focused;
            fx.push(Effect::LobbyFocus {
                game: lobby_game,
                active: should_be_focused,
            });
        }
    }

    // -- read model ---------------------------------------------------------

    pub fn snapshot(&self) -> PartySnapshot {
        PartySnapshot {
            back_menu: None,
            onboarding_error: None,
            game_issues: Vec::new(),
            companions: Vec::new(),
            commands: Vec::new(),
            actions: Vec::new(),
            update_ready: None,
            lobbies: Vec::new(),
            activity: Vec::new(),
            presence: self.presence_snapshot(),
            phones: self.party_phones(),
            players: self.players.clone(),
            seats: self.seats.clone(),
            on_break: self.breaks.clone(),
            playlist: self.playlist.snapshot(),
            active_session: self.active.as_ref().map(Session::info),
            warm_session: self.warm.as_ref().map(Session::info),
            next_game_index: self
                .warm
                .as_ref()
                .map(|w| w.playlist_index)
                .or_else(|| self.warm_target()),
            start_pending: self.pending_transition,
            // What we're heading for, so screens can say "starting" rather
            // than either lying about readiness or claiming an empty shelf.
            warming: self.warm.as_ref().map_or_else(
                || {
                    self.warm_target()
                        .and_then(|i| self.playlist.get(i))
                        // One process, one session: `maybe_warm` refuses to
                        // warm the game that is already playing, so naming it
                        // here parks the lobby's screen on "LOADING…" for a
                        // game the party is in the middle of — forever, since
                        // nothing is actually loading. On a short shelf the
                        // rotation target *is* the active game, so this is the
                        // common case, not an edge one.
                        .filter(|entry| self.active.as_ref().map(|a| &a.game) != Some(&entry.game))
                        .cloned()
                },
                |_| None,
            ),
            history: self.history.clone(),
            vote: self.vote.snapshot(),
            overlay_open: self.overlay_open,
            library: self.library.clone(),
            connected_games: {
                let mut games: Vec<_> = self.connected_games.iter().cloned().collect();
                games.sort_by(|a, b| a.0.cmp(&b.0));
                games
            },
            installs: self.installs.clone(),
            now_playing: self.now_playing.clone(),
            game_volume: self.game_volume,
            settings: {
                let mut settings = self.settings.clone();
                settings.sort_by(|a, b| a.game.0.cmp(&b.game.0));
                for entry in &mut settings {
                    entry.players = self
                        .players
                        .iter()
                        .filter_map(|p| self.player_settings(&entry.game, p.id).map(|v| (p.id, v)))
                        .collect();
                }
                settings
            },
        }
    }

    /// The session in front of the party, if any: its game, id and phase.
    pub fn active_session(&self) -> Option<(&GameId, SessionId, SessionPhase)> {
        self.active.as_ref().map(|s| (&s.game, s.id, s.phase))
    }

    /// The warm game, once it is loaded and waiting to be started.
    pub fn warm_ready_game(&self) -> Option<&GameId> {
        self.warm
            .as_ref()
            .filter(|w| w.phase == SessionPhase::Ready)
            .map(|w| &w.game)
    }

    /// The lobby is on screen, so the host may restart without pulling
    /// anyone out of a game. Games stay active (paused) behind the lobby
    /// after a round, so a paused game here counts as between games; warm
    /// games are only preloaded. Both are stopped by a restart.
    pub fn between_games(&self) -> bool {
        self.overlay_open
            || self.active.as_ref().is_none_or(|session| {
                matches!(
                    session.info().phase,
                    SessionPhase::Finished | SessionPhase::Disposed
                )
            })
    }

    /// Nobody on the couch has touched a controller for a while: every
    /// player is asleep, or nobody is seated.
    pub fn couch_idle(&self) -> bool {
        self.players.iter().all(|player| {
            self.presence
                .get(&player.id)
                .is_none_or(|(_, state)| *state == gamenight_protocol::PresenceState::Sleeping)
        })
    }

    /// Everything [`PartyCarry`] keeps across a host restart.
    pub fn carry(&self) -> PartyCarry {
        PartyCarry {
            players: self.players.clone(),
            preferred_colors: self.preferred_colors.clone(),
            profiles: self.profiles.clone(),
            player_settings: self.player_settings.clone(),
            player_data: self.player_data.clone(),
            seats: self.seats.clone(),
            on_break: self.breaks.clone(),
            playlist: self.playlist.entries()[self
                .playlist
                .upcoming_start()
                .min(self.playlist.entries().len())..]
                .to_vec(),
            queued: self.playlist.queued(),
            history: self.history.clone(),
            settings: self.settings.clone(),
            activity: Vec::new(),
            quiet_secs: self.quiet.as_secs(),
        }
    }

    /// Put a carried party back, keeping player ids so phones and lobbies
    /// that remember an id still point at the same person. Only for a fresh
    /// night: call before any game connects.
    pub fn restore(&mut self, carry: PartyCarry) -> Vec<Effect> {
        let mut seats = carry.seats;
        for (index, seat) in seats.iter_mut().enumerate() {
            seat.index = index as u8;
            if seat
                .occupant
                .player_id()
                .is_some_and(|id| !carry.players.iter().any(|p| p.id == id))
            {
                seat.occupant = SeatOccupant::Empty;
            }
        }
        if !seats.is_empty() {
            self.seats = seats;
        }
        self.players = carry.players;
        self.breaks = carry.on_break;
        self.breaks
            .retain(|id| self.players.iter().any(|p| p.id == *id));
        self.quiet = std::time::Duration::from_secs(carry.quiet_secs);
        self.arrange_couch(None);
        self.preferred_colors = carry.preferred_colors;
        self.profiles = carry.profiles;
        for (owner, games) in carry.player_settings {
            self.player_settings.entry(owner).or_insert(games);
        }
        for (owner, games) in carry.player_data {
            self.player_data.entry(owner).or_insert(games);
        }
        self.profiles
            .retain(|id, _| self.players.iter().any(|p| p.id == *id));
        self.playlist.set_entries(carry.playlist);
        self.playlist.set_queued(carry.queued);
        self.history = carry.history;
        self.settings = carry.settings;
        let mut fx = vec![Effect::StateChanged];
        self.refresh_autoplay(&mut fx);
        self.rewarm_if_misfit(&mut fx);
        fx
    }

    /// The host's background music, if any is playing — chiefly so the daemon
    /// can answer `Effect::MediaControl` without cloning a whole snapshot to
    /// find out which app to talk to.
    pub fn now_playing(&self) -> Option<&NowPlaying> {
        self.now_playing.as_ref()
    }

    /// The games whose processes the night still needs: the one being
    /// played, the one warming up, and the one it will warm next. A game
    /// process outside this set is idle and may be stopped; a queue of
    /// fifteen games must not mean fifteen games loaded at once.
    pub fn wanted_games(&self) -> Vec<GameId> {
        let mut wanted: Vec<GameId> = Vec::new();
        let target = self
            .warm_target()
            .and_then(|i| self.playlist.get(i))
            .map(|e| e.game.clone());
        for game in self
            .active
            .iter()
            .chain(self.warm.iter())
            .map(|s| s.game.clone())
            .chain(target)
        {
            if !wanted.contains(&game) {
                wanted.push(game);
            }
        }
        wanted
    }

    /// Players who currently hold a seat — the set whose consensus decides votes.
    pub(crate) fn voters(&self) -> Vec<PlayerId> {
        self.seats
            .iter()
            .filter(|s| !self.phone_only(s))
            .filter_map(|s| s.occupant.player_id())
            .filter(|id| !self.breaks.contains(id))
            .filter(|id| {
                !self
                    .presence
                    .get(id)
                    .is_some_and(|(_, state)| *state == gamenight_protocol::PresenceState::Sleeping)
            })
            .collect()
    }

    // -- command handlers ---------------------------------------------------

    fn on_join(
        &mut self,
        name: String,
        preferred: Option<u8>,
        color: Option<String>,
        avatar: Option<String>,
        library: Vec<GameId>,
        fx: &mut Vec<Effect>,
    ) {
        let id = PlayerId::new();
        let guest = avatar.is_none();
        let preference = color.clone();
        let color = color.or_else(|| {
            gamenight_protocol::guest_face::COLORS
                .iter()
                .find(|color| {
                    !self
                        .players
                        .iter()
                        .any(|p| p.color.as_deref() == Some(**color))
                })
                .map(|color| (*color).to_owned())
        });
        let player = Player {
            id,
            name,
            color,
            skin_color: guest.then(|| {
                gamenight_protocol::guest_face::SKINS[id.0.as_bytes()[5] as usize % 6].to_owned()
            }),
            avatar: avatar
                .or_else(|| Some(gamenight_protocol::guest_face::avatar(id.0.as_bytes()).encode())),
            library,
            profile_key: None,
            couch: None,
        };
        // Walk in, grab a controller, press A: your preferred seat if it's
        // free, otherwise the first free seat.
        let seat = preferred
            .and_then(|i| self.seats.get(usize::from(i)))
            .filter(|s| s.occupant.is_empty())
            .map(|s| s.index)
            .or_else(|| {
                self.seats
                    .iter()
                    .find(|s| s.occupant.is_empty())
                    .map(|s| s.index)
            });
        if let Some(index) = seat {
            self.seats[usize::from(index)].occupant = SeatOccupant::Local {
                player_id: player.id,
            };
        }
        self.players.push(player);
        self.arrange_couch(None);
        if let Some(color) = preference {
            self.preferred_colors.insert(id, color.to_ascii_lowercase());
        }
        self.assign_player_colors();
        fx.push(Effect::StateChanged);
        // A new seat may make the warm game a bad fit — or be the very first
        // thing that lets us warm anything at all.
        self.rewarm_if_misfit(fx);
    }

    fn on_set_player_avatar(&mut self, player_id: PlayerId, avatar: String, fx: &mut Vec<Effect>) {
        if let Some(player) = self.players.iter_mut().find(|p| p.id == player_id) {
            player.avatar = Some(avatar);
            fx.push(Effect::StateChanged);
        } else {
            fx.push(Effect::Reject {
                reason: format!("no such player: {:?}", player_id.0),
            });
        }
        self.rewarm_if_misfit(fx);
    }

    fn on_swap_seats(&mut self, a: u8, b: u8, fx: &mut Vec<Effect>) {
        let (a, b) = (usize::from(a), usize::from(b));
        if a >= self.seats.len() || b >= self.seats.len() {
            fx.push(Effect::Reject {
                reason: format!("no such seats to swap: {a}, {b}"),
            });
            return;
        }
        // People trade controllers; the seats (and their hardware) stay put.
        let occ_a = self.seats[a].occupant.clone();
        let occ_b = std::mem::replace(&mut self.seats[b].occupant, occ_a);
        self.seats[a].occupant = occ_b;
        fx.push(Effect::StateChanged);
        // Two people trading controllers means seat 0 is now a different
        // person — the warm session was prepared for the old arrangement.
        self.rewarm_if_misfit(fx);
    }

    fn on_set_couch_position(&mut self, player_id: PlayerId, position: u8, fx: &mut Vec<Effect>) {
        if !self.players.iter().any(|p| p.id == player_id) {
            fx.push(Effect::Reject {
                reason: "unknown player".into(),
            });
            return;
        }
        let before: Vec<_> = self.players.iter().map(|p| p.couch).collect();
        self.arrange_couch(Some((player_id, position)));
        if self.players.iter().map(|p| p.couch).ne(before) {
            fx.push(Effect::StateChanged);
            // The same people in the same seats: the active game hears it as
            // `players_updated`, a warm one is prepared again.
            self.rewarm_if_misfit(fx);
        }
    }

    /// Give every player a distinct couch position, left to right, keeping
    /// the current order; newcomers sit down on the right. `moving` takes
    /// one player out and sits them down at that position.
    fn arrange_couch(&mut self, moving: Option<(PlayerId, u8)>) {
        let mut order: Vec<usize> = (0..self.players.len()).collect();
        order.sort_by_key(|&i| (self.players[i].couch.unwrap_or(u8::MAX), i));
        if let Some((id, position)) = moving {
            if let Some(at) = order.iter().position(|&i| self.players[i].id == id) {
                let index = order.remove(at);
                order.insert(usize::from(position).min(order.len()), index);
            }
        }
        for (place, i) in order.into_iter().enumerate() {
            self.players[i].couch = u8::try_from(place).ok();
        }
    }

    fn on_overlay_opened(&mut self, fx: &mut Vec<Effect>) {
        if !self.overlay_open {
            self.overlay_open = true;
            // Opening the party pauses the game — but only a running one, and
            // we remember it was us so closing can undo it.
            if let Some(s) = &mut self.active {
                if s.phase == SessionPhase::Running {
                    s.advance(SessionPhase::Paused).expect("checked");
                    self.overlay_paused = true;
                    fx.push(Effect::ToGame {
                        game: s.game.clone(),
                        session: s.id,
                        command: GameCommand::Pause,
                    });
                }
            }
        }
        fx.push(Effect::StateChanged);
    }

    fn on_overlay_closed(&mut self, fx: &mut Vec<Effect>) {
        // Prepare is the roster boundary. Restart a paused round when seats
        // changed, instead of resuming a game that cannot see the new player.
        // A new name, colour, face or profile is not a roster change: the
        // game gets `players_updated` and the round goes on.
        if let Some(active) = &self.active {
            // A game that declared `participation` hears joins and leaves
            // as `party_updated` and keeps playing (Joep 2026-12-10: kicking
            // someone mid-race made Space Racer load from scratch). Only a
            // round that nobody can play any more ends. A legacy game cannot
            // see roster changes, so it still gets a fresh round, except
            // over a break: the others play on (Joep, 24 December 2026).
            let stale = if self.participation.contains_key(&active.id) {
                !self.active_roster_fits(&active.game)
            } else {
                let people = |players: &[Player]| -> Vec<Player> {
                    let mut players = players.to_vec();
                    players.retain(|p| !self.excused.contains(&p.id));
                    players
                };
                without(self.active_seats.clone(), &self.excused)
                    != without(self.seats_for(&active.game), &self.excused)
                    || !same_people(&people(&self.active_players), &people(&self.players))
            };
            if self.overlay_open && self.overlay_paused && stale {
                let game = active.game.clone();
                let fits = self.game_fits_party(&active.game);
                self.dispose_warm(fx);
                self.dispose_active(fx);
                if fits {
                    self.on_play_next(game, fx);
                }
                self.pending_transition = true;
                self.maybe_warm(fx);
                self.try_transition(fx);
                fx.push(Effect::StateChanged);
                return;
            }
        }
        if self.overlay_open {
            self.overlay_open = false;
            // Only undo our own pause; an explicit pause stays paused.
            if self.overlay_paused {
                self.overlay_paused = false;
                if let Some(s) = &mut self.active {
                    if s.phase == SessionPhase::Paused {
                        s.advance(SessionPhase::Running).expect("checked");
                        fx.push(Effect::ToGame {
                            game: s.game.clone(),
                            session: s.id,
                            command: GameCommand::Resume,
                        });
                    }
                }
            }
        }
        fx.push(Effect::StateChanged);
    }

    /// Somebody switched to `game`'s window. Whatever the party's plan was,
    /// this is what they want now.
    ///
    /// Deliberately narrow: it can start a game that is already warm and it
    /// can resume the one that's paused. It will not launch anything, warm
    /// anything, or reorder the playlist — a stray focus event (the window
    /// server hands focus around for all sorts of reasons) should never be
    /// able to change the night's plan, only to act on a session that is
    /// already sitting there ready to go.
    fn on_request_start(&mut self, game: GameId, fx: &mut Vec<Effect>) {
        // Already the game on screen: the only question is whether it's
        // paused, in which case reaching for it means "back in".
        if self.active.as_ref().is_some_and(|a| a.game == game) {
            // Same reasoning as closing the overlay — and the same guard:
            // only undo a pause the overlay caused. A deliberately paused
            // night stays paused.
            if self.overlay_open || self.overlay_paused {
                self.on_overlay_closed(fx);
            }
            return;
        }
        // The warm session, ready and waiting to be asked for. That's a
        // transition, exactly as if the party had pressed Next.
        if self
            .warm
            .as_ref()
            .is_some_and(|w| w.game == game && w.phase == SessionPhase::Ready)
        {
            // Reaching for a game while the overlay is up is still reaching
            // for the game: close it, or the transition would be immediately
            // paused again by an overlay nobody is looking at.
            if self.overlay_open {
                self.overlay_open = false;
                self.overlay_paused = false;
            }
            self.pending_transition = true;
            self.try_transition(fx);
            fx.push(Effect::StateChanged);
        }
    }

    /// The evening is over without anyone saying so: stop any game and let
    /// everyone leave, so a room left on for days does not look occupied.
    fn close_room(&mut self, fx: &mut Vec<Effect>) {
        if self.players.is_empty() && self.active.is_none() {
            return;
        }
        self.dispose_warm(fx);
        self.dispose_active(fx);
        self.pending_transition = false;
        self.overlay_open = false;
        for player in self.players.iter().map(|p| p.id).collect::<Vec<_>>() {
            self.on_leave(player, fx);
            self.presence.remove(&player);
        }
        fx.push(Effect::RoomClosed);
        fx.push(Effect::StateChanged);
    }

    fn on_set_break(&mut self, player_id: PlayerId, on: bool, fx: &mut Vec<Effect>) {
        if !self.players.iter().any(|p| p.id == player_id) {
            fx.push(Effect::Reject {
                reason: "unknown player".into(),
            });
            return;
        }
        if self.breaks.contains(&player_id) == on {
            return;
        }
        if on {
            self.breaks.push(player_id);
            self.excused.insert(player_id);
            // They may have been the lone holdout.
            if let Some(decision) = self.vote.reevaluate(&self.voters()) {
                self.apply_vote_decision(decision, fx);
            }
        } else {
            self.breaks.retain(|id| *id != player_id);
        }
        fx.push(Effect::StateChanged);
        self.rewarm_if_misfit(fx);
    }

    /// Who games leave out: everyone on a break. With the whole party on a
    /// break the last one to sit down stays in, so the paused round is still
    /// there when they get up.
    fn away(&self) -> HashSet<PlayerId> {
        let everyone = self.players.iter().all(|p| self.breaks.contains(&p.id));
        let kept = usize::from(everyone && !self.breaks.is_empty());
        self.breaks[..self.breaks.len() - kept]
            .iter()
            .copied()
            .collect()
    }

    /// The party as games see it: without the people on a break.
    fn playing(&self) -> Vec<Player> {
        let away = self.away();
        let mut players = self.players.clone();
        players.retain(|p| !away.contains(&p.id));
        players
    }

    fn playing_seats(&self) -> Vec<Seat> {
        without(self.seats.clone(), &self.away())
    }

    fn playing_phones(&self) -> Vec<PlayerId> {
        let away = self.away();
        let mut phones = self.party_phones();
        phones.retain(|id| !away.contains(id));
        phones
    }

    fn on_leave(&mut self, player_id: PlayerId, fx: &mut Vec<Effect>) {
        self.players.retain(|p| p.id != player_id);
        self.breaks.retain(|id| *id != player_id);
        self.excused.remove(&player_id);
        self.arrange_couch(None);
        self.preferred_colors.remove(&player_id);
        self.profiles.remove(&player_id);
        self.player_settings
            .remove(&format!("party:{}", player_id.0));
        self.player_data.remove(&format!("party:{}", player_id.0));
        self.assign_player_colors();
        for seat in &mut self.seats {
            if seat.occupant.player_id() == Some(player_id) {
                seat.occupant = SeatOccupant::Empty;
            }
        }
        // If the leaver was the lone holdout, the vote may now be unanimous.
        if let Some(decision) = self.vote.reevaluate(&self.voters()) {
            self.apply_vote_decision(decision, fx);
        }
        fx.push(Effect::StateChanged);
        // Someone leaving shrinks the party the same way joining grows it: a
        // four-player game warmed for four is the wrong thing to hand two.
        self.rewarm_if_misfit(fx);
    }

    fn on_set_player_profile(
        &mut self,
        player_id: PlayerId,
        profile: Option<String>,
        fx: &mut Vec<Effect>,
    ) {
        if !self.players.iter().any(|p| p.id == player_id) {
            fx.push(Effect::Reject {
                reason: "unknown player".into(),
            });
            return;
        }
        if profile
            .as_ref()
            .is_some_and(|p| p.is_empty() || p.len() > 200)
        {
            fx.push(Effect::Reject {
                reason: "profile must be 1-200 characters".into(),
            });
            return;
        }
        let changed = match profile {
            Some(profile) => {
                // One person, one player: a profile picked up elsewhere
                // leaves the character it was on.
                self.profiles
                    .retain(|id, p| *id == player_id || *p != profile);
                // What a guest chose tonight stays with them when they sign
                // in, for games their profile has no values for yet.
                if let Some(guest) = self
                    .player_settings
                    .remove(&format!("party:{}", player_id.0))
                {
                    let saved = self.player_settings.entry(profile.clone()).or_default();
                    for (game, values) in guest {
                        saved.entry(game).or_insert(values);
                    }
                    fx.push(Effect::PlayerSettingsStored);
                }
                // Progress made as a guest likewise, for games the profile
                // has nothing saved for.
                if let Some(guest) = self.player_data.remove(&format!("party:{}", player_id.0)) {
                    let saved = self.player_data.entry(profile.clone()).or_default();
                    for (game, data) in guest {
                        if !saved.contains_key(&game) {
                            saved.insert(game.clone(), data);
                            fx.push(Effect::PlayerDataStored {
                                owner: profile.clone(),
                                game: GameId::new(game),
                            });
                        }
                    }
                }
                self.profiles.insert(player_id, profile.clone()) != Some(profile)
            }
            None => self.profiles.remove(&player_id).is_some(),
        };
        if changed {
            self.push_player_settings(None, Some(player_id), fx);
            self.push_player_data(player_id, fx);
            fx.push(Effect::StateChanged);
            self.send_participation(fx);
            // The warm game was prepared without this player's key: prepare
            // it again, as for a rename, so it loads the right save.
            if self.warm.is_some() {
                self.dispose_warm(fx);
                self.maybe_warm(fx);
            }
        }
    }

    /// The controller a running, foreground game may rumble on `seat`, if any.
    pub fn rumble_target(&self, game: &GameId, session: SessionId, seat: u8) -> Option<String> {
        let active = self.active.as_ref()?;
        if active.id != session
            || &active.game != game
            || active.phase != SessionPhase::Running
            || self.overlay_open
        {
            return None;
        }
        self.active_seats
            .iter()
            .find(|s| s.index == seat)
            .and_then(|s| s.controller.clone())
    }

    /// The per-game key a game sees for this player's profile, if any.
    pub fn profile_key(&self, game: &GameId, player: PlayerId) -> Option<String> {
        self.profiles
            .get(&player)
            .map(|profile| gamenight_protocol::profile_key(game, profile))
    }

    fn on_rename_player(&mut self, player_id: PlayerId, name: String, fx: &mut Vec<Effect>) {
        match self.players.iter_mut().find(|p| p.id == player_id) {
            Some(p) => {
                p.name = name;
                fx.push(Effect::StateChanged);
            }
            None => fx.push(Effect::Reject {
                reason: "unknown player".into(),
            }),
        }
        self.rewarm_if_misfit(fx);
    }

    fn on_set_player_color(&mut self, player_id: PlayerId, color: String, fx: &mut Vec<Effect>) {
        if color.len() != 7
            || !color.starts_with('#')
            || !color[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            fx.push(Effect::Reject {
                reason: "invalid player colour".into(),
            });
            return;
        }
        if !self.players.iter().any(|p| p.id == player_id) {
            fx.push(Effect::Reject {
                reason: "unknown player".into(),
            });
            return;
        }
        self.preferred_colors
            .insert(player_id, color.to_ascii_lowercase());
        self.assign_player_colors();
        fx.push(Effect::StateChanged);
        self.rewarm_if_misfit(fx);
    }

    /// Vec order is join order, independent of controller seat or relay arrival.
    /// Reserve preferences first so an automatic fallback cannot steal one.
    fn assign_player_colors(&mut self) {
        // Colours that look alike count as one: a chosen #ff5555 and the
        // palette's #e36c76 are both "red", and only the first may have it.
        let mut used: Vec<String> = Vec::new();
        let taken = |used: &Vec<String>, color: &str| used.iter().any(|u| similar_colors(u, color));
        let mut assigned = HashMap::new();
        for player in &self.players {
            if let Some(color) = self.preferred_colors.get(&player.id) {
                if !taken(&used, color) {
                    used.push(color.clone());
                    assigned.insert(player.id, color.clone());
                }
            }
        }
        for (index, player) in self.players.iter_mut().enumerate() {
            if let Some(color) = assigned.get(&player.id) {
                player.color = Some(color.clone());
                continue;
            }
            let current = player.color.as_ref().map(|c| c.to_ascii_lowercase());
            let color = current
                .filter(|c| !taken(&used, c))
                .or_else(|| {
                    gamenight_protocol::guest_face::COLORS
                        .iter()
                        .find(|c| !taken(&used, c))
                        .map(|c| (*c).to_owned())
                })
                .unwrap_or_else(|| {
                    // More players than the standard palette: remain deterministic.
                    let mut n = index as u32;
                    for _ in 0..4096 {
                        let color = format!("#{:06x}", n.wrapping_mul(0x9e3779) & 0xffffff);
                        if !taken(&used, &color) {
                            return color;
                        }
                        n = n.wrapping_add(1);
                    }
                    format!("#{:06x}", (index as u32).wrapping_mul(0x9e3779) & 0xffffff)
                });
            used.push(color.clone());
            player.color = Some(color);
        }
    }

    fn on_assign_seat(&mut self, seat: u8, occupant: SeatOccupant, fx: &mut Vec<Effect>) {
        if usize::from(seat) >= self.seats.len() {
            fx.push(Effect::Reject {
                reason: format!("no seat {seat}"),
            });
            return;
        }
        if let Some(pid) = occupant.player_id() {
            if !self.players.iter().any(|p| p.id == pid) {
                fx.push(Effect::Reject {
                    reason: "unknown player".into(),
                });
                return;
            }
            // A player occupies at most one seat.
            for s in &mut self.seats {
                if s.occupant.player_id() == Some(pid) {
                    s.occupant = SeatOccupant::Empty;
                }
            }
        }
        self.seats[usize::from(seat)].occupant = occupant;
        fx.push(Effect::StateChanged);
        // Seating a bot, or moving someone, changes who the warm session was
        // prepared for just as much as a join does.
        self.rewarm_if_misfit(fx);
    }

    fn on_set_playlist(&mut self, entries: Vec<PlaylistEntry>, fx: &mut Vec<Effect>) {
        // A new playlist obsoletes whatever was warming for the old one. The
        // active session keeps playing; the new list takes over from the next
        // transition.
        self.dispose_warm(fx);
        self.next_up = None;
        self.playlist.set_entries(entries);
        // Re-anchor the "now playing" pointer in the new list, so the next
        // entry is computed relative to what's actually on screen.
        if let Some(a) = &mut self.active {
            if let Some(i) = self.playlist.position_of(&a.game) {
                a.playlist_index = i;
                self.playlist.set_current(i);
            }
        }
        // A list someone wrote out is what they picked: autoplay only adds
        // to it.
        self.playlist.set_queued(usize::MAX);
        self.maybe_warm(fx);
        fx.push(Effect::StateChanged);
    }

    /// Make `game` the next one up. If it's already in the playlist, aim the
    /// warm slot at it; otherwise insert it right after the current entry.
    fn on_play_next(&mut self, game: GameId, fx: &mut Vec<Effect>) {
        self.select_next(game, true, fx);
    }

    fn select_next(&mut self, game: GameId, start_if_idle: bool, fx: &mut Vec<Effect>) {
        if !self.game_fits_party(&game) {
            fx.push(Effect::Reject {
                reason: "this game cannot fit everyone in the party".into(),
            });
            return;
        }
        self.queue_pick(game, true, fx);
        if !start_if_idle {
            self.pending_transition = false;
        }
        // Queue-only selection must not start an idle night.
        if start_if_idle && self.active.is_none() {
            self.pending_transition = true;
            self.try_transition(fx);
        }
        fx.push(Effect::StateChanged);
    }

    fn enqueue(&mut self, game: GameId, first: bool, fx: &mut Vec<Effect>) {
        if !self.library.iter().any(|m| m.id == game) {
            fx.push(Effect::Reject {
                reason: "unknown game".into(),
            });
            return;
        }
        if self.lobby_game.as_ref() == Some(&game) || !self.game_fits_party(&game) {
            fx.push(Effect::Reject {
                reason: "this game cannot fit everyone in the party".into(),
            });
            return;
        }
        self.queue_pick(game, first, fx);
        self.pending_transition = false;
        fx.push(Effect::StateChanged);
    }

    /// A player picked `game`: it joins the player queue, at the bottom
    /// (first come, first played) or with `first` at the top. It takes the
    /// place of the same game's autoplay entry instead of repeating it, and
    /// a game already in the player queue isn't queued twice.
    fn queue_pick(&mut self, game: GameId, first: bool, fx: &mut Vec<Effect>) {
        let start = self.playlist.upcoming_start();
        let queue_end = start + self.playlist.queued();
        let entries = self.playlist.entries();
        let in_queue = entries
            .get(start..queue_end)
            .and_then(|queue| queue.iter().position(|e| e.game == game));
        if in_queue.is_some() && !first {
            return;
        }
        let title = self
            .library
            .iter()
            .find(|m| m.id == game)
            .map(|m| m.title.clone())
            .unwrap_or_else(|| game.0.clone());
        let mut next: Vec<(Option<usize>, PlaylistEntry)> = entries
            .iter()
            .enumerate()
            .filter(|(index, e)| *index < start || e.game != game)
            .map(|(index, e)| (Some(index), e.clone()))
            .collect();
        let at = if first {
            start
        } else {
            next.iter()
                .position(|(old, _)| old.is_some_and(|old| old >= queue_end))
                .unwrap_or(next.len())
        };
        next.insert(at, (None, PlaylistEntry { game, title }));
        let queued = self.playlist.queued() - usize::from(in_queue.is_some()) + 1;
        // The player queue decides what is next from here on.
        self.next_up = None;
        self.apply_entries(next, queued);
        self.reconcile_warm(fx);
    }

    // -- autoplay -------------------------------------------------------------

    /// The playlist as autoplay wants it, or `None` when it already is: past
    /// games trimmed to the last few, the player queue untouched, autoplay
    /// entries that no longer fit the party (or repeat an earlier upcoming
    /// game) dropped, and recommendations appended until enough playable
    /// games lie ahead.
    fn autoplay_entries(&self) -> Option<Vec<(Option<usize>, PlaylistEntry)>> {
        let entries = self.playlist.entries();
        let start = self.playlist.upcoming_start();
        let queue_end = start + self.playlist.queued();
        let keep_from = self
            .playlist
            .current()
            .map_or(0, |current| current.saturating_sub(PLAYED_KEPT));
        let mut seen = HashSet::new();
        let mut ahead = 0;
        let mut kept = Vec::new();
        for (index, entry) in entries.iter().enumerate().skip(keep_from) {
            if index >= start {
                let playable = self.lobby_game.as_ref() != Some(&entry.game)
                    && self.game_fits_party(&entry.game);
                let fresh = seen.insert(&entry.game);
                if index >= queue_end && !(playable && fresh) {
                    continue;
                }
                ahead += usize::from(playable && fresh);
            }
            kept.push(index);
        }
        // Runs after every command: settle the common case without
        // allocating a new playlist.
        if ahead >= AUTOPLAY_AHEAD && kept.len() == entries.len() {
            return None;
        }
        let seen: HashSet<GameId> = seen.into_iter().cloned().collect();
        let mut next: Vec<_> = kept
            .into_iter()
            .map(|index| (Some(index), entries[index].clone()))
            .collect();
        for meta in self
            .recommendations(&seen)
            .into_iter()
            .take(AUTOPLAY_AHEAD.saturating_sub(ahead))
        {
            next.push((
                None,
                PlaylistEntry {
                    game: meta.id.clone(),
                    title: meta.title.clone(),
                },
            ));
        }
        let unchanged = next.len() == entries.len()
            && next
                .iter()
                .enumerate()
                .all(|(index, (old, _))| *old == Some(index));
        (!unchanged).then_some(next)
    }

    /// Shelf games autoplay may queue, best first: games the host can start
    /// right away before ones it can't launch (yet), then games not played yet
    /// tonight before ones played longest ago (the game on screen last), then
    /// games whose sweet spot is closest to how many are seated, then a
    /// shuffle that changes with every game played, so equal candidates don't
    /// always come up in shelf order. Only games that fit the party, never
    /// the lobby, never one in `exclude`.
    fn recommendations(&self, exclude: &HashSet<GameId>) -> Vec<&GameMeta> {
        let players = self.seated_count();
        let playing = self.active.as_ref().map(|a| &a.game);
        let recency = |game: &GameId| {
            if playing == Some(game) {
                usize::MAX
            } else {
                self.history
                    .iter()
                    .rposition(|g| g == game)
                    .map_or(0, |position| position + 1)
            }
        };
        let shuffle = |game: &GameId| {
            // FNV-1a: stable across runs and platforms, unlike std's hasher.
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for byte in game.0.bytes().chain(self.history.len().to_le_bytes()) {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
            hash
        };
        let mut candidates: Vec<&GameMeta> = self
            .library
            .iter()
            .filter(|m| self.lobby_game.as_ref() != Some(&m.id))
            .filter(|m| !exclude.contains(&m.id) && self.game_fits_party(&m.id))
            .collect();
        candidates.sort_by_key(|m| {
            (
                !self.can_warm(&m.id),
                recency(&m.id),
                m.fit_distance(players),
                shuffle(&m.id),
            )
        });
        candidates
    }

    /// Whether the host can get `game` going: its process is connected, or
    /// the shelf knows how to launch it. Games the shelf doesn't know are
    /// given the benefit of the doubt.
    fn can_warm(&self, game: &GameId) -> bool {
        if self.held_games.contains(game) {
            return false;
        }
        self.connected_games.contains(game)
            || self
                .library
                .iter()
                .find(|m| &m.id == game)
                .is_none_or(|m| m.launch.is_some())
    }

    /// Keep the queue full; see `autoplay_entries`.
    fn refresh_autoplay(&mut self, fx: &mut Vec<Effect>) {
        if let Some(entries) = self.autoplay_entries() {
            self.apply_entries(entries, self.playlist.queued());
            self.reconcile_warm(fx);
            fx.push(Effect::StateChanged);
        }
    }

    /// Replace the playlist with `entries`, each tagged with the index it
    /// had before (`None` for a new one), keeping what plays, what warms and
    /// any explicit next pick pointed at the same entries.
    fn apply_entries(&mut self, entries: Vec<(Option<usize>, PlaylistEntry)>, queued: usize) {
        let mut moved = vec![None; self.playlist.entries().len()];
        for (new, (old, _)) in entries.iter().enumerate() {
            if let Some(old) = old {
                moved[*old] = Some(new);
            }
        }
        let remap = |index: usize| moved.get(index).copied().flatten();
        let current = self.playlist.current().and_then(remap);
        self.playlist
            .set_entries(entries.into_iter().map(|(_, e)| e).collect());
        if let Some(current) = current {
            self.playlist.set_current(current);
        }
        self.playlist.set_queued(queued);
        if let Some(active) = &mut self.active {
            if let Some(index) = remap(active.playlist_index) {
                active.playlist_index = index;
            }
        }
        if let Some(warm) = &mut self.warm {
            // Gone from the playlist: `reconcile_warm` re-aims or disposes it.
            warm.playlist_index = remap(warm.playlist_index).unwrap_or(usize::MAX);
        }
        self.next_up = self.next_up.and_then(remap);
    }

    /// After the playlist changed: keep the warm session if it is still for
    /// what comes next (re-aimed when that game's entry moved), otherwise
    /// replace it.
    fn reconcile_warm(&mut self, fx: &mut Vec<Effect>) {
        let target = self.warm_target();
        if let Some(warm) = &self.warm {
            if Some(warm.playlist_index) != target {
                let same_game =
                    target.filter(|&t| self.playlist.get(t).is_some_and(|e| e.game == warm.game));
                match (same_game, self.warm.as_mut()) {
                    (Some(index), Some(warm)) => warm.playlist_index = index,
                    _ => self.dispose_warm(fx),
                }
            }
        }
        self.maybe_warm(fx);
    }

    fn on_pause(&mut self, fx: &mut Vec<Effect>) {
        match &mut self.active {
            Some(s) if s.phase == SessionPhase::Running => {
                s.advance(SessionPhase::Paused).expect("checked");
                fx.push(Effect::ToGame {
                    game: s.game.clone(),
                    session: s.id,
                    command: GameCommand::Pause,
                });
                fx.push(Effect::StateChanged);
            }
            _ => fx.push(Effect::Reject {
                reason: "nothing running to pause".into(),
            }),
        }
    }

    fn on_resume(&mut self, fx: &mut Vec<Effect>) {
        match &mut self.active {
            Some(s) if s.phase == SessionPhase::Paused => {
                s.advance(SessionPhase::Running).expect("checked");
                // An explicit resume also settles an overlay pause.
                self.overlay_paused = false;
                fx.push(Effect::ToGame {
                    game: s.game.clone(),
                    session: s.id,
                    command: GameCommand::Resume,
                });
                fx.push(Effect::StateChanged);
            }
            _ => fx.push(Effect::Reject {
                reason: "nothing paused to resume".into(),
            }),
        }
    }

    fn on_vote(&mut self, player_id: PlayerId, option: VoteOption, fx: &mut Vec<Effect>) {
        let voters = self.voters();
        if let Some(decision) = self.vote.place(player_id, option, &voters) {
            self.apply_vote_decision(decision, fx);
        }
        fx.push(Effect::StateChanged);
    }

    fn apply_vote_decision(&mut self, decision: VoteOption, fx: &mut Vec<Effect>) {
        match decision {
            VoteOption::Replay => {
                // A replay is a brand-new session of the game we just played.
                if let Some(game) = self.active.as_ref().map(|a| a.game.clone()) {
                    self.on_play_next(game, fx);
                }
                self.pending_transition = true;
                self.try_transition(fx);
            }
            VoteOption::NextGame | VoteOption::Skip => {
                self.pending_transition = true;
                self.try_transition(fx);
            }
            VoteOption::Quit => {
                self.dispose_warm(fx);
                self.dispose_active(fx);
                self.pending_transition = false;
                fx.push(Effect::PartyOver);
            }
        }
    }

    /// Record how far along a warming game says it is, so the lobby can show
    /// the party something truthful while they wait. Only the warm session
    /// reports — once it's active there is nothing left to load, and a stale
    /// number on screen is worse than none.
    fn on_session_progress(
        &mut self,
        session: SessionId,
        percent: u8,
        label: Option<String>,
        fx: &mut Vec<Effect>,
    ) {
        let Some(warm) = self.warm.as_mut().filter(|w| w.id == session) else {
            // Not a rejection worth surfacing: progress for a session that
            // just started or was disposed is a normal race, not an error.
            return;
        };
        let percent = percent.min(100);
        if warm.progress == Some(percent) && warm.progress_label == label {
            return; // nothing changed; don't wake every screen up for it
        }
        warm.progress = Some(percent);
        warm.progress_label = label;
        fx.push(Effect::StateChanged);
    }

    /// Record what the background installer is doing with one game, so the
    /// lobby can show the party a game arriving before it is playable.
    ///
    /// Ordering is by state, not arrival: whatever is actually moving leads,
    /// then the queue, then the finished and failed. A screen that shows only
    /// one line then shows the right one without knowing any of this.
    fn on_install_progress(&mut self, status: InstallStatus, fx: &mut Vec<Effect>) {
        let percent = status.percent.map(|p| p.min(100));
        let status = InstallStatus { percent, ..status };

        match self.installs.iter_mut().find(|i| i.game == status.game) {
            // Same report twice is the common case while a download ticks
            // along inside one percent — dropping it keeps the broadcast
            // rate tied to visible change rather than to chunk size.
            Some(existing) if *existing == status => return,
            Some(existing) => *existing = status,
            None => self.installs.push(status),
        }

        self.installs.sort_by_key(|i| match i.state {
            InstallState::Downloading | InstallState::Verifying | InstallState::Extracting => 0,
            InstallState::Queued => 1,
            InstallState::Installed => 2,
            InstallState::Failed => 3,
        });
        fx.push(Effect::StateChanged);
    }

    /// Record whatever the host has on in the background.
    ///
    /// Only a real change broadcasts. The watcher polls on a timer and the
    /// answer is the same one most of the time, so re-broadcasting every poll
    /// would push a full party snapshot to every screen a few times a second
    /// for a track nobody touched.
    fn on_now_playing(&mut self, track: Option<NowPlaying>, fx: &mut Vec<Effect>) {
        if self.now_playing == track {
            return;
        }
        self.now_playing = track;
        fx.push(Effect::StateChanged);
    }

    /// Pass a pad press on to the host's music player.
    ///
    /// Nothing playing means there's nothing to talk to: no effect, no
    /// complaint. Screens only draw these controls when something *is*
    /// playing, so arriving here empty is a race with the track ending, not
    /// somebody doing something wrong.
    ///
    /// Play/pause flips the local read model on the way out. The watcher will
    /// confirm it within a poll, but a lobby pad that visibly does nothing for
    /// half a second is a pad people stand on twice — and two play/pauses are
    /// no play/pause at all. Skips get no such treatment: what the next track
    /// is called is not ours to guess, and the poll knows within the second.
    ///
    /// Resume is the one control that needs no card: it's how the party puts
    /// music on in the first place, so the daemon finds the player itself.
    fn on_media_control(&mut self, action: MediaAction, fx: &mut Vec<Effect>) {
        let Some(track) = &mut self.now_playing else {
            if action == MediaAction::Resume {
                fx.push(Effect::MediaControl { action });
            }
            return;
        };
        if action == MediaAction::Resume {
            if !track.playing {
                track.playing = true;
                fx.push(Effect::StateChanged);
            }
        } else if action == MediaAction::PlayPause {
            track.playing = !track.playing;
            fx.push(Effect::StateChanged);
        }
        fx.push(Effect::MediaControl { action });
    }

    fn on_set_game_volume(&mut self, volume: u8, fx: &mut Vec<Effect>) {
        let volume = volume.min(100);
        if self.game_volume.is_none_or(|now| now == volume) {
            return;
        }
        self.game_volume = Some(volume);
        fx.push(Effect::GameVolume { volume });
        fx.push(Effect::StateChanged);
    }

    fn on_session_ready(&mut self, session: SessionId, fx: &mut Vec<Effect>) {
        // Loading may finish after a seat change has replaced the session.
        // Dispose and Ready cross in flight; this is not a game error.
        if self.retired_sessions.contains(&session) {
            return;
        }
        match &mut self.warm {
            Some(w) if w.id == session && w.phase == SessionPhase::Preparing => {
                w.advance(SessionPhase::Ready).expect("checked");
                // First game of the night starts the moment it's ready —
                // but only without a persistent lobby. With one, `active`
                // stays `None` for as long as the lobby's holding the
                // couch's attention (it's never itself a tracked session),
                // so this would otherwise auto-launch the very first warm
                // game the instant it connects, out from under whoever's
                // still in the lobby deciding what to play.
                if self.active.is_none() && self.lobby_game.is_none() {
                    self.pending_transition = true;
                }
                self.try_transition(fx);
                fx.push(Effect::StateChanged);
            }
            _ => fx.push(Effect::Reject {
                reason: "ready for unknown or non-preparing session".into(),
            }),
        }
    }

    fn on_session_finished(&mut self, session: SessionId, fx: &mut Vec<Effect>) {
        match &mut self.active {
            Some(a)
                if a.id == session
                    && matches!(a.phase, SessionPhase::Running | SessionPhase::Paused) =>
            {
                // Round completion is informational. The game owns its results
                a.diagnostics.rounds_reported = a.diagnostics.rounds_reported.saturating_add(1);
                // screen and next round; keep focus, pause state and warm game.
                // Explicit party votes may still request a transition.
                self.vote.open();
                fx.push(Effect::StateChanged);
            }
            _ => fx.push(Effect::Reject {
                reason: "finished for unknown or non-running session".into(),
            }),
        }
    }

    fn on_declare_settings(&mut self, game: GameId, specs: Vec<SettingSpec>, fx: &mut Vec<Effect>) {
        // Reject malformed declarations outright — a bad spec caught here is
        // a bug report the game dev sees on day one, not a party stuck on an
        // un-settable knob.
        let mut seen = HashSet::new();
        for spec in &specs {
            if !seen.insert(spec.key.as_str()) {
                fx.push(Effect::Reject {
                    reason: format!("duplicate setting key '{}'", spec.key),
                });
                return;
            }
            if let Err(why) = spec.kind.validate(&spec.kind.default_value()) {
                fx.push(Effect::Reject {
                    reason: format!("setting '{}' has an illegal default: {why}", spec.key),
                });
                return;
            }
        }
        // Carry over values the party already chose, where still valid under
        // the new specs, and tell the (possibly freshly reconnected) game
        // about every value that differs from its default. A value equal to
        // the old default was never a choice: a game that changes its
        // default must reach existing parties too.
        let old = self
            .settings
            .iter()
            .position(|s| s.game == game)
            .map(|i| self.settings.remove(i));
        let mut values = std::collections::BTreeMap::new();
        for spec in specs.iter().filter(|s| s.scope.is_party()) {
            let carried = old
                .as_ref()
                .and_then(|o| {
                    let value = o.values.get(&spec.key)?;
                    let old_default = o
                        .specs
                        .iter()
                        .find(|s| s.key == spec.key)
                        .map(|s| s.kind.default_value());
                    (old_default.as_ref() != Some(value)).then_some(value)
                })
                .filter(|v| spec.kind.validate(v).is_ok())
                .cloned();
            let value = carried.unwrap_or_else(|| spec.kind.default_value());
            if value != spec.kind.default_value() {
                fx.push(Effect::SettingChanged {
                    game: game.clone(),
                    key: spec.key.clone(),
                    value: value.clone(),
                });
            }
            values.insert(spec.key.clone(), value);
        }
        self.settings_previous.remove(&game);
        self.settings.push(GameSettings {
            revision: old.as_ref().map_or(0, |s| s.revision + 1),
            can_undo: false,
            game: game.clone(),
            specs,
            values,
            players: Default::default(),
            changed_by: None,
        });
        self.push_player_settings(Some(&game), None, fx);
        fx.push(Effect::StateChanged);
    }

    /// A player's effective values for `game`'s player-scoped settings, or
    /// `None` when the game declared none.
    pub fn player_settings(
        &self,
        game: &GameId,
        player_id: PlayerId,
    ) -> Option<std::collections::BTreeMap<String, SettingValue>> {
        let entry = self.settings.iter().find(|s| s.game == *game)?;
        let saved = self
            .player_settings
            .get(&self.settings_owner(player_id))
            .and_then(|games| games.get(&game.0));
        let values: std::collections::BTreeMap<_, _> = entry
            .specs
            .iter()
            .filter(|spec| !spec.scope.is_party())
            .map(|spec| {
                let value = saved
                    .and_then(|v| v.get(&spec.key))
                    .filter(|v| spec.kind.validate(v).is_ok())
                    .cloned()
                    .unwrap_or_else(|| spec.kind.default_value());
                (spec.key.clone(), value)
            })
            .collect();
        (!values.is_empty()).then_some(values)
    }

    /// A player's saved progress for `game`, if any.
    pub fn player_data(&self, game: &GameId, player_id: PlayerId) -> Option<&SavedPlayerData> {
        self.player_data
            .get(&self.settings_owner(player_id))
            .and_then(|games| games.get(&game.0))
    }

    /// What a profile saved for `game`, for writing to disk.
    pub fn saved_player_data(&self, owner: &str, game: &GameId) -> Option<&SavedPlayerData> {
        self.player_data
            .get(owner)
            .and_then(|games| games.get(&game.0))
    }

    /// Load progress saved on an earlier night. What was saved tonight wins.
    pub fn load_player_data(&mut self, saved: PlayerDataStore) {
        for (owner, games) in saved {
            if owner.starts_with("party:") {
                continue;
            }
            let entry = self.player_data.entry(owner).or_default();
            for (game, data) in games {
                entry.entry(game).or_insert(data);
            }
        }
    }

    fn on_player_store_synced(
        &mut self,
        settings: PlayerSettingsStore,
        data: PlayerDataStore,
        fx: &mut Vec<Effect>,
    ) {
        let mut changed: HashSet<String> = HashSet::new();
        for (owner, games) in data {
            if owner.starts_with("party:") {
                continue;
            }
            let entry = self.player_data.entry(owner.clone()).or_default();
            for (game, saved) in games {
                if entry.get(&game).is_none_or(|s| s.revision < saved.revision) {
                    entry.insert(game, saved);
                    changed.insert(owner.clone());
                }
            }
        }
        for (owner, games) in settings {
            if owner.starts_with("party:") {
                continue;
            }
            let entry = self.player_settings.entry(owner.clone()).or_default();
            for (game, values) in games {
                if entry.get(&game) != Some(&values) {
                    entry.insert(game, values);
                    changed.insert(owner.clone());
                }
            }
        }
        let players: Vec<PlayerId> = self
            .profiles
            .iter()
            .filter(|(_, owner)| changed.contains(*owner))
            .map(|(id, _)| *id)
            .collect();
        for player in players {
            self.push_player_data(player, fx);
            self.push_player_settings(None, Some(player), fx);
        }
    }

    /// Queue `PlayerData` for every game connected tonight that `player`
    /// has progress in (after they picked up or dropped a profile).
    fn push_player_data(&self, player_id: PlayerId, fx: &mut Vec<Effect>) {
        for game in &self.connected_games {
            if let Some(saved) = self.player_data(game, player_id) {
                fx.push(Effect::PlayerData {
                    game: game.clone(),
                    player_id,
                    data: saved.data.clone(),
                    revision: saved.revision,
                });
            }
        }
    }

    fn on_save_player_data(
        &mut self,
        game: GameId,
        player_id: PlayerId,
        data: serde_json::Value,
        expected_revision: Option<u64>,
        fx: &mut Vec<Effect>,
    ) {
        if !self.players.iter().any(|p| p.id == player_id) {
            fx.push(Effect::Reject {
                reason: "unknown player".into(),
            });
            return;
        }
        let size = serde_json::to_vec(&data)
            .map(|b| b.len())
            .unwrap_or(usize::MAX);
        if size > gamenight_protocol::PLAYER_DATA_MAX_BYTES {
            fx.push(Effect::Reject {
                reason: format!(
                    "player data is {size} bytes; the limit is {}",
                    gamenight_protocol::PLAYER_DATA_MAX_BYTES
                ),
            });
            return;
        }
        let owner = self.settings_owner(player_id);
        let games = self.player_data.entry(owner.clone()).or_default();
        let current = games.get(&game.0).map_or(0, |saved| saved.revision);
        if let Some(expected) = expected_revision {
            if expected != current {
                fx.push(Effect::Reject {
                    reason: format!(
                        "player data changed since revision {expected} (now {current}); \
                         merge with the newer player_data and save again"
                    ),
                });
                return;
            }
        }
        let revision = current + 1;
        games.insert(
            game.0.clone(),
            SavedPlayerData {
                data: data.clone(),
                revision,
            },
        );
        if !owner.starts_with("party:") {
            fx.push(Effect::PlayerDataStored {
                owner,
                game: game.clone(),
            });
        }
        fx.push(Effect::PlayerData {
            game,
            player_id,
            data,
            revision,
        });
    }

    /// Settings games declared on earlier nights, so phones can set up a
    /// queued game before it has loaded tonight. Games that already declared
    /// tonight keep their own; bad declarations are skipped.
    pub fn load_known_settings(&mut self, known: Vec<(GameId, Vec<SettingSpec>)>) {
        for (game, specs) in known {
            if specs.is_empty() || self.settings.iter().any(|s| s.game == game) {
                continue;
            }
            let mut keys = HashSet::new();
            if !specs.iter().all(|spec| {
                keys.insert(spec.key.clone())
                    && spec.kind.validate(&spec.kind.default_value()).is_ok()
            }) {
                continue;
            }
            let values = specs
                .iter()
                .filter(|s| s.scope.is_party())
                .map(|s| (s.key.clone(), s.kind.default_value()))
                .collect();
            self.settings.push(GameSettings {
                revision: 0,
                can_undo: false,
                game,
                specs,
                values,
                players: Default::default(),
                changed_by: None,
            });
        }
    }

    /// Saved values of players with a profile, for writing to disk.
    pub fn saved_player_settings(&self) -> PlayerSettingsStore {
        self.player_settings
            .iter()
            .filter(|(owner, _)| !owner.starts_with("party:"))
            .map(|(owner, games)| (owner.clone(), games.clone()))
            .collect()
    }

    /// This host can crossfade music and games; `volume` is where it was.
    pub fn load_game_volume(&mut self, volume: u8) {
        self.game_volume = Some(volume.min(100));
    }

    pub fn game_volume(&self) -> Option<u8> {
        self.game_volume
    }

    /// Load values saved on an earlier night. Values already chosen tonight
    /// win.
    pub fn load_player_settings(&mut self, saved: PlayerSettingsStore) {
        for (owner, games) in saved {
            if owner.starts_with("party:") {
                continue;
            }
            let entry = self.player_settings.entry(owner).or_default();
            for (game, values) in games {
                entry.entry(game).or_insert(values);
            }
        }
    }

    fn settings_owner(&self, player_id: PlayerId) -> String {
        self.profiles
            .get(&player_id)
            .cloned()
            .unwrap_or_else(|| format!("party:{}", player_id.0))
    }

    /// Queue `PlayerSettings` for `game` (or every game with player settings)
    /// and `player` (or everyone in the party).
    fn push_player_settings(
        &self,
        game: Option<&GameId>,
        player: Option<PlayerId>,
        fx: &mut Vec<Effect>,
    ) {
        for entry in &self.settings {
            if game.is_some_and(|g| *g != entry.game) {
                continue;
            }
            for p in &self.players {
                if player.is_some_and(|id| id != p.id) {
                    continue;
                }
                if let Some(values) = self.player_settings(&entry.game, p.id) {
                    fx.push(Effect::PlayerSettings {
                        game: entry.game.clone(),
                        player_id: p.id,
                        values,
                    });
                }
            }
        }
    }

    fn on_set_player_setting(
        &mut self,
        game: Option<GameId>,
        player_id: PlayerId,
        key: String,
        value: SettingValue,
        fx: &mut Vec<Effect>,
    ) {
        let Some(game) = game.or_else(|| self.active.as_ref().map(|a| a.game.clone())) else {
            fx.push(Effect::Reject {
                reason: "no game given and nothing is playing".into(),
            });
            return;
        };
        if !self.players.iter().any(|p| p.id == player_id) {
            fx.push(Effect::Reject {
                reason: "unknown player".into(),
            });
            return;
        }
        let Some(spec) = self
            .settings
            .iter()
            .find(|s| s.game == game)
            .and_then(|entry| {
                entry
                    .specs
                    .iter()
                    .find(|s| s.key == key && !s.scope.is_party())
            })
        else {
            fx.push(Effect::Reject {
                reason: format!("'{game}' has no per-player setting '{key}'"),
            });
            return;
        };
        if let Err(why) = spec.kind.validate(&value) {
            fx.push(Effect::Reject {
                reason: format!("'{key}': {why}"),
            });
            return;
        }
        let owner = self.settings_owner(player_id);
        let previous = self
            .player_settings
            .entry(owner.clone())
            .or_default()
            .entry(game.0.clone())
            .or_default()
            .insert(key, value.clone());
        if previous.as_ref() != Some(&value) && !owner.starts_with("party:") {
            fx.push(Effect::PlayerSettingsStored);
        }
        self.push_player_settings(Some(&game), Some(player_id), fx);
        fx.push(Effect::StateChanged);
    }

    fn on_set_setting(
        &mut self,
        game: Option<GameId>,
        key: String,
        value: SettingValue,
        fx: &mut Vec<Effect>,
    ) {
        let Some(game) = game.or_else(|| self.active.as_ref().map(|a| a.game.clone())) else {
            fx.push(Effect::Reject {
                reason: "no game given and nothing is playing".into(),
            });
            return;
        };
        let Some(entry) = self.settings.iter_mut().find(|s| s.game == game) else {
            fx.push(Effect::Reject {
                reason: format!("'{game}' has not declared any settings"),
            });
            return;
        };
        let Some(spec) = entry
            .specs
            .iter()
            .find(|s| s.key == key && s.scope.is_party())
        else {
            // Spell out the alternatives: this is the message an LLM (or a
            // squinting human) uses to correct itself.
            let known: Vec<&str> = entry.specs.iter().map(|s| s.key.as_str()).collect();
            fx.push(Effect::Reject {
                reason: format!(
                    "'{game}' has no setting '{key}'; available: {}",
                    known.join(", ")
                ),
            });
            return;
        };
        if let Err(why) = spec.kind.validate(&value) {
            fx.push(Effect::Reject {
                reason: format!("'{key}': {why}"),
            });
            return;
        }
        let previous = entry.values.clone();
        let changed = entry.values.insert(key.clone(), value.clone()) != Some(value.clone());
        if changed {
            self.settings_previous.insert(game.clone(), previous);
            entry.revision += 1;
            entry.can_undo = true;
            entry.changed_by = None;
            fx.push(Effect::SettingChanged { game, key, value });
        }
        fx.push(Effect::StateChanged);
    }

    #[allow(clippy::too_many_arguments)] // Mirrors the bounded protocol command fields.
    fn on_control_settings(
        &mut self,
        game: GameId,
        session: SessionId,
        expected_revision: u64,
        player_id: PlayerId,
        action: SettingsAction,
        values: std::collections::BTreeMap<String, SettingValue>,
        fx: &mut Vec<Effect>,
    ) {
        let reject = |fx: &mut Vec<Effect>, reason: &str| {
            fx.push(Effect::Reject {
                reason: reason.into(),
            })
        };
        // A game that is being played or warmed up is changed against that
        // session. One that is not (still in the queue, or played earlier)
        // is changed against the nil session: the values wait here and reach
        // the game when it declares its settings again.
        let live = self
            .active
            .iter()
            .chain(self.warm.iter())
            .find(|s| s.game == game)
            .map(|s| s.id);
        let session_ok = match live {
            Some(id) => id == session && self.connected_games.contains(&game),
            None => session == SessionId::waiting(),
        };
        if !session_ok
            || !self
                .seats
                .iter()
                .any(|s| s.occupant.player_id() == Some(player_id))
        {
            reject(fx, "The game session or player is no longer connected");
            return;
        }
        let Some(entry) = self.settings.iter_mut().find(|s| s.game == game) else {
            reject(fx, "This game has not declared settings");
            return;
        };
        if entry.revision != expected_revision {
            reject(fx, "Settings changed; read the current revision and retry");
            return;
        }
        let next = match action {
            SettingsAction::Set if !values.is_empty() => values,
            SettingsAction::Undo if values.is_empty() => match self.settings_previous.get(&game) {
                Some(previous) => previous.clone(),
                None => {
                    reject(fx, "No settings change to undo");
                    return;
                }
            },
            SettingsAction::Keep if values.is_empty() => {
                if !entry.can_undo {
                    reject(fx, "No settings change to keep");
                    return;
                }
                self.settings_previous.remove(&game);
                entry.can_undo = false;
                entry.revision += 1;
                fx.push(Effect::SettingsAccepted {
                    game,
                    session,
                    revision: entry.revision,
                });
                fx.push(Effect::StateChanged);
                return;
            }
            _ => {
                reject(fx, "Unsupported settings action or empty change");
                return;
            }
        };
        // Validate the entire batch before any mutation or SDK notification.
        for (key, value) in &next {
            if !entry
                .specs
                .iter()
                .any(|s| s.key == *key && s.scope.is_party() && s.kind.validate(value).is_ok())
            {
                reject(fx, &format!("Unsupported setting or value: {key}"));
                return;
            }
        }
        if action == SettingsAction::Set {
            self.settings_previous.insert(
                game.clone(),
                next.keys()
                    .map(|k| (k.clone(), entry.values[k].clone()))
                    .collect(),
            );
            entry.can_undo = true;
        } else {
            self.settings_previous.remove(&game);
            entry.can_undo = false;
        }
        entry.changed_by = Some(player_id);
        for (key, value) in next {
            if entry.values.insert(key.clone(), value.clone()) != Some(value.clone()) {
                fx.push(Effect::SettingChanged {
                    game: game.clone(),
                    key,
                    value,
                });
            }
        }
        entry.revision += 1;
        fx.push(Effect::SettingsAccepted {
            game,
            session,
            revision: entry.revision,
        });
        fx.push(Effect::StateChanged);
    }

    fn on_game_disconnected(&mut self, game: GameId, fx: &mut Vec<Effect>) {
        self.connected_games.remove(&game);
        // Sessions hosted by that process are gone; no Dispose can be delivered.
        if self.warm.as_ref().is_some_and(|w| w.game == game) {
            self.warm = None;
        }
        if self.active.as_ref().is_some_and(|a| a.game == game) {
            let a = self.active.take().expect("checked");
            self.history.push(a.game);
            self.vote.close();
            self.overlay_paused = false;
            // The active game crashed or quit. With a lobby, the couch goes
            // back to it and picks what's next: a game that drops out mid-run
            // must never start the next one on its own (Joep lost a level 4
            // Spellstorm run to Neon Trails that way). Without a lobby there
            // is nothing to go back to, so the night keeps going.
            if self.lobby_game.is_none() {
                self.pending_transition = true;
                self.try_transition(fx);
            }
        }
        // The lobby is meant to stay resident all night, so it disconnecting
        // means a fresh process is about to take its place (crash, quit, or
        // dev restart) — clear the party rather than let it inherit seats
        // occupied by players the new process never saw join, which
        // otherwise silently fills up and locks new joins out forever.
        if self.lobby_game.as_ref() == Some(&game) && !self.preserve_lobby_party {
            self.players.clear();
            self.breaks.clear();
            self.preferred_colors.clear();
            for seat in &mut self.seats {
                seat.occupant = SeatOccupant::Empty;
            }
        }
        fx.push(Effect::StateChanged);
    }

    // -- warm sessions & transitions ----------------------------------------

    /// How many seats are actually taken by someone who plays along. This,
    /// not the number of seats the couch has, is what a game has to fit.
    pub fn seated_count(&self) -> u8 {
        self.playing_seats()
            .iter()
            .filter(|s| !s.occupant.is_empty())
            .count()
            .min(u8::MAX as usize) as u8
    }

    /// Whether `game`'s declared player range covers the current party.
    /// Games the shelf knows nothing about fit anything — see
    /// `GameMeta::fits_players`.
    fn game_fits_party(&self, game: &GameId) -> bool {
        let phones = self.playing_phones();
        self.library
            .iter()
            .find(|m| &m.id == game)
            .is_none_or(|m| m.fits_party(&self.playing_seats(), &phones))
    }

    /// Linked phones of players still in the party.
    fn party_phones(&self) -> Vec<PlayerId> {
        self.phones
            .iter()
            .filter(|id| self.players.iter().any(|p| p.id == **id))
            .copied()
            .collect()
    }

    /// A seat held by a phone and no controller. Such a player has no
    /// avatar to walk onto a lobby pad, so it never holds up a vote.
    fn phone_only(&self, seat: &Seat) -> bool {
        seat.occupant
            .player_id()
            .is_some_and(|id| seat.controller.is_none() && self.phones.contains(&id))
    }

    /// Whether playlist entry `index` is actually something that can be
    /// warmed/played — i.e. not the persistent lobby game itself. A lobby
    /// process is meant to stay resident all night (see `set_lobby_game`),
    /// not get cycled through like an ordinary match; if it ends up in the
    /// shelf/playlist anyway (its own launch spec has to live somewhere),
    /// rotation just steps past it.
    fn is_playable(&self, index: usize) -> bool {
        self.playlist
            .get(index)
            .is_some_and(|entry| self.lobby_game.as_ref() != Some(&entry.game))
    }

    /// Which playlist entry should be (or is being) warmed — skipping the
    /// lobby game if rotation would otherwise land on it.
    fn warm_target(&self) -> Option<usize> {
        let queue_end = self.playlist.upcoming_start() + self.playlist.queued();
        let eligible = |index: usize, startable_only: bool| {
            self.is_playable(index)
                && self.playlist.get(index).is_some_and(|e| {
                    self.game_fits_party(&e.game)
                        // A player's pick waits for its game; autoplay moves
                        // on to one the host can start, if there is one.
                        && (!startable_only || index < queue_end || self.can_warm(&e.game))
                })
        };
        if let Some(index) = self.next_up.filter(|&index| eligible(index, false)) {
            return Some(index);
        }
        let start = self.playlist.next_index()?;
        let len = self.playlist.entries().len();
        // Preserve playlist order, but never assume a missing human can be
        // replaced by AI. Solo support is advertised by min_players = 1.
        let find = |startable_only: bool| {
            (0..len)
                .map(|offset| (start + offset) % len)
                .find(|&index| eligible(index, startable_only))
        };
        find(true).or_else(|| find(false))
    }

    /// Called whenever the seating changes: re-prepare or replace the warm
    /// session if it no longer matches the party.
    ///
    /// Two ways it can stop matching. Its *seats* can go stale — a session
    /// prepared for one player must never be started for two, and `prepare`
    /// is the only time a game is told who is playing, so the fix is a fresh
    /// one. Or the *game* itself can stop fitting, and something on the shelf
    /// suits the party better. The whole promise is that the next game is
    /// already warm and already right; both of these break it quietly, at
    /// the transition, when there is no time left to fix them.
    fn rewarm_if_misfit(&mut self, fx: &mut Vec<Effect>) {
        let Some(warm) = self.warm.as_ref() else {
            // Nothing warm yet — this is also the moment to start, since a
            // join may be the first thing that ever happens.
            self.maybe_warm(fx);
            return;
        };
        if !self.game_fits_party(&warm.game) {
            self.dispose_warm(fx);
            self.next_up = None;
            self.maybe_warm(fx);
            return;
        }
        if self.warm_seats != self.seats_for(&warm.game)
            || !same_profiles(&self.warm_players, &self.playing())
        {
            self.dispose_warm(fx);
            self.maybe_warm(fx);
            return;
        }
        // The same people and profiles with a new name, colour or face is
        // not a new roster: tell the warm game instead of preparing it again
        // (a big scene takes seconds to build). A new profile key does need
        // a fresh prepare: that is when a game loads someone's saves.
        let playing = self.playing();
        if self.warm_players != playing {
            let warm = self.warm.as_ref().expect("checked");
            fx.push(Effect::ToGame {
                game: warm.game.clone(),
                session: warm.id,
                command: GameCommand::PlayersUpdated {
                    players: playing.clone(),
                },
            });
            self.warm_players = playing;
        }
    }

    /// Start preparing the next game if we can: there is a target entry, its
    /// game process is connected, and that process isn't busy running the
    /// active session.
    fn maybe_warm(&mut self, fx: &mut Vec<Effect>) {
        if self.warm.is_some() {
            return;
        }
        let Some(index) = self.warm_target() else {
            return;
        };
        let Some(entry) = self.playlist.get(index) else {
            return;
        };
        let game = entry.game.clone();
        if !self.connected_games.contains(&game) {
            // No process yet — ask the daemon to launch one if the library
            // knows how. Warming continues when GameConnected arrives.
            if self
                .library
                .iter()
                .any(|m| m.id == game && m.launch.is_some())
            {
                fx.push(Effect::Launch { game });
            }
            return;
        }
        if self.active.as_ref().is_some_and(|a| a.game == game) {
            // One process, one session: wait until the active session is
            // disposed (try_transition handles that).
            return;
        }
        let mut session = Session::new(game.clone(), index);
        session
            .advance(SessionPhase::Preparing)
            .expect("new session");
        let seats = self.seats_for(&game);
        self.warm_seats = seats.clone();
        self.warm_players = self.playing();
        fx.push(Effect::ToGame {
            game,
            session: session.id,
            command: GameCommand::Prepare {
                seats,
                players: self.warm_players.clone(),
            },
        });
        self.warm = Some(session);
    }

    /// Preserve explicit seats within capacity. A minimum is a human requirement,
    /// not an AI capability: only the game knows whether it implements bots.
    /// Games advertising solo support accept one human and manage their AI.
    fn seats_for(&self, game: &GameId) -> Vec<Seat> {
        let mut seats = self.playing_seats();
        let meta = self.library.iter().find(|m| &m.id == game);
        // A game played with controllers gets no seat for someone on a phone
        // alone: that player has nothing to steer it with.
        if meta.is_none_or(|m| {
            matches!(
                m.play_with,
                PlayWith::Controller | PlayWith::ControllerAndPhone
            )
        }) {
            for seat in &mut seats {
                if self.phone_only(seat) {
                    seat.occupant = SeatOccupant::Empty;
                }
            }
        }
        if let Some(max) = meta.and_then(|m| m.max_players) {
            let humans = seats
                .iter()
                .filter(|s| s.occupant.player_id().is_some())
                .count();
            let mut available = usize::from(max).saturating_sub(humans);
            for seat in &mut seats {
                if seat.occupant == SeatOccupant::Ai {
                    if available == 0 {
                        seat.occupant = SeatOccupant::Empty;
                    } else {
                        available -= 1;
                    }
                }
            }
        }
        seats
    }

    /// Run the requested transition if the warm session is ready:
    /// dispose the active game, promote the warm one, warm the next.
    fn try_transition(&mut self, fx: &mut Vec<Effect>) {
        if !self.pending_transition {
            return;
        }
        // A leave can resolve a vote before its normal roster refresh runs.
        // Recheck at the final boundary so a ready but stale session cannot start.
        if self.warm.as_ref().is_some_and(|warm| {
            !self.game_fits_party(&warm.game)
                || self.warm_seats != self.seats_for(&warm.game)
                || self.warm_players != self.playing()
        }) {
            // Refits a stale roster, and passes new names and faces on.
            self.rewarm_if_misfit(fx);
        }
        match &self.warm {
            Some(w) if w.phase == SessionPhase::Ready => {
                self.dispose_active(fx);
                let mut next = self.warm.take().expect("checked");
                self.active_seats = std::mem::take(&mut self.warm_seats);
                self.active_players = std::mem::take(&mut self.warm_players);
                self.active_profiles = self.profiles_of(&self.active_players);
                self.excused = self.breaks.iter().copied().collect();
                next.advance(SessionPhase::Running)
                    .expect("ready -> running");
                fx.push(Effect::ToGame {
                    game: next.game.clone(),
                    session: next.id,
                    command: GameCommand::Start,
                });
                self.playlist.advance_to(next.playlist_index);
                self.active = Some(next);
                self.next_up = None;
                self.pending_transition = false;
                self.vote.close();
                // The transition drops everyone straight into the new game:
                // the overlay closes itself.
                self.overlay_open = false;
                self.overlay_paused = false;
                self.maybe_warm(fx);
            }
            Some(_) => {
                // Still preparing; the transition fires on SessionReady.
            }
            None => {
                // Perhaps warming is blocked because the next entry runs on
                // the process occupied by the active session. Free it: the
                // transition was requested, the active game is done for.
                if let Some(index) = self.warm_target() {
                    let same_process = match (self.playlist.get(index), &self.active) {
                        (Some(entry), Some(active)) => entry.game == active.game,
                        _ => false,
                    };
                    if same_process {
                        self.dispose_active(fx);
                    }
                }
                self.maybe_warm(fx);
            }
        }
    }

    fn remember_disposed(&mut self, session: SessionId) {
        const RECENT_DISPOSALS: usize = 64;
        if self.retired_sessions.len() == RECENT_DISPOSALS {
            self.retired_sessions.pop_front();
        }
        self.retired_sessions.push_back(session);
    }

    fn dispose_active(&mut self, fx: &mut Vec<Effect>) {
        if let Some(mut a) = self.active.take() {
            // Whatever pause the overlay held on this session dies with it.
            self.overlay_paused = false;
            self.history.push(a.game.clone());
            a.advance(SessionPhase::Disposed).expect("live session");
            self.remember_disposed(a.id);
            fx.push(Effect::ToGame {
                game: a.game,
                session: a.id,
                command: GameCommand::Dispose,
            });
        }
    }

    fn dispose_warm(&mut self, fx: &mut Vec<Effect>) {
        self.warm_seats.clear();
        if let Some(mut w) = self.warm.take() {
            w.advance(SessionPhase::Disposed).expect("live session");
            self.remember_disposed(w.id);
            fx.push(Effect::ToGame {
                game: w.game,
                session: w.id,
                command: GameCommand::Dispose,
            });
        }
    }
}

/// `seats` with these people's seats empty.
fn without(mut seats: Vec<Seat>, people: &HashSet<PlayerId>) -> Vec<Seat> {
    for seat in &mut seats {
        if seat
            .occupant
            .player_id()
            .is_some_and(|id| people.contains(&id))
        {
            seat.occupant = SeatOccupant::Empty;
        }
    }
    seats
}

/// The same people, whatever they are called or look like now.
/// The same people with the same profiles (what a game loads saves by).
fn same_profiles(a: &[Player], b: &[Player]) -> bool {
    same_people(a, b) && a.iter().zip(b).all(|(a, b)| a.profile_key == b.profile_key)
}

fn same_people(a: &[Player], b: &[Player]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.id == b.id)
}

/// Two player colours a couch would call the same: the same hue family at a
/// similar brightness, or two greys of a similar brightness.
pub fn similar_colors(a: &str, b: &str) -> bool {
    let (Some(a), Some(b)) = (hsl(a), hsl(b)) else {
        return a.eq_ignore_ascii_case(b);
    };
    if (a.2 - b.2).abs() >= 0.12 {
        return false;
    }
    let grey = |c: (f32, f32, f32)| c.1 < 0.2 || c.2 < 0.12 || c.2 > 0.92;
    match (grey(a), grey(b)) {
        (true, true) => true,
        (false, false) => {
            let d = (a.0 - b.0).abs() % 360.0;
            d.min(360.0 - d) < 16.0
        }
        _ => false,
    }
}

/// `#rrggbb` as (hue degrees, saturation, lightness).
fn hsl(color: &str) -> Option<(f32, f32, f32)> {
    let hex = color.strip_prefix('#').filter(|h| h.len() == 6)?;
    let v = u32::from_str_radix(hex, 16).ok()?;
    let [r, g, b] = [(v >> 16) & 255, (v >> 8) & 255, v & 255].map(|c| c as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return Some((0.0, 0.0, l));
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    Some((h, s, l))
}
