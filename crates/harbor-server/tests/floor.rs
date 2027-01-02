//! The line at the desk, what people take along, and a card on file that is charged there.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, club, dispute, paid, send, world};
use common::desk::{Place, member, person, place};
use common::{Client, app, with_key, with_person};
use harbor::billing::provider::{About, Outcome};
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
    let [una, dov, _] = line(&p).await;
    let now = floor(&p, &p.staff).await;
    assert_eq!((names(&now), &now["in_today"]), (vec!["Una Moss", "Dov Moss", "Kai Moss"], &json!(0)));
    assert_eq!(now["waiting"][0]["born_in"], 1990);
    let since = now["waiting"][0]["since"].clone();
    // A second scan keeps the place in the line.
    p.scan("LN01").await;
    let now = floor(&p, &p.staff).await;
    assert_eq!((names(&now)[0], &now["waiting"][0]["since"]), ("Una Moss", &since));

    p.made("/v1/desk/entries", json!({ "club_id": p.club, "person_id": una, "let_in": false, "note": "Left" })).await;
    assert_eq!(floor(&p, &p.staff).await["waiting"][0]["reason"], "no_membership");
    member(&p.app.pool, dov, &[dov], p.club, p.plan, "active").await;
    // What was in the way is gone. They still wait until somebody checks them in.
    let now = floor(&p, &p.staff).await;
    assert_eq!((names(&now)[0], &now["waiting"][0]["reason"]), ("Dov Moss", &json!("ok")));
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
    refused(&p, "Lev", "5 hours").await;
    assert_eq!(names(&floor(&p, &p.staff).await), ["Dov Moss", "Kai Moss"]);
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
    assert!(no.body["detail"].as_str().unwrap().starts_with("Una Moss is already being helped by "), "{}", no.body);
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
async fn one_person_with_two_windows_is_two_desks(pool: PgPool) {
    let p = place(pool).await;
    let [una, dov, _] = line(&p).await;
    let (left, right) = (Uuid::now_v7(), Uuid::now_v7());
    let ask = async |what: &str, desk: Uuid, person: Uuid| {
        let path = format!("/v1/desk/waiting/{what}");
        let body = json!({ "club_id": p.club, "person_id": person, "desk_id": desk });
        asks(&p.staff, &path, body).await.status.as_u16()
    };
    let mine = async |desk: Uuid| {
        let floor = p.staff.get(&format!("/v1/desk/floor?club_id={}&desk_id={desk}", p.club)).await.body;
        floor["waiting"].as_array().unwrap().iter().filter(|w| w["mine"] == true).map(|w| w["person_id"].clone()).collect::<Vec<_>>()
    };
    assert_eq!((ask("take", left, una).await, ask("take", right, dov).await), (200, 200));
    assert_eq!((mine(left).await, mine(right).await), (vec![json!(una)], vec![json!(dov)]));
    // Neither takes or leaves the person of the other.
    assert_eq!(ask("take", right, una).await, 409);
    assert_eq!(ask("leave", right, una).await, 204);
    assert_eq!(mine(left).await, [json!(una)]);
    assert_eq!(ask("leave", left, una).await, 204);
    assert_eq!((mine(left).await, mine(right).await), (vec![], vec![json!(dov)]));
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
    assert!(after["declined_on"].is_string(), "{after}");
    let plain = ["It did not go through.", "The bank did not accept it.", "There was not enough money."];
    assert!(plain.contains(&after["declined_why"].as_str().unwrap()), "{after}");
    // Whoever takes money at the desk reads the same, and nothing of the provider.
    assert_eq!(no.body["decline_text"], after["declined_why"]);
    assert_eq!((&no.body["provider"], &no.body["provider_ref"], &no.body["to_do"]), (&Value::Null, &Value::Null, &Value::Null), "{}", no.body);
    assert_eq!((w.provider_took().await, w.owes(0).await), (0, 4_500));
    w.sound().await;
}

