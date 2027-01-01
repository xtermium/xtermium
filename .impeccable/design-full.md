---
name: xtermium
description: A terminal and session manager for sysadmins, in the brand's near-black chrome with one phosphor amber accent and a cable colour per kind of connection.
colors:
  gold: "#ffb000"
  gold-ink: "#050506"
  gold-soft: "rgba(255, 176, 0, 0.14)"
  mark: "#f2f2f2"
  k-ssh: "#5c8df0"
  k-shell: "#33b8a6"
  k-serial: "#b5c14a"
  k-rdp: "#9c70e6"
  k-browser: "#dd6b9c"
  k-telnet: "#d98a4a"
  k-winrm: "#4aa8d9"
  k-vnc: "#c46fd1"
  k-kvm: "#8fa3b8"
  k-agent: "#ec6a6a"
  k-coop: "#c9b48a"
  k-file: "#d8d2bc"
  k-files: "#78c26e"
  k-containers: "#3cbfd6"
  ok: "#4fc08d"
  warn: "#e0b04a"
  error: "#ec6a6a"
  error-ink: "#200a0a"
  window: "#0b0b0d"
  deep: "#08080a"
  bg: "#0b0b0d"
  panel: "#0b0b0d"
  raised: "#17171b"
  hover: "#202025"
  line: "#2c2c33"
  field-line: "#2c2c33"
  fg: "#e6e6e1"
  weak: "#9d9da6"
typography:
  prompt:
    fontFamily: "JetBrains Mono Variable, Cascadia Mono, Consolas, monospace"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.4
  headline:
    fontFamily: "Segoe UI Variable Text, Segoe UI, system-ui, -apple-system, Ubuntu, sans-serif"
    fontSize: "16.5px"
    fontWeight: 600
    lineHeight: 1.618
    letterSpacing: "-0.025em"
  title:
    fontFamily: "Segoe UI Variable Text, Segoe UI, system-ui, -apple-system, Ubuntu, sans-serif"
    fontSize: "14.5px"
    fontWeight: 600
    lineHeight: 1.4
    letterSpacing: "-0.01em"
  body:
    fontFamily: "Segoe UI Variable Text, Segoe UI, system-ui, -apple-system, Ubuntu, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.4
  body-strong:
    fontFamily: "Segoe UI Variable Text, Segoe UI, system-ui, -apple-system, Ubuntu, sans-serif"
    fontSize: "13px"
    fontWeight: 500
    lineHeight: 1.4
  prose:
    fontFamily: "Segoe UI Variable Text, Segoe UI, system-ui, -apple-system, Ubuntu, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.618
  label:
    fontFamily: "Segoe UI Variable Text, Segoe UI, system-ui, -apple-system, Ubuntu, sans-serif"
    fontSize: "11.5px"
    fontWeight: 400
    lineHeight: 1.4
  label-mono:
    fontFamily: "JetBrains Mono Variable, Cascadia Mono, Consolas, monospace"
    fontSize: "11.5px"
    fontWeight: 400
    lineHeight: 1.4
  mono:
    fontFamily: "JetBrains Mono Variable, Cascadia Mono, Consolas, monospace"
    fontSize: "0.92em"
    fontWeight: 400
rounded:
  control: "3px"
  menu: "5px"
  window: "8px"
  round: "50%"
spacing:
  "1": "1px"
  "2": "2px"
  "3": "3px"
  "5": "5px"
  "8": "8px"
  "13": "13px"
  "21": "21px"
  "34": "34px"
  gap: "5px"
  panel-gap: "8px"
  row: "21px"
  control: "26px"
  bar: "34px"
  titlebar: "42px"
components:
  button:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.fg}"
    typography: "{typography.body}"
    rounded: "{rounded.control}"
    padding: "3px 8px"
    height: "{spacing.control}"
  button-hover:
    backgroundColor: "{colors.hover}"
  button-primary:
    backgroundColor: "{colors.gold}"
    textColor: "{colors.gold-ink}"
    rounded: "{rounded.control}"
    padding: "3px 8px"
    height: "{spacing.control}"
  button-primary-hover:
    backgroundColor: "color-mix(in srgb, #ffb000 86%, white)"
  button-danger:
    backgroundColor: "{colors.error}"
    textColor: "{colors.error-ink}"
    rounded: "{rounded.control}"
    padding: "3px 8px"
    height: "{spacing.control}"
  button-danger-quiet:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.error}"
    rounded: "{rounded.control}"
    padding: "3px 8px"
    height: "{spacing.control}"
  button-on:
    backgroundColor: "{colors.gold-soft}"
    textColor: "{colors.gold}"
  button-flat:
    backgroundColor: "transparent"
    textColor: "{colors.fg}"
  button-flat-hover:
    backgroundColor: "{colors.raised}"
  button-icon-only:
    padding: "3px 5px"
    height: "{spacing.control}"
  segment:
    backgroundColor: "{colors.deep}"
    textColor: "{colors.weak}"
    rounded: "{rounded.control}"
    padding: "2px 8px"
    height: "{spacing.control}"
  input:
    backgroundColor: "{colors.deep}"
    textColor: "{colors.fg}"
    rounded: "{rounded.control}"
    padding: "3px 8px"
    height: "{spacing.control}"
  menu:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.menu}"
    padding: "3px"
    width: "190px"
  menu-item:
    backgroundColor: "transparent"
    rounded: "2px"
    padding: "3px 8px"
    height: "{spacing.control}"
  menu-item-hover:
    backgroundColor: "{colors.raised}"
  tab:
    backgroundColor: "transparent"
    textColor: "{colors.weak}"
    rounded: "{rounded.window}"
    padding: "0 3px"
    height: "{spacing.bar}"
  tab-hover:
    backgroundColor: "{colors.raised}"
  tab-active:
    backgroundColor: "{colors.hover}"
    textColor: "{colors.fg}"
  title-bar:
    backgroundColor: "transparent"
    textColor: "{colors.weak}"
    height: "{spacing.titlebar}"
  title-tool:
    backgroundColor: "transparent"
    textColor: "{colors.weak}"
    rounded: "{rounded.control}"
    size: "{spacing.control}"
  title-tool-new:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.fg}"
    rounded: "{rounded.control}"
    size: "{spacing.control}"
  guide:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.menu}"
    padding: "3px"
    width: "min(610px, 100%)"
  guide-step:
    backgroundColor: "transparent"
    textColor: "{colors.fg}"
    typography: "{typography.body-strong}"
    rounded: "2px"
    padding: "3px 8px"
  guide-step-open:
    backgroundColor: "{colors.hover}"
    padding: "5px 8px 8px"
  guide-step-done:
    textColor: "{colors.weak}"
    typography: "{typography.body}"
  title-field:
    backgroundColor: "{colors.deep}"
    textColor: "{colors.weak}"
    typography: "{typography.body}"
    rounded: "{rounded.control}"
    padding: "0 8px"
    height: "{spacing.control}"
    width: "clamp(233px, 38vw, 610px)"
  rack-row:
    textColor: "{colors.fg}"
    padding: "0 5px"
    height: "calc({spacing.row} + 2px)"
    rounded: "the tabs' (min of the panels' radius and 8px)"
  rack-row-current:
    backgroundColor: "{colors.hover}"
  rack-row-chosen:
    backgroundColor: "{colors.gold-soft}"
  panel:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.window}"
  dialog:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.window}"
    padding: "13px"
    width: "610px"
  palette:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.menu}"
    padding: "5px"
    width: "610px"
  status-bar:
    backgroundColor: "{colors.panel}"
    textColor: "{colors.weak}"
    typography: "{typography.label}"
    padding: "0 8px"
    height: "{spacing.row}"
  tag:
    backgroundColor: "{colors.gold-soft}"
    textColor: "{colors.gold}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "0 5px"
  toast:
    backgroundColor: "{colors.panel}"
    textColor: "{colors.fg}"
    rounded: "{rounded.menu}"
    padding: "5px 13px"
  kbd:
    backgroundColor: "{colors.deep}"
    typography: "{typography.label-mono}"
    rounded: "{rounded.control}"
    padding: "0 5px"
---

# Design System: xtermium

## Overview

**Creative North Star: "The Operator's Rack"**

xtermium is a rack of live connections, in the brand's world: the operator's terminal of the
website (xtermium.com) and the brand kit, carried into the app. The chrome is the website's
near-black ground, one colour throughout and set apart by hairlines; only what the hand acts on steps
off it. Each kind of connection has its own hue, the way cables on a patch panel are
colour-coded: SSH is cobalt, RDP violet, serial chartreuse. One phosphor amber accent marks where
you are and what you picked. Nothing else is coloured, so a glance at the rack tells you which
kind of session each row and tab is, and a glance at the amber tells you where the keyboard is.
The start screen waits at the website's prompt, `~/xtermium $` and a blinking amber block cursor,
over the brand kit's logo.

The feel is quiet and exact, as dense as a modern code editor: 13px text, 26px controls, 21px
rows, small precise corners. The whole interface is in the system face, so the app reads as a
native tool; JetBrains Mono, the brand's face, is kept for what is read character by character
(code, commands, keys, fingerprints, passcodes). The sidebar (the session rack), the tab area
with its panes and the file panel are rounded panels floating 8px apart (`--panel-gap`) on a window of
the work's own colour (`#0b0b0d`, white on light), set apart by hairlines; the activity bar down
the window's edge sits on the window itself, as the title bar does above. They are flat at rest
and are told apart by tone and hairline, not by shadow. Only things
that float above the work cast a shadow: menus, the command palette, toasts. A dialog is solid and
set off by its scrim.

Every proportion comes from the golden ratio (φ ≈ 1.618). Spacing steps along the Fibonacci
scale, padding pairs keep both values on it with the horizontal at least the vertical, type steps
by a quarter of φ (rounded to the half pixel), and dialogs are 377, 610 or 987px wide. Settings is
a golden rectangle, 987 × 610. `ui/lib/scale.test.ts` enforces, in `npm test`, that padding,
margin, gap, inset, offsets and border-radius are on the scale and that every `font-size` is a
token; widths, heights and line-heights follow the scale by convention (the token audit at the
end names the exceptions).

