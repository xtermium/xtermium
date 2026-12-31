# Patched libraries

Copies of libraries with changes we need before (or without) their makers taking them. `Cargo.toml` puts them in place of the originals.

- `vnc-rs`: see its own README.
- `wezterm-term`, `wezterm-surface`, `wezterm-escape-parser`: wezterm at `5bd1a6af`, the revision `Cargo.toml` names, without its tests. Three changes, to print text by the run instead of by the character (measured 3 to 9 times as fast):
  - `wezterm-escape-parser/src/parser/mod.rs`: `leading_text`, and its use in `Parser::parse`: text between sequences becomes one `PrintString`.
  - `wezterm-term/src/terminalstate/performer.rs`: `simple`, `print_simple` and its use in `flush_print`: a run of ASCII, Latin, Greek or Cyrillic that goes at a line's end is put there whole. Anything else goes the old way.
  - `wezterm-surface/src/line/`: `append_simple` in `line.rs` and `clusterline.rs`, which do that.
  Then what printed text could do to this computer (it may be anyone's: a server's, a log line's):
  - `wezterm-escape-parser/src/apc.rs`: pictures come along in the text, never as the name of a file or of shared memory here (`from_keys`).
  - `wezterm-term/src/terminalstate/`: an answer to a picture says nothing of what was sent (`kitty.rs`); unpacked pictures, the cells they cover and repeats have bounds (`kitty.rs`, `image.rs`, `iterm.rs`, `Edit::Repeat` in `mod.rs`). `pictures_reach_no_files_and_type_nothing` and `pictures_and_repeats_have_bounds` in `src/term.rs` hold them.

  And a resize in the middle of output loses nothing: a full row's cursor finds its place in the new width (`screen.rs` `rewrap_lines`, which also keeps the cursor's row when the scrollback is full; `resize` in `terminalstate/mod.rs`; `resizing_under_output_keeps_every_line`). Of upstream's own tests one, `test_resize_2162`, expects that cursor a column outside the screen; here it is on the last one, the wrap still to come. A new scrollback size reaches a terminal that is open (`Screen::set_config`).

`runs_print_as_characters_do` in `src/term.rs` holds both ways to the same screen. Moving to a newer wezterm: copy the three crates again, make these changes in them, and run it.
