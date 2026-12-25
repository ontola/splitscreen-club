//! The GameNight wire protocol.
//!
//! Everything that crosses a process boundary — daemon ⇄ game, daemon ⇄ overlay —
//! is defined here and nowhere else. Engine plugins are convenience; this
//! protocol is the product.
//!
//! Transport: WebSocket, one JSON object per text frame. Every message is a
//! tagged enum (`"type"` field, snake_case). Unknown fields must be ignored by
//! receivers so the protocol can grow without breaking old SDKs.

pub mod artwork;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod avatar;
pub mod guest_face;
pub mod host_paths;
pub mod project;
#[cfg(feature = "schema")]
pub mod schema;
pub use avatar::Avatar;

/// Bumped only on breaking changes. Additive changes (new message types, new
/// optional fields) do not bump this.
pub const PROTOCOL_VERSION: u32 = 1;
/// The current Godot addon (`sdk/godot/addons/gamenight`, `SDK_VERSION` in
/// gamenight.gd). Bump both together when the addon gains a feature games
/// rely on, so an older vendored copy warns at runtime.
pub const GODOT_SDK_VERSION: u32 = 9;

/// Largest `save_player_data` payload, as serialized JSON. Progress, not
/// worlds: worlds are save directories the host manages.
pub const PLAYER_DATA_MAX_BYTES: usize = 64 * 1024;

/// Default address the daemon listens on.
pub const DEFAULT_ADDR: &str = "127.0.0.1:7912";

/// Port the web server (profile studio, join pages) listens on.
pub const DEFAULT_WEB_PORT: u16 = 7913;

/// This machine's address on the local network, for URLs that have to be
/// reachable from someone else's phone.
///
/// A join link is useless if it says `127.0.0.1` — on a phone that resolves
/// to the phone. So anything printed onto a QR code needs the LAN address
/// instead, which is what this finds.
///
/// The trick is the standard one: a UDP socket is *connected* to an address
/// out on the internet, which makes the OS pick the interface it would route
/// through and assign that interface's local address — then we read it back.
/// UDP connect sends no packets, so this touches the network not at all and
/// works with no internet connection; it only needs a route to exist.
/// `None` when there's no such route (fully offline, no LAN), where callers
/// should fall back to loopback rather than print something wrong.
pub fn lan_ip() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    // Any routable address works; nothing is sent to it.
    socket.connect("203.0.113.1:80").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        return None;
    }
    Some(ip)
}

/// The base URL of the web server as reachable from another device on the
/// network, e.g. `http://192.168.1.42:7913`. Falls back to loopback when
/// there's no LAN address to offer.
pub fn web_base_url() -> String {
    match lan_ip() {
        Some(ip) => format!("http://{ip}:{DEFAULT_WEB_PORT}"),
        None => format!("http://127.0.0.1:{DEFAULT_WEB_PORT}"),
    }
}

// ---------------------------------------------------------------------------
// The launch environment contract
// ---------------------------------------------------------------------------
// When the daemon launches a game process it sets these variables. SDKs
// auto-detect them so the same binary boots into game-night mode when
// launched by the daemon and runs standalone otherwise — no CLI flags needed
// (unknown flags break existing games; extra env vars are invisible).

/// Set to `1` when the process was launched by a GameNight daemon.
pub const ENV_GAMENIGHT: &str = "GAMENIGHT";
/// The daemon's WebSocket address, e.g. `127.0.0.1:7912`.
pub const ENV_ADDR: &str = "GAMENIGHT_ADDR";
/// The game id this process was launched to serve.
pub const ENV_GAME_ID: &str = "GAMENIGHT_GAME_ID";
/// Per-launch secret; must be echoed in the `hello`.
pub const ENV_TOKEN: &str = "GAMENIGHT_TOKEN";
/// The party overlay's URL/file path, forwarded from the daemon's own
/// environment so a game can raise it (e.g. on a controller Guide-button
/// press) without per-game configuration. Optional — unset means no games on
/// this machine can raise the overlay from inside a match.
pub const ENV_OVERLAY_URL: &str = "GAMENIGHT_OVERLAY_URL";

// ---------------------------------------------------------------------------
// Identifiers
// ---------------------------------------------------------------------------

/// A player in the party. Stable for the lifetime of the party, across games.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct PlayerId(#[cfg_attr(feature = "schema", schemars(with = "String"))] pub Uuid);

impl PlayerId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for PlayerId {
    fn default() -> Self {
        Self::new()
    }
}

/// A single playable game instance. Sessions are disposable; ids are not reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct SessionId(#[cfg_attr(feature = "schema", schemars(with = "String"))] pub Uuid);

impl SessionId {
    /// The nil session: settings changes for a game that is not being
    /// played or warmed up right now, and waits for it to start.
    pub const fn waiting() -> Self {
        SessionId(Uuid::nil())
    }

    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

/// Identifies a game *title* (e.g. `"towerfall"`), not a running instance.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct GameId(pub String);

impl GameId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

impl std::fmt::Display for GameId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

// ---------------------------------------------------------------------------
// Party model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Player {
    pub id: PlayerId,
    pub name: String,
    /// Game-controlled clothing/team colour (`#rrggbb`). Games may override
    /// it without changing the personal `skin_color` preference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Personal skin colour (#rrggbb), independent of game/team clothing colours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_color: Option<String>,
    /// Pixel art the player drew for themselves in the studio.
    ///
    /// Opaque on the wire so the encoding can evolve without a protocol
    /// bump — decode it with [`Avatar::parse`] rather than reading the
    /// string directly, and games get RGBA they can upload as a texture.
    /// See the [`avatar`] module for the format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// Games owned in this player's profile library, shared with the party.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library: Vec<GameId>,
    /// Stable key for the person behind this player, for saving their own
    /// settings, progress and world data between nights. Different for every
    /// game, so two games cannot match up their players; never an account id.
    /// Only sent to games, and only for players with a profile (a signed-in
    /// account or a remembered local profile). Guests have none: keep their
    /// data for the night only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_key: Option<String>,
    /// Where this player sits on the couch, counted from the left (0 is the
    /// leftmost). Every player in the party has a distinct position; players
    /// change it from their Start menu in the lobby, also during a match
    /// (`players_updated`). Order split-screen views and anything else laid
    /// out left to right by it, not by seat: a seat is a controller slot.
    /// Sort by it rather than indexing with it, since a session's players
    /// may be a part of the party. Older hosts leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub couch: Option<u8>,
}

/// The [`Player::profile_key`] a game sees for a profile: a SHA-256 of the
/// game id and the profile, so it is stable between nights and hosts but
/// different in every game. Profiles are random ids (`local:…`, `account:…`),
/// so the key cannot be turned back into one.
pub fn profile_key(game: &GameId, profile: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"gamenight-profile-key/v1\0");
    hash.update(game.0.as_bytes());
    hash.update(b"\0");
    hash.update(profile.as_bytes());
    hash.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Presence is separate from identity: sleeping never releases a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PresenceState {
    Active,
    Warning,
    Sleeping,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlayerPresence {
    pub player_id: PlayerId,
    pub state: PresenceState,
}

/// Who (or what) fills a seat. Games receive seats, never raw controller ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SeatOccupant {
    /// A player on this machine.
    Local { player_id: PlayerId },
    /// A player connected over the network (future phase, already on the wire).
    Remote { player_id: PlayerId },
    /// A bot fills the seat.
    Ai,
    /// Nobody. Games may hide or skip empty seats.
    Empty,
}

impl SeatOccupant {
    pub fn player_id(&self) -> Option<PlayerId> {
        match self {
            SeatOccupant::Local { player_id } | SeatOccupant::Remote { player_id } => {
                Some(*player_id)
            }
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, SeatOccupant::Empty)
    }
}

/// A playable position. Seat indices are stable across games so player 2 stays
/// player 2 all night.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Seat {
    pub index: u8,
    pub occupant: SeatOccupant,
    /// Opaque platform hint (e.g. `"xinput:0"`). Games should not need it; the
    /// daemon owns input routing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller: Option<String>,
}

// ---------------------------------------------------------------------------
// Sessions & playlist
// ---------------------------------------------------------------------------

