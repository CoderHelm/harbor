//! What a database is made of, to compare two that came to it in different ways.

use std::collections::BTreeMap;

use futures_util::TryStreamExt;
use harbor::db::MIGRATIONS;
use sqlx::migrate::Migrator;
use sqlx::{AssertSqlSafe, PgPool};

/// The changes that installations out there may have and no others. A later change may carry a lower
/// number than the last of these, and then a new installation makes it earlier than an updated one.
pub const BEFORE: [i64; 11] = [1, 2, 3, 5, 6, 7, 9, 12, 22, 25, 26];

/// Harbor's own schemas, and what no extension brought.
const OURS: &str = "WITH ours AS (SELECT oid, nspname, nspowner, nspacl FROM pg_namespace WHERE nspname NOT LIKE 'pg\\_%' AND nspname <> 'information_schema'),
  class AS (SELECT c.*, format('%s.%s', n.nspname, c.relname) AS called FROM pg_class c JOIN ours n ON n.oid = c.relnamespace),
  proc AS (SELECT p.*, format('%s.%s(%s)', n.nspname, p.proname, pg_get_function_identity_arguments(p.oid)) AS called FROM pg_proc p JOIN ours n ON n.oid = p.pronamespace
    WHERE NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e')),
  acl AS (SELECT 'schema ' || nspname AS called, coalesce(nspacl, acldefault('n', nspowner)) AS acl FROM ours
    UNION ALL SELECT 'table ' || called, coalesce(relacl, acldefault(CASE relkind WHEN 'S' THEN 's'::\"char\" ELSE 'r'::\"char\" END, relowner)) FROM class WHERE relkind IN ('r', 'p', 'v', 'm', 'S')
    UNION ALL SELECT 'column ' || called || '.' || attname, attacl FROM class JOIN pg_attribute a ON a.attrelid = class.oid WHERE attacl IS NOT NULL AND NOT attisdropped
    UNION ALL SELECT 'function ' || called, coalesce(proacl, acldefault('f', proowner)) FROM proc)";

const PARTS: [&str; 11] = [
    "SELECT 'schema ' || nspname, pg_get_userbyid(nspowner)::text FROM ours",
    "SELECT 'extension ' || extname, extversion FROM pg_extension",
    "SELECT 'table ' || called, concat_ws(' ', relkind, relpersistence, relrowsecurity, relforcerowsecurity, relreplident, reloptions::text, pg_get_userbyid(relowner)) FROM class WHERE relkind IN ('r', 'p', 'v', 'm', 'S')",
    "SELECT 'column ' || called || '.' || attname, concat_ws(' ', format_type(atttypid, atttypmod), CASE WHEN attnotnull THEN 'not null' END, 'default ' || pg_get_expr(d.adbin, d.adrelid), attidentity, attgenerated, attcollation::regcollation::text)
     FROM class JOIN pg_attribute a ON a.attrelid = class.oid AND a.attnum > 0 AND NOT a.attisdropped LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum WHERE relkind IN ('r', 'p', 'v', 'm')",
    "SELECT 'constraint ' || called || ' ' || conname, concat_ws(' ', pg_get_constraintdef(k.oid), convalidated) FROM class JOIN pg_constraint k ON k.conrelid = class.oid",
    "SELECT 'index ' || called, concat_ws(' ', pg_get_indexdef(i.indexrelid), indisvalid) FROM class JOIN pg_index i ON i.indexrelid = class.oid",
    "SELECT 'trigger ' || called || ' ' || tgname, concat_ws(' ', pg_get_triggerdef(t.oid), tgenabled) FROM class JOIN pg_trigger t ON t.tgrelid = class.oid WHERE NOT tgisinternal",
    "SELECT 'function ' || called, pg_get_functiondef(oid) FROM proc WHERE prokind <> 'a'",
    "SELECT 'view ' || called, pg_get_viewdef(oid) FROM class WHERE relkind IN ('v', 'm')",
    "SELECT 'policy ' || schemaname || '.' || tablename || ' ' || policyname, to_jsonb(p)::text FROM pg_policies p",
    "SELECT 'rights to ' || called || ' of ' || CASE WHEN a.grantee = 0 THEN 'everybody' ELSE pg_get_userbyid(a.grantee)::text END, string_agg(a.privilege_type || CASE WHEN a.is_grantable THEN ' and to give it on' ELSE '' END, ', ' ORDER BY a.privilege_type)
     FROM acl, aclexplode(acl.acl) a GROUP BY called, a.grantee",
];

pub type Shape = BTreeMap<String, String>;

/// Everything a database is made of, each thing by its name, and the rows it begins with.
pub async fn shape(pool: &PgPool) -> Shape {
    let mut out = Shape::new();
    for part in PARTS {
        let found: Vec<(String, String)> = sqlx::query_as(AssertSqlSafe(format!("{OURS} {part}"))).fetch_all(pool).await.unwrap();
        out.extend(found);
    }
    assert!(out.len() > 1000 && out.keys().any(|k| k.starts_with("rights to table")), "{}", out.len());
    out
}

/// What two databases do not have in common, by name.
pub fn differ(new: &Shape, updated: &Shape) -> Vec<String> {
    let names: std::collections::BTreeSet<&String> = new.keys().chain(updated.keys()).collect();
    let say = |of: Option<&String>| of.cloned().unwrap_or_else(|| "is missing".into());
    names
        .into_iter()
        .filter(|n| new.get(*n) != updated.get(*n))
        .map(|n| format!("{n}\n  new: {}\n  updated: {}", say(new.get(n)), say(updated.get(n))))
        .collect()
}

/// The rows of every table, without the ids and times that each database gets for itself.
pub async fn rows(pool: &PgPool) -> Shape {
    let tables: Vec<(String, Vec<String>)> = sqlx::query_as(
        "SELECT format('%I.%I', n.nspname, c.relname), coalesce(array_agg(a.attname::text) FILTER (WHERE a.atttypid IN ('uuid'::regtype, 'timestamptz'::regtype)), '{}')
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
         WHERE c.relkind = 'r' AND n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema' AND c.relname <> '_sqlx_migrations' GROUP BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut out = Shape::new();
    for (table, mut own) in tables {
        // Made by chance for each database, like the ids and the times.
        if table == "members.setting" {
            own.push("proof_key".into());
        }
        let sql = format!("SELECT coalesce(string_agg((to_jsonb(t) - $1)::text, E'\\n' ORDER BY (to_jsonb(t) - $1)::text), '') FROM {table} t");
        out.insert(format!("rows of {table}"), sqlx::query_scalar(AssertSqlSafe(sql)).bind(own).fetch_one(pool).await.unwrap());
    }
    out
}

/// Makes the database of an installation that is there already.
pub async fn begin_before(pool: &PgPool) {
    let changes: Vec<_> = MIGRATIONS.iter().filter(|m| BEFORE.contains(&m.version)).cloned().collect();
    assert_eq!(changes.len(), BEFORE.len(), "a change that was given out is gone");
    Migrator::with_migrations(changes).run(pool).await.unwrap();
}

/// Lets a user in as far as the tables that are there go.
pub async fn grant(pool: &PgPool, user: &str) {
    for one in include_str!("../../src/grants.sql").replace("harbor_app", user).split_inclusive(';') {
        if let Err(e) = sqlx::raw_sql(AssertSqlSafe(one.to_string())).execute(pool).await {
            // Only something that a later change brings may be missing.
            let code = e.as_database_error().and_then(|d| d.code()).unwrap_or_default().to_string();
            assert!(["42P01", "3F000", "42883"].contains(&code.as_str()), "{one}: {e}");
        }
    }
}

/// Takes everything out of a database.
pub async fn empty(pool: &PgPool) {
    let sql =
        "SELECT format('DROP SCHEMA %I CASCADE', nspname) FROM pg_namespace WHERE nspname NOT LIKE 'pg\\_%' AND nspname NOT IN ('information_schema', 'public')
               UNION ALL SELECT format('DROP EXTENSION %I CASCADE', extname) FROM pg_extension WHERE extname <> 'plpgsql'
               UNION ALL SELECT 'DROP TABLE public._sqlx_migrations'";
    for one in sqlx::query_scalar::<_, String>(sql).fetch_all(pool).await.unwrap() {
        sqlx::query(AssertSqlSafe(one)).execute(pool).await.unwrap();
    }
}

/// Puts the rows of one database in another that has fewer tables and columns, as far as there is a place for them.
pub async fn pour(from: &PgPool, into: &PgPool) {
    let places = "SELECT format('%I.%I', n.nspname, c.relname), array_agg(quote_ident(a.attname) ORDER BY a.attname)
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped AND a.attgenerated = ''
         WHERE c.relkind = 'r' AND n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema' AND c.relname <> '_sqlx_migrations' GROUP BY 1";
    let there: BTreeMap<String, Vec<String>> = sqlx::query_as(places).fetch_all(from).await.unwrap().into_iter().collect();
    let wanted: Vec<(String, Vec<String>)> = sqlx::query_as(places).fetch_all(into).await.unwrap();
    let mut from = from.acquire().await.unwrap();
    let mut tx = into.begin().await.unwrap();
    // No trigger and no link between tables is looked at, so the order does not matter.
    sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    let all: Vec<&str> = wanted.iter().map(|t| t.0.as_str()).collect();
    sqlx::query(AssertSqlSafe(format!("TRUNCATE {}", all.join(", ")))).execute(&mut *tx).await.unwrap();
    for (table, columns) in &wanted {
        let Some(known) = there.get(table) else { continue };
        let columns = columns.iter().filter(|c| known.contains(c)).cloned().collect::<Vec<_>>().join(", ");
        let rows: Vec<_> = from.copy_out_raw(&format!("COPY (SELECT {columns} FROM {table}) TO STDOUT")).await.unwrap().try_collect().await.unwrap();
        let mut to = tx.copy_in_raw(&format!("COPY {table} ({columns}) FROM STDIN")).await.unwrap();
        for row in rows {
            to.send(row).await.unwrap();
        }
        to.finish().await.unwrap_or_else(|e| panic!("{table}: {e}"));
    }
    let counted: Vec<(String, i64)> =
        sqlx::query_as("SELECT format('%I.%I', schemaname, sequencename), last_value FROM pg_sequences WHERE last_value IS NOT NULL")
            .fetch_all(&mut *from)
            .await
            .unwrap();
    for (name, last) in counted {
        sqlx::query("SELECT setval(to_regclass($1), $2) WHERE to_regclass($1) IS NOT NULL").bind(name).bind(last).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
}
