//! The fee a plan asks for on joining: on the first bill, once, and back in full when the purchase is taken back.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, days_in_month, month, world};
use chrono::{Datelike, Days, Months, NaiveDate};
use common::club::Club;
use common::{Browser, Client, Reply, actor, app, with_key, with_person};
use harbor::billing::owed::{Since, owed};
use harbor::billing::runs;
use harbor::memberships::changes::{NewChange, Wanted, make_at};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
const FEE: i64 = 5_000;

struct Desk {
    who: Client,
    plan: Uuid,
    person: Uuid,
}

fn today() -> NaiveDate {
    harbor::billing::settings::today("America/New_York")
}

/// What the rest of this month costs from a day on.
fn rest(from: NaiveDate) -> i64 {
    rest_at(PRICE, from)
}

fn rest_at(price: i64, from: NaiveDate) -> i64 {
    price - price * i64::from(from.day() - 1) / days_in_month()
}

impl Desk {
    /// The plan of the club asks for a fee now.
    async fn open(w: &World) -> Desk {
        let plan: Uuid = sqlx::query_scalar("UPDATE catalog.plan SET joining_fee = $1 RETURNING id")
            .bind(json!({ "amount_minor": FEE, "currency": "USD" }))
            .fetch_one(&w.pool)
            .await
            .unwrap();
        let club = Club { app: w.app.clone(), pool: w.pool.clone(), desk: with_person(&w.app, &[]).await };
        club.price(&plan.to_string(), &[], PRICE, -400).await;
        let person = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
        let who = with_person(&w.app, &["people.read", "memberships.read", "memberships.sell", "memberships.write", "memberships.except"]).await;
        Desk { who, plan, person }
    }

    fn wanted(&self, w: &World, on: NaiveDate, more: Value) -> Value {
        let mut body =
            json!({ "plan_id": self.plan, "club_id": w.club, "holder_id": self.person, "payer_id": self.person, "starts_on": on, "reason": "Walked in" });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    }

    async fn sell(&self, w: &World, on: NaiveDate, more: Value) -> Uuid {
        let club = Club { app: w.app.clone(), pool: w.pool.clone(), desk: Client { app: w.app.clone(), headers: self.who.headers.clone() } };
        let r = club.sell(self.wanted(w, on, more)).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
        r.body["id"].as_str().unwrap().parse().unwrap()
    }

    async fn change(&self, id: Uuid, mut change: Value) {
        change["reason"] = json!("Asked at the desk");
        let version = self.who.get(&format!("/v1/memberships/{id}")).await.body["version"].as_i64();
        let r = post(&self.who, &format!("/v1/memberships/{id}/changes"), version, change).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    }
}

async fn post(who: &Client, path: &str, version: Option<i64>, body: Value) -> Reply {
    let mut c = Client { app: who.app.clone(), headers: who.headers.clone() }.with("idempotency-key", &Uuid::now_v7().to_string());
    if let Some(v) = version {
        c = c.with("if-match", &format!("\"{v}\""));
    }
    c.send("POST", path, Some(body)).await
}

/// Bills a month from its preview to the end.
async fn bill(w: &World, months_ahead: u32) -> Uuid {
    let run = w.looked_at(month().0 + Months::new(months_ahead.min(1)), false).await;
    if months_ahead > 1 {
        // Nobody can ask for such a month today. This stands for a run that comes that much later.
        let first = month().0 + Months::new(months_ahead);
        sqlx::query("DELETE FROM billing.run_item WHERE run_id = $1").bind(run).execute(&w.pool).await.unwrap();
        let sql = "UPDATE billing.run SET state = 'previewing', period_start = $2, period_end = $3 WHERE id = $1";
        sqlx::query(sql).bind(run).bind(first).bind(first + Months::new(1) - Days::new(1)).execute(&w.pool).await.unwrap();
        runs::preview(&w.app, run).await.unwrap();
    }
    w.say_start(run).await;
    assert!(runs::bill(&w.app, run, None).await.unwrap());
    w.sound().await;
    run
}

/// Every line for a membership on a bill or a credit note, as the payer reads it.
async fn lines(w: &World, id: Uuid) -> Vec<(String, i64)> {
    let sql = "SELECT l.description, CASE WHEN i.kind = 'credit_note' THEN -l.net_minor ELSE l.net_minor END
        FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.membership_id = $1 ORDER BY i.created_at, l.position";
    sqlx::query_as(sql).bind(id).fetch_all(&w.pool).await.unwrap()
}

