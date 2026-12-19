<script lang="ts">
  import Pager from "./Pager.svelte";
  // Settings › Permissions: what AI assistants and scripts may do through xtermium (src/agent_guard.rs).
  // The default, the sessions with a rule of their own, and what was answered "always".
  import { invoke } from "@tauri-apps/api/core";
  import { _ } from "./i18n.svelte";
  import { AGENT_DOES, AGENT_RULES, type AgentGrant, type AgentRule, type Session } from "./api";
  import Icon from "./Icon.svelte";
  import SessionIcon from "./SessionIcon.svelte";
  import { app, lookOf, saveStore, toast } from "./state.svelte";

  let { ongoto }: { ongoto: (page: string) => void } = $props();
  const s = $derived(app.settings!);

  // Agents' own sessions are out of assistants' reach altogether.
  const sessions = $derived(app.store.session.filter((x) => x.kind.type !== "agent"));
  const full = (x: Session) => (x.folder ? `${x.folder}/${x.name}` : x.name);
  const ruled = $derived(sessions.filter((x) => x.agent_rule));
  const others = $derived(sessions.filter((x) => !x.agent_rule).sort((a, b) => full(a).localeCompare(full(b))));
  function rule(x: Session, to: AgentRule) {
    x.agent_rule = to;
    saveStore();
  }

  /** What was always allowed, by where, the newest first. */
  const places = $derived.by(() => {
    const at = new Map<string, AgentGrant[]>();
    for (const g of [...s.agent_grants].sort((a, b) => b.at - a.at)) {
      const key = JSON.stringify([g.name, g.host]);
      at.set(key, [...(at.get(key) ?? []), g]);
    }
    return [...at.values()];
  });
  /** A long list is searched and read eight places to a page. */
  const PER = 8;
  let query = $state("");
  let page = $state(0);
  const does = (g: AgentGrant) => (AGENT_DOES[g.tool] ? _(AGENT_DOES[g.tool]) : g.tool);
  const found = $derived(
    places
      .map((list) => list.filter((g) => !query.trim() || `${g.name} ${g.host} ${does(g)} ${g.what}`.toLowerCase().includes(query.trim().toLowerCase())))
      .filter((list) => list.length),
  );
  const take = (list: AgentGrant[]) =>
    invoke("agent_grants_remove", { ids: list.map((g) => g.id) })
      .then(() => toast(_("It asks again from now on.")))
      .catch((e) => (app.status = String(e)));
  const day = (at: number) => new Date(at).toLocaleDateString(undefined, { dateStyle: "medium" });
</script>

