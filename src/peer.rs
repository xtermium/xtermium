//! Whose program is at the other end of a loopback connection. A port xtermium opens for its own
//! use (an SSH gateway's, for a website's proxy or a remote desktop) is reachable by every user of
//! the computer, and the web views can't sign in to a SOCKS proxy (Chromium has no SOCKS5
//! passwords, and wry takes an address only), so the system is asked who connected.

use std::net::SocketAddr;

/// Whether the program that connected from `client` to `server` runs as this user. No when the
/// system can't say.
pub fn ours(client: SocketAddr, server: SocketAddr) -> bool {
    #[cfg(test)]
    if STRANGERS.lock().unwrap().contains(&server.port()) {
        return false;
    }
    same_user(client, server)
}

/// Ports whose callers a test takes for another user's: it can't run a program as one.
#[cfg(test)]
pub static STRANGERS: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());

#[cfg(windows)]
fn same_user(client: SocketAddr, server: SocketAddr) -> bool {
    owner(client, server).is_some_and(mine)
}

/// The process id of the connection's `client` end.
#[cfg(windows)]
fn owner(client: SocketAddr, server: SocketAddr) -> Option<u32> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS,
    };
    let (SocketAddr::V4(client), SocketAddr::V4(server)) = (client, server) else { return None };
    let (mut buf, mut size) = (Vec::<u32>::new(), 0u32);
    // The table may grow between the call that says its size and the one that reads it.
    for _ in 0..5 {
        let at = (!buf.is_empty()).then(|| buf.as_mut_ptr().cast());
        // SAFETY: `buf` holds at least `size` bytes, or is absent.
        let said = unsafe {
            GetExtendedTcpTable(at, &mut size, false, 2 /* AF_INET */, TCP_TABLE_OWNER_PID_CONNECTIONS, 0)
        };
        if said == 0 && !buf.is_empty() {
            // SAFETY: the system filled `buf` with a table of `dwNumEntries` rows.
            let rows: &[MIB_TCPROW_OWNER_PID] = unsafe {
                let table = buf.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
                std::slice::from_raw_parts((&raw const (*table).table).cast(), (*table).dwNumEntries as usize)
            };
            // Addresses and ports are in network order.
            let is = |addr: u32, port: u32, a: std::net::SocketAddrV4| {
                addr.to_ne_bytes() == a.ip().octets() && u16::from_be(port as u16) == a.port()
            };
            return rows
                .iter()
                .find(|r| {
                    r.dwOwningPid != 0
                        && is(r.dwLocalAddr, r.dwLocalPort, client)
                        && is(r.dwRemoteAddr, r.dwRemotePort, server)
                })
                .map(|r| r.dwOwningPid);
        }
        buf = vec![0; (size as usize).div_ceil(4) + 256];
        size = (buf.len() * 4) as u32;
    }
    None
}

/// Whether process `pid` runs as the user this one does. A web view's sandboxed processes do too.
#[cfg(windows)]
fn mine(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // The TOKEN_USER of a process, in a buffer aligned for it. On the heap: the SID pointer in it
    // points into the buffer, which has to stay where it is.
    fn user(process: HANDLE) -> Option<Box<[u64; 32]>> {
        let mut token = HANDLE::default();
        let (mut buf, mut len) = (Box::new([0u64; 32]), 0u32);
        // SAFETY: `process` is open, `buf` is as long as said, and the token is closed once read.
        unsafe {
            OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
            let read = GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                size_of_val(&*buf) as u32,
                &mut len,
            );
            let _ = CloseHandle(token);
            read.ok()?;
        }
        Some(buf)
    }
    // SAFETY: the handle is closed below; the current process's needs no closing.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let theirs = user(process);
        let _ = CloseHandle(process);
        let (Some(theirs), Some(own)) = (theirs, user(GetCurrentProcess())) else { return false };
        let sid = |buf: &[u64; 32]| (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        EqualSid(sid(&theirs), sid(&own)).is_ok()
    }
}

/// In a Flatpak the web view's processes keep the user's id, so they pass.
#[cfg(target_os = "linux")]
fn same_user(client: SocketAddr, server: SocketAddr) -> bool {
    // SAFETY: no arguments, and it can't fail.
    let own = unsafe { libc::getuid() };
    std::fs::read_to_string("/proc/net/tcp").is_ok_and(|t| uid_of(&t, client, server) == Some(own))
}

/// ponytail: macOS isn't asked (it would take libproc). It has no gateway websites; another user
/// there can still use a remote desktop's or a share's gateway port, which asks for its own login.
#[cfg(not(any(windows, target_os = "linux")))]
fn same_user(_: SocketAddr, _: SocketAddr) -> bool {
    true
}

/// The user id of the `client` end of a connection in Linux's `/proc/net/tcp`.
#[cfg(any(target_os = "linux", test))]
fn uid_of(table: &str, client: SocketAddr, server: SocketAddr) -> Option<u32> {
    // An address is written as the hex of its bytes read as one number of this computer.
    let hex = |a: SocketAddr| match a {
        SocketAddr::V4(a) => Some(format!("{:08X}:{:04X}", u32::from_ne_bytes(a.ip().octets()), a.port())),
        SocketAddr::V6(_) => None,
    };
    let (client, server) = (hex(client)?, hex(server)?);
    table.lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1) == Some(&client.as_str()) && f.get(2) == Some(&server.as_str())).then(|| f.get(7)?.parse().ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Our own connection is let through; another user's process, and a connection nobody has, aren't.
    #[test]
    fn only_this_users_programs_are_let_in() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = listener.local_addr().unwrap();
        let _client = std::net::TcpStream::connect(server).unwrap();
        let (_accepted, client) = listener.accept().unwrap();
        assert!(ours(client, server));
        #[cfg(any(windows, target_os = "linux"))]
        assert!(!ours(SocketAddr::from(([127, 0, 0, 1], 1)), server));
        // Process 4 is Windows itself.
        #[cfg(windows)]
        assert!(mine(std::process::id()) && !mine(4));
    }

    #[test]
    fn linux_says_whose_connection_it_is() {
        let (client, server) = (SocketAddr::from(([127, 0, 0, 1], 40000)), SocketAddr::from(([127, 0, 0, 1], 1080)));
        let at = |a: SocketAddr, p: u16| {
            format!("{:08X}:{p:04X}", u32::from_ne_bytes([127, 0, 0, 1]), p = if p == 0 { a.port() } else { p })
        };
        // The listener's end of the same connection is another row, with the listener's user.
        let table = format!(
            "  sl  local_address rem_address st tx rx tr tm retrnsmt uid\n 0: {s} {c} 01 0:0 00:0 0 1000 0 1\n 1: {c} {s} 01 0:0 00:0 0 1001 0 2\n",
            s = at(server, 0),
            c = at(client, 0),
        );
        assert_eq!(uid_of(&table, client, server), Some(1001));
        assert_eq!(uid_of(&table, SocketAddr::from(([127, 0, 0, 1], 40001)), server), None);
    }
}
