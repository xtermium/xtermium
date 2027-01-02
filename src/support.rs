//! Around the app itself: desktop notifications, start at login, the process priority, the build
//! and the look for a newer release (Settings › About), the troubleshooting bundle (Settings ›
//! Troubleshoot) and custom.css.

use crate::settings::{Highlight, Settings};
use crate::{App, Res, config};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

/// The build number the release workflow stamps in (XTERMIUM_BUILD); 0 in a local build.
pub fn build() -> u32 {
    option_env!("XTERMIUM_BUILD").and_then(|b| b.parse().ok()).unwrap_or(0)
}

/// The commit a nightly build was made from (XTERMIUM_NIGHTLY, stamped by nightly.yml): main as
/// it stood that night, carrying the last release's version number. "" in every other build.
pub fn nightly() -> &'static str {
    option_env!("XTERMIUM_NIGHTLY").unwrap_or("")
}

/// "debug" (built locally), "nightly" (main, built each night), "beta" (a pre-release version
/// like 1.2.0-beta.1) or "release".
pub fn kind() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else if !nightly().is_empty() {
        "nightly"
    } else if env!("CARGO_PKG_VERSION").contains('-') {
        "beta"
    } else {
        "release"
    }
}

#[derive(Serialize)]
pub struct About {
    version: &'static str,
    build: u32,
    kind: &'static str,
    /// A nightly build's commit, short; "" otherwise.
    commit: &'static str,
}

#[tauri::command]
pub fn about() -> About {
    About { version: env!("CARGO_PKG_VERSION"), build: build(), kind: kind(), commit: nightly().get(..7).unwrap_or("") }
}

/// A desktop notification (the UI decides when one is due: Settings › General).
#[tauri::command]
pub fn notify(handle: AppHandle, title: String, body: String) -> Res<()> {
    use tauri_plugin_notification::NotificationExt;
    handle.notification().builder().title(title).body(body).show().map_err(|e| e.to_string())
}

/// Starts xtermium at sign-in, or stops that (a registry Run entry, a .desktop file, a launch agent).
pub fn autostart(handle: &AppHandle, on: bool) -> Res<()> {
    use tauri_plugin_autostart::ManagerExt;
    if crate::flatpak::inside() {
        return crate::flatpak::autostart(on);
    }
    let auto = handle.autolaunch();
    if on {
        auto.enable()
    } else if auto.is_enabled().unwrap_or(false) {
        auto.disable()
    } else {
        Ok(())
    }
    .map_err(|e| e.to_string())
}

/// Runs the process above the normal priority: ABOVE_NORMAL on Windows, nice -5 elsewhere,
/// which only root may set (the error says so).
pub fn priority() -> Res<()> {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass};
        // SAFETY: our own process handle; a plain system call.
        unsafe { SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) }.map_err(|e| format!("Process priority: {e}"))
    }
    #[cfg(unix)]
    {
        // SAFETY: setpriority on this process; a plain system call.
        if unsafe { libc::setpriority(libc::PRIO_PROCESS as _, 0, -5) } == 0 {
            Ok(())
        } else {
            Err(format!("Process priority: {} (start xtermium as root, or allow it with ulimit -e).", std::io::Error::last_os_error()))
        }
    }
}

/// At start: the shell's environment (below), start-at-login as set, and a quiet look for a newer
/// release (not in local builds), told to the UI as an `update` event.
pub fn setup(handle: &AppHandle) {
    std::thread::spawn(shell_env);
    let s = handle.state::<App>().settings.lock().unwrap().clone();
    // There is one entry for the computer: Default's to keep (it opens the profile set to open).
    if s.start_at_login && crate::profiles::id() == crate::profiles::DEFAULT {
        let _ = autostart(handle, true);
    }
    if s.update_notify && kind() != "debug" {
        let h = handle.clone();
        tauri::async_runtime::spawn(async move {
            // The UI is up and listening by then.
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            if let Ok(u) = update_check(h.clone()).await
                && u.newer
            {
                let _ = h.emit_to(crate::wins::front(&h), "update", &u);
            }
        });
    }
}

/// What `xtermium --version` prints: the version, and for a build that isn't a release, which one.
pub fn version_line() -> String {
    let version = concat!("xtermium ", env!("CARGO_PKG_VERSION"));
    match (kind(), nightly().get(..7)) {
        ("nightly", Some(commit)) => format!("{version} (nightly {commit})"),
        ("debug", _) => format!("{version} (debug)"),
        _ => version.into(),
    }
}

/// The tray's library says at every start, on the terminal xtermium was started from, that programs
/// should move to its successor. That is for Tauri to do, and nothing a person can act on.
#[cfg(target_os = "linux")]
pub fn quiet_the_tray() {
    use gtk::glib::{LogLevels, log_set_handler};
    log_set_handler(Some("libayatana-appindicator"), LogLevels::LEVEL_WARNING, false, false, |domain, level, text| {
        if !text.contains("is deprecated") {
            gtk::glib::log_default_handler(domain, level, Some(text));
        }
    });
}

