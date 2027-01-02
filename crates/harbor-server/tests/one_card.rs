//! One stored card at several clubs of one payer is one card, for every limit and for every reason to stop.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::collections::HashMap;
use std::time::Duration;

use adyen_help::{ACCOUNT, Fake, bring, files};
use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, club, payer_first, send};
use common::{Browser, app, with_person};
use harbor::app::{App, Work};
use harbor::billing::payments::{Heard, heard, left_waiting, tell};
use harbor::billing::provider::{About, Answer, Ask, Notice, Outcome, Payout, PayoutLine, What};
use harbor::billing::runs;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;
/// Payments that a club asked for, whatever became of them.
const ASKED: &str = "SELECT count(*) FROM billing.payment WHERE club_id = $1";
const PAID: &str = "SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state = 'paid'";
const NOTE: &str = "SELECT coalesce(i.note, '') FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1";

struct Shared {
    near: World,
    far: World,
    fake: Fake,
    /// The provider account of the first club, where everything is told.
    told: Uuid,
}

/// A second club for the person who is a member of the first one.
async fn same_person(near: &World, far: &World) {
    sqlx::query("UPDATE billing.account SET person_id = (SELECT person_id FROM billing.account WHERE id = $1) WHERE id = $2")
        .bind(near.accounts[0])
        .bind(far.accounts[0])
        .execute(&near.pool)
        .await
        .unwrap();
}

async fn holds(w: &World, token: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE billing.payment_method SET provider = 'adyen', token_ref = $2, payer_ref = 'SHOP1' WHERE account_id = $1")
        .bind(w.accounts[0])
        .bind(token)
        .execute(&w.pool)
        .await
        .map(|_| ())
}

