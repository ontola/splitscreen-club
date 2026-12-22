//! How loud the games and the lobby are next to the host's music (the
//! jukebox crossfade: 100 is both in full, 0 is music only).
//!
//! The games know nothing about it: Windows keeps a volume per process (the
//! sliders in its mixer), and this sets it for every process the host
//! started. Only while music plays: when it stops, the games come back in
//! full, so an old crossfade never leaves a silent evening behind.
use std::path::PathBuf;
use std::sync::mpsc;

/// This host can set it (macOS has no volume per process).
pub const SUPPORTED: bool = cfg!(windows);

/// Volume moves this much per [`TICK`]: a full fade takes a second.
#[cfg_attr(not(windows), allow(dead_code))]
const STEP: u8 = 5;
#[cfg_attr(not(windows), allow(dead_code))]
const TICK: std::time::Duration = std::time::Duration::from_millis(50);
/// Players report a moment of silence between two tracks: not a stop.
#[cfg_attr(not(windows), allow(dead_code))]
const TRACK_GAP: std::time::Duration = std::time::Duration::from_secs(4);

pub struct GameVolume {
    file: PathBuf,
    told: (u8, bool),
    to: Option<mpsc::Sender<(u8, bool)>>,
}

impl GameVolume {
    /// Follow the volume saved in `file`; also returns it.
    pub fn open(file: PathBuf) -> (Self, u8) {
        let saved = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| text.trim().parse::<u8>().ok())
            .map(|v| v.min(100));
        #[cfg(windows)]
        let to = {
            let (to, from) = mpsc::channel();
            std::thread::Builder::new()
                .name("game-volume".into())
                .spawn(move || windows::run(from, saved.is_some()))
                .ok()
                .map(|_| to)
        };
        #[cfg(not(windows))]
        let to = None;
        let volume = saved.unwrap_or(100);
        (
            Self {
                file,
                told: (100, false),
                to,
            },
            volume,
        )
    }

    pub fn save(&self, volume: u8) {
        if let Err(error) = std::fs::write(&self.file, volume.to_string()) {
            tracing::warn!(%error, "could not remember the game volume");
        }
    }

    /// The party's volume and whether music plays, after every change.
    pub fn follow(&mut self, volume: u8, music: bool) {
        if self.told == (volume, music) {
            return;
        }
        self.told = (volume, music);
        if let Some(to) = &self.to {
            let _ = to.send(self.told);
        }
    }
}

/// One step of the fade from `now` to `target`.
#[cfg_attr(not(windows), allow(dead_code))]
fn step(now: u8, target: u8) -> u8 {
    if now < target {
        now.saturating_add(STEP).min(target)
    } else {
        now.saturating_sub(STEP).max(target)
    }
}

/// A percentage as an amplitude: halfway sounds about half as loud.
#[cfg_attr(not(windows), allow(dead_code))]
fn gain(volume: u8) -> f32 {
    (f32::from(volume) / 100.0).powi(2)
}

#[cfg(windows)]
mod windows {
    use super::{gain, step, TICK, TRACK_GAP};
    use std::collections::HashMap;
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    /// `used`: the crossfade was used before, so Windows may still hold a
    /// lower volume for a game. Until the first use nothing is touched, and
    /// what the host set in the Windows mixer stands.
    pub fn run(from: Receiver<(u8, bool)>, mut used: bool) {
        unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return;
            }
        }
        let (mut volume, mut music) = (100u8, false);
        let mut now = 100u8;
        let mut stopped: Option<Instant> = None;
        // Per audio session: ours or not, and the volume it was given.
        let mut known: HashMap<String, Option<u8>> = HashMap::new();
        loop {
            let target = if music || stopped.is_some_and(|at| at.elapsed() < TRACK_GAP) {
                volume
            } else {
                100
            };
            used |= target != 100;
            // A new game's session shows up within a quarter of a second.
            let wait = if !used {
                Duration::from_secs(3600)
            } else if now != target {
                TICK
            } else {
                Duration::from_millis(250)
            };
            match from.recv_timeout(wait) {
                Ok((v, playing)) => {
                    if music && !playing {
                        stopped = Some(Instant::now());
                    }
                    (volume, music) = (v, playing);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if !used {
                continue;
            }
            now = step(now, target);
            if let Err(error) = apply(now, &mut known) {
                tracing::debug!(%error, "could not set the game volume");
            }
        }
    }

    fn apply(volume: u8, known: &mut HashMap<String, Option<u8>>) -> windows::core::Result<()> {
        let mut seen = HashMap::new();
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let devices = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..devices.GetCount()? {
                let Ok(manager) = devices
                    .Item(i)
                    .and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                else {
                    continue;
                };
                let sessions = manager.GetSessionEnumerator()?;
                for k in 0..sessions.GetCount()? {
                    let Ok(session) = sessions
                        .GetSession(k)
                        .and_then(|s| s.cast::<IAudioSessionControl2>())
                    else {
                        continue;
                    };
                    let Ok(name) = session.GetSessionInstanceIdentifier() else {
                        continue;
                    };
                    let id = name.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(name.0 as *const _));
                    let mut state = match known.get(&id) {
                        Some(state) => *state,
                        // 101: ours, not set yet.
                        None => session
                            .GetProcessId()
                            .is_ok_and(|pid| {
                                pid != 0
                                    && crate::process_ancestry(pid).contains(&std::process::id())
                            })
                            .then_some(101),
                    };
                    if state.is_some_and(|given| given != volume) {
                        let set = session
                            .cast::<ISimpleAudioVolume>()
                            .and_then(|v| v.SetMasterVolume(gain(volume), std::ptr::null()));
                        if set.is_ok() {
                            state = Some(volume);
                        }
                    }
                    seen.insert(id, state);
                }
            }
        }
        *known = seen;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fades_in_steps_and_stops_at_the_target() {
        assert_eq!(super::step(100, 0), 95);
        assert_eq!(super::step(3, 0), 0);
        assert_eq!(super::step(98, 100), 100);
        assert_eq!(super::step(40, 40), 40);
        assert_eq!((super::gain(100), super::gain(0)), (1.0, 0.0));
    }

    #[test]
    fn the_volume_is_remembered() {
        let file = std::env::temp_dir().join(format!("game-volume-{}", uuid::Uuid::new_v4()));
        let (volume, saved) = super::GameVolume::open(file.clone());
        assert_eq!(saved, 100);
        volume.save(35);
        assert_eq!(super::GameVolume::open(file.clone()).1, 35);
        let _ = std::fs::remove_file(file);
    }
}
