<script lang="ts">
  import { _ } from "./i18n.svelte";
  import { onDestroy } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { GITHUB, HOMEPAGE, human, openUrl, type Update } from "./api";
  import Icon from "./Icon.svelte";
  import Logo from "./Logo.svelte";
  import { app, copyText } from "./state.svelte";
  // Settings › About: one panel, framed as a pane is, with the version, the update check, and links
  // to what's useful around xtermium.

  // A nightly build (main as it stood that night) also names its commit, and is checked against
  // the latest nightly instead (src/support.rs).
  type About = { version: string; build: number; kind: "debug" | "nightly" | "beta" | "release"; commit: string };
  const KINDS = { debug: _("debug build"), nightly: _("nightly"), beta: _("beta"), release: _("release") };
  let about = $state<About | null>(null);
  invoke<About>("about").then((a) => (about = a));

  let update = $state<{ busy: boolean; latest: Update | null; error: string }>({ busy: false, latest: null, error: "" });
  async function check() {
    Object.assign(update, { busy: true, error: "" });
    try {
      update.latest = await invoke<Update>("update_check");
    } catch (e) {
      update.error = String(e);
    }
    update.busy = false;
  }

  // xtermium updating itself (src/updater.rs): downloaded first, then put in place on your word.
  let own = $state<{ stage: "" | "loading" | "ready" | "installing"; done: number; total: number; error: string }>({ stage: "", done: 0, total: 0, error: "" });
  const heard = listen<{ done: number; total: number }>("update-progress", ({ payload }) => Object.assign(own, payload));
  onDestroy(() => void heard.then((f) => f()));
  async function download() {
    Object.assign(own, { stage: "loading", done: 0, total: 0, error: "" });
    await invoke("update_download").then(() => (own.stage = "ready")).catch((e) => Object.assign(own, { stage: "", error: String(e) }));
  }
  async function install() {
    Object.assign(own, { stage: "installing", error: "" });
    await invoke("update_install").catch((e) => Object.assign(own, { stage: "ready", error: String(e) }));
  }

  // The licences of the code xtermium is built from, in the system's viewer for text.
  let noticesError = $state("");
  /** What changed: the nightly's notes on a nightly build, every release's otherwise. */
  const changelog = $derived(about?.kind === "nightly" ? `${GITHUB}/releases/tag/nightly` : `${GITHUB}/releases`);
  /** Places worth a click, then the legal ones. */
  const LINKS = $derived([
    [_("Changelog"), "history", changelog],
    [_("Documentation"), "file", `${GITHUB}/wiki`],
    [_("Report a problem"), "error", `${GITHUB}/issues`],
    [_("Status"), "radio-circle-marked", "https://status.xtermium.com"],
    [_("Website"), "world", HOMEPAGE],
  ] as const);
  function notices() {
    noticesError = "";
    invoke("open_notices").catch((e) => (noticesError = String(e)));
  }
</script>