**Key Characteristics:**
- Near-black neutrals in six tonal steps (the website's ground, surfaces and hairlines), a dark
  theme by default and a full light theme.
- One accent, Phosphor Amber, which the user can change. It is never decoration.
- Fourteen cable colours (thirteen session types and Co-op's shared tabs), used to say "this is an SSH/RDP/… thing".
- The system face for the whole interface; JetBrains Mono only for code, commands, keys, fingerprints and passcodes.
- The brand kit's horizontal logo on the start screen and in Settings › About; its own amber and
  white stay inside it.
- Fibonacci spacing (1 2 3 5 8 13 21 34px) and five type sizes, both enforced by a test.
- Rounded panels on a window of the work's own colour, the activity bar on the window itself. Flat at rest; shadows only on floating layers.
- Icon-only tool buttons with tooltips. Boxicons SVGs. Session and folder icons are duotone, in their kind's hue, and move on hover; interface icons only spin or pulse while something waits.
- Right-to-left ready: logical properties throughout, with flips for chevrons, menus and carets.

## Colors

Near-black neutral greys, one phosphor amber, and a set of connection hues that act as cable
colours.

### Primary
- **Phosphor Amber** (`gold`): the accent and the only one, the website's phosphor (`#ffb000`; on the
  light theme ink as text or a line, amber only as a fill, a wash or a mark, below). The token keeps its earlier name, `--gold`. It marks focus
  (`:focus-visible` outline, field borders), toggles that are on and options that are picked
  (with `gold-soft` behind amber text), links that go to another place, drop targets, the focused
  pane's outline, the active Settings page's edge, the start screen's prompt sigil and block
  cursor, and fill on the single primary button of a dialog. Users can change it (Settings ›
  Appearance shows the default as "Amber (default)"): the presets are Coral `#f0776a`, Green `#7fd88f`, Teal `#4fc9c0`, Blue `#6ea8fe` and Violet
  `#b592f5`, five hues a step apart and each light enough to carry dark text as a fill, then any
  colour from the picker: with the amber, seven ways (`ACCENTS` in `api.ts`). On the
  light theme any accent does what the amber does: text and lines stay ink, and the colour itself
  is the fill, the wash and the marks, so no darkened (mustard or brown) accent shows as text.
  With the default amber the tokens are `ui/app.css`'s own static values; with a custom accent the
  app sets `--gold` as `light-dark(#141414, colour)`, `gold-fill` as the colour, and derives
  `gold-ink` and `gold-fill-ink` (`#111` or white, by luminance) and `gold-soft` (14%, 22% on
  light) at runtime (`App.svelte`). So never hard-code its hex in a component; use `var(--gold)`.
  The few places that must show the default whatever accent is picked (its own swatch in
  Settings › Appearance, a colour field with nothing picked yet, a Co-op ring's owner) take it
  from one name, `AMBER` in `api.ts`.
- **Amber Ink** (`gold-ink`): text on a solid amber fill (the primary button): the ground,
  `#050506`, on dark, and white on light, where `gold` is ink; `#111` or white, whichever reads,
  on a custom accent.
- **Amber Fill** (`gold-fill`, `gold-fill-ink`): the accent where it is a fill or a mark rather
  than text or a line: the primary button, the focused pane's ring, checkboxes, sliders, selected
  text, the start screen's block cursor. The gold itself on dark; `#ffb000` under `#141414` on
  light (9.4:1), and the picked colour itself, with `#111` or white, for a custom accent.
- **Amber Wash** (`gold-soft`): the translucent tint (14%, 22% amber on light) behind picked rows, search hits, a
  setting a search points at, tags and drop zones. The sidebar's drop-into-folder highlight is a
  stronger mix, 18% amber, to tell "into" from "before" (the amber line).

The broadcast marker in a status bar reads the accent through `--broadcast`, an alias of `--gold`
(as `--fwd` and `--back` alias kind hues for tunnels). On light it is the accent's fill
(`gold-fill`, amber), and since amber text doesn't read there, the status bar's marker is an amber
chip with `gold-fill-ink` text, as the light theme shows amber elsewhere: as a fill.

### Secondary
The connection hues, one per kind of session (`--k-*`), keyed like cable colours:
- **Cobalt** (`k-ssh`): SSH. Also forward tunnels (`--fwd`).
- **Teal** (`k-shell`): local shells. Also reverse tunnels (`--back`).
- **Chartreuse** (`k-serial`): serial lines.
- **Violet** (`k-rdp`): RDP desktops.
- **Rose** (`k-browser`): websites.
- **Copper** (`k-telnet`): telnet.
- **Cyan** (`k-winrm`): WinRM.
- **Orchid** (`k-vnc`): VNC.
- **Bare Titanium** (`k-kvm`): BMC consoles, deliberately the least coloured.
- **Ember** (`k-agent`): AI-agent tabs. It shares its value with `error`, an accepted collision:
  an agent tab is told by its icon and connector, a failed one by the `error` dot and title, never
  by the hue alone.
- **Champagne** (`k-coop`): tabs shared with you in a Terminal Co-op ring.
- **Paper** (`k-file`): local and server files in an editor tab.
- **Fern** (`k-files`): Files sessions, the two-column file manager (`#3f7f2f` on light).
- **Lagoon** (`k-containers`): Containers sessions, where Docker, Podman and Kubernetes run (`#0d7f99` on light). Its hue sits between the shell's teal and WinRM's blue, away from SSH's blue and the greens.

They colour a session's icon (always), its tab's icon (always) and the
tile behind a kind glyph (15% of the hue). Components read them through
a local `--kind`.

**The editor's syntax colours** are the one other place they appear, as the text's own colours and never as chrome
(`TextFile.svelte`, `--syn-*`): comments `weak`, strings `ok`, keywords `k-rdp`, numbers `k-telnet`, names `k-ssh`,
types `k-shell`, functions `k-browser`.

**Violet.** No chrome is violet and no new colour is. It is only RDP's cable hue (with the editor's keywords, which
borrow it), one of the accent presets and one of the mark swatches, both of which the person picks.

**Marks.** A person can mark a session, a folder or a tab with a colour (`COLORS` in `api.ts`:
nine swatches, no amber, plus any colour). A mark never takes a kind hue's place: it tints the
session's or folder's name (`.tinted`, its Oklab lightness held to at least `--tint-lo`, 0.72, on
dark and at most `--tint-hi`, 0.48, on light, so every swatch reads at 4.8:1 or better while
keeping its hue), in the rack and on its
tab. A folder and a profile have no kind, so their icons wear the mark too, held to the same
lightness (`marked` in `api.ts`): raw, the swatches are 2:1 to 3.6:1 on white. A folder's mark carries
down to every name inside it, under each session's own.

### Tertiary
Status, kept apart from the kind hues:
- **Live Green** (`ok`): connected (the status dot, the dot on a session's icon in the rack).
- **Amber** (`warn`): waiting, slow, or a dead tab's title; the border of the reconnect bar.
  On light, a warning paragraph (`p.warn`, `.row.warn`, or a row holding a `span.warn`, as the
  MCP token warning and the missing recovery passphrase) is a box instead: ink text on
  `warn-wash` (amber `#ffb000` at 22%) inside a 1px `warn-fill` border at 55%, `5px 8px`
  inside, its icon in `warn`. Dark text in the warning's own colour reads as rust on white.
  Short warnings inside a line (a shortcut's clash, a dead tab's name) keep `warn` text.
- **Signal Red** (`error`): disconnected, failures, the hover of a menu's
  destructive item (14% wash behind red text), and the fill of a danger button.
- **Red Ink** (`error-ink`): text on a solid red fill (a danger button).

### Neutral
From the back of the window to the hand, the website's near-black, with no blue in it:
- **Ground** (`window`): the window itself, showing in the gaps between panels and split panes.
- **Inset Well** (`deep`): wells set into a panel: text fields, `kbd`, segmented controls, the
  sidebar's status pill, code snippets. In the light theme it is white, the lightest step.
- **Base** (`bg`): the content area under the tabs and the
  sidebar's panel, so the sessions and the work read as one.
- **Surface** (`panel`): the tab strip, the file panel, the status bar, and every
  floating layer (menus, palette, toasts at 98% opacity, solid with the Transparent effect
  on; dialogs always solid). It is the ground's own colour, near-black or white, told apart by hairlines: a grey step
  here read as a leftover of another theme. On dark, over a shader, the ground looks darker the stronger the shader is, and
  `deep`, `bg` and `panel` go along (`--ground`, `data-shader` in `ui/app.css`).
- **Raised** (`raised`): button faces, menu-item hover, the current Settings page, scrollbar
  thumbs.
- **Lit** (`hover`): a button under the pointer.
- **Hairline** (`line`): every 1px border and divider. Its colour and opacity are the user's (Settings › Appearance, Border colour and Border opacity); `hairline` is the theme's own grey: `line` is that by default, and what a control needs to be seen (a field, a segment, a key cap, a progress track) always takes it. `float-line`, the edge of what floats (menus, dialogs, toasts), takes the picked colour but never fades.
- **Ink** (`fg`): primary text.
- **Muted** (`weak`): secondary text, form labels, idle tabs and tool buttons, counts, the
  start screen's prompt.
- **Mark** (`mark`): the logo's three large tiles and its wordmark, `#f2f2f2` on dark and the
  brand's charcoal `#141414` on light, as the brand kit draws them. Nothing else.

**Picked, current, lit.** Three surfaces say three things, and components keep them apart:
*picked* (an option that is on, a chosen row of a multi-selection, a search hit) is the amber
wash, `gold-soft`, with amber text on a toggle (`button.on`) and `fg` on a row (`.chosen`);
*current* (the palette's keyboard row, the tab in use in the All tabs menu, the current Settings page) is `raised` with a
2px amber inset edge (`.current`; the rack's own `.current` row is drawn as the focused tab is, Navigation); *lit* is under the pointer: a flat thing (a menu item, a list
row, `button.flat`) takes `raised`, a filled button takes `hover`. A picked button's edge is
`gold-fill` (`--picked-line`), at 55% on dark and solid on light: amber on both themes, where the
light theme's ink `gold` would draw a black box.

The light theme (`:root[data-theme="light"]` in `ui/app.css`) redefines every token above with
the same roles, in neutral greys with no blue tint and text in the brand's charcoal `#141414`. It
draws the same elements as dark, in other colours (one exception: links, under Buttons). It
reads like a light desktop app: a white ground (`window` `#ffffff`, as white as where the work and
the fields are, `bg`, `deep`) with panels of the same white (`#ffffff`), `raised` `#f0f0f3`,
`hover` `#e6e6ea`, hairlines `#b4b4bb` (dark enough to set the panels apart on white), soft two-layer shadows and a light scrim. A field's edge is
its own token, `field-line` (`hairline` on dark): `#8e8e94` on light, 3.3:1 on `panel`, since a white
field on a white panel has nothing else to show where it is. It is neutral first: what the
accent says as text or a line (links, focus, a field's border, a tag's or a picked option's text) is
said in ink, `gold` `#141414`, with links underlined. The dark theme's amber `#ffb000` stays only
where it reads: as a fill under ink (`gold-fill`, 9.4:1), as a 22% wash behind ink (tags, picked
rows and toggles, search hits), and as marks (the focused
pane's ring, the terminal's and the start screen's cursor, slider knobs, checkboxes). As text it
would be 1.7:1 on these surfaces, and a darker amber that passes turns brown. The pane ring is a
mark at about 1.5:1 on the ground, under the 3:1 a graphic asks, kept amber because it says where
the keyboard is in the same colour on both themes. `weak`, `ok`, `warn` and `error` hold 4.5:1 on `panel`,
`raised` and `hover` (a button under the pointer; checked 2026-11-09: `weak` 5.04 on `hover`,
`error` 5.82, `warn` 4.67 (`#a34800`, a burnt orange: the old `#745000` read as mustard), `ok`
6.35), and the kind hues darken to hold contrast on the light greys (serial `#5a7d14` and Co-op
`#7a5f52`, away from olive and khaki). Nothing on light is a dark yellow: one dark enough to read
turns mustard, so yellows become orange. The terminal's highlight rules keep one colour each,
made for dark terminals; when a terminal's background is light, each is darkened in OKLCH just
enough to hold 4.5:1 on it, keeping its hue, with yellows taking `warn`'s orange
(`settings::readable`): on white, errors `#d14352`, warnings `#b95c22`, ok `#2b8743`, addresses
`#2f79c3`. The xtermium Light scheme's own colours hold 4.5:1 on its background the same way
(white, slot 7, excepted; a test checks it). The light values are also kept in `.impeccable/design.json`
(`colorMeta.*.light`).

### Named Rules
**The One Accent Rule.** Amber says "you are here" or "you picked this", and nothing else. Two
exceptions: the fill of a dialog's single primary button, and a folder's tag under a pane (`.tag`, `prod`,
`lab`…), which is a fact about where you are. On the folder's own row in the rack the same tags are
plain `weak` text: a list of amber chips shouted louder than the names. No
amber headings, icons or decorative strokes. The start screen's prompt sigil and block cursor are
the website's: they say where you type.

**The Plain Words Rule.** Every text shown is a plain full sentence or a label, and new or changed text goes through
the humanizer before it ships.

**The Logo Colours Rule.** The logo's own amber, `#FFC20E`, and its white (`--mark`) live only in
the logo. The brand amber is not the accent and is never UI state, as the website's One Phosphor
Rule says; the accent is the phosphor `--gold`. `ui/lib/Logo.svelte` swaps the artwork's
`#F2F2F2` fills for `currentColor`, which is `--mark`, so one file serves both themes; the small
amber tile is never recoloured.

**The Cable Colour Rule.** A kind hue identifies a kind of connection and nothing else, and
nothing else takes its place: a session's icon is always in its kind's hue, whatever it is marked
with. State (connected, waiting, failed) is always `ok` / `warn` / `error`, never a kind hue. The editor's syntax
colours (above) are the one borrowing.

**The See-Through Chrome Rule.** Chrome backgrounds are written
`rgba(var(--panel-rgb), var(--chrome-alpha))` (or the `window`/`bg`/`deep` triplet), never as a
hex. `--chrome-alpha` drops below 1 while the Transparent effect is on, and the desktop shows through.
Any place is two layers, the window's ground (`--window-alpha`) and a panel or terminal on it
(`--chrome-alpha`), worked out so the two together make the Opacity setting, in every window: don't
paint a third layer between them. The ground takes nearly all of it (it lets through
`1 - Opacity` to the power 0.95, the panel the rest): it is the work area's own colour in both
themes, so what sits on the ground alone, the title bar and the activity bar, looks the same as the
work beside it, with or without a panel or terminal on it; their own colours are faint then. The
window's background (Backdrop, one fixed layer under the whole window) lies on the ground at
`--picture-alpha` (its strength to the power 0.95), and the panels over it turn see-through the
same way as on a Transparent window (`--chrome-alpha` is `1 - strength^0.05`, `--solid` 0,
`data-see-through` on the root: `seeThrough` sets them, `alphas` in `ui/lib/backdrop.ts` works them
out), so through any panel it shows at exactly the strength set; with the Transparent effect on as
well, the panels let through whichever is more, the desktop or the picture. One named exception is
more solid than the setting: a terminal in the other theme's colours (a dark scheme on light, a
light one on dark) is painted at 0.9 or more (`--term-alpha`), since the ground under it is the
theme's colour and its text would stand on the wrong ground, so a picture hardly shows there. A floating layer is one layer at `--float-alpha`, over what's already there, as a window
is over another: 0.98, and solid while the window is see-through, since on the glass even 2% lets
the screen behind a menu show through its text; a dialog (`Modal.svelte`) is solid always. The lock screen stays solid: it hides what's behind it. `--solid` (1, or 0 with
the Transparent effect) switches off a detached window's own fill so the pane
shows through. The title bar and the activity bar have only the ground under them, so a dark desktop
turns them grey on light: there the title bar's icons (`--bar-ink`) go from `weak` to ink while
`--solid` is 0, and the palette field is a second layer at `--chrome-alpha`, as a panel is,
instead of a solid slab on it. While the window is see-through (`data-see-through` on
the root, set by `seeThrough`), `raised` and `hover` turn into tints (white on dark, ink on light)
so a hovered row or the guide's open step isn't an opaque slab on the glass (a floating bar that
used `raised`, as over a remote desktop, takes the float fill instead). Text takes stronger ink, so
it holds 4.5:1 at the lowest opacity (0.8) over the worst desktop: `weak` `#c4c4cc` on dark (over
white), and on light (over black) `weak` `#38383e`, `fg` black, hairlines `#85858d`.
Two exceptions, named: the scrim behind a dialog (`--scrim`) and the palette
(`--scrim-soft`) is the dark ground at 0.65 and 0.5 (black at 0.18 and 0.12 on light), and the RDP view's bars over
the picture use fixed dark greys (`#0c0c0c`, `rgb(12 12 12 / 0.75)`), because they sit on the
remote desktop's black, not on chrome.

## Typography

**Interface Font:** Segoe UI Variable Text (with Segoe UI, system-ui, -apple-system, Ubuntu)
**Mono Font:** JetBrains Mono Variable, the brand's face (with Cascadia Mono, Consolas), bundled
from `@fontsource-variable/jetbrains-mono`

**Character:** the operating system's own face sets the whole interface: titles, buttons, tags,
the pane's status bar, menus, lists, body text. The app reads as a native tool. `--ui` names it
and `body` hands it down, so nothing else sets a `font-family`. JetBrains Mono, the face the
logo's wordmark is drawn in (Bold, as outlines in the artwork), is kept for what is read
character by character: code, commands, keys, fingerprints and passcodes. `--mono` names it. The
terminal's own font is the user's setting and is not part of this system.

### Hierarchy
- **Prompt** (mono 400, 13px `--t`, 1.4, in `weak`): the start screen's `~/xtermium $`, with the
  `$` at 500 in amber and a blinking amber block cursor after it; decorative, hidden from
  assistive tech. Nowhere else.
- **Headline** (600, 16.5px `--t-xl`, 1.618 (φ), -0.025em, the website's title tracking): the
  lead sentence under the logo.
- **Title** (600, 14.5px `--t-l`, 1.4, -0.01em): dialog and page titles (`h2`). Section
  heads inside a page (`h3`) are 600 at body size.
- **Body** (400, 13px `--t`, 1.4): everything else by default: buttons, fields, field labels,
  rows, menus, tab names.
- **Body Strong** (500, 13px `--t`, 1.4): the focused tab's name in the title bar's field and the
  steps of Getting started. The active tab itself is not set heavier.
- **Prose** (400, 13px, line-height φ = 21px): paragraphs and text areas, so a line of text is
  as tall as a list row. Measure is 55–75ch (62ch on the start screen, 70ch in Settings).
- **Label** (400, 11.5px `--t-s`): counts, hints, secondary lines, the status bar and tags.
  Counts use `tabular-nums`.
- **Mono** (0.92em, JetBrains Mono): `code` (`pre` keeps body size), `.mono`, `kbd` at label
  size (`--t-s`), snippet commands and command or terminal previews, a host key's fingerprint in
  the trust prompt (`--t-s`), the addresses in the tunnel flow diagram and the figures of a
  Co-op ring's traffic. It always runs left to right, even in Arabic.

`--t-xxl` (18.5px) is used three times: the status centred over an RDP desktop while it connects
or after it closes, the sign-in code a person approves in the browser (in the mono, letters
0.1em apart) and the Co-op passcode (in the mono, 0.2em apart). The logo is drawn, not set: it takes its size from its width (`min(377px, 100%)` on
the start screen, 233px in Settings › About).

### Named Rules
**The Five Sizes Rule.** Every `font-size` is a type token (`var(--t-s)` … `var(--t-xxl)`),
`inherit`, an `em`, or a `clamp()`; the one other is the rack's `--t-side`, Settings' Sidebar
text size. A raw `px` size, or any other `--t…` variable, fails `npm test`.

**The Golden Line Rule.** Prose and text areas set `line-height: var(--phi)`. Dense UI text
stays at `--dense` (1.4), which `body` sets; a part that has to restore it writes the token, not
the number.

**The Mono-for-Characters Rule.** The system face sets the interface; the mono is only for what
is read character by character or must line up: code and commands (`code`, `pre`, `.mono`,
snippets, previews), keys (`kbd`), a host key's fingerprint, the sign-in code, the Co-op
passcode, addresses and traffic figures, and the start screen's prompt. A title, a button, a
tag, a status line, a menu or a list is never in the mono, however short. A new surface takes the
system face by inheriting from `body`; it does not set a `font-family` of its own, and there is no
token for "short text".

## Layout

Every window starts with xtermium's own title bar (`TitleBar.svelte`, `--titlebar`, 42px: its
26px controls with 8px of air above and below, the panels' gap (`--panel-gap`), so the field
stands as far from the panels under it as they stand from each other) instead of the system's, so it looks the same on Windows, Linux and macOS. It
sits on the window's ground with no panel of its own, in three parts. At the start, 8px in (`--panel-gap`), the
mark alone (`Logo.svelte` with `mark`, 26px, its centre over the activity bar's buttons; or the picture chosen under Settings › Appearance ›
App icon, which also takes the mark's place on the start screen, the windows, the taskbar and the
tray), then, in the main window, SSH tunnels and the saved layouts' menu (flat 26px tools like the bar's
others, 18px glyphs; the menu hangs under its button), and once there are two profiles, the one
this window belongs to: its icon in its mark, its name at most 144px wide and a chevron, a flat
button as tall as the bar's tools, 5px after them. Its menu lists the profiles (this one ticked,
an open one saying so in `weak`), then New profile… and Manage profiles…. The window's other tools are on the activity bar under the mark.
In the centre, once a way to unlock is set, Lock: a flat tool like the bar's others (an 18px
glyph in a 26px square, its hover slab that square, in amber `gold-fill` on dark (the amber
the activity bar's `+` is filled with), in `fg` black on light), 8px before the field's leading edge. It hangs there
(absolutely placed) rather than taking room in the row, so the field stays centred on the window
with or without it. It acts on the whole window, as the field does. Then a field (an inset
well, 26px tall, `clamp(233px, 38vw, 610px)` wide) naming where the keyboard goes: the focused
tab's icon in its kind hue, its name (`body-strong`: 500, `fg`) and, in `weak`, what the shell or page says
of itself; with no tab open, the palette's own placeholder. The field opens the command palette.
At its end, behind a hairline, a chevron opens the workspace picker (`ui/lib/WorkspacePicker.svelte`),
hung under the field at its width in a menu's dress: a search field, a row that creates the name
typed when no workspace has it, the workspace in use ticked, the others by name ten to a page
(Previous, Next), then a row of round swatches (none, then the nine mark colours) that gives the
workspace in use its colour, then Manage workspaces…. A workspace with a colour wears it on the
field (`.tinted-field`): the edge at 55% of it, a 13% wash over the field's ground and the chevron
in it, and its icon in the picker's rows, so two workspaces aren't taken for each other. A right click on the bar's free space or the mark
opens the window's menu: Windows' own system menu, on Linux a `.menu` of Minimize, Maximize, Close. Locked, the centre is empty. A detached tab's window shows its name
there. At the end, the six layout buttons (21px glyphs in 26px squares, 3px apart, the one in
use amber): Single, Side by side, Stacked, 2 × 2 grid, Tiles and Dynamic, each drawn as its panes.
In a window under 754px the profile keeps its icon alone, the layout buttons close ranks and the
field's side padding goes from 13px to 5px, so at the smallest window (640px) the field still
says something. Then the three
window buttons, 46px wide, square, their glyphs 10px hairlines in `weak`; under the pointer they
take `hover`, and Close takes `error`. The room between is what the window is dragged by (a
double click maximizes). While another window has the keyboard the bar's contents drop to half
strength. macOS keeps its own three buttons at the left instead of the mark, and the bar leaves
them room. Dialogs, the palette and the lock screen start under the bar, so the window can always
be moved, minimized and closed. There is no full-screen mode.

Every control in the bar is as tall as the field (`--control`), so the row shares one top and
bottom edge, centred in the bar. The sidebar's head is one row, 5px inside its panel's edge: a
search field (`--control` high, the title bar field's second layer, a 15px glass inside it, an
amber edge while it has the keyboard) that narrows the tree as you type, and at its end a
vertical three-dot button for the order's menu (Default order, Sort by name, Sort by date, the
one in use ticked; the button is amber while the tree is sorted). The head's middle sits level
with the tab strip's beside it. The empty sidebar has no head. In a narrow window the sidebar is drawn
narrower, `min(its width, max(33vw, 100vw - 720px))` (211px at 640), and the width you set is kept. Session and folder names are in
`--t-side` (Settings › Appearance › Sidebar text size, 10 to 20px, 13 by default), their rows
`max(--row, --t-side × φ) + 2px` high (the Session rack, below). With the sidebar
hidden, a message waits behind a button on the activity bar that shows it. The palette still
finds sessions from anywhere (names, addresses, folders and folder tags).

Under the bar the window is padded by the panels' gap (`--panel-gap`, 8px) and holds, in a row, the activity bar
(26px, as wide as its buttons and the mark above them, then the panels' gap), and the floating panels: the session
rack (resizable; the activity bar's Sessions shows and hides it), the tab strip (34px inside its
1px edge) across the whole width, and under it every pane with the file panel (340px) beside them. Nothing boxes the strip and its panes
in: the strip is a panel, and each pane is a panel of its own (`--r-window` corners, 1px
hairline), one or many, the panels' gap between them and under the strip, with the window's dark
showing through. The start screen is such a panel too. The splitter between the rack and the
tabs is the gap itself. Pane sizers are hit areas as wide as that gap and centred on it,
amber-tinted on hover.

Spacing is the Fibonacci scale only: 1 2 3 5 8 13 21 34px (55 and 89 are allowed but unused).
Padding pairs keep both values on the scale, the horizontal at least the vertical, usually
adjacent steps: `3px 8px` for controls, `5px 8px` for compact blocks, `8px 13px` for cards and
asides, `13px` for a dialog body (in Settings 8px around the title and the page list, 13px around the page, `--page-pad`, so a wide page has less empty middle; its scroll bar runs in a lane of its own at the end, `--lane`, 8px, there or not, so nothing moves with it and the close button and the page end on one line). Panel and column widths are Fibonacci (144, 233, 377, 610, 987)
or derived with `calc()`; a content-driven maximum (a tab title, a tooltip) may be any value; the
ones that are neither yet are in the token audit. Heights come from three
tokens: `--row` 21px (list rows, status bar, small buttons), `--control` 26px (buttons, fields,
menu items), `--bar` 34px (the tab strip). Dialogs are 377, 610 or 987px wide (987 is Settings
alone) and keep 21px from the window's edge and from the title bar, so on a short window the
body scrolls and the buttons stay in view.

The start screen is one panel in two cells, side by side, 34px around each and no line between
them: the welcome in the first, the ways to start (or Getting started) in the second, each
centred in its cell's height and at most 610px wide, 13px between its parts. The welcome is one
column as wide as its widest part, held towards the middle, so the prompt, the logo and the words
start on one line and the two cells read as one group. Where two 377px columns don't fit, the cells stack from one edge and scroll. Once
Getting started is put away the second cell lists the ways to start and, under a `weak` Recent
heading, the five saved sessions of the workspace opened last on this device, each a flat row
like the ways to start: its icon in its kind hue and its name, its folder in the tooltip. The welcome starts at the website's
prompt (`~/xtermium $` and a blinking amber block cursor; what you type shows after the sigil in
`fg`, as the shell will get it), then the brand kit's horizontal logo
(the mark beside the "XTermium" wordmark, `assets/logo-horizontal.svg` through
`ui/lib/Logo.svelte`) at `min(377px, 100%)` wide, arriving with `float-in` (a button, looking the
same, when Settings › Appearance gives it a link), then the lead
sentence and the ways to start, and a `weak` line that says "Type a command and press Enter to
run it in a shell." Settings › About shows the same logo at 233px.

For someone new, the ways to start give way to **Getting started** (`ui/lib/Guide.svelte`): one
panel (hairline, `--r-menu`) headed by its title (`--t-l`, 600), "n of 8 done"
in `weak` ("All done" once every step is) and a flat Hide, over eight rows, most important first: a local shell, a saved server
(with an import link under it while that step is next), the palette, panes, a tunnel, broadcast,
the lock, sync. A row is a flat button in three columns, one line each: its number, plain and
`weak` (a tick on an `ok` tint once done; the next step's in a 21px `fg` ring), the step at
500, and its shortcut as quiet `weak` text, not a key cap. One row is open at a
time, the next step's to start with: it sits on a `--hover` band with its shortcut in `fg`, and
under it its hint in the long face at `--t-s` (`weak`) and a Try it button (the list's one
primary; Do it again, an ordinary button, on a done step). Clicking another row opens that one
instead, so a step can be read before it's done; only Try it does the step, for real (panes and
broadcast open two local shells to show on), and the next step opens after it. The words wrap,
so a narrow window never puts them under the shortcut. A step is done when the state it leads
to is there (a saved session, a tunnel, a lock, an account) or once it was done; done rows step
back to `weak`. While the list shows with nothing saved, the
"No saved sessions yet" line goes (the list says it). A new install starts with it on; installs
from before it don't. Hide puts it away with an Undo toast; Settings › General › Getting started
turns it on again and Start over clears its ticks.

Most steps open a tab, which hides the start screen, so the list is reachable from there too.
While it's on, unfinished and behind tabs, the tab strip's tools start with its progress: an
amber pill (a `gold-soft` wash with a `picked-line` edge, `picked` on hover and while open)
holding a 16px ring filling in `gold-fill` over a `weak` track at 55%, "Getting started" in `fg`
at `--t-s` and 500, and "2/8" at 600. It is the one tinted thing in the strip,
where the eye goes, and over nothing (a card floating on the panes would cover output and sit
under website views). The first time it appears on a device it pulses twice, an amber halo
spreading 8px and fading; after that the tick's toast says where the list went. Reduced motion
stops the pulse. It opens the same list in a popover (a `.menu`, 377 wide, the list inset without
its own edge) hanging under it, its end lined up with the pill's, right to left too; the open
step's Try it takes the keyboard, opening another row keeps it in the popover, Escape closes it.
A step ticked away from the list brings a toast, "Done: … Next: …", with Show opening the
popover, and the palette's "Getting started" opens it as well (turning the list back on if it
was hidden). A workspace switch that ticks a step does so without a toast.

The prompt is real. A character typed there (outside any field, with no dialog, palette or menu
open) opens a local shell, and every key typed is held until the shell can take it, then handed
over in order, the first included (Settings › General › Sessions turns this off, and the line with
it). The tab shows in the strip at once, as the key's acknowledgement. The welcome leaves in
0.12s, accelerating away (ease-in), starting at the key with no delay. The terminal stays unseen
until the shell can take keys and the welcome has gone, then fades in over 0.2s on `--ease-out`:
one after the other, never a crossfade of the logo over the shell's text. Under reduced motion
it is a cut.

Forms are a two-column grid (labels in `weak`, minimum 120px, gaps `8px 13px`; `5px 13px` in Settings, a long column read down), and a label
beside a multi-line field aligns to its first baseline.
A customisable setting with more than two values ends its row with a flat reset button, shown
only once the value differs from the default and naming that default in its tooltip; it keeps
its place while hidden, so rows never move, and a reset offers Undo.

Settings pages are compact: short settings go two to a row (`.form.pairs`: label, control, label,
control; labels as wide as their words, 144px at most), one to a row under 987px, and a setting
that needs the row takes it (`.wide`). A choice between a few named things is always the same
control, a segment (`.seg`: joined buttons in a `deep` well, the picked one on the amber wash; where
its choices don't fit one line they take another, inside the same well),
never a select for two or three options or a row of loose buttons. Check boxes that belong
together stand two to a row (`.checks`, `3px 21px`), each a short name with the rest in its
tooltip. A page that shows what its settings do keeps that on top: Appearance a small window
(`AppMock.svelte`: title bar, sidebar, tabs and the start screen's logo at the scale, corners
and spacing set) over the background's preview, Terminal a few lines in the font, size, line
height, padding, cursor, scheme and highlight rules set (`TerminalPreview.svelte`, 233px at
most). In a window at least 610px tall the preview stays pinned while the settings scroll under
it, covering only the page's padding above itself, never the first row below.

A list that can grow long (tunnels, permissions, shortcuts) has one bar over it: a search field,
then a segment of quick filters with counts (All, Running; Changed, Unchanged), and reads a page
at a time with `Pager.svelte` under it (Previous, "Page 2 of 3 · 12" in `weak`, Next; nothing
while it all fits). The bar stays in view over the list (`.keys-bar`). Shorter lists that can
still outgrow a page (trusted keys, SSH keys, paired computers, workspaces) get the pager alone,
and a search field once they pass a page.

Security and Account and sync follow the same recipe: the lock's ways in (password, PIN, passkey,
Windows Hello, the idle time, Lock now) are one paired grid (under it, what locking does: two radio
buttons, Lock and Seal, each with its effect in `weak` on the line below; picking Seal opens a
password field with its button in a row, with a second field for the recovery passphrase where that
has to be checked first, and where Seal can't be had one `weak` line says what it
needs, with a link there), an action that belongs to a field
stands in its row (Generate beside the passphrase), and what only explains a control is its
tooltip. What warns stays on the page in words: no recovery passphrase, a failed sync, what
deleting a workspace takes with it, what a trusted authority can vouch for.

A list whose rows open (Settings › Profiles) opens them in place: what a row opens to starts
under its name, past the icon, and the row's hairline moves below it, so it never reads as the
next row's. The first field in it takes the keyboard, and Save, Cancel or Escape hands it back to
the button that opened the row. A select outside a form's grid is as wide as its longest choice.

The panes of the first five layouts are rows of cells. **Dynamic** splits the pane you're in, to
the right or down, in halves, as often as a new pane is at least 55px that way; a closed pane's
room goes to the one it was split from. Its lines drag, even out on a double-click and never leave
a side under a tenth, as in the other layouts, and the focus ring, the gaps and the shared
hairline at 0 spacing are theirs too. "Right" is the screen's right in every language. Picked with
one pane on screen it changes nothing to see, so a toast names the two shortcuts.

This is a desktop app: things shrink, ellipsize and scroll rather than reflow. The few places
that do reflow do it at a width off the same scale: the start screen's cells stack under 754px
(two 377px columns, `auto-fit`), the title bar tightens under 754px, and Settings' paired rows and check boxes go one to a row
under 987px. Long names truncate with an ellipsis; Settings page names wrap to two lines instead.
Layout uses logical properties (`inset-inline`, `margin-inline-start`, `padding-inline-end`) so
right-to-left languages mirror for free. What a shell or a machine wrote doesn't mirror: the prompt,
the terminal preview, code, keys, fingerprints and a slider's number are `ltr`, at the start side.

### Named Rules
**The Fibonacci Rule.** Padding, margin, gap, inset, offsets and border-radius values are Fibonacci
pixels; a stray 4px or 12px there fails `npm test`. Widths, heights and line-heights are not
tested: keep them on the scale or derived, or name the exception (pane sizers 6px, scrollbars
10px, the title bar's 46px Windows buttons, `progress` 4px).

**The Derived Value Rule.** A value worked out from others is written as `calc(…)` from the
tokens it comes from, so it reads as derived and follows them: `calc(8px + var(--icon-s) +
var(--gap))` is a search field's text start past its 16px icon (`--icon` is the 18px of controls
and rows), `calc(var(--r-menu) - 3px)` a menu item's corner, and
`calc(var(--control) + 2 * var(--panel-gap))` the title bar, its field as far from the panels
as they stand from each other.

## Elevation & Depth

Depth is tonal first, in few steps. The window, the work, the panels and what floats over them share
one ground, near-black or white, and what the hand acts on is a step off it (ground → raised →
hover). Text fields are set *into* the surface as darker
wells (`deep`). Resting panels have a 1px hairline and no shadow. Shadows are reserved for
layers that float above the work and close again, and they are soft and dark, never coloured.
Hairline edges inside chrome (the tab strip's bottom, the current Settings page's amber edge,
drag-insertion bars) are drawn as inset `box-shadow` lines so they take no room.

### Shadow Vocabulary
Three tokens on `:root` in `ui/app.css`, from lowest to highest:
- **Float** (`--shadow-float`: `0 4px 14px rgba(0, 0, 0, 0.3)`): bars floating over a view
  (find, reconnect), the insecure-connection bar over an unencrypted VNC desktop, and the hint
  over a detached window.
- **Menu** (`--shadow-menu`: `0 6px 20px rgba(0, 0, 0, 0.36)`): context menus, dropdown lists
  and toasts.
- **Dialog** (`--shadow-dialog`: `none`): a modal dialog casts no shadow. It is solid, edged by
  a hairline, and the scrim behind it already sets it off the work; the token stays so a custom
  stylesheet can give one back. The command palette, which has only the soft scrim, takes the
  Menu shadow.
- **Scrim** (`--scrim`: `rgba(5, 5, 6, 0.65)`, the dark ground) behind a dialog; `--scrim-soft`
  (`0.5`) behind the palette.

The light theme redefines float and menu lighter, each with a 1px ring so the edge holds on white:
`0 0 0 1px rgba(0, 0, 0, 0.05), 0 4px 12px rgba(0, 0, 0, 0.1)` (float),
`0 0 0 1px rgba(0, 0, 0, 0.08), 0 8px 24px rgba(0, 0, 0, 0.14)` (menu); dialog is `none` there
too, over a black scrim at 0.18 and 0.12.

### Named Rules
**The Float-Only Shadow Rule.** A surface casts a shadow only if it floats over the work and goes
away again, and takes it from one of the tokens: menus, the palette, toasts, tooltips and the
bars over a view. Panels, tabs, rows and buttons never do, and neither does a dialog, which a
scrim sets off instead.

## Shapes

Three corners, all small out of the box; Settings › Appearance › Corner radius sets
`--r-window` from 0 to 21px and the other two follow it. Spacing, beside it, sets the room between
the panels; at 0 they merge, sharing one hairline (`--seam`) and square where they meet. 3px (`--r-control`) for controls, fields, tags and panes; 5px
(`--r-menu`) for menus, toasts, the palette, split panes and cards; 8px (`--r-window`) for the
floating panels and dialogs. Status dots (7px), colour swatches (18px; 21px for the mark swatches in Settings › Appearance) and the dot on a live
session's icon are circles. Borders are a 1px hairline everywhere, bar the pane drop zones, which
draw a 2px dashed line so they read over a live terminal. Dashed lines mean "empty
or droppable" (an empty pane, a drop zone). A 2px amber border means "picked" (a colour scheme
card).

