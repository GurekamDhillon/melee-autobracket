# autobracket HTTP API

This is the complete contract between an autobracket server and the programs that talk to it:
the reference client (`autobracket-client`), the admin CLI (`autobracket admin`), the external
verifier (`autobracket verify-worker`), and any client written elsewhere. Everything a request
or response carries is listed here. The JSON shapes are those of the `proto` crate
(`crates/proto/src/types.rs`, `crates/proto/src/ruleset.rs`,
`crates/proto/src/ingame.rs`); every JSON example below marked
`checked` is decoded into that type and re-encoded by a test (`crates/proto/tests/api_doc.rs`),
so the examples cannot drift from the code. The worked signing example is checked by the same
test.

Contents:
1. [Conventions](#1-conventions)
2. [Signing a request](#2-signing-a-request)
3. [Limits](#3-limits)
4. [Routes](#4-routes)
5. [Types](#5-types)
6. [What a player's client does](#6-what-a-players-client-does)
7. [Round names](#7-round-names)
8. [Accounts and in-game client](#8-accounts-and-in-game-client)
9. [Card pages and clips](#9-card-pages-and-clips)
10. [Highlights](#10-highlights)

## 1. Conventions

- **Transport.** The server speaks plain HTTP/1.1. Run it behind a TLS reverse proxy for any
  public deployment: room codes and invite codes cross the wire, and `Next` (relay address,
  room code, stocks, timer) feeds the game's command line. Behind a proxy every request arrives
  from the proxy's address, so the server is configured to trust that one address and nothing
  wider, for example `trusted_proxies = ["10.203.47.1/32"]`, the pinned gateway of
  `deploy/docker-compose.yml` (see [Limits](#3-limits)).
- **Bodies.** Request and response bodies are JSON (UTF-8), except a replay upload's request
  body and a replay download's response body, which are the raw `.slp` bytes
  (`application/octet-stream`). The server does not look at `content-type` on requests.
- **Paths.** Ids in paths are decimal integers (`{event}`, `{set}`, `{id}`, `{n}`, `{slot}`);
  `{old_key}` is 64 lowercase hex characters; `{tag}` is a player tag, matched in any case
  (tags are unique regardless of case).
- **Set ids** are the bracket's own set ids, starting at 0. **Slots** are 0 (the host, the
  bracket's upper slot) and 1 (the guest). `wins` and `scores` are `[slot 0, slot 1]` unless
  stated otherwise.
- **Times** are unix seconds.
- **Errors.** Every error response, from any route, has a JSON body
  `{"error": "<human-readable message>"}`, sometimes with more keys (sign-up's 403 adds
  `"accepted"`). This includes signature failures, unknown routes (404), wrong methods (405),
  malformed paths and queries (400), oversized bodies (413), body timeouts (408) and the rate
  limit (429). Messages are for people; act on the status code. The exception is an error the
  HTTP layer produces before a request is parsed at all (a malformed request line, oversized
  headers, or headers that do not arrive in time): that answer is not JSON, or the connection
  is simply closed.

| Status | Meaning |
|---|---|
| 400 | The request is malformed: body, path, query, or a value out of range. Do not retry unchanged. |
| 401 | The signature headers are missing or malformed, the clock is off, the signature is wrong, or the nonce was used. |
| 403 | Signed correctly, but the key may not do this (not registered, not the organiser, not in this set, not the host). |
| 404 | No such event, set, queue item, job or replay; or no such route. |
| 405 | The route exists but not with this method. |
| 408 | The request body did not arrive in time. |
| 409 | The request is valid but the state does not allow it now (see each route). |
| 413 | The body is larger than the route accepts. |
| 429 | Rate limited. `retry-after` (and `x-ratelimit-after`) give the seconds to wait. |
| 500 | Server fault; the cause is in the server's log. Retrying later is safe. |

## 2. Signing a request

There are no accounts or passwords. A participant is an Ed25519 key pair; the public key is
their identity. Every route except the public ones (`GET /`, `GET /events/{id}`,
`GET /schedule`, `GET /history`, `GET /players`, `GET /players/{tag}`, `GET /assets/fonts/{file}`, `GET /moonwalk`, `GET /assets/moonwalk.wasm`, `GET /assets/stats_engine.wasm`, `GET /models/{file}`, `GET /v1/events`, `GET /v1/events/{id}`, `GET /v1/history`,
`GET /v1/players`, `GET /v1/players/{tag}`, `GET /live/{event}/{set}`, `GET /v1/live`, `GET /v1/live/{event}/{set}`) must be signed with four headers:

| Header | Value |
|---|---|
| `x-ab-key` | The signer's 32-byte Ed25519 public key, 64 hex characters (lowercase recommended). |
| `x-ab-time` | The signer's clock, unix seconds, decimal. |
| `x-ab-nonce` | 16 random bytes, 32 hex characters, fresh for every request. |
| `x-ab-sig` | The 64-byte Ed25519 signature of the canonical string, 128 hex characters. |

**The canonical string** is five lines joined by a single `\n` (byte 0x0A), with no trailing
newline:

```text
METHOD
PATH_AND_QUERY
TIME
NONCE
BODY_SHA256
```

- `METHOD` is the request method in upper case (`GET`, `POST`, `DELETE`).
- `PATH_AND_QUERY` is the request target exactly as sent in the request line: the path and,
  if present, `?` and the query string, byte for byte as the client sends them (no scheme, no
  host, no normalisation). `/v1/me/next?event=1` signed and `/v1/me/next?event=2` sent is a 401.
- `TIME` and `NONCE` are the header values, exactly as sent.
- `BODY_SHA256` is the lowercase hex SHA-256 of the request body bytes; for an empty body it is
  `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`.

The signature is plain Ed25519 (RFC 8032, no pre-hashing, no context) over the canonical
string's bytes. The server verifies it strictly (`verify_strict`: no small-order keys, no
non-canonical signatures).

**Clock skew.** `x-ab-time` must be within 120 seconds of the server's clock, in either
direction. Otherwise the answer is 401
`{"error":"clock skew: your clock differs from the server's by more than 120 seconds"}`.

**Nonces.** The server remembers each `(key, nonce)` it accepted for 300 seconds, which is
longer than any signed time stays acceptable (240 seconds), so a captured request cannot be
replayed: the same nonce again is 401 `{"error":"nonce already used"}`. A nonce is recorded
only once the signature has verified. Use a fresh random nonce for every request, including
retries (a retry is a new request).

**Order of checks.** The server checks, in this order, and answers with the first failure:

1. All four headers are present as visible ASCII (else 401 `missing signature headers`; a
   header value with any other byte counts as missing) and well formed:
   hex of the right lengths, the key a valid Ed25519 point, the time an integer (else 401
   `malformed signature headers`).
2. The time is within the skew window (else 401 `clock skew: …`).
3. The key holds the role the route needs (else 403): a registered player for player routes
   (`key is not registered`), a key in the server's `to_keys` for organiser routes
   (`not a tournament organiser`), a key in `verifier_keys` or `to_keys` for verifier routes
   (`not a verifier`). Registration (`POST /v1/players`) accepts any key.
4. The body: a declared `content-length` over the route's limit is 413 at once; otherwise the
   body is read, up to the limit (else 413 `request body too large`) and within the time
   limit (else 408 `request body not received in time`).
5. The signature, over the full body (else 401 `invalid signature`).
6. The nonce (else 401 `nonce already used`).

Steps 1-3 happen before any of the body is read, so a request from a key that may not use the
route costs the server nothing but its headers.

**Worked example.** The secret key below is the RFC 8032 test key 1; never use it for
anything real. Signing this registration request:

<!-- signing-example -->
```text
secret key   9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60
method       POST
path         /v1/players
time         1763200000
nonce        000102030405060708090a0b0c0d0e0f
body         {"tag":"Maple","invite":null}
body sha256  ad310a7435acf776acb2fee13ad1e626e75ea3084bbd7b203981905f9baf26cb
x-ab-key     d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a
x-ab-sig     e51aa145eb7c2e247a9fb027a2cbd2d222e183115c61c91352bdba242e9820649ef6b058dcccbf212cc528f80e8bc017adbe5e3434bc01436f238957da362a0b
```

The canonical string signed (five lines, no trailing newline):

<!-- signing-canonical -->
```text
POST
/v1/players
1763200000
000102030405060708090a0b0c0d0e0f
ad310a7435acf776acb2fee13ad1e626e75ea3084bbd7b203981905f9baf26cb
```

The request on the wire (the body is the 29 bytes shown, no trailing newline):

```http
POST /v1/players HTTP/1.1
host: bracket.example.org
content-type: application/json
content-length: 29
x-ab-key: d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a
x-ab-time: 1763200000
x-ab-nonce: 000102030405060708090a0b0c0d0e0f
x-ab-sig: e51aa145eb7c2e247a9fb027a2cbd2d222e183115c61c91352bdba242e9820649ef6b058dcccbf212cc528f80e8bc017adbe5e3434bc01436f238957da362a0b

{"tag":"Maple","invite":null}
```

(A real server would refuse this exact request today as clock skew: its time is in 2025.)

## 3. Limits

| What | Limit |
|---|---|
| Request body, every signed route except replay upload | 64 KiB (65536 bytes) |
| Request body, replay upload | `max_replay_bytes` (default 16 MiB, 16777216 bytes) |
| Time for the request body to arrive | 30 s; 120 s for a replay upload (else 408) |
| Time for the request line and headers to arrive | 30 s, after which the connection is closed |
| Idle keep-alive connection | closed after 30 s without a new request |
| Connections served at once | `max_connections` (default 4096); more wait to be accepted |
| Requests per client | `rate_per_sec` sustained (default 20), `rate_burst` in a burst (default 40), on every route including the public ones; over it, 429 |
| Clock skew | 120 s either way |
| Nonce memory | 300 s |

**Who counts as one client for the rate limit.** The TCP peer's address, except when the peer
is inside one of the server's `trusted_proxies` CIDRs: then the client is the right-most
address in `X-Forwarded-For` that is not itself a trusted proxy (each proxy appends the address
it received the request from, so anything further left is the client's own claim and is
ignored). Without `trusted_proxies`, `X-Forwarded-For` is ignored entirely, so a client cannot
escape its bucket by sending one. IPv6 clients are counted per /64 (one subscriber usually
holds a whole /64). Behind a reverse proxy, set `trusted_proxies` to the single address the
proxy's connections arrive from, otherwise every client shares the proxy's single bucket: for
example `trusted_proxies = ["10.203.47.1/32"]` (the pinned gateway of
`deploy/docker-compose.yml`, with the proxy on the host) and in nginx
`proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;`. Never put a range in
`trusted_proxies` that contains any client's address: every trusted entry is skipped in the
walk from the right, so such a client gets the entry to its left believed, which is one it
wrote itself. The README's "TLS and reverse proxies" section gives the reasoning and the
address to trust in each setup.

A client polling `GET /v1/me/next` every 2 seconds uses 0.5 requests per second.

**Text fields.**

| Field | Rule |
|---|---|
| tag | 2-16 characters of `A-Z a-z 0-9 _`; unique regardless of case (`Maple` and `MAPLE` are one tag) |
| `engine_build`, `x-ab-build` | at most 64 printable characters |
| event name | at most 80 printable characters |
| event `description` | at most 280 printable characters; empty or whitespace is stored as null |
| event `starts_at` | unix seconds, 0 to 4102444800 |
| no-show `detail` | at most 200 printable characters |
| room code | 4 characters of `A-Z 0-9` (a relay room); or, only where the server sets `allow_direct_connect`, `HOST:PORT` (host 1-253 characters of `A-Z a-z 0-9 . -`, port 1-65535) |

"Printable" excludes control characters and the Unicode line and paragraph separators.

## 4. Routes

Who may call: **public** (no signature), **any key** (any valid signature), **player** (a
registered key), **organiser** (a key in `to_keys`), **verifier** (a key in `verifier_keys` or
`to_keys`). Every signed route can also answer 401 (signature), 403 (role), 408, 413 and 429 as
described above; the tables list the other statuses.

| Method | Path | Who | Request body | Success | Other statuses |
|---|---|---|---|---|---|
| GET | `/` | public | — | 200 HTML landing page (live now, next up, latest results) | — |
| GET | `/events/{id}` | public | — | 200 HTML bracket page; `{id}` is decimal digits as written | 400 (a sign, an escape or anything else), 404 |
| GET | `/live/{event}/{set}` | public | — | 200 HTML live view of the set's current game (display only) | 400 |
| GET | `/stream` | public | — | 200 HTML stream page | — |
| GET | `/schedule` | public | — | 200 HTML schedule page | — |
| GET | `/history` | public | — | 200 HTML history page | — |
| GET | `/players` | public | — | 200 HTML players index | — |
| GET | `/players/{tag}` | public | — | 200 HTML player profile; `{tag}` matches in any case | 404 no such player |
| GET | `/assets/fonts/{file}` | public | — | 200 `font/woff2`, one of the page's fonts | 404 |
| GET | `/moonwalk` | public | — | 200 HTML Moonwalk page: replays read and summed in the browser by the stats engine; as an engine page its CSP adds `'wasm-unsafe-eval'` and `worker-src blob:` | — |
| GET | `/assets/moonwalk.wasm` | public | — | 200 `application/wasm`, the same bytes as `/assets/stats_engine.wasm` (the old address, for open tabs and cached pages) | — |
| GET | `/assets/stats_engine.wasm` | public | — | 200 `application/wasm`, the stats engine the recap and Moonwalk pages run | — |
| GET | `/v1/stream` | public | — | 200 `StreamInfo` | — |
| GET | `/v1/events` | public | — | 200 `[EventSummary]` | — |
| GET | `/v1/events/{id}` | public | — | 200 `EventView` | 400, 404 |
| GET | `/v1/history` | public | — | 200 `[EventResult]`, complete events, newest first; `?limit=N` (1–100) keeps the newest N, default every one | 400 `limit` outside 1–100 |
| GET | `/v1/players` | public | — | 200 `[PlayerSummary]`, every registered player, by tag ignoring case | — |
| GET | `/v1/players/{tag}` | public | — | 200 `PlayerProfile`; `{tag}` matches in any case | 404 no such player |
| POST | `/v1/players` | any key | `RegisterReq` | 201, empty | 400 tag or body; 403 invite missing, unknown or used; 409 key already registered, tag taken |
| POST | `/v1/players/slippi` | player | `SlippiCodeReq` | 204, empty | 400 code not shaped like `ABCD#123`; 409 another player has that code |
| POST | `/v1/events/{id}/entrants` | player | `SignupReq` | 201, empty | 400; 403 `{"error":"engine build not accepted","accepted":[…]}`; 404; 409 not in sign-up, already entered, event full (1024) |
| GET | `/v1/me/next?event={id}` | player | — | 200 `Next` | 400; 404 no such event |
| POST | `/v1/sets/{event}/{set}/room` | player, host (slot 0) of the set | `RoomReq` | 204, empty | 400 bad code, or a direct-connect code where not allowed; 403 not in the set, or not the host; 404 no such set; 409 set not `ready`, or a game of the set is uploading (with an upload) or being judged |
| POST | `/v1/sets/{event}/{set}/no-show` | player of the set | `NoShowReq`, or empty (a `no-show` with no note) | 204, empty | 400; 403; 404; 409 set not `ready` (or already in review), a game is uploading or being judged, or (kind `no-show` only) the room code was posted less than `no_show_grace_secs` ago |
| POST | `/v1/sets/{event}/{set}/games/{n}/replay` | player of the set | the `.slp` file's bytes; header `x-ab-build` optional | 202 stored; 200 this exact file was already stored for this slot | 400 not a readable replay, bad `x-ab-build`; 403; 404; 409 `n` is not the current game, a different file is stored for this slot, the game no longer takes uploads, the set is not in play; 413 |
| GET | `/v1/sets/{event}/{set}/games/{n}/live` | player, host (slot 0) of the set | — (a WebSocket upgrade, signed with an empty body) | 101, the live relay ingest | 403 not the host; 404 no such set, or `live_relay` off; 409 set not `ready`, or `n` not the current game |
| GET | `/v1/live` | public | — (`?event={id}` optional) | 200 `[LiveInfo]` | — |
| GET | `/v1/live/{event}/{set}` | public | — (a WebSocket upgrade) | 101, the set's live messages | 404 nothing streamed for the set, or `live_relay` off; 503 too many viewers (64 per set) |
| POST | `/v1/admin/events` | organiser | `EventCreateReq` | 201 `EventSummary` | 400 |
| POST | `/v1/admin/events/{id}/start` | organiser | ignored (send `{}`) | 200 `EventView` | 404; 409 already started, fewer than 2 entrants |
| POST | `/v1/admin/events/{id}/schedule` | organiser | `EventScheduleReq` | 204, empty; replaces both fields, an omitted or null field clears it | 400; 404 |
| DELETE | `/v1/admin/events/{id}/entrants/{tag}` | organiser | — | 204, empty; only while the event is in sign-up; later seeds shift down; `{tag}` matches in any case | 400 bad path; 404 no such event, or no such entrant; 409 event not in sign-up |
| POST | `/v1/admin/invites` | organiser | ignored (send `{}`) | 201 `{"code":"<12 characters A-Z 2-7>"}` | — |
| GET | `/v1/admin/queue` | organiser | — | 200 `[QueueItem]`, open items, oldest first | — |
| POST | `/v1/admin/queue/{id}/resolve` | organiser | `Resolve` | 204, empty | 400 bad slot; 404; 409 already resolved, set already decided, no entrant in that slot |
| POST | `/v1/admin/players/{old_key}/rekey` | organiser | `RekeyReq` | 204, empty | 400; 404 no such player; 409 new key already registered |
| GET | `/v1/quarantine` | organiser | — | 200 `[QuarantineItem]`, oldest first | — |
| GET | `/v1/quarantine/{id}/replay/{slot}` | organiser | — | 200 the `.slp` bytes | 400; 404 no such replay, file missing |
| POST | `/v1/verify/claim` | verifier | ignored | 200 `VerifyJob`; 204 none waiting | — |
| GET | `/v1/verify/jobs/{id}/replay` | verifier | — | 200 the `.slp` bytes | 400; 404 |
| POST | `/v1/verify/jobs/{id}/result` | verifier | `VerifyResult` | 204, empty | 400; 404; 409 job not claimed |

Notes on individual routes:

- **`GET /v1/me/next`** answers only about the signer, and gives the room code only to the two
  players of the set. See [Next](#next) and [section 6](#6-what-a-players-client-does).
- **Room code.** Posting a code replaces any earlier one; the first upload of a game clears it
  (so a guest never joins a stale room), as does the set going to review.
- **Replay upload.** The body is the whole `.slp` file. `x-ab-build` is the uploader's engine
  build string, kept with the upload for the organiser; it is not signed and not trusted. An
  identical re-upload answers 200, so retrying an upload whose answer was lost is always safe.
  A game is judged once both players' files are in, or `upload_timeout_secs` (default 120)
  after the first one. Uploads are accepted while the set is `ready`, and also while it is in
  review for no other reason than `no-show`, `stalled` or `client-failure`: the game was perhaps
  played after all, so its replays are taken and judged as evidence for the organiser, but they
  never count (the server stores the verdict and voids the game). One such game per review;
  once it has been judged, further files for it are 409.
- **No-show.** `kind` is `"no-show"` (the opponent never joined; the default) or
  `"client-failure"` (the reporter's own client could not complete a game). The set goes to
  the organiser with that reason and to review. A `no-show` is refused for
  `no_show_grace_secs` (default 90) after a room code is posted, because the guest may still be
  joining; `client-failure` has no grace period.
- **Resolve.** `Award` gives the set to `slot`; `Replay` reopens the set at the same game number
  (wins unchanged); `Dq` disqualifies the entrant in `slot` from the event (every set they are
  or will be in is awarded to the opponent).
- **Verifier routes** are for `autobracket verify-worker` (external verifier mode). A claim
  not answered within 300 s is offered again.
- **Admin CLI commands** that use these routes include `autobracket admin quarantine get ID
  SLOT --out FILE` (it downloads `GET /v1/quarantine/{id}/replay/{slot}`).

- <a id="live-relay"></a>**Live relay** (display only; `docs/design/live-relay.md` is the wire
  format). During a game the host's engine opens the ingest WebSocket at the `live_path` from
  `Next` and streams the game's Slippi event bytes as finalised. The server checks the signature
  and the four refusals above before switching protocols, answers `connect_request` with
  `connect_reply` (the cursor after the last message it stored), records skipped cursors as gaps,
  and closes an older connection when a newer one for the set arrives. Viewers (the bracket
  page's `/live/{event}/{set}`) dial `GET /v1/live/{event}/{set}` and receive the current game's
  head (everything before its first frame), its last 600 messages, then every message as it
  arrives: the ingest's `start_game`, `game_event` (`payload`, base64 event bytes) and `end_game`
  objects, each with `cursor` and `game_no`. Nothing in the live stream is ever used for a
  verdict, a result or a dispute; it is held in memory only. `LiveInfo`: `event_id`, `set_id`,
  `game_no`, `ended`, `started_at`, `messages`, `event_bytes`, `gaps`, `viewers`.

## 5. Types

Enums are encoded the serde way: a variant without data is a JSON string (`"Waiting"`); a
variant with data is an object with one key, the variant name (`{"Review":{"event_id":1,"set_id":3}}`,
`{"Illegal":"banned stage"}`). Struct fields are always present in responses; `null` means
absent. In requests, a field marked optional may be left out.

### RegisterReq

| Field | Type | |
|---|---|---|
| `tag` | string | see [Limits](#3-limits) |
| `invite` | string or null | required when the server sets `require_invite` |

<!-- checked: RegisterReq -->
```json
{"tag": "Maple", "invite": "ABCDEFGHJKLM"}
```

### SlippiCodeReq

Sets (or changes) the Slippi connect code of the signing key's player. The server stores it
upper case with an ASCII `#`; 1 to 8 letters or digits, `#`, 1 to 6 digits. A code belongs to
one player on the whole server, so it is unique within every event too. In an event with
`any_client` on, the judge identifies the two players in a replay by this code instead of by
port (README, "Any client mode"). Without one, that event falls back to the port rule.

| Field | Type | |
|---|---|---|
| `code` | string | `ABCD#123` |

<!-- checked: SlippiCodeReq -->
```json
{"code": "MAPL#0"}
```

### SignupReq

| Field | Type | |
|---|---|---|
| `engine_build` | string | the player's engine build; refused (403) unless in the server's `accepted_builds`, when that list is not empty |

<!-- checked: SignupReq -->
```json
{"engine_build": "melee (rust) 0.1.0 development build+339fd9aabad8"}
```

### RoomReq

<!-- checked: RoomReq -->
```json
{"code": "KQ7X"}
```

### NoShowReq

| Field | Type | |
|---|---|---|
| `detail` | string or null, optional | a note for the organiser |
| `kind` | `"no-show"` or `"client-failure"`, optional | default `"no-show"` |

<!-- checked: NoShowReq -->
```json
{"detail": "nobody joined room KQ7X", "kind": "no-show"}
```

<!-- checked: NoShowReq -->
```json
{"detail": null, "kind": "client-failure"}
```

### EventCreateReq

| Field | Type | |
|---|---|---|
| `name` | string | at most 80 printable characters |
| `format` | `"SingleElim"` or `"DoubleElim"` | |
| `ruleset` | `Ruleset` or null | null: the server's configured ruleset |
| `best_of` | integer or null, optional | overrides the ruleset's `best_of`; odd |
| `starts_at` | integer or null, optional | when the event starts, unix seconds (see [Limits](#3-limits)) |
| `description` | string or null, optional | what the event is about, at most 280 printable characters; empty or whitespace counts as null |

<!-- checked: EventCreateReq -->
```json
{"name": "Open", "format": "SingleElim", "ruleset": {"stocks": 4, "timer_secs": 480, "best_of": 3, "best_of_finals": 5, "legal_stages": [31], "banned_characters": [], "allowed_gecko": [], "any_client": true}, "best_of": null, "starts_at": null, "description": null}
```

<!-- checked: EventCreateReq -->
```json
{
  "name": "Weekly #12",
  "format": "DoubleElim",
  "ruleset": null,
  "best_of": 3,
  "starts_at": 1795000000,
  "description": "Bo3, Friday 8pm"
}
```

### EventScheduleReq

Sets when an event starts and what it is about, in any state. Both fields are replaced by the
request: an omitted or null field clears it, as does an empty or all-whitespace description.

| Field | Type | |
|---|---|---|
| `starts_at` | integer or null, optional | unix seconds, 0 to 4102444800 |
| `description` | string or null, optional | at most 280 printable characters |

<!-- checked: EventScheduleReq -->
```json
{"starts_at": 1795000000, "description": "Bo3, Friday 8pm"}
```

### Ruleset

| Field | Type | |
|---|---|---|
| `stocks` | integer | stocks per player |
| `timer_secs` | integer | game timer |
| `best_of` | odd integer | games per set |
| `best_of_finals` | odd integer | games per grand-final set (and reset) |
| `legal_stages` | [integer] | stage ids as Game Start records them |
| `banned_characters` | [integer] | external character ids |
| `allowed_gecko` | [string] | permitted Gecko code lists, lowercase hex SHA-256 |
| `any_client` | boolean | any-client mode (default false; README, "Any client mode"): uploads agree on their derived outcome instead of identical `raw` bytes, and a diverging re-simulation is `UnverifiedForeign`; left out of responses when false |
| `starter_stages` | [integer], optional | the stages game 1's strikes are over, each one of `legal_stages`; absent or `[]` (the default) means all of `legal_stages` |
| `stage_bans` | integer, optional | stages the winner of a game bans before the loser picks the next game's stage; absent means 1 in a best of 3 (or less) and 0 in a best of 5 (or more), as Melee rulesets do; a value given must be fewer than `legal_stages` has (unless there is only one); either way at most one fewer than `legal_stages` has are banned, so a stage is left to pick |
| `procedure` | object, optional | the set procedure for bracket sets played from the site (stage strikes, bans, picks under the stage clause, character order; [set-procedure.md](set-procedure.md)); absent means the `melee-standard` preset built from `legal_stages`, `starter_stages` and `stage_bans`; one given must keep its stages inside `legal_stages` |

In a request every field is optional (missing ones take the defaults shown here).

`starter_stages`, `stage_bans` and `procedure` are the exception to "struct fields are always present": a
response leaves them out while they are at their defaults (empty, absent), so a ruleset
without stage selection reads exactly as it did before they existed, including to older
clients, which refuse unknown `Ruleset` fields. An event that sets either needs a client from
phase 2b or later to read its rules.

<!-- checked: Ruleset -->
```json
{
  "stocks": 4,
  "timer_secs": 480,
  "best_of": 3,
  "best_of_finals": 5,
  "legal_stages": [2, 3, 8, 28, 31, 32],
  "banned_characters": [],
  "allowed_gecko": []
}
```

With stage selection set:

<!-- checked: Ruleset -->
```json
{
  "stocks": 4,
  "timer_secs": 480,
  "best_of": 3,
  "best_of_finals": 5,
  "legal_stages": [2, 3, 8, 28, 31, 32],
  "banned_characters": [],
  "allowed_gecko": [],
  "starter_stages": [3, 8, 28, 31, 32],
  "stage_bans": 1
}
```

### EventSummary

`state` is `"signup"`, `"running"` or `"complete"`. `starts_at` is when the event starts
(unix seconds) and `description` what it is about, both as the organiser set them or null;
`created_at` is when the event was created (unix seconds).

<!-- checked: EventSummary -->
```json
{
  "id": 1,
  "name": "Weekly #12",
  "state": "running",
  "entrants": 2,
  "starts_at": 1795000000,
  "description": "Bo3, Friday 8pm",
  "created_at": 1763200000
}
```

### StreamInfo

The organiser's `stream_url` as configured, or `null` when no stream is configured. The
`/stream` page embeds it; that page's CSP allows framing the URL's origin and nothing else,
and no page's HTML carries the URL (it reaches the page through this route).

<!-- checked: StreamInfo -->
```json
{"url": "https://live.example.org/melee/"}
```

### EventView

| Field | Type | |
|---|---|---|
| `summary` | `EventSummary` | |
| `ruleset` | `Ruleset` | the event's rules |
| `tags` | [string] | entrants' tags in seed order; an entrant id is an index into this list |
| `accounts` | [integer or null] | the web account each entrant (by seed, as `tags`) belongs to: the account that owns its player; null for a player no account owns, or an anonymised account. Servers before it leave it out, read as `[]` |
| `bracket` | `Bracket` or null | null until the event starts |
| `scores` | [[set id, [wins slot 0, wins slot 1]]] | one entry per set that has become ready (is being played or is decided) |
| `decided_by` | [[set id, how]] | sets decided other than by played games: `"award"`, `"dq"` or `"double-dq"`; their scores count only the games played before |
| `unverified_games` | integer | counted games of the event whose re-simulation outcome is `Unavailable`: a verifier is configured but was unavailable, so they counted on peer agreement alone (`PeerOnly`) |

`Bracket`: `format`; `entrants` (count); `sets`, each with `id`, `side` (`"Winners"`,
`"Losers"` or `"GrandFinal"`), `round`, `slots` (two of `"Empty"`, `"Bye"` or
`{"Entrant": id}`), `winner_to` and `loser_to` (`[set id, slot]` or null), and `state`
(`"Waiting"`, `"Ready"`, `{"Done":{"winner": slot}}` or `"Skipped"`).

<!-- checked: EventView -->
```json
{
  "summary": {
    "id": 1,
    "name": "Weekly #12",
    "state": "running",
    "entrants": 2,
    "starts_at": 1795000000,
    "description": "Bo3, Friday 8pm",
    "created_at": 1763200000
  },
  "ruleset": {
    "stocks": 4,
    "timer_secs": 480,
    "best_of": 3,
    "best_of_finals": 5,
    "legal_stages": [2, 3, 8, 28, 31, 32],
    "banned_characters": [],
    "allowed_gecko": []
  },
  "tags": ["Maple", "Arbour"],
  "accounts": [7, null],
  "bracket": {
    "format": "SingleElim",
    "entrants": 2,
    "sets": [
      {
        "id": 0,
        "side": "Winners",
        "round": 1,
        "slots": [{"Entrant": 0}, {"Entrant": 1}],
        "winner_to": null,
        "loser_to": null,
        "state": "Ready"
      }
    ]
  },
  "scores": [[0, [1, 0]]],
  "decided_by": [],
  "unverified_games": 0
}
```

### Next

What the signing player should do next in the event (`GET /v1/me/next`):

| Variant | Meaning |
|---|---|
| `"NotEntered"` | the player is not an entrant |
| `"Waiting"` | sign-up is still open, or the player's next set waits for another set to finish |
| `{"Review": {"event_id": N, "set_id": N}}` | the player's set is with the organiser; wait (see [section 6](#6-what-a-players-client-does)) |
| `"Eliminated"` | out of the event |
| `"Champion"` | won the event |
| `{"Play": {...}}` | play game `game_no` of set `set_id` |

`Play` fields: `event_id` (the event asked about); `set_id`; `opponent_tag`; `role` (`"Host"`
for slot 0, `"Guest"` for slot 1);
`relay` (the netplay relay address, `host:port`); `room_code` (null until the host posts one
for this game); `game_no` (1-based); `wins` (**`[me, opponent]`**); `best_of`; `stocks`;
`timer_secs`; `awaiting_verdict` (my replay of `game_no` is in and not yet judged);
`live_path` (for the host only, when the server has `live_relay` on: the path of this game's
live relay ingest, see [Live relay](#live-relay); null otherwise; older servers leave it out).
`event_id` in `Play` and `Review` is new in phase 2b: servers before then leave it out, and a
client decoding into `proto` reads a missing one as 0, which means unknown (event ids start
at 1).

<!-- checked: Next -->
```json
{
  "Play": {
    "event_id": 1,
    "set_id": 0,
    "opponent_tag": "Arbour",
    "role": "Host",
    "relay": "relay.example.org:51600",
    "room_code": "KQ7X",
    "game_no": 2,
    "wins": [1, 0],
    "best_of": 3,
    "stocks": 4,
    "timer_secs": 480,
    "awaiting_verdict": false,
    "live_path": "/v1/sets/1/0/games/2/live"
  }
}
```

<!-- checked: Next -->
```json
{"Review": {"event_id": 1, "set_id": 3}}
```

<!-- checked: Next -->
```json
"Waiting"
```

### Verdict

How a judged game was decided. Only `Verified`, `VerifiedInexact` and `PeerOnly` count.

| Variant | Meaning |
|---|---|
| `"Verified"` | both uploads agree, the ruleset is met, and the re-simulation matched |
| `"VerifiedInexact"` | both agree and are legal, but the re-simulation diverged (an engine fault; the replay is quarantined); counts unless `strict_resim` |
| `"PeerOnly"` | both agree and are legal; no re-simulation (verifier off, or unavailable) |
| `"Conflicted"` | the two uploads disagree |
| `"Single"` | only one upload arrived in time |
| `{"Illegal": "word"}` | a ruleset violation; the word is one of `"players"` (not two human players), `"teams"`, `"stage"`, `"stocks"`, `"timer"`, `"character"` (a banned character), `"gecko"` (a Gecko code list not in `allowed_gecko`), `"codes"` (any-client events only: both players have registered connect codes and the replay carries codes on both ports, but they are not those two players' codes) |
| `"Undecided"` | the replays determine no winner (a game that ended by a method other than TIME!, GAME! or an LRAS quit, no Game End in the file, no frames, a tie); the organiser decides. An LRAS quit (No Contest with a known initiator) is judged a win for the other player. The game's evidence says why in `undecided_reason` |
| `"Inexact"` | `strict_resim` and the re-simulation diverged |
| `"VerifierUnavailable"` | `strict_resim`, a verifier is configured, and it was unavailable; does not count |
| `"UnverifiedForeign"` | the event has `any_client` on: both uploads agree on the outcome and are legal, but the re-simulation diverged, ended early or crashed; counts, and is quarantined for the organiser |

Re-simulation uses vanilla spawns only for this engine's own exports (no Gecko list and the metadata key `gameplayCodes`); every other replay, including Slippi 1.7.x console replays, runs with Neutral Spawn (README, "Any client mode").

<!-- checked: Verdict -->
```json
"Verified"
```

<!-- checked: Verdict -->
```json
{"Illegal": "stage"}
```

<!-- checked: Verdict -->
```json
"VerifierUnavailable"
```

<!-- checked: Verdict -->
```json
"UnverifiedForeign"
```

### ResimOutcome

The re-simulation's result on a game.

<!-- checked: ResimOutcome -->
```json
"Match"
```

<!-- checked: ResimOutcome -->
```json
{"Diverged": {"frame": 1234, "port": 1, "field": "pos_x", "engine_value": "1.5", "replay_value": "1.25"}}
```

<!-- checked: ResimOutcome -->
```json
{"EarlyEnd": {"engine_last": 3000, "replay_last": 3156}}
```

<!-- checked: ResimOutcome -->
```json
{"Crashed": "engine exited with signal 6"}
```

<!-- checked: ResimOutcome -->
```json
{"Unavailable": "no verifier online"}
```

<!-- checked: ResimOutcome -->
```json
"Skipped"
```

### Resolve

<!-- checked: Resolve -->
```json
{"Award": {"slot": 1}}
```

<!-- checked: Resolve -->
```json
"Replay"
```

<!-- checked: Resolve -->
```json
{"Dq": {"slot": 0}}
```

### QueueItem

An open organiser queue item.

| Field | Type | |
|---|---|---|
| `id` | integer | |
| `event_id`, `set_id` | integer | |
| `game_id` | integer or null | the game in question, for verdict items |
| `reason` | string | a verdict name (`"Conflicted"`, `"Single"`, `"Illegal"`, `"Undecided"`, `"Inexact"`, `"VerifierUnavailable"`), or `"no-show"`, `"client-failure"`, `"stalled"`, `"double-dq"`, `"judging-failed"` (a game whose judging kept failing) |
| `verdict` | `Verdict` or null | |
| `resim` | `ResimOutcome` or null | |
| `detail` | string or null | for a no-show, who reported it and their note; for a stalled set, how long it was idle |
| `evidence` | JSON or null | per uploaded file, what the replay shows (slot, tag, file hash prefix, parse result, stage, timer, per-port character, stocks and percent, end method, derived winner; in an any-client event also the replay's connect codes, `mapping` (how ports were matched to the set's players: by code, or the port rule and why not) and, for a game with no result, `undecided_reason`), and for a lone upload the re-simulation run as evidence; for a set-level item, that of every game of the set |
| `reporter_tag` | string or null | the tag of the player who reported the set (`no-show`, `client-failure`), else null |
| `tags` | [slot 0 tag, slot 1 tag] or null | the tags of the set's two players, or null when they are not known |

<!-- checked: QueueItem -->
```json
{
  "id": 7,
  "event_id": 1,
  "set_id": 0,
  "game_id": null,
  "reason": "no-show",
  "verdict": null,
  "resim": null,
  "detail": "reported by slot 1 (Arbour): nobody joined room KQ7X",
  "evidence": null,
  "reporter_tag": "Arbour",
  "tags": ["Maple", "Arbour"]
}
```

### QuarantineItem

A game kept for study (a re-simulation divergence, a conflict), with its evidence.

<!-- checked: QuarantineItem -->
```json
{
  "id": 3,
  "game_id": 12,
  "kind": "VerifiedInexact",
  "verdict": "VerifiedInexact",
  "resim": {"EarlyEnd": {"engine_last": 3000, "replay_last": 3156}},
  "verifier_build": "melee (rust) 0.1.0 development build+339fd9aabad8",
  "client_builds": ["b1", "b1"],
  "created_at": 1763200000,
  "judged_at": 1763200004
}
```

### EventResult

A complete event and its final placings (`GET /v1/history`, newest first; `?limit=N` with N in
1–100 keeps the newest N, as the landing page's `?limit=1` does). Placings are computed from the
bracket: the champion is 1st; every other entrant is ranked by the highest `(side, round)` set
they lost (Winners < Losers < GrandFinal) and placed 1 + the number of entrants ranked
strictly higher, so equal ranks share a place (single elimination gives 1, 2, 3, 3, 5, 5, 5,
5; double elimination 1, 2, 3, 4, 5, 5, 7, 7). Ordered by place, then seed.

| Field | Type | |
|---|---|---|
| `summary` | `EventSummary` | `state` is always `"complete"` |
| `placings` | [`Placing`] | one per entrant: `place` (1-based), `tag` and `account_id` (the account that owns the player, as `EventView` `accounts`; null for none; servers before it leave it out) |

<!-- checked: EventResult -->
```json
{
  "summary": {
    "id": 1,
    "name": "Weekly #12",
    "state": "complete",
    "entrants": 4,
    "starts_at": 1795000000,
    "description": "Bo3, Friday 8pm",
    "created_at": 1763200000
  },
  "placings": [
    {"place": 1, "tag": "Maple", "account_id": 7},
    {"place": 2, "tag": "Arbour", "account_id": null},
    {"place": 3, "tag": "Zest", "account_id": null},
    {"place": 3, "tag": "Cody", "account_id": null}
  ]
}
```

### PlayerSummary

One row of the players index (`GET /v1/players`): every registered player, including those
who never entered an event (all zeros), ordered by tag ignoring case.

Counting rules, shared with [PlayerProfile](#playerprofile):

- A **set** counts for both players once its bracket set is `Done` with an entrant in both
  slots, whatever decided it (played games, an award, a DQ). Sets of running events count as
  they finish; a set resolved by a bye is not a set.
- **Games** are the set's stored wins (`scores` in `EventView`): the games played, including
  those before an award or DQ. A set awarded before any game was played counts as a set with
  no games.
- **Events** counts entries in any state. **Titles** counts complete events the player won.

| Field | Type | |
|---|---|---|
| `tag` | string | the canonical spelling |
| `events` | integer | events entered, in any state |
| `titles` | integer | complete events won |
| `sets` | [won, lost] | |

<!-- checked: PlayerSummary -->
```json
{"tag": "Maple", "events": 1, "titles": 1, "sets": [2, 0]}
```

### PlayerProfile

A player's record (`GET /v1/players/{tag}`; the tag matches in any case and `tag` in the
answer is the canonical spelling). Counting rules as under
[PlayerSummary](#playersummary); `place` comes from the event's placings and is null unless
the event is complete; `seed` is the entrant's index in the event's `tags` (0 = top seed).

| Field | Type | |
|---|---|---|
| `tag` | string | the canonical spelling |
| `since` | integer | when the player registered, unix seconds |
| `events` | [`PlayerEvent`] | newest first: `event` (`EventSummary`), `seed`, `place` (or null), `sets` and `games` (each [won, lost]) in that event |
| `head_to_head` | [`HeadToHead`] | one per opponent ever played, by sets played descending then tag: `tag`, `sets` and `games` (each [won, lost]) |

<!-- checked: PlayerProfile -->
```json
{
  "tag": "Maple",
  "since": 1763100000,
  "events": [
    {
      "event": {
        "id": 1,
        "name": "Weekly #12",
        "state": "complete",
        "entrants": 4,
        "starts_at": 1795000000,
        "description": "Bo3, Friday 8pm",
        "created_at": 1763200000
      },
      "seed": 0,
      "place": 1,
      "sets": [2, 0],
      "games": [4, 1]
    }
  ],
  "head_to_head": [
    {"tag": "Arbour", "sets": [1, 0], "games": [2, 1]},
    {"tag": "Cody", "sets": [1, 0], "games": [2, 0]}
  ]
}
```

### RekeyReq

<!-- checked: RekeyReq -->
```json
{"new_key": "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"}
```

### VerifyJob and VerifyResult

<!-- checked: VerifyJob -->
```json
{"id": 41, "replay_last_frame": 3156}
```

<!-- checked: VerifyResult -->
```json
{"outcome": "Match", "build": "melee (rust) 0.1.0 development build+339fd9aabad8"}
```

## 6. What a player's client does

1. **Key.** Generate an Ed25519 key pair and keep the secret key private. Register it once
   with `POST /v1/players` (`RegisterReq`; with an invite if the server requires one).
2. **Sign up** for an event in sign-up: `POST /v1/events/{id}/entrants` with the engine build
   the player will play on.
3. **Poll** `GET /v1/me/next?event={id}` every couple of seconds and act on the answer. Keep
   polling throughout; every step below ends by going back to polling.
4. **`Play`, a game to play** (`game_no` of `set_id`):
   - **Host** (`role` `"Host"`): start the game hosting a room on `relay`, and post the room
     code with `POST /v1/sets/{event}/{set}/room`. One room per game: the next game needs a new
     room and a new code. A code cannot be posted while a replay of the current game is in
     and the game not yet judged (409).
   - **Guest**: wait until `room_code` is not null, then join that room on `relay`.
   - Play with the event's `stocks` and `timer_secs`; stage and characters are picked in the
     game and checked afterwards against the ruleset (see `GET /v1/events/{id}` for
     `legal_stages` and `banned_characters`).
5. **Upload** the game's replay when it ends: `POST /v1/sets/{event}/{set}/games/{game_no}/replay`
   with the file's bytes. Retry on transport errors and 5xx/429/408 (an identical re-upload is 200);
   do not retry a 400 or 409 unchanged. Both players upload; while `awaiting_verdict` is true,
   wait.
6. **Verdict.** The game is judged once both files are in (or `upload_timeout_secs` after the
   first). If it counts, `next` shows the next `game_no` and the new `wins`, or, when the set
   is won, the player's next set, `Waiting`, `Eliminated` or `Champion`. If it does not count,
   the set goes to the organiser (`Review`).
7. **No-show.** If the opponent never joins, report it: `POST /v1/sets/{event}/{set}/no-show`
   with kind `"no-show"`, not sooner than `no_show_grace_secs` after the room code was posted.
   A guest whose host never posts a code reports the same way. If the player's own client
   cannot complete a game (the engine keeps failing), report kind `"client-failure"` instead,
   with a neutral note. Either sends the set to the organiser.
8. **`Review`.** The set is with the organiser. Do not stop a game that is running: let it
   finish and upload its replay as in step 5 (while the review is for `no-show`, `stalled` or
   `client-failure`, the server takes it as evidence; it never counts). Keep polling: the
   organiser's decision shows up as `Play` again (a replay of the game, same `game_no`), or as
   the set being decided. Stop a running game only when `next` offers a different set or the
   player is out of the event.

### Any client: uploading without the reference client

In an event whose ruleset has `any_client` on, a player on another client (Slippi Dolphin)
takes part with nothing but their key and the requests above: `POST /v1/players`, `POST
/v1/events/{id}/entrants`, `GET /v1/me/next` (to learn `set_id` and `game_no`) and `POST
/v1/sets/{event}/{set}/games/{n}/replay` with the `.slp` file's bytes. Each is signed as in
[section 2](#2-signing-a-request); nothing else is needed. `autobracket-upload` is a minimal
client that does exactly that (a key file of 64 hex digits, or an `autobracket-client`
config), for example:

```sh
autobracket-upload --server https://bracket.example.org --key player.key   upload --event 7 --set 3 --game 1 Game_20261122T200000.slp
```

Agreement in such an event compares each upload's derived outcome (stage; each port's
character and final stocks; end method and LRAS initiator; winning port; last frame), not
bytes; each upload must pass the ruleset (its Gecko code list on `allowed_gecko`). Port 1 is
still slot 0 (the host).

## 7. Round names

What a round is called on the bracket page and in the in-game bracket menu. The names are
presentation only: the API carries a round name only in `HomeAction`'s `SetUp` and `Upcoming`
(`round_name`), and follows this table there; each one is derived from a set's `side` and
`round` and from the highest `round` of that side in the bracket.

On the winners and losers sides the last rounds are named counting back from the side's last
round; every earlier round is numbered by its `round`, which starts at 1.

| Side | Round | Name |
|---|---|---|
| Winners | last | Winners final |
| Winners | last − 1 | Winners semis |
| Winners | last − 2 | Winners quarters |
| Winners | earlier | Winners round N |
| Losers | last | Losers final |
| Losers | last − 1 | Losers semis |
| Losers | earlier | Losers round N |
| Grand final | 1 | Grand final |
| Grand final | 2 | Grand final reset |
| Single elimination | last | Final |
| Single elimination | last − 1 | Semis |
| Single elimination | last − 2 | Quarters |
| Single elimination | earlier | Round N |

A single-elimination bracket has only winners-side sets and its names carry no side. The grand
final reset is shown only when it is played, that is when its set is not `Skipped`. A round whose
sets all hold a `Bye` or are `Skipped` is not shown, and the numbering of the other rounds does
not change: in a bracket whose losers round 1 is all byes, the first losers round shown is
"Losers round 2".

## 8. Accounts and in-game client

Accounts (Discord sign-in through the operator's identity provider), the organiser's web pages,
the in-game client's home, badge, set flow and server-held stage selection, the live relay, and
the site pages. Signed routes are signed as in [section 2](#2-signing-a-request); "player"
includes keys linked to the player's account.

**Perspective.** Every type the in-game client reads is from the signer's side: pairs are
**`[me, opponent]`** (as `wins` in `Next`), and `who` is `"me"` or `"opponent"`. The exception
is the public `LiveGame`, whose `tags` are `[slot 0, slot 1]`.

**Stages** are identified by their stable Melee stage id, the id a replay's Game Start records
and `Ruleset.legal_stages` lists, never by a position in a list. Responses carry a `Stage`
(`id` and a display `name`); requests name a stage by id alone.

### Types

#### Stage

A stage as responses carry it. Compare stages by `id`; `name` is for display.

<!-- checked: Stage -->
```json
{"id": 31, "name": "Battlefield"}
```

#### Side

A bracket side, the same strings as `side` in the bracket JSON: `"Winners"`, `"Losers"` or
`"GrandFinal"`.

<!-- checked: Side -->
```json
"Losers"
```

#### SiteInfo

What the site offers (public). `identity` is whether accounts are enabled; `operator` and
`contact` are as configured, or null.

<!-- checked: SiteInfo -->
```json
{"identity": true, "operator": "Example Melee Club", "contact": "admins@example.org"}
```

#### MeStatus

The signer's player: `tag`, `linked` (the player belongs to an account) and the account's
`display_name` (null when not linked).

<!-- checked: MeStatus -->
```json
{"tag": "Maple", "linked": true, "display_name": "Joseph"}
```

#### LinkReq and LinkResult

`LinkReq` carries the one-use code from the account page; `LinkResult` the tag the signing key
now plays as.

<!-- checked: LinkReq -->
```json
{"code": "ABCD2345"}
```

<!-- checked: LinkResult -->
```json
{"tag": "Maple"}
```

#### Home, MyEvent and HomeAction

The in-game client's home screen. `events` lists every event in sign-up or running that the
player entered, oldest first, each with the player's `Next` in it (`MyEvent`). `action` is the
one thing to put first; `badge` is true when `action` is `SetUp` and the signer has not said
ready.

| `HomeAction` variant | Meaning |
|---|---|
| `"None"` | nothing to do or wait for |
| `{"SetUp": {...}}` | a set is called: `event_id`, `set_id`, `side`, `round`, `round_name` (as [section 7](#7-round-names) names it), `opponent_tag`, `best_of`, `game_no`, `ready` (**`[me, opponent]`**) |
| `{"Review": {"event_id": N, "set_id": N}}` | the player's set is with the organiser |
| `{"Upcoming": {...}}` | the player's next set waits on a feeder set: `event_id`, `set_id`, `side`, `round`, `round_name`, `opponent_tag` (null while unknown), `eta_secs` (null when it cannot be estimated) |

`MyEvent.next` is each event's status line (describe it as the reference client does: "Waiting
for your next set", "Set 4 is being reviewed by the organiser", ...). A round name is carried
only by `SetUp` and `Upcoming`; elsewhere a client that wants one derives it as
[section 7](#7-round-names) does.

<!-- checked: Home -->
```json
{
  "badge": true,
  "action": {
    "SetUp": {
      "event_id": 1,
      "set_id": 0,
      "side": "Winners",
      "round": 1,
      "round_name": "Final",
      "opponent_tag": "Arbour",
      "best_of": 3,
      "game_no": 1,
      "ready": [false, true]
    }
  },
  "events": [
    {
      "event": {
        "id": 1,
        "name": "Weekly #12",
        "state": "running",
        "entrants": 2,
        "starts_at": 1795000000,
        "description": "Bo3, Friday 8pm",
        "created_at": 1763200000
      },
      "next": {
        "Play": {
          "event_id": 1,
          "set_id": 0,
          "opponent_tag": "Arbour",
          "role": "Host",
          "relay": "relay.example.org:51600",
          "room_code": null,
          "game_no": 1,
          "wins": [0, 0],
          "best_of": 3,
          "stocks": 4,
          "timer_secs": 480,
          "awaiting_verdict": false,
          "live_path": null
        }
      }
    }
  ]
}
```

<!-- checked: MyEvent -->
```json
{
  "event": {
    "id": 2,
    "name": "Weekly #13",
    "state": "signup",
    "entrants": 5,
    "starts_at": null,
    "description": null,
    "created_at": 1763300000
  },
  "next": "Waiting"
}
```

<!-- checked: HomeAction -->
```json
"None"
```

<!-- checked: HomeAction -->
```json
{"Review": {"event_id": 1, "set_id": 3}}
```

<!-- checked: HomeAction -->
```json
{
  "Upcoming": {
    "event_id": 1,
    "set_id": 5,
    "side": "Losers",
    "round": 2,
    "round_name": "Losers round 2",
    "opponent_tag": null,
    "eta_secs": 1200
  }
}
```

#### Badge

The main-menu star: `set_up` is true when a set is called and the signer has not said ready;
`event_id` and `set_id` name that set, or are null.

<!-- checked: Badge -->
```json
{"set_up": true, "event_id": 1, "set_id": 0}
```

#### ReadyReq

The engine build the player will play the set on (the same rule as `SignupReq`).

<!-- checked: ReadyReq -->
```json
{"engine_build": "melee (rust) 0.1.0 development build+339fd9aabad8"}
```

#### Stage selection: StageKind, Who, StageMoveReq, StageMode, StageState, StageMove, StageTurn

`StageKind` is `"strike"`, `"ban"` or `"pick"`; `Who` is `"me"` or `"opponent"`. Game 1 is in
mode `"strike"` over the ruleset's starters (`starter_stages`, or every legal stage when that is
empty); later games are in mode `"counterpick"`: the winner of the previous game bans
`stage_bans` stages, then the loser picks one of the remaining legal stages.

`StageMoveReq` is one move: its `kind` and the stage's id.

<!-- checked: StageMoveReq -->
```json
{"kind": "strike", "stage": 31}
```

<!-- checked: StageKind -->
```json
"ban"
```

<!-- checked: Who -->
```json
"opponent"
```

<!-- checked: StageMode -->
```json
"counterpick"
```

`StageState`: `mode`; `pool` (the stages selection is over: the starters for game 1, otherwise
every legal stage); `moves` (the moves so far, in order: `who`, `kind`, `stage`); `turn` (whose
move it is, its `kind`, and `count`, the moves left in this turn; null once chosen); `chosen`
(the stage, or null).

<!-- checked: StageState -->
```json
{
  "mode": "strike",
  "pool": [
    {"id": 2, "name": "Fountain of Dreams"},
    {"id": 3, "name": "Pokémon Stadium"},
    {"id": 8, "name": "Yoshi's Story"},
    {"id": 28, "name": "Dream Land N64"},
    {"id": 31, "name": "Battlefield"}
  ],
  "moves": [
    {"who": "me", "kind": "strike", "stage": {"id": 31, "name": "Battlefield"}}
  ],
  "turn": {"who": "opponent", "kind": "strike", "count": 2},
  "chosen": null
}
```

<!-- checked: StageMove -->
```json
{"who": "opponent", "kind": "ban", "stage": {"id": 2, "name": "Fountain of Dreams"}}
```

<!-- checked: StageTurn -->
```json
{"who": "me", "kind": "pick", "count": 1}
```

#### SetFlow, SetPhase, GameResult and SetOutcome

A set from the signer's side. `SetPhase` is `"ready_check"`, `"stage_select"`, `"playing"`,
`"judging"`, `"review"` or `"done"`.

| Field | Type | |
|---|---|---|
| `event_id`, `set_id` | integer | |
| `side`, `round` | `Side`, integer | |
| `opponent_tag` | string | |
| `role` | `"Host"` or `"Guest"` | who hosts the netplay room: the host is slot 0 |
| `relay` | string | the netplay relay, `host:port`, as in `Next` |
| `room_code` | string or null | the code the host posted for the current game, as in `Next`; null until posted |
| `best_of` | integer | |
| `wins` | **[me, opponent]** | |
| `game_no` | integer | the current game, 1-based |
| `ready` | **[me, opponent]** | |
| `phase` | `SetPhase` | |
| `stage` | `StageState` or null | the current game's selection as it stands: present in `stage_select`, `playing` and `judging` (in the last two `chosen` is null if the game was started without completing selection, as an older client does); null in `ready_check`, `review` and `done` |
| `games` | [`GameResult`] | the games played: `game_no`, `stage` (from the replays, or null), `winner` (`Who` or null), `winner_stocks` and `winner_percent` (the winner's at the end, or null), `counted`, `verdict` (or null) |
| `verified` | boolean | every counted game's verdict is `Verified` |
| `outcome` | `SetOutcome` or null | once done, how the set ended for the player; else null |

`SetOutcome`, for the screen after the set:

| Variant | Meaning |
|---|---|
| `{"Advanced": {"next": Next}}` | won the set and still in the event; `next` is the player's `Next` in it |
| `{"DroppedToLosers": {"next": Next}}` | lost the set and still in the event (a winners-side set in double elimination, or a grand final whose reset follows); `next` as above |
| `"Eliminated"` | lost the set and out of the event |
| `"Champion"` | won the event |

What the next set is (its round, opponent and estimated wait) is not in `SetOutcome`: `next` is
a `Next`, whose `Play` names the set and opponent but not the round, and whose `Waiting`
carries nothing. After a set the client reads `GET /v1/me/home`: its `action` is then `SetUp`
(round name, opponent) or `Upcoming` (round name, opponent if known, `eta_secs`) for the next
set. An estimate inside `Waiting` itself is deferred: `"Waiting"` is a bare string on the wire,
and giving it fields would break every existing client.

<!-- checked: SetPhase -->
```json
"stage_select"
```

<!-- checked: GameResult -->
```json
{
  "game_no": 1,
  "stage": {"id": 31, "name": "Battlefield"},
  "winner": "me",
  "winner_stocks": 2,
  "winner_percent": 87.5,
  "counted": true,
  "verdict": "Verified"
}
```

<!-- checked: SetFlow -->
```json
{
  "event_id": 1,
  "set_id": 0,
  "side": "Winners",
  "round": 1,
  "opponent_tag": "Arbour",
  "role": "Host",
  "relay": "relay.example.org:51600",
  "room_code": null,
  "best_of": 3,
  "wins": [1, 0],
  "game_no": 2,
  "ready": [true, true],
  "phase": "stage_select",
  "stage": {
    "mode": "counterpick",
    "pool": [
      {"id": 2, "name": "Fountain of Dreams"},
      {"id": 3, "name": "Pokémon Stadium"},
      {"id": 8, "name": "Yoshi's Story"},
      {"id": 28, "name": "Dream Land N64"},
      {"id": 31, "name": "Battlefield"},
      {"id": 32, "name": "Final Destination"}
    ],
    "moves": [],
    "turn": {"who": "me", "kind": "ban", "count": 2},
    "chosen": null
  },
  "games": [
    {
      "game_no": 1,
      "stage": {"id": 31, "name": "Battlefield"},
      "winner": "me",
      "winner_stocks": 2,
      "winner_percent": 87.5,
      "counted": true,
      "verdict": "Verified"
    }
  ],
  "verified": true,
  "outcome": null
}
```

<!-- checked: SetOutcome -->
```json
{"DroppedToLosers": {"next": "Waiting"}}
```

<!-- checked: SetOutcome -->
```json
{
  "Advanced": {
    "next": {
      "Play": {
        "event_id": 1,
        "set_id": 4,
        "opponent_tag": "Zest",
        "role": "Guest",
        "relay": "relay.example.org:51600",
        "room_code": null,
        "game_no": 1,
        "wins": [0, 0],
        "best_of": 3,
        "stocks": 4,
        "timer_secs": 480,
        "awaiting_verdict": false,
        "live_path": null
      }
    }
  }
}
```

<!-- checked: SetOutcome -->
```json
"Eliminated"
```

#### LiveGame and LivePort

A game being relayed live (public). `tags` are `[slot 0, slot 1]`; `stage` is null until the
game's start has arrived; `ports` hold each player's `port`, `character` (external id),
`stocks` and `percent`; `frame` is the latest frame received; `gaps` counts ranges of the
stream that never arrived; `updated_at` is when the last message came.

<!-- checked: LiveGame -->
```json
{
  "event_id": 1,
  "set_id": 0,
  "game_no": 2,
  "tags": ["Maple", "Arbour"],
  "stage": {"id": 31, "name": "Battlefield"},
  "ports": [
    {"port": 1, "character": 2, "stocks": 3, "percent": 42.0},
    {"port": 2, "character": 9, "stocks": 2, "percent": 87.5}
  ],
  "frame": 5400,
  "ended": false,
  "gaps": 0,
  "updated_at": 1763200400
}
```

<!-- checked: LivePort -->
```json
{"port": 1, "character": 2, "stocks": 3, "percent": 42.0}
```

### 8.1 Zitadel hooks

This continues the route table of [section 4](#4-routes).

| Method | Path | Who | Request body | Success | Other statuses |
|---|---|---|---|---|---|

### 8.2 Account

This continues the route table of [section 4](#4-routes).

| Method | Path | Who | Request body | Success | Other statuses |
|---|---|---|---|---|---|
| GET | `/account` | public (404 without `[identity]`) | none | the settings page | 404 |
| GET | `/account/api/settings` | signed in | none | 200 `{"recaps_public", "card_in_packs", "hl_list", "hl_share", "hl_feature", "hl_twitch", "hl_opp_clip", "live_onair"}`, all booleans | 401 |
| POST | `/account/api/settings` | signed in + CSRF | any subset of those keys, each a boolean | 204; the keys not given keep their values | 400 `bad_settings` (no key, an unknown key, a value not a boolean); 401; 403 without CSRF |

One setting per use of a player's games, never one master switch, all On by default:

| Key | Label | Use |
|---|---|---|
| `recaps_public` | Public recaps | set recaps public (Off: only the set's two players) |
| `card_in_packs` | Cards in others' packs | the account's cards (and cards that show it) may go into other accounts' packs |
| `hl_list` | Highlights page | highlights on `/highlights` and the player pages |
| `hl_share` | Share links | highlights by share link (`/clips/...`, `/highlights/{share_id}`) |
| `hl_feature` | Featured on site | highlights featured by an admin around the site |
| `hl_twitch` | On Twitch | highlights in the Twitch idle loop |
| `hl_opp_clip` | Clips by opponents | the opponent may clip a moment of a game against this account |
| `live_onair` | Live on stream | the account's sets may go on the stream (not enforced yet) |

A highlight shows both players, so its use needs both players' setting.

### 8.3 Admin web

This continues the route table of [section 4](#4-routes). The organiser page is `GET /admin/`
(and `/admin`; 404 without `[identity]`). Every `/admin/api/...` route takes an organiser
(the `identity.admin_group` group, signed in with a second factor within
`identity.admin_max_auth_age_secs`): otherwise 401 signed out, 403 for anyone else (the 403 of a
missing or stale second factor carries `sign_in_url` and `mfa_setup_url`). Writes need the CSRF
header and origin like every web write. Each change is a row of the audit log, the account as
its actor; the signed `/v1/admin/...` routes write one too, the key as actor. A web event always
has check-in: it opens `checkin_mins` (1 to 1440, default 30) before `starts_at` and closes at
it, when entrants who did not check in are dropped and the bracket is drawn (an event left with
fewer than two is cancelled). Series events are made by the server's 10-second tick: a series'
next event as soon as its previous one is complete or cancelled. "Signups open" and "Check-in
open" go to the ladder's Discord webhook when one is configured.

| Method | Path | Who | Request body | Success | Other statuses |
|---|---|---|---|---|---|
| GET | `/admin/api/series` | organiser | none | 200 `{series: [{id, name_pattern, format, best_of, cadence, every, weekday, monthday, time_mins, tz, checkin_mins, description, next_n, paused, next}]}` | 401, 403 |
| POST | `/admin/api/series` | organiser | `{name_pattern ("{n}" is the event's number), format ("single_elim" or "double_elim"), best_of?, cadence ("daily", "weekly", "monthly"), every? (1 to 12), weekday? (0 = Monday; weekly), monthday? (1 to 28; monthly), time_mins (0 to 1439), tz (IANA), checkin_mins?, description?}` | 201 `{id, event}`: the first event is made at once | 400 naming the field |
| POST | `/admin/api/series/{id}` | organiser | as creating | 204; the next event is made from these | 400, 404 |
| POST | `/admin/api/series/{id}/pause` | organiser | `{paused}` | 204; resuming makes the next event when none is open | 404 |
| GET | `/admin/api/events` | organiser | none | 200 `{upcoming, recent, now}`: each `{id, name, state, starts_at, created_at, description, series_id, checkin_mins, format, best_of, entrants, checked_in}` | 401, 403 |
| POST | `/admin/api/events` | organiser | `{name, format?, best_of?, starts_at, description?, checkin_mins?}` | 201 [EventSummary](#eventsummary) | 400 |
| POST | `/admin/api/events/{id}` | organiser | `{name, starts_at, description?, checkin_mins?}` | 204 | 400, 404, 409 started |
| POST | `/admin/api/events/{id}/cancel` | organiser | none | 204 (state `cancelled`; it leaves `GET /v1/events`) | 404, 409 started |
| POST | `/admin/api/events/{id}/start` | organiser | none | 200 [EventView](#eventview); check-in closes first once it has opened | 404, 409 |
| GET | `/admin/api/queue` | organiser | none | 200 as `GET /v1/admin/queue` | 401, 403 |
| POST | `/admin/api/queue/{id}/resolve` | organiser | [Resolve](#resolve) | 204 | as the signed route |
| GET | `/admin/api/ladder/disputes` | organiser | none | 200 `{sets: [{id, state, reason, best_of, a, b, created_at, last_activity_at, page, games: [{id, game_no, state, reason, held, verify, stage, char_a, char_b, winner, replay, end, left, copies: [{kind ("upload" or "broadcast"), side, name?, sha256, replay, end?, opp_code?, uid?, at?}]}]}]}`: disputed sets and active ones with a held or disputed game; empty without the ladder | 401, 403 |
| POST | `/admin/api/ladder/sets/{id}/resolve` | organiser | `{outcome: "a" \| "b" \| "void"}` | 204 | 400, 404, 409 over |
| GET | `/admin/api/ladder/replays/{set}/{sha}.slp` | organiser | none | 200 the stored copy, as a download | 404 |
| GET | `/admin/api/ladder/seasons` | organiser | none | 200 `{ladder, seasons: [{id, name, started_at, ended_at}]}`, newest first | 401, 403 |
| POST | `/admin/api/ladder/seasons` | organiser | `{name, confirm}` (1 to 40 characters; `confirm` the name again) | 201 `{id}`: the open season ends | 400, 404 without the ladder |
| GET | `/admin/api/ladder/reports` | organiser | none | 200 `{reports: [{id, game_id, account_id, name, created_at, set_id, game_no, game_state, page}]}` | 401, 403 |
| POST | `/admin/api/ladder/reports/{id}/close` | organiser | none | 204 (again: 204) | 404 |
| GET | `/admin/api/players?q=` | organiser | none | 200 `{accounts: [{account_id, name, tag, key, code, disabled, last_seen_at, keys}], players: [{tag, key}]}`: matches on tag, code, Discord name or account id, 50 each | 401, 403 |
| POST | `/admin/api/players/{old_key}/rekey` | organiser | `{new_key, confirm}` (`confirm` the player's tag) | 204, as `POST /v1/admin/players/{old_key}/rekey` | 400, 404, 409 |
| POST | `/admin/api/accounts/{id}/disable` | organiser | `{disabled}` | 204 (sets or clears `disabled_at`) | 404, 409 own account |
| GET | `/admin/api/accounts/{id}/keys` | organiser | none | 200 `{keys}`, as `GET /ladder/api/keys` | 401, 403 |
| DELETE | `/admin/api/accounts/{id}/keys/{key}` | organiser | none | 204: the install key is revoked | 404 `unknown_key` |
| GET | `/admin/api/ruleset` | organiser | none | 200 `{ruleset, default, custom, updated_at}`: what new events get, the config file's, whether an organiser set it | 401, 403 |
| POST | `/admin/api/ruleset` | organiser | a [Ruleset](#ruleset) | 204: events made from now on get it, no restart | 400 naming the field |
| DELETE | `/admin/api/ruleset` | organiser | none | 204: back to the config file's | 401, 403 |
| DELETE | `/admin/api/series/{id}` | organiser | none | 200 `{events_removed}`: the series and its upcoming events nobody entered go; past, live and entered events stay as one-off events | 404 |
| DELETE | `/admin/api/events/{id}` | organiser | none | 204: a one-off event nobody entered, open or cancelled | 404, 409 entrants, started or a series event |
| GET | `/admin/api/test-data` | organiser | none | 200 `{present, allowed}` (`allowed`: the server sets `allow_test_data`) | 401, 403 |
| POST | `/admin/api/test-data/seed` | organiser | `{confirm: "seed"}` | 201 `{accounts, players, events, series, ladder_sets}`: the staging test data (`src/testdata.rs`) | 400 without the confirm, 403 `test_data_off` without `allow_test_data`, 409 already seeded |
| POST | `/admin/api/test-data/remove` | organiser | `{confirm: "remove"}` | 200 the counts removed: exactly the test rows | 400 without the confirm |
| POST | `/v1/admin/test-data/seed` | organiser key | none | as `POST /admin/api/test-data/seed` (`autobracket admin test-data seed`) | 401, 403 `test_data_off`, 409 |
| POST | `/v1/admin/test-data/remove` | organiser key | none | as `POST /admin/api/test-data/remove` (`autobracket admin test-data remove`) | 401 |
| GET | `/v1/admin/moments/export` | organiser key | none | 200 `[{id, replay, port, frame, facing, character, move}]`: the moment cards still lacking a figure (`autobracket admin moments export <file>`); `replay` is `<set>/<sha>.slp` under `<replay_dir>/ladder`, `port` 1..4, `frame` the Slippi frame of the hit, `facing` 1 or -1 | 401 |
| POST | `/v1/admin/moments/{id}/svg` | organiser key | the SVG (at most 2 MiB) | 200 `{id, svg_ready: true}`: stored as the art pack's `moments/<id>.svg` (`autobracket admin moments import <dir>`) | 400 not a usable silhouette, 404 no such moment, 409 `no_art_pack` |
| GET | `/v1/events/{id}/signup` | anyone | none | 200 `{signed_in, entered, player, checkin ({opens_at, closes_at} or null), checked_in}` | |
| POST | `/v1/events/{id}/checkin` | signed in | none | 204 (again: 204) | 409 `code`: `no_player`, `not_entered`, `no_checkin`, `not_open` |
| GET | `/admin/api/highlights?before=` | organiser | none | 200 `{clips: [ClipJson + {id, state, reason, hidden_at, featured_at, feature_rank, blocked}], next}`: every highlight, hidden ones too, newest first, 50 a page; `state` the render job's, `blocked` the uses (`list`, `share`, `feature`, `twitch`) a player's setting turns off | 401, 403 |
| POST | `/admin/api/highlights/{id}/feature` | organiser | none | 204: featured last (`feature_rank` N + 1); again: 204 | 404 `no_clip`, 409 `not_ready`, 409 `feature_off` (a player's Featured on site is Off) |
| POST | `/admin/api/highlights/{id}/unfeature` | organiser | none | 204; the featured clips renumbered 1..N | 404 `no_clip` |
| POST | `/admin/api/highlights/{id}/hide` | organiser | none | 204: gone from every use at once (files purged 30 days later) | 404 `no_clip` |
| POST | `/admin/api/highlights/{id}/unhide` | organiser | none | 204 (a purged clip is queued to render again) | 404 `no_clip` |
| POST | `/admin/api/highlights/{id}/rank` | organiser | `{rank}` | 204: the featured clips renumbered 1..N with this one at `rank` (clamped) | 400 `bad_rank`, 404 `no_clip`, 409 `not_featured` |

### 8.4 Home and badge

This continues the route table of [section 4](#4-routes).

| Method | Path | Who | Request body | Success | Other statuses |
|---|---|---|---|---|---|

### 8.5 Set flow

This continues the route table of [section 4](#4-routes).

| Method | Path | Who | Request body | Success | Other statuses |
|---|---|---|---|---|---|

### 8.6 Live relay

This continues the route table of [section 4](#4-routes).

| Method | Path | Who | Request body | Success | Other statuses |
|---|---|---|---|---|---|

### 8.7 Site

This continues the route table of [section 4](#4-routes).

| Method | Path | Who | Request body | Success | Other statuses |
|---|---|---|---|---|---|
| GET | `/events` | anyone | – | 302 `/schedule` | – |
| GET | `/brackets` | anyone | – | 302 `/schedule` | – |
| GET | `/bracket` | anyone | – | 302 `/schedule` | – |
| GET | `/results` | anyone | – | 302 `/schedule` | – |
| GET | `/live` | anyone | – | 302 `/stream` | – |
| GET | `/cards` | anyone | – | 302 `/players` | – |
| GET | `/binder` | anyone | – | 302 `/players` | – |
| GET | `/collection` | anyone | – | 302 `/players` | – |
| GET | `/account/packs` | anyone | – | 302 `/packs` | – |
| GET | `/settings` | anyone | – | 301 `/account/` | – |
| GET | `/login` | anyone | – | 302 `/oauth2/sign_in` | – |
| GET | `/signin` | anyone | – | 302 `/oauth2/sign_in` | – |
| GET | `/me` | anyone | – | 302, see below | – |
| GET | `/profile` | anyone | – | 302, see below | – |
| GET | `/privacy` | anyone | – | 200, the Privacy page | 404 with `[site] legal_pages = false` |
| GET | `/terms` | anyone | – | 200, the Terms page | 404 with `[site] legal_pages = false` |

**Guessed addresses.** The paths above answer a redirect to the page that has the thing; a
query string carries over (`/login?rd=%2Fladder` goes to `/oauth2/sign_in?rd=%2Fladder`). Only
`/settings` is a 301; the rest are 302 because their target may move in a later phase.
`/me` and `/profile` answer 302 with `Cache-Control: no-store`: signed out, to
`/oauth2/sign_in?rd=%2Fme`; signed in with a linked Slippi code, to `/ladder/players/{account_id}`;
else with a player row, to `/players/{tag}` (percent-encoded); else to `/account/`. Both are 404
without `[identity]`.

**Privacy and Terms.** `/privacy` and `/terms` are the site's legal pages, rendered once at
startup from the markdown in `crates/server/assets/legal/` (any raw HTML in it is shown as text);
the footer links them. `[site] legal_pages` (on by default) turns both off: then they are 404 and
the footer has no Privacy or Terms link.

**Not found.** A 404 on a page path answers with the site's HTML "not found" page (the
`not-found` page, `Cache-Control: no-store`) when the request is `GET` or `HEAD` and its
`Accept` names `text/html`; every other 404 is the `{"error"}` JSON. The API prefixes
(`/v1/`, `/ladder/api/`, `/cards/api/`, `/account/api/`, `/admin/api/`), and `/assets/`,
`/models/`, `/art/`, `/pack/`, `/hooks/`, `/overlay/` and `/oauth2/`, always answer JSON, and a
page that answers its own 404 (the `/l/` twin's) keeps it.

## 9. Card pages and clips

The card inspect page and the moment clips (`crates/server/src/card_view.rs`,
`crates/server/src/clips.rs`; the operator's view is `docs/ladder.md`, "Card pages and clips").
Every route here is a ladder route: 404 without `[ladder]`. They are listed in their own table,
with the method in the Route cell, because the route tables above are checked against a test
server that has no ladder.

Who may call: **public**; **clip worker** (`Authorization: Bearer cw_<64 lowercase hex>`, a
live key of `clip_worker_keys`; anything else, including an organiser signature, is 401
`{"error"}`); **organiser key** (signed, as in [section 2](#2-signing-a-request); a worker key
alone is 401). Refusals with a `code` answer `{"error", "code"}`.

| Route | Who | Request body | Success | Other statuses |
|---|---|---|---|---|
| `GET /cards/view/{kind}/{account}/{season}`, `GET /cards/view/{kind}/{account}/{season}/{card_ref}` | public | none | 200 HTML card page, CSP with `media-src 'self'`; only the address is checked | 404 not a canonical card address |
| `GET /cards/api/view/{kind}/{account}/{season}`, `GET /cards/api/view/{kind}/{account}/{season}/{card_ref}` | public (signed in: `owned`) | none | 200 the card (below) | 404 not canonical, no such card, anonymised player |
| `GET /cards/clip/{moment}.mp4` | public, recap rule | none; `Range` (one range), `If-Range` | 200 or 206 `video/mp4` | 404 not `ready`, hidden, unknown, malformed; 416 range past the end |
| `POST /v1/clips/claim` | clip worker | `{engine, slots, caps}` | 200 `{jobs: [...]}` | 400 `bad_request` |
| `POST /v1/clips/heartbeat` | clip worker | `{jobs: [moment...], job_ids: [job...], engine, slots, caps}` (both lists optional) | 200 `{held, lost}`, and `{held_jobs, lost_jobs}` when `job_ids` was sent | 400 `bad_request` (also more than 32 ids in all) |
| `GET /v1/clips/jobs/{job}/replay` | clip worker, lease holder | none | 200 the `.slp` bytes, `application/octet-stream` | 404 no live lease, replay missing, not a job id |
| `PUT /v1/clips/jobs/{job}` | clip worker, lease holder | the mp4; header `X-Clip-Sha256` | 200 `{job, state: "ready", duplicate}` | 409 `lease`, 413 `too_large`, 400 `not_mp4`, 400 `sha` (in that order) |
| `PUT /v1/clips/jobs/{job}/poster` | clip worker, lease holder or the worker that rendered a `ready` job | a JPEG; header `X-Clip-Sha256` | 200 `{job, poster}` | 409 `lease`, 413 `too_large` (over 512 KiB), 400 `not_jpeg`, 400 `sha` (in that order) |
| `POST /v1/clips/jobs/{job}/fail` | clip worker, lease holder | `{reason}`, as below | 200 `{job, state, reason, attempts}` | 400 `bad_request`, 409 `lease` |
| `GET /v1/clips/{moment}/replay` | clip worker, lease holder | none | 200 the `.slp` bytes, `application/octet-stream` | 404 no live lease, replay missing |
| `PUT /v1/clips/{moment}` | clip worker, lease holder | the mp4; header `X-Clip-Sha256` | 200 `{moment, state: "ready", duplicate}` | 409 `lease`, 413 `too_large`, 400 `not_mp4`, 400 `sha` (in that order) |
| `POST /v1/clips/{moment}/fail` | clip worker, lease holder | `{reason}`: `not_exact`, `encoder`, `paused` or `error` | 200 `{moment, state, reason, attempts}` | 400 `bad_request`, 409 `lease` |
| `POST /v1/admin/clips/keys` | organiser key | `{label}` (1 to 40 printable characters, trimmed) | 200 `{id, key}`: `key` is `cw_<64 hex>`, shown this once (`autobracket admin clips key add <label>`) | 400 `bad_label` |
| `DELETE /v1/admin/clips/keys/{id}` | organiser key | none | 200 `{id, revoked: true}`, again the same (`clips key revoke <id>`) | 404 no such key |
| `POST /v1/admin/clips/backfill` | organiser key | none | 200 `{queued, windowed, no_replay}`: the sweep, run now (`clips backfill`) | — |
| `GET /v1/admin/clips/workers` | organiser key | none | 200 `{workers: [...]}` (`clips workers`) | — |

The admin routes are audited (`clips.key.add`, `clips.key.revoke`, `clips.backfill`).

**Card addresses.** `{kind}` is `player`, `move`, `whiff` or `moment`; `{account}` and
`{season}` are ids in plain decimal (no sign, no leading zero, at most 18 digits). `{card_ref}`
is empty for a player card; for a move or whiff card `<character>/<move>` or
`<character>/<move>/<variant>` (a fighter or `any`, a catalog move, `bare` or `fx`; the full card
names no variant); for a moment card its id in plain decimal. Any other spelling is 404, so each
card has one address. The collection and pack answers give each card's address as `view`.

**The card** (`GET /cards/api/view/...`):

```json
{"kind": "moment", "account": 3, "season": 2, "ref": "17", "view": "/cards/view/moment/3/2/17",
 "name": "P3", "face": "/cards/moment/17.png", "fighter": "falcon", "move": "knee", "title": null,
 "rarity": "secret", "foil": false, "season_no": 1, "season_name": "Season 1",
 "owned": null, "player": null,
 "source": {"set": 12, "game_no": 2, "stage": 31, "frame": 5,
            "opponent": {"account": 4, "name": "P4"}, "recap": "/ladder/sets/12/recap"},
 "clip": {"state": "ready", "url": "/cards/clip/17.mp4"}}
```

- `player`: `{rank, rating}` for a player card (404 when the player has no card that season),
  else null.
- Move and whiff cards exist while someone holds that exact key: `rarity` the best held copy's,
  `foil` whether any held copy is foil, `fighter` null for `any/<move>`, `title` the card's name.
- Moment cards exist when the moment's account and season are the path's and a pack gave it out
  or someone holds it; `rarity` is `secret`. `source.frame` is the Slippi frame of the moment;
  `source.recap` is the set's public recap address as the viewer may see it, or null.
- `clip.state`: `ready` (with `url`), `queued` (waiting or rendering, or a `ready` clip of an
  older game, side or frame than the moment's current one, until the sweep queues it again),
  `none` (no clip, or no job yet, or hidden). Player, move and whiff cards are always `none`: clips are for moment cards
  only.
- `owned`: the viewer's count when signed in and holding the card, else null.
- **Recap rule.** When either player of the moment's set turned public recaps off, anyone but the
  set's two players gets `source: null` and `clip: {"state": "none", "url": null}`.
- Headers: `Vary: Cookie`; `Cache-Control: no-store` signed in and on every error,
  `no-cache` for a signed-out moment answer.

**Clips** (`GET /cards/clip/{moment}.mp4`): served only while the job is `ready`, its
`(game_id, side, event_frame)` still match the moment's current game, side and frame, and the
viewer passes the recap rule; every other case is 404 (`no-store`). One byte range (`bytes=a-b`,
`bytes=a-`, `bytes=-n`) gets 206 with `Content-Range`; several ranges or a malformed one get the
whole file (200); a range wholly past the end gets 416 (`Content-Range: bytes */<len>`,
`no-store`, no `ETag`). `Range` is honoured on GET only. `ETag` is the clip's SHA-256 (quoted);
an `If-Range` that is not that tag gets the whole file. Always `Accept-Ranges: bytes`,
`X-Content-Type-Options: nosniff`, `Cross-Origin-Resource-Policy: same-origin`, `Vary: Cookie`.
`Cache-Control: public, max-age=300` while neither player opted out, else `private, no-store`.

**Jobs by id.** The routes under `/v1/clips/jobs/{job}` work on any job by its `clip_jobs` id;
the routes by moment (`/v1/clips/{moment}/...`) work on that moment's card job and answer as
before. The routes by moment are aliases, kept until the worker on every machine uses job ids.

**Claim.** `engine` 12–64 hex digits (lowercased), `slots` 0–8, `caps` at most 16 names of
`a-z 0-9 _ -` (repeats dropped). A worker whose `caps` hold `gpu`, `nvenc` and `highlight` gets
card and highlight jobs, each
`{job, job_kind: "card"|"highlight", moment (a card's moment, else null), game_id, port, from, to, kind: "moment", replay: "/v1/clips/jobs/{job}/replay", lease_secs: 120, heartbeat_secs: 30}`.
Any other worker gets card jobs only, in the shape it knows:
`{moment, game_id, port, from, to, kind: "moment", replay: "/v1/clips/{moment}/replay", lease_secs: 120, heartbeat_secs: 30}`.
At most `slots` minus the key's live leases are handed out, none without both `gpu` and `nvenc`
in `caps`. Eligible: `queued` with a window; `rendering` whose lease ran out (taking it over
counts an attempt; at 3 the job becomes `none`/`failed` and is skipped); `none`/`not_exact` with
a window and never failed `not_exact` by this `engine`. Order: `prio` (0 a player's clip, 1 an
automatic highlight, 2 a card), then the newest season first, then cards by moment id and
highlights newest first. A claim (and a heartbeat) stores `engine`, `slots`, `caps` and the time on the key.

**Heartbeat.** Every 30 s; a lease lasts 120 s from the claim or the last heartbeat. Each listed
job the key still holds live is renewed (`held`, or `held_jobs` for `job_ids`); every other
listed id is `lost` (`lost_jobs`) and is never revived. `jobs` lists card jobs by moment,
`job_ids` any job by id.

**Poster.** A JPEG frame of the clip (SOI at the start), at most 512 KiB, stored as
`<replay_dir>/ladder-clips/<job>-<sha[..12]>.jpg` and named in the job's `poster`; it may come
while the lease is held or after the job is `ready` (from the worker that rendered it). Any older
poster of the job is deleted.

**Upload.** A job already `ready` drops any upload: 200 `duplicate: true`, nothing written or
changed. Otherwise the checks run in the order of the table; the size limit is the server's
`[ladder] clip_max_bytes` (default 48 MiB, since a 1080p highlight is about 35 MB; 1 to 64 MiB; the route reads at most 64 MiB: a body
over 64 MiB is refused with 413 by the body limit before any check). The mp4
check is an `ftyp` box at offset 4 that fits the body. A good upload becomes `ready`
(`duplicate: false`), is stored as `<replay_dir>/ladder-clips/<job>-<sha[..12]>.mp4`, and any
older clip file of the job is deleted. Jobs are rows of `clip_jobs` (`job_kind` `card` with
`ref_id` the moment, or `highlight`); the card jobs migrated from `card_clips` (migration 0042)
kept `id = moment id`, so their files kept their names.

**Fail.** `not_exact` → `none`/`not_exact`, retried once per new engine build; `paused` →
`queued`, no attempt counted; `encoder`, `error` → an attempt counted, `queued`, or
`none`/`failed` at 3.

**Workers.** `{workers: [{id, name, caps, slots, engine, last_heartbeat_at, online, jobs,
job_ids, jobs_per_min, done_total, revoked}]}`, every key by id: `name` is the key's label, `online` a
heartbeat within 60 s, `jobs` the moments of the card jobs it holds a live lease on, `job_ids`
every job it holds a live lease on, `jobs_per_min` its `ready`
jobs updated in the last 600 s over 10.

**The leaderboard** (`GET /ladder/api/leaderboard`, `docs/ladder.md` "Routes") also carries
`season_id` beside `season` (the name) and `season_no`, and on each row `card`: true when the
player's season card has a page. The binder links season cards to
`/cards/view/player/{account}/{season_id}` when `card` is true; an anonymised player's row has
`card: false` (their card page is 404), and the binder links to `/ladder/players/{account}`.

## 10. Highlights

Short clips of moments of counted ladder games (`crates/server/src/highlights/`; the operator's
view is `docs/ladder.md`, "Highlights"). Every route answers 404 without `[ladder]`.

| Method | Path | Auth | Answer |
|---|---|---|---|
| GET, HEAD | `/clips/{share_id}.mp4` | public (a session counts for the set's players) | the clip, `video/mp4`, ranges; `?download=1` adds `Content-Disposition: attachment; filename="melee-rs-<share_id>.mp4"` |
| GET, HEAD | `/clips/{share_id}.jpg` | as above | the poster, `image/jpeg` |
| GET, HEAD | `/highlights/media/{share_id}.mp4`, `.jpg` | public | the clip and poster the Highlights page and the featured strips play |
| GET | `/v1/highlights?player=&char=&before=` | public | `{"clips": [ClipJson], "next": <highlight id>\|null}`: 30 per page, newest first |
| GET | `/v1/highlights/featured?player=` | public | `{"clips": [ClipJson]}`: the featured strip, up to 12 in rank order; with `player`, only that player's clips, and their Highlights page setting must allow them too |
| GET | `/v1/highlights/{share_id}` | public (a session counts for the set's players) | one `ClipJson` |

**Pages.** `GET /highlights`: the Highlights page (the list, with a player and a character
filter). `GET /highlights/{share_id}`: one clip's page, under the share rule above (the set's
players pass), with a video card in its head: `og:type video.other`, `og:video` and
`og:video:secure_url` (`{site}/clips/{share_id}.mp4`, 1920x1080), `og:image` and `twitter:image`
(`{site}/clips/{share_id}.jpg`, only with a poster), `twitter:card player`, `twitter:player`
(`{site}/highlights/{share_id}/embed`) and `twitter:player:stream`. `GET
/highlights/{share_id}/embed`: the bare player X frames, under the same rule. The two clip pages
are `private, no-cache`, `Vary: Cookie`, `X-Robots-Tag: noindex`, `Referrer-Policy: no-referrer`.
All three add `media-src 'self'` to the page policy; only the embed may be framed, and only by
`twitter.com`, `x.com` and their subdomains.

**Clip this** (one of the set's two players, signed in):

| Method | Path | Request body | Answer |
|---|---|---|---|
| GET | `/ladder/api/sets/{id}/games/{n}/clips` | none | 200 `{"series": [[frame, p], …]\|null, "lower_port", "side_a_port", "side", "first_frame": -123, "last_frame", "mine": [{"share_id", "from", "to", "state"}], "used", "limit": 5, "open_until"}`; 202 `{"waiting": true}` while the game has no win% row yet |
| POST | `/ladder/api/sets/{id}/games/{n}/clips` | `{"from", "to"}` (Slippi frames), CSRF | 201 `{"share_id"}` |

`n` is the game number. `p` is the lower port's win chance; `series` is null when the game has
no usable win% line. `side` is the caller's (0 is side a). The window is made valid before it
is stored: clamped to the game, cut to 8 s (480 frames), and a window under 4 s (240 frames) is
lengthened, the end first. The clip is a `player` highlight of the caller's side, rendered
before automatic clips. Refusals: 401 signed out; 403 without CSRF; 404 `no_game` (not a
counted game of a done ladder set, a test set, or the caller is not one of its players); 400
`bad_window` (`to <= from`, wholly outside the game, a game under 4 s, a malformed body); 409
`closed` (more than 7 days after the set ended); 403 `opp_clip_off` (the opponent's
`hl_opp_clip` is Off); 409 `limit` (5 clips by the caller in this set).

`share_id` is 32 lowercase hex digits; anything else is 404. `player` is an account id (either
side), `char` an external character id (either side), `before` the `next` of the page before.

**Visibility.** A clip is shown only when its render is `ready`, it is not hidden, its set is a
`done` ladder set (not a bracket set, not test data), and both players allow the use:

| Route | Use (account setting) |
|---|---|
| `/clips/...`, `/v1/highlights/{share_id}` | Share links (`hl_share`); the set's two players see their own clips whatever the setting |
| `/highlights/media/...` | Highlights page (`hl_list`) or Featured on site (`hl_feature`, a featured clip) |
| `/v1/highlights` | Highlights page (`hl_list`) |
| `/v1/highlights/featured` | Featured on site (`hl_feature`, a featured clip); with `player`, Highlights page (`hl_list`) too |

Anything not shown is 404, the same as an unknown id.

**ClipJson.** `{"share_id", "kind": "auto_swing"|"auto_kill"|"player", "created_at", "set_id",
"game_no", "stage", "players": [{"id", "name", "char", "costume"}, …] (side a first),
"subject": 0|1 (whose moment), "media", "poster" (null without one), "duration_frames",
"shareable"}`. `shareable`: the public share page exists (both players allow Share links); the
Highlights grid links a card to it only then.
`media` and `poster` are the share link's addresses from `/v1/highlights/{share_id}` and the
`/highlights/media/` ones from the list. Never a connect code; an anonymised player's name is
`player <id>`.

**Caching.** Files: `Cache-Control: private, no-cache`, `ETag` the clip's sha-256 (the mp4),
`Vary: Cookie`. The share link's files (`/clips/...`) are `Cross-Origin-Resource-Policy:
cross-origin`, since unfurls load them from other sites; `/highlights/media/...` stays
`same-origin`. The visibility check runs before the conditional answer, so a clip hidden or a
setting turned Off is 404 at the next request, never a 304. A 404 is `Cache-Control: no-store`.
`/v1/highlights` is `no-cache`; `/v1/highlights/{share_id}` is `private, no-cache`.
