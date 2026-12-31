//! Profiles: separate data folders on one computer, each with its own key, sessions, settings and
//! account, each run by a process of its own (instance.rs), so several are open at once.
//!
//! The base folder (`XTERMIUM_HOME`, or `~/.xtermium`) is the Default profile's data folder, as it
//! was before profiles: older versions open it and leave the rest alone. The others are in
//! `profiles/<id>/` inside it, or in a folder picked elsewhere. `profiles.toml` in the base folder
//! lists them; it's read before any key is there, so it is plain, names included.
//!
//! `xtermium --profile <name>` picks one. A process says which it is in `XTERMIUM_PROFILE` (the id),
//! so what runs in its terminals talks to it. A name nobody has is an error, never Default, and a
//! folder that isn't there (a drive unplugged) is never made anew: it would look like lost data.

use crate::{Res, config};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tauri::{AppHandle, Manager};

pub const DEFAULT: &str = "default";
/// `List::start`: the one used last.
const LAST: &str = "last";
/// The id of the profile a process runs, for the programs it starts.
const ENV: &str = "XTERMIUM_PROFILE";
/// The first automation port a new profile gets; Default has 8721.
const FIRST_PORT: u16 = 8722;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Profile {
    /// `default`, or 8 hex digits, short as Windows' paths are; kept through a rename.
    id: String,
    name: String,
    /// `#rrggbb`, or "" for none.
    #[serde(default)]
    color: String,
    /// The automation port its settings start with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    /// Its data folder when that isn't `profiles/<id>` in the base folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<PathBuf>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
struct List {
    /// The one a start without a name opens: an id, or `last`.
    start: String,
    last: String,
    /// The id of the one an update was installed from: the next start is its restart (`reopen`).
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    profile: Vec<Profile>,
}

impl Default for List {
    fn default() -> Self {
        Self { start: DEFAULT.into(), last: DEFAULT.into(), next: None, profile: vec![Profile { id: DEFAULT.into(), name: "Default".into(), ..Default::default() }] }
    }
}

fn is_id(id: &str) -> bool {
    id == DEFAULT || id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

impl List {
    fn by_id(&self, id: &str) -> Option<&Profile> {
        self.profile.iter().find(|p| p.id == id)
    }

    /// As a person names one: by its name, whatever its case, else its id.
    fn named(&self, name: &str) -> Option<&Profile> {
        let low = name.trim().to_lowercase();
        self.profile.iter().find(|p| p.name.to_lowercase() == low).or_else(|| self.by_id(&low))
    }

    /// `name` cleaned, if `id` may have it.
    fn free_name(&self, name: &str, id: &str) -> Res<String> {
        let name: String = name.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(40).collect();
        let name = name.trim_end().to_string();
        if name.is_empty() {
            return Err("Give the profile a name.".into());
        }
        // "default" always finds Default, whatever that one is called.
        if self.named(&name).is_some_and(|p| p.id != id) {
            return Err(format!("There is a profile named {name} already."));
        }
        Ok(name)
    }
}

fn file(base: &Path) -> PathBuf {
    base.join("profiles.toml")
}

/// The list; only Default while there is no file. One that can't be read is an error, so that it is
/// never written over.
fn read(base: &Path) -> Res<List> {
    let bad = |e: String| format!("The list of profiles ({}) can't be read: {e}", file(base).display());
    let text = match std::fs::read_to_string(file(base)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(List::default()),
        Err(e) => return Err(bad(e.to_string())),
    };
    let mut list: List = toml::from_str(&text).map_err(|e| bad(e.message().to_string()))?;
    // An id names a folder, so nothing else may stand there.
    if let Some(p) = list.profile.iter().find(|p| !is_id(&p.id) || p.folder.as_ref().is_some_and(|f| !f.is_absolute())) {
        return Err(bad(format!("{} isn't a profile", p.name)));
    }
    if list.by_id(DEFAULT).is_none() {
        list.profile.splice(0..0, List::default().profile);
    }
    Ok(list)
}

/// Changes the list, one process at a time.
fn change<T>(base: &Path, f: impl FnOnce(&mut List) -> Res<T>) -> Res<T> {
    let fail = |e: std::io::Error| format!("The list of profiles can't be saved: {e}");
    let lock = std::fs::File::options().create(true).truncate(false).write(true).open(base.join("profiles.lock")).map_err(fail)?;
    lock.lock().map_err(fail)?;
    let mut list = read(base)?;
    let out = f(&mut list)?;
    let text = toml::to_string_pretty(&list).map_err(|e| e.to_string())?;
    config::write_plain(&file(base), text.as_bytes()).map_err(|e| format!("The list of profiles can't be saved: {e:#}"))?;
    Ok(out)
}

fn dir_of(base: &Path, p: &Profile) -> PathBuf {
    match &p.folder {
        _ if p.id == DEFAULT => base.into(),
        Some(f) => f.clone(),
        None => base.join("profiles").join(&p.id),
    }
}

/// Whether its folder isn't there. Default's is made at the first start, so it never is missing.
fn missing(base: &Path, p: &Profile) -> bool {
    p.id != DEFAULT && !dir_of(base, p).is_dir()
}

// ---- the one this process runs ----

struct Current {
    id: String,
    dir: PathBuf,
    port: Option<u16>,
}

static CURRENT: OnceLock<Current> = OnceLock::new();

/// This process's data folder (`config::dir`).
pub fn dir() -> PathBuf {
    CURRENT.get().map_or_else(config::base, |c| c.dir.clone())
}

pub fn id() -> &'static str {
    CURRENT.get().map_or(DEFAULT, |c| &c.id)
}

/// The automation port this profile's settings start with.
pub fn port() -> u16 {
    CURRENT.get().and_then(|c| c.port).unwrap_or(8721)
}

/// Which profile a start is for: the one named, the one whose terminal it runs in (`inherited`, an id),
/// or the one set to open, with a note when that can't be and Default opens in its place. After an update,
/// the one it was installed from (`reopen`), unless another that is there is named.
fn pick(base: &Path, named: Option<&str>, inherited: Option<&str>) -> Res<(Profile, String)> {
    let there = |p: &Profile| match missing(base, p) {
        true => Err(format!("The folder of the profile {} isn't there: {}", p.name, dir_of(base, p).display())),
        false => Ok(()),
    };
    if named.is_some() || inherited.is_some_and(|i| i != DEFAULT) {
        let list = read(base)?;
        let next = || list.by_id(list.next.as_deref()?);
        let found = named.map_or_else(|| list.by_id(inherited.unwrap_or_default()), |n| list.named(n).or_else(next));
        let p = found.ok_or_else(|| {
            let all: Vec<&str> = list.profile.iter().map(|p| p.name.as_str()).collect();
            format!("There is no profile named {} in {}. There is: {}", named.or(inherited).unwrap_or_default(), base.display(), all.join(", "))
        })?;
        there(p)?;
        return Ok((p.clone(), String::new()));
    }
    let own = |l: &List| l.by_id(DEFAULT).cloned().unwrap_or_default();
    let list = match read(base) {
        Ok(l) => l,
        Err(e) => return Ok((own(&List::default()), e)),
    };
    let start = list.next.as_ref().unwrap_or(if list.start == LAST { &list.last } else { &list.start });
    match list.by_id(start).filter(|_| inherited.is_none()) {
        Some(p) => match there(p) {
            Ok(()) => Ok((p.clone(), String::new())),
            Err(e) => Ok((own(&list), format!("{e}. This is {}.", own(&list).name))),
        },
        None => Ok((own(&list), String::new())),
    }
}

/// `--profile <name>` or `--profile=<name>`, before anything else: after a command's name it is the
/// command's own (`xtermium run 3 aws s3 ls --profile prod`).
fn split(args: &[String]) -> Res<(Option<String>, &[String])> {
    let Some(first) = args.first() else { return Ok((None, args)) };
    let (name, rest) = match first.strip_prefix("--profile") {
        Some("") => (args.get(1).cloned(), args.get(2..).unwrap_or_default()),
        Some(v) if v.starts_with('=') => (Some(v[1..].to_string()), &args[1..]),
        _ => return Ok((None, args)),
    };
    match name.filter(|n| !n.trim().is_empty()) {
        Some(n) => Ok((Some(n), rest)),
        None => Err("--profile needs a profile's name".into()),
    }
}

/// Settles which profile this process runs, first thing in `main`. The arguments left, and a note for
/// the person.
pub fn select(args: &[String]) -> Res<(Vec<String>, String)> {
    let base = config::base();
    let (named, rest) = split(args)?;
    let inherited = std::env::var(ENV).ok().filter(|v| !v.is_empty());
    let (p, note) = pick(&base, named.as_deref(), inherited.as_deref())?;
    // SAFETY: the start of `main`, before there is another thread.
    unsafe { std::env::set_var(ENV, &p.id) };
    let _ = CURRENT.set(Current { dir: dir_of(&base, &p), id: p.id, port: p.port });
    Ok((rest.to_vec(), note))
}

/// Keeps which one was used last, for `start = "last"`. With Default alone there is nothing to keep.
pub fn used() {
    opened(&config::base(), id());
}

fn opened(base: &Path, id: &str) {
    if read(base).is_ok_and(|l| l.profile.len() > 1 && (l.last != id || l.next.is_some())) {
        let _ = change(base, |l| {
            (l.last, l.next) = (id.into(), None);
            Ok(())
        });
    }
}

/// Before an update is installed (`true`): the next start opens this profile again. The restart itself
/// can't say so: it has the arguments of this start, whose `--profile` name may be gone by a rename, and
/// not always the environment (an MSI's). `false` when the installing failed.
pub fn reopen(yes: bool) {
    next(&config::base(), yes.then(id));
}

fn next(base: &Path, id: Option<&str>) {
    if read(base).is_ok_and(|l| l.profile.len() > 1 && l.next.as_deref() != id) {
        let _ = change(base, |l| {
            l.next = id.map(String::from);
            Ok(())
        });
    }
}

// ---- making, changing and deleting them ----

/// Whether `dir` holds what xtermium keeps.
fn has_data(dir: &Path) -> bool {
    ["settings.xtm", "sessions.xtm", "folder.id", "recovery.key"].iter().any(|f| dir.join(f).is_file())
}

/// Whether a profile may live in the folder `dir`: a new one in an empty folder, or one that has
/// xtermium's data already. Not where another profile is, in one, or around one.
fn fits(base: &Path, list: &List, dir: &Path, own: &str) -> Res<()> {
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(format!("There is no folder {}", dir.display()));
    }
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
    let at = real(dir);
    let others = list.profile.iter().filter(|p| p.id != own || own == DEFAULT).map(|p| real(&dir_of(base, p)));
    if others.chain([real(base)]).any(|o| at.starts_with(&o) || o.starts_with(&at)) {
        return Err("That folder is another profile's, or has one in it.".into());
    }
    let empty = std::fs::read_dir(dir).map_err(|e| e.to_string())?.next().is_none();
    if !empty && !has_data(dir) {
        return Err("That folder has other files in it: pick an empty one, or one with xtermium's data.".into());
    }
    Ok(())
}

