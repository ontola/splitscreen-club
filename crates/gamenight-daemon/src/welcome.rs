//! The desktop launcher's loading screen (`splash.rs`) shows what this small
//! file says while Splitscreen Club starts, and closes when the file goes:
//!
//! ```text
//! 0.42                  the bar, 0..1
//! Compiling shaders…    what is happening
//! 2                     controllers connected
//! 1                     players who pressed A
//! ```
//!
//! The launcher creates it, the daemon rewrites it (its own steps, then the
//! lobby's `lobby_progress`) and removes it at `lobby_ready`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Where the bar stands when the lobby connects. The host itself takes about
/// a second; the lobby's window, scene and shaders are nearly all of the
/// wait (55 s for a new build on the ManCave), so they get nearly all of
/// the bar.
pub(crate) const LOBBY_FROM: f32 = 0.2;
const LOBBY_TO: f32 = 0.98;

/// What the screen shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub bar: f32,
    pub text: String,
    pub pads: usize,
    pub ready: usize,
}

impl Progress {
    /// `None` for a file caught half written: keep what was shown.
    pub fn parse(content: &str) -> Option<Progress> {
        let mut lines = content.lines();
        let bar: f32 = lines.next()?.trim().parse().ok()?;
        let text = lines.next()?.trim().to_owned();
        let mut count = || lines.next().and_then(|n| n.trim().parse().ok());
        let (pads, ready) = (count().unwrap_or(0), count().unwrap_or(0));
        Some(Progress {
            bar: bar.clamp(0.0, 1.0),
            text,
            pads,
            ready,
        })
    }

    fn render(&self) -> String {
        let Progress {
            bar,
            text,
            pads,
            ready,
        } = self;
        format!("{bar:.3}\n{text}\n{pads}\n{ready}\n")
    }
}

/// The file and what it says now.
struct Screen {
    path: PathBuf,
    now: Progress,
}

impl Screen {
    fn open(path: &Path) -> Option<Screen> {
        path.exists().then(|| Screen {
            path: path.to_owned(),
            now: Progress::default(),
        })
    }

    /// Writes a change. False once the window closed by itself (its file is
    /// gone): it never comes back.
    fn change(&mut self, change: impl FnOnce(&mut Progress)) -> bool {
        if !self.path.exists() {
            return false;
        }
        let before = self.now.clone();
        change(&mut self.now);
        if self.now != before {
            // Renamed into place, so the window never reads half a file.
            let temporary = self.path.with_extension("tmp");
            let _ = std::fs::write(&temporary, self.now.render())
                .and_then(|_| std::fs::rename(&temporary, &self.path));
        }
        true
    }
}

enum Window {
    Unopened,
    Up(Screen),
    Gone,
}
static WINDOW: Mutex<Window> = Mutex::new(Window::Unopened);

fn change(change: impl FnOnce(&mut Progress)) {
    let mut window = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(*window, Window::Unopened) {
        *window = std::env::var_os("GAMENIGHT_WELCOME_FILE")
            .and_then(|path| Screen::open(Path::new(&path)))
            .map_or(Window::Gone, Window::Up);
    }
    if let Window::Up(screen) = &mut *window {
        if !screen.change(change) {
            *window = Window::Gone;
        }
    }
}

/// Whether the window may still be up.
pub(crate) fn showing() -> bool {
    !matches!(
        *WINDOW.lock().unwrap_or_else(|e| e.into_inner()),
        Window::Gone
    )
}

/// A step of the host's own start.
pub(crate) fn step(bar: f32, text: &str) {
    change(|p| {
        p.bar = p.bar.max(bar);
        p.text = text.to_owned();
    });
}

/// The lobby's own start (`lobby_progress`), over the rest of the bar.
pub(crate) fn lobby(percent: u8, label: Option<&str>) {
    change(|p| apply_lobby(p, percent, label));
}

fn apply_lobby(p: &mut Progress, percent: u8, label: Option<&str>) {
    let part = f32::from(percent.min(100)) / 100.0;
    p.bar = p.bar.max(LOBBY_FROM + (LOBBY_TO - LOBBY_FROM) * part);
    if let Some(text) = label.map(sentence).filter(|t| !t.is_empty()) {
        p.text = text;
    }
}

/// "compiling shaders" as this screen writes its steps: "Compiling shaders…".
/// One line, whatever the lobby sent.
fn sentence(label: &str) -> String {
    let line: String = label
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(80)
        .collect();
    let line = line.trim();
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let end = if line.ends_with(|c: char| c.is_alphanumeric()) {
        "\u{2026}"
    } else {
        ""
    };
    format!("{}{}{end}", first.to_uppercase(), chars.as_str())
}

/// The controller card: controllers connected and players seated with one.
pub(crate) fn controllers(pads: usize, ready: usize) {
    change(|p| (p.pads, p.ready) = (pads, ready));
}

/// The lobby is on screen (or the host stops): the window goes.
pub(crate) fn done() {
    let mut window = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(path) = std::env::var_os("GAMENIGHT_WELCOME_FILE") {
        let _ = std::fs::remove_file(path);
    }
    *window = Window::Gone;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_reads_what_the_daemon_writes() {
        let p = Progress {
            bar: 0.425,
            text: "Compiling shaders\u{2026}".into(),
            pads: 2,
            ready: 1,
        };
        assert_eq!(Progress::parse(&p.render()), Some(p));
        // The launcher's own first write has no controllers yet.
        let first = Progress::parse("0.1\nStarting").unwrap();
        assert_eq!((first.pads, first.ready), (0, 0));
        assert_eq!(Progress::parse(""), None, "half written: keep the last");
    }

    #[test]
    fn the_lobby_moves_the_bar_forward_only() {
        let mut p = Progress {
            bar: LOBBY_FROM,
            ..Default::default()
        };
        apply_lobby(&mut p, 50, Some("compiling shaders"));
        assert!((p.bar - 0.59).abs() < 1e-3, "{}", p.bar);
        assert_eq!(p.text, "Compiling shaders\u{2026}");
        apply_lobby(&mut p, 40, Some("compiling shaders (12 s)"));
        assert!((p.bar - 0.59).abs() < 1e-3, "never back");
        assert_eq!(p.text, "Compiling shaders (12 s)");
        apply_lobby(&mut p, 255, Some("two\nlines"));
        assert!((p.bar - LOBBY_TO).abs() < 1e-3);
        assert_eq!(p.text, "Two lines\u{2026}");
    }

    #[test]
    fn a_closed_window_never_comes_back() {
        let path =
            std::env::temp_dir().join(format!("gamenight-welcome-{}.flag", std::process::id()));
        std::fs::write(&path, "0.1\nStarting").unwrap();
        let mut screen = Screen::open(&path).unwrap();
        assert!(screen.change(|p| p.pads = 2));
        let shown = Progress::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(shown.pads, 2);
        std::fs::remove_file(&path).unwrap();
        assert!(!screen.change(|p| p.pads = 3));
        assert!(!path.exists());
        assert!(Screen::open(&path).is_none());
    }
}
