// A GUI app on Windows: no console window, in debug builds too.
#![windows_subsystem = "windows"]

//! The backend: sessions, terminals, SSH/SFTP/RDP and tunnels, exposed to the UI (`ui/`) as
//! Tauri commands. Terminal and RDP output streams to the UI over per-tab channels.

mod agent_guard;
mod agent_history;
mod agent_log;
mod agent_mcp;
mod automation;
mod clean;
mod cli;
mod config;
mod containers;
mod coop;
mod coop_log;
mod explorer;
mod files;
mod ftp;
mod flatpak;
mod flow;
mod handoff;
mod formats;
mod instance;
mod kvm;
mod lock;
mod ports;
mod broadcast;
mod pane;
mod paths;
mod peer;
mod picture;
mod certs;
mod fido;
mod profiles;
mod prompt;
mod rdp;
#[allow(dead_code)] // each binary uses one direction of the protocol
mod rdp_proto;
mod send;
mod send_files;
mod s3;
mod seal;
mod settings;
mod shield;
mod shown;
mod snapshot;
mod sound;
mod preview;
mod ssh;
mod sshkeys;
mod stats;
mod support;
mod sync;
mod telnet;
mod textfile;
mod term;
mod tray;
mod turn;
mod updater;
mod vault;
mod vnc;
mod web;
mod wins;

use config::{Kind, Session, Store};
use prompt::Prompter;
use serde::Serialize;
use shown::Page;
use settings::{Scheme, Settings};
use shield::Secret;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State};

enum Tab {
    Term(Box<term::Tab>),
    Rdp(Box<rdp::RdpTab>),
    Vnc(Box<vnc::VncTab>),
    /// A Files session's tab: its server's column (`files_tab`).
    Files(Box<FilesTab>),
    /// This computer's column of a Files tab, under a number of its own, so the panel's commands
    /// (`files`, a paste `from` it) work between the columns as between two tabs. Never one for
    /// assistants' tools: `files_browser` and agent_guard don't know it.
    Local(files::Browser),
}

/// A Files tab: the server's column, and the number of this computer's (`Tab::Local`).
pub(crate) struct FilesTab {
    /// As it connects: its shared login filled in (`Store::resolve`).
    session: Session,
    /// The server's files, opened again when they failed (`files_browser`).
    files: Option<files::Browser>,
    local: u32,
}

/// What `files_tab` opened: the tab, which is the server's column, and this computer's column.
#[derive(Serialize)]
struct FilesTabIds {
    id: u32,
    local: u32,
}

pub struct App {
    /// The workspace in use: its sessions, logins, tunnels… (config::workspace names it).
    store: Mutex<Store>,
    /// The other workspaces, with an empty place for the one in use (`Store::split`).
    rest: Mutex<Store>,
    /// The stored sessions couldn't be read, nor put aside: nothing may be saved over them, or synced.
    unread: std::sync::atomic::AtomicBool,
    /// The same of the settings: these are the defaults, not the person's.
    unread_settings: std::sync::atomic::AtomicBool,
    /// One-line message for the user (load errors).
    notice: Mutex<String>,
    /// Some(recoverable) while the data key is missing and the stored files can't be read yet.
    locked: Mutex<Option<bool>>,
    settings: Mutex<Settings>,
    dark: AtomicBool,
    tabs: Mutex<HashMap<u32, Tab>>,
    pub next_id: AtomicU32,
    /// Editor tabs (TextFile.svelte), by the number each took: what a Co-op ring shows of one.
    pub texts: Mutex<HashMap<u32, coop::TextTab>>,
    /// How a tab's file panel reaches files when that was switched in the panel (`files_use`):
    /// "sftp" or "smb", for as long as the tab is open.
    pub files_how: Mutex<HashMap<u32, &'static str>>,
    /// The Containers tabs' places (`containers_tab`), by the number each took. Kept apart from
    /// `tabs` on purpose: no terminal or file tool finds one by its number, so none of them can
    /// act on a place without the rules of the tools that are made for it.
    places: Mutex<HashMap<u32, Arc<containers::PlaceTab>>>,
    /// The tabs broadcast types into, by window (wins.rs): the ones ticked in its tab strip, empty
    /// while it's off there.
    broadcast: Mutex<HashMap<String, HashSet<u32>>>,
    /// Each window's open tabs, stored together to reopen next time: as text, readable while xtermium is sealed
    /// too, when they wait here to be written.
    open_tabs: Mutex<std::collections::BTreeMap<String, shield::Shielded>>,
    tunnels: Mutex<HashMap<String, flow::Running>>,
    prompter: Prompter,
    replies: Arc<Mutex<HashMap<u32, prompt::Reply>>>,
    /// Automation `open` requests waiting for the UI's tab id (0: opened outside xtermium).
    opens: Mutex<HashMap<u32, tokio::sync::oneshot::Sender<u32>>>,
    /// The running automation server: its port and token, and the task.
    automation: Mutex<Option<Serving>>,
    automation_error: Arc<Mutex<String>>,
    /// The folder this start was asked to open a local shell in ("Open in xtermium"), until the
    /// window has booted and taken it.
    here: Mutex<Option<String>>,
}

/// Starts, restarts or stops the automation server to match the settings.
fn apply_automation(app: &App, handle: &AppHandle) {
    let s = app.settings.lock().unwrap().clone();
    let want = (s.automation && !s.automation_token.is_empty()).then_some((s.automation_port, s.automation_token, s.automation_network));
    let mut running = app.automation.lock().unwrap();
    if running.as_ref().map(|(p, t, n, _)| (*p, t.clone(), *n)) == want {
        return;
    }
    let old = running.take().map(|(.., task)| task);
    if let Some(task) = &old {
        task.abort();
    }
    app.automation_error.lock().unwrap().clear();
    // Published by the new server once it listens (`serving`): until then the port may be anyone's.
    *automation::ENDPOINT.lock().unwrap() = None;
    automation::STARTING.store(want.is_some(), Relaxed);
    if let Some((port, token, network)) = want {
        let (h, error) = (handle.clone(), app.automation_error.clone());
        let t = token.clone();
        let task = tauri::async_runtime::spawn(async move {
            // The old one lets go of the port first, which is most often the same one.
            if let Some(old) = old {
                let _ = old.await;
            }
            if let Err(e) = automation::serve(h, port, t, network).await {
                *automation::ENDPOINT.lock().unwrap() = None;
                automation::STARTING.store(false, Relaxed);
                *error.lock().unwrap() = format!("port {port}: {e}");
            }
        });
        *running = Some((port, token, network, task));
    }
}

/// The server listens: agent tabs may be given it now. Unless the settings have moved on meanwhile.
fn serving(app: &App, port: u16, token: &Secret, network: bool) {
    let running = app.automation.lock().unwrap();
    if running.as_ref().is_some_and(|(p, t, n, _)| (*p, t, *n) == (port, token, network)) {
        *automation::ENDPOINT.lock().unwrap() = Some((port, token.clone()));
        automation::STARTING.store(false, Relaxed);
    }
}

/// The automation server running: its port, token, whether it's on the network, and its task.
type Serving = (u16, Secret, bool, tauri::async_runtime::JoinHandle<()>);

type Res<T> = Result<T, String>;

fn fail(e: anyhow::Error) -> String {
    format!("{e:#}")
}

impl App {
    /// Terminal look for a session under the current settings.
    fn look(&self, s: &Session) -> term::Look {
        let st = self.settings.lock().unwrap().clone();
        let base = term::scheme_palette(st.scheme(self.dark.load(Relaxed)));
        let (font, font_size, palette) = if st.override_sessions {
            (st.font.clone(), st.font_size, base)
        } else {
            // The global size (and font zoom) scales each session's own size, 14 being 1×.
            let size = s.style.font_size * st.font_size / Settings::default().font_size;
            (s.style.font.clone(), size, term::palette(&s.style, base))
        };
        let bg = term::rgb32(palette.background);
        term::Look {
            font,
            font_size,
            palette,
            scrollback: st.scrollback,
            scroll_on_output: st.scroll_on_output,
            cursor: st.cursor,
            cursor_blink: st.cursor_blink,
            line_height: st.line_height.clamp(0.8, 2.0),
            copy_on_select: st.copy_on_select,
            right_click_paste: st.right_click_paste,
            strip_paste: st.strip_paste,
            log: match s.log.as_str() {
                "on" => true,
                "off" => false,
                _ => st.log_to_file,
            },
            log_to: term::LogTo {
                encrypt: st.log_encrypt,
                path: if s.log_path.is_empty() { st.log_path.clone() } else { s.log_path.clone() },
                append: st.log_append,
                leave_out: Arc::new(st.log_leave_out.iter().filter_map(|p| regex::RegexBuilder::new(p).size_limit(1 << 20).build().ok()).collect()),
            },
            highlights: Arc::new(settings::Highlight::compile(st.highlight, &st.highlights, bg)),
        }
    }

    /// Re-style every open terminal (settings or light/dark mode changed).
    fn restyle(&self) {
        for t in self.tabs.lock().unwrap().values() {
            if let Tab::Term(t) = t {
                t.set_look(self.look(&t.session));
            }
        }
    }

    /// Stores every workspace. One write at a time, of the data as it is when it starts: of two
    /// saves racing (the UI's run off the main thread), the newer is the one left on disk.
    fn save_store(&self) -> Res<()> {
        static WRITING: Mutex<()> = Mutex::new(());
        let _one = WRITING.lock().unwrap();
        self.writable()?;
        self.whole()?.save().map_err(fail)
    }

    /// Every workspace's data, to be written, sent or backed up: never what sealing leaves in its place.
    fn whole(&self) -> Res<Store> {
        let _in_place = EMPTYING.read().unwrap();
        seal::check()?;
        Ok(self.all())
    }

    /// Reads the saved SSH session of this id, in whichever workspace, with its id.
    fn saved_ssh<T>(&self, id: &str, read: impl FnOnce(&config::Ssh) -> T) -> Option<(String, T)> {
        let mut all = self.all();
        match &all.session_by_id_mut(id)?.kind {
            config::Kind::Ssh(ssh) => Some((id.to_string(), read(ssh))),
            _ => None,
        }
    }

    /// Stores the settings, unless the stored ones couldn't be read and are still there.
    fn keep_settings(&self, settings: &Settings) -> Res<()> {
        if self.unread_settings.load(Relaxed) {
            return Err(
                "Your settings couldn't be read, so nothing is saved over them. Restart xtermium to try again.".into(),
            );
        }
        settings.save().map_err(|e| format!("settings: {e:#}"))
    }

    fn writable(&self) -> Res<()> {
        match self.unread.load(std::sync::atomic::Ordering::Relaxed) {
            true => Err("Your sessions couldn't be read, so nothing is saved over them. Restart xtermium to try again.".into()),
            false => Ok(()),
        }
    }

    /// Every workspace's data, as stored and synced.
    fn all(&self) -> Store {
        let store = self.store.lock().unwrap();
        self.rest.lock().unwrap().join(&config::workspace(), &store)
    }

    /// Takes every workspace's data; the workspace in use stays, unless `all` lacks it.
    fn set_all(&self, all: Store) {
        let mut ws = config::workspace();
        if !all.workspaces.iter().any(|w| w.name == ws) {
            ws.clear();
        }
        self.use_workspace(all, &ws);
    }

    fn use_workspace(&self, mut all: Store, ws: &str) {
        // Whatever brought this store (a load, a clone, a sync, a restore): every workspace,
        // session and folder in it has an id of its own from here on.
        all.own_ids();
        let (data, rest) = all.split(ws);
        config::set_workspace(ws);
        self.settings.lock().unwrap().workspace = ws.into();
        *self.store.lock().unwrap() = data;
        *self.rest.lock().unwrap() = rest;
    }

    fn workspaces(&self) -> Vec<String> {
        self.rest.lock().unwrap().workspaces.iter().map(|w| w.name.clone()).collect()
    }

    /// Every workspace, the default one ("") first: its id, name and colour. The one in use is
    /// read from `store`, where its record is while it's out of `rest`.
    fn workspace_list(&self) -> Vec<Place> {
        let ws = config::workspace();
        let store = self.store.lock().unwrap();
        let rest = self.rest.lock().unwrap();
        let of = |name: &str, d: &Store| {
            let d = if name == ws { &*store } else { d };
            Place { id: d.id.clone(), name: name.into(), color: d.color.clone() }
        };
        std::iter::once(of("", &rest)).chain(rest.workspaces.iter().map(|w| of(&w.name, &w.data))).collect()
    }

    fn in_use(&self) -> Workspaces {
        Workspaces {
            workspace_list: self.workspace_list(),
            workspaces: self.workspaces(),
            workspace: config::workspace(),
            store: Page::from(&*self.store.lock().unwrap()),
        }
    }

    /// Runs `f` with what the page's marks for saved passwords stand for (shown.rs).
    fn marks<R>(&self, f: impl FnOnce(shown::Marks) -> R) -> R {
        let settings = self.settings.lock().unwrap().clone();
        f(shown::Marks { credentials: &self.store.lock().unwrap().credentials, settings: &settings })
    }

    /// Keeps a restore point of everything as it is now (snapshot.rs): a full backup's contents
    /// and the saved logins.
    fn snapshot(&self, reason: &str) -> Res<()> {
        self.snapshot_with(reason, None)
    }

    /// With the window's `background` in it too, where that is about to be replaced (`replace_all`).
    fn snapshot_with(&self, reason: &str, background: Option<&String>) -> Res<()> {
        let known = config::Known::with(|k| k.clone()).map_err(fail)?;
        let text = backup(&self.whole()?, &self.settings.lock().unwrap(), &known).map_err(fail)?;
        let mut text = with_logins(&text, &config::logins_text().map_err(fail)?).map_err(fail)?;
        if let Some(data) = background {
            let mut t: toml::Table = toml::from_str(&text).map_err(|e| e.to_string())?;
            t.insert(BACKGROUND_DATA.into(), data.clone().into());
            text = toml::to_string_pretty(&t).map_err(|e| e.to_string())?;
        }
        snapshot::take(&text, reason).map_err(fail)
    }

    /// Reads everything stored, once the data key is available: as xtermium starts, and when it is opened after
    /// being sealed, which may be with tabs open.
    fn load(&self) {
        self.unread_settings.store(false, Relaxed);
        let (mut settings, unread_settings) = match Settings::read() {
            Ok(s) => (s, String::new()),
            // Out of the way of the save below and every later one.
            Err(e) => (Settings::default(), match config::set_aside("settings") {
                Ok(kept) => format!("Your settings couldn't be read ({e:#}), so these are the defaults. The old file is kept as {kept}."),
                Err(_) => {
                    self.unread_settings.store(true, Relaxed);
                    format!("Your settings couldn't be read ({e:#}), so these are the defaults. Restart xtermium to try again; nothing is saved over them until then.")
                }
            }),
        };
        // Not over a file that is still there and may be readable again at the next start.
        if settings.ensure_token() {
            let _ = self.keep_settings(&settings);
        }
        if settings.high_priority {
            let _ = support::priority();
        }
        config::set_workspace(&settings.workspace);
        let notice = match Store::load() {
            Ok(mut s) => {
                // Website sessions saved before they had profiles get theirs; profiles of sessions
                // that are gone go.
                let (changed, profiles) = s.own_profiles();
                // Ids too, kept from the first start that gives them: the tabs to reopen name
                // their workspace by its id.
                if s.own_ids() || changed {
                    let _ = s.save();
                }
                // (An open tab's website may be of a session that is gone.)
                if !seal::sealed() || seal::at_start() {
                    web::sweep_sites(&profiles);
                }
                self.set_all(s);
                self.unread.store(false, std::sync::atomic::Ordering::Relaxed);
                unread_settings
            }
            // An empty list saved over them, or synced to the other computers, would lose them for good.
            Err(e) => match config::set_aside("sessions") {
                Ok(kept) => {
                    // As a computer that never synced: the next sync asks which copy to keep.
                    let _ = sync::State::default().save();
                    format!("Your sessions couldn't be read ({e:#}). The file is kept as {kept}; a restore point brings back an earlier copy (Settings › Import and export). {unread_settings}")
                }
                Err(_) => {
                    self.unread.store(true, std::sync::atomic::Ordering::Relaxed);
                    format!("Your sessions couldn't be read ({e:#}). Restart xtermium to try again; nothing is saved over them until then. {unread_settings}")
                }
            },
        };
        settings.workspace = config::workspace();
        apply_defaults(&settings);
        // Encrypts the old plain-text known_hosts / known_rdp now rather than on first connect.
        let notice = match config::Known::with(|_| ()) {
            Ok(()) => notice,
            // Left there it stops every SSH connection and every restore point.
            Err(e) => {
                let keys = match config::set_aside("known") {
                    Ok(kept) => {
                        // As a computer that never synced, so an empty list isn't pushed over the cloud copy.
                        let _ = sync::State::default().save();
                        format!(
                            "Your trusted server keys couldn't be read ({e:#}), so servers are asked about again. The file is kept as {kept}."
                        )
                    }
                    Err(_) => format!("could not load trusted server keys: {e:#}"),
                };
                format!("{keys} {notice}").trim_end().to_string()
            }
        };
        *self.settings.lock().unwrap() = settings;
        *self.locked.lock().unwrap() = None;
        let notice = match lock::start() {
            Some(lost) => format!("{lost} {notice}"),
            None => notice,
        };
        // The daily restore point, of data that loaded.
        let notice = if notice.is_empty() && snapshot::due() {
            self.snapshot("daily").err().map(|e| format!("could not keep a restore point: {e}")).unwrap_or_default()
        } else {
            notice
        };
        let mut n = self.notice.lock().unwrap();
        if !notice.is_empty() {
            *n = notice;
        }
    }
}

fn apply_defaults(s: &Settings) {
    ssh::set_defaults(ssh::Defaults {
        user: s.ssh_user.clone(),
        key: s.ssh_key.clone(),
        password: s.ssh_password.clone(),
        ciphers: s.ssh_ciphers.clone(),
        keepalive: s.ssh_keepalive,
        compression: s.ssh_compression,
    });
    sshkeys::set_dir(&s.ssh_keys_dir);
    rdp::set_clipboard(s.rdp_clipboard);
}

#[derive(Serialize)]
struct Boot {
    store: Page<Store>,
    notice: String,
    /// Some(recoverable) when the UI must ask for the recovery passphrase first.
    locked: Option<bool>,
    /// The lock (lock.rs) is on: the lock screen comes first.
    lock: bool,
    /// xtermium is sealed (seal.rs): there is no data in the rest of this, and the page boots again once it's
    /// open. Until it does it may do no more than while sealed (`EMPTY_PAGES`).
    sealed: bool,
    recovery: bool,
    /// What is saved now can't be read again at the next start (`config::unkept`).
    unkept: bool,
    settings: Page<Settings>,
    /// Tabs to reopen (Settings > General), empty unless that's on, and the names they were given.
    tabs: Vec<Session>,
    labels: Vec<String>,
    /// The id of the workspace each of those tabs was opened in (none for one never recorded).
    tab_workspaces: Vec<String>,
    tab_grouped: Vec<String>,
    tab_groups: Vec<config::TabGroup>,
    /// Every workspace with its id and colour, the default one first.
    workspace_list: Vec<Place>,
    /// Workspaces besides the default one, and the one in use ("" the default).
    workspaces: Vec<String>,
    workspace: String,
    schemes: &'static [Scheme],
    /// SSH ciphers xtermium can use, best first.
    ciphers: &'static [&'static str],
    version: &'static str,
    os: &'static str,
}

/// The windows that booted while xtermium was sealed: their page has no sessions, settings or tabs to reopen,
/// and what it would save is that.
static EMPTY_PAGES: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

#[tauri::command]
fn boot(app: State<App>, window: tauri::Window) -> Boot {
    // What is done once, at the start, is the first window's.
    let first = window.label() == "main";
    // One lock: guards taken inside the literal below live until it's built.
    let settings = app.settings.lock().unwrap().clone();
    // Before the literal: it locks the store, which a guard in the literal would still hold.
    let workspace_list = app.workspace_list();
    let sealed = seal::sealed();
    {
        let (mut empty, label) = (EMPTY_PAGES.lock().unwrap(), window.label().to_string());
        if sealed {
            empty.insert(label)
        } else {
            empty.remove(&label)
        };
    }
    let first = first && !sealed;
    let mut tabs = if first && settings.restore_tabs { config::Tabs::load() } else { config::Tabs::default() };
    // Started from a folder in File Explorer: its shell opens after the tabs put back, and shows.
    if let Some(dir) = first.then(|| app.here.lock().unwrap().take()).flatten() {
        tabs.labels.resize(tabs.tabs.len(), String::new());
        tabs.tabs.push(instance::shell_in(&dir));
        tabs.labels.push(String::new());
    }
    Boot {
        store: Page::from(&*app.store.lock().unwrap()),
        notice: app.notice.lock().unwrap().clone(),
        locked: *app.locked.lock().unwrap(),
        lock: lock::is_locked(),
        sealed,
        recovery: config::has_recovery(),
        unkept: config::unkept(),
        tabs: tabs.tabs,
        labels: tabs.labels,
        tab_workspaces: tabs.workspaces,
        tab_grouped: tabs.grouped,
        tab_groups: tabs.groups,
        workspace_list,
        workspaces: app.workspaces(),
        workspace: config::workspace(),
        settings: Page::from(&settings),
        schemes: settings::SCHEMES,
        ciphers: &ssh::CIPHERS,
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
    }
}

/// Stores workspace `workspace`'s sessions, cleaned (clean.rs); returns them as stored. One sent
/// just before a switch lands in the workspace it came from. Off the main thread: cleaning,
/// encrypting and writing 2000 sessions take 8 ms (47 ms in a debug build), on every edit. The UI
/// sends one save at a time, so they land in order.
#[tauri::command]
async fn save_store(
    handle: AppHandle,
    window: tauri::Window,
    store: serde_json::Value,
    workspace: String,
) -> Res<Page<Store>> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut store = sent_store(store)?;
        let app = handle.state::<App>();
        // First thing, so a switch, import or restore asked for after this save comes after it.
        let switching = switching()?;
        app.marks(|m| m.store(&mut store));
        store.sanitize();
        store.workspaces.clear();
        let in_use = workspace == config::workspace();
        // A page whose store has no id, where there is one, still shows the nothing it was left with while xtermium
        // was sealed: saved, that would be all there is.
        let held = if in_use {
            Some(app.store.lock().unwrap().id.clone())
        } else {
            app.rest.lock().unwrap().data(&workspace).map(|d| d.id)
        };
        if store.id.is_empty() && held.is_some_and(|id| !id.is_empty()) {
            return Err("Your sessions weren't loaded yet, so this wasn't saved. Try again.".into());
        }
        if in_use {
            // A workspace's id is given once, here: a save can't change it.
            let mut held = app.store.lock().unwrap();
            if !held.id.is_empty() {
                store.id = held.id.clone();
            }
            store.stamp(&held, config::now_ms());
            *held = store.clone();
        } else {
            let mut rest = app.rest.lock().unwrap();
            *rest = rest.join(&workspace, &store);
        }
        drop(switching);
        app.save_store()?;
        let store = Page::from(&store);
        if in_use {
            wins::tell_others(&handle, window.label(), "store", &store);
        }
        Ok(store)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The store the UI asks to save. Reading a file skips a session it can't read; a save mustn't,
/// or the session just edited would be gone without a word.
fn sent_store(sent: serde_json::Value) -> Res<Store> {
    let sessions = sent["session"].as_array().cloned().unwrap_or_default();
    for s in sessions {
        let name = s["name"].as_str().unwrap_or_default().to_string();
        serde_json::from_value::<config::Session>(s)
            .map_err(|e| format!("The session \"{name}\" has a value that can't be saved ({e})."))?;
    }
    serde_json::from_value(sent).map_err(|e| e.to_string())
}

/// Held while the data in memory changes as a whole (a workspace switch or move, an import, a
/// restore) and while a save lands in it (`save_store`): a save racing a switch still goes to the
/// workspace it came from, and one sent before an import or a restore doesn't undo it.
static SWITCHING: Mutex<()> = Mutex::new(());

/// `SWITCHING`, for who changes the data: not while xtermium is sealed, when it isn't there.
fn switching() -> Res<std::sync::MutexGuard<'static, ()>> {
    let held = SWITCHING.lock().unwrap();
    seal::check()?;
    Ok(held)
}

/// Held while sealing takes the sessions from memory, so that nobody finds them gone before it reads that
/// xtermium is sealed (`App::whole`, agent_guard.rs `look`).
static EMPTYING: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum WorkspaceOp {
    Switch { name: String },
    Add { name: String },
    Rename { name: String, to: String },
    Delete { name: String },
    /// A copy of workspace `name`'s sessions and folders, named "<name> (clone)".
    Clone { name: String },
    /// The sessions and folders of workspace `from` come into `to` (config.rs `sync_sessions`).
    Sync { from: String, to: String },
}

/// A workspace as the UI lists it.
#[derive(Serialize, Clone)]
struct Place {
    id: String,
    name: String,
    color: String,
}

#[derive(Serialize, Clone)]
struct Workspaces {
    /// Every workspace with its id and colour, the default one first (`workspaces` has the
    /// others' names alone).
    workspace_list: Vec<Place>,
    workspaces: Vec<String>,
    workspace: String,
    /// The data of the workspace in use.
    store: Page<Store>,
}

