//! The tray icon (Settings > General > Keep running): with it on, closing the window hides it and
//! the sessions go on running. Its menu opens the window, lists the open tabs (background ones
//! marked) to bring one up, and exits, which closes every session first (main.rs `RunEvent::Exit`).

use crate::App;
use serde::Deserialize;
use tauri::image::Image;
use tauri::menu::{IconMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager, Wry};

const ID: &str = "main";

/// An open tab as the UI sends it: its key there, name, whether it runs in the background, and
/// its session's icon as a PNG `data:` address.
#[derive(Deserialize, Clone)]
pub struct Task {
    key: u32,
    /// The tab's id, 0 while it starts.
    id: u32,
    name: String,
    /// The name you gave the tab, if you renamed it.
    #[serde(default)]
    label: Option<String>,
    background: bool,
    icon: String,
}

/// The menu's words, in the interface's language.
#[derive(Deserialize, Clone)]
pub struct Labels {
    open: String,
    window: String,
    tasks: String,
    none: String,
    background: String,
    lock: String,
    exit: String,
}

impl Default for Labels {
    fn default() -> Self {
        let s = |t: &str| t.to_string();
        Self {
            open: s("Open"),
            window: s("New window"),
            tasks: s("Tasks"),
            none: s("No tasks"),
            background: s("background"),
            lock: s("Lock"),
            exit: s("Exit"),
        }
    }
}

/// Menus take `&` as a mnemonic mark: a name's own stays a character.
fn plain(s: &str) -> String {
    s.replace('&', "&&")
}

fn png(data_url: &str) -> Option<Image<'static>> {
    use base64::Engine;
    let b64 = data_url.strip_prefix("data:image/png;base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(Image::new_owned(img.into_raw(), w, h))
}

/// Each window's open tabs (wins.rs).
static TASKS: Mutex<BTreeMap<String, Vec<Task>>> = Mutex::new(BTreeMap::new());

/// The menu's words as last sent; None before that.
static LABELS: Mutex<Option<Labels>> = Mutex::new(None);

/// Whether the icon shows. The menu is built only while it does: making it costs, on every change of
/// a tab, and nobody can open the menu of an icon that isn't there.
static SHOWN: AtomicBool = AtomicBool::new(false);

/// A window went: so did its part of the list.
/// ponytail: the menu shows the rest from the next change on, which the tabs it handed over make.
pub fn forget(label: &str) {
    TASKS.lock().unwrap().remove(label);
}

fn menu(h: &AppHandle, tasks: &BTreeMap<String, Vec<Task>>, l: &Labels) -> tauri::Result<Menu<Wry>> {
    let list = Submenu::with_id(h, "tasks", plain(&l.tasks), true)?;
    if tasks.values().all(Vec::is_empty) {
        list.append(&MenuItem::with_id(h, "none", plain(&l.none), false, None::<&str>)?)?;
    }
    for (window, t) in tasks.iter().flat_map(|(w, l)| l.iter().map(move |t| (w, t))) {
        let name = if t.background { format!("{} ({})", t.name, l.background) } else { t.name.clone() };
        list.append(&IconMenuItem::with_id(h, format!("task:{window}:{}", t.key), plain(&name), true, png(&t.icon), None::<&str>)?)?;
    }
    let open = MenuItem::with_id(h, "open", plain(&l.open), true, None::<&str>)?;
    let window = MenuItem::with_id(h, "window", plain(&l.window), true, None::<&str>)?;
    let lock = MenuItem::with_id(h, "lock", plain(&l.lock), true, None::<&str>)?;
    let exit = MenuItem::with_id(h, "exit", plain(&l.exit), true, None::<&str>)?;
    Menu::with_items(h, &[&open, &window, &list, &PredefinedMenuItem::separator(h)?, &lock, &exit])
}

