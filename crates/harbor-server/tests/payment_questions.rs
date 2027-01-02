//! A question about money can be delivered twice, late, or both at once, and is still asked for once: docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Once};

use adyen_help::{ACCOUNT, Fake, OTHER_ACCOUNT, OTHER_KEY, item};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use billing_help::{EVERYTHING, World, club, world};
use chrono::{TimeDelta, Utc};
#[cfg(feature = "aws")]
use common::s3;
use common::{app, with_person};
use harbor::app::{App, Job, Work};
use harbor::asking::Asking;
use harbor::billing::matching;
use harbor::billing::payments::{self, Heard, heard, heard_file, tell};
use harbor::billing::provider::{About, Answer, Ask, AtDesk, Charge, Gate, Keys, Notice, Outcome, Payout, PayoutLine, Refund, RefundOutcome, What, answer};
use harbor::files::Files;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Notify;
use uuid::Uuid;

const OWED: i64 = 5_000;

/// A club on AWS, where questions wait in the bucket for the function that calls Adyen.
struct Bucket {
    w: World,
    fake: Fake,
}

async fn bucket(pool: PgPool) -> Bucket {
    let w = world(app(pool), &["good"]).await;
    let fake = Fake::start().await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment_method SET provider = 'adyen', token_ref = 'TOK1', payer_ref = 'SHOP1'").execute(&w.pool).await.unwrap();
    fake.holds(ACCOUNT, "SHOP1", "TOK1", "1001");
    fake.switch_on(&w.pool, w.club, ACCOUNT, &["card", "bank"]).await;
    let app = App { work: Work::Queue, ..w.app.clone() };
    let desk = with_person(&app, EVERYTHING).await;
    let w = World { app, desk, ..w };
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": OWED }] })).await;
    Bucket { w, fake }
}

impl Bucket {
    fn files(&self) -> &Files {
        &self.w.app.files
    }

    /// Asks for money, and gives back the payment and the question that waits.
    async fn charge(&self) -> (Uuid, String) {
        let made = self.w.done("POST", "/v1/payments", json!({ "account_id": self.w.accounts[0], "amount_minor": OWED, "how": "stored" })).await;
        assert_eq!(made["state"], "sent");
        (made["id"].as_str().unwrap().parse().unwrap(), self.waiting().await)
    }

    async fn refund(&self, payment: Uuid) -> StatusCode {
        self.w.ask("POST", &format!("/v1/payments/{payment}/refunds"), json!({ "amount_minor": OWED, "reason": "Moved away" })).await.status
    }

    /// One payment that is paid, and the question for giving it back.
    async fn refunded(&self) -> (Uuid, Uuid, String) {
        let (payment, key) = self.charge().await;
        self.tell(&key).await;
        self.record().await;
        assert_eq!(self.state(payment).await, "paid");
        assert_eq!(self.refund(payment).await, StatusCode::CREATED);
        let refund = sqlx::query_scalar("SELECT id FROM billing.refund").fetch_one(&self.w.pool).await.unwrap();
        (payment, refund, self.waiting().await)
    }

    /// The one question that waits.
    async fn waiting(&self) -> String {
        let mut all = self.files().list("payments/asks").await.unwrap();
        assert_eq!(all.len(), 1);
        all.remove(0)
    }

    async fn tell(&self, key: &str) {
        tell(self.files(), &HashMap::new(), key).await.unwrap();
    }

    /// The function stops after Adyen has done what it was asked, and before its answer is stored. The question comes back.
    async fn stops_before_it_says(&self, key: &str) {
        let Files::Folder(root) = self.files() else { unreachable!() };
        let _ = std::fs::remove_dir(root.join("payments/answers"));
        self.files().put("payments/answers", Vec::new()).await.unwrap();
        assert!(tell(self.files(), &HashMap::new(), key).await.is_err());
        self.files().remove("payments/answers").await.unwrap();
        assert_eq!(self.waiting().await, key);
    }

    /// Changes the question that waits.
    async fn rewrite(&self, key: &str, change: impl Fn(&mut Value)) {
        rewrite(self.files(), key, change).await;
    }

    async fn keys_are_refused(&self, key: &str) {
        self.rewrite(key, |v| v["settings"]["test_keys"]["api_key"] = json!("taken-back")).await;
    }

    /// The worker takes in every answer there is.
    async fn record(&self) {
        for key in self.files().list("payments/answers").await.unwrap() {
            let id = key.trim_start_matches("payments/answers/").trim_end_matches(".json");
            heard_file(&crate::common::program(&self.w.app).await, id.parse().unwrap(), None).await.unwrap();
        }
    }

    async fn state(&self, payment: Uuid) -> String {
        sqlx::query_scalar("SELECT state FROM billing.payment WHERE id = $1").bind(payment).fetch_one(&self.w.pool).await.unwrap()
    }

    async fn refund_state(&self) -> (String, bool) {
        sqlx::query_as("SELECT state, provider_ref IS NOT NULL FROM billing.refund").fetch_one(&self.w.pool).await.unwrap()
    }

    /// The daily work, some hours after everything was asked for.
    async fn after(&self, hours: i32) {
        for sql in [
            "UPDATE billing.payment SET created_at = created_at - make_interval(hours => $1)",
            "UPDATE billing.refund SET created_at = created_at - make_interval(hours => $1)",
        ] {
            sqlx::query(sql).bind(hours).execute(&self.w.pool).await.unwrap();
        }
        common::marks_are_old(self.files());
        harbor::billing::daily(&crate::common::program(&self.w.app).await).await;
    }

    /// What staff read about it: what happened, and what they have to do.
    async fn look(&self, payment: Uuid) -> Option<String> {
        let page = self.w.get(&format!("/v1/payments/{payment}")).await;
        let said: Vec<&str> = ["look", "to_do"].iter().filter_map(|name| page[name].as_str()).collect();
        (!said.is_empty()).then(|| said.join(" "))
    }

    /// Nothing else is taken, whoever asks.
    async fn payer_is_held(&self) {
        let pay = json!({ "account_id": self.w.accounts[0], "amount_minor": OWED, "how": "stored" });
        assert_eq!(self.w.ask("POST", "/v1/payments", pay).await.status, StatusCode::CONFLICT);
    }

    /// What Adyen sends as a notice arrives, through the same function.
    async fn notice(&self, item: Value) {
        self.arrives(item).await;
        self.record().await;
    }

    /// The same, before the server has recorded it.
    async fn arrives(&self, item: Value) {
        use tower::ServiceExt;
        let provider: Uuid = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE state = 'on'").fetch_one(&self.w.pool).await.unwrap();
        let body = json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": item }] }).to_string();
        let r = axum::http::Request::post(format!("/v1/payments/notices/{provider}")).body(axum::body::Body::from(body)).unwrap();
        assert!(harbor::app::router(crate::common::program(&self.w.app).await).oneshot(r).await.unwrap().status().is_success());
        for key in self.files().list("payments/asks").await.unwrap() {
            self.tell(&key).await;
        }
    }
}

async fn rewrite(files: &Files, key: &str, change: impl Fn(&mut Value)) {
    let mut v: Value = serde_json::from_slice(&files.get(key).await.unwrap().unwrap()).unwrap();
    change(&mut v);
    files.put(key, v.to_string().into_bytes()).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_whose_answer_was_lost_is_never_called_nothing(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    assert_eq!(b.fake.taken().len(), 1);
    b.keys_are_refused(&key).await;
    b.tell(&key).await;
    b.record().await;
    assert_eq!(b.state(payment).await, "unknown");
    b.payer_is_held().await;
    assert_eq!(b.look(payment).await, None);

    b.after(21).await;
    let look = b.look(payment).await.unwrap();
    assert!(look.contains(&payment.to_string()) && look.contains("merchant reference"), "{look}");
    b.payer_is_held().await;
    assert_eq!((b.fake.taken().len(), b.w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await), (1, 1));

    let taken = b.fake.taken().remove(0);
    b.notice(item("AUTHORISATION", &taken.psp, "", &payment.to_string(), OWED, true, json!({}))).await;
    assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await), ("paid", 0));
    assert_eq!(b.fake.taken().len(), 1);
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_whose_answer_was_lost_is_never_given_twice(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, refund, key) = b.refunded().await;
    b.stops_before_it_says(&key).await;
    b.keys_are_refused(&key).await;
    b.tell(&key).await;
    b.record().await;
    assert_eq!(b.refund_state().await, ("unknown".into(), false));
    assert!(!b.refund(payment).await.is_success(), "it is on its way as far as anybody knows");

    b.after(21).await;
    let look = b.look(payment).await.unwrap();
    assert!(look.contains(&refund.to_string()), "{look}");
    b.w.done("POST", &format!("/v1/payments/{payment}/looked"), json!({})).await;
    harbor::billing::daily(&crate::common::program(&b.w.app).await).await;
    assert_eq!(b.look(payment).await, None, "a person is told once");
    assert!(!b.refund(payment).await.is_success());

    let psp = b.fake.taken().remove(0).psp;
    b.notice(item("REFUND", "REF1", &psp, &refund.to_string(), OWED, true, json!({}))).await;
    assert_eq!(b.refund_state().await.0, "done");
    assert_eq!(b.fake.books.lock().unwrap().refunds.len(), 1);
    b.w.sound().await;
}

/// A payment is refunded, and the bank takes it back before the question of the refund is answered.
async fn taken_back_meanwhile(pool: PgPool, still_waits: bool) {
    let b = bucket(pool).await;
    let (payment, refund, key) = b.refunded().await;
    let question = b.files().get(&key).await.unwrap().unwrap();
    b.files().remove(&key).await.unwrap();
    let psp = b.fake.taken().remove(0).psp;
    let lost = json!({ "additionalData": { "disputeStatus": "Lost" } });
    b.notice(item("CHARGEBACK", "DIS1", &psp, &payment.to_string(), OWED, true, lost)).await;
    let given = || b.fake.books.lock().unwrap().refunds.len();
    b.regular_work(&HashMap::new()).await;
    assert_eq!((b.refund_state().await, given(), b.w.owes(0).await), (("unknown".into(), false), 0, OWED));
    assert_eq!(b.refund(payment).await, StatusCode::CONFLICT);
    let open = b.look(payment).await.unwrap();
    assert!(open.contains("may still go out"), "{open}");
    if still_waits {
        // It is stopped, also where it waited.
        b.files().put(&key, question).await.unwrap();
        b.tell(&key).await;
        b.record().await;
        assert_eq!((b.refund_state().await, given()), (("unknown".into(), false), 0));
    } else {
        b.after(50).await;
        b.regular_work(&HashMap::new()).await;
        assert_eq!((b.refund_state().await, given()), (("unknown".into(), false), 0));
    }
    assert_eq!((b.look(payment).await, b.w.owes(0).await), (Some(open), OWED));

    b.notice(item("REFUND", "REF1", &psp, &refund.to_string(), OWED, true, json!({}))).await;
    // The refund took the bill away too, so what is owed is what the payer was given twice.
    assert_eq!((b.refund_state().await.0.as_str(), b.w.owes(0).await), ("done", OWED));
    let look = b.look(payment).await.unwrap();
    assert!(look.contains("refunded and also taken back"), "{look}");
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_is_not_begun_once_the_payment_was_taken_back(pool: PgPool) {
    taken_back_meanwhile(pool, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_that_waits_in_the_bucket_does_not_go_out_any_more(pool: PgPool) {
    taken_back_meanwhile(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_refused_for_good_is_not_asked_for_by_a_late_delivery(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let as_it_was = b.files().get(&key).await.unwrap().unwrap();
    b.keys_are_refused(&key).await;
    b.tell(&key).await;
    b.record().await;
    assert_eq!(b.state(payment).await, "missed");

    // The same file is announced once more, and by now the keys are right.
    b.files().put(&key, as_it_was).await.unwrap();
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("missed", 0));
    // Nobody is charged there again until a person says that the keys are right.
    b.w.done("POST", &format!("/v1/clubs/{}/billing/works-again", b.w.club), json!({})).await;
    let (next, key) = b.charge().await;
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(next).await.as_str(), b.fake.taken().len()), ("paid", 1));
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refusal_is_not_certain_while_a_second_delivery_asks(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let as_it_was = b.files().get(&key).await.unwrap().unwrap();
    // The second one has begun, and takes the money while the first is refused.
    b.files().put(&key.replace("asks", "begun").replace(".json", ".end"), b"null".to_vec()).await.unwrap();
    b.keys_are_refused(&key).await;
    b.tell(&key).await;
    b.record().await;
    assert_eq!(b.state(payment).await, "unknown");
    b.files().put(&key, as_it_was).await.unwrap();
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("paid", 1));
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_deliveries_at_one_moment_take_it_once(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let wait = Arc::new(<(Notify, Notify)>::default());
    b.fake.books.lock().unwrap().wait = Some(wait.clone());
    // While Adyen has the first and has not taken anything yet, the second is refused.
    let second = async {
        wait.0.notified().await;
        b.keys_are_refused(&key).await;
        b.tell(&key).await;
        b.record().await;
        assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("unknown", 0));
        b.payer_is_held().await;
        wait.1.notify_one();
    };
    tokio::join!(b.tell(&key), second);
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len(), b.w.owes(0).await), ("paid", 1, 0));
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_sent_when_the_mark_cannot_be_written(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.files().put("payments/begun", Vec::new()).await.unwrap();
    assert!(tell(b.files(), &HashMap::new(), &key).await.is_err());
    assert_eq!((b.fake.taken().len(), b.state(payment).await.as_str(), b.waiting().await), (0, "sent", key.clone()));
    b.files().remove("payments/begun").await.unwrap();
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.fake.taken().len(), b.state(payment).await.as_str()), (1, "paid"));
}

#[cfg(feature = "aws")]
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bucket_that_cannot_say_who_was_first_stops_the_question(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let question = b.files().get(&key).await.unwrap().unwrap();
    let (files, kept) = s3::start().await;
    files.put(&key, question.clone()).await.unwrap();
    let names = || {
        let mut names: Vec<String> = kept.lock().unwrap().files.keys().map(|k| k.rsplit_once('/').unwrap().0.to_string()).collect();
        names.sort();
        names
    };

    kept.lock().unwrap().conflict = true;
    // The queue brings a question back that ended in an error.
    assert!(tell(&files, &HashMap::new(), &key).await.is_err());
    assert_eq!((b.fake.taken().len(), names()), (0, vec!["payments/asks".to_string()]));

    kept.lock().unwrap().conflict = false;
    tell(&files, &HashMap::new(), &key).await.unwrap();
    // After the first answer it is written down with which keys it was looked for notices that wait, so that not every question looks.
    assert_eq!(
        (b.fake.taken().len(), names()),
        (1, ["jobs", "notices/keys", "payments/answers", &format!("payments/asking/{payment}"), "payments/begun"].map(String::from).to_vec())
    );

    // Announced once more, the mark is there, and Adyen is only asked what became of it.
    files.put(&key, question).await.unwrap();
    tell(&files, &HashMap::new(), &key).await.unwrap();
    assert_eq!(b.fake.taken().len(), 1);
    assert_eq!(names().iter().filter(|n| *n == "payments/begun").count(), 2);
}

/// A question about money in a bucket where somebody has left thousands of notices that fit no key.
#[cfg(feature = "aws")]
async fn beside_unread_notices(b: &Bucket) -> (Files, s3::Shared, String) {
    let (_, key) = b.charge().await;
    let bytes = b.files().get(&key).await.unwrap().unwrap();
    let account = serde_json::from_slice::<Ask>(&bytes).unwrap().provider_account;
    let (files, kept) = s3::start().await;
    files.put(&key, bytes).await.unwrap();
    let mut held = kept.lock().unwrap();
    held.files.extend((0..5_000).map(|n| (format!("notices/unread/{account}/tidewater/0123456789abcdef-{n:05}.json"), "{}".into())));
    drop(held);
    (files, kept, key)
}

#[cfg(feature = "aws")]
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_answer_about_money_is_stored_before_anybody_looks_at_unread_notices(pool: PgPool) {
    let b = bucket(pool).await;
    let (files, kept, key) = beside_unread_notices(&b).await;
    tell(&files, &HashMap::new(), &key).await.unwrap();
    assert_eq!(b.fake.taken().len(), 1);
    let kept = kept.lock().unwrap();
    let looked: Vec<usize> = kept.listed.iter().filter(|(folder, _)| folder.starts_with("notices/")).map(|(_, answers)| *answers).collect();
    assert!(!looked.is_empty() && looked.iter().all(|answers| *answers == 1), "{looked:?}");
}

#[cfg(feature = "aws")]
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn unread_notices_that_cannot_be_listed_hold_up_no_payment(pool: PgPool) {
    let b = bucket(pool).await;
    let (files, kept, key) = beside_unread_notices(&b).await;
    kept.lock().unwrap().hangs = vec!["notices/"];
    let ended = tokio::time::timeout(std::time::Duration::from_secs(60), tell(&files, &HashMap::new(), &key)).await;
    let (answers, waits) = {
        let kept = kept.lock().unwrap();
        (kept.files.keys().filter(|k| k.starts_with("payments/answers/") || k.starts_with("jobs/")).count(), kept.files.contains_key(&key))
    };
    assert_eq!((b.fake.taken().len(), answers, waits), (1, 2, false));
    assert!(matches!(ended, Ok(Ok(()))), "the question is over, whatever became of the notices");
}

#[cfg(feature = "aws")]
#[tokio::test]
async fn no_more_than_a_number_of_unread_notices_is_kept_for_an_account() {
    let (files, kept) = s3::start().await;
    let (account, other) = (Uuid::now_v7(), Uuid::now_v7());
    let unread = |of: Uuid| kept.lock().unwrap().files.keys().filter(|k| k.starts_with("notices/unread/") && k.contains(&of.to_string())).count();
    let made_up = async |of: Uuid| {
        let what = What::Notice { headers: HashMap::new(), body: String::new() };
        let ask = Ask { id: Uuid::now_v7(), provider_account: of, provider: "stripe".into(), key_name: "tidewater".into(), settings: json!({}), what };
        let key = format!("payments/asks/{}.json", ask.id);
        files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
        tell(&files, &HashMap::new(), &key).await.unwrap();
        assert!(!kept.lock().unwrap().files.contains_key(&key));
    };
    kept.lock().unwrap().files.extend((0..19_999).map(|n| (format!("notices/unread/{account}/tidewater/none-{n:05}.json"), "{}".into())));
    made_up(account).await;
    assert_eq!(unread(account), 20_000);
    made_up(account).await;
    assert_eq!(unread(account), 20_000, "the first ones stay, and no other is kept");
    let pages = kept.lock().unwrap().listed.len();
    made_up(account).await;
    assert_eq!((unread(account), kept.lock().unwrap().listed.len()), (20_000, pages), "nobody counts them again for each");
    made_up(other).await;
    assert_eq!(unread(other), 1, "another account has its own room");
}

#[cfg(feature = "aws")]
#[tokio::test]
async fn many_refused_notices_do_not_list_the_kept_ones_each_time() {
    let (files, kept) = s3::start().await;
    let account = Uuid::now_v7();
    kept.lock().unwrap().files.extend((0..4_500).map(|n| (format!("notices/unread/{account}/tidewater/none-{n:05}.json"), "{}".into())));
    for _ in 0..1_000 {
        let what = What::Notice { headers: HashMap::new(), body: String::new() };
        let ask = Ask { id: Uuid::now_v7(), provider_account: account, provider: "stripe".into(), key_name: "tidewater".into(), settings: json!({}), what };
        let key = format!("payments/asks/{}.json", ask.id);
        files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
        tell(&files, &HashMap::new(), &key).await.unwrap();
    }
    let kept = kept.lock().unwrap();
    assert_eq!(kept.files.keys().filter(|k| k.starts_with("notices/unread/")).count(), 5_500);
    // Five pages to count them, and five to see whether another key fits, which is looked at anew when an hour begins.
    assert!(kept.listed.len() <= 20, "{} pages were listed", kept.listed.len());
}

