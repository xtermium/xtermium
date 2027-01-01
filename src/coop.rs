//! Terminal Co-op: up to nine people share tabs, the owner and eight more. The sync server only brings them together
//! (docs/api.md "Co-op rings": a passcode, the owner's yes, each person's address); the tabs
//! themselves travel between the apps over iroh, QUIC with hole punching and our own relay, end to
//! end encrypted between the two NodeIds (the owner's side accepts only NodeIds the server lists as
//! approved). Nothing here uses n0's relays or discovery: peers learn each other's address only from
//! the server, and the relay is `XTERMIUM_COOP_RELAY` or `https://relay.xtermium.com`.
//!
//! The ring is a star. The owner shares tabs and every viewer connects to the owner, on one QUIC
//! bi-stream for control (Hello, shares, resizes, cursors, the viewers' input) and one uni-stream
//! per shared tab for its frames, the bytes the tab's own window gets (`Tab::share`; a terminal's
//! leave out the owner's selection, drawn like everyone's from `Msg::Selected`). A viewer's backend (`Remote`)
//! hands them unchanged to a Tauri channel, so `Terminal.svelte` and
//! `Rdp.svelte` draw them with the decoders they have. The UI hears about everything through one
//! `coop` event (`Payload`), at most 20 times a second.
//!
//! Reaching your own computer rides on the same star (`reach` further down): a computer with
//! Settings › Account and sync › "Let your other computers reach this one" stands by as the owner of
//! a ring of its own, and another computer of the same account opens every tab it runs. Nobody
//! approves that by hand, so both ends prove they hold the account's data key (`prove`), which the
//! server never has.
//!
//! ponytail: one ring per run at a time, and a viewer sees the owner's tabs at the owner's size
//! (letterboxed); frames are not compressed in transit (an RDP picture is raw RGBA; compress it if
//! a slow link makes the ring lag, a lagging viewer is resynced meanwhile, see `Queue`).

use crate::coop_log::{self, Event, Row};
use crate::shield::Secret;
use crate::{App, Tab, rdp, sync, term, web};
use iroh::endpoint::{Connection, Incoming, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayProtocolVersion, RelayUrl, SecretKey, TransportAddr};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::async_runtime::{JoinHandle, spawn};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, WeakUnboundedSender, unbounded_channel};

type Res<T> = Result<T, String>;

const ALPN: &[u8] = b"xtermium/coop/1";
const DEFAULT_RELAY: &str = "https://relay.xtermium.com";
/// A ring holds the owner and eight more.
const MAX_PEERS: usize = 8;

const NEEDS_PRO: &str = "Terminal Co-op needs xtermium Pro. Subscribe at xtermium.com/#pricing.";
pub(crate) const SIGN_IN: &str = "Sign in to use Terminal Co-op.";
const IN_RING: &str = "You are in a ring already. Leave or end it first.";
const NO_RING: &str = "You aren't in a ring.";
const NOT_OWNER: &str = "Only the person who started the ring can do that.";
const SITES: &str = "Website tabs can be shared on Windows only.";
/// The sentence the server answers with for a ring that is over (a 404).
const GONE: &str = "That ring has ended.";

/// Largest control message (Hello, a viewer's input, cursors) and largest frame: a whole 8192 x 8192
/// RDP picture is the biggest thing a tab sends.
const MAX_CTL: usize = 1 << 20;
const MAX_FRAME: usize = (1 << 28) + (1 << 16);
/// How long a frame stream may hold unsent bytes before a slow viewer is resynced instead.
const BACKLOG: usize = 32 << 20;
/// The most a viewer may paste into a shared terminal or website tab, in bytes.
const MAX_PASTE: usize = 128 << 10;
/// The most of a selection a viewer's copy takes, in bytes (the rest is cut off, and they're told).
pub(crate) const MAX_COPY: usize = 512 << 10;
const TOO_LONG: &str = "That's too long to paste into a shared tab: 128 KB at most.";
/// The most text one of a viewer's key presses may type on a shared desktop (a character, or an
/// accent with its letter): longer would be a paste, which shared desktops don't take.
const KEY_TEXT: usize = 4;
const GONE_TAB: &str = "That tab isn't shared with you any more.";
/// What this app speaks of the protocol, sent after the Hello's own bytes (`encode`): 1 the first
/// version, 2 copy and paste in terminal tabs (`Msg::Copy`, `Msg::Selection`, `Hands::Paste`), 3
/// everyone's selection drawn for the ring (`Msg::Selected`), 4 one person at a time driving a
/// shared desktop (`Msg::Control`, `Msg::Ask`), 5 everyone's clicks drawn for the ring
/// (`Msg::Click`), 6 the proof two computers of one account give each other and their pairing
/// (`Msg::Proof`, `Msg::Pair`), 7 an editor tab's text shared to read (`Shape::File`; changed by the guest with control, as a desktop is driven), 8 the owner's word on whether
/// they keep a log of the ring (`Msg::Log`, coop_log.rs), 9 copy and paste in a shared website by the
/// guest with control (`Msg::Site`). An older app reads
/// the Hello and ignores the byte, but drops the connection over a message it doesn't know, so
/// those go only to an app that said 2 (`needs`).
const WIRE: u8 = 9;
/// How often a logged ring reads its list while the passcode works (`watch_asks`).
const ASKS_EVERY: Duration = Duration::from_secs(5);
/// How long after someone typed or pasted they still count as typing (`Payload::typing`).
const TYPING: Duration = Duration::from_secs(3);
const HELLO_WAIT: Duration = Duration::from_secs(10);
const PRO_EVERY: Duration = Duration::from_secs(5 * 60);
/// How often a ring tells the server its endpoint again (`renew`): the relay lets an endpoint in for
/// a day from when the server last heard of it, and a ring can last a week.
const RENEW_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How often the owner's ring looks at how long the owner has been away (`idle_watch`).
const IDLE_EVERY: Duration = Duration::from_secs(60);
/// A shared tab is sent whole at most this often, however many viewers ask (`Whole`).
const WHOLE_EVERY: Duration = Duration::from_millis(250);
/// The least time one viewer's copies take, each reading a selection under the tab's lock.
const COPY_PACE: Duration = Duration::from_millis(50);
/// How long a shared website's page has to say what is selected in it, less than the viewer's app
/// waits (`coop_remote_select`).
const SITE_COPY: Duration = Duration::from_secs(8);
/// How many events for a shared website may wait for its page (`SiteInput`).
const SITE_WAITING: usize = 512;
/// The UI hears of changes at most this often (20 Hz): cursors would flood it otherwise.
const EMIT_EVERY: Duration = Duration::from_millis(50);
/// How often the owner's pointer over a shared website or console is read from its page (15 Hz).
const POINT_EVERY: Duration = Duration::from_millis(66);

/// A picture message on a tab's channel that Co-op adds for websites: `[6][JPEG]`, the whole page.
/// (The others are rdp.rs': 2 size, 3 changed areas, 4 status, 5 ended, 7 pointer.)
pub const MSG_JPEG: u8 = 6;

// Why a connection was closed, in the QUIC close code.
const KICKED: u32 = 1;
const ENDED: u32 = 2;
const REFUSED: u32 = 3;
const LEFT: u32 = 4;
/// A computer that isn't paired with the one it dialed, or gave a wrong pairing code.
const UNPAIRED: u32 = 5;
/// The computer reached couldn't ask the sync server about the one dialing, or was told no.
const UNSURE: u32 = 6;

// ---- the wire: postcard messages behind a u32 length ----

/// What a shared tab is: a terminal's cells, a picture, or a file's text in an editor tab (to
/// read; `WIRE` 7, and last: an older app never hears of one).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Text,
    Picture,
    File,
}

/// An editor tab's text as a shared tab's frame: `[MSG_TEXT][utf-8]`, whole each time it changes.
pub const MSG_TEXT: u8 = 32;

/// A tab the owner shares, as viewers hear of it. `cols` × `rows` for text, `w` × `h` pixels for a
/// picture (0 while unknown: the picture's own size message says).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ShareInfo {
    pub tab: u32,
    pub title: String,
    pub kind: Shape,
    pub cols: u32,
    pub rows: u32,
    pub w: u32,
    pub h: u32,
}

/// The first message of every connection, in both directions.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Hello {
    pub user_id: String,
    pub name: String,
    pub image_url: Option<String>,
    /// The protocol version the sender speaks (`WIRE`); travels after the Hello, see `encode`.
    #[serde(skip)]
    pub wire: u8,
}

/// What a viewer does to a shared tab. A desktop's input stays JSON (`rdp::Input` is an internally
/// tagged enum, which postcard can't read back).
#[derive(Serialize, Deserialize)]
pub enum Hands {
    Key(term::Key),
    Text(String),
    /// A pointer event with the size in pixels of the viewer's cells, so it lands on the same cell here.
    Mouse(term::Mouse, f32, f32),
    Desktop(Vec<u8>),
    /// The viewer's own clipboard text, pasted (`WIRE` 2).
    Paste(String),
    /// A shared editor tab's text as the viewer changed it, whole (`WIRE` 7; last, as new ones go).
    Doc(String),
}

#[derive(Serialize, Deserialize)]
pub enum Msg {
    Hello(Hello),
    Share(ShareInfo),
    Unshare {
        tab: u32,
    },
    /// The exact bytes the tab's channel carries (term.rs `MSG_FRAME`/`MSG_IMAGE`, rdp.rs, `MSG_JPEG`).
    Frame {
        tab: u32,
        bytes: Vec<u8>,
    },
    Input {
        tab: u32,
        input: Hands,
    },
    /// The owner's terminal changed size; viewers follow (no resizing from their side).
    Resize {
        tab: u32,
        cols: u32,
        rows: u32,
    },
    /// Where someone's pointer is over a tab: a cell, or a pixel of a picture. Negative: gone.
    Cursor {
        tab: u32,
        user_id: String,
        col: i32,
        row: i32,
    },
    /// A viewer's window opened: send the whole tab again.
    Refresh {
        tab: u32,
    },
    Kicked,
    Ended,
    /// A viewer's own selection in a shared text tab, from `a` to `b` (stable row, column, as the
    /// tab's frames number them; `block` and `unit` as `term::Tab::pick` takes them): the owner
    /// answers with `Selection` number `ask` (`WIRE` 2). In a website (`Site`) it is what is
    /// selected in the page, wherever `a` and `b` say, and `unit` 1 cuts it from there.
    Copy {
        ask: u32,
        tab: u32,
        a: At,
        b: At,
        block: bool,
        unit: u8,
    },
    /// The answer to `Copy` number `ask`: the selection's ends, widened to words or lines, and its
    /// text ("" when there is none or the owner's xtermium is locked); `cut` when it was longer
    /// than `MAX_COPY` (`WIRE` 2).
    Selection {
        ask: u32,
        a: At,
        b: At,
        text: String,
        cut: bool,
    },
    /// Someone's own selection on a shared text tab changed (None: they have none now), for
    /// everyone else to draw in their colour. A viewer sends theirs (the owner fills in who it is
    /// from) and the owner tells the others, with their own (`WIRE` 3).
    Selected {
        tab: u32,
        user_id: String,
        sel: Option<Sel>,
    },
    /// Who drives shared desktop `tab` (a picture tab): the viewer `user_id`, or the owner again
    /// when it is empty. The owner tells everyone at each change, and a viewer who joins (`WIRE` 4).
    Control {
        tab: u32,
        user_id: String,
    },
    /// From a viewer: they ask for control of desktop `tab` (`want`), or give it back or withdraw
    /// the ask. From the owner to a viewer: their ask was turned down (`WIRE` 4).
    Ask {
        tab: u32,
        want: bool,
    },
    /// Someone pressed a mouse button over a tab, at a cell or a pixel: drawn for the ring (`WIRE` 5;
    /// last, so older apps keep reading the messages before it).
    /// `button`: 0 left, 1 middle, 2 right.
    Click {
        tab: u32,
        user_id: String,
        col: i32,
        row: i32,
        button: u8,
    },
    /// After the Hello between two computers of one account (`reach`): proof that the sender holds
    /// the account's data key, good for this connection only (`prove`; `WIRE` 6, last again).
    Proof(Vec<u8>),
    /// After the dialer's Proof: the code the computer to reach is showing, to pair with it this
    /// once, or "" from a computer paired before; `os` is the dialer's system, for the list of
    /// paired computers (`WIRE` 6).
    Pair {
        code: String,
        os: String,
    },
    /// From the owner: whether they keep a log of who joined, what was shared and when people
    /// typed, never what (coop_log.rs; `WIRE` 8).
    Log(bool),
    /// From the owner, after its Share: picture tab `tab` is a website, where the guest with control
    /// copies (`Copy`) and pastes (`Hands::Paste`) with their own clipboard (`WIRE` 9, last again).
    Site {
        tab: u32,
    },
}

/// A cell of a shared text tab: stable row, column.
pub type At = (i64, u32);
/// A selection in a shared text tab: its ends, and whether it is a rectangle.
pub type Sel = (At, At, bool);

/// The owner's terminal's selection as the ring numbers it.
fn sel_of(((ar, ac), (br, bc), block): term::Picked) -> Sel {
    ((ar as i64, ac as u32), (br as i64, bc as u32), block)
}

/// The protocol version a peer needs to read `m` (see `WIRE`).
fn needs(m: &Msg) -> u8 {
    match m {
        Msg::Copy { .. } | Msg::Selection { .. } | Msg::Input { input: Hands::Paste(_), .. } => 2,
        Msg::Selected { .. } => 3,
        Msg::Control { .. } | Msg::Ask { .. } => 4,
        Msg::Click { .. } => 5,
        Msg::Proof(_) | Msg::Pair { .. } => 6,
        Msg::Share(i) if i.kind == Shape::File => 7,
        Msg::Input { input: Hands::Doc(_), .. } => 7,
        Msg::Log(_) => 8,
        Msg::Site { .. } => 9,
        _ => 1,
    }
}

fn encode(m: &Msg) -> Res<Vec<u8>> {
    let mut body = postcard::to_allocvec(m).map_err(|e| e.to_string())?;
    if let Msg::Hello(h) = m {
        body.push(h.wire);
    }
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// A message; a Hello's version is the byte after it, 1 when there is none (an app before `WIRE`).
fn decode(body: &[u8]) -> Res<Msg> {
    let (mut m, rest) = postcard::take_from_bytes::<Msg>(body).map_err(|e| e.to_string())?;
    if let Msg::Hello(h) = &mut m {
        h.wire = rest.first().copied().unwrap_or(1);
    }
    Ok(m)
}

async fn write_msg<W: AsyncWrite + Unpin>(w: &mut W, m: &Msg) -> Res<()> {
    w.write_all(&encode(m)?).await.map_err(|e| e.to_string())
}

/// The next message; None when the stream ended between two. Longer than `max` is refused before
/// anything of it is read into memory.
async fn read_msg<R: AsyncRead + Unpin>(r: &mut R, max: usize) -> Res<Option<Msg>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.to_string()),
    }
    let n = u32::from_be_bytes(len) as usize;
    if n > max {
        return Err("A message was bigger than allowed.".into());
    }
    // Memory follows what was really sent: a length alone commits nothing.
    let mut body = Vec::with_capacity(n.min(1 << 16));
    r.take(n as u64).read_to_end(&mut body).await.map_err(|e| e.to_string())?;
    if body.len() != n {
        return Err("A message was cut short.".into());
    }
    decode(&body).map(Some)
}

// ---- what the server says (docs/api.md "Co-op rings") and how we are addressed ----

/// An iroh address as the server stores it: the NodeId, the relay and the direct addresses.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    pub relay: Option<String>,
    pub addrs: Vec<String>,
}

impl Node {
    pub(crate) fn of(a: &EndpointAddr) -> Self {
        Self {
            id: a.id.to_string(),
            relay: a.relay_urls().next().map(|u| u.to_string()),
            addrs: a.ip_addrs().take(16).map(|s| s.to_string()).collect(),
        }
    }

    /// The address to dial, through `ours` or no relay: iroh connects to whatever relay an address
    /// names, so a node that names another one is refused.
    pub(crate) fn addr(&self, ours: &RelayUrl) -> Res<EndpointAddr> {
        let bad = || "The ring's address isn't valid.".to_string();
        let id: EndpointId = self.id.parse().map_err(|_| bad())?;
        let mut a = EndpointAddr::new(id);
        if let Some(r) = &self.relay {
            let u = r.parse::<RelayUrl>().ok().filter(|u| u == ours).ok_or_else(bad)?;
            a = a.with_relay_url(u);
        }
        Ok(a.with_addrs(self.addrs.iter().filter_map(|s| s.parse::<SocketAddr>().ok()).map(TransportAddr::Ip)))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Person {
    pub id: String,
    #[serde(deserialize_with = "a_name")]
    pub name: String,
    #[serde(default)]
    pub image: Option<String>,
}

#[derive(Deserialize, Clone, Debug)]
struct ApiMember {
    id: String,
    #[serde(deserialize_with = "a_name")]
    name: String,
    #[serde(default)]
    image: Option<String>,
    state: String,
    #[serde(default)]
    node: Option<Node>,
    /// The owner let this person in to watch: nothing they type, paste or click reaches a tab.
    #[serde(default)]
    view_only: bool,
}

#[derive(Deserialize)]
struct ApiRing {
    owner: Person,
    members: Vec<ApiMember>,
    #[serde(default)]
    passcode: Option<String>,
    #[serde(default)]
    passcode_until: u64,
}

#[derive(Deserialize)]
struct ApiOwner {
    #[serde(flatten)]
    who: Person,
    #[serde(default)]
    node: Option<Node>,
}

#[derive(Deserialize)]
struct ApiJoin {
    state: String,
    owner: ApiOwner,
    #[serde(default)]
    members: Vec<ApiMember>,
}

// ---- rules that don't need a network (and so have tests) ----

/// The member an incoming connection is: its NodeId is listed as approved, and the Hello names that
/// row's user (`user`). Anything else is somebody who was not let in.
fn admit<'a>(members: &'a [ApiMember], node: &str, user: &str) -> Result<&'a ApiMember, &'static str> {
    let m = members
        .iter()
        .find(|m| m.state == "approved" && m.node.as_ref().is_some_and(|n| n.id == node))
        .ok_or("That address isn't on the ring's list.")?;
    if m.id != user {
        return Err("That person isn't the one the ring let in.");
    }
    Ok(m)
}

/// A typed passcode: spaces, dashes and case don't matter; 8 characters of the server's alphabet.
fn clean_passcode(typed: &str) -> Res<String> {
    let code: String = typed.chars().filter(|c| !c.is_whitespace() && *c != '-').flat_map(char::to_uppercase).collect();
    if code.is_empty() {
        return Err("Type the ring's passcode.".into());
    }
    if code.chars().count() != 8 || !code.chars().all(|c| "ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(c)) {
        return Err("A passcode is 8 letters and digits, like A7K2M9QX.".into());
    }
    Ok(code)
}

/// What the owner decided about someone and the server may not have heard yet: out of the ring
/// (`kicked`), or in it only to watch.
struct Decision {
    no: u64,
    kicked: bool,
    heard: bool,
}

/// The owner's decisions that keep someone out or from typing. They hold here from the click on,
/// over whatever the server's list says, until a list asked for after the server heard shows them.
#[derive(Default)]
struct Decisions {
    /// Numbers the decisions and the looks at the server's list, in the order they were made.
    count: u64,
    /// The latest look whose answer is shown: an older one that arrives after it is ignored.
    shown: u64,
    of: HashMap<String, Decision>,
    /// Whom the owner let in, by this app's own record: the server's list alone lets in nobody.
    approved: HashMap<String, Approval>,
}

/// The owner's yes to someone, for as long as the ring lasts.
struct Approval {
    no: u64,
    /// The address it holds for: the first the server names after the yes (a person who only asks
    /// has none there yet). Another needs a new yes.
    node: Option<String>,
    view_only: bool,
}

impl Decisions {
    fn make(&mut self, user: &str, kicked: bool) -> u64 {
        self.count += 1;
        self.of.insert(user.into(), Decision { no: self.count, kicked, heard: false });
        if kicked {
            self.approved.remove(user);
        } else if let Some(a) = self.approved.get_mut(user) {
            a.view_only = true;
        }
        self.count
    }

    /// The owner's yes, once the server has it. `node`: the address of someone who is in already.
    fn approve(&mut self, user: &str, view_only: bool, node: Option<String>) {
        self.count += 1;
        self.approved.insert(user.into(), Approval { no: self.count, node, view_only });
    }

    /// What the server still has to hear: who, the decision's number, and whether it is a kick.
    fn unheard(&self) -> Vec<(String, u64, bool)> {
        self.of.iter().filter(|(_, d)| !d.heard).map(|(id, d)| (id.clone(), d.no, d.kicked)).collect()
    }

    fn hear(&mut self, no: u64) {
        self.of.values_mut().filter(|d| d.no == no).for_each(|d| d.heard = true);
    }

    /// The server's list is about to be asked for: this look's number, and the decisions its answer
    /// is sure to know.
    fn look(&mut self) -> (u64, Vec<u64>) {
        self.count += 1;
        let heard = self.of.values().filter(|d| d.heard).map(|d| d.no);
        (self.count, heard.chain(self.approved.values().map(|a| a.no)).collect())
    }

    /// The list a look brought, put right by what the server may not know. False: a newer one is shown.
    fn listed(&mut self, (no, known): (u64, Vec<u64>), members: &mut [ApiMember]) -> bool {
        if no < self.shown {
            return false;
        }
        self.shown = no;
        // Someone who asks to join anew waits for a new yes, whatever was decided before.
        let asks = |id: &str| members.iter().any(|m| m.id == id && m.state == "pending");
        self.of.retain(|id, d| !known.contains(&d.no) && !asks(id));
        // Whoever left, was removed or asks anew needs a new yes.
        let stays = |id: &str| members.iter().any(|m| m.id == id && m.state == "approved");
        self.approved.retain(|id, a| !known.contains(&a.no) || stays(id));
        self.apply(members);
        true
    }

    /// Someone the server calls approved without the owner's yes, or from another address than it
    /// holds for, counts as asking: refused, and shown to the owner to decide.
    fn apply(&mut self, members: &mut [ApiMember]) {
        for m in members {
            match self.of.get(&m.id) {
                Some(d) if d.kicked => m.state = "kicked".into(),
                Some(_) => m.view_only = true,
                None => {}
            }
            if m.state != "approved" {
                continue;
            }
            let node = m.node.as_ref().map(|n| n.id.clone());
            match self.approved.get_mut(&m.id) {
                Some(a) if a.node.is_none() || a.node == node => {
                    a.node = node;
                    m.view_only |= a.view_only;
                }
                _ => m.state = "pending".into(),
            }
        }
    }
}

/// When a shared tab was last sent whole, and whether it is about to be again: what several viewers
/// ask for within `WHOLE_EVERY` is one sending, since each goes to all of them and holds the tab.
#[derive(Default)]
struct Whole {
    last: Option<std::time::Instant>,
    due: bool,
}

impl Whole {
    /// Someone asks at `now`: how long until it goes (zero: at once), None when one is on its way.
    fn ask(&mut self, now: std::time::Instant) -> Option<Duration> {
        if self.due {
            return None;
        }
        let wait = self.last.map_or(Duration::ZERO, |at| WHOLE_EVERY.saturating_sub(now - at));
        if wait.is_zero() {
            self.last = Some(now);
        } else {
            self.due = true;
        }
        Some(wait)
    }

    fn sent(&mut self, now: std::time::Instant) {
        (self.last, self.due) = (Some(now), false);
    }
}

/// What the viewer with control does to a shared website, in order: the page takes one event at a
/// time, so a key's release never gets there before its press. None ends it (the share is over).
#[derive(Default)]
struct SiteInput {
    waiting: Mutex<VecDeque<Option<web::Act>>>,
    wake: Notify,
}

impl SiteInput {
    fn push(&self, act: web::Act) {
        let mut waiting = self.waiting.lock().unwrap();
        // The page doesn't keep up: what waits is dropped, and nothing stays held on it.
        if waiting.len() >= SITE_WAITING {
            waiting.clear();
            waiting.push_back(Some(web::Act::Hands(rdp::Input::Release)));
        } else {
            waiting.push_back(Some(act));
        }
        self.wake.notify_one();
    }

    /// The viewer lost control: what they did that the page hasn't seen is forgotten, and what
    /// they held is let go.
    fn release(&self) {
        *self.waiting.lock().unwrap() = [Some(web::Act::Hands(rdp::Input::Release))].into();
        self.wake.notify_one();
    }

    fn end(&self) {
        *self.waiting.lock().unwrap() = [Some(web::Act::Hands(rdp::Input::Release)), None].into();
        self.wake.notify_one();
    }

    async fn next(&self) -> Option<web::Act> {
        loop {
            let act = self.waiting.lock().unwrap().pop_front();
            if let Some(act) = act {
                return act;
            }
            self.wake.notified().await;
        }
    }
}

/// Starting a ring, and every acceptance of someone into it, needs Pro.
fn needs_pro(p: &sync::Pro) -> Res<()> {
    if p.active { Ok(()) } else { Err(NEEDS_PRO.into()) }
}

/// The account was read and says Pro is off. A failed read (offline) says nothing, so a ring
/// doesn't end because the network dropped.
fn pro_lapsed(answer: &anyhow::Result<sync::Account>) -> bool {
    answer.as_ref().is_ok_and(|a| !a.pro.active)
}

/// A viewer's key may type, but not run the owner's own shortcuts: paste and copy (the owner's
/// clipboard), the scrollback keys (they move the owner's screen), or anything with the Meta key.
fn key_ok(k: &term::Key) -> bool {
    let c = k.key.to_lowercase();
    !(k.meta
        || (k.ctrl && k.shift && matches!(c.as_str(), "c" | "v"))
        || (k.shift && matches!(k.key.as_str(), "Insert" | "PageUp" | "PageDown")))
}

/// A paste a viewer may send into a terminal: not more than `MAX_PASTE` bytes.
fn paste_ok(text: &str) -> Res<()> {
    if text.len() > MAX_PASTE { Err(TOO_LONG.into()) } else { Ok(()) }
}

/// A selection cut to `MAX_COPY` bytes, at a character's edge, and whether it was cut.
fn clip(mut s: String) -> (String, bool) {
    let cut = s.len() > MAX_COPY;
    s.truncate(s.floor_char_boundary(MAX_COPY));
    (s, cut)
}

/// What a viewer may do to a desktop: keys, a key's text, the pointer and the wheel. Nothing to
/// or from a clipboard: not "paste" (the owner's clipboard), nor the shared clipboard, nor text
/// longer than a key types (a paste typed out). Nor the owner's window size or lock keys. (Files
/// have no way in at all: a desktop's input carries none.)
fn desktop_ok(ev: &rdp::Input) -> bool {
    match ev {
        rdp::Input::Paste | rdp::Input::Clip | rdp::Input::Resize { .. } | rdp::Input::Sync { .. } => false,
        rdp::Input::Text { text, .. } => text.chars().count() <= KEY_TEXT,
        _ => true,
    }
}

/// A viewer's desktop input as the owner's desktop takes it, if it may at all. What was typed
/// goes as characters, without the key that made it: that key is where the viewer's layout has
/// it, and pressed under the owner's it would type something else.
fn viewers_input(json: &[u8]) -> Option<rdp::Input> {
    let mut ev = serde_json::from_slice::<rdp::Input>(json).ok().filter(desktop_ok)?;
    if let rdp::Input::Text { key, .. } = &mut ev {
        *key = None;
    }
    Some(ev)
}

/// Whether `user` may type, take control or ask for it: connected now, approved on the list, and
/// not there only to watch. A row that is missing is no permission.
fn may_take_part(connected: bool, members: &[ApiMember], user: &str) -> bool {
    connected && members.iter().any(|m| m.id == user && m.state == "approved" && !m.view_only)
}

/// A viewer's next message, or None once their connection is closed: what they had sent and
/// wasn't read yet is still in the buffer, and is not taken from someone who was cut off.
async fn next_msg(conn: &Connection, recv: &mut RecvStream) -> Option<Msg> {
    let m = read_msg(recv, MAX_CTL).await.ok().flatten()?;
    conn.close_reason().is_none().then_some(m)
}

/// Whether viewer `from` may drive a shared tab with `hands`. Someone only watching, or not in the
/// ring at all (`watching`: not `may_take_part`), drives nothing. A terminal takes everyone else's typing; a desktop's keys and pointer, and an
/// editor tab's text, only the one viewer the owner gave control to (`Hosted::controller`): two
/// people never fight over one pointer, and nobody changes a file its owner will save unasked.
/// The owner's own input never comes this way.
fn may_drive(controller: Option<&str>, from: &str, hands: &Hands, watching: bool) -> bool {
    !watching
        && match hands {
            Hands::Desktop(_) | Hands::Doc(_) => controller == Some(from),
            _ => true,
        }
}

/// What the ring's log counts a viewer's input as; None for moving, scrolling and letting go.
/// Only the kind: nothing of what was typed or pasted goes further than this.
fn acted(hands: &Hands) -> Option<Event> {
    match hands {
        Hands::Key(_) | Hands::Text(_) | Hands::Doc(_) => Some(Event::Typed),
        Hands::Paste(_) => Some(Event::Pasted),
        Hands::Mouse(m, ..) => matches!(m.kind, term::MouseKind::Down).then_some(Event::Clicked),
        Hands::Desktop(json) => match serde_json::from_slice(json).ok()? {
            rdp::Input::Key { down: true, .. } | rdp::Input::Text { .. } => Some(Event::Typed),
            rdp::Input::Button { down: true, .. } => Some(Event::Clicked),
            _ => None,
        },
    }
}

/// What the server's list says happened since the last one, for the log: who asks to join, and who
/// left of themselves (what the owner does is logged where they do it).
fn list_changes<'a>(old: &'a [ApiMember], new: &'a [ApiMember]) -> Vec<(Event, &'a ApiMember)> {
    let was = |id: &str| old.iter().find(|m| m.id == id).map(|m| m.state.as_str());
    let asked = new.iter().filter(|m| m.state == "pending" && was(&m.id) != Some("pending")).map(|m| (Event::Asked, m));
    let left = old
        .iter()
        .filter(|m| matches!(m.state.as_str(), "pending" | "approved"))
        .filter(|m| !new.iter().any(|n| n.id == m.id && matches!(n.state.as_str(), "pending" | "approved" | "kicked")))
        .map(|m| (Event::Left, m));
    asked.chain(left).collect()
}