fn color(c: &str) -> String {
    let ok = c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if ok { c.to_lowercase() } else { String::new() }
}

fn create(base: &Path, name: &str, tint: &str, folder: Option<PathBuf>, passphrase: &str) -> Res<Profile> {
    change(base, |list| {
        let name = list.free_name(name, "")?;
        if let Some(f) = &folder {
            fits(base, list, f, "")?;
        }
        let id = std::iter::repeat_with(|| crate::vault::hex(&crate::vault::random::<4>()))
            .find(|id| list.by_id(id).is_none() && !base.join("profiles").join(id).exists())
            .unwrap_or_default();
        let taken = |n: u16| list.profile.iter().any(|p| p.port == Some(n)) || std::net::TcpListener::bind(("127.0.0.1", n)).is_err();
        let p = Profile { id, name, color: color(tint), port: (FIRST_PORT..FIRST_PORT + 1000).find(|n| !taken(*n)), folder };
        let dir = dir_of(base, &p);
        config::private(&dir).map_err(|e| format!("Its folder can't be made: {e}"))?;
        // A folder that has data has its key, and its passphrase if one was set.
        if !passphrase.is_empty() && !has_data(&dir) {
            config::new_recovery(&dir, passphrase).map_err(|e| {
                let _ = std::fs::remove_file(dir.join("folder.id"));
                let _ = std::fs::remove_dir(&dir);
                format!("{e:#}")
            })?;
        }
        list.profile.push(p.clone());
        Ok(p)
    })
}