/// Session lifecycle. Legal transitions are enforced by `gamenight-core`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    Created,
    Preparing,
    Ready,
    Running,
    Paused,
    Finished,
    Disposed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionInfo {
    pub id: SessionId,
    pub game: GameId,
    pub phase: SessionPhase,
    /// Host lifecycle counters for status displays and diagnostics. Not a rating.
    #[serde(default)]
    pub diagnostics: SessionDiagnostics,
    /// How far along loading is, 0 to 100, if the game bothers to say.
    /// Optional on purpose: a game that loads instantly has nothing to
    /// report, and screens must stay honest without it (see `Progress`).
    ///
    /// Whole percent rather than a fraction — it's what screens display, and
    /// it keeps every type on the wire comparable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    /// What it's doing right now ("generating arena"), if the game says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_label: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionDiagnostics {
    pub active_ms: u64,
    pub paused_ms: u64,
    /// Number of `finished` reports received, not proof every round was reported.
    pub rounds_reported: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performance: Option<PerformanceSample>,
}

/// Optional cumulative application-frame diagnostics for this session.
/// Measure active frames only. Never send serial numbers, paths or machine names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PerformanceSample {
    pub frames: u64,
    pub elapsed_us: u64,
    pub slow_frames: u64,
    pub max_frame_us: u64,
    #[serde(default)]
    pub cpu: String,
    #[serde(default)]
    pub gpu: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub memory_mib: u64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}
impl PerformanceSample {
    pub fn valid(&self) -> bool {
        self.frames > 0
            && self.frames <= 1_000_000_000
            && self.elapsed_us > 0
            && self.elapsed_us <= 604_800_000_000
            && self.slow_frames <= self.frames
            && self.max_frame_us <= 60_000_000
            && [&self.cpu, &self.gpu, &self.os]
                .iter()
                .all(|v| v.len() <= 256 && !v.chars().any(char::is_control))
            && self.memory_mib <= 16_777_216
            && self.width <= 32768
            && self.height <= 32768
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlaylistEntry {
    pub game: GameId,
    pub title: String,
}

/// Where a background install has got to. Distinct from `SessionPhase` on
/// purpose: a game being fetched has no process and no session, so none of
/// the session lifecycle applies to it — it isn't warming, it isn't loading,
/// it isn't on the shelf yet. It's arriving.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum InstallState {
    /// In the queue, nothing happening yet.
    Queued,
    /// Bytes are moving. This is the only state with a meaningful `percent`.
    Downloading,
    /// Downloaded; checking it against the catalogue's sha256.
    Verifying,
    /// Hash matched; unpacking it into place.
    Extracting,
    /// Playable. The shelf entry appears in the same snapshot.
    Installed,
    /// Gave up. `label` carries why, because a party staring at a stalled
    /// bar deserves to know whether to wait or pick something else.
    Failed,
}

/// One game arriving in the background, for any screen that wants to show
/// the party what's on its way.
///
/// Progress lives here rather than on `SessionInfo` because a download
/// happens *before* there is anything to have a session about — the process
/// doesn't exist, so it cannot report on itself the way a warming game does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InstallStatus {
    pub game: GameId,
    /// The catalogue title, so a screen can name it without a shelf entry —
    /// which by definition doesn't exist yet while this is downloading.
    pub title: String,
    pub state: InstallState,
    /// Whole percent of the download, 0 to 100. Only `Downloading` sets it:
    /// verifying and extracting are fast and their duration is unknowable,
    /// so a bar for them would be a lie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    /// Human-readable detail — the failure reason, or a step's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Music playing on the host machine, from whatever the person who's hosting
/// already had on — Spotify, Apple Music — read straight off the OS.
///
/// The party's music is part of the evening, not part of any game: somebody
/// puts a record on before the first match and it runs all night. Showing it
/// in the lobby (and letting anyone with a controller skip a track they hate)
/// means nobody has to walk to the host's laptop, which is the only reason
/// that laptop's owner ends up being the evening's DJ.
///
/// Absent from the snapshot entirely when nothing is on — see
/// `PartySnapshot::now_playing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NowPlaying {
    pub title: String,
    /// Empty when the source doesn't know one (a podcast, a local file with
    /// no tags) — screens should just show the title alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub artist: String,
    /// Whether it's actually making sound right now. A paused track still
    /// appears, so the pad that paused it is also the pad that resumes it.
    pub playing: bool,
    /// Which app it's coming from ("Spotify"), so a screen can say where to
    /// go when the party wants something this control surface can't do.
    pub source: String,
}

/// The beat of the music on the host machine: its tempo and when a beat falls.
///
/// Every program on the machine can count along from one message: at Unix
/// time `now` (milliseconds) the music is at beat
/// `count + (now - at_ms) * bpm / 60000`, whole on every beat
/// ([`MusicBeat::beats`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MusicBeat {
    /// Beats a minute, 70 to 180. It can be half or double of what a person
    /// would tap, but keeps to one of them within a song.
    pub bpm: f64,
    /// Unix time in milliseconds at which one of the beats fell.
    pub at_ms: f64,
    /// Which beat that was. The host counts on through corrections and new
    /// songs, so "every fourth beat" stays the same beat in every program.
    pub count: u64,
}

impl MusicBeat {
    /// Beats so far; its whole part goes up on every beat.
    pub fn beats(&self, unix_ms: f64) -> f64 {
        self.count as f64 + (unix_ms - self.at_ms) * self.bpm / 60_000.0
    }

    /// [`Self::beats`] by this computer's clock.
    pub fn beats_now(&self) -> f64 {
        let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        self.beats(unix.map_or(0.0, |t| t.as_secs_f64() * 1000.0))
    }
}

/// What a player can ask of the host's music. Deliberately the three things
/// a room full of people actually shout about — no seeking, no library
/// browsing. How loud the music is against the games is a crossfade of its
/// own: `set_game_volume`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MediaAction {
    /// Pause if playing, resume if paused — one pad, both jobs, because the
    /// party can see which it is from the same card the pad sits under.
    PlayPause,
    NextTrack,
    PreviousTrack,
    /// Start whatever the host played last, like the keyboard's Play key —
    /// for the jukebox when nothing is on yet. Never pauses.
    Resume,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlaylistSnapshot {
    pub entries: Vec<PlaylistEntry>,
    /// Index of the entry the *active* session is playing, if any.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "whole_number::option"
    )]
    pub current: Option<usize>,
    /// How many entries right after `current` players queued themselves, in
    /// the order they asked. Everything after those is autoplay: games the
    /// host recommends so the queue never runs dry.
    #[serde(default, deserialize_with = "whole_number::plain")]
    pub queued: usize,
}

/// Clients echo playlist snapshots back as edit guards, and some JSON
/// parsers (Godot's) turn every number into a float: accept `3.0` as `3`,
/// but nothing fractional or negative.
mod whole_number {
    use serde::{de::Error, Deserialize, Deserializer};

    fn to_usize<E: Error>(value: f64) -> Result<usize, E> {
        if value.fract() == 0.0 && value >= 0.0 && value <= usize::MAX as f64 {
            Ok(value as usize)
        } else {
            Err(E::custom(format!("expected a whole number, got {value}")))
        }
    }

    pub fn plain<'de, D: Deserializer<'de>>(deserializer: D) -> Result<usize, D::Error> {
        to_usize(f64::deserialize(deserializer)?)
    }

    pub fn option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<usize>, D::Error> {
        Option::<f64>::deserialize(deserializer)?
            .map(to_usize)
            .transpose()
    }
}

impl PlaylistSnapshot {
    /// Where the upcoming games start: right after `current`.
    pub fn upcoming_start(&self) -> usize {
        self.current.map_or(0, |c| c + 1)
    }

    /// Whether players queued `game` themselves (it is not just autoplay).
    pub fn is_queued(&self, game: &GameId) -> bool {
        let start = self.upcoming_start();
        self.entries
            .iter()
            .skip(start)
            .take(self.queued)
            .any(|e| &e.game == game)
    }
}

/// How the daemon starts a game process. The handshake context (address,
/// game id, launch token) is passed via the `GAMENIGHT_*` environment
/// variables, not arguments, so unmodified binaries launch cleanly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LaunchSpec {
    /// Executable path (absolute, or relative to the daemon's working dir).
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Extra environment for the process (the `GAMENIGHT_*` vars are added on
    /// top and cannot be overridden here).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub env: std::collections::BTreeMap<String, String>,
}

