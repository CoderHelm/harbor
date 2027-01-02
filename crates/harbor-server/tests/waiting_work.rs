//! Work with a payment provider that was given up goes back by itself, and billing says why it waits.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use adyen_help::{ACCOUNT, Fake, NOTICE_KEY, item};
use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, paid, send, world};
use chrono::{TimeDelta, Utc};
use common::{app, with_key, with_person};
use harbor::app::{App, Job, Work};
use harbor::billing::payments::{Heard, name_anew, tell_announced};
use harbor::billing::provider::{About, Answer, Ask, Keys, Notice, PayPage, Payout, What};
use harbor::files::Files;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::{NoContext, Timestamp, Uuid};

/// A club on AWS, where work waits in the bucket.
async fn queued(pool: PgPool) -> World {
    let w = world(app(pool), &["good"]).await;
    let app = App { work: Work::Queue, ..w.app.clone() };
    let desk = with_person(&app, EVERYTHING).await;
    World { app, desk, ..w }
}

fn id(ago: TimeDelta) -> Uuid {
    Uuid::new_v7(Timestamp::from_unix(NoContext, (Utc::now() - ago).timestamp().unsigned_abs(), 0))
}

/// As if a file had been stored so long ago.
fn stored(files: &Files, key: &str, ago: TimeDelta) {
    let Files::Folder(root) = files else { unreachable!() };
    std::fs::File::options().write(true).open(root.join(key)).unwrap().set_modified(SystemTime::now() - ago.to_std().unwrap()).unwrap();
}

/// Whether somebody stored it in the last minute, which is what the bucket announces.
async fn announced(files: &Files, key: &str) -> bool {
    files.stored_at(key).await.unwrap().is_some_and(|at| Utc::now() - at < TimeDelta::minutes(1))
}

async fn account(w: &World) -> Uuid {
    sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE club_id = $1 AND state = 'on'").bind(w.club).fetch_one(&w.pool).await.unwrap()
}

async fn question(w: &World, what: What, made: TimeDelta, last: TimeDelta) -> String {
    let ask = Ask { id: id(made), provider_account: account(w).await, provider: "stripe".into(), key_name: "tidewater".into(), settings: json!({}), what };
    let key = format!("payments/asks/notice-{}-{}.json", ask.provider_account, ask.id);
    w.app.files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
    stored(&w.app.files, &key, last);
    key
}

fn a_notice() -> What {
    What::Notice { headers: HashMap::new(), body: String::new() }
}

/// An answer that nobody could write down, and the job for it.
async fn answer(w: &World, said: Answer, made: TimeDelta) -> (String, String) {
    let account = account(w).await;
    let ask = Ask { id: id(made), provider_account: account, provider: "demo".into(), key_name: String::new(), settings: json!({}), what: a_notice() };
    let of = id(made);
    let (job, file) = (format!("jobs/heard-{account}-{of}.json"), format!("payments/answers/{of}.json"));
    w.app.files.put(&file, serde_json::to_vec(&Heard { ask, said }).unwrap()).await.unwrap();
    w.app.files.put(&job, serde_json::to_vec(&Job::Heard(of)).unwrap()).await.unwrap();
    for key in [&job, &file] {
        stored(&w.app.files, key, made);
    }
    (job, file)
}

/// Somebody presses "Try now" at this moment.
fn press(club: Uuid) -> Job {
    Job::TryAgain { club, pressed: Utc::now() }
}

async fn lines(w: &World) -> Vec<Value> {
    w.get(&format!("/v1/billing?club_id={}", w.club)).await["waiting_work"].as_array().unwrap().clone()
}

#[sqlx::test]
async fn work_that_was_given_up_goes_back_soon_and_then_less_often(pool: PgPool) {
    let w = queued(pool).await;
    let hours = TimeDelta::hours;
    let mut all = Vec::new();
    // Made so long ago, and stored last so long ago.
    for (made, last, goes) in [
        (TimeDelta::minutes(30), TimeDelta::minutes(30), false),
        (TimeDelta::minutes(50), TimeDelta::minutes(50), true),
        (TimeDelta::minutes(90), TimeDelta::minutes(40), false),
        (TimeDelta::minutes(110), TimeDelta::minutes(65), true),
        (hours(6), hours(2), false),
        (hours(6), hours(4), true),
        (hours(48), hours(5), false),
        (hours(48), hours(7), true),
        // The bucket would have thrown it away tomorrow. Now it stays as long as a new one.
        (hours(14 * 24), hours(7), true),
    ] {
        all.push((question(&w, a_notice(), made, last).await, goes));
    }
    w.app.run(Job::Follow, None).await.unwrap();
    for (key, goes) in &all {
        assert_eq!(announced(&w.app.files, key).await, *goes, "{key}");
    }
    let said = lines(&w).await;
    assert_eq!(said.len(), 1, "one line for one reason: {said:?}");
    assert_eq!((&said[0]["cause"], &said[0]["pieces"]), (&json!("unread"), &json!(8)));
    // What was done meanwhile is not there any more, and the line goes with it.
    for (key, _) in &all {
        w.app.files.remove(key).await.unwrap();
    }
    w.app.run(Job::Follow, None).await.unwrap();
    assert!(lines(&w).await.is_empty());
    assert!(w.app.files.list("payments/asks").await.unwrap().is_empty(), "a file that is gone stays gone");
}

#[sqlx::test]
async fn an_answer_nobody_could_write_down_is_written_in_the_end_and_once(pool: PgPool) {
    let w = queued(pool).await;
    let said = Answer::Notices(vec![Notice { id: "late-1".into(), kind: "payment".into(), about: paid(Uuid::now_v7(), 5_000), seen: Default::default() }]);
    let (job, file) = answer(&w, said, TimeDelta::hours(30)).await;
    let broken = answer(&w, Answer::Notices(vec![]), TimeDelta::hours(30)).await;
    w.app.files.put(&broken.1, b"not an answer".to_vec()).await.unwrap();
    w.app.run(Job::Follow, None).await.unwrap();
    assert!(announced(&w.app.files, &job).await && announced(&w.app.files, &file).await, "one that cannot be read holds up no other");
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["cause"], &said[0]["pieces"]), (1, &json!("unwritten"), &json!(2)));
    let trouble = harbor::watch::overdue(&w.app).await.unwrap();
    assert!(trouble.contains(&("work_waits", 2)), "somebody hears of it after a day: {trouble:?}");
    // The bucket announces it twice.
    for _ in 0..2 {
        let of: Uuid = job.trim_end_matches(".json").rsplit_once(&format!("{}-", account(&w).await)).unwrap().1.parse().unwrap();
        w.app.run(Job::Heard(of), None).await.unwrap();
    }
    assert_eq!(w.number("SELECT count(*) FROM billing.provider_notice WHERE notice_id = 'late-1'").await, 1);
}

