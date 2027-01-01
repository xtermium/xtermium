//! What xtermium's own page gets of a saved password: a mark that says which one it is, never the
//! password. The page is a browser's: what is in it can't be wiped, and a script that got into it
//! could read it. A mark comes back with whatever the page saves, and is made the password it stands
//! for here (`Marks`), so a save that touches nothing else leaves it as it is; typing over a mark
//! sets a new password, and "" takes it away.
//!
//! `Page` is the only way for a Store or Settings to a window: `wins::tell_others` takes nothing
//! else, and `nothing_goes_to_the_page_bare` (below) looks at the commands.

use crate::config::{Credential, Login, Store};
use crate::settings::Settings;
use crate::shield::Secret;
use serde::Serialize;
use std::sync::Mutex;

/// Starts a mark. No field can hold it: typed and stored text loses its control characters (clean.rs).
const MARK: char = '\u{1}';
/// Where the automation token goes in a text the page makes (the MCP page's commands).
const TOKEN: &str = "{{xtermium-token}}";

/// The sync token of a sign-in just approved, until the page saves it with the account's name.
static ARRIVED: Mutex<Option<Secret>> = Mutex::new(None);

/// Something as a window may have it.
#[derive(Serialize, Clone)]
#[serde(transparent)]
pub struct Page<T>(T);

impl<T> std::ops::Deref for Page<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// What may be sent to a window (`wins::tell_others`).
pub trait ForPage {}
impl<T> ForPage for Page<T> {}
impl<T: ForPage> ForPage for &T {}

fn mark(secret: &mut Secret, name: &str) {
    if !secret.is_empty() {
        *secret = format!("{MARK}{name}").into();
    }
}

impl From<&Store> for Page<Store> {
    fn from(store: &Store) -> Self {
        let mut s = store.clone();
        for c in s.credentials.iter_mut().chain(s.workspaces.iter_mut().flat_map(|w| &mut w.data.credentials)) {
            mark(&mut c.password, &format!("c:{}", c.id));
            if let Some(g) = &mut c.gateway {
                mark(&mut g.password, &format!("g:{}", c.id));
            }
        }
        Page(s)
    }
}

impl From<&Settings> for Page<Settings> {
    fn from(settings: &Settings) -> Self {
        let mut s = settings.clone();
        mark(&mut s.ssh_password, "ssh");
        mark(&mut s.sync_token, "sync");
        mark(&mut s.automation_token, "token");
        Page(s)
    }
}

impl From<Vec<Login>> for Page<Vec<Login>> {
    fn from(mut logins: Vec<Login>) -> Self {
        for l in &mut logins {
            mark(&mut l.password, &format!("l:{}", l.id));
        }
        Page(logins)
    }
}

/// Whether `text` is a mark.
pub fn is_mark(text: &str) -> bool {
    text.starts_with(MARK)
}

/// A sync token that came from the server, kept here; the page gets its mark.
pub fn arrived(token: String) -> String {
    *ARRIVED.lock().unwrap() = Some(token.into());
    format!("{MARK}new")
}

/// What marks stand for: the passwords as they are now.
pub struct Marks<'a> {
    pub credentials: &'a [Credential],
    pub settings: &'a Settings,
}

