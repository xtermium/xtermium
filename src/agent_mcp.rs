//! An AI agent session's MCP servers and skills: the ones its tool would load (read from the
//! tool's own configuration files and skill folders, never changed), and turning some off for that
//! session only, each tool its own way. What's off isn't loaded or listed to the model, so it
//! costs no tokens. omp has no way to turn one server off for a single run without editing its
//! files, so its sessions get skills only.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The tools whose sessions can turn servers off (ui/lib/api.ts `MCP_TOOLS`).
pub const TOOLS: &[&str] = &["claude", "codex"];

/// The tools whose sessions can turn skills off (ui/lib/api.ts `SKILL_TOOLS`).
pub const SKILL_TOOLS: &[&str] = &["claude", "codex", "omp"];

/// xtermium's own server, which agent sessions get while automation runs (`automation::agent_launch`).
pub const OWN: &str = "xtermium";

/// The names of the MCP servers `tool` would start in `dir` (empty: the home folder), xtermium's
/// first, then the rest sorted. Only what its files say: a server the tool learns of elsewhere
/// (Claude's claude.ai connectors not yet toggled in its /mcp) can still be turned off by name.
pub fn servers(tool: &str, dir: &str) -> Vec<String> {
    if !TOOLS.contains(&tool) {
        return vec![];
    }
    let Some(home) = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()) else { return vec![OWN.into()] };
    let dir = match dir.trim() {
        "" => home.clone(),
        d => crate::paths::expand(d),
    };
    let mut names: Vec<String> = vec![];
    match tool {
        "claude" => claude(&home, &dir, &mut names),
        // Codex says itself, its plugins' servers included; its files when it can't.
        "codex" if codex_list(&dir, &mut names) => {}
        "codex" => {
            let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
            for f in [codex.join("config.toml"), dir.join(".codex").join("config.toml")] {
                let table = std::fs::read_to_string(f).ok().and_then(|s| s.parse::<toml::Table>().ok());
                if let Some(toml::Value::Table(t)) = table.as_ref().and_then(|t| t.get("mcp_servers")) {
                    names.extend(t.keys().cloned());
                }
            }
        }
        _ => {}
    }
    names.retain(|n| n != OWN);
    names.sort();
    names.dedup();
    names.insert(0, OWN.into());
    names
}

/// The servers and skills `tool` has in `dir` that aren't among the `known` ones: new since the
/// person last chose, so they stay off in that session until ticked. Nothing is new to a session
/// that keeps no such list. xtermium's own server goes by Settings › MCP, not by this.
/// ponytail: a claude.ai connector shows only once its /mcp panel has toggled it (`claude`), so
/// one added since is on until then.
pub fn unseen(tool: &str, dir: &str, known_servers: Option<&[String]>, known_skills: Option<&[String]>) -> (Vec<String>, Vec<String>) {
    let new = |found: Vec<String>, known: &[String]| found.into_iter().filter(|n| n != OWN && !known.contains(n)).collect();
    (
        known_servers.map_or(vec![], |k| new(recent_servers(tool, dir), k)),
        known_skills.map_or(vec![], |k| new(skills(tool, dir), k)),
    )
}

/// What Codex said in each folder, this run: it takes seconds to ask.
static CODEX: std::sync::Mutex<Vec<(String, Vec<String>)>> = std::sync::Mutex::new(vec![]);

/// `servers`, but for Codex its last answer when there is one, asked again behind it for next time.
fn recent_servers(tool: &str, dir: &str) -> Vec<String> {
    let last = CODEX.lock().unwrap().iter().find(|(d, _)| tool == "codex" && d == dir).map(|(_, l)| l.clone());
    let (t, d) = (tool.to_string(), dir.to_string());
    let ask = move || {
        let found = servers(&t, &d);
        if t == "codex" {
            let mut kept = CODEX.lock().unwrap();
            kept.retain(|(x, _)| *x != d);
            kept.push((d, found.clone()));
        }
        found
    };
    match last {
        Some(l) => {
            std::thread::spawn(ask);
            l
        }
        None => ask(),
    }
}

