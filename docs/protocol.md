# The Splitscreen Club Protocol (v1)

The protocol is the product. Engine plugins are convenience wrappers around
what is written here. Anything that can open a WebSocket and speak JSON can be
a Splitscreen Club game or overlay — Godot, Unity, Bevy, a shell script, a browser.

This document is the formal wire reference. **If you're integrating a game,
start with [Integrating your game](integrating-your-game.md)** — it walks the
lifecycle in build order and links the checks and runnable examples. The
canonical type definitions live in
[`crates/gamenight-protocol`](../crates/gamenight-protocol/src/lib.rs).

The same types, as one machine-readable JSON Schema with every message tag,
field, enum value and protocol constant, are in
[`contract/protocol.schema.json`](../contract/protocol.schema.json). The SDK
bindings are generated from it by `scripts/build-protocol.py`: `GN_MSG_*` in
`sdk/c/gamenight.h`, `protocol.gd` in the Godot addon,
[`sdk/js/protocol.mjs`](../sdk/js/protocol.mjs),
[`sdk/python/gamenight_protocol.py`](../sdk/python/gamenight_protocol.py),
`mobile/lib/protocol.g.dart` and `Protocol.cs` in the Unity package. Use one of them, or the schema, rather than
retyping tag strings.

## Transport

The daemon listens on one port (default `127.0.0.1:7912`) and accepts two
framings of the same protocol. It tells them apart from the first four bytes
a client sends — `GET ` means WebSocket, anything else means plain — so
there is nothing to configure on either side.

| | **WebSocket** | **Plain** |
|---|---|---|
| address | `ws://127.0.0.1:7912` | `tcp://127.0.0.1:7912` |
| framing | one JSON object per text frame | one JSON object per line, `\n`-terminated |
| handshake | HTTP upgrade (`Sec-WebSocket-Key`, SHA-1, base64) | none — send your `hello` |
| use it when | your engine or runtime already has a WebSocket client: browsers, Godot, Rust, Node | your engine doesn't, and you'd rather not vendor one: most C/C++ engines |

Both are first-class and can share one party — a WebSocket overlay and a
plain-socket game see exactly the same messages. The plain form exists
because "anything that can open a socket can be a Splitscreen Club game" has to be
literally true: WebSocket's handshake and masked frame codec are several
hundred lines of ceremony before the first byte of protocol, which is free
in Godot and expensive in a C++ engine with no such dependency. Blank lines
on the plain transport are ignored, so a `\n\n` keepalive is safe.

Common to both:

- Every message carries a `"type"` field (snake_case).
- Receivers **must ignore unknown fields** and should ignore unknown message
  types. That is how the protocol grows without breaking old SDKs.
- `protocol_version` (currently `1`) only bumps on breaking changes. Adding a
  transport is not a breaking change: a v1 WebSocket client keeps working
  untouched.

## Roles

A connection announces itself with its first message, a `hello`:

| role | who | sends | receives |
|---|---|---|---|
| `game` | a game process (via an SDK) | `ready` (mandatory), `finished` + `declare_settings` + `set_setting` (its own) + `declare_companion` + `companion_message` (optional) | session lifecycle commands, `controller_frame`, `setting_changed`, `companion_message`, `companion_presence` |
| `overlay` | party UI / controller surface / LLM (via `gamenight-mcp`) | party commands | `party_state` snapshots |
| `lobby` | selected replacement lobby executable | party commands, `lobby_ready`, `lobby_progress` + `declare_companion` + `companion_message` (optional), `quit_party`, `apply_update`, `switch_lobby` | full snapshots, `lobby_focus`, runtime controller frames |

The replacement lobby role requires the configured lobby ID and launch token,
including on reconnect. Declare `GAMENIGHT_LOBBY_API=1` in its launch environment
so the runtime owns input and retains the party if that process fails before
hello. Send `lobby_ready` after initial rendering. While it starts, a lobby may send
`lobby_progress {percent, label}` (0 to 100 and a short step) if the host set
`GAMENIGHT_LOBBY_PROGRESS=1`; the launcher's loading screen shows it. `quit_party` explicitly ends
the runtime. A disconnect alone preserves players and bindings. When the
packaged host has downloaded an update, snapshots carry `update_ready` (its
version); `apply_update` between games saves the party, restarts into that
version and restores players, seats, controllers, phone links and the queue.
Snapshots also list the host's `lobbies`; `switch_lobby {lobby}` between games
restarts into another one the same way. See
[Build a lobby](site/lobbies.md) for the lifecycle, example and current limits.

```json
{ "type": "hello", "role": "game", "game": "my-game", "token": "<GAMENIGHT_TOKEN>" }
{ "type": "hello", "role": "overlay" }
```

