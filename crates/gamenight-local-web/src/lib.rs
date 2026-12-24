use axum::{
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
mod cloud;
pub use cloud::{cloud_origin, queued_bug_reports, report_bug};
mod companion;
mod daemon;
mod dev_catalog;
mod dev_web;
pub mod host_lobby;
mod local_room;
mod memory;
pub mod mods_on;
mod onboarding;
mod phones;
mod playlist;
mod profiles;
pub use profiles::{JoinSessionRequest, Profile};
mod room_controls;
mod docs_pages {
    include!("../../../web/docs-routes.rs");
}
use gamenight_protocol::PlayerId;
use qrcode::render::svg;
use qrcode::QrCode;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Pick rustls' crypto backend for this process, once. Every `wss://`
/// connection goes through rustls' process default, and with both ring and
/// aws-lc-rs in the build there is none until someone installs one: without
/// this, the first TLS connection panics.
pub fn install_tls_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // Err means another one is installed already, which is just as good.
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Which phone drives which player, and the room they joined, kept across a
/// host restart for an update. Player ids survive that restart, so the
/// bindings stay valid and phones carry on without scanning again.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct WebCarry {
    pub profiles: HashMap<String, Profile>,
    pub bindings: HashMap<String, PlayerId>,
    #[serde(default)]
    pub link_revisions: HashMap<PlayerId, u64>,
    #[serde(default)]
    pub room_code: Option<String>,
    #[serde(default)]
    pub cloud_session: Option<String>,
}

pub struct ServerState {
    /// A carried phone state to apply once the server has loaded its memory.
    pub resume: Option<WebCarry>,
    onboarding: Option<onboarding::Handoff>,
    local_room: local_room::Room,
    join_base: String,
    memory: memory::Memory,
    cloud: Option<cloud::Bridge>,
    pub profiles: HashMap<String, Profile>,
    pub daemon_addr: String,
    /// Which party member each profile is currently signed in as.
    ///
    /// One device is one person, so one profile may hold at most one seat.
    /// Without this a phone could scan, walk to the next pad, scan again, and
    /// end up driving two characters with the same name and face — which is
    /// both confusing on the couch and a way to quietly take a seat away
    /// from someone who hasn't sat down yet.
    ///
    /// Server-side rather than in the phone's storage, because the check has
    /// to hold even if someone clears their browser or opens a second tab.
    #[doc(hidden)]
    pub bindings: HashMap<String, PlayerId>,
    pub link_revisions: HashMap<PlayerId, u64>,
    /// Players this server seated for a phone alone, and whether that phone
    /// has linked yet. They leave the party when their phone does.
    phone_players: HashMap<PlayerId, bool>,
    /// Phone screens of games, relayed between the daemon and phones.
    companions: companion::Hub,
}

impl ServerState {
    pub fn carry(&self) -> WebCarry {
        WebCarry {
            profiles: self.profiles.clone(),
            bindings: self.bindings.clone(),
            link_revisions: self.link_revisions.clone(),
            room_code: Some(self.local_room.code().to_owned()),
            cloud_session: self.cloud.as_ref().and_then(cloud::Bridge::session_token),
        }
    }

    pub fn new(daemon_addr: String) -> Self {
        Self {
            resume: None,
            onboarding: None,
            local_room: local_room::Room::new(),
            join_base: gamenight_protocol::web_base_url(),
            memory: memory::Memory::default(),
            cloud: None,
            profiles: HashMap::new(),
            daemon_addr,
            bindings: HashMap::new(),
            link_revisions: HashMap::new(),
            phone_players: HashMap::new(),
            companions: companion::Hub::default(),
        }
    }
}

pub type SharedState = Arc<Mutex<ServerState>>;

