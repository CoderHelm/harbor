//! Somebody who bills at one club works there, and learns nothing about the money of another.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{club, membership, missed, month, world};
use common::{Browser, app};
use harbor::billing::provider::{About, Payout, PayoutLine};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const NOBODY: &str = "0190a000-0000-7000-8000-000000000000";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_money_of_another_club_is_not_there(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "declined"]).await, club(app.clone(), "b", &["good", "declined"]).await);
    Browser::staff(&app, "ada@example.com", &[]).await;
    let only = Some(vec![here.club]);
    let desk = Browser::staff(&app, "grace@example.com", &[("Finance", only.clone()), ("Front desk", only)]).await;
    let company: Uuid = sqlx::query_scalar("INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), 'Quayside Books') RETURNING id")
        .fetch_one(&app.pool)
        .await
        .unwrap();

    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    let (run, own_run) = (there.billed().await, here.billed().await);
    let (account, member) = (there.accounts[0], membership(&there, 0).await);
    let (payment, own_payment) = (there.last(0).await, here.last(0).await);
    let find = async |w: &billing_help::World, sql: &'static str| sqlx::query_scalar::<_, Uuid>(sql).bind(w.club).fetch_one(&app.pool).await.unwrap();
    let invoice = "SELECT id FROM billing.invoice WHERE club_id = $1 AND kind = 'invoice' ORDER BY number LIMIT 1";
    let (invoice, own_invoice) = (find(&there, invoice).await, find(&here, invoice).await);
    let debt = find(&there, "SELECT id FROM billing.debt_case WHERE club_id = $1").await;
    let method = find(&there, "SELECT m.id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 LIMIT 1").await;
    let asked = there.done("POST", &format!("/v1/billing/debts/{debt}/write-off"), json!({ "reason": "Moved abroad" })).await;
    let write_off = id(&asked["debt"]["write_off"]);
    let split = json!({ "membership_id": member, "company_id": company, "amount_minor": 1_000, "starts_on": month().1 + chrono::Days::new(1) });
    there.done("POST", "/v1/billing/splits", split.clone()).await;
    let shared = find(&there, "SELECT s.id FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id WHERE m.club_id = $1").await;
    let setup = id(&there.done("POST", &format!("/v1/billing/accounts/{account}/methods"), json!({ "kind": "card" })).await);
    there.done("POST", &format!("/v1/billing/accounts/{account}/credit"), json!({ "amount_minor": 100, "reason": "Sorry" })).await;
    let credit = find(&there, "SELECT source_id FROM billing.ledger_txn WHERE club_id = $1 AND kind = 'credit_given'").await;
    let wire = json!({ "club_id": there.club, "kind": "wire", "amount_minor": 900, "received_on": month().0, "payment_ids": [] });
    let deposit = id(&there.done("POST", "/v1/billing/deposits", wire.clone()).await);
    let line = PayoutLine {
        what: None,
        line_ref: "1".into(),
        kind: "payment".into(),
        provider_ref: Some("demo_nobody".into()),
        payment_ref: None,
        gross_minor: 700,
        fee_minor: 0,
    };
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor: 700, currency: "USD".into(), lines: vec![line] };
    assert_eq!(there.notice(About::Payouts(vec![payout]), "1").await, 200);
    let payout = find(&there, "SELECT o.id FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = $1").await;
    let unknown = "SELECT l.id FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = $1";
    let unknown = find(&there, unknown).await;
    let booking = missed(&there, 0, month().0, Some(1_500)).await;

    let why = || json!({ "reason": "x" });
    let nothing = || json!({});
    let s = |id: Uuid| id.to_string();
    let named = |field: &str, mut rest: Value, id: &str| {
        rest[field] = json!(id);
        rest
    };
    // Every record at the other club gets the very answer of an id that nothing has.
    let mut asks: Vec<(&str, String, Option<Value>, String)> = Vec::new();
    for (path, id) in [
        ("/v1/billing/accounts/{}", s(account)),
        ("/v1/billing/setups/{}", setup.clone()),
        ("/v1/billing/runs/{}", s(run)),
        ("/v1/billing/runs/{}/check", s(run)),
        ("/v1/billing/runs/{}/items", s(run)),
        ("/v1/billing/runs/{}/comparisons", s(run)),
        ("/v1/billing/payouts/{}", s(payout)),
        ("/v1/invoices/{}", s(invoice)),
        ("/v1/payments/{}", s(payment.0)),
    ] {
        asks.push(("GET", path.into(), None, id));
    }
    for (path, body, id) in [
        ("/v1/billing/accounts/{}/methods", json!({ "kind": "card" }), s(account)),
        ("/v1/billing/accounts/{}/credit", json!({ "amount_minor": 1, "reason": "x" }), s(account)),
        ("/v1/billing/accounts/{}/gift-card", json!({ "code": "x" }), s(account)),
        ("/v1/billing/credits/{}", nothing(), s(credit)),
        ("/v1/billing/debts/{}/promise", nothing(), s(debt)),
        ("/v1/billing/debts/{}/charge", nothing(), s(debt)),
        ("/v1/billing/debts/{}/write-off", why(), s(debt)),
        ("/v1/billing/write-offs/{}", json!({ "approve": true }), write_off),
        ("/v1/billing/methods/{}", json!({ "action": "remove" }), s(method)),
        ("/v1/billing/setups/{}/pretend", json!({ "behaves": "good" }), setup),
        ("/v1/billing/splits/{}/end", json!({ "ends_on": "2030-01-07" }), s(shared)),
        ("/v1/billing/splits/{}", json!({ "from": "2030-01-07", "amount_minor": 1 }), s(shared)),
        ("/v1/billing/runs/{}", json!({ "action": "pause" }), s(run)),
        ("/v1/billing/runs/{}/comparisons", json!({ "file_name": "x", "csv": "x", "with_tax": true }), s(run)),
        ("/v1/billing/payout-lines/{}/settle", json!({ "to": "fees", "note": "x" }), s(unknown)),
        ("/v1/billing/deposits/{}/match", json!({ "account_id": here.accounts[0] }), deposit),
        ("/v1/invoices/{}/credit", why(), s(invoice)),
        ("/v1/invoices/{}/installments", json!({ "parts": [] }), s(invoice)),
        ("/v1/payments/{}/ask", nothing(), s(payment.0)),
        ("/v1/payments/{}/looked", nothing(), s(payment.0)),
        ("/v1/payments/{}/keep-credit", why(), s(payment.0)),
        ("/v1/payments/{}/refunds", why(), s(payment.0)),
        ("/v1/bookings/{}/bill-fee", json!({ "not_charged_elsewhere": true }), s(booking)),
        ("/v1/bookings/{}/waive-fee", why(), s(booking)),
        ("/v1/billing/unbilled/{}/2030-01-01/bill", json!({ "amount_minor": 1 }), s(member)),
        ("/v1/billing/unbilled/{}/2030-01-01/let-go", json!({ "amount_minor": 1, "reason": "x" }), s(member)),
        ("/v1/billing/unbilled/{}/2030-01-01/rest", json!({ "amount_minor": 1, "parts": [], "reason": "x" }), s(member)),
        ("/v1/billing/unbilled/{}/2030-01-01/rest/preview", json!({ "amount_minor": 1, "parts": [] }), s(member)),
    ] {
        asks.push(("POST", path.into(), Some(body), id));
    }
    asks.push(("PATCH", "/v1/billing/accounts/{}".into(), Some(json!({ "collect": "charge" })), s(account)));
    let (before, owed) = (there.credit(0).await, there.owes(0).await);
    for (method, path, body, id) in asks {
        let ask = async |id: &str| desk.send(method, &path.replace("{}", id), Some(1), body.clone()).await;
        let (theirs, missing) = (ask(&id).await, ask(NOBODY).await);
        assert_eq!((theirs.status.as_u16(), &theirs.body), (404, &missing.body), "{method} {path}");
    }
    // The same for one that is named in the body.
    let waiting = format!("/v1/billing/deposits/{NOBODY}/match");
    let line = json!([{ "description": "x", "amount_minor": 1 }]);
    for (path, field, body, id) in [
        ("/v1/payments", "account_id", json!({ "amount_minor": 1, "how": "cash" }), account),
        ("/v1/invoices", "account_id", json!({ "lines": line }), account),
        ("/v1/billing/gift-cards", "account_id", json!({ "amount_minor": 1, "how": "cash" }), account),
        ("/v1/billing/splits", "membership_id", split, member),
        (waiting.as_str(), "account_id", nothing(), account),
    ] {
        let (theirs, missing) = (desk.post(path, named(field, body.clone(), &s(id))).await, desk.post(path, named(field, body, NOBODY)).await);
        assert_eq!((theirs.status.as_u16(), &theirs.body), (404, &missing.body), "{path}");
    }
    let stranger: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(account).fetch_one(&app.pool).await.unwrap();
    let share = json!({ "membership_id": membership(&here, 0).await, "amount_minor": 1, "starts_on": month().1 + chrono::Days::new(1) });
    for (path, body) in [("/v1/billing/accounts", json!({ "club_id": here.club })), ("/v1/billing/splits", share)] {
        let (theirs, missing) =
            (desk.post(path, named("person_id", body.clone(), &s(stranger))).await, desk.post(path, named("person_id", body, NOBODY)).await);
        assert_eq!((theirs.status.as_u16(), &theirs.body["field"], &theirs.body), (422, &json!("person_id"), &missing.body), "{path}");
    }
    // A payout that this club shares with others says nothing about them, and nothing about the whole.
    let whole: Uuid = sqlx::query_scalar(
        "WITH s AS (INSERT INTO billing.shared_payout (id, provider, key_name, provider_ref, accounts, arrived_on, net_minor, currency)
           SELECT gen_random_uuid(), 'stripe', 'shared', 'po_shared', array_agg(id), '2030-01-07', 700, 'USD' FROM billing.provider_account WHERE club_id = ANY($1) RETURNING id)
         INSERT INTO billing.shared_line (id, shared_payout_id, line_ref, kind, gross_minor, fee_minor) SELECT gen_random_uuid(), id, '1', 'other', 700, 0 FROM s RETURNING id",
    )
    .bind(vec![here.club, there.club])
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(desk.get("/v1/billing/shared-payouts").await.body, json!({ "payouts": [], "fees": [] }));
    let give = json!({ "club_id": here.club, "note": "x" });
    let (theirs, missing) = (
        desk.post(&format!("/v1/billing/shared-lines/{whole}/club"), give.clone()).await,
        desk.post(&format!("/v1/billing/shared-lines/{NOBODY}/club"), give).await,
    );
    assert_eq!((theirs.status.as_u16(), &theirs.body), (404, &missing.body));
    // A club that is named is refused.
    for path in ["billing", "billing/unbilled", "billing/ledger", "billing/matching", "billing/journal", "billing/journal.csv"] {
        assert_eq!(desk.get(&format!("/v1/{path}?club_id={}&from={}&to={}", there.club, month().0, month().1)).await.status, 403, "{path}");
    }
    assert_eq!(desk.get(&format!("/v1/clubs/{}/billing", there.club)).await.status, 403);
    let works_again = format!("/v1/clubs/{}/billing/works-again", there.club);
    assert_eq!(desk.get(&works_again).await.status, 403);
    for (path, body) in [
        (works_again.as_str(), json!({ "runs": [] })),
        ("/v1/billing/runs", json!({ "club_id": there.club, "month": month().0 })),
        ("/v1/billing/deposits", wire),
        ("/v1/billing/accounts", json!({ "club_id": there.club, "company_id": company })),
    ] {
        assert_eq!(desk.post(path, body).await.status, 403, "{path}");
    }
    assert_eq!((there.credit(0).await, there.owes(0).await), (before, owed), "nothing moved at the other club");

    // At their own club all of it works, and lists and sums hold nothing else.
    for path in [
        format!("billing/runs/{own_run}"),
        format!("invoices/{own_invoice}"),
        format!("payments/{}", own_payment.0),
        format!("billing/accounts/{}", here.accounts[0]),
    ] {
        assert_eq!(desk.get(&format!("/v1/{path}")).await.status, 200, "{path}");
    }
    let r = desk.post(&format!("/v1/payments/{}/refunds", own_payment.0), json!({ "amount_minor": 500, "reason": "Closed for a day" })).await;
    assert!(r.status.is_success(), "{}", r.body);
    for (path, kept) in [("/v1/invoices", s(own_invoice)), ("/v1/payments", s(own_payment.0)), ("/v1/billing/debts", s(here.accounts[1]))] {
        let list = desk.get(path).await.body.to_string();
        assert!(list.contains(&kept) && !there.accounts.iter().any(|a| list.contains(&s(*a))), "{path}: {list}");
        let list = desk.get(&format!("{path}?club_id={}", there.club)).await.body.to_string();
        assert!(!there.accounts.iter().chain(&here.accounts).any(|a| list.contains(&s(*a))), "{path} of the other club: {list}");
    }
    // The line of a club says what its own page says, and nobody sees the line of another club.
    let lines = desk.get("/v1/billing/clubs").await.body;
    let line = &lines[0];
    assert_eq!((lines.as_array().map(Vec::len), &line["club_id"], &line["run"]["id"]), (Some(1), &json!(here.club), &json!(own_run)), "{lines}");
    let page = desk.get(&format!("/v1/billing?club_id={}", here.club)).await.body;
    assert_eq!((line["debts"].as_i64(), &line["debts_minor"], &line["unmatched"]), (Some(1), &page["debts_minor"], &page["unmatched"]), "{line}");
    let bill = async |w: &billing_help::World, amount_minor: i64| {
        let account = id(&w.done("POST", "/v1/billing/accounts", json!({ "club_id": w.club, "company_id": company })).await);
        w.done("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Lockers", "amount_minor": amount_minor }] })).await;
    };
    bill(&here, 2_000).await;
    bill(&there, 5_000).await;
    let owes = |list: &Value| list.as_array().unwrap().iter().find(|c| c["id"] == json!(company)).unwrap()["owes_minor"].as_i64().unwrap();
    assert_eq!((owes(&desk.get("/v1/billing/companies").await.body), owes(&there.get("/v1/billing/companies").await)), (2_000, 7_000));

    // Cash waits to be taken to the bank, and an address nobody wrote down is missing.
    let cash = json!({ "account_id": here.accounts[1], "amount_minor": 700, "how": "cash" });
    here.done("POST", "/v1/payments", cash).await;
    sqlx::query("UPDATE billing.club_settings SET address = NULL WHERE club_id = $1").bind(here.club).execute(&app.pool).await.unwrap();
    let line = desk.get("/v1/billing/clubs").await.body[0].clone();
    assert_eq!(
        (line["to_deposit"].as_i64(), line["to_deposit_minor"].as_i64(), &line["missing"]),
        (Some(1), Some(700), &json!(["address", "by_itself"])),
        "{line}"
    );
}