impl shown::ForPage for Workspaces {}

/// Settings > Workspaces, and the sidebar's switcher. The default workspace ("") always stays.
#[tauri::command]
fn workspace(app: State<App>, window: tauri::Window, op: WorkspaceOp) -> Res<Workspaces> {
    let w = workspace_op(&app, op)?;
    wins::tell_others(window.app_handle(), window.label(), "workspaces", &w);
    Ok(w)
}

/// What `workspace` does; automation (automation.rs) switches workspaces with it too.
fn workspace_op(app: &App, op: WorkspaceOp) -> Res<Workspaces> {
    let _switching = switching()?;
    let ws = config::workspace();
    let taken = |n: &str| app.workspaces().iter().any(|w| w == n);
    let valid = |n: &str| -> Res<String> {
        let n = n.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string();
        if n.is_empty() {
            return Err("Give the workspace a name.".into());
        }
        if n.chars().count() > 24 {
            return Err("Keep the name short: 24 characters at most.".into());
        }
        if taken(&n) {
            return Err(format!("There is a workspace named {n} already."));
        }
        Ok(n)
    };
    match op {
        WorkspaceOp::Switch { name } if name == ws => {}
        WorkspaceOp::Switch { name } => {
            if !name.is_empty() && !taken(&name) {
                return Err(format!("No workspace named {name}."));
            }
            app.use_workspace(app.all(), &name);
        }
        WorkspaceOp::Add { name } => {
            let name = valid(&name)?;
            let data = Store { id: vault::hex(&vault::random::<16>()), ..Default::default() };
            app.rest.lock().unwrap().workspaces.push(config::Workspace { name, data });
        }
        WorkspaceOp::Rename { name, to } => {
            if !taken(&name) {
                return Err(format!("No workspace named {name}."));
            }
            let to = valid(&to)?;
            let mut rest = app.rest.lock().unwrap();
            if let Some(w) = rest.workspaces.iter_mut().find(|w| w.name == name) {
                w.name = to.clone();
            }
            drop(rest);
            if ws == name {
                config::set_workspace(&to);
                app.settings.lock().unwrap().workspace = to;
            }
        }
        WorkspaceOp::Delete { name } => {
            if name.is_empty() {
                return Err("The default workspace stays.".into());
            }
            if ws == name {
                app.use_workspace(app.all(), "");
            }
            // Its own background goes with it.
            let id = app.rest.lock().unwrap().workspaces.iter().find(|w| w.name == name).map(|w| w.data.id.clone());
            if let Some(id) = id.filter(|id| app.settings.lock().unwrap().workspace_backgrounds.remove(id).is_some()) {
                config::remove(&format!("background-{id}"));
            }
            app.rest.lock().unwrap().workspaces.retain(|w| w.name != name);
        }
        WorkspaceOp::Clone { name } => {
            let mut all = app.all();
            let data = all.data(&name).ok_or_else(|| format!("No workspace named {name}."))?;
            let to = clone_name(if name.is_empty() { "Default" } else { &name }, |n| n.is_empty() || taken(n));
            all.workspaces.push(config::Workspace { name: to, data });
            all.own_profiles(); // the copies' websites sign in on their own
            app.use_workspace(all, &ws);
        }
        WorkspaceOp::Sync { from, to } => {
            let known = |n: &str| n.is_empty() || taken(n);
            if !known(&from) || !known(&to) {
                return Err("Pick two workspaces there are.".into());
            }
            if from == to {
                return Err("Pick two different workspaces.".into());
            }
            app.snapshot("before-sync")?;
            let mut all = app.all();
            let src = all.data(&from).unwrap_or_default();
            if let Some(d) = all.data_mut(&to) {
                d.sync_sessions(&src, &to);
            }
            all.own_profiles();
            app.use_workspace(all, &ws);
        }
    }
    app.save_store()?;
    let settings = app.settings.lock().unwrap().clone();
    app.keep_settings(&settings)?;
    Ok(app.in_use())
}

/// "<name> (clone)", or "<name> (clone 2)" and so on if that's `taken`, cut to fit 24 characters.
fn clone_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    (1..)
        .map(|n| {
            let tag = if n == 1 { " (clone)".to_string() } else { format!(" (clone {n})") };
            let base: String = name.chars().take(24 - tag.chars().count()).collect();
            format!("{}{tag}", base.trim_end())
        })
        .find(|n| !taken(n))
        .unwrap()
}

/// Moves sessions (by index in the workspace in use) and folders (with everything in them) to
/// workspace `to`; returns the workspace in use.
#[tauri::command]
fn move_to_workspace(app: State<App>, window: tauri::Window, to: String, sessions: Vec<usize>, folders: Vec<String>) -> Res<Workspaces> {
    let w = move_op(&app, &to, |_| Ok((sessions, folders)))?;
    wins::tell_others(window.app_handle(), window.label(), "workspaces", &w);
    Ok(w)
}

/// What `move_to_workspace` does; automation (automation.rs) moves sessions with it too. `pick` says which
/// from the store as it is under the lock: indices found before it could name other sessions by now.
fn move_op(app: &App, to: &str, pick: impl FnOnce(&Store) -> Res<(Vec<usize>, Vec<String>)>) -> Res<Workspaces> {
    let _switching = switching()?;
    if to == config::workspace() {
        return Err("They're in that workspace already.".into());
    }
    if !to.is_empty() && !app.workspaces().iter().any(|w| w == to) {
        return Err(format!("No workspace named {to}."));
    }
    let mut held = app.store.lock().unwrap();
    let (sessions, folders) = pick(&held)?;
    let moved = held.take_out(&sessions, &folders);
    drop(held);
    let mut rest = app.rest.lock().unwrap();
    let (mut there, others) = rest.clone().split(to);
    there.put_in(moved);
    *rest = others.join(to, &there);
    drop(rest);
    app.save_store()?;
    Ok(app.in_use())
}

/// The passwords saved when asked for (Settings > Saved logins), every workspace's.
#[tauri::command]
fn saved_logins() -> Res<Page<Vec<config::Login>>> {
    config::logins(|l| Page::from(l.clone())).map_err(fail)
}

/// Puts a saved password the page has the mark of on the clipboard, or a text of its own with the
/// automation token in place: neither goes through the page. As the lock's settings, it takes an
/// unlock first where there is a lock.
#[tauri::command]
async fn secret_copy(app: State<'_, App>, text: String) -> Res<()> {
    if !lock::confirmed() {
        return Err("Confirm it's you first.".into());
    }
    let real = zeroize::Zeroizing::new(app.marks(|m| Ok::<_, String>(m.with_token(m.real(&text).open()?.as_str())))?);
    if real.is_empty() {
        return Err("That password is gone.".into());
    }
    term::clipboard(|c| c.set_text(real.as_str())).ok_or("The clipboard couldn't be reached.".into())
}


/// Changes a saved password; None forgets it.
#[tauri::command]
fn set_login(id: String, password: Option<String>) -> Res<()> {
    match password {
        // Sent back as it was shown: nothing was typed.
        Some(p) if shown::is_mark(&p) => Ok(()),
        Some(p) => config::remember(&id, p).map_err(fail),
        None => {
            config::forget(&id);
            Ok(())
        }
    }
}

/// Says why the system refused a setting. That one alone goes back to what it was: the page sends all of
/// them together, and one that can't be had mustn't keep the others from being saved.
fn refused(window: &tauri::Window, why: String) {
    let _ = window.emit_to(window.label(), "settings-trouble", why);
}

/// Stores and applies the settings; returns them as stored (an empty object resets to defaults).
#[tauri::command]
fn save_settings(app: State<App>, window: tauri::Window, mut settings: Settings) -> Res<Page<Settings>> {
    app.marks(|m| m.settings(&mut settings));
    settings.sanitize();
    // The automation token only changes when "New token" sends one: a save without it (a reset,
    // an older copy of the settings) keeps the one there is.
    if settings.automation_token.is_empty() {
        settings.automation_token = app.settings.lock().unwrap().automation_token.clone();
    }
    settings.ensure_token();
    // Only switching changes the workspace (`workspace`), never a copy of the settings; only
    // `background_set` changes what a background is (a copy can still change how much shows,
    // how a picture fits and the colour a shader is seen through).
    settings.workspace = config::workspace();
    let have = app.settings.lock().unwrap().clone();
    // What assistants may always do is given and taken back by its own commands (agent_guard.rs):
    // neither a window's older copy nor a restored backup changes it.
    settings.agent_grants = have.agent_grants.clone();
    if settings.start_at_login != have.start_at_login && profiles::id() == profiles::DEFAULT {
        if let Err(e) = support::autostart(window.app_handle(), settings.start_at_login) {
            refused(&window, format!("Start at login: {e}"));
            settings.start_at_login = have.start_at_login;
        }
    }
    if settings.high_priority
        && !have.high_priority
        && let Err(e) = support::priority()
    {
        refused(&window, e);
        settings.high_priority = false;
    }
    let theirs = std::mem::take(&mut settings.workspace_backgrounds);
    settings.workspace_backgrounds = have.workspace_backgrounds.clone();
    let looks = |b: &mut settings::Background, from: &settings::Background| (b.show, b.fit, b.tint) = (from.show, from.fit.clone(), from.tint.clone());
    for (id, b) in &mut settings.workspace_backgrounds {
        if let Some(t) = theirs.get(id) {
            looks(b, t);
        }
    }
    let global = std::mem::replace(&mut settings.background, have.background.clone());
    looks(&mut settings.background, &global);
    // Again: a workspace's own that `background_set` just emptied goes here.
    settings.sanitize();
    commit_settings(&app, window.app_handle(), window.label(), settings)
}

/// Makes `settings` the ones in use: applies them (SSH defaults, automation, the tray, terminals'
/// looks), stores them and tells the windows other than `from`, which has them.
/// A save from the UI (`save_settings`) and settings pulled by sync both end here.
fn commit_settings(app: &App, handle: &AppHandle, from: &str, settings: Settings) -> Res<Page<Settings>> {
    let old = std::mem::replace(&mut *app.settings.lock().unwrap(), settings.clone());
    apply_defaults(&settings);
    apply_automation(app, handle);
    tray::apply(handle, settings.keep_running);
    if settings.app_icon != old.app_icon {
        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || tray::show_theme(&h));
    }
    coop::log_setting(settings.coop_log);
    if settings.restyles(&old) {
        app.restyle();
    }
    app.keep_settings(&settings)?;
    // Detached tabs' windows follow (pane padding, theme).
    let shown = Page::from(&settings);
    let _ = handle.emit("settings", &shown);
    wins::tell_others(handle, from, "settings-changed", &shown);
    Ok(shown)
}

/// "New token": the one there was stops working. The page isn't given either.
#[tauri::command]
fn automation_new_token(app: State<App>, window: tauri::Window) -> Res<()> {
    let mut settings = app.settings.lock().unwrap().clone();
    settings.automation_token = Secret::default();
    settings.ensure_token();
    commit_settings(&app, window.app_handle(), window.label(), settings).map(drop)
}

/// A background's picture (a `data:` URL) or shader source, "" for none. `workspace`: "" for
/// the one every workspace shows, or the id of a workspace with its own.
#[tauri::command]
fn background_get(workspace: String) -> Res<String> {
    let (_, file) = Settings::default().background_of(&workspace).ok_or("No such workspace.")?;
    config::read(&file).map_err(fail)
}

/// Sets what's behind the window, for `workspace` (as in `background_get`): `kind` "image" with
/// a `data:` URL, "shader" with GLSL source (the UI compiled it already), or "" for nothing (a
/// workspace then shows every workspace's again). Returns the settings as stored.
#[tauri::command]
fn background_set(
    app: State<App>,
    window: tauri::Window,
    workspace: String,
    kind: String,
    name: String,
    data: String,
) -> Res<Page<Settings>> {
    let file = Settings::default().background_of(&workspace).ok_or("No such workspace.")?.1;
    let data = match kind.as_str() {
        "" => String::new(),
        "image" => {
            use base64::Engine;
            let body = data.split_once(";base64,").map(|(_, b)| b).ok_or("That isn't a picture.")?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(body).map_err(|_| "That isn't a picture.")?;
            if bytes.len() > BACKGROUND_MAX {
                return Err(format!("Pick a picture under {} MB.", BACKGROUND_MAX as f64 / (1 << 20) as f64));
            }
            let mime = icon_type(&bytes).ok_or("That file isn't a PNG, GIF, JPEG, WebP or SVG picture.")?;
            if mime == "image/x-icon" {
                return Err("Icons are too small for a background: pick a PNG, GIF, JPEG, WebP or SVG.".into());
            }
            format!("data:{mime};base64,{body}")
        }
        "shader" if data.len() > SHADER_MAX => return Err(format!("A shader of {} KB at most, please.", SHADER_MAX >> 10)),
        "shader" if data.contains('\0') || !(data.contains("void main") || data.contains("mainImage")) => {
            return Err("That isn't a GLSL fragment shader: it needs a main() or Shadertoy's mainImage().".into());
        }
        "shader" => data,
        _ => return Err("Pick a picture or a shader.".into()),
    };
    if kind.is_empty() && !workspace.is_empty() {
        config::remove(&file);
    } else {
        config::write(&file, &data).map_err(fail)?;
    }
    // save_settings keeps the backgrounds it has: this one goes in first.
    let settings = {
        let mut have = app.settings.lock().unwrap();
        let (b, _) = have.background_of(&workspace).unwrap();
        *b = settings::Background { kind, name, stamp: stamp(), ..b.clone() };
        have.clone()
    };
    save_settings(app, window, settings)
}

/// A background's `stamp`: now, in unix milliseconds. Windows fetch it again when this changes.
fn stamp() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The biggest background picture (2.5 MB: it's read into memory and drawn on every frame) and shader taken.
const BACKGROUND_MAX: usize = 5 << 19;
const SHADER_MAX: usize = 256 << 10;

/// Downloads a background from a link: `["image", data URL]` for a picture, else
/// `["shader", source]` for text (a raw GLSL file).
#[tauri::command]
async fn fetch_background(url: String) -> Res<(String, String)> {
    let body = download(url.trim(), BACKGROUND_MAX).await.map_err(|e| e.replace("file", "picture"))?;
    background_data(body)
}

/// A background's kind ("image" or "shader") and data (a `data:` picture, or the shader's source)
/// from a file's bytes.
fn background_data(body: Vec<u8>) -> Res<(String, String)> {
    use base64::Engine;
    if let Some(mime) = icon_type(&body).filter(|m| *m != "image/x-icon") {
        return Ok(("image".into(), format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&body))));
    }
    match String::from_utf8(body) {
        Ok(text) if text.len() <= SHADER_MAX => Ok(("shader".into(), text)),
        _ => Err("That link isn't a picture or a shader file.".into()),
    }
}

/// For assistants on other machines (Settings > MCP, on the network): what they may call
/// this computer, and the fingerprint of the certificate it answers with.
#[derive(Serialize)]
struct NetworkInfo {
    addresses: Vec<String>,
    fingerprint: String,
}

#[tauri::command]
fn automation_network_info() -> Res<NetworkInfo> {
    let (cert, _) = automation::certificate().map_err(fail)?;
    Ok(NetworkInfo { addresses: automation::addresses(), fingerprint: automation::fingerprint(&cert) })
}

/// Why a highlight rule's pattern doesn't work; "" if it does (Settings > Terminal).
#[tauri::command]
fn regex_error(pattern: String) -> String {
    regex::RegexBuilder::new(&pattern).size_limit(1 << 20).build().err().map(|e| e.to_string()).unwrap_or_default()
}

/// Remembers a window's open tabs, to reopen them next time: every window's together, in the first.
#[tauri::command]
fn save_tabs(app: State<App>, window: tauri::Window, tabs: Vec<Session>, labels: Vec<String>, workspaces: Vec<String>, grouped: Vec<String>, groups: Vec<config::TabGroup>) -> Res<()> {
    if EMPTY_PAGES.lock().unwrap().contains(window.label()) {
        return Ok(()); // the tabs to reopen haven't been read yet: these aren't they
    }
    let text =
        toml::to_string(&config::Tabs { tabs, labels, workspaces, grouped, groups }).map_err(|e| e.to_string())?;
    app.open_tabs.lock().unwrap().insert(window.label().into(), shield::Shielded::lasting(text.as_bytes()));
    if seal::sealed() { Ok(()) } else { write_tabs(&app) }
}

/// Stores the windows' open tabs, together.
fn write_tabs(app: &App) -> Res<()> {
    let open = app.open_tabs.lock().unwrap();
    let tabs: Vec<config::Tabs> =
        open.values().filter_map(|t| toml::from_str(&String::from_utf8_lossy(&t.open()?)).ok()).collect();
    config::Tabs::joined(tabs.iter()).save().map_err(fail)
}

/// The UI tells us whether it is showing light or dark (for "Auto" colours).
#[tauri::command]
fn set_dark(app: State<App>, dark: bool) {
    if app.dark.swap(dark, Relaxed) != dark {
        app.restyle();
    }
}

/// What every setting is until someone changes it, for the reset buttons in Settings.
#[tauri::command]
fn default_settings() -> Page<Settings> {
    Page::from(&Settings::default())
}

/// Installed monospace font families, sorted.
#[tauri::command]
async fn fonts() -> Vec<String> {
    static FONTS: OnceLock<Vec<String>> = OnceLock::new();
    if let Some(f) = FONTS.get() {
        return f.clone();
    }
    let list = tauri::async_runtime::spawn_blocking(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let mut v: Vec<String> =
            db.faces().filter(|f| f.monospaced).filter_map(|f| f.families.first().map(|(n, _)| n.clone())).collect();
        v.sort_unstable_by_key(|n| n.to_lowercase());
        v.dedup();
        v
    })
    .await
    .unwrap_or_default();
    FONTS.get_or_init(|| list).clone()
}


#[tauri::command]
fn serial_ports() -> Vec<String> {
    serialport::available_ports().unwrap_or_default().into_iter().map(|p| p.port_name).collect()
}

/// Adds what an import brought that isn't there yet.
fn merge(
    app: &App,
    window: &tauri::Window,
    mut incoming: Store,
    skipped: usize,
    unread: &[&str],
) -> Res<(Page<Store>, String)> {
    let _switching = switching()?;
    incoming.sanitize();
    incoming.workspaces.clear();
    let (s, t) = app.store.lock().unwrap().merge(incoming);
    app.save_store()?;
    let store = Page::from(&*app.store.lock().unwrap());
    wins::tell_others(window.app_handle(), window.label(), "store", &store);
    let mut msg = format!("Imported {s} sessions and {t} tunnels.");
    if skipped > 0 {
        msg.push_str(&format!(" {skipped} entries of unsupported kinds were skipped."));
    }
    if !unread.is_empty() {
        msg.push_str(&format!(" Not read: {}.", unread.join(", ")));
    }
    Ok((store, msg))
}

/// Other apps' session files found on this computer.
#[tauri::command]
async fn import_sources() -> Vec<formats::Source> {
    tauri::async_runtime::spawn_blocking(formats::sources).await.unwrap_or_default()
}

/// Imports a file the user picked. Encrypted `.xtermium` exports need their passphrase.
#[tauri::command]
async fn import_file(
    handle: AppHandle,
    window: tauri::Window,
    name: String,
    data: Vec<u8>,
    passphrase: String,
) -> Res<(Page<Store>, String)> {
    let format = formats::Format::detect(&name, &data).ok_or(
        "Not a file xtermium can import: use a .xtermium export, a MobaXterm .mxtsessions/.ini, an mRemoteNG .xml, or an OpenSSH config.",
    )?;
    let (incoming, skipped, unread) = if format == formats::Format::Xtermium {
        let plain = tauri::async_runtime::spawn_blocking(move || vault::export_open(&passphrase, &data))
            .await
            .map_err(|e| e.to_string())?
            .map_err(fail)?;
        (toml::from_str(&String::from_utf8_lossy(&plain)).map_err(|e| e.to_string())?, 0, vec![])
    } else {
        let r = format.import(&data, None).map_err(fail)?;
        (Store { sessions: r.sessions, tunnels: r.tunnels, ..Default::default() }, r.skipped, r.unread)
    };
    merge(&handle.state::<App>(), &window, incoming, skipped, &unread)
}

/// Imports one of [`import_sources`].
#[tauri::command]
fn import_path(
    app: State<App>,
    window: tauri::Window,
    format: formats::Format,
    path: String,
) -> Res<(Page<Store>, String)> {
    let data = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
    let r = format.import(&data, Some(std::path::Path::new(&path))).map_err(fail)?;
    merge(&app, &window, Store { sessions: r.sessions, tunnels: r.tunnels, ..Default::default() }, r.skipped, &r.unread)
}

/// Saves `folder` and everything in it (everything, for "") to a file the user picks. The
/// xtermium format is encrypted with `passphrase`. Returns where it went, and how many
/// sessions the format had no room for; None if the user cancelled.
#[tauri::command]
async fn export_sessions(
    handle: AppHandle,
    window: tauri::Window,
    format: formats::Format,
    sessions: Vec<String>,
    folders: Vec<String>,
    passphrase: String,
) -> Res<Option<(String, usize)>> {
    let part = handle.state::<App>().store.lock().unwrap().pick(&sessions, &folders);
    // The file is named after the one folder or session picked.
    let base = match (&part.sessions[..], &folders[..]) {
        ([s], []) => s.name.clone(),
        (_, [f]) if sessions.is_empty() => f.rsplit('/').next().unwrap_or(f).to_string(),
        _ => "sessions".into(),
    };
    let (data, skipped, ext) = if format == formats::Format::Xtermium {
        if passphrase.chars().count() < 8 {
            return Err("Use a passphrase of at least 8 characters.".into());
        }
        let text = toml::to_string_pretty(&part).map_err(|e| e.to_string())?;
        let data = tauri::async_runtime::spawn_blocking(move || vault::export_seal(&passphrase, text.as_bytes()))
            .await
            .map_err(|e| e.to_string())?
            .map_err(fail)?;
        (data, 0, "xtermium".to_string())
    } else {
        let mut out = format.export(&part).map_err(fail)?;
        let (name, data) = out.files.remove(0);
        let ext = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_string());
        (data, out.skipped, ext)
    };
    let base = clean::file_name(&base);
    let file = if ext.is_empty() { base } else { format!("{base}.{ext}") };
    let mut dialog = file_dialog(&window).set_file_name(file);
    if !ext.is_empty() {
        dialog = dialog.add_filter(&ext, &[ext.as_str()]);
    }
    let Some(path) = dialog.blocking_save_file().and_then(|p| p.into_path().ok()) else { return Ok(None) };
    std::fs::write(&path, data).map_err(|e| e.to_string())?;
    Ok(Some((path.display().to_string(), skipped)))
}

/// This device's own settings, which a backup neither carries nor replaces: the sync sign-in and
/// what it syncs, whether its other computers reach it, and the automation token.
fn keep_device(to: &mut Settings, from: &Settings) {
    to.sync = from.sync;
    to.sync_token = from.sync_token.clone();
    to.sync_email = from.sync_email.clone();
    to.sync_pro = from.sync_pro;
    (to.sync_settings, to.sync_backgrounds, to.sync_logins) = (from.sync_settings, from.sync_backgrounds, from.sync_logins);
    to.sync_ssh_keys = from.sync_ssh_keys;
    to.reach = from.reach;
    to.ssh_keys_dir = from.ssh_keys_dir.clone();
    to.automation_token = from.automation_token.clone();
    to.agent_grants = from.agent_grants.clone();
}

/// A full backup (Settings > Import and export): the store as an export has it, with the
/// settings and trusted server keys beside it, so an import of sessions reads it too.
fn backup(store: &Store, settings: &Settings, known: &config::Known) -> anyhow::Result<String> {
    let toml::Value::Table(mut t) = toml::Value::try_from(store)? else { anyhow::bail!("the sessions aren't a table") };
    let mut settings = settings.clone();
    keep_device(&mut settings, &Settings::default());
    t.insert("settings".into(), toml::Value::try_from(settings)?);
    t.insert("known".into(), toml::Value::try_from(known)?);
    Ok(toml::to_string_pretty(&t)?)
}

/// Where a restore point keeps the background's file.
const BACKGROUND_DATA: &str = "background_data";

/// The background of a file that came from the cloud or a restore point. The picture's own name and kind aren't
/// kept (`Settings::for_cloud`): a picture is a `data:` URL, anything else a shader.
fn background_of(data: &str, had: settings::Background) -> settings::Background {
    let kind = if data.is_empty() {
        ""
    } else if data.starts_with("data:") {
        "image"
    } else {
        "shader"
    };
    settings::Background { kind: kind.into(), name: String::new(), stamp: stamp(), ..had }
}

/// A restore point's text: a backup with the saved logins (`logins_text`) in it. Put in as a
/// table: appended as text, an empty list would belong to the backup's last table.
fn with_logins(backup: &str, logins: &str) -> anyhow::Result<String> {
    let mut t: toml::Table = toml::from_str(backup)?;
    t.extend(toml::from_str::<toml::Table>(logins)?);
    Ok(toml::to_string_pretty(&t)?)
}

/// What a backup holds; `None` settings for an export of sessions (not a full backup).
fn unbackup(text: &str) -> anyhow::Result<(Store, Option<Settings>, Option<config::Known>)> {
    let mut t: toml::Table = toml::from_str(text)?;
    let settings = t.remove("settings").map(|s| s.try_into()).transpose()?;
    let known = t.remove("known").map(|k| k.try_into()).transpose()?;
    Ok((toml::Value::Table(t).try_into()?, settings, known))
}