/// What a program started from here must not get of xtermium's own environment: each variable with the value
/// it gets instead, None being none: the AppImage's (`outside`).
pub fn not_for_children() -> &'static [(String, Option<String>)] {
    static CHANGED: std::sync::LazyLock<Vec<(String, Option<String>)>> = std::sync::LazyLock::new(|| {
        let vars = || std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
        let image = std::env::var("APPDIR").ok().filter(|d| cfg!(target_os = "linux") && d.len() > 1);
        image.iter().flat_map(|d| outside(d, vars())).collect()
    });
    &CHANGED
}

/// What of `vars` an AppImage, unpacked at `dir`, set for its own program: Python looks for its modules in
/// there, other programs load its libraries. They don't start, or go wrong, with those. A list (XDG_DATA_DIRS)
/// keeps the entries that lie elsewhere. PATH stays as it is: the `xtermium` command is in there.
fn outside(dir: &str, vars: impl Iterator<Item = (String, String)>) -> Vec<(String, Option<String>)> {
    let within = |p: &str| p.strip_prefix(dir.trim_end_matches('/')).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    vars.filter(|(k, _)| k != "PATH")
        .filter_map(|(k, v)| {
            // These name no path in there; an app that updates itself would take APPIMAGE for its own file.
            if ["APPIMAGE", "ARGV0", "OWD", "GTK_THEME", "PYTHONDONTWRITEBYTECODE"].contains(&k.as_str()) {
                return Some((k, None));
            }
            if !v.split(':').any(within) {
                return None;
            }
            let rest: Vec<&str> = v.split(':').filter(|p| !p.is_empty() && !within(p)).collect();
            let rest = (!rest.is_empty()).then(|| rest.join(":"));
            Some((k, rest))
        })
        .collect()
}

/// `cmd` without what is xtermium's own (`not_for_children`).
fn without_ours(cmd: &mut std::process::Command) -> &mut std::process::Command {
    for (k, v) in not_for_children() {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    cmd
}

/// Opens a link, a file or a folder in the system's own program for it. The one place that does: on
/// Linux the program must not get the AppImage's libraries. With them the browser never starts (Flatpak's
/// `flatpak` stops at a missing symbol, seen on Bazzite, 2026-12-28), and nothing says so.
pub fn launch(app: &AppHandle, target: &str) -> Res<()> {
    #[cfg(target_os = "linux")]
    {
        let _ = app;
        let mut failed = "nothing here opens links".to_string();
        for mut cmd in open::commands(target) {
            let null = std::process::Stdio::null;
            match without_ours(&mut cmd).stdin(null()).stdout(null()).stderr(null()).spawn() {
                Ok(mut child) => {
                    std::thread::spawn(move || child.wait());
                    return Ok(());
                }
                Err(e) => failed = e.to_string(),
            }
        }
        Err(failed)
    }
    #[cfg(not(target_os = "linux"))]
    {
        use tauri_plugin_opener::OpenerExt;
        app.opener().open_path(target, None::<&str>).map_err(|e| e.to_string())
    }
}

/// The environment the person's shell sets up, for programs xtermium starts (agent tools, `code`,
/// Codex's listing). On macOS and Linux an app started from the desktop has the system's PATH,
/// not the one .zshrc or .bashrc builds (Homebrew, nvm, ~/.local/bin, where those tools live),
/// nor the keys exported there; a terminal has both. So the login shell is asked once, with `-i`
/// as well as `-l` because nvm and friends live in the interactive files, and its PATH and the
/// variables the app lacks are handed to every program started from here (`with_shell_env`).
/// Empty on Windows (GUI programs get the user's environment there), when the shell says nothing,
/// or when it takes longer than a few seconds: a hanging rc file mustn't hold the app.
pub fn shell_env() -> &'static [(String, String)] {
    static ENV: std::sync::LazyLock<Vec<(String, String)>> = std::sync::LazyLock::new(read_shell_env);
    &ENV
}

fn read_shell_env() -> Vec<(String, String)> {
    if cfg!(windows) {
        return vec![];
    }
    // In a Flatpak $SHELL is the sandbox's: flatpak.rs starts the person's own shell, as SHELL, on the host.
    let mut cmd = if crate::flatpak::inside() {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", r#"exec "$SHELL" -ilc 'command env'"#]);
        c
    } else {
        let mut c = std::process::Command::new(std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into()));
        c.args(["-ilc", "command env"]);
        c
    };
    without_ours(&mut cmd);
    let Ok(mut cmd) = crate::flatpak::on_host(cmd) else { return vec![] };
    shell_env_lines(&said(&mut cmd, std::time::Duration::from_secs(8)).unwrap_or_default())
}

