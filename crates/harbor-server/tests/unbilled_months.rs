//! A month nobody was billed for waits until somebody bills it or decides not to, also when later months are billed since.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, change, club, membership, month, send, world};
use chrono::{Days, Months, NaiveDate};
use common::{A_NEW_KEY, Browser, Client, app, list_file, program, with_key, with_person};
use harbor::billing::owed::{Before, billed_before};
use harbor::db::migrate;
use harbor_core::membership::{Cadence, What};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// The first day of a month that is over.
fn ago(months: u32) -> NaiveDate {
    month().0 - Months::new(months)
}

fn end_of(month: NaiveDate) -> NaiveDate {
    month + Months::new(1) - Days::new(1)
}

/// Harbor has billed a payer up to a day, as far as is known.
async fn through(w: &World, n: usize, day: Option<NaiveDate>) {
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE account_id = $1").bind(w.accounts[n]).bind(day).execute(&w.pool).await.unwrap();
}

/// A finished run for a month that left this payer out.
async fn left_out(w: &World, n: usize, months: u32) -> Uuid {
    let run = Uuid::now_v7();
    let id = membership(w, n).await;
    sqlx::query(
        "INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, started_at, finished_at, created_at, left_over, left_who)
         VALUES ($1, $2, $3, $4, 'done', '{}', $3, $3, $3, 1, ARRAY[$5, $6]::uuid[])",
    )
    .bind(run)
    .bind(w.club)
    .bind(ago(months))
    .bind(end_of(ago(months)))
    .bind(id)
    .bind(w.accounts[n])
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO billing.run_item (id, run_id, account_id, group_no, memberships, state, net_minor, tax_minor, total_minor, previous_minor, currency, how, lines, changes, odd, tries)
         VALUES (gen_random_uuid(), $1, $2, 1, ARRAY[$3::uuid], 'held', 12900, 0, 12900, 12900, 'USD', 'card', $4, '[]', '{}', 5)",
    )
    .bind(run)
    .bind(w.accounts[n])
    .bind(id)
    .bind(json!([{ "description": "One Club", "detail": null, "amount_minor": 12900, "net_minor": 12900, "tax_minor": 0, "membership_id": id, "person_id": null, "from": ago(months), "to": end_of(ago(months)) }]))
    .execute(&w.pool)
    .await
    .unwrap();
    run
}

/// Nobody billed a payer for the last two months. A run of this month bills the last one with it, and passes over the one before.
async fn passed_over(w: &World, n: usize) -> NaiveDate {
    through(w, n, Some(ago(2) - Days::new(1))).await;
    left_out(w, n, 2).await;
    left_out(w, n, 1).await;
    w.billed().await;
    ago(2)
}

/// Each month that waits, whose it is and what it comes to.
async fn listed(w: &World) -> Vec<(NaiveDate, Uuid, i64)> {
    let found = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let rows = found["months"].as_array().unwrap();
    assert_eq!(found["count"].as_u64(), Some(rows.len() as u64));
    let mut out = Vec::new();
    for m in rows {
        let at = |name: &str| m[name].as_str().unwrap().to_string();
        assert_eq!((at("club_id"), at("currency").as_str()), (w.club.to_string(), "USD"));
        assert!(at("person").starts_with("Ada"), "{m}");
        out.push((at("month").parse().unwrap(), at("account_id").parse().unwrap(), m["amount_minor"].as_i64().unwrap()));
    }
    out
}

/// The months the overview names, and how much waits for somebody in all.
async fn waits(w: &World) -> (i64, Vec<(NaiveDate, i64)>) {
    let page = w.get(&format!("/v1/billing/clubs/page?where=id:any:{}", w.club)).await;
    let row = &page["rows"][0];
    let months = row["left_out"].as_array().unwrap().iter().map(|l| (l["month"].as_str().unwrap().parse().unwrap(), l["payers"].as_i64().unwrap()));
    (row["waits"].as_i64().unwrap(), months.collect())
}

async fn address(w: &World, n: usize, month: NaiveDate, act: &str) -> String {
    format!("/v1/billing/unbilled/{}/{month}/{act}", membership(w, n).await)
}

