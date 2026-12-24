use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

fn main() -> std::io::Result<()> {
    // Lobbies that cannot call user32 themselves (Godot) start us as a child
    // to hand the foreground to the game they are about to show.
    if std::env::args().nth(1).as_deref() == Some("--allow-foreground") {
        gamenight_daemon::allow_any_foreground();
        return Ok(());
    }
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--launch-hidden")) {
        let code = gamenight_daemon::windows_launch::run(std::env::args_os().skip(2).collect())?;
        std::process::exit(code as i32);
    }
    run()
}

#[tokio::main]
async fn run() -> std::io::Result<()> {
    gamenight_daemon::crash::install_panic_hook();
    gamenight_store::install_tls_provider();
    gamenight_local_web::install_tls_provider();
    // The desktop launcher attaches us to its Windows job before allowing any
    // descendants to spawn. EOF means the launcher failed before ownership was set.
    if std::env::var_os("GAMENIGHT_STARTUP_GATE").is_some() {
        use std::io::Read;
        let mut signal = [0];
        std::io::stdin().read_exact(&mut signal)?;
        if signal != [1] {
            return Err(std::io::Error::other("Invalid startup signal"));
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let addr = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("GAMENIGHT_ADDR").ok())
        .unwrap_or_else(|| gamenight_protocol::DEFAULT_ADDR.to_string());

    // The desktop launcher always supplies the shelf, lobby included; the
    // demo shelf is a development convenience.
    let mut library = match std::env::var("GAMENIGHT_LIBRARY") {
        Ok(path) => gamenight_daemon::load_library(&path)?,
        Err(_) => gamenight_daemon::demo_library(),
    };
    // A local registration (a game built on this machine) replaces the
    // catalogue entry but should keep its cover art.
    if let Ok(catalog) = gamenight_catalog::load_dir(&gamenight_catalog::catalog_dir()) {
        gamenight_daemon::add_catalog_art(&mut library, &catalog);
    }

    let mut prewarm_handle = None;
    let mut install_progress = None;
    if std::env::var_os("GAMENIGHT_NO_PREWARM").is_none() {
        let root = gamenight_installer::install_dir();
        let catalog_dir = gamenight_catalog::catalog_dir();
        if catalog_dir.is_dir() {
            // Fast, local-only: anything already installed from a previous
            // run joins the shelf immediately, playable tonight. An explicit
            // GAMENIGHT_LIBRARY entry for the same id always wins — the
            // catalogue only fills gaps.
            let known: std::collections::HashSet<_> =
                library.iter().map(|m| m.id.clone()).collect();
            if let Ok(entries) = gamenight_catalog::load_dir(&catalog_dir) {
                for entry in &entries {
                    if known.contains(&gamenight_protocol::GameId::new(&entry.id)) {
                        continue;
                    }
                    if let Some(installed) =
                        gamenight_installer::available_installed(entry, &root).await
                    {
                        tracing::info!(
                            game = %entry.id,
                            executable = %installed.executable.display(),
                            "catalogue install joined the shelf"
                        );
                        library.push(gamenight_installer::game_meta(entry, &installed));
                    }
                }
            }
            // Anything not yet installed downloads in the background and joins
            // the shelf immediately through the install progress pump.
            // The handle lets the running party bump a game to the front of
            // that queue the moment it's wanted, instead of waiting for
            // catalogue order to get there.
            let (handle, signals) = gamenight_installer::prewarm_channel();
            let (reporter, progress) = gamenight_installer::progress_channel();
            if let (Ok(url), Some(cache)) = (
                std::env::var("GAMENIGHT_CATALOG_FEED"),
                std::env::var_os("GAMENIGHT_PUBLISHED_CATALOG"),
            ) {
                // This host reads open betas (`beta`); older hosts reject
                // unknown catalogue fields, so the cloud sends it only when asked.
                let url = if url.contains("beta=") {
                    url
                } else if url.contains('?') {
                    format!("{url}&beta=1")
                } else {
                    format!("{url}?beta=1")
                };
                let directory = catalog_dir.clone();
                let install_root = root.clone();
                let update_reporter = reporter.clone();
                tokio::spawn(async move {
                    let cache = std::path::PathBuf::from(cache);
                    let mut interval = tokio::time::interval(std::time::Duration::from_secs(900));
                    loop {
                        interval.tick().await;
                        match gamenight_installer::catalog_refresh::refresh(&url, &cache).await {
                            Ok(true) => {
                                tracing::info!("Published game catalog refreshed");
                                gamenight_installer::prewarm_all_reporting(
                                    &directory,
                                    &install_root,
                                    None,
                                    Some(update_reporter.clone()),
                                )
                                .await;
                            }
                            Ok(false) => {}
                            Err(error) => {
                                tracing::warn!(%error, "Keeping the offline game catalog")
                            }
                        }
                    }
                });
            }
            tokio::spawn(async move {
                gamenight_installer::prewarm_all_reporting(
                    &catalog_dir,
                    &root,
                    Some(signals),
                    Some(reporter),
                )
                .await;
            });
            prewarm_handle = Some(handle);
            install_progress = Some(progress);
        }
    }

    // Which game IS the couch: pressing Back/Select with nothing else
    // running launches this one. `GAMENIGHT_NO_LOBBY_WATCH` opts out
    // entirely (e.g. running headless/in CI, or with no controller to watch).
    if let Some(why) = std::env::var("GAMENIGHT_LOBBY_FALLBACK")
        .ok()
        .filter(|v| !v.is_empty())
    {
        tracing::warn!(reason = %why, "saved lobby (or its local build) cannot run; running the packaged lobby");
    }
    let lobby_game = std::env::var_os("GAMENIGHT_NO_LOBBY_WATCH")
        .is_none()
        .then(|| {
            gamenight_protocol::GameId::new(
                std::env::var("GAMENIGHT_LOBBY_GAME").unwrap_or_else(|_| "lobby".to_string()),
            )
        });

    // A desktop host restarting into an update left its party behind.
    let update = gamenight_daemon::HostUpdate::from_env();
    let resume = update
        .as_ref()
        .and_then(|update| gamenight_daemon::Resume::take(&update.resume));
    let mut web_carry = None;
    let mut carry = None;
    if let Some(resume) = resume {
        web_carry = resume
            .web
            .and_then(|web| serde_json::from_value::<gamenight_local_web::WebCarry>(web).ok());
        carry = Some(resume.party);
    }

    // Optional LAN character studio. Local games do not require an HTTP server.
    let mut web_state = None;
    if std::env::var_os("GAMENIGHT_WEB").is_some() {
        let mut server = gamenight_local_web::ServerState::new(addr.clone());
        server.resume = web_carry;
        let state = std::sync::Arc::new(std::sync::Mutex::new(server));
        web_state = Some(state.clone());
        tokio::spawn(async move {
            // All interfaces, not loopback: phones on the same network have to
            // be able to reach the join pages.
            let server_addr =
                std::net::SocketAddr::from(([0, 0, 0, 0], gamenight_protocol::DEFAULT_WEB_PORT));
            let _ = gamenight_local_web::run_server(server_addr, state).await;
        });
    }

    let listener = TcpListener::bind(&addr).await?;
    if std::env::var_os("GAMENIGHT_EXIT_WITH_LOBBY").is_some() {
        gamenight_daemon::host_lifetime::stop_with_launcher();
        let lobby =
            lobby_game.ok_or_else(|| std::io::Error::other("Desktop mode requires a lobby"))?;
        gamenight_daemon::run_desktop(
            listener,
            library,
            lobby,
            prewarm_handle,
            install_progress,
            update.clone(),
            carry,
        )
        .await?;
        // The daemon saved the party to restart into an update; add which
        // phone drives whom so they reconnect without scanning again.
        if let (Some(update), Some(state)) = (update, web_state) {
            if let Ok(bytes) = std::fs::read(&update.resume) {
                let mut resume: gamenight_daemon::Resume =
                    serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
                let web = state.lock().unwrap_or_else(|e| e.into_inner()).carry();
                resume.web = Some(serde_json::to_value(web).map_err(std::io::Error::other)?);
                resume.write(&update.resume)?;
            }
        }
        // The lobby closed (Quit in the Game Room, Force Quit): warm games
        // go with it.
        gamenight_daemon::host_lifetime::end_children();
        return Ok(());
    }
    gamenight_daemon::run_with_prewarm_progress(
        listener,
        library,
        lobby_game,
        prewarm_handle,
        install_progress,
    )
    .await
}
