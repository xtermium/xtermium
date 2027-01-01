//! What the editor's preview of HTML and Markdown asks of the backend (ui/lib/TextFile.svelte,
//! ui/lib/preview.ts): Markdown turned into HTML, and the two things a preview may hand to the
//! system, a link and a saved page. Each is checked here whatever the page says, as `open_url` is:
//! the page decides nothing about what the computer opens.

use pulldown_cmark::{html, Event, Options, Parser};
use std::cell::Cell;
use std::path::{Path, PathBuf};

/// The longest Markdown that is turned into HTML, in bytes: the page offers a preview up to
/// 2 MB of characters, and a character is at most four bytes.
const MARKDOWN_MAX: usize = 8 << 20;

/// The file endings `page` hands to the system's browser.
const PAGES: [&str; 3] = [".html", ".htm", ".xhtml"];

/// The most blocks that may be open at once in Markdown (quotes in quotes, lists in lists), and
/// the most events a file may make: a file of `>` nests as many quotes as it has characters, and
/// as HTML it is many times its size (2 MB of `>` makes 56 MB). Such a file is refused, which the
/// page says as "nested too deeply" (`TooBig`'s "deep") and "too long".
const MARKDOWN_DEPTH: usize = 100;
const MARKDOWN_EVENTS: usize = 3_000_000;

/// Markdown as HTML: tables, task lists, strikethrough and footnotes, raw HTML kept as it is. The
/// page cleans the result like any other HTML (ui/lib/preview.ts), so what this returns is never
/// shown as it is. Heading attributes stay off: they can carry event handlers. The errors are
/// "deep" (nested too deeply) and "long" (too long), which the page words itself.
pub fn markdown(text: &str) -> Result<String, String> {
    if text.len() > MARKDOWN_MAX {
        return Err("long".into());
    }
    let options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES;
    let (mut depth, mut events, refused) = (0usize, 0usize, Cell::new(""));
    let checked = Parser::new_ext(text, options)
        .inspect(|e| {
            events += 1;
            match e {
                Event::Start(_) => depth += 1,
                Event::End(_) => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth > MARKDOWN_DEPTH {
                refused.set("deep");
            } else if events > MARKDOWN_EVENTS {
                refused.set("long");
            }
        })
        .take_while(|_| refused.get().is_empty());
    let mut out = String::with_capacity(text.len() + text.len() / 2);
    html::push_html(&mut out, checked);
    if !refused.get().is_empty() {
        return Err(refused.get().into());
    }
    Ok(out)
}

/// A link of a previewed page that may be opened in the person's browser: `http`, `https` or
/// `mailto`, written out in ASCII (the page sends the address as the URL parser wrote it, so
/// nothing in it is hidden), with no space or control character in it.
pub fn link(url: &str) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    let kind = ["http://", "https://", "mailto:"].iter().any(|s| lower.starts_with(s));
    // A mail that names an attachment would send a file of this computer from the mail program.
    let attaches = lower.starts_with("mailto:") && names_attachment(url);
    if !kind || attaches || url.len() > 8192 || !url.is_ascii() || url.chars().any(|c| c.is_control() || c == ' ') {
        return Err("only http, https and mailto links open in the browser".into());
    }
    Ok(())
}

/// Whether `text` names an attachment ("attach", "attachment"), however it is spelled with
/// percent-escapes: they are undone, again until nothing changes (a doubly escaped `%2561` is
/// found too), and looked at after every round.
fn names_attachment(text: &str) -> bool {
    let mut text = text.to_string();
    for _ in 0..5 {
        if text.to_ascii_lowercase().contains("attach") {
            return true;
        }
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            match (bytes[i], bytes.get(i + 1).and_then(|&b| hex(b)), bytes.get(i + 2).and_then(|&b| hex(b))) {
                (b'%', Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                }
                (b, ..) => {
                    out.push(b);
                    i += 1;
                }
            }
        }
        let next = String::from_utf8_lossy(&out).into_owned();
        if next == text {
            return false;
        }
        text = next;
    }
    text.to_ascii_lowercase().contains("attach")
}

