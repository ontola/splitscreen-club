# Player store

The host keeps players' own settings and progress in an embedded
[Atomic Data](https://docs.atomicdata.dev) store (the `atomic_lib` crate,
redb on disk), in `crates/gamenight-store`.

- Windows stores player data in `%LOCALAPPDATA%\Splitscreen Club\store`.
  Existing installations keep `%LOCALAPPDATA%\GameNight\store`.
  Other hosts use `gamenight/store` under `$XDG_DATA_HOME` or `~/.local/share`. Override with
  `GAMENIGHT_STORE`. Test daemons keep everything in memory.
- Each host has its own Atomic agent, a key pair in `agent.secret` next to the
  database, and a private drive. Keep that file private: it signs every change.
- One resource (class `https://splitscreen.club/ns/PlayerGame`) per profile
  and game holds that profile's setting values and saved progress. Changes are
  signed commits, so every record has a history.
- Profiles are the owners the host already uses (`account:<id>` for a signed-in
  player, `local:<id>` for a remembered one). Guests are never stored. Games
  never see the store, the agent or these owners: they get `player_settings`
  and `player_data` for the players in the room, keyed by player id, and a
  per-game `profile_key`.
- Hosts that kept settings in `gamenight/player-settings.json` move them into the
  store on first start and rename the file to `player-settings.json.migrated`.

## On the phone

The app (`mobile/`) has the same store, through `flutter_rust_bridge`:
`mobile/rust` wraps `gamenight-store` and `mobile/rust_builder` (cargokit)
builds it with the APK and the iOS app. It lives in the app's support
directory as `gamenight-store`, with the phone's own agent, and holds this
phone's player's settings per game (owner `me`). `lib/storage/phone_store.dart`
opens it at startup; on first start the settings the phone kept in its
preferences move in. The web app has no store and keeps using browser storage.
After changing `mobile/rust/src/api`, run `flutter_rust_bridge_codegen generate`
in `mobile/`.

## Sync through the cloud's hub

Signed-in players' records follow them between their phone and the hosts
they play on, with Atomic's own sync protocol (`atomic_lib::sync`: version
vectors, Loro merges, so edits made offline on two devices both survive).

- The cloud (`gamenight-internal`, `atomic_hub.rs`) runs the hub at
  `wss://splitscreen.club/atomic/ws`, with its own Atomic store next to
  the cloud database. Every account gets one drive there, owned by the hub's
  agent.
- Devices keep their own key pairs; nobody gets the account's credential.
  The hub lists who may read and write the drive: the account's signed-in
  phones, and a host only while that account holds a seat there.
- A phone registers its agent after signing in (`POST /v1/me/atomic-device`,
  answer: `drive`, `owner` = `account:<id>`, `path`), pulls the drive, moves
  its own `me` records in and syncs after every change and when the app
  opens. Signing out makes it `me` again.
- A host's local web server sends the store's agent (from the daemon's
  `welcome`, overlays only) with each cloud poll as `atomic_agent`; the poll
  answers with `atomic.drives` for the accounts seated there, which reach
  the daemon as `player_store_drives`. The store pulls each new drive, moves
  that profile's local records in, then syncs two seconds after a save and
  every minute. What came in from elsewhere reaches running games as
  `player_settings` / `player_data` (newer revisions only).
- `cargo run -p gamenight-store --example hub_client` tries a store against
  a real hub by hand.

Local profiles (`local:<id>`) and offline hosts never sync; they keep their
records in the host's own drive.

## Save schemas: typed progress per game

A game can describe what it saves with `save_player_data` in
`save-schema.json` next to `gamenight.json`: a JSON Schema (draft 2020-12)
with one object type in `$defs` whose `properties` are the top-level keys of
the saved data. `gamenight-publish.py schema` (and `store`, when the file is
there) sends it to `PUT /v1/developer/games/<id>/save-schema` and writes the
answer to `save-schema.lock.json` (the ontology and property ids; commit it).

- The hub turns the schema into an Atomic ontology for the game
  (`atomic_lib::schema::json_schema`): one content-addressed Property per
  field, in the hub's schema drive, with a `GameSchema` record listing the
  current fields. Every account drive points to that drive
  (`ns/schemas`), so the store syncs it next to the account, at most every
  ten minutes (`Store::sync_hub`).
- With the schema here, the store keeps each known field as its own typed
  property, which Atomic merges per field; keys the schema does not know,
  values that do not fit the type and whole data that is not an object stay
  in the JSON blob (`ns/data`). Games without a schema keep the blob only.
  Games see no difference: they save and load the same JSON.
- A property's identity is its ontology, shortname and datatype, so a
  renamed or retyped field is a new property. A new version must say what
  became of every field the last one had, or the hub refuses it (HTTP 409):
  `"x-gamenight-lenses": [{"from": "wins", "to": "victories", "op": "rename"}]`
  (any Atomic lens op: `rename`, `wrap`, `head`, `map`, `convert`), or
  `"x-gamenight-dropped": ["wins"]`. A field never comes back under an old
  name with another type. Lenses apply when a record is read: data saved
  under the old field shows under the new one, and a save under the new one
  drops the old value, so a host still on the older build reads the new
  value back through the lens.
