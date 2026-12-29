<script lang="ts">
  // Command palette: actions, saved sessions, open tabs and tunnels, fuzzy-searched. An address
  // ("me@host:2222", "rdp 192.0.2.19") offers to connect to it directly. One of the filters above
  // the list (Sessions, Snippets, Tunnels…) narrows the search to its own items. A tunnel's and a
  // snippet's row has buttons of its own at its end: start or stop, and edit.
  import { flushSync, onDestroy, tick, untrack } from "svelte";
  import { _ } from "./i18n.svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { ACTIONS, addressLabel, OS, type Filter, find, isWheel, keysOf, passwordIn, quickConnect, shown as keysShown } from "./actions";
  import { addressSession, host, KIND_COLOR, KIND_ICON, type SavedLayout, type Session, type Snippet, type TunnelStats } from "./api";
  import Icon from "./Icon.svelte";
  import { portal } from "./menu";
  import { openProfile, profiles } from "./profiles.svelte";
  import SessionIcon from "./SessionIcon.svelte";
  import { app, failed, inside, lookOf, workspaceOp } from "./state.svelte";

  let {
    tabs,
    onaction,
    onsnippet,
    onlayout,
    ontunneledit,
    onsnippetedit,
    onopen,
    onshow,
    onclose,
    start = null,
  }: {
    tabs: { key: number; title: string; session: Session }[];
    onaction: (id: string) => void;
    onsnippet: (s: Snippet) => void;
    onlayout: (l: SavedLayout) => void;
    /** Opens the tunnel's, or the snippet's, form, by its place in the store. */
    ontunneledit: (i: number) => void;
    onsnippetedit: (i: number) => void;
    onopen: (s: Session) => void;
    onshow: (key: number) => void;
    onclose: () => void;
    /** The filter picked as it opens (Sessions, to find one). */
    start?: Filter | null;
  } = $props();

  /** `in`: the filters that keep the item; an action is in none, so only the unfiltered list has it. */
  type Item = { label: string; hint: string; tags?: string; icon: string; color: string; keys?: string; in?: Filter[]; run: () => void; acts?: Act[] };
  /** A button at a row's end. `stay`: the palette stays open and shows what came of it. */
  type Act = { label: string; icon: string; off?: string; stay?: boolean; run: () => void };

  /** What had the keyboard before the palette took it. */
  const had = document.activeElement as HTMLElement | null;
  /** Closes, and gives the keyboard back there before anything runs: a dialog opened next takes it
   *  from there and returns it on closing. The palette leaves the page first, or a terminal would
   *  hand the keyboard back to it. */
  export function leave() {
    onclose();
    flushSync();
    if (had?.isConnected) had.focus();
  }

  let query = $state("");
  let sel = $state(0);
  let filter = $state<Filter | null>(untrack(() => start));
  const FILTERS: [Filter, string][] = [
    ["sessions", _("Sessions")],
    ["snippets", _("Snippets")],
    ["tunnels", _("Tunnels")],
    ["workspaces", _("Workspaces")],
    ["hosts", _("Hosts")],
  ];
  let list: HTMLDivElement;
  let live = $state<Record<string, TunnelStats>>({});
  const poll = () => invoke<Record<string, TunnelStats>>("tunnel_stats").then((s) => (live = s));
  poll();
  // A tunnel started here, or one that drops, shows as it is while the palette is open.
  const timer = setInterval(() => app.store.tunnel.length && poll(), 1000);
  onDestroy(() => clearInterval(timer));

  const tunnel = (name: string, on: boolean) =>
    invoke(on ? "tunnel_stop" : "tunnel_start", { name }).then(poll, (e) => (app.status = String(e)));

  const items = $derived.by((): Item[] => {
    const shortcuts = app.settings?.shortcuts ?? {};
    return [
      ...tabs.map((t) => ({ label: t.title, hint: _("Open tab"), ...lookOf(t.session), in: ["sessions"] as Filter[], run: () => onshow(t.key) })),
      // the sessions before the actions: the keyboard's front door is reached for a machine first
      ...app.store.session.map((s) => ({
        label: s.folder ? `${s.folder}/${s.name}` : s.name,
        hint: host(s.kind),
        // a folder's tags find every session in it and below
        tags: app.store.folder.filter((f) => f.tags.length && inside(s.folder, f.path)).flatMap((f) => f.tags).join(" "),
        ...lookOf(s),
        // a session that reaches a machine on the network is a host too, found by its address
        in: ("host" in s.kind ? ["sessions", "hosts"] : ["sessions"]) as Filter[],
        run: () => onopen(s),
      })),
      // every action but opening the palette, which is open, and the ones only the mouse wheel runs
      ...ACTIONS.filter((a) => a.id !== "palette" && !isWheel(a.id)).map((a) => ({ label: _(a.label), hint: "", icon: "play", color: "var(--weak)", keys: keysShown(keysOf(a.id, shortcuts)), run: () => onaction(a.id) })),
      // every workspace but the one in use, the default one ("") included
      ...app.workspaceList
        .filter((w) => w.id !== app.store.id)
        .map((w) => ({ label: _("Switch to workspace: {name}", { name: w.name || _("Default") }), hint: _("Workspace"), icon: "cluster", color: w.color || "var(--weak)", in: ["workspaces"] as Filter[], run: () => workspaceOp({ op: "switch", name: w.name }).catch(failed) })),
      ...profiles.list
        .filter((p) => p.id !== profiles.current && !p.missing)
        .map((p) => ({ label: _("Switch to profile: {name}", { name: p.name }), hint: _("Profile"), icon: "identity", color: p.color || "var(--weak)", run: () => void openProfile(p.id) })),
      ...app.store.layout.map((l) => ({ label: _("Open layout: {name}", { name: l.name }), hint: l.pane.map((s) => s.name).join(", "), icon: "grid-alt", color: "var(--weak)", run: () => onlayout(l) })),
      ...app.store.snippet.map((s, i) => ({
        label: _("Run snippet: {name}", { name: s.name }),
        hint: s.text.split("\n")[0],
        icon: "play",
        color: "var(--weak)",
        in: ["snippets"] as Filter[],
        run: () => onsnippet(s),
        acts: [
          { label: _("Run"), icon: "play", run: () => onsnippet(s) },
          { label: _("Edit"), icon: "edit", run: () => onsnippetedit(i) },
        ],
      })),
      ...app.store.tunnel.map((t, i) => {
        const on = !!live[t.name]?.live;
        const toggle = () => tunnel(t.name, on);
        return {
          label: on ? _("Stop tunnel {name}", { name: t.name }) : _("Start tunnel {name}", { name: t.name }),
          hint: on ? live[t.name].status : `${_(t.kind)} :${t.listen_port}`,
          tags: `${t.listen_port} ${t.dest_host} ${t.ssh.host}`,
          icon: "transfer-alt",
          color: on ? "var(--back)" : "var(--weak)",
          in: ["tunnels"] as Filter[],
          run: toggle,
          acts: [
            on ? { label: _("Stop"), icon: "stop", stay: true, run: toggle } : { label: _("Start"), icon: "play", stay: true, run: toggle },
            { label: _("Edit"), icon: "edit", off: on ? _("Stop the tunnel to edit it") : "", run: () => ontunneledit(i) },
          ],
        };
      }),
    ];
  });

  const q = $derived(query.trim());
  // A typed address is a host to connect to, so the Sessions and Snippets filters leave it out.
  const addr = $derived(quickConnect(q));
  /** How many items each filter holds for the query, on its card. */
  const counts = $derived(Object.fromEntries(FILTERS.map(([f]) => [f, find(items, q, f).length + (f === "hosts" && addr ? 1 : 0)])));

  const shown = $derived.by((): Item[] => {
    const found = find(items, q, filter);
    // A File transfer address with a password in it connects nowhere, and says why without repeating what was typed.
    if (!addr && passwordIn(q) && (!filter || filter === "hosts")) return [{ label: _("Leave the password out of the address"), hint: _("xtermium asks for it when it connects"), icon: "lock-alt", color: "var(--weak)", run: () => {} }];
    if (!addr || (filter && filter !== "hosts")) return found.slice(0, 60);
    const connect = () => onopen(addressSession(addr));
    // sftp, ftp and s3 open a File transfer tab, which people know by that name and its icon.
    const kind = addr.type === "sftp" || addr.type === "ftp" || addr.type === "s3" ? "files" : addr.type;
    return [{ label: _("Connect to {address}", { address: addressLabel(addr) }), hint: kind === "files" ? _("File transfer") : addr.type.toUpperCase(), icon: KIND_ICON[kind], color: KIND_COLOR[kind], run: connect }, ...found.slice(0, 59)];
  });

  function pick(it: Item | undefined) {
    if (!it) return;
    leave();
    it.run();
  }

  /** A row's own button: what it opens takes the palette's place, unless it stays. */
  function act(a: Act) {
    if (a.off) return;
    if (!a.stay) leave();
    a.run();
  }

  /** Picks a filter, or none when it is the one picked; the list starts again from its top. */
  function choose(f: Filter | null) {
    filter = f === filter ? null : f;
    sel = 0;
  }

  function keydown(e: KeyboardEvent) {
    if (e.key === "Tab") {
      // Tab and Shift+Tab step through the filters (and none) without leaving the field, so
      // Enter still runs the first hit.
      e.preventDefault();
      const order = [null, ...FILTERS.map(([f]) => f)];
      choose(order[(order.indexOf(filter) + (e.shiftKey ? order.length - 1 : 1)) % order.length]);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      sel = Math.max(0, Math.min(shown.length - 1, sel + (e.key === "ArrowDown" ? 1 : -1)));
      requestAnimationFrame(() => list.querySelector(".current")?.scrollIntoView({ block: "nearest" }));
    } else if (e.key === "Enter") {
      // The keyboard goes back to the terminal before this key's keypress: without this, an Enter
      // would follow a snippet that isn't meant to run (or any command typed there).
      e.preventDefault();
      // With Ctrl (Cmd), the row's last button: Edit.
      const last = shown[sel]?.acts?.at(-1);
      if ((e.ctrlKey || e.metaKey) && last) act(last);
      else pick(shown[sel]);
    } else if (e.key === "Escape") {
      // This one key closes the palette alone, not the dialog it was opened over too.
      e.stopPropagation();
      onclose();
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="backdrop" {@attach portal} onclick={onclose}>
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="palette" role="dialog" aria-label={_("Command palette")} tabindex="-1" onclick={(e) => e.stopPropagation()}>
    <label class="query">
      <Icon name="search" size={16} />
      <!-- Focused outright: Svelte's autofocus leaves focus alone while the terminal has it. A moment
           later, once the palette is at the page's end (`portal`): a dialog under it takes the keyboard back till then. -->
      <input bind:value={query} oninput={() => (sel = 0)} onkeydown={keydown} {@attach (el) => void tick().then(() => el.focus())} placeholder={_("Type a command, a session, or user@host to connect")} />
    </label>
    <div class="filters" role="group" aria-label={_("Filters")}>
      {#each FILTERS as [f, name] (f)}
        <!-- Out of the Tab order, and a click doesn't take focus: Tab in the field steps through these, and the field keeps the keyboard. -->
        <button
          class="filter"
          class:on={filter === f}
          aria-pressed={filter === f}
          tabindex="-1"
          data-keys
          title={_("Search only these; pick again for everything. Tab and Shift+Tab step through the filters.")}
          onmousedown={(e) => e.preventDefault()}
          onclick={() => choose(f)}
        >
          {name}<span class="count">{counts[f]}</span>
        </button>
      {/each}
    </div>
    <div class="list" bind:this={list}>
      {#each shown as it, i (i)}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div class="item" class:current={i === sel} onpointermove={() => (sel = i)}>
          <button class="flat pick" onclick={() => pick(it)}>
            <SessionIcon icon={it.icon} color={it.color} />
            <span class="label">{it.label}</span>
            {#if it.hint}<span class="hint">{it.hint}</span>{/if}
            {#if it.keys}<kbd>{it.keys}</kbd>{/if}
          </button>
          <!-- The field keeps the keyboard: a press here doesn't take it. -->
          {#each it.acts ?? [] as a, n (n)}
            <button
              class="flat icon-only"
              tabindex="-1"
              disabled={!!a.off}
              title={a.off || (n === it.acts!.length - 1 ? `${a.label} (${OS === "macos" ? "⌘↩" : "Ctrl+Enter"})` : a.label)}
              aria-label="{a.label}: {it.label}"
              onmousedown={(e) => e.preventDefault()}
              onclick={() => act(a)}><Icon name={a.icon} /></button
            >
          {/each}
        </div>
      {:else}
        <p class="weak none">{_("Nothing matches.")}</p>
      {/each}
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: var(--titlebar) 0 0;
    z-index: 30;
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 12vh;
    background: var(--scrim-soft);
    animation: fade-in var(--move) var(--ease-out);
  }
  .palette {
    width: min(610px, calc(100vw - 2 * 21px));
    max-height: calc(100vh / var(--phi));
    display: flex;
    flex-direction: column;
    background: rgba(var(--panel-rgb), var(--float-alpha));
    border: 1px solid var(--float-line);
    border-radius: var(--r-menu);
    box-shadow: var(--shadow-menu);
    overflow: hidden;
    /* it hangs from the top, so it drops into place */
    --from: -5px;
    animation: float-in var(--move) var(--ease-out);
  }
  .query {
    position: relative;
    display: flex;
    align-items: center;
    padding: 5px;
    color: var(--weak);
  }
  .query :global(.icon) {
    position: absolute;
    inset-inline-start: 13px;
    pointer-events: none;
  }
  .query input {
    flex: 1;
    padding-inline-start: calc(8px + var(--icon-s) + var(--gap));
  }
  .filters {
    display: flex;
    gap: var(--gap);
    padding: 0 5px 5px;
  }
  .filter {
    flex: 1;
    justify-content: space-between;
  }
  .count {
    font-size: var(--t-s);
    color: var(--weak);
  }
  .filter.on .count {
    color: inherit;
  }
  .list {
    overflow: auto;
    display: flex;
    flex-direction: column;
    padding: 0 5px 5px;
  }
  .item {
    display: flex;
    align-items: center;
    min-height: var(--control);
    border-radius: var(--r-control);
  }
  .pick {
    flex: 1;
    min-width: 0;
    justify-content: flex-start;
    gap: 8px;
    min-height: var(--control);
    padding: 3px 8px;
    text-align: start;
    border: 0;
    background: none;
    color: inherit;
  }
  /* the keyboard's row is current, as in the session rack and Settings: lifted, amber at its edge */
  .item.current {
    color: var(--fg);
    background: var(--raised);
    box-shadow: inset 2px 0 0 var(--gold);
  }
  :global([dir="rtl"]) .item.current {
    box-shadow: inset -2px 0 0 var(--gold);
  }
  .label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hint {
    flex-shrink: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--t-s);
    color: var(--weak);
  }
  kbd {
    margin-inline-start: auto;
    flex: none;
  }
  .none {
    margin: 8px 13px;
  }
</style>
