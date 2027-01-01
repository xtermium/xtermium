//! `xtermium <command>`: drive the running xtermium from scripts, with JSON output. Commands call
//! the automation tools (automation.rs) on the running app, so Settings > MCP must be on;
//! the port and token come from the (encrypted) settings, so nothing extra is stored.

use crate::shield::Secret;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const USAGE: &str = "\
Drive the running xtermium (turn on Settings > MCP first). Output is JSON.

  xtermium --profile <name> [command]    start that profile, or run a command on it; without it,
                                         the profile whose terminal this is, or the one set to open
  xtermium --version                     this program's version; it needs no running xtermium

Terminals
  xtermium sessions [--folder <folder>] [--query <text>]
                                         saved sessions, all or the ones that match
  xtermium tabs                          open tabs, with their ids
  xtermium open <session>                open a saved session (name or folder/name); prints the tab id
  xtermium open --shell [program] [--dir <folder>]
                                         open a local shell (the default one without a program),
                                         in a folder if given
  xtermium open --address <address>      connect without a saved session: user@host, rdp://host, sftp://host, s3://bucket, …
  xtermium open --url <address>          open a website tab at an http(s) address
                                         --window <name>, with any of them: the window it opens
                                         in, as tabs names them, or new for a new one
  xtermium close <tab>...                close tabs
  xtermium focus <tab>                   bring a tab to the front
  xtermium reconnect <tab>               connect a tab again; prints its new id
  xtermium run <tab> <command> [--until <regex>] [--wait <ms>] [--lines <n>] [--grep <regex>]
                                         type a command and press Enter; with --until, wait for its
                                         output to match; with --wait alone, for it to settle;
                                         --grep keeps only the output's lines that match;
                                         a command with options of its own goes after --,
                                         like: xtermium run 3 -- ls --all
  xtermium run --session <session> [--session <session>]... <command> [--timeout <ms>] [--lines <n>] [--grep <regex>]
                                         run it on saved SSH sessions without opening a tab, all at
                                         once: output, errors and exit code of each (no terminal,
                                         stopped after --timeout, 60000 ms by default)
  xtermium read <tab>... [--lines <n>] [--from <row>] [--grep <regex>]
                                         the last lines of tabs; --from: only what was printed
                                         since that row (the \"row\" of an earlier run or read)
  xtermium wait <tab> <regex> [--timeout <ms>] [--lines <n>]
                                         wait until the last lines match
  xtermium type <tab> <text>             type text (no Enter)
  xtermium key <tab> <keys>              press keys: ctrl+c, Enter, \"up up Enter\", alt+F4, meta
  xtermium detach <tab>                  move a terminal or RDP tab to a window of its own
  xtermium attach <tab>                  put it back in the main window

Remote desktops (RDP, VNC); x and y are desktop pixels
  xtermium screenshot <tab> [--out <file.png>] [--max-width <px>] [--region <x,y,w,h>]
                                         save a PNG (default screenshot-<tab>.png)
  xtermium click <tab> <x> <y> [--right|--middle] [--double]
                                         (terminals: x is the column, y the row)
  xtermium move <tab> <x> <y>            hover
  xtermium drag <tab> <x> <y> <to-x> <to-y>
  xtermium scroll <tab> <lines> [--at <x,y>]  positive up, negative down
  type and key work on remote desktops too.

Websites (their tabs; elements are given by a number from web-read, a CSS selector,
or --text and the name the element shows)
  xtermium web-read <tab> [--chars <n>]  the page: address, title, text and its numbered elements
  xtermium web-click <tab> <ref|selector> | --text <name>
                                         click an element; waits for a page it opens
  xtermium web-fill <tab> <ref|selector> <value> [--submit]
  xtermium web-fill <tab> --text <name> <value> [--submit]
                                         fill a field, pick an option or tick a box (true/false);
                                         --submit sends the form
  xtermium web-go <tab> <address|back|forward|reload>
  xtermium web-eval <tab> <script>       run a JavaScript function in the page, like
                                         \"() => document.title\"; prints what it returns
  screenshot works on website tabs too (Windows).

Files of an SSH tab's host (SFTP), or a file transfer tab's server (SFTP, S3, FTP)
  xtermium files <tab> [path] [--limit <n>]
                                         a folder's entries (the home folder without a path)
  xtermium upload <tab> <file> [remote]  copy a file there: to a path, a folder ending in /,
                                         or the home folder
  xtermium download <tab> <remote> [file|folder]
                                         copy a file here (default: this folder)
  xtermium file-read <tab> <remote> [--from-line <n>] [--lines <n>] [--grep <regex>]
                                         print a text file there, or a part of it (--lines -20: the last 20)
  xtermium file-write <tab> <remote> <text>
                                         write a text file there, over the one there is
  xtermium file-write <tab> <remote> --replace <old> <new>
                                         change the one place that says <old>
  xtermium mkdir <tab> <remote>          make a folder there
  xtermium rename <tab> <remote> <to>    move or rename something there
  xtermium delete <tab> <remote>         delete a file or an empty folder there

Containers of a Containers session (Docker; a session by name, folder/name or id)
  xtermium containers <session> [--grep <regex>] [--limit <n>]
                                         what runs in its place: the context and the containers
  xtermium container <session> <name> shell|logs
                                         open a terminal in a container, or its logs; prints the tab id
                                         (run, read, type and key work in it as in any terminal)
  xtermium container <session> <name> logs --lines <n> [--grep <regex>]
                                         print the last lines of its logs
  xtermium container <session> <name> exec <command> [--timeout <ms>]
                                         run a command in it: output, errors and exit code; a command with
                                         options of its own goes after --, like: exec -- ls --all
  xtermium container <session> <name> start|stop|restart
                                         stop and restart always ask the person at the screen first
                                         (a Kubernetes pod: --namespace <ns> --container <name>; it has no start or stop,
                                         and restart restarts the Deployment, StatefulSet or DaemonSet that owns it)

For the person at the screen
  xtermium edit-tab <tab> [--name <name>] [--color <#rrggbb>] [--window <name|new>]
                                         name, colour or move a tab
  xtermium panes <single|columns|rows|grid|tiles> <tab>...
                                         show tabs side by side
  xtermium note <text>                   say something in xtermium's window

Snippets
  xtermium snippets                      saved snippets

Handoffs: notes from one AI agent to the next, by project folder (default: this one)
  xtermium handoffs [words] [--for <agent>] [--dir <folder>]
                                         a folder's notes, those with these words
  xtermium handoff <id>                  read one
  xtermium handoff-save <title> [--for <agent>] [--dir <folder>] [--text <text>]
                                         save one; without --text it's read from standard input

Tunnels
  xtermium tunnels                       tunnels and whether they run
  xtermium tunnel start|stop <name>      start or stop a tunnel

Workspaces (each its own sessions and folders; the commands above use the one in use)
  xtermium workspaces                    the workspaces and the one in use (\"\" is the default)
  xtermium workspace <name>              switch to one; no name: the default
  xtermium clone-workspace <name>        copy its sessions and folders, as \"<name> (clone)\"
  xtermium sync-workspace <from> <to>    bring one's sessions and folders into another;
                                         nothing is removed
  xtermium move-to <workspace> <session|folder/>...
                                         move sessions, and folders (ending in /) with everything
                                         in them, to another workspace (\"\" is the default)
  xtermium layouts                       saved layouts: sessions opened together in panes
  xtermium layout <name>                 open one
  xtermium logins                        shared logins, and the hosts with a saved password (never
                                         the passwords themselves)

Restore points (full copies of xtermium's data on this computer; restore in Settings)
  xtermium restore-points                the ones kept, newest first
  xtermium restore-point                 keep one of everything now";

fn asks_help(args: &[String]) -> bool {
    args.first().is_some_and(|a| ["help", "--help", "-h"].contains(&a.as_str()))
}

fn asks_version(args: &[String]) -> bool {
    args.first().is_some_and(|a| ["version", "--version", "-V"].contains(&a.as_str()))
}

/// What is said of a command that can't be run. Not the whole help: it would push what is wrong off the
/// screen.
fn wrong(msg: &str) -> String {
    format!("{msg}\n\nxtermium help lists the commands and their options.")
}

/// Runs a command-line invocation; None when the arguments aren't one (the app starts as usual).
pub fn run(args: &[String]) -> Option<i32> {
    if asks_version(args) {
        attach_console();
        println!("{}", crate::support::version_line());
        return Some(0);
    }
    let parsed = parse(args)?;
    attach_console();
    let (tool, mut arguments) = match parsed {
        Ok(call) => call,
        Err(msg) => {
            let help = asks_help(args);
            if help { println!("{USAGE}") } else { eprintln!("{}", wrong(&msg)) }
            return Some(if help { 0 } else { 2 });
        }
    };
    if tool == "handoff_save" && arguments.get("text").is_none() {
        use std::io::{IsTerminal, Read};
        let mut text = String::new();
        let read = !std::io::stdin().is_terminal() && std::io::stdin().read_to_string(&mut text).is_ok();
        if !read || text.trim().is_empty() {
            eprintln!("give --text, or pipe the text in (UTF-8)");
            return Some(2);
        }
        arguments["text"] = json!(text);
    }
    match call((tool, arguments)) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            Some(exit_code(&v))
        }
        Err(e) => {
            println!("{}", json!({ "error": e }));
            Some(1)
        }
    }
}

/// 1 when one of a call over several tabs or sessions failed (an `error` among its `results`), so
/// a script doesn't carry on as if all of them had run.
fn exit_code(answer: &Value) -> i32 {
    i32::from(answer["results"].as_array().is_some_and(|all| all.iter().any(|r| r.get("error").is_some())))
}

type Call = (&'static str, Value);

const COMMANDS: &[&str] = &[
    "handoffs", "handoff", "handoff-save",
    "containers", "container", "sessions", "tabs", "tunnels", "open", "close", "run", "read", "wait", "type", "key", "screenshot", "click", "move",
    "drag", "scroll", "tunnel", "workspaces", "workspace", "clone-workspace", "sync-workspace", "layouts", "layout", "logins", "detach", "attach", "move-to", "restore-points", "restore-point", "web-read", "web-click", "web-fill", "web-go", "web-eval", "focus", "reconnect", "files", "upload", "download", "file-read", "file-write", "mkdir", "rename", "delete", "edit-tab", "panes", "note", "snippets", "help", "--help", "-h",
    "version", "--version", "-V",
];
/// The options each command has; any other is refused, never dropped: it may be meant for the host.
fn options(cmd: &str) -> &'static [&'static str] {
    match cmd {
        "sessions" => &["--folder", "--query"],
        "handoffs" => &["--dir", "--for"],
        "handoff-save" => &["--dir", "--for", "--text"],
        "files" => &["--limit"],
        "containers" => &["--grep", "--limit"],
        "container" => &["--container", "--namespace", "--lines", "--grep", "--timeout"],
        "file-read" => &["--from-line", "--lines", "--grep"],
        "file-write" => &["--replace"],
        "open" => &["--shell", "--dir", "--address", "--url", "--window"],
        "run" => &["--until", "--wait", "--lines", "--grep", "--session", "--timeout"],
        "read" => &["--lines", "--from", "--grep"],
        "wait" => &["--timeout", "--lines"],
        "screenshot" => &["--out", "--max-width", "--region"],
        "click" => &["--right", "--middle", "--double"],
        "scroll" => &["--at"],
        "web-read" => &["--chars"],
        "web-click" => &["--text"],
        "web-fill" => &["--text", "--submit"],
        "edit-tab" => &["--name", "--color", "--window"],
        _ => &[],
    }
}
/// Flags that take a value; every other `--flag` is on or off.
const VALUED: &[&str] = &["--session", "--wait", "--lines", "--until", "--timeout", "--out", "--max-width", "--region", "--at", "--address", "--url", "--dir", "--chars", "--text", "--grep", "--from", "--limit", "--folder", "--query", "--window", "--name", "--color", "--for", "--container", "--namespace", "--from-line", "--replace"];

fn parse(args: &[String]) -> Option<Result<Call, String>> {
    let cmd = args.first()?.as_str();
    // Anything else (no arguments, a file the OS passed) starts the app.
    if !COMMANDS.contains(&cmd) {
        return None;
    }
    // Flags and their values, and the plain words left.
    let mut flags: Vec<(&str, Option<&str>)> = vec![];
    let mut plain: Vec<&str> = vec![];
    let mut rest = args[1..].iter().map(String::as_str);
    // How many words come before the command's own: with `run --session` there is no tab word.
    let before = match cmd {
        "container" => 4,
        "run" if args.iter().any(|a| a == "--session") => 1,
        _ => 2,
    };
    while let Some(a) = rest.next() {
        if a == "--" && plain.len() < before {
            // Before the words, or right after the tab. Further on it's the command's (`git checkout -- a`).
            plain.extend(rest.by_ref());
        } else if a.starts_with("--") && a.len() > 2 {
            if !options(cmd).contains(&a) {
                return Some(Err(format!(
                    "{a} isn't an option of xtermium {cmd}. If it belongs to what you send, put -- before it all, like: xtermium run 3 -- ls --all"
                )));
            }
            flags.push((a, if VALUED.contains(&a) { rest.next() } else { None }));
        } else {
            plain.push(a);
        }
    }
    let has = |name: &str| flags.iter().any(|(f, _)| *f == name);
    let value = |name: &str| -> Result<Option<&str>, String> {
        match flags.iter().find(|(f, _)| *f == name) {
            None => Ok(None),
            Some((_, Some(v))) => Ok(Some(v)),
            Some(_) => Err(format!("{name} needs a value")),
        }
    };
    let number = |name: &str| -> Result<Option<i64>, String> {
        value(name)?.map(|v| v.parse().map_err(|_| format!("{name} needs a number"))).transpose()
    };
    // "x,y" or "x,y,w,h".
    let numbers = |name: &str, n: usize| -> Result<Option<Vec<i64>>, String> {
        let Some(v) = value(name)? else { return Ok(None) };
        let parts: Result<Vec<i64>, _> = v.split(',').map(|p| p.trim().parse()).collect();
        match parts {
            Ok(p) if p.len() == n => Ok(Some(p)),
            _ => Err(format!("{name} takes {n} numbers separated by commas")),
        }
    };
    // One tab's id, or the ids of several (`close 3 5`, `read 3 5`): `tab` for one, `tabs` for more.
    let tabs = || -> Result<(&str, Value), String> {
        let ids = plain.iter().map(|t| t.parse::<u32>().map_err(|_| "give tab ids (see `xtermium tabs`)".to_string())).collect::<Result<Vec<_>, _>>()?;
        match ids.as_slice() {
            [] => Err("give a tab id (see `xtermium tabs`)".into()),
            [one] => Ok(("tab", json!(one))),
            _ => Ok(("tabs", json!(ids))),
        }
    };
    let tab =
        || plain.first().and_then(|t| t.parse::<u32>().ok()).ok_or("give a tab id (see `xtermium tabs`)".to_string());
    // The n-th word (after the tab) as a number.
    let int = |i: usize, what: &str| -> Result<i64, String> {
        plain.get(i).and_then(|v| v.parse().ok()).ok_or(format!("give {what}"))
    };
    let words = |from: usize, what: &str| plain.get(from..).map(|w| w.join(" ")).filter(|w| !w.is_empty()).ok_or(format!("give {what}"));
    Some((|| -> Result<Call, String> {
        Ok(match cmd {
            "sessions" => {
                let mut a = json!({});
                if let Some(f) = value("--folder")? {
                    a["folder"] = json!(f);
                }
                if let Some(q) = value("--query")? {
                    a["query"] = json!(q);
                }
                ("sessions", a)
            }
            "snippets" => ("snippets", json!({})),
            "containers" => {
                let mut a = json!({ "session": words(0, "a Containers session's name")? });
                if let Some(g) = value("--grep")? {
                    a["grep"] = json!(g);
                }
                if let Some(n) = number("--limit")? {
                    a["limit"] = json!(n);
                }
                ("containers", a)
            }
            // The session and the name are one word each: quote one that has spaces.
            "container" => {
                let [session, name, action, ref command @ ..] = plain[..] else { return Err("give a session, a container's name and shell, logs, exec, start, stop or restart (quote a name that has spaces)".into()) };
                let mut a = json!({ "session": session, "name": name, "action": action });
                if action == "exec" {
                    if command.is_empty() {
                        return Err("give the command to run".into());
                    }
                    a["command"] = json!(command.join(" "));
                } else if !command.is_empty() {
                    return Err(format!("{action} takes no more words (quote a name that has spaces)"));
                }
                if !matches!(action, "exec" | "logs") && ["--lines", "--grep", "--timeout"].iter().any(|f| has(f)) {
                    return Err(format!("--lines, --grep and --timeout go with exec and logs, not {action}"));
                }
                if action == "logs" && has("--timeout") && !has("--lines") {
                    return Err("--timeout goes with --lines".into());
                }
                for (flag, key) in [("--lines", "lines"), ("--timeout", "timeout_ms")] {
                    if let Some(v) = number(flag)? {
                        a[key] = json!(v);
                    }
                }
                if let Some(g) = value("--grep")? {
                    a["grep"] = json!(g);
                }
                for (flag, key) in [("--container", "container"), ("--namespace", "namespace")] {
                    if let Some(v) = value(flag)? {
                        a[key] = json!(v);
                    }
                }
                ("container", a)
            }
            "handoff" => ("handoffs", json!({ "id": words(0, "a handoff's id (see `xtermium handoffs`)")? })),
            "handoffs" | "handoff-save" => {
                let dir = value("--dir")?.unwrap_or(".");
                let dir = std::path::absolute(dir).map_err(|e| format!("{dir}: {e}"))?;
                let to = value("--for")?.unwrap_or_default();
                if cmd == "handoffs" {
                    ("handoffs", json!({ "dir": dir, "to": to, "query": plain.join(" ") }))
                } else {
                    let mut a = json!({ "title": words(0, "a title")?, "dir": dir, "to": to });
                    if let Some(t) = value("--text")? {
                        a["text"] = json!(t);
                    }
                    ("handoff_save", a)
                }
            }
            "focus" => ("focus", json!({ "tab": tab()? })),
            "reconnect" => ("reconnect", json!({ "tab": tab()? })),
            "files" => {
                let mut a = json!({ "tab": tab()?, "path": plain.get(1..).map(|w| w.join(" ")).unwrap_or_default() });
                if let Some(n) = number("--limit")? {
                    a["limit"] = json!(n);
                }
                ("files", a)
            }
            // The app reads and writes the files: give it full paths.
            "upload" => {
                let file = plain.get(1).ok_or("give a file to upload")?;
                let local = std::path::absolute(file).map_err(|e| format!("{file}: {e}"))?;
                ("upload", json!({ "tab": tab()?, "local": local, "remote": plain.get(2).copied().unwrap_or_default() }))
            }
            "download" => {
                let remote = plain.get(1).ok_or("give the file's path on the host")?;
                let to = plain.get(2).copied().unwrap_or(".");
                let local = std::path::absolute(to).map_err(|e| format!("{to}: {e}"))?;
                ("download", json!({ "tab": tab()?, "remote": remote, "local": local }))
            }
            "tabs" => ("tabs", json!({})),
            "tunnels" => ("tunnels", json!({})),
            "workspaces" => ("workspaces", json!({})),
            "logins" => ("logins", json!({})),
            "layouts" => ("layouts", json!({})),
            "layout" => ("layout_open", json!({ "name": words(0, "a layout name")? })),
            "workspace" => ("workspace_switch", json!({ "name": plain.join(" ") })),
            "clone-workspace" => ("workspace_clone", json!({ "name": plain.join(" ") })),
            "sync-workspace" => {
                let [from, to] = plain.as_slice() else { return Err("give two workspaces (\"\" for the default)".into()) };
                ("workspace_sync", json!({ "from": from, "to": to }))
            }
            "move-to" => {
                let to = plain.first().ok_or("give a workspace (\"\" for the default)")?;
                let (folders, sessions): (Vec<&str>, Vec<&str>) = plain[1..].iter().partition(|w| w.ends_with('/'));
                if folders.is_empty() && sessions.is_empty() {
                    return Err("give sessions, or folders ending in /".into());
                }
                ("move_to_workspace", json!({ "to": to, "sessions": sessions, "folders": folders }))
            }
            "restore-points" => ("restore_points", json!({})),
            "restore-point" => ("restore_point_take", json!({})),
            "detach" => ("detach", json!({ "tab": tab()? })),
            "attach" => ("attach", json!({ "tab": tab()? })),
            "open" if has("--shell") => match value("--dir")? {
                Some(dir) => ("open", json!({ "shell": plain.join(" "), "dir": std::path::absolute(dir).map_err(|e| format!("{dir}: {e}"))? })),
                None => ("open", json!({ "shell": plain.join(" ") })),
            },
            "open" if has("--address") => ("open", json!({ "address": value("--address")? })),
            "open" if has("--url") => ("open", json!({ "url": value("--url")? })),
            "open" => ("open", json!({ "session": words(0, "a session name")? })),
            "close" => {
                let (key, ids) = tabs()?;
                ("close", json!({ key: ids }))
            }
            // Saved SSH sessions, or a tab: one --session answers flat, several in `results`.
            "run" if has("--session") && (has("--until") || has("--wait")) => Err("--until and --wait are for a tab; with --session use --timeout".to_string())?,
            "run" if has("--timeout") && !has("--session") => Err("--timeout goes with --session; with a tab use --wait".to_string())?,
            "run" if has("--session") => {
                let sessions: Vec<&str> = flags.iter().filter(|(f, _)| *f == "--session").filter_map(|(_, v)| *v).collect();
                if sessions.len() != flags.iter().filter(|(f, _)| *f == "--session").count() {
                    return Err("--session needs a value".into());
                }
                let mut a = json!({ "command": words(0, "a command to run")? });
                match sessions.as_slice() {
                    [one] => a["session"] = json!(one),
                    _ => a["sessions"] = json!(sessions),
                }
                if let Some(ms) = number("--timeout")? {
                    a["timeout_ms"] = json!(ms);
                }
                if let Some(n) = number("--lines")? {
                    a["lines"] = json!(n);
                }
                if let Some(g) = value("--grep")? {
                    a["grep"] = json!(g);
                }
                ("run", a)
            }
            "run" => {
                let mut a = json!({ "tab": tab()?, "command": words(1, "a command to run")? });
                if let Some(u) = value("--until")? {
                    a["until"] = json!(u);
                }
                if let Some(ms) = number("--wait")? {
                    a["wait_ms"] = json!(ms);
                }
                if let Some(n) = number("--lines")? {
                    a["lines"] = json!(n);
                }
                if let Some(g) = value("--grep")? {
                    a["grep"] = json!(g);
                }
                ("run", a)
            }
            "read" => {
                let (key, ids) = tabs()?;
                let mut a = json!({ key: ids, "lines": number("--lines")?.unwrap_or(50) });
                if let Some(row) = number("--from")? {
                    a["from"] = json!(row);
                }
                if let Some(g) = value("--grep")? {
                    a["grep"] = json!(g);
                }
                ("read", a)
            }
            "wait" => {
                let mut a = json!({ "tab": tab()?, "pattern": words(1, "a pattern to wait for")? });
                if let Some(ms) = number("--timeout")? {
                    a["timeout_ms"] = json!(ms);
                }
                if let Some(n) = number("--lines")? {
                    a["lines"] = json!(n);
                }
                ("wait_for", a)
            }
            "type" => ("type", json!({ "tab": tab()?, "text": words(1, "text to type")? })),
            "key" => ("key", json!({ "tab": tab()?, "keys": words(1, "keys, like ctrl+c or Enter")? })),
            "screenshot" => {
                let id = tab()?;
                let out = value("--out")?.map_or_else(|| format!("screenshot-{id}.png"), String::from);
                // The app writes the file: give it a full path.
                let path = std::path::absolute(&out).map_err(|e| format!("{out}: {e}"))?;
                let mut a = json!({ "tab": id, "save": path });
                if let Some(w) = number("--max-width")? {
                    a["max_width"] = json!(w);
                }
                if let Some(r) = numbers("--region", 4)? {
                    a["region"] = json!({ "x": r[0], "y": r[1], "width": r[2], "height": r[3] });
                }
                ("screenshot", a)
            }
            "click" => {
                let button = if has("--right") { "right" } else if has("--middle") { "middle" } else { "left" };
                let a = json!({ "tab": tab()?, "x": int(1, "x and y")?, "y": int(2, "x and y")?, "button": button, "double": has("--double") });
                ("click", a)
            }
            "move" => ("move", json!({ "tab": tab()?, "x": int(1, "x and y")?, "y": int(2, "x and y")? })),
            "drag" => {
                let n = |i| int(i, "x, y, to-x and to-y");
                ("drag", json!({ "tab": tab()?, "x": n(1)?, "y": n(2)?, "to_x": n(3)?, "to_y": n(4)? }))
            }
            "scroll" => {
                let mut a = json!({ "tab": tab()?, "lines": int(1, "how many lines (negative: down)")? });
                if let Some(p) = numbers("--at", 2)? {
                    (a["x"], a["y"]) = (json!(p[0]), json!(p[1]));
                }
                ("scroll", a)
            }
            "web-read" => ("web_read", json!({ "tab": tab()?, "chars": number("--chars")?.unwrap_or(8000) })),
            "web-click" | "web-fill" => {
                let mut a = json!({ "tab": tab()? });
                // The element: --text, else the word after the tab (a number is web-read's).
                let from = match value("--text")? {
                    Some(t) => {
                        a["text"] = json!(t);
                        1
                    }
                    None => {
                        let target = plain.get(1).ok_or("give the element: its number from web-read, a CSS selector, or --text <name>")?;
                        match target.parse::<u64>() {
                            Ok(n) => a["ref"] = json!(n),
                            Err(_) => a["selector"] = json!(target),
                        }
                        2
                    }
                };
                if cmd == "web-click" {
                    ("web_click", a)
                } else {
                    a["value"] = json!(plain.get(from..).map(|w| w.join(" ")).unwrap_or_default());
                    a["submit"] = json!(has("--submit"));
                    ("web_fill", a)
                }
            }
            "file-read" => {
                let mut a = json!({ "tab": tab()?, "remote": words(1, "the file's path")? });
                for (flag, key) in [("--from-line", "from_line"), ("--lines", "lines")] {
                    if let Some(n) = number(flag)? {
                        a[key] = json!(n);
                    }
                }
                if let Some(g) = value("--grep")? {
                    a["grep"] = json!(g);
                }
                // Without a part asked for, the whole file, however long.
                if a.as_object().is_some_and(|o| o.len() == 2) {
                    a["whole"] = json!(true);
                }
                ("file_read", a)
            }
            "file-write" => {
                let remote = plain.get(1).ok_or("give the file's path")?;
                let words = plain.get(2..).map(|w| w.join(" ")).unwrap_or_default();
                match value("--replace")? {
                    Some(old) => ("file_write", json!({ "tab": tab()?, "remote": remote, "replace": { "old": old, "new": words } })),
                    None => ("file_write", json!({ "tab": tab()?, "remote": remote, "text": words })),
                }
            }
            "mkdir" => ("file_manage", json!({ "tab": tab()?, "do": "folder", "remote": words(1, "the folder's path")? })),
            "delete" => ("file_manage", json!({ "tab": tab()?, "do": "delete", "remote": words(1, "a path")? })),
            "rename" => {
                let (from, to) = (plain.get(1).ok_or("give the path, then the new one")?, plain.get(2).ok_or("give the new path too")?);
                ("file_manage", json!({ "tab": tab()?, "do": "move", "remote": from, "to": to }))
            }
            "edit-tab" => {
                let mut a = json!({ "tab": tab()? });
                for (flag, key) in [("--name", "name"), ("--color", "color")] {
                    if let Some(v) = value(flag)? {
                        a[key] = json!(v);
                    }
                }
                ("tab_edit", a)
            }
            "panes" => {
                let arrangement = plain.first().ok_or("give an arrangement: single, columns, rows, grid or tiles")?;
                let tabs = plain[1..].iter().map(|t| t.parse::<u32>().map_err(|_| format!("{t} isn't a tab's id"))).collect::<Result<Vec<_>, _>>()?;
                ("panes", json!({ "arrangement": arrangement, "tabs": tabs }))
            }
            "note" => ("note", json!({ "text": words(0, "what to say")? })),
            "web-go" => ("web_go", json!({ "tab": tab()?, "to": words(1, "an address, back, forward or reload")? })),
            "web-eval" => ("web_eval", json!({ "tab": tab()?, "script": words(1, "a script, like \"() => document.title\"")? })),
            "tunnel" => match (plain.first().copied(), plain.get(1)) {
                (Some("start"), Some(name)) => ("tunnel_start", json!({ "name": name })),
                (Some("stop"), Some(name)) => ("tunnel_stop", json!({ "name": name })),
                _ => return Err("use: xtermium tunnel start|stop <name>".into()),
            },
            _ => return Err("xtermium command line".into()), // help
        })
        .and_then(|(tool, mut args): Call| {
            if ["open", "tab_edit"].contains(&tool)
                && let Some(w) = value("--window")?
            {
                args["window"] = json!(w);
            }
            Ok((tool, args))
        })
    })())
}

/// Calls a tool over the automation server.
fn call((tool, arguments): Call) -> Result<Value, String> {
    let (port, token) = server()?;
    if token.is_empty() {
        return Err("Automation is off: turn it on in xtermium, Settings > MCP.".into());
    }
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments, "structured": true } }).to_string();
    let mut sock = connect(&crate::config::dir(), port, Duration::from_secs(5))?;
    // A tool may wait ten minutes for output, after up to two for the person's yes (agent_guard.rs).
    sock.set_read_timeout(Some(Duration::from_secs(780))).ok();
    let req = zeroize::Zeroizing::new(format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMcp-Session-Id: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        token.open()?.as_str(),
        crate::automation::session_id(crate::automation::COMMAND_LINE),
        body.len()
    ));
    sock.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&raw);
    let (_, body) = text.split_once("\r\n\r\n").ok_or("bad answer from xtermium")?;
    let v: Value = serde_json::from_str(body).map_err(|_| format!("bad answer from xtermium: {body}"))?;
    if let Some(e) = v.get("error") {
        return Err(e.get("message").or(Some(e)).and_then(Value::as_str).unwrap_or("error").to_string());
    }
    let result = &v["result"];
    if result["isError"] == true {
        return Err(result["content"][0]["text"].as_str().unwrap_or("error").to_string());
    }
    Ok(result["structuredContent"].clone())
}

