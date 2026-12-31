<script lang="ts">
  // Export picked sessions and folders (nothing picked: everything) in one of the supported formats.
  import { _ } from "./i18n.svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { FORMATS, type Format } from "./api";
  import Icon from "./Icon.svelte";
  import Modal from "./Modal.svelte";
  import { app, inside, sessionId } from "./state.svelte";

  /** Session ids and folder paths; both empty for all the workspace's sessions. */
  let { sessions = [], folders = [], onclose }: { sessions?: string[]; folders?: string[]; onclose: () => void } = $props();

  let format = $state<Format>("xtermium");
  let pass = $state("");
  let again = $state("");
  let busy = $state(false);
  let error = $state("");

  const all = $derived(!sessions.length && !folders.length);
  const picked = $derived(app.store.session.filter((s) => all || sessions.includes(sessionId(s)) || folders.some((f) => inside(s.folder, f))));
  const count = $derived(picked.length);
  const folder = $derived(!sessions.length && folders.length === 1 ? folders[0] : "");
  const ok = $derived(format !== "xtermium" || (pass.length >= 8 && pass === again));
  // A whole sentence for all sessions: languages that put the verb last would start the title lowercase.
  const title = $derived(
    all
      ? _("Export all sessions")
      : folder
        ? _("Export {what}", { what: folder.split("/").pop()! })
        : sessions.length === 1 && !folders.length && picked[0]
          ? _("Export {what}", { what: picked[0].name })
          : _("Export {n} sessions", { n: count }),
  );

  async function save() {
    [busy, error] = [true, ""];
    try {
      const r = await invoke<[string, number] | null>("export_sessions", { format, sessions, folders, passphrase: pass });
      if (r) {
        const [where, skipped] = r;
        const done = _("Exported to {path}.", { path: where });
        app.status = skipped ? `${done} ${_("Left out {n} sessions: this format can't hold their type.", { n: skipped })}` : done;
        onclose();
      }
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }
</script>

<Modal {title} width={610} {onclose}>
  <p>
    {#if all}{_("{n} sessions, with folders, tags and tunnels.", { n: count })}{:else if folder}{_("{n} sessions in this folder and its subfolders.", { n: count })}{/if}
    <!-- The .xtermium file is the one format that carries logins (Store::pick). -->
    {format === "xtermium" ? _("Shared logins go along, with their passwords.") : _("Passwords are never included.")}
  </p>
  <div class="formats">
    {#each FORMATS as f (f.id)}
      <label class="check format" class:on={format === f.id}>
        <input type="radio" bind:group={format} value={f.id} />
        <span><strong>{_(f.name)}</strong><span class="weak">{_(f.note)}</span></span>
      </label>
    {/each}
  </div>
  {#if format === "xtermium"}
    <div class="form">
      <span>{_("Passphrase")}</span>
      <input type="password" bind:value={pass} autocomplete="new-password" />
      <span>{_("Repeat it")}</span>
      <input type="password" bind:value={again} autocomplete="new-password" onkeydown={(e) => e.key === "Enter" && ok && save()} />
    </div>
    {#if pass && pass.length < 8}<p class="weak">{_("Use at least 8 characters.")}</p>{:else if again && pass !== again}<p class="weak">{_("The passphrases differ.")}</p>{/if}
  {:else}
    <p class="weak">{_("This file isn't encrypted: host names, users and key paths are readable by anyone who gets it.")}</p>
  {/if}
  {#if error}<p class="error">{error}</p>{/if}
  <div class="row">
    <button class="primary" disabled={!ok || busy || !count} onclick={save}>{#if busy}<Icon name="loader-alt" spin />{/if}<Icon name="download" />{_("Export…")}</button>
    <button onclick={onclose}>{_("Cancel")}</button>
  </div>
</Modal>

<style>
  p {
    margin: 0;
  }
  .formats {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }
  .format {
    align-items: flex-start;
    padding: 5px 8px;
    border: 1px solid var(--line);
    border-radius: var(--r-control);
  }
  .format input {
    margin-top: 3px;
  }
  .format.on {
    border-color: var(--picked-line);
    background: var(--picked);
  }
  .format > span {
    display: flex;
    flex-direction: column;
  }
</style>
