#!/bin/sh
# Installs Harbor in your own AWS account.
#
#   curl -fsSL https://github.com/CoderHelm/harbor/releases/latest/download/install.sh | sh
#
# Downloads the installer of the newest release (or of $HARBOR_VERSION), checks that Harbor's own
# release workflow signed it, and starts it. Nothing is installed on this machine. Without cosign
# or the GitHub CLI to check the signature, nothing runs.
set -eu

REPO="CoderHelm/harbor"
VERSION="${HARBOR_VERSION:-latest}"

stop() { echo "$1" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || stop "Install $2 first: $3"; }
need node "Node.js 20 or newer" "https://nodejs.org/"
need npx "npm, which comes with Node.js" "https://nodejs.org/"
need aws "the AWS CLI, version 2" "https://docs.aws.amazon.com/cli/latest/userguide/getting-started-install.html"
need curl "curl" "your package manager"
[ "$(node -p 'process.versions.node.split(".")[0]')" -ge 20 ] || stop "Node.js 20 or newer is needed. This is $(node --version)."

# No file here is larger than a few hundred kilobytes.
get() { curl --connect-timeout 20 --max-time 120 --max-filesize 5000000 --proto =https --proto-redir =https --tlsv1.2 -fsSL --retry 5 --retry-delay 2 "$@"; }

# The signature names one release, so "latest" is turned into it first.
if [ "$VERSION" = latest ]; then
  VERSION=$(get "https://github.com/$REPO/releases/latest/download/latest.json" | node -e 'let s="";process.stdin.on("data",(d)=>(s+=d)).on("end",()=>process.stdout.write(JSON.parse(s).version))')
fi
echo "$VERSION" | grep -Eq '^v[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}$' || stop "\"$VERSION\" is not a release of Harbor."

dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
for file in harbor-install.tgz SHA256SUMS SHA256SUMS.sigstore.json; do
  get -o "$dir/$file" "https://github.com/$REPO/releases/download/$VERSION/$file"
done

if command -v cosign >/dev/null 2>&1; then
  cosign verify-blob --bundle "$dir/SHA256SUMS.sigstore.json" \
    --certificate-identity "https://github.com/$REPO/.github/workflows/release.yml@refs/tags/$VERSION" \
    --certificate-oidc-issuer https://token.actions.githubusercontent.com \
    --certificate-github-workflow-repository "$REPO" --certificate-github-workflow-ref "refs/tags/$VERSION" --certificate-github-workflow-trigger push \
    "$dir/SHA256SUMS" >/dev/null 2>&1 || stop "The signature of $VERSION is not right. Not running it."
elif command -v gh >/dev/null 2>&1; then
  gh attestation verify "$dir/SHA256SUMS" --repo "$REPO" --signer-workflow "$REPO/.github/workflows/release.yml" --source-ref "refs/tags/$VERSION" >/dev/null 2>&1 \
    || stop "The signature of $VERSION could not be checked with gh. Not running it."
else
  stop "Install cosign (https://docs.sigstore.dev/cosign/system_config/installation/) or the GitHub CLI (https://cli.github.com/) so the signature can be checked."
fi

want=$(grep '  harbor-install.tgz$' "$dir/SHA256SUMS" | cut -d' ' -f1)
got=$(node -e 'process.stdout.write(require("crypto").createHash("sha256").update(require("fs").readFileSync(process.argv[1])).digest("hex"))' "$dir/harbor-install.tgz")
[ -n "$want" ] && [ "$want" = "$got" ] || stop "The installer is not the one that was released. Not running it."
echo "Harbor $VERSION, signed by its release workflow."

# The script itself may come from a pipe, so questions are read from the terminal.
npx --yes --package "$dir/harbor-install.tgz" harbor-install --version "$VERSION" "$@" < /dev/tty