Add `"music_beat": true` if your game or lobby handles
[the beat of the music](#the-beat-of-the-music).

The daemon answers with a `welcome`:

```json
{ "type": "welcome", "protocol_version": 1, "godot_sdk": 3, "party": { ... } }
```

`godot_sdk` is the version of the Godot addon this host ships. The addon
compares it with its own `SDK_VERSION` and warns when a game's vendored copy
is older; other engines can ignore it.

One connection per game id: a second `hello` for the same game is answered
with an `error` and the connection is closed. Identity is per *title*, not per
session — one process hosts many disposable sessions over the night.

After three automatic replacement-lobby restarts fail, the host pauses the
game and opens its local recovery page. A trusted overlay may then send
`retry_lobby` to reset the restart budget, or `quit_party` to end the session.
Games cannot issue these commands. A retry preserves players and the playlist;
`party_state` acknowledges the request, not successful rendering of the new
lobby. A later `lobby_ready` confirms readiness.

## Session lifecycle

Sessions are disposable. They move strictly forward:

```
created → preparing → ready → running ⇄ paused
   (any live phase) ──────────→ disposed
```

The daemon drives the lifecycle; games only ever *report* two facts.

### Daemon → game

| message | meaning | game must |
|---|---|---|
| `prepare` | warm up this session for these seats | load everything, then send `ready`. Show nothing. |
| `start` | the transition landed on you | start the match **instantly** |
| `pause` / `resume` | party paused the night | freeze / unfreeze |
| `dispose` | session over, id never reused | tear down; a new `prepare` may follow |
| `setting_changed` | the party turned one of your declared knobs | apply it live, or from the next match — whichever is sensible |
| `action_triggered` | a player pressed one of your [phone buttons](#phone-buttons) | do it, like starting a new round |
| `music_beat` | the [beat of the host's music](#the-beat-of-the-music), or none | nothing, or move to it |
| `lobby_focus` | *(lobby games only)* some other game took the screen, or gave it back | mute and step out of the way on `active: false`; take over again on `true` |

`lobby_focus` only ever reaches the game registered as the party's lobby
(the one the daemon launches on a controller press with nothing else
running). It is not session-scoped — the lobby has no tracked session to
hang it off — so it carries just the flag:

```json
{ "type": "lobby_focus", "active": false }
```

```json
{
  "type": "prepare",
  "session": "9be2…",
  "game": "my-game",
  "seats": [
    { "index": 0, "occupant": { "kind": "local", "player_id": "41af…" } },
    { "index": 1, "occupant": { "kind": "ai" } },
    { "index": 2, "occupant": { "kind": "empty" } },
    { "index": 3, "occupant": { "kind": "empty" } }
  ],
  "players": [ { "id": "41af…", "name": "Ada" } ]
}
```

Games receive seats with occupant identities and optional opaque controller tokens.
Preserve player ownership across games; do not map seats to engine device order.
See [authoritative input](#bundled-games-authoritative-controller-input).
Occupant kinds are `local`, `remote` (reserved for network play), `ai`, `empty`.

`min_players` and `max_players` describe supported human participants. The
daemon skips games outside that range when preparing the next game, and
replaces an incompatible prepared session after someone joins or leaves.
The full library remains available for browsing. Before anyone joins, the
host may prewarm a game; the first join rechecks its eligibility.

A title that supports one human against its own AI advertises
`min_players: 1`. A higher minimum does not imply bot support: the daemon
does not invent AI occupants to fill it. Explicitly assigned `ai` seats are
preserved in `prepare` only within the game's maximum capacity, with humans
taking priority. AI occupants do not count toward the human minimum.

### Controllers and phones

Some games are played on phones, so the range above counts what each player
holds, not just who is seated. A game says so with `play_with`:

| `play_with` | counts |
|---|---|
| `controller` (default) | players holding a controller |
| `phone` | players with a linked phone; a controller is optional |
| `controller_and_phone` | players holding both |
| `controller_or_phone` | players holding either; pair with `min_phones` for asymmetric games (one god on a phone, the rest on controllers) |

A player's phone is linked once their phone joined the room and is bound to
them, whichever way (lobby door, QR, hosted room). The host's web server sends
the daemon that list with `set_phones`, and every snapshot carries it as
`phones`. A seat with a phone and no controller is a **phone-only player**:
someone who joined with only a phone because there were more phones than
controllers. A player with neither a controller nor a phone (a development
keyboard, an older client) counts as holding a controller.

So two controllers and four phones fit a four-player phone game, and a
phone-only player never fills a seat in a controller game: such games receive
that seat as `empty` in `prepare` and `party_updated`, and phone-only players
do not hold up a vote. Screens show why a game does not fit ("Needs 2 phones"),
mirroring `GameMeta::shortfall` in the Rust crate.

Nobody is too late. Before a game starts, a new player or a newly linked phone
re-prepares the warm game like any other join. While it runs, a player's phone
can link at any time and the game hears `companion_presence`, so it can hand
their seat back from a bot. A new phone-only player joins a running game with
`instant_join: true` at once, and other games on their next round.

Party snapshots include optional `next_game_index`, the exact upcoming
playlist occurrence even before its process connects. Use it for the Up Next
preview: two queued entries can have the same game ID. Older hosts omit it.

The seats are the whole player list. A game running under a daemon should
**not** also run its own "press X to join" — the party decides who is
playing, in the lobby, and a second route in makes the two disagree.

### Game → daemon

| message | meaning |
|---|---|
| `ready` | assets loaded, inputs mapped — this session can start instantly |
| `finished` *(optional)* | a round ended — keep session, focus and pause state unchanged |
| `progress` *(optional)* | how far along warming is, so screens can stay truthful while the party waits |
| `request_overlay` *(optional)* | "get me back to the party" — a player asked to leave your game |
| `request_start` *(optional)* | explicit player request to start or resume; never a focus callback |
| `declare_settings` *(optional)* | the match settings this game exposes (see [Match settings](#match-settings)) |
| `set_setting` *(optional)* | change one of this game's own settings, from its in-game menu (see [Match settings](#match-settings)) |
| `declare_companion` *(optional)* | a phone screen for this game (see [Phone screens](#phone-screens)) |
| `companion_message` *(optional)* | JSON for one player's phone screen, or every phone |
| `rumble` *(optional)* | vibrate the controller on one of your seats (see [Rumble](#rumble)) |
| `room_log` *(optional)* | one line for the room log players read back on their phones (see [Room log](#room-log)) |
| `declare_actions` *(optional)* | buttons on the players' phones, like "New round" (see [Phone buttons](#phone-buttons)) |

```json
{ "type": "ready",    "session": "9be2…" }
{ "type": "finished", "session": "9be2…" }
```

`progress` reports loading between `prepare` and `ready`. Send it as often as
is useful; the daemon keeps the latest and republishes it on the session in
every snapshot, so overlays can show a real bar instead of a spinner:

```json
{ "type": "progress", "session": "9be2…", "percent": 40, "label": "loading track" }
```

`percent` is a whole number, clamped to 0–100 by the daemon; `label` is
optional. A game that loads instantly should never send this — "loading"
with no number is a legitimate state, and screens must stay honest without
it. This matters most for games with genuinely slow warm-ups: a kart racer
loading a track for eight seconds is a fine Splitscreen Club citizen if it *says*
so, and a mystery if it doesn't.

`request_overlay` takes no arguments. Games are not allowed to drive the
party in general — this is the one exception, because a player stuck inside
a game with no route back to the party is the single failure the party can't
recover from on its own. Wire it to a Back/Select button, never to Guide/Home
(the OS reserves that one). The daemon pauses your session and gives the
lobby the screen.

```json
{ "type": "request_overlay" }
```

`request_start` requests starting or resuming this game after an explicit user
action. It takes no arguments:

```json
{ "type": "request_start" }
```

Never send it automatically when a window gains focus. Host focus changes can
otherwise bounce straight back into the game. Only Start/Resume commands authorize
gameplay. See the [integration guide](integrating-your-game.md) for Back release
handling and borderless windows.

Ready completes preparation. Release acceptance additionally requires the
behaviors in [the contract](../contract/requirements.json), including pause,
resume, input ownership, clean switching and continuous play.

Session snapshots include [diagnostics](#session-diagnostics). Consumers must
treat absent diagnostics from older hosts as unavailable, not zero measured
play time.

### Rumble

The host owns the pads, so a game asks it to vibrate one:

```json
{ "type": "rumble", "session": "9be2…", "seat": 0, "weak": 12000, "strong": 40000, "ms": 150 }
```

`seat` is a seat index from `prepare`. `weak` drives the light, buzzy motor
(road surface, texture) and `strong` the heavy one (impacts, grip loss), each
0 to 65535 as in XInput. `ms` is how long it lasts, at most 5000. Every
message replaces what that pad was playing, so send short pulses a few times a
second while an effect goes on, and zeros to stop at once. The host only
honours it from the running game in front, for a seat that has a pad; a warm
or paused game, or the lobby being open, is silently ignored. Pads without
motors ignore it too. In Godot, call `GameNight.rumble(seat, weak, strong,
seconds)` with 0 to 1 strengths.

`finished` is an optional round notification. It never advances the playlist,
opens the lobby, pauses the game or hides its window. The game owns its score
screen and starts the next round itself. Players can keep playing indefinitely.
Back/Select pauses and opens the lobby when it is let go; Resume continues.
The host owns Back chords, games need no code: while Back is held, RB skips
straight to the next game in the queue (RB then Back works too), LB goes back
to the previous game, B twice takes that controller's player out of the
party, and Y reports a bug: the host screenshots the game on screen, sends it
to the cloud room and opens the lobby, and the phones at the table are asked
what went wrong. After a chord, letting go of Back does nothing, so the lobby never shows
in between. A game's own `request_overlay` for that same Back press is folded
into it. In the lobby a Back tap closes it; holding Back for 160 ms shows
`back_menu` in the party state (the controller, its player and the chords that
work right now) for lobbies to draw. RB, LB, B and Y under a held Back never reach
games or lobbies. Play next explicitly
switches games, while Skip changes only the queued next game. A prepared next
session stays ready across rounds. Pausing also freezes the game's results timer.

## Party commands (overlay → daemon)

The authenticated replacement `lobby` role may also send these commands.
Game lifecycle reports and physical input publication are excluded from that
role; the runtime supplies its controller stream.

| message | effect |
|---|---|
| `join_party {name, seat?}` | new player; the requested seat if free, else the first empty one |
| `join_phone_player {name, color?, avatar?}` | new player who plays on a phone and holds no controller; takes a free seat, or adds one past the controller seats (eight at most) |
| `leave_party {player_id}` | player leaves; their seat empties |
| `set_break {player_id, on}` | player leaves the games, the running one too, and stays in the room with seat, profile and controller (`on_break` in the snapshot); `on: false` or A in the game brings them back |
| `rename_player {player_id, name}` | change a player's display name |
| `set_player_color {player_id, color}` | game-controlled clothing/team colour (`#rrggbb`); independent of skin |
| `set_player_skin_color {player_id, skin_color}` | saved personal skin preference (`#rrggbb`); exposed as `Player.skin_color` |
| `set_player_avatar {player_id, avatar}` | set their pixel-art face (opaque string — see [avatars](faces.md)) |
| `set_player_profile {player_id, profile}` | tie a player to the profile behind them (`null` clears); sent by the host's web server, never shown to games as-is (see below) |
| `assign_seat {seat, occupant}` | re-seat a player / add a bot / empty a seat |
| `swap_seats {a, b}` | two people trade controllers: swap the occupants of two seats |
| `set_playlist {entries}` | set the night's queue; the next game starts warming |
| `play_next {game}` | make this game the next one up: it starts warming now (inserted into the playlist after the current entry if needed) |
| `queue_game {game, first}` | append a new occurrence, or insert first among upcoming games when `first` is true; preserves the current game and never starts playback |
| `queue_next {game}` | select an existing or new upcoming game without starting playback |
| `next` | skip to the warm session immediately, no vote |
| `previous` | start the game played before the current one (Back+LB does the same) |
| `pause` / `resume` | pause/resume the active session |
| `open_overlay` / `close_overlay` | the party overlay came up / went away (see below) |
| `vote {player_id, option}` | stand on `replay` \| `skip` \| `next_game` \| `quit` |
| `set_setting {game?, key, value}` | change a match setting; `game` defaults to the active game (see [Match settings](#match-settings)) |
| `media_control {action}` | `play_pause` \| `next_track` \| `previous_track` \| `resume` on the host's background music; `resume` also works with nothing showing and starts the player the host used last (see [The host's music](#the-hosts-music)) |

`download_grants {grants}` is for the trusted local web server only: it hands the
daemon the cloud's current download grants (game id to token) for paid games
someone seated owns. Each message replaces the previous set. A paid catalog game
downloads only while it has a grant, which is appended to its download URL as
`?grant=` (or `&grant=`); a newly granted game is fetched next. Other roles get an
`error`. Tokens are secrets and never appear in logs or `party_state`.

`set_phones {players}` comes from the host's web server, which pairs phones with
players: the players whose phone is linked now, replacing the previous list.
It appears in the snapshot as `phones` (see [Controllers and
phones](#controllers-and-phones)).

`playtests {playtests}` is also for the trusted local web server only. Each item
is a game's preview build that this table may play because someone seated owns
or tests the game: `entry` (a catalog entry whose downloads point at the
preview), `versions` (platform to version) and `grant` (sent with the download
even for free games). The daemon installs the build apart from catalog installs
and puts it on the shelf under its own title with a "Test build" tagline,
replacing a released version of that game for the rest of the night. The same build announced again does
nothing; a failed download is retried a minute later. Other roles get an `error`.

### The overlay is party state

Whether the overlay is up is **server-authoritative** (`overlay_open` in the
snapshot), so every screen shows the same thing. The rules:

- `open_overlay` pauses the active session (if it was running) — opening the
  party never costs anyone gameplay.
- `close_overlay` resumes **only if the overlay caused the pause**. An
  explicit `pause` stays paused.
- A transition (skip, vote consensus, auto-start) closes the overlay: the new
  game starts running and everyone is dropped straight into it.
- A `finished` racing an in-flight overlay pause preserves that pause.

```json
{ "type": "set_playlist", "entries": [
  { "game": "neon-trails", "title": "Neon Trails" },
  { "game": "neon-siege", "title": "Neon Siege" }
] }
```

### Switching windows is a pause

On Windows the host watches which window is in front. When the party switches
away from the running game (Alt+Tab, the Windows key, a click elsewhere) for
half a second, the host opens the overlay exactly as Back would: the game gets
`pause`, the lobby gets `lobby_focus` and the controllers. Switching back to
the game's window resumes it, but only a pause the host made this way; a game
paused on purpose stays paused. A game the host launched itself (the next one
warming up) taking the foreground does not count as switching away, and a game
whose window the host has never seen in front is never paused for it.

Games need no code for this: the host owns the decision, so `request_start`
on focus remains forbidden. On macOS games still report Cmd+Tab with
`request_start` themselves.

## Party state (daemon → overlays)

Every state change is broadcast as one snapshot — overlays are dumb renderers:

```json
{ "type": "party_state", "party": {
  "players": [ { "id": "41af…", "name": "Ada" } ],
  "seats": [ ... ],
  "playlist": { "entries": [ ... ], "current": 0 },
  "active_session": { "id": "9be2…", "game": "neon-trails", "phase": "running" },
  "warm_session":   { "id": "77c1…", "game": "neon-siege", "phase": "ready" },
  "history": [ "neon-trails" ],
  "vote": { "positions": [ [ "41af…", "next_game" ] ], "decided": null },
  "overlay_open": false,
  "library": [
    { "id": "neon-trails", "title": "Neon Trails", "players": "2–4" }
  ],
  "connected_games": [ "neon-siege", "neon-trails" ],
  "settings": [],
  "now_playing": { "title": "Hivernale", "artist": "Reynaldo Hahn",
                   "playing": true, "source": "Spotify" }
} }
```

The optional `onboarding_error` string is a host-owned failure of an explicitly
requested first game. Lobbies should show it visibly without inventing a library
or queue entry. It disappears when the request succeeds or another game is
chosen. Games cannot submit this field. See [catalog onboarding](catalog-onboarding.md)
for saved-choice recovery and local game registration.

## Room log

The host keeps a log of the evening for phones to read back: who joined and
when, new names, controllers picked up or put down, phones linked, games
started, rounds ended (`finished`) and match settings changed. It is never
shown on the TV. Overlays find it as `activity` in the party snapshot, oldest
first and at most 200 lines; games and lobbies never receive it.

```json
"activity": [
  { "id": 0, "at": 1792785600, "kind": "joined", "text": "Ada joined" },
  { "id": 1, "at": 1792785660, "kind": "game_started", "text": "Started Neon Trails",
    "game": "neon-trails" }
]
```

`at` is in Unix seconds. `kind` is one of `joined`, `left`, `profile`,
`controller`, `phone`, `game_started`, `round`, `setting` or `game`; show
unknown kinds as plain lines. The host writes `text` so every phone reads the
same words. The local web server serves the log at `GET /api/activity?profile=…`
to a player in the room, and the cloud relays the newest 100 lines of an online
room at `GET /v1/rooms/activity`.

A setting changed from a phone names who did it ("Joep set Items to off
(Ballkickers)"), and so does a phone button ("Joep: New round (Ballkickers)").
The party snapshot's `settings[].changed_by` holds the player behind the last
change; it is absent when the game itself or the TV menu changed it.

A room nobody touches for three hours (no controller press, no change from a
phone or the overlay) closes by itself: any game stops, everyone leaves and the
log starts empty for the next evening. Then the host quits, lobby and all, so
a forgotten window does not keep the screen and the computer busy; this also
happens when nobody joined at all. Games finishing rounds on their own do not
keep it open.

A game may add a line of its own about its running session, such as a new run
or a winner. Keep it to moments worth remembering: the host keeps one line per
two seconds per game and cuts text after 120 characters.

```json
{ "type": "room_log", "session": "9be2…", "text": "New run" }
```

In Godot, call `GameNight.add_room_log("New run")`.

## Phone buttons

Next to its settings, a game can offer buttons in the Splitscreen Club app for things
that happen once: "New round", "New run", "Skip level". Declare them any time
after `hello`, and again after a reconnect; an empty list removes them.

```json
{ "type": "declare_actions", "actions": [
  { "key": "new_run", "label": "New run",
    "description": "Ends this run for everyone.", "confirm": true }
] }
```

At most 12 buttons, keys of letters, digits, `_` and `-`, labels up to 40
characters. With `confirm` the phone asks first. Phones see the buttons only
while the game's session is the one being played, as `actions` in the party
snapshot. A press reaches the game as

```json
{ "type": "action_triggered", "key": "new_run", "player_id": "7f3c…" }
```

and the host writes "Ada: New run (Spellstorm)" in the room log, so the game
does not log it again. The local web server offers the buttons of the game
being played at `GET /api/actions?profile=…` (`{game, title, actions}` or
`null`) and presses one with `POST /api/actions {profile, game, key}`, as the
phone's own player. In Godot, call `GameNight.declare_actions([...])` and
connect `action_triggered(key, player_id)`.

## The host's music

Somebody puts a record on before the first match, and for the rest of the
evening they're the only one who can reach it — it's their laptop, in another
room, behind a lock screen. So the daemon watches whatever the host already
has playing and puts it in the snapshot as `now_playing`, and any screen can
send `media_control` to pause or skip it.

`now_playing` is **absent whenever nothing is on**, which is most nights.
That's the whole rendering rule: a screen draws its music controls only when
the field is there, because controls for a stereo that isn't playing are
worse than none. The [Game Room lobby](https://github.com/ontola/warp-game-engine/tree/main/lobbies/game-room) shows the track on
its jukebox, where players pause or skip it, and has no music controls while the
field is absent.

A `play_pause` flips `playing` in the very next snapshot rather than waiting
for the poll to confirm: a pad that appears to do nothing for a second is a
pad people stand on twice, and two play/pauses are no play/pause at all. A
skip leaves the title alone until the OS says otherwise — guessing the next
track's name would only be wrong.

How the daemon reads it, per platform:

| platform | source | reached via |
|---|---|---|
| macOS | Spotify, Music | AppleScript, and only for apps already running (`pgrep`) — Splitscreen Club never launches a player to ask it what it's doing |
| Linux | any MPRIS player | `playerctl`, if installed |
| other | — | no music card, ever |

`source` is the app's own name, and it's the handle the daemon controls
through — so it's validated against the players it knows rather than trusted.
What this deliberately can't see is audio from a browser tab or a game;
reaching that on macOS needs a private framework Apple gates behind an
entitlement. Set `GAMENIGHT_NO_MUSIC=1` to switch the whole thing off — on
macOS, talking to another app is something the OS asks the host to approve,
and a host who'd rather not be asked should be able to say so.

### The beat of the music

A host that can hear the music tells its beat to every game and lobby whose
`hello` has `"music_beat": true`, right after `welcome` and again whenever it is
found, corrected or lost:

```json
{"type":"music_beat","beat":{"bpm":128.97,"at_ms":1766578307123.4,"count":41}}
{"type":"music_beat"}
```

`at_ms` is when a beat fell (Unix time in milliseconds) and `count` which beat
that was. So at any moment the count of beats is
`count + (now_ms - at_ms) * bpm / 60000`, whole right on a beat. Without `beat`
there is no music, or no clear beat right now: play as if the message did not
exist. That happens in the middle of a song too: in a breakdown, where the
drums stop, the beat goes away within a bar or two, and it comes back in time
with the drums. Hosts that cannot hear the music never send it. `at_ms` can lie a little
in the past or the future, and overlays do not get this message.
The SDKs ask for it by themselves. It is opt-in because older Rust and Bevy
games stop at a message they do not know.

The daemon listens to what Windows plays, except its own processes: the lobby
and the games it launched. `GAMENIGHT_BEAT=120` is a metronome instead, on any system, and
`GAMENIGHT_BEAT=off` or `GAMENIGHT_NO_MUSIC=1` switches it off. The sound is
analysed in memory and never stored or sent. Every SDK counts along for you:
see [Move to the music](site/music.md).

## Match settings

Games expose the knobs a party may turn — items on/off, stock count, arena —
and **the daemon owns the values**: it validates every write, broadcasts them
in every snapshot, pushes changes to the game, and keeps them when the game's
process reconnects. Anything speaking the overlay role can turn a knob: the
party overlay, or an LLM through [`gamenight-mcp`](llm-control.md) ("hey
Splitscreen Club, disable items").

A game declares its settings once, right after `welcome` (and again after
every reconnect — the daemon replays changed values in response):

```json
{ "type": "declare_settings", "settings": [
  { "key": "items", "label": "Items", "kind": "toggle", "default": true,
    "description": "Whether power-up items spawn during a match." },
  { "key": "stock", "label": "Stock", "kind": "number",
    "default": 3, "min": 1, "max": 99 },
  { "key": "arena", "label": "Arena", "kind": "choice",
    "default": "meadow", "options": ["meadow", "volcano", "space"] }
] }
```

Three kinds, all values plain JSON scalars: `toggle` (bool), `number`
(integer in `min..=max`), `choice` (one of `options`). Write `description`
well — it's what overlays show and what an LLM reads to map "no more
power-ups please" onto `items`.

Anyone in the party changes a value with:

```json
{ "type": "set_setting", "key": "items", "value": false }
```

`game` is optional and defaults to the active game — "disable items"
mid-match needs no lookup. The daemon validates against the declared spec;
rejections are `error` messages that spell out what would have been legal
(`"'towerfall' has no setting 'itemz'; available: items, stock, arena"`) —
written to be shown to a human or fed back to an LLM correcting itself.

A game may send the same `set_setting` for its own settings, for example from
its Start menu, so the party's apps and LLMs show what the players picked in
the game. The daemon takes the game from the connection and ignores `game` in
the message, so a game can never change another game's settings. The write is
validated and echoed like any other.

Valid writes land in the next snapshot's `settings` and are pushed to the
game:

```json
{ "type": "setting_changed", "game": "towerfall", "key": "items", "value": false }
```

Apply it live if you can (item spawners are easy to stop mid-match), or from
the next match if you can't — either is fine, and the choice is yours per
setting. Settings are **game-scoped, not session-scoped**: they survive
sessions, skips and replays, and because the daemon keeps the values they
also survive your process crashing. The `declare_settings` after your
reconnect answers with a `setting_changed` for every value the party had
moved off its default.

### Atomic settings batches

Remote controls should use `control_settings` rather than sending independent
`set_setting` writes. Read `revision` and `can_undo` from the game's entry in
`party.settings`, and use the current active/warm session ID and seated player ID:

```json
{
  "type": "control_settings",
  "game": "my-game",
  "session": "<session UUID>",
  "expected_revision": 4,
  "player_id": "<player UUID>",
  "action": "set",
  "values": {"items": false, "arena": "volcano"}
}
```

A game that is not active or warm (queued, or played earlier) can be set up
too, when `party.settings` has an entry for it: send the nil session
`00000000-0000-0000-0000-000000000000`. The values wait in the night's state
and reach the game as `setting_changed` after it declares its settings on
load. A game that is active or warm only takes its own session.

Every key and value is validated before any state or SDK notification changes.
Wrong types, unknown keys, stale revisions and departed players receive `error`.
A successful request sends **only its requesting overlay**:

```json
{"type":"settings_accepted","game":"my-game","session":"<session UUID>","revision":5}
```

Then the updated party snapshot is broadcast. This receipt confirms daemon
acceptance, not a rendered gameplay effect. Games still receive the existing
`setting_changed` messages and apply them at their declared time.

Use `action: "undo"` with empty `values` to restore the preceding change, or
`action: "keep"` to discard undo. Both require the current revision and advance
it once. Redeclaring settings clears undo and advances the revision. Setting
values survive sessions within the daemon; these revisions do not make them
durable across a daemon restart.

### How a game launches

The daemon is the launcher: when the next playlist entry needs warming and no
process for that title is connected, the daemon spawns one using the library
entry's `launch` spec:

```json
{ "id": "towerfall", "title": "TowerFall",
  "launch": { "command": "/games/towerfall/TowerFall.x86_64",
              "args": ["--windowed"], "cwd": "/games/towerfall",
              "env": { "SDL_VIDEODRIVER": "wayland" } } }
```

The handshake context travels in **environment variables, not CLI arguments**
— unknown flags break existing games, extra env vars are invisible:

| variable | meaning |
|---|---|
| `GAMENIGHT=1` | this process was launched by a Splitscreen Club daemon |
| `GAMENIGHT_ADDR` | the daemon's WebSocket address |
| `GAMENIGHT_GAME_ID` | the title this process was launched to serve |
| `GAMENIGHT_TOKEN` | per-launch secret; echo it in the `hello` |
| `GAMENIGHT_OVERLAY_URL` | *(optional)* the party overlay's URL/file path, forwarded from the daemon's own environment — lets a game raise the real overlay (e.g. on a controller Back/Select-button press — not Guide/Home, which iOS/macOS and most consoles reserve at the OS level) instead of building its own party UI |

SDKs auto-detect these, so the same binary boots into game-night mode when
the daemon launches it (skip the menu, connect, wait for `prepare`) and runs
as a normal standalone game otherwise. No flag plumbing.

Token rules:

- While the daemon has a launched process pending for a title, a `hello` for
  that title **must** carry the matching token — anything else is rejected.
  First-come-first-served ends where launching begins.
- With no pending launch, token-less hellos are accepted (dev mode: start
  your game by hand, connect, iterate).

Process lifetime: one process per title, resident all night — launching is
the expensive thing that happens once; sessions cycle cheaply inside the
living process. The daemon reaps processes when they exit (a crash rolls the
night to the warm session), retries a launch that never says hello within
15 s, and kills every child when the party votes to quit. Games without a
`launch` spec are simply awaited (externally managed).

### The library (cover art and all that)

The daemon owns a **game shelf**: presentation metadata for every title it
knows, playable right now or not. Overlays render next-game options from it —
this is what makes "what's next" feel like Netflix instead of a file picker.

- `cover` is portrait art; `icon` is the square case-spine image; `screenshot`
  is gameplay imagery for the TV. Missing artwork uses a readable title fallback.
- In the lobby's `party_state` the desktop host sends `screenshot` as a PNG
  data URI: the store's (it downloads HTTPS store images itself), or, for a
  game without one, the host's last capture of it from an earlier night.
  `live_screenshot` is the game as the party left it: when the host pauses
  the game in front for the lobby (Back, Alt+Tab), it captures that window
  (Windows) and keeps it until the game prepares a new match. Show
  `live_screenshot` first. Games never receive either.
- `connected_games` says which titles have a live process — overlays show the
  rest as offline (queueable, but they won't warm until their process
  appears).
- The daemon loads the shelf from `$GAMENIGHT_LIBRARY` (a JSON array of these
  objects) and falls back to a built-in demo shelf.

Separately, on startup the daemon also folds [the catalogue](../catalog/)
into the shelf: free entries with a direct, hash-verified binary for the
running platform that are already installed (from a previous run) join
`library` immediately, with a real `launch` spec resolved from the
catalogue's `downloads.<platform>.entrypoint` — no hand-written
`$GAMENIGHT_LIBRARY` entry required. An explicit `$GAMENIGHT_LIBRARY` entry
for the same id always wins; the catalogue only fills gaps. Anything not yet
installed downloads in the background (`gamenight-installer`) instead of
blocking this start, so it's ready to join the shelf on the *next* one. Set
`GAMENIGHT_NO_PREWARM=1` to disable both.

That background queue is live-reorderable, not fixed at catalogue order.
`maybe_warm` only ever emits `Effect::Launch` for a library entry that
already has a `launch` spec — a catalogue-only game that isn't installed yet
never reaches that path, so the daemon watches `play_next` directly instead:
the moment a `play_next` names a game with no launch spec, it calls
[`PrewarmHandle::prioritize`](../crates/gamenight-installer/src/lib.rs) to
bump that game to the front of whatever's left in the queue. An in-flight
download always finishes first (no HTTP range support to resume a cancelled
one); reprioritizing only reorders what hasn't started yet.

## Phone screens

A game can give every seated player a screen of their own on their phone: a
hand of cards nobody else may see, a god's-eye map, a private vote. This is
how Splitscreen Club does asymmetric play. The phone screen is a small web page that
ships with the game; the host's local web server (`GAMENIGHT_WEB=1`, port
7913) serves it while that game is the active session, and the Splitscreen Club app
and the phone studio open it automatically.

Declare it once after `welcome`, and again after every reconnect:

```json
{ "type": "declare_companion", "root": "/abs/path/to/game/phone", "entry": "index.html" }
```

`root` must be an absolute directory and `entry` a path inside it. LAN phones load
`/play/<game>/<entry>?profile=…&game=<game>`, so relative links in the page
resolve inside `root`, and nothing outside it is served.

A lobby can declare a phone screen the same way if the host set
`GAMENIGHT_LOBBY_PHONE=1`; its entry in `companions` carries `lobby: true`. It
goes to seated players who have a phone and no controller, while no game runs or
the game is paused: a small pad to walk around the room. Apps that show it ask
for it with `lobby=1` (`GET /api/companion?…&lobby=1`, also online).

With hosted Splitscreen Club rooms, the host forwards the current game's phone bundle
and messages through an outbound encrypted connection. Phones do not need access
to the PC's LAN address. The signed-in app obtains its screen from
`GET /v1/rooms/companion`; the returned URL is a short-lived capability for that
account's seat and current game session, not an account login token. Treat this
URL as private. Changing the seat binding or game session revokes access.

Hosted bundles contain at most 128 files and 2 MiB of base64-encoded content;
each encoded file must fit within 512 KiB. Supported files are HTML, JavaScript,
CSS, JSON, SVG, PNG, JPEG, WebP and WOFF2. Use relative asset paths; symlinks and
parent-directory paths are rejected. The host replaces `/assets/companion.js`
with the hosted transport, so the same `GameNight.connect` API works in both
flows. Hosted screens run in a browser sandbox: do not depend on cookies,
local storage, external scripts, forms or navigating the parent application.
Bundles and private game messages are held in memory, not saved to the catalog.

Scanning and picking up a profile establishes identity. The phone must also
open the game's companion screen before the game receives `companion_presence`.
Games requiring private phone controls should wait for every human phone to
connect and confirm readiness before dealing cards or starting a round.

The page loads `/assets/companion.js` and exchanges plain JSON with the game:

```js
const game = GameNight.connect((data) => render(data), (status) => showStatus(status));
game.send({ action: "roll" });
```

The game receives what a phone sends tagged with the sender, and is told when
a phone opens or closes its screen. Send that player their current view on
`connected: true`; phones reconnect after a refresh or a host restart.

```json
{ "type": "companion_presence", "player_id": "7d0c…", "connected": true }
{ "type": "companion_message",  "player_id": "7d0c…", "data": { "action": "roll" } }
```

To answer, address one player, or leave `player_id` out to reach every phone:

```json
{ "type": "companion_message", "player_id": "7d0c…", "data": { "hand": ["wood", "wool"] } }
{ "type": "companion_message", "data": { "turn": "7d0c…" } }
```

Phones never name their own player: the web server knows which party member
each signed-in phone is and fills it in, so a player cannot read or play
another player's hand. Keep messages small (under 16 KB) and treat every one
as untrusted input. Overlays see declared screens in `party_state.companions`
and relay traffic with `companion_message` (`game` and `player_id` set) and
`companion_presence`; the lobby sees screens without their `root`.

### Native phone apps

Some phone sides are a whole game of their own, such as a 3D god view, and
don't fit in a web page. Declare a native app instead of (or next to) a page:

```json
{ "type": "declare_companion", "root": "/abs/path/to/game/phone",
  "app": { "name": "The Voice and the Will", "android": "io.ontola.godgame",
           "download": "voice-and-will.apk" } }
```

`download` is an `https://` URL or a file inside `root`; a file is served by
the Splitscreen Club PC over the LAN, so the PC is the phone's installer. The
Splitscreen Club app acts as the store: **Install** downloads the APK and hands
it to Android's installer (Android asks once to allow installs from
Splitscreen Club and confirms each first install; updates of apps Splitscreen Club
installed need no confirmation on Android 12+), and **Open** launches
`android`. In Godot: `GameNight.declare_companion(root, "", app)`. The app connects to the
game by its own means, for example LAN discovery; `companion_message` is for
pages only. iPhones can't install apps from outside the App Store, so there
the app must come from the App Store or TestFlight.

## Plain-text requests

A game can accept requests in plain words, such as "geef me 10 End Crystal",
from the Splitscreen Club app and the session assistant (which turns speech or loose
wording into a request the game understands). Declare it after `welcome`:

```json
{"type": "declare_commands", "description": "Ask for items for yourself or everyone.",
 "examples": ["geef me 10 End Crystal", "geef iedereen 5 Torch"]}
```

The daemon lists it in the party snapshot under `commands`. The local web server
then forwards a request from a seated player as

```json
{"type": "game_command", "game": "mineclonia", "player_id": "…", "id": "r-12", "text": "geef me 10 End Crystal"}
```

and the game answers once, in words for that player:

```json
{"type": "command_result", "id": "r-12", "ok": true, "message": "Alsjeblieft: 10× End Crystal."}
```

The game decides what text means; nothing is executed as code. Only the local
web server sends `game_command`, only for a player who is in the party, and
only to a game that declared commands. A declaration ends when the game disconnects.

### Live changes through the game's own tools

A game that serves [MCP](https://modelcontextprotocol.io) tools on this
computer while it runs (Warp's live control) can let the session assistant
change it during play: "make the enemies slower", "give the ship a red trail".
Add the path of its token file, a JSON file with `url` (a loopback
`http://…/mcp` address) and `token`, readable by the same user:

```json
{"type": "declare_commands", "description": "Change this game while you play: …",
 "mcp": "C:\\Users\\joep\\AppData\\Local\\Temp\\warp-live\\neon-siege.json"}
```

The local web server then sends no `game_command` for a request. It reads the
token file, lists the game's tools and carries out the request with them, one
model step at a time from the Splitscreen Club cloud, and the model's last words are
the answer. The token stays on the host. Such a change is temporary: the host
hides tools that save into the game's files (`write_file`, `load_mod`), asks
`set_knob` for `persist: false`, and offers `set_knob` only when the game
supports that. A restart brings back the saved game; keeping a change is the
game's own explicit tool, used only when the player asks to keep it. Warp games do this by themselves when
Splitscreen Club launches them.

## The night, end to end

```
overlay: set_playlist [neon-trails, neon-siege]
daemon → neon-trails: prepare      (warm the first game)
neon-trails → daemon: ready
daemon → neon-trails: start        (nothing was playing: auto-start)
daemon → neon-siege: prepare      (warm the next one behind it)
neon-siege → daemon: ready        (the party is now skip-proof)

neon-trails → daemon: finished     (round reported; game shows results and repeats)
players explicitly choose next_game
daemon → neon-trails: dispose
daemon → neon-siege: start         (instant transition)
daemon → neon-trails: prepare      (playlist wraps; warm again)
...repeat until someone wins the "quit" vote
```

## Rules the daemon enforces

- **Auto-start**: the first session to become `ready` while nothing is active
  starts immediately.
- **Warm behind the active game**: whenever the warm slot is empty and the
  next playlist entry's process is connected and free, a `prepare` goes out.
- **One process, one session**: if the next entry is the same game as the
  active one (single-entry playlists, replays), the active session is disposed
  first, then the fresh session warms.
- **Transitions wait for warmth**: `next` (or a vote) before the warm session
  is `ready` becomes pending and fires on its `ready`.
- **Voting is consensus of the seated**: everyone holding a seat must stand on
  the same option. Spectators don't vote. If the last holdout leaves, the vote
  resolves. Round completion never auto-advances, even with no seated players.
- **Crashes don't end the night**: if the active game's process dies, the
  daemon transitions to the warm session as soon as it can.
- `error` messages are informational; the connection stays open (except after
  a rejected `hello`).

## Errors

```json
{ "type": "error", "message": "no seat 9" }
```

## Future (kept off v1 on purpose)

Remote gameplay seats, voice and GPU/memory budgeting for multiple warm sessions
are not implemented. Downloads and host controller routing are implemented.

### Ready crossing Dispose

A host may replace a preparing session when seats change. A `ready` reply for
a recently disposed session can already be in flight. Splitscreen Club ignores these
late replies for the 64 most recent disposals; it never applies them to the
replacement session. Unknown session IDs still produce a protocol error.

## Player activity, sleep and joining during play

Presence is host-authoritative and separate from player identity. A controller-bound
player warns after 60 seconds without meaningful input and sleeps after 75 seconds.
Input wakes the same player immediately; their ID, name, controller binding and seat
remain intact. Sleeping players do not block votes and cannot activate lobby TV pads.
The lobby shows animated `zZz` while sleeping, without a warning on the player name.

After `prepare`, games opt in before replying `ready`:

```json
{"type":"participation","session":"<session UUID>","instant_join":true}
```

Use `instant_join:false` when a round has a fixed roster. Both values enable presence
notifications. Legacy games need no changes: their active matches do not advance AFK
clocks, and they receive no new lifecycle messages.

Report real human activity from **all** controllers, including unassigned devices:

```json
{"type":"controller_input","session":"<active session UUID>","controller":"ordinal:0"}
```

`ordinal:N` identifies a device in the resident host, as used by `seats[].controller`.
Treat it as an opaque token. Do not index an SDL or engine-local device list with it.
Bundled games consume the host controller frames described below. Apply a 0.25 stick/trigger
deadzone, ignore device-connect events, and throttle held input to once per second
per controller. Bots, animation, repeated network heartbeats and simulated input must
never report activity. A game may report only while its own session is running and
foreground; reports from stale sessions, warm games and other game IDs are ignored.
The persistent lobby can report through its overlay connection without `session`.

`controller_input` only keeps presence; it never seats anyone. A controller
nobody plays with joins the party when it presses **A**, in the lobby and in a
running game alike (any other button or stick does nothing: it only jiggles
that controller on the lobby table). The host's own input router does this, so
games need no code and must not run their own join. In a game, games with
`instant_join:true` receive the new player in their current match, subject to
the game's maximum player count; other games keep their prepared roster and
the new player joins on the next preparation. Repeated presses never create
duplicate players. The A press that joined is held back from the game until it
is released.

Nobody in front of a running game sees the lobby, so a game should say how to
join when a spare controller (a token in `controller_frame` that no seat of
this session holds) is touched: "Press A to join this game", or "Press A to
join; you play from the next game" for games without instant join. Warp games
do this in their HUD (`splitscreen_club::party::Party::watch_joins`) and name
the newcomer ("Nora joined the game") when their seat arrives.

Opted-in games receive a full snapshot on declaration and subsequent changes:

```json
{"type":"party_updated","session":"<session UUID>","seats":[],"players":[],"presence":[{"player_id":"<player UUID>","state":"warning"}]}
```

The actual message contains the full seat/player arrays. Presence states are `active`,
`warning`, and `sleeping`; absent presence means active/untracked. Overlays receive
these records in `party_state.party.presence`. Preserve match state and scores when
applying updates. Visually distinguish sleeping players without requiring warning text.
Games choose how sleeping characters behave (neutral input, safe removal, or AI).
Sleep is not a `leave_party`: never reassign the sleeping player's controller.

Someone leaving (or being taken out of the party in the lobby) never restarts
an opted-in round, whatever its `instant_join`: the next `party_updated` no
longer seats them, and the game carries on without them. Hand their character
to AI or take it out of the match, and close their split-screen view; keep
scores and the race or wave as they are. With `instant_join:false` the seats
in `party_updated` stay the round's own people (minus whoever left, on the
controller they hold now), and newcomers play from the next preparation. A
round ends only when nobody in it is left, or fewer people than the game's
minimum. Games that never send `participation` still get a fresh round when
the roster changed, because they cannot see it.

Rust games use `GameNight::participation`, `GameNight::controller_input`, and
`GameEvent::PartyUpdated`. The LOVE party pack implements these messages in its
shared lifecycle module; sleeping players use AI until they wake. Neon Siege is the
first instant-join implementation: a new pilot spawns centrally with three seconds
of protection, preserving the current wave and team score. Other pack games retain
fixed round rosters. Custom clients can send the JSON directly.

### Profile changes during a match

When someone goes back to the lobby mid-match and picks up a profile (or
changes name, colour, face or couch position), the active session gets the same people with new
details. Every game receives this, whether or not it sent `participation`:

```json
{"type":"players_updated","session":"<session UUID>","players":[{"id":"<player UUID>","name":"Joep","color":"#e94b3c","avatar":"…","profile_key":"…"}]}
```

`players` lists every player the session was prepared with. Apply it to the
running match: update names, colours and faces, and load that person's data
when `profile_key` changed. Never restart or reset the match over it. Seats do
not change; joins, leaves and seat swaps still arrive as `party_updated` (opted
in) or at the next `prepare`. Closing the lobby resumes the same session.

The character studio saves `skin_color` with the player profile and never changes
`Player.color` on sign-in. Games may assign clothing or team colours while retaining
the skin preference. Avatar paint is composited above skin and is not recoloured.

### Couch position

Every player has a place on the couch, `Player.couch`, counted from the left
(0 is the leftmost). Each player in the party has a different one. Players move
with left and right on **Couch position** in their own Start menu in the lobby;
the host sends `set_couch_position {player_id, position}` and shifts the people
in between one place over. Newcomers sit down on the right, and leaving closes
the gap.

Lay out anything that runs left to right by it: split-screen views, start
positions, scoreboards. Not by seat: a seat is a controller slot and does not
change when someone moves. Sort by `couch` rather than index with it, since a
session may have part of the party. A move during a match arrives as
`players_updated` (and in `party_updated`): move the views over, never restart.
Older hosts leave `couch` out; fall back to seat order. The Godot SDK has
`GameNight.couch_order(seats, players)`.

### Recognising a player between nights

`Player.id` lives as long as the party. To keep a player's own data (their
inventory in a world, settings, unlocks) between nights, key it on
`Player.profile_key` instead. Games receive it in `welcome`, `prepare`,
`party_updated`, `players_updated` and `party_state`; overlays and phones never do.

- It is a 32-character hex string, the same for that person every time, on any
  host where they use the same signed-in account (a remembered local profile
  only matches on its own host).
- It differs per game, so two games cannot match up their players, and it
  cannot be turned back into an account.
- Players without a profile (guests) have no `profile_key`: keep their data for
  the night only.

The daemon derives it as `gamenight_protocol::profile_key(game, profile)`. A
profile picked up on another character moves its key with it, and the warm game
is prepared again so it can load the right data.


### Bundled games: authoritative controller input

The runtime samples physical controllers for a lobby that uses the `lobby`
role and publishes `controller_frame` to the lobby and games. It consumes
Back/Select and the A press used to claim a seat. No client may inject
physical frames.
Each frame contains the full connected-device list, including released buttons.

```json
{"type":"controller_frame","controllers":[{"controller":"ordinal:0","axes":[16384,0,0,0,0,0],"buttons":1}]}
```

`controllers` contains `{controller, axes, buttons}` records. `controller` is an
opaque host token matching `seats[].controller`, not an index into SDL's joystick
list. The lobby keeps device IDs stable when another controller disconnects.
`axes` contains left X/Y, right X/Y, and left/right trigger, scaled by 32767.
Y is down-positive. Button bits 0 through 13 are A, B, X, Y, LB, RB, Back, Start,
left stick, right stick, D-pad up, down, left, right.

The shared LÖVE adapter uses these frames in managed sessions and never matches
local SDL enumeration against lobby ordinals. Standalone games still read local
controllers. The runtime-owned stream samples approximately every 16 ms. After 250 ms
without input, controls become neutral. TCP_NODELAY is enabled.
The Rust SDK exposes each frame as `GameEvent::ControllerFrame`. Use the seat's
opaque controller token to find its input record; an empty frame or missing
record means neutral input. `controller_input` reports actual human activity
for presence and joining. It does not move a game character by itself.

Regression checks: `host_controller_identity_survives_reordering_and_disconnects`
in the shared Lua suite, the daemon socket test
`games_cannot_inject_controller_frames`, and
`scripts/test-love-integration.py` with sparse, reversed host device IDs.

## Circular player faces

Use the [face API](faces.md) for drawn faces and hats. LÖVE games call
`Face.drawFace(player, x, y, radius)` from `shared.face`; Rust games use
`Avatar::head_layout()`. Coordinates describe the head centre, not the image
bounds. Skin colour is separate. Keep transparent space for hats, and mirror
around the head centre. Refresh artwork when the player profile changes.

`profile.face` tests artwork rendering and live updates independently of
`profile.colors`. Carrying an avatar string without drawing it does not pass.
Faces may appear on characters or in a player portrait for games with vehicles.

## Session diagnostics

`SessionInfo.diagnostics` contains cumulative `active_ms`, `paused_ms` and
`rounds_reported`. The host counts time only for the active session, excluding
preloading. A long host suspension contributes at most two seconds per tick.
Round counts reflect optional `finished` notifications, not verified completion.

A game may also send cumulative application-frame measurements:

```json
{"type":"performance","session":"SESSION_UUID","sample":{"frames":600,"elapsed_us":10000000,"slow_frames":2,"max_frame_us":41000,"gpu":"GPU model","os":"Windows","width":1920,"height":1080}}
```

Reset counters on `prepare`. Count only running frames. Skip the first frame
after start/resume and suspension gaps over two seconds. `slow_frames` counts
intervals over 33,333 microseconds. Report roughly every ten active seconds.
The host accepts reports only from the game registered for the running session,
rejects invalid or decreasing counters, and exposes the latest sample as
`SessionInfo.diagnostics.performance`. An absent sample means unknown, never zero FPS.
Average application FPS is `frames * 1_000_000 / elapsed_us`; this is not a count
of display presents or a frame-time percentile.

Optional hardware fields are `cpu`, `gpu`, `os`, `memory_mib`, `width` and
`height`. Strings must be at most 256 UTF-8 bytes without control characters.
Use an empty string or zero for unavailable hardware. Never include serial
numbers, machine names, paths, network addresses or raw input.

The bundled LÖVE launcher reports frames, GPU, OS and pixel dimensions. The
Godot autoload also reports CPU and physical RAM. These are shipped source
adapters: already published game binaries need rebuilding to use them. Rust
games can call `GameNight::performance(session, sample)` with their own frame
measurements. C and other engines must send the JSON message themselves; there
is no automatic sampler for them yet.

These are factual diagnostics available to any host. The public runtime keeps
only the current session counters. It contains no behavioral database, account
profiling, recommendation model or training pipeline. An optional configured
cloud room relay includes session diagnostics in its discovery snapshot.

## Preferred player colours

Player profiles may carry an optional `preferred_color` (`#RRGGBB`). It is
separate from `skin_color`. The host applies this through `set_player_color`
and publishes the assigned colour in `Player.color`, which games should use for
clothing and player indicators. A preference is not a guarantee: when colours
conflict, the first player to join the party wins, regardless of seat order or
which phone's profile update arrives first. Other players receive distinct
fallback colours. When a colour becomes available, a player waiting for that
preference receives it. Games can still use team colours when required by their
rules. Older profiles without this field retain automatic colour selection.
