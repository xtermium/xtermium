// The keys a text names, so they can be drawn as key caps (Keys.svelte, tooltip.ts). They are found in
// the text itself, by the names the translations use, so no text needs marks a translator could lose.

const MOD = "(?:Ctrl|Strg|Alt|Shift|Umschalt|Mayús|Maj|Vaihto|Skift|Meta|Win|Super)";
/** Keys a sentence may name alone. */
const ALONE = "Enter|Return|Eingabetaste|Eingabe|Intro|Entrée|回车|Escape|Esc|Échap|Backspace|Rücktaste|Retroceso|Retour arrière|Askelpalautin|Tilbaketast|Backsteg";
const NAMED = `(?:${ALONE}|Delete|Del|Entf|Supr|Suppr|Insert|Home|End|PageUp|PageDown|Arrow(?:Left|Right|Up|Down)|Tab|Space|Wheel|F\\d{1,2})`;
/** Latin letters and digits: a key's name isn't part of a longer word. Other scripts may touch it ("وShift"). */
const L = "[\\p{Script=Latin}\\d]";
const CHORD = `(?<!${L})(?:${MOD}\\+)+(?:${NAMED}(?!${L})|\\p{L}(?!\\p{L})|[^\\s\\p{L}])`;
const SIGNS = `[⌃⌥⇧⌘]+(?:${NAMED}(?!${L})|\\p{L}(?!\\p{L})|[^\\s\\p{L},、()⌃⌥⇧⌘])`;
const F = `(?<!${L})F\\d{1,2}(?!${L})`;

const CHORDS = new RegExp(`(${CHORD}|${SIGNS}|${F})`, "u");
/** Tab is also what the app calls its tabs: alone it is a key only right before Shift+Tab. */
const BARE = new RegExp(`(${CHORD}|${SIGNS}|${F}|(?<!${L})(?:${ALONE}|${MOD}|R)(?!${L})|[⌃⌥⇧⌘]|(?<!${L})Tab(?=.{1,7}${MOD}\\+Tab))`, "u");

/** `text` cut at its keys: plain text at the even places, keys at the odd ones. Keys named alone
 *  ("press Enter") only when `bare`, for sentences known to name some: "Enter" is also a word. */
export const keyParts = (text: string, bare = false): string[] => text.split(bare ? BARE : CHORDS);

/** Any chord, one with a key of no name here too ("Ctrl+ContextMenu"); a comma is one only at the end. */
const KEY = `(?:(?:${MOD}\\+)+|[⌃⌥⇧⌘]+)(?:[^\\s,()（）]+|[,()](?=[)）]$))|F\\d{1,2}|${ALONE}`;
const ENDING = new RegExp(`\\s*[(（]((?:${KEY})(?:, (?:${KEY}))*)[)）]$`, "u");

/** A tooltip's words, and the shortcuts it ends in: "Snippets (Ctrl+Shift+S)". */
export function tipParts(text: string): [string, string[]] {
  const m = ENDING.exec(text);
  // Split at ", " alone: the comma of "Ctrl+," has no space after it.
  return m ? [text.slice(0, m.index), m[1].split(", ")] : [text, []];
}