/// A club that takes account credit, with a towel for 5.00, somebody at the desk, and credit for the payers.
async fn takes_credit(w: &World, credit: &[i64]) -> (Client, Value, Vec<Uuid>) {
    let manager = with_person(&w.app, &["desk.use", "access.manage"]).await;
    let ways = send(&manager, "PUT", "/v1/desk/pay-methods", json!({ "club_id": w.club, "methods": ["credit", "check"] }), None).await;
    assert_eq!(ways.status, 200, "{}", ways.body);
    let towel = json!({ "club_id": w.club, "name": "Towel", "barcodes": [], "price_minor": 500, "tax_rate": 0, "counted": false });
    let towel = asks(&manager, "/v1/stock", towel).await.body["id"].clone();
    let mut owners = vec![];
    for (account, amount) in w.accounts.iter().zip(credit) {
        let path = format!("/v1/billing/accounts/{account}/credit");
        w.done("POST", &path, json!({ "amount_minor": amount, "reason": "Broken shower" })).await;
        owners.push(sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(account).fetch_one(&w.pool).await.unwrap());
    }
    (with_person(&w.app, &["desk.use"]).await, towel, owners)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_pays_at_the_desk_and_is_never_spent_twice(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (desk, towel, owners) = takes_credit(&w, &[800, 500]).await;
    let to_spend = async |n: usize| {
        let card = desk.get(&format!("/v1/desk/people/{}?club_id={}", owners[n], w.club)).await.body;
        card["payers"][0]["credit_minor"].as_i64().unwrap()
    };
    let credit = |n: usize, amount: i64| json!({ "method": "credit", "amount_minor": amount, "payer_id": owners[n] });
    let check = |amount: i64| json!({ "method": "check", "amount_minor": amount, "reference": "1042" });
    let sale = |n: usize, quantity: i64, payments: Value| json!({ "club_id": w.club, "person_id": owners[n], "lines": [{ "item_id": towel, "quantity": quantity, "unit_minor": 500 }], "payments": payments });
    let sells = async |who: &Client, body: Value| asks(who, "/v1/desk/sales", body).await;
    assert_eq!(to_spend(0).await, 800);
    let key = with_key(&w.app, &["desk.use", "billing.write"]).await;
    assert_eq!(sells(&key, sale(0, 1, json!([credit(0, 500)]))).await.status, 403, "only a person spends somebody's credit");
    assert_eq!(sells(&desk, sale(0, 1, json!([credit(1, 500)]))).await.status, 422, "somebody who does not pay for them");

    // Two desks at once, and the credit is enough for one.
    let (a, b) = tokio::join!(sells(&desk, sale(0, 1, json!([credit(0, 500)]))), sells(&desk, sale(0, 1, json!([credit(0, 500)]))));
    let mut codes = [a.status.as_u16(), b.status.as_u16()];
    codes.sort_unstable();
    assert_eq!((codes, w.credit(0).await, to_spend(0).await), ([201, 409], 300, 300), "{} {}", a.body, b.body);
    let parts = sells(&desk, sale(0, 1, json!([credit(0, 200), credit(0, 300)]))).await;
    assert_eq!((parts.status.as_u16(), w.credit(0).await), (409, 300), "two parts count together: {}", parts.body);

    // As far as it goes, and the rest another way. It comes back as credit.
    let sold = sells(&desk, sale(0, 2, json!([credit(0, 300), check(700)]))).await;
    assert_eq!((sold.status.as_u16(), w.credit(0).await), (201, 0), "{}", sold.body);
    let returns = format!("/v1/desk/sales/{}/returns", sold.body["id"].as_str().unwrap());
    let back = |payments: Value| json!({ "reason": "Torn", "lines": [{ "line_id": sold.body["lines"][0]["id"], "quantity": 1, "to_shelf": false }], "payments": payments });
    assert_eq!(asks(&desk, &returns, back(json!([credit(0, 500)]))).await.status, 403, "more than was paid with it");
    let first = asks(&desk, &returns, back(json!([credit(0, 300), check(200)]))).await;
    assert_eq!((first.status.as_u16(), w.credit(0).await), (201, 300), "{}", first.body);
    let again = asks(&desk, &returns, back(json!([credit(0, 300), check(200)]))).await;
    assert_eq!((again.status.as_u16(), w.credit(0).await), (403, 300), "the credit went back already: {}", again.body);
    assert_eq!(asks(&desk, &returns, back(json!([check(500)]))).await.status, 201);
    assert_eq!(asks(&desk, &returns, back(json!([check(500)]))).await.status, 409);

    // Only what was paid with credit becomes credit, also for somebody who may refund another way.
    let other = sells(&desk, sale(0, 1, json!([check(500)]))).await;
    let refunds = with_person(&w.app, &["desk.use", "billing.refund"]).await;
    let whole =
        json!({ "reason": "Torn", "lines": [{ "line_id": other.body["lines"][0]["id"], "quantity": 1, "to_shelf": false }], "payments": [credit(0, 500)] });
    let no = asks(&refunds, &format!("/v1/desk/sales/{}/returns", other.body["id"].as_str().unwrap()), whole).await;
    assert_eq!((no.status.as_u16(), w.credit(0).await), (422, 300), "{}", no.body);

    let both = sells(&desk, sale(0, 1, json!([credit(0, 300), check(200)]))).await;
    let returns = format!("/v1/desk/sales/{}/returns", both.body["id"].as_str().unwrap());
    let back = |payments: Value| json!({ "reason": "Torn", "lines": [{ "line_id": both.body["lines"][0]["id"], "quantity": 1, "to_shelf": false }], "payments": payments });
    for more in [json!([credit(0, 500)]), json!([credit(0, 300), credit(0, 200)])] {
        let no = asks(&refunds, &returns, back(more)).await;
        assert_eq!((no.status.as_u16(), w.credit(0).await), (422, 0), "more than was paid with credit: {}", no.body);
    }
    assert_eq!(asks(&refunds, &returns, back(json!([credit(0, 300), check(200)]))).await.status, 201);

    // What they owe meanwhile is paid first by credit that comes back.
    let sold = sells(&desk, sale(0, 1, json!([credit(0, 300), check(200)]))).await;
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 1_000 }] })).await;
    let whole = json!({ "reason": "Torn", "lines": [{ "line_id": sold.body["lines"][0]["id"], "quantity": 1, "to_shelf": false }], "payments": [credit(0, 300), check(200)] });
    let returned = asks(&desk, &format!("/v1/desk/sales/{}/returns", sold.body["id"].as_str().unwrap()), whole).await;
    assert_eq!((returned.status.as_u16(), w.credit(0).await, w.owes(0).await), (201, 0, 700), "{}", returned.body);
    w.sound().await;

    // While another system charges them, their credit is not spent here.
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    let no = sells(&desk, sale(1, 1, json!([credit(1, 500)]))).await;
    assert_eq!((no.status.as_u16(), to_spend(1).await, w.credit(1).await), (409, 0, 500), "{}", no.body);
}