/// The question as Harbor wrote it down.
async fn question(b: &Bucket, what: &str) -> Ask {
    let body: Value = sqlx::query_scalar("SELECT body FROM billing.provider_ask WHERE what = $1 LIMIT 1").bind(what).fetch_one(&b.w.pool).await.unwrap();
    serde_json::from_value(body).unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_certain_answer_stays_in_either_order(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let as_it_was = b.files().get(&key).await.unwrap().unwrap();
    // Both answers are there before the first is recorded, and neither has taken the place of the other.
    b.tell(&key).await;
    b.files().put(&key, as_it_was).await.unwrap();
    b.keys_are_refused(&key).await;
    b.tell(&key).await;
    assert_eq!(b.files().list("payments/answers").await.unwrap().len(), 2);
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await), ("paid", 0));

    let unclear = || [Answer::Unknown { why: "No answer.".into() }, Answer::refused("The key is wrong.")];
    let ask = question(&b, "charge").await;
    for said in unclear() {
        heard(&crate::common::program(&b.w.app).await, &Heard { ask: Ask { what: ask.what.once_more(), ..ask.clone() }, said }).await.unwrap();
    }
    let kept = |what: &'static str| sqlx::query_scalar::<_, String>("SELECT answer FROM billing.provider_ask WHERE what = $1").bind(what).fetch_one(&b.w.pool);
    assert_eq!((b.state(payment).await.as_str(), kept("charge").await.unwrap().as_str()), ("paid", "paid"));

    assert_eq!(b.refund(payment).await, StatusCode::CREATED);
    let ask = question(&b, "refund").await;
    let accepted = || Answer::Refund(RefundOutcome::Accepted { provider_ref: "REF1".into() });
    let failed = Answer::Refund(RefundOutcome::Failed { provider_ref: None, why: "More than what is left.".into() });
    let [none, refused] = unclear();
    for said in [none.clone(), accepted(), none, refused, failed, accepted()] {
        let taken = matches!(said, Answer::Refund(RefundOutcome::Accepted { .. }));
        heard(&crate::common::program(&b.w.app).await, &Heard { ask: Ask { what: ask.what.once_more(), ..ask.clone() }, said }).await.unwrap();
        let state = b.refund_state().await;
        assert_eq!(state, if taken || state.1 { ("sent".into(), true) } else { ("unknown".into(), false) });
    }
    assert_eq!(kept("refund").await.unwrap(), "accepted");
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refusal_ends_nothing_while_another_question_is_open(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, first) = b.charge().await;
    // It waits so long that the regular work asks what became of it, and that question takes the money.
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '11 minutes'").execute(&b.w.pool).await.unwrap();
    payments::loose_ends(&crate::common::program(&b.w.app).await, b.w.club, None).await.unwrap();
    let second = b.files().list("payments/asks").await.unwrap().into_iter().find(|k| *k != first).unwrap();
    let away = b.files().get(&second).await.unwrap().unwrap();
    b.files().remove(&second).await.unwrap();
    b.keys_are_refused(&first).await;
    b.tell(&first).await;
    b.record().await;
    assert_eq!(b.state(payment).await, "unknown");
    b.files().put(&second, away).await.unwrap();
    b.tell(&second).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("paid", 1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_adyen_cannot_be_asked_about_is_let_go_after_twenty_hours(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    let go = json!({ "looked_there": true, "reason": "Not in their list of payments" });
    let path = format!("/v1/payments/{payment}/let-go");
    b.after(19).await;
    assert_eq!((b.look(payment).await, b.w.ask("POST", &path, go.clone()).await.status), (None, StatusCode::CONFLICT));
    b.after(2).await;
    assert!(b.look(payment).await.is_some());
    assert_eq!(b.w.ask("POST", &path, go.clone()).await.status, StatusCode::CONFLICT, "the question that hangs comes first");
    // It is too old to ask for money.
    b.rewrite(&key, |v| v["what"]["charge"]["asked_at"] = json!(Utc::now() - TimeDelta::hours(21))).await;
    b.fake.books.lock().unwrap().taken.clear();
    let question = b.files().get(&key).await.unwrap().unwrap();
    b.tell(&key).await;
    b.record().await;
    common::marks_are_old(b.files());
    assert_eq!(b.w.done("POST", &path, go).await["state"], "missed");
    b.files().put(&key, question).await.unwrap();
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("missed", 0));
}

impl Bucket {
    /// Staff write down another merchant account for the same provider account.
    async fn moves_to_another_account(&self) {
        let (id, mut settings): (Uuid, Value) =
            sqlx::query_as("SELECT id, settings FROM billing.provider_account WHERE state = 'on'").fetch_one(&self.w.pool).await.unwrap();
        self.fake.holds(OTHER_ACCOUNT, "SHOP1", "TOK1", "1001");
        settings["merchant_account"] = json!(OTHER_ACCOUNT);
        self.w.set(json!({ "provider": { "id": id, "provider": "adyen", "key_name": "pretend", "settings": settings, "on": true } })).await;
    }

    /// The regular work comes, and everything it asks is answered with these keys.
    async fn regular_work(&self, keys: &HashMap<String, Keys>) {
        sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '11 minutes'").execute(&self.w.pool).await.unwrap();
        sqlx::query("UPDATE billing.refund SET created_at = created_at - interval '11 minutes'").execute(&self.w.pool).await.unwrap();
        payments::loose_ends(&crate::common::program(&self.w.app).await, self.w.club, None).await.unwrap();
        for key in self.files().list("payments/asks").await.unwrap() {
            tell(self.files(), keys, &key).await.unwrap();
        }
        self.record().await;
    }
}

fn of_the_other_company() -> HashMap<String, Keys> {
    HashMap::from([("pretend".into(), Keys { api_key: OTHER_KEY.into(), ..Keys::default() })])
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_is_never_repeated_at_another_merchant_account(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    b.moves_to_another_account().await;
    b.regular_work(&of_the_other_company()).await;
    assert_eq!(b.state(payment).await, "unknown");
    b.payer_is_held().await;
    b.after(21).await;
    let look = b.look(payment).await.unwrap();
    assert!(look.contains(ACCOUNT) && !look.contains(OTHER_ACCOUNT), "{look}");
    let taken = b.fake.taken();
    assert_eq!((taken.len(), taken[0].account.as_str()), (1, ACCOUNT), "one charge in both books together");

    // The old account still says what became of it.
    b.notice(item("AUTHORISATION", &taken[0].psp, "", &payment.to_string(), OWED, true, json!({}))).await;
    assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await, b.fake.taken().len()), ("paid", 0, 1));
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_charged_at_the_old_merchant_account_is_settled_there(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    b.moves_to_another_account().await;
    b.w.done("POST", &format!("/v1/payments/{payment}/cancel"), json!({})).await;
    // A key that still opens the old account finds the first charge there.
    b.regular_work(&HashMap::new()).await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len(), b.fake.books.lock().unwrap().cancels.len()), ("paid", 1, 1));

    assert_eq!(b.refund(payment).await, StatusCode::CREATED);
    b.stops_before_it_says(&b.waiting().await).await;
    b.regular_work(&of_the_other_company()).await;
    assert_eq!(b.refund_state().await, ("unknown".into(), false));
    b.regular_work(&HashMap::new()).await;
    assert_eq!((b.refund_state().await, b.fake.books.lock().unwrap().refunds.len()), (("sent".into(), true), 1));
    let next = b.w.done("POST", "/v1/invoices", json!({ "account_id": b.w.accounts[0], "lines": [{ "description": "Towel", "amount_minor": OWED }] }));
    next.await;
    let (_, key) = b.charge().await;
    b.tell(&key).await;
    assert_eq!(b.fake.taken()[1].account, OTHER_ACCOUNT, "what is new goes to the new account");
}

/// The bucket has thrown the marks away, and a question from the holding queue comes after that.
#[tokio::test]
async fn a_mark_that_is_gone_lets_no_old_question_ask_for_money() {
    let fake = Fake::start().await;
    fake.holds(ACCOUNT, "SHOP1", "TOK1", "1001");
    let files = Files::Folder(tempfile::tempdir().unwrap().keep());
    let ago = Utc::now() - TimeDelta::days(15);
    let back = Refund { reference: Uuid::now_v7(), payment_ref: "PSP1".into(), amount_minor: OWED, currency: "USD".into(), asked_at: ago };
    for what in [What::Charge(charge(ago)), What::Refund(back), What::DeskCharge(AtDesk { device: "READER1".into(), charge: charge(ago) })] {
        for key in ["test-key", "taken-back"] {
            let mut ask = adyen(&fake, what.clone()).await;
            ask.settings["test_keys"]["api_key"] = json!(key);
            assert!(files.list("payments/begun").await.unwrap().iter().all(|k| !k.contains(&ask.id.to_string())));
            let (_, said) = told(&files, &ask).await;
            assert!(matches!(said, Answer::Unknown { .. } | Answer::Charge(Outcome::NotKnown)), "{said:?}");
        }
    }
    let books = fake.books.lock().unwrap();
    assert_eq!((books.taken.len(), books.refunds.len(), books.terminal.len()), (0, 0, 0));
}

async fn adyen(fake: &Fake, what: What) -> Ask {
    let settings = json!({ "merchant_account": ACCOUNT, "environment": "test", "test_host": fake.host, "test_keys": { "api_key": "test-key" } });
    Ask { id: Uuid::now_v7(), provider_account: Uuid::now_v7(), provider: "adyen".into(), key_name: "pretend".into(), settings, what }
}

fn charge(asked_at: chrono::DateTime<Utc>) -> Charge {
    Charge {
        reference: Uuid::now_v7(),
        token: "TOK1".into(),
        payer: Some("SHOP1".into()),
        amount_minor: OWED,
        currency: "USD".into(),
        kind: "card".into(),
        asked_at,
        scheduled: true,
    }
}

/// What the function outside the network says to one question.
async fn told(files: &Files, ask: &Ask) -> (What, Answer) {
    let key = format!("payments/asks/{}.json", ask.id);
    files.put(&key, serde_json::to_vec(ask).unwrap()).await.unwrap();
    tell(files, &HashMap::new(), &key).await.unwrap();
    let answers = files.list("payments/answers").await.unwrap();
    assert_eq!(answers.len(), 1);
    let h: Heard = serde_json::from_slice(&files.get(&answers[0]).await.unwrap().unwrap()).unwrap();
    files.remove(&answers[0]).await.unwrap();
    (h.ask.what, h.said)
}

#[tokio::test]
async fn a_question_put_back_after_days_asks_for_no_money() {
    let fake = Fake::start().await;
    fake.holds(ACCOUNT, "SHOP1", "TOK1", "1001");
    let files = Files::Folder(tempfile::tempdir().unwrap().keep());
    let ago = Utc::now() - TimeDelta::days(3);
    let back = Refund { reference: Uuid::now_v7(), payment_ref: "PSP1".into(), amount_minor: OWED, currency: "USD".into(), asked_at: ago };
    for what in [What::Charge(charge(ago)), What::Refund(back), What::DeskCharge(AtDesk { device: "READER1".into(), charge: charge(ago) })] {
        let ask = adyen(&fake, what).await;
        for _ in 0..2 {
            let (_, said) = told(&files, &ask).await;
            assert!(said.leaves_open(), "{said:?}");
        }
    }
    let books = fake.books.lock().unwrap();
    assert_eq!((books.taken.len(), books.refunds.len(), books.terminal.len()), (0, 0, 0));
}

#[tokio::test]
async fn a_reader_is_not_asked_for_a_second_payment() {
    let fake = Fake::start().await;
    let files = Files::Folder(tempfile::tempdir().unwrap().keep());
    let ask = adyen(&fake, What::DeskCharge(AtDesk { device: "READER1".into(), charge: charge(Utc::now()) })).await;
    assert!(matches!(told(&files, &ask).await.1, Answer::Charge(Outcome::Paid { .. })));
    let (what, said) = told(&files, &ask).await;
    assert!(matches!(what, What::DeskState(_)));
    assert!(matches!(said, Answer::Charge(Outcome::Paid { .. })), "{said:?}");
    assert_eq!(fake.books.lock().unwrap().terminal.len(), 1);
    let mut gone = ask.clone();
    gone.settings["test_keys"]["api_key"] = json!("taken-back");
    assert!(matches!(told(&files, &gone).await.1, Answer::Unknown { .. }));
}

/// Two accounts of one organization at Stripe, which share payers and cards. The key says which one is meant.
#[derive(Default)]
struct Shared {
    /// By account and key of the request.
    paid: HashMap<(String, String), Value>,
    /// Keys that may not read which account they belong to.
    blind: HashSet<String>,
    silent: bool,
    /// Nothing that would move money arrives.
    lost: bool,
    /// Money is on its way, as with a bank debit.
    slow: bool,
}

type Books = Arc<Mutex<Shared>>;

/// `sk_test_<account>_<number>` belongs to the account.
fn whose(headers: &HeaderMap) -> (String, String) {
    let key = headers["authorization"].to_str().unwrap().trim_start_matches("Bearer ").to_string();
    (key.split('_').nth(2).unwrap().into(), key)
}

async fn account(State(books): State<Books>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
    let (account, key) = whose(&headers);
    if books.lock().unwrap().blind.contains(&key) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": { "message": "This key may not do that." } })));
    }
    (StatusCode::OK, Json(json!({ "id": format!("acct_{account}") })))
}

async fn take(State(books): State<Books>, Path(of): Path<String>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> (StatusCode, Json<Value>) {
    let (account, _) = whose(&headers);
    let mut b = books.lock().unwrap();
    if b.lost {
        return (StatusCode::BAD_GATEWAY, Json(Value::Null));
    }
    let n = b.paid.len();
    let made = json!({ "id": format!("{of}_{n}"), "of": of, "status": if b.slow { "processing" } else { "succeeded" }, "amount_received": OWED, "currency": "usd",
        "metadata": { "harbor_payment": form.get("metadata[harbor_payment]"), "harbor_refund": form.get("metadata[harbor_refund]") } });
    let said = b.paid.entry((account, headers["idempotency-key"].to_str().unwrap().into())).or_insert(made).clone();
    if b.silent { (StatusCode::BAD_GATEWAY, Json(Value::Null)) } else { (StatusCode::OK, Json(said)) }
}

async fn list(State(books): State<Books>, Path(of): Path<String>, headers: HeaderMap) -> Json<Value> {
    let (account, _) = whose(&headers);
    let b = books.lock().unwrap();
    let all: Vec<&Value> = b.paid.iter().filter(|(k, v)| k.0 == account && v["of"] == of.as_str()).map(|(_, v)| v).collect();
    Json(json!({ "data": all, "has_more": false }))
}

async fn stripe() -> (Books, String) {
    let books = Books::default();
    let routes = Router::new().route("/account", get(account)).route("/{of}", post(take).get(list)).with_state(books.clone());
    let at = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", at.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(at, routes).await.unwrap() });
    (books, host)
}

#[tokio::test]
async fn stripe_is_only_believed_at_the_account_that_was_asked() {
    let (books, host) = stripe().await;
    let files = Files::Folder(tempfile::tempdir().unwrap().keep());
    let ask = |key: &str, what: What| Ask {
        id: Uuid::now_v7(),
        provider_account: Uuid::now_v7(),
        provider: "stripe".into(),
        key_name: "pretend".into(),
        settings: json!({ "test_host": host, "test_keys": { "api_key": key } }),
        what,
    };
    let days_ago = |what: &What| match what {
        What::Charge(c) => What::ChargeState(Charge { asked_at: c.asked_at - TimeDelta::days(3), ..c.clone() }),
        What::Refund(r) => What::RefundState(Refund { asked_at: r.asked_at - TimeDelta::days(3), ..r.clone() }),
        _ => unreachable!(),
    };
    let money = || {
        let back = Refund { reference: Uuid::now_v7(), payment_ref: "pi_1".into(), amount_minor: OWED, currency: "USD".into(), asked_at: Utc::now() };
        [What::Charge(charge(Utc::now())), What::Refund(back)]
    };
    let none = HashMap::new();
    let count = || books.lock().unwrap().paid.len();
    let never = |a: &Answer| matches!(a, Answer::Charge(Outcome::Never) | Answer::Refund(RefundOutcome::Never));
    let done = |a: &Answer| matches!(a, Answer::Charge(Outcome::Paid { .. }) | Answer::Refund(RefundOutcome::Done { .. }));
    for what in money() {
        let before = count();
        books.lock().unwrap().silent = true;
        assert!(matches!(answer(&files, &none, &ask("sk_test_one_1", what.clone()), &Gate::open()).await.unwrap(), Answer::Unknown { .. }));
        books.lock().unwrap().silent = false;
        assert_eq!(count(), before + 1);
        // The key of another account that knows the same payer and card.
        for what in [what.once_more(), days_ago(&what)] {
            let said = answer(&files, &none, &ask("sk_test_two_1", what), &Gate::open()).await.unwrap();
            assert!(matches!(&said, Answer::Unknown { why } if why.contains("acct_one")), "{said:?}");
        }
        assert_eq!(count(), before + 1, "the other account took nothing");
        // A new key of the same account finds it.
        for what in [what.once_more(), days_ago(&what)] {
            assert!(done(&answer(&files, &none, &ask("sk_test_one_2", what), &Gate::open()).await.unwrap()));
        }
        assert_eq!(count(), before + 1);
    }
    // One that was written down and never arrived.
    for what in money() {
        let first = ask("sk_test_one_1", what.clone());
        books.lock().unwrap().silent = true;
        answer(&files, &none, &first, &Gate::open()).await.unwrap();
        books.lock().unwrap().silent = false;
        let last = |b: &mut Shared| {
            let reference = match &what {
                What::Charge(c) => c.reference,
                What::Refund(r) => r.reference,
                _ => unreachable!(),
            };
            b.paid.remove(&("one".into(), reference.to_string()))
        };
        assert!(last(&mut books.lock().unwrap()).is_some());
        assert!(never(&answer(&files, &none, &ask("sk_test_one_2", days_ago(&what)), &Gate::open()).await.unwrap()));
        // The first question may still be on its way for a day, so until then nobody says that it never arrived.
        let young = answer(&files, &none, &ask("sk_test_one_2", what.clone().only_find()), &Gate::open()).await.unwrap();
        assert!(matches!(&young, Answer::Unknown { why } if why.contains("may still arrive")), "{young:?}");
        assert!(never(&answer(&files, &none, &ask("sk_test_one_2", days_ago(&what).only_find()), &Gate::open()).await.unwrap()));
        assert!(!never(&answer(&files, &none, &ask("sk_test_two_1", days_ago(&what)), &Gate::open()).await.unwrap()));
    }
    // A key that may not say whose it is counts for itself only.
    books.lock().unwrap().blind.extend(["sk_test_one_8".to_string(), "sk_test_one_9".to_string()]);
    let [what, _] = money();
    books.lock().unwrap().silent = true;
    answer(&files, &none, &ask("sk_test_one_8", what.clone()), &Gate::open()).await.unwrap();
    books.lock().unwrap().silent = false;
    assert!(done(&answer(&files, &none, &ask("sk_test_one_8", days_ago(&what)), &Gate::open()).await.unwrap()));
    assert!(matches!(answer(&files, &none, &ask("sk_test_one_9", days_ago(&what)), &Gate::open()).await.unwrap(), Answer::Unknown { .. }));
    // Nothing was kept from the start, as for a question of an earlier release.
    let [what, _] = money();
    let said = answer(&files, &none, &ask("sk_test_one_1", days_ago(&what)), &Gate::open()).await.unwrap();
    assert!(matches!(said, Answer::Unknown { .. }), "{said:?}");
}

/// The payers' cards are at Stripe.
async fn at_stripe(pool: PgPool, payers: usize) -> (Bucket, Books) {
    let w = world(app(pool), &vec!["good"; payers]).await;
    let (books, host) = stripe().await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment_method SET provider = 'stripe'").execute(&w.pool).await.unwrap();
    sqlx::query("INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) VALUES ($1, $2, 'stripe', '{card,bank}', 'pretend', $3, 'on')")
        .bind(Uuid::now_v7())
        .bind(w.club)
        .bind(json!({ "test_host": host, "test_keys": { "api_key": "sk_test_one_1" } }))
        .execute(&w.pool)
        .await
        .unwrap();
    let app = App { work: Work::Queue, ..w.app.clone() };
    let desk = with_person(&app, EVERYTHING).await;
    let w = World { app, desk, ..w };
    for account in &w.accounts {
        w.done("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Locker", "amount_minor": OWED }] })).await;
    }
    (Bucket { w, fake: Fake::start().await }, books)
}

enum Reason {
    Removed,
    Questioned,
    LessOwed,
    NotOurs,
}

/// Three charges may no longer be taken. The first never reached Stripe, the second was taken and its answer was lost, and
/// the question of the third is still in the bucket.
async fn may_not_be_taken_any_more(pool: PgPool, reason: Reason) {
    let (b, books) = at_stripe(pool, 3).await;
    let taken = || books.lock().unwrap().paid.len();
    let mut asked = Vec::new();
    for (n, account) in b.w.accounts.iter().enumerate() {
        let made = b.w.done("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": OWED, "how": "stored" })).await;
        let key = b.waiting().await;
        if n == 1 {
            b.stops_before_it_says(&key).await;
        }
        asked.push((made["id"].as_str().unwrap().parse::<Uuid>().unwrap(), key.clone(), b.files().get(&key).await.unwrap().unwrap()));
        b.files().remove(&key).await.unwrap();
    }
    assert_eq!(taken(), 1);
    match reason {
        Reason::Removed => run(&b, "UPDATE billing.payment_method SET is_default = false, ended_at = now()").await,
        Reason::Questioned => run(&b, "UPDATE billing.payment_method SET finished = 'stop', finished_cause = 'stolen'").await,
        Reason::NotOurs => {
            run(&b, "CREATE OR REPLACE FUNCTION platform.may_charge(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$ SELECT false $$").await;
        }
        Reason::LessOwed => {
            common::marks_are_old(b.files());
            for account in &b.w.accounts {
                b.w.done("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": OWED, "how": "cash", "even_if_open": true, "again": true }))
                    .await;
            }
        }
    }
    let none = HashMap::new();
    for _ in 0..2 {
        b.regular_work(&none).await;
        assert_eq!(taken(), 1, "asking sends nothing");
        let states = (b.state(asked[0].0).await, b.state(asked[1].0).await, b.state(asked[2].0).await);
        assert_eq!(states, ("unknown".into(), "paid".into(), "unknown".into()));
    }
    let cash = json!({ "account_id": b.w.accounts[0], "amount_minor": 100, "how": "cash", "more_than_owed": true });
    assert_eq!(b.w.ask("POST", "/v1/payments", cash).await.status, StatusCode::CONFLICT, "the payer is held");
    if matches!(reason, Reason::LessOwed) {
        let look = b.look(asked[0].0).await.unwrap();
        assert!(look.contains("the account of the key pretend") && look.contains(&asked[0].0.to_string()), "{look}");
        assert_eq!((b.w.owes(1).await, b.w.credit(1).await), (0, OWED));
    } else {
        assert_eq!((b.w.owes(0).await, b.w.owes(1).await), (OWED, 0));
    }

    // The one that waited arrives, and is stopped.
    b.files().put(&asked[2].1, asked[2].2.clone()).await.unwrap();
    b.regular_work(&none).await;
    assert_eq!((b.state(asked[2].0).await.as_str(), taken()), ("unknown", 1));
    b.after(25).await;
    b.regular_work(&none).await;
    assert_eq!((b.state(asked[0].0).await.as_str(), taken()), ("unknown", 1), "nothing shows that it was asked for nowhere else");
    b.w.sound().await;
}

