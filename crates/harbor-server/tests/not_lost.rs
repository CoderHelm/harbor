//! A message that never left is sent later, and one that may have left never goes twice.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use common::desk::{Place, place};
#[cfg(feature = "aws")]
use common::s3::{Fault, Shared, start};
use harbor::app::{Job, Work};
use harbor::billing::stops;
use harbor::files::Files;
use harbor::outside::{ALLOW_PRIVATE, End, Parcel};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// How a message stands: its state, its tries, and whether it counts for the day.
type Stands = (String, i32, bool);

struct Mail {
    p: Place,
    id: Uuid,
}

impl Mail {
    /// A link to sign for Ada, which waits to be sent.
    async fn waits(pool: PgPool) -> Self {
        let p = place(pool).await;
        p.sends().await;
        let waiver = p.template("waiver", "Waiver", "At your own risk.", json!([])).await;
        p.made("/v1/document-requirements", json!({ "template_id": waiver })).await;
        p.made(&format!("/v1/people/{}/sign-links", p.leo), json!({ "address": "https://harbor.example.com/", "send": true })).await;
        let id = p.one("SELECT id FROM messages.message").await;
        Self { p, id }
    }

    /// The same as on AWS: a function outside sends what it finds in the store.
    async fn waits_for_the_function(pool: PgPool) -> Self {
        let mut m = Self::waits(pool).await;
        m.p.made("/v1/message-adapters", json!({ "name": "SES", "kind": "ses", "from": "Tidewater <desk@example.com>" })).await;
        // Owners hear of the new way to send too, and this is about the one to Ada.
        m.does("DELETE FROM messages.message WHERE notice").await;
        m.does("UPDATE messages.adapter SET links_by = '{}' WHERE kind = 'ses'").await;
        m.does("UPDATE messages.message SET adapter_id = (SELECT id FROM messages.adapter WHERE kind = 'ses')").await;
        m.p.app.work = Work::Queue;
        m
    }

    async fn does(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.p.app.pool).await.unwrap();
    }

    async fn send(&self) -> bool {
        self.p.app.run(Job::Send, None).await.is_ok()
    }

    async fn stands(&self) -> Stands {
        sqlx::query_as("SELECT state, tries, sending_since IS NOT NULL FROM messages.message WHERE id = $1")
            .bind(self.id)
            .fetch_one(&self.p.app.pool)
            .await
            .unwrap()
    }

    /// It has its whole text, and is due again within a few minutes.
    async fn waits_whole(&self) {
        assert_eq!(self.stands().await, ("waiting".into(), 0, false));
        let whole: bool =
            sqlx::query_scalar("SELECT body LIKE '%/sign#%' AND due_at > now() AND due_at < now() + interval '6 minutes' FROM messages.message WHERE id = $1")
                .bind(self.id)
                .fetch_one(&self.p.app.pool)
                .await
                .unwrap();
        assert!(whole);
    }

    async fn is_due(&self) {
        self.does("UPDATE messages.message SET due_at = now() WHERE state = 'waiting'").await;
    }

    async fn minutes_pass(&self, minutes: i32) {
        sqlx::query("UPDATE messages.message SET sending_since = sending_since - make_interval(mins => $1)")
            .bind(minutes)
            .execute(&self.p.app.pool)
            .await
            .unwrap();
    }

    fn folder(&self) -> PathBuf {
        let Files::Folder(folder) = &self.p.app.files else { panic!("not a folder") };
        folder.clone()
    }

    fn key(&self) -> String {
        format!("outgoing/{}-1.json", self.id)
    }

    /// What lies there for the function outside.
    async fn parcel(&self) -> Option<Parcel> {
        self.p.app.files.get(&self.key()).await.unwrap().map(|file| serde_json::from_slice(&file).unwrap())
    }
}

/// What the function outside does with a parcel. True when it is the one to send it.
async fn takes(files: &Files, parcel: &Parcel) -> bool {
    files.put_new(&parcel.mark(), Vec::new()).await.unwrap()
}