/// Saves everything (sessions, folders, shared logins with their passwords, tunnels, snippets,
/// settings, trusted server keys) to one file encrypted with `passphrase`. Where it went; None if
/// the user cancelled.
#[tauri::command]
async fn backup_save(handle: AppHandle, window: tauri::Window, passphrase: String) -> Res<Option<String>> {
    if passphrase.chars().count() < 8 {
        return Err("Use a passphrase of at least 8 characters.".into());
    }
    let app = handle.state::<App>();
    let known = config::Known::with(|k| k.clone()).map_err(fail)?;
    let text = backup(&app.whole()?, &app.settings.lock().unwrap(), &known).map_err(fail)?;
    let data = tauri::async_runtime::spawn_blocking(move || vault::export_seal(&passphrase, text.as_bytes()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)?;
    let file = format!("xtermium backup {}.xtermium", chrono::Local::now().format("%Y-%m-%d"));
    let dialog = file_dialog(&window).set_file_name(file).add_filter("xtermium", &["xtermium"]);
    let Some(path) = dialog.blocking_save_file().and_then(|p| p.into_path().ok()) else { return Ok(None) };
    std::fs::write(&path, data).map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

/// Replaces everything with a backup from [`backup_save`]; this device's sync sign-in and
/// automation token stay. The UI loads it all again afterwards.
#[tauri::command]
async fn backup_restore(handle: AppHandle, window: tauri::Window, data: Vec<u8>, passphrase: String) -> Res<()> {
    let plain = tauri::async_runtime::spawn_blocking(move || vault::export_open(&passphrase, &data))
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)?;
    replace_all(handle.state::<App>(), window, &String::from_utf8_lossy(&plain))
}

/// Replaces everything with `text` (a full backup's, or a restore point's, which also has the saved
/// logins); this device's sync sign-in and automation token stay. A restore point of what was
/// there is kept first, so it can be undone.
fn replace_all(app: State<App>, window: tauri::Window, text: &str) -> Res<()> {
    let (mut store, settings, known) = unbackup(text).map_err(fail)?;
    let mut settings = settings.ok_or("This file holds sessions only, not a full backup: import it with Import sessions.")?;
    let switching = switching()?;
    app.snapshot("before-restore")?;
    {
        let mine = app.settings.lock().unwrap();
        keep_device(&mut settings, &mine);
        // A backup never loosens what's set here.
        settings.agent_rule = settings.agent_rule.max(mine.agent_rule);
    }
    store.sanitize();
    app.set_all(store);
    // The person's own choice of what the file holds from here on.
    app.unread.store(false, std::sync::atomic::Ordering::Relaxed);
    app.unread_settings.store(false, Relaxed);
    app.save_store()?;
    drop(switching);
    if let Some(k) = known {
        config::Known::with(|cur| *cur = k).map_err(fail)?;
    }
    config::restore_logins(text).map_err(fail)?;
    if let Some(data) =
        toml::from_str::<toml::Table>(text).ok().as_ref().and_then(|t| t.get(BACKGROUND_DATA)).and_then(|d| d.as_str())
    {
        config::write("background", data).map_err(fail)?;
        let mut mine = app.settings.lock().unwrap(); // `save_settings` keeps the background there is
        mine.background = background_of(data, mine.background.clone());
    }
    wins::tell_others(window.app_handle(), window.label(), "workspaces", &app.in_use());
    save_settings(app, window, settings).map(|_| ())
}

/// The restore points (Settings > Import and export), newest first.
#[tauri::command]
fn restore_points() -> Vec<snapshot::Point> {
    snapshot::list()
}

/// Keeps a restore point of everything now.
#[tauri::command]
fn restore_point_take(app: State<App>) -> Res<Vec<snapshot::Point>> {
    app.snapshot("manual")?;
    Ok(snapshot::list())
}

#[tauri::command]
fn restore_point_delete(id: String) -> Res<Vec<snapshot::Point>> {
    snapshot::delete(&id).map_err(fail)?;
    Ok(snapshot::list())
}

/// Puts everything back as restore point `id` has it (`replace_all`). The UI loads it all again
/// afterwards, and may sync it up (state.svelte.ts `syncNow` with "local").
#[tauri::command]
fn restore_point_restore(app: State<App>, window: tauri::Window, id: String) -> Res<()> {
    replace_all(app, window, &snapshot::read(&id).map_err(fail)?)
}

/// Unlocks stored data with the recovery passphrase (new device, lost keychain entry, sealed).
#[tauri::command]
async fn unlock(handle: AppHandle, passphrase: String) -> Res<()> {
    if seal::sealed() {
        let open = move || {
            let _turn = TURN.lock().unwrap();
            open_sealed(&handle, &seal::With::Passphrase(passphrase.into()))
        };
        return tauri::async_runtime::spawn_blocking(open).await.map_err(|e| e.to_string())?.map_err(fail);
    }
    tauri::async_runtime::spawn_blocking(move || config::unlock(&passphrase))
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)?;
    let app = handle.state::<App>();
    app.load();
    apply_automation(&app, &handle);
    Ok(())
}

/// No way to unlock: set the unreadable files aside and start empty.
/// (Async: whoever seals holds `TURN`, and may wait for the main thread.)
#[tauri::command]
async fn start_over(app: State<'_, App>, handle: AppHandle) -> Res<()> {
    let _turn = TURN.lock().unwrap();
    let sealed = seal::sealed();
    config::start_over().map_err(fail)?;
    seal::within(|| app.load());
    if sealed {
        seal::reopened();
        back(&app, &handle, None);
    }
    Ok(())
}

#[tauri::command]
async fn set_recovery(passphrase: String, current: String) -> Res<()> {
    if passphrase.chars().count() < 12 {
        return Err("Use a recovery passphrase of at least 12 characters.".into());
    }
    let set = move || {
        // Not while a sync gives the data another key: the passphrase has to open the one there is then.
        let _switching = switching()?;
        config::set_recovery(&passphrase, &current).map_err(fail)
    };
    tauri::async_runtime::spawn_blocking(set).await.map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct SyncReply {
    /// The server holds data this device's key can't open: ask for the recovery passphrase.
    join: bool,
    /// Both sides changed: ask which copy to keep, then call again with the choice.
    conflict: Option<sync::Conflict>,
    pulled: bool,
    pushed: bool,
    /// The account's storage, used and allowed, when the server says.
    quota: Option<sync::Quota>,
    /// Nothing synced because of this, and the UI acts on it: signed out, needs Pro, or try later.
    trouble: Option<sync::Trouble>,
    /// The settings, when a pull changed them (the synced settings or backgrounds): the UI takes
    /// these as its own.
    settings: Option<Page<Settings>>,
    /// The workspace in use's data, and the workspaces (a pull may bring new ones).
    #[serde(flatten)]
    data: Workspaces,
}

/// Syncs with the cloud (docs/sync.md); with `passphrase`, joins the account's data first.
/// `choice` settles a conflict the previous call reported.
#[tauri::command]
async fn sync_now(handle: AppHandle, passphrase: Option<String>, choice: Option<sync::Choice>) -> Res<SyncReply> {
    let mut sealing = SEALING.subscribe();
    tokio::select! {
        // As a network that went away: what it brought is put in place in one go (`land` up to the saved state),
        // where nothing is waited for, so it is there whole or not at all.
        _ = sealing.wait_for(|s| *s) => Err(seal::CLOSED.into()),
        r = synced(handle, passphrase, choice) => r,
    }
}

/// Held by the one sync there is at a time, and by sealing.
static SYNCING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// True from the moment xtermium is being sealed until it is open again: a sync that runs ends.
static SEALING: std::sync::LazyLock<tokio::sync::watch::Sender<bool>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::Sender::new(false));

async fn synced(handle: AppHandle, passphrase: Option<String>, choice: Option<sync::Choice>) -> Res<SyncReply> {
    let _one_at_a_time = SYNCING.lock().await;
    seal::check()?;
    let app = handle.state::<App>();
    let s = app.settings.lock().unwrap().clone();
    let api = sync::Api::new("", &s.sync_token).map_err(fail)?;
    app.writable()?;
    let pick = sync::Pick::of(&s);
    let reply = |join, conflict, quota, trouble| SyncReply { join, conflict, pulled: false, pushed: false, quota, trouble, settings: None, data: app.in_use() };
    // This device as it is now. Every workspace syncs; the UI gets back the one in use.
    let here = |s: &Settings| -> Res<sync::Device> {
        Ok(sync::Device {
            key: config::key().map_err(fail)?,
            store: app.whole()?,
            known: config::Known::with(|k| k.clone()).map_err(fail)?,
            recovery: config::recovery_text(),
            state: sync::State::load(),
            changed: config::modified(),
            pick,
            extras: sync::Extras::local(s, pick),
        })
    };
    for _ in 0..5 {
        // Read again each time: a setting changed during a try is in the next one.
        let before = here(&app.settings.lock().unwrap().clone())?;
        let mut dev = before.clone();
        let r = match &passphrase {
            Some(p) => sync::join(&mut dev, &api, p, choice).await,
            None => sync::sync(&mut dev, &api, choice).await,
        };
        let out = match r {
            Ok(out) => out,
            Err(e) if e.is::<sync::NeedsPassphrase>() => return Ok(reply(true, None, None, None)),
            Err(e) => {
                return match e.downcast::<sync::Trouble>() {
                    Ok(t) => Ok(reply(false, None, None, Some(t))),
                    Err(e) => Err(fail(e)),
                };
            }
        };
        if out.conflict.is_some() {
            return Ok(reply(false, out.conflict, out.quota, None));
        }
        // Something was edited, or a server trusted, while the cloud's copy came: taking that copy would
        // undo it, and keeping ours as synced would undo the other device's. So the sync starts again with
        // both sides changed, and asks.
        // Data of this device's own that goes is kept first: when the person picked the account's copy, or
        // ticked a file the account has (its settings, logins or background).
        if out.took || (out.pulled && (choice.is_some() || passphrase.is_some()) && before.has_data()) {
            let background = before.extras.background.as_ref().filter(|b| dev.extras.background.as_ref() != Some(b));
            app.snapshot_with("before-cloud", background)?;
        }
        // (What was sent as well is this device's own: only the optional files came.)
        if !land(&app, &before, &mut dev, out.pulled && !out.pushed)? {
            continue;
        }
        // Every window hears of what came, this one included: their copies are old, and a save from one
        // during the upload below would put that back.
        let settings = apply_pulled(&app, &handle, &before.extras, &dev.extras)?;
        dev.state.save().map_err(fail)?;
        if out.pulled {
            wins::tell_others(&handle, "", "workspaces", &app.in_use());
        }
        let mut pushed = out.pushed;
        if out.pulled && (pick.ssh_keys || out.kept_recovery) {
            let now = app.settings.lock().unwrap().clone();
            let mut again = here(&now)?;
            if sync::push_keys(&mut again, &api, &out.cloud_keys, out.kept_recovery).await {
                again.state.save().map_err(fail)?;
                pushed = true;
            }
        }
        return Ok(SyncReply {
            join: false,
            conflict: None,
            pulled: out.pulled,
            pushed,
            quota: out.quota,
            trouble: None,
            // As they are now: they may have been changed again during the upload.
            settings: settings.map(|_| Page::from(&*app.settings.lock().unwrap())),
            data: app.in_use(),
        });
    }
    Err("Your sessions kept changing during the sync; try again.".into())
}

/// Puts what a sync brought in place: its key, its recovery key and, when it pulled, its sessions and
/// trusted servers. False, with nothing done, when what it would write over is no longer what the sync
/// started from. No save or workspace switch lands in between (`SWITCHING`).
fn land(app: &App, before: &sync::Device, dev: &mut sync::Device, pulled: bool) -> Res<bool> {
    let _switching = switching()?;
    let text = |s: &Store, k: &config::Known| (toml::to_string(s).ok(), toml::to_string(k).ok());
    let known = config::Known::with(|k| k.clone()).map_err(fail)?;
    if pulled && text(&app.all(), &known) != text(&before.store, &before.known) {
        return Ok(false);
    }
    // The same for what is written beside them: a login remembered or forgotten, a setting, a new passphrase.
    // ponytail: these take no lock, so one saved in the moment before `apply_pulled` is still written over.
    let pick = sync::Pick { ssh_keys: false, ..before.pick };
    let here = sync::Extras::local(&app.settings.lock().unwrap().clone(), pick);
    let recovery = dev.recovery != before.recovery;
    if dev.extras.overwrites(&before.extras, &here) || (recovery && config::recovery_text() != before.recovery) {
        return Ok(false);
    }
    let recovery = dev.recovery.as_deref().filter(|_| recovery);
    if dev.key != before.key {
        config::rekey(dev.key.clone(), recovery).map_err(fail)?;
    } else if let Some(text) = recovery {
        config::set_recovery_text(text).map_err(fail)?;
    }
    if pulled {
        app.set_all(std::mem::take(&mut dev.store));
        app.save_store()?;
        config::Known::with(|k| *k = std::mem::take(&mut dev.known)).map_err(fail)?;
    }
    Ok(true)
}

/// Puts the optional files a sync brought in place: those in `now` that differ from what this
/// device sent (`sent`). The saved logins and the background's file are written, then the
/// settings are applied over this device's own (`Settings::applied_over`). Returns the settings
/// when they changed.
fn apply_pulled(
    app: &App,
    handle: &AppHandle,
    sent: &sync::Extras,
    now: &sync::Extras,
) -> Res<Option<Page<Settings>>> {
    if now == sent {
        return Ok(None);
    }
    let new = |a: &Option<String>, b: &Option<String>| if a != b { a.clone() } else { None };
    if let Some(text) = new(&now.logins, &sent.logins) {
        config::replace_logins(&text).map_err(fail)?;
    }
    if let Some(text) = new(&now.ssh_keys, &sent.ssh_keys) {
        sshkeys::add_missing(&text).map_err(fail)?;
    }
    let have = app.settings.lock().unwrap().clone();
    let mut settings = have.clone();
    if let Some(data) = new(&now.background, &sent.background) {
        config::write("background", &data).map_err(fail)?;
        settings.background = background_of(&data, settings.background.clone());
    }
    if let Some(theirs) = new(&now.settings, &sent.settings).and_then(|t| toml::from_str::<Settings>(&t).ok()) {
        settings = theirs.applied_over(&settings);
    }
    settings.sanitize();
    if settings == have {
        return Ok(None);
    }
    commit_settings(app, handle, "", settings).map(Some)
}

/// Deletes everything the sync server holds for the account (this device keeps its data).
#[tauri::command]
async fn sync_delete(app: State<'_, App>) -> Res<()> {
    let s = app.settings.lock().unwrap().clone();
    sync::Api::new("", &s.sync_token).map_err(fail)?.delete().await.map_err(fail)?;
    sync::State::default().save().map_err(fail)
}

/// Starts a sign-in on xtermium's server (docs/sync.md): a code the person approves in the
/// browser. The UI opens the page and polls with `account_device_poll`.
#[tauri::command]
async fn account_device_start() -> Res<sync::DeviceCode> {
    sync::device_start("").await.map_err(fail)
}

/// One poll of the sign-in: pending, slow down, or the token (its mark, shown.rs), which the UI
/// saves in Settings.
#[tauri::command]
async fn account_device_poll(device_code: String) -> Res<sync::Poll> {
    Ok(match sync::device_poll("", &device_code).await.map_err(fail)? {
        sync::Poll::Token { token } => sync::Poll::Token { token: shown::arrived(token) },
        p => p,
    })
}

/// Who is signed in, and whether the account has Pro.
#[tauri::command]
async fn account_info(app: State<'_, App>, token: String) -> Res<sync::Account> {
    let token = app.marks(|m| m.real(&token));
    sync::account("", &token).await.map_err(fail)
}

/// The address of the subscription's portal (cancel, change the card, invoices).
#[tauri::command]
async fn account_portal(app: State<'_, App>, token: String) -> Res<String> {
    let token = app.marks(|m| m.real(&token));
    sync::portal("", &token).await.map_err(fail)
}

/// Ends the session on the server (`everywhere`: every session of the account); the UI forgets
/// the token whatever the answer.
#[tauri::command]
async fn account_sign_out(app: State<'_, App>, token: String, everywhere: bool) -> Res<()> {
    let token = app.marks(|m| m.real(&token));
    sync::sign_out("", &token, everywhere).await.map_err(fail)
}

/// The lock (Settings › Security): the ways to unlock that are set, and whether it's locked.
#[tauri::command]
async fn lock_info() -> lock::Info {
    lock::info()
}

/// Locks every window, if there's a way to unlock; says whether it locked.
#[tauri::command]
fn lock_now(handle: AppHandle) -> bool {
    let locked = lock::lock();
    if locked {
        after_lock(&handle);
    }
    locked
}

/// What goes with locking, however it came about: with Seal on, sealing. That waits for a sync to end and for
/// the windows, so it has a thread of its own; the windows are hidden at once.
fn after_lock(handle: &AppHandle) {
    coop::locked();
    agent_log::flush();
    let _ = handle.emit("lock", true);
    if seal::on() && !seal::sealed() {
        let handle = handle.clone();
        std::thread::spawn(move || seal_now(&handle));
    }
}

/// Locked, and still to be sealed.
fn unsealed() -> bool {
    lock::is_locked() && seal::on() && !seal::sealed()
}

/// Sealing, opening and changing what opens it: one at a time.
static TURN: Mutex<()> = Mutex::new(());
/// The windows that have sent everything they had to save (`seal_ready`).
static SAVED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// A window has sent every save it held back, since `seal` said "sealing".
#[tauri::command]
fn seal_ready(window: tauri::Window) {
    if let Some(saved) = SAVED.lock().unwrap().as_mut() {
        saved.insert(window.label().into());
    }
}

/// What the event `seal` says.
#[derive(Serialize, Clone)]
struct SealMsg {
    /// "sealing": save what isn't yet, then call `seal_ready`. "sealed": take the sessions, and what else lists
    /// hosts beside the open tabs, from the page. "open": the data is back.
    state: &'static str,
    /// What went wrong as the data was read, or "".
    notice: String,
}

fn tell_seal(handle: &AppHandle, state: &'static str, notice: String) {
    let _ = handle.emit("seal", SealMsg { state, notice });
}

/// Seals a locked xtermium: what isn't saved yet is, then the key and every saved password go out of reach, and
/// what else is private leaves memory. What runs in the tabs goes on. Nothing, if it was unlocked meanwhile. Where
/// it can't be done, the loop that locks tries again every 10 s.
fn seal_now(handle: &AppHandle) {
    static TRYING: Mutex<()> = Mutex::new(());
    let _one = match TRYING.try_lock() {
        Err(std::sync::TryLockError::WouldBlock) => return,
        one => one,
    };
    // An edit made just before may still be on its way from a page that saves one thing at a time.
    *SAVED.lock().unwrap() = Some(HashSet::new());
    tell_seal(handle, "sealing", String::new());
    for _ in 0..100 {
        let windows = handle.windows();
        let waits = |l: &String| wins::has_tabs(l) && !SAVED.lock().unwrap().as_ref().is_some_and(|s| s.contains(l));
        if !windows.keys().any(waits) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    *SAVED.lock().unwrap() = None;
    let _turn = TURN.lock().unwrap();
    if !lock::is_locked() || seal::sealed() || !seal::on() {
        return;
    }
    let app = handle.state::<App>();
    SEALING.send_replace(true);
    let _no_sync = SYNCING.blocking_lock();
    let tabs = agent_guard::open_tabs(handle);
    let done = {
        let _switching = SWITCHING.lock().unwrap();
        empty(&app, &tabs)
    };
    match done {
        Ok(()) => {
            seal::set_trouble(String::new());
            tell_seal(handle, "sealed", String::new());
        }
        // It stays locked. What couldn't be saved (a full disk) would be lost by taking it from memory. The lock
        // screen says so, and a note once it's unlocked: the person counts on it being sealed.
        Err(e) => {
            eprintln!("xtermium is locked but not sealed: {e:#}");
            seal::set_trouble(format!("{e:#}"));
            SEALING.send_replace(false);
            tell_seal(handle, "open", String::new());
        }
    }
}

/// The moment itself, between two changes of the data (`SWITCHING`). An error, with nothing taken, when some of
/// it can't be written first.
fn empty(app: &App, tabs: &agent_guard::Tabs) -> anyhow::Result<()> {
    seal::ready()?;
    // As good as always it is written already. (Sessions that couldn't be read are only what a page was told
    // isn't saved.)
    if app.writable().is_ok() && toml::to_string_pretty(&app.all())? != config::read("sessions")? {
        app.save_store().map_err(anyhow::Error::msg)?;
    }
    // (Nor is it a setting of theirs that differs, where the stored ones couldn't be read.)
    let settings = app.settings.lock().unwrap().clone();
    if !app.unread_settings.load(Relaxed) && Settings::read()? != settings {
        settings.save()?;
    }
    config::save_caches()?;
    agent_log::flush();
    coop_log::flush();
    send::sealing();
    agent_guard::sealing(app, tabs);
    // A ring that is on, and files on their way, go on asking the server how things stand.
    if coop::going_on() || send::going_on() {
        let mut settings = app.settings.lock().unwrap();
        settings.sync_token = settings.sync_token.lasting();
    }
    let _gone = EMPTYING.write().unwrap();
    seal::close()?;
    *app.store.lock().unwrap() = Store::default();
    *app.rest.lock().unwrap() = Store::default();
    app.settings.lock().unwrap().open_in.clear(); // folders' names, read again as it opens
    config::drop_caches();
    handoff::drop_cache();
    agent_log::sealed();
    coop_log::sealed();
    Ok(())
}

/// Opens a sealed xtermium (`TURN` is held): the key first, then everything that was stored is read again,
/// and only then may anything be saved.
fn open_sealed(handle: &AppHandle, with: &seal::With) -> anyhow::Result<()> {
    let app = handle.state::<App>();
    let notice = match with {
        seal::With::Password(_) => lock::guess(|| seal::open(with))?,
        seal::With::Passphrase(_) => seal::open(with)?,
    };
    {
        let _switching = SWITCHING.lock().unwrap();
        app.notice.lock().unwrap().clear();
        config::drop_caches();
        seal::within(|| app.load());
        if let Some(first) = notice {
            let mut n = app.notice.lock().unwrap();
            *n = format!("{first} {n}").trim_end().into();
        }
        seal::reopened();
    }
    let password = if let seal::With::Password(p) = with { Some(p.as_str()) } else { None };
    back(&app, handle, password);
    Ok(())
}

/// The data is in its place again: what waited is written and goes on, and the windows get theirs back before
/// the lock screen leaves them.
fn back(app: &App, handle: &AppHandle, password: Option<&str>) {
    SEALING.send_replace(false);
    lock::opened(password);
    agent_guard::unsealed();
    agent_log::unsealed();
    coop_log::unsealed();
    if !app.open_tabs.lock().unwrap().is_empty() {
        let _ = write_tabs(app);
    }
    apply_automation(app, handle);
    let settings = app.settings.lock().unwrap().clone();
    tray::apply(handle, settings.keep_running);
    wins::tell_others(handle, "", "workspaces", &app.in_use());
    wins::tell_others(handle, "", "settings-changed", Page::from(&settings));
    tell_seal(handle, "open", app.notice.lock().unwrap().clone());
    let _ = handle.emit("lock", false);
}

/// "Lock" in the window's, the tray's and the menu bar's menus: with no way to unlock set, it goes
/// to where one is set instead.
fn lock_picked(handle: &AppHandle) {
    if !lock::is_locked() && !lock_now(handle.clone()) {
        let window = wins::show(handle);
        let _ = handle.emit_to(window, "lock-setup", ());
    }
}

/// The title bar's menu drawn by the page (Linux) picked "Lock".
#[tauri::command]
fn lock_menu(handle: AppHandle) {
    lock_picked(&handle);
}

/// The window Windows Hello's question goes over.
fn hwnd(w: &tauri::Window) -> isize {
    #[cfg(windows)]
    return w.hwnd().map_or(0, |h| h.0 as isize);
    #[cfg(not(windows))]
    {
        let _ = w;
        0
    }
}

/// Unlocks every window with `proof` (or, unlocked, confirms it's you before a change).
#[tauri::command]
async fn lock_unlock(handle: AppHandle, window: tauri::Window, proof: lock::Proof) -> Res<()> {
    let hwnd = hwnd(&window);
    let open = move || {
        let _turn = TURN.lock().unwrap();
        if seal::sealed() {
            let lock::Proof::Password { secret } = proof else { anyhow::bail!(lock::NEEDS_PASSWORD) };
            return open_sealed(&handle, &seal::With::Password(secret.into()));
        }
        lock::unlock(proof, hwnd)?;
        seal::set_trouble(String::new());
        let _ = handle.emit("lock", false);
        Ok(())
    };
    tauri::async_runtime::spawn_blocking(open).await.map_err(|e| e.to_string())?.map_err(fail)
}

/// A challenge for a passkey to sign or be made with.
#[tauri::command]
fn lock_challenge() -> String {
    lock::challenge()
}

/// Changes the lock. Not while a sync gives the data another key, or switches workspaces (`SWITCHING`): turning
/// Seal off as the key changes could put the old one back alone. Windows Hello's question doesn't hold that up.
fn change_lock(change: lock::Change, hwnd: isize) -> anyhow::Result<()> {
    let _turn = TURN.lock().unwrap();
    let _switching = (!matches!(change, lock::Change::Biometrics { on: true })).then(|| SWITCHING.lock().unwrap());
    lock::set(change, hwnd)
}

#[tauri::command]
async fn lock_set(handle: AppHandle, window: tauri::Window, change: lock::Change) -> Res<()> {
    let hwnd = hwnd(&window);
    tauri::async_runtime::spawn_blocking(move || change_lock(change, hwnd))
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)?;
    let _ = handle.emit("lock", lock::is_locked());
    Ok(())
}

