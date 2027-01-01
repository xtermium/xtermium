<script lang="ts">
  // The window's title bar, drawn by xtermium so it looks the same on every system (src/main.rs
  // `own_bar` takes the system's away): the mark, in the centre what the window is about (the
  // main window's focused tab, a detached window's name), room to drag the window by (Tauri's
  // `data-tauri-drag-region`: a double click maximizes), and the three window buttons.
  // macOS keeps its own three buttons, laid over the bar's left end, as it does in VS Code.
  // Everything else starts under the bar (`--titlebar` in app.css), dialogs and the lock included,
  // so the window can always be moved, minimized and closed.
  import type { Snippet } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { OS } from "./actions";
  import Backdrop from "./Backdrop.svelte";
  import { _ } from "./i18n.svelte";
  import Logo from "./Logo.svelte";
  import { menu } from "./menu";
  import { lock } from "./state.svelte";

  /** `title`: the window's name, shown in the centre unless `children` draw the centre themselves.
   *  `start`: buttons after the mark (the main window's tunnels and saved layouts).
   *  `end`: buttons before the window's own (the main window's layouts).
   *  `newWindow`: opens another window, from a window with tabs: its menu then offers it. */
  let { title = "", children, start, end, newWindow }: { title?: string; children?: Snippet; start?: Snippet; end?: Snippet; newWindow?: () => void } = $props();

  const w = getCurrentWindow();
  let max = $state(false);
  /** Another window has the keyboard: the bar steps back, as a system's own does. */
  let away = $state(false);
  const look = async () => (max = await w.isMaximized());
  look();
  w.onResized(look);
  // A window can open without the keyboard (started from another program), so it is asked first.
  w.isFocused().then((f) => (away = !f));
  w.onFocusChanged((e) => (away = !e.payload));

  /** The window's edges and corners, by the names Tauri has for them. */
  const EDGES = ["North", "South", "East", "West", "NorthEast", "NorthWest", "SouthEast", "SouthWest"] as const;

  /** A window button keeps the keyboard where it was (in the terminal). */
  const keep = (e: MouseEvent) => e.preventDefault();

  /** The window's menu a right click on the bar's free space, or the mark, opens: on Windows the
   *  system's own (main.rs `window_menu`: Restore, Move, Size, Minimize, Maximize, New window, Lock, Close), on
   *  Linux one drawn here at this point; macOS has none. A click on a tool or the field is theirs. */
  let winMenu = $state<{ x: number; y: number } | null>(null);
  function context(e: MouseEvent) {
    if (OS === "macos" || (e.target as Element).closest("button, input, .field")) return;
    e.preventDefault();
    if (OS === "windows")
      invoke<boolean>("window_menu", { newWindow: newWindow ? _("New window") : null, lock: _("Lock") })
        .then((picked) => picked && newWindow?.())
        .catch(() => {});
    else winMenu = { x: e.clientX, y: e.clientY };
  }
</script>

<svelte:window onclick={() => (winMenu = null)} />

<!-- The window's background (Settings › Appearance) lies under the bar and all below it; here,
     as every window has this bar. -->