/// The names of the skills `tool` would list in `dir` (empty: the home folder), sorted: the user's
/// skill folders, then the project's, from `dir` up to its repository's top (only `dir` outside a
/// repository). Plugins' skills aren't here: Claude can't turn one off on its own. omp reads its
/// own folders and the other tools' too (omp.sh/docs/skills).
pub fn skills(tool: &str, dir: &str) -> Vec<String> {
    if !SKILL_TOOLS.contains(&tool) {
        return vec![];
    }
    let Some(home) = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()) else { return vec![] };
    let dir = match dir.trim() {
        "" => home.clone(),
        d => crate::paths::expand(d),
    };
    let (mut roots, project): (Vec<PathBuf>, &[&str]) = match tool {
        "claude" => (vec![home.join(".claude").join("skills")], &[".claude"]),
        "codex" => {
            let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
            (vec![home.join(".agents").join("skills"), codex.join("skills")], &[".agents"])
        }
        _ => {
            let omp = std::env::var_os("PI_CODING_AGENT_DIR").map_or_else(|| home.join(".omp").join("agent"), PathBuf::from);
            let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
            let user = [omp.join("skills"), omp.join("managed-skills"), home.join(".agent").join("skills"), home.join(".agents").join("skills"), home.join(".claude").join("skills"), home.join(".codex").join("skills"), config.join("opencode").join("skills")];
            (user.into(), &[".omp", ".agent", ".agents", ".claude", ".codex", ".opencode", ".github"])
        }
    };
    let top = dir.ancestors().position(|d| d.join(".git").exists()).unwrap_or(0);
    for d in dir.ancestors().take(top + 1) {
        roots.extend(project.iter().map(|p| d.join(p).join("skills")));
    }
    let mut names = vec![];
    for root in roots {
        for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
            if let Ok(text) = std::fs::read_to_string(e.path().join("SKILL.md")) {
                names.push(skill_name(&text).unwrap_or_else(|| e.file_name().to_string_lossy().into_owned()));
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

/// A SKILL.md's `name:` from its front matter; None without one (the folder names it then).
fn skill_name(text: &str) -> Option<String> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let name = lines.take_while(|l| l.trim() != "---").find_map(|l| l.strip_prefix("name:"))?;
    Some(name.trim().trim_matches(['"', '\'']).to_string()).filter(|n| !n.is_empty())
}

/// `codex mcp list --json` run in `dir` (its project's .codex/config.toml counts): every server it
/// would start, plugins' too, without connecting to any. False when Codex isn't there or says nothing.
/// ponytail: no time limit; it answers in a few seconds, and the field shows "Looking…" meanwhile.
fn codex_list(dir: &Path, names: &mut Vec<String>) -> bool {
    if cfg!(test) {
        return false; // tests read files; they don't run anyone's Codex
    }
    let Ok(mut cmd) = crate::flatpak::on_host(codex_command(dir)) else { return false };
    cmd.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    crate::term::no_window(&mut cmd);
    let Ok(out) = cmd.output() else { return false };
    let list: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let found: Vec<String> =
        list.as_array().into_iter().flatten().filter_map(|s| s["name"].as_str().map(String::from)).collect();
    names.extend(found.iter().cloned());
    out.status.success() && !found.is_empty()
}

/// The command `codex_list` runs.
fn codex_command(dir: &Path) -> std::process::Command {
    // Through cmd on Windows: an npm-installed codex is a .cmd shim, which only cmd resolves.
    let mut cmd = if cfg!(windows) { std::process::Command::new("cmd") } else { std::process::Command::new("codex") };
    if cfg!(windows) {
        // Not the `codex.cmd` or `codex.exe` of the project folder it is run in.
        cmd.args(["/c", "codex"]).env(crate::term::NOT_HERE, "1");
    }
    cmd.args(["mcp", "list", "--json"]);
    crate::support::with_shell_env(&mut cmd);
    if dir.is_dir() {
        cmd.current_dir(dir);
    }
    cmd
}

/// Claude Code's servers: user scope (`mcpServers` in ~/.claude.json), local scope (that file's
/// entry for the folder), the folder's .mcp.json, and enabled plugins' servers, which it names
/// `plugin:<plugin>:<server>`. claude.ai connectors come from claude.ai; the ones its /mcp panel
/// has turned on or off somewhere are in ~/.claude.json, by the names `deniedMcpServers` matches.
fn claude(home: &Path, dir: &Path, names: &mut Vec<String>) {
    let state = read_json(&home.join(".claude.json"));
    names.extend(objects(&state["mcpServers"]));
    if let Some(projects) = state["projects"].as_object() {
        for (path, p) in projects {
            if same_dir(Path::new(path), dir) {
                names.extend(objects(&p["mcpServers"]));
            }
            for list in ["disabledMcpServers", "enabledMcpServers"] {
                let seen = p[list].as_array().into_iter().flatten().filter_map(Value::as_str);
                names.extend(seen.filter(|n| n.starts_with("claude.ai ")).map(String::from));
            }
        }
    }
    names.extend(objects(&read_json(&dir.join(".mcp.json"))["mcpServers"]));
    let plugins = home.join(".claude").join("plugins");
    let enabled = read_json(&home.join(".claude").join("settings.json"))["enabledPlugins"].clone();
    let installed = read_json(&plugins.join("installed_plugins.json"));
    for (id, entries) in installed["plugins"].as_object().into_iter().flatten() {
        if enabled[id] != json!(true) {
            continue;
        }
        let plugin = id.split('@').next().unwrap_or(id);
        let Some(root) = entries.as_array().and_then(|e| e.first()).and_then(|e| e["installPath"].as_str()) else { continue };
        names.extend(plugin_servers(Path::new(root)).into_iter().map(|s| format!("plugin:{plugin}:{s}")));
    }
}

/// A plugin's servers: its .mcp.json, and `mcpServers` in its manifest, inline or a file's path.
fn plugin_servers(root: &Path) -> Vec<String> {
    let mut out = servers_file(&read_json(&root.join(".mcp.json")));
    for manifest in [root.join(".claude-plugin").join("plugin.json"), root.join("plugin.json")] {
        match &read_json(&manifest)["mcpServers"] {
            Value::String(p) => out.extend(servers_file(&read_json(&root.join(p)))),
            m @ Value::Object(_) => out.extend(objects(m)),
            _ => {}
        }
    }
    out
}

/// A .mcp.json's servers: under `mcpServers`, or (as some plugins write it) at its top.
fn servers_file(v: &Value) -> Vec<String> {
    if v.get("mcpServers").is_some() { objects(&v["mcpServers"]) } else { objects(v) }
}

/// The keys of an object whose values are objects (servers' definitions).
fn objects(v: &Value) -> Vec<String> {
    v.as_object().into_iter().flatten().filter(|(_, d)| d.is_object()).map(|(k, _)| k.clone()).collect()
}

/// The same folder: Claude writes its project paths with forward slashes, and Windows ignores case.
pub(crate) fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        let s = s.trim_end_matches('/').to_string();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(b)
}

