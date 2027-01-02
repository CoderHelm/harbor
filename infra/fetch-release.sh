#!/usr/bin/env bash
# Fetches a release and checks that Harbor's own release workflow signed it for that version.
#   infra/fetch-release.sh v0.1.0 dist
set -euo pipefail
version=$1 out=$2
repo=${GITHUB_REPOSITORY:-CoderHelm/harbor}
[[ "$version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "$version is not a version like v1.2.3" >&2; exit 1; }
mkdir -p "$out"
gh release download "$version" --repo "$repo" --dir "$out" --pattern harbor.json --pattern harbor.zip --pattern latest.json --pattern harbor-install.tgz --pattern SHA256SUMS --pattern SHA256SUMS.sigstore.json
cosign verify-blob --bundle "$out/SHA256SUMS.sigstore.json" \
  --certificate-identity "https://github.com/$repo/.github/workflows/release.yml@refs/tags/$version" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-github-workflow-repository "$repo" --certificate-github-workflow-ref "refs/tags/$version" --certificate-github-workflow-trigger push "$out/SHA256SUMS"
(cd "$out" && sha256sum --check --strict --ignore-missing SHA256SUMS)
[ "$(jq -r .version "$out/latest.json")" = "$version" ] || { echo "The files are of another version." >&2; exit 1; }
