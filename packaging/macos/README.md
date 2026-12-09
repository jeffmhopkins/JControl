<!-- @doc
id = "PKG-MACOS"
title = "Mac packaging and the signing secret"
kind = "runbook"
status = "active"
review_every = "180d"
-->

# Mac packaging and the signing secret

> How JControl.app is built, signed and zipped for a release, and the maintainer's one-time
> steps to make the signing certificate and store it where only a release can read it
> ([ADR-0029](../../docs/adr/0029-mac-release-file-preview.md)).

<a id="files"></a>
## Files
<!-- @section
covers = ["packaging/macos/**"]
depends_on = ["ADR-0029", "ADR-0028"]
-->

| File | What it is |
|---|---|
| `Info.plist` | The bundle's `Info.plist`; `build.sh` fills `@VERSION@` with the workspace version's `MAJOR.MINOR.PATCH` |
| `io.github.jeffmhopkins.jcontrol.plist` | The LaunchAgent that starts JControl at sign-in; JControl writes it with its own path in `@EXECUTABLE@` while Start at sign-in is on |
| `build.sh` | Builds `JControl.app` from a release binary, signs it, checks the signature and zips it |
| `make-signing-identity.sh` | Makes the self-signed code-signing key and certificate, once |

`build.sh` runs on macOS only, on GitHub's `macos-latest` runner in the release workflow:

```sh
cargo build --release --locked -p jcontrol --target aarch64-apple-darwin
MACOS_SIGNING_IDENTITY="$(cat identity.pem)" \
  packaging/macos/build.sh target/aarch64-apple-darwin/release/jcontrol dist
```

It writes `dist/JControl-<version>-macos-arm64.zip`. With `JC_MACOS_DRY_RUN=1` and no
identity set, it signs with a throwaway identity instead. Before it writes the `.zip` it
checks that the binary is arm64, that `Info.plist` lints, that
`codesign --verify --deep --strict` passes, and that the designated requirement is
`identifier "io.github.jeffmhopkins.jcontrol" and certificate leaf = H"<certificate SHA-1>"`;
then it unpacks the `.zip` and checks that copy again. Gatekeeper still rejects the app, as
ADR-0029 expects: the user's first launch needs "Open Anyway".

The release workflow's `macos` input, on by default, adds the `.zip` to a release, and its
`dry_run` input builds every file from any branch without making a release. Until a Mac
passes the M10 demos (M10-18), the release notes call the `.zip` an untested preview
([ADR-0029](../../docs/adr/0029-mac-release-file-preview.md)). A release run with `macos` on
fails at the Mac job until the [signing secret](#secret) exists.

<a id="secret"></a>
## Making the signing secret (maintainer, once)
<!-- @section
depends_on = ["ADR-0029"]
-->

The key and certificate are made once and used for every Mac release, for 20 years. macOS
ties each permission grant to the certificate's hash, so a new certificate, even one made
from the same key, makes every Mac user grant Input Monitoring, Accessibility and Screen
Recording again. No agent makes or sees the key. On any PC with OpenSSL and the GitHub CLI
(`gh`) signed in as the repo's owner, such as the Ubuntu PC:

1. **Make the identity**, from a checkout of the repo, into a file outside it:

   ```sh
   packaging/macos/make-signing-identity.sh ~/jcontrol-macos-signing.pem
   ```

   It prints the certificate's subject, its end date and its SHA-1. The file holds the
   private key, so it is written readable by you only.

2. **Create the `release-macos` environment**, which deploys from `main` only, so a workflow
   run on any other branch can't read its secrets:

   ```sh
   gh api -X PUT repos/jeffmhopkins/jcontrol/environments/release-macos \
     --input - <<'JSON'
   {"deployment_branch_policy": {"protected_branches": false, "custom_branch_policies": true}}
   JSON
   gh api -X POST repos/jeffmhopkins/jcontrol/environments/release-macos/deployment-branch-policies \
     -f name=main -f type=branch
   ```

   Or in the browser: Settings › Environments › New environment, named `release-macos`;
   under Deployment branches and tags, pick "Selected branches and tags" and add the branch
   `main`.

3. **Store the file as the environment's secret:**

   ```sh
   gh secret set MACOS_SIGNING_IDENTITY --env release-macos \
     --repo jeffmhopkins/jcontrol < ~/jcontrol-macos-signing.pem
   ```

   Or in the browser: Settings › Environments › `release-macos` › Add environment secret,
   named `MACOS_SIGNING_IDENTITY`, with the whole file pasted as its value. Don't make it a
   repository secret: every branch's workflows can read those.

4. **Keep a copy offline**, in a password manager or on a USB stick, then delete the working
   copy (`shred -u ~/jcontrol-macos-signing.pem`). GitHub never shows a secret again, and
   losing both copies costs every Mac user their permissions on the next update.

5. **Tell the project** the SHA-1 the script printed (it is public, not secret), so the first
   release run can be checked against it: `build.sh` prints the SHA-1 it signed with.

To rotate the certificate later, repeat the steps with a new file: that is the full cost
named above, so do it only if the key leaks.
