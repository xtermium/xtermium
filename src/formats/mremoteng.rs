//! mRemoteNG: `confCons.xml` and its "mRemoteNG XML" exports (same format, ConfVersion 2.6).
//!
//! Format:
//!   <mrng:Connections Name="Connections" Protected="…" ConfVersion="2.6" …>
//!     <Node Name="Lab" Type="Container" …>
//!       <Node Name="db1" Type="Connection" Protocol="SSH2" Hostname="…" Port="22" Username="…" …/>
//! Containers are folders. A connection whose `Inherit<Field>` is "true" takes that field from
//! the container above it. Protocols: SSH1/SSH2, Telnet, RDP, VNC, HTTP/HTTPS, PowerShell
//! (others skipped). Passwords are encrypted with the master password and are not imported;
//! exports leave them empty. A file with full file encryption can't be read.

use super::{Export, Import, endpoint, ssh};
use crate::config::{Kind, Session, Store};
use anyhow::{Result, bail};
use std::collections::BTreeSet;
use std::fmt::Write;

/// `Protected` of a file without a master password: "ThisIsNotProtected" encrypted with
/// mRemoteNG's built-in key (AES-GCM, 1000 PBKDF2 rounds). Not a secret: every unprotected file
/// carries one, and mRemoteNG opens a file with it without asking for a password.
const NOT_PROTECTED: &str = "p9xsfI+btvUaSPYWDGcUYdKTHZQY3ergfRvkABU1xwjlNirabCYfkA1IaixgA7AIMAzIP734Pl/j7/bs9ovUevM5";

/// Every other attribute mRemoteNG 1.76 writes on a node, at its own defaults, inheriting none.
/// Its loader fails on a node that lacks one ("Object reference not set…"), so each node gets
/// them all.
const DEFAULTS: &str = concat!(
    r#" ConnectToConsole="false" UseCredSsp="true" RenderingEngine="IE" ICAEncryptionStrength="EncrBasic" RDPAuthenticationLevel="NoAuth""#,
    r#" RDPMinutesToIdleTimeout="0" RDPAlertIdleTimeout="false" LoadBalanceInfo="" Colors="Colors16Bit" Resolution="FitToWindow""#,
    r#" AutomaticResize="true" DisplayWallpaper="false" DisplayThemes="false" EnableFontSmoothing="false" EnableDesktopComposition="false""#,
    r#" CacheBitmaps="false" RedirectDiskDrives="false" RedirectPorts="false" RedirectPrinters="false" RedirectSmartCards="false""#,
    r#" RedirectSound="DoNotPlay" SoundQuality="Dynamic" RedirectKeys="false" Connected="false" PreExtApp="" PostExtApp="" MacAddress="""#,
    r#" UserField="" ExtApp="" VNCCompression="CompNone" VNCEncoding="EncHextile" VNCAuthMode="AuthVNC" VNCProxyType="ProxyNone""#,
    r#" VNCProxyIP="" VNCProxyPort="0" VNCProxyUsername="" VNCProxyPassword="" VNCColors="ColNormal" VNCSmartSizeMode="SmartSAspect""#,
    r#" RDGatewayUsageMethod="Never" RDGatewayHostname="" RDGatewayUseConnectionCredentials="Yes" RDGatewayUsername="""#,
    r#" RDGatewayPassword="" RDGatewayDomain="""#,
    r#" InheritCacheBitmaps="false" InheritColors="false" InheritDescription="false" InheritDisplayThemes="false""#,
    r#" InheritDisplayWallpaper="false" InheritEnableFontSmoothing="false" InheritEnableDesktopComposition="false" InheritDomain="false""#,
    r#" InheritIcon="false" InheritPanel="false" InheritPassword="false" InheritPort="false" InheritProtocol="false""#,
    r#" InheritPuttySession="false" InheritRedirectDiskDrives="false" InheritRedirectKeys="false" InheritRedirectPorts="false""#,
    r#" InheritRedirectPrinters="false" InheritRedirectSmartCards="false" InheritRedirectSound="false" InheritSoundQuality="false""#,
    r#" InheritResolution="false" InheritAutomaticResize="false" InheritUseConsoleSession="false" InheritUseCredSsp="false""#,
    r#" InheritRenderingEngine="false" InheritUsername="false" InheritICAEncryptionStrength="false" InheritRDPAuthenticationLevel="false""#,
    r#" InheritRDPMinutesToIdleTimeout="false" InheritRDPAlertIdleTimeout="false" InheritLoadBalanceInfo="false" InheritPreExtApp="false""#,
    r#" InheritPostExtApp="false" InheritMacAddress="false" InheritUserField="false" InheritExtApp="false" InheritVNCCompression="false""#,
    r#" InheritVNCEncoding="false" InheritVNCAuthMode="false" InheritVNCProxyType="false" InheritVNCProxyIP="false""#,
    r#" InheritVNCProxyPort="false" InheritVNCProxyUsername="false" InheritVNCProxyPassword="false" InheritVNCColors="false""#,
    r#" InheritVNCSmartSizeMode="false" InheritVNCViewOnly="false" InheritRDGatewayUsageMethod="false" InheritRDGatewayHostname="false""#,
    r#" InheritRDGatewayUseConnectionCredentials="false" InheritRDGatewayUsername="false" InheritRDGatewayPassword="false""#,
    r#" InheritRDGatewayDomain="false""#,
);

