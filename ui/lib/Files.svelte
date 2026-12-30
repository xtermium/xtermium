<script lang="ts">
  // File panel for a tab on screen: SFTP for SSH tabs (and VNC tabs, over an SSH connection of
  // their own to the desktop's host), the Windows host's shares (SMB) for RDP tabs, or SFTP there too. The list itself
  // is FileList.svelte; this opens the way to the files and keeps the Transfers under it. An RDP
  // tab's panel connects as the desktop's login once that's in (Settings > Defaults, or the
  // session's own choice), else after the user picks the account: the RDP login or another one.
  import { _ } from "./i18n.svelte";
  import { untrack } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { host, type Session } from "./api";
  import FileList, { type Snapshot } from "./FileList.svelte";
  import Icon from "./Icon.svelte";
  import SessionIcon from "./SessionIcon.svelte";
  import { app, lookOf } from "./state.svelte";
  import Transfers from "./Transfers.svelte";

  /** `rdp.connected`: the desktop is up, so its login is known. `cwd`: the shell's folder as the
   *  terminal reports it (OSC 7; "" when it doesn't), followed as it changes. */
  let {
    tab,
    session,
    rdp,
    cwd = "",
    bring = null,
    onbrought,
    onedit,
  }: { tab: number; session: Session; rdp: { host: string; user: string; connected: boolean } | null; cwd?: string; /** Files given to the tab's desktop, to upload (FileList.svelte). */ bring?: string[] | null; onbrought?: () => void; /** Edit this file of the server in a tab. */ onedit: (path: string) => void } = $props();

  /** Raw: each event replaces it whole (ten a second during a transfer), nothing edits it. */
  let snap = $state.raw<Snapshot | null>(null);
  /** RDP: false while the account is being picked. */
  let opened = $state(true);
  let login = $state({ who: "rdp", user: "", password: "", error: "" });
  /** Said on the panel, as the server's own errors are. */
  const problem = (e: unknown) => void (snap = snap && { ...snap, error: String(e) });
  const failed = (e: unknown) => (snap = { tab, connected: false, cwd: "", entries: [], error: String(e), transfers: [], listing: false, bin: false, more: false, cannot: [], buckets: false, hidden: 0 });

  /** How the files travel (src/main.rs `how`): the session's own way (SFTP for SSH and VNC, the
   *  shared folders over SMB for RDP; its settings can say another, or none at all), or what the
   *  switch here chose for this tab. */
  let how = $state<"sftp" | "smb" | "off">(untrack(() => (session.kind.type === "rdp" ? "smb" : "sftp")));
  /** `how` and `opened` are the tab's own answers by now, not the guesses above. */
  let known = $state(false);
  /** SSH and RDP tabs can go either way. */
  const either = $derived(session.kind.type === "ssh" || session.kind.type === "rdp");
  const where = $derived("host" in session.kind ? session.kind.host : "");
  $effect(() => {
    snap = null;
    invoke<typeof how>("files_how", { id: tab })
      .then((h) => (how = h))
      .catch(() => {})
      .then(() => invoke<boolean>("files_open", { id: tab }))
      .then((ok) => ((opened = ok), (known = true)), failed);
  });
  /** The other way, for this tab from now on: what was open is let go and the panel signs in again. */
  async function use(method: "sftp" | "smb") {
    if (method === how) return;
    try {
      await invoke("files_use", { id: tab, method });
      // (An RDP tab signs in anew: until then nothing may be sent this way.)
      if (rdp) opened = false;
      [how, snap, tried, login.error] = [method, null, false, ""];
      // An SSH tab's shared folders have no login to borrow: the account is asked for.
      login.who = method === "smb" && rdp ? "rdp" : "other";
      if (method === "sftp" && rdp && !login.user) login.user = rdp.user.split("\\").pop() ?? "";
      opened = await invoke<boolean>("files_open", { id: tab });
    } catch (e) {
      problem(e);
    }
  }

  /** The session turned its file transfer off (its settings): the panel says so. */
  const off = $derived(how === "off");
  /** Open the shares with the desktop's login without asking, once (a failure shows the picker). */
  const auto = $derived(session.kind.type === "rdp" && how === "smb" && (session.kind.smb_login ?? app.settings?.smb_auto_login ?? true));
  let tried = false;
  $effect(() => {
    if (rdp?.connected && !opened && auto && !tried) {
      tried = true;
      login.who = "rdp";
      connect();
    }
  });

  /** Files given to an RDP desktop whose clipboard takes none (Rdp.svelte `takesFiles`) go over SFTP, as
   *  the desktop's login: its shared folders are Windows' way, and those servers aren't Windows. */
  const overSftp = $derived(!rdp || (known && how === "sftp" && opened));
  $effect(() => {
    if (bring?.length && rdp?.connected && known && !off) untrack(sftp);
  });
  async function sftp() {
    if (how !== "sftp") await use("sftp");
    login.user ||= rdp?.user.split("\\").pop() ?? "";
    if (how === "sftp" && !opened && login.user) await connect();
  }

  async function connect() {
    const other = login.who === "other" || !rdp;
    try {
      if (how === "sftp") await invoke("sftp_connect", { id: tab, user: login.user });
      else await invoke("smb_connect", { id: tab, user: other ? login.user : null, password: other ? login.password : "" });
      [opened, snap, login.password, login.error] = [true, null, "", ""];
    } catch (e) {
      login.error = String(e);
    }
  }
