//! On macOS and Linux nothing ties the host's processes together: a launcher
//! killed (or quit by an Apple event) left the daemon, the Game Room and a
//! warm game running. The launcher starts the daemon as the leader of its own
//! process group, which every lobby and game joins. When the launcher goes
//! away, the daemon is asked to stop, or the lobby closes, the daemon stops
//! that whole group. The launcher is no NSApplication on purpose: once it
//! checked in with AppKit, macOS gave it the launch activation and the Game
//! Room could not take fullscreen as the active app (a 120 px strip stayed).
//! (Windows uses the launcher's kill-on-close job instead.)

#[cfg(unix)]
pub fn stop_with_launcher() {
    use tokio::signal::unix::{signal, SignalKind};
    let parent = unsafe { libc::getppid() };
    tokio::spawn(async move {
        let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
            signal(SignalKind::hangup()),
        ) else {
            tracing::warn!("cannot watch stop signals; games may outlive the host");
            return;
        };
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
        let why = loop {
            tokio::select! {
                _ = term.recv() => break "SIGTERM",
                _ = int.recv() => break "SIGINT",
                _ = hup.recv() => break "SIGHUP",
                _ = tick.tick() => if launcher_gone(parent, unsafe { libc::getppid() }) { break "the launcher is gone" },
            }
        };
        tracing::warn!(why, "stopping the host, its lobby and its games");
        stop_group();
    });
}

/// Reparented (to launchd or init): the process that started us exited.
#[cfg(unix)]
fn launcher_gone(parent: i32, now: i32) -> bool {
    parent > 1 && now != parent
}

#[cfg(unix)]
fn stop_group() -> ! {
    unsafe {
        if libc::getpgrp() == libc::getpid() {
            // Ask everyone (us included, so ignore it here) to stop, give
            // games a moment to save, then end whatever is left.
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
            libc::killpg(0, libc::SIGTERM);
            std::thread::sleep(std::time::Duration::from_millis(1500));
            libc::killpg(0, libc::SIGKILL);
        }
    }
    std::process::exit(0)
}

/// Ask the rest of the process group (lobby, warm games) to stop; this
/// process exits by itself right after.
#[cfg(unix)]
pub fn end_children() {
    unsafe {
        if libc::getpgrp() == libc::getpid() {
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
            libc::killpg(0, libc::SIGTERM);
        }
    }
}

/// Ended by a kill signal from outside (Force Quit sends SIGKILL, `kill`
/// SIGTERM), which a crash (SIGSEGV, SIGABRT, an exit code) never is.
#[cfg(unix)]
pub fn stopped_by_someone(status: &std::process::ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    matches!(status.signal(), Some(libc::SIGKILL | libc::SIGTERM))
}

#[cfg(windows)]
pub fn stopped_by_someone(_: &std::process::ExitStatus) -> bool {
    false
}

#[cfg(windows)]
pub fn stop_with_launcher() {}

#[cfg(windows)]
pub fn end_children() {}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn launcher_gone_only_after_reparenting() {
        assert!(!super::launcher_gone(4242, 4242));
        assert!(super::launcher_gone(4242, 1));
        assert!(super::launcher_gone(4242, 777)); // a subreaper took us
        assert!(!super::launcher_gone(1, 1)); // started by launchd itself
    }

    #[test]
    fn force_quit_is_a_person_but_a_crash_is_not() {
        use std::os::unix::process::ExitStatusExt;
        let signalled = |signal| std::process::ExitStatus::from_raw(signal);
        assert!(super::stopped_by_someone(&signalled(libc::SIGKILL)));
        assert!(super::stopped_by_someone(&signalled(libc::SIGTERM)));
        assert!(!super::stopped_by_someone(&signalled(libc::SIGSEGV)));
        assert!(!super::stopped_by_someone(
            &std::process::ExitStatus::from_raw(1 << 8)
        ));
    }
}
