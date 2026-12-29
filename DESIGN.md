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

<!-- impeccable:design-map -->
Name: xtermium
Colors: primary: gold #ffb000; secondary: k-ssh #5c8df0; tertiary: ok #4fc08d; neutral: window #0b0b0d; primary: gold-ink #050506; primary: gold-soft rgba(255, 176, 0, 0.14) (+24 more in the sidecar)
Fonts: JetBrains Mono Variable (prompt, label-mono, mono); Segoe UI Variable Text (headline, title, body, body-strong, prose, label)
Type sizes: prompt 13px, headline 16.5px, title 14.5px, body 13px, body-strong 13px, prose 13px, label 11.5px, label-mono 11.5px, mono 0.92em
Spacing: 1 1px, 2 2px, 3 3px, 5 5px, 8 8px, 13 13px, 21 21px, 34 34px, gap 5px, panel-gap 8px, row 21px, control 26px, bar 34px, titlebar 42px
Radius: control 3px, menu 5px, window 8px, round 50%
North Star: "The Operator's Rack"
Rules:
- The One Accent Rule. Amber says "you are here" or "you picked this", and nothing else.
- The Plain Words Rule. Every text shown is a plain full sentence or a label, and new or changed
- The Logo Colours Rule. The logo's own amber, `#FFC20E`, and its white (`--mark`) live only in
- The Cable Colour Rule. A kind hue identifies a kind of connection and nothing else, and
- The See-Through Chrome Rule. Chrome backgrounds are written
- The Five Sizes Rule. Every `font-size` is a type token (`var(--t-s)` … `var(--t-xxl)`),
- (+7 more)
Elevation:
- Float: --shadow-float
- Menu: --shadow-menu
- Dialog: --shadow-dialog (none: solid, hairline, over the scrim)
- Scrim: --scrim
Don't:
- Don't use off-scale spacing (4px, 6px, 10px, 12px, 16px) in padding, margin, gap, inset,
- Don't put a shadow on a resting panel, tab, row or button or write a new shadow value for a floating layer: use `--shadow-float` or `--shadow-menu` (a dialog has none: `--shadow-dialog` is `none`).
- Don't use amber for headings, icons, illustration or large fills other than the primary
- Don't use a kind hue to show state, or a status colour to mean a kind of connection.
- Don't let a user's colour recolour a session's icon: marks go on names (`.tinted`), in the rack and on tabs,
- Don't hard-code the accent's hex (the places that must show the default take `AMBER`
- Don't animate the interface's own icons, bar a spinner or a pulse that says something is
- Don't add big padding or wide gaps.
- Don't set a title, button, tag, status line, menu or list in the mono, or bring back a
- Don't use the logo's amber `#FFC20E` or `--mark` outside the logo, or recolour, stretch,
Components (24): Buttons, Segment, Menus, Navigation, Kind Glyph (signature), Broadcast Outline (signature), Backgrounds, Session Icons, Button, Primary Button, Toggle (on), Tool Button, Search Field, Menu, Title Bar, Layout Buttons, Tab Strip, Session Rack, Tag, Status Bar, Kind Glyph, Session Icon, Tooltip, Getting Started
Map: ui/lib/scale.test.ts
Map: ui/app.css
Map: .impeccable/design.json
Map: ui/lib/Logo.svelte
Map: ui/lib/backdrop.ts
Map: ui/lib/WorkspacePicker.svelte
Map: assets/logo-horizontal.svg
Map: ui/lib/SessionIcon.svelte
Map: assets/icons/session
Map: ui/lib/split.ts
Map: ui/lib/Guide.svelte
Map: ui/lib/ColorPick.svelte
Map: ui/lib/Modal.svelte
Full: .impeccable/design-full.md (read a section when you need its detail)
