//! The program runs as a database user that may not do everything. Most tests run as the owner, who may,
//! so a right that was forgotten in src/grants.sql shows only here.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;
use std::fs::{read_dir, read_to_string};
use std::path::Path;

use common::shape;
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

/// What no request and no job does, only the keeper. On AWS that is the functions Keeper and Migrate, which
/// sign in as harbor_owner. A server of one's own has a single user, who owns every table.
const OWNER_ONLY: [(&str, &str, &str); 11] = [
    ("hosted/keeper.rs", "platform.place", "clear: a copy of the demo has ended and its database is dropped"),
    ("hosted/teams/keeper.rs", "platform.team_database", "clear: a team's database is dropped, which only its owner can"),
    ("hosted/teams/copies.rs", "platform.team_copy", "forget_copies: a copy is too old"),
    ("hosted/teams/ending.rs", "platform.team_copy", "throw_away: a team has ended"),
    ("hosted/teams/ending.rs", "platform.team_restore", "throw_away: a team has ended"),
    ("hosted/teams/ending.rs", "platform.team_log", "throw_away: a team has ended"),
    ("hosted/teams/ending.rs", "platform.team", "throw_away: a team has ended"),
    ("copy.rs", "every table", "begin: a copy is put back into a team's new database, with its triggers off, which only the owner can do"),
    ("billing/demo/past.rs", "every table with days", "move_all: the days of a new demo are moved with the triggers off, which only the owner can do"),
    ("zones.rs", "platform.zone", "settle: the rules of the clocks come with an update and with nothing else"),
    ("zones.rs", "platform.zone_known", "settle: the same, for the rules of each release"),
];

/// Where the table is put in later, or stands apart from the words that hold its rows: the tables it can be.
const PUT_TOGETHER: [(&str, &str, &[&str]); 24] = [
    ("copy.rs", "{}", &["every table"]),
    ("billing/demo/past.rs", "{table}", &["every table with days"]),
    (
        "hosted/teams/ending.rs",
        "platform.{table}",
        &["platform.team_person", "platform.team_job", "platform.team_copy", "platform.team_restore", "platform.team_log"],
    ),
    ("moving_payments/settling.rs", "{table}", &["memberships.brought_price", "memberships.membership_freeze"]),
    ("routing.rs", "{table}", &["messages.message", "platform.webhook_delivery"]),
    // Asked of the database below.
    ("merge.rs", "{table}", &[]),
    ("billing/fees.rs", "FOR NO KEY UPDATE OF b SKIP LOCKED", &["bookings.booking"]),
    ("billing/payments.rs", "{PAY} WHERE id = $1 AND state = ANY($2) FOR UPDATE", &["billing.payment"]),
    ("billing/payments.rs", "{PAY} WHERE id = $1 FOR UPDATE", &["billing.payment"]),
    ("billing/shared_payouts.rs", "{WAITING} AND l.id = $1 FOR UPDATE OF l", &["billing.shared_line"]),
    ("content/mod.rs", "FOR UPDATE OF d", &["catalog.draft"]),
    ("content/release.rs", "FOR NO KEY UPDATE", &["catalog.release"]),
    (
        "imports.rs",
        "FOR UPDATE OF t",
        &[
            "platform.club",
            "people.person",
            "people.company",
            "people.person_external_ref",
            "people.person_contact",
            "people.household",
            "people.household_member",
            "people.relationship",
            "catalog.plan",
            "memberships.membership",
            "memberships.membership_person",
            "memberships.membership_freeze",
            "billing.payment_method",
            "billing.opening_balance",
            "memberships.brought_price",
            "billing.old_invoice",
            "billing.old_payment",
            "people.person_note",
            "bookings.activity",
            "bookings.space",
            "bookings.instructor",
            "bookings.pattern",
            "bookings.session",
            "bookings.booking",
        ],
    ),
    ("documents.rs", "FOR UPDATE", &["documents.template"]),
    ("keeping.rs", "{RULES} WHERE kind = $1 FOR UPDATE", &["documents.keep_rule"]),
    ("messages/mod.rs", "{ADAPTER} WHERE id = $1 FOR UPDATE", &["messages.adapter"]),
    ("messages/setup.rs", "{SETUP} FOR UPDATE", &["messages.setup"]),
    ("keys.rs", "{ROW} WHERE id = $1 FOR UPDATE", &["platform.api_key"]),
    ("moves/feeds.rs", "platform.{table}", &["platform.connection", "platform.app_connection"]),
    ("moves/turn.rs", "{} WHERE id = $1 FOR UPDATE", &["platform.move"]),
    ("moves/turn.rs", "{CHANGES} AND c.id = $2 FOR UPDATE OF c", &["platform.move_change"]),
    ("people.rs", "FOR UPDATE", &["people.person"]),
    ("staff.rs", "FOR UPDATE OF u", &["platform.staff_user"]),
    ("staff.rs", "FOR UPDATE OF r", &["platform.role"]),
];

