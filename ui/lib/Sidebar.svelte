<script lang="ts">
  // Sessions: a folder tree. Double-click opens (one click, if set), right-click for more.
  // Folders can be renamed, tagged, coloured, exported and deleted. The field on top narrows the
  // tree to the sessions that match (the command palette searches everything else too), and the
  // menu beside it lays it out (Calm, Sections or Detailed, a setting) and orders it: as dragged,
  // by name or by date, kept per workspace. The list is one stop for Tab; arrow keys walk it.
  // Sessions with a tab open have a dot at their row's end. Ctrl+click (Cmd on macOS) and Shift+click
  // pick several sessions and folders, to drag, colour, delete or move to another workspace together.
  import { tick, untrack } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { _, N_ } from "./i18n.svelte";
  import { byName, COLORS, ENGINES, here, host, KVM_VENDORS, marked, newId, newSession, openUrl, sshSessions, type Folder, type Session, type Workspaces } from "./api";
  import { bare, lead } from "./address";
  import Appearance from "./Appearance.svelte";
  import Export from "./Export.svelte";
  import Icon from "./Icon.svelte";
  import { dragged, follow } from "./drag";
  import { menu as menuAt } from "./menu";
  import Modal from "./Modal.svelte";
  import { settle } from "./motion";
  import SessionIcon from "./SessionIcon.svelte";
  import { app, folderAt, folderColor, inside, lock, lookOf, saveStore, sessionId, sessionKey, tip, toast, useWorkspaces } from "./state.svelte";

  const KIND_NAMES: Record<string, string> = {
    ssh: "SSH",
    shell: N_("Local shell"),
    serial: N_("Serial port"),
    rdp: N_("Remote desktop (RDP)"),
    vnc: "VNC",
    kvm: N_("BMC console"),
    telnet: "Telnet",
    winrm: "WinRM",
    browser: N_("Website"),
    agent: N_("AI agent"),
    file: N_("File"),
    files: N_("File transfer"),
    containers: N_("Containers"),
  };

  /** The hover hint on a session: its type, who and where it connects, and the rest worth knowing. */
  function details(s: Session, on?: boolean): string {
    const k = s.kind;
    const login = (id?: string) => app.store.credential.find((c) => c.id === id);
    const lines = [`${_(KIND_NAMES[k.type])}: ${s.name}`];
    const add = (label: string, v: unknown) => v && lines.push(`${label}: ${v}`);
    if (k.type === "ssh") {
      const c = login(k.credential);
      add(_("User"), c ? _("{user} (shared login “{name}”)", { user: c.user, name: c.name }) : k.user || _("asked when connecting"));
      add(_("Host"), `${k.host}:${k.port}`);
      add(_("Key"), !c && k.key);
      add(_("Jump host"), k.jump && `${k.jump.user ? k.jump.user + "@" : ""}${k.jump.host}:${k.jump.port}`);
      add(_("Runs"), k.command);
      add(_("Agent forwarding"), k.agent_forward && _("on"));
    } else if (k.type === "kvm") {
      const c = login(k.credential);
      add(_("User"), c ? _("{user} (shared login “{name}”)", { user: c.user, name: c.name }) : _("signs in on the page"));
      add(_("Host"), `${k.host}:${k.port}`);
      add(_("Vendor"), KVM_VENDORS.find(([id]) => id === k.vendor)?.[1]);
    } else if (k.type === "rdp" || k.type === "vnc") {
      const c = login(k.credential);
      add(_("User"), c ? _("{user} (shared login “{name}”)", { user: c.user, name: c.name }) : k.user || (k.type === "rdp" && _("asked when connecting")));
      add(_("Host"), `${k.host}:${k.port}`);
    } else if (k.type === "telnet") add(_("Host"), `${k.host}:${k.port}`);
    else if (k.type === "winrm") {
      add(_("User"), k.user || _("your Windows login"));
      add(_("Host"), `${k.host}:${k.port}${k.https ? " (HTTPS)" : ""}`);
    }
    else if (k.type === "serial") add(_("Port"), _("{port} at {baud} baud", { port: k.port, baud: k.baud }));
    else if (k.type === "shell") add(_("Program"), k.program || _("the default shell"));
    else if (k.type === "browser") add(_("Address"), k.url);
    else if (k.type === "file") add(_("File"), k.path || _("asked when the tab opens"));
    else if (k.type === "files") {
      const c = login(k.credential);
      add(_("How"), { sftp: "SFTP", s3: "S3", ftp: "FTP" }[k.how]);
      // (An S3 key's ID is what a shared login or the session holds as its user.)
      add(k.how === "s3" ? _("Access key ID") : _("User"), c ? _("{user} (shared login “{name}”)", { user: c.user, name: c.name }) : k.user || _("asked when connecting"));
      if (k.how === "s3") {
        add(_("Bucket"), k.bucket || _("all your buckets"));
        add(_("Server"), k.endpoint || _("Amazon S3"));
      } else add(_("Host"), `${k.host}:${k.port}`);
      add(_("Server folder"), k.start);
    } else if (k.type === "containers") {
      add(_("Engine"), ENGINES.find(([id]) => id === k.engine)?.[1]);
      add(_("Where"), !k.on ? _("This computer") : (sshSessions(app.store.session).find((o) => o.id === k.on)?.label ?? _("Server missing, pick it again")));
      add(k.engine === "podman" ? _("Connection") : _("Context"), k.context);
      add(_("Namespace"), k.engine === "kubernetes" && k.namespace);
      add(_("Program"), k.program && here(k.program));
      add(_("Container"), k.pin && (k.pin.container ? `${k.pin.name} (${k.pin.container})` : k.pin.name));
      add(_("Opens"), k.pin && (k.pin.open === "logs" ? _("Logs") : _("Shell")));
    }
    else if (k.type === "agent") {
      add(_("Runs"), host(k));
      add(_("In"), k.dir || _("the home folder"));
    }
    else add(_("File"), host(k));
    add(_("Folder"), s.folder);
    if (on !== undefined) lines.push(on ? _("Open in a tab") : _("Open in a tab, disconnected"));
    if (s.notes) lines.push("", s.notes);
    return lines.join("\n");
  }

  let {
    onopen,
    onedit,
    onimport,
    live = new Map(),
    current = "",
    arrived = [],
  }: {
    /** New sessions, by `sessionId`, saved while the list was hidden (or just now): their rows
     *  pulse, their folders open and the first comes into view. */
    arrived?: string[];
    onopen: (s: Session) => void;
    onedit: (s: Session, index: number | null) => void;
    /** Opens Import sessions, for the empty sidebar's second button. */
    onimport: () => void;
    /** Sessions with a tab, by `sessionId`: true while one is connected. */
    live?: Map<string, boolean>;
    /** The `sessionId` of the focused tab's session: its row is marked, so the green dots say
     *  which sessions are open and this says which one has the keyboard. */
    current?: string;
  } = $props();

  /** `path`: `/`-separated like a session's folder; `count`: sessions in it and below; `latest`:
   *  when the newest of those was last changed. */
  type Node = { path: string; children: Map<string, Node>; items: number[]; count: number; latest: number };
  /** The workspace's open folders as they were left (Settings > General): each workspace has its own. */
  const kept = (id: string) => Object.fromEntries((app.settings?.remember_folders ? (app.settings.open_in[id] ?? []) : []).map((p) => [p, true]));
  /** The workspace `open` is of: its folders are loaded before they are stored again. */
  let openOf: string | null = app.store.id;
  /** Open folders; they come back next time. */
  let open = $state<Record<string, boolean>>(kept(app.store.id));
  // Another workspace shows: its own folders open, before the tree is drawn. None while xtermium is sealed.
  $effect.pre(() => {
    const id = lock.sealed ? null : app.store.id;
    if (id !== openOf) untrack(() => ([open, openOf, query] = [id === null ? {} : kept(id), id, ""]));
  });

  // ---- the field on top: the tree narrows to the sessions that have every word typed, in their
  // name, address, folder or folders' tags; their folders show open while it does ----
  let query = $state("");
  const words = $derived(query.toLowerCase().split(/\s+/).filter(Boolean));
  const matches = (s: Session) => {
    const tags = s.folder.split("/").flatMap((_, i, p) => tagsOf(p.slice(0, i + 1).join("/")));
    const text = [s.name, host(s.kind), s.folder, ...tags].join(" ").toLowerCase();
    return words.every((w) => text.includes(w));
  };
  /** A folder shows open: opened by hand, or holding what the search found. */
  const isOpen = (p: string) => !!open[p] || words.length > 0;
  /** The folder just opened by hand: its rows come down out of it, not those a search or the start shows. */
  let unfolding = "";
  function fold(p: string) {
    open[p] = !open[p];
    unfolding = open[p] ? p : "";
  }
  function unfolds(el: HTMLElement, p: string) {
    if (untrack(() => unfolding) !== p) return;
    unfolding = "";
    settle(el, -5);
  }

  // ---- the order: as dragged (none), by name, or by date, the last changed first; each workspace
  // keeps its own (Settings `sidebar_sort`), on this computer ----
  const order = $derived(app.settings?.sidebar_sort[app.store.id] ?? "");
  let sortMenu = $state<{ x: number; y: number } | null>(null);
  /** How the one tree is drawn (Settings `sidebar_layout`): classes and CSS, not another tree. */
  const layout = $derived(app.settings?.sidebar_layout ?? "calm");
  function sortBy(by: "" | "name" | "date") {
    const s = app.settings;
    if (!s) return;
    if (by) s.sidebar_sort[app.store.id] = by;
    else delete s.sidebar_sort[app.store.id];
  }
  /** `root`: the empty space around the sessions; `many`: on one of several picked rows. */
  let menu = $state<{ x: number; y: number; i?: number; folder?: string; root?: boolean; many?: boolean } | null>(null);
  let list: HTMLDivElement;

  const folderOf = folderAt;
  /** Every folder there is, stored or there through a session (Prod/Web counts Prod too). */
  const folders = $derived(
    new Set([...app.store.folder.map((f) => f.path), ...app.store.session.flatMap((s) => s.folder.split("/").filter(Boolean).map((_, i, p) => p.slice(0, i + 1).join("/")))]),
  );
  $effect(() => {
    const s = app.settings;
    if (!s || lock.sealed) return; // sealed, there are no folders to go by
    const id = app.store.id;
    if (id !== openOf) return;
    const list = s.remember_folders ? Object.keys(open).filter((p) => open[p] && folders.has(p)).sort() : [];
    if (JSON.stringify(list) === JSON.stringify(s.open_in[id] ?? [])) return;
    if (list.length) s.open_in[id] = list;
    else delete s.open_in[id];
  });
  const tagsOf = (path: string) => folderOf(path)?.tags ?? [];
  /** Sibling folders: the ones dragged into place first, in that order, then the rest by name. */
  const rank = (p: string) => folderOf(p)?.order || Infinity;
  const byOrder = (a: Node, b: Node) => rank(a.path) - rank(b.path) || byName(nameOf(a.path), nameOf(b.path));

  const tree = $derived.by(() => {
    const root: Node = { path: "", children: new Map(), items: [], count: 0, latest: 0 };
    /** The node of `folder`, made on the way; a session there (`at`: when it last changed) counts in each level. */
    const walk = (folder: string, at?: number) => {
      let n = root;
      const count = () => at !== undefined && (n.count++, (n.latest = Math.max(n.latest, at)));
      count();
      for (const part of folder.split("/").filter(Boolean)) {
        const path = n.path ? `${n.path}/${part}` : part;
        if (!n.children.has(part)) n.children.set(part, { path, children: new Map(), items: [], count: 0, latest: 0 });
        n = n.children.get(part)!;
        count();
      }
      return n;
    };
    // A search shows what it found and the folders that hold it, no empty ones.
    if (!words.length) app.store.folder.forEach((f) => walk(f.path));
    app.store.session.forEach((s, i) => (!words.length || matches(s)) && walk(s.folder, s.modified ?? 0).items.push(i));
    const list = app.store.session;
    const folders = { "": byOrder, name: (a: Node, b: Node) => byName(nameOf(a.path), nameOf(b.path)), date: (a: Node, b: Node) => b.latest - a.latest || byName(nameOf(a.path), nameOf(b.path)) }[order];
    // Sessions never dated (from before dates were kept) come last, in the order they are stored.
    const items = { "": null, name: (a: number, b: number) => byName(list[a].name, list[b].name), date: (a: number, b: number) => (list[b].modified ?? 0) - (list[a].modified ?? 0) }[order];
    const sort = (n: Node): Node => ({
      ...n,
      items: items ? [...n.items].sort(items) : n.items,
      children: new Map([...n.children].sort(([, a], [, b]) => folders(a, b)).map(([k, v]) => [k, sort(v)])),
    });
    return sort(root);
  });
  /** The first session as the tree shows it, folders before sessions at each level: a search's
   *  first hit, which Enter opens. */
  const firstOf = (n: Node): number | undefined => {
    for (const child of n.children.values()) {
      const i = firstOf(child);
      if (i !== undefined) return i;
    }
    return n.items[0];
  };
  const hit = $derived(words.length ? firstOf(tree) : undefined);

  /** Deletes one session at once (it was picked by name from its menu), with Undo for a while. */
  function remove(i: number) {
    const [gone] = app.store.session.splice(i, 1);
    saveStore();
    toast(_("Deleted {name}.", { name: gone.name }), {
      label: _("Undo"),
      run: () => {
        app.store.session.splice(Math.min(i, app.store.session.length), 0, gone);
        saveStore();
      },
    });
  }

  // ---- picking several: rows by key, "s<index>" for a session, "f<path>" for a folder ----
  let chosen = $state(new Set<string>());
  /** The row clicked last without Ctrl: Shift+click picks from there, Ctrl+click adds to it. */
  let anchor: string | null = null;
  // Sessions come and go, or another workspace's show: indexes no longer mean the same rows.
  $effect(() => {
    void [app.store, app.store.session.length];
    chosen = new Set();
    untrack(() => menu?.i !== undefined || menu?.many) && (menu = null);
  });
  const keyOf = (el: HTMLElement) => (el.dataset.folder !== undefined ? "f" + el.dataset.folder : "s" + el.dataset.session);

  /** Ctrl+click (Cmd on macOS) picks a row or lets it go; Shift+click picks the rows from the
   *  anchor. True if it did: the click does nothing else then. */
  function choose(e: MouseEvent, key: string): boolean {
    if (!(e.ctrlKey || e.metaKey || e.shiftKey)) {
      if (chosen.size) chosen = new Set();
      anchor = key;
      return false;
    }
    const next = new Set(chosen);
    const keys = rows().map(keyOf);
    if (e.shiftKey && anchor && keys.includes(anchor)) {
      const [a, b] = [keys.indexOf(anchor), keys.indexOf(key)].sort((x, y) => x - y);
      keys.slice(a, b + 1).forEach((k) => next.add(k));
    } else {
      // Only the row clicked: the anchor isn't shown picked, so picking it too would hand a
      // later "Delete" a row (maybe a whole folder) nobody saw chosen.
      if (!next.delete(key)) next.add(key);
      anchor = key;
    }
    chosen = next;
    return true;
  }

  /** The picked sessions (indexes) and folders; whatever's inside a picked folder goes with it. */
  function picked() {
    const all = [...chosen].filter((k) => k[0] === "f").map((k) => k.slice(1));
    const folders = all.filter((p) => !all.some((q) => q !== p && inside(p, q)));
    const sessions = [...chosen]
      .filter((k) => k[0] === "s")
      .map((k) => Number(k.slice(1)))
      .filter((i) => app.store.session[i] && !folders.some((p) => inside(app.store.session[i].folder, p)));
    return { sessions, folders };
  }
  /** How many sessions a pick holds, the ones in its folders too. */
  const countPicked = (p: ReturnType<typeof picked>) =>
    app.store.session.filter((s, i) => p.sessions.includes(i) || p.folders.some((f) => inside(s.folder, f))).length;

  /** Moves the picked rows into `folder` ("": the top level); sessions next to session `row` if given. */
  function moveChosen(folder: string, row?: number, after?: boolean) {
    const { sessions, folders } = picked();
    const list = app.store.session;
    const items = sessions.map((i) => list[i]);
    const next = row !== undefined && !sessions.includes(row) ? list[row] : undefined;
    for (const p of folders) {
      // Not into itself or below itself, nor where it is already.
      if (inside(folder, p) || parentOf(p) === folder) continue;
      const f = folderOf(p);
      if (f) f.order = 0;
      moveFolder(p, [folder, nameOf(p)].filter(Boolean).join("/"));
    }
    if (next) {
      for (const i of [...sessions].sort((a, b) => b - a)) list.splice(i, 1);
      list.splice(list.indexOf(next) + (after ? 1 : 0), 0, ...items);
    }
    for (const s of items) s.folder = folder;
    if (folder) open[folder] = true;
    chosen = new Set();
    saveStore();
  }

  /** The pick waiting for "Delete them?", and the one waiting for a workspace to move to. */
  let deletingMany = $state<Held | null>(null);
  let moving = $state<Held | null>(null);
  /** A pick that waits for an answer: by id, as another window can change the list meanwhile. */
  type Held = { ids: string[]; folders: string[] };
  const hold = (p: ReturnType<typeof picked>): Held => ({ ids: p.sessions.map((i) => sessionId(app.store.session[i])), folders: p.folders });
  /** The rows it is by now. */
  const held = (p: Held) => ({ sessions: app.store.session.flatMap((s, i) => (p.ids.includes(sessionId(s)) ? [i] : [])), folders: p.folders });

  function deleteChosen() {
    const { sessions, folders } = held(deletingMany!);
    app.store.session = app.store.session.filter((s, i) => !sessions.includes(i) && !folders.some((p) => inside(s.folder, p)));
    app.store.folder = app.store.folder.filter((f) => !folders.some((p) => inside(f.path, p)));
    [deletingMany, chosen] = [null, new Set()];
    saveStore();
  }

  /** Gives every picked session, and every picked folder itself, name colour `c` ("": none, so a
   *  session takes its folder's again). Each row seen picked gets it, even one inside a picked
   *  folder; Undo puts the old colours back. */
  function tintChosen(c: string) {
    const keys = [...chosen];
    const sessions = keys.filter((k) => k[0] === "s").map((k) => Number(k.slice(1))).filter((i) => app.store.session[i]);
    const paths = keys.filter((k) => k[0] === "f").map((k) => k.slice(1));
    const ids = sessions.map((i) => sessionId(app.store.session[i]));
    const before = { sessions: sessions.map((i) => app.store.session[i].color), folders: paths.map((p) => folderOf(p)?.color ?? "") };
    const paint = (sc: (n: number) => string, fc: (n: number) => string) => {
      for (const s of app.store.session) if (ids.includes(sessionId(s))) s.color = sc(ids.indexOf(sessionId(s)));
      paths.forEach((p, n) => {
        const f = folderOf(p);
        if (f) f.color = fc(n);
        // A folder that exists only through its sessions is stored once it has a colour to keep.
        else if (fc(n)) app.store.folder.push({ path: p, tags: [], color: fc(n), icon: "" });
      });
      saveStore();
    };
    paint(() => c, () => c);
    toast(_("Changed the colour of {n} names.", { n: sessions.length + paths.length }), {
      label: _("Undo"),
      run: () => paint((n) => before.sessions[n], (n) => before.folders[n]),
    });
  }

  /** The other workspaces, to move sessions to ("" the default one). */
  const elsewhere = $derived(["", ...app.workspaces].filter((w) => w !== app.workspace));
  const wsName = (w: string) => w || _("Default workspace");

  /** Moves the pick to workspace `to` (src/main.rs `move_to_workspace`). */
  async function toWorkspace(to: string) {
    const pick = moving!;
    moving = null;
    try {
      await saveStore(); // the backend counts sessions as stored
      const { sessions, folders } = held(pick);
      const n = countPicked({ sessions, folders });
      useWorkspaces(await invoke<Workspaces>("move_to_workspace", { to, sessions, folders }));
      app.status = _("Moved {n} sessions to {workspace}.", { n, workspace: wsName(to) });
    } catch (e) {
      app.status = String(e);
    }
  }

  // ---- folder actions ----
  /** `fresh`: a new folder, made in `parent`. */
  let editing = $state<{ path: string; parent: string; fresh: boolean; name: string; tags: string; color: string; icon: string; still: boolean } | null>(null);
  /** What the Export dialog is for: session ids and folder paths, both empty for all. */
  let exporting = $state<{ sessions?: string[]; folders?: string[] } | null>(null);
  let deleting = $state<string | null>(null);
  /** A folder whose many sessions wait for "open them all anyway?". */
  let openingAll = $state<string | null>(null);

  const parentOf = (p: string) => p.split("/").slice(0, -1).join("/");
  const nameOf = (p: string) => p.split("/").pop() ?? p;
  const countIn = (p: string) => app.store.session.filter((s) => inside(s.folder, p)).length;
  /** More than this many at once asks first. */
  const MANY = 16;
  function openAll(p: string, sure = false) {
    if (!sure && countIn(p) > MANY) return void (openingAll = p);
    openingAll = null;
    app.store.session.filter((s) => inside(s.folder, p)).forEach((s) => onopen(s));
  }

  /** Rename (moving everything inside along) and set the tags, colour and icon; or make a new folder. */
  function saveFolder() {
    const { path, parent, fresh, name, tags, color, icon, still } = editing!;
    const to = [parent, name.trim()].filter(Boolean).join("/");
    if (!fresh) moveFolder(path, to);
    const list = [...new Set(tags.split(",").map((t) => t.trim()).filter(Boolean))];
    const f = folderOf(to);
    if (f) Object.assign(f, { tags: list, color, icon, still });
    else app.store.folder.push({ path: to, tags: list, color, icon, still });
    // Only folders with something to remember, or nothing in them, are stored; the rest exist
    // through their sessions.
    app.store.folder = app.store.folder.filter((f) => f.tags.length || f.color || f.icon || f.order || !countIn(f.path));
    if (fresh) open[parent] = true;
    [editing, chosen] = [null, new Set()]; // the pick names folders by path
    saveStore();
  }

  /** Moves folder `from` to path `to`, its subfolders and sessions along; folders that end up on
   *  the same path become one. */
  function moveFolder(from: string, to: string) {
    const move = (p: string) => (inside(p, from) ? to + p.slice(from.length) : p);
    for (const s of app.store.session) s.folder = move(s.folder);
    for (const f of app.store.folder) f.path = move(f.path);
    for (const p of Object.keys(open)) if (inside(p, from) && open[p]) open[move(p)] = true;
    const merged = new Map<string, Folder>();
    for (const f of app.store.folder) {
      const m = merged.get(f.path);
      merged.set(f.path, m ? { ...m, tags: [...new Set([...m.tags, ...f.tags])], color: m.color || f.color, icon: m.icon || f.icon } : f);
    }
    app.store.folder = [...merged.values()];
  }

  function deleteFolder(path: string) {
    app.store.session = app.store.session.filter((s) => !inside(s.folder, path));
    app.store.folder = app.store.folder.filter((f) => !inside(f.path, path));
    deleting = null;
    saveStore();
  }

  const editFolder = (p: string) =>
    (editing = { path: p, parent: parentOf(p), fresh: false, name: nameOf(p), tags: tagsOf(p).join(", "), color: folderOf(p)?.color ?? "", icon: folderOf(p)?.icon ?? "", still: !!folderOf(p)?.still });
  const newFolder = (parent: string) => (editing = { path: "", parent, fresh: true, name: "", tags: "", color: "", icon: "", still: false });

  /** Copies a folder, its subfolders and their sessions next to it as "name (copy)". */
  function duplicateFolder(path: string) {
    let to = _("{name} (copy)", { name: path });
    for (let n = 2; folders.has(to); n++) to = _("{name} (copy {n})", { name: path, n });
    const move = (p: string) => to + p.slice(path.length);
    const was = app.store.session.filter((s) => inside(s.folder, path));
    const sessions = was.map((s) => ({ ...$state.snapshot(s), id: newId(), folder: move(s.folder) }));
    // A place copied together with its server points at the copy of it.
    for (const c of sessions) {
      const i = was.findIndex((s) => s.kind.type === "ssh" && c.kind.type === "containers" && s.id === c.kind.on);
      if (c.kind.type === "containers" && i >= 0) c.kind.on = sessions[i].id;
    }
    const copies = app.store.folder.filter((f) => inside(f.path, path)).map((f) => ({ ...$state.snapshot(f), path: move(f.path) }));
    if (!copies.some((f) => f.path === to)) copies.push({ path: to, tags: [], color: "", icon: "" });
    app.store.session.push(...sessions);
    app.store.folder.push(...copies);
    saveStore();
  }
  // ---- dragging: a session onto a folder moves it in, between sessions puts it there; a folder
  // onto another nests it there, onto its top or bottom edge puts it before or after, onto the
  // empty space moves it to the top level ----
  /** `folder`: where it would go (null: nowhere); `row`, `after`: next to that session. */
  let drag = $state<{ i: number; folder: string | null; row?: number; after?: boolean } | null>(null);
  /** The folder being dragged, and the folder it would go into or next to ("": the top level). */
  let fdrag = $state<{ p: string; to?: string; where?: "before" | "after" | "into" } | null>(null);
  /** The tree isn't in the order things were dragged into (sorted, or a search's hits): a drag
   *  still moves into a folder, but puts nothing between two rows. */
  const placed = $derived(!!order || words.length > 0);

  const grab = (e: PointerEvent, i: number) =>
    follow(
      e,
      (m) => {
        const under = document.elementFromPoint(m.clientX, m.clientY);
        const row = under?.closest<HTMLElement>("[data-session]");
        const dir = under?.closest<HTMLElement>("[data-folder]");
        if (row) {
          const [j, r] = [Number(row.dataset.session), row.getBoundingClientRect()];
          // Sorted, or narrowed by a search, a place among the rows means nothing: into its folder.
          drag = placed ? { i, folder: app.store.session[j].folder } : { i, folder: app.store.session[j].folder, row: j, after: m.clientY > r.top + r.height / 2 };
        } else drag = { i, folder: dir ? dir.dataset.folder! : under?.closest(".list") ? "" : null };
      },
      (dropped) => {
        // A picked row takes the other picked ones along.
        if (dropped && drag && drag.folder !== null) {
          if (chosen.has("s" + i) && chosen.size > 1) moveChosen(drag.folder, drag.row, drag.after);
          else place(drag.i, drag.folder, drag.row, drag.after);
        }
        drag = null;
      },
    );

  const grabFolder = (e: PointerEvent, p: string) =>
    follow(
      e,
      (m) => {
        const under = document.elementFromPoint(m.clientX, m.clientY);
        const dir = under?.closest<HTMLElement>("[data-folder]");
        const to = dir ? dir.dataset.folder! : under?.closest(".list") && !under.closest("[data-session]") ? "" : null;
        // Not into itself or below itself, nor into where it already is.
        if (to === null || inside(to, p)) return void (fdrag = { p });
        const r = dir?.getBoundingClientRect();
        const y = r ? (m.clientY - r.top) / r.height : 0.5;
        const where = placed || !dir ? "into" : y < 0.3 ? "before" : y > 0.7 ? "after" : "into";
        fdrag = where === "into" && to === parentOf(p) ? { p } : { p, to, where };
      },
      (dropped) => {
        if (dropped && fdrag?.where) {
          const { to, where } = fdrag as { to: string; where: "before" | "after" | "into" };
          if (chosen.has("f" + p) && chosen.size > 1) moveChosen(where === "into" ? to : parentOf(to));
          else dropFolder(p, to, where);
        }
        fdrag = null;
      },
    );

  /** Moves folder `p` into folder `to`, or next to it (into its parent if that's elsewhere). */
  function dropFolder(p: string, to: string, where: "before" | "after" | "into") {
    const parent = where === "into" ? to : parentOf(to);
    let at = p;
    if (parent !== parentOf(p)) {
      at = [parent, nameOf(p)].filter(Boolean).join("/");
      const f = folderOf(p);
      if (f) f.order = 0; // its place was among its old siblings
      moveFolder(p, at);
    }
    if (where === "into") open[to] = true;
    else reorder(at, to, where === "after");
    chosen = new Set(); // it names folders by path
    saveStore();
  }

  /** Puts folder `p` before or after its sibling `to`, numbering all the siblings to keep the order. */
  function reorder(p: string, to: string, after: boolean) {
    const siblings = [...folders].filter((f) => f !== p && parentOf(f) === parentOf(p)).sort((a, b) => rank(a) - rank(b) || byName(nameOf(a), nameOf(b)));
    siblings.splice(siblings.indexOf(to) + (after ? 1 : 0), 0, p);
    siblings.forEach((path, i) => {
      const f = folderOf(path);
      if (f) f.order = i + 1;
      else app.store.folder.push({ path, tags: [], color: "", icon: "", order: i + 1 });
    });
  }

  /** Moves session `i` into `folder`: next to session `row` if given, else where it was. */
  function place(i: number, folder: string, row?: number, after?: boolean) {
    if (row === i) return;
    const list = app.store.session;
    const [s] = list.splice(i, 1);
    s.folder = folder;
    let to = row === undefined ? i : row + (after ? 1 : 0);
    if (row !== undefined && row > i) to--;
    list.splice(to, 0, s);
    if (folder) open[folder] = true;
    chosen = new Set(); // it names sessions by their place in the list
    saveStore();
  }

  // ---- the keyboard: Tab stops once at the list, on the row used last; Up and Down walk the
  // rows, Right opens a folder (then steps into it), Left closes it (else steps out to the
  // folder above), Enter opens a session ----
  let lastRow: HTMLElement | null = null;
  const rows = () => [...list.querySelectorAll<HTMLElement>("[data-session], [data-folder]")];
  function enterList(e: FocusEvent) {
    if (!list.contains(e.relatedTarget as Element | null)) (lastRow?.isConnected ? lastRow : rows()[0])?.focus();
  }
  function walk(e: KeyboardEvent) {
    const row = e.target as HTMLElement;
    const all = rows();
    const at = all.indexOf(row);
    if (at < 0) return;
    // Shift+Tab leaves from the list itself, not from the rows above this one.
    if (e.key === "Tab" && e.shiftKey) return list.focus();
    const p = row.dataset.folder;
    const s = p === undefined ? app.store.session[Number(row.dataset.session)] : undefined;
    const rtl = getComputedStyle(list).direction === "rtl";
    const key = rtl ? ({ ArrowLeft: "ArrowRight", ArrowRight: "ArrowLeft" }[e.key] ?? e.key) : e.key;
    const go = (i: number) => all[Math.max(0, Math.min(all.length - 1, i))].focus();
    if (key === "ArrowDown") go(at + 1);
    else if (key === "ArrowUp") go(at - 1);
    else if (key === "Home") go(0);
    else if (key === "End") go(all.length - 1);
    else if (key === "ArrowRight" && p !== undefined) open[p] ? go(at + 1) : fold(p);
    else if (key === "ArrowLeft") {
      const up = p === undefined ? s!.folder : open[p] ? null : parentOf(p);
      if (up === null) open[p!] = false;
      else if (up) list.querySelector<HTMLElement>(`[data-folder="${CSS.escape(up)}"]`)?.focus();
    } else if (e.key === "Enter" && s) onopen(s);
    else if (e.key === "Escape" && chosen.size) (e.stopPropagation(), (chosen = new Set()));
    else if (e.key === "Delete" && chosen.size) deletingMany = hold(picked());
    else return;
    e.preventDefault();
  }

  let search = $state<HTMLInputElement>();
  /** With the keyboard anywhere in the list, as after a click on a row, typing narrows it: the field
   *  takes the keyboard before the character lands, so it's typed there. */
  function type(e: KeyboardEvent) {
    const altGr = e.getModifierState("AltGraph");
    if (!search || e.isComposing || e.key.length !== 1 || ((e.ctrlKey || e.altKey || e.metaKey) && !altGr)) return;
    // Space presses the row or button that has the keyboard.
    if (e.key === " " || (e.target as HTMLElement).closest("input")) return;
    search.focus();
    search.select();
  }
  const listen = (el: HTMLElement) => {
    el.addEventListener("keydown", type);
    return () => el.removeEventListener("keydown", type);
  };

  // New rows are shown: every folder above them opens, then the first scrolls into view.
  $effect(() => {
    if (!arrived.length) return;
    untrack(() => {
      for (const s of app.store.session.filter((s) => arrived.includes(sessionId(s))))
        s.folder.split("/").filter(Boolean).forEach((__, i, p) => (open[p.slice(0, i + 1).join("/")] = true));
      tick().then(() => list?.querySelector(".arrived")?.scrollIntoView({ block: "nearest" }));
    });
  });

  const newHere = (folder: string) => onedit(newSession("ssh", folder), null);
  const contextMenu = (e: MouseEvent, at: { i?: number; folder?: string; root?: boolean }) => {
    e.preventDefault();
    e.stopPropagation();
    // On a picked row, the menu is for all of them; on another, the pick is let go.
    const key = at.i !== undefined ? "s" + at.i : at.folder !== undefined ? "f" + at.folder : null;
    const many = !!key && chosen.has(key) && chosen.size > 1;
    if (!many && key) chosen = new Set();
    menu = { x: e.clientX, y: e.clientY, ...at, many };
  };
