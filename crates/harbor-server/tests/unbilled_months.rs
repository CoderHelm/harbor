//! A month nobody was billed for waits until somebody bills it or decides not to, also when later months are billed since.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, change, club, membership, month, world};
use chrono::{Days, Months, NaiveDate};
use common::{A_NEW_KEY, Browser, Client, app, list_file, with_key, with_person};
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

/// Files call a month paid that was passed over. Nobody bills it by hand before somebody has said who is right, and then once at most.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_files_call_paid_is_billed_by_hand_only_after_an_answer(pool: PgPool) {
    let app = app(pool);
    for (name, harbor_is_right) in [("a", true), ("b", false)] {
        let w = club(app.clone(), name, &["good", "good"]).await;
        let then = passed_over(&w, 0).await;
        let (id, took) = (membership(&w, 0).await, w.provider_took().await);
        sqlx::query("INSERT INTO billing.said_paid (id, membership_id, source, paid_to) VALUES (gen_random_uuid(), $1, 'files', $2)")
            .bind(id)
            .bind(end_of(then))
            .execute(&w.pool)
            .await
            .unwrap();
        let (bill, month) = (address(&w, 0, then, "bill").await, json!({ "amount_minor": PRICE }));
        let made =
            "SELECT count(*) FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE i.club_id = $1 AND l.once_key LIKE 'missed:%'";
        let days = "SELECT count(*) FROM billing.missed_days WHERE club_id = $1 AND settled_at IS NOT NULL";
        let no = w.ask("POST", &bill, month.clone()).await;
        assert!(no.status == StatusCode::CONFLICT && no.body.to_string().contains("files of the other system"), "{}", no.body);
        assert_eq!((w.number(made).await, w.number(days).await), (0, 0), "nothing is left of the try");
        assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)], "it still waits");
        let no =
            sqlx::query("UPDATE billing.missed_days SET settled_at = now(), settled_by = '{}', how = 'billed' WHERE membership_id = $1 AND settled_at IS NULL")
                .bind(id)
                .execute(&w.pool)
                .await
                .unwrap_err();
        assert!(no.to_string().contains("somebody has to say first"), "the database refuses it as well: {no}");

        let asked = w.get(&format!("/v1/billing/said-paid?club_id={}", w.club)).await["days"][0]["id"].clone();
        let says = json!({ "ids": [asked], "harbor_is_right": harbor_is_right, "reason": "Asked the other system" });
        w.done("POST", &format!("/v1/clubs/{}/billing/said-paid", w.club), says).await;
        let r = w.ask("POST", &bill, month.clone()).await;
        assert_eq!(r.status, if harbor_is_right { StatusCode::CREATED } else { StatusCode::CONFLICT }, "{}", r.body);
        assert_eq!(w.ask("POST", &bill, month).await.status, StatusCode::CONFLICT, "not a second time");
        let once = i64::from(harbor_is_right);
        assert_eq!((w.number(made).await, w.owes(0).await), (once, once * PRICE));
        assert_eq!((listed(&w).await, another_run(&w).await, w.provider_took().await), (vec![], 0, took));
        w.sound().await;
    }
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
    let freeze = What::Freeze { until: Some(end_of(ago(2))), code: "ordinary".into(), fee_minor: 0, once_on: None, extends: false, note: None };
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
