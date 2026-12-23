//! A member joins and pays on the club's own site. The membership begins when its first payment has
//! arrived. Whatever is cut off on the way, there is never a membership without its bill or a bill
//! without its membership, nobody owes anything before, and nothing is paid twice or lost.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use billing_help::{World, month, paid, world};
use chrono::{DateTime, Months, NaiveDate, TimeDelta, Utc};
use harbor::app::{App, router_with};
use harbor::auth;
use harbor::billing::provider::{About, Notice, Outcome, Seen};
use harbor::billing::{pay_links, stops};
use harbor::developer::billed::{Billed, Closed, Shelf};
use harbor::developer::parts::{Later, Money, NotYet, PublicPlan, Shared};
use harbor::developer::waiting;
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

    /// Opens the page of the provider from a link, and says which payment waits there and for how much.
    async fn at_provider(&self, person: Uuid, url: &str) -> (Uuid, i64) {
        let page = self.link("open", url).await;
        assert_eq!(page["state"], "ready", "{page}");
        self.payment(person).await
    }

    /// The provider says that it was paid.
    async fn says_paid(&self, payment: (Uuid, i64), notice: &str) {
        assert!(self.w.notice(paid(payment.0, payment.1), notice).await.is_success());
    }

    /// Lets time go by for the open pages, and does what Harbor does every few minutes.
    async fn later(&self, minutes: i32) {
        self.time_goes_by(minutes).await;
        pay_links::follow(&self.w.app).await.unwrap();
        waiting::sweep(&self.w.app).await.unwrap();
    }

    async fn time_goes_by(&self, minutes: i32) {
        for sql in [
            "UPDATE billing.payment SET created_at = created_at - make_interval(mins => $1) WHERE cause = 'link'",
            "UPDATE billing.method_link SET asked_at = asked_at - make_interval(mins => $1), closing_at = closing_at - make_interval(mins => $1), gone_at = gone_at - make_interval(mins => $1),
               expires_at = expires_at - make_interval(mins => $1)",
            "UPDATE members.waiting_membership SET expires_at = expires_at - make_interval(mins => $1)",
        ] {
            sqlx::query(sql).bind(minutes).execute(&self.w.pool).await.unwrap();
        }
    }

    /// What is written of a kind about whoever is meant, in the audit log.
    async fn written(&self, person: Uuid, action: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE person_id = $1 AND action = $2")
            .bind(person)
            .bind(action)
            .fetch_one(&self.w.pool)
            .await
            .unwrap()
    }

    async fn waits(&self, person: Uuid) -> i64 {
        self.number(WAITING, person).await
    }

    async fn credit(&self, person: Uuid) -> i64 {
        self.number(CREDIT, person).await
    }

    /// What is set aside for a purchase that waits. It is always what the page to pay counts on.
    async fn aside(&self, person: Uuid) -> i64 {
        let aside = self.number(ASIDE, person).await;
        assert_eq!(aside, self.number(COUNTED_ON, person).await);
        aside
    }

    /// Gives somebody credit at the club, and says which account has it.
    async fn gets_credit(&self, person: Uuid, amount_minor: i64) -> Uuid {
        let account = Uuid::now_v7();
        sqlx::query("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, 'USD')")
            .bind(account)
            .bind(person)
            .bind(self.w.club)
            .execute(&self.w.pool)
            .await
            .unwrap();
        let body = json!({ "amount_minor": amount_minor, "reason": "Sorry", "something_else": true });
        self.w.done("POST", &format!("/v1/billing/accounts/{account}/credit"), body).await;
        account
    }

    /// Another bill for the same payer, made at the desk. What is left to pay of it comes back.
    async fn billed_at_the_desk(&self, account: Uuid, amount_minor: i64) -> i64 {
        let bill = json!({ "account_id": account, "lines": [{ "description": "Towel", "amount_minor": amount_minor }] });
        self.w.done("POST", "/v1/invoices", bill).await["open_minor"].as_i64().unwrap()
    }

    /// As if whoever waits to pay had joined on the last day of last month, just before midnight. Says what that day costs.
    async fn joined_last_month(&self) -> i64 {
        let last = month().0.pred_opt().unwrap();
        let life: Value = sqlx::query_scalar("SELECT agreed -> 'life' FROM members.waiting_membership").fetch_one(&self.w.pool).await.unwrap();
        let life = life.to_string().replace(&harbor::billing::settings::today("America/New_York").to_string(), &last.to_string());
        let one_day = harbor_core::membership::owed(&serde_json::from_str(&life).unwrap(), last, last, 1)[0].total();
        assert!(one_day > 0 && one_day < PRICE / 20, "{one_day}");
        sqlx::query("UPDATE members.waiting_membership SET starts_on = $1, due_minor = $2, agreed = agreed || jsonb_build_object('life', $3::jsonb, 'first', agreed -> 'first' || jsonb_build_object('total_minor', $2::bigint, 'taxes', '[]'::jsonb,
               'lines', jsonb_build_array(jsonb_build_object('what', 'One Club', 'from', $1::date, 'to', $1::date, 'amount_minor', $2::bigint)))) WHERE state = 'waiting'")
            .bind(last)
            .bind(one_day)
            .bind(&life)
            .execute(&self.w.pool)
            .await
            .unwrap();
        one_day
    }

    /// Nobody is a member, owes anything or is billed by a run for what is not paid yet.
    async fn nothing_began(&self, person: Uuid) {
        let (memberships, bills, _) = self.has(person).await;
        assert_eq!((memberships, bills, self.owes(person).await), (0, 0, 0));
        assert_eq!(self.written(person, "membership.joined").await, 0);
    }

    /// The bill from the desk is all there is.
    async fn nothing_but_the_bill(&self, person: Uuid) {
        let (memberships, bills, _) = self.has(person).await;
        assert_eq!((memberships, bills, self.waits(person).await), (0, 1, 0));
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
const WAITING: &str =
    "SELECT count(*) FROM members.waiting_membership w JOIN billing.account a ON a.id = w.account_id WHERE a.person_id = $1 AND w.state = 'waiting'";
const CREDIT: &str = "SELECT coalesce(-sum(e.amount_minor), 0)::bigint FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id WHERE a.person_id = $1 AND e.ledger_code = 'credit'";

const ASIDE: &str = "SELECT coalesce(-sum(e.amount_minor), 0)::bigint FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id WHERE a.person_id = $1 AND e.ledger_code = 'set_aside'";
const COUNTED_ON: &str = "SELECT coalesce(sum((w.agreed #>> '{first,total_minor}')::bigint - w.due_minor), 0)::bigint FROM members.waiting_membership w JOIN billing.account a ON a.id = w.account_id WHERE a.person_id = $1 AND w.state = 'waiting'";

fn url(reply: &Reply) -> &str {
    reply.body["pay_url"].as_str().unwrap_or_else(|| panic!("no page to pay: {}", reply.body))
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_begins_when_its_first_payment_has_arrived(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    assert_eq!((joined.status, joined.body["state"].as_str()), (201, Some("waiting")), "{}", joined.body);
    s.nothing_began(iris).await;
    assert_eq!((s.waits(iris).await, s.written(iris, "membership.waiting").await), (1, 1));

    // Staff see it for what it is, the member too, and it counts nowhere.
    let person = s.w.get(&format!("/v1/people/{iris}")).await;
    assert_eq!((person["waiting"][0]["id"].clone(), person["waiting"][0]["opened"].as_bool()), (joined.body["membership_id"].clone(), Some(false)), "{person}");
    assert_eq!((&person["memberships"], &person["waiting"][0]["plan"]), (&json!([]), &json!("One Club")));
    let mine = s.call(&token, "", "GET", "/v1/me/memberships", None).await.body;
    assert_eq!((mine[0]["state"].as_str(), mine[0]["id"].clone()), (Some("waiting"), joined.body["membership_id"].clone()), "{mine}");
    for path in ["options", "changes/preview"] {
        let (method, body) = if path == "options" { ("GET", None) } else { ("POST", Some(json!({ "kind": "cancel" }))) };
        let path = format!("/v1/me/memberships/{}/{path}", joined.body["membership_id"].as_str().unwrap());
        assert_eq!(s.call(&token, "x", method, &path, body).await.status, 404, "there is nothing to change yet");
    }
    // A run has nothing to bill, and nobody has a debt.
    s.w.billed().await;
    harbor::billing::debts::daily(&s.w.app, s.w.club).await.unwrap();
    s.nothing_began(iris).await;

    let payment = s.at_provider(iris, url(&joined)).await;
    s.nothing_began(iris).await;
    s.says_paid(payment, "n1").await;
    let (memberships, bills, _) = s.has(iris).await;
    assert_eq!((memberships, bills, s.owes(iris).await, s.credit(iris).await, s.waits(iris).await), (1, 1, 0, 0, 0));
    let mine = s.call(&token, "", "GET", "/v1/me/memberships", None).await.body;
    assert_eq!(
        (mine[0]["state"].as_str(), mine[0]["id"].clone(), mine[1].clone()),
        (Some("active"), joined.body["membership_id"].clone(), Value::Null),
        "it kept its id: {mine}"
    );
    assert_eq!(s.written(iris, "membership.joined").await, 1);
    // The payment is for this bill, and the next run bills none of its days again.
    let settled = "SELECT count(*) FROM billing.payment p JOIN billing.invoice i ON i.id = p.invoice_id JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = $1 AND i.total_minor = p.taken_minor";
    assert_eq!(s.number(settled, iris).await, 1);
    s.w.billed().await;
    assert_eq!((s.has(iris).await.1, s.owes(iris).await), (1, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cut_off_while_joining_it_waits_with_its_page_or_was_never_asked_for(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let mut stopped = 0;
    let joined = loop {
        let done = stops::run(stopped + 1, s.join(&token, "one-press")).await;
        match done {
            Some(reply) => break reply,
            None => assert_eq!((s.has(iris).await, s.waits(iris).await), ((0, 0, 0), 0), "stopped at place {}", stopped + 1),
        }
        stopped += 1;
        assert!(stopped < 50);
    };
    assert!(stopped >= 6, "it was stopped while it worked the price out, and before and after its page: {stopped}");
    assert_eq!((joined.status, s.has(iris).await, s.waits(iris).await), (201, (0, 0, 1), 1), "{}", joined.body);

    // The answer never arrived, so the site asks once more with the same key.
    let again = s.join(&token, "one-press").await;
    assert_eq!(
        (again.status, &again.body["membership_id"], &again.body["state"]),
        (201, &joined.body["membership_id"], &joined.body["state"]),
        "{}",
        again.body
    );
    assert_eq!((s.waits(iris).await, again.body.get("link_id"), again.body.get("shown_once")), (1, None, None));
    // Both open the one page, and Harbor keeps what opens neither of them.
    let first = s.at_provider(iris, url(&joined)).await;
    assert_eq!((s.at_provider(iris, url(&again)).await, s.number(TRIES, iris).await), (first, 1));
    let kept: Vec<String> = sqlx::query_scalar("SELECT to_jsonb(k)::text FROM platform.request_key k UNION ALL SELECT to_jsonb(l)::text FROM billing.method_link l UNION ALL SELECT to_jsonb(b)::text FROM members.way_back b UNION ALL SELECT to_jsonb(a)::text FROM platform.audit_log a UNION ALL SELECT to_jsonb(o)::text FROM platform.outbox_event o")
        .fetch_all(&s.w.pool)
        .await
        .unwrap();
    for made in [&joined, &again] {
        let secret = url(made).split_once('#').unwrap().1;
        assert!(kept.iter().all(|k| !k.contains(secret)), "a link is in the database");
    }
    // Paid by now, the same request says so and leads nowhere.
    s.says_paid(first, "n1").await;
    let last = s.join(&token, "one-press").await;
    assert_eq!((last.body["state"].as_str(), &last.body["pay_url"]), (Some("active"), &Value::Null), "{}", last.body);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cut_off_while_the_payment_arrives_there_is_all_of_it_or_nothing(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let (payment, due) = s.at_provider(iris, url(&joined)).await;
    let mut stopped = 0;
    while stops::run(stopped + 1, s.w.notice(paid(payment, due), "n1")).await.is_none() {
        stopped += 1;
        assert!(stopped < 60);
        let state: String = sqlx::query_scalar("SELECT state FROM billing.payment WHERE id = $1").bind(payment).fetch_one(&s.w.pool).await.unwrap();
        let (memberships, bills, _) = s.has(iris).await;
        let all = (state.as_str(), memberships, bills, s.waits(iris).await, s.owes(iris).await);
        assert!(all == ("sent", 0, 0, 1, 0) || all == ("paid", 1, 1, 0, 0), "stopped at place {stopped}: {all:?}");
    }
    assert!(stopped >= 6, "it was stopped after the membership, its days, its bill and the payment: {stopped}");
    // The provider sends it again, under the same name and under another.
    s.says_paid((payment, due), "n1").await;
    s.says_paid((payment, due), "n2").await;
    let (memberships, bills, _) = s.has(iris).await;
    assert_eq!((memberships, bills, s.owes(iris).await, s.credit(iris).await, s.number(TRIES, iris).await), (1, 1, 0, 0, 1));
    assert_eq!(s.written(iris, "membership.joined").await, 1);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cut_off_while_the_page_ends_it_still_waits_or_was_taken_back(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    s.at_provider(iris, url(&joined)).await;
    s.later(61).await;
    assert_eq!(s.waits(iris).await, 1, "said once is not enough");
    s.time_goes_by(31).await;
    let mut stopped = 0;
    while stops::run(stopped + 1, pay_links::follow(&s.w.app)).await.is_none() {
        stopped += 1;
        assert!(stopped < 60);
        let (waits, back) = (s.waits(iris).await, s.written(iris, "membership.taken_back").await);
        assert!((waits, back) == (1, 0) || (waits, back) == (0, 1), "stopped at place {stopped}: {waits} {back}");
        s.nothing_began(iris).await;
        s.time_goes_by(5).await;
    }
    assert!(stopped >= 2, "{stopped}");
    assert_eq!((s.waits(iris).await, s.written(iris, "membership.taken_back").await), (0, 1));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_browser_closed_while_paying_leaves_one_membership_one_bill_and_one_payment(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    // Closed before the page of the provider opened. They are back later, in two tabs.
    let (one, two) = tokio::join!(s.join(&token, "b"), s.join(&token, "c"));
    for led in [&one, &two] {
        assert_eq!((led.status, &led.body["membership_id"]), (201, &joined.body["membership_id"]), "{}", led.body);
    }
    let (first, second) = tokio::join!(s.link("open", url(&one)), s.link("open", url(&two)));
    let page = s.link("open", url(&joined)).await;
    assert_eq!((page["state"].as_str(), s.number(TRIES, iris).await), (Some("ready"), 1), "{first} {second} {page}");
    // Back once more while the page is open.
    let open = s.join(&token, "d").await;
    assert_eq!((s.link("read", url(&open)).await["url"].clone(), s.number(TRIES, iris).await), (page["url"].clone(), 1));

    // They pay and close the browser. Only the provider says so, and says it twice.
    let (payment, due) = s.payment(iris).await;
    assert_eq!(page["amount_minor"].as_i64(), Some(due));
    for id in ["n1", "n2"] {
        s.says_paid((payment, due), id).await;
    }
    for link in [&joined, &one, &two, &open] {
        assert!(["done", "settled"].contains(&s.link("open", url(link)).await["state"].as_str().unwrap()));
    }
    assert_eq!(s.link("way-back", url(&joined)).await["begun"], true);
    assert_eq!(s.join(&token, "e").await.status, 409, "they have it by now");
    assert_eq!(s.to_pay(&token, "f").await.status, 409, "nothing is due");
    let (memberships, bills, _) = s.has(iris).await;
    assert_eq!((memberships, bills, s.number(TRIES, iris).await, s.owes(iris).await, s.credit(iris).await), (1, 1, 1, 0, 0));
    let receipts = s.call(&token, "", "GET", "/v1/me/receipts", None).await.body;
    assert_eq!((receipts["receipts"].as_array().unwrap().len(), &receipts["receipts"][0]["state"]), (1, &json!("paid")), "{receipts}");
    assert_eq!(receipts["receipts"][0]["total"]["amount_minor"], due);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_browsers_at_once_buy_it_once(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let other = s.signed_in(iris).await;
    let (one, two) = tokio::join!(s.join(&token, "a"), s.join(&other, "b"));
    assert_eq!((one.status, two.status), (201, 201), "{} {}", one.body, two.body);
    assert_eq!((&one.body["membership_id"], s.waits(iris).await), (&two.body["membership_id"], 1));
    let (_, _) = tokio::join!(s.link("open", url(&one)), s.link("open", url(&two)));
    let first = s.at_provider(iris, url(&one)).await;
    assert_eq!((s.at_provider(iris, url(&two)).await, s.number(TRIES, iris).await), (first, 1));

    // One of them says it was paid in the moment in which the other joins once more.
    let (_, third) = tokio::join!(s.says_paid(first, "n1"), s.join(&other, "c"));
    assert!([201, 409].contains(&third.status), "{}", third.body);
    let (memberships, bills, _) = s.has(iris).await;
    assert_eq!((memberships, bills, s.waits(iris).await, s.owes(iris).await, s.number(TRIES, iris).await), (1, 1, 0, 0, 1));
    // Should the provider take it twice on its page all the same, the second is theirs and a person sees it.
    let twice = harbor::billing::provider::About::Charge {
        reference: Some(first.0),
        provider_ref: "second".into(),
        outcome: harbor::billing::provider::Outcome::Paid { provider_ref: "second".into(), amount_minor: first.1, currency: "USD".into() },
    };
    assert!(s.w.notice(twice, "n2").await.is_success());
    assert_eq!((s.has(iris).await.0, s.has(iris).await.1, s.credit(iris).await), (1, 1, first.1));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_that_ended_takes_it_back_and_money_that_comes_later_is_not_lost(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let (payment, due) = s.at_provider(iris, url(&joined)).await;
    s.later(30).await;
    assert_eq!(s.link("read", url(&joined)).await["state"], "ready");
    s.later(31).await;
    s.later(20).await;
    assert_eq!((s.link("read", url(&joined)).await["state"].clone(), s.waits(iris).await), (json!("closing"), 1), "it may still have been paid");
    s.later(11).await;
    s.nothing_began(iris).await;
    assert_eq!((s.waits(iris).await, s.written(iris, "membership.taken_back").await), (0, 1));
    assert_eq!(s.call(&token, "", "GET", "/v1/me/memberships", None).await.body, json!([]));
    assert_eq!(s.w.get(&format!("/v1/people/{iris}")).await["waiting"], json!([]));
    let secret = url(&joined).split_once('#').unwrap().1;
    assert_eq!(s.call("", "", "POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await.status, 404);
    let told = s.link("way-back", url(&joined)).await;
    assert_eq!(
        (&told["url"], &told["buys"], &told["begun"], &told["choose_at"], &told["paid"]),
        (&json!(BACK), &json!("One Club"), &json!(false), &Value::Null, &Value::Null),
        "{told}"
    );
    let repeat = s.join(&token, "a").await;
    assert_eq!((repeat.body["state"].as_str(), &repeat.body["pay_url"]), (Some("ended"), &Value::Null), "{}", repeat.body);

    // The notice comes after all. Nothing begins behind anybody's back, and a person hears of it now.
    s.says_paid((payment, due), "late").await;
    s.says_paid((payment, due), "late again").await;
    assert_eq!((s.has(iris).await.0, s.has(iris).await.1, s.owes(iris).await, s.credit(iris).await), (0, 0, 0, due));
    let told = s.w.get(&format!("/v1/payments/{payment}")).await;
    assert!(told["state"] == "paid" && told["look"].as_str().unwrap().contains("has not begun"), "{told}");

    // It is their credit, so joining again asks for nothing more and begins at once.
    let next = s.join(&token, "b").await;
    assert_eq!((next.status, next.body["state"].as_str(), &next.body["pay_url"]), (201, Some("active"), &Value::Null), "{}", next.body);
    assert_ne!(next.body["membership_id"], joined.body["membership_id"]);
    assert_eq!((s.has(iris).await.0, s.has(iris).await.1, s.owes(iris).await, s.credit(iris).await), (1, 1, 0, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn silence_ends_nothing_and_a_page_nobody_opened_ends_after_a_day(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    s.at_provider(iris, url(&joined)).await;
    // The provider can no longer be asked.
    sqlx::query("UPDATE billing.payment SET state = 'pending'").execute(&s.w.pool).await.unwrap();
    sqlx::query("UPDATE billing.method_link SET page_state = 'done'").execute(&s.w.pool).await.unwrap();
    for _ in 0..5 {
        s.later(12 * 60).await;
    }
    assert_eq!((s.waits(iris).await, s.written(iris, "membership.taken_back").await), (1, 0), "a payment on its way may arrive");
    // Joining it again leads back also when the first link is too old.
    let back = s.join(&token, "b").await;
    assert_eq!((back.status, &back.body["membership_id"]), (201, &joined.body["membership_id"]), "{}", back.body);
    assert_eq!(s.link("read", url(&back)).await["state"], "on_its_way");

    let (eve, token) = s.member("Eve").await;
    let joined = s.join(&token, "a").await;
    s.later(23 * 60).await;
    assert_eq!(s.waits(eve).await, 1);
    s.later(61).await;
    assert_eq!((s.waits(eve).await, s.number(TRIES, eve).await, s.written(eve, "membership.taken_back").await), (0, 0, 1));
    s.nothing_began(eve).await;
    let again = s.join(&token, "b").await;
    assert_ne!(again.body["membership_id"], joined.body["membership_id"]);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_a_page_from_the_provider_they_try_again_with_the_same_link(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let first = s.at_provider(iris, url(&joined)).await;
    // As if the provider had never made one, and a person looked there and let go.
    sqlx::query("UPDATE billing.method_link SET url = NULL, page_ref = NULL, page_state = 'no_answer', listed_at = now()").execute(&s.w.pool).await.unwrap();
    s.w.done("POST", &format!("/v1/payments/{}/let-go", first.0), json!({ "looked_there": true, "reason": "Not in their list" })).await;
    assert_eq!((s.waits(iris).await, s.written(iris, "membership.taken_back").await), (1, 0));
    let second = s.at_provider(iris, url(&joined)).await;
    assert!(second.0 != first.0 && second.1 == first.1);
    // Both are paid after all: the first is their credit and listed, the second begins the membership.
    s.says_paid(first, "n1").await;
    let told = s.w.get(&format!("/v1/payments/{}", first.0)).await;
    assert!(told["look"].is_string(), "{told}");
    s.says_paid(second, "n2").await;
    assert_eq!((s.has(iris).await.0, s.has(iris).await.1, s.owes(iris).await, s.credit(iris).await), (1, 1, 0, first.1));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_choice_replaces_what_was_not_opened_and_waits_for_what_was(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    // The price of a plan is what somebody on it pays.
    let other: Uuid = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Swim', 'monthly')").bind(other).execute(&s.w.pool).await.unwrap();
    let swimmer = s.w.accounts[0];
    let copy = "WITH m AS (INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) SELECT gen_random_uuid(), account_id, $1, club_id, state, starts_on FROM memberships.membership WHERE account_id = $2 RETURNING id)
      INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on) SELECT gen_random_uuid(), id, $3, 'USD', 'imported', '2020-01-01' FROM m";
    sqlx::query(copy).bind(other).bind(swimmer).bind(PRICE).execute(&s.w.pool).await.unwrap();
    let ask = |plan: Uuid| json!({ "plan_id": plan, "club_id": s.w.club, "return_url": BACK });

    let first = s.join(&token, "a").await;
    let second = s.call(&token, "b", "POST", "/v1/me/memberships", Some(ask(other))).await;
    assert_eq!((second.status, s.waits(iris).await, s.written(iris, "membership.taken_back").await), (201, 1, 1), "{}", second.body);
    assert_ne!(first.body["membership_id"], second.body["membership_id"]);
    s.at_provider(iris, url(&second)).await;
    let payment = s.payment(iris).await;
    let no = s.join(&token, "c").await;
    assert!(no.status == 409 && no.body["type"] == "still_paying" && no.body["detail"].as_str().unwrap().contains("Swim"), "{}", no.body);
    assert_eq!((s.waits(iris).await, s.number(TRIES, iris).await), (1, 1));

    // One way on: the page they have.
    let path = format!("/v1/me/memberships/{}/payment-page", second.body["membership_id"].as_str().unwrap());
    let go = || s.call(&token, "go", "POST", &path, Some(json!({ "return_url": BACK })));
    for page in [go().await, go().await] {
        assert_eq!((page.status, s.at_provider(iris, page.body["url"].as_str().unwrap()).await), (201, payment), "{}", page.body);
    }
    let elsewhere = s.call(&token, "x", "POST", &path, Some(json!({ "return_url": "https://elsewhere.example.com" }))).await;
    assert_eq!(elsewhere.status, 422);
    let (_, eve) = s.member("Eve").await;
    assert_eq!(s.call(&eve, "x", "DELETE", &path, None).await.status, 404, "it is nobody else's");

    // The other: never while a payment is on its way.
    sqlx::query("UPDATE billing.method_link SET page_state = 'paying' WHERE payment_id IS NOT NULL").execute(&s.w.pool).await.unwrap();
    let no = s.call(&token, "", "DELETE", &path, None).await;
    assert_eq!((no.status, no.body["type"].as_str()), (409, Some("on_its_way")), "{}", no.body);
    sqlx::query("UPDATE billing.method_link SET page_state = 'open' WHERE payment_id IS NOT NULL").execute(&s.w.pool).await.unwrap();
    let closing = s.call(&token, "", "DELETE", &path, None).await.body;
    assert_eq!(closing["state"], "closing", "{closing}");
    // It says when they can choose again, in whole minutes, and says the same wherever they look.
    let at: DateTime<Utc> = closing["choose_at"].as_str().unwrap().parse().unwrap();
    let wait = at - Utc::now();
    assert!(at.timestamp() % 60 == 0 && wait > TimeDelta::minutes(35) && wait <= TimeDelta::minutes(37), "{closing}");
    let mine = s.call(&token, "", "GET", "/v1/me/memberships", None).await.body;
    assert_eq!((&mine[0]["choose_at"], &s.call(&token, "", "DELETE", &path, None).await.body), (&closing["choose_at"], &closing));
    assert_eq!(s.link("way-back", url(&second)).await["choose_at"], closing["choose_at"]);
    assert_eq!((s.waits(iris).await, s.written(iris, "membership.given_up").await), (1, 1));
    assert_eq!(s.call(&token, "", "GET", "/v1/me/memberships", None).await.body[0]["payment"], "closing");
    assert_eq!(s.join(&token, "d").await.status, 409, "it is not certain yet that nobody paid");
    s.later(31).await;
    assert_eq!((s.waits(iris).await, s.owes(iris).await), (0, 0));
    assert_eq!(s.call(&token, "", "DELETE", &path, None).await.status, 409);
    let third = s.join(&token, "e").await;
    assert_eq!(third.status, 201, "{}", third.body);

    // One that was never opened makes room at once.
    let path = format!("/v1/me/memberships/{}/payment-page", third.body["membership_id"].as_str().unwrap());
    assert_eq!(s.call(&token, "", "DELETE", &path, None).await.body, json!({ "state": "ended", "choose_at": null }));
    assert_eq!((s.waits(iris).await, s.number(TRIES, iris).await), (0, 1));
    assert_eq!(s.link("way-back", url(&third)).await["buys"], "One Club");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn paid_while_they_give_it_up_it_begins(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    let path = format!("/v1/me/memberships/{}/payment-page", joined.body["membership_id"].as_str().unwrap());
    assert_eq!(s.call(&token, "", "DELETE", &path, None).await.body["state"], "closing");
    s.says_paid(payment, "n1").await;
    s.later(31).await;
    assert_eq!((s.has(iris).await.0, s.has(iris).await.1, s.owes(iris).await, s.credit(iris).await), (1, 1, 0, 0));
    let no = s.call(&token, "", "DELETE", &path, None).await;
    assert_eq!((no.status, no.body["type"].as_str()), (409, Some("not_waiting")), "{}", no.body);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_parent_pays_and_the_child_is_covered_once_that_has_arrived(pool: PgPool) {
    let s = Site::new(pool).await;
    sqlx::query("UPDATE catalog.plan SET people_covered = 2").execute(&s.w.pool).await.unwrap();
    let (iris, token) = s.member("Iris").await;
    let fin = s.person("Fin", "2016-05-06").await;
    sqlx::query("INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) VALUES (gen_random_uuid(), $1, $2, 'guardian', '{view,book_for,pay_for,sign_for}')")
        .bind(iris)
        .bind(fin)
        .execute(&s.w.pool)
        .await
        .unwrap();
    let mut ask = s.ask();
    ask["children"] = json!([fin]);
    let joined = s.call(&token, "a", "POST", "/v1/me/memberships", Some(ask)).await;
    assert_eq!(joined.status, 201, "{}", joined.body);
    let covered = "SELECT count(*) FROM memberships.membership_person WHERE person_id = $1";
    assert_eq!((s.number(covered, fin).await, s.number(covered, iris).await), (0, 0));
    let waits = s.w.get(&format!("/v1/people/{fin}")).await["waiting"][0].clone();
    assert_eq!((waits["covers"].clone(), waits["payer_id"].as_str()), (json!(["Iris", "Fin"]), Some(iris.to_string().as_str())), "{waits}");
    // The same plan for the parent alone is another purchase.
    let payment = s.at_provider(iris, url(&joined)).await;
    assert_eq!(s.join(&token, "b").await.status, 409);

    s.says_paid(payment, "n1").await;
    assert_eq!((s.number(covered, fin).await, s.number(covered, iris).await, s.owes(iris).await), (1, 1, 0));
    let bills = "SELECT count(*) FROM billing.account WHERE person_id = $1";
    assert_eq!((s.number(bills, fin).await, s.number(bills, iris).await), (0, 1), "the parent has the bill");
    assert_eq!(s.join(&token, "c").await.status, 409);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_bill_has_its_tax_and_uses_their_credit(pool: PgPool) {
    let s = Site::new(pool).await;
    let bare = s.member("Iris").await;
    let quote = async |token: &str| {
        let ask = json!({ "plan_id": s.plan, "club_id": s.w.club });
        s.call(token, "", "POST", "/v1/me/memberships/quote", Some(ask)).await.body["due_now"]["amount_minor"].as_i64().unwrap()
    };
    let without = quote(&bare.1).await;
    s.w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    s.w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 100_000, "starts_on": "2020-01-01" } })).await;
    s.w.set(json!({ "plan": { "plan_id": s.plan, "ledger_code": "income", "tax_category": "sales" } })).await;
    let (iris, token) = bare;
    let due = quote(&token).await;
    assert!((due - without - without / 10).abs() <= 1, "{due} {without}");
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    assert_eq!(payment.1, due);
    s.says_paid(payment, "n1").await;
    let (total, tax): (i64, i64) =
        sqlx::query_as("SELECT i.total_minor, i.tax_minor FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = $1")
            .bind(iris)
            .fetch_one(&s.w.pool)
            .await
            .unwrap();
    assert_eq!((total, tax, s.owes(iris).await, s.credit(iris).await), (due, due - without, 0, 0));

    // Somebody with some credit pays the rest, and somebody with enough pays nothing and begins at once.
    for (name, credit, left) in [("Eve", due - 100, 100), ("Gus", due, 0), ("Kai", due + 50, 0)] {
        let (person, token) = s.member(name).await;
        s.gets_credit(person, credit).await;
        assert_eq!(quote(&token).await, left, "{name}");
        let joined = s.join(&token, "a").await;
        if left > 0 {
            s.nothing_began(person).await;
            assert_eq!((s.credit(person).await, s.aside(person).await), (0, credit), "it is kept for this");
            let payment = s.at_provider(person, url(&joined)).await;
            assert_eq!(payment.1, left);
            s.says_paid(payment, "eve").await;
        } else {
            assert_eq!((joined.body["state"].as_str(), &joined.body["pay_url"]), (Some("active"), &Value::Null), "{}", joined.body);
        }
        assert_eq!((s.has(person).await.0, s.has(person).await.1, s.owes(person).await, s.credit(person).await), (1, 1, 0, (credit - due).max(0)), "{name}");
    }
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_can_no_longer_begin_is_put_before_a_person_with_its_money(pool: PgPool) {
    let s = Site::new(pool).await;
    // Blocked meanwhile, and sold the same plan at the desk meanwhile.
    for name in ["Iris", "Eve"] {
        let (person, token) = s.member(name).await;
        let joined = s.join(&token, "a").await;
        let payment = s.at_provider(person, url(&joined)).await;
        let mut had = 0;
        if name == "Iris" {
            let block = "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), $1, '{buy}', 'Threw a chair', current_date - 1, '{}')";
            sqlx::query(block).bind(person).execute(&s.w.pool).await.unwrap();
        } else {
            let desk = common::with_person(&s.w.app, harbor::auth::PERMISSIONS).await;
            let sale = json!({ "plan_id": s.plan, "club_id": s.w.club, "holder_id": person, "payer_id": person, "reason": "At the desk" });
            let sold = billing_help::send(&desk, "POST", "/v1/memberships", sale, None).await;
            assert_eq!((sold.status.as_u16(), sold.body["state"].as_str()), (201, Some("active")), "a sale at the desk begins at once: {}", sold.body);
            had = 1;
        }
        s.says_paid(payment, name).await;
        assert_eq!((s.has(person).await.0, s.has(person).await.1, s.waits(person).await, s.credit(person).await), (had, 0, 0, payment.1), "{name}");
        let told = s.w.get(&format!("/v1/payments/{}", payment.0)).await;
        assert!(told["state"] == "paid" && told["look"].as_str().unwrap().contains("has not begun"), "{told}");
        assert_eq!(s.written(person, "membership.taken_back").await, 1);
    }
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_ends_before_the_payment_arrives_changes_nothing_they_agreed_to(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let one_day = s.joined_last_month().await;
    let payment = s.at_provider(iris, url(&joined)).await;
    assert_eq!(payment.1, one_day);
    s.says_paid(payment, "n1").await;
    let begun = "SELECT count(*) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1 AND m.state = 'active' AND m.starts_on = date_trunc('month', now() AT TIME ZONE 'America/New_York')::date - 1";
    assert_eq!((s.number(begun, iris).await, s.has(iris).await.1, s.owes(iris).await, s.credit(iris).await), (1, 1, 0, 0));
    // This month is billed by its run, once and whole.
    s.w.billed().await;
    assert_eq!((s.has(iris).await.1, s.owes(iris).await), (2, PRICE));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_whose_run_was_over_before_the_payment_is_billed_once(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let one_day = s.joined_last_month().await;
    let payment = s.at_provider(iris, url(&joined)).await;
    // They sit before the page while the month is billed. The run finds nobody.
    let run = s.w.billed().await;
    s.nothing_began(iris).await;
    let left = "SELECT coalesce(left_over, 0)::bigint FROM billing.run WHERE club_id = $1 AND state = 'done' ORDER BY id DESC LIMIT 1";
    let before = s.w.number(left).await;
    s.says_paid(payment, "n1").await;
    assert_eq!((payment.1, s.has(iris).await.0, s.has(iris).await.1, s.owes(iris).await, s.credit(iris).await), (one_day, 1, 1, 0, 0));

    // The run's check names them with the whole month, and the list of runs says that there is one more to look at.
    let id = joined.body["membership_id"].as_str().unwrap();
    let named = async |run: Uuid| {
        let check = s.w.get(&format!("/v1/billing/runs/{run}/check")).await;
        check["listed"].as_array().unwrap().iter().find(|l| l["membership_id"] == id).cloned()
    };
    let listed = named(run).await.unwrap();
    assert_eq!((&listed["reason"], &listed["days"], &listed["amount_minor"]), (&json!("not_billed"), &json!(billing_help::days_in_month()), &json!(PRICE)));
    assert_eq!(s.w.number(left).await, before + 1);
    // They see it coming too.
    let mine = async || s.call(&token, "", "GET", "/v1/me/memberships", None).await.body[0]["next_payment"].clone();
    let today = harbor::billing::settings::today("America/New_York");
    assert_eq!(mine().await, json!({ "on": today, "amount": { "amount_minor": PRICE, "currency": "USD" } }));

    // The next run bills the month, and none after it does so again.
    let second = s.w.billed().await;
    assert_eq!((s.has(iris).await.1, s.owes(iris).await), (2, PRICE));
    assert_ne!(named(second).await.unwrap()["reason"], "not_billed", "it is billed, and not paid yet");
    s.w.billed().await;
    assert_eq!((s.has(iris).await.1, s.owes(iris).await), (2, PRICE));
    assert_eq!(mine().await["on"], json!(month().0 + Months::new(1)));
    let twice = "SELECT count(*) FROM billing.billed_days a JOIN billing.billed_days b ON b.membership_id = a.membership_id AND b.id > a.id AND b.first_day <= a.last_day AND a.first_day <= b.last_day
      WHERE a.club_id = $1";
    assert_eq!(s.w.number(twice).await, 0);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_the_page_counts_on_is_used_by_nothing_else(pool: PgPool) {
    let s = Site::new(pool).await;
    // Paid: the other bill took none of it, and they owe that one and no more.
    let (iris, token) = s.member("Iris").await;
    let account = s.gets_credit(iris, 100).await;
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    assert_eq!((s.credit(iris).await, s.aside(iris).await), (0, 100));
    assert_eq!(s.billed_at_the_desk(account, 80).await, 80, "nothing of it is free");
    let again = s.call(&token, "", "POST", "/v1/me/memberships/quote", Some(json!({ "plan_id": s.plan, "club_id": s.w.club }))).await;
    assert_eq!(again.body["due_now"]["amount_minor"].as_i64(), Some(payment.1), "what they are told stays: {}", again.body);
    s.says_paid(payment, "iris").await;
    let first = "SELECT i.open_minor FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = $1 AND EXISTS (SELECT 1 FROM billing.invoice_line l WHERE l.invoice_id = i.id AND l.membership_id IS NOT NULL)";
    assert_eq!((s.number(first, iris).await, s.owes(iris).await, s.credit(iris).await, s.aside(iris).await), (0, 80, 0, 0));

    // Over without a payment: it is theirs again, once, and the next bill uses it.
    let (eve, token) = s.member("Eve").await;
    let account = s.gets_credit(eve, 100).await;
    let joined = s.join(&token, "a").await;
    let late = s.at_provider(eve, url(&joined)).await;
    s.later(61).await;
    assert_eq!((s.credit(eve).await, s.aside(eve).await), (0, 100), "it may still be paid");
    s.later(31).await;
    assert_eq!((s.waits(eve).await, s.credit(eve).await, s.aside(eve).await), (0, 100, 0));
    assert_eq!(s.billed_at_the_desk(account, 80).await, 0);
    s.says_paid(late, "eve").await;
    assert_eq!((s.has(eve).await.0, s.owes(eve).await, s.credit(eve).await, s.aside(eve).await), (0, 0, 20 + late.1, 0));

    // Given up before the page was opened, and replaced by the same with other people: back each time.
    let (gus, token) = s.member("Gus").await;
    s.gets_credit(gus, 100).await;
    for key in ["a", "b"] {
        let joined = s.join(&token, key).await;
        assert_eq!((s.credit(gus).await, s.aside(gus).await), (0, 100));
        let path = format!("/v1/me/memberships/{}/payment-page", joined.body["membership_id"].as_str().unwrap());
        assert_eq!(s.call(&token, "", "DELETE", &path, None).await.body["state"], "ended");
        assert_eq!((s.credit(gus).await, s.aside(gus).await), (100, 0));
    }
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_paid_ahead_is_set_aside_like_credit(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let account = s.gets_credit(iris, 40).await;
    // Brought over from an old system, where they had paid 60 ahead.
    let ahead = "WITH t AS (SELECT gen_random_uuid() AS id) INSERT INTO billing.ledger_entry (id, txn_id, club_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
      SELECT gen_random_uuid(), t.id, $1, current_date, x.code, x.account, x.amount, 'USD', '{}' FROM t, (VALUES ('receivable', $2::uuid, -60), ('opening', NULL, 60)) x(code, account, amount)";
    sqlx::query(ahead).bind(s.w.club).bind(account).execute(&s.w.pool).await.unwrap();
    let joined = s.join(&token, "a").await;
    assert_eq!((s.owes(iris).await, s.credit(iris).await, s.aside(iris).await), (0, 0, 100));
    let path = format!("/v1/me/memberships/{}/payment-page", joined.body["membership_id"].as_str().unwrap());
    s.call(&token, "", "DELETE", &path, None).await;
    assert_eq!((s.owes(iris).await, s.credit(iris).await, s.aside(iris).await), (-60, 40, 0), "each back to where it was");
    let joined = s.join(&token, "b").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    s.says_paid(payment, "n1").await;
    assert_eq!((s.has(iris).await.1, s.owes(iris).await, s.credit(iris).await, s.aside(iris).await), (1, 0, 0, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_bill_in_the_moment_of_the_payment_or_of_the_end_takes_no_credit_twice(pool: PgPool) {
    let s = Site::new(pool).await;
    for n in 0..6 {
        let (person, token) = s.member(&format!("Iris{n}")).await;
        let account = s.gets_credit(person, 100).await;
        let joined = s.join(&token, "a").await;
        let payment = s.at_provider(person, url(&joined)).await;
        if n % 2 == 0 {
            let notice = format!("n{n}");
            let (_, open) = tokio::join!(s.says_paid(payment, &notice), s.billed_at_the_desk(account, 80));
            assert_eq!((open, s.owes(person).await, s.credit(person).await, s.aside(person).await), (80, 80, 0, 0), "{n}");
            assert_eq!((s.has(person).await.0, s.has(person).await.1), (1, 2));
        } else {
            s.time_goes_by(61).await;
            pay_links::follow(&s.w.app).await.unwrap();
            s.time_goes_by(31).await;
            let (ended, open) = tokio::join!(pay_links::follow(&s.w.app), s.billed_at_the_desk(account, 80));
            ended.unwrap();
            // Whichever was first: what was set aside is theirs again, and the bill used it or did not.
            assert!(open == 0 || open == 80, "{open}");
            assert_eq!((s.owes(person).await, s.credit(person).await, s.aside(person).await), (open, 20 + open, 0), "{n}");
            s.nothing_but_the_bill(person).await;
        }
    }
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cut_off_while_credit_is_given_back_it_is_back_whole_or_not_at_all(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    s.gets_credit(iris, 100).await;
    let joined = s.join(&token, "a").await;
    s.at_provider(iris, url(&joined)).await;
    s.later(61).await;
    s.time_goes_by(31).await;
    let mut stopped = 0;
    while stops::run(stopped + 1, pay_links::follow(&s.w.app)).await.is_none() {
        stopped += 1;
        assert!(stopped < 60);
        let now = (s.waits(iris).await, s.credit(iris).await, s.aside(iris).await);
        assert!(now == (1, 0, 100) || now == (0, 100, 0), "stopped at place {stopped}: {now:?}");
        s.time_goes_by(5).await;
    }
    assert_eq!((s.waits(iris).await, s.credit(iris).await, s.aside(iris).await), (0, 100, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_records_that_both_buy_something_become_one_when_nothing_is_open(pool: PgPool) {
    let s = Site::new(pool).await;
    let editor = common::with_person(&s.w.app, &["people.read", "people.write"]).await;
    let merge = async |keep: Uuid, gone: Uuid| {
        let pair = editor.get(&format!("/v1/people/{keep}/merge/{gone}")).await.body;
        let body = json!({ "other_id": gone, "other_version": pair["other"]["version"], "reason": "Same birth date and address" });
        let done = billing_help::send(&editor, "POST", &format!("/v1/people/{keep}/merge"), body, pair["keep"]["version"].as_i64()).await;
        (pair, done)
    };
    let ((iris, one), (eve, two)) = (s.member("Iris").await, s.member("Eve").await);
    s.gets_credit(iris, 30).await;
    s.gets_credit(eve, 50).await;
    let (first, second) = (s.join(&one, "a").await, s.join(&two, "a").await);

    // While one of them can pay, they stay two, whichever is kept.
    let payment = s.at_provider(eve, url(&second)).await;
    for (keep, gone) in [(iris, eve), (eve, iris)] {
        let (pair, no) = merge(keep, gone).await;
        let stop = &pair["stops"][0];
        assert!(
            stop["person_id"] == json!(eve)
                && stop["text"].as_str().unwrap().contains("One Club at Tidewater a was bought online, and its page to pay is open"),
            "{pair}"
        );
        assert_eq!((no.status.as_u16(), &no.body["detail"]), (409, &stop["text"]), "{}", no.body);
    }
    sqlx::query("UPDATE billing.method_link SET page_state = 'paying' WHERE payment_id IS NOT NULL").execute(&s.w.pool).await.unwrap();
    let (pair, no) = merge(iris, eve).await;
    assert!(no.status.as_u16() == 409 && pair["stops"][0]["text"].as_str().unwrap().contains("is on its way"), "{pair}");
    assert_eq!((s.waits(iris).await, s.waits(eve).await, s.aside(iris).await, s.aside(eve).await), (1, 1, 30, 50));

    // Paid, it is a membership like any other, and the one that waits goes on waiting on the record that is kept.
    s.says_paid(payment, "eve").await;
    let (pair, done) = merge(iris, eve).await;
    assert_eq!((pair["stops"].clone(), done.status.as_u16()), (json!([]), 200), "{pair} {}", done.body);
    assert_eq!((s.waits(iris).await, s.has(iris).await.0, s.owes(iris).await, s.credit(iris).await, s.aside(iris).await), (1, 1, 0, 0, 30));
    s.later(24 * 60 + 1).await;
    assert_eq!((s.waits(iris).await, s.credit(iris).await, s.aside(iris).await), (0, 30, 0), "nobody opened it: {}", first.body);

    // Two that wait and were not opened: the one of the record that goes is taken back.
    let ((gus, one), (kai, two)) = (s.member("Gus").await, s.member("Kai").await);
    s.gets_credit(gus, 30).await;
    s.gets_credit(kai, 50).await;
    let (stays, goes) = (s.join(&one, "a").await, s.join(&two, "a").await);
    let (pair, done) = merge(gus, kai).await;
    assert_eq!(done.status.as_u16(), 200, "{}", done.body);
    assert!(pair["settles"].to_string().contains("One Club, which the other record began, is taken back"), "{pair}");
    assert_eq!((s.waits(gus).await, s.credit(gus).await, s.aside(gus).await), (1, 50, 30));
    let state = "SELECT state FROM members.waiting_membership WHERE id = $1::text::uuid";
    for (joined, is) in [(&stays, "waiting"), (&goes, "ended")] {
        let now: String = sqlx::query_scalar(state).bind(joined.body["membership_id"].as_str().unwrap()).fetch_one(&s.w.pool).await.unwrap();
        assert_eq!(now, is);
    }
    let payment = s.at_provider(gus, url(&stays)).await;
    s.says_paid(payment, "gus").await;
    assert_eq!((s.has(gus).await.0, s.owes(gus).await, s.credit(gus).await, s.aside(gus).await), (1, 0, 50, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_club_changes_meanwhile_is_not_theirs(pool: PgPool) {
    let mut s = Site::new(pool).await;
    sqlx::query("UPDATE catalog.plan SET notice_days = 30, commitment_months = 12").execute(&s.w.pool).await.unwrap();
    s.w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    s.w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 100_000, "starts_on": "2020-01-01" } })).await;
    s.w.set(json!({ "plan": { "plan_id": s.plan, "ledger_code": "income", "tax_category": "sales" } })).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;

    // Everything is different by now, and the plan is not sold any more.
    sqlx::query("UPDATE memberships.membership_price_line SET amount_minor = amount_minor + 1000").execute(&s.w.pool).await.unwrap();
    sqlx::query("UPDATE catalog.plan SET name = 'Gold', notice_days = 90, commitment_months = 24, billing_cadence = 'yearly'")
        .execute(&s.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE billing.tax_rate SET rate_ppm = 200000").execute(&s.w.pool).await.unwrap();
    s.w.set(json!({ "plan": { "plan_id": s.plan, "ledger_code": "income", "tax_category": "none" } })).await;
    sqlx::query("UPDATE billing.club_settings SET prices_include_tax = true").execute(&s.w.pool).await.unwrap();
    s.parts = Arc::new(Billed::new(Arc::new(Closed)));
    // They find their page all the same.
    let back = s.join(&token, "b").await;
    assert_eq!((back.status, s.at_provider(iris, url(&back)).await), (201, payment), "{}", back.body);

    s.says_paid(payment, "n1").await;
    let mine = s.call(&token, "", "GET", "/v1/me/memberships", None).await.body;
    let one = &mine[0];
    assert_eq!(
        (&one["state"], &one["plan"], &one["notice_days"], &one["billing_cadence"]),
        (&json!("active"), &json!("One Club"), &json!(30), &json!("monthly")),
        "{mine}"
    );
    assert_eq!(one["price"]["amount_minor"], PRICE);
    let today = harbor::billing::settings::today("America/New_York");
    assert_eq!(one["commitment_ends_on"], json!(today + Months::new(12) - chrono::Days::new(1)));
    let (total, tax): (i64, i64) =
        sqlx::query_as("SELECT i.total_minor, i.tax_minor FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = $1")
            .bind(iris)
            .fetch_one(&s.w.pool)
            .await
            .unwrap();
    assert!(total == payment.1 && ((total - tax) / 10 - tax).abs() <= 1, "{total} {tax}");
    assert_eq!((s.owes(iris).await, s.credit(iris).await), (0, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_a_day_of_waiting_nothing_begins_by_itself(pool: PgPool) {
    let s = Site::new(pool).await;
    for (name, hours, begins) in [("Iris", 24, true), ("Eve", 26, false)] {
        let (person, token) = s.member(name).await;
        let joined = s.join(&token, "a").await;
        let payment = s.at_provider(person, url(&joined)).await;
        s.time_goes_by(hours * 60).await;
        s.says_paid(payment, name).await;
        let had = (s.has(person).await.0, s.has(person).await.1, s.waits(person).await, s.owes(person).await, s.credit(person).await);
        assert_eq!(had, if begins { (1, 1, 0, 0, 0) } else { (0, 0, 0, 0, payment.1) }, "{name}");
        let told = s.w.get(&format!("/v1/payments/{}", payment.0)).await;
        assert_eq!(told["look"].as_str().is_some_and(|l| l.contains("more than a day")), !begins, "{told}");
    }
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

    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    assert_eq!(now.body["due_now"]["amount_minor"].as_i64(), Some(payment.1));
    // Somebody who looks again meanwhile is shown the same.
    let again = s.call(&token, "", "POST", "/v1/me/memberships/quote", Some(quote(None))).await;
    assert_eq!((again.status, &again.body["due_now"], s.waits(iris).await), (200, &now.body["due_now"], 1), "{}", again.body);

    let (eve, token) = s.member("Eve").await;
    let mut ask = s.ask();
    ask["starts_on"] = json!(next);
    let joined = s.call(&token, "a", "POST", "/v1/me/memberships", Some(ask)).await;
    assert_eq!(
        (joined.status, joined.body["state"].as_str(), &joined.body["pay_url"], s.has(eve).await),
        (201, Some("pending"), &Value::Null, (1, 0, 0)),
        "{}",
        joined.body
    );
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
    let told = s.link("way-back", url).await;
    assert_eq!((&told["url"], &told["buys"], &told["begun"], &told["choose_at"]), (&json!(BACK), &json!("One Club"), &json!(false), &Value::Null), "{told}");
    let nothing = json!({ "club": null, "url": null, "buys": null, "begun": false, "choose_at": null, "purchase": null, "paid": null });
    assert_eq!(s.link("way-back", "https://harbor.example.com/pay#something-else").await, nothing);
    // What waits to be paid here is not a bill, so staff have nothing to send a link for.
    let account: Uuid = sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1").bind(iris).fetch_one(&s.w.pool).await.unwrap();
    assert_eq!(s.w.ask("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await.status, 409);
    // A link that staff send for a bill has no way back.
    let account = s.w.accounts[0];
    s.billed_at_the_desk(account, 80).await;
    let sent = s.w.done("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await;
    let of_staff = s.link("way-back", sent["url"].as_str().unwrap()).await;
    assert!(of_staff["club"].is_string(), "{of_staff}");
    assert_eq!(of_staff, json!({ "club": of_staff["club"], "url": null, "buys": null, "begun": false, "choose_at": null, "purchase": null, "paid": null }));

    let store = json!({ "club_id": s.w.club, "purpose": "store_method", "return_url": BACK });
    let store = s.call(&token, "b", "POST", "/v1/me/payment-pages", Some(store)).await;
    let page = s.link("read", store.body["url"].as_str().unwrap()).await;
    assert_eq!((page["what"].as_str(), page["words"].is_object()), (Some("store"), true), "they agree to the words there: {page}");

    // Without its own address Harbor makes no link, and never one to the site the request came from.
    let mut lost = Site { w: s.w, parts: s.parts, plan: s.plan, app: s.app };
    lost.w.app = App { address: None, ..lost.w.app.clone() };
    assert_eq!(lost.to_pay(&token, "c").await.status, 409);
}

/// The bank says no to the card that was tried on the page.
async fn says_no(s: &Site, payment: (Uuid, i64), code: &str, notice: &str) {
    let provider_ref = format!("demo_{}", payment.0.simple());
    let outcome = Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: code.into(), text: "No".into() };
    assert!(s.w.notice(About::Charge { reference: Some(payment.0), provider_ref, outcome }, notice).await.is_success());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_page_shows_what_they_agreed_to_whatever_the_club_changes_since(pool: PgPool) {
    let s = Site::new(pool).await;
    // Ten in a hundred of tax, and some credit.
    s.w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    s.w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 100_000, "starts_on": "2020-01-01" } })).await;
    s.w.set(json!({ "plan": { "plan_id": s.plan, "ledger_code": "income", "tax_category": "sales" } })).await;
    let (iris, token) = s.member("Iris").await;
    s.gets_credit(iris, 100).await;
    let joined = s.join(&token, "a").await;
    s.at_provider(iris, url(&joined)).await;
    s.later(61).await;
    s.time_goes_by(31).await;
    let mut stopped = 0;
    while stops::run(stopped + 1, pay_links::follow(&s.w.app)).await.is_none() {
        stopped += 1;
        assert!(stopped < 60);
        let now = (s.waits(iris).await, s.credit(iris).await, s.aside(iris).await);
        assert!(now == (1, 0, 100) || now == (0, 100, 0), "stopped at place {stopped}: {now:?}");
        s.time_goes_by(5).await;
    }
    assert_eq!((s.waits(iris).await, s.credit(iris).await, s.aside(iris).await), (0, 100, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_records_that_both_buy_something_become_one_when_nothing_is_open(pool: PgPool) {
    let s = Site::new(pool).await;
    let editor = common::with_person(&s.w.app, &["people.read", "people.write"]).await;
    let merge = async |keep: Uuid, gone: Uuid| {
        let pair = editor.get(&format!("/v1/people/{keep}/merge/{gone}")).await.body;
        let body = json!({ "other_id": gone, "other_version": pair["other"]["version"], "reason": "Same birth date and address" });
        let done = billing_help::send(&editor, "POST", &format!("/v1/people/{keep}/merge"), body, pair["keep"]["version"].as_i64()).await;
        (pair, done)
    };
    let ((iris, one), (eve, two)) = (s.member("Iris").await, s.member("Eve").await);
    s.gets_credit(iris, 30).await;
    s.gets_credit(eve, 50).await;
    let (first, second) = (s.join(&one, "a").await, s.join(&two, "a").await);

    // While one of them can pay, they stay two, whichever is kept.
    let payment = s.at_provider(eve, url(&second)).await;
    for (keep, gone) in [(iris, eve), (eve, iris)] {
        let (pair, no) = merge(keep, gone).await;
        let stop = &pair["stops"][0];
        assert!(
            stop["person_id"] == json!(eve)
                && stop["text"].as_str().unwrap().contains("One Club at Tidewater a was bought online, and its page to pay is open"),
            "{pair}"
        );
        assert_eq!((no.status.as_u16(), &no.body["detail"]), (409, &stop["text"]), "{}", no.body);
    }
    sqlx::query("UPDATE billing.method_link SET page_state = 'paying' WHERE payment_id IS NOT NULL").execute(&s.w.pool).await.unwrap();
    let (pair, no) = merge(iris, eve).await;
    assert!(no.status.as_u16() == 409 && pair["stops"][0]["text"].as_str().unwrap().contains("is on its way"), "{pair}");
    assert_eq!((s.waits(iris).await, s.waits(eve).await, s.aside(iris).await, s.aside(eve).await), (1, 1, 30, 50));

    // Paid, it is a membership like any other, and the one that waits goes on waiting on the record that is kept.
    s.says_paid(payment, "eve").await;
    let (pair, done) = merge(iris, eve).await;
    assert_eq!((pair["stops"].clone(), done.status.as_u16()), (json!([]), 200), "{pair} {}", done.body);
    assert_eq!((s.waits(iris).await, s.has(iris).await.0, s.owes(iris).await, s.credit(iris).await, s.aside(iris).await), (1, 1, 0, 0, 30));
    s.later(24 * 60 + 1).await;
    assert_eq!((s.waits(iris).await, s.credit(iris).await, s.aside(iris).await), (0, 30, 0), "nobody opened it: {}", first.body);

    // Two that wait and were not opened: the one of the record that goes is taken back.
    let ((gus, one), (kai, two)) = (s.member("Gus").await, s.member("Kai").await);
    s.gets_credit(gus, 30).await;
    s.gets_credit(kai, 50).await;
    let (stays, goes) = (s.join(&one, "a").await, s.join(&two, "a").await);
    let (pair, done) = merge(gus, kai).await;
    assert_eq!(done.status.as_u16(), 200, "{}", done.body);
    assert!(pair["settles"].to_string().contains("One Club, which the other record began, is taken back"), "{pair}");
    assert_eq!((s.waits(gus).await, s.credit(gus).await, s.aside(gus).await), (1, 50, 30));
    let state = "SELECT state FROM members.waiting_membership WHERE id = $1::text::uuid";
    for (joined, is) in [(&stays, "waiting"), (&goes, "ended")] {
        let now: String = sqlx::query_scalar(state).bind(joined.body["membership_id"].as_str().unwrap()).fetch_one(&s.w.pool).await.unwrap();
        assert_eq!(now, is);
    }
    let payment = s.at_provider(gus, url(&stays)).await;
    s.says_paid(payment, "gus").await;
    assert_eq!((s.has(gus).await.0, s.owes(gus).await, s.credit(gus).await, s.aside(gus).await), (1, 0, 50, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_club_changes_meanwhile_is_not_theirs(pool: PgPool) {
    let mut s = Site::new(pool).await;
    sqlx::query("UPDATE catalog.plan SET notice_days = 30, commitment_months = 12").execute(&s.w.pool).await.unwrap();
    s.w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    s.w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 100_000, "starts_on": "2020-01-01" } })).await;
    s.w.set(json!({ "plan": { "plan_id": s.plan, "ledger_code": "income", "tax_category": "sales" } })).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;

    // Everything is different by now, and the plan is not sold any more.
    sqlx::query("UPDATE memberships.membership_price_line SET amount_minor = amount_minor + 1000").execute(&s.w.pool).await.unwrap();
    sqlx::query("UPDATE catalog.plan SET name = 'Gold', notice_days = 90, commitment_months = 24, billing_cadence = 'yearly'")
        .execute(&s.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE billing.tax_rate SET rate_ppm = 200000").execute(&s.w.pool).await.unwrap();
    s.w.set(json!({ "plan": { "plan_id": s.plan, "ledger_code": "income", "tax_category": "none" } })).await;
    sqlx::query("UPDATE billing.club_settings SET prices_include_tax = true").execute(&s.w.pool).await.unwrap();
    s.parts = Arc::new(Billed::new(Arc::new(Closed)));
    // They find their page all the same.
    let back = s.join(&token, "b").await;
    assert_eq!((back.status, s.at_provider(iris, url(&back)).await), (201, payment), "{}", back.body);

    s.says_paid(payment, "n1").await;
    let mine = s.call(&token, "", "GET", "/v1/me/memberships", None).await.body;
    let one = &mine[0];
    assert_eq!(
        (&one["state"], &one["plan"], &one["notice_days"], &one["billing_cadence"]),
        (&json!("active"), &json!("One Club"), &json!(30), &json!("monthly")),
        "{mine}"
    );
    assert_eq!(one["price"]["amount_minor"], PRICE);
    let today = harbor::billing::settings::today("America/New_York");
    assert_eq!(one["commitment_ends_on"], json!(today + Months::new(12) - chrono::Days::new(1)));
    let (total, tax): (i64, i64) =
        sqlx::query_as("SELECT i.total_minor, i.tax_minor FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = $1")
            .bind(iris)
            .fetch_one(&s.w.pool)
            .await
            .unwrap();
    assert!(total == payment.1 && ((total - tax) / 10 - tax).abs() <= 1, "{total} {tax}");
    assert_eq!((s.owes(iris).await, s.credit(iris).await), (0, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_a_day_of_waiting_nothing_begins_by_itself(pool: PgPool) {
    let s = Site::new(pool).await;
    for (name, hours, begins) in [("Iris", 24, true), ("Eve", 26, false)] {
        let (person, token) = s.member(name).await;
        let joined = s.join(&token, "a").await;
        let payment = s.at_provider(person, url(&joined)).await;
        s.time_goes_by(hours * 60).await;
        s.says_paid(payment, name).await;
        let had = (s.has(person).await.0, s.has(person).await.1, s.waits(person).await, s.owes(person).await, s.credit(person).await);
        assert_eq!(had, if begins { (1, 1, 0, 0, 0) } else { (0, 0, 0, 0, payment.1) }, "{name}");
        let told = s.w.get(&format!("/v1/payments/{}", payment.0)).await;
        assert_eq!(told["look"].as_str().is_some_and(|l| l.contains("more than a day")), !begins, "{told}");
    }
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

    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    assert_eq!(now.body["due_now"]["amount_minor"].as_i64(), Some(payment.1));
    // Somebody who looks again meanwhile is shown the same.
    let again = s.call(&token, "", "POST", "/v1/me/memberships/quote", Some(quote(None))).await;
    assert_eq!((again.status, &again.body["due_now"], s.waits(iris).await), (200, &now.body["due_now"], 1), "{}", again.body);

    let (eve, token) = s.member("Eve").await;
    let mut ask = s.ask();
    ask["starts_on"] = json!(next);
    let joined = s.call(&token, "a", "POST", "/v1/me/memberships", Some(ask)).await;
    assert_eq!(
        (joined.status, joined.body["state"].as_str(), &joined.body["pay_url"], s.has(eve).await),
        (201, Some("pending"), &Value::Null, (1, 0, 0)),
        "{}",
        joined.body
    );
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
    let told = s.link("way-back", url).await;
    assert_eq!((&told["url"], &told["buys"], &told["begun"], &told["choose_at"]), (&json!(BACK), &json!("One Club"), &json!(false), &Value::Null), "{told}");
    let nothing = json!({ "club": null, "url": null, "buys": null, "begun": false, "choose_at": null, "purchase": null, "paid": null });
    assert_eq!(s.link("way-back", "https://harbor.example.com/pay#something-else").await, nothing);
    // What waits to be paid here is not a bill, so staff have nothing to send a link for.
    let account: Uuid = sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1").bind(iris).fetch_one(&s.w.pool).await.unwrap();
    assert_eq!(s.w.ask("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await.status, 409);
    // A link that staff send for a bill has no way back.
    let account = s.w.accounts[0];
    s.billed_at_the_desk(account, 80).await;
    let sent = s.w.done("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await;
    let of_staff = s.link("way-back", sent["url"].as_str().unwrap()).await;
    assert!(of_staff["club"].is_string(), "{of_staff}");
    assert_eq!(of_staff, json!({ "club": of_staff["club"], "url": null, "buys": null, "begun": false, "choose_at": null, "purchase": null, "paid": null }));

    let store = json!({ "club_id": s.w.club, "purpose": "store_method", "return_url": BACK });
    let store = s.call(&token, "b", "POST", "/v1/me/payment-pages", Some(store)).await;
    let page = s.link("read", store.body["url"].as_str().unwrap()).await;
    assert_eq!((page["what"].as_str(), page["words"].is_object()), (Some("store"), true), "they agree to the words there: {page}");

    // Without its own address Harbor makes no link, and never one to the site the request came from.
    let mut lost = Site { w: s.w, parts: s.parts, plan: s.plan, app: s.app };
    lost.w.app = App { address: None, ..lost.w.app.clone() };
    assert_eq!(lost.to_pay(&token, "c").await.status, 409);
}

/// The bank says no to the card that was tried on the page.
async fn says_no(s: &Site, payment: (Uuid, i64), code: &str, notice: &str) {
    let provider_ref = format!("demo_{}", payment.0.simple());
    let outcome = Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: code.into(), text: "No".into() };
    assert!(s.w.notice(About::Charge { reference: Some(payment.0), provider_ref, outcome }, notice).await.is_success());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_page_shows_what_they_agreed_to_whatever_the_club_changes_since(pool: PgPool) {
    let s = Site::new(pool).await;
    // Ten in a hundred of tax, and some credit.
    sqlx::query("INSERT INTO billing.tax_category (club_id, code, name) VALUES ($1, 'sales', 'Sales tax')").bind(s.w.club).execute(&s.w.pool).await.unwrap();
    sqlx::query("INSERT INTO billing.tax_rate (id, club_id, category, name, rate_ppm, starts_on) VALUES ($1, $2, 'sales', 'State', 100000, '2020-01-01')")
        .bind(Uuid::now_v7())
        .bind(s.w.club)
        .execute(&s.w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE billing.club_settings SET default_tax = 'sales' WHERE club_id = $1").bind(s.w.club).execute(&s.w.pool).await.unwrap();
    let (iris, token) = s.member("Iris").await;
    s.gets_credit(iris, 100).await;
    let quote = s.call(&token, "", "POST", "/v1/me/memberships/quote", Some(json!({ "plan_id": s.plan, "club_id": s.w.club }))).await;
    assert_eq!(quote.status, 200, "{}", quote.body);
    let quote = quote.body;
    let joined = s.join(&token, "a").await;

    let shown = s.link("way-back", url(&joined)).await["purchase"].clone();
    let today = harbor::billing::settings::today("America/New_York");
    let last = month().1;
    let line = &shown["lines"][0];
    assert_eq!((&line["what"], &line["from"], &line["to"], &shown["lines"][1]), (&json!("One Club"), &json!(today), &json!(last), &Value::Null), "{shown}");
    let (net, tax) = (line["amount_minor"].as_i64().unwrap(), shown["taxes"][0]["amount_minor"].as_i64().unwrap());
    assert!((net / 10 - tax).abs() <= 1, "{shown}");
    assert_eq!((shown["credit_minor"].as_i64(), shown["due_minor"].as_i64()), (Some(100), Some(net + tax - 100)), "{shown}");
    assert_eq!((&shown["due_minor"], &shown["then_minor"]), (&quote["due_now"]["amount_minor"], &quote["then"]["amount_minor"]));
    assert_eq!(
        (&shown["notice_days"], &shown["commitment_ends_on"], &shown["starts_on"]),
        (&quote["notice_days"], &quote["commitment_ends_on"], &quote["starts_on"])
    );
    assert_eq!(
        (&shown["then_on"], &shown["billing_cadence"], &shown["payer"], &shown["changed"]),
        (&json!(last.succ_opt()), &json!("monthly"), &json!("Iris V."), &Value::Null)
    );

    // The club changes the plan and its taxes. The page still shows what was agreed, and takes that.
    sqlx::query("UPDATE catalog.plan SET name = 'Two Clubs', notice_days = 90").execute(&s.w.pool).await.unwrap();
    sqlx::query("UPDATE billing.tax_rate SET rate_ppm = 200000").execute(&s.w.pool).await.unwrap();
    assert_eq!(s.link("way-back", url(&joined)).await["purchase"], shown);
    let payment = s.at_provider(iris, url(&joined)).await;
    assert_eq!(Some(payment.1), shown["due_minor"].as_i64());
    s.says_paid(payment, "n1").await;
    let told = s.link("way-back", url(&joined)).await;
    assert_eq!((&told["purchase"], &told["begun"]), (&shown, &json!(true)), "{told}");
    let (total, taxes): (i64, i64) =
        sqlx::query_as("SELECT i.total_minor, i.tax_minor FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = $1")
            .bind(iris)
            .fetch_one(&s.w.pool)
            .await
            .unwrap();
    assert_eq!((total, taxes), (net + tax, tax), "the bill is what the page showed");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_no_longer_agrees_is_said_and_nothing_is_taken(pool: PgPool) {
    let s = Site::new(pool).await;
    let spoils = [
        ("Iris", "UPDATE members.waiting_membership SET due_minor = due_minor + 1 WHERE account_id IN (SELECT id FROM billing.account WHERE person_id = $1)"),
        (
            "Eve",
            "UPDATE members.waiting_membership SET agreed = jsonb_set(agreed, '{first,lines,0,amount_minor}', '1') WHERE account_id IN (SELECT id FROM billing.account WHERE person_id = $1)",
        ),
        (
            "Omar",
            "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), $1, '{buy}', 'Something for staff only', '2020-01-01', '{}')",
        ),
    ];
    for (name, spoil) in spoils {
        let (person, token) = s.member(name).await;
        let joined = s.join(&token, "a").await;
        sqlx::query(spoil).bind(person).execute(&s.w.pool).await.unwrap();
        let told = s.link("way-back", url(&joined)).await["purchase"]["changed"].clone();
        assert!(told.as_str().is_some_and(|t| !t.contains("staff only")), "{name}: {told}");
        let secret = url(&joined).split_once('#').unwrap().1;
        let r = s.call("", "", "POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
        assert_eq!((r.status, r.body["type"].as_str()), (409, Some("changed")), "{name}: {}", r.body);
        assert!(r.body["detail"].as_str().unwrap().contains("Nothing was taken"), "{}", r.body);
        assert_eq!(s.number(TRIES, person).await, 0, "{name}: the provider was never asked");
        s.nothing_began(person).await;
    }
    // Choosing again does not lead back to what no longer holds.
    let eve = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Eve'").fetch_one(&s.w.pool).await.unwrap();
    let token = s.signed_in(eve).await;
    let again = s.join(&token, "b").await;
    assert_eq!((s.waits(eve).await, s.link("way-back", url(&again)).await["purchase"]["changed"].clone()), (1, Value::Null));
    s.at_provider(eve, url(&again)).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_that_is_open_already_leads_nowhere_once_something_no_longer_agrees(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    sqlx::query(
        "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), $1, '{buy}', 'Said so', '2020-01-01', '{}')",
    )
    .bind(iris)
    .execute(&s.w.pool)
    .await
    .unwrap();
    let secret = url(&joined).split_once('#').unwrap().1;
    assert_eq!(s.call("", "", "POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await.status, 409);
    // Paid in a window that was open before: nothing begins, and the page does not call it late.
    s.says_paid(payment, "n1").await;
    let told = s.link("way-back", url(&joined)).await;
    assert_eq!((&told["begun"], &told["paid"]["late"], &told["paid"]["still_credit"]), (&json!(false), &json!(false), &json!(true)), "{told}");
    assert_eq!((s.has(iris).await.0, s.credit(iris).await), (0, payment.1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn paid_too_late_the_page_says_what_became_of_the_money(pool: PgPool) {
    let s = Site::new(pool).await;
    let today = harbor::billing::settings::today("America/New_York");
    // One is paid after the page was over, the other more than a day after it was opened.
    for (name, over) in [("Iris", true), ("Eve", false)] {
        let (person, token) = s.member(name).await;
        let joined = s.join(&token, "a").await;
        let payment = s.at_provider(person, url(&joined)).await;
        if over {
            for minutes in [61, 1, 31] {
                s.later(minutes).await;
            }
            assert_eq!(s.waits(person).await, 0);
        } else {
            s.time_goes_by(26 * 60).await;
        }
        s.says_paid(payment, name).await;
        let told = s.link("way-back", url(&joined)).await;
        let paid =
            json!({ "amount_minor": payment.1, "currency": "USD", "on": today, "with": null, "late": true, "given_back_minor": 0, "still_credit": true });
        assert_eq!((&told["begun"], &told["paid"]), (&json!(false), &paid), "{name}: {told}");
        assert_eq!((s.has(person).await.0, s.credit(person).await), (0, payment.1));
        // The club was told, as the page says.
        let listed = s.w.get(&format!("/v1/payments/{}", payment.0)).await;
        assert!(listed["look"].as_str().is_some_and(|l| l.contains("has not begun")), "{listed}");
        if over {
            // They join again with it, and it is their credit no longer.
            s.join(&token, "b").await;
            assert_eq!(s.link("way-back", url(&joined)).await["paid"]["still_credit"], false);
        } else {
            let back = json!({ "amount_minor": payment.1, "reason": "It came too late" });
            s.w.done("POST", &format!("/v1/payments/{}/refunds", payment.0), back).await;
            let told = s.link("way-back", url(&joined)).await["paid"].clone();
            assert_eq!(told["given_back_minor"], payment.1, "{told}");
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refused_card_is_said_and_another_one_can_be_tried_on_the_same_page(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    // The bank wants to hear from the card holder first, which is no refusal.
    says_no(&s, payment, "authentication_required", "n0").await;
    assert_eq!(s.link("read", url(&joined)).await["state"], "ready");
    says_no(&s, payment, "insufficient_funds", "n1").await;
    let page = s.link("read", url(&joined)).await;
    assert_eq!((&page["state"], page["url"].is_string(), page["amount_minor"].as_i64()), (&json!("refused"), true, Some(payment.1)), "{page}");
    s.nothing_began(iris).await;
    assert_eq!((s.waits(iris).await, s.link("way-back", url(&joined)).await["paid"].clone()), (1, Value::Null));
    // Trying again leads to the same page, and never to a second payment.
    let again = s.link("open", url(&joined)).await;
    assert_eq!((&again["state"], &again["url"], s.number(TRIES, iris).await), (&json!("refused"), &page["url"], 1));
    // The way it goes with a card that works, whose name comes with the notice.
    let seen = Seen { paid_with: Some("Visa ending 4242".into()), ..Seen::default() };
    let notice = serde_json::to_vec(&Notice { id: "n2".into(), kind: "test".into(), about: paid(payment.0, payment.1), seen }).unwrap();
    let signature = s.w.sign(&notice).await;
    assert!(s.w.raw_notice(notice, &signature).await.is_success());
    says_no(&s, payment, "insufficient_funds", "heard late").await;
    let told = s.link("way-back", url(&joined)).await;
    assert_eq!((&told["begun"], &told["paid"]["with"], &told["paid"]["late"]), (&json!(true), &json!("Visa ending 4242"), &json!(false)), "{told}");
    assert_eq!((s.link("read", url(&joined)).await["state"].clone(), s.has(iris).await.0, s.owes(iris).await), (json!("done"), 1, 0));
    s.w.sound().await;
}
