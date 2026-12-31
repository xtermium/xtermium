//! xtermium's windows. The first is `main`; "New window" makes `win-2`, `win-3`…, each with its own
//! tabs and panes over the same sessions, settings and lock (one process, one data folder). A tab
//! moved to a window of its own is a third kind, `tab-<id>` (main.rs `detach_tab`).
//!
//! The backend owns every tab, so one can be shown by any window: its output goes to another channel
//! (`tab_attach`), a website's view moves to the other window (web.rs `rehome`). Closing a window
//! hands its tabs to another one, so nothing that runs in it ends; closing the last one quits, or
//! hides `main` while Keep running is on. `main` is never destroyed before the end, only hidden:
//! the tray, the sound and a window's start count on it.
//!
//! An event sent with `emit` reaches every window, and so does one sent with `emit_to` when the page
//! listens with plain `listen`. What one window alone must do is sent with `emit_to` and heard with
//! state.svelte.ts `mine`.

use crate::{App, Res, config, tray};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow, Window, WindowEvent};

struct Known {
    /// The windows with tabs in the order they were used, the last first.
    used: Vec<String>,
    /// A window handing its tabs over as it closes, since when: one at a time, or two closed together
    /// would hand them to each other. The ones asked to close meanwhile wait in `next`.
    leaving: Option<(String, Instant)>,
    next: BTreeSet<String>,
    /// The one that does what must be done once (Terminal Co-op's tabs and notes, the update note):
    /// `main`, until it hands its tabs over.
    lead: String,
    /// Windows whose page is up and listening.
    ready: BTreeSet<String>,
    /// The tabs each window has, by id, for automation's list.
    tabs: BTreeMap<String, Vec<u32>>,
}

static KNOWN: Mutex<Known> = Mutex::new(Known { used: Vec::new(), leaving: None, next: BTreeSet::new(), lead: String::new(), ready: BTreeSet::new(), tabs: BTreeMap::new() });

/// A window with tabs and panes.
pub fn has_tabs(label: &str) -> bool {
    label == "main" || label.starts_with("win-")
}

/// Any window of xtermium's own, not a website's view in one (ui/lib/actions.ts `ownWindow`).
pub fn ours(label: &str) -> bool {
    has_tabs(label) || label.starts_with("tab-")
}

/// The windows with tabs, hidden ones too. Not `webview_windows`, nor `get_webview_window`: Tauri leaves
/// a window out of those once it has a website's view beside its own page.
fn all(h: &AppHandle) -> Vec<Window> {
    h.windows().into_values().filter(|w| has_tabs(w.label())).collect()
}

/// Those a person can see (a minimized one counts), by label.
fn shown(h: &AppHandle) -> Vec<String> {
    let mut l: Vec<String> = all(h).iter().filter(|w| w.is_visible().unwrap_or(false)).map(|w| w.label().to_string()).collect();
    l.sort();
    l
}

/// Those that can take a tab: on show, their page listening, and not closing. All on show when none is
/// (the first window, still starting).
fn able(h: &AppHandle) -> Vec<String> {
    let shown = shown(h);
    let k = KNOWN.lock().unwrap();
    let able: Vec<String> = shown.iter().filter(|l| k.ready.contains(*l) && !k.leaving(l)).cloned().collect();
    if able.is_empty() { shown } else { able }
}

/// Which of `windows` comes to the front: the one used last, else the leading one, else any; `main`
/// when there is none.
fn pick(windows: &[String], used: &[String], lead: &str) -> String {
    let there = |l: &&str| windows.iter().any(|w| w == l);
    used.iter().map(String::as_str).chain([lead]).find(there).or(windows.first().map(String::as_str)).unwrap_or("main").to_string()
}

/// A window whose page stopped answering doesn't keep the others from closing longer than this.
const LEAVING: Duration = Duration::from_secs(10);