### Named Rules
**The Nested Curve Rule.** A rounded thing inside another keeps the same curve: its radius is
the outer one less the room between them, written as `calc()` (a menu item is
`calc(var(--r-menu) - 3px)`, the kind glyph in the session editor `calc(var(--r-control) - 2px)`),
and never below `--r-control`: a row inside an 8px-radius, 8px-padded panel keeps 3px.

## Components

### Buttons
Quiet and exact: small, flat faces that brighten a step under the pointer.
- **Shape:** gently squared (3px), 26px tall, `3px 8px` padding, 5px between icon and text; the
  label is in the system face at 400, as all text is.
- **Default:** a `raised` face with no visible border (a transparent 1px keeps sizes equal when a
  state adds one). Hover moves to `hover`. Disabled is 45% opacity; something merely stepped back
  (a lifted tab, the bar of a window without the keyboard, a tab's close glyph,
  the quality bar when off) is `--dim`, 0.5; 0.75 on light, where half of a grey falls under 3:1
  (the inactive window's title bar icons are 3.1:1 there).
- **Primary:** amber fill (`gold-fill`) with `gold-fill-ink` text; hover mixes in 14% white (on light, 8%
  black: a paler amber on white reads as fading). Disabled on light is a grey `raised` face at 45%, not
  a washed-out yellow. One per dialog, on its main action.
- **Danger:** the primary of a question whose yes ends or deletes something (close a running
  tab, delete a folder, replace everything from a backup, replace the MCP token): red
  fill with `error-ink` (`button.primary.danger`). Something that can be put back is not asked
  about at all: it happens, and a toast offers Undo.
  A button that ends or deletes something beside its safe neighbours (Remove, Delete…, Cancel the transfer) is
  `button.danger`: the ordinary face with `error` text, one rule in `app.css`. An icon alone says it by its glyph,
  and a menu's item turns red only when pointed at.
- **On / selected:** amber wash, amber text, and a 55% amber border, for toggles and picked options
  (`--picked`, `--picked-line`). On light the text is ink, so the wash deepens to 42% amber and the
  border is solid amber; a flat tool button that's on (a layout, Broadcast) keeps that wash there
  (`--picked-flat`), where on dark it stays transparent and its amber icon and 55% amber edge say it.
- **Flat:** transparent at rest, `raised` on hover, text in `fg`. Tool buttons in bars are flat,
  icon-only (`3px 5px`), in `weak` (the title bar and the tab strip set that themselves), turning
  amber when on, and always carry a tooltip.
- **Link:** text that names another place is a borderless amber `button.link` (underline on
  hover; on light, ink and always underlined: the one place the light theme draws an element
  differently, since an ink link without it would read as text). A whole sentence that links is `.quiet`: body colour, dotted underline, amber on hover.
- **Focus:** a 1px amber outline drawn inside the edge (`outline-offset: -1px`); ink on light.
- **Pressed:** the whole face dims a step (`filter: brightness(0.86)`) and its icon gives a little
  (`scale: 0.86`), both at once (0.04s) and back softly (`--move`). One rule for every button,
  whatever it is filled with, so a button of words alone has a pressed state too.
- **The states, all of them:** rest, pointed at, pressed, keyboard focus, on / picked, disabled,
  and busy (a spinner in place of the icon, the button disabled). A new control that can't show
  one of these isn't done.
  Where the keyboard must stay on a busy button (Co-op, Send) it is `aria-disabled` with a guard in the handler:
  the same 45% look, no hover or press. A button that flips between two states (Pause and Resume, a tunnel's
  Start and Stop) is one button, so the keyboard stays on it.
- **Segment** (`.seg`): one of a few named choices, joined in a `deep` well with a hairline edge, 26px in all (its
  buttons `calc(var(--control) - 2px)` high with 2px above and below, their corner `calc(var(--r-control) - 1px)`).
  The picked one is on the amber wash, the others `weak`. As wide as its choices, never stretched; choices that
  don't fit take a second line inside the well.
- **Sliders and check boxes** answer the same way. A slider's knob takes a 3px halo in the
  amber wash when pointed at or holding the keyboard, and while held it grows a step (1.15) in a
  5px halo: a ring round the one thing being moved, not a shadow. A check box is a shade lighter
  when its label is pointed at, gives a little while pressed (0.86), and steps back to `weak`
  with its words when it can't be changed. A swatch is lighter under the pointer and darker
  pressed.
- **Rows in lists** (the rack, the palette, the file panel, menus' items aside) take their
  hover at once, with no transition: a pointer swept down a long list would leave a smear.

### Inputs / Fields
- **Style:** an inset well (`deep`) with a 1px `field-line` edge, 3px corners, 26px tall, `3px 8px`
  padding. The title bar's field draws the same edge. Selects use the app's own chevron, set in 8px from the edge.
- **Focus:** the border turns amber (ink on light); no glow.
- **Placeholder:** an example, in `weak` (never the engine's default grey, which fails contrast
  on the wells). Labels stay outside the field.
- **With an icon:** search fields put a 16px icon at 8px in and start text at
  `calc(8px + 16px + 5px)`.
- **Checks and progress:** native controls tinted with `accent-color: var(--gold-fill)`.
- **Radios:** drawn by `app.css`, the same on both themes (the engine's own put a thick black ring
  between a light accent's edge and its dot): a 16px well in `deep` with a 1px edge between `weak`
  and `field-line`; picked, a 5px `gold-fill` ring around a dot in the well's colour.
- **Sliders:** drawn by `app.css`, the same on both themes (the engine darkens a native slider's
  empty track to black under a light accent on a light page): a 5px `hover` groove filled in
  `gold-fill` up to the knob (`--f`, from `ui/lib/slider.ts`), and a 13px `gold-fill` knob with a
  2px white rim (with a 13% black hairline on light); disabled, the fill and the knob turn grey (`weak`), as a native slider's do.
- **Too long:** a value, placeholder or choice that doesn't fit ends in `…`; fields never widen
  their dialog. In a `.form` the labels take what the longest needs, from 120 to 233px (144px in
  Settings' paired rows), and past that take a second line, never a cut: a label is the field's
  only name. The fields take the rest. Boxes of text don't resize.
- **File fields:** the engine's file field is never shown: an ordinary button with the upload icon
  ("Choose files…") opens the picker, and the chosen name, or "No file chosen", stands beside it in `weak`.
- **A path** (`PathInput.svelte`) ends in two icon buttons: browse, and a globe (amber when on) that opens one field
  per system, each under its name in `--t-s` `weak`.
- **Right to left:** a field keeps to its start side but runs the way its own text does
  (`unicode-bidi: plaintext`), so an address reads `https://`.

### Menus
- **Style:** panel at `--float-alpha`, hairline, 5px corners, 3px padding, at least 190px wide, Menu shadow.
- **Items:** 26px with a shortcut's key cap or without, `3px 8px`, transparent; `raised` on hover. In a menu with icons, items
  without one are indented to line up with the others' text.
- **Groups:** `.sep` starts a group with a hairline 8px in from each side.
- **Destructive:** comes last, as `.danger`, and turns red on a 14% red wash when pointed at.
- **Saved-layouts menu:** one row per layout (icon, name, pane count) with a trash button at its
  end, then "Save the panes as a layout…" (dim with nothing on screen). Deleting is a row's own
  button, so the menu ends with its way to add: an accepted exception to "destructive item last".
- **A long menu** (All tabs, the saved layouts) opens with a search field over its rows once it
  lists more than eight: typing narrows them, the arrows step into them.
- Keyboard-driven, kept on screen, and opening leftwards in right-to-left languages.
- Menus take the pointer and the keyboard from their first frame, while they fade in over
  `--quick`: nobody waits for one, and it doesn't blink into place. They fade out as fast.

### Navigation
- **Tab strip:** a 34px panel bar. Tabs are rounded tiles with no room round them (the owner's
  call, 2026-12-20): each fills the strip's height, the first starts at its edge and two touch; corners the window's (8px at
  most), no fill and `weak` when idle, `raised` under the pointer. The tab in use is the lit
  one: `hover` ground, a hairline edge and its name in `fg`, with no accent line under it (the
  focused pane's ring says where the keyboard is; the strip says which tab). A tab some pane
  shows has its name in `fg`; one no pane shows keeps `weak` and its icon at half strength. A tab
  whose connection is gone has its name in `warn`. The tab's icon is in its kind hue and its name in its mark (the tab's own,
  else its session's or folder's), if it has one, and the active tab's name is not heavier
  (the strip's widths don't change, so it doesn't shift); the title bar's field
  names the focused tab at 500. A drag shows a 2px amber insertion bar. A tab
  group reads as a browser's: its name on a chip in the group's colour (a tile like a tab, 21%
  fill, 600, its text held to the theme's lightness as a marked name's, 34% under the pointer),
  then one 2px bar of that colour at the strip's foot under the chip and every tab of the group,
  across the gaps between them; folded, the bar is under the chip alone and the chip
  shows how many it holds. A tab held over another's middle, or over a header, lights it (21% fill, a
  2px ring in the group's colour) with a label under it saying what letting go does. Tabs keep their width;
  more than fit scroll sideways (the wheel scrolls it), with no scrollbar. At an end with tabs past
  it, a flat chevron (`fg`, amber when pointed at) lies over the strip: the tabs are hidden under
  its 26px and fade in over the next 21px, and the chevron's button covers both, since what shows
  of a tab there is mostly its X and a click meant to go back would close it. It glides the strip
  a page that way. A page that would carry the tab in use out of view stops short, with that tab
  at the far side clear of the chevron and fade there; the next click carries on past it. A tab
  scrolled into view (a click, Ctrl+Tab, All tabs) glides too, so tabs of one name still show
  which way the strip went, and stops clear of the chevron and the fade
  (`scroll-padding-inline`). Reduced motion makes both jump.
  The tab in use stays in view when its name grows or the strip narrows, and is never wider than the room between
  the two chevrons, so its name ends in `…` and Close stays. Under 233px of strip the chevrons and the fade go (no tab
  would fit between them); the wheel and All tabs still reach the rest.
- **All tabs:** while tabs don't fit, the tab-strip tools start with a flat chevron ("All tabs
  (16)"), amber while open. It drops a menu (`.tasks-list.all-tabs`) hung from its end (right to
  left too), one row per
  tab in strip order: its icon in its kind hue and its name, the tab in use current (`raised`, amber at its edge) and
  holding the keyboard. It is as tall as the window allows, then scrolls; a click shows that tab.
- **Rack top:** no head: the list starts at the top of the rack's panel.
- **Session rack:** one tree, drawn one of three ways (`sidebar_layout`, picked in the head's ⋮
  menu above the order; synced like the other looks, reset with appearance).
  - *Calm* (the default): rows of `--row` + 2px (23px at 13px text) with the tabs' corners (the
    panels' radius, 8px at most, square at 0). Folder names are 600, told from sessions by weight,
    not size. A folder's tags are `weak` text before its count, 8px apart from it (`--gap` and 3px); they take only
    the room the name leaves, all of them or none (the tooltip lists them). Tags and counts are
    never larger than the names. Counts sit in a 13px column at the row's end, and a session with
    an open tab has its 7px green dot in the same column, hollow once the connection is gone.
    Leaves indent past the caret so icons in one level line up; the guide under each level is the
    hairline at 60%.
  - *Sections:* top-level folders are headings: the names' size and colour, 700, no folder icon, 8px above, the
    chevron after the name and only while closed, pointed at or focused. Nothing is indented under
    them; folders inside stay a tree (names at 500). Sessions in no folder follow a hairline.
  - *Detailed:* Calm, with each session's address (no password, no website query; the kind's name
    when it has none; a shell's or agent's program alone) as a second line in `weak` at 0.85em,
    always left to right and cut at its end; in a row under 17em it starts at the host, without the
    user's name, the kind's word or a website's scheme. The dot stays beside the name.
  The row whose tab has the keyboard (`.current`) is filled and edged as the focused tab is
  (`hover` and a 1px line), the row under the pointer is `raised`, chosen rows take the amber wash,
  and a drag's drop line is a straight 2px of amber. A marked session's or folder's name is in its
  mark.
- **Empty rack:** with nothing saved (no session, no folder) the rack opens with one line, "No saved sessions
  yet" in semibold (what goes there is its tooltip), then New session (the gold
  primary) and Import sessions, full width, in an `8px 13px` block. It goes with the first save.
- **Activity bar:** as in a code editor, a 26px column on the window down its edge, the panels' gap from the window's edge and from the sidebar (no panel, no
  sidebar picture), its buttons centred under the mark: icon-only rows as tall as the tab strip
  (`bar`), 21px glyphs in `weak`, full ink under the pointer with no slab. First New session, the
  bar's one call to act: a 26px primary square (the amber fill, a dark 18px `+`, centred in its
  row; Ctrl+Shift+N), then Sessions
  (a layers glyph; shows or hides the rack; Ctrl+Shift+L) and a local shell (tunnels and the saved
  layouts are in the title bar, beside the mark); at the foot, while there is a message and the
  rack is hidden, a button that shows it, then the account, Terminal Co-op (in a ring, or signed
  in with Pro or its button turned on) and Settings, last, as a code editor stacks Accounts over
  Manage (Lock is in the title bar's right-click menu, above Close, and in the tray menu).
  What is showing (the rack, Tunnels, the layouts' menu, Settings, a ring) has its icon in
  `gold-fill` amber (`fg` ink on light, where amber on white is 1.8:1) and a 2px amber mark at the window's edge, out in the gap. A new session saved while the rack is hidden puts a count
  on Sessions (a 13px amber pill, `gold-fill-ink` digits, at the icon's trailing foot, 3px out past the bar into the gap; each new
  count sends the progress button's ring out of it three times, `guide-nudge`) until the rack is
  shown, and, unless its tab is opening, a toast "… is saved in your sessions." with Show. Once
  the rack shows, the new rows' folders open, the first scrolls into view, and each new row's
  `gold-soft` wash and 55% amber hairline swell and ebb twice over 2.4s (`.arrived`); a session
  saved with the rack showing pulses its row the same way.
  Ctrl+Shift+B hides the bar and the rack together.
- **Sidebar foot:** the status pill (an inset well, label size in `weak`, fading in over 0.16s
  when a message arrives) on a row of its own, its message wrapping to eight lines at most. The account (on the activity bar) is a flat icon button; signed
  in, it shows an 18px round avatar: the account's picture when it has one, else the first letter
  of the name on a solid amber disc. It is ringed 2px in `error` when
  sync fails or the quota is full and in `warn` when it is nearly full. Its menu opens upwards,
  led by a `.head` block (name, address, last sync, the quota bar) under a hairline.
- **Focus ring:** one 2px amber ring around the focused pane, outside it in the gap (5px corners
  in a split), drawn only when the layout has more than one pane. When the focus moves it glides to the next pane (0.2s, `--ease-out`; Static in
  Settings › Appearance makes it jump, None draws none), so you see which way it went. While a pane edge is
  dragged it follows the edge with no delay.
- **Settings pages:** a 183px column. The current page is `raised` with a 2px amber edge on its
  leading side. Its search replaces the pages with hits; while it's open the page follows the
  best hit and lights that setting (`.lit`: its label and field in the amber wash, ringed 3px in
  it), and the hit is lit in the list too. Enter closes the search and puts the keyboard on the
  setting's control, whose light then fades over 2.6s (`.found`). Pages, in this order: General,
  Appearance, Terminal, Shortcuts, Defaults, Workspaces, Saved logins, SSH keys, Import and
  export, Account and sync, Security (encryption, recovery passphrase, the lock), MCP
  (sub-sections "AI assistants (MCP)" and "Command line", whose commands and configuration sit in
  `.snippet` wells: `deep`, `8px 13px`, 3px corners, in the mono), Permissions, Agent activity,
  Troubleshoot and About. About is one hairlined panel, centred: the logo at 233px, the version, a
  row with the update check, the credits and two rows of quiet links (Changelog first).
- **Status bar:** a 21px panel strip under a tab's view, label size, in `weak`, items
  13px apart.
  It leads with where the keyboard goes: the session's icon (14px) and its address (`user@host:port`
  for SSH), then the session's folder with the folder's
  tags as amber chips (`Production/Web · prod`), so a production box says so under its pane. Then a
  state dot with the uptime ("up 3 min"; an amber dot beside "connecting…", a red one beside "stopped") and, on an SSH
  session, the server's CPU, memory and `/` (`CPU 12%`, `RAM 3.6 / 30 GB`, `Disk 14%`; Settings ›
  General › Server usage: Off, Text (the default), Graphs or Both. As text, or with a 40×13 sparkline for the first two and a 40×5 bar for the disk, drawn in
  the item's own colour: `warn` over 85%, `error` over 95%; figures tabular in a fixed width so
  the row holds still; nothing animates; the rest is in the tooltips), the cipher (and "+ zlib" when compressed) and the round-trip time, which turns `warn`
  past 200 ms. At the end come the amber broadcast marker and the terminal's columns × rows. With
  no tab it says "No tab".
  What doesn't fit wraps out of sight from the end, whole. Under 600px with server numbers on, the gaps close to 8px,
  the address is at most 110px, the uptime, cipher and round trip go after the numbers, memory is a percentage, a graph beside its number goes, a bare graph is 21px, the folder gives its tags only and
  the size goes. A long host or website address takes the room the folder leaves and ends in `…`
  (`max(50%, 100% - 200px)`).
- **A tab's ports** (`Ports.svelte`): an SSH tab's forward button (15px, before the X) is there on
  the focused tab, and on any tab with ports open, then with their count. Every running SSH tab keeps its room, so
  tabs don't move when focus does; on the others it shows while the tab is pointed at or holds the keyboard; open, its icon is
  amber (with the picked wash on light). It hangs a 377px panel (a `.menu` used as a dialog) under the tab: "Ports on <name>" with
  Refresh, a tick per port (tabular figures, the program's name in `weak`), under a ticked one where
  it is here (`localhost:` and its number, a field drawn only by its hairline, changed in place) with
  Open and Copy, and by it in one line why it can't be used (`error` refused, `warn` nothing answers,
  `weak` another number). Below a hairline: the field for any other port and "Open these again next
  time". Only the list scrolls. The Tunnels window leads with "Open ports" while there are any: one
  card, a row a port ("port 8080 on web-01", or "db:5432 through web-01"), its traffic in label size and Stop.
  A saved tunnel under it has one Start / Stop button, and its flow diagram is drawn at the width shown, so its text
  keeps the type sizes.
- **Tab-strip tools** come as the tabs do, at the strip's end: All tabs while tabs don't fit,
  Getting started's progress while it's unfinished, Tasks (a layers glyph and a count)
  while a tab runs in the background or in a window of its own; File Browser and Snippets once a
  terminal-type tab is open (File Browser stays dim until a connected SSH, RDP or VNC tab is on
  screen); Broadcast with two or more tabs. Saved layouts and the layout segment live in the title
  bar, not here.
- **Tasks menu:** a menu (`.tasks-list`) hung from the Tasks button's end, one row per background
  or detached tab: its icon in its kind hue, its name, and "running", "done" or "in its own window"
  in `weak`. A click brings the tab back into the strip; a flat X closes it.
- **File-panel chips:** when more tabs have files than there are file panels (three at most), a row
  of chips under the panels, one per tab: its icon (13px) and name, `weak` and label size, with the
  tabs shown lit (`raised`, `fg`). A click shows that tab's files.

### Dialogs and the Command Palette
- **Dialog:** a solid panel (`rgb(var(--panel-rgb))`, whatever the Opacity: nothing behind it
  shows through its text) with 8px corners and a hairline edge, no shadow, over a 65% scrim. Its
  title stands on a bar of its own, 47px (`--bar` + 13px) over a hairline: `--t-xl`, 600, starting
  13px in where the body's content does, a long one ending in …, the close button 8px from the
  end. A 13px
  body with 8px between blocks, and only that: a paragraph in a dialog has no margin of its own
  (`app.css`), and a heading in a row stands level with what's beside it. It holds the keyboard: Tab stays
  inside and Escape closes the top one. Widths: 377 / 610 / 987. A dialog whose body can run
  long puts its buttons in `foot`, a fixed footer under a hairline (`8px 13px`), so Save never
  scrolls out of reach. A dialog whose fields come and go while it's used (the session editor)
  is `top`: it hangs at 12vh, where the palette does, and grows downwards instead of
  re-centring, so what's under the pointer stays put. Its keyboard lands on the first field a
  person can see, never one in a closed `<details>` or a shortcut that fills the others in
  or a field one key would change (`data-not-first`, on it or its wrapper: "Copy the server from", Co-op's
  permission lists and tab ticks, Send's "Save into"), else on the dialog itself. Dialogs and menus
  draw over everything wherever they're opened from (they move to the end of the page while open).
  The ones under a dialog opened over them step
  back behind a 3px blur: the last opened has the keyboard.
- **Sign in:** a 377 dialog. Sync needs an account and nothing else does; the browser opens on
  the sign-in page (Google, GitHub or Discord) and the dialog shows the code to approve there,
  centred, in the mono at `--t-xxl`, with a flat copy button beside it and an amber spinner while
  it waits. Cancel is flat; after a failure, Try again is the primary.
- **Lock screen:** not a dialog but a whole opaque window (`rgb(var(--window-rgb))`, over
  everything but the title bar, dialogs included) that fades in over 0.16s. A centred 377px column, 13px between
  parts: a 34px lock icon in amber, a 600 title at `--t-xl`, a password or PIN well with the
  primary Unlock beside it (Password / PIN switch as flat buttons, the picked one amber), then
  passkey and Windows Hello as plain buttons, and "Your sessions keep running." in `weak`, with
  whether AI assistants go on. Sealed, it is the same screen: the title says "xtermium is sealed",
  only the password well is there, and a quiet link under the words swaps it for the recovery
  passphrase and back. Sealed since the start, the words leave the sessions out, and under the
  passphrase a closed "I have neither" holds Start over, a plain button with what it does above it;
  later it says to quit and start xtermium again for that. Locked where it was to be sealed, an
  `error` line says why it couldn't.
  A small window scrolls it.
- **Session editor:** 610 wide whatever it holds. The thirteen types in five equal columns (a name
  that doesn't fit ends in `…`, the whole one in its tooltip), then where it connects (one
  "Host / port" row for every type that has a host), then the login, then Name and Folder; Advanced and "Icon, colour and notes"
  closed unless used; Save in the fixed footer.
- **Arrival:** dialogs, the palette, the bars over a terminal (find, reconnect) and toasts share
  one entrance, `float-in` in `ui/app.css`: a fade from 5px short of where the layer hangs,
  in 0.16s on `--ease-out`. The offset `--from` is 5px below by default and -5px for things
  hanging from the top (the palette, the find bar). The scrim behind a dialog fades in
  (`fade-in`) over the same 0.16s.
- **Palette:** 610px wide, 12vh from the top, at most 1/φ of the window tall, with 5px corners.
  A search well over 26px rows; the keyboard's row is current (`raised`, amber at its edge), with its shortcut in a `kbd`
  at the end of the row. Empty, it lists the open tabs, then the saved sessions, then the actions,
  the saved layouts, the snippets and the tunnels to start or stop: a machine before a verb. Under
  the search well, Sessions, Snippets and Hosts filter buttons, each with its count; Tab steps
  through them without leaving the field, and picking one again gives back everything. A typed word has to sit in one stretch of a row's text (an abbreviation
  like `prd` for `prod`), never letters scattered across it. A match in a row's name ranks above one found only
  in its hint. The palette's shortcut pressed again closes it, and closing, or running a row, first gives the keyboard
  back to what had it, so a dialog opened from there returns it there.

### Tags, Keys and Toasts
- **Tag:** amber text on the amber wash, 3px corners, `0 5px`, label size, at most 80px wide; on a
  folder's row in the rack, plain `weak` text.
- **Key cap (`kbd`):** an inset well with a hairline and a 2px bottom border so it reads as a
  key, in the mono at label size, without ligatures (the two pluses of `Ctrl+Shift++` stay two). The
  arrows are signs on every system (`Alt+↓`); macOS writes the modifiers as signs too.
  A sentence that names keys shows them as caps too, in dialogs, toasts and tooltips: write it plainly and
  pass it through `Keys.svelte` (`ui/lib/keys.ts` finds the keys, in every language).
- **Toast:** panel, hairline, 5px corners, `5px 13px`, Menu shadow, 34px above the bottom edge.
  It arrives with `float-in` and leaves faster than it came, fading out in 0.1s. One with an
  action (Undo after a delete, Reopen after Close other tabs) carries an amber link button,
  takes the pointer, and stays 8s instead of 2.4s. A sentence said again while it shows stays
  the one toast and starts its time over, and three show at most (the oldest leaves). One that asks for an answer
  (someone wants to send you files) stays until it is dealt with.
- **Tooltip (`.tooltip`, `ui/lib/tooltip.ts`):** a tool button's title in the app's own panel at
  `--float-alpha`, hairline, 5px corners, `3px 8px`, label size on golden lines, Menu shadow, at most 377px
  wide; its shortcut follows in a `kbd` in `weak`, one cap each when there are several (Dynamic). It hangs under what it explains (above when
  there is no room) and takes no pointer. It shows once the pointer has rested there for 1.5s,
  each one anew.
- **Quota bar (`Quota.svelte`):** sync storage used, in the account menu and Settings › Account and sync. A
  3px track in `line` with 2px corners, filled in amber; the fill turns `warn` when nearly full
  and `error` when full, and a label-size line under it says how much. Not a native `progress`,
  so its 3px track and 2px corners are the system's; a native `progress` (file transfers) takes
  the accent through `accent-color` but keeps the engine's shape.
- **Quality bar (`QualityBar.svelte`):** the RDP picture against speed, in the session editor and
  Settings. A native range with the step names under it, Quality at the start to Speed at the
  end, the picked name in amber at 600, and a `weak` line saying what it means. At most 420px
  wide, `--dim` when off. It applies on the next connect.
- **Hint (`Hint.svelte`):** a dismissible tip in a `.form` grid, under the field it explains: a
  14px info icon and `weak` text, ending in a quiet underlined "Don't remind me again"
  (`settings.quiet_hints`). Settings › General brings the dismissed tips back.

### Local File Tab
A text file of this computer in a tab (`TextFile.svelte`), the one kind that connects nowhere: its
hue is paper (`k-file`, `#d8d2bc`; `#6f6a55` on light) and its glyph a sheet. Under a bar like the
other views' (`3px 8px`, a hairline under it): Save, Save as… and Open… as flat buttons in words
(the icon set has no disk, and the words are read faster than a glyph is found), the path in
the mono at label size in `weak`, "not saved" while it isn't, a segment for the line ends (LF,
CRLF) and the encoding as a `weak` label. The text is a plain field in the mono at `--t`, `8px
13px` in, on the pane's ground. A tab with changes that aren't saved carries a 7px `fg` dot after
its name (a terminal tab whose output is being saved to a file carries the sheet glyph in
`error` instead: a shape of its own). A file that changed on disk under changes of your own brings a note under the bar (a
`warn` glyph, the sentence, Discard mine, load the file, and Keep mine, overwrite the file); closing with changes asks, with
the keyboard on Keep editing. A server's file (opened with Edit in the file panel, over SFTP or
SMB) is the same tab: the tab it came from is named before the path in `fg`, there is no Open…,
and Save as… keeps a copy on this computer. Shared in a Terminal Co-op ring, the others get the
text and may change it (what they type goes to the owner's tab, who saves it; the last to write
wins): the same tab without its tools, the owner's name before the tab's, and a `weak` line
saying so. Changes that aren't saved are asked about wherever they would be lost: closing the
tab, closing its window, quitting. The question names the files and offers Save all, without
saving (the danger button) and Keep editing, which has the keyboard.

