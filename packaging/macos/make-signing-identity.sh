#!/usr/bin/env bash
# Makes JControl's self-signed code-signing identity for macOS (ADR-0026): a new RSA key and a
# 20-year certificate for it, written together as PEM to one file.
#
#   packaging/macos/make-signing-identity.sh <out-file> [common-name]
#
# The maintainer runs it once, on any PC with OpenSSL 1.1 or later (Ubuntu's will do), and
# stores the file as the `MACOS_SIGNING_IDENTITY` secret of the `release-macos` environment
# (packaging/macos/README.md). Every Mac release must be signed with this same certificate:
# macOS ties its permission grants to the certificate's hash, so a new one makes every Mac ask
# for them again. Keep a copy offline. build.sh also calls it with a throwaway name for a dry
# run. Refuses to overwrite an existing file.
set -euo pipefail

out="${1:-}"
cn="${2:-JControl Code Signing}"
if [[ -z "$out" ]]; then
  echo "usage: make-signing-identity.sh <out-file> [common-name]" >&2
  exit 2
fi
if [[ -e "$out" ]]; then
  echo "make-signing-identity.sh: $out already exists; not overwriting a signing identity" >&2
  exit 1
fi
command -v openssl >/dev/null || { echo "make-signing-identity.sh: openssl not found" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
chmod 700 "$work"
cat > "$work/ext.cnf" <<CNF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $cn
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
subjectKeyIdentifier = hash
CNF

openssl req -x509 -newkey rsa:2048 -nodes -days 7305 -sha256 \
  -keyout "$work/key.pem" -out "$work/cert.pem" -config "$work/ext.cnf" 2>/dev/null

(umask 077 && cat "$work/key.pem" "$work/cert.pem" > "$out")

echo "Wrote $out (private key and certificate; keep it secret)."
openssl x509 -in "$work/cert.pem" -noout -subject -enddate
openssl x509 -in "$work/cert.pem" -noout -fingerprint -sha1