pub fn parse(xml: &str) -> Result<Import> {
    let doc = roxmltree::Document::parse(xml)?;
    let root = doc.root_element();
    if root.tag_name().name() != "Connections" {
        bail!("not an mRemoteNG connections file");
    }
    if root.attribute("FullFileEncryption") == Some("true") {
        bail!("this mRemoteNG file is fully encrypted: export it again from mRemoteNG with full file encryption off");
    }
    let mut out = Import::default();
    for node in root.descendants().filter(|n| n.has_tag_name("Node") && n.attribute("Type") == Some("Connection")) {
        match session(node) {
            Some(s) => out.sessions.push(s),
            None => out.skipped += 1,
        }
    }
    Ok(out)
}

/// A field of a connection, from the container above it when it inherits that field.
fn get<'a>(node: roxmltree::Node<'a, 'a>, key: &str) -> &'a str {
    let inherits = node.attribute(format!("Inherit{key}").as_str()) == Some("true");
    match node.parent_element().filter(|p| inherits && p.has_tag_name("Node")) {
        Some(parent) => get(parent, key),
        None => node.attribute(key).unwrap_or(""),
    }
}

fn session(node: roxmltree::Node) -> Option<Session> {
    let folder: Vec<&str> = node
        .ancestors()
        .skip(1)
        .filter(|n| n.has_tag_name("Node"))
        .filter_map(|n| n.attribute("Name"))
        .collect();
    let folder = folder.into_iter().rev().map(|f| f.replace('/', "_")).collect::<Vec<_>>().join("/");
    let host = get(node, "Hostname").to_string();
    let port = |def: u16| get(node, "Port").parse().ok().filter(|p| *p != 0).unwrap_or(def);
    let user = get(node, "Username");
    // Windows logins carry their domain in front: CORP\admin.
    let login = match get(node, "Domain") {
        "" => user.to_string(),
        d => format!("{d}\\{user}"),
    };
    let kind = match get(node, "Protocol") {
        "SSH1" | "SSH2" => {
            let mut target = endpoint(&host, port(22));
            target.user = user.into();
            return Some(named(node, &folder, ssh("", "", target, None, String::new()).kind));
        }
        "Telnet" => Kind::Telnet { host, port: port(23) },
        "RDP" => Kind::Rdp { host, port: port(3389), user: login, quality: None, credential: String::new(), smb_login: None, no_shares: false, folder: String::new(), microphone: false, kdc: String::new(), rd_gateway: String::new() },
        "VNC" => Kind::Vnc { host, port: port(5900), user: login, credential: String::new(), view_only: get(node, "VNCViewOnly") == "true", tls: false, jpeg: false },
        p @ ("HTTP" | "HTTPS") => {
            let scheme = p.to_lowercase();
            let def = if p == "HTTP" { 80 } else { 443 };
            let url = if host.contains("://") {
                host
            } else if port(def) == def {
                format!("{scheme}://{host}")
            } else {
                format!("{scheme}://{}", super::host_port(&host, port(def)))
            };
            Kind::Browser { url, credential: String::new(), profile: String::new() }
        }
        "PowerShell" => {
            let port = port(5985);
            Kind::Winrm { host, port, user: login, https: port == 5986, insecure: false, credential: String::new(), password: None }
        }
        _ => return None,
    };
    Some(named(node, &folder, kind))
}

fn named(node: roxmltree::Node, folder: &str, kind: Kind) -> Session {
    let mut s = Session::new(node.attribute("Name").unwrap_or("?"), folder, kind);
    s.notes = get(node, "Descr").to_string();
    s
}

