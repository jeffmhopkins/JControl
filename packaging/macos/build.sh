#!/usr/bin/env bash
# Builds JControl's Mac release file from a release jcontrol binary (M10-16, ADR-0026):
# JControl.app, signed with the self-signed identity, in JControl-<version>-macos-arm64.zip.
#
#   packaging/macos/build.sh [path/to/jcontrol] [out-dir]
#
# The binary defaults to target/aarch64-apple-darwin/release/jcontrol, then
# target/release/jcontrol; the out dir defaults to target/macos. Runs on macOS only: it needs
# codesign, security, plutil and ditto, and an OpenSSL that has `pkcs12 -macalg` (the
# Homebrew one on GitHub's macOS runners; macOS's own LibreSSL lacks it).
#
# The signing identity, a PEM private key and certificate as make-signing-identity.sh writes
# them, comes from the MACOS_SIGNING_IDENTITY environment variable. With JC_MACOS_DRY_RUN=1
# and no identity set, it signs with a throwaway identity made here and deleted on exit,
# so a dry run proves the packaging without the release secret. The key is only ever written
# to a private temporary folder and a temporary keychain, both deleted on exit, and is never
# printed.
#
# Checks before it writes the .zip: the binary is an arm64 Mach-O, Info.plist lints with no
# placeholder left, `codesign --verify --deep --strict` passes, and the designated requirement
# names the bundle id and the certificate. Then it unpacks the .zip again and verifies that
# copy too. Prints the .zip's path last.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
bundle_id="io.github.jeffmhopkins.jcontrol"

die() { echo "build.sh: $*" >&2; exit 1; }

# Take the signing identity out of the environment before anything else runs, so no child
# process but openssl, reading the private file below, ever sees the key.
identity_secret="${MACOS_SIGNING_IDENTITY:-}"
unset MACOS_SIGNING_IDENTITY

[[ "$(uname -s)" == Darwin ]] || die "builds the Mac app on macOS only"
for tool in codesign security plutil ditto lipo openssl shasum; do
  command -v "$tool" >/dev/null || die "$tool not found"
done

binary="${1:-}"
if [[ -z "$binary" ]]; then
  for candidate in "$root/target/aarch64-apple-darwin/release/jcontrol" \
                   "$root/target/release/jcontrol"; do
    if [[ -f "$candidate" ]]; then binary="$candidate"; break; fi
  done
fi
[[ -n "$binary" && -f "$binary" ]] ||
  die "no jcontrol binary found; build it with cargo build --release, or pass its path"
out_dir="${2:-$root/target/macos}"
mkdir -p "$out_dir"
out_dir="$(cd "$out_dir" && pwd)"

# Apple Silicon only (ADR-0023).
archs="$(lipo -archs "$binary" 2>/dev/null || true)"
[[ " $archs " == *" arm64 "* ]] || die "$binary isn't an arm64 Mach-O (archs: ${archs:-none})"

