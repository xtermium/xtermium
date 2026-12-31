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
use serde::Serialize;
use std::sync::Mutex;

/// Starts a mark. No field can hold it: typed and stored text loses its control characters (clean.rs).
const MARK: char = '\u{1}';
/// Where the automation token goes in a text the page makes (the MCP page's commands).
const TOKEN: &str = "{{xtermium-token}}";

/// The sync token of a sign-in just approved, until the page saves it with the account's name.
static ARRIVED: Mutex<Option<String>> = Mutex::new(None);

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

fn mark(secret: &mut String, name: &str) {
    if !secret.is_empty() {
        *secret = format!("{MARK}{name}");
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
    *ARRIVED.lock().unwrap() = Some(token);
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
    pub fn real(&self, text: &str) -> String {
        let Some(name) = text.strip_prefix(MARK) else { return text.into() };
        let login = |id| self.credentials.iter().find(|c| c.id == id);
        match name.split_once(':') {
            Some(("c", id)) => login(id).map(|c| c.password.clone()),
            Some(("g", id)) => login(id).and_then(|c| c.gateway.as_ref()).map(|g| g.password.clone()),
            Some(("l", id)) => crate::config::login(id),
            _ => match name {
                "ssh" => Some(self.settings.ssh_password.clone()),
                "sync" => Some(self.settings.sync_token.clone()),
                "token" => Some(self.settings.automation_token.clone()),
                "new" => Some(ARRIVED.lock().unwrap().clone().unwrap_or_else(|| self.settings.sync_token.clone())),
                _ => None,
            },
        }
        .unwrap_or_default()
    }

    /// Before anything else looks at a store the page sent: cleaning it would take a mark apart.
    pub fn store(&self, sent: &mut Store) {
        for c in &mut sent.credentials {
            c.password = self.real(&c.password);
            if let Some(g) = &mut c.gateway {
                g.password = self.real(&g.password);
            }
        }
    }

    /// The same for its settings.
    pub fn settings(&self, sent: &mut Settings) {
        for s in [&mut sent.ssh_password, &mut sent.sync_token, &mut sent.automation_token] {
            *s = self.real(s);
        }
    }

    /// A text of the page's with the automation token in its place.
    pub fn with_token(&self, text: &str) -> String {
        text.replace(TOKEN, &self.settings.automation_token)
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
            (back.ssh_password.as_str(), back.sync_token.as_str(), back.automation_token.as_str()),
            ("secret-ssh", "secret-sync", "5ec2e7")
        );

        // Changed, taken away, copied into another login's gateway, and of a login that is gone.
        let mut sent = (*shown).clone();
        let a = sent.credentials[0].password.clone();
        sent.credentials[1].password = "typed".into();
        sent.credentials[1].gateway.as_mut().unwrap().password = a;
        sent.credentials[0].password.clear();
        let mut gone = login("c", "\u{1}c:c", "\u{1}g:c");
        gone.name = "gone".into();
        sent.credentials.push(gone);
        marks.store(&mut sent);
        let of = |i: usize| {
            (sent.credentials[i].password.as_str(), sent.credentials[i].gateway.as_ref().unwrap().password.as_str())
        };
        assert_eq!((of(0), of(1), of(2)), (("", "secret-ga"), ("typed", "secret-a"), ("", "")));
        assert_eq!(marks.with_token("Bearer {{xtermium-token}}"), "Bearer 5ec2e7");
    }

    /// No command gives a window a Store, Settings or saved logins but as `Page`.
    #[test]
    fn nothing_goes_to_the_page_bare() {
        for (file, text) in [("main.rs", include_str!("main.rs")), ("agent_guard.rs", include_str!("agent_guard.rs"))] {
            for command in text.split("#[tauri::command]").skip(1) {
                let head = command.split('{').next().unwrap_or_default();
                let gives = head.rsplit_once("->").map_or("", |(_, r)| r);
                let bare = ["Store", "Settings", "Login"].iter().any(|t| {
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
