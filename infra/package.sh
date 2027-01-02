#!/usr/bin/env bash
# Builds everything a release holds. Build the web app first.
#   infra/package.sh v0.1.0 dist
# A release also gives the file infra/releases/notes.mjs wrote:
#   infra/package.sh v0.1.0 dist notes.json
set -euo pipefail
cd "$(dirname "$0")/.."
version=$1 out=$2 notes=${3:-}
# Amazon's certificate authorities for RDS. When they add one this hash changes: read what changed, then update it.
RDS_CA_SHA256=90a6f1a7978a1b1b096dca6c57511ca48d3b8cf052f8e704baf358f34ea2f21b
[ -f web/dist/index.html ] || { echo "Build web first." >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cargo zigbuild --locked --release --features aws --target aarch64-unknown-linux-musl --bin harbor
cp target/aarch64-unknown-linux-musl/release/harbor "$work/bootstrap"
curl --proto =https -fsSL --retry 5 -o "$work/rds.pem" https://truststore.pki.rds.amazonaws.com/global/global-bundle.pem
echo "$RDS_CA_SHA256  $work/rds.pem" | shasum -a 256 -c -
# The fonts that are too large to be a part of the program. Harbor reads them from the folder beside it.
mkdir "$work/fonts"
cp crates/harbor-server/fonts/large/* "$work/fonts/"
chmod 755 "$work/bootstrap" "$work/fonts" && chmod 644 "$work/rds.pem" "$work"/fonts/*
# The same files always make the same zip.
TZ=UTC touch -t 202001010000 "$work/bootstrap" "$work/rds.pem" "$work"/fonts/*
(cd "$work" && TZ=UTC zip -qX9 harbor.zip bootstrap rds.pem fonts/*)
# An install and an update each stop at 150 MB, so a release has to stay well below.
[ "$(wc -c < "$work/harbor.zip")" -lt 100000000 ] || { echo "harbor.zip is too large to be installed." >&2; exit 1; }

node infra/build.mjs --version "$version" --program "$work/harbor.zip" --out "$out" ${notes:+--notes "$notes"}
cp install.sh "$out/"
npm pack --silent --pack-destination "$work" >/dev/null
mv "$work"/harbor-install-*.tgz "$out/harbor-install.tgz"
(cd "$out" && shasum -a 256 harbor-install.tgz install.sh >> SHA256SUMS && shasum -a 256 -c SHA256SUMS)