/// What the payer paid, less what is theirs again, with what they still owe.
async fn paid_for(w: &World) -> i64 {
    let taken: i64 = sqlx::query_scalar("SELECT coalesce(sum(taken_minor), 0)::bigint FROM billing.payment WHERE account_id = $1 AND state = 'paid'")
        .bind(w.accounts[0])
        .fetch_one(&w.pool)
        .await
        .unwrap();
    taken + w.owes(0).await - w.credit(0).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn it_is_on_the_first_bill_and_on_no_other(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let seen = post(&desk.who, "/v1/memberships/preview", None, desk.wanted(&w, today(), json!({}))).await.body;
    assert_eq!(seen["joining_fee"], json!({ "amount_minor": FEE, "currency": "USD", "paid_by": "Ada0 Mossa", "left_out": false }));
    let next = &seen["outlook"]["next_payment"];
    assert_eq!(next["amount_minor"], json!(rest(today()) + FEE), "{next}");
    assert!(next["parts"].as_array().unwrap().iter().any(|p| (p["text"].as_str(), p["amount_minor"].as_i64()) == (Some("Joining fee"), Some(FEE))), "{next}");

    let id = desk.sell(&w, today(), json!({})).await;
    let run = bill(&w, 0).await;
    let first = [("One Club".to_string(), rest(today())), ("One Club, joining fee".to_string(), FEE)];
    assert_eq!(lines(&w, id).await, first, "what the preview said");
    let found = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!(found["listed"], json!([]));

    // Another plan that asks for one too is no second joining.
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence, people_covered, joining_fee) SELECT gen_random_uuid(), 'All Clubs', 'monthly', 1, joining_fee FROM catalog.plan")
        .execute(&w.pool)
        .await
        .unwrap();
    let other: Uuid = sqlx::query_scalar("SELECT id FROM catalog.plan WHERE name = 'All Clubs'").fetch_one(&w.pool).await.unwrap();
    let on = month().1 + Days::new(1);
    let club = Club { app: w.app.clone(), pool: w.pool.clone(), desk: with_person(&w.app, &[]).await };
    club.price(&other.to_string(), &[], 15_900, -1).await;
    desk.change(id, json!({ "kind": "change_plan", "plan_id": other, "price_minor": 15_900, "price_reason": "staff_override", "on": on, "waive": true })).await;
    bill(&w, 1).await;
    bill(&w, 0).await;
    let all = lines(&w, id).await;
    assert_eq!(all.len(), 3, "{all:?}");
    assert_eq!(all[2], ("All Clubs".to_string(), 15_900));
    assert_eq!(paid_for(&w).await, PRICE * 2 + rest(today()) + FEE + 15_900);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_takes_the_purchase_back_gets_all_of_it_back_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let id = desk.sell(&w, today(), json!({})).await;
    bill(&w, 0).await;
    assert_eq!(paid_for(&w).await, PRICE + rest(today()) + FEE);
    desk.change(id, json!({ "kind": "cool_off" })).await;
    let run = bill(&w, 1).await;
    assert_eq!(paid_for(&w).await, PRICE * 2, "only the other membership");
    assert_eq!(lines(&w, id).await.iter().map(|l| l.1).sum::<i64>(), 0);
    bill(&w, 1).await;
    assert_eq!(paid_for(&w).await, PRICE * 2, "and not twice");
    assert_eq!(w.get(&format!("/v1/billing/runs/{run}/check")).await["listed"], json!([]));
}

/// The plan has no tax, and its fee has 8 percent.
async fn fee_with_tax(w: &World) {
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 80_000, "starts_on": "2020-01-01" } })).await;
    sqlx::query("UPDATE billing.club_settings SET fee_tax = 'sales' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE catalog.plan SET joining_fee_tax = 'fees'").execute(&w.pool).await.unwrap();
}

