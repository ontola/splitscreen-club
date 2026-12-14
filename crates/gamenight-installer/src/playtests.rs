//! Retire only superseded private previews after the desktop session ends.
//! Normal catalogue installs, shared runtimes, local builds and renamed
//! backups are outside this cache.
use super::{CatalogEntry, Marker};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

const ENTRY: &str = ".gamenight-entry.json";
const INSTALL: &str = ".gamenight-install.json";

/// A preview can roll back to an already cached version. Remember its use
/// separately from the original extraction time, which must stay immutable.
pub async fn selected(dir: &Path) {
    let path = dir.join(ENTRY);
    let _ = tokio::task::spawn_blocking(move || {
        if regular(&path) {
            if let Ok(file) = fs::File::options().write(true).open(path) {
                let _ = file.set_modified(SystemTime::now());
            }
        }
    })
    .await;
}

fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 == 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    !meta.is_symlink()
}

fn regular(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && plain(&m))
}

fn directory(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && plain(&m))
}

struct Build {
    path: PathBuf,
    hash: String,
    inventory: Option<String>,
    selected: SystemTime,
    installed: SystemTime,
}

impl Build {
    fn read(path: PathBuf, game: &str) -> Option<Self> {
        let hash = path.file_name()?.to_str()?;
        if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) || !directory(&path) {
            return None;
        }
        let install = path.join(INSTALL);
        let manifest = path.join(ENTRY);
        if !regular(&install) || !regular(&manifest) {
            return None;
        }
        let marker: Marker = serde_json::from_slice(&fs::read(&install).ok()?).ok()?;
        let entry: CatalogEntry = serde_json::from_slice(&fs::read(&manifest).ok()?).ok()?;
        let download = entry.downloads.get(gamenight_catalog::current_platform())?;
        if entry.id != game
            || !marker.sha256.eq_ignore_ascii_case(hash)
            || !download.sha256.eq_ignore_ascii_case(hash)
            || marker.url != download.url
        {
            return None;
        }
        let root = path.parent()?.parent()?;
        check_executable(root, &super::resolve_executable(download, &path))?;
        if let Some(runtime) = &download.runtime {
            let dir = super::runtime_dir(root, runtime);
            check_executable(root, &dir.join(&runtime.entrypoint))?;
            let marker = dir.join(INSTALL);
            if !regular(&marker) {
                return None;
            }
            let runtime_marker: Marker = serde_json::from_slice(&fs::read(marker).ok()?).ok()?;
            if !runtime_marker.sha256.eq_ignore_ascii_case(&runtime.sha256) {
                return None;
            }
        }
        Some(Self {
            hash: hash.to_ascii_lowercase(),
            inventory: marker.preview_inventory,
            path,
            selected: manifest.metadata().ok()?.modified().ok()?,
            installed: install.metadata().ok()?.modified().ok()?,
        })
    }

    fn unchanged(&self) -> bool {
        let Some(actual) = inventory(&self.path, Some(self.installed)) else {
            return false;
        };
        // Legacy builds only have the extraction timestamp.
        self.inventory
            .as_ref()
            .is_none_or(|expected| actual == *expected)
    }
}

// Both the game and any shared runtime must still be present. Reject
// traversal or linked directories even in a locally edited manifest.
fn check_executable(root: &Path, path: &Path) -> Option<()> {
    let mut current = root.to_owned();
    for component in path.strip_prefix(root).ok()?.components() {
        let std::path::Component::Normal(name) = component else {
            return None;
        };
        current.push(name);
        if !plain(&current.symlink_metadata().ok()?) {
            return None;
        }
    }
    regular(path).then_some(())
}

// Hash the sorted package layout and sizes, not gigabytes of content.
// Saves and mods may be copied in with their original timestamps. Also
// reject later edits, unreadable items, links and Windows junctions.
pub(super) fn inventory(root: &Path, installed: Option<SystemTime>) -> Option<String> {
    fn scan(root: &Path, installed: Option<SystemTime>) -> io::Result<Option<String>> {
        let mut items = Vec::new();
        let mut pending = vec![root.to_owned()];
        while let Some(dir) = pending.pop() {
            if !directory(&dir) {
                return Ok(None);
            }
            for item in fs::read_dir(&dir)? {
                let item = item?;
                let meta = item.metadata()?;
                if !plain(&meta) {
                    return Ok(None);
                }
                if dir == root && (item.file_name() == ENTRY || item.file_name() == INSTALL) {
                    continue;
                }
                if let Some(time) = installed {
                    if meta.modified()? > time || meta.created().is_ok_and(|t| t > time) {
                        return Ok(None);
                    }
                }
                let path = item.path();
                let Some(name) = path.strip_prefix(root).ok().and_then(Path::to_str) else {
                    return Ok(None);
                };
                items.push((name.to_owned(), meta.is_dir(), meta.len()));
                if meta.is_dir() {
                    pending.push(path);
                } else if !meta.is_file() {
                    return Ok(None);
                }
            }
        }
        items.sort_unstable();
        let mut digest = Sha256::new();
        for (name, dir, size) in items {
            digest.update(name.as_bytes());
            digest.update([0, dir as u8]);
            digest.update(size.to_le_bytes());
        }
        Ok(Some(super::hex(&digest.finalize())))
    }
    scan(root, installed).ok().flatten()
}

