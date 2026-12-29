# Accessibility

xtermium should work for everyone who manages servers, whatever keyboard, screen or eyesight
they have.

## What works today

### Keyboard

- Every action can have a shortcut, and you can change any of them in Settings › Shortcuts.
- The command palette (Ctrl+Shift+P, ⇧⌘P on macOS) finds any action, session, open tab, snippet
  or workspace by name.
- Menus work with the arrow keys, Enter and Escape, and always stay on screen.
- Dialogs keep Tab inside them, and Escape closes the one on top. Enter does the safe thing:
  a question that can't be undone puts the focus on Cancel.
- Panes are reached and resized from the keyboard, and Find in terminal is Ctrl+Shift+F (⌘F on macOS).

### Seeing the screen

- Light, dark, or following your system (Settings › Appearance), plus terminal colour schemes
  and an accent colour of your choice.
- The whole interface scales from 80 % to 160 %. Terminal text has its own size and line
  height; Ctrl+wheel zooms one tab, and a wheel chord you bind in Settings › Shortcuts zooms all of them.
- The terminal cursor can be a block, a bar or an underline, and can stop blinking.
- When your system asks for more contrast, lines and secondary text step forward and the focus
  outline is twice as thick.
- `custom.css` in the data folder restyles the interface any way you need.

### Motion

- When your system asks for reduced motion, or with Settings › Appearance › Less motion on,
  xtermium turns its animations off.
- The ring around the focused pane can jump instead of glide, whatever the system setting.

### Assistive technology

- Icon-only buttons carry a name for screen readers, and a tooltip that names their shortcut
  when they have one.
- Dialogs are marked as modal dialogs, and short confirmations are announced as they appear.
- The interface is in 12 languages besides English, and Arabic is laid out right to left.

## Known gaps

- **Terminal text isn't read out.** A terminal is drawn on a canvas, so screen readers can't
  read its output. Typing reaches the shell through a labelled input field.
- **Remote desktops are pictures.** RDP, VNC and BMC consoles show the remote screen as an
  image, as other remote-desktop apps do.
- **No Windows contrast themes.** xtermium doesn't take their colours yet.
- **No automated accessibility checks.** Our tests check spacing and translations, not
  accessibility.

## Tell us

If something stops you from using xtermium, please
[open an issue](https://github.com/xtermium/xtermium/issues/new) and say what you were trying to
do, your system, and any assistive technology you use. Accessibility problems are bugs.