/// What a command writes until it ends; None when it can't start or takes longer than `limit`. A program it
/// left running may keep its output open: only the command itself is waited for.
fn said(cmd: &mut std::process::Command, limit: std::time::Duration) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::{Duration, Instant};
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A session of its own, without the terminal xtermium was started from: an interactive bash that finds
        // itself in the background of one stops its whole group, xtermium with it (`xtermium &`).
        // SAFETY: setsid is safe to call between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            })
        };
    }
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    // Read on a thread of its own: a shell printing more than the pipe holds would wait for us.
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::sync_channel(16);
    std::thread::spawn(move || {
        let mut buf = [0; 8192];
        while let Ok(n @ 1..) = stdout.read(&mut buf) {
            if tx.send(buf[..n].to_vec()).is_err() {
                return;
            }
        }
    });
    let (started, mut out) = (Instant::now(), vec![]);
    let tick = Duration::from_millis(50);
    loop {
        match rx.recv_timeout(tick) {
            Ok(b) => out.extend(b),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(tick),
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < limit => {}
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    // The rest of what it wrote is on its way (the pipe and the queue hold less than this together); a program
    // left behind may go on writing for ever.
    let enough = out.len() + (1 << 20);
    while out.len() < enough
        && let Ok(b) = rx.recv_timeout(tick * 5)
    {
        out.extend(b);
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// `env`'s lines as variables worth passing on: PATH always, the rest only when the app doesn't
/// have them; a shell's own bookkeeping (PWD, SHLVL, `_`) and lines that aren't `NAME=value` are
/// left out. Public for the test; the real work is `read_shell_env`.
pub fn shell_env_lines(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| !k.is_empty() && !k.starts_with(|c: char| c.is_ascii_digit()) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .filter(|(k, _)| !matches!(*k, "PWD" | "OLDPWD" | "SHLVL" | "_" | "TERM" | "COLUMNS" | "LINES"))
        .filter(|(k, _)| *k == "PATH" || std::env::var_os(k).is_none() || not_for_children().iter().any(|(n, _)| n == k))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// `cmd` with the shell's environment (`shell_env`) on top of the app's: a program the shell finds,
/// this command finds too, since Rust looks the program up on the PATH the command carries.
pub fn with_shell_env(cmd: &mut std::process::Command) -> &mut std::process::Command {
    without_ours(cmd);
    for (k, v) in shell_env() {
        cmd.env(k, v);
    }
    cmd
}

/// The latest release on GitHub (for a nightly build, the latest nightly), with the download for
/// this computer's system.
#[derive(Serialize, Clone)]
pub struct Update {
    version: String,
    /// A later version than this one, by semver's order.
    newer: bool,
    /// The release's page.
    page: String,
    /// The installer or package for this system, when the release has one.
    download: Option<String>,
    /// Who brings it here: xtermium itself, a package manager, or the person (updater.rs).
    keeper: crate::updater::Keeper,
}

const RELEASES: &str = "https://github.com/xtermium/xtermium/releases/latest";

/// Whether the nightly build whose notes these are is the one made from `commit`. On a night GitHub
/// had no Mac to build on, they name the commit the macOS build is still from, by seven digits.
pub fn is_latest_nightly(notes: &str, commit: &str, os: &str) -> bool {
    let short = commit.get(..7).unwrap_or(commit);
    notes.contains(commit) || os == "macos" && notes.contains(&format!("macOS build is still the one of main at {short}"))
}

/// What a release on GitHub is called here and whether it is later than this build. A release
/// is tagged v<version> (release.yml) and compared by semver. A nightly build (`nightly`: its
/// commit) looks at the one rolling `nightly` pre-release instead, whose notes name the commit it
/// was built from (nightly.yml): another commit there is a later night's build.
fn latest(v: &serde_json::Value, nightly: &str) -> (String, bool) {
    if nightly.is_empty() {
        let version = v["tag_name"].as_str().unwrap_or_default().trim_start_matches('v');
        (version.into(), semver(version) > semver(env!("CARGO_PKG_VERSION")))
    } else {
        let name = v["name"].as_str().unwrap_or("nightly").trim_start_matches("xtermium ");
        (name.into(), !is_latest_nightly(v["body"].as_str().unwrap_or_default(), nightly, std::env::consts::OS))
    }
}

#[tauri::command]
pub async fn update_check(handle: AppHandle) -> Res<Update> {
    // GitHub's "latest" is never a pre-release, so releases don't see the nightly one.
    let which = if nightly().is_empty() { "latest" } else { "tags/nightly" };
    let (_, body) = crate::fetch(&format!("https://api.github.com/repos/xtermium/xtermium/releases/{which}"), 1 << 20, false).await?;
    let v: serde_json::Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let (version, newer) = latest(&v, nightly());
    let want: &[&str] = match std::env::consts::OS {
        "windows" => &["-setup.exe", ".msi"],
        "macos" => &[".dmg"],
        _ => linux_packages(),
    };
    let assets = v["assets"].as_array().cloned().unwrap_or_default();
    let download = want.iter().find_map(|ext| {
        assets
            .iter()
            .find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(ext)))
            .and_then(|a| a["browser_download_url"].as_str())
            .map(String::from)
    });
    Ok(Update { version, newer, page: v["html_url"].as_str().unwrap_or(RELEASES).into(), download, keeper: crate::updater::keeper(&handle) })
}

/// The numbers, whether it's a release (not a pre-release), and the pre-release's parts.
type Version = ((u64, u64, u64), bool, Vec<(u64, String)>);

/// A version in semver's order: the numbers, then a release above its pre-releases
/// ("1.2.0-beta.2" < "1.2.0"), pre-releases by their dot-separated parts (numbers as numbers,
/// and below words). Build metadata ("+abc") doesn't count.
fn semver(v: &str) -> Version {
    let v = v.split('+').next().unwrap_or_default();
    let (core, pre) = v.split_once('-').unwrap_or((v, ""));
    let mut n = core.split('.').map(|x| x.parse().unwrap_or(0));
    let parts = pre.split('.').filter(|p| !p.is_empty()).map(|p| p.parse().map_or((u64::MAX, p.to_string()), |n| (n, String::new())));
    ((n.next().unwrap_or(0), n.next().unwrap_or(0), n.next().unwrap_or(0)), pre.is_empty(), parts.collect())
}

/// The package formats this Linux takes, best first (/etc/os-release says which family).
fn linux_packages() -> &'static [&'static str] {
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default().to_lowercase();
    if os.contains("debian") || os.contains("ubuntu") {
        &[".deb", ".AppImage"]
    } else if os.contains("rhel") || os.contains("fedora") || os.contains("suse") {
        &[".rpm", ".AppImage"]
    } else {
        &[".AppImage", ".deb", ".rpm"]
    }
}

/// Writes a .zip of plain-text facts about this installation for support@xtermium.com (settings,
/// counts and the environment; no passwords, tokens, names or addresses: every file goes through
/// `redact` first) and shows it in the file manager. Returns the .zip's path.
#[tauri::command]
pub fn troubleshoot_bundle(handle: AppHandle) -> Res<String> {
    use tauri_plugin_opener::OpenerExt;
    let app = handle.state::<App>();
    let now = crate::clock::now();
    let mut files: Vec<(&str, String)> = Vec::new();
    let mut write = |name: &'static str, text: String| -> Res<()> {
        files.push((name, text));
        Ok(())
    };

    let mut about = format!(
        "xtermium {} build {} ({} {})\nsystem: {} {}\ntauri: {}\nwebview: {}\ndata folder: {}\nprogram: {}\n",
        env!("CARGO_PKG_VERSION"),
        build(),
        kind(),
        nightly(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        tauri::VERSION,
        tauri::webview_version().unwrap_or_default(),
        config::dir().display(),
        std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(),
    );
    if let Some(w) = handle.get_webview_window("main") {
        if let Ok(s) = w.scale_factor() {
            about += &format!("display scale: {s}\n");
        }
        if let Ok(s) = w.inner_size() {
            about += &format!("window: {} x {}\n", s.width, s.height);
        }
    }
    for k in [
        "XTERMIUM_HOME",
        "XTERMIUM_PROFILE",
        "WEBVIEW2_USER_DATA_FOLDER",
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "TERM",
        "SHELL",
        "LANG",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_SESSION_TYPE",
        "XDG_CURRENT_DESKTOP",
        "GDK_BACKEND",
        "WEBKIT_DISABLE_DMABUF_RENDERER",
    ] {
        if let Ok(v) = std::env::var(k) {
            about += &format!("{k}={v}\n");
        }
    }
    let (on, error) = (app.automation.lock().unwrap().is_some(), app.automation_error.lock().unwrap().clone());
    about += &format!("automation: {}{}\n", if on { "listening" } else { "off" }, if error.is_empty() { String::new() } else { format!(" ({error})") });
    about += &format!("notice: {}\n", app.notice.lock().unwrap());
    write("about.txt", about)?;

    // The settings without anything secret or personal.
    let mut s = app.settings.lock().unwrap().clone();
    mask(&mut s);
    write("settings.json", serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?)?;
    // What's stored, as counts by kind: no names or addresses.
    let mut kinds = std::collections::BTreeMap::new();
    let (store, rest) = (app.store.lock().unwrap(), app.rest.lock().unwrap());
    for session in store.sessions.iter().chain(rest.workspaces.iter().flat_map(|w| w.data.sessions.iter())) {
        let kind = serde_json::to_value(&session.kind).ok().and_then(|v| v["type"].as_str().map(String::from)).unwrap_or_default();
        *kinds.entry(kind).or_insert(0u32) += 1;
    }
    let mut data = format!(
        "workspaces: {}\nfolders: {}\nlogins: {}\ntunnels: {}\nsnippets: {}\nlayouts: {}\n",
        1 + rest.workspaces.len(),
        store.folders.len(),
        store.credentials.len(),
        store.tunnels.len(),
        store.snippets.len(),
        store.layouts.len()
    );
    for (k, n) in &kinds {
        data += &format!("sessions ({k}): {n}\n");
    }
    drop((store, rest));
    for (id, tab) in app.tabs.lock().unwrap().iter() {
        data += &match tab {
            crate::Tab::Term(t) => format!(
                "tab {id}: {} {}\n",
                serde_json::to_value(&t.session.kind).ok().and_then(|v| v["type"].as_str().map(String::from)).unwrap_or_default(),
                if t.alive() { "running" } else { "stopped" }
            ),
            crate::Tab::Rdp(_) => format!("tab {id}: rdp\n"),
            crate::Tab::Vnc(_) => format!("tab {id}: vnc\n"),
            crate::Tab::Files(_) => format!("tab {id}: files\n"),
            crate::Tab::Local(_) => format!("tab {id}: files, this computer's column\n"),
        };
    }
    write("data.txt", data)?;

    let names = Personal::here();
    let files: Vec<(&str, String)> = files.into_iter().map(|(name, text)| (name, names.redact(&text))).collect();
    let dir = config::dir().join("troubleshoot");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("xtermium-troubleshoot-{}.zip", now.strftime(crate::clock::BUNDLE)));
    std::fs::write(&path, zip(&files, now.datetime())).map_err(|e| format!("{}: {e}", path.display()))?;
    let _ = handle.opener().reveal_item_in_dir(&path);
    Ok(path.display().to_string())
}