/// How a connection goes now, "direct" or "relay", and its round trip in milliseconds, as iroh
/// knows them; None before it has picked a way. No address leaves this.
pub(crate) fn route(conn: &Connection) -> Option<(&'static str, u32)> {
    conn.paths().iter().find(|p| p.is_selected()).map(|p| (if p.is_relay() { "relay" } else { "direct" }, p.rtt().as_millis() as u32))
}

/// A session's kind and host, as a tab names them; no host for what runs here.
fn kind_and_host(kind: &crate::config::Kind) -> (String, String) {
    let v = serde_json::to_value(kind).unwrap_or_default();
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    (text("type"), text("host"))
}

/// Shared tab `id` as the log names it: by its session, never by the title its program set.
fn log_tab(handle: &AppHandle, id: u32) -> coop_log::Tab {
    let app = handle.state::<App>();
    // The name you gave the tab, as the tab strip shows it.
    let label = crate::tray::tab_label(id);
    let called = |name: &str| line(label.as_deref().unwrap_or(name));
    let of = |s: &crate::config::Session| {
        let (kind, host) = kind_and_host(&s.kind);
        coop_log::Tab { id, name: called(&s.name), kind, host: line(&host) }
    };
    let named = |name: &str, kind: &str| coop_log::Tab { id, name: called(name), kind: kind.into(), host: String::new() };
    if let Some(t) = app.texts.lock().unwrap().get(&id) {
        return named(&t.title, "file");
    }
    match app.tabs.lock().unwrap().get(&id) {
        Some(Tab::Term(t)) => of(&t.session),
        Some(Tab::Rdp(t)) => of(&t.session),
        Some(Tab::Vnc(t)) => of(&t.session),
        _ => {
            let kind = if web::console(id) == Some(true) { "kvm" } else { "browser" };
            named(&web::name_of(id).unwrap_or_default(), kind)
        }
    }
}

/// A user id is what the server made: letters, digits, `_` and `-`. Checked before it goes in a path.
pub(crate) fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A title or name from the other side: one clean line, not too long.
pub(crate) fn line(s: &str) -> String {
    crate::clean::shown(s).chars().take(120).collect()
}

/// A person's name as the server has it, cleaned as it comes in (`line`): it is theirs to choose.
fn a_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    String::deserialize(d).map(|s| line(&s))
}

// ---- the connection: Hello, control and frame streams ----

/// Exactly one relay: ours, or the one `XTERMIUM_COOP_RELAY` names for development.
pub(crate) fn relay() -> Res<RelayMode> {
    relay_of(std::env::var("XTERMIUM_COOP_RELAY").ok())
}

fn relay_of(named: Option<String>) -> Res<RelayMode> {
    Ok(RelayMode::custom([relay_url(named)?]))
}

pub(crate) fn relay_url(named: Option<String>) -> Res<RelayUrl> {
    let url = named.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| DEFAULT_RELAY.into());
    url.trim().parse().map_err(|_| "XTERMIUM_COOP_RELAY isn't a web address.".to_string())
}

/// Tells the server the key this ring will use, before it is bound: the relay lets an endpoint in
/// only once the server knows it as a signed-in account's (`POST /v1/coop/node`, docs/sync.md).
pub(crate) async fn register(handle: &AppHandle, key: &SecretKey) -> Res<()> {
    tell_key(handle, key).await.map_err(|e| said(&e))
}

async fn tell_key(handle: &AppHandle, key: &SecretKey) -> anyhow::Result<()> {
    let body = serde_json::json!({ "id": key.public().to_string() });
    call(handle, reqwest::Method::POST, "/v1/coop/node", Some(body)).await.map(|_| ())
}

/// An endpoint with `key`, a key of its own for this ring, no discovery of any kind, and `mode`
/// for relays. Only the owner listens, for `listen` (a ring's protocol, or `REACH_ALPN`); a viewer
/// refuses everything that dials it.
async fn bind(key: SecretKey, mode: RelayMode, listen: Option<&[u8]>) -> Res<Endpoint> {
    // The newest relay protocol only: it ties the handshake to the relay's address (GHSA-6c8f-xpqm-ff3v).
    let mut b = Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .relay_mode(mode)
        .min_relay_protocol_version(RelayProtocolVersion::V3);
    if let Some(alpn) = listen {
        b = b.alpns(vec![alpn.to_vec()]);
    }
    b.bind().await.map_err(|e| format!("Co-op couldn't open a connection: {e}"))
}

/// Our address for the server: once the relay answered (a few seconds at most), else what we have.
pub(crate) async fn node_of(ep: &Endpoint) -> Node {
    let _ = tokio::time::timeout(Duration::from_secs(4), ep.online()).await;
    Node::of(&ep.addr())
}

/// The owner's end of the opening: the peer's Hello comes first, `admit` says whether that person
/// may be here, and ours answers.
async fn open_host(
    conn: &Connection,
    ours: &Hello,
    admit: impl FnOnce(&Hello) -> Result<(), &'static str>,
) -> Res<(SendStream, RecvStream, Hello)> {
    let late = || "Nobody said hello.".to_string();
    let (mut send, mut recv) =
        tokio::time::timeout(HELLO_WAIT, conn.accept_bi()).await.map_err(|_| late())?.map_err(|e| e.to_string())?;
    let first = tokio::time::timeout(HELLO_WAIT, read_msg(&mut recv, MAX_CTL)).await.map_err(|_| late())??;
    let Some(Msg::Hello(hello)) = first else { return Err("The first message wasn't a Hello.".into()) };
    admit(&hello)?;
    write_msg(&mut send, &Msg::Hello(ours.clone())).await?;
    Ok((send, recv, hello))
}

/// The viewer's end: we say hello first, the owner answers.
async fn open_guest(conn: &Connection, ours: &Hello) -> Res<(SendStream, RecvStream, Hello)> {
    let late = || "The owner didn't answer.".to_string();
    let (mut send, mut recv) =
        tokio::time::timeout(HELLO_WAIT, conn.open_bi()).await.map_err(|_| late())?.map_err(|e| e.to_string())?;
    write_msg(&mut send, &Msg::Hello(ours.clone())).await?;
    let first = tokio::time::timeout(HELLO_WAIT, read_msg(&mut recv, MAX_CTL)).await.map_err(|_| late())??;
    let Some(Msg::Hello(hello)) = first else { return Err("The owner's first message wasn't a Hello.".into()) };
    Ok((send, recv, hello))
}

/// Writes what is queued on a control stream, in order, until the stream or the queue ends.
/// `answered` hears of each `Msg::Selection` written.
fn control_writer(mut send: SendStream, answered: Arc<Notify>) -> UnboundedSender<Msg> {
    let (tx, mut rx) = unbounded_channel::<Msg>();
    spawn(async move {
        while let Some(m) = rx.recv().await {
            if write_msg(&mut send, &m).await.is_err() {
                break;
            }
            if matches!(m, Msg::Selection { .. }) {
                answered.notify_one();
            }
        }
        let _ = send.finish();
    });
    tx
}

/// A viewer's queue of frame bytes for one tab. Back-pressure is the stream's flow control; but
/// frames are diffs, so when a viewer falls too far behind everything unsent is dropped and the
/// tab sends itself whole again (`frame_writer`): never a gap in the middle.
#[derive(Clone)]
struct Queue {
    tx: UnboundedSender<Vec<u8>>,
    pending: Arc<AtomicUsize>,
    lagged: Arc<AtomicBool>,
}

impl Queue {
    fn new() -> (Self, UnboundedReceiver<Vec<u8>>) {
        let (tx, rx) = unbounded_channel();
        (Self { tx, pending: Default::default(), lagged: Default::default() }, rx)
    }

    fn counters(&self) -> (Arc<AtomicUsize>, Arc<AtomicBool>) {
        (self.pending.clone(), self.lagged.clone())
    }

    fn push(&self, bytes: Vec<u8>) {
        // Behind already: what follows is dropped too, until the writer has caught up with the
        // flag and asked for the tab again.
        if self.pending.load(Relaxed) > BACKLOG {
            self.lagged.store(true, Relaxed);
            return;
        }
        self.pending.fetch_add(bytes.len(), Relaxed);
        let _ = self.tx.send(bytes);
    }
}

/// One shared tab's frames to one viewer, on a uni-stream of its own. `again` asks the tab for a
/// whole frame; it runs when this viewer was too slow and its backlog was dropped. Ends, and closes
/// the stream, once the tab's `Queue` is gone: so it gets the queue's counters, never the queue
/// itself (a sender kept here would keep the stream open, and a connection has 100 of them).
async fn frame_writer(
    conn: Connection,
    tab: u32,
    mut rx: UnboundedReceiver<Vec<u8>>,
    (pending, lagged): (Arc<AtomicUsize>, Arc<AtomicBool>),
    again: impl Fn(),
) {
    let Ok(mut s) = conn.open_uni().await else { return };
    while let Some(bytes) = rx.recv().await {
        if lagged.swap(false, Relaxed) {
            while rx.try_recv().is_ok() {}
            pending.store(0, Relaxed);
            again();
            continue;
        }
        let len = bytes.len();
        let sent = write_msg(&mut s, &Msg::Frame { tab, bytes }).await;
        pending.fetch_sub(len.min(pending.load(Relaxed)), Relaxed);
        if sent.is_err() {
            return;
        }
    }
    let _ = s.finish();
}

/// Reads the owner's frame streams (one per shared tab) and hands each frame to `deliver`.
async fn read_frames(conn: Connection, deliver: impl Fn(u32, Vec<u8>) + Send + Sync + 'static) {
    let deliver = Arc::new(deliver);
    while let Ok(mut rx) = conn.accept_uni().await {
        let deliver = deliver.clone();
        spawn(async move {
            while let Ok(Some(Msg::Frame { tab, bytes })) = read_msg(&mut rx, MAX_FRAME).await {
                deliver(tab, bytes);
            }
        });
    }
}

/// The application close code a connection ended with, if the other side closed it on purpose.
pub(crate) async fn close_code(conn: &Connection) -> Option<u32> {
    let e = tokio::time::timeout(Duration::from_secs(1), conn.closed()).await.ok()?;
    match e {
        iroh::endpoint::ConnectionError::ApplicationClosed(a) => u32::try_from(u64::from(a.error_code)).ok(),
        _ => None,
    }
}

// ---- the ring ----

/// What the UI hears (`coop` event) and can ask for (`coop_state`). `ended` says why a ring just
/// went away ("pro", "kicked", "ended", "lost", ...); `message` is the sentence for the person.
#[derive(Serialize, Clone, Default)]
pub struct Payload {
    ring: Option<RingOut>,
    /// Your tabs you share, by id.
    shared: Vec<u32>,
    /// Tabs shared with you; `id` is the owner's number for the tab.
    remote: Vec<RemoteOut>,
    cursors: Vec<CursorOut>,
    /// The others' selections on shared text tabs.
    selections: Vec<SelOut>,
    /// Shared desktops a viewer drives, and who; any other shared desktop is the owner's to drive.
    control: Vec<ControlOut>,
    /// Asks for control of a desktop: the viewers asking (the owner's side), or your own (a viewer's).
    wants: Vec<ControlOut>,
    /// Viewers who typed or pasted in a shared tab just now (the owner's side).
    typing: Vec<ControlOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Serialize, Clone)]
struct RingOut {
    id: String,
    /// The owner's passcode and when it stops working (unix seconds); null and 0 for a viewer.
    passcode: Option<String>,
    passcode_until: u64,
    owner: bool,
    /// "open" (yours), or as a viewer "pending" (waiting for the owner's yes), "connecting", "joined".
    state: &'static str,
    /// The owner first, then the others, those waiting and those removed too (an owner sees them).
    members: Vec<MemberOut>,
    /// Not a ring of people but one account's computers (`reach`): the owner is the computer reached.
    reach: bool,
    /// The owner keeps a log of this ring (coop_log.rs); a viewer hears it from their app.
    logged: bool,
}

#[derive(Serialize, Clone)]
struct MemberOut {
    id: String,
    name: String,
    image: Option<String>,
    /// "pending", "approved", "kicked" (as the server says), "approved" for the owner.
    state: String,
    owner: bool,
    /// This is you.
    you: bool,
    /// Their app is connected to the owner's now.
    online: bool,
    /// Let in to watch only.
    view_only: bool,
    /// How this computer's connection to them goes, "direct" or "relay", and its round trip in
    /// milliseconds; absent when there is none, or nothing is known yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    route: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ms: Option<u32>,
    /// The ring is logged and their app is too old to be told (`Msg::Log`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    untold: bool,
}

#[derive(Serialize, Clone)]
struct RemoteOut {
    id: u32,
    title: String,
    kind: Shape,
    cols: u32,
    rows: u32,
    w: u32,
    h: u32,
    owner_name: String,
    /// A website: copy and paste go between it and this computer's clipboard.
    site: bool,
}

#[derive(Serialize, Clone)]
struct SelOut {
    tab: u32,
    user_id: String,
    a: At,
    b: At,
    block: bool,
}

/// A viewer and a shared desktop: who drives it, or who asks to.
#[derive(Serialize, Clone)]
struct ControlOut {
    tab: u32,
    user_id: String,
}

#[derive(Serialize, Clone)]
struct CursorOut {
    tab: u32,
    user_id: String,
    name: String,
    image: Option<String>,
    col: i32,
    row: i32,
}

/// A click in the ring, as the UI hears it (the `coop-click` event, at once: it is drawn as it happens).
#[derive(Serialize, Clone)]
struct ClickOut {
    tab: u32,
    user_id: String,
    name: String,
    col: i32,
    row: i32,
    button: u8,
}

/// Where a shared tab's pictures come from: the tab's own frames (terminals, desktops), a website
/// taken by its view's DevTools, or a BMC console's screen read from its canvas.
#[derive(Clone, Copy, PartialEq)]
enum Feed {
    Tab,
    Site,
    Console,
    /// An editor tab: its page sends the text as it changes (`TextTab`).
    Page,
}

/// An editor tab (ui/lib/TextFile.svelte), as the ring needs it: it has no session behind it here,
/// so the page says what it holds (`text_tab`, `text_tab_set`).
#[derive(Default)]
pub struct TextTab {
    pub title: String,
    pub text: String,
    /// The window it is in, and whether it holds changes that aren't saved: closing that window
    /// or quitting asks first (wins.rs).
    pub window: String,
    pub unsaved: bool,
    /// The person was asked about its unsaved changes in the quit under way and let them go: the
    /// quit doesn't ask again, and a quit called off (`unsaved_keep`) forgets the answer.
    pub asked: bool,
    /// Where its text goes while it is shared.
    pub sink: Option<UnboundedSender<Vec<u8>>>,
}

impl TextTab {
    /// Its text as a frame (`MSG_TEXT`).
    pub fn frame(&self) -> Vec<u8> {
        [&[MSG_TEXT], self.text.as_bytes()].concat()
    }
}

/// A viewer's connection, seen from the owner.
struct Peer {
    person: Person,
    conn: Connection,
    ctl: UnboundedSender<Msg>,
    queues: HashMap<u32, Queue>,
    /// The protocol version their app speaks (`WIRE`).
    wire: u8,
}

/// The owner's connection, seen from a viewer.
struct Link {
    conn: Connection,
    ctl: UnboundedSender<Msg>,
    /// The protocol version the owner's app speaks (`WIRE`).
    wire: u8,
}

/// A tab the owner shares. `sink` is what the tab's frames go into (weak: when the tab goes, so
/// does the sink, and the fan-out ends); `force` tells a website's picture loop to send again.
struct Hosted {
    info: ShareInfo,
    sink: WeakUnboundedSender<Vec<u8>>,
    force: Arc<AtomicBool>,
    tasks: Vec<JoinHandle<()>>,
    /// The one viewer driving this desktop (`may_drive`); None: the owner. Always None for a
    /// text tab, where everyone types.
    controller: Option<String>,
    whole: Whole,
    /// A website's input, on its way to the page.
    site: Option<Arc<SiteInput>>,
    /// What the log calls it, taken as it was shared: a closed tab has nothing left to ask.
    what: coop_log::Tab,
}

/// A tab shared with us. Frames reach `channel` once the UI has opened it (`coop_open_remote`).
struct Remote {
    info: ShareInfo,
    channel: Arc<Mutex<Option<Channel>>>,
    /// Who drives this desktop, as the owner last said (`Msg::Control`); "" the owner.
    controller: String,
    /// It is a website to copy from and paste into (`Msg::Site`).
    site: bool,
}

struct State {
    stage: &'static str,
    passcode: Option<(String, u64)>,
    me: Person,
    host: Person,
    /// The server's last word on who is in the ring (the owner sees every state, a viewer the approved).
    members: Vec<ApiMember>,
    /// The owner's decisions the server's list may not show yet.
    decided: Decisions,
    peers: HashMap<String, Peer>,
    link: Option<Link>,
    hosted: BTreeMap<u32, Hosted>,
    remote: BTreeMap<u32, Remote>,
    cursors: HashMap<(u32, String), (i32, i32)>,
    /// Everyone's selections on shared text tabs, by tab and person (the owner's own among them,
    /// on the owner's side, to tell viewers who join).
    selections: HashMap<(u32, String), Sel>,
    /// A viewer's selections waiting for the owner's answer (`coop_remote_select`), by number.
    asks: HashMap<u32, tokio::sync::oneshot::Sender<Picked>>,
    next_ask: u32,
    /// Asks for control of a shared desktop, (tab, who): viewers asking, on the owner's side; the
    /// desktops we asked for (with our own id), on a viewer's.
    wants: BTreeSet<(u32, String)>,
    /// When each viewer last typed or pasted in a tab (`Payload::typing`).
    typing: HashMap<(u32, String), std::time::Instant>,
    /// A viewer's: the owner said they keep a log of the ring.
    logged: bool,
}

struct Ring {
    handle: AppHandle,
    id: String,
    owner: bool,
    /// One account's computers, not a ring of people (`reach`): no passcode, no server ring, every
    /// tab shared, and whoever is let in has proved the account's data key.
    reach: bool,
    ep: Endpoint,
    /// Pro as last seen (when the ring started, then every 5 minutes): new people are let in only while it holds.
    pro: AtomicBool,
    /// A ring you started is being logged (Settings, `coop_log`; `log_setting` follows a change).
    logging: AtomicBool,
    over: AtomicBool,
    /// When the server last heard of this ring's endpoint (`renew`).
    renewed: Mutex<std::time::Instant>,
    changed: Notify,
    st: Mutex<State>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// What is decided about someone goes to the server one at a time, in order.
    telling: tokio::sync::Mutex<()>,
    /// Held while the server's list is read and taken in (`fetch_members`).
    reading: tokio::sync::Mutex<()>,
}

static CURRENT: Mutex<Option<Arc<Ring>>> = Mutex::new(None);
/// Starting or joining a ring takes a while (the network); one at a time.
static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn current() -> Option<Arc<Ring>> {
    CURRENT.lock().unwrap().clone()
}

fn token(handle: &AppHandle) -> Res<Secret> {
    let t = handle.state::<App>().settings.lock().unwrap().sync_token.clone();
    if t.is_empty() { Err(SIGN_IN.into()) } else { Ok(t) }
}

/// A call to the ring routes with the signed-in token.
pub(crate) async fn call(
    handle: &AppHandle,
    method: reqwest::Method,
    path: &str,
    body: Option<serde_json::Value>,
) -> anyhow::Result<serde_json::Value> {
    let t = token(handle).map_err(anyhow::Error::msg)?;
    sync::call("", &t, method, path, body).await
}

/// A failed call as the sentence for the person; whether the server was just away is `later`.
pub(crate) fn said(e: &anyhow::Error) -> String {
    format!("{e:#}")
}

fn later(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<sync::Trouble>(), Some(sync::Trouble::Later { .. } | sync::Trouble::Busy { .. }))
}

/// The server has this computer's key down as another account's.
fn taken(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<sync::Trouble>(), Some(sync::Trouble::Taken { .. }))
}

fn parse<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Res<T> {
    serde_json::from_value(v).map_err(|_| "The sync server's answer wasn't understood.".to_string())
}

impl Ring {
    /// The owner's ring starts "open" with Pro vouched for (the caller checked it); a viewer's
    /// waits for the owner's yes.
    fn new(handle: AppHandle, id: String, owner: bool, reach: bool, ep: Endpoint, me: Person, host: Person) -> Arc<Self> {
        let logging = AtomicBool::new(owner && !reach && handle.state::<App>().settings.lock().unwrap().coop_log);
        Arc::new(Self {
            logging,
            handle,
            id,
            owner,
            reach,
            ep,
            pro: AtomicBool::new(owner),
            over: AtomicBool::new(false),
            renewed: Mutex::new(std::time::Instant::now()),
            changed: Notify::new(),
            st: Mutex::new(State {
                stage: if owner { "open" } else { "pending" },
                passcode: None,
                me,
                host,
                members: vec![],
                decided: Decisions::default(),
                peers: HashMap::new(),
                link: None,
                hosted: BTreeMap::new(),
                remote: BTreeMap::new(),
                cursors: HashMap::new(),
                selections: HashMap::new(),
                asks: HashMap::new(),
                next_ask: 0,
                wants: BTreeSet::new(),
                typing: HashMap::new(),
                logged: false,
            }),
            tasks: Mutex::new(vec![]),
            telling: tokio::sync::Mutex::new(()),
            reading: tokio::sync::Mutex::new(()),
        })
    }

    fn st(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap()
    }

    /// Something the UI shows changed.
    fn notify(&self) {
        self.changed.notify_one();
    }

    fn keep(&self, task: JoinHandle<()>) {
        self.tasks.lock().unwrap().push(task);
    }

    fn hello(&self) -> Hello {
        let me = self.st().me.clone();
        Hello { user_id: me.id, name: me.name, image_url: me.image, wire: WIRE }
    }

    /// Everything the UI shows, as of now.
    fn payload(&self) -> Payload {
        let st = self.st();
        let who = |p: &Person| (p.name.clone(), p.image.clone());
        let mut people: HashMap<&str, (String, Option<String>)> = HashMap::new();
        people.insert(&st.host.id, who(&st.host));
        for m in &st.members {
            people.insert(&m.id, (m.name.clone(), m.image.clone()));
        }
        let mut members = vec![MemberOut {
            id: st.host.id.clone(),
            name: st.host.name.clone(),
            image: st.host.image.clone(),
            state: "approved".into(),
            owner: true,
            you: self.owner,
            online: true,
            view_only: false,
            route: None,
            ms: None,
            untold: false,
        }];
        if let Some((way, ms)) = st.link.as_ref().and_then(|l| route(&l.conn)) {
            (members[0].route, members[0].ms) = (Some(way), Some(ms));
        }
        for m in st.members.iter().filter(|m| m.id != st.host.id) {
            let way = st.peers.get(&m.id).and_then(|p| route(&p.conn));
            members.push(MemberOut {
                id: m.id.clone(),
                name: m.name.clone(),
                image: m.image.clone(),
                state: m.state.clone(),
                owner: false,
                you: !self.owner && m.id == st.me.id,
                online: st.peers.contains_key(&m.id) || (!self.owner && st.link.is_some()),
                view_only: m.view_only,
                route: way.map(|w| w.0),
                ms: way.map(|w| w.1),
                untold: self.logging.load(Relaxed) && st.peers.get(&m.id).is_some_and(|p| p.wire < needs(&Msg::Log(true))),
            });
        }
        let (passcode, passcode_until) = st.passcode.clone().map_or((None, 0), |(c, u)| (Some(c), u));
        let mut cursors: Vec<CursorOut> = st
            .cursors
            .iter()
            .filter_map(|((tab, user), (col, row))| {
                let (name, image) = people.get(user.as_str())?.clone();
                Some(CursorOut { tab: *tab, user_id: user.clone(), name, image, col: *col, row: *row })
            })
            .collect();
        cursors.sort_by(|a, b| (a.tab, &a.user_id).cmp(&(b.tab, &b.user_id)));
        let mut selections: Vec<SelOut> = st
            .selections
            .iter()
            .filter(|((_, user), _)| *user != st.me.id)
            .map(|((tab, user), (a, b, block))| SelOut { tab: *tab, user_id: user.clone(), a: *a, b: *b, block: *block })
            .collect();
        selections.sort_by(|a, b| (a.tab, &a.user_id).cmp(&(b.tab, &b.user_id)));
        let control = if self.owner {
            st.hosted.iter().filter_map(|(t, h)| h.controller.clone().map(|u| ControlOut { tab: *t, user_id: u })).collect()
        } else {
            st.remote
                .values()
                .filter(|r| !r.controller.is_empty())
                .map(|r| ControlOut { tab: r.info.tab, user_id: r.controller.clone() })
                .collect()
        };
        Payload {
            ring: Some(RingOut {
                id: self.id.clone(),
                passcode,
                passcode_until,
                owner: self.owner,
                state: st.stage,
                members,
                reach: self.reach,
                logged: if self.owner { self.logging.load(Relaxed) } else { st.logged },
            }),
            shared: st.hosted.keys().copied().collect(),
            remote: st
                .remote
                .values()
                .map(|r| RemoteOut {
                    id: r.info.tab,
                    title: r.info.title.clone(),
                    kind: r.info.kind,
                    cols: r.info.cols,
                    rows: r.info.rows,
                    w: r.info.w,
                    h: r.info.h,
                    owner_name: st.host.name.clone(),
                    site: r.site,
                })
                .collect(),
            cursors,
            selections,
            control,
            wants: st.wants.iter().map(|(t, u)| ControlOut { tab: *t, user_id: u.clone() }).collect(),
            typing: st.typing.iter().filter(|(_, at)| at.elapsed() < TYPING).map(|((t, u), _)| ControlOut { tab: *t, user_id: u.clone() }).collect(),
            ended: None,
            message: None,
        }
    }

    /// A row for the log, when this ring is logged: `user`'s (their name as the ring shows it),
    /// about `tab`.
    fn log(&self, event: Event, user: &str, tab: Option<coop_log::Tab>, note: &str) {
        if !self.logging.load(Relaxed) {
            return;
        }
        let name = if user.is_empty() { String::new() } else { line(&self.person(user).0) };
        coop_log::add(&self.id, Row { name, account: user.into(), tab, note: note.into(), ..Row::new(event) });
    }

    /// The same about shared tab `tab`: named as it was when shared, or as you have renamed it since.
    fn log_on(&self, event: Event, user: &str, tab: u32) {
        let label = crate::tray::tab_label(tab);
        let what = self.st().hosted.get_mut(&tab).map(|h| {
            if let Some(name) = label {
                h.what.name = line(&name);
            }
            h.what.clone()
        });
        self.log(event, user, what, "");
    }

    /// The owner's own account, for the rows about the ring itself.
    fn owner_id(&self) -> String {
        self.st().host.id.clone()
    }

