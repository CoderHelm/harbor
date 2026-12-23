//! Payments of teams on one server, which are kept apart: docs/spec/09-hosted-clubs.md. No built release takes
//! any, so these say for themselves that they try it. Both teams always have the same ids, so that a mix up shows.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;
mod stripe_help;
mod team_help;

use std::path::{Path, PathBuf};

use adyen_help::item_of;
use billing_help::{EVERYTHING, month};
use common::{Client, with_person};
use harbor::app::{App, Job, Work};
use harbor::billing::provider::Keys;
use harbor::billing::{self, payments, runs};
use harbor::hosted::teams::operator::Ask;
use serde_json::{Value, json};
use sqlx::PgPool;
use team_help::*;
use uuid::Uuid;

const SECRETS: [&str; 2] =
    ["11112def547aaa06c910c43932b1eb0c71fc68d9d0c057550c48ec2acf6ba056", "22222def547aaa06c910c43932b1eb0c71fc68d9d0c057550c48ec2acf6ba056"];
const PLAN: &str = "20000000-0000-7000-8000-000000000001";

/// What was disputed, as (payment, dispute, amount) in the provider's words.
type Lost = Vec<(String, String, i64)>;

/// A team, and what it has at the provider.
struct One {
    address: &'static str,
    account: &'static str,
    key: &'static str,
    secret: &'static str,
    v: Visitor,
}

struct Two {
    s: Server,
    fake: adyen_help::Fake,
    same: Same,
    keys: PathBuf,
    a: One,
    b: One,
}

fn put_keys(folder: &Path, team: Uuid, provider: Uuid, key: &str, secret: &str) {
    let folder = folder.join(team.to_string());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{provider}.json")), json!({ "api_key": key, "notice_secret": secret }).to_string()).unwrap();
}

fn at_adyen(host: &str, account: &str) -> Value {
    json!({ "merchant_account": account, "environment": "test", "per_second": 10_000, "test_host": host })
}

impl Two {
    /// Two teams with a provider account that is written down, and not tried yet. Their keys are there.
    async fn new(pool: PgPool) -> Self {
        let keys = tempfile::tempdir().unwrap().keep();
        let s = Server::that_tries_payments(pool, keys.clone()).await;
        let (fake, same) = (adyen_help::Fake::start().await, Same::new());
        let mut both = vec![];
        let teams = [("tidewater", "ada@example.com", "TidewaterCards", "key-tidewater"), ("saltmarsh", "ben@example.com", "SaltmarshCards", "key-saltmarsh")];
        for ((address, owner, account, key), secret) in teams.into_iter().zip(SECRETS) {
            let mut v = s.team(address, owner).await;
            v.at(address);
            may_have_providers(&s, address).await;
            same.put_in(&s.app(address).await.pool, "adyen", "off", &at_adyen(&fake.host, account)).await;
            put_keys(&keys, s.found(address).await.id, same.provider, key, secret);
            fake.books.lock().unwrap().keys.insert(key.into(), account.into());
            for n in 0..7 {
                fake.holds(account, &format!("SHOP{n}"), &format!("TOK{n}"), "1001");
            }
            both.push(One { address, account, key, secret, v });
        }
        let b = both.pop().unwrap();
        Self { s, fake, same, keys, a: both.pop().unwrap(), b }
    }

    /// The same, with both accounts tried and switched on.
    async fn on(pool: PgPool) -> Self {
        let mut t = Self::new(pool).await;
        for one in [&mut t.a, &mut t.b] {
            let tried = try_it(&mut one.v, t.same.provider).await;
            assert_eq!(tried["answer"], "works", "{tried}");
            switch(&mut one.v, &t.same, &t.fake.host, one.account, true).await;
        }
        t
    }

    /// What the provider holds for an account by its own books: what it took, less what it gave back.
    fn holds(&self, account: &str) -> i64 {
        let b = self.fake.books.lock().unwrap();
        let taken: i64 = b.taken.iter().filter(|t| t.account == account).map(|t| t.amount).sum();
        let desk: i64 = b.desk.iter().filter(|d| d.0 == account).map(|d| d.2).sum();
        let back: i64 = b.refunds.iter().filter(|r| b.taken.iter().any(|t| t.psp == r.0 && t.account == account)).map(|r| r.1).sum();
        taken + desk - back
    }

    /// Whether nothing at all went out.
    fn silent(&self) -> bool {
        asked(&self.fake).iter().all(|(what, n)| *what == "looks" || *n == 0)
    }
}

