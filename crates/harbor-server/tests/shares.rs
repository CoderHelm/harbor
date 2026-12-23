//! Bills that several people and companies share, from the files to the first bill of each.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::time::Instant;

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, month, send};
use chrono::{Days, Months};
use common::{actor, app, folder, with_person};
use harbor::app::App;
use harbor::export;
use harbor::imports::{self, Import, run_folder};
use harbor_core::check::Folder;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const THREE: &str = "S1,M1,ada,,amount,40.00,USD,\nS2,M1,ben,,percent,,,25\nS3,M1,,quayside,rest,,,\n";

/// Ada has a membership that others may share, and Cleo one that is hers alone. Ben has no way to pay.
fn files(payer: &str, payers: Option<&str>) -> Folder {
    let (first, _) = month();
    let (joined, billed) = (first - Months::new(5), first - Days::new(1));
    let mut memberships = String::from("id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n");
    for (id, who) in [("M1", payer), ("M2", "cleo")] {
        memberships += &format!("{id},L1,Ca,{who},active,{joined},{billed},129.00,USD\n");
    }
    let mut f = folder(&[
        ("clubs", "id,name,time_zone,currency,country\nCa,Tidewater a,America/New_York,USD,US\n"),
        ("people", "id,first_name,last_name,birth_date\nada,Ada,Moss,1980-02-03\nben,Ben,Moss,1981-02-03\ncleo,Cleo,Hart,1982-02-03\n"),
        ("companies", "id,name\nquayside,Quayside Books\n"),
        ("plans", "id,name,billing_cadence\nL1,One Club,monthly\n"),
        ("memberships", &memberships),
        ("membership_people", "id,membership_id,person_id\nX1,M1,ada\nX2,M2,cleo\n"),
        (
            "payment_methods",
            "id,payer_person_id,payer_company_id,club_id,provider,token_ref,kind,label,is_default\nT1,ada,,Ca,demo,tok_good_1,card,Visa ending 4242,true\n\
             T2,,quayside,Ca,demo,tok_good_2,card,Visa ending 4343,true\nT3,cleo,,Ca,demo,tok_good_3,card,Visa ending 4444,true\n",
        ),
    ]);
    if let Some(rows) = payers {
        let text = format!("id,membership_id,person_id,company_id,pays,amount,currency,percent\n{rows}");
        f.insert("membership_payers.csv".into(), text.into_bytes());
    }
    f
}

async fn load(app: &App, files: &Folder) -> Import {
    let done = run_folder(app, files, "files", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    done
}

fn agrees(i: &Import) -> bool {
    i.reconcile.as_ref().unwrap().agrees
}

async fn desk(app: &App) -> World {
    let club = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&app.pool).await.unwrap();
    let w = World { app: app.clone(), pool: app.pool.clone(), desk: with_person(app, EVERYTHING).await, club, accounts: vec![] };
    let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.provider_account)").fetch_one(&app.pool).await.unwrap();
    if !there {
        w.set(json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } })).await;
    }
    w
}

/// Bills the month and says what each payer was asked for.
async fn bills(app: &App) -> Vec<(String, i64)> {
    let w = desk(app).await;
    w.billed().await;
    w.sound().await;
    asked(&app.pool).await
}

async fn asked(pool: &PgPool) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT coalesce(p.first_name, c.name), sum(l.net_minor)::bigint FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id
         JOIN billing.account a ON a.id = i.account_id LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id GROUP BY 1 ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

fn is(list: &[(&str, i64)]) -> Vec<(String, i64)> {
    list.iter().map(|(who, n)| (who.to_string(), *n)).collect()
}

