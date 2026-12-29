//! A server's CPU, memory and disk for the status bar of an SSH tab.
//!
//! One extra channel on the tab's own connection runs a small POSIX `sh` loop ([`SCRIPT`]) that
//! prints a block for every line it is sent, so there is no new channel, sign-in or log line per
//! sample, and no `sleep` process on the server: the app keeps the time, and the loop ends when
//! the channel closes (its input ends). It runs only while the tab's status bar is on screen.
//! Everything the server prints is bounded and distrusted. Nothing is sent to it until the script
//! has said hello (a forced command in its place gets no input), and the channel is given up for
//! good when the server has no room for another one ([`Conn::session`]).

use crate::ssh::{Conn, Link};
use russh::ChannelMsg;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until, timeout};

/// Samples kept for the graphs.
const HISTORY: usize = 40;
/// The most one block may take; a real one is under 1 KB, more with a chatty banner before it.
const BLOCK_CAP: usize = 16 * 1024;
/// How long the first answer may take, and a later one (a busy server).
const FIRST: Duration = Duration::from_secs(5);
const LATER: Duration = Duration::from_secs(20);
/// A status bar that hasn't asked for this long is gone from the screen.
const UNWATCHED: Duration = Duration::from_secs(5);

/// Linux only (`/proc`). One line with no single quote in it, so any login shell passes it on.
/// Per sample: `df` is the one program started, the rest is read by the shell itself.
///
/// ponytail: nothing on macOS and the BSDs: they have no cheap CPU counter, and `df /` on macOS is
/// the sealed system volume. Add a branch per system when someone asks and can check the numbers.
const SCRIPT: &str = r#"exec sh -c '[ -r /proc/stat ] || exit; echo @hi; while read -r x; do echo @xt; n=0; while read -r k r; do case $k in cpu) echo "cpu $r";; cpu[0-9]*) n=$((n+1));; *) break;; esac; done </proc/stat; echo "cores $n"; while read -r k v r; do case $k in MemTotal:|MemFree:|MemAvailable:|Buffers:|Cached:|SwapTotal:|SwapFree:) echo "$k $v";; esac; done </proc/meminfo; read -r l </proc/loadavg && echo "load $l"; df -Pk / 2>/dev/null; echo @end; done'"#;

/// What the status bar is told. Sizes are in bytes.
#[derive(Clone, Default, PartialEq, Debug, serde::Serialize)]
pub struct Stats {
    /// Percent of all cores, since the sample before; None in the first.
    pub cpu: Option<u8>,
    pub cores: u32,
    pub load: Option<[f32; 3]>,
    /// Used and total.
    pub mem: Option<(u64, u64)>,
    /// Used and total; None without swap.
    pub swap: Option<(u64, u64)>,
    /// `/`: percent used as `df` says it, total and free.
    pub disk: Option<(u8, u64, u64)>,
    /// The last samples' percentages, oldest first.
    pub cpu_history: VecDeque<u8>,
    pub mem_history: VecDeque<u8>,
}

/// One block as the server printed it.
#[derive(Default, PartialEq, Debug)]
struct Sample {
    /// Ticks since start: all, and idle or waiting for the disk.
    cpu: Option<(u64, u64)>,
    cores: u32,
    load: Option<[f32; 3]>,
    mem: Option<(u64, u64)>,
    swap: Option<(u64, u64)>,
    disk: Option<(u8, u64, u64)>,
}

/// Whether the server says it is one that takes a second channel in its stride: OpenSSH or
/// Dropbear. Network gear and appliances get nothing (some drop the whole session), and Windows'
/// OpenSSH runs no `sh`.
pub fn supported(sshid: &[u8]) -> bool {
    // `SSH-2.0-software comments`
    let software = sshid.strip_prefix(b"SSH-2.0-").or_else(|| sshid.strip_prefix(b"SSH-1.99-")).unwrap_or_default();
    (software.starts_with(b"OpenSSH") && !software.starts_with(b"OpenSSH_for_Windows")) || software.starts_with(b"dropbear")
}