/// Whether `name` itself ends in `.html`, `.htm` or `.xhtml` (and is more than that ending).
fn page_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    PAGES.iter().any(|e| lower.len() > e.len() && lower.ends_with(e))
}

/// Whether `path` is on a drive that is a network share (a mapped drive): the page then isn't on
/// this computer. Canonicalizing already turns most of them into `\\?\UNC\…`, which `page`
/// refuses; this asks the system for the rest.
#[cfg(windows)]
fn on_network_drive(path: &Path) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    /// `DRIVE_REMOTE` of the Windows API (winbase.h): a network drive.
    const DRIVE_REMOTE: u32 = 4;
    let text = path.to_string_lossy();
    let Some(letter) = text.chars().next().filter(|c| c.is_ascii_alphabetic()).filter(|_| text.as_bytes().get(1) == Some(&b':')) else { return true };
    let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
    // SAFETY: `root` is a NUL-ended wide string that lives through the call.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
}
#[cfg(not(windows))]
fn on_network_drive(_: &Path) -> bool {
    // ponytail: on macOS and Linux a mounted share looks like any folder; telling them apart needs
    // the mount table. The person opened the file in an editor tab, so it is theirs to open.
    false
}

/// A saved page of this computer that may be handed to the system's browser: a file whose own name
/// ends in `.html`, `.htm` or `.xhtml`, and so does the one it leads to when it is a link. Never by
/// what the editor thinks the language is: the system opens anything it is handed (a `.bat` runs),
/// so only the name decides. Not a folder, not a stream of a file (`page.html:stream` ends
/// otherwise), not a file on the network (a UNC path or a mapped drive). The path that comes back
/// is the one that was checked (links followed, without the `\\?\` form), so what is handed over is
/// what was looked at.
pub fn page(path: &str) -> Result<PathBuf, String> {
    const WHY: &str = "only a saved .html, .htm or .xhtml file opens in the browser";
    let p = Path::new(path);
    let named = p.file_name().and_then(|n| n.to_str()).is_some_and(page_name);
    if !named
        || (cfg!(windows)
            && (crate::paths::is_network(path) || p.file_name().is_some_and(|n| n.to_string_lossy().contains(':'))))
    {
        return Err(WHY.into());
    }
    let real = dunce::canonicalize(p).map_err(|e| format!("{path}: {e}"))?;
    let leads_to_page = real.file_name().and_then(|n| n.to_str()).is_some_and(page_name);
    let on_network = crate::paths::is_network(&real.to_string_lossy()) || on_network_drive(&real);
    if !real.is_file() || !leads_to_page || on_network {
        return Err(WHY.into());
    }
    Ok(real)
}

// ---- the net: which page was being drawn ----
//
// A page that takes the renderer down takes the window with it, and no list of shapes is ever
// complete. So before a page is read, styled and laid out, the page of the window notes here, where
// its crash doesn't reach, which file it is drawing, and clears the note once the page is up and
// the window answers. A file whose note is still there when it is opened again is one that
// didn't finish: it opens as text, and is drawn only when Preview is pressed.

/// A note older than this, from a window that is still alive, is of one that isn't drawing any more
/// (a drawing takes seconds): another window opening the file may take the page for dead.
const DRAWING_STALE_MS: u64 = 20_000;
/// A window that renews its note (twice a second) and was heard from this lately is alive.
const DRAWING_LIVE_MS: u64 = 1_500;
/// Notes are kept this long, and no more than `DRAWING_MOST` of them.
const DRAWING_KEEP_MS: u64 = 7 * 24 * 3600 * 1000;
const DRAWING_MOST: usize = 200;
/// The sealed file the notes are in, in the data folder: a crash may end the whole program.
const DRAWING_FILE: &str = "preview-drawing";