/// Every text in the program, with the file it is in. The tests that stand at the end of a file are not the program.
fn texts(folder: &Path, root: &Path, out: &mut (Vec<String>, Vec<String>)) {
    for entry in read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            texts(&path, root, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let source = read_to_string(&path).unwrap().replace("\\\"", "''");
            for text in source.split("\n#[cfg(test)]\nmod ").next().unwrap().split('"') {
                out.0.push(path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/"));
                out.1.push(text.to_string());
            }
        }
    }
}

/// Who does what to which table. A row is held with the right to update it, which is needed only for the tables after `OF` where
/// that stands. Functions of the database count too, unless they run as their owner.
const USED: &str = r"
    WITH part AS (
        SELECT t.at, s.sql FROM unnest($1::text[], $2::text[]) t(at, sql), regexp_split_to_table(t.sql, ';') s(sql)
        UNION ALL
        SELECT 'function ' || p.oid::regprocedure, s.sql FROM pg_proc p, regexp_split_to_table(p.prosrc, ';') s(sql)
        WHERE p.pronamespace::regnamespace::text = ANY($3) AND NOT p.prosecdef),
      done AS (
        SELECT at, sql, m[1] AS does, m[2] AS name FROM part,
          regexp_matches(sql, '\m(DELETE\s+FROM|INSERT\s+INTO|MERGE\s+INTO|UPDATE|TRUNCATE)\s+(?:ONLY\s+)?([\w.{}]+)', 'g') m
        WHERE m[2] <> ALL('{SET,OF,SKIP,NOWAIT,ON,OR}')),
      held AS (SELECT at, regexp_replace(btrim(sql, E' \n'), '\s+', ' ', 'g') AS sql FROM part WHERE sql ~ '\mFOR (NO KEY UPDATE|UPDATE|SHARE|KEY SHARE)\M'),
      named AS (SELECT at, sql, m[1] AS name, sql !~ '\mFOR (NO KEY UPDATE|UPDATE|SHARE|KEY SHARE)\M(?! OF)' AND sql ~ ('\mOF (\w+, )*' || m[2] || '\M') AS its
        FROM held LEFT JOIN LATERAL regexp_matches(sql, '\m(?:FROM|JOIN) (\w+\.\w+)\M(?!\()(?: (?:AS )?(\w+))?', 'g') m ON true),
      meant AS (SELECT at, sql, name, its, bool_or(its) OVER (PARTITION BY at, sql) AS said FROM named)
    SELECT at, CASE left(does, 6) WHEN 'TRUNCA' THEN 'TRUNCATE' ELSE left(does, 6) END, name FROM done
    UNION SELECT at, 'UPDATE', name FROM done WHERE does LIKE 'INSERT%' AND sql LIKE '%DO UPDATE%'
    UNION SELECT at, 'UPDATE', coalesce(name, sql) FROM meant WHERE its OR said IS NOT TRUE";

