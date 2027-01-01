//! Another system billed the first days of a month, and somebody pays a fixed amount of it. Nobody is billed for the rest before a
//! person has said how much of the amount was on the bill there.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, ago, change, club, days_in_month, end_of, membership, month, on, send, world};
use chrono::{Days, Months, NaiveDate};
use common::{A_NEW_KEY, app, with_key, with_person};
use harbor_core::membership::What;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
/// What the second member pays each month for the first.
const PART: i64 = 5_000;

/// What the days of this month after this many cost.
fn after(days: i64) -> i64 {
    PRICE - PRICE * days / days_in_month()
}

/// What a membership costs from one day of this month to another.
fn between(first: i64, last: i64) -> i64 {
    let until = |days: i64| PRICE * days / days_in_month();
    until(last) - until(first - 1)
}

/// The other system billed everything up to this day, and Harbor nothing yet.
async fn there(w: &World, n: usize, day: NaiveDate) {
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE account_id = $1").bind(w.accounts[n]).bind(day).execute(&w.pool).await.unwrap();
}

/// Somebody pays this much of the first membership for each month or year, from a day on.
async fn pays(w: &World, n: usize, amount: i64, from: NaiveDate) {
    sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on) VALUES (gen_random_uuid(), $1, $2, $3, $4)")
        .bind(membership(w, 0).await)
        .bind(w.accounts[n])
        .bind(amount)
        .bind(from)
        .execute(&w.pool)
        .await
        .unwrap();
}

/// The first ten days of the first membership are billed, and the second member pays a part of it.
async fn ten_days(w: &World) {
    pays(w, 1, PART, ago(5)).await;
    there(w, 0, on(10)).await;
}

/// Bills the month as a person does, from the preview to the end.
async fn billed(w: &World) -> Uuid {
    let id = w.looked(false).await;
    start(w, id).await;
    id
}

async fn start(w: &World, id: Uuid) {
    let path = format!("/v1/billing/runs/{id}");
    let version = w.get(&path).await["version"].as_i64();
    let r = send(&w.desk, "POST", &path, json!({ "action": "start" }), version).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(harbor::billing::runs::bill(&common::program(&w.app).await, id, None).await.unwrap());
}

/// What a run says it bills, and each payer with the amount, whether they are in the list of those who wait, and the memberships
/// left out.
async fn run_says(w: &World, id: Uuid) -> (Value, Vec<(String, i64, bool, usize)>) {
    let run = w.get(&format!("/v1/billing/runs/{id}")).await;
    let sums = json!([run["total_minor"], run["net_minor"], run["payers"], run["not_billed_minor"], run["not_billed_payers"], run["nothing_to_pay"]]);
    let waiting = w.get(&format!("/v1/billing/runs/{id}/items?waits=true")).await;
    let all = w.get(&format!("/v1/billing/runs/{id}/items")).await;
    let mut rows: Vec<_> = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            let waits = waiting["items"].as_array().unwrap().iter().any(|x| x["id"] == i["id"]);
            (i["payer"].as_str().unwrap().to_owned(), i["total_minor"].as_i64().unwrap(), waits, i["billed_in_part"].as_array().unwrap().len())
        })
        .collect();
    rows.sort();
    (sums, rows)
}

async fn asked(w: &World) -> Vec<Value> {
    w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await["in_part"].as_array().unwrap().clone()
}

/// Each month on the list and why it cannot be billed.
async fn listed(w: &World) -> Vec<(i64, Option<String>)> {
    let found = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let row = |m: &Value| (m["amount_minor"].as_i64().unwrap(), m["cannot_bill"].as_str().map(Into::into));
    found["months"].as_array().unwrap().iter().map(row).collect()
}

async fn address(w: &World, act: &str) -> String {
    format!("/v1/billing/unbilled/{}/{}/{act}", membership(w, 0).await, month().0)
}