/// What a block says, or None when nothing in it is understood.
fn parse(block: &str) -> Option<Sample> {
    // Sizes come in KiB; an exabyte is past any real one.
    let kib = |w: &str| w.parse::<u64>().ok().filter(|n| *n <= 1 << 50);
    let mut s = Sample::default();
    let mut mem = [None::<u64>; 7];
    const MEM: [&str; 7] = ["MemTotal:", "MemFree:", "MemAvailable:", "Buffers:", "Cached:", "SwapTotal:", "SwapFree:"];
    for line in block.lines().filter(|l| l.len() <= 1024) {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            // user nice system idle iowait irq softirq steal; the guest times after them are in user's.
            ["cpu", ticks @ ..] if ticks.len() >= 4 => {
                let ticks: Option<Vec<u64>> = ticks.iter().take(8).map(|w| w.parse().ok()).collect();
                s.cpu = ticks.and_then(|t| Some((t.iter().try_fold(0u64, |a, n| a.checked_add(*n))?, t[3].checked_add(t.get(4).copied().unwrap_or(0))?)));
            }
            ["cores", n] => s.cores = n.parse().ok().filter(|n| *n <= 4096).unwrap_or(0),
            ["load", a, b, c, ..] => {
                let load = |w: &&str| w.parse::<f32>().ok().filter(|n| (0.0..1e5).contains(n));
                s.load = (|| Some([load(a)?, load(b)?, load(c)?]))();
            }
            // df -P: name (which may have spaces), total, used, free, percent, mounted on.
            [.., total, used, free, full, "/"] if words.len() >= 6 => {
                let full = full.strip_suffix('%').and_then(|p| p.parse::<u8>().ok());
                s.disk = match (full, kib(total), kib(used), kib(free)) {
                    (Some(full @ 0..=100), Some(total @ 1..), Some(used), Some(free)) if used <= total && free <= total => Some((full, total * 1024, free * 1024)),
                    _ => None,
                };
            }
            [name, n, ..] => {
                if let Some(i) = MEM.iter().position(|m| m == name) {
                    mem[i] = kib(n);
                }
            }
            _ => {}
        }
    }
    let [total, free, available, buffers, cached, swap, swap_free] = mem;
    // Kernels before 3.14 don't say what is available.
    let available = available.or_else(|| Some(free? + buffers? + cached?));
    let used = |total: Option<u64>, free: Option<u64>| {
        let (total, free) = (total.filter(|t| *t > 0)?, free?);
        Some((total.checked_sub(free)? * 1024, total * 1024))
    };
    (s.mem, s.swap) = (used(total, available), used(swap, swap_free));
    (s.cpu.is_some() || s.mem.is_some() || s.disk.is_some()).then_some(s)
}

/// `used` of `total` in percent, rounded.
fn percent(used: u64, total: u64) -> u8 {
    ((u128::from(used) * 100 + u128::from(total) / 2) / u128::from(total.max(1))).min(100) as u8
}

impl Stats {
    /// Takes in a sample; `before` holds the CPU ticks of the one before.
    fn take(&mut self, s: Sample, before: &mut Option<(u64, u64)>) {
        self.cpu = match (*before, s.cpu) {
            // The kernel lets the disk-wait count step back a little, so idle may seem to too.
            (Some((all, idle)), Some((now, now_idle))) if now > all => {
                let passed = now - all;
                Some(percent(passed - now_idle.saturating_sub(idle).min(passed), passed))
            }
            _ => None,
        };
        *before = s.cpu;
        (self.cores, self.load, self.mem, self.swap, self.disk) = (s.cores, s.load, s.mem, s.swap, s.disk);
        let keep = |history: &mut VecDeque<u8>, now: Option<u8>| {
            if let Some(p) = now {
                history.drain(..history.len().saturating_sub(HISTORY - 1));
                history.push_back(p);
            }
        };
        keep(&mut self.cpu_history, self.cpu);
        keep(&mut self.mem_history, self.mem.map(|(used, total)| percent(used, total)));
    }
}

/// How often samples are wanted, while the tab's status bar is on screen.
fn wanted(link: &Mutex<Link>) -> Option<u32> {
    link.lock().unwrap().watched.filter(|(_, asked)| asked.elapsed() < UNWATCHED).map(|w| w.0)
}

