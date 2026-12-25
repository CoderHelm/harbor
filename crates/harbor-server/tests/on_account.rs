//! What is bought on account at the desk comes on the next bill of whoever pays, once, and is posted once.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{EVERYTHING, World, club, send, world};
use common::desk::{ALLOWED, id, owe, person, shop};
use common::{Client, Reply, app, program, with_person};
use harbor::billing::{payments, runs, stops};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
/// Goggles at 20.00 with 8 percent on top.
const GOGGLES: i64 = 2_160;

/// The shop of a club, and somebody at its desk.
struct Shop<'a> {
    w: &'a World,
    clerk: Client,
    desk: Uuid,
    goggles: Uuid,
}

async fn opened(w: &World) -> Shop<'_> {
    let clerk = with_person(&w.app, &[ALLOWED, EVERYTHING].concat()).await;
    let ways = clerk.send("PUT", "/v1/desk/pay-methods", Some(json!({ "club_id": w.club, "methods": ["cash", "on_account", "check"] }))).await;
    assert_eq!(ways.status, 200, "{}", ways.body);
    let desk = id(&made(send(&clerk, "POST", "/v1/access/points", json!({ "club_id": w.club, "name": "Front desk", "kind": "desk" }), None).await));
    let sold_as = shop(&w.pool, 80_000).await;
    let it = json!({ "club_id": w.club, "name": "Goggles", "barcodes": [], "price_minor": 2_000, "product_id": sold_as, "counted": true, "on_hand": 50 });
    let goggles = id(&made(send(&clerk, "POST", "/v1/stock", it, None).await));
    Shop { w, clerk, desk, goggles }
}

fn made(r: Reply) -> Value {
    assert_eq!(r.status, 201, "{}", r.body);
    r.body
}

fn on_account(payer: Uuid, amount: i64) -> Value {
    json!([{ "method": "on_account", "amount_minor": amount, "payer_id": payer }])
}

impl Shop<'_> {
    async fn holder(&self, n: usize) -> Uuid {
        sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(self.w.accounts[n]).fetch_one(&self.w.pool).await.unwrap()
    }
    async fn asks(&self, who: Uuid, many: i64, payments: Value) -> Reply {
        let line = json!({ "item_id": self.goggles, "quantity": many, "unit_minor": 2_000 });
        send(
            &self.clerk,
            "POST",
            "/v1/desk/sales",
            json!({ "club_id": self.w.club, "point_id": self.desk, "person_id": who, "lines": [line], "payments": payments }),
            None,
        )
        .await
    }
    /// So many of them for the holder of the n-th account, on that account.
    async fn sells(&self, n: usize, many: i64) -> Value {
        let who = self.holder(n).await;
        made(self.asks(who, many, on_account(who, GOGGLES * many)).await)
    }
    async fn takes_back(&self, sale: &Value, many: i64) -> Reply {
        let line = json!({ "line_id": sale["lines"][0]["id"], "quantity": many, "to_shelf": true });
        let payer = sale["payments"][0]["payer_id"].as_str().unwrap().parse().unwrap();
        let body = json!({ "point_id": self.desk, "reason": "Too small", "lines": [line], "payments": on_account(payer, GOGGLES * many) });
        send(&self.clerk, "POST", &format!("/v1/desk/sales/{}/returns", id(sale)), body, None).await
    }
    async fn pays_check(&self, n: usize, amount: i64) {
        let pays = json!([{ "method": "check", "amount_minor": amount, "reference": "1042" }]);
        let body = json!({ "club_id": self.w.club, "point_id": self.desk, "person_id": self.holder(n).await, "payments": pays });
        made(send(&self.clerk, "POST", "/v1/desk/payments", body, None).await);
    }
}