/// A connection to the automation server of the xtermium on `dir`, for the token to be sent over.
/// Any user of the computer can take a port, so the running app is first asked over its own channel,
/// whose secret is in the data folder, whether `port` is its own. One from before it could say is
/// taken at its word. One that is still starting is given `patience`.
fn connect(dir: &std::path::Path, port: u16, patience: Duration) -> Result<TcpStream, String> {
    let until = Instant::now() + patience;
    loop {
        if !crate::instance::running(dir) {
            return Err("xtermium isn't running.".into());
        }
        let why = match crate::instance::listening(dir) {
            Ok(Some(p)) if p != port => format!("xtermium isn't listening on port {port}: see Settings > MCP."),
            Ok(_) => break,
            Err(_) => "xtermium is still starting: try again in a moment.".into(),
        };
        if Instant::now() >= until {
            return Err(why);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("xtermium isn't running (or not on port {port}): {e}"))
}

/// The automation server's port, and its token ("" while automation is off).
fn server() -> Result<(u16, Secret), String> {
    match crate::config::init_key() {
        crate::config::KeyState::Ready => {
            let s = crate::Settings::load();
            Ok((s.automation_port, if s.automation { s.automation_token } else { Secret::default() }))
        }
        // No keychain has the key: the running xtermium, once unlocked, says it.
        state => crate::instance::automation(&crate::config::dir()).ok_or_else(|| match state {
            _ if !crate::instance::running(&crate::config::dir()) => "xtermium isn't running.".into(),
            crate::config::KeyState::Sealed => crate::seal::CLOSED.into(),
            _ => "xtermium's data is locked: unlock it in the app first.".into(),
        }),
    }
}

/// Tells whoever started xtermium why it doesn't start: on the console, or for a shortcut on Windows
/// in a box.
/// ponytail: macOS and Linux only write it; a box there needs the interface running.
pub fn refuse(why: &str, args: &[String]) {
    attach_console();
    eprintln!("{why}");
    #[cfg(windows)]
    if !args.iter().any(|a| COMMANDS.contains(&a.as_str())) && !has_console() {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_SETFOREGROUND, MessageBoxW};
        use windows::core::{HSTRING, w};
        // SAFETY: both texts live through the call.
        unsafe { MessageBoxW(None, &HSTRING::from(why), w!("xtermium"), MB_ICONERROR | MB_SETFOREGROUND) };
    }
    #[cfg(not(windows))]
    let _ = args;
}

