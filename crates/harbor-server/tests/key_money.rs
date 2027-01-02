//! What a key may do with money, and what takes a person who just signed in.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{EVERYTHING, World, membership, month, send, world};
use chrono::Days;
use common::club::Club;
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

fn in_a_month() -> Value {
    json!(chrono::Utc::now() + chrono::Duration::days(30))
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
    let made = grace.post("/v1/keys", json!({ "name": "Ledger robot", "permissions": ["billing.read", "billing.write"], "expires_at": in_a_month() })).await;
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

/// The whole refusal, so that nothing else can pass for it.
const NOT_A_KEY: &str = "Only a person who signed in can do this. A key cannot.";

/// Every act a member or a colleague has to stand behind, asked for by a key that holds every permission. Each names what is
/// there and says what the act needs, so only the rule is in its way.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_takes_nothing_from_anybody_and_changes_nothing_they_owe(pool: PgPool) {
    let w = world(app(pool), &["good", "declined"]).await;
    w.billed().await;
    let (first, account, member) = (month().0, w.accounts[0], membership(&w, 0).await);
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    let (payment, debt) = (w.last(0).await.0, id(&w.get("/v1/billing/debts").await["debts"][0]));
    let bill = w.done("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Lessons", "amount_minor": 2_000 }] })).await;
    let bill = id(&bill);
    let missed = billing_help::missed(&w, 0, first, Some(1_500)).await;
    let card: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment_method WHERE account_id = $1").bind(account).fetch_one(&w.pool).await.unwrap();
    let (person, plan): (Uuid, Uuid) =
        sqlx::query_as("SELECT a.person_id, m.plan_id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = $1")
            .bind(member)
            .fetch_one(&w.pool)
            .await
            .unwrap();
    let other: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[1]).fetch_one(&w.pool).await.unwrap();
    let nothing = Uuid::now_v7();
    let today = harbor::billing::settings::today("America/New_York");
    let (gift, why) = (|how: &str| json!({ "account_id": account, "amount_minor": 1_000, "how": how }), || json!({ "reason": "Closed for a day" }));
    let sell = json!({ "plan_id": plan, "club_id": w.club, "holder_id": person, "payer_id": person, "starts_on": today, "reason": "Walked in" });
    let rise = json!({ "plan_id": plan, "effective_on": today + Days::new(60), "how": "to", "amount": 14_900, "reason": "Costs" });
    let acts = [
        ("POST", "/v1/memberships".to_string(), sell),
        ("POST", format!("/v1/memberships/{member}/changes"), json!({ "kind": "cancel", "reason": "Moves away" })),
        ("POST", format!("/v1/memberships/{member}/changes"), json!({ "kind": "freeze", "freeze_kind": "ordinary", "reason": "Away" })),
        ("POST", format!("/v1/memberships/{member}/changes"), json!({ "kind": "price", "price_minor": 1, "price_reason": "staff_override", "reason": "x" })),
        ("POST", format!("/v1/memberships/{member}/changes"), json!({ "kind": "add_person", "person_id": other, "reason": "x" })),
        ("POST", format!("/v1/membership-changes/{nothing}/undo"), json!({})),
        ("POST", "/v1/price-increases".into(), rise),
        ("POST", format!("/v1/price-increases/{nothing}/members"), json!({ "membership_id": member, "left_out": true })),
        ("POST", format!("/v1/price-increases/{nothing}/commit"), json!({})),
        ("POST", format!("/v1/price-increases/{nothing}/drop"), json!({})),
        ("POST", "/v1/payments".into(), json!({ "account_id": account, "amount_minor": 1_000, "how": "stored", "more_than_owed": true })),
        ("POST", format!("/v1/billing/debts/{debt}/charge"), json!({})),
        ("POST", format!("/v1/terminals/{nothing}/payments"), json!({ "account_id": account, "amount_minor": 1_000 })),
        ("PATCH", format!("/v1/billing/accounts/{account}"), json!({ "collect": "invoice" })),
        ("POST", format!("/v1/billing/methods/{card}"), json!({ "action": "remove" })),
        ("POST", format!("/v1/billing/accounts/{account}/credit"), json!({ "amount_minor": 500, "reason": "Closed for a day", "something_else": true })),
        ("POST", "/v1/billing/gift-cards".into(), gift("given")),
        ("POST", format!("/v1/billing/accounts/{account}/gift-card"), json!({ "code": "nothing" })),
        ("POST", format!("/v1/payments/{payment}/refunds"), why()),
        ("POST", format!("/v1/invoices/{bill}/credit"), why()),
        ("POST", format!("/v1/invoices/{bill}/keep"), json!({})),
        ("PUT", format!("/v1/programs/{nothing}/price"), json!({ "money": "here", "amount_minor": 1_000 })),
        ("POST", format!("/v1/invoices/{bill}/installments"), json!({ "parts": [{ "due_on": today, "amount_minor": 2_000 }] })),
        ("POST", format!("/v1/bookings/{missed}/bill-fee"), json!({ "not_charged_elsewhere": true })),
        ("POST", format!("/v1/bookings/{missed}/waive-fee"), why()),
        ("POST", format!("/v1/bookings/{missed}/cancel"), json!({ "waive": "The train was late" })),
        ("POST", format!("/v1/clubs/{}/billing", w.club), json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })),
        ("POST", format!("/v1/people/{person}/merge"), json!({ "other_id": other, "other_version": 1, "reason": "Same card" })),
        ("POST", "/v1/companies".into(), json!({ "name": "Gull Boatyard" })),
        ("PATCH", format!("/v1/companies/{nothing}"), json!({ "name": "Gull Boatyard" })),
        ("POST", format!("/v1/companies/{nothing}/people"), json!({ "people": [{ "name": "Ben Reed" }] })),
        ("PATCH", format!("/v1/company-agreements/{nothing}"), json!({ "who_qualifies": "Payroll", "family_allowed": 0 })),
        ("POST", format!("/v1/company-people/{nothing}/leave"), json!({})),
        ("DELETE", format!("/v1/switch-exceptions/{nothing}"), json!({})),
        ("POST", format!("/v1/payments/{payment}/looked"), json!({})),
        ("POST", format!("/v1/billing/accounts/{account}/methods"), json!({ "kind": "bank", "agreed": "1" })),
    ];
    let kept = async || {
        let rows = "SELECT (SELECT count(*) FROM platform.request_key) || ' ' || (SELECT count(*) FROM platform.audit_log) || ' ' || (SELECT count(*) FROM platform.outbox_event)
                    || ' ' || (SELECT count(*) FROM billing.ledger_entry) || ' ' || (SELECT count(*) FROM billing.provider_ask)";
        let rows: String = sqlx::query_scalar(rows).fetch_one(&w.pool).await.unwrap();
        (rows, w.provider_took().await)
    };
    let (key, before) = (everything(&w).await, kept().await);
    let mut let_through = Vec::new();
    for (method, path, body) in acts {
        let r = send(&key, method, &path, body, Some(1)).await;
        if r.status != 403 || r.body["detail"] != NOT_A_KEY {
            let_through.push(format!("{method} {path}: {} {}", r.status, r.body));
        }
    }
    assert!(let_through.is_empty(), "{}", let_through.join("\n"));
    assert_eq!(kept().await, before, "nothing is written, and nobody outside is asked");
}

