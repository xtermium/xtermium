//! Handoffs: notes from one AI agent to the next, so a job started in one goes on in another
//! without being explained again. An agent saves one (`handoff_save`), and the next finds it
//! (`handoffs`) or is started from it (`automation::with_handoff`). Kept sealed in `handoffs.xtm`,
//! on this device only: they aren't synced, exported or backed up.
//!
//! Agents only add notes. Changing, deleting and reviewing one is the person's (the Handoffs panel),
//! so what they reviewed is what the next agent reads.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;

/// Characters of a title, bytes of a text, notes kept. At most some 6 MB are written at once.
const TITLE: usize = 200;
const TEXT: usize = 32 * 1024;
const NOTES_KEPT: usize = 200;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Handoff {
    pub id: String,
    pub title: String,
    /// Markdown.
    pub text: String,
    /// The project's folder, as its writer writes it.
    pub dir: String,
    /// What the writer calls itself: a label, nothing depends on it.
    pub from: String,
    /// Who it's for ("claude"); "" for anyone. A filter, not a permission.
    pub to: String,
    /// The person has marked it as read and right.
    pub reviewed: bool,
    /// Milliseconds since 1970.
    pub created: u64,
    pub changed: u64,
}

/// A note for the Handoffs panel: with its title (`name`) and text (`shown`) as they really are, the
/// characters that don't show written out.
#[derive(Serialize)]
pub struct Seen {
    #[serde(flatten)]
    note: Handoff,
    name: String,
    shown: String,
}

impl From<Handoff> for Seen {
    fn from(note: Handoff) -> Self {
        let visible = |s: &str| crate::agent_guard::visible(s, false);
        let shown = note.text.split('\t').map(visible).collect::<Vec<_>>().join("\t");
        Seen { name: visible(&note.title), shown, note }
    }
}

/// Oldest first; read from the file when first needed.
static NOTES: Mutex<Option<Vec<Handoff>>> = Mutex::new(None);

/// Reads the notes, or changes them when `f` does. They're held until a change is written, and one
/// that can't be written is undone. A file that can't be read is an error, not an empty list: the
/// next write would wipe it.
fn with<R>(f: impl FnOnce(&mut Vec<Handoff>) -> Result<R, String>) -> Result<R, String> {
    let mut held = NOTES.lock().unwrap_or_else(|e| e.into_inner());
    if held.is_none() {
        let read = crate::config::read("handoffs").map_err(|e| format!("the handoff notes can't be read: {e}"))?;
        *held = Some(if read.is_empty() { vec![] } else { serde_json::from_str(&read).map_err(|e| format!("the handoff notes can't be read: {e}"))? });
    }
    let old = held.as_ref().unwrap();
    let mut new = old.clone();
    let result = f(&mut new)?;
    if new != *old {
        let text = serde_json::to_string(&new).map_err(|e| e.to_string())?;
        crate::config::write("handoffs", &text).map_err(|e| format!("the handoff notes can't be saved: {e}"))?;
        *held = Some(new);
    }
    Ok(result)
}

/// xtermium is sealed: the notes leave memory, to be read again once it's open.
pub fn drop_cache() {
    *NOTES.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn find(notes: &mut [Handoff], id: &str) -> Result<usize, String> {
    notes.iter().position(|h| h.id == id).ok_or_else(|| "that handoff note is gone".into())
}

/// Title, text and who it's for, as they're kept.
fn cleaned(title: &str, text: &str, to: &str) -> Result<(String, String, String), String> {
    let title = crate::clean::text(title);
    let text: String = text.replace("\r\n", "\n").chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
    let to = to.trim().to_lowercase();
    if title.is_empty() || title.chars().count() > TITLE {
        return Err(format!("a handoff needs a title of up to {TITLE} characters"));
    }
    if text.trim().is_empty() || text.len() > TEXT {
        return Err(format!("a handoff needs a text of up to {} KB", TEXT / 1024));
    }
    if to.len() > 40 || !to.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("who a handoff is for is a short name, like claude or codex".into());
    }
    Ok((title, text, to))
}

/// Whether `dir` is a whole path here or elsewhere: a caller in WSL or on the network writes its
/// own system's.
fn whole(dir: &str) -> bool {
    let b = dir.as_bytes();
    matches!(b, [b'/' | b'\\', ..]) || matches!(b, [d, b':', b'/' | b'\\', ..] if d.is_ascii_alphabetic())
}

/// A note from outside as it would be kept: title, text, who it's for and folder. The person isn't
/// asked about one that would be refused (`agent_guard::World::targets`).
pub fn checked(title: &str, text: &str, dir: &str, to: &str) -> Result<(String, String, String, String), String> {
    let (title, text, to) = cleaned(title, text, to)?;
    let dir = crate::clean::text(dir);
    if !whole(&dir) || dir.len() > 4096 {
        return Err("\"dir\" needs the project folder's absolute path".into());
    }
    if crate::term::secret_line(&title).is_some() {
        return Err("the title looks like it holds a password or key: leave it out".into());
    }
    if let Some(n) = crate::term::secret_line(&text) {
        return Err(format!("line {n} of the text looks like it holds a password or key: leave it out, and say where it's kept instead"));
    }
    with(|notes| room(notes))?;
    Ok((title, text, to, dir))
}

