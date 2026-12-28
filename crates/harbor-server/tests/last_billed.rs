//! What an import says about the last day that was billed, up to the first bills of Harbor.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{EVERYTHING, World, month};
use chrono::{Datelike, Days, Months, NaiveDate};
use common::{actor, app, day, folder, someone, with_person};
use harbor::app::{App, Job};
use harbor::imports::{Import, run_folder};
use harbor_core::check::Folder;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// A membership of one member for each row: who, state, first day, last day, billed through and price.
fn files(rows: &[(&str, &str, NaiveDate, Option<NaiveDate>, &str, &str)]) -> Folder {
    let mut people = String::from("id,first_name,last_name,birth_date\n");
    let mut memberships = String::from("id,plan_id,club_id,payer_person_id,state,starts_on,ends_on,billed_through,amount,currency\n");
    let mut covered = String::from("id,membership_id,person_id\n");
    let mut methods = String::from("id,payer_person_id,club_id,provider,token_ref,kind,is_default\n");
    for (who, state, starts, ends, billed, price) in rows {
        let ends = ends.map(|d| d.to_string()).unwrap_or_default();
        people += &format!("{who},{who},Hart,1980-02-03\n");
        memberships += &format!("M-{who},L1,Ca,{who},{state},{starts},{ends},{billed},{price},USD\n");
        covered += &format!("X-{who},M-{who},{who}\n");
        methods += &format!("T-{who},{who},Ca,demo,tok_good_{who},card,true\n");
    }
    folder(&[
        ("clubs", "id,name,time_zone,currency,country\nCa,Tidewater a,America/New_York,USD,US\n"),
        ("people", &people),
        ("plans", "id,name,billing_cadence\nL1,One Club,monthly\n"),
        ("memberships", &memberships),
        ("membership_people", &covered),
        ("payment_methods", &methods),
    ])
}

