//! Website tabs: the system's own browser view (WebView2 on Windows, WKWebView on macOS,
//! WebKitGTK on Linux) laid over the tab's area of the main window. The UI keeps it placed
//! (`web_place`) and hidden while dialogs are open, since a native view draws above the page.
//!
//! Websites can't call xtermium's commands: Tauri refuses IPC from remote origins unless a
//! capability names them, and none does (capabilities/default.json).

use crate::config::{Kind, Session};
use crate::rdp::{Input, Picture};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, Url, WebviewBuilder, WebviewUrl, Window};

type Res<T> = Result<T, String>;

/// Where the view goes, in the main window's physical pixels.
#[derive(Deserialize)]
pub struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// What a website tab shows, for its title, address bar and status.
#[derive(Serialize, Clone)]
pub struct Page {
    id: u32,
    url: String,
    title: Option<String>,
    loading: bool,
}

/// Something the tab's user needs to know (a console the view can't show).
#[derive(Serialize, Clone)]
struct Notice {
    id: u32,
    message: String,
    /// Where a download went: the tab says so in the person's language.
    saved: Option<String>,
}

/// A page asked for a new window: the tab it came from, and the address.
#[derive(Serialize, Clone)]
struct Popup {
    id: u32,
    url: String,
    /// Whether a click asked for it, the person's or an assistant's; None where the system's view
    /// doesn't tell.
    click: Option<bool>,
}

/// WebView2's word on each window a tab's page asked for that `on_new_window` hasn't had yet.
#[cfg(windows)]
static CLICKS: Mutex<BTreeMap<u32, Vec<(Url, bool)>>> = Mutex::new(BTreeMap::new());

/// Whether a click asked for the window tab `id` now wants at `url`. An assistant's counts like the
/// person's: it goes on with the tab that opens, with nobody there to take an offer.
fn clicked(id: u32, url: &Url) -> Option<bool> {
    // (Asked of the view in any case, which forgets its word with that.)
    let told = told(id, url);
    if OPEN.lock().unwrap().get(&id).and_then(|o| o.acted).is_some_and(|t| t.elapsed() < ACTED) {
        Some(true)
    } else {
        told
    }
}

/// How long a window the page asks for is still put down to an assistant's click: as long as
/// Chromium takes one for a person's (a page may ask its server first).
const ACTED: Duration = Duration::from_secs(5);

/// An assistant's click or form is about to go to tab `id`'s page (`clicked`).
fn acting(id: u32) {
    if let Some(o) = OPEN.lock().unwrap().get_mut(&id) {
        o.acted = Some(std::time::Instant::now());
    }
}

/// What the system's view says of it.
#[cfg(windows)]
fn told(id: u32, url: &Url) -> Option<bool> {
    let mut all = CLICKS.lock().unwrap();
    let asked = all.get_mut(&id).and_then(|l| l.iter().position(|(u, _)| u == url).map(|i| l.remove(i).1));
    // Nothing heard of it is no click.
    Some(asked.unwrap_or(false))
}

/// WebKitGTK refuses a window a script asks for without a click; WKWebView doesn't say.
#[cfg(not(windows))]
fn told(_: u32, _: &Url) -> Option<bool> {
    cfg!(target_os = "linux").then_some(true)
}

fn label(id: u32) -> String {
    format!("web{id}")
}

fn web(window: &Window, id: u32) -> Res<tauri::Webview> {
    window.app_handle().get_webview(&label(id)).ok_or_else(|| "no such website tab".into())
}

/// http(s) only: no file:, javascript: or custom schemes in a tab.
fn address(url: &str) -> Res<Url> {
    let u: Url = url.trim().parse().map_err(|_| format!("not a web address: {url}"))?;
    if matches!(u.scheme(), "http" | "https") { Ok(u) } else { Err("Use an http(s) address.".into()) }
}

/// xtermium's own pages, by the schemes Tauri serves them under, and on Windows by the host names
/// it gives those.
fn own_page(url: &Url) -> bool {
    let own = |s: &str| matches!(s, "tauri" | "ipc" | "asset");
    own(url.scheme()) || url.host_str().and_then(|h| h.trim_end_matches('.').strip_suffix(".localhost")).is_some_and(own)
}

/// What a website or BMC console tab was opened with, and for a website the page it shows now.
pub fn opened_as(handle: &AppHandle, id: u32) -> Option<(Session, Option<Kind>)> {
    let (session, kvm) = OPEN.lock().unwrap().get(&id).map(|o| (o.session.clone(), o.kvm))?;
    let url = handle.get_webview(&label(id)).and_then(|w| w.url().ok()).filter(|u| !kvm && matches!(u.scheme(), "http" | "https"));
    let credential = if let Kind::Browser { credential, .. } = &session.kind { credential.clone() } else { String::new() };
    Some((session, url.map(|u| Kind::Browser { url: u.to_string(), credential, profile: String::new() })))
}

/// Website tabs' SSH gateways (a shared login's), by tab id: closing the tab closes its gateway.
static GATEWAYS: Mutex<BTreeMap<u32, crate::ssh::Forward>> = Mutex::new(BTreeMap::new());

/// Open website tabs by id, for automation and broadcast: the session's name, whether it's a BMC
/// console, and the page's title; and the browser profile it uses (`site` / `temp`).
struct Opened {
    /// The session the tab was opened with: the rule for assistants goes by it (agent_guard.rs).
    session: Session,
    name: String,
    kvm: bool,
    title: String,
    /// The website session's own profile (`site`), "" for none.
    profile: String,
    /// Its pages go through an SSH gateway (a proxy, which the profile's browser is started with).
    proxied: bool,
    /// It has a profile of its own for this tab only (`temp`), deleted with it.
    temp: bool,
    /// A page is loading: automation waits for it before reading or acting.
    loading: bool,
    /// The view is on screen (`web_place`); a hidden one doesn't draw.
    shown: bool,
    /// When an assistant last clicked or sent a form in it (`clicked`).
    acted: Option<std::time::Instant>,
}
static OPEN: Mutex<BTreeMap<u32, Opened>> = Mutex::new(BTreeMap::new());

