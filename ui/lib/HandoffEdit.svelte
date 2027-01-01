<script lang="ts" module>
  // Editing a handoff note. The dialog is the window's, not the panel's: that one goes as soon as
  // another kind of tab has the focus (an assistant may open one), and what was typed with it.
  import type { Handoff } from "./handoffs";
  type Edit = { id: string; title: string; text: string; to: string; error: string };
  let editing = $state<Edit | null>(null);
  /** The note as it was when its form opened. */
  let was = "";
  const typed = (e: Edit) => JSON.stringify([e.title, e.text, e.to]);
  export function editHandoff(h: Handoff) {
    editing = { id: h.id, title: h.title, text: h.text, to: h.to, error: "" };
    was = typed(editing);
  }
</script>

<script lang="ts">
  import { untrack } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { _ } from "./i18n.svelte";
  import { AGENTS } from "./api";
  import Discard from "./Discard.svelte";
  import Modal from "./Modal.svelte";
  import { lock } from "./state.svelte";

  let discarding = $state(false);
  const drop = () => ([editing, discarding] = [null, false]);
  /** Closing with changes asks first. */
  const close = () => (editing && typed(editing) !== was ? (discarding = true) : drop());

  // Sealed, a note that is only being read leaves the page; of one that was changed, what it was before does.
  $effect(() => {
    if (lock.sealed) untrack(() => editing && (typed(editing) === was ? drop() : (was = "")));
  });

  async function save() {
    if (!editing) return;
    const { id, title, text, to } = editing;
    try {
      await invoke("handoff_edit", { id, title, text, to });
      editing = null;
    } catch (e) {
      if (editing) editing.error = String(e);
    }
  }
</script>

{#if editing}
  {@const e = editing}
  <Modal title={_("Edit the handoff")} width={610} onclose={close}>
    <label class="col">{_("Title")}<input bind:value={e.title} maxlength="200" {@attach (el) => el.focus()} /></label>
    <label class="col">{_("Text")}<textarea class="mono" rows="13" bind:value={e.text}></textarea></label>
    <label class="col"
      >{_("For")}
      <select bind:value={e.to}>
        <option value="">{_("Anyone")}</option>
        {#each AGENTS.filter(([t]) => t !== "custom") as [t, name] (t)}<option value={t}>{name}</option>{/each}
        {#if e.to && !AGENTS.some(([t]) => t === e.to)}<option value={e.to}>{e.to}</option>{/if}
      </select>
    </label>
    {#if e.error}<p class="error" role="alert">{e.error}</p>{/if}
    <div class="row">
      <button class="primary" disabled={!e.title.trim() || !e.text.trim()} onclick={save}>{_("Save")}</button>
      <button onclick={close}>{_("Cancel")}</button>
    </div>
  </Modal>
  {#if discarding}<Discard ondiscard={drop} onkeep={() => (discarding = false)} />{/if}
{/if}

<style>
  .col {
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 3px;
  }
  .col select {
    align-self: flex-start;
  }
</style>
