//! What a club can promise about data: that everything held about a person is known, and that a copy has all of it and
//! nothing about anybody else.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::desk::{Place, email, id, member, person, place};
use common::{Reply, with_person};
use harbor::app::Job;
use harbor::privacy::held::{self, End, Held};
use harbor::privacy::{self, copy};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool, Row};
use uuid::Uuid;

/// Columns that point at a person and do not make the row one about them. Each with why.
const POINTS_ONLY: &[(&str, &str, &str)] = &[
    ("people.person", "merged_into", "the record that was kept, which `ids` follows"),
    ("platform.export", "given_to", "the guardian who got the copy of a child"),
    ("bookings.enrolment", "booked_by_id", "who booked a course for somebody else"),
    ("documents.withdrawal", "said_by", "who took back a paper about somebody else"),
    ("messages.consent", "given_by_id", "the guardian who agreed for a child, by id only"),
    ("privacy.consent", "given_by_id", "the guardian who agreed for a child, by id only"),
];

/// Two records become one by changing every column that points at a person, so the program has to be allowed to.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_program_may_move_what_follows_a_merge(pool: PgPool) {
    let mut tx = pool.begin().await.unwrap();
    // It is gone again with the transaction.
    sqlx::raw_sql("CREATE ROLE harbor_rights NOLOGIN").execute(&mut *tx).await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(include_str!("../src/grants.sql").replace("harbor_app", "harbor_rights"))).execute(&mut *tx).await.unwrap();
    let cannot: Vec<String> = sqlx::query_scalar(
        "SELECT k.conrelid::regclass || '.' || a.attname FROM pg_constraint k JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = k.conkey[1]
         WHERE k.contype = 'f' AND k.confrelid = 'people.person'::regclass AND cardinality(k.conkey) = 1 AND k.conrelid <> 'people.person_merge'::regclass
           AND NOT has_column_privilege('harbor_rights', k.conrelid, a.attnum, 'UPDATE') ORDER BY 1",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert!(cannot.is_empty(), "{cannot:?} cannot follow a person whose two records become one: add them to src/grants.sql");
}

/// A table or a column that is new belongs in crates/harbor-server/src/privacy/held, in the list of its part.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_table_and_column_is_in_the_list(pool: PgPool) {
    let rows: Vec<(String, Vec<String>)> = sqlx::query_as(
        "SELECT n.nspname || '.' || t.relname, coalesce(array_agg(a.attname::text ORDER BY a.attnum) FILTER (WHERE ty.typname IN ('text', 'json', 'jsonb', 'bytea', '_text', 'varchar', 'inet', 'cidr', '_jsonb', '_bytea')), '{}')
         FROM pg_class t JOIN pg_namespace n ON n.oid = t.relnamespace JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum > 0 AND NOT a.attisdropped JOIN pg_type ty ON ty.oid = a.atttypid
         WHERE t.relkind IN ('r', 'p') AND NOT t.relispartition AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_' AND t.relname <> '_sqlx_migrations' GROUP BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut wrong = Vec::new();
    let mut list: BTreeMap<&str, &Held> = BTreeMap::new();
    for h in held::all() {
        if list.insert(h.table, h).is_some() {
            wrong.push(format!("{} is in the list twice", h.table));
        }
        if h.is_about_a_person() == matches!(h.end, End::NotAPerson) && h.see.is_empty() {
            wrong.push(format!("{} says nothing about what becomes of it", h.table));
        }
    }
    for (table, there) in &rows {
        let Some(h) = list.remove(table.as_str()) else {
            wrong.push(format!("{table} is in no list"));
            continue;
        };
        for c in h.keeps.split_whitespace().filter(|c| !h.columns().contains(c)) {
            wrong.push(format!("{table}.{c} is kept, and nobody said what it is"));
        }
        let known = h.columns();
        let (known_set, there): (BTreeSet<&str>, BTreeSet<&str>) = (known.iter().copied().collect(), there.iter().map(String::as_str).collect());
        if known_set.len() != known.len() {
            wrong.push(format!("{table} has a column in two places"));
        }
        for c in there.difference(&known_set) {
            wrong.push(format!("{table}.{c} was never looked at"));
        }
        for c in known_set.difference(&there) {
            wrong.push(format!("{table}.{c} is in the list and not in the database"));
        }
    }
    wrong.extend(list.keys().map(|t| format!("{t} is in the list and not in the database")));
    let mut db = pool.acquire().await.unwrap();
    for (table, column) in copy::pointers(&mut db).await.unwrap() {
        let Some(h) = held::all().find(|h| h.table == table) else { continue };
        let named = |sql: &str| sql.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == column);
        if !named(h.of) && !named(h.see) && !POINTS_ONLY.iter().any(|(t, c, _)| (*t, *c) == (table.as_str(), column.as_str())) {
            wrong.push(format!("{table}.{column} points at a person, and its list does not say whether the row is about them"));
        }
    }
    // What the list says is SQL the database understands.
    for h in held::all() {
        for what in [h.of, h.see, h.mine].into_iter().filter(|w| !w.is_empty()) {
            let sql = format!("EXPLAIN SELECT 1 FROM {} t WHERE {}", h.table, what.replace("$1", "'{}'::uuid[]"));
            if let Err(e) = sqlx::query(AssertSqlSafe(sql)).fetch_all(&mut *db).await {
                wrong.push(format!("{}: {e}", h.table));
            }
        }
        let sets = match h.end {
            End::Loose(sets) => sets.to_vec(),
            End::Books(now, later) => [now, later].concat(),
            _ => Vec::new(),
        };
        for (column, to) in sets {
            if let Err(e) = sqlx::query(AssertSqlSafe(format!("EXPLAIN UPDATE {} SET {column} = {to}", h.table))).fetch_all(&mut *db).await {
                wrong.push(format!("{}.{column}: {e}", h.table));
            }
        }
    }
    assert!(wrong.is_empty(), "{} things to put right:\n{}", wrong.len(), wrong.join("\n"));
}

