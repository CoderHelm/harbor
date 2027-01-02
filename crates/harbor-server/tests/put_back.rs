//! A database that was put back to an earlier state charges nobody by itself until a person says so. docs/backups.md promises it.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use billing_help::{World, backup, cards, goes_on, gone, paid, put_back, send, taken, world, world_in};
use common::{Client, app, program, with_key};
use harbor::app::App;
use harbor::billing::put_back::{Home, right_folder};
use harbor::billing::{self, debts, runs};
use harbor::files::Files;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// The regular work of an hour.
async fn hour(w: &World) {
    billing::put_back::look(&program(&w.app).await).await.unwrap();
    debts::installments(&program(&w.app).await, w.club).await.unwrap();
    debts::daily(&program(&w.app).await, w.club).await.unwrap();
}

/// A club where everybody owes a month, with a card that works by now.
async fn owing(pool: PgPool, members: usize) -> World {
    let w = world(app(pool), &vec!["declined"; members]).await;
    w.billed().await;
    cards(&w, "good").await;
    w
}

async fn bills_by_itself(w: &World) {
    let r = send(&w.desk, "PUT", &format!("/v1/clubs/{}/billing/by-itself", w.club), json!({ "bills": true }), Some(0)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

/// Three days go by, so the next try is due.
async fn three_days(w: &World) {
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 3").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 3").execute(&w.pool).await.unwrap();
}

async fn payments(w: &World) -> i64 {
    w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await
}

fn beside(w: &World) -> String {
    format!("moves/asked/{}.json", w.club)
}

async fn take(w: &World, more: Value) -> common::Reply {
    let method: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment_method WHERE account_id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    let mut body = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored", "method_id": method });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    send(&w.desk, "POST", "/v1/payments", body, None).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_try_that_was_paid_since_the_backup_is_not_made_again(pool: PgPool) {
    let mut w = owing(pool, 1).await;
    three_days(&w).await;
    let copy = backup(&mut w).await;
    hour(&w).await;
    assert_eq!((taken(&w).await, w.owes(0).await), (PRICE, 0));

    for _ in 0..3 {
        hour(&copy).await;
    }
    assert_eq!((taken(&copy).await, copy.owes(0).await), (PRICE, PRICE), "nobody is charged a second time");
    let why = put_back(&copy).await;
    assert_eq!((why["why"].as_str(), why["knows_until"].is_string()), (Some("older"), true), "{why}");
    assert_eq!(copy.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'billing.put_back' AND $1 IS NOT NULL").await, 1);
    assert!(harbor::watch::overdue(&program(&copy.app).await).await.unwrap().iter().any(|(what, _)| *what == "billing_stopped"));
    assert_eq!(put_back(&w).await, Value::Null, "the install that was not restored goes on");
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_of_a_bill_that_was_paid_since_the_backup_is_not_charged_again(pool: PgPool) {
    // Nobody has tried this bill yet. A debt that is open has steps of its own.
    let mut w = world(app(pool), &["good"]).await;
    let bill = w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": PRICE }] })).await;
    let bill = bill["id"].as_str().unwrap();
    let today = billing::settings::today("America/New_York");
    let parts = json!({ "parts": [{ "due_on": today, "amount_minor": 4_000 }, { "due_on": today + chrono::Days::new(30), "amount_minor": PRICE - 4_000 }] });
    w.done("POST", &format!("/v1/invoices/{bill}/installments"), parts).await;
    let copy = backup(&mut w).await;
    hour(&w).await;
    assert_eq!(taken(&w).await, 4_000);
    hour(&copy).await;
    hour(&copy).await;
    assert_eq!(taken(&copy).await, 4_000);
    assert!(put_back(&copy).await["id"].is_string());
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_from_before_the_first_run_knows_that_there_was_one(pool: PgPool) {
    let mut w = world(app(pool), &["good"]).await;
    let run = w.looked(false).await;
    let copy = backup(&mut w).await;
    w.say_start(run).await;
    runs::bill(&program(&w.app).await, run, None).await.unwrap();
    assert_eq!(taken(&w).await, PRICE);
    copy.say_start(run).await;
    runs::bill(&program(&copy.app).await, run, None).await.unwrap();
    assert_eq!(taken(&copy).await, PRICE, "nobody is charged a second time");
    assert_eq!(put_back(&copy).await["why"], "older");
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_restore_stops_it_again(pool: PgPool) {
    let mut w = owing(pool, 2).await;
    three_days(&w).await;
    let mut first = backup(&mut w).await;
    hour(&w).await;
    hour(&first).await;
    goes_on(&first).await;
    hour(&first).await;
    assert_eq!(put_back(&first).await, Value::Null, "what was compared stops nothing any more");

    cards(&first, "declined").await;
    let second = backup(&mut first).await;
    cards(&first, "good").await;
    let before = taken(&first).await;
    take(&first, json!({ "more_than_owed": true, "again": true })).await;
    assert_eq!(taken(&first).await, before + PRICE);
    hour(&second).await;
    assert_eq!(put_back(&second).await["why"], "older");
    assert_eq!(second.number("SELECT count(*) FROM billing.put_back WHERE $1 IS NOT NULL").await, 2);
    gone(first).await;
    gone(second).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_the_file_nobody_is_charged(pool: PgPool) {
    let w = owing(pool, 1).await;
    // It is there but nobody can read it.
    w.app.files.put(&beside(&w), b"not what Harbor writes".to_vec()).await.unwrap();
    three_days(&w).await;
    assert!(billing::put_back::look(&program(&w.app).await).await.is_err());
    debts::daily(&program(&w.app).await, w.club).await.ok();
    assert_eq!((taken(&w).await, put_back(&w).await), (0, Value::Null), "it waits, and nothing was found yet");

    w.app.files.put(&beside(&w), b"[]".to_vec()).await.unwrap();
    hour(&w).await;
    let took = taken(&w).await;
    sqlx::query("UPDATE billing.on_record SET asked_kept = true").execute(&w.pool).await.unwrap();
    w.app.files.remove(&beside(&w)).await.unwrap();
    hour(&w).await;
    assert_eq!((taken(&w).await, put_back(&w).await["why"].as_str()), (took, Some("older")), "the file that was there is gone");
    goes_on(&w).await;
    hour(&w).await;
    assert_eq!(put_back(&w).await, Value::Null, "a file that is gone is asked about once");
}

/// The same club on a server that says which install it is.
async fn on_install(w: &World, id: &str, from_snapshot: bool) -> World {
    let app = App { home: Arc::new(Home::new(Some(id), from_snapshot)), ..w.app.clone() };
    let desk = common::with_person(&app, billing_help::EVERYTHING).await;
    World { app, pool: w.pool.clone(), desk, club: w.club, accounts: w.accounts.clone() }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_update_of_an_install_that_was_never_restored_stops_nothing(pool: PgPool) {
    let w = owing(pool, 2).await;
    three_days(&w).await;
    // Everything was here before the update that brought the question.
    sqlx::query("UPDATE billing.home SET older = true, install = NULL").execute(&w.pool).await.unwrap();
    let new = on_install(&w, "tidewater", false).await;
    // A server of the release before is still there beside the new one.
    let (_, _, _) = tokio::join!(hour(&w), hour(&new), hour(&new));
    assert_eq!((taken(&w).await, put_back(&new).await), (PRICE * 2, Value::Null));
    let kept: Option<String> = sqlx::query_scalar("SELECT install FROM billing.home").fetch_one(&w.pool).await.unwrap();
    assert!(kept.is_some_and(|id| id.len() == 64 && !id.contains("tidewater")), "only a fingerprint is kept");
    // The next update, and a server that was told nothing.
    hour(&on_install(&w, "tidewater", false).await).await;
    hour(&w).await;
    assert_eq!(put_back(&new).await, Value::Null);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_database_on_another_install_waits_for_a_person(pool: PgPool) {
    let w = owing(pool, 1).await;
    three_days(&w).await;
    hour(&on_install(&w, "first", false).await).await;
    let took = taken(&w).await;
    let second = on_install(&w, "second", true).await;
    for _ in 0..2 {
        let (_, _) = tokio::join!(hour(&second), hour(&second));
    }
    let now = put_back(&second).await;
    assert_eq!((now["why"].as_str(), taken(&w).await), (Some("elsewhere"), took), "{now}");
    assert!(!now.to_string().contains("second"));
    assert_eq!(second.number("SELECT count(*) FROM billing.put_back WHERE $1 IS NOT NULL").await, 1);
    goes_on(&second).await;
    hour(&second).await;
    assert_eq!(put_back(&second).await, Value::Null);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_snapshot_from_before_the_question_waits_as_well(pool: PgPool) {
    let w = owing(pool, 1).await;
    three_days(&w).await;
    sqlx::query("UPDATE billing.home SET older = true, install = NULL").execute(&w.pool).await.unwrap();
    let new = on_install(&w, "second", true).await;
    hour(&new).await;
    assert_eq!((taken(&w).await, put_back(&new).await["why"].as_str()), (0, Some("elsewhere")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_who_just_signed_in_resumes(pool: PgPool) {
    let w = owing(pool, 1).await;
    assert!(billing::put_back::restored(&program(&w.app).await).await.unwrap());
    assert!(!billing::put_back::restored(&program(&w.app).await).await.unwrap(), "said twice, it is one");
    let now = put_back(&w).await;
    assert_eq!(now["why"], "restored");
    let path = format!("/v1/billing/put-back/{}/go-on", now["id"].as_str().unwrap());
    for rights in [&["billing.write", "settings.manage"][..], harbor::auth::PERMISSIONS] {
        assert_eq!(send(&with_key(&w.app, rights).await, "POST", &path, json!({}), None).await.status, StatusCode::FORBIDDEN);
    }
    let staff = common::with_person(&w.app, &["billing.write"]).await;
    assert_eq!(send(&staff, "POST", &path, json!({}), None).await.status, StatusCode::FORBIDDEN);
    assert!(put_back(&w).await["id"].is_string());

    // The other buttons that let something charge again lead here.
    let by_itself = format!("/v1/clubs/{}/billing/by-itself", w.club);
    bills_by_itself(&w).await;
    w.done("POST", &by_itself, json!({ "action": "pause", "reason": "We look at it" })).await;
    let no = w.ask("POST", &by_itself, json!({ "action": "go_on" })).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    goes_on(&w).await;
    w.done("POST", &by_itself, json!({ "action": "go_on" })).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_are_warned_once_and_a_key_takes_nothing(pool: PgPool) {
    let w = owing(pool, 1).await;
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    let no = take(&w, json!({})).await;
    assert_eq!((no.status, no.body["field"].as_str(), taken(&w).await), (StatusCode::UNPROCESSABLE_ENTITY, Some("despite_restore"), 0), "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("earlier"), "{}", no.body);

    let key = with_key(&w.app, &["billing.write", "billing.read"]).await;
    let cash = json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "cash", "despite_restore": true });
    let no = send(&key, "POST", "/v1/payments", cash, None).await;
    assert_eq!((no.status, w.owes(0).await), (StatusCode::CONFLICT, PRICE), "{}", no.body);

    let yes = take(&w, json!({ "despite_restore": true })).await;
    assert_eq!((yes.status, taken(&w).await, w.owes(0).await), (StatusCode::CREATED, PRICE, 0), "{}", yes.body);
    // Giving money back stays possible.
    let payment = yes.body["id"].as_str().unwrap();
    let back = w.ask("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "amount_minor": 100, "reason": "Asked for it" })).await;
    assert!(back.status.is_success(), "{}", back.body);
}

/// Every way staff take money, as the request names it.
const TAKES: [&str; 6] =
    ["/v1/billing/debts/{id}/charge", "/v1/billing/failures/{id}", "/v1/desk/charges", "/v1/desk/payments", "/v1/payments", "/v1/terminals/{id}/payments"];

#[test]
fn the_list_of_ways_to_take_money_is_whole() {
    let api = serde_json::to_value(harbor::app::openapi()).unwrap();
    let asks = |to: &Value| {
        let name = to["requestBody"]["content"]["application/json"]["schema"]["$ref"].as_str().and_then(|r| r.rsplit('/').next()).unwrap_or_default();
        let asked = to["parameters"].as_array().is_some_and(|all| all.iter().any(|p| p["name"] == "despite_restore"));
        asked || api["components"]["schemas"][name]["properties"]["despite_restore"].is_object()
    };
    let ways: Vec<&String> = api["paths"].as_object().unwrap().iter().filter(|(_, at)| asks(&at["post"])).map(|(path, _)| path).collect();
    assert_eq!(ways, TAKES, "each has its line in the test below");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_takes_money_first_after_a_restore_is_warned_and_nothing_is_taken(pool: PgPool) {
    const WAYS: usize = 10;
    let mut w = owing(pool, WAYS).await;
    three_days(&w).await;
    sqlx::query(
        "UPDATE billing.payment_failure SET kind = 'refused', next = 'person' WHERE payment_id = (SELECT id FROM billing.payment WHERE account_id = $1)",
    )
    .bind(w.accounts[6])
    .execute(&w.pool)
    .await
    .unwrap();
    let reader = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO billing.terminal (id, club_id, provider_account_id, device, name) SELECT $1, club_id, id, 'V400m-324688179', 'Front desk' FROM billing.provider_account WHERE state = 'on'",
    )
    .bind(reader)
    .execute(&w.pool)
    .await
    .unwrap();
    let link = w.done("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[7]), json!({ "kind": "card" })).await;
    let secret = link["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
    let (person, method): (Vec<Uuid>, Vec<Uuid>) = sqlx::query_as::<_, (Uuid, Uuid)>(
        "SELECT a.person_id, m.id FROM unnest($1::uuid[]) WITH ORDINALITY x(id, n) JOIN billing.account a USING (id) JOIN billing.payment_method m ON m.account_id = a.id ORDER BY n",
    )
    .bind(&w.accounts)
    .fetch_all(&w.pool)
    .await
    .unwrap()
    .into_iter()
    .unzip();
    let refused = w.last(6).await.0;
    let debt: Uuid = sqlx::query_scalar("SELECT id FROM billing.debt_case WHERE account_id = $1").bind(w.accounts[5]).fetch_one(&w.pool).await.unwrap();
    let mut bill = Vec::new();
    for n in 8..WAYS {
        bill.push(sqlx::query_scalar::<_, Uuid>("SELECT id FROM billing.invoice WHERE account_id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap());
    }
    let methods = json!({ "club_id": w.club, "methods": ["check"] });
    let manager = common::with_person(&w.app, harbor::auth::PERMISSIONS).await;
    assert_eq!(send(&manager, "PUT", "/v1/desk/pay-methods", methods, None).await.status, StatusCode::OK);
    let copy = backup(&mut w).await;
    hour(&w).await;
    let took = taken(&w).await;
    assert!(took >= PRICE * 6, "most have paid since, and the copy does not know it");

    let check = json!([{ "method": "check", "amount_minor": PRICE, "reference": "1042" }]);
    // The last says whether the provider takes it. The invented one has no card readers.
    let ways = [
        (
            "/v1/payments",
            "/v1/payments".to_owned(),
            json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored", "method_id": method[0] }),
            true,
        ),
        ("/v1/payments", "/v1/payments".to_owned(), json!({ "account_id": w.accounts[1], "amount_minor": PRICE, "how": "cash" }), false),
        (
            "/v1/desk/charges",
            "/v1/desk/charges".to_owned(),
            json!({ "club_id": w.club, "person_id": person[2], "method_id": method[2], "amount_minor": PRICE, "owed_minor": PRICE }),
            true,
        ),
        (
            "/v1/desk/payments",
            "/v1/desk/payments".to_owned(),
            json!({ "club_id": w.club, "person_id": person[3], "payments": check, "owed_minor": PRICE }),
            false,
        ),
        // Just one bill at the desk.
        (
            "/v1/desk/charges",
            "/v1/desk/charges".to_owned(),
            json!({ "club_id": w.club, "person_id": person[8], "method_id": method[8], "amount_minor": PRICE, "owed_minor": PRICE, "invoice_id": bill[0] }),
            true,
        ),
        (
            "/v1/desk/payments",
            "/v1/desk/payments".to_owned(),
            json!({ "club_id": w.club, "person_id": person[9], "payments": check, "owed_minor": PRICE, "invoice_id": bill[1] }),
            false,
        ),
        ("/v1/terminals/{id}/payments", format!("/v1/terminals/{reader}/payments"), json!({ "account_id": w.accounts[4], "amount_minor": PRICE }), false),
        ("/v1/billing/debts/{id}/charge", format!("/v1/billing/debts/{debt}/charge"), json!({}), true),
        ("/v1/billing/failures/{id}", format!("/v1/billing/failures/{refused}"), json!({ "action": "again", "reason": "The card is there again" }), true),
    ];
    assert!(TAKES.iter().all(|way| ways.iter().any(|w| w.0 == *way)));
    let desk = common::with_person(&copy.app, harbor::auth::PERMISSIONS).await;
    let key = with_key(&copy.app, harbor::auth::PERMISSIONS).await;
    let anew = async || sqlx::query("DELETE FROM billing.put_back").execute(&copy.pool).await.unwrap();
    let say = |way: &str, path: &str, body: &Value| {
        let mut body = body.clone();
        if way.ends_with("/charge") {
            return (format!("{path}?despite_restore=true"), body);
        }
        body["despite_restore"] = true.into();
        (path.to_owned(), body)
    };
    let mut wrong = Vec::new();
    for (way, path, body, _) in &ways {
        // Each of them is the very first thing after the restore.
        for despite in [false, true] {
            anew().await;
            let (path, body) = if despite { say(way, path, body) } else { (path.clone(), body.clone()) };
            let before = (taken(&copy).await, payments(&copy).await);
            let no = send(&desk, "POST", &path, body.clone(), None).await;
            let after = (taken(&copy).await, payments(&copy).await);
            if (no.status, no.body["field"].as_str()) != (StatusCode::UNPROCESSABLE_ENTITY, Some("despite_restore")) || before != after {
                wrong.push(format!("{path} {body}: {} {before:?} {after:?}", no.status));
                continue;
            }
            assert_eq!(put_back(&copy).await["why"], "older");
            anew().await;
            let no = send(&key, "POST", &path, body, None).await;
            assert!([StatusCode::FORBIDDEN, StatusCode::CONFLICT].contains(&no.status), "a key never, {path}: {}", no.body);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!((taken(&copy).await, payments(&copy).await), (took, WAYS as i64));
    anew().await;
    let no = Client::new(&copy.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    assert_eq!((no.status, payments(&copy).await), (StatusCode::CONFLICT, WAYS as i64), "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("Nothing was charged"), "{}", no.body);

    // Whoever has read it can go on.
    let (mut more, mut told) = (0, 0);
    for (way, path, body, at_provider) in &ways {
        let (path, body) = say(way, path, body);
        let yes = send(&desk, "POST", &path, body, None).await;
        assert!(yes.status.is_success(), "{path}: {}", yes.body);
        more += if *at_provider { PRICE } else { 0 };
        assert_eq!(taken(&copy).await, took + more, "{path}");
        let said = "SELECT count(*) FROM platform.audit_log WHERE action = 'payment.taken_despite_restore' AND actor ->> 'kind' = 'staff' AND $1 IS NOT NULL";
        told += 1;
        assert_eq!(copy.number(said).await, told, "Activity names who went on, {path}");
    }
    gone(copy).await;
}

/// The same database while the folder of its files cannot be read.
async fn cannot_read(w: &World) -> World {
    let broken = new_folder();
    let Files::Folder(folder) = &broken else { unreachable!() };
    std::fs::write(folder.join("moves"), b"").unwrap();
    in_folder(w, broken).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cash_that_nobody_could_check_says_so_in_activity(pool: PgPool) {
    let w = owing(pool, 1).await;
    hour(&w).await;
    let broken = cannot_read(&w).await;
    let before = payments(&w).await;
    assert_eq!(take(&broken, json!({})).await.status, StatusCode::INTERNAL_SERVER_ERROR, "no card is charged meanwhile");
    assert_eq!(payments(&w).await, before);
    let cash = take(&broken, json!({ "how": "cash", "method_id": null })).await;
    assert_eq!(cash.status, StatusCode::CREATED, "{}", cash.body);
    let said: (Option<Uuid>, String, Option<Value>) =
        sqlx::query_as("SELECT subject_id, actor ->> 'kind', after FROM platform.audit_log WHERE action = 'payment.taken_unchecked'")
            .fetch_one(&w.pool)
            .await
            .unwrap();
    assert_eq!(said, (cash.body["id"].as_str().unwrap().parse().ok(), "staff".into(), None), "fixed words, and no address");

    // A right that is missing is an error at once, for cash as well.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Files::Folder(folder) = &w.app.files else { unreachable!() };
        let (moves, rights) = (folder.join("moves"), |mode| std::fs::Permissions::from_mode(mode));
        std::fs::set_permissions(&moves, rights(0o000)).unwrap();
        let no = take(&w, json!({ "how": "cash", "method_id": null, "again": true })).await;
        std::fs::set_permissions(&moves, rights(0o755)).unwrap();
        assert_eq!((no.status, payments(&w).await), (StatusCode::INTERNAL_SERVER_ERROR, before + 1), "{}", no.body);
    }
}

/// The last door, for a way that would forget to ask.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_was_saved_before_anybody_knew_of_the_restore_is_not_sent(pool: PgPool) {
    use harbor::billing::payments::{Began, Want, begin_charge, send as sends};
    let w = owing(pool, 1).await;
    three_days(&w).await;
    let app = program(&w.app).await;
    let staff = json!({ "kind": "staff", "id": Uuid::now_v7(), "name": "Rosa" });
    for known in [false, true] {
        if known {
            billing::put_back::restored(&app).await.unwrap();
        }
        let mut tx = app.pool.begin().await.unwrap();
        let payer = billing::invoices::hold(&mut tx, w.accounts[0]).await.unwrap();
        let want = Want { amount: PRICE, invoice: None, run_item: None, cause: "staff", method: None, actor: &staff };
        let Began::Asked(id, ask) = begin_charge(&app, &mut tx, &payer, want).await.unwrap() else { panic!("staff may ask") };
        tx.commit().await.unwrap();
        if !known {
            billing::put_back::restored(&app).await.unwrap();
        }
        sends(&app, *ask).await.unwrap();
        let state: String = sqlx::query_scalar("SELECT state FROM billing.payment WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
        assert_eq!((state.as_str(), taken(&w).await), if known { ("paid", PRICE) } else { ("missed", 0) });
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_reads_that_nothing_was_charged(pool: PgPool) {
    let w = owing(pool, 1).await;
    let made = w.done("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[0]), json!({ "kind": "card" })).await;
    let secret = made["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    let no = Client::new(&w.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    let said = no.body["detail"].as_str().unwrap();
    assert!(said.contains("Nothing was charged") && !said.contains("database"), "{said}");
    assert_eq!((payments(&w).await, taken(&w).await), (1, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_from_before_the_restore_comes_back_with_its_notice(pool: PgPool) {
    let mut w = owing(pool, 1).await;
    three_days(&w).await;
    let copy = backup(&mut w).await;
    hour(&w).await;
    let (payment, state, _) = w.last(0).await;
    assert_eq!((state.as_str(), payments(&copy).await), ("paid", 1));
    hour(&copy).await;
    for _ in 0..2 {
        assert!(copy.notice(paid(payment, PRICE), "n1").await.is_success());
    }
    assert_eq!((copy.last(0).await.0, copy.last(0).await.1.as_str(), copy.owes(0).await), (payment, "paid", 0));
    goes_on(&copy).await;
    hour(&copy).await;
    assert_eq!(taken(&copy).await, PRICE);
    copy.sound().await;
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_a_person_resumed_everything_goes_on_as_it_was(pool: PgPool) {
    let w = owing(pool, 1).await;
    bills_by_itself(&w).await;
    three_days(&w).await;
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    hour(&w).await;
    assert_eq!((taken(&w).await, payments(&w).await), (0, 1), "no try, and none is counted");
    let about = w.get(&format!("/v1/clubs/{}/billing/by-itself", w.club)).await;
    assert_eq!((about["bills"].as_bool(), &about["paused_by"]), (Some(true), &Value::Null), "{about}");
    goes_on(&w).await;
    hour(&w).await;
    assert_eq!((taken(&w).await, w.owes(0).await), (PRICE, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_without_an_answer_ends_once_and_is_not_made_while_it_waits(pool: PgPool) {
    let w = owing(pool, 1).await;
    three_days(&w).await;
    cards(&w, "lost").await;
    hour(&w).await;
    assert_eq!((payments(&w).await, taken(&w).await), (2, 0));
    // It was saved, and never reached the provider. The card would work now.
    cards(&w, "good").await;
    sqlx::query("UPDATE billing.payment SET state = 'sent' WHERE id = $1").bind(w.last(0).await.0).execute(&w.pool).await.unwrap();
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    for _ in 0..3 {
        billing::payments::loose_ends(&program(&w.app).await, w.club, None).await.unwrap();
        hour(&w).await;
    }
    let asked = w.number("SELECT count(*) FROM billing.provider_ask WHERE $1 IS NOT NULL").await;
    assert!((taken(&w).await, payments(&w).await) == (0, 2) && asked < 12, "{asked} questions");
    assert_eq!(w.owes(0).await, PRICE);
    goes_on(&w).await;
    three_days(&w).await;
    hour(&w).await;
    billing::payments::loose_ends(&program(&w.app).await, w.club, None).await.unwrap();
    assert!(taken(&w).await <= PRICE, "once at the most");
    w.sound().await;
}

const MARK: &str = "moves/asked/install.json";

/// The same database on a server that looks in another folder.
async fn in_folder(w: &World, files: Files) -> World {
    let app = App { files, ..w.app.clone() };
    let desk = common::with_person(&app, billing_help::EVERYTHING).await;
    World { app, pool: w.pool.clone(), desk, club: w.club, accounts: w.accounts.clone() }
}

fn new_folder() -> Files {
    Files::Folder(tempfile::tempdir().unwrap().keep())
}

/// The mark of the database, and the one in the folder.
async fn marks(w: &World) -> (Option<String>, Option<String>) {
    let here = sqlx::query_scalar("SELECT mark::text FROM billing.home").fetch_one(&w.pool).await.unwrap();
    let there = w.app.files.get(MARK).await.unwrap().map(|b| serde_json::from_slice::<Value>(&b).unwrap()["id"].as_str().unwrap().to_owned());
    (here, there)
}

fn restores(w: &World) -> impl Future<Output = i64> + '_ {
    w.number("SELECT count(*) FROM billing.put_back WHERE $1 IS NOT NULL")
}

async fn without_its_mark(w: &World) {
    sqlx::query("UPDATE billing.home SET mark = NULL").execute(&w.pool).await.unwrap();
}

/// As right after the update that brought the marks.
async fn never_marked(w: &World) {
    without_its_mark(w).await;
    w.app.files.remove(MARK).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_database_without_its_folder_waits_and_says_where_it_looked(pool: PgPool) {
    let w = owing(pool, 1).await;
    hour(&w).await;
    three_days(&w).await;
    // Nothing was ever asked for beside the runs, and the first who does anything is at the desk.
    sqlx::query("UPDATE billing.on_record SET kept = false, asked_kept = false").execute(&w.pool).await.unwrap();
    let new = in_folder(&w, new_folder()).await;
    let no = take(&new, json!({ "despite_restore": true })).await;
    assert_eq!((no.status, no.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("despite_restore")), "{}", no.body);
    hour(&new).await;
    let why = put_back(&new).await;
    let Files::Folder(folder) = &new.app.files else { unreachable!() };
    assert_eq!((why["why"].as_str(), why["looked_in"].as_str(), taken(&new).await), (Some("files"), folder.to_str(), 0), "{why}");
    let desk = common::with_person(&new.app, &["desk.use"]).await;
    assert_eq!(desk.get("/v1/billing/put-back").await.body["put_back"]["looked_in"], Value::Null, "the desk reads no folders");

    // Once a person has resumed, this is its folder.
    goes_on(&new).await;
    hour(&new).await;
    hour(&new).await;
    assert_eq!((put_back(&new).await, taken(&new).await), (Value::Null, PRICE));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_folder_of_another_install_is_not_taken_for_its_own(pool: PgPool) {
    let w = owing(pool, 1).await;
    never_marked(&w).await;
    let other = in_folder(&w, new_folder()).await;
    hour(&other).await;
    without_its_mark(&w).await;
    hour(&w).await;
    three_days(&w).await;
    assert_ne!(marks(&w).await.1, marks(&other).await.1);
    hour(&other).await;
    assert_eq!((put_back(&other).await["why"].as_str(), taken(&other).await), (Some("older"), 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_from_before_the_marks_waits_beside_a_folder_where_somebody_paid(pool: PgPool) {
    let mut w = owing(pool, 1).await;
    never_marked(&w).await;
    let copy = backup(&mut w).await;
    hour(&w).await;
    assert!(marks(&w).await.0.is_some() && marks(&copy).await.0.is_none());
    hour(&copy).await;
    assert_eq!(put_back(&copy).await["why"], "older");
    gone(copy).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_server_that_ended_between_the_two_marks_goes_on_where_nobody_ever_paid(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    hour(&w).await;
    let (_, there) = marks(&w).await;
    without_its_mark(&w).await;
    hour(&w).await;
    assert_eq!((marks(&w).await, restores(&w).await), ((there.clone(), there), 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_install_that_was_never_marked_is_marked_once_and_nothing_stops(pool: PgPool) {
    let w = owing(pool, 2).await;
    three_days(&w).await;
    never_marked(&w).await;
    assert_eq!(marks(&w).await, (None, None));
    // Several servers start at the same moment.
    let (_, _, _, _) = tokio::join!(hour(&w), hour(&w), hour(&w), take(&w, json!({})));
    let (here, there) = marks(&w).await;
    assert!(here.is_some() && here == there, "{here:?} {there:?}");
    for _ in 0..2 {
        hour(&w).await;
    }
    assert_eq!((marks(&w).await, restores(&w).await, taken(&w).await), ((here, there), 0, PRICE * 2));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_command_in_the_wrong_folder_does_nothing_and_names_it(pool: PgPool) {
    let w = owing(pool, 1).await;
    three_days(&w).await;
    never_marked(&w).await;
    let typed = |w: World| World { app: App { home: Arc::new(Home::default().typed()), ..w.app }, ..w };
    // Where nothing is marked yet it works, and leaves the marks to the server.
    let here = typed(in_folder(&w, w.app.files.clone()).await);
    right_folder(&program(&here.app).await).await.unwrap();
    assert_eq!(marks(&w).await, (None, None));
    hour(&w).await;
    right_folder(&program(&here.app).await).await.unwrap();

    let wrong = typed(in_folder(&w, new_folder()).await);
    let Files::Folder(folder) = &wrong.app.files else { unreachable!() };
    let no = right_folder(&program(&wrong.app).await).await.unwrap_err().to_string();
    assert!(no.contains(folder.to_str().unwrap()) && no.contains("HARBOR_FILES"), "{no}");
    assert!(billing::put_back::look(&program(&wrong.app).await).await.is_err());
    assert_eq!((restores(&w).await, wrong.app.files.list("moves").await.unwrap().len()), (0, 0));

    // The program itself, as somebody types it.
    let options = w.pool.connect_options();
    let url = format!("{}/{}", std::env::var("DATABASE_URL").unwrap().rsplit_once('/').unwrap().0, options.get_database().unwrap());
    let run = |folder: &std::path::Path, what: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_harbor")).args([what, "--database-url", &url, "--files"]).arg(folder).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (done, said) = run(folder, "tidy");
    assert!(!done && said.contains(folder.to_str().unwrap()) && said.contains("HARBOR_FILES"), "{said}");
    assert_eq!(restores(&w).await, 0);
    // The one command that may begin a stop.
    assert!(run(folder, "restored").0);
    assert_eq!(put_back(&w).await["why"], "restored");
}

/// Every command, and why it may work in the folder of another database. Those without a reason take, send or book money.
const COMMANDS: [(&str, Option<&str>); 21] = [
    ("serve", Some("looks by itself, and begins a stop")),
    ("teams", Some("opens, closes and restores teams, whose own server looks")),
    ("migrate", Some("changes tables and no money")),
    ("demo", None),
    ("sign-in-link", Some("lets a person in")),
    ("api-key", Some("lets a program in, which the server looks after")),
    ("bring", Some("hands files to a server, which looks")),
    ("recipe", Some("reads another system")),
    ("export", Some("reads")),
    ("openapi", Some("needs no database")),
    ("check-audit", Some("reads")),
    ("restored", Some("is the one that begins a stop")),
    ("tidy", None),
    ("import format", Some("needs no database")),
    ("import template", Some("needs no database")),
    ("import example", Some("needs no database")),
    ("import check", Some("needs no database")),
    ("import preview", Some("reads")),
    ("import run", None),
    ("import deliver", None),
    ("import reconcile", Some("reads")),
];

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_command_stops_in_the_wrong_folder_or_has_a_reason_not_to(pool: PgPool) {
    let harbor = |args: &[&str]| std::process::Command::new(env!("CARGO_BIN_EXE_harbor")).args(args).output().unwrap();
    let listed = |of: &[&str]| -> Vec<String> {
        let help = String::from_utf8(harbor(&[of, &["--help"]].concat()).stdout).unwrap();
        let names = help.lines().skip_while(|l| *l != "Commands:").skip(1).take_while(|l| !l.is_empty());
        names
            .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
            .filter_map(|l| l.split_whitespace().next())
            .filter(|n| *n != "help")
            .map(String::from)
            .collect()
    };
    let mut all: Vec<String> = listed(&[]).into_iter().filter(|name| name != "import").collect();
    all.extend(listed(&["import"]).iter().map(|name| format!("import {name}")));
    let mut named: Vec<&str> = COMMANDS.iter().map(|c| c.0).collect();
    all.sort();
    named.sort_unstable();
    assert_eq!(all, named, "a new command is stopped, or says here why not");

    let w = owing(pool, 1).await;
    hour(&w).await;
    let wrong = tempfile::tempdir().unwrap();
    let old = tempfile::tempdir().unwrap();
    let options = w.pool.connect_options();
    let url = format!("{}/{}", std::env::var("DATABASE_URL").unwrap().rsplit_once('/').unwrap().0, options.get_database().unwrap());
    let (wrong, old) = (wrong.path().to_str().unwrap(), old.path().to_str().unwrap());
    let count = "SELECT (SELECT count(*) FROM billing.payment) + (SELECT count(*) FROM people.person) + (SELECT count(*) FROM billing.put_back) + (SELECT count(*) FROM platform.audit_log) WHERE $1 IS NOT NULL";
    let before = w.number(count).await;
    for (name, _) in COMMANDS.iter().filter(|c| c.1.is_none()) {
        let mut args: Vec<&str> = name.split(' ').collect();
        args.extend(["--database-url", &url, "--files", wrong]);
        match *name {
            "import run" => args.push(old),
            "import deliver" => args.extend([old, "--source", "old"]),
            _ => {}
        }
        let out = harbor(&args);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && said.contains("do not fit this database") && said.contains(wrong), "{name}: {said}");
        assert_eq!(w.number(count).await, before, "{name}");
    }
    assert!(!harbor(&["demo", "--large", "--database-url", &url, "--files", wrong]).status.success());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_a_resume_both_have_a_new_mark_and_a_restart_stops_nothing(pool: PgPool) {
    let mut w = owing(pool, 1).await;
    hour(&w).await;
    let before = backup(&mut w).await;
    let old = marks(&w).await;
    billing::put_back::restored(&program(&w.app).await).await.unwrap();
    goes_on(&w).await;
    let new = marks(&w).await;
    assert!(new.0 == new.1 && new != old);
    let again = world_in(&w, w.pool.clone()).await;
    hour(&again).await;
    assert_eq!((put_back(&again).await, marks(&again).await), (Value::Null, new));
    // A copy from before the resume does not know it.
    hour(&before).await;
    assert_eq!(put_back(&before).await["why"], "older");
    gone(before).await;
}
