<script lang="ts">
  // A tab at a glance, under its pane: where it's connected, for how long, and for SSH the server's
  // CPU, memory and disk (src/stats.rs), the cipher and the round trip (pinged every few seconds by
  // the backend). Terminals also show their size.
  import { _ } from "./i18n.svelte";
  import { onDestroy, untrack } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { host, human, isDesktop, type Session } from "./api";
  import SessionIcon from "./SessionIcon.svelte";
  import type { Snippet } from "svelte";
  import { app, folderTags, lookOf } from "./state.svelte";

  /** The server's numbers (src/stats.rs): sizes in bytes; `mem` and `swap` are used and total, `disk` percent, total and free. */
  type Stats = {
    cpu: number | null;
    cores: number;
    load: [number, number, number] | null;
    mem: [number, number] | null;
    swap: [number, number] | null;
    disk: [number, number, number] | null;
    cpu_history: number[];
    mem_history: number[];
  };
  type Link = { cipher: string; kex: string; host_key: string; compression: boolean; rtt_ms: number | null; stats: Stats | null };
  /** `waiting`: a desktop not showing its picture yet. */
  type Info = { since: number; alive: boolean; cols: number; rows: number; link: Link | null; waiting?: boolean };

  let {
    tab,
    broadcast,
    visible = true,
  }: {
    tab: { id: number; session: Session; alive: boolean; connected?: boolean } | undefined;
    /** Broadcast types into this tab. */
    broadcast: boolean;
    /** Shown in a pane: hidden tabs don't poll. */
    visible?: boolean;
  } = $props();

  let info = $state<Info | null>(null);
  let now = $state(Date.now());
  /** When a desktop tab's picture first showed, as its "connected since". */
  const opened = new Map<number, number>();

  /** What to show of the server: Settings › General. */
  const show = $derived(app.settings?.server_stats ?? "off");
  const stats = $derived(info?.alive && show !== "off" ? (info.link?.stats ?? null) : null);

  /** Used and total memory in the total's unit, one decimal for what is used. */
  function memory([used, total]: [number, number]) {
    const [unit, name] = total >= 2 ** 30 ? [2 ** 30, "GB"] : [2 ** 20, "MB"];
    const all = total / unit;
    return { used: (used / unit).toFixed(1), total: all.toFixed(all < 10 ? 1 : 0), unit: name };
  }
  const percent = ([used, total]: [number, number]) => Math.round((used * 100) / total);

  const cpuTip = (s: Stats) =>
    [
      s.cpu === null ? _("Measuring…") : _("CPU in use: {p}%", { p: s.cpu }),
      s.cores ? _("{n} cores", { n: s.cores }) : "",
      s.load ? _("Load average: {a}, {b}, {c} (1, 5 and 15 minutes)", { a: s.load[0].toFixed(2), b: s.load[1].toFixed(2), c: s.load[2].toFixed(2) }) : "",
    ].filter(Boolean).join("\n");
  const memTip = (s: Stats, mem: [number, number]) =>
    [
      _("Memory in use: {used} of {total} ({p}%)", { used: human(mem[0]), total: human(mem[1]), p: percent(mem) }),
      s.swap ? _("Swap in use: {used} of {total}", { used: human(s.swap[0]), total: human(s.swap[1]) }) : "",
    ].filter(Boolean).join("\n");

  /** The graph's points, the newest at the right end. */
  const points = (history: number[]) => history.map((v, i) => `${40 - history.length + i},${100 - v}`).join(" ");

  async function poll() {
    const t = tab;
    if (!visible) return;
    now = Date.now();
    if (!t?.id) return void (info = null);
    if (isDesktop(t.session.kind)) {
      if (!t.connected) opened.delete(t.id);
      else if (!opened.has(t.id)) opened.set(t.id, Math.floor(Date.now() / 1000));
      info = { since: opened.get(t.id) ?? 0, alive: t.alive, cols: 0, rows: 0, link: null, waiting: !t.connected };
    // Asking with `stats` is also what keeps the server's numbers coming: a bar that stops asking
    // (hidden, turned off) has them stopped for it.
    } else info = await invoke<Info | null>("tab_info", { id: t.id, stats: show === "off" ? null : app.settings?.server_stats_secs }).catch(() => null);
  }
  $effect(() => {
    void tab?.id;
    void tab?.alive;
    void tab?.connected;
    void visible;
    void show;
    void app.settings?.server_stats_secs;
    untrack(poll);
  });
  const timer = setInterval(poll, 1000);
  onDestroy(() => clearInterval(timer));

  /** 42 s, 5 min, 1 h 05 min, 2 d 3 h. */
  function age(secs: number): string {
    const s = Math.max(0, Math.floor(secs));
    if (s < 60) return _("{s} s", { s });
    const m = Math.floor(s / 60);
    if (m < 60) return _("{m} min", { m });
    const h = Math.floor(m / 60);
    if (h < 24) return _("{h} h {m} min", { h, m: String(m % 60).padStart(2, "0") });
    return _("{d} d {h} h", { d: Math.floor(h / 24), h: h % 24 });
  }

  const look = $derived(tab ? lookOf(tab.session) : null);
  /** Where the session lives: its folder and the folder's tags, so a production box says so under its pane. */
  const tags = $derived(tab ? folderTags(tab.session.folder) : []);
  const connecting = $derived(!!info?.alive && (!!info.waiting || (!!info.link && !info.link.cipher)));