/// Opens a website tab's view (hidden until placed); returns its id. Async: adding a view waits
/// for the main thread, which a synchronous command would be blocking. `credential`: the
/// session's shared login; with an SSH gateway, every request goes through it (SOCKS5).
/// `vendor`: a BMC console's (kvm.rs), which signs in with the login and opens pop-ups in place.
/// `profile`: a website session's own browser profile (`Kind::Browser`), where its sign-ins and
/// cookies stay between runs. Consoles, and websites that aren't saved, browse privately: nothing
/// of theirs is kept once the tab closes.
#[tauri::command]
pub async fn web_open(
    app: tauri::State<'_, crate::App>,
    window: Window,
    mut url: String,
    credential: Option<String>,
    vendor: Option<String>,
    profile: Option<String>,
    session: Session,
) -> Res<u32> {
    // A console starts at its vendor's page (kvm.rs `home`); `url` is the BMC's address.
    if let Some(v) = &vendor {
        url = format!("{}{}", url.trim_end_matches('/'), crate::kvm::home(v));
    }
    let url = address(&url)?;
    let id = app.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let credential = credential.unwrap_or_default();
    let kvm = vendor.is_some();
    let (gateway, (user, password)) = {
        let store = app.store.lock().unwrap();
        (store.gateway(&Kind::Browser { url: String::new(), credential: credential.clone(), profile: String::new() }), crate::kvm::login(&store, &credential))
    };
    // As the page's `location.host` reads it: the port only when it isn't the scheme's own.
    let origin = format!("{}{}", url.host_str().unwrap_or_default(), url.port().map(|p| format!(":{p}")).unwrap_or_default());
    let bmc = url.host_str().unwrap_or_default().to_string();
    // The console's certificate pin: `host:port` (kvm.rs `trust`).
    #[cfg(windows)]
    let (pin, home) = (format!("{}:{}", url.host_str().unwrap_or_default(), url.port_or_known_default().unwrap_or(443)), url.clone());
    let fwd = match gateway {
        // Without the `macos-proxy` feature (macOS 14+) the proxy would be ignored, and the
        // pages would go straight out.
        Some(_) if cfg!(target_os = "macos") => return Err("Websites can't go through an SSH gateway on macOS yet.".into()),
        Some(gw) => Some(crate::ssh::forward(&gw, None, &app.prompter).await.map_err(|e| format!("{e:#}"))?),
        None => None,
    };
    let page = move |url: &Url, title: Option<String>, loading| Page { id, url: url.to_string(), title, loading };
    let (h1, h2, h3) = (window.app_handle().clone(), window.app_handle().clone(), window.app_handle().clone());
    // Until a page paints, the view shows this: the theme's dark, not a white flash.
    let blank = if app.dark.load(std::sync::atomic::Ordering::Relaxed) { tauri::window::Color(21, 24, 28, 255) } else { tauri::window::Color(255, 255, 255, 255) };
    // A console's view starts empty (Windows): started at the BMC's address, its first request
    // would meet the self-signed certificate before the handler below is in place, and the view
    // would show the browser's own "not private" page instead of xtermium's trust prompt. The
    // handler sends it to the BMC once it's attached.
    let start = if kvm && cfg!(windows) { Url::parse("about:blank").expect("a fixed address") } else { url };
    let mut builder = WebviewBuilder::new(label(id), WebviewUrl::External(start))
        .background_color(blank)
        .on_page_load(move |w, p| {
            let started = p.event() == PageLoadEvent::Started;
            // The theme's dark was for the wait only: a page that names no background of its own
            // counts on a browser's white, and its black text would be lost on the dark.
            if !started && !kvm {
                let _ = w.set_background_color(Some(tauri::window::Color(255, 255, 255, 255)));
            }
            if let Some(o) = OPEN.lock().unwrap().get_mut(&id) {
                o.loading = started;
            }
            let _ = h1.emit("web-page", page(p.url(), None, started));
        })
        .on_document_title_changed(move |w, title| {
            if let Some(o) = OPEN.lock().unwrap().get_mut(&id) {
                o.title = title.clone();
            }
            if let Ok(url) = w.url() {
                let _ = h2.emit("web-page", page(&url, Some(title), false));
            }
        })
        // xtermium's own page has the interface's command rights, and a script an assistant runs
        // there (`web_eval`) would have them too: to change its own rules, say. No website is there.
        .on_navigation(|url| !own_page(url))
        // Pop-ups and links that open a new window open as a new website tab (App.svelte); a
        // console's (the BMC opens the console itself in one) open in its own tab instead.
        .on_new_window(move |url, _| {
            let click = clicked(id, &url);
            match url.scheme() {
                "http" | "https" if kvm => {
                    if let Some(w) = h3.get_webview(&label(id)) {
                        let _ = w.navigate(url);
                    }
                }
                "http" | "https" => {
                    let _ = h3.emit("web-popup", Popup { id, url: url.to_string(), click });
                }
                _ => {}
            }
            NewWindowResponse::Deny
        });
    // A console's view asks first; the other website tabs do too, except on Windows, where WebView2
    // shows its own downloads and a handler would hide them. Elsewhere a download shows nothing.
    if vendor.is_some() || !cfg!(windows) {
        let h = window.app_handle().clone();
        let v = vendor.clone();
        // What each download was saved as: macOS doesn't say when one is done.
        let going = Mutex::new(BTreeMap::<String, PathBuf>::new());
        builder = builder.on_download(move |_, e| {
            match e {
                tauri::webview::DownloadEvent::Requested { url, destination } => {
                    // A Java console comes as a .jnlp file to download, which no browser view runs: it's
                    // refused, and the tab says what to change on the BMC.
                    let java = url.path().contains(".jnlp") || destination.extension().is_some_and(|x| x == "jnlp");
                    if let Some(v) = v.as_deref().filter(|_| java) {
                        let _ =
                            h.emit("web-notice", Notice { id, message: crate::kvm::java_hint(v).into(), saved: None });
                        return false;
                    }
                    if !cfg!(windows) {
                        // With no download folder set the view would save into the app's current folder.
                        if h.path().download_dir().is_err()
                            && let Ok(home) = h.path().home_dir()
                            && let Some(name) = destination.file_name().map(|n| n.to_string_lossy().into_owned())
                        {
                            *destination = free_file(&home, &name);
                        }
                        going.lock().unwrap().insert(url.to_string(), destination.clone());
                    }
                }
                tauri::webview::DownloadEvent::Finished { url, path, success } => {
                    let kept = going.lock().unwrap().remove(url.as_str());
                    if let Some(p) = path.or(kept).filter(|_| success && !cfg!(windows)) {
                        let _ = h.emit(
                            "web-notice",
                            Notice { id, message: String::new(), saved: Some(p.display().to_string()) },
                        );
                    }
                }
                _ => {}
            }
            true
        });
    }
    if kvm {
        // Only iDRAC's console goes through the relay, and only to the BMC it was opened for.
        let relay = match vendor.as_deref() {
            Some("idrac") => crate::kvm::relay::address(&bmc).await.unwrap_or_default(),
            _ => String::new(),
        };
        builder = builder.initialization_script_for_all_frames(crate::kvm::login_script(
            vendor.as_deref().unwrap_or_default(),
            &origin,
            &user,
            &password.open()?,
            &relay,
        ));
    }
    // (Websites are shared with a ring, and so driven by a guest, on Windows only.)
    if !kvm && cfg!(windows) {
        builder = builder.initialization_script_for_all_frames(GUEST);
    }
    builder = builder.initialization_script_for_all_frames(AWAKE);
    // Where the view keeps its data: the session's own profile; or, when that's open already in a
    // browser started differently (a proxy is a browser-wide setting, and WebView2 refuses a second
    // one on the same folder), a profile for this tab only; or the main window's browser.
    // ponytail: a data folder per website session, so each starts its own WebView2 browser
    // processes (often 100 MB or more each; ten sessions open can cost about 1 GB more than one
    // shared browser). The lighter way is one browser with a cookie profile per session
    // (ICoreWebView2ControllerOptions::SetProfileName, which wry already passes on as
    // `profile_name`), but Tauri's WebviewBuilder doesn't expose it yet: switch to it once it does,
    // naming each profile by the session's `profile` id. `sweep_sites` would then delete gone
    // sessions' profiles through WebView2 (ICoreWebView2Profile8::Delete), not as folders.
    let profile: String = profile.unwrap_or_default().chars().filter(char::is_ascii_alphanumeric).take(64).collect();
    let private = kvm || profile.is_empty();
    let clash = OPEN.lock().unwrap().values().any(|o| o.profile == profile && (o.proxied || fwd.is_some()));
    let shared = !private && !clash;
    let temp = !shared && (fwd.is_some() || !private);
    let dir = if shared {
        site(&profile)
    } else if temp {
        self::profile(id).ok_or("can't make a browser profile folder")?
    } else {
        crate::config::webview_dir()
    };
    builder = builder.data_directory(dir);
    // macOS has no data folders: a data store of its own instead (macOS 14+).
    if shared && let Ok(Ok(store)) = crate::vault::unhex(&profile).map(<[u8; 16]>::try_from) {
        // Not `profile_identifier`, its replacement: that one sets Windows' profile too, and a
        // website's saved sign-ins there live in the folder above.
        #[allow(deprecated)]
        {
            builder = builder.data_store_identifier(store);
        }
    }
    builder = builder.incognito(private);
    let proxied = fwd.is_some();
    if let Some(f) = fwd {
        let proxy = format!("socks5://127.0.0.1:{}", f.port).parse().map_err(|_| "bad proxy address")?;
        builder = builder.proxy_url(proxy);
        // Chromium goes past a proxy for this computer's own addresses, so a site at the gateway's 127.0.0.1 was
        // looked for here. `<-loopback>` stops that. These arguments replace wry's, which are named again.
        #[cfg(windows)]
        {
            builder = builder.additional_browser_args(&gateway_args(f.port));
        }
        GATEWAYS.lock().unwrap().insert(id, f);
    }
    let view = window.add_child(builder, LogicalPosition::new(0.0, 0.0), LogicalSize::new(1.0, 1.0)).map_err(|e| {
        GATEWAYS.lock().unwrap().remove(&id);
        if temp {
            forget_profile(id);
        }
        e.to_string()
    })?;
    let _ = view.hide();
    #[cfg(target_os = "linux")]
    let _ = view.with_webview(|w| {
        overlay(&w.inner());
        heard(&w.inner());
    });
    let profile = if shared { profile } else { String::new() };
    OPEN.lock().unwrap().insert(
        id,
        Opened {
            name: session.name.clone(),
            session,
            kvm,
            title: String::new(),
            profile,
            proxied,
            temp,
            loading: true,
            shown: false,
            acted: None,
        },
    );
    // Clicks in the page never reach xtermium's own page, so the view says when it gets the
    // keyboard: its pane becomes the focused one (Web.svelte). And xtermium's shortcuts, which
    // the page would otherwise take (Alt+arrows: back and forward), go to xtermium.
    #[cfg(windows)]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
        };
        use windows::core::{BOOL, PWSTR};
        let (h, h2) = (window.app_handle().clone(), window.app_handle().clone());
        let _ = view.with_webview(move |w| {
            let got = webview2_com::FocusChangedEventHandler::create(Box::new(move |_, _| {
                let _ = h.emit("web-focus", id);
                Ok(())
            }));
            let keys = webview2_com::AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut kind, mut vk) = (COREWEBVIEW2_KEY_EVENT_KIND::default(), 0u32);
                // SAFETY: the event's arguments, valid during the call.
                unsafe {
                    args.KeyEventKind(&mut kind)?;
                    args.VirtualKey(&mut vk)?;
                }
                if (kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN)
                    && let Some(c) = chord(vk)
                    && SHORTCUTS.lock().unwrap().contains(&c)
                {
                    // SAFETY: as above.
                    unsafe { args.SetHandled(true)? };
                    // xtermium's page takes the keyboard back, then runs the shortcut (App.svelte).
                    // The window the view is in by now: a tab can move to another.
                    let host = h2.get_webview(&label(id)).map_or("main".into(), |v| v.window().label().to_string());
                    if let Some(page) = h2.get_webview(&host) {
                        let _ = page.set_focus();
                    }
                    let _ = h2.emit_to(&host, "web-key", c);
                }
                Ok(())
            }));
            let mut token = 0;
            // SAFETY: the controller is alive (with_webview runs on its thread) and keeps the handlers.
            unsafe {
                let _ = w.controller().add_GotFocus(&got, &mut token);
                let _ = w.controller().add_AcceleratorKeyPressed(&keys, &mut token);
            }
            if kvm {
                return;
            }
            // Runs in the same event as wry's handler, which only queues `on_new_window`: so the
            // answer is here before that asks for it.
            let asked = webview2_com::NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut uri, mut click) = (PWSTR::null(), BOOL::default());
                // SAFETY: the event's arguments, valid during the call; the text is ours to free.
                let uri = unsafe {
                    args.Uri(&mut uri)?;
                    args.IsUserInitiated(&mut click)?;
                    webview2_com::take_pwstr(uri)
                };
                if let Ok(url) = Url::parse(&uri) {
                    CLICKS.lock().unwrap().entry(id).or_default().push((url, click.as_bool()));
                }
                Ok(())
            }));
            // SAFETY: as above.
            unsafe {
                if let Ok(core) = w.controller().CoreWebView2() {
                    let _ = core.add_NewWindowRequested(&asked, &mut token);
                }
            }
        });
    }
    // A BMC signs its own certificate, which the browser view refuses: a console trusts it on
    // first use, like an SSH host key (kvm.rs), and loads again once it's trusted.
    #[cfg(windows)]
    if kvm {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_ALWAYS_ALLOW, ICoreWebView2_14};
        use windows::core::{HSTRING, Interface, PWSTR};
        let (h, prompter) = (window.app_handle().clone(), app.prompter.clone());
        // One question at a time: every request of the page meets the same certificate.
        let asking = Arc::new(AtomicBool::new(false));
        let first = home.to_string();
        // The one trusted here last: an open console goes on while xtermium is sealed, which has the others.
        let trusted = std::sync::Mutex::new(None);
        let _ = view.with_webview(move |w| {
            let handler = webview2_com::ServerCertificateErrorDetectedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut pem = PWSTR::null();
                // SAFETY: the event's arguments, valid during the call; the PEM text is ours to free.
                let fp = unsafe {
                    args.ServerCertificate()?.ToPemEncoding(&mut pem)?;
                    crate::kvm::pem_fingerprint(&webview2_com::take_pwstr(pem))
                };
                let Some(fp) = fp else { return Ok(()) };
                let mut trusted = trusted.lock().unwrap();
                let known = crate::config::Known::with(|k| k.https.get(&pin) == Some(&fp));
                if known.unwrap_or_else(|_| trusted.as_ref() == Some(&fp)) {
                    *trusted = Some(fp);
                    // SAFETY: as above.
                    unsafe { args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_ALWAYS_ALLOW)? };
                } else if !asking.swap(true, Ordering::Relaxed) {
                    let (h, prompter, pin, home, asking) = (h.clone(), prompter.clone(), pin.clone(), home.clone(), asking.clone());
                    tauri::async_runtime::spawn(async move {
                        if crate::kvm::trust(&prompter, "BMC", &pin, &fp).await == Ok(true)
                            && let Some(v) = h.get_webview(&label(id))
                        {
                            let _ = v.navigate(home);
                        }
                        asking.store(false, Ordering::Relaxed);
                    });
                }
                Ok(())
            }));
            let mut token = 0;
            // SAFETY: as for the handlers above.
            unsafe {
                if let Ok(core) = w.controller().CoreWebView2().and_then(|c| c.cast::<ICoreWebView2_14>()) {
                    let _ = core.add_ServerCertificateErrorDetected(&handler, &mut token);
                    // Now the BMC's page, with the handler there to meet its certificate.
                    let _ = core.Navigate(&HSTRING::from(first.as_str()));
                }
            }
        });
    }
    Ok(id)
}

/// What a window that starts showing a website tab needs; None if the tab is gone.
/// Async: asking the view waits for the main thread.
#[tauri::command]
pub async fn web_attach(handle: AppHandle, id: u32) -> Option<Page> {
    let (title, loading) = OPEN.lock().unwrap().get(&id).map(|o| (o.title.clone(), o.loading))?;
    let url = handle.get_webview(&label(id))?.url().ok()?.to_string();
    Some(Page { id, url, title: Some(title).filter(|t| !t.is_empty()), loading })
}

/// Moves a website tab's view to another window, hidden until that one places it: its page, sign-in
/// and what was typed in it stay.
pub fn rehome(handle: &AppHandle, id: u32, to: &Window) -> Res<()> {
    let Some(view) = handle.get_webview(&label(id)) else { return Ok(()) };
    let _ = view.hide();
    if let Some(o) = OPEN.lock().unwrap().get_mut(&id) {
        o.shown = false;
    }
    view.reparent(to).map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    let _ = view.with_webview(|w| overlay(&w.inner()));
    Ok(())
}

