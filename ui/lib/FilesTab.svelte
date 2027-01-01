<script lang="ts">
  // A File transfer tab: this computer's files in one column and the server's in the other, each a
  // FileList with a number of its own (src/main.rs `files_tab`), and one Transfers list under both.
  // Drag between the columns, or F5, or the button between them, copies what is picked to the
  // other side. A pane too narrow for two columns shows one, with a switch.
  import { _ } from "./i18n.svelte";
  import { Channel, invoke } from "@tauri-apps/api/core";
  import { onDestroy, onMount } from "svelte";
  import type { Session } from "./api";
  import FileList, { type Snapshot } from "./FileList.svelte";
  import Icon from "./Icon.svelte";
  import SessionIcon from "./SessionIcon.svelte";
  import { lookOf, startTab } from "./state.svelte";
  import Transfers from "./Transfers.svelte";

  let {
    session,
    attach = 0,
    active = false,
    onid,
    onbusy,
    onfocus,
    onedit,
  }: {
    session: Session;
    /** The backend tab of a File transfer tab that moves here from another window. */
    attach?: number;
    active?: boolean;
    /** The backend tab is up: its number. */
    onid: (id: number) => void;
    /** How many transfers run or wait in the two columns, and the file name of the one writing straight over a file
     *  that was there (""): closing or connecting the tab again asks while there are any. */
    onbusy?: (working: number, over: string) => void;
    onfocus: () => void;
    /** Edit a file in a tab of its own: this computer's (no `on`), or the server's, read over this tab. */
    onedit?: (path: string, on: number | null) => void;
  } = $props();

  /** The tab is the server's column; `local` is this computer's. */
  let ids = $state<{ id: number; local: number } | null>(null);
  let error = $state("");
  let left = $state.raw<Snapshot | null>(null);
  let right = $state.raw<Snapshot | null>(null);
  /** The column that last had a click or the keyboard: where the button copies from. */
  let side = $state<"left" | "right">("left");
  let leftList = $state<FileList>();
  let rightList = $state<FileList>();
  /** The tab's width, to tell when one column has to do. */
  let width = $state(0);
  /** Two columns need this much (the dialogs' middle width). */
  const TWO = 610;
  const narrow = $derived(width > 0 && width < TWO);

  const how = $derived(session.kind.type === "files" ? session.kind.how : "sftp");
  const HOWS = { sftp: "SFTP", s3: "S3", ftp: "FTP" };
  /** Plain FTP, or S3 over http to a server that is not this computer: the column's head says so. */
  const plain = $derived(session.kind.type === "files" && ((session.kind.how === "ftp" && session.kind.tls === "none") || (session.kind.how === "s3" && plainHttp(session.kind.endpoint ?? ""))));
  function plainHttp(endpoint: string) {
    try {
      const u = new URL(endpoint.trim());
      return u.protocol === "http:" && !/^(localhost|127(\.\d+){3}|\[::1\])$/i.test(u.hostname);
    } catch {
      return false;
    }
  }

  let gone = false;
  /** The tab moves to another window: leaving this one doesn't end it. */
  let released = false;
  export function release(on = true) {
    released = on;
  }
  async function start() {
    try {
      let found: { id: number; local: number } | null = null;
      // One moving here from another window is attached to; if it is gone, it opens anew.
      const local = attach ? await invoke<number | null>("files_local", { id: attach }) : null;
      if (attach && local && (await invoke<boolean>("tab_attach", { id: attach, out: new Channel() }))) found = { id: attach, local };
      found ??= await startTab<{ id: number; local: number }>("files_tab", { session: $state.snapshot(session) });
      // Closed while starting: end it now (onDestroy found no id yet).
      if (gone) return void (!released && invoke("files_tab_close", { id: found.id }));
      ids = found;
      onid(found.id);
    } catch (e) {
      error = String(e);
    }
  }
  onMount(start);
  onDestroy(() => {
    gone = true;
    if (ids && !released) invoke("files_tab_close", { id: ids.id });
  });

  const live = $derived([...(left?.transfers ?? []), ...(right?.transfers ?? [])].filter((t) => t.ok === null));
  const working = $derived(live.length);
  const over = $derived(live.find((t) => t.over)?.label ?? "");
  $effect(() => onbusy?.(working, over));

  /** The columns that have something picked to copy, the one last used first. */
  const source = () => {
    const [a, b] = side === "left" ? [leftList, rightList] : [rightList, leftList];
    return a?.count() ? a : b?.count() ? b : undefined;
  };
  const sendable = $derived(!!ids && !!(leftList?.count() || rightList?.count()));
  /** Which way the button points: from the column it will copy out of. */
  const toRight = $derived(source() ? source() === leftList : side === "left");