/// The columns that `merge.rs` finds by itself, because they point at a person or an account, and whether it may write each.
const MERGED: &str = "
    SELECT DISTINCT k.conrelid::regclass::text || '.' || a.attname, has_column_privilege($1, k.conrelid, a.attnum, 'UPDATE') FROM pg_constraint k JOIN pg_class t ON t.oid = k.conrelid
      JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = k.conkey[1]
    WHERE k.contype = 'f' AND cardinality(k.conkey) = 1 AND t.relkind IN ('r', 'p') AND k.conparentid = 0
      AND (k.confrelid = 'people.person'::regclass AND k.conrelid <> 'people.person_merge'::regclass
        OR k.confrelid = 'billing.account'::regclass AND k.conrelid <> 'billing.ledger_entry'::regclass)";

#[sqlx::test]
async fn the_program_may_do_what_it_does(pool: PgPool) {
    let user = format!("harbor_rights_{}", Uuid::now_v7().simple());
    sqlx::query(AssertSqlSafe(format!("CREATE ROLE {user}"))).execute(&pool).await.unwrap();
    shape::grant(&pool, &user).await;

    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut all = (Vec::new(), Vec::new());
    texts(&src, &src, &mut all);
    let schemas = ["platform", "people", "catalog", "memberships", "billing", "bookings", "access", "desk", "documents", "messages", "members"];
    let used: Vec<(String, String, String)> = sqlx::query_as(USED).bind(&all.0).bind(&all.1).bind(&schemas[..]).fetch_all(&pool).await.unwrap();
    let merged: Vec<(String, bool)> = sqlx::query_as(MERGED).bind(&user).fetch_all(&pool).await.unwrap();
    assert!(used.len() > 300 && merged.len() > 20, "{} {}", used.len(), merged.len());

    let (mut asked, mut known, mut owners, mut wrong) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), Vec::new());
    wrong.extend(merged.into_iter().filter(|m| !m.1).map(|m| format!("merge.rs needs UPDATE on {}, which src/grants.sql does not give", m.0)));
    for (at, right, name) in used {
        match PUT_TOGETHER.iter().position(|(file, text, _)| *file == at && *text == name) {
            Some(n) => {
                known.insert(n);
                asked.extend(PUT_TOGETHER[n].2.iter().map(|table| (at.clone(), right.clone(), (*table).to_string())));
            }
            None => _ = asked.insert((at, right, name)),
        }
    }
    for (at, right, table) in asked {
        if let Some(n) = OWNER_ONLY.iter().position(|(file, name, _)| *file == at && *name == table) {
            owners.insert(n);
            continue;
        }
        let may: Option<bool> = sqlx::query_scalar("SELECT has_table_privilege($1, to_regclass($2)::oid, $3)")
            .bind(&user)
            .bind(&table)
            .bind(&right)
            .fetch_one(&pool)
            .await
            .unwrap_or_default();
        match may {
            Some(true) => {}
            Some(false) => wrong.push(format!("{at} needs {right} on {table}, which src/grants.sql does not give")),
            None => wrong.push(format!("{at}: which table is meant by \"{table}\"? Name it in PUT_TOGETHER")),
        }
    }
    sqlx::raw_sql(AssertSqlSafe(format!("DROP OWNED BY {user}; DROP ROLE {user}"))).execute(&pool).await.unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // A line that nothing needs any more would let something through one day.
    assert_eq!((known.len(), owners.len()), (PUT_TOGETHER.len(), OWNER_ONLY.len()), "{known:?} {owners:?}");
}

/// The same for DELETE, read from the text alone, also inside the functions of a database change.
mod in_the_text {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs::{read_dir, read_to_string};
    use std::path::Path;