/// Linux: Tauri packs a child view into the window's GtkBox under xtermium's own page, where it
/// takes a band of the window and can't be moved or sized. The first website view wraps the page
/// in a GtkOverlay with a GtkFixed over it; every view goes into the Fixed, where `web_place`
/// moves and sizes it over its tab.
#[cfg(target_os = "linux")]
fn overlay(view: &webkit2gtk::WebView) {
    use gtk::prelude::*;
    let Some(parent) = view.parent() else { return };
    if parent.is::<gtk::Fixed>() {
        return;
    }
    let Ok(vbox) = parent.downcast::<gtk::Box>() else { return };
    let fixed = match vbox.children().into_iter().find_map(|c| c.downcast::<gtk::Overlay>().ok()) {
        Some(overlay) => overlay.children().into_iter().find_map(|c| c.downcast::<gtk::Fixed>().ok()),
        None => {
            // xtermium's page: the window's first view, packed before any website's.
            let me = view.upcast_ref::<gtk::Widget>();
            let Some(page) = vbox.children().into_iter().find(|c| c.is::<webkit2gtk::WebView>() && c != me) else { return };
            let overlay = gtk::Overlay::new();
            let fixed = gtk::Fixed::new();
            vbox.remove(&page);
            overlay.add(&page);
            overlay.add_overlay(&fixed);
            overlay.set_overlay_pass_through(&fixed, true);
            vbox.pack_start(&overlay, true, true, 0);
            overlay.show_all();
            Some(fixed)
        }
    };
    let Some(fixed) = fixed else { return };
    vbox.remove(view);
    fixed.put(view, 0, 0);
}

/// Linux: input in a website or console never reaches xtermium's own page, so the view itself tells
/// the lock and Co-op, which would otherwise count the person as away. (Windows and macOS ask the
/// system.) Connected once: the handlers stay with the view as it moves between windows.
#[cfg(target_os = "linux")]
fn heard(view: &webkit2gtk::WebView) {
    use gtk::glib::Propagation::Proceed;
    use gtk::prelude::*;
    fn active() -> gtk::glib::Propagation {
        crate::lock::activity();
        crate::coop::coop_active();
        Proceed
    }
    view.connect_key_press_event(|_, _| active());
    view.connect_button_press_event(|_, _| active());
    view.connect_motion_notify_event(|_, _| active());
    view.connect_scroll_event(|_, _| active());
    view.connect_touch_event(|_, _| active());
}

/// xtermium's shortcuts (Settings > Shortcuts), named as App.svelte names chords: a website with
/// the keyboard hands these back instead of acting on them.
static SHORTCUTS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

#[tauri::command]
pub fn web_shortcuts(chords: Vec<String>) {
    *SHORTCUTS.lock().unwrap() = chords.into_iter().collect();
}

/// A key press in a website, named like ui/lib/actions.ts `chord`: "Alt+ArrowLeft", "Ctrl+Shift+P",
/// "F6". None for keys no shortcut uses.
#[cfg(windows)]
fn chord(vk: u32) -> Option<String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
    let key = match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x25 => "ArrowLeft".into(),
        0x26 => "ArrowUp".into(),
        0x27 => "ArrowRight".into(),
        0x28 => "ArrowDown".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x1B => "Escape".into(),
        0x20 => "Space".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        // Plus and minus by their keys, as the page names them (ui/lib/actions.ts `SIGNED`).
        0xBB if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 => "+".into(),
        0xBB => "=".into(),
        0x6B => "+".into(),
        0x6D => "-".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        _ => return None,
    };
    // SAFETY: reads the calling thread's keyboard state.
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0.into()) } < 0;
    let mods = [(down(VK_CONTROL), "Ctrl"), (down(VK_MENU), "Alt"), (down(VK_SHIFT), "Shift"), (down(VK_LWIN) || down(VK_RWIN), "Meta")];
    Some(mods.iter().filter(|(on, _)| *on).map(|(_, m)| *m).chain([key.as_str()]).collect::<Vec<_>>().join("+"))
}

/// Moves the view over its tab's area and shows it; `None` hides it (tab hidden, dialog open).
#[tauri::command]
pub fn web_place(window: Window, id: u32, rect: Option<Rect>) -> Res<()> {
    let w = web(&window, id)?;
    if let Some(o) = OPEN.lock().unwrap().get_mut(&id) {
        o.shown = rect.is_some();
    }
    // Linux: the view sits in a GtkFixed (`overlay`), which Tauri's own placement doesn't reach.
    #[cfg(target_os = "linux")]
    if let Some(r) = &rect {
        let (x, y, width, height) = (r.x, r.y, r.w.max(1.0), r.h.max(1.0));
        let _ = w.with_webview(move |pw| {
            use gtk::prelude::*;
            let v = pw.inner();
            let s = f64::from(v.scale_factor());
            if let Some(f) = v.parent().and_then(|p| p.downcast::<gtk::Fixed>().ok()) {
                f.move_(&v, (x / s).round() as i32, (y / s).round() as i32);
                v.set_size_request((width / s).round() as i32, (height / s).round() as i32);
            }
        });
    }
    let r = match rect {
        Some(r) => w
            .set_position(PhysicalPosition::new(r.x, r.y))
            .and_then(|_| w.set_size(PhysicalSize::new(r.w.max(1.0), r.h.max(1.0))))
            .and_then(|_| w.show()),
        None => w.hide(),
    };
    r.map_err(|e| e.to_string())
}

/// Back, forward, reload, focus, or go to an address.
#[tauri::command]
pub fn web_go(window: Window, id: u32, action: String, url: Option<String>) -> Res<()> {
    let w = web(&window, id)?;
    let r = match action.as_str() {
        "back" => w.eval("history.back()"),
        "forward" => w.eval("history.forward()"),
        "reload" => w.reload(),
        "focus" => w.set_focus(),
        "go" => w.navigate(address(url.as_deref().unwrap_or_default())?),
        _ => return Err(format!("unknown action {action}")),
    };
    r.map_err(|e| e.to_string())
}

/// Types text into a console tab's page as key presses: the local clipboard's when `text` is None.
#[tauri::command]
pub fn web_type(window: Window, id: u32, text: Option<String>) -> Res<()> {
    let text = match text {
        Some(t) => t,
        None => crate::term::clipboard(|c| c.get_text()).ok_or("The clipboard holds no text.")?,
    };
    web(&window, id)?.eval(crate::kvm::input_script(&[Input::Text { text, key: None }])).map_err(|e| e.to_string())
}

/// Some(true) for a BMC console tab, Some(false) for a website's, None for neither.
pub fn console(id: u32) -> Option<bool> {
    OPEN.lock().unwrap().get(&id).map(|o| o.kvm)
}

/// The name a website or BMC console tab was opened with.
pub fn name_of(id: u32) -> Option<String> {
    OPEN.lock().unwrap().get(&id).map(|o| o.name.clone())
}

/// Every open website and BMC console tab.
pub fn open_ids() -> Vec<u32> {
    OPEN.lock().unwrap().keys().copied().collect()
}

/// The open BMC console tabs.
pub fn consoles() -> Vec<u32> {
    OPEN.lock().unwrap().iter().filter(|(_, o)| o.kvm).map(|(&id, _)| id).collect()
}

/// What a website tab is called: its page's title, else the name it was opened with. Reads only
/// this table, so it may be asked while other locks are held (`listed` waits for the main thread).
pub fn title_of(id: u32) -> Option<String> {
    OPEN.lock().unwrap().get(&id).map(|o| if o.title.is_empty() { o.name.clone() } else { o.title.clone() })
}

/// The open website tabs, as automation lists tabs.
pub fn listed(handle: &AppHandle) -> Vec<(u32, serde_json::Value)> {
    // `url()` waits for the main thread, which may be waiting for this table (`web_place`): the lock
    // is let go before the views are asked.
    let open: Vec<_> = OPEN.lock().unwrap().iter().map(|(&id, o)| (id, o.kvm, o.name.clone(), o.title.clone())).collect();
    open.into_iter()
        .map(|(id, kvm, name, title)| {
            let url = handle.get_webview(&label(id)).and_then(|w| w.url().ok()).map(|u| u.to_string());
            let kind = if kvm { "kvm" } else { "browser" };
            (id, serde_json::json!({ "id": id, "name": name, "type": kind, "url": url, "title": title }))
        })
        .collect()
}

/// A BMC console tab's view; websites take no input or screenshots (only consoles have a screen).
fn console_view(handle: &AppHandle, id: u32) -> Res<tauri::Webview> {
    match console(id) {
        Some(true) => handle.get_webview(&label(id)).ok_or_else(|| format!("no tab {id}")),
        Some(false) => Err("that's a website tab: use web_read, web_click, web_fill, web_go and web_eval (which also scrolls)".into()),
        None => Err(format!("no tab {id}")),
    }
}

/// Remote desktop input for a BMC console tab (kvm.rs `input_script`).
pub fn console_input(handle: &AppHandle, id: u32, evs: &[Input]) -> Res<()> {
    console_view(handle, id)?.eval(crate::kvm::input_script(evs)).map_err(|e| e.to_string())
}

/// What a BMC console tab's screen shows now, in the console's own pixels.
pub async fn console_screenshot(handle: &AppHandle, id: u32) -> Res<Picture> {
    use base64::Engine;
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let tx = Mutex::new(Some(tx));
    console_view(handle, id)?
        .eval_with_callback(crate::kvm::screenshot_script(), move |r| {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(r);
            }
        })
        .map_err(|e| e.to_string())?;
    let answer = tokio::time::timeout(Duration::from_secs(10), rx).await.map_err(|_| "the console didn't answer")?;
    let url: String = serde_json::from_str(&answer.unwrap_or_default()).unwrap_or_default();
    let b64 = url
        .strip_prefix("data:image/png;base64,")
        .filter(|b| !b.is_empty())
        .ok_or("the console isn't showing yet (still signing in or connecting?)")?;
    let png = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string())?;
    let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png).map_err(|e| e.to_string())?.to_rgba8();
    Ok(Picture { w: img.width() as usize, h: img.height() as usize, px: img.into_raw() })
}

/// Who works in each website tab, for the hand the page draws (`AWAKE` `__xtmAgent`).
static WORKED_BY: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());

pub fn worked_by(id: u32, who: &str) {
    if OPEN.lock().unwrap().contains_key(&id) {
        WORKED_BY.lock().unwrap().insert(id, who.into());
    }
}

/// The script that has the page show the assistant's hand go to `el`, and waits till it's there.
fn hand(id: u32, typing: bool) -> String {
    let who = serde_json::to_string(WORKED_BY.lock().unwrap().get(&id).map_or("", String::as_str)).unwrap_or_default();
    format!("await window.__xtmAgent?.(el, {who}, {typing});")
}

// ---- Automating website tabs (automation.rs `web_*` tools) ----
//
// Scripts run in the page through the view itself, so an assistant drives a website tab without
// a browser of its own or its DevTools. Running script in a page is the point, and only the
// automation server's token holder can ask for it (Settings > MCP, off by default). Only
// website tabs: a BMC console's page holds the shared login it signed in with, and its tools stay
// screenshot, click and key. A script is spliced into the code the view runs rather than passed
// to the page's own `eval`, which a page's Content-Security-Policy may forbid.

/// A website tab's view, for the automation tools.
fn site_view(handle: &AppHandle, id: u32) -> Res<tauri::Webview> {
    match console(id) {
        Some(false) => handle.get_webview(&label(id)).ok_or_else(|| format!("no tab {id}")),
        Some(true) => Err("that's a BMC console tab: use screenshot, click and key".into()),
        None => Err(format!("tab {id} isn't a website tab")),
    }
}

/// `name` in `dir`, numbered (`a (1).txt`) if there is one already: a download overwrites nothing.
fn free_file(dir: &std::path::Path, name: &str) -> PathBuf {
    let mut path = dir.join(name);
    let mut i = 0;
    while path.exists() {
        i += 1;
        path = dir.join(crate::files::numbered(name, i, false));
    }
    path
}

/// Runs `script` in the view and gives back its value as the view reports it (JSON text).
async fn eval(view: &tauri::Webview, script: String) -> Res<String> {
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let tx = Mutex::new(Some(tx));
    view.eval_with_callback(script, move |r| {
        if let Some(tx) = tx.lock().unwrap().take() {
            let _ = tx.send(r);
        }
    })
    .map_err(|e| e.to_string())?;
    tokio::time::timeout(Duration::from_secs(5), rx).await.map_err(|_| "the page didn't answer".to_string()).map(Result::unwrap_or_default)
}

