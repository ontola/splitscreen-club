//! Players' mods switched on at this table (warp engine/docs/mods.md).
//!
//! The cloud says which mods are on (`mods` in the lobby poll reply: a
//! revision and, per mod, its game and a files link). This host keeps them
//! in `<data>/gamenight/mods-on/<game>/<mod-id>/`, and the daemon starts
//! every game with `WARP_MODS` pointing at that game's folder, so a Warp
//! game loads a mod that appears and drops one that goes, while it runs.
//!
//! Files are written beside the folder first (`.staging`, which no game
//! reads) and moved into place, so a game never loads half a file.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The environment variable Warp games read (script::MODS_ENV).
pub const ENV: &str = "WARP_MODS";

/// Where this host keeps the mods that are on: the same data root as
/// gamenight-store's `data_root`.
pub fn root() -> PathBuf {
    if let Some(dir) = std::env::var_os("GAMENIGHT_MODS_ON") {
        return dir.into();
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        })
        .join("gamenight/mods-on")
}

/// The folder a game gets as `WARP_MODS`. Made if missing.
pub fn dir(game: &str) -> PathBuf {
    let d = root().join(safe(game).unwrap_or("unknown"));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// A game or mod id usable as one folder name.
fn safe(id: &str) -> Option<&str> {
    (!id.is_empty()
        && id.len() <= 120
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(id)
}

/// A mod's file path, relative, without `..`.
fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 200
        && !path.starts_with('/')
        && !path.contains('\\')
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != ".." && !p.starts_with('.'))
}

/// One mod that is on: its game, its id and its files (path -> text).
#[derive(Clone, Debug, PartialEq)]
pub struct On {
    pub game: String,
    pub id: String,
    pub files: BTreeMap<String, String>,
}

