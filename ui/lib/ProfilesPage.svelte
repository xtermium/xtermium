<script lang="ts" module>
  /** The New profile form is wanted: its name field takes the keyboard (the title bar's menu). */
  const ask = $state({ fresh: false });
  export function newProfile() {
    ask.fresh = true;
    openSettings("profiles");
  }
</script>

<script lang="ts">
  // Settings › Profiles: the profiles on this computer (src/profiles.rs), made, renamed, coloured,
  // opened and deleted, and which one a plain start opens. Changes are kept at once.
  import { tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { COLORS, marked } from "./api";
  import { _ } from "./i18n.svelte";
  import Icon from "./Icon.svelte";
  import { loadProfiles, openProfile, profiles, type Profile } from "./profiles.svelte";
  import { openSettings } from "./Settings.svelte";
  import { toast } from "./state.svelte";

  loadProfiles();

  let error = $state("");
  let busy = $state(false);
  /** The row being renamed or deleted, and what is typed there. */
  let edit = $state<{ id: string; name: string; color: string } | null>(null);
  let del = $state<{ id: string; name: string; files: boolean } | null>(null);
  const blank = () => ({ name: "", color: "", folder: "", hasData: false, pass: "", again: "", show: false });
  let fresh = $state(blank());
  /** What stops the passphrase typed from being used; "" when nothing does (none is fine). */
  const passBad = $derived(
    fresh.hasData || (!fresh.pass && !fresh.again) ? "" : fresh.pass.length < 12 ? _("At least 12 characters.") : fresh.pass !== fresh.again ? _("The passphrases differ.") : "",
  );
  /** An opened row is closed again: the keyboard goes back to the button that opened it. */
  let list = $state<HTMLElement>();
  async function shut(id: string) {
    [edit, del] = [null, null];
    await tick();
    list?.querySelector<HTMLElement>(`[data-edit="${id}"]`)?.focus();
  }
  const same = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();

  /** Runs a change and reads the list again; whether it went well. */
  async function act(command: string, args: Record<string, unknown>): Promise<boolean> {
    [error, busy] = ["", true];
    try {
      await invoke(command, args);
      return true;
    } catch (e) {
      error = String(e);
      return false;
    } finally {
      busy = false;
      loadProfiles();
    }
  }
  const pick = () => invoke<string | null>("pick_path", { dirs: true, start: "" });

  async function save() {
    if (edit?.name.trim() && (await act("profile_edit", { ...edit }))) shut(edit.id);
  }
  async function remove() {
    const p = profiles.list.find((p) => p.id === del?.id);
    if (!del || !p || !same(del.name, p.name)) return;
    if (await act("profile_delete", { id: del.id, files: del.files })) {
      del = null;
      toast(_("Deleted the profile {name}.", { name: p.name }));
    }
  }
  async function find(p: Profile) {
    const folder = await pick();
    if (folder) await act("profile_find", { id: p.id, folder });
  }
  async function chooseFolder() {
    const folder = await pick();
    if (!folder) return;
    error = "";
    try {
      fresh.hasData = await invoke<boolean>("profile_folder", { folder });
      fresh.folder = folder;
    } catch (e) {
      error = String(e);
    }
  }
  async function create() {
    if (!fresh.name.trim() || passBad || busy) return;
    const { name, color, folder } = fresh;
    [error, busy] = ["", true];
    try {
      const id = await invoke<string>("profile_create", { name, color, folder, passphrase: fresh.hasData ? "" : fresh.pass });
      fresh = blank();
      await openProfile(id);
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }
</script>

{#snippet colours(now: string, set: (c: string) => void)}
  <div class="row" role="group" aria-label={_("Colour")}>
    <button class="swatch auto" class:selected={!now} aria-pressed={!now} title={_("No colour")} aria-label={_("No colour")} style:--c="var(--weak)" onclick={() => set("")}></button>
    {#each COLORS as c (c)}
      <button class="swatch" class:selected={now === c} aria-pressed={now === c} title={c} aria-label={_("Colour {c}", { c })} style:--c={c} onclick={() => set(c)}></button>
    {/each}
  </div>
{/snippet}

<p class="weak">
  {_("Each profile is a separate xtermium: its own sessions, workspaces, settings, account, lock and encryption key. Several can be open at once, each in its own window.")}
</p>
{#if profiles.error}<p class="error">{profiles.error}</p>{/if}
<div class="keys" bind:this={list}>
  {#each profiles.list as p (p.id)}
    <div class="row key" class:opened={edit?.id === p.id || del?.id === p.id}>
      <Icon name="identity" color={marked(edit?.id === p.id ? edit.color : p.color) || (p.id === profiles.current ? "var(--gold)" : "")} />
      {#if edit?.id === p.id}
        <input
          class="grow"
          bind:value={edit.name}
          maxlength="40"
          aria-label={_("New name")}
          {@attach (el) => (el.focus(), el.select())}
          onkeydown={(e) => {
            if (e.key === "Enter") save();
            if (e.key === "Escape") (e.stopPropagation(), shut(p.id));
          }}
        />
        <button disabled={!edit.name.trim() || busy} onclick={save}>{_("Save")}</button>
        <button class="flat" onclick={() => shut(p.id)}>{_("Cancel")}</button>
      {:else}
        <span class="grow" title={p.folder}>{p.name}</span>
        {#if p.id === profiles.current}
          <span class="weak">{_("this window")}</span>
        {:else if p.missing}
          <span class="warn">{_("Its folder isn't there")}</span>
          {#if p.elsewhere}<button class="flat" disabled={busy} onclick={() => find(p)}>{_("Find it…")}</button>{/if}
        {:else}
          <button class="flat" onclick={() => openProfile(p.id)}>{p.open ? _("Switch to it") : _("Open")}</button>
        {/if}
        <button class="flat icon-only" data-edit={p.id} title={_("Rename or colour")} aria-label={_("Rename or colour {name}", { name: p.name })} onclick={() => ((edit = { id: p.id, name: p.name, color: p.color }), (del = null))}><Icon name="edit" /></button>
        {#if p.id === "default"}
          <span class="slot"></span>
        {:else}
          <button
            class="flat icon-only"
            disabled={p.open}
            title={p.open ? _("To delete it, first choose Exit in its tray menu") : _("Delete it with everything in it")}
            aria-label={_("Delete {name}", { name: p.name })}
            onclick={() => ((del = del?.id === p.id ? null : { id: p.id, name: "", files: false }), (edit = null))}><Icon name="trash" /></button
          >
        {/if}
      {/if}
    </div>
    {#if edit?.id === p.id}
      <div class="more">{@render colours(edit.color, (c) => (edit!.color = c))}</div>
    {:else if del?.id === p.id}
      <div class="more">
        <p>
          {p.elsewhere
            ? _("Takes it off this list. Its folder stays: {folder}", { folder: p.folder })
            : _("Deletes its sessions, settings and everything else it keeps on this computer. This can't be undone. What it synced stays in its account.")}
        </p>
        {#if p.elsewhere && !p.missing}
          <label class="check"><input type="checkbox" bind:checked={del.files} />{_("Delete what xtermium keeps in that folder too. This can't be undone.")}</label>
        {/if}
        <div class="row">
          <input class="grow" bind:value={del.name} placeholder={_("Type {name} to delete it", { name: p.name })} aria-label={_("Type {name} to delete it", { name: p.name })} {@attach (el) => el.focus()} onkeydown={(e) => e.key === "Escape" && (e.stopPropagation(), shut(p.id))} />
          <button class="primary danger" disabled={!same(del.name, p.name) || busy} onclick={remove}>{_("Delete")}</button>
          <button class="flat" onclick={() => shut(p.id)}>{_("Cancel")}</button>
        </div>
      </div>
    {/if}
  {/each}
</div>
{#if profiles.list.length > 1}
  <div class="form start">
    <span>{_("When xtermium starts, open")}</span>
    <select value={profiles.start} onchange={(e) => act("profile_start", { id: e.currentTarget.value })}>
      {#each profiles.list as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
      <option value="last">{_("The one used last")}</option>
    </select>
  </div>
{/if}

<h3>{_("New profile")}</h3>
<div class="form">
  <span>{_("Name")}</span>
  <input
    bind:value={fresh.name}
    maxlength="40"
    placeholder={_("Work")}
    {@attach (el) => {
      if (ask.fresh) (el.scrollIntoView({ block: "center" }), el.focus(), (ask.fresh = false));
    }}
    onkeydown={(e) => e.key === "Enter" && create()}
  />
  <span>{_("Colour")}</span>
  {@render colours(fresh.color, (c) => (fresh.color = c))}
  <span>{_("Folder")}</span>
  <div class="row">
    <span class="grow path" title={fresh.folder}>{fresh.folder || _("Inside xtermium's data folder")}</span>
    {#if fresh.folder}<button class="flat" onclick={() => Object.assign(fresh, { folder: "", hasData: false })}>{_("Reset")}</button>{/if}
    <button onclick={chooseFolder}><Icon name="folder-open" />{_("Choose…")}</button>
  </div>
  {#if !fresh.hasData}
    <span>{_("Recovery passphrase")}</span>
    <div class="row">
      <input class="grow" type={fresh.show ? "text" : "password"} bind:value={fresh.pass} autocomplete="new-password" placeholder={_("Optional")} />
      <button class="flat icon-only" title={fresh.show ? _("Hide") : _("Show")} aria-label={fresh.show ? _("Hide passphrase") : _("Show passphrase")} onclick={() => (fresh.show = !fresh.show)}><Icon name={fresh.show ? "hide" : "show"} /></button>
    </div>
    {#if fresh.pass}
      <span>{_("Repeat it")}</span>
      <input type={fresh.show ? "text" : "password"} bind:value={fresh.again} autocomplete="new-password" onkeydown={(e) => e.key === "Enter" && create()} />
    {/if}
  {/if}
</div>
{#if fresh.hasData}
  <p class="weak">{_("That folder has xtermium's data already: the profile opens it as it is.")}</p>
{:else if passBad && fresh.pass}
  <p class="weak">{passBad}</p>
{:else}
  <p class="weak">{_("The passphrase opens the profile on a new computer, or if your system's keychain loses its key. You can set it later in its Security settings.")}</p>
{/if}
{#if error}<p class="error">{error}</p>{/if}
<div class="row">
  <button class="primary" disabled={!fresh.name.trim() || !!passBad || busy} onclick={create}>{#if busy}<Icon name="loader-alt" spin />{:else}<Icon name="plus" />{/if}{fresh.hasData ? _("Add and open") : _("Create and open")}</button>
</div>
<p class="weak">{_("Profiles' names and colours aren't encrypted: xtermium reads them before it has a key.")}</p>

<style>
  /* the list as Settings.svelte draws its own */
  .keys {
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--line);
  }
  .key {
    min-height: calc(var(--control) + 8px);
    padding: 5px 5px 5px 8px;
    border-bottom: 1px solid var(--line);
  }
  /* what a row opened to stands under it, inside the row's line */
  .key.opened {
    border-bottom: 0;
  }
  /* as wide as the names in it */
  .start select {
    justify-self: start;
    max-width: 100%;
  }
  /* the room Delete takes in the other rows, so the buttons line up */
  .slot {
    flex: none;
    width: calc(var(--icon) + 2 * var(--gap) + 2px);
  }
  .more {
    display: flex;
    flex-direction: column;
    gap: 5px;
    padding: 3px 5px 8px;
    /* under the name, past the icon */
    padding-inline-start: calc(8px + var(--icon) + var(--gap));
    border-bottom: 1px solid var(--line);
  }
  p {
    margin: 0;
  }
  .path {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--weak);
  }
</style>