<p class="weak">{_("What AI assistants and scripts may do through xtermium's tools. They can always list and read; this is about what acts.")}</p>
{#if !s.automation}
  <p class="weak"><button class="link quiet" onclick={() => ongoto("automation")}>{_("None can reach xtermium now: the MCP server is off (MCP).")}</button></p>
{/if}

<div class="form">
  <span>{_("Unless a session says")}</span>
  <select bind:value={app.settings!.agent_rule} aria-label={_("What assistants and scripts may do")}>
    {#each AGENT_RULES as [id, name] (id)}<option value={id}>{_(name)}</option>{/each}
  </select>
</div>
<p class="weak">
  {#if s.agent_rule === "read"}
    {_("They can list and read, and change nothing: not your hosts, not this computer, not xtermium.")}
  {:else if s.agent_rule === "ask"}
    {_("They can list and read. Anything that acts waits until you allow it here; no answer in 2 minutes is a no.")}
  {:else}
    {_("They can do anything their tools can, without asking.")}
  {/if}
  {_("It holds for sessions left on Default, local shells, typed addresses and xtermium itself.")}
</p>

<h3>{_("Sessions with a rule of their own")}</h3>
<p class="weak">{_("It also holds for anything else that reaches the same host and port.")}</p>
{#if ruled.length}
  <div class="list">
    {#each ruled as x (x.id)}
      {@const look = lookOf(x)}
      <div class="item">
        <SessionIcon icon={look.icon} color={look.color} size={16} /><span class="grow name" title={full(x)}>{full(x)}</span>
        <select value={x.agent_rule} onchange={(e) => rule(x, e.currentTarget.value as AgentRule)} aria-label={_("What assistants and scripts may do with {name}", { name: x.name })}>
          {#each AGENT_RULES as [id, name] (id)}<option value={id}>{_(name)}</option>{/each}
        </select>
        <button class="flat icon-only" title={_("Back to the default")} aria-label={_("{name}: back to the default", { name: x.name })} onclick={() => rule(x, "")}><Icon name="x" size={16} /></button>
      </div>
    {/each}
  </div>
{/if}
{#if others.length}
  <div>
    <select class="add" value="" aria-label={_("Give a session its own rule")} onchange={(e) => (rule(sessions.find((x) => x.id === e.currentTarget.value)!, "ask"), (e.currentTarget.value = ""))}>
      <option value="" disabled>{_("Give a session its own rule…")}</option>
      {#each others as x (x.id)}<option value={x.id}>{full(x)}</option>{/each}
    </select>
  </div>
{/if}

<h3>{_("Always allowed")}</h3>
{#if places.length}
  <p class="weak">{_("These don't ask any more, whichever assistant it is. “Read only” still stops them.")}</p>
  {#if s.agent_grants.length > PER}
    <input type="search" placeholder={_("Search what's allowed")} aria-label={_("Search what's allowed")} bind:value={query} oninput={() => (page = 0)} />
    {#if !found.length}<p class="weak">{_("Nothing matches.")}</p>{/if}
  {/if}
  {#each found.slice(page * PER, (page + 1) * PER) as list (list[0].name + "\n" + list[0].host)}
    {@const at = list[0]}
    <section>
      <div class="where"><b>{at.name || (at.host ? "" : _("xtermium itself"))}</b>{#if at.host && at.host !== at.name}<code>{at.host}</code>{/if}</div>
      <div class="list">
        {#each list as g (g.id)}
          {@const does = AGENT_DOES[g.tool] ? _(AGENT_DOES[g.tool]) : g.tool}
          <div class="item">
            <div class="grow what">
              <span>{does}</span>
              {#if g.exactly}<code title={g.what}>{g.what || _("exactly as it was")}</code>{:else}<span class="weak">{_("anything")}</span>{/if}
            </div>
            <span class="weak when" title={_("Asked by {who}", { who: _(g.who) })}>{day(g.at)}</span>
            <button class="flat icon-only" title={_("Ask again")} aria-label={_("Ask again: {what}", { what: `${does} ${g.what}` })} onclick={() => take([g])}><Icon name="trash" size={16} /></button>
          </div>
        {/each}
      </div>
    </section>
  {/each}
  <Pager bind:page count={found.length} per={PER} />
  <div><button onclick={() => take(s.agent_grants)}>{_("Ask again for all of them")}</button></div>
{:else}
  <p class="weak">{_("Nothing yet. When an assistant asks, answer with “Always” and it is listed here, to take back any time.")}</p>
{/if}

<p class="weak">{_("These rules hold for xtermium's tools, not for the computer: an assistant that has a terminal of its own can run ssh there.")}</p>
<p class="weak"><button class="link quiet" onclick={() => ongoto("activity")}>{_("What they did is in Settings › Agent activity.")}</button></p>

<style>
  p {
    margin: 0;
    max-width: 70ch;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .where {
    display: flex;
    align-items: baseline;
    gap: 8px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .where b {
    font-weight: 500;
  }
  .where code {
    color: var(--weak);
  }
  .list {
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--line);
  }
  .item {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: calc(var(--control) + 8px);
    padding: 3px 5px 3px 8px;
    border-bottom: 1px solid var(--line);
  }
  .name {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .what {
    display: flex;
    align-items: baseline;
    gap: 8px;
  }
  .what > span {
    flex: none;
  }
  .what code {
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .when {
    flex: none;
    font-size: var(--t-s);
  }
  .add {
    max-width: 100%;
  }
</style>