async fn run(b: &Bucket, sql: &'static str) {
    sqlx::query(sql).execute(&b.w.pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_of_a_removed_card_is_only_looked_for(pool: PgPool) {
    may_not_be_taken_any_more(pool, Reason::Removed).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_of_a_card_the_bank_questioned_is_only_looked_for(pool: PgPool) {
    may_not_be_taken_any_more(pool, Reason::Questioned).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_for_what_was_paid_meanwhile_is_only_looked_for(pool: PgPool) {
    may_not_be_taken_any_more(pool, Reason::LessOwed).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_harbor_may_not_make_any_more_is_only_looked_for(pool: PgPool) {
    may_not_be_taken_any_more(pool, Reason::NotOurs).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refund_of_what_was_taken_back_is_only_looked_for(pool: PgPool) {
    let (b, books) = at_stripe(pool, 2).await;
    let given = || books.lock().unwrap().paid.values().filter(|v| v["of"] == "refunds").count();
    let mut refunds = Vec::new();
    for (n, account) in b.w.accounts.iter().enumerate() {
        let made = b.w.done("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": OWED, "how": "stored" })).await;
        let payment: Uuid = made["id"].as_str().unwrap().parse().unwrap();
        b.tell(&b.waiting().await).await;
        b.record().await;
        assert_eq!(b.state(payment).await, "paid");
        assert_eq!(b.refund(payment).await, StatusCode::CREATED);
        let key = b.waiting().await;
        if n == 1 {
            b.stops_before_it_says(&key).await;
        }
        b.files().remove(&key).await.unwrap();
        let payment_ref: String =
            sqlx::query_scalar("SELECT provider_ref FROM billing.payment WHERE id = $1").bind(payment).fetch_one(&b.w.pool).await.unwrap();
        let about = About::Dispute {
            payment_ref,
            provider_ref: format!("dp_{n}"),
            amount_minor: OWED,
            state: "lost".into(),
            reason: None,
            code: None,
            answer_by: None,
        };
        let notice = Notice { id: format!("evt_{n}"), kind: "charge.dispute.closed".into(), about, seen: Default::default() };
        let ask = Ask { what: What::Notice { headers: HashMap::new(), body: String::new() }, ..question(&b, "charge").await };
        heard(&crate::common::program(&b.w.app).await, &Heard { ask, said: Answer::Notices(vec![notice]) }).await.unwrap();
        refunds.push(payment);
    }
    for _ in 0..2 {
        b.regular_work(&HashMap::new()).await;
        assert_eq!(given(), 1, "asking sends nothing");
        let states: Vec<String> = sqlx::query_scalar("SELECT state FROM billing.refund ORDER BY id").fetch_all(&b.w.pool).await.unwrap();
        assert_eq!(states, ["unknown", "done"]);
        // The refund took the second bill away too, so what is owed is what the payer was given twice.
        assert_eq!((b.w.owes(0).await, b.w.owes(1).await), (OWED, OWED));
    }
    assert!(b.look(refunds[0]).await.unwrap().contains("may still go out"));
    assert!(b.look(refunds[1]).await.unwrap().contains("refunded and also taken back"));
    b.w.sound().await;
}

/// The names of the news that is listed for a person.
async fn news(b: &Bucket) -> Vec<(String, String, Option<String>)> {
    let all = b.w.get("/v1/billing/notices").await;
    let text = |v: &serde_json::Value| v.as_str().map(String::from);
    all.as_array().unwrap().iter().map(|n| (text(&n["kind"]).unwrap(), text(&n["why"]).unwrap(), text(&n["provider_ref"]))).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_harbor_does_not_know_is_kept_and_listed(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.tell(&key).await;
    b.record().await;
    let psp = b.fake.taken().remove(0).psp;
    for event in ["SOMETHING_NEW", "REFUND_NOT_CLEARED"] {
        for _ in 0..2 {
            b.notice(item(event, &format!("{event}1"), &psp, &payment.to_string(), OWED, true, json!({}))).await;
        }
    }
    b.notice(item("OFFER_CLOSED", "OFFER1", "", "", 0, true, json!({}))).await;
    let mut all = news(&b).await;
    all.sort();
    let one = |kind: &str| (kind.to_string(), "unknown".to_string(), Some(psp.clone()));
    assert_eq!(all, [one("REFUND_NOT_CLEARED"), one("SOMETHING_NEW")]);
    assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await), ("paid", 0));
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_never_came_is_listed_once_and_nothing_is_charged_again(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.tell(&key).await;
    b.record().await;
    let psp = b.fake.taken().remove(0).psp;
    for event in ["SETTLED_REVERSED", "CAPTURE_FAILED"] {
        b.notice(item(event, &format!("{event}1"), &psp, &payment.to_string(), OWED, true, json!({}))).await;
        let disputes: Vec<(String, i64)> = sqlx::query_as("SELECT state, counted_minor FROM billing.dispute").fetch_all(&b.w.pool).await.unwrap();
        assert_eq!(disputes, [("open".to_string(), OWED)], "{event}");
        let page = b.w.get(&format!("/v1/payments/{payment}")).await;
        assert!(page["look"].as_str().unwrap().contains("can still arrive"), "{event}: {page}");
    }
    b.regular_work(&HashMap::new()).await;
    assert_eq!(b.fake.taken().len(), 1);
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_older_yes_of_adyen_does_not_undo_that_a_debit_was_not_collected(pool: PgPool) {
    let b = bucket(pool).await;
    sqlx::query("UPDATE billing.payment_method SET kind = 'bank'").execute(&b.w.pool).await.unwrap();
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    let psp = b.fake.taken().remove(0).psp;
    let said = |event: &str, psp: &str, original: &str| item(event, psp, original, &payment.to_string(), OWED, true, json!({ "paymentMethod": "ach" }));
    let failed = said("CAPTURE_FAILED", "F1", &psp);
    let mut keys = vec![];
    // The question itself is still out, and its answer comes last of all.
    for asked in b.files().list("payments/asks").await.unwrap() {
        keys.push((asked.clone(), b.files().get(&asked).await.unwrap().unwrap()));
        b.files().remove(&asked).await.unwrap();
    }
    b.notice(failed).await;
    assert_eq!(b.state(payment).await, "declined");
    b.notice(said("AUTHORISATION", &psp, "")).await;
    assert_eq!(b.state(payment).await, "declined");
    for (asked, question) in keys {
        b.files().put(&asked, question).await.unwrap();
        b.tell(&asked).await;
    }
    b.record().await;
    assert_eq!(b.state(payment).await, "declined");
    assert_eq!(b.fake.taken().len(), 1);
    b.w.sound().await;
}

impl Bucket {
    /// Somebody who looked at the provider lets go of a payment.
    async fn let_go(&self, payment: Uuid) -> common::Reply {
        let go = json!({ "looked_there": true, "reason": "Not in their list of payments" });
        self.w.ask("POST", &format!("/v1/payments/{payment}/let-go"), go).await
    }

    async fn cash(&self) -> Value {
        let cash = json!({ "account_id": self.w.accounts[0], "amount_minor": OWED, "how": "cash", "even_if_open": true, "again": true });
        self.w.done("POST", "/v1/payments", cash).await
    }

    /// The question arrives at the function, which says that it asks and waits for Adyen.
    async fn while_it_asks(&self, key: &str) -> (Arc<(Notify, Notify)>, tokio::task::JoinHandle<()>) {
        let wait = Arc::new((Notify::new(), Notify::new()));
        self.fake.books.lock().unwrap().wait = Some(wait.clone());
        let (files, key) = (self.files().clone(), key.to_string());
        let asking = tokio::spawn(async move { tell(&files, &HashMap::new(), &key).await.unwrap() });
        wait.0.notified().await;
        (wait, asking)
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_that_was_let_go_is_never_taken_by_a_question_that_comes_back(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    // The function had begun, and stopped before anything reached Adyen. So the question that comes back asks once more.
    b.files().put(&key.replace("asks", "begun").replace(".json", ""), Vec::new()).await.unwrap();
    b.after(21).await;
    let gone = b.let_go(payment).await;
    assert_eq!((gone.status, gone.body["state"].as_str()), (StatusCode::OK, Some("missed")), "{}", gone.body);
    for key in b.files().list("payments/asks").await.unwrap() {
        b.tell(&key).await;
    }
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("missed", 0));
    // A new payment has a mark of its own.
    let (next, key) = b.charge().await;
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(next).await.as_str(), b.fake.taken().len(), b.w.owes(0).await), ("paid", 1, 0));
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_lets_go_of_a_payment_while_the_provider_is_asked(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.after(21).await;
    let (wait, asking) = b.while_it_asks(&key).await;
    let no = b.let_go(payment).await;
    assert_eq!(no.status, StatusCode::CONFLICT);
    let why =
        "Harbor asked the provider about this a few minutes ago, so the money can still be taken. Try again in five minutes, and look at the provider first.";
    assert_eq!(no.body["detail"], why);
    wait.1.notify_one();
    asking.await.unwrap();
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len(), b.w.owes(0).await), ("paid", 1, 0));
    b.w.sound().await;
}

/// The question leaves seconds before Harbor would no longer repeat it. While Adyen works on it the 20 hours end, and from
/// then on a person may let go.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_that_left_just_before_the_limit_holds_the_payment(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let asked_at = chrono::Utc::now() - chrono::TimeDelta::hours(20) + chrono::TimeDelta::minutes(1);
    b.rewrite(&key, |v| v["what"]["charge"]["asked_at"] = json!(asked_at)).await;
    let (wait, asking) = b.while_it_asks(&key).await;
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '20 hours'").execute(&b.w.pool).await.unwrap();
    assert_eq!(b.let_go(payment).await.status, StatusCode::CONFLICT);
    wait.1.notify_one();
    asking.await.unwrap();
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len(), b.w.owes(0).await), ("paid", 1, 0));
    b.w.sound().await;
}

/// The same question waits in the queue, and the person is first.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_that_comes_just_before_the_limit_takes_nothing_after_the_letting_go(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let asked_at = chrono::Utc::now() - chrono::TimeDelta::hours(20) + chrono::TimeDelta::minutes(1);
    b.rewrite(&key, |v| v["what"]["charge"]["asked_at"] = json!(asked_at)).await;
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '20 hours'").execute(&b.w.pool).await.unwrap();
    assert_eq!(b.let_go(payment).await.status, StatusCode::OK);
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("missed", 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_function_that_stopped_halfway_holds_a_payment_for_five_minutes(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.after(21).await;
    b.files().put(&format!("payments/asking/{payment}/{}", Uuid::now_v7()), Vec::new()).await.unwrap();
    assert_eq!(b.let_go(payment).await.status, StatusCode::CONFLICT);
    assert_ne!(b.state(payment).await, "missed");
    common::marks_are_old(b.files());
    assert_eq!(b.let_go(payment).await.status, StatusCode::OK);
    b.tell(&key).await;
    assert_eq!(b.fake.taken().len(), 0);
}

/// Whichever mark cannot be written or read, nothing is sent and nothing is let go.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_its_marks_nothing_is_sent_and_nothing_is_let_go(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.after(21).await;
    for place in ["payments/asking", "payments/stopped"] {
        let Files::Folder(root) = b.files() else { unreachable!() };
        let _ = std::fs::remove_dir_all(root.join(place));
        b.files().put(place, Vec::new()).await.unwrap();
        assert!(tell(b.files(), &HashMap::new(), &key).await.is_err(), "{place}");
        assert!(b.files().get(&key).await.unwrap().is_some(), "the question waits for the next try");
        b.files().remove(place).await.unwrap();
    }
    b.files().put("payments/stopped", Vec::new()).await.unwrap();
    let before: i32 = sqlx::query_scalar("SELECT version FROM billing.payment").fetch_one(&b.w.pool).await.unwrap();
    let no = b.let_go(payment).await;
    assert_eq!(no.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(no.body.to_string().contains("nothing was changed"), "{}", no.body);
    let after: i32 = sqlx::query_scalar("SELECT version FROM billing.payment").fetch_one(&b.w.pool).await.unwrap();
    assert_eq!((b.fake.taken().len(), after), (0, before));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_let_go_that_could_not_be_saved_leaves_the_payment_open_and_stopped(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.after(21).await;
    run(&b, "CREATE FUNCTION no_end() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'the disk is full'; END $$").await;
    run(&b, "CREATE CONSTRAINT TRIGGER no_end AFTER UPDATE ON billing.payment DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.state = 'missed') EXECUTE FUNCTION no_end()").await;
    assert!(b.let_go(payment).await.status.is_server_error());
    run(&b, "DROP TRIGGER no_end ON billing.payment").await;
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("unknown", 0), "it stays open, and is only looked for");
    b.payer_is_held().await;
    assert_eq!(b.let_go(payment).await.status, StatusCode::OK);
    for key in b.files().list("payments/asks").await.unwrap() {
        b.tell(&key).await;
    }
    assert_eq!(b.fake.taken().len(), 0);
    let (_, key) = b.charge().await;
    b.tell(&key).await;
    assert_eq!(b.fake.taken().len(), 1);
}

/// Adyen gave no answer, and the payment is stopped before the function asks once more by itself.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_repeat_right_after_a_lost_answer_obeys_the_stop_too(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let (wait, asking) = b.while_it_asks(&key).await;
    b.fake.books.lock().unwrap().mute = true;
    b.files().put(&format!("payments/stopped/{payment}"), Vec::new()).await.unwrap();
    wait.1.notify_one();
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    b.fake.books.lock().unwrap().mute = false;
    asking.await.unwrap();
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("unknown", 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_without_enough_time_is_left_for_the_next_try(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let soon = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    assert!(payments::tell_until(b.files(), &HashMap::new(), &key, soon).await.is_err());
    assert_eq!((b.fake.taken().len(), b.waiting().await), (0, key.clone()));
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("paid", 1));
}

/// Cash is taken for the same bill while the charge waits. It is recorded, and the charge is not sent any more.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_waits_is_not_sent_once_the_bill_was_paid_in_cash(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    assert_eq!(b.cash().await["note"], Value::Null, "nothing is being asked for");
    assert!(b.look(payment).await.is_some(), "it is listed at once");
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len(), b.w.owes(0).await), ("missed", 0, 0), "nobody ever asked for it");
    b.w.sound().await;
}

/// While the provider is asked, nothing that would make less owed is written down.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cash_and_credit_wait_while_the_card_is_being_charged(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let bill: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice").fetch_one(&b.w.pool).await.unwrap();
    let (wait, asking) = b.while_it_asks(&key).await;
    let cash = json!({ "account_id": b.w.accounts[0], "amount_minor": OWED, "how": "cash", "invoice_id": bill, "even_if_open": true, "again": true });
    let credit = json!({ "amount_minor": OWED, "reason": "The locker was broken" });
    let there = "SELECT (SELECT count(*) FROM billing.payment) + (SELECT count(*) FROM billing.ledger_entry) + (SELECT count(*) FROM billing.credit_about) + (SELECT count(*) FROM platform.outbox_event) + (SELECT count(*) FROM platform.request_key)";
    let count = async || sqlx::query_scalar::<_, i64>(there).fetch_one(&b.w.pool).await.unwrap();
    let before = count().await;
    for (path, body) in [("/v1/payments".to_string(), &cash), (format!("/v1/invoices/{bill}/credit"), &credit)] {
        let no = b.w.ask("POST", &path, body.clone()).await;
        assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("being_asked")));
        assert!(no.body["detail"].as_str().unwrap().contains("Nothing was written down"));
    }
    assert_eq!((count().await, b.w.owes(0).await, b.look(payment).await), (before, OWED, None), "nothing is written");
    assert!(b.files().get(&format!("payments/stopped/{payment}")).await.unwrap().is_none(), "the charge goes on");
    wait.1.notify_one();
    asking.await.unwrap();
    let late = b.w.ask("POST", "/v1/payments", cash).await;
    assert_eq!((late.status, b.fake.taken().len(), b.w.owes(0).await), (StatusCode::CONFLICT, 1, 0));
    assert!(late.body["detail"].as_str().unwrap().contains("paid already"), "the answer that waited is recorded first");
    b.w.sound().await;
}

/// A mark says for no longer than a program can live that the provider is being asked.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_that_was_cut_off_keeps_nobody_from_paying_in_cash(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.files().put(&key.replace("asks", "begun").replace(".json", ""), Vec::new()).await.unwrap();
    b.files().put(&format!("payments/asking/{payment}/{}", Uuid::now_v7()), key.clone().into_bytes()).await.unwrap();
    common::marks_are(b.files(), 280);
    let cash = json!({ "account_id": b.w.accounts[0], "amount_minor": OWED, "how": "cash", "even_if_open": true });
    assert_eq!(b.w.ask("POST", "/v1/payments", cash).await.body["type"], "being_asked");
    common::marks_are_old(b.files());
    b.cash().await;
    // The question comes back, and only looks.
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len(), b.w.owes(0).await), ("unknown", 0, 0));
    b.w.sound().await;
}

impl Bucket {
    /// Three questions in a row get no answer.
    async fn gets_no_answer(&self, key: &str) {
        self.fake.books.lock().unwrap().mute = true;
        self.tell(key).await;
        self.fake.books.lock().unwrap().mute = false;
        self.record().await;
    }
}

