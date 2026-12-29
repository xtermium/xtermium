<script lang="ts">
  // The log of the rings you started (src/coop_log.rs): who came and went, what was shared and when
  // people typed, never what. Opened from the Co-op dialog, and only here is it read, saved or deleted.
  // It is on the computer that started the ring, so a guest has nothing to see.
  import { invoke } from "@tauri-apps/api/core";
  import { tick } from "svelte";
  import { _, N_ } from "./i18n.svelte";
  import type { CoopLogEvent, CoopLogRing, CoopLogRow } from "./api";
  import Icon from "./Icon.svelte";
  import { menu } from "./menu";
  import Modal from "./Modal.svelte";
  import { failed, toast } from "./state.svelte";

  let { onclose }: { onclose: () => void } = $props();

  let rings = $state.raw<CoopLogRing[] | null>(null);
  /** The ring shown, by id; "" all of them. The newest (the one on now) to begin with. */
  let chosen = $state<string | null>(null);
  const load = () =>
    invoke<CoopLogRing[]>("coop_log").then(
      (list) => {
        rings = list;
        if (chosen === null || (chosen && !list.some((r) => r.id === chosen))) chosen = list[0]?.id ?? "";
      },
      (e) => (failed(e), (rings ??= [])),
    );
  // Read again while the ring on now is in it.
  const live = $derived(!!rings?.some((r) => r.live));
  $effect(() => void load());
  $effect(() => {
    if (!live) return;
    const t = setInterval(load, 3000);
    return () => clearInterval(t);
  });

  /** What each row says. `{name}` is who, `{tab}` the shared tab. */
  const SAYS: Record<CoopLogEvent, string> = {
    started: N_("{name} started the ring"),
    ended: N_("The ring ended"),
    "log-on": N_("Keeping the log was turned on"),
    "log-off": N_("Keeping the log was turned off"),
    asked: N_("{name} asked to join"),
    approved: N_("{name} was let in"),
    "approved-to-watch": N_("{name} was let in to watch"),
    declined: N_("{name} was turned down"),
    "may-type": N_("{name} can type now"),
    "may-watch": N_("{name} can only watch now"),
    renamed: N_("{name} was renamed to {new}"),
    removed: N_("{name} was removed"),
    left: N_("{name} left"),
    connected: N_("{name} connected"),
    back: N_("{name} came back"),
    lost: N_("{name} lost the connection"),
    route: N_("{name} is connected directly"),
    shared: N_("{tab} was shared"),
    unshared: N_("{tab} is no longer shared"),
    "control-asked": N_("{name} asked for control of {tab}"),
    "control-declined": N_("{name} didn't get control of {tab}"),
    "control-given": N_("{name} got control of {tab}"),
    "control-back": N_("{name} no longer controls {tab}"),
    typed: N_("{name} typed in {tab}"),
    pasted: N_("{name} pasted in {tab}"),
    clicked: N_("{name} clicked in {tab}"),
  };
  /** Why a ring ended, when it wasn't the owner's own doing (coop.rs `finish`). */
  const ENDED: Record<string, string> = {
    quit: N_("The ring ended: xtermium was closed"),
    idle: N_("The ring ended: you were away"),
    pro: N_("The ring ended: the account no longer has Pro"),
    "signed-out": N_("The ring ended: you were signed out"),
    ended: N_("The ring ended: the server closed it"),
  };
  function says(r: CoopLogRow) {
    let key = SAYS[r.event] ?? r.event;
    if (r.event === "ended") key = ENDED[r.note] ?? key;
    if (r.event === "route" && r.note === "relay") key = N_("{name} is connected through the relay");
    // Each in a direction of its own (FSI, PDI): a name written right to left stays in its place.
    const alone = (s: string) => String.fromCharCode(0x2068) + s + String.fromCharCode(0x2069);
    return _(key, { name: alone(r.name), tab: alone(r.tab?.name || _("a tab")), new: alone(r.note) });
  }

  let query = $state("");
  /** How many rows are drawn: the rest on request. */
  const PAGE = 200;
  let limit = $state(PAGE);
  const day = (ms: number) => new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short" });
  const when = (ms: number) => new Date(ms).toLocaleString(undefined, { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });
  const time = (ms: number) => new Date(ms).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
  const title = (r: CoopLogRing) => (r.live ? _("This ring") : when(r.started));

  /** The chosen rings' rows that match, newest first. */
  const found = $derived.by(() => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    return (rings ?? [])
      .filter((r) => !chosen || r.id === chosen)
      .map((ring) => ({
        ring,
        rows: ring.rows
          .filter((x) => {
            const text = [says(x), x.name, x.account, x.tab?.kind, x.tab?.host].join("\n").toLowerCase();
            return words.every((w) => text.includes(w));
          })
          .reverse(),
      }))
      .filter((r) => r.rows.length);
  });
  const total = $derived(found.reduce((n, r) => n + r.rows.length, 0));
  /** The first `limit` of them, ring by ring. */
  const shown = $derived.by(() => {
    let room = limit;
    return found.flatMap((r) => {
      const rows = r.rows.slice(0, room);
      room -= rows.length;
      return rows.length ? [{ ring: r.ring, rows }] : [];
    });
  });

  let exporting = $state<{ x: number; y: number } | null>(null);
  async function save(format: "csv" | "json") {
    exporting = null;
    const path = await invoke<string | null>("coop_log_export", { ring: chosen || null, format }).catch(failed);
    if (path) toast(_("Saved: {path}", { path }));
  }
  let deleting = $state(false);
  /** After the question, the keyboard goes back to where it was asked from. */
  let asker = $state<HTMLButtonElement>();
  async function answered() {
    deleting = false;
    await tick();
    asker?.focus();
  }
  async function remove() {
    await invoke("coop_log_delete", { ring: chosen || null }).catch(failed);
    chosen = null;
    await load();
    await answered();
  }