/// What was paid somewhere else is written down by a program, and a bill is sent. What a membership would cost is only looked at.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_writes_down_what_was_paid_elsewhere_and_looks_at_a_change(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (account, member) = (w.accounts[0], membership(&w, 0).await);
    by_invoice(&w, account).await;
    let till = with_key(&w.app, &["billing.read", "billing.write"]).await;
    let bill =
        send(&till, "POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Lessons", "amount_minor": 3_000 }] }), None).await;
    assert_eq!(bill.status, 201, "{}", bill.body);
    for (how, amount) in [("cash", 1_000), ("check", 900), ("wire", 1_100)] {
        assert_eq!(
            ask(&till, "/v1/payments", json!({ "account_id": account, "amount_minor": amount, "how": how, "invoice_id": bill.body["id"] })).await.0,
            201,
            "{how}"
        );
    }
    assert_eq!((w.owes(0).await, w.provider_took().await), (0, 0));
    assert_eq!(ask(&till, "/v1/billing/gift-cards", json!({ "account_id": account, "amount_minor": 1_000, "how": "cash" })).await.0, 201);

    let (person, plan): (Uuid, Uuid) =
        sqlx::query_as("SELECT a.person_id, m.plan_id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = $1")
            .bind(member)
            .fetch_one(&w.pool)
            .await
            .unwrap();
    let club = Club { app: w.app.clone(), pool: w.pool.clone(), desk: with_person(&w.app, &[]).await };
    club.price(&plan.to_string(), &[], 12_900, -1).await;
    let today = harbor::billing::settings::today("America/New_York");
    let sell = json!({ "plan_id": plan, "club_id": w.club, "holder_id": person, "payer_id": person, "starts_on": today, "reason": "Walked in" });
    let looks =
        [("/v1/memberships/preview".to_string(), sell), (format!("/v1/memberships/{member}/changes/preview"), json!({ "kind": "cancel", "reason": "x" }))];
    let (site, desk) = (with_key(&w.app, &["memberships.read"]).await, with_person(&w.app, &["memberships.read"]).await);
    for (path, body) in looks {
        assert_eq!(ask(&till, &path, body.clone()).await.0, 403, "{path}");
        for who in [&site, &desk] {
            let (status, text) = ask(who, &path, body.clone()).await;
            assert_eq!(status, 200, "{path}: {text}");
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
            // A gift card is for a person whatever is open.
            let status = if path == "/v1/payments" { 409 } else { 403 };
            assert_eq!((no.status.as_u16(), no.body["type"] == "no_final_answer"), (status, status == 409), "{path}, yes: {yes}");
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

/// An account that gets its bills and pays them by itself. Only a person says so.
async fn by_invoice(w: &World, account: Uuid) {
    let path = format!("/v1/billing/accounts/{account}");
    let version = w.get(&path).await["version"].as_i64();
    let r = send(&w.desk, "PATCH", &path, json!({ "collect": "invoice" }), version).await;
    assert!(r.status.is_success(), "{}", r.body);
}

/// Harbor charges what is open on an automatic account by itself, so a bill is as good as a charge there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_bills_only_an_account_that_harbor_does_not_charge(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (key, charged, invoiced) = (everything(&w).await, w.accounts[0], w.accounts[1]);
    by_invoice(&w, invoiced).await;
    let bill = |account: Uuid| json!({ "account_id": account, "lines": [{ "description": "Lessons", "amount_minor": 3_000 }] });
    let card = |account: Uuid, how: &str| json!({ "account_id": account, "amount_minor": 1_000, "how": how });
    let rows = async || {
        w.number("SELECT (SELECT count(*) FROM billing.invoice) + (SELECT count(*) FROM billing.gift_card) + (SELECT count(*) FROM platform.audit_log) + (SELECT count(*) FROM platform.request_key) WHERE $1::uuid IS NOT NULL").await
    };
    let before = rows().await;
    for (path, body) in [("/v1/invoices", bill(charged)), ("/v1/billing/gift-cards", card(charged, "bill"))] {
        let r = send(&key, "POST", path, body, None).await;
        assert_eq!(
            (r.status.as_u16(), r.body["detail"].as_str()),
            (403, Some("This account is charged automatically. A person has to make this bill.")),
            "{path}"
        );
    }
    assert_eq!(rows().await, before, "nothing is written");
    assert_eq!(ask(&key, "/v1/invoices", bill(invoiced)).await.0, 201);
    assert_eq!(ask(&key, "/v1/billing/gift-cards", card(invoiced, "bill")).await.0, 201);
    // Long after both are due, with every step of a debt taken.
    let months_later = async || {
        common::age_bills(&w.pool, w.club, 60).await;
        for _ in 0..2 {
            harbor::billing::daily(&crate::common::program(&w.app).await).await;
            sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 60").execute(&w.pool).await.unwrap();
        }
    };
    months_later().await;
    assert_eq!((w.number("SELECT count(*) FROM billing.debt_case WHERE state = 'open' AND $1::uuid IS NOT NULL").await, w.provider_took().await), (1, 0));
    // A person may bill the other one, and Harbor then takes the money.
    assert_eq!(ask(&w.desk, "/v1/invoices", bill(charged)).await.0, 201);
    months_later().await;
    assert_eq!(w.provider_took().await, 3_000);
    w.sound().await;
}

/// The credit of an account pays for a gift card first, and the code goes to whoever makes the card.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_makes_no_gift_card_out_of_the_credit_of_a_member(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let key = everything(&w).await;
    by_invoice(&w, w.accounts[1]).await;
    let credit = json!({ "amount_minor": 5_000, "reason": "Closed for a week", "something_else": true });
    w.done("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[0]), credit.clone()).await;
    w.done("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[1]), credit).await;
    // Paid ahead in cash, without a bill.
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[2], "amount_minor": 5_000, "how": "cash", "more_than_owed": true })).await;
    for (n, how) in [(0, "cash"), (1, "bill"), (1, "wire"), (2, "check")] {
        let (status, text) = ask(&key, "/v1/billing/gift-cards", json!({ "account_id": w.accounts[n], "amount_minor": 1_000, "how": how })).await;
        assert!(status == 403 && text.contains("This account has credit"), "{n} {how}: {status} {text}");
    }
    assert_eq!(w.number("SELECT count(*) FROM billing.gift_card WHERE $1::uuid IS NOT NULL").await, 0);
    w.sound().await;
}

