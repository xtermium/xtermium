<script lang="ts">
  // A terminal, RDP or File transfer tab moved to a window of its own (App.svelte `detach`): just the tab, its
  // connection carried over. Right-click for its menu (Ctrl+right-click on a remote desktop, whose
  // right button is the desktop's, and on a File transfer tab, whose right button is its file menu's);
  // closing the window puts it back.
  import { invoke } from "@tauri-apps/api/core";
  import { emitTo, listen } from "@tauri-apps/api/event";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { bindings, chord, zoomed } from "./actions";
  import { backgroundOf } from "./backdrop";
  import { seeThrough, shape, type Boot, type Session, type Settings } from "./api";
  import { _, setLanguage } from "./i18n.svelte";
  import Containers from "./Containers.svelte";
  import FilesTab from "./FilesTab.svelte";
  import { forwardedSession, portCount } from "./forwards.svelte";
  import Ports from "./Ports.svelte";
  import Icon from "./Icon.svelte";
  import Keys from "./Keys.svelte";
  import { menu } from "./menu";
  import { app, lock, opened } from "./state.svelte";
  import LockScreen from "./LockScreen.svelte";
  import Modal from "./Modal.svelte";
  import Rdp from "./Rdp.svelte";
  import Terminal from "./Terminal.svelte";
  import TitleBar from "./TitleBar.svelte";

  /** Set by the backend before the page loads (src/main.rs `detach_tab`). */
  const tab = (window as unknown as { __DETACHED__: { id: number; title: string; zoom: number; session: Session } }).__DETACHED__;

  let ready = $state(false);
  let zoom = $state(tab.zoom);
  /** The window's name, in its title bar and on the taskbar: the terminal's title once it has one. */
  let title = $state(tab.title);
  $effect(() => void getCurrentWindow().setTitle(title).catch(() => {}));
  let view = $state<Terminal | Rdp | FilesTab | Containers>();
  const desktop = tab.session.kind.type === "rdp";
  /** A File transfer tab: two columns of files, no terminal. */
  const transfer = tab.session.kind.type === "files";
  /** A Containers place: its list, with no terminal. A shell it opens goes to the main window. */
  const place = tab.session.kind.type === "containers";
  /** The tab's number in a Terminal Co-op ring while you share it (its controls show here too). */
  const shared = $derived(app.coop.shared.includes(tab.id) ? tab.id : 0);
  /** A remote desktop's window says once how to reach the menu. */
  let hint = $state(desktop || transfer || place);
  if (desktop || transfer || place) setTimeout(() => (hint = false), 5000);
  let ctx = $state<{ x: number; y: number } | null>(null);
  /** An SSH tab's ports panel. Its icon is in the title bar, as there is no tab strip here. */
  let portsAt = $state<{ x: number; y: number } | null>(null);
  const ssh = tab.session.kind.type === "ssh";
  function togglePorts(button: HTMLElement) {
    const r = button.getBoundingClientRect();
    portsAt = portsAt ? null : { x: document.documentElement.dir === "rtl" ? r.right : r.left, y: r.bottom + 5 };
  }
  let systemDark = $state(matchMedia("(prefers-color-scheme: dark)").matches);
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", (e) => (systemDark = e.matches));

  (async () => {
    let b: Boot;
    for (;;) {
      b = await invoke<Boot>("boot");
      await setLanguage(b.settings.language);
      if (!b.sealed) break;
      // Moved here in the moment xtermium was sealed: the lock screen is all it shows until it's open.
      [app.settings, lock.locked, lock.sealed] = [b.settings, true, true];
      await opened();
    }
    app.settings = b.settings;
    // Whose background this window shows: the workspace in use when it opened.
    app.store.id = b.store.id;
    [lock.locked, lock.sealed] = [b.lock, false];
    ready = true;
  })();
  // Changed in the main window's Settings.
  listen<Settings>("settings", (e) => {
    if (e.payload.language !== app.settings?.language) setLanguage(e.payload.language);
    app.settings = e.payload;
  });
  $effect(() => {
    const s = app.settings;
    if (!s) return;
    document.documentElement.dataset.theme = s.theme === "Dark" || (s.theme === "System" && systemDark) ? "dark" : "light";
    seeThrough(s, backgroundOf(s, app.store.id).b);
    shape(s);
    getCurrentWebview().setZoom(s.ui_scale).catch(() => {});
  });

  /** Back into the main window, which then closes this one. */
  function reattach() {
    view?.release();
    emitTo("main", "reattach", { id: tab.id, zoom });
  }
  /** Ends the tab (the main window drops it and closes this window). A File transfer tab with
   *  transfers running asks first, here, where the person is. */
  const end = () => emitTo("main", "detached-close", tab.id);
  /** What ran when closing was asked: a transfer that ends meanwhile doesn't change the question. */
  let stopping = $state<{ n: number; over: string } | null>(null);
  async function close() {
    if (!transfer) return end();
    const [n, over] = await invoke<[number, string]>("files_working", { id: tab.id });
    if (n) stopping = { n, over };
    else end();
  }
  const paste = () =>
    desktop
      ? invoke("rdp_input", { id: tab.id, ev: { t: "paste" } })
      : invoke("term_key", { id: tab.id, key: { key: "v", ctrl: true, alt: false, shift: true, meta: false } });

  // Only the font zoom shortcuts act here; everything else is the terminal's.
  const keymap = $derived(bindings(app.settings?.shortcuts ?? {}));
  function keydown(e: KeyboardEvent) {
    if (desktop || transfer || place || lock.locked) return; // a remote desktop takes every key, and files have no font
    const id = keymap.get(chord(e));
    const by = { "font-bigger": 1, "font-smaller": -1, "font-reset": 0 }[id ?? ""];
    if (by === undefined) return;
    e.preventDefault();
    e.stopPropagation();
    zoom = zoomed(zoom, by);
  }

  // There is no status bar here: what one would say shows over the tab for a while.
  $effect(() => {
    if (!app.status) return;
    const timer = setTimeout(() => (app.status = ""), 8000);
    return () => clearTimeout(timer);
  });

  /** The right button opens the menu instead of reaching the terminal (no right-click paste here);
   *  on a remote desktop or a File transfer tab, Ctrl+right-click does, and the right button alone is
   *  the desktop's, or the file list's menu. */
  function pointer(e: PointerEvent) {
    if (e.button !== 2 || ((desktop || transfer || place) && !e.ctrlKey)) return;
    hint = false;
    e.preventDefault();
    e.stopPropagation();
    if (e.type === "pointerdown") ctx = { x: e.clientX, y: e.clientY };
  }
