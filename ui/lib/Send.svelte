<script lang="ts">
  // The "Send and receive files" window: pick what to send and give the passcode out, or type one to
  // receive, and every transfer going on with what to do with it. The backend (src/send.rs) does the
  // work and goes on while this is closed; what is drawn here is its `send` event, in `app.sends`.
  import { invoke } from "@tauri-apps/api/core";
  import { downloadDir } from "@tauri-apps/api/path";
  import { _, N_ } from "./i18n.svelte";
  import { human, openUrl, type SendView } from "./api";
  import { clock, passcode, PASSCODE_LENGTH } from "./coop";
  import CoopPic from "./CoopPic.svelte";
  import Icon from "./Icon.svelte";
  import Modal from "./Modal.svelte";
  import PathInput from "./PathInput.svelte";
  import { app, CHECKOUT, copyText, failed, loadAccount, sendFiles, sendOver } from "./state.svelte";

  let { intent, onclose }: { /** What it was opened for: "receive" starts at the passcode. */ intent: "send" | "receive"; onclose: () => void } = $props();

  const signedIn = $derived(!!app.settings?.sync_token);
  const noPro = $derived(app.sync.needsPro || app.sync.account?.pro.active === false || /\bPro\b/.test(app.sending.error));
  $effect(() => void (signedIn && loadAccount()));
  // A refusal of an earlier try isn't about this one.
  $effect(() => () => void (app.sending.error = ""));

  /** The engine's and the server's fixed sentences, so that they read in the person's language. */
  const SAID: string[] = [
    N_("Paused on the other side."),
    N_("The connection was lost. Trying again."),
    N_("The disk is full. Free some space, then resume."),
    N_("The other side sent something that isn't allowed, so the transfer stopped."),
    N_("The other side didn't answer."),
    N_("The other side didn't let this computer in."),
    N_("The folder to save into isn't there. Connect its drive, then resume."),
    N_("No send has that passcode, or it expired."),
    N_("That is your own send."),
    N_("Too many tries at a passcode. Wait a minute."),
    N_("Too many sends started. Wait a minute."),
    N_("You have 20 sends going. Cancel one first."),
    N_("Sign in to send or receive files."),
    N_("Sending files needs xtermium Pro. Subscribe at xtermium.com/#pricing."),
    N_("The sync server can't be reached right now."),
    N_("That person is not waiting to receive."),
    N_("Someone is already receiving this."),
    N_("Pick a folder to save into."),
    N_("A file in that folder has the name of one of the folders being sent. Pick another folder."),
  ];
  const said = (m: string) => {
    // The sync server may still write the name the old way.
    const key = m.replace("XTermium", "xtermium");
    return SAID.includes(key) ? _(key) : m;
  };

  let now = $state(Date.now() / 1000);
  $effect(() => {
    const tick = setInterval(() => (now = Date.now() / 1000), 1000);
    return () => clearInterval(tick);
  });

  async function pickFiles() {
    sendFiles(await invoke<string[]>("pick_files").catch(() => []));
  }
  async function pickFolder() {
    const dir = await invoke<string | null>("pick_path", { dirs: true, start: "" }).catch(() => null);
    if (dir) sendFiles([dir]);
  }

  let code = $state("");
  let joining = $state(false);
  let joinError = $state("");
  async function join() {
    const typed = passcode(code);
    if (typed.length !== PASSCODE_LENGTH || joining || !signedIn) return;
    [joining, joinError] = [true, ""];
    try {
      await invoke("send_join", { passcode: typed });
      code = "";
    } catch (e) {
      joinError = String(e);
    }
    joining = false;
  }

  /** Why the last button of a transfer didn't work, by its id. */
  let errors = $state<Record<string, string>>({});
  let busy = $state<Record<string, boolean>>({});
  async function act(t: SendView, command: string, args: Record<string, unknown> = {}) {
    // A second press while one is going does nothing (aria-disabled keeps the keyboard on the button).
    if (busy[t.id]) return false;
    [busy[t.id], errors[t.id]] = [true, ""];
    try {
      await invoke(command, { id: t.id, ...args });
      return true;
    } catch (e) {
      errors[t.id] = String(e);
      return false;
    } finally {
      busy[t.id] = false;
    }
  }

  /** The folder each offer is to be saved into: the Downloads folder until another is picked. */
  let folders = $state<Record<string, string>>({});
  let downloads = $state("");
  downloadDir().then((d) => (downloads = d), () => {});
  const folderOf = (id: string) => folders[id] ?? downloads;

  /** Files that are there already under an offered name: asked before anything is written. */
  let clash = $state<{ id: string; n: number } | null>(null);
  async function accept(t: SendView) {
    if (busy[t.id]) return;
    const folder = folderOf(t.id);
    [busy[t.id], errors[t.id]] = [true, ""];
    try {
      const n = await invoke<number>("send_check", { id: t.id, folder });
      if (n) clash = { id: t.id, n };
      else await invoke("send_accept", { id: t.id, folder, conflict: "both" });
    } catch (e) {
      errors[t.id] = String(e);
    }
    busy[t.id] = false;
  }
  async function resolve(t: SendView, conflict: "both" | "replace" | "skip") {
    if (await act(t, "send_accept", { folder: folderOf(t.id), conflict })) clash = null;
  }

  /** The transfer whose Cancel is asking first. */
  let asking = $state("");
  /** The transfer the person just chose to keep going: its Cancel takes the keyboard back. */
  let kept = "";
  const keptBack = (id: string) => (el: HTMLElement) => {
    if (kept !== id) return;
    kept = "";
    el.focus();
  };
  /** A receive that ended and left files half there: it asks what to do with them before it goes. */
  const partial = (t: SendView) => t.role === "receive" && !!t.folder && sendOver(t) && t.state !== "done" && t.bytes_done > 0 && t.bytes_done < t.bytes;
  const drop = (t: SendView, removePartials: boolean) => ((asking = ""), act(t, "send_cancel", { removePartials }));
  /** Cancel asks once bytes have moved; before that nothing is lost by it. */
  const cancel = (t: SendView) => (t.bytes_done ? (asking = t.id) : drop(t, true));

  const title = (t: SendView) =>
    !t.top.length ? (t.peer ? _("Files from {name}", { name: t.peer }) : _("Waiting for the sender")) : t.tops === 1 ? t.top[0].name : _("{name} and {n} more", { name: t.top[0].name, n: t.tops - 1 });
  /** "2:05" under an hour, "3:02:05" over one. */
  const time = (s: number) => (s < 3600 ? clock(s) : `${Math.floor(s / 3600)}:${clock(s % 3600).padStart(5, "0")}`);
  /** A size or a speed reads left to right inside an Arabic sentence ("6.0 MB", not "MB 6.0"):
   *  Unicode's "first strong isolate" around it. */
  const [ISOLATE, END] = [0x2068, 0x2069].map((c) => String.fromCharCode(c));
  const alone = (text: string) => ISOLATE + text + END;
  const size = (b: number) => alone(human(b));
  const progress = (t: SendView) =>
    [
      _("{done} of {total}", { done: size(t.bytes_done), total: size(t.bytes) }),
      ...(t.speed ? [alone(`${human(t.speed)}/s`)] : []),
      ...(t.eta === null ? [] : [_("{time} left", { time: time(t.eta) })]),
    ].join(" · ");
  const name = (t: SendView) => t.peer || _("Someone");