The file panel's head names the host and, for an SSH or RDP tab, ends in a segment (SFTP, SMB):
how the files travel for that tab. Its tools gain Upload (the system's picker; a folder goes from
the list's menu, which also has Refresh) and Edit (a pencil, dim until one file is picked),
which opens the file in an editor tab. The tab strip's search opens the editor's own find bar,
the terminal's in every part (a field, "2 of 7", Aa, previous, next, close), hung under the
editor's bar. A saved File session says where its file is with a segment (This computer, On a
server) and, on a server, which saved session's. A session's own choice is a segment in its editor, File
transfer: Default (SFTP or SMB by kind), SFTP, SMB, Off.

The editor under the bar is the mono at `--t` on `--dense` lines: a `weak` line-number gutter behind a hairline, the
syntax colours above (Colors), indent guides and whitespace marks in `weak` mixed down (35% and 65%), and a
select for the language. The bar ends in a ⋮ "Editor options" menu of ticks: Word wrap, Tab size, Indent guides,
Show whitespace, Scroll past end, Open HTML and Markdown as preview. In a narrow pane the path gives way first and
then the bar takes a second line, so no button is cut off. An HTML or Markdown file has a Text / Preview segment:
the preview is a sandboxed frame inset 5px in a hairline, under a note that counts what was left out, with a flat
"Open in browser".