#[sqlx::test]
async fn the_rest_of_a_long_payout_report_goes_back_like_any_answer(pool: PgPool) {
    let w = queued(pool).await;
    let ask = Ask {
        id: id(TimeDelta::hours(2)),
        provider_account: account(&w).await,
        provider: "demo".into(),
        key_name: String::new(),
        settings: json!({}),
        what: What::Payouts { since: Utc::now().date_naive(), until: Utc::now().date_naive() },
    };
    let payout = Payout { provider_ref: "po-1".into(), arrived_on: Utc::now().date_naive(), net_minor: 0, currency: "USD".into(), lines: vec![] };
    let answer = id(TimeDelta::hours(2));
    let file = format!("payments/answers/{answer}.json");
    let heard = Heard { ask, said: Answer::Payouts(vec![payout]) };
    w.app.files.put(&file, serde_json::to_vec(&heard).unwrap()).await.unwrap();
    // There is no time for it, so another job is to go on. That one is given up.
    w.app.run(Job::Heard(answer), Some(Duration::from_secs(1))).await.unwrap();
    let rest = w.app.files.list("jobs").await.unwrap().remove(0);
    let old = format!("{}{}.json", &rest[..rest.len() - 41], id(TimeDelta::hours(2)));
    let bytes = w.app.files.get(&rest).await.unwrap().unwrap();
    w.app.files.remove(&rest).await.unwrap();
    w.app.files.put(&old, bytes).await.unwrap();
    for key in [&old, &file] {
        stored(&w.app.files, key, TimeDelta::hours(2));
    }
    w.app.run(Job::Follow, None).await.unwrap();
    assert!(announced(&w.app.files, &old).await && announced(&w.app.files, &file).await);
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["cause"], &said[0]["pieces"]), (1, &json!("unwritten"), &json!(1)), "{said:?}");
}

#[sqlx::test]
async fn thousands_of_files_go_back_the_oldest_first_and_are_counted_when_there_is_no_time(pool: PgPool) {
    let w = queued(pool).await;
    let mut all = Vec::new();
    for minutes in 0..4_000 {
        all.push(question(&w, a_notice(), TimeDelta::hours(30) + TimeDelta::minutes(minutes), TimeDelta::hours(7)).await);
    }
    all.reverse();
    w.app.run(Job::Follow, Some(Duration::ZERO)).await.unwrap();
    assert!(!announced(&w.app.files, &all[0]).await);
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["pieces"]), (1, &json!(4_000)), "what there was no time for is counted");
    w.app.run(Job::Follow, Some(Duration::from_millis(150))).await.unwrap();
    let mut went = Vec::new();
    for key in &all {
        went.push(announced(&w.app.files, key).await);
    }
    assert!(went.is_sorted_by(|before, after| before >= after), "a newer one went back before an older one");
    w.app.run(Job::Follow, None).await.unwrap();
    for key in &all {
        assert!(announced(&w.app.files, key).await, "{key}");
    }
    assert_eq!(lines(&w).await[0]["pieces"], json!(4_000));
    // Whoever presses without time for it goes on in another job.
    for key in &all[..20] {
        stored(&w.app.files, key, TimeDelta::hours(1));
    }
    w.app.run(press(w.club), Some(Duration::ZERO)).await.unwrap();
    let jobs = w.app.files.list("jobs").await.unwrap();
    let next: Job = serde_json::from_slice(&w.app.files.get(jobs.last().unwrap()).await.unwrap().unwrap()).unwrap();
    assert!(matches!(next, Job::TryAgain { club, .. } if club == w.club));
    w.app.run(next, None).await.unwrap();
    assert!(announced(&w.app.files, &all[0]).await);
}

/// Payment work goes back from its files, and exports and price increases from their rows. The queue brings back both.
#[sqlx::test]
async fn an_export_and_an_answer_that_were_put_aside_are_each_taken_up_by_one(pool: PgPool) {
    let w = queued(pool).await;
    let who = with_person(&w.app, &["export.read", "settings.manage"]).await;
    let jobs = async || {
        let mut all = Vec::new();
        for key in w.app.files.list("jobs").await.unwrap() {
            all.push((serde_json::from_slice::<Job>(&w.app.files.get(&key).await.unwrap().unwrap()).unwrap(), key));
        }
        all
    };
    let exports = async || jobs().await.into_iter().filter(|(job, _)| matches!(job, Job::Export(_))).collect::<Vec<_>>();
    let made = send(&who, "POST", "/v1/exports", json!({}), None).await;
    assert_eq!(made.status, StatusCode::ACCEPTED, "{}", made.body);
    let export: Uuid = made.body["id"].as_str().unwrap().parse().unwrap();
    let (late, first) = exports().await.remove(0);
    stored(&w.app.files, &first, TimeDelta::hours(6));
    sqlx::query("UPDATE platform.export SET created_at = now() - interval '6 hours'").execute(&w.pool).await.unwrap();
    let (heard, _) = answer(&w, Answer::Notices(vec![]), TimeDelta::hours(6)).await;

    w.app.run(Job::Follow, None).await.unwrap();
    assert!(announced(&w.app.files, &heard).await && !announced(&w.app.files, &first).await, "the file of an export is not payment work");
    assert_eq!(jobs().await.iter().filter(|(job, _)| matches!(job, Job::Heard(_))).count(), 1, "the answer has no second job");
    assert_eq!(exports().await.len(), 2, "its row begins it again once");
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["pieces"]), (1, &json!(1)), "{said:?}");
    w.app.run(Job::Follow, None).await.unwrap();
    assert_eq!(exports().await.len(), 2, "not again a moment later");

    // The queue brings the first one back at the same moment.
    let program = App { work: Work::Queue, ..common::program(&w.app).await };
    let (one, two) = tokio::join!(program.run(late, None), program.run(late, None));
    one.and(two).unwrap();
    let state = async || -> (String, bool, i64) {
        sqlx::query_as("SELECT state, file_removed_at IS NULL, (SELECT count(*) FROM platform.job_try) FROM platform.export WHERE id = $1")
            .bind(export)
            .fetch_one(&w.pool)
            .await
            .unwrap()
    };
    assert_eq!(state().await, ("done".into(), true, 0));
    // Days later the copy is gone, and a job that comes back then does not write it again.
    let copy = format!("exports/{export}.zip");
    w.app.files.remove(&copy).await.unwrap();
    program.run(late, None).await.unwrap();
    assert!(w.app.files.get(&copy).await.unwrap().is_none());

    // One that was given up waits for a person, whatever the queue brings back.
    sqlx::query("UPDATE platform.export SET state = 'writing'").execute(&w.pool).await.unwrap();
    sqlx::query("INSERT INTO platform.job_try (kind, job_id, tries, given_up_at, reason) VALUES ('export', $1, 3, now(), 'Three times')")
        .bind(export)
        .execute(&w.pool)
        .await
        .unwrap();
    program.run(late, None).await.unwrap();
    assert_eq!((state().await.0.as_str(), w.app.files.get(&copy).await.unwrap().is_none()), ("writing", true));
}