/// A payment that came twice, and a charge for 20.00 of towels that waits to be asked for.
async fn twice_and_a_charge(pool: PgPool) -> (Bucket, Uuid, Uuid, String) {
    let b = bucket(pool).await;
    let (first, key) = b.charge().await;
    b.gets_no_answer(&key).await;
    b.cash().await;
    b.notice(item("AUTHORISATION", "PSPLATE", "", &first.to_string(), OWED, true, json!({}))).await;
    assert_eq!((b.state(first).await.as_str(), b.w.owes(0).await, b.w.credit(0).await), ("paid", 0, OWED));
    let towels = json!({ "account_id": b.w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": 2_000 }] });
    b.w.done("POST", "/v1/invoices", towels).await;
    let made = b.w.done("POST", "/v1/payments", json!({ "account_id": b.w.accounts[0], "amount_minor": 2_000, "how": "stored" })).await;
    let (second, key) = (made["id"].as_str().unwrap().parse::<Uuid>().unwrap(), b.waiting().await);
    (b, first, second, key)
}

/// Credit that becomes free is used for a bill, by whoever keeps it and by the regular work, unless the bill is being charged for at that moment.
async fn credit_beside_a_charge(pool: PgPool, being_asked: bool) {
    let (b, first, second, key) = twice_and_a_charge(pool).await;
    let asking = if being_asked { Some(b.while_it_asks(&key).await) } else { None };
    let kept = b.w.ask("POST", &format!("/v1/payments/{first}/keep-credit"), json!({ "reason": "They want it for the towels" })).await;
    if being_asked {
        assert_eq!((kept.status, kept.body["type"].as_str()), (StatusCode::CONFLICT, Some("being_asked")));
        assert_eq!(b.w.get(&format!("/v1/payments/{first}")).await["twice_minor"], OWED, "nothing was changed");
        // It is free all the same, without a person.
        sqlx::query("UPDATE billing.payment SET look = NULL WHERE id = $1").bind(first).execute(&b.w.pool).await.unwrap();
    } else {
        assert_eq!((kept.status, b.w.owes(0).await), (StatusCode::OK, 0));
    }
    sqlx::query(
        "INSERT INTO billing.debt_case (id, club_id, account_id, opened_on) VALUES (gen_random_uuid(), $1, $2, billing.today($1)) ON CONFLICT DO NOTHING",
    )
    .bind(b.w.club)
    .bind(b.w.accounts[0])
    .execute(&b.w.pool)
    .await
    .unwrap();
    harbor::billing::debts::daily(&crate::common::program(&b.w.app).await, b.w.club).await.unwrap();
    let stopped = b.files().get(&format!("payments/stopped/{second}")).await.unwrap().is_some();
    if let Some((wait, asking)) = asking {
        assert_eq!((b.w.owes(0).await, b.w.credit(0).await, stopped), (2_000, OWED, false), "their turn comes again");
        wait.1.notify_one();
        asking.await.unwrap();
        b.record().await;
        assert_eq!((b.state(second).await.as_str(), b.w.owes(0).await, b.w.credit(0).await), ("paid", 0, OWED));
    } else {
        assert_eq!((b.w.owes(0).await, b.w.credit(0).await, stopped), (0, OWED - 2_000, true));
        b.tell(&key).await;
        b.record().await;
        assert_eq!((b.state(second).await.as_str(), b.fake.taken().len()), ("missed", 0));
    }
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_waits_while_the_card_is_being_charged(pool: PgPool) {
    credit_beside_a_charge(pool, true).await;
}

/// Pressed again once the charge has ended, it goes through, and the bill the card has just paid is not paid by the credit too.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_is_kept_after_the_charge_and_pays_nothing_twice(pool: PgPool) {
    let (b, first, second, key) = twice_and_a_charge(pool).await;
    let (path, why) = (format!("/v1/payments/{first}/keep-credit"), json!({ "reason": "They want it for the towels" }));
    let (wait, asking) = b.while_it_asks(&key).await;
    let no = b.w.ask("POST", &path, why.clone()).await;
    assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("being_asked")));
    assert!(no.body["detail"].as_str().unwrap().contains("so nothing was changed. Try again in a minute."));
    let listed = async || b.w.get(&format!("/v1/payments?account_id={}&state=look", b.w.accounts[0])).await["payments"].as_array().unwrap().len();
    assert_eq!((listed().await, b.w.owes(0).await, b.w.credit(0).await), (1, 2_000, OWED), "it stays on the list");
    wait.1.notify_one();
    asking.await.unwrap();
    b.record().await;
    assert_eq!((b.state(second).await.as_str(), b.w.owes(0).await), ("paid", 0));
    b.w.done("POST", &path, why).await;
    assert_eq!((listed().await, b.w.owes(0).await, b.w.credit(0).await, b.fake.taken().len()), (0, 0, OWED, 1));
    assert_eq!(b.w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'credit.used' AND after ->> 'club_id' = $1::text").await, 0);
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_that_pays_a_bill_stops_the_charge_that_waits(pool: PgPool) {
    credit_beside_a_charge(pool, false).await;
}

/// Staff charge a card ahead of time, and credit pays a bill that is made meanwhile.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_that_pays_a_new_bill_stops_no_other_charge(pool: PgPool) {
    let b = bucket(pool).await;
    let pay = |how: &str, amount: i64| json!({ "account_id": b.w.accounts[0], "amount_minor": amount, "how": how, "again": true, "more_than_owed": true });
    b.w.done("POST", "/v1/payments", pay("cash", OWED + 3_000)).await;
    let made = b.w.done("POST", "/v1/payments", pay("stored", 4_000)).await;
    let (ahead, key) = (made["id"].as_str().unwrap().parse::<Uuid>().unwrap(), b.waiting().await);
    let towels = json!({ "account_id": b.w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": 2_000 }] });
    b.w.done("POST", "/v1/invoices", towels).await;
    assert_eq!((b.w.owes(0).await, b.w.credit(0).await), (0, 1_000));
    assert!(b.files().get(&format!("payments/stopped/{ahead}")).await.unwrap().is_none());
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(ahead).await.as_str(), b.fake.taken().len(), b.w.credit(0).await), ("paid", 1, 5_000));
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_waits_is_not_sent_once_the_bill_was_taken_off(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let bill: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice").fetch_one(&b.w.pool).await.unwrap();
    b.w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": OWED, "reason": "The locker was broken" })).await;
    let question = b.files().get(&key).await.unwrap().unwrap();
    // The queue can bring a question more than once, also after the payment has ended.
    for _ in 0..3 {
        b.files().put(&key, question.clone()).await.unwrap();
        b.tell(&key).await;
        b.record().await;
        assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len(), b.w.owes(0).await), ("missed", 0, 0));
    }
}

/// A charge is on its way to Adyen when the card is removed, and another question was told that Adyen does not have it. The
/// charge can still go through, so it stays open until it has ended.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_is_stopped_on_its_way_stays_open(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let question_file = b.files().get(&key).await.unwrap().unwrap();
    let (wait, asking) = b.while_it_asks(&key).await;
    sqlx::query("UPDATE billing.payment_method SET ended_at = now(), is_default = false").execute(&b.w.pool).await.unwrap();
    let asked = question(&b, "charge").await;
    let never = Heard { ask: Ask { what: asked.what.once_more(), ..asked }, said: Answer::Charge(Outcome::Never) };
    heard(&crate::common::program(&b.w.app).await, &never).await.unwrap();
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("unknown", 0), "the first question can still arrive");
    // The same question comes once more, and the regular work looks too.
    b.files().put(&key, question_file).await.unwrap();
    b.tell(&key).await;
    b.record().await;
    b.regular_work(&HashMap::new()).await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("unknown", 0));
    wait.1.notify_one();
    asking.await.unwrap();
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len(), b.w.owes(0).await), ("paid", 1, 0));
    b.w.sound().await;
}

/// Three questions had no answer, and cash was taken. The money that came twice is credit that pays nothing else until somebody has decided.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_taken_beside_cash_stays_apart_until_somebody_decides(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.gets_no_answer(&key).await;
    let cash = json!({ "account_id": b.w.accounts[0], "amount_minor": OWED, "how": "cash", "again": true });
    let no = b.w.ask("POST", "/v1/payments", cash).await;
    assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("no_final_answer")), "nobody is being asked any more");
    assert_eq!(b.cash().await["note"], Value::Null);
    b.after(1).await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("unknown", 0), "it was asked for, so it is only looked for");
    for key in b.files().list("payments/asks").await.unwrap() {
        b.tell(&key).await;
    }
    b.record().await;
    let towels = json!({ "account_id": b.w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": 2_000 }] });
    b.w.done("POST", "/v1/invoices", towels.clone()).await;
    b.notice(item("AUTHORISATION", "PSPLATE", "", &payment.to_string(), OWED, true, json!({}))).await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("paid", 0));
    assert_eq!((b.w.owes(0).await, b.w.credit(0).await), (2_000, OWED), "the towels are still owed");
    assert!(b.look(payment).await.unwrap().contains("on no other bill"));
    b.w.done("POST", "/v1/invoices", towels.clone()).await;
    assert_eq!((b.w.owes(0).await, b.w.credit(0).await), (4_000, OWED));

    let no = b.w.ask("POST", &format!("/v1/payments/{payment}/looked"), json!({})).await;
    assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("paid_twice")), "looking at it gives nobody their money back");
    b.after(72).await;
    let (to_look_at, keep) = (format!("/v1/payments?account_id={}&state=look", b.w.accounts[0]), format!("/v1/payments/{payment}/keep-credit"));
    assert_eq!(b.w.get(&to_look_at).await["payments"][0]["twice_minor"], OWED, "it is still listed days later");
    assert_eq!(b.w.ask("POST", &keep, json!({ "reason": " " })).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b.w.done("POST", &keep, json!({ "reason": "They want it for the towels" })).await["twice_minor"], Value::Null);
    assert_eq!((b.w.owes(0).await, b.w.credit(0).await), (0, OWED - 4_000), "it pays both bills at once");
    assert_eq!(b.w.get(&to_look_at).await["payments"], json!([]));
    assert_eq!(b.w.ask("POST", &keep, json!({ "reason": "Again" })).await.status, StatusCode::CONFLICT);
    let line = "SELECT count(*) FROM platform.audit_log WHERE action = 'payment.kept_as_credit' AND after ->> 'reason' = 'They want it for the towels'
        AND (after ->> 'amount_minor')::bigint = $1 AND after ->> 'currency' = 'USD' AND after ->> 'club_id' = $2::text";
    let kept: i64 = sqlx::query_scalar(line).bind(OWED).bind(b.w.club).fetch_one(&b.w.pool).await.unwrap();
    assert_eq!(kept, 1);
    b.w.done("POST", "/v1/invoices", towels).await;
    assert_eq!((b.w.owes(0).await, b.w.credit(0).await), (1_000, 0), "the rest pays what comes next");
    b.w.sound().await;
}

/// The provider's answer is there, and the server has not recorded it yet. Whoever lets go has it recorded first.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_lets_go_of_a_payment_whose_answer_waits(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.after(21).await;
    b.tell(&key).await;
    assert_eq!((b.state(payment).await == "paid", b.fake.taken().len()), (false, 1));
    common::marks_are_old(b.files());
    assert_eq!(b.let_go(payment).await.status, StatusCode::CONFLICT);
    assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await), ("paid", 0));
    // The worker finds nothing left to do.
    b.record().await;
    assert_eq!((b.fake.taken().len(), b.w.credit(0).await), (1, 0));
    assert_eq!(b.let_go(payment).await.status, StatusCode::CONFLICT);
    b.w.sound().await;
}

/// The answer is there and cannot be recorded. The payment itself says so, and nobody lets go of it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_cannot_be_recorded_is_said_on_the_payment(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.after(21).await;
    b.tell(&key).await;
    run(&b, "CREATE FUNCTION no() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'the disk is full'; END $$").await;
    run(&b, "CREATE TRIGGER no BEFORE UPDATE ON billing.payment FOR EACH ROW WHEN (NEW.state = 'paid') EXECUTE FUNCTION no()").await;
    let said = async || b.look(payment).await.unwrap_or_default().matches("could not write the answer down").count();
    // The regular work finds it, without anybody asking for it.
    let app = App { work: Work::Queue, ..b.w.app.clone() };
    assert!(harbor::billing::payments::loose_ends(&crate::common::program(&app).await, b.w.club, None).await.is_err());
    assert_eq!(said().await, 1);
    let no = b.let_go(payment).await;
    assert_eq!((no.status, said().await), (StatusCode::CONFLICT, 1), "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("could not write the answer down"), "{}", no.body);
    b.payer_is_held().await;
    run(&b, "DROP TRIGGER no ON billing.payment").await;
    harbor::billing::payments::loose_ends(&crate::common::program(&app).await, b.w.club, None).await.unwrap();
    assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await, said().await, b.fake.taken().len()), ("paid", 0, 0, 1));
    b.w.sound().await;
}

/// The function stopped between the provider's yes and storing it. Until the question comes back nobody lets go.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_lets_go_of_a_payment_whose_question_comes_back(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    b.after(21).await;
    assert_eq!(b.let_go(payment).await.status, StatusCode::CONFLICT);
    b.payer_is_held().await;
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len(), b.w.owes(0).await), ("paid", 1, 0));
    b.w.sound().await;
}

/// The question never comes back, since the queue has put it aside. After two hours a person can let go, and the payer can
/// pay again. When somebody sends the question back after all, it moves nothing.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_that_never_comes_back_holds_nobody_for_good(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let question = b.files().get(&key).await.unwrap().unwrap();
    let mark = format!("payments/asking/{payment}/{}", Uuid::now_v7());
    // The function wrote its marks, and stopped before anything reached Adyen.
    b.files().put(&key.replace("asks", "begun").replace(".json", ""), Vec::new()).await.unwrap();
    b.files().put(&mark, key.clone().into_bytes()).await.unwrap();
    b.after(21).await;
    assert!(b.look(payment).await.is_some(), "it is listed for a person");
    let why = "A question to the provider stopped halfway and will be asked again, within two hours at most. Until then this cannot be let go.";
    for minutes in [6, 119] {
        common::marks_are(b.files(), minutes * 60);
        let no = b.let_go(payment).await;
        assert_eq!((no.status, no.body["detail"].as_str()), (StatusCode::CONFLICT, Some(why)), "after {minutes} minutes");
    }
    common::marks_are(b.files(), 121 * 60);
    let gone = b.let_go(payment).await;
    assert_eq!((gone.status, gone.body["state"].as_str()), (StatusCode::OK, Some("missed")), "{}", gone.body);

    for key in b.files().list("payments/asks").await.unwrap() {
        b.files().remove(&key).await.unwrap();
    }
    let (next, second) = b.charge().await;
    b.tell(&second).await;
    b.record().await;
    b.files().put(&key, question).await.unwrap();
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(next).await.as_str(), b.state(payment).await.as_str(), b.fake.taken().len()), ("paid", "missed", 1));
    assert_eq!((b.w.owes(0).await, b.w.credit(0).await), (0, 0));
    b.w.sound().await;
}

/// The same where the server itself asks. No queue brings anything back there, so five minutes after the last question.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_server_that_gets_no_answer_holds_nobody_for_good(pool: PgPool) {
    let mut b = bucket(pool).await;
    let app = App { work: Work::Caller, ..b.w.app.clone() };
    let desk = with_person(&app, EVERYTHING).await;
    (b.w.app, b.w.desk) = (app, desk);
    b.fake.books.lock().unwrap().mute = true;
    let pay = json!({ "account_id": b.w.accounts[0], "amount_minor": OWED, "how": "stored" });
    let made = b.w.done("POST", "/v1/payments", pay.clone()).await;
    let payment: Uuid = made["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(b.state(payment).await, "unknown");
    b.after(21).await;
    assert!(b.look(payment).await.is_some(), "it is listed for a person");
    common::marks_are_old(b.files());
    assert_eq!(b.let_go(payment).await.status, StatusCode::OK);
    b.fake.books.lock().unwrap().mute = false;
    let next = b.w.done("POST", "/v1/payments", pay).await;
    assert_eq!((next["state"].as_str(), b.fake.taken().len(), b.w.owes(0).await), (Some("paid"), 1, 0));
    b.w.sound().await;
}

/// The regular work tries a part again when it fails. The charge it had made is not made again under another name.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn regular_work_that_is_tried_again_charges_once(pool: PgPool) {
    let mut b = bucket(pool).await;
    b.w.app.work = Work::Caller;
    let charges = async || {
        let taken: Vec<String> = b.fake.taken().into_iter().map(|t| t.reference).collect();
        (taken.len(), b.w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await)
    };
    common::age_bills(&b.w.pool, b.w.club, 40).await;
    assert_eq!((harbor::billing::daily(&crate::common::program(&b.w.app).await).await, charges().await), (vec![], (0, 0)));
    run(&b, "UPDATE billing.debt_case SET opened_on = opened_on - 3").await;
    // Nothing can be saved, so nothing is asked for in any of the three tries.
    run(&b, "CREATE FUNCTION no() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'the disk is full'; END $$").await;
    run(&b, "CREATE CONSTRAINT TRIGGER no AFTER INSERT ON billing.payment DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION no()").await;
    assert_eq!((harbor::billing::daily(&crate::common::program(&b.w.app).await).await, charges().await), (vec!["debts"], (0, 0)));
    run(&b, "DROP TRIGGER no ON billing.payment").await;

    // The charge is made, and its answer cannot be saved.
    run(&b, "CREATE CONSTRAINT TRIGGER no AFTER UPDATE ON billing.payment DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.state = 'paid') EXECUTE FUNCTION no()").await;
    harbor::billing::daily(&crate::common::program(&b.w.app).await).await;
    assert_eq!(charges().await, (1, 1));
    assert_eq!(harbor::billing::daily(&crate::common::program(&b.w.app).await).await, ["asking again about payments"]);
    assert_eq!(charges().await, (1, 1));
    run(&b, "DROP TRIGGER no ON billing.payment").await;
    assert!(harbor::billing::daily(&crate::common::program(&b.w.app).await).await.is_empty());
    assert_eq!((charges().await, b.w.owes(0).await, b.w.credit(0).await), ((1, 1), 0, 0));
    b.w.sound().await;
}

/// The same when a notice says it first.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_lets_go_of_a_payment_while_a_notice_about_it_waits(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    b.files().remove(&key).await.unwrap();
    b.after(21).await;
    for key in b.files().list("payments/asks").await.unwrap() {
        b.files().remove(&key).await.unwrap();
    }
    let psp = b.fake.taken().remove(0).psp;
    let paid = item("AUTHORISATION", &psp, "", &payment.to_string(), OWED, true, json!({}));
    b.arrives(paid).await;
    assert_eq!(b.let_go(payment).await.status, StatusCode::CONFLICT);
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await), ("paid", 0));
}

/// What a provider says that makes an open charge or refund wrong.
#[derive(Clone, Copy, Debug)]
enum News {
    TakenBack,
    Disputed,
    /// The bank disputes an earlier payment, and staff had asked for this one.
    Questioned,
    /// The same with a report of fraud.
    Reported,
    /// The same, and the regular work had asked for this one.
    ReportedRetry,
    Gone,
}

fn disputed(payment_ref: String) -> About {
    About::Dispute { payment_ref, provider_ref: "DIS1".into(), amount_minor: OWED, state: "open".into(), reason: None, code: None, answer_by: None }
}

fn reported(payment_ref: String) -> About {
    About::Warned { payment_ref, kind: "fraud_report".into(), code: None, answer_by: None }
}

/// Clubs that collect with one key share an account at Stripe, and Stripe tells one address about all of them.
struct OneKey {
    /// The first three share a key, and the last has another one.
    clubs: Vec<World>,
    /// The one that Stripe tells.
    told: Uuid,
    books: Books,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tells {
    Renewed,
    Gone,
    Stored,
    DebitPaid,
    DebitBack,
    RefundFailed,
    Disputed,
    Reported,
}

impl OneKey {
    /// Each club has a member with one payment. That of a bank debit is on its way when `slow`.
    async fn new(pool: PgPool, kind: &str, slow: bool) -> Self {
        let (books, host) = stripe().await;
        books.lock().unwrap().slow = slow;
        let mut clubs = Vec::new();
        for (name, key) in [("a", "shared"), ("b", "shared"), ("c", "shared"), ("d", "another")] {
            let c = club(app(pool.clone()), name, &["good"]).await;
            sqlx::query("UPDATE billing.provider_account SET state = 'off' WHERE club_id = $1").bind(c.club).execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) VALUES ($1, $2, 'stripe', '{card,bank}', $3, $4, 'on')")
                .bind(Uuid::now_v7())
                .bind(c.club)
                .bind(key)
                .bind(json!({ "test_host": host, "test_keys": { "api_key": format!("sk_test_{key}_1") } }))
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("UPDATE billing.payment_method SET provider = 'stripe', kind = $2 WHERE account_id = $1")
                .bind(c.accounts[0])
                .bind(kind)
                .execute(&pool)
                .await
                .unwrap();
            c.done("POST", "/v1/invoices", json!({ "account_id": c.accounts[0], "lines": [{ "description": "Locker", "amount_minor": OWED }] })).await;
            c.done("POST", "/v1/payments", json!({ "account_id": c.accounts[0], "amount_minor": OWED, "how": "stored" })).await;
            assert_eq!(c.text("SELECT state FROM billing.payment WHERE club_id = $1").await, [if slow { "pending" } else { "paid" }]);
            clubs.push(c);
        }
        books.lock().unwrap().slow = false;
        let told = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE provider = 'stripe' AND club_id = $1")
            .bind(clubs[0].club)
            .fetch_one(&pool)
            .await
            .unwrap();
        Self { clubs, told, books }
    }

    /// What Stripe says about the member of this club.
    async fn about(&self, c: &World, tells: Tells) -> About {
        let (payment, payment_ref, token): (Uuid, String, String) = sqlx::query_as(
            "SELECT p.id, p.provider_ref, m.token_ref FROM billing.payment p JOIN billing.payment_method m ON m.id = p.method_id WHERE p.club_id = $1",
        )
        .bind(c.club)
        .fetch_one(&c.pool)
        .await
        .unwrap();
        let until = chrono::NaiveDate::from_ymd_opt(2039, 12, 31);
        let dispute = |state: &str, code: &str| About::Dispute {
            payment_ref: payment_ref.clone(),
            provider_ref: format!("du_{payment_ref}"),
            amount_minor: OWED,
            state: state.into(),
            reason: None,
            code: Some(code.into()),
            answer_by: None,
        };
        match tells {
            Tells::Renewed => About::Renewed { token, label: Some("Visa ending 7777".into()), last_four: Some("7777".into()), expires_on: until },
            Tells::Gone => About::Gone { token, payer: None },
            Tells::Stored => {
                let setup = Uuid::now_v7();
                sqlx::query("INSERT INTO billing.method_setup (id, account_id, provider_account_id, state) SELECT $1, $2, id, 'ready' FROM billing.provider_account WHERE club_id = $3 AND provider = 'stripe'")
                    .bind(setup)
                    .bind(c.accounts[0])
                    .bind(c.club)
                    .execute(&c.pool)
                    .await
                    .unwrap();
                About::Stored {
                    reference: setup,
                    token: format!("pm_{setup}"),
                    payer: None,
                    kind: "card".into(),
                    label: "Visa ending 7777".into(),
                    expires_on: until,
                    same_account: None,
                    at: Some(Utc::now()),
                    current: None,
                }
            }
            Tells::DebitPaid => {
                let outcome = Outcome::Paid { provider_ref: payment_ref.clone(), amount_minor: OWED, currency: "USD".into() };
                About::Charge { reference: Some(payment), provider_ref: payment_ref, outcome }
            }
            Tells::DebitBack => dispute("lost", "debit_not_authorized"),
            Tells::Disputed => dispute("open", "fraudulent"),
            Tells::Reported => About::Warned { payment_ref, kind: "fraud_report".into(), code: Some("made_with_stolen_card".into()), answer_by: None },
            Tells::RefundFailed => {
                let back = json!({ "amount_minor": OWED, "reason": "Moved away" });
                assert_eq!(c.ask("POST", &format!("/v1/payments/{payment}/refunds"), back).await.status, StatusCode::CREATED);
                let (refund, provider_ref): (Uuid, String) =
                    sqlx::query_as("SELECT id, provider_ref FROM billing.refund WHERE payment_id = $1 AND state = 'done'")
                        .bind(payment)
                        .fetch_one(&c.pool)
                        .await
                        .unwrap();
                let outcome = RefundOutcome::Failed { provider_ref: Some(provider_ref.clone()), why: "The account is closed.".into() };
                About::Refund { reference: Some(refund), provider_ref, outcome }
            }
        }
    }