</script>

{#snippet who(t: SendView, text: string)}
  <p class="row who">
    <CoopPic name={name(t)} image={t.image} />
    <span class="grow">{text}</span>
  </p>
{/snippet}

{#snippet waiting(text: string)}
  <p class="row weak"><Icon name="loader-alt" spin /><span class="grow">{text}</span></p>
{/snippet}

{#snippet bar(t: SendView)}
  <div aria-live="off">
  <progress max={t.bytes || 1} value={t.bytes_done} aria-label={_("Progress of {name}", { name: title(t) })}></progress>
  <p class="small weak figures">{progress(t)}</p>
  </div>
{/snippet}

{#snippet newCode(t: SendView)}
  <button aria-disabled={busy[t.id]} onclick={() => act(t, "send_passcode")}><Icon name="refresh" />{_("New passcode")}</button>
{/snippet}

<Modal title={_("Send and receive files")} width={377} top {onclose}>
  <p class="weak">{_("Files go from one computer to the other, encrypted from end to end. There is no size limit.")}</p>
  {#if !signedIn}
    <p>
      {_("Sending and receiving files needs an account.")}
      <button class="link" onclick={() => (app.signIn = true)}>{_("Sign in")}</button>
    </p>
  {/if}

  {#each [...app.sends].reverse() as t (t.id)}
    {@const sending = t.role === "send"}
    {@const over = sendOver(t)}
    <!-- on the way, it says who with: two of the same files differ by little else -->
    {@const withWhom = t.peer && (t.state === "running" || t.state === "paused" || (t.state === "connecting" && t.bytes_done)) ? (sending ? _("To {name}", { name: t.peer }) : _("From {name}", { name: t.peer })) : ""}
    <section aria-label={title(t)}>
      <div class="row head">
        <Icon name={sending ? "upload" : "download"} />
        <span class="grow text">
          <span dir="auto" class="name" title={title(t)}>{title(t)}</span>
          {#if t.files || t.bytes}<span class="small weak">{[...(withWhom ? [withWhom] : []), _("{n} files", { n: t.files }), size(t.bytes)].join(" · ")}</span>{/if}
        </span>
        {#if over && !partial(t)}
          <button class="flat icon-only" aria-disabled={busy[t.id]} title={_("Remove from the list")} aria-label={_("Remove {name} from the list", { name: title(t) })} onclick={() => drop(t, false)}><Icon name="x" /></button>
        {/if}
      </div>

      <!-- Read out when it changes; the countdown and the figures, which tick, are not. -->
      <div class="state" aria-live="polite">
      {#if t.state === "waiting"}
        {@const left = t.passcode_until - now}
        {#if t.passcode && left > 0}
          <div class="passcode row">
            <output class="grow" aria-label={_("Passcode")}>{t.passcode}</output>
            <button class="flat icon-only" title={_("Copy the passcode")} aria-label={_("Copy the passcode")} onclick={() => t.passcode && copyText(t.passcode)}><Icon name="copy" /></button>
          </div>
          <p class="weak" aria-live="off">{_("Give this passcode to the person you're sending to. It works for {time} more.", { time: clock(left) })}</p>
        {:else}
          <p class="weak">{t.passcode_until ? _("The passcode has expired.") : _("Get a passcode to give to the person you're sending to.")}</p>
        {/if}
      {:else if t.state === "asked" && sending}
        {@render who(t, _("{name} wants to receive these files.", { name: name(t) }))}
      {:else if t.state === "asked"}
        {@render waiting(t.peer ? _("Waiting for {name} to say yes…", { name: t.peer }) : _("Waiting for the sender to say yes…"))}
      {:else if t.state === "connecting"}
        {#if t.bytes_done}{@render bar(t)}{/if}
        <!-- Paused over there is a state to read, not something being waited for here. -->
        {#if t.message === "Paused on the other side."}
          <p class="weak">{said(t.message)}</p>
        {:else}
          {@render waiting(t.message ? said(t.message) : _("Connecting to {name}…", { name: name(t) }))}
        {/if}
      {:else if t.state === "offered" && sending}
        {@render waiting(_("{name} is looking at the files.", { name: name(t) }))}
      {:else if t.state === "offered"}
        {@render who(t, _("{name} wants to send you:", { name: name(t) }))}
        <ul>
          {#each t.top as f (f.name)}
            <li class="row">
              <Icon name={f.dir ? "folder" : "file"} size={16} />
              <span dir="auto" class="grow name" title={f.name}>{f.name}</span>
              <span class="small weak">{size(f.size)}</span>
            </li>
          {/each}
          {#if t.tops > t.top.length}<li class="weak">{_("and {n} more", { n: t.tops - t.top.length })}</li>{/if}
        </ul>
        <div class="col" data-not-first>
          <span>{_("Save into")}</span>
          <PathInput label={_("Save into")} bind:value={() => folderOf(t.id), (v) => ((folders[t.id] = v as string), (clash = null))} dirs single />
        </div>
      {:else if t.state === "running"}
        {@render bar(t)}
        <p class="small row" aria-live="off">
          <span class="grow name weak" dir="auto" title={t.current}>{t.current}</span>
          {#if t.way}<span class="way">{t.way === "relay" ? _("Through the relay, up to 3 MB/s") : _("Direct")}</span>{/if}
        </p>
      {:else if t.state === "paused"}
        {#if t.bytes}{@render bar(t)}{/if}
        <p class:error={!!t.message} class:weak={!t.message}>{t.message ? said(t.message) : _("Paused.")}</p>
      {:else if t.state === "done" && t.failures}
        <p class="row">
          <Icon name="error" color="var(--error)" />
          <span class="grow">{sending ? _("Not everything reached {name}.", { name: name(t) }) : _("Not everything from {name} arrived.", { name: name(t) })}</span>
        </p>
      {:else if t.state === "done"}
        <p class="row">
          <Icon name="check-circle" color="var(--ok)" />
          <span class="grow">{sending ? _("Sent to {name}.", { name: name(t) }) : _("Received from {name}.", { name: name(t) })}</span>
        </p>
      {:else if t.state === "declined"}
        <p class="weak">{sending ? _("You said no to {name}.", { name: name(t) }) : _("{name} said no.", { name: name(t) })}</p>
      {:else}
        <p class="weak">{t.state === "cancelled" ? _("Cancelled.") : _("This send ended before all the files arrived.")}</p>
      {/if}

      </div>

      {#if !sending && t.folder && (over || t.state === "running")}
        <p class="small weak path" title={t.folder}>{_("Saved in {folder}", { folder: t.folder.split(/[\\/]/).filter(Boolean).at(-1) ?? t.folder })}</p>
      {/if}
      {#if t.skips}
        <details>
          <summary>{_("Left out and not sent: {n}", { n: t.skips })}</summary>
          <ul>{#each t.skipped as s, i (i)}<li dir="auto">{s}</li>{/each}</ul>
        </details>
      {/if}
      {#if t.failures}
        <details class="error" open={t.state === "done"}>
          <summary>{_("Didn't arrive: {n} files", { n: t.failures })}</summary>
          <ul>{#each t.failed as s, i (i)}<li dir="auto">{s}</li>{/each}</ul>
        </details>
      {/if}
      <!-- A connecting sender's line already says what the engine says; every other state shows it here. -->
      {#if t.message && t.state !== "connecting" && t.state !== "paused"}<p class="error" role="alert">{said(t.message)}</p>{/if}
      {#if errors[t.id]}
        <p class="error" role="alert">
          {said(errors[t.id])}
          {#if /\bPro\b/.test(errors[t.id])}<button class="link" onclick={() => openUrl(CHECKOUT).catch(failed)}>{_("Get Pro")}</button>{/if}
        </p>
      {/if}

      {#if partial(t)}
        <p>{_("Some files are only half here. Delete the half-received ones too?")}</p>
        <div class="row answers">
          <button onclick={() => drop(t, false)}>{_("Keep them")}</button>
          <button class="danger" onclick={() => drop(t, true)}>{_("Delete them")}</button>
        </div>
      {:else if asking === t.id && !over}
        <p>{sending ? _("Cancel this send? {name} keeps the files that arrived whole, and is asked about half-received ones.", { name: name(t) }) : _("Cancel this transfer? The half-received files are deleted. Files that arrived whole stay.")}</p>
        <div class="row answers">
          <button {@attach (el) => el.focus()} onclick={() => ((kept = t.id), (asking = ""))}>{_("Keep going")}</button>
          <button class="danger" onclick={() => drop(t, true)}>{_("Cancel the transfer")}</button>
        </div>
      {:else if clash?.id === t.id && t.state === "offered"}
        <p>{_("Already in that folder: {n} files.", { n: clash.n })}</p>
        <div class="row answers">
          <button class="flat" onclick={() => (clash = null)}>{_("Back")}</button>
          <button aria-disabled={busy[t.id]} onclick={() => resolve(t, "skip")}>{_("Skip them")}</button>
          <button class="danger" aria-disabled={busy[t.id]} onclick={() => resolve(t, "replace")}>{_("Replace")}</button>
          <button class="primary" aria-disabled={busy[t.id]} {@attach (el) => el.focus()} onclick={() => resolve(t, "both")}>{_("Keep both")}</button>
        </div>
      {:else if !over}
        <div class="row answers">
          {#if t.state === "asked" && sending}
            <!-- The keyboard stays where it was: Enter never lets anyone in by itself. -->
            <button class="flat" aria-disabled={busy[t.id]} onclick={() => act(t, "send_approve", { yes: false })}>{_("Decline")}</button>
            <button class="primary" aria-disabled={busy[t.id]} onclick={() => act(t, "send_approve", { yes: true })}>{_("Approve")}</button>
          {:else if t.state === "offered" && !sending}
            <button class="flat" aria-disabled={busy[t.id]} onclick={() => drop(t, true)}>{_("Decline")}</button>
            <button class="primary" disabled={!folderOf(t.id)} aria-disabled={busy[t.id]} onclick={() => accept(t)}>{_("Accept")}</button>
          {:else}
            <button class="flat" aria-disabled={busy[t.id]} {@attach keptBack(t.id)} onclick={() => cancel(t)}>{_("Cancel")}</button>
            {#if t.state === "declined" || (t.state === "waiting" && !(t.passcode && t.passcode_until > now))}
              {@render newCode(t)}
            {:else if t.state === "paused" || t.state === "running" || t.state === "connecting"}
              {@const paused = t.state === "paused"}
              <!-- One button for both, so the keyboard stays on it. -->
              <button class:primary={paused} aria-disabled={busy[t.id]} onclick={() => act(t, "send_pause", { on: !paused })}>
                {#if paused}<Icon name="play" />{/if}{paused ? _("Resume") : _("Pause")}
              </button>
            {/if}
          {/if}
        </div>
      {:else if t.state === "done" && !sending && t.files > t.failures}
        <div class="row answers"><button onclick={() => invoke("send_reveal", { id: t.id }).catch(failed)}><Icon name="folder-open" />{_("Open the folder")}</button></div>
      {/if}
    </section>
  {/each}

  <h3 class="section">{_("Send")}</h3>
  <div class="row wrap">
    <!-- Gold only while nothing is going on: then a transfer's own answer is the one to see. -->
    <button class:primary={intent === "send" && !app.sends.length} disabled={!signedIn || noPro} onclick={pickFiles} {@attach (el) => void (intent === "send" && !app.sends.length && el.focus())}><Icon name="send" />{_("Send files…")}</button>
    <button disabled={!signedIn || noPro} onclick={pickFolder}><Icon name="folder" />{_("Send a folder…")}</button>
  </div>
  {#if app.sending.busy}
    {@render waiting(_("Looking through the files…"))}
  {/if}
  {#if signedIn && noPro}
    <p>
      {_("Sending files needs xtermium Pro. Receiving is free.")}
      <button class="link" onclick={() => openUrl(CHECKOUT).catch(failed)}>{_("Get Pro")}</button>
    </p>
  {:else}
    <p class="weak small">{_("You get a passcode to give to one person. They ask to receive, and you say yes.")}</p>
  {/if}
  {#if app.sending.error && !/\bPro\b/.test(app.sending.error)}<p class="error" role="alert">{said(app.sending.error)}</p>{/if}

  <h3 class="section">{_("Receive files")}</h3>
  <p class="weak">{_("Type the passcode from the person who is sending: 8 letters and numbers.")}</p>
  <div class="row">
    <input
      class="grow code"
      value={code}
      placeholder={_("Passcode")}
      autocomplete="off"
      autocapitalize="characters"
      spellcheck="false"
      aria-label={_("Passcode")}
      {@attach (el) => void (intent === "receive" && el.focus())}
      oninput={(e) => (code = e.currentTarget.value = passcode(e.currentTarget.value))}
      onkeydown={(e) => e.key === "Enter" && join()}
    />
    <button class:primary={intent === "receive" && !app.sends.length} disabled={!signedIn || passcode(code).length !== PASSCODE_LENGTH} aria-disabled={joining} onclick={join}>
      {#if joining}<Icon name="loader-alt" spin />{/if}{_("Receive")}
    </button>
  </div>
  {#if joinError}<p class="error" role="alert">{said(joinError)}</p>{/if}
</Modal>

<style>
  /* one transfer, set off from the next by a hairline */
  section {
    flex: none;
    display: flex;
    flex-direction: column;
    gap: var(--gap);
    padding: 8px 0 5px;
    border-top: 1px solid var(--line);
  }
  .state {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }
  .head {
    align-items: flex-start;
    gap: 8px;
  }
  .text,
  .col {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .col {
    gap: 3px;
  }
  .who {
    gap: 8px;
  }
  .name,
  .path {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  :global([dir="rtl"]) .name {
    text-align: right;
  }
  .small {
    font-size: var(--t-s);
  }
  .figures {
    font-variant-numeric: tabular-nums;
  }
  .way {
    flex: none;
  }
  progress {
    width: 100%;
  }
  ul {
    flex: none;
    margin: 0;
    padding: 0;
    list-style: none;
    max-height: calc(var(--row) * 8);
    overflow: auto;
    overflow-wrap: anywhere;
  }
  li {
    gap: 8px;
    min-height: var(--row);
  }
  .answers {
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  .wrap {
    flex-wrap: wrap;
  }
  .passcode {
    padding: 8px 13px;
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
    background: rgba(var(--deep-rgb), 1);
  }
  output {
    font-family: var(--mono);
    font-size: var(--t-xxl);
    font-weight: 600;
    letter-spacing: 0.2em;
    user-select: text;
    -webkit-user-select: text;
  }
  .code {
    font-family: var(--mono);
    letter-spacing: 0.2em;
    text-align: center;
  }
  .code:placeholder-shown {
    font-family: var(--ui);
    letter-spacing: normal;
    text-align: start;
  }
  .section {
    margin-top: 13px;
  }
  p {
    margin: 0;
  }
</style>