/// Waits until the tab's page has loaded (at most `limit`); false if it was still loading then.
async fn settle(id: u32, limit: Duration) -> bool {
    let start = std::time::Instant::now();
    loop {
        let loading = OPEN.lock().unwrap().get(&id).is_some_and(|o| o.loading);
        if !loading {
            return true;
        }
        if start.elapsed() > limit {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Runs a JavaScript function in a website tab's page and returns what it returns (an async one
/// is awaited), as JSON. A value JSON can't hold comes back as its text.
pub async fn page_run(handle: &AppHandle, id: u32, function: &str, limit: Duration) -> Res<serde_json::Value> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let view = site_view(handle, id)?;
    settle(id, Duration::from_secs(15)).await;
    // A script that doesn't parse takes the whole wrapper below with it, and no answer ever comes:
    // parsed by itself first. (A page whose policy forbids `new Function` says nothing here.)
    let source = serde_json::to_string(function).unwrap_or_default();
    let unparsed = eval(&view, format!(
        "(() => {{ try {{ new Function('return (' + {source} + '\\n)'); }} catch (e) {{ if (e instanceof SyntaxError) return e.message; }} return ''; }})()"
    ))
    .await?;
    if let Ok(why) = serde_json::from_str::<String>(&unparsed)
        && !why.is_empty()
    {
        return Err(format!("SyntaxError: {why}"));
    }
    // The answer waits in the page under a key of its own, fetched below: the views' own script
    // calls don't wait for a promise, and an async function is the usual kind.
    let key = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    eval(&view, format!(
        r#"(() => {{
  const put = (r) => {{ (window.__xtermium ||= {{}})[{key}] = r; }};
  const err = (e) => put({{ ok: false, e: String((e && e.message) || e) }});
  const safe = (v) => {{ if (v instanceof Element) return v.outerHTML.slice(0, 5000); try {{ return JSON.parse(JSON.stringify(v === undefined ? null : v)); }} catch {{ return String(v); }} }};
  try {{ const f = ({function}
  ); Promise.resolve(typeof f === 'function' ? f() : f).then((v) => put({{ ok: true, v: safe(v) }}), err); }} catch (e) {{ err(e); }}
}})()"#
    ))
    .await?;
    let fetch = format!(
        "(() => {{ const s = window.__xtermium, r = s && s[{key}]; if (!r) return ''; delete s[{key}]; return JSON.stringify(r); }})()"
    );
    let start = std::time::Instant::now();
    loop {
        // The view reports a string as JSON text: the answer is JSON inside JSON.
        let got: String = serde_json::from_str(&eval(&view, fetch.clone()).await?).unwrap_or_default();
        if !got.is_empty() {
            let r: serde_json::Value = serde_json::from_str(&got).map_err(|e| e.to_string())?;
            return if r["ok"] == true { Ok(r["v"].clone()) } else { Err(r["e"].as_str().unwrap_or("the script failed").to_string()) };
        }
        if start.elapsed() > limit {
            return Err("no answer from the page in time (did it go to another page?)".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The page's part of finding things: visible elements that take a click or text, each numbered
/// once (`data-xtermium-ref`, kept between reads), and their names as a person reads them.
const PAGE_HELPERS: &str = r#"
  const CLICKABLE = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[role=button],[role=link],[role=checkbox],[role=radio],[role=switch],[role=tab],[role=menuitem],[role=option],[role=combobox],[contenteditable=""],[contenteditable=true],[onclick]';
  const shown = (el) => { const r = el.getBoundingClientRect(), s = getComputedStyle(el); return (r.width > 0 || r.height > 0) && s.visibility !== 'hidden' && s.display !== 'none'; };
  const clean = (s) => String(s || '').replace(/\s+/g, ' ').trim().slice(0, 100);
  const nameOf = (el) => {
    const by = el.getAttribute('aria-labelledby'), lab = by && document.getElementById(by.split(' ')[0]);
    // A label around its field also holds the field's own text (a list's options): not part of the name.
    const wrap = el.labels && el.labels[0] && clean(el.labels[0].innerText).replace(clean(el.innerText), '').trim();
    return clean(el.getAttribute('aria-label') || (lab && lab.innerText) || wrap
      || (['submit', 'button', 'reset'].includes(el.type) && el.value) || el.innerText || el.placeholder || el.title || el.alt || el.name);
  };
  const refOf = (el) => { let r = el.getAttribute('data-xtermium-ref'); if (!r) { r = String((window.__xtermiumRef = (window.__xtermiumRef || 0) + 1)); el.setAttribute('data-xtermium-ref', r); } return +r; };
  const find = (target, text) => {
    if (typeof target === 'number') { const el = document.querySelector('[data-xtermium-ref="' + target + '"]'); if (!el) throw new Error('no element ' + target + ' on the page now: read it again'); return el; }
    if (target) { const el = document.querySelector(target); if (!el) throw new Error('nothing on the page matches ' + target); return el; }
    const want = String(text).toLowerCase(), all = [...document.querySelectorAll(CLICKABLE)].filter(shown);
    const el = all.find((e) => nameOf(e).toLowerCase() === want) || all.find((e) => nameOf(e).toLowerCase().includes(want));
    if (!el) throw new Error('nothing to click or fill is named "' + text + '"');
    return el;
  };
"#;

/// What a website tab shows: its address, title, text (at most `chars`) and the elements that take
/// a click or text, numbered for `page_click` and `page_fill`. Password fields' values are hidden.
pub async fn page_read(handle: &AppHandle, id: u32, chars: usize) -> Res<serde_json::Value> {
    let script = format!(
        r#"() => {{ {PAGE_HELPERS}
  const elements = [];
  for (const el of document.querySelectorAll(CLICKABLE)) {{
    if (elements.length >= 300) break;
    if (!shown(el)) continue;
    const tag = el.tagName.toLowerCase();
    const e = {{ ref: refOf(el), role: el.getAttribute('role') || (tag === 'input' ? el.type || 'text' : tag === 'a' ? 'link' : tag), name: nameOf(el) }};
    if (tag === 'a') e.href = el.href;
    if (['input', 'textarea', 'select'].includes(tag) && !['checkbox', 'radio', 'submit', 'button', 'reset'].includes(el.type))
      e.value = el.type === 'password' ? (el.value ? '(hidden)' : '') : tag === 'select' ? clean(el.selectedOptions[0] && el.selectedOptions[0].text) : String(el.value).slice(0, 200);
    if (el.type === 'checkbox' || el.type === 'radio') e.checked = el.checked;
    if (el.disabled) e.disabled = true;
    elements.push(e);
  }}
  const text = document.body ? document.body.innerText.replace(/\n{{3,}}/g, '\n\n') : '';
  return {{ url: location.href, title: document.title, text: text.slice(0, {chars}), truncated: text.length > {chars}, elements }};
}}"#
    );
    let mut page = page_run(handle, id, &script, Duration::from_secs(10)).await?;
    page["loading"] = serde_json::json!(OPEN.lock().unwrap().get(&id).is_some_and(|o| o.loading));
    Ok(page)
}

/// What `page_click` and `page_fill` act on: an element's number from `page_read`, a CSS selector,
/// or the text it's named by.
pub enum Target {
    Ref(u64),
    Selector(String),
    Named(String),
}

impl Target {
    /// The arguments of the page's `find`.
    fn js(&self) -> String {
        let s = |v: &str| serde_json::to_string(v).unwrap_or_default();
        match self {
            Target::Ref(n) => format!("{n}, null"),
            Target::Selector(sel) => format!("{}, null", s(sel)),
            Target::Named(text) => format!("null, {}", s(text)),
        }
    }
}

/// Clicks an element of a website tab's page (scrolled into view first), then waits for a page
/// the click opened to load.
pub async fn page_click(handle: &AppHandle, id: u32, target: &Target) -> Res<serde_json::Value> {
    let script = format!(
        r#"async () => {{ {PAGE_HELPERS}
  const el = find({});
  el.scrollIntoView({{ block: 'center', inline: 'center' }});
  {}
  const r = el.getBoundingClientRect(), at = {{ bubbles: true, cancelable: true, view: window, clientX: r.x + r.width / 2, clientY: r.y + r.height / 2, button: 0 }};
  // What a person's click sends, for pages that act on the press rather than the click (`go`).
  (window.__xtermium ||= {{}}).go = () => {{
    el.dispatchEvent(new PointerEvent('pointerdown', at)); el.dispatchEvent(new MouseEvent('mousedown', at));
    if (el.focus) el.focus();
    el.dispatchEvent(new PointerEvent('pointerup', at)); el.dispatchEvent(new MouseEvent('mouseup', at));
    el.click();
  }};
  return {{ clicked: nameOf(el) || el.tagName.toLowerCase() }};
}}"#,
        target.js(),
        hand(id, false)
    );
    let r = page_run(handle, id, &script, Duration::from_secs(10)).await?;
    go(handle, id).await?;
    Ok(r)
}

/// Has the page do what it prepared as `__xtermium.go`, a click or a form sent, and waits for a page that opens to load.
/// Apart from the script that finds the element: one that leaves the page takes its answer along.
async fn go(handle: &AppHandle, id: u32) -> Res<()> {
    let view = site_view(handle, id)?;
    let act = "(() => { const s = window.__xtermium, go = s && s.go; if (go) { delete s.go; go(); } return ''; })()";
    acting(id);
    // (No answer is what a page that left gives.)
    let _ = tokio::time::timeout(Duration::from_secs(5), eval(&view, act.into())).await;
    // Another page starts loading a moment later.
    tokio::time::sleep(Duration::from_millis(300)).await;
    settle(id, Duration::from_secs(15)).await;
    Ok(())
}

/// Puts `value` in a field of a website tab's page as typing would (the page sees input and change),
/// picks an option of a list, or ticks a box ("true"/"false"); `submit` sends the field's form, or
/// presses Enter in it.
pub async fn page_fill(handle: &AppHandle, id: u32, target: &Target, value: &str, submit: bool) -> Res<serde_json::Value> {
    let v = serde_json::to_string(value).unwrap_or_default();
    let script = format!(
        r#"async () => {{ {PAGE_HELPERS}
  const el = find({target}), v = {v};
  el.scrollIntoView({{ block: 'center' }});
  {hand}
  if (el.focus) el.focus();
  if (el.tagName === 'SELECT') {{
    const o = [...el.options].find((o) => o.value === v || o.text.trim() === v);
    if (!o) throw new Error('the list has no option ' + v + ': ' + [...el.options].map((o) => o.text.trim()).join(', '));
    el.value = o.value;
  }} else if (el.type === 'checkbox' || el.type === 'radio') {{
    const on = v === el.value || /^(true|yes|on|1|checked)$/i.test(v);
    if (!on && !/^(false|no|off|0|unchecked|)$/i.test(v)) throw new Error('a box takes "true" or "false", not ' + v);
    if (el.checked !== on) el.click();
  }} else if (el.isContentEditable) {{
    document.execCommand('selectAll'); document.execCommand('insertText', false, v);
  }} else if ('value' in el) {{
    // The element's own setter, so pages that watch the value (React and the like) see the change.
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    const set = Object.getOwnPropertyDescriptor(proto, 'value').set, old = el.value;
    set.call(el, v);
    // A date or number field empties itself on what it can't read: put back what was there.
    if (el.value === '' && v.replace(/[\r\n]/g, '') !== '') {{
      set.call(el, old);
      throw new Error('the ' + el.type + ' field takes no "' + v + '"' + (el.type === 'date' ? ': give it as 2027-02-03' : ''));
    }}
  }} else throw new Error('that element takes no text: ' + el.tagName.toLowerCase());
  el.dispatchEvent(new Event('input', {{ bubbles: true }})); el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  if ({submit}) (window.__xtermium ||= {{}}).go = () => {{
    if (el.form) el.form.requestSubmit ? el.form.requestSubmit() : el.form.submit();
    else for (const type of ['keydown', 'keypress', 'keyup']) el.dispatchEvent(new KeyboardEvent(type, {{ key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true }}));
  }};
  return {{ filled: nameOf(el) || el.tagName.toLowerCase() }};
}}"#,
        target = target.js(),
        hand = hand(id, true)
    );
    let r = page_run(handle, id, &script, Duration::from_secs(10)).await?;
    if submit {
        go(handle, id).await?;
    }
    Ok(r)
}

