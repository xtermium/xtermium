<script lang="ts">
  // A Local file tab: a text file of this computer in a plain editor (src/textfile.rs). The file
  // is read whole and written back in the encoding and with the line ends it had. A session with
  // no path, or whose file is gone, asks for the file and keeps the answer (`onpath`). A change
  // made elsewhere is taken up when nothing was typed here, and asked about when something was.
  import { Channel, invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { onDestroy, onMount, tick, untrack } from "svelte";
  import { bytes, COOP_MSG_TEXT, type Session } from "./api";
  import { _ } from "./i18n.svelte";
  import Icon from "./Icon.svelte";
  import { dialogTakesKeys } from "./Modal.svelte";
  import { app, failed, fileTabs, toast } from "./state.svelte";

  type Eol = "lf" | "crlf";
  type Encoding = "utf-8" | "utf-8-bom" | "utf-16le" | "utf-16be";
  type Opened = { text: string; eol: Eol; encoding: Encoding; stamp: number };
  const ENCODINGS: Record<Encoding, string> = { "utf-8": "UTF-8", "utf-8-bom": "UTF-8 BOM", "utf-16le": "UTF-16 LE", "utf-16be": "UTF-16 BE" };

  let {
    session,
    active,
    where = "",
    via = null,
    needs = "",
    onhost = () => {},
    remote = 0,
    onid,
    onpath,
    onunsaved,
    onfocus,
  }: {
    session: Session;
    /** Its pane has the keyboard. */
    active: boolean;
    /** For a server's file: the tab it came from, by name; for someone else's tab, whose it is. */
    where?: string;
    /** A server's file: the open tab whose file browser reaches it (SFTP or SMB); null for a file
     *  of this computer, and while that tab isn't open (`needs` then names the session to open). */
    via?: number | null;
    needs?: string;
    /** Open the session the file is on. */
    onhost?: () => void;
    /** Someone else's editor tab, shared in a Terminal Co-op ring (its number there): its text, to
     *  read, and to change once its owner gives you control. */
    remote?: number;
    /** The number the tab took, as other tabs have one: what a ring shares it by. */
    onid: (id: number) => void;
    /** The file was chosen, or saved under another name: the session keeps it. */
    onpath: (path: string) => void;
    onunsaved: (unsaved: boolean) => void;
    onfocus: () => void;
  } = $props();

  const path = $derived(session.kind.type === "file" ? session.kind.path : "");
  /** A server's file: the tab whose file panel reaches it (SFTP or SMB); null for a file here. */
  const on = $derived(via);
  /** The file is on a server, whether its tab is open yet or not. */
  const far = $derived(via !== null || !!needs);
  let field: HTMLTextAreaElement | undefined = $state();
  let text = $state("");
  /** The text as the file has it. */
  let kept = $state("");
  let eol = $state<Eol>("lf");
  /** The line ends the file has: changing them is a change to save. */
  let keptEol = $state<Eol>("lf");
  let encoding = $state<Encoding>("utf-8");
  /** The file's stamp as last read or written; 0: nothing is open. */
  let stamp = $state(0);
  let error = $state("");
  let busy = $state(false);
  /** The file changed elsewhere while this has changes of its own. */
  let conflict = $state(false);
  /** The file is no longer there: the text here is all there is of it. */
  let gone = $state(false);
  const unsaved = $derived(stamp !== 0 && (text !== kept || eol !== keptEol || gone));
  $effect(() => onunsaved(unsaved));
  // The backend hears at once (not with the text, a moment later): closing the window asks by it.
  $effect(() => {
    const now = unsaved;
    if (id && !remote) invoke("text_tab_unsaved", { id, unsaved: now }).catch(() => {});
  });
  $effect(() => {
    if (active) field?.focus();
  });

  /** Reads the file at `p`; "not found" and no path ask for one. */
  async function load(p: string, ask = true) {
    // A server's file is never asked for: it came from that server's file panel.
    ask &&= !far;
    if (far && on === null) return;
    if (!p) return ask ? choose() : undefined;
    busy = true;
    try {
      const o = await invoke<Opened>("text_open", { path: p, tab: on });
      [text, kept, eol, keptEol, encoding, stamp] = [o.text, o.text, o.eol, o.eol, o.encoding, o.stamp];
      [error, conflict, gone] = ["", false, false];
    } catch (e) {
      if (String(e) === "not found" && ask) return void (await choose(p));
      error = String(e) === "not found" ? _("{path} isn't there any more.", { path: p }) : String(e);
      stamp = 0;
      // A server just connected to isn't ready at once (it is still signing in): tried again.
      if (far && tries++ < 20) retry = setTimeout(() => !stamp && load(p, false), 3000);
    } finally {
      busy = false;
    }
  }

  let tries = 0;
  let retry: ReturnType<typeof setTimeout>;
  // The session the file is on came up (or was already there): the file is read over it.
  $effect(() => {
    if (on !== null && !remote) untrack(() => !stamp && !busy && void load(path, false));
  });

  /** The system's picker; the session keeps what was picked. */
  async function choose(start = path) {
    const p = await invoke<string | null>("pick_path", { dirs: false, start }).catch(() => null);
    if (!p) {
      if (!stamp) error = start ? _("{path} isn't there any more.", { path: start }) : "";
      return;
    }
    onpath(p);
    await load(p, false);
  }

  async function write(to: string, tab = on) {
    busy = true;
    try {
      // What was sent is what is saved: text typed while the save is on its way stays unsaved.
      const [sent, sentEol] = [text, eol];
      stamp = await invoke<number>("text_save", { path: to, text: sent, eol: sentEol, encoding, tab });
      [kept, keptEol, error, conflict, gone] = [sent, sentEol, "", false, false];
      return true;
    } catch (e) {
      error = _("Couldn't save: {why}", { why: String(e) });
      return false;
    } finally {
      busy = false;
    }
  }

  /** Saves; a file that changed elsewhere since it was read is asked about first, not written over. */
  export async function save(over = false) {
    if (!stamp || busy) return false;
    // The session it came over is closed: never written to that path on this computer instead.
    if (far && on === null) {
      error = _("{name} isn't open, so the file can't be saved there. Open it again, or use Save as… for a copy here.", { name: where || needs });
      return false;
    }
    if (!path) return saveAs();
    if (!over && !gone) {
      const now = await invoke<number | null>("text_stamp", { path, tab: on }).catch(() => null);
      if (now !== null && now !== stamp) {
        conflict = true;
        return false;
      }
    }
    return write(path);
  }

  export async function saveAs() {
    // A server's file is saved as a copy on this computer, which the tab edits from then on.
    const to = await invoke<string | null>("pick_save", { start: far ? (path.split("/").pop() ?? "") : path }).catch(() => null);
    if (!to || !(await write(to, null))) return false;
    onpath(to);
    return true;
  }

  /** Looks whether the file changed elsewhere: taken up at once when nothing was typed here. */
  async function look() {
    if (!stamp || !path || busy || conflict || document.hidden || (far && on === null)) return;
    // A server that can't be asked just now says nothing about the file.
    const now = await invoke<number | null>("text_stamp", { path, tab: on }).catch(() => stamp);
    if (now === stamp) return;
    if (now === null) return void (gone = true);
    if (text !== kept || eol !== keptEol) return void (conflict = true);
    const at = field?.selectionStart ?? 0;
    await load(path, false);
    field?.setSelectionRange(at, at);
    toast(_("{name} changed on disk: reloaded.", { name: session.name || path }));
  }

  // ---- find (the tab strip's search, as in a terminal) ----
  let finding = $state(false);
  let query = $state("");
  let matchCase = $state(false);
  let findInput = $state<HTMLInputElement>();
  /** Which match is shown, counted from 0. */
  let at = $state(0);
  /** Where the query is in the text; no more than 10,000 are counted. */
  const hits = $derived.by(() => {
    const [hay, needle] = matchCase ? [text, query] : [text.toLowerCase(), query.toLowerCase()];
    const out: number[] = [];
    if (!needle) return out;
    for (let i = hay.indexOf(needle); i >= 0 && out.length < 10000; i = hay.indexOf(needle, i + needle.length)) out.push(i);
    return out;
  });
  /** Opens the find bar (App calls this for the focused tab), with its text selected. */
  export function find() {
    finding = true;
    tick().then(() => findInput?.select());
  }
  /** Shows match `to` (wrapping round): selected in the text, its line brought to the middle. */
  function show(to: number) {
    if (!field || !hits.length) return;
    at = ((to % hits.length) + hits.length) % hits.length;
    field.setSelectionRange(hits[at], hits[at] + query.length);
    // (Counted in place: a slice and a split would copy megabytes for one number.)
    let line = 0;
    for (let i = text.indexOf("\n"); i >= 0 && i < hits[at]; i = text.indexOf("\n", i + 1)) line++;
    const tall = parseFloat(getComputedStyle(field).lineHeight) || 18;
    field.scrollTop = Math.max(0, line * tall - field.clientHeight / 2);
  }
  /** Typing starts again at the first match from the caret on. */
  function search() {
    const from = field?.selectionStart ?? 0;
    const first = hits.findIndex((h) => h >= from);
    show(first < 0 ? 0 : first);
  }
  function closeFind() {
    finding = false;
    field?.focus();
  }
  function findKey(e: KeyboardEvent) {
    if (e.key === "Enter") show(at + (e.shiftKey ? -1 : 1));
    else if (e.key === "Escape") closeFind();
    else return;
    e.preventDefault();
  }

  /** Escape was the last key in the text: the next Tab moves on to the next control, as anywhere
   *  else, where it otherwise types a tab (there'd be no way out of the text by keyboard). */
  let leaving = false;
  function key(e: KeyboardEvent) {
    if (dialogTakesKeys()) return;
    const mod = e.ctrlKey || e.metaKey;
    const out = leaving;
    leaving = e.key === "Escape" && e.target === field;
    if (out && e.key === "Tab") return;
    // (Save as… has no key: Ctrl+Shift+S is Snippets.)
    if (mod && !e.altKey && !e.shiftKey && e.code === "KeyS") {
      e.preventDefault();
      e.stopPropagation();
      if (!remote) void save();
    } else if (e.key === "Tab" && !mod && !e.altKey && !e.shiftKey && field && !field.readOnly) {
      // A tab is typed, not a step to the next control: this is where the keyboard lives.
      e.preventDefault();
      field.setRangeText("\t", field.selectionStart, field.selectionEnd, "end");
      text = field.value;
      // (setRangeText is no input: a ring's owner gets it from here.)
      if (remote) sendDoc();
    }
  }

  /** The tab's number here (`text_tab`), once it has one. */
  let id = $state(0);

  // A shared editor tab is read by the ring. One guest at a time may change it, once the owner
  // gives them control (src/coop.rs `may_drive`), as with a shared desktop: the owner is the one
  // who saves it. A guest asks; the owner gives, declines or takes it back any time.
  /** The tab's number in the ring, if it is in one. */
  const ringTab = $derived(remote || (app.coop.shared.includes(id) ? id : 0));
  /** The guest who may change the text, "" for the owner alone. */
  const controller = $derived(ringTab ? (app.coop.control.find((c) => c.tab === ringTab)?.user_id ?? "") : "");
  const me = $derived(app.coop.ring?.members.find((m) => m.you)?.id ?? "");
  /** The owner let you in to watch: there is no control to ask for. */
  const watching = $derived(!!app.coop.ring?.members.find((m) => m.you)?.view_only);
  const nameOf = (user: string) => app.coop.ring?.members.find((m) => m.id === user)?.name ?? _("Someone");
  /** The asks for this tab: the owner sees every guest's, a guest their own. */
  const asks = $derived(ringTab ? app.coop.wants.filter((w) => w.tab === ringTab) : []);
  const mine = $derived(!!remote && !!me && controller === me);
  const ask = (want: boolean) => invoke("coop_ask_control", { ringTab: remote, want }).catch(failed);
  const give = (user: string) => invoke("coop_control", { tab: id, user }).catch(failed);
  const decline = (user: string) => invoke("coop_decline_control", { tab: id, user }).catch(failed);
  // What the tab holds is told to the backend a moment after it stops changing, while a ring it is
  // shared with shows it (and once as sharing starts): else megabytes would cross for nobody.
  let telling: ReturnType<typeof setTimeout>;
  $effect(() => {
    const now = text;
    if (!id || remote || !app.coop.shared.includes(id)) return;
    clearTimeout(telling);
    telling = setTimeout(() => invoke("text_tab_set", { id, text: now }).catch(() => {}), 200);
  });

  /** Puts `now` in the field with the caret where it was, as nearly as the new text allows. */
  function take(now: string) {
    if (now === text) return;
    const [a, b] = [field?.selectionStart ?? 0, field?.selectionEnd ?? 0];
    text = now;
    tick().then(() => field?.setSelectionRange(Math.min(a, now.length), Math.min(b, now.length)));
  }
  // The owner's side: someone in the ring changed the text of this tab.
  const edits = listen<{ id: number; text: string }>("text-tab-edit", ({ payload: p }) => void (p.id === id && stamp && take(p.text)));

  /** Someone else's tab: its text arrives whole each time it changes, and what is typed here goes
   *  back whole a moment after the typing stops (the last to write wins: there is no merging). */
  let channel = 0;
  let sending: ReturnType<typeof setTimeout> | undefined;
  /** What was last sent to the owner, until it comes back (or two seconds pass): frames from
   *  before it arrived there would put older text over newer typing. */
  let awaited: { text: string; at: number } | null = null;
  function watch() {
    const out = new Channel<unknown>((m) => {
      const b = bytes(m);
      if (b[0] !== COOP_MSG_TEXT) return;
      const now = new TextDecoder().decode(b.subarray(1));
      kept = now;
      stamp = 1;
      // Mid-typing, what is here goes to the owner next and comes back: it isn't overwritten first.
      if (awaited && (now === awaited.text || performance.now() - awaited.at > 2000)) awaited = null;
      else if (awaited) return;
      if (sending === undefined) take(now);
    });
    channel = out.id;
    invoke("coop_open_remote", { ringTab: remote, out }).catch((e) => (error = String(e)));
  }

  /** Typed in someone else's tab: the owner's takes it. A refusal (the owner has you reading only,
   *  the file is too long) says so and puts their text back. */
  function sendDoc() {
    clearTimeout(sending);
    sending = setTimeout(() => {
      sending = undefined;
      awaited = { text, at: performance.now() };
      invoke("coop_remote_doc", { ringTab: remote, text }).then(
        () => (error = ""),
        (e) => ((error = String(e)), (awaited = null), take(kept)),
      );
    }, 200);
  }

  let timer: ReturnType<typeof setInterval>;
  let gone2 = false;
  onMount(() => {
    if (remote) return watch();
    if (!far) void load(path);
    // A server is asked less often than the disk.
    timer = setInterval(look, far ? 5000 : 2000);
    invoke<number>("text_tab", { title: session.name || path.split(/[\\/]/).pop() || "" }).then((n) => {
      if (gone2) return void invoke("text_tab_close", { id: n });
      id = n;
      fileTabs.add(n);
      onid(n);
      void invoke("text_tab_set", { id, text });
    });
  });
  onDestroy(() => {
    gone2 = true;
    fileTabs.delete(id);
    clearInterval(timer);
    clearTimeout(telling);
    clearTimeout(retry);
    clearTimeout(sending);
    edits.then((f) => f());
    if (id) invoke("text_tab_close", { id });
    if (remote && channel) invoke("coop_close_remote", { ringTab: remote, channel }).catch(() => {});
  });
</script>

<div class="file">
  {#if remote}
    <div class="bar">
      <span class="path grow"><span class="where">{where}</span>{session.name}</span>
      <span class="weak" role="status">
        {#if mine}{_("You have control: what you type goes to its owner, who saves it.")}
        {:else if controller}{_("{name} has control.", { name: nameOf(controller) })}
        {:else}{_("Shared with you to read.")}{/if}
      </span>
      {#if mine}
        <button class="flat" onclick={() => ask(false)}>{_("Give control back")}</button>
      {:else if asks.some((a) => a.user_id === me)}
        <span class="weak">{_("Asked…")}</span>
        <button class="flat" onclick={() => ask(false)}>{_("Cancel")}</button>
      {:else if !watching}
        <button class="flat" onclick={() => ask(true)}>{_("Ask for control")}</button>
      {/if}
    </div>
  {:else}
  <div class="bar">
    <!-- Words, not glyphs: the icon set has no disk, and "Save" is read faster than one is found. -->
    <button class="flat" title="Ctrl+S" disabled={!unsaved || busy} onclick={() => save()}>{_("Save")}</button>
    <button class="flat" title={far ? _("Save a copy on this computer and continue editing the copy") : _("Save under another name")} disabled={!stamp || busy} onclick={saveAs}>{_("Save as…")}</button>
    {#if !far}<button class="flat" title={unsaved ? _("Save or reload first") : _("Open another file in this tab")} disabled={busy || unsaved} onclick={() => choose()}>{_("Open…")}</button>{/if}
    <span class="path grow" title={path}>{#if far}<span class="where">{where || needs}</span>{/if}{path || _("No file chosen")}</span>
    {#if unsaved}<span class="weak">{gone ? _("deleted on disk, not saved") : _("not saved")}</span>{/if}
    {#if stamp}
      <div class="seg" role="group" title={_("Line ends, as the file is saved")} aria-label={_("Line ends, as the file is saved")}>
        <button class:selected={eol === "lf"} aria-pressed={eol === "lf"} onclick={() => (eol = "lf")}>LF</button>
        <button class:selected={eol === "crlf"} aria-pressed={eol === "crlf"} onclick={() => (eol = "crlf")}>CRLF</button>
      </div>
      <span class="weak" title={_("The file's encoding, kept as it is")}>{ENCODINGS[encoding]}</span>
    {/if}
  </div>
  {/if}
  <!-- The owner's side: who may change the shared text, and who asks to. -->
  {#if !remote && ringTab && (controller || asks.length)}
    <div class="note" role="status">
      <Icon name="group" />
      {#if controller}
        <span>{_("{name} has control.", { name: nameOf(controller) })}</span>
        <button class="flat" onclick={() => give("")}>{_("Take control")}</button>
      {/if}
      {#each asks as a (a.user_id)}
        <span>{_("{name} asks for control.", { name: nameOf(a.user_id) })}</span>
        <button class="flat" onclick={() => give(a.user_id)}>{_("Give control")}</button>
        <button class="flat" onclick={() => decline(a.user_id)}>{_("Not now")}</button>
      {/each}
    </div>
  {/if}
  {#if conflict}
    <div class="note" role="alert">
      <Icon name="error" color="var(--warn)" />
      <span class="grow">{_("This file changed on disk, and you have changes here too.")}</span>
      <button onclick={() => load(path, false)}>{_("Discard mine, load the file")}</button>
      <button onclick={() => save(true)}>{_("Keep mine, overwrite the file")}</button>
    </div>
  {/if}
  {#if error}<div class="note error" role="alert"><Icon name="x-circle" /><span class="grow">{error}</span></div>{/if}
  {#if finding && stamp}
    <div class="find" role="search">
      <input bind:this={findInput} bind:value={query} placeholder={_("Find")} aria-label={_("Find in the file")} spellcheck="false" oninput={() => tick().then(search)} onkeydown={findKey} />
      <span class="count weak" role="status">{query ? (hits.length ? _("{n} of {total}", { n: at + 1, total: `${hits.length}${hits.length >= 10000 ? "+" : ""}` }) : _("No results")) : ""}</span>
      <button class="flat icon-only aa" class:on={matchCase} aria-pressed={matchCase} title={_("Match case")} aria-label={_("Match case")} onclick={() => ((matchCase = !matchCase), tick().then(search))}>Aa</button>
      <button class="flat icon-only" title={_("Previous match (Shift+Enter)")} aria-label={_("Previous match (Shift+Enter)")} disabled={!hits.length} onclick={() => show(at - 1)}><Icon name="up-arrow-alt" size={16} /></button>
      <button class="flat icon-only down" title={_("Next match (Enter)")} aria-label={_("Next match (Enter)")} disabled={!hits.length} onclick={() => show(at + 1)}><Icon name="up-arrow-alt" size={16} /></button>
      <button class="flat icon-only" title={_("Close (Esc)")} aria-label={_("Close (Esc)")} onclick={closeFind}><Icon name="x" size={16} /></button>
    </div>
  {/if}
  {#if stamp}
    <!-- svelte-ignore a11y_autofocus -->
    <textarea
      bind:this={field}
      bind:value={text}
      tabindex="0"
      aria-label={_("The file's text")}
      readonly={!!remote && !mine}
      oninput={() => remote && sendDoc()}
      spellcheck="false"
      autocomplete="off"
      autocapitalize="off"
      wrap="off"
      onkeydown={key}
      {onfocus}
    ></textarea>
  {:else}
    <div class="empty">
      {#if busy || remote}
        <Icon name="loader-alt" size={32} spin />
      {:else}
        {#if !(far && on === null)}<p class="weak">{path ? _("Nothing is open.") : _("This session has no file yet.")}</p>{/if}
        {#if far && on === null}
          <p class="weak">{_("This file is on {name}: it is read over that session's connection.", { name: needs })}</p>
          <button class="primary" tabindex="0" onclick={onhost}>{_("Open {name}", { name: needs })}</button>
        {:else if !far}
          <button class="primary" tabindex="0" onclick={() => choose()}><Icon name="folder-open" />{_("Choose a file…")}</button>
        {:else}
          <button tabindex="0" onclick={() => load(path, false)}><Icon name="refresh" />{_("Try again")}</button>
        {/if}
      {/if}
    </div>
  {/if}
</div>

<style>
  .file {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    background: rgba(var(--bg-rgb), var(--chrome-alpha));
  }
  .bar,
  .note {
    display: flex;
    align-items: center;
    gap: var(--gap);
    padding: 3px 8px;
    border-bottom: 1px solid var(--line);
  }
  .bar .weak {
    font-size: var(--t-s);
    white-space: nowrap;
  }
  .path {
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    color: var(--weak);
    font-family: var(--mono);
    font-size: var(--t-s);
  }
  /* whose file it is, before its path */
  .where {
    margin-inline-end: 8px;
    color: var(--fg);
    font-family: var(--ui);
  }
  .note {
    animation: fade-in var(--move) var(--ease-out);
  }
  textarea {
    flex: 1;
    min-height: 0;
    padding: 8px 13px;
    border: 0;
    border-radius: 0;
    background: none;
    color: var(--fg);
    font-family: var(--mono);
    font-size: var(--t);
    line-height: var(--dense);
    tab-size: 4;
    resize: none;
    outline: none;
  }
  /* the terminal's find bar (Terminal.svelte), under this tab's own bar */
  .find {
    position: absolute;
    top: calc(var(--bar) + 13px);
    right: 13px;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 3px;
    background: rgba(var(--panel-rgb), var(--float-alpha));
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
    box-shadow: var(--shadow-float);
    --from: -5px;
    animation: float-in var(--move) var(--ease-out);
  }
  .find input {
    width: 200px;
  }
  .find .count {
    min-width: 76px;
    padding: 0 5px;
    font-size: var(--t-s);
    text-align: right;
    white-space: nowrap;
  }
  .find .aa {
    font-size: var(--t-s);
    font-weight: 600;
  }
  .find .down :global(.icon) {
    transform: rotate(180deg);
  }
  .empty {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 13px;
  }
  .empty p {
    margin: 0;
  }
</style>
