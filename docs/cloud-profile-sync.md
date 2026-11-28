# Optional managed profile synchronization

The local editor remains independent. The host registers with
`https://splitscreen.club` by default so the website can find the room.
Set `GAMENIGHT_CLOUD_URL` to use another HTTPS Splitscreen Club service origin, or
`GAMENIGHT_OFFLINE=1` to disable cloud registration and polling explicitly.
No inbound Internet port is required. Local play remains available when the
service cannot be reached.

The host registers an ephemeral capability and reports occupied seats every three
seconds. A scanned local sign-in URL with a seat or player claim redirects to a
five-minute hosted pairing ticket. The signed-in player confirms the controller
before sharing their profile. Subsequent profile revisions are applied only to
that exact player and local unlink revision. Leaving/replacing a seat or unlinking
invalidates its association. The host never receives account login credentials.

API contract: POST `/v1/lobbies/register` returns a bearer capability; authenticated
POST `/v1/lobbies/poll` takes `{seats:[{index,player,revision}]}` and returns profile
updates for paired accounts; POST `/v1/lobbies/ticket` takes `{index}` and returns
an expiring ticket. Browser pairing uses authenticated CSRF-protected account APIs.
The poll response may include `grants` (game id to download token) for paid games
owned by someone seated at the table; missing means none. The host passes the
current set to its daemon, which downloads a granted game with `?grant=<token>`
appended to the catalog URL and treats paid games without a grant as unavailable
on this host. The cloud answers a paid download without a valid grant with HTTP 402.
The relay also carries catalog selections, playlist changes and device-memory
preferences. It does not stream gameplay controls or process purchases. See
[player memory](player-memory.md). The first successful account link establishes
an installation's main player, restored at the pickup door on later launches.
This is a per-device startup preference, not an administrator account.

Current alpha limits: connections expire after two minutes without a heartbeat
and after 24 hours total.

Sign of life (2026-11-25): the poll may carry `idle`, seconds since each seat's
last controller or keyboard input by seat index (the desktop bridge counts from
presence `sleeping` or a paused match; the browser and Android hosts from the
seat's own device). The cloud takes a profile off a seat once its `idle` reached
30 minutes and the account's phone made no room status check in those 30
minutes either; the host gives that player its own look back. The app only
polls in the foreground, so a phone in a pocket is no sign of life. Hosts that
send no `idle` keep profiles until they stop polling. After a cloud restart a
host gets its profiles back only within 5 minutes of its last snapshot; later
it keeps its room code (1 hour) with empty seats. A cloud restart requires scanning a new QR, but not
creating another account. There is no automatic conflict merge: the editor retains
local unsynced work and rejects stale cloud saves. Cloud gallery data is isolated
per account on the same browser.


## Room codes and physical profile pickup

A cloud-enabled host displays a six-character room code. Signed-in players enter
it in the Join dialog to offer their profile without taking a controller seat.
An unlinked local player approaches the matching pickup door and presses Y to
accept the profile. Linked players cannot accept. Pending
profiles expire after five minutes and may be cancelled on the phone.

The outbound relay poll now includes `room_code` and `pending` (opaque pickup ID,
profile and expiry). The native lobby reads these from `/api/player-links` under
`room`. It completes a pickup with a POST to
`/api/room-pickup/{pending}/{player}` on the local web server. This endpoint
requires a loopback peer and `X-GameNight-Local-Pickup: 1`; it is deliberately not
a phone API. The local bridge validates the player and unlinked state, then sends
a capability-authenticated `/v1/lobbies/pickup` request with the full seat identity
and link revision. The cloud consumes the pickup atomically. A successful pickup
wakes a full authenticated poll immediately, preserving discovery and all seats;
the confirmed profile is applied before QR-ticket requests. A slow ticket request
is interrupted for pickup. The normal three-second heartbeat remains for other
changes. Unlink/replacement revision checks still reject stale replies, and failed
claims do not apply the cached pending profile. No account token is delivered to
the host.

Codes last for the host session (at most 24 hours, or until its heartbeat expires).
Cloud restart requires a new code. The cloud limits code attempts to five/minute
and thirty/hour per account, twenty/minute per forwarded client IP and 120/minute
globally. It holds at most eight pending profiles per room. Hosted-service IP
limits assume its backend is reachable only through its trusted reverse proxy.
The existing controller-specific QR flow remains available.

### A seat of its own

When there are more phones than controllers, a waiting phone may play on the
phone alone. It posts `/v1/rooms/phone-seat` (signed in, or with its guest room
token), and its pending entry reaches the host with `"phone_seat": true`. The
host adds a player without a controller (`join_phone_player`), waits until a
poll has reported that player's seat, then completes the pickup with
`/v1/lobbies/pickup` as for a door pickup. No existing character changes hands,
so controller seats keep their physical pickup. If the entry expires or is
cancelled before the pickup, the host removes the player again. On the LAN the
same request is `POST /api/local-room/phone-seat` with `{"profile"}`. Hosts that
predate this leave the phone waiting.