fn part(w: &World, n: usize, of: i64, billed: i64) -> Value {
    json!({ "account_id": w.accounts[n], "of_minor": of, "billed_minor": billed })
}

fn says(amount: i64, parts: &[Value]) -> Value {
    json!({ "amount_minor": amount, "parts": parts, "reason": "It is on their last bill" })
}

/// Everything a payer was billed for the plan, less what was given back.
async fn net(w: &World, n: usize) -> i64 {
    sqlx::query_scalar(
        "SELECT coalesce(sum(CASE WHEN i.kind = 'invoice' THEN i.total_minor ELSE -i.total_minor END), 0)::bigint FROM billing.invoice i WHERE i.account_id = $1",
    )
    .bind(w.accounts[n])
    .fetch_one(&w.pool)
    .await
    .unwrap()
}

/// What a payer pays for the first membership as it stands after every correction.
async fn of_plan(w: &World, n: usize) -> i64 {
    sqlx::query_scalar(
        "SELECT coalesce(sum(x.net_minor), 0)::bigint FROM billing.billed_days d CROSS JOIN LATERAL (
           SELECT i.account_id, l.net_minor FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.billed_days_id = d.id
           UNION ALL SELECT c.account_id, c.net_minor FROM billing.correction c WHERE c.billed_days_id = d.id) x WHERE d.membership_id = $1 AND x.account_id = $2",
    )
    .bind(membership(w, 0).await)
    .bind(w.accounts[n])
    .fetch_one(&w.pool)
    .await
    .unwrap()
}