</script>

<svelte:window onclick={() => ([menu, sortMenu] = [null, null])} />

{#snippet row(i: number)}
  {@const s = app.store.session[i]}
  {@const look = lookOf(s)}
  {@const one = app.settings?.single_click_open}
  {@const on = live.get(sessionId(s))}
  <button
    class="flat item leaf"
    class:before={drag?.row === i && !drag.after}
    class:after={drag?.row === i && drag.after}
    class:live={on === true}
    class:idle={on === false}
    class:current={current === sessionId(s)}
    class:chosen={chosen.has("s" + i)}
    class:arrived={arrived.includes(sessionId(s))}
    class:hit={hit === i}
    data-session={i}
    tabindex="-1"
    title={details(s, on)}
    onpointerdown={(e) => grab(e, i)}
    onclick={(e) => !dragged() && !choose(e, "s" + i) && one && onopen(s)}
    ondblclick={(e) => !one && !(e.ctrlKey || e.metaKey || e.shiftKey) && onopen(s)}
    oncontextmenu={(e) => contextMenu(e, { i })}
  >
    <SessionIcon icon={look.icon} color={look.color} still={look.still} /><span class="name" class:tinted={!!look.tint} style:--tint={look.tint || null}>{s.name}</span>
    {#if layout === "detailed"}
      {@const address = bare(host(s.kind), s.kind.type)}
      {@const who = lead(address, s.kind.type)}
      <span class="sub"><bdi dir="ltr"><span class="who">{who}</span>{address.slice(who.length) || _(KIND_NAMES[s.kind.type])}</bdi></span>
    {/if}
  </button>
{/snippet}

{#snippet folder(n: Node)}
  {#each n.children as [name, child] (name)}
    {@const p = child.path}
    {@const tags = tagsOf(p)}
    {@const icon = folderOf(p)?.icon || (isOpen(p) ? "folder-open" : "folder")}
    {@const tint = folderColor(p)}
    <!-- a folder has no kind: its icon wears its mark, its lightness held like a marked name's (app.css `.tinted`) -->
    {@const iconTint = marked(tint)}
    <button
      class="flat item"
      class:into={(drag?.folder === p && drag.row === undefined) || (fdrag?.to === p && fdrag.where === "into")}
      class:before={fdrag?.to === p && fdrag.where === "before"}
      class:after={fdrag?.to === p && fdrag.where === "after"}
      class:chosen={chosen.has("f" + p)}
      class:heading={layout === "sections" && !p.includes("/")}
      data-folder={p}
      tabindex="-1"
      aria-expanded={isOpen(p)}
      {...{ "aria-description": tags.length
        ? _("{folder}: {n} sessions, tagged {tags}", { folder: p.split("/").pop()!, n: child.count, tags: tags.join(", ") })
        : _("{folder}: {n} sessions", { folder: p.split("/").pop()!, n: child.count }) }}
      title={tags.length ? `Tags: ${tags.join(", ")}` : p}
      onpointerdown={(e) => grabFolder(e, p)}
      onclick={(e) => !dragged() && !choose(e, "f" + p) && fold(p)}
      oncontextmenu={(e) => contextMenu(e, { folder: p })}
    >
      <span class="caret" class:down={isOpen(p)}><Icon name="chevron-right" size={14} /></span><SessionIcon {icon} color={iconTint} still={folderOf(p)?.still} /><span class="name" class:tinted={!!tint} style:--tint={tint || null}>{name}</span>
      {#if tags.length}<span class="tags" aria-hidden="true"><span>{#each tags.slice(0, 2) as t (t)}<span class="tag">{t}</span>{/each}{#if tags.length > 2}<span class="tag">+{tags.length - 2}</span>{/if}</span></span>{/if}
      <span class="count" aria-hidden="true">{child.count}</span>
    </button>
    {#if isOpen(p)}
      <div class="indent" {@attach (el) => unfolds(el, p)}>{@render folder(child)}</div>
    {/if}
  {/each}
  <!-- in Sections, what is in no folder stands clear of the last one -->
  {#if layout === "sections" && !n.path && n.children.size && n.items.length}<hr />{/if}
  {#each n.items as i (i)}{@render row(i)}{/each}
{/snippet}

<nav class="sessions" class:sections={layout === "sections"} class:detailed={layout === "detailed"} style:--t-side="{app.settings?.sidebar_font_size ?? 13}px" {@attach (el) => listen(el)}>
  <!-- The head: a field that narrows the tree as you type, and the view's menu at its end. It
       comes with the first session or folder: the empty sidebar says what goes here instead. -->
  {#if app.store.session.length || app.store.folder.length}
    <div class="head">
      <label class="search">
        <Icon name="search" size={15} />
        <input
          type="search"
          bind:this={search}
          bind:value={query}
          placeholder={_("Search sessions")}
          aria-label={_("Search sessions")}
          onkeydown={(e) => {
            // Enter opens the first hit (its row is lit); Down steps into the list.
            if (e.key === "Enter" && hit !== undefined) (e.preventDefault(), onopen(app.store.session[hit]));
            else if (e.key === "ArrowDown") (e.preventDefault(), rows()[0]?.focus());
            else if (e.key === "Escape" && query) (e.stopPropagation(), (query = ""));
          }}
        />
      </label>
      <button
        class="flat icon-only"
        class:on={!!order}
        title={_("Layout and order")}
        aria-label={_("Layout and order")}
        aria-haspopup="menu"
        aria-expanded={!!sortMenu}
        onclick={(e) => {
          e.stopPropagation();
          const r = e.currentTarget.getBoundingClientRect();
          [menu, sortMenu] = [null, sortMenu ? null : { x: document.documentElement.dir === "rtl" ? r.left : r.right, y: r.bottom + 3 }];
        }}><Icon name="dots-vertical-rounded" /></button
      >
    </div>
  {/if}
  <!-- svelte-ignore a11y_no_static_element_interactions, a11y_no_noninteractive_tabindex -->
  <div
    class="list"
    class:into={(drag?.folder === "" && drag.row === undefined) || fdrag?.to === ""}
    bind:this={list}
    tabindex="0"
    aria-label={_("Sessions")}
    onfocus={enterList}
    onfocusin={(e) => e.target !== list && (lastRow = e.target as HTMLElement)}
    onkeydown={walk}
    oncontextmenu={(e) => contextMenu(e, { root: true })}
  >
    {@render folder(tree)}
    <!-- Nothing saved, not even a folder: say what goes here and how to fill it, rather than leave
         a blank column. It goes once the first session or folder is there. -->
    {#if words.length && !tree.count}
      <p class="none weak">{_("No session matches.")}</p>
    {:else if !tree.children.size && !tree.items.length}
      <div class="empty">
        <p class="what" title={_("Servers, desktops and websites you save are listed here, in folders, to open in a tab.")}>{_("No saved sessions yet")}</p>
        <button class="primary" onclick={() => newHere("")}><Icon name="plus" size={16} />{_("New session")}</button>
        <button onclick={onimport}><Icon name="import" size={16} />{_("Import sessions")}</button>
      </div>
    {/if}
  </div>
</nav>

{#if sortMenu}
  <!-- the layout and the order in use are ticked; the first order is the one rows were dragged into -->
  <div class="menu view" aria-label={_("Layout and order")} {@attach menuAt(() => (sortMenu = null), sortMenu.x, sortMenu.y)}>
    <div role="group" aria-label={_("Layout")}>
      <span class="weak" aria-hidden="true">{_("Layout")}</span>
      {#each [["calm", N_("Calm")], ["sections", N_("Sections")], ["detailed", N_("Detailed")]] as const as [id, label] (id)}
        <button role="menuitemradio" aria-checked={layout === id} onclick={() => app.settings && (app.settings.sidebar_layout = id)}>{#if layout === id}<Icon name="check" />{/if}{_(label)}</button>
      {/each}
    </div>
    <div class="sep" role="group" aria-label={_("Order")}>
      <span class="weak" aria-hidden="true">{_("Order")}</span>
      {#each [["", N_("Default order")], ["name", N_("Sort by name")], ["date", N_("Sort by date")]] as const as [by, label] (by)}
        <button role="menuitemradio" aria-checked={order === by} onclick={() => sortBy(by)}>{#if order === by}<Icon name="check" />{/if}{_(label)}</button>
      {/each}
    </div>
  </div>
{/if}

{#if menu?.many}
  {@const p = picked()}
  <div class="menu" {@attach menuAt(() => (menu = null), menu.x, menu.y)}>
    {#if elsewhere.length}<button onclick={() => (moving = hold(p))}><Icon name="cluster" />{_("Move to workspace…")}</button>{/if}
    <!-- the swatches are menu items too: arrow keys reach them, Enter or a click applies one -->
    <div class="sep tints" role="group" aria-label={_("Name colour")}>
      <span class="weak">{_("Name colour")}</span>
      <div class="row wrap">
        <button class="swatch auto" title={_("No colour")} aria-label={_("No colour")} style:--c="var(--fg)" onclick={() => tintChosen("")}></button>
        {#each COLORS as c (c)}
          <button class="swatch" title={c} aria-label={_("Colour {c}", { c })} style:--c={c} onclick={() => tintChosen(c)}></button>
        {/each}
      </div>
    </div>
    <button onclick={() => (exporting = { sessions: p.sessions.map((i) => sessionId(app.store.session[i])), folders: p.folders })}><Icon name="download" />{_("Export")}</button>
    <button onclick={() => (chosen = new Set())}>{_("Clear selection")}</button>
    <button class="danger" onclick={() => (deletingMany = hold(p))}><Icon name="trash" />{_("Delete…")}</button>
  </div>
{:else if menu?.i !== undefined}
  {@const s = app.store.session[menu.i]}
  {@const i = menu.i}
  <div class="menu" {@attach menuAt(() => (menu = null), menu.x, menu.y)}>
    <button onclick={() => onopen(s)}><Icon name="play" />{_("Open")}</button>
    {#if s.kind.type === "browser"}
      {@const url = s.kind.url}
      <button onclick={() => openUrl(url)}><Icon name="globe" />{_("Open in system browser")}</button>
    {/if}
    <button onclick={() => onedit(s, i)}><Icon name="edit" />{_("Edit")}</button>
    <button onclick={() => onedit({ ...$state.snapshot(s), id: newId(), name: _("{name} (copy)", { name: s.name }) }, null)}><Icon name="copy" />{_("Duplicate")}</button>
    {#if elsewhere.length}<button onclick={() => (moving = hold({ sessions: [i], folders: [] }))}><Icon name="cluster" />{_("Move to workspace…")}</button>{/if}
    <button onclick={() => (exporting = { sessions: [sessionId(s)] })}><Icon name="download" />{_("Export")}</button>
    <button class="danger" onclick={() => remove(i)}><Icon name="trash" />{_("Delete")}</button>
  </div>
{:else if menu?.folder !== undefined}
  {@const p = menu.folder}
  <div class="menu" {@attach menuAt(() => (menu = null), menu.x, menu.y)}>
    <button onclick={() => openAll(p)} disabled={!countIn(p)}><Icon name="play" />{_("Open all ({n})", { n: countIn(p) })}</button>
    <button onclick={() => editFolder(p)}><Icon name="edit" />{_("Edit folder")}</button>
    <button onclick={() => newHere(p)}><Icon name="plus" />{_("New session here")}</button>
    <button onclick={() => newFolder(p)}><Icon name="folder-plus" />{_("New folder here")}</button>
    <button onclick={() => duplicateFolder(p)}><Icon name="copy" />{_("Duplicate folder")}</button>
    {#if elsewhere.length}<button onclick={() => (moving = hold({ sessions: [], folders: [p] }))}><Icon name="cluster" />{_("Move to workspace…")}</button>{/if}
    <button onclick={() => (exporting = { folders: [p] })}><Icon name="download" />{_("Export")}</button>
    <button class="danger" onclick={() => (deleting = p)}><Icon name="trash" />{_("Delete folder")}</button>
  </div>
{:else if menu?.root}
  <div class="menu" {@attach menuAt(() => (menu = null), menu.x, menu.y)}>
    <button onclick={() => newHere("")}><Icon name="plus" />{_("New session")}</button>
    <button onclick={() => newFolder("")}><Icon name="folder-plus" />{_("New folder")}</button>
    <button onclick={() => (exporting = {})} disabled={!app.store.session.length}><Icon name="download" />{_("Export all sessions")}</button>
  </div>
{/if}

{#if editing}
  {@const ed = editing}
  {@const clash = !ed.name.trim() || ed.name.includes("/")}
  <Modal title={ed.fresh ? _("New folder") : _("Folder")} width={610} onclose={() => (editing = null)}>
    <div class="form">
      <span>{_("Name")}</span>
      <input bind:value={ed.name} {@attach (el) => el.focus()} />
      <span>{_("Tags")}</span>
      <input bind:value={ed.tags} placeholder={_("production, eu-west, customer-a")} />
      <Appearance bind:color={ed.color} bind:icon={ed.icon} bind:still={ed.still} fallbackIcon="folder" fallbackColor={folderColor(ed.parent)} />
    </div>
    <p class="weak">
      {_("Separate tags with commas. Searching the command palette for a tag finds every session in the folder, including subfolders. Sessions without a colour of their own take the folder's.")}
    </p>
    <div class="row">
      <button class="primary" disabled={clash} onclick={saveFolder}>{ed.fresh ? _("Create") : _("Save")}</button>
      <button onclick={() => (editing = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

{#if exporting}<Export {...exporting} onclose={() => (exporting = null)} />{/if}

{#if openingAll !== null}
  {@const p = openingAll}
  {@const n = countIn(p)}
  <Modal title={_("Open all {n} sessions?", { n })} width={377} onclose={() => (openingAll = null)}>
    <p>
      {_("That's a lot at once: each session is a connection and uses memory. xtermium may slow down, and servers may block that many logins arriving together.")}
    </p>
    <div class="row">
      <button class="primary" onclick={() => openAll(p, true)}>{_("Open all {n}", { n })}</button>
      <button {@attach (el) => el.focus()} onclick={() => (openingAll = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

{#if deleting !== null}
  {@const p = deleting}
  <Modal title={_("Delete {name}?", { name: nameOf(p) })} width={377} onclose={() => (deleting = null)}>
    <p>{_("This deletes the folder, its subfolders and the {n} sessions in them. Export it first if you might want them back.", { n: countIn(p) })}</p>
    <div class="row">
      <button class="primary danger" onclick={() => deleteFolder(p)}>{_("Delete folder")}</button>
      <!-- it can't be undone: Enter cancels -->
      <button {@attach (el) => el.focus()} onclick={() => (deleting = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

{#if deletingMany}
  {@const p = held(deletingMany)}
  <Modal title={_("Delete {n} sessions?", { n: countPicked(p) })} width={377} onclose={() => (deletingMany = null)}>
    <p>
      {p.folders.length
        ? _("This deletes the picked sessions, and the {n} picked folders with everything in them. Export them first if you might want them back.", { n: p.folders.length })
        : _("This deletes the picked sessions.")}
    </p>
    <div class="row">
      <button class="primary danger" onclick={deleteChosen}>{_("Delete")}</button>
      <button {@attach (el) => el.focus()} onclick={() => (deletingMany = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

{#if moving}
  {@const n = countPicked(held(moving))}
  <Modal title={_("Move {n} sessions to", { n })} width={377} onclose={() => (moving = null)}>
    <div class="choices">
      {#each elsewhere as w (w)}
        <button class="flat ws" onclick={() => toWorkspace(w)}><Icon name="cluster" />{wsName(w)}</button>
      {/each}
    </div>
    <p class="weak">{_("Folders keep their place, and the shared logins the sessions use are copied along. Open tabs stay open.")}</p>
  </Modal>
{/if}

<style>
  nav {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    padding-block-end: 5px;
  }
  /* the head: the search field and the order's button, one control high, inside the panel's 5px */
  .head {
    flex: none;
    display: flex;
    align-items: center;
    gap: 3px;
    padding: 5px 5px 0;
  }
  /* one quiet field, its glass inside it: the second layer over the panel, as the title bar's is */
  .search {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: var(--gap);
    height: var(--control);
    padding: 0 8px;
    border: 1px solid var(--field-line);
    border-radius: var(--r-control);
    background: rgba(var(--deep-rgb), var(--chrome-alpha));
    color: var(--weak);
  }
  .search:focus-within {
    border-color: var(--gold);
  }
  .search input {
    flex: 1;
    min-width: 0;
    height: 100%;
    padding: 0;
    border: 0;
    background: none;
    outline: none;
    box-shadow: none;
  }
  .head button {
    flex: none;
    color: var(--weak);
  }
  .head button.on {
    color: var(--gold);
  }
  .none {
    margin: 0;
    padding: 8px 13px;
    font-size: var(--t-s);
  }
  .list {
    flex: 1;
    overflow: auto;
    display: flex;
    flex-direction: column;
    padding: 5px 5px 0;
  }
  /* the empty sidebar: what goes here, then New session (the primary) and Import, full width */
  .empty {
    display: flex;
    flex-direction: column;
    gap: 5px;
    padding: 8px 13px;
  }
  .empty p {
    margin: 0;
    line-height: var(--dense);
  }
  .empty .what {
    font-weight: 600;
  }
  .empty .weak {
    margin-block-end: 8px;
    font-size: var(--t-s);
  }
  .empty button {
    justify-content: center;
    gap: var(--gap);
  }
  .item {
    flex: none;
    justify-content: flex-start;
    /* the names in the size set in Settings › Appearance, the row as tall as it needs (23px at 13) */
    font-size: var(--t-side);
    min-height: calc(max(var(--row), calc(var(--t-side) * var(--phi))) + 2px);
    padding: 0 5px;
    padding-inline-start: var(--lead);
    gap: var(--gap);
    text-align: start;
    /* a tab's corners: they follow Settings › Appearance, square where that is square */
    border-radius: min(var(--r-window), 8px);
    /* rows out of view aren't laid out or drawn: a folder of thousands opens at once */
    content-visibility: auto;
    contain-intrinsic-size: auto calc(var(--row) + 2px);
    /* room before the row's first thing: a folder's caret, or a session's icon */
    --lead: 5px;
  }
  /* In the tree a session leaves room for the caret folders have, so the icons of one level
     line up, and each level sits one caret further in (VS Code's explorer does the same). Its end
     is the column the folders' counts are in: the open tab's dot goes there. */
  .item.leaf {
    --lead: calc(5px + 14px + 5px);
    padding-inline-end: calc(5px + 13px + var(--gap));
  }
  /* a session with a tab open: a dot at its row's end, hollow once the connection is gone */
  .item:is(.live, .idle) {
    position: relative;
  }
  .item:is(.live, .idle)::after {
    content: "";
    position: absolute;
    /* under the middle of the counts: 5px from the edge, half of their 13px, less half the dot */
    inset-inline-end: 8px;
    top: 50%;
    translate: 0 -50%;
    box-sizing: border-box;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--ok);
  }
  .item.idle::after {
    background: none;
    border: 1.5px solid var(--weak);
  }
  .list:focus {
    outline: none;
  }
  .item:hover {
    background-color: var(--raised);
  }
  /* a search's first hit, the one Enter opens */
  .item.hit {
    background-color: var(--raised);
  }
  /* the session whose tab has the keyboard: filled and edged as the focused tab is */
  .item.current {
    background-color: var(--hover);
    box-shadow: inset 0 0 0 1px var(--line);
  }
  .item.chosen {
    background-color: var(--gold-soft);
  }
  /* where a dragged session or folder would land */
  .list.into,
  .item.into {
    background-color: color-mix(in srgb, var(--gold-fill) 18%, transparent);
  }
  /* (a straight line: a shadow would bend round the row's corners) */
  .item.before,
  .item.after {
    background-image: linear-gradient(var(--gold), var(--gold));
    background-repeat: no-repeat;
    background-size: 100% 2px;
    background-position: top;
  }
  .item.after {
    background-position: bottom;
  }
  /* a new session's row as it is first seen: the picked rows' amber wash swells and ebbs twice
     (App.svelte clears `arrived` after); under reduced motion the wash just shows while it lasts */
  .item.arrived {
    animation: arrived 1.2s ease-in-out 2;
  }
  @keyframes arrived {
    50% {
      background-color: var(--gold-soft);
      box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--gold) 55%, transparent);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .item.arrived {
      background-color: var(--gold-soft);
    }
  }
  /* folders are told from sessions by weight, not size */
  .item:not(.leaf) .name {
    font-weight: 600;
  }
  /* A folder's tags, quiet here (amber only under a pane). They get only the room its name leaves,
     all of them or none: a list that doesn't fit wraps onto a second line, which is cut off, so no
     part of it passes for the whole (the row's tooltip has them). */
  .tags {
    flex: 1 1 0;
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    column-gap: var(--gap);
    min-width: 0;
    margin-inline-start: calc(0px - var(--gap)); /* hidden, it takes no room of its own */
    height: 16px; /* one `.tag` line (app.css) */
    overflow: hidden;
  }
  /* (so that the list can wrap away; the gap after it stands before the list) */
  .tags::before {
    content: "";
    height: 100%;
  }
  .tags > span {
    display: flex;
    column-gap: var(--gap);
    /* apart from the count, which is as quiet */
    margin-inline-end: 3px;
  }
  .item .tag {
    padding: 0;
    background: none;
    color: var(--weak);
    font-size: clamp(0px, var(--t-side), var(--t-s)); /* never larger than the names */
  }
  /* ---- Sections: top-level folders are headings, with no folder icon and nothing indented under
     them ---- */
  /* (in the names' size and colour, or the folders inside would read as the section) */
  .item.heading .name {
    font-weight: 700;
  }
  /* a folder inside a section stands below its heading */
  .sections .item:not(.leaf):not(.heading) .name {
    font-weight: 500;
  }
  .heading :global(.session-icon) {
    display: none;
  }
  /* the chevron follows the name, and shows when it says something: closed, pointed at or focused */
  .heading .caret {
    order: 1;
    margin-inline-end: auto;
  }
  .heading:not(:hover, :focus-visible) .caret.down {
    opacity: 0;
  }
  .heading .tags,
  .heading .count {
    order: 2;
  }
  .heading + .indent {
    margin: 0;
    padding: 0;
    border: 0;
  }
  /* The room above a heading is the heading's own (a margin would be a gap to drop into), and no
     fill paints it; the taller vertical radius leaves the fill's top corners as round as the rest. */
  .list > .item.heading:not(:first-child) {
    border-block-start: 8px solid transparent;
    min-height: calc(max(var(--row), calc(var(--t-side) * var(--phi))) + 10px);
    /* no side or bottom border, which the clip would leave unpainted: padding stands in for it */
    border-width: 8px 0 0;
    padding-inline: calc(var(--lead) + 1px) calc(5px + 1px);
    padding-block-end: 1px;
    background-clip: padding-box;
    border-top-left-radius: min(var(--r-window), 8px) calc(min(var(--r-window), 8px) + 8px);
    border-top-right-radius: min(var(--r-window), 8px) calc(min(var(--r-window), 8px) + 8px);
  }
  .list > hr {
    flex: none;
    margin: 8px 5px 5px;
    border: 0;
    border-block-start: 1px solid color-mix(in srgb, var(--line) 60%, transparent);
  }
  /* ---- Detailed: a session's address under its name ---- */
  .detailed .item.leaf {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-content: center;
    row-gap: 0;
    padding-block: 3px;
    line-height: var(--dense);
    contain-intrinsic-size: auto calc(var(--row) * 2);
  }
  .detailed .leaf > :global(:first-child) {
    grid-row: 1 / 3;
  }
  /* the dot beside the name, as the icon is */
  .detailed .item.leaf::after {
    top: calc(3px + 0.7em);
  }
  .sub {
    grid-column: 2;
    overflow: hidden;
    text-overflow: ellipsis;
    font-size: 0.85em;
    color: var(--weak);
    white-space: nowrap;
    /* an address reads left to right in every language, and is cut at its end */
    direction: ltr;
    text-align: left;
  }
  :global([dir="rtl"]) .sub {
    text-align: right;
  }
  /* a narrow row keeps what tells sessions apart: the host, not the user or the scheme */
  .detailed .item.leaf {
    container-type: inline-size;
  }
  @container (max-width: 17em) {
    .who {
      display: none;
    }
  }
  /* the view's menu: two named groups */
  .view [role="group"] {
    display: flex;
    flex-direction: column;
  }
  .view [role="group"] > span {
    padding: 3px 8px;
    padding-inline-start: calc(8px + var(--icon) + var(--gap));
    font-size: var(--t-s);
  }
  .view button:not(:has(:global(.icon))) {
    padding-inline-start: calc(8px + var(--icon) + var(--gap));
  }
  /* the selection menu's colour row, lined up with the items' text */
  .tints {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 3px 8px 5px;
    padding-inline-start: calc(8px + var(--icon) + var(--gap));
  }
  .tints .row {
    gap: var(--gap);
  }
  /* a menu's buttons are see-through rounded rows; these stay round swatches */
  .menu .tints .swatch {
    width: 18px;
    min-height: 0;
    padding: 0;
    border-radius: 50%;
  }
  .menu .tints .swatch:not(.auto) {
    background: var(--c);
  }
  .choices {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .ws {
    justify-content: flex-start;
  }
  .name {
    flex: 0 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* the end column: counts sit in the middle of it, as the dots below them do */
  .count {
    flex: none;
    margin-inline-start: auto;
    min-width: 13px;
    text-align: center;
    font-size: clamp(0px, var(--t-side), var(--t-s));
    color: var(--weak);
    font-variant-numeric: tabular-nums;
  }
  /* a guide line shows which folder the rows belong to */
  .indent {
    display: flex;
    flex-direction: column;
    /* under the middle of the folder's caret */
    margin-inline-start: calc(5px + 7px - 1px);
    padding-inline-start: 2px;
    border-inline-start: 1px solid color-mix(in srgb, var(--line) 60%, transparent);
  }
  .caret {
    display: inline-flex;
    transition: transform 0.12s;
    color: var(--weak);
  }
  .caret.down {
    transform: rotate(90deg);
  }
  /* closed folders point the way the text runs */
  :global([dir="rtl"]) .caret:not(.down) {
    transform: scaleX(-1);
  }
</style>
