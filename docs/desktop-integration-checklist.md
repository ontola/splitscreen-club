# Desktop integration checklist

These requirements come from physical-controller testing of the Windows lobby and
LÖVE games. Reuse the existing integration code instead of inventing another lifecycle.

## Pause and return to the lobby

The host owns start, pause, resume and dispose. Window focus is not a lifecycle
command: never send request_start or resume because a window regained focus.
SDL focus events can arrive during a handoff and immediately undo it.

Back/Select sends one overlay request only from a running game. On every start or
resume, reset the Back gate. Require release and at least one second before another
switch. Holding the button and replayed events after focus changes must not switch twice.
Keep polling host messages while paused, but stop simulation, timers and audio.

Reference: `love-party/shared/back_gate.lua`, `shared/lifecycle.lua` and `main.lua` in [the game-source repository](https://github.com/ontola/gamenight-games/tree/main/love-party).
Regression cases: open lobby, hold Back, release, resume, hold again; repeat both
ways with a short tap and a long press. Focus changes alone must do nothing.

## Player/controller identity

Bind physical input to the host-provided seat/controller mapping, not roster array
position or player name. Each controller has at most one owner; rebinding removes
the old mapping in both directions. Missing assignments must not fall back to a pad
already owned by somebody else. Controller enumeration order across SDL and other
input libraries is not guaranteed to identify the same physical device; test it on hardware.

Test reversed join order, reconnect, unlink, joining during a game, and moving a
profile between controllers. Names, artwork, skin and clothing colors belong to
player identity; team colors are separate presentation.

## Fullscreen and native pixels

Fullscreen and resolution are separate. Opt into high-DPI rendering before creating
the window. On this Windows setup, a 4K display at 200% scaling produced a 1920x1080
frame until the process opted into per-monitor DPI awareness. Verify the captured
framebuffer dimensions, not just window size. Expected here: 3840x2160.

Use desktop fullscreen and frame the playable court rather than an old UI canvas.
Preserve proportions and visible gameplay bounds. Avoid permanent instructional
chrome during play. Pixel-art avatars intentionally retain their original pixel grid;
geometry and text should render at the display resolution.

## Readiness and verification

Ready must include creation of graphics resources and the first prepared frame,
not merely loaded simulation data. Keep prewarmed games hidden and silent; dispose
and host disconnect must clean up their process.

Run lifecycle/input regressions and a real render preview, then test transitions
with two physical controllers. Compilation or a passing simulation test cannot prove
focus behavior, display resolution, or physical controller identity is correct.
## Profile pickup and render regressions

A flushed websocket write is not host confirmation. Closing immediately after
rename/avatar/skin messages can leave only the rename applied, especially with
48x48 drawings. Keep the connection open until PartyState acknowledges all
three fields, then publish the binding and close. The large-profile claim test
checks a fresh host snapshot immediately after HTTP success and a repeated save.

The lobby follows the same focus rule as games: focus alone must not request a
pause. Windows can transiently reactivate the lobby during a launch.

## Executable status and release gates

See [Game contract verification](game-contract-verification.md) for the per-game, per-platform evidence matrix. This checklist is guidance; it is not a passing certificate. Missing evidence blocks publication.

## Controller relay across window focus

Managed LÖVE games consume host-tagged controller frames. They must not bind
players by SDL enumeration order. The runtime's controller sampler uses
XInput on Windows so sampling continues while the game window owns focus.
Do not substitute WGI based only on foreground tests.

Before changing an input backend, test with physical controllers:

1. Move and jump in the lobby. Start Blast Party while holding the stick.
2. Confirm the same player moves and jumps in the game, then return with Back.
3. Repeat with two controllers, including disconnecting and reconnecting one.
4. Check the relay still sends changing axes and buttons while the lobby is
   unfocused. Regular neutral frames alone are not evidence of working input.

Synthetic relay tests verify routing and identity. They cannot prove that the
Windows hardware API continues sampling in the background.

Windows currently accepts four XInput controllers. DirectInput-only devices
need an XInput compatibility mode or adapter.
