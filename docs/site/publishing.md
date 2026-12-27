# Publish a game

Reference for steps 4 to 6 of [Share your game](/docs/share): builds, CI, the API, the store page, pricing and review.

Use the [developer portal](/developers) to add your game, upload builds, manage versions, edit your listing and create API keys. Splitscreen Club hosts accepted packages. You keep your own build tools, CI and source repository.

## Where your game's data lives

Keep two things in your repository and let Splitscreen Club production hold the rest:

- `gamenight.json` holds the facts about the game: id, title, tagline, developer, players, round length, tags, emoji, colour, requirements and links. Start it with `"$schema": "https://raw.githubusercontent.com/ontola/gamepad-party/main/catalog/schema.json"` so editors check it.
- `assets/gamenight/` holds the store artwork: `cover.png`, `icon.png`, `gameplay.png` and an optional `screenshots/` folder.
- `preview.json` is the recipe for the five-second gameplay clip. `gamenight-publish.py clip` renders the clip from it and `--publish` uploads it; the clip itself stays out of the repository (see the [store clip guide](/docs/store-clip#keep-the-recipe-not-the-video)).

Builds, the store page, ownership and visibility live in production. `gamenight-publish.py push` (or the GitHub Action) sends builds and `gamenight-publish.py store` sends `gamenight.json` and the media. Do not put store text or media anywhere else. Hosts pick up a stable release from the hosted catalog; a new game needs no entry in the Splitscreen Club repository.

## Prepare a release

From GitHub Actions a new game adds itself: see [Connect GitHub Actions](#connect-github-actions). By hand, sign in to the [developer portal](/developers) and choose **Add your game**. Free games can upload builds right away; ask for integration help from the game's **Help** tab. Existing catalog games need Splitscreen Club to register the correct owner once; matching a game name does not establish ownership.

1. Choose your game, then **Builds**.
2. Enter a version and platform. Upload a ZIP containing your exported executable and assets, or a standalone executable. Alternatively, import a direct HTTPS URL from S3 or another host. URL imports require the filename; signed URLs must remain valid throughout the import and must not redirect.
3. Set the executable path relative to the ZIP root, such as `Game.exe` or `Game.app/Contents/MacOS/Game`. For a bare file, use its filename. Add release notes.
4. After package verification, choose **Use as preview** and [playtest](#playtests) the exact build at real tables, then **Send for review** in the **Review** tab. Once approved, choose **Publish to players**. Every build passes a malware scan before players get it, usually within a few hours; the game's first release also needs a look by Splitscreen Club.

Packages may be at most 512 MiB, with at most 2 GiB extracted from a ZIP. Use a ZIP for executables with DLLs, PCK files or other assets. LÖVE packages need a platform runtime registered by Splitscreen Club. Splitscreen Club copies URL imports into its own storage; gamers never depend on an expiring source URL.

A version identifies immutable bytes for one game and platform. Retrying the same version and checksum returns the same build. Changed bytes require a new version. A game keeps up to 100 builds; when it is full, the oldest previews make room. The newest 20 per platform, builds in a channel, builds sent for review and every build that was ever public stay. Interrupted uploads can be retried. Choosing an older ready build for stable rolls back that platform without uploading again.

Previews are private to the owner, their game-scoped keys and tables with a tester seated. Public releases remain downloadable after rollback so cached catalogs still work. The portal shows upload failures and publishing activity.

## Playtests

Play your preview with real people before it reaches the store. In the portal, open your game's **Playtest** tab and create an invite link. Anyone who opens it and signs in with a Splitscreen Club account becomes a tester; you are always one yourself.

When you or a tester join a Splitscreen Club table with your phone, the host downloads the current preview build and shows it in the lobby under its own title, with "Test build" in its description. Everyone at that table can play it, testers or not. After the game, every phone at the table asks how it went: a thumbs up or down and an optional comment. Answers appear in the **Playtest** tab with the version and the player's name.

Every new preview, from CI or by hand, becomes the playtest build. A new invite link stops the old one from working; testers who joined stay until you remove them. A playtest build stays on a host's shelf until Splitscreen Club restarts, even after the tester leaves. When tables like it, send the build for review.

## Connect GitHub Actions

GitHub Actions publishes without keys or secrets. GitHub signs which repository a
workflow runs in; Splitscreen Club trades that for access to one game, for one hour.

**Approve it once.** Open [Connect GitHub](/developers/connect), signed in to the
developer portal, and approve your GitHub account (`my-studio`) or a single repository
(`my-studio/my-game`). Choose a publisher name there. It is not a secret: the workflow
says it, so a new game is added to your account. An approval covers all your games,
new ones too, until you disconnect it.

**Add the step** after packaging and testing, and give the workflow the
`id-token: write` permission:

```yaml
permissions:
  contents: read
  id-token: write

# ...
- name: Upload to Splitscreen Club
  id: gamenight
  uses: ontola/splitscreen-club@main
  with:
    publisher: my-studio
    game: my-game
    file: dist/my-game-windows.zip
    platform: windows
    entrypoint: Game.exe
    version: ci-${{ github.sha }}-${{ github.run_id }}-${{ github.run_attempt }}
    channel: preview
```

A game that does not exist yet is added from the `gamenight.json` in the workflow's
folder (`manifest:` for another path). A repository that is not approved gets a
message with a link that opens the approval, filled in.

Use `channel: stable` for automated public releases. Until Splitscreen Club has approved
the game, such a build becomes a preview and goes to review by itself; a newer build
takes its place while it waits. After approval every stable run goes live by itself, once its malware scan is clean (the state is `scanning` until then). For a game
with more platforms, push the others with `--no-review`, so the review keeps
to one build.

Only runs on `main`, `master` or a tag can publish, started by a push, release, schedule,
`workflow_run` or by hand. Pull requests never can. Everyone who can push to those
branches can publish, so protect them like you protect a release.

Pin the action to a reviewed commit SHA for reproducible CI. It calculates the checksum, streams the upload, promotes the build and adds a portal link to the Actions summary. Outputs are `build-id`, `sha256` and `portal-url`.

Games that build in one workflow and publish from a second `workflow_run` workflow can call the reusable workflow instead of copying these steps. It only uploads successful `main` or `v*` builds from your own repository:

```yaml
on:
  workflow_run:
    workflows: [Build and release]
    types: [completed]
permissions:
  contents: read
  actions: read
  id-token: write
jobs:
  upload:
    uses: ontola/splitscreen-club/.github/workflows/publish-game.yml@main
    with:
      publisher: my-studio
      artifact: my-game-windows   # artifact uploaded by the build
      game: my-game
      file: my-game-windows.zip   # path inside that artifact
      entrypoint: Game.exe
```

### API keys, for other CI systems

Under **Builds**, **Manage API keys**, create a named key for your game and store it as the secret `GAMENIGHT_API_TOKEN`. It is shown once. A key works for one game and can upload builds and publish releases, so keep it secret. Keys expire after a year by default; you can choose 30 or 90 days, or no expiry. Revoking one works immediately, also during an upload. In GitHub Actions a key still works too: pass it as `token` to the action, or as the secret `GAMENIGHT_API_TOKEN` to the reusable workflow.

### CI pitfalls we hit

- **Every preview needs a new version.** A version identifies immutable bytes,
  so a rebuilt commit cannot reuse `${{ github.sha }}`. Add the run:
  `ci-${{ github.sha }}-${{ github.run_id }}-${{ github.run_attempt }}`.
- **Pin what you publish with.** Pin `ontola/splitscreen-club` actions and
  reusable workflows to a reviewed commit, and check out a pinned copy of
  `scripts/gamenight-publish.py` for the store step. Keep both on the same
  commit, and update them together.
- **Pin and checksum your engine.** Download a fixed Godot version and check
  its SHA-256, in CI and in the export templates.
- **Test the exported build in CI.** Run your lifecycle test against the
  exported game, not only the editor project. Files under an excluded folder
  (such as `tests/`) and raw files outside the include filter are missing
  there, and the game only breaks in Splitscreen Club.
- **Agents often cannot push tags.** Trigger releases with a workflow input
  instead of a tag push.

## Other CI systems and local previews

[Download the Python uploader](/developers/gamenight-publish.py). It requires Python 3.11 or later and no third-party packages. Set `GAMENIGHT_API_TOKEN` in your shell or CI secret environment, then:

```sh
python gamenight-publish.py push --game my-game --file dist/game.zip --platform windows --entrypoint Game.exe --version 1.2.0 --channel preview --changelog "New arenas"
```

Download and verify a native preview without publishing it:

```sh
python gamenight-publish.py preview --game my-game --output .local/preview
```

Point `GAMENIGHT_LIBRARY` at the printed `shelf.json` when running a development host. On Windows the local launcher accepts this file through `-Shelf`. Downloading does not execute the game; start it through Splitscreen Club and test the [lifecycle](/docs/lifecycle). Runtime-based games use the registered LÖVE runtime alongside the `.love` file; the preview catalog includes the runtime checksum and entrypoint.

## Publishing API

Authenticate with `Authorization: Bearer YOUR_API_KEY`. Browser operations use the existing session and CSRF protection. Browser and CI requests use the same release service.

| Endpoint | Purpose |
| --- | --- |
| `POST /v1/developer/games/{game}/builds` | Create or recover an immutable build |
| `PUT /v1/developer/builds/{build}/content` | Stream and verify package bytes |
| `POST /v1/developer/builds/{build}/import` | Copy a direct HTTPS URL into Splitscreen Club |
| `GET /v1/developer/builds/{build}` | Read state, checksum, size and processing error |
| `POST /v1/developer/games/{game}/releases` | Promote a ready build to preview or stable |
| `POST /v1/developer/games/{game}/review` | Send a build for review: `{"build":"BUILD_ID"}` |
| `POST /v1/developer/github/key` | Trade a GitHub Actions identity token for a one-hour key |
| `GET /v1/developer/games/{game}/preview-catalog` | Get your private preview manifest |
| `GET /v1/game-catalog` | Get public game updates |

Create a build with:

```json
{
  "version": "1.2.0",
  "platform": "windows",
  "filename": "game.zip",
  "entrypoint": "Game.exe",
  "sha256": "YOUR_64_HEX_SHA256",
  "changelog": "New arenas"
}
```

The response contains `id` and `state`. Upload to the content endpoint, or import with `{"url":"https://your-storage.example/game.zip"}`. For imports the expected checksum is optional; Splitscreen Club always records the actual checksum. Promote with `{"build":"BUILD_ID","channel":"preview"}`. Build states are `awaiting_upload`, `uploading`, `ready` and `failed`; release results are `preview_ready` or `live`. Invalid input returns 422, immutable-version conflicts return 409, and invalid/revoked keys return 401. Retry network failures using the same version and package.

## Catalog updates

New desktop builds refresh the trusted HTTPS publishing catalog in the background at launch and every 15 minutes. Downloads are checksum-verified and extracted into separate version directories. The shipped catalog and last valid cached update keep offline play available. Updates download during play; existing shelf entries keep their launch path until the next Splitscreen Club launch. Restart Splitscreen Club to activate updates. Failed downloads leave the previous installed version available.

Store metadata and artifact hashes use the promoted release. Uploads do not inherit old certification. Package verification checks hashes, ZIP safety and the entrypoint; it does not execute uploaded code or certify gameplay. Test controllers, player joining/leaving, return to lobby and continuous rounds against the actual release.

The first public release requires distribution approval. Subsequent updates can use the same approved game and publish-scoped key. **Store page** edits update title, description, player counts and website without rebuilding the app. Choose **Free** or **Paid**. Selling opens to the first developers soon. You set a price from €0.99 to €100 including VAT and keep 85% after VAT. Splitscreen Club is the seller and handles checkout, VAT, receipts and refunds; your share goes to your Stripe account with every sale. Players buy once, and one owner unlocks the game for the whole couch. Refunds are automatic within 14 days for buyers who played less than 2 hours. Ask about it from the portal's **Earnings** page.

Private repository access, AI-assisted code processing and game distribution each need agreement. Sharing a repository does not grant permission to distribute the game. Listing is free.

## Required gameplay video

Before publishing to players, upload a **five-second gameplay video** on the
Store page and save. Use MP4 or WebM, up to 32 MiB. It appears first and loops
silently; reduced-motion and data-saving preferences keep playback manual.
Screenshots, cover art and YouTube links are optional extras. A YouTube link does
not replace the gameplay clip. Drafts and private preview builds need no media.

Splitscreen Club measures the uploaded file on the server. It accepts 4.9–5.1 seconds
for frame and container rounding, and rejects unreadable or longer videos.
A live game must keep a clip: use **Replace gameplay video**, then save.
Show real gameplay and check the loop on a phone. Follow the
[gameplay preview guide](../gameplay-previews.md); duration validation does not
establish that the footage is good or representative.

### From the command line or CI

One command fills the store page. In GitHub Actions it needs no key, and adds
the game when it is new; elsewhere set `GAMENIGHT_API_TOKEN`:

```sh
python3 gamenight-publish.py --publisher my-studio store
```

Run it in your game's folder. It reads `gamenight.json` (title, tagline,
developer, players and what they play with, tags, round length, open beta,
hidden, links) and uploads what it finds in
`assets/gamenight/`:

| File | Becomes |
| --- | --- |
| `preview.mp4` or `preview.webm` | the five-second gameplay clip (prefer `clip --publish` from a recipe) |
| `preview.jpg` | the clip's poster |
| `cover.png` | portrait cover |
| `icon.png` | square icon |
| `gameplay.png` | TV screenshot, and the gallery image when there is no `screenshots/` folder |
| `screenshots/*.png` | gallery images, in name order |

Use `--manifest`, `--media`, `--video`, `--cover` (and so on) or a repeated
`--image` for other paths. Rerunning with the same files reuses the uploads and
costs no media quota. Pricing is never changed from the command line.

The script uses two endpoints, which accept a publish key or an owner session:

1. `POST /v1/developer/games/{game}/uploads` with the raw file bytes. The response
   contains `url` and `kind`. Invalid video returns `422` with an explanation.
   Uploading the same bytes again returns the same `url`.
2. `PUT /v1/developer/games/{game}/store` with any of `title`, `tagline`,
   `players_min`, `players_max`, `keyboard`, `mouse`, `shared_keyboard`,
   `play_with`, `min_phones`, `tags`, `match_minutes`, `beta`, `hidden`, `homepage`, `source`,
   `cover`, `icon`, `screenshot`, `video`, `poster` and `images` (up to 9 URLs).
   Fields you leave out stay as they are, so end an open beta with
   `"beta": false`; `"hidden": true` keeps the game playable in rooms but out
   of the store list, and `"hidden": false` lists it again; an empty string removes artwork or a link. `video` replaces the gameplay clip and `images` replaces the gallery
   images; YouTube trailers added in the portal are kept. The response says
   whether `preview_ready` is true.

The portal editor uses `PUT /v1/developer/games/{game}` with the full listing,
pricing and a `media` array. `GET /v1/developer/games/{game}` includes
`media.preview_ready` and `media.required_duration`. A stable release returns
`422` if no verified gameplay clip is saved. Existing approved clips remain valid.

Send the usual CSRF header for cookie authentication. Pasting an external video
URL or setting `duration: 5` yourself does not verify it, and a clip uploaded for
another game cannot satisfy this game's requirement.


### Saved progress

If your game saves progress with `save_player_data`, describe it in `save-schema.json` next to `gamenight.json`: a JSON Schema with one object type in `$defs`, one property per top-level key. `store` sends it along (or run `gamenight-publish.py schema`) and writes `save-schema.lock.json`; commit both. Players' progress is then kept field by field and merges cleanly between their devices. When a later version renames or retypes a field, say so in the schema with `"x-gamenight-lenses": [{"from": "wins", "to": "victories", "op": "rename"}]` or `"x-gamenight-dropped": ["wins"]`, otherwise the upload is refused. Give a field with a new type a new name. Your game always gets back the same JSON it saved.

## Optional artwork

Use a portrait cover for the next-game display, a square icon for game spines and a gameplay screenshot for the TV. These are separate assets. If artwork is absent, the title remains readable; a random icon is not a substitute for a cover.

```json
{
  "id": "my-game",
  "title": "My Game",
  "cover": "art/cover.png",
  "icon": "art/icon.png",
  "screenshot": "art/gameplay.png"
}
```

This is a local shelf artwork example. Downloadable catalog packages use the manifest format in the [catalog guide](../../catalog/README.md), including platform download hashes and entrypoints.

## Review the exact build

Run the [integration checks](/docs/testing) against the package players will download. Evidence from a different operating system or build does not count for this release. Missing checks remain untested.

The integration rating separates smooth play, player personalisation and optional extras. Faces are checked separately from colours and names. Before your first release someone at Splitscreen Club plays the build and puts it live or sends it back with a message. Later versions only wait for the malware scan.
