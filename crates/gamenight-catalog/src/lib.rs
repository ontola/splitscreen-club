//! The GameNight catalogue: one JSON file per game under `catalog/games/`,
//! answering what a party wants to know before picking a game — player
//! counts, disk/CPU/GPU/RAM needs, where to get it, and how integrated it
//! honestly is.
//!
//! This crate is the schema's enforcement arm: serde types with
//! `deny_unknown_fields`, a directory loader, and cross-field validation.
//! The test suite validates every committed entry, so CI reviews catalogue
//! PRs automatically.

use std::collections::BTreeMap;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    /// Editor hint only; not validated. Points at `../schema.json`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Lowercase kebab-case; equals the filename and the wire game id.
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer: Option<String>,
    pub players: Players,
    /// Rough length of one match, for playlist pacing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_minutes: Option<u32>,
    pub price: Price,
    pub integration: Integration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirements: Option<Requirements>,
    /// Portrait cover art. Use a small embedded PNG for offline lobby rendering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// Square game icon (favicon), used on case spines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Gameplay screenshot, displayed on the lobby TV.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Store / homepage / source links. Paid games are obtained here.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub links: BTreeMap<String, String>,
    /// Direct downloads keyed by platform (`linux` / `windows` / `mac`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub downloads: BTreeMap<String, Download>,
    /// Repo-relative path for games bundled with GameNight itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundled: Option<String>,
    /// Open beta: the lobby labels it BETA, suggests it, and asks the whole
    /// table for feedback afterwards (the developer's choice).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub beta: bool,
    /// Playable in rooms, but not shown in the store. Absent keeps the store's
    /// current choice; `false` lists the game again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// The game's version; beta feedback is grouped by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Players {
    pub min: u8,
    /// Couch seats, not online lobby size.
    pub max: u8,
    /// The count the game shines at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best: Option<u8>,
    /// What each player holds to play. `min`/`max` count only the players
    /// who hold it, so a phone game with two phones on the couch fits two.
    #[serde(default, skip_serializing_if = "PlayWith::is_controller")]
    pub play_with: PlayWith,
    /// At least this many players on a phone, for games where only some
    /// play on one (`play_with: "controller_or_phone"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_phones: Option<u8>,
    /// One player can also play on the keyboard, for a room with fewer
    /// controllers than people. Nice to have, not required.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keyboard: bool,
    /// That keyboard player can also use the mouse (to aim, look or
    /// click): the game is made for keyboard and mouse, not only playable
    /// on keys. Implies `keyboard`. Nice to have, not required.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mouse: bool,
    /// Players who can share one keyboard (2: a left half, WASD, and a
    /// right half, the arrows). Implies `keyboard`. Absent: one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_keyboard: Option<u8>,
}

/// What a player needs in hand: a controller (default), a linked phone,
/// both, or either.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlayWith {
    #[default]
    Controller,
    Phone,
    ControllerAndPhone,
    ControllerOrPhone,
}

impl PlayWith {
    pub fn is_controller(&self) -> bool {
        *self == PlayWith::Controller
    }
}