#[sqlx::test]
async fn what_nobody_could_read_for_a_month_ends(pool: PgPool) {
    let w = queued(pool).await;
    let body = json!({ "type": "charge.dispute.created", "data": { "object": { "id": "du_1", "payment_intent": "pi_1", "name": "Ada Moss" } } }).to_string();
    let what = What::Notice { headers: HashMap::new(), body: base64::Engine::encode(&base64::prelude::BASE64_STANDARD, body) };
    let old = question(&w, what, TimeDelta::days(31), TimeDelta::hours(7)).await;
    let (job, file) = answer(&w, Answer::Notices(vec![]), TimeDelta::days(31)).await;
    let not_yet = question(&w, a_notice(), TimeDelta::days(29), TimeDelta::hours(7)).await;
    w.app.run(Job::Follow, None).await.unwrap();
    for gone in [&old, &job, &file] {
        assert!(w.app.files.get(gone).await.unwrap().is_none(), "{gone}");
    }
    assert!(announced(&w.app.files, &not_yet).await);
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["pieces"]), (1, &json!(1)), "{said:?}");
    // A person sees what it was about, and nobody's name.
    w.app.run(Job::Follow, None).await.unwrap();
    let news = w.get(&format!("/v1/billing/notices?club_id={}", w.club)).await;
    let mut news: Vec<_> =
        news.as_array().unwrap().iter().map(|n| (n["why"].as_str().unwrap(), n["kind"].as_str().unwrap(), n["provider_ref"].as_str())).collect();
    news.sort();
    assert_eq!(news, [("dropped", "charge.dispute.created", Some("pi_1")), ("dropped", "notice", None)]);
    assert!(w.text("SELECT n::text FROM billing.provider_notice n").await.iter().all(|n| !n.contains("Ada")));
}

#[sqlx::test]
async fn whoever_runs_the_billing_or_sets_it_up_tests_the_key_and_nobody_else(pool: PgPool) {
    let w = queued(pool).await;
    let path = format!("/v1/billing/provider-accounts/{}/test", account(&w).await);
    for (may, status) in [
        (vec!["settings.manage"], StatusCode::OK),
        (vec!["billing.write", "billing.read"], StatusCode::OK),
        (vec!["billing.read"], StatusCode::FORBIDDEN),
        (vec!["billing.write"], StatusCode::FORBIDDEN),
    ] {
        let who = with_person(&w.app, &may).await;
        let asked = send(&who, "POST", &path, json!({}), None).await;
        assert_eq!(asked.status, status, "{may:?}: {}", asked.body);
        if status == StatusCode::OK {
            let test = format!("/v1/billing/provider-tests/{}", asked.body["id"].as_str().unwrap());
            assert_eq!(who.get(&test).await.status, 200, "{may:?}");
        }
    }
    let key = with_key(&w.app, &["billing.read", "billing.write"]).await;
    assert_eq!(send(&key, "POST", &path, json!({}), None).await.status, StatusCode::FORBIDDEN);
}

#[sqlx::test]
async fn a_page_for_a_card_that_never_came_ends_and_says_so(pool: PgPool) {
    let w = queued(pool).await;
    for (minutes, state) in [(50, "asked"), (70, "failed")] {
        let setup = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO billing.method_setup (id, account_id, provider_account_id, created_at) VALUES ($1, $2, $3, now() - make_interval(mins => $4))",
        )
        .bind(setup)
        .bind(w.accounts[0])
        .bind(account(&w).await)
        .bind(minutes)
        .execute(&w.pool)
        .await
        .unwrap();
        w.app.run(Job::Tidy, None).await.unwrap();
        let now = w.get(&format!("/v1/billing/setups/{setup}")).await;
        assert_eq!(now["state"], state, "{now}");
        assert_eq!(now["failure"].is_string(), state == "failed", "{now}");
    }
}

#[sqlx::test]
async fn nobody_hears_of_work_that_waits_for_less_than_a_day(pool: PgPool) {
    let w = queued(pool).await;
    question(&w, a_notice(), TimeDelta::hours(20), TimeDelta::hours(1)).await;
    w.app.run(Job::Follow, None).await.unwrap();
    assert_eq!(lines(&w).await.len(), 1);
    assert!(!harbor::watch::overdue(&w.app).await.unwrap().iter().any(|t| t.0 == "work_waits"));
}

#[sqlx::test]
async fn notices_that_do_not_fit_the_key_are_one_line_until_one_fits(pool: PgPool) {
    let w = queued(pool).await;
    let account = account(&w).await;
    for minutes in 1..=30 {
        let key = format!("notices/unread/{account}/tidewater/0123456789abcdef-{}.json", id(TimeDelta::minutes(minutes)));
        w.app.files.put(&key, b"{}".to_vec()).await.unwrap();
    }
    w.app.run(Job::Follow, None).await.unwrap();
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["cause"], &said[0]["pieces"], &said[0]["next_at"]), (1, &json!("signature"), &json!(30), &Value::Null));
    let told = async || harbor::watch::overdue(&w.app).await.unwrap().into_iter().find(|t| t.0 == "work_waits");
    assert_eq!(told().await, None);
    let key = format!("notices/unread/{account}/tidewater/0123456789abcdef-{}.json", id(TimeDelta::hours(25)));
    w.app.files.put(&key, b"{}".to_vec()).await.unwrap();
    w.app.run(Job::Follow, None).await.unwrap();
    assert_eq!(told().await, Some(("work_waits", 31)), "nothing fits for a day, so somebody gets an email");
    // One that fits says that the key is right, and what does not fit was made up.
    sqlx::query("INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome) VALUES ($1, 'good', 'x', 'done')")
        .bind(account)
        .execute(&w.pool)
        .await
        .unwrap();
    w.app.run(Job::Follow, None).await.unwrap();
    assert!(lines(&w).await.is_empty() && told().await.is_none());
    // So many that Harbor keeps no more is said even then, since a real one could be among those that came later.
    let Files::Folder(root) = &w.app.files else { unreachable!() };
    let folder = root.join(format!("notices/unread/{account}/tidewater"));
    for _ in 0..19_969 {
        std::fs::write(folder.join(format!("0123456789abcdef-{}.json", id(TimeDelta::days(2)))), b"{}").unwrap();
    }
    w.app.run(Job::Follow, None).await.unwrap();
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["cause"], &said[0]["pieces"]), (1, &json!("full"), &json!(20_000)));
    assert!(harbor::watch::overdue(&w.app).await.unwrap().contains(&("work_waits", 20_000)));
}

