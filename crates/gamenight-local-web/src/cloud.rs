//! Optional outbound profile and discovery relay. Offline studios never require cloud availability.
mod companion;
pub(crate) mod discovery;
pub(crate) mod live;
pub(crate) mod settings;
use crate::{daemon, profiles, Profile, SharedState};
#[cfg(test)]
use axum::Json;
#[cfg(test)]
use futures_util::SinkExt;
use gamenight_protocol::{ClientMessage, PartySnapshot, PlayerId};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::Duration,
};
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Seat {
    pub(crate) index: u8,
    pub(crate) player: String,
    pub(crate) revision: u64,
}
impl Seat {
    /// Check both parts of a relayed request before acting on it. The studio
    /// tracks unlinks and the daemon knows who currently occupies each seat.
    async fn connect(
        &self,
        state: &SharedState,
    ) -> Result<(daemon::DaemonWs, PartySnapshot, PlayerId), &'static str> {
        let player = PlayerId(uuid::Uuid::parse_str(&self.player).map_err(|_| "Invalid player")?);
        let addr = {
            let local = state.lock().unwrap();
            if local
                .link_revisions
                .get(&player)
                .copied()
                .unwrap_or_default()
                != self.revision
            {
                return Err("Player link changed");
            }
            local.daemon_addr.clone()
        };
        let mut ws = daemon::open_overlay(&addr)
            .await
            .map_err(|error| match error {
                daemon::DaemonError::Unavailable => "Host unavailable",
                _ => "Host disconnected",
            })?;
        let party = daemon::read_welcome(&mut ws)
            .await
            .map_err(|_| "Host did not reply")?;
        if !party
            .seats
            .iter()
            .any(|s| s.index == self.index && s.occupant.player_id() == Some(player))
        {
            return Err("Player left or changed seat");
        }
        Ok((ws, party, player))
    }
}

#[derive(Clone)]
pub(crate) struct Bridge {
    origin: String,
    http: reqwest::Client,
    session: Arc<Mutex<Option<String>>>,
    seats: Arc<Mutex<Vec<Seat>>>,
    waiting: Arc<Mutex<serde_json::Value>>,
    pairing: Arc<Mutex<HashMap<String, CachedPairing>>>,
    pairing_request: Arc<tokio::sync::Mutex<()>>,
    refresh: Arc<tokio::sync::Notify>,
}
#[derive(Clone)]
struct CachedPairing {
    seat: Seat,
    url: String,
    created: std::time::Instant,
}

#[cfg(test)]
mod pairing_tests {
    use super::*;

    #[test]
    fn seat_idle_counts_from_sleep_or_pause_and_wakes_on_input() {
        use gamenight_protocol::{PlayerPresence, PresenceState::*};
        let id = PlayerId(uuid::Uuid::new_v4());
        let seats = [Seat {
            index: 2,
            player: id.0.to_string(),
            revision: 0,
        }];
        let at = |state| {
            [PlayerPresence {
                player_id: id,
                state,
            }]
        };
        let mut quiet = HashMap::new();
        let t0 = std::time::Instant::now();
        let t = |s| t0 + Duration::from_secs(s);
        assert_eq!(seat_idle(&at(Active), false, &seats, &mut quiet, t0)[&2], 0);
        seat_idle(&at(Sleeping), false, &seats, &mut quiet, t(0));
        assert_eq!(
            seat_idle(&at(Sleeping), false, &seats, &mut quiet, t(600))[&2],
            675
        );
        assert_eq!(
            seat_idle(&at(Active), false, &seats, &mut quiet, t(601))[&2],
            0
        );
        // A paused match does not age presence: it counts as quiet itself.
        seat_idle(&at(Active), true, &seats, &mut quiet, t(700));
        assert_eq!(
            seat_idle(&at(Active), true, &seats, &mut quiet, t(800))[&2],
            175
        );
        // No presence (a phone player): left out.
        assert!(seat_idle(&[], false, &seats, &mut quiet, t(900)).is_empty());
    }

    #[test]
    fn a_break_keeps_the_profile_longer_but_not_forever() {
        let id = PlayerId(uuid::Uuid::new_v4());
        let seats = [Seat {
            index: 2,
            player: id.0.to_string(),
            revision: 0,
        }];
        let idle = |secs: u64, on_break: &[PlayerId]| {
            let mut idle = serde_json::json!(BTreeMap::from([(2u8, secs)]));
            excuse_breaks(&mut idle, &seats, on_break);
            idle["2"].as_u64().unwrap()
        };
        assert_eq!(idle(3600, &[]), 3600);
        assert_eq!(idle(3600, &[id]), 0);
        assert_eq!(idle(3 * 3600, &[id]), 5400);
    }

