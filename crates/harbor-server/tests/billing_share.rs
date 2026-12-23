//! A membership that several pay for: who pays what is shown before it is saved, comes to the whole, and never touches what is billed.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, club, membership, month, on, send, world};
use chrono::{Days, Months, NaiveDate};
use common::{Browser, app};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// Somebody with no membership of their own.
async fn person(w: &World, first: &str, home: Uuid) -> Uuid {
    sqlx::query_scalar("INSERT INTO people.person (id, first_name, last_name, home_club_id) VALUES ($1, $2, 'Reed', $3) RETURNING id")
        .bind(Uuid::now_v7())
        .bind(first)
        .bind(home)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

async fn holder(w: &World, n: usize) -> Uuid {
    sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap()
}

/// The first day of a month from this one on.
fn first(months: u32) -> NaiveDate {
    month().0 + Months::new(months)
}

async fn shares(w: &World, membership: Uuid) -> Value {
    w.get(&format!("/v1/memberships/{membership}/shares")).await
}

/// Who pays how much on one of the bills ahead.
fn pays(shares: &Value, bill: usize) -> Vec<(String, i64)> {
    let of = |p: &Value| (p["payer"].as_str().unwrap().to_string(), p["total_minor"].as_i64().unwrap());
    shares["bills"][bill]["payers"].as_array().unwrap().iter().map(of).collect()
}

fn who(list: &[(&str, i64)]) -> Vec<(String, i64)> {
    list.iter().map(|(n, a)| (n.to_string(), *a)).collect()
}

/// The answer to something that has to be refused, as the field and the words. It is refused before and when saving, with the same words.
async fn refused(w: &World, wish: Value) -> (String, String) {
    let seen = w.ask("POST", "/v1/billing/splits/preview", wish.clone()).await;
    let path = |rest: &str| format!("/v1/billing/splits/{}{rest}", wish["split_id"].as_str().unwrap_or_default());
    let r = match (&wish["add"], &wish["change"], &wish["end"]) {
        (Value::Null, Value::Null, end) => w.ask("POST", &path("/end"), end.clone()).await,
        (Value::Null, change, _) => {
            let version = version(w, wish["split_id"].as_str().unwrap()).await;
            send(&w.desk, "POST", &path(""), change.clone(), Some(version)).await
        }
        (add, ..) => w.ask("POST", "/v1/billing/splits", add.clone()).await,
    };
    assert!(r.status.is_client_error(), "{wish}: {} {}", r.status, r.body);
    assert_eq!((seen.status, &seen.body), (r.status, &r.body), "{wish}");
    (r.body["field"].as_str().unwrap_or_default().into(), r.body.to_string())
}

async fn version(w: &World, split: &str) -> i64 {
    let v: i32 = sqlx::query_scalar("SELECT version FROM billing.split WHERE id = $1").bind(split.parse::<Uuid>().unwrap()).fetch_one(&w.pool).await.unwrap();
    v.into()
}

/// The bills of a month as they were made, by payer.
async fn billed(w: &World, month: NaiveDate) -> Vec<(String, i64)> {
    let sql = "SELECT p.first_name || ' ' || p.last_name, i.total_minor FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id JOIN people.person p ON p.id = a.person_id
               WHERE i.club_id = $1 AND i.run_id = (SELECT id FROM billing.run WHERE club_id = $1 AND period_start = $2 AND kind = 'bill') ORDER BY 1";
    sqlx::query_as(sql).bind(w.club).bind(month).fetch_all(&w.pool).await.unwrap()
}

fn sorted(mut list: Vec<(String, i64)>) -> Vec<(String, i64)> {
    list.sort();
    list
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_next_bill_is_shown_before_anything_is_saved_and_is_what_the_run_bills(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 88_750, "starts_on": "2020-01-01" } })).await;
    let plan = w.get(&format!("/v1/clubs/{}/billing", w.club)).await["plans"][0]["plan_id"].clone();
    w.set(json!({ "plan": { "plan_id": plan, "ledger_code": "income", "tax_category": "sales" } })).await;
    let (m, ben, cleo) = (membership(&w, 0).await, person(&w, "Ben", w.club).await, person(&w, "Cleo", w.club).await);

    let alone = shares(&w, m).await;
    assert_eq!((alone["price_minor"].as_i64(), alone["opens_on"].as_str()), (Some(PRICE), Some(month().0.to_string().as_str())));
    assert_eq!((alone["parts"].as_array().unwrap().len(), pays(&alone, 0)), (0, who(&[("Ada0 Mossa", 14_045)])));

    let half = json!({ "membership_id": m, "person_id": ben, "share_ppm": 333_333, "starts_on": month().0 });
    let seen = w.done("POST", "/v1/billing/splits/preview", json!({ "add": half })).await;
    assert_eq!(w.number("SELECT count(*) FROM billing.split s WHERE $1::uuid IS NOT NULL").await, 0, "looking saves nothing");
    assert_eq!(w.number("SELECT count(*) FROM billing.account WHERE club_id = $1").await, 1, "not even an account");
    w.done("POST", "/v1/billing/splits", half).await;
    w.done("POST", "/v1/billing/splits", json!({ "membership_id": m, "person_id": cleo, "amount_minor": 2_500, "starts_on": month().0 })).await;
    let saved = shares(&w, m).await;
    assert_eq!(pays(&seen, 0)[0].1, pays(&saved, 0).iter().find(|p| p.0 == "Ben Reed").unwrap().1);
    let net: i64 =
        saved["bills"][0]["payers"].as_array().unwrap().iter().flat_map(|p| p["lines"].as_array().unwrap()).map(|l| l["net_minor"].as_i64().unwrap()).sum();
    assert_eq!((net, pays(&saved, 0).last().unwrap().0.as_str()), (PRICE, "Ada0 Mossa"), "the parts come to the whole, with its own payer last");

    w.billed().await;
    w.sound().await;
    assert_eq!(billed(&w, month().0).await, sorted(pays(&saved, 0)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn billed_days_keep_their_payers(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (m, ben) = (membership(&w, 0).await, person(&w, "Ben", w.club).await);
    let add = |from: NaiveDate| json!({ "membership_id": m, "person_id": ben, "amount_minor": 4_000, "starts_on": from });
    w.done("POST", "/v1/billing/splits", add(month().0)).await;
    w.billed().await;
    let before = billed(&w, month().0).await;
    let now = shares(&w, m).await;
    let split = now["parts"][0]["id"].clone();
    assert_eq!((now["billed_until"].as_str().unwrap(), now["opens_on"].as_str().unwrap()), (month().1.to_string().as_str(), first(1).to_string().as_str()));

    // Nothing that touches a billed day is saved, whichever way it is asked for.
    let cleo = person(&w, "Cleo", w.club).await;
    let new = json!({ "membership_id": m, "person_id": cleo, "amount_minor": 100, "starts_on": month().1 });
    let to = |from: NaiveDate| json!({ "from": from, "amount_minor": 5_000 });
    for (field, wish) in [
        ("starts_on", json!({ "add": new })),
        ("from", json!({ "split_id": split, "change": to(month().1) })),
        ("ends_on", json!({ "split_id": split, "end": { "ends_on": month().1 - Days::new(1) } })),
        ("ends_on", json!({ "split_id": split, "end": {} })),
    ] {
        let (at, text) = refused(&w, wish.clone()).await;
        assert!(at == field && text.contains(&month().1.to_string()), "{wish}: {at} {text}");
    }

    // From the first open day on it can change. The old terms end the day before.
    let path = format!("/v1/billing/splits/{}", split.as_str().unwrap());
    let seen = w.done("POST", "/v1/billing/splits/preview", json!({ "split_id": split, "change": to(first(1)) })).await;
    assert_eq!(pays(&seen, 0), who(&[("Ben Reed", 5_000), ("Ada0 Mossa", 7_900)]));
    assert_eq!(send(&w.desk, "POST", &path, to(first(1)), Some(9)).await.status, StatusCode::PRECONDITION_FAILED);
    let r = send(&w.desk, "POST", &path, to(first(1)), Some(1)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let after = shares(&w, m).await;
    let days: Vec<_> = after["parts"].as_array().unwrap().iter().map(|p| (p["amount_minor"].clone(), p["starts_on"].clone(), p["ends_on"].clone())).collect();
    assert_eq!(days, [(json!(4_000), json!(month().0), json!(month().1)), (json!(5_000), json!(first(1)), Value::Null)]);

    // A part that nobody was billed for can be taken away, and one that began ends on a day.
    let next = after["parts"][1]["id"].clone();
    w.done("POST", &format!("/v1/billing/splits/{}/end", next.as_str().unwrap()), json!({})).await;
    let left = shares(&w, m).await;
    assert_eq!((left["parts"].as_array().unwrap().len(), pays(&left, 0)), (1, who(&[("Ada0 Mossa", PRICE)])));

    // The next run bills its own month and has nothing to put right in this one.
    let run = w.looked_at(first(1), false).await;
    assert_eq!(w.get(&format!("/v1/billing/runs/{run}")).await["net_minor"], json!(PRICE));
    assert_eq!(billed(&w, month().0).await, before);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_that_begins_inside_a_period_counts_from_the_next_bill(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (m, ben) = (membership(&w, 0).await, person(&w, "Ben", w.club).await);
    let wish = |from: NaiveDate, to: Option<NaiveDate>| json!({ "membership_id": m, "person_id": ben, "share_ppm": 500_000, "starts_on": from, "ends_on": to });

    // Between two bills it would never be asked for, so that is said instead of saved.
    let (field, text) = refused(&w, json!({ "add": wish(on(10), Some(on(20))) })).await;
    assert!(field == "ends_on" && text.contains(&first(1).to_string()), "{field} {text}");

    let seen = w.done("POST", "/v1/billing/splits/preview", json!({ "add": wish(on(10), Some(first(2) + Days::new(9))) })).await;
    let bills: Vec<_> = seen["bills"].as_array().unwrap().iter().map(|b| (b["payers"].as_array().unwrap().len(), b["on"].clone())).collect();
    assert_eq!(bills[0].0, 1, "this month is its own payer's alone: {seen}");
    assert_eq!(&bills[1..], [(2, json!(first(1))), (1, json!(first(3)))], "the bill that begins before the last day still counts whole");
    assert_eq!(pays(&seen, 1), who(&[("Ben Reed", 6_450), ("Ada0 Mossa", 6_450)]));

    w.done("POST", "/v1/billing/splits", wish(on(10), Some(first(2) + Days::new(9)))).await;
    w.billed().await;
    w.sound().await;
    assert_eq!(billed(&w, month().0).await, who(&[("Ada0 Mossa", PRICE)]));
}

/// The bills ahead are the same whoever makes them, so a part can be agreed on before the club switches.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_can_be_made_while_the_other_system_still_bills(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (m, ben) = (membership(&w, 0).await, person(&w, "Ben", w.club).await);
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(pays(&shares(&w, m).await, 0), who(&[("Ada0 Mossa", PRICE)]));
    w.done("POST", "/v1/billing/splits", json!({ "membership_id": m, "person_id": ben, "share_ppm": 500_000, "starts_on": first(1) })).await;
    assert_eq!(pays(&shares(&w, m).await, 1), who(&[("Ben Reed", 6_450), ("Ada0 Mossa", 6_450)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn parts_that_do_not_add_up_are_refused_in_words(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (m, ada) = (membership(&w, 0).await, holder(&w, 0).await);
    let (ben, cleo, dan) = (person(&w, "Ben", w.club).await, person(&w, "Cleo", w.club).await, person(&w, "Dan", w.club).await);
    let add = |who: Uuid, ppm: Option<i64>, amount: Option<i64>| json!({ "membership_id": m, "person_id": who, "share_ppm": ppm, "amount_minor": amount, "starts_on": month().0 });
    let wish = |who: Uuid, ppm: Option<i64>, amount: Option<i64>| json!({ "add": add(who, ppm, amount) });
    let company: Uuid =
        sqlx::query_scalar("INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), 'Quayside Books') RETURNING id").fetch_one(&w.pool).await.unwrap();

    let (field, text) = refused(&w, wish(ben, None, Some(PRICE + 1))).await;
    assert!(field == "amount_minor" && text.contains("129.01 USD") && text.contains("costs 129.00 USD"), "{field} {text}");
    let share = json!({ "add": { "membership_id": m, "company_id": company, "share_ppm": 1_000_000, "starts_on": month().0 } });
    assert!(refused(&w, share).await.1.contains("by an agreement"));
    for (ppm, amount) in [(None, None), (Some(500_000), Some(100)), (Some(0), None), (None, Some(0))] {
        refused(&w, wish(ben, ppm, amount)).await;
    }
    assert_eq!(refused(&w, wish(ada, Some(500_000), None)).await.0, "person_id", "whoever pays for it already has no part to add");

    w.done("POST", "/v1/billing/splits", add(ben, Some(600_000), None)).await;
    let (field, text) = refused(&w, wish(cleo, Some(400_001), None)).await;
    assert!(field == "share_ppm" && text.contains("more than 100 percent"), "a millionth too much, though it rounds to the price: {field} {text}");
    assert_eq!(refused(&w, wish(cleo, None, Some(5_161))).await.0, "amount_minor");
    assert!(refused(&w, wish(ben, None, Some(1))).await.1.contains("Change that one"));

    // One person pays the rest. Whoever is added later still gets their part first.
    w.done("POST", "/v1/billing/splits", add(cleo, Some(1_000_000), None)).await;
    let (field, text) = refused(&w, wish(dan, Some(1_000_000), None)).await;
    assert!(field == "share_ppm" && text.contains("Cleo Reed pays the rest"), "{field} {text}");
    w.done("POST", "/v1/billing/splits", add(dan, None, Some(1_000))).await;
    w.done("POST", "/v1/billing/splits", add(ada, None, Some(2_000))).await;
    let expected = who(&[("Ada0 Mossa", 2_000), ("Ben Reed", 7_740), ("Cleo Reed", 2_160), ("Dan Reed", 1_000)]);
    assert_eq!(sorted(pays(&shares(&w, m).await, 0)), expected);
    w.billed().await;
    w.sound().await;
    assert_eq!(billed(&w, month().0).await, expected);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn shares_never_come_to_more_than_the_whole_on_any_day(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let m = membership(&w, 0).await;
    let (ben, cleo, dan) = (person(&w, "Ben", w.club).await, person(&w, "Cleo", w.club).await, person(&w, "Dan", w.club).await);
    let add = |who: Uuid, ppm: i64, from: NaiveDate, to: Option<NaiveDate>| json!({ "membership_id": m, "person_id": who, "share_ppm": ppm, "starts_on": from, "ends_on": to });
    // Half until the end of next month, and 60 percent from the month after it.
    w.done("POST", "/v1/billing/splits", add(ben, 500_000, first(0), Some(first(2) - Days::new(1)))).await;
    w.done("POST", "/v1/billing/splits", add(cleo, 600_000, first(2), None)).await;

    // It fits on the day it begins, and is too much later on.
    let (field, text) = refused(&w, json!({ "add": add(dan, 400_001, first(1), None) })).await;
    assert!(field == "share_ppm" && text.contains(&first(2).to_string()), "{field} {text}");
    w.done("POST", "/v1/billing/splits", add(dan, 400_000, first(1), None)).await;

    // The database says the same to whoever does not ask first, for a new part and for a changed one.
    let whole = async |sql: &'static str| {
        let e = sqlx::query(sql).bind(m).execute(&w.pool).await.unwrap_err();
        assert_eq!(e.as_database_error().unwrap().constraint(), Some("shares_fit"), "{sql}: {e}");
    };
    whole("UPDATE billing.split SET share_ppm = 400001 WHERE membership_id = $1 AND share_ppm = 400000").await;
    whole("UPDATE billing.split SET ends_on = NULL WHERE membership_id = $1 AND share_ppm = 500000").await;
    whole("UPDATE billing.split SET share_ppm = 1000000 WHERE membership_id = $1 AND share_ppm IN (400000, 600000)").await;
    whole("INSERT INTO billing.split (id, membership_id, account_id, share_ppm, starts_on)
           SELECT gen_random_uuid(), membership_id, (SELECT account_id FROM memberships.membership WHERE id = $1), 1, starts_on FROM billing.split WHERE membership_id = $1 AND share_ppm = 600000").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_from_another_club_is_billed_where_the_membership_is(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good"]).await, club(app.clone(), "b", &["good"]).await);
    let (m, away, their_member) = (membership(&here, 0).await, person(&there, "Ben", there.club).await, membership(&there, 0).await);
    let add = |membership: Uuid| json!({ "membership_id": membership, "person_id": away, "amount_minor": 900, "starts_on": month().0 });

    // Whoever works at one club does not learn that the person exists, nor that the membership does.
    Browser::staff(&app, "ada@example.com", &[]).await;
    let desk = Browser::staff(&app, "grace@example.com", &[("Finance", Some(vec![here.club])), ("Front desk", Some(vec![here.club]))]).await;
    let r = desk.post("/v1/billing/splits/preview", json!({ "add": add(m) })).await;
    assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!("person_id")), "{}", r.body);
    assert_eq!(desk.post("/v1/billing/splits", add(m)).await.body, r.body);
    assert_eq!(desk.post("/v1/billing/splits/preview", json!({ "add": add(their_member) })).await.status, 404);
    assert_eq!(desk.get(&format!("/v1/memberships/{their_member}/shares")).await.status, 404);

    // Whoever works at both can, and the bill is one of this club.
    here.done("POST", "/v1/billing/splits", add(m)).await;
    here.billed().await;
    here.sound().await;
    assert_eq!(billed(&here, month().0).await, who(&[("Ada0 Mossa", 12_000), ("Ben Reed", 900)]));
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.account WHERE person_id = $1").bind(away).fetch_all(&here.pool).await.unwrap();
    assert_eq!(clubs, [here.club]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_change_is_kept_with_a_name(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"]).await;
    let (m, ben) = (membership(&w, 0).await, person(&w, "Ben", w.club).await);
    Browser::staff(&app, "ada@example.com", &[]).await;
    let desk = Browser::staff(&app, "grace@example.com", &[("Finance", None), ("Front desk", None)]).await;
    let ok = |r: common::Reply| assert!(r.status.is_success(), "{} {}", r.status, r.body);
    ok(desk
        .post("/v1/billing/splits", json!({ "membership_id": m, "person_id": ben, "amount_minor": 900, "starts_on": month().0, "note": "Their aunt" }))
        .await);
    let id = shares(&w, m).await["parts"][0]["id"].as_str().unwrap().to_string();
    let r = send(&w.desk, "POST", &format!("/v1/billing/splits/{id}"), json!({ "from": month().0, "share_ppm": 250_000 }), Some(1)).await;
    ok(r);
    ok(desk.post(&format!("/v1/billing/splits/{id}/end"), json!({ "ends_on": first(1) })).await);

    let after = shares(&w, m).await;
    let list = after["changes"].as_array().unwrap();
    let said: Vec<_> =
        list.iter().map(|c| (c["what"].as_str().unwrap(), c["payer"].as_str().unwrap(), c["amount_minor"].as_i64(), c["share_ppm"].as_i64())).collect();
    assert_eq!(said, [("ended", "Ben Reed", None, Some(250_000)), ("changed", "Ben Reed", None, Some(250_000)), ("added", "Ben Reed", Some(900), None)]);
    assert!(list.iter().all(|c| c["by"].as_str().is_some_and(|n| !n.is_empty())), "{after}");
    assert_eq!((list[2]["note"].as_str(), list[0]["ends_on"].clone()), (Some("Their aunt"), json!(first(1))));
    // What other programs are told holds no name.
    let told: Vec<String> = sqlx::query_scalar("SELECT data::text FROM platform.outbox_event WHERE type LIKE 'bill.split%'").fetch_all(&w.pool).await.unwrap();
    assert!(told.len() == 3 && !told.iter().any(|t| t.contains("Reed") || t.contains("aunt")), "{told:?}");

    // The parent pays the rest, and it is still the membership of the child.
    let child = person(&w, "Ivy", w.club).await;
    sqlx::query("UPDATE memberships.membership_person SET person_id = $1 WHERE membership_id = $2").bind(child).bind(m).execute(&w.pool).await.unwrap();
    let lines = desk.get("/v1/audit-log?what=company").await;
    let titles: Vec<_> = lines.body["entries"].as_array().unwrap().iter().filter_map(|e| e["title"].as_str()).filter(|t| t.contains("Ben Reed")).collect();
    let expected = [
        "Ben Reed stops paying part of the membership of Ivy Reed",
        "Changed what Ben Reed pays of the membership of Ivy Reed",
        "Agreed that Ben Reed pays part of the membership of Ivy Reed",
    ];
    assert_eq!(titles, expected, "{}", lines.body);
}