fn room(notes: &[Handoff]) -> Result<(), String> {
    if notes.len() >= NOTES_KEPT {
        return Err(format!("there are {NOTES_KEPT} handoffs already: the person has to delete some first (the Handoffs panel, All folders)"));
    }
    Ok(())
}

/// Saves a note of an agent, script or command line that calls itself `from`.
pub fn add(from: &str, title: &str, text: &str, dir: &str, to: &str) -> Result<Handoff, String> {
    let (title, text, to, dir) = checked(title, text, dir, to)?;
    let now = crate::config::now_ms();
    let id = crate::vault::hex(&crate::vault::random::<16>());
    let note = Handoff { id, title, text, dir, from: crate::clean::text(from), to, reviewed: false, created: now, changed: now };
    with(|notes| {
        room(notes)?; // again: others may have saved since
        notes.push(note.clone());
        Ok(note)
    })
}

/// The notes of the folder `dir`, newest first: those for `to` and for anyone ("" for all), with
/// every word of `query` in the title or text.
pub fn list(dir: &str, to: &str, query: &str) -> Result<Vec<Handoff>, String> {
    let (to, query) = (to.trim().to_lowercase(), query.to_lowercase());
    let wanted = |h: &Handoff| {
        let holds = || {
            let all = format!("{}\n{}", h.title, h.text).to_lowercase();
            query.split_whitespace().all(|w| all.contains(w))
        };
        crate::agent_mcp::same_dir(Path::new(&h.dir), Path::new(dir.trim())) && (to.is_empty() || h.to.is_empty() || h.to == to) && holds()
    };
    with(|notes| Ok(notes.iter().rev().filter(|h| wanted(h)).cloned().collect()))
}

/// Every folder's, newest first.
pub fn all() -> Result<Vec<Handoff>, String> {
    with(|notes| Ok(notes.iter().rev().cloned().collect()))
}

pub fn get(id: &str) -> Result<Handoff, String> {
    with(|notes| find(notes, id).map(|i| notes[i].clone()))
}

/// The person's own change: not checked for secrets.
pub fn edit(id: &str, title: &str, text: &str, to: &str) -> Result<(), String> {
    let (title, text, to) = cleaned(title, text, to)?;
    with(|notes| {
        let h = find(notes, id).map(|i| &mut notes[i])?;
        (h.title, h.text, h.to, h.changed) = (title, text, to, crate::config::now_ms());
        Ok(())
    })
}

pub fn review(id: &str, reviewed: bool) -> Result<(), String> {
    with(|notes| find(notes, id).map(|i| notes[i].reviewed = reviewed))
}