/// The files being drawn: for each, which run of the program, which page of it and when. Notes are
/// by file (`key`: what the page says, "file:<path>"), never by what is in the file.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Drawing(std::collections::HashMap<String, (String, String, u64)>);

impl Drawing {
    /// `page` of `run` starts drawing `key` (a note of another page is put over).
    pub fn set(&mut self, key: &str, run: &str, page: &str, now: u64) {
        self.0.retain(|_, (_, _, at)| now.saturating_sub(*at) < DRAWING_KEEP_MS);
        if self.0.len() >= DRAWING_MOST
            && !self.0.contains_key(key)
            && let Some(oldest) = self.0.iter().min_by_key(|(_, (_, _, at))| *at).map(|(k, _)| k.clone())
        {
            self.0.remove(&oldest);
        }
        self.0.insert(key.into(), (run.into(), page.into(), now));
    }

    /// `page` is done drawing `key`: its own note goes (never another page's, which may be drawing).
    pub fn done(&mut self, key: &str, page: &str) -> bool {
        if self.0.get(key).is_some_and(|(_, p, _)| p == page) {
            self.0.remove(key);
            return true;
        }
        false
    }

    /// The program is quitting: the notes of this `run` that were renewed a moment ago are of
    /// windows that are still there, which are going away in good order, and they go. A window that
    /// had crashed stopped renewing its note, and its note stays.
    pub fn quit(&mut self, run: &str, now: u64) -> bool {
        let before = self.0.len();
        self.0.retain(|_, (r, _, at)| !(r == run && now.saturating_sub(*at) < DRAWING_LIVE_MS));
        self.0.len() != before
    }

    /// Whether `key` has a note that isn't `page`'s own of this `run` and isn't a live drawing: one
    /// from an earlier run of the program (it ended while drawing), or from this run but old (the
    /// window that drew it is gone), so the page that drew it never finished.
    pub fn unfinished(&self, key: &str, run: &str, page: &str, now: u64) -> bool {
        self.0.get(key).is_some_and(|(r, p, at)| !(r == run && p == page) && (r != run || now.saturating_sub(*at) > DRAWING_STALE_MS))
    }
}

static DRAWING: std::sync::Mutex<Option<Drawing>> = std::sync::Mutex::new(None);
static RUN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Names this run of the program: a note of another is of a run that ended.
fn run() -> &'static str {
    RUN.get_or_init(|| format!("{}-{}", std::process::id(), crate::config::now_ms()))
}

/// Works on the notes, read from their file the first time and written back after a change.
fn drawing<T>(change: bool, f: impl FnOnce(&mut Drawing) -> T) -> T {
    let mut guard = DRAWING.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        // Not kept as none when they can't be read now: the next change would write over them.
        let Ok(text) = crate::config::read_to_change(DRAWING_FILE) else { return f(&mut Drawing::default()) };
        *guard = Some(serde_json::from_str(&text).unwrap_or_default());
    }
    let notes = guard.as_mut().unwrap();
    let out = f(notes);
    if change && let Ok(text) = serde_json::to_string(notes) {
        // (A locked program can't seal: the notes then live as long as it does.)
        let _ = crate::config::write(DRAWING_FILE, &text);
    }
    out
}

/// The page starts drawing a file.
pub fn drawing_set(key: &str, page: &str) {
    if key.len() <= 4096 && page.len() <= 128 {
        drawing(true, |d| d.set(key, run(), page, crate::config::now_ms()));
    }
}

/// The page is done drawing a file.
pub fn drawing_done(key: &str, page: &str) {
    drawing(false, |d| d.done(key, page)).then(|| drawing(true, |_| ()));
}

/// The program is quitting in the ordinary way: the notes of windows that are still there go.
pub fn drawing_quit() {
    if drawing(false, |d| d.quit(run(), crate::config::now_ms())) {
        drawing(true, |_| ());
    }
}