    #[tokio::test]
    async fn cached_ticket_is_stable_but_expires_and_tracks_seat_identity() {
        let seat = Seat {
            index: 0,
            player: "player-a".into(),
            revision: 1,
        };
        // No network server: a valid cached ticket must not send a request.
        let bridge = Bridge {
            origin: "https://gamenight.invalid".into(),
            http: reqwest::Client::new(),
            session: Arc::default(),
            seats: Arc::new(Mutex::new(vec![seat.clone()])),
            waiting: Arc::default(),
            pairing: Arc::new(Mutex::new(HashMap::from([(
                seat.player.clone(),
                CachedPairing {
                    seat: seat.clone(),
                    url: "https://gamenight.invalid/studio#pair=stable".into(),
                    created: std::time::Instant::now(),
                },
            )]))),
            pairing_request: Arc::default(),
            refresh: Arc::default(),
        };
        let query = HashMap::from([("claim".into(), seat.player.clone())]);
        let first = bridge.pairing_url(&query).await.unwrap();
        assert_eq!(
            bridge.pairing_url(&query).await.as_deref(),
            Some(first.as_str())
        );
        bridge.seats.lock().unwrap()[0].revision += 1;
        assert!(bridge.pairing_urls().is_empty());
        assert!(bridge.pairing_url(&query).await.is_none());
        bridge.seats.lock().unwrap()[0] = seat.clone();
        bridge
            .pairing
            .lock()
            .unwrap()
            .get_mut(&seat.player)
            .unwrap()
            .created -= Duration::from_secs(241);
        assert!(bridge.pairing_urls().is_empty());
        assert!(bridge.pairing_url(&query).await.is_none());
    }
}
#[derive(Deserialize)]
struct Registration {
    token: String,
}
#[derive(Deserialize)]
struct Ticket {
    ticket: String,
}
#[derive(Deserialize)]
struct Updates {
    #[serde(default)]
    selection: Option<discovery::Selection>,
    updates: Vec<Update>,
    #[serde(default)]
    pending: Vec<serde_json::Value>,
    #[serde(default)]
    room_code: String,
    /// Players' mods switched on at this table (mods_on.rs).
    #[serde(default)]
    mods: Option<crate::mods_on::Reply>,
    /// Download grants (game id to token) for paid games someone seated
    /// owns: the complete current set. Secrets: never log them.
    #[serde(default)]
    grants: BTreeMap<String, String>,
    /// Preview builds this table may play because someone seated owns or
    /// tests the game. Each carries a secret grant: never log them.
    #[serde(default)]
    playtests: Vec<gamenight_protocol::Playtest>,
    /// The account drives on the cloud's Atomic hub this host's player
    /// store may sync while those accounts are seated here.
    #[serde(default)]
    atomic: Option<AtomicDrives>,
}
#[derive(Deserialize)]
struct AtomicDrives {
    path: String,
    #[serde(default)]
    drives: BTreeMap<String, String>,
}
/// `wss://host/atomic/ws` for the cloud at `origin`.
fn hub_url(origin: &str, path: &str) -> String {
    let origin = origin
        .strip_prefix("https://")
        .map(|rest| format!("wss://{rest}"))
        .or_else(|| {
            origin
                .strip_prefix("http://")
                .map(|rest| format!("ws://{rest}"))
        })
        .unwrap_or_else(|| origin.to_string());
    format!("{origin}{path}")
}
/// What a playtest announcement says, without its short-lived grant.
type PlaytestKey = Vec<(serde_json::Value, BTreeMap<String, String>)>;
fn playtest_key(playtests: &[gamenight_protocol::Playtest]) -> PlaytestKey {
    playtests
        .iter()
        .map(|p| (p.entry.clone(), p.versions.clone()))
        .collect()
}
/// The room log lines the cloud keeps for phones in an online room.
const CLOUD_ACTIVITY: usize = 100;
/// Resend unchanged playtests this often, so a failed download retries with a
/// fresh grant.
const PLAYTEST_RESEND: Duration = Duration::from_secs(300);
#[derive(Deserialize)]
struct Update {
    seat: Seat,
    account: String,
    profile: CloudProfile,
    profile_revision: u64,
}
#[derive(Deserialize)]
struct CloudProfile {
    #[serde(default)]
    preferred_color: Option<String>,
    display_name: String,
    skin_color: String,
    avatar: String,
}
/// The cloud this host talks to, or `None` when it stays offline.
pub fn cloud_origin() -> Option<String> {
    service_origin(
        std::env::var("GAMENIGHT_CLOUD_URL").ok().as_deref(),
        std::env::var("GAMENIGHT_OFFLINE").as_deref() == Ok("1"),
    )
}
fn service_origin(configured: Option<&str>, offline: bool) -> Option<String> {
    if offline {
        return None;
    }
    let origin = configured.unwrap_or("https://splitscreen.club");
    let url = reqwest::Url::parse(origin).ok()?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        tracing::warn!("Cloud profile sync requires an HTTPS origin");
        return None;
    }
    Some(origin.trim_end_matches('/').into())
}

#[cfg(test)]
mod configuration_tests {
    use super::*;

    #[test]
    fn website_downloads_use_central_service_and_offline_is_explicit() {
        assert_eq!(
            service_origin(None, false).as_deref(),
            Some("https://splitscreen.club")
        );
        assert_eq!(service_origin(None, true), None);
        assert_eq!(
            service_origin(Some("https://preview.example/"), false).as_deref(),
            Some("https://preview.example")
        );
        assert_eq!(service_origin(Some("https://preview.example/"), true), None);
        for bad in [
            "",
            "http://192.168.0.85:7913",
            "https://example/studio",
            "https://user:secret@example",
            "https://example/?r=test",
            "https://example/#pair=secret",
        ] {
            assert!(service_origin(Some(bad), false).is_none());
        }
    }
}

/// Bugs reported at the table (Back+Y), waiting for the cloud room.
static BUG_REPORTS: Mutex<Vec<serde_json::Value>> = Mutex::new(Vec::new());
static BUG_REPORTED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Send a bug report to the cloud room (`/v1/lobbies/bug-report`): `id`,
/// `app_version`, `platform`, the `game` in front, its `game_version` and
/// `title`, and a JPEG `screenshot` data URI. The seated phones are then
/// asked what went wrong. Without a cloud room it waits for one.
pub fn report_bug(report: serde_json::Value) {
    if let Ok(mut queue) = BUG_REPORTS.lock() {
        // A night offline keeps the latest few, not every press.
        if queue.len() >= 4 {
            queue.remove(0);
        }
        queue.push(report);
    }
    BUG_REPORTED.notify_one();
}

/// The room's bug panel for the last report the cloud took (its describe
/// link's QR code, what to do), and when: the native room shows it from
/// `/api/player-links` (`bug`), so a table without a linked phone is never
/// told to use one (Joep, 26 November 2026).
static BUG_PANEL: Mutex<Option<(serde_json::Value, std::time::Instant)>> = Mutex::new(None);
/// The cloud keeps a describe link this long.
const BUG_PANEL_TTL: Duration = Duration::from_secs(30 * 60);

/// The bug panel for `/api/player-links`, while its link works.
pub(crate) fn bug_panel() -> Option<serde_json::Value> {
    let panel = BUG_PANEL.lock().ok()?;
    panel
        .as_ref()
        .filter(|(_, at)| at.elapsed() < BUG_PANEL_TTL)
        .map(|(p, _)| p.clone())
}

/// The panel for the cloud's answer to `report`: `asked` phones in the app,
/// and the describe link (`/b/<code>`) as a QR code.
fn bug_panel_for(
    origin: &str,
    report: &serde_json::Value,
    reply: &serde_json::Value,
) -> Option<serde_json::Value> {
    let path = reply["link"].as_str().filter(|p| p.starts_with("/b/"))?;
    let url = format!("{}{path}", origin.trim_end_matches('/'));
    let svg = qrcode::QrCode::new(url.as_bytes())
        .ok()?
        .render::<qrcode::render::svg::Color>()
        .quiet_zone(true)
        .min_dimensions(256, 256)
        .build();
    let short = url
        .split_once("://")
        .map_or(url.as_str(), |(_, rest)| rest)
        .to_string();
    let line = if reply["asked"].as_u64().unwrap_or(0) > 0 {
        "Say it in the Splitscreen Club app, or scan the code with any phone"
    } else {
        "Scan the code with any phone to say what happened · no account needed"
    };
    let title = match report["title"].as_str() {
        Some(title) => format!("What went wrong in {title}?"),
        None => "What went wrong?".to_string(),
    };
    Some(
        serde_json::json!({"id": report["id"], "title": title, "line": line, "link": short, "qr_svg": svg}),
    )
}

