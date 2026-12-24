//! Desktop entry point for the Windows package and macOS app bundle.
#![cfg_attr(windows, windows_subsystem = "windows")]
#[path = "launcher/browser.rs"]
mod browser;
#[path = "launcher/data.rs"]
mod data;
#[path = "launcher/links.rs"]
mod links;
#[cfg(windows)]
#[path = "launcher/windows.rs"]
mod windows;
use gamenight_daemon::crash;
#[cfg(windows)]
use std::io;
use std::{
    fs,
    io::Write,
    net::TcpListener,
    process::{Command, Stdio},
    time::Duration,
};

/// What the launcher does once the host has stopped.
enum Next {
    Quit,
    /// The party is waiting in the resume file for the same version (a
    /// lobby switch, or an update that turned out not to be there).
    #[cfg_attr(not(windows), allow(dead_code))]
    Restart,
}

fn run(restart: bool) -> Result<Next, Box<dyn std::error::Error>> {
    let executable = std::env::current_exe()?;
    let executable_dir = executable.parent().ok_or("No package directory")?;
    #[cfg(target_os = "macos")]
    let root = executable_dir.join("../Resources").canonicalize()?;
    #[cfg(not(target_os = "macos"))]
    let root = executable_dir.to_path_buf();
    // A restart is a plain start: links and lobby requests were handled.
    let args: Vec<String> = if restart {
        Vec::new()
    } else {
        std::env::args().skip(1).collect()
    };
    let choose_lobby = args.first().is_some_and(|arg| arg == "--choose-lobby");
    let requested = if args.first().is_some_and(|arg| arg == "--open-url") {
        Some(
            links::game(args.get(1).ok_or("Missing Splitscreen Club link")?)
                .filter(|_| args.len() == 2)
                .ok_or("Invalid Splitscreen Club link")?,
        )
    } else {
        None
    };
    let port: u16 = args
        .first()
        .filter(|_| requested.is_none() && !choose_lobby)
        .map(|v| v.parse())
        .transpose()?
        .unwrap_or(7912);
    if port == 0 {
        return Err("Port must not be zero".into());
    }
    // The lobby is the Warp Game Room, one self-contained executable, on
    // every platform. It is the only lobby: there is no other one to fall
    // back to. On macOS it is a helper app, so it gets its own Dock entry.
    #[cfg(target_os = "macos")]
    let daemon = root.join("bin/gamenight-daemon");
    #[cfg(target_os = "macos")]
    let game_room = root
        .join("../Helpers/Splitscreen Club Game Room.app/Contents/MacOS")
        .canonicalize()?;
    #[cfg(target_os = "macos")]
    let game_room_command = game_room.join("Splitscreen Club Game Room");
    #[cfg(not(target_os = "macos"))]
    let daemon = root.join("bin/gamenight-daemon.exe");
    #[cfg(not(target_os = "macos"))]
    let game_room = root.join("lobbies/warp-game-room");
    #[cfg(not(target_os = "macos"))]
    let game_room_command = game_room.join("game-room.exe");
    let game_room_args: Vec<String> = Vec::new();
    let required = [
        &daemon,
        &game_room_command,
        &root.join("catalog/games/blast-party.json"),
    ];
    for path in required {
        if !path.is_file() {
            return Err(format!("Missing package file: {}", path.display()).into());
        }
    }
    let local = data::user_dir()?;
    fs::create_dir_all(&local)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(local.join("launcher.lock"))?;
    if lock.try_lock().is_err() {
        if choose_lobby {
            browser::open_lobby_settings()?;
            return Ok(Next::Quit);
        }
        if let Some(game) = requested {
            links::request(&local, game)?;
            return Ok(Next::Quit);
        }
        return Err("Splitscreen Club is already running".into());
    }
    port_free(port, restart)?;
    if let Err(error) = links::register() {
        eprintln!("Splitscreen Club links: {error}");
    }
    // Only a fresh installation asks the browser for a catalog choice. Keep
    // pending setup across interrupted launches; never reset an existing party.
    let onboarding = local.join("onboarding.json");
    if let Some(game) = requested {
        fs::write(
            &onboarding,
            serde_json::json!({"complete":false,"game":game}).to_string(),
        )?;
    }
    if !local.join("shelf.json").exists() && !onboarding.exists() {
        fs::write(&onboarding, b"{\"complete\":false}")?;
    }
    let browser_request = local.join("onboarding-browser.txt");
    match fs::remove_file(&browser_request) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    #[cfg(windows)]
    let updates = windows::Updates::start(&local);
    // Lobbies shipped in the package. The first one is the default lobby.
    let bundled_lobbies = local.join("bundled-lobbies.json");
    let lobby = "warp-game-room";
    let mut shelf = serde_json::json!([
        {"id":lobby, "title":"Game Room", "players":"1-8",
         "min_players":1, "max_players":8, "emoji":"", "color":"#7c5cff",
         "launch":{"command":game_room_command, "args":game_room_args, "cwd":game_room,
                   "env":{"GAMENIGHT_LOBBY_API":"1"}}}
    ]);
    fs::write(&bundled_lobbies, serde_json::to_vec_pretty(&shelf)?)?;
    data::merge_local_games(&mut shelf, &local)?;
    let lobby_config = local.join("selected-lobby.json");
    let registrations = local.join("local-games.json");
    // A locally built lobby can be missing for a moment (its build is
    // replacing the executable): give it a moment before falling back,
    // and say why when it does.
    let mut lobby_fallback = None;
    for attempt in 0..6 {
        lobby_fallback = gamenight_local_web::host_lobby::unavailable_choice(
            &lobby_config,
            &registrations,
            Some(&bundled_lobbies),
        );
        // Only a registered lobby whose files are missing may come back.
        let waiting = lobby_fallback
            .as_deref()
            .is_some_and(|why| why.contains("cannot run"));
        if !waiting || attempt == 5 {
            if attempt > 0 {
                // The local build may have appeared meanwhile.
                shelf = serde_json::from_slice(&fs::read(&bundled_lobbies)?)?;
                data::merge_local_games(&mut shelf, &local)?;
            }
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let lobby_id = gamenight_local_web::host_lobby::selected(
        &lobby_config,
        &registrations,
        Some(&bundled_lobbies),
    )
    .ok_or_else(|| match &lobby_fallback {
        Some(why) => format!("No Game Room lobby can run: {why}"),
        None => "No Game Room lobby can run".into(),
    })?
    .id
    .0;
    shelf
        .as_array_mut()
        .unwrap()
        .retain(|v| v["id"] == lobby_id || v["launch"]["env"]["GAMENIGHT_LOBBY_API"] != "1");

    let shelf_path = local.join("shelf.json");
    fs::write(&shelf_path, serde_json::to_vec_pretty(&shelf)?)?;
    // Keep the previous session's logs: a restart (an update, a crash) is
    // usually exactly when someone needs to read what happened before it.
    for name in ["daemon", "daemon-errors"] {
        let _ = fs::rename(
            local.join(format!("{name}.log")),
            local.join(format!("{name}.prev.log")),
        );
    }
    // GameNight's first window, up right away; the daemon reports its steps
    // and removes the file once the lobby is on screen. A restart has its
    // own full-screen cover instead.
    #[cfg(windows)]
    let welcome = (!restart).then(|| {
        let flag = Welcome(local.join("welcome.flag"));
        let _ = fs::write(&flag.0, "0.1\nStarting Splitscreen Club\u{2026}");
        let path = flag.0.clone();
        std::thread::spawn(move || windows::show_welcome(path));
        flag
    });
    // What an earlier host could not send, for example without a network.
    let version = release(&root);
    let crashes = crash::directory(&local);
    if let Some(dir) = crashes.clone() {
        std::thread::spawn(move || crash::send(&dir, Duration::from_secs(30)));
    }
    let mut command = Command::new(daemon);
    match &version {
        Some(version) => command.env(crash::VERSION_ENV, version),
        None => command.env_remove(crash::VERSION_ENV),
    };
    match &crashes {
        Some(dir) => command.env(crash::DIR_ENV, dir),
        None => command.env_remove(crash::DIR_ENV),
    };
    #[cfg(windows)]
    command.env("GAMENIGHT_DATA_DIR", &local);
    command
        .current_dir(&root)
        .env("GAMENIGHT_ADDR", format!("127.0.0.1:{port}"))
        .env("GAMENIGHT_LIBRARY", shelf_path)
        .env("GAMENIGHT_CATALOG", root.join("catalog/games"))
        .env("GAMENIGHT_INSTALL_DIR", local.join("games"))
        .env(
            "GAMENIGHT_PUBLISHED_CATALOG",
            local.join("published-catalog.json"),
        )
        .env(
            "GAMENIGHT_CATALOG_FEED",
            std::env::var("GAMENIGHT_CATALOG_FEED")
                .unwrap_or_else(|_| "https://splitscreen.club/v1/game-catalog".into()),
        )
        .env_remove("GAMENIGHT_NO_PREWARM")
        .env("GAMENIGHT_EXIT_WITH_LOBBY", "1")
        .env("GAMENIGHT_STARTUP_GATE", "1")
        .env("GAMENIGHT_WEB", "1")
        .env("GAMENIGHT_LOBBY_GAME", &lobby_id)
        .env(
            "GAMENIGHT_LOBBY_FALLBACK",
            lobby_fallback.as_deref().unwrap_or_default(),
        )
        .env("GAMENIGHT_LOBBY_CONFIG", &lobby_config)
        .env("GAMENIGHT_LOCAL_GAMES", &registrations)
        .env("GAMENIGHT_BUNDLED_LOBBIES", &bundled_lobbies)
        .env("GAMENIGHT_ONBOARDING_FILE", onboarding)
        .env("GAMENIGHT_BROWSER_REQUEST", &browser_request)
        .env_remove("GAMENIGHT_UPDATE_READY_FILE")
        .env_remove("GAMENIGHT_RESUME_FILE")
        .env_remove("GAMENIGHT_UPDATE_SPLASH_FILE")
        .env_remove("GAMENIGHT_WELCOME_FILE")
        .env_remove("GAMENIGHT_HOST_APP_ID")
        .stdin(Stdio::piped())
        .env("RUST_LOG", "info")
        .stdout(fs::File::create(local.join("daemon.log"))?)
        .stderr(fs::File::create(local.join("daemon-errors.log"))?);
    for key in [
        "GAMENIGHT",
        "GAMENIGHT_GAME_ID",
        "GAMENIGHT_TOKEN",
        "GAMENIGHT_NO_LOBBY_WATCH",
    ] {
        command.env_remove(key);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        let files = updates.files();
        command
            .env("GAMENIGHT_UPDATE_READY_FILE", &files.ready)
            .env("GAMENIGHT_RESUME_FILE", &files.resume)
            .env("GAMENIGHT_UPDATE_SPLASH_FILE", &files.splash);
        if let Some(welcome) = &welcome {
            command.env("GAMENIGHT_WELCOME_FILE", &welcome.0);
        }
        // The lobby joins this taskbar entry, so a pinned GameNight is where
        // the running lobby shows up (with GameNight's icon).
        if let Ok(locator) = velopack::locator::auto_locate_app_manifest(
            velopack::locator::LocationContext::FromCurrentExe,
        ) {
            command.env("GAMENIGHT_HOST_APP_ID", locator.get_app_user_model_id());
        }
    }
    // Its own process group, which its lobby and games join: when this
    // launcher goes, the daemon stops the group (see host_lifetime).
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn()?;
    #[cfg(windows)]
    let job = match windows::ProcessTree::attach(&child) {
        Ok(job) => job,
        Err(error) => {
            stop_tree(&mut child)?;
            return Err(error.into());
        }
    };
    child
        .stdin
        .take()
        .ok_or("Missing startup pipe")?
        .write_all(&[1])?;
    let browser = browser::Worker::start(browser_request);
    if choose_lobby {
        std::thread::spawn(|| {
            for _ in 0..100 {
                if std::net::TcpStream::connect(("127.0.0.1", gamenight_protocol::DEFAULT_WEB_PORT))
                    .is_ok()
                {
                    let _ = browser::open_lobby_settings();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
    }
    let status = child.wait();
    #[cfg(windows)]
    drop(welcome);
    drop(browser);
    #[cfg(windows)]
    job.close()?; // No hidden game or descendant may survive into an update.
    let status = status?;
    if !status.success() {
        let errors = local.join("daemon-errors.log");
        let reported = crashes.is_some_and(|dir| {
            crash::record_exit(
                &dir,
                version.as_deref().unwrap_or(env!("CARGO_PKG_VERSION")),
                status,
                &errors,
            );
            crash::send(&dir, Duration::from_secs(5)) > 0
        });
        return Err(format!(
            "The Splitscreen Club host stopped unexpectedly. {}See {}",
            if reported {
                "An error report was sent, without your name or logs. "
            } else {
                ""
            },
            errors.display()
        )
        .into());
    }
    // Still holding launcher.lock. Games can keep using a superseded build
    // for the whole evening, so wait for the host and its children to exit.
    if let Err(error) = gamenight_installer::playtests::prune(&local) {
        eprintln!("Could not tidy the playtest cache: {error}");
    }
    #[cfg(windows)]
    if updates.files().resume.exists() {
        // The party asked for the new version or another lobby, and is
        // waiting for it.
        let splash = updates.files().splash.clone();
        let lobby = fs::read(&updates.files().resume)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .and_then(|resume| resume["lobby"].as_str().map(str::to_owned));
        let restarted = match &lobby {
            Some(title) => {
                updates.restart_for_lobby(title);
                false
            }
            None => updates.restart_into_update(),
        };
        if !restarted {
            // A plain restart: cover the desktop until the lobby is back,
            // and start the host again from this process. A second launcher
            // would race this one for the lock and port, and fail unseen.
            let text = match lobby {
                Some(title) => format!("Opening {title}\u{2026}"),
                None => "Restarting Splitscreen Club\u{2026}".into(),
            };
            let _ = windows::spawn_splash(&splash, &text);
            return Ok(Next::Restart);
        }
        return Ok(Next::Quit);
    }
    #[cfg(windows)]
    updates.apply_on_exit();
    Ok(Next::Quit)
}

/// The version of the installed package, for reports.
#[cfg(windows)]
fn release(_root: &std::path::Path) -> Option<String> {
    velopack::locator::auto_locate_app_manifest(velopack::locator::LocationContext::FromCurrentExe)
        .ok()
        .map(|locator| locator.get_manifest_version_full_string())
}
#[cfg(not(windows))]
fn release(root: &std::path::Path) -> Option<String> {
    let build: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("build.json")).ok()?).ok()?;
    build["version"].as_str().map(str::to_owned)
}

/// The welcome window's file; gone with this value, so the window never
/// outlives a host that failed to start.
#[cfg(windows)]
struct Welcome(std::path::PathBuf);
#[cfg(windows)]
impl Drop for Welcome {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The host's port must be free. Right after a restart the previous host
/// may still be letting go of it, so give it a moment then.
fn port_free(port: u16, restart: bool) -> std::io::Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(_) => return Ok(()),
            Err(error) if !restart || std::time::Instant::now() >= deadline => return Err(error),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(250)),
        }
    }
}

#[cfg(windows)]
fn stop_tree(child: &mut std::process::Child) -> io::Result<()> {
    // Before the startup pipe is released, this child cannot have descendants.
    if child.try_wait()?.is_none() {
        child.kill()?;
        child.wait()?;
    }
    Ok(())
}

fn main() {
    // A copy of this executable covering the screen during an update.
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--update-cover") {
        if let Some(flag) = std::env::args_os().nth(2) {
            let text = std::env::args()
                .nth(3)
                .unwrap_or_else(|| "Updating Splitscreen Club\u{2026}".into());
            windows::show_update_cover(flag.into(), text);
        }
        return;
    }
    // The loading screen alone, driven by hand: write "0.5\nSome step" to
    // the file to move it, delete the file to close it.
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--welcome-preview") {
        if let Some(flag) = std::env::args_os().nth(2) {
            let flag = std::path::PathBuf::from(flag);
            if !flag.exists() {
                let _ = fs::write(&flag, "0.3\nStarting the host\u{2026}");
            }
            windows::show_welcome(flag);
        }
        return;
    }
    #[cfg(windows)]
    velopack::VelopackApp::build()
        .set_auto_apply_on_startup(false)
        .on_after_install_fast_callback(|_| {
            let _ = links::register();
        })
        .on_after_update_fast_callback(|_| {
            let _ = links::register();
        })
        .on_before_uninstall_fast_callback(|_| {
            let _ = links::unregister();
        })
        .run();
    host();
}

fn host() {
    let mut restart = false;
    let result = loop {
        match run(restart) {
            Ok(Next::Quit) => break Ok(()),
            Ok(Next::Restart) => restart = true,
            Err(error) => break Err(error),
        }
    };
    if let Err(error) = result {
        // Never leave a restart cover hiding the error.
        #[cfg(windows)]
        if let Ok(local) = data::user_dir() {
            let _ = fs::remove_file(windows::UpdateFiles::new(&local).splash);
        }
        #[cfg(windows)]
        windows::show_error(&error.to_string());
        #[cfg(not(windows))]
        eprintln!("Splitscreen Club could not start or close: {error}");
        std::process::exit(1);
    }
}
