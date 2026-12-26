<script lang="ts">
  // Settings › Agent activity: what assistants and scripts did through xtermium (src/agent_log.rs).
  import { _ } from "./i18n.svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { AGENT_OUTCOMES, type AgentRow } from "./api";
  import Icon from "./Icon.svelte";
  import { openSettings } from "./Settings.svelte";
  import { app } from "./state.svelte";

  const s = $derived(app.settings!);
  let rows = $state.raw<AgentRow[] | null>(null);
  const load = () => invoke<AgentRow[]>("agent_log").then((r) => (rows = r), () => (rows ??= []));
  $effect(() => {
    load();
    const t = setInterval(load, 2000);
    return () => clearInterval(t);
  });

  let query = $state("");
  /** How many are drawn: the rest on request. */
  const PAGE = 100;
  let limit = $state(PAGE);
  const outcome = (r: AgentRow) => _(AGENT_OUTCOMES[r.outcome]?.[0] ?? r.outcome);
  const found = $derived.by(() => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    return (rows ?? []).filter((r) => {
      const text = [_(r.who), r.tool, r.place, r.what, outcome(r)].join("\n").toLowerCase();
      return words.every((w) => text.includes(w));
    });
  });
  const time = (ms: number) => new Date(ms).toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", second: "2-digit" });

  let clearing = $state(false);
  async function clear() {
    clearing = false;
    await invoke("agent_log_clear");
    load();
  }
</script>

<label class="check"><input type="checkbox" bind:checked={s.agent_log} />{_("Keep a record of what AI assistants and scripts do through xtermium")}</label>
<p class="weak">
  {_("Every use of the MCP server and the command line, including refused ones. Commands are saved as they were sent, so they may contain secrets: the record is encrypted, stays on this computer, and no assistant can read it. For typed text, keys, scripts and filled-in fields, only the length is saved. The newest 2,000 entries are kept.")}
</p>
<p class="weak"><button class="link quiet" onclick={() => openSettings("permissions")}>{_("Settings › Permissions sets what they may do.")}</button></p>
{#if rows === null}
  <p class="row weak"><Icon name="loader-alt" spin />{_("Loading…")}</p>
{:else if !rows.length}
  <p class="weak">{_("Nothing yet.")}</p>
{:else}
  <div class="row">
    <input class="grow" type="search" placeholder={_("Filter by assistant, session, command or outcome")} aria-label={_("Filter by assistant, session, command or outcome")} bind:value={query} oninput={() => (limit = PAGE)} />
    <button onclick={() => (clearing = true)}><Icon name="trash" />{_("Clear")}</button>
  </div>
  {#if clearing}
    <div class="row">
      <span class="weak grow">{_("This deletes the whole record. It can't be undone.")}</span>
      <button class="primary danger" onclick={clear}>{_("Clear the record")}</button>
      <button {@attach (el) => el.focus()} onclick={() => (clearing = false)}>{_("Cancel")}</button>
    </div>
  {/if}
  {#if !found.length}<p class="weak">{_("Nothing matches.")}</p>{/if}
  <ul>
    {#each found.slice(0, limit) as r, i (i)}
      <li>
        <div class="row">
          <code class="tool">{r.tool}</code>
          <code class="what grow" title={r.what}>{r.what}{#if r.chars != null}<span class="weak"> {_("{n} characters, not kept", { n: r.chars })}</span>{/if}</code>
          {#if r.count > 1}<span class="weak">×{r.count}</span>{/if}
          <span class={AGENT_OUTCOMES[r.outcome]?.[1] ?? ""}>{outcome(r)}</span>
        </div>
        <div class="row about weak">
          <span>{time(r.last)}</span><span>{_(r.who)}</span><span class="grow place" title={r.place}>{r.place}</span>
        </div>
      </li>
    {/each}
  </ul>
  {#if found.length > limit}
    <div class="row"><button class="flat" onclick={() => (limit += PAGE)}>{_("Show {n} more", { n: Math.min(PAGE, found.length - limit) })}</button></div>
  {/if}
{/if}

<style>
  p {
    margin: 0;
    max-width: 70ch;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    border-top: 1px solid var(--line);
  }
  li {
    padding: 5px 8px;
    border-bottom: 1px solid var(--line);
    user-select: text;
  }
  li .row {
    align-items: baseline;
    gap: 8px;
  }
  code {
    font-size: var(--t-s);
  }
  .tool {
    color: var(--weak);
  }
  /* as it ran, left to right (AgentAsk.svelte); a long one is cut after three lines, whole in its tip */
  .what {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    overflow: hidden;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    direction: ltr;
    unicode-bidi: bidi-override;
    text-align: left;
  }
  .about {
    font-size: var(--t-s);
  }
  .place {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
</style>
