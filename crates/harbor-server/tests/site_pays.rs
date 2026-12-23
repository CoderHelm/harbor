//! A member joins and pays on the club's own site. Whatever is cut off on the way, there is never a
//! membership without its bill or a bill without its membership, and nothing is paid twice.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use billing_help::{World, month, paid, world};
use chrono::{Months, NaiveDate};
use harbor::app::{App, router_with};
use harbor::auth;
use harbor::billing::stops;
use harbor::developer::billed::{Billed, Shelf};
use harbor::developer::parts::{Later, Money, NotYet, PublicPlan, Shared};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

const SITE: &str = "https://www.example.com";
const BACK: &str = "https://www.example.com/account?paid=1";
const PRICE: i64 = 12_900;

/// Sells every plan of the club at this price.
struct Window(i64);

impl Shelf for Window {
    fn on_sale<'a>(&'a self, db: &'a mut PgConnection, _club: Uuid, _on: NaiveDate) -> Later<'a, Vec<PublicPlan>> {
        Box::pin(async move {
            let plans: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM catalog.plan ORDER BY name").fetch_all(db).await?;
            let plan = |(id, name)| PublicPlan {
                id,
                name,
                description: None,
                billing_cadence: "monthly".into(),
                people_covered: 1,
                commitment_months: None,
                notice_days: None,
                price: Some(Money { amount_minor: self.0, currency: "USD".into() }),
                includes: vec![],
                can_join: true,
            };
            Ok(plans.into_iter().map(plan).collect())
        })
    }
}

struct Site {
    w: World,
    parts: Shared,
    plan: Uuid,
    app: Uuid,
}

struct Reply {
    status: u16,
    body: Value,
}

impl Site {
    async fn new(pool: PgPool) -> Self {
        Self::with(pool, &[""]).await
    }

    async fn with(pool: PgPool, tokens: &[&str]) -> Self {
        let mut app = common::app(pool);
        app.address = Some("https://harbor.example.com".into());
        let w = world(app, tokens).await;
        let plan = sqlx::query_scalar("SELECT id FROM catalog.plan").fetch_one(&w.pool).await.unwrap();
        let app = Uuid::now_v7();
        sqlx::query("INSERT INTO members.app (id, name, key, origins, scopes, may_join, made_by) VALUES ($1, 'Website', 'hbp_test', $2, $3, true, '{}')")
            .bind(app)
            .bind(vec![SITE])
            .bind(vec!["profile", "membership", "billing"])
            .execute(&w.pool)
            .await
            .unwrap();
        Self { w, parts: Arc::new(Billed::new(Arc::new(Window(PRICE)))), plan, app }
    }

    async fn person(&self, name: &str, born: &str) -> Uuid {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES ($1, $2, 'Vale', $3::date)")
            .bind(id)
            .bind(name)
            .bind(born)
            .execute(&self.w.pool)
            .await
            .unwrap();
        id
    }

    /// A new adult who is signed in on the site, with the token.
    async fn member(&self, name: &str) -> (Uuid, String) {
        let id = self.person(name, "1985-04-02").await;
        (id, self.signed_in(id).await)
    }