/// Only call after a successful host shutdown while holding launcher.lock.
pub fn prune(local: &Path) -> io::Result<usize> {
    let games = local.join("games");
    let root = games.join(".playtests");
    if !directory(&games) || !directory(&root) {
        return Ok(0);
    }
    let registrations = match fs::read_to_string(local.join("local-games.json")) {
        Ok(s) => s.to_ascii_lowercase(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for game in fs::read_dir(root)? {
        let game = game?;
        let Ok(id) = game.file_name().into_string() else {
            continue;
        };
        if id.starts_with('.') || !directory(&game.path()) {
            continue;
        }
        let mut builds: Vec<_> = fs::read_dir(game.path())?
            .filter_map(|item| Build::read(item.ok()?.path(), &id))
            .collect();
        builds.sort_by_key(|b| (b.selected, b.installed));
        let Some(latest) = builds.pop() else { continue };
        for build in builds {
            if (build.selected, build.installed) == (latest.selected, latest.installed)
                || registrations.contains(&build.hash)
                || !build.unchanged()
            {
                continue;
            }
            if fs::remove_dir_all(&build.path).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    struct Session(PathBuf);
    impl Session {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("club-previews-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }

        fn build(&self, id: &str, version: u8) -> PathBuf {
            let sha = format!("{version:064x}");
            let dir = self.0.join("games/.playtests").join(id).join(&sha);
            fs::create_dir_all(dir.join("bin")).unwrap();
            fs::write(dir.join("bin/run"), b"test").unwrap();
            let url = "https://example.com/preview.zip";
            let entry = serde_json::json!({
                "id":id, "title":"Preview", "players":{"min":1,"max":4},
                "price":"free", "integration":{"level":"integrated","protocol":1},
                "downloads":{(gamenight_catalog::current_platform()):{
                    "url":url, "sha256":sha, "entrypoint":"bin/run"
                }}
            });
            fs::write(
                dir.join(INSTALL),
                serde_json::json!({"sha256":sha,"url":url}).to_string(),
            )
            .unwrap();
            fs::write(dir.join(ENTRY), entry.to_string()).unwrap();
            // Deliberately separate recency even on coarse filesystems.
            stamp(
                &dir.join(ENTRY),
                UNIX_EPOCH + Duration::from_secs(1_700_000_000 + 5 * u64::from(version)),
            );
            dir
        }
    }

    fn stamp(path: &Path, time: SystemTime) {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }
    impl Drop for Session {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[tokio::test]
    async fn last_selected_preview_wins_including_a_rollback() {
        let session = Session::new();
        let first = session.build("alpha", 1);
        let second = session.build("alpha", 2);
        let third = session.build("alpha", 3);
        let only = session.build("beta", 1);
        let normal = session.0.join("games/alpha/saved/world");
        fs::create_dir_all(&normal).unwrap();
        for root in [".runtimes", ".staging-42"] {
            session.build(root, 1);
            session.build(root, 2);
        }
        selected(&first).await;
        // Selection changes the shelf only. No deletion until shutdown.
        assert!(second.exists() && third.exists());
        assert_eq!(prune(&session.0).unwrap(), 2);
        assert!(only.exists() && first.exists() && normal.exists());
        assert!(!second.exists() && !third.exists());
        assert_eq!(prune(&session.0).unwrap(), 0);
    }

    #[test]
    fn damaged_or_unfinished_download_never_displaces_a_complete_preview() {
        let session = Session::new();
        let first = session.build("alpha", 1);
        let missing = session.build("alpha", 2);
        fs::remove_file(missing.join("bin/run")).unwrap();
        let bad = session.build("alpha", 3);
        fs::write(bad.join(INSTALL), b"{}").unwrap();
        let different = session.build("alpha", 4);
        fs::copy(first.join(ENTRY), different.join(ENTRY)).unwrap();
        let incomplete = session.build("alpha", 5);
        fs::remove_file(incomplete.join(ENTRY)).unwrap();
        assert_eq!(prune(&session.0).unwrap(), 0);
        assert!(first.exists());
    }

    #[test]
    fn unrelated_trees_local_registrations_and_saves_are_preserved() {
        let session = Session::new();
        for name in ["local-playtests", "games-disabled-20261029"] {
            session.build("alpha", 1);
            session.build("alpha", 2);
            let games = session.0.join("games");
            let destination = session.0.join(name);
            fs::rename(&games, &destination).unwrap();
            assert!(destination.join(".playtests/alpha").exists());
        }
        let pinned = session.build("alpha", 1);
        let registration = serde_json::json!([{"launch":{"command":pinned.join("bin/run")}}]);
        fs::write(session.0.join("local-games.json"), registration.to_string()).unwrap();
        let changed = session.build("alpha", 2);
        let save = changed.join("bin/save.dat");
        fs::write(&save, b"save").unwrap();
        stamp(&save, SystemTime::now() + Duration::from_secs(60));
        let latest = session.build("alpha", 3);
        assert_eq!(prune(&session.0).unwrap(), 0);
        assert!(pinned.exists() && latest.exists());
        assert_eq!(fs::read(save).unwrap(), b"save");
        for name in ["local-playtests", "games-disabled-20261029"] {
            assert_eq!(
                fs::read_dir(session.0.join(name).join(".playtests/alpha"))
                    .unwrap()
                    .count(),
                2
            );
        }
    }

    #[test]
    fn newest_complete_build_is_kept_for_older_installations() {
        let session = Session::new();
        let old = session.build("alpha", 1);
        let current = session.build("alpha", 2);
        assert_eq!(prune(&session.0).unwrap(), 1);
        assert!(!old.exists() && current.exists());
    }
}
