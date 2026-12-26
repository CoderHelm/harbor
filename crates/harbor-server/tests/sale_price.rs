//! What a membership is sold at: the published price of its club and day, and no other.

#![allow(clippy::unwrap_used)]

mod common;

use chrono::{Months, NaiveDate, Utc};
use common::club::{ADA, BEN, CAM, Club, DOT, FAMILY, NORTH, SOLO, SOUTH, STAFF, day, open};
use common::with_person;
use harbor_core::zone::Zone;
use serde_json::{Value, json};
use sqlx::PgPool;

/// A plan nobody has given a price yet.
const NEW: &str = "20000000-0000-7000-8000-000000000009";

async fn new_plan(c: &Club) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO catalog.plan (id, name, billing_cadence, people_covered) VALUES ('{NEW}', 'Mornings', 'monthly', 1)"
    )))
    .execute(&c.pool)
    .await
    .unwrap();
}

fn ask(plan: &str, club: &str, holder: &str, on: &str) -> Value {
    json!({ "plan_id": plan, "club_id": club, "holder_id": holder, "payer_id": holder, "starts_on": on, "reason": "Walked in" })
}

fn amount(minor: i64) -> Value {
    json!({ "amount_minor": minor, "currency": "USD" })
}

fn months_from_today(months: u32) -> String {
    let today: NaiveDate = day(0).parse().unwrap();
    (today + Months::new(months)).pred_opt().unwrap().to_string()
}

async fn no_price(c: &Club, ask: Value, says: &str) {
    for path in ["/v1/memberships/preview", "/v1/memberships"] {
        let r = c.post(path, None, ask.clone()).await;
        assert_eq!((r.status.as_u16(), &r.body["type"], &r.body["field"]), (409, &json!("no_price"), &json!("plan_id")), "{path}: {}", r.body);
        assert!(r.body["detail"].as_str().unwrap().contains(says), "{} does not say {says}", r.body);
    }
}

#[sqlx::test]
async fn a_plan_without_a_published_price_is_not_sold(pool: PgPool) {
    let c = open(pool).await;
    new_plan(&c).await;
    // Somebody pays for it already. That says nothing about what the next one pays.
    c.old(NEW, BEN, 3900, -300, None).await;
    let sales = "SELECT count(*) FROM memberships.membership";
    let before = c.count(sales).await;
    no_price(&c, ask(NEW, NORTH, ADA, &day(0)), "Mornings has no published price at Tidewater North").await;
    let mut by_hand = ask(NEW, NORTH, ADA, &day(0));
    by_hand["price_minor"] = json!(2000);
    by_hand["price_reason"] = json!("staff_override");
    no_price(&c, by_hand, "Publish one").await;
    // A price at one club is no price at the other.
    c.price(NEW, &[SOUTH], 4000, -1).await;
    no_price(&c, ask(NEW, NORTH, ADA, &day(0)), "Tidewater North").await;
    let member = c.join(FAMILY, CAM, &[], 0).await;
    c.refused(&member, json!({ "kind": "change_plan", "plan_id": NEW, "on": day(3) }), "no published price").await;
    assert_eq!(c.count(sales).await, before + 1);

    let list = c.desk.get(&format!("/v1/plans-for-sale?club_id={NORTH}")).await.body;
    let of = |list: &Value, id: &str| list.as_array().unwrap().iter().find(|p| p["id"] == id).unwrap().clone();
    assert!(of(&list, NEW)["price"].is_null() && of(&list, NEW)["why"].as_str().unwrap().contains("no published price"), "{list}");
    assert_eq!(of(&list, SOLO)["price"]["price_minor"], 4900);
    let list = c.desk.get(&format!("/v1/plans-for-sale?club_id={SOUTH}")).await.body;
    assert_eq!(of(&list, NEW)["price"]["price_minor"], 4000);
    let front = with_person(&c.app, &["desk.use"]).await;
    for (club, new) in [(NORTH, Value::Null), (SOUTH, json!(4000))] {
        let desk = front.get(&format!("/v1/desk/plans?club_id={club}")).await.body["plans"].clone();
        assert_eq!((&of(&desk, NEW)["price_minor"], &of(&desk, SOLO)["price_minor"]), (&new, &json!(4900)), "{desk}");
    }

    // Nor is one in the money of another country.
    c.publish("price", "Mornings in euros", &[NORTH], &day(-1), json!({ "product": NEW, "amount": { "amount_minor": 4000, "currency": "EUR" } })).await;
    no_price(&c, ask(NEW, NORTH, ADA, &day(0)), "is in EUR").await;
}