/// Whether what is written to stderr goes anywhere.
#[cfg(windows)]
fn has_console() -> bool {
    use std::os::windows::io::AsRawHandle;
    !std::io::stderr().as_raw_handle().is_null()
}

/// The app is a GUI program on Windows: without this, output started from a console goes nowhere.
#[cfg(windows)]
fn attach_console() {
    unsafe extern "system" {
        fn AttachConsole(pid: u32) -> i32;
        fn GetStdHandle(which: u32) -> isize;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    // Piped or redirected output already has a handle; only a console needs attaching.
    unsafe {
        if matches!(GetStdHandle(STD_OUTPUT_HANDLE), 0 | -1) {
            AttachConsole(u32::MAX); // the parent's console
        }
    }
}

#[cfg(not(windows))]
fn attach_console() {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The token goes only to a running xtermium that listens on that port itself.
    #[test]
    fn the_token_is_for_our_own_server() {
        let dir = std::env::temp_dir().join(format!("xtermium-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        let refused = |why: &str| {
            assert!(connect(&dir, port, Duration::ZERO).is_err(), "{why}");
            assert!(server.accept().is_err(), "nothing is sent: {why}");
        };
        let soon = Duration::from_secs(5);
        refused("no app runs: whoever has the port is a stranger");
        let _app = crate::instance::claim_in(&dir, None).expect("the first start runs");
        refused("it is still starting and can't be asked yet");

        // A version that can't say closes without an answer.
        let old = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(dir.join("instance.port"), format!("{}\nsecret", old.local_addr().unwrap().port())).unwrap();
        let answers = std::thread::spawn(move || old.accept().unwrap().0.read_to_end(&mut Vec::new()).unwrap());
        assert!(connect(&dir, port, soon).is_ok(), "an older one is taken at its word");
        answers.join().unwrap();
        std::fs::remove_file(dir.join("instance.port")).unwrap();

        // Started meanwhile, first its own channel, then the server: the command waits for both.
        let (listens, d) = (std::sync::Arc::new(std::sync::atomic::AtomicU16::new(0)), dir.clone());
        let l = listens.clone();
        let start = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let l2 = l.clone();
            crate::instance::serve(&d, || None, move || l2.load(std::sync::atomic::Ordering::Relaxed), |_| {});
            std::thread::sleep(Duration::from_millis(200));
            l.store(port, std::sync::atomic::Ordering::Relaxed);
        });
        assert!(connect(&dir, port, soon).is_ok());
        start.join().unwrap();
        while server.accept().is_ok() {}
        listens.store(port ^ 1, std::sync::atomic::Ordering::Relaxed);
        refused("it listens elsewhere");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A call over several sessions of which one failed isn't a success to a script.
    #[test]
    fn a_failure_among_several_is_exit_1() {
        use serde_json::json;
        assert_eq!(super::exit_code(&json!({ "results": [{ "exit": 0 }, { "error": "couldn't connect" }] })), 1);
        assert_eq!(super::exit_code(&json!({ "results": [{ "exit": 3 }] })), 0);
        assert_eq!(super::exit_code(&json!({ "tabs": [] })), 0);
    }

    fn p(a: &str) -> Option<Result<Call, String>> {
        let call = parse(&a.split(' ').filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>());
        // What the command line sends, the tool takes.
        if let Some(Ok((tool, args))) = &call {
            assert_eq!(crate::automation::known_args(tool, args), Ok(()), "{a}");
        }
        call
    }

    #[test]
    fn commands() {
        assert!(p("").is_none() && p("--something-else").is_none(), "not CLI: the app starts");
        assert_eq!(p("tabs").unwrap().unwrap(), ("tabs", json!({})));
        assert_eq!(p("open Prod/db1").unwrap().unwrap(), ("open", json!({ "session": "Prod/db1" })));
        assert_eq!(
            p("run 3 ls -la --wait 2000").unwrap().unwrap(),
            ("run", json!({ "tab": 3, "command": "ls -la", "wait_ms": 2000 }))
        );
        assert_eq!(p("read 3 --lines 10").unwrap().unwrap(), ("read", json!({ "tab": 3, "lines": 10 })));
        assert_eq!(p("read 3 --from 40 --grep ^err").unwrap().unwrap(), ("read", json!({ "tab": 3, "lines": 50, "from": 40, "grep": "^err" })));
        assert_eq!(p("run --session Prod/db1 uptime").unwrap().unwrap(), ("run", json!({ "session": "Prod/db1", "command": "uptime" })));
        assert_eq!(
            p("run --session a --session b df -h --timeout 5000 --lines 9 --grep ^/").unwrap().unwrap(),
            ("run", json!({ "sessions": ["a", "b"], "command": "df -h", "timeout_ms": 5000, "lines": 9, "grep": "^/" }))
        );
        assert!(p("run --session a").unwrap().is_err() && p("run --session").unwrap().is_err() && p("run 3 ls --timeout 5").unwrap().is_err() && p("run --session a ls --wait 5").unwrap().is_err());
        assert_eq!(p("run --session a rm -- -rf").unwrap().unwrap().1["command"], "rm -- -rf");
        assert_eq!(p("run --session a -- ls --all").unwrap().unwrap().1["command"], "ls --all");
        assert!(p("container web api stop --lines 5").unwrap().is_err());
        assert_eq!(p("close 3").unwrap().unwrap(), ("close", json!({ "tab": 3 })));
        assert_eq!(p("close 3 5 7").unwrap().unwrap(), ("close", json!({ "tabs": [3, 5, 7] })));
        assert_eq!(p("read 3 5 --lines 4").unwrap().unwrap(), ("read", json!({ "tabs": [3, 5], "lines": 4 })));
        assert!(p("close").unwrap().is_err() && p("close 3 x").unwrap().is_err() && p("read").unwrap().is_err());
        assert!(USAGE.contains("xtermium run --session") && USAGE.contains("xtermium close <tab>..."));
        assert_eq!(p("sessions --folder Prod --query db").unwrap().unwrap(), ("sessions", json!({ "folder": "Prod", "query": "db" })));
        assert_eq!(p("files 3 /var/log --limit 20").unwrap().unwrap(), ("files", json!({ "tab": 3, "path": "/var/log", "limit": 20 })));
        assert_eq!(p("files 3").unwrap().unwrap(), ("files", json!({ "tab": 3, "path": "" })));
        let (tool, a) = p("upload 3 notes.txt /tmp/").unwrap().unwrap();
        assert_eq!((tool, &a["remote"]), ("upload", &json!("/tmp/")));
        assert!(std::path::Path::new(a["local"].as_str().unwrap()).is_absolute());
        assert!(p("download 3").unwrap().is_err());
        assert_eq!(p("reconnect 3").unwrap().unwrap(), ("reconnect", json!({ "tab": 3 })));
        let here = std::env::current_dir().unwrap();
        assert_eq!(p("handoffs css grid --for claude").unwrap().unwrap(), ("handoffs", json!({ "dir": here, "to": "claude", "query": "css grid" })));
        assert_eq!(p("handoffs --dir sub").unwrap().unwrap(), ("handoffs", json!({ "dir": here.join("sub"), "to": "", "query": "" })));
        assert_eq!(p("handoff abc").unwrap().unwrap(), ("handoffs", json!({ "id": "abc" })));
        assert!(p("handoff").unwrap().is_err() && p("handoff-save --text x").unwrap().is_err());
        assert_eq!(p("handoff-save Site review --for claude --text x").unwrap().unwrap(), ("handoff_save", json!({ "title": "Site review", "dir": here, "to": "claude", "text": "x" })));
        assert_eq!(p("handoff-save Review").unwrap().unwrap().1.get("text"), None, "`run` reads it from standard input");
        assert_eq!(p("containers Prod/web --grep ^api --limit 5").unwrap().unwrap(), ("containers", json!({ "session": "Prod/web", "grep": "^api", "limit": 5 })));
        assert_eq!(p("containers Lab web").unwrap().unwrap(), ("containers", json!({ "session": "Lab web" })));
        assert!(p("containers").unwrap().is_err());
        assert_eq!(p("file-read 3 /a b").unwrap().unwrap(), ("file_read", json!({ "tab": 3, "remote": "/a b", "whole": true })));
        assert_eq!(p("file-read 3 /a --lines -20").unwrap().unwrap(), ("file_read", json!({ "tab": 3, "remote": "/a", "lines": -20 })));
        assert_eq!(p("file-write 3 /a --replace old new words").unwrap().unwrap(), ("file_write", json!({ "tab": 3, "remote": "/a", "replace": { "old": "old", "new": "new words" } })));
        assert_eq!(p("container web api exec -- ls --all").unwrap().unwrap(), ("container", json!({ "session": "web", "name": "api", "action": "exec", "command": "ls --all" })));
        assert_eq!(p("container web api logs --lines 9 --grep err").unwrap().unwrap(), ("container", json!({ "session": "web", "name": "api", "action": "logs", "lines": 9, "grep": "err" })));
        assert!(p("container web api exec").unwrap().is_err());
        assert_eq!(p("container web api stop").unwrap().unwrap(), ("container", json!({ "session": "web", "name": "api", "action": "stop" })));
        assert_eq!(
            p("container web web-1 shell --namespace shop --container sidecar").unwrap().unwrap(),
            ("container", json!({ "session": "web", "name": "web-1", "action": "shell", "container": "sidecar", "namespace": "shop" }))
        );
        assert!(p("container web api").unwrap().is_err() && p("container web").unwrap().is_err() && p("container web api stop now").unwrap().is_err());
        assert!(USAGE.contains("xtermium containers <session>") && USAGE.contains("xtermium container <session> <name> start|stop|restart"));
        assert_eq!(p("tunnel stop db").unwrap().unwrap(), ("tunnel_stop", json!({ "name": "db" })));
        assert!(p("run x ls").unwrap().is_err());
        assert!(p("run 3 --wait nope").unwrap().is_err());
        assert_eq!(
            p("run 3 make test --until PASS|FAIL").unwrap().unwrap(),
            ("run", json!({ "tab": 3, "command": "make test", "until": "PASS|FAIL" }))
        );
        assert_eq!(p("open db1 --window new").unwrap().unwrap(), ("open", json!({ "session": "db1", "window": "new" })));
        assert_eq!(p("rename 3 /tmp/a /tmp/b").unwrap().unwrap(), ("file_manage", json!({ "tab": 3, "do": "move", "remote": "/tmp/a", "to": "/tmp/b" })));
        assert_eq!(p("edit-tab 3 --name build --window new").unwrap().unwrap(), ("tab_edit", json!({ "tab": 3, "name": "build", "window": "new" })));
        assert_eq!(p("panes columns 3 5").unwrap().unwrap(), ("panes", json!({ "arrangement": "columns", "tabs": [3, 5] })));
        assert!(p("panes columns x").unwrap().is_err());
        assert_eq!(p("open --shell").unwrap().unwrap(), ("open", json!({ "shell": "" })));
        assert_eq!(p("open --shell pwsh -NoLogo").unwrap().unwrap(), ("open", json!({ "shell": "pwsh -NoLogo" })));
        assert_eq!(p("open --address root@192.0.2.15").unwrap().unwrap(), ("open", json!({ "address": "root@192.0.2.15" })));
        assert_eq!(p("key 3 ctrl+c").unwrap().unwrap(), ("key", json!({ "tab": 3, "keys": "ctrl+c" })));
        assert_eq!(p("open --url https://pve:8006").unwrap().unwrap(), ("open", json!({ "url": "https://pve:8006" })));
        assert_eq!(p("web-read 7").unwrap().unwrap(), ("web_read", json!({ "tab": 7, "chars": 8000 })));
        assert_eq!(p("web-click 7 12").unwrap().unwrap(), ("web_click", json!({ "tab": 7, "ref": 12 })));
        assert_eq!(p("web-click 7 #login").unwrap().unwrap(), ("web_click", json!({ "tab": 7, "selector": "#login" })));
        assert_eq!(p("web-click 7 --text Login").unwrap().unwrap(), ("web_click", json!({ "tab": 7, "text": "Login" })));
        assert_eq!(
            p("web-fill 7 --text Email me@example.com --submit").unwrap().unwrap(),
            ("web_fill", json!({ "tab": 7, "text": "Email", "value": "me@example.com", "submit": true }))
        );
        assert_eq!(
            p("web-fill 7 3 hello world").unwrap().unwrap(),
            ("web_fill", json!({ "tab": 7, "ref": 3, "value": "hello world", "submit": false }))
        );
        assert_eq!(p("web-go 7 back").unwrap().unwrap(), ("web_go", json!({ "tab": 7, "to": "back" })));
        assert!(p("web-click 7").unwrap().is_err());
        assert_eq!(p("workspace Lab 2").unwrap().unwrap(), ("workspace_switch", json!({ "name": "Lab 2" })));
        assert_eq!(p("workspace").unwrap().unwrap(), ("workspace_switch", json!({ "name": "" })));
        assert_eq!(p("clone-workspace Lab 2").unwrap().unwrap(), ("workspace_clone", json!({ "name": "Lab 2" })));
        assert_eq!(p("sync-workspace Lab Work").unwrap().unwrap(), ("workspace_sync", json!({ "from": "Lab", "to": "Work" })));
        assert!(p("sync-workspace Lab").unwrap().is_err());
        assert_eq!(
            p("move-to Lab db1 Prod/").unwrap().unwrap(),
            ("move_to_workspace", json!({ "to": "Lab", "sessions": ["db1"], "folders": ["Prod/"] }))
        );
        assert!(p("move-to Lab").unwrap().is_err());
        assert_eq!(p("restore-point").unwrap().unwrap(), ("restore_point_take", json!({})));
        assert_eq!(p("detach 3").unwrap().unwrap(), ("detach", json!({ "tab": 3 })));
        assert_eq!(
            p("click 4 100 200 --right --double").unwrap().unwrap(),
            ("click", json!({ "tab": 4, "x": 100, "y": 200, "button": "right", "double": true }))
        );
        assert_eq!(
            p("scroll 4 -3 --at 10,20").unwrap().unwrap(),
            ("scroll", json!({ "tab": 4, "lines": -3, "x": 10, "y": 20 }))
        );
        let (tool, a) = p("screenshot 4 --region 0,0,640,480").unwrap().unwrap();
        assert_eq!((tool, &a["region"]["width"]), ("screenshot", &json!(640)));
        assert!(a["save"].as_str().unwrap().ends_with("screenshot-4.png"));
        assert!(p("screenshot 4 --region 1,2").unwrap().is_err());
        assert_eq!(p("wait 3 ready --timeout 5000").unwrap().unwrap(), ("wait_for", json!({ "tab": 3, "pattern": "ready", "timeout_ms": 5000 })));
    }

    /// Asking for help is a command, and gives all of it; a mistake says only what is wrong.
    #[test]
    fn help_is_help() {
        for a in ["help", "--help", "-h"] {
            assert!(asks_help(&[a.into()]) && p(a).is_some(), "{a}");
        }
        assert!(!asks_help(&["run".into(), "help".into()]) && !asks_help(&[]));
        assert!(wrong("--x isn't an option").lines().count() < 5);
    }

    /// Asking for the version never starts the app: over SSH there is no display to start it on.
    #[test]
    fn version_is_a_command() {
        for a in ["version", "--version", "-V"] {
            assert!(asks_version(&[a.into()]) && COMMANDS.contains(&a), "{a}");
        }
        assert!(!asks_version(&["run".into(), "--version".into()]) && !asks_version(&[]));
        assert!(crate::support::version_line().starts_with(concat!("xtermium ", env!("CARGO_PKG_VERSION"))));
    }

    /// A word of the command that looks like an option is never dropped: it's refused with what to
    /// do about it, or goes as it is after `--` or in quotes.
    #[test]
    fn the_commands_own_options_are_kept() {
        for line in ["run 3 apt upgrade --dry-run", "run 3 ls --color x", "type 3 --help", "tabs --all", "open --shell bash --login", "web-fill 7 3 --x"] {
            let e = p(line).unwrap().unwrap_err();
            assert!(e.contains("isn't an option of"), "{line}: {e}");
        }
        let run = |command: &str| ("run", json!({ "tab": 3, "command": command }));
        assert_eq!(p("run 3 -- apt upgrade --dry-run --wait 5").unwrap().unwrap(), run("apt upgrade --dry-run --wait 5"));
        assert_eq!(p("run 3 git checkout -- a.txt").unwrap().unwrap(), run("git checkout -- a.txt"), "a -- inside the command is the command's");
        let quoted = ["run", "3", "git log --oneline"].map(String::from);
        assert_eq!(parse(&quoted).unwrap().unwrap(), run("git log --oneline"));
        assert_eq!(p("type 3 -- --help").unwrap().unwrap(), ("type", json!({ "tab": 3, "text": "--help" })));
        assert_eq!(p("run --wait 5 3 -- ls --color").unwrap().unwrap(), ("run", json!({ "tab": 3, "command": "ls --color", "wait_ms": 5 })));
    }
}