/// How long an open beta is played before the table is asked about it
/// (as the browser host and the room's notice, warp lobby.rs `watch_beta`).
const BETA_PLAY: Duration = Duration::from_secs(60);

/// Open betas (`GameMeta::beta`) this host is watching: the one running and
/// since when, and those the cloud was already told about tonight.
#[derive(Default)]
pub(crate) struct BetaWatch {
    running: Option<(gamenight_protocol::GameId, std::time::Instant)>,
    told: std::collections::HashSet<gamenight_protocol::GameId>,
}

impl BetaWatch {
    /// The beta to report now (`{game, title, version}` for
    /// `/v1/lobbies/beta-played`): one that ran a minute or more and is no
    /// longer running (back in the room, paused or over). Once per game.
    pub(crate) fn step(
        &mut self,
        party: &gamenight_protocol::PartySnapshot,
        now: std::time::Instant,
    ) -> Option<serde_json::Value> {
        let running = party
            .active_session
            .as_ref()
            .filter(|s| s.phase == gamenight_protocol::SessionPhase::Running)
            .map(|s| &s.game)
            .filter(|g| party.library.iter().any(|m| &m.id == *g && m.beta));
        if let Some(game) = running {
            if self.running.as_ref().is_none_or(|(g, _)| g != game) {
                self.running = Some((game.clone(), now));
            }
            return None;
        }
        let (game, since) = self.running.take()?;
        if now.duration_since(since) < BETA_PLAY || !self.told.insert(game.clone()) {
            return None;
        }
        let meta = party.library.iter().find(|m| m.id == game)?;
        Some(serde_json::json!({
            "game": game.0,
            "title": meta.title,
            // The cloud groups answers by version; a build without one says "unversioned".
            "version": meta.version.clone().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "unversioned".into()),
        }))
    }
}

/// Bug reports not sent yet (for tests).
#[doc(hidden)]
pub fn queued_bug_reports() -> Vec<serde_json::Value> {
    BUG_REPORTS.lock().unwrap().clone()
}

impl Bridge {
    /// Post queued bug reports. Kept for a later try when the cloud fails.
    async fn send_bug_reports(&self, token: &str) {
        let queued: Vec<_> = std::mem::take(&mut *BUG_REPORTS.lock().unwrap());
        for report in queued {
            let sent = self
                .http
                .post(format!("{}/v1/lobbies/bug-report", self.origin))
                .bearer_auth(token)
                .timeout(Duration::from_secs(60))
                .json(&report)
                .send()
                .await;
            let sent = match sent {
                Ok(r) => {
                    let status = r.status().as_u16();
                    Ok((
                        status,
                        r.json::<serde_json::Value>().await.unwrap_or_default(),
                    ))
                }
                Err(e) => Err(e),
            };
            match sent.as_ref().map(|(status, _)| *status) {
                Ok(200) => {
                    tracing::info!("bug report sent to the cloud room");
                    let reply = sent.map(|(_, reply)| reply).unwrap_or_default();
                    if let Some(panel) = bug_panel_for(&self.origin, &report, &reply) {
                        if let Ok(mut slot) = BUG_PANEL.lock() {
                            *slot = Some((panel, std::time::Instant::now()));
                        }
                    }
                }
                // Refused for good (bad image, too big): retrying will not help.
                Ok(400 | 413) => tracing::warn!("the cloud refused a bug report"),
                _ => {
                    tracing::warn!("could not send a bug report; trying again later");
                    report_bug(report);
                    return;
                }
            }
        }
    }

