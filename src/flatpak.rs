//! xtermium inside a Flatpak sandbox. The sandbox holds only what the app brings, so a shell, an
//! agent's command (claude, codex…), docker, `code` and the login shell's environment can't be
//! started from it: they are the person's, on the computer outside. Each goes through
//! `flatpak-spawn --host` (the permission `org.freedesktop.Flatpak`): `on_host` for a
//! `std::process::Command`, `on_host_pty` for a terminal's. Both hand the program back as it was
//! outside a Flatpak, so every start passes them and no caller asks where it runs. What belongs to
//! xtermium itself (the RDP helper, another profile) is started inside, as ever.
//!
//! The host program gets the environment its caller set, nothing of the sandbox's own (its PATH,
//! XDG_DATA_DIRS…), and in a file, not on the command line: a token or an API key would show to
//! everyone in `ps`. The file is read and removed by the host's `sh` before the program starts.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

/// Whether this runs in a Flatpak sandbox: the file Flatpak puts at its root, or the app id it sets.
pub fn inside() -> bool {
    static INSIDE: LazyLock<bool> = LazyLock::new(|| {
        cfg!(target_os = "linux") && (Path::new("/.flatpak-info").exists() || std::env::var_os("FLATPAK_ID").is_some_and(|v| !v.is_empty()))
    });
    *INSIDE
}

/// The app's id, the name of its Flatpak.
fn id() -> String {
    std::env::var("FLATPAK_ID").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "com.xtermium.XTermium".into())
}

/// What the person sees xtermium update with.
pub fn update_command() -> String {
    format!("flatpak update {}", id())
}

/// Of xtermium's own environment, what programs on the host get too: where its data is, which profile
/// it is, and the colours a terminal there may use.
const PASSED: [&str; 3] = ["XTERMIUM_HOME", "XTERMIUM_PROFILE", "COLORTERM"];