pub fn delete(id: &str) -> Result<(), String> {
    with(|notes| find(notes, id).map(|i| drop(notes.remove(i))))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The notes are one file for the whole process: a test holds this for as long as it uses them,
    /// and starts with none.
    pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        let held = ONE.lock().unwrap_or_else(|e| e.into_inner());
        crate::config::set_key([7; 32]);
        let _ = std::fs::remove_file(file());
        *NOTES.lock().unwrap() = None;
        held
    }

    fn file() -> std::path::PathBuf {
        crate::config::dir().join("handoffs.xtm")
    }

    fn titles(dir: &str, to: &str, query: &str) -> Vec<String> {
        list(dir, to, query).unwrap().into_iter().map(|h| h.title).collect()
    }

    /// The file is sealed, and a note comes back from it as it was saved.
    #[test]
    fn kept_sealed() {
        let _one = alone();
        let note = add("codex", " Review ", "plaintext-marker\r\nand more", "/work/site", "Claude").unwrap();
        assert_eq!((note.title.as_str(), note.text.as_str(), note.from.as_str(), note.to.as_str(), note.reviewed), ("Review", "plaintext-marker\nand more", "codex", "claude", false));
        let raw = std::fs::read(file()).unwrap();
        assert!(!raw.windows(16).any(|w| w == b"plaintext-marker"));
        *NOTES.lock().unwrap() = None;
        assert_eq!(get(&note.id).unwrap(), note);
    }

    /// A note belongs to exactly its folder, however that is written.
    #[test]
    fn found_by_folder() {
        let _one = alone();
        add("codex", "one", "x", "/work/site/", "").unwrap();
        assert_eq!(titles("/work/site", "", ""), ["one"]);
        assert_eq!(all().unwrap().len(), 1, "whatever the folder: it may be gone, or another system's");
        assert!(titles("/work", "", "").is_empty() && titles("/work/site/docs", "", "").is_empty());
        add("codex", "win", "x", r"C:\Work\Site", "").unwrap();
        if cfg!(windows) {
            assert_eq!(titles("c:/work/site", "", ""), ["win"]);
        }
        add("codex", "wsl", "x", "/mnt/c/site", "").unwrap();
        assert_eq!(titles("/mnt/c/site", "", ""), ["wsl"]);
        for dir in ["site", "", "./site", "C:site"] {
            assert!(add("codex", "t", "x", dir, "").is_err(), "{dir:?}");
        }
    }

    #[test]
    fn filtered() {
        let _one = alone();
        add("codex", "CSS review", "check the grid", "/w", "claude").unwrap();
        add("codex", "For anyone", "check the header", "/w", "").unwrap();
        add("claude", "Tests", "check the grid", "/w", "codex").unwrap();
        assert_eq!(titles("/w", "", ""), ["Tests", "For anyone", "CSS review"], "newest first");
        assert_eq!(titles("/w", "Claude", ""), ["For anyone", "CSS review"]);
        assert_eq!(titles("/w", "", "GRID css"), ["CSS review"], "every word, in the title or the text");
        assert!(titles("/w", "", "grid header").is_empty());
    }

    /// Too much is refused, and what was there stays.
    #[test]
    fn limits_refuse() {
        let _one = alone();
        assert!(add("x", &"t".repeat(201), "x", "/w", "").is_err());
        assert!(add("x", " ", "x", "/w", "").is_err());
        assert!(add("x", "t", " \n", "/w", "").is_err());
        assert!(add("x", "t", &"x".repeat(32_769), "/w", "").is_err());
        assert!(add("x", "t", "x", "/w", "two words").is_err());
        add("x", &"t".repeat(200), &"x".repeat(32_768), "/w", "").unwrap();
        *NOTES.lock().unwrap() = Some(vec![Handoff { dir: "/w".into(), ..Default::default() }; 200]);
        assert!(add("x", "t", "x", "/w", "").unwrap_err().contains("200"));
        assert!(checked("t", "x", "/w", "").unwrap_err().contains("200"), "said before the person is asked");
        assert_eq!(list("/w", "", "").unwrap().len(), 200);
    }

    /// An agent's note with what looks like a secret isn't kept, and the refusal doesn't repeat it.
    /// The person may write what they like.
    #[test]
    fn secrets_are_refused() {
        let _one = alone();
        let secret = "ok\nexport API_TOKEN=abcdef123456";
        let e = add("x", "t", secret, "/w", "").unwrap_err();
        assert!(e.contains("line 2") && !e.contains("abcdef123456"), "{e}");
        assert!(add("x", "t", "a\nb\n-----BEGIN OPENSSH PRIVATE KEY-----", "/w", "").unwrap_err().contains("line 3"));
        assert!(add("x", "API_TOKEN=abcdef123456", "x", "/w", "").is_err());
        let note = add("x", "t", "x", "/w", "").unwrap();
        edit(&note.id, "t", secret, "").unwrap();
        assert_eq!(get(&note.id).unwrap().text, secret);
    }

    /// The person sees what a note really holds: characters that don't show are written out.
    #[test]
    fn hidden_characters_show() {
        let h = Handoff { title: "a\u{202e}b".into(), text: "if x:\n\ty\u{200b}z".into(), ..Default::default() };
        let seen = Seen::from(h);
        assert_eq!((seen.name.as_str(), seen.shown.as_str()), (r"a\u{202e}b", "if x:\n\ty\\u{200b}z"));
    }

    #[test]
    fn edits() {
        let _one = alone();
        let old = add("codex", "t", "x", "/w", "").unwrap();
        review(&old.id, true).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        edit(&old.id, "new", "text", "omp").unwrap();
        let now = get(&old.id).unwrap();
        assert!(now.changed > old.changed);
        assert_eq!(now, Handoff { title: "new".into(), text: "text".into(), to: "omp".into(), reviewed: true, changed: now.changed, ..old.clone() });
        delete(&old.id).unwrap();
        assert!(get(&old.id).is_err() && edit(&old.id, "t", "x", "").is_err() && review(&old.id, true).is_err() && delete(&old.id).is_err());
    }

    /// A file that can't be read isn't taken for an empty one: the next note would wipe it.
    #[test]
    fn unreadable_is_left_alone() {
        let _one = alone();
        std::fs::create_dir_all(crate::config::dir()).unwrap();
        std::fs::write(file(), b"garbage").unwrap();
        assert!(add("x", "t", "x", "/w", "").is_err() && list("/w", "", "").is_err());
        assert_eq!(std::fs::read(file()).unwrap(), b"garbage");
    }

    #[test]
    fn at_once() {
        let _one = alone();
        std::thread::scope(|s| {
            for i in 0..20 {
                s.spawn(move || add("x", &format!("n{i}"), "x", "/w", "").unwrap());
            }
        });
        *NOTES.lock().unwrap() = None;
        assert_eq!(list("/w", "", "").unwrap().len(), 20);
    }
}