    pub fn configured() -> Option<Self> {
        let origin = cloud_origin()?;
        Some(Self {
            origin: origin.trim_end_matches('/').into(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .ok()?,
            session: Arc::default(),
            seats: Arc::default(),
            pairing: Arc::default(),
            pairing_request: Arc::default(),
            refresh: Arc::default(),
            waiting: Arc::new(Mutex::new(serde_json::json!({}))),
        })
    }
    /// Poll now: something changed that the lobby waits for.
    pub(crate) fn poll_now(&self) {
        self.refresh.notify_one();
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// The cloud room this host holds, so a restart can keep it.
    pub fn session_token(&self) -> Option<String> {
        self.session.lock().unwrap().clone()
    }
    /// Continue a room registered by the previous process. The cloud keeps a
    /// room for a short while without polls, so the code and phones stay.
    pub fn resume_session(&self, token: String) {
        *self.session.lock().unwrap() = Some(token);
    }

    /// The model's next step for a live-control request (see `live`).
    async fn live_step(&self, body: serde_json::Value) -> Result<serde_json::Value, String> {
        let token = self
            .session_token()
            .ok_or("Not connected to Splitscreen Club")?;
        let response = self
            .http
            .post(format!("{}/v1/lobbies/assistant", self.origin))
            .bearer_auth(token)
            .timeout(Duration::from_secs(90))
            .json(&body)
            .send()
            .await
            .map_err(|_| "The assistant did not respond")?;
        match response.status().as_u16() {
            200 => response
                .json()
                .await
                .map_err(|_| "The assistant answered garbage".into()),
            404 | 409 | 410 => Err("This request is no longer open".into()),
            429 => Err("The assistant needed too many steps and stopped".into()),
            _ => Err("The assistant did not respond".into()),
        }
    }

    pub fn waiting(&self) -> serde_json::Value {
        self.waiting.lock().unwrap().clone()
    }
    pub async fn pickup(
        &self,
        state: &SharedState,
        id: &str,
        player: PlayerId,
    ) -> axum::http::StatusCode {
        use axum::http::StatusCode;
        if state
            .lock()
            .unwrap()
            .bindings
            .values()
            .any(|p| *p == player)
        {
            return StatusCode::CONFLICT;
        }
        let Some((seats, _, _)) = self.snapshot(state).await else {
            return StatusCode::SERVICE_UNAVAILABLE;
        };
        let Some(seat) = seats.iter().find(|s| s.player == player.0.to_string()) else {
            return StatusCode::GONE;
        };
        let Some(token) = self.session.lock().unwrap().clone() else {
            return StatusCode::SERVICE_UNAVAILABLE;
        };
        match self
            .http
            .post(format!("{}/v1/lobbies/pickup", self.origin))
            .bearer_auth(token)
            .json(&serde_json::json!({"pending":id,"seat":seat}))
            .send()
            .await
        {
            Ok(r) => {
                if r.status().is_success() {
                    // The server has accepted the claim. Fetch its authoritative
                    // account/revision now instead of waiting for the heartbeat.
                    self.refresh.notify_one();
                }
                r.status()
            }
            Err(_) => StatusCode::BAD_GATEWAY,
        }
    }
    pub fn pairing_urls(&self) -> HashMap<String, String> {
        let seats = self.seats.lock().unwrap().clone();
        self.pairing
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p)| {
                seats.contains(&p.seat) && p.created.elapsed() < Duration::from_secs(240)
            })
            .map(|(id, p)| (id.clone(), p.url.clone()))
            .collect()
    }
    pub async fn pairing_url(&self, query: &HashMap<String, String>) -> Option<String> {
        let seat = {
            let seats = self.seats.lock().ok()?;
            if let Some(index) = query.get("seat").and_then(|s| s.parse::<u8>().ok()) {
                seats.iter().find(|s| s.index == index).cloned()
            } else {
                let player = query.get("claim")?;
                seats.iter().find(|s| &s.player == player).cloned()
            }
        }?;
        let _guard = self.pairing_request.lock().await;
        if let Some(cached) = self.pairing.lock().ok()?.get(&seat.player) {
            if cached.seat == seat && cached.created.elapsed() < Duration::from_secs(240) {
                return Some(cached.url.clone());
            }
        }
        let token = self.session.lock().ok()?.clone()?;
        let response = self
            .http
            .post(format!("{}/v1/lobbies/ticket", self.origin))
            .bearer_auth(token)
            .json(&serde_json::json!({"index":seat.index}))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let ticket: Ticket = response.json().await.ok()?;
        let url = format!("{}/studio#pair={}", self.origin, ticket.ticket);
        self.pairing.lock().ok()?.insert(
            seat.player.clone(),
            CachedPairing {
                seat,
                url: url.clone(),
                created: std::time::Instant::now(),
            },
        );
        Some(url)
    }
    async fn snapshot(
        &self,
        state: &SharedState,
    ) -> Option<(Vec<Seat>, gamenight_protocol::PartySnapshot, Option<String>)> {
        let addr = state.lock().ok()?.daemon_addr.clone();
        let mut ws = tokio::time::timeout(Duration::from_secs(3), daemon::open_overlay(&addr))
            .await
            .ok()?
            .ok()?;
        let (party, store_agent) = daemon::read_welcome_with_agent(&mut ws).await.ok()?;
        let _ = ws.close(None).await;
        let local = state.lock().ok()?;
        Some((
            party
                .seats
                .iter()
                .filter_map(|s| {
                    s.occupant.player_id().map(|id| Seat {
                        index: s.index,
                        player: id.0.to_string(),
                        revision: *local.link_revisions.get(&id).unwrap_or(&0),
                    })
                })
                .collect(),
            party,
            store_agent,
        ))
    }
    pub async fn run(self, state: SharedState) {
        tokio::spawn(companion::run(self.clone(), state.clone()));
        let mut applied: HashMap<String, (Seat, u64)> = HashMap::new();
        let mut acknowledged: Option<String> = None;
        let mut receipt: Option<serde_json::Value> = None;
        // The plain-text request being carried out, and its answer to come.
        let mut running: Option<(String, tokio::task::JoinHandle<Result<String, String>>)> = None;
        // What the daemon last accepted; resent only when the set changes.
        let mut delivered_grants: Option<BTreeMap<String, String>> = None;
        // The account drives the daemon last took, to resend only changes.
        let mut delivered_drives: Option<BTreeMap<String, String>> = None;
        let mut delivered_playtests: Option<(PlaytestKey, std::time::Instant)> = None;
        // Waiting phones that asked for a seat of their own, tried once each.
        let mut phone_seats: HashMap<String, Option<PlayerId>> = HashMap::new();
        // The newest room log line the cloud has, and when it got it. The log
        // is the largest part of a poll: sent when it changed, and now and
        // then in case the cloud restarted.
        let mut sent_activity: Option<(Option<u64>, std::time::Instant)> = None;
        // The mods revision this host has on disk; None: not synced yet, so
        // the first poll also clears mods left over from an earlier room.
        let mut mods_rev: Option<u64> = None;
        // Since when each player has been quiet (asleep, or in a paused
        // match): the poll's `idle`, after which the cloud lets a profile go.
        let mut quiet: HashMap<PlayerId, std::time::Instant> = HashMap::new();
        let mut beta = BetaWatch::default();
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3)) => {},
                _ = self.refresh.notified() => {},
                _ = BUG_REPORTED.notified() => {},
            }
            let Some((seats, party, store_agent)) = self.snapshot(&state).await else {
                continue;
            };
            *self.seats.lock().unwrap() = seats.clone();
            let mut token = self.session.lock().unwrap().clone();
            if token.is_none() {
                let Ok(response) = self
                    .http
                    .post(format!("{}/v1/lobbies/register", self.origin))
                    .json(&serde_json::json!({"device":state.lock().unwrap().memory.device}))
                    .send()
                    .await
                else {
                    continue;
                };
                if !response.status().is_success() {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    continue;
                }
                let Ok(reg) = response.json::<Registration>().await else {
                    continue;
                };
                token = Some(reg.token);
                *self.session.lock().unwrap() = token.clone();
                applied.clear();
                acknowledged = None;
                receipt = None;
                sent_activity = None;
            }
            if !BUG_REPORTS.lock().unwrap().is_empty() {
                self.send_bug_reports(token.as_deref().unwrap()).await;
            }
            // Out of an open beta: the cloud asks every seated phone in the
            // app how it was (the room's own notice tells the table).
            if let Some(played) = beta.step(&party, std::time::Instant::now()) {
                let sent = self
                    .http
                    .post(format!("{}/v1/lobbies/beta-played", self.origin))
                    .bearer_auth(token.as_deref().unwrap())
                    .timeout(Duration::from_secs(20))
                    .json(&played)
                    .send()
                    .await;
                match sent {
                    Ok(r) if r.status().is_success() => {
                        tracing::info!("asked the table about beta {}", played["game"])
                    }
                    Ok(r) => tracing::warn!("beta feedback: HTTP {}", r.status()),
                    Err(e) => tracing::warn!("beta feedback: {e}"),
                }
            }
            let mut discovery = discovery::snapshot(&party, &acknowledged);
            discovery["agent_receipt"] = receipt.clone().unwrap_or(serde_json::Value::Null);
            let newest = party.activity.last().map(|entry| entry.id);
            let mut body = serde_json::json!({"seats":seats,"discovery":discovery,
            "idle":seat_idle(
                &party.presence,
                // Paused under the room (Back to the lobby) is not quiet: the
                // room's own input keeps presence there (Joep, 20 December:
                // four people in the room lost their profiles mid-evening).
                !party.overlay_open && party.active_session.as_ref().is_some_and(|s| s.phase == gamenight_protocol::SessionPhase::Paused),
                &seats,
                &mut quiet,
                std::time::Instant::now(),
            )});
            excuse_breaks(&mut body["idle"], &seats, &party.on_break);
            if let Some(agent) = &store_agent {
                body["atomic_agent"] = serde_json::json!(agent);
            }
            if sent_activity
                .is_none_or(|(sent, at)| sent != newest || at.elapsed() > PLAYTEST_RESEND)
            {
                let skip = party.activity.len().saturating_sub(CLOUD_ACTIVITY);
                body["activity"] = serde_json::json!(&party.activity[skip..]);
            }
            let Ok(response) = self
                .http
                .post(format!("{}/v1/lobbies/poll", self.origin))
                .bearer_auth(token.unwrap())
                .json(&body)
                .send()
                .await
            else {
                continue;
            };
            if response.status().is_success() && body.get("activity").is_some() {
                sent_activity = Some((newest, std::time::Instant::now()));
            }
            if response.status() == 401 {
                *self.session.lock().unwrap() = None;
                self.pairing.lock().unwrap().clear();
                *self.waiting.lock().unwrap() = serde_json::json!({});
                continue;
            }
            if !response.status().is_success() {
                continue;
            }
            let Ok(updates) = response.json::<Updates>().await else {
                continue;
            };
            *self.waiting.lock().unwrap() =
                serde_json::json!({"room_code":updates.room_code,"pending":updates.pending});
            let mods = updates.mods.clone().unwrap_or_default();
            if mods_rev != Some(mods.rev) {
                for line in crate::mods_on::apply(&self.http, &self.origin, &mods).await {
                    tracing::info!("{line}");
                }
                mods_rev = Some(mods.rev);
            }
            // Apply confirmed profiles before lower-priority ticket requests.
            // Players a profile left this poll; they must not keep its name.
            let mut vacated = retire_unreported(&mut state.lock().unwrap(), &updates.updates);
            applied.retain(|account, _| updates.updates.iter().any(|u| &u.account == account));
            for u in &updates.updates {
                if !seats.contains(&u.seat)
                    || applied.get(&u.account) == Some(&(u.seat.clone(), u.profile_revision))
                {
                    continue;
                }
                let Ok(uuid) = uuid::Uuid::parse_str(&u.seat.player) else {
                    continue;
                };
                let player = PlayerId(uuid);
                let id = format!("cloud_{}", u.account);
                {
                    let mut local = state.lock().unwrap();
                    if *local.link_revisions.get(&player).unwrap_or(&0) != u.seat.revision {
                        continue;
                    }
                    // The cloud decides who holds a cloud seat: an account it
                    // moved elsewhere gives this one up and is applied again.
                    let moved: Vec<_> = local
                        .bindings
                        .iter()
                        .filter(|(bound, p)| {
                            **p == player && *bound != &id && bound.starts_with("cloud_")
                        })
                        .map(|(bound, _)| bound.clone())
                        .collect();
                    for bound in moved {
                        local.bindings.remove(&bound);
                        applied.remove(&bound["cloud_".len()..]);
                    }
                    if local
                        .bindings
                        .iter()
                        .any(|(bound, p)| *p == player && bound != &id)
                    {
                        *local.link_revisions.entry(player).or_default() += 1;
                        continue;
                    }
                    if let Some(old) = local
                        .bindings
                        .get(&id)
                        .copied()
                        .filter(|old| *old != player)
                    {
                        tracing::info!(
                            "profile {id} left player {old:?}: the cloud moved it to another seat"
                        );
                        local.bindings.remove(&id);
                        vacated.push(old);
                    }
                    local.profiles.insert(
                        id.clone(),
                        Profile {
                            id: id.clone(),
                            username: u.profile.display_name.clone(),
                            skin_color: u.profile.skin_color.clone(),
                            preferred_color: u.profile.preferred_color.clone(),
                            avatar: u.profile.avatar.clone(),
                        },
                    );
                }
                if profiles::claim(&state, &id, player, u.seat.revision)
                    .await
                    .is_ok()
                {
                    applied.insert(u.account.clone(), (u.seat.clone(), u.profile_revision));
                }
            }
            let present: Vec<_> = party.players.iter().map(|p| p.id).collect();
            let (vacant, addr) = {
                let local = state.lock().unwrap();
                (
                    still_vacant(&local, vacated, &present),
                    local.daemon_addr.clone(),
                )
            };
            for player in vacant {
                tracing::info!("player {player:?} gets a guest name: no profile holds it any more");
                profiles::anonymize_player(&addr, player).await;
            }
            // A phone that asked to play on its own gets a player first; the
            // cloud links it once a poll has reported that player's seat.
            for (id, player) in phone_seats.clone() {
                if !updates.pending.iter().any(|p| p["id"] == id.as_str()) {
                    phone_seats.remove(&id);
                    // Linked when the cloud reports an account on its seat.
                    let linked = player.is_some_and(|player| {
                        updates
                            .updates
                            .iter()
                            .any(|u| u.seat.player == player.0.to_string())
                    });
                    if let (Some(player), false) = (player, linked) {
                        crate::phones::remove(&state, player).await;
                    }
                }
            }
            for waiting in updates.pending.iter().filter(|p| p["phone_seat"] == true) {
                let Some(id) = waiting["id"].as_str() else {
                    continue;
                };
                match phone_seats.get(id).copied() {
                    None => {
                        let player = crate::phones::create(&state, &waiting["profile"])
                            .await
                            .ok();
                        phone_seats.insert(id.to_string(), player);
                        self.refresh.notify_one();
                    }
                    Some(Some(player))
                        if seats.iter().any(|s| s.player == player.0.to_string()) =>
                    {
                        let status = self.pickup(&state, id, player).await;
                        tracing::info!(%status, "linking a phone player");
                        if !status.is_success() && status != axum::http::StatusCode::GONE {
                            crate::phones::remove(&state, player).await;
                            phone_seats.insert(id.to_string(), None);
                        }
                    }
                    _ => {}
                }
            }
            // Before applying a selection, so a newly granted game is already
            // eligible when the party picks it.
            if delivered_grants.as_ref() != Some(&updates.grants)
                && deliver_grants(&state, &updates.grants).await
            {
                delivered_grants = Some(updates.grants.clone());
            }
            if let Some(atomic) = &updates.atomic {
                if delivered_drives.as_ref() != Some(&atomic.drives)
                    && deliver(
                        &state,
                        ClientMessage::PlayerStoreDrives {
                            url: hub_url(&self.origin, &atomic.path),
                            drives: atomic.drives.clone(),
                        },
                    )
                    .await
                {
                    delivered_drives = Some(atomic.drives.clone());
                }
            }
            let key = playtest_key(&updates.playtests);
            if !updates.playtests.is_empty()
                && delivered_playtests
                    .as_ref()
                    .is_none_or(|(known, at)| *known != key || at.elapsed() > PLAYTEST_RESEND)
                && deliver(
                    &state,
                    ClientMessage::Playtests {
                        playtests: updates.playtests.clone(),
                    },
                )
                .await
            {
                delivered_playtests = Some((key, std::time::Instant::now()));
            }
            if let Some((id, task)) = running.take_if(|(_, task)| task.is_finished()) {
                let result = task
                    .await
                    .unwrap_or_else(|_| Err("The request failed".into()));
                receipt = Some(serde_json::json!({"id":id,"ok":result.is_ok(),
                    "message":match result {Ok(m)|Err(m)=>m}}));
                self.refresh.notify_one();
            }
            if let Some(selection) = &updates.selection {
                // Both the host roster and the latest cloud update must agree
                // on the player, seat and link revision for every request.
                let sender = updates
                    .updates
                    .iter()
                    .find(|update| update.seat == selection.seat)
                    .filter(|_| seats.contains(&selection.seat));
                if selection.game_command.is_some() {
                    // A request may take a minute (live control); polls go on.
                    if receipt.as_ref().and_then(|r| r["id"].as_str()) != Some(&selection.id)
                        && running.as_ref().is_none_or(|(id, _)| *id != selection.id)
                    {
                        if let Some(sender) = sender {
                            let (bridge, state, selection) =
                                (self.clone(), state.clone(), selection.clone());
                            let asker = format!("account:{}", sender.account);
                            running = Some((
                                selection.id.clone(),
                                tokio::spawn(async move {
                                    settings::run_command(
                                        &state,
                                        &selection,
                                        Some(&bridge),
                                        Some(&asker),
                                    )
                                    .await
                                }),
                            ));
                        } else {
                            receipt = Some(serde_json::json!({"id":selection.id,"ok":false,
                                "message":"Player is no longer linked to this room"}));
                        }
                    }
                } else if selection.command.is_some() {
                    if receipt.as_ref().and_then(|r| r["id"].as_str()) != Some(&selection.id) {
                        let result = if sender.is_some() {
                            settings::apply(&state, selection).await
                        } else {
                            Err("Player is no longer linked to this room".into())
                        };
                        receipt = Some(serde_json::json!({"id":selection.id,"ok":result.is_ok(),
                            "message":match result {Ok(())=>"Host accepted the settings. They take effect at the time specified by the game.".to_string(),Err(e)=>e}}));
                    }
                } else if acknowledged.as_ref() != Some(&selection.id)
                    && sender.is_some()
                    && discovery::apply(&state, selection).await
                {
                    acknowledged = Some(selection.id.clone());
                }
            }
            self.pairing
                .lock()
                .unwrap()
                .retain(|_, p| seats.contains(&p.seat));
            for seat in &seats {
                let query = HashMap::from([("claim".into(), seat.player.clone())]);
                tokio::select! {
                    _ = self.pairing_url(&query) => {},
                    _ = self.refresh.notified() => {
                        // A slow ticket endpoint must not hold up a pickup.
                        // Keep the wake permit for the next full poll.
                        self.refresh.notify_one();
                        break;
                    },
                }
            }
        }
    }
}

