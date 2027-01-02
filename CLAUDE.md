# xtermium: notes for agents

A terminal and session manager (SSH, SFTP, RDP, VNC, telnet, serial, BMC consoles, websites,
tunnels) for sysadmins. Rust backend on tokio + Tauri 2, Svelte 5 UI.
README.md is a light overview for users; the details (menus, limits, formats, flows) live in the
wiki, https://github.com/xtermium/xtermium/wiki. This file is how it's built and how the owner works.

## How it fits together

- **Backend owns all state and connections** (`src/main.rs`: `App` in Tauri state, every
  `#[tauri::command]`, registered in `generate_handler!`). The UI calls commands and listens to
  events (`emit` reaches every window, and so does `emit_to` for a page that uses plain `listen`;
  what one window alone must do goes by `emit_to(label, …)` and is heard with state.svelte.ts `mine`). Commands that create windows must be
  `async` (a sync one deadlocks on Windows). Background connection tasks ask the UI for
  passwords and confirmations through `src/prompt.rs`.
- **Terminal tabs** (`src/term.rs`): wezterm-term VT engine; `Inner::frame()` diffs the visible rows
  and streams only changed rows (runs of same-styled cells), meta (cursor, title, scroll…) and the
  style over a per-tab `Channel`. `ui/lib/Terminal.svelte` keeps the screen model and paints it
  (WebGL glyph cache in `glyphs.ts`, Canvas2D fallback). This is the hot path: measure before and
  after changing `frame()`, `advance_bytes` or `draw()` (a throwaway `#[ignore]` timing test works).