    fn charges(&self) -> usize {
        self.books.lock().unwrap().paid.values().filter(|v| v["of"] == "payment_intents").count()
    }
}

/// How often it shows in the club that this was heard.
fn shows(tells: Tells) -> &'static str {
    match tells {
        Tells::Renewed => {
            "SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.last_four = '7777'"
        }
        Tells::Gone => {
            "SELECT count(*) FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.ended_at IS NOT NULL"
        }
        Tells::Stored => "SELECT count(*) FROM billing.method_setup s JOIN billing.account a ON a.id = s.account_id WHERE a.club_id = $1 AND s.state = 'done'",
        Tells::DebitPaid => "SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state = 'paid'",
        Tells::DebitBack => "SELECT count(*) FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1 AND d.state = 'lost'",
        Tells::Disputed => "SELECT count(*) FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1 AND d.state = 'open'",
        Tells::Reported => {
            "SELECT count(*) FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = $1 AND f.kind = 'fraud_report'"
        }
        Tells::RefundFailed => {
            "SELECT count(*) FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = $1 AND r.state = 'failed'"
        }
    }
}

/// It counts at every club with this key, and at no other. After what stops a card the next run charges nothing there. News
/// about a payment of the club with another key changes nothing in its books, and its card waits until somebody has looked.
async fn is_told_at_one_address(pool: PgPool, tells: Tells) {
    let bank = matches!(tells, Tells::DebitPaid | Tells::DebitBack);
    let one = OneKey::new(pool, if bank { "bank" } else { "card" }, tells == Tells::DebitPaid).await;
    let mut news = Vec::new();
    for (n, c) in one.clubs.iter().enumerate() {
        let about = one.about(c, tells).await;
        news.push(Notice { id: format!("evt_{n}"), kind: "news".into(), about, seen: Default::default() });
    }
    let what = What::Notice { headers: HashMap::new(), body: String::new() };
    let ask = Ask { id: Uuid::now_v7(), provider_account: one.told, provider: "stripe".into(), key_name: "shared".into(), settings: json!({}), what };
    heard(&crate::common::program(&one.clubs[0].app).await, &Heard { ask, said: Answer::Notices(news) }).await.unwrap();

    let stops = matches!(tells, Tells::Gone | Tells::DebitBack | Tells::Disputed | Tells::Reported);
    let mut found = Vec::new();
    for c in &one.clubs {
        let shown = c.number(shows(tells)).await;
        let before = one.charges();
        if stops {
            c.billed().await;
        }
        found.push((shown, one.charges() - before));
    }
    let after = usize::from(tells == Tells::Gone);
    assert_eq!(found, [(1, 0), (1, 0), (1, 0), (0, after)], "{tells:?}: what each club heard, and what its next run charged");
}

macro_rules! one_address {
    ($($name:ident: $tells:ident;)*) => {
        $(#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
        async fn $name(pool: PgPool) {
            is_told_at_one_address(pool, Tells::$tells).await;
        })*
    };
}

one_address! {
    a_renewed_card_is_told_at_one_address: Renewed;
    a_card_that_is_gone_is_told_at_one_address: Gone;
    a_card_stored_on_a_page_is_told_at_one_address: Stored;
    a_bank_debit_that_is_paid_is_told_at_one_address: DebitPaid;
    a_bank_debit_that_comes_back_is_told_at_one_address: DebitBack;
    a_refund_that_fails_is_told_at_one_address: RefundFailed;
    a_dispute_is_told_at_one_address: Disputed;
    a_fraud_report_is_told_at_one_address: Reported;
}

/// Something that waits in the bucket, and the news that it should not move any money.
struct Crossing {
    b: Bucket,
    /// The payment that is listed.
    payment: Uuid,
    key: String,
    /// The answer that holds the news.
    news: Uuid,
    /// How often money had moved before.
    moved: usize,
}

impl Crossing {
    async fn new(pool: PgPool, news: News) -> Self {
        let b = bucket(pool).await;
        let (payment, key, about) = match news {
            News::TakenBack | News::Disputed => {
                let (payment, _, key) = b.refunded().await;
                let state = if matches!(news, News::TakenBack) { "lost" } else { "open" };
                let payment_ref = b.fake.taken().remove(0).psp;
                let about = About::Dispute {
                    payment_ref,
                    provider_ref: "DIS1".into(),
                    amount_minor: OWED,
                    state: state.into(),
                    reason: None,
                    code: None,
                    answer_by: None,
                };
                (payment, key, about)
            }
            News::Questioned | News::Reported | News::ReportedRetry => {
                let (_, key) = b.charge().await;
                b.tell(&key).await;
                b.record().await;
                let payment_ref = b.fake.taken().remove(0).psp;
                let towels = json!({ "account_id": b.w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": 2_000 }] });
                b.w.done("POST", "/v1/invoices", towels).await;
                let made = b.w.done("POST", "/v1/payments", json!({ "account_id": b.w.accounts[0], "amount_minor": 2_000, "how": "stored" })).await;
                if matches!(news, News::ReportedRetry) {
                    run(&b, "UPDATE billing.payment SET cause = 'retry', actor = '{\"kind\": \"harbor\"}' WHERE state = 'sent'").await;
                }
                let about = if matches!(news, News::Questioned) { disputed(payment_ref) } else { reported(payment_ref) };
                (made["id"].as_str().unwrap().parse().unwrap(), b.waiting().await, about)
            }
            News::Gone => {
                let (payment, key) = b.charge().await;
                (payment, key, About::Gone { token: "TOK1".into(), payer: Some("SHOP1".into()) })
            }
        };
        let notice = Notice { id: "NEWS1".into(), kind: "news".into(), about, seen: Default::default() };
        let ask = Ask { what: What::Notice { headers: HashMap::new(), body: String::new() }, ..question(&b, "charge").await };
        let answer = Uuid::now_v7();
        let heard = Heard { ask, said: Answer::Notices(vec![notice]) };
        b.files().put(&format!("payments/answers/{answer}.json"), serde_json::to_vec(&heard).unwrap()).await.unwrap();
        let mut this = Crossing { b, payment, key, news: answer, moved: 0 };
        this.moved = this.moved_now();
        this
    }

    fn moved_now(&self) -> usize {
        self.b.fake.taken().len() + self.b.fake.books.lock().unwrap().refunds.len()
    }

    async fn is_heard(&self) -> bool {
        heard_file(&crate::common::program(&self.b.w.app).await, self.news, None).await.is_ok()
    }

    /// The payment or refund that is on its way is still open.
    async fn is_open(&self) -> bool {
        let sql = "SELECT EXISTS (SELECT 1 FROM billing.payment WHERE state IN ('sent', 'unknown')) OR EXISTS (SELECT 1 FROM billing.refund WHERE state IN ('sent', 'unknown'))";
        sqlx::query_scalar(sql).fetch_one(&self.b.w.pool).await.unwrap()
    }
}

/// Without waiting for the regular work, since the money could leave twice until then.
async fn news_stops_what_waits(pool: PgPool, news: News) {
    let c = Crossing::new(pool, news).await;
    assert!(c.is_heard().await);
    c.b.tell(&c.key).await;
    c.b.record().await;
    // Nobody ever asked for the charge, so it is over. A refund is still looked for.
    let refund = matches!(news, News::TakenBack | News::Disputed);
    assert_eq!((c.moved_now(), c.is_open().await), (c.moved, refund), "{news:?}");
    assert!(refund || c.b.state(c.payment).await == "missed", "{news:?}");
    c.b.w.sound().await;
}

/// The news comes while the provider is asked. The first request got no answer, so the function would ask again.
async fn news_stops_the_next_try(pool: PgPool, news: News) {
    let c = Crossing::new(pool, news).await;
    let (wait, asking) = c.b.while_it_asks(&c.key).await;
    assert!(c.is_heard().await);
    let look = c.b.look(c.payment).await.expect("it is listed at once");
    assert!(look.contains("may still go"), "{news:?}: {look}");
    c.b.fake.books.lock().unwrap().mute = true;
    wait.1.notify_one();
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    c.b.fake.books.lock().unwrap().mute = false;
    asking.await.unwrap();
    c.b.record().await;
    c.b.regular_work(&HashMap::new()).await;
    assert_eq!((c.moved_now(), c.is_open().await), (c.moved, true), "{news:?}");
    c.b.w.sound().await;
}

/// The news comes while the provider is asked, and that request goes through. It counts, and nothing moves after it.
async fn what_went_through_counts_once(pool: PgPool, news: News) {
    let c = Crossing::new(pool, news).await;
    let (wait, asking) = c.b.while_it_asks(&c.key).await;
    assert!(c.is_heard().await);
    wait.1.notify_one();
    asking.await.unwrap();
    c.b.record().await;
    c.b.regular_work(&HashMap::new()).await;
    assert_eq!(c.moved_now(), c.moved + 1, "{news:?}");
    assert!(!matches!(news, News::TakenBack) || c.b.look(c.payment).await.unwrap().contains("still go out"), "{news:?}: it stays listed");
    assert!(matches!(news, News::TakenBack) || c.b.state(c.payment).await == "paid", "{news:?}: it was owed");
    c.b.w.sound().await;
}

/// When nothing can be stopped the news is not recorded, and it is read again.
async fn news_waits_for_its_mark(pool: PgPool, news: News) {
    let c = Crossing::new(pool, news).await;
    c.b.files().put("payments/stopped", Vec::new()).await.unwrap();
    for _ in 0..2 {
        assert!(!c.is_heard().await, "{news:?}");
        assert!(c.b.files().get(&format!("payments/answers/{}.json", c.news)).await.unwrap().is_some(), "it is still there");
        assert_eq!(c.b.w.number("SELECT count(*) FROM billing.provider_notice n JOIN billing.provider_account a ON a.id = n.provider_account_id WHERE a.club_id = $1 AND n.notice_id = 'NEWS1'").await, 0);
    }
    c.b.files().remove("payments/stopped").await.unwrap();
    assert!(c.is_heard().await);
    c.b.tell(&c.key).await;
    assert_eq!(c.moved_now(), c.moved, "{news:?}");
}

macro_rules! crossing {
    ($($name:ident: $how:ident, $news:ident;)*) => {
        $(#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
        async fn $name(pool: PgPool) {
            $how(pool, News::$news).await;
        })*
    };
}

crossing! {
    a_refund_that_waits_stops_when_the_payment_is_taken_back: news_stops_what_waits, TakenBack;
    a_refund_that_waits_stops_when_the_payment_is_disputed: news_stops_what_waits, Disputed;
    a_charge_that_waits_stops_when_the_bank_questions_the_card: news_stops_what_waits, Questioned;
    a_charge_that_waits_stops_when_an_earlier_one_is_reported: news_stops_what_waits, Reported;
    a_try_that_waits_stops_when_an_earlier_one_is_reported: news_stops_what_waits, ReportedRetry;
    a_charge_that_waits_stops_when_the_card_is_gone: news_stops_what_waits, Gone;
    a_refund_is_not_repeated_when_the_payment_is_taken_back: news_stops_the_next_try, TakenBack;
    a_refund_is_not_repeated_when_the_payment_is_disputed: news_stops_the_next_try, Disputed;
    a_charge_is_not_repeated_when_the_bank_questions_the_card: news_stops_the_next_try, Questioned;
    a_charge_is_not_repeated_when_an_earlier_one_is_reported: news_stops_the_next_try, Reported;
    a_try_is_not_repeated_when_an_earlier_one_is_reported: news_stops_the_next_try, ReportedRetry;
    a_charge_is_not_repeated_when_the_card_is_gone: news_stops_the_next_try, Gone;
    a_refund_that_crossed_the_bank_counts_once: what_went_through_counts_once, TakenBack;
    a_charge_that_crossed_a_question_of_the_bank_counts_once: what_went_through_counts_once, Questioned;
    a_charge_that_crossed_the_end_of_the_card_counts_once: what_went_through_counts_once, Gone;
    that_a_payment_was_taken_back_waits_for_its_mark: news_waits_for_its_mark, TakenBack;
    that_the_bank_questions_a_card_waits_for_its_mark: news_waits_for_its_mark, Questioned;
    that_a_card_is_gone_waits_for_its_mark: news_waits_for_its_mark, Gone;
}

/// The news comes while the provider is asked, and no answer ever comes. What happened stays, and once Harbor cannot ask any
/// more staff also read where to look and what to do.
async fn a_person_is_told_how_to_end_it(pool: PgPool, news: News) {
    let c = Crossing::new(pool, news).await;
    let (wait, asking) = c.b.while_it_asks(&c.key).await;
    assert!(c.is_heard().await);
    c.b.fake.books.lock().unwrap().mute = true;
    wait.1.notify_one();
    asking.await.unwrap();
    c.b.record().await;
    let page = async || c.b.w.get(&format!("/v1/payments/{}", c.payment)).await;
    let before = page().await;
    assert!(before["look"].as_str().unwrap().contains("may still go through") && before["to_do"].is_null(), "{before}");
    for look in [before["look"].as_str().unwrap().to_string(), "The provider says it took this once more.".into()] {
        sqlx::query("UPDATE billing.payment SET look = $2 WHERE id = $1").bind(c.payment).bind(&look).execute(&c.b.w.pool).await.unwrap();
        c.b.after(21).await;
        let late = page().await;
        let to_do = late["to_do"].as_str().unwrap();
        assert!(to_do.contains(ACCOUNT) && to_do.contains(&c.payment.to_string()) && to_do.contains("let go of it"), "{to_do}");
        assert_eq!(late["look"], json!(look), "what happened stays");
    }
    let told = "SELECT count(*) FROM platform.outbox_event WHERE type = 'payment.pending_long' AND $1::uuid IS NOT NULL";
    assert_eq!(c.b.w.number(told).await, 1);
    assert_eq!(c.b.let_go(c.payment).await.status, StatusCode::OK);
    let done = page().await;
    assert_eq!((done["state"].as_str(), done["to_do"].is_null(), c.moved_now()), (Some("missed"), true, c.moved));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn how_to_end_a_charge_is_said_after_a_dispute_too(pool: PgPool) {
    a_person_is_told_how_to_end_it(pool, News::Questioned).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn how_to_end_a_charge_is_said_after_the_card_is_gone_too(pool: PgPool) {
    a_person_is_told_how_to_end_it(pool, News::Gone).await;
}

/// Without anybody at work in between, a payment without an answer is on the list and in its number by its age alone.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_without_an_answer_is_listed_by_its_age(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, _) = b.charge().await;
    let listed = async || {
        let list = b.w.get(&format!("/v1/payments?club_id={}&state=look", b.w.club)).await["payments"].as_array().unwrap().len();
        (list, b.w.get(&format!("/v1/billing?club_id={}", b.w.club)).await["look"].as_i64().unwrap())
    };
    assert_eq!(listed().await, (0, 0));
    run(&b, "UPDATE billing.payment SET created_at = created_at - interval '21 hours'").await;
    assert_eq!(listed().await, (1, 1));
    assert!(b.look(payment).await.unwrap().contains("let go of it"));
}

/// Where the cards are, and who asks the provider.
#[derive(Clone, Copy, Debug)]
struct Way {
    stripe: bool,
    /// The server asks the provider itself, without the function outside the network.
    server: bool,
}

/// Staff charge a card, and before the provider has it an earlier payment is questioned. They did not know of that, so the
/// money may not be taken. Once they know, they may charge the card.
async fn staff_could_not_know(pool: PgPool, way: Way, about: fn(String) -> About) {
    let (mut b, books) = if way.stripe { at_stripe(pool, 1).await } else { (bucket(pool).await, Books::default()) };
    let (month, key) = b.charge().await;
    b.tell(&key).await;
    b.record().await;
    let payment_ref: String = sqlx::query_scalar("SELECT provider_ref FROM billing.payment WHERE id = $1").bind(month).fetch_one(&b.w.pool).await.unwrap();
    let taken = |b: &Bucket| if way.stripe { books.lock().unwrap().paid.len() } else { b.fake.taken().len() };
    assert_eq!(taken(&b), 1);
    let towels = json!({ "account_id": b.w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": OWED }] });
    b.w.done("POST", "/v1/invoices", towels).await;
    let lost = |b: &Bucket, yes: bool| {
        books.lock().unwrap().lost = yes;
        b.fake.books.lock().unwrap().mute = yes;
    };
    let pay = json!({ "account_id": b.w.accounts[0], "amount_minor": OWED, "how": "stored", "again": true, "more_than_owed": true });
    if way.server {
        // Long enough to see how the question ends.
        let app = App { work: Work::Here, asking: Asking::answers_within(std::time::Duration::from_secs(60)), ..b.w.app.clone() };
        b.w.desk = with_person(&app, EVERYTHING).await;
        b.w.app = app;
        lost(&b, true);
    }
    let made = b.w.done("POST", "/v1/payments", pay.clone()).await;
    let payment: Uuid = made["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(made["state"], if way.server { "unknown" } else { "sent" });
    let hears = async |b: &Bucket, name: &str| {
        let notice = Notice { id: name.into(), kind: "news".into(), about: about(payment_ref.clone()), seen: Default::default() };
        let ask = Ask { what: What::Notice { headers: HashMap::new(), body: String::new() }, ..question(b, "charge").await };
        heard(&crate::common::program(&b.w.app).await, &Heard { ask, said: Answer::Notices(vec![notice]) }).await.unwrap();
    };
    hears(&b, "NEWS1").await;
    lost(&b, false);
    if !way.server {
        b.tell(&b.waiting().await).await;
        b.record().await;
    }
    for _ in 0..2 {
        b.regular_work(&HashMap::new()).await;
        // The one that was taken is the month, before the news. The charge for the towels never was, and one that never left
        // the bucket is over at once.
        assert_eq!((taken(&b), b.state(payment).await.as_str()), (1, if way.server { "unknown" } else { "missed" }), "{way:?}");
        let theirs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.payment WHERE provider_ref IS NOT NULL").fetch_all(&b.w.pool).await.unwrap();
        assert_eq!(theirs, [month], "{way:?}");
    }

    // A person ends it. After that they know, and the same news told once more is no other news.
    b.after(50).await;
    if b.state(payment).await == "unknown" {
        assert!(b.look(payment).await.unwrap().contains(&payment.to_string()));
        assert_eq!(b.let_go(payment).await.status, StatusCode::OK);
    }
    let made = b.w.done("POST", "/v1/payments", pay).await;
    let meant: Uuid = made["id"].as_str().unwrap().parse().unwrap();
    hears(&b, "NEWS2").await;
    if !way.server {
        // What was still asked about the first one comes as well.
        for key in b.files().list("payments/asks").await.unwrap() {
            b.tell(&key).await;
        }
        b.record().await;
    }
    assert_eq!((taken(&b), b.state(meant).await.as_str()), (2, "paid"), "{way:?}");
}

macro_rules! could_not_know {
    ($($name:ident: $stripe:literal, $server:literal, $about:ident;)*) => {
        $(#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
        async fn $name(pool: PgPool) {
            staff_could_not_know(pool, Way { stripe: $stripe, server: $server }, $about).await;
        })*
    };
}

could_not_know! {
    staff_did_not_know_of_a_dispute_at_adyen: false, true, disputed;
    staff_did_not_know_of_a_dispute_at_adyen_on_aws: false, false, disputed;
    staff_did_not_know_of_a_dispute_at_stripe: true, true, disputed;
    staff_did_not_know_of_a_dispute_at_stripe_on_aws: true, false, disputed;
    staff_did_not_know_of_a_report_at_adyen: false, true, reported;
    staff_did_not_know_of_a_report_at_adyen_on_aws: false, false, reported;
    staff_did_not_know_of_a_report_at_stripe: true, true, reported;
    staff_did_not_know_of_a_report_at_stripe_on_aws: true, false, reported;
}

/// They press the button while the news is being written down, and wait for it without knowing.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_who_press_while_the_news_is_written_did_not_know(pool: PgPool) {
    let b = bucket(pool).await;
    let (_, key) = b.charge().await;
    b.tell(&key).await;
    b.record().await;
    let desk = json!({ "kind": "staff", "id": Uuid::now_v7(), "name": "Rosa" });
    let begins = async |actor: &Value, news: bool| {
        let mut tx = b.w.pool.begin().await.unwrap();
        sqlx::query("SELECT now()").execute(&mut *tx).await.unwrap();
        if news {
            let notice = Notice { id: "NEWS1".into(), kind: "news".into(), about: reported(b.fake.taken().remove(0).psp), seen: Default::default() };
            let ask = Ask { what: What::Notice { headers: HashMap::new(), body: String::new() }, ..question(&b, "charge").await };
            heard(&crate::common::program(&b.w.app).await, &Heard { ask, said: Answer::Notices(vec![notice]) }).await.unwrap();
        }
        let payer = harbor::billing::invoices::hold(&mut tx, b.w.accounts[0]).await.unwrap();
        let want = payments::Want { amount: OWED, invoice: None, run_item: None, cause: "staff", method: None, actor };
        match payments::begin_charge(&b.w.app, &mut tx, &payer, want).await.unwrap() {
            payments::Began::Asked(..) => None,
            payments::Began::No(why) => Some(why),
        }
    };
    assert!(begins(&desk, true).await.unwrap().contains("Somebody has to look"));
    assert_eq!(begins(&desk, false).await, None, "now they know");
    let key = json!({ "kind": "key", "id": Uuid::now_v7(), "name": "Till" });
    assert!(begins(&key, false).await.unwrap().contains("Somebody has to look"), "a key does not know");
}

/// Whatever is not named as something a person does waits for one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_cause_nobody_has_named_is_held_like_the_regular_work(pool: PgPool) {
    let b = bucket(pool).await;
    let (_, key) = b.charge().await;
    b.tell(&key).await;
    b.record().await;
    let why = async |cause: &str| -> Option<String> {
        sqlx::query_scalar("SELECT billing.why_not(account_id, id, $1) FROM billing.payment_method").bind(cause).fetch_one(&b.w.pool).await.unwrap()
    };
    assert_eq!(why("something_new").await, None);
    sqlx::query("INSERT INTO billing.payment_failure (id, payment_id, account_id, method_id, kind, code, cause, next) SELECT $1, id, account_id, method_id, 'inquiry', 'x', 'disputed', 'person' FROM billing.payment")
        .bind(Uuid::now_v7())
        .execute(&b.w.pool)
        .await
        .unwrap();
    for (cause, held) in [("something_new", true), ("run", true), ("retry", true), ("installment", true), ("staff", false), ("desk", false), ("link", false)] {
        assert_eq!(why(cause).await.is_some(), held, "{cause}");
    }
    let sql = "SELECT billing.overtaken(account_id, method_id, cause, actor, clock_timestamp()), billing.overtaken(account_id, method_id, 'something_new', actor, clock_timestamp()),
       billing.overtaken(account_id, method_id, cause, actor, created_at), billing.overtaken(account_id, NULL, cause, actor, created_at) FROM billing.payment";
    let overtaken: (bool, bool, bool, bool) = sqlx::query_as(sql).fetch_one(&b.w.pool).await.unwrap();
    assert_eq!(overtaken, (false, true, true, false));
}

/// What waits for a person and what stops a charge that was asked for before are one question, whatever happened and
/// whatever the charge is for.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_waits_for_a_person_stops_every_charge_asked_for_before(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    for payer in &w.accounts {
        w.done("POST", "/v1/invoices", json!({ "account_id": payer, "lines": [{ "description": "Locker", "amount_minor": OWED }] })).await;
    }
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": OWED, "how": "stored" })).await;
    let cards: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM billing.payment_method ORDER BY account_id = $1 DESC").bind(w.accounts[0]).fetch_all(&w.pool).await.unwrap();
    sqlx::query("INSERT INTO billing.payment_failure (id, payment_id, account_id, method_id, kind, code, cause, next) SELECT $1, id, account_id, method_id, 'declined', 'x', 'x', 'again' FROM billing.payment")
        .bind(Uuid::now_v7())
        .execute(&w.pool)
        .await
        .unwrap();
    let change = "UPDATE billing.payment_failure SET account_id = $1, method_id = $2, kind = $3, code = $4, next = $5,
        lifted_at = CASE WHEN $6 THEN now() END, lifted_by = CASE WHEN $6 THEN '{\"kind\": \"staff\"}'::jsonb END";
    // For a cause that exists and one that does not: whether it waits, whether what a person, a key and Harbor asked for
    // before is stopped, whether what a person asks for now is, and whether that is refused to begin with.
    let asks = "SELECT c.cause, billing.by_a_person(c.cause), billing.waits_for_person($1, $2),
          (SELECT array_agg(billing.overtaken($1, $2, c.cause, jsonb_build_object('kind', k), '-infinity')) FROM unnest(ARRAY['staff', 'key', 'harbor']) k),
          billing.overtaken($1, $2, c.cause, '{\"kind\": \"staff\"}', clock_timestamp()), billing.why_not($1, $2, c.cause) IS NOT DISTINCT FROM 'person'
        FROM unnest(ARRAY['run', 'retry', 'staff', 'installment', 'deposit', 'desk', 'link', 'history', 'something_new']) c (cause)";
    let mut waited = 0;
    for payer in &w.accounts {
        for card in [Some(cards[0]), Some(cards[1]), None] {
            for kind in ["declined", "returned", "inquiry", "fraud_report", "incoming", "dispute"] {
                for (code, next, lifted) in ["let_go", "other"].iter().flat_map(|code| {
                    ["again", "nobodys_fault", "link", "rest", "person", "another", "stop"]
                        .iter()
                        .flat_map(move |next| [false, true].map(|lifted| (*code, *next, lifted)))
                }) {
                    sqlx::query(change).bind(payer).bind(card).bind(kind).bind(code).bind(next).bind(lifted).execute(&w.pool).await.unwrap();
                    let should = next == "person" && !lifted && (card == Some(cards[0]) || (*payer == w.accounts[0] && code == "let_go"));
                    waited += i32::from(should);
                    // Said without the numbers of the card and the account.
                    let (same_card, no_card, same_payer) = (card == Some(cards[0]), card.is_none(), *payer == w.accounts[0]);
                    let all: Vec<(String, bool, bool, Vec<bool>, bool, bool)> =
                        sqlx::query_as(asks).bind(w.accounts[0]).bind(cards[0]).fetch_all(&w.pool).await.unwrap();
                    for (cause, by_a_person, waits, before, now, refused) in all {
                        let row =
                            format!("{cause}, {kind}, {code}, {next}, lifted {lifted}, same card {same_card}, no card {no_card}, same payer {same_payer}");
                        assert_eq!((waits, before), (should, vec![should; 3]), "{row}");
                        assert_eq!((now, refused), (should && !by_a_person, should && !by_a_person), "{row}");
                    }
                }
            }
        }
    }
    assert_eq!(waited, 6 * (2 + 1 + 1 + 2), "both codes on the card, and letting go on any other card or none");
}

/// From the day a move begins the current system charges the club, so what Harbor had asked for before is stopped.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_waits_is_not_sent_once_a_move_begins(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    let lead = with_person(&b.w.app, &["imports.run", "people.read", "settings.manage", "billing.read", "billing.write"]).await;
    let on = common::day() + chrono::Days::new(20);
    let body = json!({ "name": "Tidewater North", "club_id": b.w.club, "source": "old", "size": "small", "switch_on": on, "billing_day": 1, "lead": "Rosa" });
    let made = lead.send("POST", "/v1/moves", Some(body)).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("missed", 0), "nobody ever asked for it");
}

