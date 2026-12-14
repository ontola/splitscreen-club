use std::{io, path::PathBuf};

pub fn user_dir() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("GAMENIGHT_DATA_DIR") {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err(io::Error::other("GAMENIGHT_DATA_DIR must be absolute"));
        }
        return Ok(path);
    }
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA");
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join("Library/Application Support")
            .into_os_string()
    });
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME").or_else(|| {
        std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join(".local/share").into_os_string())
    });
    let base = base
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("Cannot locate the user data directory"))?;
    #[cfg(windows)]
    let directory = gamenight_protocol::host_paths::windows_dir(&base);
    #[cfg(not(windows))]
    let directory = base.join("GameNight");
    Ok(directory)
}

/// User-owned registrations survive regeneration of the launcher's shelf.
/// Downloaded catalogue games still fill gaps after this local overlay. They
/// never replace a lobby the package ships (except with a local build of that
/// lobby), nor take the reserved `lobby` id.
pub fn merge_local_games(
    shelf: &mut serde_json::Value,
    directory: &std::path::Path,
) -> io::Result<()> {
    let path = directory.join("local-games.json");
    if !path.exists() {
        return Ok(());
    }
    let games = gamenight_daemon::load_library(&path.to_string_lossy())?;
    let entries = shelf
        .as_array_mut()
        .ok_or_else(|| io::Error::other("Shelf must be an array"))?;
    for game in games {
        let value = serde_json::to_value(&game).map_err(io::Error::other)?;
        let id = value["id"].as_str().unwrap_or_default();
        // A local lobby build of a bundled lobby (same id, also a lobby)
        // replaces it below once it is runnable; anything else leaves the
        // packaged lobby alone.
        let lobby_api = |entry: &serde_json::Value| {
            entry["launch"]["env"]["GAMENIGHT_LOBBY_API"].as_str() == Some("1")
        };
        let bundled_lobby = entries
            .iter()
            .any(|entry| entry["id"].as_str() == Some(id) && lobby_api(entry));
        if id.is_empty() || id == "lobby" || (bundled_lobby && !lobby_api(&value)) {
            continue;
        }
        let Some(launch) = &game.launch else {
            continue;
        };
        let command = std::path::Path::new(&launch.command);
        if !command.is_absolute() || !command.is_file() {
            eprintln!("Skipping unavailable local game: {id}");
            continue;
        }
        if let Some(cwd) = &launch.cwd {
            if !std::path::Path::new(cwd).is_absolute() || !std::path::Path::new(cwd).is_dir() {
                continue;
            }
        }
        entries.retain(|entry| entry["id"].as_str() != Some(id));
        entries.push(value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_games_survive_shelf_regeneration_without_replacing_lobby() {
        let dir =
            std::env::temp_dir().join(format!("gamenight-local-shelf-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let executable = std::env::current_exe().unwrap();
        let local = serde_json::json!([
            {"id":"ion-rush","title":"Local Ion Rush","launch":{"command":executable,"cwd":dir}},
            {"id":"lobby","title":"Invalid replacement","launch":{"command":executable}},
            {"id":"game-room","title":"Invalid replacement","launch":{"command":executable}},
            {"id":"missing","title":"Unavailable","launch":{"command":"not-installed.exe"}}
        ]);
        let local_lobby = serde_json::json!([{"id":"game-room","title":"Local room","launch":{"command":executable,"env":{"GAMENIGHT_LOBBY_API":"1"}}}]);
        std::fs::write(dir.join("local-games.json"), local.to_string()).unwrap();
        for _ in 0..2 {
            let mut shelf = serde_json::json!([
                {"id":"game-room","title":"Game Room","launch":{"command":executable,"env":{"GAMENIGHT_LOBBY_API":"1"}}},
                {"id":"ion-rush","title":"Old build"}
            ]);
            merge_local_games(&mut shelf, &dir).unwrap();
            assert_eq!(shelf.as_array().unwrap().len(), 2);
            assert_eq!(shelf[0]["title"], "Game Room");
            assert_eq!(shelf[1]["title"], "Local Ion Rush");
        }
        // A local build of the lobby itself runs instead of the packaged one.
        std::fs::write(dir.join("local-games.json"), local_lobby.to_string()).unwrap();
        let mut shelf = serde_json::json!([{"id":"game-room","title":"Game Room","launch":{"command":executable,"env":{"GAMENIGHT_LOBBY_API":"1"}}}]);
        merge_local_games(&mut shelf, &dir).unwrap();
        assert_eq!(shelf[0]["title"], "Local room");
        std::fs::remove_file(dir.join("local-games.json")).unwrap();
        let mut shelf = serde_json::json!([{"id":"lobby"}]);
        merge_local_games(&mut shelf, &dir).unwrap();
        assert_eq!(shelf.as_array().unwrap().len(), 1);
        std::fs::remove_dir(&dir).unwrap();
    }
}