#[sqlx::test]
async fn try_now_sends_the_work_of_the_club_back_from_however_many_places(pool: PgPool) {
    let w = queued(pool).await;
    let key = question(&w, a_notice(), TimeDelta::hours(30), TimeDelta::hours(2)).await;
    let path = format!("/v1/clubs/{}/billing/try-now", w.club);
    let sees = with_person(&w.app, &["billing.read"]).await;
    assert_eq!(send(&sees, "POST", &path, json!({}), None).await.status, StatusCode::FORBIDDEN);
    let pressed = futures_util::future::join_all((0..10).map(|_| w.ask("POST", &path, json!({})))).await;
    assert!(pressed.iter().all(|r| r.status == StatusCode::OK), "{:?}", pressed[0].body);
    assert!(!announced(&w.app.files, &key).await);
    futures_util::future::join_all((0..10).map(|_| w.app.run(press(w.club), None))).await.into_iter().for_each(|r| r.unwrap());
    assert!(announced(&w.app.files, &key).await);
    assert_eq!(w.app.files.list("payments/asks").await.unwrap(), [key]);
    // Nothing of another club moves.
    let other = question(&w, a_notice(), TimeDelta::hours(30), TimeDelta::hours(2)).await;
    w.app.run(press(Uuid::now_v7()), None).await.unwrap();
    assert!(!announced(&w.app.files, &other).await);
}

#[sqlx::test]
async fn a_question_about_money_is_never_sent_back_and_an_old_one_asks_for_nothing(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let fake = Fake::start().await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payment_method SET provider = 'adyen', token_ref = 'TOK1', payer_ref = 'SHOP1'").execute(&w.pool).await.unwrap();
    fake.holds(ACCOUNT, "SHOP1", "TOK1", "1001");
    fake.switch_on(&w.pool, w.club, ACCOUNT, &["card", "bank"]).await;
    let app = App { work: Work::Queue, ..w.app.clone() };
    let desk = with_person(&app, EVERYTHING).await;
    let w = World { app, desk, ..w };
    w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[0], "lines": [{ "description": "Locker", "amount_minor": 5_000 }] })).await;
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[0], "amount_minor": 5_000, "how": "stored" })).await;
    let files = &w.app.files;
    let first = files.list("payments/asks").await.unwrap().remove(0);
    let mut ask: Ask = serde_json::from_slice(&files.get(&first).await.unwrap().unwrap()).unwrap();
    files.remove(&first).await.unwrap();
    // The queue brings it back after five hours, and somebody let go of the payment meanwhile.
    let What::Charge(charge) = ask.what.clone() else { panic!("a charge was asked for") };
    let minute = || tokio::time::Instant::now() + Duration::from_secs(60);
    ask.id = id(TimeDelta::hours(5));
    let late = format!("payments/asks/{}.json", ask.id);
    files.put(&late, serde_json::to_vec(&ask).unwrap()).await.unwrap();
    files.put(&format!("payments/stopped/{}", charge.reference), Vec::new()).await.unwrap();
    tell_announced(files, &HashMap::new(), &late, minute()).await.unwrap();
    assert!(files.get(&late).await.unwrap().is_none() && fake.taken().is_empty(), "what was let go stays let go");
    for answer in files.list("payments/answers").await.unwrap() {
        files.remove(&answer).await.unwrap();
    }
    assert!(!files.store_again(&late).await.unwrap() && files.get(&late).await.unwrap().is_none(), "a file that is gone does not come back");
    let page = PayPage {
        reference: Uuid::now_v7(),
        amount_minor: 5_000,
        currency: "USD".into(),
        country: "US".into(),
        kind: "card".into(),
        return_url: "https://club.example/paid".into(),
        opened_at: Utc::now() - TimeDelta::hours(21),
        page_ref: None,
    };
    for what in [What::PayPage(page), What::Cancel(charge)] {
        let ask = Ask { id: id(TimeDelta::hours(21)), what, ..ask.clone() };
        let key = format!("payments/asks/{}.json", ask.id);
        files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
        tell_announced(files, &HashMap::new(), &key, minute()).await.unwrap();
        assert!(files.get(&key).await.unwrap().is_none() && files.list("payments/answers").await.unwrap().is_empty());
    }
    ask.id = id(TimeDelta::hours(21));
    let old = format!("payments/asks/{}.json", ask.id);
    files.put(&old, serde_json::to_vec(&ask).unwrap()).await.unwrap();
    stored(files, &old, TimeDelta::hours(7));
    w.app.run(Job::Follow, None).await.unwrap();
    w.app.run(press(w.club), None).await.unwrap();
    assert!(!announced(files, &old).await && lines(&w).await.is_empty());
    // The queue itself brings it back late, although it was stored a moment ago.
    files.put(&old, serde_json::to_vec(&ask).unwrap()).await.unwrap();
    tell_announced(files, &HashMap::new(), &old, minute()).await.unwrap();
    assert!(files.get(&old).await.unwrap().is_none() && files.list("payments/answers").await.unwrap().is_empty());
    assert!(fake.taken().is_empty());
}

#[sqlx::test]
async fn a_notice_is_read_however_late_the_queue_brings_it(pool: PgPool) {
    let w = queued(pool).await;
    let key = question(&w, a_notice(), TimeDelta::days(16), TimeDelta::hours(7)).await;
    let keys = HashMap::from([("tidewater".to_owned(), serde_json::from_value(json!({ "api_key": "sk_test_1", "notice_secret": "whsec_1" })).unwrap())]);
    tell_announced(&w.app.files, &keys, &key, tokio::time::Instant::now() + Duration::from_secs(60)).await.unwrap();
    assert_eq!(w.app.files.list("notices/unread").await.unwrap().len(), 1, "it does not fit, and is kept");
}

#[sqlx::test]
async fn a_server_of_its_own_has_nothing_to_send_back(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let here = App { work: Work::Here, ..w.app.clone() };
    here.run(Job::Follow, None).await.unwrap();
    here.run(press(w.club), None).await.unwrap();
    let said = w.ask("POST", &format!("/v1/clubs/{}/billing/try-now", w.club), json!({})).await;
    assert_eq!((said.status, said.body), (StatusCode::OK, json!([])));
}