/// Every kind of question that can move money obeys the mark, at the first try and later.
#[tokio::test]
async fn no_question_moves_money_that_was_stopped() {
    let fake = Fake::start().await;
    fake.holds(ACCOUNT, "SHOP1", "TOK1", "1001");
    let files = Files::Folder(tempfile::tempdir().unwrap().keep());
    let now = Utc::now();
    let back = Refund { reference: Uuid::now_v7(), payment_ref: "PSP1".into(), amount_minor: OWED, currency: "USD".into(), asked_at: now };
    let desk = AtDesk { device: "READER1".into(), charge: charge(now) };
    for (of, what) in [
        (None, What::Charge(charge(now))),
        (None, What::ChargeState(charge(now))),
        (Some(back.reference), What::Refund(back.clone())),
        (Some(back.reference), What::RefundState(back)),
        (Some(desk.charge.reference), What::DeskCharge(desk)),
    ] {
        let of = of.unwrap_or_else(|| match &what {
            What::Charge(c) | What::ChargeState(c) => c.reference,
            _ => unreachable!(),
        });
        files.put(&format!("payments/stopped/{of}"), Vec::new()).await.unwrap();
        let ask = adyen(&fake, what).await;
        for _ in 0..2 {
            let (_, said) = told(&files, &ask).await;
            let never_asked = matches!((&ask.what, &said), (What::Charge(_), Answer::Refused { .. }));
            assert!(never_asked || matches!(said, Answer::Unknown { .. } | Answer::Charge(Outcome::NotKnown)), "{said:?}");
        }
    }
    for mark in files.list("payments/asking").await.unwrap() {
        let names = String::from_utf8(files.get(&mark).await.unwrap().unwrap()).unwrap();
        assert!(names.starts_with("payments/answers/"), "only an answer that is not recorded yet leaves a mark: {names}");
    }
    let books = fake.books.lock().unwrap();
    assert_eq!((books.taken.len(), books.refunds.len(), books.terminal.len()), (0, 0, 0));
}

/// The same in a bucket, whose own clock says how old a mark is.
#[cfg(feature = "aws")]
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_is_stopped_in_a_bucket_too(pool: PgPool) {
    let mut b = bucket(pool).await;
    let (files, kept) = s3::start().await;
    let app = App { files, ..b.w.app.clone() };
    let desk = with_person(&app, EVERYTHING).await;
    (b.w.app, b.w.desk) = (app, desk);
    let (payment, key) = b.charge().await;
    b.after(21).await;
    let mark = format!("payments/asking/{payment}/{}", Uuid::now_v7());
    b.files().put(&mark, Vec::new()).await.unwrap();
    kept.lock().unwrap().ago.insert(mark.clone(), 200);
    assert_eq!(b.let_go(payment).await.status, StatusCode::CONFLICT);
    kept.lock().unwrap().ago.insert(mark, 310);
    assert_eq!(b.let_go(payment).await.status, StatusCode::OK);
    b.tell(&key).await;
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.fake.taken().len()), ("missed", 0));
}

thread_local! {
    static LINES: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Keeps the lines of each test apart, as every test has a thread of its own.
struct Lines;

impl std::io::Write for Lines {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        LINES.with_borrow_mut(|l| l.extend(line));
        Ok(line.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The lines that set off the alarm, as the function on AWS writes them.
async fn alarms(app: &App) -> (Vec<&'static str>, Vec<Value>) {
    // One for the whole program: whether a line is written at all is remembered for every thread, and a test that
    // does not listen could have been the first to ask.
    static LISTENS: Once = Once::new();
    LISTENS.call_once(|| {
        tracing_subscriber::fmt().json().without_time().with_writer(|| Lines).init();
        tracing::callsite::rebuild_interest_cache();
    });
    LINES.take();
    let left = harbor::billing::daily(&crate::common::program(app).await).await;
    let all = String::from_utf8(LINES.take()).unwrap();
    let all = all.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
    (left, all.filter(|l| l["fields"]["alarm"].is_string()).collect())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn regular_work_that_stays_undone_sets_off_an_alarm(pool: PgPool) {
    let b = bucket(pool).await;
    let app = App { work: Work::Caller, ..b.w.app.clone() };
    assert_eq!(alarms(&app).await, (vec![], vec![]));

    run(&b, "ALTER TABLE billing.payout_line RENAME TO payout_line_away").await;
    let (left, lines) = alarms(&app).await;
    assert_eq!((left, lines.len()), (vec!["payouts"], 1));
    let said = lines[0]["fields"].as_object().unwrap();
    assert_eq!(said.keys().map(String::as_str).collect::<HashSet<_>>(), HashSet::from(["alarm", "club", "message", "what"]));
    assert_eq!((said["alarm"].as_str(), said["club"].as_str().unwrap().contains(&b.w.club.to_string())), (Some("billing_work"), true));
    run(&b, "ALTER TABLE billing.payout_line_away RENAME TO payout_line").await;

    // What fails once and then works is nobody's trouble.
    run(&b, "CREATE SEQUENCE tries").await;
    run(&b, "GRANT USAGE ON SEQUENCE tries TO harbor_app").await;
    run(&b, "CREATE OR REPLACE FUNCTION platform.may_charge(club uuid, person uuid) RETURNS boolean LANGUAGE sql AS $$ SELECT CASE WHEN nextval('tries') = 1 THEN 1 / (nextval('tries') - 2) = 1 ELSE true END $$").await;
    assert_eq!(alarms(&app).await, (vec![], vec![]));
    let tried: i64 = sqlx::query_scalar("SELECT last_value FROM tries").fetch_one(&b.w.pool).await.unwrap();
    assert!(tried > 2, "it failed once and was tried again");
}

/// A payout of the key that three clubs share: a payment of each, one that nobody knows, a fee without a payment, and a difference.
async fn shared_payout(one: &OneKey, name: &str) -> Payout {
    let mut lines = Vec::new();
    for (n, c) in one.clubs[..3].iter().enumerate() {
        let provider_ref: String =
            sqlx::query_scalar("SELECT provider_ref FROM billing.payment WHERE club_id = $1").bind(c.club).fetch_one(&c.pool).await.unwrap();
        lines.push(a_line(name, n, "payment", Some(provider_ref), OWED, 100 + n as i64));
    }
    lines.push(a_line(name, 3, "payment", Some("pi_later".into()), OWED, 77));
    lines.push(PayoutLine { what: Some("stripe_fee".into()), ..a_line(name, 4, "fee", None, -250, 0) });
    let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum::<i64>() - 9;
    Payout { provider_ref: name.into(), arrived_on: billing_help::month().0, net_minor, currency: "USD".into(), lines }
}

fn a_line(payout: &str, n: usize, kind: &str, provider_ref: Option<String>, gross_minor: i64, fee_minor: i64) -> PayoutLine {
    PayoutLine { line_ref: format!("{payout}_{n}"), kind: kind.into(), what: None, provider_ref, payment_ref: None, gross_minor, fee_minor }
}

async fn pays_out(one: &OneKey, p: &Payout, to: Uuid) {
    let mut tx = one.clubs[0].pool.begin().await.unwrap();
    matching::arrived(&mut tx, to, std::slice::from_ref(p), None).await.unwrap();
    tx.commit().await.unwrap();
}

/// What each club has in the bank by its books. With what waits, the parts always come to the whole.
async fn in_the_bank(one: &OneKey) -> Vec<i64> {
    let pool = &one.clubs[0].pool;
    let off: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM billing.shared_payout s WHERE s.net_minor <> (SELECT coalesce(sum(net_minor), 0) FROM billing.payout WHERE shared_payout_id = s.id)
           + (SELECT coalesce(sum(gross_minor - fee_minor), 0) FROM billing.shared_line WHERE shared_payout_id = s.id AND provider_account_id IS NULL)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let alone: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM billing.payout p WHERE p.net_minor <> (SELECT coalesce(sum(gross_minor - fee_minor), 0) FROM billing.payout_line WHERE payout_id = p.id)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!((off, alone), (0, 0), "every part and every whole is what its lines come to");
    let mut all = Vec::new();
    for c in &one.clubs {
        c.sound().await;
        let bank = c.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'bank'").await;
        let paid_out = c.number("SELECT coalesce(sum(p.net_minor), 0)::bigint FROM billing.payout p JOIN billing.provider_account v ON v.id = p.provider_account_id WHERE v.club_id = $1").await;
        assert_eq!(bank, paid_out);
        all.push(bank);
    }
    all
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payout_of_a_shared_key_is_split_among_its_clubs_to_the_cent(pool: PgPool) {
    let one = OneKey::new(pool, "card", false).await;
    let p = shared_payout(&one, "po_1").await;
    pays_out(&one, &p, one.told).await;
    let own = [OWED - 100, OWED - 101, OWED - 102, 0];
    assert_eq!(in_the_bank(&one).await, own);
    // Every club asks the same key, and hears of the same payout.
    let other: Uuid = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE provider = 'stripe' AND club_id = $1")
        .bind(one.clubs[1].club)
        .fetch_one(&one.clubs[1].pool)
        .await
        .unwrap();
    pays_out(&one, &p, other).await;
    // Another key for that club later on changes nothing about what came before.
    sqlx::query("UPDATE billing.provider_account SET key_name = 'its_own' WHERE id = $1").bind(other).execute(&one.clubs[1].pool).await.unwrap();
    pays_out(&one, &p, other).await;
    assert_eq!(in_the_bank(&one).await, own);
    sqlx::query("UPDATE billing.provider_account SET key_name = 'shared' WHERE id = $1").bind(other).execute(&one.clubs[1].pool).await.unwrap();

    // Whoever may bill everywhere sees the whole, and what waits.
    let (a, c) = (&one.clubs[0], &one.clubs[2]);
    let all = a.get("/v1/billing/shared-payouts").await;
    let whole = &all["payouts"][0];
    assert_eq!(
        (whole["net_minor"].as_i64(), whole["waiting"].as_i64(), whole["waiting_minor"].as_i64()),
        (Some(p.net_minor), Some(3), Some(OWED - 77 - 250 - 9))
    );
    let parts: Vec<(&str, i64)> = whole["parts"].as_array().unwrap().iter().map(|p| (p["club"].as_str().unwrap(), p["net_minor"].as_i64().unwrap())).collect();
    assert_eq!(parts, [("Tidewater a", own[0]), ("Tidewater b", own[1]), ("Tidewater c", own[2])]);
    // Whoever may at one club sees its part, and nothing that says there is more.
    let two = common::Browser::staff(&a.app, "grace@example.com", &[("Finance", Some(vec![a.club, one.clubs[1].club]))]).await;
    let none = two.get("/v1/billing/shared-payouts").await.body;
    assert_eq!(none, json!({ "payouts": [], "fees": [] }));
    let seen = two.get(&format!("/v1/billing/matching?club_id={}", a.club)).await.body;
    assert_eq!((seen["payouts"][0]["net_minor"].as_i64(), seen["problems"].as_array().map(Vec::len)), (Some(own[0]), Some(0)), "{seen}");

    // The payment that nobody knew turns out to be one of the third club, and its line goes there.
    c.done("POST", "/v1/invoices", json!({ "account_id": c.accounts[0], "lines": [{ "description": "Towel", "amount_minor": OWED }] })).await;
    let late = c.done("POST", "/v1/payments", json!({ "account_id": c.accounts[0], "amount_minor": OWED, "how": "stored", "again": true })).await;
    let late: Uuid = late["id"].as_str().unwrap().parse().unwrap();
    sqlx::query("UPDATE billing.payment SET provider_ref = 'pi_later' WHERE id = $1").bind(late).execute(&c.pool).await.unwrap();
    for _ in 0..2 {
        matching::ask_payouts(&common::program(&a.app).await, a.club).await.unwrap();
        assert_eq!(in_the_bank(&one).await, [own[0], own[1], own[2] + OWED - 77, 0]);
    }
    let held = "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code IN ('clearing', 'unmatched')";
    assert_eq!((a.number(held).await, c.number(held).await), (0, 0), "all that was taken has reached the bank");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_line_of_no_club_waits_for_somebody_who_bills_at_all_of_them(pool: PgPool) {
    let one = OneKey::new(pool, "card", false).await;
    let a = &one.clubs[0];
    let first = shared_payout(&one, "po_1").await;
    pays_out(&one, &first, one.told).await;
    let before = in_the_bank(&one).await;
    let lines = a.get("/v1/billing/shared-payouts").await["payouts"][0]["lines"].clone();
    let of = |kind: &str| lines.as_array().unwrap().iter().find(|l| l["kind"] == kind).unwrap().clone();
    let path = |l: &Value| format!("/v1/billing/shared-lines/{}/club", l["id"].as_str().unwrap());
    let (fee, payment) = (of("fee"), of("payment"));
    assert_eq!((&fee["can_repeat"], &payment["can_repeat"]), (&json!(true), &json!(false)));
    let give = |club: Uuid, always: bool| json!({ "club_id": club, "note": "The invoice names it", "from_now_on": always });

    let two = common::Browser::staff(&a.app, "grace@example.com", &[("Finance", Some(vec![a.club, one.clubs[1].club]))]).await;
    assert_eq!(two.post(&path(&fee), give(a.club, false)).await.status, StatusCode::NOT_FOUND);
    let key = common::with_key(&a.app, billing_help::EVERYTHING).await;
    assert_eq!(billing_help::send(&key, "POST", &path(&fee), give(a.club, false), None).await.status, StatusCode::FORBIDDEN);
    for (line, club, always, field) in [(&payment, a.club, true, "from_now_on"), (&fee, one.clubs[3].club, false, "club_id")] {
        let no = a.ask("POST", &path(line), give(club, always)).await;
        assert_eq!((no.status, no.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some(field)));
    }
    assert_eq!(in_the_bank(&one).await, before, "nothing was given to anybody");

    // A choice for the future takes somebody who has just signed in. Saying it for one line does not.
    let signed_in = |ago: &'static str| {
        let pool = a.pool.clone();
        async move { sqlx::query("UPDATE platform.staff_session SET proved_at = now() - $1::interval").bind(ago).execute(&pool).await.unwrap() }
    };
    signed_in("11 minutes").await;
    let no = a.ask("POST", &path(&fee), give(a.club, true)).await;
    assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::FORBIDDEN, Some("prove_again")), "{}", no.body);
    assert_eq!(in_the_bank(&one).await, before);
    let rest = of("other");
    a.done("POST", &path(&rest), give(one.clubs[2].club, false)).await;
    signed_in("0 minutes").await;
    let before = in_the_bank(&one).await;

    // Two at once, and one of them is told.
    let (path_of_fee, both) = (path(&fee), give(a.club, true));
    let (x, y) = tokio::join!(a.ask("POST", &path_of_fee, both.clone()), a.ask("POST", &path_of_fee, both.clone()));
    let mut said = [x.status.as_u16(), y.status.as_u16()];
    said.sort_unstable();
    assert_eq!(said, [200, 409], "{} {}", x.body, y.body);
    assert_eq!(in_the_bank(&one).await, [before[0] - 250, before[1], before[2], 0]);

    // The next such fee follows by itself. A payment that nobody knows still waits.
    let lines = first.lines[3..].to_vec();
    let second = Payout { provider_ref: "po_2".into(), net_minor: OWED - 77 - 250, lines, ..first };
    pays_out(&one, &second, one.told).await;
    assert_eq!(in_the_bank(&one).await, [before[0] - 500, before[1], before[2], 0]);
    let now = a.get("/v1/billing/shared-payouts").await;
    let waits: Vec<i64> = now["payouts"].as_array().unwrap().iter().map(|p| p["waiting"].as_i64().unwrap()).collect();
    assert_eq!((waits, now["fees"][0]["club_id"].as_str()), (vec![1, 1], Some(a.club.to_string().as_str())), "{now}");

    // The choice can be changed and ended, and what is in the books stays.
    let fees = |now: &Value| format!("/v1/billing/shared-fees/{}", now["fees"][0]["id"].as_str().unwrap());
    a.done("POST", &fees(&now), json!({ "club_id": one.clubs[1].club, "note": "They pay for it now" })).await;
    assert_eq!(a.ask("POST", &fees(&now), json!({ "club_id": null, "note": "Pressed too late" })).await.status, StatusCode::CONFLICT);
    let now = a.get("/v1/billing/shared-payouts").await;
    assert_eq!(now["fees"][0]["club_id"], json!(one.clubs[1].club));
    a.done("POST", &fees(&now), json!({ "club_id": null, "note": "Ask us each time" })).await;
    assert_eq!(a.get("/v1/billing/shared-payouts").await["fees"], json!([]));
    assert_eq!(in_the_bank(&one).await, [before[0] - 500, before[1], before[2], 0]);
    let acts = "SELECT action FROM platform.audit_log WHERE action LIKE 'payout_%' AND $1::uuid IS NOT NULL ORDER BY id";
    assert_eq!(a.text(acts).await, ["payout_line.given", "payout_line.given", "payout_fees.chosen", "payout_fees.chosen", "payout_fees.ended"]);

    // The payment that nobody knows goes where somebody says, and is settled there like any other.
    a.done("POST", &path(&payment), give(one.clubs[2].club, false)).await;
    assert_eq!(in_the_bank(&one).await, [before[0] - 500, before[1], before[2] + OWED - 77, 0]);
    let problems = a.get(&format!("/v1/billing/matching?club_id={}", one.clubs[2].club)).await["problems"].clone();
    let mut problems: Vec<&str> = problems.as_array().unwrap().iter().map(|l| l["problem"].as_str().unwrap()).collect();
    problems.sort_unstable();
    assert_eq!(problems, ["sum", "unknown"]);
}

/// Stripe tells one club of a payout while it tells of a payment in it that another club took. Whichever is saved first, the line is
/// in the books of the right club at once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_shared_payout_and_a_notice_in_the_same_moment_find_each_other(pool: PgPool) {
    let one = OneKey::new(pool, "bank", true).await;
    let (a, b) = (&one.clubs[0], &one.clubs[1]);
    sqlx::raw_sql(
        "CREATE FUNCTION public.held() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_advisory_xact_lock(1, 1); RETURN NULL; END $$;
         CREATE TRIGGER held AFTER UPDATE ON billing.provider_notice FOR EACH ROW WHEN (NEW.notice_id = 'first') EXECUTE FUNCTION public.held();
         CREATE CONSTRAINT TRIGGER held AFTER INSERT ON billing.shared_payout DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.provider_ref LIKE '%first') EXECUTE FUNCTION public.held()",
    )
    .execute(&a.pool)
    .await
    .unwrap();
    // The payment is new each time, and the provider's number for it is not known yet in half of them.
    for (n, (payout_first, known)) in [(true, true), (true, false), (false, true), (false, false)].into_iter().enumerate() {
        let name = format!("{n} {}", if payout_first { "first" } else { "second" });
        if n > 0 {
            one.books.lock().unwrap().slow = true;
            b.done("POST", "/v1/invoices", json!({ "account_id": b.accounts[0], "lines": [{ "description": "Towel", "amount_minor": OWED }] })).await;
            b.done("POST", "/v1/payments", json!({ "account_id": b.accounts[0], "amount_minor": OWED, "how": "stored", "again": true })).await;
        }
        let (payment, _, provider_ref) = b.last(0).await;
        let provider_ref = provider_ref.unwrap();
        if !known {
            sqlx::query("UPDATE billing.payment SET provider_ref = NULL WHERE id = $1").bind(payment).execute(&b.pool).await.unwrap();
        }
        let payout = Payout {
            provider_ref: name.clone(),
            arrived_on: billing_help::month().0,
            net_minor: OWED,
            currency: "USD".into(),
            lines: vec![a_line(&name, 0, "payment", Some(provider_ref.clone()), OWED, 0)],
        };
        let outcome = Outcome::Paid { provider_ref: provider_ref.clone(), amount_minor: OWED, currency: "USD".into() };
        let about = About::Charge { reference: Some(payment), provider_ref, outcome };
        let notice = Notice { id: if payout_first { "second".into() } else { "first".into() }, kind: "news".into(), about, seen: Default::default() };
        sqlx::query("DELETE FROM billing.provider_notice").execute(&b.pool).await.unwrap();

        let mut gate = a.pool.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(1, 1)").execute(&mut *gate).await.unwrap();
        let (begun, ended) = (Notify::new(), std::sync::atomic::AtomicUsize::new(0));
        let turn = async |mine: bool| {
            if !mine {
                begun.notified().await
            }
        };
        let over = || ended.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let pays_out = async {
            turn(payout_first).await;
            pays_out(&one, &payout, one.told).await;
            over();
        };
        let tells = async {
            turn(!payout_first).await;
            let what = What::Notice { headers: HashMap::new(), body: String::new() };
            let ask = Ask { id: Uuid::now_v7(), provider_account: one.told, provider: "stripe".into(), key_name: "shared".into(), settings: json!({}), what };
            heard(&crate::common::program(&a.app).await, &Heard { ask, said: Answer::Notices(vec![notice]) }).await.unwrap();
            over();
        };
        let open = async {
            let waits = async |least: i64| {
                for tries in 0.. {
                    let sql = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
                    let now: i64 = sqlx::query_scalar(sql).fetch_one(&a.pool).await.unwrap();
                    if now + ended.load(std::sync::atomic::Ordering::SeqCst) as i64 >= least {
                        break;
                    }
                    assert!(tries < 200, "{name}: neither ended nor waited");
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            };
            waits(1).await;
            assert_eq!(ended.load(std::sync::atomic::Ordering::SeqCst), 0, "{name}: the first was not held, so this shows nothing");
            begun.notify_one();
            waits(2).await;
            gate.commit().await.unwrap();
        };
        tokio::join!(pays_out, tells, open);
        assert_eq!(b.last(0).await.1, "paid", "{name}");
        let left: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM billing.shared_line WHERE provider_account_id IS NULL) + (SELECT count(*) FROM billing.payout_line WHERE problem IS NOT NULL)",
        )
        .fetch_one(&a.pool)
        .await
        .unwrap();
        assert_eq!((left, in_the_bank(&one).await), (0, vec![0, OWED * (n as i64 + 1), 0, 0]), "{name}");
    }
}

