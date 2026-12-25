# Move to the music

People often have their own music on while they play. Splitscreen Club listens
to it on the host, finds the beat and passes it to every running game and to
the lobby. Your game can let characters dance, lamps pulse or attacks fall on
the beat, without looking at any audio itself.

## What you get

- **Tempo** in beats a minute.
- **A count of beats** that runs along with the clock. It goes up by one every
  beat and is whole right on it: at 41.0 beat 41 falls, at 41.5 you are halfway
  to the next one.

The fraction tells you how far into the beat you are, and the whole number
which beat it is, for moves that take turns.

There is often no beat: no music, a breakdown where the drums stop, or a host that cannot hear
it (see [Where it works](#where-it-works)). **Without a beat, play exactly as
you would otherwise.** Never wait for one.

So a dance stops and starts in the middle of a song: it ends within a bar or
two of the drums, and starts again in time when they come back. Ease in and out
of your dance so that this looks natural.

## Read it

Ask every frame. The SDK counts along by itself, so you need no event.

### Warp / Luau

```lua
local function draw()
    local beat = music.beat()
    local bounce = 0
    if beat then
        bounce = (1 - beat.phase) ^ 2 -- 1 on the beat, 0 just before the next
    end
end
```

`music.beat()` returns nil without a beat. Otherwise it has `bpm`, `beats` (the
count), `phase` (the fraction, 0 to 1) and `period` (seconds from one beat to
the next). It needs a `warp` built from the engine of 24 December 2026 or later.

### Godot

```gdscript
func _process(_delta):
    var beats := GameNight.music_beats()  # -1 without a beat
    var bounce := pow(1.0 - fposmod(beats, 1.0), 2.0) if beats >= 0.0 else 0.0
    $Hero.scale.y = 1.0 - 0.1 * bounce
```

`GameNight.music_bpm` is the tempo, 0 without a beat.
`GameNight.music_beat_changed(bpm)` fires when a beat is found, corrected or lost.

### Unity

```csharp
double beats = GameNight.Client.MusicBeats; // -1 without a beat
if (beats >= 0) Bounce((float)(1.0 - beats % 1.0));
```

The client also has `MusicBpm` and the event `MusicBeatChanged`.

### Unreal Engine

`GetMusicBeats()` and `GetMusicBpm()` on the Splitscreen Club subsystem, in C++
and Blueprint: -1 and 0 without a beat. `OnMusicBeatChanged` fires when it changes.

### Bevy and Rust

```rust,ignore
if let Some(beat) = game_night.music_beat() {
    let phase = beat.beats_now().rem_euclid(1.0);
}
```

### C / C++

Keep `ev.beat` when a `GN_MUSIC_BEAT` event arrives, and call
`gn_music_beats(&beat)` every frame: -1 without a beat.

### Any other engine

Say `"music_beat": true` in your `hello`, handle the
[`music_beat`](/docs/protocol#the-beat-of-the-music) message and count along yourself.

## Make it feel right

- **Land on the beat, do not start on it.** A foot, a hammer or a lamp should
  hit at phase 0, so its movement begins before that.
- **Ease in and out.** Blend the movement in over half a second when a beat
  appears and out when it goes, so nobody jumps.
- **Half or double tempo happens.** A 70 BPM song can arrive as 140. Movement
  that looks good at both is safest.
- **The count may jump** when another song starts or a tempo is corrected. Use
  it to decide where things are now, not to count how many beats went by.
- **Keep the game fair.** If you put shots on the beat, scale their damage by
  the time between them so damage a second stays the same. Spellstorm only does
  it for fast attacks; slow ones would feel late.
- **Let players switch it off**, and offer an offset in milliseconds: a TV can
  show the picture later than the speakers play the sound.
- **Mute your own soundtrack** while the host's music plays. In Godot see
  [Yield your soundtrack to host music](/docs/godot#yield-your-soundtrack-to-host-music).
- **Leave it out of a deterministic simulation**, or hand the beat in as an input
  that is recorded and shared like a controller's. Two online couches do not
  hear the same music.

## Try it without music

Start Splitscreen Club with `GAMENIGHT_BEAT=120` to get a steady metronome of
120 beats a minute, on every system. `GAMENIGHT_BEAT=off` turns it off, and so
does `GAMENIGHT_NO_MUSIC=1`.

## Where it works

- **Windows hosts only**, version 10 2004 and later. On macOS, Linux, Android
  and in the browser there is no beat; the metronome works on macOS and Linux.
- Any music app works. The host listens to what the computer plays, without
  the games and the lobby that it started itself. Other programs that make noise, such
  as a video call, are heard too.
- It takes 5 to 7 seconds to find the beat of most songs. Music without steady
  drums may never have one.
- The sound is analysed in memory. It is never stored and never leaves the computer.