/// Who pays what, as Harbor holds it.
async fn held(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT concat_ws(' ', w.membership_id, w.name, w.own, w.rest, w.share_ppm, w.fixed_minor, w.split_id) FROM platform.club c, platform.who_pays(c.id) w ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn problems(pool: &PgPool, import: &Import) -> Vec<(String, String, String)> {
    sqlx::query_as("SELECT severity, file, message FROM platform.import_problem WHERE batch_id = $1 ORDER BY id").bind(import.id).fetch_all(pool).await.unwrap()
}

async fn open(pool: &PgPool) -> Option<String> {
    sqlx::query_scalar("SELECT platform.shares_open('old')").fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn three_payers_come_in_and_go_out_with_the_same_first_bills(pool: PgPool) {
    let app = app(pool.clone());
    let done = load(&app, &files("ada", Some(THREE))).await;
    assert!(agrees(&done), "{:?}", done.reconcile);
    let line = done.reconcile.as_ref().unwrap().money.iter().find(|m| m.file == "membership_payers").unwrap();
    assert_eq!((line.files_minor, line.harbor_minor, line.payer.as_deref()), (25_800, 25_800, None));
    let told = problems(&pool, &done).await;
    assert!(told.iter().any(|p| p.0 == "warning" && p.1 == "membership_payers" && p.2.contains("ben")), "Ben has no way to pay: {told:?}");

    let (out, _) = export::folder(&pool).await.unwrap();
    let first = is(&[("Ada", 4_000), ("Ben", 3_225), ("Cleo", 12_900), ("Quayside Books", 5_675)]);
    assert_eq!(bills(&app).await, first);

    sqlx::raw_sql(
        "SET session_replication_role = replica;
         TRUNCATE platform.club, people.person, people.company, catalog.plan, platform.import_batch, platform.audit_log CASCADE;
         RESET session_replication_role;",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(agrees(&load(&app, &out).await));
    let (again, _) = export::folder(&pool).await.unwrap();
    for (name, bytes) in &out {
        assert!(again[name] == *bytes, "{name} differs");
    }
    assert_eq!(bills(&app).await, first);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_missing_cent_leaves_the_membership_out_and_the_proof_red(pool: PgPool) {
    let app = app(pool.clone());
    let done = load(&app, &files("ada", Some("S1,M1,ada,,amount,40.00,USD,\nS2,M1,,quayside,amount,88.99,USD,\n"))).await;
    let told = problems(&pool, &done).await;
    assert_eq!((told[0].0.as_str(), told[0].1.as_str()), ("refused", "memberships"), "{told:?}");
    for part in ["129.00", "ada 40.00", "quayside 88.99"] {
        assert!(told[0].2.contains(part), "{part}: {}", told[0].2);
    }
    let proof = done.reconcile.as_ref().unwrap();
    assert!(!proof.agrees);
    let line = proof.money.iter().find(|m| m.file == "memberships").unwrap();
    assert_eq!((line.files_minor, line.harbor_minor), (25_800, 12_900));
    assert_eq!(bills(&app).await, is(&[("Cleo", 12_900)]), "everything else is in, and nobody is asked for the whole");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn files_without_payers_mean_what_they_always_did(pool: PgPool) {
    let app = app(pool.clone());
    let done = load(&app, &files("ada", None)).await;
    assert!(agrees(&done));
    assert!(done.reconcile.as_ref().unwrap().money.iter().all(|m| m.file != "membership_payers"));
    assert_eq!(done.shared_bills.as_ref().unwrap().said, "nobody");
    assert_eq!(bills(&app).await, is(&[("Ada", 12_900), ("Cleo", 12_900)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn when_the_file_is_missing_the_next_time_the_parts_stay_and_it_is_said(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let before = held(&pool).await;
    let done = load(&app, &files("ada", None)).await;
    assert_eq!(held(&pool).await, before);
    assert_eq!(done.shared_bills.as_ref().unwrap().said, "before");
    assert!(agrees(&done), "{:?}", done.reconcile);
    assert!(problems(&pool, &done).await.iter().any(|p| p.0 == "warning" && p.2.contains("M1") && p.2.contains("keeps the parts")));
    assert_eq!(open(&pool).await.as_deref(), Some("file_missing"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_next_load_never_keeps_an_old_part(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let same = held(&pool).await;
    load(&app, &files("ada", Some(THREE))).await;
    assert_eq!(held(&pool).await, same, "the same files change nothing");

    // Changed, dropped, another kind of part, another order, and nobody else any more.
    for (payer, rows, parts) in [
        ("ada", "S1,M1,ada,,rest,,,\nS2,M1,ben,,percent,,,50\n", 1),
        ("ada", "S1,M1,ada,,rest,,,\nS3,M1,,quayside,percent,,,33.33\n", 1),
        ("ada", "S4,M1,ben,,amount,100.00,USD,\nS2,M1,,quayside,percent,,,50\nS1,M1,ada,,amount,-0.01,USD,\n", 0),
        ("ada", "S3,M1,,quayside,rest,,,\nS1,M1,ada,,amount,40.00,USD,\n", 2),
        ("ada", "S9,M2,cleo,,rest,,,\n", 0),
        ("ada", "S1,M1,ada,,rest,,,\nS2,M1,ben,,amount,40.00,USD,\n", 1),
        // The very same rows, and now Ada is not the one who pays what is left by default.
        ("ben", "S1,M1,ada,,rest,,,\nS2,M1,ben,,amount,40.00,USD,\n", 2),
    ] {
        let done = load(&app, &files(payer, Some(rows))).await;
        let refused = problems(&pool, &done).await.iter().any(|p| p.0 == "refused");
        if refused {
            assert!(!agrees(&done), "{rows}");
            continue;
        }
        assert!(agrees(&done), "{rows}: {:?}", done.reconcile);
        let n: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM billing.split) + (SELECT count(*) FROM memberships.membership_share)")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, parts, "{rows}");
    }
    assert_eq!(bills(&app).await, is(&[("Ada", 8_900), ("Ben", 4_000), ("Cleo", 12_900)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn old_files_change_nothing_about_who_harbor_bills(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let before = held(&pool).await;
    let other = "S1,M1,ada,,rest,,,\nS2,M1,ben,,percent,,,50\n";
    for areas in ["{payments}", "{people,memberships,payments,classes,documents,access}"] {
        sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), c.id, a, 'here' FROM platform.club c, unnest($1::text[]) a ON CONFLICT DO NOTHING")
            .bind(areas)
            .execute(&pool)
            .await
            .unwrap();
        for payers in [Some(other), Some("S9,M2,cleo,,rest,,,\n"), None] {
            let done = load(&app, &files("ada", payers)).await;
            assert_eq!(held(&pool).await, before, "{areas} {payers:?}");
            if payers == Some(other) {
                assert!(done.counts.iter().find(|c| c.file == "membership_payers").unwrap().held > 0, "what was left alone is counted");
            }
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_somebody_changed_in_harbor_stays(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    sqlx::query("UPDATE billing.split SET amount_minor = 5000, version = version + 1 WHERE amount_minor = 4000").execute(&pool).await.unwrap();
    let before = held(&pool).await;
    let done = load(&app, &files("ada", Some("S1,M1,ada,,rest,,,\nS2,M1,ben,,percent,,,50\nS5,M1,,quayside,amount,1.00,USD,\n"))).await;
    assert_eq!(held(&pool).await, before);
    assert!(problems(&pool, &done).await.iter().any(|p| p.0 == "refused" && p.2.contains("Make this change in Harbor")));
    assert!(!agrees(&done), "somebody has to look at it");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_agreement_bills_what_the_files_say(pool: PgPool) {
    let app = app(pool.clone());
    let done = load(&app, &files("ada", Some("S1,M1,,quayside,percent,,,33.33\nS2,M1,ada,,rest,,,\n"))).await;
    assert!(agrees(&done), "{:?}", done.reconcile);
    let agreements: i64 = sqlx::query_scalar("SELECT count(*) FROM memberships.membership_share").fetch_one(&pool).await.unwrap();
    assert_eq!(agreements, 1);
    assert_eq!(bills(&app).await, is(&[("Ada", 8_601), ("Cleo", 12_900), ("Quayside Books", 4_299)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn that_nobody_shares_is_said_by_a_person_and_not_against_the_files(pool: PgPool) {
    let app = app(pool.clone());
    let client = common::someone(&app, &["imports.run"]).await;
    let say = async |id: Uuid, name: &str| client.send("POST", &format!("/v1/imports/{id}/nobody-shares"), Some(json!({ "name": name }))).await;
    assert_eq!(open(&pool).await.as_deref(), Some("no_import"));
    let first = load(&app, &files("ada", None)).await;
    assert_eq!(open(&pool).await.as_deref(), Some("not_said"));
    assert_eq!(say(first.id, "  ").await.status, StatusCode::UNPROCESSABLE_ENTITY);

    sqlx::query("UPDATE platform.import_batch SET shares = '{\"said\": \"nobody\", \"against\": [\"M1\"]}'").execute(&pool).await.unwrap();
    let no = say(first.id, "Ada Moss").await;
    assert_eq!(no.status, StatusCode::CONFLICT);
    assert!(no.body["detail"].as_str().unwrap().contains("M1"), "{}", no.body);
    assert_eq!(open(&pool).await.as_deref(), Some("shown"));

    let next = load(&app, &files("ada", None)).await;
    assert_eq!(say(first.id, "Ada Moss").await.status, StatusCode::CONFLICT, "there are newer files");
    let yes = say(next.id, "Ada Moss").await;
    assert_eq!(yes.status, StatusCode::OK, "{}", yes.body);
    let said = &yes.body["shared_bills"]["nobody_shares"];
    assert_eq!(said["name"], "Ada Moss");
    assert!(said["signed_in"].as_str().is_some_and(|s| !s.is_empty()), "and the account that was signed in: {said}");
    assert_eq!(open(&pool).await, None);

    let with_file = load(&app, &files("ada", Some(THREE))).await;
    assert_eq!(open(&pool).await, None);
    assert_eq!(say(with_file.id, "Ada Moss").await.status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_went_back_brings_new_parts_and_keeps_what_was_billed(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let first = bills(&app).await;
    let (parts, before) = (held(&pool).await, ledger(&pool).await);
    let (day, last) = month();
    // The other system knows how far Harbor billed, and says something else about who pays.
    let theirs = |payer: &str, rows: &str| {
        let mut f = files(payer, Some(rows));
        let text = String::from_utf8(f["memberships.csv"].clone()).unwrap();
        f.insert("memberships.csv".into(), text.replace(&(day - Days::new(1)).to_string(), &last.to_string()).into_bytes());
        f
    };
    let other = theirs("cleo", "S1,M1,ada,,amount,10.00,USD,\nS2,M1,ben,,percent,,,50\nS4,M1,cleo,,rest,,,\n");
    run_folder(&app, &other, "files", true, &actor()).await.unwrap();
    assert_eq!(held(&pool).await, parts, "Harbor may still correct these days");

    sqlx::query("UPDATE memberships.membership SET given_back_at = clock_timestamp()").execute(&pool).await.unwrap();
    let done = run_folder(&app, &other, "files", true, &actor()).await.unwrap();
    assert!(agrees(&done), "{:?} {:?}", done.reconcile, problems(&pool, &done).await);
    assert_ne!(held(&pool).await, parts);
    let w = desk(&app).await;
    w.billed().await;
    w.sound().await;
    assert_eq!((ledger(&pool).await, asked(&pool).await), (before, first), "what was billed before stays with whoever was billed");
}

/// What everybody owes, paid and has as credit, by the ledger.
async fn ledger(pool: &PgPool) -> Vec<(String, String, i64)> {
    sqlx::query_as(
        "SELECT coalesce(p.first_name, c.name), e.ledger_code, sum(e.amount_minor)::bigint FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id GROUP BY 1, 2 ORDER BY 1, 2",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_somebody_owes_or_paid_never_moves_to_somebody_else(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let first = bills(&app).await;
    let (parts, before) = (held(&pool).await, ledger(&pool).await);
    assert!(before.iter().any(|l| l.0 == "Ben" && l.1 == "receivable" && l.2 == 3_225), "Ben could not be charged and owes his part: {before:?}");
    // Other parts, nobody else any more, no file, and another payer of the membership, each also over what is here.
    for (payer, rows) in [
        ("ada", Some("S1,M1,ada,,rest,,,\nS2,M1,ben,,percent,,,50\n")),
        ("ada", Some("S9,M2,cleo,,rest,,,\n")),
        ("ada", None),
        ("cleo", Some("S2,M1,ben,,percent,,,50\nS4,M1,cleo,,rest,,,\n")),
        ("ada", Some(THREE)),
    ] {
        for overwrite in [false, true] {
            let done = run_folder(&app, &files(payer, rows), "files", overwrite, &actor()).await.unwrap();
            assert_eq!(done.state, "done", "{:?}", done.failure);
            assert_eq!(held(&pool).await, parts, "{payer} {rows:?} {overwrite}");
            let told = problems(&pool, &done).await;
            let named = told.iter().any(|p| p.2.contains("The files say something else about who pays"));
            assert_eq!(named, rows.is_some_and(|r| r != THREE), "{payer} {rows:?}: {told:?}");
            // The next run would put right what it finds billed to the wrong person.
            let w = desk(&app).await;
            w.billed().await;
            w.sound().await;
            assert_eq!(ledger(&pool).await, before, "{payer} {rows:?} {overwrite}");
            assert_eq!(asked(&pool).await, first);
        }
    }
}

/// Begins to load and stops after so many saves, as when the program is killed.
async fn stopped(app: &App, files: &Folder, saves: usize) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.import_batch (id, name, state, started_by, counts) VALUES ($1, 'files', 'checking', $2, '[]')")
        .bind(id)
        .bind(actor())
        .execute(&app.pool)
        .await
        .unwrap();
    for (n, (name, bytes)) in files.iter().enumerate() {
        let key = format!("imports/{id}/{n}");
        app.files.put(&key, bytes.clone()).await.unwrap();
        sqlx::query("INSERT INTO platform.import_file (batch_id, name, object_key, size_bytes) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(name)
            .bind(key)
            .bind(bytes.len() as i64)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    imports::check(app, id).await.unwrap();
    let n = sqlx::query("UPDATE platform.import_batch SET state = 'loading' WHERE id = $1 AND state = 'ready'").bind(id).execute(&app.pool).await.unwrap();
    assert_eq!(n.rows_affected(), 1);
    for _ in 0..saves {
        assert!(!imports::load(app, id, Some(Instant::now())).await.unwrap(), "there is more to load");
    }
    id
}

async fn act(w: &World, run: Uuid, action: &str) -> StatusCode {
    let version: i32 = sqlx::query_scalar("SELECT version FROM billing.run WHERE id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
    send(&w.desk, "POST", &format!("/v1/billing/runs/{run}"), json!({ "action": action }), Some(version.into())).await.status
}

/// Tries to bill the month while an import is open. Nobody may get a bill, and everybody is on the list with the reason.
async fn nobody_is_billed(w: &World, run: Uuid) {
    assert_eq!(act(w, run, "start").await, StatusCode::CONFLICT);
    sqlx::query("UPDATE billing.run SET state = 'paused' WHERE id = $1").bind(run).execute(&w.pool).await.unwrap();
    assert_eq!(act(w, run, "resume").await, StatusCode::CONFLICT);
    // As if it had been started a moment before the import.
    sqlx::query("UPDATE billing.run SET state = 'ready' WHERE id = $1").bind(run).execute(&w.pool).await.unwrap();
    w.say_start(run).await;
    assert!(harbor::billing::runs::bill(&w.app, run, None).await.unwrap());
    let items: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT state, note FROM billing.run_item WHERE run_id = $1").bind(run).fetch_all(&w.pool).await.unwrap();
    assert!(!items.is_empty());
    assert!(items.iter().all(|(state, note)| state == "held" && note.as_deref() == Some(imports::HALF_WRITTEN)), "{items:?}");
    assert_eq!(asked(&w.pool).await, []);
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, 0);
    let ask = json!({ "club_id": w.club, "month": month().0, "compare": false });
    assert_eq!(w.ask("POST", "/v1/billing/runs", ask).await.status, StatusCode::CONFLICT, "and no other month is worked out");
}

async fn open_for_billing(w: &World) -> bool {
    !imports::half_written(&mut w.pool.acquire().await.unwrap(), w.club).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_that_stopped_before_the_payers_bills_nobody(pool: PgPool) {
    let app = app(pool.clone());
    // Clubs, people, companies, plans and memberships are saved. Who shares them is not.
    let id = stopped(&app, &files("ada", Some(THREE)), 5).await;
    let count = async |sql: &'static str| sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await.unwrap();
    assert_eq!((count("SELECT count(*) FROM memberships.membership").await, count("SELECT count(*) FROM billing.split").await), (2, 0));
    let w = desk(&app).await;
    assert!(!open_for_billing(&w).await);

    // A month that is worked out anyway fails, and one that saw the same half does not bill.
    let run = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.run (id, club_id, kind, period_start, period_end, created_by) VALUES ($1, $2, 'bill', $3, $4, $5)")
        .bind(run)
        .bind(w.club)
        .bind(month().0)
        .bind(month().1)
        .bind(actor())
        .execute(&pool)
        .await
        .unwrap();
    harbor::billing::runs::preview(&app, run).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM billing.run WHERE id = $1").bind(run).fetch_one(&pool).await.unwrap();
    assert_eq!(state, "failed");
    sqlx::query("UPDATE platform.import_batch SET half_written = false").execute(&pool).await.unwrap();
    let run = w.looked(false).await;
    let whole: i64 = sqlx::query_scalar("SELECT max(net_minor)::bigint FROM billing.run_item WHERE run_id = $1").bind(run).fetch_one(&pool).await.unwrap();
    assert_eq!(whole, 12_900, "this preview would ask Ada for everything");
    sqlx::query("UPDATE platform.import_batch SET half_written = true, state = 'failed'").execute(&pool).await.unwrap();
    nobody_is_billed(&w, run).await;

    sqlx::query("UPDATE platform.import_batch SET state = 'loading'").execute(&pool).await.unwrap();
    assert!(imports::load(&app, id, None).await.unwrap());
    assert!(open_for_billing(&w).await);
    assert_eq!(bills(&app).await, is(&[("Ada", 4_000), ("Ben", 3_225), ("Cleo", 12_900), ("Quayside Books", 5_675)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_that_begins_after_the_preview_bills_nobody(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let w = desk(&app).await;
    let run = w.looked(false).await;
    let id = stopped(&app, &files("ada", Some("S1,M1,ada,,rest,,,\nS2,M1,ben,,amount,100.00,USD,\n")), 1).await;
    nobody_is_billed(&w, run).await;
    assert!(imports::load(&app, id, None).await.unwrap());
    assert_eq!(bills(&app).await, is(&[("Ada", 2_900), ("Ben", 10_000), ("Cleo", 12_900)]));
}