#[sqlx::test]
async fn a_key_that_is_refused_is_the_first_line(pool: PgPool) {
    let w = queued(pool).await;
    question(&w, a_notice(), TimeDelta::hours(3), TimeDelta::hours(1)).await;
    sqlx::query("INSERT INTO billing.provider_refusal (id, provider_account_id, said) VALUES ($1, $2, 'Invalid API Key')")
        .bind(Uuid::now_v7())
        .bind(account(&w).await)
        .execute(&w.pool)
        .await
        .unwrap();
    w.app.run(Job::Follow, None).await.unwrap();
    let causes: Vec<Value> = lines(&w).await.iter().map(|l| l["cause"].clone()).collect();
    assert_eq!(causes, [json!("refused"), json!("unread")]);
    let settings = w.get(&format!("/v1/clubs/{}/billing", w.club)).await;
    assert_eq!(settings["waiting_work"].as_array().unwrap().len(), 2);
}

/// The signature is right, so Harbor knows that the notice is real, whatever becomes of the question about it.
#[sqlx::test]
async fn a_notice_whose_details_were_refused_waits_until_either_key_is_mended_and_is_read_once(pool: PgPool) {
    use base64::Engine;
    let w = queued(pool).await;
    let fake = Fake::start().await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    let account = fake.switch_on(&w.pool, w.club, ACCOUNT, &["card"]).await;
    fake.holds(ACCOUNT, "SHOP1", "TOK1", "1001");
    fake.books.lock().unwrap().report = format!(
        "Company Account,Merchant Account,Psp Reference,Merchant Reference,Payment Method,Record Date,Dispute Currency,Dispute Amount,Record Type,Dispute PSP Reference,Dispute Reason,CB Reason Code,NoF Reason Code,Payment Currency\nTidewater,{ACCOUNT},PAY1,,visa,2030-05-06 04:00:00,USD,129.00,Chargeback,DIS1,Not known,10.4,,USD\n"
    );
    let settings = json!({ "merchant_account": ACCOUNT, "environment": "test", "per_second": 10_000, "test_host": fake.host });
    let keys = |api: &str, report: &str, notice: &str| {
        HashMap::from([("tidewater".to_owned(), Keys { api_key: api.into(), report_key: report.into(), notice_secret: notice.into(), ..Keys::default() })])
    };
    let report = "dispute_report_2030_05_06.csv";
    let url = format!("{}/reports/download/MerchantAccount/{ACCOUNT}/{report}", fake.host);
    let disputes = item("REPORT_AVAILABLE", report, "", "", 0, true, json!({ "reason": url }));
    let card = item("AUTHORISATION", "CARD1", "", &Uuid::now_v7().to_string(), 0, true, json!({ "additionalData": { "shopperReference": "SHOP1" } }));
    let files = &w.app.files;
    let came = async |item: &Value| {
        let body = json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": item }] }).to_string();
        let what = What::Notice { headers: HashMap::new(), body: base64::prelude::BASE64_STANDARD.encode(body) };
        let ask = Ask {
            id: id(TimeDelta::days(3)),
            provider_account: account,
            provider: "adyen".into(),
            key_name: "tidewater".into(),
            settings: settings.clone(),
            what,
        };
        let key = format!("payments/asks/notice-{account}-{}.json", ask.id);
        files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
        key
    };
    let tell = async |keys: &HashMap<String, Keys>, key: &str| tell_announced(files, keys, key, tokio::time::Instant::now() + Duration::from_secs(60)).await;
    let read = async || {
        let mut all = Vec::new();
        for answer in files.list("payments/answers").await.unwrap() {
            let h: Heard = serde_json::from_slice(&files.get(&answer).await.unwrap().unwrap()).unwrap();
            let Answer::Notices(news) = h.said else { panic!("{:?}", h.said) };
            all.extend(news.into_iter().map(|n| n.kind));
            files.remove(&answer).await.unwrap();
        }
        all.sort();
        all
    };

    let (first, second) = (came(&disputes).await, came(&card).await);
    let wrong = keys("old-key", "", NOTICE_KEY);
    for key in [&first, &second] {
        assert!(tell(&wrong, key).await.is_err(), "nobody could read it, so it is not done");
        stored(files, key, TimeDelta::hours(1));
    }
    assert!(files.list("notices/unread").await.unwrap().is_empty(), "its signature is right");
    w.app.run(Job::Follow, None).await.unwrap();
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["cause"], &said[0]["pieces"]), (1, &json!("unread"), &json!(2)), "{said:?}");
    assert!(harbor::watch::overdue(&w.app).await.unwrap().contains(&("work_waits", 2)));

    // Any question that is answered with the right key finds out that it is another one.
    let plain = item("CHARGEBACK", "DIS9", "PAY9", "", 12_900, true, json!({}));
    assert!(tell(&wrong, &came(&plain).await).await.is_ok());
    for key in [&first, &second] {
        stored(files, key, TimeDelta::hours(1));
    }
    assert!(tell(&wrong, &came(&plain).await).await.is_ok());
    assert!(!announced(files, &first).await, "the same wrong key is no reason to try again");
    let right = keys("test-key", "", NOTICE_KEY);
    assert!(tell(&right, &came(&plain).await).await.is_ok());
    assert_eq!(read().await, ["CHARGEBACK", "CHARGEBACK", "CHARGEBACK"]);
    for key in [&first, &second] {
        assert!(announced(files, key).await, "it goes back as soon as the key is another one");
        tell(&right, key).await.unwrap();
        tell(&right, key).await.unwrap();
    }
    assert_eq!(read().await, ["AUTHORISATION", "DISPUTE_REPORT"], "each is read once");

    // The key for reports alone can be the wrong one.
    let reports = came(&disputes).await;
    assert!(tell(&keys("test-key", "old-key", NOTICE_KEY), &reports).await.is_err());
    stored(files, &reports, TimeDelta::hours(1));
    assert!(tell(&right, &came(&plain).await).await.is_ok());
    assert!(announced(files, &reports).await);
    tell(&right, &reports).await.unwrap();
    assert_eq!(read().await, ["CHARGEBACK", "DISPUTE_REPORT"]);

    // One that is tried with a new key says nothing about the others.
    let older = came(&disputes).await;
    assert!(tell(&wrong, &older).await.is_err());
    assert!(tell(&wrong, &came(&plain).await).await.is_ok());
    let newer = came(&disputes).await;
    assert!(tell(&keys("test-key", "old-key", NOTICE_KEY), &newer).await.is_err());
    stored(files, &older, TimeDelta::hours(1));
    assert!(tell(&keys("test-key", "old-key", NOTICE_KEY), &came(&plain).await).await.is_ok());
    assert!(announced(files, &older).await, "it was not tried with this key");
    for key in [&older, &newer] {
        tell(&right, key).await.unwrap();
    }
    assert_eq!(read().await, ["CHARGEBACK", "CHARGEBACK", "DISPUTE_REPORT", "DISPUTE_REPORT"]);

    // One whose signature is wrong is kept apart, as before.
    tell(&keys("test-key", "", &"0".repeat(64)), &came(&plain).await).await.unwrap();
    assert_eq!(files.list("notices/unread").await.unwrap().len(), 1);
}

