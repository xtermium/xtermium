<script lang="ts">
  // A sentence with the keys it names drawn as key caps (keys.ts). `bare` for one that names keys
  // alone, like "press Enter".
  import { keyParts } from "./keys";
  let { text, bare = false }: { text: string; bare?: boolean } = $props();
</script>

{#each keyParts(text, bare) as part, i (i)}{#if i % 2}<kbd>{part}</kbd>{:else}{part}{/if}{/each}