/// What the answer shows before it is saved.
async fn seen(w: &World, amount: i64, parts: &[Value]) -> Vec<(Uuid, i64)> {
    let r = w.ask("POST", &address(w, "rest/preview").await, says(amount, parts)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let row = |p: &Value| (p["account_id"].as_str().unwrap().parse().unwrap(), p["amount_minor"].as_i64().unwrap());
    r.body["payers"].as_array().unwrap().iter().map(row).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_of_the_membership_is_billed_until_a_person_says_it(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    ten_days(&w).await;
    let rest = after(10);
    let row = json!({
        "membership_id": membership(&w, 0).await, "month": month().0, "club_id": w.club, "person": "Ada0 Mossa", "plan": "One Club", "yearly": false,
        "period_from": month().0, "period_to": month().1, "billed_to": on(10), "amount_minor": rest, "currency": "USD", "cannot_bill": null,
        "parts": [{ "account_id": w.accounts[1], "payer": "Ada1 Mossa", "of_minor": PART, "in_files_minor": null }],
    });
    let same = |mut found: Vec<Value>| {
        assert_eq!(found.len(), 1);
        found[0].as_object_mut().unwrap().remove("person_id");
        assert_eq!(found[0], row);
    };
    same(asked(&w).await);
    assert_eq!(listed(&w).await, [], "no run has met it");

    billed(&w).await;
    assert_eq!((net(&w, 0).await, net(&w, 1).await, net(&w, 2).await), (0, PRICE, PRICE), "everybody else is billed, also the other payer for their own");
    same(asked(&w).await);
    assert_eq!(listed(&w).await, [(rest, Some("Waits for an answer.".into()))]);

    let refused = w.ask("POST", &address(&w, "bill").await, json!({ "amount_minor": rest })).await;
    assert!(refused.status == StatusCode::CONFLICT && refused.body.to_string().contains("how much of the fixed amount"), "{}", refused.body);
    for period in [Some(month().0), None] {
        // The release before this one does not say when the month began.
        let no = sqlx::query(
            "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, club_id, amount_minor, tax_rates, prices_include_tax, made_of, period_start)
             VALUES (gen_random_uuid(), $1, $2, $3, 'harbor', $4, $5, '{}', false, '[]', $6)",
        )
        .bind(membership(&w, 0).await)
        .bind(on(11))
        .bind(month().1)
        .bind(w.club)
        .bind(rest)
        .bind(period)
        .execute(&w.pool)
        .await
        .unwrap_err();
        assert!(no.to_string().contains("somebody has to say first how much"), "{no}");
    }

    let parts = [part(&w, 1, PART, 1_613)];
    assert_eq!(seen(&w, rest, &parts).await, [(w.accounts[1], 3_387), (w.accounts[0], rest - 3_387)]);
    assert_eq!(
        w.number("SELECT count(*) FROM billing.billed_in_part p JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1").await,
        0,
        "looking saves nothing"
    );
    w.done("POST", &address(&w, "rest").await, says(rest, &parts)).await;
    assert_eq!((net(&w, 0).await, net(&w, 1).await), (rest - 3_387, PRICE + 3_387));
    assert_eq!((asked(&w).await.len(), listed(&w).await), (0, vec![]));
    let again = w.ask("POST", &address(&w, "rest").await, says(rest, &parts)).await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.body);
    billed(&w).await;
    assert_eq!((net(&w, 0).await, net(&w, 1).await), (rest - 3_387, PRICE + 3_387), "another run bills nobody twice");
    let about = "SELECT concat_ws(' ', actor ->> 'kind', after ->> 'amount_minor', after ->> 'of_minor', after ->> 'currency', after ->> 'month', after ->> 'reason', after ->> 'account_id')
                 FROM platform.audit_log WHERE action = 'membership.billed_in_part' AND after ->> 'club_id' = $1::text";
    assert_eq!(w.text(about).await, [format!("person 1613 5000 USD {} It is on their last bill {}", month().0, w.accounts[1])]);
    w.sound().await;
}

/// Whoever looks at the run sees what is billed then, and who waits.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_preview_and_the_run_say_the_same(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    ten_days(&w).await;
    let id = w.looked(false).await;
    let before = run_says(&w, id).await;
    let rows: Vec<(String, i64, bool, usize)> =
        vec![("Ada0 Mossa".into(), 0, true, 1), ("Ada1 Mossa".into(), PRICE, false, 1), ("Ada2 Mossa".into(), PRICE, false, 0)];
    assert_eq!(before, (json!([2 * PRICE, 2 * PRICE, 2, 0, 1, 0]), rows));
    start(&w, id).await;
    assert_eq!(run_says(&w, id).await, before);
    assert_eq!(net(&w, 1).await + net(&w, 2).await, 2 * PRICE);
    let held = w.get(&format!("/v1/billing/runs/{id}/items?state=held")).await;
    assert_eq!(held["count"], 1);
    assert!(held["items"][0]["note"].as_str().unwrap().contains("how much of the fixed amount"), "{held}");
    assert_eq!(listed(&w).await.len(), 1, "once, whoever pays it");
    w.sound().await;
}

/// The part is added after somebody looked at the run. Nobody saw the question then, and it still stops the bill.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_that_comes_after_the_preview_stops_the_bill_too(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    there(&w, 0, on(10)).await;
    let id = w.looked(false).await;
    pays(&w, 1, PART, ago(5)).await;
    start(&w, id).await;
    assert_eq!((net(&w, 0).await, net(&w, 1).await, net(&w, 2).await), (0, PRICE, PRICE));
    assert_eq!((asked(&w).await.len(), listed(&w).await.len()), (1, 1));
    w.sound().await;
}