</script>

<svelte:window onkeydowncapture={keydown} onclick={() => (ctx = null)} />

{#if ready}
  <!-- (The list's menu opens on the contextmenu that follows a right button: the window's own menu has that one to itself.) -->
  <div class="detached" onpointerdowncapture={pointer} onpointerupcapture={pointer} oncontextmenucapture={(e) => (transfer || place) && e.ctrlKey && (e.preventDefault(), e.stopPropagation())} role="presentation">
    {#if place}
      <!-- A shell or logs tab opens in the main window, beside the place's other tabs. -->
      <Containers
        bind:this={view}
        session={tab.session}
        attach={tab.id}
        onid={() => {}}
        onfocus={() => {}}
        onopen={(s) => emitTo("main", "containers-open", s)}
        ondetails={(title, text) => emitTo("main", "containers-details", { title, text })}
        onpin={(session) => emitTo("main", "containers-pin", { session, workspace: app.store.id })}
      />
    {:else if transfer}
      <FilesTab bind:this={view} session={tab.session} attach={tab.id} active onid={() => {}} onfocus={() => {}} />
    {:else if desktop}
      <Rdp bind:this={view} session={tab.session} attach={tab.id} {shared} active onid={() => {}} onmeta={() => {}} onconnected={() => {}} onfocus={() => {}} onexit={close} onreconnect={() => emitTo("main", "detached-reconnect", tab.id)} />
    {:else}
      <Terminal
        bind:this={view}
        session={tab.session}
        attach={tab.id}
        {zoom}
        {shared}
        active
        visible
        onid={() => {}}
        onmeta={(m) => (title = m.title || tab.title)}
        onfocus={() => {}}
        onexit={close}
        onplace={tab.session.kind.type === "containers" && tab.session.kind.pin ? () => emitTo("main", "containers-place", tab.session) : undefined}
        onzoom={(scope, by) => (scope === "tab" ? (zoom = zoomed(zoom, by)) : emitTo("main", "font-step", by))}
      />
    {/if}
    {#if app.status}<div class="hint" role="status">{app.status}</div>
    {:else if hint}<div class="hint" role="status"><Keys bare text={transfer || place ? _("Ctrl+right-click for xtermium's menu: put back, close") : _("Ctrl+right-click for xtermium's menu: put back, paste, close")} /></div>{/if}
  </div>
  {#if ctx}
    <div class="menu" {@attach menu(() => (ctx = null), ctx.x, ctx.y)}>
      <button onclick={reattach}><Icon name="log-in" />{_("Put back in the main window")}</button>
      {#if !transfer && !place}<button onclick={paste}><Icon name="paste" />{_("Paste")}</button>{/if}
      <button onclick={close}><Icon name="x" />{_("Close tab")}</button>
    </div>
  {/if}
{/if}
{#if stopping}
  {@const s = stopping}
  <Modal title={_("Close {name}?", { name: title })} width={377} onclose={() => (stopping = null)}>
    <p>
      {s.over
        ? _("{name} is being written straight over a file that was already there. If it stops now, that file stays half written and its old contents are gone.", { name: s.over })
        : s.n === 1
          ? _("A transfer is still running. It stops if you go on.")
          : _("{n} transfers are running or waiting. They stop if you go on.", { n: s.n })}
    </p>
    <div class="row">
      <!-- Enter lets it be when that can't be undone (a file written over); else it does the obvious thing, as Close tab does. -->
      <button class="primary danger" {@attach (el) => void (!s.over && el.focus())} onclick={end}>{s.over ? _("Stop anyway") : _("Close tab")}</button>
      <button {@attach (el) => void (s.over && el.focus())} onclick={() => (stopping = null)}>{s.over ? _("Let it finish") : _("Cancel")}</button>
    </div>
  </Modal>
{/if}
{#snippet ports()}
  {@const n = portCount(tab.id)}
  {@const label = n ? _("Ports on {name}: {n} open", { name: title, n }) : _("Ports on {name}", { name: title })}
  <button class="flat icon-only ports-button" title={label} aria-label={label} aria-haspopup="dialog" aria-expanded={!!portsAt} onclick={(e) => togglePorts(e.currentTarget)}
    ><Icon name="transfer-alt" size={15} />{#if n}<span>{n}</span>{/if}</button
  >
{/snippet}
<TitleBar title={lock.locked ? "" : title} start={ssh && !lock.locked ? ports : undefined} />
{#if portsAt && !lock.locked}
  <!-- A website tab, or the browser, opens from the main window. -->
  <Ports tab={tab.id} name={title} x={portsAt.x} y={portsAt.y} onclose={() => (portsAt = null)} onopen={(url) => ((portsAt = null), emitTo("main", "containers-open", forwardedSession(url)))} />
{/if}
<LockScreen />

<style>
  .ports-button {
    gap: 2px;
    min-height: var(--row);
    padding: 2px;
    font-size: var(--t-s);
  }
  .detached {
    position: fixed;
    inset: var(--titlebar) 0 0;
    background: rgba(var(--panel-rgb), var(--solid));
  }
  .hint {
    position: absolute;
    top: 8px;
    left: 50%;
    translate: -50% 0;
    padding: 5px 8px;
    border: 1px solid var(--float-line);
    border-radius: var(--r-menu);
    background: rgba(var(--panel-rgb), var(--float-alpha));
    box-shadow: var(--shadow-float);
    font-size: var(--t-s);
    pointer-events: none;
  }
</style>
