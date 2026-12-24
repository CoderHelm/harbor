//! Where the income of a product goes and how it is taxed: one answer for runs, fees, the desk and what is said before.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, club, send, world};
use common::app;
use common::desk::{Place, id, place, shop};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// Puts a record there as if it had been published long ago.
async fn published(db: &PgPool, kind: &str, title: &str, body: Value) -> Uuid {
    let it = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, $2)").bind(it).bind(kind).execute(db).await.unwrap();
    sqlx::query("INSERT INTO catalog.version (id, item_id, number, title, body, origin, written_by, published_by) VALUES (gen_random_uuid(), $1, 1, $2, $3, 'import', '{}', '{}')")
        .bind(it)
        .bind(title)
        .bind(body)
        .execute(db)
        .await
        .unwrap();
    it
}

async fn sales_tax(w: &World) {
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 88_750, "starts_on": "2020-01-01" } })).await;
}

async fn settings(w: &World) -> Value {
    w.get(&format!("/v1/clubs/{}/billing", w.club)).await
}

/// The first product of the club, with where its answer comes from.
async fn says(w: &World) -> [String; 3] {
    let it = settings(w).await["products"][0].clone();
    ["ledger_code", "tax_category", "from"].map(|f| it[f].as_str().unwrap().into())
}

async fn act(w: &World, run: Uuid, body: Value) -> common::Reply {
    let path = format!("/v1/billing/runs/{run}");
    let version = w.get(&path).await["version"].as_i64();
    send(&w.desk, "POST", &path, body, version).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_nearest_answer_counts(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    sales_tax(&w).await;
    assert_eq!(says(&w).await, ["income", "none", "default"]);
    let plan = settings(&w).await["products"][0]["product_id"].clone();
    published(&w.pool, "account_map", "Plans", json!({ "name": "Plans", "account": "other_income", "tax": "sales", "kinds": ["plan"] })).await;
    assert_eq!(says(&w).await, ["other_income", "sales", "product"]);
    w.set(json!({ "product": { "product_id": plan, "ledger_code": "income", "tax_category": "none" } })).await;
    assert_eq!(says(&w).await, ["income", "none", "club"]);
    w.set(json!({ "product": { "product_id": plan } })).await;
    assert_eq!(says(&w).await, ["other_income", "sales", "product"], "the club's own choice is gone");
    w.billed().await;
    w.sound().await;
    let net = "SELECT -coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'other_income'";
    let tax = "SELECT -coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'tax'";
    assert_eq!((w.number(net).await, w.number(tax).await), (PRICE, 1_145), "the run posts what the settings say");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn free_text_from_before_is_never_matched(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    sales_tax(&w).await;
    published(&w.pool, "account_map", "Plans", json!({ "name": "Plans", "account": "Income", "tax": "Sales tax", "kinds": ["plan"] })).await;
    assert_eq!(says(&w).await, ["income", "none", "default"]);
    assert_eq!(settings(&w).await["products"][0]["not_yet"], "Choose an account.");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_default_counts_once_somebody_saved_it(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let now = settings(&w).await;
    assert_eq!(now["settings"]["default_chosen_at"], Value::Null, "a bill is not a choice");
    assert!(now["products"][0]["not_yet"].as_str().unwrap().contains("Tidewater a"), "{now}");
    let path = format!("/v1/clubs/{}/billing", w.club);
    let r = send(&w.desk, "PATCH", &path, json!({ "terms_days": 7 }), now["settings"]["version"].as_i64()).await;
    assert_eq!((r.status.as_u16(), &r.body["settings"]["default_chosen_at"]), (200, &Value::Null), "nor is another setting");
    let r = send(&w.desk, "PATCH", &path, json!({ "default_tax": "none" }), r.body["settings"]["version"].as_i64()).await;
    assert!(r.status == 200 && r.body["settings"]["default_chosen_at"].is_string() && r.body["products"][0]["not_yet"].is_null(), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_tax_is_confirmed_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    sales_tax(&w).await;
    let first = w.looked(false).await;
    assert_eq!(w.get(&format!("/v1/billing/runs/{first}")).await["booking_changes"], json!([]), "nothing was booked before");
    assert_eq!(act(&w, first, json!({ "action": "start" })).await.status, 200);
    // Nothing of that month is billed, so the same days are looked at again.
    sqlx::query("UPDATE billing.run SET state = 'paused' WHERE id = $1").bind(first).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.run SET state = 'done' WHERE id = $1").bind(first).execute(&w.pool).await.unwrap();

    published(&w.pool, "account_map", "Plans", json!({ "name": "Plans", "account": "income", "tax": "sales", "kinds": ["plan"] })).await;
    let run = w.looked(false).await;
    let change = w.get(&format!("/v1/billing/runs/{run}")).await["booking_changes"][0].clone();
    assert_eq!((&change["product"], &change["was_tax"], &change["tax"]), (&json!("One Club"), &json!("No tax"), &json!("Sales tax")));
    assert_eq!((&change["tax_difference_minor"], &change["more_minor"]), (&json!(2_290), &json!(2_290)), "11.45 for each of two");
    let no = act(&w, run, json!({ "action": "start" })).await;
    assert_eq!((no.status.as_u16(), &no.body["field"]), (422, &json!("confirm_bookings")));
    assert!(no.body["detail"].as_str().unwrap().starts_with("Tax changes for 1 product."), "{}", no.body);
    let around = sqlx::query("UPDATE billing.run SET state = 'running' WHERE id = $1").bind(run).execute(&w.pool).await;
    assert!(around.is_err(), "the database refuses it too");
    let yes = act(&w, run, json!({ "action": "start", "confirm_bookings": true })).await;
    assert!(yes.status == 200 && yes.body["bookings_confirmed_by"].is_string() && yes.body["bookings_confirmed_at"].is_string(), "{}", yes.body);
    assert_eq!(w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'billing_run.bookings_confirmed' AND $1::uuid IS NOT NULL").await, 1);
    assert!(harbor::billing::runs::bill(&common::program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    assert_eq!(w.provider_took().await, 2 * (PRICE + 1_145));

    let next = w.looked_at(billing_help::month().0 + chrono::Months::new(1), false).await;
    assert_eq!(w.get(&format!("/v1/billing/runs/{next}")).await["booking_changes"], json!([]), "the same change is not asked about again");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_bills_the_way_it_was_shown(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    sales_tax(&w).await;
    let run = w.started().await;
    published(&w.pool, "account_map", "Plans", json!({ "name": "Plans", "account": "other_income", "tax": "sales", "kinds": ["plan"] })).await;
    assert!(harbor::billing::runs::bill(&common::program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    assert_eq!(w.provider_took().await, PRICE);
}

/// While an update runs, and when it is taken back, the release before writes to the same database.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_release_before_writes_is_read_rightly(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    sales_tax(&w).await;
    let plan: Uuid = settings(&w).await["products"][0]["product_id"].as_str().unwrap().parse().unwrap();
    // A run it worked out says nothing of how its plans are booked.
    let run = w.looked(false).await;
    sqlx::query("DELETE FROM billing.run_booking").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.run SET state = 'previewing', booked_at = NULL WHERE id = $1").bind(run).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.run SET state = 'ready' WHERE id = $1").bind(run).execute(&w.pool).await.unwrap();
    published(&w.pool, "account_map", "Plans", json!({ "name": "Plans", "account": "other_income", "tax": "sales", "kinds": ["plan"] })).await;
    w.say_start(run).await;
    assert!(harbor::billing::runs::bill(&common::program(&w.app).await, run, None).await.unwrap());
    w.sound().await;
    assert_eq!(w.provider_took().await, PRICE, "billed the way that release showed it");
    // What it set for a plan counts, and is seen there when it is set here.
    let old = "INSERT INTO billing.accounting_map (club_id, plan_id, ledger_code, tax_category) VALUES ($1, $2, 'income', 'sales')";
    sqlx::query(old).bind(w.club).bind(plan).execute(&w.pool).await.unwrap();
    assert_eq!(says(&w).await, ["income", "sales", "club"]);
    w.set(json!({ "product": { "product_id": plan, "ledger_code": "other_income", "tax_category": "none" } })).await;
    let seen: (String, String) = sqlx::query_as("SELECT ledger_code, tax_category FROM billing.accounting_map").fetch_one(&w.pool).await.unwrap();
    assert_eq!(seen, ("other_income".into(), "none".into()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_clubs_have_their_own_rate_for_one_code(pool: PgPool) {
    let app = app(pool);
    let (a, b) = (club(app.clone(), "a", &["good"]).await, club(app, "b", &["good"]).await);
    for (w, rate) in [(&a, 100_000), (&b, 50_000)] {
        w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
        w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": rate, "starts_on": "2020-01-01" } })).await;
    }
    published(&a.pool, "account_map", "Plans", json!({ "name": "Plans", "account": "income", "tax": "sales", "kinds": ["plan"] })).await;
    for (w, tax) in [(&a, 1_290), (&b, 645)] {
        w.billed().await;
        w.sound().await;
        assert_eq!(w.provider_took().await, PRICE + tax);
    }
}

async fn ledger(p: &Place, code: &str) -> i64 {
    sqlx::query_scalar("SELECT -coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code = $1")
        .bind(code)
        .fetch_one(&p.app.pool)
        .await
        .unwrap()
}

async fn sell(p: &Place, item: Uuid, n: i64, unit: i64, tax: i64) -> common::Reply {
    let cart = json!({ "club_id": p.club, "point_id": p.desk, "lines": [{ "item_id": item, "quantity": n, "unit_minor": unit }], "payments": [{ "method": "cash", "amount_minor": n * unit + tax }] });
    p.post("/v1/desk/sales", cart).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_shop_item_goes_to_the_account_of_its_product_and_comes_back_from_there(pool: PgPool) {
    let p = place(pool).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await;
    let product = shop(&p.app.pool, 88_750).await;
    let item = json!({ "club_id": p.club, "name": "Cap", "barcodes": ["BC-CAP"], "price_minor": 400, "counted": true, "on_hand": 20 });
    let none = p.post("/v1/stock", item.clone()).await;
    assert_eq!((none.status.as_u16(), &none.body["field"]), (422, &json!("product_id")));
    let mut item = item;
    item["product_id"] = json!(product);
    let cap = id(&p.made("/v1/stock", item).await);
    // An item from before, with the rate that was typed for it.
    let old = id(&p
        .made(
            "/v1/stock",
            json!({ "club_id": p.club, "name": "Lock", "barcodes": [], "price_minor": 1_000, "product_id": product, "counted": true, "on_hand": 5 }),
        )
        .await);
    sqlx::query("UPDATE desk.item_club SET product_id = NULL, tax_rate = 800 WHERE item_id = $1").bind(old).execute(&p.app.pool).await.unwrap();

    // 8.875% of 4.00 is 35.5 cents and goes up. Three of them are 106.5.
    let one = sell(&p, cap, 1, 400, 36).await;
    let three = sell(&p, cap, 3, 400, 107).await;
    let before = sell(&p, old, 1, 1_000, 80).await;
    for r in [&one, &three, &before] {
        assert_eq!(r.status, 201, "{}", r.body);
    }
    assert_eq!((ledger(&p, "desk_sales").await, ledger(&p, "tax").await), (2_600, 223));

    // From now on both go to another account at another rate. What was sold goes back where it was.
    let later = shop(&p.app.pool, 100_000).await;
    sqlx::query("UPDATE billing.product_account SET ledger_code = 'other_income' WHERE product_id = $1").bind(later).execute(&p.app.pool).await.unwrap();
    sqlx::query("UPDATE desk.item_club SET product_id = $1").bind(later).execute(&p.app.pool).await.unwrap();
    assert_eq!(sell(&p, cap, 1, 400, 40).await.status, 201);
    assert_eq!((ledger(&p, "desk_sales").await, ledger(&p, "other_income").await), (2_600, 400));
    for (sale, n, back) in [(&three, 3, 1_307), (&before, 1, 1_080)] {
        let body = json!({ "point_id": p.desk, "reason": "Wrong size", "lines": [{ "line_id": sale.body["lines"][0]["id"], "quantity": n, "to_shelf": true }], "payments": [{ "method": "cash", "amount_minor": back }] });
        let r = p.post(&format!("/v1/desk/sales/{}/returns", id(&sale.body)), body).await;
        assert_eq!(r.status, 201, "{}", r.body);
    }
    assert_eq!((ledger(&p, "desk_sales").await, ledger(&p, "other_income").await, ledger(&p, "tax").await), (400, 400, 76));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_not_settled_is_not_sold(pool: PgPool) {
    let p = place(pool).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await;
    let product = shop(&p.app.pool, 0).await;
    let cap = id(&p
        .made(
            "/v1/stock",
            json!({ "club_id": p.club, "name": "Cap", "barcodes": ["BC-CAP"], "price_minor": 400, "product_id": product, "counted": true, "on_hand": 20 }),
        )
        .await);
    sqlx::query("DELETE FROM billing.product_account").execute(&p.app.pool).await.unwrap();
    let r = sell(&p, cap, 1, 400, 0).await;
    assert!(r.status == 409 && r.body["detail"].as_str().unwrap().starts_with("Cap cannot be sold yet."), "{}", r.body);
    let shelf = p.staff.get(&format!("/v1/stock?club_id={}", p.club)).await.body;
    assert!(shelf[0]["not_yet"].is_string(), "{shelf}");
    assert_eq!(ledger(&p, "desk_sales").await, 0);
}

async fn an_item(p: &Place, product: Uuid) -> Uuid {
    let terms = json!({ "club_id": p.club, "name": "Cap", "barcodes": ["BC-CAP"], "price_minor": 400, "product_id": product, "counted": true, "on_hand": 20 });
    id(&p.made("/v1/stock", terms).await)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_with_tax_in_it_is_what_is_paid(pool: PgPool) {
    let p = place(pool).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await;
    let cap = an_item(&p, shop(&p.app.pool, 200_000).await).await;
    sqlx::query(
        "INSERT INTO billing.club_settings (club_id, prices_include_tax) VALUES ($1, true) ON CONFLICT (club_id) DO UPDATE SET prices_include_tax = true",
    )
    .bind(p.club)
    .execute(&p.app.pool)
    .await
    .unwrap();
    assert_eq!(sell(&p, cap, 1, 400, 80).await.status, 422, "nothing is added to it");
    let one = sell(&p, cap, 1, 400, 0).await;
    assert_eq!((one.status.as_u16(), &one.body["net_minor"], &one.body["tax_minor"], &one.body["total_minor"]), (201, &json!(333), &json!(67), &json!(400)));
    let three = sell(&p, cap, 3, 400, 0).await;
    assert_eq!((&three.body["net_minor"], &three.body["tax_minor"], &three.body["total_minor"]), (&json!(1_000), &json!(200), &json!(1_200)));
    assert_eq!((ledger(&p, "desk_sales").await, ledger(&p, "tax").await), (1_333, 267));

    // Back in two parts, also after the club began to add its tax.
    sqlx::query("UPDATE billing.club_settings SET prices_include_tax = false").execute(&p.app.pool).await.unwrap();
    for (n, back) in [(1, 400), (2, 800)] {
        let body = json!({ "point_id": p.desk, "reason": "Wrong size", "lines": [{ "line_id": three.body["lines"][0]["id"], "quantity": n, "to_shelf": true }], "payments": [{ "method": "cash", "amount_minor": back }] });
        let r = p.post(&format!("/v1/desk/sales/{}/returns", id(&three.body)), body).await;
        assert_eq!((r.status.as_u16(), &r.body["total_minor"]), (201, &json!(back)), "{}", r.body);
    }
    assert_eq!((ledger(&p, "desk_sales").await, ledger(&p, "tax").await), (333, 67));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_item_is_sold_only_where_its_product_is(pool: PgPool) {
    let p = place(pool).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await;
    let product = shop(&p.app.pool, 0).await;
    let cap = an_item(&p, product).await;
    // Somebody chose what is usual at both, so only the product itself is missing.
    sqlx::query("INSERT INTO billing.club_settings (club_id, default_chosen_by, default_chosen_at) SELECT id, '{}', now() FROM platform.club ON CONFLICT (club_id) DO UPDATE SET default_chosen_by = '{}', default_chosen_at = now()")
        .execute(&p.app.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM billing.product_account").execute(&p.app.pool).await.unwrap();
    sqlx::query("INSERT INTO catalog.version (id, item_id, number, title, body, clubs, origin, written_by, published_by) SELECT gen_random_uuid(), item_id, 2, title, body, ARRAY[$2], 'import', '{}', '{}' FROM catalog.version WHERE item_id = $1")
        .bind(product)
        .bind(p.club)
        .execute(&p.app.pool)
        .await
        .unwrap();
    p.made(&format!("/v1/stock/{cap}/movements"), json!({ "club_id": p.club, "kind": "transfer", "quantity": 3, "to_club_id": p.other_club })).await;
    assert_eq!(sell(&p, cap, 1, 400, 0).await.status, 201);
    let cart = json!({ "club_id": p.other_club, "lines": [{ "item_id": cap, "quantity": 1, "unit_minor": 400 }], "payments": [{ "method": "check", "reference": "1042", "amount_minor": 400 }] });
    let r = p.post("/v1/desk/sales", cart).await;
    assert!(r.status == 409 && r.body["detail"].as_str().unwrap().contains("is not sold at"), "{}", r.body);

    // One that ended is not in the way of a new price, and cannot be chosen again.
    sqlx::query("INSERT INTO catalog.version (id, item_id, number, title, body, retires, origin, written_by, published_by) SELECT gen_random_uuid(), item_id, 3, title, body, true, 'import', '{}', '{}' FROM catalog.version WHERE item_id = $1 AND number = 1")
        .bind(product)
        .execute(&p.app.pool)
        .await
        .unwrap();
    assert_eq!(sell(&p, cap, 1, 400, 0).await.status, 409);
    let version = p.staff.get(&format!("/v1/stock?club_id={}", p.club)).await.body[0]["version"].as_i64();
    let terms = json!({ "club_id": p.club, "name": "Cap", "barcodes": ["BC-CAP"], "price_minor": 500, "product_id": product, "counted": true });
    let r = send(&p.staff, "PUT", &format!("/v1/stock/{cap}"), terms.clone(), version).await;
    assert_eq!((r.status.as_u16(), &r.body["price_minor"]), (200, &json!(500)), "{}", r.body);
    let mut another = terms;
    another["name"] = json!("Bag");
    another["barcodes"] = json!([]);
    assert_eq!(p.post("/v1/stock", another).await.status, 422);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_tax_that_changed_since_it_was_shown_is_said(pool: PgPool) {
    let p = place(pool).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await;
    let cap = an_item(&p, shop(&p.app.pool, 100_000).await).await;
    let cart = |tax: i64| json!({ "club_id": p.club, "point_id": p.desk, "lines": [{ "item_id": cap, "quantity": 1, "unit_minor": 400, "tax_minor": tax }], "payments": [{ "method": "cash", "amount_minor": 400 + tax }] });
    let r = p.post("/v1/desk/sales", cart(36)).await;
    assert!(r.status == 409 && r.body["detail"].as_str().unwrap().starts_with("The tax on Cap is now 0.40 USD."), "{}", r.body);
    assert_eq!(p.post("/v1/desk/sales", cart(40)).await.status, 201);
}