impl Known {
    fn leaving(&self, label: &str) -> bool {
        self.leaving.as_ref().is_some_and(|(l, at)| l == label && at.elapsed() < LEAVING)
    }
}

pub fn lead() -> String {
    Some(KNOWN.lock().unwrap().lead.clone()).filter(|l| !l.is_empty()).unwrap_or("main".into())
}

/// The window new tabs, questions and notes go to.
pub fn front(h: &AppHandle) -> String {
    let used = KNOWN.lock().unwrap().used.clone();
    pick(&able(h), &used, &lead())
}

/// Brings the window used last back and gives it the keyboard; its label.
pub fn show(h: &AppHandle) -> String {
    let label = front(h);
    raise(h, &label);
    label
}

pub fn raise(h: &AppHandle, label: &str) {
    if let Some(w) = h.get_window(label) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
    told(h);
}

/// Tells the other windows with tabs: what `from` changed is theirs too ("" for all of them).
pub fn tell_others(h: &AppHandle, from: &str, event: &str, payload: impl crate::shown::ForPage + Serialize + Clone) {
    for w in all(h).iter().filter(|w| w.label() != from) {
        let _ = h.emit_to(w.label(), event, payload.clone());
    }
}

/// What a page knows of the windows: whether it leads, and how many show.
#[derive(Serialize, Clone)]
pub struct Windows {
    lead: String,
    shown: usize,
}

#[tauri::command]
pub fn windows_state(handle: AppHandle) -> Windows {
    Windows { lead: lead(), shown: shown(&handle).len() }
}

fn told(h: &AppHandle) {
    let _ = h.emit("windows", windows_state(h.clone()));
}

/// The page is up: its listeners are in place.
#[tauri::command]
pub fn window_ready(window: tauri::Window) {
    KNOWN.lock().unwrap().ready.insert(window.label().into());
    told(window.app_handle());
}

/// Whether any of xtermium's windows has the keyboard.
#[tauri::command]
pub fn windows_focused(handle: AppHandle) -> bool {
    handle.windows().values().any(|w| ours(w.label()) && w.is_focused().unwrap_or(false))
}

/// A window's page starts, for the first time or again (its web process crashed and was reloaded):
/// the page before it is gone without a word, so what ran in its tabs ends here, or it would run on
/// unseen while the new page opens the same sessions once more. A tab in a window of its own stays.
pub fn page_loads(w: &tauri::Webview, p: &tauri::webview::PageLoadPayload) {
    let label = w.label().to_string();
    if p.event() != tauri::webview::PageLoadEvent::Started || !has_tabs(&label) {
        return;
    }
    let left = {
        let mut k = KNOWN.lock().unwrap();
        k.ready.remove(&label);
        k.tabs.remove(&label).unwrap_or_default()
    };
    let h = w.app_handle().clone();
    h.state::<App>().texts.lock().unwrap().retain(|_, t| t.window != label);
    if left.is_empty() {
        return;
    }
    // Not from inside the webview's own event: closing a website's view there can hang.
    tauri::async_runtime::spawn(async move {
        for id in left.into_iter().filter(|&id| h.get_window(&crate::detached_label(id)).is_none()) {
            match h.get_window(&label) {
                Some(w) if crate::web::console(id).is_some() => crate::web::web_close(w, id).await,
                _ => crate::close_tab(h.state(), h.clone(), id),
            }
        }
    });
}

/// The tabs window `label` has now, by id.
pub fn holds(label: &str, ids: Vec<u32>) {
    KNOWN.lock().unwrap().tabs.insert(label.into(), ids);
}

/// The tabs the windows have (`only`: that one's), by label and id, as each window reported them (`holds`).
pub fn tabs_in(only: Option<&str>) -> Vec<(String, Vec<u32>)> {
    KNOWN.lock().unwrap().tabs.iter().filter(|(l, _)| only.is_none_or(|o| o == l.as_str())).map(|(l, ids)| (l.clone(), ids.clone())).collect()
}

