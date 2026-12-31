# Patched libraries

Copies of libraries with changes we need before (or without) their makers taking them. `Cargo.toml` puts them in place of the originals.

- `vnc-rs`: see its own README.
- `wezterm-term`, `wezterm-surface`, `wezterm-escape-parser`: wezterm at `5bd1a6af`, the revision `Cargo.toml` names, without its tests. Three changes, to print text by the run instead of by the character (measured 3 to 9 times as fast):
  - `wezterm-escape-parser/src/parser/mod.rs`: `leading_text`, and its use in `Parser::parse`: text between sequences becomes one `PrintString`.
  - `wezterm-term/src/terminalstate/performer.rs`: `simple`, `print_simple` and its use in `flush_print`: a run of ASCII, Latin, Greek or Cyrillic that goes at a line's end is put there whole. Anything else goes the old way.
  - `wezterm-surface/src/line/`: `append_simple` in `line.rs` and `clusterline.rs`, which do that.

`runs_print_as_characters_do` in `src/term.rs` holds both ways to the same screen. Moving to a newer wezterm: copy the three crates again, make these changes in them, and run it.