/// The answer may come before any run, and the run then finds nothing more to bill.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_billed_there_counts_from_nothing_to_all_of_it(pool: PgPool) {
    let app = app(pool);
    for (name, before, left) in [("a", 0, PART), ("b", PART, 0), ("c", 1_613, 3_387)] {
        let w = club(app.clone(), name, &["good", "good"]).await;
        ten_days(&w).await;
        let (rest, parts) = (after(10), [part(&w, 1, PART, before)]);
        assert_eq!(seen(&w, rest, &parts).await, [(w.accounts[1], left), (w.accounts[0], rest - left)]);
        w.done("POST", &address(&w, "rest").await, says(rest, &parts)).await;
        assert_eq!((net(&w, 0).await, net(&w, 1).await), (rest - left, left), "{before} was billed there");
        billed(&w).await;
        assert_eq!((net(&w, 0).await, net(&w, 1).await), (rest - left, left + PRICE), "the other payer's own month comes with the run");
        assert_eq!((asked(&w).await.len(), listed(&w).await), (0, vec![]));
        w.sound().await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_an_answer_to_what_is_asked_now_is_taken(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    ten_days(&w).await;
    let (rest, path) = (after(10), address(&w, "rest").await);
    let refused = async |body: Value, status: StatusCode| {
        for path in [path.clone(), address(&w, "rest/preview").await] {
            let r = w.ask("POST", &path, body.clone()).await;
            assert_eq!(r.status, status, "{path} with {body}: {}", r.body);
        }
    };
    refused(json!({ "amount_minor": rest, "parts": [{ "account_id": w.accounts[1], "of_minor": PART }], "reason": "x" }), StatusCode::UNPROCESSABLE_ENTITY)
        .await;
    refused(says(rest, &[part(&w, 1, PART, PART + 1)]), StatusCode::UNPROCESSABLE_ENTITY).await;
    refused(says(rest, &[part(&w, 1, PART, -1)]), StatusCode::UNPROCESSABLE_ENTITY).await;
    refused(says(rest, &[]), StatusCode::CONFLICT).await;
    refused(says(rest, &[part(&w, 1, PART, 0), part(&w, 1, PART, 0)]), StatusCode::CONFLICT).await;
    refused(says(rest, &[part(&w, 1, PART, 0), part(&w, 2, PART, 0)]), StatusCode::CONFLICT).await;
    refused(says(rest + 1, &[part(&w, 1, PART, 0)]), StatusCode::CONFLICT).await;
    let silent = w.ask("POST", &path, json!({ "amount_minor": rest, "parts": [part(&w, 1, PART, 0)], "reason": " " })).await;
    assert_eq!(silent.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", silent.body);

    // The amount changes between the question and the answer.
    let body = says(rest, &[part(&w, 1, PART, 1_613)]);
    sqlx::query("UPDATE billing.split SET amount_minor = 6000").execute(&w.pool).await.unwrap();
    refused(body.clone(), StatusCode::CONFLICT).await;
    sqlx::query("UPDATE billing.split SET amount_minor = 5000").execute(&w.pool).await.unwrap();

    let key = with_key(&w.app, &["billing.read", "billing.write"]).await.with("idempotency-key", A_NEW_KEY);
    for path in [path.clone(), address(&w, "rest/preview").await] {
        assert_eq!(key.send("POST", &path, Some(body.clone())).await.status, StatusCode::FORBIDDEN, "a key says nothing");
    }
    let reads = with_person(&w.app, &["billing.read"]).await.with("idempotency-key", A_NEW_KEY);
    assert_eq!(reads.send("POST", &path, Some(body.clone())).await.status, StatusCode::FORBIDDEN);
    assert_eq!((net(&w, 0).await, net(&w, 1).await), (0, 0));
    w.done("POST", &path, body).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_answers_in_the_same_moment_bill_it_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    ten_days(&w).await;
    let (rest, path) = (after(10), address(&w, "rest").await);
    let other = with_person(&w.app, &["billing.read", "billing.write"]).await.with("idempotency-key", A_NEW_KEY);
    let (one, two) =
        tokio::join!(w.ask("POST", &path, says(rest, &[part(&w, 1, PART, 0)])), other.send("POST", &path, Some(says(rest, &[part(&w, 1, PART, PART)]))));
    let mut both = [one.status, two.status];
    both.sort();
    assert_eq!(both, [StatusCode::CREATED, StatusCode::CONFLICT], "{} {}", one.body, two.body);
    assert_eq!(net(&w, 0).await + net(&w, 1).await, rest);
    w.sound().await;
}

/// Two people pay a fixed amount, and the days that are left cost less than what is left of both.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn several_amounts_take_what_the_days_cost_and_no_more(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    pays(&w, 1, 2_000, ago(5)).await;
    sqlx::query("UPDATE billing.split SET created_at = created_at - interval '1 hour'").execute(&w.pool).await.unwrap();
    pays(&w, 2, 8_000, ago(5)).await;
    there(&w, 0, on(20)).await;
    let rest = after(20);
    assert_eq!(asked(&w).await[0]["parts"].as_array().unwrap().len(), 2);
    assert_eq!(w.ask("POST", &address(&w, "rest").await, says(rest, &[part(&w, 1, 2_000, 0)])).await.status, StatusCode::CONFLICT, "one of the two is missing");
    let parts = [part(&w, 1, 2_000, 500), part(&w, 2, 8_000, 1_000)];
    let mut found = seen(&w, rest, &parts).await;
    found.sort();
    let mut theirs = vec![(w.accounts[1], 1_500), (w.accounts[2], rest - 1_500), (w.accounts[0], 0)];
    theirs.retain(|t| t.1 != 0 || found.iter().any(|f| f.0 == t.0));
    theirs.sort();
    assert!(rest - 1_500 < 7_000 && found == theirs, "{found:?} and not {theirs:?}");
    w.done("POST", &address(&w, "rest").await, says(rest, &parts)).await;
    assert_eq!((net(&w, 0).await, net(&w, 1).await, net(&w, 2).await), (0, 1_500, rest - 1_500));
    w.sound().await;
}

/// A company pays the part, as an employer does. It is asked about like anybody else, and pays only what was not on its bill there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_company_that_pays_a_part_is_asked_about_too(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let company: Uuid =
        sqlx::query_scalar("INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), 'Quayside Books') RETURNING id").fetch_one(&w.pool).await.unwrap();
    let account: Uuid =
        sqlx::query_scalar("INSERT INTO billing.account (id, company_id, club_id, currency) VALUES (gen_random_uuid(), $1, $2, 'USD') RETURNING id")
            .bind(company)
            .bind(w.club)
            .fetch_one(&w.pool)
            .await
            .unwrap();
    sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on) VALUES (gen_random_uuid(), $1, $2, $3, $4)")
        .bind(membership(&w, 0).await)
        .bind(account)
        .bind(PART)
        .bind(ago(5))
        .execute(&w.pool)
        .await
        .unwrap();
    there(&w, 0, on(10)).await;
    assert_eq!(asked(&w).await[0]["parts"], json!([{ "account_id": account, "payer": "Quayside Books", "of_minor": PART, "in_files_minor": null }]));
    let of_company = async || {
        sqlx::query_scalar::<_, i64>("SELECT coalesce(sum(total_minor), 0)::bigint FROM billing.invoice WHERE account_id = $1")
            .bind(account)
            .fetch_one(&w.pool)
            .await
            .unwrap()
    };
    billed(&w).await;
    assert_eq!((net(&w, 0).await, of_company().await, net(&w, 1).await), (0, 0, PRICE), "only the others are billed");
    let (rest, all) = (after(10), json!({ "account_id": account, "of_minor": PART, "billed_minor": PART }));
    w.done("POST", &address(&w, "rest").await, says(rest, &[all])).await;
    assert_eq!((net(&w, 0).await, of_company().await), (rest, 0), "its whole amount was on the bill there");
    w.sound().await;
}