async fn try_it(v: &mut Visitor, provider: Uuid) -> Value {
    let r = v.post(&format!("/v1/billing/provider-accounts/{provider}/test"), json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

async fn set(v: &mut Visitor, same: &Same, settings: Value, on: bool) -> common::Reply {
    let part = json!({ "provider": { "id": same.provider, "provider": "adyen", "name": "Cards", "kinds": ["card", "bank"], "key_name": "tidewater", "settings": settings, "on": on } });
    v.post(&format!("/v1/clubs/{}/billing", same.club), part).await
}

async fn switch(v: &mut Visitor, same: &Same, host: &str, account: &str, on: bool) {
    let r = set(v, same, at_adyen(host, account), on).await;
    assert_eq!(r.status, 200, "{}", r.body);
}

async fn press(v: &mut Visitor, payer: Uuid, amount: i64) -> Value {
    let r = v.post("/v1/payments", json!({ "account_id": payer, "amount_minor": amount, "how": "stored", "more_than_owed": true })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    r.body
}

/// The same where nothing may be taken: it is turned down, or written down and never paid.
async fn in_vain(v: &mut Visitor, payer: Uuid) {
    let r = v.post("/v1/payments", json!({ "account_id": payer, "amount_minor": 500, "how": "stored", "more_than_owed": true })).await;
    let missed = r.status == 201 && r.body["state"] == "missed";
    assert!(missed || (r.status == 409 && r.body["type"] == "conflict"), "{} {}", r.status, r.body);
}

async fn tell(v: &mut Visitor, provider: Uuid, item: Value) -> u16 {
    let body = json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": item }] });
    v.post(&format!("/v1/payments/notices/{provider}"), body).await.status.as_u16()
}

/// Says that somebody has looked, and payments may be taken again.
async fn go_on(v: &mut Visitor, stop: &Value) {
    let r = v.post(&format!("/v1/billing/put-back/{}/go-on", stop["id"].as_str().unwrap()), json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
}

async fn stopped(v: &mut Visitor) -> Value {
    v.get("/v1/billing/put-back").await.body["put_back"].clone()
}

/// Makes a bill, and opens the page on which it can be paid.
async fn open_page(v: &mut Visitor, payer: Uuid, amount: i64) {
    let r = v.post("/v1/invoices", json!({ "account_id": payer, "lines": [{ "description": "Locker", "amount_minor": amount }] })).await;
    assert!(r.status.is_success(), "{}", r.body);
    let r = v.post(&format!("/v1/billing/accounts/{payer}/pay-link"), json!({ "kind": "card" })).await;
    assert!(r.status.is_success(), "{}", r.body);
    let secret = r.body["url"].as_str().unwrap().split_once('#').unwrap().1.to_string();
    let r = v.post("/v1/method-links/open", json!({ "secret": secret })).await;
    assert_eq!(r.body["state"], "ready", "{}", r.body);
}

/// Everything in the books and lists of a team that a payment could change.
async fn all_of(pool: &PgPool) -> Vec<(String, Option<String>)> {
    let tables = ["payment", "refund", "dispute", "ledger_line", "payment_method", "method_setup", "payout", "payout_line", "invoice", "provider_account"];
    let mut out = vec![];
    for table in tables {
        let sql = format!("SELECT string_agg(x::text, E'\\n' ORDER BY x::text) FROM billing.{table} x");
        out.push((table.to_string(), sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap()));
    }
    out
}

async fn number(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// The sum of an account in the books of a team.
async fn ledger(pool: &PgPool, code: &str) -> i64 {
    sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code = $1")
        .bind(code)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn state_of(pool: &PgPool, payment: Uuid) -> String {
    sqlx::query_scalar("SELECT state FROM billing.payment WHERE id = $1").bind(payment).fetch_one(pool).await.unwrap()
}

fn team(app: &App) -> Uuid {
    app.team.as_ref().unwrap().id
}

fn id_of(v: &Value) -> Uuid {
    v["id"].as_str().unwrap().parse().unwrap()
}

/// The keys are found by the ids of the team and its provider account. Whatever somebody writes into the settings, no
/// other keys are used, and an account that these keys do not reach takes nothing.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_team_reaches_an_account_by_writing_its_name(pool: PgPool) {
    let mut t = Two::on(pool).await;
    let app = t.s.app("saltmarsh").await;
    let mut settings = at_adyen(&t.fake.host, t.a.account);
    settings["test_keys"] = json!({ "api_key": t.a.key, "notice_secret": t.a.secret });
    set(&mut t.b.v, &t.same, settings, true).await;
    let tried = try_it(&mut t.b.v, t.same.provider).await;
    assert_ne!(tried["answer"], "works", "{tried}");
    ask_all(&mut t.b.v, &t.same).await;
    app.run(Job::Tidy, None).await.unwrap();
    app.run(Job::Follow, None).await.unwrap();
    assert!(t.silent(), "{:?}", asked(&t.fake));
    let name: String = sqlx::query_scalar("SELECT key_name FROM billing.provider_account").fetch_one(&app.pool).await.unwrap();
    assert_ne!(name, "tidewater", "the name of a key is not kept for a team");

    // Without keys of its own there are no others that are used in their place.
    switch(&mut t.b.v, &t.same, &t.fake.host, t.b.account, true).await;
    std::fs::remove_dir_all(t.keys.join(t.s.found("saltmarsh").await.id.to_string())).unwrap();
    in_vain(&mut t.b.v, t.same.payers[6]).await;
    assert!(t.silent());
    t.s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_account_belongs_to_one_team_also_when_two_ask_at_once(pool: PgPool) {
    let mut t = Two::new(pool).await;
    // Both have keys that open the same account.
    let provider = t.same.provider;
    put_keys(&t.keys, t.s.found("saltmarsh").await.id, provider, t.a.key, t.b.secret);
    switch(&mut t.b.v, &t.same, &t.fake.host, t.a.account, false).await;
    let shared = at_adyen(&t.fake.host, t.a.account);
    assert_eq!(set(&mut t.b.v, &t.same, shared.clone(), true).await.status, 409, "not before it was tried");
    let (one, two) = tokio::join!(try_it(&mut t.a.v, provider), try_it(&mut t.b.v, provider));
    let works = [&one, &two].iter().filter(|r| r["answer"] == "works").count();
    assert_eq!(works, 1, "{one} {two}");
    let claims = "SELECT count(*) FROM platform.provider_claim WHERE kind = 'account' AND released_at IS NULL";
    assert_eq!(number(&t.s.main.pool, claims).await, 1);
    let (first, second, late) = if one["answer"] == "works" { (&mut t.a, &mut t.b, &two) } else { (&mut t.b, &mut t.a, &one) };
    assert!(late["note"].as_str().unwrap().contains("another organization"), "{late}");
    assert_eq!(set(&mut first.v, &t.same, shared.clone(), true).await.status, 200);
    assert_eq!(set(&mut second.v, &t.same, shared, true).await.status, 409);
    // The database of the team does not take it either.
    let owner = owner_of(&t.s, second.address).await;
    assert!(sqlx::query("UPDATE billing.provider_account SET state = 'on'").execute(&owner).await.is_err());
    owner.close().await;
    in_vain(&mut second.v, t.same.payers[0]).await;
    assert!(t.silent());
    t.s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_card_reader_belongs_to_one_team_also_when_two_ask_at_once(pool: PgPool) {
    let mut t = Two::on(pool).await;
    let reader = json!({ "provider_account_id": t.same.provider, "device": "P400Plus-275100000", "name": "Side door" });
    let path = format!("/v1/clubs/{}/terminals", t.same.club);
    let (one, two) = tokio::join!(t.a.v.post(&path, reader.clone()), t.b.v.post(&path, reader.clone()));
    let mut said = [one.status.as_u16(), two.status.as_u16()];
    said.sort_unstable();
    assert_eq!(said, [201, 409], "{} {}", one.body, two.body);
    let (has, wants, id) = if one.status == 201 { (&mut t.a, &mut t.b, id_of(&one.body)) } else { (&mut t.b, &mut t.a, id_of(&two.body)) };
    assert_eq!(wants.v.post(&path, reader.clone()).await.status, 409);
    // Once it is taken out of use the other may have it.
    assert_eq!(has.v.send("DELETE", &format!("/v1/terminals/{id}"), None).await.status, 204);
    assert_eq!(wants.v.post(&path, reader).await.status, 201);
    // One that is written down in both and belongs to neither is not asked for anything.
    let ask = json!({ "account_id": t.same.payers[5], "amount_minor": 600, "more_than_owed": true });
    let r = has.v.post(&format!("/v1/terminals/{}/payments", t.same.reader), ask).await;
    assert_ne!(r.body["state"], "paid", "{}", r.body);
    assert!(t.silent());
    t.s.end().await;
}

/// A test that says nothing about whose keys these are claims nothing.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_names_no_account_switches_nothing_on(pool: PgPool) {
    let mut t = Two::new(pool).await;
    let app = t.s.app("tidewater").await;
    let id = id_of(&try_it(&mut t.a.v, t.same.provider).await);
    for (account, claimed) in [(Value::Null, 0), (json!({ "reference": "TidewaterCards", "live": false }), 1)] {
        sqlx::query("UPDATE billing.provider_account SET claim = NULL").execute(&app.pool).await.unwrap();
        sqlx::query("DELETE FROM platform.provider_claim").execute(&t.s.main.pool).await.unwrap();
        let ask =
            json!({ "id": id, "provider_account": t.same.provider, "provider": "adyen", "key_name": "", "settings": {}, "team": team(&app), "what": "works" });
        let heard = json!({ "ask": ask, "said": { "works": { "note": "It works.", "account": account } } });
        payments::heard(&app, &serde_json::from_value(heard).unwrap()).await.unwrap();
        assert_eq!(number(&app.pool, "SELECT count(*) FROM billing.provider_account WHERE claim IS NOT NULL").await, claimed);
        let r = set(&mut t.a.v, &t.same, at_adyen(&t.fake.host, t.a.account), true).await;
        assert_eq!(r.status.is_success(), claimed == 1, "{}", r.body);
    }
    t.s.end().await;
}

/// A notice of the other team, for each kind there is, and one of its own that names another account.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_counts_only_at_the_team_and_account_it_was_made_for(pool: PgPool) {
    let mut t = Two::on(pool).await;
    let app = t.s.app("saltmarsh").await;
    let provider = t.same.provider;
    let paid = press(&mut t.b.v, t.same.payers[0], 500).await;
    let (id, psp, sent) = (id_of(&paid).to_string(), t.fake.taken()[0].psp.clone(), t.same.sent.to_string());
    let before = all_of(&app.pool).await;
    let report = "settlement_detail_report_batch_1.csv";
    let url = format!("{}/reports/download/MerchantAccount/TidewaterCards/{report}", t.fake.host);
    let wrong = [("TidewaterCards", SECRETS[0]), ("SaltmarshCards", SECRETS[0]), ("TidewaterCards", SECRETS[1])];
    for (event, name, original, reference, amount, more) in [
        ("AUTHORISATION", "PSPNEW", "", sent.as_str(), 900, json!({})),
        ("REFUND", "REFNEW", psp.as_str(), id.as_str(), 500, json!({})),
        ("CAPTURE_FAILED", "CAPNEW", psp.as_str(), id.as_str(), 500, json!({ "paymentMethod": "ach" })),
        ("CHARGEBACK", "DISNEW", psp.as_str(), id.as_str(), 500, json!({ "paymentMethod": "ach" })),
        ("CANCELLATION", "CANNEW", psp.as_str(), sent.as_str(), 900, json!({})),
        ("NOTIFICATION_OF_FRAUD", "NOFNEW", psp.as_str(), id.as_str(), 500, json!({})),
        ("REPORT_AVAILABLE", report, "", "", 0, json!({ "reason": url })),
    ] {
        for (account, key) in wrong {
            let notice = item_of((account, key), event, name, original, reference, amount, true, more.clone());
            assert_eq!(tell(&mut t.b.v, provider, notice).await, 400, "{event} of {account}");
        }
        assert_eq!(all_of(&app.pool).await, before, "{event}");
    }
    // A notice about a stored card, signed as a whole.
    let about = |kind: &str, account: &str| {
        let data = json!({ "merchantAccount": account, "storedPaymentMethodId": "TOK0", "shopperReference": "SHOP0", "pspReference": psp, "notificationOfChange": { "reasonCode": "C01" } });
        json!({ "type": kind, "eventId": "E1", "data": data }).to_string()
    };
    let send = async |v: &mut Visitor, body: String, key: &str| {
        v.extra = vec![("hmacsignature".into(), adyen_help::sign_whole(&body, key))];
        let r = v.send_bytes("POST", &format!("/v1/payments/notices/{provider}"), body.into_bytes()).await;
        v.extra.clear();
        r.status.as_u16()
    };
    for kind in ["recurring.token.disabled", "recurring.token.updated"] {
        for (account, key) in wrong {
            assert_eq!(send(&mut t.b.v, about(kind, account), key).await, 400, "{kind} of {account}");
        }
    }
    assert_eq!(send(&mut t.b.v, about("ach.notificationOfChange", ""), SECRETS[0]).await, 400);
    assert_eq!(all_of(&app.pool).await, before);
    // One that never says which account it is about waits for a person, also when it is signed right.
    assert_eq!(send(&mut t.b.v, about("ach.notificationOfChange", ""), SECRETS[1]).await, 200);
    assert_eq!(all_of(&app.pool).await, before);
    let disputed = item_of(("", SECRETS[1]), "CHARGEBACK", "DISNEW", &psp, &id, 500, true, json!({ "additionalData": { "disputeStatus": "Lost" } }));
    assert_eq!(tell(&mut t.b.v, provider, disputed).await, 400);
    // And one that was kept without its account is not read again by the regular work.
    let kept = json!({ "dispute": { "payment_ref": psp, "provider_ref": "DISNEW", "amount_minor": 500, "state": "lost", "reason": null, "code": null } });
    sqlx::query("INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome, about, seen) VALUES ($1, 'DISNEW', 'CHARGEBACK', 'waiting', $2, '{\"no_account\": true}')")
        .bind(provider)
        .bind(kept)
        .execute(&app.pool)
        .await
        .unwrap();
    let disputes = async || number(&app.pool, "SELECT count(*) FROM billing.dispute").await;
    payments::left_waiting(&app).await.unwrap();
    assert_eq!(disputes().await, 0, "nobody knows whose it is");
    sqlx::query("UPDATE billing.provider_notice SET seen = '{\"no_account\": false}' WHERE notice_id = 'DISNEW'").execute(&app.pool).await.unwrap();
    payments::left_waiting(&app).await.unwrap();
    assert_eq!(disputes().await, 1, "with its account it counts");

    // Its own is taken, and changes nothing at the other.
    let other = t.s.app("tidewater").await;
    let then = all_of(&other.pool).await;
    let own = item_of((t.b.account, t.b.secret), "AUTHORISATION", "PSPNEW", "", &sent, 900, true, json!({}));
    assert_eq!(tell(&mut t.b.v, provider, own).await, 200);
    assert_eq!(state_of(&app.pool, t.same.sent).await, "paid");
    assert_eq!(state_of(&other.pool, t.same.sent).await, "sent");
    assert_eq!(all_of(&other.pool).await, then);
    t.s.end().await;
}

/// Questions, answers and jobs lie at a place with the id of the team, and count for no other.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_counts_only_for_the_team_that_asked(pool: PgPool) {
    let mut t = Two::on(pool).await;
    let files = t.s.main.files.clone();
    let [a, b] = [t.s.app("tidewater").await, t.s.app("saltmarsh").await];
    let (team_a, team_b) = (team(&a), team(&b));
    // As on a server whose questions go to a function that holds the keys.
    let away = App { work: Work::Queue, ..a.clone() };
    let desk = with_person(&away, EVERYTHING).await.with("idempotency-key", "once");
    let ask = json!({ "account_id": t.same.payers[0], "amount_minor": 500, "how": "stored", "more_than_owed": true });
    let r = desk.send("POST", "/v1/payments", Some(ask)).await;
    assert_eq!((r.status.as_u16(), r.body["state"].as_str()), (201, Some("sent")), "{}", r.body);
    let place = format!("payments/asks/{team_a}");
    let there = files.list(&place).await.unwrap();
    let [key] = there.as_slice() else { panic!("{there:?}") };
    let (question, name) = (files.get(key).await.unwrap().unwrap(), key.rsplit('/').next().unwrap().to_string());

    // The same question at the place of the other team is not asked.
    let wrong = format!("payments/asks/{team_b}/{name}");
    files.put(&wrong, question).await.unwrap();
    let keys = |one: &One| -> Keys { serde_json::from_value(json!({ "api_key": one.key, "notice_secret": one.secret })).unwrap() };
    assert!(payments::tell(&files, Some(&keys(&t.b)), &wrong).await.is_err());
    files.remove(&wrong).await.unwrap();
    assert!(t.silent());

    payments::tell(&files, Some(&keys(&t.a)), key).await.unwrap();
    assert_eq!(t.fake.taken().len(), 1);
    let id: Uuid = name.trim_end_matches(".json").parse().unwrap();
    let there = files.list(&format!("payments/answers/{team_a}")).await.unwrap();
    let [answer] = there.as_slice() else { panic!("{there:?}") };
    let name = answer.rsplit('/').next().unwrap().to_string();
    let job = format!("jobs/{team_a}/{name}");
    let said = files.get(answer).await.unwrap().expect("the answer lies with the team");
    let before = all_of(&b.pool).await;
    // The answer at the place of the other team, as it is and with the other's name written into it.
    let mut renamed: Value = serde_json::from_slice(&said).unwrap();
    renamed["ask"]["team"] = json!(team_b);
    for bytes in [said.clone(), renamed.to_string().into_bytes()] {
        files.put(&format!("payments/answers/{team_b}/{name}"), bytes).await.unwrap();
        files.put(&format!("jobs/{team_b}/{name}"), files.get(&job).await.unwrap().unwrap()).await.unwrap();
        assert!(t.s.teams.work(&format!("jobs/{team_b}/{name}"), None).await.is_err());
        assert_eq!(all_of(&b.pool).await, before);
    }
    // Also when the other team asked under the same id.
    let same_id = "INSERT INTO billing.provider_ask (id, provider_account_id, what, subject_id, body) VALUES ($1, $2, 'charge', $3, '{}')";
    sqlx::query(same_id).bind(id).bind(t.same.provider).bind(t.same.sent).execute(&b.pool).await.unwrap();
    assert!(payments::heard(&b, &serde_json::from_slice(&said).unwrap()).await.is_err());
    assert_eq!(state_of(&b.pool, t.same.sent).await, "sent");
    t.s.teams.work(&job, None).await.unwrap();
    assert_eq!(state_of(&a.pool, id_of(&r.body)).await, "paid");
    assert_eq!(ledger(&a.pool, "clearing").await, 500);
    assert_eq!(press(&mut t.b.v, t.same.payers[0], 700).await["state"], "paid");
    t.s.end().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_team_put_back_charges_nobody_again_and_its_other_databases_charge_nobody(pool: PgPool) {
    let mut t = Two::on(pool).await;
    t.s.teams.copy_all(None).await.unwrap();
    let copy = copies_of(&t.s, "tidewater").await.0[0].id.to_string();
    let first = press(&mut t.a.v, t.same.payers[0], 500).await;
    assert_eq!(first["state"], "paid", "{first}");
    let kept: String = sqlx::query_scalar("SELECT database FROM platform.team WHERE address = 'tidewater'").fetch_one(&t.s.main.pool).await.unwrap();
    let kept = t.s.main.pool.connect_options().as_ref().clone().database(&kept);
    let done = put_back(&t.s, "tidewater", &copy).await;
    assert_eq!((done.state.as_str(), &done.problem), ("done", &None));
    back_in(&t.s, &mut t.a.v, "tidewater", "ada@example.com").await;
    may_have_providers(&t.s, "tidewater").await;
    let app = t.s.app("tidewater").await;
    let off: String = sqlx::query_scalar("SELECT state FROM billing.provider_account").fetch_one(&app.pool).await.unwrap();
    assert_eq!(off, "off", "a person switches it on again");
    switch(&mut t.a.v, &t.same, &t.fake.host, t.a.account, true).await;

    // By hand and by itself, before anybody has looked.
    in_vain(&mut t.a.v, t.same.payers[0]).await;
    app.run(Job::Tidy, None).await.unwrap();
    assert_eq!(t.fake.taken().len(), 1);
    let stop = stopped(&mut t.a.v).await;
    let since: Vec<&Value> = stop["asked"].as_array().unwrap().iter().filter(|a| a["was_open"] == false).map(|a| &a["id"]).collect();
    assert_eq!((&stop["why"], since), (&json!("restored"), vec![&first["id"]]), "what was asked for since is on the list: {stop}");

    // The database that was replaced is still there, and is not the team's any more.
    let old = App { pool: PgPool::connect_with(kept).await.unwrap(), ..app.clone() };
    let desk = with_person(&old, EVERYTHING).await;
    let before = asked(&t.fake);
    for (method, path, body) in t.same.asks() {
        let desk = Client { app: old.clone(), headers: desk.headers.clone() }.with("idempotency-key", &path);
        let r = desk.send(method, &path, Some(body)).await;
        assert!(![400, 401, 403, 422, 500].contains(&r.status.as_u16()), "{path}: {} {}", r.status, r.body);
    }
    billing::daily(&old).await;
    assert_eq!(asked(&t.fake), before, "nothing is asked for another database");
    old.pool.close().await;

    // Saltmarsh worked on all the while.
    assert_eq!(press(&mut t.b.v, t.same.payers[0], 700).await["state"], "paid");
    go_on(&mut t.a.v, &stop).await;
    billing::daily(&app).await;
    assert_eq!((t.fake.taken().len(), state_of(&app.pool, id_of(&first)).await), (2, "unknown".into()), "nothing is sent again");
    let psp = t.fake.taken()[0].psp.clone();
    let came = item_of((t.a.account, t.a.secret), "AUTHORISATION", &psp, "", &id_of(&first).to_string(), 500, true, json!({}));
    assert_eq!(tell(&mut t.a.v, t.same.provider, came).await, 200);
    let of_first: Vec<i64> = t.fake.taken().iter().filter(|x| x.reference == id_of(&first).to_string()).map(|x| x.amount).collect();
    assert_eq!(of_first, [500], "taken once");
    assert_eq!(state_of(&app.pool, id_of(&first)).await, "paid");
    assert_eq!(ledger(&app.pool, "clearing").await, t.holds(t.a.account));
    t.s.end().await;
}

/// A notice that waits for its turn when a team is put back is still true. Other work was about the database that is gone.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_that_waits_is_kept_when_a_team_is_put_back(pool: PgPool) {
    let mut t = Two::on(pool).await;
    t.s.teams.copy_all(None).await.unwrap();
    let copy = copies_of(&t.s, "tidewater").await.0[0].id.to_string();
    let (app, files) = (t.s.app("tidewater").await, t.s.main.files.clone());
    let id = team(&app);
    // As on a server whose questions go to a function that holds the keys.
    let away = App { work: Work::Queue, ..app.clone() };
    let paid = item_of((t.a.account, t.a.secret), "AUTHORISATION", "PSPNEW", "", &t.same.sent.to_string(), 900, true, json!({}));
    let body = json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": paid }] });
    let r = with_person(&away, EVERYTHING).await.send("POST", &format!("/v1/payments/notices/{}", t.same.provider), Some(body)).await;
    assert_eq!(r.status.as_u16(), 200, "{}", r.body);
    let keys: Keys = serde_json::from_value(json!({ "api_key": t.a.key, "notice_secret": t.a.secret })).unwrap();
    for key in files.list(&format!("payments/asks/{id}")).await.unwrap() {
        payments::tell(&files, Some(&keys), &key).await.unwrap();
    }
    let place = format!("jobs/{id}");
    let there = files.list(&place).await.unwrap();
    let [told] = there.as_slice() else { panic!("{there:?}") };
    let other = format!("{place}/{}.json", Uuid::now_v7());
    files.put(&other, serde_json::to_vec(&Job::Tidy).unwrap()).await.unwrap();
    for key in [told, &other] {
        let waits = "INSERT INTO platform.team_job (key, team_id, state) VALUES ($1, $2, 'waiting')";
        sqlx::query(waits).bind(key).bind(id).execute(&t.s.main.pool).await.unwrap();
    }

    let done = put_back(&t.s, "tidewater", &copy).await;
    assert_eq!((done.state.as_str(), &done.problem), ("done", &None));
    assert_eq!(files.list(&place).await.unwrap(), std::slice::from_ref(told));
    let waiting: Vec<String> = sqlx::query_scalar("SELECT key FROM platform.team_job WHERE team_id = $1").bind(id).fetch_all(&t.s.main.pool).await.unwrap();
    assert_eq!(waiting, std::slice::from_ref(told));
    back_in(&t.s, &mut t.a.v, "tidewater", "ada@example.com").await;
    may_have_providers(&t.s, "tidewater").await;
    switch(&mut t.a.v, &t.same, &t.fake.host, t.a.account, true).await;
    t.s.teams.work(told, None).await.unwrap();
    assert_eq!(state_of(&t.s.app("tidewater").await.pool, t.same.sent).await, "paid");
    t.s.end().await;
}

/// Closing ends open pages, and what the provider tells in the meantime is written down. The team sees both in its log.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_closed_team_has_no_page_open_and_misses_no_notice(pool: PgPool) {
    let mut t = Two::on(pool).await;
    let pool_a = t.s.app("tidewater").await.pool;
    for v in [&mut t.a.v, &mut t.b.v] {
        open_page(v, t.same.payers[5], 5_000).await;
    }
    let pages = |fake: &adyen_help::Fake| fake.books.lock().unwrap().pages.iter().map(|p| p.status.clone()).collect::<Vec<_>>();
    assert_eq!(pages(&t.fake), ["active", "active"]);
    t.s.teams.operate(Ask::Close { team: "tidewater".into(), by: "Robin".into() }).await.unwrap();
    assert_eq!(pages(&t.fake), ["expired", "active"], "only the page of the closed team");
    assert_eq!(t.a.v.get("/v1/payments").await.status, 410);

    // A charge that was on its way when it was closed.
    let paid = item_of((t.a.account, t.a.secret), "AUTHORISATION", "PSPNEW", "", &t.same.sent.to_string(), 900, true, json!({}));
    assert_eq!(tell(&mut t.a.v, t.same.provider, paid).await, 200);
    assert_eq!(state_of(&pool_a, t.same.sent).await, "paid");

    t.s.teams.operate(Ask::Open { team: "tidewater".into(), by: "Robin".into() }).await.unwrap();
    back_in(&t.s, &mut t.a.v, "tidewater", "ada@example.com").await;
    in_vain(&mut t.a.v, t.same.payers[0]).await;
    let stop = stopped(&mut t.a.v).await;
    assert_eq!(stop["why"], "closed", "{stop}");
    go_on(&mut t.a.v, &stop).await;
    assert_eq!(press(&mut t.a.v, t.same.payers[4], 600).await["state"], "paid");
    let log = t.a.v.get("/v1/audit-log").await.body.to_string();
    assert!(log.contains("team.closed") && log.contains("team.opened") && log.contains("Robin"), "{log}");
    assert_eq!(press(&mut t.b.v, t.same.payers[0], 700).await["state"], "paid");

    // Once it is deleted its keys are gone, and nobody else gets its account.
    let id = t.s.found("tidewater").await.id;
    assert!(t.keys.join(id.to_string()).exists());
    let r = t.a.v.post("/v1/team/close", json!({ "name": "Club tidewater" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let over = "UPDATE platform.team SET ends_at = now() - interval '1 second', try_after = now() WHERE state = 'closed'";
    sqlx::query(over).execute(&t.s.main.pool).await.unwrap();
    for _ in 0..3 {
        t.s.teams.keep().await.unwrap();
    }
    assert!(!t.keys.join(id.to_string()).exists());
    put_keys(&t.keys, t.s.found("saltmarsh").await.id, t.same.provider, t.a.key, t.b.secret);
    switch(&mut t.b.v, &t.same, &t.fake.host, t.a.account, false).await;
    let tried = try_it(&mut t.b.v, t.same.provider).await;
    assert!(tried["answer"] != "works" && tried["note"].as_str().unwrap().contains("another organization"), "{tried}");
    t.s.end().await;
}

struct Stripes {
    s: Server,
    fake: stripe_help::Fake,
    same: Same,
    keys: PathBuf,
    a: Visitor,
    b: Visitor,
}

/// Two teams that take payments with Stripe.
async fn with_stripe(pool: PgPool) -> Stripes {
    let keys = tempfile::tempdir().unwrap().keep();
    let s = Server::that_tries_payments(pool, keys.clone()).await;
    let (fake, same) = (stripe_help::Fake::start().await, Same::new());
    let mut both = vec![];
    let teams = [("tidewater", "ada@example.com", "acct_Tide", "sk_test_tide"), ("saltmarsh", "ben@example.com", "acct_Salt", "sk_test_salt")];
    for ((address, owner, account, key), secret) in teams.into_iter().zip(SECRETS) {
        let mut v = s.team(address, owner).await;
        v.at(address);
        may_have_providers(&s, address).await;
        same.put_in(&s.app(address).await.pool, "stripe", "off", &json!({ "test_host": fake.host })).await;
        put_keys(&keys, s.found(address).await.id, same.provider, key, secret);
        fake.books.lock().unwrap().keys.insert(key.into(), account.into());
        assert_eq!(try_it(&mut v, same.provider).await["answer"], "works");
        let part = json!({ "provider": { "id": same.provider, "provider": "stripe", "key_name": "", "settings": { "test_host": fake.host }, "on": true } });
        let r = v.post(&format!("/v1/clubs/{}/billing", same.club), part).await;
        assert_eq!(r.status, 200, "{}", r.body);
        both.push(v);
    }
    let (b, a) = (both.pop().unwrap(), both.pop().unwrap());
    Stripes { s, fake, same, keys, a, b }
}

/// Stripe's notices name no account, so one counts as Stripe itself tells it to the keys of the team.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn stripe_is_asked_whose_keys_these_are_and_what_a_notice_says(pool: PgPool) {
    let Stripes { s, fake, same, keys, mut a, mut b } = with_stripe(pool).await;
    let app = s.app("saltmarsh").await;
    assert_eq!(press(&mut a, same.payers[0], 500).await["state"], "paid");
    assert_eq!(press(&mut b, same.payers[0], 700).await["state"], "paid");
    let mut taken: Vec<(String, i64)> = fake.taken().into_iter().map(|t| (t.0, t.2)).collect();
    taken.sort();
    assert_eq!(taken, [("acct_Salt".to_string(), 700), ("acct_Tide".to_string(), 500)]);

    let told = |id: &str, amount: i64| {
        let object =
            json!({ "id": "pi_new", "status": "succeeded", "amount_received": amount, "currency": "usd", "metadata": { "harbor_payment": same.sent } });
        json!({ "id": id, "type": "payment_intent.succeeded", "data": { "object": object } })
    };
    fake.books.lock().unwrap().events.insert(("acct_Tide".into(), "evt_1".into()), told("evt_1", 900));
    let send = async |v: &mut Visitor, body: Value, secret: &str| {
        let body = body.to_string();
        v.extra = vec![("stripe-signature".into(), stripe_help::sign(&body, secret))];
        let r = v.send_bytes("POST", &format!("/v1/payments/notices/{}", same.provider), body.into_bytes()).await;
        v.extra.clear();
        r.status.as_u16()
    };
    let before = all_of(&app.pool).await;
    assert_eq!(send(&mut b, told("evt_1", 900), SECRETS[0]).await, 400, "signed for the other team");
    assert_eq!(send(&mut b, told("evt_1", 900), SECRETS[1]).await, 400, "Stripe does not know it at this account");
    assert_eq!(all_of(&app.pool).await, before);
    // What counts is what Stripe says when it is asked, and not what came in.
    fake.books.lock().unwrap().events.insert(("acct_Salt".into(), "evt_2".into()), told("evt_2", 900));
    assert_eq!(send(&mut b, told("evt_2", 1), SECRETS[1]).await, 200);
    let took: Option<i64> = sqlx::query_scalar("SELECT taken_minor FROM billing.payment WHERE id = $1").bind(same.sent).fetch_one(&app.pool).await.unwrap();
    assert_eq!(took, Some(900));
    assert_eq!(state_of(&s.app("tidewater").await.pool, same.sent).await, "sent");

    // The keys were changed for ones of another account, so nothing is charged with them.
    put_keys(&keys, s.found("saltmarsh").await.id, same.provider, "sk_test_tide", SECRETS[1]);
    in_vain(&mut b, same.payers[1]).await;
    assert_eq!(fake.taken().len(), 2);
    assert_ne!(try_it(&mut b, same.provider).await["answer"], "works");
    s.end().await;
}

/// Two payments have no answer when a copy is made. One is taken after it, and the other never reaches Stripe, which can
/// be asked for both without sending anything.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_open_in_a_copy_is_found_at_stripe_and_never_sent_again(pool: PgPool) {
    let Stripes { s, fake, same, mut a, .. } = with_stripe(pool).await;
    let never = Uuid::now_v7();
    let add = "INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor, created_at)
               SELECT $1, p.club_id, m.account_id, m.id, p.provider_account_id, p.how, 700, p.currency, 'sent', p.cause, p.provider, p.actor, p.created_at
               FROM billing.payment p JOIN billing.payment_method m ON m.account_id = $3 WHERE p.id = $2";
    sqlx::query(add).bind(never).bind(same.sent).bind(same.payers[3]).execute(&s.app("tidewater").await.pool).await.unwrap();
    s.teams.copy_all(None).await.unwrap();
    let copy = copies_of(&s, "tidewater").await.0[0].id.to_string();
    let r = a.post(&format!("/v1/payments/{}/ask", same.sent), json!({})).await;
    assert_eq!((r.status.as_u16(), &r.body["state"]), (200, &json!("paid")), "{}", r.body);
    let book = |fake: &stripe_help::Fake| (fake.taken(), fake.books.lock().unwrap().asks);
    let before = book(&fake);
    assert_eq!(before, (vec![("acct_Tide".to_string(), same.sent.to_string(), 900)], 1));

    assert_eq!(put_back(&s, "tidewater", &copy).await.state, "done");
    back_in(&s, &mut a, "tidewater", "ada@example.com").await;
    may_have_providers(&s, "tidewater").await;
    let part = json!({ "provider": { "id": same.provider, "provider": "stripe", "key_name": "", "settings": { "test_host": fake.host }, "on": true } });
    assert_eq!(a.post(&format!("/v1/clubs/{}/billing", same.club), part).await.status, 200);
    let stop = stopped(&mut a).await;
    let mut named: Vec<&str> = stop["asked"].as_array().unwrap().iter().filter(|a| a["was_open"] == true).map(|a| a["id"].as_str().unwrap()).collect();
    named.sort_unstable();
    let (mut both, never_id) = ([same.sent.to_string(), never.to_string()], never);
    both.sort_unstable();
    assert_eq!(named, both, "{stop}");
    let app = s.app("tidewater").await;
    billing::daily(&app).await;
    go_on(&mut a, &stop).await;
    for _ in 0..2 {
        billing::daily(&app).await;
    }
    // For a day after it was asked for the first question could still arrive, so "not there" says nothing yet.
    assert_eq!((state_of(&app.pool, same.sent).await, state_of(&app.pool, never_id).await), ("paid".into(), "unknown".into()));
    sqlx::query("UPDATE billing.payment SET created_at = now() - interval '25 hours' WHERE id = $1").bind(never_id).execute(&app.pool).await.unwrap();
    // Harbor writes down where it asks before it asks for the first time. This payment was only made up above, so that is
    // made up here too.
    let place = format!("payments/begun/{}/{never_id}.stripe.json", s.found("tidewater").await.id);
    let mut at: Value = serde_json::from_slice(&s.main.files.get(&place).await.unwrap().unwrap()).unwrap();
    assert_eq!(at["from_the_start"], false);
    at["from_the_start"] = json!(true);
    s.main.files.put(&place, at.to_string().into_bytes()).await.unwrap();
    billing::daily(&app).await;
    let held = "SELECT count(*) FROM billing.payment_failure WHERE code = 'let_go' AND next = 'person' AND lifted_at IS NULL";
    assert_eq!(number(&app.pool, held).await, 1, "the debt is not charged by itself after that");
    assert_eq!((state_of(&app.pool, same.sent).await, state_of(&app.pool, never_id).await), ("paid".into(), "missed".into()));
    assert_eq!(book(&fake), before, "Stripe was only asked what it has");
    assert_eq!(ledger(&app.pool, "clearing").await, 900);
    s.end().await;
}

/// The report of a payout of everything an account took and gave back, less 1.00 for each line, and what it comes to.
fn report(fake: &adyen_help::Fake, account: &str, lost: &Lost) -> (String, i64) {
    let b = fake.books.lock().unwrap();
    let day = month().0;
    let mut csv = String::from(
        "Company Account,Merchant Account,Psp Reference,Merchant Reference,Payment Method,Creation Date,TimeZone,Type,Modification Reference,Gross Currency,Gross Debit (GC),Gross Credit (GC),Exchange Rate,Net Currency,Net Debit (NC),Net Credit (NC),Batch Number\n",
    );
    let money = |n: i64| format!("{}.{:02}", n / 100, n % 100);
    let mut net = 0;
    let mut line = |psp: &str, kind: &str, other: &str, amount: i64| {
        let (gross, left) = if amount > 0 {
            (format!(",{}", money(amount)), format!(",{}", money(amount - 100)))
        } else {
            (format!("{},", money(-amount)), format!("{},", money(100 - amount)))
        };
        csv += &format!("Club,{account},{psp},,visa,{day} 04:00:00,EST,{kind},{other},USD,{gross},1,USD,{left},7\n");
        net += amount - 100;
    };
    for x in b.taken.iter().filter(|x| x.account == account) {
        line(&x.psp, "Settled", "", x.amount);
    }
    for x in b.desk.iter().filter(|x| x.0 == account) {
        line(&x.1, "Settled", "", x.2);
    }
    for (r, name) in b.refunds.iter().zip(&b.back) {
        if b.taken.iter().any(|t| t.psp == r.0 && t.account == account) {
            line(&r.0, "Refunded", name, -r.1);
        }
    }
    for (psp, name, amount) in lost {
        line(psp, "Chargeback", name, -amount);
    }
    csv += &format!("Club,{account},,,,{day} 05:00:00,EST,MerchantPayout,,USD,,,1,USD,{},,7\n", money(net));
    (csv, net)
}

/// Holds both books of both teams against each other, to the cent, before the payout and after it.
async fn pay_out(t: &mut Two, lost: &[Lost; 2]) {
    for (n, lost) in lost.iter().enumerate() {
        let (one, other) = if n == 0 { (&t.a, &t.b) } else { (&t.b, &t.a) };
        let (address, account) = (one.address, one.account);
        let (app, other) = (t.s.app(address).await, t.s.app(other.address).await);
        let held = t.holds(account) - lost.iter().map(|d| d.2).sum::<i64>();
        assert_eq!(ledger(&app.pool, "clearing").await, held, "{address}: what Harbor says the provider holds, and what it holds");
        let (csv, net) = report(&t.fake, account, lost);
        t.fake.books.lock().unwrap().reports.insert(account.into(), csv);
        let name = "settlement_detail_report_batch_7.csv";
        let url = format!("{}/reports/download/MerchantAccount/{account}/{name}", t.fake.host);
        let ready = item_of((account, one.secret), "REPORT_AVAILABLE", name, "", "", 0, true, json!({ "reason": url }));
        let before = all_of(&other.pool).await;
        let one = if n == 0 { &mut t.a } else { &mut t.b };
        for _ in 0..2 {
            assert_eq!(tell(&mut one.v, t.same.provider, ready.clone()).await, 200);
        }
        assert_eq!((ledger(&app.pool, "bank").await, ledger(&app.pool, "clearing").await), (net, 0), "{address}: the payout and what is left");
        assert_eq!(ledger(&app.pool, "fees").await, held - net, "{address}: what the provider kept");
        assert_eq!(number(&app.pool, "SELECT count(*) FROM billing.payout_line WHERE problem IS NOT NULL").await, 0);
        let uneven = "SELECT count(*) FROM (SELECT 1 FROM billing.ledger_line GROUP BY txn_id, currency HAVING sum(amount_minor) <> 0) x";
        assert_eq!(number(&app.pool, uneven).await, 0);
        assert_eq!(all_of(&other.pool).await, before, "the other team has none of it");
        // Every payment in the books was taken at the team's own account, and the other way round.
        let ours = "SELECT provider_ref FROM billing.payment WHERE state = 'paid' AND provider_ref LIKE 'PSP0%' ORDER BY 1";
        let ours: Vec<String> = sqlx::query_scalar(ours).fetch_all(&app.pool).await.unwrap();
        let mut theirs: Vec<String> = t.fake.taken().into_iter().filter(|x| x.account == account).map(|x| x.psp).collect();
        theirs.sort();
        assert_eq!(ours, theirs, "{address}");
    }
}

/// The first story: somebody joins, the month is billed, a bank debit is taken and comes back, a card reader takes
/// some, a card is stored, and the provider pays out.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_teams_from_joining_to_the_payout(pool: PgPool) {
    let mut t = Two::on(pool).await;
    let (club, provider, payers) = (t.same.club, t.same.provider, t.same.payers);
    let mut lost: [Lost; 2] = [vec![], vec![]];
    for n in 0..2 {
        let one = if n == 0 { &mut t.a } else { &mut t.b };
        let app = t.s.app(one.address).await;
        let of = (one.account, one.secret);
        // One member who is there already, whose price is the price of the plan.
        let (membership, old, first, price) = (Uuid::now_v7(), payers[6], month().0, [12_900, 9_000][n]);
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "INSERT INTO catalog.plan (id, name, billing_cadence, people_covered) VALUES ('{PLAN}', 'Solo', 'monthly', 1);
             INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) VALUES ('{membership}', '{old}', '{PLAN}', '{club}', 'active', '{first}');
             INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on) VALUES (gen_random_uuid(), '{membership}', {price}, 'USD', 'imported', '{first}');
             INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on) VALUES (gen_random_uuid(), '{membership}', '{old}', 'holder', '{first}');"
        )))
        .execute(&app.pool)
        .await
        .unwrap();
        let today = billing::settings::today("America/New_York");
        let join =
            json!({ "plan_id": PLAN, "club_id": club, "holder_id": payers[0], "covers": [], "payer_id": payers[0], "starts_on": today, "reason": "Walked in" });
        let r = one.v.post("/v1/memberships", join).await;
        assert_eq!(r.status, 201, "{}", r.body);

        let r = one.v.post("/v1/billing/runs", json!({ "club_id": club, "month": first })).await;
        assert!(r.status.is_success(), "{}", r.body);
        let run = id_of(&r.body);
        runs::preview(&app, run).await.unwrap();
        let start = "UPDATE billing.run SET state = 'running', started_by = '{}', started_at = now(), version = version + 1 WHERE id = $1";
        sqlx::query(start).bind(run).execute(&app.pool).await.unwrap();
        assert!(runs::bill(&app, run, None).await.unwrap());
        let billed: Vec<(Uuid, String)> = sqlx::query_as("SELECT account_id, state FROM billing.run_item").fetch_all(&app.pool).await.unwrap();
        for payer in [payers[0], old] {
            assert!(billed.contains(&(payer, "paid".into())), "{billed:?}");
        }

        // A bank debit, which is on its way for days, and which the bank takes back afterwards.
        sqlx::query("UPDATE billing.payment_method SET kind = 'bank', token_ref = 'debit4' WHERE account_id = $1")
            .bind(payers[4])
            .execute(&app.pool)
            .await
            .unwrap();
        t.fake.holds(one.account, "SHOP4", "debit4", "2002");
        let debit = press(&mut one.v, payers[4], 3_300 + n as i64).await;
        assert_eq!(debit["state"], "pending", "{debit}");
        let took = t.fake.taken().into_iter().find(|x| x.reference == id_of(&debit).to_string()).unwrap();
        assert_eq!(took.account, one.account);
        let ach = json!({ "paymentMethod": "ach" });
        let came = item_of(of, "AUTHORISATION", &took.psp, "", &took.reference, took.amount, true, ach.clone());
        assert_eq!(tell(&mut one.v, provider, came).await, 200);
        assert_eq!(state_of(&app.pool, id_of(&debit)).await, "paid");
        let name = format!("DIS{n}");
        assert_eq!(tell(&mut one.v, provider, item_of(of, "CHARGEBACK", &name, &took.psp, &took.reference, took.amount, true, ach)).await, 200);
        lost[n].push((took.psp, name, took.amount));

        // Each has a reader of its own.
        let reader = json!({ "provider_account_id": provider, "device": format!("V400m-32468817{n}"), "name": "Bar" });
        let r = one.v.post(&format!("/v1/clubs/{club}/terminals"), reader).await;
        assert_eq!(r.status, 201, "{}", r.body);
        let path = format!("/v1/terminals/{}/payments", id_of(&r.body));
        let r = one.v.post(&path, json!({ "account_id": payers[5], "amount_minor": 600 + n, "more_than_owed": true })).await;
        assert_eq!((r.status.as_u16(), r.body["state"].as_str()), (201, Some("paid")), "{}", r.body);

        // Somebody without a card stores one, under a name that begins with the team.
        sqlx::query("UPDATE billing.payment_method SET ended_at = now(), is_default = false, payer_ref = NULL WHERE account_id = $1")
            .bind(payers[3])
            .execute(&app.pool)
            .await
            .unwrap();
        let r = one.v.post(&format!("/v1/billing/accounts/{}/methods", payers[3]), json!({ "kind": "card" })).await;
        assert!(r.status.is_success(), "{}", r.body);
        let session = t.fake.books.lock().unwrap().sessions[n].clone();
        let shopper = session["shopperReference"].as_str().unwrap().to_string();
        assert_eq!(session["merchantAccount"], one.account);
        assert!(shopper.starts_with(&team(&app).to_string()), "{shopper}");
        t.fake.holds(one.account, &shopper, "NEWCARD", "3003");
        let details = json!({ "additionalData": { "tokenization.storedPaymentMethodId": "NEWCARD", "tokenization.shopperReference": shopper, "cardSummary": "3003", "expiryDate": "12/2039" } });
        let stored = item_of(of, "AUTHORISATION", "SETUP1", "", session["reference"].as_str().unwrap(), 0, true, details);
        assert_eq!(tell(&mut one.v, provider, stored).await, 200);
        assert_eq!(number(&app.pool, "SELECT count(*) FROM billing.payment_method WHERE token_ref = 'NEWCARD'").await, 1);
    }
    pay_out(&mut t, &lost).await;
    t.s.end().await;
}

