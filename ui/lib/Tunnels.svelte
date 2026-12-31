<script lang="ts">
  import Pager from "./Pager.svelte";
  import { _, N_ } from "./i18n.svelte";
  import { onDestroy, tick, untrack } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { human, newEndpoint, portOk, type Tunnel, type TunnelKind, type TunnelStats } from "./api";
  import Endpoint from "./Endpoint.svelte";
  import Flow from "./Flow.svelte";
  import Icon from "./Icon.svelte";
  import Modal from "./Modal.svelte";
  import { putBack } from "./pick";
  import { openPorts, readPorts } from "./forwards.svelte";
  import { app, saveStore, toast } from "./state.svelte";

  /** `start`: the tunnel whose form is open at first. */
  let { onclose, start: first = null }: { onclose: () => void; start?: number | null } = $props();

  let stats = $state<Record<string, TunnelStats>>({});
  let error = $state("");
  const blank = (): Tunnel => ({ name: "", kind: "Local", ssh: newEndpoint(), bind: "127.0.0.1", listen_port: 0, dest_host: "", dest_port: 0 });
  let draft = $state(blank());
  /** The tunnel being edited, by the name it has, or null for a new one. */
  let editing = $state<string | null>(null);
  let formOpen = $state(false);

  /** A long list is searched, shown running or stopped, and read five to a page. */
  const PER = 5;
  let query = $state("");
  let only = $state<"all" | "on" | "off">("all");
  let page = $state(0);
  const found = $derived(
    app.store.tunnel
      .map((t, i) => [t, i] as const)
      .filter(([t]) => only === "all" || !!stats[t.name]?.live === (only === "on"))
      .filter(([t]) => !query.trim() || `${t.name} ${t.ssh.host} ${t.dest_host} ${t.listen_port} ${t.dest_port}`.toLowerCase().includes(query.trim().toLowerCase())),
  );

  /** Stops one, and leaves the keyboard on the next one's button (the row it was on is gone). */
  async function stopPort(id: number, to: string, button: HTMLElement) {
    const dialog = button.closest<HTMLElement>("[role=dialog]");
    const at = [...(dialog?.querySelectorAll(".port button") ?? [])].indexOf(button);
    await invoke("port_close", { id, to }).then(readPorts, (e) => (error = String(e)));
    await tick();
    const left = dialog?.querySelectorAll<HTMLElement>(".port button") ?? [];
    (left[Math.min(at, left.length - 1)] ?? dialog?.querySelector<HTMLElement>("button, input"))?.focus();
  }

  async function poll() {
    stats = await invoke<Record<string, TunnelStats>>("tunnel_stats");
    readPorts();
  }
  poll();
  const timer = setInterval(poll, 1000);
  onDestroy(() => clearInterval(timer));

  async function start(name: string) {
    error = "";
    await invoke("tunnel_start", { name }).catch((e) => (error = String(e)));
    poll();
  }

  async function stop(name: string) {
    await invoke("tunnel_stop", { name });
    poll();
  }

  /** Why the draft can't be added yet; "" when it can. */
  const problem = $derived.by(() => {
    const name = draft.name.trim();
    if (editing !== null && stats[editing]?.live) return _("The tunnel is running: stop it to save the changes.");
    if (!name) return _("Give the tunnel a name.");
    if (app.store.tunnel.some((t) => t.name === name && t.name !== editing)) return _("Another tunnel has that name.");
    if (!portOk(draft.listen_port)) return _("Choose a listen port (1–65535).");
    if (draft.kind !== "Dynamic" && (!draft.dest_host.trim() || !portOk(draft.dest_port)))
      return _("Enter the destination host and port.");
    if (!draft.ssh.host.trim()) return _("Enter the SSH server to tunnel through.");
    if (!portOk(draft.ssh.port)) return _("Use a port from 1 to 65535.");
    return "";
  });

  function add() {
    const t = $state.snapshot(draft);
    const was = editing;
    putBack(app.store.tunnel, t, was === null ? null : (x) => x.name === was);
    saveStore();
    [draft, editing] = [blank(), null];
  }

  /** Only a stopped tunnel can be edited: a running one would keep its old settings. */
  function edit(i: number) {
    const t = app.store.tunnel[i];
    if (stats[t.name]?.live) return void (error = _("{name} is running: stop it first, then edit it.", { name: t.name }));
    error = "";
    [draft, editing, formOpen] = [$state.snapshot(t), t.name, true];
  }

  untrack(() => first !== null && app.store.tunnel[first] && edit(first));

  function cancelEdit() {
    [draft, editing] = [blank(), null];
  }

  /** Deletes a stopped tunnel at once, with Undo for a while, as a session's delete. */
  function remove(i: number) {
    const [gone] = app.store.tunnel.splice(i, 1);
    saveStore();
    toast(_("Deleted {name}.", { name: gone.name }), {
      label: _("Undo"),
      run: () => {
        app.store.tunnel.splice(Math.min(i, app.store.tunnel.length), 0, gone);
        saveStore();
      },
    });
  }
