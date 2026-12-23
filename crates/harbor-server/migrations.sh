#!/bin/bash
# Compares two databases: a new install, and one that ran every step of main first and the new steps after.
# They have to be the same, whatever the numbers of the new steps are. Needs psql and DATABASE_URL.
#   bash crates/harbor-server/migrations.sh <the commit that is in main>
set -euo pipefail
steps=crates/harbor-server/migrations
dir=$(mktemp -d)
base=${DATABASE_URL%/*}
run() { psql -X -q -v ON_ERROR_STOP=1 "$@"; }

changed=$(git diff --name-status --no-renames --diff-filter=a "$1" HEAD -- $steps)
[ -z "$changed" ] || { echo "::error::An installed Harbor has run this already. Put the change into a new file in $steps: $changed"; exit 1; }

git ls-tree --name-only "$1" $steps/ | sort > "$dir/before"
git ls-tree --name-only HEAD $steps/ | sort > "$dir/all"
comm -13 "$dir/before" "$dir/all" > "$dir/new"

lay() { # <database> <lists of files>
  run "$DATABASE_URL" -c "CREATE DATABASE $1"
  cat "${@:2}" | while read -r file; do run "$base/$1" --single-transaction -f "$file" > /dev/null < /dev/null; done
  run "$base/$1" -At > "$dir/$1" <<'SQL'
SELECT 'function ' || p.oid::regprocedure || ' ' || md5(pg_get_functiondef(p.oid)) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
 WHERE p.prokind IN ('f', 'p') AND n.nspname NOT IN ('pg_catalog', 'information_schema')
   AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e') ORDER BY 1;
SELECT 'column ' || attrelid::regclass || '.' || attname || ' ' || format_type(atttypid, atttypmod) || ' ' || attnotnull || ' ' || coalesce(pg_get_expr(d.adbin, d.adrelid), '')
  FROM pg_attribute a JOIN pg_class c ON c.oid = attrelid JOIN pg_namespace n ON n.oid = relnamespace
  LEFT JOIN pg_attrdef d ON d.adrelid = attrelid AND d.adnum = attnum
 WHERE attnum > 0 AND NOT attisdropped AND relkind IN ('r', 'p', 'v', 'm')
   AND nspname NOT IN ('pg_catalog', 'information_schema') AND nspname NOT LIKE 'pg_toast%' ORDER BY 1;
SELECT 'rule ' || conrelid::regclass || ' ' || pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid <> 0 ORDER BY 1;
SELECT 'index ' || indexdef FROM pg_indexes WHERE schemaname NOT IN ('pg_catalog', 'information_schema') ORDER BY 1;
SELECT 'trigger ' || pg_get_triggerdef(oid) FROM pg_trigger WHERE NOT tgisinternal ORDER BY 1;
SELECT 'view ' || c.oid::regclass || ' ' || md5(pg_get_viewdef(c.oid)) FROM pg_class c JOIN pg_namespace n ON n.oid = relnamespace
 WHERE relkind IN ('v', 'm') AND nspname NOT IN ('pg_catalog', 'information_schema') ORDER BY 1;
SQL
}
lay steps_new "$dir/all"
lay steps_updated "$dir/before" "$dir/new"
diff "$dir/steps_new" "$dir/steps_updated" || {
  echo "::error::A new install (<) and an updated one (>) differ. A new step has to come out the same after every step of main"
  exit 1
}
echo "$(wc -l < "$dir/new" | tr -d ' ') new steps, $(wc -l < "$dir/steps_new" | tr -d ' ') things are the same in a new install and an updated one"
