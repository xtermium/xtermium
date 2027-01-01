//! One xtermium per data folder (config::dir): two would overwrite each other's sessions and
//! settings. A second start asks the running one to show its window, or to open another (Settings ›
//! General, wins.rs), then quits. Copies with a
//! data folder of their own (`XTERMIUM_HOME`: portable installs, tests) run side by side.
//!
//! The running one holds `instance.lock` and listens on a local port for "show", which may carry
//! a folder to open a local shell in ("Open in xtermium", explorer.rs). `instance.port` holds the
//! port and, on the next line, a random secret made at each start: a message is the secret, a
//! line break, "show", then a line break and the folder. One without the secret is dropped
//! unanswered, so another user of this computer, who can reach 127.0.0.1 but not this user's
//! data folder (config::private), can't open shells here.
//!
//! "automation" in place of "show" is answered with the automation server's port and token, for the
//! command line (cli.rs) where no keychain has the key, on a computer without one or with Seal on (seal.rs): it
//! can't read the settings itself there.

use crate::shield::Secret;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use zeroize::Zeroizing;

/// This run's claim on its data folder, held until it exits.
pub struct Instance {
    _lock: Option<File>,
}

/// The claim, or None when another xtermium already runs on this data folder (it has been asked
/// to show itself, and to open a shell in `here`). A lock that can't be made at all (a read-only
/// folder) doesn't stop xtermium.
pub fn claim(here: Option<&str>) -> Option<Instance> {
    claim_in(&crate::config::dir(), here)
}

pub fn claim_in(dir: &Path, here: Option<&str>) -> Option<Instance> {
    let _ = crate::config::private(dir);
    // Not truncated: whoever holds it may be writing it.
    let Ok(lock) = File::options().create(true).truncate(false).write(true).open(dir.join("instance.lock")) else {
        return Some(Instance { _lock: None });
    };
    // More than once: another profile looking whether this one is open (`running`) holds it a moment.
    for _ in 0..5 {
        if lock.try_lock().is_ok() {
            // The last run's: its port may be another program's by now, and this run writes its own.
            let _ = std::fs::remove_file(port_file(dir));
            return Some(Instance { _lock: Some(lock) });
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = wake(&port_file(dir), here);
    None
}

/// Whether an xtermium runs on this data folder. Makes nothing there.
pub fn running(dir: &Path) -> bool {
    File::options()
        .write(true)
        .open(dir.join("instance.lock"))
        .is_ok_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
}

/// Brings the window of the xtermium on `dir` forward, if one runs there. By an empty folder to open:
/// that only shows a window, also where another start means a new one (`listen`).
pub fn show(dir: &Path) -> bool {
    running(dir) && wake(&port_file(dir), Some("")).is_ok()
}

fn port_file(dir: &Path) -> PathBuf {
    dir.join("instance.port")
}

/// A connection to the running one, and the secret it wants first.
fn reach(port_file: &Path) -> std::io::Result<(TcpStream, String)> {
    let text = std::fs::read_to_string(port_file)?;
    let (port, secret) = text.split_once('\n').unwrap_or((&text, ""));
    let port: u16 = port.trim().parse().map_err(std::io::Error::other)?;
    Ok((TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2))?, secret.trim().into()))
}