</script>

{#snippet foot()}
  {#if deleting}
    <span class="grow">{chosen ? _("Delete this ring's log? It can't be undone.") : _("Delete the log of every ring? It can't be undone.")}</span>
    <button class="primary danger" onclick={remove}>{_("Delete")}</button>
    <button {@attach (el) => el.focus()} onclick={answered}>{_("Cancel")}</button>
  {:else}
    <button
      disabled={!rings?.length}
      aria-haspopup="menu"
      onclick={(e) => {
        e.stopPropagation();
        const at = e.currentTarget.getBoundingClientRect();
        exporting = { x: at.left, y: at.bottom };
      }}><Icon name="download" />{_("Export…")}</button
    >
    <span class="grow"></span>
    <button bind:this={asker} class="danger" disabled={!rings?.length} onclick={() => (deleting = true)}><Icon name="trash" />{_("Delete…")}</button>
  {/if}
{/snippet}

<!-- Escape on the question to delete takes back the question, and the log stays. -->
<Modal title={_("Ring log")} width={610} top onclose={() => (deleting ? void answered() : onclose())} {foot}>
  <p class="weak">{_("Who joined, what was shared and when people typed, never what they typed. Only this computer has it.")}</p>
  {#if rings === null}
    <p class="row weak"><Icon name="loader-alt" spin />{_("Loading…")}</p>
  {:else if !rings.length}
    <p class="weak">{_("Nothing yet.")}</p>
  {:else}
    <div class="row">
      <select bind:value={chosen} aria-label={_("Ring")} onchange={() => ([limit, deleting] = [PAGE, false])}>
        {#each rings as r (r.id)}<option value={r.id}>{title(r)}</option>{/each}
        {#if rings.length > 1}<option value="">{_("All rings")}</option>{/if}
      </select>
      <input class="grow" type="search" placeholder={_("Filter")} aria-label={_("Filter by person, tab or what happened")} bind:value={query} oninput={() => (limit = PAGE)} />
    </div>
    {#if !found.length}<p class="weak">{_("Nothing matches.")}</p>{/if}
    {#each shown as g (g.ring.id)}
      {#if !chosen}<h3>{title(g.ring)}</h3>{/if}
      <ul>
        {#each g.rows as x, i (i)}
          <li>
            <span class="time weak">{#if day(x.at) !== day(g.ring.started)}{day(x.at)}{" "}{/if}{time(x.at)}</span>
            <span class="what">{says(x)}{#if x.tab?.host}<span class="weak">{" · "}<bdi>{x.tab.host}</bdi></span>{/if}</span>
            {#if x.count > 1}<span class="weak count">×{x.count}</span>{/if}
          </li>
        {/each}
      </ul>
      {#if g.ring.trimmed && chosen}<p class="weak">{_("{n} older entries were left out.", { n: g.ring.trimmed })}</p>{/if}
    {/each}
    {#if total > limit}
      <div class="row"><button class="flat" onclick={() => (limit += PAGE)}>{_("Show {n} more", { n: Math.min(PAGE, total - limit) })}</button></div>
    {/if}
  {/if}
</Modal>

{#if exporting}
  <div class="menu" {@attach menu(() => (exporting = null), exporting.x, exporting.y)}>
    <button onclick={() => save("csv")}>{_("As CSV (for a spreadsheet)")}</button>
    <button onclick={() => save("json")}>{_("As JSON")}</button>
  </div>
{/if}

<style>
  /* one time column for each ring, as wide as its longest, so what happened starts on one line */
  ul {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr) max-content;
    column-gap: 13px;
    flex: none;
    margin: 0;
    padding: 0;
    list-style: none;
    border-top: 1px solid var(--line);
    font-variant-numeric: tabular-nums;
  }
  li {
    display: grid;
    grid-column: 1 / -1;
    grid-template-columns: subgrid;
    align-items: baseline;
    padding: 3px 8px;
    border-bottom: 1px solid var(--line);
    user-select: text;
    -webkit-user-select: text;
  }
  .time {
    font-size: var(--t-s);
  }
  .what {
    overflow-wrap: anywhere;
  }
  .count {
    direction: ltr;
  }
</style>