- Hexstead is the pilot (`played`, `wins`, `bestPoints`).


## Players' own projects (vibecoded Warp games)

A Warp (Luau) game folder can live in a player's drive, so they make it at
home and play it at a friend's (`gamenight-store/src/projects.rs`).

- A project is a `GameProject` resource (owner, `id` and `title` from its
  `game.toml`) with a `ProjectFile` child per file: path and text. Only the
  text a Warp game is made of is kept (`.luau`, `.lua`, `.wgsl`, `.toml`,
  `.json`, `.md`, `.txt`; 512 KB per file, 4 MB and 400 files per project).
  Files gone from the folder are marked removed (an edit syncs; a destroy
  would not).
- Saving: list folders in `gamenight/projects.json` in the user data
  directory, `[{"dir": "C:/dev/my-game", "profile": "account:<id>"}]`. While
  that profile is seated here (its account drive linked), the host checks the
  folder every two seconds and saves what changed; it syncs two seconds later.
- Playing: for everyone seated here, the host writes their projects out under
  `gamenight/project-cache/<profile>/<id>` and puts them on the shelf
  ("A player's own Warp project"), started as `warp <folder>`. Edits that sync
  in are written out again, so a running project hot reloads. When the
  player leaves, their projects leave the shelf (after the round, if one is
  running).
- The Warp runtime comes from `GAMENIGHT_WARP`, else the `warp` executable of a
  Warp game registered in `local-games.json`. Without one, projects stay off
  the shelf (logged).
- Luau runs in Warp's sandbox (no os, io or network); a host only sees the
  drives of people seated there.

### Mods

A mod is a project made from a game the player did not write: their own
copy of a Warp game (Neon Siege for now), which Claude changes while they
play it. The app's Mods page (Menu, next to Assistant) makes, opens, renames
and deletes them.

- The app makes a mod as an empty project with `projectBase` (the game it is
  made of), `<game>-mod-<8 hex>` as its id. A host where the player sits and
  that has that game as a Warp folder (found from its launch: a folder
  argument, the working folder, or `game/` beside `warp.exe`; known by its
  shelf id and its `game.toml` id) fills it with the game's files, with the
  mod's own id and title in `game.toml`.
- On the shelf the mod is `project-<id>-<tag>` (`gamenight-protocol`
  `project::game_id`), with the game's player counts.
- Changes are asked of the Assistant, like any request (Joep: "modden doe je
  met de assistent"); the mod page opens it. While the mod runs, the host
  runs the request with the game's live tools; for the asking player's own
  mod the saving tools stay on (`write_file`, `edit_file`, persisting
  `set_knob`), with 30 steps and ten minutes. The edited files are
  in the project's folder under `project-cache`, which the host saves back
  to the drive every two seconds and before every sync, so what Claude
  changed is in the account and comes along to the next host.
- Renaming rewrites the `title` in the mod's `game.toml` (where a host reads
  the name); deleting marks the project removed. Each change the Assistant made
  to it, with its answer, is kept on the project (`projectChanges`, the last 50).
- The app checks the hub when the page opens; a host syncs about once a
  minute, so a new mod or name can take that long to reach the shelf.

### Make a game

A player's own new game is a mod of a Warp template. "Make a game" sits at
the top of the app's games catalog; its page says what it takes (an
account, AI tokens that run out, a room on a computer with Splitscreen
Club, saving and sharing afterwards), lists the player's own games and
makes a new one: a starting point, a name and optionally what it should be.

- The base is `warp-template-NAME`: `platformer` and `fps` (from `warp
  templates`) and `blank` (the plain starter). A host writes each template
  once with `warp new` into `<data>/gamenight/warp-templates/<build>/NAME`,
  per Warp runtime build, and offers them as bases next to its Warp games
  (`project_bases` in `gamenight-daemon`). A warp from before the game kit
  has no templates and only gives `blank`.
- From there it is a mod: the host fills it, puts it on the shelf ("A
  player's own game, made with the Assistant") and the Assistant builds it
  with the saving tools while it runs. The idea typed when making it is the
  Assistant's first request. The Mods page lists only mods of real games.

### A game's chat

Each of a player's own games and mods has a chat: an atomic_lib `ChatLog`
page that is a child of its `GameProject`, so it syncs with the game
(`gamenight-store` `chat.rs`). Entries are Atomic chat-log entries with
`role` (`user` or `assistant`) and, for an answer, `ok`. The phone writes
both: the question when it is sent to the Assistant, the answer when the
request finishes. The game's page in the app shows the chat.

Every answer that worked is a version. **Back to this version** puts the
files back as they were just before the next message in the chat, from
each `ProjectFile`'s Loro history (`Store::restore_project`), as a new
edit, so going back can be undone. The app writes a note in the chat
before it changes the files. The host where the game runs gets the files
on its next sync and hot reloads them.