async fn collects(fake: &Fake, w: &World, account: &str) -> Uuid {
    sqlx::query("UPDATE billing.provider_account SET state = 'off' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    fake.switch_on(&w.pool, w.club, account, &["card"]).await
}

async fn shared(pool: PgPool, token: &str) -> Shared {
    let near = club(app(pool), "a", &["good"]).await;
    let far = club(near.app.clone(), "b", &["good"]).await;
    same_person(&near, &far).await;
    let fake = Fake::start().await;
    fake.holds(ACCOUNT, "SHOP1", token, "1001");
    let told = collects(&fake, &near, ACCOUNT).await;
    collects(&fake, &far, ACCOUNT).await;
    holds(&near, token).await.unwrap();
    holds(&far, token).await.unwrap();
    Shared { near, far, fake, told }
}

impl Shared {
    async fn hears(&self, id: &str, about: About) {
        self.hears_at(self.told, id, about).await;
    }

    async fn hears_at(&self, told: Uuid, id: &str, about: About) {
        let what = What::Notice { headers: HashMap::new(), body: String::new() };
        let ask = Ask { id: Uuid::now_v7(), provider_account: told, provider: "adyen".into(), key_name: "pretend".into(), settings: json!({}), what };
        let notice = Notice { id: id.into(), kind: "news".into(), about, seen: Default::default() };
        heard(&crate::common::program(&self.near.app).await, &Heard { ask, said: Answer::Notices(vec![notice]) }).await.unwrap();
    }

    async fn reference(&self, w: &World) -> String {
        w.last(0).await.2.unwrap()
    }

    fn taken(&self) -> usize {
        self.fake.taken().len()
    }

    /// The clubs in the order in which everybody holds their payer.
    fn in_order(&self) -> (&World, &World) {
        if self.near.accounts[0] < self.far.accounts[0] { (&self.near, &self.far) } else { (&self.far, &self.near) }
    }

    async fn sound(&self) {
        self.near.sound().await;
        self.far.sound().await;
    }
}

fn disputed(payment_ref: String, state: &str) -> About {
    About::Dispute {
        payment_ref,
        provider_ref: "DIS1".into(),
        amount_minor: PRICE,
        state: state.into(),
        reason: None,
        code: Some("fraudulent".into()),
        answer_by: None,
    }
}

/// Asked for by a person, also when nothing is owed yet.
fn by_hand(w: &World) -> Value {
    json!({ "account_id": w.accounts[0], "amount_minor": PRICE, "how": "stored", "again": true, "more_than_owed": true })
}

async fn staff_charge(w: &World) -> common::Reply {
    w.ask("POST", "/v1/payments", by_hand(w)).await
}

async fn yesterday(w: &World) {
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '1 day', settled_at = settled_at - interval '1 day', tried_on = tried_on - 1")
        .execute(&w.pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn each_club_takes_its_own_month_from_one_card(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.near.billed().await;
    s.far.billed().await;
    let taken = s.fake.taken();
    assert_eq!(taken.iter().map(|t| (t.token.as_str(), t.amount)).collect::<Vec<_>>(), [("TOK1", PRICE), ("TOK1", PRICE)]);
    assert!(taken[0].reference != taken[1].reference, "each payment is asked for by its own number");
    assert_eq!((s.near.number(PAID).await, s.far.number(PAID).await), (1, 1));
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_one_payer_in_one_place_has_the_same_card(pool: PgPool) {
    let near = club(app(pool.clone()), "a", &["good"]).await;
    let far = club(app(pool.clone()), "b", &["good"]).await;
    let fake = Fake::start().await;
    collects(&fake, &near, ACCOUNT).await;
    holds(&near, "TOK1").await.unwrap();
    let why = |r: sqlx::Result<()>| r.unwrap_err().as_database_error().and_then(|d| d.constraint().map(str::to_string)).unwrap_or_default();
    assert_eq!(why(holds(&far, "TOK1").await), "one_payer_of_a_card", "it is another person");
    same_person(&near, &far).await;
    let other = collects(&fake, &far, "OtherShop").await;
    assert_eq!(why(holds(&far, "TOK1").await), "one_place_of_a_card", "that club collects in another account");
    sqlx::query("UPDATE billing.provider_account SET settings = settings || jsonb_build_object('merchant_account', $2::text) WHERE id = $1")
        .bind(other)
        .bind(ACCOUNT)
        .execute(&pool)
        .await
        .unwrap();
    holds(&far, "TOK1").await.unwrap();
    let twice =
        sqlx::query("INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind) VALUES (gen_random_uuid(), $1, 'adyen', 'TOK1', 'card')")
            .bind(far.accounts[0])
            .execute(&pool)
            .await
            .map(|_| ());
    assert_eq!(why(twice), "one_payer_of_a_card", "once at a club");
    // The pretend provider has no account that clubs could share.
    let pretend = "UPDATE billing.payment_method SET provider = 'demo'";
    assert_eq!(why(sqlx::query(pretend).execute(&pool).await.map(|_| ())), "one_payer_of_a_card");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_people_who_store_the_same_card_at_once_do_not_both_get_it(pool: PgPool) {
    let near = club(app(pool.clone()), "a", &["good"]).await;
    let far = club(app(pool.clone()), "b", &["good"]).await;
    let sql = "UPDATE billing.payment_method SET provider = 'adyen', token_ref = 'TOK1' WHERE account_id = $1";
    let mut first = pool.begin().await.unwrap();
    sqlx::query(sql).bind(near.accounts[0]).execute(&mut *first).await.unwrap();
    let end = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        first.commit().await.unwrap();
    };
    let (second, ()) = tokio::join!(sqlx::query(sql).bind(far.accounts[0]).execute(&pool), end);
    assert!(second.is_err(), "the second one waited and then saw the first");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_declined_at_one_club_waits_a_day_at_the_other(pool: PgPool) {
    let s = shared(pool, "poor1").await;
    s.near.billed().await;
    assert_eq!(s.near.last(0).await.1, "declined");
    s.far.billed().await;
    assert_eq!(s.far.number(ASKED).await, 0, "not tried again on the same day");
    let note = s.far.text(NOTE).await.remove(0);
    assert!(note.contains("tried on the same day"), "{note}");
    // Somebody who is asked by the member may still try.
    staff_charge(&s.far).await;
    assert_eq!(s.far.number(ASKED).await, 1);

    yesterday(&s.far).await;
    harbor::billing::daily(&crate::common::program(&s.far.app).await).await;
    assert_eq!(s.far.number("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND cause = 'run'").await, 1, "the bill is charged the day after");
    s.sound().await;
}

/// The key that both clubs collect with, as it is at the provider.
async fn key_is(s: &Shared, key: &str) {
    sqlx::query("UPDATE billing.provider_account SET settings = jsonb_set(settings, '{test_keys,api_key}', to_jsonb($1::text)) WHERE provider = 'adyen'")
        .bind(key)
        .execute(&s.near.pool)
        .await
        .unwrap();
}

/// What is held against a member: debts, steps for them, and failed payments that still count.
const HELD: &str = "SELECT (SELECT count(*) FROM billing.debt_case WHERE club_id = $1)
    + (SELECT count(*) FROM billing.payment_failure f JOIN billing.account a ON a.id = f.account_id WHERE a.club_id = $1 AND f.lifted_at IS NULL)";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refused_key_at_one_club_says_nothing_about_the_card_at_the_other(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    key_is(&s, "wrong").await;
    let run = s.near.started().await;
    let app = crate::common::program(&s.near.app).await;
    assert!(runs::bill(&app, run, None).await.unwrap());
    assert_eq!((s.near.last(0).await.1.as_str(), s.near.number(HELD).await, s.far.number(HELD).await, s.taken()), ("missed", 0, 0, 0));

    // Once it works again both are charged on that very day, since no bank was asked.
    key_is(&s, "test-key").await;
    s.near.done("POST", &format!("/v1/clubs/{}/billing/works-again", s.near.club), json!({})).await;
    s.far.billed().await;
    assert_eq!((s.far.last(0).await.1.as_str(), s.taken()), ("paid", 1));
    let version = s.near.get(&format!("/v1/billing/runs/{run}")).await["version"].as_i64();
    let on = send(&s.near.desk, "POST", &format!("/v1/billing/runs/{run}"), json!({ "action": "resume" }), version).await;
    assert_eq!(on.status, StatusCode::OK, "{}", on.body);
    assert!(runs::bill(&app, run, None).await.unwrap());
    assert_eq!((s.near.last(0).await.1.as_str(), s.taken()), ("paid", 2));
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_declined_at_one_club_stays_a_decline_when_the_key_is_refused_at_the_other(pool: PgPool) {
    let s = shared(pool, "poor1").await;
    s.near.billed().await;
    let debt = "SELECT count(*) FROM billing.debt_case WHERE club_id = $1 AND state = 'open'";
    assert_eq!((s.near.last(0).await.1.as_str(), s.near.number(debt).await), ("declined", 1));
    yesterday(&s.near).await;

    key_is(&s, "wrong").await;
    let run = s.far.started().await;
    let app = crate::common::program(&s.far.app).await;
    assert!(runs::bill(&app, run, None).await.unwrap());
    assert_eq!((s.far.last(0).await.1.as_str(), s.far.number(HELD).await), ("missed", 0), "the other club's bank answer is not theirs");
    assert_eq!((s.near.last(0).await.1.as_str(), s.near.number(debt).await), ("declined", 1), "and it stays one here");
    let declines = "SELECT count(*) FROM billing.payment_failure f JOIN billing.account a ON a.id = f.account_id WHERE a.club_id = $1 AND f.kind = 'declined'";
    assert_eq!((s.near.number(declines).await, s.far.number(declines).await), (1, 0));
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_the_provider_did_not_try_waits_only_at_its_own_club(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    let there = std::mem::take(&mut s.fake.books.lock().unwrap().stored);
    s.near.billed().await;
    let waits = "SELECT count(*) FROM billing.payment_failure f JOIN billing.account a ON a.id = f.account_id WHERE a.club_id = $1 AND f.kind = 'refused' AND f.next = 'person' AND f.lifted_at IS NULL";
    assert_eq!((s.near.number(waits).await, s.taken()), (1, 0));
    s.fake.books.lock().unwrap().stored = there;
    s.far.billed().await;
    assert_eq!((s.far.number(ASKED).await, s.taken()), (1, 1), "no bank was asked, so nothing is known against the card");
    assert_eq!(s.far.last(0).await.1, "paid");
    assert_eq!((s.near.number(waits).await, s.far.number(HELD).await), (1, 0));
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_about_a_charge_that_was_refused_holds_the_card_at_every_club(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    let there = std::mem::take(&mut s.fake.books.lock().unwrap().stored);
    s.near.billed().await;
    s.fake.books.lock().unwrap().stored = there;
    let (payment, state, _) = s.near.last(0).await;
    let entry = "SELECT kind FROM billing.payment_failure f JOIN billing.account a ON a.id = f.account_id WHERE a.club_id = $1 AND f.next = 'person' AND f.lifted_at IS NULL";
    assert_eq!((state.as_str(), s.near.text(entry).await), ("missed", vec!["refused".to_string()]));

    // The provider says at a club with other keys that it took the money, and Harbor cannot act on it from there.
    let third = club(s.near.app.clone(), "c", &["good"]).await;
    let elsewhere = collects(&s.fake, &third, "ANOTHER_PLACE").await;
    let outcome = Outcome::Paid { provider_ref: "PSPLATE".into(), amount_minor: PRICE, currency: "USD".into() };
    s.hears_at(elsewhere, "late", About::Charge { reference: Some(payment), provider_ref: "PSPLATE".into(), outcome }).await;
    assert_eq!(s.near.text(entry).await, ["news"]);
    s.far.billed().await;
    assert_eq!((s.far.number(ASKED).await, s.taken()), (0, 0), "money may have moved, so no club charges the card by itself");

    // Nobody owes a debt for what may be paid, however late the bill is.
    crate::common::age_bills(&s.near.pool, s.near.club, 30).await;
    yesterday(&s.near).await;
    let debts = "SELECT count(*) FROM billing.debt_case WHERE club_id = $1";
    harbor::billing::debts::daily(&crate::common::program(&s.near.app).await, s.near.club).await.unwrap();
    assert_eq!((s.near.number(debts).await, s.taken()), (0, 0));
    s.near.done("POST", &format!("/v1/billing/failures/{payment}"), json!({ "action": "allow", "reason": "The provider never took it" })).await;
    harbor::billing::debts::daily(&crate::common::program(&s.near.app).await, s.near.club).await.unwrap();
    assert_eq!((s.near.number(debts).await, s.taken(), s.near.owes(0).await), (1, 1, 0), "it is a debt now, and is charged once");
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn six_declines_count_over_all_clubs(pool: PgPool) {
    let s = shared(pool, "poor1").await;
    for n in 0..6 {
        staff_charge(if n % 2 == 0 { &s.near } else { &s.far }).await;
    }
    assert_eq!((s.near.number(ASKED).await, s.far.number(ASKED).await), (3, 3));
    for w in [&s.near, &s.far] {
        assert_eq!(staff_charge(w).await.status, StatusCode::CONFLICT);
        assert_eq!(w.number(ASKED).await, 3);
    }
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_stops_the_card_at_every_club_until_one_decision(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.near.billed().await;
    s.hears("open", disputed(s.reference(&s.near).await, "open")).await;
    s.far.billed().await;
    assert_eq!(s.taken(), 1, "the other club does not charge it by itself");
    let note = s.far.text(NOTE).await.remove(0);
    assert!(note.contains("a payment at another club") && !note.contains("Tidewater"), "{note}");

    // It is listed once, where it happened, and whoever works at the other club does not learn where that is.
    let list = s.near.get("/v1/billing/failures?held=true").await;
    assert_eq!(list.as_array().unwrap().iter().filter(|f| f["kind"] == "dispute").count(), 1);
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Books', '{billing.read,billing.write,billing.refund}')")
        .execute(&s.near.pool)
        .await
        .unwrap();
    let books = Browser::staff(&s.near.app, "bo@example.com", &[("Books", Some(vec![s.far.club]))]).await;
    for path in ["/v1/billing/failures".to_string(), format!("/v1/billing/accounts/{}", s.far.accounts[0]), "/v1/billing/debts".into()] {
        let said = books.get(&path).await.body.to_string();
        assert!(!said.contains(&s.near.club.to_string()) && !said.contains("Tidewater a"), "the other club shows");
    }
    let payment = s.near.last(0).await.0;
    let path = format!("/v1/billing/failures/{payment}");
    let allow = json!({ "action": "allow", "reason": "They know the charge" });
    assert_eq!(books.post(&path, allow.clone()).await.status, StatusCode::NOT_FOUND);

    s.hears("lost", disputed(s.reference(&s.near).await, "lost")).await;
    s.near.done("POST", &path, allow).await;
    yesterday(&s.far).await;
    assert_eq!(s.far.text("SELECT billing.cannot_charge(a.id, NULL, 'retry') FROM billing.account a WHERE a.club_id = $1 AND billing.cannot_charge(a.id, NULL, 'retry') IS NOT NULL").await, Vec::<String>::new());
    assert_eq!(staff_charge(&s.far).await.status, StatusCode::CREATED);
    assert_eq!(s.far.number(PAID).await, 1);
    s.sound().await;
}

/// On AWS a question waits in the bucket for the function that asks the provider.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_from_one_club_stops_what_waits_at_the_other(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.near.billed().await;
    let queue = App { work: Work::Queue, ..s.far.app.clone() };
    let desk = with_person(&queue, EVERYTHING).await;
    assert_eq!(billing_help::send(&desk, "POST", "/v1/payments", by_hand(&s.far), None).await.body["state"], "sent");
    let waits = s.far.app.files.list("payments/asks").await.unwrap();
    assert_eq!(waits.len(), 1);
    let news = Notice { id: "open".into(), kind: "news".into(), about: disputed(s.reference(&s.near).await, "open"), seen: Default::default() };
    let what = What::Notice { headers: HashMap::new(), body: String::new() };
    let ask = Ask { id: Uuid::now_v7(), provider_account: s.told, provider: "adyen".into(), key_name: "pretend".into(), settings: json!({}), what };
    heard(&crate::common::program(&queue).await, &Heard { ask, said: Answer::Notices(vec![news]) }).await.unwrap();
    tell(&s.far.app.files, &HashMap::new(), &waits[0]).await.unwrap();
    assert_eq!(s.taken(), 1, "what was asked for before the news is not sent any more");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_reported_as_stolen_ends_at_every_club(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.fake.books.lock().unwrap().mute = true;
    staff_charge(&s.near).await;
    s.fake.books.lock().unwrap().mute = false;
    let payment = s.near.last(0).await.0;
    // Its answer comes as a notice: the bank turned it down because the card is stolen.
    let outcome = Outcome::Declined { provider_ref: Some("PSPSTOLEN".into()), code: "5 raw:43".into(), text: "Stolen".into() };
    s.hears("stolen", About::Charge { reference: Some(payment), provider_ref: "PSPSTOLEN".into(), outcome }).await;
    let ended = "SELECT finished FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND finished IS NOT NULL";
    assert_eq!((s.near.text(ended).await, s.far.text(ended).await), (vec!["another".to_string()], vec!["another".to_string()]));
    s.far.billed().await;
    assert_eq!((s.taken(), s.far.number(ASKED).await), (0, 0));

    // Loaded at a third club, it is as finished there.
    let third = club(s.near.app.clone(), "c", &["good"]).await;
    same_person(&s.near, &third).await;
    collects(&s.fake, &third, ACCOUNT).await;
    holds(&third, "TOK1").await.unwrap();
    assert_eq!(third.text(ended).await, ["another"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_about_the_card_reaches_every_club(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    let until = chrono::NaiveDate::from_ymd_opt(2039, 12, 31);
    s.hears("new", About::Renewed { token: "TOK1".into(), label: Some("Visa ending 7777".into()), last_four: Some("7777".into()), expires_on: until }).await;
    let label = "SELECT m.label FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.ended_at IS NULL";
    assert_eq!((s.near.text(label).await, s.far.text(label).await), (vec!["Visa ending 7777".to_string()], vec!["Visa ending 7777".to_string()]));
    s.hears("gone", About::Gone { token: "TOK1".into(), payer: Some("SHOP1".into()) }).await;
    assert_eq!((s.near.text(label).await.len(), s.far.text(label).await.len()), (0, 0));
    s.near.billed().await;
    s.far.billed().await;
    assert_eq!(s.taken(), 0);
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_without_an_answer_holds_only_its_own_club(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.fake.books.lock().unwrap().lose.insert("SHOP1".into());
    s.near.billed().await;
    s.far.billed().await;
    let taken = s.fake.taken();
    assert_eq!(s.far.number(PAID).await, 1);
    let mut asked: Vec<&str> = taken.iter().map(|t| t.reference.as_str()).collect();
    asked.sort_unstable();
    asked.dedup();
    assert_eq!((asked.len(), taken.len()), (2, 2), "nothing was taken twice");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn removing_it_says_where_else_it_is_and_takes_it_away_where_one_may(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    let third = club(s.near.app.clone(), "c", &["good"]).await;
    same_person(&s.near, &third).await;
    collects(&s.fake, &third, ACCOUNT).await;
    holds(&third, "TOK1").await.unwrap();
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Books', '{billing.read,billing.write}')").execute(&s.near.pool).await.unwrap();
    let books = Browser::staff(&s.near.app, "bo@example.com", &[("Books", Some(vec![s.near.club, s.far.club]))]).await;
    let seen = books.get(&format!("/v1/billing/accounts/{}", s.near.accounts[0])).await.body;
    assert_eq!(seen["methods"][0]["also_elsewhere"], true);
    let live = "SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.ended_at IS NULL";
    let method = seen["methods"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(books.post(&format!("/v1/billing/methods/{method}"), json!({ "action": "remove", "everywhere": true })).await.status, StatusCode::OK);
    assert_eq!((s.near.number(live).await, s.far.number(live).await, third.number(live).await), (0, 0, 1), "not where they have no right");

    // Without asking for more, only that club's goes.
    holds(&s.near, "TOK2").await.unwrap();
    holds(&s.far, "TOK2").await.unwrap();
    sqlx::query("UPDATE billing.payment_method SET ended_at = NULL, is_default = true WHERE token_ref = 'TOK2'").execute(&s.near.pool).await.unwrap();
    assert_eq!(books.post(&format!("/v1/billing/methods/{method}"), json!({ "action": "remove" })).await.status, StatusCode::OK);
    assert_eq!((s.near.number(live).await, s.far.number(live).await), (0, 1));
}

/// The files of one club, and a second one where the same person pays with the same card.
fn at_two_clubs(payer: &str) -> Vec<(&'static str, String)> {
    let mut all = files(2);
    all.push(("clubs", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\nC2,Tidewater South,America/New_York,USD,US\n".into()));
    let methods = &mut all.iter_mut().find(|f| f.0 == "payment_methods").unwrap().1;
    *methods += &format!("T9,{payer},C2,adyen,TOK1,SHOP1,card,Visa ending 1001,1001,true,{ACCOUNT}\n");
    all
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_can_name_one_card_at_two_clubs_of_one_payer(pool: PgPool) {
    let app = app(pool.clone());
    let done = bring(&app, &at_two_clubs("P1")).await;
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let clubs = "SELECT count(DISTINCT a.club_id) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE m.token_ref = 'TOK1'";
    assert_eq!(sqlx::query_scalar::<_, i64>(clubs).fetch_one(&pool).await.unwrap(), 2);
    // Loaded again, it stays as it is.
    bring(&app, &at_two_clubs("P1")).await;
    assert_eq!(sqlx::query_scalar::<_, i64>(clubs).fetch_one(&pool).await.unwrap(), 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_that_names_one_card_for_two_people_is_refused_there(pool: PgPool) {
    let app = app(pool.clone());
    bring(&app, &at_two_clubs("P2")).await;
    let held = "SELECT count(*) FROM billing.payment_method WHERE token_ref = 'TOK1'";
    assert_eq!(sqlx::query_scalar::<_, i64>(held).fetch_one(&pool).await.unwrap(), 0, "neither, since nobody knows whose it is");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_is_good_only_where_it_was_stored(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.near.billed().await;
    // The second club turns out to collect in another account.
    sqlx::query("UPDATE billing.provider_account SET settings = settings || '{\"merchant_account\": \"OtherShop\"}' WHERE club_id = $1 AND state = 'on'")
        .bind(s.far.club)
        .execute(&s.far.pool)
        .await
        .unwrap();
    let why = "SELECT coalesce(billing.cannot_charge(a.id, NULL, 'run'), 'fine') FROM billing.account a WHERE a.club_id = $1";
    assert_eq!((s.near.text(why).await, s.far.text(why).await), (vec!["fine".to_string()], vec!["elsewhere".to_string()]));
    s.far.billed().await;
    assert_eq!(s.taken(), 1, "it is known before a charge fails");
    let ready: Value = s.far.get(&format!("/v1/clubs/{}/moving/ready", s.far.club)).await;
    let named: Vec<&str> = ready["blockers"].as_array().unwrap().iter().filter_map(|b| b["problem"].as_str()).collect();
    assert!(named.contains(&"not_here"), "{named:?}");
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_records_of_one_person_become_one_with_their_cards(pool: PgPool) {
    let s = shared(pool.clone(), "TOK1").await;
    // A second record of the same person at both clubs, with a card of its own at both.
    let more = [club(s.near.app.clone(), "c", &["good"]).await, club(s.near.app.clone(), "d", &["good"]).await];
    for (w, at) in more.iter().zip([&s.near, &s.far]) {
        sqlx::query("UPDATE billing.payment_method SET is_default = false WHERE account_id = $1").bind(w.accounts[0]).execute(&pool).await.unwrap();
        let made: Uuid = sqlx::query_scalar(
            "INSERT INTO billing.account (id, person_id, club_id, currency) SELECT gen_random_uuid(), (SELECT person_id FROM billing.account WHERE id = $1), $2, 'USD' RETURNING id",
        )
        .bind(more[0].accounts[0])
        .bind(at.club)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind) VALUES (gen_random_uuid(), $1, 'adyen', 'TOK2', 'card')")
            .bind(made)
            .execute(&pool)
            .await
            .unwrap();
    }
    let person = async |w: &World| {
        sqlx::query_as::<_, (Uuid, i32)>("SELECT p.id, p.version FROM people.person p JOIN billing.account a ON a.person_id = p.id WHERE a.id = $1")
            .bind(w.accounts[0])
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let ((kept, version), (gone, other)) = (person(&s.near).await, person(&more[0]).await);
    let body = json!({ "other_id": gone, "other_version": other, "take": [], "reason": "Same person" });
    let editor = with_person(&s.near.app, &["people.read", "people.write"]).await;
    let done = billing_help::send(&editor, "POST", &format!("/v1/people/{kept}/merge"), body, Some(i64::from(version))).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.body);
    let cards: Vec<(String, i64)> = sqlx::query_as(
        "SELECT m.token_ref, count(DISTINCT a.club_id) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1 AND m.provider = 'adyen' GROUP BY 1 ORDER BY 1",
    )
    .bind(kept)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(cards, [("TOK1".to_string(), 2), ("TOK2".to_string(), 2)]);
}

/// Somebody writes down a failure the way a release does that does not read it, and the other club charges in that moment.
async fn fails_while_the_other_club_charges(s: &Shared, payment: Uuid, failure: &'static str) {
    let before = s.taken();
    let said = payer_first(&s.near.pool, s.far.accounts[0], failure, payment, staff_charge(&s.far)).await;
    assert_eq!((said.status, s.taken()), (StatusCode::CONFLICT, before), "the failure is on the list before anybody can charge");
    assert_eq!(s.far.number(ASKED).await, 0);
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refusal_in_the_moment_of_a_charge_is_seen_by_it(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    let (payment, _) = unanswered(&s, &s.near).await;
    let refused = "UPDATE billing.payment SET state = 'declined', decline_code = '12 raw:51', settled_at = now() WHERE id = $1";
    fails_while_the_other_club_charges(&s, payment, refused).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_in_the_moment_of_a_charge_is_seen_by_it(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.near.billed().await;
    let disputed = "INSERT INTO billing.dispute (id, payment_id, provider_ref, amount_minor, counted_minor, state) SELECT gen_random_uuid(), id, 'DIS1', amount_minor, 0, 'open' FROM billing.payment WHERE id = $1";
    fails_while_the_other_club_charges(&s, s.near.last(0).await.0, disputed).await;
}

/// Holds the second payer and then wants the first, while `work` holds the first and wants the second. The database ends
/// `work`, since the other one would wait for long. It has to be done all the same.
async fn crossed<T>(s: &Shared, work: impl Future<Output = T>) -> T {
    let (first, second) = s.in_order();
    let other = async {
        let mut tx = s.near.pool.begin().await.unwrap();
        sqlx::query("SET LOCAL deadlock_timeout = '60s'").execute(&mut *tx).await.unwrap();
        let take = "SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE";
        sqlx::query(take).bind(second.accounts[0]).execute(&mut *tx).await.unwrap();
        let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock')";
        for n in 0.. {
            if sqlx::query_scalar(waits).fetch_one(&s.near.pool).await.unwrap() {
                break;
            }
            assert!(n < 200, "nobody waited for the second payer");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        sqlx::query(take).bind(first.accounts[0]).execute(&mut *tx).await.expect("the other one gives way");
        tx.commit().await.unwrap();
    };
    let start = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        work.await
    };
    let done = tokio::join!(start, other).0;
    let ended = "SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()";
    for n in 0.. {
        if sqlx::query_scalar::<_, i64>(ended).fetch_one(&s.near.pool).await.unwrap() == 1 {
            break;
        }
        assert!(n < 100, "the database ended one of the two");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    done
}

/// A payment that was asked for and has no answer, with its question.
async fn unanswered(s: &Shared, w: &World) -> (Uuid, Ask) {
    s.fake.books.lock().unwrap().mute = true;
    staff_charge(w).await;
    s.fake.books.lock().unwrap().mute = false;
    let payment = w.last(0).await.0;
    let ask: Value =
        sqlx::query_scalar("SELECT body FROM billing.provider_ask WHERE subject_id = $1 ORDER BY id LIMIT 1").bind(payment).fetch_one(&w.pool).await.unwrap();
    (payment, serde_json::from_value(ask).unwrap())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_had_to_give_way_is_written_down(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    let (_, ask) = unanswered(&s, &s.near).await;
    let said = Answer::Charge(Outcome::Paid { provider_ref: "PSPLATE".into(), amount_minor: PRICE, currency: "USD".into() });
    let app = crate::common::program(&s.near.app).await;
    crossed(&s, heard(&app, &Heard { ask, said })).await.unwrap();
    assert_eq!(s.near.number(PAID).await, 1);
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_that_had_to_give_way_is_written_down(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.near.billed().await;
    let about = disputed(s.reference(&s.near).await, "open");
    crossed(&s, s.hears("open", about)).await;
    assert_eq!(s.near.number("SELECT count(*) FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1").await, 1);
    s.far.billed().await;
    assert_eq!(s.taken(), 1);
    s.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_that_waits_and_had_to_give_way_is_read(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.near.billed().await;
    let reference = s.reference(&s.near).await;
    let to = |state: &'static str| {
        sqlx::query("UPDATE billing.payment SET state = $2, taken_minor = CASE WHEN $2 = 'paid' THEN amount_minor END WHERE provider_ref = $1")
            .bind(reference.clone())
            .bind(state)
    };
    to("pending").execute(&s.near.pool).await.unwrap();
    s.hears("open", disputed(reference.clone(), "open")).await;
    to("paid").execute(&s.near.pool).await.unwrap();
    let waits = "SELECT count(*) FROM billing.provider_notice WHERE outcome = 'waiting' AND $1::uuid IS NOT NULL";
    assert_eq!(s.near.number(waits).await, 1);
    let app = crate::common::program(&s.near.app).await;
    crossed(&s, left_waiting(&app)).await.unwrap();
    assert_eq!(s.near.number(waits).await, 0);
    s.far.billed().await;
    assert_eq!(s.taken(), 1);
}

/// Somebody holds the payer for longer than one wait. What a provider said is written down all the same.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_provider_said_outlasts_whoever_holds_the_payer(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    // As for the user of a team, for whom no wait is without an end.
    let short = "DO $$ BEGIN EXECUTE format('ALTER DATABASE %I SET lock_timeout = ''1s''', current_database()); END $$";
    sqlx::raw_sql(short).execute(&s.near.pool).await.unwrap();
    s.far.billed().await;
    let (_, ask) = unanswered(&s, &s.near).await;
    let said = Answer::Charge(Outcome::Paid { provider_ref: "PSPLATE".into(), amount_minor: PRICE, currency: "USD".into() });
    let about = disputed(s.reference(&s.far).await, "open");
    let app = crate::common::program(&s.near.app).await;
    let mut tx = s.near.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(s.near.accounts[0]).execute(&mut *tx).await.unwrap();
    let holds = async {
        tokio::time::sleep(Duration::from_secs(12)).await;
        tx.commit().await.unwrap();
    };
    let h = Heard { ask, said };
    let (written, (), ()) = tokio::join!(heard(&app, &h), s.hears("open", about), holds);
    written.unwrap();
    assert_eq!(s.near.number(PAID).await, 1);
    assert_eq!(s.far.number("SELECT count(*) FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1").await, 1);
}

const FREE: &str = "SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE NOWAIT";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_holds_the_payer_at_every_club_in_one_order(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    let (first, second) = s.in_order();
    second.billed().await;
    let line = PayoutLine {
        what: None,
        line_ref: "1".into(),
        kind: "dispute".into(),
        provider_ref: Some(format!("capture:{}", s.reference(second).await)),
        payment_ref: None,
        gross_minor: -PRICE,
        fee_minor: 0,
    };
    let payout =
        Payout { provider_ref: "BATCH1".into(), arrived_on: chrono::Utc::now().date_naive(), net_minor: -PRICE, currency: "USD".into(), lines: vec![line] };
    payer_first(&s.near.pool, first.accounts[0], FREE, second.accounts[0], s.hears("payout", About::Payouts(vec![payout]))).await;
    assert_eq!(second.number("SELECT count(*) FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dispute_about_an_old_payment_holds_the_payer_at_every_club_in_one_order(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    let (first, second) = s.in_order();
    sqlx::query(
        "INSERT INTO billing.old_payment (id, account_id, method_id, paid_on, kind, cause, result, amount_minor, provider, payment_ref)
         SELECT $1, m.account_id, m.id, current_date - 40, 'card', 'recurring', 'paid', $3, 'adyen', 'OLD1' FROM billing.payment_method m WHERE m.account_id = $2",
    )
    .bind(Uuid::now_v7())
    .bind(second.accounts[0])
    .bind(PRICE)
    .execute(&s.near.pool)
    .await
    .unwrap();
    let told: Uuid = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE club_id = $1 AND state = 'on'")
        .bind(second.club)
        .fetch_one(&s.near.pool)
        .await
        .unwrap();
    payer_first(&s.near.pool, first.accounts[0], FREE, second.accounts[0], s.hears_at(told, "old", disputed("OLD1".into(), "open"))).await;
    assert_eq!(second.number("SELECT count(*) FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1").await, 1);
}

/// The clubs' runs, answers, notices and payouts of one card all at once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_for_two_clubs_at_the_same_moment_all_counts(pool: PgPool) {
    let s = shared(pool, "TOK1").await;
    s.near.billed().await;
    s.far.billed().await;
    let of = |reference: String, n: usize| About::Dispute {
        payment_ref: reference,
        provider_ref: format!("DIS{n}"),
        amount_minor: 100,
        state: "open".into(),
        reason: None,
        code: Some("fraudulent".into()),
        answer_by: None,
    };
    let (near, far) = (s.reference(&s.near).await, s.reference(&s.far).await);
    let ids: Vec<String> = (0..24).map(|n| format!("news{n}")).collect();
    let news = ids.iter().enumerate().map(|(n, id)| s.hears(id, of(if n % 2 == 0 { near.clone() } else { far.clone() }, n)));
    futures_util::future::join_all(news).await;
    let disputes = "SELECT count(*) FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1";
    assert_eq!((s.near.number(disputes).await, s.far.number(disputes).await), (12, 12));
    tokio::time::sleep(Duration::from_secs(2)).await;
    let ended: i64 = sqlx::query_scalar("SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()").fetch_one(&s.near.pool).await.unwrap();
    assert_eq!(ended, 0, "they only wait for one another");
}
