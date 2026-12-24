//! A membership is billed when it is sold: once, for the amount that was told, and by nobody again.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, days_in_month, month, world};
use chrono::{Datelike, Days, Months, NaiveDate};
use common::{Client, Reply, actor, app, with_person};
use harbor::billing::{first, runs};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
const FEE: i64 = 5_000;

fn today() -> NaiveDate {
    harbor::billing::settings::today("America/New_York")
}

/// What the rest of this month costs from today on, with the fee.
fn first_sum() -> i64 {
    PRICE - PRICE * i64::from(today().day() - 1) / days_in_month() + FEE
}

struct Desk {
    who: Client,
    plan: Uuid,
    person: Uuid,
}

impl Desk {
    async fn open(w: &World) -> Desk {
        let plan = sqlx::query_scalar("UPDATE catalog.plan SET joining_fee = $1 RETURNING id")
            .bind(json!({ "amount_minor": FEE, "currency": "USD" }))
            .fetch_one(&w.pool)
            .await
            .unwrap();
        let person = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
        let who = with_person(&w.app, &["people.read", "memberships.read", "memberships.sell", "memberships.write", "memberships.except"]).await;
        Desk { who, plan, person }
    }

    /// Sells a membership and gives it with what the payer was told they pay now.
    async fn sell(&self, w: &World, on: NaiveDate, more: Value) -> (Uuid, i64) {
        let mut body =
            json!({ "plan_id": self.plan, "club_id": w.club, "holder_id": self.person, "payer_id": self.person, "starts_on": on, "reason": "Walked in" });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let seen = self.post("/v1/memberships/preview", None, body.clone()).await;
        let next = serde_json::from_value::<Next>(seen.body["outlook"]["next_payment"].clone()).unwrap();
        let sold = self.post("/v1/memberships", None, body).await;
        assert_eq!(sold.status, StatusCode::CREATED, "{}", sold.body);
        let begins = on.max(today());
        let now = if (next.on.year(), next.on.month()) == (begins.year(), begins.month()) { next.amount_minor } else { 0 };
        (sold.body["id"].as_str().unwrap().parse().unwrap(), now)
    }

    async fn post(&self, path: &str, version: Option<i64>, body: Value) -> Reply {
        let mut c = Client { app: self.who.app.clone(), headers: self.who.headers.clone() }.with("idempotency-key", &Uuid::now_v7().to_string());
        if let Some(v) = version {
            c = c.with("if-match", &format!("\"{v}\""));
        }
        c.send("POST", path, Some(body)).await
    }
}

#[derive(serde::Deserialize)]
struct Next {
    on: NaiveDate,
    amount_minor: i64,
}

/// Bills it as the desk does. Gives the bill and what is open on it, or why not.
async fn at_desk(pool: &PgPool, id: Uuid, told: i64) -> Result<Option<(Uuid, i64)>, String> {
    let mut tx = pool.begin().await.unwrap();
    match first::bill(&mut tx, &actor(), id, told).await {
        Ok(made) => {
            tx.commit().await.unwrap();
            Ok(made.map(|i| (i.row.id, i.row.open_minor)))
        }
        Err(e) => Err(format!("{e:?}")),
    }
}

async fn run(w: &World, months_ahead: u32) {
    let id = w.looked_at(month().0 + Months::new(months_ahead), false).await;
    w.say_start(id).await;
    assert!(runs::bill(&w.app, id, None).await.unwrap());
    w.sound().await;
}