/// The window a tab is in; None with only one window, where it goes without saying.
pub fn holder(h: &AppHandle, id: u32) -> Option<String> {
    if shown(h).len() < 2 {
        return None;
    }
    KNOWN.lock().unwrap().tabs.iter().find(|(_, ids)| ids.contains(&id)).map(|(l, _)| l.clone())
}

/// The window a caller named (`tabs` shows the names), or "new" for a new one.
pub async fn named(h: &AppHandle, want: &str) -> Res<String> {
    match want {
        "" => Ok(front(h)),
        "new" => open(h).await,
        l if shown(h).iter().any(|s| s == l) => Ok(l.into()),
        l => Err(format!("no window {l}: there is {}, or \"new\" for a new one", shown(h).join(", "))),
    }
}

/// Opens a window, and waits for its page to listen. With `main` hidden (its tabs went to another
/// window), it's the one that comes back: it's empty.
pub async fn open(h: &AppHandle) -> Res<String> {
    // One at a time: two would take the same free number.
    static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _opening = OPENING.lock().await;
    let from = h.get_window(&front(h)).filter(|w| w.is_visible().unwrap_or(false));
    if !shown(h).iter().any(|l| l == "main") {
        raise(h, "main");
        return Ok("main".into());
    }
    let label = (2..).map(|n| format!("win-{n}")).find(|l| h.get_window(l).is_none()).expect("a free number");
    KNOWN.lock().unwrap().ready.remove(&label);
    let mut conf = h.config().app.windows[0].clone();
    conf.label = label.clone();
    conf.title = crate::profiles::title();
    let mut b = crate::own_bar(tauri::WebviewWindowBuilder::from_config(h, &conf).map_err(|e| e.to_string())?).data_directory(config::webview_dir());
    // As big as the one it was asked from, a step down and across, so both can be seen.
    if let Some(w) = from
        && let (Ok(s), Ok(p), Ok(scale)) = (w.inner_size(), w.outer_position(), w.scale_factor())
        && !w.is_maximized().unwrap_or(false)
        && !w.is_minimized().unwrap_or(false)
    {
        let (s, p) = (s.to_logical::<f64>(scale), p.to_logical::<f64>(scale));
        b = b.inner_size(s.width, s.height).position(p.x + 34.0, p.y + 34.0);
    }
    let w = b.build().map_err(|e| e.to_string())?;
    tray::window_icon(&w.as_ref().window(), h);
    watch(&w);
    listens(&label).await?;
    Ok(label)
}