#[sqlx::test]
async fn a_notice_with_the_name_the_release_before_gave_it_waits_like_a_new_one(pool: PgPool) {
    let w = queued(pool).await;
    let new = question(&w, a_notice(), TimeDelta::hours(30), TimeDelta::hours(2)).await;
    let files = &w.app.files;
    let bytes = files.get(&new).await.unwrap().unwrap();
    let ask: Ask = serde_json::from_slice(&bytes).unwrap();
    let old = format!("payments/asks/{}.json", ask.id);
    files.put(&old, bytes).await.unwrap();
    files.remove(&new).await.unwrap();
    tell_announced(files, &HashMap::new(), &old, tokio::time::Instant::now() + Duration::from_secs(60)).await.unwrap();
    assert_eq!(files.list("payments/asks").await.unwrap(), std::slice::from_ref(&new), "the same notice under the name that says whose it is");
    stored(files, &new, TimeDelta::hours(1));
    w.app.run(Job::Follow, None).await.unwrap();
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["cause"], &said[0]["pieces"]), (1, &json!("unread"), &json!(1)));
    assert!(harbor::watch::overdue(&w.app).await.unwrap().contains(&("work_waits", 1)));
}

/// Disputes and returned debits come for months after a club changed its provider.
#[sqlx::test]
async fn the_work_of_an_account_that_is_switched_off_is_said_and_sent_back_like_any(pool: PgPool) {
    let w = queued(pool).await;
    let notice = question(&w, a_notice(), TimeDelta::hours(30), TimeDelta::hours(7)).await;
    let (job, _) = answer(&w, Answer::Notices(vec![]), TimeDelta::hours(30)).await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&w.pool).await.unwrap();
    w.app.run(Job::Follow, None).await.unwrap();
    assert!(announced(&w.app.files, &notice).await && announced(&w.app.files, &job).await);
    let said = lines(&w).await;
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said.iter().all(|l| l["text"].as_str().unwrap().contains("(switched off)")), "{said:?}");
    assert!(harbor::watch::overdue(&w.app).await.unwrap().contains(&("work_waits", 2)));
}

#[sqlx::test]
async fn one_press_sends_each_file_back_once_and_ends(pool: PgPool) {
    let w = queued(pool).await;
    let first = question(&w, a_notice(), TimeDelta::hours(30), TimeDelta::hours(1)).await;
    let pressed = Utc::now() - TimeDelta::minutes(20);
    // It went back with this press ten minutes ago, and the provider is still down.
    stored(&w.app.files, &first, TimeDelta::minutes(10));
    let other = question(&w, a_notice(), TimeDelta::hours(30), TimeDelta::hours(1)).await;
    let job = Job::TryAgain { club: w.club, pressed };
    w.app.run(job, None).await.unwrap();
    assert!(!announced(&w.app.files, &first).await && announced(&w.app.files, &other).await);
    // One that never gets through ends as well.
    w.app.run(Job::TryAgain { club: w.club, pressed: Utc::now() - TimeDelta::hours(1) }, Some(Duration::ZERO)).await.unwrap();
    assert!(w.app.files.list("jobs").await.unwrap().is_empty(), "nothing goes on");
}

#[sqlx::test]
async fn an_answer_with_the_name_the_release_before_gave_it_is_named_anew(pool: PgPool) {
    let w = queued(pool).await;
    let files = &w.app.files;
    let (new, file) = answer(&w, Answer::Notices(vec![]), TimeDelta::hours(30)).await;
    let of: Uuid = file.trim_start_matches("payments/answers/").trim_end_matches(".json").parse().unwrap();
    assert!(!name_anew(files, &new, of).await.unwrap());
    let old = format!("jobs/{}.json", Uuid::now_v7());
    files.put(&old, files.get(&new).await.unwrap().unwrap()).await.unwrap();
    files.remove(&new).await.unwrap();
    assert!(name_anew(files, &old, of).await.unwrap());
    assert_eq!(files.list("jobs").await.unwrap(), std::slice::from_ref(&new));
    stored(files, &new, TimeDelta::hours(2));
    w.app.run(Job::Follow, None).await.unwrap();
    let said = lines(&w).await;
    assert_eq!((said.len(), &said[0]["cause"], &said[0]["pieces"]), (1, &json!("unwritten"), &json!(1)));
}