/// Goes to an address, back, forward or reloads, and waits for the page to load (at most 30 s).
pub async fn page_go(handle: &AppHandle, id: u32, to: &str) -> Res<serde_json::Value> {
    let view = site_view(handle, id)?;
    if let Some(o) = OPEN.lock().unwrap().get_mut(&id) {
        o.loading = true; // until the view says it has loaded
    }
    let r = match to {
        "back" => view.eval("history.back()"),
        "forward" => view.eval("history.forward()"),
        "reload" => view.reload(),
        url => view.navigate(address(url)?),
    };
    r.map_err(|e| e.to_string())?;
    let loaded = settle(id, Duration::from_secs(30)).await;
    // The view finishes loading its error page too: asked what it is on, which is `chrome-error:`
    // (WebView2) or `about:blank` with the error as its text (WebKitGTK).
    if loaded {
        let here = "() => [location.href, document.body ? document.body.innerText.slice(0, 300) : '']";
        if let Ok(seen) = page_run(handle, id, here, Duration::from_secs(5)).await
            && let (Some(at), Some(said)) = (seen[0].as_str(), seen[1].as_str())
            && (at.starts_with("chrome-error:") || at == "about:blank" && !said.trim().is_empty())
        {
            return Err(format!("{to} didn't load: {}", said.trim()));
        }
    }
    let url = view.url().map(|u| u.to_string()).unwrap_or_default();
    let title = OPEN.lock().unwrap().get(&id).map(|o| o.title.clone()).unwrap_or_default();
    Ok(serde_json::json!({ "url": url, "title": title, "loaded": loaded }))
}

/// A picture of a website tab's page as it shows now, through the view's own DevTools (WebView2).
/// ponytail: Windows only; WKWebView (takeSnapshot) and WebKitGTK (get_snapshot) have their own
/// calls, not reached through Tauri yet.
pub async fn page_screenshot(handle: &AppHandle, id: u32) -> Res<Picture> {
    let view = site_view(handle, id)?;
    settle(id, Duration::from_secs(15)).await;
    #[cfg(windows)]
    {
        use base64::Engine;
        // A hidden view draws nothing to capture: it's shown for the moment, outside the window's
        // client area so nothing on screen changes, and hidden again after.
        let hidden = !OPEN.lock().unwrap().get(&id).is_some_and(|o| o.shown);
        if hidden {
            view.set_position(PhysicalPosition::new(-30_000.0, -30_000.0)).and_then(|_| view.show()).map_err(|e| e.to_string())?;
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        let answer = devtools_shot(&view, r#"{"format":"png"}"#.into()).await;
        // Unless the tab came on screen meanwhile (web_place showed it where it belongs).
        if hidden && !OPEN.lock().unwrap().get(&id).is_some_and(|o| o.shown) {
            let _ = view.hide();
        }
        let json = answer?;
        let data: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        let png = base64::engine::general_purpose::STANDARD.decode(data["data"].as_str().unwrap_or_default()).map_err(|e| e.to_string())?;
        let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png).map_err(|e| e.to_string())?.to_rgba8();
        Ok(Picture { w: img.width() as usize, h: img.height() as usize, px: img.into_raw() })
    }
    #[cfg(not(windows))]
    {
        let _ = view;
        Err("screenshots of websites work on Windows only for now: use web_read for what the page says".into())
    }
}

/// DevTools' `Page.captureScreenshot` with `params`, as the JSON it answers (the picture is base64
/// under `data`). WebView2 only.
#[cfg(windows)]
async fn devtools_shot(view: &tauri::Webview, params: String) -> Res<String> {
    devtools(view, "Page.captureScreenshot", params).await
}

/// A DevTools protocol `method` with its `params` (JSON), as the JSON it answers. WebView2 only.
#[cfg(windows)]
async fn devtools(view: &tauri::Webview, method: &'static str, params: String) -> Res<String> {
    use windows::core::HSTRING;
    let (tx, rx) = tokio::sync::oneshot::channel::<Res<String>>();
    let shot = view.with_webview(move |w| {
        let done = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, json| {
            let _ = tx.send(hr.map(|()| json).map_err(|e| e.to_string()));
            Ok(())
        }));
        // SAFETY: with_webview runs on the view's thread with its controller alive; the
        // handler is kept by WebView2 until it has been called.
        unsafe {
            if let Ok(core) = w.controller().CoreWebView2() {
                let _ = core.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params.as_str()), &done);
            }
        }
    });
    let answer = match shot {
        Ok(()) => tokio::time::timeout(Duration::from_secs(10), rx).await.ok().and_then(Result::ok),
        Err(_) => None,
    };
    answer.ok_or("the page didn't answer")?
}

/// A website tab's page as a JPEG, for Terminal Co-op (coop.rs shares websites as pictures). None
/// while the tab isn't on screen: a hidden view draws nothing, and showing it off-screen every
/// quarter second, as `page_screenshot` does for one picture, would flicker and cost too much.
/// ponytail: a website tab that isn't in front shows viewers its last picture; capture it off-screen
/// when that bites.
#[cfg(windows)]
pub async fn page_jpeg(handle: &AppHandle, id: u32, quality: u8) -> Res<Option<Vec<u8>>> {
    use base64::Engine;
    let view = site_view(handle, id)?;
    if !OPEN.lock().unwrap().get(&id).is_some_and(|o| o.shown) {
        return Ok(None);
    }
    let json = devtools_shot(&view, format!(r#"{{"format":"jpeg","quality":{quality}}}"#)).await?;
    let data: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    let jpeg = base64::engine::general_purpose::STANDARD.decode(data["data"].as_str().unwrap_or_default()).map_err(|e| e.to_string())?;
    Ok(Some(jpeg))
}

/// A BMC console tab's screen as a JPEG at `quality`, for Terminal Co-op (coop.rs shares consoles as
/// pictures of their screen): None while the console isn't showing yet. The picture is read from
/// the console's own canvas, so it works on every platform, shown or not.
pub async fn console_jpeg(handle: &AppHandle, id: u32, quality: u8) -> Res<Option<Vec<u8>>> {
    use base64::Engine;
    let view = console_view(handle, id)?;
    let url: String = serde_json::from_str(&eval(&view, crate::kvm::jpeg_script(quality)).await?).unwrap_or_default();
    let Some(b64) = url.strip_prefix("data:image/jpeg;base64,").filter(|b| !b.is_empty()) else { return Ok(None) };
    Ok(Some(base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string())?))
}

/// Where the person's pointer is over a shared website or console tab, in its picture's pixels,
/// and the clicks since last asked (x, y, button): what the page's tracker saw (`AWAKE`).
#[derive(Deserialize, Default)]
pub struct Pointed {
    pub at: Option<(i32, i32)>,
    #[serde(default)]
    pub clicks: Vec<(i32, i32, u8)>,
}

/// The page's own pointer and clicks, mapped to the pixels of the picture viewers see: the whole
/// page in device pixels for a website, the console's canvas for a console (kvm.rs `pointer_script`).
const SITE_POINTER: &str = r#"(() => {
  const p = window.__xtmPtr, d = devicePixelRatio, clicks = (window.__xtmClicks ?? []).splice(0);
  const m = (x, y) => [Math.round(x * d), Math.round(y * d)];
  return { at: p ? m(p.x, p.y) : null, clicks: clicks.map((k) => [...m(k.x, k.y), k.button]) };
})()"#;

pub async fn pointer(handle: &AppHandle, id: u32) -> Res<Option<Pointed>> {
    let console = console(id).ok_or_else(|| format!("no tab {id}"))?;
    let view = handle.get_webview(&label(id)).ok_or_else(|| format!("no tab {id}"))?;
    let script = if console { crate::kvm::pointer_script() } else { SITE_POINTER.into() };
    Ok(serde_json::from_str(&eval(&view, script).await?).unwrap_or_default())
}

/// Someone's pointer or click over a shared tab, as the page draws it (`AWAKE` `__xtmMarks`): picture
/// pixels (negative: gone), the ring colour the UI resolved, who, and the clicks since last told.
#[derive(Deserialize, Serialize)]
pub struct Mark {
    id: String,
    x: i32,
    y: i32,
    color: String,
    name: String,
    initial: String,
    moving: bool,
    clicks: Vec<(i32, i32, u8)>,
}

/// Draws the ring's pointers and clicks over a shared website or console tab's page (the view is
/// native: nothing of the window's own can lie over it).
#[tauri::command]
pub fn web_marks(window: Window, id: u32, marks: Vec<Mark>) -> Res<()> {
    let console = console(id).ok_or_else(|| format!("no tab {id}"))?;
    let marks: Vec<Mark> = marks
        .into_iter()
        .map(|m| Mark {
            color: crate::clean::text(&m.color).chars().take(40).collect(),
            name: crate::clean::text(&m.name).chars().take(60).collect(),
            initial: m.initial.chars().take(2).collect(),
            ..m
        })
        .collect();
    let json = serde_json::to_string(&marks).map_err(|e| e.to_string())?;
    web(&window, id)?.eval(format!("window.__xtmMarks?.({json}, {console})")).map_err(|e| e.to_string())
}

/// What the ring member with control does in a shared website (coop.rs `SiteInput`).
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Act {
    Hands(Input),
    /// Their own clipboard's text, for where the caret is.
    Paste(String),
    /// What is selected, for their clipboard; cut, it goes from the page. Dropped unanswered: nothing.
    Copy { cut: bool, to: tokio::sync::oneshot::Sender<String> },
}

/// A ring member's keys, text, pointer and wheel for a shared website tab (coop.rs `drive`): through
/// the view's DevTools input domain, picture pixels (device pixels of the page) turned into the
/// page's CSS pixels. Modifier keys count as held for the events after them; the page's own
/// listeners see ordinary events. Their copy, cut and paste follow the key that means it, and are
/// the page's own work (`GUEST`): the owner's clipboard has no part in them. WebView2 only.
#[cfg(windows)]
pub async fn site_input(handle: &AppHandle, id: u32, act: Act) -> Res<()> {
    let view = site_view(handle, id)?;
    let ev = match act {
        Act::Hands(ev) => ev,
        Act::Paste(text) => {
            let json = serde_json::to_string(&text).map_err(|e| e.to_string())?;
            let did: Option<String> = serde_json::from_str(&eval(&view, format!("window.__xtmGuest?.('paste', {json})")).await?).unwrap_or_default();
            // The caret is in a frame of another site, which no script from here reaches: it is typed.
            if did.is_none() {
                devtools(&view, "Input.insertText", serde_json::json!({ "text": text }).to_string()).await?;
            }
            return Ok(());
        }
        Act::Copy { cut, to } => {
            let (what, most) = (if cut { "cut" } else { "copy" }, crate::coop::MAX_COPY);
            let got: Option<String> = serde_json::from_str(&eval(&view, format!("window.__xtmGuest?.('{what}', '', {most})")).await?).unwrap_or_default();
            let _ = to.send(got.unwrap_or_default());
            return Ok(());
        }
    };
    let since = DRIVE.lock().unwrap().get(&id).map_or(Duration::MAX, |d| d.measured.elapsed());
    if let Some(wait) = heard(&ev, since) {
        let said = tokio::time::timeout(wait, eval(&view, "[devicePixelRatio, window.__xtmGuest?.() ?? false]".into())).await;
        match said.unwrap_or_else(|_| Err("the page didn't answer".into())) {
            Ok(said) => {
                let (dpr, safe): (f64, bool) = serde_json::from_str(&said).unwrap_or((1.0, false));
                let mut all = DRIVE.lock().unwrap();
                let d = all.entry(id).or_default();
                (d.dpr, d.safe, d.measured) = (dpr.max(0.1), safe, std::time::Instant::now());
            }
            // What is held is let go whatever the page says.
            Err(_) if matches!(ev, Input::Release) => {}
            Err(e) => return Err(e),
        }
    }
    let calls = DRIVE.lock().unwrap().entry(id).or_default().event(ev);
    let mut done = Ok(());
    for (method, params) in calls {
        done = done.and(devtools(&view, method, params).await.map(|_| ()));
    }
    done
}