fn edit(base: &Path, id: &str, name: &str, tint: &str) -> Res<()> {
    change(base, |list| {
        let name = list.free_name(name, id)?;
        let p = list.profile.iter_mut().find(|p| p.id == id).ok_or(GONE)?;
        (p.name, p.color) = (name, color(tint));
        Ok(())
    })
}

const GONE: &str = "That profile isn't there any more.";

/// Says where a folder picked elsewhere is now.
fn find(base: &Path, id: &str, folder: PathBuf) -> Res<()> {
    change(base, |list| {
        fits(base, list, &folder, id)?;
        if !has_data(&folder) {
            return Err("That folder has no xtermium data in it.".into());
        }
        let p = list.profile.iter_mut().find(|p| p.id == id && id != DEFAULT).ok_or(GONE)?;
        p.folder = Some(folder);
        Ok(())
    })
}

/// Everything xtermium makes in a data folder. In one picked elsewhere only these are deleted: a
/// person may keep other things beside them.
fn ours(name: &str) -> bool {
    const FOLDERS: [&str; 7] = ["logs", "screenshots", "webview", "websites", "temp", "restore-points", "troubleshoot"];
    const FILES: [&str; 5] = ["recovery.key", "folder.id", "instance.lock", "instance.port", "custom.css"];
    // What was set aside as unreadable (`config::aside`), numbered or not, is ours too.
    let name = match name.rsplit_once(".unreadable") {
        Some((was, n)) if n.is_empty() || n.strip_prefix('-').is_some_and(|n| n.parse::<u32>().is_ok()) => was,
        _ => name,
    };
    FOLDERS.contains(&name) || FILES.contains(&name) || name.ends_with(".xtm")
}

