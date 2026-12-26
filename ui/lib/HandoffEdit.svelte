<script lang="ts" module>
  // Editing a handoff note. The dialog is the window's, not the panel's: that one goes as soon as
  // another kind of tab has the focus (an assistant may open one), and what was typed with it.
  import type { Handoff } from "./handoffs";
  let editing = $state<{ id: string; title: string; text: string; to: string; error: string } | null>(null);
  export function editHandoff(h: Handoff) {
    editing = { id: h.id, title: h.title, text: h.text, to: h.to, error: "" };
  }
</script>

<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { _ } from "./i18n.svelte";
  import { AGENTS } from "./api";
  import Modal from "./Modal.svelte";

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
  <Modal title={_("Edit the handoff")} width={610} onclose={() => (editing = null)}>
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
      <button onclick={() => (editing = null)}>{_("Cancel")}</button>
    </div>
  </Modal>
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