</script>

<!-- One of the server's numbers: its name, a graph, the number. Over 85% it is amber, over 95% red. -->
{#snippet meter(name: string, label: string, pct: number | null, tip: string, history: number[] | null, value: Snippet)}
  <span class="item use" class:high={(pct ?? 0) > 85} class:full={(pct ?? 0) > 95} title={tip} role="meter" aria-label={name} aria-valuemin="0" aria-valuemax="100" aria-valuenow={pct ?? 0} aria-valuetext={tip}>
    <span aria-hidden="true">{label}</span>
    {#if show !== "text"}
      {#if history}
        <svg class="spark" viewBox="0 -8 39 116" preserveAspectRatio="none" aria-hidden="true">
          {#if history.length > 1}
            <polygon points="{40 - history.length},100 {points(history)} 39,100" />
            <polyline points={points(history)} />
          {/if}
          <line x1="0" y1="100" x2="39" y2="100" />
        </svg>
      {:else}
        <svg class="gauge" viewBox="0 0 100 10" preserveAspectRatio="none" aria-hidden="true">
          <rect class="track" width="100" height="10" />
          <rect width={pct ?? 0} height="10" />
        </svg>
      {/if}
    {/if}
    {#if show !== "graphs"}<bdi dir="ltr" aria-hidden="true">{@render value()}</bdi>{/if}
  </span>
{/snippet}

<footer class="bar row">
  {#if tab && look}
    <!-- What doesn't fit wraps out of sight, whole, from the end: a narrow pane shows less, never half a word. -->
    <div class="facts" class:usage={!!stats}>
    <span class="item" title={tab.session.name}><SessionIcon icon={look.icon} color={look.color} size={14} /><span class="host">{host(tab.session.kind) || tab.session.name}</span></span>
    {#if tab.session.folder}
      <span class="item folder" class:bare={!tags.length} title={_("Folder")}><span class="name">{tab.session.folder}</span>{#each tags as t (t)}<span class="tag">{t}</span>{/each}</span>
    {/if}
    {#if info}
      <span class="item later">
        <span class="dot" class:up={info.alive && !connecting} class:wait={connecting} class:down={!info.alive}></span>
        {#if !info.alive}{_("stopped")}{:else if connecting}{_("connecting…")}{:else}{_("up {time}", { time: age(now / 1000 - info.since) })}{/if}
      </span>
      {#if stats}
        {#snippet cpuValue()}<span class="num" data-widest="100%"><span>{stats!.cpu === null ? "…" : `${stats!.cpu}%`}</span></span>{/snippet}
        {@render meter(_("CPU"), "CPU", stats.cpu, cpuTip(stats), stats.cpu_history, cpuValue)}
        {#if stats.mem}
          {@const m = memory(stats.mem)}
          {#snippet memValue()}<span class="long"><span class="num" data-widest="{Number(m.total).toFixed(1)} / {m.total} {m.unit}"><span>{m.used} / {m.total} {m.unit}</span></span></span><span class="short"><span class="num" data-widest="100%"><span>{percent(stats!.mem!)}%</span></span></span>{/snippet}
          {@render meter(_("Memory"), "RAM", percent(stats.mem), memTip(stats, stats.mem), stats.mem_history, memValue)}
        {/if}
        {#if stats.disk}
          {@const [full, total, free] = stats.disk}
          {#snippet diskValue()}<span class="num" data-widest="100%"><span>{full}%</span></span>{/snippet}
          {@render meter(_("Disk /"), _("Disk"), full, _("Disk /: {p}% full, {free} free of {total}", { p: full, free: human(free), total: human(total) }), null, diskValue)}
        {/if}
      {/if}
      {#if info.link?.cipher && info.alive}
        <span class="item later" title={_("Key exchange {kex}, host key {key}", { kex: info.link.kex, key: info.link.host_key })}>{info.link.cipher}{info.link.compression ? " + zlib" : ""}</span>
        {#if info.link.rtt_ms !== null}
          <span class="item later" class:slow={info.link.rtt_ms > 200} title={_("Round trip of the last ping")}>{info.link.rtt_ms ? `${info.link.rtt_ms} ms` : "<1 ms"}</span>
        {/if}
      {/if}
    {/if}
    </div>
    {#if broadcast}<span class="item broadcast">{_("broadcast")}</span>{/if}
    {#if info && info.cols}<span class="item size" title={_("Columns × rows")}>{info.cols} × {info.rows}</span>{/if}
  {:else}
    <span class="item weak">{_("No tab")}</span>
  {/if}
</footer>

<style>
  .bar {
    position: relative;
    container-type: inline-size;
    flex: none;
    height: var(--row);
    gap: 13px;
    padding: 0 8px;
    font-size: var(--t-s);
    color: var(--weak);
    border-top: 1px solid var(--line);
    background: rgba(var(--panel-rgb), var(--chrome-alpha));
    white-space: nowrap;
    overflow: hidden;
  }
  .facts {
    flex: 1;
    min-width: 0;
    height: 100%;
    display: flex;
    flex-wrap: wrap;
    column-gap: 13px;
    overflow: hidden;
  }
  .facts .item {
    height: 100%;
    max-width: 100%;
  }
  /* a website's long address gives way to the folder and its tags */
  .facts .item:has(+ .folder) {
    max-width: max(50%, calc(100% - 200px));
    min-width: 0;
  }
  .host {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .item {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: var(--gap);
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--weak);
  }
  .dot.up {
    background: var(--ok);
  }
  .dot.wait {
    background: var(--warn);
  }
  .dot.down {
    background: var(--error);
  }
  .slow,
  .use.high {
    color: var(--warn);
  }
  .use.full {
    color: var(--error);
  }
  /* numbers keep their room as they change, so the row holds still */
  .use bdi {
    font-variant-numeric: tabular-nums;
  }
  /* as wide as the widest it can say, and it starts beside its own name */
  .num {
    display: inline-grid;
  }
  .num > span,
  .num::after {
    grid-area: 1 / 1;
  }
  .num::after {
    content: attr(data-widest);
    visibility: hidden;
  }
  .spark,
  .gauge {
    width: 40px;
    height: 13px;
    fill: currentColor;
  }
  .gauge {
    height: 5px;
  }
  .spark polygon {
    opacity: 0.2;
  }
  .spark polyline {
    fill: none;
    stroke: currentColor;
    stroke-width: 1;
  }
  .spark line {
    stroke: var(--line);
  }
  .spark polyline,
  .spark line {
    vector-effect: non-scaling-stroke;
  }
  .gauge .track {
    opacity: 0.25;
  }
  .short {
    display: none;
  }
  /* A split pane with the server's numbers: they come before what doesn't change (the uptime, the
     cipher), and give the folder's name and the memory's size to their tooltips, so they're seen. */
  @container (width < 600px) {
    .facts.usage {
      column-gap: 8px;
    }
    .facts.usage .host {
      max-width: 110px;
    }
    .facts.usage .folder .name,
    .facts.usage .folder.bare,
    .facts.usage .long {
      display: none;
    }
    .facts.usage .short {
      display: inline;
    }
    /* with both, the numbers are what stays */
    .facts.usage .use:has(bdi) svg {
      display: none;
    }
    /* the terminal's size goes too: the disk needs its room */
    .facts.usage ~ .size {
      display: none;
    }
    .facts.usage .later {
      order: 1;
    }
    .spark,
    .gauge {
      width: 21px;
    }
  }
  .broadcast {
    color: var(--broadcast);
  }
  /* on light amber text doesn't read on the bar: the marker is an amber chip with dark text */
  :global(:root[data-theme="light"]) .broadcast {
    padding: 0 5px;
    border-radius: var(--r-control);
    background: var(--broadcast);
    color: var(--gold-fill-ink);
  }
</style>
