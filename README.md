<p align="center"><img src="site/icon.png" width="96" alt="Splitscreen Club"></p>
<a href="https://splitscreen.club"><h1 align="center">Splitscreen.club</h1></a>
<p align="center">Frictionless couch multiplayer.</p>

<p align="center"><a href="https://splitscreen.club/web/intro.mp4"><img src="web/intro.jpg" width="720" alt="Watch the Splitscreen Club intro video (55 s)"></a><br><sub>▶ Watch the intro video</sub></p>

The next game loads in the background while you play. Back/Select returns to
the lobby; press it again to resume. Your controllers stay assigned to the same
players across integrated games.

- No more loading screens & controller setup
- Free, open source
- Companion app & website to keep your profile, edit game settings, choose the next game
- Powerful AI integration: mod games while you play, or create your own game

**[Play in your browser](https://splitscreen.club/play/)** (Chrome or Edge, nothing to install) ·
[Download for Windows](https://splitscreen.club/download/Splitscreen-Club-Setup.exe) ·
[Download for Mac](https://splitscreen.club/download/Splitscreen-Club.dmg) ·
[Android app](https://github.com/ontola/splitscreen-club/releases/download/app-latest/gamenight.apk) ·
[Browse games](https://splitscreen.club/catalog) ·
[Developer docs](https://splitscreen.club/docs)

Early preview: free to play, still changing fast. The Android app is a direct
download for now; the iOS app is in a closed TestFlight beta.

<p align="center"><img src="web/host-lobby.png" width="720" alt="The Splitscreen Club lobby: a cosy neon living room with a sofa, a TV showing the next game (Neon Siege), a playlist screen with the games after it, and a QR code on the wall that players scan to join with their phone"></p>

## Play

Open [splitscreen.club/play](https://splitscreen.club/play/) on the computer
that is connected to your TV, or install Splitscreen Club for Windows or macOS,
and connect your controllers. Join the lobby,
walk to a game and press Y to play. The lobby shows download and loading
progress. Downloaded games are cached for later sessions.

Scan the lobby QR code to open the character editor on your phone. Draw a face
and change the playlist. Games can use your profile too; the catalog lists
which parts of the integration have been checked.

Prefer an app? The [Splitscreen Club app](mobile) is a Flutter version of the same
phone studio for Android and iOS: join the room, draw your face and manage the
playlist.

This is an early preview. Game support varies, and controller, audio and window
behaviour still need testing across machines. See the
[Windows preview guide](docs/windows-preview.md) or
[Mac distribution notes](docs/macos-distribution.md) for installation details.

The catalog's Play button remembers your chosen game for first launch.
See [catalog onboarding](docs/catalog-onboarding.md) for the browser handoff and its limits.

## Your player comes with you

Draw a face on your phone, choose your colours and pick up your player with a
controller. Integrated games can reuse your name, skin colour and artwork.
Remember a player on a desktop to have them waiting at the door next time.

The face API places a circular head by centre and radius:

```lua
local Face = require("shared.face")
Face.drawFace(player, x, y, radius)
```

Hats keep their space around the head. See [player faces](docs/faces.md) for the
shared coordinates, mirroring and Rust API. The catalog checks face rendering
separately from colours and includes both in its integration score. Unknown or
older-build evidence is not treated as verification of the current download.

## Alternatives

Splitscreen Club is for a group on one couch with one screen, playing several
short games in an evening. Other good options:

- **A console with local multiplayer games** (Nintendo Switch, PlayStation,
  Xbox): the biggest choice of polished couch games. You still stop between
  games to pick, load and reassign controllers; Splitscreen Club keeps players
  and controllers assigned and loads the next game while you play.
- **[Jackbox Games](https://www.jackboxgames.com/)**: party games played on
  everyone's phone, great for big groups and people who do not game. Splitscreen
  Club is built around controllers and action games instead.
- **[AirConsole](https://www.airconsole.com/)**: browser games with phones as
  controllers, no install. Splitscreen Club also runs in the browser but uses
  real controllers, so it fits faster games.
- **[Steam Remote Play Together](https://store.steampowered.com/remoteplay)**:
  plays your existing Steam couch games with friends online. Splitscreen Club
  focuses on the couch itself and on switching between games without setup;
  it can sit next to Steam.
- **[Parsec](https://parsec.app/)**: streams your whole desktop to friends.
  Good for any game, but you manage launching and controllers yourself.

## Open protocol. Open source.

The local runtime works without an account or cloud service. You can run it,
change it and add your own games.

Splitscreen Club runs each game as a separate process. The host tells it when to
prepare, start, pause, resume and release a session. The game owns its rules,
score screen and subsequent rounds. Players choose when to switch games.

Use the [Rust SDK](crates/gamenight-sdk), [Godot SDK](sdk/godot),
[Unreal plugin](sdk/unreal), [C/C++ SDK](sdk/c), or implement the
[JSON protocol](docs/protocol.md) directly.
The [JavaScript example](examples/tiny-game.mjs) is a small reference.

Start with the [integration guide](docs/integrating-your-game.md).
Automated checks cover the game lifecycle; test controller input, sound and
window focus on each platform you ship. Profile colours and drawn faces are
separate capabilities.

## Build from source

Install stable Rust and Python 3. Windows builds need Visual Studio C++ Build
Tools. See [development setup](docs/development.md) for Linux dependencies.

```sh
python scripts/run-local.py --studio --shelf /path/to/games.json
```

The shelf lists your games and their launch commands. Splitscreen Club adds the lobby.
Without a shelf, the script uses a terminal SDK demo for testing the protocol.

Game sources live outside this repository. The Game Room, the lobby every
package ships, is part of [Warp](https://github.com/ontola/warp-game-engine/tree/main/lobbies/game-room).
[The Godot SDK's sample lobby](sdk/godot/lobby), the SDKs, catalog and
integration checks belong here.

The [shared LÖVE package](https://github.com/ontola/gamenight-games/tree/main/love-party) contains one game,
Blast Party. Neon Trails, Volley Trouble and Bubble Buddies are now Luau games in
[Warp](https://github.com/ontola/warp-game-engine/tree/main/games).

[SpaceRacer](https://github.com/joepio/spaceracer) is a standalone Godot 3D hover
racer with three procedural worlds, flight, weapons and 1–4 player split-screen.
Its source, tests and release workflow live in `joepio/spaceracer`.
The [catalog entry](catalog/games/spaceracer.json) pins a Windows ZIP and its SHA-256 checksum
from [GitHub Releases](https://github.com/joepio/spaceracer/releases).
The Splitscreen Club protocol ID is `spaceracer`, including for local debug builds.

```sh
python scripts/fetch-game-sources.py
python scripts/package-love-party.py --output dist/party
```

`game-sources.json` pins the game-source revisions used by CI and release builds.
The fetch command creates sibling `gamenight-games` and `gamenight-mineclonia` checkouts and refuses to
overwrite local changes. For game development, set `GAMENIGHT_GAMES_DIR` to your
working checkout. Commit and push game changes before updating the pin.

The host prepares games in the background. Each game handles its own rounds
and score screen. Use Back/Select to return to the lobby when you want to switch.
On Windows, the current controller backend supports up to four Xbox/XInput
controllers. Other controllers need an XInput-compatible mode or adapter.

For quick changes to the lobby, run `python scripts/run-local.py --godot /path/to/godot`:
it starts the Game Room from source. Set `GAMENIGHT_DEV_WEB_DIR` to the `web`
directory to serve web files directly while you work.

## Contribute

Add a game, improve an integration or report a bug we can reproduce.
[CONTRIBUTING.md](CONTRIBUTING.md) covers setup and checks.

## License

Splitscreen Club's original code is MIT-licensed. See [LICENSE](LICENSE).

What is open and what is not: this repository (host runtime, lobbies, SDKs,
protocol, phone app and website) and the
[Warp game engine](https://github.com/ontola/warp-game-engine) with its games
are MIT and take public issues and pull requests. The hosted service behind
splitscreen.club (accounts, store, developer portal, online rooms) and our
business planning stay closed, because they hold user data and payment
integrations. The runtime works without that service. Report security issues
privately as described in [SECURITY.md](SECURITY.md).
The lobby and vendored dependencies retain their upstream notices.
[THIRD_PARTY.md](THIRD_PARTY.md) lists source revisions and asset credits.

Preview installers are published automatically after CI and packaging checks pass.
See [automatic releases](docs/automatic-releases.md) for the checks and limitations.
