<script lang="ts">
  // Handoffs: the notes AI agents left for the next one in an agent tab's working folder
  // (src/handoff.rs). A click opens a note to read; from there it goes on in a new agent tab.
  import type { Snippet } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { invoke } from "@tauri-apps/api/core";
  import { _ } from "./i18n.svelte";
  import { ago, AGENT_NAMES, AGENTS, here, newSession, type Session } from "./api";
  import { continueIn, type Handoff } from "./handoffs";
  import { menu as menuAt } from "./menu";
  import { openSettings } from "./Settings.svelte";
  import { app, lock, toast } from "./state.svelte";
  import { editHandoff } from "./HandoffEdit.svelte";
  import Icon from "./Icon.svelte";
  import Modal from "./Modal.svelte";

  let { session, head, onopen }: { session: Session; /** The panel's switch. */ head: Snippet; onopen: (s: Session) => void } = $props();
  const dir = $derived(session.kind.type === "agent" ? here(session.kind.dir) : "");

  /** Every note, not the folder's alone: one whose folder is gone, or is another system's (WSL, the
   *  network), has no tab to show it. */
  let everywhere = $state(false);
  const where = $derived(everywhere ? null : dir);
  let list = $state<Handoff[] | null>(null);
  let error = $state("");
  /** The open note, by id: it stays open while the list loads again. */
  let picked = $state("");
  let menu = $state<{ x: number; y: number; note: Handoff } | null>(null);
  let deleting = $state<Handoff | null>(null);

  async function load(of = where) {
    if (lock.sealed) return;
    try {
      const l = await invoke<Handoff[]>("handoffs", { dir: of });
      if (of !== where) return; // another tab was focused meanwhile
      [list, error] = [l, ""];
    } catch (e) {
      if (of === where) [list, error] = [[], String(e)];
    }
  }
  $effect(() => {
    // (Sealed, the notes go from here too; they are read again once it's open.)
    list = null;
    if (lock.sealed) deleting = null;
    load(where);
  });
  $effect(() => {
    const off = listen("handoffs-changed", () => load());
    return () => void off.then((f) => f());
  });

  const agentName = (tool: string) => AGENTS.find(([t]) => t === tool)?.[1] ?? tool;
  /** What the writer calls itself; the tools xtermium knows ("codex-mcp-client") by their name. */
  const from = (h: Handoff) => AGENTS.find(([t]) => h.from.startsWith(t))?.[1] ?? ((AGENT_NAMES as string[]).includes(h.from) ? _(h.from) : h.from);
  const to = (h: Handoff) => (h.to ? agentName(h.to) : _("anyone"));
  const fresh = (tool: string): Session => {
    const s = newSession("agent", "", agentName(tool));
    return { ...s, kind: { ...s.kind, tool } as Session["kind"] };
  };

  /** Runs a change; the list comes back by `handoffs-changed`. */
  async function change(command: string, args: Record<string, unknown>) {
    try {
      await invoke(command, args);
      error = "";
    } catch (e) {
      error = String(e);
    }
  }

  async function remove() {
    if (!deleting) return;
    const { id } = deleting;
    deleting = null;
    await change("handoff_delete", { id });
    if (!error) toast(_("Handoff deleted."));
  }

  function go(note: Handoff, s: Session) {
    menu = null;
    onopen({ ...s, name: note.name });
  }
</script>