### Containers Tab
What runs on a Docker, Podman or Kubernetes place, as one list (`Containers.svelte`): a head with the
session's icon, its name, the context and namespace pickers (Kubernetes), a search field and Refresh.
A row opens a shell or the logs as a tab of its own; its menu groups Restart… behind a line with
Stop… last, and both ask first. A read that fails says so in `error` with Try again, and the last list
stays with the time it was read, at 70% opacity.
A row is a `--control` high grid: an 8px state dot (`ok`, `warn`, `error`, else `weak`), the name at 500, then image,
state and ports, and its icon buttons at the end (shell, logs, ⋮); groups are headed in `--t-s` `weak` 600 (a Swarm
manager's services under their own), a Swarm task is set in 13px under its service, the keyboard's row is on the amber wash. In a narrow pane the details move to a second `--t-s` line.

### File Transfer Tab
Two `FileList` columns (`FilesTab.svelte`), This computer and the server, with the copy button
between them (F5) and one transfers list under both. A narrow pane shows one column, with a segment to
switch; the server's long name gives way with an ellipsis. A connection that isn't encrypted says
"Unencrypted" in `warn`.
A list row (`FileList.svelte`) is `--row` high: a 16px icon, the name, then size and date in `weak` (the date at
`--t-s`), every other row on a faint neutral stripe, chosen ones on the amber wash, a cut one at 55%. A folder a drag is over takes the 18% amber mix;
files dragged in from outside outline the list in amber with a floating line saying where they go. Transfers
(`Transfers.svelte`) stack under it, eight rows tall at most, each with a full-width `progress`.

### Handoffs Panel
The second view of an agent tab's side panel (`Handoffs.svelte`): the notes agents left in its folder,
"All folders" to see every one. A row is the name over a `--t-s` `weak` line (from, to, age, Reviewed
or Unreviewed in `warn`); the open one unrolls the note as plain text, one primary (Continue in…),
Mark as reviewed, then Edit and Delete as icon buttons at the end. A long folder path wraps.
The panel's other view (`History.svelte`) lists the tool's past conversations: title, a `--t-s` `weak` line of date,
age and size, and continue, rename and delete buttons that show on hover or keyboard focus.

### An Assistant's Hand and Questions
What an assistant does is drawn where it does it (`AgentHand.svelte`), in `k-agent`: a pointer with a white rim that
glides to the spot, a 34px ripple for a click (dashed for a right or middle click), a `--row` chip saying who does
what, in the view's bar or floating 8px above its foot, and three hopping dots while it types. Before a call that needs a yes,
a 610px dialog ("Allow this?", `AgentAsk.svelte`) says who, where and what, the exact command in the mono, and how
long the answer holds (radios). Deny has the keyboard, and the time left to the automatic no stands in the foot.

### Remote Desktop and Website Views
A remote desktop (`Rdp.svelte`) is the picture on its own near-black (`#0c0c0c` in both themes), its status centred
over it at `--t-xxl` with key caps, wrapping inside a small pane ("Cancelled." once stopped). What floats over it (the
unencrypted-connection bar with a `warn` edge, who has control, where dropped files go) is a float panel with the
Float shadow. A website tab's address bar (`Web.svelte`) is `3px 5px` over a hairline; in a narrow pane it wraps and
the address keeps at least 144px.

### Colour Panel
A colour setting is a swatch button (34px by `--row`, over a chequered ground so opacity reads) that
opens a `.menu` 233px wide (`ColorPick.svelte`): a row of round swatches with the default first and the
system's picker last, an 18px round swatch with a plus on it, the colour code field, an opacity slider where the setting has
one, and "Back to the default".

### Snippets, Tunnels and Smaller Pieces
Snippets, SSH tunnels and Shared logins are 610px dialogs. A snippet is a row (name over its command in the mono at
`--t-s`, a primary Run, then Edit and Delete as icons) under a filter and New snippet; Enter runs the first match, whose
row is `raised`. A tunnel is a card (hairline, `--r-menu`, `8px 13px`) holding its Start / Stop and flow diagram
(`Flow.svelte`: the SSH tube amber while it runs, `--fwd` and `--back` traffic). Pieces that forms share: "Copy the server
from" (`SshPick.svelte`), a Login list with a flat Manage… (`Login.svelte`), and the two around host and port for a
gateway (`Endpoint.svelte`). Ciphers are check boxes in as many 233px columns as fit (`Ciphers.svelte`). Agent activity
(`AgentLog.svelte`) is a filtered list, a row's tool and command in the mono over who and where. A handoff is edited in a
610px dialog (`HandoffEdit.svelte`). Closing a form with changes asks "Discard changes?" (`Discard.svelte`, keyboard on
Keep editing). A person is a round picture or first letter (`CoopPic.svelte`, 13, 21 or 34px), ringed in their ring colour.

### Kind Glyph (signature)
A 21px tile with 3px corners, the kind's hue as the icon colour on 15% of the same hue (`.glyph`
in `ui/app.css`). It sits beside each way to start on the start screen and makes a connection
type recognisable before you read its name. The session editor's Type picker is a row of them:
one button per kind, glyph and name, the picked one in the amber wash. The type comes first in
the editor because it decides every field below it; changing it keeps the host typed so far.