#[sqlx::test]
async fn a_price_counts_from_its_first_day_to_its_last(pool: PgPool) {
    let c = open(pool).await;
    new_plan(&c).await;
    let ended = json!({ "product": NEW, "amount": amount(3000), "ends_on": day(-1) });
    c.publish("price", "Mornings, opening price", &[], &day(-60), ended).await;
    no_price(&c, ask(NEW, NORTH, ADA, &day(0)), "no published price").await;
    let tomorrow = c.price(NEW, &[], 4000, 1).await;
    no_price(&c, ask(NEW, NORTH, ADA, &day(0)), "no published price").await;

    let seen = c.desk.send("POST", "/v1/memberships/preview", Some(ask(NEW, NORTH, ADA, &day(1)))).await.body;
    assert_eq!((&seen["price_minor"], &seen["plan_price"]["versions"]), (&json!(4000), &json!([tomorrow])), "{seen}");
    let sold = c.sell(ask(NEW, NORTH, ADA, &day(1))).await;
    assert_eq!(sold.status, 201, "{}", sold.body);

    // A new version of a price that is there already: the day it begins decides, not the day of the sale.
    c.price(SOLO, &[], 5900, 1).await;
    for (who, on, price) in [(BEN, 0, 4900), (CAM, 1, 5900)] {
        let id = c.join(SOLO, who, &[], on).await;
        assert_eq!(c.read(&id).await["prices"][0]["price_minor"], price, "from day {on}");
    }
}

#[sqlx::test]
async fn a_price_begins_at_midnight_where_the_club_is(pool: PgPool) {
    let c = open(pool).await;
    // At any moment these two have different dates.
    for (club, zone) in [(NORTH, "Pacific/Kiritimati"), (SOUTH, "Pacific/Pago_Pago")] {
        sqlx::query("UPDATE platform.club SET time_zone = $2 WHERE id = $1::uuid").bind(club).bind(zone).execute(&c.pool).await.unwrap();
    }
    let today = |zone: &str| Utc::now().with_timezone(&zone.parse::<Zone>().unwrap()).date_naive();
    let (ahead, behind) = (today("Pacific/Kiritimati"), today("Pacific/Pago_Pago"));
    assert!(ahead > behind);
    let name = format!("Price of {SOLO} at []");
    c.publish("price", &name, &[], &ahead.to_string(), json!({ "product": SOLO, "amount": amount(5900) })).await;
    for (club, on, price) in [(NORTH, ahead, 5900), (SOUTH, behind, 4900)] {
        let mut now = ask(SOLO, club, ADA, "");
        now.as_object_mut().unwrap().remove("starts_on");
        let seen = c.desk.send("POST", "/v1/memberships/preview", Some(now.clone())).await.body;
        assert_eq!((&seen["starts_on"], &seen["price_minor"]), (&json!(on), &json!(price)), "{seen}");
        let list = c.desk.get(&format!("/v1/plans-for-sale?club_id={club}")).await.body;
        assert_eq!(list.as_array().unwrap().iter().find(|p| p["id"] == SOLO).unwrap()["price"]["price_minor"], price);
        assert_eq!(c.sell(now).await.status, 201);
    }
}

