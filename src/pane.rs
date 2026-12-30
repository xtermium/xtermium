//! A remote desktop's big frames for the window showing it, through memory this process and the page
//! both see (WebView2's shared buffers, Windows): one copy, where a message is deflated, carried over
//! and inflated (rdp.rs `frame_msg`). `Pane::put` says no when it can't, and the frame goes as a message:
//! on other systems, with an old WebView2, before the page has the buffers, or while it still reads them.
//!
//! The page gets `[MSG_SHARED][token: u32]`, takes the buffers of that token (`sharedbufferreceived`,
//! ui/lib/shared.ts) and answers with the command `rdp_shared`; from then on a frame is
//! `[MSG_FRAME_SHARED][token: u32][slot][length: u32]`. A slot starts with a word that is 1 from when
//! its frame is written here until the page has drawn it.

use tauri::Webview;
#[cfg(windows)]
use {
    std::sync::atomic::{AtomicU32, Ordering},
    std::sync::{Arc, Mutex},
};

/// The window's desktop may use the buffers of this token once it has them.
#[cfg(windows)]
const MSG_SHARED: u8 = 9;
/// A frame's changed areas are in one of them.
#[cfg(windows)]
const MSG_FRAME_SHARED: u8 = 10;

/// Buffers for one window: the helper keeps two frames in flight, and one may be a late one's.
#[cfg(windows)]
const SLOTS: usize = 3;
/// Before the areas: the word that says whose turn it is, and padding.
#[cfg(windows)]
const HEAD: usize = 8;
/// Room for the areas' own positions beside the pixels of the whole desktop.
#[cfg(windows)]
const ROOM: usize = 64 << 10;

/// Where one tab's frames go in the window showing it.
pub struct Pane {
    #[cfg(windows)]
    view: Option<Webview>,
    #[cfg(windows)]
    slots: Arc<Mutex<Slots>>,
}

#[cfg(windows)]
#[derive(Default)]
struct Slots {
    token: u32,
    /// Bytes each holds, `HEAD` left out.
    size: usize,
    /// The page has them.
    ready: bool,
    each: Vec<Slot>,
    app: Option<tauri::AppHandle>,
}

#[cfg(windows)]
struct Slot {
    at: *mut u8,
    buffer: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2SharedBuffer,
}

// SAFETY: the memory is plain bytes, written under the lock of `Slots`; the COM object is made and let
// go of on the main thread alone (`make`, `Slots::clear`).
#[cfg(windows)]
unsafe impl Send for Slot {}

#[cfg(windows)]
impl Slots {
    /// Lets go of the buffers, on the main thread as they were made there.
    fn clear(&mut self) {
        self.ready = false;
        let old = std::mem::take(&mut self.each);
        if let (Some(app), false) = (&self.app, old.is_empty()) {
            let _ = app.run_on_main_thread(move || {
                for s in old {
                    // SAFETY: our own buffer, which nothing writes to any more; the page's view of it stays valid.
                    let _ = unsafe { s.buffer.Close() };
                }
            });
        }
    }
}

#[cfg(windows)]
impl Drop for Slots {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Pane {
    #[cfg_attr(not(windows), allow(unused_variables))]
    pub fn new(view: Option<Webview>) -> Self {
        Self {
            #[cfg(windows)]
            view,
            #[cfg(windows)]
            slots: Default::default(),
        }
    }

    /// The desktop is `width` × `height` now: buffers that hold it are made, and the page is told by the message
    /// returned. None if there are none to be had, or those there are will do.
    #[cfg(windows)]
    pub fn fit(&self, width: usize, height: usize) -> Option<Vec<u8>> {
        static TOKEN: AtomicU32 = AtomicU32::new(0);
        use tauri::Manager as _;
        let view = self.view.as_ref()?;
        let size = width * height * 4 + ROOM;
        let mut s = self.slots.lock().unwrap();
        // (A desktop much smaller than before gives the memory back.)
        if size <= s.size && s.size <= size * 4 {
            return None;
        }
        s.clear();
        (s.token, s.size, s.app) = (TOKEN.fetch_add(1, Ordering::Relaxed) + 1, size, Some(view.app_handle().clone()));
        let (token, slots) = (s.token, self.slots.clone());
        drop(s);
        view.with_webview(move |w| {
            // None on a WebView2 older than shared buffers (2023): frames go as messages.
            if let Ok(each) = make(&w, token, size) {
                let mut s = slots.lock().unwrap();
                if s.token == token {
                    s.each = each;
                }
            }
        })
        .ok()?;
        Some([&[MSG_SHARED][..], &token.to_le_bytes()].concat())
    }

    #[cfg(not(windows))]
    pub fn fit(&self, _: usize, _: usize) -> Option<Vec<u8>> {
        None
    }

    /// The page has the buffers of `token` (the command `rdp_shared`).
    #[cfg_attr(not(windows), allow(unused_variables))]
    pub fn ready(&self, token: u32) {
        #[cfg(windows)]
        {
            let mut s = self.slots.lock().unwrap();
            s.ready |= s.token == token && !s.each.is_empty();
        }
    }

    /// Frames can go through memory now.
    pub fn usable(&self) -> bool {
        #[cfg(windows)]
        return self.slots.lock().unwrap().ready;
        #[cfg(not(windows))]
        false
    }

    /// Puts a frame's changed areas where the page sees them: the message that says where, or None
    /// (it goes as a message whole).
    #[cfg(windows)]
    pub fn put(&self, areas: &[u8]) -> Option<Vec<u8>> {
        let s = self.slots.lock().unwrap();
        if !s.ready || areas.len() > s.size {
            return None;
        }
        // SAFETY: each buffer is `HEAD + size` bytes, aligned to a page, and stays until `clear`, which needs this lock.
        let turn = |slot: &Slot| unsafe { AtomicU32::from_ptr(slot.at.cast()) };
        let (i, slot) = s.each.iter().enumerate().find(|(_, slot)| turn(slot).load(Ordering::Acquire) == 0)?;
        // SAFETY: as above, `areas` fits, and the page doesn't read a slot whose turn is ours.
        unsafe { std::ptr::copy_nonoverlapping(areas.as_ptr(), slot.at.add(HEAD), areas.len()) };
        turn(slot).store(1, Ordering::Release);
        let mut m = vec![MSG_FRAME_SHARED];
        m.extend_from_slice(&s.token.to_le_bytes());
        m.push(i as u8);
        m.extend_from_slice(&(areas.len() as u32).to_le_bytes());
        Some(m)
    }

    #[cfg(not(windows))]
    pub fn put(&self, _: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

/// The buffers, handed to the page of `w` as they're made. On the main thread.
#[cfg(windows)]
fn make(w: &tauri::webview::PlatformWebview, token: u32, size: usize) -> windows::core::Result<Vec<Slot>> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE, ICoreWebView2_17, ICoreWebView2Environment12};
    use windows::core::{HSTRING, Interface};
    // SAFETY: the view's own objects, used on their thread.
    unsafe {
        let core = w.controller().CoreWebView2()?.cast::<ICoreWebView2_17>()?;
        let environment = w.environment().cast::<ICoreWebView2Environment12>()?;
        (0..SLOTS)
            .map(|slot| {
                let buffer = environment.CreateSharedBuffer((HEAD + size) as u64)?;
                let mut at = std::ptr::null_mut();
                buffer.Buffer(&mut at)?;
                let about = HSTRING::from(format!(r#"{{"desktop":{token},"slot":{slot}}}"#));
                core.PostSharedBufferToScript(&buffer, COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE, &about)?;
                Ok(Slot { at, buffer })
            })
            .collect()
    }
}