/// Presentation metadata for a title in the game library — everything an
/// overlay needs to sell the next game: cover art and all that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GameMeta {
    pub id: GameId,
    pub title: String,
    /// One-line pitch shown under the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagline: Option<String>,
    /// Portrait cover: PNG data URI, or a shelf-relative PNG resolved by the
    /// daemon. Web clients also support HTTPS artwork URLs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// Square game icon (favicon), used on case spines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Gameplay screenshot, displayed on the lobby TV.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<String>,
    /// The game as the party left it: a PNG data URI the host captured when
    /// it last paused this game for the lobby. Lobbies show it on the TV
    /// before `screenshot`. Only in the lobby's party state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_screenshot: Option<String>,
    /// Accent color (`#rrggbb`) for generated covers and highlights.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Icon for generated covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    /// Human-readable player range, e.g. `"2–4"`. Display only — the daemon
    /// picks games by `min_players`/`max_players`, never by parsing this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub players: Option<String>,
    /// Human participants this game supports. Solo play with game-managed AI
    /// is advertised with a minimum of one; a higher minimum does not imply
    /// bot support. The daemon uses these bounds to warm
    /// something that actually fits the party, so a shelf entry without them
    /// is treated as "fits anything" rather than being skipped — an unknown
    /// range should not make a game unplayable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_players: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_players: Option<u8>,
    /// The count the game shines at, used to break ties between games that
    /// all merely fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_players: Option<u8>,
    /// What each player holds to play: a controller (the default), a phone,
    /// both, or either. The player range above counts only the party members
    /// who hold what this asks for.
    #[serde(default, skip_serializing_if = "PlayWith::is_controller")]
    pub play_with: PlayWith,
    /// Phones the game needs at the least among its players, for games where
    /// only some play on a phone (one god on a phone, the rest on controllers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_phones: Option<u8>,
    /// How to start this game. Absent = the daemon waits for the process to
    /// show up on its own (dev mode / externally managed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<LaunchSpec>,
    /// An open beta (the developer's choice): the room labels it BETA and,
    /// once it was played, asks the table for feedback in the app.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub beta: bool,
    /// The game's version, for grouping beta feedback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// What a player needs in hand to play a game. A phone counts once its owner
/// has linked it to their player (`PartySnapshot::phones`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PlayWith {
    /// A controller. Phones may still open the game's phone screen.
    #[default]
    Controller,
    /// A phone; controllers are not needed (cards, trading, private choices).
    Phone,
    /// A controller and a phone each.
    ControllerAndPhone,
    /// Either: asymmetric games where some play on a phone, the rest on a
    /// controller. Pair with `min_phones`.
    ControllerOrPhone,
}

impl PlayWith {
    pub fn is_controller(&self) -> bool {
        *self == PlayWith::Controller
    }
}

/// Who in the party can play a given game, by what they hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PartyFit {
    /// Seated people in the party.
    pub humans: u8,
    /// Of those, the ones holding what the game asks for.
    pub able: u8,
    /// Of the able, the ones with a linked phone.
    pub phones: u8,
}

/// Why a game cannot be played by the party right now, for screens to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortfall {
    TooManyPlayers { max: u8 },
    NeedsPlayers { min: u8 },
    NeedsPhones { min: u8 },
    NeedsControllers { min: u8 },
}

/// Whether a seated player holds a controller and a linked phone. A player
/// with neither (a dev keyboard, an older client) counts as holding a
/// controller, so only someone known to be phone-only loses it.
pub fn holds(seat: &Seat, phones: &[PlayerId]) -> Option<(bool, bool)> {
    let player = seat.occupant.player_id()?;
    let phone = phones.contains(&player);
    Some((seat.controller.is_some() || !phone, phone))
}

impl GameMeta {
    /// Count the party for this game. See [`PlayWith`].
    pub fn party_fit(&self, seats: &[Seat], phones: &[PlayerId]) -> PartyFit {
        let mut fit = PartyFit::default();
        for (controller, phone) in seats.iter().filter_map(|seat| holds(seat, phones)) {
            fit.humans = fit.humans.saturating_add(1);
            let able = match self.play_with {
                PlayWith::Controller => controller,
                PlayWith::Phone => phone,
                PlayWith::ControllerAndPhone => controller && phone,
                PlayWith::ControllerOrPhone => controller || phone,
            };
            if able {
                fit.able = fit.able.saturating_add(1);
                fit.phones = fit.phones.saturating_add(u8::from(phone));
            }
        }
        fit
    }

    /// What stops this party from playing the game, if anything. An empty
    /// party fits everything, as in [`GameMeta::fits_players`].
    pub fn shortfall(&self, seats: &[Seat], phones: &[PlayerId]) -> Option<Shortfall> {
        let fit = self.party_fit(seats, phones);
        if fit.humans == 0 {
            return None;
        }
        if let Some(max) = self.max_players.filter(|max| fit.able > *max) {
            return Some(Shortfall::TooManyPlayers { max });
        }
        let min = self.min_players.unwrap_or(1).max(1);
        if fit.able < min {
            return Some(match self.play_with {
                PlayWith::Phone | PlayWith::ControllerAndPhone if fit.humans >= min => {
                    Shortfall::NeedsPhones { min }
                }
                _ if fit.humans >= min => Shortfall::NeedsControllers { min },
                _ => Shortfall::NeedsPlayers { min },
            });
        }
        match self.min_phones {
            Some(min) if fit.phones < min => Some(Shortfall::NeedsPhones { min }),
            _ => None,
        }
    }

    /// Whether this party, with these phones linked, can play the game.
    pub fn fits_party(&self, seats: &[Seat], phones: &[PlayerId]) -> bool {
        self.shortfall(seats, phones).is_none()
    }

    /// Whether this game can be played by `players` people on one couch.
    ///
    /// An empty party (nobody has joined yet) fits everything: the lobby
    /// should still have something warm ready before the first person sits
    /// down, and refusing to warm anything until someone joins would make the
    /// first transition slow for no reason.
    ///
    /// A missing bound is permissive in that direction. A shelf entry with no
    /// declared range is playable at any count rather than never playable —
    /// silently unplayable games are far harder to notice than a bad fit.
    pub fn fits_players(&self, players: u8) -> bool {
        if players == 0 {
            return true;
        }
        self.min_players.is_none_or(|min| players >= min)
            && self.max_players.is_none_or(|max| players <= max)
    }

    /// How well this game suits `players`, lower being better. Used only to
    /// order games that already fit.
    pub fn fit_distance(&self, players: u8) -> u8 {
        match self.best_players {
            Some(best) => best.abs_diff(players),
            // No declared sweet spot: treat the low end as the intent, which
            // is where a "2–8" party game usually plays best.
            None => self.min_players.map_or(0, |min| min.abs_diff(players)),
        }
    }
}

// ---------------------------------------------------------------------------
// Match settings
// ---------------------------------------------------------------------------
// Games declare the knobs a party may turn (items on/off, stock count, arena
// choice); the daemon owns the current values, validates every write, and
// pushes changes to the game live. Anything that can speak the protocol can
// turn the knobs — the overlay, or an LLM via `gamenight-mcp` ("hey
// GameNight, disable items").

/// A match-setting value on the wire: plain JSON scalars, no tagging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum SettingValue {
    Toggle(bool),
    Number(i64),
    Choice(String),
}

impl std::fmt::Display for SettingValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SettingValue::Toggle(b) => b.fmt(f),
            SettingValue::Number(n) => n.fmt(f),
            SettingValue::Choice(s) => s.fmt(f),
        }
    }
}

/// What kind of knob a setting is, its default, and what values it accepts.
/// Flattened into [`SettingSpec`] on the wire (`"kind": "toggle"`, …).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SettingKind {
    /// On/off.
    Toggle { default: bool },
    /// An integer in `min..=max` (stock count, time limit, score cap).
    Number { default: i64, min: i64, max: i64 },
    /// One of a fixed set of options (arena, game mode).
    Choice {
        default: String,
        options: Vec<String>,
    },
}

impl SettingKind {
    pub fn default_value(&self) -> SettingValue {
        match self {
            SettingKind::Toggle { default } => SettingValue::Toggle(*default),
            SettingKind::Number { default, .. } => SettingValue::Number(*default),
            SettingKind::Choice { default, .. } => SettingValue::Choice(default.clone()),
        }
    }