    /// The ring is over, for the reason given (None: the person ended or left it themselves). Closes
    /// every connection, stops sharing, tells the UI. Safe to call from any of the ring's own tasks:
    /// it does not wait for anything.
    fn finish(self: &Arc<Self>, reason: Option<&str>, message: &str) {
        if self.over.swap(true, Relaxed) {
            return;
        }
        self.log(Event::Ended, &self.owner_id(), None, reason.unwrap_or_default());
        {
            let mut cur = CURRENT.lock().unwrap();
            if cur.as_ref().is_some_and(|c| Arc::ptr_eq(c, self)) {
                *cur = None;
            }
        }
        let (peers, link, hosted) = {
            let mut st = self.st();
            st.remote.clear();
            st.cursors.clear();
            st.selections.clear();
            st.wants.clear();
            (std::mem::take(&mut st.peers), st.link.take(), std::mem::take(&mut st.hosted))
        };
        let code = if reason == Some("kicked") { KICKED } else { ENDED };
        for p in peers.values() {
            let _ = p.ctl.send(Msg::Ended);
            p.conn.close(code.into(), b"ended");
        }
        if let Some(l) = link {
            l.conn.close(LEFT.into(), b"left");
        }
        for (tab, h) in hosted {
            h.tasks.iter().for_each(JoinHandle::abort);
            self.shut(tab, &h);
            with_tab(&self.handle, tab, |t| share_tab(t, None));
        }
        let _ = self.handle.emit(
            "coop",
            &Payload {
                ended: reason.map(str::to_string),
                message: (!message.is_empty()).then(|| message.to_string()),
                ..Default::default()
            },
        );
        self.tasks.lock().unwrap().iter().for_each(JoinHandle::abort);
        let ep = self.ep.clone();
        spawn(async move { ep.close().await });
        // A computer that stood by is off the account's list at once, however it stopped (turned
        // off, locked, a ring started here): its endpoint is gone, so nobody should dial it. If
        // the server doesn't hear, it drops the entry itself three minutes on.
        if self.reach && self.owner {
            let (handle, path) = (self.handle.clone(), format!("/v1/coop/devices/{}", self.id));
            spawn(async move {
                let _ = call(&handle, reqwest::Method::DELETE, &path, None).await;
            });
        }
    }

    /// Tells the UI whenever something changed, at most 20 times a second.
    async fn emitter(self: Arc<Self>) {
        loop {
            self.changed.notified().await;
            let _ = self.handle.emit("coop", &self.payload());
            tokio::time::sleep(EMIT_EVERY).await;
        }
    }

    // ---- the owner ----

    /// Asks the server who is in the ring now.
    async fn fetch_members(&self) -> anyhow::Result<()> {
        // One read at a time: an older answer arriving last would read as people leaving and asking.
        let _one = self.reading.lock().await;
        let look = self.st().decided.look();
        let v = call(&self.handle, reqwest::Method::GET, &format!("/v1/coop/rings/{}", self.id), None).await?;
        let mut r: ApiRing = serde_json::from_value(v)?;
        let mut st = self.st();
        if !st.decided.listed(look, &mut r.members) {
            return Ok(());
        }
        st.host = r.owner;
        let was = std::mem::replace(&mut st.members, r.members);
        let now = st.members.clone();
        if let Some(code) = r.passcode {
            st.passcode = Some((code, r.passcode_until));
        }
        drop(st);
        for (event, m) in list_changes(&was, &now) {
            // By the list's own name for them: who left isn't on the new one.
            if self.logging.load(Relaxed) {
                coop_log::add(&self.id, Row { name: line(&m.name), account: m.id.clone(), ..Row::new(event) });
            }
        }
        self.cut_out();
        Ok(())
    }

    /// Whoever is no longer listed as approved (removed, or left) is cut off here too.
    fn cut_out(&self) {
        let mut st = self.st();
        let out: Vec<String> = st
            .peers
            .keys()
            .filter(|id| !st.members.iter().any(|m| &m.id == *id && m.state == "approved"))
            .cloned()
            .collect();
        let cut: Vec<(Peer, bool)> = out
            .into_iter()
            .filter_map(|id| {
                st.cursors.retain(|(_, u), _| *u != id);
                let kicked = st.members.iter().any(|m| m.id == id && m.state == "kicked");
                st.peers.remove(&id).map(|p| (p, kicked))
            })
            .collect();
        drop(st);
        for (p, kicked) in cut {
            let _ = p.ctl.send(if kicked { Msg::Kicked } else { Msg::Ended });
            p.conn.close(if kicked { KICKED } else { LEFT }.into(), b"removed");
            self.gone(&p.person.id);
        }
        self.notify();
    }

    /// Tells the server what it hasn't heard of the owner's decisions. The first refusal comes back;
    /// what wasn't heard stays, for the next time (`coop_refresh`, `idle_watch`).
    async fn hand_on(&self) -> anyhow::Result<()> {
        let _one = self.telling.lock().await;
        let unheard = self.st().decided.unheard();
        let mut refused = Ok(());
        for (user, no, kicked) in unheard {
            let path = format!("/v1/coop/rings/{}/members/{user}", self.id);
            let body = if kicked {
                serde_json::json!({ "state": "kicked" })
            } else {
                serde_json::json!({ "state": "approved", "view_only": true })
            };
            match call(&self.handle, reqwest::Method::POST, &path, Some(body)).await {
                Ok(_) => self.st().decided.hear(no),
                Err(e) if later(&e) => return Err(e),
                Err(e) => refused = refused.and(Err(e)),
            }
        }
        refused
    }

    /// Tells the server the ring is over, on a task of its own: the ring's own ones end with it.
    fn end_there(&self) {
        let (handle, path) = (self.handle.clone(), format!("/v1/coop/rings/{}", self.id));
        spawn(async move {
            let _ = call(&handle, reqwest::Method::DELETE, &path, None).await;
        });
    }

    /// Accepts connections; each is greeted, and let in only if the server lists it as approved.
    async fn accept_loop(self: Arc<Self>) {
        while let Some(incoming) = self.ep.accept().await {
            let ring = self.clone();
            spawn(async move { ring.serve(incoming).await });
        }
    }

    async fn serve(self: Arc<Self>, incoming: Incoming) {
        let Ok(conn) = incoming.await else { return };
        // Whatever the reason, a refused peer is told nothing about the ring.
        if self.greet(&conn).await.is_err() {
            conn.close(REFUSED.into(), b"refused");
        }
    }

    /// One viewer's connection from its Hello to its end.
    async fn greet(self: &Arc<Self>, conn: &Connection) -> Res<()> {
        let (send, recv, person, wire) = if self.reach {
            match self.admit_own(conn).await? {
                Some(let_in) => let_in,
                None => return Ok(()),
            }
        } else {
            self.admit_member(conn).await?
        };
        self.host_peer(conn, send, recv, person, wire).await
    }

    /// A ring's opening: the Hello of a person the server lists as approved, from their address.
    async fn admit_member(self: &Arc<Self>, conn: &Connection) -> Res<(SendStream, RecvStream, Person, u8)> {
        let node = conn.remote_id().to_string();
        if !self.pro.load(Relaxed) {
            return Err(NEEDS_PRO.into());
        }
        // A person approved a moment ago may not be in the last list yet: ask the server once.
        let known = |me: &Self| {
            me.st().members.iter().any(|m| m.state == "approved" && m.node.as_ref().is_some_and(|n| n.id == node))
        };
        if !known(self) {
            let _ = self.fetch_members().await;
        }
        let members = self.st().members.clone();
        let (send, recv, hello) = open_host(conn, &self.hello(), |h| admit(&members, &node, &h.user_id).map(|_| ())).await?;
        let m = admit(&members, &node, &hello.user_id)?.clone();
        Ok((send, recv, Person { id: m.id, name: m.name, image: m.image }, hello.wire))
    }

    /// A let-in viewer's connection until it ends: they get every shared tab, and what they send is
    /// theirs (`on_peer`).
    async fn host_peer(
        self: &Arc<Self>,
        conn: &Connection,
        send: SendStream,
        mut recv: RecvStream,
        person: Person,
        wire: u8,
    ) -> Res<()> {
        let answered = Arc::new(Notify::new());
        let ctl = control_writer(send, answered.clone());
        let node = conn.remote_id().to_string();
        let shares = {
            let mut st = self.st();
            // The opening took a while (the other end sets its pace): they may have been taken out,
            // or this computer locked, since they were looked up. Asked again under the lock that
            // lets them in, so whoever takes them out from here on finds them connected.
            let still = if self.reach {
                !crate::lock::is_locked() && Own::load().guest.iter().any(|p| p.id == node)
            } else {
                admit(&st.members, &node, &person.id).is_ok()
            };
            if !still {
                return Err("They were taken out meanwhile.".into());
            }
            if self.over.load(Relaxed) || (!st.peers.contains_key(&person.id) && st.peers.len() >= MAX_PEERS) {
                return Err("The ring is full.".into());
            }
            let mut peer = Peer {
                person: person.clone(),
                conn: conn.clone(),
                ctl: ctl.clone(),
                queues: HashMap::new(),
                wire,
            };
            let tabs: Vec<ShareInfo> = st.hosted.values().map(|h| h.info.clone()).collect();
            for info in &tabs {
                self.add_queue(&mut peer, info.tab);
            }
            // The same person coming back (the network changed) replaces their old connection.
            if let Some(old) = st.peers.insert(person.id.clone(), peer) {
                old.conn.close(REFUSED.into(), b"replaced");
            }
            // No server lists one account's computers as members: the one connected is the list.
            if self.reach && !st.members.iter().any(|m| m.id == person.id) {
                st.members.push(ApiMember {
                    id: person.id.clone(),
                    name: person.name.clone(),
                    image: None,
                    state: "approved".into(),
                    node: None,
                    view_only: false,
                });
            }
            tabs
        };
        if !self.reach {
            self.give(&person.id, Msg::Log(self.logging.load(Relaxed)));
        }
        for info in &shares {
            let m = Msg::Share(info.clone());
            if wire >= needs(&m) {
                let _ = ctl.send(m);
            }
        }
        self.log(Event::Connected, &person.id, None, "");
        spawn(self.clone().watch_route(person.id.clone(), conn.clone()));
        // Every viewer starts from the same state as the owner's window: whole frames again,
        // everyone's selections, and who drives each desktop.
        for info in &shares {
            self.refresh(info.tab);
        }
        let sels: Vec<_> = self.st().selections.iter().map(|((t, u), s)| (*t, u.clone(), *s)).collect();
        for (tab, user_id, sel) in sels.into_iter().filter(|(_, u, _)| *u != person.id) {
            self.give(&person.id, Msg::Selected { tab, user_id, sel: Some(sel) });
        }
        let held: Vec<(u32, String)> =
            self.st().hosted.iter().filter_map(|(t, h)| h.controller.clone().map(|u| (*t, u))).collect();
        for (tab, user_id) in held {
            self.give(&person.id, Msg::Control { tab, user_id });
        }
        let sites: Vec<u32> = self.st().hosted.iter().filter(|(_, h)| h.site.is_some()).map(|(t, _)| *t).collect();
        for tab in sites {
            self.give(&person.id, Msg::Site { tab });
        }
        if self.reach {
            self.open_all().await;
        }
        self.notify();

        let stable = conn.stable_id();
        // No guest keeps the owner's app busy: past 400 messages in a second (typing and a moving
        // pointer are a few dozen) the rest of that second are dropped.
        let (mut since, mut count) = (std::time::Instant::now(), 0u32);
        while let Some(m) = next_msg(conn, &mut recv).await {
            if since.elapsed() >= Duration::from_secs(1) {
                (since, count) = (std::time::Instant::now(), 0);
            }
            count += 1;
            if count <= 400 {
                let copy = wire >= 2 && matches!(m, Msg::Copy { .. });
                self.on_peer(&person, m);
                // Nothing more is taken from them until their copy's answer is on its way: answers
                // nobody reads would pile up here, half a megabyte each.
                if copy {
                    tokio::select! {
                        _ = answered.notified() => tokio::time::sleep(COPY_PACE).await,
                        _ = conn.closed() => {}
                    }
                }
            }
        }
        let mut st = self.st();
        if st.peers.get(&person.id).is_some_and(|p| p.conn.stable_id() == stable) {
            st.peers.remove(&person.id);
            if self.reach {
                st.members.retain(|m| m.id != person.id);
            }
            st.cursors.retain(|(_, u), _| *u != person.id);
            let gone: Vec<_> = st.peers.values().map(|p| p.ctl.clone()).collect();
            let tabs: Vec<u32> = st.hosted.keys().copied().collect();
            drop(st);
            // Closed on purpose by them, or just gone.
            let left = matches!(conn.close_reason(), Some(iroh::endpoint::ConnectionError::ApplicationClosed(a)) if u64::from(a.error_code) == u64::from(LEFT));
            self.log(if left { Event::Left } else { Event::Lost }, &person.id, None, "");
            for c in gone {
                for tab in &tabs {
                    let _ = c.send(Msg::Cursor { tab: *tab, user_id: person.id.clone(), col: -1, row: -1 });
                }
            }
            self.gone(&person.id);
        }
        Ok(())
    }

    /// Logs the way `user`'s connection goes, and each change of it, while it lasts.
    async fn watch_route(self: Arc<Self>, user: String, conn: Connection) {
        let mut last = "";
        while !self.over.load(Relaxed) && conn.close_reason().is_none() {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Some((way, _)) = route(&conn).filter(|(way, _)| *way != last && conn.close_reason().is_none()) {
                last = way;
                self.log(Event::Route, &user, None, way);
            }
        }
    }

    /// Who drives shared desktop `tab` from now: viewer `user` (connected), or the owner again when
    /// `user` is empty. Everyone in the ring hears, and the ask this answers is done.
    fn control(&self, tab: u32, user: &str) -> Res<()> {
        let was = {
            let mut st = self.st();
            if !user.is_empty() && !may_take_part(st.peers.contains_key(user), &st.members, user) {
                let watching = st.members.iter().any(|m| m.id == user && m.view_only);
                return Err(if watching {
                    "That person is in the ring to watch. Let them type first.".into()
                } else {
                    "That person isn't connected to the ring.".into()
                });
            }
            let h = st.hosted.get_mut(&tab).ok_or("That tab isn't shared.")?;
            if h.info.kind == Shape::Text {
                return Err("A shared terminal has no control to give: everyone types.".into());
            }
            let was = std::mem::replace(&mut h.controller, (!user.is_empty()).then(|| user.to_string()));
            st.wants.retain(|(t, u)| !(*t == tab && u == user));
            was
        };
        let lost = was.as_deref().is_some_and(|w| w != user);
        if let Some(w) = was.as_deref().filter(|_| lost) {
            self.log_on(Event::ControlBack, w, tab);
        }
        if !user.is_empty() && was.as_deref() != Some(user) {
            self.log_on(Event::ControlGiven, user, tab);
        }
        // Before anyone hears of it, so what the next one presses isn't let go.
        if lost {
            self.let_go(tab);
        }
        self.tell(tab, user);
        self.notify();
        Ok(())
    }

    /// The viewer who drove shared desktop `tab` doesn't any more: the keys and buttons they held are
    /// let go, since their own releases are refused from now on.
    fn let_go(&self, tab: u32) {
        let site = self.st().hosted.get(&tab).and_then(|h| h.site.clone());
        match site {
            Some(site) => site.release(),
            None => self.desktop(tab, rdp::Input::Release, None),
        }
    }

    /// The same as tab `tab` stops being shared.
    fn shut(&self, tab: u32, h: &Hosted) {
        if let Some(site) = &h.site {
            site.end();
        } else if h.controller.is_some() {
            self.desktop(tab, rdp::Input::Release, None);
        }
    }

    /// An event for shared desktop `tab`: a website takes it through its queue (`site`), a BMC
    /// console through its page (web.rs), RDP and VNC as the owner's own.
    fn desktop(&self, tab: u32, ev: rdp::Input, site: Option<&SiteInput>) {
        if let Some(site) = site {
            return site.push(web::Act::Hands(ev));
        }
        if web::console(tab) == Some(true) {
            let _ = web::console_input(&self.handle, tab, &[ev]);
            return;
        }
        with_tab(&self.handle, tab, |t| match t {
            Tab::Rdp(t) => t.input(ev),
            Tab::Vnc(t) => t.input(ev),
            Tab::Term(_) | Tab::Files(_) | Tab::Local(_) => {}
        });
    }

    /// Tells every viewer who drives desktop `tab` now ("" the owner).
    fn tell(&self, tab: u32, user_id: &str) {
        let ids: Vec<String> = self.st().peers.keys().cloned().collect();
        for id in ids {
            self.give(&id, Msg::Control { tab, user_id: user_id.into() });
        }
    }

    /// Viewer `user` asks for control of desktop `tab` (`want`), or gives it back or withdraws the
    /// ask. The owner's window shows the ask; giving it back needs no yes.
    fn asked(&self, tab: u32, user: &str, want: bool) {
        // Your own other computer needs nobody's yes (and nobody may be here to give it).
        if self.reach && want {
            let _ = self.control(tab, user);
            return;
        }
        let mut new = false;
        let holds = {
            let mut st = self.st();
            if want && !may_take_part(st.peers.contains_key(user), &st.members, user) {
                return;
            }
            let Some(h) = st.hosted.get(&tab).filter(|h| h.info.kind != Shape::Text) else { return };
            let holds = h.controller.as_deref() == Some(user);
            if want && !holds {
                new = st.wants.insert((tab, user.to_string()));
            } else {
                st.wants.remove(&(tab, user.to_string()));
            }
            holds
        };
        if new {
            self.log_on(Event::ControlAsked, user, tab);
        }
        if !want && holds {
            let _ = self.control(tab, "");
        }
        self.notify();
    }

    /// Turns down viewer `user`'s ask for control of desktop `tab`; they're told.
    fn decline(&self, tab: u32, user: &str) {
        if self.st().wants.remove(&(tab, user.to_string())) {
            self.log_on(Event::ControlDeclined, user, tab);
        }
        self.give(user, Msg::Ask { tab, want: false });
        self.notify();
    }

    /// `user`'s selection on shared tab `tab` changed (None: gone): kept, and told to everyone else
    /// in the ring who can read it. Nothing while xtermium is locked.
    fn selected(&self, tab: u32, user: &str, sel: Option<Sel>) {
        if crate::lock::is_locked() {
            return;
        }
        let others: Vec<String> = {
            let mut st = self.st();
            if !st.hosted.contains_key(&tab) {
                return;
            }
            let key = (tab, user.to_string());
            match sel {
                Some(s) => st.selections.insert(key, s),
                None => st.selections.remove(&key),
            };
            st.peers.keys().filter(|id| *id != user).cloned().collect()
        };
        for id in others {
            self.give(&id, Msg::Selected { tab, user_id: user.into(), sel });
        }
        self.notify();
    }

    /// Someone left or was taken out: their selections go, here and for the others, the desktops
    /// they drove are the owner's again, and their asks are forgotten.
    fn gone(&self, user: &str) {
        let (tabs, ids, drove) = {
            let mut st = self.st();
            let tabs: Vec<u32> = st.selections.keys().filter(|(_, u)| u == user).map(|(t, _)| *t).collect();
            st.selections.retain(|(_, u), _| u != user);
            st.wants.retain(|(_, u)| u != user);
            let drove: Vec<u32> = st
                .hosted
                .iter_mut()
                .filter(|(_, h)| h.controller.as_deref() == Some(user))
                .map(|(t, h)| {
                    h.controller = None;
                    *t
                })
                .collect();
            (tabs, st.peers.keys().cloned().collect::<Vec<_>>(), drove)
        };
        for tab in tabs {
            for id in &ids {
                self.give(id, Msg::Selected { tab, user_id: user.into(), sel: None });
            }
        }
        for tab in drove {
            self.log_on(Event::ControlBack, user, tab);
            self.let_go(tab);
            self.tell(tab, "");
        }
        self.notify();
    }

    /// A new frame stream for one viewer and one tab.
    fn add_queue(self: &Arc<Self>, peer: &mut Peer, tab: u32) {
        let (q, rx) = Queue::new();
        let ring = self.clone();
        spawn(frame_writer(peer.conn.clone(), tab, rx, q.counters(), move || ring.refresh(tab)));
        peer.queues.insert(tab, q);
    }

    /// What a verified viewer sent. Their user id is the one the server gave their address, never
    /// one they wrote.
    fn on_peer(self: &Arc<Self>, from: &Person, m: Msg) {
        match m {
            Msg::Input { tab, input } => self.drive(tab, &from.id, input),
            Msg::Ask { tab, want } => self.asked(tab, &from.id, want),
            // (Always answered: nothing more is read from them before that.)
            Msg::Copy { ask, tab, a, b, unit, .. } if self.st().hosted.get(&tab).is_some_and(|h| h.site.is_some()) => {
                let (to, got) = tokio::sync::oneshot::channel();
                if let Some(site) = self.driven(tab, &from.id) {
                    site.push(web::Act::Copy { cut: unit == 1, to });
                }
                let (ring, user) = (self.clone(), from.id.clone());
                spawn(async move {
                    let got = tokio::time::timeout(SITE_COPY, got).await.ok().and_then(Result::ok);
                    // The page may have taken seconds, and the control may be someone else's by now.
                    let (text, cut) = clip(got.filter(|_| ring.driven(tab, &user).is_some()).unwrap_or_default());
                    ring.give(&user, Msg::Selection { ask, a, b, text, cut });
                });
            }
            Msg::Copy { ask, tab, a, b, block, unit } => {
                let ((a, b), text) = self.pick(tab, (a, b), block, unit);
                let (text, cut) = clip(text.unwrap_or_default());
                self.give(&from.id, Msg::Selection { ask, a, b, text, cut });
            }
            Msg::Refresh { tab } => self.refresh(tab),
            Msg::Selected { tab, sel, .. } => self.selected(tab, &from.id, sel),
            Msg::Click { tab, col, row, button, .. } => {
                if !self.st().hosted.contains_key(&tab) {
                    return;
                }
                self.clicked(tab, &from.id, col, row, button);
            }
            Msg::Cursor { tab, col, row, .. } => {
                let mut st = self.st();
                if !st.hosted.contains_key(&tab) {
                    return;
                }
                if col < 0 || row < 0 {
                    st.cursors.remove(&(tab, from.id.clone()));
                } else {
                    st.cursors.insert((tab, from.id.clone()), (col, row));
                }
                let others: Vec<_> =
                    st.peers.values().filter(|p| p.person.id != from.id).map(|p| p.ctl.clone()).collect();
                drop(st);
                for c in others {
                    let _ = c.send(Msg::Cursor { tab, user_id: from.id.clone(), col, row });
                }
                self.notify();
            }
            _ => {}
        }
    }

    /// Sends a viewer `m`, if their app can read it.
    fn give(&self, user: &str, m: Msg) {
        if let Some(p) = self.st().peers.get(user).filter(|p| p.wire >= needs(&m)) {
            let _ = p.ctl.send(m);
        }
    }

    /// Who `id` is, as the ring knows them: the owner, a member, or a stranger with no name.
    fn person(&self, id: &str) -> (String, Option<String>) {
        let st = self.st();
        if st.host.id == id {
            return (st.host.name.clone(), st.host.image.clone());
        }
        st.members.iter().find(|m| m.id == id).map(|m| (m.name.clone(), m.image.clone())).unwrap_or_default()
    }

    /// Someone clicked over shared tab `tab` (the owner's side): everyone else hears, and the UI draws it.
    fn clicked(&self, tab: u32, user: &str, col: i32, row: i32, button: u8) {
        let others: Vec<String> = self.st().peers.keys().filter(|p| *p != user).cloned().collect();
        for id in others {
            self.give(&id, Msg::Click { tab, user_id: user.into(), col, row, button });
        }
        self.show_click(tab, user, col, row, button);
    }

    /// Tells the UI of a click, to draw at once (not in the payload: it is a moment, not a state).
    fn show_click(&self, tab: u32, user: &str, col: i32, row: i32, button: u8) {
        if user == self.st().me.id {
            return;
        }
        let (name, _) = self.person(user);
        let _ = self.handle.emit("coop-click", &ClickOut { tab, user_id: user.into(), name, col, row, button });
    }

    /// Where the owner's own pointer is over a shared tab (negative: gone): every viewer hears.
    fn my_cursor(&self, tab: u32, col: i32, row: i32) {
        let st = self.st();
        if !st.hosted.contains_key(&tab) {
            return;
        }
        let me = st.me.id.clone();
        for p in st.peers.values() {
            let _ = p.ctl.send(Msg::Cursor { tab, user_id: me.clone(), col, row });
        }
    }

    /// The owner's own click over a shared tab: every viewer whose app draws clicks hears.
    fn my_click(&self, tab: u32, col: i32, row: i32, button: u8) {
        let me = self.st().me.id.clone();
        if !self.st().hosted.contains_key(&tab) {
            return;
        }
        let ids: Vec<String> = self.st().peers.keys().cloned().collect();
        for id in ids {
            self.give(&id, Msg::Click { tab, user_id: me.clone(), col, row, button });
        }
    }

    /// A viewer's own selection in a shared text tab, widened and read (`term::Tab::pick`); the
    /// tab's own selection stays as it is. Nothing while xtermium is locked.
    fn pick(&self, tab: u32, (a, b): (At, At), block: bool, unit: u8) -> ((At, At), Option<String>) {
        let none = ((a, b), None);
        if crate::lock::is_locked() || !self.st().hosted.contains_key(&tab) {
            return none;
        }
        let cell = |(r, c): At| (r.clamp(isize::MIN as i64, isize::MAX as i64) as isize, c as usize);
        let at = |(r, c): (isize, usize)| (r as i64, c as u32);
        with_tab(&self.handle, tab, |t| match t {
            Tab::Term(t) => {
                let ((a, b), text) = t.pick(cell(a), cell(b), block, unit, self.reach);
                ((at(a), at(b)), text)
            }
            _ => none.clone(),
        })
        .unwrap_or(none)
    }

    /// Shared website `tab`'s input, if viewer `from` may use it now: theirs is the control
    /// (`may_drive`, as for its keys), and xtermium isn't locked.
    fn driven(&self, tab: u32, from: &str) -> Option<Arc<SiteInput>> {
        if crate::lock::is_locked() {
            return None;
        }
        let st = self.st();
        let h = st.hosted.get(&tab)?;
        let watching = !may_take_part(st.peers.contains_key(from), &st.members, from);
        let drives = may_drive(h.controller.as_deref(), from, &Hands::Desktop(vec![]), watching);
        h.site.clone().filter(|_| drives)
    }

    /// Viewer `from` types, pastes or clicks in a shared tab: the owner's own paths for it, unless the
    /// owner has locked xtermium, or it is a desktop someone else drives (`may_drive`). Never through
    /// broadcast, never to or from the owner's clipboard, never the owner's selection.
    fn drive(&self, tab: u32, from: &str, hands: Hands) {
        if crate::lock::is_locked() {
            return;
        }
        let (controller, site, watching) = {
            let st = self.st();
            match st.hosted.get(&tab) {
                Some(h) => (
                    h.controller.clone(),
                    h.site.clone(),
                    !may_take_part(st.peers.contains_key(from), &st.members, from),
                ),
                None => return,
            }
        };
        if !may_drive(controller.as_deref(), from, &hands, watching) {
            return;
        }
        let what = acted(&hands);
        // An editor tab: its page takes the text (TextFile.svelte), and tells the ring what it holds then.
        if let Hands::Doc(text) = hands {
            if text.len() <= MAX_COPY && self.handle.state::<App>().texts.lock().unwrap().contains_key(&tab) {
                let _ = self.handle.emit("text-tab-edit", serde_json::json!({ "id": tab, "text": text }));
                self.did(tab, from, what);
            }
            return;
        }
        if let Hands::Desktop(json) = hands {
            if let Some(ev) = viewers_input(&json) {
                self.desktop(tab, ev, site.as_deref());
                self.did(tab, from, what);
            }
            return;
        }
        if let (Some(_), Hands::Paste(text)) = (&site, &hands) {
            if let Some(site) = self.driven(tab, from).filter(|_| paste_ok(text).is_ok()) {
                site.push(web::Act::Paste(text.clone()));
                self.did(tab, from, what);
            }
            return;
        }
        let app = self.handle.state::<App>();
        let mut tabs = app.tabs.lock().unwrap();
        let mut done = true;
        match (tabs.get_mut(&tab), hands) {
            (Some(Tab::Term(t)), Hands::Key(k)) => {
                // A session that ended asks for R to restart: that stays with the owner.
                if t.alive()
                    && key_ok(&k)
                    && let Some(ev) = t.key(&k)
                {
                    t.apply(&[ev]);
                } else {
                    done = false;
                }
            }
            (Some(Tab::Term(t)), Hands::Text(s)) => t.apply(&term::typed(&s.chars().take(4096).collect::<String>())),
            (Some(Tab::Term(t)), Hands::Paste(s)) if paste_ok(&s).is_ok() => t.paste(&s),
            (Some(Tab::Term(t)), Hands::Mouse(m, cw, ch)) => t.mouse_remote(&m, (cw, ch)),
            _ => done = false,
        }
        drop(tabs);
        if done {
            self.did(tab, from, what);
        }
    }

    /// Viewer `from` did something in shared tab `tab`: counted in the log, and shown as typing.
    fn did(&self, tab: u32, from: &str, what: Option<Event>) {
        let Some(what) = what else { return };
        if what != Event::Clicked {
            let new = self.st().typing.insert((tab, from.to_string()), std::time::Instant::now()).is_none_or(|at| at.elapsed() >= TYPING);
            if new {
                self.notify();
            }
        }
        self.log_on(what, from, tab);
    }