/// The mark has no tile behind it, so each OS theme needs its own: white diamonds vanish on a
/// light taskbar and charcoal ones on a dark taskbar.
const MARK_LIGHT: &[u8] = include_bytes!("../icons/mark-light.png");
const MARK_DARK: &[u8] = include_bytes!("../icons/mark-dark.png");

/// How big a window's icon is made, in pixels; Windows scales it down for the taskbar and title bar.
const WINDOW_ICON: u32 = 64;

/// The tray's slot before display scaling, in pixels.
const TRAY_ICON: f64 = 16.0;

/// A PNG made `size` pixels square.
fn sized(png: &[u8], size: u32) -> Option<Image<'static>> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.to_rgba8();
    let img = image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3);
    Some(Image::new_owned(img.into_raw(), size, size))
}

/// The mark for a light or dark OS theme, `size` pixels square.
fn mark(light: bool, size: u32) -> Option<Image<'static>> {
    sized(if light { MARK_LIGHT } else { MARK_DARK }, size)
}

/// A picture chosen as the app's icon (`Settings::app_icon`), `size` pixels square; None for "".
fn picture(data_url: &str, size: u32) -> Option<Image<'static>> {
    use base64::Engine;
    let b64 = data_url.strip_prefix("data:image/png;base64,")?;
    sized(&base64::engine::general_purpose::STANDARD.decode(b64).ok()?, size)
}

/// The app's icon, `size` pixels square: the picture chosen in Settings › Appearance, else the
/// mark for the OS theme.
fn icon(h: &AppHandle, size: u32) -> Option<Image<'static>> {
    let own = h.state::<App>().settings.lock().unwrap().app_icon.clone();
    picture(&own, size).or_else(|| mark(light(h), size))
}

/// Where Windows keeps its theme, under HKEY_CURRENT_USER.
#[cfg(windows)]
const THEME_KEY: windows::core::PCWSTR = windows::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");

/// Whether the taskbar is light. Windows themes apps and the taskbar apart, and a window's own theme
/// follows the apps' setting, so this reads the taskbar's. Windows too old to have it are dark.
#[cfg(windows)]
fn light(_: &AppHandle) -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let (mut value, mut size) = (0u32, 4u32);
    // SAFETY: the value and its size are valid for the call, which writes at most 4 bytes.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            THEME_KEY,
            windows::core::w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&raw mut size),
        )
    };
    read.is_ok() && value != 0
}

/// Whether the OS theme is light.
#[cfg(not(windows))]
fn light(h: &AppHandle) -> bool {
    h.get_window("main").and_then(|w| w.theme().ok()) == Some(tauri::Theme::Light)
}

/// Gives one window the app's icon. Windows has no large icon set for our windows, so its taskbar
/// shows this one too.
pub fn window_icon(w: &tauri::Window, h: &AppHandle) {
    if let Some(icon) = icon(h, WINDOW_ICON) {
        let _ = w.set_icon(icon);
    }
}

/// Puts the app's icon on the tray and on every window: after the OS theme or the chosen icon changes.
///
/// ponytail: the tray's size is worked out here, so moving to a display with another scale keeps
/// the old size until the theme next changes. Windows scales it, so it's only a little softer.
pub fn show_theme(h: &AppHandle) {
    if let Some(t) = h.tray_by_id(ID) {
        let scale = h.get_window("main").and_then(|w| w.scale_factor().ok()).unwrap_or(1.0);
        let _ = t.set_icon(icon(h, (TRAY_ICON * scale).round() as u32));
    }
    for w in h.windows().values() {
        window_icon(w, h);
    }
}

