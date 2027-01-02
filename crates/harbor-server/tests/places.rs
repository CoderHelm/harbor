//! What a place in a program costs: one price, one bill, and nothing more by itself once the place has ended.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{EVERYTHING, World, club, membership, month, send, world};
use chrono::{Days, NaiveDate, NaiveTime, Utc};
use common::{Client, Reply, actor, age_bills, app, charged_elsewhere, program as as_program, with_key, with_person};
use harbor::billing::debts;
use harbor::billing::places::Seller;
use harbor::developer::door::{Member, Site};
use harbor::memberships::changes::{NewChange, Wanted, make_at};
use harbor::schedule::programs::{self, NewEnrolment};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const AT_THE_DESK: &[&str] = &["schedule.read", "bookings.write", "billing.read", "people.read", "desk.use"];

struct Club {
    w: World,
    /// May change prices and enroll.
    staff: Client,
    /// Who pays: the first account of the club.
    ada: Uuid,
    program: String,
}

fn today() -> NaiveDate {
    harbor::billing::settings::today("America/New_York")
}
fn id(v: &Value) -> String {
    v["id"].as_str().unwrap_or_else(|| panic!("no id in {v}")).to_string()
}

impl Club {
    async fn new(pool: PgPool, tokens: &[&str]) -> Self {
        let w = world(app(pool), tokens).await;
        let mut may = EVERYTHING.to_vec();
        may.extend(["schedule.read", "schedule.write", "bookings.write", "desk.use", "people.write"]);
        let staff = with_person(&w.app, &may).await;
        let ada = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
        let mut c = Self { w, staff, ada, program: String::new() };
        let group = c.ok("POST", "/v1/activity-groups", json!({ "name": "Water" })).await;
        let class = json!({ "group_id": group["id"], "kind": "class", "name": "Learn to Sail", "minutes": 60, "capacity": 10 });
        let class = c.ok("POST", "/v1/activities", class).await;
        let season = json!({ "club_id": c.w.club, "kind": "term", "name": "Winter", "starts_on": today() + Days::new(5), "ends_on": today() + Days::new(60), "state": "published" });
        let season = c.ok("POST", "/v1/seasons", season).await;
        let made =
            json!({ "season_id": season["id"], "activity_id": class["id"], "name": "Junior Sailing", "capacity": 2, "waitlist_size": 3, "state": "published" });
        c.program = id(&c.ok("POST", "/v1/programs", made).await);
        c
    }
    async fn ask(&self, method: &str, path: &str, body: Value) -> Reply {
        send(&self.staff, method, path, body, None).await
    }
    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let r = self.ask(method, path, body).await;
        assert!(r.status.is_success(), "{method}: {}", r.status);
        r.body
    }
    async fn get(&self, path: &str) -> Value {
        let r = self.staff.get(path).await;
        assert_eq!(r.status, 200);
        r.body
    }
    async fn detail(&self) -> Value {
        self.get(&format!("/v1/programs/{}", self.program)).await
    }
    async fn price_as(&self, who: &Client, body: Value) -> Reply {
        let version = self.detail().await["version"].as_i64();
        send(who, "PUT", &format!("/v1/programs/{}/price", self.program), body, version).await
    }
    async fn price(&self, minor: i64) -> Value {
        let r = self.price_as(&self.staff, json!({ "money": "here", "amount_minor": minor })).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }
    /// Children of Ada, for whom she may pay.
    async fn kids(&self, many: usize) -> Vec<Uuid> {
        let ids: Vec<Uuid> = (0..many).map(|_| Uuid::now_v7()).collect();
        sqlx::query("INSERT INTO people.person (id, first_name, last_name, birth_date) SELECT id, 'Kid', 'Moss ' || n, current_date - 3650 FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n)")
            .bind(&ids)
            .execute(&self.w.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT gen_random_uuid(), $2, id, 'guardian', '{book_for,pay_for,view}' FROM unnest($1::uuid[]) id")
            .bind(&ids)
            .bind(self.ada)
            .execute(&self.w.pool)
            .await
            .unwrap();
        ids
    }
    async fn quote(&self, kid: Uuid) -> Value {
        self.get(&format!("/v1/programs/{}/quote?person_id={kid}", self.program)).await
    }
    fn path(&self) -> String {
        format!("/v1/programs/{}/enrolments", self.program)
    }
    fn sale(&self, kid: Uuid, quote: &Value) -> Value {
        json!({ "person_id": kid, "payer_id": quote["payer_id"], "seen": quote["seen"], "agreed": true })
    }
    async fn sold(&self, kid: Uuid) -> Value {
        let quote = self.quote(kid).await;
        self.ok("POST", &self.path(), self.sale(kid, &quote)).await
    }
    async fn end(&self, enrolment: &Value) -> Value {
        self.ok("POST", &format!("/v1/enrolments/{}/cancel", id(enrolment)), json!({ "reason": "Moves away" })).await
    }
    async fn invoice(&self, enrolment: &Value) -> Value {
        self.get(&format!("/v1/invoices/{}", enrolment["place"]["invoice_id"].as_str().unwrap())).await
    }
    /// The regular work of a day, twice, since what is done twice must not take twice.
    async fn a_day(&self) {
        let app = as_program(&self.w.app).await;
        for _ in 0..2 {
            debts::installments(&app, self.w.club).await.unwrap();
            debts::daily(&app, self.w.club).await.unwrap();
        }
    }
    /// Some days go by, for bills, debts and tries alike.
    async fn days(&self, days: i32) {
        age_bills(&self.w.pool, self.w.club, days).await;
        sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - $1::int").bind(days).execute(&self.w.pool).await.unwrap();
        sqlx::query("UPDATE billing.payment SET tried_on = tried_on - $1::int").bind(days).execute(&self.w.pool).await.unwrap();
        self.a_day().await;
    }
    async fn retries_at_once(&self) {
        self.w.set(json!({ "steps": [{ "after_days": 0, "action": "retry" }, { "after_days": 1, "action": "message", "message": "still_owed" }, { "after_days": 2, "action": "retry" }] })).await;
    }
    async fn told(&self) -> i64 {
        self.w.number("SELECT count(*) FROM platform.outbox_event e JOIN billing.account a ON a.id = e.subject_id WHERE a.club_id = $1 AND e.type = 'debt.message_due'").await
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_gets_a_place_gets_one_bill_at_the_price_that_was_shown(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    c.w.set(json!({ "tax_category": { "code": "sport", "name": "Sport" } })).await;
    c.w.set(json!({ "tax_rate": { "category": "sport", "name": "State", "rate_ppm": 88_750, "starts_on": "2020-01-01" } })).await;
    let r = c.price_as(&c.staff, json!({ "money": "here", "amount_minor": 40_000, "tax_category": "sport" })).await;
    assert_eq!((r.status.as_u16(), &r.body["price"]["amount_minor"], &r.body["price"]["currency"]), (200, &json!(40_000), &json!("USD")), "{}", r.body);
    let kid = c.kids(1).await[0];
    let q = c.quote(kid).await;
    assert_eq!(
        (&q["amount_minor"], &q["tax_minor"], &q["total_minor"], &q["left_minor"]),
        (&json!(40_000), &json!(3_550), &json!(43_550), &json!(43_550)),
        "{q}"
    );
    assert_eq!((&q["payer_id"], q["payers"].as_array().unwrap().len()), (&json!(c.ada), 2), "a child does not pay for itself");
    let words = q["agreement"].as_str().unwrap();
    assert!(words.contains("435.50 USD") && words.contains("has on file at that time, now Visa ending in 4242") && words.contains("tried again"), "{words}");
    assert!(!words.contains("Ada") && !words.contains("Moss"), "{words}");
    // Without the payer's word nothing is sold, and nothing is left behind.
    let mut sale = c.sale(kid, &q);
    sale["agreed"] = json!(false);
    let r = c.ask("POST", &c.path(), sale).await;
    assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some("agreed")), "{}", r.body);
    assert_eq!(c.w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await + c.detail().await["taken"].as_i64().unwrap(), 0);

    let made = c.ok("POST", &c.path(), c.sale(kid, &q)).await;
    let place = &made["place"];
    assert_eq!(
        (&made["state"], &place["how"], &place["total_minor"], &place["open_minor"], &place["payer_id"]),
        (&json!("enrolled"), &json!("billed"), &json!(43_550), &json!(43_550), &json!(c.ada)),
        "{made}"
    );
    let bill = c.invoice(&made).await;
    assert_eq!(
        (bill["lines"].as_array().unwrap().len(), &bill["lines"][0]["description"], &bill["lines"][0]["person_id"], &bill["due_on"]),
        (1, &json!("Junior Sailing"), &json!(kid), &json!(today()))
    );
    assert_eq!((&bill["place"]["program"], &bill["place"]["waits_since"]), (&json!("Junior Sailing"), &Value::Null));
    assert_eq!(
        c.w.number("SELECT -sum(amount_minor)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'program_income'").await,
        40_000,
        "the new account takes the income"
    );
    let books = c.get(&format!("/v1/billing/journal?club_id={}&from={}&to={}", c.w.club, today(), today())).await;
    let row = books.as_array().unwrap().iter().find(|r| r["code"] == "program_income").unwrap_or_else(|| panic!("{books}"));
    assert_eq!((&row["name"], &row["credit_minor"]), (&json!("Program income"), &json!(40_000)), "the books read it without a change");
    // A second time is refused, and what was agreed holds no name.
    assert_eq!(c.ask("POST", &c.path(), c.sale(kid, &q)).await.status, 409);
    let kept: String = sqlx::query_scalar("SELECT concat(agreed, why) FROM billing.place").fetch_one(&c.w.pool).await.unwrap();
    assert!(kept.contains("435.50") && !kept.contains("Moss") && !kept.contains("Ada"), "{kept}");

    // The payment for exactly this bill, at the desk and on the page.
    let manager = with_person(&c.w.app, &["access.manage"]).await;
    let ways = send(&manager, "PUT", "/v1/desk/pay-methods", json!({ "club_id": c.w.club, "methods": ["cash", "check"] }), None).await;
    assert_eq!(ways.status, 200, "{}", ways.body);
    let pay = |minor: i64| json!({ "club_id": c.w.club, "person_id": c.ada, "payments": [{ "method": "check", "amount_minor": minor, "reference": "17" }], "owed_minor": 43_550, "invoice_id": bill["id"] });
    assert_eq!(c.ask("POST", "/v1/desk/payments", pay(43_551)).await.status, 422);
    c.ok("POST", "/v1/desk/payments", pay(13_550)).await;
    let method: Uuid =
        sqlx::query_scalar("SELECT id FROM billing.payment_method WHERE account_id = $1").bind(c.w.accounts[0]).fetch_one(&c.w.pool).await.unwrap();
    c.ok(
        "POST",
        "/v1/desk/charges",
        json!({ "club_id": c.w.club, "person_id": c.ada, "method_id": method, "amount_minor": 30_000, "owed_minor": 30_000, "invoice_id": bill["id"] }),
    )
    .await;
    assert_eq!((c.invoice(&made).await["state"].as_str(), c.w.owes(0).await, c.w.provider_took().await), (Some("paid"), 0, 30_000));
    c.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn tax_can_be_in_the_price_and_free_makes_no_bill(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kids = c.kids(2).await;
    c.w.set(json!({ "tax_category": { "code": "sport", "name": "Sport" } })).await;
    let part = json!({ "category": "sport", "name": "State", "rate_ppm": 100_000, "starts_on": "2020-01-01" });
    c.w.set(json!({ "tax_rate": part })).await;
    sqlx::query(
        "INSERT INTO billing.club_settings (club_id, prices_include_tax) VALUES ($1, true) ON CONFLICT (club_id) DO UPDATE SET prices_include_tax = true",
    )
    .bind(c.w.club)
    .execute(&c.w.pool)
    .await
    .unwrap();
    let r = c.price_as(&c.staff, json!({ "money": "here", "amount_minor": 11_000, "tax_category": "sport" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let q = c.quote(kids[0]).await;
    assert_eq!((&q["tax_included"], &q["tax_minor"], &q["total_minor"]), (&json!(true), &json!(1_000), &json!(11_000)), "{q}");
    c.sold(kids[0]).await;
    assert_eq!(c.w.owes(0).await, 11_000);
    // Free is a price somebody set. What was sold before keeps its bill.
    c.price(0).await;
    let q = c.quote(kids[1]).await;
    assert_eq!((&q["total_minor"], &q["agreement"], &q["why_not"]), (&json!(0), &Value::Null, &Value::Null));
    let made = c.ok("POST", &c.path(), json!({ "person_id": kids[1], "seen": q["seen"] })).await;
    assert_eq!((&made["place"]["how"], &made["place"]["invoice_id"]), (&json!("free"), &Value::Null));
    assert_eq!(c.w.owes(0).await, 11_000);
    // Ending a free place leaves nothing to decide.
    c.end(&made).await;
    assert_eq!(c.w.number("SELECT count(*) FROM billing.place_end WHERE $1::uuid IS NOT NULL").await, 0);
    let r = c.price_as(&c.staff, json!({ "money": "here" })).await;
    assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some("amount_minor")), "an empty price is not free");
    c.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_that_changed_meanwhile_is_not_billed(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kid = c.kids(1).await[0];
    c.price(40_000).await;
    let q = c.quote(kid).await;
    c.price(45_000).await;
    let r = c.ask("POST", &c.path(), c.sale(kid, &q)).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (409, Some("price_changed")), "{}", r.body);
    // Without having seen a price at all, too.
    assert_eq!(c.ask("POST", &c.path(), json!({ "person_id": kid, "payer_id": c.ada, "agreed": true })).await.status, 409);
    assert_eq!((c.w.owes(0).await, c.detail().await["taken"].as_i64()), (0, Some(0)));
    // The same request again, under the same key, is answered and bills nothing more.
    let q = c.quote(kid).await;
    let again = Client { app: c.w.app.clone(), headers: c.staff.headers.clone() }.with("idempotency-key", "one-press");
    let one = again.send("POST", &c.path(), Some(c.sale(kid, &q))).await;
    let two = again.send("POST", &c.path(), Some(c.sale(kid, &q))).await;
    assert_eq!((one.status.as_u16(), &one.body), (201, &two.body));
    assert_eq!(c.w.owes(0).await, 45_000);
    // Credit pays a new bill first, and the quote says so.
    c.ok("POST", &format!("/v1/billing/accounts/{}/credit", c.w.accounts[0]), json!({ "amount_minor": 50_000, "reason": "Closed for a week" })).await;
    let q = c.quote(c.ada).await;
    let left = q["left_minor"].as_i64().unwrap();
    c.ok("POST", &c.path(), c.sale(c.ada, &q)).await;
    let open: i64 = c.w.number("SELECT open_minor::bigint FROM billing.invoice_standing WHERE club_id = $1 ORDER BY number DESC LIMIT 1").await;
    assert_eq!(open, left);
    c.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_never_sells_a_place_and_rights_are_asked_at_the_club(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kids = c.kids(2).await;
    let key = with_key(&c.w.app, &["schedule.read", "schedule.write", "bookings.write", "billing.read", "billing.write", "people.read"]).await;
    assert_eq!(c.price_as(&key, json!({ "money": "here", "amount_minor": 1 })).await.status, 403);
    // Without a price a key enrolls as before.
    assert_eq!(send(&key, "POST", &c.path(), json!({ "person_id": kids[0] }), None).await.status, 201);
    // With everything a person would send, the payer's word too, a key gets no place and makes no bill.
    c.price(35_000).await;
    let q = c.quote(kids[1]).await;
    assert!(q["agreement"].is_string() && q["seen"].is_string() && q["payer_id"].is_string() && q["why_not"].is_null(), "{q}");
    let r = send(&key, "POST", &c.path(), c.sale(kids[1], &q), None).await;
    let made = "SELECT (SELECT count(*) FROM billing.invoice WHERE club_id = $1) + (SELECT count(*) FROM billing.place)";
    assert_eq!((r.status.as_u16(), c.w.number(made).await, c.detail().await["taken"].as_i64()), (403, 0, Some(1)), "{}", r.body);
    // Also for an account that is billed by invoice, and also when it is free.
    let account = format!("/v1/billing/accounts/{}", c.w.accounts[0]);
    let version = c.get(&account).await["version"].as_i64();
    let r = send(&c.staff, "PATCH", &account, json!({ "collect": "invoice" }), version).await;
    assert_eq!(r.status, 200, "{}", r.body);
    for minor in [40_000, 0] {
        c.price(minor).await;
        let q = c.quote(kids[1]).await;
        assert_eq!(send(&key, "GET", &format!("/v1/programs/{}/quote?person_id={}", c.program, kids[1]), Value::Null, None).await.status, 403);
        let mut waits = c.sale(kids[1], &q);
        waits["or_wait"] = json!(true);
        for body in [json!({ "person_id": kids[1] }), c.sale(kids[1], &q), waits, json!({ "person_id": kids[1], "outside": true, "paid_how": "Paid there" })] {
            assert_eq!(send(&key, "POST", &c.path(), body, None).await.status, 403);
        }
    }
    c.price(40_000).await;
    // The front desk sells at the price there is, sees the bill, and neither changes the price nor calls it paid elsewhere.
    let desk = with_person(&c.w.app, AT_THE_DESK).await;
    assert_eq!(c.price_as(&desk, json!({ "money": "here", "amount_minor": 1 })).await.status, 403);
    assert_eq!(send(&desk, "POST", &c.path(), json!({ "person_id": kids[1], "outside": true, "paid_how": "Paid there" }), None).await.status, 403);
    let q = c.quote(kids[1]).await;
    assert_eq!(q["agreement"], Value::Null, "whoever gets invoices is never charged automatically");
    let made = send(&desk, "POST", &c.path(), c.sale(kids[1], &q), None).await;
    assert_eq!((made.status.as_u16(), &made.body["place"]["how"]), (201, &json!("billed")), "{}", made.body);
    let bill = format!("/v1/invoices/{}/keep", made.body["place"]["invoice_id"].as_str().unwrap());
    assert_eq!(send(&desk, "POST", &bill, json!({}), None).await.status, 403);
    // Whoever does not see the club's bills sees no money in the program.
    let coach = with_person(&c.w.app, &["schedule.read"]).await;
    let seen = coach.get(&format!("/v1/programs/{}", c.program)).await.body;
    assert!(seen["enrolments"].as_array().unwrap().iter().all(|e| e["place"].is_null()), "{seen}");
    assert_eq!(coach.get(&format!("/v1/programs/{}/quote?person_id={}", c.program, kids[1])).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_billed_while_another_system_still_charges_them(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kid = c.kids(1).await[0];
    c.price(40_000).await;
    charged_elsewhere(&c.w.pool, true).await;
    let q = c.quote(kid).await;
    assert!(q["why_not"].as_str().unwrap().contains("Paid outside Harbor"), "{q}");
    let r = c.ask("POST", &c.path(), c.sale(kid, &q)).await;
    assert_eq!((r.status.as_u16(), c.w.owes(0).await), (409, 0), "{}", r.body);
    // It is written down as paid there, and how.
    let outside = |how: Value| json!({ "person_id": kid, "outside": true, "paid_how": how });
    assert_eq!(c.ask("POST", &c.path(), outside(Value::Null)).await.status, 422);
    let made = c.ok("POST", &c.path(), outside(json!("Paid in the old system"))).await;
    assert_eq!((&made["place"]["how"], c.w.owes(0).await), (&json!("outside"), 0));
    assert_eq!(c.w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_place_is_sold_and_billed_once(pool: PgPool) {
    let c = Club::new(pool, &["good", "good"]).await;
    c.price(40_000).await;
    let kids = c.kids(8).await;
    let mut sales = Vec::new();
    for kid in &kids {
        let q = c.quote(*kid).await;
        sales.push(c.sale(*kid, &q));
    }
    let path = c.path();
    let all = futures_util::future::join_all(sales.into_iter().map(|s| c.ask("POST", &path, s))).await;
    assert_eq!(all.iter().filter(|r| r.status == 201).count(), 2, "{:?}", all.iter().map(|r| r.status.as_u16()).collect::<Vec<_>>());
    assert_eq!((c.w.owes(0).await, c.w.number("SELECT count(*) FROM billing.place WHERE club_id = $1").await), (80_000, 2));
    // Whoever waits is not moved up by itself, since nobody agreed to pay. The place is kept for them, and billed when they take it.
    let enrolled = c.detail().await["enrolments"].clone();
    let taken: Vec<&str> = enrolled.as_array().unwrap().iter().map(|e| e["person_id"].as_str().unwrap()).collect();
    let rest: Vec<Uuid> = kids.iter().filter(|k| !taken.contains(&k.to_string().as_str())).copied().collect();
    for kid in &rest[..2] {
        let waits = c.ok("POST", &path, json!({ "person_id": kid, "or_wait": true })).await;
        assert_eq!((&waits["state"], &waits["place"]), (&json!("waiting"), &Value::Null));
    }
    c.end(&enrolled[0]).await;
    assert_eq!((c.detail().await["taken"].as_i64(), c.w.owes(0).await), (Some(1), 80_000));
    // It is kept for the first in line, so neither the second nor somebody new gets it.
    for kid in [rest[1], rest[2]] {
        let q = c.quote(kid).await;
        let r = c.ask("POST", &path, c.sale(kid, &q)).await;
        assert!(r.status == 409 && r.body["detail"].as_str().unwrap().contains("is kept for Kid Moss"), "{}", r.body);
    }
    let given = c.sold(rest[0]).await;
    assert_eq!((&given["state"], &given["place"]["how"], c.w.owes(0).await), (&json!("enrolled"), &json!("billed"), 120_000));
    c.w.sound().await;
}

/// The day a place ends its bill stops being charged by itself: no part, no debt, no try again, and no reminder. Other bills go on,
/// and are charged once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_charged_for_an_ended_place_until_somebody_decides(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    c.retries_at_once().await;
    c.price(40_000).await;
    let kids = c.kids(2).await;
    let first = c.sold(kids[0]).await;
    let ended = c.end(&first).await;
    assert_eq!(ended["state"], "cancelled");
    let bill = c.invoice(&first).await;
    assert!(bill["place"]["waits_since"].is_string(), "{bill}");
    c.days(10).await;
    c.days(10).await;
    assert_eq!((c.w.provider_took().await, c.told().await, c.w.owes(0).await), (0, 0, 40_000));
    let list = c.get("/v1/invoices/page?where=undecided:is:yes").await;
    assert_eq!((list["rows"].as_array().unwrap().len(), list["rows"][0]["undecided_since"].is_string()), (1, true), "{list}");

    // Another bill of the same payer is charged, once and for itself only.
    c.sold(kids[1]).await;
    c.days(5).await;
    c.days(5).await;
    assert_eq!((c.w.provider_took().await, c.w.owes(0).await), (40_000, 40_000));
    assert_eq!(c.invoice(&first).await["open_minor"], 40_000, "the money went to the bill it was for");
    // Credit is not used on it either.
    c.ok("POST", &format!("/v1/billing/accounts/{}/credit", c.w.accounts[0]), json!({ "amount_minor": 1_000, "reason": "Closed for a day" })).await;
    c.days(3).await;
    assert_eq!((c.w.credit(0).await, c.w.owes(0).await, c.w.provider_took().await), (1_000, 40_000, 40_000));

    // The database refuses such a charge whatever asks for it, and lets a person take one.
    let insert = |cause: &str, bill: &str| {
        format!(
            "INSERT INTO billing.payment (id, club_id, account_id, invoice_id, method_id, how, amount_minor, currency, state, cause, actor) SELECT gen_random_uuid(), a.club_id, a.id, {bill}, m.id, 'card', 100, 'USD', 'sent', '{cause}', '{{\"kind\":\"harbor\"}}'
             FROM billing.account a JOIN billing.payment_method m ON m.account_id = a.id WHERE a.id = '{}'",
            c.w.accounts[0]
        )
    };
    let its = format!("'{}'", bill["id"].as_str().unwrap());
    for (cause, bill) in [("installment", its.as_str()), ("run", &its), ("retry", &its), ("retry", "NULL")] {
        let e = sqlx::raw_sql(sqlx::AssertSqlSafe(insert(cause, bill))).execute(&c.w.pool).await.unwrap_err();
        assert_eq!(e.as_database_error().unwrap().code().as_deref(), Some("HB041"), "{cause} {bill}: {e}");
    }
    c.ok("POST", "/v1/payments", json!({ "account_id": c.w.accounts[0], "amount_minor": 5_000, "how": "stored", "invoice_id": bill["id"], "again": true }))
        .await;
    assert_eq!((c.w.provider_took().await, c.invoice(&first).await["open_minor"].as_i64()), (45_000, Some(35_000)));

    // Kept: what is left is due as before, less the credit, and charged once.
    let kept = c.ok("POST", &format!("/v1/invoices/{}/keep", bill["id"].as_str().unwrap()), json!({})).await;
    assert_eq!(kept["place"]["waits_since"], Value::Null);
    assert_eq!(c.ask("POST", &format!("/v1/invoices/{}/keep", bill["id"].as_str().unwrap()), json!({})).await.status, 409);
    c.days(5).await;
    c.days(5).await;
    assert_eq!((c.w.owes(0).await, c.w.provider_took().await, c.w.credit(0).await), (0, 79_000, 0));
    c.w.sound().await;
}

/// The payer's membership goes to another club, and the bills of both places stay where the program is.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_bills_of_places_stay_when_the_payer_moves_club(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let there = club(c.w.app.clone(), "b", &["good"]).await;
    c.retries_at_once().await;
    c.price(40_000).await;
    let kids = c.kids(2).await;
    let (open, ended) = (c.sold(kids[0]).await, c.sold(kids[1]).await);
    c.end(&ended).await;

    let moves = NewChange {
        on: Some(month().0),
        reason: "Moved house".into(),
        reason_id: None,
        waive: true,
        change: Wanted::TransferClub { club_id: there.club, price_minor: None, take_price: false, shown: None },
    };
    let its = membership(&c.w, 0).await;
    let noon = month().0.and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap()).and_utc();
    let mut tx = c.w.pool.begin().await.unwrap();
    make_at(&mut tx, &actor(), its, &moves, noon).await.unwrap();
    tx.commit().await.unwrap();
    there.billed().await;

    // The new club bills the month of the membership, and nothing of a place.
    let billed: Vec<(Option<Uuid>, i64)> = sqlx::query_as(
        "SELECT l.membership_id, l.net_minor + l.tax_minor FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id JOIN billing.account a ON a.id = i.account_id
         WHERE a.person_id = $1 AND a.club_id = $2",
    )
    .bind(c.ada)
    .bind(there.club)
    .fetch_all(&c.w.pool)
    .await
    .unwrap();
    assert_eq!(billed, vec![(Some(its), 12_900)]);
    // Both bills and the card are still with the account they had. The card was given to this club alone.
    let on: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.account_id FROM billing.place p JOIN billing.invoice i ON i.id = p.invoice_id AND i.account_id = p.account_id AND i.club_id = p.club_id",
    )
    .fetch_all(&c.w.pool)
    .await
    .unwrap();
    assert_eq!(on, vec![c.w.accounts[0]; 2]);
    let cards: Vec<Uuid> =
        sqlx::query_scalar("SELECT m.account_id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1")
            .bind(c.ada)
            .fetch_all(&c.w.pool)
            .await
            .unwrap();
    assert_eq!(cards, vec![c.w.accounts[0]]);
    assert_eq!((c.w.owes(0).await, c.w.provider_took().await), (80_000, 0));

    // The club of the program goes on as before: it charges the open bill, and the other one waits until somebody decides.
    c.days(5).await;
    c.days(5).await;
    assert_eq!((c.w.owes(0).await, c.w.provider_took().await), (40_000, 40_000));
    assert_eq!(c.invoice(&open).await["open_minor"], 0);
    let waits = c.invoice(&ended).await;
    assert!(waits["open_minor"] == 40_000 && waits["place"]["waits_since"].is_string(), "{waits}");
    c.ok("POST", &format!("/v1/invoices/{}/keep", waits["id"].as_str().unwrap()), json!({})).await;
    c.days(5).await;
    c.days(5).await;
    assert_eq!((c.w.owes(0).await, c.w.provider_took().await), (0, 80_000));
    // The new club took the money of its own member alone.
    assert_eq!(there.provider_took().await, 12_900);
    c.w.sound().await;
    there.sound().await;
}

/// Staff may let somebody in late, but not into what is over.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_that_is_over_is_neither_given_nor_billed(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kids = c.kids(2).await;
    c.price(40_000).await;
    sqlx::query("UPDATE bookings.season SET starts_on = starts_on - 30 WHERE club_id = $1").bind(c.w.club).execute(&c.w.pool).await.unwrap();
    let on = |days: i64| today() + chrono::Duration::days(days);
    for (name, first, last) in [("Week 1", -20, -16), ("Week 2", -13, -9), ("Week 5", 10, 14)] {
        c.ok("POST", &format!("/v1/programs/{}/parts", c.program), json!({ "name": name, "starts_on": on(first), "ends_on": on(last) })).await;
    }
    // A choice without dates runs as long as what it is picked with.
    for name in ["Morning", "Afternoon"] {
        c.ok("POST", &format!("/v1/programs/{}/parts", c.program), json!({ "name": name, "choice": "Time of day" })).await;
    }
    let detail = c.detail().await;
    let part = |name: &str| detail["parts"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["id"].clone();
    let q = c.quote(kids[0]).await;
    let sale = |parts: Value| {
        let mut sale = c.sale(kids[0], &q);
        sale["part_ids"] = parts;
        sale["reason"] = json!("Asked for it");
        sale
    };
    let nothing =
        "SELECT (SELECT count(*) FROM billing.invoice WHERE club_id = $1) + (SELECT count(*) FROM bookings.enrolment) + (SELECT count(*) FROM billing.place)";
    for (parts, says) in [
        (json!([part("Week 1"), part("Afternoon")]), "Week 1 has ended."),
        (json!([part("Week 1"), part("Week 2"), part("Afternoon")]), "Week 1 and Week 2 have ended."),
    ] {
        let r = c.ask("POST", &c.path(), sale(parts)).await;
        assert_eq!((r.status.as_u16(), r.body["field"].as_str(), r.body["detail"].as_str()), (422, Some("person_id"), Some(says)), "{}", r.body);
        assert_eq!(c.w.number(nothing).await, 0);
    }
    // One part is over and one is still to come. What is billed are the days of the one that comes.
    let made = c.ok("POST", &c.path(), sale(json!([part("Week 1"), part("Week 5"), part("Afternoon")]))).await;
    assert_eq!((&made["place"]["how"], &made["place"]["total_minor"]), (&json!("billed"), &json!(40_000)));
    let place: (NaiveDate, NaiveDate) = sqlx::query_as("SELECT first_on, last_on FROM billing.place").fetch_one(&c.w.pool).await.unwrap();
    let line: (NaiveDate, NaiveDate) =
        sqlx::query_as("SELECT l.period_start, l.period_end FROM billing.invoice_line l JOIN billing.place p ON p.invoice_id = l.invoice_id")
            .fetch_one(&c.w.pool)
            .await
            .unwrap();
    assert_eq!((place, line), ((on(10), on(14)), (on(10), on(14))));
    // The same where Harbor asks for no money.
    assert_eq!(c.price_as(&c.staff, json!({ "money": "outside" })).await.status, 200);
    let late = json!({ "person_id": kids[1], "part_ids": [part("Week 1"), part("Morning")], "reason": "Asked for it" });
    let r = c.ask("POST", &c.path(), late).await;
    assert_eq!((r.status.as_u16(), r.body["detail"].as_str()), (422, Some("Week 1 has ended.")), "{}", r.body);
    assert_eq!(c.detail().await["taken"], 1);
}

/// A part may begin after its season has ended. The bill then names one day, and never a last day before the first.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_that_begins_after_the_season_is_billed_for_one_day(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    c.price(40_000).await;
    let late = today() + Days::new(70);
    let part = c.ok("POST", &format!("/v1/programs/{}/parts", c.program), json!({ "name": "Regatta", "starts_on": late })).await["parts"][0]["id"].clone();
    let kid = c.kids(1).await[0];
    let mut sale = c.sale(kid, &c.quote(kid).await);
    sale["part_ids"] = json!([part]);
    c.ok("POST", &c.path(), sale).await;
    let days: (NaiveDate, NaiveDate) = sqlx::query_as("SELECT first_on, last_on FROM billing.place").fetch_one(&c.w.pool).await.unwrap();
    assert_eq!(days, (late, late));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_takes_no_place_that_ends_before_it_begins(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    c.price(40_000).await;
    c.sold(c.kids(1).await[0]).await;
    let again = "INSERT INTO billing.place SELECT (jsonb_populate_record(p, jsonb_build_object('id', gen_random_uuid(), 'first_on', p.last_on + 1))).* FROM billing.place p";
    let e = sqlx::query(again).execute(&c.w.pool).await.unwrap_err();
    assert_eq!(e.as_database_error().unwrap().constraint(), Some("place_days"), "{e}");
}

/// Whoever waits for a week gets no place in it once the week is over, also when a place is free by then.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_moves_up_into_a_part_that_is_over(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kids = c.kids(2).await;
    c.price(40_000).await;
    sqlx::query("UPDATE bookings.season SET starts_on = starts_on - 30 WHERE club_id = $1").bind(c.w.club).execute(&c.w.pool).await.unwrap();
    let week = json!({ "name": "Week 3", "starts_on": today() + Days::new(3), "ends_on": today() + Days::new(7), "capacity": 1 });
    let week = c.ok("POST", &format!("/v1/programs/{}/parts", c.program), week).await["parts"][0]["id"].clone();
    let sale = |kid: Uuid, q: &Value| {
        let mut sale = c.sale(kid, q);
        sale["part_ids"] = json!([week]);
        sale["reason"] = json!("Asked for it");
        sale
    };
    let first = c.ok("POST", &c.path(), sale(kids[0], &c.quote(kids[0]).await)).await;
    let waits = c.ok("POST", &c.path(), json!({ "person_id": kids[1], "part_ids": [week], "or_wait": true })).await;
    assert_eq!((&waits["state"], &waits["place"]), (&json!("waiting"), &Value::Null), "{waits}");
    c.end(&first).await;
    sqlx::query("UPDATE bookings.offering_part SET starts_on = starts_on - 20, ends_on = ends_on - 20").execute(&c.w.pool).await.unwrap();
    let billed = sale(kids[1], &c.quote(kids[1]).await);
    let outside = json!({ "person_id": kids[1], "part_ids": [week], "paid_how": "Paid in cash", "reason": "Asked for it", "outside": true });
    for body in [billed, outside] {
        let r = c.ask("POST", &c.path(), body).await;
        assert_eq!((r.status.as_u16(), r.body["field"].as_str(), r.body["detail"].as_str()), (422, Some("person_id"), Some("Week 3 has ended.")), "{}", r.body);
    }
    let detail = c.detail().await;
    assert_eq!((&detail["taken"], detail["waitlist"].as_array().unwrap().len()), (&json!(0), 1), "{detail}");
    assert_eq!(c.w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 1, "only the bill of the first");
}

/// Somebody for whom it is paid outside Harbor, with the note how, and why staff let them in if they do.
fn paid_there(kid: Uuid, reason: Option<&str>) -> Value {
    let mut body = json!({ "person_id": kid, "outside": true, "or_wait": false, "reason": reason });
    body[HOW] = json!("In cash");
    body
}
const HOW: &str = "paid_how";

impl Club {
    /// With the payment note alone the rule stands, and nobody gets a place. With a reason they get it, and both texts are kept apart.
    async fn only_with_a_reason(&self, kid: Uuid, rule: &str, before: i64) {
        let places = "SELECT count(*) FROM billing.place WHERE club_id = $1";
        let no = self.ask("POST", &self.path(), paid_there(kid, None)).await;
        assert_eq!((no.status.as_u16(), no.body["field"].as_str()), (422, Some("person_id")), "the payment note let them in against: {rule}");
        assert!(no.body["detail"].as_str().unwrap().contains(rule), "{}", no.body["detail"]);
        assert_eq!(self.w.number(places).await, before);
        let made = self.ok("POST", &self.path(), paid_there(kid, Some("Asked in person"))).await;
        assert_eq!((&made["state"], &made["reason"]), (&json!("enrolled"), &json!("Asked in person")));
        assert_eq!((&made["place"]["how"], &made["place"]["paid_how"]), (&json!("outside"), &json!("In cash")));
        let kept: (Option<String>, Option<String>) =
            sqlx::query_as("SELECT reason, paid_how FROM billing.place WHERE person_id = $1").bind(kid).fetch_one(&self.w.pool).await.unwrap();
        assert_eq!(kept, (Some("Asked in person".into()), Some("In cash".into())));
        let wrote: Vec<(String, Value)> = sqlx::query_as(
            "SELECT action, jsonb_build_array(after -> 'reason', after -> 'paid_how') FROM platform.audit_log WHERE person_id = $1 AND (action = 'place.sold' OR action = 'enrolment.made' AND after ->> 'state' = 'enrolled') ORDER BY action",
        )
        .bind(kid)
        .fetch_all(&self.w.pool)
        .await
        .unwrap();
        let wrote: Vec<(&str, &Value)> = wrote.iter().map(|(action, texts)| (action.as_str(), texts)).collect();
        assert_eq!(wrote, [("enrolment.made", &json!(["Asked in person", null])), ("place.sold", &json!([null, "In cash"]))]);
    }
    /// The program is for twelve and older, and has this many places. Of the children only the first is younger.
    async fn for_older(&self, places: i32, kids: &[Uuid]) {
        sqlx::query("UPDATE bookings.offering SET min_age = 12, capacity = $1").bind(places).execute(&self.w.pool).await.unwrap();
        sqlx::query("UPDATE people.person SET birth_date = current_date - 5500 WHERE id = ANY($1)").bind(&kids[1..]).execute(&self.w.pool).await.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn how_it_is_paid_lets_nobody_in_who_is_too_young(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kids = c.kids(1).await;
    c.price(40_000).await;
    c.for_older(2, &kids).await;
    c.only_with_a_reason(kids[0], "outside the ages", 0).await;
    // Each text belongs to one thing.
    let kid = c.kids(1).await[0];
    for (body, field) in [
        (json!({ "person_id": kid, "outside": true, "reason": "Asked in person" }), "paid_how"),
        (json!({ "person_id": kid, "outside": true, "paid_how": "  ", "reason": "Asked in person" }), "paid_how"),
        (json!({ "person_id": kid, "paid_how": "In cash", "reason": "Asked in person" }), "paid_how"),
    ] {
        let no = c.ask("POST", &c.path(), body).await;
        assert_eq!((no.status.as_u16(), no.body["field"].as_str()), (422, Some(field)));
    }
    // What staff wrote can be taken away, and not changed.
    let other = sqlx::query("UPDATE billing.place SET paid_how = 'By check'").execute(&c.w.pool).await.unwrap_err();
    assert!(other.to_string().contains("what was sold stays as it was sold"), "{other}");
    sqlx::query("UPDATE billing.place SET paid_how = NULL, reason = NULL").execute(&c.w.pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn how_it_is_paid_passes_nobody_over_who_waits_longer(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kids = c.kids(4).await;
    c.price(40_000).await;
    sqlx::query("UPDATE bookings.offering SET capacity = 1").execute(&c.w.pool).await.unwrap();
    let first = c.sold(kids[0]).await;
    for kid in &kids[1..3] {
        let waits = c.ok("POST", &c.path(), json!({ "person_id": kid, "or_wait": true })).await;
        assert_eq!(waits["state"], "waiting");
    }
    c.end(&first).await;
    // Neither somebody new nor the second in the line.
    let new = c.ask("POST", &c.path(), paid_there(kids[3], None)).await;
    assert_eq!((new.status.as_u16(), new.body["detail"].as_str()), (422, Some("Somebody else has been waiting longer for this place.")));
    c.only_with_a_reason(kids[2], "waiting longer", 1).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn how_it_is_paid_is_no_reason_for_somebody_who_waited(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kids = c.kids(2).await;
    c.price(40_000).await;
    sqlx::query("UPDATE bookings.offering SET capacity = 1").execute(&c.w.pool).await.unwrap();
    let first = c.sold(kids[1]).await;
    let mut body = paid_there(kids[0], None);
    body["or_wait"] = json!(true);
    let waits = c.ok("POST", &c.path(), body).await;
    assert_eq!((&waits["state"], &waits["reason"], &waits["place"]), (&json!("waiting"), &Value::Null, &Value::Null), "nothing is paid while they wait");
    // The program is for older ones by now. Nobody moves up against that by themselves, also where no money is asked for.
    c.for_older(1, &kids).await;
    assert_eq!(c.price_as(&c.staff, json!({ "money": "outside" })).await.status, 200);
    c.end(&first).await;
    let detail = c.detail().await;
    assert_eq!((&detail["taken"], detail["waitlist"].as_array().unwrap().len()), (&json!(0), 1));
    c.price(40_000).await;
    c.only_with_a_reason(kids[0], "outside the ages", 1).await;
}

/// The usual case: a parent pays for two children in the same program. Each child has a bill, and ending one leaves the other alone.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_children_of_one_parent_have_a_bill_each(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    c.retries_at_once().await;
    let kids = c.kids(2).await;
    c.price(40_000).await;
    let older = c.sold(kids[0]).await;
    c.price(30_000).await;
    let younger = c.sold(kids[1]).await;
    let (first, second) = (c.invoice(&older).await, c.invoice(&younger).await);
    assert_ne!(first["id"], second["id"]);
    for (made, bill, kid, minor) in [(&older, &first, kids[0], 40_000), (&younger, &second, kids[1], 30_000)] {
        assert_eq!(made["place"]["payer_id"], json!(c.ada), "{made}");
        assert_eq!((bill["lines"].as_array().unwrap().len(), &bill["lines"][0]["person_id"], &bill["open_minor"]), (1, &json!(kid), &json!(minor)), "{bill}");
    }
    assert_eq!(c.w.owes(0).await, 70_000);

    c.end(&older).await;
    assert!(c.invoice(&older).await["place"]["waits_since"].is_string());
    assert_eq!((&c.invoice(&younger).await["place"]["waits_since"], &c.detail().await["taken"]), (&Value::Null, &json!(1)), "the other child stays");
    c.days(10).await;
    c.days(10).await;
    assert_eq!((c.w.provider_took().await, c.w.owes(0).await), (30_000, 40_000), "only the bill of the child who stays is charged, and once");
    assert_eq!((&c.invoice(&older).await["open_minor"], &c.invoice(&younger).await["open_minor"]), (&json!(40_000), &json!(0)));
    let list = c.get("/v1/invoices/page?where=undecided:is:yes").await;
    assert_eq!((list["rows"].as_array().unwrap().len(), &list["rows"][0]["id"]), (1, &first["id"]), "{list}");

    // All of it comes off: the parent owes nothing, and nothing is charged for it later.
    let off = json!({ "amount_minor": 40_000, "reason": "Never came" });
    c.ok("POST", &format!("/v1/invoices/{}/credit", first["id"].as_str().unwrap()), off).await;
    c.days(5).await;
    c.days(5).await;
    assert_eq!((c.w.provider_took().await, c.w.owes(0).await), (30_000, 0));
    c.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_plan_stops_when_the_place_ends_and_an_amount_off_decides_it(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    c.retries_at_once().await;
    c.price(40_000).await;
    let made = c.sold(c.kids(1).await[0]).await;
    let bill = format!("/v1/invoices/{}", made["place"]["invoice_id"].as_str().unwrap());
    let parts: Vec<Value> =
        [(0, 10_000), (10, 10_000), (20, 20_000)].iter().map(|(d, m)| json!({ "due_on": today() + Days::new(*d), "amount_minor": m })).collect();
    c.ok("POST", &format!("{bill}/installments"), json!({ "parts": parts })).await;
    c.a_day().await;
    assert_eq!(c.w.provider_took().await, 10_000);
    c.end(&made).await;
    let earlier = |days: i32| {
        let pool = c.w.pool.clone();
        async move {
            for sql in [
                "ALTER TABLE billing.installment DISABLE TRIGGER USER",
                "UPDATE billing.installment SET due_on = due_on - $1::int",
                "ALTER TABLE billing.installment ENABLE TRIGGER USER",
            ] {
                let q = sqlx::query(sql);
                if sql.contains("$1") { q.bind(days) } else { q }.execute(&pool).await.unwrap();
            }
        }
    };
    earlier(10).await;
    c.days(10).await;
    earlier(10).await;
    c.days(10).await;
    assert_eq!((c.w.provider_took().await, c.told().await), (10_000, 0), "no part of the plan is charged");
    // Half comes off, and what is left goes on.
    c.ok("POST", &format!("{bill}/credit"), json!({ "amount_minor": 15_000, "reason": "Left early" })).await;
    assert_eq!(c.get(&bill).await["place"]["waits_since"], Value::Null);
    c.days(4).await;
    c.days(4).await;
    assert_eq!((c.w.owes(0).await, c.w.provider_took().await), (0, 25_000));
    c.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_debt_ends_with_the_place_and_cancelling_a_program_stops_every_bill(pool: PgPool) {
    let c = Club::new(pool, &["declined"]).await;
    c.retries_at_once().await;
    c.price(40_000).await;
    for kid in c.kids(2).await {
        c.sold(kid).await;
    }
    c.days(10).await;
    let tried = "SELECT count(*) FROM billing.payment WHERE club_id = $1";
    let open = "SELECT count(*) FROM billing.debt_case WHERE club_id = $1 AND state = 'open'";
    let (tries, told) = (c.w.number(tried).await, c.told().await);
    assert!(tries > 0 && c.w.number(open).await == 1);
    let detail = c.detail().await;
    let mut body = detail.clone();
    body["state"] = json!("cancelled");
    body["reason"] = json!("The boats are being repaired");
    let r = send(&c.staff, "PUT", &format!("/v1/programs/{}", c.program), body, detail["version"].as_i64()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        (
            c.w.number(open).await,
            c.w.number("SELECT count(*) FROM billing.place_end x JOIN billing.invoice i ON i.id = x.invoice_id WHERE i.club_id = $1 AND decided_at IS NULL")
                .await
        ),
        (0, 2)
    );
    c.days(5).await;
    c.days(5).await;
    assert_eq!((c.w.number(tried).await, c.told().await, c.w.owes(0).await), (tries, told, 80_000));
}

/// The release before this one knows no prices. It cannot give a place away, and what it ends is stopped too.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_release_before_gives_no_place_away_and_ends_one_safely(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kids = c.kids(3).await;
    // With a program without a price it works as it did.
    let old = "INSERT INTO bookings.enrolment (id, offering_id, person_id, booked_by_id, state, starts_on, reason, waiting_since) VALUES ($1, $2, $3, NULL, $4, NULL, NULL, clock_timestamp())";
    let program: Uuid = c.program.parse().unwrap();
    let put = |kid: Uuid, state: &'static str| sqlx::query(old).bind(Uuid::now_v7()).bind(program).bind(kid).bind(state).execute(&c.w.pool);
    put(kids[0], "enrolled").await.unwrap();
    c.price(40_000).await;
    let e = put(kids[1], "enrolled").await.unwrap_err();
    assert_eq!(e.as_database_error().unwrap().code().as_deref(), Some("HB042"), "{e}");
    let sold = c.sold(kids[1]).await;
    put(kids[2], "waiting").await.unwrap();
    let cancel = "UPDATE bookings.enrolment SET state = 'cancelled', reason = coalesce($2, reason), version = version + 1, updated_at = now() WHERE id = $1";
    sqlx::query(cancel).bind(id(&sold).parse::<Uuid>().unwrap()).bind("Moves away").execute(&c.w.pool).await.unwrap();
    assert!(c.invoice(&sold).await["place"]["waits_since"].is_string());
    let e = sqlx::query("UPDATE bookings.enrolment SET state = 'enrolled' WHERE state = 'waiting'").execute(&c.w.pool).await.unwrap_err();
    assert_eq!(e.as_database_error().unwrap().code().as_deref(), Some("HB042"), "{e}");
    c.days(10).await;
    assert_eq!(c.w.provider_took().await, 0);
}

/// Tries each statement by itself and takes it back, so that one that is allowed hides no other. Gives those that were allowed.
async fn went_through(pool: &PgPool, statements: &[&'static str]) -> Vec<&'static str> {
    let mut went = Vec::new();
    for sql in statements {
        let mut tx = pool.begin().await.unwrap();
        if sqlx::raw_sql(*sql).execute(&mut *tx).await.is_ok() && sqlx::raw_sql("SET CONSTRAINTS ALL IMMEDIATE").execute(&mut *tx).await.is_ok() {
            went.push(*sql);
        }
        tx.rollback().await.unwrap();
    }
    went
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_sold_stays_as_it_was_sold(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    c.price(40_000).await;
    let sold = c.sold(c.kids(1).await[0]).await;
    let went = went_through(
        &c.w.pool,
        &[
            "UPDATE billing.place SET total_minor = 1",
            "UPDATE billing.place SET reason = 'x'",
            // A place in a program always has its person.
            "UPDATE billing.place SET person_id = NULL",
            "DELETE FROM billing.place",
            "UPDATE billing.price SET amount_minor = 1",
            "UPDATE billing.price SET ended_at = now(), ended_by = '{}', amount_minor = 1",
            "DELETE FROM billing.price",
            "TRUNCATE billing.place CASCADE",
        ],
    )
    .await;
    assert!(went.is_empty(), "went through: {went:#?}");
    c.end(&sold).await;
    let bill = sold["place"]["invoice_id"].as_str().unwrap();
    c.ok("POST", &format!("/v1/invoices/{bill}/keep"), json!({})).await;
    let went =
        went_through(&c.w.pool, &["UPDATE billing.place_end SET decided_at = NULL, decided = NULL, decided_by = NULL", "DELETE FROM billing.place_end"]).await;
    assert!(went.is_empty(), "went through: {went:#?}");
}

/// Two records of the payer, and two of the child, become one each. The bill and the place move with them.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_place_and_its_bill_move_when_two_records_become_one(pool: PgPool) {
    let c = Club::new(pool, &["good", "good"]).await;
    c.price(40_000).await;
    let kids = c.kids(2).await;
    c.sold(kids[1]).await;
    let other: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(c.w.accounts[1]).fetch_one(&c.w.pool).await.unwrap();
    let join = async |keep: Uuid, gone: Uuid| {
        let look = c.staff.get(&format!("/v1/people/{keep}/merge/{gone}")).await;
        let body = json!({ "other_id": gone, "other_version": look.body["other"]["version"], "reason": "Same person" });
        (look.body.clone(), send(&c.staff, "POST", &format!("/v1/people/{keep}/merge"), body, look.body["keep"]["version"].as_i64()).await)
    };
    let (_, r) = join(kids[0], kids[1]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let whose: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.place").fetch_one(&c.w.pool).await.unwrap();
    assert_eq!(whose, kids[0]);
    let (look, r) = join(other, c.ada).await;
    let place: (Uuid, Uuid) = sqlx::query_as("SELECT p.account_id, i.account_id FROM billing.place p JOIN billing.invoice i ON i.id = p.invoice_id")
        .fetch_one(&c.w.pool)
        .await
        .unwrap();
    assert_eq!(place.0, place.1, "the place is with whoever has the bill: {look} {}", r.body);
    if r.status == 200 {
        assert_eq!(place.0, c.w.accounts[1]);
    }
    // Two billed places in one program are for a person to sort out first.
    let q = c.quote(kids[1]).await;
    assert!(q["seen"].is_string());
    let more = c.kids(1).await[0];
    c.sold(more).await;
    let (look, r) = join(kids[0], more).await;
    assert!(r.status == 409 || r.status == 422, "{look} {}", r.body);
    assert!(look.to_string().contains("there is a bill for one of the places"), "{look}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_goes_along_into_the_next_season_and_a_team_needs_a_place_first(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    c.price(40_000).await;
    let detail = c.detail().await;
    let next = c
        .ok("POST", &format!("/v1/seasons/{}/roll", detail["season_id"].as_str().unwrap()), json!({ "name": "Spring", "starts_on": today() + Days::new(90) }))
        .await;
    let seasons = c.get(&format!("/v1/seasons?club_id={}", c.w.club)).await;
    let copy = seasons.as_array().unwrap().iter().find(|s| s["id"] == next["season"]["id"]).unwrap()["offerings"][0].clone();
    assert_eq!((&copy["money"], &copy["price"]["amount_minor"]), (&json!("here"), &json!(40_000)));
    assert_ne!(copy["price"]["id"], detail["price"]["id"]);

    let mut league = detail.clone();
    league["team_size"] = json!(4);
    let r = send(&c.staff, "PUT", &format!("/v1/programs/{}", c.program), league, detail["version"].as_i64()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let kid = c.kids(1).await[0];
    let team = json!({ "name": "Gulls", "captain_id": kid });
    let r = c.ask("POST", &format!("/v1/programs/{}/teams", c.program), team.clone()).await;
    assert!(r.status == 409 && r.body["detail"].as_str().unwrap().contains("Enroll them in the program first"), "{}", r.body);
    c.sold(kid).await;
    c.ok("POST", &format!("/v1/programs/{}/teams", c.program), team).await;
}

/// No program can say yet what comes back when a place is given up, so no member of a real club agrees to pay for one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_of_a_real_club_cannot_buy_a_place_yet(pool: PgPool) {
    let c = Club::new(pool, &["good"]).await;
    let kid = c.kids(1).await[0];
    let site = Site {
        id: Uuid::now_v7(),
        name: "Tidewater".into(),
        key: "k".into(),
        origins: vec![],
        redirects: vec![],
        scopes: vec!["bookings".into(), "billing".into()],
        clubs: None,
        may_join: true,
        run_by: None,
        needs_key: false,
        has_secret: false,
    };
    let ada = Member { id: c.ada, name: "Ada".into(), session: Uuid::now_v7(), scopes: site.scopes.clone(), site, proved_at: Utc::now() };
    let program: Uuid = c.program.parse().unwrap();
    for price in [40_000, 0] {
        c.price(price).await;
        let q = c.quote(kid).await;
        for or_wait in [false, true] {
            let n = NewEnrolment {
                person_id: kid,
                booked_by_id: Some(c.ada),
                payer_id: Some(c.ada),
                seen: q["seen"].as_str().map(Into::into),
                agreed: true,
                or_wait,
                ..NewEnrolment::default()
            };
            let mut tx = c.w.pool.begin().await.unwrap();
            let no = programs::take(&c.w.app, &mut tx, Seller::Member(&ada), program, &n).await.map(|e| e.id);
            tx.commit().await.unwrap();
            assert!(format!("{:?}", no.unwrap_err()).contains("This program can't be bought here yet. Please ask the front desk."));
        }
    }
    assert_eq!((c.w.owes(0).await, c.detail().await["taken"].as_i64()), (0, Some(0)));
    assert_eq!(c.w.number("SELECT count(*) FROM billing.place WHERE club_id = $1").await, 0);
    assert_eq!(c.w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 0);
}