### Broadcast Outline (signature)
Every terminal that receives broadcast keystrokes gets a 2px inset outline in `--broadcast`
(the accent on dark, its amber fill on light, drawn as it is) or a chosen colour
(`--oc`, on light darkened to Oklab 0.7 if pale), drawn inside the pane at 3px corners. Its style is the user's (steady, breathe, fade,
ring, dashed, march, rainbow, off), and its colour one of six swatches (the accent, then coral, green, teal,
blue and violet) or any colour from the picker. Over the tiles layout the panes are exactly the ticked tabs:
unticking a tab's box in the strip hides its pane, ticking shows it. While broadcast is on, the focus ring around the pane you type in
turns to a 2px dashed ring in the text colour (`--broadcast-focus`: `fg` on dark, `weak` on light, where black dashes
looked dated), so it never reads as one band with an outline in the same colour; the user may pick another of the same styles, a colour, or none. It stays where
the ring is: stepped further out, the window's edge cut it off at the sides and the bottom. On
light a pale outline colour is darkened to at most 0.7 Oklab lightness, keeping its hue, so it
shows on a light terminal without becoming a heavy frame. Lightness clamps on a user's colour
(`.tinted`, the outline) go through `oklab(from …)`, not `oklch(from …)`: Chromium drops a greyish
colour's hue in the latter and draws it pink. All animated styles stop under reduced motion, and
the preview in Settings › Appearance holds still while it is scrolled out of view.

Each of the three lines (Focused pane, Broadcast outline, Broadcast focus) has its own opacity in its
colour panel, never below 30% for the broadcast outline and 10% for the others.

### Send and Receive Files
A 377px `Modal` hung from the top, like the ring's. Transfers come first, the newest on top, each set
off by a hairline: the upload or download icon, the name (`and {n} more`) over a `--t-s` `weak`
line of count and size (on the way, led by "To {name}" or "From {name}"), then one state block and its answers, flat on the left of the one that goes on.
Then "Send" (two buttons) and "Receive files" (the passcode field, as Co-op's). Gold marks one thing:
the transfer's answer; the two ways in are gold only while the list is empty. A question (cancel,
half-received files, names already there) takes the answers' place and puts the keyboard on the harmless
button, except "Keep both", which is safe and gold; the half-received one comes by itself and takes no focus.
Nothing that lets a person in is focused by itself.
Pause and Resume are one button, and Keep going hands the keyboard back to Cancel. A send appears on the activity bar (paper plane, a count of those going) only while the list holds one;
what needs the person while the window is shut is a toast with "Show".