/// To write it anew: take what this prints between the two lines.
#[test]
fn the_page_in_the_docs_is_current() {
    let (page, there) = (held::page::written(), std::fs::read_to_string("../../docs/what-harbor-holds.md").unwrap_or_default());
    assert!(page == there, "docs/what-harbor-holds.md is not current.\n-----8<-----\n{page}-----8<-----");
}

/// The files of a copy, by name, as text.
async fn copied(p: &Place, r: &Reply) -> BTreeMap<String, String> {
    assert_eq!(r.status, 202, "{}", r.body);
    p.app.run(Job::Export(id(&r.body)), None).await.unwrap();
    let row = sqlx::query("SELECT state, object_key FROM platform.export WHERE id = $1").bind(id(&r.body)).fetch_one(&p.app.pool).await.unwrap();
    assert_eq!(row.get::<String, _>("state"), "done");
    let bytes = p.app.files.get(&row.get::<String, _>("object_key")).await.unwrap().unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    names
        .into_iter()
        .map(|n| {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut zip.by_name(&n).unwrap(), &mut bytes).unwrap();
            (n, String::from_utf8_lossy(&bytes).into_owned())
        })
        .collect()
}

async fn note(p: &Place, who: Uuid, body: &str) -> Uuid {
    let note = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person_note (id, person_id, body, author) VALUES ($1, $2, $3, 'Robin Quill')")
        .bind(note)
        .bind(who)
        .bind(body)
        .execute(&p.app.pool)
        .await
        .unwrap();
    note
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_has_everything_about_a_person_and_nothing_about_others(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let cory = person(db, p.club, "Coriander", "1981-04-05").await;
    sqlx::query("UPDATE people.person SET last_name = 'Saltmarsh', preferred_name = 'Cory' WHERE id = $1").bind(cory).execute(db).await.unwrap();
    email(db, cory, "cory.saltmarsh@example.com").await;
    let home = Uuid::now_v7();
    sqlx::query("INSERT INTO people.household (id, name, primary_person_id) VALUES ($1, 'The house by the pier', $2)")
        .bind(home)
        .bind(p.ada)
        .execute(db)
        .await
        .unwrap();
    for who in [p.ada, cory] {
        sqlx::query("INSERT INTO people.household_member (id, household_id, person_id, role) VALUES ($1, $2, $3, 'partner')")
            .bind(Uuid::now_v7())
            .bind(home)
            .bind(who)
            .execute(db)
            .await
            .unwrap();
    }
    // Cory pays for a membership that covers Ada too.
    member(db, cory, &[cory, p.ada], p.club, p.plan, "active").await;
    let kept = note(&p, p.ada, "Swims with Coriander Saltmarsh, reach them at cory.saltmarsh@example.com").await;
    let named = note(&p, p.ada, "Says that Cory was rude at the desk").await;
    note(&p, cory, "A marker that is only about Coriander: zebrafish").await;

    let staff = with_person(&p.app, &["export.read", "health.read"]).await.with("idempotency-key", common::A_NEW_KEY);
    let key = common::with_key(&p.app, &["export.read", "health.read"]).await.with("idempotency-key", common::A_NEW_KEY);
    let export = format!("/v1/people/{}/export", p.ada);
    let refused = key.send("POST", &export, None).await;
    assert_eq!((refused.status.as_u16(), refused.body["detail"].as_str().unwrap()), (403, "Only a person who signed in can do this. A key cannot."));

    // Staff read what was written by hand first, and leave out what is about somebody else.
    let texts = staff.get(&format!("{export}/texts")).await;
    let keys: Vec<&str> = texts.body.as_array().unwrap().iter().map(|t| t["key"].as_str().unwrap()).collect();
    let (kept, named) = (format!("people.person_note:{kept}"), format!("people.person_note:{named}"));
    assert!(keys.contains(&kept.as_str()) && keys.contains(&named.as_str()), "{}", texts.body);
    let r = staff.send("POST", &export, Some(json!({ "leave_out": [named] }))).await;
    let files = copied(&p, &r).await;
    let all: String = files.values().cloned().collect();
    for (other, word) in [
        ("the name", "Saltmarsh"),
        ("the address", "cory.saltmarsh"),
        ("the id", &cory.to_string()),
        ("a note", "zebrafish"),
        ("who wrote it", "Robin Quill"),
        ("what was left out", "rude"),
    ] {
        assert!(
            !all.contains(word),
            "{other} of another person is in {:?}",
            files.iter().filter(|(_, t)| t.contains(word)).map(|(n, _)| n).collect::<Vec<_>>()
        );
    }
    let said: Value = serde_json::from_str(&files["data/people.person_note.json"]).unwrap();
    assert!(said[0]["body"].as_str().unwrap().starts_with("Swims with another person"), "{said}");
    assert!(files["data/people.person_contact.json"].contains("ada@example.com") && files["data/memberships.membership.json"].contains("active"));
    let page = &files["Your data.html"];
    for there in ["Ada Moss", "ada@example.com", "The house by the pier", "To run the membership that was agreed", "complain to the data protection authority"]
    {
        assert!(page.contains(there), "{there} is not on the page");
    }
    // The other one gets their own.
    let theirs: String = copied(&p, &staff.send("POST", &format!("/v1/people/{cory}/export"), None).await).await.into_values().collect();
    assert!(theirs.contains("zebrafish") && !theirs.contains("ada@example.com"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_copy_of_a_child_goes_to_a_guardian_whose_right_is_noted(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let staff = with_person(&p.app, &["export.read", "health.read", "documents.write"]).await.with("idempotency-key", common::A_NEW_KEY);
    let ask = async |of: Uuid, to: Uuid| staff.send("POST", &format!("/v1/people/{of}/export"), Some(json!({ "given_to": to }))).await;
    let refused = ask(p.leo, p.ada).await;
    assert_eq!((refused.status.as_u16(), &refused.body["field"]), (422, &json!("given_to")), "nobody noted how they know");
    let tie: Uuid = sqlx::query_scalar("SELECT id FROM people.relationship WHERE from_person_id = $1 AND to_person_id = $2")
        .bind(p.ada)
        .bind(p.leo)
        .fetch_one(db)
        .await
        .unwrap();
    let r = staff.send("PUT", &format!("/v1/relationships/{tie}/proof"), Some(json!({ "how": "Birth certificate seen" }))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(ask(p.leo, p.ada).await.status, 202);
    let stranger = person(db, p.club, "Zoltan", "1990-01-01").await;
    assert_eq!((ask(p.leo, stranger).await.status.as_u16(), ask(p.ada, p.leo).await.status.as_u16()), (422, 422));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn records_that_became_one_are_one_person(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let (one, two) = (person(db, p.club, "Ada", "1980-02-03").await, person(db, p.club, "Ada", "1980-02-03").await);
    for (gone, kept) in [(two, one), (one, p.ada)] {
        sqlx::query("UPDATE people.person SET merged_into = $2, status = 'closed' WHERE id = $1").bind(gone).bind(kept).execute(db).await.unwrap();
    }
    let mut conn = db.acquire().await.unwrap();
    for asked in [p.ada, one, two] {
        assert_eq!(privacy::ids(&mut conn, asked).await.unwrap(), [p.ada, one, two], "asked for {asked}");
    }
    assert_eq!(privacy::ids(&mut conn, p.leo).await.unwrap(), [p.leo]);
}