    /// Deleted from only by the part that makes and ends teams, which works as another user.
    const OF_TEAMS: [&str; 5] = ["platform.place", "platform.team", "platform.team_copy", "platform.team_database", "platform.{table}"];

    /// The tables that a piece of SQL deletes from.
    fn deleted(sql: &str) -> Vec<String> {
        let words: Vec<&str> = sql.split_whitespace().filter(|w| *w != "ONLY").collect();
        let after = words.windows(3).filter(|w| w[0].ends_with("DELETE") && w[1] == "FROM").map(|w| w[2]);
        let table = |w: &str| w.chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '{' | '}')).collect::<String>();
        after.map(table).filter(|t| t.contains('.')).collect()
    }

    /// What the functions of a database change do with the rights of whoever calls them. The rest of it runs as the owner.
    fn bodies(change: &str) -> Vec<&str> {
        let parts: Vec<&str> = change.split("$$").collect();
        let as_caller = |at: usize| {
            let head = parts[at - 1].rsplit(';').next().unwrap();
            let tail = parts.get(at + 1).and_then(|t| t.split(';').next()).unwrap_or_default();
            head.contains("FUNCTION") && !head.contains("SECURITY DEFINER") && !tail.contains("SECURITY DEFINER")
        };
        (1..parts.len()).step_by(2).filter(|at| as_caller(*at)).map(|at| parts[at]).collect()
    }

    fn may_delete(grants: &str) -> BTreeSet<String> {
        let named = grants.split(';').filter_map(|s| s.split_once("GRANT DELETE ON ")?.1.split_once(" TO harbor_app"));
        named.flat_map(|(tables, _)| tables.split(',').map(|t| t.trim().to_string())).collect()
    }

    fn read(folder: &Path, end: &str, out: &mut Vec<(String, String)>) {
        for entry in read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                read(&path, end, out);
            } else if path.to_str().unwrap().ends_with(end) {
                out.push((path.file_name().unwrap().to_str().unwrap().into(), read_to_string(&path).unwrap()));
            }
        }
    }

    #[test]
    fn the_program_may_delete_wherever_it_does() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let (mut code, mut changes) = (Vec::new(), Vec::new());
        read(&here.join("src"), ".rs", &mut code);
        read(&here.join("migrations"), ".sql", &mut changes);
        let may = may_delete(&read_to_string(here.join("src/grants.sql")).unwrap());
        let mut missing: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
        let of_code = code.iter().flat_map(|(file, text)| deleted(text).into_iter().map(move |t| (t, file)));
        let of_changes = changes.iter().flat_map(|(file, text)| bodies(text).into_iter().flat_map(deleted).map(move |t| (t, file)));
        for (table, file) in of_code.chain(of_changes).filter(|(t, _)| !may.contains(t) && !OF_TEAMS.contains(&t.as_str())) {
            missing.entry(table).or_default().insert(file);
        }
        assert!(missing.is_empty(), "src/grants.sql lets harbor_app delete from none of these: {missing:#?}");
    }

    #[test]
    fn a_missing_right_is_found() {
        let change = "DELETE FROM people.by_owner; CREATE FUNCTION a() AS $$ WITH x AS (DELETE FROM ONLY people.one RETURNING 1) SELECT 1 $$;
            CREATE FUNCTION b() AS $$ DELETE\nFROM people.two; $$ LANGUAGE sql SECURITY DEFINER; DO $$ BEGIN DELETE FROM people.three; END $$;";
        assert_eq!(bodies(change).into_iter().flat_map(deleted).collect::<Vec<_>>(), ["people.one"]);
        assert_eq!(deleted("\"DELETE FROM people.four WHERE id = $1\""), ["people.four"]);
        let may = may_delete("GRANT DELETE ON a.b, c.d TO harbor_app;\nGRANT SELECT ON e.f TO harbor_app;");
        assert_eq!(may.into_iter().collect::<Vec<_>>(), ["a.b", "c.d"]);
    }
}