/// A bill and a sale that both want the same credit. Whoever is first has it, and it is spent once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_and_the_desk_never_use_the_same_credit(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (desk, towel, owners) = takes_credit(&w, &[500, 500]).await;
    let waiting = async |n: i64| {
        for _ in 0..200 {
            let waits = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
            if sqlx::query_scalar::<_, i64>(waits).fetch_one(&w.pool).await.unwrap() >= n {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("nobody waited for the payer");
    };
    for (n, desk_first) in [(0, true), (1, false)] {
        let mut held = w.pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[n]).execute(&mut *held).await.unwrap();
        let sale = async {
            waiting(i64::from(!desk_first)).await;
            let pay = json!([{ "method": "credit", "amount_minor": 500, "payer_id": owners[n] }]);
            let lines = json!([{ "item_id": towel, "quantity": 1, "unit_minor": 500 }]);
            asks(&desk, "/v1/desk/sales", json!({ "club_id": w.club, "person_id": owners[n], "lines": lines, "payments": pay })).await
        };
        let bill = async {
            waiting(i64::from(desk_first)).await;
            w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[n], "lines": [{ "description": "Locker", "amount_minor": 500 }] })).await
        };
        let go = async {
            waiting(2).await;
            held.commit().await.unwrap();
        };
        let (sale, _, ()) = tokio::join!(sale, bill, go);
        let (status, owes) = if desk_first { (201, 500) } else { (409, 0) };
        assert_eq!((sale.status.as_u16(), w.credit(n).await, w.owes(n).await), (status, 0, owes), "{}", sale.body);
    }
    w.sound().await;
}

