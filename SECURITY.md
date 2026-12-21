<!-- @doc
id = "SECURITY"
title = "Security policy"
kind = "guide"
status = "active"
review_every = "180d"
-->

# Security policy

> Report a vulnerability privately through the Security tab, never in a public issue.

<a id="reporting"></a>
## Reporting a vulnerability
<!-- @section
-->

Report a vulnerability privately, through the repository's **Security** tab ("Report a
vulnerability"), following GitHub's
[private reporting guide](https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability).
Include the affected version or commit, the steps to reproduce, and the impact you see.

> [!CAUTION]
> Never open a public issue for a vulnerability.

<a id="supported"></a>
## Supported versions
<!-- @section
-->

JControl is in alpha. Only the latest release, and the latest commit on `main`, get
security fixes; an older alpha is never patched, so update to the newest one.

<a id="posture"></a>
## Security posture
<!-- @section
-->

Everything between paired PCs is encrypted with mutual TLS 1.3 over QUIC: the hybrid
post-quantum X25519MLKEM768 key exchange, AES-256-GCM, and ECDSA P-384 identities pinned by
fingerprint after the user approves the pairing
([jc-net](docs/crates/jc-net.md#overview)). Nothing leaves the local network but the update
check the user asks for, from this repo's GitHub Releases. AI agent control is off until
the user turns it on and approves each agent; what an agent can reach, and where the OS
account is the trust boundary, is in the [user guide](docs/USER-GUIDE.md#mcp).

The rules are `R-SEC-*` in [docs/RULES.md](docs/RULES.md#security). The product's security
and privacy posture is in [docs/PRODUCT.md](docs/PRODUCT.md#never), set by the maintainer.
How the agents that build it treat untrusted text, approvals and secrets is in
[docs/SECURITY-AGENTS.md](docs/SECURITY-AGENTS.md).
