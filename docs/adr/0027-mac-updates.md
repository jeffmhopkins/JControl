<!-- @doc
id = "ADR-0027"
title = "Security and privacy: updates from the repo's releases, macOS"
kind = "adr"
status = "superseded"
superseded_by = "ADR-0030"
tier = "maintainer"
-->

# ADR-0027: Security and privacy: updates from the repo's releases, macOS

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0030](0030-secure-desktop-helper.md)
<!-- @generated end adr-status -->

> ADR-0021's decision, restated with one change: on macOS, **Update** downloads the release's
> `.zip`, checks its SHA-256, unzips it beside the running app, requires the new bundle to
> carry the running app's own signature, swaps the bundle in place and relaunches, with no
> prompt. It supersedes ADR-0021.

<a id="context"></a>
## Context
[ADR-0021](0021-updates-from-github-releases.md) gives Windows and Ubuntu one-click updates
from this repo's GitHub Releases. [ADR-0023](0023-macos-support.md) adds macOS, and
[ADR-0026](0026-mac-release-file.md) adds the Mac's release file: `JControl.app`, signed with
one self-signed certificate, in `JControl-<version>-macos-arm64.zip`. ADR-0021 names the
Windows and Ubuntu files only, so the Mac's update needs this ADR. It restates ADR-0021 in
full, as an accepted ADR changes only by being superseded.

An updater runs code it fetched, so it decides who can put code on every PC that uses it.
What it can trust:

- **GitHub over HTTPS, pinned to this repo.** The repo name is compiled in, so nothing the
  user or a network can set points it elsewhere. Releases are published only on the
  maintainer's word ([ADR-0026](0026-mac-release-file.md)), and a draft isn't
  visible without a token, so the updater only ever sees what the maintainer published.
- **GitHub's own SHA-256 of each file.** The [releases API](https://docs.github.com/en/rest/releases/assets)
  lists a `digest` for every file it stores. Checking the download against it catches a
  truncated or altered download. It comes from the same place as the file, so it protects
  no more than downloading by hand from the releases page does: someone who controls the
  maintainer's GitHub account can still publish a bad release.
- **A signature with a key the maintainer holds.** It would also stop a release published
  from a stolen account, at the cost of a signing step on every release. ADR-0013 rules out
  paid signing only; a free key (minisign or an SSH key) is possible. It is left for later
  (Negative, below).
- **On the Mac, the app's own signature.** Every Mac release is signed with the same
  self-signed certificate (ADR-0026), and the running app carries that signature. Requiring
  the new bundle to satisfy the running app's designated requirement (its bundle id and the
  certificate's hash) means only a bundle signed with that key replaces the app. The key is
  a GitHub environment secret that only a release workflow run from `main` can read, so this
  does not guard against a stolen GitHub account: whoever controls the maintainer's account
  can push to `main`, or change the environment's branch rule, and run the release workflow
  to sign anything. What it adds is narrower: it refuses a bundle that wasn't signed by the
  release workflow with that key, such as a file uploaded by a token that can change
  releases but can't run a workflow on `main`, or an asset altered after the build.

How each installer can update in place:

- **Windows:** the installer is per-user (`%LOCALAPPDATA%\Programs\JControl`) and accepts
  `/S` for a silent run. It closes a running JControl first, keeps an existing firewall rule
  and starts JControl again afterwards, so an update asks for nothing. A file JControl
  downloads itself carries no Mark of the Web, so SmartScreen doesn't stop it.
- **Ubuntu:** a `.deb` installs as root, so the system's own password prompt (polkit, through
  `pkexec`) appears once per update. JControl itself still runs as the user.
- **macOS:** the app is a bundle the user dragged into a folder, usually Applications, with
  no installer. Replacing a bundle is two renames in its own folder, which the user can do
  without admin rights when that folder is theirs to write (Applications is, for an admin
  user, the default first account). A file JControl downloads itself isn't quarantined, so
  Gatekeeper doesn't ask again, and the permission grants stay with the unchanged signature.
  A running program's files can be renamed and deleted while it runs.

What data leaves the PC and when JControl asks for rights are maintainer tier
([ADR-0003](0003-decision-tiers.md)), and an accepted ADR changes only by being superseded
([R-DOC-008](../RULES.md#R-DOC-008)), so this ADR restates ADR-0021 in full.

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
    starts the new version: no prompt. On Ubuntu it installs the `.deb` with
    `pkexec apt-get install --no-remove` (one system password prompt), then starts the new
    version. apt fetches any new dependency from the system's own package sources, as any
    install does, and `--no-remove` stops it if the package would remove another one.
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
- **No elevation.** JControl runs as the signed-in user and never asks for admin rights for
  itself, so it can't type into Windows' secure desktop. Installing an update on Ubuntu is
  the one time it asks the system to, through the system's own prompt. A Mac update never
  asks, and never starts JControl as another user.
- The rules that enforce this are [R-NET-001](../RULES.md#R-NET-001) and
  [R-NET-003](../RULES.md#R-NET-003).

<a id="consequences"></a>
## Consequences

### Positive
- Updating a PC is two presses, with no prompt on Windows or macOS and one password on
  Ubuntu.
- A Mac update keeps every permission grant, and replaces the app only with a bundle that
  the release workflow signed with the project's key, so an asset uploaded or altered by
  anything but that workflow is refused.
- Nothing is sent anywhere until the user asks, and then only to GitHub (and, on Ubuntu,
  to the system's own package sources if a new version needs a new dependency).
- A stranger on the same LAN can't inject input, read the clipboard or send files without
  the user's Approve.

### Negative
- The update is as trustworthy as the maintainer's GitHub account, on every platform:
  anyone who can publish a release there can put code on every PC that presses Update. On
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