/// What this club has on an account of its books.
async fn on(w: &World, code: &str) -> i64 {
    sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE club_id = $1 AND ledger_code = $2")
        .bind(w.club)
        .bind(code)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

/// Every line from the desk on the bills and credit notes of the club: the kind, the words, before tax, tax and what is behind it.
async fn from_desk(w: &World) -> Vec<(String, String, i64, i64, String)> {
    sqlx::query_as(
        "SELECT i.kind, l.description, l.net_minor, l.tax_minor, l.detail FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
         WHERE i.club_id = $1 AND l.once_key LIKE 'sale%' ORDER BY i.id, l.position",
    )
    .bind(w.club)
    .fetch_all(&w.pool)
    .await
    .unwrap()
}

async fn sums(w: &World) -> Vec<(String, i64, i64)> {
    from_desk(w).await.into_iter().map(|l| (l.0, l.2, l.3)).collect()
}

fn bill(net: i64, tax: i64) -> (String, i64, i64) {
    ("invoice".into(), net, tax)
}
fn off(net: i64, tax: i64) -> (String, i64, i64) {
    ("credit_note".into(), net, tax)
}

async fn overdue(w: &World, n: usize) -> i64 {
    sqlx::query_scalar("SELECT billing.overdue($1, current_date + 400)").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn it_is_billed_once_and_posted_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let s = opened(&w).await;
    s.sells(0, 2).await;
    assert_eq!((w.owes(0).await, overdue(&w, 0).await), (GOGGLES * 2, 0), "it is owed, and not late before there is a bill");
    assert_eq!((on(&w, "desk_sales").await, on(&w, "tax").await), (-4_000, -320));

    let run = w.looked(false).await;
    let shown = w.get(&format!("/v1/billing/runs/{run}")).await;
    assert_eq!(shown["total_minor"], PRICE * 2 + GOGGLES * 2, "{shown}");
    assert_eq!(shown["by_change"], json!([{ "key": "desk", "count": 1, "amount_minor": 4_000 }]), "{shown}");
    w.say_start(run).await;
    assert!(runs::bill(&program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    let lines = from_desk(&w).await;
    assert_eq!((lines.len(), lines[0].1.as_str(), lines[0].2, lines[0].3), (1, "2 x Goggles", 4_000, 320), "{lines:?}");
    assert!(lines[0].4.starts_with("Bought at the desk on "), "{lines:?}");
    assert_eq!((on(&w, "desk_sales").await, on(&w, "tax").await), (-4_000, -320), "the bill posts nothing for it");
    assert_eq!((on(&w, "income").await, w.owes(0).await, w.provider_took().await), (-PRICE * 2, 0, PRICE * 2 + GOGGLES * 2));
    let rate: (String, i32, i64) =
        sqlx::query_as("SELECT name, rate_ppm, tax_minor FROM billing.invoice_tax WHERE tax_minor > 0").fetch_one(&w.pool).await.unwrap();
    assert_eq!(rate, ("State".into(), 80_000, 320), "the bill shows the tax it was sold with");

    w.billed().await;
    w.sound().await;
    assert_eq!((sums(&w).await, w.provider_took().await), (vec![bill(4_000, 320)], PRICE * 2 + GOGGLES * 2));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_moves_no_money_in_the_books_for_it(pool: PgPool) {
    // Nobody has a way to pay, so nothing but the bill happens.
    let w = world(app(pool), &[""]).await;
    let s = opened(&w).await;
    w.billed().await;
    s.sells(0, 1).await;
    let books = "SELECT ledger_code || ' ' || sum(amount_minor) FROM billing.ledger_entry WHERE club_id = $1 GROUP BY ledger_code ORDER BY 1";
    let (before, owed) = (w.text(books).await, w.owes(0).await);
    w.billed().await;
    assert_eq!((w.text(books).await, w.owes(0).await), (before, owed));
    assert_eq!(sums(&w).await, [bill(2_000, 160)]);
    assert_eq!(overdue(&w, 0).await, owed, "with a bill it can be late");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_paid_before_is_not_billed_again(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    for _ in 0..3 {
        s.sells(0, 1).await;
    }
    // The first and a half.
    s.pays_check(0, GOGGLES + GOGGLES / 2).await;
    w.billed().await;
    w.sound().await;
    assert_eq!(sums(&w).await, [bill(1_000, 80), bill(2_000, 160)]);
    assert!(from_desk(&w).await[0].4.ends_with(", 10.80 USD of 21.60 USD"), "{:?}", from_desk(&w).await);
    assert_eq!((w.owes(0).await, w.provider_took().await), (0, PRICE + GOGGLES + GOGGLES / 2));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_balance_from_before_stays_a_balance(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    owe(&w.pool, w.accounts[0], 5_000).await;
    s.sells(0, 1).await;
    assert_eq!(overdue(&w, 0).await, 5_000);
    w.billed().await;
    assert_eq!(sums(&w).await, [bill(2_000, 160)]);
    assert_eq!((w.owes(0).await, w.provider_took().await), (5_000, PRICE + GOGGLES));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn where_another_system_charges_nothing_goes_on_an_account(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    let who = s.holder(0).await;
    s.sells(0, 1).await;
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    let r = s.asks(who, 1, on_account(who, GOGGLES)).await;
    assert_eq!((r.status.as_u16(), w.owes(0).await), (409, GOGGLES), "{}", r.body);
    assert!(r.body.to_string().contains(payments::NOT_OURS), "{}", r.body);
    let check = json!([{ "method": "check", "amount_minor": GOGGLES, "reference": "1042" }]);
    made(s.asks(who, 1, check).await);
    let run = w.looked(false).await;
    assert_eq!(w.number("SELECT count(*) FROM billing.run_item i, jsonb_array_elements(i.lines) l JOIN billing.run r ON r.club_id = $1 WHERE i.run_id = r.id AND l ->> 'sale_payment_id' IS NOT NULL").await, 0, "{run}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_return_before_the_bill_is_not_on_it(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let s = opened(&w).await;
    let (some, all) = (s.sells(0, 3).await, s.sells(1, 1).await);
    made(s.takes_back(&some, 1).await);
    made(s.takes_back(&all, 1).await);
    w.billed().await;
    w.sound().await;
    assert_eq!(sums(&w).await, [bill(4_000, 320)]);
    assert_eq!((w.owes(0).await, w.owes(1).await, w.provider_took().await), (0, 0, PRICE * 2 + GOGGLES * 2));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_return_after_the_bill_is_a_credit_on_it(pool: PgPool) {
    let w = world(app(pool), &["good", ""]).await;
    let s = opened(&w).await;
    let (paid, open) = (s.sells(0, 3).await, s.sells(1, 3).await);
    w.billed().await;
    for (n, sale) in [(0, &paid), (1, &open)] {
        let (owed, credit) = (w.owes(n).await, w.credit(n).await);
        made(s.takes_back(sale, 1).await);
        let less = (owed - w.owes(n).await, credit - w.credit(n).await);
        assert_eq!(less, if n == 0 { (0, GOGGLES) } else { (GOGGLES, 0) }, "paid already is credit, and an open bill is smaller");
        let left: i64 = sqlx::query_scalar("SELECT coalesce(sum(open_minor), 0)::bigint FROM billing.invoice_standing WHERE account_id = $1")
            .bind(w.accounts[n])
            .fetch_one(&w.pool)
            .await
            .unwrap();
        assert_eq!(left, w.owes(n).await, "the bill and the books agree");
        w.sound().await;
    }
    // The others come back too, and never more than there was.
    let (one, two) = tokio::join!(s.takes_back(&open, 2), s.takes_back(&open, 2));
    let mut codes = [one.status.as_u16(), two.status.as_u16()];
    codes.sort_unstable();
    assert_eq!(codes, [201, 409]);
    made(s.takes_back(&paid, 2).await);
    w.sound().await;
    assert_eq!((on(&w, "desk_sales").await, on(&w, "tax").await, w.owes(1).await), (0, 0, PRICE));
    let mut all = sums(&w).await;
    all.sort();
    assert_eq!(all, [off(2_000, 160), off(2_000, 160), off(4_000, 320), off(4_000, 320), bill(6_000, 480), bill(6_000, 480)]);
    // The rest of a bill can still be taken off, to the cent.
    let invoice: Uuid =
        sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1 AND kind = 'invoice'").bind(w.accounts[1]).fetch_one(&w.pool).await.unwrap();
    w.done("POST", &format!("/v1/invoices/{invoice}/credit"), json!({ "amount_minor": null, "reason": "All of it" })).await;
    assert_eq!((w.owes(1).await, on(&w, "income").await), (0, -PRICE));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_was_named_pays_also_without_a_membership(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    let ada = s.holder(0).await;
    let (leo, una) = (person(&w.pool, w.club, "Leo", "2018-01-02").await, person(&w.pool, w.club, "Una", "1990-01-01").await);
    sqlx::query("INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT gen_random_uuid(), $1, $2, code, ARRAY['pay_for'] FROM people.relationship_kind LIMIT 1")
        .bind(ada)
        .bind(leo)
        .execute(&w.pool)
        .await
        .unwrap();
    made(s.asks(leo, 1, on_account(ada, GOGGLES)).await);
    made(s.asks(una, 2, on_account(una, GOGGLES * 2)).await);
    w.billed().await;
    w.sound().await;
    let bills: Vec<(Uuid, i64)> =
        sqlx::query_as("SELECT a.person_id, i.total_minor FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id ORDER BY 2 DESC")
            .fetch_all(&w.pool)
            .await
            .unwrap();
    assert_eq!(bills, [(ada, PRICE + GOGGLES), (una, GOGGLES * 2)]);
    let whose: Vec<Uuid> =
        sqlx::query_scalar("SELECT person_id FROM billing.invoice_line WHERE once_key LIKE 'sale:%' ORDER BY net_minor").fetch_all(&w.pool).await.unwrap();
    assert_eq!(whose, [leo, una], "each line says who took it");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_changed_after_the_preview_waits(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let s = opened(&w).await;
    let gone = s.sells(0, 1).await;
    let part = s.sells(1, 2).await;
    s.sells(2, 1).await;
    let run = w.started().await;
    made(s.takes_back(&gone, 1).await);
    made(s.takes_back(&part, 1).await);
    s.sells(2, 1).await;
    assert!(runs::bill(&program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    assert_eq!(sums(&w).await, [bill(2_000, 160)], "only what somebody looked at is billed");
    assert_eq!(w.provider_took().await, PRICE * 3 + GOGGLES, "the memberships are billed all the same");
    w.billed().await;
    w.sound().await;
    assert_eq!((sums(&w).await, w.provider_took().await), (vec![bill(2_000, 160); 3], PRICE * 3 + GOGGLES * 3));
    assert_eq!([w.owes(0).await, w.owes(1).await, w.owes(2).await], [0; 3]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn stopped_at_any_step_it_is_billed_once(pool: PgPool) {
    let app = app(pool);
    for n in 1.. {
        let w = club(app.clone(), &format!("s{n}x"), &["good"]).await;
        let s = opened(&w).await;
        s.sells(0, 1).await;
        let run = w.started().await;
        let finished = stops::run(n, runs::bill(&program(&app).await, run, None)).await;
        if finished.is_none() {
            assert!(runs::bill(&program(&app).await, run, None).await.unwrap());
        }
        payments::loose_ends(&program(&app).await, w.club, None).await.unwrap();
        w.sound().await;
        assert_eq!((w.provider_took().await, w.owes(0).await, sums(&w).await), (PRICE + GOGGLES, 0, vec![bill(2_000, 160)]), "stop {n}");
        if finished.is_some() {
            assert!(n > 10, "it was stopped at only {n} places");
            break;
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sale_that_does_not_say_its_taxes_is_billed_with_its_tax(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    s.sells(0, 1).await;
    // As the release before writes it.
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    sqlx::query("UPDATE desk.sale_line SET taxes = NULL, tax_category = NULL").execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    w.billed().await;
    w.sound().await;
    assert_eq!((sums(&w).await, w.owes(0).await), (vec![bill(2_000, 160)], 0));
    let taxes: Vec<(String, i32, i64)> =
        sqlx::query_as("SELECT name, rate_ppm, tax_minor FROM billing.invoice_tax WHERE tax_minor > 0").fetch_all(&w.pool).await.unwrap();
    assert_eq!(taxes, [("Tax".into(), 80_000, 160)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn prices_with_tax_in_them_come_to_the_same(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    s.sells(0, 1).await;
    // Sold with tax on top, and the club puts tax in its prices since.
    sqlx::query("UPDATE billing.club_settings SET prices_include_tax = true WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    let who = s.holder(0).await;
    made(s.asks(who, 1, on_account(who, 2_000)).await);
    w.billed().await;
    w.sound().await;
    assert_eq!(sums(&w).await, [bill(2_000, 160), bill(1_852, 148)]);
    assert_eq!((w.owes(0).await, w.provider_took().await), (0, PRICE + GOGGLES + 2_000));
}
