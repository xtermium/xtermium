//! xtermium updating itself (Settings › About): downloads the new version for this system, checks
//! its signature, and puts it in place on the person's word. Never by itself, and not at all where
//! something else keeps xtermium up to date (`found_by`): a package manager would no longer know
//! what is installed, so there the page gives its command instead.
//!
//! A download runs only when it was signed with the project's private key, which the release
//! workflows hold (the secret `TAURI_SIGNING_PRIVATE_KEY`); the public one is `pubkey` in tauri.conf.json.
//! While that's empty there is no updater, and the page offers the download, as ever. The signature
//! also names the version it was made for (`requireSignedVersion`), so an older release can't be
//! passed off as a new one.

use crate::{Res, support};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Who keeps this copy of xtermium up to date.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "lowercase", tag = "by")]
pub enum Keeper {
    /// xtermium can, here.
    Own,
    /// A package manager: its name, and the command that updates xtermium.
    Manager { name: &'static str, command: String },
    /// Nobody: a portable copy, or a package installed by hand. There is the download.
    Person,
}

/// What tells them apart, looked up once.
struct Signs<'a> {
    os: &'a str,
    /// xtermium's own program.
    exe: &'a str,
    nightly: bool,
    /// Whether there is something at this path.
    there: &'a dyn Fn(&str) -> bool,
    /// The AppImage this runs from.
    appimage: Option<String>,
    choco: Option<String>,
    /// Whether this runs in a Flatpak sandbox.
    flatpak: bool,
    program_files: Option<String>,
}

fn found_by(s: &Signs) -> Keeper {
    let there = s.there;
    let dir = s.exe.rsplit_once(['\\', '/']).map_or("", |(d, _)| d);
    let name = if s.nightly { "xtermium-nightly" } else { "xtermium" };
    let manager = |name, command: String| Keeper::Manager { name, command };
    if s.flatpak {
        return manager("Flatpak", crate::flatpak::update_command());
    }
    match s.os {
        "windows" => {
            // Scoop leaves its manifest beside the program.
            if there(&format!("{dir}\\install.json")) && there(&format!("{dir}\\manifest.json")) {
                return manager("Scoop", format!("scoop update {name}"));
            }
            if s.choco.as_ref().is_some_and(|c| there(&format!("{c}\\lib\\xtermium"))) {
                return manager("Chocolatey", "choco upgrade xtermium".into());
            }
            // Put there by one of the installers; a portable copy is in a folder of the person's own.
            let installed = there(&format!("{dir}\\uninstall.exe")) || s.program_files.as_ref().is_some_and(|p| dir.to_lowercase().starts_with(&p.to_lowercase()));
            if installed { Keeper::Own } else { Keeper::Person }
        }
        "macos" => {
            let cask = if s.nightly { "xtermium@nightly" } else { "xtermium" };
            if ["/opt/homebrew", "/usr/local"].iter().any(|b| there(&format!("{b}/Caskroom/{cask}"))) {
                return manager("Homebrew", format!("brew upgrade --cask {cask}"));
            }
            // Run from the disk image it came in, it can't be replaced.
            if dir.starts_with("/Volumes/") || !dir.contains(".app/") { Keeper::Person } else { Keeper::Own }
        }
        _ => match &s.appimage {
            Some(_) => Keeper::Own,
            None if there("/etc/arch-release") => manager("pacman", format!("yay -Syu {name}-bin")),
            // Only with our repository does the system's own updater bring the next version.
            None if there("/etc/apt/sources.list.d/xtermium.sources") => manager("apt", format!("sudo apt update && sudo apt install --only-upgrade {name}")),
            None if there("/etc/yum.repos.d/xtermium.repo") => manager("dnf", format!("sudo dnf upgrade {name}")),
            None if there("/etc/zypp/repos.d/xtermium.repo") => manager("zypper", format!("sudo zypper update {name}")),
            None => Keeper::Person,
        },
    }
}

/// Debug builds take another key and place to look from the environment, to try this out.
fn set(name: &str) -> Option<String> {
    if cfg!(debug_assertions) { std::env::var(name).ok().filter(|v| !v.is_empty()) } else { None }
}

