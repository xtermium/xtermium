<script lang="ts">
  // The field of a saved password. The page never has the password itself, only its mark (src/shown.rs):
  // the field says one is set, takes a new one typed over it, copies it by the backend and takes it away.
  import { _ } from "./i18n.svelte";
  import Icon from "./Icon.svelte";
  import { copySecret } from "./state.svelte";
  import { isMark } from "./store";

  let {
    value = $bindable(),
    label,
    placeholder = "",
    late = false,
    onset,
  }: {
    value: string;
    /** Its name for screen readers, where no label beside it says it. */
    label?: string;
    placeholder?: string;
    /** Saved as it changes (Settings): a typed one counts on Enter or when the field is left, not letter by letter. */
    late?: boolean;
    /** Stores a new value, "" when it is taken away, in place of `value`. */
    onset?: (value: string) => void;
  } = $props();

  /** What is typed, until it is the value; the mark that was there comes back when it's emptied again. */
  let typed = $state("");
  let show = $state(false);
  let kept = "";
  const set = $derived(isMark(value));
  $effect(() => {
    if (!isMark(value)) return;
    // Stored: what was typed goes.
    kept = value;
    typed = "";
    show = false;
  });

  function give(next: string) {
    if (!onset) return void (value = next);
    onset(next);
    [typed, show] = ["", false];
  }
  function input() {
    if (!late) give(typed || kept);
  }
  function done() {
    if (late && typed) give(typed);
  }
  function remove() {
    kept = typed = "";
    give("");
  }
</script>

<div class="row grow">
  <input
    class="grow"
    type={show ? "text" : "password"}
    bind:value={typed}
    placeholder={set ? _("Set. Type a new one to change it") : placeholder}
    autocomplete="off"
    aria-label={label}
    oninput={input}
    onchange={done}
  />
  {#if typed}
    <button type="button" class="flat icon-only" title={show ? _("Hide") : _("Show")} aria-label={show ? _("Hide") : _("Show")} onclick={() => (show = !show)}><Icon name={show ? "hide" : "show"} /></button>
  {:else if set}
    <button type="button" class="flat icon-only" title={_("Copy")} aria-label={_("Copy the password")} onclick={() => copySecret(value)}><Icon name="copy" /></button>
    <button type="button" class="flat icon-only" title={_("Remove")} aria-label={_("Remove the password")} onclick={remove}><Icon name="trash" /></button>
  {/if}
</div>

<style>
  .grow {
    min-width: 0;
  }
</style>
