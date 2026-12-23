//! A member joins and pays on the club's own site. The membership begins when its first payment has
//! arrived. Whatever is cut off on the way, there is never a membership without its bill or a bill
//! without its membership, nobody owes anything before, and nothing is paid twice or lost.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::sync::Arc;

use adyen_help::{ACCOUNT, Fake, Mover, item};
use axum::body::Body;
use axum::http::Request;
use billing_help::{World, dispute, month, paid, world};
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
            let plans: Vec<(Uuid, Uuid, String)> = sqlx::query_as("SELECT id, content_version_id, name FROM catalog.plan ORDER BY name").fetch_all(db).await?;
            let plan = |(id, version_id, name)| PublicPlan {
                id,
                version_id,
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
        let mut body = json!({ "secret": secret });
        if what == "open" {
            body["agreed"] = self.call("", "", "POST", "/v1/method-links/read", Some(body.clone())).await.body["words"]["version"].clone();
        }
        let r = self.call("", "", "POST", &format!("/v1/method-links/{what}"), Some(body)).await;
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

    /// The provider says that it stored the card with that payment.
    async fn says_kept(&self, payment: (Uuid, i64), token: &str, notice: &str) {
        let about = kept_card(payment.0, token);
        assert!(self.w.notice(about, notice).await.is_success());
    }

    /// The same in the way a provider says it while the payment has no number yet: with who the payer is.
    async fn says_kept_early(&self, payment: (Uuid, i64), token: &str, notice: &str) {
        let account: String =
            sqlx::query_scalar("SELECT account_id::text FROM billing.payment WHERE id = $1").bind(payment.0).fetch_one(&self.w.pool).await.unwrap();
        let About::Kept { payment_ref, token, label, expires_on, .. } = kept_card(payment.0, token) else { unreachable!() };
        assert!(self.w.notice(About::Kept { payment_ref, token, payer: Some(account), label, expires_on }, notice).await.is_success());
    }

    /// Joins, pays and has the card kept. Says which payment that was.
    async fn joined_with(&self, name: &str, card: &str) -> (Uuid, String, (Uuid, i64)) {
        let (person, token) = self.member(name).await;
        let joined = self.join(&token, "a").await;
        let payment = self.at_provider(person, url(&joined)).await;
        self.says_paid(payment, &format!("paid {name}")).await;
        self.says_kept(payment, card, &format!("kept {name}")).await;
        (person, url(&joined).to_string(), payment)
    }

    /// The cards this person pays with, the usual one marked with a star.
    async fn cards(&self, person: Uuid) -> Vec<String> {
        let sql =
            "SELECT m.token_ref || CASE WHEN m.is_default THEN '*' ELSE '' END FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id
                   WHERE a.person_id = $1 AND m.ended_at IS NULL ORDER BY m.id";
        sqlx::query_scalar(sql).bind(person).fetch_all(&self.w.pool).await.unwrap()
    }

    /// The questions the provider was asked to make a page to pay on or to store something.
    async fn asked_for_pages(&self, person: Uuid) -> Vec<Value> {
        let sql =
            "SELECT k.body -> 'what' FROM billing.provider_ask k JOIN billing.payment p ON p.id = k.subject_id JOIN billing.account a ON a.id = p.account_id
                   WHERE a.person_id = $1 AND k.what IN ('pay_page', 'store_page', 'charge') ORDER BY k.id";
        sqlx::query_scalar(sql).bind(person).fetch_all(&self.w.pool).await.unwrap()
    }

    /// The club takes this kind of payment at Adyen, and nothing else online.
    async fn pays_at_adyen(&self, kind: &str) -> Mover {
        let fake = Fake::start().await;
        let other = if kind == "card" { "UPDATE billing.provider_account SET kinds = '{bank}'" } else { "UPDATE billing.provider_account SET state = 'off'" };
        sqlx::query(other).execute(&self.w.pool).await.unwrap();
        let provider = fake.switch_on(&self.w.pool, self.w.club, ACCOUNT, &[kind]).await;
        let reader = || common::with_person(&self.w.app, &["billing.read"]);
        let (desk, boss, lead) = (reader().await, reader().await, reader().await);
        Mover { app: self.w.app.clone(), pool: self.w.pool.clone(), fake, desk, boss, lead, club: self.w.club, provider }
    }

    /// As if what waits had been chosen some days ago, at what the days from then cost. Comes back with what is asked for.
    async fn priced_from(&self, days: i64) -> i64 {
        let today = harbor::billing::settings::today("America/New_York");
        let day = today - TimeDelta::days(days);
        let mut agreed: Value =
            sqlx::query_scalar("SELECT agreed FROM members.waiting_membership WHERE state = 'waiting'").fetch_one(&self.w.pool).await.unwrap();
        let life: Value = serde_json::from_str(&agreed["life"].to_string().replace(&today.to_string(), &day.to_string())).unwrap();
        let first = harbor_core::membership::owed(&serde_json::from_value(life).unwrap(), day, day, 1).remove(0).total();
        agreed["first"]["total_minor"] = json!(first);
        agreed["first"]["lines"].as_array_mut().unwrap().truncate(1);
        agreed["first"]["lines"][0]["amount_minor"] = json!(first);
        agreed["first"]["taxes"] = json!([]);
        let sql = "UPDATE members.waiting_membership SET due_minor = $1, agreed = $2 WHERE state = 'waiting'";
        sqlx::query(sql).bind(first).bind(agreed).execute(&self.w.pool).await.unwrap();
        first
    }

    /// The days since then go by: it was bought and was to begin some days ago.
    async fn days_go_by(&self, bought: i32, first: i32) {
        let sql = "UPDATE members.waiting_membership SET starts_on = starts_on - $2, created_at = created_at - make_interval(days => $1),
             agreed = replace(agreed::text, platform.today(club_id)::text, (platform.today(club_id) - $2)::text)::jsonb WHERE state = 'waiting'";
        assert_eq!(sqlx::query(sql).bind(bought).bind(first).execute(&self.w.pool).await.unwrap().rows_affected(), 1);
    }

    /// Another plan, with somebody on it. The price of a plan is what somebody on it pays.
    async fn swim(&self) -> Uuid {
        let other = Uuid::now_v7();
        sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Swim', 'monthly')").bind(other).execute(&self.w.pool).await.unwrap();
        let copy = "WITH m AS (INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) SELECT gen_random_uuid(), account_id, $1, club_id, state, starts_on FROM memberships.membership WHERE account_id = $2 RETURNING id)
      INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on) SELECT gen_random_uuid(), id, $3, 'USD', 'imported', '2020-01-01' FROM m";
        sqlx::query(copy).bind(other).bind(self.w.accounts[0]).bind(PRICE).execute(&self.w.pool).await.unwrap();
        other
    }

    /// Bills the month after this one.
    async fn next_month_billed(&self) {
        let run = self.w.looked_at(month().0 + Months::new(1), false).await;
        self.w.say_start(run).await;
        assert!(harbor::billing::runs::bill(&self.w.app, run, None).await.unwrap());
    }

    /// Joins from the first day of next month on.
    async fn join_later(&self, token: &str) -> Reply {
        let mut ask = self.ask();
        ask["starts_on"] = json!(month().0 + Months::new(1));
        self.call(token, "a", "POST", "/v1/me/memberships", Some(ask)).await
    }

    async fn first_day_goes_by(&self) {
        let sql = "UPDATE members.waiting_membership SET starts_on = platform.today(club_id) - 1, created_at = created_at - interval '3 days' WHERE state = 'waiting'";
        assert_eq!(sqlx::query(sql).execute(&self.w.pool).await.unwrap().rows_affected(), 1);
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
        let body = json!({ "amount_minor": amount_minor, "reason": "Sorry", "more_than_owed": true });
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
    let other = s.swim().await;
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
    let usd = |minor: i64| json!({ "amount_minor": minor, "currency": "USD" });
    let next = month().0 + Months::new(1);
    let next_end = next + Months::new(1) - chrono::Days::new(1);
    let parts = json!([
        { "what": "One Club", "from": month().0, "to": month().1, "amount": usd(PRICE) },
        { "what": "One Club", "from": next, "to": next_end, "amount": usd(PRICE) },
    ]);
    assert_eq!(mine().await, json!({ "on": today, "amount": usd(2 * PRICE), "parts": parts }));

    // Another run for the month bills it, and none after it does so again.
    let second = s.w.billed().await;
    assert_eq!((s.has(iris).await.1, s.owes(iris).await), (2, PRICE));
    assert_ne!(named(second).await.unwrap()["reason"], "not_billed", "it is billed, and not paid yet");
    s.w.billed().await;
    assert_eq!((s.has(iris).await.1, s.owes(iris).await), (2, PRICE));
    assert_eq!(mine().await, json!({ "on": next, "amount": usd(PRICE), "parts": [parts[1]] }));
    let twice = "SELECT count(*) FROM billing.billed_days a JOIN billing.billed_days b ON b.membership_id = a.membership_id AND b.id > a.id AND b.first_day <= a.last_day AND a.first_day <= b.last_day
      WHERE a.club_id = $1";
    assert_eq!(s.w.number(twice).await, 0);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_they_are_told_of_a_month_left_out_is_what_the_next_run_takes(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    s.joined_last_month().await;
    let payment = s.at_provider(iris, url(&joined)).await;
    s.w.billed().await;
    s.says_paid(payment, "n1").await;
    assert_eq!(s.owes(iris).await, 0);
    let told = s.call(&token, "", "GET", "/v1/me/memberships", None).await.body[0]["next_payment"].clone();
    let rows: Vec<i64> = told["parts"].as_array().unwrap().iter().map(|p| p["amount"]["amount_minor"].as_i64().unwrap()).collect();
    assert_eq!(rows, [PRICE, PRICE], "a row for each month: {told}");
    s.next_month_billed().await;
    assert_eq!(told["amount"]["amount_minor"].as_i64(), Some(s.owes(iris).await), "the sum they were told is the sum that is charged");
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_start_next_month_is_paid_now_and_its_run_does_not_bill_it_again(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let next = month().0 + Months::new(1);
    let end = next + Months::new(1) - chrono::Days::new(1);
    let joined = s.join_later(&token).await;
    assert_eq!((joined.status, joined.body["state"].as_str(), &joined.body["starts_on"]), (201, Some("waiting"), &json!(next)), "{}", joined.body);
    let shown = s.link("way-back", url(&joined)).await["purchase"].clone();
    let line = json!({ "what": "One Club", "from": next, "to": end, "amount_minor": PRICE });
    assert_eq!((&shown["lines"], &shown["then_on"]), (&json!([line]), &json!(end.succ_opt())), "it says for which days the payment is");
    // Before it is paid no run finds anything of it.
    let payment = s.at_provider(iris, url(&joined)).await;
    s.nothing_began(iris).await;
    s.says_paid(payment, "n1").await;
    let one = s.call(&token, "", "GET", "/v1/me/memberships", None).await.body[0].clone();
    assert_eq!((payment.1, &one["state"], &one["starts_on"]), (PRICE, &json!("pending"), &json!(next)), "{one}");
    assert_eq!(one["next_payment"]["on"], json!(end.succ_opt()), "{one}");
    assert_eq!((s.has(iris).await.0, s.has(iris).await.1, s.owes(iris).await, s.credit(iris).await), (1, 1, 0, 0));
    s.w.billed().await;
    s.next_month_billed().await;
    assert_eq!((s.has(iris).await.1, s.owes(iris).await), (1, 0), "the days that are paid are not billed again");
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_start_next_month_that_is_not_paid_never_begins(pool: PgPool) {
    let s = Site::new(pool).await;
    // The page was opened, and nobody paid on it.
    let (iris, token) = s.member("Iris").await;
    let joined = s.join_later(&token).await;
    s.at_provider(iris, url(&joined)).await;
    for minutes in [61, 1, 31] {
        s.later(minutes).await;
    }
    assert_eq!((s.waits(iris).await, s.written(iris, "membership.taken_back").await), (0, 1));
    // The page was not opened before the first day was over.
    let (eve, token) = s.member("Eve").await;
    let joined = s.join_later(&token).await;
    s.first_day_goes_by().await;
    let secret = url(&joined).split_once('#').unwrap().1;
    let open = s.call("", "", "POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    assert_eq!((open.status, open.body["type"].as_str()), (409, Some("changed")), "{}", open.body);
    s.later(1).await;
    assert_eq!((s.waits(eve).await, s.written(eve, "membership.taken_back").await, s.number(TRIES, eve).await), (0, 1, 0));
    s.next_month_billed().await;
    for person in [iris, eve] {
        s.nothing_began(person).await;
    }
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn paid_after_its_first_day_nothing_begins_and_the_money_is_their_credit(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join_later(&token).await;
    let payment = s.at_provider(iris, url(&joined)).await;
    s.first_day_goes_by().await;
    s.says_paid(payment, "n1").await;
    assert_eq!((s.has(iris).await.0, s.has(iris).await.1, s.waits(iris).await, s.owes(iris).await, s.credit(iris).await), (0, 0, 0, 0, PRICE));
    let told = s.w.get(&format!("/v1/payments/{}", payment.0)).await;
    assert!(told["look"].as_str().is_some_and(|l| l.contains("came after that day")), "{told}");
    let page = s.link("way-back", url(&joined)).await;
    assert_eq!((&page["begun"], &page["paid"]["late"], &page["paid"]["still_credit"]), (&json!(false), &json!(true), &json!(true)), "{page}");
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_comes_after_the_first_bill_is_agreed_to_and_kept_as_it_was_read(pool: PgPool) {
    let s = Site::new(pool).await;
    let kept = "SELECT agreed FROM members.waiting_membership w JOIN billing.account a ON a.id = w.account_id WHERE a.person_id = $1";
    let kept = async |person: Uuid| sqlx::query_scalar::<_, Value>(kept).bind(person).fetch_one(&s.w.pool).await.unwrap();
    sqlx::query("UPDATE catalog.plan SET notice_days = 30, commitment_months = 12").execute(&s.w.pool).await.unwrap();
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let page = s.link("read", url(&joined)).await;
    let from = month().1.succ_opt().unwrap().format("%b %-d, %Y");
    let text = page["words"]["text"].as_str().unwrap();
    assert!(text.starts_with(&format!("From {from} Tidewater a charges the card you pay with now $129.00 a month, until you leave.")), "{text}");
    assert!(text.contains("30 days before.") && text.contains("You stay until"), "{text}");

    // Nobody goes on to pay without them.
    let secret = url(&joined).split_once('#').unwrap().1;
    for agreed in [Value::Null, json!("an older one")] {
        let r = s.call("", "", "POST", "/v1/method-links/open", Some(json!({ "secret": secret, "agreed": agreed }))).await;
        assert_eq!((r.status, s.number(TRIES, iris).await), (422, 0), "{}", r.body);
    }
    assert_eq!(kept(iris).await["given"], Value::Null);
    let payment = s.at_provider(iris, url(&joined)).await;
    let first = kept(iris).await;
    assert_eq!((&first["words"], &first["given"]["version"]), (&page["words"], &page["words"]["version"]));
    assert!(first["given"]["at"].is_string(), "{first}");
    s.at_provider(iris, url(&joined)).await;
    s.says_paid(payment, "n1").await;
    assert_eq!(kept(iris).await, first, "the first time counts, and it stays as it was");

    // Whoever has stored a card already is told that this one is charged.
    let (eve, token) = s.member("Eve").await;
    let account = s.gets_credit(eve, 100).await;
    sqlx::query("INSERT INTO billing.payment_method (id, account_id, kind, provider, token_ref, label, is_default) VALUES (gen_random_uuid(), $1, 'card', 'demo', 'tok_eve', 'Visa ending 1111', true)")
        .bind(account)
        .execute(&s.w.pool)
        .await
        .unwrap();
    let joined = s.join(&token, "a").await;
    let page = s.link("read", url(&joined)).await;
    assert!(page["words"]["text"].as_str().unwrap().contains(" charges your Visa ending 1111 $129.00 a month"), "{page}");

    // Who pays is only said when somebody else bought it.
    assert_eq!(s.link("way-back", url(&joined)).await["purchase"]["payer"], Value::Null);
    sqlx::query("UPDATE members.waiting_membership SET made_by = jsonb_build_object('kind', 'member', 'id', $1::text) WHERE state = 'waiting'")
        .bind(iris.to_string())
        .execute(&s.w.pool)
        .await
        .unwrap();
    assert_eq!(s.link("way-back", url(&joined)).await["purchase"]["payer"], "Eve V.");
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

    // From next month on it is that month which is paid now.
    let next = month().0 + Months::new(1);
    let later = s.call(&token, "", "POST", "/v1/me/memberships/quote", Some(quote(Some(next)))).await;
    assert_eq!((&later.body["due_now"]["amount_minor"], &later.body["starts_on"]), (&json!(PRICE), &json!(next)), "{}", later.body);
    assert_eq!((&later.body["due_from"], &later.body["due_to"]), (&json!(next), &json!(next + Months::new(1) - chrono::Days::new(1))));

    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    assert_eq!(now.body["due_now"]["amount_minor"].as_i64(), Some(payment.1));
    // Somebody who looks again meanwhile is shown the same.
    let again = s.call(&token, "", "POST", "/v1/me/memberships/quote", Some(quote(None))).await;
    assert_eq!((again.status, &again.body["due_now"], s.waits(iris).await), (200, &now.body["due_now"], 1), "{}", again.body);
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
    for closed in [Arc::new(Billed::new(Arc::new(Closed))) as Shared, Arc::new(NotYet)] {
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
    let nothing =
        json!({ "club": null, "url": null, "buys": null, "begun": false, "choose_at": null, "purchase": null, "payment": null, "refused": null, "paid": null });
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
    assert_eq!(
        of_staff,
        json!({ "club": of_staff["club"], "url": null, "buys": null, "begun": false, "choose_at": null, "purchase": null, "payment": null, "refused": null, "paid": null })
    );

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
        (&json!(last.succ_opt()), &json!("monthly"), &Value::Null, &Value::Null)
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
        let paid = json!({ "amount_minor": payment.1, "currency": "USD", "on": today, "with": null, "kept": null, "late": true, "given_back_minor": 0, "still_credit": true });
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

fn kept_card(payment: Uuid, token: &str) -> About {
    About::Kept { payment_ref: format!("demo_{}", payment.simple()), token: token.into(), payer: None, label: "Visa ending 4242".into(), expires_on: None }
}

const AGREED: &str = "SELECT count(*) FROM billing.agreement g JOIN billing.account a ON a.id = g.account_id WHERE a.person_id = $1";
const CHARGED: &str =
    "SELECT count(*) FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = $1 AND p.cause <> 'link' AND p.state = 'paid'";
const TRIED: &str = "SELECT count(*) FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id = $1 AND p.cause <> 'link'";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_card_of_the_first_payment_is_kept_and_charged_as_they_read(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let page = s.link("read", url(&joined)).await;
    let first = month().1.succ_opt().unwrap();
    let text = page["words"]["text"].as_str().unwrap().to_string();
    assert!(text.starts_with(&format!("From {} Tidewater a charges the card you pay with now $129.00 a month", first.format("%b %-d, %Y"))), "{text}");
    let payment = s.at_provider(iris, url(&joined)).await;
    // Paying and storing the card are one question.
    let asked = s.asked_for_pages(iris).await;
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!((&asked[0]["pay_page"]["amount_minor"], asked[0]["pay_page"]["keep"]["account"].is_string()), (&json!(payment.1), true), "{asked:?}");
    assert_eq!((s.cards(iris).await.len(), s.number(AGREED, iris).await), (0, 0), "nothing is kept before it is paid");

    s.says_paid(payment, "n1").await;
    s.says_kept(payment, "tok_good_iris", "k1").await;
    assert_eq!(s.cards(iris).await, ["tok_good_iris*"]);
    let told = s.link("way-back", url(&joined)).await;
    assert_eq!(
        (&told["purchase"]["keeps_card"], &told["paid"]["kept"], &told["purchase"]["then_minor"]),
        (&json!(true), &json!("Visa ending 4242"), &json!(PRICE))
    );
    assert_eq!(told["purchase"]["then_on"], json!(first));
    let mine = s.call(&token, "", "GET", "/v1/me/balance", None).await.body;
    assert_eq!(mine[0]["pays_with"], "Visa ending 4242", "{mine}");
    // What they agreed to is the proof for the card, as they read it.
    let account = s.number("SELECT count(*) FROM billing.account WHERE person_id = $1", iris).await;
    let proof: (String, String, bool) = sqlx::query_as(
        "SELECT g.words, g.words_version, g.agreed_at < p.settled_at FROM billing.agreement g JOIN billing.payment p ON p.id = g.payment_id AND p.method_id = g.method_id WHERE p.id = $1",
    )
    .bind(payment.0)
    .fetch_one(&s.w.pool)
    .await
    .unwrap();
    assert_eq!((account, proof), (1, (text, page["words"]["version"].as_str().unwrap().to_string(), true)));

    assert_eq!(s.number(TRIED, iris).await, 0, "nothing more is taken now");
    s.next_month_billed().await;
    assert_eq!((s.number(CHARGED, iris).await, s.w.provider_took().await, s.owes(iris).await), (1, PRICE, 0));
    let again = s.w.looked_at(first, false).await;
    let _ = harbor::billing::runs::bill(&s.w.app, again, None).await;
    assert_eq!((s.number(TRIED, iris).await, s.w.provider_took().await), (1, PRICE), "a month is charged once");
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_its_card_a_paid_membership_begins_and_nobody_is_charged(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    s.says_paid(payment, "n1").await;
    assert_eq!((s.has(iris).await.0, s.owes(iris).await, s.cards(iris).await.len()), (1, 0, 0));
    let told = s.link("way-back", url(&joined)).await;
    assert_eq!((&told["begun"], &told["purchase"]["keeps_card"], &told["paid"]["kept"]), (&json!(true), &json!(true), &Value::Null), "{told}");
    assert_eq!(s.call(&token, "", "GET", "/v1/me/balance", None).await.body[0]["pays_with"], Value::Null, "the site asks them for a card");

    s.next_month_billed().await;
    assert_eq!((s.owes(iris).await, s.number(TRIED, iris).await, s.w.provider_took().await), (PRICE, 0, 0), "billed, and charged from nothing");
    // They add one on its own page, with the words for that.
    let store = json!({ "club_id": s.w.club, "purpose": "store_method", "return_url": BACK });
    let page = s.call(&token, "b", "POST", "/v1/me/payment-pages", Some(store)).await;
    let read = s.link("read", page.body["url"].as_str().unwrap()).await;
    assert_eq!((page.status, &read["what"], &read["state"]), (201, &json!("store"), &json!("new")), "{read}");
    assert!(read["words"]["text"].as_str().unwrap().contains("store the card"));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_told_of_early_late_or_twice_is_kept_once(pool: PgPool) {
    let s = Site::new(pool).await;
    // The card is heard of before the payment, and twice.
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let early = s.at_provider(iris, url(&joined)).await;
    for notice in ["k1", "k1", "k2"] {
        s.says_kept_early(early, "tok_good_iris", notice).await;
    }
    s.nothing_began(iris).await;
    assert_eq!(s.cards(iris).await.len(), 0, "a card without its payment is not kept");
    s.says_paid(early, "n1").await;
    s.says_paid(early, "n2").await;
    assert_eq!((s.cards(iris).await, s.number(AGREED, iris).await), (vec!["tok_good_iris*".to_string()], 1));

    // The other is heard of long after, and the copy after they took the card away.
    let (eve, token) = s.member("Eve").await;
    let joined = s.join(&token, "a").await;
    let late = s.at_provider(eve, url(&joined)).await;
    s.says_paid(late, "n3").await;
    s.time_goes_by(3 * 24 * 60).await;
    s.says_kept(late, "tok_good_eve", "k3").await;
    assert_eq!((s.cards(eve).await, s.number(AGREED, eve).await), (vec!["tok_good_eve*".to_string()], 1));
    sqlx::query("UPDATE billing.payment_method SET is_default = false, ended_at = now() WHERE token_ref = 'tok_good_eve'").execute(&s.w.pool).await.unwrap();
    s.says_kept(late, "tok_good_eve", "k4").await;
    assert_eq!((s.cards(eve).await.len(), s.number(AGREED, eve).await), (0, 1), "a card that was taken away does not come back");
    let written: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'payment_method.added'").fetch_one(&s.w.pool).await.unwrap();
    assert_eq!((written, s.number(TRIES, iris).await, s.number(TRIES, eve).await), (2, 1, 1));
    s.w.sound().await;
}

/// The function that asks the provider can be given one question twice, and the provider may refuse the second.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_that_comes_twice_and_is_refused_the_second_time_takes_nothing_back(pool: PgPool) {
    let s = Site::new(pool).await;
    for (n, name) in ["Iris", "Eve"].into_iter().enumerate() {
        let (person, token) = s.member(name).await;
        let joined = s.join(&token, "a").await;
        let payment = s.at_provider(person, url(&joined)).await;
        let asked: Value =
            sqlx::query_scalar("SELECT body FROM billing.provider_ask WHERE subject_id = $1").bind(payment.0).fetch_one(&s.w.pool).await.unwrap();
        let again = async || {
            let ask = serde_json::from_value(asked.clone()).unwrap();
            let said = harbor::billing::provider::Answer::Refused { why: "The keys are not right.".into() };
            harbor::billing::payments::heard(&s.w.app, &harbor::billing::payments::Heard { ask, said }).await.unwrap();
        };
        // While they pay, and once they have paid.
        if n == 0 {
            again().await;
            assert_eq!((s.waits(person).await, s.link("read", url(&joined)).await["state"].clone()), (1, json!("ready")));
        }
        s.says_paid(payment, &format!("paid {name}")).await;
        again().await;
        s.says_kept(payment, &format!("tok_good_{name}"), &format!("kept {name}")).await;
        again().await;
        s.says_paid(payment, &format!("paid {name} again")).await;
        assert_eq!((s.has(person).await.0, s.owes(person).await, s.credit(person).await), (1, 0, 0));
        assert_eq!((s.cards(person).await, s.number(TRIES, person).await), (vec![format!("tok_good_{name}*")], 1));
        assert_eq!(s.asked_for_pages(person).await.len(), 1, "one page, and nothing beside it");
    }
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_closes_the_page_and_starts_again_pays_once_and_keeps_one_card(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let first = s.at_provider(iris, url(&joined)).await;
    let again = s.join(&token, "b").await;
    assert_eq!((s.at_provider(iris, url(&again)).await, s.asked_for_pages(iris).await.len()), (first, 1), "the same page, and one question");

    // Then it is over, and they buy it anew.
    for minutes in [61, 1, 31] {
        s.later(minutes).await;
    }
    assert_eq!(s.waits(iris).await, 0);
    let anew = s.join(&token, "c").await;
    let second = s.at_provider(iris, url(&anew)).await;
    assert_ne!(first.0, second.0);
    // The card of the page that is over keeps nothing, whenever it is heard of.
    s.says_kept(first, "tok_good_old", "k1").await;
    s.says_paid(second, "n2").await;
    s.says_kept(first, "tok_good_old", "k2").await;
    assert_eq!((s.has(iris).await.0, s.cards(iris).await.len()), (1, 0));
    s.says_kept(second, "tok_good_new", "k3").await;
    s.says_paid(first, "n1").await;
    s.says_kept(first, "tok_good_old", "k4").await;
    assert_eq!(
        (s.cards(iris).await, s.has(iris).await.0, s.credit(iris).await),
        (vec!["tok_good_new*".to_string()], 1, first.1),
        "paid late, it is their credit"
    );
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_first_payment_that_is_refused_keeps_no_card(pool: PgPool) {
    let s = Site::new(pool).await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(iris, url(&joined)).await;
    says_no(&s, payment, "insufficient_funds", "n1").await;
    s.says_kept_early(payment, "tok_good_iris", "k1").await;
    assert_eq!(s.cards(iris).await.len(), 0);
    s.nothing_began(iris).await;
    for minutes in [61, 1, 31] {
        s.later(minutes).await;
    }
    s.says_kept_early(payment, "tok_good_iris", "k2").await;
    assert_eq!((s.cards(iris).await.len(), s.number(AGREED, iris).await, s.waits(iris).await), (0, 0, 0));
    s.next_month_billed().await;
    assert_eq!((s.number(TRIED, iris).await, s.w.provider_took().await), (0, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_card_of_two_people_is_charged_to_each_for_their_own(pool: PgPool) {
    let s = Site::new(pool).await;
    // One card in two hands is stored for each of them, under a name of its own.
    let (iris, ..) = s.joined_with("Iris", "tok_good_1").await;
    let (eve, ..) = s.joined_with("Eve", "tok_good_2").await;
    // A name that belongs to somebody else already is never taken over.
    let (noa, ..) = s.joined_with("Noa", "tok_good_1").await;
    assert_eq!((s.cards(iris).await, s.cards(eve).await, s.cards(noa).await.len()), (vec!["tok_good_1*".to_string()], vec!["tok_good_2*".to_string()], 0));
    assert_eq!((s.has(noa).await.0, s.number(AGREED, noa).await), (1, 0), "the membership begins all the same");
    s.next_month_billed().await;
    assert_eq!((s.owes(iris).await, s.owes(eve).await, s.owes(noa).await), (0, 0, PRICE));
    assert_eq!((s.number(CHARGED, iris).await, s.number(CHARGED, eve).await, s.number(TRIED, noa).await), (1, 1, 0));
    assert_eq!(s.w.provider_took().await, 2 * PRICE);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_card_is_kept_under_older_words_or_without_a_yes(pool: PgPool) {
    let s = Site::new(pool).await;
    // Bought before an update, with the words of that time.
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let old = "UPDATE members.waiting_membership SET agreed = (agreed - 'keeps') || jsonb_build_object('words', jsonb_build_object('version', '2026-12-23', 'text', 'The card you pay with now is not kept.')) WHERE state = 'waiting'";
    sqlx::query(old).execute(&s.w.pool).await.unwrap();
    let payment = s.at_provider(iris, url(&joined)).await;
    assert_eq!(s.asked_for_pages(iris).await[0]["pay_page"]["keep"], Value::Null, "the provider is not asked to store it");
    s.says_paid(payment, "n1").await;
    s.says_kept(payment, "tok_good_iris", "k1").await;
    assert_eq!((s.has(iris).await.0, s.cards(iris).await.len()), (1, 0));
    assert_eq!(s.link("way-back", url(&joined)).await["purchase"]["keeps_card"], false);

    // The words say so, and nobody is known to have agreed to them, or only to others.
    for (n, sql) in [
        "UPDATE members.waiting_membership SET agreed = agreed - 'given' WHERE state = 'waiting'",
        "UPDATE members.waiting_membership SET agreed = jsonb_set(agreed, '{given,version}', '\"2026-12-23\"') WHERE state = 'waiting'",
    ]
    .into_iter()
    .enumerate()
    {
        let (person, token) = s.member(["Eve", "Noa"][n]).await;
        let joined = s.join(&token, "a").await;
        let payment = s.at_provider(person, url(&joined)).await;
        assert_eq!(sqlx::query(sql).execute(&s.w.pool).await.unwrap().rows_affected(), 1);
        s.says_paid(payment, &format!("paid {n}")).await;
        s.says_kept(payment, &format!("tok_good_{n}"), &format!("kept {n}")).await;
        assert_eq!((s.has(person).await.0, s.cards(person).await.len(), s.number(AGREED, person).await), (1, 0, 0), "{sql}");
    }
    // Whoever pays with a card they have stored already read that this one is not kept.
    let (ida, token) = s.member("Ida").await;
    let account = s.gets_credit(ida, 100).await;
    sqlx::query("INSERT INTO billing.payment_method (id, account_id, kind, provider, token_ref, label, is_default) VALUES (gen_random_uuid(), $1, 'card', 'demo', 'tok_ida', 'Visa ending 1111', true)")
        .bind(account)
        .execute(&s.w.pool)
        .await
        .unwrap();
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(ida, url(&joined)).await;
    s.says_paid(payment, "paid ida").await;
    s.says_kept(payment, "tok_good_ida", "kept ida").await;
    assert_eq!(s.cards(ida).await, ["tok_ida*"]);
    // One that cannot be charged any more counts as none. They read that the new one is kept, and it takes its place.
    let (una, token) = s.member("Una").await;
    let account = s.gets_credit(una, 100).await;
    sqlx::query("INSERT INTO billing.payment_method (id, account_id, kind, provider, token_ref, label, is_default, finished, finished_cause) VALUES (gen_random_uuid(), $1, 'card', 'demo', 'tok_una', 'Visa ending 2222', true, 'another', 'expired')")
        .bind(account)
        .execute(&s.w.pool)
        .await
        .unwrap();
    let joined = s.join(&token, "a").await;
    let payment = s.at_provider(una, url(&joined)).await;
    s.says_paid(payment, "paid una").await;
    s.says_kept(payment, "tok_good_una", "kept una").await;
    let mut cards = s.cards(una).await;
    cards.sort();
    assert_eq!(cards, ["tok_good_una*", "tok_una"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn while_another_system_bills_nobody_joins_and_no_kept_card_is_charged(pool: PgPool) {
    let mut s = Site::new(pool).await;
    let there = "INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')";
    let (iris, joined, payment) = s.joined_with("Iris", "tok_good_iris").await;
    // Somebody has read the page when the club goes to the other system.
    let (eve, token) = s.member("Eve").await;
    let begun = s.join(&token, "a").await;
    let page = s.link("read", url(&begun)).await;
    sqlx::query(there).bind(s.w.club).execute(&s.w.pool).await.unwrap();
    let secret = url(&begun).split_once('#').unwrap().1;
    let r = s.call("", "", "POST", "/v1/method-links/open", Some(json!({ "secret": secret, "agreed": page["words"]["version"] }))).await;
    assert_eq!((r.status, s.number(TRIES, eve).await), (409, 0), "{}", r.body);
    let (_, token) = s.member("Noa").await;
    assert_eq!(s.join(&token, "a").await.status, 409);
    // A card that was kept before that is not charged by Harbor now, by itself or by hand.
    let account = account_of(&s, payment.0).await;
    let charge = json!({ "account_id": account, "amount_minor": 100, "how": "stored", "more_than_owed": true });
    assert_eq!(s.w.ask("POST", "/v1/payments", charge).await.status, 409);
    for cause in ["run", "retry", "installment"] {
        let sql = "INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor)
             SELECT gen_random_uuid(), club_id, account_id, method_id, provider_account_id, 'card', 100, 'USD', 'sent', $2, 'demo', '{}' FROM billing.payment WHERE id = $1 AND method_id IS NOT NULL";
        let no = sqlx::query(sql).bind(payment.0).bind(cause).execute(&s.w.pool).await.unwrap_err();
        assert_eq!(no.as_database_error().and_then(|e| e.code()).as_deref(), Some("HB014"), "{cause}: {no}");
    }
    assert_eq!((s.number(TRIED, iris).await, s.w.provider_took().await), (0, 0));
    assert_eq!(s.link("way-back", &joined).await["begun"], true);

    // As a normal Harbor stands today nobody joins by themselves, whatever the club bills with.
    sqlx::query("DELETE FROM platform.run_by").execute(&s.w.pool).await.unwrap();
    s.parts = Arc::new(Billed::default());
    let r = s.join(&token, "b").await;
    assert_eq!((r.status, &r.body["detail"]), (422, &json!("This plan cannot be joined online.")), "{}", r.body);
    assert_eq!(s.w.number("SELECT count(*) FROM members.waiting_membership WHERE club_id = $1 AND state = 'waiting'").await, 1, "only the one from before");
}

async fn account_of(s: &Site, payment: Uuid) -> Uuid {
    sqlx::query_scalar("SELECT account_id FROM billing.payment WHERE id = $1").bind(payment).fetch_one(&s.w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_try_a_day_and_every_hold_count_for_a_kept_card_at_once(pool: PgPool) {
    let s = Site::new(pool).await;
    // One that has no money on it is tried once, however often Harbor looks that day.
    let (iris, ..) = s.joined_with("Iris", "tok_declined_iris").await;
    s.next_month_billed().await;
    assert_eq!((s.number(TRIED, iris).await, s.owes(iris).await), (1, PRICE));
    sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 30").execute(&s.w.pool).await.unwrap();
    for _ in 0..3 {
        harbor::billing::debts::daily(&s.w.app, s.w.club).await.unwrap();
        harbor::billing::debts::installments(&s.w.app, s.w.club).await.unwrap();
    }
    assert_eq!(s.number(TRIED, iris).await, 1, "one try a day");
    // Another day it is tried again, so it was the day that held it back.
    sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 5, created_at = created_at - interval '5 days'").execute(&s.w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment_failure SET created_at = created_at - interval '5 days', updated_at = updated_at - interval '5 days'")
        .execute(&s.w.pool)
        .await
        .unwrap();
    harbor::billing::debts::daily(&s.w.app, s.w.club).await.unwrap();
    assert_eq!(s.number(TRIED, iris).await, 2);

    // Somebody let go of an earlier payment of Eve, so a person has to look first. That holds the new card from the start.
    let (eve, _, payment) = s.joined_with("Eve", "tok_good_eve").await;
    let account = account_of(&s, payment.0).await;
    let old = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, currency, state, cause, provider, actor) VALUES ($1, $2, $3, 'card', 100, 'USD', 'missed', 'link', 'demo', '{}')")
        .bind(old)
        .bind(s.w.club)
        .bind(account)
        .execute(&s.w.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO billing.payment_failure (id, payment_id, account_id, kind, code, cause, next) VALUES (gen_random_uuid(), $1, $2, 'declined', 'let_go', 'let_go', 'person')")
        .bind(old)
        .bind(account)
        .execute(&s.w.pool)
        .await
        .unwrap();
    let why: Option<String> = sqlx::query_scalar("SELECT billing.cannot_charge($1, NULL, 'run')").bind(account).fetch_one(&s.w.pool).await.unwrap();
    assert_eq!(why.as_deref(), Some("person"));
    let run = s.w.looked_at(month().0 + Months::new(1), false).await;
    let _ = harbor::billing::runs::bill(&s.w.app, run, None).await;
    assert_eq!((s.number(TRIED, eve).await, s.w.provider_took().await), (0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_disputes_the_first_payment_is_not_charged_again_with_its_card(pool: PgPool) {
    let s = Site::new(pool).await;
    // The dispute comes after the card, and before it.
    let (iris, _, payment) = s.joined_with("Iris", "tok_good_iris").await;
    s.w.notice(dispute(payment.0, payment.1, "open"), "d1").await;
    let (eve, token) = s.member("Eve").await;
    let joined = s.join(&token, "a").await;
    let second = s.at_provider(eve, url(&joined)).await;
    s.says_paid(second, "n2").await;
    s.w.notice(dispute(second.0, second.1, "open"), "d2").await;
    s.says_kept(second, "tok_good_eve", "k2").await;
    assert_eq!(s.cards(eve).await.len(), 0);
    let run = s.w.looked_at(month().0 + Months::new(1), false).await;
    let _ = harbor::billing::runs::bill(&s.w.app, run, None).await;
    assert_eq!((s.number(TRIED, iris).await, s.number(TRIED, eve).await, s.w.provider_took().await), (0, 0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_read_what_a_member_agreed_to_and_the_address_only_with_the_log(pool: PgPool) {
    let s = Site::new(pool).await;
    let (_, link, payment) = s.joined_with("Iris", "tok_good_iris").await;
    let text = s.link("read", &link).await["words"].clone();
    let membership: Uuid =
        sqlx::query_scalar("SELECT id FROM members.waiting_membership WHERE payment_id = $1").bind(payment.0).fetch_one(&s.w.pool).await.unwrap();
    // A request in a test comes from nowhere, so an address is put in its place.
    sqlx::query(
        "UPDATE members.waiting_membership SET agreed = jsonb_set(jsonb_set(agreed, '{given,came_from}', '\"203.0.113.9\"'), '{given,browser}', '\"Firefox\"')",
    )
    .execute(&s.w.pool)
    .await
    .unwrap();
    let path = format!("/v1/memberships/{membership}/agreement");
    let desk = common::with_person(&s.w.app, &["memberships.read"]).await;
    let seen = desk.get(&path).await.body;
    assert_eq!(
        (&seen["words"], &seen["words_version"], seen["agreed_at"].is_string(), &seen["keeps_card"]),
        (&text["text"], &text["version"], true, &json!(true))
    );
    assert_eq!((&seen["came_from"], &seen["browser"]), (&Value::Null, &Value::Null), "{seen}");
    let boss = common::with_person(&s.w.app, &["memberships.read", "audit.read"]).await;
    let seen = boss.get(&path).await.body;
    assert_eq!((&seen["came_from"], &seen["browser"]), (&json!("203.0.113.9"), &json!("Firefox")), "{seen}");
    // One that was sold at the desk was agreed to there.
    let other: Uuid = sqlx::query_scalar("SELECT id FROM memberships.membership WHERE id <> $1").bind(membership).fetch_one(&s.w.pool).await.unwrap();
    let seen = boss.get(&format!("/v1/memberships/{other}/agreement")).await;
    assert_eq!((seen.status.as_u16(), &seen.body["words"], &seen.body["keeps_card"]), (200, &Value::Null, &json!(false)));
    // Staff who see bills find it with the card, and the address there too only with the log.
    let path = format!("/v1/billing/accounts/{}/agreements", account_of(&s, payment.0).await);
    let money = common::with_person(&s.w.app, &["billing.read"]).await;
    let seen = money.get(&path).await.body;
    assert_eq!((&seen["agreements"][0]["words"], &seen["agreements"][0]["label"]), (&text["text"], &json!("Visa ending 4242")), "{seen}");
    assert_eq!((&seen["agreements"][0]["came_from"], &seen["agreements"][0]["browser"]), (&Value::Null, &Value::Null));
}

/// The same with the provider's own words, in both orders, up to the charge of the next month.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn adyen_stores_the_card_with_the_payment_and_it_is_charged_next_month(pool: PgPool) {
    let s = Site::new(pool).await;
    let m = s.pays_at_adyen("card").await;
    for (n, name) in ["Iris", "Eve"].into_iter().enumerate() {
        let (person, token) = s.member(name).await;
        let joined = s.join(&token, "a").await;
        let payment = s.at_provider(person, url(&joined)).await;
        let account = account_of(&s, payment.0).await.to_string();
        let asked = m.fake.books.lock().unwrap().pages[n].asked.clone();
        assert_eq!(
            (&asked["shopperReference"], &asked["storePaymentMethodMode"], &asked["recurringProcessingModel"]),
            (&json!(account), &json!("enabled"), &json!("Subscription"))
        );
        let (psp, stored) = (format!("PAID{n}"), format!("TOK{name}"));
        m.fake.holds(ACCOUNT, &account, &stored, "4242");
        let paid = item("AUTHORISATION", &psp, "", &payment.0.to_string(), payment.1, true, json!({ "additionalData": { "cardSummary": "4242" } }));
        let created = json!({ "type": "recurring.token.created", "eventId": psp, "data": { "merchantAccount": ACCOUNT, "storedPaymentMethodId": stored, "shopperReference": account, "type": "visa" } });
        if n == 0 {
            assert_eq!(m.notice(std::slice::from_ref(&paid)).await, 200);
            // What cannot be looked up now is told again later, and the payment is there already.
            m.fake.books.lock().unwrap().down = true;
            assert_eq!(m.token_notice(created.clone()).await, 503);
            m.fake.books.lock().unwrap().down = false;
            assert_eq!((s.has(person).await.0, s.cards(person).await.len()), (1, 0));
        }
        assert_eq!(m.token_notice(created.clone()).await, 200);
        if n == 1 {
            assert_eq!(s.cards(person).await.len(), 0);
            assert_eq!(m.notice(std::slice::from_ref(&paid)).await, 200);
        }
        assert_eq!((m.notice(&[paid]).await, m.token_notice(created).await), (axum::http::StatusCode::OK, axum::http::StatusCode::OK));
        assert_eq!((s.cards(person).await, s.has(person).await.0), (vec![format!("{stored}*")], 1));
    }
    s.next_month_billed().await;
    let mut taken: Vec<_> = m.fake.taken().into_iter().map(|t| (t.token, t.amount)).collect();
    taken.sort();
    assert_eq!(taken, [("TOKEve".to_string(), PRICE), ("TOKIris".to_string(), PRICE)]);
}

/// Joins at a club that only takes bank payments, and pays on the page. The bank has it now.
async fn debit_on_its_way(s: &Site, m: &Mover, name: &str, ago: (i32, i32)) -> (Uuid, String, String, (Uuid, i64)) {
    let (person, token) = s.member(name).await;
    let joined = s.join(&token, "a").await;
    let due = s.priced_from(ago.1.into()).await;
    let payment = s.at_provider(person, url(&joined)).await;
    s.days_go_by(ago.0, ago.1).await;
    assert_eq!(payment.1, due);
    m.fake.books.lock().unwrap().pages.last_mut().unwrap().status = "paymentPending".into();
    s.later(10).await;
    (person, token, url(&joined).to_string(), payment)
}

fn debit(payment: (Uuid, i64), psp: &str, good: bool) -> Value {
    let more = json!({ "paymentMethod": "ach", "reason": "Refused", "additionalData": { "refusalReasonRaw": "R01 : Insufficient funds" } });
    item("AUTHORISATION", psp, "", &payment.0.to_string(), payment.1, good, more)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bank_payment_that_takes_days_is_waited_for_and_begins_the_membership(pool: PgPool) {
    let s = Site::new(pool).await;
    let m = s.pays_at_adyen("bank").await;
    let today = harbor::billing::settings::today("America/New_York");
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    let text = s.link("read", url(&joined)).await["words"]["text"].as_str().unwrap().to_string();
    let said = format!(
        "A payment from a bank account takes some days, and your membership begins when it has arrived. If that is after {}, it begins on the day the payment arrives and is billed from then.",
        today.format("%b %-d, %Y")
    );
    assert!(text.ends_with(&said) && text.contains("The bank account you pay with now is not kept"), "{text}");
    let shown = s.priced_from(4).await;
    let payment = s.at_provider(iris, url(&joined)).await;
    s.days_go_by(4, 4).await;
    assert_eq!(m.fake.books.lock().unwrap().pages[0].asked["storePaymentMethodMode"], Value::Null);
    m.fake.books.lock().unwrap().pages[0].status = "paymentPending".into();
    s.later(10).await;

    // Whoever joins again meanwhile is told so, and there is no second payment.
    for key in ["b", "c"] {
        let again = s.join(&token, key).await;
        assert_eq!(
            (again.status, &again.body["membership_id"], &again.body["state"]),
            (201, &joined.body["membership_id"], &json!("waiting")),
            "{}",
            again.body
        );
        assert_eq!(s.link("read", url(&again)).await["state"], "on_its_way");
        assert_eq!(s.link("open", url(&again)).await["state"], "on_its_way");
        // Days go by, and Harbor looks every few minutes.
        s.later(48 * 60).await;
    }
    let mut ask = s.ask();
    ask["starts_on"] = json!(today + chrono::Days::new(3));
    assert_eq!(s.call(&token, "d", "POST", "/v1/me/memberships", Some(ask.clone())).await.body["membership_id"], joined.body["membership_id"]);
    ask["plan_id"] = json!(s.swim().await);
    let no = s.call(&token, "e", "POST", "/v1/me/memberships", Some(ask)).await;
    assert!(no.body["type"] == "still_paying" && no.body["detail"].as_str().unwrap().starts_with("Your payment for One Club is on its way."), "{}", no.body);
    let no = s.call(&token, "", "DELETE", &format!("/v1/me/memberships/{}/payment-page", joined.body["membership_id"].as_str().unwrap()), None).await;
    assert_eq!((no.status, &no.body["type"]), (409, &json!("on_its_way")), "{}", no.body);
    let mine = s.call(&token, "", "GET", "/v1/me/memberships", None).await.body;
    assert_eq!((mine.as_array().unwrap().len(), &mine[0]["state"], &mine[0]["payment"]), (1, &json!("waiting"), &json!("on_its_way")), "{mine}");
    let old = s.link("way-back", url(&joined)).await;
    assert_eq!((&old["payment"], &old["begun"], &old["purchase"]["changed"]), (&json!("on_its_way"), &json!(false), &Value::Null), "{old}");
    s.nothing_began(iris).await;
    assert_eq!((s.waits(iris).await, s.number(TRIES, iris).await, m.fake.books.lock().unwrap().pages.len()), (1, 1, 1));
    assert_eq!(s.w.get(&format!("/v1/payments/{}", payment.0)).await["look"], Value::Null, "nobody has to look at a debit that takes four days");

    // It arrives, and is told twice. The membership begins today and is billed from today.
    for psp in ["PAID1", "PAID1"] {
        assert_eq!(m.notice(&[debit(payment, psp, true)]).await, 200);
    }
    let (starts_on, from, bill): (NaiveDate, NaiveDate, i64) = sqlx::query_as(
        "SELECT m.starts_on, l.period_start, i.total_minor FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
           JOIN billing.invoice i ON i.account_id = a.id JOIN billing.invoice_line l ON l.invoice_id = i.id WHERE a.person_id = $1",
    )
    .bind(iris)
    .fetch_one(&s.w.pool)
    .await
    .unwrap();
    assert_eq!((starts_on, from, s.has(iris).await.0, s.has(iris).await.1), (today, today, 1, 1));
    assert_eq!(s.credit(iris).await - s.owes(iris).await, shown - bill, "every cent of the payment is there");
    assert_eq!(m.fake.taken().len(), 0);
    let page = s.link("way-back", url(&joined)).await;
    assert_eq!((&page["begun"], &page["paid"]["late"], &page["purchase"]["starts_on"]), (&json!(true), &json!(false), &json!(today)), "{page}");
    assert_eq!(s.w.get(&format!("/v1/payments/{}", payment.0)).await["look"], Value::Null);
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_first_day_that_comes_while_the_money_is_on_its_way_moves_and_one_ahead_stays(pool: PgPool) {
    let s = Site::new(pool).await;
    let m = s.pays_at_adyen("bank").await;
    let today = harbor::billing::settings::today("America/New_York");
    let begins = async |person: Uuid| -> NaiveDate {
        let sql = "SELECT m.starts_on FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1";
        sqlx::query_scalar(sql).bind(person).fetch_one(&s.w.pool).await.unwrap()
    };
    // Bought five days ago to begin the day before yesterday.
    let (iris, _, _, payment) = debit_on_its_way(&s, &m, "Iris", (5, 2)).await;
    s.time_goes_by(5 * 24 * 60).await;
    assert_eq!(m.notice(&[debit(payment, "PAID1", true)]).await, 200);
    assert_eq!((begins(iris).await, s.waits(iris).await), (today, 0));
    // Bought to begin next month, and the money comes before that: nothing of it moves.
    let (eve, token) = s.member("Eve").await;
    let joined = s.join_later(&token).await;
    let payment = s.at_provider(eve, url(&joined)).await;
    m.fake.books.lock().unwrap().pages.last_mut().unwrap().status = "paymentPending".into();
    s.later(3 * 24 * 60).await;
    assert_eq!(m.notice(&[debit(payment, "PAID2", true)]).await, 200);
    assert_eq!((begins(eve).await, s.owes(eve).await, s.credit(eve).await), (month().0 + Months::new(1), 0, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bank_payment_that_is_refused_begins_nothing_and_the_member_hears_why(pool: PgPool) {
    let s = Site::new(pool).await;
    let m = s.pays_at_adyen("bank").await;
    let (iris, token, link, payment) = debit_on_its_way(&s, &m, "Iris", (3, 3)).await;
    s.later(3 * 24 * 60).await;
    assert_eq!(m.notice(&[debit(payment, "NO1", false)]).await, 200);
    s.nothing_began(iris).await;
    m.fake.books.lock().unwrap().pages[0].status = "expired".into();
    for minutes in [5, 31] {
        s.later(minutes).await;
    }
    assert_eq!((s.waits(iris).await, s.owes(iris).await, s.credit(iris).await), (0, 0, 0));
    s.nothing_began(iris).await;
    let why = "There was not enough money in the account.";
    let page = s.link("way-back", &link).await;
    assert_eq!((&page["refused"], &page["paid"], &page["payment"]), (&json!(why), &Value::Null, &Value::Null), "{page}");
    let mine = async || s.call(&token, "", "GET", "/v1/me/memberships", None).await.body;
    let told = mine().await;
    assert_eq!((&told[0]["state"], &told[0]["payment"], &told[0]["refused"]), (&json!("ended"), &json!("refused"), &json!(why)), "{told}");
    // They buy it again, and that is all there is to see.
    let again = s.join(&token, "again").await;
    assert_ne!(again.body["membership_id"], told[0]["id"]);
    let told = mine().await;
    assert_eq!((told.as_array().unwrap().len(), &told[0]["payment"]), (1, &json!("to_pay")), "{told}");
    let second = s.at_provider(iris, url(&again)).await;
    assert_eq!(m.notice(&[debit(second, "PAID2", true)]).await, 200);
    assert_eq!((s.has(iris).await.0, s.owes(iris).await), (1, 0));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bank_payment_that_is_taken_back_later_is_owed_and_is_no_second_purchase(pool: PgPool) {
    let s = Site::new(pool).await;
    let m = s.pays_at_adyen("bank").await;
    let (iris, _, _, payment) = debit_on_its_way(&s, &m, "Iris", (0, 0)).await;
    assert_eq!(m.notice(&[debit(payment, "PAID1", true)]).await, 200);
    assert_eq!((s.has(iris).await.0, s.owes(iris).await), (1, 0));
    let back = item("CHARGEBACK", "BACK1", "PAID1", &payment.0.to_string(), payment.1, true, json!({ "paymentMethod": "ach", "reason": "R01" }));
    for _ in 0..2 {
        assert_eq!(m.notice(std::slice::from_ref(&back)).await, 200);
    }
    assert_eq!((s.has(iris).await.0, s.owes(iris).await, s.number(TRIES, iris).await), (1, payment.1, 1));
    s.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_payment_that_was_made_in_time_begins_when_its_word_comes_days_later(pool: PgPool) {
    let s = Site::new(pool).await;
    let m = s.pays_at_adyen("card").await;
    let (iris, token) = s.member("Iris").await;
    let joined = s.join(&token, "a").await;
    s.priced_from(3).await;
    let payment = s.at_provider(iris, url(&joined)).await;
    s.days_go_by(3, 3).await;
    m.fake.books.lock().unwrap().pages[0].status = "completed".into();
    s.later(3 * 24 * 60).await;
    s.nothing_began(iris).await;
    assert_eq!(m.notice(&[item("AUTHORISATION", "PAID1", "", &payment.0.to_string(), payment.1, true, json!({}))]).await, 200);
    assert_eq!((s.has(iris).await.0, s.waits(iris).await), (1, 0));
    s.w.sound().await;
}