/// A payout is being written down, and the answer about a charge has to wait for it, once until the program ends and once
/// for longer than it waits at a time. It is written down afterwards, and the card is not asked again.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_waits_for_a_payout_is_not_lost(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.tell(&key).await;
    let payout = async || {
        let mut tx = b.w.pool.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('payout ' || a.id::text), n) FROM billing.provider_account a, generate_series(0, 1023) n WHERE a.state = 'on'")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx
    };
    let still_open = async || assert!(["sent", "unknown"].contains(&b.state(payment).await.as_str()));
    let first = payout().await;
    let ends = tokio::time::timeout(std::time::Duration::from_secs(2), b.record()).await;
    assert!(ends.is_err(), "it did not wait, so this shows nothing");
    still_open().await;
    first.commit().await.unwrap();
    let second = payout().await;
    let done = async {
        tokio::time::sleep(std::time::Duration::from_secs(12)).await;
        still_open().await;
        second.commit().await.unwrap();
    };
    tokio::join!(b.record(), done);
    for time in ["at once", "a day later"] {
        assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await, b.w.credit(0).await), ("paid", 0, 0), "{time}");
        assert_eq!(b.fake.taken().len(), 1, "{time}");
        assert_eq!(b.w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'payment.paid' AND $1::uuid IS NOT NULL").await, 1, "{time}");
        b.after(24).await;
    }
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_failure_that_holds_nothing_back_is_found_and_said(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.tell(&key).await;
    b.record().await;
    run(&b, "INSERT INTO billing.dispute (id, payment_id, provider_ref, amount_minor, counted_minor, state) SELECT gen_random_uuid(), id, 'DIS1', amount_minor, 0, 'open' FROM billing.payment").await;
    run(&b, "DELETE FROM billing.unread").await;
    let held = async || -> Option<String> {
        sqlx::query_scalar("SELECT billing.why_not(account_id, id, 'run') FROM billing.payment_method").fetch_one(&b.w.pool).await.unwrap()
    };
    assert_eq!(held().await, None);

    let app = App { work: Work::Caller, ..b.w.app.clone() };
    let (left, lines) = alarms(&app).await;
    assert_eq!((left, lines.len()), (vec![], 1));
    assert_eq!((lines[0]["fields"]["alarm"].as_str(), lines[0]["fields"]["payment"].as_str()), (Some("not_held"), Some(payment.to_string().as_str())));
    assert_eq!(held().await.as_deref(), Some("person"));
    assert_eq!(alarms(&app).await, (vec![], vec![]));
    b.w.sound().await;
}

impl Bucket {
    /// A charge that Adyen took, and its answer, which waits in the bucket.
    async fn answered(&self) -> (Uuid, String, String) {
        let (payment, key) = self.charge().await;
        self.tell(&key).await;
        let answer = self.files().list("payments/answers").await.unwrap().remove(0);
        (payment, self.fake.taken().remove(0).psp, answer)
    }

    async fn paid(&self) -> (Uuid, String) {
        let (payment, psp, _) = self.answered().await;
        self.record().await;
        assert_eq!(self.state(payment).await, "paid");
        (payment, psp)
    }

    /// The bucket throws marks away after 15 days.
    async fn without_marks(&self, payment: Uuid) {
        for mark in self.files().list(&format!("payments/asking/{payment}")).await.unwrap() {
            self.files().remove(&mark).await.unwrap();
        }
    }

    async fn no_question_waits(&self) {
        for key in self.files().list("payments/asks").await.unwrap() {
            self.files().remove(&key).await.unwrap();
        }
    }

    async fn charged_again(&self) -> common::Reply {
        self.w.ask("POST", "/v1/payments", json!({ "account_id": self.w.accounts[0], "amount_minor": OWED, "how": "stored" })).await
    }

    async fn disputes(&self) -> Vec<(String, String)> {
        sqlx::query_as("SELECT provider_ref, state FROM billing.dispute ORDER BY id").fetch_all(&self.w.pool).await.unwrap()
    }
}

/// An answer "paid" that could not be written down for weeks, after its mark is gone.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_without_its_mark_holds_its_payment_and_the_next_charge(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, _, answer) = b.answered().await;
    let whole = b.files().get(&answer).await.unwrap().unwrap();
    // Nobody can write it down, since the database does not know the question.
    b.rewrite(&answer, |v| v["ask"]["id"] = json!(Uuid::now_v7())).await;
    b.after(21).await;
    b.without_marks(payment).await;
    b.no_question_waits().await;
    let all_the_same = json!({ "looked_there": true, "reason": "Not in their list of payments", "despite_unread": true });
    let no = b.w.ask("POST", &format!("/v1/payments/{payment}/let-go"), all_the_same).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    assert_ne!(b.state(payment).await, "missed");
    assert!(no.body["detail"].as_str().unwrap().contains("could not write the answer down"), "{}", no.body);

    // It comes back from nowhere after somebody let go.
    let waits = b.files().get(&answer).await.unwrap().unwrap();
    b.files().remove(&answer).await.unwrap();
    b.without_marks(payment).await;
    assert_eq!(b.let_go(payment).await.status, StatusCode::OK);
    b.files().put(&answer, waits).await.unwrap();
    b.without_marks(payment).await;
    let no = b.charged_again().await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("was taken"), "{}", no.body);
    let link = b.w.ask("POST", &format!("/v1/billing/accounts/{}/pay-link", b.w.accounts[0]), json!({ "kind": "card" })).await;
    assert_eq!(link.status, StatusCode::CONFLICT, "{}", link.body);

    b.files().put(&answer, whole).await.unwrap();
    b.record().await;
    assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await, b.fake.taken().len()), ("paid", 0, 1));
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_nobody_can_read_yet_holds_the_payment_it_may_be_about(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    b.after(21).await;
    b.no_question_waits().await;
    let psp = b.fake.taken().remove(0).psp;
    // The key for notices is the wrong one, so no signature fits.
    let wrong = |reference: &str, psp: &str| item("AUTHORISATION", psp, "", reference, OWED, true, json!({ "additionalData": { "hmacSignature": "AAAA" } }));
    let unread = async || b.files().list("notices/unread").await.unwrap();
    b.notice(wrong(&payment.to_string(), &psp)).await;
    let kept = unread().await;
    assert_eq!(kept.len(), 1);
    let all_the_same = json!({ "looked_there": true, "reason": "Not in their list of payments", "despite_unread": true });
    let no = b.w.ask("POST", &format!("/v1/payments/{payment}/let-go"), all_the_same).await;
    assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("notices_wait")), "{}", no.body);
    let why = no.body["detail"].as_str().unwrap();
    assert!(why.contains("can't read some notices") && why.contains("fix the key"), "{why}");

    // Those of others hold nothing up.
    let notice = b.files().get(&kept[0]).await.unwrap().unwrap();
    b.files().remove(&kept[0]).await.unwrap();
    b.notice(wrong(&Uuid::now_v7().to_string(), "OTHER")).await;
    b.notice(wrong("old-system-9", "OTHER2")).await;
    assert_eq!(unread().await.len(), 2);
    let gone = b.let_go(payment).await;
    assert_eq!(gone.status, StatusCode::OK, "{}", gone.body);
    b.files().put(&kept[0], notice).await.unwrap();
    let no = b.charged_again().await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("can't read some notices"), "{}", no.body);
    assert_eq!(b.fake.taken().len(), 1);

    // The key is right, and the notice is read.
    b.files().remove(&kept[0]).await.unwrap();
    b.notice(item("AUTHORISATION", &psp, "", &payment.to_string(), OWED, true, json!({}))).await;
    assert_eq!((b.state(payment).await.as_str(), b.w.owes(0).await, b.fake.taken().len()), ("paid", 0, 1));
    b.w.sound().await;
}

/// Anybody can send a notice that is made up. One that names no payment holds the first press, and a person who has looked goes on.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn notices_that_name_no_payment_hold_only_the_first_press(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    b.after(21).await;
    b.no_question_waits().await;
    b.notice(item("REPORT_AVAILABLE", "made-up", "", "", 0, true, json!({ "additionalData": { "hmacSignature": "AAAA" } }))).await;
    let kept = b.files().list("notices/unread").await.unwrap().remove(0);
    let named = |between: &str, hours: i64| {
        let id = Uuid::new_v7(uuid::Timestamp::from_unix(uuid::NoContext, (Utc::now() - TimeDelta::hours(hours)).timestamp().unsigned_abs(), 0));
        format!("{}/0123456789abcdef-{between}{id}.json", kept.rsplit_once('/').unwrap().0)
    };
    // What came before the payment was asked for says nothing about it, and neither do thousands about other things.
    let bytes = b.files().get(&kept).await.unwrap().unwrap();
    b.files().put(&named("open-", 30), bytes.clone()).await.unwrap();
    b.files().put(&named("", 1), bytes).await.unwrap();
    for n in 0..3_000 {
        let between = if n % 2 == 0 { "other-".to_owned() } else { format!("{}-", Uuid::now_v7()) };
        b.files().put(&named(&between, 1), b"{}".to_vec()).await.unwrap();
    }
    let press = async |despite: bool| {
        let go = json!({ "looked_there": true, "reason": "Not in their list of payments", "despite_unread": despite });
        b.w.ask("POST", &format!("/v1/payments/{payment}/let-go"), go).await
    };
    let asks = |r: &common::Reply| {
        assert_eq!((r.status, r.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("despite_unread")), "{}", r.body);
        let said = r.body["detail"].as_str().unwrap();
        assert!(said.starts_with("2 notices from Adyen came in that Harbor can't read.") && said.contains(&payment.to_string()), "{said}");
    };
    asks(&press(false).await);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&b.w.pool).await.unwrap();
    assert_eq!(press(true).await.status, StatusCode::FORBIDDEN, "signed in too long ago");
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&b.w.pool).await.unwrap();
    assert_eq!(press(true).await.status, StatusCode::OK);

    // The same before they are charged again.
    let link = format!("/v1/billing/accounts/{}/pay-link", b.w.accounts[0]);
    asks(&b.w.ask("POST", &link, json!({ "kind": "card" })).await);
    asks(&b.charged_again().await);
    let key = common::with_key(&b.w.app, EVERYTHING).await;
    for despite in [false, true] {
        let by_key = billing_help::send(&key, "POST", &link, json!({ "kind": "card", "despite_unread": despite }), None).await;
        assert_eq!(by_key.status, StatusCode::FORBIDDEN, "{}", by_key.body);
    }
    // Harbor by itself waits.
    let mut tx = b.w.pool.begin().await.unwrap();
    let payer = harbor::billing::invoices::hold(&mut tx, b.w.accounts[0]).await.unwrap();
    let actor = common::actor();
    let want = payments::Want { amount: OWED, invoice: None, run_item: None, cause: "staff", method: None, actor: &actor };
    let payments::Began::No(why) = payments::begin_charge(&b.w.app, &mut tx, &payer, want).await.unwrap() else { panic!("it waits") };
    assert!(why.contains("can't read some notices"), "{why}");
    tx.rollback().await.unwrap();

    let again = json!({ "account_id": b.w.accounts[0], "amount_minor": OWED, "how": "stored", "despite_unread": true });
    assert_eq!(b.w.ask("POST", "/v1/payments", again).await.status, StatusCode::CREATED);
    let passed: Vec<(Uuid, i64, Option<String>)> =
        sqlx::query_as("SELECT subject_id, (after ->> 'notices')::bigint, actor ->> 'kind' FROM platform.audit_log WHERE action = 'payment.unread_passed'")
            .fetch_all(&b.w.pool)
            .await
            .unwrap();
    assert_eq!(passed, vec![(payment, 2, Some("staff".into())); 2]);
}

impl Bucket {
    /// A payment that the provider took, that nobody heard of, and that somebody let go of.
    async fn gone(&self) -> Uuid {
        let (payment, key) = self.charge().await;
        self.stops_before_it_says(&key).await;
        self.after(21).await;
        self.no_question_waits().await;
        let gone = self.let_go(payment).await;
        assert_eq!(gone.status, StatusCode::OK, "{}", gone.body);
        payment
    }

    async fn account(&self) -> Uuid {
        sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE state = 'on'").fetch_one(&self.w.pool).await.unwrap()
    }

    /// A notice that nobody can read, with what its name says, as it came so long ago. Gives back its file.
    async fn unread(&self, between: &str, reference: &str, ago: TimeDelta) -> String {
        use base64::Engine;
        let id = Uuid::new_v7(uuid::Timestamp::from_unix(uuid::NoContext, (Utc::now() - ago).timestamp().unsigned_abs(), 0));
        let account = self.account().await;
        let body = json!({ "notificationItems": [{ "NotificationRequestItem": item("AUTHORISATION", "UNREAD", "", reference, OWED, true, json!({})) }] });
        let what = What::Notice { headers: HashMap::new(), body: base64::prelude::BASE64_STANDARD.encode(body.to_string()) };
        let ask = Ask { id, provider_account: account, provider: "adyen".into(), key_name: "tidewater".into(), settings: Value::Null, what };
        let file = format!("notices/unread/{account}/tidewater/0123456789abcdef-{between}{id}.json");
        self.files().put(&file, serde_json::to_vec(&ask).unwrap()).await.unwrap();
        file
    }
}