/// Follows the taskbar's theme. A window's theme event doesn't fire when only the taskbar's setting
/// changes, so this waits on the registry key itself, on a thread that lasts as long as the app.
#[cfg(windows)]
fn follow_theme(h: &AppHandle) {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, RegNotifyChangeKeyValue, RegOpenKeyExW,
    };
    let h = h.clone();
    std::thread::spawn(move || {
        let mut key = HKEY::default();
        // SAFETY: the handle is ours and stays open until the process ends. The wait is synchronous,
        // so it needs no event.
        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, THEME_KEY, None, KEY_NOTIFY, &mut key).is_err() {
                return;
            }
            let mut was = light(&h);
            while RegNotifyChangeKeyValue(key, false, REG_NOTIFY_CHANGE_LAST_SET, None, false).is_ok() {
                let now = light(&h);
                if now != was {
                    was = now;
                    let again = h.clone();
                    let _ = h.run_on_main_thread(move || show_theme(&again));
                }
            }
        }
    });
}

/// Elsewhere the windows' theme event says when the OS theme changes (`setup`).
#[cfg(not(windows))]
fn follow_theme(_: &AppHandle) {}

/// Makes the tray icon.
pub fn setup(app: &tauri::App) -> tauri::Result<()> {
    let h = app.handle();
    let mut tray = TrayIconBuilder::with_id(ID)
        .tooltip("xtermium")
        .menu(&menu(h, &BTreeMap::new(), &Labels::default())?)
        .show_menu_on_left_click(false)
        .on_menu_event(|h, e| match e.id().as_ref() {
            "open" => drop(crate::wins::show(h)),
            "window" => {
                let h = h.clone();
                tauri::async_runtime::spawn(async move { crate::wins::open(&h).await });
            }
            "lock" => crate::lock_picked(h),
            "exit" => crate::quit(h),
            id => {
                if let Some((window, key)) = id.strip_prefix("task:").and_then(|k| k.rsplit_once(':'))
                    && let Ok(key) = key.parse::<u32>()
                {
                    crate::wins::raise(h, window);
                    let _ = h.emit_to(window, "tray-show", key);
                }
            }
        })
        .on_tray_icon_event(|t, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                crate::wins::show(t.app_handle());
            }
        });
    if let Some(icon) = icon(h, TRAY_ICON as u32) {
        tray = tray.icon(icon);
    }
    // The desktop reads the icon's file, so it goes where the sandbox shares a folder (flatpak.rs).
    if let Some(dir) = crate::flatpak::shared_dir().filter(|_| crate::flatpak::inside()) {
        tray = tray.temp_dir_path(dir);
    }
    tray.build(app)?;
    show_theme(h);
    follow_theme(h);
    #[cfg(not(windows))]
    if let Some(w) = app.get_window("main") {
        let h = h.clone();
        w.on_window_event(move |e| {
            if let tauri::WindowEvent::ThemeChanged(_) = e {
                show_theme(&h);
            }
        });
    }
    apply(h, h.state::<App>().settings.lock().unwrap().keep_running);
    Ok(())
}

/// What it says when pointed at (profiles.rs `title`).
pub fn tooltip(h: &AppHandle, text: &str) {
    if let Some(t) = h.tray_by_id(ID) {
        let _ = t.set_tooltip(Some(text));
    }
}

/// The icon shows while Keep running is on.
pub fn apply(h: &AppHandle, keep_running: bool) {
    // Coming up, it has the menu of the tabs open by now (`tray_tasks` only kept them till then).
    if !SHOWN.swap(keep_running, Ordering::SeqCst) && keep_running {
        let _ = follow_tabs(h);
    }
    if let Some(t) = h.tray_by_id(ID) {
        let _ = t.set_visible(keep_running);
    }
}

/// Whether the desktop has a place for the icon. Some on Linux have none (plain GNOME, Hyprland or Sway without a
/// bar): a window hidden there would leave xtermium running with nothing to open or exit it by.
#[cfg(target_os = "linux")]
pub fn has_place() -> bool {
    use gtk::{gio, prelude::*};
    // X11 has an older kind of tray too, which the icon falls back to.
    // ponytail: X11 is taken to have one; asking who owns _NET_SYSTEM_TRAY_S0 would tell.
    if std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "x11") {
        return true;
    }
    // Asked of the bus itself, which answers at once. No answer: as if there were one, so no session is ended by it.
    let has = || {
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
        let name = ("org.kde.StatusNotifierWatcher",).to_variant();
        bus.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            Some(&name),
            None,
            gio::DBusCallFlags::NONE,
            500,
            gio::Cancellable::NONE,
        )
    };
    has().ok().and_then(|r| r.child_value(0).get::<bool>()).unwrap_or(true)
}
#[cfg(not(target_os = "linux"))]
pub fn has_place() -> bool {
    true
}