/// Make `root` hold exactly the mods in `on`: new mods and changed files
/// are written, files a mod no longer has and mods that went off are
/// removed. Unchanged files are left alone (a Warp game keeps a module's
/// state when it is not touched). Returns what changed, for the log.
pub fn sync(root: &Path, on: &[On]) -> std::io::Result<Vec<String>> {
    let staging = root.join(".staging");
    std::fs::create_dir_all(&staging)?;
    let mut lines = Vec::new();
    let mut wanted: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for m in on {
        let (Some(game), Some(id)) = (safe(&m.game), safe(&m.id)) else {
            continue;
        };
        wanted.entry(game).or_default().insert(id);
        let dir = root.join(game).join(id);
        let fresh = !dir.exists();
        let mut changed = 0;
        for (path, text) in m.files.iter().filter(|(p, _)| safe_path(p)) {
            let target = dir.join(path);
            if std::fs::read_to_string(&target).ok().as_deref() == Some(text.as_str()) {
                continue;
            }
            let tmp = staging.join(format!("{game}-{id}-{changed}.tmp"));
            std::fs::write(&tmp, text)?;
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::rename(&tmp, &target)?;
            changed += 1;
        }
        // Files the mod no longer has.
        let mut kept = Vec::new();
        list(&dir, &dir, &mut kept);
        for path in kept {
            if !m.files.contains_key(&path) {
                let _ = std::fs::remove_file(dir.join(&path));
                changed += 1;
            }
        }
        if fresh {
            lines.push(format!("mod {id} on for {game}"));
        } else if changed > 0 {
            lines.push(format!("mod {id} for {game}: {changed} files changed"));
        }
    }
    // Mods that went off: moved out of the game's folder first, in one step.
    for game in std::fs::read_dir(root)?.flatten() {
        let name = game.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || !game.path().is_dir() {
            continue;
        }
        for m in std::fs::read_dir(game.path())?.flatten() {
            let id = m.file_name().to_string_lossy().to_string();
            if wanted
                .get(name.as_str())
                .is_some_and(|ids| ids.contains(id.as_str()))
            {
                continue;
            }
            let gone = staging.join(format!("off-{name}-{id}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&gone);
            if std::fs::rename(m.path(), &gone).is_ok() {
                let _ = std::fs::remove_dir_all(&gone);
                lines.push(format!("mod {id} off for {name}"));
            }
        }
    }
    Ok(lines)
}

fn list(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            list(root, &p, out);
        } else if let Ok(rel) = p.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// The `mods` part of a lobby poll reply.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Reply {
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub on: Vec<Listed>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct Listed {
    pub game: String,
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// A `/v1/game-files/` link on the cloud: `{files: {path: text}}`.
    pub url: String,
}

/// Fetch every listed mod's files from `origin` and sync them into
/// [`root`]. A mod whose files cannot be fetched now keeps what this host
/// has of it.
pub async fn apply(http: &reqwest::Client, origin: &str, reply: &Reply) -> Vec<String> {
    let root = root();
    let mut on = Vec::new();
    for m in &reply.on {
        if !m.url.starts_with("/v1/game-files/") {
            continue;
        }
        let fetched = async {
            let r = http.get(format!("{origin}{}", m.url)).send().await.ok()?;
            if !r.status().is_success() {
                return None;
            }
            let j: serde_json::Value = r.json().await.ok()?;
            serde_json::from_value::<BTreeMap<String, String>>(j.get("files")?.clone()).ok()
        }
        .await;
        let files = match fetched {
            Some(files) => files,
            // Keep what is on disk.
            None => {
                let dir = root.join(&m.game).join(&m.id);
                let mut paths = Vec::new();
                list(&dir, &dir, &mut paths);
                paths
                    .into_iter()
                    .filter_map(|p| Some((p.clone(), std::fs::read_to_string(dir.join(&p)).ok()?)))
                    .collect()
            }
        };
        on.push(On {
            game: m.game.clone(),
            id: m.id.clone(),
            files,
        });
    }
    let root2 = root.clone();
    tokio::task::spawn_blocking(move || sync(&root2, &on))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(game: &str, id: &str, files: &[(&str, &str)]) -> On {
        On {
            game: game.into(),
            id: id.into(),
            files: files
                .iter()
                .map(|(p, t)| (p.to_string(), t.to_string()))
                .collect(),
        }
    }

    #[test]
    fn mods_switch_on_change_and_go_off_in_the_games_folder() {
        let root = std::env::temp_dir().join(format!("mods-on-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let fast = on(
            "spellstorm",
            "fast-1",
            &[
                ("fast.luau", "return { a = 1 }"),
                ("lib/more.luau", "return {}"),
            ],
        );
        let lines = sync(&root, std::slice::from_ref(&fast)).unwrap();
        assert_eq!(lines, vec!["mod fast-1 on for spellstorm"]);
        let file = root.join("spellstorm/fast-1/fast.luau");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "return { a = 1 }");
        // Nothing changed: nothing is written (a game keeps the module's state).
        let stamp = std::fs::metadata(&file).unwrap().modified().unwrap();
        assert!(sync(&root, &[fast]).unwrap().is_empty());
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), stamp);
        // An edit: one file changes, one goes.
        let edited = on("spellstorm", "fast-1", &[("fast.luau", "return { a = 2 }")]);
        assert_eq!(
            sync(&root, &[edited]).unwrap(),
            vec!["mod fast-1 for spellstorm: 2 files changed"]
        );
        assert!(!root.join("spellstorm/fast-1/lib/more.luau").exists());
        // Off, and paths that try to leave the folder are never written.
        let evil = on(
            "spellstorm",
            "x",
            &[
                ("../../escape.luau", "return {}"),
                (".hidden.luau", "return {}"),
            ],
        );
        let lines = sync(&root, &[evil]).unwrap();
        assert!(
            lines.contains(&"mod fast-1 off for spellstorm".to_string()),
            "{lines:?}"
        );
        assert!(!root.join("spellstorm/fast-1").exists());
        assert!(
            !root.join("escape.luau").exists() && !root.join("spellstorm/escape.luau").exists()
        );
        assert!(!root.join("spellstorm/x/.hidden.luau").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