/// The window saw input: the lock's idle time starts over (where the OS doesn't tell it).
#[tauri::command]
fn lock_activity() {
    lock::activity();
}

/// Settings › SSH keys: the key pairs in the keys folder (~/.ssh unless Settings names another).
#[tauri::command]
fn ssh_keys() -> Res<sshkeys::Keys> {
    sshkeys::list().map_err(fail)
}

/// Makes a key pair in the keys folder (an RSA one takes a moment, so off the main thread).
#[tauri::command]
async fn ssh_key_create(name: String, kind: String, comment: String, passphrase: String) -> Res<sshkeys::Key> {
    tauri::async_runtime::spawn_blocking(move || sshkeys::create(name.trim(), &kind, &comment, &passphrase))
        .await
        .map_err(|e| e.to_string())?
        .map_err(fail)
}

#[tauri::command]
fn ssh_key_delete(name: String) -> Res<()> {
    sshkeys::delete(&name).map_err(fail)
}

/// Trusted SSH host keys and RDP server keys.
#[tauri::command]
fn known_keys() -> Res<serde_json::Value> {
    let mut known = serde_json::to_value(config::Known::with(|k| k.clone()).map_err(fail)?).map_err(|e| e.to_string())?;
    // What was agreed on this computer alone (config.rs `plain_list`), shown beside the keys.
    known["ftp_plain"] = serde_json::json!(config::plain_list());
    Ok(known)
}

#[tauri::command]
fn forget_key(kind: String, id: String) -> Res<()> {
    if kind == "ftp_plain" {
        return config::plain_forget(&id).map_err(fail);
    }
    config::Known::with(|k| {
        match kind.as_str() {
            "rdp" => drop(k.rdp.remove(&id)),
            "https" => drop(k.https.remove(&id)),
            "ftp" => drop(k.ftp.remove(&id)),
            "ca" => drop(k.ca.remove(&id)),
            _ => drop(k.ssh.remove(&id)),
        };
    })
    .map_err(fail)
}

/// Trusts a certificate authority for the SSH servers `hosts` names (certs.rs); returns its
/// fingerprint.
#[tauri::command]
fn host_ca_add(key: String, hosts: String) -> Res<String> {
    certs::add_ca(&key, &hosts).map_err(fail)
}

/// Downloads an image for a sidebar icon. Returns it as a `data:` URL, stored with the session
/// so it shows offline. The UI shows icons in `<img>`, where an SVG's scripts don't run.
#[tauri::command]
async fn fetch_icon(url: String) -> Res<String> {
    use base64::Engine;
    let body = download(&url, 512 * 1024).await.map_err(|e| e.replace("file", "image"))?;
    let mime = icon_type(&body).ok_or("That link isn't a PNG, GIF, JPEG, WebP, ICO or SVG image.")?;
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&body)))
}

/// The icon of the website at `url`, as a `data:` URL: the page's biggest `<link rel=icon>`, else
/// `/favicon.ico`. Certificates aren't checked: admin pages are mostly self-signed, and all that
/// comes back is a picture shown in `<img>`.
#[tauri::command]
async fn fetch_favicon(url: String) -> Res<String> {
    use base64::Engine;
    let start = reqwest::Url::parse(url.trim()).map_err(|_| "Enter a web address starting with https://".to_string())?;
    // A page that can't be read (a sign-in wall) may still have /favicon.ico.
    let (base, links) = match fetch(start.as_str(), 1024 * 1024, true).await {
        Ok((at, page)) => {
            let links = favicon_links(&String::from_utf8_lossy(&page), &at);
            (at, links)
        }
        Err(_) => (start, vec![]),
    };
    for link in links.into_iter().chain(base.join("/favicon.ico").ok()) {
        if link.scheme() == "data" {
            if link.as_str().starts_with("data:image/") {
                return Ok(link.into());
            }
            continue;
        }
        if let Ok((_, body)) = fetch(link.as_str(), 512 * 1024, true).await
            && let Some(mime) = icon_type(&body)
        {
            return Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&body)));
        }
    }
    Err("That website has no icon xtermium can use.".into())
}

/// The icons a page links to, biggest first (an SVG counts as biggest). Mask icons are left
/// out: they're one-colour shapes meant to be tinted.
fn favicon_links(page: &str, base: &reqwest::Url) -> Vec<reqwest::Url> {
    static TAG: OnceLock<(regex::Regex, regex::Regex)> = OnceLock::new();
    let (tag, attr) = TAG.get_or_init(|| {
        (
            regex::Regex::new(r"(?i)<link\b[^>]*>").unwrap(),
            // After a space: `data-base-href=` isn't the link.
            regex::Regex::new(r#"(?i)\s(rel|href|sizes|type)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap(),
        )
    });
    let mut found: Vec<(u32, reqwest::Url)> = vec![];
    for t in tag.find_iter(page) {
        let mut a: HashMap<String, String> = HashMap::new();
        for c in attr.captures_iter(t.as_str()) {
            let v = c.get(2).or(c.get(3)).or(c.get(4)).map_or("", |m| m.as_str());
            a.insert(c[1].to_ascii_lowercase(), v.replace("&amp;", "&"));
        }
        let rel = a.get("rel").map(|r| r.to_ascii_lowercase()).unwrap_or_default();
        let rels: Vec<&str> = rel.split_whitespace().collect();
        let touch = rels.iter().any(|r| r.starts_with("apple-touch-icon"));
        if !(rels.contains(&"icon") || touch) {
            continue;
        }
        let Some(link) = a.get("href").and_then(|h| base.join(h.trim()).ok()) else { continue };
        let svg = a.get("type").is_some_and(|t| t.contains("svg")) || link.path().ends_with(".svg");
        let sizes = a.get("sizes").map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        let size = if svg || sizes == "any" {
            u32::MAX
        } else {
            let listed = sizes.split_whitespace().filter_map(|s| s.split('x').next()?.parse().ok()).max();
            listed.unwrap_or(if touch { 180 } else { 16 })
        };
        found.push((size, link));
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0)); // stable: the page's order among equals
    found.into_iter().map(|f| f.1).collect()
}

/// Downloads a text file (colour schemes and their catalogue) of at most 2 MB.
#[tauri::command]
async fn fetch_text(url: String) -> Res<String> {
    String::from_utf8(download(&url, 2 * 1024 * 1024).await?).map_err(|_| "That link isn't a text file.".into())
}

/// Downloads `url`, refusing more than `max` bytes.
async fn download(url: &str, max: usize) -> Res<Vec<u8>> {
    fetch(url, max, false).await.map(|r| r.1)
}

/// Downloads `url` (at most `max` bytes) and says where it ended up after redirects.
/// `insecure`: any certificate will do.
async fn fetch(url: &str, max: usize, insecure: bool) -> Res<(reqwest::Url, Vec<u8>)> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Use an http(s) link.".into());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(10))
        .user_agent(concat!("xtermium/", env!("CARGO_PKG_VERSION"))) // GitHub's API wants one
        .tls_danger_accept_invalid_certs(insecure)
        .build()
        .map_err(|e| e.to_string())?;
    let mut resp =
        client.get(url).send().await.and_then(|r| r.error_for_status()).map_err(|e| format!("download failed: {e}"))?;
    let at = resp.url().clone();
    let mut body = vec![];
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("download failed: {e}"))? {
        body.extend_from_slice(&chunk);
        if body.len() > max {
            return Err(format!("The file is larger than {} KB.", max / 1024));
        }
    }
    Ok((at, body))
}

/// An image's type from its first bytes (servers often label files wrongly).
fn icon_type(b: &[u8]) -> Option<&'static str> {
    Some(match b {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        [0, 0, 1, 0, ..] => "image/x-icon",
        _ if String::from_utf8_lossy(&b[..b.len().min(1024)]).contains("<svg") => "image/svg+xml",
        _ => return None,
    })
}

/// Suggestions for a path field: entries starting like `typed` (`~` is the home folder), folders
/// ending in a separator so the next level can be typed. `exec`: a program, also looked up on
/// PATH (with nothing typed, the shells found there).
#[tauri::command]
async fn complete_path(typed: String, dirs: bool, exec: bool) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || paths::complete(&typed, dirs, exec)).await.unwrap_or_default()
}

/// A file dialog for `window`, the one that asked for it. macOS shows it as a sheet on that window:
/// without a parent, rfd takes the app's main window or else the first in its list, which can be
/// another one, the tray icon's among them. Windows and Linux keep it in front of that window.
pub fn file_dialog(window: &tauri::Window) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    use tauri_plugin_dialog::DialogExt;
    window.dialog().file().set_parent(window)
}

/// The MCP servers an AI agent session's tool would start in `dir`, by name (agent_mcp.rs).
#[tauri::command]
async fn agent_mcp_servers(tool: String, dir: String) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || agent_mcp::servers(&tool, &dir)).await.unwrap_or_default()
}

/// What an AI agent session's tool learned of since its servers and skills were last chosen, which
/// stays off in it (agent_mcp.rs `unseen`), by name.
#[tauri::command]
async fn agent_unseen(tool: String, dir: String, servers: Option<Vec<String>>, skills: Option<Vec<String>>) -> Vec<String> {
    let look = move || {
        let (a, b) = agent_mcp::unseen(&tool, &dir, servers.as_deref(), skills.as_deref());
        [a, b].concat()
    };
    tauri::async_runtime::spawn_blocking(look).await.unwrap_or_default()
}

/// The skills an AI agent session's tool would list in `dir`, by name (agent_mcp.rs).
#[tauri::command]
async fn agent_skills(tool: String, dir: String) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || agent_mcp::skills(&tool, &dir)).await.unwrap_or_default()
}

/// The past conversations of an agent tool in `dir` (the session history panel, agent_history.rs).
#[tauri::command]
async fn agent_history(tool: String, dir: String) -> Vec<agent_history::Conversation> {
    tauri::async_runtime::spawn_blocking(move || agent_history::list(&tool, &dir)).await.unwrap_or_default()
}

/// A conversation's title as shown here (kept by xtermium; "" takes the tool's own back).
#[tauri::command]
fn agent_history_rename(path: String, title: String) -> Res<()> {
    agent_history::rename(&path, &title).map_err(fail)
}

/// Deletes a conversation's transcript, one of `tool`'s own files.
#[tauri::command]
fn agent_history_delete(tool: String, path: String) -> Res<()> {
    agent_history::delete(&tool, &path).map_err(fail)
}

/// The handoff notes of an agent tab's folder ("" the home folder), or of every folder (None), for
/// the panel beside it (handoff.rs, ui/lib/Handoffs.svelte).
#[tauri::command]
async fn handoffs(dir: Option<String>) -> Res<Vec<handoff::Seen>> {
    let list = match dir.as_deref().map(str::trim) {
        None => handoff::all()?,
        Some(d) => handoff::list(&paths::expand(if d.is_empty() { "~" } else { d }).display().to_string(), "", "")?,
    };
    Ok(list.into_iter().map(Into::into).collect())
}

/// A handoff note as the person changed it.
#[tauri::command]
async fn handoff_edit(handle: AppHandle, id: String, title: String, text: String, to: String) -> Res<()> {
    handoff::edit(&id, &title, &text, &to)?;
    handle.emit("handoffs-changed", ()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn handoff_review(handle: AppHandle, id: String, reviewed: bool) -> Res<()> {
    handoff::review(&id, reviewed)?;
    handle.emit("handoffs-changed", ()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn handoff_delete(handle: AppHandle, id: String) -> Res<()> {
    handoff::delete(&id)?;
    handle.emit("handoffs-changed", ()).map_err(|e| e.to_string())
}

/// The system's file or folder picker; None if cancelled.
#[tauri::command]
async fn pick_path(window: tauri::Window, dirs: bool, start: String) -> Option<String> {
    let mut d = file_dialog(&window);
    if let Some(dir) = paths::start_dir(&start) {
        d = d.set_directory(dir);
    }
    let picked = if dirs { d.blocking_pick_folder() } else { d.blocking_pick_file() };
    picked.and_then(|p| p.into_path().ok()).map(|p| p.display().to_string())
}

/// The system's picker for several files at once (an upload); none if cancelled.
#[tauri::command]
async fn pick_files(window: tauri::Window) -> Vec<String> {
    let picked = file_dialog(&window).blocking_pick_files().unwrap_or_default();
    picked.into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.display().to_string()).collect()
}

/// The system's Save dialog, starting at `start` (a file's path, or ""); None if cancelled.
#[tauri::command]
async fn pick_save(window: tauri::Window, start: String) -> Option<String> {
    let mut d = file_dialog(&window);
    let at = std::path::Path::new(&start);
    if let Some(dir) = at.parent().filter(|p| p.is_dir()) {
        d = d.set_directory(dir);
    }
    if let Some(name) = at.file_name().and_then(|n| n.to_str()) {
        d = d.set_file_name(name);
    }
    d.blocking_save_file().and_then(|p| p.into_path().ok()).map(|p| p.display().to_string())
}

/// An editor tab opened: its number, as other tabs have one, so it can be shared with a ring.
#[tauri::command]
fn text_tab(app: State<App>, window: tauri::Window, title: String) -> u32 {
    let id = app.next_id.fetch_add(1, Relaxed);
    app.texts.lock().unwrap().insert(id, coop::TextTab { title, window: window.label().to_string(), ..Default::default() });
    id
}

/// An editor tab has changes that aren't saved, or has none any more.
#[tauri::command]
fn text_tab_unsaved(app: State<App>, id: u32, unsaved: bool) {
    if let Some(t) = app.texts.lock().unwrap().get_mut(&id) {
        (t.unsaved, t.asked) = (unsaved, false);
    }
}

/// The windows asked whether to stop their transfers by quitting, and that said yes.
static WORKING_ASKED: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

/// A window with unsaved editor tabs (`only`: that one, if it has any), for the question before
/// they'd be lost.
pub(crate) fn unsaved_in(handle: &AppHandle, only: Option<&str>) -> Option<String> {
    let app = handle.state::<App>();
    let texts = app.texts.lock().unwrap();
    texts.values().filter(|t| t.unsaved && !t.asked && only.is_none_or(|l| l == t.window)).map(|t| t.window.clone()).min()
}

/// A window (`only`: that one) with a File transfer that runs, for the question before quitting
/// stops it (a window that hands its tabs over doesn't stop them). Takes the windows' list of tabs
/// (`wins::tabs_in`), so it is never asked while that is held.
pub(crate) fn working_in(handle: &AppHandle, only: Option<&str>) -> Option<String> {
    let app = handle.state::<App>();
    let busy = |id: &u32| file_columns(&app, *id).iter().any(files::Browser::working);
    wins::tabs_in(only).into_iter().filter(|(l, ids)| !WORKING_ASKED.lock().unwrap().contains(l) && ids.iter().any(busy)).map(|(l, _)| l).min()
}

/// What running transfers a File transfer tab has (`files::Browser::running`), added over its two
/// columns: how many, and the file written over one that was there. The page asks it for a tab in
/// a window of its own, which no page here shows.
#[tauri::command]
fn files_working(app: State<App>, id: u32) -> (usize, String) {
    file_columns(&app, id).iter().map(files::Browser::running).fold((0, String::new()), |(n, over), (m, o)| (n + m, if over.is_empty() { o } else { over }))
}

/// The two columns of the File transfer tab `id` (none for any other tab).
fn file_columns(app: &App, id: u32) -> Vec<files::Browser> {
    let tabs = app.tabs.lock().unwrap();
    match tabs.get(&id) {
        Some(Tab::Files(t)) => t.files.iter().cloned().chain(tabs.get(&t.local).and_then(|c| if let Tab::Local(b) = c { Some(b.clone()) } else { None })).collect(),
        _ => vec![],
    }
}

/// Files are on their way to or from another person, and no window has been asked about it yet:
/// quitting asks first.
pub(crate) fn sending_unasked() -> bool {
    send::send_running() > 0 && WORKING_ASKED.lock().unwrap().is_empty()
}

/// Quits, unless an editor tab has changes that aren't saved: its window comes up and asks
/// (App.svelte `unsaved-close`), and `unsaved_go` comes back here.
pub(crate) fn quit(handle: &AppHandle) {
    // A send or a receive that runs is asked about once, by the front window.
    let sending = sending_unasked().then(|| wins::front(handle));
    match unsaved_in(handle, None).into_iter().chain(working_in(handle, None)).min().or(sending) {
        Some(window) => {
            if let Some(w) = handle.get_window(&window) {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
            let _ = handle.emit_to(&window, "unsaved-close", serde_json::json!({ "exit": true }));
        }
        None => handle.exit(0),
    }
}

/// The person answered the question about a window's unsaved editor tabs (saved them, or let
/// them go): the close or the quit that asked goes on.
#[tauri::command]
fn unsaved_go(app: State<App>, handle: AppHandle, window: tauri::Window, exit: bool) {
    let label = window.label().to_string();
    app.texts.lock().unwrap().values_mut().filter(|t| t.window == label).for_each(|t| t.asked = true);
    // Quitting stops the transfers as a Stop does (`RunEvent::Exit`), once this has been said yes to.
    WORKING_ASKED.lock().unwrap().insert(label);
    if exit {
        quit(&handle);
    } else {
        let _ = window.close();
    }
}

/// "Keep editing": the close or quit is off, and what was answered for other windows with it.
#[tauri::command]
fn unsaved_keep(app: State<App>) {
    WORKING_ASKED.lock().unwrap().clear();
    app.texts.lock().unwrap().values_mut().for_each(|t| t.asked = false);
}

/// What an editor tab holds now: kept for the ring, and sent to it while the tab is shared.
#[tauri::command]
fn text_tab_set(app: State<App>, id: u32, text: String) {
    if let Some(t) = app.texts.lock().unwrap().get_mut(&id) {
        t.text = text;
        if let Some(sink) = &t.sink {
            let _ = sink.send(t.frame());
        }
    }
}

/// An editor tab closed: dropping its sink ends its share.
#[tauri::command]
fn text_tab_close(app: State<App>, id: u32) {
    app.texts.lock().unwrap().remove(&id);
}

/// The files of the tab an editor tab's file is on (`tab`): its file panel's connection, SFTP or SMB.
fn text_on(app: &App, handle: AppHandle, tab: u32) -> Res<files::Browser> {
    files_browser(app, handle, tab).map_err(|_| "The tab this file was opened from is closed. Save as… keeps a copy on this computer.".to_string())?.ok_or_else(|| "Open that tab's file panel and sign in to its files first.".to_string())
}

/// An editor tab's file, as text (textfile.rs): on this computer, or with `tab` on the server
/// that tab's file panel is connected to. "not found" when a file here isn't there.
#[tauri::command]
async fn text_open(app: State<'_, App>, handle: AppHandle, path: String, tab: Option<u32>) -> Res<textfile::Opened> {
    match tab {
        Some(tab) => {
            let (bytes, secs) = text_on(&app, handle, tab)?.bytes(&path).await?;
            // (Never 0, which the editor reads as "no file": a server that tells no time is 1.)
            textfile::read(&bytes, (secs * 1000).max(1))
        }
        None => tauri::async_runtime::spawn_blocking(move || textfile::open(&path)).await.map_err(|e| e.to_string())?,
    }
}

/// The strings in a file that isn't text (`textfile::strings`), for the editor tab to show: a
/// file here, or with `tab` one on that tab's server, where no more than 16 MB is read.
#[tauri::command]
async fn text_strings(app: State<'_, App>, handle: AppHandle, path: String, tab: Option<u32>) -> Res<String> {
    let bytes = match tab {
        Some(tab) => text_on(&app, handle, tab)?.bytes_to(&path, 16 << 20).await?.0,
        None => return tauri::async_runtime::spawn_blocking(move || textfile::strings_of(&path)).await.map_err(|e| e.to_string())?,
    };
    tauri::async_runtime::spawn_blocking(move || textfile::strings(&bytes)).await.map_err(|e| e.to_string())
}

/// Writes an editor tab's text back; gives the file's new stamp.
#[tauri::command]
async fn text_save(app: State<'_, App>, handle: AppHandle, path: String, text: String, eol: textfile::Eol, encoding: textfile::Encoding, tab: Option<u32>) -> Res<u64> {
    match tab {
        Some(tab) => {
            let files = text_on(&app, handle, tab)?;
            files.set_bytes(&path, &textfile::bytes(&text, eol, encoding)).await?;
            Ok((files.changed(&path).await?.unwrap_or(0) * 1000).max(1))
        }
        None => tauri::async_runtime::spawn_blocking(move || textfile::save(&path, &text, eol, encoding)).await.map_err(|e| e.to_string())?,
    }
}

/// When an editor tab's file last changed; None when it's gone. A server that can't be asked
/// (the tab closed, the connection lost) is an error, not a file gone.
#[tauri::command]
async fn text_stamp(app: State<'_, App>, handle: AppHandle, path: String, tab: Option<u32>) -> Res<Option<u64>> {
    match tab {
        Some(tab) => Ok(text_on(&app, handle, tab)?.changed(&path).await?.map(|s| (s * 1000).max(1))),
        None => Ok(textfile::stamp(&path)),
    }
}

/// Where terminal logs go (Settings > Terminal > Logging).
#[tauri::command]
fn logs_folder() -> String {
    term::logs_dir().display().to_string()
}

/// Opens the logs folder in the system's file manager, or with `shots` the screenshots one, made
/// if it isn't there yet.
#[tauri::command]
fn open_logs(app: AppHandle, shots: Option<bool>) -> Res<()> {
    let dir = if shots == Some(true) { term::shots_dir() } else { term::logs_dir() };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    support::launch(&app, &dir.display().to_string())
}

/// Where screenshots of tabs go (Settings > Terminal > Logging).
#[tauri::command]
fn shots_folder() -> String {
    term::shots_dir().display().to_string()
}

/// Starts or stops saving a terminal tab's output to a file (the tab menu); the tab's frames say
/// which it is.
#[tauri::command]
fn term_log(app: State<App>, id: u32, on: bool) -> Res<()> {
    match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => t.set_log(on, &app.look(&t.session).log_to),
        _ => Err("no such terminal".into()),
    }
}

/// Saves a picture of a tab, named `name`, in the screenshots folder: a PNG, sealed with the data
/// key if Settings says so. A terminal's picture comes from its view (`png`, base64); a desktop's,
/// website's or console's is taken here. Answers the file's path.
#[tauri::command]
async fn tab_shot(handle: AppHandle, id: u32, name: String, png: Option<String>) -> Res<String> {
    use base64::Engine;
    let png = match png {
        // (A view that hasn't drawn yet has no picture.)
        Some(b) if b.is_empty() => return Err("there is no picture of this tab yet".into()),
        Some(b) => base64::engine::general_purpose::STANDARD.decode(b).map_err(|e| e.to_string())?,
        None => {
            let pic = automation::picture(&handle, id).await?;
            tauri::async_runtime::spawn_blocking(move || automation::png(pic, None, u32::MAX)).await.map_err(|e| e.to_string())??.0
        }
    };
    let encrypt = handle.state::<App>().settings.lock().unwrap().shot_encrypt;
    let (ext, data) = if encrypt { (".png.xtm", vault::seal(&*config::key().map_err(fail)?, term::SHOT, &png)) } else { (".png", png) };
    let (path, mut file) = term::new_file(&term::shots_dir(), &name, ext).ok_or("the screenshot's file couldn't be made")?;
    use std::io::Write;
    file.write_all(&data).and_then(|_| file.flush()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// Picks an encrypted log or screenshot and saves it as it was before sealing, where the person
/// says; the new file's path, or None if cancelled.
#[tauri::command]
async fn unseal_file(window: tauri::Window) -> Res<Option<String>> {
    let pick = file_dialog(&window).set_directory(term::logs_dir()).add_filter("xtm", &["xtm"]);
    let Some(from) = pick.blocking_pick_file().and_then(|p| p.into_path().ok()) else { return Ok(None) };
    let data = std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
    let plain = term::unsealed(&config::keys().map_err(fail)?, &data)?;
    let name = from.file_stem().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let Some(to) = file_dialog(&window).set_file_name(name).blocking_save_file().and_then(|p| p.into_path().ok()) else { return Ok(None) };
    std::fs::write(&to, plain).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(Some(to.display().to_string()))
}

#[tauri::command]
fn open_url(app: AppHandle, url: String) -> Res<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("only http(s) links open in the browser".into());
    }
    support::launch(&app, &url)
}

/// An editor tab's Markdown as HTML (preview.rs); the page cleans it before showing it.
#[tauri::command]
async fn preview_markdown(text: String) -> Res<String> {
    tauri::async_runtime::spawn_blocking(move || preview::markdown(&text)).await.map_err(|e| e.to_string())?
}

/// The page of a window starts drawing a file (preview.rs `Drawing`): noted where a crash of the
/// page doesn't reach, before the page is read, styled and laid out.
#[tauri::command]
async fn preview_drawing(key: String, page: String) {
    tauri::async_runtime::spawn_blocking(move || preview::drawing_set(&key, &page)).await.ok();
}

/// The page is up and the window answers: the note goes.
#[tauri::command]
async fn preview_drawn(key: String, page: String) {
    tauri::async_runtime::spawn_blocking(move || preview::drawing_done(&key, &page)).await.ok();
}

/// Whether the last drawing of this file never finished: it then opens as text.
#[tauri::command]
async fn preview_unfinished(key: String, page: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || preview::drawing_unfinished(&key, &page)).await.unwrap_or(false)
}

/// Opens a link of a previewed page in the browser: `http`, `https` or `mailto` only, checked
/// here whatever the page asked (`open_url` has the same chokepoint for plain web links).
#[tauri::command]
fn preview_open_link(app: AppHandle, url: String) -> Res<()> {
    preview::link(&url)?;
    support::launch(&app, &url)
}

/// Hands a saved page of this computer to the system's browser: only a file whose own name ends
/// in `.html`, `.htm` or `.xhtml` (`preview::page`), never by the editor's language.
#[tauri::command]
fn preview_open_page(app: AppHandle, path: String) -> Res<()> {
    let page = preview::page(&path)?;
    support::launch(&app, &page.display().to_string())
}

/// The window's own menu (Restore, Move, Size, Minimize, Maximize, Close), as a right click on a
/// system title bar shows it: the bar is xtermium's (`own_bar`), so TitleBar.svelte asks for it.
/// Windows only, and on the main thread (a sync command), as the menu's loop must be: it opens at
/// the pointer with the items the window's state allows, and the pick goes to the window as the
/// system would send it. `new_window` (its name there, from a window with tabs) adds "New window"
/// above Close for as long as the menu is open: true when that was the pick, which the page then
/// does (making a window from this synchronous command would deadlock). `lock` (its name there)
/// goes right above Close, unless it's locked already.
#[tauri::command]
fn window_menu(window: tauri::Window, new_window: Option<String>, lock: String) -> Res<bool> {
    #[cfg(windows)]
    unsafe {
        /// Ours, among the system's own (which are 0xF000 and up).
        const NEW_WINDOW: u32 = 0x0100;
        const LOCK: u32 = 0x0101;
        use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            EnableMenuItem, GetCursorPos, GetSystemMenu, IsIconic, IsZoomed, PostMessageW, SetMenuDefaultItem, TrackPopupMenu, MF_ENABLED,
            MF_GRAYED, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_SYSCOMMAND,
        };
        use windows::Win32::UI::WindowsAndMessaging::{DeleteMenu, InsertMenuW, MF_BYCOMMAND, MF_STRING, SC_CLOSE};
        let hwnd = HWND(window.hwnd().map_err(|e| e.to_string())?.0 as _);
        let menu = GetSystemMenu(hwnd, false);
        let (max, min) = (IsZoomed(hwnd).as_bool(), IsIconic(hwnd).as_bool());
        let on = |id: u32, yes: bool| {
            let _ = EnableMenuItem(menu, id, if yes { MF_ENABLED } else { MF_GRAYED });
        };
        on(SC_RESTORE, max || min);
        on(SC_MOVE, !max && !min);
        on(SC_SIZE, !max && !min);
        on(SC_MINIMIZE, !min);
        on(SC_MAXIMIZE, !max);
        let _ = SetMenuDefaultItem(menu, if max { SC_RESTORE } else { SC_MAXIMIZE }, 0);
        // Before Close, in its group. The system keeps this menu for the window, so it's taken out
        // again once the menu is shut.
        if let Some(name) = new_window.as_deref().filter(|n| !n.is_empty()) {
            let _ = InsertMenuW(menu, SC_CLOSE, MF_BYCOMMAND | MF_STRING, NEW_WINDOW as usize, &windows::core::HSTRING::from(name));
        }
        if !lock::is_locked() {
            let _ = InsertMenuW(
                menu,
                SC_CLOSE,
                MF_BYCOMMAND | MF_STRING,
                LOCK as usize,
                &windows::core::HSTRING::from(lock.as_str()),
            );
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, Some(0), hwnd, None);
        let _ = DeleteMenu(menu, NEW_WINDOW, MF_BYCOMMAND);
        let _ = DeleteMenu(menu, LOCK, MF_BYCOMMAND);
        if cmd.0 as u32 == LOCK {
            lock_picked(window.app_handle());
            return Ok(false);
        }
        if cmd.0 as u32 == NEW_WINDOW {
            return Ok(true);
        }
        if cmd.0 != 0 {
            let _ = PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(cmd.0 as usize), LPARAM(0));
        }
    }
    #[cfg(not(windows))]
    let _ = (window, new_window, lock);
    Ok(false)
}