# The workspace version, from [workspace.package] in the root Cargo.toml. The bundle's version
# keys take MAJOR.MINOR.PATCH only; the .zip's name keeps any suffix.
version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\([^"]*\)".*/\1/p' "$root/Cargo.toml")"
[[ -n "$version" ]] || die "no version in [workspace.package] of $root/Cargo.toml"
core="${version%%[-+]*}"
[[ "$core" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version $version isn't MAJOR.MINOR.PATCH"

# The third-party notices must cover the crates this binary is built from (M7-6).
"$root/packaging/notices/check.sh"

work="$(mktemp -d)"
chmod 700 "$work"
keychain=""
search_list=()
cleanup() {
  if [[ -n "$keychain" ]]; then
    if ((${#search_list[@]})); then
      security list-keychains -d user -s "${search_list[@]}" || true
    fi
    security delete-keychain "$keychain" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT

# --- The bundle -------------------------------------------------------------------------
app="$work/JControl.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/licences"
sed "s/@VERSION@/$core/g" "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
if grep -q '@[A-Z_]*@' "$app/Contents/Info.plist"; then
  die "Info.plist still has a placeholder"
fi
printf 'APPL????' > "$app/Contents/PkgInfo"
cp "$binary" "$app/Contents/MacOS/jcontrol"
chmod 755 "$app/Contents/MacOS/jcontrol"
# The licence texts the app carries, as the Windows installer does (ADR-0016, M7-6).
cp "$root/LICENSE-MIT" "$root/LICENSE-APACHE" \
   "$root/crates/jcontrol/assets/fonts/OFL-Figtree.txt" \
   "$root/crates/jcontrol/assets/fonts/OFL-GeistMono.txt" \
   "$root/packaging/licences/AWS-LC.txt" \
   "$root/packaging/notices/THIRD-PARTY-NOTICES.txt" \
   "$app/Contents/Resources/licences/"

# --- The signing identity ---------------------------------------------------------------
identity_pem="$work/identity.pem"
if [[ -n "$identity_secret" ]]; then
  (umask 077 && printf '%s\n' "$identity_secret" > "$identity_pem")
  identity_secret=""
  echo "Signing with the release identity."
elif [[ "${JC_MACOS_DRY_RUN:-}" == 1 ]]; then
  "$here/make-signing-identity.sh" "$identity_pem" "JControl Dry Run Signing" >/dev/null
  echo "Dry run: signing with a throwaway identity, deleted on exit."
else
  die "MACOS_SIGNING_IDENTITY isn't set (set JC_MACOS_DRY_RUN=1 for a throwaway identity)"
fi
grep -q 'PRIVATE KEY-----' "$identity_pem" || die "the signing identity has no private key"
grep -q 'BEGIN CERTIFICATE' "$identity_pem" || die "the signing identity has no certificate"
openssl x509 -in "$identity_pem" -noout -subject -enddate
fingerprint="$(openssl x509 -in "$identity_pem" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g')"
[[ "$fingerprint" =~ ^[0-9A-F]{40}$ ]] || die "couldn't read the certificate's SHA-1"
echo "Certificate SHA-1: $fingerprint"

# macOS imports only the older PKCS#12 ciphers and MAC, which OpenSSL 3 and later no longer
# write by default (M10-3 spike). The password only joins the two steps on this runner.
pass="$(openssl rand -hex 24)"
openssl pkcs12 -export -inkey "$identity_pem" -in "$identity_pem" -out "$work/identity.p12" \
  -name "JControl" -passout "pass:$pass" \
  -certpbe PBE-SHA1-3DES -keypbe PBE-SHA1-3DES -macalg sha1
rm -f "$identity_pem"

keychain="$work/signing.keychain-db"
security create-keychain -p "$pass" "$keychain"
security set-keychain-settings "$keychain"   # no auto-lock during the build
security unlock-keychain -p "$pass" "$keychain"
security import "$work/identity.p12" -k "$keychain" -P "$pass" -T /usr/bin/codesign >/dev/null
rm -f "$work/identity.p12"
# Lets codesign use the key without a prompt.
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$pass" "$keychain" >/dev/null
# codesign finds an identity only in a keychain on the user's search list (M10-3 spike).
while IFS= read -r line; do
  line="${line#"${line%%[![:space:]]*}"}"; line="${line//\"/}"
  [[ -n "$line" ]] && search_list+=("$line")
done < <(security list-keychains -d user)
security list-keychains -d user -s "$keychain" ${search_list[@]+"${search_list[@]}"}

# --- Sign and check ---------------------------------------------------------------------
# Self-signed, so codesign calls the identity untrusted and still signs when named by hash.
codesign --force --sign "$fingerprint" --keychain "$keychain" --identifier "$bundle_id" \
  --options runtime --timestamp=none "$app"

check() {
  local target="$1"
  codesign --verify --deep --strict --verbose=2 "$target"
  local req
  req="$(codesign -d -r- "$target" 2>&1)"
  local want="designated => identifier \"$bundle_id\" and certificate leaf = H\"$(tr 'A-F' 'a-f' <<<"$fingerprint")\""
  grep -qxF "$want" <<<"$req" || die "unexpected designated requirement for $target: $req"
  echo "$want"
}
check "$app"
codesign -d --verbose=2 "$app" 2>&1 | grep -E '^(Identifier|Format|CodeDirectory|Authority|Signature)'

# --- Zip, then check the unpacked copy ---------------------------------------------------
zip="$out_dir/JControl-$version-macos-arm64.zip"
rm -f "$zip"
ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"
mkdir "$work/unzipped"
ditto -x -k "$zip" "$work/unzipped"
check "$work/unzipped/JControl.app"

(cd "$out_dir" && shasum -a 256 "$(basename "$zip")")
echo "$zip"