/// Takes what is secret or personal out of the settings before they go in a troubleshooting bundle. Of what the
/// person typed freely (their log patterns, highlight rules, links, scheme names) only that there is something
/// stays: `Personal::redact` can't know a password or a host's name when it sees one.
fn mask(s: &mut Settings) {
    let set = |v: &mut String| {
        if !v.is_empty() {
            *v = "(set)".into();
        }
    };
    for secret in [&mut s.automation_token, &mut s.sync_token, &mut s.ssh_password] {
        if !secret.is_empty() {
            *secret = "(set)".into();
        }
    }
    for personal in [&mut s.sync_email, &mut s.ssh_user, &mut s.ssh_key, &mut s.workspace, &mut s.logo_link] {
        set(personal);
    }
    for shell in [&mut s.shell, &mut s.start_shell] {
        if !crate::config::portable_unset(shell) {
            *shell = "(set)".into();
        }
    }
    let usual = Settings::default();
    for (path, usual) in [(&mut s.log_path, usual.log_path), (&mut s.ssh_keys_dir, usual.ssh_keys_dir)] {
        if *path != usual {
            set(path);
        }
    }
    s.custom_icons.clear();
    s.agent_grants.clear();
    s.open_in.clear();
    for b in std::iter::once(&mut s.background).chain(s.workspace_backgrounds.values_mut()) {
        set(&mut b.name);
    }
    s.log_leave_out.iter_mut().for_each(set);
    let ours = Highlight::defaults();
    s.highlights.iter_mut().filter(|h| !ours.contains(h)).for_each(|h| set(&mut h.pattern));
    // A scheme in use may be one of theirs, by name.
    if s.custom_schemes.iter().any(|c| c.name == s.scheme) {
        s.scheme = "(set)".into();
    }
    s.custom_schemes.iter_mut().for_each(|c| c.name = "(set)".into());
}