/// After the promised day Harbor tries the card again, so a key can give more time and no less.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_brings_no_promised_day_forward(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    let key = everything(&w).await;
    let debt = w.get("/v1/billing/debts").await["debts"][0]["id"].as_str().unwrap().to_string();
    let path = format!("/v1/billing/debts/{debt}/promise");
    let today = harbor::billing::settings::today("America/New_York");
    let on = |days: u64| json!({ "on": today + Days::new(days) });
    assert_eq!(ask(&key, &path, on(20)).await.0, 200);
    for less in [on(19), on(0), json!({ "on": null }), json!({})] {
        let (status, text) = ask(&key, &path, less).await;
        assert!(status == 403 && text.contains("A person has to make this promise sooner"), "{status} {text}");
    }
    assert_eq!(ask(&key, &path, on(25)).await.0, 200);
    assert_eq!(ask(&w.desk, &path, on(3)).await.0, 200);
    by_invoice(&w, w.accounts[0]).await;
    assert_eq!(ask(&key, &path, on(1)).await.0, 200, "nothing is charged there");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_is_made_only_with_what_it_may_do_and_for_a_year(pool: PgPool) {
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let day = |days: i64| json!(chrono::Utc::now() + chrono::Duration::days(days));
    let make = async |may: &[&str], until: Value| {
        let r = ada.post("/v1/keys", json!({ "name": "Website", "permissions": may, "expires_at": until })).await;
        (r.status.as_u16(), r.body["field"].as_str().unwrap_or_default().to_string())
    };
    for never in ["memberships.sell", "memberships.write", "memberships.except", "billing.refund", "schedule.own", "schedule.away"] {
        assert_eq!(make(&["people.read", never], day(30)).await, (422, "permissions".into()), "{never}");
    }
    let ending: Vec<&str> = auth::PERMISSIONS.iter().copied().filter(|p| auth::needs_a_last_day(p) && !auth::NEVER_FOR_A_KEY.contains(p)).collect();
    for may in ending {
        assert_eq!(make(&["people.read", may], Value::Null).await, (422, "expires_at".into()), "{may} without a last day");
        assert_eq!(make(&[may], day(367)).await, (422, "expires_at".into()), "{may} for longer than a year");
        assert_eq!(make(&[may], day(365)).await.0, 201, "{may} for a year");
    }
    assert_eq!(make(&["people.read", "memberships.read", "audit.read"], Value::Null).await.0, 201);
    assert_eq!(make(&["people.read"], day(2_000)).await.0, 201);

    // The same from the command line, which gives a year by itself.
    assert!(auth::create_key(&app.pool, "Till", &["billing.refund".into()]).await.is_err());
    auth::create_key(&app.pool, "Till", &["billing.write".into()]).await.unwrap();
    auth::create_key(&app.pool, "Backup", &["export.read".into()]).await.unwrap();
    auth::create_key(&app.pool, "Screen", &["schedule.read".into()]).await.unwrap();
    let ends = "SELECT expires_at - now() BETWEEN interval '364 days' AND interval '366 days' FROM platform.api_key WHERE name = $1";
    let ends = async |name: &str| sqlx::query_scalar::<_, Option<bool>>(ends).bind(name).fetch_one(&app.pool).await.unwrap();
    assert_eq!((ends("Till").await, ends("Backup").await, ends("Screen").await), (Some(true), Some(true), None));

    // One from before keys had to end goes on working, and is listed without a last day.
    let old = with_key(&app, &["export.read"]).await;
    sqlx::query("UPDATE platform.api_key SET expires_at = NULL, name = 'Old copy' WHERE name = 'test'").execute(&app.pool).await.unwrap();
    assert_eq!(old.send("POST", "/v1/exports", None).await.status, 202);
    let keys = ada.get("/v1/keys").await.body;
    assert_eq!(keys.as_array().unwrap().iter().find(|k| k["name"] == "Old copy").unwrap()["expires_at"], Value::Null);
}

