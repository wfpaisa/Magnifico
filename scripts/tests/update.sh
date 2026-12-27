#!/usr/bin/env bash
set -euo pipefail
script=$(realpath "$(dirname "$0")/../update.sh")
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
openssl genpkey -algorithm ED25519 -out private.pem
openssl pkey -in private.pem -pubout -out key.pem
file=magnifico-2.0.0-x86_64.AppImage
echo old > test.AppImage
echo new > "$file"
sha256sum "$file" > SHA256SUMS
openssl pkeyutl -sign -inkey private.pem -rawin -in SHA256SUMS -out SHA256SUMS.sig
apply() { bash "$script" install 2.0.0 "$tmp/test.AppImage"; }
apply
[[ $(cat test.AppImage) == new && $(cat test.AppImage.previous) == old ]]
echo corrupt > "$file"
if apply; then exit 1; fi
sha256sum "$file" > SHA256SUMS
if apply; then exit 1; fi
[[ $(cat test.AppImage) == new ]]