### Co-op Ring and Pointers
A tab shared in a Terminal Co-op ring wears a small ring (8px, 2px stroke in `ok`) after its name;
a tab shared with you is a `k-coop` tab. The ring's dialog is a 377px `Modal` hung from the top (`top`), so it grows downwards as people come,
and its body scrolls while the foot stays. With no ring on, three ways in stand 13px apart: the primary
"Start a ring" (a flat "Ring log" beside it once this computer holds one), "Join a ring" with a
passcode field that says "Passcode" in the interface's face while empty (the mono and its spacing come
with the first character) and the length in words above it, and Your computers: a row per reachable
computer of the account (the desktop icon, its name, its system in `weak`, then "Open its tabs" for one
this computer is paired with ("Can't be reached now" in `weak` while it can't) with a flat Forget beside it, which
asks in place; else "Pair…", which opens a code field with Cancel and the primary Pair
under the row). Settings shows the code a computer gives out as a `kbd` at `--t-xl`, 600, with the time
it has left beside it.

The owner's ring reads top to bottom: the ring drawing; people asking to join (21px picture, name, then
Decline (flat), Watch only and the primary Approve, which take a line of their own under a long name);
People (n/9), a row each with the picture in their ring colour, the name over a `--t-s` `weak` line
(how they are connected, and what they are typing in), a "Can type / Only watches" list and a ⋮ menu
(Rename…, and last Remove, a `.danger` item); Invite, a bold flat fold with the passcode in `--t-xxl` mono,
open while the owner is alone; Shared tabs, a `--control` row per tab with its tick, session icon and
name, "Share all", who is typing or has control under the name with "Take back"; Options (labels 120px at most, the same
picture quality and away settings as Settings, and "Keep a log of this ring"). The foot holds "End the
ring" in `error` at its start and "Log" at its end. A guest sees whose ring it is, whether they can type
or only watch, the drawing, the people, the tabs shared with them (flat rows that go to the tab), that
the host keeps a log (an info line), and "Leave the ring". On your own computer's ring there is only what it is and
"Disconnect".

Up to three people are drawn as a ring (`CoopRing.svelte`): a flat ellipse with the owner's 21px picture
in its middle, where everyone's connection meets, the second person's at its left end and the third's at
its right, and clear of it (over it for the owner, under it for the others) their name (`--t`) and what
they send and receive a second: two figures in `--t-s` mono, an arrow, the number in `fg` and the unit
in `weak` (b, Kb, Mb, Gb, Tb), each in a room of fixed width so a changing figure moves nothing beside
it; they are read over the last 3 seconds, so they move calmly. Alone, it is a dashed `line`; with two
people connected an amber line comes up over it in 0.3s (as a running tunnel's tube is amber) and amber
packets go round: one while it is quiet, two from a kilobyte a second, four from a megabyte, a lap in 20
to 4 seconds. A packet fades in and out where it is and the speed eases to its new value, so nothing
jumps; under reduced motion there are no packets and the lit ring alone says people are connected. A
seat fades in (0.2s), and the third person glides to the left end when the second leaves (0.3s,
`--ease-out`). Someone let in but not connected is dimmed. More than three are pictures spread round a
rounder ring, named on hover, with no text. The drawing is only a picture: what can be done to a person
is on their row.

The ring log (`CoopLog.svelte`) is a 610px `Modal` over it: one line on what it holds, a list of rings
("This ring", then dates, then "All rings") beside a filter, and rows newest first (one time column a ring, date
and time apart, in `--t-s` `weak` with tabular figures, a sentence, the host after a middle dot, ×n), with Export… (a menu: CSV,
JSON) at the foot's start and Delete… in `error` at its end, which asks in place with Cancel focused.
Over a shared or remote pane, each other person's pointer is an 8px ring in
a mark colour (`COLORS`, held per person) with their 13px picture beside it, the name on hover. It
moves in 80ms and stands still under reduced motion. In a terminal tab of the ring, what each
other person has selected is drawn row by row in their ring colour at 30%, under the pointers
(`CoopSelections.svelte`); everyone selects on their own and sees all of it.

### Backgrounds
One picture or GLSL shader, or several of the built-in shaders together, behind the whole window: title bar, activity bar, sidebar, tab bar,
terminals and status bar alike, detached tab windows too. It is one fixed layer
(`.window-backdrop`, z-index -1, mounted by `TitleBar.svelte`; `Backdrop.svelte` takes no props)
and shows through the panels at the strength set ("Visibility" in the interface: a slider, 5 to 95%, 25% by
default; `BackgroundPicker.svelte`, in Settings ›
Appearance). It is every workspace's, or a workspace's own while you're in it (`backgroundOf` in
`ui/lib/backdrop.ts`). A flat button under the pointer is the `raised` or `hover` tint, as on a
Transparent window. A picture fills the window by default, cut to fit; it can also stretch, fit
whole, tile at its size, or sit centred at its size (`FITS`). A shader always fills. The app
brings its own (`ui/lib/shaders.ts`, files in `assets/shaders`: Trace, Dots, Rain, Isolines, Scanlines,
Horizon, the terminal's and the chart table's world): black and white, the negative on
light, seen through a colour when one is picked (Colour: None, Accent, Custom; the accent follows the interface's), always moving, drawn at full resolution and 60 frames a second, and calm enough for text at
25%. The picker is a row of kinds (Nothing, Built-in shaders, Your own file: joined buttons in a
well, the picked one `picked`), and only what belongs to the picked kind shows under it. Since the
Settings window covers the terminals, a preview is shown on top of the page, 207px tall: the small window
(`AppMock.svelte`) over the background at its strength, let through as a real
terminal lets it. It stays in view while the settings under it scroll, the sound's too, in a window
at least 610px tall. The colour schemes live in Settings › Terminal, under that page's own preview
(`SchemePicker.svelte`): six tiles at most, three families each dark and light (xtermium, Solarized,
Catppuccin; three lines in the scheme's colours on its ground, a 2px `gold-fill` border on the picked
one) beside Auto / Pick one, and a + tile that takes a scheme of your own (terminal.sexy's JSON). Scheme
tiles and the built-in shaders' tiles are one size, 89 by 55px, in rows that fill the width. The shaders'
are still but for the one pointed at, which runs and is named above them.
The strength ("Visibility") is in the preview's corner, across from the text: four small bars to
click (`Levels.svelte`: 19 by 5px, `gold-fill` up to the one picked, with 21 by 34px around each that
takes the click; Faint, Low, Mid and High are only their tooltips). Joined
buttons say whose background it is, every workspace's or this one's. Taking a background away, or picking a tile over a file of your own, has an Undo.
Shaders can move with what the computer plays (`sound.svelte.ts`, `SoundPicker.svelte`, off by
default), in every workspace: on a hit (anything sudden, said as it falls) they run faster, come a little nearer and light up, and they
run faster when it's loud. The effects stand in one row, each as wide as its name: a check box that turns it off and on
again, as strong as it was, then three of the same bars (Low, Mid, High; Mid is as made). A slider
beside the heading sets how keenly hits are heard. Picking a
strength shows it on the background itself for three seconds. A line says
when nothing is heard.
Each tile turns its own on and off, and of several the brightest shows at each pixel (the
darkest on light), so text reads as well over many as over one. The tiles keep still under reduced motion. The title
bar's centre field is `rgba(var(--deep-rgb), var(--chrome-alpha))` in both themes, so it is
see-through over a background like the panels.

### Session Icons
Interface icons are Boxicons SVGs through `Icon.svelte`: 16–18px in controls, 13–15 in tabs and
the status bar, 21 in the title bar, 34 on the lock. They stand still, except a loader that spins
(in amber) or a live dot that pulses while something is in progress.

Session and folder icons (`SessionIcon.svelte`) are 42 drawings of xtermium's own
(`assets/icons/session`; `ICONS` and `ICON_NAMES` in `api.ts`), or the user's own picture. They are
**duotone**: one hue, the session's kind's, in three strengths.
- **Line:** 1.7px strokes, round caps and joins, on a 24px grid with 2 to 3px left clear round them.
- **Wash:** the closed shapes filled with the hue at 26%.
- **Bright part** (`.d-fill`, `.d-line`): the one or two details that say what it is (a lamp, a
  prompt, a flame): the hue mixed with white, 45% hue on dark (`--icon-tone`), the hue itself on
  light, where paler would fade into the ground.
- **Moving part** (`.a-*`: blink, wave, flow, trace, spin, bob…): usually the bright one. It plays only
  while the pointer is over that session's row or tab, never on the interface's own buttons, never
  under reduced motion, and not at all when the icon is set to Static. At rest both look the same.

A drawing holds no colour of its own, so a kind's hue always reads. It must still be told apart at
13px: one subject, no more than two details. Names that left the list keep their plain Boxicon, so
a saved session never changes its picture.

**The icon picker** (`Appearance.svelte`) shows them at 18px in 30px squares, fourteen to a row in the session,
folder and tab-group dialogs, the default first. The picked one stands on the amber wash with a 55% amber edge on
both themes, since its glyph keeps its own colour. Under them, from the same edge, the Animated / Static
segment, then pictures of your own. Every square has a name in the interface's language and says
whether it's picked.

## Do's and Don'ts

### Do:
- **Do** use only Fibonacci pixels for spacing and radii (1 2 3 5 8 13 21 34), with padding pairs
  on the scale, horizontal at least vertical (`3px 8px`, `5px 8px`, `8px 13px`).
- **Do** set every text size from the type tokens (`--t-s --t --t-l --t-xl --t-xxl`), and
  dense line height from `--dense`.
- **Do** size things with `--row` (21px), `--control` (26px) and `--bar` (34px), and write any
  derived value as `calc(…)`.
- **Do** keep amber for focus, selection, toggles that are on, links, drop targets and the one
  primary action. Read it as `var(--gold)`, since the user can change it.
- **Do** colour a session by its kind hue (icon, tab connector, glyph tile) through `--kind`.
- **Do** paint chrome as `rgba(var(--…-rgb), var(--chrome-alpha))` so the Transparent effect shows through.
- **Do** end a menu with its destructive item (`.danger`) and start groups with `.sep`.
- **Do** offer Undo instead of a question when the thing can be put back, and ask (with a
  danger button) only when it can't: a running connection, a folder of sessions, a restore.
- **Do** focus the safe answer when yes can't be undone or is a security call (Cancel on a
  delete or restore, Keep editing on discard), so Enter never does the irreversible thing; an
  ordinary yes (Close tab, which Reopen can undo) keeps the focus. The one security call that
  focuses yes is trusting a host, RDP server or BMC (Trust, as ssh's "yes"): seen for the first
  time, or with a key that changed, which is asked about with both fingerprints.
- **Do** make tool buttons icon-only with a tooltip.
- **Do** pass a person's colour through `marked()` for an icon and `.tinted` for a name, never raw.
- **Do** draw a new session icon in the duotone's three strengths, with a moving part and no colour of its own.
- **Do** keep motion to state and continuity, in three durations: `--quick` (0.1s) for an exit,
  `--move` (0.16s) for an arrival or a change of state, `--glide` (0.2s) for a thing moving to
  another place; arrivals on `--ease-out`, a new floating layer through `float-in`, exits faster
  than entrances. The longer ones are named: the welcome leaving in 0.12s, the Co-op ring's 0.3s
  line and seat glide and its 0.5s packets, the 2.6s fade of a found setting. When one view replaces another (the
  start screen giving way to the shell typed into it), the old one leaves first and the new one
  arrives after it. Things in a row (tabs) glide to their new places, already in their new order.
  All of it stops under `prefers-reduced-motion` and with Settings › Appearance › Less motion
  (`data-still`): CSS through `ui/app.css`, script and Svelte transitions by asking `still()`
  in `ui/lib/motion.ts`.
- **Do** show what an assistant does where it does it: a hand where it points, its words as it types,
  and a mark on the tab, in the agents' hue (`k-agent`), gone a moment after it's done.
- **Do** use logical properties (`inset-inline-*`, `margin-inline-*`) so right-to-left mirrors.
- **Do** leave the interface in the system face (`var(--ui)`, inherited from `body`) and use
  `var(--mono)` only for what is read character by character: code, commands, keys, fingerprints,
  passcodes and figures that must line up.
- **Do** show the logo through `Logo.svelte`, so its tiles and wordmark follow the theme through
  `--mark`.

### Don't:
- **Don't** use off-scale spacing (4px, 6px, 10px, 12px, 16px) in padding, margin, gap, inset,
  offsets or radii, or a raw `font-size` in px; the scale test fails on those. Sizes (width,
  height, line-height) aren't tested: keep them on the scale or name the exception.
- **Don't** put a shadow on a resting panel, tab, row or button or write a new shadow value for a floating layer: use `--shadow-float` or `--shadow-menu` (a dialog has none: `--shadow-dialog` is `none`).
- **Don't** use amber for headings, icons, illustration or large fills other than the primary
  button.
- **Don't** use a kind hue to show state, or a status colour to mean a kind of connection.
- **Don't** let a user's colour recolour a session's icon: marks go on names (`.tinted`), in the rack and on tabs,
  and accent presets stay off the kind hues and the error red.
- **Don't** hard-code the accent's hex (the places that must show the default take `AMBER`
  from `api.ts`), or the chrome as an opaque hex.
- **Don't** animate the interface's own icons, bar a spinner or a pulse that says something is
  waiting. Only session and folder icons move for their own sake, and only on hover.
- **Don't** add big padding or wide gaps. The densest comfortable layout is the house style.
- **Don't** stretch a control to fill a grid cell or a row for symmetry: a segment, a button, a
  swatch row stays as wide as what it holds (`.seg` is `fit-content`), and the room left is left.
- **Don't** offer the same kind of choice two ways: a few named options are a segment, on every page.
- **Don't** say "1 sessions": a count goes through `_()` as `{n} sessions`, which says one in the
  singular in English (`ui/lib/plural.ts`); word other languages so any number fits.
- **Don't** let a page scroll sideways: a segment, a link and a label wrap, a path ends in `…`
  with the whole of it in its tooltip.
- **Don't** stand a card inside a panel to hold a few settings or an explanation: a heading, a
  hairline and the grid are enough, and a sentence that only explains a label is that label's tooltip.
- **Don't** set a title, button, tag, status line, menu or list in the mono, or bring back a
  token for "short text": the interface is one face.
- **Don't** use the logo's amber `#FFC20E` or `--mark` outside the logo, or recolour, stretch,
  rotate or add effects to the logo.

## Token audit (2026-11-08)

Two reviews read this file against `ui/app.css`, every component's style block and
`scale.test.ts`. What they found is either fixed or listed here, so the next change knows the
state of the system rather than rediscovering it.

**Fixed on 2026-11-08.** The light theme's `weak` (`#55555c`), `ok` (`#155c3d`), `error`
(`#a4242d`) and `warn` (`#745000`) were darkened so each holds 4.5:1 on `hover` too (they held it
on `panel` only); `--scrim` and `--scrim-soft` replaced two literal ground colours; `fade-in` runs
on `--ease-out` everywhere; raw radii became `--r-control` / `--r-menu` (`kbd`, `.tag`, the
scrollbar thumb, the terminal's thumb, Flow's spark, a tunnel's tag, the appearance preview);
`input[type="color"]`, the title bar's mark and the guide's rings read `--control` / `--row`; the
toasts sit `--bar` up; the tab menu's tint swatches are the 18px every swatch is; list rows under
the pointer take `raised` everywhere (Credentials, Snippets); the hint's "Don't remind me again"
is the one `button.link.quiet`; the rules above now say what the test enforces, what padding pairs
are, where the nested curve stops, which motion runs longer, and name `--solid`, `--tint-lo`,
`--tint-hi`, the Ember/`error` collision and the RDP bars.

**Also fixed, later the same day.** `--icon` (18px) and `--icon-s` (16px) for the icon offsets,
which were `calc()`s over literals (the palette's search icon was drawn at 18 while its offset
assumed 16: it is 16 now); every `gap: 5px` reads `--gap`; `--quick`, `--move` and `--glide`
replaced nineteen duration literals (0.15s joined 0.16s); `--dim` replaced the 0.5, 0.55 and 0.6
step-backs; the collapsed rail is derived. The file panel's transfer progress now sends the
transfers alone (`files-progress`), not the whole listing ten times a second.

**Checked again on 2026-11-30.** Every token `ui/app.css` defines is used and every `var(--…)`
in the stylesheets is defined; the frontmatter's colours, radii and sizes match the stylesheet.
The light theme's `weak` and `warn` have moved since the note above (`#5f5f66`, `#a34800`; Themes
has the ratios), and the select chevron's light stroke follows `weak`. The sidecar's motion list
now names `--quick`, `--move` and `--glide` and no longer lists the sidebar search, gone then (it came back on 2026-12-09, a field on the rack).
The Co-op name tag's corner reads `--r-window`. Literals left on purpose: a folder caret's 0.12s
turn, the Co-op pointer's 80ms move and 700ms ripple, the quota bar's 2px and the scheme
swatches' 1px corners (thinner than `--r-control` allows), a disabled button's and an absent
seat's 0.45, and the RDP view's own black (`#0c0c0c`, `#ccc`), which doesn't follow the theme.

**Checked again on 2026-12-12.** Every token is defined and used (the `--c`, `--kind`, `--tint`,
`--t-side`, `--ws`, `--pad`, `--size`, `--mine` and `--f` a component sets inline included), and
the impeccable detector finds no anti-pattern in `ui/`. Fixed: the palette's keyboard row
(`.item.on`) and the All tabs menu's tab in use (`--picked`) took the *current* recipe; a picked
swatch is the `fg` ring of `app.css` everywhere (Appearance's own `gold-soft` ring is gone); the
custom-colour swatch's gradient reads the theme's kind hues; a highlight rule's colour field is
`--control` square; `--dense` (1.4) replaced the four `line-height` literals and Co-op's 1.3;
the guide no longer re-declares `h2`; the title bar's frontmatter height is `titlebar` (42px), and an on flat tool's 55% edge is written down. Appearance's "Default" swatch drew nothing for a session
outside a coloured folder (its colour was empty): it falls back to `fg` in the component now,
not in one caller. `scale.test.ts` accepts only the type tokens (and `--t-side`) as a size, and
checks what's left of a value once its `calc()`s are taken out instead of skipping the whole
declaration. Stale since the last check: the field hover recipe is gone (only `weak` edges a
hovered radio or scheme card).

Left on purpose, besides the 2026-11-30 list: the file list's zebra stripe (a neutral
`rgba(127, 127, 127, 0.06)` that reads on both themes and under a picture), the select chevrons'
`weak` baked into each theme's data URI (a `background-image` can't read a variable), the
rainbow outline's own hues and the white rims (the range knob, the ring outline's glint, a
Co-op name tag over its peer's colour), the highlight rules' default colours (the backend's
`settings.rs` holds the same), and the one-off widths: each sizes one component (the file panel
340px, the Settings pages 183px, menus 190px, the tasks menu 260px, the rename field 160px, tab
titles 180px, the chord field 150px, the catalogue 220px, the account menu 280px, the tunnels
status 320px, previews 144px); a width that a second component needs becomes a token then.

## Token audit (2026-12-19)

After the shader set, the Settings rework, the tab look and the flat pass (app PRs 157 to 162) the
document had fallen behind the app; it now says what ships. Rewritten: the tab strip (rounded
tiles standing apart, no accent line; groups as a chip and one bar), dialogs (solid, a title bar
of their own, no shadow), the start screen (two cells and a hairline), Settings' compact pages
(paired rows, one segment control for a few choices, check boxes two to a row, previews pinned on
top, a search, quick filters and a pager on long lists), the accent's five presets, the sound
effects' row, tiles of one size (89 by 55px), the empty rack's one line, and three new don'ts (no
stretching for symmetry, one control per kind of choice, no cards inside panels).

