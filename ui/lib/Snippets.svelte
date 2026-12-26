<script lang="ts">
  // Saved commands: run one in the focused terminal (and every ticked tab with broadcast on),
  // add, edit, delete. They live with the sessions, so sync carries them.
  import { untrack } from "svelte";
  import { _ } from "./i18n.svelte";
  import { placeholders, score } from "./actions";
  import { keyParts } from "./keys";
  import type { Snippet } from "./api";
  import Discard from "./Discard.svelte";
  import Icon from "./Icon.svelte";
  import Keys from "./Keys.svelte";
  import Modal from "./Modal.svelte";
  import { putBack } from "./pick";
  import { app, saveStore, toast } from "./state.svelte";

  let {
    target,
    broadcast,
    onrun,
    onclose,
    start = null,
  }: {
    /** The tab a snippet would run in; "" when no terminal is focused. */
    target: string;
    broadcast: boolean;
    onrun: (s: Snippet) => void;
    onclose: () => void;
    /** The snippet whose form is open at first. */
    start?: number | null;
  } = $props();

  let filter = $state("");
  /** The snippet being edited, and as it `was`, or null for a new one. */
  let editing = $state<{ was: Snippet | null; s: Snippet } | null>(null);
  const edit = (s: Snippet) => (editing = { was: $state.snapshot(s), s: $state.snapshot(s) });
  /** The form was left with changes, by Cancel or (`all`) by closing the whole dialog: asked about first. */
  let discarding = $state<{ all: boolean } | null>(null);
  function leave(all: boolean) {
    const blank: Snippet = { name: "", text: "", run: true };
    if (editing && JSON.stringify($state.snapshot(editing.s)) !== JSON.stringify(editing.was ?? blank)) return void (discarding = { all });
    drop(all);
  }
  function drop(all: boolean) {
    [editing, discarding] = [null, null];
    if (all) onclose();
  }
  untrack(() => start !== null && app.store.snippet[start] && edit(app.store.snippet[start]));

  const shown = $derived(
    app.store.snippet
      .map((s, i) => [s, i] as const)
      .filter(([s]) => !filter.trim() || score(filter, `${s.name} ${s.text}`) >= 0),
  );

  const problem = $derived.by(() => {
    if (!editing) return "";
    if (!editing.s.text.trim()) return _("Write the command to type.");
    const name = editing.s.name.trim();
    if (app.store.snippet.some((s) => s.name === name && s.name !== editing!.was?.name)) return _("Another snippet has that name.");
    return "";
  });

  function save() {
    if (!editing || problem) return;
    const s = $state.snapshot(editing.s);
    const was = JSON.stringify(editing.was);
    putBack(app.store.snippet, s, editing.was === null ? null : (x) => JSON.stringify($state.snapshot(x)) === was);
    saveStore();
    editing = null;
  }

  /** Deletes a snippet at once, with Undo for a while, as a session's delete. */
  function remove(i: number) {
    const [gone] = app.store.snippet.splice(i, 1);
    saveStore();
    toast(_("Deleted {name}.", { name: gone.name || gone.text.split("\n")[0] }), {
      label: _("Undo"),
      run: () => {
        app.store.snippet.splice(Math.min(i, app.store.snippet.length), 0, gone);
        saveStore();
      },
    });
  }
</script>

<Modal title={_("Snippets")} width={610} onclose={() => leave(true)}>
  {#if editing}
    <div class="form">
      <span>{_("Name")}</span>
      <input bind:value={editing.s.name} placeholder={_("e.g. Disk usage")} {@attach (el) => el.focus()} />
      <span>{_("Command")}</span>
      <textarea class="code" rows="5" bind:value={editing.s.text} placeholder={"df -h\nsudo journalctl -u {{service}} -n 50"} spellcheck="false"></textarea>
      <span></span>
      <label class="check"><input type="checkbox" bind:checked={editing.s.run} /><span><Keys bare text={_("Press Enter at the end (runs it)")} /></span></label>
    </div>
    <!-- Markup in translated text: the locale files ship with the app. -->
    <p class="weak">{@html keyParts(_("Each line is typed and ends with Enter. Write <code>{{name}}</code> for a value to ask for when it runs."), true).map((p, i) => (i % 2 ? `<kbd>${p}</kbd>` : p)).join("")}</p>
    <div class="row">
      <button class="primary" disabled={!!problem} onclick={save}>{_("Save")}</button>
      <button onclick={() => leave(false)}>{_("Cancel")}</button>
      {#if problem}<span class="weak">{problem}</span>{/if}
    </div>
  {:else}
    <div class="row">
      <!-- Enter runs the first snippet shown, as its Run button would; the key itself goes no
           further, or it would reach the terminal that takes the keyboard back. -->
      <input
        class="grow"
        bind:value={filter}
        placeholder={_("Filter")}
        {@attach (el) => el.focus()}
        onkeydown={(e) => e.key === "Enter" && target && shown.length && (e.preventDefault(), onrun(shown[0][0]))}
      />
      <button class="primary" onclick={() => (editing = { was: null, s: { name: "", text: "", run: true } })}><Icon name="plus" />{_("New snippet")}</button>
    </div>
    <p class="weak">
      {#if !target}{_("Focus a terminal tab to run a snippet in it.")}
      {:else if broadcast}{_("Runs in every ticked tab (broadcast is on).")}
      {:else}{_("Runs in {tab}.", { tab: target })}{/if}
    </p>
    <div class="list">
      {#each shown as [s, i] (i)}
        <div class="item" class:first={filter.trim() && target && i === shown[0][1]}>
          <div class="what">
            <strong>{s.name}</strong>
            <code class="weak" title={s.text}>{s.text.replaceAll("\n", " ⏎ ")}{s.run ? " ⏎" : ""}</code>
          </div>
          <button class="primary" disabled={!target} title={placeholders(s.text).length ? _("Asks for its values, then runs") : _("Type it into the terminal")} onclick={() => onrun(s)}>
            <Icon name="play" />{_("Run")}
          </button>
          <button class="flat icon-only" title={_("Edit")} aria-label={_("Edit {name}", { name: s.name || s.text })} onclick={() => edit(s)}><Icon name="edit" /></button>
          <button class="flat icon-only" title={_("Delete")} aria-label={_("Delete {name}", { name: s.name || s.text })} onclick={() => remove(i)}><Icon name="trash" /></button>
        </div>
      {:else}
        <p class="weak none">{app.store.snippet.length ? _("Nothing matches.") : _("No snippets yet. Save the commands you type often.")}</p>
      {/each}
    </div>
  {/if}
</Modal>
{#if discarding}
  {@const all = discarding.all}
  <Discard ondiscard={() => drop(all)} onkeep={() => (discarding = null)} />
{/if}

<style>
  .code {
    font-family: var(--mono);
    font-size: var(--t-s);
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: 420px;
    overflow-y: auto;
  }
  .item {
    display: flex;
    align-items: center;
    gap: var(--gap);
    padding: 5px 5px;
    border-radius: var(--r-control);
  }
  .item:hover,
  .item.first {
    background: var(--raised);
  }
  .what {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .what code {
    font-family: var(--mono);
    font-size: var(--t-s);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .none {
    padding: 8px 5px;
  }
</style>
