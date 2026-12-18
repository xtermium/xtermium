// Terminal colour schemes from elsewhere: terminal.sexy's JSON export (also its catalogue's
// files), and Windows Terminal's scheme JSON (the big scheme collections publish every scheme so).

/** As src/settings.rs `Scheme`: colours are 0xRRGGBB. */
export type Scheme = { name: string; bg: number; fg: number; cursor: number; selection: number; ansi: number[] };

/** Whether its ground is a light one. */
export const isLight = (bg: number) => 0.2126 * (bg >> 16) + 0.7152 * ((bg >> 8) & 255) + 0.0722 * (bg & 255) > 127.5;

/** The built-in schemes, a pair for each family: its name, then its dark and its light scheme (as
 *  src/settings.rs `PAIRS`). "<family> Auto", and "Auto" for xtermium's, follows the theme. */
export const PAIRS = [
  ["xtermium", "xtermium Dark", "xtermium Light"],
  ["Solarized", "Solarized Dark", "Solarized Light"],
  ["Catppuccin", "Catppuccin Mocha", "Catppuccin Latte"],
] as const;

/** The family a pick of `name` is in, and which of its two (or neither: it follows the theme); none for
 *  one of your own. */
export function pairOf(name: string): { family: string; mode: "dark" | "light" | "auto" } | null {
  for (const [family, dark, light] of PAIRS) {
    if (name === dark || name === light) return { family, mode: name === dark ? "dark" : "light" };
    if (name === `${family} Auto` || (name === "Auto" && family === "xtermium")) return { family, mode: "auto" };
  }
  return null;
}

/** The scheme in effect by its `name`, a family's "Auto" being the theme's own (as src/settings.rs `scheme`). */
export function schemeOf(name: string, all: Scheme[], dark: boolean) {
  const pair = PAIRS.find(([f]) => name === `${f} Auto` || (name === "Auto" && f === "xtermium"));
  const wanted = pair ? (dark ? pair[1] : pair[2]) : name;
  return all.find((s) => s.name === wanted) ?? all[0];
}

const WT = ["black", "red", "green", "yellow", "blue", "purple", "cyan", "white"];

/** `#rgb` or `#rrggbb` → 0xRRGGBB. */
function hex(v: unknown): number {
  let s = String(v ?? "").trim().replace(/^#/, "");
  if (/^[0-9a-f]{3}$/i.test(s)) s = [...s].map((c) => c + c).join("");
  if (!/^[0-9a-f]{6}$/i.test(s)) throw new Error(`"${v}" isn't a colour`);
  return parseInt(s, 16);
}

/** A scheme from JSON text; `fallback` names it when the file doesn't. */
export function parseScheme(text: string, fallback: string): Scheme {
  let j: Record<string, unknown>;
  try {
    j = JSON.parse(text);
  } catch {
    throw new Error("That isn't JSON.");
  }
  let ansi: number[];
  if (Array.isArray(j.color) && j.color.length >= 16) ansi = j.color.slice(0, 16).map(hex); // terminal.sexy
  else if (WT.every((k) => k in j)) {
    const bright = (k: string) => j["bright" + k[0].toUpperCase() + k.slice(1)] ?? j[k];
    ansi = [...WT.map((k) => hex(j[k])), ...WT.map((k) => hex(bright(k)))]; // Windows Terminal
  } else throw new Error("Expected terminal.sexy JSON (a 16-colour \"color\" list) or a Windows Terminal scheme.");
  const fg = hex(j.foreground);
  const bg = hex(j.background);
  const name = String(j.name || fallback).trim() || "Imported";
  return { name, bg, fg, cursor: j.cursorColor ? hex(j.cursorColor) : fg, selection: j.selectionBackground ? hex(j.selectionBackground) : ansi[8], ansi };
}
