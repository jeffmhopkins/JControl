<!-- @doc
id = "ADR-0026"
title = "Distribution and compatibility: the Mac release file"
kind = "adr"
status = "superseded"
superseded_by = "ADR-0029"
tier = "maintainer"
-->

# ADR-0026: Distribution and compatibility: the Mac release file

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0029](0029-mac-release-file-preview.md)
<!-- @generated end adr-status -->

> ADR-0013's decision, restated with one change: a release may also carry `JControl.app` in a
> `.zip`, signed with one self-signed certificate whose key and certificate only the release
> workflow can read, and not notarized. No release carries it until a Mac passes the M10
> demos. It supersedes ADR-0013.

<a id="context"></a>
## Context
[ADR-0013](0013-distribution-and-compatibility.md) names the files a release carries: a
Windows installer and an Ubuntu `.deb`. [ADR-0024](0024-network-agents.md) added the headless
Linux binary for agents. [ADR-0023](0023-macos-support.md) adds macOS on Apple Silicon,
signed with a free self-signed certificate and not notarized, and leaves the Mac's release
file to a new ADR, since distribution is maintainer tier
([ADR-0003](0003-decision-tiers.md)). The plan is in
[macOS support](../design/macos.md#signing).

What the Mac file has to be:

- **An app bundle.** macOS keeps permission grants against a signed `.app` with a bundle id,
  and starts a menu bar app (`LSUIElement`) from one. A bare binary can't carry the
  `Info.plist` usage strings that Local Network and Screen Recording need.
- **A `.zip`, not a `.dmg` or `.pkg`.** Finder opens a `.zip` with a double-click; a `.pkg`
  installer would ask for an admin password, which ADR-0023 rules out, and a `.dmg` built on
  the runner adds a tool and a step for nothing the user needs. The one-click updater
  (M10-17) swaps the `.app` itself, so it needs only the bundle.
- **Signed with one certificate, for good.** The M10-3 spike showed the designated
  requirement pins the certificate's own hash, not just its key
  ([spike](../design/macos.md#signing)). Re-issuing the certificate, even from the same key,
  makes every Mac ask for its permissions again. So the key and the certificate are made
  once and kept together.
- **The secret where only a release can read it.** A repository secret is readable by any
  workflow run on any branch, and agents push branches under the maintainer's login. An
  environment secret whose environment allows only `main` is readable only by a job that
  runs from `main`, and the release workflow runs from `main` only.

<a id="decision"></a>
## Decision
- **Channel:** the repo's GitHub Releases, published only on the maintainer's word: a Windows
  installer, an Ubuntu `.deb`, the headless Linux binary and its `.sha256`, and, once a Mac
  has passed the M10 demos (M10-18), `JControl-<version>-macos-arm64.zip`. No store, package
  registry, domain or website.
- **The Mac file:** `JControl.app` in a `.zip` made with `ditto`, built for Apple Silicon
  only, with the `Info.plist` from `packaging/macos/` and the licence texts in
  `Contents/Resources/licences`. Opening it needs no admin rights; the user drags the app to
  Applications.
- **Signing:**
  - None paid. Windows builds are unsigned unless a free signing route is decided later.
  - The Mac app is signed with one self-signed code-signing certificate, with the hardened
    runtime and the bundle id as its identifier, and is not notarized. Its first launch needs
    "Open Anyway" in System Settings › Privacy & Security, once per download.
  - The maintainer makes the key and certificate, once, with a long life, and keeps a copy
    offline. They live in an environment secret of the `release-macos` environment, which
    allows deployments from `main` only. No agent sees the key.
  - A dry run of the release workflow, from any branch, signs with a throwaway certificate it
    makes and deletes, publishes nothing, and never reads the secret.
- **The Mac file is opt-in per release:** the release workflow builds and attaches it only when
  the run asks for it. Until M10-18 passes, no run asks.
- **Stages:** alpha releases until every feature works across the maintainer's three PCs,
  then a beta ([ADR-0023](0023-macos-support.md)).
- **Compatibility:** none promised before 1.0. Two PCs on different protocol versions refuse
  to connect, with a message naming both. From 1.0, PCs on the same major version always
  work together.
- **Accounts and CI:** no accounts needed; CI uses only the free GitHub-hosted runners a
  public repo gets.

<a id="consequences"></a>
## Consequences

### Positive
- No accounts, keys bought or costs to manage; the Mac file costs nothing either.
- Permission grants and the Keychain's trust survive every update, since every release is
  signed by the same certificate.
- A branch, an agent or a pull request can't read the signing key, and a dry run proves the
  packaging without it.

### Negative
- Windows SmartScreen warns on unsigned installers, and Gatekeeper blocks the Mac app's first
  launch until "Open Anyway".
- Alpha users must keep all their PCs on the same version.
- The signing key and certificate are the maintainer's to keep. Losing them, or letting the
  certificate expire, means a new certificate, and every Mac user grants the permissions
  again after the next update.
- Making the certificate and its environment is a manual step for the maintainer, once.
- Notarizing later needs the paid Apple Developer Program, an account, and a new ADR.
