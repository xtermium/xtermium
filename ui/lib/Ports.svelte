<script lang="ts">
  // An SSH tab's ports, in a panel under its tab (src/ports.rs): what the server listens on, a tick
  // to open one here, any other typed in. The server is asked while the panel is open, and only then.
  import { _ } from "./i18n.svelte";
  import { onDestroy, tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import type { OpenPort, PortsState } from "./api";
  import Icon from "./Icon.svelte";
  import { panel } from "./menu";
  import { app, failed, toast } from "./state.svelte";

  let {
    tab,
    name,
    x,
    y,
    onclose,
    onopen,
  }: { tab: number; name: string; x: number; y: number; onclose: () => void; /** Opens the address as Settings says. */ onopen: (url: string) => void } = $props();

  let ports = $state<PortsState | null>(null);
  let asking = $state(false);
  let box: HTMLElement;
  let typed = $state("");
  let error = $state("");
  /** Ports shown once stay while the panel is open: a typed one unticked doesn't vanish under the keyboard. */
  let seen = $state<string[]>([]);

  /** `ask` the server too; `again`: the person asked, so also one that didn't answer before. */
  async function read(ask = false, again = false) {
    if (ask) asking = true;
    const now = await invoke<PortsState | null>("ports_state", { id: tab, ask, again }).catch(() => null);
    if (ask) asking = false;
    if (!now) return onclose();
    // Connected while the panel was open: the server is asked now, not at the timer's next turn.
    const came = ports?.listing === "offline" && now.listing === "unasked";
    ports = now;
    if (came) read(true);
    const more = now.wanted.filter((to) => !seen.includes(to));
    if (more.length) seen = [...seen, ...more];
  }
  // Nothing in the panel can take the keyboard until the tab's ports are read: then its first field does.
  read().then(async () => {
    await tick();
    if (!box?.contains(document.activeElement)) box?.querySelector<HTMLElement>("input:not(:disabled)")?.focus({ preventScroll: true });
    read(true, true);
  });
  const timer = setInterval(() => !document.hidden && read(true), 10000);
  const heard = listen<number>("ports", (e) => e.payload === tab && read());
  onDestroy(() => (clearInterval(timer), heard.then((off) => off())));

  /** The server's ports, then the ones only typed. */
  const rows = $derived.by(() => {
    const listed = ports?.listed ?? [];
    return [...listed, ...seen.filter((to) => !listed.some((l) => l.to === to)).map((to) => ({ to, program: "", local_only: false }))];
  });
  const note = $derived(
    !ports || (ports.listing === "unasked" && asking)
      ? _("Asking the server what it listens on…")
      : {
          offline: _("The tab isn't connected. Ticked ports open when it connects."),
          unsupported: _("This server can't be asked what it listens on. Add a port below."),
          off: _("This session is set not to ask the server about itself. Add a port below."),
          failed: _("The server didn't say what it listens on. Add a port below."),
          unasked: "",
          ok: ports.listed.length ? "" : _("No listening ports were found. Add a port below."),
        }[ports.listing],
  );
  const askable = $derived(!!ports && ["ok", "unasked", "failed"].includes(ports.listing));

  /** The port's name as it's written, if it opened. */
  async function open(to: string, local?: number) {
    error = "";
    const written = await invoke<string>("port_open", { id: tab, to, local }).catch((e) => void (error = String(e)));
    await read();
    return written;
  }
  async function close(to: string) {
    error = "";
    await invoke("port_close", { id: tab, to }).catch(failed);
    await read();
  }

  async function add(e: SubmitEvent) {
    e.preventDefault();
    const to = typed.trim();
    const port = Number(to.match(/^(?:(?:\[[0-9a-fA-F:.%]+\]|[A-Za-z0-9._-]+):)?(\d{1,5})$/)?.[1]);
    if (!(port >= 1 && port <= 65535)) return void (error = _("Enter a port number, or host:port."));
    const written = await open(to);
    if (!written) return;
    typed = "";
    // Under a long list its row may be out of sight: brought into view, as the proof it opened.
    await tick();
    box.querySelector(`li[data-to="${CSS.escape(written)}"]`)?.scrollIntoView({ block: "nearest" });
  }

  /** The number typed over the one a port has here. */
  async function renumber(o: OpenPort, input: HTMLInputElement) {
    const n = input.valueAsNumber;
    if (Number.isInteger(n) && n >= 1 && n <= 65535 && n !== o.local) await open(o.to, n);
    // What it really has now: the old number stays when the new one can't be had.
    input.value = String(ports?.open.find((p) => p.to === o.to)?.local ?? o.local);
  }

  const copy = (o: OpenPort) => navigator.clipboard.writeText(`localhost:${o.local}`).then(() => toast(_("Copied to clipboard")), failed);
  const openTitle = $derived(app.settings?.web === "External" ? _("Open in the browser") : _("Open in a tab"));
</script>

<svelte:window onpointerdown={(e) => !(e.target as Element).closest?.(".ports-panel, .ports-button") && onclose()} onresize={onclose} />

<div bind:this={box} class="menu ports-panel" tabindex="-1" role="dialog" aria-label={_("Ports on {name}", { name })} style:max-height="calc(100vh - {y}px - 8px)" {@attach panel(onclose, x, y)}>
  <div class="row head">
    <h3 class="grow" title={name}>{_("Ports on {name}", { name })}</h3>
    <button class="icon-only" title={_("Refresh")} aria-label={_("Refresh")} disabled={!askable} onclick={() => read(true, true)}><Icon name={asking ? "loader-alt" : "refresh"} spin={asking} size={15} /></button>
  </div>
  <div class="list">
    {#if note}<p class="weak note" role="status">{note}</p>{/if}
    <ul>
      {#each rows as r (r.to)}
        {@const ticked = !!ports?.wanted.includes(r.to)}
        {@const o = ports?.open.find((o) => o.to === r.to)}
        <li class:open={!!o} data-to={r.to}>
          <label class="check">
            <input type="checkbox" checked={ticked} disabled={!ports?.connected && !ticked} aria-label={_("Open {port} on this computer", { port: r.program ? `${r.to} (${r.program})` : r.to })} onchange={(e) => (e.currentTarget.checked ? open(r.to) : close(r.to))} />
            <span class="to" dir="ltr">{r.to}</span>
            {#if r.program}<span class="weak program" title={r.program}>{r.program}</span>{/if}
          </label>
          {#if o}
            <div class="row here">
              <span class="address grow" dir="ltr"
                >localhost:<input type="number" min="1" max="65535" value={o.local} aria-label={_("Port {port}: its number on this computer", { port: r.to })} onchange={(e) => renumber(o, e.currentTarget)} /></span
              >
              <button class="icon-only" title={openTitle} aria-label={`${openTitle}: localhost:${o.local}`} onclick={() => onopen(o.url)}><Icon name="globe" size={15} /></button>
              <button class="icon-only" title={_("Copy the address")} aria-label={`${_("Copy the address")}: localhost:${o.local}`} onclick={() => copy(o)}><Icon name="copy" size={15} /></button>
            </div>
            {#if o.moved}<p class="under weak">{_("That number isn't free here, so this one is used.")}</p>{/if}
            {#if o.problem === "refused"}<p class="under error" role="alert">{_("The server refuses to forward ports.")}</p>
            {:else if o.problem === "closed"}<p class="under warn" role="status">{_("Nothing answers on this port.")}</p>{/if}
          {/if}
        </li>
      {/each}
    </ul>
  </div>
  <form class="row add" onsubmit={add}>
    <input class="grow" bind:value={typed} placeholder={_("Port, or host:port")} aria-label={_("Port, or host:port")} spellcheck="false" autocomplete="off" disabled={!ports?.connected} oninput={() => (error = "")} />
    <button type="submit" disabled={!ports?.connected}>{_("Add")}</button>
  </form>
  {#if error}<p class="error said" role="alert">{error}</p>{/if}
  <div class="foot">
    {#if ports?.saved}
      <label class="check"><input type="checkbox" checked={ports.reopen} onchange={async (e) => (await invoke("ports_reopen", { id: tab, on: e.currentTarget.checked }).catch(failed), read())} />{_("Open these again next time")}</label>
    {:else if ports}
      <p class="weak">{_("Save this address as a session to have them opened again.")}</p>
    {/if}
  </div>
</div>

<style>
  .ports-panel {
    width: min(377px, calc(100vw - 8px));
    padding: 5px;
    gap: 5px;
  }
  .head {
    padding-inline-start: 8px;
  }
  h3 {
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .list {
    min-height: 0;
    overflow: auto;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: 0 8px;
  }
  li.open {
    padding-bottom: 3px;
  }
  li > label {
    display: flex;
    min-height: var(--control);
  }
  .to,
  .address {
    font-variant-numeric: tabular-nums;
  }
  .program {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* under the port's number, past its box */
  .here,
  .under {
    padding-inline-start: calc(16px + 8px);
  }
  .address {
    text-align: start;
  }
  :global([dir="rtl"]) .address {
    text-align: right;
  }
  /* the number here, changed in place: a field only as far as its hairline says so */
  .address input {
    width: 5em;
    margin-inline-start: 2px;
    padding: 0 5px;
    min-height: var(--row);
    height: var(--row);
    background: transparent;
    border-color: var(--line);
  }
  .address input:focus {
    background: rgba(var(--deep-rgb), 1);
    border-color: var(--gold);
  }
  .menu .here button {
    min-height: var(--row);
    padding: 2px 5px;
  }
  p {
    margin: 0;
  }
  .note {
    padding: 3px 8px;
    line-height: var(--phi);
  }
  .under {
    padding-bottom: 3px;
    font-size: var(--t-s);
  }
  .add,
  .said,
  .foot {
    padding: 0 8px;
  }
  .add {
    padding-top: 5px;
    border-top: 1px solid var(--line);
  }
  .add input {
    min-width: 0;
  }
  .menu .add button {
    background: var(--raised);
  }
  .menu .add button:hover:not(:disabled) {
    background: var(--hover);
  }
  .foot {
    padding-bottom: 3px;
  }
  .foot p {
    font-size: var(--t-s);
  }
</style>
