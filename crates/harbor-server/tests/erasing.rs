//! Erasing a person leaves nothing of them behind but what the club has to keep, touches nobody else, and holds against
//! whatever else happens at the same moment.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::Browser;
use common::desk::{Place, account, email, member, owe, person, place};
use harbor::app::{App, Job};
use harbor::files::Files;
use harbor::privacy::erase;
use harbor::privacy::held::{self, End};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

/// A word that is in every column about one person, and in nothing else.
const ADA: &str = "zqada";
/// The same for somebody else.
const BEN: &str = "zqben";
const CLUB: &str = "wyclub";

/// Fills every table for two people, whatever the tables are, and puts a file wherever a row says there is one.
async fn filled(app: &App) -> [Uuid; 2] {
    held::write_down(&app.pool).await.unwrap();
    sqlx::raw_sql(include_str!("common/fill.sql")).execute(&app.pool).await.unwrap();
    let about: Vec<&str> = held::all().filter(|h| h.is_about_a_person()).map(|h| h.table).collect();
    let special: Value = serde_json::from_str(include_str!("common/special.json")).unwrap();
    for word in [ADA, BEN] {
        let failed: Vec<String> = sqlx::query_scalar("SELECT unnest(filled.fill($1, $2, $3, $4))")
            .bind(word)
            .bind(CLUB)
            .bind(&about)
            .bind(&special)
            .fetch_all(&app.pool)
            .await
            .unwrap();
        assert!(failed.is_empty(), "say in tests/common/special.json what these need:\n{}", failed.join("\n"));
        for key in [format!("photos/{word}.jpg"), format!("documents/{word}.pdf"), format!("documents/{word}-added.pdf"), format!("exports/{word}.zip")] {
            app.files.put(&key, word.as_bytes().to_vec()).await.unwrap();
        }
    }
    let id = async |word: &str| sqlx::query_scalar("SELECT filled.key('people.person', $1)").bind(word).fetch_one(&app.pool).await.unwrap();
    [id(ADA).await, id(BEN).await]
}

/// Two people who may do everything.
async fn two(app: &App) -> [Browser; 2] {
    let one = Browser::staff(app, "robin@example.com", &[("Administrator", None)]).await;
    let two = Browser::staff(app, "sam@example.com", &[("Administrator", None)]).await;
    [one, two]
}

fn files_of(app: &App) -> Vec<(String, String)> {
    let Files::Folder(top) = &app.files else { panic!("tests keep files in a folder") };
    let (mut out, mut left) = (Vec::new(), vec![top.clone()]);
    while let Some(folder) = left.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                left.push(entry.path());
            } else {
                let name = entry.path().strip_prefix(top).unwrap().to_string_lossy().into_owned();
                out.push((name, String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap()).into_owned()));
            }
        }
    }
    out
}

#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