</script>

{#snippet copy()}
  {@const way = toRight ? _("Copy the picked files to the server (F5)") : _("Copy the picked files to this computer (F5)")}
  <button class="icon-only copy" data-keys disabled={!sendable} title={way} aria-label={way} onclick={() => source()?.send()}>
    <Icon name={toRight ? "chevrons-right" : "chevrons-left"} />
  </button>
{/snippet}

<!-- Both columns are in the page all the time, so they hear their states; a narrow tab shows one of them. -->
<div class="tab" class:narrow bind:clientWidth={width} role="presentation" onpointerdowncapture={onfocus}>
  {#if error}
    <div class="error shut" role="alert">{error}</div>
  {:else if ids}
    {#if narrow}
      <div class="row switch">
        <div class="seg" role="group" aria-label={_("Show")}>
          <button class:selected={side === "left"} aria-pressed={side === "left"} onclick={() => (side = "left")}>{_("This computer")}</button>
          <button class:selected={side === "right"} aria-pressed={side === "right"} title={session.name} onclick={() => (side = "right")}>{session.name}</button>
        </div>
        <span class="grow"></span>
        {@render copy()}
      </div>
    {/if}
    <div class="columns">
      <section class:away={narrow && side !== "left"}>
        {#if !narrow}
          <div class="row head"><Icon name="laptop" /><h3 class="grow">{_("This computer")}</h3></div>
        {/if}
        <FileList
          bind:this={leftList}
          bind:snap={left}
          tab={ids.local}
          title={_("This computer")}
          how="local"
          other={ids.id}
          open
          onactive={() => (side = "left")}
          onedit={onedit && ((p) => onedit(p, null))}
        />
      </section>
      {#if !narrow}
        <div class="between">{@render copy()}</div>
      {/if}
      <section class:away={narrow && side !== "right"}>
        {#if !narrow}
          <div class="row head" title={session.name}>
            <SessionIcon icon={lookOf(session).icon} color={lookOf(session).color} size={13} />
            <h3 class="grow">{session.name}</h3>
            <span class="weak">{HOWS[how]}</span>
            {#if plain}<span class="warn">{_("Unencrypted")}</span>{/if}
          </div>
        {/if}
        {#if narrow && plain}<div class="row"><span class="warn">{_("Unencrypted")}</span></div>{/if}
        <FileList
          bind:this={rightList}
          bind:snap={right}
          tab={ids.id}
          title={session.name}
          {how}
          other={ids.local}
          open
          onactive={() => (side = "right")}
          onedit={onedit && ((p) => onedit(p, ids!.id))}
        />
      </section>
    </div>
    {#if left?.transfers.length || right?.transfers.length}
      <div class="jobs">
        <Transfers
          lists={[
            { of: ids.local, transfers: left?.transfers ?? [] },
            { of: ids.id, transfers: right?.transfers ?? [] },
          ]}
          onerror={(of, e) => {
            // Said on the list the job belongs to.
            if (of === ids?.local) left = left && { ...left, error: String(e) };
            else right = right && { ...right, error: String(e) };
          }}
        />
      </div>
    {/if}
  {:else}
    <div class="row"><Icon name="loader-alt" spin /> {_("opening…")}</div>
  {/if}
</div>

<style>
  .tab {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    padding: 8px;
    min-height: 0;
    overflow: hidden;
    background: rgba(var(--bg-rgb), var(--chrome-alpha));
  }
  .columns {
    flex: 1;
    display: flex;
    min-height: 0;
    gap: var(--gap);
  }
  section {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }
  section.away {
    display: none;
  }
  .head {
    flex: none;
    min-width: 0;
  }
  /* a long session name gives way in the switch, with an ellipsis, and the copy button stays in view */
  .switch {
    min-width: 0;
  }
  .switch .seg {
    flex-wrap: nowrap;
    min-width: 0;
  }
  .switch .seg button {
    /* (a flex button's text is no block to cut with an ellipsis) */
    display: block;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .switch .seg button:first-child {
    flex: none;
  }
  .head h3 {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* the button between the columns, level with their tools */
  .between {
    flex: none;
    display: flex;
    flex-direction: column;
    justify-content: center;
  }
  .jobs {
    flex: none;
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    padding-top: var(--gap);
    border-top: 1px solid var(--line);
  }
  .shut {
    padding: 8px;
  }
</style>