- **RDP** runs in a helper process (`rdp/`, its own crate and Cargo.lock, IronRDP) spoken to over
  stdin/stdout (`src/rdp_proto.rs`); `src/rdp.rs` relays frames to the UI and keeps the picture.
  The helper reconnects by itself after a network loss (same trusted key, no prompt) and keeps
  input in one ordered queue, typed text paced (`PACE`); the UI sends `release` when the view
  loses the keyboard and lock-key states as `sync`. A typed character goes with its key
  (`ToHelper::Typed`): to Windows and GNOME as the character, to xrdp (`takes`), which only
  types what the announced layout's keymap has, as the key, as mstsc sends it, but only for what
  that keymap lacks (`Keys::as_key`): the rest of Latin goes as the character. FreeRDP's shadow server
  drops every character, though it says it takes them: it gets keys alone. A Co-op viewer's
  text never carries its key (`coop.rs` `viewers_input`). The picture comes over the graphics pipeline
  (egfx), held to two frames in flight until the view acks `rdp_drawn`; H.264 is decoded by the
  system (`rdp/src/h264.rs`: Media Foundation, VideoToolbox, the distribution's libopenh264) and
  RemoteFX tiles on every core (`rdp/patches/ironrdp-graphics`); the clipboard is
  `rdp/src/clip.rs` (files from the desktop via `rdp/src/ole.rs`, Windows). While a view has the
  keyboard, rdp.rs `grab` takes Win+…, Alt+Tab and Ctrl+Esc for it: on Linux by GDK's keyboard
  grab, on macOS by turning the system's shortcuts off, on Windows by a low-level hook, which
  Windows calls while our own window is in front only because main.rs sets
  `device_event_filter(Always)` (tao's raw input otherwise silences it): keep that line.
  VNC carries no files: those dropped or pasted on its desktop go to the tab's file panel (`Rdp.svelte` `onfiles`,
  `FileList.svelte` `bring`), which uploads them over SFTP to the login's desktop folder (`files_desktop`).
  VNC is in-process (`src/vnc.rs`), and so is telnet (`src/telnet.rs`, with RFC 854 option
  negotiation). Websites and BMC consoles are native child webviews laid over
  the tab (`src/web.rs`, `src/kvm/`), hidden while a dialog/menu overlaps them; for iDRAC
  consoles `src/kvm/relay.rs` is a local WebSocket-to-TLS relay that trusts only the BMC's
  pinned certificate.
- **Windows have no system title bar** (`own_bar` in main.rs: no decorations on Windows and Linux,
  the overlay style with its own three buttons on macOS). `ui/lib/TitleBar.svelte` draws the bar
  in the main window and detached ones: Tauri's `data-tauri-drag-region` moves the window, the
  buttons call the window API (`capabilities/default.json`), and its centre (App.svelte `.where`)
  names the focused tab and opens the palette, empty while locked. The page, dialogs and the lock start
  under it (`--titlebar` in app.css, 0 in full screen).
- **Several windows** (`src/wins.rs`, whose top says the rules): `main`, then `win-2`, `win-3`…
  ("New window", `window_new`) run the same App.svelte, each with its own tabs, over one `App`.
  Settings, sessions and the workspace in use are every window's: the one that changes them stores them
  and `wins::tell_others` has the rest show them. The leading window (`wins.leads`) does what is
  done once (a ring's tabs, notes), `wins::front` is where new tabs go, and what a window says of
  its own tabs (`set_broadcast`, `save_tabs`, `tray_tasks`) is kept by its label. Closing one hands
  its tabs to another (`give-tabs`, `tabs_give`, `take-tabs`), so nothing in it ends; `main` is only ever
  hidden. Look windows up with `get_window`/`windows`: Tauri leaves one with a website's view in it
  out of the `webview_window` ones.
- **Tabs moving between windows**: a terminal, RDP or VNC tab's output channel can be swapped
  (`Tab::attach`, command `tab_attach`), so `detach_tab` opens a window `tab-<id>`
  (`ui/lib/Detached.svelte`, chosen in `ui/main.ts` by `window.__DETACHED__`) that attaches to the
  running backend tab. Views take an `attach` prop and have `release()` so unmounting doesn't end
  the session. Closing a detached window puts the tab back (Rust `on_window_event`).
- **A server's CPU, memory and disk** (`src/stats.rs`): one extra channel on an SSH tab's own
  connection runs an `sh` loop that answers each line sent to it with a block, so the app keeps the
  time and the loop ends with the channel. Only for servers calling themselves OpenSSH or Dropbear,
  only while that tab's status bar asks (`tab_info`'s `stats`; not minimised, hidden or locked), and
  never again on a connection after one refusal or answer not understood: the terminal comes first.
  Nothing is sent before the script says hello, a session can turn it off (`no_usage`), and the
  channel is given up when the server has no room for another (`Conn::session`, which every
  later session channel on a tab's connection goes through).
- **A server's ports opened here** (`src/ports.rs`): an SSH tab's ticked ports are listened for on
  127.0.0.1 and each connection is a `direct-tcpip` channel on the tab's own connection, for as long
  as it is up (`Link::ports`, one `Forwards` a tab, kept through a restart). Never opened by itself:
  only the person's ticks, remembered in the saved session (`Ssh::ports`, `ports_off`), which the
  backend writes; the switch and the ticks are the session's, so a second tab of it doesn't open
  them again. `::1` stays bound beside each listener, so no later program takes `localhost`. A closed
  tab holds nothing open (`ports_hold`). A tab an assistant opened (`open_term`'s `assistant`) or
  connected again (`key` r) leaves them closed, and `session_save` can't set them. The listing is one command on a `Conn::session` channel, only while
  the panel asks, only of OpenSSH and Dropbear. Commands `ports_state`, `port_open`, `port_close`,
  `ports_reopen`, `ports_hold`, `ports_all`; the event `ports` (the tab's id) says a tab's have changed.
  UI: `Ports.svelte` (the panel under a tab), `forwards.svelte.ts` (every tab's open ports, for the
  tab icons and the Tunnels window).
- **Sending files to one person** (`src/send.rs`; the disk side, with the checks on what the other app
  sends, in `src/send_files.rs`): its own server session, endpoint and ALPN beside Co-op, resumable,
  paced to 3 MB/s through the relay only; see docs/sync.md "Sending files". No tool or CLI word, on
  purpose. A local test relay needs `relay_urls` in its config: `--dev` alone turns relay protocol 3 off.
- **Broadcast** (`src/broadcast.rs`), **file panel** SFTP/SMB (`src/files.rs`), **tunnels** with
  traffic (`src/ssh.rs`, `src/flow.rs`), **automation** = MCP over HTTP on 127.0.0.1 with a token
  (`src/automation.rs`; on the network, HTTPS with a self-signed certificate kept in
  `automation-cert.xtm`, plain HTTP still taken from loopback for the CLI and agent tabs) and
  the `xtermium <command>` CLI (`src/cli.rs`) calling the same tools; website tabs are driven
  by scripts run through their own view (`web.rs` `page_*`, `web_*` tools; screenshots through
  WebView2 DevTools, Windows only),
  **Terminal Co-op** (`src/coop.rs`: Pro people share tabs with up to eight more over iroh, QUIC
  with our own relay; the sync server only introduces them, see `docs/sync.md`. The owner lets
  someone in to type or only to watch (`view_only`, enforced by the owner's app in `may_drive`; a shared desktop or editor tab is
  driven by the one guest the owner gave control to),
  and the same star carries **reaching your own computer**: a computer with Settings › Account
  and sync › "Let your other computers reach this one" stands by as the owner of a ring of its
  own (`reach_keeper`, never while locked), and another computer of the account opens every tab
  it runs once both ends have proved the account's data key (`prove`, `Msg::Proof`, protocol 6)
  and the dialer is one paired with it, once, by a code it showed (`Msg::Pair`, `take_code`;
  `reach.xtm` holds this computer's endpoint key and who it is paired with, the server's copy of
  a pairing only ever removes one). A shared tab's frames
  are teed to a second sink, `Tab::share` in term.rs, rdp.rs and vnc.rs (a terminal's without the
  owner's selection: everyone selects on their own, a viewer's read by `Tab::pick`, and every
  selection travels as `Msg::Selected` for all windows to draw in the selecting person's ring
  colour; website tabs (Windows) and BMC consoles go to the ring as JPEG pictures, `web.rs`
  `page_jpeg` / `console_jpeg`; a guest given control drives a shared desktop, website or console,
  `Msg::Control` / `Ask`, and clicks travel as `Msg::Click`, protocol 5; in a website it copies and pastes
  with its own clipboard, and nothing it does may reach the owner's: web.rs `site_input` and `GUEST`), and a viewer's backend hands
  them unchanged to the channel `Terminal.svelte` / `Rdp.svelte` already decode; viewers' input goes
  through the owner's own key and mouse paths, never broadcast, and stops while xtermium is locked),
  **cloud sync** (`src/sync.rs`, end-to-end encrypted), **tray / keep running** (`src/tray.rs`),
  **one instance per data folder** (`src/instance.rs`; a second start shows the window, or opens
  another with `start_new_window`, and passes on `--open-here
  <folder>` from File Explorer's "Open in xtermium", `src/explorer.rs`, HKCU registry, Windows),
  importers (`src/formats/`), **AI agent sessions' MCP servers and skills** (`src/agent_mcp.rs`:
  read from each tool's own config, turned off per session), **Settings › SSH keys**
  (`src/sshkeys.rs`: the key pairs in `~/.ssh`), SSH certificates (`src/certs.rs`: a key's
  own, offered before it, and servers' ones by the authorities in `Known::ca`) and FIDO2 security keys
  (`src/fido.rs`: through the agent, on Windows through webauthn.dll too), path-field suggestions (`src/paths.rs`), dates and the time zone (`src/clock.rs`), and **around the app itself** (`src/support.rs`): desktop
  notifications and start-at-login (Tauri plugins), the process priority, the login shell's
  environment for programs the app starts on macOS and Linux (`shell_env`: PATH and exports an
  app started from the desktop lacks; Windows npm `.cmd` shims go through cmd, `term::through_cmd`), the build number
  (`XTERMIUM_BUILD`, stamped by release.yml) with the GitHub release check, the troubleshooting
  bundle, `custom.css` in the data folder (the UI applies it; a changed one is kept only on a yes
  within 30 s), and the native picker for background files.
- **Updating itself** (`src/updater.rs`, Tauri's updater plugin): only a copy put there by our own
  installer, the macOS app and the AppImage; `found_by` tells those from a package manager's copy, which gets
  that manager's command, and a portable one, which gets the download. Off while `pubkey` in
  tauri.conf.json is empty. nightly.yml and release.yml sign with the secret
  `TAURI_SIGNING_PRIVATE_KEY` when there is one (`scripts/signed.json`; the bundler refuses to sign
  while `pubkey` is empty, so the key goes in the config first) and publish the `latest.json`
  installed copies read (`scripts/updater.mjs` for nightlies). A debug build takes another key and
  address from `XTERMIUM_UPDATE_KEY` and `XTERMIUM_UPDATE_URL`.
- **In a Flatpak** (`src/flatpak.rs`; `inside()` is the one test): a program meant for the person's computer
  (a shell, an agent's command, docker, `code`, the login shell's environment) is started through
  `flatpak::on_host` (a `Command`) or `on_host_pty` (a terminal's), which run it by `flatpak-spawn --host`
  with its environment in a file; every new start of such a program goes through one. Programs of xtermium's
  own (the RDP helper, another profile) stay inside. The update is Flatpak's (`found_by`), start at sign-in is a
  desktop entry that runs the Flatpak, and the tray icon is written where the sandbox shares a folder.
- **The sound backgrounds hear** (`src/sound.rs`; `sound/ear.rs` says a hit the moment something sudden
  falls, no tempo worked out, as keenly as `background_sound.sense`) is listened to only while some window says it needs
  it: `sound_listen` is a lease of 5 s, renewed by a page that is really drawing.
- **A GIF behind something is an `<img>`, never a CSS background** (backdrop.ts `picture`): WebKitGTK with
  GPU buffers doesn't repaint a background for its next frame. Don't turn the buffers off for it
  (`WEBKIT_DISABLE_DMABUF_RENDERER`), as xtermium did on X11 up to 2026-12-28: terminals crawl without them.
- **Sync commands run on the main thread.** One that may read the clipboard (`term_key`,
  `term_mouse`) is `async`: on X11 a read waits for the clipboard's owner, and when that's our own
  page the answer needs the main loop (a 3 s freeze, then an empty paste).
- **The shell's folder** (OSC 7) comes in each frame's `Meta` (`cwd`); App.svelte `metaOf` hands
  it to the file panel. Bells and OSC 9/777 notifications are ignored (agent notifications were
  dropped on purpose).

## Data and storage

- Everything on disk is encrypted with a data key kept in the OS keychain (`src/vault.rs`,
  `src/config.rs`: `<name>.xtm`, list in `FILES`; a recovery passphrase can restore the key). The keychain has it twice: by the
  folder's path (as versions up to 0.11 look for it: keep writing it) and by the folder's own `folder.id`, so a
  moved folder still opens; a key that opens none of the folder's files is never taken (`choose`).
- **One data folder holds everything** (`config::dir`): the running profile's.
  Never write to the OS temp or app-data folders: `logs/`, `custom.css`, `webview/` (the windows'
  browser data: the main window is built in `setup` with `create: false` in tauri.conf.json, and
  detached windows and profile-less website views pass `config::webview_dir()` too, else Tauri
  uses local app data) and `temp/<pid>/` (`config::temp`: this run's passing data, swept at the
  next start). Tests get a scratch folder from `dir()`, never the real one.
- **Profiles** (`src/profiles.rs`, `ui/lib/profiles.svelte.ts`, Settings › Profiles): each is a data folder with a key of its own,
  run by its own process. The base folder (`config::base`: `~/.xtermium`, or `XTERMIUM_HOME`) is Default's and holds
  the plain list `profiles.toml` and the others in `profiles/<id>/`; versions up to 0.11 open it and know nothing
  of the rest: keep it so. `profiles::select` picks one first thing in `main`; nothing may call `config::dir`
  before. `--profile` counts only before a command. A process tells its terminals which it is by
  `XTERMIUM_PROFILE` and `XTERMIUM_HOME`. A missing folder or unknown name is an error, never Default and never
  a new folder. What there is once per computer (start at sign-in, the File Explorer entry) is Default's; an
  update waits until the other profiles are closed, and `next` in the list has its restart open the same one (`reopen`). Anything new that is per computer needs the same thought.
- `sessions.xtm` = `Store`: sessions, tunnels, folders, snippets, shared logins (`credential`),
  saved layouts (`layout`), and `workspace` = the other workspaces. The default workspace's data is
  the top-level fields. In memory `App.store` holds **only the workspace in use** (so most code
  needs no workspace logic) and `App.rest` the others; `Store::split/join`, `App::all/set_all`.
  The workspace in use is `config::workspace()` (persisted in `settings.workspace`, which only the
  `workspace` command changes; `save_settings` ignores the UI's copy). `save_store` carries the
  workspace a save belongs to, so a save racing a switch lands in the right one.
- **Ids.** Every session, every folder record and every workspace has an `id` of its own (32
  hex digits; `Store::ids`, `own_ids`): given by `sanitize` and `use_workspace`, kept through
  renames and moves, new for a copy (a clone, a duplicate, what a workspace sync adds). An id
  given to the whole store (`own_ids`) is worked out from what the thing is, not drawn, so two
  syncing computers give a store from before ids the same ones and sync sees no conflict; keep
  that when changing how ids are made.
  A workspace's id and colour are `Store::id` and `Store::color` of its own record, so the UI has
  the one in use as `app.store.id`; `workspace_list` (Boot, `Workspaces`) lists all of them. Tell
  things apart by id, never by name: a tab is its session's `id` in its workspace's `id`
  (App.svelte `Tab.workspace`, `sessionId`). Sessions still name their folder by its path, and
  folders without a record have no id.
- Workspaces keep only sessions and folders apart. Shared logins, tunnels, snippets and layouts
  live at the top of the store for all of them: `split` hands the workspace in use those along
  with its sessions, `join` puts them back at the top. Clone and sync are `WorkspaceOp::Clone/Sync`
  (sessions and folders only; `Store::sync_sessions` updates and adds, never removes); copies'
  website sessions get fresh profiles (`Store::own_profiles`).
- `logins.xtm`: passwords remembered at a prompt, for every workspace, device-only unless
  `sync_logins` is ticked (`config::login / remember / forget`). Shared logins (Credentials) are in the Store and sync.
- `settings.xtm` = `Settings` (`src/settings.rs`, `#[serde(default)]`, device-only unless
  `sync_settings` is ticked: then `Settings::for_cloud` goes to the sync server and `applied_over`
  applies a pulled copy over this device's own fields; every workspace's background file travels
  with `sync_backgrounds`, a workspace's own stays on the device; docs/sync.md "Optional files").
  `known.xtm` trusted host keys, `tabs.xtm` tabs to reopen, `sync.xtm` sync state, `lock.xtm`
  the lock's hashes and passkey (`src/lock.rs`; never sent to the UI, changed only after an unlock),
  `agent-log.xtm` what assistants and scripts did (`src/agent_log.rs`; this device only: never synced,
  exported, backed up or shown by a tool),
  `handoffs.xtm` notes from one AI agent to the next (`src/handoff.rs`, `Handoffs.svelte`; this device
  only). Tools only add and read them; a tab started from one has its id for its first run alone
  (`Kind::forget_handoff`) and gets it as a first prompt (`automation::with_handoff`),
  `background.xtm` the window's background every workspace shows, and `background-<workspace id>.xtm`
  a workspace's own (a `data:` picture or shader source; `Settings::background_of(workspace)` takes ""
  or a workspace id and gives the setting and its file name; `background_set` and a sync pull of
  `background.xtm` are the only writers, `save_settings` keeps what each is but its `show` and
  `fit`; `config::files()` is the fixed `FILES` plus those per-workspace files). `Backdrop.svelte`
  is one fixed layer under the whole window, mounted by `TitleBar.svelte` (`backgroundOf` and
  `alphas` in `ui/lib/backdrop.ts`, `seeThrough` in `ui/lib/api.ts`); `BackgroundPicker.svelte`
  picks one in Settings › Appearance.
  The shaders the app brings are `ui/lib/shaders.ts` and `assets/shaders`, all `#pragma xtermium(sharp)`
  (full resolution, 60 frames, coarser while the computer can't keep up; others get half of each).
  Several of them can be on together: the background's `name` lists them (`Trace + Dots`,
  `shadersIn` and `toggled` in `backdrop.ts`), its file holds the first one's source, and they're
  blended by MAX (MIN on light), so they must stay light on black. They are black and white: a
  background's `tint` ("" none, `accent`, or `#rrggbb`; backdrop.ts `tintOf`) is the colour a shader is
  seen through, laid over each view's copy of the frame in shader.ts (multiply, screen on light).
  Shaders run in `ui/lib/shader.ts`: one WebGL 2 context per window compiles each once, in the
  background, and draws one frame for every view showing it. Time a new one's first load: loops over
  arrays are written out by the Windows compiler at every call, so few calls and `vec4`s of four.
- `restore-points/<ms>-<reason>.xtm` (`src/snapshot.rs`): a full backup's text plus saved logins,
  sealed with the data key (re-sealed by `rekey`), newest 10; `replace_all` in main.rs takes one
  before any restore. `websites/<profile>`: each website session's WebView2 data folder
  (`Kind::Browser.profile`, given by clean.rs `profiles`; unused ones swept at load). BMC consoles
  and unsaved websites are incognito.
- Adding a Store or Settings field: Rust struct + `Default`, cleaning in `src/clean.rs`
  (`sanitize`; Store fields also in `Store::merge`), the TS type in `ui/lib/api.ts`, and for Store
  arrays the `filled()` default in `ui/lib/state.svelte.ts`. Restyling terminals on a setting
  change goes through `Settings::restyles`.

## UI conventions

- Svelte 5 runes. App state in `ui/lib/state.svelte.ts` (`app`), the window in `ui/App.svelte`
  (tabs, panes, layouts, detach, dialogs), components in `ui/lib/`.
- **Look: modern VS Code, dense, in golden-ratio proportions** (the note atop `ui/app.css`;
  `DESIGN.md` maps the visual system and `.impeccable/design-full.md` spells it out: tokens,
  components, named rules).
  Spacing only on the Fibonacci scale (1 2 3 5 8 13 21 34 px; padding pairs 1 : φ like
  `5px 8px`); type tokens `--t-s --t --t-l --t-xl --t-xxl` (11.5 13 14.5 16.5 18.5); heights
  `--row` 21 (list rows), `--control` 26, `--bar` 34; radii `--r-control` 3 / `--r-menu` 5 /
  `--r-window` 8, nested ones `calc(outer - padding)`; `--gap` 5; dialogs 377 / 610 / 987 wide.
  A value derived from others is written as `calc(…)` so it reads as derived.
  `ui/lib/scale.test.ts` (in `npm test`) fails on off-scale spacing or a raw font size. Colours
  `--fg --weak --line --raised --gold` (the accent, phosphor amber; user-changeable), per-kind hues `--k-*`.
  The interface is in the system face (`--ui`, inherited from `body`); the mono (`--mono`) only
  for what is read character by character: code, commands, `kbd`, fingerprints, passcodes.
  A text that names keys draws them as key caps: `<Keys text={_("…")} />` (`bare` when it names one alone,
  "press Enter"; on a `title`, `data-keys`). Toasts and tooltips do it by themselves.
  Rounded floating panels on a darker window, icon-only tool buttons with tooltips. Only layers
  floating over the work cast a shadow, from `--shadow-float/-menu/-dialog`, and they arrive with
  `float-in` (app.css) and go through `leave` (`ui/lib/motion.ts`, which also glides things in a row
  to their new places). What leaves stays on the page for a moment, `data-leaving` and inert: look for
  open layers with its `DIALOG` and `MENU`. Svelte transitions don't obey app.css's reduced-motion
  rule: give them `duration: 0` when `still()`. Menus end
  with their destructive item (`.danger`); `.sep` starts a group. Reuse tokens; no big padding.
- The corners and the room between panels are the person's (Settings › Appearance: Corner radius,
  Spacing, 0 to 21): `shape()` in `ui/lib/api.ts` sets `--r-window` and `--panel-gap`, the other radii
  follow by `calc`, and at 0 room panels share one hairline (`data-merged`, `--seam`). So no raw radius or
  panel gap anywhere, and look at a layout change at 0 and 21 too.
- The panes are `panes` in every layout, by index; `rect` says where each is. The first five layouts are rows of panes
  (`shape`, `sizes`); Dynamic is a tree of splits (`ui/lib/split.ts`, `tree`), whose leaves are `panes` in order:
  change both together, by `addPane` and `dropPane`.
- One tab can be pinned to its place (App.svelte `pin`): it stays put through every layout and keeps the
  focus; `besidePin` and `homeward` do it.
- Form fields get their names for screen readers from the label beside them (`ui/lib/names.ts`,
  attached by Modal); a field outside a dialog needs its own `aria-label`.
- Icons are Boxicons SVGs in `assets/icons` via `Icon.svelte`; session/folder icons are our own duotone
  drawings in `assets/icons/session`, go through `SessionIcon.svelte`, and only those animate on hover
  (`.session-icon .a-*` in app.css). A name dropped from `ICONS` keeps its plain drawing for old sessions.
- Menus: `.menu` + `{@attach menu(close, x, y)}` (keyboard-driven, kept on screen); items without
  an icon are indented to line up. Dialogs: `Modal.svelte` (takes the keyboard, Tab stays inside,
  Escape closes the top one, the last opened). Both move to `<body>` while open (`portal` in
  `menu.ts`), so a stacking context around where they're declared (the sidebar isolates its
  background) can't put them under the panes. Terminals and RDP refuse keys while any dialog/palette is open
  (`dialogTakesKeys`), and give the keyboard back only after it's gone (`refocus` waits a tick).
- Text that names another place links to it: `openSettings(page)` from `Settings.svelte`;
  `button.link` (amber) or `button.link.quiet` (a whole sentence, dotted underline). Status messages
  naming a page use `tell(text, page)`. A moment's confirmation is a toast (`toast(text)`; `copyText` copies and says so).
- Every field passes `cleanInput` / `clampNumber` (App.svelte); the backend cleans again.
- Enter does the obvious thing: in a filter field it acts on the first hit (runs the snippet, adds
  the scheme; highlight that row); a search bar closes and puts the keyboard on its first hit (the
  session's row in the tree, the setting's control, lit while the search is open), and a yes/no question focuses its
  yes button (`{@attach (el) => el.focus()}`, as Close tab), unless yes can't be undone: deleting
  a folder or sessions, a restore, a new automation token, discarding an edit. Those focus Cancel
  (Keep editing), so Enter never does the irreversible thing. Trusting a host, RDP server or BMC
  seen for the first time focuses Trust, as ssh's "yes" (the owner's call, 2026-11-14); a key
  that changed is asked about too, both fingerprints shown, and also focuses Trust (the owner's
  call, 2026-12-02); Esc or Reject refuses. A handler that moves the keyboard to a terminal calls `e.preventDefault()`,
  or the Enter's keypress lands in it.
- **i18n**: all UI text through `_("…")` (or `N_("…")` in tables), keyed by the English;
  `ui/locales/<code>.json`: ar (right to left), de, el, es, fi, fr, hi, ja, nb, pl, sv, zh-CN;
  English is built in and the default (`no`/`nn` systems get nb). New text may stay untranslated (shows English). `npm test` fails on
  locale keys whose English no longer exists: when changing or removing text, delete those keys
  from every locale (keep the files' 2-space JSON format). A count is written `{n} sessions`: English says
  one in the singular by itself (`ui/lib/plural.ts`); a translation is worded to fit any number.
- Copy style: short plain sentences, second person, "Settings › Page" for places, no jargon in
  labels. Comments read the same way: full sentences saying why, `///` / `/** */` on most items,
  `ponytail:` notes on deliberate shortcuts with their ceiling.

## Automation (MCP + CLI)

New user-facing capabilities usually get a tool: add it in `automation::tools()` (schema and
description) and `call()`, a CLI word in `cli.rs` (`USAGE`, `COMMANDS`, `parse`, the `commands`
test), the list sentence in Settings › MCP, and its entry on the wiki's AI agents page. Tools never reveal
passwords; AI-agent sessions/tabs are invisible to automation. Every call passes
`agent_guard::check` in `automation::call` (after `unlocked()`): the session's rule for assistants
(`Session::agent_rule`, default `Settings::agent_rule`, Ask out of the box: allow, ask, read), the strictest of every
saved session that reaches the same host and port, and the question to the person
(`AgentAsk.svelte`). So a new tool is listed as reading (`READ_ONLY`) or acting
(`agent_guard::ACTING`, with words in api.ts `AGENT_DOES`), says what it works on in
`World::targets` if that's neither a tab nor xtermium's own data, and what the activity log may
keep of it in `agent_log::summary`: never anything that may hold a password
(`every_tool_is_classified` and `secrets_are_not_recorded` fail otherwise). "Always allow" keeps a `Grant`
for that tool on that target, for exactly what was asked or for anything the tool can do, whichever
assistant asks next (Settings › Permissions, this device only). Every acting call on a tab also emits `agent-acts`, which
`AgentHand.svelte` and `agents.svelte.ts` show as a hand, what is typed and a mark on the tab; a new tool that
acts on one says so through `Shown`. Tools work on the tabs of every window (`tabs` names the window when there are several, `open`
takes one). UI-side actions are done by emitting an event to the front window (`automation-open`,
`automation-layout`) or to all, for the one with the tab (`automation-detach`, `automation-focus`).
Every assistant session pays for the tool list and for each answer: keep descriptions short (the
`tools_stay_small` test holds the list's size) and answers lean (`lean`, `shown`, which also cuts an
answer at 64 KB). A call over several things (`Fan`: `tabs` of `run`, `read`, `wait_for`, `close`; `sessions` of `open` and
`run`) answers in `results`, and `World::targets` holds every one to its own rule before any starts; `run` with a `session` and
no tab runs on an SSH session's own connection (`Runner::within`), nothing is opened. `run`, `type` and `key` share one wait
(`Wait`): `until` is a per-line regex tested only after the command's echo (`after_echo`). A call that can
answer at once does, without a tab: `container` `exec`, and `logs` with `lines` (`PlaceTab::answered`; the command is one
argument of the container's `sh -c`; "always" for it, and for `run` without a tab, is a grant of its own, `agent_guard::grant_tool`).
Before such a command, `reached` bounds the wait for the connection and runs nothing for a caller who hung up. `file_read`
takes a part (`page`) and `file_write` changes one (`replaced`).

## Build, test, run

```
npm run check                      # svelte-check, must be 0 errors 0 warnings
npm test                           # UI tests incl. locale consistency
npm run rdp                        # the RDP helper into binaries/, once, before any plain cargo command
cargo clippy --all-targets && cargo test
CARGO_TARGET_DIR=target/work npm run tauri build -- --debug --no-bundle   # a test exe: target/work/debug/xtermium.exe
```

- `sh scripts/check.sh` runs the lint and all tests, `all` every stage (its top lists them): coverage, Miri and
  fuzzing go through Docker (`checks/Dockerfile`). `checks/` is a crate of its own that builds some of `src/` as a
  library (`picture.rs`, `rdp_proto.rs`, `telnet.rs`, `turn.rs`, `vault.rs`) for property tests, fuzzing, loom and
  criterion: what reads bytes from outside belongs in a file that needs nothing else of the app, and there. Never `cargo fmt`
  in `checks/`: it follows the paths into `src/`. `checks/baselines.txt` may only get better.
- Build and test in `CARGO_TARGET_DIR=target/work`. The owner uses the Scoop install, not a
  local build, so no rebuild follows a merge.
- Visual checks: launch the target/work exe with its own `XTERMIUM_HOME` (a scratch folder),
  `WEBVIEW2_USER_DATA_FOLDER` (scratch) and
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333`, then drive/screenshot the
  webview over CDP only (Runtime.evaluate, Page.captureScreenshot with a clip, Input.insertText for
  typing; synthetic keyDown text never reaches the terminal). Never capture the desktop or send OS
  clicks. Seed data with `window.__TAURI_INTERNALS__.invoke(...)`: `boot` returns the store and
  its workspace, `save_store` takes them back, then `location.reload()`. A key press for a field or
  button is `Input.dispatchKeyEvent` keyDown (with `text: "\r"` for Enter) then keyUp. Stop only
  the target/work process afterwards, and before rebuilding it (its exe is locked while it runs).
  A hidden test window doesn't run requestAnimationFrame. Don't click links that open a URL
  (they open the owner's browser), and close test prompts by their own button: a stray
  `.backdrop button.primary` click can be Trust. No sshd here: github.com:22 shows a real unknown
  host key prompt (`known_keys` / `forget_key` reset it).
  `WEBVIEW2_USER_DATA_FOLDER` overrides every view's data folder, website profiles included: to
  check those, run without the WebView2 variables and drive it with the CLI (automation on).
- `web::tests::website_keys_named_like_shortcuts` reads the live keyboard: it fails if a key is
  held while it runs; rerun.
- `cargo fmt --check` already reports ~100 diffs on main: don't reformat whole files.

## How the owner works

- **Every change that adds, changes, removes, breaks or deprecates a feature, or changes the
  project, is documented in the wiki** (https://github.com/xtermium/xtermium/wiki). It is this
  repository's GitHub wiki and the only one: no other xtermium repository keeps wiki pages. Edit
  its pages in a clone of `git@github.com:xtermium/xtermium.wiki.git` and push once the change
  has shipped. The README stays light: what xtermium is,
  install, a short feature list and links to the wiki; never add menus, limits or steps to it.
- Requests come as numbered lists; do all of them, verify in the running app, then report briefly
  per item with what was tested and what couldn't be.
- "commit and merge to main": branch `feat/<topic>` from main, commit (message body as
  bullets), push, `gh pr create --fill-first` with a short
  body, `gh pr merge <n> --merge --delete-branch`, switch to main and pull. The next nightly
  carries it. Don't commit unless asked.
- **Releases follow semver.** `Cargo.toml`'s version is the app's (tauri.conf.json has none; keep
  package.json's in step). A PR that raises it publishes `v<version>` when merged; merges without
  a bump publish nothing (release.yml skips a version already tagged). Pre-1.0: a new feature or
  a breaking change bumps the minor, a fix the patch. Bump only when asked to release.
- **Merged work ships as nightly builds first; releases are seldom.** `nightly.yml` builds main
  every night it has changed (all three systems, or nothing; when GitHub has no Mac free, the macOS
  files stay the previous build's and the notes say so) and replaces the files of the one
  rolling `nightly` pre-release, under names without a version (`xtermium_nightly_…`, but the RPM is `xtermium-nightly-1.x86_64.rpm`); the Scoop
  bucket's `xtermium-nightly` and the site link to them. A nightly build carries the last
  release's version, `XTERMIUM_NIGHTLY` (its commit) makes it say "nightly" in Settings › About,
  and its update check reads the commit on the first line of that pre-release's notes
  (`support.rs` `is_latest_nightly`; on a Mac also the line about a macOS build left behind,
  `scripts/updater.mjs`): keep the shape of both. A release follows once the
  nightlies have held up.
- The PR title and the commit bodies' bullets become the release notes (`scripts/changelog.mjs`,
  run by release.yml, everything merged since the previous tag): write them for developers
  reading what changed.
- Fix root causes in the shared path (one guard where all callers pass), keep diffs small,
  question speculative work, and leave one runnable check for non-trivial logic.
- Licensing: Apache-2.0, with the author's credit in `NOTICE`; the sync server is proprietary
  and stays out of the repo.
