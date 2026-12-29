<script lang="ts" module>
  export type Entry = { name: string; dir: boolean; link: boolean; size: number; date: string };
  /** `done` and `total` are bytes, or for a delete files and folders. Jobs run one at a time, in
   *  turn: one not `started` waits for the ones before. */
  export type Transfer = {
    id: number;
    /** It is writing straight into a file that was there: a stop now leaves that file half written. */
    over: boolean;
    what: "download" | "upload" | "copy" | "move" | "delete";
    label: string;
    started: boolean;
    done: number;
    total: number;
    ok: boolean | null;
    message: string;
  };
  /** What a column's server can't do (src/files.rs `Can`): the page turns those items off. */
  export type Cannot = "links" | "modes" | "rename" | "emptyfolders";
  /** `listing`: a listing is on its way (a slow host's can take seconds). `bin`: a delete here goes
   *  to the system's bin, so it can be put back. `more`: there are more names than are shown (S3).
   *  `buckets`: the list is the buckets of an S3 key, where nothing is made or put. `hidden`: how many
   *  names of the folder the list can't show (S3: an empty part, a way up, bytes that aren't text). */
  export type Snapshot = { tab: number; connected: boolean; cwd: string; entries: Entry[]; error: string; transfers: Transfer[]; listing: boolean; bin: boolean; more: boolean; cannot: Cannot[]; buckets: boolean; hidden: number };

  /** What Cut or Copy took, for Paste in any file panel: the files stay where they are until then.
   *  Not the system's clipboard, which holds files of this computer. */
  let clip = $state.raw<{ tab: number; dir: string; names: string[]; cut: boolean } | null>(null);
  /** Where what's being dragged would land: the panel's tab, the folder, and what the panel says. */
  let over = $state.raw<{ tab: number; dir: string; text: string } | null>(null);
  /** The folder each list on screen shows, for the list facing it (F5, the button between two lists). */
  const folders = new Map<number, string>();
  /** The way each list on screen is reached: a path of this computer is named by its own separators. */
  const ways = new Map<number, string>();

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
  // One column of files: the tools, the path field, the rows (picked as in a file manager and
  // dragged onto folders, here or in another column), the keys and the menu. The backend publishes
  // its whole state as `files` events, one number for each list, and this sends commands. The file
  // panel beside SSH, RDP and VNC tabs (Files.svelte) is one of these; a File transfer tab
  // (FilesTab.svelte) has two. Files and folders dropped from the system upload.
  import { _ } from "./i18n.svelte";
  import { onDestroy, onMount, untrack } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { OS, shown } from "./actions";
  import { human } from "./api";
  import { dragged, follow as drag } from "./drag";
  import Icon from "./Icon.svelte";
  import { app, sendFiles, toast } from "./state.svelte";
  import Modal from "./Modal.svelte";
  import { menu as menuAt } from "./menu";
  import { keep, NONE, pick, step, type Picked } from "./pick";

  /** `how`: the way these files are reached (src/main.rs `files_how`): "local" is this computer, which
   *  has a bin, no host to upload to and no "download". `title` names the list for screen readers.
   *  `other`: the list facing this one in a File transfer tab, for F5 and the copy button. `cwd`: the
   *  shell's folder as the terminal reports it (OSC 7; "" when it doesn't), followed as it changes.
   *  `open`: ask the backend for the first state once the list listens. `hidden`: the panel shows
   *  something else for now (a login), while this keeps listening. */
  let {
    tab,
    title,
    how = "sftp",
    other,
    cwd = "",
    snap = $bindable(null),
    open: opening = false,
    hidden = false,
    bring = null,
    onbrought,
    onedit,
    onreauth,
    onactive,
  }: {
    tab: number;
    title: string;
    how?: "sftp" | "smb" | "local" | "s3" | "ftp";
    other?: number;
    cwd?: string;
    snap?: Snapshot | null;
    open?: boolean;
    hidden?: boolean;
    /** Files dropped or pasted on the tab's VNC desktop: they go to the desktop folder there, whatever the
     *  list shows. `onbrought`: they were taken, or given up. */
    bring?: string[] | null;
    onbrought?: () => void;
    /** Edit this file in a tab; without it there is no Edit. */
    onedit?: (path: string) => void;
    /** Shown beside an error when the account can be changed. */
    onreauth?: () => void;
    /** The list got the keyboard or a click. */
    onactive?: () => void;
  } = $props();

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
  const failed = (e: unknown) => (snap = { tab, connected: false, cwd: "", entries: [], error: String(e), transfers: [], listing: false, bin: false, more: false, cannot: [], buckets: false, hidden: 0 });

  /** This computer's list has its own kind of paths. */
  const local = $derived(how === "local");
  const win = $derived(local && OS === "windows");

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

  // Each list reacts to its own number alone.
  const unlisten = [
    listen<Snapshot>("files", (e) => {
      if (e.payload.tab !== tab) return;
      const was = snap?.connected;
      snap = e.payload;
      folders.set(tab, snap.cwd);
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
      // Every panel hears it: the one under the pointer takes it, and this computer's never does.
      const at = "position" in p ? folderAt(p.position.x / devicePixelRatio, p.position.y / devicePixelRatio) : null;
      const mine = at?.tab === tab && !local ? at : null;
      if (p.type === "drop") {
        if (over?.tab === tab) over = null;
        if (mine) arrive({ op: "upload", tab, to: mine.dir, cut: false, paths: p.paths, clash: [] });
      } else if (mine) over = { ...mine, text: _("Drop to upload to {path}", { path: mine.dir }) };
      else if (over?.tab === tab) over = null;
    }),
  ];
  $effect(() => void ways.set(tab, how));
  onMount(() => {
    // Asked once the list can hear the answer.
    if (opening) Promise.all(unlisten).then(() => invoke("files_open", { id: tab })).catch(failed);
  });
  onDestroy(() => {
    gone = true;
    if (landing) {
      onbrought?.();
      app.status = _("The files weren't uploaded: the file panel closed before it had signed in.");
    }
    unlisten.forEach((u) => u.then((f) => f()));
    folders.delete(tab);
    ways.delete(tab);
  });

  /** Asking where the desktop folder is, which waits for the sign-in; what is dropped meanwhile goes along. */
  let landing = false;
  let gone = false;
  $effect(() => {
    if (bring?.length) untrack(land);
  });
  async function land() {
    if (landing) return;
    landing = true;
    try {
      const to = await invoke<string>("files_desktop", { id: tab });
      if (gone || !bring?.length) return;
      const paths = [...bring];
      onbrought?.();
      cmd({ op: "cd", path: to });
      toast(_("Uploading to {path}", { path: to }));
      arrive({ op: "upload", tab, to, cut: false, paths, clash: [] });
    } catch (e) {
      if (gone) return;
      // Given up, not kept for some later sign-in.
      onbrought?.();
      problem(e);
    } finally {
      landing = false;
    }
  }

  // Paths on this computer follow its system; everything else is a server's, with a "/".
  // (Windows takes either slash, and a folder typed with "/" keeps it.)
  function parent(p: string) {
    if (!win) return p.replace(/\/+$/, "").replace(/\/[^/]*$/, "") || "/";
    const t = p.replace(/[\\/]+$/, "");
    // Above a drive, or a \\server\share, are the drives.
    if (!/[\\/]/.test(t) || /^[A-Za-z]:$/.test(t) || /^[\\/]{2}[^\\/]+[\\/][^\\/]+$/.test(t)) return "";
    const up = t.slice(0, Math.max(t.lastIndexOf("\\"), t.lastIndexOf("/")));
    return /^[A-Za-z]:$/.test(up) ? `${up}\\` : up;
  }
  function join(d: string, n: string) {
    if (!win) return d.endsWith("/") ? d + n : `${d}/${n}`;
    if (d === "") return /[\\/]$/.test(n) ? n : `${n}\\`;
    const sep = d.includes("/") && !d.includes("\\") ? "/" : "\\";
    return /[\\/]$/.test(d) ? d + n : d + sep + n;
  }
  const absolute = (p: string) => (win ? /^([A-Za-z]:|[\\/]{2})/.test(p) : p.startsWith("/"));
  /** What a new name may not hold. */
  const badName = (n: string) => n.includes("/") || (win && n.includes("\\"));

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
  /** A delete here goes to the bin. */
  const bin = $derived(!!snap?.bin);
  /** The list of a Windows host's shares, or of an S3 key's buckets: nothing in it can be renamed,
   *  moved or deleted, and nothing is made or put there. */
  const shares = $derived((how === "smb" && here === "/") || !!snap?.buckets);
  /** A server that has no empty folders makes none. */
  const noFolders = $derived(!!snap?.cannot?.includes("emptyfolders"));
  /** A rename there is a copy and a delete, which the dialog says. */
  const copiesToRename = $derived(!!snap?.cannot?.includes("rename"));

  // A long folder is fetched a page at a time: the next comes when the end is near.
  $effect(() => {
    if (snap?.more && !snap.listing && !snap.error && viewHeight > 0 && rows.below < 10 * ROW) untrack(() => cmd({ op: "more" }));
  });
  /** The drives of this computer: no folder to put anything in. */
  const drives = $derived(local && here === "");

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
  /** How many rows are picked that can be taken somewhere (none among the drives, shares or buckets). */
  export const count = () => (bare ? 0 : picked.chosen.size);
  /** The one picked file an editor tab can open: not a folder, and not from the list of shares. */
  const editable = $derived.by(() => {
    if (!onedit || shares || drives || picked.chosen.size !== 1) return "";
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

  /** Where a download goes: the folder of the list facing this one, else Downloads (none). */
  const target = () => (other === undefined ? undefined : folders.get(other));
  function fetchTo(of: string[]) {
    const to = target();
    if (other !== undefined && !to) return void problem(_("Open a folder on the other side first."));
    cmd({ op: "download", paths: paths(here, of), ...(to ? { to } : {}) });
  }

  function openEntry(e: Entry) {
    const path = join(here, e.name);
    if (e.dir) cmd({ op: "cd", path });
    else if (e.link) cmd({ op: "open", path });
    else if (!local) fetchTo([e.name]);
  }

  /** Copies what is picked into the folder of the list facing this one (F5, the button between them). */
  export function send() {
    const of = chosen();
    const to = other === undefined ? undefined : folders.get(other);
    // The same guard Cut, Copy, a drag and Delete have: nothing is taken from the list of drives, shares or buckets.
    if (!of.length || other === undefined || bare) return;
    if (!to) return void problem(_("Open a folder on the other side first."));
    arrive({ op: "paste", tab: other, from: tab, to, cut: false, paths: paths(here, of), clash: [] });
  }

  function keydown(e: KeyboardEvent) {
    const to = step(names, picked.cursor, e.key, Math.max(1, Math.floor(viewHeight / ROW) - 1));
    if (to !== null && !e.altKey) {
      // Ctrl walks without picking, for Space to pick one by one.
      picked = ctrl(e) && !e.shiftKey ? { ...picked, cursor: to } : pick(names, picked, to, { range: e.shiftKey });
      reveal(to);
    } else if (e.key === "Enter") {
      const at = entry(picked.cursor);
      if (at) openEntry(at);
    } else if (e.key === " " && picked.cursor !== null) picked = pick(names, picked, picked.cursor, { add: true });
    else if (e.key === "Escape" && (picked.chosen.size || clip?.cut)) {
      picked = { ...NONE, cursor: picked.cursor };
      if (clip?.cut) clip = null;
    } else if (e.key === "F2") askRename(chosen());
    else if (e.key === "F5" && other !== undefined && !e.altKey && !e.ctrlKey && !e.shiftKey && !e.metaKey) send();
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
  /** Nothing can be put in or taken from the list of shares or of drives. */
  const bare = $derived(shares || drives);
  const askRename = (of: string[]) => void (of.length === 1 && !bare && (rename = { dir: here, from: of[0], to: of[0] }));
  const askDelete = (of: string[]) => void (of.length && !bare && (deleting = { dir: here, names: of }));
  function take(of: string[], cut: boolean) {
    if (of.length && !bare) clip = { tab, dir: here, names: of, cut };
  }
  function paste(to: string) {
    if (!clip || (drives && to === here)) return;
    const c = clip;
    if (c.cut) clip = null;
    arrive({ op: "paste", tab, from: c.tab, to, cut: c.cut, paths: paths(c.dir, c.names), clash: [] });
    if (c.cut && c.tab !== tab) toast(other === undefined ? _("Copied, not moved: between two hosts the originals stay.") : _("Copied, not moved: the originals stay where they are."));
  }
  function doRename() {
    const r = rename!;
    if (!r.to || badName(r.to)) return;
    if (r.to !== r.from) cmd({ op: "rename", from: join(r.dir, r.from), to: join(r.dir, r.to) });
    rename = null;
  }
  function doSend() {
    const s = sending!;
    if (!s.to.trim()) return;
    sending = null;
    arrive({ op: "paste", tab, from: tab, to: absolute(s.to) ? s.to : join(s.dir, s.to), cut: s.cut, paths: paths(s.dir, s.names), clash: [] });
  }

  /** Asks which files (or which folder) of this computer to send to the folder shown. */
  async function upload(folder: boolean) {
    const to = here;
    const paths = folder ? [await invoke<string | null>("pick_path", { dirs: true, start: "" })].filter((p): p is string => !!p) : await invoke<string[]>("pick_files");
    if (paths.length) arrive({ op: "upload", tab, to, cut: false, paths, clash: [] });
  }

  /** Starts an upload, a copy or a move, once a question about names taken there is answered. */
  async function arrive(a: Arrival) {
    const back = a.op === "paste" && a.from === a.tab && a.paths.every((p) => parent(p) === a.to);
    if (back && a.cut) return;
    try {
      // A copy where the original is gets a name of its own without asking.
      const clash = back ? [] : await invoke<string[]>("files_clash", { id: a.tab, to: a.to, paths: a.paths, local: a.op === "upload" || (a.op === "paste" && ways.get(a.from) === "local") });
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
        if (!at || bare || (own && (at.dir === here || chosen().some((n) => join(here, n) === at.dir)))) return void (over = null);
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
</script>

<svelte:window onclick={() => (menu = null)} />

{#snippet keys(k: string)}<span class="keys"><kbd>{shown(k)}</kbd></span>{/snippet}

{#if !hidden}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="files" class:dropping={over?.tab === tab && over.dir === here} data-panel={tab} data-cwd={snap?.connected ? here : undefined} onfocusin={() => onactive?.()} onpointerdown={() => onactive?.()}>
    {#if !snap || !snap.connected}
      {#if snap?.error}
        <div class="error" role="alert">{snap.error}</div>
        <!-- A server column of a File transfer tab that couldn't connect (a refused login, a question said no to) connects again from here. -->
        {#if other !== undefined && !local}<div class="row"><button onclick={() => invoke("files_open", { id: tab }).catch(failed)}><Icon name="refresh" />{_("Try again")}</button></div>{/if}
        {#if onreauth}<div class="row"><button onclick={onreauth}>{_("Use another account")}</button></div>{/if}
      {:else}
        <div class="row"><Icon name="loader-alt" spin /> {how === "sftp" ? _("opening SFTP…") : how === "local" ? _("opening…") : _("connecting…")}</div>
      {/if}
    {:else}
      <div class="row">
        <button class="icon-only" class:into={over?.tab === tab && over.dir === parent(here) && here !== "/"} data-dir={parent(here)} title={_("Parent folder")} aria-label={_("Parent folder")} disabled={drives} onclick={() => cmd({ op: "cd", path: parent(snap!.cwd) })}><Icon name="up-arrow-alt" /></button>
        <button class="icon-only" title={_("Refresh")} aria-label={_("Refresh")} onclick={() => cmd({ op: "cd", path: snap!.cwd })}><Icon name={snap.listing ? "loader-alt" : "refresh"} spin={snap.listing} /></button>
        <button class="icon-only" title={_("New folder")} aria-label={_("New folder")} disabled={bare || noFolders} onclick={() => (mkdir = "")}><Icon name="folder-plus" /></button>
        {#if !local}
          <button class="icon-only" title={_("Upload files here (right-click the list for a folder)")} aria-label={_("Upload files…")} disabled={shares} onclick={() => upload(false)}><Icon name="upload" /></button>
        {/if}
        {#if onedit}
          <button class="icon-only" title={_("Edit the picked file in a tab")} aria-label={_("Edit the picked file in a tab")} disabled={!editable} onclick={() => editable && onedit(join(here, editable))}><Icon name="edit" /></button>
        {/if}
      </div>
      <input
        bind:value={path}
        aria-label={_("Folder")}
        spellcheck="false"
        onfocus={() => (editingPath = true)}
        onblur={() => ((editingPath = false), (path = snap!.cwd))}
        onkeydown={(e) => e.key === "Enter" && (cmd({ op: "cd", path }), (e.target as HTMLInputElement).blur())}
      />
      {#if snap.error}
        <div class="row error" role="alert">
          <span class="grow said">{snap.error}</span>
          <button class="flat icon-only" title={_("Dismiss")} aria-label={_("Dismiss")} onclick={() => cmd({ op: "dismiss" })}><Icon name="x" /></button>
        </div>
      {/if}
      <!-- The keyboard stays on the list, which names the row it's on: a row scrolled out of view
           leaves the page, and would take the keyboard with it. -->
      <div
        class="list"
        role="listbox"
        tabindex="0"
        aria-label={title}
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
            ondblclick={(ev) => !ctrl(ev) && !ev.shiftKey && openEntry(e)}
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
      {#if snap.hidden}
        <div class="row weak">{_("{n} names in this folder can't be shown.", { n: snap.hidden })}</div>
      {/if}
      {#if snap.more}
        <div class="row">
          <span class="weak grow">{_("Showing the first {n} names.", { n: entries.length })}</span>
          <button disabled={snap.listing} onclick={() => cmd({ op: "more" })}>{_("Show more")}</button>
        </div>
      {/if}
      <!-- over the list's end, so the rows don't move from under the pointer -->
      {#if over?.tab === tab}<div class="hint" role="status">{over.text}</div>{/if}
    {/if}
  </div>
{/if}

{#if menu}
  {@const of = menu.names}
  {@const only = of.length === 1 ? entry(of[0]) : undefined}
  <div class="menu" {@attach menuAt(() => (menu = null), menu.x, menu.y)}>
    {#if of.length}
      {#if only?.dir}<button onclick={() => openEntry(only)}><Icon name="folder-open" />{_("Open")}{@render keys("Enter")}</button>{/if}
      {#if only && !only.dir && !bare && onedit}<button onclick={() => onedit(join(here, only.name))}><Icon name="edit" />{_("Edit")}</button>{/if}
      {#if !local}<button onclick={() => fetchTo(of)}><Icon name="download" />{_("Download")}</button>{/if}
      {#if local && !bare}<button onclick={() => sendFiles(paths(here, of))}><Icon name="send" />{_("Send to a person…")}</button>{/if}
      {#if !bare}
        <button class="sep" onclick={() => take(of, true)}>{_("Cut")}{@render keys(`${CTRL}+X`)}</button>
        <button onclick={() => take(of, false)}><Icon name="copy" />{_("Copy")}{@render keys(`${CTRL}+C`)}</button>
        {#if clip && only?.dir}<button onclick={() => paste(join(here, only.name))}><Icon name="paste" />{_("Paste into this folder")}</button>{/if}
        <button onclick={() => (sending = { dir: here, names: of, cut: true, to: here })}><Icon name="transfer-alt" />{_("Move to…")}</button>
        <button onclick={() => (sending = { dir: here, names: of, cut: false, to: here })}>{_("Copy to…")}</button>
        {#if only}<button class="sep" onclick={() => askRename(of)}><Icon name="edit" />{_("Rename")}{@render keys("F2")}</button>{/if}
        <button class="danger" onclick={() => askDelete(of)}><Icon name="trash" />{bin ? _("Move to the bin…") : _("Delete…")}{@render keys(OS === "macos" ? "Meta+Backspace" : "Delete")}</button>
      {/if}
    {:else}
      <button disabled={!clip || bare} onclick={() => paste(here)}><Icon name="paste" />{_("Paste")}{@render keys(`${CTRL}+V`)}</button>
      <button disabled={bare || noFolders} onclick={() => (mkdir = "")}><Icon name="folder-plus" />{_("New folder")}</button>
      {#if !local}
        <button disabled={shares} onclick={() => upload(false)}><Icon name="upload" />{_("Upload files…")}</button>
        <button disabled={shares} onclick={() => upload(true)}>{_("Upload a folder…")}</button>
      {/if}
      <button class="sep" onclick={() => cmd({ op: "cd", path: snap!.cwd })}><Icon name="refresh" />{_("Refresh")}</button>
    {/if}
  </div>
{/if}

{#if rename}
  {@const r = rename}
  <Modal title={_("Rename")} onclose={() => (rename = null)}>
    <input bind:value={r.to} {@attach (el) => el.focus()} onkeydown={(e) => e.key === "Enter" && doRename()} />
    {#if copiesToRename}<p class="weak">{_("On this server a rename makes a copy under the new name, then deletes the old one.")}</p>{/if}
    <div class="row">
      <button class="primary" disabled={!r.to || badName(r.to)} onclick={doRename}>{_("Rename")}</button>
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
  {@const hasDir = d.names.some((n) => entry(n)?.dir)}
  {#if bin}
    <!-- it can be put back from the bin: Enter does it -->
    <Modal title={d.names.length === 1 ? _("Move {name} to the bin?", { name: d.names[0] }) : _("Move {n} items to the bin?", { n: d.names.length })} onclose={() => (deleting = null)}>
      {#if d.names.length > 1}{@render some(d.names)}{/if}
      <div class="row">
        <button class="primary" {@attach (el) => el.focus()} onclick={() => (cmd({ op: "delete", paths: paths(d.dir, d.names) }), (deleting = null))}>{_("Move to the bin")}</button>
        <button onclick={() => (deleting = null)}>{_("Cancel")}</button>
      </div>
    </Modal>
  {:else}
    <Modal title={d.names.length === 1 ? _("Delete {name}?", { name: d.names[0] }) : _("Delete {n} items?", { n: d.names.length })} onclose={() => (deleting = null)}>
      {#if d.names.length > 1}{@render some(d.names)}{/if}
      <p>{hasDir ? _("Folders go with everything in them. This can't be undone.") : _("This can't be undone.")}</p>
      <div class="row">
        <button class="primary danger" onclick={() => (cmd({ op: "delete", paths: paths(d.dir, d.names) }), (deleting = null))}>{_("Delete")}</button>
        <!-- it can't be undone: Enter cancels -->
        <button {@attach (el) => el.focus()} onclick={() => (deleting = null)}>{_("Cancel")}</button>
      </div>
    </Modal>
  {/if}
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
  /* a long path wraps, clear of Dismiss */
  .said {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .files {
    position: relative; /* for the hint over the list */
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    min-height: 0;
    min-width: 0;
  }
  .files.dropping {
    outline: 1px solid var(--gold);
    outline-offset: -2px;
  }
  /* what letting go here does, at the list's foot */
  .hint {
    position: absolute;
    inset-inline: 0;
    bottom: 0;
    padding: 3px 8px;
    border: 1px solid var(--float-line);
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