    /// Would `value` be a legal value for this setting? Error strings are
    /// written to be shown verbatim — to a human or to an LLM correcting
    /// itself.
    pub fn validate(&self, value: &SettingValue) -> Result<(), String> {
        match (self, value) {
            (SettingKind::Toggle { .. }, SettingValue::Toggle(_)) => Ok(()),
            (SettingKind::Number { min, max, .. }, SettingValue::Number(n)) => {
                if (*min..=*max).contains(n) {
                    Ok(())
                } else {
                    Err(format!(
                        "must be an integer between {min} and {max}, got {n}"
                    ))
                }
            }
            (SettingKind::Choice { options, .. }, SettingValue::Choice(c)) => {
                if options.contains(c) {
                    Ok(())
                } else {
                    Err(format!(
                        "must be one of [{}], got '{c}'",
                        options.join(", ")
                    ))
                }
            }
            (SettingKind::Toggle { .. }, other) => {
                Err(format!("expected true or false, got {other}"))
            }
            (SettingKind::Number { min, max, .. }, other) => Err(format!(
                "expected an integer between {min} and {max}, got {other}"
            )),
            (SettingKind::Choice { options, .. }, other) => Err(format!(
                "expected one of [{}], got {other}",
                options.join(", ")
            )),
        }
    }
}

/// One knob a game exposes to the party.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SettingSpec {
    /// Stable identifier (`"items"`, `"stock"`). Unique within the game.
    pub key: String,
    /// Human-readable name (`"Items"`, `"Stock count"`).
    pub label: String,
    /// What the knob does — worth writing well: this is what overlays show
    /// and what an LLM reads to map "disable items" onto a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub kind: SettingKind,
    /// `player`: every player has their own value (their character, their
    /// stick sensitivity), saved with their profile between nights. Sent with
    /// `player_settings`, changed with `set_player_setting`. Default `party`:
    /// one value for everyone.
    #[serde(default, skip_serializing_if = "SettingScope::is_party")]
    pub scope: SettingScope,
}

/// Whose value a [`SettingSpec`] is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SettingScope {
    /// One value for the whole party.
    #[default]
    Party,
    /// Each player their own value.
    Player,
}

impl SettingScope {
    pub fn is_party(&self) -> bool {
        *self == SettingScope::Party
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SettingsAction {
    Set,
    Undo,
    Keep,
}

/// A game's declared settings plus their current values, as broadcast in
/// every [`PartySnapshot`]. Values are effective (defaults merged in) and
/// survive the game process reconnecting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GameSettings {
    pub game: GameId,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub can_undo: bool,
    pub specs: Vec<SettingSpec>,
    /// Party-scoped values only.
    pub values: std::collections::BTreeMap<String, SettingValue>,
    /// Each present player's effective values for the `player`-scoped specs.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub players:
        std::collections::BTreeMap<PlayerId, std::collections::BTreeMap<String, SettingValue>>,
    /// The player whose phone made the last change, for the room log. Absent
    /// when the game itself or the TV menu changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<PlayerId>,
}

/// A stopped game process. Exit codes cannot reliably distinguish a forced
/// close from a crash; only label a known unsuccessful exit as unexpected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GameIssueKind {
    Closed,
    Disconnected,
    ExitedUnexpectedly,
    FailedToStart,
    StartupTimeout,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GameIssue {
    pub game: GameId,
    pub kind: GameIssueKind,
}

/// A button that does something while Back is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BackChordButton {
    Rb,
    Lb,
    B,
    Y,
}

/// What a Back chord does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BackChordAction {
    /// Skip straight to the next game in the queue.
    Next,
    /// Go back to the game played before this one.
    Previous,
    /// Take this controller's player out of the party (asks to confirm).
    Leave,
    /// Report a bug: screenshot the game on screen and ask the phones at
    /// the table what went wrong.
    ReportBug,
}

/// One chord the Back menu offers right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BackChord {
    pub button: BackChordButton,
    pub action: BackChordAction,
    /// Short label for the hint, e.g. "Next: Sideways".
    pub label: String,
}

/// Shown while a controller holds Back: the chords that work right now.
/// Host-owned; lobbies only draw it. Absent when nobody holds Back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BackMenu {
    /// The controller holding Back.
    pub controller: String,
    /// The player on that controller, if it is seated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<PlayerId>,
    pub chords: Vec<BackChord>,
    /// B was pressed once: the next B (Back still held) removes the player.
    #[serde(default)]
    pub confirm_leave: bool,
}

/// The one big object overlays render from. Sent whenever anything changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PartySnapshot {
    /// The Back chord menu, while a controller holds Back (see [`BackMenu`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_menu: Option<BackMenu>,
    /// Host-owned failure of a requested first game. Cleared when resolved or
    /// another game is chosen; never creates a synthetic library entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onboarding_error: Option<String>,
    /// Stopped processes awaiting an explicit retry. Takes precedence over
    /// warming/loading hints. Runtime-owned, including failures before hello.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub game_issues: Vec<GameIssue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presence: Vec<PlayerPresence>,
    pub players: Vec<Player>,
    pub seats: Vec<Seat>,
    /// Players taking a break (`set_break`): in the room, not in the games.
    /// Always sent; a host that leaves it out doesn't know breaks.
    #[serde(default)]
    pub on_break: Vec<PlayerId>,
    pub playlist: PlaylistSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_session: Option<SessionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_session: Option<SessionInfo>,
    /// Exact upcoming playlist occurrence, including while its process launches.
    /// Older hosts omit this; game IDs alone cannot distinguish duplicate entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_game_index: Option<usize>,
    /// The next game starts by itself once it has loaded (Play pressed while
    /// it loads, or autoplay moving on). False: it only loads, and waits for
    /// Play. The room's TV says which, and Y switches between them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start_pending: bool,
    /// Games already played tonight, oldest first.
    pub history: Vec<GameId>,
    pub vote: VoteSnapshot,
    /// Whether the party overlay is up. Opening it pauses the active game;
    /// server-authoritative so every screen agrees.
    #[serde(default)]
    pub overlay_open: bool,
    /// The game shelf: every title the daemon knows, with cover art metadata.
    #[serde(default)]
    pub library: Vec<GameMeta>,
    /// Titles whose process is currently connected (playable right now).
    #[serde(default)]
    pub connected_games: Vec<GameId>,
    /// The game the daemon intends to have warm next, even before a session
    /// for it exists — while its process is still launching, say.
    ///
    /// Without this a screen can only see `warm_session`, so "still starting"
    /// and "nothing to play" look identical, and guessing from the playlist
    /// gets it wrong: the obvious guess is the first entry, which may be the
    /// game that's already running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warming: Option<PlaylistEntry>,
    /// Match settings per game: what each title lets the party tweak, and
    /// the current values. Only games that declared settings appear.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<GameSettings>,
    /// Games arriving in the background right now, most interesting first
    /// (whatever is actually downloading leads). Empty once everything the
    /// party might want is on disk.
    ///
    /// Separate from `library`: these aren't playable yet, and showing them
    /// as shelf entries would offer the party something it can't have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub installs: Vec<InstallStatus>,
    /// What the host has on in the background, if anything.
    ///
    /// `None` is the normal case — most nights nobody has music running, and
    /// a lobby that shows an empty music card on those nights is worse than
    /// one that shows none at all. Screens render this only when it's `Some`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_playing: Option<NowPlaying>,
    /// How loud the games and the lobby are while the host's music plays,
    /// 0 to 100: 100 is both in full, 0 is music only. Absent on a host
    /// that can't set it. See `set_game_volume`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_volume: Option<u8>,
    /// Players with a phone linked to them, whichever way it joined. Games
    /// that need phones count these (see [`PlayWith`]). A seat with a phone
    /// and no controller is a phone-only player.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phones: Vec<PlayerId>,
    /// Phone screens declared by connected games (see [`CompanionScreen`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub companions: Vec<CompanionScreen>,
    /// Plain-text requests declared by connected games (see [`GameCommands`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<GameCommands>,
    /// Phone buttons declared by connected games (see [`GameAction`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<GameActions>,
    /// A newer version of the host app is downloaded and can be applied
    /// with `apply_update` between games. The value is its version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_ready: Option<String>,
    /// Lobbies this host can switch to with `switch_lobby`, the running one
    /// marked `current`. Empty when the host cannot switch (development runs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lobbies: Vec<LobbyChoice>,
    /// What happened in the room tonight, oldest first (see
    /// [`ActivityEntry`]). For phones to read back later; only trusted local
    /// UIs see it, it is stripped from game and lobby snapshots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activity: Vec<ActivityEntry>,
}