/// Takes a closed profile away: its folder and its key, then its place in the list. One in a folder picked
/// elsewhere keeps both, unless `files`.
fn delete(base: &Path, id: &str, files: bool) -> Res<()> {
    if id == DEFAULT {
        return Err("The first profile can't be deleted.".into());
    }
    change(base, |list| {
        let p = list.by_id(id).ok_or(GONE)?.clone();
        let dir = dir_of(base, &p);
        if crate::instance::running(&dir) {
            return Err(format!("{} is still running: choose Exit in its tray menu first.", p.name));
        }
        let still = |e: std::io::Error| format!("{} can't be deleted, something still uses it: {e}", dir.display());
        if dir.is_dir() && (p.folder.is_none() || files) {
            let keys = config::keys_of(&dir);
            if p.folder.is_none() {
                // Renamed first: that fails whole while a file in it is in use, and nothing is lost.
                let gone = dir.with_extension("deleted");
                std::fs::rename(&dir, &gone).map_err(still)?;
                std::fs::remove_dir_all(&gone).map_err(|e| format!("{} can't be deleted: {e}", gone.display()))?;
            } else {
                for e in std::fs::read_dir(&dir).map_err(still)?.flatten().filter(|e| ours(&e.file_name().to_string_lossy())) {
                    // A link goes, not what it leads to.
                    let folder = e.file_type().is_ok_and(|t| t.is_dir());
                    if folder { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) }.map_err(still)?;
                }
                let _ = std::fs::remove_dir(&dir); // only if nothing else is in it
            }
            for k in keys {
                let _ = k.delete_credential();
            }
        }
        list.profile.retain(|p| p.id != id);
        for s in [&mut list.start, &mut list.last] {
            if s == id {
                *s = DEFAULT.into();
            }
        }
        Ok(())
    })
}