/// How long `ev` waits for the page to hear that a guest's is coming (`GUEST`), last told `since` ago;
/// None: it goes at once. The page hears it before each press, and now and then while the pointer
/// moves, so that frames of other sites have heard by the time of one. It hears it before everything
/// held is let go too, which may be a click long after the press, but a busy page holds that up for
/// a moment only.
#[cfg(windows)]
fn heard(ev: &Input, since: Duration) -> Option<Duration> {
    match ev {
        Input::Release => Some(Duration::from_secs(1)),
        Input::Key { down: true, .. } | Input::Button { .. } => Some(Duration::from_secs(5)),
        _ => (since > Duration::from_secs(2)).then_some(Duration::from_secs(5)),
    }
}

/// What a shared website's page has from the ring's input so far: the modifiers, buttons and keys held,
/// where the pointer is (CSS pixels), and the page's device pixel ratio as last measured, with
/// whether what has the keyboard leaves the clipboard to us (`GUEST`).
#[cfg(windows)]
struct Drive {
    modifiers: u32,
    buttons: u32,
    /// By DOM code, only those `key_of` knows: a viewer names them, so the list stays short.
    keys: Vec<String>,
    x: f64,
    y: f64,
    dpr: f64,
    safe: bool,
    measured: std::time::Instant,
}

#[cfg(windows)]
impl Default for Drive {
    fn default() -> Self {
        Drive { modifiers: 0, buttons: 0, keys: vec![], x: 0.0, y: 0.0, dpr: 1.0, safe: false, measured: std::time::Instant::now() - Duration::from_secs(60) }
    }
}

#[cfg(windows)]
static DRIVE: Mutex<BTreeMap<u32, Drive>> = Mutex::new(BTreeMap::new());

#[cfg(windows)]
impl Drive {
    /// The DevTools calls for `ev`: (method, params as JSON).
    fn event(&mut self, ev: Input) -> Vec<(&'static str, String)> {
        use serde_json::json;
        // Alt 1, Ctrl 2, Meta 4, Shift 8, as DevTools counts them.
        let modifier = |code: &str| match code {
            "AltLeft" | "AltRight" => 1,
            "ControlLeft" | "ControlRight" => 2,
            "MetaLeft" | "MetaRight" => 4,
            "ShiftLeft" | "ShiftRight" => 8,
            _ => 0,
        };
        match ev {
            Input::Move { x, y } => {
                (self.x, self.y) = (f64::from(x) / self.dpr, f64::from(y) / self.dpr);
                vec![("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": self.x, "y": self.y, "modifiers": self.modifiers, "buttons": self.buttons, "button": button_name(self.buttons) }).to_string())]
            }
            Input::Button { button, down, x, y } => {
                (self.x, self.y) = (f64::from(x) / self.dpr, f64::from(y) / self.dpr);
                vec![self.press(button, down)]
            }
            Input::Wheel { dx, dy } => vec![("Input.dispatchMouseEvent", json!({ "type": "mouseWheel", "x": self.x, "y": self.y, "deltaX": -dx * 100.0, "deltaY": -dy * 100.0, "modifiers": self.modifiers }).to_string())],
            Input::Key { code, down } => {
                let m = modifier(&code);
                self.modifiers = if down { self.modifiers | m } else { self.modifiers & !m };
                let (key, vk) = key_of(&code, self.modifiers & 8 != 0);
                // The page is in the owner's own browser view, whose editing chords would paste the
                // owner's clipboard into it, or replace it: Ctrl or Meta with C, V or X, Ctrl or
                // Shift with Insert, Shift with Delete. The view goes by the virtual key, and by the
                // name of the keys that do just that.
                let (ctrl, shift) = (self.modifiers & 6 != 0, self.modifiers & 8 != 0);
                let chord = ctrl && matches!(vk, 0x43 | 0x56 | 0x58) || (ctrl || shift) && vk == 0x2D || shift && vk == 0x2E;
                let clip = down && (chord || matches!(key.as_str(), "Copy" | "Cut" | "Paste"));
                if clip && !self.safe {
                    return vec![];
                }
                self.keys.retain(|k| *k != code);
                if down && vk != 0 {
                    self.keys.push(code.clone());
                }
                let mut press = json!({ "type": if down { "keyDown" } else { "keyUp" }, "code": code, "key": key, "windowsVirtualKeyCode": vk, "modifiers": self.modifiers });
                // The page gets the press, and the view does this instead of its own editing
                // command: a command that is always allowed and, with no value, changes nothing.
                if clip {
                    press["commands"] = json!(["defaultParagraphSeparator"]);
                }
                vec![("Input.dispatchKeyEvent", press.to_string())]
            }
            Input::Text { text, .. } => vec![("Input.insertText", json!({ "text": text }).to_string())],
            Input::Release => {
                let mut calls = vec![];
                for code in std::mem::take(&mut self.keys) {
                    calls.extend(self.event(Input::Key { code, down: false }));
                }
                for (button, bit) in (0..).zip(BUTTON_BITS) {
                    if self.buttons & bit != 0 {
                        calls.push(self.press(button, false));
                    }
                }
                self.modifiers = 0;
                calls
            }
            _ => vec![],
        }
    }

    /// Mouse `button` pressed or let go where the pointer is.
    fn press(&mut self, button: u8, down: bool) -> (&'static str, String) {
        let bit = BUTTON_BITS.get(usize::from(button)).copied().unwrap_or(0);
        self.buttons = if down { self.buttons | bit } else { self.buttons & !bit };
        let name = ["left", "middle", "right"].get(usize::from(button)).copied().unwrap_or("none");
        let kind = if down { "mousePressed" } else { "mouseReleased" };
        let params = serde_json::json!({ "type": kind, "x": self.x, "y": self.y, "button": name, "buttons": self.buttons, "clickCount": 1, "modifiers": self.modifiers });
        ("Input.dispatchMouseEvent", params.to_string())
    }
}

/// The bits of `buttons` for the left, middle and right button, as the DOM counts them.
#[cfg(windows)]
const BUTTON_BITS: [u32; 3] = [1, 4, 2];

/// The DevTools name of the one button held, for a move (none when several or none are).
#[cfg(windows)]
fn button_name(buttons: u32) -> &'static str {
    match buttons {
        1 => "left",
        2 => "right",
        4 => "middle",
        _ => "none",
    }
}

/// A DOM key code's `key` value on a US layout, and its Windows virtual key, which the page's event
/// needs for the keys that type nothing (Enter, arrows, Backspace, F-keys).
#[cfg(windows)]
fn key_of(code: &str, shift: bool) -> (String, u32) {
    if let Some(c) = code.strip_prefix("Key").filter(|c| c.len() == 1 && c.is_ascii()) {
        let letter = if shift { c.to_uppercase() } else { c.to_lowercase() };
        return (letter, u32::from(c.as_bytes()[0].to_ascii_uppercase()));
    }
    if let Some(d) = code.strip_prefix("Digit").filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit()) {
        let n = usize::from(d.as_bytes()[0] - b'0');
        return (if shift { ")!@#$%^&*("[n..=n].into() } else { d.into() }, 0x30 + n as u32);
    }
    if let Some(f) = code.strip_prefix('F').and_then(|f| f.parse::<u32>().ok()).filter(|f| (1..=24).contains(f)) {
        return (code.into(), 0x6F + f);
    }
    let (key, vk) = match code {
        "Enter" | "NumpadEnter" => ("Enter", 0x0D),
        "Tab" => ("Tab", 0x09),
        "Escape" => ("Escape", 0x1B),
        "Backspace" => ("Backspace", 0x08),
        "Space" => (" ", 0x20),
        "ArrowLeft" => ("ArrowLeft", 0x25),
        "ArrowUp" => ("ArrowUp", 0x26),
        "ArrowRight" => ("ArrowRight", 0x27),
        "ArrowDown" => ("ArrowDown", 0x28),
        "Home" => ("Home", 0x24),
        "End" => ("End", 0x23),
        "PageUp" => ("PageUp", 0x21),
        "PageDown" => ("PageDown", 0x22),
        "Insert" => ("Insert", 0x2D),
        "Delete" => ("Delete", 0x2E),
        "CapsLock" => ("CapsLock", 0x14),
        "ShiftLeft" | "ShiftRight" => ("Shift", 0x10),
        "ControlLeft" | "ControlRight" => ("Control", 0x11),
        "AltLeft" | "AltRight" => ("Alt", 0x12),
        "MetaLeft" | "MetaRight" => ("Meta", 0x5B),
        "Minus" => (if shift { "_" } else { "-" }, 0xBD),
        "Equal" => (if shift { "+" } else { "=" }, 0xBB),
        "Comma" => (if shift { "<" } else { "," }, 0xBC),
        "Period" => (if shift { ">" } else { "." }, 0xBE),
        "Slash" => (if shift { "?" } else { "/" }, 0xBF),
        "Backquote" => (if shift { "~" } else { "`" }, 0xC0),
        "BracketLeft" => (if shift { "{" } else { "[" }, 0xDB),
        "Backslash" => (if shift { "|" } else { "\\" }, 0xDC),
        "BracketRight" => (if shift { "}" } else { "]" }, 0xDD),
        "Quote" => (if shift { "\"" } else { "'" }, 0xDE),
        "Semicolon" => (if shift { ":" } else { ";" }, 0xBA),
        other => (other, 0),
    };
    (key.into(), vk)
}

#[cfg(not(windows))]
pub async fn site_input(_: &AppHandle, _: u32, _: Act) -> Res<()> {
    Err("Websites shared in a ring can be driven on Windows only.".into())
}

/// Closes a website tab's view. Async: a sync command runs in the main thread's message loop even while
/// `web_open` is adding another view there (WebView2 handles messages as it waits), and closing one needs
/// the lock that adding one holds, so the app hung. From another thread it waits its turn.
#[tauri::command]
pub async fn web_close(window: Window, id: u32) {
    WORKED_BY.lock().unwrap().remove(&id);
    #[cfg(windows)]
    CLICKS.lock().unwrap().remove(&id);
    crate::coop::forget(id);
    let temp = OPEN.lock().unwrap().remove(&id).is_some_and(|o| o.temp);
    if let Ok(w) = web(&window, id) {
        let _ = w.close();
    }
    GATEWAYS.lock().unwrap().remove(&id);
    if temp {
        forget_profile(id);
    }
}

