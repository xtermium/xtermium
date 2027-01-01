# Not yet tested

What has shipped (on `main`, in the nightly or a release) but hasn't been seen working on
real hardware or a real setup yet. Automated tests pass for all of it; what's missing is a
person, a second account or a system we don't have at hand. If you can check an item, say how
it went in an issue or a pull request, and remove the item once it has held up.

## Terminal Co-op

Needs two (or three) Pro accounts on separate machines, joined in one ring through the relay.
Co-op itself works between Windows and Linux, both ways (2026-12-27); not yet tried on macOS.
Seen on three machines at once (Ubuntu, Fedora and Windows 11 VMs on one network, so not through
the relay, 2026-12-31): a shell, SSH, telnet, VNC, RDP and editor tab shared; one guest typing and
driving the desktop, one only watching; a late guest, a network that drops, a tab no longer shared,
a guest put out.
What is left:

- A ring of more than three people (up to nine): seen here with two, on one computer, against a
  local sync server and without the relay.
- A person let in to watch only, and switched to typing and back: seen working between two
  xtermiums on one computer; not through the relay, and not with a desktop someone watching
  had control of.
- A ring kept open for more than a day (its endpoints told to the server again every 6 hours,
  the 3-day and 1-week idle choices, the server's 7-day limit).
- Reaching your own computer (Settings › Account and sync): seen working between two xtermiums
  on one computer holding the same data key, against a local sync server: listing, pairing by
  the code, the proof, typing in a shell, disconnecting, the reached computer locking, turning
  it off, starting a ring and quitting, and a pairing removed in the app and on the account
  page. Pairing also works between two real computers, Windows and Linux, both ways
  (2026-12-27). Not yet known to work through the relay, not with remote desktops, websites or
  BMC consoles (driven without an ask), not with two computers reaching one at once, and not
  on macOS.

- Shared selections: everyone selects on their own, and each selection is drawn in its
  person's ring colour in every window.
- Copy and paste between members (sizes up to the limits on the wiki's Usage page), and a
  paste from an owner on an older version.
- The owner renames a ring member (needs the sync server with the rename, live since
  2026-11-07).
- A removed member rejoining.
- Remote desktop tabs shared in a ring: guests can't copy, paste or drop files.
- Ring colours: the owner amber and each guest their own colour, the same on every member's
  computer, round the pictures in the Co-op dialog and on pointers and selections (checked
  here only with a faked ring event in one window).
- Sharing an AI agent tab, a BMC console (its screen as pictures) and a website, and a guest
  with control driving the website (DevTools input, Windows) or the console: the owner's side
  was exercised with faked ring state in one window; a real ring hasn't driven either yet.
- Click rings and the moving pointer's name in every member's view, and the owner's pointer
  and clicks read from inside a shared page.
- A shared terminal drawn at each viewer's own font and zoom while the owner resizes or zooms.
- The picture quality setting's three levels as a viewer sees them.
- Copy, cut and paste by a guest in a shared website (2027-01-01): seen in a real ring, a Windows 11 owner and a
  guest on Ubuntu (Wayland), each with a clipboard of their own: fields, page text, a password, xterm.js, the
  page's Copy and Paste buttons, without control and after it is taken back, the owner's own keys; and paste and
  copy in a shared terminal. In WebView2 without a ring: a frame of another site and the size limits. In Edge,
  with the script alone: frames and PDFs in web components. Still to see: a guest on Windows, on macOS (⌘C, ⌘X
  and ⌘V) and on Linux under X11, a real web terminal behind a sign-in, and an office page such as Google Docs.
- Keys pressed in a BMC console by a guest, a broadcast or an assistant (Ctrl+C, Enter, arrows):
  iLO, MegaRAC and iDRAC get them as page events since 2027-01-01 (before, only typed text and only
  Supermicro's the keys). Seen on a page that listens as theirs do, not yet on a real one, nor what a
  German or French guest types with Shift or AltGr there (a /, an @, the digits).
- A pop-up or new-tab link of a shared website shared with the ring by itself, clicked by the
  owner and by a guest with control (checked here with a faked ring and a faked pop-up event).
- The ring ending after the owner's idle time (Settings › Account and sync › End the ring when
  away): only the idle clock and the setting were tested, not a ring left alone for an hour.

## BMC consoles

Checked on 2026-11-09 against real BMCs (read only): iLO 4 (autologin, console over the page,
video), a Gigabyte MegaRAC SP-X and ASUS ASMB10 and ASMB11 (sign-in, H5Viewer launched in the
tab, scaled to fill it), a Supermicro X11 (autologin, console), and pasting into a console.
Still to see:

- Autologin on the ASUS boards with their own passwords (they were signed in by hand; the
  form filled and submitted, and the BMC refused the other board's password, as expected).
- The mouse through the MegaRAC cursor layer (automation and Co-op desktop control).
- iDRAC 7 and 8 after the shared changes (notes kept on the top window, key target).
- The Java hints: an iLO with firmware older than 2.70, a MegaRAC with the H5Viewer disabled.

## Local shells on Windows

- The console host xtermium brings (conpty.dll and OpenConsole.exe, scripts/rdp.mjs), seen on Windows 11 25H2
  (2026-12-31): cmd, floods, resizing, full-screen programs over SSH. Still to see: Windows 10, WSL, Git Bash,
  an update installed while shells are open, and Defender or SmartScreen on a managed computer.
- After narrowing and widening a window again, the shell's old prompt can sit a row above what is typed next.

## The data folder

- A moved or renamed data folder opening by itself (its key found by `folder.id`): seen on Windows, with
  the folder moved, swapped with another, spelled another way and opened by an older version in between.
  Not on macOS (does its keychain ask for the second entry?) or Linux (GNOME Keyring, KWallet), nor
  on a network drive.

- Profiles: seen on Windows, two and three open at once (sessions, terminals, the command line and MCP tokens
  apart, making, renaming, deleting, a missing folder, 0.11.0 running Default beside a newer Work), and on Linux from the AppImage two open at once (2026-12-26).
  Not seen: macOS at all (does a second process start from the .app, does its window come forward), the rest on Linux, a
  real update on macOS with another profile open (Linux and Windows, setup and MSI: refused, then installed, 2026-12-26), start at sign-in opening the profile
  set to open, two profiles of one account reaching each other's computers ("OFFICE-PC (Work)"), a
  profile on a USB drive that is pulled out while it runs.

## macOS

The macOS build is signed and notarized (since v0.10.0), but nobody has run these on a Mac yet.

- Lock after idle minutes while typing and clicking only inside a website or BMC console tab (it now goes by the input of the whole computer, as on Windows).
- The fix for the SSH key picker hanging ([issue #40](https://github.com/xtermium/xtermium/issues/40)): native dialogs now open with the calling window as their parent (PR #39). Not confirmed on a Mac.
- The app's own title bar: the overlay style with its three buttons, dragging.
- Lock when the computer locks or sleeps, and Lock in the menu bar and the tray (not compiled on Windows).
- The per-system shortcuts (⌘ in place of Ctrl), as the wiki's shortcut table lists them.
- Opening the signed, notarized `.dmg` downloaded in a browser: Gatekeeper asks only its usual
  question about an app from the internet, with no Privacy & Security › Open Anyway.
- The Co-op idle clock (`CGEventSourceSecondsSinceLastEventType`): compiled only by the
  release and nightly builds.
- Getting started away from the start screen: the pill at the tab bar's end, its popover
  under it (lined up with the pill's end, the keyboard on Try it, Escape back to the
  terminal), the palette's Getting started and the Done toast's Show.
- More tabs than fit: the trackpad's sideways scroll and the mouse wheel over the tab strip, the
  arrows over its faded ends and the All tabs list.

- Since 2026-12-26, written without a Mac at hand: our own menu bar (⌘W closes the tab, ⌘Q asks about unsaved files,
  ⌘C and ⌘V in a terminal), the Dock icon bringing a hidden window back, Option typing @ [ ] { } | \ on a
  German or French keyboard (a remote desktop too), and é in a local shell started from the Dock.

## Flatpak

Seen working in a sandbox with a real Flatpak (1.18, GNOME 51 runtime): a program on the host with its
own terminal (job control, Ctrl+C, resize, closing the tab ends it), the environment passed in a file,
a command and the login shell's environment read from the host. Not seen yet:

- The whole app in a Flatpak on a desktop: windows, tray icon (needs `org.kde.StatusNotifierWatcher`),
  notifications, start at sign-in (the entry it writes in `~/.config/autostart`), opening links and
  folders, the file manager's Show in folder (`org.freedesktop.FileManager1`).
- An agent in a tab on the host calling back xtermium: the MCP address, and the `xtermium` command
  it finds in `bin` of the data folder, which runs `flatpak run`.
- `tty` and anything else that asks for the terminal's name says there is none on the host: the
  host sees the sandbox's pseudo-terminal only by number.
- A host without `getent`: the shell falls back to `/bin/sh`.

## Linux

- Lock after idle minutes and Co-op's away time while typing and clicking only inside a website or BMC console tab, also one moved to another window (web.rs `heard`; not compiled on Windows).
- The app's own title bar (no system decorations): dragging, maximising, resizing from the edges (seen under
  Xvfb with xfwm4 on 2026-12-26, not on GNOME, KDE or Wayland), and the polish pass's sizes; the window menu (Minimize, Maximize, Close) a
  right-click on the bar's free space opens.
- The clipboard on X11 and Wayland, in terminals and in Co-op (both ways with Wayland programs in a terminal seen
  in a virtual KDE Plasma desktop on Bazzite, 2026-12-28; not GNOME, nor Co-op).
- On Bazzite (KDE, Wayland, 2026-12-28) seen in a virtual desktop only: links opened from the AppImage reach the
  default browser (a stand-in that runs `flatpak`), Copy link in Sign in, icons from the Symbols Nerd Font. Not
  seen: Firefox itself opening, the real screen, `rpm-ostree`, Game Mode, the tray, sound, remote desktops.
- Twelve backend tests fail on Linux (Ubuntu 22.04 in a container as root, 2026-12-28; not looked into; two in
  `automation` and four more in `tests` beside these): four in `containers`
  (`a_pin_that_leads_nowhere_says_so`, `a_pick_is_for_the_tab_alone`, `a_kubernetes_click_goes_where_the_list_came_from`,
  `a_pod_made_again_is_another_pod`), `files::tests::downloads_stay_in_their_folder` and
  `tests::closing_a_files_tab_ends_its_jobs_its_opening_and_its_question`.
- A real AppImage starting Python and GTK programs from a tab (its variables were set by hand, 2026-12-26).
- Getting started away from the start screen, as under macOS: the pill, its popover and where
  the keyboard goes, on X11 and Wayland.
- More tabs than fit, as under macOS: the strip's fades (CSS masks on WebKitGTK), its arrows and
  the All tabs list.
- Moving backgrounds on X11 on more computers: GIFs froze while WebKit drew with its GPU buffers, and xtermium turned
  those off until 2026-12-28, which halved a terminal's frames. Now they stay on: GIFs in every fit, a shader and a
  busy terminal seen under Xfwm in a container on Intel graphics; not on a real Xfce desktop, nor NVIDIA or AMD.

## Right to left

- The Arabic locale with the title bar, the activity bar down the
  window's edge and the Getting started guide.
- More tabs than fit in Arabic: the strip scrolls from the right, each arrow points and goes the
  way its end leads, and the All tabs list opens on screen.

## Windows

- Unlocking with Windows Hello (needs a camera or a fingerprint reader).
- The All tabs list over a website or BMC console tab: the view steps aside while it's open.

## Remote desktops

- Typing through an input method of this computer (Vietnamese Telex, Japanese, a compose key)
  into an RDP or VNC desktop: seen with a simulated input method over the webview's DevTools on
  Windows (a composed letter goes once; a letter corrected after the fact goes as a Backspace and
  the new letter). Not typed with a real one: ibus-bamboo on Ubuntu in each of its modes, fcitx,
  the Windows and macOS input methods.
- RDP to xrdp: resizing the tab (the resize that keeps the session), on a real xrdp host. The
  picture and the saved-password login were seen right against the
  `scottyhardy/docker-remote-desktop` container on 2026-11-14 (helper on the individual IronRDP
  crates, no vendored patches); that container never answered a resize.
- H.264 (since 2026-12-14). Seen against xrdp 0.10 with x264, on Windows and on Ubuntu 26.04, and a
  test stream on Ubuntu 22.04 to 26.04, Debian 12, Fedora and Arch. Still to see: a Windows host that
  sends it (AVC444 too), GNOME with a graphics card that encodes it, and a Mac showing a desktop.
- RDP's big frames through memory shared with the page (pane.rs, Windows, since 2026-12-30): seen against xrdp
  0.10.8 at 2210 x 1273, 7 ms from the helper to the screen where a message took 46, and KDE's own server
  with H.264 (36 frames a second, 24 before), also in a window of its own and back. Still to see: a desktop
  resized over and over for its memory, a WebView2 from before shared buffers, and a tab shared in a ring.
- Files from an RDP desktop read ahead (ole.rs, since 2026-12-30): 9.9 MB/s of a 10.7 MB/s link from xrdp
  through Explorer, 7.7 before. Still to see: a faster link, a Windows host, a paste cancelled half way.
- Files for a desktop whose clipboard takes none (KDE's own RDP server) go over SFTP by the file panel: seen
  from Windows with KRdp 6.8, a 400 MB file at 118 MB/s and a folder of 200, also while the host key was
  still asked about. Still to see: a drop by a real mouse, and files copied here and pasted with Ctrl+V there.
- RDP sound from a real Windows host. From GNOME 50 on Ubuntu 26.04 it was recorded at the client's
  speakers on 2026-12-14: whole with ordinary video, a few short gaps with the heaviest.
- The shared clipboard on macOS and Linux (text and pictures both ways, files to the desktop),
  and files from the desktop pasted in Explorer on Windows with the current helper.
- The shared clipboard and dropped files against a real Windows host (since 2026-12-15). Seen
  against xrdp 0.9.24 (Thunar) and GNOME 50 (Nautilus), from Windows: files and folders dropped
  where they were dropped, in split panes and in a tab's own window; another tab's copied files
  pasted. Still to see on Windows: the Ctrl+click and Ctrl+V landing in Explorer and on the
  desktop, a paste that goes on while the clipboard here changes (rdpclip's locks), PNG
  pictures from Office or Chrome, files copied in one Windows desktop pasted in another or in
  Explorer here, and Outlook attachments pasted on a desktop.
- The Windows shortcuts on the desktop (Win+E, Alt+Tab, Alt+F4) with a key remapper running,
  and in a tab moved to a window of its own.
- The system's shortcuts on the desktop from Linux and macOS (rdp.rs `grab`). Seen on Linux on
  2026-12-13 with Super, Super+E, Alt+Tab and Alt+F4, in Xfwm (X11) and sway (Wayland) against the
  xrdp container: they reached the desktop, and typing went to the other window after leaving.
  Still to see: GNOME (its question, Super+Esc) and KDE, a tab in a window of its own, and
  anything on a Mac, where it is only compiled (⌘Tab, ⌘Space and Mission Control's keys while
  the desktop has the keyboard, and back on this Mac after).
- A shared RDP desktop in a Terminal Co-op ring: the guest's picture and pointer, and what a
  guest with control can paste (the owner's clipboard once it was offered to the desktop).
- The RDP helper's macOS and Linux builds (compiled first by the nightly).
- RDP to GNOME's screen sharing under load. Seen from Windows against GNOME 50 on Fedora 44 at
  2560 × 1600 on 2026-12-19: keys and mouse, the clipboard both ways and plain reconnects, at
  about 30 frames a second. A locked screen there gives a new
  connection no picture until it's unlocked (the tab says so after 5 seconds). Still to see:
  the same against a Windows host, and with H.264.
- RDP sound by ear, against GNOME 50 on Fedora 44 (2026-12-20, AAC at 44.1 kHz): with Play on
  this computer a beep played on the remote computer came out of this one about a quarter of a
  second later (measured at the Windows output device, three times), also one played 1.5 s
  after connecting; with Leave on the remote computer and with Off nothing came out here. GNOME's
  screen sharing goes on playing on the shared computer's own speakers in all three. Once, of
  several runs, a beep wasn't heard here and the next two were heard here while the setting
  was Leave on the remote computer: not seen again with a meter on the output. Still to see: a
  Windows host, music over minutes (drift, gaps), and macOS and Linux.
- RDP's microphone (since 2026-12-20). Seen from Windows against GNOME 50: with the option on,
  GNOME made a "Remoteaudio Source" and its default microphone; recording from it there opened
  this computer's default microphone (44.1 kHz, A-law) and a voice spoken here came out of the
  recording, its level following the microphone's second by second. Still to see: a Windows
  host, a call that lasts (drift, gaps), and macOS and Linux.
- RDP with Kerberos and through an RD Gateway (a session's Advanced). Seen from Ubuntu, Fedora and
  Windows 11 against Windows Server 2025, a domain controller with a gateway (2026-12-31): sign-in as
  user@domain and as DOMAIN\user, by NTLM, by Kerberos, by Kerberos alone (a member of Protected
  Users), through the gateway, and shared folders. A gateway whose
  certificate this computer doesn't trust is asked about first. Still to see: a clock out of step, a gateway account other than the desktop's (not offered
  yet), a connection kept for hours, and macOS.
- RDP's certificate checks (the desktop's TLS handshake, the RD Gateway's certificate): seen against
  xrdp 0.10 and Windows Server 2025 (2026-12-31). Still to see: GNOME, KRdp, and old Windows servers
  whose certificates are weaker than what is taken now (RSA under 2048 bits, SHA-1).
- RDP on the IronRDP of 2026-12-20 (connector 0.14, pdu 0.12, graphics 0.12). Seen from Windows
  against xrdp 0.9 (sign-in, picture, keys) and GNOME 50 on Fedora 44 with H.264 (picture, keys,
  the pointer). Still to see: a Windows host, RemoteFX progressive tiles through IronRDP's own
  tile executor (GNOME sent H.264 here), sound and the clipboard again, and macOS and Linux.
- RDP's frame rate against GNOME 50 mirroring a 2560 × 1600 screen into a 940 × 589 pane
  (2026-12-20, ping 7 to 14 ms): with glxgears at 60 frames a second on the shared screen, 26 a
  second came with H.264 (AVC444, VAAPI) and 27 with RemoteFX (`XTERMIUM_RDP_NO_H264=1`), a
  frame every 31 ms. The helper sent each one with nothing waiting (its trace, `frame to the
  window`), and the window drew it 13 ms later at the median: GNOME sends about 30 a second,
  and nothing here holds one back. (A first count of 2 to 4 a second was of a screen where
  hardly anything moved.) A key showed in 50 ms at the median. Still to see: a Windows host,
  which sends up to 60, and a pane as large as the screen.
- Ctrl+Alt+End as Ctrl+Alt+Del: seen against xrdp (XFCE's log-out dialog came up). Still to see:
  a Windows host's security screen, and the tab menu's item on a VNC desktop.
- The keyboard layout told to an RDP server (Windows only): that of the window with the keyboard.
  Not seen following a real Win+Space (test builds announce `XTERMIUM_RDP_LAYOUT`, a layout
  handle in hex such as `04080408`), nor xrdp with a layout changed while connected.
- Typing to xrdp (2026-12-29): a character the announced keymap lacks goes as its key (another
  script than Latin; with a non-Latin layout announced, ASCII too), the rest as the character.
  Seen in a test build against xrdp 0.10.1 with KDE, keys sent to the view as events. Still to
  see: real typing (AltGr above all, both as the right Alt and as Ctrl+Alt), a Linux or macOS
  client, US-International and Dvorak, an input method, and that neither a Windows host (NLA off
  too) nor GNOME is taken for xrdp. A paste by Shift+Insert or Ctrl+Shift+V is typed, so xrdp
  drops what its keymap lacks: paste such text with Ctrl+V or the program's Paste menu.
- Typing to FreeRDP's shadow server (2026-12-29): keys alone, pasted text as a US keyboard types it.
  Seen from the helper against 3.33.1 sharing a real KDE X11 desktop (Ubuntu 26.04) over TLS: English,
  Greek after Alt+Shift there, digits, symbols, a paste. Still to see: through the window with a real
  keyboard, and that server with NLA, where it can't be told from GNOME and drops what is typed.
- A desktop with both scripts needs both layouts on the xrdp server (`us,gr` in
  `/etc/xrdp/xrdp_keyboard.ini`): every rejoin loads only what that file maps the announced
  layout to.
- RDP at this screen's scaling: the numbers are checked by a test; no screen scaled above 100%
  and no server that honours it (Windows) were at hand.
- A shared folder (RDP drive redirection): seen from Windows against xrdp 0.9 with FUSE: reading,
  writing, a new folder, a rename, and a 20 MB file with the same checksum on both sides, at
  330 kB/s over Wi-Fi. Still to see: a Windows host (Explorer, large copies, a watched folder),
  and sharing from macOS and Linux, where another backend serves it.
- VNC's speed (since 2026-12-19). Measured with `vnc_live` (src/vnc.rs) against TigerVNC's Xvnc
  1.16 on a laptop over Wi-Fi (ping 22 ms at best, 223 ms at worst): the first 2560 × 1600
  picture in 0.2 s (16.2 s before), a 2.7 MB burst of scrolling text caught up with in 0.5 to
  0.9 s (46 to 85 s before) at 50 to 80 frames a second, a key shown in 21 ms at the median,
  which is that link's own delay; the worst key took 110 to 300 ms, the link's spikes. Still to
  see: a wired link (where the client's own share would show), a desktop playing video, and a
  server that answers one update request at a time slowly (a BMC).
- VNC to a real desktop with the new session loop: TigerVNC's `w0vncserver` sharing GNOME 50
  on Wayland was connected to once with the old loop (picture seen); every new connection
  waits for a click at that screen, so it wasn't repeated.
- Files on a VNC desktop (2026-12-29). Seen from Windows against TigerVNC's x0vncserver 1.15 sharing a KDE X11
  screen, with the drop and the clipboard's answer made up: uploaded to ~/Desktop with the panel closed or
  showing another folder, a name that was taken asked about, a cancelled sign-in asked again at the next drop,
  the same files pasted twice going up once. Still to see: a real drag from Explorer, Finder and a Linux file
  manager, a real copied file, a desktop folder of another name, and the panel hidden during a sign-in that asks
  nothing.
- A VNC server that shares a real monitor (x0vncserver) switches it to its nearest mode when asked for the pane's
  size: seen given back 0.3 s later, and left alone after. Still to see again since: a virtual desktop (Xvnc),
  which should go on following the pane.
- VNC's motion (2026-12-29): the window drew 63 frames a second of a 1500 x 820 animation at 1920 x 1080 on a wired
  network, 64 of a small one also with 150 ms of delay added: what x0vncserver sends at most.
- VNC through the page: mouse buttons, the wheel, a drag and Shift+Insert's typed paste (keys,
  pointer moves, resizing and the clipboard were seen; the rest went through the backend only).
- VNC's Mac sign-in (Apple Remote Desktop, with the session's or a shared login's user): compiled and covered by
  the library's tests, never run against a Mac. A Mac that offers it gets the login's password
  as the account's: a login holding the VNC password instead fails there.
- VNC over TLS: seen with X509Vnc against Xvnc 1.16 and a self-signed certificate (trust, reject,
  a changed certificate, the password inside TLS). Still to see: X509Plain (a user and
  password), X509None, QEMU and libvirt, and TLS through a login's SSH gateway.
- VNC's JPEG option on what it is for: photos or video over a slow link. On scrolling text it
  took 2.7 times the bytes of the default (8.2 MiB against 3.0 MiB), and TigerVNC went on
  sending the same areas again exactly for 6 to 8 seconds; a photo looked right.
- A VNC tab shared in a ring through a reconnect (the viewers should keep their picture), and a
  view-only one shared with a guest given control.
- VNC on macOS and Linux, and against servers other than TigerVNC (RealVNC, UltraVNC,
  x11vnc, wayvnc, a BMC's).
- Broadcast's ticks with a BMC console among the tabs: an unticked one gets no keys and leaves
  the tiles. Seen with local shells and with an RDP tab to the xrdp container on 2026-11-14 (a
  key typed in a shell reached the desktop only while its tab was ticked); text typed in a
  terminal didn't show in that desktop's field, which a real Windows host should be tried for.

## SSH certificates and security keys

Certificates (valid, expired, early, wrong login, unknown authority, a server's) and security keys
held by an agent were seen working against a real OpenSSH 10.0 server on 2026-12-14, the security
key being OpenSSH's software one (`sk-dummy.so`). Still to see:

- A real security key signing directly on Windows (`id_ed25519_sk`, `id_ecdsa_sk`): the touch, the
  PIN of a key made with `-O verify-required`, and the dialog coming over the right window, a
  detached one too. Windows 11 build 26300 kept its dialog up after a cancel and past its timeout,
  with no key plugged in: how other builds do, and whether it takes the key back after that.
- A real security key through the Windows OpenSSH agent, Pageant, and ssh-agent on Linux and macOS.
- A certificate in Pageant.
- A tunnel or a tab reconnecting by itself with a security key: one question for each drop.

## Local file tabs

Seen working on Windows 11 over the webview's DevTools: opening a saved Local file session,
typing, Ctrl+S (CRLF and UTF-8 kept byte for byte), a change on disk reloaded when nothing was
typed and asked about when something was, and the question on closing with unsaved changes.
Still to see:

- The file picker for a session with no path or a missing file, and Save as (the system's
  dialogs can't be driven from the test rig).
- UTF-16 and UTF-8-with-mark files in the app (unit-tested only), a file over 5 MB, a file that
  isn't text.
- A server's file (Edit in the file panel): seen over SFTP against a throwaway SSH server on this
  computer (open, save, the reload after a change on the server). Not seen: SMB (an RDP tab's
  shared folders), the conflict note for a server's file, the source tab closed or its
  connection lost while editing, a real server.
- A saved File session on a server: seen opening its SSH session first and reading the file over
  it (throwaway server). Not seen: the session's tab closed while editing (saving is refused),
  the tabs restored at the next start, a server that is an RDP or VNC session.
- Find in an editor tab, and the file browser's Refresh and Upload entries: seen in the app; the
  upload itself wasn't run from the new button (the system's picker can't be driven from the rig).
- The file browser's SFTP / SMB switch: seen on an SSH tab against the throwaway server (to SMB
  shows the sign-in, back to SFTP lists again). Not seen: SMB actually connecting from an SSH tab,
  SFTP from an RDP tab (an SSH connection of the panel's own to the desktop's host), the
  session's File transfer setting at Off or set the other way, an old RDP session's "no shared
  folders" carried over to Off.
- macOS and Linux.
- Closing a window with unsaved editor tabs: seen asking, and Save all and close writing the file
  and closing (the only window, so xtermium quit). Not seen: the tray's Exit, several windows,
  Close without saving, a save that fails, an unsaved tab refused a move to another window.
- A shared editor tab is read by the ring until the owner gives one guest control, as with a
  shared desktop (`may_drive`; the guest's own app refuses to send before that too). Unit-tested
  rule; seen in the app with a faked ring event: the owner's bar with the ask, Give control and
  Not now, then "has control" and Take control. Never run in a ring: the guest's read-only
  text and its Ask for control button, the text arriving at the owner's tab.
- Known gaps: a server's file is limited to 1 MB and isn't reopened with the tabs unless it is a
  saved File session; two people typing in a shared editor tab at once overwrite each other; no
  undo across a reload; no line numbers or syntax colours.

## Editor options (the … menu of an editor tab)

Word wrap, tab size, indent guides, whitespace marks and scrolling past the end. Seen working on
Windows 11 (WebView2) over DevTools: the layers' rows against the field's own layout in many
cases (long words, trailing spaces, tabs, CJK, emoji, Arabic and Hebrew), after a resize, a zoom,
a tab size change and a scrollbar coming; both themes; a second window following a change; the
settings kept over a restart. Still to see:

- WebKit on macOS and Linux (WebKitGTK): whether the field and the drawn rows break lines at the
  same places with trailing spaces at a wrap point, emoji (ZWJ sequences), CJK and long words
  with no space (`overflow-wrap: break-word`), and with a tab at a wrap point. The rows are
  counted by the browser in a hidden element, so a difference would show as colours, numbers or
  marks sitting on the wrong row.
- Overlay scrollbars (macOS): the wrap width is the field's width minus its scrollbar; with an
  overlay scrollbar that is the whole width, and nothing should shift when it shows.
- The room at the end of a textarea for Scroll past end: WebView2 counts the bottom padding in
  the scrollable height; WebKit may not, and the last line then doesn't reach the top.
- Guides and marks at fractional scales (Settings › Appearance zoom, a 125% or 150% display):
  the rows were seen aligned at 80%, 125% and 160% on Windows; the marks are gradients and the guides one-pixel
  elements, which may blur on other systems.
- Find's centring of a match in a wrapped line, and the caret staying in view while typing with
  Scroll past end on: seen on Windows; WebKit scrolls a textarea to the caret by its own rules.
- The keyboard after the menu closes: it goes back to the "…" button; not seen on macOS (focus
  after a click on a button there) or with a screen reader.
- An editor tab shared in a Terminal Co-op ring: the "…" button is in the shared tab's bar (the
  guest sees their own options), but no ring has carried one.
- A server's file: the button is in its bar (the same code as a file here), not opened over a
  real server.
- A very long file with wrap on near the 1 MB limit on slow computers: typing measured about
  25 ms slower than with wrap off on a 750 KB file of short lines on this one.

## Preview of HTML and Markdown (the Text and Preview buttons of an editor tab)

Seen working on Windows 11 (WebView2) over DevTools, with a server on this computer that records
every request and connection (`scripts/preview-hostile.mjs` is the page it was tried with; a copy
served over `https://127.0.0.1` is the one that gets past the app's own content policy, which
lets `https:` pictures through): a hostile HTML file and a Markdown file holding the same page see
no request and no connection on first show, after an edit, on a theme change and on clicks (left,
Ctrl, Shift, middle, double, Enter on a focused link); the same page uncleaned in a frame with
only the sandbox is caught reaching out (41 connections), so "none" means something. A link asks
first with its address written out; the backend refuses every other address and file
(`scripts/preview-dom.test.mjs` runs the cleaning for real in a headless Edge or Chrome). Light
and dark, Arabic, a narrow pane, corner radius 0 and 21, a second window, going back to the text
with the caret, the selection, the scroll place and the undo history as they were, a file changed
on disk while previewed, the 2 MB limit and the setting after a restart. Still to see:

- WebKit on macOS and Linux (WebKitGTK): the same check, with the recorder and the hostile page.
  The frame's safety rests on three layers (the cleaning, the frame's own policy, the sandbox);
  what WebKit does with `srcdoc`, a policy in a `meta`, `allow-same-origin` and constructable
  style sheets (without them every style is left out and counted) is untried. Run
  `node scripts/preview-dom.test.mjs` with Chrome there too, then open
  `scripts/preview-hostile.mjs`'s page in the app and watch the recorder.
- Whether the frame's page keeps the keyboard from the app on WebKit: Ctrl+Shift+P and Ctrl+Shift+F
  heard from inside the page, Ctrl+S saving, Tab leaving the frame. Seen on Windows only.
- A tab shared in a Terminal Co-op ring: the guest's Text and Preview buttons and the page
  following the owner's text (no Open in browser there); no ring has carried one.
- A server's file: Preview and no Open in browser (the same code as a file here); not opened over
  a real server.
- Open in browser itself: the call and its arguments were seen (the answer faked, so the owner's
  browser stayed shut), and the backend's refusals (`evil.bat`, `page.html.exe`,
  `page.html:stream`, a folder, a network path, a link to a program) were run for real. Seen
  once opening a page in the default browser by accident on Windows; not seen on macOS and Linux,
  where "the system's browser" is whatever opens `.html` there (`xdg-open`, `open`).
- Fonts: the frame can't use the app's own web fonts (a policy without fonts), so Markdown's
  code is in the system's mono there (Cascadia or Consolas), not JetBrains Mono.
- Inline `<svg>` and `<math>` in a page are left out (counted), forms' controls too (a task list's
  boxes stay, unchangeable). A page built by its scripts looks empty or half done.
- A file that would freeze the reading is refused with the reason ("nested too deeply", "too many
  elements", "too many table cells", "takes too long", "too long"), shown in the pane with Text
  staying. The page is read into an inert document a piece at a time and given up past 100 open
  elements, 60,000 elements, depths added up over 1,000,000 (refused as "too many elements", not "nested too deeply": 50,000 elements 20 down; a line of text lays out against every
  box round it: 50,000 line breaks in 100 nested `<sup>` took 6.5 s, `<big>` and `vertical-align`
  the same), spans over 1,000,000 (a cell costs `colspan × rowspan − 1`, so a plain table is bound by
  its elements alone), 16 tables inside tables or half a second, reading the page's styles
  included (the scan for styles too; `BOUNDS` in `ui/lib/preview.ts`); Markdown nesting more than 100 blocks is refused in
  the backend. A `<style>` is written `<x-style>` (its text as text, up to its real end tag, or the
  `</svg` that comes first, as a browser ends one in an svg) before the page is read, so no style
  element exists until `cssDepth` has looked at its text. `shield` follows the browser on where
  comments end (`<!-->`, `<!--->`, `--!>`) and runs in one pass (`"<style ".repeat(20000)` took 3.3 s
  and takes 30 ms). Not followed: an svg whose style has no end tag and that a `<p>` or `<div>`
  cuts off instead of `</svg>` takes the rest of the page as its style; a `<style>` inside a
  quoted attribute value or an unfinished tag is read as a style; and MathML's. `cssDepth` counts
  so that being wrong can only mean too deep (a closer only where it plainly is one; a cut string,
  an open comment, an odd unquoted `url(`, or a backslash before a line end leaves the sheet out).
  An escape outside a string is read as the parser reads it, so pages saved from Word
  (`mso-level-text:\F0B7`) and Tailwind pages (`.sm\:flex`) keep their formatting; only a `(`
  met while an escape is in the name before it (`u\rl(`) leaves the sheet out. A sheet nesting
  more than 32 levels is left out, counted, because it crashes the renderer (and the window) in
  Chromium. Spans are clamped to 50; `<li value>` is kept on the first 100 items (20,000 took 16 s);
  columns, zoom, filters, layers of their own, sticky, long lists of shadows and grids with hundreds
  of tracks are left out.
- Pictures in the page: a raster picture is shown only when its size was read from its own bytes and
  fits (25 million pixels one, 100 million together). Read: PNG, GIF (the screen and every frame),
  JPEG (past fill bytes and any header length), WebP and BMP, from strict base64 only. Left out and
  counted: percent-escaped or otherwise odd base64, AVIF, ICO, and a header that isn't whole. An SVG
  is shown unless it has a `<use>` (any prefix) or declares an entity, or its text isn't plainly read
  (UTF-16, another character set named): `<use>` inside `<use>` is a tree the page's own thread
  builds (six levels of ten copies held the renderer for over 40 s, five took 3.5 s), and so is one whose `<style>` nests deeper than a page's sheets may (60,000 levels crashed the renderer; the style is read as XML spells it: CDATA, a prefix, comments, character references; one that can't be read plainly goes too; `style=""` attributes and `@import` were tried and cost nothing); blurs,
  turbulence, patterns 8 deep, a dash of 0.0001 and a width of 1,000,000 were painted without the
  page noticing. Sprites that use `<use>` lose their picture.
- Tests: `scripts/preview-shapes.mjs` has 72 pages, honest ones (a README, a man page, a table
  of 1,000 by 10, a spreadsheet of 5,000 rows, a table of 20,000 cells, a generated API page, 58,000
  list items) that are shown whole, the worst that fit the limits, and short style sheets as Word,
  Tailwind, Font Awesome and Bootstrap write them; `scripts/preview-dom.test.mjs` runs them all in
  a browser (about 22 s), checks `cssDepth` against the browser's own nesting on 150,000 small random
  sheets (every shape an escape takes among them), the text of 10,000 small random pages against
  the browser's own reading, an honest page's pictures (PNG, JPEG with 130 KB of EXIF, WebP, GIF,
  SVG), and a browser that stops answering fails it. Seen on Windows (debug build): the worst the
  app stalled, over the pages of `preview-shapes.mjs` that are shown, was 0.65 s (90 nested
  `vertical-align` spans with 10,500 line breaks), then 0.49 s (100 `<li value>` on a list of
  55,000) and 0.41 s (floats, flex); 20,000 `<li value>`, 58,000 plain cells, 19,000 cells of 50
  columns and the repeated `<style ` took 0.36 s, 0.16 s, 0.15 s and 0.03 s, and 2 MB of comments
  is refused as too slow after 0.6 s. The nested-style pages crash the renderer without the guard
  (control run, and the exact `<style>p{b:url(x/*);a{\}…` page). Not measured on a slow computer
  or WebKit, whose parser may be quadratic elsewhere.
- If a window's renderer dies while a page is drawn, the file opens as text next time with
  "The preview of this file didn't finish last time…", and Preview must be pressed (the backend
  keeps a note per file in `preview-drawing.xtm`, set before the page is read, renewed twice a
  second while it is drawn, and cleared once the page is up, its pictures decoded and two frames
  painted: `Drawing` in `src/preview.rs`). Quitting in the ordinary way takes away the notes of
  windows that were heard from in the last 1.5 s (a crashed window's note is kept); seen: quitting
  mid-draw left no note, and a crash left one (the app process stays up with a window that no longer
  answers: nothing recovers it, there is no handler for a dead renderer). Not seen: several
  windows drawing one file at once, a Co-op guest's tab (its key is the ring's tab and its name), a
  profile switch, closing one window of several mid-draw (its note goes stale after 20 s), the
  system ending the session.

## File transfer tabs

Seen working on Windows 11 over the webview's DevTools: a File transfer session over SFTP
(against a throwaway SSH server), over S3 (against a local Garage server, over `http://`, path
style) and over FTP (against a local vsftpd, unencrypted and with explicit TLS on a self-signed
certificate); the two columns, the copies between them, Stop, Replace and Keep both, the bin on
this computer, the Transfers list; the palette's `sftp://` and `ftp://` addresses (each to its
listing, `ftp://` through its question about unencrypted FTP) and `s3://` up to the key ID and the
secret key questions (cancelled there: no server on the internet); an assistant's `open` with
each, its question, `files` and `file_read` on the server's column through the test copy's own
command line and MCP port. Still to see:

- The bins on macOS and Linux (`trash` on the Trash folder and the freedesktop one): not compiled
  here. On macOS the tests of the bin leave their items in the real Trash, because the crate
  can't list it there.
- macOS and Linux as a whole: the two columns, the drives list (Windows only), the delete that
  is refused where the system has no bin (a network drive, some mounts).
- A real UNC share (`\\nas\share`) in the left column, listed and copied, and a slow mapped
  drive while the drives are listed.
- A drop of files from the desktop onto a column (the rig can't make one).
- A real AWS bucket, Cloudflare R2 and MinIO: the signature, `eu-west-1` and the other regions,
  the 16 MB multipart upload and an aborted one, a copy over 5 GB, the clock-is-off message, a
  key's first run with Remember ticked and the access key ID question. Host-style addresses
  (`bucket.s3.amazonaws.com`) and https on a real S3 server (rustls) are only unit-tested.
- An FTP server on the internet, a Windows one (IIS: the DOS-style list is only parsed from
  samples), ProFTPD and Pure-FTPd (their links), a certificate the system vouches for, a server
  that insists on TLS 1.3 only, names that aren't UTF-8, and the trusted fingerprints kept
  between two computers (`Known` sync).
- The question before unencrypted FTP (`ftp://host` from the palette, a session set to None) and its
  answer remembered for that host: seen against local test servers only.
- Assistants on a File transfer tab: seen through the test copy's command line and MCP port, over
  SFTP; not with a real assistant, S3 or FTP, nor an upload or a download.
- An `s3://` tab reopened with your tabs (`sftp://` and `ftp://` ones come back with the app
  and ask for their password again, as an SSH address tab does), and an address tab kept as a
  session (only `session_save` does that today, as for an SSH address).
- The session editor keeping what was typed across the three ways (SFTP, S3, FTP).
- A File transfer tab moved to a window of its own, reopened with your tabs, and a tab that was
  open from an address saved as a session, on a second computer.
- The two tests that start a real Tauri app (the Files tab's end-to-end ones) need a display on
  Linux (GTK): they are built on Windows and Linux only, and nothing runs them on Linux here.

Seen in the app on Windows after the final review (FTP against pyftpdlib, throttled): a copy of a 40 MB
file inside one column (down to a file in the temp folder and up again, the row counting both, Stop in
either half leaving nothing there or on the server); closing a tab, connecting it again and quitting
while a transfer runs (also for a tab in its own window: closed from its menu, from Tasks and by quitting, Enter on Let it finish; the window's own close puts it back unasked), and while one is written over a file (the question, Enter on Let it finish, Stop
anyway cleaning up, the queued delete never starting); a tab moved to its own window and back with a
transfer running; a right-click there (the list's menu) and Ctrl+right-click (the window's); Try again
on a server that was down; a rename of case alone on this computer and on FTP; a long session name
in the narrow switch cut with an ellipsis. Not seen: closing with SFTP, S3 or SMB jobs running
(unit-tested through one shared path); quitting with several windows; a hidden column's list losing its
scroll place where the web view resets it (not reproduced on WebView2; macOS and Linux unchecked);
the question about a password left open when its tab is closed (it stays for the seconds a closed tab
can be reopened, then goes); a rename of case alone on a server that tells the cases apart; a copy
inside one SMB share or between two, whose one connection was reasoned about, not run.

## Round of every feature on eight machines, 2026-12-31

Windows 11, Ubuntu (GNOME), Fedora (KDE), Mint (Cinnamon) and Debian (i3) against a Linux server and a Windows
Server domain, and against each other: SSH, SFTP and the desktop each of them shares. What it changed has been
seen there, except:

- macOS: website tabs (a link to a new tab, a page that fails, a download's place), the shared folder of an RDP
  session, the opening question about old encryption.
- Old encryption (SHA-1 key exchange) against a real switch or appliance; seen against an OpenSSH server limited to it, 3DES and DSA keys
  only in a test.
- VNC: Cyrillic and Central European letters typed on a real server (Greek was), and a dropped link noticed with macOS
  Screen Sharing, QEMU and krfb, which have to answer a request for one pixel (TigerVNC and x11vnc do).
- A moving background on 30 Hz and 144 Hz screens.
- A tunnel whose network goes while it logs in again.
- An edit saved in the moment a sync that also takes the account's files goes up.
- The translations of the texts it added, which are machine-made.
- Not run in it: serial ports, BMC consoles, sound and microphone, Windows Hello, 150% scaling with several monitors.

## Seal (2027-01-01)

Crashes and full disks at every step of turning it on and off, of a new data key and of a new password, an older
version in between, and every writer while sealed are tests (`src/seal.rs`, `sealing_takes_everything_and_gives_it_back`).
Not run:

- On macOS and Linux: the real credential stores (an entry that asks before it is deleted, a keyring that is locked as Seal
  is turned on).
- A real sleep. Windows tells xtermium just before it, and waits up to 2 seconds while it seals (`lock::before_sleep`; only
  what it then does is tested). On macOS and Linux nothing listens for it: xtermium seals within 10 seconds of waking, so
  what was written to the disk for the sleep is as it was while open. Settings says so there.
- A folder on a drive that is taken out while xtermium is locked, and put back (its files gone one by one are tested).
- Known limit: memory was searched after sealing (Ubuntu and Windows 11, 2027-01-01). A saved password that came from
  the disk is in none of xtermium's processes. One typed since the last start can still be in the webview's, which wipes
  nothing it frees, and on Linux in the main process once. Hosts' addresses are found in both. Restarting xtermium
  clears them.
- A ring, a send, a BMC console and an FTP or S3 transfer that go on for hours while sealed, and a tunnel and a
  VNC desktop that drop meanwhile.
- An older xtermium on a sealed folder (it asks for the recovery passphrase), then this one again.
- Turning Seal off on a computer without a credential store, where Settings then asks for the recovery passphrase.
- An SSH connection that drops while sealed and comes back after (a telnet one was), and a sync that sealing ended.
- The translations of its texts, which are machine-made, and the lock screen read by a screen reader.

Seen in the running app on Windows, in a folder of its own: turning Seal on and off in Settings, a wrong password, the lock
screen locked, sealed and sealed at the start, opening with the password and with the passphrase, starting over, two windows
and a tab in its own window, a half-filled session form that is still there after, a setting changed in the moment it
locked, a dropped telnet tab that waited, and the command line meanwhile (a local shell opened, a saved session refused).

## Bug hunt of 2026-12-26

About 60 fixes, most with a test of their own. Seen in the app on Windows: a sync that meets an edit asks, the cloud copy
keeps a restore point, damaged files are kept and said, a login with a one-time code, the file list during a flood
of output, files written over SFTP to OpenSSH (permissions and links kept), hidden terminals' processor use. Not run:

- In a real ring: a kick, Watch only and End the ring while the sync server is away; a computer locked while it's
  reached; Ctrl held by a guest who loses control (RDP, a website, a Supermicro console).
- A remote desktop playing video in a hidden tab, and an RDP tab closed while its gateway connects.
- A shader through a graphics driver restart, and behind the lock screen.
- A real serial console: a long paste, then Enter. A remote tunnel after a network change.
- A window's page that crashes and loads again: its old tabs should end, those in windows of their own stay.
- Replacing a server's file: seen against OpenSSH on Debian (its access list, hard links, mode and owner stay, and a cut
  connection leaves the old text). Not on a server with SELinux, nor on BSD, macOS or a NAS.
- Quitting with unsaved files in two windows, and Escape in the second one's question.
- A one-time-code question in another language than English: the password is sent to it first.

## Audit of 2026-12-20

Fixes from a review of the newest code; what was seen and what wasn't.

- Seen in the app (Windows): in an editor tab Tab types a tab and Esc then Tab leaves the text,
  Ctrl+S clears the unsaved mark and writes the file, the tab's close button is named after its
  tab; a terminal's find counts matches whatever their case; a logged tab wears the sheet mark;
  the tab menu's colour swatches say which is on.
- Not run: text typed while a slow save is on its way staying unsaved; a quit answered in one
  window and called off in another; Install update refused with unsaved files; a second window's
  editor tabs forgotten when it closes; a ring guest's typing not being put back by a late echo;
  the limit of 400 messages a second per guest and of 64 lines per wheel turn; a ring message
  or an MCP request whose length says more than is sent.
- Not run, and needing Linux or macOS (a file's mode kept on upload and download over SFTP was seen on Linux, 2026-12-28):
  a pipe or a device refused by the editor; a download's name keeping `:` and `\`; `~` in a
  log's path; two sessions whose names differ by case on a Mac; Enter committing an input
  method's text in a terminal without running the line.
- Reported, not changed (the owner's call): settings and open tabs are written on the main
  thread; a shared editor tab resends its whole text on each change.
- Removed after it (the owner's call, 2026-12-20): the code that read data of builds before
  0.11 (plain files, the OS config folder, passwords in the OS keychain, logins, tunnels,
  snippets and layouts kept per workspace, retired agent tools, old setting names). Not run
  against such data: it is no longer read.

## Logging and screenshots

- Seen in the app (2026-12-20, Windows, a local shell): Start and Stop logging from the tab
  menu, the tab's dot, the log's text with an echoed `Password:` line left out, a session opened
  with logging on by default, a terminal's screenshot, and both written sealed (`.xtm`) with the
  two switches on.
- Seen in the app (2026-12-20, Windows, a local shell): a log with a GitHub token, `NAME=value`
  secrets, a bearer token, a password in an address, the rows of a private key's block and two
  of the person's own patterns left out, a commit id kept; the Settings field with its error
  line for a broken pattern. Not run: each vendor's real token, a flood's speed with the rules on.
- Seen in the app (2026-12-20): a log file named `{host}/{session}.log`, added to by a second
  tab and started again with the switch off; an encrypted one growing by a second tab's output;
  Save the screen and scrollback… in the tab menu (not its Save dialog).
- Seen in the app (2026-12-20): two tabs of one session with the log file `{host}/{session}.log`
  wrote `local.log` and `local (2).log`.
- Not run: a session's own log file, an absolute path, the line a tab shows when its log file
  can't be made, two xtermiums with different data folders writing one absolute path (nothing
  guards that).
- Not run: Decrypt a log or screenshot… (system pickers; the unsealing is unit-tested), a saved
  session's Logging set to On or Off, a screenshot of a remote desktop, a website or a BMC
  console from the tab menu (the same picture the `screenshot` tool takes), a GPU terminal's
  screenshot on macOS and Linux, a log sealed while xtermium is locked.

## Tabs and workspaces

- The Dynamic layout, seen on Windows with local shells (2026-12-26). Not seen: SSH, desktops and websites split by it, a
  pinned tab in it, two workspaces that keep their tabs apart, the plus and minus keys of keyboards other than US,
  macOS and Linux.

- "Only this workspace's tabs" with a website or BMC console tab open in the workspace left
  behind: its native view must go out of sight with the tab and come back with it (seen with
  local shells only, 2026-11-14).
- Ids on two syncing computers updated from a version before ids: each gives the same ids to
  the same store, so the first sync after the update should ask nothing (unit-tested: two
  copies of one store come out identical; not run against the sync server with two devices).
- Handoffs between agents: seen on Windows between Claude Code and Codex both ways, and handed to
  omp, which had no working login there, so not what it makes of one. Not on macOS or Linux, nor
  from WSL or an assistant on the network.
- An AI agent session on the computer that reported "not a valid Win32 application": here a
  PATH entry in quotes holding npm's `claude` and `claude.cmd` reproduced the lookup and the
  fix was seen working (2026-11-14), but what that computer's PATH holds isn't known.
- The trust prompt for a BMC's certificate: Enter trusts, and the fingerprint is set in the
  mono (seen with an SSH host key and an RDP server's key).

## Windows of its own, look and updates

Seen working on Windows 11 over the webview's DevTools. Still to see:

- Several windows on macOS and Linux, and with a Terminal Co-op ring running.
- Border colour and opacity, the ring styles of Broadcast focus and the layout after a split ends (since 2026-12-28):
  seen on Windows with local shells. Not seen: macOS and Linux, faded borders at Spacing 0 with the Transparent window
  effect (a line two panels share may look stronger), and a website or BMC console keeping clear of the ring at a
  Spacing under 3 (Web.svelte `place`).
- Corner radius and Spacing at 0 and 21 on macOS and Linux (the system's own window corners).
- xtermium updating itself: check, download and signature were seen working against a local server,
  with good, changed and mislabelled files. Putting the new version in place was seen on Linux on
  2026-12-26 (Ubuntu 24.04 in a container): the AppImage found the published nightly, checked it, replaced
  itself with the very file and started again. The same day the Windows setup and MSI each went from an older
  build to the published nightly on GitHub's Windows machines, and xtermium came back by itself in the same
  profile. Not run: the macOS app.
- The package manager's command in Settings › About on a Scoop, Chocolatey, Homebrew and AUR copy
  (the detection is unit-tested only).
- The interface as reworked on 2026-12-19 and 20 (tabs and groups, solid dialogs, the two-cell
  start screen with Recent, Settings' compact pages, previews, search and pages on long lists),
  seen on the dark theme at 1280 by 800, and the start screen stacked (2026-12-26). Not seen: the light
  theme, Settings' pages one to a row (under 987px), a display scaled above
  100%, right to left.
- Shaders moving with sound: the hit detector is unit-tested with made-up drums; real music
  hasn't been played through it.
- The interface text translated on 2026-12-20 (435 lines in each of the 12 languages) and the
  Handoffs text on 2026-12-26 (25 lines) was
  machine-translated and checked only for its placeholders: no native speaker has read it.

## Automation

- `run … --until` and `--wait` in an SSH tab right after `clear` (checked in a local cmd.exe
  tab on Windows).
- `files`, `upload` and `download` against a real OpenSSH server, on an RDP tab's shares (SMB)
  and on a VNC tab (checked on an SSH tab to a throwaway asyncssh server on Windows).
- `focus` and `reconnect` on RDP, VNC, website and BMC console tabs (checked on local shell
  tabs).
- `run` with `tabs` over real SSH hosts (checked on two local shells).
- The rules for assistants (Settings › MCP, a session's AI assistants): checked with a script and the
  command line on SSH, website and shell tabs on Windows. Not yet on RDP, VNC and BMC console tabs,
  through an SSH gateway, or on macOS and Linux.
- Real assistants waiting for an answer: whether Claude Code, Codex, Gemini CLI, Copilot CLI, opencode
  and VS Code each wait the full 2 minutes, and show their name in the question and in the activity
  record (it comes from the session id they send back).
- The question while xtermium isn't in front: the taskbar or Dock asking for attention, and the
  desktop notification (Settings › General).
- An assistant reading the answers' new shape (compact JSON, then the terminal's text) and the
  tools' read-only and destructive marks: checked with a script, not yet with Claude Code, Codex
  or another client.

## Container sessions

Docker, Podman (and Docker in a Swarm) and Kubernetes places, their shells and logs, pins and the `containers` and
`container` tools. Seen working: Docker 29 on this Windows computer, a Podman and a two-node Swarm in throwaway
containers, a k3s cluster (v1.36, one node) in a throwaway container, and a stand-in SSH server running Docker
commands (2026-12-26 and 2026-12-27).

- A real server: Docker, Podman, Swarm and Kubernetes places over a real OpenSSH server with its own shell and
  login files (checked over an asyncssh stand-in for Docker only), a server's own `PATH` where `docker` or `kubectl`
  lives in `/usr/local/bin`, a server whose shell isn't POSIX, and a jump host or gateway in front of it.
- The signal that ends a program that took too long (a list or an action, 20 seconds): OpenSSH 7.9 and later pass
  the KILL on, an older server ends it at its next write. Only the local side (ending a `.cmd` shim's child) was run.
- The Unix side of the local runner: `setsid`, TERM then KILL, a `sudo` in front of the program ending with it. The
  `sh` flavours of the test programs never ran here (Windows), and no macOS or Linux computer was used for any of
  the containers, nor for Kubernetes (`kubectl` from Homebrew or `~/.local/bin` found through the login shell's
  environment).
- Podman on Windows and macOS (a client that always goes to a machine: `podman machine`): `ServiceIsRemote` being
  true there, the default connection named and passed, a connection with a remote `ssh://` address, and a Linux Podman
  reached by `CONTAINER_HOST` alone (listed and acted on with nothing passed, checked against a fake program only).
  Rootless Podman on a server, `sudo podman`, and a paused Podman container.
- A Swarm of several real nodes: a task on another node (its words), two nodes of one host name, a manager stepping
  down while the list is open.
- `nerdctl` and OpenShift's `oc` as the session's program, and `sudo docker` with NOPASSWD.
- A real cluster whose `kubectl` signs in through a plugin (EKS, GKE, AKS, an OIDC login that opens a browser: the 20
  seconds a list is given, and the words when it waited), a cluster behind a proxy or a VPN, a kubeconfig of several
  files (`KUBECONFIG` with a path list), and a `kubectl` older than the `jsonpath` of the list (filters in
  `ownerReferences[?(@.controller==true)]`, long supported). Seen: one cluster, a Deployment of two, a StatefulSet, a
  DaemonSet, a Job that ended, a pod of two containers, one crash-looping, one that can't be scheduled, an image that
  can't be pulled, an init container, a pod being deleted; a context that may list one namespace only (the program's
  words, then typing the namespace); a rollout under a pinned Deployment; a Deployment scaled to none.
- A big cluster: 2,000 pods in one namespace listed in 0.65 s, but they were pods the scheduler never placed (about
  90 bytes each in the list; a running pod is about 340). Not seen: 2,000 running pods, a server with a slow link,
  and the list row count past 2,000 in the page's own memory while polling for hours.
- Kubernetes names read from the list: a pod whose name `kubectl` prints with other characters than lower case
  letters, digits, `-` and `.` (the API doesn't allow one); a pod owned by a custom resource (shown as its own owner,
  no restart).
- `describe` of other kubectl versions: its layout is read by shape and hides what it can't place, so a version that
  prints a section differently hides more, never less. Seen only on kubectl 1.36.
- A pod that has an ephemeral (debug) container: its shell and logs are offered, never tried here.
- Windows containers (`docker exec` into a Windows container's `bash`, then `sh`): not tried.
- A screen reader on the list, its menus, the container question and the restart question.
- What a screen reader says of an action ("Stopping web…", then "Stopped web."), and that the keyboard stays on the list
  after Start from the menu: seen as the live region's text and the focused element over the DevTools protocol only. The
  list is one tab stop plus the buttons of the row the keyboard is on (rows with buttons inside `role="option"` stay as
  they are: no screen reader here to prove another pattern).
- An Enter held down on a row opens one shell: proved with repeated key events from the DevTools protocol and a unit
  test, not with a real keyboard's repeat.
- An assistant's `session_save` of a place with its own program: asked once, "This time" only, the program on a line of
  its own, seen over raw MCP calls against a throwaway test exe (English and Arabic). Not seen with a real assistant
  client, nor through `workspace_sync`, nor with a place on a server.
- A place's tab after its SSH session was edited to another server: a tool's call opens a tab of its own (unit test);
  the page's own questions name the server the tab runs on. Not run against two real servers.
- Two computers doing the same workspace sync end with the same ids for what came new: a unit test, not two computers.
- The list at a narrow pane was not looked at again after the last changes (the markup that changed adds no width).
- A place's window hidden to the tray while its list polls; a place in a window of its own opening a shell in the main
  window (seen with a Docker place, not a Kubernetes one).
- Terminal Co-op sharing a shell or logs tab of a container; broadcast into several pods at once.
- Settings › Appearance's "Spacing" at 0 and a display scaled above 100% for the list and its dialogs.
- Every container string is machine-translated in the 12 languages, and the Arabic list was seen only on the
  Kubernetes place's own page; no native speaker has read any of it.
- An SSH session to the API server's own host doesn't get the rule of a Kubernetes session nobody has opened yet: the
  guard never starts a program, so a cluster's address is known only after its place's tab has listed (or a tool's call
  read it). Until then a Kubernetes place takes the strictest rule of any session, and a saved Kubernetes session whose
  address isn't known holds its rule for every Kubernetes place, but not for a host that isn't one.
- A pod's Details through a real cluster with a failing probe and an environment value of several lines were seen on
  k3s 1.36 only; events that a restricted account may not read say so and still show the pod (a fake program, not a
  real refusal).
- After a kubeconfig is edited outside xtermium, the address the guard holds for another saved place can be up to 5 minutes
  old (a place that names no context, 30 seconds, refreshed at every list of its open tab); a tool's own call always reads
  the address of the context it uses afresh. Seen only against fake programs and one k3s cluster.