/// The public key downloads are checked against; "" while the project has none.
fn key(handle: &AppHandle) -> String {
    set("XTERMIUM_UPDATE_KEY").unwrap_or_else(|| handle.config().plugins.0.get("updater").and_then(|u| u["pubkey"].as_str()).unwrap_or_default().into())
}

pub fn keeper(handle: &AppHandle) -> Keeper {
    let exe = std::env::current_exe().unwrap_or_default();
    let found = found_by(&Signs {
        os: std::env::consts::OS,
        exe: &exe.to_string_lossy(),
        nightly: !support::nightly().is_empty(),
        there: &|p| Path::new(p).exists(),
        appimage: std::env::var("APPIMAGE").ok(),
        choco: std::env::var("ChocolateyInstall").ok(),
        flatpak: crate::flatpak::inside(),
        program_files: std::env::var("ProgramFiles").ok(),
    });
    match found {
        Keeper::Person if set("XTERMIUM_UPDATE_URL").is_some() => Keeper::Own,
        Keeper::Own if key(handle).is_empty() => Keeper::Person,
        k => k,
    }
}

/// The update found, and once it's downloaded, all of it.
static FOUND: Mutex<Option<(Update, Vec<u8>)>> = Mutex::new(None);

#[derive(Serialize, Clone)]
struct Progress {
    done: u64,
    /// How much there is; 0 while that isn't known.
    total: u64,
}

/// Downloads the new version and checks its signature; the windows hear how far it is
/// (`update-progress`). Nothing changes until `update_install`. Its version.
#[tauri::command]
pub async fn update_download(handle: AppHandle) -> Res<String> {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Ok(_one) = ONE.try_lock() else { return Err("It's being downloaded already.".into()) };
    if keeper(&handle) != Keeper::Own {
        return Err("This copy of xtermium isn't one that updates itself.".into());
    }
    let nightly = support::nightly();
    let from = match set("XTERMIUM_UPDATE_URL") {
        Some(url) => url,
        None if nightly.is_empty() => "https://github.com/xtermium/xtermium/releases/latest/download/latest.json".into(),
        None => "https://github.com/xtermium/xtermium/releases/download/nightly/latest.json".into(),
    };
    let url = from.parse().map_err(|_| format!("not an address: {from}"))?;
    let mut builder = handle.updater_builder().pubkey(key(&handle)).endpoints(vec![url]).map_err(|e| e.to_string())?;
    if !nightly.is_empty() {
        // Nightly builds all have the last release's version: another commit is a later night's
        // (`support::is_latest_nightly`).
        builder = builder.version_comparator(move |_, new| !support::is_latest_nightly(&new.notes.unwrap_or_default(), nightly, std::env::consts::OS));
    }
    let found = builder.build().map_err(|e| e.to_string())?.check().await.map_err(|e| match e {
        // After a release, until a nightly gets a Mac to build on (scripts/updater.mjs).
        tauri_plugin_updater::Error::TargetsNotFound(_) => "There is no build of the new version for this system yet.".into(),
        e => e.to_string(),
    })?;
    let update = found.ok_or("There is no newer version.")?;
    let (mut done, mut told) = (0u64, std::time::Instant::now());
    let bytes = update
        .download(
            |n, total| {
                done += n as u64;
                if told.elapsed().as_millis() > 100 {
                    told = std::time::Instant::now();
                    let _ = handle.emit("update-progress", Progress { done, total: total.unwrap_or(0) });
                }
            },
            || {},
        )
        .await
        .map_err(|e| format!("The download isn't one to trust, or didn't finish: {e}"))?;
    let version = update.version.clone();
    *FOUND.lock().unwrap() = Some((update, bytes));
    Ok(version)
}

