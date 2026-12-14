//! Shared filesystem locations for the launcher and its host processes.
use std::path::{Path, PathBuf};

pub fn user_data_root() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        })
}

/// Older installations have absolute paths in their registrations and saves.
/// A lobby view preference alone may already exist in Splitscreen Club.
pub fn windows_dir(base: &Path) -> PathBuf {
    let legacy = base.join("GameNight");
    if legacy.is_dir() {
        legacy
    } else {
        base.join("Splitscreen Club")
    }
}

pub fn host_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(dir) = std::env::var_os("GAMENIGHT_DATA_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return dir;
        }
        windows_dir(&user_data_root())
    }
    #[cfg(not(windows))]
    user_data_root().join("gamenight")
}

#[test]
fn fresh_and_legacy_windows_profiles_keep_one_data_directory() {
    let base = std::env::temp_dir().join(format!("club-path-{}", uuid::Uuid::new_v4()));
    let club = base.join("Splitscreen Club");
    let old = base.join("GameNight");
    assert_eq!(windows_dir(&base), club);
    std::fs::create_dir_all(&club).unwrap();
    assert_eq!(windows_dir(&base), club);
    assert!(!old.exists());
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("local-games.json"), "[]").unwrap();
    assert_eq!(windows_dir(&base), old);
    std::fs::remove_dir_all(&base).unwrap();
}