/// Opens THIRD-PARTY-NOTICES.txt, which every build carries next to the app (tauri.conf.json
/// `bundle.resources`), in the system's viewer for text (Settings > About).
#[tauri::command]
fn open_notices(app: AppHandle) -> Res<()> {
    let dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    let file = dunce::simplified(&dir).join("THIRD-PARTY-NOTICES.txt");
    if !file.is_file() {
        return Err("The third-party notices are missing: reinstall xtermium to get them back.".into());
    }
    support::launch(&app, &file.display().to_string())
}

/// Opens terminal tab `id`'s folder in VS Code (`term::code_args`): `cwd` is the shell's, empty
/// when the shell doesn't say. Then an SSH session's is asked of the host (`ssh::shell_dir`).
#[tauri::command]
async fn open_in_code(app: State<'_, App>, id: u32, cwd: String) -> Res<()> {
    let (kind, asked) = match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => {
            let asked = (t.is_ssh() && !cwd.starts_with('/')).then(|| {
                let (reply, rx) = tokio::sync::oneshot::channel();
                let _ = t.tx().send(ssh::Ctl::Cwd(reply));
                rx
            });
            (t.session.kind.clone(), asked)
        }
        _ => return Err("no such terminal".into()),
    };
    let cwd = match asked {
        Some(rx) => rx.await.map_err(|_| "The session isn't connected.".to_string())?.map_err(|e| format!("SFTP: {e:#}"))?,
        None => cwd,
    };
    let args = term::code_args(&kind, &cwd, &app.settings.lock().unwrap().ssh_user)?;
    tauri::async_runtime::spawn_blocking(move || {
        use std::process::Stdio;
        // VS Code's command is a batch file on Windows, which Rust only finds by its full name.
        let mut cmd = std::process::Command::new(if cfg!(windows) { "code.cmd" } else { "code" });
        cmd.args(args);
        support::with_shell_env(&mut cmd);
        let mut cmd = flatpak::on_host(cmd).map_err(|e| format!("VS Code: {e}"))?;
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        term::no_window(&mut cmd);
        match cmd.status() {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => Err(format!("VS Code's code command failed ({s}).")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err("VS Code wasn't found: install it, and check that its code command is on your PATH.".into())
            }
            Err(e) => Err(format!("VS Code: {e}")),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Whether "Open in xtermium" is on folders' menus in File Explorer; None where there's no such
/// menu (not Windows).
#[tauri::command]
fn explorer_menu() -> Option<bool> {
    explorer::state()
}

/// Adds "Open in xtermium" to File Explorer's folder menus, named `label`, or takes it away.
#[tauri::command]
fn set_explorer_menu(on: bool, label: String) -> Res<()> {
    explorer::set(on, &label)
}

/// `assistant`: the tab is one an assistant or a script asked for, so the session's remembered ports
/// stay closed (nothing it calls opens one).
#[tauri::command]
fn open_term(
    app: State<App>,
    handle: AppHandle,
    mut session: Session,
    out: Channel,
    assistant: Option<bool>,
) -> Res<u32> {
    if seal::needed(&session.kind) {
        seal::check()?;
    }
    app.store.lock().unwrap().resolve(&mut session.kind);
    if let Kind::Shell { program, .. } = &mut session.kind
        && program.is_empty()
    {
        *program = app.settings.lock().unwrap().shell.clone();
    }
    let look = app.look(&session);
    let saved = app.saved_ssh(&session.id, |ssh| ((!ssh.ports_off), ssh.ports.clone()));
    let tab = term::Tab::open(session, look, app.prompter.clone(), out);
    let id = app.next_id.fetch_add(1, Relaxed);
    if let Some(ports) = tab.ports() {
        let (of, reopen, remembered) = match saved {
            Some((of, (reopen, ports))) => (Some(of), reopen, ports),
            None => (None, true, vec![]),
        };
        let remembered = if assistant == Some(true) { vec![] } else { remembered };
        ports.begin(of, reopen, &remembered, move || drop(handle.emit("ports", id)));
    }
    app.tabs.lock().unwrap().insert(id, Tab::Term(Box::new(tab)));
    Ok(id)
}

/// An SSH tab's ports (ports.rs).
fn forwards(app: &App, id: u32) -> Option<Arc<ports::Forwards>> {
    match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => t.ports(),
        _ => None,
    }
}

/// Changes what the tab's saved session remembers of its ports; nothing for a typed address.
fn remember(handle: &AppHandle, of: &ports::Forwards, change: impl FnOnce(&mut config::Ssh)) -> Res<()> {
    let (Some(session), ..) = of.memory() else { return Ok(()) };
    let app = handle.state::<App>();
    let _switching = switching()?;
    let changed = |store: &mut Store| {
        let s = store.session_by_id_mut(&session)?;
        let config::Kind::Ssh(ssh) = &mut s.kind else { return None };
        let before = ssh.clone();
        change(ssh);
        let changed = *ssh != before;
        if changed {
            s.modified = config::now_ms();
        }
        Some(changed)
    };
    let mut held = app.store.lock().unwrap();
    let in_use = held.sessions.iter().any(|s| s.id == session);
    let done = if in_use { changed(&mut held) } else { changed(&mut app.rest.lock().unwrap()) };
    let shown = in_use.then(|| held.clone());
    drop(held);
    if done == Some(true) {
        app.save_store()?;
        if let Some(store) = shown {
            wins::tell_others(handle, "", "store", Page::from(&store));
        }
    }
    Ok(())
}

/// What a tab's ports panel shows. `ask`: ask the server what it listens on first.
#[tauri::command]
async fn ports_state(app: State<'_, App>, id: u32, ask: bool, again: Option<bool>) -> Res<Option<ports::State>> {
    let Some(of) = forwards(&app, id) else { return Ok(None) };
    if ask && !lock::is_locked() {
        of.refresh(again == Some(true)).await;
    }
    Ok(Some(of.state()))
}

/// Opens `to` ("8080", "db:5432") of the tab's server here, on `local` if the person chose one.
#[tauri::command]
async fn port_open(app: State<'_, App>, handle: AppHandle, id: u32, to: String, local: Option<u16>) -> Res<String> {
    let of = forwards(&app, id).ok_or("no such tab")?;
    of.open(&to, local)?;
    let (_, reopen, ticks) = of.memory();
    let opened = ports::parse_to(&to).map(|(h, p)| ports::written(&h, p));
    remember(&handle, &of, |ssh| {
        if let Some(port) = ticks.into_iter().find(|p| reopen && Some(&p.to) == opened.as_ref()) {
            match ssh.ports.iter_mut().find(|p| p.to == port.to) {
                Some(old) => *old = port,
                None => ssh.ports.push(port),
            }
        }
    })?;
    Ok(opened.unwrap_or_default())
}

/// A closed tab that still runs for its grace time listens to nothing (`on`), and again once reopened.
#[tauri::command]
async fn ports_hold(app: State<'_, App>, id: u32, on: bool) -> Res<()> {
    if let Some(of) = forwards(&app, id) {
        of.hold(on);
    }
    Ok(())
}

#[tauri::command]
async fn port_close(app: State<'_, App>, handle: AppHandle, id: u32, to: String) -> Res<()> {
    let Some(of) = forwards(&app, id) else { return Ok(()) };
    of.close(&to).await;
    let closed = ports::parse_to(&to).map(|(h, p)| ports::written(&h, p));
    remember(&handle, &of, |ssh| ssh.ports.retain(|p| Some(&p.to) != closed.as_ref()))
}

/// "Open these again next time".
#[tauri::command]
async fn ports_reopen(app: State<'_, App>, handle: AppHandle, id: u32, on: bool) -> Res<()> {
    let of = forwards(&app, id).ok_or("no such tab")?;
    of.set_reopen(on);
    let (.., ticks) = of.memory();
    remember(&handle, &of, |ssh| (ssh.ports_off, ssh.ports) = (!on, ticks))
}

/// One tab's open ports, for the Tunnels window.
#[derive(Serialize)]
struct TabPorts {
    tab: u32,
    name: String,
    ports: Vec<ports::View>,
}

/// Every tab's open ports, in the order the tabs were opened.
#[tauri::command]
fn ports_all(app: State<App>) -> Vec<TabPorts> {
    let tabs: Vec<_> = app
        .tabs
        .lock()
        .unwrap()
        .iter()
        .filter_map(|(id, t)| match t {
            Tab::Term(t) => Some((*id, t.session.name.clone(), t.ports()?)),
            _ => None,
        })
        .collect();
    let mut all: Vec<_> = tabs.into_iter().map(|(tab, name, of)| TabPorts { tab, name, ports: of.open_ports() }).filter(|t| !t.ports.is_empty()).collect();
    all.sort_by_key(|t| t.tab);
    all
}

/// A remote desktop tab: RDP or VNC.
#[tauri::command]
fn open_rdp(app: State<App>, view: tauri::Webview, mut session: Session, out: Channel, width: u16, height: u16, scale: u16) -> Res<u32> {
    let (password, gateway, sftp) = {
        let store = app.store.lock().unwrap();
        // A VNC tab's file panel: SFTP to the same host, as its user (a shared login's with
        // its key and password, then the usual ways).
        let sftp = match &session.kind {
            Kind::Vnc { host, user, credential, .. } => {
                let mut ep = config::Endpoint { host: host.clone(), port: 22, user: user.clone(), credential: credential.clone(), ..Default::default() };
                store.resolve_endpoint(&mut ep);
                Some(ep)
            }
            _ => None,
        };
        (store.resolve(&mut session.kind), store.gateway(&session.kind), sftp)
    };
    let quality = match session.kind {
        Kind::Rdp { quality: Some(q), .. } => q,
        Kind::Rdp { quality: None, .. } => app.settings.lock().unwrap().rdp_quality,
        Kind::Vnc { .. } => {
            let mut tab = vnc::VncTab::open(session, app.prompter.clone(), out, password, gateway.clone());
            tab.sftp = sftp.map(|ep| (ep, gateway));
            let id = app.next_id.fetch_add(1, Relaxed);
            app.tabs.lock().unwrap().insert(id, Tab::Vnc(Box::new(tab)));
            return Ok(id);
        }
        _ => return Err("not a remote desktop session".into()),
    };
    // RDP wants an even width; clamp to what servers accept.
    let size = [width.clamp(640, 8192) & !1, height.clamp(480, 8192), scale.clamp(100, 500)];
    let (sound, threads) = {
        let s = app.settings.lock().unwrap();
        (s.rdp_sound, s.rdp_threads)
    };
    let tab = rdp::RdpTab::open(session, app.prompter.clone(), out, Some(view), size, quality, sound, threads, password, gateway);
    let id = app.next_id.fetch_add(1, Relaxed);
    app.tabs.lock().unwrap().insert(id, Tab::Rdp(Box::new(tab)));
    Ok(id)
}

/// A Files tab: its server's column over SFTP, opening in the session's `start`, and this
/// computer's beside it, in its `local` folder. The login is the session's shared one, else a
/// remembered password, else a question with Remember, and the host key is asked about, all as an
/// SSH tab's (ssh.rs `connect`). Sync: it makes no window, and the columns open in the background.
#[tauri::command]
fn files_tab(app: State<App>, handle: AppHandle, mut session: Session) -> Res<FilesTabIds> {
    app.store.lock().unwrap().resolve(&mut session.kind);
    let Kind::Files { local, .. } = &session.kind else { return Err("not a Files session".into()) };
    // Said before anything is made, and before anything is asked: no half a tab.
    files_ready(&session.kind)?;
    let (id, left) = (app.next_id.fetch_add(1, Relaxed), app.next_id.fetch_add(1, Relaxed));
    let here = if local.is_empty() { String::new() } else { paths::expand(local.here()).to_string_lossy().into_owned() };
    let there = files_server(&app, handle.clone(), &session.kind, id)?;
    let mut tabs = app.tabs.lock().unwrap();
    tabs.insert(left, Tab::Local(files::Browser::local(handle, left, here)));
    tabs.insert(id, Tab::Files(Box::new(FilesTab { session, files: Some(there), local: left })));
    Ok(FilesTabIds { id, local: left })
}

/// Whether a Files session can be opened at all: an S3 address, region or bucket that won't do is
/// said plainly, before anything is asked, and nothing connects.
fn files_ready(kind: &Kind) -> Res<()> {
    match kind {
        Kind::Files { how: config::FilesHow::S3, endpoint, region, bucket, .. } => s3::S3::new(endpoint, region, bucket, true, "k".into(), "s".into()).map(drop),
        Kind::Files { how: config::FilesHow::Ftp, target, tls, .. } => ftp::Ftp::new(&target.host, target.port, *tls, "u", Secret::default()).map(drop),
        _ => Ok(()),
    }
}

/// A Files session's server column, opened as its way says (with `id` the number of the tab it
/// belongs to). The login is the session's shared one, else a remembered one, else asked.
fn files_server(app: &App, handle: AppHandle, kind: &Kind, id: u32) -> Res<files::Browser> {
    let Kind::Files { how, target, jump, endpoint, region, bucket, path_style, tls, start, .. } = kind else { return Err("not a Files session".into()) };
    // Opened again after it failed: not with a question for the login that is only out of reach.
    seal::check()?;
    match how {
        config::FilesHow::Sftp => Ok(files::Browser::sftp_alone(target.clone(), jump.clone(), start.clone(), app.prompter.clone(), handle, id)),
        config::FilesHow::S3 => {
            Ok(files::Browser::s3(target.clone(), endpoint.clone(), region.clone(), bucket.clone(), *path_style, start.clone(), app.prompter.clone(), handle, id))
        }
        config::FilesHow::Ftp => Ok(files::Browser::ftp(target.clone(), *tls, start.clone(), app.prompter.clone(), handle, id)),
    }
}

/// This computer's column of the Files tab `id`, for a window that takes the tab over from another.
#[tauri::command]
fn files_local(app: State<App>, id: u32) -> Option<u32> {
    match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Files(t)) => Some(t.local),
        _ => None,
    }
}

/// Closes a Files tab, both of its columns (`close_tab` does the same).
#[tauri::command]
fn files_tab_close(app: State<App>, handle: AppHandle, id: u32) {
    close_tab(app, handle, id);
}

/// A Containers place's tab (the list of what runs there): nothing runs until `containers_list`.
/// A pinned container is a terminal (`open_term`) instead. The place on a server gets a
/// connection of its own, when first needed, with the SSH session's login, jump host, gateway and
/// host key rules, and the app's prompts; `containers_tab_close` ends it with the running program.
#[tauri::command]
fn containers_tab(app: State<App>, mut session: Session) -> Res<u32> {
    app.store.lock().unwrap().resolve(&mut session.kind);
    if matches!(&session.kind, Kind::Containers { pin: Some(_), .. }) {
        return Err("a pinned container opens as a terminal".into());
    }
    let (place, _) = containers::place_of(&session.kind)?;
    let runner = match &session.kind {
        Kind::Containers { via: Some(ssh), .. } => containers::Runner::on((**ssh).clone(), app.prompter.clone()),
        _ => containers::Runner::here(),
    };
    let id = app.next_id.fetch_add(1, Relaxed);
    let on = match &session.kind {
        Kind::Containers { on, .. } => on.as_str(),
        _ => "",
    };
    app.places.lock().unwrap().insert(id, Arc::new(containers::PlaceTab::new(place, runner).owned_by(&session.id, on)));
    Ok(id)
}

/// Ends a place's tab: the program running for it, its connection and any question it was asking.
#[tauri::command]
fn containers_tab_close(app: State<App>, id: u32) {
    if let Some(p) = app.places.lock().unwrap().remove(&id) {
        p.close();
    }
}

/// What runs in the place now. A second ask while one is being read gets that one's answer. `fresh` is a person's refresh, not the poll.
#[tauri::command]
async fn containers_list(app: State<'_, App>, id: u32, fresh: Option<bool>) -> Res<containers::Listed> {
    let place = app.places.lock().unwrap().get(&id).cloned().ok_or("this tab is closed")?;
    // A person's refresh asks again whether the node is a Swarm manager; the poll leaves it be.
    if fresh == Some(true) { place.list_fresh().await } else { place.list().await }
}

/// `start`, `stop`, `restart` or `details` on `target`, in the context the list it was clicked in
/// came with (`Listed.context`; a session that names its own context uses that).
#[tauri::command]
async fn containers_do(app: State<'_, App>, id: u32, target: containers::Target, action: String, context: String) -> Res<String> {
    let place = app.places.lock().unwrap().get(&id).cloned().ok_or("this tab is closed")?;
    place.act(&target, &action, &context).await
}

/// Kubernetes: this tab lists in `context` and `namespace` from now on ("" is the context in use, every namespace; none
/// leaves one as it is). For this tab alone: the saved session isn't changed.
#[tauri::command]
fn containers_pick(app: State<App>, id: u32, context: Option<String>, namespace: Option<String>) -> Res<()> {
    let place = app.places.lock().unwrap().get(&id).cloned().ok_or("this tab is closed")?;
    place.pick(context.as_deref(), namespace.as_deref())
}

/// The kubeconfig's contexts and the one in use, for the context picker.
#[tauri::command]
async fn containers_choices(app: State<'_, App>, id: u32) -> Res<containers::Choices> {
    let place = app.places.lock().unwrap().get(&id).cloned().ok_or("this tab is closed")?;
    place.choices().await
}

/// The namespaces of `context`, for the namespace picker.
#[tauri::command]
async fn containers_namespaces(app: State<'_, App>, id: u32, context: String) -> Res<Vec<String>> {
    let place = app.places.lock().unwrap().get(&id).cloned().ok_or("this tab is closed")?;
    place.namespaces(&context).await
}

/// Whether the pod a row names is still the one it was (its uid, read again), before a shell or logs open on it.
#[tauri::command]
async fn containers_check(app: State<'_, App>, id: u32, target: containers::Target, context: String) -> Res<()> {
    let place = app.places.lock().unwrap().get(&id).cloned().ok_or("this tab is closed")?;
    place.check(&target, &context).await
}

/// Saves a terminal's scrollback and screen as text; the path, or None if cancelled.
#[tauri::command]
async fn save_output(handle: AppHandle, window: tauri::Window, id: u32) -> Res<Option<String>> {
    let (name, text) = match handle.state::<App>().tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => (t.session.name.clone(), t.text(usize::MAX / 2)),
        _ => return Err("no such terminal".into()),
    };
    let file = clean::file_name(&format!("{} {name}.txt", chrono::Local::now().format("%Y-%m-%d %H-%M-%S")));
    let dialog = file_dialog(&window).set_file_name(file).add_filter("txt", &["txt"]);
    let Some(path) = dialog.blocking_save_file().and_then(|p| p.into_path().ok()) else { return Ok(None) };
    std::fs::write(&path, text + "\n").map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
fn close_tab(app: State<App>, handle: AppHandle, id: u32) {
    // A Containers place (a tab in a window of its own is ended from here).
    if let Some(p) = app.places.lock().unwrap().remove(&id) {
        p.close();
    }
    let (tab, column) = {
        let mut tabs = app.tabs.lock().unwrap();
        let tab = tabs.remove(&id);
        // A Files tab's column of this computer goes with it.
        let column = match &tab {
            Some(Tab::Files(t)) => tabs.remove(&t.local),
            _ => None,
        };
        (tab, column)
    };
    // What its file panels still do ends (a File transfer tab's two columns, or the panel beside a tab).
    tab.iter().chain(column.iter()).for_each(end_files);
    // A tab shared with a Terminal Co-op ring stops being shared.
    coop::forget(id);
    // Nor does it keep the keyboard (an RDP tab's Windows keys).
    rdp::let_go(id);
    // A detached tab's window goes with it.
    if let Some(w) = handle.get_webview_window(&detached_label(id)) {
        let _ = w.destroy();
    }
    // Shuts the backend down, off the UI thread: a stuck session must not freeze the window.
    std::thread::spawn(move || drop((tab, column)));
}

/// Ends what the file panels of `tab` are doing: their jobs as a Stop does, a connection being
/// opened and its question (`files::Browser::close`). For a tab that is going away.
fn end_files(tab: &Tab) {
    let panel = match tab {
        Tab::Term(t) => t.files.as_ref(),
        Tab::Rdp(t) => t.files.as_ref(),
        Tab::Vnc(t) => t.files.as_ref(),
        Tab::Files(t) => t.files.as_ref(),
        Tab::Local(b) => Some(b),
    };
    if let Some(b) = panel {
        b.close();
    }
}

