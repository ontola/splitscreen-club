//! The beat of the music playing on this computer.
//!
//! No music service tells anyone where the beat falls: Spotify's audio
//! analysis is closed to new apps and its terms rule out games. So
//! [`Listener`] hears it. On Windows it records what the computer plays,
//! without the host and the games it started ([`capture`]), and [`Tracker`]
//! finds the tempo and the phase. Sound is analysed in memory and never kept
//! or sent. The host passes the result on as `music_beat` (docs/protocol.md).
//!
//! `GAMENIGHT_BEAT=120` is a metronome at that tempo instead (a Mac, a
//! computer without music, tests); `GAMENIGHT_BEAT=off` hears nothing.
pub mod capture;
pub mod tracker;
pub use tracker::Tracker;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Music with a steady beat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beat {
    pub bpm: f64,
    /// When one of its beats falls, in seconds on the listener's clock.
    pub at: f64,
}

impl Beat {
    /// Seconds from one beat to the next.
    pub fn period(&self) -> f64 {
        60.0 / self.bpm
    }
    /// Beats since the one at `at`, whole on a beat.
    pub fn beats(&self, now: f64) -> f64 {
        (now - self.at) / self.period()
    }
}

/// A beat as other programs hear about it, on the clock they all share.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Told {
    pub bpm: f64,
    /// Unix time in milliseconds at which a recent beat fell.
    pub at_ms: f64,
    /// Which beat that was, counted on through corrections and new songs.
    pub count: u64,
}

/// Turns what is heard into as few messages as keep everyone on the beat.
#[derive(Default)]
pub struct Teller {
    last: Option<Told>,
    /// Whether `last` is what others go by now, not only the count so far.
    playing: bool,
}

impl Teller {
    /// `heard`: tempo and the Unix milliseconds of a recent beat. Some when
    /// there is news to tell: another tempo, the same one more than a few
    /// milliseconds off, a beat found (Some) or lost (None).
    pub fn hear(&mut self, heard: Option<(f64, f64)>) -> Option<Option<Told>> {
        let Some((bpm, at_ms)) = heard else {
            return std::mem::take(&mut self.playing).then_some(None);
        };
        let count = match self.last {
            Some(last) => {
                let beats = (at_ms - last.at_ms) * last.bpm / 60_000.0;
                let off = (beats - beats.round()).abs() * 60_000.0 / last.bpm;
                if self.playing && (last.bpm - bpm).abs() <= 0.05 && off <= 4.0 {
                    return None;
                }
                last.count + beats.round().max(0.0) as u64
            }
            None => 0,
        };
        let told = Told { bpm, at_ms, count };
        self.last = Some(told);
        self.playing = true;
        Some(Some(told))
    }
}

/// Listens on a thread of its own until dropped.
pub struct Listener {
    start: Instant,
    heard: Arc<Mutex<Heard>>,
    stop: Arc<AtomicBool>,
    metronome: Option<f64>,
}

#[derive(Default)]
struct Heard {
    beat: Option<Beat>,
    lost: &'static str,
    error: Option<String>,
}

impl Listener {
    /// None where this computer's sound cannot be heard, or when it is off.
    pub fn from_env() -> Option<Listener> {
        let set = std::env::var("GAMENIGHT_BEAT").unwrap_or_default();
        let metronome = set
            .parse::<f64>()
            .ok()
            .filter(|b| (30.0..=300.0).contains(b));
        match metronome {
            Some(bpm) => Some(Listener::metronome(bpm)),
            None if set == "off" || !cfg!(windows) => None,
            None => Some(Listener::start()),
        }
    }

    fn silent(metronome: Option<f64>) -> Listener {
        Listener {
            start: Instant::now(),
            heard: Default::default(),
            stop: Default::default(),
            metronome,
        }
    }

    /// A steady beat of its own.
    pub fn metronome(bpm: f64) -> Listener {
        Listener::silent(Some(bpm))
    }

    /// Hear what the computer plays.
    pub fn start() -> Listener {
        let l = Listener::silent(None);
        let (start, heard, stop) = (l.start, l.heard.clone(), l.stop.clone());
        let run = move || {
            let mut tracker = Tracker::new(capture::RATE as f64);
            let ended = capture::run(&stop, |mono| {
                tracker.push(start.elapsed().as_secs_f64(), mono);
                let mut h = heard.lock().unwrap();
                (h.beat, h.lost) = (tracker.beat(), tracker.lost());
            });
            let mut h = heard.lock().unwrap();
            h.beat = None;
            h.lost = "not listening";
            h.error = ended.err();
        };
        if let Err(e) = std::thread::Builder::new().name("beat".into()).spawn(run) {
            l.heard.lock().unwrap().error = Some(e.to_string());
        }
        l
    }

    /// Seconds on this listener's clock.
    pub fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// The beat of what plays now; None in silence or without a steady beat.
    pub fn beat(&self) -> Option<Beat> {
        if let Some(bpm) = self.metronome {
            return Some(Beat { bpm, at: 0.0 });
        }
        self.heard.lock().unwrap().beat
    }

    /// [`Self::beat`] on the clock every program here shares: the tempo and
    /// the Unix time in milliseconds of its last beat.
    pub fn unix_beat(&self) -> Option<(f64, f64)> {
        let beat = self.beat()?;
        let ago = beat.beats(self.now()).rem_euclid(1.0) * beat.period();
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Some((beat.bpm, (unix.as_secs_f64() - ago) * 1000.0))
    }

    /// Why there is no beat now, for a log.
    pub fn lost(&self) -> &'static str {
        self.heard.lock().unwrap().lost
    }

    /// Why nothing can be heard, once.
    pub fn take_error(&self) -> Option<String> {
        self.heard.lock().unwrap().error.take()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steady_beat_is_told_once() {
        let l = Listener::metronome(120.0);
        let mut t = Teller::default();
        assert!(matches!(t.hear(l.unix_beat()), Some(Some(_))));
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(97));
            assert_eq!(t.hear(l.unix_beat()), None);
        }
    }

    #[test]
    fn the_count_goes_on_through_corrections_silence_and_songs() {
        let mut t = Teller::default();
        assert_eq!(t.hear(None), None, "nothing to say yet");
        let count = |n: Option<Option<Told>>| n.unwrap().unwrap().count;
        assert_eq!(count(t.hear(Some((120.0, 1000.0)))), 0);
        assert_eq!(t.hear(Some((120.0, 5003.0))), None, "3 ms is no news");
        // Ten beats on and 20 ms late: still beat ten.
        assert_eq!(count(t.hear(Some((120.0, 6020.0)))), 10);
        assert_eq!(t.hear(None), Some(None));
        assert_eq!(t.hear(None), None);
        assert!(count(t.hear(Some((90.0, 9020.0)))) == 16);
        // The computer's clock was set back: the count waits, never returns.
        assert_eq!(count(t.hear(Some((90.0, 100.0)))), 16);
    }
}
