# Local character studio API

This opt-in API is intended for trusted LAN devices. See [security scope](../SECURITY.md).
The host configures the daemon address; browser input cannot override it.
The host keeps active links in memory. [Remembered profiles](player-memory.md)
survive a restart and wait for pickup. A host update can also carry the current
room and phone links across the restart.

## Profiles and joining

`POST /api/profiles` stores a profile with `id`, `username` and `avatar`. Optional
`skin_color` defaults to `#f5e9be`. The host tries to honour `preferred_color` for
the player's party colour. `GET /api/profiles/:id` returns the profile or 404.

`POST /api/profiles/:id/join` accepts a JSON object with optional `seat`, `claim`
and `link_revision` fields. A zero-based seat takes precedence over a player ID,
even if the seat is empty. Omit both to add a new player. When updating a
character, send the revision from the current link. It defaults to zero and
changes when a controller is unlinked.

For HTTP 200, check the response's `status` before saving a player ID.

| Status | Meaning |
|---|---|
| `joined` | A new party member was created. Use `player_id` for later edits. Both `claimed` and `seat` are null. |
| `claimed` | The existing character was updated. `claimed` and `player_id` identify that player. `seat` echoes the supplied seat or is null. |
| `no_such_seat` | The requested seat has no player. |
| `already_signed_in` | The profile still holds another character. The response includes that player's ID and seat. |
| `unlinked` | The link revision is stale. Scan the controller's new QR code. |

An unknown profile or target player returns 404. A failed daemon connection
or closed reply stream returns 502. A missed deadline returns 504.

The server waits for `Welcome` before sending changes. A fresh join must first
identify a new player in a party update. Both joins and claims wait for a
single party update showing that player's name, avatar and skin colour together
before recording the link. This check does not confirm the preferred party
colour or acknowledge every command individually.

The connection and each expected reply have two-second deadlines. A six-second
overall deadline covers the exchange, including writes and closing the socket.
A timeout can leave some changes applied. Refresh the session before retrying.
Concurrent fresh joins still identify the new player by comparing party snapshots.

### Playing on the phone alone

`POST /api/local-room/phone-seat` with `{"profile"}` seats a profile that waits
in the local room as a player of its own, holding no controller, and links it.
It answers 204, or 410 when the profile is not waiting. Use it when there are
more phones than controllers; see
[controllers and phones](protocol.md#controllers-and-phones).

### Player session status

`GET /api/profiles/:id/session` reports `linked`, `player_id`, `player_name`,
`link_revision`, zero-based `seat`, `players` count, `current` (game ID, title
and phase), and `next` title. It also reports `waiting`, `remembered` and
`main_player`. A stale binding whose player has left is reported as unlinked.

## Playlist

`GET /api/playlist` returns the playlist snapshot in `playlist`, the current
game ID in `playing` and the upcoming game ID in `next`. Either ID can be null.

To move an entry, send `POST /api/playlist` with the last `playlist` snapshot
as `expected` and zero-based indices `from` and `to`. To remove an entry, send
`from` and `"remove": true` without `to`. An invalid edit returns 400. A stale
snapshot returns 409. A successful edit returns the updated view, which may
include new autoplay entries.

## Room controls for linked phones

These endpoints act as the party member a profile is bound to, so a phone can
only act as the character it drives. The phone sends its profile ID, never a
player ID. A profile that is not bound to a seated player gets 403.

`GET /api/games?profile=<id>` lists the host's games as `{"games": [...]}`,
each with `id`, `title`, `selectable`, `state` (such as `available` or
`downloading`) and a nullable `failure` hint. A game can appear in the list
even when the current mix of controllers and phones cannot play it. Queue
requests check availability again. The response omits launch details.

`POST /api/playlist/queue` with `{"profile", "game"}` adds a selectable game to
the end of the queue without starting or interrupting play. It answers with the
same playlist view as `GET /api/playlist`, or 409 when the host cannot play the
game.

`POST /api/playlist/next` with `{"profile", "game", "start"}` makes a
selectable game the next one up, so it starts loading. With `"start": true` it
also ends the current game as soon as the new one has loaded, like the party
choosing Next. The host confirms that the requested game is playing or that
its start is pending. The response contains the playlist view. A selection
that the host cannot confirm returns 409.

`GET /api/settings?profile=<id>` returns the match settings of the active or
warm game; add `&game=<id>` to ask for that game. The answer has `game`,
`instance` (the session), `revision`, `can_undo` and a `settings` map of
`toggle`, `number` and `choice` controls with their current `value`. It returns
`null` when that game declared none.

A game that is not active or warm (still in the queue) answers too when the
host knows its settings: because it ran earlier tonight, or on an earlier night
on this computer (the host remembers declared settings in
`gamenight/game-settings.json`). That answer has `"waiting": true` and the nil
session `00000000-0000-0000-0000-000000000000` as `instance`. Changes made
against it wait in the night's state and reach the game when it loads.

`POST /api/settings` with
`{"profile", "game", "command": {"action", "instance", "expected_revision", "values"}}`
sends a [`control_settings`](protocol.md#atomic-settings-batches) batch as the
profile's player. `game` is optional for the active or warm game and needed
for a waiting one. `action` is `set`, `undo` or `keep`. Success returns the
settings afterwards. A stale revision, an invalid value or a session that ended
returns 409 with `{"error": "..."}` naming the daemon's reason.

### Personal settings and game actions

`GET /api/player-settings?profile=<id>` returns only that player's settings
for the active or warm game. Add `&game=<id>` to select one of those sessions.
The response is `null` if there are no personal settings for that player.
`POST /api/player-settings` with `{"profile", "game", "key", "value"}` updates
one setting and returns the personal controls once the host shows that value.
Personal settings are separate from the shared controls at `/api/settings`.

`GET /api/actions?profile=<id>` returns `game`, `title` and `actions` for the
active, connected game, or `null` when no buttons are available.
`POST /api/actions` with `{"profile", "game", "key"}` presses a button as the
linked player. Refused changes and actions return 409 with an `error` message.
