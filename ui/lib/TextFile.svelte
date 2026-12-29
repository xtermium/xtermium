<script lang="ts">
  // A Local file tab: a text file of this computer in a plain editor (src/textfile.rs). The file
  // is read whole and written back in the encoding and with the line ends it had. A session with
  // no path, or whose file is gone, asks for the file and keeps the answer (`onpath`). A change
  // made elsewhere is taken up when nothing was typed here, and asked about when something was.
  // An HTML or Markdown file can be shown as a page instead of its text (ui/lib/preview.ts): in a frame
  // that can't run or load anything, over the editor, which stays where it is underneath.
  import { Channel, invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { onDestroy, onMount, tick, untrack } from "svelte";
  import { bytes, COOP_MSG_TEXT, type Session } from "./api";
  import { canWrap, guideColumns, lineAt, marked, TAB_SIZES, tabSize } from "./editorview";
  import { codeColours, LANGS, langOf, paint, type Lang } from "./highlight";
  import { _ } from "./i18n.svelte";
  import Icon from "./Icon.svelte";
  import { menu as menuAt } from "./menu";
  import Modal, { dialogTakesKeys } from "./Modal.svelte";
  import { aboutLink, cleanPage, drawNote, hrefOf, isPage, LIMIT, markdownCss, placeOf, PAGE, previewable, SANDBOX, themeNow, TooBig } from "./preview";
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
    given,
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
    /** A text to read and not change, with no file behind it (a container's details): Save as… keeps a copy. */
    given?: string;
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
  /** The file isn't text (or, on a server, is too long to tell): its strings can be shown. */
  let binary = $state(false);
  /** What is shown is the strings found in a file that isn't text: to read, and to save elsewhere. */
  let strings = $state(false);
  /** The text is `given`: read only, from no file. */
  const fixed = $derived(given !== undefined);
  const unsaved = $derived(stamp !== 0 && !strings && !fixed && (text !== kept || eol !== keptEol || gone));
  $effect(() => onunsaved(unsaved));
  // The backend hears at once (not with the text, a moment later): closing the window asks by it.
  $effect(() => {
    const now = unsaved;
    if (id && !remote) invoke("text_tab_unsaved", { id, unsaved: now }).catch(() => {});
  });
  $effect(() => {
    // (Without scrolling: coming back to the text puts the caret in view, and the scroll place is as it was.)
    if (active && !dialogTakesKeys()) (showing ? frame : field)?.focus({ preventScroll: true });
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
      [error, conflict, gone, binary, strings] = ["", false, false, false, false];
    } catch (e) {
      if (String(e) === "not found" && ask) return void (await choose(p));
      error = String(e) === "not found" ? _("{path} isn't there any more.", { path: p }) : String(e);
      [stamp, strings] = [0, false];
      // The words textfile.rs `NOT_TEXT` starts with; a server's file over the editor's limit may be one too.
      binary = String(e).startsWith("this file isn't") || (far && / is over the \d+ MB /.test(String(e)));
      // A server just connected to isn't ready at once (it is still signing in): tried again.
      if (far && !binary && tries++ < 20) retry = setTimeout(() => !stamp && load(p, false), 3000);
    } finally {
      busy = false;
    }
  }

  /** Shows the strings in a file that isn't text, as `strings` prints them: nothing of it can be
   *  changed here, and Save as… keeps the list in a file of its own. */
  async function showStrings() {
    busy = true;
    try {
      const found = await invoke<string>("text_strings", { path, tab: on });
      [text, kept, eol, keptEol, encoding, stamp] = [found, found, "lf", "lf", "utf-8", 1];
      [error, conflict, gone, binary, strings] = ["", false, false, false, true];
    } catch (e) {
      error = String(e);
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
    // The strings found in a file are never written over that file.
    if (!path || strings || fixed) return saveAs();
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
    const name = fixed ? session.name : far ? (path.split("/").pop() ?? "") : path;
    const to = await invoke<string | null>("pick_save", { start: strings ? `${name}.strings.txt` : fixed ? `${name}.txt` : name }).catch(() => null);
    if (!to || !(await write(to, null))) return false;
    // A list of strings is a copy to keep: the tab stays on the file it was read from.
    if (strings || fixed) toast(_("Saved to {path}.", { path: to }));
    else onpath(to);
    return true;
  }

  /** Looks whether the file changed elsewhere: taken up at once when nothing was typed here. */
  async function look() {
    if (!stamp || !path || busy || conflict || strings || fixed || document.hidden || (far && on === null)) return;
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
    opts = null;
    // The page has no text to search by this bar's way: the text is shown, as the person asked.
    previewing = false;
    finding = true;
    tick().then(() => findInput?.select());
  }
  /** Shows match `to` (wrapping round): selected in the text, its line brought to the middle. */
  function show(to: number) {
    if (!field || !hits.length) return;
    at = ((to % hits.length) + hits.length) % hits.length;
    field.setSelectionRange(hits[at], hits[at] + query.length);
    // (Counted in place: a slice and a split would copy megabytes for one number.)
    let [line, from] = [0, 0];
    for (let i = text.indexOf("\n"); i >= 0 && i < hits[at]; i = text.indexOf("\n", i + 1)) [line, from] = [line + 1, i + 1];
    field.scrollTop = Math.max(0, rowOf(line, hits[at] - from) - field.clientHeight / 2);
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

  // ---- line numbers, syntax colours, indent guides and marks ----
  // The text stays in a plain text field. The numbers stand beside it, and the same lines are drawn
  // under it (in colour for a known language, and with the guides and marks the options ask for)
  // while the field's own letters are see-through where the layer draws them. Only the lines on
  // screen are made.
  // With wrapping on, a line is as many rows tall as the browser lays it out, so nothing here
  // guesses where it breaks: the `ruler` lays each line out in the field's font, width and tab
  // size, and says how many rows it takes; where a line starts is the rows before it.
  const opt = $derived(app.settings);
  const tab = $derived(tabSize(opt?.editor_tab));
  const guidesOn = $derived(opt?.editor_guides ?? true);
  const marksOn = $derived(opt?.editor_marks ?? false);
  const pastEnd = $derived(opt?.editor_past_end ?? false);
  const previewOpen = $derived(opt?.editor_preview ?? false);
  /** Too long to be laid out wrapped as fast as it is typed in. */
  const tooBig = $derived(!canWrap(text.length));
  const wrapped = $derived(!!opt?.editor_wrap && !tooBig);
  /** Picked in the bar; null: the one the file's name or first line says. */
  let chosen = $state<Lang | null>(null);
  const lang = $derived(chosen ?? (strings ? "" : fixed ? "json" : langOf(path || session.name, text.slice(0, 200))));
  const lines = $derived(text.split("\n"));
  /** How far the field is scrolled, how tall it is and how tall a line in it is. */
  let [top, left, tall, lineHeight] = $state([0, 0, 0, 18]);
  /** The field's width and height inside its scrollbars: what it wraps at and scrolls in. 0 wide:
   *  the tab isn't shown (`display: none`), and nothing can be measured in it. */
  let [wide, high] = $state([0, 0]);
  /** `wide`, once it has stayed the same for a couple of frames: the lines are measured at this
   *  width, so dragging a pane's edge doesn't measure all of them at every step. */
  let steady = $state(0);
  let settling = 0;
  /** Counts the changes to where the lines are (the ruler took new text) and to how wide they are (a font came). */
  let [epoch, fonts] = $state([0, 0]);
  /** The field's width inside its scrollbar, as the layout has it: the sizes the page reports are
   *  whole pixels, and at a zoom of 80% the field is 1222.93 wide, where a line that just fits
   *  would break one way at 1223 and another at 1222.93. */
  const widthOf = (f: HTMLElement) => f.getBoundingClientRect().width - (f.offsetWidth - f.clientWidth);
  /** The tab came back after being hidden: its scroll place is put back (`place`). */
  let comeback = false;
  function measure() {
    if (!field) return;
    high = field.clientHeight;
    const w = widthOf(field);
    if (w === wide) return;
    const was = wide;
    wide = w;
    cancelAnimationFrame(settling);
    if (w <= 0) return;
    if (was <= 0) [steady, comeback] = [w, true];
    else settling = requestAnimationFrame(() => (settling = requestAnimationFrame(() => (steady = wide))));
  }
  function scrolled() {
    if (!field) return;
    [top, left] = [field.scrollTop, field.scrollLeft];
    // A scrollbar that came or went changes the width the text wraps at.
    if (widthOf(field) !== wide || field.clientHeight !== high) measure();
  }
  // A whole number of pixels, which the field and the lines drawn under it then share (`--line`):
  // two layers that each rounded 18.2 px their own way would drift apart down a long file.
  function readLine() {
    const around = field?.closest(".editor");
    if (around) lineHeight = Math.round(parseFloat(getComputedStyle(around).lineHeight)) || 18;
  }
  /** A sample of the editor's font, in a box of its own: it changes size when the font or its size
   *  does (a custom.css, a font setting), which the field's own box doesn't show. A wide character
   *  and an emoji come from the fallback fonts, whose widths are the font's to change as well. */
  let sample: HTMLSpanElement | undefined = $state();
  // The field's size changes with the pane, and a font that comes late changes every width.
  $effect(() => {
    if (!field) return;
    readLine();
    const watch = new ResizeObserver(measure);
    watch.observe(field);
    // (Untracked: `measure` reads `wide`, and the observers would be torn down at every change of it.)
    untrack(measure);
    let first = true;
    const typeface = new ResizeObserver(() => {
      if (first) return void (first = false);
      readLine();
      fonts++;
    });
    if (sample) typeface.observe(sample);
    const later = () => (readLine(), fonts++);
    document.fonts.addEventListener("loadingdone", later);
    return () => (watch.disconnect(), typeface.disconnect(), document.fonts.removeEventListener("loadingdone", later));
  });

  let ruler: HTMLDivElement | undefined = $state();
  /** What the ruler measured: each line's text, the rows it takes at the width, and `before[i]`,
   *  the rows all lines before line i take (one longer than the lines). */
  let shown: string[] = [];
  let rowsOf: number[] = [];
  let before = new Int32Array(1);
  let [measuredWide, measuredTab, measuredFonts, measuredLine] = [-1, -1, -1, -1];
  /** The most lines that are measured on their own: more are measured with all the others. */
  const FEW = 2000;
  /** How many rows each of `part`'s lines takes at the ruler's width: laid out there, a block for
   *  each, by the browser. The ruler is empty between times, so a change to the text doesn't have
   *  the page lay all of it out again. */
  function measureRows(part: string[]): number[] {
    const blocks = part.map((line) => Object.assign(document.createElement("div"), { textContent: line }));
    const all = document.createDocumentFragment();
    for (const b of blocks) all.appendChild(b);
    ruler!.replaceChildren(all);
    const rows = blocks.map((b) => Math.max(1, Math.round(b.offsetHeight / lineHeight)));
    ruler!.replaceChildren();
    return rows;
  }
  // Keeps the rows as the text has them. Typing measures the lines that changed; a new width, tab
  // size or font measures them all.
  $effect(() => {
    if (!ruler) return;
    const [now, w, t, f, h] = [lines, steady, tab, fonts, lineHeight, wrapped, wide];
    untrack(() => {
      // (After the lines are measured, below: the field is then put where it was.)
      if (comeback || restore !== null) tick().then(place);
      if (!wrapped) {
        if (shown.length) [shown, rowsOf, before] = [[], [], new Int32Array(1)];
        return;
      }
      // A tab that isn't shown has no size to measure at: that waits for it to come back.
      if (wide <= 0 || w <= 0) return;
      // Set here, not in the markup: that may land after this runs, and the lines would be
      // measured at the old width.
      Object.assign(ruler!.style, { width: `${w}px`, tabSize: String(t) });
      const same = w === measuredWide && t === measuredTab && f === measuredFonts && h === measuredLine && shown.length > 0;
      let [p, s] = [0, 0];
      if (same) {
        const most = Math.min(shown.length, now.length);
        while (p < most && shown[p] === now[p]) p++;
        while (s < most - p && shown[shown.length - 1 - s] === now[now.length - 1 - s]) s++;
        if (p === shown.length && p === now.length) return;
      }
      const [gone, came] = [shown.length - p - s, now.length - p - s];
      if (!same || gone > FEW || came > FEW) rowsOf = measureRows(now);
      else rowsOf = [...rowsOf.slice(0, p), ...measureRows(now.slice(p, p + came)), ...rowsOf.slice(rowsOf.length - s)];
      [shown, measuredWide, measuredTab, measuredFonts, measuredLine] = [now, w, t, f, h];
      before = new Int32Array(rowsOf.length + 1);
      for (let i = 0; i < rowsOf.length; i++) before[i + 1] = before[i] + rowsOf[i];
      epoch++;
    });
  });
  /** Where line `i` starts, in pixels down the text. */
  const startOf = (i: number) => (wrapped && before.length > 1 ? before[Math.min(i, before.length - 1)] * lineHeight : i * lineHeight);
  const heightOf = (i: number) => (wrapped ? (rowsOf[i] ?? 1) * lineHeight : lineHeight);
  /** Where the row holding column `col` of line `line` starts: the browser says, by where a range
   *  over that character sits when the line is laid out in the ruler. */
  function rowOf(line: number, col: number) {
    if (!wrapped || !ruler || !lines[line]) return startOf(line);
    const block = Object.assign(document.createElement("div"), { textContent: lines[line] });
    ruler.replaceChildren(block);
    const r = document.createRange();
    r.setStart(block.firstChild!, Math.min(col, lines[line].length));
    r.setEnd(block.firstChild!, Math.min(col + 1, lines[line].length));
    const box = r.getClientRects()[0];
    const row = box ? Math.floor((box.top - block.getBoundingClientRect().top) / lineHeight) : 0;
    ruler.replaceChildren();
    return startOf(line) + row * lineHeight;
  }
  // The line at the top is kept through a change of wrapping or of tab size, which change how tall
  // everything is, also when it changes while the tab is hidden: the line waits (`restore`) until
  // the tab is shown and measured again. `place` puts the field there.
  let [wasWrapped, wasTab, restore] = [false, 4, null as number | null];
  $effect.pre(() => {
    const [now, size] = [wrapped, tab];
    untrack(() => {
      if (now === wasWrapped && size === wasTab) return;
      // (The places of the lines are still those of the way the field was laid out.)
      if (restore === null) restore = wasWrapped && before.length > 1 ? lineAt((i) => before[i] * lineHeight, lines.length, top) : Math.floor(top / lineHeight);
      [wasWrapped, wasTab] = [now, size];
      tick().then(place);
    });
  });
  function place() {
    if (!field || wide <= 0 || (wrapped && !shown.length)) return;
    if (restore !== null) {
      field.scrollTop = startOf(restore);
      if (wrapped) field.scrollLeft = 0;
    } else if (comeback) field.scrollTop = top;
    [restore, comeback] = [null, false];
    scrolled();
  }
  // The state each line starts in (highlight.ts `paint`), as far down as was needed so far. A
  // change keeps what's above the first line that differs, so typing at the end of a long file
  // doesn't read it all again.
  let states: string[] = [""];
  let seen: string[] = [];
  let seenLang: Lang = "";
  /** The most characters of a line that get marks, and of all the lines drawn at once: a minified
   *  file is one line of megabytes, and each mark is an element of its own. */
  const MARKS_ROW = 1000;
  const MARKS_VIEW = 12000;
  type Row = { n: number; h: number; guides: number[]; spans: [cls: string, text: string, kind?: string][] };
  const view = $derived.by(() => {
    void epoch;
    const n = lines.length;
    const at = wrapped ? lineAt(startOf, n, top) : Math.floor(top / lineHeight);
    const first = Math.max(0, at - 8);
    const last = Math.min(n, (wrapped ? lineAt(startOf, n, top + tall) + 1 : Math.ceil((top + tall) / lineHeight)) + 8);
    const rows: Row[] = [];
    const drawing = !!lang || guidesOn || marksOn;
    const y = startOf(first);
    const numbers = Array.from({ length: Math.max(0, last - first) }, (_x, i) => ({ n: first + i + 1, h: heightOf(first + i) }));
    if (!drawing) return { first, last, rows, y, numbers, drawing };
    if (lang) {
      if (lang !== seenLang) states = [""];
      else if (lines !== seen) {
        let same = 0;
        while (same < seen.length && same < lines.length && seen[same] === lines[same]) same++;
        states.length = Math.min(states.length, same + 1);
      }
      [seen, seenLang] = [lines, lang];
      for (let i = states.length - 1; i < first; i++) states[i + 1] = paint(lang, lines[i], states[i])[1];
    }
    let room = MARKS_VIEW;
    for (let i = first; i < last; i++) {
      const limit = marksOn ? Math.min(MARKS_ROW, room) : 0;
      let spans: [string, string][];
      if (lang) {
        const [made, next] = paint(lang, lines[i], states[i]);
        states[i + 1] = next;
        spans = made;
      } else spans = limit ? [["", lines[i].slice(0, limit)]] : []; // (guides alone need no text)
      room -= Math.min(lines[i].length, limit);
      rows.push({ n: i, h: numbers[i - first].h, guides: guidesOn ? guideColumns(lines[i], tab) : [], spans: limit ? marked(spans, limit) : spans });
    }
    return { first, last, rows, y, numbers, drawing };
  });

  // ---- the preview of an HTML or Markdown file ----
  /** The two buttons are there: the language is HTML or Markdown, and this is the file's text. */
  const canPreview = $derived(!!stamp && !strings && previewable(lang));
  /** Preview is asked for. */
  let previewing = $state(false);
  /** Too long to be converted as fast as it is followed. */
  const tooLong = $derived(text.length > LIMIT);
  /** The page is shown, not the text. */
  const showing = $derived(previewing && canPreview && !tooLong);
  /** A saved page of this computer, by its own name (never by the language picked here). */
  const openable = $derived(!remote && !far && !strings && !!path && isPage(path));
  /** The page the frame shows, as cleaned; "" until it is made. */
  let page = $state("");
  /** How many pictures, styles and scripts the page had that aren't shown. */
  let hidden = $state(0);
  let pageError = $state("");
  let frame = $state<HTMLIFrameElement>();
  /** The address of a link that was clicked, asked about before it opens. */
  let linking = $state("");
  /** Where the page was scrolled to: kept through every new page and every visit to the text. */
  let pageAt = { x: 0, y: 0 };
  /** The app's theme changed: Markdown takes its colours again. */
  let themed = $state(0);
  let decided = false;
  let pause: ReturnType<typeof setTimeout>;
  let made = 0;
  /** A page is being made, and what came for it meanwhile (the latest only): two are never made at once. */
  let running = false;
  let again: [text: string, markdown: boolean] | null = null;
  /** How long the last page took to make: the next is waited for in proportion, so a page that costs
   *  a second isn't made again at every change. */
  let took = 0;
  const backoff = () => Math.min(5000, Math.max(250, took * 4));
  let settle: ReturnType<typeof setTimeout>;
  /** The file's last page didn't get drawn (the window went with it): it opens as text, and is
   *  made again only when Preview is pressed. */
  let unfinished = $state(false);
  const warn = $derived(unfinished && !showing && canPreview);
  /** What the backend notes a page by, outside the page's memory (src/preview.rs `Drawing`). */
  const noteKey = $derived(remote ? `ring:${remote}:${session.name}` : far ? `far:${where || needs}:${path}` : `file:${path}`);
  const note = (what: "preview_drawing" | "preview_drawn") => invoke(what, { key: noteKey, page: PAGE }).catch(() => {});
  /** While a page is being drawn the note is renewed twice a second: a window that is still there
   *  when the program is quit in the ordinary way says so, and one that has stopped (it crashed)
   *  doesn't, so only its note is kept (preview.rs `Drawing::quit`). */
  const notes = drawNote(note);
  const begin = notes.begin;
  /** The draw that made the page now in the frame. */
  let pageOf = 0;
  /** The note goes (preview.ts `drawNote`): for the draw `id` only while it has the note, for any when none is named. */
  const end = (id?: number) => notes.end(id) && clearTimeout(settle);
  /** Loads of the frame, so that only the last one clears the note. */
  let loads = 0;

  // The first time a file is shown, the setting says whether it opens as its page, unless the page
  // it made last time never got drawn.
  $effect(() => {
    if (!stamp || decided || strings) return;
    decided = true;
    untrack(() => void decide());
  });
  async function decide() {
    if (!(opt?.editor_preview && previewable(lang) && text.length <= LIMIT)) return;
    if (await invoke<boolean>("preview_unfinished", { key: noteKey, page: PAGE }).catch(() => false)) return void (unfinished = true);
    previewing = true;
  }
  // A language the page can't be made from (picked in the bar) takes the text back.
  $effect(() => {
    if (stamp && !canPreview) previewing = false;
  });

  /** The page for `source`: Markdown goes through the backend first. Both are then cleaned. */
  async function make(source: string, markdown: boolean) {
    if (running) return void (again = [source, markdown]);
    running = true;
    const [mine, began] = [++made, performance.now()];
    let drawn = false;
    try {
      // The note first, written where a crash of this page leaves it: the reading of the page, its
      // styles and its layout are what can take the window down.
      await begin(mine);
      const html = markdown ? await invoke<string>("preview_markdown", { text: source }) : source;
      if (mine !== made) return;
      hadKeys = !!frame && document.activeElement === frame;
      const done = cleanPage(html, markdown ? { head: markdownCss(themeNow()), colour: codeColours, auto: true } : { head: ":root{color-scheme:light}html{background:#fff;color:#000}" });
      [page, hidden, pageError, drawn, pageOf] = [done.html, done.left, "", true, mine];
      // Cleared once the page is up and the app answers (framed); this one if it never comes.
      clearTimeout(settle);
      settle = setTimeout(() => end(mine), 6000);
    } catch (e) {
      if (mine === made) [page, hidden, pageError] = ["", 0, whyNot(e instanceof TooBig ? e.why : typeof e === "string" ? e : "")];
    } finally {
      took = performance.now() - began;
      running = false;
      if (!drawn) end(mine);
      const next = again;
      again = null;
      if (next && showing) pause = setTimeout(() => void make(...next), backoff());
    }
  }
  /** Why a file that isn't too long for a preview still has none, in words. Whatever else went wrong
   *  is said in one plain sentence, not as the browser or the backend put it. */
  const whyNot = (why: string) =>
    why === "deep" ? _("This file is nested too deeply to preview.")
    : why === "many" ? _("This file has too many elements to preview.")
    : why === "cells" ? _("This file has too many table cells to preview.")
    : why === "slow" ? _("This file takes too long to preview.")
    : why === "long" ? _("This file is too long to preview.")
    : _("The preview couldn't be made.");
  // The page follows the text after a short pause (the first time at once), and the theme.
  $effect(() => {
    if (!showing) {
      // Back to the text: a page still on its way (the pause, Markdown at the backend) is dropped.
      clearTimeout(pause);
      made++;
      again = null;
      if (untrack(() => running || !!page)) end();
      [page, pageError] = ["", ""];
      return;
    }
    const [now, markdown] = [text, lang === "markdown"];
    if (markdown) void themed;
    clearTimeout(pause);
    pause = setTimeout(() => void make(now, markdown), untrack(() => (page ? backoff() : 0)));
  });

  /** The frame's page has loaded: it is put where it was, and what its person does in it is heard here. */
  function framed() {
    const [win, doc] = [frame?.contentWindow, frame?.contentDocument];
    if (!win || !doc) return;
    // The page is up and the app answers: the note that it was being drawn goes, once its pictures
    // are decoded and two frames have been painted (a window that never paints, hidden, is not
    // waited for past three seconds).
    clearTimeout(settle);
    const [mine, draw] = [++loads, pageOf];
    const frames = new Promise<void>((ok) => requestAnimationFrame(() => requestAnimationFrame(() => ok())));
    const pictures = Promise.all(Array.from(doc.images, (i) => i.decode().catch(() => {})));
    void Promise.race([Promise.all([frames, pictures]), new Promise((ok) => setTimeout(ok, 3000))]).then(() => mine === loads && end(draw));
    win.scrollTo(pageAt.x, pageAt.y);
    win.addEventListener("scroll", () => (pageAt = { x: win.scrollX, y: win.scrollY }));
    doc.addEventListener("click", linked, true);
    doc.addEventListener("auxclick", linked, true);
    doc.addEventListener("keydown", framedKey, true);
    doc.addEventListener("pointerdown", () => onfocus(), true);
    // Nothing is dropped on the page, and it has no menu of its own.
    // Nor is anything dragged out of it (a link or a picture into another pane).
    for (const type of ["dragover", "drop", "dragstart", "contextmenu"]) doc.addEventListener(type, (e) => e.preventDefault(), true);
    // The keyboard stays where it was: in the page only if it was there before this one was drawn.
    if (hadKeys) frame?.focus();
    hadKeys = false;
  }
  /** The page had the keyboard when it was replaced. */
  let hadKeys = false;

  /** A click, a middle click or an Enter on a link: the page never goes anywhere. A place in the
   *  page scrolls there; any other address is asked about first. */
  function linked(e: Event) {
    const a = (e.target as Element | null)?.closest?.("a[href], area[href]");
    if (!a) return;
    e.preventDefault();
    e.stopPropagation();
    const href = hrefOf(a.getAttribute("href") ?? "");
    if (!href) return;
    if (!href.startsWith("#")) return void (linking = href);
    const doc = frame?.contentDocument;
    // (The document's own method, in case the page named something after it.)
    const target = doc && Document.prototype.getElementById.call(doc, placeOf(href));
    if (target) target.scrollIntoView({ block: "start" });
    else if (doc && (href === "#" || href === "#top")) frame?.contentWindow?.scrollTo(0, 0);
  }

  /** The app's shortcuts are heard in its own page, not in the frame's: what the frame hears of
   *  them goes on to the window, and Ctrl+S saves. Nothing else the page's person types goes out. */
  function framedKey(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && !e.altKey && !e.shiftKey && e.code === "KeyS") {
      e.preventDefault();
      if (!remote) void save();
      return;
    }
    if (!(mod || e.altKey || e.key === "Escape" || /^F\d+$/.test(e.key))) return;
    const copy = new KeyboardEvent("keydown", { key: e.key, code: e.code, ctrlKey: e.ctrlKey, shiftKey: e.shiftKey, altKey: e.altKey, metaKey: e.metaKey, repeat: e.repeat, bubbles: true, cancelable: true });
    if (!frame?.dispatchEvent(copy)) e.preventDefault();
  }

  /** The question about a link answered yes: its browser (or mail program) gets it. */
  function openLink() {
    const url = linking;
    linking = "";
    invoke("preview_open_link", { url }).catch(failed);
  }
  const about = $derived(linking ? aboutLink(linking) : null);
  const openPage = () => invoke("preview_open_page", { path }).catch(failed);

  // ---- the "…" menu: the editor's options, which are the app's (Settings), so every editor follows ----
  let opts = $state<{ x: number; y: number } | null>(null);
  type Flag = "editor_wrap" | "editor_guides" | "editor_marks" | "editor_past_end" | "editor_preview";
  const flip = (k: Flag) => app.settings && (app.settings[k] = !app.settings[k]);
  /** Opens under the button, as the sidebar's order menu does: `menu()` moves it back inside the window. */
  function openOptions(e: MouseEvent) {
    e.stopPropagation();
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    opts = opts ? null : { x: document.documentElement.dir === "rtl" ? r.left : r.right, y: r.bottom + 3 };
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
  const cleanups: (() => void)[] = [];
  onMount(() => {
    // Markdown takes the app's colours: a change of theme or of accent draws it again.
    let retheme: ReturnType<typeof setTimeout>;
    // A page that goes away in good order says so (what can't, a crashed one, is left in the note).
    const goodbye = () => void note("preview_drawn");
    addEventListener("pagehide", goodbye);
    cleanups.push(() => removeEventListener("pagehide", goodbye));
    const seeTheme = new MutationObserver(() => (clearTimeout(retheme), (retheme = setTimeout(() => themed++, 100))));
    seeTheme.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "style", "class"] });
    cleanups.push(() => (seeTheme.disconnect(), clearTimeout(retheme)));
    if (remote) return watch();
    if (fixed) {
      [text, kept, stamp] = [given!, given!, 1];
      tick().then(() => field && (field.setSelectionRange(0, 0), (field.scrollTop = 0)));
      // It takes no number at the backend, so no Co-op ring shares it and no tool reads it: unlike a file's
      // strings view, this text has no file behind it and may hold what the person didn't mean to share.
      return;
    }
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
    clearTimeout(pause);
    made++;
    again = null;
    if (running || page) end();
    for (const f of cleanups) f();
    edits.then((f) => f());
    if (id) invoke("text_tab_close", { id });
    if (remote && channel) invoke("coop_close_remote", { ringTab: remote, channel }).catch(() => {});
  });