/// What in a troubleshooting bundle could name the person or the computer (the home folder and
/// the user and computer names), and what only looks like an address (`keep`).
struct Personal {
    home: String,
    names: Vec<(String, &'static str)>,
    keep: Vec<String>,
}

impl Personal {
    fn here() -> Self {
        let home = directories::BaseDirs::new().map(|d| d.home_dir().display().to_string()).unwrap_or_default();
        let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
        let computer = gethostname::gethostname().to_string_lossy().into_owned();
        let keep = vec![tauri::webview_version().unwrap_or_default()];
        Personal { home, names: vec![(user, "<user>"), (computer, "<computer>")], keep }
    }

    /// The text with the home folder written `~`, the user and computer names (in any case) as
    /// `<user>` and `<computer>`, and email and IP addresses as `<email>` and `<ip>`. Loopback and
    /// 0.0.0.0 stay: they say how something listens, not where.
    fn redact(&self, text: &str) -> String {
        use regex::{NoExpand, Regex};
        let mut out = text.to_string();
        if self.home.len() > 3 {
            // Either slash, any case: Windows paths come both ways and ignore case.
            let pattern = regex::escape(&self.home.replace('\\', "/")).replace('/', r"[\\/]");
            out = Regex::new(&format!("(?i){pattern}")).unwrap().replace_all(&out, NoExpand("~")).into_owned();
        }
        let email = Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}").unwrap();
        // SSH algorithm names (chacha20-poly1305@openssh.com) are written like addresses.
        out = email
            .replace_all(&out, |c: &regex::Captures| {
                let s = &c[0];
                if s.ends_with("@openssh.com") || s.ends_with("@libssh.org") { s.to_string() } else { "<email>".into() }
            })
            .into_owned();
        let v4 = Regex::new(r"\b\d{1,3}(?:\.\d{1,3}){3}\b").unwrap();
        out = v4
            .replace_all(&out, |c: &regex::Captures| {
                let s = &c[0];
                // A four-part version (the webview's) looks the same; it was named in `keep`.
                if s.starts_with("127.") || s == "0.0.0.0" || self.keep.iter().any(|k| k == s) { s.to_string() } else { "<ip>".into() }
            })
            .into_owned();
        // An IPv6 (or MAC) address has a "::" or at least four colons, with nothing word-like
        // either side; a time like 03:52:10 has two, a Rust path like a::b has letters around it.
        let v6 = Regex::new(r"[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){2,7}").unwrap();
        let src = out.clone();
        out = v6
            .replace_all(&src, |c: &regex::Captures| {
                let m = c.get(0).unwrap();
                let word = |ch: Option<char>| ch.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == ':');
                let alone = !word(src[..m.start()].chars().next_back()) && !word(src[m.end()..].chars().next());
                let s = m.as_str();
                let address = (s.contains("::") || s.matches(':').count() >= 4) && s.chars().any(|ch| ch.is_ascii_hexdigit());
                if alone && address && s != "::1" { "<ip>".into() } else { s.to_string() }
            })
            .into_owned();
        for (name, mark) in &self.names {
            if name.chars().count() >= 3 {
                let word = Regex::new(&format!(r"(?i)\b{}\b", regex::escape(name))).unwrap();
                out = word.replace_all(&out, NoExpand(mark)).into_owned();
            }
        }
        out
    }
}