/// A club that goes back leaves no question behind. When Harbor charges again, what is still open is asked, and nothing that was said
/// is asked twice.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_goes_back_is_asked_nothing(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    ten_days(&w).await;
    assert_eq!(asked(&w).await.len(), 1);
    common::charged_elsewhere(&w.pool, true).await;
    assert_eq!(asked(&w).await, Vec::<Value>::new());
    let (rest, parts) = (after(10), [part(&w, 1, PART, 1_613)]);
    let refused = w.ask("POST", &address(&w, "rest").await, says(rest, &parts)).await;
    assert!(refused.status.is_client_error(), "{}", refused.body);
    assert_eq!((net(&w, 0).await, net(&w, 1).await), (0, 0), "the other system bills it");
    common::charged_elsewhere(&w.pool, false).await;
    assert_eq!(asked(&w).await.len(), 1);
    w.done("POST", &address(&w, "rest").await, says(rest, &parts)).await;
    for elsewhere in [true, false] {
        common::charged_elsewhere(&w.pool, elsewhere).await;
        assert_eq!(asked(&w).await, Vec::<Value>::new());
    }
    assert_eq!((net(&w, 0).await, net(&w, 1).await), (rest - 3_387, 3_387));
    w.sound().await;
}

/// The days that were billed cost less afterwards. The amount still counts once with what was billed there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_later_correction_counts_what_was_said(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    ten_days(&w).await;
    let rest = after(10);
    w.done("POST", &address(&w, "rest").await, says(rest, &[part(&w, 1, PART, 1_613)])).await;
    change(&w, 0, on(21), What::Cancel { asked_on: on(1) }).await;
    billed(&w).await;
    let cost = between(11, 20);
    assert_eq!((of_plan(&w, 1).await, of_plan(&w, 0).await), (3_387, cost - 3_387));
    w.books_are_sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_year_that_is_paid_at_once_has_one_amount(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (id, began, plan) = (membership(&w, 0).await, ago(1), Uuid::now_v7());
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Yearly', 'yearly')").bind(plan).execute(&w.pool).await.unwrap();
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET plan_id = $2, starts_on = $3, billed_through = $4 WHERE id = $1")
        .bind(id)
        .bind(plan)
        .bind(began)
        .bind(month().0 - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE memberships.membership_price_line SET starts_on = $2, amount_minor = 120000 WHERE membership_id = $1")
        .bind(id)
        .bind(began)
        .execute(&w.pool)
        .await
        .unwrap();
    pays(&w, 1, 50_000, began).await;
    let found = asked(&w).await;
    let whole = (json!(true), json!(began), json!(began + Months::new(12) - Days::new(1)), json!(end_of(began)));
    assert_eq!((&found[0]["yearly"], &found[0]["period_from"], &found[0]["period_to"], &found[0]["billed_to"]), (&whole.0, &whole.1, &whole.2, &whole.3));
    billed(&w).await;
    assert_eq!((net(&w, 0).await, net(&w, 1).await), (0, PRICE));
    let days = (began + Months::new(12) - began).num_days();
    let rest = 120_000 - 120_000 * (month().0 - began).num_days() / days;
    w.done("POST", &address(&w, "rest").await, says(rest, &[part(&w, 1, 50_000, 4_000)])).await;
    assert_eq!((net(&w, 0).await, net(&w, 1).await), (rest - 46_000, PRICE + 46_000));
}

/// What these tests must not ask about: nobody was billed a part of the amount there, or it is no fixed amount.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_asked_when_no_amount_can_have_been_billed_there(pool: PgPool) {
    let app = app(pool);
    for name in ["began", "later", "percent", "whole"] {
        let w = club(app.clone(), name, &["good", "good"]).await;
        let id = membership(&w, 0).await;
        match name {
            "began" => {
                ten_days(&w).await;
                sqlx::query("UPDATE memberships.membership SET starts_on = $2 WHERE id = $1").bind(id).bind(on(11)).execute(&w.pool).await.unwrap();
            }
            "later" => {
                pays(&w, 1, PART, on(11)).await;
                there(&w, 0, on(10)).await;
            }
            "percent" => {
                sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, share_ppm, starts_on) VALUES (gen_random_uuid(), $1, $2, 400000, $3)")
                    .bind(id)
                    .bind(w.accounts[1])
                    .bind(ago(5))
                    .execute(&w.pool)
                    .await
                    .unwrap();
                there(&w, 0, on(10)).await;
            }
            _ => pays(&w, 1, PART, ago(5)).await,
        }
        assert_eq!(asked(&w).await, Vec::<Value>::new(), "{name}");
        billed(&w).await;
        let all = net(&w, 0).await + net(&w, 1).await;
        assert_eq!(all, PRICE + if name == "whole" { PRICE } else { after(10) }, "{name}");
        assert_eq!(listed(&w).await, [], "{name}");
        w.sound().await;
    }
}

