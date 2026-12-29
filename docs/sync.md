# Sync (Pro): storage format and API contract

xtermium keeps everything encrypted on disk (`src/vault.rs`, `src/config.rs`). Sync uploads those same encrypted files. The server stores and returns opaque bytes and can't read sessions, hosts, users or tags. This document fixes the format the client writes, and the API a sync server has to offer. The client is `src/sync.rs` (Settings › Account and sync); there's no server code here.

The client belongs in this repository, under its Apache-2.0 license. The server is proprietary, lives elsewhere, and is not covered by this repository's license.

## What a device has

All files are in the data folder (`~/.xtermium`, or `XTERMIUM_HOME`).

| File | Synced | Contents |
|---|---|---|
| `sessions.xtm` | yes | sessions, folders (with tags), logins, tunnels, snippets, saved layouts and workspaces, sealed under the data key |
| `known.xtm` | yes | trusted SSH host keys, certificate authorities for SSH servers, RDP server keys and BMC certificates, sealed under the data key |
| `recovery.key` | yes | the data key, sealed under a key derived from the recovery passphrase |
| `settings.xtm` | only when ticked | this device's look and defaults (including the default SSH password); a copy without this device's own fields goes, see [Optional files](#optional-files) |
| `logins.xtm` | only when ticked | passwords remembered at a prompt |
| `background.xtm` | only when ticked | the window's background every workspace shows (a `data:` picture or shader source) |
| `background-<workspace id>.xtm` | no | a workspace's own background; it stays on the device |
| `sync.xtm` | no | the server revision this device last matched, and a digest of what was in sync then |

The **data key** is 32 random bytes. Each device keeps it in its OS keychain under service `xtermium` and account `data-key-<first 8 bytes of SHA-256 of the config dir path, hex>`.

## Formats

All integers are little-endian.

**Sealed file** (`*.xtm`): `XTM1` | nonce (24 bytes) | XChaCha20-Poly1305 ciphertext and tag. The associated data is the file's name without extension (`sessions`, `known`, `settings`), so a file can't be swapped for another. The plaintext is UTF-8 TOML. A fresh random nonce is used for every write.

**Recovery key** (`recovery.key`), TOML:

```toml
salt = "<16 bytes, hex>"
m_cost = 65536      # Argon2id memory, KiB
t_cost = 3          # Argon2id passes (parallelism 1, output 32 bytes)
nonce = "<24 bytes, hex>"
sealed_key = "<XChaCha20-Poly1305(data key), associated data 'recovery', hex>"
```

**Folder export** (`*.xtermium`, not synced): `XTMX` | salt (16) | m_cost (u32) | t_cost (u32) | nonce (24) | ciphertext and tag. The key comes from Argon2id over the export passphrase, the associated data is `XTMX`, and the plaintext is a TOML `Store` holding only that folder's sessions and folders.

Readers must refuse Argon2 parameters outside m_cost 8 MiB–1 GiB and t_cost 1–10, so a hostile file can't exhaust memory.

## Why this is post-quantum safe

Nothing uses public-key cryptography, which is what quantum computers break (Shor's algorithm against RSA and elliptic curves). XChaCha20-Poly1305 with 256-bit keys and Argon2id keep about 128-bit security even under Grover's algorithm. A new device gets the data key from `recovery.key` and the passphrase, so devices never need a key exchange, and the server never holds anything a quantum attacker could unwrap.

Transport (HTTPS) protects metadata only. The server should still offer hybrid post-quantum TLS (X25519MLKEM768) where the TLS stack supports it.

## API

Base URL `https://account.xtermium.com`, fixed in the app (`XTERMIUM_SYNC_URL` overrides it for development); JSON unless noted. Refusals carry `{"error": "<message for the person>"}`, which the client shows as it is. The server is proprietary and lives in its own repository; this is the contract both sides read.

### Account

There is no password. A person signs in with an account they already have at Google, GitHub or Discord, in their browser; the app never sees those credentials, and the server keeps no password. The desktop app uses the OAuth device flow (RFC 8628): it asks the server for a code, opens the system browser on the server's page, and polls until the person approves there. No local listener and no deep link. The recovery passphrase stays separate and never leaves the device. Sync is on exactly while signed in; turning it off signs out.

| Method and path | Body | Response |
|---|---|---|
| `POST /auth/device/code` | `{"client_id": "xtermium-desktop"}` | `200 {"device_code": "...", "user_code": "ABCD2345", "verification_uri": "https://account.xtermium.com/device", "verification_uri_complete": "https://account.xtermium.com/device?user_code=ABCD2345", "expires_in": 600, "interval": 5}` |
| `POST /auth/device/token` | `{"grant_type": "urn:ietf:params:oauth:grant-type:device_code", "device_code": "...", "client_id": "xtermium-desktop"}` | `200 {"access_token": "...", "token_type": "Bearer"}` once the person approved; until then `400 {"error": "authorization_pending"}`. Also `400` with `"slow_down"` (poll 5 s slower), `"expired_token"` (ask for a new code), `"access_denied"` (the person refused), `"invalid_grant"` (unknown or already used code) |
| `GET /v1/account` | | `200 {"email": "...", "name": "...", "image": "<url or null>", "pro": {"active": true, "plan": "monthly" or "yearly" or null, "until": <unix seconds or null>, "status": "<Creem's status or null>"}}` |
| `POST /v1/account/portal` | | `200 {"url": "..."}`: Creem's customer portal (cancel, change the card, invoices); `404` when the account has no subscription yet |
| `POST /auth/revoke-sessions` | | `200`; every session of the account ends ("sign out everywhere") |
| `POST /v1/account/logout` | | `204`; the token stops working. The client forgets it whatever the answer |

- The app shows the code large and opens `verification_uri_complete`; it polls every `interval` seconds and adds 5 s on `slow_down`. A code is good for 10 minutes and single use: a second `token` call after a success gets `invalid_grant`.
- `access_token` is the bearer token for every other call. The app keeps it in `settings.xtm`, which is sealed with the data key like every other file, and leaves it out of backups, exports and troubleshooting bundles.
- Sessions last 90 days, renewed to the full 90 whenever used, at most once a day. On vault and account calls, `401` (or `403`) as the server's own JSON `{"error": …}` means signing in again. On Co-op calls the server's sentence is shown instead. The same status as an HTML page is Cloudflare's bot block or challenge: the app always treats it like `503` (try later) rather than signing out.
- Adding a second sign-in provider, or removing one, happens on `https://account.xtermium.com/account` in the browser. Pro is bought at `https://account.xtermium.com/checkout/monthly` or `/checkout/yearly` (the page signs the person in first, then opens Creem's checkout).

### Vault

`Authorization: Bearer <token>` on every call. Uploading needs Pro: `PUT` answers `402 {"error": "..."}` without it, and the client shows the message as it is with a link to get Pro. The cloud copy is kept only while Pro is on: within the hour after Pro ends (the paid period of a cancelled subscription, a failed renewal's 7-day grace, a refund), the server deletes every revision, and `GET` answers `404`. The client changes nothing on this device then: a sync finds no cloud copy, tries to upload it as the first one and gets `402`, so every file stays as it was. It drops Pro (`sync_pro`) on that `402` and asks `GET /v1/account` again, as it does at every start. With Pro again, the next sync uploads this device's data as revision 1. `DELETE` works without Pro.

| Method and path | Body | Response |
|---|---|---|
| `GET /v1/vault` | | `200 {"revision": n, "files": {"sessions": "<base64>", "known": "<base64>", "meta": "<base64>", plus any optional files the revision has}, "recovery": "<recovery.key text>", "updated": {"at": <unix seconds>, "ip": "<address>", "location": "<city, country>"}, "quota": {"used": <bytes>, "total": <bytes>}}`, or `404` when the account has no vault yet |
| `PUT /v1/vault` | `{"base": n, "files": {...}, "recovery": "..."}` | `200 {"revision": n+1, "quota": {...}}`, `402` without Pro, `409 {"revision": m}` when `base` isn't the current revision, or `413 {"error": "..."}` when a file is over its cap or the upload would go past the account's storage |
| `DELETE /v1/vault` | | `204`; removes everything stored for the account |

- **Revisions:** an integer that grows by one with every accepted `PUT`. The server stores whole files and never merges. Every accepted `PUT` is a new, immutable revision on the server; the last 10 are kept so the operator can roll a bad sync back.
- **`meta`:** a sealed file (associated data `meta`, TOML `device`, `os`, `at`) naming the device that uploaded the revision. Stored and returned like the other files; older uploads may lack it.
- **`updated`:** what the server saw of the `PUT` that made the current revision: when, from which IP address, and the city and country it maps to. All fields optional.
- **`quota`:** the account's storage, bytes held and bytes allowed. `used` counts the current revision's raw files; `total` is 10 MiB. The client shows it as a bar in the account menu and in Settings › Account and sync, warns from 95% that past 100% nothing more syncs, and at 100% that nothing does. Pictures used as session and folder icons are what takes the room: they travel inside `sessions`.
- **Caps:** `sessions` up to 10 MiB, `known` 1 MiB, `meta` 16 KiB, `recovery` 4 KiB, and the optional files below; a `PUT` body up to 14 MiB. Over any of them, or over the total: `413`, and nothing is stored.
- **Malformed upload:** bad base64, or a missing `base` or `recovery`: `400 {"error": "…"}` with the server's sentence, and nothing is stored.
- **Optional files:** settings, saved logins and backgrounds travel too, when ticked (below).
- **Retried `PUT`:** the same request sent again after a timeout answers `200` with the same revision; no second revision is made.
- **Conflicts:** when this device and the server both changed since the last sync, nothing is merged. The client shows both sides (last change, device, OS, and for the server's copy the IP address and location from `updated`) and the person keeps one: "this device's" puts with the current revision as `base`, "the cloud's" replaces the local files. A `409` during that put means a third change arrived: the client looks again.
- **First device:** if `GET` returns 404, upload the local files and `recovery.key`. Signing in turns sync on; the first device's first upload waits for a recovery passphrase.
- **New device:** after `GET`, ask for the recovery passphrase, unwrap the data key, store it in the keychain, and write the files.
- **When the client syncs:** at start and on "Sync now". When a sync fails with `503`, with Cloudflare's own `502`, `504` or `520`–`530` (the server or its tunnel is down), or with a network error, it retries on its own with exponential backoff and jitter (30 s, doubling, capped at 30 minutes); after a day of failing it stops and shows "Syncing issue, try later…". "Sync now" or a success resets that. The app keeps working with its local data throughout. If only one side changed since the last sync, its copy replaces the other's whole, so deletions carry over; if both did, the person chooses (above). Something edited while the cloud's copy is on its way counts as a change here too. Taking the cloud's copy over data of this device's own keeps a restore point of that first.
- **Joining with data of its own:** the person chooses between the device's data and the account's, the same way; either way every local file, settings included, is then encrypted again under the account's data key.
- **`429`:** too many requests; `Retry-After` says how many seconds to wait. `GET /v1/vault` is limited to 120 an hour per account: `recovery.key` rides along in every answer and allows offline passphrase guessing, so the client also requires passphrases of at least 12 characters. That `429` carries the seconds until the account's oldest download leaves the hour.
- **Per-minute limits**, each a `429` with `Retry-After: 60`: 300 requests per IP address on every route, 60 per bearer token on `/v1/vault`, and 20 per device code on `/auth/device/token`. Better Auth adds its own 15 a minute on `/device/token`. Co-op's passcode tries are limited too (5 a minute per account); that `429` carries its own sentence.
- **The sign-in poll gives up on a `429`:** the app doesn't retry it, the sign-in stops with an error and the person starts again. Vault calls treat a `429` as try later; Co-op calls show the server's sentence for its own JSON `429` and retry, and treat Cloudflare's HTML `429` as try later.
- **`503`:** the server is away (`Retry-After: 30`; minutes, hours at worst). Never a bare 500.

A ring lasts 7 days at most on the server (`GET` answers `404 {"error": "That ring has ended."}` after that, which the app reads as ended), or until the owner has been away for as long as Settings › Account and sync › Terminal Co-op says. The relay lets an endpoint in for a day from when the server last heard its id, so each app sends its id to `POST /v1/coop/node` again every 6 hours while its ring is on.

### Reachable computers

A computer with Settings › Account and sync › "Let your other computers reach this one" (`reach` in `settings.xtm`, off by default, never synced) stands by while it is signed in, its data is open and xtermium is unlocked. The account's other computers list it and open every tab it runs, over the same relay and the same messages as a ring. Needs Pro on the account. The routes are `docs/api.md` "Reachable computers" in the server's repository.

- **A computer's own key:** each computer keeps one iroh key for this (`reach.xtm`, sealed, on that device only, in no backup), so its endpoint id is the same every time and a paired computer knows it again.
- **Standing by:** that key's id sent to `POST /v1/coop/node`, an endpoint that accepts only ALPN `xtermium/reach/1`, then `POST /v1/coop/devices` with `{"node", "name", "os"}` (the computer's name; `windows`, `macos` or `linux`) at once and every 60 s. `402` without Pro: the app stops standing by and asks again every 5 minutes. `DELETE /v1/coop/devices/:id` when it stops (turned off, locked, a ring started or joined there, xtermium quit); a computer that just vanished leaves the list by itself after 3 minutes.
- **Reaching:** `GET /v1/coop/devices` (the account's computers seen in the last 3 minutes; `402` without Pro), then the app dials the one picked with its own key.
- **The opening:** the dialer sends `Hello`, then `Proof`, then `Pair` (`code`: the pairing code, or "" from a computer paired before; `os`: its system); the computer reached checks the proof, asks `GET /v1/coop/node/:id` whether the dialer's endpoint is this account's (`{"mine": true}`), checks the pairing (below), and only then answers with its own `Hello` and `Proof`, which the dialer checks. A dialer that isn't paired, or whose code is wrong, gets no answer and QUIC close code 5. Code 6 says the computer reached couldn't confirm it with the server (away, or it refused the pairing); a code typed right is then still good.
- **Pairing, once per computer:** the computer to reach shows a code (8 characters of the passcode alphabet, made on that computer, good for 10 minutes, for one computer and for 5 wrong tries; the server never sees it). Typed on the other computer, it travels in `Pair` over the connection both ends have just proved. The computer reached then sends the pair to the server (`POST /v1/coop/pairs` with both endpoint ids, names and systems; a refusal there is no pairing), writes the dialer into its own list and answers; the dialer writes the computer into its list and closes. From then on the dialer sends `Pair` with no code and its endpoint id is what is checked: it must be in the reached computer's own list, and still in the server's (`GET /v1/coop/pairs?host=<id>`, asked at every connection and every minute while standing by; no answer is a no). The server's copy exists so the account page can remove a pairing: one missing there is dropped from the computer's list and cut off if connected. Nothing the server says adds a computer. `POST /v1/coop/pairs/seen` marks when a paired computer last got in; `DELETE /v1/coop/pairs/:host/:guest` when the pairing is removed in the app, at either end (the computer reached removes it, or the other one forgets it), and again later if the server was away. Eight computers paired with one at most. A proof is an empty message sealed with XChaCha20-Poly1305 under SHA-256(`"xtermium reach 1"` | data key), with `reach 1 <side> <reached endpoint id> <dialing endpoint id>` as the associated data (`side` is `guest` or `host`). Every synced computer of an account holds the same data key and the server never does, so the server (or someone signed in to the account without its data) can't open a computer's tabs; the two endpoint ids are the ones QUIC authenticated, so a proof is no use on another connection or sent back.
- **After that** the computer reached is the owner of a ring with no passcode: every tab it runs is shared while someone is connected (the ones opened since too), terminals take the dialer's typing and its desktops, websites and consoles are the dialer's to drive without an ask. What a ring's viewer may not do holds here too (no owner shortcuts, nothing to or from a clipboard on a desktop).

### Optional files

Four ticks in Settings › Account and sync (`sync_settings`, `sync_backgrounds`, `sync_logins`, `sync_ssh_keys` in `settings.xtm`, all off by default) add files to `files`. Each is the base64 of a sealed `.xtm` file whose associated data is its name, so one can't be passed off as another.

| Name in `files` | Cap (sealed file) | Tick | Contents |
|---|---|---|---|
| `settings` | 256 KiB | Settings (look and defaults) | `settings.xtm`'s TOML without this device's own fields (below) |
| `logins` | 1 MiB | Saved logins and passwords | `logins.xtm`'s TOML (`[[login]]` tables) |
| `ssh-keys` | 1 MiB | SSH keys | TOML `[[key]]` tables (`name`, `private`, `public`): the key pairs in `~/.ssh` as `sshkeys::bundle` finds them, the files' text unchanged (a passphrase-protected key stays protected by its passphrase too). A certificate beside a key (`<name>-cert.pub`) stays home: authorities renew it often, and pulling never replaces a file, so the copy would only go stale |
| `background` | 3.5 MiB (3 670 016 bytes) | Backgrounds | the text of `background.xtm`: a `data:` URL or shader source, or empty for none. `background-sidebar` and `background-bar` are no longer sent or read by the app |

- **Absent means not synced by that device.** A file is in a `PUT` only when its tick is on and the file exists. The server keeps nothing for a missing one in the new revision (a revision is a whole snapshot, never a merge), and `GET` returns only the files the current revision has. So a device that leaves a tick off drops the cloud's copy of that file when it uploads; a device that has it ticked sends it again at its next sync.
- **Pulling** takes the cloud's copy of each file the device has ticked and writes it under the same name, sealed with the device's data key. A ticked file the cloud lacks leaves the local one alone (nothing is deleted), and a file that doesn't open counts as absent. Settings are applied at once (terminals restyle, the other windows follow); a background gets a new `stamp` so windows fetch it again, its `kind` follows its data (`data:` is a picture, anything else a shader) and its `name` is cleared; saved logins replace the device's whole list; SSH keys are only added: a key pair whose name `~/.ssh` lacks (private or `.pub`) is written, one already there is kept even if it differs, a name that would leave `~/.ssh` is skipped, and nothing is ever deleted.
- **Digest:** a ticked file is part of the device's digest, so turning a tick on (or off) counts as a change of this device, and the next sync uploads. A file over its cap is not sent and is left out of the digest, so it never shows up as a change that can't sync. A background is a `data:` URL, a third bigger than the picture; the cap leaves room for the 2.5 MB picture the app takes at most.
- **Quota:** these files count in `used` and in the total.
- **The settings copy** has the device's own fields at their defaults, the same from any device, so applying it elsewhere is no change of that device's own and the copies don't trade back and forth. Those fields stay as they are on the pulling device: `sync`, `sync_token`, `sync_email`, `sync_pro`, `sync_settings`, `sync_backgrounds`, `sync_logins`, `sync_ssh_keys`, `reach` (a pulled copy must not make a computer reachable), `ssh_keys_dir`, `automation`, `automation_port`, `automation_network`, `automation_token` (a pulled copy must not open a listener), `agent_rule`, `agent_log`, `agent_grants` (what assistants may do here is this device's to say), `workspace`, `start_at_login`, `high_priority`, `custom_css`, `ssh_password` (passwords travel only in `logins`), `open_in`, `sidebar_sort`, `sidebar_width`, `sidebars`, `sidebar_collapsed`, `guide`, `guide_done`, `workspace_backgrounds` (a workspace's own background stays on its device, file and setting), `background_sound.on` (a pulled copy must not start listening to what the computer plays; how strong the effects are does travel), and the background's `kind`, `name` and `stamp` (what is behind the window is its own file; `show` and `fit` do travel).

### Terminal Co-op

Pro people share tabs with up to eight more over iroh (QUIC, hole punching, our own relay `https://relay.xtermium.com`, or `XTERMIUM_COOP_RELAY`; no n0 relays or discovery). The server is only the rendezvous: the routes and tables are `docs/api.md` "Co-op rings" in the server's repository, and the client (`src/coop.rs`) uses them like this. Every call is bearer-authenticated; a refusal is `{"error": "<message>"}`, shown as it is.

- **Our address:** `{"id": "<NodeId>", "relay": "<url or null>", "addrs": ["ip:port", …]}`, sent when a ring starts (`POST /v1/coop/rings`) and when joining (`POST /v1/coop/join`). `relay` is our relay or `null`: the server refuses a node that names another, and so does the app before it dials one (iroh connects to any relay an address names). The endpoint speaks only the relay protocol's version 3, which iroh 1.6 brought. Each ring gets a fresh iroh key, dropped with the ring. Before the key is bound, its id goes to `POST /v1/coop/node` (`{"id"}`, any signed-in account): the relay lets an endpoint in only when the server knows its id as a signed-in account's. Pro is checked by `POST /v1/coop/rings` and when the owner approves someone (`POST …/members/:user` with `approved`, `402` without it).
- **Owner:** `POST /v1/coop/rings` (needs Pro, `402` otherwise), then `GET /v1/coop/rings/:id` every 2 s while the dialog is open (pending requests, the passcode), `POST …/members/:user` with `approved` (and `"view_only": true` to let the person in only to watch, or to switch someone already in between watching and typing; every member object carries `view_only`, and the owner's app is what drops a watcher's typing, pastes, clicks and asks for control) or `kicked`, `POST …/members/:user/name` with `{"name"}` (the owner gives someone another name for this ring; everyone in it reads the new one at their next look), `POST …/passcode`, `DELETE …/rings/:id`. Pro is read again every 5 minutes (`GET /v1/account`) while a ring is open; without it the ring ends. The owner's app accepts a connection only from a NodeId the server lists as `approved`, and only when the Hello names that member's user id. A kick or a switch to watching holds in the owner's app at once, over the server's list and against a redial, and is sent again until the server has taken it.
- **Viewer:** `POST /v1/coop/join` with the passcode, then `GET /v1/coop/join/:ring` every 2 s until `approved` (every 5 s after), then it dials the owner's address; `POST …/rings/:id/leave` to leave. A member of an ended ring gets `200 {"state": "ended"}`; `404` means no such ring, or not a member of it. Someone the owner kicked polls `kicked`; asking again with the passcode (`POST /v1/coop/join`) puts them back as `pending`, and only the owner's `approved` lets them in again.
- **Between the apps** (ALPN `xtermium/coop/1`): one bi-stream for control, postcard messages behind a 4-byte big-endian length (`Hello`, `Share`, `Unshare`, `Resize`, `Cursor`, `Refresh`, `Input`, `Kicked`, `Ended`, since protocol version 2 `Copy` and `Selection`, since version 3 `Selected`, since version 4 `Control` and `Ask` (one person at a time drives a shared desktop, website or console), since version 5 `Click` (everyone's clicks, drawn for the ring), since version 6 `Proof` and `Pair` (between one account's computers, below), since version 7 an editor tab's `Share` and `Doc`, and since version 8 `Log` (the owner's word on whether they keep a log of the ring, below); a Hello is followed by one byte, the sender's protocol version, which older apps ignore, and messages of a version go only to apps that sent at least that version), and one uni-stream per shared tab carrying `Frame` messages: the bytes the tab's own window gets, less the owner's selection. In a shared terminal everyone has their own selection and everyone sees all of them: a viewer's is kept and drawn by their own window, in the stable rows the frames' `meta.shared` numbers; each person's goes to the others as `Selected` (its ends, or none), a viewer's through the owner, who sends its own too, and every window draws the others' in their ring colours. A viewer's copy is a `Copy` with its ends that the owner answers with a `Selection` (the ends widened to words or lines, the text, at most 512 KB) for the viewer's clipboard; their paste is `Input` with `Paste`, at most 128 KB, typed by the owner's terminal as a paste. Shared desktops take nothing to or from a clipboard and no files: the owner's app refuses a paste and any text longer than a key types. Nothing of the tabs goes through the server.

#### The ring's log

The computer that starts a ring keeps a log of it (`src/coop_log.rs`), unless "keep a log" is off (`coop_log` in `settings.xtm`, on by default). Reaching your own computer keeps none.

- **What it holds:** the ring started and ended (and why); who asked, was approved (to type or to watch), declined, switched, renamed, removed, left, lost the connection and came back; whether a connection is direct or through the relay; tabs shared and stopped, as session name, kind and host (never the title a program set); control of a desktop asked, turned down, given and taken back; and that someone typed, pasted or clicked in a tab, one row per person, tab and minute with a count. Names and account ids are the ring's. **Never** what was typed or pasted, terminal output, pictures, passcodes, keys or anyone's address: the input's kind is all that is taken from it (`acted`).
- **Where:** `coop-log.xtm`, sealed with the data key, on that computer only. It isn't synced, backed up, sent to guests or the server, or shown by any tool. The newest 50 rings, 90 days, 1000 rows a ring (past them, repeated asks for control, reconnects and leavings go first). Requests to join are read every 5 s while the passcode works or someone waits, with the dialog closed too. Tabs are named as the tab strip shows them, without the title a program set, and control and direction marks are left out of names. It is written 2 s after a row, at lock and at quit; a failed write is tried again and never touches the ring, and a file that can't be read is left as it is.
- **Reading it:** `coop_log`, `coop_log_export` (CSV, or JSON; times are ISO 8601 with the zone; CSV cells starting with `=`, `+`, `-`, `@`, a tab or a return get a `'` in front, and semicolons and tabs in a cell become commas, so a spreadsheet that splits on them finds no cell of a name's own) and `coop_log_delete`, all refused while locked. Export needs the ring's log on this computer, so a guest has nothing to export.
- **Guests are told:** the owner's app sends `Log(true | false)` when someone connects and at each change, only to apps of protocol version 8. An older app is not told and works as before.
