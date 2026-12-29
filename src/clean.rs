//! Cleans what the UI, an import or a sync hands over before it's stored or used: no control
//! characters, no stray spaces, numbers inside their ranges, names that work as names and as
//! file names.

use crate::config::{Endpoint, Kind, Store};
use crate::settings::Settings;

/// One line of text: trimmed, without control characters.
pub fn text(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
}

/// Another person's name or title, to be shown inside a sentence: no control characters, and no
/// direction marks, which would reorder what is written around it.
pub fn shown(s: &str) -> String {
    text(&s.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect::<String>())
}

/// Several lines (notes): control characters other than line breaks and tabs go.
fn lines(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect::<String>().trim().to_string()
}

/// A host name or address: no spaces anywhere.
fn host(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !c.is_whitespace()).collect()
}

/// `a / b//c ` → `a/b/c`: folder paths in the session tree.
pub fn folder(s: &str) -> String {
    s.split('/').map(text).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/")
}

/// `#rrggbb` (lower case), or "" for none.
fn color(s: &str) -> String {
    let s = s.trim().to_ascii_lowercase();
    let ok = s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit());
    if ok { s } else { String::new() }
}

/// A built-in icon name or a `data:` image; anything else goes.
fn icon(s: &str) -> String {
    let named =
        !s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if named || s.starts_with("data:image/") { s.to_string() } else { String::new() }
}

fn finite(v: f32, lo: f32, hi: f32, default: f32) -> f32 {
    if v.is_finite() { v.clamp(lo, hi) } else { default }
}

/// A file name that works on Windows, macOS and Linux: no path separators or reserved
/// characters, not a reserved device name, no trailing dot or space.
pub fn file_name(s: &str) -> String {
    let mut name: String = text(s).chars().map(|c| if "<>:\"/\\|?*".contains(c) { '_' } else { c }).take(120).collect();
    name = name.trim_end_matches(['.', ' ']).to_string();
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        name.insert(0, '_');
    }
    if name.is_empty() { "untitled".into() } else { name }
}

fn endpoint(e: &mut Endpoint, default_port: u16) {
    e.host = host(&e.host);
    e.user = text(&e.user);
    e.key.clean();
    if e.port == 0 {
        e.port = default_port;
    }
}

fn ciphers(list: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    list.retain(|c| crate::ssh::CIPHERS.contains(&c.as_str()) && seen.insert(c.clone()));
}