/// The cloud is the authority on cloud links. Drop every local one it no
/// longer reports, not only those this process applied: a party carried over
/// an update or a room registered again keeps links the cloud never sent here.
/// Such a stale link held its seat, so each phone that chose that seat was
/// unlinked again a few seconds later. A seat another account takes over in
/// the same poll keeps its revision, so that account's link still applies.
fn retire_unreported(local: &mut crate::ServerState, updates: &[Update]) -> Vec<PlayerId> {
    let retired: Vec<_> = local
        .bindings
        .iter()
        .filter(|(id, _)| {
            id.strip_prefix("cloud_")
                .is_some_and(|account| !updates.iter().any(|u| u.account == account))
        })
        .map(|(id, player)| (id.clone(), *player))
        .collect();
    let mut vacated = Vec::new();
    for (id, player) in retired {
        // Why a profile leaves a seat, for the host's log (Joep, 20 December:
        // names went to guest names and the log said nothing).
        tracing::info!(
            "profile {id} left player {player:?}: the cloud no longer reports that account on this room (dropped as away, left in the app, or moved)"
        );
        local.bindings.remove(&id);
        let revision = *local.link_revisions.get(&player).unwrap_or(&0);
        let taken_over = updates
            .iter()
            .any(|u| u.seat.player == player.0.to_string() && u.seat.revision == revision);
        if !taken_over {
            *local.link_revisions.entry(player).or_default() += 1;
        }
        vacated.push(player);
    }
    vacated
}