</script>

<section>
  <div class="row">
    <Icon name="folder-open" />
    <h3 class="grow">{_("Files on {host}", { host: where })}</h3>
    {#if either && !off}
      <div class="seg" role="group" title={_("How the files travel, for this tab. The session's settings choose what it starts with.")} aria-label={_("How the files travel, for this tab. The session's settings choose what it starts with.")}>
        <button class:selected={how === "sftp"} aria-pressed={how === "sftp"} onclick={() => use("sftp")}>SFTP</button>
        <button class:selected={how === "smb"} aria-pressed={how === "smb"} onclick={() => use("smb")}>SMB</button>
      </div>
    {/if}
  </div>
  {#if off}
    <p class="weak">{_("File transfer is off for this session: its settings turn it back on.")}</p>
  {:else if how === "sftp" && rdp && !opened}
    <p>{_("Browse the files on {host} over SFTP (SSH, port 22). The host key and the password are asked for as for an SSH session.", { host: where })}</p>
    <input bind:value={login.user} placeholder={_("user")} aria-label={_("User")} {@attach (el) => el.focus()} onkeydown={(e) => e.key === "Enter" && login.user && connect()} />
    {#if login.error}<div class="error" role="alert">{login.error}</div>{/if}
    <div class="row"><button class="primary" disabled={!login.user} onclick={connect}>{_("Connect")}</button></div>
  {:else if how === "smb" && !opened}
    <p>{_("Browse the shared folders on {host} (SMB, port 445).", { host: where })}</p>
    {#if rdp}
      <div class="col">
        <label class="check"><input type="radio" bind:group={login.who} value="rdp" />{_("As the remote desktop login")}{rdp.user ? ` (${rdp.user})` : ""}</label>
        <label class="check"><input type="radio" bind:group={login.who} value="other" />{_("As another account")}</label>
      </div>
    {/if}
    {#if login.who === "other" || !rdp}
      <input bind:value={login.user} placeholder={"DOMAIN\\user"} aria-label={_("User")} {@attach (el) => el.focus()} />
      <input type="password" bind:value={login.password} placeholder={_("password")} aria-label={_("Password")} onkeydown={(e) => e.key === "Enter" && login.user && connect()} />
    {/if}
    {#if login.error}<div class="error" role="alert">{login.error}</div>{/if}
    <div class="row"><button class="primary" disabled={(login.who === "other" || !rdp) && !login.user} onclick={connect}>{_("Connect")}</button></div>
  {/if}
  <!-- Always here, so it hears the first state; shown unless a login or the off notice is. -->
  <FileList {tab} title={_("Files")} how={how === "off" ? "sftp" : how} {cwd} bring={overSftp ? bring : null} {onbrought} bind:snap hidden={off || !opened} {onedit} onreauth={how === "smb" || rdp ? () => (opened = false) : undefined} />
  {#if !off && opened && snap?.connected && snap.transfers.length}
    <Transfers lists={[{ of: tab, transfers: snap.transfers }]} onerror={(_of, e) => problem(e)} />
  {/if}
  <footer class="who row" title={session.name}>
    <SessionIcon icon={lookOf(session).icon} color={lookOf(session).color} size={13} />{session.name}<span class="weak">{host(session.kind)}</span>
  </footer>
</section>

<style>
  section {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    padding: 8px 8px 0;
    min-height: 0;
    overflow: hidden;
  }
  /* panels stacked for several sessions */
  section:not(:first-child) {
    border-top: 1px solid var(--line);
  }
  .who {
    flex: none;
    gap: var(--gap);
    height: var(--row);
    margin: auto -8px 0;
    padding: 0 8px;
    font-size: var(--t-s);
    border-top: 1px solid var(--line);
    white-space: nowrap;
    overflow: hidden;
  }
  .col {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }
  p {
    margin: 0;
  }
</style>