/// An SSH tab's numbers, for as long as its connection lives: the channel is open while the status
/// bar asks for them. The first failure, refusal or answer not understood ends the trying, so a
/// server that doesn't take to it is asked once.
pub async fn watch(conn: Arc<Conn>, link: Arc<Mutex<Link>>) {
    let (server, wake) = {
        let l = link.lock().unwrap();
        (l.server.clone(), l.wake.clone())
    };
    if !supported(&server) {
        return;
    }
    loop {
        if wanted(&link).is_none() {
            wake.notified().await;
            continue;
        }
        let more = collect(&conn, &link, &wake).await;
        link.lock().unwrap().stats = None;
        if !more {
            return;
        }
    }
}

/// One channel, from opening to closing. False: no more tries on this connection.
async fn collect(conn: &Conn, link: &Mutex<Link>, wake: &Notify) -> bool {
    // Held while the channel is open: [`Conn::session`] asks for the room back through it.
    let mut crowded = conn.crowded.subscribe();
    if *crowded.borrow() {
        return false;
    }
    let open = async {
        let ch = conn.handle.channel_open_session().await?;
        ch.exec(true, SCRIPT).await?;
        Ok::<_, russh::Error>(ch)
    };
    let Ok(Ok(ch)) = timeout(FIRST, open).await else { return false };
    let (mut read, write) = ch.split();
    let mut buf = vec![];
    let (mut stats, mut before) = (Stats::default(), None);
    // When the last line went, until when its answer (first, the hello) may take, and how many came.
    let (mut sent, mut deadline, mut answers) = (Instant::now(), Some(Instant::now() + FIRST), 0u32);
    let mut greeted = false;
    let more = loop {
        // A bar hidden before the hello is waited out: only then is it known what runs here.
        let Some(secs) = wanted(link).or((!greeted).then_some(1)) else { break true };
        // The second sample follows after a second: the CPU needs two to show.
        let gap = match answers {
            0 => 0,
            1 => 1,
            _ => secs,
        };
        let next = sent + Duration::from_secs(gap.into());
        // Once a second at least, to see that the bar stopped asking.
        let due = deadline.unwrap_or(next).min(Instant::now() + Duration::from_secs(1));
        tokio::select! {
            msg = read.wait() => match msg {
                Some(ChannelMsg::Data { data }) => {
                    buf.extend_from_slice(&data);
                    if buf.len() > BLOCK_CAP {
                        break false;
                    }
                    let text = String::from_utf8_lossy(&buf);
                    if !greeted {
                        if text.contains("@hi\n") {
                            (greeted, deadline) = (true, None);
                            buf.clear();
                        }
                    } else if let Some((_, rest)) = text.split_once("@xt\n")
                        && let Some((block, _)) = rest.split_once("@end\n")
                    {
                        let Some(sample) = parse(block) else { break false };
                        stats.take(sample, &mut before);
                        link.lock().unwrap().stats = Some(stats.clone());
                        buf.clear();
                        (deadline, answers) = (None, answers.saturating_add(1));
                    }
                }
                None | Some(ChannelMsg::Failure | ChannelMsg::Eof | ChannelMsg::Close | ChannelMsg::ExitStatus { .. } | ChannelMsg::ExitSignal { .. }) => break false,
                _ => {}
            },
            _ = crowded.changed() => break false,
            _ = wake.notified() => {}
            _ = sleep_until(due) => {}
        }
        match deadline {
            Some(late) if Instant::now() >= late => break false,
            None if Instant::now() >= next => {
                sent = Instant::now();
                deadline = Some(sent + if answers == 0 { FIRST } else { LATER });
                if !matches!(timeout(FIRST, write.data_bytes(&b"\n"[..])).await, Ok(Ok(()))) {
                    break false;
                }
            }
            _ => {}
        }
    };
    // The end of the input ends the loop; the server then closes, which gives the room back. What
    // still comes is read and dropped, so nothing waits on it.
    let _ = timeout(FIRST, async {
        let _ = write.eof().await;
        while !matches!(read.wait().await, None | Some(ChannelMsg::Close)) {}
    })
    .await;
    drop(read);
    let _ = timeout(FIRST, write.close()).await;
    more
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEBIAN: &str = "cpu 100 0 50 800 50 0 0 0 0 0\ncores 8\nMemTotal: 32000000\nMemFree: 1000000\nMemAvailable: 28000000\nBuffers: 5\nCached: 6\nSwapTotal: 2000000\nSwapFree: 1500000\nload 0.10 0.20 0.30 1/234 5678\nFilesystem     1024-blocks      Used Available Capacity Mounted on\noverlay          100000000  13000000  82000000      14% /\n";

    #[test]
    fn only_openssh_and_dropbear_are_asked() {
        for yes in ["SSH-2.0-OpenSSH_9.2p1 Debian-2+deb12u3", "SSH-2.0-dropbear_2022.83", "SSH-1.99-OpenSSH_5.3", "SSH-2.0-OpenSSH_7.5\r\n"] {
            assert!(supported(yes.as_bytes()), "{yes}");
        }
        for no in ["SSH-2.0-Cisco-1.25", "SSH-2.0-ROSSSH", "SSH-2.0-OpenSSH_for_Windows_9.5", "SSH-2.0-mpSSH_0.2.1", "SSH-2.0-FortiSSH OpenSSH", "", "OpenSSH"] {
            assert!(!supported(no.as_bytes()), "{no}");
        }
    }

    #[test]
    fn a_linux_block_is_read() {
        let s = parse(DEBIAN).unwrap();
        assert_eq!(s.cpu, Some((1000, 850)));
        assert_eq!(s.cores, 8);
        assert_eq!(s.load, Some([0.1, 0.2, 0.3]));
        assert_eq!(s.mem, Some((4_000_000 * 1024, 32_000_000 * 1024)));
        assert_eq!(s.swap, Some((500_000 * 1024, 2_000_000 * 1024)));
        assert_eq!(s.disk, Some((14, 100_000_000 * 1024, 82_000_000 * 1024)));
    }

    #[test]
    fn old_kernels_busybox_and_odd_names_are_read() {
        let s = parse("cpu 1 2 3 4\nMemTotal: 1000\nMemFree: 100\nBuffers: 100\nCached: 200\nSwapTotal: 0\nSwapFree: 0\nmy disk:/a b 200 100 100 50% /\n").unwrap();
        assert_eq!((s.cpu, s.mem, s.swap), (Some((10, 4)), Some((600 * 1024, 1000 * 1024)), None));
        assert_eq!(s.disk, Some((50, 200 * 1024, 100 * 1024)));
    }

    #[test]
    fn garbage_is_not_believed() {
        for bad in [
            "",
            "Welcome to the server! 100% /\n",
            "bash: df: command not found\n",
            "cpu a b c d\n",
            "cpu 18446744073709551615 18446744073709551615 1 1\n",
            "MemTotal: 0\nMemAvailable: 0\n",
            "MemTotal: 99999999999999999999\nMemAvailable: 1\n",
            "MemTotal: 10\nMemAvailable: 20\n",
            "x 100 50 50 250% /\n",
            "x -1 50 50 5% /\n",
            "load NaN inf -1\n",
            "cores 999999999\n",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[tokio::test]
    async fn a_bar_shown_again_wakes_the_collector() {
        let mut link = Link::default();
        for secs in [Some(3), Some(3), None, Some(3)] {
            link.watch(secs);
            timeout(Duration::from_secs(1), link.wake.notified()).await.expect("woken");
        }
    }

    #[test]
    fn the_cpu_is_the_time_between_two_samples() {
        let (mut stats, mut before) = (Stats::default(), None);
        let at = |all, idle| Sample { cpu: Some((all, idle)), mem: Some((86, 100)), ..Default::default() };
        stats.take(at(1000, 900), &mut before);
        assert_eq!(stats.cpu, None, "nothing to compare with yet");
        stats.take(at(1200, 950), &mut before);
        assert_eq!(stats.cpu, Some(75));
        stats.take(at(1200, 950), &mut before);
        assert_eq!(stats.cpu, None, "no time passed");
        stats.take(at(5, 1), &mut before);
        assert_eq!(stats.cpu, None, "the counters started again");
        stats.take(at(105, 0), &mut before);
        assert_eq!(stats.cpu, Some(100), "the disk-wait count stepped back on a busy server");
        assert_eq!(stats.cpu_history, [75, 100]);
        for _ in 0..50 {
            stats.take(at(1, 1), &mut before);
        }
        assert_eq!(stats.mem_history.len(), HISTORY);
        assert_eq!(stats.mem_history[0], 86);
    }
}