    async fn signed_in(&self, person: Uuid) -> String {
        let (session, token) = (Uuid::now_v7(), format!("hbm_a_{}", auth::secret()));
        sqlx::query(
            "INSERT INTO members.session (id, app_id, person_id, email, scopes, code_hash, code_expires_at, redirect, challenge, expires_at)
             SELECT $1, id, $3, 'x@example.com', scopes, $1::text, now(), '', '', now() + interval '1 day' FROM members.app WHERE id = $2",
        )
        .bind(session)
        .bind(self.app)
        .bind(person)
        .execute(&self.w.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO members.token (hash, session_id, kind, expires_at) VALUES ($1, $2, 'access', now() + interval '1 hour')")
            .bind(auth::hash(&token))
            .bind(session)
            .execute(&self.w.pool)
            .await
            .unwrap();
        token
    }

    async fn call(&self, token: &str, key: &str, method: &str, path: &str, body: Option<Value>) -> Reply {
        let r = Request::builder().method(method).uri(path).header("origin", SITE).header("content-type", "application/json");
        let r = if token.is_empty() { r } else { r.header("authorization", format!("Bearer {token}")).header("idempotency-key", key) };
        let r = r.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string()))).unwrap();
        let reply = router_with(self.w.app.clone(), self.parts.clone()).oneshot(r).await.unwrap();
        let status = reply.status().as_u16();
        let bytes = reply.into_body().collect().await.unwrap().to_bytes();
        Reply { status, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null) }
    }

    fn ask(&self) -> Value {
        json!({ "plan_id": self.plan, "club_id": self.w.club, "return_url": BACK })
    }

    async fn join(&self, token: &str, key: &str) -> Reply {
        self.call(token, key, "POST", "/v1/me/memberships", Some(self.ask())).await
    }

    async fn to_pay(&self, token: &str, key: &str) -> Reply {
        let body = json!({ "club_id": self.w.club, "purpose": "pay", "return_url": BACK });
        self.call(token, key, "POST", "/v1/me/payment-pages", Some(body)).await
    }

    /// The page behind a link, opened in the payer's browser.
    async fn link(&self, what: &str, url: &str) -> Value {
        let secret = url.strip_prefix("https://harbor.example.com/pay#").unwrap();
        let r = self.call("", "", "POST", &format!("/v1/method-links/{what}"), Some(json!({ "secret": secret }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }

    /// How many memberships this person pays for, how many bills they have, and how many links to pay.
    async fn has(&self, person: Uuid) -> (i64, i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1),
               (SELECT count(*) FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = $1),
               (SELECT count(*) FROM billing.method_link l JOIN billing.account a ON a.id = l.account_id WHERE a.person_id = $1)",
        )
        .bind(person)
        .fetch_one(&self.w.pool)
        .await
        .unwrap()
    }

    async fn owes(&self, person: Uuid) -> i64 {
        self.number("SELECT coalesce(sum(e.amount_minor), 0)::bigint FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id WHERE a.person_id = $1 AND e.ledger_code = 'receivable'", person).await
    }

    async fn number(&self, sql: &'static str, person: Uuid) -> i64 {
        sqlx::query_scalar(sql).bind(person).fetch_one(&self.w.pool).await.unwrap()
    }

    async fn payment(&self, person: Uuid) -> (Uuid, i64) {
        sqlx::query_as("SELECT p.id, p.amount_minor FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = $1 ORDER BY p.id DESC LIMIT 1")
            .bind(person)
            .fetch_one(&self.w.pool)
            .await
            .unwrap()
    }
}