pub fn create_router(state: SharedState) -> Router {
    Router::new()
        .route("/host/lobby", get(host_lobby::page))
        .route(
            "/api/host/lobby",
            get(host_lobby::get).post(host_lobby::select),
        )
        .route("/api/host/recovery", post(host_lobby::recover))
        .route("/onboarding", get(onboarding::page))
        .route("/api/onboarding", post(onboarding::claim))
        .route("/api/onboarding/reconnect", post(onboarding::reconnect))
        .route("/api/dev-catalog/room", get(dev_catalog::status))
        .route("/api/dev-catalog/next", post(dev_catalog::next))
        .route(
            "/favicon.ico",
            get(|| async {
                (
                    [("content-type", "image/x-icon")],
                    include_bytes!("../../../web/favicon.ico").as_slice(),
                )
            }),
        )
        .route(
            "/apple-touch-icon.png",
            get(|| async {
                (
                    [("content-type", "image/png")],
                    include_bytes!("../../../web/apple-touch-icon.png").as_slice(),
                )
            }),
        )
        .route("/studio", get(serve_studio))
        .route(
            "/docs",
            get(|| async { serve_docs(Path(String::new())).await }),
        )
        .route("/docs/:page", get(serve_docs))
        .route("/web/:asset", get(serve_web_asset))
        .route(
            "/web/fonts/Bungee-Regular.ttf",
            get(|| async {
                (
                    [("content-type", "font/ttf")],
                    include_bytes!("../../../web/fonts/Bungee-Regular.ttf").as_slice(),
                )
            }),
        )
        .route(
            "/web/fonts/Outfit-wght.woff2",
            get(|| async {
                (
                    [("content-type", "font/woff2")],
                    include_bytes!("../../../web/fonts/Outfit-wght.woff2").as_slice(),
                )
            }),
        )
        .route(
            "/web/fonts/ark-pixel-16px-latin.ttf",
            get(|| async {
                (
                    [("content-type", "font/ttf")],
                    include_bytes!("../../../web/fonts/ark-pixel-16px-latin.ttf").as_slice(),
                )
            }),
        )
        .route(
            "/assets/jsQR.js",
            get(|| async {
                (
                    [(axum::http::header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../../../web/jsQR.js"),
                )
            }),
        )
        .route(
            "/assets/qr-scanner.js",
            get(|| async {
                (
                    [(axum::http::header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../../../web/qr-scanner.js"),
                )
            }),
        )
        .route("/assets/characters/:theme", get(serve_character))
        .route("/mobile", get(serve_studio))
        .route("/session/:session_id", get(serve_studio))
        .route(
            "/api/playlist",
            get(playlist::get).post(playlist::move_entry),
        )
        .route("/api/playlist/queue", post(room_controls::queue))
        .route("/api/playlist/next", post(room_controls::next))
        .route("/api/games", get(room_controls::games))
        .route("/api/activity", get(room_controls::activity))
        .route(
            "/api/actions",
            get(room_controls::get_actions).post(room_controls::trigger_action),
        )
        .route(
            "/api/settings",
            get(room_controls::get_settings).post(room_controls::set_settings),
        )
        .route(
            "/api/player-settings",
            get(room_controls::get_player_settings).post(room_controls::set_player_setting),
        )
        .route("/api/player-links", get(player_links))
        .route("/api/companion", get(companion::current))
        .route("/api/companion/ws", get(companion::socket))
        .route("/assets/companion.js", get(companion::script))
        .route("/play/:game/*path", get(companion::file))
        .route("/api/local-room/join", post(local_room::join))
        .route("/api/profiles/:id/remember", post(local_room::remember))
        .route(
            "/api/profiles/:id/main-player",
            post(local_room::main_player),
        )
        .route("/api/local-room/cancel/:id", post(local_room::cancel))
        .route("/api/local-room/phone-seat", post(local_room::phone_seat))
        .route("/api/room-pickup/:pending/:player", post(room_pickup))
        .route("/api/player-links/:id/unlink", post(profiles::unlink))
        .route("/api/profiles", post(profiles::save))
        .route("/api/profiles/:id", get(profiles::get))
        .route("/api/profiles/:id/join", post(profiles::join))
        .route("/api/profiles/:id/session", get(profiles::session))
        .route("/qr", get(serve_qr))
        .route("/qr/:session_id", get(serve_session_qr))
        .route("/", get(serve_studio))
        .layer(axum::middleware::from_fn(dev_web::assets))
        .with_state(state)
}

pub async fn run_server(
    addr: std::net::SocketAddr,
    state: SharedState,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let memory = memory::Memory::load(memory::path())?;
    {
        let mut local = state.lock().unwrap();
        let resume = local.resume.take();
        if let Some(carry) = resume {
            local.profiles = carry.profiles;
            local.bindings = carry.bindings;
            local.link_revisions = carry.link_revisions;
            if let Some(code) = carry.room_code {
                local.local_room.set_code(code);
            }
            local.resume = Some(WebCarry {
                cloud_session: carry.cloud_session,
                ..Default::default()
            });
        }
        for profile in memory.profiles.values() {
            local.profiles.insert(profile.id.clone(), profile.clone());
            // Someone still seated from before a restart is not waiting.
            if !local.bindings.contains_key(&profile.id) {
                local.local_room.restore(&profile.id);
            }
        }
        local.local_room.main_profile = memory.main_profile.clone();
        local.memory = memory;
    }
    {
        let local = state.lock().unwrap();
        tokio::spawn(local.companions.clone().run(local.daemon_addr.clone()));
    }
    tokio::spawn(phones::watch(state.clone()));
    let cloud_session = state
        .lock()
        .unwrap()
        .resume
        .take()
        .and_then(|carry| carry.cloud_session);
    if let Some(bridge) = cloud::Bridge::configured() {
        if let Some(token) = cloud_session {
            bridge.resume_session(token);
        }
        state.lock().unwrap().cloud = Some(bridge.clone());
        tokio::spawn(bridge.run(state.clone()));
    }
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let port = listener.local_addr()?.port();
    let host =
        gamenight_protocol::lan_ip().unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    state.lock().unwrap().join_base = format!("http://{}", std::net::SocketAddr::new(host, port));
    onboarding::start(&state, port);
    let app = create_router(state);
    // Log the address a phone can actually use, not just the bind address —
    // `0.0.0.0` is not something anyone can type into a browser.
    tracing::info!(
        "🌐 Splitscreen Club Web Server & Studio bound to {addr}, reachable at {}",
        gamenight_protocol::web_base_url()
    );
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

async fn player_links(State(state): State<SharedState>) -> Json<serde_json::Value> {
    let state = state.lock().unwrap();
    let mut room = state
        .cloud
        .as_ref()
        .map(|b| b.waiting())
        .unwrap_or_else(|| state.local_room.snapshot(&state.profiles));
    let base = state
        .cloud
        .as_ref()
        .map(|b| b.origin())
        .unwrap_or(&state.join_base);
    add_room_artwork(&mut room, base);
    Json(
        serde_json::json!({"linked":state.bindings.values().collect::<Vec<_>>(),
        "revisions":state.link_revisions,"room":room,"cloud":state.cloud.is_some(),
        "bug":cloud::bug_panel(),
        "pairing_urls":state.cloud.as_ref().map(|b|b.pairing_urls()).unwrap_or_default()}),
    )
}

fn add_room_artwork(room: &mut serde_json::Value, base: &str) {
    let Some(code) = room.get("room_code").and_then(|v| v.as_str()) else {
        return;
    };
    if code.is_empty() || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return;
    }
    let url = format!("{}/?r={code}", base.trim_end_matches('/'));
    let Ok(qr) = QrCode::new(url.as_bytes()) else {
        return;
    };
    let svg = qr
        .render::<svg::Color>()
        .quiet_zone(true)
        .min_dimensions(256, 256)
        .build();
    room["join_url"] = url.into();
    room["qr_svg"] = svg.into();
}

#[cfg(test)]
mod lobby_room_tests {
    use super::*;
    #[tokio::test]
    async fn native_room_api_supplies_current_code_link_and_qr() {
        let state = Arc::new(Mutex::new(ServerState::new("unused".into())));
        state.lock().unwrap().join_base = "http://192.0.2.10:17935".into();
        let Json(value) = player_links(State(state)).await;
        let room = &value["room"];
        assert_eq!(
            room["join_url"],
            format!(
                "http://192.0.2.10:17935/?r={}",
                room["room_code"].as_str().unwrap()
            )
        );
        assert!(room["qr_svg"].as_str().unwrap().contains("<svg"));
    }
    #[test]
    fn no_qr_until_room_registration_has_a_valid_code() {
        for code in ["", "a&claim=x"] {
            let mut room = serde_json::json!({"room_code":code});
            add_room_artwork(&mut room, "https://gamenight.invalid/");
            assert!(room.get("qr_svg").is_none());
        }
    }
}

async fn room_pickup(
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    Path((pending, player)): Path<(String, PlayerId)>,
    State(state): State<SharedState>,
) -> StatusCode {
    // Only the native lobby on this machine may complete a pickup. The custom
    // header also forces browser callers through an unsupported CORS preflight.
    if !peer.ip().is_loopback()
        || headers
            .get("x-gamenight-local-pickup")
            .and_then(|h| h.to_str().ok())
            != Some("1")
    {
        return StatusCode::FORBIDDEN;
    }
    // A character that already is someone swaps: the lobby asks for that
    // with a held button, so drop its link here instead of a separate unlink.
    // The pickup renames it, so it needs no fun name in between.
    if headers
        .get("x-gamenight-swap")
        .and_then(|h| h.to_str().ok())
        == Some("1")
    {
        let mut local = state.lock().unwrap();
        local.bindings.retain(|_, p| *p != player);
        *local.link_revisions.entry(player).or_default() += 1;
    }
    let bridge = state.lock().unwrap().cloud.clone();
    match bridge {
        Some(b) => b.pickup(&state, &pending, player).await,
        None => local_room::pickup(&state, &pending, player).await,
    }
}

async fn serve_qr() -> Response {
    // LAN address, not loopback: these codes exist to be scanned by a phone.
    let url = format!("{}/mobile", gamenight_protocol::web_base_url());
    let code = QrCode::new(url.as_bytes()).unwrap();
    let svg_xml = code
        .render::<svg::Color>()
        .min_dimensions(200, 200)
        .dark_color(svg::Color("#0f172a"))
        .light_color(svg::Color("#ffffff"))
        .build();

    (
        [(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static("image/svg+xml"),
        )],
        svg_xml,
    )
        .into_response()
}

async fn serve_session_qr(Path(session_id): Path<String>) -> Response {
    let url = format!(
        "{}/session/{}",
        gamenight_protocol::web_base_url(),
        session_id
    );
    let code = QrCode::new(url.as_bytes()).unwrap();
    let svg_xml = code
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(svg::Color("#0f172a"))
        .light_color(svg::Color("#ffffff"))
        .build();

    (
        [(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static("image/svg+xml"),
        )],
        svg_xml,
    )
        .into_response()
}

// Embed the character bodies so installed/offline studios work without a
// network. The living-room body is the plain-headed one the phone app also
// bundles (mobile/lib/character.dart); web/characters keeps the hosted copies.
async fn serve_character(Path(theme): Path<String>) -> Response {
    let png: &'static [u8] = match theme.as_str() {
        "living-room" => include_bytes!("../assets/living-room-body.png"),
        "underwater" => include_bytes!("../../../web/characters/underwater.png"),
        "sky" => include_bytes!("../../../web/characters/sky.png"),
        "school" => include_bytes!("../../../web/characters/school.png"),
        "gameroom" => include_bytes!("../../../web/characters/gameroom.png"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    (
        [("content-type", "image/png"), ("cache-control", "no-cache")],
        png,
    )
        .into_response()
}

async fn serve_studio(
    State(state): State<SharedState>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let bridge = state.lock().unwrap().cloud.clone();
    if let Some(bridge) = bridge {
        if let Some(url) = bridge.pairing_url(&query).await {
            return axum::response::Redirect::to(&url).into_response();
        }
    }
    if let Some(response) = dev_web::studio().await {
        return response;
    }
    Html(STUDIO_HTML).into_response()
}

pub static STUDIO_HTML: &str = include_str!("../../../web/studio.html");

async fn serve_web_asset(Path(asset): Path<String>) -> Response {
    let (mime, data) = match asset.as_str() {
        "docs.css" => ("text/css", include_str!("../../../web/docs.css")),
        "docs.js" => ("text/javascript", include_str!("../../../web/docs.js")),
        "storage.js" => ("text/javascript", include_str!("../../../web/storage.js")),
        "site.css" => ("text/css", include_str!("../../../web/site.css")),
        "studio.css" => ("text/css", include_str!("../../../web/studio.css")),
        "studio.js" => ("text/javascript", include_str!("../../../web/studio.js")),
        "account.js" => ("text/javascript", include_str!("../../../web/account.js")),
        "shell.js" => ("text/javascript", include_str!("../../../web/shell.js")),
        "icon.svg" => ("image/svg+xml", include_str!("../../../web/icon.svg")),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([("content-type", mime)], data).into_response()
}

async fn serve_docs(Path(page): Path<String>) -> Response {
    if let Some(text) = docs_pages::text(&page) {
        return ([("content-type", "text/plain; charset=utf-8")], text).into_response();
    }
    match docs_pages::page(&page) {
        Some(html) => Html(
            html.replace("<body>", "<body data-local=\"true\">")
                .replace(
                    "href=\"/developers",
                    "href=\"https://splitscreen.club/developers",
                ),
        )
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod docs_tests {
    use super::*;

    #[tokio::test]
    async fn documentation_is_public_and_unknown_pages_are_not_served() {
        for slug in ["", "love", "rust", "godot", "c", "faces", "protocol"] {
            let response = serve_docs(Path(slug.into())).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let html = String::from_utf8(body.to_vec()).unwrap();
            assert!(html.contains("data-local=\"true\""));
            assert!(html.contains("aria-label=\"Documentation\""));
            assert!(!html.contains("href=\"/developers"));
        }
        assert_eq!(
            serve_docs(Path("../private".into())).await.status(),
            StatusCode::NOT_FOUND
        );
    }
}

#[cfg(test)]
mod room_pickup_tests {
    use super::*;
    #[tokio::test]
    async fn pickup_requires_local_peer_and_native_header() {
        let state = Arc::new(Mutex::new(ServerState::new("127.0.0.1:1".into())));
        let player = PlayerId(uuid::Uuid::new_v4());
        for (peer, native, expected) in [
            ("192.168.1.20:1234", true, StatusCode::FORBIDDEN),
            ("127.0.0.1:1234", false, StatusCode::FORBIDDEN),
            ("127.0.0.1:1234", true, StatusCode::GONE),
        ] {
            let mut headers = axum::http::HeaderMap::new();
            if native {
                headers.insert("x-gamenight-local-pickup", "1".parse().unwrap());
            }
            assert_eq!(
                room_pickup(
                    axum::extract::ConnectInfo(peer.parse().unwrap()),
                    headers,
                    Path(("pending".into(), player)),
                    State(state.clone())
                )
                .await,
                expected
            );
        }
    }
}

#[cfg(test)]
mod carry_tests {
    use super::*;

    #[test]
    fn phone_links_survive_a_restart_file() {
        let mut state = ServerState::new("127.0.0.1:0".into());
        let player = PlayerId::new();
        state.bindings.insert("phone".into(), player);
        state.link_revisions.insert(player, 3);
        let code = state.local_room.code().to_owned();
        let json = serde_json::to_value(state.carry()).unwrap();
        let carry: WebCarry = serde_json::from_value(json).unwrap();
        assert_eq!(carry.bindings["phone"], player);
        assert_eq!(carry.link_revisions[&player], 3);
        assert_eq!(carry.room_code.as_deref(), Some(code.as_str()));
    }
}