/// Seconds each seat's player has been quiet, by seat index: asleep (no
/// controller input for 75 s, see the core's presence) or in a paused match,
/// counted from when that started plus the 75 s before sleep. Players the
/// party has no presence for (phone players) are left out: they never time
/// out on this side, their phone tells the cloud.
fn seat_idle(
    presence: &[gamenight_protocol::PlayerPresence],
    paused: bool,
    seats: &[Seat],
    quiet: &mut HashMap<PlayerId, std::time::Instant>,
    now: std::time::Instant,
) -> BTreeMap<u8, u64> {
    use gamenight_protocol::PresenceState;
    quiet.retain(|id, _| presence.iter().any(|p| p.player_id == *id));
    for p in presence {
        if p.state == PresenceState::Sleeping || paused {
            quiet.entry(p.player_id).or_insert(now);
        } else {
            quiet.remove(&p.player_id);
        }
    }
    seats
        .iter()
        .filter_map(|seat| {
            let player = presence
                .iter()
                .find(|p| p.player_id.0.to_string() == seat.player)?;
            let since = quiet.get(&player.player_id);
            Some((
                seat.index,
                since.map_or(0, |at| now.duration_since(*at).as_secs() + 75),
            ))
        })
        .collect()
}

/// How much longer than anyone else someone on a break may be quiet: their
/// seat waits for them, but not all night after they went home.
const BREAK_SECONDS: u64 = 90 * 60;

fn excuse_breaks(idle: &mut serde_json::Value, seats: &[Seat], on_break: &[PlayerId]) {
    for seat in seats {
        if !on_break.iter().any(|id| id.0.to_string() == seat.player) {
            continue;
        }
        if let Some(secs) = idle.get_mut(seat.index.to_string()) {
            *secs = secs
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(BREAK_SECONDS)
                .into();
        }
    }
}

/// Controller players a profile left that nobody claimed since. Phone players
/// leave by themselves once their phone is gone.
fn still_vacant(
    local: &crate::ServerState,
    mut vacated: Vec<PlayerId>,
    present: &[PlayerId],
) -> Vec<PlayerId> {
    vacated.sort_by_key(|p| p.0);
    vacated.dedup();
    vacated.retain(|player| {
        !local.bindings.values().any(|p| p == player)
            && !local.phone_players.contains_key(player)
            && present.contains(player)
    });
    vacated
}

