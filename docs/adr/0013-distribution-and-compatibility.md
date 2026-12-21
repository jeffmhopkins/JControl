<!-- @doc
id = "ADR-0013"
title = "Distribution and compatibility"
kind = "adr"
status = "superseded"
superseded_by = "ADR-0026"
tier = "maintainer"
-->

# ADR-0013: Distribution and compatibility

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0026](0026-mac-release-file.md)
<!-- @generated end adr-status -->

> JControl ships free and unsigned on GitHub Releases, as alpha then beta, with no
> compatibility promise before 1.0.

<a id="context"></a>
## Context
The project is free forever, so there is no budget for code signing certificates, stores
or hosting. Distribution and public compatibility promises are maintainer tier
([ADR-0003](0003-decision-tiers.md)).

<a id="decision"></a>
## Decision
- **Channel:** the repo's GitHub Releases, published only on the maintainer's word: a Windows
  installer and an Ubuntu `.deb`. No store, package registry, domain or website.
- **Signing:** none paid. Windows builds are unsigned unless a free signing route is
  decided later.
- **Stages:** alpha releases until every feature works across the maintainer's three PCs,
  then a beta ([ADR-0010](0010-product-scope-and-platforms.md)).
- **Compatibility:** none promised before 1.0. Two PCs on different protocol versions refuse
  to connect, with a message naming both. From 1.0, PCs on the same major version always
  work together.
- **Accounts and CI:** no accounts needed; CI uses only the free GitHub-hosted runners a
  public repo gets.

<a id="consequences"></a>
## Consequences

### Positive
- No accounts, keys or costs to manage.

### Negative
- Windows SmartScreen warns on unsigned installers.
- Alpha users must keep all their PCs on the same version.