fn sent(tries: i32) -> Stands {
    ("sent".into(), tries, true)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_waits_while_its_folder_takes_nothing(pool: PgPool) {
    let m = Mail::waits(pool).await;
    let outbox = m.folder().join("outbox");
    std::fs::write(&outbox, "not a folder").unwrap();
    // However often it fails, that uses up no try.
    for _ in 0..10 {
        m.is_due().await;
        assert!(!m.send().await, "somebody is told");
        m.waits_whole().await;
    }
    std::fs::remove_file(&outbox).unwrap();
    m.is_due().await;
    assert!(m.send().await);
    assert_eq!(m.stands().await, sent(1));
    let letter = std::fs::read_to_string(outbox.join(format!("{}.json", m.id))).unwrap();
    assert!(letter.contains("/sign#") && letter.contains("ada@example.com"));
}

/// Another program, listening on this machine.
async fn listens() -> (String, Arc<AtomicUsize>) {
    ALLOW_PRIVATE.store(true, Ordering::SeqCst);
    let got = Arc::new(AtomicUsize::new(0));
    let hear = async |State(got): State<Arc<AtomicUsize>>| {
        got.fetch_add(1, Ordering::SeqCst);
        StatusCode::OK
    };
    let app = Router::new().route("/hook", axum::routing::post(hear)).with_state(got.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, got)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_that_fails_stops_no_other(pool: PgPool) {
    let m = Mail::waits(pool).await;
    let (url, got) = listens().await;
    m.p.made("/v1/webhooks", json!({ "name": "Books", "url": url, "events": ["person.updated"] })).await;
    m.does("DELETE FROM messages.message WHERE notice").await;
    for _ in 0..60 {
        m.does("INSERT INTO messages.message (id, person_id, kind, adapter_id, channel, address, subject, body, state, due_at) SELECT gen_random_uuid(), person_id, 'welcome', adapter_id, channel, address, 'Hello', 'Hello', 'waiting', now() FROM messages.message WHERE body LIKE '%/sign#%'").await;
        m.does("INSERT INTO platform.webhook_delivery (id, endpoint_id, event_id, event_type, body) SELECT gen_random_uuid(), id, gen_random_uuid(), 'person.updated', '{}' FROM platform.webhook_endpoint").await;
    }
    // Only this one has something in its place.
    std::fs::create_dir_all(m.folder().join(format!("outbox/{}.json/in the way", m.id))).unwrap();
    assert!(!m.send().await);
    m.waits_whole().await;
    let count = async |sql: &'static str| m.p.one::<i64>(sql).await;
    assert_eq!(count("SELECT count(*) FROM messages.message WHERE state = 'sent' AND kind = 'welcome'").await, 60);
    assert_eq!(count("SELECT count(*) FROM platform.webhook_delivery WHERE state = 'delivered' AND tries = 1").await, 60);
    assert_eq!(got.load(Ordering::SeqCst), 60);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_goes_after_the_program_died_before_writing_it(pool: PgPool) {
    let m = Mail::waits(pool).await;
    assert!(stops::run(1, m.p.app.run(Job::Send, None)).await.is_none());
    assert_eq!(m.stands().await, ("sending".into(), 1, true));
    m.minutes_pass(20).await;
    assert!(m.send().await);
    assert_eq!(m.stands().await, sent(1));
    assert!(m.folder().join(format!("outbox/{}.json", m.id)).is_file());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_email_that_was_written_is_sent_whoever_died_after_it(pool: PgPool) {
    let m = Mail::waits(pool).await;
    assert!(stops::run(1, m.p.app.run(Job::Send, None)).await.is_none());
    let file = m.folder().join(format!("outbox/{}.json", m.id));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "as it was written").unwrap();
    m.minutes_pass(20).await;
    assert!(m.send().await);
    assert_eq!(m.stands().await, sent(1));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "as it was written");
    assert!(!m.p.one::<bool>("SELECT body LIKE '%/sign#%' FROM messages.message").await, "a link is kept no longer than it takes");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_the_function_never_took_goes_again_and_the_first_never_does(pool: PgPool) {
    let m = Mail::waits_for_the_function(pool).await;
    // The program dies before it leaves the file, and then once more with the file there.
    assert!(stops::run(1, m.p.app.run(Job::Send, None)).await.is_none());
    assert!(m.parcel().await.is_none());
    m.minutes_pass(20).await;
    assert!(m.send().await);
    let first = m.parcel().await.unwrap();
    m.minutes_pass(20).await;
    assert!(m.send().await);
    let second = m.parcel().await.unwrap();
    assert_eq!((first.number, second.number, m.stands().await), (1, 1, ("sending".into(), 1, true)));
    // However late the function comes to the first one, only the second goes.
    assert!(!takes(&m.p.app.files, &first).await);
    assert!(takes(&m.p.app.files, &second).await);
    let went = second.outcome(End::Taken, None, None, Some("ses-1".into()), std::time::Instant::now());
    harbor::routing::finish(&m.p.app, &went).await.unwrap();
    assert_eq!(m.stands().await, sent(1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_the_function_took_never_goes_again(pool: PgPool) {
    let m = Mail::waits_for_the_function(pool).await;
    assert!(m.send().await);
    assert!(takes(&m.p.app.files, &m.parcel().await.unwrap()).await);
    m.p.app.files.remove(&m.key()).await.unwrap();
    for _ in 0..3 {
        m.minutes_pass(20).await;
        assert!(m.send().await);
        assert_eq!(m.stands().await, ("unsure".into(), 1, true));
    }
    assert!(m.parcel().await.is_none());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_an_older_program_began_never_goes_again(pool: PgPool) {
    let m = Mail::waits_for_the_function(pool).await;
    assert!(m.send().await);
    for before in ["UPDATE messages.message SET state = 'sending', reference = NULL", "UPDATE messages.message SET state = 'sending', reference = 'ses-1'"] {
        m.does(before).await;
        m.minutes_pass(20).await;
        assert!(m.send().await);
        assert_eq!(m.stands().await, ("unsure".into(), 1, true));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_taken_back_twice_was_still_taken_back(pool: PgPool) {
    let m = Mail::waits_for_the_function(pool).await;
    assert!(m.send().await);
    let first = m.parcel().await.unwrap();
    // The program dies after it took the message back and before it wrote that down.
    m.p.app.files.put(&first.mark(), b"taken back".to_vec()).await.unwrap();
    m.minutes_pass(20).await;
    assert!(m.send().await);
    assert_ne!(m.parcel().await.unwrap().began, first.began);
    assert_eq!(m.stands().await, ("sending".into(), 1, true));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_webhook_waits_minutes_when_its_place_takes_nothing(pool: PgPool) {
    let mut p = place(pool).await;
    p.made("/v1/webhooks", json!({ "name": "Books", "url": "https://books.example.com/hook", "events": ["person.updated"] })).await;
    sqlx::query("INSERT INTO platform.webhook_delivery (id, endpoint_id, event_id, event_type, body) SELECT gen_random_uuid(), id, gen_random_uuid(), 'person.updated', '{}' FROM platform.webhook_endpoint")
        .execute(&p.app.pool)
        .await
        .unwrap();
    p.app.work = Work::Queue;
    let Files::Folder(folder) = p.app.files.clone() else { panic!("not a folder") };
    let id: Uuid = p.one("SELECT id FROM platform.webhook_delivery").await;
    let way = folder.join(format!("outgoing/{id}-1.json"));
    std::fs::create_dir_all(way.join("in the way")).unwrap();
    assert!(p.app.run(Job::Send, None).await.is_err());
    assert!(p.one::<bool>("SELECT state = 'waiting' AND tries = 0 AND due_at < now() + interval '2 minutes' FROM platform.webhook_delivery").await);
    std::fs::remove_dir_all(&way).unwrap();
    sqlx::query("UPDATE platform.webhook_delivery SET due_at = now()").execute(&p.app.pool).await.unwrap();
    p.app.run(Job::Send, None).await.unwrap();
    let parcel: Value = serde_json::from_slice(&std::fs::read(&way).unwrap()).unwrap();
    assert_eq!(parcel["number"], 1);
}

#[cfg(feature = "aws")]
async fn in_a_bucket(pool: PgPool) -> (Mail, Shared) {
    let mut m = Mail::waits_for_the_function(pool).await;
    let (files, kept) = start().await;
    m.p.app.files = files;
    (m, kept)
}

#[cfg(feature = "aws")]
fn parcels(kept: &Shared) -> usize {
    kept.lock().unwrap().files.keys().filter(|k| k.starts_with("outgoing/") && !k.contains("wake-")).count()
}

#[cfg(feature = "aws")]
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_the_bucket_refuses_waits(pool: PgPool) {
    let (m, kept) = in_a_bucket(pool).await;
    let outgoing: &'static str = m.key().leak();
    kept.lock().unwrap().faults = vec![(outgoing, Fault::Refused)];
    for _ in 0..10 {
        m.is_due().await;
        assert!(!m.send().await);
        m.waits_whole().await;
    }
    kept.lock().unwrap().faults.clear();
    m.is_due().await;
    assert!(m.send().await);
    assert_eq!((m.stands().await, parcels(&kept)), (("sending".into(), 1, true), 1));
    assert!(takes(&m.p.app.files, &m.parcel().await.unwrap()).await);
}

#[cfg(feature = "aws")]
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_the_bucket_gave_no_clear_answer_about_never_goes_twice(pool: PgPool) {
    let (m, kept) = in_a_bucket(pool).await;
    let outgoing: &'static str = m.key().leak();
    kept.lock().unwrap().faults = vec![(outgoing, Fault::Hidden)];
    assert!(!m.send().await);
    // It is there, and the function may be at it.
    assert_eq!((m.stands().await, parcels(&kept)), (("sending".into(), 1, true), 1));
    let first = m.parcel().await.unwrap();
    assert!(takes(&m.p.app.files, &first).await);
    kept.lock().unwrap().faults.clear();
    m.minutes_pass(20).await;
    assert!(m.send().await);
    assert_eq!(m.stands().await, ("unsure".into(), 1, true));
    assert_eq!(m.parcel().await.unwrap().began, first.began);
}

#[cfg(feature = "aws")]
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_stays_unsure_when_the_bucket_never_answers(pool: PgPool) {
    let (m, kept) = in_a_bucket(pool).await;
    let outgoing: &'static str = m.key().leak();
    kept.lock().unwrap().faults = vec![(outgoing, Fault::Broken), ("sent/", Fault::Broken)];
    assert!(!m.send().await);
    m.minutes_pass(20).await;
    assert!(m.send().await);
    assert_eq!(m.stands().await, ("sending".into(), 1, true));
    m.minutes_pass(60).await;
    assert!(m.send().await);
    kept.lock().unwrap().faults.clear();
    m.minutes_pass(20).await;
    assert!(m.send().await);
    assert_eq!((m.stands().await, parcels(&kept)), (("unsure".into(), 1, true), 0));
}

#[cfg(feature = "aws")]
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_the_bucket_never_had_goes_once_it_answers(pool: PgPool) {
    let (m, kept) = in_a_bucket(pool).await;
    let outgoing: &'static str = m.key().leak();
    kept.lock().unwrap().faults = vec![(outgoing, Fault::Broken)];
    assert!(!m.send().await);
    kept.lock().unwrap().faults.clear();
    m.minutes_pass(20).await;
    assert!(m.send().await);
    assert_eq!((m.stands().await, parcels(&kept)), (("sending".into(), 1, true), 1));
    assert!(takes(&m.p.app.files, &m.parcel().await.unwrap()).await);
}