/// A window with xtermium's own title bar (ui/lib/TitleBar.svelte) instead of the system's, so it
/// looks the same everywhere: Windows and Linux lose the system's bar and get drawn buttons; macOS
/// keeps its own three buttons, laid over the page.
fn own_bar(b: tauri::WebviewWindowBuilder<'_, tauri::Wry, AppHandle>) -> tauri::WebviewWindowBuilder<'_, tauri::Wry, AppHandle> {
    #[cfg(target_os = "macos")]
    return b.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    #[cfg(not(target_os = "macos"))]
    b.decorations(false)
}

/// The menu bar on macOS. Tauri's own takes ⌘W, which closes a tab here, and its Quit ends xtermium without a
/// question about unsaved files. Edit stays: ⌘C, ⌘V and the like reach text fields only through it.
/// Built on every system so that each one's compiler checks it.
fn menu_bar(h: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem as Item, Submenu, WINDOW_SUBMENU_ID};
    let line = || Item::separator(h);
    let name = &h.package_info().name;
    // Its id is the tray's Exit: that handler hears every menu (tray.rs).
    let quit = MenuItem::with_id(h, "exit", format!("Quit {name}"), true, Some("Cmd+Q"))?;
    let lock = MenuItem::with_id(h, "lock", "Lock", true, None::<&str>)?;
    let about = Item::about(h, None, Some(Default::default()))?;
    Menu::with_items(
        h,
        &[
            &Submenu::with_items(
                h,
                name,
                true,
                &[
                    &about,
                    &line()?,
                    &Item::services(h, None)?,
                    &line()?,
                    &Item::hide(h, None)?,
                    &Item::hide_others(h, None)?,
                    &line()?,
                    &lock,
                    &quit,
                ],
            )?,
            &Submenu::with_items(
                h,
                "Edit",
                true,
                &[&Item::undo(h, None)?, &Item::redo(h, None)?, &line()?, &Item::cut(h, None)?, &Item::copy(h, None)?, &Item::paste(h, None)?, &Item::select_all(h, None)?],
            )?,
            &Submenu::with_items(h, "View", true, &[&Item::fullscreen(h, None)?])?,
            &Submenu::with_id_and_items(h, WINDOW_SUBMENU_ID, "Window", true, &[&Item::minimize(h, None)?, &Item::maximize(h, None)?])?,
        ],
    )
}

/// The window a terminal tab was detached to.
fn detached_label(id: u32) -> String {
    format!("tab-{id}")
}

/// Moves tab `id` (a terminal or RDP) to a window of its own, `width` × `height`. `state` is what the
/// window's page starts from (ui/lib/Detached.svelte). Closing the window puts the tab back.
/// Async: making a window from a synchronous command deadlocks on Windows.
#[tauri::command]
async fn detach_tab(handle: AppHandle, id: u32, title: String, state: serde_json::Value, width: f64, height: f64) -> Res<()> {
    let w = own_bar(tauri::WebviewWindowBuilder::new(&handle, detached_label(id), tauri::WebviewUrl::App("index.html".into())))
        .title(title)
        .inner_size(width.max(320.0), height.max(200.0))
        .min_inner_size(320.0, 200.0)
        .transparent(true)
        .initialization_script(format!("window.__DETACHED__ = {state};"))
        .data_directory(config::webview_dir())
        .build()
        .map_err(|e| e.to_string())?;
    tray::window_icon(&w.as_ref().window(), &handle);
    let h = handle.clone();
    w.on_window_event(move |e| {
        // With the main window gone (the app is quitting), it just closes.
        if let tauri::WindowEvent::CloseRequested { api, .. } = e
            && h.get_window("main").is_some()
        {
            api.prevent_close();
            // Whichever window has the tab takes it back.
            let _ = h.emit("reattach", serde_json::json!({ "id": id }));
        }
    });
    Ok(())
}

/// A window shows tab `id` (a terminal or remote desktop) from now on, on `out`; false if the tab is gone.
/// Back in a window with tabs, the window it was detached to closes.
#[tauri::command]
fn tab_attach(app: State<App>, window: tauri::Window, view: tauri::Webview, id: u32, out: Channel) -> bool {
    match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => t.attach(out),
        Some(Tab::Rdp(t)) => {
            // The view it leaves may be gone without letting go of the keyboard.
            rdp::let_go(id);
            t.attach(out, view)
        }
        Some(Tab::Vnc(t)) => t.attach(out),
        // Its columns speak through `files` events, which every window hears.
        Some(Tab::Files(_) | Tab::Local(_)) => {}
        // A Containers place keeps no channel: the window only has to know it is still there.
        None if app.places.lock().unwrap().contains_key(&id) => {}
        None => return false,
    }
    if wins::has_tabs(window.label())
        && let Some(w) = window.app_handle().get_webview_window(&detached_label(id))
    {
        let _ = w.destroy();
    }
    true
}

/// Types into tab `src` and, with broadcast on, into every other ticked tab (broadcast.rs).
fn type_into(app: &App, handle: &AppHandle, tabs: &HashMap<u32, Tab>, src: u32, evs: &[term::Typed]) {
    let Some(Tab::Term(t)) = tabs.get(&src) else { return };
    t.apply(evs);
    broadcast::share(app, handle, tabs, src, broadcast::Typing::Term(evs));
}

// Keys and clicks may read the clipboard (paste), and async commands run off the main thread: a
// sync one runs on it, and on X11 the read waits for the clipboard's owner to answer. When that
// owner is xtermium's own page (text copied from Settings), the answer comes from the main
// thread, which is busy waiting: a frozen window, then an empty paste once arboard gives up.
#[tauri::command]
async fn term_key(app: State<'_, App>, handle: AppHandle, id: u32, key: term::Key) -> Res<()> {
    let mut tabs = app.tabs.lock().unwrap();
    let Some(Tab::Term(t)) = tabs.get_mut(&id) else { return Ok(()) };
    if let Some(ev) = t.key(&key) {
        type_into(&app, &handle, &tabs, id, &[ev]);
    }
    Ok(())
}

#[tauri::command]
fn term_text(app: State<App>, handle: AppHandle, id: u32, text: String, token: Option<bool>) {
    // `token`: a command of the MCP page, which has a place for the automation token.
    let text = if token == Some(true) { app.marks(|m| m.with_token(&text)) } else { text };
    // Line breaks (snippets) press Enter, encoded for the terminal's mode like a typed one.
    type_into(&app, &handle, &app.tabs.lock().unwrap(), id, &term::typed(&text));
}

/// A pointer event; returns a link's address on Ctrl+click, for the UI to open.
#[tauri::command]
async fn term_mouse(app: State<'_, App>, id: u32, ev: term::Mouse) -> Res<Option<String>> {
    Ok(match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => t.mouse(&ev),
        _ => None,
    })
}

/// `cw`/`ch`: cell size in device pixels.
#[tauri::command]
fn term_resize(app: State<App>, id: u32, cols: usize, rows: usize, cw: f32, ch: f32) {
    if let Some(Tab::Term(t)) = app.tabs.lock().unwrap().get(&id) {
        t.resize(cols, rows, (cw, ch));
    }
    coop::resized(id, cols, rows);
}

/// Whether a terminal's view is on screen: one nobody sees gets few frames (term.rs `frames`).
#[tauri::command]
fn term_visible(app: State<App>, id: u32, on: bool) {
    if let Some(Tab::Term(t)) = app.tabs.lock().unwrap().get(&id) {
        t.set_seen(on);
    }
}

/// The scroll bar: shows the screen `back` rows up from the bottom of a terminal's output.
#[tauri::command]
fn term_scroll(app: State<App>, id: u32, back: usize) {
    if let Some(Tab::Term(t)) = app.tabs.lock().unwrap().get(&id) {
        t.scroll_to(back);
    }
}


/// The status bar's facts about a tab (terminal tabs; None for others, the UI knows enough).
/// `stats` asks for the server's CPU, memory and disk every that many seconds (SSH tabs, stats.rs):
/// only while the bar asks, its window is on screen and xtermium isn't locked.
#[tauri::command]
fn tab_info(app: State<App>, window: tauri::Window, id: u32, stats: Option<u32>) -> Option<term::Info> {
    let seen = window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false);
    let stats = stats.filter(|_| seen && !lock::is_locked());
    match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => Some(t.info(stats)),
        _ => None,
    }
}

/// The find bar: (matches, current one 1-based), or None when a newer search took over. See
/// term::Finder. Off the main thread, and without the tabs' lock: a long scrollback takes a while.
#[tauri::command]
async fn term_find(app: State<'_, App>, id: u32, query: String, case: bool, step: i32) -> Res<Option<(usize, usize)>> {
    let finder = match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => t.finder(),
        _ => return Ok(Some((0, 0))),
    };
    tauri::async_runtime::spawn_blocking(move || finder.find(&query, case, step)).await.map_err(|e| e.to_string())
}

/// The tabs broadcast types into, all of them at once (none: it's off). The UI sends the whole
/// list whenever it changes, so a tab that reconnected under a new id can't stay ticked here.
#[tauri::command]
fn set_broadcast(app: State<App>, window: tauri::Window, ids: HashSet<u32>) {
    app.broadcast.lock().unwrap().insert(window.label().into(), ids);
}

/// Async: the shared clipboard and paste read the clipboard, which on X11 can wait for its owner,
/// and that may be our own page needing the main loop (as `term_key`).
#[tauri::command]
async fn rdp_input(handle: AppHandle, id: u32, ev: rdp::Input) -> Res<()> {
    desktop_input(&handle, id, ev);
    Ok(())
}

/// Keyboard and pointer for remote desktop tab `id`: from its view (`rdp_input`) or from the
/// keyboard hook that takes the system's shortcuts for it (rdp.rs `grab`).
pub(crate) fn desktop_input(handle: &AppHandle, id: u32, ev: rdp::Input) {
    let app = handle.state::<App>();
    let tabs = app.tabs.lock().unwrap();
    broadcast::share(&app, handle, &tabs, id, broadcast::Typing::Desktop(&ev));
    match tabs.get(&id) {
        Some(Tab::Rdp(t)) => t.input(ev),
        Some(Tab::Vnc(t)) => t.input(ev),
        _ => {}
    }
}

/// Files and folders dropped on RDP tab `id`'s desktop at (`x`, `y`), in desktop pixels: pasted
/// there (rdp.rs `drop_files`). Its own command, not an `rdp::Input`: input also comes from Co-op
/// guests and broadcast, and neither may hand the desktop this computer's files.
#[tauri::command]
async fn rdp_drop(handle: AppHandle, id: u32, x: u16, y: u16, paths: Vec<String>) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let app = handle.state::<App>();
        let wait = match app.tabs.lock().unwrap().get(&id) {
            Some(Tab::Rdp(t)) => t.drop_files(x, y, paths)?,
            _ => return Err("no such RDP tab".to_string()),
        };
        wait()
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The window took a frame of RDP or VNC tab `id`: the next may come (rdp_proto.rs
/// `ToHelper::Drawn`, vnc.rs `Ctl::Drawn`).
/// Async so the acknowledgement doesn't wait behind the main thread.
#[tauri::command]
async fn rdp_drawn(app: State<'_, App>, id: u32) -> Res<()> {
    match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Rdp(t)) => t.drawn(),
        Some(Tab::Vnc(t)) => t.drawn(),
        _ => {}
    }
    Ok(())
}

/// The page has the memory of `token` for an RDP tab's big frames (pane.rs).
#[tauri::command]
async fn rdp_shared(app: State<'_, App>, id: u32, token: u32) -> Res<()> {
    if let Some(Tab::Rdp(t)) = app.tabs.lock().unwrap().get(&id) {
        t.shared(token);
    }
    Ok(())
}

/// Opens a tab's file panel and publishes its state. SSH tabs get SFTP on first use; an RDP
/// tab's panel needs `smb_connect` first. Returns whether the panel has something to show.
#[tauri::command]
fn files_open(app: State<App>, handle: AppHandle, id: u32) -> Res<bool> {
    // This computer's column is the panel's alone, never a tool's: `files_browser` doesn't know it.
    let local = match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Local(b)) => Some(b.clone()),
        _ => None,
    };
    let b = match local {
        Some(b) => Some(b),
        None => files_browser(&app, handle, id)?,
    };
    if let Some(b) = &b {
        b.publish();
    }
    Ok(b.is_some())
}

const FILES_OFF: &str = "File transfer is off for this session: its settings turn it back on.";

/// How tab `id`'s file panel reaches files: "sftp", "smb" or "off". The session says (its
/// settings, else its kind's own way); the panel's switch goes over that for the open tab, but
/// never over "off".
fn how(app: &App, id: u32, session: &Session) -> &'static str {
    match session.files_how() {
        "off" => "off",
        own => app.files_how.lock().unwrap().get(&id).copied().unwrap_or(own),
    }
}

/// How a tab's file panel reaches files, for the panel; a Files tab's columns say "local" and its way (sftp, s3 or ftp).
#[tauri::command]
fn files_how(app: State<App>, id: u32) -> Res<&'static str> {
    match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => Ok(how(&app, id, &t.session)),
        Some(Tab::Rdp(t)) => Ok(how(&app, id, &t.session)),
        Some(Tab::Vnc(t)) => Ok(how(&app, id, &t.session)),
        Some(Tab::Files(t)) => Ok(match &t.session.kind {
            Kind::Files { how: config::FilesHow::S3, .. } => "s3",
            Kind::Files { how: config::FilesHow::Ftp, .. } => "ftp",
            _ => "sftp",
        }),
        Some(Tab::Local(_)) => Ok("local"),
        None => Err("no such tab".into()),
    }
}

/// The panel switched how a tab's files travel (SFTP or SMB), for as long as the tab is open: what
/// was open the other way is let go, and the panel signs in again.
#[tauri::command]
fn files_use(app: State<App>, id: u32, method: String) -> Res<()> {
    let method = match method.as_str() {
        "sftp" => "sftp",
        "smb" => "smb",
        _ => return Err("SFTP or SMB".into()),
    };
    let mut tabs = app.tabs.lock().unwrap();
    let (session, files) = match tabs.get_mut(&id) {
        Some(Tab::Term(t)) if t.is_ssh() => (&t.session, &mut t.files),
        Some(Tab::Rdp(t)) => (&t.session, &mut t.files),
        _ => return Err("Only SSH and RDP tabs can switch.".into()),
    };
    if session.files_how() == "off" {
        return Err(FILES_OFF.into());
    }
    app.files_how.lock().unwrap().insert(id, method);
    *files = None;
    Ok(())
}

/// Opens an RDP tab's files over SFTP: an SSH connection of the panel's own to the desktop's host,
/// as `user` (the usual host key and password questions follow).
#[tauri::command]
fn sftp_connect(app: State<App>, handle: AppHandle, id: u32, user: String) -> Res<()> {
    let mut tabs = app.tabs.lock().unwrap();
    let Some(Tab::Rdp(t)) = tabs.get_mut(&id) else { return Err("no such RDP tab".into()) };
    if how(&app, id, &t.session) != "sftp" {
        return Err(FILES_OFF.into());
    }
    let mut target = config::Endpoint { host: t.host(), port: 22, user: clean::text(&user), ..Default::default() };
    // As the desktop's own login, its password is tried before one is asked for.
    if let Some((own, password)) = t.login()
        && own.rsplit('\\').next() == Some(target.user.as_str())
    {
        target.password = Some(password);
    }
    t.files = Some(files::Browser::sftp_alone(target, t.gateway.clone(), String::new(), app.prompter.clone(), handle, id));
    Ok(())
}

/// A tab's files, opened if they can be without asking (the panel and automation's file tools).
/// A Files tab's are its server's: this computer's column is no tab here, so no tool reaches it.
pub(crate) fn files_browser(app: &App, handle: AppHandle, id: u32) -> Res<Option<files::Browser>> {
    let mut tabs = app.tabs.lock().unwrap();
    let off = match tabs.get(&id) {
        Some(Tab::Term(t)) => how(app, id, &t.session) == "off",
        Some(Tab::Rdp(t)) => how(app, id, &t.session) == "off",
        Some(Tab::Vnc(t)) => how(app, id, &t.session) == "off",
        Some(Tab::Files(_) | Tab::Local(_)) | None => false,
    };
    if off {
        return Err(FILES_OFF.into());
    }
    let b = match tabs.get_mut(&id) {
        // Over SMB the panel signs in first (`smb_connect`), as an RDP tab's does.
        Some(Tab::Term(t)) if t.is_ssh() && how(app, id, &t.session) == "smb" => t.files.as_ref(),
        Some(Tab::Term(t)) if t.is_ssh() => {
            if t.files.as_ref().is_none_or(|b| b.failed()) || !t.alive() {
                t.files = Some(files::Browser::sftp(t.tx(), handle, id));
            }
            t.files.as_ref()
        }
        Some(Tab::Rdp(t)) => t.files.as_ref(),
        Some(Tab::Vnc(t)) => {
            if t.files.as_ref().is_none_or(|b| b.failed())
                && let Some((ep, jump)) = t.sftp.clone()
            {
                t.files = Some(files::Browser::sftp_alone(ep, jump, String::new(), app.prompter.clone(), handle, id));
            }
            t.files.as_ref()
        }
        Some(Tab::Files(t)) => {
            if t.files.as_ref().is_none_or(|b| b.failed())
                && let Ok(b) = files_server(app, handle, &t.session.kind, id)
            {
                t.files = Some(b);
            }
            t.files.as_ref()
        }
        Some(Tab::Term(_)) => return Err("Files need an SSH, RDP or VNC tab.".into()),
        Some(Tab::Local(_)) | None => return Err("no such tab".into()),
    };
    Ok(b.cloned())
}

/// Connects a tab's file panel to its host's shares over SMB: an RDP tab's as `user` or (None) as
/// the RDP login; an SSH tab's as `user`.
#[tauri::command]
fn smb_connect(app: State<App>, handle: AppHandle, id: u32, user: Option<String>, password: Secret) -> Res<()> {
    let mut tabs = app.tabs.lock().unwrap();
    if let Some(Tab::Term(t)) = tabs.get_mut(&id) {
        let Kind::Ssh(ssh) = &t.session.kind else { return Err("Files need an SSH, RDP or VNC tab.".into()) };
        if how(&app, id, &t.session) != "smb" {
            return Err(FILES_OFF.into());
        }
        let (host, user) = (ssh.target.host.clone(), user.ok_or("Enter the account to open the shared folders as.")?);
        // ponytail: straight to the host's port 445, not through the session's jump host.
        let smb = async move { files::Smb::connect(&host, &user, &password, None).await.map(|s| files::Fs::Smb(Box::new(s))) };
        t.files = Some(files::Browser::new(smb, handle, id));
        return Ok(());
    }
    let Some(Tab::Rdp(t)) = tabs.get_mut(&id) else { return Err("no such tab".into()) };
    if how(&app, id, &t.session) != "smb" {
        return Err(FILES_OFF.into());
    }
    let (user, password) = match user {
        Some(u) => (u, password),
        None => t.login().ok_or("Log in to the remote desktop first, or use another account.")?,
    };
    let host = t.host();
    let via = t.gateway.clone().map(|gw| (gw, app.prompter.clone()));
    let smb = async move { files::Smb::connect(&host, &user, &password, via).await.map(|s| files::Fs::Smb(Box::new(s))) };
    t.files = Some(files::Browser::new(smb, handle, id));
    Ok(())
}

/// The file panel open on a tab, or a Files tab's column, either one: the panel's own commands
/// reach both. (Assistants' tools go through `files_browser`.)
fn files_of(app: &App, id: u32) -> Option<files::Browser> {
    match app.tabs.lock().unwrap().get(&id)? {
        Tab::Term(t) => t.files.clone(),
        Tab::Rdp(t) => t.files.clone(),
        Tab::Vnc(t) => t.files.clone(),
        Tab::Files(t) => t.files.clone(),
        Tab::Local(b) => Some(b.clone()),
    }
}

#[tauri::command]
fn files(app: State<App>, id: u32, cmd: files::Cmd) -> Res<()> {
    let from = match &cmd {
        files::Cmd::Paste { from, .. } if *from != id => Some(files_of(&app, *from).ok_or("The tab these files are on is closed.")?),
        _ => None,
    };
    if let Some(b) = files_of(&app, id) {
        b.cmd(cmd, from);
    }
    Ok(())
}

/// Where files dropped or pasted on VNC tab `id`'s desktop go: the desktop folder of the login its file
/// panel uses, once that is signed in (a sign-in that failed is tried again).
#[tauri::command]
async fn files_desktop(app: State<'_, App>, handle: AppHandle, id: u32) -> Res<String> {
    files_browser(&app, handle, id)?.ok_or("no such tab")?.desktop().await
}

/// The names among `paths` that are taken in a panel's folder `to` (`files::Browser::clashes`).
#[tauri::command]
async fn files_clash(app: State<'_, App>, id: u32, to: String, paths: Vec<String>, local: bool) -> Res<Vec<String>> {
    let b = files_of(&app, id).ok_or("no such tab")?;
    b.clashes(&to, &paths, local).await
}

#[tauri::command]
fn tunnel_start(app: State<App>, name: String) -> Res<()> {
    let store = app.store.lock().unwrap();
    let Some(mut t) = store.tunnels.iter().find(|t| t.name == name).cloned() else {
        return Err(format!("no tunnel named {name}"));
    };
    let jump = store.endpoint_gateway(&t.ssh);
    store.resolve_endpoint(&mut t.ssh);
    drop(store);
    let status = Arc::new(Mutex::new(String::new()));
    let traffic = Arc::new(ssh::Traffic::default());
    let done = Arc::new(AtomicBool::new(false));
    let (st, tr, p, d) = (status.clone(), traffic.clone(), app.prompter.clone(), done.clone());
    let task = tauri::async_runtime::spawn(async move {
        let st2 = st.clone();
        let r = ssh::tunnel(t, jump, p, tr, move |s| *st2.lock().unwrap() = s).await;
        if let Err(e) = r {
            *st.lock().unwrap() = format!("error: {e:#}");
        }
        d.store(true, Relaxed);
    });
    if let Some(old) = app.tunnels.lock().unwrap().insert(name, flow::Running::new(task, status, traffic, done)) {
        old.task.abort();
    }
    Ok(())
}

#[tauri::command]
fn tunnel_stop(app: State<App>, name: String) {
    if let Some(r) = app.tunnels.lock().unwrap().remove(&name) {
        r.task.abort();
    }
}

#[tauri::command]
fn tunnel_stats(app: State<App>) -> HashMap<String, flow::Stats> {
    app.tunnels.lock().unwrap().iter_mut().map(|(n, r)| (n.clone(), r.stats())).collect()
}

/// The UI opened a tab for an automation `open` request (`id` 0: it opened elsewhere).
#[tauri::command]
fn automation_opened(app: State<App>, req: u32, id: u32) {
    if let Some(reply) = app.opens.lock().unwrap().remove(&req) {
        let _ = reply.send(id);
    }
}

/// Whether the automation server runs, and why not if it should.
#[tauri::command]
fn automation_status(app: State<App>) -> (bool, String) {
    (app.automation.lock().unwrap().is_some(), app.automation_error.lock().unwrap().clone())
}

#[tauri::command]
fn prompt_reply(app: State<App>, handle: AppHandle, id: u32, answer: Option<(String, bool)>) {
    if let Some(reply) = app.replies.lock().unwrap().remove(&id) {
        let _ = reply.send(answer);
    }
    // Every window asks; one answer does.
    let _ = handle.emit("prompt-gone", id);
}

#[derive(Serialize, Clone)]
struct PromptMsg {
    id: u32,
    title: String,
    text: String,
    input: Option<bool>,
    yes: Option<String>,
    no: Option<String>,
    remember: Option<String>,
}

/// Commands answer xtermium's own windows only (ui/main.ts `ownWindow`), never a website tab's view
/// in them: it sits in the main window, and would otherwise have the same rights.
fn own_windows(handler: impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static) -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    move |invoke| {
        let label = invoke.message.webview_ref().label();
        if wins::ours(label) {
            if !may_call(label, invoke.message.command()) {
                invoke.resolver.reject(seal::CLOSED);
                return true;
            }
            return handler(invoke);
        }
        invoke.resolver.reject("not one of xtermium's windows");
        true
    }
}

/// Whether window `label`'s page may call `command` now.
fn may_call(label: &str, command: &str) -> bool {
    WHILE_SEALED.contains(&command) || !seal::sealed() && !EMPTY_PAGES.lock().unwrap().contains(label)
}

/// What a page may call while xtermium is sealed: what runs in the open tabs, the windows themselves, the lock,
/// quitting and updating. Everything else needs the data, or is the person's to do, and is refused in one place;
/// a new command is too, until it's put here.
#[rustfmt::skip]
const WHILE_SEALED: &[&str] = &[
    "boot", "lock_info", "lock_now", "lock_menu", "lock_unlock", "lock_challenge", "lock_activity", "unlock", "start_over", "seal_ready",
    "window_new", "window_ready", "windows_state", "windows_focused", "window_menu", "tabs_give", "tab_attach", "detach_tab", "tray_tasks", "profiles",
    "save_tabs", "set_dark", "set_broadcast", "fonts", "default_settings", "custom_css", "background_get", "about", "sound_listen", "sound_trouble",
    "notify", "update_check", "update_download", "update_install", "unsaved_go", "unsaved_keep", "automation_opened", "automation_status", "prompt_reply", "agent_questions",
    "open_term", "close_tab", "term_key", "term_text", "term_mouse", "term_resize", "term_visible", "term_scroll", "term_find", "term_log", "tab_info", "tab_shot",
    "rdp_input", "rdp_drop", "rdp_drawn", "rdp_shared", "desktop_keys", "clipboard_files",
    "web_attach", "web_shortcuts", "web_place", "web_go", "web_close", "web_type", "web_marks",
    "files_open", "files_how", "files", "files_clash", "files_desktop", "files_working", "files_local", "files_tab_close",
    "containers_tab_close", "containers_list", "tunnel_stop", "tunnel_stats", "ports_state", "ports_hold", "ports_all",
    "text_open", "text_strings", "text_tab", "text_tab_set", "text_tab_unsaved", "text_tab_close", "text_save", "text_stamp",
    "preview_markdown", "preview_drawing", "preview_drawn", "preview_unfinished",
    "send_list", "send_running", "coop_state", "coop_traffic", "coop_active", "coop_refresh", "coop_share", "coop_end", "coop_leave", "coop_cursor", "coop_click",
    "coop_selection", "coop_open_remote", "coop_close_remote", "coop_remote_key", "coop_remote_text", "coop_remote_doc", "coop_remote_mouse", "coop_remote_input",
    "coop_remote_select", "coop_remote_paste", "coop_control", "coop_decline_control", "coop_ask_control", "reach_status",
];