async fn load(app: &App, files: &Folder) -> Import {
    let done = run_folder(app, files, "files", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    done
}

/// Who has a membership in Harbor, and up to which day it is billed.
async fn held(pool: &PgPool) -> Vec<(String, Option<NaiveDate>)> {
    let sql = "SELECT p.first_name, m.billed_through FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id ORDER BY 1";
    sqlx::query_as(sql).fetch_all(pool).await.unwrap()
}

async fn refused(pool: &PgPool, import: Uuid) -> Vec<(String, String)> {
    let sql = "SELECT source_key, message FROM platform.import_problem WHERE batch_id = $1 AND file = 'memberships' AND column_name = 'billed_through' AND severity = 'refused' ORDER BY 1";
    sqlx::query_as(sql).bind(import).fetch_all(pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_run_charges_nothing_that_the_other_system_took(pool: PgPool) {
    let app = app(pool.clone());
    let (first, last) = month();
    let (long_ago, before) = (first - Months::new(5), first - Days::new(1));
    let through = last.to_string();
    // Harbor bills this club already, before any member comes from another system.
    let mut only = files(&[]);
    only.retain(|name, _| name == "clubs.csv" || !name.ends_with(".csv"));
    load(&app, &only).await;
    let club = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&pool).await.unwrap();
    let w = World { app: app.clone(), pool: pool.clone(), desk: with_person(&app, EVERYTHING).await, club, accounts: vec![] };
    w.set(json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } })).await;
    w.billed().await;

    let sent = files(&[
        ("Ada", "active", long_ago, None, &through, "129.00"),
        ("Ben", "active", long_ago, None, "", "129.00"),
        ("Cleo", "active", long_ago, None, "never", "129.00"),
        ("Dee", "active", long_ago, None, "", "0.00"),
        ("Eve", "ended", long_ago, Some(before), "", "129.00"),
        ("Fay", "active", first, None, "never", "129.00"),
    ]);
    let done = load(&app, &sent).await;
    let is = |list: &[(&str, Option<NaiveDate>)]| list.iter().map(|(who, d)| (who.to_string(), *d)).collect::<Vec<_>>();
    // What costs nothing, now or later, is no question. Whom Harbor would charge, a person says.
    assert_eq!(held(&pool).await, is(&[("Dee", None), ("Eve", Some(before))]));
    let boss = someone(&app, &["imports.run"]).await;
    let choices = ["M-Ada", "M-Fay"].map(|number| json!({ "number": number, "other": null, "same": false }));
    let charge = json!({ "choices": choices });
    let said = boss.send("POST", &format!("/v1/imports/{}/arrivals", done.id), Some(charge)).await;
    assert_eq!(said.status, 202, "{}", said.body);
    app.run(Job::Check(done.id), None).await.unwrap();
    let done = load(&app, &sent).await;
    assert_eq!(held(&pool).await, is(&[("Ada", Some(last)), ("Dee", None), ("Eve", Some(before)), ("Fay", Some(before))]));
    let why = refused(&pool, done.id).await;
    assert_eq!(why.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), ["M-Ben", "M-Cleo"]);
    assert!(why[0].1.contains("Send the last day your current system billed"), "{}", why[0].1);
    assert!(why[1].1.contains("Cleo Hart"), "{}", why[1].1);

    w.billed().await;
    w.sound().await;
    let bills: Vec<(String, i64)> = sqlx::query_as(
        "SELECT p.first_name, i.total_minor FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id JOIN people.person p ON p.id = a.person_id ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(bills, [("Fay".to_string(), 12_900)], "only the one who began this month and was never billed");
    assert_eq!(w.provider_took().await, 12_900);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn that_somebody_was_never_billed_is_said_by_a_person_for_each(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, &["imports.run"]).await;
    let long_ago = day() - Months::new(5);
    let two = |starts: NaiveDate| files(&[("Ben", "active", starts, None, "never", "129.00"), ("Cleo", "active", starts, None, "never", "89.00")]);
    let say = async |id: Uuid, name: &str, about: &[&str]| {
        boss.send("POST", &format!("/v1/imports/{id}/never-billed"), Some(json!({ "name": name, "memberships": about }))).await
    };

    // An import that was checked and waits.
    let sent: Vec<(String, Vec<u8>)> = two(long_ago).into_iter().collect();
    let list: Vec<_> = sent.iter().map(|(name, bytes)| json!({ "name": name, "size": bytes.len() })).collect();
    let made = boss.send("POST", "/v1/imports", Some(json!({ "files": list }))).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let id: Uuid = made.body["id"].as_str().unwrap().parse().unwrap();
    for (n, (_, bytes)) in sent.into_iter().enumerate() {
        app.files.put(&format!("imports/{id}/{n}"), bytes).await.unwrap();
    }
    assert_eq!(boss.send("POST", &format!("/v1/imports/{id}/check"), None).await.status, 202);
    app.run(Job::Check(id), None).await.unwrap();
    let read = async || boss.get(&format!("/v1/imports/{id}")).await.body;
    let waits = read().await;
    let names = |i: &Value| i["never_billed"].as_array().unwrap().iter().map(|n| n["payer"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!((waits["state"].as_str(), names(&waits)), (Some("ready"), vec!["Ben Hart".to_string(), "Cleo Hart".into()]), "{waits}");

    assert_eq!(say(id, " ", &["M-Ben"]).await.status, 422);
    assert_eq!(say(id, "Rosa Hale", &[]).await.status, 422);
    assert_eq!(say(id, "Rosa Hale", &["M-Ben", "M-Nobody"]).await.status, 422);
    let said = say(id, "Rosa Hale", &["M-Ben"]).await;
    assert_eq!((said.status.as_u16(), &said.body["state"], names(&said.body)), (200, &json!("checking"), vec!["Cleo Hart".to_string()]), "{}", said.body);
    app.run(Job::Check(id), None).await.unwrap();
    assert_eq!(names(&read().await), ["Cleo Hart"], "an answer holds for the one it names");
    assert_eq!(boss.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({}))).await.status, 202);
    app.run(Job::Load(id), None).await.unwrap();
    let held = async || held(&pool).await.into_iter().map(|h| h.0).collect::<Vec<_>>();
    assert_eq!(held().await, ["Ben"]);

    // Loaded already, so the answer counts from the next files on.
    assert_eq!(say(id, "Rosa Hale", &["M-Cleo"]).await.status, 200);
    assert_eq!(held().await, ["Ben"]);
    let next = load(&app, &two(long_ago)).await;
    assert_eq!((held().await, refused(&pool, next.id).await), (vec!["Ben".to_string(), "Cleo".into()], vec![]));
    let who: Vec<(String, String)> = sqlx::query_as("SELECT source_key, name FROM platform.never_billed ORDER BY 1").fetch_all(&pool).await.unwrap();
    assert_eq!(who, [("M-Ben".to_string(), "Rosa Hale".to_string()), ("M-Cleo".into(), "Rosa Hale".into())]);

    // With another first day nobody has answered yet.
    let other = load(&app, &two(long_ago - Days::new(3))).await;
    assert_eq!(refused(&pool, other.id).await.len(), 2);
}