impl Store {
    pub fn sanitize(&mut self) {
        self.agent_prompt = lines(&self.agent_prompt).chars().take(32_768).collect();
        self.color = color(&self.color);
        for s in &mut self.sessions {
            s.folder = folder(&s.folder);
            s.notes = lines(&s.notes);
            s.color = color(&s.color);
            s.icon = icon(&s.icon);
            s.style.font = text(&s.style.font);
            s.style.font_size = finite(s.style.font_size, 6.0, 48.0, 14.0);
            s.style.term = host(&s.style.term);
            if s.style.term.is_empty() {
                s.style.term = "xterm-256color".into();
            }
            let fallback = match &mut s.kind {
                Kind::Ssh(ssh) => {
                    endpoint(&mut ssh.target, 22);
                    if let Some(j) = &mut ssh.jump {
                        endpoint(j, 22);
                    }
                    ssh.command = text(&ssh.command);
                    ciphers(&mut ssh.ciphers);
                    let mut seen = std::collections::HashSet::new();
                    ssh.ports.retain_mut(|p| {
                        let Some((host, port)) = crate::ports::parse_to(&p.to) else { return false };
                        p.to = crate::ports::written(&host, port);
                        p.local = p.local.filter(|l| *l > 0);
                        seen.len() < 100 && seen.insert(p.to.clone())
                    });
                    ssh.keepalive = ssh.keepalive.map(|k| k.min(3600));
                    ssh.target.host.clone()
                }
                Kind::Shell { program, dir } => {
                    program.clean();
                    dir.clean();
                    "shell".into()
                }
                Kind::Serial { port, baud } => {
                    *port = host(port);
                    if !(50..=4_000_000).contains(baud) {
                        *baud = 115_200;
                    }
                    port.clone()
                }
                Kind::Rdp { host: h, port, user, quality, .. } => {
                    *h = host(h);
                    *user = text(user);
                    if *port == 0 {
                        *port = 3389;
                    }
                    *quality = quality.map(|q| q.min(2));
                    h.clone()
                }
                Kind::Telnet { host: h, port } => {
                    *h = host(h);
                    if *port == 0 {
                        *port = 23;
                    }
                    h.clone()
                }
                Kind::Winrm { host: h, port, user, https, .. } => {
                    *h = host(h);
                    *user = text(user);
                    if *port == 0 {
                        *port = if *https { 5986 } else { 5985 };
                    }
                    h.clone()
                }
                Kind::Agent { tool, args, dir, mode, effort, ultracode, model, mcp_off, skills_off, mcp_known, skills_known, env, resume, handoff, .. } => {
                    resume.clear(); // a saved session always starts a new conversation
                    handoff.clear();
                    if !crate::config::AGENTS.contains(&tool.as_str()) {
                        *tool = "custom".into();
                        mode.clear();
                        effort.clear();
                        model.clear();
                    }
                    *ultracode &= tool == "claude";
                    if !crate::config::AGENT_MODES.contains(&mode.as_str()) {
                        mode.clear();
                    }
                    if !crate::config::AGENT_EFFORTS.contains(&effort.as_str()) {
                        effort.clear();
                    }
                    (*args, *model) = (text(args), text(model));
                    dir.clean();
                    *env = lines(env).chars().take(4096).collect();
                    for off in [Some(mcp_off), Some(skills_off), mcp_known.as_mut(), skills_known.as_mut()].into_iter().flatten() {
                        let mut seen = std::collections::HashSet::new();
                        *off = off.iter().map(|n| text(n).chars().take(128).collect::<String>()).filter(|n| !n.is_empty() && seen.insert(n.clone())).take(1000).collect();
                    }
                    tool.clone()
                }
                Kind::Vnc { host: h, port, user, .. } => {
                    *h = host(h);
                    *user = text(user);
                    if *port == 0 {
                        *port = 5900;
                    }
                    h.clone()
                }
                Kind::Kvm { vendor, host: h, port, .. } => {
                    if !crate::config::KVM_VENDORS.contains(&vendor.as_str()) {
                        *vendor = crate::config::KVM_VENDORS[0].into();
                    }
                    *h = host(h);
                    if *port == 0 {
                        *port = 443;
                    }
                    h.clone()
                }
                Kind::Containers { engine, on, context, namespace, program, shell, pin, .. } => {
                    // Ids are letters and digits; whatever else is in there is no session's.
                    on.retain(|c| c.is_ascii_alphanumeric());
                    on.truncate(64);
                    *context = text(context).chars().take(253).collect();
                    // Kubernetes alone has namespaces.
                    *namespace = if *engine == crate::config::Engine::Kubernetes { host(namespace).chars().take(253).collect() } else { String::new() };
                    program.clean();
                    *shell = text(shell).chars().take(256).collect();
                    if let Some(p) = pin {
                        (p.name, p.container) = (text(&p.name).chars().take(512).collect(), text(&p.container).chars().take(253).collect());
                    }
                    *pin = pin.take().filter(|p| !p.name.is_empty());
                    match pin {
                        Some(p) => p.name.clone(),
                        None => match engine {
                            crate::config::Engine::Docker => "Docker",
                            crate::config::Engine::Podman => "Podman",
                            crate::config::Engine::Kubernetes => "Kubernetes",
                        }
                        .into(),
                    }
                }
                Kind::Files { how, target, jump, endpoint: server, region, bucket, path_style, tls, start, local } => {
                    use crate::config::{FilesHow, FtpTls};
                    // Only what the way needs is kept: a field of another way would come back as a surprise.
                    let default_port = match (*how, *tls) {
                        (FilesHow::Sftp, _) => 22,
                        (FilesHow::S3, _) => 443,
                        (FilesHow::Ftp, FtpTls::Implicit) => 990,
                        (FilesHow::Ftp, _) => 21,
                    };
                    endpoint(target, default_port);
                    match how {
                        FilesHow::Sftp => {
                            if let Some(j) = jump {
                                endpoint(j, 22);
                            }
                        }
                        _ => *jump = None,
                    }
                    if *how == FilesHow::S3 {
                        *server = host(server);
                        target.host.clear();
                        *region = host(region).to_lowercase();
                        *bucket = host(bucket);
                        target.key = Default::default();
                    } else {
                        for field in [&mut *server, &mut *region, &mut *bucket] {
                            field.clear();
                        }
                        *path_style = false;
                    }
                    if *how != FilesHow::Ftp {
                        *tls = FtpTls::Explicit;
                    }
                    *start = text(start).chars().take(1024).collect();
                    local.clean();
                    match how {
                        FilesHow::S3 if !bucket.is_empty() => bucket.clone(),
                        FilesHow::S3 => "S3".into(),
                        _ => target.host.clone(),
                    }
                }
                Kind::File { path, session } => {
                    *path = text(path).chars().take(1024).collect();
                    if !(session.len() == 32 && session.chars().all(|c| c.is_ascii_hexdigit())) {
                        session.clear();
                    }
                    // Named after the file, as a tab in an editor is.
                    std::path::Path::new(path.as_str()).file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string()
                }
                Kind::Browser { url, .. } => {
                    *url = host(url);
                    if !url.is_empty() && !url.contains("://") {
                        url.insert_str(0, "https://");
                    }
                    url.clone()
                }
            };
            // An RDP session's "no shared folders" from before `files`: the same thing, said there.
            if let Kind::Rdp { no_shares, .. } = &mut s.kind
                && std::mem::take(no_shares)
            {
                s.files = "off".into();
            }
            if !matches!(s.files.as_str(), "sftp" | "smb" | "off") {
                s.files.clear();
            }
            if !matches!(s.log.as_str(), "on" | "off") {
                s.log.clear();
            }
            s.log_path = text(&s.log_path).chars().take(400).collect();
            s.name = text(&s.name).chars().take(200).collect();
            if s.name.is_empty() {
                s.name = if fallback.is_empty() { "session".into() } else { fallback };
            }
        }
        for t in &mut self.tunnels {
            t.name = text(&t.name);
            if t.name.is_empty() {
                t.name = "tunnel".into();
            }
            endpoint(&mut t.ssh, 22);
            t.bind = host(&t.bind);
            if t.bind.is_empty() {
                t.bind = "127.0.0.1".into();
            }
            t.dest_host = host(&t.dest_host);
        }
        for f in &mut self.folders {
            f.path = folder(&f.path);
            let mut seen = std::collections::HashSet::new();
            f.tags = f.tags.iter().map(|t| text(t)).filter(|t| !t.is_empty() && seen.insert(t.clone())).collect();
            f.color = color(&f.color);
            f.icon = icon(&f.icon);
        }
        self.folders.retain(|f| !f.path.is_empty());
        for s in &mut self.snippets {
            s.name = text(&s.name);
            s.text = lines(&s.text);
            if s.name.is_empty() {
                s.name = s.text.lines().next().unwrap_or("").chars().take(40).collect();
            }
        }
        self.snippets.retain(|s| !s.text.is_empty());
        for c in &mut self.credentials {
            c.name = text(&c.name);
            c.user = text(&c.user);
            c.key.clean();
            // Spaces can be part of a password: only control characters go.
            c.password.retain(|ch| !ch.is_control());
            c.id.retain(|ch| ch.is_ascii_alphanumeric());
            if let Some(g) = &mut c.gateway {
                (g.host, g.user) = (host(&g.host), text(&g.user));
                g.key.clean();
                g.password.retain(|ch| !ch.is_control());
                if g.port == 0 {
                    g.port = 22;
                }
            }
            // No host, no gateway.
            c.gateway = c.gateway.take().filter(|g| !g.host.is_empty());
        }
        let mut seen = std::collections::HashSet::new();
        self.credentials.retain(|c| !c.name.is_empty() && !c.id.is_empty() && seen.insert(c.id.clone()));
        // A session pointing at a login that's gone uses its own again.
        let ids: std::collections::HashSet<String> = self.credentials.iter().map(|c| c.id.clone()).collect();
        let keep = |id: &mut String| {
            if !ids.contains(id) {
                id.clear();
            }
        };
        for s in &mut self.sessions {
            match &mut s.kind {
                Kind::Ssh(ssh) => {
                    keep(&mut ssh.target.credential);
                    if let Some(j) = &mut ssh.jump {
                        keep(&mut j.credential);
                    }
                }
                Kind::Files { target, jump, .. } => {
                    keep(&mut target.credential);
                    if let Some(j) = jump {
                        keep(&mut j.credential);
                    }
                }
                Kind::Rdp { credential, .. }
                | Kind::Vnc { credential, .. }
                | Kind::Browser { credential, .. }
                | Kind::Kvm { credential, .. }
                | Kind::Winrm { credential, .. } => keep(credential),
                _ => {}
            }
        }
        for t in &mut self.tunnels {
            keep(&mut t.ssh.credential);
        }
        // Layouts: their panes' sessions are cleaned like saved ones (logins that are gone too).
        let mut seen = std::collections::HashSet::new();
        for l in &mut self.layouts {
            l.name = text(&l.name).chars().take(60).collect();
            if !LAYOUTS.contains(&l.arrangement.as_str()) {
                l.arrangement = "tiles".into();
            }
            l.panes.truncate(64);
            let mut panes = Store { sessions: std::mem::take(&mut l.panes), credentials: self.credentials.clone(), ..Default::default() };
            panes.sanitize();
            l.panes = panes.sessions;
            // Pane places and tab names go with the sessions, one each; out of step (an older
            // layout, or a session this version can't read), the panes fill one after another.
            if l.at.len() != l.panes.len() {
                l.at.clear();
            }
            l.at.iter_mut().filter(|a| **a > 63).for_each(|a| *a = crate::config::Layout::OFF_SCREEN);
            let each = |v: &[String]| v.iter().take(l.panes.len()).map(|s| text(s).chars().take(60).collect()).collect::<Vec<String>>();
            (l.labels, l.colors, l.grouped) = (each(&l.labels), each(&l.colors), each(&l.grouped));
            l.zoom.truncate(l.panes.len());
            l.zoom.iter_mut().for_each(|z| *z = (*z).clamp(-24, 24));
            l.groups.truncate(64);
            for g in &mut l.groups {
                (g.id, g.name, g.color) = (text(&g.id), text(&g.name).chars().take(40).collect(), text(&g.color));
            }
            let fractions = |v: &[f64]| !v.is_empty() && v.len() <= 16 && v.iter().all(|x| x.is_finite() && *x > 0.0 && *x <= 1.0);
            if l.sizes.as_ref().is_some_and(|s| !fractions(&s.rows) || s.cols.len() != s.rows.len() || !s.cols.iter().all(|c| fractions(c))) {
                l.sizes = None;
            }
            if l.arrangement != "dynamic" || l.split.as_ref().is_some_and(|s| !s.is_sound()) {
                l.split = None;
            }
        }
        self.layouts.retain(|l| !l.name.is_empty() && !l.panes.is_empty() && seen.insert(l.name.clone()));
        self.profiles(&mut Default::default());
        self.ids(&mut Default::default(), None);
    }

