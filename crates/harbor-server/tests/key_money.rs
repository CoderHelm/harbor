//! What a key may do with money, and what takes a person who just signed in.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{EVERYTHING, World, membership, month, send, world};
use chrono::Days;
use common::{Browser, Client, app, with_key, with_person};
use harbor::auth;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// A key with all there is.
async fn everything(w: &World) -> Client {
    with_key(&w.app, auth::PERMISSIONS).await
}

/// The number of an answer, and its words.
async fn ask(who: &Client, path: &str, body: Value) -> (u16, String) {
    let r = send(who, "POST", path, body, None).await;
    (r.status.as_u16(), r.body.to_string())
}

/// The same for a run, by the version it has now.
async fn act(w: &World, who: &Client, run: &str, action: &str) -> (u16, String) {
    let version = w.get(run).await["version"].as_i64();
    let r = send(who, "POST", run, json!({ "action": action }), version).await;
    (r.status.as_u16(), r.body.to_string())
}

fn for_a_person((status, text): (u16, String)) {
    assert!(status == 403 && text.contains("person"), "{status} {text}");
}

/// Everybody's last proof of who they are is too long ago.
async fn proved_long_ago(w: &World) {
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&w.pool).await.unwrap();
}

fn asks_again((status, text): (u16, String)) {
    assert!(status == 403 && text.contains("prove_again"), "{status} {text}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_approves_starts_and_resumes_a_run(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let key = everything(&w).await;
    let settings = format!("/v1/clubs/{}/billing", w.club);
    let version = w.get(&settings).await["settings"]["version"].as_i64();
    assert!(send(&w.desk, "PATCH", &settings, json!({ "approve_runs": true }), version).await.status.is_success());
    let run = format!("/v1/billing/runs/{}", w.looked(false).await);
    for action in ["approve", "start"] {
        for_a_person(act(&w, &key, &run, action).await);
    }
    let boss = with_person(&w.app, EVERYTHING).await;
    proved_long_ago(&w).await;
    asks_again(act(&w, &boss, &run, "approve").await);
    let boss = with_person(&w.app, EVERYTHING).await;
    assert_eq!(act(&w, &boss, &run, "approve").await.0, 200);
    asks_again(act(&w, &w.desk, &run, "start").await);
    assert_eq!(act(&w, &boss, &run, "start").await.0, 200);
    // A program may stop a run, and a person lets it go on.
    assert_eq!(act(&w, &key, &run, "pause").await.0, 200);
    for_a_person(act(&w, &key, &run, "resume").await);
    assert_eq!(w.provider_took().await, 0);
    assert_eq!(act(&w, &boss, &run, "resume").await.0, 200);
    harbor::billing::runs::bill(&crate::common::program(&w.app).await, run.rsplit('/').next().unwrap().parse().unwrap(), None).await.unwrap();
    w.sound().await;
    assert_eq!(w.provider_took().await, 12_900);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_decides_a_write_off_and_not_through_a_key_of_their_own(pool: PgPool) {
    let w = world(app(pool), &["stolen"]).await;
    w.billed().await;
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    let debt = id(&w.get("/v1/billing/debts").await["debts"][0]);

    // Grace makes a key, which asks for what Grace would then approve.
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Money and keys', '{billing.read,billing.write,billing.refund,settings.manage}')")
        .execute(&w.pool)
        .await
        .unwrap();
    let grace = Browser::staff(&w.app, "grace@example.com", &[("Money and keys", None)]).await;
    let made = grace.post("/v1/keys", json!({ "name": "Ledger robot", "permissions": ["billing.read", "billing.write"] })).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let robot = Client::new(&w.app).with("x-api-key", made.body["key"].as_str().unwrap());
    let asked = send(&robot, "POST", &format!("/v1/billing/debts/{debt}/write-off"), json!({ "reason": "Moved abroad" }), None).await;
    assert!(asked.status.is_success(), "{}", asked.body);
    let path = format!("/v1/billing/write-offs/{}", id(&asked.body["debt"]["write_off"]));
    let own = grace.post(&path, json!({ "approve": true })).await;
    assert!(own.status == 403 && own.body.to_string().contains("You asked for this one"), "{}", own.body);

    let key = everything(&w).await;
    for approve in [true, false] {
        for_a_person(ask(&key, &path, json!({ "approve": approve })).await);
    }
    assert_eq!(w.owes(0).await, 12_900);
    proved_long_ago(&w).await;
    asks_again(ask(&w.desk, &path, json!({ "approve": true })).await);
    assert_eq!(ask(&with_person(&w.app, EVERYTHING).await, &path, json!({ "approve": true })).await.0, 200);
    assert_eq!(w.owes(0).await, 0);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_changes_the_payment_provider(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let key = everything(&w).await;
    let path = format!("/v1/clubs/{}/billing", w.club);
    let provider = |on: bool| json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": on } });
    for on in [true, false] {
        for_a_person(ask(&key, &path, provider(on)).await);
    }
    // Nor what a key is held to: the refund limit, and that somebody else approves a run.
    let version = w.get(&path).await["settings"]["version"].as_i64();
    let r = send(&key, "PATCH", &path, json!({ "refund_limit_minor": 1_000_000 }), version).await;
    for_a_person((r.status.as_u16(), r.body.to_string()));
    // The other parts of the settings move no money, and stay open to a program.
    assert_eq!(ask(&key, &path, json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await.0, 200);
    proved_long_ago(&w).await;
    asks_again(ask(&w.desk, &path, provider(true)).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_changes_who_pays_a_bill(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let key = everything(&w).await;
    let ben = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person (id, first_name, last_name, home_club_id) VALUES ($1, 'Ben', 'Reed', $2)")
        .bind(ben)
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    let first = month().0;
    let part = json!({ "membership_id": membership(&w, 0).await, "person_id": ben, "amount_minor": 2_000, "starts_on": first });
    // Looking changes nothing, so a program may show it.
    assert_eq!(ask(&key, "/v1/billing/splits/preview", json!({ "add": part })).await.0, 200);
    for_a_person(ask(&key, "/v1/billing/splits", part.clone()).await);
    assert_eq!(ask(&w.desk, "/v1/billing/splits", part.clone()).await.0, 201);
    let id: Uuid = sqlx::query_scalar("SELECT id FROM billing.split").fetch_one(&w.pool).await.unwrap();
    let (change, end) = (format!("/v1/billing/splits/{id}"), format!("/v1/billing/splits/{id}/end"));
    let less = json!({ "from": first, "amount_minor": 1_000 });
    let r = send(&key, "POST", &change, less.clone(), Some(1)).await;
    for_a_person((r.status.as_u16(), r.body.to_string()));
    for_a_person(ask(&key, &end, json!({})).await);
    proved_long_ago(&w).await;
    let r = send(&w.desk, "POST", &change, less, Some(1)).await;
    asks_again((r.status.as_u16(), r.body.to_string()));
    for (path, body) in [("/v1/billing/splits", part), (end.as_str(), json!({}))] {
        asks_again(ask(&w.desk, path, body).await);
    }
    assert_eq!(w.number("SELECT sum(amount_minor)::bigint FROM billing.split WHERE $1::uuid IS NOT NULL").await, 2_000, "it stands as it was made");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_takes_payments_and_gives_back_only_with_a_permission_for_each(pool: PgPool) {
    let w = world(app(pool), &["good", "declined"]).await;
    w.billed().await;
    let account = w.accounts[0];
    let payment = w.last(0).await.0;
    let debt = w.get("/v1/billing/debts").await["debts"][0]["id"].as_str().unwrap().to_string();
    let bill: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(account).fetch_one(&w.pool).await.unwrap();
    let card = |how: &str| json!({ "account_id": account, "amount_minor": 1_000, "how": how });
    let why = json!({ "amount_minor": 500, "reason": "Closed for a day" });
    let takes = [
        ("/v1/payments".to_string(), json!({ "account_id": account, "amount_minor": 1_000, "how": "cash", "more_than_owed": true })),
        (format!("/v1/billing/debts/{debt}/charge"), json!({})),
        ("/v1/billing/gift-cards".into(), card("cash")),
        (format!("/v1/billing/accounts/{account}/gift-card"), json!({ "code": "nothing" })),
    ];
    let gives = [
        (format!("/v1/payments/{payment}/refunds"), why.clone()),
        (format!("/v1/billing/accounts/{account}/credit"), json!({ "amount_minor": 500, "reason": "Closed for a day", "something_else": true })),
        ("/v1/billing/gift-cards".into(), card("given")),
        (format!("/v1/invoices/{bill}/credit"), why),
    ];
    let (taker, giver) = (with_key(&w.app, &["billing.read", "billing.write"]).await, with_key(&w.app, &["billing.read", "billing.refund"]).await);
    let before = (w.provider_took().await, w.owes(0).await, w.credit(0).await);
    for (path, body) in &takes {
        assert_eq!(ask(&giver, path, body.clone()).await.0, 403, "{path}");
    }
    for (path, body) in &gives {
        assert_eq!(ask(&taker, path, body.clone()).await.0, 403, "{path}");
    }
    assert_eq!((w.provider_took().await, w.owes(0).await, w.credit(0).await), before, "nothing moved");
    for (who, all) in [(&taker, &takes), (&giver, &gives)] {
        for (path, body) in all {
            let (status, text) = ask(who, path, body.clone()).await;
            assert_ne!(status, 403, "{path}: {text}");
            assert!(status < 300 || path.ends_with("gift-card") || path.ends_with("charge"), "{path}: {status} {text}");
        }
    }
    w.sound().await;
}

/// A card payment without an answer, and a gift card that was sold before it.
async fn beside_a_card_payment(pool: PgPool) -> (World, [(String, Value); 2]) {
    let w = world(app(pool), &["lost"]).await;
    let account = w.accounts[0];
    let card = w.done("POST", "/v1/billing/gift-cards", json!({ "account_id": account, "amount_minor": 5_000, "how": "cash" })).await;
    w.billed().await;
    assert_eq!((w.last(0).await.1.as_str(), w.owes(0).await), ("unknown", 12_900));
    let ways = [
        (format!("/v1/billing/accounts/{account}/gift-card"), json!({ "code": card["code"], "even_if_open": true })),
        ("/v1/payments".to_string(), json!({ "account_id": account, "amount_minor": 7_900, "how": "cash", "even_if_open": true })),
    ];
    (w, ways)
}

/// A program never knows how a payment ended, whatever it says.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_takes_no_other_money_beside_a_payment_without_an_answer(pool: PgPool) {
    let (w, ways) = beside_a_card_payment(pool).await;
    let key = everything(&w).await;
    for (path, mut body) in ways {
        for yes in [true, false] {
            body["even_if_open"] = json!(yes);
            let no = send(&key, "POST", &path, body.clone(), None).await;
            assert_eq!((no.status.as_u16(), no.body["type"].as_str()), (409, Some("no_final_answer")), "{path}, yes: {yes}");
            assert!(no.body["detail"].as_str().unwrap().ends_with("Only a person who signed in can do this. A key cannot."), "{path}, yes: {yes}");
        }
    }
    assert_eq!((w.owes(0).await, w.last(0).await.1.as_str()), (12_900, "unknown"));
    assert_eq!(w.number("SELECT coalesce(sum(m.amount_minor), 0)::bigint FROM billing.gift_card_move m JOIN billing.gift_card g ON g.id = m.gift_card_id WHERE g.club_id = $1").await, 5_000);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_at_the_desk_can_say_that_other_money_is_taken_as_well(pool: PgPool) {
    let (w, ways) = beside_a_card_payment(pool).await;
    for ((path, body), left) in ways.into_iter().zip([7_900, 0]) {
        let mut unsaid = body.clone();
        unsaid["even_if_open"] = json!(false);
        let no = send(&w.desk, "POST", &path, unsaid, None).await;
        assert_eq!((no.status.as_u16(), no.body["type"].as_str()), (409, Some("no_final_answer")), "{path}");
        assert!(no.body["detail"].as_str().unwrap().ends_with("or say that this is taken as well."), "{path}");
        let taken = send(&w.desk, "POST", &path, body, None).await;
        assert!(taken.status.is_success(), "{path}: {}", taken.status);
        assert_eq!(w.owes(0).await, left, "{path}");
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn above_the_limit_a_person_gives_back(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    // The limit of a club is 100.00 until it says otherwise, and the bill was 129.00.
    let refunds = format!("/v1/payments/{}/refunds", w.last(0).await.0);
    let credit = format!("/v1/billing/accounts/{}/credit", w.accounts[0]);
    let key = everything(&w).await;
    let why = |amount: i64| json!({ "amount_minor": amount, "reason": "Closed for a week", "owes_less": true });
    for_a_person(ask(&key, &refunds, why(10_001)).await);
    for_a_person(ask(&key, &credit, json!({ "amount_minor": 10_001, "reason": "Sorry", "something_else": true })).await);
    assert_eq!(ask(&key, &refunds, why(6_000)).await.0, 201);
    for_a_person(ask(&key, &refunds, why(6_000)).await);
    assert_eq!(w.provider_took().await, 6_900);
    proved_long_ago(&w).await;
    asks_again(ask(&w.desk, &refunds, why(6_000)).await);
    assert_eq!(ask(&with_person(&w.app, EVERYTHING).await, &refunds, why(6_000)).await.0, 201);
    assert_eq!(w.provider_took().await, 900);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_key_does_is_kept_under_its_name_and_that_of_who_made_it(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Money and keys', '{billing.read,billing.write,billing.refund,settings.manage}'), ('Keys', '{settings.manage}')")
        .execute(&w.pool)
        .await
        .unwrap();
    let grace = Browser::staff(&w.app, "grace@example.com", &[("Money and keys", None)]).await;
    let wanted = json!({ "name": "Till", "permissions": ["billing.write", "billing.refund"] });
    // Whoever may not do it does not give it to a key.
    let other = Browser::staff(&w.app, "ben@example.com", &[("Keys", None)]).await;
    assert_eq!(other.post("/v1/keys", wanted.clone()).await.status, 403);
    let made = grace.post("/v1/keys", wanted).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let till = Client::new(&w.app).with("x-api-key", made.body["key"].as_str().unwrap());
    let cash = json!({ "account_id": w.accounts[0], "amount_minor": 1_000, "how": "cash", "more_than_owed": true });
    assert_eq!(ask(&till, "/v1/payments", cash).await.0, 201);
    let refund = json!({ "amount_minor": 500, "reason": "Closed for a day" });
    assert_eq!(ask(&till, &format!("/v1/payments/{}/refunds", w.last(0).await.0), refund).await.0, 201);
    let log = with_person(&w.app, &["audit.read"]).await.get("/v1/audit-log?limit=100").await.body;
    for action in ["payment.taken", "refund.asked", "payment.refunded"] {
        let entry = log["entries"].as_array().unwrap().iter().find(|e| e["action"] == action).unwrap_or_else(|| panic!("{action} is not in {log}"));
        let actor = &entry["actor"];
        assert_eq!((&actor["kind"], &actor["name"], &actor["made_by"]["name"]), (&json!("key"), &json!("Till"), &json!("grace")), "{action}: {actor}");
    }
    let sums: Vec<i64> =
        log["entries"].as_array().unwrap().iter().filter(|e| e["actor"]["name"] == "Till").filter_map(|e| e["after"]["amount_minor"].as_i64()).collect();
    assert!(sums.contains(&1_000) && sums.contains(&500), "{sums:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_harbor_does_by_itself_needs_nobody_to_sign_in(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let run = w.started().await;
    let bill = w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Lessons", "amount_minor": 2_000 }] })).await;
    let today = harbor::billing::settings::today("America/New_York");
    let parts = json!({ "parts": [{ "due_on": today, "amount_minor": 1_500 }, { "due_on": today + Days::new(30), "amount_minor": 500 }] });
    w.done("POST", &format!("/v1/invoices/{}/installments", bill["id"].as_str().unwrap()), parts).await;
    sqlx::query("DELETE FROM platform.staff_session").execute(&w.pool).await.unwrap();
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!(w.provider_took().await, 1_500, "the part that is due today");
    assert!(harbor::billing::runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    harbor::billing::daily(&crate::common::program(&w.app).await).await;
    assert_eq!(w.provider_took().await, 1_500, "a card is charged by itself once on a day");
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 1").execute(&w.pool).await.unwrap();
    for _ in 0..2 {
        harbor::billing::daily(&crate::common::program(&w.app).await).await;
    }
    assert_eq!(w.provider_took().await, 1_500 + 12_900, "the bill waited for the next day");
    w.books_are_sound().await;
}
