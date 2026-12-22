#!/usr/bin/env bash
# Builds the site and puts it on AWS, in the account this terminal is signed in to.
#   infra/deploy.sh <hosted zone id> [--yes]
set -euo pipefail
cd "$(dirname "$0")/.."
ZONE="${1:?Give the Route 53 hosted zone id of the domain}"
export AWS_REGION=us-east-1 AWS_PAGER=""
STACK=harbor-site

echo "Account $(aws sts get-caller-identity --query Account --output text), stack $STACK, us-east-1"
if [ "${2:-}" != "--yes" ]; then
  read -r -p "Put the site there? (y/n) " answer
  [ "$answer" = "y" ] || exit 1
fi

npm run build
aws cloudformation deploy --stack-name "$STACK" --template-file infra/template.yaml --parameter-overrides HostedZoneId="$ZONE" --no-fail-on-empty-changeset
output() { aws cloudformation describe-stacks --stack-name "$STACK" --query "Stacks[0].Outputs[?OutputKey=='$1'].OutputValue" --output text; }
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
output Address