    /// Gives every website session a browser profile of its own (web.rs): one without, or with one
    /// a session before it has (a copy), gets a new one. `seen`: the profiles taken already (other
    /// workspaces'). True if one changed.
    pub fn profiles(&mut self, seen: &mut std::collections::HashSet<String>) -> bool {
        let mut changed = false;
        for s in &mut self.sessions {
            if let Kind::Browser { profile, .. } = &mut s.kind {
                profile.retain(|c| c.is_ascii_alphanumeric());
                if profile.is_empty() || !seen.insert(profile.clone()) {
                    *profile = crate::vault::hex(&crate::vault::random::<16>());
                    seen.insert(profile.clone());
                    changed = true;
                }
            }
        }
        changed
    }
}

/// Pane arrangements a saved layout can have (ui/App.svelte `Layout`).
const LAYOUTS: [&str; 6] = ["single", "columns", "rows", "grid", "tiles", "dynamic"];

/// The app icon's largest `data:` URL: a 256px PNG is far smaller.
const APP_ICON_MAX: usize = 512 * 1024;

impl Settings {
    pub fn sanitize(&mut self) {
        let d = Settings::default();
        self.ui_scale = finite(self.ui_scale, 0.8, 1.6, d.ui_scale);
        if ![2, 4, 8].contains(&self.editor_tab) {
            self.editor_tab = d.editor_tab;
        }
        // Below 80% the desktop shows through enough to break up the window's own text: over a white
        // desktop the sidebar's text falls under 3:1 (2.7:1 at 70%, 1:1 at 30%).
        self.opacity = finite(self.opacity, 0.8, 1.0, d.opacity);
        self.scheme = text(&self.scheme);
        self.font = text(&self.font);
        self.font_size = finite(self.font_size, 6.0, 48.0, d.font_size);
        self.line_height = finite(self.line_height, 0.8, 2.0, d.line_height);
        self.scrollback = self.scrollback.clamp(100, 200_000);
        self.server_stats_secs = self.server_stats_secs.clamp(1, 60);
        self.pane_padding = self.pane_padding.min(48);
        self.corner_radius = self.corner_radius.min(21);
        self.panel_spacing = self.panel_spacing.min(21);
        self.border_color = color(&self.border_color);
        self.border_opacity = finite(self.border_opacity, 0.0, 1.0, d.border_opacity);
        self.highlights.retain(|h| h.color.len() == 7 && h.color.starts_with('#') && h.color[1..].chars().all(|c| c.is_ascii_hexdigit()));
        for h in &mut self.highlights {
            h.pattern = text(&h.pattern).chars().take(300).collect();
        }
        self.highlights.truncate(50);
        self.log_leave_out = self.log_leave_out.iter().map(|p| text(p).trim().chars().take(300).collect::<String>()).filter(|p| !p.is_empty()).take(50).collect();
        // A workspace's own background is there only while it shows something.
        self.workspace_backgrounds.retain(|id, b| !b.kind.is_empty() && id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()));
        for b in std::iter::once(&mut self.background).chain(self.workspace_backgrounds.values_mut()) {
            if !["", "image", "shader"].contains(&b.kind.as_str()) {
                b.kind.clear();
            }
            b.name = text(&b.name).chars().take(200).collect();
            b.show = finite(b.show, 0.05, 0.95, 0.25);
            if !crate::settings::FITS.contains(&b.fit.as_str()) {
                b.fit = crate::settings::FITS[0].into();
            }
            let hex = b.tint.len() == 7 && b.tint.starts_with('#') && b.tint[1..].bytes().all(|c| c.is_ascii_hexdigit());
            if b.tint != "accent" && !hex {
                b.tint.clear();
            }
        }
        let sound = &mut self.background_sound;
        for much in [&mut sound.rush, &mut sound.zoom, &mut sound.glow, &mut sound.speed] {
            *much = finite(*much, 0.0, 2.0, 1.0);
        }
        sound.sense = finite(sound.sense, 0.25, 4.0, 1.0);
        for shell in [&mut self.shell, &mut self.start_shell] {
            shell.clean();
            shell.to_its_system();
        }
        self.logo_link = text(&self.logo_link);
        self.ssh_user = text(&self.ssh_user);
        self.ssh_key = text(&self.ssh_key);
        self.ssh_keys_dir = text(&self.ssh_keys_dir);
        self.log_path = text(&self.log_path).chars().take(400).collect();
        ciphers(&mut self.ssh_ciphers);
        if self.ssh_ciphers.is_empty() {
            self.ssh_ciphers = d.ssh_ciphers;
        }
        self.ssh_keepalive = self.ssh_keepalive.min(3600);
        self.rdp_quality = self.rdp_quality.min(2);
        self.rdp_threads = self.rdp_threads.min(256);
        if !crate::settings::COOP_IDLE.contains(&self.coop_idle) {
            self.coop_idle = d.coop_idle;
        }
        self.rdp_clipboard = self.rdp_clipboard.min(3);
        self.rdp_sound = self.rdp_sound.min(2);
        if self.automation_port < 1024 {
            self.automation_port = d.automation_port;
        }
        self.automation_token.retain(|c| c.is_ascii_hexdigit());
        // "Default" means this setting, so here it says nothing: the strictest, as any value that
        // isn't a rule (config.rs `AgentRule`).
        if self.agent_rule == crate::config::AgentRule::Default {
            self.agent_rule = crate::config::AgentRule::Read;
        }
        self.sync_token = host(&self.sync_token);
        self.sync_email = host(&self.sync_email);
        self.sidebar_width = self.sidebar_width.clamp(180, 640);
        self.sidebar_font_size = self.sidebar_font_size.clamp(10, 20);
        if !matches!(self.sidebar_layout.as_str(), "sections" | "detailed") {
            self.sidebar_layout = "calm".into();
        }
        self.close_grace = self.close_grace.min(120);
        // Both are kept by workspace id (32 hex digits).
        let id = |k: &String| !k.is_empty() && k.len() <= 64 && k.bytes().all(|b| b.is_ascii_hexdigit());
        self.sidebar_sort.retain(|k, v| id(k) && matches!(v.as_str(), "name" | "date"));
        self.open_in.retain(|k, _| id(k));
        for open in self.open_in.values_mut() {
            let mut seen = std::collections::HashSet::new();
            open.retain_mut(|f| {
                *f = folder(f);
                !f.is_empty() && seen.insert(f.clone())
            });
            open.truncate(1000);
        }
        self.open_in.retain(|_, open| !open.is_empty());
        self.quiet_hints.retain(|h| !h.is_empty() && h.len() < 64 && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        self.quiet_hints.truncate(100);
        self.language.retain(|c| c.is_ascii_alphanumeric() || c == '-');
        self.language.truncate(16);
        self.custom_css.retain(|c| c.is_ascii_hexdigit());
        self.custom_css.truncate(64);
        self.pane_step = self.pane_step.clamp(1, 500);
        // Broadcast was once multi-exec: a chord set for "toggle-multi" stays with it.
        self.shortcuts = std::mem::take(&mut self.shortcuts)
            .into_iter()
            .map(|(k, v)| (if k == "toggle-multi" { "toggle-broadcast".into() } else { text(&k) }, text(&v)))
            .collect();
        if !crate::settings::OUTLINES.contains(&self.broadcast_outline.as_str()) {
            self.broadcast_outline = d.broadcast_outline;
        }
        self.broadcast_outline_color = color(&self.broadcast_outline_color);
        self.broadcast_outline_opacity = finite(self.broadcast_outline_opacity, 0.3, 1.0, d.broadcast_outline_opacity);
        if !crate::settings::FALLBACKS.contains(&self.layout_fallback.as_str()) {
            self.layout_fallback = d.layout_fallback;
        }
        if !crate::settings::OUTLINES.contains(&self.broadcast_focus.as_str()) {
            self.broadcast_focus = d.broadcast_focus;
        }
        self.broadcast_focus_color = color(&self.broadcast_focus_color);
        self.broadcast_focus_opacity = finite(self.broadcast_focus_opacity, 0.1, 1.0, d.broadcast_focus_opacity);
        if !crate::settings::OUTLINES.contains(&self.focus_outline.as_str()) {
            self.focus_outline = d.focus_outline;
        }
        self.focus_color = color(&self.focus_color);
        self.focus_opacity = finite(self.focus_opacity, 0.1, 1.0, d.focus_opacity);
        self.accent = color(&self.accent);
        // Imported schemes: named, one per name, none hiding a built-in one; colours are 24-bit.
        let mut names: Vec<String> = crate::settings::SCHEMES.iter().map(|s| s.name.to_string()).collect();
        names.push("Auto".into());
        names.extend(crate::settings::PAIRS.iter().map(|p| format!("{} Auto", p.0)));
        self.custom_schemes.retain_mut(|sc| {
            sc.name = text(&sc.name).chars().take(60).collect::<String>().into();
            for c in [&mut sc.bg, &mut sc.fg, &mut sc.cursor, &mut sc.selection].into_iter().chain(&mut sc.ansi) {
                *c &= 0xff_ffff;
            }
            let fresh = !sc.name.is_empty() && !names.contains(&sc.name.to_string());
            names.push(sc.name.to_string());
            fresh
        });
        self.custom_schemes.truncate(200);
        // Saved icons: images (ones fetch_icon or a file gave), each once, named.
        let mut seen = std::collections::HashSet::new();
        self.custom_icons.retain_mut(|i| {
            i.name = text(&i.name).chars().take(60).collect();
            i.data.starts_with("data:image/") && i.data.len() <= 1024 * 1024 && seen.insert(i.data.clone())
        });
        self.custom_icons.truncate(100);
        // The getting-started list's done steps: short ids, each once.
        let mut seen = std::collections::HashSet::new();
        self.guide_done.retain(|id| id.len() <= 32 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && seen.insert(id.clone()));
        self.guide_done.truncate(16);
        // The sessions opened last: ids as `Store::ids` gives them, each once.
        let mut seen = std::collections::HashSet::new();
        self.recent.retain(|id| id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()) && seen.insert(id.clone()));
        self.recent.truncate(20);
        // The app icon is a PNG the UI drew at 256px, base64 and nothing else (the UI writes it
        // into the logo's markup): anything else, or far bigger, is dropped.
        let png = self.app_icon.strip_prefix("data:image/png;base64,");
        if !png.is_some_and(|b| b.bytes().all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c))) || self.app_icon.len() > APP_ICON_MAX {
            self.app_icon.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Session, Snippet, Ssh, Tunnel, TunnelKind};

    /// A workspace's own background is kept by the workspace's id, which names its file: nothing
    /// else gets one, and one that shows nothing is dropped.
    #[test]
    fn workspace_backgrounds_by_id() {
        let id = "0123456789abcdef0123456789abcdef";
        let mut s = Settings::default();
        assert_eq!(s.background_of("").unwrap().1, "background");
        assert!(s.background_of("../known").is_none() && s.background_of("Work").is_none());
        let (b, file) = s.background_of(id).unwrap();
        assert_eq!(file, format!("background-{id}"));
        b.kind = "image".into();
        s.background_of(&id.replace('0', "f")).unwrap(); // looked at, never set
        s.sanitize();
        assert_eq!(s.workspace_backgrounds.keys().collect::<Vec<_>>(), [id]);
    }

    /// A Containers session is trimmed; a namespace is Kubernetes's alone, a pin needs a name, and
    /// `on` is an id or nothing.
    #[test]
    fn containers_sessions_are_cleaned() {
        use crate::config::{Engine, Kind, Pin, PinOpen, Portable};
        let place = |engine, pin: Option<Pin>| Kind::Containers {
            engine,
            on: " ab12\n/../ ".into(),
            context: " prod\n ".into(),
            namespace: " web ".into(),
            program: Portable::One(" sudo docker ".into()),
            shell: " zsh\n".into(),
            pin,
            via: None,
        };
        let pin = |name: &str| Some(Pin { name: name.into(), container: " app ".into(), open: PinOpen::Logs });
        let mut store = Store {
            sessions: vec![
                Session::new("", "", place(Engine::Docker, None)),
                Session::new("", "", place(Engine::Podman, pin(" "))),
                Session::new("", "", place(Engine::Kubernetes, pin(" deployment/web "))),
                Session::new("", "", place(Engine::Kubernetes, None)),
            ],
            ..Default::default()
        };
        store.sanitize();
        let at = |i: usize| match &store.sessions[i].kind {
            Kind::Containers { on, context, namespace, program, shell, pin, .. } => (on.clone(), context.clone(), namespace.clone(), program.here().to_string(), shell.clone(), pin.clone()),
            _ => panic!("kind changed"),
        };
        let (on, context, ns, program, shell, p) = at(0);
        assert_eq!((on.as_str(), context.as_str(), ns.as_str(), program.as_str(), shell.as_str()), ("ab12", "prod", "", "sudo docker", "zsh"));
        assert!(p.is_none());
        assert!(at(1).5.is_none(), "a pin without a name is dropped");
        assert_eq!(at(1).2, "", "Podman has no namespace");
        let p = at(2).5.unwrap();
        assert_eq!((p.name.as_str(), p.container.as_str(), p.open), ("deployment/web", "app", PinOpen::Logs), "a valid pin is kept");
        assert_eq!(at(2).2, "web", "Kubernetes keeps its namespace");
        assert_eq!(at(3).2, "web");
        let names: Vec<_> = store.sessions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Docker", "Podman", "deployment/web", "Kubernetes"]);
    }

    /// A Files session keeps what its way needs, trimmed and in range; the rest is dropped.
    #[test]
    fn files_sessions_are_cleaned() {
        use crate::config::{Endpoint, FilesHow, FtpTls, Kind};
        let files = |how, host: &str, port, tls| Kind::Files {
            how,
            target: Endpoint { host: host.into(), port, user: " me\n".into(), ..Default::default() },
            jump: Some(Endpoint { host: " jump ".into(), port: 0, ..Default::default() }),
            endpoint: " https://s3.example ".into(),
            region: " EU-West-1 ".into(),
            bucket: " my bucket ".into(),
            path_style: true,
            tls,
            start: " /srv ".into(),
            local: " C:/Work ".into(),
        };
        let mut store = Store {
            sessions: vec![
                Session::new("", "", files(FilesHow::Sftp, " db 1 ", 0, FtpTls::None)),
                Session::new("", "", files(FilesHow::Ftp, "ftp.example", 0, FtpTls::Implicit)),
                Session::new("", "", files(FilesHow::Ftp, "ftp.example", 0, FtpTls::None)),
                Session::new("", "", files(FilesHow::S3, "stale.example", 0, FtpTls::Implicit)),
            ],
            ..Default::default()
        };
        store.sanitize();
        let at = |i: usize| match &store.sessions[i].kind {
            Kind::Files { how, target, jump, endpoint, region, bucket, path_style, tls, start, local } => (*how, target.clone(), jump.clone(), endpoint.clone(), region.clone(), bucket.clone(), *path_style, *tls, start.clone(), local.here().to_string()),
            _ => panic!("kind changed"),
        };
        let (_, t, j, e, r, b, p, tls, start, local) = at(0);
        assert_eq!((t.host.as_str(), t.port, t.user.as_str()), ("db1", 22, "me"));
        assert_eq!(j.map(|j| (j.host, j.port)), Some(("jump".into(), 22)), "SFTP keeps its jump host");
        assert_eq!((e.as_str(), r.as_str(), b.as_str(), p, tls), ("", "", "", false, FtpTls::Explicit), "S3 and FTP fields reset for SFTP");
        assert_eq!((start.as_str(), local.as_str()), ("/srv", "C:/Work"));
        assert_eq!(store.sessions[0].name, "db1");
        assert_eq!((at(1).1.port, at(1).7), (990, FtpTls::Implicit), "implicit FTP is on 990");
        assert_eq!((at(2).1.port, at(2).7, at(2).2.is_none()), (21, FtpTls::None, true), "FTP has no jump host");
        let (_, t, _, e, r, b, p, tls, ..) = at(3);
        assert_eq!(t.host, "", "S3 has no host of its own");
        assert_eq!((t.port, e.as_str(), r.as_str(), b.as_str(), p, tls), (443, "https://s3.example", "eu-west-1", "mybucket", true, FtpTls::Explicit));
        assert_eq!(store.sessions[3].name, "mybucket");
        // A shared login that is gone is dropped from the session and from its jump host; one that is there stays.
        let login = |id: &str| crate::config::Credential { id: id.into(), name: id.into(), ..Default::default() };
        let with = |names: [&str; 2]| {
            let mut k = files(FilesHow::Sftp, "h", 22, FtpTls::Explicit);
            if let Kind::Files { target, jump, .. } = &mut k {
                target.credential = names[0].into();
                jump.as_mut().unwrap().credential = names[1].into();
            }
            let mut s = Store { sessions: vec![Session::new("x", "", k)], credentials: vec![login("kept")], ..Default::default() };
            s.sanitize();
            let Kind::Files { target, jump, .. } = &s.sessions[0].kind else { panic!() };
            (target.credential.clone(), jump.as_ref().unwrap().credential.clone())
        };
        assert_eq!(with(["gone", "gone"]), (String::new(), String::new()));
        assert_eq!(with(["kept", "gone"]), ("kept".to_string(), String::new()));
        // A port out of range never gets this far (u16), and one in range is kept.
        let mut s = Store { sessions: vec![Session::new("x", "", files(FilesHow::Ftp, "h", 65535, FtpTls::Explicit))], ..Default::default() };
        s.sanitize();
        assert!(matches!(&s.sessions[0].kind, Kind::Files { target, .. } if target.port == 65535));
    }

    /// A dynamic layout keeps how it is split, through the file it's saved in; one that can't be is dropped.
    #[test]
    fn layouts_keep_their_split() {
        use crate::config::{Kind, Layout, Split};
        let s = || Session::new("s", "", Kind::Telnet { host: "h".into(), port: 23 });
        let inner = Split { down: false, at: 0.25, ..Default::default() };
        let split = Split { down: true, at: 0.5, a: None, b: Some(Box::new(inner)) };
        let l = Layout { name: "x".into(), arrangement: "dynamic".into(), panes: vec![s(), s(), s()], at: vec![0, 1, 2], split: Some(split.clone()), ..Default::default() };
        let through = |l: Layout| {
            let text = toml::to_string(&Store { layouts: vec![l], ..Default::default() }).unwrap();
            let mut back: Store = toml::from_str(&text).unwrap();
            back.sanitize();
            back.layouts.remove(0)
        };
        assert_eq!(through(l.clone()).split, Some(split.clone()));
        assert_eq!(through(Layout { split: Some(Split { at: 1.5, ..split.clone() }), ..l.clone() }).split, None);
        assert_eq!(through(Layout { arrangement: "grid".into(), ..l }).split, None);
        let deep = (0..70).fold(split, |s, _| Split { down: true, at: 0.5, a: Some(Box::new(s)), b: None });
        assert!(!deep.is_sound(), "more parts than panes");
    }

    /// A layout keeps its tab groups, the tabs of theirs that were in no pane, and the tabs' looks.
    #[test]
    fn layouts_keep_tab_groups() {
        use crate::config::{Kind, Layout, TabGroup};
        let s = |name: &str| Session::new(name, "", Kind::Telnet { host: name.into(), port: 23 });
        let g = TabGroup { id: "g".into(), name: "Group1".into(), color: "#FFC20E".into(), icon: "folder".into(), shut: true };
        let l = Layout {
            name: "web".into(),
            arrangement: "single".into(),
            panes: vec![s("a"), s("b")],
            at: vec![0, Layout::OFF_SCREEN],
            labels: vec!["front".into(), String::new()],
            colors: vec![String::new(), "#5c8df0".into()],
            zoom: vec![0, 2],
            groups: vec![g.clone()],
            grouped: vec!["g".into(), "g".into()],
            ..Default::default()
        };
        let text = toml::to_string(&Store { layouts: vec![l], ..Default::default() }).unwrap();
        let mut back: Store = toml::from_str(&text).unwrap();
        back.sanitize();
        let l = &back.layouts[0];
        assert_eq!((&l.at[..], &l.groups[..], &l.grouped[..]), (&[0, Layout::OFF_SCREEN][..], &[g][..], &["g".to_string(), "g".into()][..]));
        assert_eq!((l.colors[1].as_str(), l.zoom[1], l.labels[0].as_str()), ("#5c8df0", 2, "front"));
        let old: Store = toml::from_str("[[layout]]\nname = \"x\"\n").unwrap();
        assert!(old.layouts[0].groups.is_empty(), "a layout from before groups");
    }

    #[test]
    fn cleans_names_paths_and_numbers() {
        assert_eq!(text("  db\u{7}1\n "), "db1");
        assert_eq!(folder(" Prod / /DB//"), "Prod/DB");
        assert_eq!((color("#ABCDEF"), color("red"), color("#12345")), ("#abcdef".into(), String::new(), String::new()));
        assert_eq!(file_name("a/b:c*?.log. "), "a_b_c__.log");
        assert_eq!(file_name("CON.txt"), "_CON.txt");
        assert_eq!(file_name("com1"), "_com1");
        assert_eq!(file_name("  "), "untitled");

        let mut ssh = Ssh::default();
        ssh.target.host = " 192.0.2.15 ".into();
        ssh.target.port = 0;
        ssh.ciphers = vec!["aes256-gcm@openssh.com".into(), "rot13".into(), "aes256-gcm@openssh.com".into()];
        ssh.ports = ["localhost:80", "80", "nonsense", "db:5432"].map(|to| crate::config::Port { to: to.into(), local: Some(0) }).into();
        ssh.keepalive = Some(99_999);
        let mut store = Store {
            sessions: vec![
                Session::new("\u{1b}[31m", "a//b ", Kind::Ssh(ssh)),
                Session::new("web", "", Kind::Browser { url: "example.com".into(), credential: String::new(), profile: String::new() }),
            ],
            tunnels: vec![Tunnel {
                name: " ".into(),
                kind: TunnelKind::Local,
                ssh: Endpoint::default(),
                bind: "".into(),
                listen_port: 8080,
                dest_host: " x ".into(),
                dest_port: 80,
                autostart: false,
            }],
            snippets: vec![
                Snippet { name: " df ".into(), text: "df -h\u{7}\n".into(), run: true },
                Snippet { name: "".into(), text: " ".into(), run: true },
                Snippet { name: "".into(), text: "uptime\nw".into(), run: false },
            ],
            ..Default::default()
        };
        store.sanitize();
        assert_eq!(
            store.snippets,
            [
                Snippet { name: "df".into(), text: "df -h".into(), run: true },
                Snippet { name: "uptime".into(), text: "uptime\nw".into(), run: false }
            ]
        );
        let s = &store.sessions[0];
        assert_eq!((s.name.as_str(), s.folder.as_str()), ("[31m", "a/b"));
        let Kind::Ssh(ssh) = &s.kind else { panic!() };
        assert_eq!((ssh.target.host.as_str(), ssh.target.port, ssh.keepalive), ("192.0.2.15", 22, Some(3600)));
        assert_eq!(ssh.ciphers, ["aes256-gcm@openssh.com"]);
        assert_eq!(ssh.ports, ["80", "db:5432"].map(|to| crate::config::Port { to: to.into(), local: None }));
        assert!(matches!(&store.sessions[1].kind, Kind::Browser { url, .. } if url == "https://example.com"));
        let t = &store.tunnels[0];
        assert_eq!((t.name.as_str(), t.bind.as_str(), t.dest_host.as_str()), ("tunnel", "127.0.0.1", "x"));

        let mut st = Settings { font_size: f32::NAN, scrollback: 5, automation_port: 80, ..Default::default() };
        st.ssh_ciphers.clear();
        st.sanitize();
        assert_eq!((st.font_size, st.scrollback, st.automation_port), (14.0, 100, 8721));
        assert!(!st.ssh_ciphers.is_empty());
    }

    /// The app icon reaches the logo's markup, so only a plain base64 PNG is kept.
    #[test]
    fn app_icon_is_a_plain_png_or_nothing() {
        let kept = "data:image/png;base64,iVBORw0KGgo+/=";
        let mut st = Settings { app_icon: kept.into(), ..Settings::default() };
        st.sanitize();
        assert_eq!(st.app_icon, kept);
        for bad in ["data:image/svg+xml;base64,PHN2Zz4=", "data:image/png;base64,AA\"/><script>", "https://example.com/i.png"] {
            let mut st = Settings { app_icon: bad.into(), ..Settings::default() };
            st.sanitize();
            assert_eq!(st.app_icon, "", "{bad}");
        }
    }

    /// A new install shows the getting-started list; settings saved before it existed don't.
    #[test]
    fn the_guide_is_for_new_installs() {
        assert!(Settings::default().guide);
        let old: Settings = toml::from_str("sidebar_collapsed = false").unwrap();
        assert!(!old.guide, "an older settings file");
        let mut st = Settings { guide_done: vec!["shell".into(), "shell".into(), "<b>".into()], ..Settings::default() };
        st.sanitize();
        assert_eq!(st.guide_done, ["shell"]);
        let id = "0123456789abcdef".repeat(2);
        let mut st = Settings { recent: vec![id.clone(), id.clone(), "not-an-id".into()], ..Settings::default() };
        st.sanitize();
        assert_eq!(st.recent, [id]);
    }

    /// A background's colour is nothing, the accent, or a `#rrggbb`: it ends up in a canvas's fill.
    #[test]
    fn a_backgrounds_tint_is_a_colour() {
        let mut s = Settings::default();
        for (given, kept) in [("accent", "accent"), ("#12abEF", "#12abEF"), ("red", ""), ("#12345", ""), ("#12345g", ""), ("url(x)", "")] {
            s.background.tint = given.into();
            s.sanitize();
            assert_eq!(s.background.tint, kept);
        }
    }

    #[test]
    fn the_sounds_effects_stay_in_bounds() {
        let mut s = Settings::default();
        let sound = &mut s.background_sound;
        (sound.rush, sound.zoom, sound.glow, sound.speed, sound.sense) = (9.0, -1.0, f32::NAN, 0.5, 99.0);
        s.sanitize();
        let sound = &s.background_sound;
        assert_eq!((sound.rush, sound.zoom, sound.glow, sound.speed, sound.sense), (2.0, 0.0, 1.0, 0.5, 4.0));
    }

    /// The broadcast outline's colour and the focused pane's are a picked one, or "" for the accent. Anything else follows
    /// the accent too, because a terminal that gets your keys must never lose its outline.
    #[test]
    fn outline_colour_follows_the_accent_unless_picked() {
        for (saved, kept) in [("#ABCDEF", "#abcdef"), ("", ""), ("red", "")] {
            let mut st = Settings { broadcast_outline_color: saved.into(), focus_color: saved.into(), ..Default::default() };
            st.sanitize();
            assert_eq!((st.broadcast_outline_color.as_str(), st.focus_color.as_str()), (kept, kept));
        }
    }

    /// The panels' lines take a picked colour and a share of it from none to all.
    #[test]
    fn border_colour_and_opacity_stay_in_range() {
        for (color, opacity, kept) in [("#ABCDEF", 0.4, ("#abcdef", 0.4)), ("red", -1.0, ("", 0.0)), ("", 7.0, ("", 1.0)), ("", f32::NAN, ("", 1.0))] {
            let mut st = Settings { border_color: color.into(), border_opacity: opacity, ..Default::default() };
            st.sanitize();
            assert_eq!((st.border_color.as_str(), st.border_opacity), kept);
        }
    }

    /// A pane's lines can fade, never away: broadcast's outline least of all.
    #[test]
    fn outlines_never_fade_away() {
        for (saved, focus, outline) in [(0.0, 0.1, 0.3), (0.5, 0.5, 0.5), (9.0, 1.0, 1.0), (f32::NAN, 1.0, 1.0)] {
            let mut st = Settings { focus_opacity: saved, broadcast_focus_opacity: saved, broadcast_outline_opacity: saved, ..Default::default() };
            st.sanitize();
            assert_eq!((st.focus_opacity, st.broadcast_focus_opacity, st.broadcast_outline_opacity), (focus, focus, outline));
        }
    }

    /// Side by side falls back only to a layout that takes any number of tabs.
    #[test]
    fn layout_fallback_is_one_that_takes_any_number_of_tabs() {
        for (saved, kept) in [("tiles", "tiles"), ("dynamic", "dynamic"), ("grid", "single"), ("", "single")] {
            let mut st = Settings { layout_fallback: saved.into(), ..Default::default() };
            st.sanitize();
            assert_eq!(st.layout_fallback, kept);
        }
    }

    /// The focused pane's ring keeps a style there is, "off" too, and otherwise goes back to its
    /// default: the plain one, the dashed one in broadcast.
    #[test]
    fn focus_ring_keeps_a_known_style() {
        for (saved, kept) in [("off", "off"), ("march", "march"), ("dashed", "dashed"), ("", "dashed"), ("wavy", "dashed")] {
            let mut st = Settings { broadcast_focus: saved.into(), broadcast_focus_color: "red".into(), ..Default::default() };
            st.sanitize();
            assert_eq!((st.broadcast_focus.as_str(), st.broadcast_focus_color.as_str()), (kept, ""));
            let mut st = Settings { focus_outline: saved.into(), ..Default::default() };
            st.sanitize();
            assert_eq!(st.focus_outline, if kept == saved { kept } else { "static" });
        }
    }
}