#[sqlx::test]
async fn the_price_that_was_shown_is_the_one_that_is_charged(pool: PgPool) {
    let c = open(pool).await;
    let sales = "SELECT count(*) FROM memberships.membership";
    let before = c.count(sales).await;
    let mut wish = ask(SOLO, NORTH, ADA, &day(0));
    let blind = c.post("/v1/memberships", None, wish.clone()).await;
    assert_eq!((blind.status.as_u16(), &blind.body["field"]), (422, &json!("shown")), "{}", blind.body);

    let look = async |body: &Value| c.desk.send("POST", "/v1/memberships/preview", Some(body.clone())).await.body["plan_price"].clone();
    wish["shown"] = look(&wish).await;
    c.price(SOLO, &[], 5900, 0).await;
    let late = c.post("/v1/memberships", None, wish.clone()).await;
    assert_eq!((late.status.as_u16(), &late.body["type"]), (409, &json!("price_changed")), "{}", late.body);
    assert!(late.body["detail"].as_str().unwrap().contains("59.00 USD"), "{}", late.body);
    assert_eq!(c.count(sales).await, before, "nothing was sold");
    wish["shown"] = look(&wish).await;
    // A new version at the same price stops nobody.
    let newest = c.price(SOLO, &[], 5900, 0).await;
    let sold = c.post("/v1/memberships", None, wish).await;
    assert_eq!(sold.status, 201, "{}", sold.body);
    let id = sold.body["id"].as_str().unwrap();
    let held = c.read(id).await;
    assert_eq!((&held["price_minor"], &held["prices"][0]["versions"]), (&json!(5900), &json!([newest])));

    // The same when it moves to another plan or to the price of another club.
    for (change, plan, clubs, price) in [
        (json!({ "kind": "change_plan", "plan_id": FAMILY, "on": day(4), "reason": "A child" }), FAMILY, &[][..], 13900),
        (json!({ "kind": "transfer_club", "club_id": SOUTH, "take_price": true, "on": day(9), "reason": "Moved" }), FAMILY, &[SOUTH][..], 14900),
    ] {
        let preview = format!("/v1/memberships/{id}/changes/preview");
        let seen = c.desk.send("POST", &preview, Some(change.clone())).await.body;
        let mut body = change;
        let blind = c.post(&format!("/v1/memberships/{id}/changes"), seen["version"].as_i64(), body.clone()).await;
        assert_eq!((blind.status.as_u16(), &blind.body["field"]), (422, &json!("shown")), "{}", blind.body);
        body["shown"] = seen["plan_price"].clone();
        let newest = c.price(plan, clubs, price, 0).await;
        let late = c.post(&format!("/v1/memberships/{id}/changes"), seen["version"].as_i64(), body.clone()).await;
        assert_eq!((late.status.as_u16(), &late.body["type"]), (409, &json!("price_changed")), "{}", late.body);
        assert_eq!(c.read(id).await["version"], seen["version"], "nothing was changed");
        body["shown"] = c.desk.send("POST", &preview, Some(body.clone())).await.body["plan_price"].clone();
        let made = c.post(&format!("/v1/memberships/{id}/changes"), seen["version"].as_i64(), body).await;
        assert_eq!(made.status, 201, "{}", made.body);
        let prices = c.read(id).await["prices"].clone();
        let last = prices.as_array().unwrap().iter().max_by_key(|p| p["from"].as_str().unwrap().to_string()).unwrap();
        assert_eq!((&last["price_minor"], &last["versions"]), (&json!(price), &json!([newest])), "{prices}");
    }
}

#[sqlx::test]
async fn who_is_a_member_already_keeps_their_price(pool: PgPool) {
    let c = open(pool).await;
    let first = c.price(SOLO, &[], 4900, -10).await;
    let (brought, sold) = (c.old(SOLO, BEN, 3300, -300, None).await, c.join(SOLO, ADA, &[], 0).await);
    c.price(SOLO, &[], 7900, 0).await;
    c.price(SOLO, &[SOUTH], 8900, 0).await;
    c.settle(1).await;
    for (id, price, versions) in [(&brought, 3300, json!([])), (&sold, 4900, json!([first]))] {
        let held = c.read(id).await;
        assert_eq!((&held["price_minor"], &held["prices"][0]["versions"]), (&json!(price), &versions), "{held}");
        // Another change leaves it alone, and so does moving to a club where it costs more.
        c.made(id, json!({ "kind": "add_addon", "name": "Locker", "price_minor": 1500, "cadence": "monthly", "while_frozen": true })).await;
        c.made(id, json!({ "kind": "transfer_club", "club_id": SOUTH, "on": day(0) })).await;
        assert_eq!(c.read(id).await["price_minor"], price);
    }
    // Unless they take the price of the new club.
    let other = c.old(SOLO, CAM, 3300, -300, None).await;
    c.made(&other, json!({ "kind": "transfer_club", "club_id": SOUTH, "take_price": true, "on": day(0) })).await;
    let held = c.read(&other).await;
    assert_eq!((&held["price_minor"], &held["club"]), (&json!(8900), &json!("Tidewater South")), "{held}");
}