const TRIES: &str = "SELECT count(*) FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = $1";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cut_off_anywhere_there_is_a_membership_with_its_bill_or_neither(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let mut stopped = 0;
    let joined = loop {
        let done = stops::run(stopped + 1, s.join(&token, "one-press")).await;
        match done {
            Some(reply) => break reply,
            None => assert_eq!(s.has(iris).await, (0, 0, 0), "stopped at place {}", stopped + 1),
        }
        stopped += 1;
        assert!(stopped < 50);
    };
    assert!(stopped >= 4, "it was stopped after the membership, its days, its bill and its link: {stopped}");
    assert_eq!((joined.status, s.has(iris).await), (201, (1, 1, 1)), "{}", joined.body);

    // The answer never arrived, so the site asks once more with the same key.
    let again = s.join(&token, "one-press").await;
    assert_eq!((again.status, &again.body, s.has(iris).await), (201, &joined.body, (1, 1, 1)));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_browser_closed_while_paying_leaves_one_membership_one_bill_and_one_payment(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let url = joined.body["pay_url"].as_str().unwrap();
    let due = s.owes(iris).await;
    assert!(due > 0 && due <= PRICE, "{due}");
    // Closed before the page of the provider opened.
    assert_eq!((s.link("read", url).await["amount_minor"].as_i64(), s.number(TRIES, iris).await), (Some(due), 0));
    // A run bills the days of nobody twice.
    s.w.billed().await;
    assert_eq!((s.has(iris).await, s.owes(iris).await), ((1, 1, 1), due));

    // They are back another day, from their account, and in two tabs.
    let (one, two) = tokio::join!(s.to_pay(&token, "b"), s.to_pay(&token, "c"));
    let (one, two) = (one.body["url"].as_str().unwrap().to_string(), two.body["url"].as_str().unwrap().to_string());
    let (first, second) = tokio::join!(s.link("open", &one), s.link("open", &two));
    let page = s.link("open", url).await;
    assert_eq!((page["state"].as_str(), page["amount_minor"].as_i64(), s.number(TRIES, iris).await), (Some("ready"), Some(due), 1), "{first} {second} {page}");

    // They pay and close the browser. Only the provider says so, and says it twice.
    let (payment, amount) = s.payment(iris).await;
    assert_eq!(amount, due);
    for id in ["n1", "n2"] {
        assert!(s.w.notice(paid(payment, due), id).await.is_success());
    }
    assert_eq!(s.owes(iris).await, 0);
    for (url, key) in [(url, "d"), (one.as_str(), "e"), (two.as_str(), "f")] {
        assert!(["done", "settled"].contains(&s.link("open", url).await["state"].as_str().unwrap()));
        assert_eq!(s.to_pay(&token, key).await.status, 409, "nothing is due");
    }
    assert_eq!((s.number(TRIES, iris).await, s.has(iris).await), (1, (1, 1, 3)));
    let receipts = s.call(&token, "", "GET", "/v1/me/receipts", None).await.body;
    assert_eq!((receipts["receipts"].as_array().unwrap().len(), &receipts["receipts"][0]["state"]), (1, &json!("paid")), "{receipts}");
    assert_eq!(receipts["receipts"][0]["total"]["amount_minor"], due);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_tabs_join_once(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let (one, two) = tokio::join!(s.join(&token, "a"), s.join(&token, "b"));
    let mut status = [one.status, two.status];
    status.sort();
    assert_eq!((status, s.has(iris).await), ([201, 409], (1, 1, 1)), "{} {}", one.body, two.body);
    assert_eq!(s.join(&token, "c").await.status, 409);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_quote_is_what_joining_costs_and_saves_nothing(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let quote = |from: Option<NaiveDate>| json!({ "plan_id": s.plan, "club_id": s.w.club, "starts_on": from });
    let now = s.call(&token, "", "POST", "/v1/me/memberships/quote", Some(quote(None))).await;
    assert_eq!((now.status, s.has(iris).await), (200, (0, 0, 0)), "{}", now.body);
    assert_eq!(now.body["then"], json!({ "amount_minor": PRICE, "currency": "USD" }));

    // From next month on it is a run that bills it.
    let next = month().0 + Months::new(1);
    let later = s.call(&token, "", "POST", "/v1/me/memberships/quote", Some(quote(Some(next)))).await;
    assert_eq!((&later.body["due_now"]["amount_minor"], &later.body["starts_on"]), (&json!(0), &json!(next)), "{}", later.body);

    assert_eq!(s.join(&token, "a").await.status, 201);
    assert_eq!(now.body["due_now"]["amount_minor"].as_i64(), Some(s.owes(iris).await));

    let (eve, token) = s.member("Eve").await;
    let mut ask = s.ask();
    ask["starts_on"] = json!(next);
    let joined = s.call(&token, "a", "POST", "/v1/me/memberships", Some(ask)).await;
    assert_eq!((joined.status, &joined.body["pay_url"], s.has(eve).await), (201, &Value::Null, (1, 0, 0)), "{}", joined.body);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_joins_who_may_not(pool: PgPool) {
    let mut s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let of_others = s.person("Fin", "2016-05-06").await;
    let mut ask = s.ask();
    ask["children"] = json!([of_others]);
    assert_eq!(s.call(&token, "a", "POST", "/v1/me/memberships", Some(ask)).await.status, 404, "somebody else's child");
    let mut ask = s.ask();
    ask["return_url"] = json!("https://www.example.org/account");
    assert_eq!(s.call(&token, "b", "POST", "/v1/me/memberships", Some(ask)).await.status, 422, "not a page of the app");

    let block = "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), $1, '{buy}', 'Threw a chair', current_date - 1, '{}')";
    sqlx::query(block).bind(iris).execute(&s.w.pool).await.unwrap();
    let no = s.join(&token, "c").await;
    assert_eq!(no.status, 409);
    assert!(!no.body.to_string().contains("chair"), "{}", no.body);
    sqlx::query("DELETE FROM people.block").execute(&s.w.pool).await.unwrap();

    s.parts = Arc::new(Billed::new(Arc::new(Window(PRICE + 100))));
    assert_eq!(s.join(&token, "d").await.status, 409, "they were shown another price");
    for closed in [Arc::new(Billed::default()) as Shared, Arc::new(NotYet)] {
        s.parts = closed;
        assert_eq!(s.join(&token, "e").await.status, 501, "the club sells nothing online");
    }
    s.parts = Arc::new(Billed::new(Arc::new(Window(PRICE))));

    // The provider is switched off, so there is no page to send them to.
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&s.w.pool).await.unwrap();
    assert_eq!(s.join(&token, "f").await.status, 409);
    sqlx::query("UPDATE billing.provider_account SET state = 'on'").execute(&s.w.pool).await.unwrap();
    // The system the club used before still charges.
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(s.w.club)
        .execute(&s.w.pool)
        .await
        .unwrap();
    assert_eq!(s.join(&token, "g").await.status, 409);
    assert_eq!(s.has(iris).await, (0, 0, 0), "none of them left anything");
    sqlx::query("DELETE FROM platform.run_by").execute(&s.w.pool).await.unwrap();
    assert_eq!(s.join(&token, "h").await.status, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_owes_something_pays_it_before_they_join(pool: PgPool) {
    // The price of a plan is what somebody else on it pays.
    let s = Site::with(pool, &["", ""]).await;
    s.w.billed().await;
    let ada: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(s.w.accounts[0]).fetch_one(&s.w.pool).await.unwrap();
    let token = s.signed_in(ada).await;
    assert_eq!(s.owes(ada).await, PRICE);
    let same = s.join(&token, "a").await;
    assert!(same.body["detail"].as_str().unwrap().contains("has this plan already"), "{}", same.body);

    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Swim', 'monthly')").bind(other).execute(&s.w.pool).await.unwrap();
    sqlx::query("UPDATE memberships.membership SET plan_id = $1 WHERE account_id = $2").bind(other).bind(s.w.accounts[0]).execute(&s.w.pool).await.unwrap();
    let owing = s.join(&token, "b").await;
    assert!(owing.status == 409 && owing.body["detail"].as_str().unwrap().contains("not paid yet"), "{}", owing.body);
    let made = s.to_pay(&token, "c").await;
    assert_eq!(s.link("read", made.body["url"].as_str().unwrap()).await["amount_minor"], PRICE);
    assert_eq!(s.has(ada).await, (1, 1, 1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_page_knows_the_way_back_and_only_for_its_own_link(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let url = joined.body["pay_url"].as_str().unwrap();
    assert_eq!(s.link("way-back", url).await, json!({ "url": BACK }));
    assert_eq!(s.link("way-back", "https://harbor.example.com/pay#something-else").await, json!({ "url": null }));
    // A link that staff send has none.
    let account: Uuid = sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1").bind(iris).fetch_one(&s.w.pool).await.unwrap();
    let sent = s.w.done("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await;
    assert_eq!(s.link("way-back", sent["url"].as_str().unwrap()).await, json!({ "url": null }));

    let store = json!({ "club_id": s.w.club, "purpose": "store_method", "return_url": BACK });
    let store = s.call(&token, "b", "POST", "/v1/me/payment-pages", Some(store)).await;
    let page = s.link("read", store.body["url"].as_str().unwrap()).await;
    assert_eq!((page["what"].as_str(), page["words"].is_object()), (Some("store"), true), "they agree to the words there: {page}");

    // Without its own address Harbor makes no link, and never one to the site the request came from.
    let mut lost = Site { w: s.w, parts: s.parts, plan: s.plan, app: s.app };
    lost.w.app = App { address: None, ..lost.w.app.clone() };
    assert_eq!(lost.to_pay(&token, "c").await.status, 409);
}