fn main() {
    // `xtermium <command>` drives the running app from scripts instead of starting another.
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Which profile, so which data folder: before anything reads it.
    let (args, note) = match profiles::select(&args) {
        Ok(p) => p,
        Err(e) => {
            cli::refuse(&e, &args);
            std::process::exit(2);
        }
    };
    if let Some(code) = cli::run(&args) {
        std::process::exit(code);
    }
    #[cfg(target_os = "linux")]
    support::quiet_the_tray();
    // "Open in xtermium" on a folder in File Explorer (explorer.rs).
    let here = explorer::here(&args);
    // One xtermium per data folder: a second start shows the running one's window instead (with
    // the folder's shell).
    let Some(_instance) = instance::claim(here.as_deref()) else { return };
    // Over SSH, say, or in a container. The window's library asks the same a moment later, and panics.
    #[cfg(target_os = "linux")]
    if gtk::init().is_err() {
        cli::refuse("xtermium can't open its window: there is no display here.", &args);
        std::process::exit(1);
    }
    profiles::used();
    // Started from a console or script that ignores Ctrl+C (background jobs, some launchers),
    // xtermium would pass that on to every shell it starts, and Ctrl+C would stop nothing in
    // them. Windows lets a process clear it for itself and its children.
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
        }
        unsafe { SetConsoleCtrlHandler(None, 0) };
    }
    // kitty/OSC 1337 images may be spilled to disk by wezterm-term.
    if let Some(temp) = config::temp()
        && let Ok(dir) = wezterm_blob_leases::simple_tempdir::SimpleTempDir::new_in(temp)
    {
        let _ = wezterm_blob_leases::register_storage(Arc::new(dir));
    }
    // HTTPS (icons by URL) uses rustls with ring, the crypto russh is built on. rustls 0.23.4x
    // deprecates it for lacking post-quantum key exchange; the owner keeps app TLS on ring
    // (2026-12-04), so the warning is silenced here and at the other providers.
    #[allow(deprecated)] // ring on purpose (no post-quantum kex there); see main.rs.
    let _ = rustls::crypto::ring::default_provider().install_default();
    // One tokio runtime for Tauri and for our connections.
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    tauri::async_runtime::set(rt.handle().clone());

    let (prompter, prompts) = Prompter::new();
    let key = config::init_key();
    if matches!(key, config::KeyState::Sealed) {
        seal::start();
        lock::start_sealed();
    }
    let app = App {
        store: Mutex::new(Store::default()),
        rest: Mutex::new(Store::default()),
        unread: Default::default(),
        unread_settings: Default::default(),
        notice: Mutex::new(note),
        locked: Mutex::new(match key {
            config::KeyState::Ready | config::KeyState::Sealed => None,
            config::KeyState::Locked { recoverable } => Some(recoverable),
        }),
        settings: Mutex::new(Settings::default()),
        dark: AtomicBool::new(true),
        tabs: Mutex::new(HashMap::new()),
        next_id: AtomicU32::new(1),
        texts: Mutex::new(HashMap::new()),
        files_how: Mutex::new(HashMap::new()),
        places: Default::default(),
        broadcast: Mutex::default(),
        open_tabs: Mutex::default(),
        tunnels: Mutex::new(HashMap::new()),
        prompter,
        replies: Default::default(),
        opens: Default::default(),
        automation: Default::default(),
        automation_error: Default::default(),
        here: Mutex::new(here),
    };
    if app.locked.lock().unwrap().is_none() && !seal::sealed() {
        app.load();
    }
    let replies = app.replies.clone();

    let mut builder = tauri::Builder::default();
    if cfg!(target_os = "macos") {
        builder = builder.menu(menu_bar);
    }
    builder
        // No raw device events (xtermium uses none). On Windows, tao's raw-input registration
        // keeps Windows from calling our low-level keyboard hook while our window is in front,
        // and that hook is what hands Win+…, Alt+Tab and Ctrl+Esc to a remote desktop
        // (rdp.rs `grab`; tauri-apps/wry#1761).
        .device_event_filter(tauri::DeviceEventFilter::Always)
        // Without its link script, which it puts in every webview: in a website tab that swallows a
        // click on a link for a new window, then calls a command those views may not.
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .manage(app)
        .on_page_load(wins::page_loads)
        .setup(move |a| {
            // The main window (tauri.conf.json), made here so its browser data is in the data
            // folder too: Tauri's default is the OS's local app data.
            own_bar(tauri::WebviewWindowBuilder::from_config(a.handle(), &a.config().app.windows[0])?).data_directory(config::webview_dir()).build()?;
            #[cfg(windows)]
            if let Some(h) = a.get_webview_window("main").and_then(|w| w.hwnd().ok()) {
                fido::WINDOW.store(h.0 as isize, Relaxed);
            }
            if let Some(w) = a.get_webview_window("main") {
                wins::watch(&w);
            }
            apply_automation(&a.state::<App>(), a.handle());
            support::setup(a.handle());
            std::thread::spawn(config::sweep_temp);
            instance::listen(a.handle().clone());
            coop::reach_keeper(a.handle().clone());
            send::keeper(a.handle().clone());
            tray::setup(a)?;
            profiles::show_title(a.handle());
            // The lock comes on by itself when Settings › Security says so. A thread of its own:
            // asking the system whether it's locked can wait (D-Bus).
            let handle = a.handle().clone();
            std::thread::spawn(move || {
                let mut watch = lock::Watch::default();
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(10));
                    if lock::idle_check(&mut watch) {
                        after_lock(&handle);
                    } else if unsealed() {
                        seal_now(&handle);
                    }
                }
            });
            #[cfg(windows)]
            {
                let handle = a.handle().clone();
                lock::before_sleep(move || {
                    if lock::sleeping() {
                        after_lock(&handle);
                    }
                    // Windows waits for this, and sleeps with what is in memory then.
                    for _ in 0..90 {
                        if !unsealed() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                });
            }
            // Background tasks' questions become `prompt` events; the UI answers with prompt_reply.
            let handle = a.handle().clone();
            std::thread::spawn(move || {
                for (id, req) in (1..).zip(prompts) {
                    replies.lock().unwrap().insert(id, req.reply);
                    let _ = handle.emit("prompt", PromptMsg { id, title: req.title, text: req.text, input: req.input, yes: req.extra.yes, no: req.extra.no, remember: req.extra.remember });
                    // Nobody waits for the answer any more (its tab closed, its tunnel stopped):
                    // the question leaves the screen.
                    let (replies, handle) = (replies.clone(), handle.clone());
                    tauri::async_runtime::spawn(async move {
                        loop {
                            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                            let mut r = replies.lock().unwrap();
                            match r.get(&id) {
                                None => return, // answered
                                Some(reply) if reply.is_closed() => {
                                    r.remove(&id);
                                    drop(r);
                                    let _ = handle.emit("prompt-gone", id);
                                    return;
                                }
                                Some(_) => {}
                            }
                        }
                    });
                }
            });
            Ok(())
        })
        .invoke_handler(own_windows(tauri::generate_handler![
            boot,
            profiles::profiles,
            profiles::profile_create,
            profiles::profile_folder,
            profiles::profile_edit,
            profiles::profile_find,
            profiles::profile_delete,
            profiles::profile_start,
            profiles::profile_open,
            wins::window_new,
            wins::window_ready,
            wins::windows_state,
            wins::windows_focused,
            wins::tabs_give,
            agent_guard::agent_questions,
            agent_guard::agent_grants_remove,
            agent_guard::agent_answer,
            agent_log::agent_log,
            agent_log::agent_log_clear,
            explorer_menu,
            set_explorer_menu,
            save_store,
            workspace,
            automation_new_token,
            saved_logins,
            secret_copy,
            set_login,
            detach_tab,
            tab_attach,
            sync_now,
            sync_delete,
            account_device_start,
            account_device_poll,
            account_info,
            account_portal,
            account_sign_out,
            logs_folder,
            open_logs,
            complete_path,
            pick_path,
            pick_save,
            pick_files,
            text_open,
            text_strings,
            text_tab,
            text_tab_set,
            text_tab_unsaved,
            unsaved_go,
            unsaved_keep,
            text_tab_close,
            text_save,
            text_stamp,
            agent_mcp_servers,
            agent_skills,
            agent_unseen,
            agent_history,
            agent_history_rename,
            agent_history_delete,
            handoffs,
            handoff_edit,
            handoff_review,
            handoff_delete,
            save_settings,
            default_settings,
            save_tabs,
            regex_error,
            set_dark,
            fonts,
            serial_ports,
            import_sources,
            import_file,
            import_path,
            export_sessions,
            backup_save,
            tray::tray_tasks,
            backup_restore,
            restore_points,
            restore_point_take,
            restore_point_delete,
            restore_point_restore,
            move_to_workspace,
            unlock,
            start_over,
            set_recovery,
            ssh_keys,
            lock_info,
            lock_now,
            lock_menu,
            lock_unlock,
            lock_challenge,
            lock_set,
            lock_activity,
            seal_ready,
            ssh_key_create,
            ssh_key_delete,
            known_keys,
            host_ca_add,
            forget_key,
            fetch_icon,
            fetch_favicon,
            automation_network_info,
            fetch_background,
            background_get,
            background_set,
            sound::sound_listen,
            sound::sound_trouble,
            support::about,
            support::notify,
            support::update_check,
            updater::update_download,
            updater::update_install,
            support::troubleshoot_bundle,
            support::custom_css,
            support::pick_background,
            fetch_text,
            web::web_open,
            web::web_attach,
            web::web_shortcuts,
            web::web_place,
            web::web_go,
            web::web_close,
            web::web_type,
            web::web_marks,
            open_url,
            preview_markdown,
            preview_drawing,
            preview_drawn,
            preview_unfinished,
            preview_open_link,
            preview_open_page,
            window_menu,
            open_notices,
            open_in_code,
            open_term,
            open_rdp,
            close_tab,
            save_output,
            shots_folder,
            term_log,
            tab_shot,
            unseal_file,
            term_find,
            tab_info,
            term_key,
            term_text,
            term_mouse,
            term_resize,
            term_visible,
            term_scroll,
            set_broadcast,
            rdp_input,
            rdp_drop,
            rdp_drawn,
            rdp_shared,
            rdp::desktop_keys,
            rdp::clipboard_files,
            automation_opened,
            automation_status,
            files_open,
            files_how,
            files_use,
            sftp_connect,
            smb_connect,
            files,
            files_clash,
            files_desktop,
            files_tab,
            files_tab_close,
            containers_tab,
            containers_tab_close,
            containers_list,
            containers_do, containers_pick, containers_choices, containers_namespaces, containers_check,
            files_working,
            files_local,
            tunnel_start,
            tunnel_stop,
            tunnel_stats,
            ports_state,
            port_open,
            port_close,
            ports_reopen,
            ports_hold,
            ports_all,
            prompt_reply,
            send::send_list,
            send::send_start,
            send::send_passcode,
            send::send_approve,
            send::send_join,
            send::send_check,
            send::send_accept,
            send::send_pause,
            send::send_cancel,
            send::send_reveal,
            send::send_running,
            coop::coop_create,
            coop_log::coop_log,
            coop_log::coop_log_export,
            coop_log::coop_log_delete,
            coop::coop_refresh,
            coop::coop_passcode,
            coop::coop_approve,
            coop::coop_view_only,
            coop::reach_devices,
            coop::reach_open,
            coop::reach_pair,
            coop::reach_pair_start,
            coop::reach_pair_stop,
            coop::reach_unpair,
            coop::reach_forget,
            coop::reach_status,
            coop::reach_was_reset,
            coop::reach_reset_seen,
            coop::coop_decline,
            coop::coop_kick,
            coop::coop_rename,
            coop::coop_traffic,
            coop::coop_end,
            coop::coop_active,
            coop::coop_leave,
            coop::coop_share,
            coop::coop_cursor,
            coop::coop_click,
            coop::coop_join,
            coop::coop_state,
            coop::coop_open_remote,
            coop::coop_close_remote,
            coop::coop_remote_key,
            coop::coop_remote_text,
            coop::coop_remote_doc,
            coop::coop_remote_mouse,
            coop::coop_remote_input,
            coop::coop_remote_select,
            coop::coop_selection,
            coop::coop_remote_paste,
            coop::coop_control,
            coop::coop_decline_control,
            coop::coop_ask_control,
        ]))
        .build(tauri::generate_context!())
        .expect("starting xtermium")
        .run(|h, e| {
            // The Dock icon was clicked, or xtermium opened again, with every window hidden (Keep running):
            // macOS starts no second process that would ask for one (instance.rs).
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { has_visible_windows: false, .. } = e {
                wins::show(h);
            }
            if let tauri::RunEvent::Exit = e {
                preview::drawing_quit();
                coop::quitting();
                send::quitting();
                agent_log::flush();
                // Closing tabs tells every backend to shut down (remote shells, RDP);
                // give those background threads a moment before the process goes away.
                let tabs = std::mem::take(&mut *h.state::<App>().tabs.lock().unwrap());
                if !tabs.is_empty() {
                    // Transfers stop as a Stop stops them: their half files are cleaned up within this moment.
                    tabs.values().for_each(end_files);
                    drop(tabs);
                    std::thread::sleep(std::time::Duration::from_millis(600));
                }
            }
        });
    drop(rt);
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn icon_types_from_content() {
        let t = super::icon_type;
        assert_eq!(t(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(t(b"GIF89a"), Some("image/gif"));
        assert_eq!(t(b"RIFF\0\0\0\0WEBPVP8"), Some("image/webp"));
        assert_eq!(t(b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>"), Some("image/svg+xml"));
        assert_eq!(t(b"<html>not an image</html>"), None);
    }

    /// A sync doesn't write over a login, a setting or a passphrase changed while it was on the network.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_change_made_during_a_sync_is_kept() {
        use super::*;
        let handle = app();
        let app = handle.state::<App>();
        let pick = sync::Pick { logins: true, ..Default::default() };
        let now = || sync::Device {
            key: config::key().unwrap(),
            store: app.all(),
            known: config::Known::with(|k| k.clone()).unwrap(),
            recovery: config::recovery_text(),
            state: Default::default(),
            changed: None,
            pick,
            extras: sync::Extras::local(&Settings::default(), pick),
        };
        let mut before = now();
        let mut dev = before.clone();
        dev.extras.logins = Some("the cloud's".into());
        assert!(land(&app, &before, &mut dev, false).unwrap());
        // The logins here are no longer what was sent.
        before.extras.logins = Some("as sent".into());
        assert!(!land(&app, &before, &mut dev, false).unwrap());
        // Nor is the passphrase: the file isn't what the sync started from.
        let (mut before, mut dev) = (now(), now());
        before.recovery = Some("as read".into());
        dev.recovery = Some("the cloud's".into());
        assert!(!land(&app, &before, &mut dev, false).unwrap());
    }

    /// The commands a page may call while xtermium is sealed are commands there are, and none of those that read
    /// or change what is out of reach.
    #[test]
    fn what_the_page_may_do_while_sealed() {
        let text = include_str!("main.rs");
        let all = text.split("tauri::generate_handler![").nth(1).unwrap().split("]))").next().unwrap();
        let all: Vec<&str> = all.split(',').map(|c| c.trim().rsplit("::").next().unwrap()).collect();
        for c in super::WHILE_SEALED {
            assert!(all.contains(c), "{c}");
        }
        for c in [
            "save_store",
            "save_settings",
            "workspace",
            "saved_logins",
            "secret_copy",
            "sync_now",
            "backup_save",
            "export_sessions",
            "open_rdp",
            "web_open",
            "tunnel_start",
            "known_keys",
            "handoffs",
            "agent_log",
            "coop_log",
            "lock_set",
            "set_recovery",
            "unseal_file",
            "restore_points",
            "send_start",
            "coop_create",
            "reach_open",
            "files_tab",
            "containers_tab",
        ] {
            assert!(all.contains(&c) && !super::WHILE_SEALED.contains(&c), "{c}");
        }
    }

    /// A page that started while xtermium was sealed has nothing to save until it has booted again.
    #[test]
    fn an_empty_page_saves_nothing() {
        use super::*;
        EMPTY_PAGES.lock().unwrap().insert("win-9".into());
        for c in ["save_store", "save_settings", "workspace"] {
            assert!(!may_call("win-9", c) && may_call("main", c), "{c}");
        }
        assert!(may_call("win-9", "boot") && may_call("win-9", "lock_unlock"));
        EMPTY_PAGES.lock().unwrap().remove("win-9");
    }

    /// Sealed, nothing that is stored can be read, used or written, whoever tries, and no file changes. Open
    /// again, all of it is back, and so is what came meanwhile.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn sealing_takes_everything_and_gives_it_back() {
        use super::*;
        use crate::automation::{call, tools};
        use crate::agent_guard::{Caller, sealed_too};
        use config::AgentRule;
        if !seal::tests::alone("tests::sealing_takes_everything_and_gives_it_back") {
            return;
        }
        let (password, passphrase) = ("correct horse", "battery staple, twelve");
        let handle = app();
        let app = handle.state::<App>();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let port = rt.block_on(crate::ssh::tests::echo_server(russh::Preferred::DEFAULT));

        // A store with a login, a session of another workspace, settings with secrets, and the rest.
        let server = |name: &str, rule| {
            let target = config::Endpoint {
                host: "127.0.0.1".into(),
                port,
                credential: "files-test".into(),
                ..Default::default()
            };
            Session {
                id: format!("id-{name}"),
                agent_rule: rule,
                ..Session::new(name, "", Kind::Ssh(config::Ssh { target, ..Default::default() }))
            }
        };
        let mut store = app.all();
        store.sessions = vec![server("db1", AgentRule::Default)];
        store.snippets = vec![config::Snippet { name: "s".into(), text: "ls".into(), run: true }];
        let data = Store { sessions: vec![server("db2", AgentRule::Default)], ..Default::default() };
        store.workspaces.push(config::Workspace { name: "Prod".into(), data });
        app.set_all(store);
        app.save_store().unwrap();
        let open_in = [("a".repeat(32), vec!["Prod/Customer".to_string()])].into();
        let mut settings = Settings {
            open_in,
            ssh_password: "default-pw".into(),
            sync_token: "sync-token".into(),
            automation: false,
            agent_rule: AgentRule::Allow,
            agent_log: true,
            ..Default::default()
        };
        settings.ensure_token();
        settings.save().unwrap();
        *app.settings.lock().unwrap() = settings.clone();
        apply_defaults(&settings);
        config::remember("root@db1:22", "remembered").unwrap();
        config::Known::with(|k| k.rdp.insert("host:3389".into(), "aa".into())).unwrap();
        handoff::add("codex", "a note", "text", "C:/project", "").unwrap();
        config::Tabs { tabs: vec![server("before", AgentRule::Default)], ..Default::default() }.save().unwrap();
        config::set_recovery(passphrase, "").unwrap();
        lock::start();
        lock::set(lock::Change::Password { secret: password.into() }, 0).unwrap();
        assert!(seal::on() && lock::agents_go_on(), "what a first password sets up");

        // Tabs that go on: one of each rule.
        let open = |rule| open_files_tab(&handle, port, "/", &config::dir().to_string_lossy(), rule).0;
        let (free, asks, reads) = (open(AgentRule::Allow), open(AgentRule::Ask), open(AgentRule::Read));
        let caller = Caller { who: "codex".into(), hung_up: tokio::sync::watch::channel(false).1 };
        let tool = |name: &str, args: serde_json::Value| rt.block_on(call(&handle, &caller, name, &args));
        use serde_json::json;
        tool("files", json!({ "tab": free, "path": "/" })).unwrap();
        tool("file_write", json!({ "tab": free, "remote": "/before.txt", "text": "one" })).unwrap();

        // An edit whose save failed is written before it leaves memory.
        app.store.lock().unwrap().snippets.push(config::Snippet { name: "late".into(), text: "ls".into(), run: true });
        let (store, rest) = (app.store.lock().unwrap().clone(), app.rest.lock().unwrap().clone());
        let held = store.credentials[0].password.clone();
        let text = |s: &Store| toml::to_string(s).unwrap();
        let (store_text, rest_text) = (text(&store), text(&rest));
        assert!(lock::lock());
        seal_now(&handle);
        assert!(seal::sealed());
        let before = seal::tests::files();
        for held in [&app.store, &app.rest] {
            assert_eq!(text(&held.lock().unwrap()), text(&Store::default()), "no host, user or name is left");
        }
        assert!(app.settings.lock().unwrap().open_in.is_empty(), "nor a folder's");

        // No secret opens, wherever it is held; but the token the server knows its callers by.
        let mine = app.settings.lock().unwrap().clone();
        for s in [&held, &store.credentials[0].password, &mine.ssh_password, &mine.sync_token] {
            assert_eq!(s.open().map(|p| p.to_string()), Err(seal::Closed));
            assert!(!s.is_empty() && *s == s.clone());
        }
        assert_eq!(mine.automation_token.open().unwrap(), settings.automation_token.open().unwrap());
        let meanwhile = Secret::from("typed meanwhile");
        assert_eq!(meanwhile.open().unwrap().as_str(), "typed meanwhile");
        assert!(toml::to_string(&store).is_err(), "nor is one written as nothing");

        // Nobody saves, nobody reads, and nobody takes what isn't there for none.
        let refused = |what: &str, r: Result<(), String>| {
            assert!(r.as_ref().is_err_and(|e| e.contains(seal::CLOSED)), "{what}: {r:?}")
        };
        let any = |r: anyhow::Result<()>| r.map_err(fail);
        refused("store", app.save_store());
        refused("a store", any(Store::default().save()));
        refused("settings", any(Settings::default().save()));
        refused("tabs", write_tabs(&app));
        refused("a workspace", workspace_op(&app, WorkspaceOp::Add { name: "New".into() }).map(drop));
        refused("a login", any(config::remember("x", "y")));
        refused("saved logins", any(config::logins(|_| ())));
        refused("a server's key", any(config::Known::with(|k| drop(k.ssh.insert("a:22".into(), "b".into())))));
        refused("plain FTP", any(config::plain_allow("a:21")));
        refused("a note", handoff::add("codex", "t", "x", "C:/p", "").map(drop));
        refused("a title", any(agent_history::rename("a", "b")));
        refused("a restore point", app.snapshot("manual"));
        refused("another data key", any(config::rekey([9; 32].into(), None)));
        refused("the recovery passphrase", any(config::set_recovery("something else long", passphrase)));
        refused("the lock", any(lock::set(lock::Change::Agents { on: false }, 0)));
        refused("where sync stands", any(sync::State::default().save()));
        refused("a sync", rt.block_on(sync_now(handle.clone(), None, None)).map(drop));
        refused(
            "an SSH session",
            rt.block_on(async {
                let target =
                    config::Endpoint { host: "127.0.0.1".into(), port, user: "tester".into(), ..Default::default() };
                any(ssh::connect(&target, None, &ssh::Options::of(None), &app.prompter, None).await.map(drop))
            }),
        );
        assert_eq!(config::login("root@db1:22"), Err(seal::Closed), "not that there is none");
        config::forget("root@db1:22");
        config::remove("sessions");
        assert!(config::start_over().is_err(), "what runs in the tabs stays behind the lock");
        assert!(lock::lock() && lock::is_locked());

        // Assistants go on with the tabs, each by the rule it had, and with nothing else.
        for t in tools().as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            if !sealed_too(name, &json!({})) {
                refused(name, tool(name, json!({})).map(drop));
            }
        }
        assert!(tool("sessions", json!({})).unwrap_err().contains("use the tabs that are open"));
        for (name, args) in [
            ("open", json!({ "session": "db1" })),
            ("open", json!({ "address": "root@db1" })),
            ("open", json!({ "url": "https://a.example" })),
            ("run", json!({ "session": "db1", "command": "ls" })),
            ("run", json!({ "sessions": ["db1"], "command": "ls" })),
            ("reconnect", json!({ "tab": free })),
        ] {
            refused(name, tool(name, args).map(drop));
        }
        assert!(
            sealed_too("open", &json!({ "shell": "" })) && sealed_too("run", &json!({ "tab": 1, "command": "ls" }))
        );
        assert_eq!(tool("tabs", json!({})).unwrap()["tabs"].as_array().unwrap().len(), 3);
        tool("file_write", json!({ "tab": free, "remote": "/while.txt", "text": "two" })).unwrap();
        for tab in [asks, reads] {
            tool("files", json!({ "tab": tab, "path": "/" })).unwrap();
        }
        let no = |tab| tool("file_write", json!({ "tab": tab, "remote": "/x.txt", "text": "x" })).unwrap_err();
        assert!(no(asks).contains("nobody can give it") && no(reads).contains("read only"));

        // A ring's log, and the tabs as a window has them now.
        coop_log::add("ring", coop_log::Row::new(coop_log::Event::Started));
        let tabs = config::Tabs { tabs: vec![server("now", AgentRule::Default)], ..Default::default() };
        app.open_tabs
            .lock()
            .unwrap()
            .insert("main".into(), shield::Shielded::lasting(toml::to_string(&tabs).unwrap().as_bytes()));
        agent_log::flush();
        coop_log::flush();
        assert!(seal::tests::files() == before, "no file changed");

        // Opened with a wrong password, a PIN's kind of proof, then the right one.
        let wrong = seal::With::Password("wrong horse".to_string().into());
        assert_eq!(open_sealed(&handle, &wrong).unwrap_err().to_string(), "Wrong password.");
        assert!(seal::sealed() && config::key().is_err() && held.open().is_err());
        assert!(before.iter().all(|(n, b)| seal::tests::files()[n] == *b));
        let all_back = || {
            assert!(!seal::sealed() && !lock::is_locked() && lock::confirmed());
            assert_eq!(
                (text(&app.store.lock().unwrap()), text(&app.rest.lock().unwrap())),
                (store_text.clone(), rest_text.clone())
            );
            assert_eq!(held.open().unwrap().as_str(), "pw");
            assert_eq!(mine.ssh_password.open().unwrap().as_str(), "default-pw");
            assert!(*app.settings.lock().unwrap() == settings);
            assert_eq!(config::login("root@db1:22"), Ok(Some("remembered".into())));
            assert!(config::Known::with(|k| k.rdp.contains_key("host:3389")).unwrap());
            assert_eq!(handoff::all().unwrap().len(), 1);
        };
        open_sealed(&handle, &seal::With::Password(password.to_string().into())).unwrap();
        all_back();
        assert_eq!(config::Tabs::load().tabs[0].name, "now");
        let log = config::read("agent-log").unwrap();
        for what in ["/before.txt", "/while.txt", "root@db1"] {
            assert!(log.contains(what), "{what} in {log}");
        }
        assert!(config::read("coop-log").unwrap().contains("\"ring\""));
        app.save_store().unwrap();

        // Sealing that can't be done (seal.key is away) takes nothing, and says why; the next try may do it, and
        // until then a PIN opens nothing.
        let file = config::dir().join(seal::FILES[0]);
        let key_file = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        lock::set(lock::Change::Pin { secret: "1234".into() }, 0).unwrap();
        assert!(lock::lock());
        seal_now(&handle);
        assert!(!seal::sealed() && unsealed() && seal::trouble().contains("seal.key"));
        assert!(lock::unlock(lock::Proof::Pin { secret: "1234".into() }, 0).is_err());
        assert_eq!(text(&app.store.lock().unwrap()), store_text);
        std::fs::write(&file, key_file).unwrap();
        seal_now(&handle);
        assert!(seal::sealed() && !unsealed() && seal::trouble().is_empty());
        open_sealed(&handle, &seal::With::Password(password.to_string().into())).unwrap();
        all_back();

        // Settings that another program held as they were read stay as they are in the file, whatever comes next.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let file = config::dir().join("settings.xtm");
            let before = std::fs::read(&file).unwrap();
            assert!(lock::lock());
            seal_now(&handle);
            {
                let _held = std::fs::File::options().read(true).share_mode(0).open(&file).unwrap();
                open_sealed(&handle, &seal::With::Password(password.to_string().into())).unwrap();
            }
            assert!(app.notice.lock().unwrap().contains("Your settings couldn't be read"));
            let theirs = Settings { font_size: 20.0, ..Default::default() };
            assert!(app.keep_settings(&theirs).is_err());
            assert!(lock::lock());
            seal_now(&handle);
            assert!(seal::sealed() && std::fs::read(&file).unwrap() == before);
            open_sealed(&handle, &seal::With::Password(password.to_string().into())).unwrap();
            all_back();
        }

        // The lock changes only between two changes of the data, a sync's new data key among them.
        {
            let held = SWITCHING.lock().unwrap();
            let change = std::thread::spawn(|| change_lock(lock::Change::Agents { on: true }, 0));
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!change.is_finished());
            drop(held);
            change.join().unwrap().unwrap();
        }

        // And once more, with the passphrase.
        assert!(lock::lock());
        seal_now(&handle);
        assert!(seal::sealed());
        open_sealed(&handle, &seal::With::Passphrase(passphrase.to_string().into())).unwrap();
        all_back();

        // Unlocked before it came to it, it isn't sealed.
        assert!(lock::lock());
        lock::unlock(lock::Proof::Password { secret: password.into() }, 0).unwrap();
        seal_now(&handle);
        assert!(!seal::sealed());

        // The next start: nothing is read until the password, and then everything is.
        app.open_tabs.lock().unwrap().clear();
        *app.store.lock().unwrap() = Store::default();
        *app.rest.lock().unwrap() = Store::default();
        *app.settings.lock().unwrap() = Settings::default();
        config::drop_caches();
        assert!(matches!(config::init_key(), config::KeyState::Sealed));
        seal::start();
        lock::start_sealed();
        assert!(seal::at_start() && lock::is_locked() && app.writable().is_ok());
        refused("the empty store of a start", app.save_store());
        open_sealed(&handle, &seal::With::Password(password.to_string().into())).unwrap();
        assert_eq!((text(&app.store.lock().unwrap()), text(&app.rest.lock().unwrap())), (store_text, rest_text));
        assert_eq!(config::Tabs::load().tabs[0].name, "now");
        assert!(held.open().is_err() || held.open().unwrap().is_empty(), "what the last run held opens no more");
    }

    /// A backup brings everything back but the device's sign-in; an import of sessions reads it.
    #[test]
    fn backups_round_trip() {
        use super::*;
        let mut store = Store::default();
        store.sessions.push(Session::new("db1", "Prod", Kind::Shell { program: Default::default(), dir: Default::default() }));
        store.credentials.push(config::Credential { id: "c1".into(), password: "s3cret".into(), ..Default::default() });
        let mut settings = Settings { font_size: 17.0, sync_token: "tok".into(), automation_token: "auto".into(), ..Default::default() };
        settings.shortcuts.insert("palette".into(), "F1".into());
        let mut known = config::Known::default();
        known.ssh.insert("db1:22".into(), "ssh-ed25519 AAAA".into());
        let text = backup(&store, &settings, &known).unwrap();
        assert!(!text.contains("\"tok\"") && !text.contains("\"auto\""), "{text}");
        let (s, set, k) = unbackup(&text).unwrap();
        assert_eq!((s.sessions[0].name.as_str(), s.credentials[0].password.clone()), ("db1", "s3cret".into()));
        let set = set.unwrap();
        assert_eq!((set.font_size, set.shortcuts["palette"].as_str()), (17.0, "F1"));
        assert_eq!(k.unwrap().ssh["db1:22"], "ssh-ed25519 AAAA");
        let sessions_only: Store = toml::from_str(&text).unwrap();
        assert_eq!(sessions_only.sessions.len(), 1);
        assert!(unbackup(&toml::to_string(&store).unwrap()).unwrap().1.is_none());

        // A restore point taken with no saved logins says so, where a restore reads it.
        for logins in ["login = []\n", "[[login]]\nhost = \"db1\"\n"] {
            let point = with_logins(&text, logins).unwrap();
            assert!(toml::from_str::<toml::Table>(&point).unwrap().contains_key("login"), "{point}");
            assert!(unbackup(&point).is_ok());
        }
    }

    /// A save with a session that can't be read is refused, not stored without it.
    #[test]
    fn a_save_never_drops_a_session() {
        use super::*;
        let mut store = Store::default();
        let jump = Some(config::Endpoint::default());
        store.sessions.push(Session::new("db", "", Kind::Ssh(config::Ssh { jump, ..Default::default() })));
        let mut sent = serde_json::to_value(&store).unwrap();
        assert_eq!(sent_store(sent.clone()).unwrap().sessions.len(), 1);
        sent["session"][0]["kind"]["jump"]["port"] = serde_json::Value::Null;
        assert!(sent_store(sent).is_err_and(|e| e.contains("\"db\"")));
    }

    /// A clone's name says what it's of, counts up when taken, and fits 24 characters.
    #[test]
    fn clone_names() {
        let taken = |n: &str| ["Lab (clone)", "Lab (clone 2)"].contains(&n);
        assert_eq!(super::clone_name("Work", taken), "Work (clone)");
        assert_eq!(super::clone_name("Lab", taken), "Lab (clone 3)");
        let long = super::clone_name("A very long workspace name", taken);
        assert_eq!((long.as_str(), long.chars().count()), ("A very long work (clone)", 24));
    }

    /// A page's icon links: relative ones resolved, biggest first, mask icons skipped.
    #[test]
    fn finds_favicons() {
        let base = reqwest::Url::parse("https://pve.lan:8006/ui/").unwrap();
        let page = r#"<head><link rel="stylesheet" href="a.css">
            <link rel="shortcut icon" href="/pve2/images/favicon.ico">
            <LINK REL=icon sizes="32x32 64x64" href='icon64.png?v=1&amp;x=2' data-base-href="/no">
            <link rel="icon" type="image/svg+xml" href="/logo.svg" data-base-href="/logo">
            <link rel="mask-icon" href="/mask.svg">
            <link href="//cdn.example/touch.png" rel="apple-touch-icon"></head>"#;
        let got: Vec<String> = super::favicon_links(page, &base).into_iter().map(String::from).collect();
        assert_eq!(
            got,
            [
                "https://pve.lan:8006/logo.svg",
                "https://cdn.example/touch.png",
                "https://pve.lan:8006/ui/icon64.png?v=1&x=2",
                "https://pve.lan:8006/pve2/images/favicon.ico"
            ]
        );
    }

    /// What the file panels last published, by tab (the `files` events the UI gets).
    static SHOWN: std::sync::Mutex<Option<super::HashMap<u32, serde_json::Value>>> = std::sync::Mutex::new(None);

    /// xtermium's backend without a window, for tests that need the running app: an `App` whose
    /// prompter trusts a host and logs in with "pw" (ssh.rs's echo server), and a shared login
    /// `files-test` for it. One for all tests, as a process has one app. Windows and Linux only:
    /// macOS runs an app on the main thread alone, which the test harness keeps for itself.
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn app() -> super::AppHandle {
        use super::*;
        static HANDLE: OnceLock<AppHandle> = OnceLock::new();
        HANDLE
            .get_or_init(|| {
                crate::ssh::tests::test_home();
                let store = Store {
                    credentials: vec![config::Credential { id: "files-test".into(), user: "tester".into(), password: "pw".into(), ..Default::default() }],
                    ..Default::default()
                };
                let app = App {
                    store: Mutex::new(store),
                    rest: Mutex::new(Store::default()),
                    unread: Default::default(),
                    unread_settings: Default::default(),
                    notice: Default::default(),
                    locked: Mutex::new(None),
                    settings: Mutex::new(Settings::default()),
                    dark: AtomicBool::new(true),
                    tabs: Mutex::new(HashMap::new()),
                    next_id: AtomicU32::new(1),
                    texts: Default::default(),
                    files_how: Default::default(),
                    places: Default::default(),
                    broadcast: Default::default(),
                    open_tabs: Default::default(),
                    tunnels: Default::default(),
                    prompter: crate::ssh::tests::yes_prompter(),
                    replies: Default::default(),
                    opens: Default::default(),
                    automation: Default::default(),
                    automation_error: Default::default(),
                    here: Default::default(),
                };
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let a = tauri::Builder::default().any_thread().manage(app).build(tauri::generate_context!()).unwrap();
                    tauri::Listener::listen(a.handle(), "files", |e| {
                        let v: serde_json::Value = serde_json::from_str(e.payload()).unwrap();
                        let tab = v["tab"].as_u64().unwrap() as u32;
                        SHOWN.lock().unwrap().get_or_insert_default().insert(tab, v);
                    });
                    tx.send(a.handle().clone()).unwrap();
                    // The app lives as long as the tests do.
                    loop {
                        std::thread::park();
                    }
                });
                rx.recv().unwrap()
            })
            .clone()
    }

    /// What tab `tab`'s panel shows once `ok` holds of it, within 10 seconds.
    pub(crate) async fn shown(tab: u32, ok: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        let mut last = None;
        for _ in 0..200 {
            last = SHOWN.lock().unwrap().get_or_insert_default().get(&tab).cloned();
            if last.as_ref().is_some_and(&ok) {
                return last.unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("tab {tab} shows {last:?}");
    }

    /// Waits up to 10 seconds for `ok`.
    pub(crate) async fn until(what: &str, ok: impl Fn() -> bool) {
        for _ in 0..200 {
            if ok() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("{what}");
    }

    /// The names a panel's listing shows.
    pub(crate) fn names(shown: &serde_json::Value) -> Vec<String> {
        shown["entries"].as_array().into_iter().flatten().filter_map(|e| e["name"].as_str().map(String::from)).collect()
    }

    /// A Files tab on the echo server at `port`, as the shared login `files-test`, its server's column
    /// in `start` and this computer's in `local`; `rule`: the session's rule for assistants.
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn open_files_tab(handle: &super::AppHandle, port: u16, start: &str, local: &str, rule: crate::config::AgentRule) -> (u32, u32) {
        use super::*;
        let target = config::Endpoint { host: "127.0.0.1".into(), port, credential: "files-test".into(), ..Default::default() };
        let kind = Kind::Files {
            how: config::FilesHow::Sftp,
            target,
            jump: None,
            endpoint: String::new(),
            region: String::new(),
            bucket: String::new(),
            path_style: false,
            tls: Default::default(),
            start: start.into(),
            local: local.to_string().into(),
        };
        let session = Session { agent_rule: rule, ..Session::new("files on the echo server", "", kind) };
        let ids = super::files_tab(handle.state(), handle.clone(), session).unwrap();
        (ids.id, ids.local)
    }

    /// On an S3 tab, every way of writing onto a name that is a file and a folder at once (the tools,
    /// the page's commands) is refused with the plain message, and nothing is written.
    #[cfg(any(windows, target_os = "linux"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn an_s3_tab_never_writes_to_a_name_that_is_a_file_and_a_folder() {
        use super::*;
        use files::{Clash, Cmd};
        let handle = app();
        let state = || handle.state::<App>();
        let (store, serving) = crate::s3::stub::mem();
        let (url, _) = crate::s3::stub::serve(serving).await;
        for (k, v) in [("b/site", "file"), ("b/site/x", "1"), ("b/one", "o"), ("b/dir/k", "k")] {
            store.lock().unwrap().insert(k.into(), v.as_bytes().to_vec());
        }
        let dir = config::dir().join("s3-tab-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("site"), "from here").unwrap();
        let from = dir.join("site").to_string_lossy().into_owned();
        let target = config::Endpoint { user: "AKIAFAKEFAKEFAKE".into(), password: Some("fake-secret-key".into()), ..Default::default() };
        let kind = Kind::Files { how: config::FilesHow::S3, target, jump: None, endpoint: url, region: String::new(), bucket: "b".into(), path_style: true, tls: Default::default(), start: String::new(), local: dir.to_string_lossy().to_string().into() };
        let ids = super::files_tab(state(), handle.clone(), Session::new("s3 test", "", kind)).unwrap();
        shown(ids.id, |s| s["connected"] == true).await;
        let b = files_of(&state(), ids.id).unwrap();
        let both = |e: String| e.contains("both called site") && e.contains("nothing was done");
        // The tools: upload, file_write (and the editor's save), file_manage, and what the page asks first.
        assert!(both(b.put(&dir.join("site"), "/site").await.unwrap_err()));
        assert!(both(b.set_text("/site", "text").await.unwrap_err()));
        assert!(both(b.manage("move", "/one", "/site").await.unwrap_err()));
        assert!(b.manage("folder", "/site", "").await.unwrap_err().contains("file"));
        assert!(both(b.clashes("/", std::slice::from_ref(&from), true).await.unwrap_err()));
        // A file where only a folder is, and a folder where only a file is.
        assert!(b.put(&dir.join("site"), "/dir").await.unwrap_err().contains("folder"));
        assert!(b.manage("folder", "/one", "").await.unwrap_err().contains("file"));
        // The page's commands: upload, paste (F5, drag), with Replace and with Keep both.
        for clash in [Clash::Replace, Clash::Keep] {
            files(state(), ids.id, Cmd::Upload { paths: vec![from.clone()], to: "/".into(), clash }).unwrap();
            files(state(), ids.id, Cmd::Paste { from: ids.local, paths: vec![from.clone()], to: "/".into(), cut: false, clash }).unwrap();
        }
        files(state(), ids.id, Cmd::Rename { from: "/one".into(), to: "/site".into() }).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let all: Vec<String> = store.lock().unwrap().keys().cloned().collect();
        assert_eq!(all, ["b/dir/k", "b/one", "b/site", "b/site/x"], "nothing was written");
        assert_eq!(store.lock().unwrap()["b/site"], b"file");
        files_tab_close(state(), handle.clone(), ids.id);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Closing a File transfer tab ends what it was doing, as a Stop does: the download that runs is
    /// cleaned up, what waited in the queue never starts, a connection being opened is given up and
    /// the question it waited on is taken away. Nothing is left running with nothing to watch it.
    #[cfg(any(windows, target_os = "linux"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn closing_a_files_tab_ends_its_jobs_its_opening_and_its_question() {
        use super::*;
        use crate::ftp::tests::{stub, Opts};
        use files::Cmd;
        let handle = app();
        let state = || handle.state::<App>();
        // A slow download (about three seconds), with a delete behind it.
        let size = 8 << 20;
        let lines = vec![format!("-rw-r--r-- 1 u g {size} Jan  5 12:01 a.bin"), "-rw-r--r-- 1 u g 1 Jan  5 12:01 b.txt".to_string()];
        let s = stub(Opts { list_lines: lines, retr_len: size, retr_pause: std::time::Duration::from_millis(25), ..Default::default() }).await;
        config::plain_allow(&format!("127.0.0.1:{}", s.port)).unwrap();
        let dir = config::dir().join("files-tab-close-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = config::Endpoint { host: "127.0.0.1".into(), port: s.port, credential: "files-test".into(), ..Default::default() };
        let kind = Kind::Files { how: config::FilesHow::Ftp, target, jump: None, endpoint: String::new(), region: String::new(), bucket: String::new(), path_style: false, tls: config::FtpTls::None, start: String::new(), local: dir.to_string_lossy().to_string().into() };
        let ids = super::files_tab(state(), handle.clone(), Session::new("ftp close test", "", kind)).unwrap();
        shown(ids.id, |s| s["connected"] == true).await;
        files(state(), ids.id, Cmd::Download { paths: vec!["/a.bin".into()], to: Some(dir.to_string_lossy().into_owned()) }).unwrap();
        let busy = || std::fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".part"));
        until("the download started", busy).await;
        // (Queued once the first has its turn: two tasks started together may take theirs in either order.)
        files(state(), ids.id, Cmd::Delete { paths: vec!["/b.txt".into()] }).unwrap();
        files_tab_close(state(), handle.clone(), ids.id);
        // Longer than it needs to end, and than the rest of the download would have taken.
        tokio::time::sleep(std::time::Duration::from_millis(4500)).await;
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(left.is_empty(), "the download went on, or left half a file: {left:?}");
        assert_eq!(s.said("DELE"), 0, "the delete behind it started");
        assert_eq!(s.said("RETR"), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Nothing on this computer's column is downloaded: a file there is where it is, and "opening" or
    /// "downloading" it would only copy it into Downloads (or another folder here).
    #[cfg(any(windows, target_os = "linux"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn this_computers_column_downloads_nothing() {
        use super::*;
        use files::Cmd;
        let handle = app();
        let port = crate::ssh::tests::echo_server(russh::Preferred::DEFAULT).await;
        let dir = config::dir().join("files-tab-local-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let name = format!("xt-local-open-{}.txt", std::process::id());
        std::fs::write(dir.join(&name), "here").unwrap();
        let at = dir.to_string_lossy().into_owned();
        let (id, local) = open_files_tab(&handle, port, "/", &at, config::AgentRule::Default);
        let state = || handle.state::<App>();
        shown(local, |s| s["cwd"] == at.as_str()).await;
        let file = dir.join(&name).to_string_lossy().into_owned();
        files(state(), local, Cmd::Open { path: file.clone() }).unwrap();
        files(state(), local, Cmd::Download { paths: vec![file], to: Some(dir.join("sub").to_string_lossy().into_owned()) }).unwrap();
        let said = shown(local, |s| s["error"].as_str().is_some_and(|e| e.contains("on this computer already"))).await;
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        let downloads = directories::UserDirs::new().and_then(|d| d.download_dir().map(|p| p.join(&name)));
        if let Some(copy) = downloads.as_ref().filter(|p| p.exists()) {
            let _ = std::fs::remove_file(copy);
            panic!("the file was copied into Downloads");
        }
        assert!(std::fs::read_dir(dir.join("sub")).unwrap().next().is_none(), "a copy came into the folder: {said}");
        files_tab_close(state(), handle.clone(), id);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A column still connecting asks its question (a password, a certificate) and waits; closed, it
    /// gives up, and nothing waits for the answer any more, which is how the page lets it go.
    #[cfg(any(windows, target_os = "linux"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn closing_a_column_that_is_still_connecting_takes_its_question_away() {
        let handle = app();
        let (prompt, asked) = crate::prompt::Prompter::new();
        let b = crate::files::Browser::new(
            async move {
                let _ = prompt.ask("Password", "Password for x:".into(), true).await;
                Ok(crate::files::Fs::Local)
            },
            handle,
            4_000_000,
        );
        let question = tokio::task::spawn_blocking(move || asked.recv_timeout(std::time::Duration::from_secs(10)).unwrap()).await.unwrap();
        assert!(!question.reply.is_closed(), "somebody waits for the answer");
        b.close();
        until("nobody waits for the answer any more", || question.reply.is_closed()).await;
    }

    /// A Files tab over SFTP: each column opens in its folder, a paste between them uploads or
    /// downloads (and between them never moves), a download goes to the folder it's told, and
    /// closing the tab closes both.
    #[cfg(any(windows, target_os = "linux"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_files_tab_has_two_columns() {
        use super::*;
        use files::{Clash, Cmd};
        let handle = app();
        let port = crate::ssh::tests::echo_server(russh::Preferred::DEFAULT).await;
        let dir = config::dir().join("files-tab-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("up.txt"), "up").unwrap();
        let at = dir.to_string_lossy().into_owned();
        let (id, local) = open_files_tab(&handle, port, "/", &at, config::AgentRule::Default);
        let state = || handle.state::<App>();
        shown(id, |s| s["connected"] == true && s["cwd"] == "/").await;
        assert_eq!(names(&shown(local, |s| s["cwd"] == at.as_str()).await), ["sub", "up.txt"]);
        // Up: from this computer's column into the server's.
        let up = dir.join("up.txt").to_string_lossy().into_owned();
        files(state(), id, Cmd::Paste { from: local, paths: vec![up], to: "/".into(), cut: false, clash: Clash::Keep }).unwrap();
        shown(id, |s| names(s) == ["up.txt"]).await;
        // Down into the left column's folder, beside the one there; a cut copies, and the original stays.
        files(state(), local, Cmd::Paste { from: id, paths: vec!["/up.txt".into()], to: at.clone(), cut: true, clash: Clash::Keep }).unwrap();
        until("downloaded beside", || std::fs::read_to_string(dir.join("up (1).txt")).is_ok_and(|t| t == "up")).await;
        let there = files_of(&state(), id).unwrap().listed("/", 10).await.unwrap();
        assert_eq!(there["entries"][0]["name"], "up.txt", "the server keeps it: {there}");
        // A download told where goes there, not to Downloads.
        let sub = dir.join("sub").to_string_lossy().into_owned();
        files(state(), id, Cmd::Download { paths: vec!["/up.txt".into()], to: Some(sub) }).unwrap();
        until("downloaded into sub", || std::fs::read_to_string(dir.join("sub").join("up.txt")).is_ok_and(|t| t == "up")).await;
        // Closed, both columns are gone.
        files_tab_close(state(), handle.clone(), id);
        assert!(files_of(&state(), id).is_none() && files_of(&state(), local).is_none());
        assert!(!state().tabs.lock().unwrap().contains_key(&local));
        // An FTP or S3 address that doesn't parse is said, and nothing opens.
        let files = |how, endpoint: &str| Kind::Files { how, target: Default::default(), jump: None, endpoint: endpoint.into(), region: String::new(), bucket: String::new(), path_style: false, tls: Default::default(), start: String::new(), local: Default::default() };
        let said = super::files_tab(state(), handle.clone(), Session::new("no host", "", files(config::FilesHow::Ftp, ""))).err().unwrap();
        assert!(said.contains("name or address"), "{said}");
        let said = super::files_tab(state(), handle.clone(), Session::new("bad", "", files(config::FilesHow::S3, "https://host/path"))).err().unwrap();
        assert!(said.contains("only its name and port"), "{said}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