impl From<PlayWith> for gamenight_protocol::PlayWith {
    fn from(value: PlayWith) -> Self {
        match value {
            PlayWith::Controller => Self::Controller,
            PlayWith::Phone => Self::Phone,
            PlayWith::ControllerAndPhone => Self::ControllerAndPhone,
            PlayWith::ControllerOrPhone => Self::ControllerOrPhone,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Price {
    Free,
    PayWhatYouWant,
    Paid,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Integration {
    pub level: IntegrationLevel,
    /// Protocol version spoken (required for integrated/certified).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
    /// e.g. "gamenight-certify 0.1.0" (required for certified).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certified_with: Option<String>,
}

/// The integration ladder, honest by construction.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationLevel {
    /// Speaks the protocol and passes gamenight-certify.
    Certified,
    /// Speaks the protocol; not (yet) certified.
    Integrated,
    /// Launchable but silent: no protocol, transitions are kill-and-relaunch.
    Adapter,
    /// Wishlist: metadata only.
    Planned,
}

impl IntegrationLevel {
    pub fn label(&self) -> &'static str {
        match self {
            IntegrationLevel::Certified => "certified",
            IntegrationLevel::Integrated => "integrated",
            IntegrationLevel::Adapter => "adapter",
            IntegrationLevel::Planned => "planned",
        }
    }
}

/// Approximate, honest hardware needs. Target: a living-room PC.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Requirements {
    /// Installed size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_mb: Option<u32>,
    /// Beyond the OS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ram_mb: Option<u32>,
    /// Plain words: "any dual-core".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<String>,
    /// Plain words: "integrated is fine".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Download {
    pub url: String,
    /// Required — the daemon refuses unverifiable installs.
    pub sha256: String,
    /// The download itself, not installed size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_mb: Option<u32>,
    /// Path to the runnable executable, relative to the extracted archive's
    /// root. Required when [`Self::is_archive`] — there's no way to guess
    /// what's inside a tarball. Omitted for a bare-binary download, where
    /// the download itself (its URL's filename) is the executable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<String>,
    /// Shared interpreter needed to launch this game (downloaded once).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<RuntimeDownload>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuntimeDownload {
    pub id: String,
    pub url: String,
    pub sha256: String,
    pub entrypoint: String,
    #[serde(default)]
    pub argument: RuntimeArgument,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeArgument {
    #[default]
    EntryPoint,
    /// Pass the directory containing the game's entrypoint (e.g. LÖVE).
    GameDirectory,
}

impl RuntimeDownload {
    pub fn download(&self) -> Download {
        Download {
            url: self.url.clone(),
            sha256: self.sha256.clone(),
            size_mb: None,
            entrypoint: Some(self.entrypoint.clone()),
            runtime: None,
        }
    }
}

impl Download {
    /// True if `url` is an archive that needs unpacking (`.tar.gz`/`.tgz`/
    /// `.zip`) rather than already being the runnable artifact.
    pub fn is_archive(&self) -> bool {
        let lower = self.url.to_ascii_lowercase();
        lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || lower.ends_with(".zip")
    }
}

fn safe_entrypoint(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub const PLATFORMS: &[&str] = &["linux", "windows", "mac"];

/// The `downloads` key for the platform this process is running on.
pub fn current_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

impl CatalogEntry {
    /// The download that can be fetched with zero user interaction for
    /// `platform`: free (no login/store wall to click through) and a
    /// direct, hash-verified binary. `None` for paid/store-only games or
    /// platforms with no direct download — regardless of integration level,
    /// since a `planned` game is just as installable as a `certified` one.
    pub fn auto_download_for(&self, platform: &str) -> Option<&Download> {
        (self.price == Price::Free)
            .then(|| self.downloads.get(platform))
            .flatten()
    }

    /// [`Self::auto_download_for`] for the platform this process is running on
    /// — what the daemon checks before silently pre-warming a game.
    pub fn auto_download_here(&self) -> Option<&Download> {
        self.auto_download_for(current_platform())
    }

    /// The direct download a grant unlocks for `platform`: a paid (or
    /// pay-what-you-want) hosted game whose download the cloud serves only
    /// while someone seated at the table owns it. `None` for free games
    /// (they need no grant) and platforms with no direct download.
    pub fn granted_download_for(&self, platform: &str) -> Option<&Download> {
        (self.price != Price::Free)
            .then(|| self.downloads.get(platform))
            .flatten()
    }

    /// [`Self::granted_download_for`] for the platform this process is running on.
    pub fn granted_download_here(&self) -> Option<&Download> {
        self.granted_download_for(current_platform())
    }

    /// What this host may fetch for `platform`: a free game's download
    /// always, a paid one's only while `grant` (a seated owner's download
    /// grant) is present. Fetch a granted download from
    /// [`Download::url_with_grant`], never its bare `url`.
    pub fn download_for(&self, platform: &str, grant: Option<&str>) -> Option<&Download> {
        self.auto_download_for(platform).or_else(|| {
            grant
                .is_some()
                .then(|| self.granted_download_for(platform))
                .flatten()
        })
    }
}

impl Download {
    /// `url` with a download grant appended as the `grant` query parameter,
    /// which the cloud requires (HTTP 402 otherwise) for a paid game. The
    /// result contains a secret: keep it out of logs, labels and markers.
    pub fn url_with_grant(&self, grant: &str) -> String {
        let separator = if self.url.contains('?') { '&' } else { '?' };
        let mut url = format!("{}{separator}grant=", self.url);
        for byte in grant.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                url.push(byte as char);
            } else {
                url.push_str(&format!("%{byte:02X}"));
            }
        }
        url
    }
}

/// Validate one entry; returns human-readable problems (empty = valid).
pub fn validate(entry: &CatalogEntry, filename: &str) -> Vec<String> {
    validate_entry(entry, filename, false)
}

/// `hosted` entries come from the published catalogue, whose paid downloads
/// the cloud serves only with a seated owner's grant. Committed entries
/// still sell paid games through store `links` alone.
fn validate_entry(entry: &CatalogEntry, filename: &str, hosted: bool) -> Vec<String> {
    let mut problems = Vec::new();
    let mut check = |ok: bool, msg: &str| {
        if !ok {
            problems.push(msg.to_string());
        }
    };

    check(
        entry
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !entry.id.is_empty(),
        "id must be lowercase kebab-case",
    );
    check(
        filename == format!("{}.json", entry.id),
        &format!("filename must be {}.json", entry.id),
    );
    check(!entry.title.trim().is_empty(), "title must not be empty");

    check(entry.players.min >= 1, "players.min must be >= 1");
    check(
        entry.players.max >= entry.players.min,
        "players.max must be >= players.min",
    );
    if let Some(best) = entry.players.best {
        check(
            (entry.players.min..=entry.players.max).contains(&best),
            "players.best must be within min..=max",
        );
    }
    if let Some(phones) = entry.players.min_phones {
        check(
            (1..=entry.players.max).contains(&phones),
            "players.min_phones must be within 1..=max",
        );
        check(
            entry.players.play_with != PlayWith::Controller,
            "players.min_phones needs a play_with that uses phones",
        );
    }

    match entry.integration.level {
        IntegrationLevel::Certified => {
            check(
                entry.integration.protocol.is_some(),
                "certified entries must state integration.protocol",
            );
            check(
                entry.integration.certified_with.is_some(),
                "certified entries must state integration.certified_with",
            );
        }
        IntegrationLevel::Integrated => check(
            entry.integration.protocol.is_some(),
            "integrated entries must state integration.protocol",
        ),
        _ => check(
            entry.integration.certified_with.is_none(),
            "only certified entries may claim certified_with",
        ),
    }

    for (platform, dl) in &entry.downloads {
        check(
            PLATFORMS.contains(&platform.as_str()),
            &format!("unknown download platform '{platform}' (use linux/windows/mac)"),
        );
        check(
            dl.url.starts_with("https://"),
            &format!("{platform} download url must be https"),
        );
        check(
            dl.sha256.len() == 64 && dl.sha256.chars().all(|c| c.is_ascii_hexdigit()),
            &format!("{platform} sha256 must be 64 hex chars"),
        );
        check(
            !dl.is_archive() || dl.entrypoint.as_deref().is_some_and(|e| !e.is_empty()),
            &format!(
                "{platform} download is an archive — entrypoint required \
                 (which file inside it to run)"
            ),
        );
        if let Some(runtime) = &dl.runtime {
            check(
                !runtime.id.is_empty()
                    && runtime
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "runtime id must be lowercase kebab-case",
            );
            check(
                runtime.url.starts_with("https://"),
                "runtime url must be https",
            );
            check(
                runtime.sha256.len() == 64 && runtime.sha256.chars().all(|c| c.is_ascii_hexdigit()),
                "runtime sha256 must be 64 hex chars",
            );
            check(
                safe_entrypoint(&runtime.entrypoint),
                "runtime entrypoint must be a relative path within the archive",
            );
        }
        if let Some(entrypoint) = &dl.entrypoint {
            check(
                safe_entrypoint(entrypoint),
                &format!("{platform} entrypoint must be a relative path within the archive"),
            );
        }
    }
    if entry.price == Price::Paid {
        check(
            hosted || entry.downloads.is_empty(),
            "paid games use links (stores), never direct downloads",
        );
        check(
            !entry.links.is_empty() || (hosted && !entry.downloads.is_empty()),
            "paid games must link to where they're sold",
        );
    }
    for url in entry.links.values() {
        check(
            url.starts_with("https://"),
            &format!("link '{url}' must be https"),
        );
    }
    for (kind, art) in [
        ("cover", &entry.cover),
        ("icon", &entry.icon),
        ("screenshot", &entry.screenshot),
    ] {
        if let Some(cover) = art {
            check(
                cover.starts_with("https://")
                    || gamenight_protocol::artwork::decode_png_data_uri(cover).is_some(),
                &format!(
                    "{kind} must be an https URL or PNG data URI (up to 256 KiB and 1024×1024)"
                ),
            );
        }
    }
    problems
}

/// Load and validate every entry in a `catalog/games` directory.
/// Returns entries sorted by id, or all problems found.
pub fn load_dir(dir: &Path) -> Result<Vec<CatalogEntry>, Vec<String>> {
    let mut entries = Vec::new();
    let mut problems = Vec::new();
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| vec![format!("cannot read {}: {e}", dir.display())])?
        .filter_map(|r| r.ok().map(|d| d.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();

    for path in paths {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                problems.push(format!("{filename}: unreadable: {e}"));
                continue;
            }
        };
        match serde_json::from_str::<CatalogEntry>(&text) {
            Ok(entry) => {
                for p in validate(&entry, &filename) {
                    problems.push(format!("{filename}: {p}"));
                }
                entries.push(entry);
            }
            Err(e) => problems.push(format!("{filename}: {e}")),
        }
    }

