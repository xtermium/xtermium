<script lang="ts" module>
  /** What Cut or Copy took, for Paste in any file panel: the files stay where they are until then.
   *  Not the system's clipboard, which holds files of this computer. */
  let clip = $state.raw<{ tab: number; dir: string; names: string[]; cut: boolean } | null>(null);
  /** Where what's being dragged would land: the panel's tab, the folder, and what the panel says. */
  let over = $state.raw<{ tab: number; dir: string; text: string } | null>(null);

  /** The folder at a point: the row's under the pointer, the parent folder's button, else the one
   *  the panel there shows. Null outside the panels, and under a dialog. */
  function folderAt(x: number, y: number) {
    const el = document.elementFromPoint(x, y);
    const panel = el?.closest<HTMLElement>("[data-panel]");
    const dir = el?.closest<HTMLElement>("[data-dir]")?.dataset.dir ?? panel?.dataset.cwd;
    return panel && dir ? { tab: Number(panel.dataset.panel), dir } : null;
  }
</script>

<script lang="ts">
  // File panel for a tab on screen: SFTP for SSH tabs (and VNC tabs, over an SSH connection of
  // their own to the desktop's host), the Windows host's shares (SMB) for RDP tabs. The backend publishes its whole state as `files` events; this sends commands. Rows are
  // picked as in a file manager and dragged onto folders, here or in another panel; files and
  // folders dropped from the system upload. An RDP tab's panel connects as the
  // desktop's login once that's in (Settings > Defaults, or the session's own choice), else
  // after the user picks the account: the RDP login or another one.
  import { _ } from "./i18n.svelte";
  import { onDestroy, untrack } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { OS, shown } from "./actions";
  import { host, human, type Session } from "./api";
  import { dragged, follow as drag } from "./drag";
  import Icon from "./Icon.svelte";
  import SessionIcon from "./SessionIcon.svelte";
  import { app, lookOf, toast } from "./state.svelte";
  import Modal from "./Modal.svelte";
  import { menu as menuAt } from "./menu";
  import { keep, NONE, pick, step, type Picked } from "./pick";

  type Entry = { name: string; dir: boolean; link: boolean; size: number; date: string };
  /** `done` and `total` are bytes, or for a delete files and folders. Jobs run one at a time, in
   *  turn: one not `started` waits for the ones before. */
  type Transfer = {
    what: "download" | "upload" | "copy" | "move" | "delete";
    label: string;
    started: boolean;
    done: number;
    total: number;
    ok: boolean | null;
    message: string;
  };
  /** `listing`: a listing is on its way (a slow host's can take seconds). */
  type Snapshot = { tab: number; connected: boolean; cwd: string; entries: Entry[]; error: string; transfers: Transfer[]; listing: boolean };

  /** `rdp.connected`: the desktop is up, so its login is known. `cwd`: the shell's folder as the
   *  terminal reports it (OSC 7; "" when it doesn't), followed as it changes. */
  let {
    tab,
    session,
    rdp,
    cwd = "",
    onedit,
  }: { tab: number; session: Session; rdp: { host: string; user: string; connected: boolean } | null; cwd?: string; /** Edit this file of the server in a tab. */ onedit: (path: string) => void } = $props();

  /** Raw: each event replaces it whole (ten a second during a transfer), nothing edits it. */
  let snap = $state.raw<Snapshot | null>(null);
  /** RDP: false while the account is being picked. */
  let opened = $state(true);
  let login = $state({ who: "rdp", user: "", password: "", error: "" });
  let path = $state("");
  let editingPath = false;
  /** A menu at a point: for the picked rows (`names`), or the empty space (none). */
  let menu = $state<{ x: number; y: number; names: string[] } | null>(null);
  let rename = $state<{ dir: string; from: string; to: string } | null>(null);
  let mkdir = $state<string | null>(null);
  /** Asking before a delete: full paths, so leaving the folder meanwhile changes nothing. */
  let deleting = $state.raw<{ dir: string; names: string[] } | null>(null);
  /** "Move to…" and "Copy to…": where to. */
  let sending = $state<{ dir: string; names: string[]; cut: boolean; to: string } | null>(null);
  /** Something arriving in a folder; `clash` are the names taken there, to ask about. */
  type Arrival = { tab: number; to: string; cut: boolean; clash: string[] } & ({ op: "upload"; paths: string[] } | { op: "paste"; from: number; paths: string[] });
  let asking = $state.raw<Arrival | null>(null);

  const cmd = (c: object, id = tab) => invoke("files", { id, cmd: c }).catch(problem);
  /** Said on the panel, as the server's own errors are. */
  const problem = (e: unknown) => void (snap = snap && { ...snap, error: String(e) });
  const failed = (e: unknown) => (snap = { tab, connected: false, cwd: "", entries: [], error: String(e), transfers: [], listing: false });

  /** How the files travel (src/main.rs `how`): the session's own way (SFTP for SSH and VNC, the
   *  shared folders over SMB for RDP; its settings can say another, or none at all), or what the
   *  switch here chose for this tab. */
  let how = $state<"sftp" | "smb" | "off">(untrack(() => (session.kind.type === "rdp" ? "smb" : "sftp")));
  /** SSH and RDP tabs can go either way. */
  const either = $derived(session.kind.type === "ssh" || session.kind.type === "rdp");
  const where = $derived("host" in session.kind ? session.kind.host : "");
  $effect(() => {
    snap = null;
    invoke<typeof how>("files_how", { id: tab })
      .then((h) => (how = h))
      .catch(() => {})
      .then(() => invoke<boolean>("files_open", { id: tab }))
      .then((ok) => (opened = ok), failed);
  });
  /** The other way, for this tab from now on: what was open is let go and the panel signs in again. */
  async function use(method: "sftp" | "smb") {
    if (method === how) return;
    try {
      await invoke("files_use", { id: tab, method });
      [how, snap, tried, login.error] = [method, null, false, ""];
      // An SSH tab's shared folders have no login to borrow: the account is asked for.
      login.who = method === "smb" && rdp ? "rdp" : "other";
      if (method === "sftp" && rdp && !login.user) login.user = rdp.user.split("\\").pop() ?? "";
      opened = await invoke<boolean>("files_open", { id: tab });
    } catch (e) {
      problem(e);
    }
  }

  /** The session turned its file transfer off (its settings): the panel says so. */
  const off = $derived(how === "off");
  /** Open the shares with the desktop's login without asking, once (a failure shows the picker). */
  const auto = $derived(session.kind.type === "rdp" && how === "smb" && (session.kind.smb_login ?? app.settings?.smb_auto_login ?? true));
  let tried = false;
  $effect(() => {
    if (rdp?.connected && !opened && auto && !tried) {
      tried = true;
      login.who = "rdp";
      connect();
    }
  });

  async function connect() {
    const other = login.who === "other" || !rdp;
    try {
      if (how === "sftp") await invoke("sftp_connect", { id: tab, user: login.user });
      else await invoke("smb_connect", { id: tab, user: other ? login.user : null, password: other ? login.password : "" });
      [opened, snap, login.password, login.error] = [true, null, "", ""];
    } catch (e) {
      login.error = String(e);
    }
  }

  /** The shell's folder last followed: the panel goes where the shell goes, and stays where you
   *  browse to in it until the shell moves again. */
  let followed = "";
  function follow() {
    if (cwd && cwd !== followed && snap?.connected) {
      followed = cwd;
      cmd({ op: "cd", path: cwd });
    }
  }
  $effect(() => {
    void cwd;
    untrack(follow);
  });

  const unlisten = [
    listen<Snapshot>("files", (e) => {
      if (e.payload.tab !== tab) return;
      const was = snap?.connected;
      snap = e.payload;
      if (!editingPath) path = snap.cwd;
      if (snap.connected && !was) follow();
    }),
    // A transfer's progress alone: the listing on screen stays as it is.
    listen<{ tab: number; transfers: Transfer[] }>("files-progress", (e) => {
      if (e.payload.tab !== tab || !snap) return;
      snap = { ...snap, transfers: e.payload.transfers };
    }),
    getCurrentWebview().onDragDropEvent((e) => {
      const p = e.payload;
      // Every panel hears it: the one under the pointer takes it.
      const at = "position" in p ? folderAt(p.position.x / devicePixelRatio, p.position.y / devicePixelRatio) : null;
      if (p.type === "drop") {
        over = null;
        if (at?.tab === tab) arrive({ op: "upload", tab, to: at.dir, cut: false, paths: p.paths, clash: [] });
      } else over = at && { ...at, text: _("Drop to upload to {path}", { path: at.dir }) };
    }),
  ];
  onDestroy(() => unlisten.forEach((u) => u.then((f) => f())));

  const parent = (p: string) => p.replace(/\/+$/, "").replace(/\/[^/]*$/, "") || "/";
  const join = (d: string, n: string) => (d.endsWith("/") ? d + n : `${d}/${n}`);

  // Only the rows in view are drawn, with a screenful around them: a folder of 10,000 files took
  // 0.4 s to show, and every tick of a transfer's progress (the whole state comes again) 50 ms.
  /** An entry's height, `--row` (`.entry`). */
  const ROW = 21;
  let scrolled = $state(0);
  let viewHeight = $state(0);
  const rows = $derived.by(() => {
    const all = entries;
    // Even, so the stripes don't swap as it scrolls; within the list when a shorter one came.
    const first = Math.max(0, Math.min(Math.floor(scrolled / ROW) - 20, all.length - 1)) & ~1;
    const shown = all.slice(first, first + Math.ceil(viewHeight / ROW) + 40);
    return { shown, first, above: first * ROW, below: (all.length - first - shown.length) * ROW };
  });

  const entries = $derived(snap?.entries ?? []);
  const names = $derived(entries.map((e) => e.name));
  const here = $derived(snap?.cwd ?? "");
  /** The list of a Windows host's shares: nothing in it can be renamed, moved or deleted. */
  const shares = $derived(how === "smb" && here === "/");

  // ---- picking rows: by name, until the folder on screen is another ----
  let picked = $state.raw<Picked>(NONE);
  let list = $state<HTMLElement>();
  /** The folder `picked` is in. */
  let pickedIn = "";
  $effect(() => {
    const all = names;
    if (here !== pickedIn) {
      pickedIn = here;
      picked = NONE;
      list?.scrollTo(0, 0);
    } else untrack(() => (picked = keep(all, picked)));
  });
  /** The picked names in the list's order. */
  const chosen = () => names.filter((n) => picked.chosen.has(n));
  /** The one picked file an editor tab can open: not a folder, and not from the list of shares. */
  const editable = $derived.by(() => {
    if (shares || picked.chosen.size !== 1) return "";
    const e = entry([...picked.chosen][0]);
    return e && !e.dir ? e.name : "";
  });
  const paths = (dir: string, of: string[]) => of.map((n) => join(dir, n));
  const entry = (name: string | null) => entries.find((e) => e.name === name);
  const CTRL = OS === "macos" ? "Meta" : "Ctrl";
  const ctrl = (e: MouseEvent | KeyboardEvent) => (OS === "macos" ? e.metaKey : e.ctrlKey);

  /** Puts the keyboard's row on screen: rows out of view aren't in the page to scroll to. */
  function reveal(name: string) {
    const top = names.indexOf(name) * ROW;
    if (!list || top < 0) return;
    if (top < list.scrollTop) list.scrollTop = top;
    else if (top + ROW > list.scrollTop + list.clientHeight) list.scrollTop = top + ROW - list.clientHeight;
  }

  function open(e: Entry) {
    const path = join(here, e.name);
    if (e.dir) cmd({ op: "cd", path });
    else if (e.link) cmd({ op: "open", path });
    else cmd({ op: "download", paths: [path] });
  }

  function keydown(e: KeyboardEvent) {
    const to = step(names, picked.cursor, e.key, Math.max(1, Math.floor(viewHeight / ROW) - 1));
    if (to !== null && !e.altKey) {
      // Ctrl walks without picking, for Space to pick one by one.
      picked = ctrl(e) && !e.shiftKey ? { ...picked, cursor: to } : pick(names, picked, to, { range: e.shiftKey });
      reveal(to);
    } else if (e.key === "Enter") {
      const at = entry(picked.cursor);
      if (at) open(at);
    } else if (e.key === " " && picked.cursor !== null) picked = pick(names, picked, picked.cursor, { add: true });
    else if (e.key === "Escape" && (picked.chosen.size || clip?.cut)) {
      picked = { ...NONE, cursor: picked.cursor };
      if (clip?.cut) clip = null;
    } else if (e.key === "F2") askRename(chosen());
    else if (e.key === "Delete" || (OS === "macos" && e.metaKey && e.key === "Backspace")) askDelete(chosen());
    else if (ctrl(e) && !e.altKey && !e.shiftKey && e.code === "KeyA") picked = { ...picked, chosen: new Set(names) };
    else if (ctrl(e) && !e.altKey && !e.shiftKey && e.code === "KeyC") take(chosen(), false);
    else if (ctrl(e) && !e.altKey && !e.shiftKey && e.code === "KeyX") take(chosen(), true);
    else if (ctrl(e) && !e.altKey && !e.shiftKey && e.code === "KeyV") paste(here);
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

  /** The menu for the row under the pointer, picked first unless it is already; for the empty
   *  space; or, from the keyboard (the menu key), for the row it's on. */
  function contextMenu(e: MouseEvent, name?: string) {
    e.preventDefault();
    e.stopPropagation();
    let [x, y] = [e.clientX, e.clientY];
    if (name === undefined && e.button === 0 && picked.cursor !== null) {
      name = picked.cursor;
      const r = list!.getBoundingClientRect();
      [x, y] = [r.left + 21, r.top + names.indexOf(name) * ROW - list!.scrollTop + ROW];
    }
    if (name !== undefined && !picked.chosen.has(name)) picked = pick(names, picked, name);
    if (name === undefined) picked = NONE;
    menu = { x, y, names: name === undefined ? [] : chosen() };
  }

  // ---- what's done with the picked ----
  const askRename = (of: string[]) => void (of.length === 1 && !shares && (rename = { dir: here, from: of[0], to: of[0] }));
  const askDelete = (of: string[]) => void (of.length && !shares && (deleting = { dir: here, names: of }));
  function take(of: string[], cut: boolean) {
    if (of.length && !shares) clip = { tab, dir: here, names: of, cut };
  }
  function paste(to: string) {
    if (!clip) return;
    const c = clip;
    if (c.cut) clip = null;
    arrive({ op: "paste", tab, from: c.tab, to, cut: c.cut, paths: paths(c.dir, c.names), clash: [] });
    if (c.cut && c.tab !== tab) toast(_("Copied, not moved: between two hosts the originals stay."));
  }
  function doRename() {
    const r = rename!;
    if (!r.to || r.to.includes("/")) return;
    if (r.to !== r.from) cmd({ op: "rename", from: join(r.dir, r.from), to: join(r.dir, r.to) });
    rename = null;
  }
  function doSend() {
    const s = sending!;
    if (!s.to.trim()) return;
    sending = null;
    arrive({ op: "paste", tab, from: tab, to: s.to.startsWith("/") ? s.to : join(s.dir, s.to), cut: s.cut, paths: paths(s.dir, s.names), clash: [] });
  }

  /** Starts an upload, a copy or a move, once a question about names taken there is answered. */
  /** Asks which files (or which folder) of this computer to send to the folder shown. */
  async function upload(folder: boolean) {
    const to = here;
    const paths = folder ? [await invoke<string | null>("pick_path", { dirs: true, start: "" })].filter((p): p is string => !!p) : await invoke<string[]>("pick_files");
    if (paths.length) arrive({ op: "upload", tab, to, cut: false, paths, clash: [] });
  }

  async function arrive(a: Arrival) {
    const back = a.op === "paste" && a.from === a.tab && a.paths.every((p) => parent(p) === a.to);
    if (back && a.cut) return;
    try {
      // A copy where the original is gets a name of its own without asking.
      const clash = back ? [] : await invoke<string[]>("files_clash", { id: a.tab, to: a.to, paths: a.paths, local: a.op === "upload" });
      if (clash.length) asking = { ...a, clash };
      else settle(a, "keep");
    } catch (e) {
      problem(e);
    }
  }
  function settle({ tab: id, clash: _names, ...a }: Arrival, clash: "keep" | "replace") {
    asking = null;
    cmd({ ...a, clash }, id);
  }

  /** "name", or "3 items". */
  const said = (of: string[]) => (of.length === 1 ? of[0] : _("{n} items", { n: of.length }));

  // ---- dragging the picked rows onto a folder, here or in another panel ----
  const grab = (e: PointerEvent, name: string) =>
    drag(
      e,
      (m) => {
        if (!picked.chosen.has(name)) picked = pick(names, picked, name);
        const at = folderAt(m.clientX, m.clientY);
        const own = at?.tab === tab;
        // Not where they are, nor into one of themselves.
        if (!at || shares || (own && (at.dir === here || chosen().some((n) => join(here, n) === at.dir)))) return void (over = null);
        // Ctrl (Option on a Mac) copies; to another host it always does.
        copying = !own || m.ctrlKey || m.altKey;
        const what = { what: said(chosen()), path: at.dir };
        over = { ...at, text: copying ? _("Copy {what} to {path}", what) : _("Move {what} to {path}", what) };
      },
      (dropped) => {
        const at = over;
        over = null;
        if (dropped && at) arrive({ op: "paste", tab: at.tab, from: tab, to: at.dir, cut: !copying, paths: paths(here, chosen()), clash: [] });
      },
    );
  let copying = false;

  // The jobs as the panel lists them: what runs, how many wait, then what's done, the last first.
  const running = $derived(snap?.transfers.filter((t) => t.ok === null && t.started) ?? []);
  const waiting = $derived(snap?.transfers.filter((t) => !t.started).length ?? 0);
  const finished = $derived(snap?.transfers.filter((t) => t.ok !== null).reverse() ?? []);
  const ICONS = { download: "download", upload: "upload", copy: "copy", move: "transfer-alt", delete: "trash" };
</script>

<svelte:window onclick={() => (menu = null)} />

{#snippet keys(k: string)}<span class="keys"><kbd>{shown(k)}</kbd></span>{/snippet}

<section class:dropping={over?.tab === tab && over.dir === here} data-panel={tab} data-cwd={snap?.connected ? here : undefined}>
  <div class="row">
    <Icon name="folder-open" />
    <h3 class="grow">{_("Files on {host}", { host: where })}</h3>
    {#if either && !off}
      <div class="seg" role="group" title={_("How the files travel, for this tab. The session's settings choose what it starts with.")} aria-label={_("How the files travel, for this tab. The session's settings choose what it starts with.")}>
        <button class:selected={how === "sftp"} aria-pressed={how === "sftp"} onclick={() => use("sftp")}>SFTP</button>
        <button class:selected={how === "smb"} aria-pressed={how === "smb"} onclick={() => use("smb")}>SMB</button>
      </div>
    {/if}
  </div>
  {#if off}
    <p class="weak">{_("File transfer is off for this session: its settings turn it back on.")}</p>
  {:else if how === "sftp" && rdp && !opened}
    <p>{_("Browse the files on {host} over SFTP (SSH, port 22). The host key and the password are asked for as for an SSH session.", { host: where })}</p>
    <input bind:value={login.user} placeholder={_("user")} aria-label={_("User")} {@attach (el) => el.focus()} onkeydown={(e) => e.key === "Enter" && login.user && connect()} />
    {#if login.error}<div class="error" role="alert">{login.error}</div>{/if}
    <div class="row"><button class="primary" disabled={!login.user} onclick={connect}>{_("Connect")}</button></div>
  {:else if how === "smb" && !opened}
    <p>{_("Browse the shared folders on {host} (SMB, port 445).", { host: where })}</p>
    {#if rdp}
      <div class="col">
        <label class="check"><input type="radio" bind:group={login.who} value="rdp" />{_("As the remote desktop login")}{rdp.user ? ` (${rdp.user})` : ""}</label>
        <label class="check"><input type="radio" bind:group={login.who} value="other" />{_("As another account")}</label>
      </div>
    {/if}
    {#if login.who === "other" || !rdp}
      <input bind:value={login.user} placeholder={"DOMAIN\\user"} aria-label={_("User")} {@attach (el) => el.focus()} />
      <input type="password" bind:value={login.password} placeholder={_("password")} aria-label={_("Password")} onkeydown={(e) => e.key === "Enter" && login.user && connect()} />
    {/if}
    {#if login.error}<div class="error" role="alert">{login.error}</div>{/if}
    <div class="row"><button class="primary" disabled={(login.who === "other" || !rdp) && !login.user} onclick={connect}>{_("Connect")}</button></div>
  {:else if !snap || !snap.connected}
    {#if snap?.error}
      <div class="error" role="alert">{snap.error}</div>
      {#if how === "smb" || rdp}<div class="row"><button onclick={() => (opened = false)}>{_("Use another account")}</button></div>{/if}
    {:else}
      <div class="row"><Icon name="loader-alt" spin /> {how === "smb" ? _("connecting…") : _("opening SFTP…")}</div>
    {/if}
  {:else}
    <div class="row">
      <button class="icon-only" class:into={over?.tab === tab && over.dir === parent(here) && here !== "/"} data-dir={parent(here)} title={_("Parent folder")} aria-label={_("Parent folder")} onclick={() => cmd({ op: "cd", path: parent(snap!.cwd) })}><Icon name="up-arrow-alt" /></button>
      <button class="icon-only" title={_("Refresh")} aria-label={_("Refresh")} onclick={() => cmd({ op: "cd", path: snap!.cwd })}><Icon name={snap.listing ? "loader-alt" : "refresh"} spin={snap.listing} /></button>
      <button class="icon-only" title={_("New folder")} aria-label={_("New folder")} onclick={() => (mkdir = "")}><Icon name="folder-plus" /></button>
      <button class="icon-only" title={_("Upload files here (right-click the list for a folder)")} aria-label={_("Upload files…")} disabled={shares} onclick={() => upload(false)}><Icon name="upload" /></button>
      <button class="icon-only" title={_("Edit the picked file in a tab")} aria-label={_("Edit the picked file in a tab")} disabled={!editable} onclick={() => editable && onedit(join(here, editable))}><Icon name="edit" /></button>
    </div>
    <input
      bind:value={path}
      aria-label={_("Folder")}
      onfocus={() => (editingPath = true)}
      onblur={() => ((editingPath = false), (path = snap!.cwd))}
      onkeydown={(e) => e.key === "Enter" && (cmd({ op: "cd", path }), (e.target as HTMLInputElement).blur())}
    />
    {#if snap.error}
      <div class="row error" role="alert">
        <span class="grow">{snap.error}</span>
        <button class="flat icon-only" title={_("Dismiss")} aria-label={_("Dismiss")} onclick={() => cmd({ op: "dismiss" })}><Icon name="x" /></button>
      </div>
    {/if}
    <!-- The keyboard stays on the list, which names the row it's on: a row scrolled out of view
         leaves the page, and would take the keyboard with it. -->
    <div
      class="list"
      role="listbox"
      tabindex="0"
      aria-label={_("Files")}
      aria-multiselectable="true"
      aria-activedescendant={picked.cursor !== null ? `file-${tab}-${names.indexOf(picked.cursor)}` : undefined}
      bind:this={list}
      bind:clientHeight={viewHeight}
      onscroll={(e) => (scrolled = e.currentTarget.scrollTop)}
      onfocus={() => picked.cursor === null && names.length && (picked = { ...picked, cursor: names[0] })}
      onkeydown={keydown}
      onclick={(e) => !(e.target as HTMLElement).closest("[role=option]") && (picked = NONE)}
      oncontextmenu={(e) => contextMenu(e)}
    >
      <div class="gap" role="presentation" style:height="{rows.above}px"></div>
      {#each rows.shown as e, i (e.name)}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_interactive_supports_focus -->
        <div
          class="entry"
          class:chosen={picked.chosen.has(e.name)}
          class:cursor={picked.cursor === e.name}
          class:cut={clip?.cut && clip.tab === tab && clip.dir === here && clip.names.includes(e.name)}
          class:into={e.dir && over?.tab === tab && over.dir === join(here, e.name)}
          id="file-{tab}-{rows.first + i}"
          role="option"
          aria-selected={picked.chosen.has(e.name)}
          aria-setsize={entries.length}
          aria-posinset={rows.first + i + 1}
          data-dir={e.dir ? join(here, e.name) : undefined}
          onpointerdown={(ev) => grab(ev, e.name)}
          onclick={(ev) => !dragged() && (picked = pick(names, picked, e.name, { add: ctrl(ev), range: ev.shiftKey }))}
          ondblclick={(ev) => !ctrl(ev) && !ev.shiftKey && open(e)}
          oncontextmenu={(ev) => contextMenu(ev, e.name)}
        >
          <Icon name={e.dir ? "folder" : "file"} />
          <span class="name" title={e.name}>{e.name}</span>
          <span class="weak">{e.dir ? "" : e.link ? _("link") : human(e.size)}</span>
          <span class="weak date">{e.date}</span>
        </div>
      {/each}
      <div class="gap" role="presentation" style:height="{rows.below}px"></div>
    </div>
    <!-- over the list's end, so the rows don't move from under the pointer -->
    {#if over?.tab === tab}<div class="hint" role="status">{over.text}</div>{/if}
    {#if snap.transfers.length}
      <div class="row"><strong class="grow">{_("Transfers")}</strong><button onclick={() => cmd({ op: "clear" })}>{_("Clear finished")}</button></div>
      <div class="transfers">
        {#each running as t, i (i)}
          <div class="row">
            <Icon name="loader-alt" spin />
            <Icon name={ICONS[t.what]} />
            <div class="grow">
              <div>
                {t.label}: {t.what === "delete"
                  ? _("{done} of {total}", { done: t.done, total: t.total })
                  : _("{done} of {total}", { done: human(t.done), total: human(t.total) })}
              </div>
              <progress max={t.total || 1} value={t.done}></progress>
            </div>
          </div>
        {/each}
        {#if waiting}<div class="weak">{_("{n} more waiting", { n: waiting })}</div>{/if}
        {#each finished as t, i (i)}
          <div class="row">
            {#if t.ok}
              <Icon name="check-circle" color="var(--ok)" /><span class="grow">{t.label} {t.message}</span>
            {:else}
              <Icon name="x-circle" color="var(--error)" /><Icon name={ICONS[t.what]} /><span class="grow error">{t.label}: {t.message}</span>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  {/if}
  <footer class="who row" title={session.name}>
    <SessionIcon icon={lookOf(session).icon} color={lookOf(session).color} size={13} />{session.name}<span class="weak">{host(session.kind)}</span>
  </footer>
</section>

{#if menu}
  {@const of = menu.names}
  {@const only = of.length === 1 ? entry(of[0]) : undefined}
  <div class="menu" {@attach menuAt(() => (menu = null), menu.x, menu.y)}>
    {#if of.length}
      {#if only?.dir}<button onclick={() => open(only)}><Icon name="folder-open" />{_("Open")}{@render keys("Enter")}</button>{/if}
      {#if only && !only.dir && !shares}<button onclick={() => onedit(join(here, only.name))}><Icon name="edit" />{_("Edit")}</button>{/if}
      <button onclick={() => cmd({ op: "download", paths: paths(here, of) })}><Icon name="download" />{_("Download")}</button>
      {#if !shares}
        <button class="sep" onclick={() => take(of, true)}>{_("Cut")}{@render keys(`${CTRL}+X`)}</button>
        <button onclick={() => take(of, false)}><Icon name="copy" />{_("Copy")}{@render keys(`${CTRL}+C`)}</button>
        {#if clip && only?.dir}<button onclick={() => paste(join(here, only.name))}><Icon name="paste" />{_("Paste into this folder")}</button>{/if}
        <button onclick={() => (sending = { dir: here, names: of, cut: true, to: here })}><Icon name="transfer-alt" />{_("Move to…")}</button>
        <button onclick={() => (sending = { dir: here, names: of, cut: false, to: here })}>{_("Copy to…")}</button>
        {#if only}<button class="sep" onclick={() => askRename(of)}><Icon name="edit" />{_("Rename")}{@render keys("F2")}</button>{/if}
        <button class="danger" onclick={() => askDelete(of)}><Icon name="trash" />{_("Delete…")}{@render keys(OS === "macos" ? "Meta+Backspace" : "Delete")}</button>
      {/if}
    {:else}
      <button disabled={!clip || shares} onclick={() => paste(here)}><Icon name="paste" />{_("Paste")}{@render keys(`${CTRL}+V`)}</button>
      <button disabled={shares} onclick={() => (mkdir = "")}><Icon name="folder-plus" />{_("New folder")}</button>
      <button disabled={shares} onclick={() => upload(false)}><Icon name="upload" />{_("Upload files…")}</button>
      <button disabled={shares} onclick={() => upload(true)}>{_("Upload a folder…")}</button>
      <button class="sep" onclick={() => cmd({ op: "cd", path: snap!.cwd })}><Icon name="refresh" />{_("Refresh")}</button>
    {/if}
  </div>
{/if}

{#if rename}
  {@const r = rename}
  <Modal title={_("Rename")} onclose={() => (rename = null)}>
    <input bind:value={r.to} {@attach (el) => el.focus()} onkeydown={(e) => e.key === "Enter" && doRename()} />
    <div class="row">
      <button class="primary" disabled={!r.to || r.to.includes("/")} onclick={doRename}>{_("Rename")}</button>
      <button onclick={() => (rename = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

{#if sending}
  {@const s = sending}
  <Modal title={s.cut ? _("Move {what}", { what: said(s.names) }) : _("Copy {what}", { what: said(s.names) })} onclose={() => (sending = null)}>
    <label class="col">{_("To the folder")}<input bind:value={s.to} {@attach (el) => el.focus()} onkeydown={(e) => e.key === "Enter" && doSend()} /></label>
    <div class="row">
      <button class="primary" disabled={!s.to.trim()} onclick={doSend}>{s.cut ? _("Move") : _("Copy")}</button>
      <button onclick={() => (sending = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

{#snippet some(of: string[])}
  <ul>
    {#each of.slice(0, 8) as n (n)}<li>{n}</li>{/each}
    {#if of.length > 8}<li class="weak">{_("and {n} more", { n: of.length - 8 })}</li>{/if}
  </ul>
{/snippet}

{#if deleting}
  {@const d = deleting}
  {@const folders = d.names.some((n) => entry(n)?.dir)}
  <Modal title={d.names.length === 1 ? _("Delete {name}?", { name: d.names[0] }) : _("Delete {n} items?", { n: d.names.length })} onclose={() => (deleting = null)}>
    {#if d.names.length > 1}{@render some(d.names)}{/if}
    <p>{folders ? _("Folders go with everything in them. This can't be undone.") : _("This can't be undone.")}</p>
    <div class="row">
      <button class="primary danger" onclick={() => (cmd({ op: "delete", paths: paths(d.dir, d.names) }), (deleting = null))}>{_("Delete")}</button>
      <!-- it can't be undone: Enter cancels -->
      <button {@attach (el) => el.focus()} onclick={() => (deleting = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

{#if asking}
  {@const a = asking}
  <Modal title={a.clash.length === 1 ? _("{name} is there already", { name: a.clash[0] }) : _("{n} names are taken there", { n: a.clash.length })} onclose={() => (asking = null)}>
    {#if a.clash.length > 1}{@render some(a.clash)}{/if}
    <p>{_("In {path}. Replace overwrites files for good, and puts folders together. Keep both gives what arrives a new name.", { path: a.to })}</p>
    <div class="row">
      <!-- Enter keeps both, which loses nothing -->
      <button class="primary" {@attach (el) => el.focus()} onclick={() => settle(a, "keep")}>{_("Keep both")}</button>
      <button onclick={() => settle(a, "replace")}>{_("Replace")}</button>
      <button onclick={() => (asking = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

{#if mkdir !== null}
  <Modal title={_("New folder")} onclose={() => (mkdir = null)}>
    <input bind:value={mkdir} {@attach (el) => el.focus()} onkeydown={(e) => e.key === "Enter" && mkdir && (e.preventDefault(), cmd({ op: "mkdir", name: mkdir }), (mkdir = null))} />
    <div class="row">
      <button class="primary" disabled={!mkdir} onclick={() => (cmd({ op: "mkdir", name: mkdir }), (mkdir = null))}>{_("Create")}</button>
      <button onclick={() => (mkdir = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

<style>
  section {
    position: relative; /* for the hint over the list */
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    padding: 8px 8px 0;
    min-height: 0;
    overflow: hidden;
  }
  /* panels stacked for several sessions */
  section:not(:first-child) {
    border-top: 1px solid var(--line);
  }
  .who {
    flex: none;
    gap: var(--gap);
    height: var(--row);
    margin: auto -8px 0;
    padding: 0 8px;
    font-size: var(--t-s);
    border-top: 1px solid var(--line);
    white-space: nowrap;
    overflow: hidden;
  }
  section.dropping {
    outline: 1px solid var(--gold);
    outline-offset: -2px;
  }
  /* what letting go here does, on the panel's foot */
  .hint {
    position: absolute;
    inset-inline: 8px;
    bottom: calc(var(--row) + 8px);
    padding: 3px 8px;
    border: 1px solid var(--line);
    border-radius: var(--r-control);
    background: rgb(var(--panel-rgb));
    box-shadow: var(--shadow-float);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    pointer-events: none;
  }
  .into {
    background: color-mix(in srgb, var(--gold-fill) 18%, transparent);
  }
  .list {
    flex: 1;
    overflow: auto;
    display: flex;
    flex-direction: column;
    min-height: 120px;
  }
  .entry {
    display: grid;
    grid-template-columns: 16px 1fr auto auto;
    align-items: center;
    cursor: default;
    user-select: none;
    white-space: nowrap;
    gap: 8px;
    text-align: start;
    flex: none;
    height: var(--row);
    min-height: 0;
    padding: 0 5px;
  }
  .gap {
    flex: none;
  }
  /* the gap above is the first child */
  .entry:nth-child(even) {
    background: rgba(127, 127, 127, 0.06);
  }
  .entry:hover {
    background: var(--raised);
  }
  .entry.chosen {
    background: var(--gold-soft);
  }
  .entry.into {
    background: color-mix(in srgb, var(--gold-fill) 18%, transparent);
  }
  /* cut, and waiting for a paste */
  .entry.cut {
    opacity: 0.55;
  }
  .list:focus {
    outline: none;
  }
  .list:focus-visible .entry.cursor {
    outline: 1px solid var(--gold);
    outline-offset: -1px;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .date {
    font-size: var(--t-s);
  }
  .transfers {
    flex: none;
    max-height: calc(var(--row) * 8);
    overflow: auto;
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    overflow-wrap: anywhere;
  }
  .transfers progress {
    width: 100%;
  }
  ul {
    margin: 0;
    padding-inline-start: 21px;
    overflow-wrap: anywhere;
  }
  .col {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }
  p {
    margin: 0;
  }
</style>