async fn agreed(app: &App, [one, two]: &[Browser; 2], who: Uuid) -> Uuid {
    let r = one.post(&format!("/v1/people/{who}/erasure"), json!({ "why": "Asked by email on 4 May" })).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let r = two.post(&format!("/v1/people/{who}/erasure/agree"), json!({})).await;
    assert_eq!(r.status, 202, "{}", r.body);
    sqlx::query_scalar("SELECT id FROM privacy.erasure WHERE person_id = $1 AND done_at IS NULL").bind(who).fetch_one(&app.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn erasing_leaves_nothing_behind(pool: PgPool) {
    let app = common::app(pool);
    let staff = two(&app).await;
    let [ada, ben] = filled(&app).await;
    let lines = Lines::default();
    let log = lines.clone();
    let _log = tracing::subscriber::set_default(tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(move || log.clone()).finish());

    let was: Vec<(String, Option<String>)> = sqlx::query_as("SELECT * FROM filled.state($1)").bind(BEN).fetch_all(&app.pool).await.unwrap();
    // A line about something else that names them.
    let mut tx = app.pool.begin().await.unwrap();
    harbor::change::audit(
        &mut tx,
        &common::actor(),
        "note.added",
        ("person", ben),
        Some(ben),
        None,
        Some(json!({ "body": format!("Lives with {ADA} {ADA}") })),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let seen = staff[0].get(&format!("/v1/people/{ada}/erasure")).await;
    assert_eq!(seen.status, 200, "{}", seen.body);
    assert_eq!(seen.body["stops"], json!([]));
    let stays: BTreeSet<&str> = seen.body["stays"].as_array().unwrap().iter().map(|s| s["what"].as_str().unwrap()).collect();

    let erasure = agreed(&app, &staff, ada).await;
    app.run(Job::Erase(erasure), None).await.unwrap();
    let done: bool = sqlx::query_scalar("SELECT done_at IS NOT NULL AND listed_at IS NOT NULL FROM privacy.erasure WHERE id = $1")
        .bind(erasure)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert!(done, "the job left it undone");

    // The whole database, column by column. What is left was announced.
    let found: Vec<(String, String, i64)> = sqlx::query_as("SELECT * FROM filled.found($1)").bind(ADA).fetch_all(&app.pool).await.unwrap();
    let mut wrong = Vec::new();
    for (table, column, _) in &found {
        let Some(h) = held::all().find(|h| h.table == table) else {
            wrong.push(format!("{table}.{column}"));
            continue;
        };
        let is = |list: &str| list.split_whitespace().any(|c| c == column);
        // The word is in every column here, also in those that never say anything about a member.
        let never = is(h.staff) || is(h.plain);
        let kept = match h.end {
            End::Papers => seen.body["stays"].as_array().unwrap().iter().any(|s| s["why"] == "It may be needed when there is a claim."),
            End::Books(..) => (is(h.keeps) || is(h.secret)) && stays.contains(h.what),
            _ => is(h.keeps),
        };
        if !never && !kept {
            wrong.push(format!("{table}.{column}"));
        }
    }
    assert!(wrong.is_empty(), "still there after erasing, and not announced:\n{}", wrong.join("\n"));

    let left: Vec<String> = files_of(&app).into_iter().filter(|(name, text)| name.contains(ADA) || text.contains(ADA)).map(|f| f.0).collect();
    assert_eq!(left, [format!("documents/{ADA}.pdf")], "only the signed paper is still in the files");
    assert!(files_of(&app).iter().any(|(name, text)| name == erase::LIST && text.contains(&ada.to_string())), "the id is on the list outside the database");
    let log = String::from_utf8_lossy(&lines.0.lock().unwrap()).into_owned();
    assert!(!log.contains(ADA), "in the log: {:?}", log.lines().find(|l| l.contains(ADA)));

    // Nobody else lost anything.
    let is: Vec<(String, Option<String>)> = sqlx::query_as("SELECT * FROM filled.state($1)").bind(BEN).fetch_all(&app.pool).await.unwrap();
    let changed: Vec<&String> = was.iter().zip(&is).filter(|(a, b)| a != b && a.0 != "platform.audit_log").map(|(a, _)| &a.0).collect();
    assert!(changed.is_empty(), "changed for somebody else: {changed:?}");
    assert!(files_of(&app).iter().any(|(name, _)| *name == format!("photos/{BEN}.jpg")));

    // The page says it is done, and nothing new can be written.
    let seen = staff[0].get(&format!("/v1/people/{ada}/erasure")).await;
    assert!(seen.body["erased_at"].is_string(), "{}", seen.body);
    let refused = sqlx::query("INSERT INTO people.person_note (id, person_id, body, author) VALUES ($1, $2, 'x', 'x')")
        .bind(Uuid::now_v7())
        .bind(ada)
        .execute(&app.pool)
        .await;
    assert_eq!(refused.unwrap_err().as_database_error().unwrap().code().unwrap(), "HB021");
}

/// A class somebody else booked from a pack of theirs is still booked when the pack goes.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_booked_from_their_pack_stays_booked(pool: PgPool) {
    let app = common::app(pool);
    let staff = two(&app).await;
    let [ada, ben] = filled(&app).await;
    sqlx::query("UPDATE bookings.booking SET pack_id = (SELECT id FROM bookings.pack WHERE person_id = $1), pack_used = true WHERE person_id = $2")
        .bind(ada)
        .bind(ben)
        .execute(&app.pool)
        .await
        .unwrap();
    let erasure = agreed(&app, &staff, ada).await;
    app.run(Job::Erase(erasure), None).await.unwrap();
    let packs: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings.pack WHERE person_id = $1").bind(ada).fetch_one(&app.pool).await.unwrap();
    assert_eq!(packs, 0, "their pack is still there");
    let left: Vec<(String, Option<Uuid>, bool)> =
        sqlx::query_as("SELECT state, pack_id, pack_used FROM bookings.booking WHERE person_id = $1").bind(ben).fetch_all(&app.pool).await.unwrap();
    assert_eq!(left, [("attended".to_string(), None, false)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_not_settled_stands_against_it(pool: PgPool) {
    let p = place(pool).await;
    held::write_down(&p.app.pool).await.unwrap();
    let db = &p.app.pool;
    let staff = two(&p.app).await;
    let path = format!("/v1/people/{}/erasure", p.ada);
    let codes = async || -> Vec<String> {
        let r = staff[0].get(&path).await;
        r.body["stops"].as_array().unwrap().iter().map(|s| s["code"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(codes().await, Vec::<String>::new());
    let r = staff[0].post(&path, json!({ "why": "Asked at the desk" })).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let own = staff[0].post(&format!("{path}/agree"), json!({})).await;
    assert_eq!((own.status.as_u16(), own.body["detail"].as_str().unwrap()), (409, "You asked for this yourself, so another person has to approve."));

    let agree = async || staff[1].post(&format!("{path}/agree"), json!({})).await;
    let hold = Uuid::now_v7();
    sqlx::query("INSERT INTO documents.hold (id, person_id, why, placed_by) VALUES ($1, $2, 'A fall on the stairs', '{}')")
        .bind(hold)
        .bind(p.ada)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(codes().await, ["hold"]);
    assert_eq!(agree().await.status, 409);
    sqlx::query("UPDATE documents.hold SET ended_at = now(), ended_by = '{}' WHERE id = $1").bind(hold).execute(db).await.unwrap();

    let membership = member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    assert_eq!(codes().await, ["membership"]);
    assert_eq!(agree().await.status, 409);
    sqlx::query("UPDATE memberships.membership SET state = 'ended', ends_on = starts_on WHERE id = $1").bind(membership).execute(db).await.unwrap();

    let pays = account(db, p.ada, p.club).await;
    owe(db, pays, 4_200).await;
    assert_eq!(codes().await, ["owes"]);
    let r = agree().await;
    assert_eq!((r.status.as_u16(), r.body["detail"].as_str().unwrap()), (409, "They owe money. Collect it or write it off."));
    // The database looks again by itself, whatever the program says.
    let erasure: Uuid = sqlx::query_scalar("UPDATE privacy.erasure SET agreed_by = '{}', agreed_at = now() RETURNING id").fetch_one(db).await.unwrap();
    let e = sqlx::query("SELECT privacy.erase($1)").bind(erasure).execute(db).await.unwrap_err();
    assert_eq!(e.as_database_error().unwrap().code().unwrap(), "HB040");
    app_run(&p, erasure).await;
    let there: String = sqlx::query_scalar("SELECT first_name FROM people.person WHERE id = $1").bind(p.ada).fetch_one(db).await.unwrap();
    assert_eq!(there, "Ada");

    // A key stands for no person.
    let key = common::with_key(&p.app, &["people.write", "settings.manage"]).await.with("idempotency-key", common::A_NEW_KEY);
    let r = key.send("POST", &path, Some(json!({ "why": "x" }))).await;
    assert_eq!((r.status.as_u16(), r.body["detail"].as_str().unwrap()), (403, "Only a person who signed in can do this. A key cannot."));
}

async fn app_run(p: &Place, erasure: Uuid) {
    p.app.run(Job::Erase(erasure), None).await.unwrap();
}

async fn ready(p: &Place, who: Uuid) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO privacy.erasure (id, person_id, why, asked_by, agreed_by, agreed_at) VALUES ($1, $2, 'x', '{\"name\": \"Robin\"}', '{\"name\": \"Sam\"}', now())")
        .bind(id)
        .bind(who)
        .execute(&p.app.pool)
        .await
        .unwrap();
    id
}

async fn name_of(p: &Place, who: Uuid) -> String {
    sqlx::query_scalar("SELECT first_name FROM people.person WHERE id = $1").bind(who).fetch_one(&p.app.pool).await.unwrap()
}

const PAY: &str = "INSERT INTO billing.payment (id, account_id, club_id, amount_minor, currency, how, state, cause, actor) VALUES ($1, $2, $3, 100, 'USD', 'card', 'sent', 'desk', '{}')";

/// Whichever comes first, a payment and an erasing never both happen.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_and_an_erasing_take_turns(pool: PgPool) {
    let p = place(pool).await;
    let db = p.app.pool.clone();
    held::write_down(&db).await.unwrap();
    let pays = account(&db, p.ada, p.club).await;
    // The payment is first, and not decided.
    let mut tx = db.begin().await.unwrap();
    sqlx::query(PAY).bind(Uuid::now_v7()).bind(pays).bind(p.club).execute(&mut *tx).await.unwrap();
    let erasure = ready(&p, p.ada).await;
    let (app, erasing) = (p.app.clone(), erasure);
    let other = tokio::spawn(async move { app.run(Job::Erase(erasing), None).await.map_err(|e| e.to_string()) });
    tokio::time::sleep(Duration::from_millis(400)).await;
    tx.commit().await.unwrap();
    other.await.unwrap().unwrap();
    assert_eq!(name_of(&p, p.ada).await, "Ada", "erased while a payment was on its way");

    // The erasing is first.
    let zoe = person(&db, p.club, "Zoe", "1990-05-05").await;
    let theirs = account(&db, zoe, p.club).await;
    let erasure = ready(&p, zoe).await;
    let mut tx = db.begin().await.unwrap();
    sqlx::query("SELECT privacy.erase($1)").bind(erasure).execute(&mut *tx).await.unwrap();
    let (late, club) = (db.clone(), p.club);
    let payment = tokio::spawn(async move { sqlx::query(PAY).bind(Uuid::now_v7()).bind(theirs).bind(club).execute(&late).await.map(drop) });
    tokio::time::sleep(Duration::from_millis(400)).await;
    tx.commit().await.unwrap();
    let e = payment.await.unwrap().unwrap_err();
    assert_eq!(e.as_database_error().unwrap().code().unwrap(), "HB021", "{e}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn records_that_became_one_go_together(pool: PgPool) {
    let p = place(pool).await;
    let db = p.app.pool.clone();
    held::write_down(&db).await.unwrap();
    let twin = person(&db, p.club, "Ada", "1985-02-03").await;
    email(&db, twin, "ada.old@example.com").await;
    let merge = "UPDATE people.person SET merged_into = $2, status = 'closed' WHERE id = $1";

    // The merge is first, and the erasing waits for it. It takes both, now or on its next turn.
    let erasure = ready(&p, p.ada).await;
    let mut tx = db.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM people.person WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind([p.ada, twin]).execute(&mut *tx).await.unwrap();
    sqlx::query(merge).bind(twin).bind(p.ada).execute(&mut *tx).await.unwrap();
    let app = p.app.clone();
    let other = tokio::spawn(async move { app.run(Job::Erase(erasure), None).await.map_err(|e| e.to_string()) });
    tokio::time::sleep(Duration::from_millis(400)).await;
    tx.commit().await.unwrap();
    let _ = other.await.unwrap();
    erase::daily(&p.app).await.unwrap();
    assert_eq!((name_of(&p, p.ada).await.as_str(), name_of(&p, twin).await.as_str()), ("Erased", "Erased"));
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM people.person_contact WHERE person_id = ANY($1)").bind([p.ada, twin]).fetch_one(&db).await.unwrap();
    assert_eq!(left, 0);
    // An import is stopped by what either record was known by.
    let known: i64 = sqlx::query_scalar("SELECT count(*) FROM privacy.print WHERE kind = 'email'").fetch_one(&db).await.unwrap();
    assert_eq!(known, 2, "the print of the record that came last is missing");

    // After it, nobody becomes one with somebody who was erased.
    let new = person(&db, p.club, "Ada", "1985-02-03").await;
    let e = sqlx::query(merge).bind(new).bind(p.ada).execute(&db).await.unwrap_err();
    assert_eq!(e.as_database_error().unwrap().code().unwrap(), "HB021", "{e}");
}

/// After the database was put back, whoever was erased since is there again. The list in the files knows them.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_database_that_was_put_back_forgets_them_again(pool: PgPool) {
    let p = place(pool).await;
    held::write_down(&p.app.pool).await.unwrap();
    assert_eq!(erase::again(&p.app).await.unwrap(), 0);
    p.app.files.put(erase::LIST, json!([p.ada]).to_string().into_bytes()).await.unwrap();
    // Also when a bill of theirs is open again in the older database.
    let pays = account(&p.app.pool, p.ada, p.club).await;
    owe(&p.app.pool, pays, 4_200).await;
    assert_eq!(erase::again(&p.app).await.unwrap(), 1);
    assert_eq!((name_of(&p, p.ada).await.as_str(), name_of(&p, p.leo).await.as_str()), ("Erased", "Leo"));
    assert_eq!(erase::again(&p.app).await.unwrap(), 0, "once is enough");
}

const PEOPLE: &str = "id,first_name,last_name,birth_date,home_club_id\n";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_does_not_bring_them_back(pool: PgPool) {
    let app = common::app(pool);
    held::write_down(&app.pool).await.unwrap();
    let clubs = "id,name,time_zone,currency,country\nc1,Tidewater North,America/New_York,USD,US\n";
    let load = async |people: &str, contacts: &str| {
        let files =
            common::folder(&[("clubs", clubs), ("people", &format!("{PEOPLE}{people}")), ("contacts", &format!("id,person_id,kind,value\n{contacts}"))]);
        harbor::imports::run_folder(&app, &files, "again", false, &common::actor()).await.unwrap()
    };
    let both = "p1,Dana,Saltmarsh,1980-01-02,c1\np2,Kim,Reed,1991-01-02,c1\n";
    let mail = "e1,p1,email,dana@example.com\ne2,p2,email,kim@example.com\n";
    let first = load(both, mail).await;
    assert_eq!(first.state, "done", "{:?}", first.failure);
    let dana: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Dana'").fetch_one(&app.pool).await.unwrap();
    // What came before Harbor knew whose it was, what names them beside somebody else, and an import that still waits.
    for sql in [
        "INSERT INTO platform.incoming_change (id, source, file, source_key, person_id, values, fingerprint, batch_id)
         SELECT gen_random_uuid(), r.source, x.file, x.key, CASE WHEN x.key = 'm2' THEN (SELECT target_id FROM platform.import_record WHERE source_key = 'p2') END, x.values::jsonb, 'x', r.batch_id
         FROM platform.import_record r, (VALUES ('people', 'p1', '{\"first_name\": \"Dana\"}'), ('visits', 'v1', '{\"person_id\": \"p1\"}'), ('visits', 'v2', '{\"person_id\": \"p2\"}'),
           ('memberships', 'm2', '{\"note\": \"Paid by Dana Saltmarsh\"}')) x (file, key, values) WHERE r.source_key = 'p1'",
        "INSERT INTO platform.import_problem (batch_id, severity, file, message) SELECT batch_id, 'warning', 'people', 'Line 4 is about Dana Saltmarsh too' FROM platform.import_record WHERE source_key = 'p1'",
        "INSERT INTO platform.import_batch (id, name, state, started_by, sketch) VALUES (gen_random_uuid(), 'waits', 'mapping', '{}', '[{\"rows\": [[\"dana@example.com\", \"kim@example.com\"]]}]')",
    ] {
        assert!(sqlx::query(sql).execute(&app.pool).await.unwrap().rows_affected() > 0, "{sql}");
    }
    sqlx::query("INSERT INTO platform.import_file (batch_id, name, object_key, size_bytes) SELECT id, 'people.csv', 'imports/waits/people.csv', 1 FROM platform.import_batch WHERE name = 'waits'")
        .execute(&app.pool)
        .await
        .unwrap();
    let seen = two(&app).await[0].get(&format!("/v1/people/{dana}/erasure")).await.body;
    let named = |s: &Value| s["what"] == "Files of the import waits" && s["until"].is_string();
    assert!(seen["stays"].as_array().unwrap().iter().any(named), "{seen}");
    let erasure = Uuid::now_v7();
    sqlx::query("INSERT INTO privacy.erasure (id, person_id, why, asked_by, agreed_by, agreed_at) VALUES ($1, $2, 'x', '{}', '{}', now())")
        .bind(erasure)
        .bind(dana)
        .execute(&app.pool)
        .await
        .unwrap();
    app.run(Job::Erase(erasure), None).await.unwrap();
    let left: Vec<Option<String>> =
        sqlx::query_scalar("SELECT source_key FROM platform.import_record WHERE source_key IN ('p1', 'e1')").fetch_all(&app.pool).await.unwrap();
    assert!(left.is_empty(), "{left:?}");
    let left: Vec<(String, String)> =
        sqlx::query_as("SELECT source_key, values::text FROM platform.incoming_change ORDER BY 1").fetch_all(&app.pool).await.unwrap();
    assert_eq!(left, [("m2".to_string(), r#"{"note": "Paid by Erased"}"#.to_string()), ("v2".into(), r#"{"person_id": "p2"}"#.into())]);
    let said: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.import_problem WHERE message ILIKE '%dana%'").fetch_one(&app.pool).await.unwrap();
    let sketch: String = sqlx::query_scalar("SELECT sketch::text FROM platform.import_batch WHERE name = 'waits'").fetch_one(&app.pool).await.unwrap();
    assert_eq!((said, sketch.as_str()), (0, r#"[{"rows": [["Erased", "kim@example.com"]]}]"#));

    // The same file, and a file of another system with the same name and birth date.
    for people in [both, "x9,DANA,saltmarsh,1980-01-02,c1\np2,Kim,Reed,1991-01-02,c1\n"] {
        let again = load(people, mail).await;
        assert_eq!(again.state, "done", "{:?}", again.failure);
        let names: Vec<String> = sqlx::query_scalar("SELECT first_name FROM people.person ORDER BY 1").fetch_all(&app.pool).await.unwrap();
        assert_eq!(names, ["Erased", "Kim"]);
        let told: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.import_problem WHERE batch_id = $1 AND file = 'people' AND severity = 'refused' AND message LIKE 'This person was erased%'")
            .bind(again.id)
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(told, 1, "one row, said once");
    }
    let mail: i64 = sqlx::query_scalar("SELECT count(*) FROM people.person_contact WHERE value = 'dana@example.com'").fetch_one(&app.pool).await.unwrap();
    assert_eq!(mail, 0);
}

/// The audit log is sealed again where something was taken out, and only what was taken out by erasing is accepted.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_audit_log_is_whole_after_it(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    held::write_down(db).await.unwrap();
    let mut tx = db.begin().await.unwrap();
    for (who, body) in [(p.ada, "Ada Moss likes the pool"), (p.leo, "Comes with Ada Moss"), (p.leo, "Learns to swim")] {
        harbor::change::audit(&mut tx, &common::actor(), "note.added", ("person", who), Some(who), None, Some(json!({ "body": body }))).await.unwrap();
    }
    tx.commit().await.unwrap();
    sqlx::query("ALTER TABLE platform.audit_log DISABLE TRIGGER USER").execute(db).await.unwrap();
    sqlx::query("UPDATE platform.audit_log SET occurred_at = occurred_at - interval '3 days'").execute(db).await.unwrap();
    sqlx::query("ALTER TABLE platform.audit_log ENABLE TRIGGER USER").execute(db).await.unwrap();
    harbor::seal::run(&p.app).await.unwrap();
    let broken = "SELECT count(*) FROM platform.audit_seal WHERE broken_at IS NOT NULL";
    let seals: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_seal").fetch_one(db).await.unwrap();
    assert!(seals > 0);
    let erasure = ready(&p, p.ada).await;
    app_run(&p, erasure).await;
    let left: Vec<Option<Value>> =
        sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'note.added' ORDER BY id").fetch_all(db).await.unwrap();
    assert_eq!(left, [None, Some(json!({ "body": "Comes with Erased" })), Some(json!({ "body": "Learns to swim" }))]);
    harbor::seal::run(&p.app).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, i64>(broken).fetch_one(db).await.unwrap(), 0, "an erasing does not break the log");

    // Anybody else who changes a line is found.
    sqlx::query("ALTER TABLE platform.audit_log DISABLE TRIGGER USER").execute(db).await.unwrap();
    sqlx::query(AssertSqlSafe("UPDATE platform.audit_log SET after = '{\"body\": \"Never swam\"}' WHERE after ->> 'body' = 'Learns to swim'"))
        .execute(db)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE platform.audit_log ENABLE TRIGGER USER").execute(db).await.unwrap();
    harbor::seal::run(&p.app).await.unwrap();
    assert!(sqlx::query_scalar::<_, i64>(broken).fetch_one(db).await.unwrap() > 0);
}

/// As long as another system runs somebody, Harbor waits until they are gone there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_another_system_runs_goes_there_first(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    held::write_down(db).await.unwrap();
    let staff = two(&p.app).await;
    sqlx::query("INSERT INTO platform.import_batch (id, name, state, started_by, counts) VALUES ($1, 'x', 'done', '{}', '[]')")
        .bind(p.plan)
        .execute(db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id) VALUES ('old', 'people', 'P1', 'x', $1, 1, $2)")
        .bind(p.ada)
        .bind(p.plan)
        .execute(db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), $1, a, 'there' FROM unnest(ARRAY['people', 'memberships', 'payments']) a")
        .bind(p.club)
        .execute(db)
        .await
        .unwrap();
    let path = format!("/v1/people/{}/erasure", p.ada);
    let seen = staff[0].get(&path).await;
    assert_eq!(seen.body["stops"][0]["code"], "there", "{}", seen.body);
    let erasure = agreed(&p.app, &staff, p.ada).await;
    app_run(&p, erasure).await;
    assert_eq!(name_of(&p, p.ada).await, "Ada");
    let r = staff[0].post(&format!("{path}/gone-there"), json!({})).await;
    assert_eq!(r.status, 202, "{}", r.body);
    app_run(&p, erasure).await;
    assert_eq!(name_of(&p, p.ada).await, "Erased");
}

/// The provider is asked to take the card away. As long as it has not said yes, it is asked again, and staff see it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_stored_card_goes_at_the_provider_too(pool: PgPool) {
    let p = place(pool).await;
    let db = p.app.pool.clone();
    held::write_down(&db).await.unwrap();
    let fake = adyen_help::Fake::start().await;
    fake.switch_on(&db, p.club, adyen_help::ACCOUNT, &["card", "bank"]).await;
    let pays = account(&db, p.ada, p.club).await;
    for n in ["1", "2"] {
        fake.holds(adyen_help::ACCOUNT, "SHOP1", &format!("TOK{n}"), "1001");
        sqlx::query("INSERT INTO billing.payment_method (id, account_id, provider, token_ref, payer_ref, kind, label) VALUES ($1, $2, 'adyen', $3, 'SHOP1', 'card', 'Visa ending 1001')")
            .bind(Uuid::now_v7())
            .bind(pays)
            .bind(format!("TOK{n}"))
            .execute(&db)
            .await
            .unwrap();
    }
    fake.holds(adyen_help::ACCOUNT, "SHOP2", "TOK3", "1003");
    let held_there = |payer: &str| fake.books.lock().unwrap().stored.get(&(adyen_help::ACCOUNT.to_string(), payer.to_string())).map_or(0, Vec::len);
    let left = async || -> (i64, i64) {
        sqlx::query_as("SELECT (SELECT count(*) FROM privacy.elsewhere WHERE ask_id IS NOT NULL AND done_at IS NULL), (SELECT count(*) FROM billing.provider_ask WHERE body::text LIKE '%TOK%')")
            .fetch_one(&db)
            .await
            .unwrap()
    };
    fake.books.lock().unwrap().down = true;
    let erasure = ready(&p, p.ada).await;
    app_run(&p, erasure).await;
    assert_eq!(name_of(&p, p.ada).await, "Erased");
    assert_eq!((held_there("SHOP1"), left().await), (2, (2, 2)), "nobody heard it, so nothing counts as done");

    // One of them is gone there already, which Adyen answers with a refusal.
    {
        let mut books = fake.books.lock().unwrap();
        books.down = false;
        books.stored.get_mut(&(adyen_help::ACCOUNT.to_string(), "SHOP1".to_string())).unwrap().remove(0);
    }
    sqlx::query("UPDATE billing.provider_ask SET created_at = now() - interval '1 day' WHERE what = 'forget'").execute(&db).await.unwrap();
    erase::daily(&p.app).await.unwrap();
    assert_eq!((held_there("SHOP1"), held_there("SHOP2"), left().await), (0, 1, (0, 0)));
}

/// Two clubs may hold the same card of one payer. It goes at both, and the provider is asked about it once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_at_two_clubs_is_asked_about_once(pool: PgPool) {
    let p = place(pool).await;
    let db = p.app.pool.clone();
    held::write_down(&db).await.unwrap();
    let fake = adyen_help::Fake::start().await;
    fake.holds(adyen_help::ACCOUNT, "SHOP1", "TOK1", "1001");
    for club in [p.club, p.other_club] {
        fake.switch_on(&db, club, adyen_help::ACCOUNT, &["card", "bank"]).await;
        let pays = account(&db, p.ada, club).await;
        sqlx::query("INSERT INTO billing.payment_method (id, account_id, provider, token_ref, payer_ref, kind, label) VALUES ($1, $2, 'adyen', 'TOK1', 'SHOP1', 'card', 'Visa ending 1001')")
            .bind(Uuid::now_v7())
            .bind(pays)
            .execute(&db)
            .await
            .unwrap();
    }
    let erasure = ready(&p, p.ada).await;
    app_run(&p, erasure).await;
    let (cards, lines, open, asks): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM billing.payment_method WHERE token_ref = 'TOK1' OR payer_ref IS NOT NULL OR label IS NOT NULL),
           (SELECT count(*) FROM privacy.elsewhere WHERE ask_id IS NOT NULL), (SELECT count(*) FROM privacy.elsewhere WHERE ask_id IS NOT NULL AND done_at IS NULL),
           (SELECT count(*) FROM billing.provider_ask WHERE what = 'forget')",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((cards, lines, open, asks), (0, 1, 0, 1), "cards left, lines, lines without an answer, and what was asked");
    let there = fake.books.lock().unwrap().stored.get(&(adyen_help::ACCOUNT.to_string(), "SHOP1".to_string())).map_or(0, Vec::len);
    assert_eq!(there, 0, "the provider still has it");
}

/// The list staff search is made from the rest, and made again after each change. It never brings an erased person back.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_list_of_members_does_not_bring_them_back(pool: PgPool) {
    let p = place(pool).await;
    let db = p.app.pool.clone();
    held::write_down(&db).await.unwrap();
    let listed = async || -> i64 { sqlx::query_scalar("SELECT count(*) FROM people.listed WHERE id = $1").bind(p.ada).fetch_one(&db).await.unwrap() };
    assert_eq!(listed().await, 1);
    let erasure = ready(&p, p.ada).await;
    app_run(&p, erasure).await;
    assert_eq!(listed().await, 0);
    sqlx::query("SELECT people.list_again(ARRAY[$1])").bind(p.ada).execute(&db).await.unwrap();
    assert_eq!(listed().await, 0, "made again, it has them once more");
}