// ---- for the windows ----

#[derive(Serialize)]
pub struct Row {
    id: String,
    name: String,
    color: String,
    folder: PathBuf,
    /// In a folder picked elsewhere.
    elsewhere: bool,
    missing: bool,
    open: bool,
}

#[derive(Serialize)]
pub struct Profiles {
    current: &'static str,
    start: String,
    list: Vec<Row>,
}

/// Off the main thread: a folder on a network drive that's away takes its time to say so.
async fn off<T: Send + 'static>(f: impl FnOnce(&Path) -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(move || f(&config::base())).await.map_err(|e| e.to_string())?
}

/// What the windows and the tray are called: with the profile's name, once there are two.
pub fn title() -> String {
    match read(&config::base()) {
        Ok(l) if l.profile.len() > 1 => l.by_id(id()).map_or("xtermium".into(), |p| format!("{} - xtermium", p.name)),
        _ => "xtermium".into(),
    }
}

/// This profile's name; None in Default.
pub fn other_name() -> Option<String> {
    if id() == DEFAULT {
        return None;
    }
    read(&config::base()).ok()?.by_id(id()).map(|p| p.name.clone())
}

/// The names of the other profiles that are open now.
pub fn others_open() -> Vec<String> {
    let base = config::base();
    let open = |p: &Profile| p.id != id() && crate::instance::running(&dir_of(&base, p));
    read(&base).map(|l| l.profile.iter().filter(|p| open(p)).map(|p| p.name.clone()).collect()).unwrap_or_default()
}

/// Puts `title` on them.
pub fn show_title(h: &AppHandle) {
    let title = title();
    for (label, w) in h.windows() {
        if crate::wins::has_tabs(&label) && w.title().is_ok_and(|t| t != title) {
            let _ = w.set_title(&title);
        }
    }
    crate::tray::tooltip(h, &title);
}

/// The profiles as they are now. A window asks at each focus: another process may have changed them.
#[tauri::command]
pub async fn profiles(handle: AppHandle) -> Res<Profiles> {
    off(move |base| {
        let l = read(base)?;
        show_title(&handle);
        let row = |p: Profile| {
            let dir = dir_of(base, &p);
            Row { missing: missing(base, &p), open: p.id == id() || crate::instance::running(&dir), elsewhere: p.folder.is_some(), folder: dir, id: p.id, name: p.name, color: p.color }
        };
        Ok(Profiles { current: id(), start: l.start, list: l.profile.into_iter().map(row).collect() })
    })
    .await
}

/// Makes one, in `folder` if it isn't "", with a recovery passphrase if that isn't ""; its id.
#[tauri::command]
pub async fn profile_create(name: String, color: String, folder: String, passphrase: String) -> Res<String> {
    if !passphrase.is_empty() && passphrase.chars().count() < 12 {
        return Err("Use a recovery passphrase of at least 12 characters.".into());
    }
    off(move |base| Ok(create(base, &name, &color, (!folder.is_empty()).then(|| folder.into()), &passphrase)?.id)).await
}