/// Hand the daemon the current download grants. False when it could not be
/// reached, so the next poll tries again.
async fn deliver_grants(state: &SharedState, grants: &BTreeMap<String, String>) -> bool {
    deliver(
        state,
        ClientMessage::DownloadGrants {
            grants: grants.clone(),
        },
    )
    .await
}

/// Send the daemon one message. False when it could not be reached.
async fn deliver(state: &SharedState, message: ClientMessage) -> bool {
    let Ok((mut ws, _)) = daemon::connect(state).await else {
        return false;
    };
    let sent = daemon::send(&mut ws, message).await.is_ok();
    let _ = ws.close(None).await;
    sent
}

#[cfg(test)]
mod grant_tests {
    #[test]
    fn an_open_beta_played_a_minute_asks_the_table_once() {
        fn party(phase: Option<&str>) -> gamenight_protocol::PartySnapshot {
            let mut v = serde_json::json!({"vote": {"positions": []}, "history": [], "playlist": {"entries": []}, "seats": [], "players": []});
            v["library"] = serde_json::json!([{"id": "dead-miles", "title": "Dead Miles", "beta": true}, {"id": "pong", "title": "Pong"}]);
            v["active_session"] = match phase {
                Some(p) => {
                    serde_json::json!({"id": "00000000-0000-0000-0000-000000000001", "game": "dead-miles", "phase": p})
                }
                None => serde_json::Value::Null,
            };
            serde_json::from_value(v).unwrap()
        }
        let t0 = std::time::Instant::now();
        let mut watch = BetaWatch::default();
        assert!(watch.step(&party(Some("running")), t0).is_none());
        // Paused after a few seconds: too short to ask.
        assert!(watch
            .step(&party(Some("paused")), t0 + Duration::from_secs(5))
            .is_none());
        assert!(watch
            .step(&party(Some("running")), t0 + Duration::from_secs(10))
            .is_none());
        let asked = watch
            .step(&party(None), t0 + Duration::from_secs(90))
            .unwrap();
        assert_eq!(
            asked,
            serde_json::json!({"game": "dead-miles", "title": "Dead Miles", "version": "unversioned"})
        );
        // Once per game.
        assert!(watch
            .step(&party(Some("running")), t0 + Duration::from_secs(100))
            .is_none());
        assert!(watch
            .step(&party(None), t0 + Duration::from_secs(300))
            .is_none());
    }

    use super::*;