/// Whether the file's last drawing never finished.
pub fn drawing_unfinished(key: &str, page: &str) -> bool {
    drawing(false, |d| d.unfinished(key, run(), page, crate::config::now_ms()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_has_its_blocks_and_keeps_raw_html_for_the_page_to_clean() {
        let html = markdown("# T\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] done\n\n~~gone~~ and a note[^1]\n\n[^1]: the note\n\n<b onclick=\"x()\">raw</b>").unwrap();
        for want in ["<h1>T</h1>", "<table>", "<td>1</td>", "type=\"checkbox\"", "<del>gone</del>", "footnote", "<b onclick=\"x()\">raw</b>"] {
            assert!(html.contains(want), "{want} in {html}");
        }
        // Heading attributes are off: the braces are text, not an `onclick`.
        let h = markdown("# T { onclick=x() }").unwrap();
        assert!(!h.contains("<h1 onclick"), "{h}");
        assert_eq!(markdown(&"a".repeat(MARKDOWN_MAX + 1)), Err("long".into()));
    }

    /// Shapes that nest or grow without limit are refused fast, not read to the end (the worst case
    /// measured is printed by `cargo test -- --nocapture`).
    #[test]
    fn markdown_that_would_nest_without_end_is_refused_quickly() {
        let big = 2 << 20;
        for (name, text) in [
            ("quotes", ">".repeat(big)),
            ("spaced quotes", "> ".repeat(big / 2)),
            ("lists", "- ".repeat(big / 2)),
            ("numbered", "1. ".repeat(big / 3)),
            ("nested lists", (0..2000).map(|i| format!("{}- x\n", "  ".repeat(i % 40))).collect::<String>().repeat(20)),
            ("emphasis", "*a ".repeat(big / 3)),
            ("brackets", "[".repeat(big)),
            ("links", "[a](".repeat(big / 4)),
            ("backticks", "`a".repeat(big / 2)),
            ("html", "<div>".repeat(big / 5)),
            ("table", "|a|b|\n|-|-|\n".to_string() + &"|c|d|\n".repeat(big / 6)),
        ] {
            let t = std::time::Instant::now();
            let r = markdown(&text);
            println!("{name}: {:?} in {} ms", r.as_ref().map(|h| h.len()).map_err(|e| e.clone()), t.elapsed().as_millis());
            assert!(t.elapsed().as_secs() < 20, "{name} took {:?}", t.elapsed());
        }
        assert_eq!(markdown(&">".repeat(100_000)), Err("deep".into()));
        assert!(markdown(&"> a\n".repeat(50)).is_ok());
    }

    /// A note of an earlier run, or an old one of a window that is gone, is a drawing that never
    /// finished; the page's own note, a live window's recent one and no note are not.
    #[test]
    fn a_note_that_is_still_there_means_the_page_never_finished() {
        let mut d = Drawing::default();
        let now = 1_000_000;
        assert!(!d.unfinished("file:a.html", "run1", "pageA", now), "no note");
        d.set("file:a.html", "run1", "pageA", now);
        assert!(!d.unfinished("file:a.html", "run1", "pageA", now + 50_000), "its own page's note is drawing, however long");
        assert!(!d.unfinished("file:a.html", "run1", "pageB", now + 5_000), "another live window's recent drawing");
        assert!(d.unfinished("file:a.html", "run1", "pageB", now + 25_000), "that window is gone: old");
        assert!(d.unfinished("file:a.html", "run1", "pageA2", now + 25_000), "the same window with a new page after a crash");
        assert!(d.unfinished("file:a.html", "run2", "pageA", now + 1), "an earlier run of the program ended drawing it");
        assert!(!d.unfinished("file:b.html", "run2", "pageA", now), "another file");
        // Another page's note isn't taken away by a page that finished; its own is.
        assert!(!d.done("file:a.html", "pageB"));
        assert!(d.unfinished("file:a.html", "run2", "pageA", now + 1));
        assert!(d.done("file:a.html", "pageA"));
        assert!(!d.unfinished("file:a.html", "run2", "pageA", now + 1));
        // Quitting in good order takes away the notes of windows that were heard from lately, not a crashed one's.
        let mut q = Drawing::default();
        q.set("file:alive", "run1", "p1", now);
        q.set("file:crashed", "run1", "p2", now - 10_000);
        q.set("file:earlier", "run0", "p3", now);
        assert!(q.quit("run1", now + 500));
        assert!(!q.unfinished("file:alive", "run2", "p9", now + 1), "the window that was alive left in good order");
        assert!(q.unfinished("file:crashed", "run2", "p9", now + 1), "the one that stopped renewing is a crash");
        assert!(q.unfinished("file:earlier", "run2", "p9", now + 1), "another run's note isn't this one's to take away");
        // Old ones are forgotten and the most is kept.
        d.set("file:old", "run1", "p", 1);
        d.set("file:new", "run1", "p", 1 + DRAWING_KEEP_MS + 5);
        assert!(!d.unfinished("file:old", "run2", "p", 2), "forgotten");
        for i in 0..DRAWING_MOST + 20 {
            d.set(&format!("file:{i}"), "run1", "p", 10 + i as u64);
        }
        assert!(d.0.len() <= DRAWING_MOST);
    }

    #[test]
    fn links_open_only_as_http_https_or_mailto() {
        for ok in ["http://a.example/", "HTTPS://a.example/x?y=1#z", "mailto:me@a.example?subject=hi%20there"] {
            assert!(link(ok).is_ok(), "{ok}");
        }
        for bad in ["mailto:me@a.example?attach=C:/x.txt", "MAILTO:me@a.example?Attachment=x", "mailto:me@a.example?%61ttachment=x", "mailto:me@a.example?%2561ttachment=x", "mailto:me@a.example?att%61ch=C:/x", "mailto:me@a.example?%25252561ttach=x", "javascript:alert(1)", "file:///C:/Windows/System32/calc.exe", "data:text/html,x", "ftp://a.example/", "tel:1", "\\\\host\\share\\x", "C:\\x.bat", "https://a.example/ x", "https://a.example/\n", "https://a.example/\u{202e}x", "//a.example/", "#x", ""] {
            assert!(link(bad).is_err(), "{bad:?}");
        }
    }

    /// The system opens whatever it is handed, so only a file whose own name says it is a page goes.
    #[test]
    fn only_a_saved_page_is_handed_to_the_browser() {
        let dir = crate::config::temp().expect("a scratch folder");
        let write = |n: &str| {
            let p = dir.join(n);
            std::fs::write(&p, "x").unwrap();
            p.display().to_string()
        };
        for ok in ["ok.html", "OK.HTM", "a b.xhtml"] {
            assert!(page(&write(ok)).is_ok(), "{ok}");
        }
        for bad in ["evil.bat", "page.html.exe", "page.html.", ".html", "notes.txt", "page"] {
            assert!(page(&write(bad)).is_err(), "{bad}");
        }
        // A stream of a file, named so, and a name that isn't there.
        assert!(page(&format!("{}:stream", write("stream.html"))).is_err());
        assert!(page(&dir.join("missing.html").display().to_string()).is_err());
        // A folder named like a page.
        let folder = dir.join("folder.html");
        std::fs::create_dir_all(&folder).unwrap();
        assert!(page(&folder.display().to_string()).is_err());
        // A link to a program, named like a page, is the program.
        let program = write("tool.bat");
        let alias = dir.join("alias.html");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&program, &alias).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&program, &alias).is_ok();
        if linked {
            assert!(page(&alias.display().to_string()).is_err());
        }
        // Not on the network.
        assert!(page("\\\\host\\share\\x.html").is_err());
        // Refused by its spelling, before the system is asked about it.
        #[cfg(windows)]
        for p in [r"\/127.0.0.1\share\x.html", r"/\127.0.0.1\share\x.html", r"\??\UNC\127.0.0.1\share\x.html"] {
            assert!(page(p).unwrap_err().starts_with("only a saved"), "{p}");
        }
    }
}
