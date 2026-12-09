<!-- @doc
id = "ADR-0021"
title = "Security and privacy: updates from the repo's releases"
kind = "adr"
status = "superseded"
superseded_by = "ADR-0027"
tier = "maintainer"
-->

# ADR-0021: Security and privacy: updates from the repo's releases

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0027](0027-mac-updates.md)
<!-- @generated end adr-status -->

> ADR-0012's decision, restated with one change: when the user presses **Check for updates**,
> JControl asks the repo's GitHub Releases for a newer version, and on **Update** it
> downloads that release's installer over HTTPS, checks it against the SHA-256 that GitHub
> lists for it, and installs it in place. It never checks by itself. It supersedes ADR-0012.

<a id="context"></a>
## Context
[ADR-0012](0012-security-and-privacy.md) keeps JControl off the internet entirely, update
checks included, so a new release means finding it on GitHub, downloading it and running the
installer again on every PC. The maintainer wants one button that checks the repo for a
newer release and installs it.

An updater runs code it fetched, so it decides who can put code on every PC that uses it.
What it can trust:

- **GitHub over HTTPS, pinned to this repo.** The repo name is compiled in, so nothing the
  user or a network can set points it elsewhere. Releases are published only on the
  maintainer's word ([ADR-0013](0013-distribution-and-compatibility.md)), and a draft isn't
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

How each installer can update in place:

- **Windows:** the installer is per-user (`%LOCALAPPDATA%\Programs\JControl`) and accepts
  `/S` for a silent run. It closes a running JControl first, keeps an existing firewall rule
  and starts JControl again afterwards, so an update asks for nothing. A file JControl
  downloads itself carries no Mark of the Web, so SmartScreen doesn't stop it.
- **Ubuntu:** a `.deb` installs as root, so the system's own password prompt (polkit, through
  `pkexec`) appears once per update. JControl itself still runs as the user.

What data leaves the PC and when JControl asks for rights are maintainer tier
([ADR-0003](0003-decision-tiers.md)), and an accepted ADR changes only by being superseded
([R-DOC-008](../RULES.md#R-DOC-008)), so this ADR restates ADR-0012 in full.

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
    (`JControl-<version>-setup.exe`, `jcontrol_<version>-1_amd64.deb`), over HTTPS with the
    OS's trusted certificates, following redirects only to GitHub's own hosts. It refuses the
    file unless its size and SHA-256 match what the API listed for it, and refuses a release
    whose file has no `digest`.
  - On Windows it runs the installer with `/S`, which closes JControl, installs over it and
    starts the new version: no prompt. On Ubuntu it installs the `.deb` with
    `pkexec apt-get install --no-remove` (one system password prompt), then starts the new
    version. apt fetches any new dependency from the system's own package sources, as any
    install does, and `--no-remove` stops it if the package would remove another one.
  - Downloads go to a folder only the user can write (`%LOCALAPPDATA%\JControl\updates`,
    `$XDG_CACHE_HOME/jcontrol/updates`), emptied before each download. A file that fails the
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
  the one time it asks the system to, through the system's own prompt.
- The rules that enforce this are [R-NET-001](../RULES.md#R-NET-001) and
  [R-NET-003](../RULES.md#R-NET-003).

<a id="consequences"></a>
## Consequences

### Positive
- Updating a PC is two presses, with no prompt on Windows and one password on Ubuntu.
- Nothing is sent anywhere until the user asks, and then only to GitHub (and, on Ubuntu,
  to the system's own package sources if a new version needs a new dependency).
- A stranger on the same LAN can't inject input, read the clipboard or send files without
  the user's Approve.

### Negative
- The update is as trustworthy as the maintainer's GitHub account: anyone who can publish a
  release there can put code on every PC that presses Update. A signing key the maintainer
  keeps off GitHub would close that; adding one is a later ADR.
- GitHub learns the PC's IP address and JControl's version when the user checks.
- Updating one PC before the others leaves them on different protocol versions, which refuse
  to connect until every PC is updated ([ADR-0013](0013-distribution-and-compatibility.md)).
- Approving without checking the fingerprint trusts whoever asked at that moment; the window
  is limited to while a PC is discoverable.