/// The port and token of the automation server of the xtermium on `dir` ("" while it is off). None when none
/// runs there, it is locked or sealed since it started, or its key is in a keychain, where the command line finds them by itself.
pub fn automation(dir: &Path) -> Option<(u16, Secret)> {
    let (mut s, secret) = reach(&port_file(dir)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    s.write_all(format!("{secret}\nautomation").as_bytes()).ok()?;
    s.shutdown(std::net::Shutdown::Write).ok()?;
    let mut said = String::new();
    s.take(1024).read_to_string(&mut said).ok()?;
    let (port, token) = said.split_once('\n')?;
    Some((port.parse().ok()?, token.into()))
}

/// The port the automation server of the xtermium on `dir` listens on, 0 for none. None from a
/// version that can't say: it closes without an answer. An error when it can't be asked (yet).
pub fn listening(dir: &Path) -> std::io::Result<Option<u16>> {
    let (mut s, secret) = reach(&port_file(dir))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.write_all(format!("{secret}\nlistening").as_bytes())?;
    s.shutdown(std::net::Shutdown::Write)?;
    let mut said = String::new();
    s.take(16).read_to_string(&mut said)?;
    if said.is_empty() { Ok(None) } else { said.parse().map(Some).map_err(std::io::Error::other) }
}

/// Asks the running one to show its window (and open a shell in `here`).
fn wake(port_file: &Path, here: Option<&str>) -> std::io::Result<()> {
    let (mut s, secret) = reach(port_file)?;
    // Windows lets only the program in front give the keyboard away: this one was just clicked or
    // started, so it passes that on to the one it wakes.
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    match here {
        Some(dir) => s.write_all(format!("{secret}\nshow\n{dir}").as_bytes()),
        None => s.write_all(format!("{secret}\nshow").as_bytes()),
    }
}

/// A local shell starting in `dir`, named after the folder.
pub fn shell_in(dir: &str) -> crate::Session {
    let path = Path::new(dir);
    let name = path.file_name().map_or_else(|| dir.to_string(), |n| n.to_string_lossy().to_string());
    crate::Session::new(&name, "", crate::Kind::Shell { program: Default::default(), dir: dir.into() })
}

/// Shows the window when another start asks (on its own thread, for the life of the app), and
/// opens the shell it asks for.
pub fn listen(handle: AppHandle) {
    let app = handle.clone();
    let automation = move || {
        if !crate::config::no_keychain() && !crate::seal::on() {
            return None;
        }
        let app = app.state::<crate::App>();
        let s = app.settings.lock().unwrap();
        // None until the settings are read, which make one.
        if s.automation_token.is_empty() {
            return None;
        }
        Some((s.automation_port, if s.automation { s.automation_token.clone() } else { Secret::default() }))
    };
    let listening = || crate::automation::ENDPOINT.lock().unwrap().as_ref().map_or(0, |(port, _)| *port);
    serve(&crate::config::dir(), automation, listening, move |here| {
        // Settings › General: another start is another window, unless it brings a folder.
        if here.is_none() && handle.state::<crate::App>().settings.lock().unwrap().start_new_window {
            let h = handle.clone();
            tauri::async_runtime::spawn(async move { crate::wins::open(&h).await });
            return;
        }
        let label = crate::wins::show(&handle);
        if let Some(dir) = here.filter(|d| Path::new(d).is_dir()) {
            let _ = handle.emit_to(&label, "open-here", shell_in(&dir));
        }
    });
}

pub(crate) fn serve(
    dir: &Path,
    automation: impl Fn() -> Option<(u16, Secret)> + Send + 'static,
    listening: impl Fn() -> u16 + Send + 'static,
    show: impl Fn(Option<String>) + Send + 'static,
) {
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else { return };
    let Ok(addr) = listener.local_addr() else { return };
    let secret = crate::vault::hex(&crate::vault::random::<32>());
    if std::fs::write(port_file(dir), format!("{}\n{secret}", addr.port())).is_err() {
        return;
    }
    let want = format!("{secret}\n");
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = Vec::new();
            let _ = (&mut s).take(64 * 1024).read_to_end(&mut buf);
            // Compared in constant time, so the answer's timing doesn't give the secret away.
            if let Some((head, rest)) = buf.split_at_checked(want.len())
                && crate::automation::same(head, want.as_bytes())
            {
                if rest == b"automation" {
                    if let Some((port, token)) = automation() {
                        let _ = s.write_all(
                            Zeroizing::new(format!("{port}\n{}", token.open().unwrap_or_default().as_str())).as_bytes(),
                        );
                    }
                } else if rest == b"listening" {
                    let _ = s.write_all(listening().to_string().as_bytes());
                } else if let Some(rest) = rest.strip_prefix(b"show") {
                    show(rest.strip_prefix(b"\n").map(|d| String::from_utf8_lossy(d).to_string()));
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    #[test]
    fn second_start_wakes_the_first() {
        let dir = std::env::temp_dir().join(format!("xtermium-instance-test-{}", std::process::id()));
        let first = claim_in(&dir, None).expect("the first start runs");
        let shown = Arc::new(AtomicBool::new(false));
        let asked = Arc::new(std::sync::Mutex::new(None));
        let (s2, a2) = (shown.clone(), asked.clone());
        let server = Arc::new(std::sync::Mutex::new(None));
        let s3 = server.clone();
        serve(&dir, move || s3.lock().unwrap().clone(), || 0, move |here| {
            *a2.lock().unwrap() = here;
            s2.store(true, Relaxed);
        });
        let wait = |shown: &AtomicBool| {
            for _ in 0..50 {
                if shown.load(Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            shown.swap(false, Relaxed)
        };
        // Someone else on this computer finds the port but not the secret: nothing happens.
        let port = std::fs::read_to_string(port_file(&dir)).unwrap().lines().next().unwrap().to_string();
        let forged = dir.join("forged.port");
        for file in [format!("{port}\nnot-the-secret"), port.clone()] {
            std::fs::write(&forged, file).unwrap();
            wake(&forged, Some("/tmp")).unwrap();
            assert!(!wait(&shown), "a message without the secret is dropped");
        }
        // The command line's question, where no keychain has the key.
        assert_eq!(automation(&dir), None, "locked, or a keychain has it");
        *server.lock().unwrap() = Some((8721, "token".into()));
        assert_eq!(automation(&dir), Some((8721, "token".into())));
        std::fs::write(dir.join("instance.port.kept"), std::fs::read(port_file(&dir)).unwrap()).unwrap();
        std::fs::write(port_file(&dir), format!("{port}\nnot-the-secret")).unwrap();
        assert_eq!(automation(&dir), None, "not told without the secret");
        std::fs::rename(dir.join("instance.port.kept"), port_file(&dir)).unwrap();
        assert!(!wait(&shown), "and no window comes forward for it");
        assert!(claim_in(&dir, None).is_none(), "a second start on the same folder doesn't run");
        assert!(wait(&shown), "the first one was asked to show itself");
        assert_eq!(*asked.lock().unwrap(), None);
        assert!(claim_in(&dir, Some(r"C:\Users\me\proj")).is_none());
        assert!(wait(&shown), "and again, with a folder");
        assert_eq!(asked.lock().unwrap().as_deref(), Some(r"C:\Users\me\proj"), "the folder came along");
        drop(first);
        assert!(port_file(&dir).exists());
        assert!(claim_in(&dir, None).is_some(), "once it's gone, the next start runs");
        assert!(!port_file(&dir).exists(), "the last run's port is nobody to ask");
        let _ = std::fs::remove_dir_all(dir);
    }
}