</script>

<Modal title={_("SSH tunnels")} width={610} {onclose}>
  {#if error}<div class="error">{error}</div>{/if}
  <!-- what SSH tabs forward from their servers (Ports.svelte), whichever tab it came from -->
  {#if openPorts.tabs.length}
    <section class="card" aria-label={_("Open ports")}>
      <h3>{_("Open ports")}</h3>
      {#each openPorts.tabs as of (of.tab)}
        {#each of.ports as p (p.to)}
          {@const rate = p.traffic.history.at(-1) ?? [0, 0]}
          <div class="row port">
            <div class="grow">
              <div class="where"><span dir="ltr">localhost:{p.local}</span> <span class="weak">{Number(p.to) ? _("port {to} on {name}", { to: p.to, name: of.name }) : _("{to} through {name}", { to: p.to, name: of.name })}</span></div>
              {#if p.problem === "refused"}<div class="error small">{_("The server refuses to forward ports.")}</div>
              {:else if p.problem === "closed"}<div class="warn small">{_("Nothing answers on this port.")}</div>
              {:else}
                <div class="weak small traffic">
                  <span>{_("{rate}/s out", { rate: human(rate[0]) })}</span>
                  <span>{_("{rate}/s back", { rate: human(rate[1]) })}</span>
                  <span>{_("{open} open of {total} connections, {sent} sent, {received} received", { open: p.traffic.active, total: p.traffic.total, sent: human(p.traffic.sent), received: human(p.traffic.received) })}</span>
                </div>
              {/if}
            </div>
            <button title={_("Stop, and untick it on its tab")} aria-label={_("Stop forwarding localhost:{port}", { port: p.local })} onclick={(e) => stopPort(of.tab, p.to, e.currentTarget)}><Icon name="stop" />{_("Stop")}</button>
          </div>
        {/each}
      {/each}
    </section>
  {/if}
  {#if !app.store.tunnel.length}<div class="weak">{_("No tunnels yet. Add one below.")}</div>{/if}
  {#if app.store.tunnel.length > 3}
    <div class="row">
      <input class="grow" type="search" placeholder={_("Search tunnels")} aria-label={_("Search tunnels")} bind:value={query} oninput={() => (page = 0)} />
      <div class="seg" role="group" aria-label={_("Show")}>
        <button class:selected={only === "all"} aria-pressed={only === "all"} onclick={() => ([only, page] = ["all", 0])}>{_("All")}</button>
        <button class:selected={only === "on"} aria-pressed={only === "on"} onclick={() => ([only, page] = ["on", 0])}>{_("Running")}</button>
        <button class:selected={only === "off"} aria-pressed={only === "off"} onclick={() => ([only, page] = ["off", 0])}>{_("Stopped")}</button>
      </div>
    </div>
    {#if !found.length}<div class="weak">{_("No tunnel matches.")}</div>{/if}
  {/if}
  {#each found.slice(page * PER, (page + 1) * PER) as [t, i] (t.name)}
    {@const s = stats[t.name]}
    <section class="card">
      <div class="row">
        {#if s?.live}<Icon name="radio-circle-marked" color="var(--back)" pulse />{:else}<Icon name="transfer-alt" />{/if}
        <h3>{t.name}</h3>
        <span class="tag">{_(t.kind)}</span>
        <span class="grow"></span>
        {#if s}
          <!-- "connecting…", and "connection lost; connecting again…" while it reconnects -->
          {#if s.live && s.status.startsWith("connect")}<Icon name="loader-alt" spin />{/if}
          <span class="weak status" title={s.status}>{s.status}</span>
        {/if}
        <!-- One button for both, so the keyboard stays on it. -->
        <button onclick={() => (s?.live ? stop(t.name) : start(t.name))}><Icon name={s?.live ? "stop" : "play"} />{s?.live ? _("Stop") : _("Start")}</button>
        <button class="flat icon-only" title={s?.live ? _("Stop the tunnel to edit it") : _("Edit")} aria-label={_("Edit {name}", { name: t.name })} onclick={() => edit(i)}><Icon name="edit" /></button>
        {#if !s?.live}
          <button class="flat icon-only" title={_("Delete")} aria-label={_("Delete {name}", { name: t.name })} onclick={() => remove(i)}><Icon name="trash" /></button>
        {/if}
      </div>
      <Flow {t} stats={s} />
    </section>
  {/each}

  <Pager bind:page count={found.length} per={PER} />

  <details bind:open={formOpen}>
    <summary><strong>{editing === null ? _("New tunnel") : _("Edit {name}", { name: editing })}</strong></summary>
    <!-- Only while the form is open: the preview animates every frame, and a closed <details> still mounts it. -->
    {#if formOpen}<div class="preview"><Flow t={draft} demo /></div>{/if}
    <div class="form">
      <span>{_("Name")}</span><input bind:value={draft.name} />
      <span>{_("Type")}</span>
      <div class="row">
        <div class="seg" role="group" aria-label={_("Type")}>
          {#each [N_("Local"), N_("Remote"), N_("Dynamic")] as TunnelKind[] as k (k)}
            <button class:selected={draft.kind === k} onclick={() => (draft.kind = k)}>{_(k)}</button>
          {/each}
        </div>
      </div>
      <span>{_("Listen on (address / port)")}</span>
      <div class="row">
        <input bind:value={draft.bind} style:width="150px" />
        <input type="number" min="1" max="65535" placeholder={_("port")} bind:value={() => draft.listen_port || null, (v) => (draft.listen_port = v ?? 0)} />
      </div>
      {#if draft.kind !== "Dynamic"}
        <span>{_("Destination")}</span>
        <div class="row">
          <input bind:value={draft.dest_host} placeholder={_("host")} style:width="200px" />
          <input type="number" min="1" max="65535" placeholder={_("port")} bind:value={() => draft.dest_port || null, (v) => (draft.dest_port = v ?? 0)} />
        </div>
      {/if}
      <Endpoint e={draft.ssh} label={_("SSH server")} />
      <span></span>
      <label class="check"><input type="checkbox" bind:checked={() => !!draft.autostart, (v) => (draft.autostart = v)} />{_("Start when xtermium opens")}</label>
    </div>
    <div class="row">
      {#if editing === null}
        <button class="primary" disabled={!!problem} onclick={add}><Icon name="plus" />{_("Add tunnel")}</button>
      {:else}
        <button class="primary" disabled={!!problem} onclick={add}>{_("Save")}</button>
        <button onclick={cancelEdit}>{_("Cancel")}</button>
      {/if}
      {#if problem}<span class="weak">{problem}</span>{/if}
    </div>
  </details>
</Modal>

<style>
  .card {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 8px 13px;
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
    background: rgba(var(--bg-rgb), 0.6);
  }
  .port + .port {
    padding-top: 8px;
    border-top: 1px solid var(--line);
  }
  .where {
    overflow-wrap: anywhere;
    font-variant-numeric: tabular-nums;
  }
  .small {
    font-size: var(--t-s);
  }
  .traffic {
    display: flex;
    flex-wrap: wrap;
    column-gap: 13px;
    font-variant-numeric: tabular-nums;
  }
  .tag {
    padding: 0 5px;
    border-radius: var(--r-control);
    background: var(--gold-soft);
    font-size: var(--t-s);
  }
  .status {
    max-width: 320px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  details {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  summary {
    cursor: pointer;
    margin-bottom: 8px;
  }
  details > .row {
    margin-top: 8px;
  }
  .preview {
    padding: 8px 13px;
    margin-bottom: 8px;
    border: 1px dashed var(--line);
    border-radius: var(--r-menu);
  }
</style>