impl PartySnapshot {
    /// The seats as games get them: empty where the player is on a break.
    pub fn playing_seats(&self) -> Vec<Seat> {
        let mut seats = self.seats.clone();
        for seat in &mut seats {
            if seat
                .occupant
                .player_id()
                .is_some_and(|id| self.on_break.contains(&id))
            {
                seat.occupant = SeatOccupant::Empty;
            }
        }
        seats
    }
}

/// One line of the room log: someone joined, a game started, a setting
/// changed. The host writes the text, so every phone reads the same words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActivityEntry {
    /// Increasing within one host run (and carried over host updates).
    pub id: u64,
    /// When it happened, in Unix seconds.
    pub at: u64,
    pub kind: ActivityKind,
    /// One short sentence, e.g. "Joep picked up a controller".
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameId>,
}

/// What a room log line is about, for an icon next to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    Joined,
    Left,
    /// A new name or profile for someone already in the room.
    Profile,
    Controller,
    Phone,
    GameStarted,
    /// A round ended, or the game reported a new run or round.
    Round,
    Setting,
    /// Someone pressed one of a game's actions, such as "New round".
    Action,
    /// Something a game chose to report with `room_log`.
    Game,
}

/// A button a game offers on players' phones next to its settings, such as
/// "New round" or "Restart level". Pressing it sends the game
/// `action_triggered` with `key`, and puts a line in the room log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GameAction {
    /// Stable id the game matches on, e.g. `new_round`.
    pub key: String,
    /// The button text, e.g. `New round`.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Ask "are you sure?" first: for actions that throw away play, like a
    /// restart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm: bool,
}

/// The actions a connected game declared with `declare_actions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GameActions {
    pub game: GameId,
    pub actions: Vec<GameAction>,
}

/// A lobby the host can run: bundled with the app or installed locally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LobbyChoice {
    pub id: GameId,
    pub title: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub current: bool,
}

/// Plain-text requests a game accepts with `declare_commands`, such as
/// "geef me 10 End Crystal". Apps and the session assistant send them as
/// `game_command`; the game itself decides what they mean.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GameCommands {
    pub game: GameId,
    /// What a player can ask for in plain words, for a person or an
    /// assistant that turns speech into one of these requests.
    pub description: String,
    /// Requests the game understands as written, e.g. `geef me 10 End Crystal`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<String>,
    /// The game serves MCP tools that change it while it runs (Warp live
    /// control): the path of its local token file, `{"url", "token"}`. The
    /// session assistant then works through those tools on the host instead
    /// of sending `game_command` text to the game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<String>,
}

/// A game's own phone screen: a small web page that GameNight serves to the
/// phones of seated players while that game is active, a native phone app,
/// or both. Games that support asymmetric play (a hidden hand of cards, a
/// god's-eye map) declare one with `declare_companion`; pages talk to the
/// game with `companion_message`, native apps use their own connection.
///
/// A lobby can declare one too, when the host started it with
/// `GAMENIGHT_LOBBY_PHONE=1`. Its page shows while the lobby has the screen,
/// to players who have a phone and no controller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CompanionScreen {
    pub game: GameId,
    /// Page to open, relative to `root`, e.g. `phone/index.html`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Absolute directory the local web server serves files from. Only
    /// trusted local UIs see it; it is stripped from lobby snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<CompanionApp>,
    /// This is the lobby's screen, not a game's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lobby: bool,
}

/// A native phone app for a game, for phone sides a web page can't carry
/// (a full 3D view, say). The GameNight app offers to install and open it;
/// connecting to the game is the app's own business.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CompanionApp {
    /// Shown on the phone, e.g. "The Voice and the Will".
    pub name: String,
    /// Android package to launch, e.g. `io.ontola.godgame`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android: Option<String>,
    /// Where to get the app: an `https://` URL, or a file inside `root`
    /// (such as `god.apk`), which the host then serves on the LAN.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<String>,
}

// ---------------------------------------------------------------------------
// Voting
// ---------------------------------------------------------------------------

/// End-of-game options players stand on with their avatars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum VoteOption {
    Replay,
    Skip,
    NextGame,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VoteSnapshot {
    /// Whether the party is currently being asked to choose.
    ///
    /// Without this, a screen cannot tell "waiting for you to vote" from
    /// "nothing happening": after a game finishes the night stops until the
    /// seated players pick, and a lobby with no way to say so just looks
    /// stuck.
    #[serde(default)]
    pub open: bool,
    /// Which option each player currently stands on.
    pub positions: Vec<(PlayerId, VoteOption)>,
    /// Set once consensus is reached; cleared when the next vote opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided: Option<VoteOption>,
}

// ---------------------------------------------------------------------------
// Messages: anything → daemon
// ---------------------------------------------------------------------------

/// The role a connection announces in its `hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A game process (via an SDK). Receives session lifecycle commands.
    Game,
    /// The configured replacement lobby. Uses one authenticated connection
    /// for party commands, snapshots, focus and runtime-owned input.
    Lobby,
    /// An overlay / controller UI. Receives party snapshots, sends commands.
    Overlay,
}