/// A JSON or JSONC file (comments, trailing commas), or `null` when it's missing or unreadable.
fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&strip_jsonc(&s)).ok()).unwrap_or(Value::Null)
}

/// JSONC as plain JSON: `//` and `/* */` comments and commas before `}` or `]` go, strings stay.
fn strip_jsonc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                while chars.next().is_some_and(|c| c != '\n') {}
                out.push('\n');
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            (',', _) => {
                // A trailing comma: the next thing that isn't blank closes the object or array.
                if !matches!(chars.clone().find(|c| !c.is_whitespace()), Some('}' | ']')) {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// A name that can go on a command line as it is: through an npm `.cmd` shim on Windows, cmd.exe
/// reads the arguments again, so quotes and shell characters never go there. Codex also takes it
/// as a bare TOML key. ponytail: a server named otherwise isn't turned off for Codex.
fn plain(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// Turns `off` servers and `skills` off for this run of `tool`: Claude through a settings file
/// with `deniedMcpServers` (any server, plugins' and claude.ai connectors' too) and
/// `skillOverrides` "off", Codex with one `-c mcp_servers.<name>.enabled=false` each and a
/// `skills.config` list, omp with `--skills` naming the ones that stay on (its only per-run
/// switch; its folders in `dir` are read again). Nothing touches the tools' own files. xtermium's own server is left out by
/// `agent_launch` instead, and turned off here as well in case the tool has one of its own by
/// that name.
pub fn turn_off(tool: &str, off: &[String], skills: &[String], ultracode: bool, dir: &str, argv: &mut Vec<String>, env: &mut Vec<(String, String)>) {
    if (off.is_empty() && skills.is_empty() && !ultracode) || argv.is_empty() {
        return;
    }
    let _ = &env;
    match tool {
        "claude" => {
            // Claude Code keeps only the last `--settings`: one in the session's own arguments is
            // taken into ours, or it would be dropped without a word.
            let theirs = own_settings(argv, dir);
            let mut settings = theirs.as_ref().map_or(json!({}), |(_, s)| s.clone());
            if !off.is_empty() {
                let mut denied = settings["deniedMcpServers"].as_array().cloned().unwrap_or_default();
                denied.extend(off.iter().map(|n| json!({ "serverName": n })));
                settings["deniedMcpServers"] = denied.into();
            }
            if !skills.is_empty() {
                let mut over = settings["skillOverrides"].as_object().cloned().unwrap_or_default();
                over.extend(skills.iter().map(|n| (n.clone(), json!("off"))));
                settings["skillOverrides"] = over.into();
            }
            // A setting, not `--effort ultracode`, which would set the effort too.
            if ultracode {
                settings["ultracode"] = json!(true);
            }
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Some(path) = crate::config::temp().map(|t| t.join(format!("mcp-off-{n}.json")))
                && std::fs::write(&path, settings.to_string()).is_ok()
            {
                if let Some((at, _)) = theirs {
                    argv.drain(at);
                }
                argv.extend(["--settings".into(), path.display().to_string()]);
            }
        }
        "codex" => {
            let mut flags: Vec<String> = off.iter().filter(|n| plain(n)).flat_map(|n| ["-c".to_string(), format!("mcp_servers.{n}.enabled=false")]).collect();
            let named: Vec<String> = skills.iter().filter(|n| plain(n)).map(|n| format!("{{name={},enabled=false}}", json!(n))).collect();
            if !named.is_empty() {
                flags.extend(["-c".into(), format!("skills.config=[{}]", named.join(","))]);
            }
            argv.splice(1..1, flags);
        }
        "omp" if !skills.is_empty() => {
            let keep: Vec<String> = self::skills(tool, dir).into_iter().filter(|n| !skills.contains(n) && plain(n)).collect();
            if keep.is_empty() {
                argv.splice(1..1, ["--no-skills".to_string()]).for_each(drop);
            } else {
                argv.splice(1..1, ["--skills".to_string(), keep.join(",")]).for_each(drop);
            }
        }
        _ => {}
    }
}

/// The last `--settings` among the arguments: where it is, and what it says, a file (from the
/// session's folder) or the JSON itself. None when there is none or it can't be read.
fn own_settings(argv: &[String], dir: &str) -> Option<(std::ops::Range<usize>, Value)> {
    let at = argv.iter().rposition(|a| a == "--settings" || a.starts_with("--settings="))?;
    let (range, value) = match argv[at].strip_prefix("--settings=") {
        Some(v) => (at..at + 1, v),
        None => (at..at + 2, argv.get(at + 1)?.as_str()),
    };
    let text = if value.starts_with('{') { value.to_string() } else { std::fs::read_to_string(std::path::Path::new(dir).join(value)).ok()? };
    serde_json::from_str::<Value>(&text).ok().filter(Value::is_object).map(|v| (range, v))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `codex.cmd` in the project folder is not what answers for Codex's servers.
    #[cfg(windows)]
    #[test]
    fn codex_is_not_taken_from_the_project_folder() {
        let top = std::env::temp_dir().join(format!("xtm-codex-here-{}", std::process::id()));
        let (bin, work) = (top.join("bin"), top.join("work"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(bin.join("codex.cmd"), "@echo REAL\r\n").unwrap();
        std::fs::write(work.join("codex.cmd"), "@echo PLANTED\r\n").unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let out = codex_command(&work).env("PATH", path).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "REAL");
        std::fs::remove_dir_all(&top).unwrap();
    }

    /// Settings in the session's own arguments survive ours, as a file or as JSON.
    #[test]
    fn the_arguments_own_settings_are_kept() {
        let dir = crate::config::temp().unwrap();
        std::fs::write(dir.join("mine.json"), r#"{"env":{"A":"1"},"deniedMcpServers":[{"serverName":"x"}]}"#).unwrap();
        for args in [vec!["--settings", "mine.json"], vec!["--settings=mine.json"], vec!["--settings", r#"{"env":{"A":"1"},"deniedMcpServers":[{"serverName":"x"}]}"#]] {
            let mut argv: Vec<String> = ["claude"].into_iter().chain(args).chain(["--continue"]).map(String::from).collect();
            turn_off("claude", &["y".into()], &[], true, &dir.to_string_lossy(), &mut argv, &mut vec![]);
            assert_eq!((argv.len(), argv[1].as_str(), argv[2].as_str()), (4, "--continue", "--settings"));
            let s: Value = serde_json::from_str(&std::fs::read_to_string(&argv[3]).unwrap()).unwrap();
            assert_eq!(s, json!({ "env": { "A": "1" }, "deniedMcpServers": [{ "serverName": "x" }, { "serverName": "y" }], "ultracode": true }));
        }
    }

    #[test]
    fn jsonc_reads_as_json() {
        let s = r#"{
  // a comment, "with quotes"
  "mcp": { "a": { "url": "http://x/y", }, /* gone */ "b": { "cmd": "say \"//hi\"" }, },
  "list": [1, 2,],
}"#;
        let v: Value = serde_json::from_str(&strip_jsonc(s)).unwrap();
        assert_eq!(objects(&v["mcp"]), ["a", "b"]);
        assert_eq!(v["mcp"]["a"]["url"], "http://x/y", "// inside a string stays");
        assert_eq!(v["mcp"]["b"]["cmd"], r#"say "//hi""#);
        assert_eq!(v["list"], json!([1, 2]));
    }

    /// Ultracode alone still makes the settings file, joins what is off in it, and is Claude Code's only.
    #[test]
    fn ultracode_is_a_setting_of_the_run() {
        for off in [vec![], vec!["context7".to_string()]] {
            let mut argv = vec!["claude".to_string()];
            turn_off("claude", &off, &[], true, "", &mut argv, &mut vec![]);
            let settings: Value = serde_json::from_str(&std::fs::read_to_string(&argv[2]).unwrap()).unwrap();
            assert_eq!((argv[1].as_str(), &settings["ultracode"], settings["deniedMcpServers"].is_array()), ("--settings", &json!(true), !off.is_empty()));
        }
        let mut argv = vec!["codex".to_string()];
        turn_off("codex", &[], &[], true, "", &mut argv, &mut vec![]);
        assert_eq!(argv, ["codex"]);
    }

    #[test]
    fn each_tool_turns_servers_off_its_own_way() {
        let off = vec!["context7".to_string(), "claude.ai Gmail".to_string(), "x\" & calc".to_string()];
        let (mut argv, mut env) = (vec!["codex".to_string(), "--model".into(), "m".into()], vec![]);
        turn_off("codex", &off, &[], false, "", &mut argv, &mut env);
        assert_eq!(argv, ["codex", "-c", "mcp_servers.context7.enabled=false", "--model", "m"], "names unsafe on a command line are skipped");

        let mut argv = vec!["claude".to_string()];
        turn_off("claude", &off, &[], false, "", &mut argv, &mut vec![]);
        assert_eq!(argv[1], "--settings");
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(&argv[2]).unwrap()).unwrap();
        let _ = std::fs::remove_file(&argv[2]);
        assert_eq!(settings["deniedMcpServers"][1], json!({ "serverName": "claude.ai Gmail" }), "any name: it's in a file");

        let mut argv = vec!["claude".to_string()];
        turn_off("claude", &[], &[], false, "", &mut argv, &mut vec![]);
        assert_eq!(argv, ["claude"], "nothing off: nothing added");

        let mut argv = vec!["omp".to_string()];
        turn_off("omp", &off, &[], false, "", &mut argv, &mut vec![]);
        assert_eq!(argv, ["omp"], "omp has no per-run switch for a server: nothing added, its files untouched");
    }

    #[test]
    fn skills_turn_off_and_are_named() {
        let skills = vec!["deploy".to_string(), "x\" & calc".to_string()];
        let mut argv = vec!["codex".to_string()];
        turn_off("codex", &[], &skills, false, "", &mut argv, &mut vec![]);
        assert_eq!(argv, ["codex", "-c", r#"skills.config=[{name="deploy",enabled=false}]"#], "names unsafe on a command line are skipped");

        // omp keeps the skills found in the folder that aren't off: a project with two, one off.
        let project = crate::config::dir().join("omp-skills-test");
        for name in ["deploy", "review"] {
            let d = project.join(".agents").join("skills").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
        }
        let mut argv = vec!["omp".to_string(), "--yolo".into()];
        turn_off("omp", &[], &skills, false, &project.to_string_lossy(), &mut argv, &mut vec![]);
        assert_eq!((&argv[..2], argv.last().map(String::as_str)), (&["omp".to_string(), "--skills".into()][..], Some("--yolo")), "{argv:?}");
        let kept: Vec<&str> = argv[2].split(',').collect();
        assert!(kept.contains(&"review") && !kept.contains(&"deploy"), "the user's own skills stay with the project's: {kept:?}");
        let mut argv = vec!["omp".to_string()];
        turn_off("omp", &[], &self::skills("omp", &project.to_string_lossy()), false, &project.to_string_lossy(), &mut argv, &mut vec![]);
        assert_eq!(argv, ["omp", "--no-skills"], "every skill off: none loaded");
        let _ = std::fs::remove_dir_all(&project);

        let mut argv = vec!["claude".to_string()];
        turn_off("claude", &["context7".into()], &skills, false, "", &mut argv, &mut vec![]);
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(&argv[2]).unwrap()).unwrap();
        let _ = std::fs::remove_file(&argv[2]);
        assert_eq!(settings["skillOverrides"]["deploy"], "off");
        assert_eq!(settings["deniedMcpServers"][0], json!({ "serverName": "context7" }), "one settings file for both");

        assert_eq!(skill_name("\u{feff}---\nname: \"deploy\"\ndescription: x\n---\nbody"), Some("deploy".into()));
        assert_eq!(skill_name("---\ndescription: x\n---\nname: not this"), None, "only the front matter names it");
        assert_eq!(skill_name("# no front matter"), None);
    }

    #[test]
    fn what_came_since_stays_off() {
        let project = crate::config::dir().join("unseen-test");
        for name in ["deploy", "review"] {
            let d = project.join(".claude").join("skills").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
        }
        std::fs::write(project.join(".mcp.json"), r#"{ "mcpServers": { "old": { "command": "a" }, "added": { "command": "b" } } }"#).unwrap();
        let dir = project.to_string_lossy().into_owned();
        // This computer's own servers and skills are known; of the project's, one each.
        let but = |all: Vec<String>, new: &str| all.into_iter().filter(|n| n != new && n != OWN).collect::<Vec<_>>();
        let (s, k) = (but(servers("claude", &dir), "added"), but(skills("claude", &dir), "review"));
        assert_eq!(unseen("claude", &dir, Some(&s), Some(&k)), (vec!["added".to_string()], vec!["review".to_string()]), "xtermium's own isn't new");
        assert_eq!(unseen("claude", &dir, None, None), (vec![], vec![]), "a session that keeps no list");
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn claude_paths_match_however_written() {
        if cfg!(windows) {
            assert!(same_dir(Path::new("C:/Users/me/proj"), Path::new(r"c:\Users\me\proj\")));
        }
        assert!(same_dir(Path::new("/home/me/proj/"), Path::new("/home/me/proj")));
    }
}