/// Whether a new profile may live in the folder just picked: an error, or whether it has xtermium's
/// data already.
#[tauri::command]
pub async fn profile_folder(folder: String) -> Res<bool> {
    off(move |base| {
        let dir = PathBuf::from(folder);
        fits(base, &read(base)?, &dir, "")?;
        Ok(has_data(&dir))
    })
    .await
}

#[tauri::command]
pub async fn profile_edit(id: String, name: String, color: String) -> Res<()> {
    off(move |base| edit(base, &id, &name, &color)).await
}

#[tauri::command]
pub async fn profile_find(id: String, folder: String) -> Res<()> {
    off(move |base| find(base, &id, folder.into())).await
}

#[tauri::command]
pub async fn profile_delete(id: String, files: bool) -> Res<()> {
    off(move |base| delete(base, &id, files)).await
}

/// Which one opens at a start without a name: an id, or `last`.
#[tauri::command]
pub async fn profile_start(id: String) -> Res<()> {
    off(move |base| {
        change(base, |l| {
            if id != LAST && l.by_id(&id).is_none() {
                return Err(GONE.into());
            }
            l.start = id;
            Ok(())
        })
    })
    .await
}

/// Brings a profile's window forward, starting it if it isn't open.
#[tauri::command]
pub async fn profile_open(handle: AppHandle, id: String) -> Res<()> {
    if id == self::id() {
        crate::wins::show(&handle);
        return Ok(());
    }
    off(move |base| {
        let list = read(base)?;
        let p = list.by_id(&id).ok_or(GONE)?;
        if missing(base, p) {
            return Err(format!("The folder of the profile {} isn't there: {}", p.name, dir_of(base, p).display()));
        }
        if crate::instance::show(&dir_of(base, p)) {
            return Ok(());
        }
        // An AppImage's own file, not the copy it runs from, which goes when this process does.
        let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).map_or_else(std::env::current_exe, Ok).map_err(|e| e.to_string())?;
        // By id, which a rename in the meantime doesn't change.
        let mut child = std::process::Command::new(exe).env(ENV, &p.id).spawn().map_err(|e| e.to_string())?;
        // Until it has its folder, so the list read next says it is open.
        for _ in 0..100 {
            if crate::instance::running(&dir_of(base, p)) {
                break;
            }
            if let Ok(Some(_)) = child.try_wait() {
                return Err(format!("{} didn't start.", p.name));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // Its end is waited for, or Linux and macOS keep a dead entry of it while this one runs.
        std::thread::spawn(move || child.wait());
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(name: &str) -> PathBuf {
        let b = config::dir().join(format!("profiles-{name}"));
        let _ = std::fs::remove_dir_all(&b);
        std::fs::create_dir_all(&b).unwrap();
        b
    }

    fn who(b: &Path, named: Option<&str>, inherited: Option<&str>) -> Res<String> {
        pick(b, named, inherited).map(|(p, note)| p.name + if note.is_empty() { "" } else { " with a note" })
    }

    #[test]
    fn a_start_finds_its_profile() {
        let b = base("start");
        assert_eq!(who(&b, None, None).unwrap(), "Default", "no list yet");
        assert!(!file(&b).exists(), "and none is made");
        assert_eq!(who(&b, Some("DEFAULT"), None).unwrap(), "Default");
        assert!(who(&b, Some("Work"), None).is_err(), "never Default in its place");

        let work = create(&b, " Work ", "#AABBCC", None, "").unwrap();
        assert_eq!((work.name.as_str(), work.color.as_str()), ("Work", "#aabbcc"));
        assert_eq!(dir_of(&b, &work), b.join("profiles").join(&work.id));
        assert_eq!(who(&b, Some("work"), None).unwrap(), "Work");
        assert_eq!(who(&b, None, None).unwrap(), "Default", "until it is set to open");
        assert_eq!(who(&b, None, Some(&work.id)).unwrap(), "Work", "from one of its terminals");
        assert_eq!(who(&b, Some("default"), Some(&work.id)).unwrap(), "Default", "a name wins");
        assert!(who(&b, None, Some("0badc0de")).is_err());

        change(&b, |l| { l.start = work.id.clone(); Ok(()) }).unwrap();
        assert_eq!(who(&b, None, None).unwrap(), "Work");
        assert_eq!(who(&b, None, Some(DEFAULT)).unwrap(), "Default", "from one of Default's terminals");
        edit(&b, DEFAULT, "Home", "").unwrap();
        assert_eq!((who(&b, Some("default"), None).unwrap(), who(&b, Some("home"), None).unwrap()), ("Home".into(), "Home".into()));

        // Its folder is away: an error when it was asked for, else Default with a note; never made anew.
        std::fs::remove_dir_all(dir_of(&b, &work)).unwrap();
        assert!(who(&b, Some("Work"), None).is_err() && who(&b, None, Some(&work.id)).is_err());
        assert_eq!(who(&b, None, None).unwrap(), "Home with a note");
        assert!(!dir_of(&b, &work).exists());

        // The base folder moved: the list goes along.
        std::fs::create_dir_all(dir_of(&b, &work)).unwrap();
        let moved = b.with_file_name("profiles-start-2");
        let _ = std::fs::remove_dir_all(&moved);
        std::fs::rename(&b, &moved).unwrap();
        assert_eq!(pick(&moved, Some("Work"), None).map(|(p, _)| dir_of(&moved, &p)).unwrap(), moved.join("profiles").join(&work.id));
    }

    /// An update's restart gets the arguments xtermium was started with, and through a Windows installer
    /// maybe not the environment.
    #[test]
    fn an_update_opens_the_same_profile_again() {
        let b = base("update");
        let work = create(&b, "Work", "", None, "").unwrap();
        create(&b, "Home", "", None, "").unwrap();
        edit(&b, &work.id, "Office", "").unwrap();
        next(&b, Some(&work.id));
        assert_eq!(who(&b, Some("Work"), None).unwrap(), "Office", "renamed while it ran");
        assert_eq!(who(&b, Some("Work"), Some(&work.id)).unwrap(), "Office");
        assert_eq!(who(&b, None, None).unwrap(), "Office", "opened from the picker");
        assert_eq!(who(&b, Some("Home"), None).unwrap(), "Home", "one that is there is meant");

        change(&b, |l| { l.start = work.id.clone(); Ok(()) }).unwrap();
        next(&b, Some(DEFAULT));
        assert_eq!(who(&b, None, None).unwrap(), "Default", "not the one set to open");

        // For that one start only.
        opened(&b, &work.id);
        assert!(who(&b, Some("Work"), None).is_err());
        assert_eq!(who(&b, None, None).unwrap(), "Office");
        assert_eq!(read(&b).unwrap().last, work.id);

        // With Default alone no list is made.
        let b = base("update-alone");
        next(&b, Some(DEFAULT));
        opened(&b, DEFAULT);
        assert!(!file(&b).exists());
    }

    #[test]
    fn a_name_comes_before_the_command() {
        let a = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let s = |t: &str| split(&a(t)).map(|(n, r)| (n.unwrap_or_default(), r.join(" ")));
        assert_eq!(s("--profile Work tabs").unwrap(), ("Work".into(), "tabs".into()));
        assert_eq!(s("--profile=Work").unwrap(), ("Work".into(), String::new()));
        assert_eq!(s("run 3 aws s3 ls --profile prod").unwrap(), (String::new(), "run 3 aws s3 ls --profile prod".into()));
        assert_eq!(s("--profiles x").unwrap().0, "");
        assert!(s("--profile").is_err() && s("--profile=").is_err());
    }

    #[test]
    fn a_damaged_list_is_kept() {
        let b = base("damaged");
        for bad in ["profile = 3", "[[profile]]\nid = \"../../x\"\nname = \"x\"\n", "[[profile]]\nid = \"0badc0de\"\nname = \"x\"\nfolder = \"../x\"\n"] {
            std::fs::write(file(&b), bad).unwrap();
            assert_eq!(who(&b, None, None).unwrap(), "Default with a note");
            assert!(who(&b, Some("x"), None).is_err());
            assert!(create(&b, "Work", "", None, "").is_err());
            assert_eq!(std::fs::read_to_string(file(&b)).unwrap(), bad, "never written over");
        }
    }

    #[test]
    fn many_are_made_at_once() {
        let b = base("race");
        let made: Vec<Profile> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|n| { let b = &b; s.spawn(move || create(b, &format!("P{n}"), "", None, "").unwrap()) }).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let l = read(&b).unwrap();
        assert_eq!(l.profile.len(), 9, "none lost");
        let ports: std::collections::BTreeSet<_> = made.iter().map(|p| p.port.unwrap()).collect();
        assert_eq!(ports.len(), 8, "a port each");
        assert!(create(&b, "p3", "", None, "").is_err() && create(&b, "Default", "", None, "").is_err() && create(&b, " \n", "", None, "").is_err());
    }

    #[test]
    fn deleting_takes_only_what_is_the_profiles() {
        let b = base("delete");
        assert!(delete(&b, DEFAULT, true).is_err());
        let work = create(&b, "Work", "", None, "").unwrap();
        let dir = dir_of(&b, &work);
        change(&b, |l| { l.start = work.id.clone(); Ok(()) }).unwrap();
        let open = crate::instance::claim_in(&dir, None).unwrap();
        assert!(delete(&b, &work.id, false).unwrap_err().contains("running"));
        assert!(dir.is_dir());
        drop(open);
        delete(&b, &work.id, false).unwrap();
        assert!(!dir.exists() && b.is_dir());
        assert_eq!(read(&b).unwrap(), List::default());

        // A folder picked elsewhere.
        let far = base("elsewhere");
        assert!(create(&b, "In", "", Some(b.join("profiles")), "").is_err(), "inside the base folder");
        assert!(create(&b, "Around", "", Some(b.parent().unwrap().into()), "").is_err());
        assert!(create(&b, "Gone", "", Some(far.join("nope")), "").is_err() && !far.join("nope").exists());
        std::fs::write(far.join("mine.txt"), "x").unwrap();
        assert!(create(&b, "Mixed", "", Some(far.clone()), "").is_err(), "someone's own files");
        std::fs::write(far.join("settings.xtm"), "x").unwrap();
        let far_one = create(&b, "Far", "", Some(far.clone()), "").unwrap();
        assert!(create(&b, "Twice", "", Some(far.clone()), "").is_err());
        delete(&b, &far_one.id, false).unwrap();
        assert!(far.join("settings.xtm").exists(), "only off the list");
        let far_one = create(&b, "Far", "", Some(far.clone()), "").unwrap();
        std::fs::create_dir(far.join("logs")).unwrap();
        delete(&b, &far_one.id, true).unwrap();
        assert!(!far.join("settings.xtm").exists() && !far.join("logs").exists() && far.join("mine.txt").exists());
    }

    #[test]
    fn a_missing_folder_is_found_again() {
        let b = base("find");
        let (old, new) = (base("find-old"), base("find-new"));
        let p = create(&b, "Usb", "", Some(old.clone()), "").unwrap();
        std::fs::write(old.join("folder.id"), "x").unwrap();
        std::fs::remove_dir(&new).unwrap();
        std::fs::rename(&old, &new).unwrap();
        assert!(missing(&b, read(&b).unwrap().by_id(&p.id).unwrap()));
        assert!(find(&b, &p.id, base("find-empty")).is_err(), "an empty folder isn't it");
        find(&b, &p.id, new.clone()).unwrap();
        assert_eq!(pick(&b, Some("usb"), None).map(|(p, _)| dir_of(&b, &p)).unwrap(), new);
    }
}