    /// Sends a shared tab whole again to everyone watching it, now or a moment later (`Whole`).
    fn refresh(self: &Arc<Self>, tab: u32) {
        let asked = self.st().hosted.get_mut(&tab).and_then(|h| h.whole.ask(std::time::Instant::now()));
        match asked {
            None => {}
            Some(Duration::ZERO) => self.send_whole(tab),
            Some(wait) => {
                let ring = self.clone();
                spawn(async move {
                    tokio::time::sleep(wait).await;
                    if let Some(h) = ring.st().hosted.get_mut(&tab) {
                        h.whole.sent(std::time::Instant::now());
                    }
                    ring.send_whole(tab);
                });
            }
        }
    }

    fn send_whole(&self, tab: u32) {
        let (sink, force) = {
            let st = self.st();
            match st.hosted.get(&tab) {
                Some(h) => (h.sink.upgrade(), h.force.clone()),
                None => return,
            }
        };
        force.store(true, Relaxed);
        if let Some(sink) = sink {
            // An editor tab's text goes whole again.
            if let Some(t) = self.handle.state::<App>().texts.lock().unwrap().get(&tab) {
                let _ = sink.send(t.frame());
                return;
            }
            with_tab(&self.handle, tab, |t| share_tab(t, Some(sink)));
        }
    }

    /// Starts sharing a tab: viewers are told, each gets a stream, the tab starts feeding the sink.
    async fn share(self: &Arc<Self>, tab: u32) -> Res<()> {
        if self.st().hosted.contains_key(&tab) {
            return Ok(());
        }
        let (info, feed) = describe(&self.handle, tab)?;
        let what = log_tab(&self.handle, tab);
        let (tx, rx) = unbounded_channel::<Vec<u8>>();
        let force = Arc::new(AtomicBool::new(true));
        let mut tasks = vec![spawn(self.clone().fan_out(tab, rx))];
        if matches!(feed, Feed::Site | Feed::Console) {
            tasks.push(spawn(self.clone().shoot(tab, tx.clone(), force.clone(), feed)));
            tasks.push(spawn(self.clone().point(tab)));
        }
        let site = (feed == Feed::Site).then(|| {
            let (site, handle) = (Arc::new(SiteInput::default()), self.handle.clone());
            let events = site.clone();
            // Not one of `tasks`: it ends by itself, once what was held is let go (`SiteInput::end`).
            spawn(async move {
                while let Some(act) = events.next().await {
                    let _ = web::site_input(&handle, tab, act).await;
                }
            });
            site
        });
        let ctls = {
            let mut st = self.st();
            // Two requests for the same tab at once: the second one gives up.
            if st.hosted.contains_key(&tab) {
                tasks.iter().for_each(JoinHandle::abort);
                if let Some(site) = site {
                    site.end();
                }
                return Ok(());
            }
            let sink = tx.downgrade();
            st.hosted.insert(tab, Hosted { info: info.clone(), sink, force, tasks, controller: None, whole: Whole::default(), site, what });
            let mut ctls = vec![];
            let ring = self.clone();
            let needs = needs(&Msg::Share(info.clone()));
            // An app too old to know this kind of tab never hears of it.
            for p in st.peers.values_mut().filter(|p| p.wire >= needs) {
                ring.add_queue(p, tab);
                ctls.push(p.ctl.clone());
            }
            ctls
        };
        for c in ctls {
            let _ = c.send(Msg::Share(info.clone()));
        }
        if feed == Feed::Site {
            let ids: Vec<String> = self.st().peers.keys().cloned().collect();
            for id in ids {
                self.give(&id, Msg::Site { tab });
            }
        }
        if feed == Feed::Page {
            // The editor's page feeds it (`text_tab_set`): it holds the sink, and gets the text now.
            let texts = self.handle.state::<App>();
            if let Some(t) = texts.texts.lock().unwrap().get_mut(&tab) {
                let _ = tx.send(t.frame());
                t.sink = Some(tx);
            }
        } else if feed == Feed::Tab {
            with_tab(&self.handle, tab, |t| share_tab(t, Some(tx)));
        }
        self.log_on(Event::Shared, "", tab);
        self.notify();
        Ok(())
    }

    /// Stops sharing a tab (or, when it closed, notices that it did).
    fn unshare(&self, tab: u32) {
        let (h, ctls) = {
            let mut st = self.st();
            let Some(h) = st.hosted.remove(&tab) else { return };
            for p in st.peers.values_mut() {
                p.queues.remove(&tab);
            }
            st.cursors.retain(|(t, _), _| *t != tab);
            st.selections.retain(|(t, _), _| *t != tab);
            st.wants.retain(|(t, _)| *t != tab);
            (h, st.peers.values().map(|p| p.ctl.clone()).collect::<Vec<_>>())
        };
        let mut what = h.what.clone();
        if let Some(name) = crate::tray::tab_label(tab) {
            what.name = line(&name);
        }
        self.log(Event::Unshared, "", Some(what), "");
        h.tasks.iter().for_each(JoinHandle::abort);
        self.shut(tab, &h);
        with_tab(&self.handle, tab, |t| share_tab(t, None));
        if let Some(t) = self.handle.state::<App>().texts.lock().unwrap().get_mut(&tab) {
            t.sink = None;
        }
        for c in ctls {
            let _ = c.send(Msg::Unshare { tab });
        }
        self.notify();
    }

    /// Hands a tab's frames to every viewer's queue. Ends when the tab is gone.
    async fn fan_out(self: Arc<Self>, tab: u32, mut rx: UnboundedReceiver<Vec<u8>>) {
        while let Some(bytes) = rx.recv().await {
            // The owner's selection, told by the terminal (term.rs `MSG_SELECTION`): for the ring.
            if bytes.first() == Some(&term::MSG_SELECTION) {
                if let Ok(picked) = serde_json::from_slice::<Option<term::Picked>>(&bytes[1..]) {
                    let me = self.st().me.id.clone();
                    self.selected(tab, &me, picked.map(sel_of));
                }
                continue;
            }
            let queues: Vec<Queue> = self.st().peers.values().filter_map(|p| p.queues.get(&tab).cloned()).collect();
            for q in queues {
                q.push(bytes.clone());
            }
        }
        self.unshare(tab);
    }