#[sqlx::test]
async fn an_offer_is_kept_with_the_membership_and_ends_on_its_day(pool: PgPool) {
    let c = open(pool).await;
    let offer = |change: &str, more: Value| {
        let mut b = json!({ "change": change, "combines": true });
        b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        b
    };
    c.price(SOLO, &[], 10000, -1).await;
    let half = c.publish("offer", "Half at first", &[], &day(-1), offer("percent", json!({ "percent": 50, "first_months": 2, "products": [SOLO] }))).await;
    let tenth = c.publish("offer", "Neighbors", &[], &day(-1), offer("percent", json!({ "percent": 10, "code": "HARBOR", "products": [SOLO] }))).await;

    let seen = c.desk.send("POST", "/v1/memberships/preview", Some(ask(SOLO, NORTH, ADA, &day(0)))).await.body;
    assert_eq!(
        (&seen["plan_price"]["price_minor"], &seen["plan_price"]["at_first"]),
        (&json!(10000), &json!([{ "until": months_from_today(2), "price_minor": 5000 }])),
        "{seen}"
    );
    let id = c.join(SOLO, ADA, &[], 0).await;
    let held = c.read(&id).await;
    assert_eq!(held["price_minor"], 5000, "{held}");
    let ends: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT amount_minor, ends_on::text FROM memberships.membership_price_line WHERE membership_id = $1::uuid ORDER BY starts_on, amount_minor",
    )
    .bind(&id)
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert!(ends.contains(&(10000, None)) && ends.iter().any(|(_, e)| *e == Some(months_from_today(2))), "{ends:?}");

    // With the code, a tenth less stays. Once the half is over it is a tenth of the full price.
    let with = |code: &str, holder: &str| {
        let mut b = ask(SOLO, NORTH, holder, &day(0));
        b["code"] = json!(code);
        b
    };
    let seen = c.desk.send("POST", "/v1/memberships/preview", Some(with(" harbor ", BEN))).await.body;
    let price = &seen["plan_price"];
    assert_eq!((&price["price_minor"], &price["at_first"][0]["price_minor"]), (&json!(9000), &json!(4500)), "{seen}");
    let used = price["versions"].as_array().unwrap();
    assert!(used.contains(&json!(half)) && used.contains(&json!(tenth)), "{price}");
    let sold = c.sell(with("HARBOR", BEN)).await;
    assert_eq!(c.read(sold.body["id"].as_str().unwrap()).await["price_minor"], 4500);
    let wrong = c.desk.send("POST", "/v1/memberships/preview", Some(with("NOTHING", CAM))).await;
    assert_eq!((wrong.status.as_u16(), &wrong.body["field"]), (422, &json!("code")), "{}", wrong.body);

    // A price set by hand takes the place of the offers as well.
    let mut by_hand = ask(SOLO, NORTH, DOT, &day(0));
    by_hand["payer_id"] = json!(ADA);
    by_hand["price_minor"] = json!(0);
    by_hand["price_reason"] = json!("complimentary");
    by_hand["approved_by"] = json!(STAFF);
    let sold = c.post("/v1/memberships", None, by_hand).await;
    let held = c.read(sold.body["id"].as_str().unwrap()).await;
    assert_eq!((&held["price_minor"], held["prices"].as_array().unwrap().len(), &held["prices"][0]["versions"]), (&json!(0), 1, &json!([])), "{held}");

    // A new plan ends what is left of an offer on the old one.
    c.made(&id, json!({ "kind": "change_plan", "plan_id": FAMILY, "on": day(5) })).await;
    let prices = c.read(&id).await["prices"].clone();
    assert!(prices.as_array().unwrap().iter().filter(|p| p["for_a_while"] == true).all(|p| p["to"] == json!(day(4))), "{prices}");
}