/// The payment that was given back as the `n`th one, and the provider's number for giving it back.
fn given_back(fake: &adyen_help::Fake, n: usize) -> (String, String) {
    let b = fake.books.lock().unwrap();
    (b.refunds[n].0.clone(), b.back[n].clone())
}

/// The second story: a bill is paid on a page, one payment is given back and one is disputed, a team is put back to
/// the time before all that, and in the end both books are still right.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_teams_from_a_page_to_a_restore(pool: PgPool) {
    let mut t = Two::on(pool).await;
    let (provider, payers) = (t.same.provider, t.same.payers);
    let mut early = vec![];
    for (n, one) in [&mut t.a, &mut t.b].into_iter().enumerate() {
        let paid = press(&mut one.v, payers[1], 4_000 + n as i64).await;
        assert_eq!(paid["state"], "paid", "{paid}");
        early.push(id_of(&paid));
    }
    t.s.teams.copy_all(None).await.unwrap();
    let copy = copies_of(&t.s, "tidewater").await.0[0].id.to_string();

    let mut lost: [Lost; 2] = [vec![], vec![]];
    let (mut pages, mut second, mut refunds) = (vec![], vec![], vec![]);
    let gone = json!({ "additionalData": { "disputeStatus": "Lost" } });
    for n in 0..2 {
        let one = if n == 0 { &mut t.a } else { &mut t.b };
        let app = t.s.app(one.address).await;
        let of = (one.account, one.secret);
        let amount = 5_000 + n as i64;
        open_page(&mut one.v, payers[5], amount).await;
        let page = t.fake.books.lock().unwrap().pages[n].asked.clone();
        assert_eq!((&page["merchantAccount"], &page["amount"]["value"]), (&json!(one.account), &json!(amount)));
        let (reference, psp) = (page["reference"].as_str().unwrap().to_string(), format!("PSP00PAGE{n}"));
        t.fake.pays(one.account, &reference, amount, &psp);
        t.fake.books.lock().unwrap().pages[n].status = "completed".into();
        assert_eq!(tell(&mut one.v, provider, item_of(of, "AUTHORISATION", &psp, "", &reference, amount, true, json!({}))).await, 200);
        assert_eq!(state_of(&app.pool, reference.parse().unwrap()).await, "paid");
        pages.push(reference);

        // The first payment is given back, and a second one is disputed.
        let r = one.v.post(&format!("/v1/payments/{}/refunds", early[n]), json!({ "reason": "They asked" })).await;
        assert!(r.status.is_success(), "{}", r.body);
        let back: Uuid = sqlx::query_scalar("SELECT id FROM billing.refund").fetch_one(&app.pool).await.unwrap();
        let (psp, name) = given_back(&t.fake, n);
        assert_eq!(tell(&mut one.v, provider, item_of(of, "REFUND", &name, &psp, &back.to_string(), 4_000 + n as i64, true, json!({}))).await, 200);
        refunds.push(back.to_string());
        second.push(id_of(&press(&mut one.v, payers[0], 2_500 + n as i64).await).to_string());
        let took = t.fake.taken().into_iter().find(|x| x.reference == second[n]).unwrap();
        let name = format!("DIS{n}");
        assert_eq!(tell(&mut one.v, provider, item_of(of, "CHARGEBACK", &name, &took.psp, &took.reference, took.amount, true, gone.clone())).await, 200);
        lost[n].push((took.psp, name, took.amount));
    }

    // A payment that had no answer when the copy was made is taken after it, so only the provider knows that later.
    billing::daily(&t.s.app("tidewater").await).await;
    assert_eq!(t.fake.taken().iter().filter(|x| x.reference == t.same.sent.to_string()).count(), 1);

    // Tidewater is put back to the time before that. Nothing more is taken from anybody by it.
    let books = |fake: &adyen_help::Fake| (fake.taken().len(), fake.books.lock().unwrap().refunds.len());
    let (then, other) = (books(&t.fake), all_of(&t.s.app("saltmarsh").await.pool).await);
    let done = put_back(&t.s, "tidewater", &copy).await;
    assert_eq!((done.state.as_str(), &done.problem), ("done", &None));
    back_in(&t.s, &mut t.a.v, "tidewater", "ada@example.com").await;
    may_have_providers(&t.s, "tidewater").await;
    switch(&mut t.a.v, &t.same, &t.fake.host, t.a.account, true).await;
    let app = t.s.app("tidewater").await;
    billing::daily(&app).await;
    let stop = stopped(&mut t.a.v).await;
    let listed: Vec<&str> = stop["asked"].as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap()).collect();
    let sent = t.same.sent.to_string();
    let open: Vec<&str> = stop["asked"].as_array().unwrap().iter().filter(|a| a["was_open"] == true).map(|a| a["id"].as_str().unwrap()).collect();
    assert_eq!(open, [sent.as_str()], "what the copy had without an answer is named");
    assert!(listed.len() == 4 && listed.contains(&second[0].as_str()) && listed.contains(&pages[0].as_str()), "and what was given back: {stop}");
    assert!(stop["asked"].as_array().unwrap().iter().all(|a| a["payer"].is_string() && a["stands"] == "unknown"), "each by name: {stop}");
    // The provider tells again what it told in the meantime, as it does when somebody asks it to.
    let of = (t.a.account, t.a.secret);
    assert_eq!(tell(&mut t.a.v, provider, item_of(of, "AUTHORISATION", "PSP00PAGE0", "", &pages[0], 5_000, true, json!({}))).await, 200);
    go_on(&mut t.a.v, &stop).await;
    billing::daily(&app).await;
    assert_eq!(books(&t.fake), then, "nothing is taken or given back a second time");
    // None of it is sent again. Adyen tells what became of each.
    for reference in [&sent, &second[0]] {
        assert_eq!(state_of(&app.pool, reference.parse().unwrap()).await, "unknown");
        let took = t.fake.taken().into_iter().find(|x| x.reference == *reference).unwrap();
        assert_eq!(tell(&mut t.a.v, provider, item_of(of, "AUTHORISATION", &took.psp, "", reference, took.amount, true, json!({}))).await, 200);
        assert_eq!(state_of(&app.pool, reference.parse().unwrap()).await, "paid");
    }
    let (psp, name) = given_back(&t.fake, 0);
    assert_eq!(tell(&mut t.a.v, provider, item_of(of, "REFUND", &name, &psp, &refunds[0], 4_000, true, json!({}))).await, 200);
    let (psp, name, amount) = &lost[0][0];
    assert_eq!(tell(&mut t.a.v, provider, item_of(of, "CHARGEBACK", name, psp, &second[0], *amount, true, gone)).await, 200);
    assert_eq!(all_of(&t.s.app("saltmarsh").await.pool).await, other, "the other team was not touched");
    pay_out(&mut t, &lost).await;
    t.s.end().await;
}
