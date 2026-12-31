# JControl changelog

Notable changes to JControl, by release. Each release's full notes are in
[docs/releases/](docs/releases/README.md).

## 0.1.11 (alpha)

Fixes for the shared mouse: the pointer no longer loses movement or lags when a PC falls
behind, slows down onto a lower-resolution screen, recovers from unplugged devices and
dropped Windows hooks, and comes back to the PC you click on after a lock screen or network
drop. Changes the protocol: update every PC together.
[Release notes](docs/releases/0.1.11.md).

## 0.1.10 (alpha)

An Ubuntu PC on GNOME 50 can share its mouse and keyboard again: the Welcome page no longer
says "Not allowed" after you allow capture. On Wayland, the close button closes the window.
AI agents can run on a Mac, untested on a real one.
[Release notes](docs/releases/0.1.10.md).

## 0.1.9 (alpha)

An AI agent on another machine that a PC turns away is now told why, instead of reading a
broken link. [Release notes](docs/releases/0.1.9.md).

## 0.1.8 (alpha)

One shared pointer every PC agrees on, so input no longer sticks between PCs; on Windows,
other PCs can reach the lock screen and admin prompts through an opt-in helper; and the
Windows app has its icon. Changes the protocol: update every PC.
[Release notes](docs/releases/0.1.8.md).

## 0.1.7 (alpha)

Fixes the pointer flashing in the middle of a Windows PC's screen as it crosses to another
PC. [Release notes](docs/releases/0.1.7.md).

## 0.1.6 (alpha)

A first Mac download, as an untested preview: a menu bar app for macOS 14 or later on Apple
Silicon, with a Permissions page, start at sign-in and one-click updates, that has never run
on a real Mac ([ADR-0028](docs/adr/0028-macos-preview-download.md)). AI agents can see a
window that others cover and bring a window to the front
([ADR-0025](docs/adr/0025-agent-window-capture-and-focus.md)).
[Release notes](docs/releases/0.1.6.md).

## 0.1.5 (alpha)

AI agents on another machine on the network, with a headless Linux build; paired agents on
Pairing and Layout; Layout first once paired. Fixes keys stuck after crossing to Windows,
updates leaving JControl running as administrator, and long activity log lines.
[Release notes](docs/releases/0.1.5.md).

## 0.1.4 (alpha)

An About page with the version and Check for updates, and What's new opens the release
notes. Fixes for AI agents from 0.1.3: the window list works on Windows and Xorg, and the
agent border is placed right on mixed display scales.
[Release notes](docs/releases/0.1.4.md).

## 0.1.3 (alpha)

One-click update from GitHub releases, and AI agents that can screenshot a region and list
a PC's windows. Windows install fixes: the setup is a short wizard, JControl opens no
console window, and setup adds a firewall rule so other PCs can pair. Pairing is on one
Pairing page and says when the other PC's firewall may be blocking it. Ctrl+Alt+Esc brings
a stuck pointer home, the pointer left behind is hidden, the pointer shows on a PC with no
mouse, Windows warns while Mouse Without Borders runs, and newer MCP clients can pair.
[Release notes](docs/releases/0.1.3.md).

## 0.1.2 (not published)

A test build whose fixes all shipped in 0.1.3. [Release notes](docs/releases/0.1.2.md).

## 0.1.1 (alpha)

Bug fixes for 0.1.0: Windows pointer capture no longer runs away when another program moves
the pointer, copied files a newer copy replaces stop arriving, the tray says when copied
files are too large to share, and AI agents on Windows check the channel belongs to the
same account.
[Release notes](docs/releases/0.1.1.md).

## 0.1.0 (alpha)

The first alpha, for Windows 10 and 11 and for Ubuntu on GNOME (Wayland or Xorg) and KDE
Plasma (Wayland): approve-once pairing with no codes, one mouse and keyboard across PCs, a
shared clipboard, file drag and drop, the Layout page, start at sign-in, a Windows installer
and an Ubuntu `.deb`. Every connection uses TLS 1.3 with the hybrid post-quantum
X25519MLKEM768 key exchange, AES-256-GCM and ECDSA P-384 identities.
[Release notes](docs/releases/0.1.0.md).
