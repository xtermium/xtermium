<script lang="ts">
  // Asked when a form with changes is closed: a stray Escape mustn't lose what was typed.
  import { _ } from "./i18n.svelte";
  import Modal from "./Modal.svelte";

  let { ondiscard, onkeep }: { ondiscard: () => void; onkeep: () => void } = $props();
</script>

<!-- Escape (or ×) keeps editing; so does Enter, which lands on Keep editing. -->
<Modal title={_("Discard changes?")} width={377} onclose={onkeep}>
  <p>{_("What you changed isn't saved.")}</p>
  <div class="row">
    <button class="primary danger" onclick={ondiscard}>{_("Discard")}</button>
    <button {@attach (el) => el.focus()} onclick={onkeep}>{_("Keep editing")}</button>
  </div>
</Modal>