<Backdrop />
<!-- svelte-ignore a11y_no_static_element_interactions -->
<header class="titlebar" class:mac={OS === "macos"} class:away data-tauri-drag-region="deep" oncontextmenu={context}>
  <div class="start">
    {#if OS !== "macos"}<div class="mark"><Logo mark /></div>{/if}
    {#if start}{@render start()}{/if}
  </div>
  <div class="centre">
    {#if children}{@render children()}{:else if title}<span class="name">{title}</span>{/if}
  </div>
  <div class="end">
    {#if end}<div class="extra">{@render end()}</div>{/if}
    {#if OS !== "macos"}
      <button tabindex="-1" title={_("Minimize")} aria-label={_("Minimize")} onmousedown={keep} onclick={() => w.minimize()}>
        <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M0 5.5h10" /></svg>
      </button>
      <button tabindex="-1" title={max ? _("Restore down") : _("Maximize")} aria-label={max ? _("Restore down") : _("Maximize")} onmousedown={keep} onclick={() => w.toggleMaximize()}>
        <svg viewBox="0 0 10 10" aria-hidden="true"><path d={max ? "M2.5 2.5v-2h7v7h-2M.5 2.5h7v7h-7z" : "M.5 .5h9v9h-9z"} /></svg>
      </button>
      <button class="close" tabindex="-1" title={_("Close")} aria-label={_("Close")} onmousedown={keep} onclick={() => w.close()}>
        <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M0 0l10 10M10 0L0 10" /></svg>
      </button>
    {/if}
  </div>
</header>
{#if OS === "linux" && !max}
  <!-- Without the system's frame nothing else resizes the window: the page takes every press before GTK sees it. -->
  {#each EDGES as edge (edge)}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="edge {edge}" onmousedown={(e) => e.button === 0 && (e.preventDefault(), w.startResizeDragging(edge))}></div>
  {/each}
{/if}
{#if winMenu}
  <div class="menu" aria-label={_("Window")} {@attach menu(() => (winMenu = null), winMenu.x, winMenu.y)}>
    <button onclick={() => w.minimize()}>{_("Minimize")}</button>
    <button onclick={() => w.toggleMaximize()}>{max ? _("Restore down") : _("Maximize")}</button>
    {#if newWindow}<button class="sep" onclick={newWindow}>{_("New window")}</button>{/if}
    {#if !lock.locked}<button class:sep={!newWindow} onclick={() => invoke("lock_menu")}>{_("Lock")}</button>{/if}
    <button class:sep={!newWindow && lock.locked} onclick={() => w.close()}>{_("Close")}</button>
  </div>
{/if}

<style>
  /* On the window's ground, with no panel of its own: the panels float under it. Three parts,
     the middle one centred on the window whatever stands at the ends. */
  .titlebar {
    position: fixed;
    top: 0;
    inset-inline: 0;
    height: var(--titlebar);
    display: grid;
    grid-template-columns: 1fr minmax(0, auto) 1fr;
    align-items: center;
    color: var(--bar-ink);
  }
  /* The mark, the panels' gap (`--rim`) in from the window's edge, over the activity bar below (which holds
     the main window's tools). */
  .start {
    display: flex;
    align-items: center;
    gap: 3px;
    padding-inline-start: var(--rim);
  }
  /* macOS's own buttons sit on the left, whichever way the text runs. */
  .mac .start {
    padding-left: calc(55px + 21px);
  }
  /* An even size in an even bar: its edges land on whole pixels. Its centre is over the activity
     bar's buttons (App.svelte `.activity`). */
  .mark {
    width: var(--control);
    margin-inline-end: 8px;
  }
  /* Over everything, the lock and the dialogs too, but no wider than the room round the panels. The corners come
     last, over the sides' ends. */
  .edge {
    --grip: min(5px, var(--rim));
    position: fixed;
    z-index: 10001;
    inset: 0;
  }
  .North,
  .South {
    height: var(--grip);
    cursor: ns-resize;
  }
  .East,
  .West {
    width: var(--grip);
    cursor: ew-resize;
  }
  .South {
    top: auto;
  }
  .East {
    left: auto;
  }
  .NorthEast,
  .NorthWest,
  .SouthEast,
  .SouthWest {
    width: 8px;
    height: 8px;
  }
  .NorthEast,
  .SouthWest {
    cursor: nesw-resize;
  }
  .NorthWest,
  .SouthEast {
    cursor: nwse-resize;
  }
  .NorthEast,
  .SouthEast {
    left: auto;
  }
  .SouthEast,
  .SouthWest {
    top: auto;
  }
  .centre {
    min-width: 0;
    display: flex;
    justify-content: center;
    padding: 0 13px;
  }
  @media (max-width: 754px) {
    .centre {
      padding: 0 5px;
    }
  }
  /* The same line the centre's button sets in the main window (App.svelte `.where`). */
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--fg);
    font-weight: 500;
  }
  .end {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    height: 100%;
  }
  .extra {
    display: flex;
    align-items: center;
    padding-inline-end: 8px;
  }
  /* Windows' own caption buttons: 46px wide, square, the glyphs hairlines. */
  .end > button {
    width: 46px;
    height: 100%;
    min-height: 0;
    display: grid;
    place-items: center;
    padding: 0;
    border: 0;
    border-radius: 0;
    background: none;
    color: inherit;
  }
  .end > button:hover {
    background: var(--hover);
    color: var(--fg);
  }
  .end > button:active {
    background: var(--raised);
  }
  .end .close:hover {
    background: var(--error);
    color: var(--error-ink);
  }
  .end .close:active {
    background: color-mix(in srgb, var(--error) 86%, black);
  }
  svg {
    width: 10px;
    height: 10px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1;
  }
  .start,
  .centre,
  .extra,
  svg {
    transition: opacity var(--move);
  }
  .away :is(.start, .centre, .extra, .end > button:not(:hover) svg) {
    opacity: var(--dim);
  }
</style>