/// Says what this membership owes once. Harbor itself never writes this again after the sale.
async fn charges(w: &World, id: Uuid, all: &Value) {
    sqlx::raw_sql("ALTER TABLE memberships.membership_start DISABLE TRIGGER USER").execute(&w.pool).await.unwrap();
    let sql = "UPDATE memberships.membership_start SET life = jsonb_set(life, '{charges}', $2) WHERE membership_id = $1";
    assert_eq!(sqlx::query(sql).bind(id).bind(all).execute(&w.pool).await.unwrap().rows_affected(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn it_comes_back_too_when_it_was_billed_late(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    // The first run is so late that it leaves out the first days.
    let late = desk.sell(&w, today(), json!({})).await;
    // This one had its days billed without the fee.
    let alone = desk.sell(&w, today(), json!({})).await;
    let sql = "SELECT life -> 'charges' FROM memberships.membership_start WHERE membership_id = $1";
    let fee: Value = sqlx::query_scalar(sql).bind(alone).fetch_one(&w.pool).await.unwrap();
    charges(&w, alone, &json!([])).await;
    bill(&w, 2).await;
    assert_eq!(lines(&w, late).await.iter().filter(|l| l.1 == FEE).count(), 1);
    assert!(lines(&w, alone).await.iter().all(|l| l.1 != FEE));
    charges(&w, alone, &fee).await;
    bill(&w, 2).await;
    assert_eq!(lines(&w, alone).await.iter().filter(|l| l.1 == FEE).count(), 1);
    for id in [late, alone] {
        desk.change(id, json!({ "kind": "cool_off" })).await;
    }
    bill(&w, 3).await;
    for id in [late, alone] {
        assert_eq!(lines(&w, id).await.iter().map(|l| l.1).sum::<i64>(), 0);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_that_nothing_gives_back_is_listed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let id = desk.sell(&w, today(), json!({})).await;
    let run = bill(&w, 0).await;
    let sql = "ALTER TABLE billing.invoice_line DISABLE TRIGGER USER;
        UPDATE billing.invoice_line SET billed_days_id = NULL WHERE once_key LIKE 'once:%';
        ALTER TABLE billing.invoice_line ENABLE TRIGGER USER";
    sqlx::raw_sql(sql).execute(&w.pool).await.unwrap();
    desk.change(id, json!({ "kind": "cool_off" })).await;
    bill(&w, 1).await;
    let found = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    let listed = found["listed"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    let row = &listed[0];
    assert_eq!((&row["membership_id"], &row["reason"], &row["amount_minor"]), (&json!(id), &json!("cost_changed"), &json!(-FEE)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_plan_is_never_taxed_like_the_fee(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    fee_with_tax(&w).await;
    // The first days are free, so the fee is the only line there is for them.
    let approver: Uuid = sqlx::query_scalar("SELECT id FROM platform.staff_user LIMIT 1").fetch_one(&w.pool).await.unwrap();
    let id = desk.sell(&w, today(), json!({ "price_minor": 0, "price_reason": "complimentary", "approved_by": approver })).await;
    bill(&w, 0).await;
    let with_tax = FEE + FEE * 8 / 100;
    assert_eq!(paid_for(&w).await, PRICE + with_tax);
    desk.change(id, json!({ "kind": "cool_off" })).await;
    bill(&w, 1).await;
    assert_eq!(paid_for(&w).await, PRICE * 2);
    // It was taken back by mistake, and then it gets a price.
    let sql = "UPDATE memberships.membership_change SET state = 'undone', undone_at = now(), undone_by = made_by WHERE membership_id = $1";
    sqlx::query(sql).bind(id).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE memberships.membership SET state = 'active', ends_on = NULL WHERE id = $1").bind(id).execute(&w.pool).await.unwrap();
    bill(&w, 1).await;
    assert_eq!(paid_for(&w).await, PRICE * 2 + with_tax);
    desk.change(id, json!({ "kind": "price", "price_minor": 1_000, "price_reason": "staff_override", "on": today(), "waive": true })).await;
    bill(&w, 1).await;
    assert_eq!(paid_for(&w).await, PRICE * 2 + with_tax + rest_at(1_000, today()) + 1_000);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_correction_of_the_days_leaves_the_fee_alone(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let id = desk.sell(&w, today(), json!({})).await;
    bill(&w, 0).await;
    let less = json!({ "kind": "price", "price_minor": 1_000, "price_reason": "staff_override", "on": today(), "waive": true });
    desk.change(id, less).await;
    bill(&w, 1).await;
    let all = lines(&w, id).await;
    assert_eq!(all.iter().map(|l| l.1).sum::<i64>(), rest_at(1_000, today()) + FEE + 1_000, "{all:?}");
    assert_eq!(paid_for(&w).await, PRICE * 2 + rest_at(1_000, today()) + FEE + 1_000);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn it_has_its_own_tax_and_that_comes_back_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    fee_with_tax(&w).await;
    let seen = post(&desk.who, "/v1/memberships/preview", None, desk.wanted(&w, today(), json!({}))).await.body;
    assert_eq!(seen["outlook"]["next_payment"]["amount_minor"], json!(rest(today()) + FEE + FEE * 8 / 100));
    let id = desk.sell(&w, today(), json!({})).await;
    // The club sees it another way later. What was sold stays as it was.
    sqlx::query("UPDATE catalog.plan SET joining_fee_tax = 'plan', joining_fee = NULL").execute(&w.pool).await.unwrap();
    bill(&w, 0).await;
    assert_eq!(paid_for(&w).await, PRICE + rest(today()) + FEE + FEE * 8 / 100);
    desk.change(id, json!({ "kind": "cool_off" })).await;
    bill(&w, 1).await;
    assert_eq!(paid_for(&w).await, PRICE * 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_never_begins_owes_none_and_whoever_left_does(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let never = desk.sell(&w, today() + Days::new(3), json!({})).await;
    desk.change(never, json!({ "kind": "cool_off" })).await;
    let left = desk.sell(&w, today(), json!({})).await;
    desk.change(left, json!({ "kind": "cancel", "last_day": today() + Days::new(1), "waive": true })).await;
    // Long after both of them, when nobody billed the club in between.
    let late = month().0 + Months::new(4);
    let found = owed(&mut w.pool.acquire().await.unwrap(), w.club, late, Since::LastBilled, Some(&[never, left])).await.unwrap();
    assert_eq!(found.iter().map(|o| (o.membership_id, o.amount())).collect::<Vec<_>>(), [(left, FEE)]);
    bill(&w, 0).await;
    bill(&w, 1).await;
    assert_eq!(lines(&w, never).await, []);
    assert_eq!(lines(&w, left).await.iter().filter(|l| l.1 == FEE).count(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn it_is_asked_for_only_as_it_was_shown(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let look = async || post(&desk.who, "/v1/memberships/preview", None, desk.wanted(&w, today(), json!({}))).await.body;
    let sold = async |seen: &Value, fee: &Value| {
        let shown = json!({ "shown": seen["plan_price"], "shown_joining_fee": fee });
        post(&desk.who, "/v1/memberships", None, desk.wanted(&w, today(), shown)).await
    };
    let seen = look().await;
    let blind = sold(&seen, &Value::Null).await;
    assert_eq!((blind.status.as_u16(), &blind.body["field"]), (422, &json!("shown_joining_fee")), "{}", blind.body);
    sqlx::query("UPDATE catalog.plan SET joining_fee = $1").bind(json!({ "amount_minor": 7_500, "currency": "USD" })).execute(&w.pool).await.unwrap();
    let late = sold(&seen, &seen["joining_fee"]["amount_minor"]).await;
    assert_eq!((late.status.as_u16(), &late.body["type"]), (409, &json!("price_changed")), "{}", late.body);
    assert!(late.body["detail"].as_str().unwrap().contains("75.00 USD"), "{}", late.body);
    let seen = look().await;
    let r = sold(&seen, &seen["joining_fee"]["amount_minor"]).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn leaving_it_out_takes_a_person_with_the_right_and_a_reason(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let without = |why: &str| desk.wanted(&w, today(), json!({ "leave_out_joining_fee": why }));
    let rights = ["people.read", "memberships.read", "memberships.sell", "memberships.write"];
    for who in [with_person(&w.app, &rights).await, with_key(&w.app, &[&rights[..], &["memberships.except"]].concat()).await] {
        for path in ["/v1/memberships", "/v1/memberships/preview"] {
            let r = post(&who, path, None, without("A friend")).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}: {}", r.body);
        }
    }
    let r = post(&desk.who, "/v1/memberships", None, without(" ")).await;
    assert_eq!((r.status, r.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("leave_out_joining_fee")), "{}", r.body);

    let seen = post(&desk.who, "/v1/memberships/preview", None, without("A friend")).await.body;
    assert_eq!((&seen["joining_fee"]["left_out"], &seen["outlook"]["next_payment"]["amount_minor"]), (&json!(true), &json!(rest(today()))));
    let id = desk.sell(&w, today(), json!({ "leave_out_joining_fee": "A friend" })).await;
    bill(&w, 0).await;
    assert_eq!(lines(&w, id).await, [("One Club".to_string(), rest(today()))]);
    let noted: Value = sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'membership.joined' AND subject_id = $1")
        .bind(id)
        .fetch_one(&w.pool)
        .await
        .unwrap();
    assert_eq!(noted["says"], json!("Without the joining fee of 50.00 USD: A friend"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_person_pays_it_when_a_company_pays_part_of_the_price(pool: PgPool) {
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
    let with = json!({ "agreement_id": agreement });
    let seen = post(&desk.who, "/v1/memberships/preview", None, desk.wanted(&w, today(), with.clone())).await.body;
    let theirs = seen["company_minor"].as_i64().unwrap();
    assert!(theirs > 0, "{seen}");
    assert_eq!((seen["joining_fee"]["amount_minor"].as_i64(), seen["joining_fee"]["paid_by"].as_str()), (Some(FEE), Some("Ada0 Mossa")));
    let id = desk.sell(&w, today(), with).await;
    bill(&w, 0).await;
    bill(&w, 0).await;
    let sql = "SELECT l.once_key IS NOT DISTINCT FROM 'once:' || l.membership_id, l.net_minor FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
        JOIN billing.account a ON a.id = i.account_id WHERE l.membership_id = $1 AND (a.company_id IS NOT NULL) = $2 ORDER BY 1, 2";
    let on_bill = async |company: bool| -> Vec<(bool, i64)> { sqlx::query_as(sql).bind(id).bind(company).fetch_all(&w.pool).await.unwrap() };
    assert_eq!(on_bill(true).await, [(false, theirs)], "the company pays its part of the price and no fee");
    assert_eq!(on_bill(false).await, [(false, rest(today()) - theirs), (true, FEE)], "the person pays the rest, and the fee once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn while_another_system_bills_harbor_asks_for_none(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    let seen = post(&desk.who, "/v1/memberships/preview", None, desk.wanted(&w, today(), json!({}))).await.body;
    assert_eq!(seen["joining_fee"], Value::Null);
    assert!(seen["warnings"].to_string().contains("does not ask for the joining fee"), "{}", seen["warnings"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_published_plan_says_it_and_a_club_can_have_its_own(pool: PgPool) {
    let app = app(pool.clone());
    let (north, south) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'America/New_York', 'USD', 'US'), ($2, 'Tidewater South', 'Europe/Madrid', 'EUR', 'ES')")
        .bind(north)
        .bind(south)
        .execute(&pool)
        .await
        .unwrap();
    let ada = Browser::staff(&app, "ada@example.com", &[("Administrator", None)]).await;
    let ben = Browser::staff(&app, "ben@example.com", &[("Administrator", None)]).await;
    let ok = |r: Reply| {
        assert!(r.status.is_success(), "{} {}", r.status, r.body);
        r.body
    };
    let values = json!({ "name": "Solo", "billing_cadence": "monthly", "people_covered": 1, "coaching": true, "joining_fee": { "amount_minor": FEE, "currency": "USD" } });
    let id = ok(ada.post("/v1/content", json!({ "kind": "plan", "values": values })).await)["id"].as_str().unwrap().to_string();
    let path = format!("/v1/content/{id}");
    let version = async |path: &str| ok(ada.get(path).await)["draft"]["version"].as_i64();
    let problems = ok(ada.send("POST", &format!("{path}/check"), None, Some(json!({}))).await).to_string();
    assert!(problems.contains("Tidewater South uses EUR"), "{problems}");

    let own = json!({ "at_clubs": [{ "clubs": [south], "joining_fee": { "amount_minor": 3_000, "currency": "EUR" } }] });
    ok(ada.send("PATCH", &format!("{path}/draft"), version(&path).await, Some(json!({ "values": own }))).await);
    let mut paths = vec![path.clone()];
    for (club, currency) in [(north, "USD"), (south, "EUR")] {
        let price = json!({ "product": id, "clubs": [club], "amount": { "amount_minor": PRICE, "currency": currency } });
        let made = ok(ada.post("/v1/content", json!({ "kind": "price", "values": price, "goes_with": id })).await);
        paths.push(format!("/v1/content/{}", made["id"].as_str().unwrap()));
    }
    for one in &paths {
        ok(ben.send("POST", &format!("{one}/answer"), version(one).await, Some(json!({ "approved": true }))).await);
    }
    let release = ok(ada.get(&path).await)["draft"]["release"]["id"].as_str().unwrap().to_string();
    let release = format!("/v1/content/releases/{release}");
    let as_it_is = ok(ada.get(&release).await)["version"].as_i64();
    ok(ada.send("POST", &format!("{release}/publish"), as_it_is, None).await);
    let fees: Vec<(Option<i64>, bool)> =
        sqlx::query_as("SELECT catalog.joining_fee_at(p, c.id, c.currency), p.coaching FROM catalog.plan p, platform.club c ORDER BY c.name")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(fees, [(Some(FEE), true), (Some(3_000), true)]);
}

/// What waits for somebody to decide: whether it is the fee, and what it comes to.
async fn waiting(w: &World) -> Vec<(bool, i64)> {
    let found = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    found["months"].as_array().unwrap().iter().map(|m| (m["joining_fee"].as_bool().unwrap(), m["amount_minor"].as_i64().unwrap())).collect()
}

/// A run of this month is over and left the payer of this membership out.
async fn left_out(w: &World, id: Uuid) {
    let (first, last) = month();
    let run = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, started_at, finished_at, created_at, left_over, left_who)
         VALUES ($1, $2, $3, $4, 'done', '{}', $3, $3, $3, 1, ARRAY[$5]::uuid[])",
    )
    .bind(run)
    .bind(w.club)
    .bind(first)
    .bind(last)
    .bind(id)
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO billing.run_item (id, run_id, account_id, group_no, memberships, state, net_minor, tax_minor, total_minor, previous_minor, currency, how, lines, changes, odd, tries)
         VALUES (gen_random_uuid(), $1, $2, 1, ARRAY[$3::uuid], 'held', 0, 0, 0, 0, 'USD', 'card', '[]', '[]', '{}', 5)",
    )
    .bind(run)
    .bind(w.accounts[0])
    .bind(id)
    .execute(&w.pool)
    .await
    .unwrap();
}

/// A run left out the first month of a membership with a fee. One of the two is billed by hand, and nobody is billed for the other.
async fn decided_apart(pool: PgPool, fee_is_billed: bool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let id = desk.sell(&w, today(), json!({})).await;
    left_out(&w, id).await;
    let first = month().0;
    let left_over = "SELECT left_over::bigint FROM billing.run WHERE club_id = $1 ORDER BY created_at LIMIT 1";
    let amount = |fee: bool| if fee { FEE } else { rest(today()) };
    assert_eq!(waiting(&w).await, [(false, amount(false)), (true, FEE)]);

    let address = |act: &str| format!("/v1/billing/unbilled/{id}/{first}/{act}");
    let both = w.ask("POST", &address("bill"), json!({ "amount_minor": amount(false) + FEE })).await;
    assert_eq!(both.status, StatusCode::CONFLICT, "{}", both.body);
    let go = json!({ "amount_minor": amount(!fee_is_billed), "joining_fee": !fee_is_billed, "reason": "On us" });
    w.done("POST", &address("let-go"), go.clone()).await;
    assert_eq!(waiting(&w).await, [(fee_is_billed, amount(fee_is_billed))]);
    assert_eq!(w.number(left_over).await, 1, "the other one still waits");
    let bill_it = json!({ "amount_minor": amount(fee_is_billed), "joining_fee": fee_is_billed });
    w.done("POST", &address("bill"), bill_it.clone()).await;
    assert_eq!((waiting(&w).await, w.number(left_over).await), (vec![], 0));
    let name = if fee_is_billed { "One Club, joining fee" } else { "One Club" };
    let billed = (name.to_string(), amount(fee_is_billed));
    assert_eq!(lines(&w, id).await, std::slice::from_ref(&billed));
    for (act, body) in [("let-go", go), ("bill", bill_it)] {
        let again = w.ask("POST", &address(act), body).await;
        assert_eq!(again.status, StatusCode::CONFLICT, "{act}: {}", again.body);
    }

    // No run bills either of them again.
    bill(&w, 0).await;
    assert_eq!(lines(&w, id).await, std::slice::from_ref(&billed));
    bill(&w, 1).await;
    assert_eq!(lines(&w, id).await, [billed, ("One Club".to_string(), PRICE)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_month_is_billed_by_hand_without_the_fee(pool: PgPool) {
    decided_apart(pool, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_fee_is_billed_by_hand_without_the_month(pool: PgPool) {
    decided_apart(pool, true).await;
}

/// The fee is billed for a month and the days are not. Files that call these days paid are asked about all the same.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_that_was_billed_does_not_count_as_days_that_were(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let id = desk.sell(&w, today(), json!({})).await;
    left_out(&w, id).await;
    let (first, last) = month();
    let address = format!("/v1/billing/unbilled/{id}/{first}/bill");
    w.done("POST", &address, json!({ "amount_minor": FEE, "joining_fee": true })).await;
    let settled: bool = sqlx::query_scalar("SELECT billing.settled_to($1) >= $2").bind(id).bind(today()).fetch_one(&w.pool).await.unwrap();
    assert!(!settled, "only the fee is settled");

    sqlx::query("INSERT INTO billing.said_paid (id, membership_id, source, paid_to) VALUES (gen_random_uuid(), $1, 'files', $2)")
        .bind(id)
        .bind(last)
        .execute(&w.pool)
        .await
        .unwrap();
    let days = w.get(&format!("/v1/billing/said-paid?club_id={}", w.club)).await["days"].clone();
    assert_eq!((&days[0]["not_billed"], &days[0]["billed_too"], &days[0]["paid_to"]), (&json!(true), &json!(null), &json!(last)), "{days}");
    let month = json!({ "amount_minor": rest(today()) });
    let no = w.ask("POST", &address, month.clone()).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    assert_eq!(lines(&w, id).await, [("One Club, joining fee".to_string(), FEE)]);

    let harbor = json!({ "ids": [days[0]["id"]], "harbor_is_right": true, "reason": "Joined here" });
    w.done("POST", &format!("/v1/clubs/{}/billing/said-paid", w.club), harbor).await;
    w.done("POST", &address, month).await;
    assert_eq!(lines(&w, id).await, [("One Club, joining fee".to_string(), FEE), ("One Club".to_string(), rest(today()))]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_decided_twice(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let id = desk.sell(&w, today(), json!({})).await;
    let settle = async |change: Option<Uuid>| {
        sqlx::query(
            "INSERT INTO billing.missed_days (id, membership_id, change_id, club_id, first_day, last_day, settled_at, settled_by, how, reason)
             VALUES (gen_random_uuid(), $1, $2, $3, $4, $4, now(), '{}', 'let_go', 'On us')",
        )
        .bind(id)
        .bind(change)
        .bind(w.club)
        .bind(today())
        .execute(&w.pool)
        .await
        .is_ok()
    };
    assert!(settle(None).await && settle(Some(id)).await, "the days and the fee are two things");
    assert!(!settle(None).await && !settle(Some(id)).await, "each of them once");
}

/// Days that were given back and are owed again after the club went back, and a fee that a run left out, wait side by side.
async fn given_back_beside_the_fee(pool: PgPool, days_first: bool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let id = desk.sell(&w, today(), json!({})).await;
    let fee: Value =
        sqlx::query_scalar("SELECT life -> 'charges' FROM memberships.membership_start WHERE membership_id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    charges(&w, id, &json!([])).await;
    bill(&w, 0).await;
    charges(&w, id, &fee).await;
    left_out(&w, id).await;
    let listed = "INSERT INTO billing.missed_days (id, membership_id, club_id, first_day, last_day, given_back)
         SELECT gen_random_uuid(), membership_id, club_id, first_day, last_day, id FROM billing.billed_days WHERE membership_id = $1";
    assert_eq!(sqlx::query(listed).bind(id).execute(&w.pool).await.unwrap().rows_affected(), 1);
    sqlx::query("UPDATE memberships.membership SET given_back_at = clock_timestamp() WHERE id = $1").bind(id).execute(&w.pool).await.unwrap();
    let days = rest(today());
    assert_eq!(waiting(&w).await, [(false, days), (true, FEE)]);

    let address = |act: &str| format!("/v1/billing/unbilled/{id}/{}/{act}", month().0);
    let refused = w.ask("POST", &address("bill"), json!({ "amount_minor": days })).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert!(refused.body["detail"].as_str().unwrap().contains("owed again"), "{}", refused.body);
    let let_go = async || drop(w.done("POST", &address("let-go"), json!({ "amount_minor": days, "reason": "Billed in the old system" })).await);
    let bill_fee = async || drop(w.done("POST", &address("bill"), json!({ "amount_minor": FEE, "joining_fee": true })).await);
    if days_first {
        let_go().await;
        assert_eq!(waiting(&w).await, [(true, FEE)]);
        bill_fee().await;
    } else {
        bill_fee().await;
        assert_eq!(waiting(&w).await, [(false, days)]);
        let_go().await;
    }
    assert_eq!(waiting(&w).await, []);
    assert_eq!(lines(&w, id).await, [("One Club".to_string(), days), ("One Club, joining fee".to_string(), FEE)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_given_back_are_decided_before_the_fee(pool: PgPool) {
    given_back_beside_the_fee(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_fee_is_decided_before_days_given_back(pool: PgPool) {
    given_back_beside_the_fee(pool, false).await;
}

/// The member pays a fixed amount of the month and somebody else the rest. The month comes in two bills, the first with the fee.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_fee_is_no_part_of_a_fixed_amount(pool: PgPool) {
    const FIXED: i64 = 6_000;
    let w = world(app(pool), &["good", "good"]).await;
    let desk = Desk::open(&w).await;
    let first = month().0 + Months::new(1);
    let id = desk.sell(&w, first, json!({})).await;
    for (account, fixed) in [(w.accounts[0], Some(FIXED)), (w.accounts[1], None)] {
        let split = "INSERT INTO billing.split (id, membership_id, account_id, amount_minor, share_ppm, rest, starts_on) VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6)";
        let q = sqlx::query(split).bind(id).bind(account).bind(fixed).bind(fixed.is_none().then_some(1_000_000));
        q.bind(fixed.is_none()).bind(first).execute(&w.pool).await.unwrap();
    }
    let paid = async |account: usize, from: NaiveDate| {
        let sql = "SELECT coalesce(sum(l.net_minor), 0)::bigint FROM billing.billed_days d JOIN billing.invoice_line l ON l.billed_days_id = d.id JOIN billing.invoice i ON i.id = l.invoice_id
             WHERE d.membership_id = $1 AND i.account_id = $2 AND d.first_day >= $3 AND d.first_day < $3 + interval '1 month'";
        sqlx::query_scalar::<_, i64>(sql).bind(id).bind(w.accounts[account]).bind(from).fetch_one(&w.pool).await.unwrap()
    };
    // The desk is asked once the membership has begun.
    let asked = async |day: u64, change: Wanted| {
        let ask = NewChange { on: None, reason: "Asked at the desk".into(), reason_id: None, waive: true, change };
        let mut tx = w.pool.begin().await.unwrap();
        make_at(&mut tx, &actor(), id, &ask, (first + Days::new(day)).and_hms_opt(17, 0, 0).unwrap().and_utc()).await.unwrap();
        tx.commit().await.unwrap();
    };
    asked(1, Wanted::Cancel { last_day: Some(first + Days::new(9)) }).await;
    bill(&w, 1).await;
    let length = i64::from((first + Months::new(1) - Days::new(1)).day());
    assert_eq!((paid(0, first).await, paid(1, first).await), (PRICE * 10 / length + FEE, 0));
    asked(2, Wanted::Extend { ends_on: None }).await;
    bill(&w, 2).await;
    assert_eq!((paid(0, first).await, paid(1, first).await), (FIXED + FEE, PRICE - FIXED), "the second bill takes what is left of the fixed amount");
    let second = first + Months::new(1);
    assert_eq!((paid(0, second).await, paid(1, second).await), (FIXED, PRICE - FIXED), "and the next month has its own");
}

/// One look at a month settles the days and the fee of the same membership together, each with the amount that was seen.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_days_and_the_fee_are_billed_at_once_with_others(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let desk = Desk::open(&w).await;
    let id = desk.sell(&w, today(), json!({})).await;
    left_out(&w, id).await;
    let (first, days) = (month().0, rest(today()));
    let page = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let is = json!([{ "month": first, "count": 1, "amount_minor": days + FEE, "ended": 0, "ended_minor": 0 }]);
    assert_eq!((&page["count"], &page["in_months"]), (&json!(2), &is), "two things to decide about one membership");

    let id_text = id.to_string();
    let set = |days: i64, fee: i64| json!({ "club_id": w.club, "month": first, "amounts": { &id_text: days }, "joining_fees": { &id_text: fee } });
    let ask = async |body: Value| {
        let r = post(&w.desk, "/v1/bulk/unbilled.bill", None, body).await;
        assert!(r.status.is_success(), "{}", r.body);
        r.body
    };
    let wrong = ask(json!({ "select": { "ids": [id] }, "set": set(days, FEE - 1), "dry_run": true })).await;
    assert_eq!((&wrong["can"], &wrong["cannot"][0]["key"]), (&json!(0), &json!("changed")), "{wrong}");
    let look = ask(json!({ "select": { "ids": [id] }, "set": set(days, FEE), "dry_run": true })).await;
    assert_eq!(look["can"], json!(1), "{look}");
    ask(json!({ "select": { "ids": [id] }, "set": set(days, FEE), "mark": look["mark"] })).await;
    assert_eq!(waiting(&w).await, []);
    assert_eq!(lines(&w, id).await, [("One Club".to_string(), days), ("One Club, joining fee".to_string(), FEE)]);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 2);
    w.sound().await;
}
