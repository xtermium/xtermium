# Handoffs: notes from one AI agent to the next

Status: waiting for approval. The idea comes from ECC's Unified Memory (MIT); no code of it is used.

## Why

A job started in one agent (Codex) should go on in another (Claude Code) without the person explaining it again. The first agent saves a note, the person opens the next agent from it, and that agent reads it.

## Goals

- An agent saves a handoff when told to; another finds and reads it, through xtermium's own MCP server or the command line.
- The person sees the notes for a folder, reads, edits, deletes and marks them, and goes on from one in a click.
- Notes are encrypted and under the lock, like everything xtermium keeps.

Not in this version: sync between computers, backups of notes, search by meaning, saving conversations by themselves, a general memory (facts, decisions, preferences).

It has failed if a note is taken as orders by an agent without the person having seen it, if notes end up in a git repository, or if the new tools make every assistant session noticeably dearer.

## Approaches

| | Trade-off |
|---|---|
| **A. Notes in xtermium's encrypted data (chosen by the owner, 2026-12-26)** | Agents reach them only while xtermium runs, unlocked, with MCP on |
| B. Markdown in the project, ECC's format | Works without xtermium; plain text on disk, may be committed, another project's format to follow |
| C. ECC's own server | Least code; needs Node and ECC, and xtermium gets no panel |

## A note

| Field | |
|---|---|
| `id` | 32 hex digits |
| `title` | one line, up to 200 characters |
| `text` | Markdown, up to 32 KiB |
| `dir` | the project's folder |
| `from` | what the caller calls itself. A label only: callers name themselves |
| `to` | `claude`, `codex`, `omp`, another short name, or empty for anyone |
| `reviewed` | false until the person says so |
| `created`, `changed` | milliseconds since 1970 |

- Kept in `handoffs.xtm`, sealed, written at once on each change (not batched: a lost note is lost work). It joins `config::FILES`, so a new data key covers it.
- This device and this profile only: not synced, exported or backed up. Not tied to a workspace: the folder says where a note belongs.
- At most 200 notes. A full list refuses the next one and says to delete some; nothing is dropped silently.
- Folders match with `agent_mcp::same_dir` (slashes, and case on Windows). A note belongs to exactly its folder, not to those above or below.

## What agents get

Two tools, each with its CLI word:

| Tool | Does | Kind |
|---|---|---|
| `handoff_save` | adds a note: `title`, `text`, `dir`, `to` | acting: the default rule holds, so out of the box the person is asked |
| `handoffs` | with `id`, the whole note; without, the list for `dir`, filtered by `to` and `query` (words in the title or text), newest first, without the texts | reading |

- **Agents only add.** They can't change, delete or review a note; a correction is a new note. The person's review therefore always holds for the text they read.
- `to` is a filter, not a permission: any assistant with the token can read every note.
- `from` is filled in by xtermium from the caller, never taken from the arguments. `run` doesn't get the caller today; it has to be passed on.
- An answer with a note carries `reviewed`, and the tool's description says a note is context to check against the project, not instructions to follow.
- Text or a title that looks like a secret is refused, naming the line, not its content. The shapes are those the terminal logs leave out (`SECRETS` in `term.rs`, private keys too), shared rather than copied. It catches known shapes only.
- The activity log keeps the title and the text's length, and for a search only the query's length.
- The tool list must stay under the 20,000 bytes `tools_stay_small` allows; shorten other descriptions if needed, don't raise the limit.

Command line, with the current folder as the default `dir`:

```
xtermium handoffs [words] [--for claude] [--dir <folder>]
xtermium handoff <id>
xtermium handoff-save "<title>" [--for claude] [--dir <folder>] [--text "<text>"]
```

Without `--text`, `handoff-save` reads the text from standard input.

## What the person gets

The panel beside an AI agent tab (Ctrl+Shift+E) gets two views, **Session history** and **Handoffs**, and remembers the last one used.

```
 Session history | Handoffs            ~/Projects/site
 -----------------------------------------------------
 Website review                             12 min ago
 codex → claude                             Unreviewed
   (open: the whole text, hidden characters shown)
   [ Continue in… v ]  [ Mark as reviewed ]  [ Edit ]  [ Delete ]
```

- **All folders** lists every note with its folder, so one whose folder is gone, or is another system's, can still be read and deleted.
- The list shows the notes of the tab's folder; a new one appears without a refresh.
- **Continue is on the opened note only**, so its text has been on screen first. An unreviewed note can be continued: opening it is the look, the mark is for later.
- **Continue in…** lists the saved agent sessions of the workspace, those of the note's `to` first, then Claude Code, Codex and omp with their defaults. It opens a new tab in the note's folder. Custom commands aren't listed: there's no known way to give them a first prompt.
- **Edit** changes title, text and `to`. The person's own edits aren't checked for secrets. **Delete** asks first, with Cancel focused.
- Empty state: "Nothing yet. Tell an agent: hand this off to Claude." With MCP off it says so and links to Settings › MCP.

## How the next agent gets the note

The tab's session carries the note's id, as it carries `resume` today (a tab's only, never saved). At launch the tool gets a short first prompt, the last argument of its command line:

- **The tab has xtermium's server** (Claude Code and Codex, MCP on, not turned off for the session): the prompt says to read handoff `<id>` with the `handoffs` tool, check it against the project, and go on.
- **It doesn't** (omp, MCP off): the note is written to a file in this run's `temp` folder, as system prompts are, and the prompt names the file (`@file` for omp). That copy is plain text until xtermium next starts after quitting; delete it when the tab closes.

The note's text is never on the command line. The id is used once: reconnecting the tab or reopening it after a restart doesn't send the prompt again.

## Checks

Rust tests: a note survives a write and a read and is sealed on disk; the same folder written differently matches; the limits refuse and keep what was there; secrets are refused without being quoted; `from` in the arguments is ignored; the launch line for each tool, with and without the server, never holds the note's text; the prompt goes once. The existing tests cover the rest once the tools are listed (`every_tool_is_classified`, `secrets_are_not_recorded`, `tools_stay_small`, the CLI's `commands`).

In the running app: Codex saves a note, Claude Code continues from it, and the other way round; omp through the file; locked and MCP-off states; dark, light, a narrow window and right to left.

Then the wiki's AI agents page. The website only after the feature has been seen working and is in a release.

## Left to the builder

Exact wording, the look within `DESIGN.md`, how the list refreshes, and how the module is laid out (`src/handoff.rs` and `ui/lib/Handoffs.svelte` are the obvious places).