<section>
  <div class="row head">{@render head()}</div>
  <p class="weak">
    {everywhere
      ? _("Notes from one agent to the next, in every folder. Open one to read it or continue from it.")
      : _("Notes from one agent to the next in {dir}. Open one to read it or continue from it.", { dir: dir || _("your home folder") })}
  </p>
  <label class="check"><input type="checkbox" bind:checked={everywhere} />{_("All folders")}</label>
  {#if error}<div class="error" role="alert">{error}</div>{/if}
  {#if list === null}
    <div class="row weak"><Icon name="loader-alt" spin /> {_("Looking…")}</div>
  {:else if !list.length && !error}
    <p class="weak">
      {_("Nothing yet. Tell an agent: “hand this off to Claude”.")}
      {#if !app.settings?.automation}
        {_("To save notes, agents need access to xtermium's tools:")}
        <button class="link" onclick={() => openSettings("automation")}>{_("Settings › MCP")}</button>
      {/if}
    </p>
  {:else}
    <ul>
      {#each list as h (h.id)}
        <li class:open={picked === h.id}>
          <button class="flat title" aria-expanded={picked === h.id} title={h.name} onclick={() => (picked = picked === h.id ? "" : h.id)}>{h.name}</button>
          <span class="meta">
            <span class="who"><bdi>{from(h)}</bdi> <span class="to" aria-hidden="true">→</span><span class="sr">{_("for")}</span> <bdi>{to(h)}</bdi> · {ago(h.created)}</span>
            <span class:warn={!h.reviewed}>{h.reviewed ? _("Reviewed") : _("Unreviewed")}</span>
          </span>
          {#if everywhere}<bdi class="folder" title={h.dir}>{h.dir}</bdi>{/if}
          {#if picked === h.id}
            <!-- As it is, never as HTML or drawn Markdown: nothing in it can hide. -->
            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
            <pre dir="auto" tabindex="0" aria-label={h.name}>{h.shown}</pre>
            <div class="row wrap">
              <button
                class="primary"
                aria-haspopup="menu"
                onclick={(e) => {
                  e.stopPropagation();
                  const r = e.currentTarget.getBoundingClientRect();
                  menu = menu ? null : { x: r.left, y: r.bottom + 5, note: h };
                }}><Icon name="play" />{_("Continue in…")}</button
              >
              <button onclick={() => change("handoff_review", { id: h.id, reviewed: !h.reviewed })}>{h.reviewed ? _("Mark as unreviewed") : _("Mark as reviewed")}</button>
              <span class="tools">
                <button class="flat icon-only" title={_("Edit")} aria-label={_("Edit {name}", { name: h.name })} onclick={() => editHandoff(h)}><Icon name="edit" /></button>
                <button class="flat icon-only danger" title={_("Delete")} aria-label={_("Delete {name}", { name: h.name })} onclick={() => (deleting = h)}><Icon name="trash" /></button>
              </span>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</section>

{#if menu}
  {@const note = menu.note}
  {@const saved = app.store.session.length}
  <div class="menu" {@attach menuAt(() => (menu = null), menu.x, menu.y)}>
    {#each continueIn(note, app.store.session, fresh) as s, i (i)}
      <button title={s.kind.type === "agent" && saved ? agentName(s.kind.tool) : undefined} onclick={() => go(note, s)}><Icon name="bot" />{s.name}</button>
    {/each}
  </div>
{/if}

{#if deleting}
  <Modal title={_("Delete this handoff?")} onclose={() => (deleting = null)}>
    <p>{_("{title} can't be brought back.", { title: deleting.name })}</p>
    <div class="row">
      <button class="danger" onclick={remove}>{_("Delete")}</button>
      <button onclick={() => (deleting = null)} {@attach (el) => el.focus()}>{_("Cancel")}</button>
    </div>
  </Modal>
{/if}

<style>
  section {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    padding: 8px 8px 0;
    min-height: 0;
    overflow: hidden;
  }
  /* a folder's path has no spaces to break at */
  section > p {
    overflow-wrap: anywhere;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    min-height: 0;
  }
  li {
    display: flex;
    flex-direction: column;
    padding: 3px 5px;
    border-radius: var(--r-control);
  }
  li:hover,
  li.open {
    background: var(--raised);
  }
  li.open {
    gap: 5px;
    padding-bottom: 8px;
  }
  .title {
    align-self: flex-start;
    max-width: 100%;
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding: 0;
    height: auto;
    min-height: var(--row);
  }
  li.open .title {
    white-space: normal;
    overflow-wrap: anywhere;
    text-align: start;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    column-gap: var(--gap);
    color: var(--weak);
    font-size: var(--t-s);
  }
  .folder {
    color: var(--weak);
    font-size: var(--t-s);
    overflow-wrap: anywhere;
  }
  .meta .warn {
    color: var(--warn);
  }
  :global([dir="rtl"]) .to {
    display: inline-block;
    scale: -1 1;
  }
  .tools {
    display: flex;
  }
  .sr {
    position: absolute;
    clip-path: inset(50%);
    width: 1px;
    height: 1px;
    overflow: hidden;
  }
  pre {
    margin: 0;
    max-height: 377px;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-family: var(--mono);
    font-size: var(--t-s);
    padding: 8px;
    border: 1px solid var(--line);
    border-radius: var(--r-control);
    background: rgba(var(--deep-rgb), 1);
  }
</style>