<div class="about">
  <div class="logo"><Logo /></div>
  <div class="version">
    {_("version {version}", { version: app.version })}
    {#if about}<span class="weak">{about.build ? _("build {build}", { build: about.build }) : ""} ({KINDS[about.kind]}{about.commit ? ` ${about.commit}` : ""})</span>{/if}
  </div>

  <div class="update">
    {#if update.latest?.newer}
      {@const u = update.latest}
      <div class="say">
        <strong>{_("xtermium {version} is out.", { version: u.version })}</strong>
        {#if u.keeper.by === "manager"}
          <span class="weak">{_("{name} keeps xtermium up to date here. Update it there:", { name: u.keeper.name })}</span>
          <div class="row"><code>{u.keeper.command}</code><button class="flat icon-only" title={_("Copy")} aria-label={_("Copy")} onclick={() => u.keeper.by === "manager" && copyText(u.keeper.command)}><Icon name="copy" /></button></div>
        {:else if u.keeper.by === "own"}
          <span class="weak">{_("Only a download signed by xtermium runs. Restarting ends open sessions; what you saved stays.")}</span>
          {#if own.stage === "loading"}
            <progress aria-label={_("Downloading…")} max={own.total || undefined} value={own.total ? own.done : undefined}></progress>
            <span class="weak">{own.total ? _("{done} of {total}", { done: human(own.done), total: human(own.total) }) : human(own.done)}</span>
          {:else if own.error}
            <span class="row error"><Icon name="x-circle" />{own.error}</span>
            <button class="link" onclick={() => openUrl(u.download ?? u.page)}>{_("Download for this computer")}</button>
          {/if}
        {:else}
          <span class="weak">{_("Updating is up to you: close xtermium, run the new installer, start it again. Your sessions and settings stay as they are.")}</span>
        {/if}
      </div>
      {#if u.keeper.by === "own"}
        {#if own.stage === "ready"}
          <button class="primary" onclick={install}><Icon name="refresh" />{_("Restart to update")}</button>
        {:else}
          <button class="primary" disabled={!!own.stage} onclick={download}><Icon name={own.stage ? "loader-alt" : "download"} spin={!!own.stage} />{own.stage === "installing" ? _("Updating…") : own.stage ? _("Downloading…") : _("Update now")}</button>
        {/if}
      {:else if u.keeper.by !== "manager"}
        <button class="primary" onclick={() => openUrl(u.download ?? u.page)}><Icon name="download" />{u.download ? _("Download for this computer") : _("Open the release")}</button>
      {/if}
    {:else}
      <div class="say">
        {#if update.latest}
          <strong>{about?.kind === "nightly" ? _("You have the latest nightly build.") : _("You have the latest release.")}</strong>
        {:else if update.error}
          <span class="row error"><Icon name="x-circle" />{update.error}</span>
        {/if}
        {#if app.settings}
          <label class="check"><input type="checkbox" bind:checked={app.settings.update_notify} />{_("Tell me when a new version is out")}</label>
        {/if}
      </div>
      <button class="primary" disabled={update.busy} onclick={check}><Icon name={update.busy ? "loader-alt" : "refresh"} spin={update.busy} />{_("Check for updates")}</button>
    {/if}
  </div>

  <div class="weak">{_("co-created with Claude by")} <button class="link" onclick={() => openUrl("https://github.com/xtonousou")}>xtonousou</button> · {_("Logo, logo animations, colours and design system by")} <button class="link" onclick={() => openUrl("https://github.com/dehawk202")}>dehawk</button></div>
  <nav class="links" aria-label={_("Links")}>
    {#each LINKS as [name, icon, url] (url)}<button class="flat" onclick={() => openUrl(url)}><Icon name={icon} />{name}</button>{/each}
  </nav>
  <nav class="links small" aria-label={_("Legal")}>
    <button class="flat" onclick={() => openUrl(`${HOMEPAGE}/privacy`)}>{_("Privacy")}</button>
    <button class="flat" onclick={() => openUrl(`${HOMEPAGE}/terms`)}>{_("Terms")}</button>
    <button class="flat" onclick={notices}>{_("Third-party notices")}</button>
    <span class="weak">Apache License 2.0</span>
  </nav>
  {#if noticesError}<span class="row error"><Icon name="x-circle" />{noticesError}</span>{/if}
</div>

<style>
  /* one panel, framed as a pane: the same line and corners (Settings › Appearance) */
  .about {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 13px;
    padding: 21px;
    border: 1px solid var(--line);
    border-radius: var(--r-window);
    /* solid, as a pane's own ground: what's behind the dialog doesn't show through the space */
    background: rgb(var(--panel-rgb));
    text-align: center;
  }
  .logo {
    width: 233px;
  }
  .version {
    margin-top: -8px;
    font-size: var(--t-l);
  }
  .version .weak {
    font-size: var(--t);
  }
  /* the update check, a card of its own: what's so on the left, what to do on the right */
  .update {
    display: flex;
    align-items: center;
    gap: 13px;
    width: min(100%, 610px);
    padding: 8px 13px;
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
    background: var(--raised);
    text-align: start;
  }
  .say {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }
  .update button.primary {
    flex: none;
  }
  .update progress {
    width: 100%;
  }
  .links {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    align-items: center;
    gap: 3px 8px;
  }
  .links button {
    gap: 5px;
    color: var(--weak);
  }
  .links button:hover {
    color: var(--fg);
  }
  .links.small {
    margin-top: -8px;
    font-size: var(--t-s);
  }
</style>