    let mut ids = std::collections::HashSet::new();
    for e in &entries {
        if !ids.insert(&e.id) {
            problems.push(format!("duplicate id '{}'", e.id));
        }
    }

    if problems.is_empty() {
        // The launcher opts into a verified, atomically replaced hosted snapshot.
        // A missing/corrupt snapshot leaves the shipped offline catalog available.
        if let Some(path) = std::env::var_os("GAMENIGHT_PUBLISHED_CATALOG") {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(feed) = serde_json::from_str::<PublishedCatalog>(&text) {
                    if feed.schema == 1 && validate_published(&feed.games).is_ok() {
                        for remote in feed.games {
                            if let Some(existing) = entries.iter_mut().find(|e| e.id == remote.id) {
                                // Keep the shipped artwork where the published
                                // entry has none.
                                let mut remote = remote;
                                for (art, shipped) in [
                                    (&mut remote.cover, &mut existing.cover),
                                    (&mut remote.icon, &mut existing.icon),
                                    (&mut remote.screenshot, &mut existing.screenshot),
                                ] {
                                    if art.is_none() {
                                        *art = shipped.take();
                                    }
                                }
                                *existing = remote;
                            } else {
                                entries.push(remote);
                            }
                        }
                    }
                }
            }
        }
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(entries)
    } else {
        Err(problems)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishedCatalog {
    pub schema: u32,
    pub revision: String,
    pub games: Vec<CatalogEntry>,
}

pub fn validate_published(entries: &[CatalogEntry]) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for e in entries {
        problems.extend(validate_entry(e, &format!("{}.json", e.id), true));
        if matches!(e.id.as_str(), "lobby" | "demo-game")
            || e.bundled.is_some()
            || !ids.insert(&e.id)
        {
            problems.push(format!("{}: duplicate or protected hosted entry", e.id));
        }
        for download in e.downloads.values() {
            if !download.url.starts_with("https://") {
                problems.push(format!("{}: hosted downloads must use HTTPS", e.id));
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

/// The committed catalogue, relative to the workspace root.
///
/// Compile-time path: correct in a checkout, meaningless anywhere else. Use
/// [`catalog_dir`] for anything that runs on a user's machine.
pub fn workspace_catalog_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog/games")
}

/// The catalogue to actually read at runtime, wherever this is installed.
///
/// [`workspace_catalog_dir`] bakes in `CARGO_MANIFEST_DIR`, which is an
/// absolute path on the machine that *built* the binary. That works in
/// development and silently does nothing once shipped: the directory doesn't
/// exist, `load_dir` fails, and the party gets an empty shelf with no error
/// anyone would connect to a packaging mistake. So look beside the executable
/// first, and treat the build-time path as the last resort rather than the
/// first guess.
///
/// Order: `GAMENIGHT_CATALOG`, then the layouts we ship (a macOS `.app`, or a
/// plain directory of files), then the workspace.
pub fn catalog_dir() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("GAMENIGHT_CATALOG") {
        return std::path::PathBuf::from(dir);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            let candidates = [
                // GameNight.app/Contents/MacOS/x -> Contents/Resources/catalog/games
                "../Resources/catalog/games",
                // a plain unpacked layout: bin/x -> catalog/games
                "../catalog/games",
                "catalog/games",
            ];
            for rel in candidates {
                let candidate = bin_dir.join(rel);
                if candidate.is_dir() {
                    return candidate;
                }
            }
        }
    }
    workspace_catalog_dir()
}

/// JSON Schema for `CatalogEntry`, for editor autocomplete/inline validation.
/// `validate()` remains the source of truth for cross-field rules a JSON
/// Schema can't express (e.g. `players.max >= players.min`).
pub fn json_schema_pretty() -> String {
    let schema = schemars::schema_for!(CatalogEntry);
    serde_json::to_string_pretty(&schema).unwrap() + "\n"
}

/// The committed schema file, relative to the workspace root.
pub fn workspace_schema_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog/schema.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal(id: &str) -> CatalogEntry {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "title": "T",
            "players": { "min": 1, "max": 4 },
            "price": "free",
            "integration": { "level": "planned" }
        }))
        .unwrap()
    }

    #[test]
    fn small_embedded_png_is_a_valid_offline_cover() {
        let mut entry = minimal("art-test");
        entry.cover = Some("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jL1kAAAAASUVORK5CYII=".into());
        assert!(validate(&entry, "art-test.json").is_empty());
        assert!(entry.color.is_none());
        entry.icon = entry.cover.clone();
        entry.screenshot = entry.cover.clone();
        assert!(validate(&entry, "art-test.json").is_empty());
        entry.icon = Some("data:image/png;base64,broken".into());
        assert!(validate(&entry, "art-test.json")
            .iter()
            .any(|e| e.contains("icon must")));
        entry.icon = None;
        entry.screenshot = Some("file:///private.png".into());
        assert!(validate(&entry, "art-test.json")
            .iter()
            .any(|e| e.contains("screenshot must")));
        entry.screenshot = None;
        entry.cover = Some("data:image/png;base64,broken".into());
        assert!(!validate(&entry, "art-test.json").is_empty());
    }

    #[test]
    fn runtime_metadata_rejects_escaping_paths_and_unverified_downloads() {
        let mut entry: CatalogEntry =
            serde_json::from_str(include_str!("../../../catalog/games/blast-party.json")).unwrap();
        assert!(validate(&entry, "blast-party.json").is_empty());
        let runtime = entry
            .downloads
            .get_mut("windows")
            .unwrap()
            .runtime
            .as_mut()
            .unwrap();
        runtime.entrypoint = "C:\\outside.exe".into();
        runtime.id = "../outside".into();
        runtime.url = "http://example.com/runtime.zip".into();
        runtime.sha256 = "bad".into();
        let errors = validate(&entry, "blast-party.json");
        assert!(errors.len() >= 4, "{errors:?}");
        for path in [
            "/absolute",
            "../escape",
            "a/../../escape",
            "C:/escape",
            "a\\escape",
            "",
        ] {
            assert!(!safe_entrypoint(path));
        }
    }

    #[test]
    fn schema_json_is_up_to_date() {
        let committed = std::fs::read_to_string(workspace_schema_path()).expect(
            "catalog/schema.json is missing — run \
             `cargo run -p gamenight-catalog -- --write-schema`",
        );
        assert_eq!(
            committed.replace("\r\n", "\n"),
            json_schema_pretty(),
            "catalog/schema.json is stale — run \
             `cargo run -p gamenight-catalog -- --write-schema`"
        );
    }

    #[test]
    fn every_committed_entry_is_valid() {
        match load_dir(&workspace_catalog_dir()) {
            Ok(entries) => assert!(!entries.is_empty(), "catalogue should not be empty"),
            Err(problems) => panic!("catalogue invalid:\n  {}", problems.join("\n  ")),
        }
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let bad = serde_json::json!({
            "id": "x", "title": "X",
            "players": { "min": 1, "max": 4 },
            "price": "free",
            "integration": { "level": "planned" },
            "totally_made_up": true
        });
        assert!(serde_json::from_value::<CatalogEntry>(bad).is_err());
    }

    #[test]
    fn auto_downloadable_requires_free_and_a_platform_binary() {
        let mut e = minimal("free-game");
        e.downloads.insert(
            current_platform().into(),
            Download {
                url: "https://example.com/x.tar.gz".into(),
                sha256: "a".repeat(64),
                size_mb: None,
                entrypoint: Some("x/game".into()),
                runtime: None,
            },
        );
        assert!(e.auto_download_here().is_some());
        assert!(e.auto_download_for("not-a-real-platform").is_none());

        let mut paid = e.clone();
        paid.price = Price::Paid;
        paid.downloads.clear(); // paid + downloads is itself invalid, keep it a valid fixture
        assert!(paid.auto_download_here().is_none());

        let mut pwyw = e.clone();
        pwyw.price = Price::PayWhatYouWant;
        assert!(
            pwyw.auto_download_here().is_none(),
            "background installs are opt-out of any payment step, even optional ones"
        );

        let no_download = minimal("no-download");
        assert!(no_download.auto_download_here().is_none());
    }

    #[test]
    fn paid_downloads_need_a_grant() {
        let mut paid = minimal("paid-game");
        paid.price = Price::Paid;
        paid.downloads.insert(
            current_platform().into(),
            Download {
                url: "https://example.com/x.tar.gz".into(),
                sha256: "a".repeat(64),
                size_mb: None,
                entrypoint: Some("x/game".into()),
                runtime: None,
            },
        );
        assert!(paid.auto_download_here().is_none());
        assert!(paid.download_for(current_platform(), None).is_none());
        assert!(paid
            .download_for(current_platform(), Some("t0k.en"))
            .is_some());
        assert!(paid
            .download_for("not-a-real-platform", Some("t"))
            .is_none());
        assert!(paid.granted_download_here().is_some());

        let mut free = paid.clone();
        free.price = Price::Free;
        assert!(free.download_for(current_platform(), None).is_some());
        assert!(
            free.granted_download_here().is_none(),
            "free games need no grant"
        );
    }

    #[test]
    fn grant_is_appended_as_a_query_parameter() {
        let mut dl = Download {
            url: "https://cdn.example/games/x.zip".into(),
            sha256: "a".repeat(64),
            size_mb: None,
            entrypoint: Some("x/game".into()),
            runtime: None,
        };
        assert_eq!(
            dl.url_with_grant("ab-1.c"),
            "https://cdn.example/games/x.zip?grant=ab-1.c"
        );
        dl.url = "https://cdn.example/download?game=x&os=linux".into();
        assert_eq!(
            dl.url_with_grant("ab-1.c"),
            "https://cdn.example/download?game=x&os=linux&grant=ab-1.c"
        );
        assert_eq!(
            dl.url_with_grant("a b&c"),
            "https://cdn.example/download?game=x&os=linux&grant=a%20b%26c"
        );
    }

    #[test]
    fn only_hosted_paid_games_may_carry_direct_downloads() {
        let mut paid = minimal("hosted-paid");
        paid.price = Price::Paid;
        paid.downloads.insert(
            "linux".into(),
            Download {
                url: "https://cdn.example/hosted-paid.zip".into(),
                sha256: "a".repeat(64),
                size_mb: None,
                entrypoint: Some("game/run".into()),
                runtime: None,
            },
        );
        assert!(validate_published(std::slice::from_ref(&paid)).is_ok());
        assert!(!validate(&paid, "hosted-paid.json").is_empty());
        paid.downloads.clear();
        assert!(
            validate_published(&[paid]).is_err(),
            "a paid game with neither store links nor a hosted download"
        );
    }

    #[test]
    fn validation_catches_the_classics() {
        let mut e = minimal("bad-id");
        assert!(validate(&e, "wrong-name.json")
            .iter()
            .any(|p| p.contains("filename")));

        e.players.max = 0;
        assert!(!validate(&e, "bad-id.json").is_empty());

        let mut e = minimal("cert");
        e.integration.level = IntegrationLevel::Certified;
        let problems = validate(&e, "cert.json");
        assert!(problems.iter().any(|p| p.contains("protocol")));
        assert!(problems.iter().any(|p| p.contains("certified_with")));

        let mut e = minimal("paid-direct");
        e.price = Price::Paid;
        e.downloads.insert(
            "linux".into(),
            Download {
                url: "https://example.com/x.tar.gz".into(),
                sha256: "a".repeat(64),
                size_mb: None,
                entrypoint: Some("x/game".into()),
                runtime: None,
            },
        );
        assert!(validate(&e, "paid-direct.json")
            .iter()
            .any(|p| p.contains("never direct downloads")));

        let mut e = minimal("bad-hash");
        e.downloads.insert(
            "linux".into(),
            Download {
                url: "https://example.com/x".into(),
                sha256: "nothex".into(),
                size_mb: None,
                entrypoint: None,
                runtime: None,
            },
        );
        assert!(validate(&e, "bad-hash.json")
            .iter()
            .any(|p| p.contains("64 hex")));
    }

    #[test]
    fn archives_require_an_entrypoint() {
        let mut e = minimal("no-entrypoint");
        e.downloads.insert(
            "linux".into(),
            Download {
                url: "https://example.com/game-linux.tar.gz".into(),
                sha256: "a".repeat(64),
                size_mb: None,
                entrypoint: None,
                runtime: None,
            },
        );
        assert!(validate(&e, "no-entrypoint.json")
            .iter()
            .any(|p| p.contains("entrypoint required")));

        let mut with_entrypoint = e.clone();
        with_entrypoint
            .downloads
            .get_mut("linux")
            .unwrap()
            .entrypoint = Some("game-linux/game".into());
        assert!(!validate(&with_entrypoint, "no-entrypoint.json")
            .iter()
            .any(|p| p.contains("entrypoint")));

        // A bare binary (no archive extension) needs no entrypoint.
        let mut bare = minimal("bare-binary");
        bare.downloads.insert(
            "linux".into(),
            Download {
                url: "https://example.com/game-linux".into(),
                sha256: "a".repeat(64),
                size_mb: None,
                entrypoint: None,
                runtime: None,
            },
        );
        assert!(!validate(&bare, "bare-binary.json")
            .iter()
            .any(|p| p.contains("entrypoint")));

        // A path trying to escape the archive root is rejected outright.
        let mut escaping = with_entrypoint.clone();
        escaping.downloads.get_mut("linux").unwrap().entrypoint = Some("../../etc/passwd".into());
        assert!(validate(&escaping, "no-entrypoint.json")
            .iter()
            .any(|p| p.contains("relative path")));
    }
}
