//! Messages and webhooks: once, signed, tried again, and only to those who agreed.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use common::desk::{Place, id, place};
use harbor::app::{Job, Work};
use harbor::outside::{ALLOW_PRIVATE, End, Outcome, Parcel, sign};
use harbor::routing::Word;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// Another program, listening on this machine.
#[derive(Clone, Default)]
struct Receiver {
    got: Arc<Mutex<Vec<(String, String, String)>>>,
    answers: Arc<AtomicU16>,
}

async fn receive(State(r): State<Receiver>, headers: HeaderMap, body: String) -> StatusCode {
    let read = |n: &str| headers[n].to_str().unwrap().to_string();
    r.got.lock().unwrap().push((read("harbor-id"), read("harbor-signature"), body));
    StatusCode::from_u16(r.answers.load(Ordering::SeqCst)).unwrap()
}

async fn receiver() -> (Receiver, String) {
    ALLOW_PRIVATE.store(true, Ordering::SeqCst);
    let r = Receiver::default();
    r.answers.store(200, Ordering::SeqCst);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    let app = Router::new().route("/hook", axum::routing::post(receive)).with_state(r.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (r, url)
}

async fn happens(p: &Place, kind: &str, person: Uuid) {
    let mut tx = p.app.pool.begin().await.unwrap();
    harbor::change::event(&mut tx, &json!({ "kind": "test", "name": "Nobody's business" }), kind, ("person", person), 1, json!({})).await.unwrap();
    tx.commit().await.unwrap();
}

async fn go(p: &Place) {
    p.app.run(Job::Route, None).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_webhook_is_signed_and_tried_until_it_answers(pool: PgPool) {
    let p = place(pool).await;
    let (r, url) = receiver().await;
    let made = p.made("/v1/webhooks", json!({ "name": "Books", "url": url, "events": ["person.updated"] })).await;
    let secret = made["secret"].as_str().unwrap().to_string();
    let hook = id(&made["endpoint"]);
    go(&p).await;
    r.got.lock().unwrap().clear();

    r.answers.store(503, Ordering::SeqCst);
    happens(&p, "person.updated", p.ada).await;
    happens(&p, "person.closed", p.ada).await;
    let (a, b) = tokio::join!(p.app.run(Job::Route, None), p.app.run(Job::Route, None));
    a.unwrap();
    b.unwrap();
    let got = r.got.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "only what it asked for, and once");
    let (event, signature, body) = &got[0];
    let at: i64 = signature.strip_prefix("t=").unwrap().split(',').next().unwrap().parse().unwrap();
    assert_eq!(*signature, sign(&[&secret], at, body));
    let sent: Value = serde_json::from_str(body).unwrap();
    assert_eq!((sent["id"].as_str(), &sent["type"]), (Some(event.as_str()), &json!("person.updated")));
    assert!(!body.contains("Nobody's business"));

    // Not before it is due, then again, and then it is delivered.
    go(&p).await;
    assert_eq!(r.got.lock().unwrap().len(), 1);
    r.answers.store(204, Ordering::SeqCst);
    let wait: i64 = p.one("SELECT extract(epoch FROM due_at - now())::bigint FROM platform.webhook_delivery").await;
    assert!((30..=60).contains(&wait), "{wait}");
    sqlx::query("UPDATE platform.webhook_delivery SET due_at = now()").execute(&p.app.pool).await.unwrap();
    // The secret changes in between: both sign for a day.
    let now = p.if_match(1, "POST", &format!("/v1/webhooks/{hook}/secret"), json!({})).await.body;
    go(&p).await;
    let last = r.got.lock().unwrap().last().unwrap().clone();
    assert_eq!(&last.0, event);
    assert_eq!(last.1.matches(",v1=").count(), 2);
    assert_ne!(now["secret"], json!(secret));
    let list = p.staff.get(&format!("/v1/webhooks/{hook}/deliveries")).await.body;
    let d = &list["deliveries"][0];
    assert_eq!((&d["state"], &d["tries"], &d["last_status"]), (&json!("delivered"), &json!(2), &json!(204)));
    let detail = p.staff.get(&format!("/v1/webhook-deliveries/{}", id(d))).await.body;
    assert_eq!((detail["attempts"].as_array().unwrap().len(), detail["body"].as_str()), (2, Some(body.as_str())));
    p.made(&format!("/v1/webhook-deliveries/{}/resend", id(d)), json!({})).await;
    p.made(&format!("/v1/webhooks/{hook}/test"), json!({})).await;
    p.app.run(Job::Send, None).await.unwrap();
    assert_eq!(r.got.lock().unwrap().len(), 4);

    // After the last try it has failed, and stays in the log.
    r.answers.store(500, Ordering::SeqCst);
    happens(&p, "person.updated", p.ada).await;
    go(&p).await;
    for _ in 0..10 {
        sqlx::query("UPDATE platform.webhook_delivery SET due_at = now() WHERE state = 'waiting'").execute(&p.app.pool).await.unwrap();
        p.app.run(Job::Send, None).await.unwrap();
    }
    assert_eq!(p.one::<i32>("SELECT tries FROM platform.webhook_delivery WHERE state = 'failed'").await, 8);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_goes_once_to_the_one_who_agreed(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let (r, url) = receiver().await;
    p.made("/v1/message-adapters", json!({ "name": "Own sender", "kind": "webhook", "channel": "email", "url": url })).await;

    // About a child, it goes to the one who may sign for them.
    happens(&p, "person.created", p.leo).await;
    let (one, two) = tokio::join!(p.app.run(Job::Route, None), p.app.run(Job::Route, None));
    one.unwrap();
    two.unwrap();
    sqlx::query("UPDATE platform.outbox_event SET routed_at = NULL").execute(&p.app.pool).await.unwrap();
    go(&p).await;
    let got = r.got.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    let sent: Value = serde_json::from_str(&got[0].2).unwrap();
    assert_eq!(sent["to"], "ada@example.com");
    assert!(sent["text"].as_str().unwrap().contains("Ada") && sent["html"].as_str().unwrap().starts_with("<!DOCTYPE html>"));

    // No means no, even for what was waiting already.
    let consent = |agreed: bool| json!({ "channel": "email", "purpose": "service", "agreed": agreed, "how": "Said at the desk" });
    let path = format!("/v1/people/{}/consents", p.ada);
    happens(&p, "person.created", p.ada).await;
    sqlx::query("UPDATE messages.adapter SET switched_on = false WHERE kind = 'outbox'").execute(&p.app.pool).await.unwrap();
    sqlx::query("UPDATE messages.club_rule SET quiet_from = (now() AT TIME ZONE 'America/New_York')::time - interval '1 minute', quiet_until = (now() AT TIME ZONE 'America/New_York')::time + interval '1 hour'")
        .execute(&p.app.pool)
        .await
        .unwrap();
    go(&p).await;
    p.made(&path, consent(false)).await;
    sqlx::query("UPDATE messages.message SET due_at = now() WHERE state = 'waiting'").execute(&p.app.pool).await.unwrap();
    go(&p).await;
    let log = p.staff.get(&format!("/v1/messages?person_id={}&kind=welcome", p.ada)).await.body;
    assert_eq!((&log["messages"][0]["state"], &log["messages"][0]["why"]), (&json!("not_sent"), &json!("They have not agreed to get these messages.")));
    assert_eq!(r.got.lock().unwrap().len(), 1);
    assert!(sqlx::query("UPDATE messages.consent SET agreed = true").execute(&p.app.pool).await.is_err());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_may_have_arrived_is_not_sent_again(pool: PgPool) {
    let mut p = place(pool).await;
    p.sends().await;
    p.made("/v1/message-adapters", json!({ "name": "SES", "kind": "ses", "from": "Tidewater <desk@example.com>" })).await;
    happens(&p, "person.created", p.ada).await;
    // As on AWS: this side cannot call out, so it leaves a file for the function that can.
    p.app.work = Work::Queue;
    go(&p).await;
    // Owners hear of the new way to send too, so this is about the one to Ada.
    let id: Uuid = p.one("SELECT id FROM messages.message WHERE kind = 'welcome'").await;
    let parcel: Value = serde_json::from_slice(&p.app.files.get(&format!("outgoing/{id}-1.json")).await.unwrap().unwrap()).unwrap();
    assert_eq!((&parcel["way"]["email"]["to"], &parcel["way"]["email"]["from"]), (&json!("ada@example.com"), &json!("Tidewater <desk@example.com>")));
    let state = async || p.one::<String>("SELECT state FROM messages.message WHERE kind = 'welcome'").await;
    assert_eq!(state().await, "sending");
    // The function outside begins to send it.
    let parcel: Parcel = serde_json::from_value(parcel).unwrap();
    assert!(p.app.files.put_new(&parcel.mark(), Vec::new()).await.unwrap());
    // No word comes back: nobody knows, so it is not sent again.
    sqlx::query("UPDATE messages.message SET sending_since = now() - interval '20 minutes'").execute(&p.app.pool).await.unwrap();
    go(&p).await;
    assert_eq!(state().await, "unsure");
    assert!(p.app.files.get(&format!("outgoing/{id}-2.json")).await.unwrap().is_none());
    // A late word settles it, and hearing it twice changes nothing.
    let word = Uuid::now_v7();
    let outcome = Outcome { id, number: 1, is_message: true, end: End::Taken, status: None, problem: None, reference: Some("ses-1".into()), took_ms: 12 };
    for _ in 0..2 {
        p.app.files.put(&format!("sent/{word}.json"), serde_json::to_vec(&Word::Went(outcome.clone())).unwrap()).await.unwrap();
        p.app.run(Job::Word(word), None).await.unwrap();
        p.app.run(Job::Word(word), None).await.unwrap();
        assert_eq!(state().await, "sent");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_found_for_an_earlier_question_about_a_sender_changes_nothing(pool: PgPool) {
    let mut p = place(pool).await;
    let way = p.made("/v1/message-adapters", json!({ "name": "SES", "kind": "ses", "from": "Tidewater <desk@example.com>" })).await;
    let check = format!("/v1/message-adapters/{}/check", id(&way["adapter"]));
    p.app.work = Work::Queue;
    let adapter = id(&way["adapter"]);
    assert_eq!(p.post(&check, json!({})).await.status, 202);
    let hours_ago = Uuid::new_v7(uuid::Timestamp::from_unix(uuid::NoContext, (chrono::Utc::now().timestamp() - 6 * 3600).unsigned_abs(), 0));
    for (word, read) in [(hours_ago, false), (Uuid::now_v7(), true)] {
        p.app.files.put(&format!("sent/{word}.json"), serde_json::to_vec(&Word::Looked { adapter, found: vec![] }).unwrap()).await.unwrap();
        p.app.run(Job::Word(word), None).await.unwrap();
        assert_eq!(p.staff.get(&check).await.body["read_at"].is_string(), read);
    }
    // The way out may be gone by the time its job comes back, and then there is nothing to do.
    p.app.run(Job::Sender(Uuid::now_v7()), None).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_to_sign_is_written_to_the_signer_and_kept_by_nobody(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let waiver = p.template("waiver", "Waiver", "At your own risk.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": waiver })).await;
    p.made(&format!("/v1/people/{}/sign-links", p.leo), json!({ "address": "https://elsewhere.example.com/", "send": true })).await;
    assert!(p.one::<String>("SELECT body FROM messages.message").await.contains("https://harbor.example.com/sign#"), "whatever address a program names");
    let token = p.one::<String>("SELECT substring(body FROM '/sign#(\\S+)') FROM messages.message").await;
    let log = p.staff.get("/v1/messages").await;
    let zone: Option<String> = p.one("SELECT (SELECT c.time_zone FROM platform.club c WHERE c.id = m.club_id) FROM messages.message m").await;
    assert!(zone.is_some() && log.body["messages"][0]["time_zone"].as_str() == zone.as_deref(), "by the clock of the club it is from");
    assert!(token.len() > 20 && !String::from_utf8(log.bytes).unwrap().contains(&token));
    p.app.run(Job::Send, None).await.unwrap();
    let id: Uuid = p.one("SELECT id FROM messages.message").await;
    let letter = String::from_utf8(p.app.files.get(&format!("outbox/{id}.json")).await.unwrap().unwrap()).unwrap();
    assert!(letter.contains(&token) && letter.contains("ada@example.com"));
    assert!(!p.one::<String>("SELECT concat(body, html) FROM messages.message").await.contains(&token));
}
