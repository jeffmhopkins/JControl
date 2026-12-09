<!-- @doc
id = "ADR-0030"
title = "Security and privacy: the Windows secure-desktop helper"
kind = "adr"
status = "proposed"
tier = "maintainer"
-->

# ADR-0030: Security and privacy: the Windows secure-desktop helper

<!-- @generated begin adr-status -->
> **Status:** proposed
<!-- @generated end adr-status -->

> ADR-0027's decision, restated with one change: on Windows, a user who opts in installs a
> small helper service, with one admin prompt, that lets a paired PC move the pointer and type
> on this PC's lock screen, its sign-in screen while a user is signed in, and its admin
> prompts, and in windows that run as administrator. It supersedes ADR-0027.

<a id="context"></a>
## Context
The maintainer wants JControl to do what Mouse Without Borders does with its service turned
on: keep controlling a Windows PC from another PC when that PC locks, and when an admin
(UAC) prompt appears on it.

Today it can't, by design. [ADR-0027](0027-mac-updates.md) says JControl runs as the
signed-in user and never asks for admin rights, so it can't reach Windows' secure desktop,
and [PRODUCT › Out of scope](../PRODUCT.md#out-of-scope) lists that. What stops it:

- **The secure desktop.** The lock screen, the sign-in screen and UAC prompts run on the
  `Winlogon` desktop of the interactive window station. Only a process running as `SYSTEM`
  can open that desktop and send input to it. While it is the input desktop, JControl's
  `SendInput` calls reach nothing, so a remote pointer stops dead on this PC.
- **Elevated windows.** Even on the normal desktop, Windows' integrity levels stop a process
  running as the user from sending input to a window running as administrator (UIPI).
- **Ctrl+Alt+Del.** No process can inject it with `SendInput`. Only `SendSAS`, called from
  a service, can, and only when the machine policy `SoftwareSASGeneration` allows services
  to.
- **The install.** JControl installs per user, in `%LOCALAPPDATA%\Programs\JControl`, which
  the user can write. A service running as `SYSTEM` from a folder the user can write would
  let any program the user runs replace it and run as `SYSTEM`, so the helper has to live in
  `Program Files`, which needs an admin to install and to update.

Mouse Without Borders solves this with a service that runs as `SYSTEM` and starts its
program in the signed-in user's session with the `SYSTEM` token, following whichever desktop
takes input ([Mouse Without Borders › Service](https://learn.microsoft.com/windows/powertoys/mouse-without-borders)).
The cost is the same for any tool that does it: input that reaches UAC prompts can approve
them. Whoever can drive that input can turn a prompt into admin rights.

What a peer may do on this PC, and when JControl asks for admin rights, are maintainer tier
([ADR-0003](0003-decision-tiers.md)). An accepted ADR changes only by being superseded
([R-DOC-008](../RULES.md#R-DOC-008)), so this ADR restates ADR-0027 in full.

### Options
1. **An opt-in helper, injection only, while someone is signed in (chosen).** Covers the
   lock screen, UAC prompts, elevated windows and Ctrl+Alt+Del. JControl itself keeps running
   as the user, holds the keys and does the networking; the helper only injects what that
   JControl hands it.
2. **Option 1, and also before anyone signs in** (after a restart, or after signing out).
   No user's JControl runs then, so the service would have to hold its own key, pairings and
   network connection, outside the user's credential store. That is a second JControl with
   its own trust store; it is left for a later ADR if the maintainer wants it.
3. **Keep it out of scope.** No admin rights ever; a locked or prompting PC can only be
   reached with its own mouse and keyboard.

<a id="decision"></a>
## Decision
- **Nothing leaves the local network, except an update the user asks for.** The product
  never sends telemetry or crash reports and uses no relays. The only connections off the
  local network are the update check and download below, and only after the user presses a
  button.
- **Updates: only on the user's press, only from this repo, checked before they run.**
  - **Check for updates** on This PC asks
    `https://api.github.com/repos/jeffmhopkins/JControl/releases` for the published
    releases, pre-releases included, and offers the highest version above the running one
    that has this platform's file. It never checks by itself, at start or on a timer.
  - **Update** downloads that release's file for this platform, found by its exact name
    (`JControl-<version>-setup.exe`, `jcontrol_<version>-1_amd64.deb`,
    `JControl-<version>-macos-arm64.zip`), over HTTPS with the
    OS's trusted certificates, following redirects only to GitHub's own hosts. It refuses the
    file unless its size and SHA-256 match what the API listed for it, and refuses a release
    whose file has no `digest`.
  - On Windows it runs the installer with `/S`, which closes JControl, installs over it and
    starts the new version: no prompt, unless the secure-desktop helper is installed, when
    Windows' own admin prompt appears once to update the helper too (below). On Ubuntu it
    installs the `.deb` with `pkexec apt-get install --no-remove` (one system password
    prompt), then starts the new version. apt fetches any new dependency from the system's
    own package sources, as any install does, and `--no-remove` stops it if the package
    would remove another one.
  - On macOS, with no prompt:
    1. Only a JControl running from a `JControl.app` bundle, in a folder the user can write,
       updates itself; otherwise it says why and changes nothing.
    2. It unzips the file with `ditto` into a new folder beside the running app, in the same
       folder, and takes the `JControl.app` there.
    3. It runs `codesign --verify --deep --strict` on the new bundle, requiring the running
       app's own designated requirement, which names the bundle id and the certificate's
       hash. A running app with no valid signature updates nothing.
    4. It renames the running app aside, renames the new one into its place, and puts the
       old one back if that second rename fails. Then it deletes the old one and the unzip
       folder.
    5. It starts the new version with `open` once this one has quit, as the same user.
    A bundle that fails any step is deleted, and the running app is left as it was.
  - Downloads go to a folder only the user can write (`%LOCALAPPDATA%\JControl\updates`,
    `$XDG_CACHE_HOME/jcontrol/updates`, `~/Library/Caches/JControl/updates`), emptied before
    each download. A file that fails the
    check is deleted at once.
  - What's new opens the release's page only when it is under this repo's
    `https://github.com/jeffmhopkins/JControl/releases/`.
  - On Ubuntu only a JControl installed from the `.deb` (`/usr/bin/jcontrol`) updates itself;
    one built from source says so instead.
  - Each PC updates itself; a PC never updates another, and nothing an update fetches comes
    from a peer.
- **Encrypted, mutually authenticated.** Each PC has its own key pair, kept in the OS
  credential store. PCs talk over QUIC with mutual TLS, each pinning the other's certificate
  fingerprint.
- **Approve once.** A PC is found only while its user marks it discoverable. A PC that asks
  to connect is shown by name with a short fingerprint, and is trusted only after the user
  presses Approve. Trust lasts until the pairing is deleted on either PC; deleting it on one
  side makes the other refuse that PC too.
- **No elevation, except the Windows secure-desktop helper the user opts into.** JControl
  runs as the signed-in user and never asks for admin rights for itself. Installing an
  update on Ubuntu asks the system to, through the system's own prompt. A Mac update never
  asks, and never starts JControl as another user. On Windows:
  - **Off unless the user turns it on.** A switch on This PC, **Control the lock screen and
    admin prompts**, off by default, says what it allows before it is turned on. Turning it
    on runs the installer's helper step, which asks for admin rights through Windows' own
    prompt; turning it off removes the helper the same way. A silent install never adds it.
  - **Where it lives.** The helper, `jcontrol-secure.exe`, installs to
    `%ProgramFiles%\JControl\`, which only an admin can write, and registers as a Windows
    service running as `SYSTEM`, starting automatically. JControl's own program stays per
    user. The helper never loads anything from a folder the user can write.
  - **What it does.** When a user's session is the console session, the service starts one
    helper process in that session with its own `SYSTEM` token. The helper follows the input
    desktop (`OpenInputDesktop`, `SetThreadDesktop` on every switch) and does exactly three
    things: injects pointer, button, wheel and key events with `SendInput`; reports which
    desktop has input (`Default` or `Winlogon`) and whether the foreground window is
    elevated; and calls `SendSAS` for Ctrl+Alt+Del. It has no network access, reads no
    screen, clipboard, file or window contents, and stops when the session disconnects or
    signs out.
  - **Who may use it.** JControl hands it events over a local named pipe whose access list
    admits only the console session's signed-in user, and whose server checks that the
    client runs in that session as that user. The helper does nothing while no user is
    signed in at the console. It checks every event is a well-formed input event and
    releases every held key and button when the pipe closes
    ([R-INPUT-001](../RULES.md#R-INPUT-001)).
  - **When JControl uses it.** Only for input from a paired PC that already owns this PC's
    pointer under the usual rules, and only while the input desktop is `Winlogon` or the
    foreground window is elevated; otherwise JControl injects as it does today.
  - **Ctrl+Alt+Del.** The helper step sets the `SoftwareSASGeneration` policy to allow
    services to generate it (value 1), and restores the earlier value when the helper is
    removed. The controlling PC sends Ctrl+Alt+Del as a key chord, since its own press of
    it stays on that PC.
  - **Never for agents.** Nothing an agent sends reaches the helper, and an agent's
    screenshots and window lists still can't see the secure desktop. Agent control on a PC
    ends while its secure desktop has input.
  - **Updating it.** The helper's pipe carries a version; JControl refuses a helper of
    another version and says so on This PC. An update of a PC with the helper installed asks
    for admin rights once to replace both.
- The rules that enforce this are [R-NET-001](../RULES.md#R-NET-001) and
  [R-NET-003](../RULES.md#R-NET-003).

<a id="consequences"></a>
## Consequences

### Positive
- With the helper on, a Windows PC can be unlocked, signed in to after locking, and have its
  UAC prompts and admin windows answered from another PC, as with Mouse Without Borders.
- Updating a PC is two presses, with no prompt on Windows (unless the helper is installed)
  or macOS and one password on Ubuntu.
- A Mac update keeps every permission grant, and replaces the app only with a bundle that
  the release workflow signed with the project's key, so an asset uploaded or altered by
  anything but that workflow is refused.
- Nothing is sent anywhere until the user asks, and then only to GitHub (and, on Ubuntu,
  to the system's own package sources if a new version needs a new dependency).
- A stranger on the same LAN can't inject input, read the clipboard or send files without
  the user's Approve.

### Negative
- **With the helper on, UAC no longer separates the user's programs from admin rights on
  that PC.** Any program running as the user can open the pipe, as JControl does, and click
  Yes on a UAC prompt. For an admin user this is close to turning UAC's prompt off; for a
  standard user, a program could type into an admin's password prompt but not learn the
  password. Every paired PC can also do so through JControl. The switch's text has to say
  this plainly.
- Typing a password on the controlling PC's keyboard into the other PC's sign-in screen
  sends it over the encrypted link, as any other typing is.
- The helper needs admin rights to install, update and remove; a PC without an admin can't
  use it.
- Nothing works before anyone signs in, after a restart or a sign-out (option 2).
- The update is as trustworthy as the maintainer's GitHub account, on every platform:
  anyone who can publish a release there can put code on every PC that presses Update, and
  with the helper installed that code runs as `SYSTEM` once the user accepts the prompt. On
  the Mac they need to run the release workflow from `main` too, which that account can do.
  A signing key the maintainer keeps off GitHub would close that; adding one is a later ADR.
- A Mac app in a folder the user can't write (Applications, for a standard user) can't
  update itself; the user downloads the new `.zip` by hand. A new signing certificate, should
  the key be lost, can't update itself either: the user installs that release by hand.
- GitHub learns the PC's IP address and JControl's version when the user checks.
- Updating one PC before the others leaves them on different protocol versions, which refuse
  to connect until every PC is updated ([ADR-0026](0026-mac-release-file.md)).
- Approving without checking the fingerprint trusts whoever asked at that moment; the window
  is limited to while a PC is discoverable.
