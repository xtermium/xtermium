# Not yet tested

What has shipped (on `main`, in the nightly or a release) but hasn't been seen working on
real hardware or a real setup yet. Automated tests pass for all of it; what's missing is a
person, a second account or a system we don't have at hand. If you can check an item, say how
it went in an issue or a pull request, and remove the item once it has held up.

## Terminal Co-op

Needs two (or three) Pro accounts on separate machines, joined in one ring through the relay.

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
  it off, starting a ring and quitting, and a pairing removed in the app and on the account page. Not yet between two real computers through the relay, not with remote
  desktops, websites or BMC consoles (driven without an ask), not with two computers reaching
  one at once, and not on macOS or Linux.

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

- The fix for the SSH key picker hanging ([issue #40](https://github.com/xtermium/xtermium/issues/40)): native dialogs now open with the calling window as their parent (PR #39). Not confirmed on a Mac.
- The app's own title bar: the overlay style with its three buttons, dragging.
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

## Linux

- The app's own title bar (no system decorations): dragging, maximising, resizing from the edges (seen under
  Xvfb with xfwm4 on 2026-12-26, not on GNOME, KDE or Wayland), and the polish pass's sizes; the window menu (Minimize, Maximize, Close) a
  right-click on the bar's free space opens.
- The clipboard on X11 and Wayland, in terminals and in Co-op (pasting from a Wayland program seen in headless
  sway on 2026-12-26; not copying to one, nor KDE).
- A real AppImage starting Python and GTK programs from a tab (its variables were set by hand, 2026-12-26).
- Getting started away from the start screen, as under macOS: the pill, its popover and where
  the keyboard goes, on X11 and Wayland.
- More tabs than fit, as under macOS: the strip's fades (CSS masks on WebKitGTK), its arrows and
  the All tabs list.
- Moving backgrounds (shaders, GIFs) on X11: they froze on Xfce with Intel graphics, and ran on with
  `WEBKIT_DISABLE_DMABUF_RENDERER=1` set by hand (2026-12-26). xtermium sets it there by itself now: not yet
  seen on that computer, nor on other desktops, nor what it costs in CPU, a remote desktop's video included.

## Right to left

- The Arabic locale with the title bar (Lock before the field), the activity bar down the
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
- RDP with Kerberos (a session's Advanced › Kerberos). Never run against a domain: with a
  domain controller named that didn't answer, the helper offered Kerberos first, GNOME chose
  NTLM, and the sign-in went on with NTLM. Still to see: everything real, a domain that turned
  NTLM off, a domain account as user@domain and as DOMAIN\user, and a clock out of step.
- RDP through an RD Gateway (a session's Advanced › RD Gateway). Never run against one: a wrong
  address fails in 3 seconds and says why. Still to see: a real gateway, its certificate being
  one this computer doesn't trust, a gateway account other than the desktop's (not offered
  yet), and a connection kept for hours.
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
- The keyboard layout told to an RDP server (Windows only): xrdp logged the one in use here
  (0x408). Still to see: a Windows host starting a session with it, and a layout other than a
  language's plain one.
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
- VNC through the page: mouse buttons, the wheel, a drag and Shift+Insert's typed paste (keys,
  pointer moves, resizing and the clipboard were seen; the rest went through the backend only).
- VNC's Mac sign-in (Apple Remote Desktop, with a shared login's user): compiled and covered by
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
- An editor tab shared in a Terminal Co-op ring (the others read its text; protocol 7): only the
  message's encoding is unit-tested. No ring has carried one, and nobody has seen the viewer's tab.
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
- Not run, and needing Linux or macOS: a file's mode kept on upload and download over SFTP;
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