/// A .zip holding `files` uncompressed (they are a few kilobytes of text), dated `when`.
fn zip(files: &[(&str, String)], when: jiff::civil::DateTime) -> Vec<u8> {
    let time = ((when.hour() as u16) << 11) | ((when.minute() as u16) << 5) | (when.second() as u16 / 2);
    let date = (when.year().clamp(1980, 2107) - 1980) as u16 * 512 + when.month() as u16 * 32 + when.day() as u16;
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, text) in files {
        let (data, crc, offset) = (text.as_bytes(), crc32fast::hash(text.as_bytes()), out.len() as u32);
        // The fields both headers share: version 2.0, UTF-8 names, stored, the time and the sizes.
        let mut common = Vec::new();
        for v in [20u16, 0x0800, 0, time, date] {
            common.extend(v.to_le_bytes());
        }
        for v in [crc, data.len() as u32, data.len() as u32] {
            common.extend(v.to_le_bytes());
        }
        common.extend((name.len() as u16).to_le_bytes());
        common.extend(0u16.to_le_bytes()); // no extra field
        out.extend(0x04034b50u32.to_le_bytes());
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(data);
        central.extend(0x02014b50u32.to_le_bytes());
        central.extend(20u16.to_le_bytes()); // made by version 2.0
        central.extend(&common);
        central.extend([0u8; 10]); // no comment, disk 0, no attributes
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let (start, size) = (out.len() as u32, central.len() as u32);
    out.extend(central);
    out.extend(0x06054b50u32.to_le_bytes());
    out.extend([0u8; 4]); // this disk, the disk the directory starts on
    for _ in 0..2 {
        out.extend((files.len() as u16).to_le_bytes());
    }
    out.extend(size.to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // no comment
    out
}

/// `custom.css` in the data folder, and its hex SHA-256: the UI applies it at start, asking
/// first when it isn't the one kept in Settings (`custom_css`). None when there's no such file.
#[tauri::command]
pub fn custom_css() -> Option<(String, String)> {
    use sha2::{Digest, Sha256};
    let path = config::dir().join("custom.css");
    let text = std::fs::read_to_string(path).ok()?;
    if text.trim().is_empty() || text.len() > 1 << 20 {
        return None;
    }
    let hash = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    Some((text, hash))
}

/// A picture or shader file from the system's own file dialog (the page's own picker hides
/// shader files on some desktops): its kind, name and data as `fetch_background` gives them, or
/// None when the dialog was cancelled.
#[tauri::command]
pub async fn pick_background(window: tauri::Window) -> Res<Option<(String, String, String)>> {
    let dialog = crate::file_dialog(&window)
        .add_filter("Pictures and shaders", &["png", "jpg", "jpeg", "gif", "webp", "svg", "glsl", "frag", "fs", "fsh", "shader", "txt"]);
    let Some(path) = dialog.blocking_pick_file().and_then(|p| p.into_path().ok()) else { return Ok(None) };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let body = std::fs::read(&path).map_err(|e| e.to_string())?;
    if body.len() > crate::BACKGROUND_MAX {
        return Err(format!("Pick a file under {} MB.", crate::BACKGROUND_MAX as f64 / (1 << 20) as f64));
    }
    let (kind, data) = crate::background_data(body)?;
    Ok(Some((kind, name, data)))
}

#[cfg(test)]
mod tests {
    use super::{Personal, is_latest_nightly, latest, mask, outside, semver, shell_env_lines, zip};

    /// What the person typed freely never reaches a troubleshooting bundle.
    #[test]
    fn typed_settings_stay_out_of_the_bundle() {
        use super::{Highlight, Settings};
        let mut s = Settings {
            log_leave_out: vec!["hunter2".into()],
            highlights: Highlight::defaults()
                .into_iter()
                .chain([Highlight { pattern: r"db01\.corp".into(), color: "#ff0000".into() }])
                .collect(),
            logo_link: "https://intra.corp".into(),
            log_path: r"\\nas01\logs\x.log".into(),
            ssh_keys_dir: r"D:\clients\acme".into(),
            ..Default::default()
        };
        let mine = crate::settings::Scheme { name: "corp-scheme".into(), ..s.scheme(true).clone() };
        s.scheme = "corp-scheme".into();
        s.custom_schemes.push(mine);
        mask(&mut s);
        let text = serde_json::to_string(&s).unwrap();
        assert!(
            !["hunter2", "db01", "intra", "corp-scheme", "nas01", "acme"].iter().any(|t| text.contains(t)),
            "{text}"
        );
        assert_eq!((s.log_leave_out.len(), &s.highlights[0]), (1, &Highlight::defaults()[0]));
    }

    /// What an AppImage set for its own program stays there; the person's own values come through.
    #[test]
    fn an_appimage_keeps_its_environment_to_itself() {
        let d = "/tmp/.mount_xt";
        let vars = [
            ("PYTHONHOME", "/tmp/.mount_xt/usr/"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_xt/usr/lib/:/tmp/.mount_xt/lib/:"),
            ("XDG_DATA_DIRS", "/tmp/.mount_xt/usr/share:/usr/share:/tmp/.mount_xt/usr/share/:/usr/local/share"),
            ("PYTHONDONTWRITEBYTECODE", "1"),
            ("APPDIR", d),
            ("APPIMAGE", "/home/me/xtermium.AppImage"),
            ("PATH", "/tmp/.mount_xt/usr/bin/:/usr/bin"),
            ("OTHER", "/tmp/.mount_xtra/lib"),
            ("HOME", "/home/me"),
        ];
        let got = outside(d, vars.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let got: Vec<(&str, Option<&str>)> = got.iter().map(|(k, v)| (k.as_str(), v.as_deref())).collect();
        assert_eq!(got, [("PYTHONHOME", None), ("LD_LIBRARY_PATH", None), ("XDG_DATA_DIRS", Some("/usr/share:/usr/local/share")), ("PYTHONDONTWRITEBYTECODE", None), ("APPDIR", None), ("APPIMAGE", None)]);
    }

    /// A program the shell leaves running keeps its output open: what the shell said is used all the same.
    #[cfg(unix)]
    #[test]
    fn a_program_left_behind_is_not_waited_for() {
        use std::time::{Duration, Instant};
        let sh = |script: &str, limit| super::said(std::process::Command::new("sh").args(["-c", script]), Duration::from_secs(limit));
        let at = Instant::now();
        assert_eq!(sh("sleep 20 & echo A=1", 8).as_deref(), Some("A=1\n"));
        assert!(sh("yes & echo A=1", 8).is_some_and(|s| s.contains("A=1\n")), "one that goes on writing");
        assert_eq!(sh("sleep 20", 1), None);
        assert!(at.elapsed() < Duration::from_secs(8));
        assert_eq!(sh("head -c 300000 /dev/zero | tr '\\0' x", 8).map(|s| s.len()), Some(300_000), "more than a pipe holds");
        // It leads a session of its own, so it can't stop xtermium's group.
        let ids = sh("ps -o sid= -o pid= -p $$", 8).unwrap();
        let ids: Vec<&str> = ids.split_whitespace().collect();
        assert_eq!(ids[0], ids[1]);
    }

    /// PATH comes over as it is, new variables come along, the shell's bookkeeping and what the
    /// app already has stay out.
    #[test]
    fn shell_lines_become_variables() {
        let got = shell_env_lines("PATH=/opt/homebrew/bin:/usr/bin
PWD=/home/me
SHLVL=2
XT_TEST_UNSET_VAR=yes
not a line
1BAD=x
A B=c
");
        assert_eq!(got, [("PATH".to_string(), "/opt/homebrew/bin:/usr/bin".to_string()), ("XT_TEST_UNSET_VAR".to_string(), "yes".to_string())]);
        let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        assert!(shell_env_lines(&format!("{key}=/elsewhere")).is_empty(), "a variable the app has keeps the app's value");
    }

    /// Versions compare as semver orders them, numbers as numbers.
    #[test]
    fn releases_compare_by_semver() {
        let order = ["0.9.9", "0.10.0", "1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta.2", "1.0.0-beta.11", "1.0.0-rc.1", "1.0.0", "1.0.1"];
        for w in order.windows(2) {
            assert!(semver(w[0]) < semver(w[1]), "{} < {}", w[0], w[1]);
        }
        assert_eq!(semver("1.0.0+abc"), semver("1.0.0"), "build metadata doesn't count");
        assert!(semver("0.1.0") <= semver("0.1.0"), "the same version isn't newer");
    }

    /// A release is later by its version; a nightly build looks for its own commit in the
    /// nightly release's notes instead.
    #[test]
    fn nightly_builds_follow_the_nightly_release() {
        let release = serde_json::json!({ "tag_name": "v999.0.0", "name": "xtermium 999.0.0", "body": "" });
        assert_eq!(latest(&release, ""), ("999.0.0".into(), true));
        let same = serde_json::json!({ "tag_name": format!("v{}", env!("CARGO_PKG_VERSION")) });
        assert!(!latest(&same, "").1, "the release this build is");
        let nightly = serde_json::json!({ "tag_name": "nightly", "name": "xtermium nightly 2026-11-07", "body": "Nightly build of main at 0123abc0123abc." });
        assert_eq!(latest(&nightly, "0123abc0123abc"), ("nightly 2026-11-07".into(), false));
        assert!(latest(&nightly, "fedcba9fedcba9").1, "another night's commit");
        let no_mac = "Nightly build of main at 0123abc0123abc.\nThe macOS build is still the one of main at fedcba9: GitHub had no Mac free for this one.";
        assert!(is_latest_nightly(no_mac, "fedcba9fedcba9", "macos"), "there is no later one for it");
        assert!(!is_latest_nightly(no_mac, "fedcba9fedcba9", "windows"));
        assert!(!is_latest_nightly(no_mac, "aaaaaaaaaaaaaa", "macos"));
    }

    /// The bundle's text loses the home folder, the user and computer names, email and IP
    /// addresses; loopback, times, versions and Rust paths stay.
    #[test]
    fn bundle_text_is_redacted() {
        let p = Personal {
            home: r"C:\Users\Sotiris".into(),
            names: vec![("sotiris".into(), "<user>"), ("DESKTOP-K7Q2".into(), "<computer>")],
            keep: vec!["142.0.3595.80".into()],
        };
        let text = r"data folder: c:\users\sotiris\.xtermium
program: C:/Users/Sotiris/scoop/apps/xtermium/xtermium.exe
XTERMIUM_HOME=C:\Users\Sotiris\scoop\persist\xtermium
DISPLAY=desktop-k7q2:0
user sotiris, mail sotiris@example.com
automation: listening (bind 192.168.1.20:8721, fe80::1c2:3ff:fe4a:5b6c, aa:bb:cc:dd:ee:ff)
kept: 127.0.0.1:8721 0.0.0.0 ::1 at 03:52:10, webview 142.0.3595.80, std::fs::write, tauri 2.9.2
ciphers: chacha20-poly1305@openssh.com, curve25519-sha256@libssh.org
";
        let out = p.redact(text);
        for gone in ["otiris", "K7Q2", "k7q2", "example.com", "192.168", "fe80", "aa:bb"] {
            assert!(!out.contains(gone), "{gone} left in:\n{out}");
        }
        for kept in [r"~\.xtermium", "~/scoop/apps", "<computer>:0", "user <user>", "<email>", "<ip>:8721", "127.0.0.1:8721", "0.0.0.0", "::1", "03:52:10", "142.0.3595.80", "std::fs::write", "2.9.2", "chacha20-poly1305@openssh.com", "curve25519-sha256@libssh.org"] {
            assert!(out.contains(kept), "{kept} missing from:\n{out}");
        }
    }

    /// The bundle's .zip holds each file whole under its name, and its directory points at them.
    #[test]
    fn bundle_zip_holds_the_files() {
        let files = vec![("about.txt", "xtermium 0.7.0\n".to_string()), ("settings.json", "{}".to_string())];
        let when = jiff::civil::date(2026, 11, 4).at(3, 52, 10, 0);
        let z = zip(&files, when);
        // For a look with another tool: XTERMIUM_DUMP_ZIP=<path> cargo test bundle_zip.
        if let Ok(path) = std::env::var("XTERMIUM_DUMP_ZIP") {
            std::fs::write(path, &z).unwrap();
        }
        let u16_at = |i: usize| u16::from_le_bytes([z[i], z[i + 1]]) as usize;
        let u32_at = |i: usize| u32::from_le_bytes(z[i..i + 4].try_into().unwrap()) as usize;
        let end = z.len() - 22;
        assert_eq!(u32_at(end), 0x06054b50);
        assert_eq!(u16_at(end + 10), 2, "two entries");
        let mut at = u32_at(end + 16);
        for (name, text) in &files {
            assert_eq!(u32_at(at), 0x02014b50);
            let (name_len, local) = (u16_at(at + 28), u32_at(at + 42));
            assert_eq!(&z[at + 46..at + 46 + name_len], name.as_bytes());
            assert_eq!(u32_at(local), 0x04034b50);
            assert_eq!((u16_at(local + 10), u16_at(local + 12)), (3 << 11 | 52 << 5 | 5, 46 << 9 | 11 << 5 | 4), "dated 2026-11-04 03:52:10");
            let size = u32_at(local + 18);
            let data = &z[local + 30 + name_len..local + 30 + name_len + size];
            assert_eq!(data, text.as_bytes());
            assert_eq!(u32_at(local + 14), crc32fast::hash(data) as usize);
            at += 46 + name_len;
        }
    }
}
