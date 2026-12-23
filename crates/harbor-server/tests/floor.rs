//! The line at the desk, what people take along, and a card on file that is charged there.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{send, world};
use common::desk::{Place, member, person, place};
use common::{Client, app, with_key, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

async fn floor(p: &Place, who: &Client) -> Value {
    who.get(&format!("/v1/desk/floor?club_id={}", p.club)).await.body
}

fn names(floor: &Value) -> Vec<&str> {
    floor["waiting"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap()).collect()
}

async fn asks(who: &Client, path: &str, body: Value) -> common::Reply {
    send(who, "POST", path, body, None).await
}

/// Three people without a membership come to the desk, one after the other.
async fn line(p: &Place) -> [Uuid; 3] {
    let mut all = Vec::new();
    for (n, first) in ["Una", "Dov", "Kai"].into_iter().enumerate() {
        let id = person(&p.app.pool, p.club, first, "1990-05-06").await;
        p.made(&format!("/v1/people/{id}/cards"), json!({ "value": format!("LN{n}1") })).await;
        assert_eq!(p.scan(&format!("LN{n}1")).await["entry"]["let_in"], false);
        all.push(id);
    }
    all.try_into().unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_refused_waits_until_they_are_let_in_or_turned_away(pool: PgPool) {
    let p = place(pool).await;
    let [una, dov, kai] = line(&p).await;
    let now = floor(&p, &p.staff).await;
    assert_eq!((names(&now), &now["in_today"]), (vec!["Una Moss", "Dov Moss", "Kai Moss"], &json!(0)));
    let since = now["waiting"][0]["since"].clone();
    // A second scan keeps the place in the line.
    p.scan("LN01").await;
    let now = floor(&p, &p.staff).await;
    assert_eq!((names(&now)[0], &now["waiting"][0]["since"]), ("Una Moss", &since));

    p.made("/v1/desk/entries", json!({ "club_id": p.club, "person_id": una, "let_in": false, "note": "Left" })).await;
    member(&p.app.pool, dov, &[dov], p.club, p.plan, "active").await;
    let made = p.scan("LN11").await;
    assert_eq!(made["entry"]["let_in"], true);
    let now = floor(&p, &p.staff).await;
    assert_eq!(names(&now), ["Kai Moss"]);
    assert_eq!((&now["came_in"][0]["person_id"], &now["came_in"][0]["fresh"], &now["in_today"]), (&json!(dov), &json!(true), &json!(1)));
    // Taken back, they stand where they stood before.
    let entry = made["entry"]["id"].as_str().unwrap();
    assert_eq!(p.post(&format!("/v1/desk/entries/{entry}/undo"), json!({})).await.status, 200);
    let now = floor(&p, &p.staff).await;
    assert_eq!((names(&now), &now["in_today"]), (vec!["Dov Moss", "Kai Moss"], &json!(0)));
    // Another club has a line of its own, and nobody waits there for ever.
    assert_eq!(p.staff.get(&format!("/v1/desk/floor?club_id={}", p.other_club)).await.body["waiting"], json!([]));
    sqlx::query("UPDATE access.entry SET happened_at = happened_at - interval '3 hours' WHERE person_id = $1").bind(kai).execute(&p.app.pool).await.unwrap();
    assert_eq!(names(&floor(&p, &p.staff).await), ["Dov Moss"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_desks_never_take_the_same_person(pool: PgPool) {
    let p = place(pool).await;
    let [una, dov, kai] = line(&p).await;
    let desks = [with_person(&p.app, &["desk.use"]).await, with_person(&p.app, &["desk.use"]).await];
    let next = |who: usize, more: Value| {
        let mut body = json!({ "club_id": p.club });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        asks(&desks[who], "/v1/desk/waiting/take", body)
    };
    // Both press at once, and each has somebody else.
    let (a, b) = tokio::join!(next(0, json!({})), next(1, json!({})));
    let has = |r: &common::Reply| r.body["person"]["person_id"].clone();
    let mut both = [has(&a), has(&b)];
    both.sort_by_key(|v| v != &json!(una));
    assert_eq!(both, [json!(una), json!(dov)]);
    let (first, second) = if has(&a) == json!(una) { (0, 1) } else { (1, 0) };

    // One that another desk has is refused by name, and taken only when that is meant.
    let no = next(second, json!({ "person_id": una })).await;
    assert_eq!(no.status, 409, "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().starts_with("Una Moss is with "), "{}", no.body);
    let seen = floor(&p, &desks[second]).await;
    assert_eq!((&seen["waiting"][0]["mine"], &seen["waiting"][1]["mine"]), (&json!(false), &json!(true)));
    assert!(seen["waiting"][0]["taken_by"].is_string());

    // Done with one, the next is the one after them, and the first is free again.
    assert_eq!(has(&next(first, json!({ "leaving": una })).await), json!(kai));
    assert_eq!(floor(&p, &desks[first]).await["waiting"][0]["taken_by"], Value::Null);
    assert_eq!(has(&next(second, json!({ "leaving": dov })).await), json!(una));
    assert_eq!(has(&next(first, json!({ "person_id": una, "over": true })).await), json!(una));

    // A desk that says nothing any more has nobody.
    assert_eq!(asks(&desks[first], "/v1/desk/waiting/leave", json!({ "club_id": p.club, "person_id": una })).await.status, 204);
    sqlx::query("UPDATE access.entry_taken SET until = now() - interval '1 second'").execute(&p.app.pool).await.unwrap();
    let free = floor(&p, &p.staff).await;
    assert!(free["waiting"].as_array().unwrap().iter().all(|w| w["taken_by"].is_null()), "{free}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_lent_comes_back_once(pool: PgPool) {
    let p = place(pool).await;
    let lend = |item: &str| p.post("/v1/desk/loans", json!({ "club_id": p.club, "person_id": p.ada, "item": item }));
    assert_eq!(lend("  ").await.status, 422);
    let lock = lend(" Lock 14 ").await;
    assert_eq!((lock.status.as_u16(), &lock.body["item"]), (201, &json!("Lock 14")));
    let has = async || p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await.body["loans"].as_array().unwrap().len();
    assert_eq!(has().await, 1);
    // It is with this club, and no other club hears of it.
    let far = p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.other_club)).await;
    assert_eq!(far.body["loans"], json!([]));
    let back = format!("/v1/desk/loans/{}/return", lock.body["id"].as_str().unwrap());
    let (a, b) = tokio::join!(p.post(&back, json!({})), p.post(&back, json!({})));
    let mut codes = [a.status.as_u16(), b.status.as_u16()];
    codes.sort_unstable();
    assert_eq!((codes, has().await), ([204, 409], 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_on_file_is_charged_at_the_desk_once_and_by_a_person(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let owner: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    let bill = json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 4_500 }] });
    w.done("POST", "/v1/invoices", bill).await;
    let desk = with_person(&w.app, &["desk.use"]).await;
    let payer = async || desk.get(&format!("/v1/desk/people/{owner}?club_id={}", w.club)).await.body["payers"][0].clone();
    let stands = payer().await;
    assert_eq!((&stands["owes_minor"], &stands["method"]), (&json!(4_500), &json!("Visa ending 4242")));
    let ask =
        |amount: i64, owed: i64| json!({ "club_id": w.club, "person_id": owner, "method_id": stands["method_id"], "amount_minor": amount, "owed_minor": owed });

    let key = with_key(&w.app, &["desk.use", "billing.write"]).await;
    assert_eq!(asks(&key, "/v1/desk/charges", ask(4_500, 4_500)).await.status, 403);
    // Never more than they owe, and not when somebody else was faster.
    assert!(asks(&desk, "/v1/desk/charges", ask(4_600, 4_500)).await.status.is_client_error());
    assert_eq!(asks(&desk, "/v1/desk/charges", ask(4_500, 9_000)).await.status, 409);
    assert_eq!(w.provider_took().await, 0);

    // Two presses at two desks are one payment.
    let (a, b) = tokio::join!(asks(&desk, "/v1/desk/charges", ask(4_500, 4_500)), asks(&desk, "/v1/desk/charges", ask(4_500, 4_500)));
    let mut codes = [a.status.as_u16(), b.status.as_u16()];
    codes.sort_unstable();
    assert_eq!((codes, w.provider_took().await, w.owes(0).await), ([201, 409], 4_500, 0), "{} {}", a.body, b.body);
    assert_eq!(payer().await["owes_minor"], 0);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_that_was_declined_says_so_at_the_desk(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    let owner: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 4_500 }] })).await;
    let desk = with_person(&w.app, &["desk.use"]).await;
    let payer = async || desk.get(&format!("/v1/desk/people/{owner}?club_id={}", w.club)).await.body["payers"][0].clone();
    let stands = payer().await;
    assert_eq!(stands["declined_on"], Value::Null);
    let ask = json!({ "club_id": w.club, "person_id": owner, "method_id": stands["method_id"], "amount_minor": 4_500, "owed_minor": 4_500 });
    let no = asks(&desk, "/v1/desk/charges", ask).await;
    assert_eq!((no.status.as_u16(), &no.body["state"]), (201, &json!("declined")), "{}", no.body);
    let after = payer().await;
    assert!(after["declined_on"].is_string() && after["declined_why"].is_string(), "{after}");
    assert_eq!((w.provider_took().await, w.owes(0).await), (0, 4_500));
    w.sound().await;
}
