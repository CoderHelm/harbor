#!/usr/bin/env bash
# Builds the site and puts it on AWS, in the account this terminal is signed in to.
#   infra/deploy.sh [<hosted zone id>] [--yes] [--built]
# The zone is needed only the first time. After that the stack knows it. --built takes dist as it is.
set -euo pipefail
cd "$(dirname "$0")/.."
ZONE="" YES="" BUILT=""
for word in "$@"; do
  case "$word" in
    --yes) YES=1 ;;
    --built) BUILT=1 ;;
    -*) echo "There is no option $word." >&2; exit 2 ;;
    *) ZONE="$word" ;;
  esac
done
export AWS_REGION=us-east-1 AWS_PAGER=""
STACK=harbor-site

# The log of a run on GitHub is public.
[ -n "${GITHUB_ACTIONS:-}" ] || echo "Account $(aws sts get-caller-identity --query Account --output text), stack $STACK, us-east-1"
if [ -z "$YES" ]; then
  read -r -p "Put the site there? (y/n) " answer
  [ "$answer" = "y" ] || exit 1
fi

[ -n "$BUILT" ] || npm run build
[ -f dist/index.html ] || { echo "There is no built site in dist." >&2; exit 1; }
stack() {
  if ! aws cloudformation deploy --stack-name "$STACK" --template-file infra/template.yaml ${ZONE:+--parameter-overrides "HostedZoneId=$ZONE"} --no-fail-on-empty-changeset; then
    echo "What AWS said:" >&2
    aws cloudformation describe-stack-events --stack-name "$STACK" --max-items 20 --query "StackEvents[?contains(ResourceStatus, 'FAILED')].[Timestamp, LogicalResourceId, ResourceStatusReason]" --output text >&2 || true
    exit 1
  fi
}
output() { aws cloudformation describe-stacks --stack-name "$STACK" --query "Stacks[0].Outputs[?OutputKey=='$1'].OutputValue" --output text; }
pages() {
  local BUCKET FOREVER FRESH
  BUCKET="s3://$(output Bucket)"

  # Files first and pages after, so no page ever points at a file that is not there yet. Old assets stay, for a page somebody still has open.
  FOREVER="public, max-age=31536000, immutable"
  aws s3 sync dist/assets "$BUCKET/assets" --cache-control "$FOREVER" --exclude "*.webp" --exclude "*.woff2" --only-show-errors
  aws s3 sync dist/assets "$BUCKET/assets" --cache-control "$FOREVER" --exclude "*" --include "*.webp" --content-type image/webp --only-show-errors
  aws s3 sync dist/assets "$BUCKET/assets" --cache-control "$FOREVER" --exclude "*" --include "*.woff2" --content-type font/woff2 --only-show-errors
  FRESH="public, max-age=0, must-revalidate"
  aws s3 sync dist "$BUCKET" --cache-control "$FRESH" --exclude "assets/*" --exclude "*.md" --exclude "*.txt" --only-show-errors
  aws s3 sync dist "$BUCKET" --cache-control "$FRESH" --exclude "*" --include "*.md" --content-type "text/markdown; charset=utf-8" --only-show-errors
  aws s3 sync dist "$BUCKET" --cache-control "$FRESH" --exclude "*" --include "*.txt" --content-type "text/plain; charset=utf-8" --only-show-errors
  aws cloudfront create-invalidation --distribution-id "$(output Distribution)" --paths "/*" --query Invalidation.Status --output text
  aws s3 sync dist "$BUCKET" --delete --size-only --exclude "assets/*" --only-show-errors
}

# The pages do not wait for the stack: when AWS refuses a change to it, the new pages are up all the same.
if [ -z "$ZONE" ] && aws cloudformation describe-stacks --stack-name "$STACK" > /dev/null 2>&1; then
  pages
  stack
else
  stack
  pages
fi
output Address