/// Physical input sampled by the lobby. Controller IDs are opaque host IDs,
/// never indexes into another process's device enumeration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ControllerState {
    pub controller: String,
    /// left x/y, right x/y, left/right trigger; signed values / 32767.
    pub axes: [i16; 6],
    /// A B X Y LB RB Back Start LS RS Up Down Left Right (bits 0..13).
    pub buttons: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Replacement lobby has rendered its first usable frame.
    LobbyReady,
    /// Optional: how far the lobby's own start is, before `lobby_ready`. The
    /// launcher's loading screen shows it. Send it only when the host set
    /// `GAMENIGHT_LOBBY_PROGRESS=1`; older hosts answer with an error.
    LobbyProgress {
        /// Whole percent of the lobby's start, 0 to 100.
        percent: u8,
        /// Optional step in plain words ("compiling shaders").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// Explicitly end the desktop party; a lobby disconnect is not a quit.
    QuitParty,
    /// Retry the configured replacement lobby after a crash. Trusted local UI only.
    RetryLobby,
    /// Restart the host into the update named by `update_ready`, keeping the
    /// party. Lobby only, and only between games.
    ApplyUpdate,
    /// Make `lobby` (one of the party's `lobbies`) the host's lobby and
    /// restart into it, keeping the party. Local lobby UI only, between games.
    SwitchLobby {
        lobby: GameId,
    },
    /// The players whose phone is linked, replacing the previous list. Sent
    /// by the host's web server, which pairs phones with players.
    SetPhones {
        players: Vec<PlayerId>,
    },
    /// Only the authenticated lobby may publish physical input.
    ControllerFrame {
        controllers: Vec<ControllerState>,
    },
    /// Opt into presence and live roster notifications for this prepared session.
    Participation {
        session: SessionId,
        instant_join: bool,
    },
    /// Vibrate the controller on one of this session's seats. Games only, and
    /// only while their session is running in front: a warm or paused game
    /// is ignored. `weak` is the light high-frequency motor (surface, texture),
    /// `strong` the heavy low one (impacts), each 0 to 65535 like XInput.
    /// `ms` is how long it lasts (at most 5000); every message replaces the
    /// previous one for that pad, so send short pulses repeatedly while the
    /// effect should go on, and zero to stop at once.
    Rumble {
        session: SessionId,
        seat: u8,
        weak: u16,
        strong: u16,
        ms: u32,
    },
    /// Meaningful human input (deadzone filtered, at most once a second per device).
    /// Games must supply their active session. Overlays omit it.
    ControllerInput {
        #[serde(default)]
        session: Option<SessionId>,
        controller: String,
    },

    /// Must be the first message on every connection.
    Hello {
        role: Role,
        /// For `Role::Game`: which title this process runs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        game: Option<GameId>,
        /// The launch token from `GAMENIGHT_TOKEN`. Required when the daemon
        /// launched this process; omitted for manually started ones.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        /// This game or lobby knows `music_beat`. Hosts send it to nobody
        /// else: Rust games built before it treat unknown messages as errors.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        music_beat: bool,
    },

    // -- overlay commands ---------------------------------------------------
    /// Walk in, grab a controller, press A. First free seat is yours — or ask
    /// for a specific one with `seat` (falls back to the first free seat if
    /// it's taken).
    JoinParty {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seat: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        library: Vec<GameId>,
    },
    /// Add a player who plays on their phone and holds no controller. Takes
    /// a free seat, or adds one past the controller seats (up to eight).
    JoinPhonePlayer {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar: Option<String>,
    },
    LeaveParty {
        player_id: PlayerId,
    },
    /// Take a break (`on`) or come back. The player leaves the games, the
    /// running one too, and keeps their seat, profile and controller. Games
    /// hear it like a leave and a join; it never restarts one.
    SetBreak {
        player_id: PlayerId,
        on: bool,
    },
    /// Change how a seated player's name reads everywhere (overlay, games
    /// that show `players[].name`).
    RenamePlayer {
        player_id: PlayerId,
        name: String,
    },
    /// Change a player's accent-color hint (see [`Player::color`]).
    SetPlayerSkinColor {
        player_id: PlayerId,
        skin_color: String,
    },
    SetPlayerColor {
        player_id: PlayerId,
        color: String,
    },
    /// Update a player's custom character pixel art avatar.
    SetPlayerAvatar {
        player_id: PlayerId,
        avatar: String,
    },
    /// Tie a player to the profile behind them (`None` clears it), sent by
    /// the host's web server when a profile is picked up. The value never
    /// reaches games: they get a per-game [`Player::profile_key`] derived
    /// from it.
    SetPlayerProfile {
        player_id: PlayerId,
        profile: Option<String>,
    },
    /// Move a player to another place on the couch (see [`Player::couch`]),
    /// shifting the people in between one place over. A position past the
    /// end means the rightmost place.
    SetCouchPosition {
        player_id: PlayerId,
        position: u8,
    },
    AssignSeat {
        seat: u8,
        occupant: SeatOccupant,
    },
    /// Two people trade controllers: swap whoever sits in these two seats.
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
        expected: PlaylistSnapshot,
        from: usize,
        to: usize,
    },
    /// Remove one occurrence only, guarded against concurrent playlist edits.
    RemovePlaylistEntry {
        expected: PlaylistSnapshot,
        index: usize,
    },
    /// Skip to the warm session right now, no vote.
    Next,
    /// Start the game played before the current one (the Game Room TV's
    /// LB, or Back+LB on a controller).
    Previous,
    /// Make this game the next one up: it starts warming immediately
    /// (inserted into the playlist after the current entry if needed).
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
    /// The party overlay came up: the active game pauses.
    OpenOverlay,
    /// The overlay went away: resume, if it was the overlay that paused.
    CloseOverlay,
    /// A player moves their avatar onto an option.
    Vote {
        player_id: PlayerId,
        option: VoteOption,
    },
    /// Pause, resume or skip the host's background music (see
    /// [`NowPlaying`]). Ignored when nothing is playing — there is nothing
    /// for the daemon to talk to.
    MediaControl {
        action: MediaAction,
    },
    /// Crossfade between the host's music and the games: how loud the games
    /// and the lobby are while music plays, 0 (music only) to 100 (both in
    /// full). The host remembers it. Ignored when
    /// [`PartySnapshot::game_volume`] is absent.
    SetGameVolume {
        volume: u8,
    },
    /// Change a match setting. `game` defaults to the active game, so
    /// "disable items" mid-match needs no lookup. The daemon validates the
    /// value against the declared spec and pushes the change to the game.
    SetSetting {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        game: Option<GameId>,
        key: String,
        value: SettingValue,
    },

    /// Change one player's own value of a `player`-scoped setting. A game
    /// sends it from its own menu (the game id comes from the connection);
    /// the host's web server sends it for a phone, with `game`.
    SetPlayerSetting {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        game: Option<GameId>,
        player_id: PlayerId,
        key: String,
        value: SettingValue,
    },

    /// Save one player's own progress for this game (unlocks, stats, a
    /// grimoire): any JSON up to [`PLAYER_DATA_MAX_BYTES`], replacing what was
    /// there. Kept with the player's profile between nights; a guest's data
    /// lasts the night, and moves to their profile when they sign in.
    /// `expected_revision` is the `revision` of the last `player_data` the
    /// game saw (0 when there was none); a stale write is rejected, so two
    /// hosts or two menus never silently overwrite each other. Games only.
    SavePlayerData {
        player_id: PlayerId,
        data: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_revision: Option<u64>,
    },

    /// Atomically validate a settings batch against a live session and revision.
    /// Undo restores the last batch. Keep discards that undo snapshot.
    ControlSettings {
        game: GameId,
        session: SessionId,
        expected_revision: u64,
        player_id: PlayerId,
        action: SettingsAction,
        #[serde(default)]
        values: std::collections::BTreeMap<String, SettingValue>,
    },

    /// Trusted local web server only: the complete current set of download
    /// grants from the cloud, game id to token, for paid games someone
    /// seated owns. Replaces the previous set; an empty map revokes all.
    /// Tokens are secrets: never log or display them.
    DownloadGrants {
        #[serde(default)]
        grants: std::collections::BTreeMap<String, String>,
    },

    /// Trusted local web server only: the account drives this host may sync
    /// its player store with right now, profile owner (`account:<id>`) to
    /// Atomic drive, on the hub at `url` (`wss://host/atomic/ws`). Replaces
    /// the previous set. See `docs/player-store.md`.
    PlayerStoreDrives {
        url: String,
        #[serde(default)]
        drives: std::collections::BTreeMap<String, String>,
    },

    /// Trusted local web server only: preview builds the cloud lets this
    /// table play, because someone seated owns or tests the game. The daemon
    /// installs each one and puts it on the shelf as a playtest.
    Playtests {
        #[serde(default)]
        playtests: Vec<Playtest>,
    },

    // -- game (SDK) messages ------------------------------------------------
    /// Assets loaded, controllers mapped — the session can start instantly.
    Ready {
        session: SessionId,
    },
    /// A round ended. Informational: keep playing; no focus or playlist change.
    Finished {
        session: SessionId,
    },
    /// Optional: one short line for the room log that phones read back,
    /// such as "New run" or "Joep won round 3". Not shown on the TV. Keep it
    /// rare (a round, a run, a level), never per frame; the host drops
    /// floods and cuts text after 120 characters.
    RoomLog {
        session: SessionId,
        text: String,
    },
    /// Optional factual diagnostics, without accounts or recommendation data.
    Performance {
        session: SessionId,
        sample: PerformanceSample,
    },
    /// Optional: how far along warming is, so screens can show something
    /// truthful while the party waits. Send as often as is useful; the
    /// daemon keeps the latest. A game that loads instantly need never send
    /// this — "loading" without a number is still a legitimate state.
    Progress {
        session: SessionId,
        /// Whole percent, 0 to 100. Clamped by the daemon.
        percent: u8,
        /// Optional human-readable step ("generating arena").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// "Get me back to the party." Sent by a game when the player asks for
    /// the lobby (a Back button, Backspace...). The daemon pauses this
    /// session and gives the lobby the screen.
    ///
    /// Games are not allowed to drive the party in general — this is the one
    /// thing they may ask for, because a player stuck inside a game with no
    /// way out is the one failure the party cannot recover from themselves.
    RequestOverlay,
    /// "Somebody just asked for me." Sent by a game when a player reaches for
    /// it directly rather than through the party — on the desktop that means
    /// Cmd+Tab, a Dock click, a click on the window.
    ///
    /// The pair to `request_overlay`, and the same bargain: the game reports
    /// what the human did, the daemon decides what it means. Warm session ->
    /// start it. Paused active session -> resume it. Anything else -> nothing
    /// happens, and no harm done.
    ///
    /// Focus is the one thing the party can always express and GameNight
    /// cannot override — the window server has the final say. Taking it as a
    /// statement of intent turns that from a fight into an instruction: the
    /// game the party switched to is, by definition, the game they want.
    RequestStart,
    /// Declare the match settings this game exposes. Send once after
    /// `welcome` (and again after every reconnect). Replaces any previous
    /// declaration; values the party already changed persist where they are
    /// still valid under the new specs.
    DeclareSettings {
        settings: Vec<SettingSpec>,
    },
    /// Offer a phone screen for this game (see [`CompanionScreen`]). Send
    /// after `welcome`, and again after every reconnect. `root` must be an
    /// absolute directory; `entry` is the page inside it. Declare a page,
    /// an `app`, or both.
    DeclareCompanion {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        root: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<CompanionApp>,
    },
    /// Opaque JSON between a game and phone screens. From a game, `player_id`
    /// addresses one phone and its absence addresses every phone. From a
    /// trusted overlay (the local web server), `game` names the recipient and
    /// `player_id` the phone that sent it.
    CompanionMessage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        game: Option<GameId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        player_id: Option<PlayerId>,
        data: serde_json::Value,
    },
    /// Game only: accept plain-text requests from players (see
    /// [`GameCommands`]). Send after `welcome`, and again after reconnects.
    DeclareCommands {
        description: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        examples: Vec<String>,
        /// See [`GameCommands::mcp`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mcp: Option<String>,
    },
    /// Overlay only: `player_id` asks `game` for something in plain text, as
    /// typed or spoken. The game answers with `command_result` and the same `id`.
    GameCommand {
        game: GameId,
        player_id: PlayerId,
        id: String,
        text: String,
    },
    /// Game only: the outcome of `game_command` `id`, in words for the player.
    CommandResult {
        id: String,
        ok: bool,
        message: String,
    },
    /// Game only: buttons players may press on their phones for this game,
    /// such as "New round" (see [`GameAction`]). Replaces the previous set;
    /// send after `welcome`, again after reconnects, and whenever they change.
    DeclareActions {
        #[serde(default)]
        actions: Vec<GameAction>,
    },
    /// Overlay only: `player_id` pressed the action `key` of `game`, the game
    /// being played. The game receives `action_triggered`.
    TriggerAction {
        game: GameId,
        player_id: PlayerId,
        key: String,
    },
    /// Overlay only: a player's phone screen for `game` connected or left.
    CompanionPresence {
        game: GameId,
        player_id: PlayerId,
        connected: bool,
    },
}