/// Sessions as an mRemoteNG XML file: one container per folder. Tunnels have no place in it.
pub fn export(store: &Store) -> Export {
    // Every folder, with the folders above it, so the containers nest.
    let mut folders = BTreeSet::new();
    for f in store.folders.iter().map(|f| f.path.as_str()).chain(store.sessions.iter().map(|s| s.folder.as_str())) {
        let mut at = 0;
        while let Some(i) = f[at..].find('/') {
            folders.insert(f[..at + i].to_string());
            at += i + 1;
        }
        if !f.is_empty() {
            folders.insert(f.to_string());
        }
    }
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<mrng:Connections xmlns:mrng=\"http://mremoteng.org\" Name=\"Connections\" Export=\"false\" EncryptionEngine=\"AES\" BlockCipherMode=\"GCM\" KdfIterations=\"1000\" FullFileEncryption=\"false\" Protected=\"{NOT_PROTECTED}\" ConfVersion=\"2.6\">\r\n"
    );
    let mut skipped = 0;
    container(store, &folders, "", 1, &mut out, &mut skipped);
    out.push_str("</mrng:Connections>\r\n");
    Export { files: vec![("confCons.xml".into(), out.into_bytes())], skipped }
}

/// The folder `path`'s sessions, then its sub-folders as containers, indented `depth` levels.
fn container(store: &Store, folders: &BTreeSet<String>, path: &str, depth: usize, out: &mut String, skipped: &mut usize) {
    let pad = "    ".repeat(depth);
    for s in store.sessions.iter().filter(|s| s.folder == path) {
        match connection(s) {
            Some(attrs) => {
                let _ = write!(out, "{pad}<Node Name=\"{}\" Type=\"Connection\" Descr=\"{}\" Icon=\"mRemoteNG\" Panel=\"General\" Id=\"{}\"{attrs} />\r\n", esc(&s.name), esc(&s.notes), guid(&s.id));
            }
            None => *skipped += 1,
        }
    }
    let children = folders.iter().filter(|f| match path {
        "" => !f.contains('/'),
        p => f.strip_prefix(p).and_then(|r| r.strip_prefix('/')).is_some_and(|r| !r.contains('/')),
    });
    for f in children {
        let name = f.rsplit('/').next().unwrap_or(f);
        let _ = write!(out, "{pad}<Node Name=\"{}\" Type=\"Container\" Expanded=\"true\" Descr=\"\" Icon=\"mRemoteNG\" Panel=\"General\" Id=\"{}\" Username=\"\" Domain=\"\" Password=\"\" Hostname=\"\" Protocol=\"RDP\" PuttySession=\"Default Settings\" Port=\"3389\" VNCViewOnly=\"false\"{DEFAULTS}>\r\n", esc(name), guid(""));
        container(store, folders, f, depth + 1, out, skipped);
        let _ = write!(out, "{pad}</Node>\r\n");
    }
}

/// A session's connection attributes, None for kinds mRemoteNG has no equivalent for.
fn connection(s: &Session) -> Option<String> {
    let (protocol, host, port, user, view_only) = match &s.kind {
        Kind::Ssh(x) => ("SSH2", x.target.host.clone(), x.target.port, x.target.user.as_str(), false),
        Kind::Telnet { host, port } => ("Telnet", host.clone(), *port, "", false),
        Kind::Rdp { host, port, user, .. } => ("RDP", host.clone(), *port, user.as_str(), false),
        Kind::Vnc { host, port, user, view_only, .. } => ("VNC", host.clone(), *port, user.as_str(), *view_only),
        Kind::Winrm { host, port, user, .. } => ("PowerShell", host.clone(), *port, user.as_str(), false),
        Kind::Browser { url, .. } => {
            let https = url.starts_with("https://");
            (if https { "HTTPS" } else { "HTTP" }, url.clone(), if https { 443 } else { 80 }, "", false)
        }
        _ => return None,
    };
    let (domain, user) = user.split_once('\\').unwrap_or(("", user));
    Some(format!(
        " Username=\"{}\" Domain=\"{}\" Password=\"\" Hostname=\"{}\" Protocol=\"{protocol}\" PuttySession=\"Default Settings\" Port=\"{port}\" VNCViewOnly=\"{view_only}\"{DEFAULTS}",
        esc(user),
        esc(domain),
        esc(&host)
    ))
}