/// Waits for a window's page to be up: what is sent to it before is lost.
async fn listens(label: &str) -> Res<()> {
    for _ in 0..400 {
        if KNOWN.lock().unwrap().ready.contains(label) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("the window didn't start".into())
}

/// Async: making a window from a synchronous command deadlocks on Windows.
#[tauri::command]
pub async fn window_new(handle: AppHandle) -> Res<()> {
    open(&handle).await.map(drop)
}

/// Follows a window with tabs: the one used last, and what closing it does.
pub fn watch(w: &WebviewWindow) {
    let (h, label) = (w.app_handle().clone(), w.label().to_string());
    #[cfg(windows)]
    let own = w.clone();
    w.on_window_event(move |e| match e {
        WindowEvent::Focused(true) => {
            {
                let mut k = KNOWN.lock().unwrap();
                k.used.retain(|l| *l != label);
                k.used.insert(0, label.clone());
            }
            // Windows' security key dialog opens over it.
            #[cfg(windows)]
            if let Ok(x) = own.hwnd() {
                crate::fido::WINDOW.store(x.0 as isize, std::sync::atomic::Ordering::Relaxed);
            }
        }
        WindowEvent::CloseRequested { api, .. } => {
            let keep = h.state::<App>().settings.lock().unwrap().keep_running && tray::has_place();
            // (Asked before the lock below is taken: it looks at the windows' tabs.)
            let working = crate::working_in(&h, Some(&label)).is_some();
            let sending = crate::sending_unasked();
            // Those whose page is up first; one still loading can take the tabs too (`take` waits for it).
            let ready: Vec<String> = able(&h).into_iter().filter(|l| *l != label).collect();
            let mut windows = if ready.is_empty() { shown(&h) } else { ready };
            windows.retain(|l| *l != label);
            windows.push(label.clone());
            let does = {
                let mut k = KNOWN.lock().unwrap();
                match &k.leaving {
                    // Asked again, or while another hands its tabs over: that one first.
                    Some((l, at)) if at.elapsed() < LEAVING => {
                        if *l != label {
                            k.next.insert(label.clone());
                        }
                        return api.prevent_close();
                    }
                    _ => {}
                }
                let does = closing(&label, &windows, &k.used, &k.lead, keep, k.ready.contains(&label));
                // Its editor tabs with unsaved changes wouldn't outlive this (a hidden window keeps
                // them), nor would its transfers if this quits xtermium (they go on in whatever window
                // takes its tabs): the window asks first, and closes again once that is answered.
                if matches!(does, Closing::HandOver(_) | Closing::Quit) && (crate::unsaved_in(&h, Some(&label)).is_some() || ((working || sending) && matches!(does, Closing::Quit))) {
                    drop(k);
                    api.prevent_close();
                    // (A send runs in no tab: the page asks about it only as a quit.)
                    let _ = h.emit_to(&label, "unsaved-close", json!({ "exit": sending && matches!(does, Closing::Quit) }));
                    return;
                }
                if matches!(does, Closing::HandOver(_)) {
                    k.leaving = Some((label.clone(), Instant::now()));
                }
                does
            };
            match does {
                Closing::HandOver(to) => {
                    api.prevent_close();
                    let _ = h.emit_to(&label, "give-tabs", json!({ "to": to }));
                }
                Closing::Hide => {
                    api.prevent_close();
                    if let Some(w) = h.get_window(&label) {
                        let _ = w.hide();
                    }
                    told(&h);
                }
                Closing::Go => {}
                Closing::Quit => h.exit(0),
            }
        }
        // `main` gone for good (the system ends the session): the others don't keep xtermium running.
        WindowEvent::Destroyed if label == "main" => h.exit(0),
        WindowEvent::Destroyed => {
            let mut k = KNOWN.lock().unwrap();
            k.used.retain(|l| *l != label);
            k.ready.remove(&label);
            k.tabs.remove(&label);
            drop(k);
            // Its editor tabs went with its page, which never got to say so.
            h.state::<crate::App>().texts.lock().unwrap().retain(|_, t| t.window != label);
        }
        _ => {}
    });
}

#[derive(Debug, PartialEq)]
enum Closing {
    /// Its tabs go to that window, then it goes (`tabs_give`).
    HandOver(String),
    Hide,
    /// It just closes: nothing is in it yet.
    Go,
    Quit,
}

/// What closing window `label` does, with `windows` to take its tabs (itself among them). `ready`:
/// its page is up.
fn closing(label: &str, windows: &[String], used: &[String], lead: &str, keep_running: bool, ready: bool) -> Closing {
    let others: Vec<String> = windows.iter().filter(|l| *l != label).cloned().collect();
    match (others.is_empty(), keep_running) {
        (false, _) if !ready && label != "main" => Closing::Go,
        (false, _) => Closing::HandOver(pick(&others, used, lead)),
        (true, true) if label == "main" => Closing::Hide,
        // `main` is hidden: it keeps them running behind the tray.
        (true, true) => Closing::HandOver("main".into()),
        (true, false) => Closing::Quit,
    }
}

/// Window `to` takes tabs the calling one let go of (App.svelte `give`): `tabs` is theirs to read,
/// `web` the website tabs among them, whose views move along. `to` "": the other window used last.
/// `close`: that was all of them, and the calling window goes.
#[tauri::command]
pub async fn tabs_give(handle: AppHandle, window: tauri::Window, to: String, tabs: Value, web: Vec<u32>, close: bool) -> Res<()> {
    let given = take(&handle, &window, to, tabs, web, close).await;
    if close {
        // Gone, or staying after all: the next one that was asked to close can.
        let next = {
            let mut k = KNOWN.lock().unwrap();
            k.leaving = None;
            std::mem::take(&mut k.next)
        };
        for w in next.iter().filter_map(|l| handle.get_window(l)) {
            let _ = w.close();
        }
    }
    given
}

async fn take(handle: &AppHandle, window: &Window, to: String, tabs: Value, web: Vec<u32>, close: bool) -> Res<()> {
    let from = window.label().to_string();
    let others: Vec<String> = able(handle).into_iter().filter(|l| *l != from).collect();
    let used = KNOWN.lock().unwrap().used.clone();
    let to = if to.is_empty() { pick(&others, &used, &lead()) } else { to };
    let target = handle.get_window(&to).filter(|_| to != from).ok_or("That window is gone.")?;
    listens(&to).await?;
    for id in web {
        crate::web::rehome(handle, id, &target)?;
    }
    handle.emit_to(&to, "take-tabs", tabs).map_err(|e| e.to_string())?;
    if !close {
        raise(handle, &to);
        return Ok(());
    }
    {
        let mut k = KNOWN.lock().unwrap();
        if k.lead == from || (k.lead.is_empty() && from == "main") {
            k.lead = to;
        }
        k.tabs.remove(&from);
    }
    forget(&handle.state::<App>(), &from);
    if from == "main" {
        let _ = window.hide();
    } else {
        KNOWN.lock().unwrap().ready.remove(&from);
        let _ = window.destroy();
    }
    told(handle);
    Ok(())
}

/// What the app kept for a window that went: its broadcast, its part of the tabs to reopen and of
/// the tray's list.
fn forget(app: &State<App>, label: &str) {
    app.broadcast.lock().unwrap().remove(label);
    app.open_tabs.lock().unwrap().remove(label);
    tray::forget(label);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    /// Closing a window never ends what runs in it while another is there to take it.
    #[test]
    fn closing_a_window_hands_its_tabs_over() {
        let to = |s: &str| Closing::HandOver(s.into());
        let close = |label, windows: &[&str], used: &[&str], lead, keep| closing(label, &l(windows), &l(used), lead, keep, true);
        assert_eq!(close("win-2", &["main", "win-2"], &["win-2"], "main", false), to("main"));
        assert_eq!(close("main", &["main", "win-2", "win-3"], &["main", "win-3", "win-2"], "main", true), to("win-3"), "the other one used last");
        assert_eq!(close("win-3", &["main", "win-2", "win-3"], &["win-3"], "win-2", false), to("win-2"), "else the leading one");
        assert_eq!(close("main", &["main", "win-2"], &["main"], "main", false), to("win-2"), "else any there is");
        // The last one: hidden, or behind the tray, or the end.
        assert_eq!(close("main", &["main"], &["main"], "main", true), Closing::Hide);
        assert_eq!(close("win-2", &["win-2"], &["win-2"], "win-2", true), to("main"));
        assert_eq!(close("win-2", &["win-2"], &["win-2"], "win-2", false), Closing::Quit);
        assert_eq!(close("main", &["main"], &[], "", false), Closing::Quit);
        // Still loading: there is nothing in it, and nobody to ask for it.
        assert_eq!(closing("win-2", &l(&["main", "win-2"]), &[], "main", false, false), Closing::Go);
    }

    #[test]
    fn website_views_are_not_windows_of_ours() {
        assert!(["main", "win-2", "tab-7"].iter().all(|w| ours(w)));
        assert!(!ours("web7") && !ours("") && !has_tabs("tab-7"));
    }
}