/// Staff who take payments give back within the limit of the club. Above it takes the permission for more.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn above_the_limit_it_takes_the_permission_for_more(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    // The limit of a club is 100.00 until it says otherwise, and the bill was 129.00.
    let refunds = format!("/v1/payments/{}/refunds", w.last(0).await.0);
    let credit = format!("/v1/billing/accounts/{}/credit", w.accounts[0]);
    let desk = with_person(&w.app, &["billing.read", "billing.write"]).await;
    let why = |amount: i64| json!({ "amount_minor": amount, "reason": "Closed for a week", "owes_less": true });
    assert_eq!(ask(&desk, &refunds, why(10_001)).await.0, 403);
    assert_eq!(ask(&desk, &credit, json!({ "amount_minor": 10_001, "reason": "Sorry", "something_else": true })).await.0, 403);
    assert_eq!(ask(&desk, &refunds, why(6_000)).await.0, 201);
    assert_eq!(ask(&desk, &refunds, why(6_000)).await.0, 403, "not in two steps either");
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
    by_invoice(&w, w.accounts[0]).await;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Money and keys', '{billing.read,billing.write,billing.refund,settings.manage}'), ('Keys', '{settings.manage}')")
        .execute(&w.pool)
        .await
        .unwrap();
    let grace = Browser::staff(&w.app, "grace@example.com", &[("Money and keys", None)]).await;
    let wanted = json!({ "name": "Till", "permissions": ["billing.write", "settings.manage"], "expires_at": in_a_month() });
    // Whoever may not do it does not give it to a key.
    let other = Browser::staff(&w.app, "ben@example.com", &[("Keys", None)]).await;
    assert_eq!(other.post("/v1/keys", wanted.clone()).await.status, 403);
    let made = grace.post("/v1/keys", wanted).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let till = Client::new(&w.app).with("x-api-key", made.body["key"].as_str().unwrap());
    let cash = json!({ "account_id": w.accounts[0], "amount_minor": 1_000, "how": "cash", "more_than_owed": true });
    assert_eq!(ask(&till, "/v1/payments", cash).await.0, 201);
    let bill = json!({ "account_id": w.accounts[0], "lines": [{ "description": "Lessons", "amount_minor": 500 }] });
    assert_eq!(ask(&till, "/v1/invoices", bill).await.0, 201);
    let log = with_person(&w.app, &["audit.read"]).await.get("/v1/audit-log?limit=100").await.body;
    for action in ["payment.taken", "invoice.issued"] {
        let entry = log["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["action"] == action && e["actor"]["kind"] == "key")
            .unwrap_or_else(|| panic!("{action} is not in {log}"));
        let actor = &entry["actor"];
        assert_eq!((&actor["kind"], &actor["name"], &actor["made_by"]["name"]), (&json!("key"), &json!("Till"), &json!("grace")), "{action}: {actor}");
    }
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