impl Marks<'_> {
    /// `text` itself unless it is a mark; then what it stands for, "" when that is gone (a login
    /// deleted in another window).
    pub fn real(&self, text: &str) -> Secret {
        self.stands_for(text).unwrap_or_else(|| text.into())
    }

    /// None when `text` is no mark.
    fn stands_for(&self, text: &str) -> Option<Secret> {
        let name = text.strip_prefix(MARK)?;
        let login = |id| self.credentials.iter().find(|c| c.id == id);
        let real = match name.split_once(':') {
            Some(("c", id)) => login(id).map(|c| c.password.clone()),
            Some(("g", id)) => login(id).and_then(|c| c.gateway.as_ref()).map(|g| g.password.clone()),
            Some(("l", id)) => crate::config::login(id).ok().flatten(),
            _ => match name {
                "ssh" => Some(self.settings.ssh_password.clone()),
                "sync" => Some(self.settings.sync_token.clone()),
                "token" => Some(self.settings.automation_token.clone()),
                "new" => Some(ARRIVED.lock().unwrap().clone().unwrap_or_else(|| self.settings.sync_token.clone())),
                _ => None,
            },
        };
        Some(real.unwrap_or_default())
    }

    /// What was typed stays as it is, sealed already.
    fn put_back(&self, sent: &mut Secret) {
        if let Some(real) = sent.open().ok().and_then(|text| self.stands_for(&text)) {
            *sent = real;
        }
    }

    /// Before anything else looks at a store the page sent: cleaning it would take a mark apart.
    pub fn store(&self, sent: &mut Store) {
        for c in &mut sent.credentials {
            self.put_back(&mut c.password);
            if let Some(g) = &mut c.gateway {
                self.put_back(&mut g.password);
            }
        }
    }

    /// The same for its settings.
    pub fn settings(&self, sent: &mut Settings) {
        for s in [&mut sent.ssh_password, &mut sent.sync_token, &mut sent.automation_token] {
            self.put_back(s);
        }
    }

    /// A text of the page's with the automation token in its place.
    pub fn with_token(&self, text: &str) -> String {
        text.replace(TOKEN, &self.settings.automation_token.open().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Gateway;

    fn login(id: &str, password: &str, gateway: &str) -> Credential {
        let gateway = Gateway { host: "gw".into(), password: gateway.into(), ..Default::default() };
        Credential {
            id: id.into(),
            name: id.into(),
            password: password.into(),
            gateway: Some(gateway),
            ..Default::default()
        }
    }

    #[test]
    fn the_page_gets_no_password_and_a_save_keeps_them() {
        let store =
            Store { credentials: vec![login("a", "secret-a", "secret-ga"), login("b", "", "")], ..Default::default() };
        let settings = Settings {
            ssh_password: "secret-ssh".into(),
            sync_token: "secret-sync".into(),
            automation_token: "5ec2e7".into(),
            ..Default::default()
        };
        let marks = Marks { credentials: &store.credentials, settings: &settings };
        let (shown, set) = (Page::from(&store), Page::from(&settings));
        let text = serde_json::to_string(&(&shown, &set)).unwrap();
        assert!(!text.contains("secret") && !text.contains("5ec2e7"), "{text}");
        assert!(
            !shown.credentials[0].password.is_empty() && shown.credentials[1].password.is_empty(),
            "whether there is one shows"
        );

        // Sent back as it came, all is as it was.
        let mut back: Store = serde_json::from_str(&serde_json::to_string(&shown).unwrap()).unwrap();
        marks.store(&mut back);
        assert_eq!(back.credentials, store.credentials);
        let mut back: Settings = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        marks.settings(&mut back);
        back.sanitize();
        assert_eq!(
            (back.ssh_password, back.sync_token, back.automation_token),
            ("secret-ssh".into(), "secret-sync".into(), "5ec2e7".into())
        );

        // Changed, taken away, copied into another login's gateway, and of a login that is gone.
        let mut sent = (*shown).clone();
        let a = sent.credentials[0].password.clone();
        sent.credentials[1].password = "typed".into();
        sent.credentials[1].gateway.as_mut().unwrap().password = a;
        sent.credentials[0].password = "".into();
        let mut gone = login("c", "\u{1}c:c", "\u{1}g:c");
        gone.name = "gone".into();
        sent.credentials.push(gone);
        marks.store(&mut sent);
        let of = |i: usize| {
            let c = &sent.credentials[i];
            [c.password.open().unwrap().to_string(), c.gateway.as_ref().unwrap().password.open().unwrap().to_string()]
        };
        assert_eq!([of(0), of(1), of(2)], [["", "secret-ga"], ["typed", "secret-a"], ["", ""]]);
        assert_eq!(marks.with_token("Bearer {{xtermium-token}}"), "Bearer 5ec2e7");
    }

    /// A `Secret` is written as plain text, which is for the files: every one that is written belongs to
    /// what `Page` puts marks in, above. A new one is added there first, then here.
    #[test]
    fn every_secret_that_is_written_has_a_mark() {
        let mut found = vec![];
        let mut paths = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        while let Some(path) = paths.pop() {
            if path.is_dir() {
                paths.extend(std::fs::read_dir(path).unwrap().map(|f| f.unwrap().path()));
                continue;
            }
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let text = text.split("#[cfg(test)]\nmod tests").next().unwrap_or_default();
            let (mut item, mut serialized, mut skipped) = ("", false, false);
            for line in text.lines().map(str::trim) {
                if line.starts_with("#[derive(") {
                    serialized = line.contains("Serialize");
                } else if let Some((_, name)) =
                    line.split_once("struct ").or_else(|| line.split_once("enum ")).filter(|_| line.ends_with('{'))
                {
                    item = name.trim_end_matches(" {");
                } else if line == "}" {
                    serialized = false; // what follows may be a function's parameters
                } else if line == "#[serde(skip)]" {
                    skipped = true;
                } else if line.contains(':') && line.ends_with(',') && !line.starts_with("//") {
                    let secret = line.split(|c: char| !c.is_alphanumeric()).any(|w| w == "Secret");
                    // (A parenthesis is code, but for a visibility and a tuple in a type.)
                    let code = line.replace("pub(", "").replace("<(", "").contains('(');
                    if secret && serialized && !skipped && !code {
                        found.push(format!("{item} {line}"));
                    }
                    skipped = false;
                }
            }
        }
        found.sort();
        let marked = [
            "Credential pub password: Secret,",
            "Gateway pub password: Secret,",
            "Login pub password: Secret,",
            "Settings pub automation_token: Secret,",
            "Settings pub ssh_password: Secret,",
            "Settings pub sync_token: Secret,",
        ];
        assert_eq!(found, marked);
    }

    /// No command gives a window a Store, Settings, a login or a password but as `Page`.
    #[test]
    fn nothing_goes_to_the_page_bare() {
        for (file, text) in [("main.rs", include_str!("main.rs")), ("agent_guard.rs", include_str!("agent_guard.rs"))] {
            for command in text.split("#[tauri::command]").skip(1) {
                let head = command.split('{').next().unwrap_or_default();
                let gives = head.rsplit_once("->").map_or("", |(_, r)| r);
                let bare =
                    ["Store", "Settings", "Login", "Credential", "Gateway", "Workspace", "Secret"].iter().any(|t| {
                        gives
                            .replace(&format!("Page<{t}>"), "")
                            .replace("Page<Vec<config::Login>>", "")
                            .split(|c: char| !c.is_alphanumeric())
                            .any(|w| w == *t)
                    });
                assert!(!bare, "{file}: {head}");
            }
        }
    }
}