/// Puts the downloaded version in place and starts it. Every session ends with this one, as on any exit;
/// on Windows the installer takes over from here.
#[tauri::command]
pub async fn update_install(handle: AppHandle) -> Res<()> {
    // The restart would lose them, and nothing after this asks.
    if crate::unsaved_in(&handle, None).is_some() {
        return Err("Save the files you have open in editor tabs first.".into());
    }
    // They run the program that is being replaced, also with their windows closed (in the tray).
    let open = crate::profiles::others_open();
    if !open.is_empty() {
        return Err(format!("Other profiles are still running: {}. Closing the window can leave one in the tray: choose Exit in its tray menu first.", open.join(", ")));
    }
    let Some((update, bytes)) = FOUND.lock().unwrap().take() else { return Err("Download it first.".into()) };
    crate::agent_log::flush();
    crate::coop_log::flush();
    crate::profiles::reopen(true);
    if let Err(e) = update.install(&bytes) {
        crate::profiles::reopen(false);
        // Kept, to try again.
        *FOUND.lock().unwrap() = Some((update, bytes));
        return Err(e.to_string());
    }
    // The restart goes by no `Exit` event (main.rs), so the notes of pages being drawn are cleared here.
    crate::preview::drawing_quit();
    handle.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A package manager's copy is never replaced from inside, and a copy nobody installed isn't either.
    #[test]
    fn who_keeps_it_up_to_date() {
        fn who(os: &str, exe: &str, files: &[&str], nightly: bool, appimage: Option<&str>) -> Keeper {
            found_by(&Signs {
                os,
                exe,
                nightly,
                there: &|p| files.contains(&p),
                appimage: appimage.map(String::from),
                choco: Some(r"C:\ProgramData\chocolatey".into()),
                flatpak: exe.starts_with("/app/"),
                program_files: Some(r"C:\Program Files".into()),
            })
        }
        let by = |k: Keeper| match k {
            Keeper::Manager { name, command } => format!("{name}: {command}"),
            k => format!("{k:?}"),
        };
        let scoop = r"C:\Users\me\scoop\apps\xtermium-nightly\current";
        assert_eq!(by(who("windows", &format!(r"{scoop}\xtermium.exe"), &[&format!(r"{scoop}\install.json"), &format!(r"{scoop}\manifest.json")], true, None)), "Scoop: scoop update xtermium-nightly");
        assert_eq!(by(who("windows", r"C:\Program Files\xtermium\xtermium.exe", &[r"C:\ProgramData\chocolatey\lib\xtermium"], false, None)), "Chocolatey: choco upgrade xtermium");
        assert_eq!(who("windows", r"C:\Program Files\xtermium\xtermium.exe", &[], false, None), Keeper::Own, "the MSI's");
        let user = r"C:\Users\me\AppData\Local\xtermium";
        assert_eq!(who("windows", &format!(r"{user}\xtermium.exe"), &[&format!(r"{user}\uninstall.exe")], false, None), Keeper::Own, "the setup's");
        assert_eq!(who("windows", r"D:\tools\xtermium\xtermium.exe", &[], false, None), Keeper::Person, "a portable copy");
        let app = "/Applications/xtermium.app/Contents/MacOS/xtermium";
        assert_eq!(who("macos", app, &[], false, None), Keeper::Own);
        assert_eq!(by(who("macos", app, &["/opt/homebrew/Caskroom/xtermium@nightly"], true, None)), "Homebrew: brew upgrade --cask xtermium@nightly");
        assert_eq!(who("macos", "/Volumes/xtermium/xtermium.app/Contents/MacOS/xtermium", &[], false, None), Keeper::Person);
        assert_eq!(who("linux", "/tmp/.mount_x/usr/bin/xtermium", &["/etc/arch-release"], false, Some("/home/me/xtermium.AppImage")), Keeper::Own);
        assert_eq!(by(who("linux", "/usr/bin/xtermium", &["/etc/arch-release"], false, None)), "pacman: yay -Syu xtermium-bin");
        assert_eq!(by(who("linux", "/usr/bin/xtermium", &["/etc/yum.repos.d/xtermium.repo"], false, None)), "dnf: sudo dnf upgrade xtermium");
        assert_eq!(who("linux", "/usr/bin/xtermium", &[], false, None), Keeper::Person, "a .deb installed by hand");
        assert_eq!(by(who("linux", "/app/bin/xtermium", &[], false, None)), "Flatpak: flatpak update com.xtermium.XTermium", "never replaced from inside");
    }
}