/// Keeps a page from timing out while it sits there: now and then a mouse move the page's own idle
/// timer sees (dispatched on the document, so no console's screen gets it), and a quiet request
/// for the page, which keeps the server's session going. Hidden pages' timers run once a minute at
/// most, which is plenty.
const AWAKE: &str = r##"(() => {
  if (window.__xtmAwake || !location.protocol.startsWith("http")) return;
  window.__xtmAwake = true;
  setInterval(() => {
    document.dispatchEvent(new MouseEvent("mousemove", { bubbles: true }));
    if (window === window.top) fetch(location.href, { credentials: "include", cache: "no-store" }).catch(() => {});
  }, 4 * 60 * 1000);
  // For a ring (coop.rs): where the pointer is over the page and what was clicked, kept on the top
  // window in its viewport's CSS pixels (`pointer` reads them), and the others' pointers and
  // clicks drawn over the page (`web_marks`). The top page hooks every frame it can reach, now and
  // then: a frame made by script (a console's) gets no copy of this script.
  if (window !== window.top) return;
  const T = window;
  T.__xtmClicks = [];
  const wins = (w) => {
    const all = [w];
    try {
      for (const f of Array.from(w.frames)) all.push(...wins(f));
    } catch {}
    return all;
  };
  // Where a frame's viewport sits in the top one.
  const origin = (w) => {
    let [x, y, f] = [0, 0, w];
    try {
      while (f !== T) {
        const r = f.frameElement.getBoundingClientRect();
        [x, y, f] = [x + r.left, y + r.top, f.parent];
      }
    } catch {}
    return [x, y];
  };
  const hook = (w) => {
    const d = w.document;
    if (d.__xtmHooked) return;
    d.__xtmHooked = true;
    d.addEventListener("pointermove", (e) => {
      const [ox, oy] = origin(w);
      T.__xtmPtr = { x: e.clientX + ox, y: e.clientY + oy };
    }, true);
    d.addEventListener("pointerdown", (e) => {
      const [ox, oy] = origin(w);
      if (T.__xtmClicks.length < 32) T.__xtmClicks.push({ x: e.clientX + ox, y: e.clientY + oy, button: e.button });
    }, true);
    if (w === T) d.addEventListener("mouseout", (e) => e.relatedTarget || (T.__xtmPtr = null), true);
  };
  const sweep = () => {
    for (const w of wins(T)) {
      try {
        hook(w);
      } catch {}
    }
  };
  sweep();
  setInterval(sweep, 1000);
  // The others' marks: `marks` are {id, x, y, color, name, initial, moving, clicks: [[x, y, button]]}
  // in picture pixels (x < 0: gone); `console`: the picture is the console's canvas, else the page.
  // Styles go through the CSSOM: a page's CSP may refuse inline style attributes.
  const make = (tag, css) => {
    const el = document.createElement(tag);
    el.style.cssText = css;
    return el;
  };
  const layer = () => {
    let box = document.getElementById("xtm-marks");
    if (!box) {
      box = make("div", "position:fixed;inset:0;pointer-events:none;z-index:2147483647;font:12px system-ui,sans-serif");
      box.id = "xtm-marks";
      document.documentElement.append(box);
    }
    return box;
  };
  // An AI assistant's hand goes to what it is about to click or fill, and that is outlined: whoever
  // watches the page sees it coming. Resolves once it's there; at once when nobody can see it.
  let rest = 0;
  T.__xtmAgent = async (el, who, typing) => {
    if (document.hidden) return;
    const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
    const box = layer(), r = el.getBoundingClientRect(), C = "#ec6a6a";
    let hand = [...box.children].find((e) => e.dataset.id === "agent");
    if (!hand) {
      hand = make("div", "position:absolute;left:0;top:0;filter:drop-shadow(0 1px 2px rgba(0,0,0,.5))");
      hand.dataset.id = "agent";
      const NS = "http://www.w3.org/2000/svg", svg = document.createElementNS(NS, "svg"), p = document.createElementNS(NS, "path");
      for (const [k, v] of [["width", 21], ["height", 21], ["viewBox", "0 0 21 21"]]) svg.setAttribute(k, v);
      for (const [k, v] of [["d", "M2 2l6.2 16 2.5-6.6 6.6-2.5z"], ["fill", C], ["stroke", "#fff"], ["stroke-width", 1.5], ["stroke-linejoin", "round"]]) p.setAttribute(k, v);
      svg.style.cssText = "display:block;margin:-2px 0 0 -2px";
      svg.append(p);
      hand.append(svg, make("b", `position:absolute;left:16px;top:16px;padding:1px 5px;border-radius:3px;background:${C};color:#200a0a;font-weight:600;font-size:11.5px;white-space:nowrap`));
      hand.style.translate = `${innerWidth / 2}px ${innerHeight}px`;
      box.append(hand);
      hand.getBoundingClientRect();
    }
    hand.lastChild.textContent = who + (typing ? " …" : "");
    hand.style.transition = still ? "none" : "translate 260ms cubic-bezier(0.16, 1, 0.3, 1), opacity 160ms";
    hand.style.opacity = 1;
    hand.style.translate = `${r.left + r.width / 2}px ${r.top + r.height / 2}px`;
    const ring = make("i", `position:absolute;left:${r.left - 3}px;top:${r.top - 3}px;width:${r.width + 6}px;height:${r.height + 6}px;box-sizing:border-box;border:2px solid ${C};border-radius:5px`);
    box.append(ring);
    ring.animate([{ opacity: 1 }, { opacity: 1, offset: 0.6 }, { opacity: 0 }], { duration: typing ? 1600 : 900 }).onfinish = () => ring.remove();
    clearTimeout(rest);
    rest = setTimeout(() => (hand.style.opacity = 0), 4000);
    if (!still) await new Promise((done) => setTimeout(done, 280));
  };
  T.__xtmMarks = (marks, console) => {
    const box = layer();
    let to = (x, y) => [x / devicePixelRatio, y / devicePixelRatio];
    if (console) {
      let c = null;
      for (const w of wins(T)) {
        try {
          for (const k of w.document.querySelectorAll("canvas")) if (!c || k.width * k.height > c.width * c.height) c = k;
        } catch {}
      }
      if (!c) return;
      const r = c.getBoundingClientRect(), [ox, oy] = origin(c.ownerDocument.defaultView);
      to = (x, y) => [ox + r.left + (x * r.width) / c.width, oy + r.top + (y * r.height) / c.height];
    }
    const seen = new Set();
    for (const m of marks) {
      seen.add(m.id);
      let el = [...box.children].find((e) => e.dataset.id === m.id);
      if (!el) {
        el = make("div", "position:absolute;left:0;top:0;transition:translate 80ms linear");
        el.dataset.id = m.id;
        el.append(make("i", "display:block;width:8px;height:8px;border:2px solid;border-radius:50%;box-sizing:content-box;outline:1px solid rgba(0,0,0,.5)"));
        el.append(make("b", "position:absolute;left:8px;top:8px;display:grid;place-items:center;min-width:13px;height:13px;padding:0 3px;border-radius:7px;color:#fff;font-weight:700;font-size:9px;line-height:1;white-space:nowrap;outline:1px solid rgba(0,0,0,.5)"));
        box.append(el);
      }
      const [x, y] = to(m.x, m.y);
      el.style.translate = `${x}px ${y}px`;
      el.style.display = m.x < 0 || m.y < 0 ? "none" : "";
      el.firstChild.style.borderColor = m.color;
      el.lastChild.style.background = m.color;
      el.lastChild.textContent = m.moving ? m.name : m.initial;
      for (const k of m.clicks ?? []) {
        const [cx, cy] = to(k[0], k[1]);
        const ring = make("i", `position:absolute;left:${cx}px;top:${cy}px;width:0;height:0;border:2px ${k[2] ? "dashed" : "solid"} ${m.color};border-radius:50%;translate:-50% -50%;box-sizing:content-box`);
        box.append(ring);
        ring.animate([{ width: "0px", height: "0px", opacity: 1 }, { width: "34px", height: "34px", opacity: 0 }], { duration: 700, easing: "ease-out" }).onfinish = () => ring.remove();
      }
    }
    for (const el of [...box.children]) if (el.dataset.id && el.dataset.id !== "agent" && !seen.has(el.dataset.id)) el.remove();
  };
})();"##;

/// A website's side of a guest's copy and paste (`site_input`), in every frame and before the page's
/// own scripts, since a page can keep the browser's functions for later. `__xtmGuest()` says that a
/// guest is about to press something. For as long as that press counts as the person's (5 s in
/// Chromium; `site_input` may say it 2 s early), scripts get nothing from the computer's clipboard
/// and put nothing on it: a Copy button, or a page that answers the press, would use the owner's.
/// The owner's own Ctrl+C and Ctrl+V go on working. It answers whether a copy or paste key may go to
/// what has the keyboard: a PDF copies by itself, past all of this, and a frame that doesn't answer
/// may be one.
///
/// `__xtmGuest(what, text, most)` does a copy, cut or paste as the browser would, but with the guest's
/// text: the page's own handler comes first, then the default. The answer is the text copied (one
/// character past `most` when there is more), or null when the caret is in a frame of another site.
/// ponytail: a page written to get round it can, by way of a frame it makes at that moment.
const GUEST: &str = r##"(() => {
  const clock = performance, now = clock.now;
  const hold = (w) => {
    if (w.__xtmGuest) return;
    let [until, pressed, spared] = [0, null, false];
    // Every frame of this page that said it is here: `w[i]` leaves out those in a web component.
    const here = new Set();
    // Frames of other sites, and what each answered since it was last asked.
    const others = new WeakMap();
    const guest = () => now.call(clock) < until;
    for (const name of ["read", "readText", "write", "writeText"]) {
      const proto = w.Clipboard?.prototype;
      if (proto?.[name])
        proto[name] = new Proxy(proto[name], {
          apply: (f, self, args) => (guest() ? w.Promise.reject(new w.DOMException("Not while a guest drives this page.", "NotAllowedError")) : Reflect.apply(f, self, args)),
        });
    }
    const exec = w.Document.prototype.execCommand;
    w.Document.prototype.execCommand = new Proxy(exec, {
      apply: (f, self, [name, ...rest]) => {
        name = String(name);
        return !(guest() && /^(copy|cut|paste)/i.test(name)) && Reflect.apply(f, self, [name, ...rest]);
      },
    });
    const focused = () => {
      let el = w.document.activeElement ?? w.document.body;
      while (el?.shadowRoot?.activeElement) el = el.shadowRoot.activeElement;
      return el;
    };
    // What frame `f` has of this, held too, or null when it is of another site.
    const inside = (f) => {
      try {
        hold(f);
        return f.__xtmGuest;
      } catch {
        return null;
      }
    };
    const coming = () => {
      until = now.call(clock) + 8000;
      const el = focused(), framed = /^I?FRAME$/.test(el?.tagName);
      let safe = !framed && w.document.contentType !== "application/pdf" && !/^(EMBED|OBJECT)$/.test(el?.tagName);
      for (const f of here) if (f.closed) here.delete(f);
      const listed = Array.from({ length: w.length }, (_, i) => w[i]);
      for (const f of new Set([...listed, ...here])) {
        const own = inside(f);
        const said = own ? own() : others.get(f);
        if (!own) {
          // An answer counts once: the frame may show a PDF by the next press.
          others.delete(f);
          f.postMessage("xtm-guest", "*");
        }
        if (framed && el.contentWindow === f) safe = said === true;
        // A closed web component doesn't say that the keyboard is in its frame.
        else if (!framed && said !== true && !listed.includes(f)) safe = false;
      }
      return safe;
    };
    w.addEventListener(
      "keydown",
      (e) => {
        pressed = e;
        if (spared && e.code === "KeyC") e.stopImmediatePropagation();
      },
      true,
    );
    w.addEventListener("keyup", () => (spared = false), true);
    w.addEventListener(
      "message",
      (e) => {
        // (Every website's messages come by here: what isn't a string is not turned into one.)
        if (typeof e.data !== "string" || !/^xtm-(here|guest|safe|unsafe)$/.test(e.data)) return;
        e.stopImmediatePropagation();
        const from = e.source;
        if (e.data === "xtm-guest") {
          // Only from the page around this one: an advert can't keep the page from the clipboard.
          if (from !== w && from === w.parent) from.postMessage(coming() ? "xtm-safe" : "xtm-unsafe", "*");
        } else if (from && from !== w && from.parent === w) {
          if (e.data === "xtm-here") (here.add(from), others.delete(from));
          else others.set(from, e.data === "xtm-safe");
        }
      },
      true,
    );
    const clip = (what, text, most) => {
      // A copy comes before its key, and the page's own handler runs here.
      until = now.call(clock) + 8000;
      const el = focused(), paste = what === "paste";
      if (/^I?FRAME$/.test(el?.tagName)) return inside(el.contentWindow)?.(what, text, most) ?? null;
      // The page took the key for itself (a web terminal's Ctrl+V): the browser does nothing more then.
      if (what !== "copy" && pressed?.defaultPrevented) return "";
      if (!paste && el?.type === "password") return "";
      const data = new w.DataTransfer();
      if (paste) data.setData("text/plain", text);
      const took = !(el ?? w.document).dispatchEvent(new w.ClipboardEvent(what, { clipboardData: data, bubbles: true, cancelable: true, composed: true }));
      if (!paste) text = took ? data.getData("text/plain") : String(w.getSelection());
      // The page copied what it draws as selected by itself, as a web terminal does: the C of this
      // copy would clear that and interrupt the program, so the page doesn't hear it.
      spared = what === "copy" && took && !!text && el?.tagName === "TEXTAREA" && el.selectionStart === el.selectionEnd;
      // (What is too long to copy whole stays in the page.)
      if (took || what === "copy" || (!paste && new TextEncoder().encode(text).length > most)) return paste ? "" : text.slice(0, most + 1);
      // Pages that type for themselves (a web terminal) tell a paste from typing by the name of its event.
      const named = (e) => Object.defineProperty(e, "inputType", { value: paste ? "insertFromPaste" : "deleteByCut" });
      const does = (name, value) => Reflect.apply(exec, w.document, [name, false, value]);
      for (const t of ["beforeinput", "input"]) w.addEventListener(t, named, true);
      try {
        if (!paste) does("delete");
        else {
          text = text.replace(/\r\n?/g, "\n");
          // Several lines go in as HTML: as text each is an edit of its own, half a minute for some thousands.
          let html = text.replace(/[&<]/g, (c) => `&#${c.charCodeAt(0)};`);
          if (el?.tagName !== "TEXTAREA") html = html.replace(/\n/g, "<br>").replace(/\t/g, "    ").replace(/ (?= )/g, "&nbsp;");
          let done = false;
          try {
            done = text.includes("\n") && el?.tagName !== "INPUT" && does("insertHTML", html);
          } catch {} // (a page that takes no HTML as text)
          if (!done) does("insertText", text);
        }
      } finally {
        for (const t of ["beforeinput", "input"]) w.removeEventListener(t, named, true);
      }
      return paste ? "" : text;
    };
    Object.defineProperty(w, "__xtmGuest", { value: (what, text, most) => (what ? clip(what, text, most) : coming()) });
  };
  hold(window);
  if (window.parent !== window) window.parent.postMessage("xtm-here", "*");
})();"##;