</script>

<svelte:window onclick={() => (opts = null)} />

{#snippet modes()}
  {#if canPreview}
    <div class="seg" role="group" aria-label={_("Show the file as")}>
      <button class:selected={!showing} aria-pressed={!showing} onclick={() => (previewing = false)}>{_("Text")}</button>
      <button class:selected={showing} aria-pressed={showing} disabled={tooLong} title={tooLong ? _("A file over 2 MB can't be previewed.") : _("Shows the file as a page. Scripts don't run and nothing is fetched.")} onclick={() => ((previewing = true), (unfinished = false))}>{_("Preview")}</button>
    </div>
  {/if}
{/snippet}

{#snippet more()}
  <button class="flat icon-only" title={_("Editor options")} aria-label={_("Editor options")} aria-haspopup="menu" aria-expanded={!!opts} onclick={openOptions}><Icon name="dots-vertical-rounded" /></button>
{/snippet}

<!-- Ctrl+S saves from the buttons and the page too (the text has its own handler). -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="file" onkeydown={(e) => showing && !dialogTakesKeys() && (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.code === "KeyS" && (e.preventDefault(), e.stopPropagation(), !remote && void save())}>
  {#if remote}
    <div class="bar">
      <span class="path grow"><span class="where">{where}</span>{session.name}</span>
      <span class="weak" role="status">
        {#if mine}{_("You have control: what you type goes to its owner, who saves it.")}
        {:else if controller}{_("{name} has control.", { name: nameOf(controller) })}
        {:else}{_("Shared with you to read.")}{/if}
      </span>
      {@render modes()}
      {#if mine}
        <button class="flat" onclick={() => ask(false)}>{_("Give control back")}</button>
      {:else if asks.some((a) => a.user_id === me)}
        <span class="weak">{_("Asked…")}</span>
        <button class="flat" onclick={() => ask(false)}>{_("Cancel")}</button>
      {:else if !watching}
        <button class="flat" onclick={() => ask(true)}>{_("Ask for control")}</button>
      {/if}
      {#if stamp}{@render more()}{/if}
    </div>
  {:else}
  <div class="bar">
    <!-- Words, not glyphs: the icon set has no disk, and "Save" is read faster than one is found. -->
    <button class="flat" title="Ctrl+S" disabled={!unsaved || busy} onclick={() => save()}>{_("Save")}</button>
    <button class="flat" title={far ? _("Save a copy on this computer and continue editing the copy") : _("Save under another name")} disabled={!stamp || busy} onclick={saveAs}>{_("Save as…")}</button>
    {#if !far && !fixed}<button class="flat" title={unsaved ? _("Save or reload first") : _("Open another file in this tab")} disabled={busy || unsaved} onclick={() => choose()}>{_("Open…")}</button>{/if}
    <span class="path grow" title={path}>{#if far}<span class="where">{where || needs}</span>{/if}{fixed ? session.name : path || _("No file chosen")}</span>
    {#if unsaved}<span class="weak">{gone ? _("deleted on disk, not saved") : _("not saved")}</span>{/if}
    {#if strings}<span class="weak">{_("Text found in this file. You can't change it here.")}</span>{/if}
    {#if fixed}<span class="weak">{_("You can't change this text here. Save as… keeps a copy.")}</span>{/if}
    {#if stamp && !strings && !fixed}
      {@render modes()}
      <select value={lang} title={_("Language for the colours")} aria-label={_("Language for the colours")} onchange={(e) => (chosen = e.currentTarget.value as Lang)}>
        <option value="">{_("Plain text")}</option>
        {#each LANGS as [value, name] (value)}<option {value}>{name}</option>{/each}
      </select>
      <div class="seg" role="group" title={_("Line ends, as the file is saved")} aria-label={_("Line ends, as the file is saved")}>
        <button class:selected={eol === "lf"} aria-pressed={eol === "lf"} onclick={() => (eol = "lf")}>LF</button>
        <button class:selected={eol === "crlf"} aria-pressed={eol === "crlf"} onclick={() => (eol = "crlf")}>CRLF</button>
      </div>
      <span class="weak" title={_("The file's encoding, kept as it is")}>{ENCODINGS[encoding]}</span>
    {/if}
    {#if stamp}{@render more()}{/if}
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
  {#if error}
    <div class="note error" role="alert">
      <Icon name="x-circle" /><span class="grow">{error}</span>
      {#if binary}<button disabled={busy} title={_("Lists the readable text in the file, like the strings command.")} onclick={showStrings}>{_("Show its strings")}</button>{/if}
    </div>
  {/if}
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
  {#if warn}
    <div class="note" role="status">
      <Icon name="info-circle" /><span class="grow">{_("The preview of this file didn't finish last time, so it is shown as text. Press Preview to try again.")}</span>
    </div>
  {/if}
  {#if showing && (hidden || openable)}
    <div class="note" role="status">
      <span class="grow">{hidden ? _("Pictures, styles and scripts left out: {n}", { n: hidden }) : ""}</span>
      {#if openable && unsaved}<span class="weak">{_("The browser shows the file as last saved.")}</span>{/if}
      {#if openable}<button class="flat" title={_("Opens the saved file in your browser, with its scripts.")} onclick={openPage}>{_("Open in browser")}</button>{/if}
    </div>
  {/if}
  {#if stamp}
   <div class="stage">
    <!-- Left to right whatever the interface's language: the numbers and the colours are laid out so. -->
    <div class="editor" dir="ltr" inert={showing} style:--line="{lineHeight}px" style:--tab={tab}>
      <div class="numbers" aria-hidden="true" style:width="calc({String(lines.length).length}ch + 21px)">
        <div style:transform="translateY({view.y - top}px)">{#each view.numbers as r (r.n)}<div style:height={wrapped ? `${r.h}px` : null}>{r.n}</div>{/each}</div>
      </div>
      <div class="code" bind:clientHeight={tall}>
        <!-- Lines laid out as the field lays them out, to count their rows: never seen. -->
        <div class="ruler" aria-hidden="true" bind:this={ruler}></div>
        <span class="sample" aria-hidden="true" bind:this={sample}>0000000000汉😀</span>
        {#if view.drawing}
          <div class="paint" class:wrap={wrapped} class:ghost={!lang} aria-hidden="true" style:width={wrapped ? `${steady}px` : null}>
            <div style:transform="translate({-left}px, {view.y - top}px)">
              {#each view.rows as r (r.n)}<div style:height={wrapped ? `${r.h}px` : null}>{#each r.guides as g (g)}<i class="guide" style:left="{g}ch"></i>{/each}{#each r.spans as [cls, run, kind], i (i)}<span class="{cls} {kind ? `ws ws-${kind}` : ''}">{run}</span>{/each}</div>{/each}
            </div>
          </div>
        {/if}
        <textarea
          bind:this={field}
          bind:value={text}
          class:painted={!!lang}
          class:wrapped
          style:padding-bottom={pastEnd ? `${Math.max(8, high - lineHeight - 8)}px` : null}
          tabindex="0"
          aria-label={_("The file's text")}
          readonly={(!!remote && !mine) || strings || fixed}
          oninput={() => remote && sendDoc()}
          onscroll={scrolled}
          spellcheck="false"
          autocomplete="off"
          autocapitalize="off"
          wrap={wrapped ? "soft" : "off"}
          onkeydown={key}
          {onfocus}
        ></textarea>
      </div>
    </div>
    {#if showing}
      <div class="preview">
        {#if pageError}
          <p class="reason" role="status"><Icon name="x-circle" />{pageError}</p>
        {/if}
        {#if page}
          <iframe bind:this={frame} sandbox={SANDBOX} srcdoc={page} onload={framed} title={_("Preview of {name}", { name: session.name || path.split(/[\\/]/).pop() || "" })}></iframe>
        {/if}
      </div>
    {/if}
   </div>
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

{#if linking}
  <Modal title={_("Open this link?")} onclose={() => (linking = "")}>
    {#snippet foot()}
      <button class="primary" onclick={openLink}>{_("Open")}</button>
      <!-- Cancel has the keyboard: the link is the file's, and the Enter that came here from a link would open it. -->
      <button data-enter {@attach (el) => el.focus()} onclick={() => (linking = "")}>{_("Cancel")}</button>
    {/snippet}
    <p>{_("The file links to this address. It opens outside xtermium.")}</p>
    {#if about}
      <div class="form">
        <span>{about.mail ? _("Writes to") : _("Site")}</span><b class="site">{about.where}</b>
      </div>
      {#if about.user}<p class="warn">{_("The text before @ is a user name, not the site.")}</p>{/if}
    {/if}
    <pre class="address">{linking}</pre>
  </Modal>
{/if}

{#if opts}
  <div class="menu" {@attach menuAt(() => (opts = null), opts.x, opts.y)}>
    <button role="menuitemcheckbox" aria-checked={wrapped} disabled={tooBig} title={tooBig ? _("A file over 1 MB can't wrap.") : ""} onclick={() => flip("editor_wrap")}>
      {#if wrapped}<Icon name="check" />{/if}{_("Word wrap")}{#if tooBig}<span class="weak">{_("Over 1 MB")}</span>{/if}
    </button>
    {#each TAB_SIZES as n, i (n)}
      <button class:sep={i === 0} role="menuitemradio" aria-checked={tab === n} title={_("How wide a tab is drawn. The file isn't changed.")} onclick={() => app.settings && (app.settings.editor_tab = n)}>
        {#if tab === n}<Icon name="check" />{/if}{_("Tab size {n}", { n })}
      </button>
    {/each}
    <button class="sep" role="menuitemcheckbox" aria-checked={guidesOn} onclick={() => flip("editor_guides")}>{#if guidesOn}<Icon name="check" />{/if}{_("Indent guides")}</button>
    <button role="menuitemcheckbox" aria-checked={marksOn} title={_("A dot for each space and an arrow for each tab. Copying leaves them out.")} onclick={() => flip("editor_marks")}>{#if marksOn}<Icon name="check" />{/if}{_("Show whitespace")}</button>
    <button role="menuitemcheckbox" aria-checked={pastEnd} onclick={() => flip("editor_past_end")}>{#if pastEnd}<Icon name="check" />{/if}{_("Scroll past end")}</button>
    <button class="sep" role="menuitemcheckbox" aria-checked={previewOpen} onclick={() => flip("editor_preview")}>{#if previewOpen}<Icon name="check" />{/if}{_("Open HTML and Markdown as preview")}</button>
  </div>
{/if}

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
  /* in a split pane the path gives way, never a button or the two choices beside it; in one too
     narrow for those alone, they take a second line, so none is cut off */
  .bar {
    flex-wrap: wrap;
  }
  .bar .path {
    flex: 1 1 55px;
  }
  .bar :is(button, .seg) {
    flex: none;
    flex-wrap: nowrap;
    white-space: nowrap;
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
  .editor {
    flex: 1;
    min-height: 0;
    display: flex;
    font-family: var(--mono);
    font-size: var(--t);
    line-height: var(--dense);
    /* syntax colours: the session kinds' hues, which already read on both themes */
    --syn-comment: var(--weak);
    --syn-string: var(--ok);
    --syn-keyword: var(--k-rdp);
    --syn-number: var(--k-telnet);
    --syn-name: var(--k-ssh);
    --syn-type: var(--k-shell);
    --syn-function: var(--k-browser);
    /* indent guides and whitespace marks: fainter than the numbers, still seen on both themes */
    --guide: color-mix(in srgb, var(--weak) 35%, transparent);
    --mark: color-mix(in srgb, var(--weak) 65%, transparent);
  }
  .numbers {
    flex: none;
    box-sizing: border-box;
    overflow: hidden;
    padding: 8px 8px 0 0;
    border-inline-end: 1px solid var(--line);
    color: var(--weak);
    text-align: right;
    font-variant-numeric: tabular-nums;
    user-select: none;
    -webkit-user-select: none;
  }
  .numbers div div,
  .paint div div {
    height: var(--line);
    line-height: var(--line);
    white-space: pre;
  }
  /* wrapped: a line is as tall as its rows (set on it), and breaks where the field breaks */
  .paint.wrap div div {
    white-space: pre-wrap;
    overflow-wrap: break-word;
  }
  .paint div div {
    position: relative;
  }
  .code {
    position: relative;
    flex: 1;
    min-width: 0;
  }
  /* The editor and, over it when the page is shown, the page: the editor stays laid out underneath,
     so the scroll place, the selection and the undo history are as they were when it comes back. */
  .stage {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .editor[inert] {
    visibility: hidden;
  }
  /* The page has an edge of its own, so nothing in it passes for the app: a dialog drawn by a page is
     seen as a picture in the pane, and the app's real questions come up over the whole window. */
  .preview {
    position: absolute;
    inset: var(--gap);
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: var(--r-control);
  }
  .reason {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: var(--gap);
    height: 100%;
    margin: 0;
    padding: 21px;
    color: var(--weak);
    text-align: center;
  }
  .site {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .preview iframe {
    display: block;
    width: 100%;
    height: 100%;
    border: 0;
  }
  .address {
    margin: 0;
    padding: 8px 13px;
    max-height: calc(var(--row) * 6);
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    direction: ltr;
    unicode-bidi: bidi-override;
    text-align: left;
    font-family: var(--mono);
    font-size: var(--t-s);
    user-select: text;
    background: var(--raised);
    border-radius: var(--r-control);
  }
  /* the same lines as the field's, in colour, exactly under them */
  .paint {
    position: absolute;
    inset: 0;
    overflow: hidden;
    box-sizing: border-box;
    padding: 8px 13px;
    tab-size: var(--tab);
    pointer-events: none;
  }
  /* no language: the field's own letters show, and this layer draws only guides and marks */
  .paint.ghost span {
    color: transparent;
  }
  .guide {
    position: absolute;
    top: 0;
    width: 1px;
    height: var(--line);
    background: var(--guide);
  }
  /* A mark is the background of the space or tab it marks, which stays in the text: nothing is added
     to a line, and a space that hangs past the end of a wrapped row hangs with its mark. */
  .paint .ws-sp {
    background: radial-gradient(circle at center, var(--mark) 0 1.2px, transparent 1.6px);
  }
  .paint .ws-tab {
    background:
      linear-gradient(var(--mark), var(--mark)) left 1px center / calc(100% - 3px) 1px no-repeat,
      linear-gradient(to top right, transparent calc(50% - 0.6px), var(--mark) calc(50% - 0.6px) calc(50% + 0.6px), transparent calc(50% + 0.6px)) right 1px top calc(50% - 3px) / 4px 3px no-repeat,
      linear-gradient(to bottom right, transparent calc(50% - 0.6px), var(--mark) calc(50% - 0.6px) calc(50% + 0.6px), transparent calc(50% + 0.6px)) right 1px bottom calc(50% - 3px) / 4px 3px no-repeat;
  }
  /* lines laid out as the field lays them out, to count their rows; never seen, and empty between measurements */
  .ruler {
    position: absolute;
    top: 0;
    left: 0;
    height: 0;
    overflow: hidden;
    visibility: hidden;
    pointer-events: none;
    box-sizing: border-box;
    padding: 0 13px;
    font: inherit;
    line-height: var(--line);
    tab-size: var(--tab);
    white-space: pre-wrap;
    overflow-wrap: break-word;
    text-align: left;
    unicode-bidi: normal;
  }
  .sample {
    position: absolute;
    display: inline-block;
    visibility: hidden;
    pointer-events: none;
    white-space: pre;
  }
  .ruler :global(div) {
    min-height: var(--line);
  }
  .paint .c {
    color: var(--syn-comment);
  }
  .paint .s {
    color: var(--syn-string);
  }
  .paint .k {
    color: var(--syn-keyword);
  }
  .paint .n {
    color: var(--syn-number);
  }
  .paint .p {
    color: var(--syn-name);
  }
  .paint .t {
    color: var(--syn-type);
  }
  .paint .f {
    color: var(--syn-function);
  }
  /* CSV columns, one hue after another */
  .paint .v1 {
    color: var(--syn-name);
  }
  .paint .v2 {
    color: var(--syn-string);
  }
  .paint .v3 {
    color: var(--syn-number);
  }
  .paint .v4 {
    color: var(--syn-keyword);
  }
  .paint .v5 {
    color: var(--syn-type);
  }
  textarea {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    box-sizing: border-box;
    padding: 8px 13px;
    border: 0;
    border-radius: 0;
    background: none;
    color: var(--fg);
    font: inherit;
    line-height: var(--line);
    tab-size: var(--tab);
    white-space: pre;
    overflow-wrap: normal;
    resize: none;
    outline: none;
    /* its own text runs left to right too (app.css sets fields the other way round in Arabic) */
    text-align: left;
    unicode-bidi: normal;
  }
  textarea.wrapped {
    white-space: pre-wrap;
    overflow-wrap: break-word;
  }
  .menu .weak {
    margin-inline-start: auto;
    padding-inline-start: 13px;
    font-size: var(--t-s);
  }
  /* The letters are the coloured ones under it; the caret and the selection stay its own. */
  textarea.painted {
    color: transparent;
    caret-color: var(--fg);
  }
  textarea.painted::selection {
    color: transparent;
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
    border: 1px solid var(--float-line);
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