/// The keys of a club were changed, so the news that a declined payment was paid arrives where nobody can act on it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_desk_takes_nothing_for_a_debt_while_news_about_its_payment_waits(pool: PgPool) {
    let w = world(app(pool), &["declined", "declined", "pending"]).await;
    let other = club(w.app.clone(), "b", &["good"]).await;
    let manager = with_person(&w.app, &["desk.use", "access.manage"]).await;
    let ways = send(&manager, "PUT", "/v1/desk/pay-methods", json!({ "club_id": w.club, "methods": ["check"] }), None).await;
    assert_eq!(ways.status, 200, "{}", ways.body);
    let towel = json!({ "club_id": w.club, "name": "Towel", "barcodes": [], "price_minor": 500, "tax_rate": 0, "counted": false });
    let towel = asks(&manager, "/v1/stock", towel).await.body["id"].clone();
    let desk = with_person(&w.app, &["desk.use"]).await;
    let mut owners = vec![];
    for n in 0..3 {
        let owner: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap();
        w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[n], "lines": [{ "description": "Locker", "amount_minor": 4_500 }] })).await;
        w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[n], "amount_minor": 4_500, "how": "stored" })).await;
        owners.push(owner);
    }
    let card = async |n: usize| desk.get(&format!("/v1/desk/people/{}?club_id={}", owners[n], w.club)).await.body;
    let before = card(0).await;
    assert_eq!(before["payers"][0]["hold"], Value::Null, "a payment that was only declined holds nothing up");
    for n in 0..2 {
        assert_eq!(other.notice(paid(w.last(n).await.0, 4_500), &format!("news {n}")).await, 200);
    }
    // The news of the third comes while the payment is on its way, and the bank turns it down after that.
    let late = w.last(2).await.0;
    assert_eq!(other.notice(dispute(late, 4_500, "open"), "news 2").await, 200);
    let provider_ref = format!("demo_{}", late.simple());
    let outcome = Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: "R01".into(), text: "Not enough money".into() };
    assert_eq!(w.notice(About::Charge { reference: Some(late), provider_ref, outcome }, "no").await, 200);
    assert_eq!((w.last(2).await.1.as_str(), w.owes(2).await), ("declined", 4_500));

    let held = card(0).await;
    let why = held["payers"][0]["hold"].as_str().unwrap().to_string();
    assert!(why.contains("Until then, do not take any payment for what they owe."), "{why}");
    assert_eq!(held["decision"], before["decision"], "whether they may come in is another question");
    let check = |amount: i64| json!([{ "method": "check", "amount_minor": amount, "reference": "1042" }]);
    let pays = |n: usize| json!({ "club_id": w.club, "person_id": owners[n], "payments": check(4_500), "owed_minor": 4_500 });
    let charge = json!({ "club_id": w.club, "person_id": owners[0], "method_id": held["payers"][0]["method_id"], "amount_minor": 4_500, "owed_minor": 4_500 });
    for (path, body) in [("/v1/desk/payments", pays(0)), ("/v1/desk/charges", charge), ("/v1/desk/payments", pays(2))] {
        let no = asks(&desk, path, body).await;
        assert_eq!((no.status.as_u16(), no.body["detail"].as_str().unwrap()), (409, why.as_str()), "{path}");
    }
    assert_eq!((w.provider_took().await, w.owes(0).await), (0, 4_500));

    // What is paid on the spot was never owed.
    let sale = json!({ "club_id": w.club, "person_id": owners[0], "lines": [{ "item_id": towel, "quantity": 1, "unit_minor": 500 }], "payments": check(500) });
    let sold = asks(&desk, "/v1/desk/sales", sale).await;
    assert_eq!(sold.status, 201, "{}", sold.body);
    // Billing can still take it, for whoever has looked at the provider first.
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[1], "amount_minor": 4_500, "how": "cash" })).await;

    // Somebody has looked and decided, so the desk goes on. Clearing the mark on the payment decides nothing.
    for n in [0, 2] {
        let payment = w.last(n).await.0;
        w.done("POST", &format!("/v1/payments/{payment}/looked"), json!({})).await;
        assert_eq!(card(n).await["payers"][0]["hold"], json!(why));
        w.done("POST", &format!("/v1/billing/failures/{payment}"), json!({ "action": "allow", "reason": "Looked at it at the provider" })).await;
        assert_eq!(card(n).await["payers"][0]["hold"], Value::Null);
        let taken = asks(&desk, "/v1/desk/payments", pays(n)).await;
        assert_eq!(taken.status, 201, "{}", taken.body);
    }
    assert_eq!((w.owes(0).await, w.owes(1).await, w.owes(2).await), (0, 0, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_comes_twice_is_in_the_list_once(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let come = || p.made("/v1/desk/entries", json!({ "club_id": p.club, "person_id": p.ada, "let_in": true }));
    let first = come().await;
    let last = come().await;
    assert_ne!(first["id"], last["id"]);
    let now = floor(&p, &p.staff).await;
    let came = now["came_in"].as_array().unwrap();
    assert_eq!((came.len(), &came[0]["times"], &came[0]["entry_id"], &now["in_today"]), (1, &json!(2), &last["id"], &json!(1)));

    // They are here without a photo, and nobody is asked who does not want one.
    sqlx::query("DELETE FROM people.person_photo").execute(&p.app.pool).await.unwrap();
    assert_eq!(floor(&p, &p.staff).await["came_in"][0]["photo_needed"], json!(true));
    let choice = p.staff.send("PUT", &format!("/v1/people/{}/photo/choice", p.ada), Some(json!({ "declined": true }))).await;
    assert_eq!(choice.status, 200, "{}", choice.body);
    assert_eq!(floor(&p, &p.staff).await["came_in"][0]["photo_needed"], json!(false));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_search_counts_and_puts_who_is_here_first(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    for n in 0..11 {
        person(db, p.club, &format!("Hana{n:02}"), "1990-05-06").await;
    }
    let away = person(db, p.other_club, "Hal", "1991-02-03").await;
    let find = async |who: &Client, text: &str| who.get(&format!("/v1/desk/find?club_id={}&text={text}", p.club)).await.body;
    let found = find(&p.staff, "ha").await;
    assert_eq!((found["people"].as_array().unwrap().len(), &found["total"], &found["more"]), (10, &json!(12), &json!(false)));
    assert_eq!(found["people"][0]["name"], "Hana00 Moss");
    // Two letters count where a name begins, three anywhere in it.
    assert_eq!(find(&p.staff, "an").await["total"], 0);
    assert_eq!(find(&p.staff, "ana").await["total"], 11);

    // Whoever came in today stands before everybody else, also from another club.
    member(db, away, &[away], p.other_club, p.plan, "active").await;
    p.signed_in().await.made("/v1/desk/entries", json!({ "club_id": p.club, "person_id": away, "let_in": true, "note": "Trial" })).await;
    let first = find(&p.staff, "ha").await["people"][0].clone();
    assert_eq!(
        (&first["name"], &first["here_today"], &first["matched"], &first["birth_date"]),
        (&json!("Hal Moss"), &json!(true), &json!("name"), &json!("1991-02-03"))
    );

    // A birth date is for whoever may look at people, and a desk without that right finds them all the same.
    let desk = with_person(&p.app, &["desk.use"]).await;
    assert_eq!(find(&desk, "hal").await["people"][0]["birth_date"], Value::Null);

    // A whole number or address is most likely the same person. A part of one is only a hint.
    phone(db, away, "+15555550142").await;
    for (text, matched, same) in [("5555550142", "phone", true), ("0142", "phone", false), ("ada@example.com", "email", true), ("example.com", "email", false)]
    {
        let first = find(&p.staff, text).await["people"][0].clone();
        assert_eq!((&first["matched"], &first["same"]), (&json!(matched), &json!(same)), "{text}");
    }
}

/// Somebody new who was refused that long ago. An entry can not be changed, so it is written as an old one.
async fn refused(p: &Place, name: &str, ago: &str) -> Uuid {
    let who = person(&p.app.pool, p.club, name, "1990-01-01").await;
    sqlx::query(
        "INSERT INTO access.entry (id, club_id, person_id, let_in, reason, words, how, actor, happened_at)
         VALUES ($1, $2, $3, false, 'no_membership', 'Has no membership.', 'no_card', '{}', now() - $4::interval)",
    )
    .bind(Uuid::now_v7())
    .bind(p.club)
    .bind(who)
    .bind(ago)
    .execute(&p.app.pool)
    .await
    .unwrap();
    who
}

async fn phone(db: &PgPool, person: Uuid, value: &str) {
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES ($1, $2, 'phone', $3, true)")
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(value)
        .execute(db)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_desk_sees_what_sells_most_first_at_its_own_price(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    for n in 0..9 {
        sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence, people_covered) VALUES ($1, $2, 'monthly', 1)")
            .bind(Uuid::now_v7())
            .bind(format!("Swim {n}"))
            .execute(db)
            .await
            .unwrap();
    }
    let held = member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    sqlx::query("UPDATE memberships.membership SET starts_on = current_date - 5 WHERE id = $1").bind(held).execute(db).await.unwrap();
    let list = async |text: &str| p.staff.get(&format!("/v1/desk/plans?club_id={}{text}", p.club)).await.body;
    let all = list("").await;
    assert_eq!((all["plans"].as_array().unwrap().len(), &all["total"]), (8, &json!(10)));
    assert_eq!((&all["plans"][0]["name"], &all["plans"][0]["sold_lately"], &all["plans"][0]["currency"]), (&json!("Family"), &json!(1), &json!("USD")));
    let swim = list("&text=swim%208").await;
    assert_eq!((&swim["total"], &swim["plans"][0]["name"], &swim["plans"][0]["price_minor"]), (&json!(1), &json!("Swim 8"), &Value::Null));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_desk_hears_what_does_not_work(pool: PgPool) {
    let p = place(pool).await;
    let now = floor(&p, &p.staff).await;
    assert_eq!((&now["machines"], &now["not_working"]), (&json!(0), &json!([])));

    let mut keys = vec![];
    for (club, point, name) in [(p.club, p.desk, "Left"), (p.club, p.desk, "Pool"), (p.club, p.desk, "Tablet"), (p.club, p.desk, "Old")] {
        let made = p.made("/v1/access/machines", json!({ "point_id": point, "club_id": club, "name": name, "kind": "desk" })).await;
        if name != "Tablet" {
            let paired = Client::new(&p.app).with("x-harbor-pair", made["code"].as_str().unwrap()).send("POST", "/v1/machine/pair", None).await;
            keys.push((made["machine_id"].as_str().unwrap().to_string(), paired.body["key"].as_str().unwrap().to_string()));
        }
    }
    let off = format!("/v1/access/machines/{}/switch-off", keys[2].0);
    assert!(asks(&p.staff, &off, json!({ "reason": "Lost" })).await.status.is_success());
    let now = floor(&p, &p.staff).await;
    assert_eq!((&now["machines"], &now["not_working"]), (&json!(2), &json!([])), "one waits to be paired, and one is switched off");

    let report = async |n: usize, works: bool| {
        let devices = json!([{ "name": "Turnstile", "kind": "door", "working": works, "detail": null }, { "name": "Scanner", "kind": "scanner", "working": true, "detail": null }]);
        let said = json!({ "program_version": "0.1.0", "platform": "linux", "devices": devices });
        assert_eq!(Client::new(&p.app).with("x-harbor-machine", &keys[n].1).send("POST", "/v1/machine/report", Some(said)).await.status, 204);
    };
    let wrong = async || {
        let now = floor(&p, &p.staff).await;
        now["not_working"].as_array().unwrap().iter().map(|w| format!("{} {}", w["name"].as_str().unwrap(), w["why"].as_str().unwrap())).collect::<Vec<_>>()
    };
    report(0, false).await;
    assert_eq!(wrong().await, ["Turnstile broken"]);
    let quiet = |minutes: i32| sqlx::query("UPDATE access.machine SET last_seen_at = now() - make_interval(mins => $1) WHERE name = 'Pool'").bind(minutes);
    quiet(4).execute(&p.app.pool).await.unwrap();
    assert_eq!(wrong().await, ["Turnstile broken"]);
    quiet(6).execute(&p.app.pool).await.unwrap();
    assert_eq!(wrong().await, ["Pool quiet", "Turnstile broken"]);
    assert!(!floor(&p, &p.staff).await.to_string().contains(&keys[1].1));

    // Another club hears nothing of it, and it is over as soon as they are heard again.
    let other = p.staff.get(&format!("/v1/desk/floor?club_id={}", p.other_club)).await.body;
    assert_eq!((&other["machines"], &other["not_working"]), (&json!(0), &json!([])));
    report(0, true).await;
    report(1, true).await;
    assert_eq!(wrong().await, Vec::<String>::new());
}