/// Notices about stored cards come in any order. The provider's clock says which card is the newest, and a person's choice counts.
#[sqlx::test]
async fn a_late_notice_about_a_card_never_replaces_a_newer_one_or_the_one_a_person_chose(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let provider = account(&w).await;
    let now = Utc::now();
    let ago = |minutes| Some(now - TimeDelta::minutes(minutes));
    let stored = async |four: &str, at, current: Option<&str>| {
        let setup = Uuid::now_v7();
        sqlx::query("INSERT INTO billing.method_setup (id, account_id, provider_account_id, state) VALUES ($1, $2, $3, 'ready')")
            .bind(setup)
            .bind(w.accounts[0])
            .bind(provider)
            .execute(&w.pool)
            .await
            .unwrap();
        let about = About::Stored {
            reference: setup,
            token: format!("tok_{four}"),
            payer: None,
            kind: "card".into(),
            label: format!("Visa ending {four}"),
            expires_on: None,
            same_account: None,
            at,
            current: current.map(|c| format!("tok_{c}")),
        };
        assert_eq!(w.notice(about, &format!("stored_{setup}")).await, StatusCode::OK);
        assert_eq!(w.text("SELECT DISTINCT state FROM billing.method_setup").await, ["done"], "nobody waits for it any more");
    };
    let methods = async || w.get(&format!("/v1/billing/accounts/{}", w.accounts[0])).await["methods"].as_array().unwrap().clone();
    // The one that is charged first, and those that nobody is sure about.
    let is = async || {
        let all = methods().await;
        let four = |m: &Value| m["label"].as_str().unwrap()[12..].to_owned();
        let usual: Vec<_> = all.iter().filter(|m| m["is_default"] == true).map(four).collect();
        (usual.join(" "), all.iter().filter(|m| m["passed_over"] == true).map(four).collect::<Vec<_>>().join(" "))
    };
    let change = async |four: &str, action: &str| {
        let id = methods().await.iter().find(|m| m["label"].as_str().unwrap().ends_with(four)).unwrap()["id"].as_str().unwrap().to_owned();
        w.done("POST", &format!("/v1/billing/methods/{id}"), json!({ "action": action })).await;
    };
    let one = |usual: &str| (usual.to_owned(), String::new());
    assert_eq!(is().await, one("4242"), "stored before Harbor knew when");
    stored("1000", None, None).await;
    assert_eq!(is().await, ("4242".to_owned(), "1000".to_owned()), "nobody knows which is newer, and the page says so");
    stored("1001", None, Some("4242")).await;
    assert_eq!(is().await.0, "4242");
    stored("1002", ago(50), None).await;
    assert_eq!(is().await.0, "1002", "a known time counts more than none");
    stored("1003", None, None).await;
    assert_eq!(is().await.0, "1002");
    stored("1004", ago(60), None).await;
    assert_eq!(is().await.0, "1002", "it is older, although its notice came later");
    stored("1005", ago(50), None).await;
    assert_eq!(is().await.0, "1002");
    stored("1006", ago(50), Some("1006")).await;
    assert_eq!(is().await.0, "1006", "stored in the same moment, and the provider uses this one");
    change("4242", "use").await;
    assert_eq!(is().await, one("4242"));
    stored("1007", ago(1), Some("1007")).await;
    stored("1008", None, None).await;
    assert_eq!(is().await, one("4242"), "both were stored before somebody chose");
    stored("1009", Some(Utc::now() + TimeDelta::seconds(5)), None).await;
    assert_eq!(is().await, one("1009"), "the payer stored this one after that");
    // A second page for a card that was removed since does not bring it back.
    change("1009", "remove").await;
    stored("1009", ago(0), None).await;
    assert_eq!(is().await, one(""));
    assert!(methods().await.iter().all(|m| m["label"] != "Visa ending 1009"));
}

/// The bucket throws marks away after 15 days, and the answer of a provider can wait for longer.
#[sqlx::test]
async fn an_answer_that_goes_back_has_its_mark_again(pool: PgPool) {
    let w = queued(pool).await;
    let payment = Uuid::now_v7();
    let said = Answer::Notices(vec![Notice { id: "late-2".into(), kind: "payment".into(), about: paid(payment, 5_000), seen: Default::default() }]);
    let (job, file) = answer(&w, said, TimeDelta::days(20)).await;
    for _ in 0..2 {
        w.app.run(Job::Follow, None).await.unwrap();
        let marks = w.app.files.list(&format!("payments/asking/{payment}")).await.unwrap();
        assert_eq!(marks.len(), 1, "{marks:?}");
        assert!(announced(&w.app.files, &marks[0]).await);
        assert_eq!(w.app.files.get(&marks[0]).await.unwrap().unwrap(), file.as_bytes());
        for key in [&job, &file, &marks[0]] {
            stored(&w.app.files, key, TimeDelta::hours(7));
        }
    }
}

/// Adyen signs notices about stored cards with a key of their own. One of the two can be wrong while the other fits.
#[sqlx::test]
async fn each_key_for_notices_is_judged_by_its_own_news(pool: PgPool) {
    use base64::Engine;
    let w = queued(pool).await;
    sqlx::query("UPDATE billing.provider_account SET provider = 'adyen'").execute(&w.pool).await.unwrap();
    let account = account(&w).await;
    let its = Keys { api_key: "k".into(), notice_secret: NOTICE_KEY.into(), token_secret: NOTICE_KEY.into(), ..Keys::default() };
    let without = HashMap::from([("tidewater".to_owned(), Keys { token_secret: String::new(), ..its.clone() })]);
    let keys = HashMap::from([("tidewater".to_owned(), its)]);
    let comes = async |body: Value, keys: &HashMap<String, Keys>| {
        let what = What::Notice { headers: HashMap::new(), body: base64::prelude::BASE64_STANDARD.encode(body.to_string()) };
        let settings = json!({ "merchant_account": ACCOUNT, "environment": "test" });
        let ask = Ask { id: id(TimeDelta::hours(1)), provider_account: account, provider: "adyen".into(), key_name: "tidewater".into(), settings, what };
        let key = format!("payments/asks/notice-{account}-{}.json", ask.id);
        w.app.files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
        tell_announced(&w.app.files, keys, &key, tokio::time::Instant::now() + Duration::from_secs(60)).await.unwrap();
        for answer in w.app.files.list("payments/answers").await.unwrap().into_iter().chain(w.app.files.list("jobs").await.unwrap()) {
            w.app.files.remove(&answer).await.unwrap();
        }
    };
    let fits = async |kind: &str, minutes: i32| {
        sqlx::query("INSERT INTO billing.provider_notice (provider_account_id, notice_id, kind, outcome, received_at) VALUES ($1, $2, $2, 'taken', now() - make_interval(mins => $3))")
            .bind(account)
            .bind(kind)
            .bind(minutes)
            .execute(&w.pool)
            .await
            .unwrap();
    };
    let causes = async || {
        w.app.run(Job::Follow, None).await.unwrap();
        lines(&w).await.iter().map(|l| (l["cause"].as_str().unwrap().to_owned(), l["pieces"].as_i64().unwrap())).collect::<Vec<_>>()
    };
    let one = |cause: &str| vec![(cause.to_owned(), 1)];
    comes(json!({ "type": "recurring.token.updated", "data": { "merchantAccount": ACCOUNT, "storedPaymentMethodId": "TOK1" } }), &keys).await;
    fits("AUTHORISATION", 0).await;
    assert_eq!(causes().await, one("token_signature"), "the key for payments fits and says nothing about the other one");
    fits("recurring.token.created", 0).await;
    assert!(causes().await.is_empty());
    sqlx::query("UPDATE billing.provider_notice SET received_at = now() - interval '2 hours' WHERE notice_id = 'AUTHORISATION'")
        .execute(&w.pool)
        .await
        .unwrap();
    let mut forged = item("AUTHORISATION", "P1", "", "", 100, true, json!({}));
    forged["additionalData"]["hmacSignature"] = json!("AAAA");
    comes(json!({ "notificationItems": [{ "NotificationRequestItem": forged }] }), &keys).await;
    assert_eq!(causes().await, one("signature"), "and the other way round");

    // A club that never entered the key for stored cards is told so, and its notices wait like the others.
    for file in w.app.files.list("notices/unread").await.unwrap() {
        w.app.files.remove(&file).await.unwrap();
    }
    sqlx::query("DELETE FROM billing.provider_notice WHERE kind LIKE 'recurring%'").execute(&w.pool).await.unwrap();
    fits("AUTHORISATION2", 0).await;
    comes(json!({ "type": "recurring.token.created", "data": { "merchantAccount": ACCOUNT, "storedPaymentMethodId": "TOK2" } }), &without).await;
    assert_eq!(causes().await, one("token_key"));
    assert!(lines(&w).await[0]["text"].as_str().unwrap().contains("enter it as token_secret"));
    assert_eq!(w.app.files.list("notices/unread").await.unwrap().len(), 1);
}

