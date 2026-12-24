//! What this computer's music sounds like to the host, twice a second.
//!   cargo run --release -p gamenight-beat --example listen              30 s
//!   cargo run --release -p gamenight-beat --example listen -- child     Windows: are sounds of programs we start left out?
//!   ffmpeg -i song.mp3 -f f32le -ac 1 -ar 48000 - | cargo run --release -p gamenight-beat --example listen -- -
use gamenight_beat::{Beat, Listener, Tracker, capture};
use std::io::Read;
use std::time::Duration;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("-") => song(),
        Some("child") => child(),
        _ => {
            let listener = Listener::start();
            for _ in 0..60 {
                std::thread::sleep(Duration::from_millis(500));
                if let Some(e) = listener.take_error() {
                    println!("{e}");
                    std::process::exit(1);
                }
                show(listener.now(), listener.beat());
            }
        }
    }
}

fn song() {
    let mut bytes = vec![];
    std::io::stdin()
        .read_to_end(&mut bytes)
        .expect("samples on stdin");
    let samples: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let mut tracker = Tracker::new(capture::RATE as f64);
    let mut t = 0.0;
    for (i, chunk) in samples.chunks(480).enumerate() {
        t += chunk.len() as f64 / capture::RATE as f64;
        tracker.push(t, chunk);
        if i % 50 == 49 {
            show(t, tracker.beat());
        }
    }
}

/// Listens, then starts a program that plays a Windows sound, as the host
/// starts a game. It must stay unheard. Pause the music first.
fn child() {
    let stop = std::sync::atomic::AtomicBool::new(false);
    let loudest = std::sync::Mutex::new(0f32);
    std::thread::scope(|s| {
        s.spawn(|| {
            let ended = capture::run(&stop, |mono| {
                let mut l = loudest.lock().unwrap();
                *l = mono.iter().fold(*l, |a, b| a.max(b.abs()));
            });
            if let Err(e) = ended {
                println!("{e}");
            }
        });
        std::thread::sleep(Duration::from_secs(2));
        println!(
            "before: {:.4}",
            std::mem::take(&mut *loudest.lock().unwrap())
        );
        let play =
            r"(New-Object Media.SoundPlayer 'C:\Windows\Media\Windows Notify.wav').PlaySync()";
        let ran = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", play])
            .status();
        println!(
            "a program we started played a sound ({ran:?}): heard {:.4}, must be 0",
            loudest.lock().unwrap()
        );
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
}

fn show(now: f64, beat: Option<Beat>) {
    match beat {
        Some(b) => println!(
            "{now:7.2} s  {:6.2} bpm  next beat at {:.3}",
            b.bpm,
            now + (1.0 - b.beats(now).rem_euclid(1.0)) * b.period()
        ),
        None => println!("{now:7.2} s  no beat"),
    }
}
