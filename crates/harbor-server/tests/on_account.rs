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
    let clerk = with_person(&w.app, &[ALLOWED, EVERYTHING, &["memberships.read"]].concat()).await;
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
        // The next run finds nothing of it either.
        w.billed().await;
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

/// From here on another system charges everybody at the club.
async fn charged_there(w: &World) {
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_switches_before_the_run_bills_none_of_it(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    s.sells(0, 1).await;
    let run = w.started().await;
    charged_there(&w).await;
    assert!(runs::bill(&program(&w.app).await, run, None).await.unwrap());
    assert_eq!((from_desk(&w).await.len(), w.provider_took().await, w.owes(0).await), (0, 0, GOGGLES));
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!((&check["on_account_minor"], &check["on_account"][0]["reason"]), (&json!(GOGGLES), &json!("other_system")), "somebody is told: {check}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_runs_at_once_bill_it_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    s.sells(0, 1).await;
    // A club has one run at a time. Even with two that were both looked at, it is billed once.
    sqlx::query("DROP INDEX billing.run_live").execute(&w.pool).await.unwrap();
    let one = w.looked(false).await;
    let copy = |table: &str, set: &str| {
        format!(
            "DO $$ DECLARE r jsonb; BEGIN FOR r IN SELECT to_jsonb(x) FROM billing.{table} x WHERE {set} LOOP
               INSERT INTO billing.{table} SELECT * FROM jsonb_populate_record(NULL::billing.{table}, r || jsonb_build_object('id', gen_random_uuid()) || (SELECT v FROM copied)); END LOOP; END $$"
        )
    };
    let two = Uuid::now_v7();
    let mut db = w.pool.acquire().await.unwrap();
    sqlx::query("CREATE TEMP TABLE copied (v jsonb)").execute(&mut *db).await.unwrap();
    for (table, set, change) in [("run", format!("id = '{one}'"), json!({ "id": two })), ("run_item", format!("run_id = '{one}'"), json!({ "run_id": two }))] {
        sqlx::query("DELETE FROM copied").execute(&mut *db).await.unwrap();
        sqlx::query("INSERT INTO copied VALUES ($1)").bind(change).execute(&mut *db).await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(copy(table, &set))).execute(&mut *db).await.unwrap();
    }
    drop(db);
    w.say_start(one).await;
    w.say_start(two).await;
    let program = program(&w.app).await;
    let (a, b) = tokio::join!(runs::bill(&program, one, None), runs::bill(&program, two, None));
    assert!(a.unwrap() && b.unwrap());
    w.sound().await;
    assert_eq!((sums(&w).await, w.provider_took().await, w.owes(0).await), (vec![bill(2_000, 160)], PRICE + GOGGLES, 0));
}

/// Two records of one person become one: the n-th payer stays, the other goes.
async fn merged(s: &Shop<'_>, n: usize, gone: Uuid) {
    let kept = s.holder(n).await;
    let both = s.clerk.get(&format!("/v1/people/{kept}/merge/{gone}")).await.body;
    let body = json!({ "other_id": gone, "other_version": both["other"]["version"], "reason": "Same card and address" });
    let r = send(&s.clerk, "POST", &format!("/v1/people/{kept}/merge"), body, both["keep"]["version"].as_i64()).await;
    assert_eq!(r.status, 200, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_who_becomes_one_with_another_is_billed_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let s = opened(&w).await;
    let (una, eve) = (person(&w.pool, w.club, "Una", "1990-01-01").await, person(&w.pool, w.club, "Eve", "1990-01-01").await);
    // One before the preview, and one between the preview and the bill.
    made(s.asks(una, 1, on_account(una, GOGGLES)).await);
    made(s.asks(eve, 1, on_account(eve, GOGGLES)).await);
    merged(&s, 0, una).await;
    let run = w.started().await;
    merged(&s, 1, eve).await;
    assert!(runs::bill(&program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    assert_eq!((sums(&w).await, w.provider_took().await), (vec![bill(2_000, 160)], PRICE * 2 + GOGGLES));
    w.billed().await;
    w.sound().await;
    assert_eq!((sums(&w).await, w.provider_took().await), (vec![bill(2_000, 160); 2], PRICE * 2 + GOGGLES * 2));
    assert_eq!((w.owes(0).await, w.owes(1).await), (0, 0));
}

/// The next payment of each membership of somebody, as staff see it.
async fn next(s: &Shop<'_>, who: Uuid) -> Vec<Value> {
    let r = s.clerk.get(&format!("/v1/people/{who}/memberships")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body.as_array().unwrap().iter().map(|m| m["outlook"]["next_payment"].clone()).collect()
}

fn bought(next: &Value) -> Option<i64> {
    next["parts"].as_array().unwrap().iter().find(|p| p["text"] == "Bought on account").map(|p| p["amount_minor"].as_i64().unwrap())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_next_payment_is_what_the_bill_takes(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let s = opened(&w).await;
    // This month is billed, so the next payment is next month's.
    w.billed().await;
    let before: Vec<i64> = sqlx::query_scalar("SELECT total_minor FROM billing.invoice WHERE club_id = $1").bind(w.club).fetch_all(&w.pool).await.unwrap();
    assert_eq!(before, [PRICE; 3]);
    s.sells(0, 2).await;
    s.sells(1, 1).await;
    s.pays_check(1, 1_000).await;
    for (n, on_it) in [(0, Some(GOGGLES * 2)), (1, Some(GOGGLES - 1_000)), (2, None)] {
        let next = next(&s, s.holder(n).await).await.remove(0);
        assert_eq!((bought(&next), &next["on_account"]), (on_it, &json!(false)), "{next}");
        let parts: i64 = next["parts"].as_array().unwrap().iter().map(|p| p["amount_minor"].as_i64().unwrap()).sum();
        assert_eq!(next["amount_minor"], parts, "the lines come to the sum: {next}");
        assert_eq!(next["amount_minor"], PRICE + on_it.unwrap_or(0));
        let account = w.get(&format!("/v1/billing/accounts/{}", w.accounts[n])).await;
        assert_eq!(account["on_account_minor"], on_it.unwrap_or(0));
    }
    // This month's bill has just what was bought, to the cent.
    w.billed().await;
    w.sound().await;
    for (n, on_it) in [(0, GOGGLES * 2), (1, GOGGLES - 1_000), (2, 0)] {
        let billed: i64 = sqlx::query_scalar("SELECT sum(total_minor)::bigint FROM billing.invoice WHERE account_id = $1")
            .bind(w.accounts[n])
            .fetch_one(&w.pool)
            .await
            .unwrap();
        assert_eq!(billed, PRICE + on_it, "payer {n}");
        assert_eq!(bought(&next(&s, s.holder(n).await).await[0]), None, "it is billed, so it is not named again");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_bill_is_what_was_shown(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    // The membership is taxed too, at another rate than the shop.
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(json!({ "tax_rate": { "category": "sales", "name": "City", "rate_ppm": 88_750, "starts_on": "2020-01-01" } })).await;
    let plan = w.get(&format!("/v1/clubs/{}/billing", w.club)).await["products"][0]["product_id"].clone();
    w.set(json!({ "product": { "product_id": plan, "ledger_code": "income", "tax_category": "sales" } })).await;
    let s = opened(&w).await;
    s.sells(0, 1).await;
    s.sells(1, 3).await;
    s.pays_check(1, 1_111).await;
    let shown = [next(&s, s.holder(0).await).await.remove(0), next(&s, s.holder(1).await).await.remove(0)];
    w.billed().await;
    w.sound().await;
    for (n, shown) in shown.iter().enumerate() {
        let billed: i64 =
            sqlx::query_scalar("SELECT total_minor FROM billing.invoice WHERE account_id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap();
        // 129.00 with 11.45 of tax, and what is still open of the sale.
        let sale = [GOGGLES, GOGGLES * 3 - 1_111][n];
        assert_eq!((shown["amount_minor"].as_i64(), billed), (Some(billed), PRICE + 1_145 + sale), "{shown}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_the_payer_is_told_and_the_sum_is_named_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let s = opened(&w).await;
    let (ada, leo) = (s.holder(0).await, person(&w.pool, w.club, "Leo", "2018-01-02").await);
    s.sells(0, 1).await;
    // Leo is on Ada's membership.
    sqlx::query("INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on) SELECT gen_random_uuid(), id, $1, 'covered', starts_on FROM memberships.membership WHERE account_id = $2")
        .bind(leo)
        .bind(w.accounts[0])
        .execute(&w.pool)
        .await
        .unwrap();
    let of_ada = next(&s, ada).await.remove(0);
    assert_eq!((bought(&of_ada), of_ada["amount_minor"].as_i64()), (Some(GOGGLES), Some(PRICE + GOGGLES)));
    let of_leo = next(&s, leo).await.remove(0);
    assert_eq!((bought(&of_leo), of_leo["amount_minor"].as_i64(), &of_leo["on_account"]), (None, Some(PRICE), &json!(false)), "{of_leo}");
    // Ada pays for a second one, so neither names the sum and both say that there is more.
    sqlx::query("UPDATE memberships.membership SET account_id = $1 WHERE account_id = $2")
        .bind(w.accounts[0])
        .bind(w.accounts[1])
        .execute(&w.pool)
        .await
        .unwrap();
    let mine = next(&s, ada).await;
    assert_eq!(mine.len(), 2);
    assert!(mine.iter().all(|n| bought(n).is_none() && n["on_account"] == true), "{mine:?}");
    assert_eq!(w.get(&format!("/v1/billing/accounts/{}", w.accounts[0])).await["on_account_minor"], GOGGLES);
}

async fn waits(w: &World) -> i64 {
    w.number("SELECT count(*) FROM billing.desk_waiting d JOIN desk.sale_payment p ON p.id = d.sale_payment_id JOIN billing.account a ON a.id = p.account_id WHERE a.club_id = $1").await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sale_that_was_paid_never_comes_on_a_bill(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    s.sells(0, 1).await;
    s.pays_check(0, GOGGLES).await;
    assert_eq!((w.owes(0).await, waits(&w).await), (0, 0));
    // The check comes back, which leaves a balance.
    owe(&w.pool, w.accounts[0], GOGGLES).await;
    assert_eq!(overdue(&w, 0).await, GOGGLES, "it is owed at once");
    // The same for one that was paid in part.
    s.sells(0, 1).await;
    s.pays_check(0, GOGGLES + 1_000).await;
    owe(&w.pool, w.accounts[0], 1_000).await;
    assert_eq!((w.owes(0).await, overdue(&w, 0).await, waits(&w).await), (GOGGLES, 1_000, 1));
    w.billed().await;
    assert_eq!(sums(&w).await.iter().map(|l| l.1 + l.2).sum::<i64>(), GOGGLES - 1_000);
    assert_eq!((w.owes(0).await, waits(&w).await), (1_000, 0));
}

async fn left_on_bills(w: &World, n: usize) -> i64 {
    sqlx::query_scalar("SELECT coalesce(sum(open_minor), 0)::bigint FROM billing.invoice_standing WHERE account_id = $1")
        .bind(w.accounts[n])
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_paid_before_the_bill_goes_to_other_bills_and_then_to_credit(pool: PgPool) {
    // Nobody has a way to pay, so the bill for the membership stays open.
    let w = world(app(pool), &[""]).await;
    let s = opened(&w).await;
    let (first, second) = (s.sells(0, 1).await, s.sells(0, 6).await);
    s.pays_check(0, GOGGLES * 7).await;
    w.billed().await;
    assert_eq!((w.owes(0).await, left_on_bills(&w, 0).await, from_desk(&w).await.len()), (PRICE, PRICE, 0));
    made(s.takes_back(&first, 1).await);
    assert_eq!((w.owes(0).await, left_on_bills(&w, 0).await, w.credit(0).await), (PRICE - GOGGLES, PRICE - GOGGLES, 0), "the open bill is smaller");
    made(s.takes_back(&second, 6).await);
    assert_eq!((w.owes(0).await, left_on_bills(&w, 0).await, w.credit(0).await), (0, 0, GOGGLES * 7 - PRICE), "and the rest is theirs");
    w.sound().await;
}

/// So much of a bill is written off.
async fn write_off(w: &World, n: usize, invoice: Uuid, amount: i64) {
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind, source_id) VALUES (gen_random_uuid(), $1, $2, 'write_off', gen_random_uuid())",
    )
    .bind(invoice)
    .bind(amount)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, club_id, amount_minor, currency, memo, actor)
         SELECT gen_random_uuid(), t.id, current_date, x.code, x.account, $1, x.amount, 'USD', 'Written off', '{}' FROM (SELECT gen_random_uuid() AS id) t,
           (VALUES ('write_offs', NULL::uuid, $3::bigint), ('receivable', $2, -$3)) x (code, account, amount)",
    )
    .bind(w.club)
    .bind(w.accounts[n])
    .bind(amount)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_written_off_is_not_given_back(pool: PgPool) {
    let w = world(app(pool), &[""]).await;
    let s = opened(&w).await;
    let sale = s.sells(0, 1).await;
    w.billed().await;
    let invoice: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    write_off(&w, 0, invoice, PRICE + GOGGLES).await;
    made(s.takes_back(&sale, 1).await);
    assert_eq!((w.owes(0).await, w.credit(0).await, on(&w, "write_offs").await, left_on_bills(&w, 0).await), (0, 0, PRICE, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_return_goes_to_the_tax_it_was_sold_with(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    let sale = s.sells(0, 1).await;
    let category: String = sqlx::query_scalar("SELECT tax_category FROM desk.sale_line").fetch_one(&w.pool).await.unwrap();
    // The rate goes up, and one more is sold in the same category.
    w.set(json!({ "tax_rate": { "category": category, "name": "State", "rate_ppm": 90_000, "starts_on": "2020-01-02" } })).await;
    let who = s.holder(0).await;
    made(s.asks(who, 1, on_account(who, 2_180)).await);
    w.billed().await;
    made(s.takes_back(&sale, 1).await);
    let taxes = "SELECT t.rate_ppm, t.base_minor, t.tax_minor FROM billing.invoice_tax t JOIN billing.invoice i ON i.id = t.invoice_id WHERE i.kind = $1 AND t.tax_minor > 0 ORDER BY 1";
    let of = |kind: &'static str| sqlx::query_as::<_, (i32, i64, i64)>(taxes).bind(kind).fetch_all(&w.pool);
    assert_eq!(of("invoice").await.unwrap(), [(80_000, 2_000, 160), (90_000, 2_000, 180)]);
    assert_eq!(of("credit_note").await.unwrap(), [(80_000, 2_000, 160)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_another_credit_somebody_looks_first(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    let sale = s.sells(0, 1).await;
    w.billed().await;
    let invoice: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    w.done("POST", &format!("/v1/invoices/{invoice}/credit"), json!({ "amount_minor": 100, "reason": "Sorry" })).await;
    let line = json!({ "line_id": sale["lines"][0]["id"], "quantity": 1, "to_shelf": true });
    let cash = json!([{ "method": "cash", "amount_minor": GOGGLES }]);
    let body = json!({ "point_id": s.desk, "reason": "Too small", "lines": [line], "payments": cash });
    for r in [s.takes_back(&sale, 1).await, send(&s.clerk, "POST", &format!("/v1/desk/sales/{}/returns", id(&sale)), body, None).await] {
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.to_string().contains("Someone who works on bills has to look at this first."), "{}", r.body);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_payers_of_one_sale_share_its_tax_to_the_cent(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let s = opened(&w).await;
    let (ada, bo) = (s.holder(0).await, s.holder(1).await);
    let leo = person(&w.pool, w.club, "Leo", "2018-01-02").await;
    for payer in [ada, bo] {
        sqlx::query("INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT gen_random_uuid(), $1, $2, code, ARRAY['pay_for'] FROM people.relationship_kind LIMIT 1")
            .bind(payer)
            .bind(leo)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    let sold_as: Uuid = sqlx::query_scalar("SELECT product_id FROM desk.item WHERE id = $1").bind(s.goggles).fetch_one(&w.pool).await.unwrap();
    let it = json!({ "club_id": w.club, "name": "Gum", "barcodes": [], "price_minor": 41, "product_id": sold_as, "counted": true, "on_hand": 50 });
    let gum = id(&made(send(&s.clerk, "POST", "/v1/stock", it, None).await));
    // 41 and 3 of tax, half each, asked for in both orders at once.
    let sell = |a: Uuid, b: Uuid| {
        let pays = json!([{ "method": "on_account", "amount_minor": 22, "payer_id": a }, { "method": "on_account", "amount_minor": 22, "payer_id": b }]);
        let line = json!({ "item_id": gum, "quantity": 1, "unit_minor": 41 });
        send(&s.clerk, "POST", "/v1/desk/sales", json!({ "club_id": w.club, "point_id": s.desk, "person_id": leo, "lines": [line], "payments": pays }), None)
    };
    let (one, two) = tokio::join!(sell(ada, bo), sell(bo, ada));
    made(one);
    made(two);
    w.billed().await;
    w.sound().await;
    let (net, tax) = sums(&w).await.iter().fold((0, 0), |all, l| (all.0 + l.1, all.1 + l.2));
    assert_eq!((net, tax, on(&w, "tax").await), (82, 6, -6));
    assert_eq!((w.owes(0).await, w.owes(1).await), (0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_came_back_for_cash_is_still_owed_as_it_was(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let s = opened(&w).await;
    let sale = s.sells(0, 2).await;
    let line = json!({ "line_id": sale["lines"][0]["id"], "quantity": 1, "to_shelf": true });
    // No cash is in any drawer here, so the other way is a check of the club.
    let pays = json!([{ "method": "check", "amount_minor": GOGGLES, "reference": "77" }]);
    let body = json!({ "point_id": s.desk, "reason": "Too small", "lines": [line], "payments": pays });
    made(send(&s.clerk, "POST", &format!("/v1/desk/sales/{}/returns", id(&sale)), body, None).await);
    w.billed().await;
    let lines = from_desk(&w).await;
    assert_eq!((lines.len(), lines[0].1.as_str(), lines[0].2, lines[0].3), (1, "2 x Goggles", 4_000, 320), "{lines:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_for_a_late_bill_does_not_go_to_what_waits(pool: PgPool) {
    // Nobody has a way to pay, so the bill for the membership is late.
    let w = world(app(pool), &[""]).await;
    let s = opened(&w).await;
    w.billed().await;
    owe(&w.pool, w.accounts[0], 700).await;
    s.sells(0, 1).await;
    assert_eq!((overdue(&w, 0).await, w.owes(0).await), (PRICE + 700, PRICE + 700 + GOGGLES));
    // Exactly what is late: the old balance and the bill.
    s.pays_check(0, PRICE + 700).await;
    assert_eq!((left_on_bills(&w, 0).await, overdue(&w, 0).await, w.owes(0).await, waits(&w).await), (0, 0, GOGGLES, 1));
    w.billed().await;
    w.sound().await;
    assert_eq!(sums(&w).await, [bill(2_000, 160)], "all of the sale is on the next bill");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_written_off_does_not_leave_the_drawer(pool: PgPool) {
    let w = world(app(pool), &[""]).await;
    let s = opened(&w).await;
    let sale = s.sells(0, 2).await;
    w.billed().await;
    let invoice: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    // The membership and one of the two were paid, and the other was written off.
    s.pays_check(0, PRICE + GOGGLES).await;
    write_off(&w, 0, invoice, GOGGLES).await;
    let back = |many: i64| {
        let line = json!({ "line_id": sale["lines"][0]["id"], "quantity": many, "to_shelf": true });
        let pays = json!([{ "method": "check", "amount_minor": GOGGLES * many, "reference": "77" }]);
        let body = json!({ "point_id": s.desk, "reason": "Too small", "lines": [line], "payments": pays });
        let path = format!("/v1/desk/sales/{}/returns", id(&sale));
        let clerk = &s.clerk;
        async move { send(clerk, "POST", &path, body, None).await }
    };
    let r = back(2).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.to_string().contains("Up to 21.60 USD can go back this way."), "{}", r.body);
    made(back(1).await);
    assert_eq!(back(1).await.status, 409, "the other one was never paid");
    made(s.takes_back(&sale, 1).await);
    assert_eq!((w.owes(0).await, w.credit(0).await, on(&w, "write_offs").await, left_on_bills(&w, 0).await), (0, 0, 0, 0));
}
