<!-- @doc
id = "USER-GUIDE"
title = "User guide"
kind = "guide"
status = "active"
review_every = "90d"
-->

# JControl user guide

> How to install JControl on Windows and Ubuntu, name each PC, pair them, arrange them, and
> answer the questions Windows and Ubuntu ask the first time.

JControl runs on Windows 10 and 11, and on Ubuntu with GNOME (on Wayland, the default, or on
Xorg) or KDE Plasma on Wayland. A Mac version, for macOS 14 or later on Apple Silicon, is in
releases from 0.1.6 as an **untested preview**: it has never run on a real Mac, so any part
of it may not work ([ADR-0028](adr/0028-macos-preview-download.md)).

JControl lets one mouse and keyboard move between your PCs: push the pointer off the edge of
one screen and it carries on onto the next PC, with the keyboard and clipboard following it.
Files you drag across the edge land on the other PC (from Windows or an Xorg session; see
[Use it](#use)). Everything stays on your local network and is encrypted, and JControl needs
no account.

This release is an **alpha**. Read its [release notes](releases/README.md) for what works and
what doesn't yet.

<a id="install"></a>
## Install
<!-- @section
-->

Download the installer for each PC from the
[JControl releases page](https://github.com/jeffmhopkins/JControl/releases). Install JControl
on every PC you want to share, and keep them all on the same release: alpha releases don't
promise to work with each other.

**Windows 10 or 11.** Run `JControl-<version>-setup.exe` and press **Install**. It installs
for your Windows account only. Windows then asks once for admin permission, for **Windows
PowerShell**, to let your other PCs reach JControl through the firewall: press **Yes**. An
upgrade doesn't ask again. On the last page, leave **Start JControl** ticked to start it when
you press **Finish**.

- The installer isn't signed, so Windows may show **"Windows protected your PC"**. Press
  **More info**, then **Run anyway**.
- JControl goes in `%LOCALAPPDATA%\Programs\JControl`, with a Start menu entry.

**Ubuntu.** Download `jcontrol_<version>-1_amd64.deb`, then in a terminal in the download
folder run:

```sh
sudo apt install ./jcontrol_<version>-1_amd64.deb
```

Then start JControl from the app grid. It also starts by itself at your next sign-in.

**Mac (untested preview).** Download `JControl-<version>-macos-arm64.zip`, open it, and drag
`JControl.app` to **Applications**. It runs in the menu bar, with no Dock icon.

- The app is signed but not notarized, so the first time you open it macOS says it can't
  check it for malicious software. Open **System Settings › Privacy & Security**, scroll down
  and press **Open Anyway**, then open JControl again.
- JControl needs Input Monitoring, Accessibility and Screen Recording, which macOS grants
  only by hand, and Local Network, which macOS asks about itself the first time JControl
  looks for your other PCs: press **Allow**. Its **Permissions** page shows which are
  granted and opens the pane in System Settings for each.
- This build has never run on a real Mac. Please open an
  [issue](https://github.com/jeffmhopkins/JControl/issues) saying what works and what
  doesn't.

<a id="first-start-windows"></a>
## First start on Windows: the firewall prompt
<!-- @section
-->

If you pressed **Yes** to the installer's admin prompt, Windows already lets your other PCs
reach JControl on private networks and shows no alert. Otherwise, the first time JControl
runs, Windows shows a **Windows Security Alert** saying the firewall
has blocked some features of the app.

1. Tick **Private networks**. Leave **Public networks** unticked unless your home or office
   network is set to Public.
2. Press **Allow access**.

Without this, your other PCs can't find this one or connect to it.

If you pressed **Cancel**, or no PC can see this one later, open **Allow an app through
Windows Firewall** from the Start menu, press **Change settings**, and tick **Private** next
to JControl. If your network is set to **Public**, discovery stays blocked until you either
tick **Public** there or set the network to **Private** in **Settings › Network & internet**.

<a id="first-start-ubuntu"></a>
## First start on Ubuntu: two questions
<!-- @section
depends_on = ["CRATE-JCONTROL#overview"]
-->

Ubuntu keeps apps away from your mouse and keyboard unless you say yes, so the first time
JControl starts it opens on **Welcome to JControl**, which explains the two questions Ubuntu
will ask. Neither one appears until you press the button for it.

1. Press **Show the first question**. Ubuntu asks to let JControl **capture input**. Press
   **Allow**. This lets this PC's mouse and keyboard go to your other PCs when the pointer
   reaches the screen edge.
2. Press **Show the second question**. Ubuntu asks about **Remote Desktop**. Keep **Allow
   remote interaction** ticked and press **Share**. This lets your other PCs move the pointer,
   type and share the clipboard here.
3. Once both are allowed the page says **You're all set**. Press **Pair a PC**.

Ubuntu remembers both answers, so JControl doesn't ask again.

On **KDE Plasma** the page is the same, and Plasma asks the same two things in its own
windows: allow JControl to capture input, then to control this PC remotely. Allow both.

If you sign in to **Ubuntu on Xorg** (chosen with the gear on the sign-in screen), Ubuntu
asks nothing: JControl opens on **This PC** and sharing works straight away.

- **Set up later** skips the page. This PC then shows **Ubuntu still needs your OK** until
  you press **Set up now**.
- If you say no to one, the page says what still works and offers **Continue anyway** and
  **Ask again**. Saying no to the first keeps your mouse and keyboard on this PC; saying no
  to the second stops your other PCs controlling this one.
- If the page says **No tray icon area**, turn on **Ubuntu AppIndicators** in the Extensions
  app. Until you do, there's no JControl icon in the top bar, and closing the window quits
  JControl.

<a id="name"></a>
## Name each PC
<!-- @section
depends_on = ["CRATE-JCONTROL#overview"]
-->

Open JControl's window (left click the tray icon) and go to **This PC**. Type a name under
**Name**, such as `Office-PC` or `Ubuntu-Box`. Your other PCs show this name in their lists,
in the approve prompt and in the tray menu, so pick one you'll recognise.

**This PC** also shows this PC's **Fingerprint**: eight characters in two groups and four
coloured squares. Pairing shows it so you can check you're approving the right PC.

<a id="pair"></a>
## Pair two PCs
<!-- @section
depends_on = ["CRATE-JCONTROL#overview"]
-->

Pairing needs no codes. One PC lets itself be found, the other asks, and you approve.

1. On the first PC, go to **Pairing** and turn on **Discoverable**, under **Nearby
   PCs** (or choose **Make discoverable** in the tray menu). It stays discoverable for five
   minutes, or until a PC pairs.
2. On the second PC, go to **Pairing**. The first PC appears under **Nearby PCs**, below
   any PCs already paired. Press **Connect** next to it.
3. The first PC shows **"<name> wants to connect"**, with the second PC's fingerprint. Check
   the second PC shows the same fingerprint while it waits, then press **Approve**.

Both PCs now list each other under **Pairing**, and once a PC is paired the window opens
there. Pairings last through restarts: paired PCs find each other again by themselves.

To pair another PC, pair it the same way: **Discoverable** and **Nearby PCs** stay at the
bottom of **Pairing**.

Once an AI agent is paired ([MCP](#mcp)), **Pairing** also lists it under **Paired agents**,
between your PCs and **Nearby PCs**, with the PC it runs on.

**Removing a pairing.** On **Pairing**, press **Remove** next to the PC and confirm. This
ends the pairing on both PCs; to use them together again, pair them again.

<a id="layout"></a>
## Arrange your PCs
<!-- @section
depends_on = ["CRATE-JCONTROL#overview"]
-->

The **Layout** page draws every monitor of every paired PC to scale, and highlights the
edges where the pointer crosses from one PC to another.

Drag a PC's monitors to where that PC sits on your desk; they move together, and snap to
the nearest edge of another PC's monitors when you let go. The pointer crosses where the
monitors of two PCs touch. Arrange them on any PC: the arrangement is saved and sent to your
other PCs, so every PC crosses at the same edges, and it stays after a restart.

Until you first move a PC, they sit in a row, left to right, in the order of their
fingerprints: the PC whose fingerprint comes first (`0` to `9`, then `A` to `F`) is on the
left. A newly paired PC joins to the right of the rest until you move it.

Each paired AI agent shows as a small badge under the monitors of the PC it runs on. A long
name is cut short; hover over the badge to see it whole. An
agent on a machine that isn't one of your PCs is named on a line under the drawing.

<a id="use"></a>
## Use it
<!-- @section
depends_on = ["CRATE-JCONTROL#overview"]
-->

- **Mouse and keyboard.** Push the pointer off a crossing edge. The keyboard follows the
  pointer. Push it back across the same edge to return. There is one pointer for all your
  PCs: every mouse and keyboard plugged into any of them moves and types on the PC the
  pointer is on, so you can unplug a mouse or keyboard, plug it into another PC, or use
  several at once, and each still works wherever the pointer is. If the pointer is ever
  stuck, press `Ctrl+Alt+Esc` on any keyboard: the pointer comes to that keyboard's PC.
  The pointer moves at the speed set on the PC whose mouse you are holding. On a screen
  with a lower display scale than that PC's main screen (a 1080p monitor at 100% from a 4K
  one at 150%), it slows to match, so it doesn't race across the larger pixels and small
  movements stay exact.
  After a lock screen, an admin prompt or a network drop, a PC's mouse and keyboard work on
  that PC again. Click or press a key there, and your other PCs' mice and keyboards follow.
  On Ubuntu's default session or KDE Plasma, push the pointer across an edge instead.
- **Clipboard.** Copy text or an image on one PC and paste it on the PC you move to.
  Copied files work too: copy them in Explorer, move to the other PC and paste with
  `Ctrl+V`. They are sent into that PC's landing folder as soon as you move there (they show
  on the **Transfers** page), and they paste once every file has arrived; until then, a
  paste gives what that PC's clipboard held before. A copy stays in the landing folder too.
  Copy something else on either PC before they have all arrived, and the files still on
  their way are cancelled.
  Folders are skipped, and a copy over 2 GiB in all isn't sent: the tray menu and its
  tooltip say so until your next copy, so drag it instead. While
  sharing is paused, copied files are neither sent nor pasted. On Ubuntu, files copied in
  Files paste on Windows, and files from Windows paste in Files.
- **Files.** Drag files from one PC's screen across the crossing edge and let go on the other
  PC. They land in a `JControl` folder in that PC's Downloads folder, until you choose another
  with **Change** beside the landing folder on the **Transfers** page, which opens your OS's
  own folder picker. Files sent after that land in the folder you chose, on every later start
  too; a file already on its way finishes where it began. Progress shows as a ring on the
  tray icon and on the **Transfers** page, where you can cancel a transfer, retry one that
  failed, or open the folder. In this alpha you can drag files off a Windows PC, or off
  an Ubuntu PC signed in to **Ubuntu on Xorg**. On Wayland (Ubuntu's default session, or KDE
  Plasma) a PC receives files but can't send them by dragging.
- **Tray icon.** Closing the window leaves JControl running here. Left click opens the window
  again (if your desktop shows the menu instead, choose **Settings…**). Right click shows each paired PC and whether
  it's connected, **Pause sharing**, **Make discoverable**, **Settings…**, **Check for
  updates…** ([Update](#update)) and **Quit JControl**. **Pause sharing** keeps your mouse and keyboard on this PC: the pointer no
  longer crosses at the edges, if it was on another PC it comes back, and the other PCs'
  mice and keyboards stop driving this one. Copies made on this
  PC stay here until you resume, and copies from your other PCs aren't pasted here. Your
  other PCs' mouse can't cross onto it either: their pointer stops at its edge. The menu then
  says **Sharing paused** and ticks **Pause sharing**, and the settings window shows a
  **Sharing is paused** card at the top of every page. Choose **Pause sharing** again, or
  **Resume** on the card, to carry on. Pairing and files carry on.
- **Appearance.** JControl follows the light or dark setting of your OS. To choose one, use
  **Appearance** on **This PC**.

<a id="mcp"></a>
## Let an AI agent use your PCs (MCP)
<!-- @section
depends_on = ["CRATE-JCONTROL#overview", "ADR-0025"]
-->

JControl has a built-in [MCP](https://modelcontextprotocol.io/specification) server, so an AI
agent such as Claude Desktop can take a screenshot of one of your PCs, or of part of one,
list the windows open there, see one window even where others cover it, bring a window to
the front, move and click the
mouse, scroll, press keys and type there, put text or an image on its clipboard to paste, and
send it a file. Seeing a covered window and bringing a window to the front need 0.1.6 or
later. It is off on every PC until you turn it on. In this
alpha an agent can act on Windows PCs and on Ubuntu PCs, on Ubuntu's default desktop, on
**Ubuntu on Xorg** and on KDE Plasma.

**Turn it on.** On each PC an agent may use, open **MCP** in the rail and turn on **Allow
agents to control this PC**, then the switches for what agents may do there: **Screenshots**,
**Mouse**, **Keyboard**, **Paste text** and **Receive files**. Under **Where agents may
connect from**, **Agents on my other PCs** lets an agent that runs on another of your PCs
reach this one too, and **Agents from other machines on my network** lets an agent on a
machine that isn't one of your PCs, such as a home server, connect. Leave both off and only
an agent running on this PC can.

**An agent on another machine.** An agent on a machine without JControl's window, such as a
headless Linux server, runs JControl's agent side there and connects to one PC over your
network, over the same encrypted link your PCs use. On that PC turn on **Agents from other
machines on my network** and **Agent pairing**, then start the agent. The prompt names the
agent and its machine with the machine's address, says "Another machine on your network, not
one of your PCs", and shows the agent's fingerprint to check, as above. From then on the agent
can connect only from that machine; a change of address needs nothing from you. It reaches
your other PCs through the one it paired with, and only those whose own **Agents from other
machines on my network** is on. Turning that switch off refuses its next call at once. The
banner names the agent with its machine, and the log records the machine's name and address.
If the agent and the PC run different JControl versions, both refuse, naming the two
versions.

**Install the agent side on Linux.** Each release has
`jcontrol-headless-<version>-x86_64-linux`, a single program for any 64-bit Linux, with a
`.sha256` file beside it. Download both, check the sum, and make it runnable:

```sh
sha256sum -c jcontrol-headless-<version>-x86_64-linux.sha256
install -m 755 jcontrol-headless-<version>-x86_64-linux ~/.local/bin/jcontrol
```

With the PC offering to pair, `jcontrol mcp --remote --list` lists it with its short
fingerprint and colour squares, to compare with its **This PC** page. The agent's MCP client
starts `jcontrol mcp --remote "<PC name>" --name "<agent name>"`; on the first start the
prompt appears on that PC, and the agent's log shows the fingerprint it should show. Its keys
are files in `~/.config/jcontrol/`, or in the folder the `JCONTROL_KEY_DIR` variable names,
readable by your account only: it refuses to start if another user could read them, and says
which file to fix. Anyone who copies them can act as the agent until you remove it on the
MCP page.

**Add JControl to the agent.** The agent starts JControl's MCP server itself, with the
command `jcontrol mcp`. For Claude Desktop on Windows, open **Settings › Developer › Edit
Config** and add JControl to `claude_desktop_config.json`, with your own user name in the
path:

```json
{
  "mcpServers": {
    "jcontrol": {
      "command": "C:\\Users\\<you>\\AppData\\Local\\Programs\\JControl\\jcontrol.exe",
      "args": ["mcp", "--name", "Claude Desktop"]
    }
  }
}
```

`--name` is the name JControl shows for the agent; each name is paired on its own.

**Pair the agent.** On the PC the agent runs on, turn on **Agent pairing** on the **MCP**
page; it stays on for two minutes. Then restart the agent (quit Claude Desktop and open it
again). JControl asks **"<agent> wants to control your PCs"**, naming the agent, the program
that started it (such as "Started by Claude.exe, signed by Anthropic, PBC") and showing its
fingerprint and colour squares. The agent writes the same fingerprint to its MCP log; check
they match, then press **Approve**. Agent pairing turns itself off once you approve. An agent
paired on one PC is known to all your paired PCs, and each PC still decides with its own
switches what the agent may do there.

If no prompt appears, ask the agent to use a JControl tool: its refusal says what happened to
the pairing ask, such as JControl not running, Agent pairing being off, or JControl not
recognising the program that started it. **Open log folder** on the **MCP** page also holds
`agent-connections.log`, which notes each agent connection JControl refused before it could
ask, and why.

On Windows, if the refusal says JControl is running as administrator, quit JControl from its
tray menu and start it again from the Start menu. The agent starts `jcontrol mcp` as your
normal account, and Windows doesn't let that reach a JControl running as administrator.

The agent stays bound to the program that started it when you approved it. If another
program starts `jcontrol mcp` under that agent's name, JControl refuses it and the log says
so. An update of that program, signed by the same publisher (or, on Ubuntu, at the same
path), needs nothing from you. To use the agent from another program, remove it and pair it
again from there. JControl knows the program, not what it runs: an agent paired from an
interpreter such as `node` or `python3` is bound to that interpreter, whatever script it runs.

**While an agent acts.** The PC shows an accent border round every screen, a banner at the top
naming the agent with **Stop**, and a dot on the tray icon. Moving your own mouse, pressing a
key, **Stop** or `Ctrl+Alt+Esc` takes control back at once, and the agent waits until you've
left the PC alone for a few seconds.

On Ubuntu's default desktop and on KDE Plasma, which don't let an app put windows where it
wants or keep them on top, there is no border, and the banner is a small window wherever the
desktop places it; the tray icon's dot shows, and its menu starts with **Stop agent**. Your
own mouse and keys still take control back. The first screenshot may ask you to allow
JControl to take screenshots; it asks once. On **Ubuntu on Xorg** the border and banner show
as on Windows.

**Pasting and files.** With **Paste text** on, an agent can put text or an image on this
PC's clipboard, replacing what you copied, and paste it with `Ctrl+V`; it stays on this PC
and isn't shared on to your others. With **Receive files** on, an agent can send this PC a
file from the PC it runs on. It lands in your transfers folder (**Downloads/JControl** unless
you changed it), never replacing a file there, and shows on **Transfers**, where you can
cancel it.

**The log.** The **MCP** page lists the latest things agents did or were refused on this PC,
and **Open log folder** shows the whole log, which keeps 30 days. It records what was asked
and the size of a screenshot or image, how many characters were typed or pasted, how
large a sent file was, or how many windows were listed, never the picture, the text, the
file's name or content, or a window's title.

**Remove an agent.** Press **Remove** beside it on the **MCP** page, or under **Paired
agents** on **Pairing**. It's removed on all your
PCs, and its key is never accepted again; to use the agent again, pair it again.

**What to keep in mind.**

- A screenshot goes to the agent, and from there to its AI provider, so it can leave your
  network. Turn on **Screenshots** only where that's fine. It also lets an agent list the
  windows on screen with their titles, which can say what you're working on, so it can
  find one window and screenshot just that, even the parts other windows cover. Bringing a
  window to the front needs **Mouse**, like a click on it, and shows the banner. Listing,
  seeing and bringing forward windows work on Windows and on **Ubuntu on Xorg**; Ubuntu's
  default desktop and KDE Plasma (Wayland) don't let any app see other apps' windows.
- The agent talks to JControl only on this PC, over a channel only your Windows account (or
  Ubuntu account) can open, and `jcontrol mcp` talks only to a JControl running under your
  account; JControl opens no network port for it. Your OS user account is
  the boundary: approving an agent keeps out other people and other PCs, and binding it to
  the program that started it keeps out casual reuse by other programs, but a program that
  already runs under your account could still start or imitate the approved program.
- An agent on another machine connects over the encrypted link your PCs already use, so
  JControl opens no new port for it either. Its boundary is that machine: anyone who can read
  its key files there, or is root on it, can act as the agent from anywhere on your network
  until you remove it.

<a id="sign-in"></a>
## Start at sign-in
<!-- @section
depends_on = ["CRATE-JCONTROL#overview"]
-->

JControl starts by itself when you sign in, so your PCs reconnect without you opening it. To
change that, use the **Start at sign-in** switch on **This PC**. Once you turn it off,
JControl leaves it off. If you move JControl or install it after running a downloaded copy,
the next time it starts, sign-in starts that copy instead of the old one.

<a id="secure-desktop"></a>
## Lock screen and admin prompts (Windows)
<!-- @section
depends_on = ["CRATE-JCONTROL#overview", "ADR-0030"]
-->

Windows keeps ordinary apps away from its lock screen, its sign-in screen and its admin
(UAC) prompts, and from windows that run as administrator. Without help, your other PCs'
pointer stops when one of those is showing on this PC.

To let your other PCs use them, turn on **Control the lock screen and admin prompts** on
**This PC**. JControl says what this allows; press **Turn on**, then **Yes** in Windows' admin
prompt. That installs a small helper, which runs as a Windows service. Then, from your other
PCs, you can:

- unlock this PC and sign back in to it, as long as you're signed in to it (after a restart
  or signing out, use its own keyboard);
- answer its admin prompts, and type into apps running as administrator;
- press `Ctrl+Alt+Del`, which reaches it as the real one.

> [!WARNING]
> With the helper on, any program running as you on this PC could also answer its admin
> prompts, not only your other PCs. Turn it on only if that's acceptable for this PC.

AI agents never reach the lock screen or admin prompts, helper or not. When this PC's own lock
screen or an admin prompt appears while its mouse and keyboard are on another PC, they come
back to this PC.

To turn it off, switch it off and press **Yes** in the admin prompt: the helper is removed.
Updating JControl updates the helper too, with one admin prompt; if it says the helper is
from another version, press **Update helper**.

<a id="update"></a>
## Update
<!-- @section
depends_on = ["CRATE-JCONTROL#overview"]
-->

JControl never checks for updates by itself. To check, press **Check for updates** on
**This PC** or **About**, or **Check for updates…** in the tray menu. **About** also shows
the running version, whether the last check found it up to date, and links to the source
code and release notes on GitHub. If a newer release is out, the
button becomes **Update to <version>**, with **What's new** beside it; the tray line does the
same. Press it and JControl:

1. downloads that release's installer from the
   [JControl releases page](https://github.com/jeffmhopkins/JControl/releases), and refuses it
   unless it matches the SHA-256 checksum GitHub lists for it;
2. installs it: on **Windows** with no questions, keeping your firewall rule (if you turned
   on [the lock screen and admin prompts](#secure-desktop), Windows asks once for admin
   permission to update that helper too); on **Ubuntu** the system asks for your password
   once;
3. closes and starts again on the new version, with your settings and pairings. On
   Windows the new version runs as your normal account, even if the old one ran as
   administrator.

Update every PC. Two PCs connect only while their releases speak the same protocol version,
and an alpha release may change it, so a PC left behind may stop connecting. On Ubuntu this
works only for JControl installed from the `.deb`; a copy built from source says so.

<a id="uninstall"></a>
## Uninstall
<!-- @section
-->

- **Windows:** **Settings › Apps › Installed apps**, then **Uninstall** next to JControl. If
  you turned on [the lock screen and admin prompts](#secure-desktop), Windows asks for admin
  permission to remove that helper too.
- **Ubuntu:** `sudo apt remove jcontrol`.

Uninstalling keeps your settings and pairings, so reinstalling picks up where you left off.
To start completely fresh, remove each pairing on **Pairing** first.

<a id="trouble"></a>
## If something doesn't work
<!-- @section
-->

- **The other PC isn't under Nearby PCs.** Check that both PCs are on the same network and
  that the other PC is still discoverable (it turns itself off after five minutes). On
  Windows, check the [firewall](#first-start-windows).
- **Pairing says the other PC didn't answer.** The other PC can be seen but its firewall
  drops the connection. Check the [firewall](#first-start-windows) on that PC, not this one.
- **Pairing says the other PC stopped being discoverable.** Its five minutes ran out. Turn
  **Discoverable** on there again and press it here once more.
- **A paired PC says Offline.** It reconnects by itself once it's on and JControl is
  running there. Check its firewall as above.
- **On Ubuntu the pointer won't leave, or won't arrive.** One of the
  [two questions](#first-start-ubuntu) wasn't allowed. Press **Set up now** on **This PC**.
- **The pointer disappears when it leaves the screen, and never shows up on the other PC.**
  Another mouse-sharing app, such as Mouse Without Borders (in PowerToys), is probably
  running too, and the two fight over the pointer. On Windows, JControl's window says so at
  the top of every page while Mouse Without Borders runs. Press `Ctrl+Alt+Esc` to bring the
  pointer home, then turn the other app off on every PC.
- **Typing doesn't reach a Windows sign-in screen or an admin prompt.** Windows doesn't let
  apps without admin rights type there, so JControl can't. Use that PC's own keyboard.