/// A session id (32 hex digits) as the GUID mRemoteNG uses; a fresh one for "".
fn guid(id: &str) -> String {
    let hex = if id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()) { id.to_string() } else { crate::vault::hex(&crate::vault::random::<16>()) };
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// Text for an XML attribute.
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\n' => o.push_str("&#10;"),
            '\r' => o.push_str("&#13;"),
            '\t' => o.push_str("&#9;"),
            c if (c as u32) < 0x20 => {}
            c => o.push(c),
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like a real mRemoteNG 1.77 export, trimmed to the attributes that matter.
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" Name="Connections" Export="false" EncryptionEngine="AES" BlockCipherMode="GCM" KdfIterations="1000" FullFileEncryption="false" Protected="x" ConfVersion="2.6">
    <Node Name="relay.example" Type="Connection" Descr="the relay" Id="bbff969b-8cb5-415a-a09a-42e6d2a046fb" Username="root" Domain="" Password="c2VjcmV0" Hostname="relay.example" Protocol="SSH2" Port="22" />
    <Node Name="Lab" Type="Container" Username="admin" Domain="CORP" Port="0">
        <Node Name="DB" Type="Container" InheritUsername="true" InheritDomain="true">
            <Node Name="win" Type="Connection" Username="" Domain="" Hostname="192.0.2.19" Protocol="RDP" Port="3390" InheritUsername="false" />
            <Node Name="win2" Type="Connection" Username="x" Domain="" Hostname="192.0.2.20" Protocol="RDP" Port="3389" InheritUsername="true" InheritDomain="true" />
        </Node>
        <Node Name="vnc" Type="Connection" Username="ann" Hostname="192.0.2.21" Protocol="VNC" Port="5901" VNCViewOnly="true" />
        <Node Name="bmc" Type="Connection" Hostname="192.0.2.22" Protocol="HTTPS" Port="8443" />
        <Node Name="ps" Type="Connection" Username="ops" Domain="CORP" Hostname="192.0.2.23" Protocol="PowerShell" Port="5986" />
        <Node Name="citrix" Type="Connection" Hostname="192.0.2.24" Protocol="ICA" Port="1494" />
    </Node>
</mrng:Connections>"#;

    #[test]
    fn imports_conf_cons() {
        let r = parse(XML).unwrap();
        assert_eq!(r.sessions.len(), 6);
        assert_eq!(r.skipped, 1, "ICA has no equivalent");
        let find = |n: &str| r.sessions.iter().find(|s| s.name == n).unwrap();

        let relay = find("relay.example");
        assert_eq!((relay.folder.as_str(), relay.notes.as_str()), ("", "the relay"));
        let Kind::Ssh(x) = &relay.kind else { panic!() };
        assert_eq!((x.target.host.as_str(), x.target.port, x.target.user.as_str()), ("relay.example", 22, "root"));

        let win = find("win");
        assert_eq!(win.folder, "Lab/DB");
        assert!(matches!(&win.kind, Kind::Rdp { port: 3390, user, .. } if user.is_empty()));
        // Inherited from two containers up.
        assert!(matches!(&find("win2").kind, Kind::Rdp { user, .. } if user == r"CORP\admin"));
        assert!(matches!(&find("vnc").kind, Kind::Vnc { port: 5901, view_only: true, user, .. } if user == "ann"));
        assert!(matches!(&find("bmc").kind, Kind::Browser { url, .. } if url == "https://192.0.2.22:8443"));
        assert!(matches!(&find("ps").kind, Kind::Winrm { port: 5986, https: true, user, .. } if user == r"CORP\ops"));
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        assert!(parse("<mrng:Connections xmlns:mrng=\"http://mremoteng.org\" FullFileEncryption=\"true\">abc</mrng:Connections>").is_err());
        assert!(parse("<html/>").is_err());
        assert!(parse("not xml").is_err());
    }

    #[test]
    fn export_round_trips() {
        let mut src = super::super::tests::sample();
        src.sessions[0].notes = "a \"quoted\" <note> & more\nsecond line".into();
        let out = export(&src);
        assert_eq!(out.skipped, 2, "serial and local shell have no equivalent");
        let text = String::from_utf8(out.files[0].1.clone()).unwrap();
        assert!(text.contains(NOT_PROTECTED) && text.contains("Password=\"\""));
        // mRemoteNG 1.76 writes 113 attributes on a node and fails to load one with fewer.
        let doc = roxmltree::Document::parse(&text).unwrap();
        for node in doc.descendants().filter(|n| n.has_tag_name("Node")) {
            assert!(node.attributes().len() >= 113, "{:?} has {}", node.attribute("Name"), node.attributes().len());
        }
        let back = parse(&text).unwrap();
        super::super::tests::same(&src, &back.sessions, &["web", "win", "wiki"]);
        // mRemoteNG has no jump host, key or command: only where it goes comes back.
        let db1 = back.sessions.iter().find(|s| s.name == "db1").unwrap();
        let Kind::Ssh(x) = &db1.kind else { panic!() };
        assert_eq!((x.target.host.as_str(), x.target.port, x.target.user.as_str(), db1.folder.as_str()), ("192.0.2.15", 2222, "root", "Lab/DB"));
        assert_eq!(db1.notes, src.sessions[0].notes);
    }
}