/// The worker does not know the keys, so it has the function compare them. That costs one small file an hour for an account with
/// notices that wait, and none of them is read again while the key is the same.
#[sqlx::test]
async fn the_regular_work_has_the_keys_compared_and_reads_nothing_twice(pool: PgPool) {
    use base64::Engine;
    // No new hour begins in the middle of this.
    let left = 3_600 - Utc::now().timestamp() % 3_600;
    if left < 60 {
        tokio::time::sleep(Duration::from_secs(left.unsigned_abs() + 1)).await;
    }
    let w = queued(pool).await;
    let fake = Fake::start().await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off', provider = 'adyen', key_name = 'pretend'").execute(&w.pool).await.unwrap();
    let off: Uuid = sqlx::query_scalar("SELECT id FROM billing.provider_account").fetch_one(&w.pool).await.unwrap();
    let on = fake.switch_on(&w.pool, w.club, ACCOUNT, &["card"]).await;
    sqlx::query("UPDATE billing.provider_notice SET received_at = now() - interval '1 day'").execute(&w.pool).await.unwrap();
    let files = &w.app.files;
    let settings = json!({ "merchant_account": ACCOUNT, "environment": "test" });
    let wrong = HashMap::from([("pretend".to_owned(), Keys { api_key: "k".into(), notice_secret: "0".repeat(64), ..Keys::default() })]);
    let tell = async |key: &str| tell_announced(files, &wrong, key, tokio::time::Instant::now() + Duration::from_secs(60)).await.unwrap();
    let asked = async || files.list("payments/asks").await.unwrap();
    let look = async || w.app.run(Job::Follow, None).await.unwrap();
    look().await;
    assert!(asked().await.is_empty(), "nothing waits");

    for account in [off, on] {
        let plain = json!({ "notificationItems": [{ "NotificationRequestItem": item("AUTHORISATION", "P1", "", "", 100, true, json!({})) }] });
        let what = What::Notice { headers: HashMap::new(), body: base64::prelude::BASE64_STANDARD.encode(plain.to_string()) };
        let ask = Ask {
            id: id(TimeDelta::hours(2)),
            provider_account: account,
            provider: "adyen".into(),
            key_name: "pretend".into(),
            settings: settings.clone(),
            what,
        };
        let key = format!("payments/asks/notice-{account}-{}.json", ask.id);
        files.put(&key, serde_json::to_vec(&ask).unwrap()).await.unwrap();
        tell(&key).await;
    }
    let kept = files.list("notices/unread").await.unwrap();
    assert_eq!(kept.len(), 2);
    look().await;
    assert!(asked().await.is_empty(), "they were tried a moment ago");
    let an_hour_later = async || {
        for key in &kept {
            stored(files, key, TimeDelta::hours(1));
        }
        // Which hour it was is written down in it as well.
        for key in files.list("notices/keys").await.unwrap() {
            let said = String::from_utf8(files.get(&key).await.unwrap().unwrap()).unwrap();
            let (with, hour) = said.rsplit_once(' ').unwrap();
            files.put(&key, format!("{with} {}", hour.parse::<i64>().unwrap() - 1).into_bytes()).await.unwrap();
            stored(files, &key, TimeDelta::hours(1));
        }
    };
    an_hour_later().await;
    look().await;
    let mut both = [off, on].map(|a| format!("payments/asks/keys-{a}.json"));
    both.sort();
    assert_eq!(asked().await, both);
    for key in &both {
        tell(key).await;
    }
    assert!(asked().await.is_empty());
    assert_eq!(files.list("notices/unread").await.unwrap(), kept);
    for key in &kept {
        assert!(!announced(files, key).await, "the key is the same, so it was not read again");
    }
    look().await;
    assert!(asked().await.is_empty(), "once an hour is enough");

    // The same for one whose signature is right and whose details nobody could get.
    an_hour_later().await;
    for key in &kept {
        files.remove(key).await.unwrap();
    }
    let real = question(&w, a_notice(), TimeDelta::hours(3), TimeDelta::minutes(1)).await;
    look().await;
    let key = format!("payments/asks/keys-{on}.json");
    assert!(asked().await.contains(&key));
    tell(&key).await;
    look().await;
    assert_eq!(asked().await, std::slice::from_ref(&real), "once an hour is enough here too");
    files.remove(&real).await.unwrap();
    for key in &kept {
        files.put(key, b"{}".to_vec()).await.unwrap();
    }

    // One that cannot be asked about does not stop the other one, and the page says what waits.
    an_hour_later().await;
    let (first, second) = (off.min(on), off.max(on));
    files.put(&format!("payments/asks/keys-{first}.json/x"), Vec::new()).await.unwrap();
    look().await;
    assert!(files.get(&format!("payments/asks/keys-{second}.json")).await.unwrap().is_some());
    assert_eq!(lines(&w).await.len(), 2);
}

#[sqlx::test]
async fn a_late_notice_never_takes_a_card_back_to_an_older_expiry_date(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let token = w.text("SELECT token_ref FROM billing.payment_method WHERE $1::uuid IS NOT NULL").await.remove(0);
    let renewed = async |four: &str, until: &str| {
        let about = About::Renewed {
            token: token.clone(),
            label: Some(format!("Visa ending {four}")),
            last_four: Some(four.into()),
            expires_on: Some(until.parse().unwrap()),
        };
        assert_eq!(w.notice(about, &format!("renewed_{four}")).await, StatusCode::OK);
        w.text("SELECT label || ' ' || expires_on FROM billing.payment_method WHERE $1::uuid IS NOT NULL").await
    };
    assert_eq!(renewed("2002", "2039-06-30").await, ["Visa ending 2002 2039-06-30"]);
    assert_eq!(renewed("2001", "2036-06-30").await, ["Visa ending 2002 2039-06-30"], "it was renewed before that");
    assert_eq!(renewed("2003", "2042-06-30").await, ["Visa ending 2003 2042-06-30"]);
}
