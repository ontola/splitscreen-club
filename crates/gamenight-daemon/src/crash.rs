//! Crash reports from the desktop host.
//!
//! The daemon only writes a small file when it panics; the launcher, which
//! outlives it, sends the files to the cloud's `/v1/reports` (which redacts
//! them again and copies them to GlitchTip). A crash that runs no Rust code, such
//! as an abort or an access violation, is recorded by the launcher from the
//! exit status. A report that cannot be sent waits for the next start.
//!
//! A report holds what failed, where in the code, the host version and the
//! platform. Never the logs: games write there too.
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::Mutex,
    time::Duration,
};

/// Where the launcher tells the daemon to leave its reports.
pub const DIR_ENV: &str = "GAMENIGHT_CRASH_DIR";
/// The release the launcher started. The crates themselves stay at 0.1.0.
pub const VERSION_ENV: &str = "GAMENIGHT_HOST_VERSION";
/// Different panics reported by one daemon process.
const PER_PROCESS: usize = 5;
/// Reports kept for later while the PC is offline.
const KEPT: usize = 20;

/// The folder for reports, or `None` when this host sends none: offline, a
/// development build, or CI. `GAMENIGHT_CRASH_REPORTS` = `0` or `1` overrides.
pub fn directory(local: &Path) -> Option<PathBuf> {
    let on = match std::env::var("GAMENIGHT_CRASH_REPORTS").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => !cfg!(debug_assertions) && std::env::var_os("CI").is_none(),
    };
    (on && gamenight_local_web::cloud_origin().is_some()).then(|| local.join("crashes"))
}

/// The version of the installed release this process belongs to.
pub fn host_version() -> String {
    std::env::var(VERSION_ENV)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into())
}

/// Record panics of this process, on top of printing them as usual.
pub fn install_panic_hook() {
    let Some(dir) = std::env::var_os(DIR_ENV).map(PathBuf::from) else {
        return;
    };
    let version = host_version();
    let previous = std::panic::take_hook();
    let seen = Mutex::new(Vec::<String>::new());
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let place = info.location().map_or_else(
            || "unknown place".into(),
            |l| format!("{}:{}:{}", source(l.file()), l.line(), l.column()),
        );
        // A panic that keeps coming back is one report. Never wait here: the
        // lock can be held by another thread that is panicking too.
        let Ok(mut seen) = seen.try_lock() else {
            return;
        };
        if seen.len() >= PER_PROCESS || seen.contains(&place) {
            return;
        }
        seen.push(place.clone());
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".into());
        let _ = write(
            &dir,
            &version,
            &format!("Host panicked at {place}: {}", without_content(&message)),
            Some(&stack(
                &std::backtrace::Backtrace::force_capture().to_string(),
            )),
        );
    }));
}

/// Record that the daemon ended badly, unless it ended by a panic, which left
/// its own report. An earlier panic that the daemon survived does not count.
/// `errors` is the daemon's stderr.
pub fn record_exit(dir: &Path, version: &str, status: ExitStatus, errors: &Path) {
    // 101 is how Rust exits after a panic in `main`.
    let panicked = status.code() == Some(101) && !pending(dir).is_empty();
    if asked_to_stop(status) || panicked {
        return;
    }
    let mut text = format!("Host stopped unexpectedly ({})", describe(status));
    if let Some(reason) = fs::read(errors)
        .ok()
        .and_then(|log| abort_reason(&String::from_utf8_lossy(&log)))
    {
        text = format!("{text}: {reason}");
    }
    let _ = write(dir, version, &text, None);
}

/// Send the waiting reports; how many arrived. Gives up after `limit`, and
/// keeps what the cloud could not take now.
pub fn send(dir: &Path, limit: Duration) -> usize {
    let reports = pending(dir);
    let Some(origin) = gamenight_local_web::cloud_origin().filter(|_| !reports.is_empty()) else {
        return 0;
    };
    send_to(&origin, &reports, limit)
}

fn send_to(origin: &str, reports: &[PathBuf], limit: Duration) -> usize {
    gamenight_local_web::install_tls_provider();
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 0;
    };
    let mut sent = 0;
    let _ = runtime.block_on(async {
        tokio::time::timeout(limit, async {
            let Ok(http) = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
            else {
                return;
            };
            for path in reports {
                let Ok(body) = fs::read(path) else { continue };
                let answer = http
                    .post(format!("{origin}/v1/reports"))
                    .header("content-type", "application/json")
                    .body(body)
                    .send()
                    .await;
                match answer.map(|a| a.status()) {
                    Ok(status) if status.is_success() => {
                        sent += 1;
                        let _ = fs::remove_file(path);
                    }
                    // Refused for what it is: sending it again will not help.
                    Ok(status) if matches!(status.as_u16(), 400 | 413 | 422) => {
                        let _ = fs::remove_file(path);
                    }
                    // Offline or too busy: the next start tries again.
                    _ => return,
                }
            }
        })
        .await
    });
    sent
}