// ---------------------------------------------------------------------------
// Messages: daemon → anything
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// Full controller snapshot, including neutral/released state.
    ControllerFrame {
        controllers: Vec<ControllerState>,
    },
    /// Full authoritative roster/presence for an opted-in session. Apply without
    /// resetting the match. Unknown fields/messages remain optional for old games.
    PartyUpdated {
        session: SessionId,
        seats: Vec<Seat>,
        players: Vec<Player>,
        presence: Vec<PlayerPresence>,
    },
    /// Players of this session changed their details: name, colour, skin,
    /// face or `profile_key` (someone picked up a profile in the lobby). The
    /// same people in the same seats, so apply it to the running match: never
    /// restart or reset over it. Sent to every active session, opted in or
    /// not, with the players it was prepared with.
    PlayersUpdated {
        session: SessionId,
        players: Vec<Player>,
    },

    /// Reply to `hello`.
    Welcome {
        protocol_version: u32,
        party: PartySnapshot,
        /// The Godot addon version this host ships; older copies warn.
        #[serde(default)]
        godot_sdk: u32,
        /// Overlays only: the Atomic agent of the host's player store, which
        /// the cloud lets sync the drives of the accounts seated here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store_agent: Option<String>,
    },
    /// Broadcast to overlays whenever party state changes.
    PartyState {
        party: PartySnapshot,
    },
    /// The Back chord menu changed (shown, armed or gone): the same value
    /// as `party_state.party.back_menu`, sent on its own so lobbies show and
    /// hide it at once instead of waiting for a whole party with its art.
    BackMenu {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        menu: Option<BackMenu>,
    },

    // -- session lifecycle, sent to games -----------------------------------
    /// Warm up: load assets, map the given seats, then reply `ready`.
    Prepare {
        session: SessionId,
        game: GameId,
        seats: Vec<Seat>,
        players: Vec<Player>,
    },
    /// Become the active game *now*. Sent only after `ready`.
    Start {
        session: SessionId,
    },
    Pause {
        session: SessionId,
    },
    Resume {
        session: SessionId,
    },
    /// Tear everything down; the session id will never be used again.
    Dispose {
        session: SessionId,
    },
    /// Sent only to the requesting overlay after an accepted settings batch.
    /// A host acknowledgement, not proof that a next-round change is in play.
    SettingsAccepted {
        game: GameId,
        session: SessionId,
        revision: u64,
    },
    /// A match setting changed; sent to the game that declared it. Apply it
    /// live if a match is running, otherwise from the next match. Also sent
    /// after `declare_settings` for every value the party had already
    /// changed from its default (reconnect re-hydration).
    SettingChanged {
        game: GameId,
        key: String,
        value: SettingValue,
    },

    /// One player's effective values for every `player`-scoped setting the
    /// game declared (defaults merged in). Sent after `declare_settings`,
    /// with every `prepare` and `party_updated`, and whenever the player or
    /// their profile changes one.
    PlayerSettings {
        game: GameId,
        player_id: PlayerId,
        values: std::collections::BTreeMap<String, SettingValue>,
    },

    /// One player's saved progress for this game, as the game last stored it
    /// with `save_player_data`. Sent with every `prepare`, `party_updated` and
    /// `players_updated` for players that have any, and after each accepted
    /// save (with the new `revision`). No message means no saved data yet.
    PlayerData {
        game: GameId,
        player_id: PlayerId,
        data: serde_json::Value,
        revision: u64,
    },

    /// Sent to the persistent lobby game specifically (see
    /// `GameNight::set_lobby_game`) — `active: false` the moment some other
    /// game actually starts, so the lobby can mute itself and step out of
    /// the way; `true` once the party's back with nothing else running. Not
    /// session-scoped: the lobby never has a tracked session of its own to
    /// hang this off of.
    LobbyFocus {
        active: bool,
    },

    /// The beat of the music on the host machine, for games that move to it.
    /// Sent to games and lobbies after `welcome` and whenever it changes;
    /// between messages the beat simply goes on. Without `beat` there is none:
    /// no music, or nothing steady in it. A host that cannot hear music never
    /// sends this message, which means the same.
    MusicBeat {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beat: Option<MusicBeat>,
    },

    /// Phone screen traffic. To a game: `player_id` is the phone that sent
    /// `data`. To overlays: `game` sent it, and `player_id` is the phone it is
    /// for (absent means every phone showing that game).
    CompanionMessage {
        game: GameId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        player_id: Option<PlayerId>,
        data: serde_json::Value,
    },
    /// To a game: a plain-text request from `player_id` (see
    /// `declare_commands`). Answer with `command_result` and the same `id`.
    GameCommand {
        game: GameId,
        player_id: PlayerId,
        id: String,
        text: String,
    },
    /// To overlays: what a game answered to `game_command` `id`.
    CommandResult {
        game: GameId,
        id: String,
        ok: bool,
        message: String,
    },
    /// To a game: `player_id` pressed one of its declared actions on a phone
    /// (see `declare_actions`). The room log already says so.
    ActionTriggered {
        key: String,
        player_id: PlayerId,
    },
    /// To a game: a player's phone screen connected or went away. A game
    /// sends that player its current view when `connected` is true.
    CompanionPresence {
        player_id: PlayerId,
        connected: bool,
    },

    /// Something was rejected. Informational; connections stay open.
    Error {
        message: String,
    },
}

impl ServerMessage {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("protocol types always serialize")
    }
}

impl ClientMessage {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("protocol types always serialize")
    }
}

/// One game's playtest, as the cloud's room poll hands it to a host.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Playtest {
    /// The catalogue entry for the preview build, downloads included.
    pub entry: serde_json::Value,
    /// The preview's version on each platform, for the shelf.
    #[serde(default)]
    pub versions: std::collections::BTreeMap<String, String>,
    /// Unlocks this game's preview downloads. A secret: never log it.
    pub grant: String,
}