/// Gives the icon the menu of every window's tabs.
fn follow_tabs(h: &AppHandle) -> Result<(), String> {
    let Some(t) = h.tray_by_id(ID) else { return Ok(()) };
    let tasks = TASKS.lock().unwrap().clone();
    let labels = LABELS.lock().unwrap().clone().unwrap_or_default();
    t.set_menu(Some(menu(h, &tasks, &labels).map_err(|e| e.to_string())?)).map_err(|e| e.to_string())
}

/// The name you gave tab `id`, from whichever window has it (the ring's log names tabs by it).
pub fn tab_label(id: u32) -> Option<String> {
    TASKS.lock().unwrap().values().flatten().find(|t| t.id == id)?.label.clone()
}

/// The open tabs changed (or the language): the menu follows.
#[tauri::command]
pub fn tray_tasks(h: AppHandle, window: tauri::Window, tasks: Vec<Task>, labels: Labels) -> Result<(), String> {
    crate::wins::holds(window.label(), tasks.iter().map(|t| t.id).filter(|&id| id != 0).collect());
    TASKS.lock().unwrap().insert(window.label().into(), tasks);
    *LABELS.lock().unwrap() = Some(labels);
    if SHOWN.load(Ordering::SeqCst) { follow_tabs(&h) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_is_found_by_the_name_you_gave_it() {
        let task = |id, label: Option<&str>| Task { key: id, id, name: "local".into(), label: label.map(Into::into), background: false, icon: String::new() };
        TASKS.lock().unwrap().insert("test".into(), vec![task(901, Some("prod-db")), task(902, None)]);
        assert_eq!((tab_label(901).as_deref(), tab_label(902), tab_label(903)), (Some("prod-db"), None, None));
        TASKS.lock().unwrap().remove("test");
    }

    /// Swapped files would put white diamonds on a light taskbar, and a background would bring back
    /// the tile that made the icon too small to see.
    #[test]
    fn each_theme_gets_its_own_mark_with_nothing_behind_it() {
        for light in [true, false] {
            let icon = mark(light, 64).unwrap();
            assert_eq!((icon.width(), icon.height()), (64, 64));
            let pixels: Vec<&[u8; 4]> = icon.rgba().as_chunks::<4>().0.iter().collect();
            for corner in [0, 63, 64 * 63, 64 * 64 - 1] {
                assert_eq!(pixels[corner][3], 0, "corner {corner} isn't see-through");
            }
            let solid = || pixels.iter().filter(|p| p[3] == 255);
            // Amber is the only colour with far more red than blue; the rest is the diamonds.
            assert!(solid().any(|p| p[0] > 200 && p[2] < 80), "no amber diamond");
            let grey = solid().find(|p| p[0].abs_diff(p[2]) < 8).unwrap();
            assert_eq!(grey[0] < 128, light, "the diamonds should contrast with the taskbar");
        }
    }

    /// A chosen icon comes out at the size asked for; no choice, or a broken one, gives none.
    #[test]
    fn a_chosen_icon_is_resized_and_a_bad_one_ignored() {
        use base64::Engine;
        let png = base64::engine::general_purpose::STANDARD.encode(MARK_DARK);
        let icon = picture(&format!("data:image/png;base64,{png}"), 32).unwrap();
        assert_eq!((icon.width(), icon.height()), (32, 32));
        assert!(picture("", 32).is_none());
        assert!(picture("data:image/png;base64,bm90IGEgcGljdHVyZQ==", 32).is_none());
    }
}