    #[test]
    fn polls_without_grants_mean_none() {
        let updates: Updates = serde_json::from_str(r#"{"updates":[]}"#).unwrap();
        assert!(updates.grants.is_empty());
        let updates: Updates =
            serde_json::from_str(r#"{"updates":[],"grants":{"paid-game":"tok-1.a"}}"#).unwrap();
        assert_eq!(updates.grants["paid-game"], "tok-1.a");
        assert!(updates.playtests.is_empty());
        let updates: Updates = serde_json::from_str(
            r#"{"updates":[],"playtests":[{"entry":{"id":"hexstead"},"versions":{"windows":"0.3.1"},"grant":"9.a"}]}"#,
        )
        .unwrap();
        assert_eq!(playtest_key(&updates.playtests)[0].1["windows"], "0.3.1");
    }
}

#[cfg(test)]
mod pickup_tests {
    use super::*;
    use axum::{routing::post, Router};
    use tokio::net::TcpListener;

    async fn pickup_fixture(stale: bool) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let host = tokio::spawn(gamenight_daemon::run_with_library(listener, Vec::new()));
        let state = Arc::new(Mutex::new(crate::ServerState::new(addr)));
        let (mut ws, _) = daemon::connect(&state).await.unwrap();
        for name in ["Guest", "Other"] {
            ws.send(tokio_tungstenite::tungstenite::Message::Text(
                ClientMessage::JoinParty {
                    name: name.into(),
                    seat: None,
                    color: None,
                    avatar: None,
                    library: vec![],
                }
                .to_json(),
            ))
            .await
            .unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bridge = Bridge {
            origin: format!("http://{}", listener.local_addr().unwrap()),
            http: reqwest::Client::new(),
            session: Arc::new(Mutex::new(Some("fixture".into()))),
            seats: Arc::default(),
            waiting: Arc::default(),
            pairing: Arc::default(),
            pairing_request: Arc::default(),
            refresh: Arc::default(),
        };
        state.lock().unwrap().cloud = Some(bridge.clone());
        let seats = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let (seats, _, _) = bridge.snapshot(&state).await.unwrap();
                if seats.len() == 2 {
                    break seats;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let player = PlayerId(uuid::Uuid::parse_str(&seats[0].player).unwrap());
        let claimed: Arc<Mutex<Option<serde_json::Value>>> = Arc::default();
        let ticket_started = Arc::new(tokio::sync::Notify::new());
        let confirmed = Arc::new(tokio::sync::Notify::new());
        let app = Router::new()
            .route("/v1/lobbies/pickup", post({
                let claimed = claimed.clone(); let state = state.clone();
                move |Json(body): Json<serde_json::Value>| {
                    let claimed = claimed.clone(); let state = state.clone();
                    async move {
                        if body["pending"] == "rejected" { return axum::http::StatusCode::GONE; }
                        *claimed.lock().unwrap() = Some(body["seat"].clone());
                        if stale { *state.lock().unwrap().link_revisions.entry(player).or_default() += 1; }
                        axum::http::StatusCode::NO_CONTENT
                    }
                }
            }))
            .route("/v1/lobbies/poll", post({
                let claimed = claimed.clone(); let confirmed = confirmed.clone();
                move |Json(body): Json<serde_json::Value>| {
                    let claimed = claimed.clone(); let confirmed = confirmed.clone();
                    async move {
                        assert_eq!(body["seats"].as_array().unwrap().len(), 2);
                        assert!(body["discovery"].is_object(), "pickup must preserve discovery");
                        let updates = claimed.lock().unwrap().as_ref().map(|seat| {
                            confirmed.notify_one();
                            vec![serde_json::json!({"seat":seat,"account":"fixture-account","profile_revision":7,
                                "profile":{"display_name":"Ada","skin_color":"#ff0000","avatar":"fixture-face"}})]
                        }).unwrap_or_default();
                        Json(serde_json::json!({"updates":updates,"room_code":"ABCDEF"}))
                    }
                }
            }))
            .route("/v1/lobbies/ticket", post({
                let started = ticket_started.clone();
                move || { let started = started.clone(); async move {
                    started.notify_one();
                    std::future::pending::<()>().await;
                    Json(serde_json::json!({"ticket":"unused"}))
                }}
            }));
        let cloud = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        // Rejected claims cannot trigger a profile refresh.
        assert_eq!(
            bridge.pickup(&state, "rejected", player).await,
            axum::http::StatusCode::GONE
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(50), bridge.refresh.notified())
                .await
                .is_err()
        );
        let runner = tokio::spawn(bridge.clone().run(state.clone()));
        bridge.refresh.notify_one();
        tokio::time::timeout(Duration::from_secs(2), ticket_started.notified())
            .await
            .unwrap();
        assert_eq!(
            bridge.pickup(&state, "accepted", player).await,
            axum::http::StatusCode::NO_CONTENT
        );
        // Both the 3s heartbeat and an indefinitely blocked ticket must be bypassed.
        tokio::time::timeout(Duration::from_secs(2), confirmed.notified())
            .await
            .unwrap();
        if stale {
            tokio::time::timeout(Duration::from_secs(2), ticket_started.notified())
                .await
                .unwrap();
            let (_, party, _) = bridge.snapshot(&state).await.unwrap();
            assert_ne!(
                party.players.iter().find(|p| p.id == player).unwrap().name,
                "Ada"
            );
            assert!(state.lock().unwrap().bindings.is_empty());
        } else {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let (_, party, _) = bridge.snapshot(&state).await.unwrap();
                    let p = party.players.iter().find(|p| p.id == player).unwrap();
                    // Name and avatar arrive as separate daemon commands. Wait
                    // for the complete profile within the same latency bound.
                    if p.name == "Ada" && p.avatar.as_deref() == Some("fixture-face") {
                        assert_eq!(party.players.len(), 2);
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
        runner.abort();
        cloud.abort();
        host.abort();
        let _ = ws.close(None).await;
    }

    #[tokio::test]
    async fn successful_pickup_interrupts_ticket_and_applies_profile_without_heartbeat_delay() {
        pickup_fixture(false).await;
    }
    #[tokio::test]
    async fn immediate_pickup_refresh_still_rejects_an_unlinked_seat() {
        pickup_fixture(true).await;
    }
}

#[cfg(test)]
mod retire_tests {
    use super::*;

    fn update(account: &str, player: PlayerId, revision: u64) -> Update {
        serde_json::from_value(serde_json::json!({
            "seat":{"index":0,"player":player.0.to_string(),"revision":revision},
            "account":account,"profile_revision":1,
            "profile":{"display_name":"Joep","skin_color":"#abcdef","avatar":""}
        }))
        .unwrap()
    }

    #[test]
    fn a_stale_cloud_link_gives_its_seat_to_the_phone_that_chose_it() {
        let mut local = crate::ServerState::new("127.0.0.1:1".into());
        let seat = PlayerId(uuid::Uuid::new_v4());
        let other = PlayerId(uuid::Uuid::new_v4());
        let lan = PlayerId(uuid::Uuid::new_v4());
        // Carried from before an update or a new room: the cloud never sent it.
        local.bindings.insert("cloud_old".into(), seat);
        local.bindings.insert("cloud_gone".into(), other);
        local.bindings.insert("lan-profile".into(), lan);
        local.link_revisions.insert(seat, 3);
        retire_unreported(&mut local, &[update("guest:phone", seat, 3)]);
        assert_eq!(local.bindings.len(), 1, "only the LAN link stays");
        assert!(local.bindings.contains_key("lan-profile"));
        // The phone's claim still matches the seat, so it applies.
        assert_eq!(local.link_revisions[&seat], 3);
        // A seat nobody takes over is revoked like before.
        assert_eq!(local.link_revisions[&other], 1);
    }

    #[test]
    fn a_profile_that_left_a_controller_player_leaves_its_name_behind_too() {
        let mut local = crate::ServerState::new("127.0.0.1:1".into());
        let seat = PlayerId(uuid::Uuid::new_v4());
        let other = PlayerId(uuid::Uuid::new_v4());
        let phone = PlayerId(uuid::Uuid::new_v4());
        local.bindings.insert("cloud_old".into(), seat);
        local.bindings.insert("cloud_gone".into(), other);
        local.bindings.insert("cloud_phone".into(), phone);
        local.phone_players.insert(phone, true);
        local.link_revisions.insert(seat, 3);
        let vacated = retire_unreported(&mut local, &[update("guest:phone", seat, 3)]);
        // The phone's link lands on `seat` later in the same poll.
        local.bindings.insert("cloud_guest:phone".into(), seat);
        let present = [seat, other, phone];
        assert_eq!(still_vacant(&local, vacated.clone(), &present), vec![other]);
        // A player that already left needs no new name.
        assert!(still_vacant(&local, vacated, &[seat, phone]).is_empty());
    }
}

#[cfg(test)]
mod bug_report_tests {
    use super::*;
    use axum::{routing::post, Json, Router};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn bug_reports_reach_the_cloud_room_and_wait_when_it_is_down() {
        let up = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let received: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
        let app = Router::new().route(
            "/v1/lobbies/bug-report",
            post({
                let (up, received) = (up.clone(), received.clone());
                move |headers: axum::http::HeaderMap, Json(body): Json<serde_json::Value>| {
                    let (up, received) = (up.clone(), received.clone());
                    async move {
                        assert_eq!(headers["authorization"], "Bearer room-token");
                        if !up.load(std::sync::atomic::Ordering::SeqCst) {
                            return Err(axum::http::StatusCode::SERVICE_UNAVAILABLE);
                        }
                        received.lock().unwrap().push(body);
                        Ok(Json(
                            serde_json::json!({"id": "x", "asked": 0, "link": "/b/abcdefghjk"}),
                        ))
                    }
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let bridge = Bridge {
            origin,
            http: reqwest::Client::new(),
            session: Arc::default(),
            seats: Arc::default(),
            waiting: Arc::default(),
            pairing: Arc::default(),
            pairing_request: Arc::default(),
            refresh: Arc::default(),
        };
        let id = uuid::Uuid::new_v4().to_string();
        report_bug(
            serde_json::json!({"id": id, "app_version": "1", "platform": "windows", "title": "Dead Miles"}),
        );
        bridge.send_bug_reports("room-token").await;
        assert!(received.lock().unwrap().is_empty());
        assert!(
            queued_bug_reports().iter().any(|r| r["id"] == id),
            "kept for later"
        );
        up.store(true, std::sync::atomic::Ordering::SeqCst);
        bridge.send_bug_reports("room-token").await;
        assert!(received.lock().unwrap().iter().any(|r| r["id"] == id));
        assert!(!queued_bug_reports().iter().any(|r| r["id"] == id));
        // The room shows the describe link for players without a phone.
        let panel = bug_panel().expect("a bug panel");
        assert_eq!(panel["title"], "What went wrong in Dead Miles?");
        assert!(panel["link"].as_str().unwrap().ends_with("/b/abcdefghjk"));
        assert!(panel["line"].as_str().unwrap().starts_with("Scan the code"));
        assert!(panel["qr_svg"].as_str().unwrap().contains("<svg"));
    }
}