// ---- website sessions' own profiles: <data folder>/websites/<profile> ----

fn sites() -> PathBuf {
    crate::config::dir().join("websites")
}

/// A website session's profile folder, kept between runs.
fn site(profile: &str) -> PathBuf {
    sites().join(profile)
}

/// Removes the profiles of website sessions that are gone (`keep`: every saved one's), once the
/// sessions are loaded; at start, while no website tab has its profile open. Which ones is settled at
/// once, so one made later is safe; deleting them, thousands of files each, doesn't hold the window up.
pub fn sweep_sites(keep: &std::collections::HashSet<String>) {
    let gone: Vec<_> = std::fs::read_dir(sites()).into_iter().flatten().flatten().filter(|d| !keep.contains(d.file_name().to_string_lossy().as_ref())).map(|d| d.path()).collect();
    if !gone.is_empty() {
        std::thread::spawn(move || gone.iter().for_each(|d| drop(std::fs::remove_dir_all(d))));
    }
}

/// A profile for one tab only (gateway and BMC console tabs), in this run's passing data
/// (config.rs `temp`, swept at the next start when this run ended without deleting it).
fn profile(id: u32) -> Option<PathBuf> {
    Some(crate::config::temp()?.join("web").join(id.to_string()))
}

/// Deletes a closed tab's profile once its browser has let go of the files (it lingers a few
/// seconds after its last view closes); whatever's still held then goes at the next start.
fn forget_profile(id: u32) {
    let Some(dir) = profile(id) else { return };
    std::thread::spawn(move || {
        for _ in 0..30 {
            std::thread::sleep(Duration::from_secs(2));
            if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
                return;
            }
        }
    });
}

/// What WebView2's browser is started with for a website behind an SSH gateway: wry's own arguments, the
/// gateway's SOCKS port as the proxy, and no exception to it.
#[cfg(any(windows, test))]
fn gateway_args(port: u16) -> String {
    format!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required \
         --proxy-server=socks5://127.0.0.1:{port} --proxy-bypass-list=<-loopback>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing goes past the gateway, this computer's own addresses included.
    #[test]
    fn a_gateway_takes_every_address() {
        let args = gateway_args(4242);
        assert!(args.contains(" --proxy-server=socks5://127.0.0.1:4242 ") && args.ends_with(" --proxy-bypass-list=<-loopback>"), "{args}");
    }

    /// Website keys are named as the UI names shortcuts (no modifier is held during tests).
    #[cfg(windows)]
    #[test]
    fn website_keys_named_like_shortcuts() {
        assert_eq!(chord(0x25).as_deref(), Some("ArrowLeft"));
        assert_eq!(chord(0x75).as_deref(), Some("F6"));
        assert_eq!(chord(0x50).as_deref(), Some("P"));
        assert_eq!(chord(0xBC).as_deref(), Some(","));
        assert_eq!(chord(0x5B), None, "the Windows key alone");
    }

    /// A ring member's keys and mouse for a shared website become the page's own events: picture
    /// pixels turned into CSS pixels, buttons and modifiers remembered for the events after.
    #[cfg(windows)]
    #[test]
    fn ring_input_becomes_page_events() {
        assert_eq!(key_of("KeyA", false), ("a".into(), 0x41));
        assert_eq!(key_of("KeyA", true), ("A".into(), 0x41));
        assert_eq!(key_of("Digit1", true), ("!".into(), 0x31));
        assert_eq!(key_of("Enter", false), ("Enter".into(), 0x0D));
        assert_eq!(key_of("F5", false), ("F5".into(), 0x74));
        let mut d = Drive { dpr: 2.0, ..Default::default() };
        let (m, p) = d.event(Input::Button { button: 0, down: true, x: 200, y: 100 }).remove(0);
        assert_eq!(m, "Input.dispatchMouseEvent");
        let p: serde_json::Value = serde_json::from_str(&p).unwrap();
        assert_eq!((p["type"].as_str(), p["x"].as_f64(), p["y"].as_f64(), p["button"].as_str(), p["buttons"].as_u64()), (Some("mousePressed"), Some(100.0), Some(50.0), Some("left"), Some(1)));
        d.event(Input::Key { code: "ShiftLeft".into(), down: true });
        let (_, p) = d.event(Input::Key { code: "KeyB".into(), down: true }).remove(0);
        let p: serde_json::Value = serde_json::from_str(&p).unwrap();
        assert_eq!((p["key"].as_str(), p["modifiers"].as_u64()), (Some("B"), Some(8)));
        assert!(d.event(Input::Paste).is_empty());
        assert_eq!(d.event(Input::Text { text: "é".into(), key: None })[0].0, "Input.insertText");
        // Whoever held them lost control: the page hears of every key and button let go, once.
        let mut up = || -> Vec<String> {
            let of = |p: &str| serde_json::from_str::<serde_json::Value>(p).unwrap();
            let word = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
            d.event(Input::Release).iter().map(|(_, p)| of(p)).map(|v| format!("{} {}{}", word(&v, "type"), word(&v, "code"), word(&v, "button"))).collect()
        };
        assert_eq!(up(), ["keyUp ShiftLeft", "keyUp KeyB", "mouseReleased left"]);
        assert!(up().is_empty());
        assert_eq!((d.modifiers, d.buttons), (0, 0));
    }

    /// Nothing a ring member presses in a shared website reaches the owner's clipboard: the page
    /// gets the copy, cut and paste keys, the view's own command for them is replaced, and a PDF,
    /// which copies by itself, gets none of them.
    #[cfg(windows)]
    #[test]
    fn ring_keys_leave_the_clipboard_alone() {
        let key = |code: &str, down| Input::Key { code: code.into(), down };
        let harmless = |calls: Vec<(&str, String)>| calls.len() == 1 && calls[0].1.contains(r#""commands":["defaultParagraphSeparator"]"#);
        for (held, codes) in [
            ("", &["Copy", "Cut", "Paste"][..]),
            ("ControlLeft", &["KeyC", "KeyV", "Keyv", "KeyX", "Insert"]),
            ("MetaRight", &["KeyV"]),
            ("ShiftLeft", &["Insert", "Delete"]),
        ] {
            let mut d = Drive { safe: true, ..Default::default() };
            d.event(key(held, true));
            for code in codes {
                assert!(harmless(d.event(key(code, true))), "{held} + {code}");
                d.safe = false;
                assert!(d.event(key(code, true)).is_empty(), "{held} + {code} in a PDF");
                d.safe = true;
            }
        }
        let mut d = Drive::default();
        let plain = |calls: Vec<(&str, String)>| calls.len() == 1 && !calls[0].1.contains("commands");
        assert!(plain(d.event(key("KeyV", true))) && plain(d.event(key("Delete", true))), "the keys by themselves");
        d.event(key("ControlLeft", true));
        assert!(plain(d.event(key("KeyA", true))), "other chords");
    }

    /// The page hears of everything a guest does that may be a click or a press, and of letting go
    /// after a long hold among them, which a busy page doesn't hold up for long.
    #[cfg(windows)]
    #[test]
    fn a_page_hears_before_a_guest_presses_or_lets_go() {
        let just = Duration::from_millis(1);
        let wait = |ev: Input, since| heard(&ev, since).map(|w| w.as_secs());
        assert_eq!(wait(Input::Release, just), Some(1));
        assert_eq!(wait(Input::Button { button: 0, down: false, x: 1, y: 1 }, just), Some(5));
        assert_eq!(wait(Input::Key { code: "Space".into(), down: true }, just), Some(5));
        assert_eq!((wait(Input::Move { x: 1, y: 1 }, just), wait(Input::Move { x: 1, y: 1 }, Duration::from_secs(3))), (None, Some(5)));
        assert_eq!(wait(Input::Key { code: "Space".into(), down: false }, Duration::from_secs(9)), Some(5));
    }

    /// A window the page asks for after an assistant's click opens as after a person's, for a
    /// moment and from that tab only.
    #[test]
    fn an_assistants_click_opens_its_window() {
        let session: Session = serde_json::from_value(
            serde_json::json!({ "name": "site", "kind": { "type": "browser", "url": "https://a.test" } }),
        )
        .unwrap();
        let (id, other) = (u32::MAX, u32::MAX - 1);
        for id in [id, other] {
            let session = session.clone();
            OPEN.lock().unwrap().insert(
                id,
                Opened {
                    name: String::new(),
                    session,
                    kvm: false,
                    title: String::new(),
                    profile: String::new(),
                    proxied: false,
                    temp: false,
                    loading: false,
                    shown: false,
                    acted: None,
                },
            );
        }
        let url = Url::parse("https://a.test/new").unwrap();
        let unasked = told(id, &url);
        assert_eq!(clicked(id, &url), unasked);
        acting(id);
        assert_eq!((clicked(id, &url), clicked(other, &url)), (Some(true), unasked));
        OPEN.lock().unwrap().get_mut(&id).unwrap().acted = std::time::Instant::now().checked_sub(ACTED);
        assert_eq!(clicked(id, &url), unasked, "long after it");
        OPEN.lock().unwrap().retain(|i, _| *i != id && *i != other);
    }
}
