# Third-party sources

## Game Room lobby

The Windows package's lobby is the Warp Game Room (`lobbies/warp-game-room/game-room.exe`),
built from Ontola's own Warp engine (on macOS as the "Splitscreen Club Game Room" helper). The Godot
version it was ported from was removed in December 2026. The Game Room's fonts (Bungee, Outfit) keep their SIL Open Font
License notices in `web/fonts` (`OFL-Bungee.txt`, `OFL-Outfit.txt`). Packages carry these notices in
`notices/game-room`.

The Clubhouse lobby (`crates/lobby`, derived from Fish Folk: Jumpy, with the
vendored Bones framework and `bevy_gilrs`) was retired in October 2026; its
notices and media credits remain in the repository history.

## Bevy demo

`sdk/bevy/demo/assets/fonts/Outfit-700.ttf` (Outfit, SIL Open Font License 1.1,
`OFL-Outfit.txt` next to it) is embedded unchanged in the Star Catch demo. Its
sounds are synthesised in code.

## Fonts for catalog artwork

`scripts/fonts/FairfaxSM.ttf` (Kreative Software, SIL Open Font License 1.1,
`scripts/fonts/FairfaxSM.ttf.license.txt`) is used unchanged by
`scripts/build-catalog-art.py`.

## Windows binary distributions

Windows packages include the Microsoft Visual C++ Runtime DLLs from the build
machine's licensed Visual Studio redistributable directory, under Microsoft's
license terms. These files are not part of Splitscreen Club's MIT-licensed source.
`notices/msvc-runtime.txt` in each package identifies the runtime version.
See Microsoft's [redistribution documentation](https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files).
The app-local copies must be refreshed through Splitscreen Club releases when Microsoft
updates the runtime; they are not maintained by Windows Update.

The separately downloaded, pinned LOVE distribution includes its own runtime libraries and license
notices.
