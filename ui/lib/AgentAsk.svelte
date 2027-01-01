<script lang="ts">
  // "Ask first" (src/agent_guard.rs): an assistant or script waits for a yes before it acts. The
  // question says who it calls itself, where it would act, and all of what it would do.
  import { _ } from "./i18n.svelte";
  import { onDestroy } from "svelte";
  import { AGENT_DOES, type AgentAnswer, type AgentQuestion } from "./api";
  import Modal from "./Modal.svelte";
  import { calm, questionKey } from "./unasked";

  let { q, onanswer }: { q: AgentQuestion; onanswer: (a: AgentAnswer) => void } = $props();

  // The question can come up under someone's typing, so it takes no key at first, and typing on
  // starts that wait again: only after a second without a key does it listen. Then Deny has the
  // keyboard, and the buttons that say yes are more than one Tab away from it, as a Tab and an
  // Enter may be the end of a command.
  let ready = $state(false);
  let deny = $state<HTMLButtonElement>();
  const keys = calm(
    questionKey,
    (on) => (ready = on),
    () => deny?.focus(),
  );

  let left = $state(0);
  const count = () => (left = Math.max(0, Math.round((q.until - Date.now()) / 1000)));
  count();
  const clock = setInterval(count, 1000);
  onDestroy(() => (clearInterval(clock), keys.stop()));

  const lines = $derived(q.what.split("\n").length);

  /** How long the yes holds. The one that gives least is picked, and it's the person's to widen. */
  let scope = $state<Exclude<AgentAnswer, "deny">>("once");
  const does = $derived(q.once && q.tool === "container" ? _("Stop or restart a container") : AGENT_DOES[q.tool] ? _(AGENT_DOES[q.tool]) : q.tool);
  const scopes = $derived<[typeof scope, string][]>([
    ["once", _("This time")],
    ...(q.once ? [] : q.tab ? [["tab", q.targets.length > 1 ? _("Until these tabs close") : _("Until this tab closes")] as [typeof scope, string]] : []),
    ...(q.once || !q.what ? [] : [["same", _("Always, for exactly this")] as [typeof scope, string]]),
    ...(q.once ? [] : [["always", _("Always, for any “{what}” there", { what: does })] as [typeof scope, string]]),
  ]);
</script>

<svelte:window onkeydowncapture={keys.key} />

<Modal title={_("Allow this?")} width={610} onclose={() => ready && onanswer("deny")}>
  {#snippet foot()}
    <button class="primary" disabled={!ready} onclick={() => onanswer(scope)}>{scope === "once" ? _("Allow once") : scope === "tab" ? _("Allow") : _("Always allow")}</button>
    <button bind:this={deny} data-enter {@attach (el) => el.focus()} onclick={() => onanswer("deny")}>{_("Deny")}</button>
    <span class="weak left">{_("Denied automatically in {n} s", { n: left })}</span>
  {/snippet}
  <div class="form">
    <span>{_("Who")}</span><b>{_(q.who)}</b>
    <span>{_("Where")}</span>
    <div class="col">
      {#each q.targets as t, i (i)}
        <span>{#if t.name || !t.host}<b>{t.name || _("xtermium itself")}</b>{/if} {#if t.host && t.host !== t.name}<code>{t.host}</code>{/if}</span>
      {/each}
    </div>
    <span>{_("Wants to")}</span><b>{does}</b>
  </div>
  {#if q.what}
    <!-- Left to right, character by character as it runs: letters of right-to-left scripts would
         otherwise change places with what's around them. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (it scrolls by the keyboard) -->
    <pre tabindex="0">{q.what}</pre>
    {#if lines > 10}<p class="warn">{_("{n} lines: scroll to read them all.", { n: lines })}</p>{/if}
  {/if}
  <fieldset>
    <legend class="weak">{_("Allow it")}</legend>
    {#each scopes as [id, label] (id)}
      <label class="check"><input type="radio" name="scope" value={id} disabled={!ready} bind:group={scope} />{label}</label>
    {/each}
  </fieldset>
  {#if q.once}
    <p class="weak">{q.tool === "container" ? _("xtermium always asks you before it stops or restarts a container, whatever Settings › Permissions says.") : _("A place's own program runs when its list is read, so xtermium asks you each time one is saved, whatever was allowed before.")}</p>
  {:else if scope === "same" || scope === "always"}
    <p class="weak">{_("xtermium won't ask about this again, for any assistant. You can undo it in Settings › Permissions.")}</p>
  {:else}
    <p class="weak">{_("The assistant gives this name itself, and xtermium can't check it. Settings › Permissions sets what needs your answer.")}</p>
  {/if}
</Modal>

<style>
  p {
    margin: 0;
  }
  .col {
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: calc(var(--row) * 6);
    overflow-y: auto;
    overflow-wrap: anywhere;
    user-select: text;
  }
  b {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  pre {
    flex-shrink: 0;
    margin: 0;
    padding: 8px 13px;
    max-height: calc(var(--row) * 11);
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    direction: ltr;
    unicode-bidi: bidi-override;
    text-align: left;
    font-family: var(--mono);
    font-size: var(--t-s);
    border-radius: var(--r-control);
    background: rgba(var(--deep-rgb), 1);
    user-select: text;
  }
  fieldset {
    display: flex;
    flex-direction: column;
    gap: 5px;
    margin: 0;
    padding: 0;
    border: 0;
  }
  legend {
    padding: 0;
    margin-block-end: 5px;
  }
  .left {
    margin-inline-start: auto;
    font-variant-numeric: tabular-nums;
  }
</style>
