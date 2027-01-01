//! Gift cards that pay at the desk: never more than is on them, and back to the same card.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, club, send, world};
use common::{Client, Reply, app, with_key, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

struct Shop {
    w: World,
    desk: Client,
    towel: Value,
    /// Who holds the first account.
    ada: Uuid,
}

async fn asks(who: &Client, path: &str, body: Value) -> Reply {
    send(who, "POST", path, body, None).await
}

/// A club that takes gift cards and checks, with a towel for 5.00 and somebody at the desk.
async fn shop(pool: PgPool) -> Shop {
    let w = world(app(pool), &["good", ""]).await;
    let manager = with_person(&w.app, &["desk.use", "access.manage"]).await;
    let ways = send(&manager, "PUT", "/v1/desk/pay-methods", json!({ "club_id": w.club, "methods": ["gift_card", "check"] }), None).await;
    assert_eq!(ways.status, 200, "{}", ways.body);
    let towel = json!({ "club_id": w.club, "name": "Towel", "barcodes": [], "price_minor": 500, "tax_rate": 0, "counted": false });
    let towel = asks(&manager, "/v1/stock", towel).await.body["id"].clone();
    let ada = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    Shop { desk: with_person(&w.app, &["desk.use"]).await, w, towel, ada }
}

impl Shop {
    /// The code of a new card with this much on it.
    async fn card(&self, amount: i64) -> String {
        let made = json!({ "account_id": self.w.accounts[0], "amount_minor": amount, "how": "cash" });
        self.w.done("POST", "/v1/billing/gift-cards", made).await["code"].as_str().unwrap().to_string()
    }

    fn sale(&self, quantity: i64, payments: Value) -> Value {
        json!({ "club_id": self.w.club, "lines": [{ "item_id": self.towel, "quantity": quantity, "unit_minor": 500 }], "payments": payments })
    }

    async fn sells(&self, quantity: i64, payments: Value) -> Reply {
        asks(&self.desk, "/v1/desk/sales", self.sale(quantity, payments)).await
    }

    async fn returns(&self, who: &Client, sold: &Value, quantity: i64, payments: Value) -> Reply {
        let line = json!([{ "line_id": sold["lines"][0]["id"], "quantity": quantity, "to_shelf": false }]);
        asks(who, &format!("/v1/desk/sales/{}/returns", sold["id"].as_str().unwrap()), json!({ "reason": "Torn", "lines": line, "payments": payments })).await
    }

    /// What is left on every card of the club, which the books agree with.
    async fn left(&self) -> i64 {
        let left = self.w.number("SELECT coalesce(sum(m.amount_minor), 0)::bigint FROM billing.gift_card_move m JOIN billing.gift_card g ON g.id = m.gift_card_id WHERE g.club_id = $1").await;
        let booked =
            self.w.number("SELECT coalesce(-sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'gift_cards'").await;
        assert_eq!(left, booked);
        left
    }

    async fn looks(&self, code: &str) -> Reply {
        asks(&self.desk, "/v1/desk/gift-cards/look", json!({ "club_id": self.w.club, "code": code })).await
    }
}

fn gift(code: &str, amount: i64) -> Value {
    json!({ "method": "gift_card", "amount_minor": amount, "code": code })
}

fn check(amount: i64) -> Value {
    json!({ "method": "check", "amount_minor": amount, "reference": "1042" })
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_gift_card_pays_a_sale_and_gets_back_what_it_paid(pool: PgPool) {
    let s = shop(pool).await;
    let code = s.card(1_200).await;
    let seen = s.looks(&code.to_lowercase().replace(' ', "")).await;
    let ends = &code[code.len() - 4..];
    assert_eq!((seen.status.as_u16(), &seen.body), (200, &json!({ "ends_with": ends, "left_minor": 1_200, "currency": "USD" })));

    let more = s.sells(3, json!([gift(&code, 1_500)])).await;
    assert_eq!((more.status.as_u16(), s.left().await), (409, 1_200), "more than is on it: {}", more.body);
    assert_eq!(more.body["detail"], "Only 12.00 USD is left on this gift card.");
    let twice = s.sells(3, json!([gift(&code, 800), gift(&code, 700)])).await;
    assert_eq!((twice.status.as_u16(), s.left().await), (409, 1_200), "two parts count together: {}", twice.body);

    // As far as it goes, and the rest another way.
    let sold = s.sells(3, json!([gift(&code, 1_200), check(300)])).await;
    assert_eq!((sold.status.as_u16(), s.left().await), (201, 0), "{}", sold.body);
    let paid = &sold.body["payments"][0];
    assert_eq!((&paid["method"], &paid["reference"], &paid["left_minor"]), (&json!("gift_card"), &json!(ends), &json!(1_200)));
    assert_eq!(s.looks(&code).await.body["detail"], "Nothing is left on this gift card.");

    let card = |amount: i64| json!({ "method": "gift_card", "amount_minor": amount, "gift_card_id": paid["gift_card_id"] });
    let refunds = with_person(&s.w.app, &["desk.use", "billing.refund"]).await;
    // Never more than it paid, whoever asks.
    assert_eq!(s.returns(&s.desk, &sold.body, 3, json!([card(1_500)])).await.status, 403);
    for more in [json!([card(1_500)]), json!([card(1_200), card(300)])] {
        let no = s.returns(&refunds, &sold.body, 3, more).await;
        assert_eq!((no.status.as_u16(), s.left().await), (422, 0), "{}", no.body);
    }
    let some = s.returns(&s.desk, &sold.body, 2, json!([card(1_000)])).await;
    assert_eq!((some.status.as_u16(), s.left().await), (201, 1_000), "{}", some.body);
    let no = s.returns(&refunds, &sold.body, 1, json!([card(500)])).await;
    assert_eq!((no.status.as_u16(), s.left().await), (422, 1_000), "only 2.00 of it is left to give back: {}", no.body);
    let rest = s.returns(&s.desk, &sold.body, 1, json!([card(200), check(300)])).await;
    assert_eq!((rest.status.as_u16(), s.left().await), (201, 1_200), "{}", rest.body);
    assert_eq!(s.returns(&s.desk, &sold.body, 1, json!([card(200), check(300)])).await.status, 409);

    // What came back can be spent, and the code of the card is written down nowhere.
    assert_eq!(s.sells(2, json!([gift(&code, 1_000)])).await.status, 201);
    let plain = code.replace(' ', "");
    for table in ["desk.sale_payment", "platform.request_key", "platform.audit_log", "platform.outbox_event"] {
        let sql = format!("SELECT count(*) FROM {table} t WHERE replace(t::text, ' ', '') LIKE '%' || $1 || '%'");
        let found: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&plain).fetch_one(&s.w.pool).await.unwrap();
        assert_eq!(found, 0, "{table}");
    }
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_gift_card_that_does_not_fit_is_refused_with_the_reason(pool: PgPool) {
    let s = shop(pool).await;
    let there = club(s.w.app.clone(), "b", &["good"]).await;
    let made = json!({ "account_id": there.accounts[0], "amount_minor": 5_000, "how": "cash" });
    let far = there.done("POST", "/v1/billing/gift-cards", made).await["code"].as_str().unwrap().to_string();
    let name: String = sqlx::query_scalar("SELECT name FROM platform.club WHERE id = $1").bind(there.club).fetch_one(&s.w.pool).await.unwrap();
    let foreign = s.card(5_000).await;
    sqlx::query("UPDATE billing.gift_card SET currency = 'CAD' WHERE ends_with = $1 AND club_id = $2")
        .bind(&foreign[foreign.len() - 4..])
        .bind(s.w.club)
        .execute(&s.w.pool)
        .await
        .unwrap();
    let bill = json!({ "account_id": s.w.accounts[1], "amount_minor": 5_000, "how": "bill" });
    let unpaid = s.w.done("POST", "/v1/billing/gift-cards", bill).await["code"].as_str().unwrap().to_string();
    let before = s.left().await;
    for (code, says) in [
        (far.as_str(), format!("This gift card can only be used at {name}.")),
        (&foreign, "This gift card is in another currency.".into()),
        (&unpaid, "This gift card has not been paid for yet.".into()),
        ("AAAA AAAA AAAA AAAA", "No gift card has this code.".into()),
    ] {
        for no in [s.sells(1, json!([gift(code, 500)])).await, s.looks(code).await] {
            assert!([409, 422].contains(&no.status.as_u16()), "{}", no.status);
            assert_eq!(no.body["detail"], says);
        }
    }
    let none = s.sells(1, json!([{ "method": "gift_card", "amount_minor": 500, "reference": "7QKX" }])).await;
    assert_eq!((none.status.as_u16(), &none.body["field"]), (422, &json!("code")));

    // Money that came another way never lands on a card, and one card never gets back what another paid.
    let (one, two) = (s.card(500).await, s.card(500).await);
    let refunds = with_person(&s.w.app, &["desk.use", "billing.refund"]).await;
    let (by_card, by_other, by_check) =
        (s.sells(1, json!([gift(&one, 500)])).await, s.sells(1, json!([gift(&two, 500)])).await, s.sells(1, json!([check(500)])).await);
    let other = json!([{ "method": "gift_card", "amount_minor": 500, "gift_card_id": by_other.body["payments"][0]["gift_card_id"] }]);
    for sold in [&by_card.body, &by_check.body] {
        let no = s.returns(&refunds, sold, 1, other.clone()).await;
        assert_eq!((no.status.as_u16(), &no.body["detail"]), (422, &json!("Only the part paid with a gift card can be refunded to it.")));
    }
    let no = s.returns(&refunds, &by_check.body, 1, json!([gift(&one, 500)])).await;
    assert_eq!(no.status, 422, "{}", no.body);
    assert_eq!(s.left().await, before);

    // A key neither looks, nor pays, nor gives back.
    let key = with_key(&s.w.app, &["desk.use", "billing.write"]).await;
    let code = s.card(500).await;
    let own = json!([{ "method": "gift_card", "amount_minor": 500, "gift_card_id": by_card.body["payments"][0]["gift_card_id"] }]);
    assert_eq!(asks(&key, "/v1/desk/gift-cards/look", json!({ "club_id": s.w.club, "code": code })).await.status, 403);
    assert_eq!(asks(&key, "/v1/desk/sales", s.sale(1, json!([gift(&code, 500)]))).await.status, 403);
    assert_eq!(s.returns(&key, &by_card.body, 1, own).await.status, 403);
    assert_eq!(s.left().await, before + 500);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_desks_never_spend_the_same_gift_card_twice(pool: PgPool) {
    let s = shop(pool).await;
    let code = s.card(800).await;
    let (a, b) = tokio::join!(s.sells(1, json!([gift(&code, 500)])), s.sells(1, json!([gift(&code, 500)])));
    let mut both = [a.status.as_u16(), b.status.as_u16()];
    both.sort_unstable();
    assert_eq!((both, s.left().await), ([201, 409], 300), "{} {}", a.body, b.body);

    // The desk and the office at the same time.
    s.w.done("POST", "/v1/invoices", json!({ "account_id": s.w.accounts[1], "lines": [{ "description": "Locker", "amount_minor": 300 }] })).await;
    let path = format!("/v1/billing/accounts/{}/gift-card", s.w.accounts[1]);
    let (sold, used) = tokio::join!(s.sells(1, json!([gift(&code, 300), check(200)])), s.w.ask("POST", &path, json!({ "code": code })));
    assert_eq!((u8::from(sold.status == 201) + u8::from(used.status == 200), s.left().await), (1, 0), "{} {}", sold.body, used.body);

    // The same two cards in another order never wait for each other.
    let (one, two) = (s.card(5_000).await, s.card(5_000).await);
    for _ in 0..8 {
        let (a, b) = tokio::join!(s.sells(1, json!([gift(&one, 200), gift(&two, 300)])), s.sells(1, json!([gift(&two, 300), gift(&one, 200)])));
        assert_eq!((a.status.as_u16(), b.status.as_u16()), (201, 201), "{} {}", a.body, b.body);
    }
    assert_eq!(s.left().await, 10_000 - 16 * 500);

    // Pressed once and sent twice, it pays once. Returned from two desks, it gets back once.
    let again = with_person(&s.w.app, &["desk.use"]).await.with("idempotency-key", &Uuid::now_v7().to_string());
    let body = s.sale(1, json!([gift(&one, 500)]));
    let (a, b) = (again.send("POST", "/v1/desk/sales", Some(body.clone())).await, again.send("POST", "/v1/desk/sales", Some(body)).await);
    assert_eq!((a.status.as_u16(), &a.body["id"], s.left().await), (201, &b.body["id"], 1_500));
    let back = json!([{ "method": "gift_card", "amount_minor": 500, "gift_card_id": a.body["payments"][0]["gift_card_id"] }]);
    let (x, y) = tokio::join!(s.returns(&s.desk, &a.body, 1, back.clone()), s.returns(&s.desk, &a.body, 1, back.clone()));
    let mut both = [x.status.as_u16(), y.status.as_u16()];
    both.sort_unstable();
    assert_eq!((both, s.left().await), ([201, 409], 2_000));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_gift_card_pays_what_somebody_owes_at_the_desk(pool: PgPool) {
    let s = shop(pool).await;
    let code = s.card(5_000).await;
    s.w.done("POST", "/v1/invoices", json!({ "account_id": s.w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 3_000 }] })).await;
    let pays = async |owed: i64, payments: Value| {
        asks(&s.desk, "/v1/desk/payments", json!({ "club_id": s.w.club, "person_id": s.ada, "payments": payments, "owed_minor": owed })).await
    };
    let more = pays(3_000, json!([gift(&code, 5_000)])).await;
    assert_eq!((more.status.as_u16(), s.left().await, s.w.owes(0).await), (422, 5_000, 3_000), "{}", more.body);
    let part = pays(3_000, json!([gift(&code, 1_000)])).await;
    assert_eq!((part.status.as_u16(), s.left().await, s.w.owes(0).await), (201, 4_000, 2_000), "{}", part.body);
    let stale = pays(3_000, json!([gift(&code, 1_000)])).await;
    assert_eq!((stale.status.as_u16(), s.left().await), (409, 4_000), "the screen is from before: {}", stale.body);
    let twice = pays(2_000, json!([gift(&code, 1_000)])).await;
    assert_eq!((twice.status.as_u16(), &twice.body["field"], s.left().await), (422, &json!("again"), 4_000), "{}", twice.body);
    let rest = pays(2_000, json!([gift(&code, 1_500), check(500)])).await;
    assert_eq!((rest.status.as_u16(), s.left().await, s.w.owes(0).await, s.w.credit(0).await), (201, 2_500, 0, 0), "{}", rest.body);
    // The card is not a payment that could be refunded or put in the bank. The check is.
    let taken = s.w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND how <> 'cash'").await;
    assert_eq!(taken, 1);
    s.w.sound().await;
}

/// The database holds the same line for whatever writes to it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_refuses_to_give_a_card_more_than_it_paid(pool: PgPool) {
    let s = shop(pool).await;
    let code = s.card(1_000).await;
    let sold = s.sells(1, json!([gift(&code, 500)])).await.body;
    let card: Uuid = sold["payments"][0]["gift_card_id"].as_str().unwrap().parse().unwrap();
    let sale: Uuid = sold["id"].as_str().unwrap().parse().unwrap();
    for (amount, moved) in [(600i64, 600i64), (500, 400)] {
        let mut tx = s.w.pool.begin().await.unwrap();
        let (back, off) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query("INSERT INTO desk.sale (id, club_id, kind, returns_id, currency, net_minor, tax_minor, total_minor, reason, sold_on, actor) VALUES ($1, $2, 'return', $3, 'USD', $4, 0, $4, 'Torn', current_date, '{}')")
            .bind(back)
            .bind(s.w.club)
            .bind(sale)
            .bind(amount)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO billing.gift_card_move (id, gift_card_id, amount_minor, kind, actor) VALUES ($1, $2, $3, 'given_back', '{}')")
            .bind(off)
            .bind(card)
            .bind(moved)
            .execute(&mut *tx)
            .await
            .unwrap();
        let paid = sqlx::query("INSERT INTO desk.sale_payment (id, sale_id, method, amount_minor, gift_card_move_id) VALUES ($1, $2, 'gift_card', $3, $4)")
            .bind(Uuid::now_v7())
            .bind(back)
            .bind(amount)
            .bind(off)
            .execute(&mut *tx)
            .await;
        assert!(paid.is_err(), "{amount} with {moved}");
    }
}