/// Waiting reports, oldest first; the oldest beyond [`KEPT`] are dropped.
fn pending(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .collect();
    files.sort();
    let extra = files.len().saturating_sub(KEPT);
    for (_, path) in files.drain(..extra) {
        let _ = fs::remove_file(path);
    }
    files.into_iter().map(|(_, path)| path).collect()
}

fn write(dir: &Path, version: &str, text: &str, stack: Option<&str>) -> std::io::Result<()> {
    let id = uuid::Uuid::new_v4();
    let mut report: Value = json!({
        "id": id,
        "kind": "error",
        "text": clean(text, 2000),
        "context": {
            "app_version": version,
            "platform": std::env::consts::OS,
            "screen": "host",
        },
    });
    if let Some(stack) = stack.filter(|s| !s.is_empty()) {
        report["stack"] = clean(stack, 10_000).into();
    }
    fs::create_dir_all(dir)?;
    // Renamed into place, so a half-written report is never sent.
    let part = dir.join(format!("{id}.part"));
    fs::write(&part, serde_json::to_vec(&report)?)?;
    fs::rename(part, dir.join(format!("{id}.json")))
}

/// No home folder (it holds the user's name) and nothing the cloud refuses.
fn clean(text: &str, max: usize) -> String {
    let mut text = text.to_owned();
    for home in ["USERPROFILE", "HOME"] {
        if let Some(home) = std::env::var(home).ok().filter(|h| h.len() > 3) {
            text = text.replace(&home, "~");
            // As `{:?}` prints a Windows path.
            text = text.replace(&home.replace('\\', "\\\\"), "~");
        }
    }
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(max)
        .collect()
}

/// Rust quotes the string itself when slicing it fails; that can be a name.
fn without_content(message: &str) -> &str {
    if !message.contains("byte index") {
        return message;
    }
    let end = [message.find("; it is inside"), message.find(" of `")];
    &message[..end.into_iter().flatten().min().unwrap_or(message.len())]
}

/// `/build/x/crates/gamenight-store/src/lib.rs` as `gamenight-store src/lib.rs`:
/// the same on every build machine, and short enough that the cloud does not
/// take it for a token.
fn source(file: &str) -> String {
    let file = file.replace('\\', "/");
    match file.rfind("/src/") {
        Some(at) => {
            let package = file[..at].rsplit('/').next().unwrap_or_default();
            format!("{package} {}", &file[at + 1..])
        }
        None => file,
    }
}

/// A printed backtrace with short source paths and no unknown frames.
fn stack(backtrace: &str) -> String {
    let mut lines = Vec::new();
    for line in backtrace.lines() {
        if line.ends_with("<unknown>") {
            continue;
        }
        match line.trim_start().strip_prefix("at ") {
            Some(file) => lines.push(format!("      at {}", source(file))),
            // The cloud takes what follows a `#` for part of a web address.
            None => lines.push(line.replace("{closure#", "{closure ")),
        }
    }
    lines.join("\n")
}

/// Why Rust gave up without a panic, as it prints it itself. Only these known
/// lines: games share this log.
fn abort_reason(log: &str) -> Option<String> {
    log.lines()
        .rev()
        .map(str::trim)
        .find(|line| {
            (line.starts_with("memory allocation of ") && line.ends_with(" failed"))
                || line.starts_with("fatal runtime error: ")
        })
        .map(str::to_owned)
}

/// Ended from outside, such as logging out or Ctrl+C: not a crash.
fn asked_to_stop(status: ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        matches!(
            status.signal(),
            Some(libc::SIGTERM | libc::SIGINT | libc::SIGHUP)
        )
    }
    #[cfg(windows)]
    {
        // DBG_TERMINATE_PROCESS and STATUS_CONTROL_C_EXIT.
        matches!(status.code(), Some(code) if matches!(code as u32, 0x4001_0004 | 0xC000_013A))
    }
}