    /// A website or console tab has no frames of its own: its picture is taken (a website through
    /// its view's DevTools, Windows only; a console from its screen's canvas) as often, and as
    /// finely, as Settings › Terminal Co-op says, and sent when it changed, as `MSG_JPEG`. None is
    /// taken while nobody is connected; the first to connect gets one at once.
    async fn shoot(self: Arc<Self>, tab: u32, tx: UnboundedSender<Vec<u8>>, force: Arc<AtomicBool>, feed: Feed) {
        let (mut last, mut failed) = (vec![], 0);
        loop {
            if self.st().peers.is_empty() {
                force.store(true, Relaxed);
                tokio::time::sleep(POINT_EVERY).await;
                continue;
            }
            let (every, quality) = self.handle.state::<App>().settings.lock().unwrap().coop_quality.stream();
            let shot = match feed {
                Feed::Console => web::console_jpeg(&self.handle, tab, quality).await,
                _ => site_jpeg(&self.handle, tab, quality).await,
            };
            match shot {
                Ok(Some(jpeg)) => {
                    failed = 0;
                    if force.swap(false, Relaxed) || jpeg != last {
                        let mut m = Vec::with_capacity(1 + jpeg.len());
                        m.push(MSG_JPEG);
                        m.extend_from_slice(&jpeg);
                        if tx.send(m).is_err() {
                            return;
                        }
                        last = jpeg;
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    failed += 1;
                    if failed >= 8 {
                        return self.unshare(tab);
                    }
                }
            }
            tokio::time::sleep(every).await;
        }
    }

    /// The owner's own pointer over a shared website or console, and their clicks, read from the
    /// page (web.rs `pointer`) and sent on as everyone else's are: the view is native, so the window
    /// itself never sees the pointer over it. Ends with the share (`Hosted::tasks`).
    async fn point(self: Arc<Self>, tab: u32) {
        // `fresh`: someone is connected again, and the clicks the page kept meanwhile are old.
        let (mut last, mut fresh): (Option<(i32, i32)>, bool) = (None, true);
        loop {
            tokio::time::sleep(POINT_EVERY).await;
            if self.st().peers.is_empty() {
                (last, fresh) = (None, true);
                continue;
            }
            let Ok(seen) = web::pointer(&self.handle, tab).await else { continue };
            let at = seen.as_ref().and_then(|p| p.at).unwrap_or((-1, -1));
            if last != Some(at) {
                last = Some(at);
                self.my_cursor(tab, at.0, at.1);
            }
            for (x, y, button) in seen.map(|p| p.clicks).filter(|_| !fresh).unwrap_or_default() {
                self.my_click(tab, x, y, button);
            }
            fresh = false;
        }
    }

    /// The owner's terminal changed size: viewers follow.
    fn resized(&self, tab: u32, cols: usize, rows: usize) {
        let mut st = self.st();
        let Some(h) = st.hosted.get_mut(&tab) else { return };
        if h.info.kind != Shape::Text || (h.info.cols, h.info.rows) == (cols as u32, rows as u32) {
            return;
        }
        (h.info.cols, h.info.rows) = (cols as u32, rows as u32);
        let ctls: Vec<_> = st.peers.values().map(|p| p.ctl.clone()).collect();
        drop(st);
        for c in ctls {
            let _ = c.send(Msg::Resize { tab, cols: cols as u32, rows: rows as u32 });
        }
    }

    /// Checks Pro every five minutes and that the ring still exists; Pro gone ends the ring.
    async fn watch(self: Arc<Self>) {
        loop {
            tokio::time::sleep(PRO_EVERY).await;
            self.renew().await;
            let Ok(t) = token(&self.handle) else {
                return self.finish(Some("signed-out"), "You were signed out, so the ring ended.");
            };
            let account = sync::account("", &t).await;
            if pro_lapsed(&account) {
                self.pro.store(false, Relaxed);
                self.end_there();
                return self.finish(Some("pro"), "The ring ended because your xtermium Pro isn't active any more.");
            }
            if account.is_ok() {
                self.pro.store(true, Relaxed);
            }
            if let Err(e) = self.fetch_members().await
                && said(&e) == GONE
            {
                return self.finish(Some("ended"), GONE);
            }
        }
    }

    /// While the passcode works, or someone waits, a logged ring reads its list with the dialog
    /// closed too: a request to join is written down when it is made, not when you next look.
    async fn watch_asks(self: Arc<Self>) {
        loop {
            tokio::time::sleep(ASKS_EVERY).await;
            let open = {
                let st = self.st();
                st.passcode.as_ref().is_some_and(|(_, until)| *until > now_secs()) || st.members.iter().any(|m| m.state == "pending")
            };
            if open && self.logging.load(Relaxed) {
                let _ = self.fetch_members().await;
            }
        }
    }

    /// Ends the ring once the owner has been away from the mouse and keyboard for as long as
    /// Settings › Account and sync › Terminal Co-op allows: a ring left open is a way in. The
    /// setting is read each minute, so a change applies to the ring that is on.
    async fn idle_watch(self: Arc<Self>) {
        loop {
            tokio::time::sleep(IDLE_EVERY).await;
            let _ = self.hand_on().await;
            let minutes = self.handle.state::<App>().settings.lock().unwrap().coop_idle;
            if idle_out(minutes, idle()) {
                self.end_there();
                let long = match minutes {
                    60 => "an hour".to_string(),
                    1440 => "a day".to_string(),
                    10080 => "a week".to_string(),
                    m if m % 1440 == 0 => format!("{} days", m / 1440),
                    m => format!("{} hours", m / 60),
                };
                return self.finish(Some("idle"), &format!("The ring ended because you were away for {long}."));
            }
        }
    }

    /// Tells the server this ring's endpoint again once it is due (`RENEW_EVERY`), so the relay
    /// still lets it in after a network change days into the ring. A miss is tried again next time.
    async fn renew(&self) {
        let due = {
            let mut at = self.renewed.lock().unwrap();
            let due = at.elapsed() >= RENEW_EVERY;
            if due {
                *at = std::time::Instant::now();
            }
            due
        };
        if due {
            let body = serde_json::json!({ "id": self.ep.id().to_string() });
            let _ = call(&self.handle, reqwest::Method::POST, "/v1/coop/node", Some(body)).await;
        }
    }

    // ---- a viewer ----

    /// Waits for the owner's yes, then connects and stays up to date until the ring ends.
    async fn follow(self: Arc<Self>) {
        let mut tried = false;
        loop {
            self.renew().await;
            let polled = call(&self.handle, reqwest::Method::GET, &format!("/v1/coop/join/{}", self.id), None).await;
            let join = match polled
                .map_err(|e| (later(&e), said(&e)))
                .and_then(|v| serde_json::from_value::<ApiJoin>(v).map_err(|_| (true, String::new())))
            {
                Ok(j) => j,
                Err((true, _)) => {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
                Err((false, why)) => return self.finish(Some("ended"), &why),
            };
            match join.state.as_str() {
                "kicked" => return self.finish(Some("kicked"), "The owner removed you from the ring."),
                "ended" => return self.finish(Some("ended"), "The owner ended the ring."),
                "approved" => {
                    let ours = self.ep.id().to_string();
                    {
                        let mut st = self.st();
                        st.host = join.owner.who.clone();
                        if let Some(m) = join.members.iter().find(|m| m.node.as_ref().is_some_and(|n| n.id == ours)) {
                            st.me = Person { id: m.id.clone(), name: m.name.clone(), image: m.image.clone() };
                        }
                        st.members = join.members;
                    }
                    if !tried {
                        tried = true;
                        self.st().stage = "connecting";
                        self.notify();
                        if let Err(why) = self.connect(&join.owner).await {
                            return self.finish(Some("lost"), &why);
                        }
                    }
                    self.notify();
                }
                _ => {
                    self.st().host = join.owner.who;
                    self.notify();
                }
            }
            let joined = self.st().link.is_some();
            tokio::time::sleep(Duration::from_secs(if joined { 5 } else { 2 })).await;
        }
    }

    /// Dials the owner (three tries) and starts listening to them.
    async fn connect(self: &Arc<Self>, owner: &ApiOwner) -> Res<()> {
        let unreachable = || format!("Couldn't reach {}. Their xtermium may be closed or offline.", owner.who.name);
        if self.st().me.id.is_empty() {
            return Err("xtermium couldn't tell which of the ring's people you are.".into());
        }
        let addr = owner.node.as_ref().ok_or_else(unreachable)?.addr(&relay_url(std::env::var("XTERMIUM_COOP_RELAY").ok())?)?;
        for _ in 0..3 {
            if let Ok(Ok(conn)) =
                tokio::time::timeout(Duration::from_secs(15), self.ep.connect(addr.clone(), ALPN)).await
            {
                return self.link(conn, owner).await;
            }
            if self.over.load(Relaxed) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Err(unreachable())
    }

    async fn link(self: &Arc<Self>, conn: Connection, owner: &ApiOwner) -> Res<()> {
        let (send, recv, hello) = open_guest(&conn, &self.hello()).await?;
        if hello.user_id != owner.who.id {
            conn.close(REFUSED.into(), b"not the owner");
            return Err("That isn't the ring's owner, so xtermium didn't join.".into());
        }
        let ctl = control_writer(send, Default::default());
        {
            let mut st = self.st();
            st.link = Some(Link { conn: conn.clone(), ctl, wire: hello.wire });
            st.stage = "joined";
        }
        let ring = self.clone();
        self.keep(spawn(read_frames(conn.clone(), move |tab, bytes| ring.deliver(tab, bytes))));
        self.keep(spawn(self.clone().listen(conn, recv)));
        self.notify();
        Ok(())
    }

    /// The owner's control messages.
    async fn listen(self: Arc<Self>, conn: Connection, mut recv: RecvStream) {
        while let Ok(Some(m)) = read_msg(&mut recv, MAX_CTL).await {
            match m {
                Msg::Share(i) => {
                    let info = ShareInfo {
                        title: line(&i.title),
                        cols: i.cols.clamp(1, 1000),
                        rows: i.rows.clamp(1, 1000),
                        w: i.w.min(16384),
                        h: i.h.min(16384),
                        ..i
                    };
                    // The window already showing a tab (a Share sent again) keeps its channel.
                    self.st()
                        .remote
                        .entry(info.tab)
                        .and_modify(|r| r.info = info.clone())
                        .or_insert_with(|| Remote { info, channel: Default::default(), controller: String::new(), site: false });
                    self.notify();
                }
                Msg::Unshare { tab } => {
                    let mut st = self.st();
                    st.remote.remove(&tab);
                    st.cursors.retain(|(t, _), _| *t != tab);
                    st.selections.retain(|(t, _), _| *t != tab);
                    st.wants.retain(|(t, _)| *t != tab);
                    drop(st);
                    self.notify();
                }
                // Who drives a desktop now. Given to us, our ask is answered; given to someone
                // else, it still waits with the owner.
                Msg::Control { tab, user_id } => {
                    let mut st = self.st();
                    let me = st.me.id.clone();
                    if let Some(r) = st.remote.get_mut(&tab) {
                        r.controller = line(&user_id);
                    }
                    if user_id == me {
                        st.wants.remove(&(tab, me));
                    }
                    drop(st);
                    self.notify();
                }
                // The owner turned our ask down.
                Msg::Ask { tab, .. } => {
                    let mut st = self.st();
                    let me = st.me.id.clone();
                    st.wants.remove(&(tab, me));
                    drop(st);
                    self.notify();
                }
                Msg::Resize { tab, cols, rows } => {
                    if let Some(r) = self.st().remote.get_mut(&tab) {
                        (r.info.cols, r.info.rows) = (cols.clamp(1, 1000), rows.clamp(1, 1000));
                    }
                    self.notify();
                }
                Msg::Click { tab, user_id, col, row, button } => {
                    if self.st().remote.contains_key(&tab) {
                        self.show_click(tab, &user_id, col, row, button);
                    }
                }
                Msg::Cursor { tab, user_id, col, row } => {
                    let mut st = self.st();
                    if user_id != st.me.id && st.remote.contains_key(&tab) {
                        if col < 0 || row < 0 {
                            st.cursors.remove(&(tab, user_id));
                        } else {
                            st.cursors.insert((tab, user_id), (col, row));
                        }
                    }
                    drop(st);
                    self.notify();
                }
                Msg::Selected { tab, user_id, sel } => {
                    let mut st = self.st();
                    if user_id != st.me.id && st.remote.contains_key(&tab) {
                        match sel {
                            Some(s) => st.selections.insert((tab, user_id), s),
                            None => st.selections.remove(&(tab, user_id)),
                        };
                    }
                    drop(st);
                    self.notify();
                }
                // The answer to one of our selections (`coop_remote_select` waits for it).
                Msg::Selection { ask, a, b, text, cut } => {
                    if let Some(tx) = self.st().asks.remove(&ask) {
                        let _ = tx.send(Picked { a, b, text, cut });
                    }
                }
                Msg::Site { tab } => {
                    if let Some(r) = self.st().remote.get_mut(&tab) {
                        r.site = true;
                    }
                    self.notify();
                }
                Msg::Log(on) => {
                    self.st().logged = on;
                    self.notify();
                }
                Msg::Kicked => return self.finish(Some("kicked"), "The owner removed you from the ring."),
                Msg::Ended => return self.finish(Some("ended"), &self.ended()),
                _ => {}
            }
        }
        if self.over.load(Relaxed) {
            return;
        }
        match close_code(&conn).await {
            Some(KICKED) => self.finish(Some("kicked"), "The owner removed you from the ring."),
            Some(ENDED) => self.finish(Some("ended"), &self.ended()),
            // The pairing was removed, there or on the account page: this end forgets it too.
            Some(UNPAIRED) if self.reach => {
                let (id, name) = (self.id.clone(), self.st().host.name.clone());
                let _ = Own::edit(|own| own.host.retain(|p| p.id != id));
                self.finish(Some("unpaired"), &format!("{name} no longer lets this computer in: the pairing was removed. Pair them again to open its tabs."))
            }
            _ if self.reach => {
                let name = self.st().host.name.clone();
                self.finish(Some("lost"), &format!("The connection to {name} was lost."))
            }
            _ => self.finish(Some("lost"), "The connection to the ring was lost."),
        }
    }

    /// Why the other end closed it, for the person: a ring's owner ended it, or your own computer
    /// stopped standing by (it was locked, or reaching it was turned off there).
    fn ended(&self) -> String {
        if self.reach {
            format!("{} can't be reached any more: its xtermium was locked or closed, or reaching it was turned off.", self.st().host.name)
        } else {
            "The owner ended the ring.".into()
        }
    }

    /// A frame from the owner for a remote tab, on to the window showing it (once the UI opened it).
    fn deliver(&self, tab: u32, bytes: Vec<u8>) {
        let channel = self.st().remote.get(&tab).map(|r| r.channel.clone());
        if let Some(c) = channel.as_ref().and_then(|c| c.lock().unwrap().clone()) {
            let _ = c.send(InvokeResponseBody::Raw(bytes));
        }
    }

    /// The owner let us in to watch only (a viewer's side; the server's list says so).
    fn watching(&self) -> bool {
        let st = self.st();
        st.members.iter().any(|m| m.id == st.me.id && m.view_only)
    }

    /// Something to the owner, if we are connected and their app can read it.
    fn to_owner(&self, m: Msg) -> Res<()> {
        let st = self.st();
        let l = st.link.as_ref().ok_or(GONE_TAB)?;
        if l.wire < needs(&m) {
            return Err(format!("{} needs a newer xtermium for that.", st.host.name));
        }
        l.ctl.send(m).map_err(|_| GONE_TAB.to_string())
    }
}

// ---- the tabs ----

/// Runs `f` on the tab with this id, if it is open.
fn with_tab<R>(handle: &AppHandle, id: u32, f: impl FnOnce(&Tab) -> R) -> Option<R> {
    handle.state::<App>().tabs.lock().unwrap().get(&id).map(f)
}

fn share_tab(t: &Tab, sink: Option<UnboundedSender<Vec<u8>>>) {
    match t {
        Tab::Term(t) => t.share(sink),
        Tab::Rdp(t) => t.share(sink),
        Tab::Vnc(t) => t.share(sink),
        // Never shared (`describe` refuses them).
        Tab::Files(_) | Tab::Local(_) => {}
    }
}

/// What sharing tab `id` would show viewers, and where its pictures come from. Every kind of tab
/// shares, but websites off Windows (no way to take their picture there yet).
fn describe(handle: &AppHandle, id: u32) -> Res<(ShareInfo, Feed)> {
    let picture = |title: &str, (w, h): (usize, usize)| ShareInfo {
        tab: id,
        title: line(title),
        kind: Shape::Picture,
        cols: 0,
        rows: 0,
        w: w as u32,
        h: h as u32,
    };
    let app = handle.state::<App>();
    if let Some(t) = app.texts.lock().unwrap().get(&id) {
        return Ok((ShareInfo { tab: id, title: line(&t.title), kind: Shape::File, cols: 0, rows: 0, w: 0, h: 0 }, Feed::Page));
    }
    let tabs = app.tabs.lock().unwrap();
    match tabs.get(&id) {
        Some(Tab::Term(t)) => {
            let title = Some(t.title()).filter(|s| !s.is_empty()).unwrap_or_else(|| t.session.name.clone());
            let (cols, rows) = t.grid().0;
            Ok((
                ShareInfo {
                    tab: id,
                    title: line(&title),
                    kind: Shape::Text,
                    cols: cols as u32,
                    rows: rows as u32,
                    w: 0,
                    h: 0,
                },
                Feed::Tab,
            ))
        }
        Some(Tab::Rdp(t)) => Ok((picture(&t.session.name, t.size()), Feed::Tab)),
        Some(Tab::Vnc(t)) => Ok((picture(&t.session.name, (0, 0)), Feed::Tab)),
        // Not in this version (the spec, 2026-12-26).
        Some(Tab::Files(_) | Tab::Local(_)) => Err("A File transfer tab can't be shared yet.".into()),
        None => match web::console(id) {
            // Not `web::listed`: it asks every view for its address, which waits for the main thread
            // while `tabs` is held here (a command on the main thread wanting `tabs` would deadlock it).
            Some(false) if cfg!(windows) => Ok((picture(&web::title_of(id).unwrap_or_default(), (0, 0)), Feed::Site)),
            Some(false) => Err(SITES.into()),
            Some(true) => Ok((picture(&web::title_of(id).unwrap_or_default(), (0, 0)), Feed::Console)),
            None => Err("That tab isn't open.".into()),
        },
    }
}

/// A website tab's page as a JPEG (None while the tab is out of sight). WebView2's DevTools, so
/// Windows only; `describe` refuses websites elsewhere before this is ever asked.
async fn site_jpeg(handle: &AppHandle, id: u32, quality: u8) -> Res<Option<Vec<u8>>> {
    #[cfg(windows)]
    {
        web::page_jpeg(handle, id, quality).await
    }
    #[cfg(not(windows))]
    {
        let _ = (handle, id, quality);
        Err(SITES.into())
    }
}

/// The id of the ring you started that is on now.
pub fn hosting() -> Option<String> {
    current().filter(|r| r.owner && !r.reach).map(|r| r.id.clone())
}

/// Settings were saved: a ring you started follows "keep a log", says so in the log, and tells its
/// viewers.
pub fn log_setting(on: bool) {
    let Some(ring) = current().filter(|r| r.owner && !r.reach) else { return };
    if ring.logging.load(Relaxed) == on {
        return;
    }
    // Each change is the log's last or first word, so it is written while logging is on.
    ring.logging.store(true, Relaxed);
    ring.log(if on { Event::LogOn } else { Event::LogOff }, &ring.owner_id(), None, "");
    ring.logging.store(on, Relaxed);
    let ids: Vec<String> = ring.st().peers.keys().cloned().collect();
    for id in ids {
        ring.give(&id, Msg::Log(on));
    }
    ring.notify();
}

/// A tab closed: it stops being shared (main.rs `close_tab`, web.rs `web_close`).
pub fn forget(id: u32) {
    if let Some(r) = current().filter(|r| r.owner) {
        r.unshare(id);
    }
}

/// The owner's terminal changed size (main.rs `term_resize`).
pub fn resized(id: u32, cols: usize, rows: usize) {
    if let Some(r) = current().filter(|r| r.owner) {
        r.resized(id, cols, rows);
    }
}

// ---- commands ----

/// The ring you started. Standing by for your own computers (`reach`) is not one: nothing of a
/// ring's (a passcode, people to let in, tabs picked to share) applies to it.
fn host() -> Res<Arc<Ring>> {
    let r = current().filter(|r| !(r.reach && r.owner)).ok_or(NO_RING)?;
    if r.owner { Ok(r) } else { Err(NOT_OWNER.into()) }
}

/// Makes room for a ring to start or join: there is none, or only this computer standing by to be
/// reached, which steps aside (`reach_keeper` stands by again once the ring is over).
fn make_room() -> Res<()> {
    match current() {
        None => Ok(()),
        Some(r) if r.reach && r.owner => {
            r.finish(None, "");
            Ok(())
        }
        Some(_) => Err(IN_RING.into()),
    }
}

fn viewer() -> Res<Arc<Ring>> {
    current().filter(|r| !r.owner).ok_or_else(|| NO_RING.to_string())
}

/// Starts a ring (needs Pro): the passcode to give out comes back in the payload.
#[tauri::command]
pub async fn coop_create(handle: AppHandle) -> Res<Payload> {
    let _one = BUSY.lock().await;
    if current().is_some_and(|r| !(r.reach && r.owner)) {
        return Err(IN_RING.into());
    }
    let t = token(&handle)?;
    let account = sync::account("", &t).await.map_err(crate::fail)?;
    needs_pro(&account.pro)?;
    make_room()?;
    let key = SecretKey::generate();
    register(&handle, &key).await?;
    let ep = bind(key, relay()?, Some(ALPN)).await?;
    let made = async {
        let node = node_of(&ep).await;
        let v = call(&handle, reqwest::Method::POST, "/v1/coop/rings", Some(serde_json::json!({ "node": node })))
            .await
            .map_err(|e| said(&e))?;
        let id =
            v["id"].as_str().filter(|s| id_ok(s)).ok_or("The sync server's answer wasn't understood.")?.to_string();
        let code = v["passcode"].as_str().unwrap_or_default().to_string();
        let until = v["passcode_until"].as_u64().unwrap_or(0);
        let info: ApiRing = parse(
            call(&handle, reqwest::Method::GET, &format!("/v1/coop/rings/{id}"), None).await.map_err(|e| said(&e))?,
        )?;
        Ok::<_, String>((id, code, until, info))
    }
    .await;
    let (id, code, until, info) = match made {
        Ok(m) => m,
        Err(e) => {
            ep.close().await;
            return Err(e);
        }
    };
    let me = info.owner.clone();
    let mut members = info.members;
    let ring = Ring::new(handle, id, true, false, ep, me, info.owner);
    {
        let mut st = ring.st();
        st.passcode = Some((code, until));
        st.decided.apply(&mut members);
        st.members = members;
    }
    ring.keep(spawn(ring.clone().accept_loop()));
    ring.keep(spawn(ring.clone().watch()));
    // Starting it is the owner being here: where the UI tells of input (Linux) it does so only
    // once there is a ring, and `idle` would count from whenever that last was, or from 1970.
    coop_active();
    ring.keep(spawn(ring.clone().idle_watch()));
    ring.keep(spawn(ring.clone().watch_asks()));
    ring.keep(spawn(ring.clone().emitter()));
    *CURRENT.lock().unwrap() = Some(ring.clone());
    ring.log(Event::Started, &ring.owner_id(), None, "");
    ring.notify();
    Ok(ring.payload())
}

/// When the owner last used xtermium, in seconds since 1970 (`coop_active`): what `idle` goes by
/// where the system doesn't say when it last had input.
static ACTIVE: AtomicU64 = AtomicU64::new(0);

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The owner moved the mouse or pressed a key in xtermium (the UI says so at most once a minute
/// while its ring is on, on the systems `idle` needs it).
#[tauri::command]
pub fn coop_active() {
    ACTIVE.store(now_secs(), Relaxed);
}

/// How long this computer has had no mouse or keyboard input, in any program.
#[cfg(windows)]
fn idle() -> Duration {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // No answer: not away, so a ring is never ended on a guess.
    if !unsafe { GetLastInputInfo(&mut last) }.as_bool() {
        return Duration::ZERO;
    }
    // Both count milliseconds since the system started and wrap together, after 49 days.
    Duration::from_millis(unsafe { GetTickCount() }.wrapping_sub(last.dwTime).into())
}

/// How long this Mac has had no mouse or keyboard input, in any program.
#[cfg(target_os = "macos")]
pub(crate) fn idle() -> Duration {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    // 0: the login session's combined state; !0: any kind of input event.
    let secs = unsafe { CGEventSourceSecondsSinceLastEventType(0, !0) };
    Duration::try_from_secs_f64(secs).unwrap_or(Duration::ZERO)
}

/// How long xtermium itself has had no mouse or keyboard input (`coop_active`).
/// ponytail: Linux has no one call for the whole desktop's idle time (X11 and each Wayland
/// compositor differ), so input in other programs doesn't count here; ask the desktop
/// (org.freedesktop.ScreenSaver, ext-idle-notify) if rings end too early for people.
#[cfg(not(any(windows, target_os = "macos")))]
fn idle() -> Duration {
    Duration::from_secs(now_secs().saturating_sub(ACTIVE.load(Relaxed)))
}

/// Away for as long as the setting allows (`minutes`; 0: never too long).
fn idle_out(minutes: u32, idle: Duration) -> bool {
    minutes > 0 && idle >= Duration::from_secs(u64::from(minutes) * 60)
}

/// The owner's dialog polls this every 2 s: who asks to join, and the passcode.
#[tauri::command]
pub async fn coop_refresh() -> Res<Payload> {
    let ring = host()?;
    // Decisions the server missed go first, unless they are on their way already.
    if ring.telling.try_lock().is_ok() {
        let _ = ring.hand_on().await;
    }
    if let Err(e) = ring.fetch_members().await {
        if said(&e) == GONE {
            ring.finish(Some("ended"), GONE);
            return Err(GONE.into());
        }
        if !later(&e) {
            return Err(said(&e));
        }
    }
    Ok(ring.payload())
}

/// A fresh passcode (the old one stops working).
#[tauri::command]
pub async fn coop_passcode() -> Res<Payload> {
    let ring = host()?;
    let v = call(
        &ring.handle,
        reqwest::Method::POST,
        &format!("/v1/coop/rings/{}/passcode", ring.id),
        Some(serde_json::json!({})),
    )
    .await
    .map_err(|e| said(&e))?;
    let code = v["passcode"].as_str().ok_or("The sync server's answer wasn't understood.")?.to_string();
    ring.st().passcode = Some((code, v["passcode_until"].as_u64().unwrap_or(0)));
    ring.notify();
    Ok(ring.payload())
}

/// Lets someone in, lets them type, or turns down their ask: done once the server has it.
async fn decide(user: &str, state: &str, view_only: Option<bool>) -> Res<Payload> {
    let ring = host()?;
    if !id_ok(user) {
        return Err("That person isn't in the ring.".into());
    }
    if state == "approved" && !ring.pro.load(Relaxed) {
        return Err(NEEDS_PRO.into());
    }
    let path = format!("/v1/coop/rings/{}/members/{user}", ring.id);
    let mut body = serde_json::json!({ "state": state });
    if let Some(v) = view_only {
        body["view_only"] = v.into();
    }
    let asking = ring.st().members.iter().any(|m| m.id == user && m.state == "pending");
    {
        let _one = ring.telling.lock().await;
        call(&ring.handle, reqwest::Method::POST, &path, Some(body)).await.map_err(|e| said(&e))?;
        // An earlier decision to keep them from typing is over.
        let mut st = ring.st();
        st.decided.of.remove(user);
        if state == "approved" {
            let node = st
                .members
                .iter()
                .find(|m| m.id == user && m.state == "approved")
                .and_then(|m| m.node.as_ref())
                .map(|n| n.id.clone());
            st.decided.approve(user, view_only == Some(true), node);
        }
    }
    let event = match (state, view_only) {
        ("kicked", _) => Event::Declined,
        (_, Some(true)) if asking => Event::ApprovedToWatch,
        _ if asking => Event::Approved,
        _ => Event::MayType,
    };
    ring.log(event, user, None, "");
    let _ = ring.fetch_members().await;
    Ok(ring.payload())
}

/// Takes someone out of the ring (`kicked`), or sets them to watch only: here at once, whatever the
/// server says, and it is told until it has heard (`Decisions`). The error says it hasn't yet.
async fn restrict(user: &str, kicked: bool) -> Res<Payload> {
    let ring = host()?;
    if !id_ok(user) {
        return Err("That person isn't in the ring.".into());
    }
    let no = {
        let mut st = ring.st();
        let State { decided, members, .. } = &mut *st;
        let no = decided.make(user, kicked);
        decided.apply(members);
        no
    };
    ring.log(if kicked { Event::Removed } else { Event::MayWatch }, user, None, "");
    ring.cut_out();
    ring.gone(user);
    let told = ring.hand_on().await;
    if ring.st().decided.unheard().iter().any(|d| d.1 == no) {
        let why = told.err().map(|e| said(&e)).unwrap_or_default();
        let name = Some(ring.person(user).0).filter(|n| !n.is_empty()).unwrap_or_else(|| "That person".into());
        let done = if kicked { "is out of the ring" } else { "can only watch now" };
        return Err(format!("{name} {done}, but the sync server doesn't know yet. xtermium keeps telling it. {why}"));
    }
    let _ = ring.fetch_members().await;
    Ok(ring.payload())
}

/// Lets in a person who asked (the server refuses a tenth person), to type and click like
/// everyone, or with `view_only` only to watch.
#[tauri::command]
pub async fn coop_approve(user: String, view_only: Option<bool>) -> Res<Payload> {
    decide(&user, "approved", Some(view_only.unwrap_or(false))).await
}

/// Switches a person in the ring between watching (`on`) and typing. Someone set to watch gives
/// back the desktops they drove, and their asks for control are dropped.
#[tauri::command]
pub async fn coop_view_only(user: String, on: bool) -> Res<Payload> {
    if on { restrict(&user, false).await } else { decide(&user, "approved", Some(false)).await }
}

/// Turns down a person who asked; they can ask again with the passcode, and only the owner's yes lets them in.
#[tauri::command]
pub async fn coop_decline(user: String) -> Res<Payload> {
    decide(&user, "kicked", None).await
}

/// Removes a person from the ring: their connection closes, and they're back only if they ask again and the owner says yes.
#[tauri::command]
pub async fn coop_kick(user: String) -> Res<Payload> {
    restrict(&user, true).await
}

/// Gives viewer `user` control of your shared desktop `tab` (keys and pointer; nobody else's reach
/// it meanwhile), or takes it back with `user` empty. Everyone in the ring is told.
#[tauri::command]
pub async fn coop_control(tab: u32, user: String) -> Res<()> {
    host()?.control(tab, &user)
}

/// Turns down viewer `user`'s ask for control of your shared desktop `tab`.
#[tauri::command]
pub async fn coop_decline_control(tab: u32, user: String) -> Res<()> {
    let ring = host()?;
    if !id_ok(&user) {
        return Err("That person isn't in the ring.".into());
    }
    ring.decline(tab, &user);
    Ok(())
}

/// Gives a person in the ring another name (theirs was offensive, say). The server keeps it for this
/// ring only, so everyone in the ring reads the new one at their next look.
#[tauri::command]
pub async fn coop_rename(user: String, name: String) -> Res<Payload> {
    let ring = host()?;
    let name = line(&name);
    if !id_ok(&user) || user == ring.st().host.id {
        return Err("That person isn't in the ring.".into());
    }
    if name.is_empty() {
        return Err("Type a name.".into());
    }
    let path = format!("/v1/coop/rings/{}/members/{user}/name", ring.id);
    let old = ring.person(&user).0;
    call(&ring.handle, reqwest::Method::POST, &path, Some(serde_json::json!({ "name": name })))
        .await
        .map_err(|e| said(&e))?;
    if ring.logging.load(Relaxed) {
        coop_log::add(&ring.id, Row { name: line(&old), account: user.clone(), note: name.clone(), ..Row::new(Event::Renamed) });
    }
    let _ = ring.fetch_members().await;
    Ok(ring.payload())
}

/// The bytes one person has sent and received in the ring since their connection opened
/// (`coop_traffic`): the dialog reads them every second and shows the difference.
#[derive(Serialize, Debug, PartialEq)]
pub struct Traffic {
    id: String,
    up: u64,
    down: u64,
}

/// Each person's bytes, from this side's connections (`links`: whose it is, what we sent them and
/// what they sent us). Ours is the sum; theirs is their link turned round, which is all of it only
/// when `whole`: the owner's ring is a star, so the owner knows everyone's, and a viewer knows the
/// owner's while nobody else is in.
fn tally(me: &str, links: &[(String, u64, u64)], whole: bool) -> Vec<Traffic> {
    if links.is_empty() {
        return vec![];
    }
    let (sent, got) = links.iter().fold((0, 0), |(s, g), l| (s + l.1, g + l.2));
    let mut out = vec![Traffic { id: me.into(), up: sent, down: got }];
    if whole {
        out.extend(links.iter().map(|(id, s, g)| Traffic { id: id.clone(), up: *g, down: *s }));
    }
    out
}

/// The ring's traffic so far, per person, as QUIC counted it (everything on the wire, the relay's
/// way included). Empty while nobody is connected.
#[tauri::command]
pub fn coop_traffic() -> Vec<Traffic> {
    let Some(ring) = current() else { return vec![] };
    let st = ring.st();
    let link = |id: &str, c: &Connection| {
        let s = c.stats();
        (id.to_string(), s.udp_tx.bytes, s.udp_rx.bytes)
    };
    let links: Vec<_> = if ring.owner {
        st.peers.values().map(|p| link(&p.person.id, &p.conn)).collect()
    } else {
        st.link.iter().map(|l| link(&st.host.id, &l.conn)).collect()
    };
    tally(&st.me.id, &links, ring.owner || st.members.len() <= 1)
}

/// Ends the ring for everyone (as a viewer: leaves it).
#[tauri::command]
pub async fn coop_end() -> Res<()> {
    let ring = current().ok_or(NO_RING)?;
    let path =
        if ring.owner { format!("/v1/coop/rings/{}", ring.id) } else { format!("/v1/coop/rings/{}/leave", ring.id) };
    let method = if ring.owner { reqwest::Method::DELETE } else { reqwest::Method::POST };
    // Whatever the server says, and before it says it, this side is done: the person asked to stop.
    // The server keeps no ring for one's own computers, so there it hears nothing.
    ring.finish(None, "");
    if !ring.reach {
        let _ = call(&ring.handle, method, &path, None).await;
    }
    Ok(())
}

/// Leaves a ring you joined.
#[tauri::command]
pub async fn coop_leave() -> Res<()> {
    coop_end().await
}

/// Shares your tab `tab` with the ring, or stops.
#[tauri::command]
pub async fn coop_share(tab: u32, on: bool) -> Res<()> {
    let ring = host()?;
    if on {
        ring.share(tab).await
    } else {
        ring.unshare(tab);
        Ok(())
    }
}

/// Where your pointer is over tab `tab` (a cell of a text tab, a pixel of a picture); negative
/// numbers: it left. The owner's go to the viewers, a viewer's to the owner.
#[tauri::command]
pub async fn coop_cursor(tab: u32, col: i32, row: i32) -> Res<()> {
    let Some(ring) = current() else { return Ok(()) };
    if ring.owner {
        ring.my_cursor(tab, col, row);
    } else if let Some(l) = ring.st().link.as_ref() {
        let _ = l.ctl.send(Msg::Cursor { tab, user_id: String::new(), col, row });
    }
    Ok(())
}

/// You pressed mouse `button` (0 left, 1 middle, 2 right) over tab `tab`, at a cell of a text tab or
/// a pixel of a picture: the others see a mark there. Nothing happens on their tabs from this.
#[tauri::command]
pub async fn coop_click(tab: u32, col: i32, row: i32, button: u8) -> Res<()> {
    let Some(ring) = current() else { return Ok(()) };
    if ring.owner {
        ring.my_click(tab, col, row, button.min(2));
    } else if ring.st().remote.contains_key(&tab) {
        // An owner on an older version can't read it: nothing to say to the person over a click.
        let _ = ring.to_owner(Msg::Click { tab, user_id: String::new(), col, row, button: button.min(2) });
    }
    Ok(())
}

/// Asks to join a ring by its passcode. The owner has to say yes; the `coop` event follows
/// ("pending", then "connecting", then "joined" and the tabs they share).
#[tauri::command]
pub async fn coop_join(handle: AppHandle, passcode: String) -> Res<Payload> {
    let code = clean_passcode(&passcode)?;
    let _one = BUSY.lock().await;
    make_room()?;
    let key = SecretKey::generate();
    register(&handle, &key).await?;
    let ep = bind(key, relay()?, None).await?;
    let asked = async {
        let node = node_of(&ep).await;
        let body = serde_json::json!({ "passcode": code, "node": node });
        let v = call(&handle, reqwest::Method::POST, "/v1/coop/join", Some(body)).await.map_err(|e| said(&e))?;
        v["ring"]
            .as_str()
            .filter(|s| id_ok(s))
            .map(str::to_string)
            .ok_or_else(|| "The sync server's answer wasn't understood.".to_string())
    }
    .await;
    let id = match asked {
        Ok(id) => id,
        Err(e) => {
            ep.close().await;
            return Err(e);
        }
    };
    let nobody = Person { id: String::new(), name: String::new(), image: None };
    let ring = Ring::new(handle, id, false, false, ep, nobody.clone(), nobody);
    ring.keep(spawn(ring.clone().follow()));
    ring.keep(spawn(ring.clone().emitter()));
    *CURRENT.lock().unwrap() = Some(ring.clone());
    ring.notify();
    Ok(ring.payload())
}

/// Everything the UI shows, for when it starts or reloads.
#[tauri::command]
pub fn coop_state() -> Payload {
    current().map_or_else(Payload::default, |r| r.payload())
}

/// The window for a tab shared with you: its frames arrive on `out` as the owner's own window
/// gets them. The owner sends the tab whole again.
#[tauri::command]
pub fn coop_open_remote(ring_tab: u32, out: Channel) -> bool {
    let Ok(ring) = viewer() else { return false };
    let channel = ring.st().remote.get(&ring_tab).map(|r| r.channel.clone());
    let Some(channel) = channel else { return false };
    *channel.lock().unwrap() = Some(out);
    ring.to_owner(Msg::Refresh { tab: ring_tab }).is_ok()
}

/// The window that showed a tab shared with you is gone: its frames stop going to its channel, and
/// dropping the channel ends the callback on the page (a page keeps decoding a channel's frames until
/// then). `channel` is the closed window's channel id: a newer window for the same tab has another
/// one, and is left alone.
#[tauri::command]
pub fn coop_close_remote(ring_tab: u32, channel: u32) {
    let Ok(ring) = viewer() else { return };
    let slot = ring.st().remote.get(&ring_tab).map(|r| r.channel.clone());
    if let Some(slot) = slot {
        let mut open = slot.lock().unwrap();
        if open.as_ref().is_some_and(|c| c.id() == channel) {
            *open = None;
        }
    }
}

/// What you type, paste or click in a remote tab, on its way to the owner. Nothing while the owner
/// has you watching: their app drops it anyway (`may_drive`), so it isn't sent.
fn hands(ring_tab: u32, input: Hands) -> Res<()> {
    if viewer()?.watching() {
        return Ok(());
    }
    to_tab(ring_tab, Msg::Input { tab: ring_tab, input })
}

fn to_tab(ring_tab: u32, m: Msg) -> Res<()> {
    let ring = viewer()?;
    if !ring.st().remote.contains_key(&ring_tab) {
        return Err(GONE_TAB.into());
    }
    ring.to_owner(m)
}

/// Your own selection in a remote text tab changed (None: you have none now): the others in the
/// ring draw it in your colour. An owner's app from before draws nothing; nothing is said then.
#[tauri::command]
pub async fn coop_selection(ring_tab: u32, sel: Option<Sel>) -> Res<()> {
    let _ = to_tab(ring_tab, Msg::Selected { tab: ring_tab, user_id: String::new(), sel });
    Ok(())
}

/// The owner's answer to a viewer's selection: its ends, and (for the clipboard) its text.
#[derive(Serialize)]
pub struct Picked {
    a: At,
    b: At,
    #[serde(skip)]
    text: String,
    /// The text was longer than `MAX_COPY`: the clipboard got its start.
    cut: bool,
}

/// Your own selection in a remote text tab, from `a` to `b` (stable row and column, as its frames
/// number them; `block`: the rectangle between them), widened to words (`unit` 1) or lines (2) as
/// a double or triple click widens one. Its ends come back; with `copy` its text lands on your
/// clipboard, never the owner's. The owner's selection stays as it is. In a website (`Msg::Site`) it
/// is what is selected in the page, and `unit` 1 cuts it from there.
#[tauri::command]
pub async fn coop_remote_select(ring_tab: u32, a: At, b: At, block: bool, unit: u8, copy: bool) -> Res<Picked> {
    let ring = viewer()?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let ask = {
        let mut st = ring.st();
        st.next_ask = st.next_ask.wrapping_add(1);
        let n = st.next_ask;
        st.asks.insert(n, tx);
        n
    };
    let sent = to_tab(ring_tab, Msg::Copy { ask, tab: ring_tab, a, b, block, unit });
    let got = match sent {
        Ok(()) => tokio::time::timeout(Duration::from_secs(10), rx).await,
        Err(e) => {
            ring.st().asks.remove(&ask);
            return Err(e);
        }
    };
    ring.st().asks.remove(&ask);
    let picked = got.map_err(|_| "The owner's xtermium didn't answer.".to_string())?.map_err(|_| GONE_TAB.to_string())?;
    if copy && !picked.text.is_empty() {
        term::clipboard(|c| c.set_text(picked.text.clone()));
    }
    Ok(picked)
}

/// Your clipboard's text pasted into a remote text tab: the owner's terminal takes it as a paste
/// (bracketed when the program asked for that), never through their clipboard or broadcast. Into a
/// website you have control of, it goes where the caret is.
#[tauri::command]
pub async fn coop_remote_paste(ring_tab: u32, text: Option<String>) -> Res<()> {
    // Read here, not by the page: WebKitGTK (Linux) refuses a page the clipboard.
    let read = || term::clipboard(|c| c.get_text()).filter(|t| !t.is_empty());
    let text = text.filter(|t| !t.is_empty()).or_else(read).ok_or("The clipboard holds no text.")?;
    paste_ok(&text)?;
    hands(ring_tab, Hands::Paste(text))
}

/// A key pressed in a remote text tab.
#[tauri::command]
pub async fn coop_remote_key(ring_tab: u32, key: term::Key) -> Res<()> {
    hands(ring_tab, Hands::Key(key))
}

/// A shared editor tab's text as you changed it: the owner's tab takes it whole, and everyone sees
/// it. Refused until the owner gives you control of the tab (their app checks again, `may_drive`),
/// and past `MAX_COPY`.
#[tauri::command]
pub async fn coop_remote_doc(ring_tab: u32, text: String) -> Res<()> {
    let ring = viewer()?;
    let mine = {
        let st = ring.st();
        st.remote.get(&ring_tab).is_some_and(|r| r.controller == st.me.id)
    };
    if !mine {
        return Err("The owner lets you read this tab. Ask for control to change it.".into());
    }
    if text.len() > MAX_COPY {
        return Err("This file is too long to edit from here: 512 KB at most.".into());
    }
    to_tab(ring_tab, Msg::Input { tab: ring_tab, input: Hands::Doc(text) })
}

/// Text typed into a remote text tab (what `term_text` is for a local one).
#[tauri::command]
pub async fn coop_remote_text(ring_tab: u32, text: String) -> Res<()> {
    hands(ring_tab, Hands::Text(text.chars().take(4096).collect()))
}

/// A pointer event over a remote text tab. `cw` and `ch` are the size of one of your cells in device
/// pixels (what `term_resize` takes), so the click lands on the same cell at the owner's.
#[tauri::command]
pub async fn coop_remote_mouse(ring_tab: u32, ev: term::Mouse, cw: Option<f32>, ch: Option<f32>) -> Res<()> {
    hands(ring_tab, Hands::Mouse(ev, cw.unwrap_or(0.0), ch.unwrap_or(0.0)))
}

/// Keyboard and pointer for a remote picture (`rdp_input`'s events). Only while the owner gave you
/// control of it: the owner's app refuses the rest anyway (`may_drive`), so nothing is sent.
#[tauri::command]
pub async fn coop_remote_input(ring_tab: u32, ev: rdp::Input) -> Res<()> {
    if !desktop_ok(&ev) {
        return Ok(());
    }
    let ring = viewer()?;
    let mine = {
        let st = ring.st();
        st.remote.get(&ring_tab).is_some_and(|r| r.controller == st.me.id)
    };
    if !mine || ring.watching() {
        return Ok(());
    }
    hands(ring_tab, Hands::Desktop(serde_json::to_vec(&ev).map_err(|e| e.to_string())?))
}

/// Asks the owner for control of a desktop shared with you (`want`), or gives it back or withdraws
/// the ask. The owner's yes arrives as the `coop` event's `control`; a no takes your ask off `wants`.
#[tauri::command]
pub async fn coop_ask_control(ring_tab: u32, want: bool) -> Res<()> {
    let ring = viewer()?;
    if want && ring.watching() {
        return Err("The owner let you in to watch, so there is no control to ask for.".into());
    }
    let me = {
        let mut st = ring.st();
        if !st.remote.contains_key(&ring_tab) {
            return Err(GONE_TAB.into());
        }
        let me = st.me.id.clone();
        if want {
            st.wants.insert((ring_tab, me.clone()));
        } else {
            st.wants.remove(&(ring_tab, me.clone()));
        }
        me
    };
    let sent = ring.to_owner(Msg::Ask { tab: ring_tab, want });
    if sent.is_err() {
        ring.st().wants.remove(&(ring_tab, me));
    }
    ring.notify();
    sent
}

// ---- reaching your own computer ----
//
// A computer told to (Settings › Account and sync) stands by: it keeps an endpoint open and tells
// the server its address every minute (docs/sync.md "Reachable computers"). Another computer of
// the account lists those and dials one. Nobody is at the computer reached to say yes, so three
// things stand in for that: both ends prove the account's data key, the dialer is a computer that
// was paired with this one, once, by a code this one showed (`Own`, `take_code`), and the server
// still lists that pairing (the account page removes one). The computer reached is the owner of
// a ring of its own (`Ring::reach`), with every tab it runs shared while someone is connected, so
// everything a ring's viewer can do works there.

const REACH_ALPN: &[u8] = b"xtermium/reach/1";
/// What the computer reached is called in its ring: there is one, so its id is fixed.
const REACH_HOST: &str = "reach-host";
/// How often standing by looks at the setting, the lock and the tabs that are open.
const REACH_LOOK: Duration = Duration::from_secs(5);
/// How often a computer standing by tells the server its address (it is listed for 3 minutes).
const REACH_BEAT: Duration = Duration::from_secs(60);
const REACH_REFUSED: &str =
    "That computer didn't let this one in. Both need the same account and its synced data (Settings › Account and sync).";
const NOT_PAIRED: &str = "This computer isn't paired with that one. Pair them first: the computer to reach shows a code in Settings › Account and sync.";
const REACH_UNSURE: &str = "That computer couldn't confirm this one with the sync server. Try again in a moment.";
const WRONG_CODE: &str = "That code isn't right, or it has run out. Ask for a new one on the computer to reach.";
/// How long a pairing code works, and how many wrong ones it survives.
const CODE_FOR: Duration = Duration::from_secs(10 * 60);
const CODE_TRIES: u8 = 5;
/// Computers that may be paired with one computer (the server holds the same line).
const MAX_PAIRED: usize = 8;

/// A computer this one is paired with.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Paired {
    /// Its endpoint id, the same every time (`Own::key` there).
    id: String,
    name: String,
    os: String,
    /// When they were paired, in seconds since 1970.
    at: u64,
}

/// This computer's own part in reaching, `reach.xtm`, on this device only (never synced, in no
/// backup): the key its endpoint always has, so a paired computer knows it again, and who it is
/// paired with. Only a pairing adds to the lists, never anything the server says.
#[derive(Serialize, Deserialize, Default)]
struct Own {
    /// The endpoint's secret key, hex.
    #[serde(default)]
    key: String,
    /// Computers whose pairing was removed here while the server hasn't heard yet: told again
    /// every minute (`reach_look`), or the account page would go on listing them.
    #[serde(default)]
    removed: Vec<String>,
    /// The other way round: computers this one forgot (`reach_forget`) while the server hasn't
    /// heard yet. Told again whenever the dialog lists your computers.
    #[serde(default)]
    forgotten: Vec<String>,
    /// Another account's pairings were dropped here (`fresh`) and the person hasn't said OK to
    /// the notice yet: it is kept, since nobody may be at the computer when it happens.
    #[serde(default)]
    reset: bool,
    /// Computers that may open this one's tabs: paired here, by a code this one showed.
    #[serde(default)]
    guest: Vec<Paired>,
    /// Computers whose tabs this one may open: where its code was typed.
    #[serde(default)]
    host: Vec<Paired>,
}

/// One change of `reach.xtm` at a time.
static OWN: Mutex<()> = Mutex::new(());

impl Own {
    fn load() -> Self {
        crate::config::read("reach").ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    /// Reads, changes and stores the file in one go; not one that can't be read now, which would lose this
    /// computer's key and its pairings.
    fn edit<R>(f: impl FnOnce(&mut Own) -> R) -> Res<R> {
        let _one = OWN.lock().unwrap();
        let text = crate::config::read_to_change("reach").map_err(|e| e.to_string())?;
        let mut own: Own = toml::from_str(&text).unwrap_or_default();
        let out = f(&mut own);
        let text = toml::to_string(&own).map_err(|e| e.to_string())?;
        crate::config::write("reach", &text).map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// This computer's endpoint key, made the first time it is asked for.
    fn key() -> Res<SecretKey> {
        let parse = |hex: &str| {
            let bytes: [u8; 32] = crate::vault::unhex(hex).ok()?.try_into().ok()?;
            Some(SecretKey::from_bytes(&bytes))
        };
        if let Some(k) = parse(&Own::load().key) {
            return Ok(k);
        }
        Own::edit(|own| {
            parse(&own.key).unwrap_or_else(|| {
                let k = SecretKey::generate();
                own.key = crate::vault::hex(&k.to_bytes());
                k
            })
        })
    }

    /// This computer's endpoint key, known to the server as the signed-in account's. Another
    /// account used here before may still hold the old key there: the pairings were that
    /// account's too, so this computer starts afresh, with a new key and nobody paired.
    async fn known_key(handle: &AppHandle) -> Res<SecretKey> {
        let key = Own::key()?;
        match tell_key(handle, &key).await {
            Ok(()) => Ok(key),
            Err(e) if taken(&e) => {
                Own::edit(Own::fresh)?;
                let _ = handle.emit("reach-reset", ());
                let key = Own::key()?;
                register(handle, &key).await?;
                Ok(key)
            }
            Err(e) => Err(said(&e)),
        }
    }

    /// Forgets the key and every pairing; worth a notice (`reset`) only if there was one.
    fn fresh(&mut self) {
        let reset = self.reset || !self.guest.is_empty() || !self.host.is_empty();
        *self = Own { reset, ..Own::default() };
    }

    /// Drops the pairings that were here `before` the server was asked and aren't among those it
    /// `listed`; one made while it answered stays. The endpoint ids dropped come back.
    fn settle(&mut self, before: &[String], listed: &[String]) -> Vec<String> {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.guest)
            .into_iter()
            .partition(|p| before.contains(&p.id) && !listed.contains(&p.id));
        self.guest = kept;
        gone.into_iter().map(|p| p.id).collect()
    }
}

/// A pairing code being shown: the code, until when it works, and the wrong tries it has left.
#[derive(Clone)]
struct Code {
    code: String,
    until: std::time::Instant,
    tries: u8,
}

/// Whether `typed` is the code being shown, used up by a yes: one code pairs one computer. An
/// empty one (a computer that thinks it is paired) costs no try; a wrong one does, and the last
/// try takes the code away, so eight characters can't be guessed at leisure.
fn take_code(open: &mut Option<Code>, typed: &str, now: std::time::Instant) -> bool {
    let Some(c) = open else { return false };
    if now >= c.until {
        *open = None;
        return false;
    }
    if typed.is_empty() {
        return false;
    }
    if crate::automation::same(typed.as_bytes(), c.code.as_bytes()) {
        *open = None;
        return true;
    }
    c.tries = c.tries.saturating_sub(1);
    if c.tries == 0 {
        *open = None;
    }
    false
}

/// This computer's system, as the server and the lists name it.
fn this_os() -> &'static str {
    std::env::consts::OS
}

/// The key both ends prove they hold: the account's data key, which every synced computer of an
/// account has and the server never does, through SHA-256 with a label of its own, so a proof says
/// nothing that helps open a file.
fn reach_key() -> Res<crate::vault::Key> {
    use sha2::{Digest, Sha256};
    let data = crate::config::key().map_err(|_| "xtermium's data is locked.".to_string())?;
    let mut h = Sha256::new();
    h.update(b"xtermium reach 1");
    h.update(data.as_slice());
    let mut key = crate::vault::Key::default();
    h.finalize_into((&mut *key).into());
    Ok(key)
}

/// What a proof is bound to: the side giving it and the two endpoints of this very connection
/// (QUIC has checked both keys), so one is no use on another connection, or sent back.
fn bound(side: &str, host: &str, guest: &str) -> String {
    format!("reach 1 {side} {host} {guest}")
}

/// Proof of `key` for one side of one connection: nothing, sealed under it with `bound` as the
/// associated data (the tag is the proof; a fresh nonce each time).
fn prove(key: &[u8; 32], side: &str, host: &str, guest: &str) -> Vec<u8> {
    crate::vault::seal(key, &bound(side, host, guest), b"")
}

fn proves(key: &[u8; 32], side: &str, host: &str, guest: &str, proof: &[u8]) -> bool {
    proof.len() <= 256 && crate::vault::open(key, &bound(side, host, guest), proof).is_ok_and(|p| p.is_empty())
}

/// What a computer reaching another is called in that ring: its endpoint's id, shortened. Both
/// ends work it out from the connection, so neither takes the other's word for it.
fn reach_id(node: &str) -> String {
    format!("reach-{}", node.chars().filter(char::is_ascii_alphanumeric).take(16).collect::<String>())
}

/// This computer's name, as the other end shows it.
fn this_computer() -> String {
    Some(line(&sync::this_device().0)).filter(|n| !n.is_empty()).unwrap_or_else(|| "A computer".into())
}

/// Standing by, as Settings shows it: why it isn't (the server's sentence, say), and since when
/// the next try and the next word to the server wait.
struct Standing {
    error: String,
    retry: Option<std::time::Instant>,
    beat: Option<std::time::Instant>,
    /// The pairing code Settings is showing, if any (`reach_pair_start`).
    code: Option<Code>,
}
static STANDING: Mutex<Standing> = Mutex::new(Standing { error: String::new(), retry: None, beat: None, code: None });

/// Keeps this computer reachable while Settings › Account and sync says so (main.rs starts it,
/// once). It stands by only while signed in, with the data open and xtermium unlocked: a locked
/// xtermium shows its tabs to nobody, the person at it or the one reaching it.
pub fn reach_keeper(handle: AppHandle) {
    spawn(async move {
        loop {
            reach_look(&handle).await;
            tokio::time::sleep(REACH_LOOK).await;
        }
    });
}

async fn reach_look(handle: &AppHandle) {
    let asked = {
        let app = handle.state::<App>();
        let s = app.settings.lock().unwrap();
        s.reach && !s.sync_token.is_empty()
    };
    let wanted = asked && !crate::lock::is_locked() && crate::config::key().is_ok();
    let now = std::time::Instant::now();
    match current() {
        Some(ring) if ring.reach && ring.owner => {
            if !wanted {
                STANDING.lock().unwrap().code = None;
                return ring.finish(None, "");
            }
            ring.open_all().await;
            if STANDING.lock().unwrap().beat.is_some_and(|at| at > now) {
                return;
            }
            STANDING.lock().unwrap().beat = Some(now + REACH_BEAT);
            // The server away is no reason to stop; its no is (Pro ended, signed out elsewhere).
            if let Err(e) = reach_tell(handle, &ring.ep).await
                && !later(&e)
            {
                ring.finish(None, "");
                let mut st = STANDING.lock().unwrap();
                // Another account signed in here: a new key puts that right at once (`Own::known_key`).
                (st.error, st.retry, st.code) = (said(&e), (!taken(&e)).then_some(now + PRO_EVERY), None);
                return;
            }
            // A pairing removed on the account page is gone here too, and whoever it let in is out.
            let own = Own::load();
            let before: Vec<String> = own.guest.into_iter().map(|p| p.id).collect();
            if let Ok(listed) = pairs_of(handle, &ring.id).await {
                ring.keep_paired(&before, &listed);
            }
            for id in own.removed {
                tell_removed(handle, &ring.id, &id).await;
            }
        }
        None if wanted => {
            if STANDING.lock().unwrap().retry.is_some_and(|at| at > now) {
                return;
            }
            let stood = reach_stand(handle).await;
            let mut st = STANDING.lock().unwrap();
            match stood {
                Ok(()) => (st.error, st.retry, st.beat) = (String::new(), None, Some(now + REACH_BEAT)),
                // The server's own no (Pro) is asked again in five minutes, anything else in half a one.
                Err((e, away)) => {
                    (st.error, st.retry) = (e, Some(now + if away { Duration::from_secs(30) } else { PRO_EVERY }))
                }
            }
        }
        _ => {
            if !asked {
                let mut st = STANDING.lock().unwrap();
                (st.error, st.retry) = (String::new(), None);
            }
        }
    }
}

/// xtermium was locked (main.rs): a computer standing by shows its tabs to nobody from this moment
/// on, not from the keeper's next look, and on a shared desktop nothing a viewer held stays down.
pub fn locked() {
    coop_log::flush();
    let Some(ring) = current().filter(|r| r.owner) else { return };
    if ring.reach {
        STANDING.lock().unwrap().code = None;
        return ring.finish(None, "");
    }
    let driven: Vec<u32> = ring.st().hosted.iter().filter(|(_, h)| h.controller.is_some()).map(|(t, _)| *t).collect();
    driven.into_iter().for_each(|tab| ring.let_go(tab));
}

/// Whether a ring is on, this computer's or one it joined: it stays so while xtermium is locked or sealed.
pub fn going_on() -> bool {
    current().is_some()
}

/// xtermium is quitting (main.rs `RunEvent::Exit`): a computer standing by goes off the account's
/// list now, not three minutes on. Two seconds at most: quitting never waits on a server.
pub fn quitting() {
    if let Some(ring) = current().filter(|r| r.owner && !r.reach) {
        ring.log(Event::Ended, &ring.owner_id(), None, "quit");
    }
    coop_log::flush();
    let Some(ring) = current().filter(|r| r.reach && r.owner) else { return };
    let path = format!("/v1/coop/devices/{}", ring.id);
    tauri::async_runtime::block_on(async {
        let gone = call(&ring.handle, reqwest::Method::DELETE, &path, None);
        let _ = tokio::time::timeout(Duration::from_secs(2), gone).await;
    });
}

/// Tells the server where this computer is: it is listed for the account's other computers, and
/// the relay keeps letting its endpoint in (`POST /v1/coop/devices`; needs Pro).
async fn reach_tell(handle: &AppHandle, ep: &Endpoint) -> anyhow::Result<()> {
    let body = serde_json::json!({ "node": node_of(ep).await, "name": this_computer(), "os": std::env::consts::OS });
    call(handle, reqwest::Method::POST, "/v1/coop/devices", Some(body)).await.map(|_| ())
}

/// Starts standing by, unless a ring is on. The error says whether trying again soon is worth it
/// (the network or the server was away) or not (the server said no).
async fn reach_stand(handle: &AppHandle) -> Result<(), (String, bool)> {
    let _one = BUSY.lock().await;
    if current().is_some() {
        return Ok(());
    }
    reach_key().map_err(|e| (e, true))?;
    let key = Own::known_key(handle).await.map_err(|e| (e, true))?;
    let ep = bind(key, relay().map_err(|e| (e, false))?, Some(REACH_ALPN)).await.map_err(|e| (e, true))?;
    if let Err(e) = reach_tell(handle, &ep).await {
        ep.close().await;
        return Err((said(&e), later(&e)));
    }
    let me = Person { id: REACH_HOST.into(), name: this_computer(), image: None };
    let ring = Ring::new(handle.clone(), ep.id().to_string(), true, true, ep, me.clone(), me);
    ring.keep(spawn(ring.clone().accept_loop()));
    ring.keep(spawn(ring.clone().emitter()));
    *CURRENT.lock().unwrap() = Some(ring.clone());
    ring.notify();
    Ok(())
}

/// The reached computer's end of the opening, before anything is said back: the dialer's Hello,
/// its proof of the account's data key for this connection, then its pairing code ("" from one
/// paired before) and system.
async fn reach_meet(
    conn: &Connection,
    key: &[u8; 32],
    host: &str,
    guest: &str,
) -> Res<(SendStream, RecvStream, Hello, String, String)> {
    let late = || "Nobody said hello.".to_string();
    let (send, mut recv) =
        tokio::time::timeout(HELLO_WAIT, conn.accept_bi()).await.map_err(|_| late())?.map_err(|e| e.to_string())?;
    let first = tokio::time::timeout(HELLO_WAIT, read_msg(&mut recv, MAX_CTL)).await.map_err(|_| late())??;
    let Some(Msg::Hello(hello)) = first else { return Err("The first message wasn't a Hello.".into()) };
    let second = tokio::time::timeout(HELLO_WAIT, read_msg(&mut recv, MAX_CTL)).await.map_err(|_| late())??;
    let Some(Msg::Proof(proof)) = second else { return Err("No proof followed the Hello.".into()) };
    if !proves(key, "guest", host, guest, &proof) {
        return Err("That computer doesn't hold this account's data key.".into());
    }
    let third = tokio::time::timeout(HELLO_WAIT, read_msg(&mut recv, MAX_CTL)).await.map_err(|_| late())??;
    let Some(Msg::Pair { code, os }) = third else { return Err("No pairing followed the proof.".into()) };
    Ok((send, recv, hello, code.chars().take(16).collect(), line(&os).chars().take(16).collect()))
}

/// The computers the server lists as paired with computer `host` of this account
/// (`GET /v1/coop/pairs`): what the account page left.
async fn pairs_of(handle: &AppHandle, host: &str) -> anyhow::Result<Vec<String>> {
    let v = call(handle, reqwest::Method::GET, &format!("/v1/coop/pairs?host={host}"), None).await?;
    Ok(v["pairs"].as_array().into_iter().flatten().filter_map(|p| p["guest"].as_str().map(str::to_string)).collect())
}

impl Ring {
    /// The opening between two computers of one account, at the one reached. The dialer's Hello,
    /// its proof of the account's data key and its pairing word come first and are checked before
    /// a word goes back: the server's word that the dialer's endpoint is this account's (a
    /// computer signed out can't register one, and a registration lasts a day), then either that
    /// it was paired here before and the server still lists the pairing, or that it brings the
    /// code this computer is showing, which pairs it. None: it was just paired; it opens the tabs
    /// with a connection of its own.
    async fn admit_own(self: &Arc<Self>, conn: &Connection) -> Res<Option<(SendStream, RecvStream, Person, u8)>> {
        if crate::lock::is_locked() {
            return Err("xtermium is locked.".into());
        }
        let (host, guest) = (self.ep.id().to_string(), conn.remote_id().to_string());
        let key = reach_key()?;
        let (mut send, recv, hello, code, os) = reach_meet(conn, &key, &host, &guest).await?;
        if !id_ok(&guest) {
            return Err("That address isn't one the server could know.".into());
        }
        let unsure = |e: anyhow::Error| {
            conn.close(UNSURE.into(), b"unsure");
            said(&e)
        };
        let known = call(&self.handle, reqwest::Method::GET, &format!("/v1/coop/node/{guest}"), None)
            .await
            .map_err(unsure)?;
        if known["mine"].as_bool() != Some(true) {
            return Err("That computer isn't signed in to this account.".into());
        }
        let name = Some(line(&hello.name)).filter(|n| !n.is_empty()).unwrap_or_else(|| "Another computer".into());
        let unpaired = || {
            conn.close(UNPAIRED.into(), b"unpaired");
            "That computer isn't paired with this one.".to_string()
        };
        let mut paired = Own::load().guest.iter().any(|p| p.id == guest);
        if paired {
            // No answer from the server is a no: a pairing the account page removed must not get in.
            let listed = pairs_of(&self.handle, &host).await.map_err(unsure)?;
            if !listed.contains(&guest) {
                Own::edit(|own| own.guest.retain(|p| p.id != guest))?;
                paired = false; // the code it may have brought pairs it anew
            }
        }
        if !paired {
            let shown = {
                let mut st = STANDING.lock().unwrap();
                let shown = st.code.clone();
                let ok = Own::load().guest.len() < MAX_PAIRED && take_code(&mut st.code, &code, std::time::Instant::now());
                ok.then_some(shown).flatten()
            };
            let Some(shown) = shown else { return Err(unpaired()) };
            Own::edit(|own| own.removed.retain(|id| *id != guest))?;
            // The server's copy first (the account page shows it and removes from it): a pairing
            // it won't keep is no pairing.
            let body = serde_json::json!({
                "host": host, "host_name": this_computer(), "host_os": this_os(),
                "guest": guest, "guest_name": name, "guest_os": os,
            });
            if let Err(e) = call(&self.handle, reqwest::Method::POST, "/v1/coop/pairs", Some(body)).await {
                // Nothing was paired, so the code wasn't used: it works again, for the time it had.
                STANDING.lock().unwrap().code.get_or_insert(shown);
                return Err(unsure(e));
            }
            Own::edit(|own| own.guest.push(Paired { id: guest.clone(), name: name.clone(), os: os.clone(), at: now_secs() }))?;
        }
        write_msg(&mut send, &Msg::Hello(self.hello())).await?;
        write_msg(&mut send, &Msg::Proof(prove(&key, "host", &host, &guest))).await?;
        if !paired {
            // Just paired: the answer has to arrive before this end lets go.
            let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
            self.notify();
            return Ok(None);
        }
        let seen = serde_json::json!({ "host": host, "guest": guest });
        let handle = self.handle.clone();
        spawn(async move {
            let _ = call(&handle, reqwest::Method::POST, "/v1/coop/pairs/seen", Some(seen)).await;
        });
        Ok(Some((send, recv, Person { id: reach_id(&guest), name, image: None }, hello.wire)))
    }

    /// Of the computers paired `before` the server was asked, keeps those it still lists
    /// (`listed`, their endpoint ids): one removed on the account page is forgotten here, and cut
    /// off if it is connected.
    fn keep_paired(&self, before: &[String], listed: &[String]) {
        if before.iter().all(|id| listed.contains(id)) {
            return;
        }
        if let Ok(gone) = Own::edit(|own| own.settle(before, listed)) {
            self.cut(&gone);
        }
    }

    /// Closes the connections of the computers with these endpoint ids.
    fn cut(&self, nodes: &[String]) {
        let out: Vec<Connection> = {
            let st = self.st();
            st.peers.values().filter(|p| nodes.contains(&p.conn.remote_id().to_string())).map(|p| p.conn.clone()).collect()
        };
        for conn in &out {
            conn.close(UNPAIRED.into(), b"unpaired");
        }
        self.notify();
    }

    /// While one of your computers is connected, every tab this one runs is shared with it, the
    /// ones opened since too, and its desktops are that computer's to drive (the first one's; a
    /// second one's ask is a yes, `asked`). With nobody connected nothing is shared: a website's
    /// picture is taken several times a second for as long as it is.
    /// ponytail: every tab's frames go to whoever is connected, shown there or not; send only the
    /// tabs their window has open if a computer with many busy tabs makes the link lag.
    async fn open_all(self: &Arc<Self>) {
        let first = self.st().peers.keys().next().cloned();
        let Some(first) = first else {
            let hosted: Vec<u32> = self.st().hosted.keys().copied().collect();
            hosted.into_iter().for_each(|tab| self.unshare(tab));
            return;
        };
        let mut ids: Vec<u32> = self.handle.state::<App>().tabs.lock().unwrap().keys().copied().collect();
        ids.extend(web::open_ids());
        for id in ids {
            let shared = self.st().hosted.contains_key(&id);
            if !shared {
                let _ = self.share(id).await;
            }
        }
        let free: Vec<u32> = {
            let st = self.st();
            st.hosted.iter().filter(|(_, h)| h.info.kind != Shape::Text && h.controller.is_none()).map(|(t, _)| *t).collect()
        };
        for tab in free {
            let _ = self.control(tab, &first);
        }
    }
}

/// A computer of yours that can be reached now, as the server lists it.
#[derive(Deserialize)]
struct ApiDevice {
    id: String,
    name: String,
    #[serde(default)]
    os: String,
    node: Node,
}

/// A computer of yours that can be reached now, as the dialog lists it.
#[derive(Serialize)]
pub struct Computer {
    id: String,
    name: String,
    os: String,
    /// This computer was paired with it: its tabs open without a code.
    paired: bool,
    /// It can be reached now. One that can't is listed only while paired, to be forgotten.
    on: bool,
}

/// The account's computers standing by (`GET /v1/coop/devices`; needs Pro), without this one.
async fn computers(handle: &AppHandle) -> Res<Vec<ApiDevice>> {
    let v = call(handle, reqwest::Method::GET, "/v1/coop/devices", None).await.map_err(|e| said(&e))?;
    let all: Vec<ApiDevice> = parse(v["devices"].clone())?;
    // By its key, standing by or not: the server lists this one for three minutes after a crash.
    let here = Own::key()?.public().to_string();
    Ok(all.into_iter().filter(|d| id_ok(&d.id) && d.id != here).collect())
}

/// Your other computers that can be reached now, then the paired ones that can't.
#[tauri::command]
pub async fn reach_devices(handle: AppHandle) -> Res<Vec<Computer>> {
    let list = computers(&handle).await?;
    let own = Own::load();
    if !own.forgotten.is_empty() {
        let guest = Own::key()?.public().to_string();
        for host in &own.forgotten {
            tell_forgotten(&handle, host, &guest).await;
        }
    }
    Ok(listed(list, own.host))
}

fn listed(on: Vec<ApiDevice>, paired: Vec<Paired>) -> Vec<Computer> {
    let off: Vec<Paired> = paired.iter().filter(|p| !on.iter().any(|d| d.id == p.id)).cloned().collect();
    on.into_iter()
        .map(|d| Computer { paired: paired.iter().any(|p| p.id == d.id), id: d.id, name: line(&d.name), os: line(&d.os), on: true })
        .chain(off.into_iter().map(|p| Computer { id: p.id, name: p.name, os: p.os, paired: true, on: false }))
        .collect()
}

/// Dials computer `d` (three tries) and opens the connection as `admit_own` expects: our Hello,
/// proof and pairing word (`code`: the one that computer shows, or "" when paired before), then
/// their Hello and proof, checked before anything else is read from them.
async fn reach_dial(
    ep: &Endpoint,
    d: &ApiDevice,
    key: &[u8; 32],
    code: &str,
) -> Res<(Connection, SendStream, RecvStream, u8)> {
    let unreachable = || format!("Couldn't reach {}. Its xtermium may be closed, locked or offline.", line(&d.name));
    let addr = d.node.addr(&relay_url(std::env::var("XTERMIUM_COOP_RELAY").ok())?)?;
    let mut dialed = None;
    for _ in 0..3 {
        if let Ok(Ok(c)) = tokio::time::timeout(Duration::from_secs(15), ep.connect(addr.clone(), REACH_ALPN)).await {
            dialed = Some(c);
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let conn = dialed.ok_or_else(unreachable)?;
    let (host, guest) = (conn.remote_id().to_string(), ep.id().to_string());
    let (mut send, mut recv) =
        tokio::time::timeout(HELLO_WAIT, conn.open_bi()).await.map_err(|_| unreachable())?.map_err(|e| e.to_string())?;
    let ours = Hello { user_id: reach_id(&guest), name: this_computer(), image_url: None, wire: WIRE };
    write_msg(&mut send, &Msg::Hello(ours)).await?;
    write_msg(&mut send, &Msg::Proof(prove(key, "guest", &host, &guest))).await?;
    write_msg(&mut send, &Msg::Pair { code: code.into(), os: this_os().into() }).await?;
    // That computer asks the server on the way, so its answer may take longer than a Hello alone.
    let wait = HELLO_WAIT * 2;
    let first = tokio::time::timeout(wait, read_msg(&mut recv, MAX_CTL)).await.map_err(|_| unreachable())?;
    let Ok(Some(Msg::Hello(hello))) = first else {
        // Closed without a word: why is in the close code.
        return Err(match close_code(&conn).await {
            Some(UNPAIRED) if code.is_empty() => NOT_PAIRED.into(),
            Some(UNPAIRED) => WRONG_CODE.into(),
            Some(UNSURE) => REACH_UNSURE.into(),
            _ => REACH_REFUSED.into(),
        });
    };
    let second = tokio::time::timeout(wait, read_msg(&mut recv, MAX_CTL)).await.map_err(|_| unreachable())?;
    let Ok(Some(Msg::Proof(proof))) = second else { return Err(REACH_REFUSED.into()) };
    if !proves(key, "host", &host, &guest, &proof) {
        conn.close(REFUSED.into(), b"not ours");
        return Err(REACH_REFUSED.into());
    }
    Ok((conn, send, recv, hello.wire))
}

/// A connection to computer `id` of yours, opened with `code` ("" when paired before), with the
/// endpoint that made it. A computer standing by itself steps aside for it.
async fn reach_connect(
    handle: &AppHandle,
    id: &str,
    code: &str,
) -> Res<(Endpoint, ApiDevice, Connection, SendStream, RecvStream, u8)> {
    if current().is_some_and(|r| !(r.reach && r.owner)) {
        return Err(IN_RING.into());
    }
    let secret = reach_key()?;
    let d = computers(handle)
        .await?
        .into_iter()
        .find(|d| d.id == id)
        .ok_or("That computer can't be reached right now.")?;
    make_room()?;
    let key = Own::known_key(handle).await?;
    let ep = bind(key, relay()?, None).await?;
    match reach_dial(&ep, &d, &secret, code).await {
        Ok((conn, send, recv, wire)) => Ok((ep, d, conn, send, recv, wire)),
        Err(e) => {
            ep.close().await;
            Err(e)
        }
    }
}

/// Pairs this computer with computer `id` of yours, once: `code` is what that computer shows in
/// Settings › Account and sync › Your computers › Pair a computer. From then on its tabs open
/// without one (`reach_open`).
#[tauri::command]
pub async fn reach_pair(handle: AppHandle, id: String, code: String) -> Res<()> {
    let code = clean_passcode(&code)?;
    let _one = BUSY.lock().await;
    // The server must have heard that an earlier pairing is over before this one is made, not after.
    if Own::load().forgotten.contains(&id) {
        tell_forgotten(&handle, &id, &Own::key()?.public().to_string()).await;
        if Own::load().forgotten.contains(&id) {
            return Err("The sync server can't be reached right now. Try again in a moment.".into());
        }
    }
    let (ep, d, conn, ..) = reach_connect(&handle, &id, &code).await?;
    conn.close(LEFT.into(), b"paired");
    ep.close().await;
    Own::edit(|own| {
        own.host.retain(|p| p.id != d.id);
        own.host.push(Paired { id: d.id.clone(), name: line(&d.name), os: line(&d.os), at: now_secs() });
    })
}

/// Opens the tabs running on computer `id` of yours, which this one was paired with
/// (`reach_pair`): they arrive as a ring's shared tabs do, with the `coop` event, and are yours
/// to type in and drive.
#[tauri::command]
pub async fn reach_open(handle: AppHandle, id: String) -> Res<Payload> {
    let _one = BUSY.lock().await;
    if !Own::load().host.iter().any(|p| p.id == id) {
        return Err(NOT_PAIRED.into());
    }
    let (ep, d, conn, send, recv, wire) = match reach_connect(&handle, &id, "").await {
        Ok(c) => c,
        Err(e) => {
            // That computer no longer knows this one (removed there, or on the account page).
            if e == NOT_PAIRED {
                Own::edit(|own| own.host.retain(|p| p.id != id))?;
            }
            return Err(e);
        }
    };
    let name = Some(line(&d.name)).filter(|n| !n.is_empty()).unwrap_or_else(|| "Your computer".into());
    let host = Person { id: REACH_HOST.into(), name, image: None };
    let me = Person { id: reach_id(&ep.id().to_string()), name: this_computer(), image: None };
    let ring = Ring::new(handle, d.id, false, true, ep, me.clone(), host);
    {
        let mut st = ring.st();
        st.members =
            vec![ApiMember { id: me.id, name: me.name, image: None, state: "approved".into(), node: None, view_only: false }];
        st.link = Some(Link { conn: conn.clone(), ctl: control_writer(send, Default::default()), wire });
        st.stage = "joined";
    }
    let to = ring.clone();
    ring.keep(spawn(read_frames(conn.clone(), move |tab, bytes| to.deliver(tab, bytes))));
    ring.keep(spawn(ring.clone().listen(conn, recv)));
    ring.keep(spawn(ring.clone().emitter()));
    *CURRENT.lock().unwrap() = Some(ring.clone());
    ring.notify();
    Ok(ring.payload())
}

/// A pairing code as Settings shows it: until when it works, in seconds since 1970.
#[derive(Serialize, Clone)]
pub struct PairCode {
    code: String,
    until: u64,
}

/// Shows a pairing code on this computer (it has to be standing by): eight characters, good for
/// ten minutes and for one computer. Typed on another computer of yours, it pairs that one with
/// this one. A new code replaces the one before.
#[tauri::command]
pub fn reach_pair_start() -> Res<PairCode> {
    if !current().is_some_and(|r| r.reach && r.owner) {
        return Err("This computer can't be reached yet. Turn that on first, and wait until it says it can.".into());
    }
    if Own::load().guest.len() >= MAX_PAIRED {
        return Err("Eight computers are paired with this one already. Remove one first.".into());
    }
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    // 32 letters: a byte's low five bits pick one evenly.
    let code: String = crate::vault::random::<8>().iter().map(|b| ALPHABET[usize::from(b & 31)] as char).collect();
    STANDING.lock().unwrap().code =
        Some(Code { code: code.clone(), until: std::time::Instant::now() + CODE_FOR, tries: CODE_TRIES });
    Ok(PairCode { code, until: now_secs() + CODE_FOR.as_secs() })
}

/// Takes the pairing code away (its panel closed).
#[tauri::command]
pub fn reach_pair_stop() {
    STANDING.lock().unwrap().code = None;
}

/// Tells the server that the pairing of `host` (this computer) with `id` is over; once it has
/// heard, it is told no more.
async fn tell_removed(handle: &AppHandle, host: &str, id: &str) {
    if call(handle, reqwest::Method::DELETE, &format!("/v1/coop/pairs/{host}/{id}"), None).await.is_ok() {
        let _ = Own::edit(|own| own.removed.retain(|r| r != id));
    }
}

/// The same from the other end: `guest` (this computer) forgot computer `host`.
async fn tell_forgotten(handle: &AppHandle, host: &str, guest: &str) {
    if call(handle, reqwest::Method::DELETE, &format!("/v1/coop/pairs/{host}/{guest}"), None).await.is_ok() {
        let _ = Own::edit(|own| own.forgotten.retain(|h| h != host));
    }
}

/// Forgets computer `id`, whose tabs this one could open: gone here at once, and from that
/// computer's own list once it sees the server's (within a minute). Pairing again takes a new code.
#[tauri::command]
pub async fn reach_forget(handle: AppHandle, id: String) -> Res<()> {
    if !id_ok(&id) {
        return Err(NOT_PAIRED.into());
    }
    Own::edit(|own| {
        own.host.retain(|p| p.id != id);
        if !own.forgotten.contains(&id) {
            own.forgotten.push(id.clone());
        }
    })?;
    tell_forgotten(&handle, &id, &Own::key()?.public().to_string()).await;
    Ok(())
}

/// Ends the pairing with computer `id`, here and on the server: it can't open this computer's
/// tabs any more, and is cut off if it has them open. Pairing again takes a new code.
#[tauri::command]
pub async fn reach_unpair(handle: AppHandle, id: String) -> Res<()> {
    if !id_ok(&id) {
        return Err("That computer isn't paired with this one.".into());
    }
    Own::edit(|own| {
        own.guest.retain(|p| p.id != id);
        if !own.removed.contains(&id) {
            own.removed.push(id.clone());
        }
    })?;
    if let Some(ring) = current().filter(|r| r.reach && r.owner) {
        ring.cut(std::slice::from_ref(&id));
    }
    // This computer's own list is what lets one in, so it is unpaired whatever the server says;
    // the account page's copy follows when the server hears (`Own::removed`).
    let host = Own::key()?.public().to_string();
    tell_removed(&handle, &host, &id).await;
    Ok(())
}

/// Whether to say that this computer's pairings were dropped, as another account signed in here.
#[tauri::command]
pub fn reach_was_reset() -> bool {
    Own::load().reset
}

/// The person read that notice: it isn't shown again.
#[tauri::command]
pub fn reach_reset_seen() -> Res<()> {
    Own::edit(|own| own.reset = false)
}

/// Whether this computer can be reached now, for Settings › Account and sync: standing by, the
/// computers connected, or why not; the computers paired with it, and the code it is showing.
#[derive(Serialize)]
pub struct ReachStatus {
    standing: bool,
    guests: Vec<String>,
    error: String,
    paired: Vec<Paired>,
    code: Option<PairCode>,
}

#[tauri::command]
pub fn reach_status() -> ReachStatus {
    let ring = current().filter(|r| r.reach && r.owner);
    let mut st = STANDING.lock().unwrap();
    let now = std::time::Instant::now();
    if st.code.as_ref().is_some_and(|c| now >= c.until) {
        st.code = None;
    }
    let code = st.code.as_ref().map(|c| PairCode {
        code: c.code.clone(),
        until: now_secs() + c.until.saturating_duration_since(now).as_secs(),
    });
    ReachStatus {
        standing: ring.is_some(),
        guests: ring.map(|r| r.st().peers.values().map(|p| p.person.name.clone()).collect()).unwrap_or_default(),
        error: st.error.clone(),
        paired: Own::load().guest,
        code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ring ends once its owner has been away for as long as the setting says, never when it says never.
    #[test]
    fn idle_ends_a_ring() {
        let mins = |m: u64| Duration::from_secs(m * 60);
        assert!(!idle_out(120, mins(119)));
        assert!(idle_out(120, mins(120)));
        assert!(!idle_out(0, mins(100_000)), "never");
        // The system's own idle clock answers, and the test's computer was used within a day.
        assert!(idle() < mins(1440) || cfg!(not(any(windows, target_os = "macos"))));
        let mut s = crate::settings::Settings { coop_idle: 7, ..Default::default() };
        s.sanitize();
        assert_eq!(s.coop_idle, 120, "an unknown value falls back to the default, 2 hours");
    }

    fn hello(user: &str) -> Hello {
        Hello { user_id: user.into(), name: "Sam".into(), image_url: None, wire: WIRE }
    }

    fn member(id: &str, state: &str, node: &str) -> ApiMember {
        ApiMember {
            id: id.into(),
            name: id.into(),
            image: None,
            state: state.into(),
            node: Some(Node { id: node.into(), relay: None, addrs: vec![] }),
            view_only: false,
        }
    }

    /// Every message survives encoding with its length in front, and nothing else changes.
    #[test]
    fn messages_round_trip() {
        let key = term::Key { key: "a".into(), ctrl: true, alt: false, shift: false, meta: false };
        let mouse = term::Mouse {
            kind: term::MouseKind::Move,
            button: 0,
            x: 3.5,
            y: 9.0,
            lines: 0,
            ctrl: false,
            alt: false,
            shift: true,
            clicks: 1,
        };
        let share = ShareInfo { tab: 7, title: "build".into(), kind: Shape::Text, cols: 80, rows: 24, w: 0, h: 0 };
        let msgs = vec![
            Msg::Hello(hello("u1")),
            Msg::Share(share),
            Msg::Unshare { tab: 7 },
            Msg::Frame { tab: 7, bytes: (0..=255).cycle().take(100_000).collect() },
            Msg::Input { tab: 7, input: Hands::Key(key) },
            Msg::Input { tab: 7, input: Hands::Text("ls\n".into()) },
            Msg::Input { tab: 7, input: Hands::Mouse(mouse, 8.0, 16.0) },
            Msg::Input {
                tab: 8,
                input: Hands::Desktop(
                    serde_json::to_vec(&rdp::Input::Button { button: 0, down: true, x: 4, y: 5 }).unwrap(),
                ),
            },
            Msg::Resize { tab: 7, cols: 100, rows: 30 },
            Msg::Cursor { tab: 7, user_id: "u2".into(), col: -1, row: 4 },
            Msg::Refresh { tab: 7 },
            Msg::Kicked,
            Msg::Ended,
            Msg::Input { tab: 7, input: Hands::Paste("echo hi
".into()) },
            Msg::Copy { ask: 3, tab: 7, a: (-5, 2), b: (12, 0), block: true, unit: 1 },
            Msg::Selection { ask: 3, a: (-5, 0), b: (12, 79), text: "ls /var/log".into(), cut: false },
            Msg::Control { tab: 8, user_id: "u2".into() },
            Msg::Ask { tab: 8, want: true },
            Msg::Log(true),
            Msg::Site { tab: 8 },
        ];
        for m in &msgs {
            let wire = encode(m).unwrap();
            assert_eq!(u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize, wire.len() - 4);
            assert_eq!(encode(&decode(&wire[4..]).unwrap()).unwrap(), wire);
        }
        let Msg::Input { input: Hands::Key(k), .. } = decode(&encode(&msgs[4]).unwrap()[4..]).unwrap() else {
            panic!("not a key")
        };
        assert_eq!((k.key.as_str(), k.ctrl), ("a", true));
        let Msg::Frame { bytes, .. } = decode(&encode(&msgs[3]).unwrap()[4..]).unwrap() else { panic!("not a frame") };
        assert_eq!(bytes.len(), 100_000);
    }

    /// Messages read back in order from a stream, a cut-off one is an error, a huge length is
    /// refused before it is read, and the end between two messages is just the end.
    #[tokio::test]
    async fn messages_travel_over_a_stream() {
        let (mut a, mut b) = tokio::io::duplex(1 << 16);
        write_msg(&mut a, &Msg::Hello(hello("u1"))).await.unwrap();
        write_msg(&mut a, &Msg::Unshare { tab: 3 }).await.unwrap();
        assert!(matches!(read_msg(&mut b, MAX_CTL).await.unwrap(), Some(Msg::Hello(h)) if h.user_id == "u1"));
        assert!(matches!(read_msg(&mut b, MAX_CTL).await.unwrap(), Some(Msg::Unshare { tab: 3 })));
        a.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
        assert!(read_msg(&mut b, MAX_CTL).await.is_err());
        drop(a);
        let (mut c, mut d) = tokio::io::duplex(64);
        c.write_all(&10u32.to_be_bytes()).await.unwrap();
        c.write_all(&[1, 2]).await.unwrap();
        drop(c);
        assert!(read_msg(&mut d, MAX_CTL).await.is_err());
        let (c, mut d) = tokio::io::duplex(64);
        drop(c);
        assert!(read_msg(&mut d, MAX_CTL).await.unwrap().is_none());
    }

    /// The owner lets in only an address the server lists as approved, with the user it lists.
    #[test]
    fn hello_from_an_unlisted_node_is_refused() {
        let list = vec![
            member("u1", "approved", "node-a"),
            member("u2", "pending", "node-b"),
            member("u3", "kicked", "node-c"),
        ];
        assert_eq!(admit(&list, "node-a", "u1").unwrap().id, "u1");
        // Not on the list at all.
        assert!(admit(&list, "node-z", "u1").is_err());
        // Listed, but waiting or removed.
        assert!(admit(&list, "node-b", "u2").is_err());
        assert!(admit(&list, "node-c", "u3").is_err());
        // An approved address claiming to be somebody else.
        assert!(admit(&list, "node-a", "u2").is_err());
        assert!(admit(&[], "node-a", "u1").is_err());
    }

    #[test]
    fn a_join_needs_a_well_formed_passcode() {
        assert_eq!(clean_passcode("").unwrap_err(), "Type the ring's passcode.");
        assert_eq!(clean_passcode("  - ").unwrap_err(), "Type the ring's passcode.");
        assert_eq!(clean_passcode("a7k2-m9qx").unwrap(), "A7K2M9QX");
        assert_eq!(clean_passcode(" A7K2 M9QX ").unwrap(), "A7K2M9QX");
        // The server's alphabet has no 0, O, 1 or I; and the length is 8.
        assert!(clean_passcode("A7K2M9Q0").is_err());
        assert!(clean_passcode("A7K2M9Q").is_err());
        assert!(clean_passcode("A7K2M9QXX").is_err());
    }

    #[test]
    fn pro_gates_a_ring() {
        let pro = |active| sync::Pro { active, plan: None, until: None };
        assert!(needs_pro(&pro(true)).is_ok());
        assert_eq!(needs_pro(&pro(false)).unwrap_err(), NEEDS_PRO);
        let account = |active| sync::Account { email: String::new(), name: None, image: None, pro: pro(active) };
        // Only an answer that says Pro is off ends a ring; being offline doesn't.
        assert!(pro_lapsed(&Ok(account(false))));
        assert!(!pro_lapsed(&Ok(account(true))));
        assert!(!pro_lapsed(&Err(anyhow::anyhow!("offline"))));
    }

    #[test]
    fn viewers_cannot_use_the_owners_shortcuts() {
        let key = |k: &str, ctrl, shift, meta| term::Key { key: k.into(), ctrl, alt: false, shift, meta };
        assert!(key_ok(&key("a", false, false, false)));
        assert!(key_ok(&key("c", true, false, false)), "Ctrl+C interrupts, it doesn't copy");
        assert!(key_ok(&key("V", false, true, false)), "a capital V is a letter");
        assert!(!key_ok(&key("V", true, true, false)));
        assert!(!key_ok(&key("c", true, true, false)));
        assert!(!key_ok(&key("Insert", false, true, false)));
        assert!(!key_ok(&key("PageUp", false, true, false)));
        assert!(!key_ok(&key("v", false, false, true)));
        assert!(desktop_ok(&rdp::Input::Wheel { dx: 0.0, dy: 1.0 }));
        assert!(!desktop_ok(&rdp::Input::Paste));
        assert!(!desktop_ok(&rdp::Input::Resize { width: 1, height: 1, scale: 0 }));
        assert!(desktop_ok(&rdp::Input::Release));
    }

    /// Shared desktops take nothing to or from a clipboard: no paste of the owner's clipboard, and
    /// no paste typed out either (more text than a key types); a key's character still goes.
    #[test]
    fn shared_desktops_take_no_paste() {
        assert!(!desktop_ok(&rdp::Input::Paste));
        assert!(desktop_ok(&rdp::Input::Text { text: "a".into(), key: None }));
        let theirs = serde_json::to_vec(&rdp::Input::Text { text: "a".into(), key: Some("KeyQ".into()) }).unwrap();
        assert!(matches!(viewers_input(&theirs), Some(rdp::Input::Text { key: None, .. })), "not the viewer's key");
        assert!(desktop_ok(&rdp::Input::Text { text: "e\u{301}".into(), key: None }), "an accent with its letter");
        assert!(!desktop_ok(&rdp::Input::Text { text: "rm -rf /".into(), key: None }));
        assert!(desktop_ok(&rdp::Input::Key { code: "KeyV".into(), down: true }));
        assert!(desktop_ok(&rdp::Input::Button { button: 0, down: true, x: 1, y: 1 }));
        // What a modified viewer would send instead, as the owner reads it: nothing gets through.
        for ev in [rdp::Input::Paste, rdp::Input::Text { text: "x".repeat(KEY_TEXT + 1), key: None }] {
            let json = serde_json::to_vec(&ev).unwrap();
            let back = serde_json::from_slice::<rdp::Input>(&json).unwrap();
            assert!(!desktop_ok(&back));
        }
    }

    /// A Hello carries its sender's protocol version after its own bytes: an app from before reads
    /// the Hello as it always did, and its Hello (no byte) reads as version 1 here.
    #[test]
    fn hellos_say_which_version_they_speak() {
        let new = encode(&Msg::Hello(hello("u1"))).unwrap();
        let Msg::Hello(h) = decode(&new[4..]).unwrap() else { panic!("not a Hello") };
        assert_eq!((h.user_id.as_str(), h.wire), ("u1", WIRE));
        // What an older app does with it: postcard's plain read, which leaves the byte alone.
        let Msg::Hello(old) = postcard::from_bytes::<Msg>(&new[4..]).unwrap() else { panic!("not a Hello") };
        assert_eq!(old.user_id, "u1");
        // An older app's Hello.
        let before = postcard::to_allocvec(&Msg::Hello(hello("u2"))).unwrap();
        let Msg::Hello(h) = decode(&before).unwrap() else { panic!("not a Hello") };
        assert_eq!((h.user_id.as_str(), h.wire), ("u2", 1));
    }

    /// Copy and paste go only to an app that reads them: an older one would drop the connection
    /// over a message it doesn't know (postcard can't skip an unknown variant).
    #[test]
    fn copy_and_paste_wait_for_an_app_that_knows_them() {
        let paste = Msg::Input { tab: 1, input: Hands::Paste("x".into()) };
        let picked = Msg::Selection { ask: 1, a: (0, 0), b: (0, 1), text: "x".into(), cut: false };
        let ask = Msg::Copy { ask: 1, tab: 1, a: (0, 0), b: (0, 1), block: false, unit: 0 };
        for m in [&paste, &picked, &ask] {
            assert_eq!(needs(m), 2);
            assert!(decode(&encode(m).unwrap()[4..]).is_ok());
            // What an app from before (version 1) knows ends at `Ended`: these are past it.
            let b = postcard::to_allocvec(m).unwrap();
            assert!(if let Msg::Input { .. } = m { b[2] > 3 } else { b[0] > 9 });
        }
        assert_eq!(needs(&Msg::Input { tab: 1, input: Hands::Text("x".into()) }), 1);
        assert_eq!(needs(&Msg::Refresh { tab: 1 }), 1);
        // An editor tab's share is only for an app that knows the kind; a terminal's is for all.
        let share = |kind| Msg::Share(ShareInfo { tab: 1, title: "t".into(), kind, cols: 0, rows: 0, w: 0, h: 0 });
        assert_eq!((needs(&share(Shape::Text)), needs(&share(Shape::File)), WIRE >= 7), (1, 7, true));
        assert!(matches!(decode(&encode(&share(Shape::File)).unwrap()[4..]), Ok(Msg::Share(i)) if i.kind == Shape::File));
        // Everyone's selection is version 3: an app of version 2 never gets one.
        let sel = Msg::Selected { tab: 1, user_id: "u1".into(), sel: Some(((-3, 0), (2, 79), false)) };
        assert_eq!(needs(&sel), 3);
        assert!(needs(&sel) > 2 && WIRE >= 3);
        // A click is drawn only by an app that knows the message: the fifth version.
        let click = Msg::Click { tab: 3, user_id: "u1".into(), col: 10, row: 4, button: 2 };
        assert_eq!((needs(&click), WIRE >= 5), (5, true));
        assert!(matches!(decode(&encode(&click).unwrap()[4..]).unwrap(), Msg::Click { tab: 3, col: 10, row: 4, button: 2, .. }));
        assert_eq!(postcard::to_allocvec(&sel).unwrap()[0], 12, "past what a version 2 app knows");
        let Msg::Selected { sel: back, .. } = decode(&encode(&sel).unwrap()[4..]).unwrap() else { panic!("not Selected") };
        assert_eq!(back, Some(((-3, 0), (2, 79), false)));
        let gone = Msg::Selected { tab: 1, user_id: "u1".into(), sel: None };
        assert!(matches!(decode(&encode(&gone).unwrap()[4..]).unwrap(), Msg::Selected { sel: None, .. }));
        // Control of a shared desktop is version 4.
        let control = Msg::Control { tab: 1, user_id: "u1".into() };
        let ask = Msg::Ask { tab: 1, want: true };
        for m in [&control, &ask] {
            assert_eq!(needs(m), 4);
            assert!(needs(m) <= WIRE);
            assert!(postcard::to_allocvec(m).unwrap()[0] > 12, "past what a version 3 app knows");
            assert!(decode(&encode(m).unwrap()[4..]).is_ok());
        }
    }

    /// The owner's word about the log goes only to an app that reads it, after every older message,
    /// and so does the one that a tab is a website to copy from and paste into.
    #[test]
    fn the_newest_notices_are_last_and_wait_for_an_app_that_knows_them() {
        assert_eq!((needs(&Msg::Site { tab: 1 }), WIRE), (9, 9));
        assert_eq!(postcard::to_allocvec(&Msg::Site { tab: 1 }).unwrap(), [19, 1]);
        assert!(matches!(decode(&encode(&Msg::Site { tab: 7 }).unwrap()[4..]), Ok(Msg::Site { tab: 7 })));
        assert_eq!(needs(&Msg::Log(true)), 8);
        assert_eq!(postcard::to_allocvec(&Msg::Log(true)).unwrap(), [18, 1]);
        assert!(matches!(decode(&encode(&Msg::Log(false)).unwrap()[4..]), Ok(Msg::Log(false))));
    }

    /// The log gets the kind of an input and nothing of it: typed text, keys and pastes can't reach
    /// the file, the export or the window, and moving or scrolling isn't counted.
    #[test]
    fn the_log_learns_only_that_someone_typed() {
        let secret = "hunter2";
        let desk = |ev: rdp::Input| Hands::Desktop(serde_json::to_vec(&ev).unwrap());
        let mouse = |kind| Hands::Mouse(term::Mouse { kind, button: 0, x: 1.0, y: 1.0, lines: 0, ctrl: false, alt: false, shift: false, clicks: 1 }, 8.0, 16.0);
        let all = [
            (Hands::Text(secret.into()), Some(Event::Typed)),
            (Hands::Key(term::Key { key: secret.into(), ctrl: false, alt: false, shift: false, meta: false }), Some(Event::Typed)),
            (Hands::Doc(secret.into()), Some(Event::Typed)),
            (Hands::Paste(secret.into()), Some(Event::Pasted)),
            (desk(rdp::Input::Text { text: secret.into(), key: None }), Some(Event::Typed)),
            (desk(rdp::Input::Key { code: secret.into(), down: true }), Some(Event::Typed)),
            (desk(rdp::Input::Key { code: secret.into(), down: false }), None),
            (desk(rdp::Input::Button { button: 0, down: true, x: 1, y: 1 }), Some(Event::Clicked)),
            (desk(rdp::Input::Move { x: 1, y: 1 }), None),
            (mouse(term::MouseKind::Down), Some(Event::Clicked)),
            (mouse(term::MouseKind::Move), None),
            (mouse(term::MouseKind::Wheel), None),
        ];
        crate::config::set_key([7; 32]);
        for (hands, is) in all {
            let what = acted(&hands);
            assert_eq!(what, is);
            if let Some(what) = what {
                let row = serde_json::to_string(&Row { account: "u1".into(), ..Row::new(what) }).unwrap();
                assert!(!row.contains(secret), "{row}");
            }
        }
    }

    #[test]
    fn the_servers_list_says_who_asks_and_who_left() {
        let old = vec![member("in", "approved", "a"), member("waits", "pending", "b"), member("out", "approved", "c"), member("no", "pending", "d")];
        let new = vec![member("in", "approved", "a"), member("waits", "pending", "b"), member("new", "pending", "e"), member("no", "kicked", "d")];
        let got: Vec<_> = list_changes(&old, &new).into_iter().map(|(e, m)| (e, m.id.as_str())).collect();
        assert_eq!(got, [(Event::Asked, "new"), (Event::Left, "out")]);
        assert!(list_changes(&new, &new).is_empty());
    }

    #[test]
    fn a_tab_is_named_by_kind_and_host() {
        let ssh: crate::config::Kind = serde_json::from_value(serde_json::json!({ "type": "ssh", "host": "web1.lan", "port": 22, "user": "root" })).unwrap();
        assert_eq!(kind_and_host(&ssh), ("ssh".to_string(), "web1.lan".to_string()));
        let shell: crate::config::Kind = serde_json::from_value(serde_json::json!({ "type": "shell" })).unwrap();
        assert_eq!(kind_and_host(&shell), ("shell".to_string(), String::new()));
    }

    /// A shared terminal takes everyone's typing; a shared desktop or editor tab only the one
    /// viewer the owner gave control to, and nobody's until the owner gives it.
    #[test]
    fn only_the_viewer_with_control_drives_a_desktop() {
        let click = || Hands::Desktop(serde_json::to_vec(&rdp::Input::Button { button: 0, down: true, x: 1, y: 1 }).unwrap());
        let typing = || Hands::Text("ls".into());
        assert!(!may_drive(None, "u1", &click(), false));
        assert!(may_drive(Some("u1"), "u1", &click(), false));
        assert!(!may_drive(Some("u1"), "u2", &click(), false));
        assert!(may_drive(None, "u1", &typing(), false));
        assert!(may_drive(Some("u2"), "u1", &typing(), false));
        assert!(may_drive(None, "u1", &Hands::Paste("x".into()), false));
        // An editor tab's text is read until the owner gives control, as a desktop is watched.
        let doc = || Hands::Doc("mine".into());
        assert!(!may_drive(None, "u1", &doc(), false) && !may_drive(Some("u2"), "u1", &doc(), false));
        assert!(may_drive(Some("u1"), "u1", &doc(), false) && !may_drive(Some("u1"), "u1", &doc(), true));
    }

    /// Someone let in to watch drives nothing: no typing, no paste, and no desktop even if control
    /// was theirs before the owner set them to watch.
    #[test]
    fn someone_watching_drives_nothing() {
        let click = Hands::Desktop(serde_json::to_vec(&rdp::Input::Button { button: 0, down: true, x: 1, y: 1 }).unwrap());
        assert!(!may_drive(None, "u1", &Hands::Text("ls".into()), true));
        assert!(!may_drive(None, "u1", &Hands::Paste("x".into()), true));
        assert!(!may_drive(Some("u1"), "u1", &click, true));
        let listed: ApiMember = serde_json::from_value(serde_json::json!({ "id": "u1", "name": "A", "state": "approved", "view_only": true })).unwrap();
        assert!(listed.view_only);
        let older: ApiMember = serde_json::from_value(serde_json::json!({ "id": "u1", "name": "A", "state": "approved" })).unwrap();
        assert!(!older.view_only, "a server from before says nothing: they type");
    }

    /// Two computers of one account prove the same key to each other. A proof holds only for the
    /// key, the side that gave it and the two ends of its connection: not sent back, not on another
    /// connection, not from a computer with another account's data.
    #[test]
    fn a_proof_holds_for_one_key_one_side_and_one_connection() {
        let (key, other) = ([7u8; 32], [8u8; 32]);
        let proof = prove(&key, "guest", "host-id", "guest-id");
        assert!(proves(&key, "guest", "host-id", "guest-id", &proof));
        assert!(!proves(&other, "guest", "host-id", "guest-id", &proof), "another account's data key");
        assert!(!proves(&key, "host", "host-id", "guest-id", &proof), "the guest's proof sent back as the host's");
        assert!(!proves(&key, "guest", "other-host", "guest-id", &proof), "replayed to another computer");
        assert!(!proves(&key, "guest", "host-id", "other-guest", &proof), "replayed from another endpoint");
        assert!(!proves(&key, "guest", "host-id", "guest-id", &[]));
        assert!(!proves(&key, "guest", "host-id", "guest-id", &vec![0; 4096]));
        assert_ne!(proof, prove(&key, "guest", "host-id", "guest-id"), "a fresh nonce each time");
        // It travels as the last kind of message, after everything older apps know.
        assert!(postcard::to_allocvec(&Msg::Proof(proof)).unwrap()[0] > 14);
        assert_eq!(reach_id("ab-CD_12"), "reach-abCD12");
        assert!(id_ok(&reach_id(&"f".repeat(64))));
    }

    /// A paste has a limit that keeps it inside one control message, and says it; a copy is cut
    /// at a character's edge, and says so.
    #[test]
    fn pastes_and_copies_have_limits() {
        assert!(paste_ok(&"a".repeat(MAX_PASTE)).is_ok());
        assert_eq!(paste_ok(&"a".repeat(MAX_PASTE + 1)).unwrap_err(), TOO_LONG);
        assert!(TOO_LONG.contains("128 KB"));
        let m = Msg::Input { tab: 1, input: Hands::Paste("a".repeat(MAX_PASTE)) };
        assert!(encode(&m).unwrap().len() - 4 <= MAX_CTL);
        // A copy fits as well.
        let (text, cut) = clip("é".repeat(MAX_COPY));
        let m = Msg::Selection { ask: 1, a: (0, 0), b: (0, 0), text, cut };
        assert!(encode(&m).unwrap().len() - 4 <= MAX_CTL);
        assert_eq!(clip("ab".into()), ("ab".to_string(), false));
        let (text, cut) = clip("é".repeat(MAX_COPY));
        assert_eq!((text.len(), cut), (MAX_COPY, true), "two bytes each: cut between two");
        let (text, _) = clip(format!("a{}", "é".repeat(MAX_COPY)));
        assert_eq!(text.len(), MAX_COPY - 1, "never inside a character");
        assert!(!clip("a".repeat(MAX_COPY)).1);
    }

    #[test]
    fn nodes_round_trip_through_the_servers_json() {
        let id = iroh::SecretKey::generate().public();
        let a = EndpointAddr::new(id)
            .with_ip_addr("203.0.113.5:4433".parse().unwrap())
            .with_ip_addr("[2001:db8::1]:4433".parse().unwrap());
        let n = Node::of(&a);
        assert_eq!(n.id, id.to_string());
        assert_eq!((n.relay.as_deref(), n.addrs.len()), (None, 2));
        let json = serde_json::to_value(&n).unwrap();
        assert_eq!(json["relay"], serde_json::Value::Null);
        let ours = relay_url(None).unwrap();
        assert_eq!(serde_json::from_value::<Node>(json).unwrap().addr(&ours).unwrap(), a);
        assert!(Node { id: "nope".into(), relay: None, addrs: vec![] }.addr(&ours).is_err());
        // Our relay's URL comes back as one, with or without its trailing slash.
        let b = a.clone().with_relay_url(ours.clone());
        assert_eq!(Node::of(&b).addr(&ours).unwrap(), b);
        assert_eq!(Node { relay: Some("https://relay.xtermium.com".into()), ..Node::of(&b) }.addr(&ours).unwrap(), b);
    }

    /// iroh dials any relay an address names, so a ring's node may name ours and no other.
    #[test]
    fn a_node_with_another_relay_is_never_dialed() {
        let ours = relay_url(None).unwrap();
        let n = Node::of(&EndpointAddr::new(iroh::SecretKey::generate().public()).with_ip_addr("203.0.113.5:4433".parse().unwrap()));
        for other in ["https://relay.example/", "http://relay.xtermium.com/", "https://relay.xtermium.com.example/", "https://relay.xtermium.com:8443/", "https://relay.xtermium.com@relay.example/", "not a url"] {
            let r = Node { relay: Some(other.into()), ..n.clone() }.addr(&ours);
            assert_eq!(r, Err("The ring's address isn't valid.".to_string()), "{other}");
        }
        // The one a development build is told to use is ours then, and the public one isn't.
        let dev = relay_url(Some("http://127.0.0.1:3340".into())).unwrap();
        assert!(Node { relay: Some("http://127.0.0.1:3340/".into()), ..n.clone() }.addr(&dev).is_ok());
        assert!(Node { relay: Some(DEFAULT_RELAY.into()), ..n }.addr(&dev).is_err());
    }

    /// Against a running relay that asks the server (deploy/iroh-relay.toml `access.http`): a key
    /// the server doesn't know stays out; once registered for a Pro account it gets in. Run it twice
    /// with `XTERMIUM_COOP_RELAY` set, before and after `POST /v1/coop/node` with the printed id,
    /// with `XTERMIUM_COOP_ONLINE=0` and then `=1`.
    #[test]
    #[ignore = "needs a relay and the server at XTERMIUM_COOP_RELAY"]
    fn the_relay_lets_only_a_registered_key_in() {
        tauri::async_runtime::block_on(async {
            let key = SecretKey::from_bytes(&[7; 32]);
            println!("endpoint id {}", key.public());
            let ep = bind(key, relay().unwrap(), None).await.unwrap();
            let online = tokio::time::timeout(Duration::from_secs(8), ep.online()).await.is_ok();
            ep.close().await;
            assert_eq!(online, std::env::var("XTERMIUM_COOP_ONLINE").as_deref() == Ok("1"));
        });
    }

    /// Our relay and no other: nothing of n0's.
    #[test]
    fn exactly_one_relay_of_ours() {
        let urls = |mode: Res<RelayMode>| {
            mode.unwrap().relay_map().urls::<Vec<RelayUrl>>().into_iter().map(|u| u.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(urls(relay_of(None)), ["https://relay.xtermium.com/"]);
        assert_eq!(urls(relay_of(Some("  ".into()))), ["https://relay.xtermium.com/"]);
        assert_eq!(urls(relay_of(Some("http://127.0.0.1:3340".into()))), ["http://127.0.0.1:3340/"]);
        assert!(relay_of(Some("not a url".into())).is_err());
        assert!(!urls(relay_of(None)).iter().any(|u| u.contains("iroh") || u.contains("n0")));
    }

    /// The owner knows everyone's traffic (theirs is their link turned round); a viewer knows its
    /// own, and the owner's only while nobody else is in the ring.
    #[test]
    fn traffic_is_told_per_person() {
        let t = |id: &str, up, down| Traffic { id: id.into(), up, down };
        let links = [("a".to_string(), 100, 7), ("b".to_string(), 50, 3)];
        assert_eq!(tally("me", &links, true), [t("me", 150, 10), t("a", 7, 100), t("b", 3, 50)]);
        assert_eq!(tally("me", &links[..1], true), [t("me", 100, 7), t("a", 7, 100)]);
        assert_eq!(tally("me", &links[..1], false), [t("me", 100, 7)]);
        assert_eq!(tally("me", &[], true), []);
    }

    #[test]
    fn user_ids_are_checked_before_a_path() {
        assert!(id_ok("a1B2_c-3"));
        assert!(!id_ok(""));
        assert!(!id_ok("../rings"));
        assert!(!id_ok("a/b"));
    }

    /// A viewer too far behind loses its backlog, once, instead of the ring growing without end.
    #[tokio::test]
    async fn a_slow_viewer_is_resynced() {
        let (q, mut rx) = Queue::new();
        q.push(vec![0; 10]);
        assert_eq!(q.pending.load(Relaxed), 10);
        q.pending.store(BACKLOG + 1, Relaxed);
        q.push(vec![1; 10]);
        assert!(q.lagged.load(Relaxed), "too much unsent: told to give up what it holds");
        assert_eq!(rx.try_recv().unwrap().len(), 10);
        assert!(rx.try_recv().is_err(), "the frame past the limit was dropped");
    }

    /// What the owner decided holds from the click on: against a list asked for before the server
    /// heard, against one that arrives late, and so against a redial (`admit`), until a list asked
    /// for afterwards shows it.
    #[test]
    fn a_decision_holds_until_the_server_has_it() {
        let list = || vec![member("u1", "approved", "node-a"), member("u2", "approved", "node-b")];
        let mut d = Decisions::default();
        d.approve("u1", false, None);
        d.approve("u2", false, None);
        let before = d.look();
        let (kick, watch) = (d.make("u1", true), d.make("u2", false));
        let mut m = list();
        assert!(d.listed(before, &mut m));
        assert!(admit(&m, "node-a", "u1").is_err(), "a redial after the kick");
        assert!(admit(&m, "node-b", "u2").unwrap().view_only);
        // The server is away, and still lists both as before.
        assert_eq!(d.unheard().len(), 2);
        let look = d.look();
        let mut m = list();
        assert!(d.listed(look, &mut m) && m[0].state == "kicked" && m[1].view_only);
        // It hears while a look is on its way, whose answer may be from before.
        let (late, crossing) = (d.look(), d.look());
        d.hear(kick);
        d.hear(watch);
        assert!(d.unheard().is_empty());
        let mut m = list();
        assert!(d.listed(crossing, &mut m) && m[0].state == "kicked" && m[1].view_only);
        // With the server's word alone, what the owner decided still holds: the kicked one needs a
        // new yes and the other only watches. An older answer is ignored.
        let look = d.look();
        let mut m = list();
        assert!(d.listed(look, &mut m) && m[0].state == "pending" && m[1].view_only);
        assert!(!d.listed(late, &mut list()));
        // Someone taken out who asks anew is asking, not out.
        d.make("u1", true);
        let look = d.look();
        let mut m = vec![member("u1", "pending", "node-c")];
        assert!(d.listed(look, &mut m) && m[0].state == "pending" && d.unheard().is_empty());
    }

    /// The server's list alone lets nobody in: only whom the owner said yes to, from the address
    /// that yes holds for, and to type only if the yes said so.
    #[test]
    fn only_the_owners_yes_lets_someone_in() {
        let mut d = Decisions::default();
        let listed = |d: &mut Decisions, mut m: Vec<ApiMember>| {
            let look = d.look();
            assert!(d.listed(look, &mut m));
            m
        };
        let m = listed(&mut d, vec![member("u1", "approved", "node-a")]);
        assert!(admit(&m, "node-a", "u1").is_err(), "never approved here");
        assert_eq!(m[0].state, "pending", "shown as asking");
        // A list asked for before the yes still shows them asking, and takes nothing away.
        let early = d.look();
        d.approve("u1", true, None);
        assert!(d.listed(early, &mut [member("u1", "pending", "node-a")]));
        let m = listed(&mut d, vec![member("u1", "approved", "node-a")]);
        assert!(admit(&m, "node-a", "u1").unwrap().view_only, "to watch, whatever the server says");
        assert!(
            admit(&listed(&mut d, vec![member("u1", "approved", "node-b")]), "node-b", "u1").is_err(),
            "another address"
        );
        assert!(admit(&listed(&mut d, vec![member("u1", "approved", "node-a")]), "node-a", "u1").is_ok());
        // Asking anew ends the yes.
        listed(&mut d, vec![member("u1", "pending", "node-a")]);
        assert!(admit(&listed(&mut d, vec![member("u1", "approved", "node-a")]), "node-a", "u1").is_err());
        // Set to watch here, they stay so once the server has heard.
        d.approve("u1", false, None);
        let no = d.make("u1", false);
        d.hear(no);
        listed(&mut d, vec![member("u1", "approved", "node-a")]);
        assert!(admit(&listed(&mut d, vec![member("u1", "approved", "node-a")]), "node-a", "u1").unwrap().view_only);
    }

    /// However often viewers ask for a tab whole, it goes at once and then once every `WHOLE_EVERY`,
    /// and an ask is never lost.
    #[test]
    fn whole_tabs_are_sent_only_so_often() {
        let (mut w, now) = (Whole::default(), std::time::Instant::now());
        assert_eq!(w.ask(now), Some(Duration::ZERO));
        let soon = now + Duration::from_millis(50);
        assert_eq!(w.ask(soon), Some(Duration::from_millis(200)));
        assert_eq!(w.ask(soon), None, "the one on its way serves this ask too");
        w.sent(now + WHOLE_EVERY);
        assert!(w.ask(now + WHOLE_EVERY).is_some_and(|d| !d.is_zero()));
        w.sent(now + WHOLE_EVERY * 2);
        assert_eq!(w.ask(now + WHOLE_EVERY * 3), Some(Duration::ZERO));
    }

    /// A shared website's input goes one event after another, and a viewer who loses control
    /// leaves nothing behind but the letting go.
    #[tokio::test]
    async fn a_shared_websites_input_keeps_its_order() {
        use crate::web::Act;
        let key = |down| Act::Hands(rdp::Input::Key { code: "KeyA".into(), down });
        let released = |a: Option<Act>| matches!(a, Some(Act::Hands(rdp::Input::Release)));
        let site = SiteInput::default();
        site.push(key(true));
        site.push(key(false));
        assert!(matches!(site.next().await, Some(Act::Hands(rdp::Input::Key { down: true, .. }))));
        assert!(matches!(site.next().await, Some(Act::Hands(rdp::Input::Key { down: false, .. }))));
        // A copy the page never got to is answered with nothing, not left waiting.
        let (to, got) = tokio::sync::oneshot::channel();
        site.push(key(true));
        site.push(Act::Copy { cut: true, to });
        site.release();
        assert!(got.await.is_err());
        assert!(released(site.next().await));
        for _ in 0..=SITE_WAITING {
            site.push(key(true));
        }
        assert!(released(site.next().await), "too much waiting: all of it let go");
        assert!(site.waiting.lock().unwrap().is_empty());
        site.push(key(true));
        site.end();
        assert!(released(site.next().await));
        assert!(site.next().await.is_none());
    }

    /// A tab no longer shared gives its stream back: a connection has 100, and one tab after another
    /// may be shared for as long as it lasts. Run by hand: `cargo test -- --ignored coop`.
    #[test]
    #[ignore = "opens sockets on this computer"]
    fn loopback_streams_are_given_back() {
        tauri::async_runtime::block_on(async {
            let owner = bind(SecretKey::generate(), RelayMode::Disabled, Some(ALPN)).await.unwrap();
            let viewer = bind(SecretKey::generate(), RelayMode::Disabled, None).await.unwrap();
            let port = owner.bound_sockets().into_iter().find(|s| s.is_ipv4()).expect("an IPv4 socket").port();
            let to = EndpointAddr::new(owner.id()).with_ip_addr(SocketAddr::from(([127, 0, 0, 1], port)));
            let accepted = {
                let owner = owner.clone();
                spawn(async move { owner.accept().await.unwrap().await.unwrap() })
            };
            let conn = viewer.connect(to, ALPN).await.unwrap();
            let host = accepted.await.unwrap();
            let (tx, mut frames) = unbounded_channel();
            spawn(read_frames(conn.clone(), move |tab, _| _ = tx.send(tab)));
            for tab in 0..150 {
                let (q, rx) = Queue::new();
                spawn(frame_writer(host.clone(), tab, rx, q.counters(), || {}));
                q.push(vec![1; 10]);
                let got = tokio::time::timeout(Duration::from_secs(5), frames.recv()).await;
                assert_eq!(got.unwrap_or_else(|_| panic!("no frame of tab {tab}")), Some(tab));
            }
            conn.close(LEFT.into(), b"left");
            owner.close().await;
            viewer.close().await;
        });
    }

    /// A pairing code pairs one computer, once, for ten minutes, and gives out after five wrong
    /// tries; a computer that brings none (it thinks it is paired) costs no try.
    #[test]
    fn a_pairing_code_is_good_once_and_not_for_guessing() {
        let now = std::time::Instant::now();
        let fresh = || Some(Code { code: "A7K2M9QX".into(), until: now + CODE_FOR, tries: CODE_TRIES });
        let mut open = fresh();
        assert!(!take_code(&mut open, "", now), "no code brought");
        assert!(open.as_ref().is_some_and(|c| c.tries == CODE_TRIES), "which costs no try");
        assert!(take_code(&mut open, "A7K2M9QX", now));
        assert!(open.is_none() && !take_code(&mut open, "A7K2M9QX", now), "used up by the first computer");

        let mut open = fresh();
        for _ in 0..CODE_TRIES {
            assert!(!take_code(&mut open, "ZZZZZZZZ", now));
        }
        assert!(!take_code(&mut open, "A7K2M9QX", now), "five wrong tries took the code away");

        let mut open = fresh();
        assert!(!take_code(&mut open, "A7K2M9QX", now + CODE_FOR), "ten minutes on it has run out");
        assert!(!take_code(&mut None, "A7K2M9QX", now), "no code is being shown");
    }

    /// The server's list only takes pairings away, and never one made while it was answering.
    #[test]
    fn a_pairing_made_while_the_server_answers_stays() {
        let pair = |id: &str| Paired { id: id.into(), name: id.into(), os: "linux".into(), at: 1 };
        let mut own = Own { guest: vec![pair("kept"), pair("removed"), pair("new")], ..Default::default() };
        let gone = own.settle(&["kept".into(), "removed".into()], &["kept".into(), "unknown".into()]);
        assert_eq!(gone, ["removed"]);
        assert_eq!(own.guest, [pair("kept"), pair("new")]);
        // The file holds it all, and one from before `removed` still reads.
        own.removed.push("removed".into());
        let back: Own = toml::from_str(&toml::to_string(&own).unwrap()).unwrap();
        assert_eq!((back.guest.len(), back.removed.len()), (2, 1));
        assert!(toml::from_str::<Own>("key = \"ab\"").unwrap().removed.is_empty());
    }

    /// Another account's key and pairings go, with a notice that stays until it is read; a
    /// computer that had no pairing has nothing to say.
    #[test]
    fn dropped_pairings_are_told_until_read() {
        let mut own = Own { key: "ab".into(), ..Default::default() };
        own.fresh();
        assert!(own.key.is_empty() && !own.reset, "nothing was paired");
        own.host.push(Paired { id: "a".into(), name: "a".into(), os: "linux".into(), at: 1 });
        own.fresh();
        assert!(own.host.is_empty() && own.reset);
        own.fresh();
        assert!(own.reset, "still unread");
    }

    /// A paired computer that is off stays on the list, once, so it can be forgotten.
    #[test]
    fn paired_computers_that_are_off_are_listed() {
        let node = || Node { id: "n".into(), relay: None, addrs: vec![] };
        let on = |id: &str| ApiDevice { id: id.into(), name: id.into(), os: "linux".into(), node: node() };
        let pair = |id: &str| Paired { id: id.into(), name: id.into(), os: "linux".into(), at: 1 };
        let list = listed(vec![on("a"), on("b")], vec![pair("b"), pair("c")]);
        let said: Vec<_> = list.iter().map(|c| (c.id.as_str(), c.paired, c.on)).collect();
        assert_eq!(said, [("a", false, true), ("b", true, true), ("c", true, false)]);
    }

    /// Two endpoints on this computer (no relay) open as two computers of one account do. With the
    /// same data key each proves itself to the other, but only a computer that is paired gets an
    /// answer: one that brings the code being shown is paired by it, once, and from then on gets
    /// in without. A dialer with another account's key gets nothing back whatever it brings.
    /// Run by hand: `cargo test -- --ignored coop`.
    #[test]
    #[ignore = "opens sockets on this computer"]
    fn loopback_computers_pair_once_and_prove_the_same_key() {
        tauri::async_runtime::block_on(async {
            let (ours, theirs) = ([7u8; 32], [8u8; 32]);
            let reached = bind(SecretKey::generate(), RelayMode::Disabled, Some(REACH_ALPN)).await.unwrap();
            let port = reached.bound_sockets().into_iter().find(|s| s.is_ipv4()).expect("an IPv4 socket").port();
            let device = ApiDevice {
                id: reached.id().to_string(),
                name: "office".into(),
                os: "linux".into(),
                node: Node { id: reached.id().to_string(), relay: None, addrs: vec![format!("127.0.0.1:{port}")] },
            };
            // The reached computer's side, as `admit_own` decides, without the server's part.
            let served = {
                let reached = reached.clone();
                spawn(async move {
                    let mut kept = vec![];
                    let mut paired: Vec<String> = vec![];
                    let mut open = Some(Code {
                        code: "A7K2M9QX".into(),
                        until: std::time::Instant::now() + CODE_FOR,
                        tries: CODE_TRIES,
                    });
                    while let Some(incoming) = reached.accept().await {
                        let conn = incoming.await.unwrap();
                        let (host, guest) = (reached.id().to_string(), conn.remote_id().to_string());
                        let Ok((mut send, recv, said, code, os)) = reach_meet(&conn, &ours, &host, &guest).await else {
                            conn.close(REFUSED.into(), b"refused");
                            continue;
                        };
                        assert_eq!((said.user_id, os.as_str()), (reach_id(&guest), this_os()));
                        if !paired.contains(&guest) {
                            if !take_code(&mut open, &code, std::time::Instant::now()) {
                                conn.close(UNPAIRED.into(), b"unpaired");
                                continue;
                            }
                            paired.push(guest.clone());
                        }
                        write_msg(&mut send, &Msg::Hello(hello("office"))).await.unwrap();
                        write_msg(&mut send, &Msg::Proof(prove(&ours, "host", &host, &guest))).await.unwrap();
                        kept.push((conn, send, recv));
                    }
                })
            };
            let dial = async |ep: &Endpoint, key: &[u8; 32], code: &str| {
                reach_dial(ep, &device, key, code).await.map(|(.., wire)| wire).map_err(|e| e.to_string())
            };
            let mine = bind(SecretKey::generate(), RelayMode::Disabled, None).await.unwrap();
            assert_eq!(dial(&mine, &ours, "").await, Err(NOT_PAIRED.to_string()), "not paired, no code");
            assert_eq!(dial(&mine, &ours, "ZZZZZZZZ").await, Err(WRONG_CODE.to_string()));
            assert_eq!(dial(&mine, &ours, "A7K2M9QX").await, Ok(WIRE), "the code being shown pairs it");
            assert_eq!(dial(&mine, &ours, "").await, Ok(WIRE), "paired: in without a code from now on");
            let second = bind(SecretKey::generate(), RelayMode::Disabled, None).await.unwrap();
            assert_eq!(dial(&second, &ours, "A7K2M9QX").await, Err(WRONG_CODE.to_string()), "a code pairs one computer");
            let stranger = bind(SecretKey::generate(), RelayMode::Disabled, None).await.unwrap();
            assert_eq!(dial(&stranger, &theirs, "A7K2M9QX").await, Err(REACH_REFUSED.to_string()), "another data key");
            // A ring's viewer dialing a computer standing by speaks another protocol: no connection at all.
            let addr = device.node.addr(&relay_url(None).unwrap()).unwrap();
            assert!(tokio::time::timeout(Duration::from_secs(5), stranger.connect(addr, ALPN)).await.is_ok_and(|c| c.is_err()));
            served.abort();
        });
    }

    /// Only a connected, approved member who is not watching only types, controls or asks: a row
    /// that is gone, pending or kicked is no permission.
    #[test]
    fn only_a_connected_approved_member_takes_part() {
        let row = |state: &str| vec![member("u1", state, "n")];
        assert!(may_take_part(true, &row("approved"), "u1"));
        assert!(!may_take_part(false, &row("approved"), "u1"), "not connected");
        assert!(!may_take_part(true, &[], "u1"), "no row");
        assert!(!may_take_part(true, &row("pending"), "u1"));
        assert!(!may_take_part(true, &row("kicked"), "u1"));
        assert!(!may_take_part(true, &row("approved"), "u2"), "someone else's row");
        let mut watching = row("approved");
        watching[0].view_only = true;
        assert!(!may_take_part(true, &watching, "u1"));
    }

    /// What a viewer had sent but the owner had not read is dropped once the owner closes on them.
    #[test]
    #[ignore = "opens sockets on this computer"]
    fn loopback_nothing_is_read_after_the_owner_closes() {
        tauri::async_runtime::block_on(async {
            let owner = bind(SecretKey::generate(), RelayMode::Disabled, Some(ALPN)).await.unwrap();
            let viewer = bind(SecretKey::generate(), RelayMode::Disabled, None).await.unwrap();
            let port = owner.bound_sockets().into_iter().find(|s| s.is_ipv4()).unwrap().port();
            let to = EndpointAddr::new(owner.id()).with_ip_addr(SocketAddr::from(([127, 0, 0, 1], port)));
            let served = {
                let owner = owner.clone();
                spawn(async move {
                    let conn = owner.accept().await.unwrap().await.unwrap();
                    let (send, recv, _) = open_host(&conn, &hello("owner"), |_| Ok(())).await.unwrap();
                    (conn, send, recv)
                })
            };
            let conn = viewer.connect(to, ALPN).await.unwrap();
            let (send, _recv, _) = open_guest(&conn, &hello("u1")).await.unwrap();
            let ctl = control_writer(send, Default::default());
            for text in ["first", "second"] {
                ctl.send(Msg::Input { tab: 7, input: Hands::Text(text.into()) }).unwrap();
            }
            let (owners, _send, mut recv) = served.await.unwrap();
            assert!(matches!(next_msg(&owners, &mut recv).await, Some(Msg::Input { .. })));
            tokio::time::sleep(Duration::from_millis(500)).await;
            owners.close(KICKED.into(), b"removed");
            assert!(next_msg(&owners, &mut recv).await.is_none(), "read after the close");
            for ep in [owner, viewer] {
                ep.close().await;
            }
        });
    }

    /// A page that answers a copy late answers nobody who lost control, or the right to take part,
    /// in between: what is selected by then is the owner's.
    #[test]
    #[ignore = "opens sockets on this computer"]
    #[allow(clippy::await_holding_lock)] // the lock is the point: no other test may lock the app meanwhile
    fn loopback_a_late_copy_from_a_website_needs_control_still() {
        use crate::web::Act;
        let _one = crate::lock::TESTING.lock().unwrap_or_else(|e| e.into_inner());
        let handle = crate::tests::app();
        tauri::async_runtime::block_on(async {
            let owner = bind(SecretKey::generate(), RelayMode::Disabled, Some(ALPN)).await.unwrap();
            let viewer = bind(SecretKey::generate(), RelayMode::Disabled, None).await.unwrap();
            let port = owner.bound_sockets().into_iter().find(|s| s.is_ipv4()).unwrap().port();
            let to = EndpointAddr::new(owner.id()).with_ip_addr(SocketAddr::from(([127, 0, 0, 1], port)));
            let (conn, _theirs) = tokio::join!(async { owner.accept().await.unwrap().await.unwrap() }, viewer.connect(to, ALPN));
            let person = |id: &str| Person { id: id.into(), name: id.into(), image: None };
            let ring = Ring::new(handle, "r".into(), true, false, owner.clone(), person("owner"), person("owner"));
            let (ctl, mut answers) = unbounded_channel();
            let (sink, _frames) = unbounded_channel();
            let site = Arc::new(SiteInput::default());
            {
                let mut st = ring.st();
                st.members = vec![member("u1", "approved", "n")];
                st.peers.insert("u1".into(), Peer { person: person("u1"), conn, ctl, queues: HashMap::new(), wire: WIRE });
                let info = ShareInfo { tab: 7, title: String::new(), kind: Shape::Picture, cols: 0, rows: 0, w: 0, h: 0 };
                let what = coop_log::Tab { id: 7, name: String::new(), kind: String::new(), host: String::new() };
                st.hosted.insert(7, Hosted { info, sink: sink.downgrade(), force: Default::default(), tasks: vec![], controller: None, whole: Whole::default(), site: Some(site.clone()), what });
            }
            let control = |who: Option<&str>| ring.st().hosted.get_mut(&7).unwrap().controller = who.map(Into::into);
            let watching = |on| ring.st().members[0].view_only = on;
            for (ask, lose, gets) in [(1, None, "picked"), (2, Some("control"), ""), (3, Some("part"), "")] {
                control(Some("u1"));
                watching(false);
                ring.on_peer(&person("u1"), Msg::Copy { ask, tab: 7, a: (0, 0), b: (0, 0), block: false, unit: 0 });
                let Some(Act::Copy { to, cut: false }) = site.next().await else { panic!("no copy for the page") };
                match lose {
                    Some("control") => control(None),
                    Some(_) => watching(true),
                    None => {}
                }
                to.send("picked".into()).unwrap();
                let got = tokio::time::timeout(Duration::from_secs(5), answers.recv()).await.unwrap();
                let Some(Msg::Selection { ask: of, text, .. }) = got else { panic!("no answer") };
                assert_eq!((of, text.as_str()), (ask, gets), "{lose:?}");
            }
            for ep in [owner, viewer] {
                ep.close().await;
            }
        });
    }

    /// Two endpoints on this computer (no relay): the owner admits the viewer from a fake approved
    /// list, a tab's frames reach the viewer on their own stream byte for byte, the viewer's input
    /// reaches the owner, and an address not on the list is closed out. Run by hand:
    /// `cargo test -- --ignored coop`.
    #[test]
    #[ignore = "opens sockets on this computer"]
    fn loopback_streams_a_frame_end_to_end() {
        tauri::async_runtime::block_on(async {
            let owner = bind(SecretKey::generate(), RelayMode::Disabled, Some(ALPN)).await.unwrap();
            let viewer = bind(SecretKey::generate(), RelayMode::Disabled, None).await.unwrap();
            let stranger = bind(SecretKey::generate(), RelayMode::Disabled, None).await.unwrap();
            let on_loopback = |ep: &Endpoint| {
                let port = ep.bound_sockets().into_iter().find(|s| s.is_ipv4()).expect("an IPv4 socket").port();
                EndpointAddr::new(ep.id()).with_ip_addr(SocketAddr::from(([127, 0, 0, 1], port)))
            };
            let approved = vec![member("u1", "approved", &viewer.id().to_string())];
            // No discovery of any kind: addresses come from the server alone.
            for ep in [&owner, &viewer] {
                assert!(ep.address_lookup().unwrap().is_empty());
            }

            // The owner's side: greet whoever dials, keep the first admitted one.
            let (up_tx, mut up_rx) = unbounded_channel::<Msg>();
            let served = {
                let (owner, approved) = (owner.clone(), approved.clone());
                spawn(async move {
                    let mut kept = vec![];
                    while let Some(incoming) = owner.accept().await {
                        let conn = incoming.await.unwrap();
                        let node = conn.remote_id().to_string();
                        match open_host(&conn, &hello("owner"), |h| admit(&approved, &node, &h.user_id).map(|_| ())).await {
                            Ok((send, mut recv, who)) => {
                                assert_eq!(who.user_id, "u1");
                                let ctl = control_writer(send, Default::default());
                                ctl.send(Msg::Share(ShareInfo {
                                    tab: 7,
                                    title: "build".into(),
                                    kind: Shape::Text,
                                    cols: 80,
                                    rows: 24,
                                    w: 0,
                                    h: 0,
                                }))
                                .unwrap();
                                let (q, rx) = Queue::new();
                                spawn(frame_writer(conn.clone(), 7, rx, q.counters(), || {}));
                                for n in 0..3u8 {
                                    q.push(vec![n; 300_000]);
                                }
                                let up = up_tx.clone();
                                spawn(async move {
                                    while let Ok(Some(m)) = read_msg(&mut recv, MAX_CTL).await {
                                        let _ = up.send(m);
                                    }
                                });
                                kept.push((conn, ctl, q));
                            }
                            Err(_) => conn.close(REFUSED.into(), b"refused"),
                        }
                    }
                })
            };

            // An address nobody approved is closed out.
            let c = stranger.connect(on_loopback(&owner), ALPN).await.unwrap();
            let refused = open_guest(&c, &hello("u1")).await;
            assert!(refused.is_err(), "the stranger got in");
            assert_eq!(close_code(&c).await, Some(REFUSED));

            // The viewer is let in, hears of the share and gets the frames.
            let conn = viewer.connect(on_loopback(&owner), ALPN).await.unwrap();
            let (send, mut recv, who) = open_guest(&conn, &hello("u1")).await.unwrap();
            assert_eq!(who.user_id, "owner");
            let ctl = control_writer(send, Default::default());
            let Some(Msg::Share(info)) = read_msg(&mut recv, MAX_CTL).await.unwrap() else { panic!("no Share") };
            assert_eq!((info.tab, info.cols), (7, 80));
            let (frames_tx, mut frames) = unbounded_channel();
            spawn(read_frames(conn.clone(), move |tab, bytes| {
                let _ = frames_tx.send((tab, bytes));
            }));
            for n in 0..3u8 {
                let (tab, bytes) = tokio::time::timeout(Duration::from_secs(10), frames.recv())
                    .await
                    .expect("a frame in time")
                    .unwrap();
                assert_eq!(
                    (tab, bytes.len(), bytes[0], bytes[299_999]),
                    (7, 300_000, n, n),
                    "frames arrive whole and in order"
                );
            }

            // The viewer's input reaches the owner.
            ctl.send(Msg::Input { tab: 7, input: Hands::Text("ls\n".into()) }).unwrap();
            let Some(Msg::Input { tab: 7, input: Hands::Text(t) }) =
                tokio::time::timeout(Duration::from_secs(10), up_rx.recv()).await.expect("input in time")
            else {
                panic!("no input")
            };
            assert_eq!(t, "ls\n");

            // The connection counts what crossed it (`coop_traffic`): the three frames came in, the input went out.
            let seen = conn.stats();
            assert!(seen.udp_rx.bytes > 900_000 && seen.udp_tx.bytes > 0, "the traffic is counted");

            conn.close(LEFT.into(), b"left");
            served.abort();
            for ep in [owner, viewer, stranger] {
                ep.close().await;
            }

            // A development setup without our relay running (nothing answers at the address) still
            // connects over the direct addresses the server hands out.
            let dead = || relay_of(Some("http://127.0.0.1:9".into())).unwrap();
            let (a, b) = (bind(SecretKey::generate(), dead(), Some(ALPN)).await.unwrap(), bind(SecretKey::generate(), dead(), None).await.unwrap());
            let to = on_loopback(&a);
            let accepted = {
                let a = a.clone();
                spawn(async move { a.accept().await.unwrap().await.map(|_| ()).is_ok() })
            };
            let c = tokio::time::timeout(Duration::from_secs(20), b.connect(to, ALPN))
                .await
                .expect("connected in time")
                .unwrap();
            assert!(accepted.await.unwrap());
            c.close(LEFT.into(), b"left");
            for ep in [a, b] {
                ep.close().await;
            }
        });
    }
}