/// What the host's `sh` runs: the file named first (the environment, below) is opened and removed before
/// it is read, so nothing the environment holds (a PATH without `rm`, a variable named like ours) can keep it
/// there; the person's own shell is the SHELL (as `portable-pty` says it), and what follows is started, the
/// shell itself as a login shell when nothing does. Its own variables start with `__xt_`, which the
/// environment never sets (`env_lines`).
const RUN: &str = r#"__xt_f=$1; shift
__xt_s=$(getent passwd "$(id -u)" | cut -d: -f7); [ -x "$__xt_s" ] || __xt_s=/bin/sh
set -a; SHELL=$__xt_s
[ -z "$__xt_f" ] || { exec 9<"$__xt_f"; rm -f "$__xt_f"; . /dev/fd/9; exec 9<&-; }
set +a
[ $# -gt 0 ] || set -- "$__xt_s" -l
exec "$@""#;

/// The environment as lines for `sh`: each variable set, or unset for None, then the folder with the
/// `xtermium` command (`shim`) in front of the PATH. A name `sh` can't have, or one of the script's own, is left out.
fn env_lines(env: &[(String, Option<String>)], shim: Option<&Path>) -> String {
    let quote = |v: &str| format!("'{}'", v.replace('\'', r"'\''"));
    let mut text = String::new();
    for (k, v) in env.iter().filter(|(k, _)| !k.starts_with(|c: char| c.is_ascii_digit()) && !k.is_empty() && !k.starts_with("__xt_") && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
        match v {
            Some(v) => text += &format!("{k}={}\n", quote(v)),
            None => text += &format!("unset {k}\n"),
        }
    }
    if let Some(dir) = shim {
        text += &format!("PATH={}:\"$PATH\"\n", quote(&dir.display().to_string()));
    }
    text
}

/// The command line that runs `argv` on the host (the person's shell when it is empty), in `dir`, with the
/// environment in `file`. `--watch-bus`: the program ends with this process, whichever way that goes.
fn host_argv(argv: &[String], file: &Path, dir: Option<&Path>) -> Vec<String> {
    let mut line: Vec<String> = ["flatpak-spawn", "--host", "--watch-bus"].map(String::from).into();
    line.extend(dir.map(|d| format!("--directory={}", d.display())));
    line.extend(["--", "sh", "-c", RUN, "sh"].map(String::from));
    line.push(file.display().to_string());
    line.extend(argv.iter().cloned());
    line
}

/// A folder both the sandbox and the host read, and in memory: Flatpak shares the app's own one of the
/// runtime folder; the data folder's when there is none.
pub fn shared_dir() -> Option<PathBuf> {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(|r| PathBuf::from(r).join("app").join(id())).filter(|d| d.is_dir());
    run.or_else(|| crate::config::temp().map(Path::to_path_buf))
}

/// This run's name for files it shares: its pid, and in a Flatpak the instance's id too, since every sandbox
/// sees itself as a tiny pid and two (a nightly beside a stable, another profile) share the folders.
pub fn run_name() -> String {
    let pid = std::process::id();
    let info = if inside() { std::fs::read_to_string("/.flatpak-info").unwrap_or_default() } else { String::new() };
    field(&info, "instance-id").map_or_else(|| pid.to_string(), |i| format!("{pid}-{i}"))
}

/// Writes the environment for the host's `sh`, for its eyes alone; its path. A name already taken (a file
/// left by a start that failed) is skipped.
fn write_env(text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = shared_dir().ok_or_else(|| std::io::Error::other("there is no folder the host can read"))?;
    loop {
        let file = dir.join(format!("env-{}-{}", run_name(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        match open.open(&file) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(text.as_bytes()) {
                    let _ = std::fs::remove_file(&file);
                    return Err(e);
                }
                return Ok(file);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Removes environment files a start left behind (the host's `sh` takes one within moments, so an old one
/// means `flatpak-spawn` never ran it). At start, with `config::sweep_temp`.
pub fn sweep() {
    let Some(dir) = shared_dir() else { return };
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() > 60);
        if old && e.file_name().to_string_lossy().starts_with("env-") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// `argv` as a command line for the host, with what it needs: `env` over what xtermium passes on.
fn host_command(argv: &[String], env: &[(String, Option<String>)], dir: Option<&Path>) -> std::io::Result<Vec<String>> {
    let passed = PASSED.iter().filter(|k| !env.iter().any(|(n, _)| n == *k)).filter_map(|k| Some((k.to_string(), Some(std::env::var(k).ok()?))));
    let all: Vec<_> = passed.chain(env.iter().cloned()).collect();
    let file = write_env(&env_lines(&all, shim().as_deref()))?;
    Ok(host_argv(argv, &file, dir))
}

/// `cmd` as it runs on the host, when xtermium is in a Flatpak: its program, arguments, working folder and the
/// variables it was given (or told to lose). What isn't read from a `Command` (its input and output, what runs
/// before it starts) is the caller's to set on the result.
pub fn on_host(cmd: Command) -> std::io::Result<Command> {
    if !inside() {
        return Ok(cmd);
    }
    let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
    let argv: Vec<String> = std::iter::once(cmd.get_program()).chain(cmd.get_args()).map(text).collect();
    let env: Vec<_> = cmd.get_envs().map(|(k, v)| (text(k), v.map(text))).collect();
    let line = host_command(&argv, &env, cmd.get_current_dir())?;
    let mut host = Command::new(&line[0]);
    host.args(&line[1..]);
    Ok(host)
}

/// `on_host` for a program on a pseudo-terminal. `flatpak-spawn` itself must not take the terminal as
/// its own (the pty library's default): the host's `sh` then can't, and nothing tells the program on
/// the host of a resize. Without it the program is the terminal's session leader, so Ctrl+C,
/// Ctrl+Z, a resize and closing the tab reach it as they would anywhere.
pub fn on_host_pty(cmd: portable_pty::CommandBuilder) -> std::io::Result<portable_pty::CommandBuilder> {
    if !inside() {
        return Ok(cmd);
    }
    let argv: Vec<String> = cmd.get_argv().iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let env: Vec<_> = cmd.iter_extra_env_as_str().map(|(k, v)| (k.to_string(), Some(v.to_string()))).collect();
    let dir = cmd.get_cwd().map(PathBuf::from);
    let line = host_command(&argv, &env, dir.as_deref())?;
    let mut host = portable_pty::CommandBuilder::new(&line[0]);
    host.args(&line[1..]);
    host.set_controlling_tty(false);
    Ok(host)
}

/// A `key=` line of the `[Instance]` section of Flatpak's info file.
fn field<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    let section = info.split("\n[").find(|s| s.trim_start_matches('[').starts_with("Instance]"))?;
    section.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).filter(|b| !b.is_empty())
}

/// The `branch` Flatpak says this copy is (`stable`, `nightly`).
fn branch(info: &str) -> Option<&str> {
    field(info, "branch")
}

/// The `xtermium` command for the host, which has none: it runs this Flatpak's, taking along the profile
/// and data folder. An agent's own command there (`xtermium tabs`) reaches the app through it.
fn shim_text(app: &str, branch: Option<&str>) -> String {
    let branch = branch.map(|b| format!(" --branch={b}")).unwrap_or_default();
    format!(
        "#!/bin/sh\n\
         # Written by xtermium, which runs in a Flatpak: this starts its command there.\n\
         set -- {app} \"$@\"\n\
         for v in XTERMIUM_HOME XTERMIUM_PROFILE; do\n  eval \"x=\\${{$v-}}\"\n  [ -z \"$x\" ] || set -- \"--env=$v=$x\" \"$@\"\ndone\n\
         exec flatpak run{branch} \"$@\"\n"
    )
}

/// The folder that holds the `xtermium` command (`shim_text`), written when it is missing or out of date.
fn shim() -> Option<PathBuf> {
    static SHIM: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        let dir = crate::config::dir().join("bin");
        let file = dir.join("xtermium");
        let info = std::fs::read_to_string("/.flatpak-info").unwrap_or_default();
        let text = shim_text(&id(), branch(&info));
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
            std::fs::create_dir_all(&dir).ok()?;
            std::fs::write(&file, text).ok()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).ok()?;
            }
        }
        Some(dir)
    });
    SHIM.clone()
}