/// Harbor's own files are believed, so they may not say of anybody that nothing was billed when nobody knows it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_export_says_never_only_where_harbor_knows_it(pool: PgPool) {
    let app = app(pool.clone());
    let first = day().with_day(1).unwrap();
    load(&app, &files(&[("Ada", "active", first, None, "never", "129.00"), ("Ben", "active", first, None, "never", "129.00")])).await;
    let days = async || {
        let (out, _) = harbor::export::folder(&pool).await.unwrap();
        let text = String::from_utf8(out["memberships.csv"].clone()).unwrap();
        let mut rows = text.lines().map(|l| l.split(',').collect::<Vec<_>>());
        let at = rows.next().unwrap().iter().position(|c| *c == "billed_through").unwrap();
        let mut days: Vec<String> = rows.map(|r| r[at].to_string()).collect();
        days.sort();
        days
    };
    let before = (first - Days::new(1)).to_string();
    assert_eq!(days().await, [before.clone(), before.clone()], "a person or the files said it");
    // As an import left it before Harbor asked for the day in every file.
    let one = "(SELECT target_id FROM platform.import_record WHERE file = 'memberships' AND source_key = 'M-Ben')";
    let change = async |sql: String| {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
        assert_eq!(sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&mut *tx).await.unwrap().rows_affected(), 1);
        tx.commit().await.unwrap();
    };
    change(format!("UPDATE memberships.membership SET billed_through = NULL WHERE id = {one}")).await;
    assert_eq!(days().await, [String::new(), before.clone()], "nobody said it");
    // Loading Harbor's own files answers nothing, so it still waits for a person.
    let (own, _) = harbor::export::folder(&pool).await.unwrap();
    let waits = async |name: &str| {
        let again = run_folder(&app, &own, name, false, &actor()).await.unwrap();
        assert_eq!(again.state, "done", "{:?}", again.failure);
        let refused = refused(&pool, again.id).await;
        assert!(refused.len() == 1 && refused[0].1.starts_with("billed_through is empty"), "{refused:?}");
        held(&pool).await
    };
    let ada = ("Ada".to_string(), Some(first - Days::new(1)));
    assert_eq!(waits("own").await, [ada.clone(), ("Ben".to_string(), None)]);
    assert_eq!(days().await, [String::new(), before.clone()]);
    // Sold here, and not billed yet.
    change("DELETE FROM platform.import_record WHERE file = 'memberships' AND source_key = 'M-Ben'".into()).await;
    assert_eq!(days().await, [before, "never".to_string()]);
    // On an empty install it stays out until somebody has said it.
    sqlx::raw_sql(
        "SET session_replication_role = replica;
         TRUNCATE platform.club, people.person, catalog.plan, platform.import_batch, platform.audit_log CASCADE;
         RESET session_replication_role;",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(waits("empty").await, [ada]);
}

/// Billed as it stands, a wrong column would ask everybody for the right number in the wrong money.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_currency_than_the_clubs_is_loaded_only_after_a_person_said_so(pool: PgPool) {
    const ONE: &str = "1 row of memberships.csv at Tidewater a is in EUR. The club charges in USD.";
    let app = app(pool.clone());
    let boss = someone(&app, &["imports.run"]).await;
    let through = month().1.to_string();
    let long_ago = day() - Months::new(5);
    let in_euros = |who: &str| {
        let mut all = files(&[("Ada", "active", long_ago, None, &through, "129.00"), ("Ben", "active", long_ago, None, &through, "129.00")]);
        let text = String::from_utf8(all["memberships.csv"].clone()).unwrap();
        let rows: Vec<String> = text.lines().map(|l| if l.starts_with(&format!("M-{who},")) { l.replace(",USD", ",EUR") } else { l.into() }).collect();
        all.insert("memberships.csv".into(), (rows.join("\n") + "\n").into_bytes());
        all
    };
    let batch = async || -> Uuid {
        sqlx::query_scalar("SELECT id FROM platform.import_batch ORDER BY created_at DESC, id DESC LIMIT 1").fetch_one(&pool).await.unwrap()
    };
    let events = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'import.other_currency'").fetch_one(&pool).await.unwrap()
    };

    let no = run_folder(&app, &in_euros("Ben"), "files", false, &actor()).await.err().unwrap().to_string();
    assert!(no.contains(ONE), "{no}");
    let id = batch().await;
    let at = format!("/v1/imports/{id}/load");
    let asked = boss.get(&format!("/v1/imports/{id}")).await.body;
    let one = json!([{ "file": "memberships", "club": "Tidewater a", "club_currency": "USD", "currency": "EUR", "rows": 1, "text": ONE }]);
    assert_eq!((&asked["state"], &asked["other_currency"]), (&json!("ready"), &one), "{asked}");
    let no = boss.send("POST", &at, Some(json!({}))).await;
    assert_eq!((no.status.as_u16(), &no.body["field"]), (409, &json!("currencies_right")), "{}", no.body);
    assert_eq!((held(&pool).await.len(), events().await), (0, 0));

    assert_eq!(boss.send("POST", &at, Some(json!({ "currencies_right": true }))).await.status, 202);
    app.run(Job::Load(id), None).await.unwrap();
    assert_eq!((held(&pool).await.len(), events().await), (2, 1));

    // The same again is known, and so is a member who pays in the club's own.
    load(&app, &in_euros("Ben")).await;

    // The club itself may not change its currency unseen either.
    let mut moved = files(&[]);
    moved.insert("clubs.csv".into(), b"id,name,time_zone,currency,country\nCa,Tidewater a,America/New_York,EUR,US\n".to_vec());
    let no = run_folder(&app, &moved, "files", false, &actor()).await.err().unwrap().to_string();
    assert!(no.contains("Tidewater a is in EUR in these files, and in USD in Harbor."), "{no}");
    let now: String = sqlx::query_scalar("SELECT currency::text FROM platform.club").fetch_one(&pool).await.unwrap();
    assert_eq!(now, "USD");
}