/// Nobody has to answer when nobody is to be billed.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_rest_can_be_let_go_without_an_answer(pool: PgPool) {
    let app = app(pool);
    for (name, after_a_run) in [("a", false), ("b", true)] {
        let w = club(app.clone(), name, &["good", "good"]).await;
        ten_days(&w).await;
        if after_a_run {
            billed(&w).await;
        }
        w.done("POST", &address(&w, "let-go").await, json!({ "amount_minor": after(10), "reason": "On us" })).await;
        billed(&w).await;
        assert_eq!((net(&w, 0).await, net(&w, 1).await, asked(&w).await.len(), listed(&w).await), (0, PRICE, 0, vec![]));
        w.sound().await;
    }
}

/// Only what the files say beyond doubt is filled in.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_files_fill_in_what_one_bill_or_one_payment_says(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    ten_days(&w).await;
    let id = membership(&w, 0).await;
    let bill = async |amount: i64, last: NaiveDate, of: Option<Uuid>| {
        sqlx::query("INSERT INTO billing.old_invoice (id, account_id, membership_id, issued_on, period_from, period_to, amount_minor, open_minor) VALUES (gen_random_uuid(), $1, $2, $3, $3, $4, $5, $5)")
            .bind(w.accounts[1])
            .bind(of)
            .bind(month().0)
            .bind(last)
            .bind(amount)
            .execute(&w.pool)
            .await
            .unwrap();
    };
    let payment = async |amount: i64, back: i64, dispute: Option<&str>| {
        sqlx::query(
            "INSERT INTO billing.old_payment (id, account_id, membership_id, paid_on, period_from, period_to, kind, cause, result, amount_minor, refunded_minor, dispute)
             VALUES (gen_random_uuid(), $1, $2, $3, $3, $4, 'card', 'recurring', 'paid', $5, $6, $7)",
        )
        .bind(w.accounts[1])
        .bind(id)
        .bind(month().0)
        .bind(on(10))
        .bind(amount)
        .bind(back)
        .bind(dispute)
        .execute(&w.pool)
        .await
        .unwrap();
    };
    let clear = async || sqlx::raw_sql("DELETE FROM billing.old_payment; DELETE FROM billing.old_invoice").execute(&w.pool).await.unwrap();
    let filled = async || asked(&w).await[0]["parts"][0]["in_files_minor"].as_i64();

    assert_eq!(filled().await, None);
    bill(1_613, on(10), Some(id)).await;
    assert_eq!(filled().await, Some(1_613), "one bill, paid or not");
    payment(1_613, 0, None).await;
    assert_eq!(filled().await, Some(1_613), "and its payment");
    bill(1_613, on(10), Some(id)).await;
    assert_eq!(filled().await, None, "two bills");
    clear().await;
    payment(1_613, 0, None).await;
    assert_eq!(filled().await, Some(1_613), "one payment without a bill");
    bill(2_000, on(10), Some(id)).await;
    assert_eq!(filled().await, None, "the two disagree");
    for (back, dispute) in [(613, None), (0, Some("open"))] {
        clear().await;
        bill(1_613, on(10), Some(id)).await;
        payment(1_613, back, dispute).await;
        assert_eq!(filled().await, None, "{back} was given back, and the dispute is {dispute:?}");
    }
    for (amount, last, of) in [(1_613, on(9), Some(id)), (1_613, on(10), None), (PART + 1, on(10), Some(id))] {
        clear().await;
        bill(amount, last, of).await;
        assert_eq!(filled().await, None, "{amount} until {last} for {of:?}");
    }
}