Fixed in code: the start screen's cells were 480px wide and stacked under 720px, and Settings'
paired rows broke at 900px, none on the scale: now 610px, 754px (two 377px columns) and 987px;
About's links block was 520px, now 610px; the default amber's hex stood in six places and is one
name, `AMBER` in `api.ts` (backdrop.ts keeps the literal: it imports only types so its tests run
without the app); `.seg` was declared twice; two style notes still said Settings pads its page by
8px.

Left on purpose: a tab's and a group chip's corner is `min(var(--r-window), 8px)`, the window's
curve but never rounder than a tile 28px high can carry; the breathing broadcast outline's 16px
inner glow; the sound sensitivity slider's 144px.

## Token audit (2026-12-20)

A pass over states and the pages the last one left: buttons had no pressed state unless they
carried an icon, and now dim a step when pressed, one rule in `app.css`. Security and Account and
sync took the compact recipe (paired grids, a segment for Co-op's three picture qualities,
explanations in tooltips, warnings kept in words); the trusted keys' own pager became
`Pager.svelte`, which paired computers and the Workspaces page now use too; All tabs and the
saved layouts' menu search once they pass eight rows; the start screen lists Recent. The author's
name in `NOTICE`, the README and the helper's manifest is the handle the app's About shows.

The motion pass that followed added no new movement of its own, only answers that were missing:
the slider knob's and the check box's states above; what an action answers with (`.ok`, `.error`
lines put on the page: "Saved.", what went wrong) and a remote desktop's status over its picture
arrive with `fade-in` over `--move` instead of popping. Left as they are on purpose: list rows'
instant hover, Settings pages and pager pages changing in a cut (nobody should wait to read a
page), and a segment's pick, which already eases as every button does.

## Token audit (2026-12-20, later)

Remote desktops take the keyboard in an unseen text field now (an input method needs one): nothing
to see changed. The detector's notes are the exceptions already listed. On the branch
`feat/local-file-tab` a twelfth kind arrives, Local file, with its hue `k-file` and the editor tab
described under Components; the session editor's types stand six to a row for it, what reaches
a machine first (SSH, RDP, VNC, BMC, Telnet, WinRM), then Browser, Shell, Serial, File, AI Agent.

## Token audit (2026-12-20, evening)

The File work merged (app PR 173): the Local File Tab section says what ships, with the file
browser's Upload, Refresh, Edit and SFTP / SMB segment, the session editor's File transfer and
Where segments, and the editor's find bar, which is the terminal's. The detector's notes are
still only the listed exceptions (the rainbow outline's hues, the white rims, the highlight
rules' default). Added since: the question before unsaved changes are lost with a window or at
quit, and control of a shared editor tab: its guests read it until the owner gives one of them
control, asked for and given in the tab's own bar with the shared desktop's words.

Logging and screenshots (issue 151): the tab menu gains Start / Stop logging (the sheet glyph)
and Take a screenshot (the monitor) as a group of their own; a logged tab's 8px `error` dot is
the one new mark. The session editor's Logging is a segment like File transfer (Default (On or
Off), On, Off), and Settings › Terminal gains two check boxes, the screenshots folder's row and
Decrypt a log or screenshot… (the key glyph). No new tokens. The log's file name is a field in
the mono (a path with `{date}`-like parts is read character by character), in Settings and in
the session editor, and the tab menu's group gains Save the screen and scrollback….

## Token audit (2026-12-20, night)

The detector's notes are the listed exceptions plus one new file that is no drift: the colour
fixtures of `ui/lib/schemes.test.ts` (scheme import tests; never drawn). Looked at in the app:
Settings › Terminal › Logging with the Log file field and the session editor's Logging rows;
both sit on the form grid at control height. One fix: the session's Log file field showed
Settings' file name as its placeholder, which read as a value typed in; it now reads Default
(the name), as the segments beside it do. A tab whose log can't be made says so in a `dim`
terminal line, as a reconnect does: no new surface.

## Audit (2026-12-20, late)

A review of the newest screens for what a keyboard or a screen reader meets. Fixed: every
icon-only button in the editor's find bar and the file panel's tools has a name as well as a
tooltip; the file panel's path and SMB sign-in fields have names; its errors, the editor's find
count and a failed save in the close question are announced (`role="alert"`, `role="status"`);
segments outside a dialog are named groups; the tab menu's colour swatches say which is on
(`menuitemradio`); each tab's close button and tick box names its tab; a tab that has ended
says Disconnected, not only by its amber. Two marks changed shape: a logged tab now wears the
sheet glyph in `error` at 13px, where its dot differed from the unsaved dot by hue alone. In
the editor Tab types a tab, and Esc then Tab leaves the text. The conflict note's buttons say
what each one loses.

Left as they are: a disabled menu item's reason is still tooltip-only, and the swatches are
named by their hex value.

## Audit (2026-12-26)

The newest surfaces looked at in the app at 640, 820 and 1280px, on dark and light, in English,
German and Arabic, with the corners and spacing at 0 and 21: the session icons and their picker, the Dynamic layout, Settings ›
Profiles and the title bar's profile button.

Fixed: at 640px the title bar's field was 20px wide once it had a profile and a sixth layout beside it; profile
marks were drawn raw (as low as 2:1 on light); an opened profile's fields sat under the row's line and
read as the next row's, and closing them dropped the keyboard; "When xtermium starts, open" was stretched across the
page; the icon picker's names were file names in English, the picked one was unmarked on dark
and to a screen reader, and Animated / Static floated in the middle; picking Dynamic with one pane seemed to do nothing;
two shortcuts in one tooltip weren't key caps; `++` was drawn as one ligature. The start screen
never stacked: its container query asked about itself, which matches nothing, so its second cell
was cut off in a narrow window. It is an `auto-fit` grid now.

One new token, `--icon-tone`. The sidecar's tabs were still the hairline ones of before
2026-12-19, and its kinds eleven; both now say what ships.

Left as they are: the swatches are named by their hex value; the workspace's colour on the title bar's
field is mixed with the ground rather than held to a lightness.

## Audit (2026-12-26, evening)

Every Settings page, the dialogs, the session editor's eleven types, the menus and a live SSH tab with
its files, looked at in the app at 640, 760, 1000 and 1280px and at 1.5 scale, dark and light, in
English, German, Greek and Arabic, at 0 and 21 corners and spacing, with a probe over each for contrast,
cut text, sideways scrolling and names.

Fixed at the shared place: paragraphs in dialogs carried the engine's margins on top of the body's
gap (21px where 8 was meant); segments, links and long labels ran out of a narrow Settings page or
were cut without a tooltip; the file field wore the engine's grey button; a menu's rows with a
shortcut were taller than the others; a heading beside buttons sat 5px low; in Arabic the prompt, the terminal
preview and addresses were scrambled; English said "1 sessions".

Fixed on their own: Permissions' rule is a segment (it was a select across the page); Terminal ›
Behaviour took the compact recipe; a shortcut's reset hides until there is something to reset, as every
other reset does, and names its shortcut; a done step's keys in Getting started are `weak`, no longer
dimmed to 2.6:1; opening a saved shell counts as its first step; a failed tunnel's reason has a tooltip; the session editor
asks about unsaved changes with `Discard.svelte`, as the other forms do. Words that no longer matched the app: workspaces
are switched in the title bar, places are written "Settings › Page", "Shell for it" is "Start screen shell".

Left as they are: Settings' check boxes stand 21px apart, under the 24px WCAG 2.5.8 asks of a target
(their whole label is the target, and the density is the house style); the title bar of a window without
the keyboard is 2.6:1 on dark, as inactive as it says; the palette finds commands by their name in the
interface's language only.

## Audit (2026-12-29)

After December's layouts and windows (sidebar layouts, the status bar's server numbers, the Co-op window and Ring log,
Ports, Send, the colour panel, focused-pane styles) and four rounds of fixes, the document was read against
`ui/app.css`, the components and a running debug build. Added: the segment and quiet danger button, busy buttons, the
editor's gutter, colours, options and preview, the container and file lists, the conversations view, an assistant's hand
and question, remote desktop and website bars, the narrow tab strip, sidebar and status bar, the syntax colours' use of
the kind hues, where violet is allowed, and the plain words rule. Corrected: a tab is as tall as the strip (34px, not
28), the session types stand five to a row, fourteen cable colours, file fields are a button and a name, the disk item
says Disk, the assistant's hand is `k-agent`, the motion setting is Less motion.

Checked and left: `ui/app.css`'s frontmatter colours, radii and sizes match; the sidecar's two `var()` values
(`gold-fill`, `field-line`) are written resolved. Left as they are: `color: #ccc` and `#0c0c0c` on the remote desktop,
the ports panel's and editor find bar's own widths, and a tab strip with no room between tabs (the owner's call of
2026-12-20).

A second reading of that list against the code corrected: the palette's keyboard row and All tabs' tab in use are
*current*, not on the amber wash, and the rack's own current row is not; nine workspace colours, not ten; the line
colour swatches are coral and teal, not red and cyan; the ports button open is an amber icon (a wash only on light);
the indented rows in Containers are Swarm tasks; the half-received question takes no focus. Added the pieces that had
no description.