// Hand-written so the grant never reaches a log through `{:?}`.
impl std::fmt::Debug for Playtest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Playtest")
            .field("game", &self.entry.get("id"))
            .field("versions", &self.versions)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_guards_accept_whole_floats_from_godot() {
        let echoed: PlaylistSnapshot =
            serde_json::from_str(r#"{"entries":[],"current":0.0,"queued":2.0}"#).unwrap();
        assert_eq!((echoed.current, echoed.queued), (Some(0), 2));
        let plain: PlaylistSnapshot = serde_json::from_str(r#"{"entries":[]}"#).unwrap();
        assert_eq!((plain.current, plain.queued), (None, 0));
        for bad in [
            r#"{"entries":[],"queued":1.5}"#,
            r#"{"entries":[],"current":-1}"#,
        ] {
            assert!(serde_json::from_str::<PlaylistSnapshot>(bad).is_err());
        }
    }

    fn seated(controller: bool) -> (Seat, PlayerId) {
        let id = PlayerId::new();
        let seat = Seat {
            index: 0,
            occupant: SeatOccupant::Local { player_id: id },
            controller: controller.then(|| "ordinal:0".into()),
        };
        (seat, id)
    }

    #[test]
    fn games_count_what_players_hold() {
        let god: GameMeta = serde_json::from_str(
            r#"{"id":"god","title":"God","min_players":2,"max_players":4,
                "play_with":"controller_or_phone","min_phones":1}"#,
        )
        .unwrap();
        let (pad, _) = seated(true);
        let (both, both_id) = seated(true);
        let (phone, phone_id) = seated(false);
        assert_eq!(
            god.shortfall(&[pad.clone(), both.clone()], &[]),
            Some(Shortfall::NeedsPhones { min: 1 })
        );
        assert!(god.fits_party(&[pad.clone(), phone.clone()], &[phone_id]));
        let fit = god.party_fit(
            &[pad.clone(), both.clone(), phone.clone()],
            &[both_id, phone_id],
        );
        assert_eq!((fit.humans, fit.able, fit.phones), (3, 3, 2));

        let mut cards = god.clone();
        cards.play_with = PlayWith::Phone;
        cards.min_phones = None;
        assert_eq!(
            cards.shortfall(&[pad.clone(), both.clone()], &[both_id]),
            Some(Shortfall::NeedsPhones { min: 2 })
        );
        let mut duo = cards.clone();
        duo.play_with = PlayWith::Controller;
        duo.max_players = Some(2);
        // A phone-only player does not take a pad seat.
        assert!(duo.fits_party(&[pad.clone(), both.clone(), phone.clone()], &[phone_id]));
        assert_eq!(
            duo.shortfall(&[pad, phone], &[phone_id]),
            Some(Shortfall::NeedsControllers { min: 2 })
        );
        assert!(!serde_json::to_string(&duo).unwrap().contains("play_with"));
    }

    #[test]
    fn round_trip_client_message() {
        let msg = ClientMessage::Hello {
            role: Role::Game,
            game: Some(GameId::new("towerfall")),
            token: None,
            music_beat: false,
        };
        let json = msg.to_json();
        assert!(json.contains("\"type\":\"hello\""));
        let back: ClientMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn download_grants_are_a_flat_map_and_default_to_none() {
        let msg = ClientMessage::DownloadGrants {
            grants: [("paid-game".to_string(), "tok-1.a".to_string())].into(),
        };
        assert_eq!(
            msg.to_json(),
            r#"{"type":"download_grants","grants":{"paid-game":"tok-1.a"}}"#
        );
        assert_eq!(
            serde_json::from_str::<ClientMessage>(r#"{"type":"download_grants"}"#).unwrap(),
            ClientMessage::DownloadGrants {
                grants: Default::default()
            }
        );
    }

    #[test]
    fn playtests_carry_an_entry_and_never_debug_their_grant() {
        let msg: ClientMessage = serde_json::from_str(
            r#"{"type":"playtests","playtests":[{"entry":{"id":"hexstead"},"versions":{"windows":"0.3.1"},"grant":"9.secret"}]}"#,
        )
        .unwrap();
        let ClientMessage::Playtests { playtests } = &msg else {
            panic!("{msg:?}")
        };
        assert_eq!(playtests[0].versions["windows"], "0.3.1");
        assert!(!format!("{msg:?}").contains("secret"));
        assert_eq!(
            serde_json::from_str::<ClientMessage>(r#"{"type":"playtests"}"#).unwrap(),
            ClientMessage::Playtests { playtests: vec![] }
        );
    }

    #[test]
    fn companion_messages_carry_opaque_json() {
        let msg: ClientMessage = serde_json::from_str(
            r#"{"type":"companion_message","player_id":"7d0c1d59-8c51-4d2e-8f4d-1f7b8b4b5a10","data":{"hand":[1,2]}}"#,
        )
        .unwrap();
        let ClientMessage::CompanionMessage {
            game,
            player_id,
            data,
        } = &msg
        else {
            panic!("wrong variant");
        };
        assert!(game.is_none() && player_id.is_some());
        assert_eq!(data["hand"][1], 2);
        let back: ClientMessage = serde_json::from_str(&msg.to_json()).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn round_trip_server_message() {
        let msg = ServerMessage::Prepare {
            session: SessionId::new(),
            game: GameId::new("duck-game"),
            seats: vec![Seat {
                index: 0,
                occupant: SeatOccupant::Ai,
                controller: None,
            }],
            players: vec![],
        };
        let back: ServerMessage = serde_json::from_str(&msg.to_json()).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let json = r#"{"type":"next","from_a_newer_client":true}"#;
        let msg: ClientMessage = serde_json::from_str(json).unwrap();
        assert_eq!(msg, ClientMessage::Next);
    }

    #[test]
    fn setting_specs_are_flat_on_the_wire() {
        let spec = SettingSpec {
            scope: Default::default(),
            key: "stock".into(),
            label: "Stock count".into(),
            description: Some("Lives per player.".into()),
            kind: SettingKind::Number {
                default: 3,
                min: 1,
                max: 99,
            },
        };
        let json = serde_json::to_string(&spec).unwrap();
        // Flattened: no nested "kind" object, values are plain scalars.
        assert!(json.contains("\"kind\":\"number\""));
        assert!(json.contains("\"default\":3"));
        let back: SettingSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(back, spec);
    }

    #[test]
    fn setting_values_are_plain_scalars() {
        let msg = ClientMessage::SetSetting {
            game: None,
            key: "items".into(),
            value: SettingValue::Toggle(false),
        };
        assert!(msg.to_json().contains("\"value\":false"));
        for (json, want) in [
            ("false", SettingValue::Toggle(false)),
            ("42", SettingValue::Number(42)),
            ("\"volcano\"", SettingValue::Choice("volcano".into())),
        ] {
            assert_eq!(serde_json::from_str::<SettingValue>(json).unwrap(), want);
        }
    }

    #[test]
    fn setting_validation_speaks_human() {
        let stock = SettingKind::Number {
            default: 3,
            min: 1,
            max: 99,
        };
        assert!(stock.validate(&SettingValue::Number(5)).is_ok());
        let err = stock.validate(&SettingValue::Number(500)).unwrap_err();
        assert!(err.contains("between 1 and 99"), "{err}");
        let err = stock.validate(&SettingValue::Toggle(true)).unwrap_err();
        assert!(err.contains("expected an integer"), "{err}");

        let arena = SettingKind::Choice {
            default: "meadow".into(),
            options: vec!["meadow".into(), "volcano".into()],
        };
        let err = arena
            .validate(&SettingValue::Choice("moon".into()))
            .unwrap_err();
        assert!(err.contains("meadow, volcano"), "{err}");
    }

    #[test]
    fn seat_occupant_player_id() {
        let p = PlayerId::new();
        assert_eq!(SeatOccupant::Local { player_id: p }.player_id(), Some(p));
        assert_eq!(SeatOccupant::Ai.player_id(), None);
        assert!(SeatOccupant::Empty.is_empty());
    }
}

#[cfg(test)]
mod addr_tests {
    use super::*;

    /// Whatever we detect must be something another device could dial. The
    /// bug this guards against is a join URL that says `127.0.0.1`, which on
    /// a phone resolves to the phone and silently fails.
    #[test]
    fn lan_ip_is_never_loopback_or_unspecified() {
        if let Some(ip) = lan_ip() {
            assert!(!ip.is_loopback(), "{ip} is loopback, phones can't reach it");
            assert!(!ip.is_unspecified(), "{ip} is unspecified");
        }
        // `None` is legitimate (no network at all) and callers fall back.
    }

    /// The base URL must be well-formed and carry the web port, whether or
    /// not a LAN address was found.
    #[test]
    fn web_base_url_is_well_formed() {
        let url = web_base_url();
        assert!(url.starts_with("http://"), "got {url}");
        assert!(
            url.ends_with(&format!(":{DEFAULT_WEB_PORT}")),
            "{url} must carry the web port"
        );
        assert!(!url.ends_with('/'), "{url} must not have a trailing slash");
    }

    /// When there is a LAN address, the URL has to actually use it rather
    /// than quietly falling back to loopback.
    #[test]
    fn web_base_url_prefers_the_lan_address() {
        if let Some(ip) = lan_ip() {
            assert_eq!(url_host(&web_base_url()), ip.to_string());
        }
    }

    fn url_host(url: &str) -> String {
        url.trim_start_matches("http://")
            .rsplit_once(':')
            .map(|(host, _)| host.to_string())
            .unwrap_or_default()
    }
}