/// Start at sign-in, as Flatpak's own portal does it: a desktop entry in the person's autostart folder that runs this
/// Flatpak. The plugin's would name the program inside the sandbox, which the host doesn't have.
pub fn autostart(on: bool) -> Result<(), String> {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()).ok_or("there is no home folder")?;
    let dir = home.join(".config").join("autostart");
    let file = dir.join(format!("{}.desktop", id()));
    if !on {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let info = std::fs::read_to_string("/.flatpak-info").unwrap_or_default();
    let branch = branch(&info).map(|b| format!(" --branch={b}")).unwrap_or_default();
    let app = id();
    let text = format!("[Desktop Entry]\nType=Application\nName=xtermium\nExec=flatpak run{branch} {app}\nX-Flatpak={app}\nStartupNotify=false\nTerminal=false\n");
    std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(file, text)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(l: &[&str]) -> Vec<String> {
        l.iter().map(|x| x.to_string()).collect()
    }

    /// The environment goes to `sh` as lines whatever the values hold, and never on the command line.
    #[test]
    fn the_environment_is_quoted_for_sh() {
        let env = vec![("A".to_string(), Some("it's $HOME `x`\nnext".to_string())), ("B".into(), None), ("bad name".into(), Some("1".into())), ("1X".into(), Some("1".into()))];
        assert_eq!(env_lines(&env, Some(Path::new("/h/.xtermium/bin"))), "A='it'\\''s $HOME `x`\nnext'\nunset B\nPATH='/h/.xtermium/bin':\"$PATH\"\n");
        assert_eq!(env_lines(&[], None), "");
        let line = host_argv(&s(&["claude", "--model", "x"]), Path::new("/run/user/1000/app/id/env-1-0"), Some(Path::new("/home/me/work")));
        assert_eq!(&line[..5], ["flatpak-spawn", "--host", "--watch-bus", "--directory=/home/me/work", "--"]);
        assert_eq!(&line[5..7], ["sh", "-c"]);
        assert_eq!(&line[8..], ["sh", "/run/user/1000/app/id/env-1-0", "claude", "--model", "x"]);
        assert!(host_argv(&[], Path::new("f"), None).iter().all(|a| !a.starts_with("--directory")));
    }

    /// The host's `sh` reads the environment and removes the file, sets the shell, and runs what follows.
    #[cfg(unix)]
    #[test]
    fn the_host_script_reads_the_environment_and_runs_the_program() {
        let dir = std::env::temp_dir().join(format!("xtermium-flatpak-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("env");
        let env = vec![("XT_A".to_string(), Some("a b'c".to_string())), ("XT_GONE".into(), None)];
        std::fs::write(&file, env_lines(&env, None)).unwrap();
        let run = |args: &[&str]| {
            let out = Command::new("sh").args(["-c", RUN, "sh"]).arg(&file).args(args).env("XT_GONE", "still here").output().unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        assert_eq!(run(&["sh", "-c", "echo \"$XT_A|${XT_GONE-none}|$SHELL\""]).split('|').take(2).collect::<Vec<_>>(), ["a b'c", "none"]);
        assert!(!file.exists(), "the file is read once");
        // Nothing to run: a login shell, which ends at once on an empty input.
        let shell = Command::new("sh").args(["-c", RUN, "sh", ""]).stdin(std::process::Stdio::null()).status().unwrap();
        assert!(shell.success());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_branch_and_the_xtermium_command() {
        let info = "[Application]\nname=com.xtermium.XTermium\nruntime=runtime/org.gnome.Platform/x86_64/51\n\n[Instance]\ninstance-id=1\nbranch=nightly\narch=x86_64\n";
        assert_eq!(branch(info), Some("nightly"));
        assert_eq!(branch("[Application]\nbranch=wrong\n"), None);
        assert_eq!(branch(""), None);
        let text = shim_text("com.xtermium.XTermium", Some("nightly"));
        assert!(text.starts_with("#!/bin/sh\n") && text.contains("exec flatpak run --branch=nightly \"$@\""), "{text}");
        assert!(shim_text("x", None).contains("exec flatpak run \"$@\""));
    }

    /// Inside a Flatpak, a command and the login shell's environment come from the host (elsewhere this passes).
    #[cfg(unix)]
    #[test]
    fn a_command_runs_on_the_host() {
        if !inside() {
            return;
        }
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo \"$XT_V|$PWD|${FLATPAK_ID-none}\""]).env("XT_V", "a'b").current_dir("/tmp");
        let out = on_host(cmd).unwrap().output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "a'b|/tmp|none", "{}", String::from_utf8_lossy(&out.stderr));
        assert!(crate::support::shell_env().iter().any(|(k, _)| k == "PATH"), "the host's login shell said its PATH");
    }

    /// The whole chain on any Unix: a stand-in `flatpak-spawn` (it takes the folder and runs the rest) shows that the
    /// environment, the folder and the shell reach the program, and that the file is gone before it runs.
    #[cfg(unix)]
    #[test]
    fn the_host_chain_with_a_stand_in_for_flatpak_spawn() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("xtermium-flatpak-chain-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let spawn = dir.join("flatpak-spawn");
        std::fs::write(&spawn, "#!/bin/sh\nwhile [ \"$1\" != -- ]; do case $1 in --directory=*) cd \"${1#*=}\" || exit 1;; esac; shift; done; shift; exec \"$@\"\n").unwrap();
        std::fs::set_permissions(&spawn, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A name that is the script's own, and a PATH without `rm`, change nothing.
        let env = vec![("XT_V".to_string(), Some("a'b".to_string())), ("__xt_f".into(), Some("/nonexistent".into())), ("PATH".into(), Some("/nonexistent".into()))];
        let argv = ["/bin/sh", "-c", "echo \"$XT_V|$PWD|$__xt_f\""].map(String::from).to_vec();
        let line = host_command(&argv, &env, Some(&dir)).unwrap();
        let file = PathBuf::from(&line[line.iter().position(|a| a == "sh").unwrap() + 4]);
        assert!(file.exists());
        let out = Command::new(&spawn).args(&line[1..]).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert_eq!(said.lines().next(), Some(format!("a'b|{}|", std::fs::canonicalize(&dir).unwrap().display()).as_str()), "{said} {}", String::from_utf8_lossy(&out.stderr));
        assert!(!file.exists(), "removed before the program ran");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Outside a Flatpak a command is what it was.
    #[test]
    fn a_command_outside_a_flatpak_is_left_alone() {
        if inside() {
            return;
        }
        let mut cmd = Command::new("docker");
        cmd.args(["ps", "-a"]).env("A", "1");
        let same = on_host(cmd).unwrap();
        assert_eq!((same.get_program(), same.get_args().count()), (std::ffi::OsStr::new("docker"), 2));
        assert!(!update_command().is_empty());
    }
}