/// Bills this month again, and says how many bills that made.
async fn another_run(w: &World) -> i64 {
    let bills = "SELECT count(*) FROM billing.invoice WHERE club_id = $1 AND kind = 'invoice'";
    let before = w.number(bills).await;
    w.billed().await;
    w.number(bills).await - before
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_later_bills_passed_over_is_still_named(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    let other = club(app, "b", &["good"]).await;
    other.billed().await;
    let then = passed_over(&w, 0).await;
    assert_eq!(w.provider_took().await, 3 * PRICE, "two months of one and one of the other");
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
    assert_eq!(waits(&w).await, (1, vec![(then, 1)]));
    assert_eq!((listed(&other).await, waits(&other).await), (vec![], (0, vec![])));
    for (asked, club) in [("empty:no", w.club), ("over:0", w.club), ("empty:yes", other.club)] {
        let found = w.get(&format!("/v1/billing/clubs/page?where=not_billed:{asked}&sort=-not_billed,name")).await;
        let ids: Vec<&str> = found["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, [club.to_string()], "{asked}");
    }
    // The list keeps views and writes a file, which says the same as the page.
    let (boss, desk) =
        (Browser::staff(&w.app, "boss@example.com", &[("Administrator", None)]).await, Browser::staff(&w.app, "jo@example.com", &[("Front desk", None)]).await);
    let view = json!({ "list": "billing/clubs", "name": "Left out", "query": "where=not_billed:empty:no&sort=-not_billed" });
    let kept = boss.post("/v1/views", view).await;
    assert_eq!(kept.status, StatusCode::CREATED, "{}", kept.body);
    assert_eq!(
        (boss.get("/v1/views?list=billing/clubs").await.body[0]["name"].as_str(), desk.get("/v1/views?list=billing/clubs").await.status),
        (Some("Left out"), StatusCode::FORBIDDEN)
    );
    let file = list_file(
        &w.app,
        &boss,
        json!({ "list": "billing/clubs", "where": ["not_billed:empty:no"], "columns": ["name", "waits", "first", "not_billed", "months", "state"] }),
    )
    .await;
    let row = &w.get(&format!("/v1/billing/clubs/page?where=id:any:{}", w.club)).await["rows"][0];
    let month = then.format("%Y-%m").to_string();
    assert_eq!(
        file,
        [
            ["Club", "Waiting", "What to look at", "Not billed", "Months not billed", "Status"],
            [row["name"].as_str().unwrap(), "1", &format!("1 payer was not billed for {month}"), "1", &month, "Done"]
        ]
    );
    // Another run changes nothing about it, and bills nobody twice.
    assert_eq!(another_run(&w).await, 0);
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
    let refused = w.ask("POST", "/v1/billing/runs", json!({ "club_id": w.club, "month": then, "compare": false })).await;
    assert_eq!((refused.status, refused.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("month")), "a run could not bill it");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_month_is_billed_by_hand_while_the_clock_is_not_certain(pool: PgPool) {
    migrate(&pool).await.unwrap();
    let w = world(app(pool.clone()), &["good"]).await;
    let then = passed_over(&w, 0).await;
    let bill = address(&w, 0, then, "bill").await;
    let later =
        "UPDATE platform.zone SET offsets = ARRAY(SELECT o + 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n) WHERE name = 'America/New_York'";
    assert_eq!(sqlx::query(later).execute(&pool).await.unwrap().rows_affected(), 1);
    let r = w.ask("POST", &bill, json!({ "amount_minor": PRICE })).await;
    assert_eq!((r.status, r.body["type"].as_str()), (StatusCode::CONFLICT, Some("zone_rules")), "{}", r.body);
    migrate(&pool).await.unwrap();
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
    assert_eq!(w.ask("POST", &bill, json!({ "amount_minor": PRICE })).await.status, StatusCode::CREATED);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_is_billed_by_hand_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let then = passed_over(&w, 0).await;
    let (took, bill) = (w.provider_took().await, address(&w, 0, then, "bill").await);
    let wrong = w.ask("POST", &bill, json!({ "amount_minor": PRICE - 1 })).await;
    assert_eq!(wrong.status, StatusCode::CONFLICT, "{}", wrong.body);
    assert_eq!(listed(&w).await.len(), 1);

    // Two people press at once, and one of them presses twice.
    let ask = async |key: &str| {
        let desk = Client { app: w.app.clone(), headers: w.desk.headers.clone() }.with("idempotency-key", key);
        desk.send("POST", &bill, Some(json!({ "amount_minor": PRICE }))).await
    };
    let (a, b) = tokio::join!(ask("one"), ask("two"));
    let won = if a.status == StatusCode::CREATED { "one" } else { "two" };
    let again = ask(won).await;
    let made = [&a, &b, &again].iter().filter(|r| r.status == StatusCode::CREATED).map(|r| r.body["invoices"][0]["id"].clone()).collect::<Vec<Value>>();
    assert!(!made.is_empty() && made.iter().all(|id| *id == made[0]), "{} {} {}", a.body, b.body, again.body);
    let bills = "SELECT count(*) FROM billing.invoice i WHERE i.club_id = $1 AND EXISTS (SELECT 1 FROM billing.invoice_line WHERE invoice_id = i.id AND once_key LIKE 'missed:%')";
    assert_eq!(w.number(bills).await, 1);
    assert_eq!((w.owes(0).await, w.provider_took().await), (PRICE, took), "it is owed, and nobody was charged");
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
    assert_eq!(w.ask("POST", &bill, json!({ "amount_minor": PRICE })).await.status, StatusCode::CONFLICT);
    assert_eq!(another_run(&w).await, 0);
    let who = "SELECT actor ->> 'kind' || ' ' || (after ->> 'amount_minor') FROM platform.audit_log WHERE action = 'membership.month_billed' AND after ->> 'club_id' = $1::text";
    assert_eq!(w.text(who).await, [format!("staff {PRICE}")]);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_somebody_lets_go_is_never_billed(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let then = passed_over(&w, 0).await;
    let go = address(&w, 0, then, "let-go").await;
    let empty = w.ask("POST", &go, json!({ "amount_minor": PRICE, "reason": " " })).await;
    assert_eq!((empty.status, empty.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("reason")));
    w.done("POST", &go, json!({ "amount_minor": PRICE, "reason": "The pool was closed" })).await;
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
    for act in ["let-go", "bill"] {
        let r = w.ask("POST", &address(&w, 0, then, act).await, json!({ "amount_minor": PRICE, "reason": "Again" })).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{act}: {}", r.body);
    }
    assert_eq!(another_run(&w).await, 0);
    assert_eq!(w.owes(0).await, 0);
    let who = "SELECT concat_ws(' ', actor ->> 'kind', after ->> 'reason', actor ->> 'name' <> '') FROM platform.audit_log WHERE action = 'membership.month_not_billed' AND after ->> 'club_id' = $1::text";
    assert_eq!(w.text(who).await, ["staff The pool was closed t"]);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_was_decided_is_left_alone_by_the_next_run(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    // Nobody was billed for last month, and this month is not billed yet. A run would bill both.
    for n in 0..2 {
        through(&w, n, Some(ago(1) - Days::new(1))).await;
        left_out(&w, n, 1).await;
        sqlx::query("UPDATE billing.run SET created_at = created_at - interval '1 hour' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    }
    let last = ago(1);
    assert_eq!(listed(&w).await.len(), 2);
    w.done("POST", &address(&w, 0, last, "let-go").await, json!({ "amount_minor": PRICE, "reason": "On us" })).await;
    w.done("POST", &address(&w, 1, last, "bill").await, json!({ "amount_minor": PRICE })).await;
    assert_eq!(listed(&w).await, []);
    w.billed().await;
    let days = "SELECT count(*) FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id WHERE m.club_id = $1";
    assert_eq!(w.number(days).await, 3, "this month of each, and nothing else");
    assert_eq!((w.owes(0).await, w.owes(1).await), (0, PRICE));
    assert_eq!(w.provider_took().await, 3 * PRICE);
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
    w.sound().await;
    // The database holds to it, whatever asks.
    let again = sqlx::query(
        "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, club_id, amount_minor, tax_rates, prices_include_tax, made_of) VALUES (gen_random_uuid(), $1, $2, $3, 'harbor', $4, 0, '{}', false, '[]')",
    )
    .bind(membership(&w, 0).await)
    .bind(last)
    .bind(end_of(last))
    .bind(w.club)
    .execute(&w.pool)
    .await;
    assert!(again.is_err());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_another_system_billed_never_wait(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    // Paid up to last month over there, and nothing known about when it was billed.
    through(&w, 1, None).await;
    let then = passed_over(&w, 2).await;
    assert_eq!(listed(&w).await, [(then, w.accounts[2], PRICE)], "only the one Harbor had billed before");
    // The other system turns out to have billed that month.
    let mut tx = w.pool.begin().await.unwrap();
    let days = Before {
        membership_id: membership(&w, 2).await,
        from: then,
        to: end_of(then),
        billed_by: "old system",
        reference: Some("B7"),
        amount_minor: Some(PRICE),
    };
    assert!(billed_before(&mut tx, days).await.unwrap());
    tx.commit().await.unwrap();
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
    let r = w.ask("POST", &address(&w, 2, then, "bill").await, json!({ "amount_minor": PRICE })).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_frozen_or_ended_membership_that_owes_nothing_never_waits(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let freeze = What::Freeze { until: Some(end_of(ago(2))), code: "ordinary".into(), fee_minor: 0, extends: false, note: None };
    change(&w, 0, ago(2), freeze).await;
    for n in 0..2 {
        through(&w, n, Some(ago(2) - Days::new(1))).await;
        left_out(&w, n, 2).await;
        sqlx::query("UPDATE billing.run SET created_at = created_at - interval '1 hour' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    }
    sqlx::query("UPDATE memberships.membership SET ends_on = $2, state = 'ended' WHERE account_id = $1")
        .bind(w.accounts[1])
        .bind(ago(2) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    w.billed().await;
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_extra_that_was_passed_over_is_named_and_billed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let locker =
        What::AddAddon { addon_id: Uuid::now_v7(), name: "Locker".into(), amount_minor: 1_500, cadence: Cadence::Monthly, until: None, while_frozen: true };
    change(&w, 0, ago(2), locker).await;
    w.billed().await;
    let then = ago(2);
    assert_eq!(listed(&w).await, [(then, w.accounts[0], 1_500)], "the plan was billed for that month and the locker was not");
    w.done("POST", &address(&w, 0, then, "bill").await, json!({ "amount_minor": 1_500 })).await;
    assert_eq!((listed(&w).await, w.owes(0).await), (vec![], 1_500));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_shares_the_bill_gets_their_part(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on) VALUES (gen_random_uuid(), $1, $2, 4000, $3)")
        .bind(membership(&w, 0).await)
        .bind(w.accounts[1])
        .bind(ago(4))
        .execute(&w.pool)
        .await
        .unwrap();
    let then = passed_over(&w, 0).await;
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)], "one line for the whole month");
    let made = w.done("POST", &address(&w, 0, then, "bill").await, json!({ "amount_minor": PRICE })).await;
    assert_eq!(made["invoices"].as_array().unwrap().len(), 2);
    assert_eq!((w.owes(0).await, w.owes(1).await), (PRICE - 4_000, 4_000));
    assert_eq!(listed(&w).await, []);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_decides_and_only_where_harbor_charges(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let then = passed_over(&w, 0).await;
    let body = json!({ "amount_minor": PRICE, "reason": "On us" });
    let key = with_key(&w.app, &["billing.read", "billing.write", "billing.refund"]).await.with("idempotency-key", A_NEW_KEY);
    let small = with_person(&w.app, &["billing.read", "billing.write"]).await.with("idempotency-key", A_NEW_KEY);
    for act in ["bill", "let-go"] {
        let r = key.send("POST", &address(&w, 0, then, act).await, Some(body.clone())).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "a key, {act}: {}", r.body);
        let r = key.send("POST", &address(&w, 0, then, act).await, Some(json!({}))).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "a key with nothing in its request, {act}: {}", r.body);
    }
    // A club begins with a limit below this amount.
    let r = small.send("POST", &address(&w, 0, then, "let-go").await, Some(body.clone())).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "above the limit: {}", r.body);

    // Another system charges this club again.
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    let why = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    assert!(why["months"].as_array().unwrap().iter().all(|m| m["cannot_bill"].is_string()), "{why}");
    let r = w.ask("POST", &address(&w, 0, then, "bill").await, body).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(w.number("SELECT count(*) FROM billing.missed_days WHERE club_id = $1 AND settled_at IS NOT NULL").await, 0);
}

/// Harbor has billed these payers up to four months ago, and no run took the month after that. They left at its end.
async fn left(w: &World, who: std::ops::Range<usize>) -> NaiveDate {
    for n in who {
        through(w, n, Some(end_of(ago(5)))).await;
        billed_once(w, n, ago(4)).await;
        through(w, n, Some(end_of(ago(4)))).await;
        ends(w, n, end_of(ago(3))).await;
    }
    ago(3)
}

/// Harbor's own bill of a month, as far as the days go.
async fn billed_once(w: &World, n: usize, month: NaiveDate) {
    sqlx::query(
        "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, club_id, amount_minor, tax_rates, prices_include_tax, made_of) VALUES (gen_random_uuid(), $1, $2, $3, 'harbor', $4, 12900, '{}', false, '[]')",
    )
    .bind(membership(w, n).await)
    .bind(month)
    .bind(end_of(month))
    .bind(w.club)
    .execute(&w.pool)
    .await
    .unwrap();
}

async fn ends(w: &World, n: usize, day: NaiveDate) {
    sqlx::query("UPDATE memberships.membership SET ends_on = $2, state = 'ended' WHERE account_id = $1")
        .bind(w.accounts[n])
        .bind(day)
        .execute(&w.pool)
        .await
        .unwrap();
}

/// A run that was done for each of these months, and left nobody out.
async fn runs(w: &World, months: &[u32]) {
    for m in months {
        sqlx::query(
            "INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, started_at, finished_at, created_at) VALUES (gen_random_uuid(), $1, $2, $3, 'done', '{}', $2, $2, $2)",
        )
        .bind(w.club)
        .bind(ago(*m))
        .bind(end_of(ago(*m)))
        .execute(&w.pool)
        .await
        .unwrap();
    }
}

async fn at_night(w: &World) {
    let left = harbor::billing::daily(&program(&w.app).await).await;
    assert!(left.is_empty(), "{left:?}");
}

/// Asks for one thing for many, and gives back the look.
async fn looked(who: &Client, act: &str, ids: &[Uuid], set: &Value) -> Value {
    let r = send(who, "POST", &format!("/v1/bulk/{act}"), json!({ "select": { "ids": ids }, "set": set, "dry_run": true }), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.body
}

async fn done_to_many(who: &Client, act: &str, ids: &[Uuid], set: &Value, mark: &Value) -> common::Reply {
    send(who, "POST", &format!("/v1/bulk/{act}"), json!({ "select": { "ids": ids }, "set": set, "mark": mark }), None).await
}

async fn chosen(w: &World, who: std::ops::Range<usize>, month: NaiveDate) -> (Vec<Uuid>, Value) {
    let mut ids = Vec::new();
    for n in who {
        ids.push(membership(w, n).await);
    }
    let amounts: serde_json::Map<String, Value> = ids.iter().map(|id| (id.to_string(), json!(PRICE))).collect();
    (ids, json!({ "club_id": w.club, "month": month, "amounts": amounts, "reason": "They were told it is free" }))
}

fn why_not(look: &Value) -> Vec<(String, i64)> {
    look["cannot"].as_array().unwrap().iter().map(|c| (c["key"].as_str().unwrap().into(), c["count"].as_i64().unwrap())).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_no_run_took_is_found_for_whoever_left(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    let then = left(&w, 0..1).await;
    // One left before the first run, one goes on, and one is said to have left only later.
    through(&w, 1, None).await;
    ends(&w, 1, end_of(ago(5))).await;
    for n in 2..4 {
        through(&w, n, Some(end_of(ago(4)))).await;
        billed_once(&w, n, ago(4)).await;
    }
    runs(&w, &[4, 1]).await;
    for _ in 0..2 {
        at_night(&w).await;
        assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)], "once, however often it is looked for");
    }
    ends(&w, 3, then + Days::new(9)).await;
    at_night(&w).await;
    assert_eq!(listed(&w).await.len(), 2);
    // The last day is moved again, and only the days between are added.
    ends(&w, 3, end_of(then)).await;
    at_night(&w).await;
    let both = listed(&w).await;
    assert_eq!(both.iter().map(|l| (l.0, l.2)).collect::<Vec<_>>(), [(then, PRICE), (then, PRICE)]);
    let page = w.get(&format!("/v1/billing/unbilled?club_id={}&month={then}", w.club)).await;
    assert_eq!(page["in_months"], json!([{ "month": then, "count": 2, "amount_minor": 2 * PRICE, "ended": 2, "ended_minor": 2 * PRICE }]));
    assert!(page["months"].as_array().unwrap().iter().all(|m| m["ended_on"] == json!(end_of(then))), "{page}");
    assert_eq!(w.get(&format!("/v1/billing/unbilled?club_id={}&month={}", w.club, ago(2))).await["count"], 0);
    // Nobody is billed for it by itself.
    assert_eq!((w.owes(0).await, w.owes(3).await), (0, 0));

    // The next bill of the one that goes on finds its days. The look at night adds nothing to them.
    w.billed().await;
    let before = listed(&w).await;
    assert_eq!(before.iter().filter(|l| l.1 == w.accounts[2]).map(|l| (l.0, l.2)).collect::<Vec<_>>(), [(then, PRICE), (ago(2), PRICE)]);
    at_night(&w).await;
    assert_eq!(listed(&w).await, before);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_passes_when_the_runs_that_start_by_themselves_were_off(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let then = left(&w, 0..1).await;
    at_night(&w).await;
    assert_eq!(listed(&w).await, [], "nothing says that Harbor was to bill it");
    sqlx::query("INSERT INTO billing.by_itself_time (club_id, from_month) VALUES ($1, $2)").bind(w.club).bind(ago(2)).execute(&w.pool).await.unwrap();
    at_night(&w).await;
    assert_eq!(listed(&w).await, [], "it began after that month");
    sqlx::query("UPDATE billing.by_itself_time SET from_month = $2 WHERE club_id = $1").bind(w.club).bind(then).execute(&w.pool).await.unwrap();
    at_night(&w).await;
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_are_billed_for_a_month_at_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let then = left(&w, 0..3).await;
    runs(&w, &[4, 1]).await;
    at_night(&w).await;
    let took = w.provider_took().await;
    let (ids, mut set) = chosen(&w, 0..3, then).await;
    let look = looked(&w.desk, "unbilled.bill", &ids, &set).await;
    assert_eq!((&look["can"], &look["cannot"], &look["effect"][0]["value"]), (&json!(3), &json!([]), &json!("387.00 USD")), "{look}");
    assert_eq!(w.owes(0).await, 0, "a look bills nobody");
    // An amount that is not what it comes to is left out.
    set["amounts"][ids[2].to_string()] = json!(PRICE - 1);
    let look = looked(&w.desk, "unbilled.bill", &ids, &set).await;
    assert_eq!((&look["can"], why_not(&look)), (&json!(2), vec![("changed".into(), 1)]));

    // Two people press at once. Each of the two is billed once.
    let other = with_person(&w.app, &["billing.read", "billing.write"]).await;
    let second = looked(&other, "unbilled.bill", &ids, &set).await;
    let (a, b) =
        tokio::join!(done_to_many(&w.desk, "unbilled.bill", &ids, &set, &look["mark"]), done_to_many(&other, "unbilled.bill", &ids, &set, &second["mark"]));
    assert!([&a, &b].iter().all(|r| [StatusCode::ACCEPTED, StatusCode::CONFLICT].contains(&r.status)), "{} {}", a.body, b.body);
    assert_eq!((w.owes(0).await, w.owes(1).await, w.owes(2).await), (PRICE, PRICE, 0));
    let bills = "SELECT count(*) FROM billing.invoice i WHERE i.club_id = $1 AND EXISTS (SELECT 1 FROM billing.invoice_line WHERE invoice_id = i.id AND once_key LIKE 'missed:%')";
    assert_eq!((w.number(bills).await, w.provider_took().await), (2, took), "an invoice for each, and nobody is charged");
    let lines = "SELECT DISTINCT after ->> 'count' || ' ' || (after ->> 'part_of' IS NOT NULL) FROM platform.audit_log WHERE action = 'membership.month_billed' AND after ->> 'club_id' = $1::text";
    assert_eq!(w.text(lines).await, ["2 true"]);
    assert_eq!(listed(&w).await, [(then, w.accounts[2], PRICE)]);
    at_night(&w).await;
    assert_eq!(listed(&w).await, [(then, w.accounts[2], PRICE)], "what was billed does not come back");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_person_lets_go_in_a_day_counts_together(pool: PgPool) {
    let w = world(app(pool), &["good"; 12]).await;
    let then = left(&w, 0..12).await;
    runs(&w, &[4, 1]).await;
    at_night(&w).await;
    w.set(json!({ "refund_limit_minor": 2 * PRICE })).await;
    let small = with_person(&w.app, &["billing.read", "billing.write"]).await;
    let body = json!({ "amount_minor": PRICE, "reason": "On us" });

    // All together are above the limit, so none of them is let go.
    let (ids, set) = chosen(&w, 0..3, then).await;
    let look = looked(&small, "unbilled.let-go", &ids, &set).await;
    assert_eq!((&look["can"], why_not(&look), &look["mark"]), (&json!(0), vec![("limit".into(), 3)], &Value::Null));
    let mut none = set.clone();
    none["reason"] = json!(" ");
    let r = send(&small, "POST", "/v1/bulk/unbilled.let-go", json!({ "select": { "ids": ids }, "set": none, "dry_run": true }), None).await;
    assert_eq!((r.status, r.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("reason")));

    // Ten small pieces, one after another.
    let mut went = 0;
    for n in 0..10 {
        let r = send(&small, "POST", &address(&w, n, then, "let-go").await, body.clone(), None).await;
        assert_eq!(r.status, if n < 2 { StatusCode::OK } else { StatusCode::FORBIDDEN }, "{n}: {}", r.body);
        went += i64::from(r.status == StatusCode::OK);
    }
    assert_eq!((went, listed(&w).await.len()), (2, 10));
    let (ids, set) = chosen(&w, 2..3, then).await;
    assert_eq!(why_not(&looked(&small, "unbilled.let-go", &ids, &set).await), [("limit".into(), 1)], "a choice of one counts what went before");

    // Another person has a limit of their own. Pressing twice in the same moment does not get past it.
    let other = with_person(&w.app, &["billing.read", "billing.write"]).await;
    assert_eq!(send(&other, "POST", &address(&w, 2, then, "let-go").await, body.clone(), None).await.status, StatusCode::OK);
    let (one, two) = (address(&w, 3, then, "let-go").await, address(&w, 4, then, "let-go").await);
    let (a, b) = tokio::join!(send(&other, "POST", &one, body.clone(), None), send(&other, "POST", &two, body.clone(), None));
    let mut said = [a.status, b.status];
    said.sort();
    assert_eq!(said, [StatusCode::OK, StatusCode::FORBIDDEN], "{} {}", a.body, b.body);

    // Whoever may give back more lets the rest go at once, and nobody is ever billed for it.
    let rest: Vec<Uuid> = listed(&w).await.into_iter().map(|l| l.1).collect();
    let (mut ids, mut amounts) = (Vec::new(), serde_json::Map::new());
    for n in 0..12 {
        if rest.contains(&w.accounts[n]) {
            ids.push(membership(&w, n).await);
            amounts.insert(ids[ids.len() - 1].to_string(), json!(PRICE));
        }
    }
    let set = json!({ "club_id": w.club, "month": then, "amounts": amounts, "reason": "The pool was closed" });
    let look = looked(&w.desk, "unbilled.let-go", &ids, &set).await;
    assert_eq!(look["can"], json!(8), "{look}");
    let r = done_to_many(&w.desk, "unbilled.let-go", &ids, &set, &look["mark"]).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    at_night(&w).await;
    assert_eq!(listed(&w).await, []);
    assert_eq!(w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'membership.month_not_billed' AND after ->> 'club_id' = $1::text").await, 12);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 0);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_key_decides_about_many(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let then = left(&w, 0..1).await;
    runs(&w, &[4, 1]).await;
    at_night(&w).await;
    let (ids, set) = chosen(&w, 0..1, then).await;
    let (key, reads) = (with_key(&w.app, &["billing.read", "billing.write"]).await, with_person(&w.app, &["billing.read"]).await);
    for act in ["unbilled.bill", "unbilled.let-go"] {
        for who in [&key, &reads] {
            let r = send(who, "POST", &format!("/v1/bulk/{act}"), json!({ "select": { "ids": ids }, "set": set, "dry_run": true }), None).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{act}: {}", r.body);
        }
    }
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
}