fn describe(status: ExitStatus) -> String {
    #[cfg(windows)]
    if let Some(code) = status.code().filter(|code| *code < 0) {
        let code = code as u32;
        let name = match code {
            0xC000_0005 => ", access violation",
            0xC000_00FD => ", stack overflow",
            0xC000_0409 => ", abort",
            _ => "",
        };
        return format!("{code:#X}{name}");
    }
    status.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn folder() -> PathBuf {
        std::env::temp_dir().join(format!("gamenight-crash-{}", uuid::Uuid::new_v4()))
    }
    fn read(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    /// The process that the test below starts, with a crash folder set.
    #[test]
    fn crashing_child() {
        if std::env::var_os("GAMENIGHT_TEST_CRASH").is_none() {
            return;
        }
        install_panic_hook();
        for _ in 0..3 {
            let _ = std::thread::spawn(|| panic!("the store is gone")).join();
        }
    }

    #[test]
    fn a_panic_leaves_one_report_the_cloud_accepts() {
        let dir = folder();
        let done = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash::tests::crashing_child", "--nocapture"])
            .env("GAMENIGHT_TEST_CRASH", "1")
            .env(DIR_ENV, &dir)
            .env(VERSION_ENV, "0.2.700")
            .output()
            .unwrap();
        assert!(done.status.success());
        // It is still printed, and the same panic is reported once.
        assert!(String::from_utf8_lossy(&done.stderr).contains("the store is gone"));
        let files = pending(&dir);
        assert_eq!(files.len(), 1);
        let report = read(&files[0]);
        let text = report["text"].as_str().unwrap();
        assert!(
            text.starts_with("Host panicked at ")
                && text.contains("src/crash.rs:")
                && text.ends_with(": the store is gone"),
            "{text}"
        );
        assert_eq!(report["kind"], "error");
        assert_eq!(report["context"]["screen"], "host");
        assert_eq!(report["context"]["app_version"], "0.2.700");
        assert_eq!(report["context"].as_object().unwrap().len(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_abort_is_reported_from_outside_and_a_logout_is_not() {
        use std::os::unix::process::ExitStatusExt;
        let dir = folder();
        fs::create_dir_all(&dir).unwrap();
        let errors = dir.join("daemon-errors.log");
        fs::write(
            &errors,
            "player Anna joined\nmemory allocation of 268583126 bytes failed\nbye Anna\n",
        )
        .unwrap();
        record_exit(
            &dir,
            "0.2.700",
            ExitStatus::from_raw(libc::SIGTERM),
            &errors,
        );
        assert!(pending(&dir).is_empty());
        record_exit(
            &dir,
            "0.2.700",
            ExitStatus::from_raw(libc::SIGABRT),
            &errors,
        );
        // The panic that ended the host already left a report.
        record_exit(&dir, "0.2.700", ExitStatus::from_raw(101 << 8), &errors);
        let files = pending(&dir);
        assert_eq!(files.len(), 1);
        let text = read(&files[0])["text"].as_str().unwrap().to_owned();
        assert!(text.starts_with("Host stopped unexpectedly (signal: 6"));
        assert!(text.ends_with(": memory allocation of 268583126 bytes failed"));
        assert!(!text.contains("Anna"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reports_carry_no_names_or_build_paths() {
        assert_eq!(
            without_content(
                "byte index 5 is not a char boundary; it is inside 'ë' (bytes 4..6) of `Joëlle`"
            ),
            "byte index 5 is not a char boundary"
        );
        assert_eq!(
            without_content("byte index 9 is out of bounds of `Anna`"),
            "byte index 9 is out of bounds"
        );
        assert_eq!(
            without_content("called `Option::unwrap()` on a `None` value"),
            "called `Option::unwrap()` on a `None` value"
        );
        assert_eq!(
            source(r"C:\a\club\crates\gamenight-store\src\lib.rs"),
            "gamenight-store src/lib.rs"
        );
        assert_eq!(
            stack(
                "   0: host::run::{closure#0}\n             at /b/tokio-1.40/src/task.rs:3:1\n   1: <unknown>"
            ),
            "   0: host::run::{closure 0}\n      at tokio-1.40 src/task.rs:3:1"
        );
    }

    fn answer(status: &'static str) -> String {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let _ = stream.read(&mut [0; 65536]);
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
        });
        origin
    }

    #[test]
    fn a_report_waits_until_the_cloud_takes_it() {
        let dir = folder();
        write(&dir, "0.2.700", "Host panicked", None).unwrap();
        let limit = Duration::from_secs(5);
        let busy = answer("503 Service Unavailable");
        assert_eq!(send_to(&busy, &pending(&dir), limit), 0);
        assert_eq!(pending(&dir).len(), 1);
        let up = answer("200 OK");
        assert_eq!(send_to(&up, &pending(&dir), limit), 1);
        assert!(pending(&dir).is_empty());
        write(&dir, "0.2.700", "Host panicked", None).unwrap();
        let refused = answer("400 Bad Request");
        assert_eq!(send_to(&refused, &pending(&dir), limit), 0);
        assert!(pending(&dir).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    /// By hand, against a cloud you run yourself: send the reports in
    /// `GAMENIGHT_CRASH_DIR` to `GAMENIGHT_TEST_CLOUD`.
    #[test]
    #[ignore = "needs a running cloud"]
    fn send_to_a_running_cloud() {
        let dir = PathBuf::from(std::env::var_os(DIR_ENV).unwrap());
        let origin = std::env::var("GAMENIGHT_TEST_CLOUD").unwrap();
        let waiting = pending(&dir);
        assert!(!waiting.is_empty());
        assert_eq!(
            send_to(&origin, &waiting, Duration::from_secs(10)),
            waiting.len()
        );
    }
}