/// The bills it is on, credit notes not counted, and what it cost in all.
async fn cost(w: &World, id: Uuid) -> (i64, i64) {
    let sql = "SELECT count(DISTINCT i.id) FILTER (WHERE i.kind = 'invoice'), coalesce(sum(CASE WHEN i.kind = 'credit_note' THEN -l.net_minor ELSE l.net_minor END), 0)::bigint
        FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.membership_id = $1";
    sqlx::query_as(sql).bind(id).fetch_one(&w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn it_is_what_was_told_and_no_run_bills_it_again(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    assert_eq!(told, first_sum());
    let made = at_desk(&w.pool, id, told).await.unwrap().unwrap();
    assert_eq!(made.1, told);
    assert_eq!(at_desk(&w.pool, id, told).await.unwrap().unwrap().0, made.0, "a second call gives the same bill");
    w.sound().await;
    run(&w, 0).await;
    assert_eq!(cost(&w, id).await, (1, told));
    run(&w, 1).await;
    assert_eq!(cost(&w, id).await, (2, told + PRICE));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_calls_at_once_make_one_bill(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    let (one, two) = tokio::join!(at_desk(&w.pool, id, told), at_desk(&w.pool, id, told));
    assert_eq!(one.unwrap().unwrap(), two.unwrap().unwrap());
    assert_eq!(cost(&w, id).await, (1, told));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_that_goes_on_leaves_it_alone(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let going = w.started().await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    at_desk(&w.pool, id, told).await.unwrap().unwrap();
    assert!(runs::bill(&w.app, going, None).await.unwrap());
    w.sound().await;
    assert_eq!(cost(&w, id).await, (1, told));

    // Sold before the run looks, and billed at the desk before it bills.
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    let going = w.started().await;
    at_desk(&w.pool, id, told).await.unwrap().unwrap();
    assert!(runs::bill(&w.app, going, None).await.unwrap());
    w.sound().await;
    assert_eq!(cost(&w, id).await, (1, told));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_a_run_billed_it_the_desk_does_not(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    run(&w, 0).await;
    assert!(at_desk(&w.pool, id, told).await.unwrap_err().contains("has billed this membership already"));
    assert_eq!(cost(&w, id).await, (1, told));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_amount_than_told_bills_nothing(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    for wrong in [told - 1, told + 1, 0] {
        assert!(at_desk(&w.pool, id, wrong).await.unwrap_err().contains("Look at it again"));
    }
    assert_eq!((cost(&w, id).await, w.owes(0).await), ((0, 0), 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_is_used_and_the_rest_is_what_was_told(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let credit = async |minor: i64| {
        let path = format!("/v1/billing/accounts/{}/credit", w.accounts[0]);
        w.done("POST", &path, json!({ "amount_minor": minor, "reason": "Sorry" })).await;
    };
    credit(1_000).await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    assert_eq!(told, first_sum() - 1_000);
    assert_eq!(at_desk(&w.pool, id, told).await.unwrap().unwrap().1, told);
    assert_eq!((w.owes(0).await, w.credit(0).await), (told, 0));

    credit(first_sum() + 700).await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    assert_eq!(told, 0);
    assert_eq!(at_desk(&w.pool, id, 0).await.unwrap().unwrap().1, 0, "there is a bill, and nothing to pay on it");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_declined_card_leaves_the_bill_open(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    let desk = Desk::open(&w).await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    let (bill, _) = at_desk(&w.pool, id, told).await.unwrap().unwrap();
    let pay = json!({ "account_id": w.accounts[0], "invoice_id": bill, "amount_minor": told, "how": "stored" });
    let paid = w.ask("POST", "/v1/payments", pay).await;
    assert_ne!(paid.body["state"], "paid", "{}", paid.body);
    assert_eq!(at_desk(&w.pool, id, told).await.unwrap().unwrap(), (bill, told));
    assert_eq!((w.owes(0).await, w.provider_took().await), (told, 0));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn taken_back_the_same_day_all_of_it_comes_back(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    let (bill, _) = at_desk(&w.pool, id, told).await.unwrap().unwrap();
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "invoice_id": bill, "amount_minor": told, "how": "stored" })).await;
    assert_eq!((w.owes(0).await, w.provider_took().await), (0, told));
    let version = desk.who.get(&format!("/v1/memberships/{id}")).await.body["version"].as_i64();
    let back = desk.post(&format!("/v1/memberships/{id}/changes"), version, json!({ "kind": "cool_off", "reason": "Changed their mind" })).await;
    assert_eq!(back.status, StatusCode::CREATED, "{}", back.body);
    run(&w, 0).await;
    run(&w, 1).await;
    assert_eq!(cost(&w, id).await, (1, 0));
    assert_eq!(w.provider_took().await + w.owes(0).await - w.credit(0).await, PRICE * 2, "only the other membership");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_that_begins_next_month_is_billed_ahead_and_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let (id, told) = desk.sell(&w, month().1 + Days::new(1), json!({})).await;
    assert_eq!(told, PRICE + FEE);
    assert_eq!(at_desk(&w.pool, id, told).await.unwrap().unwrap().1, told);
    run(&w, 1).await;
    assert_eq!(cost(&w, id).await, (1, told));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_whom_another_system_charges_gets_no_bill(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let (id, told) = desk.sell(&w, today(), json!({})).await;
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    at_desk(&w.pool, id, told).await.unwrap_err();
    assert_eq!(cost(&w, id).await, (0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_company_gets_the_bill_for_its_part(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let (company, agreement) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO people.company (id, name) VALUES ($1, 'Gull Boatyard')").bind(company).execute(&w.pool).await.unwrap();
    sqlx::query("INSERT INTO people.company_employee (id, company_id, person_id, name) VALUES (gen_random_uuid(), $1, $2, 'Ada0 Mossa')")
        .bind(company)
        .bind(desk.person)
        .execute(&w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO people.company_agreement (id, company_id, name, who_qualifies, basis_points, starts_on) VALUES ($1, $2, 'Half', 'Staff', 5000, '2020-01-01')")
        .bind(agreement)
        .bind(company)
        .execute(&w.pool)
        .await
        .unwrap();
    let (id, told) = desk.sell(&w, today(), json!({ "agreement_id": agreement })).await;
    assert!(told > FEE && told < first_sum(), "{told}");
    assert_eq!(at_desk(&w.pool, id, told).await.unwrap().unwrap().1, told);
    assert_eq!(cost(&w, id).await, (2, first_sum()), "one bill for each of the two");
    run(&w, 0).await;
    assert_eq!(cost(&w, id).await, (2, first_sum()));
}