/// Every way to ask for money, while a notice waits that names the payment somebody let go of.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_way_to_ask_for_money_goes_past_a_payment_that_may_have_been_taken(pool: PgPool) {
    use common::Client;
    let b = bucket(pool).await;
    let make = format!("/v1/billing/accounts/{}/pay-link", b.w.accounts[0]);
    let secret = async || {
        let made = b.w.done("POST", &make, json!({ "kind": "card" })).await;
        json!({ "secret": made["url"].as_str().unwrap().split_once('#').unwrap().1 })
    };
    let open = async |secret: &Value| Client::new(&b.w.app).send("POST", "/v1/method-links/open", Some(secret.clone())).await;
    let old_link = secret().await;
    let reader = json!({ "provider_account_id": b.account().await, "device": "V400m-324688179", "name": "Front desk" });
    let reader = b.w.done("POST", &format!("/v1/clubs/{}/terminals", b.w.club), reader).await;
    let at_reader = format!("/v1/terminals/{}/payments", reader["id"].as_str().unwrap());
    let pay = json!({ "account_id": b.w.accounts[0], "amount_minor": OWED, "again": true });
    let payment = b.gone().await;
    let asked = async |who: payments::Who<'_>| {
        let mut tx = b.w.pool.begin().await.unwrap();
        let payer = harbor::billing::invoices::hold(&mut tx, b.w.accounts[0]).await.unwrap();
        let actor = common::actor();
        let want = payments::Want { amount: OWED, invoice: None, run_item: None, cause: "staff", method: None, actor: &actor };
        payments::begin_charge_for(&b.w.app, &mut tx, &payer, want, who).await
    };
    let checks = "The club is checking an earlier payment. Please see the front desk before you pay again.";

    let file = b.unread(&format!("{payment}-"), &payment.to_string(), TimeDelta::minutes(1)).await;
    for (way, no) in [
        ("staff", b.charged_again().await),
        ("a link", b.w.ask("POST", &make, json!({ "kind": "card" })).await),
        ("a card reader", b.w.ask("POST", &at_reader, pay.clone()).await),
    ] {
        assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("notices_wait")), "{way}: {}", no.body);
    }
    let no = open(&old_link).await;
    assert_eq!((no.status, no.body["detail"].as_str()), (StatusCode::CONFLICT, Some(checks)), "a link from before");
    let Ok(payments::Began::No(why)) = asked(payments::Who::Harbor).await else { panic!("Harbor waits") };
    assert!(why.contains("can't read some notices"), "{why}");
    let Err(no) = asked(payments::Who::Payer { since: None }).await else { panic!("the member waits") };
    assert_eq!(no.to_string(), checks);
    let Err(no) = asked(payments::Who::Desk).await else { panic!("the front desk waits") };
    assert!(!no.to_string().contains("notice"), "{no}");
    assert_eq!(b.w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, 1);

    // One that names no payment asks whoever can look. Whoever made a link has looked, and the payer goes on with it.
    b.files().remove(&file).await.unwrap();
    b.unread("open-", "", TimeDelta::minutes(5)).await;
    let no = b.w.ask("POST", &at_reader, pay).await;
    assert_eq!((no.status, no.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("despite_unread")), "{}", no.body);
    let made = b.w.done("POST", &make, json!({ "kind": "card", "despite_unread": true })).await;
    let new_link = json!({ "secret": made["url"].as_str().unwrap().split_once('#').unwrap().1 });
    let later = b.unread("open-", "", TimeDelta::seconds(-5)).await;
    assert_eq!(open(&new_link).await.body["detail"], checks, "that one came after the link was made");
    b.files().remove(&later).await.unwrap();
    let page = open(&new_link).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
}

/// A new way to ask for money comes onto this list, and into the test above.
#[test]
fn every_way_to_ask_for_money_goes_through_one_place() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut folders, mut saves, mut ways) = (vec![src.clone()], Vec::new(), Vec::new());
    while let Some(folder) = folders.pop() {
        for file in std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()) {
            if file.is_dir() {
                folders.push(file);
                continue;
            }
            if file.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let (text, name) = (std::fs::read_to_string(&file).unwrap(), file.strip_prefix(&src).unwrap().to_str().unwrap().replace('\\', "/"));
            for insert in text.split("INSERT INTO billing.payment (").skip(1) {
                if insert.split(".bind(").next().unwrap().contains("'sent'") {
                    saves.push(name.clone());
                }
            }
            for way in ["save_new_payment(", "begin_charge_for(", "begin_charge("] {
                if text.contains(way) {
                    ways.push(format!("{name} {way}"));
                }
            }
        }
    }
    ways.sort();
    assert_eq!(saves, ["billing/payments.rs"], "a payment that a provider is asked for is saved by save_new_payment only");
    let known = [
        "billing/debts.rs begin_charge(",
        "billing/debts.rs begin_charge_for(",
        "billing/demo/story.rs begin_charge(",
        "billing/failures.rs begin_charge_for(",
        "billing/pay_links.rs save_new_payment(",
        "billing/payments.rs begin_charge_for(",
        "billing/payments.rs save_new_payment(",
        "billing/runs.rs begin_charge(",
        "billing/terminals.rs save_new_payment(",
        "hosted/member/bills.rs begin_charge_for(",
    ];
    assert_eq!(ways, known);
}

/// Somebody let go of two, and the older one may be the one that was paid.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_payment_it_could_be_is_shown_with_its_amount(pool: PgPool) {
    let b = bucket(pool).await;
    let both = [b.gone().await, b.gone().await];
    b.unread("open-", "", TimeDelta::minutes(1)).await;
    let no = b.charged_again().await;
    let said = no.body["detail"].as_str().unwrap();
    assert!(said.contains("one of these 2 payments") && both.iter().all(|p| said.contains(&format!("$50.00 at Adyen, {p}"))), "{said}");
    let again = json!({ "account_id": b.w.accounts[0], "amount_minor": OWED, "how": "stored", "despite_unread": true });
    assert_eq!(b.w.ask("POST", "/v1/payments", again).await.status, StatusCode::CREATED);
    let mut passed: Vec<Uuid> =
        sqlx::query_scalar("SELECT subject_id FROM platform.audit_log WHERE action = 'payment.unread_passed'").fetch_all(&b.w.pool).await.unwrap();
    passed.sort();
    assert_eq!(passed, both);
}

impl Bucket {
    /// The notice about a payment that somebody let go of, which came while the key for notices was wrong, more than an hour ago.
    async fn came_with_the_wrong_key(&self, payment: Uuid) {
        let wrong = HashMap::from([("pretend".into(), Keys { api_key: "test-key".into(), notice_secret: "0".repeat(64), ..Keys::default() })]);
        tell(self.files(), &wrong, &self.came(payment).await).await.unwrap();
        self.no_question_waits().await;
        self.record().await;
        assert_eq!(self.files().list("notices/unread").await.unwrap().len(), 1);
        let Files::Folder(root) = self.files() else { unreachable!() };
        let looked = std::fs::File::options().write(true).open(root.join(format!("notices/keys/{}", self.account().await))).unwrap();
        looked.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3_600)).unwrap();
    }

    /// Adyen says that it was paid. Gives back the file that waits for the function.
    async fn came(&self, payment: Uuid) -> String {
        use tower::ServiceExt;
        let psp = self.fake.books.lock().unwrap().taken[0].psp.clone();
        let item = item("AUTHORISATION", &psp, "", &payment.to_string(), OWED, true, json!({}));
        let body = json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": item }] }).to_string();
        let r = axum::http::Request::post(format!("/v1/payments/notices/{}", self.account().await)).body(axum::body::Body::from(body)).unwrap();
        assert!(harbor::app::router(common::program(&self.w.app).await).oneshot(r).await.unwrap().status().is_success());
        self.files().list("payments/asks").await.unwrap().into_iter().find(|k| k.contains("/notice-")).unwrap()
    }

    async fn a_round_goes_by(&self) {
        common::program(&self.w.app).await.run(Job::Follow, None).await.unwrap();
    }

    async fn paid_once(&self, payment: Uuid) {
        assert_eq!(self.state(payment).await, "paid");
        assert!(self.files().list("notices/unread").await.unwrap().is_empty());
        assert_eq!(self.w.number("SELECT sum(taken_minor)::bigint FROM billing.payment WHERE club_id = $1").await, OWED);
        assert_eq!(self.w.owes(0).await, 0);
        self.w.sound().await;
        // The next bill can be charged, and nobody has to see the front desk.
        self.w.done("POST", "/v1/invoices", json!({ "account_id": self.w.accounts[0], "lines": [{ "description": "Towels", "amount_minor": OWED }] })).await;
        let pay = json!({ "account_id": self.w.accounts[0], "amount_minor": OWED, "how": "stored", "again": true });
        let next = self.w.ask("POST", "/v1/payments", pay).await;
        assert_eq!(next.status, StatusCode::CREATED, "{}", next.body);
    }
}

/// Somebody enters the right key on a quiet day. Nobody else pays and no other notice comes.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_right_key_alone_is_enough_to_read_what_waits(pool: PgPool) {
    let b = bucket(pool).await;
    let payment = b.gone().await;
    b.came_with_the_wrong_key(payment).await;
    assert_eq!(b.charged_again().await.status, StatusCode::CONFLICT);
    b.a_round_goes_by().await;
    // The function reads what there is, and what goes back because of it.
    for _ in 0..2 {
        for key in b.files().list("payments/asks").await.unwrap() {
            b.tell(&key).await;
        }
    }
    b.record().await;
    b.paid_once(payment).await;
}

/// The provider sends it once more in the moment in which the regular work has it read again.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_that_is_read_twice_at_once_is_booked_once(pool: PgPool) {
    let b = bucket(pool).await;
    let payment = b.gone().await;
    b.came_with_the_wrong_key(payment).await;
    b.came(payment).await;
    b.a_round_goes_by().await;
    for _ in 0..3 {
        // The bucket can announce each of them twice as well.
        let all = b.files().list("payments/asks").await.unwrap();
        futures_util::future::join_all(all.iter().chain(&all).map(|key| b.tell(key))).await;
    }
    assert!(b.files().list("payments/answers").await.unwrap().len() > 1, "both were read");
    tokio::join!(b.record(), b.record());
    b.paid_once(payment).await;
}

/// Nobody can name a payment before there is one, so a clock that is wrong hides nothing.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_that_names_the_payment_counts_whatever_the_clock_says(pool: PgPool) {
    let b = bucket(pool).await;
    let payment = b.gone().await;
    for between in [format!("{payment}-"), "open-".into()] {
        let file = b.unread(&between, &payment.to_string(), TimeDelta::hours(40)).await;
        assert_eq!(b.charged_again().await.status, StatusCode::CONFLICT, "{between}");
        b.files().remove(&file).await.unwrap();
    }
}

/// When a notice came is told by the clock of the database, like when a payment was saved.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn when_a_notice_came_is_told_by_the_database(pool: PgPool) {
    let b = bucket(pool).await;
    sqlx::raw_sql("CREATE SCHEMA ahead; CREATE FUNCTION ahead.clock_timestamp() RETURNS timestamptz LANGUAGE sql AS 'SELECT pg_catalog.clock_timestamp() + make_interval(hours => 3)'")
        .execute(&b.w.pool)
        .await
        .unwrap();
    let ahead = sqlx::postgres::PgPoolOptions::new()
        .after_connect(|c, _| Box::pin(async move { sqlx::query("SET search_path = ahead, public, pg_catalog").execute(c).await.map(|_| ()) }))
        .connect_with((*b.w.pool.connect_options()).clone())
        .await
        .unwrap();
    let app = App { pool: ahead, ..b.w.app.clone() };
    let b = Bucket { w: World { app, ..b.w }, fake: b.fake };
    // Straight to the router, since the usual way opens connections of its own.
    use tower::ServiceExt;
    let forged = item("AUTHORISATION", "P1", "", "", OWED, true, json!({ "additionalData": { "hmacSignature": "AAAA" } }));
    let body = json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": forged }] }).to_string();
    let r = axum::http::Request::post(format!("/v1/payments/notices/{}", b.account().await)).body(axum::body::Body::from(body)).unwrap();
    assert!(harbor::app::router(b.w.app.clone()).oneshot(r).await.unwrap().status().is_success());
    for key in b.files().list("payments/asks").await.unwrap() {
        b.tell(&key).await;
    }
    let kept = b.files().list("notices/unread").await.unwrap().remove(0);
    let id: Uuid = kept[kept.len() - 41..kept.len() - 5].parse().unwrap();
    let came = i64::try_from(id.get_timestamp().unwrap().to_unix().0).unwrap();
    assert!(came > (Utc::now() + TimeDelta::hours(2)).timestamp(), "{came}");
}

/// Reading takes too long, and what was read by then names the payment.
#[cfg(unix)]
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_that_was_read_in_time_counts_when_the_others_take_too_long(pool: PgPool) {
    let b = bucket(pool).await;
    let payment = b.gone().await;
    b.unread("open-", &payment.to_string(), TimeDelta::minutes(1)).await;
    // A pipe that nobody writes to is read for ever.
    let Files::Folder(root) = b.files() else { unreachable!() };
    let slow = root.join(b.unread("open-", "", TimeDelta::minutes(2)).await);
    std::fs::remove_file(&slow).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(&slow).status().unwrap().success());
    let no = b.charged_again().await;
    std::fs::File::options().write(true).read(true).open(&slow).unwrap();
    assert_eq!((no.status, no.body["type"].as_str()), (StatusCode::CONFLICT, Some("notices_wait")), "{}", no.body);
}

/// With no more room Harbor keeps no other notice, so made up ones about other things could hide a real one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn notices_that_take_all_the_room_hold_the_first_press(pool: PgPool) {
    use futures_util::StreamExt;
    let b = bucket(pool).await;
    let (payment, key) = b.charge().await;
    b.stops_before_it_says(&key).await;
    b.after(21).await;
    b.no_question_waits().await;
    let account: Uuid = sqlx::query_scalar("SELECT provider_account_id FROM billing.payment WHERE id = $1").bind(payment).fetch_one(&b.w.pool).await.unwrap();
    let fill = async |many: usize| {
        let files = b.files();
        let puts = (0..many).map(|_| format!("notices/unread/{account}/tidewater/0123456789abcdef-other-{}.json", Uuid::now_v7()));
        futures_util::stream::iter(puts).for_each_concurrent(64, |k| async move { files.put(&k, b"{}".to_vec()).await.unwrap() }).await;
    };
    let press = async |despite: bool| {
        let go = json!({ "looked_there": true, "reason": "Not in their list of payments", "despite_unread": despite });
        b.w.ask("POST", &format!("/v1/payments/{payment}/let-go"), go).await
    };
    fill(20_000).await;
    let no = press(false).await;
    assert_eq!((no.status, no.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("despite_unread")), "{}", no.body);
    assert_eq!(press(true).await.status, StatusCode::OK);

    // A link that is made now cannot say what came after it, because nothing is kept any more.
    let link = format!("/v1/billing/accounts/{}/pay-link", b.w.accounts[0]);
    let made = b.w.done("POST", &link, json!({ "kind": "card", "despite_unread": true })).await;
    let secret = json!({ "secret": made["url"].as_str().unwrap().split_once('#').unwrap().1 });
    let no = common::Client::new(&b.w.app).send("POST", "/v1/method-links/open", Some(secret)).await;
    assert_eq!((no.status, no.body["detail"].as_str()), (StatusCode::CONFLICT, Some(payments::CLUB_CHECKS)));
}

/// How a dispute ended is told by the provider's clock, not by what is read last.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_old_lost_after_a_newer_came_back_changes_nothing(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, psp) = b.paid().await;
    let said = |event: &str, hours: i64, status: &str| {
        let more = json!({ "eventDate": (Utc::now() - TimeDelta::hours(hours)).to_rfc3339(), "additionalData": { "disputeStatus": status } });
        item(event, "DIS1", &psp, &payment.to_string(), OWED, true, more)
    };
    b.notice(said("CHARGEBACK_REVERSED", 2, "Pending")).await;
    b.notice(said("CHARGEBACK", 9, "Lost")).await;
    assert_eq!(b.disputes().await, [("DIS1".to_string(), "won".to_string())]);
    assert_eq!((b.w.owes(0).await, b.look(payment).await), (0, None), "the club has the money");
    b.w.sound().await;
    // The bank objects after that, and the money leaves a second time.
    b.notice(said("PREARBITRATION_LOST", 1, "Lost")).await;
    assert_eq!((b.disputes().await.len(), b.w.owes(0).await), (2, OWED));
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_and_a_won_without_a_time_are_for_a_person(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, psp) = b.paid().await;
    for (event, status) in [("CHARGEBACK_REVERSED", "Pending"), ("CHARGEBACK", "Lost")] {
        let more = json!({ "eventDate": "", "additionalData": { "disputeStatus": status } });
        b.notice(item(event, "DIS1", &psp, &payment.to_string(), OWED, true, more)).await;
    }
    assert_eq!(b.w.owes(0).await, OWED, "as it was read");
    let look = b.look(payment).await.unwrap();
    assert!(look.contains("can't tell which of the two came last"), "{look}");
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_old_not_collected_after_a_newer_collected_changes_nothing(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, psp) = b.paid().await;
    let said = |event: &str, name: &str, hours: i64| {
        item(event, name, &psp, &payment.to_string(), OWED, true, json!({ "eventDate": (Utc::now() - TimeDelta::hours(hours)).to_rfc3339() }))
    };
    b.notice(said("CAPTURE", "C1", 2)).await;
    b.notice(said("CAPTURE_FAILED", "C2", 9)).await;
    assert_eq!((b.disputes().await, b.look(payment).await), (vec![], None));
    // It was collected, and the money went back after that.
    b.notice(said("SETTLED_REVERSED", "C3", 1)).await;
    assert_eq!(b.disputes().await, [(format!("capture:{psp}"), "open".to_string())]);
    // The one that had collected it before comes late too.
    b.notice(said("CAPTURE", "C4", 3)).await;
    assert_eq!(b.disputes().await, [(format!("capture:{psp}"), "open".to_string())]);
    b.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_not_collected_of_the_same_moment_is_for_a_person(pool: PgPool) {
    let b = bucket(pool).await;
    let (payment, psp) = b.paid().await;
    let same = json!({ "eventDate": "2027-01-04T10:00:00.123456789+01:00" });
    b.notice(item("CAPTURE", "C1", &psp, &payment.to_string(), OWED, true, same.clone())).await;
    b.notice(item("CAPTURE_FAILED", "C2", &psp, &payment.to_string(), OWED, true, same)).await;
    assert_eq!(b.disputes().await.len(), 1);
    let look = b.look(payment).await.unwrap();
    assert!(look.contains("can't tell which of the two came last"), "{look}");
}

/// The provider turned a charge down for its key. The answer is saved only after somebody mended the key and tested it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refusal_from_before_the_key_worked_stops_nobody(pool: PgPool) {
    let b = bucket(pool).await;
    let (_, key) = b.charge().await;
    b.keys_are_refused(&key).await;
    b.tell(&key).await;
    let late = b.files().list("payments/answers").await.unwrap().remove(0);
    let waits = b.files().get(&late).await.unwrap().unwrap();
    b.files().remove(&late).await.unwrap();
    let provider: Uuid = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE state = 'on'").fetch_one(&b.w.pool).await.unwrap();
    b.w.done("POST", &format!("/v1/billing/provider-accounts/{provider}/test"), json!({})).await;
    let test = b.waiting().await;
    b.tell(&test).await;
    b.record().await;
    assert_eq!(b.w.number("SELECT count(*) FROM billing.provider_ask WHERE answer = 'works' AND $1::uuid IS NOT NULL").await, 1);
    b.files().put(&late, waits).await.unwrap();
    b.record().await;
    assert_eq!(b.w.number("SELECT count(*) FROM billing.provider_refusal WHERE $1::uuid IS NOT NULL").await, 0);

    // The next one that is turned down counts.
    let (_, key) = b.charge().await;
    b.keys_are_refused(&key).await;
    b.tell(&key).await;
    b.record().await;
    assert_eq!(b.w.number("SELECT count(*) FROM billing.provider_refusal WHERE ended_at IS NULL AND $1::uuid IS NOT NULL").await, 1);
}

/// Asking Adyen once more gives the same list, so waiting helps nobody.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_nobody_can_tell_from_another_is_said_at_once(pool: PgPool) {
    let b = bucket(pool).await;
    b.fake.holds(ACCOUNT, "SHOP1", "TOK2", "1002");
    let setup = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.method_setup (id, account_id, provider_account_id, state) SELECT $1, $2, id, 'ready' FROM billing.provider_account WHERE state = 'on'")
        .bind(setup)
        .bind(b.w.accounts[0])
        .execute(&b.w.pool)
        .await
        .unwrap();
    b.notice(item("AUTHORISATION", "CARD1", "", &setup.to_string(), 0, true, json!({ "additionalData": { "shopperReference": "SHOP1" } }))).await;
    assert!(b.files().list("payments/asks").await.unwrap().is_empty());
    let news = b.w.get(&format!("/v1/billing/notices?club_id={}", b.w.club)).await;
    assert_eq!((news[0]["why"].as_str(), news[0]["payer_ref"].as_str()), (Some("which_card"), Some("SHOP1")), "{news}");
    assert_eq!(b.w.text("SELECT state FROM billing.method_setup WHERE $1::uuid IS NOT NULL").await, ["failed"]);
}
