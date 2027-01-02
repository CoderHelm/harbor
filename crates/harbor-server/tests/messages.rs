//! What a club writes to people: its texts, when they go, and when they must not.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use chrono::Datelike;
use common::club::{self, ADA, BEN, CAM, DOT, NORTH, SOLO, SOUTH, day};
use common::desk::{ALLOWED, Place, account, agrees, email, id, keyed, member, owe, person, place};
use common::{Browser, Client, with_key};
use harbor::app::Job;
use harbor::outside::sign;
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at};
use uuid::Uuid;

async fn sql(p: &Place, text: &'static str) {
    sqlx::query(text).execute(&p.app.pool).await.unwrap();
}
async fn happens(p: &Place, kind: &str, subject: (&str, Uuid), data: Value) {
    let mut tx = p.app.pool.begin().await.unwrap();
    harbor::change::event(&mut tx, &common::actor(), kind, subject, 1, data).await.unwrap();
    tx.commit().await.unwrap();
}
async fn go(p: &Place) {
    p.app.run(Job::Route, None).await.unwrap();
}
/// Kind, state and address of everything written to people, oldest first.
async fn log(p: &Place) -> Vec<(String, String, Option<String>)> {
    sqlx::query_as("SELECT kind, state, address FROM messages.message WHERE kind <> 'way_changed' ORDER BY id").fetch_all(&p.app.pool).await.unwrap()
}
/// What stands in the outbox for the newest message.
async fn newest(p: &Place) -> Value {
    let id: Uuid = p.one("SELECT id FROM messages.message ORDER BY id DESC LIMIT 1").await;
    serde_json::from_slice::<Value>(&p.app.files.get(&format!("outbox/{id}.json")).await.unwrap().unwrap()).unwrap()["email"].clone()
}
fn words(subject: &str, text: &str) -> Value {
    json!({ "subject": subject, "preview": "", "blocks": [{ "type": "text", "text": text }], "sms": "" })
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_sends_nothing_until_it_begins_and_then_nothing_old(pool: PgPool) {
    let p = place(pool).await;
    let m = member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let joined = || happens(&p, "membership.joined", ("membership", m), json!({ "club_id": p.club }));
    joined().await;
    go(&p).await;
    assert!(log(&p).await.is_empty());
    // An event from before that nobody looked at yet.
    joined().await;
    p.sends().await;
    go(&p).await;
    assert!(log(&p).await.is_empty(), "it happened before the club began");
    joined().await;
    go(&p).await;
    assert_eq!(log(&p).await, [("membership_started".into(), "sent".into(), Some("ada@example.com".into()))]);
    // The other club has not begun.
    let ben = person(&p.app.pool, p.other_club, "Ben", "1990-01-01").await;
    email(&p.app.pool, ben, "ben@example.com").await;
    happens(&p, "person.created", ("person", ben), json!({})).await;
    go(&p).await;
    assert_eq!(log(&p).await.len(), 1);
    // To begin takes an address to stand under each message, no load at work, and the right to decide it.
    let mut rule = p.rule();
    rule["club_id"] = json!(p.other_club);
    rule["postal"] = Value::Null;
    assert_eq!(p.staff.send("PUT", "/v1/message-rules", Some(rule.clone())).await.body["field"], "postal");
    rule["postal"] = json!("1 Pier Road");
    let writer = with_key(&p.app, &["messages.send"]).await;
    assert_eq!(writer.send("PUT", "/v1/message-rules", Some(rule.clone())).await.status, 403);
    sql(&p, "INSERT INTO platform.import_batch (id, name, state, started_by) VALUES (gen_random_uuid(), 'Move', 'loading', '{}')").await;
    assert_eq!(p.staff.send("PUT", "/v1/message-rules", Some(rule)).await.status, 409);
    // One that stops takes back what still waits.
    sql(&p, "UPDATE messages.message SET state = 'waiting'").await;
    let mut stop = p.rule();
    (stop["sends_from"], stop["version"]) = (Value::Null, json!(1));
    assert_eq!(writer.send("PUT", "/v1/message-rules", Some(stop.clone())).await.status, 403);
    assert_eq!(p.staff.send("PUT", "/v1/message-rules", Some(stop)).await.status, 200);
    assert_eq!(log(&p).await[0].1, "not_sent");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_kind_that_is_shown_has_a_text_and_is_sent(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let kinds = p.staff.get("/v1/message-kinds").await.body;
    let kinds = kinds.as_array().unwrap();
    assert!(kinds.len() >= 50);
    for k in kinds {
        let key = k["kind"].as_str().unwrap();
        if !k["event"].is_null() {
            assert!(harbor::events::MADE.contains(&k["event"].as_str().unwrap()), "{key}");
        }
        for dark in [false, true] {
            let r = p.post(&format!("/v1/message-kinds/{key}/preview"), json!({ "club_id": p.club, "language": "en", "dark": dark })).await;
            assert_eq!((r.status.as_u16(), &r.body["wrongs"]), (200, &json!([])), "{key}");
            if k["group"] != "Around every message" {
                let (html, text) = (r.body["mail"]["html"].as_str().unwrap(), r.body["mail"]["text"].as_str().unwrap());
                assert!(!html.contains("{{") && !text.contains("{{"), "{key} leaves a word open");
                assert!(k["group"] == "For staff" || !text.replace("12 Harbor Street", "").contains("Harbor"), "{key} speaks of a program members do not know");
                assert!(html.contains("12 Harbor Street") && text.contains("12 Harbor Street"), "{key} says where the club is");
            }
        }
    }
    let on = |k: &str| kinds.iter().find(|x| x["kind"] == k).unwrap()["switched_on"].clone();
    assert_eq!((on("receipt"), on("booking_made"), on("staff_day")), (json!(true), json!(true), json!(false)));
    // One that nothing sends is not there to be switched on, read or tried. What was written for it before stays.
    let hidden: Vec<&str> = harbor::messages::kinds::KINDS.iter().filter(|k| !k.sent).map(|k| k.key).collect();
    assert!(hidden.iter().all(|h| kinds.iter().all(|k| k["kind"] != *h)));
    let Some(one) = hidden.first() else { return };
    sqlx::query("INSERT INTO messages.text_version (id, kind, language, number, text) VALUES (gen_random_uuid(), $1, 'en', 1, '{}')")
        .bind(one)
        .execute(&p.app.pool)
        .await
        .unwrap();
    let choice = json!({ "switched_on": true, "email": true, "sms": false, "any_hour": false, "version": 0 });
    assert_eq!(p.staff.send("PUT", &format!("/v1/message-kinds/{one}"), Some(choice)).await.status, 404);
    assert_eq!(p.staff.get(&format!("/v1/message-kinds/{one}/text?language=en")).await.status, 404);
    let tried = json!({ "club_id": p.club, "language": "en" });
    assert_eq!(p.post(&format!("/v1/message-kinds/{one}/preview"), tried).await.status, 404);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM messages.text_version").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_text_is_published_only_whole_and_can_always_go_back(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let path = "/v1/message-kinds/membership_started";
    let draft = |club: Option<Uuid>, text: Value, version: i32| json!({ "club_id": club, "language": "en", "text": text, "version": version });
    let publish =
        async |club: Option<Uuid>, version: i32| p.post(&format!("{path}/publish"), json!({ "club_id": club, "language": "en", "version": version })).await;
    let save = async |body: Value| p.staff.send("PUT", &format!("{path}/draft"), Some(body)).await;
    // A word nobody knows, and one it must say.
    let r = save(draft(None, words("Hello {{firstname}}", "Your plan begins."), 0)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body["wrongs"].as_array().unwrap().len() >= 2, "{}", r.body);
    assert_eq!(publish(None, 1).await.status, 422);
    assert_eq!(save(draft(None, words("x", "y"), 0)).await.status, 412, "somebody else has a draft already");
    assert_eq!(save(draft(None, words("Hello {{first_name}}", "For all: {{plan}}."), 1)).await.status, 200);
    assert_eq!(publish(None, 1).await.status, 412);
    assert_eq!(publish(None, 2).await.status, 200);
    assert_eq!(save(draft(Some(p.club), words("Ahoy {{first_name}}", "Only here: {{plan}}."), 0)).await.status, 200);
    assert_eq!(publish(Some(p.club), 1).await.status, 200);

    let m = member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let sent = async || {
        happens(&p, "membership.joined", ("membership", m), json!({ "club_id": p.club })).await;
        go(&p).await;
        newest(&p).await["subject"].as_str().unwrap().to_string()
    };
    assert_eq!(sent().await, "Ahoy Ada");
    let back =
        async |club: Option<Uuid>, number: Option<i64>| p.post(&format!("{path}/back"), json!({ "club_id": club, "language": "en", "number": number })).await;
    assert_eq!(back(Some(p.club), None).await.status, 200);
    assert_eq!(sent().await, "Hello Ada");
    assert_eq!(back(None, None).await.status, 200);
    let shipped = sent().await;
    assert!(shipped != "Hello Ada" && shipped != "Ahoy Ada");
    let shown = p.staff.get(&format!("{path}/text?club_id={}", p.club)).await.body;
    assert_eq!((&shown["from"], shown["versions"].as_array().unwrap().len()), (&json!("harbor"), 2));
    let first = shown["versions"][1]["number"].as_i64();
    assert_eq!(back(Some(p.club), first).await.status, 200);
    assert_eq!(sent().await, "Ahoy Ada");
    assert_eq!(back(Some(p.club), Some(999)).await.status, 404);
    assert!(sqlx::query("UPDATE messages.text_version SET text = '{}'").execute(&p.app.pool).await.is_err(), "what was published stays as it was");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_name_can_bring_no_code_and_no_link_into_a_message(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let eve = person(&p.app.pool, p.club, "<img src=x onerror=alert(1)> https://evil.example.com [x](https://evil.example.com)", "1990-01-01").await;
    email(&p.app.pool, eve, "eve@example.com").await;
    let text =
        json!({ "subject": "Hi {{first_name}}", "preview": "", "sms": "", "blocks": [{ "type": "text", "text": "<script>alert(1)</script> {{first_name}}" }] });
    assert_eq!(p.staff.send("PUT", "/v1/message-kinds/welcome/draft", Some(json!({ "language": "en", "text": text, "version": 0 }))).await.status, 200);
    assert_eq!(p.post("/v1/message-kinds/welcome/publish", json!({ "language": "en", "version": 1 })).await.status, 200);
    happens(&p, "person.created", ("person", eve), json!({})).await;
    go(&p).await;
    let mail = newest(&p).await;
    let html = mail["html"].as_str().unwrap().to_string();
    assert!(!html.contains("<script") && !html.contains("<img src=x"), "{html}");
    assert!(html.contains("&lt;script&gt;"));
    assert!(!html.contains("href=\"https://evil") && !mail["text"].as_str().unwrap().contains("evil.example.com"), "{html}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn news_needs_a_yes_and_ends_with_one_click(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let made = p.made("/v1/message-kinds", json!({ "name": "New in the club", "event_type": "person.updated", "news": true })).await;
    let kind = made["kind"].as_str().unwrap().to_string();
    assert_eq!(made["switched_on"], false);
    let on = json!({ "switched_on": true, "email": true, "sms": false, "any_hour": true, "version": made["version"] });
    let r = p.staff.send("PUT", &format!("/v1/message-kinds/{kind}"), Some(on)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let news = async || {
        happens(&p, "person.updated", ("person", p.ada), json!({})).await;
        go(&p).await;
        log(&p).await.last().unwrap().1.clone()
    };
    assert_eq!(news().await, "not_sent");
    let path = format!("/v1/people/{}/consents", p.ada);
    p.made(&path, json!({ "channel": "email", "purpose": "news", "agreed": true, "how": "Ticked it" })).await;
    assert_eq!(news().await, "sent");
    let mail = newest(&p).await;
    let header = |n: &str| mail["headers"].as_array().unwrap().iter().find(|h| h[0] == n).unwrap()[1].as_str().unwrap().to_string();
    assert_eq!(header("List-Unsubscribe-Post"), "List-Unsubscribe=One-Click");
    let link = header("List-Unsubscribe");
    let path = link.trim_matches(['<', '>']).strip_prefix("https://harbor.example.com").unwrap().to_string();
    let code = path.rsplit('/').next().unwrap();
    assert!(mail["html"].as_str().unwrap().contains(&format!("/stop#{code}")), "and there is a link to read");
    assert!(!p.one::<String>("SELECT string_agg(concat(body, html, stop_code), ' ') FROM messages.message").await.contains(code), "it is not kept here");

    // No signing in, no cookie, no key. Looking changes nothing.
    let nobody = Client::new(&p.app);
    assert_eq!(nobody.get(&path).await.body["stopped"], false);
    assert_eq!(news().await, "sent");
    for _ in 0..2 {
        assert_eq!(nobody.send("POST", &path, None).await.body["stopped"], true);
    }
    assert_eq!(p.one::<i64>("SELECT count(*) FROM messages.consent WHERE NOT agreed").await, 1);
    assert_eq!(nobody.get("/v1/unsubscribe/nonsense").await.status, 404);
    assert_eq!(news().await, "not_sent");
    // What they hold is still written about.
    happens(&p, "person.created", ("person", p.ada), json!({})).await;
    go(&p).await;
    assert_eq!(log(&p).await.last().unwrap().1, "sent");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_about_a_child_is_decided_by_the_adult_who_reads_it(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let kai = person(&p.app.pool, p.club, "Kai", &(chrono::Utc::now().date_naive() - chrono::Months::new(12 * 9)).to_string()).await;
    email(&p.app.pool, kai, "kai@example.com").await;
    let reads = async |who: Uuid| p.staff.get(&format!("/v1/people/{who}/message-reader")).await.body;
    assert_eq!(reads(p.ada).await, json!({ "themselves": true, "email": null, "sms": null }));
    assert_eq!(reads(kai).await, json!({ "themselves": false, "email": null, "sms": null }), "a child's own address is not written to");

    sqlx::query(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) VALUES (gen_random_uuid(), $1, $2, 'guardian', '{sign_for}')",
    )
    .bind(p.ada)
    .bind(kai)
    .execute(&p.app.pool)
    .await
    .unwrap();
    let found = reads(kai).await;
    assert!(found["email"]["person_id"] == json!(p.ada), "somebody else is named");
    assert_eq!((&found["email"]["name"], &found["sms"]), (&json!("Ada Moss"), &Value::Null));
    happens(&p, "person.created", ("person", kai), json!({})).await;
    go(&p).await;
    assert_eq!(log(&p).await.last().unwrap().2.as_deref(), Some("ada@example.com"), "who is named is who gets it");

    // Nothing is taken that would have no effect, and what was written before stays.
    let yes = json!({ "channel": "email", "purpose": "news", "agreed": true, "how": "Told staff" });
    let no = p.post(&format!("/v1/people/{kai}/consents"), yes.clone()).await;
    assert_eq!(no.status, 409, "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("parent or guardian"), "{}", no.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM messages.consent").await, 0);
    p.made(&format!("/v1/people/{}/consents", p.ada), yes).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_address_that_came_back_is_left_alone(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let mut say = Vec::new();
    for channel in ["email", "sms"] {
        // Nothing listens there. Only what it says to Harbor is of interest here.
        let made = p.made("/v1/message-adapters", json!({ "name": channel, "kind": "webhook", "channel": channel, "url": "https://mail.invalid/out" })).await;
        say.push((format!("/v1/message-adapters/{}/word", made["adapter"]["id"].as_str().unwrap()), made["secret"].as_str().unwrap().to_string()));
    }
    sql(&p, "UPDATE messages.adapter SET switched_on = false WHERE channel = 'email' AND kind = 'webhook'").await;
    let word = async |n: usize, secret: &str, body: Value| {
        let text = body.to_string();
        let signed = sign(&[secret], chrono::Utc::now().timestamp(), &text);
        Client::new(&p.app).with("harbor-signature", &signed).send("POST", &say[n].0, Some(body)).await
    };
    happens(&p, "person.created", ("person", p.ada), json!({})).await;
    go(&p).await;
    let first: Uuid = p.one("SELECT id FROM messages.message WHERE kind = 'welcome'").await;
    let gone = json!({ "type": "came_back", "address": "ADA@example.com", "message_id": first, "said": "550 no such user" });
    assert_eq!(word(0, &harbor::auth::secret(), gone.clone()).await.status, 401);
    // Signed, but nothing that could be a word about a message.
    for (what, status) in [
        (json!({ "type": "came_back", "address": "ada@example.com", "said": "x".repeat(70_000) }), 413),
        (json!({ "type": "came_back", "address": "ada@example.com", "reference": "x".repeat(1_001) }), 422),
        (json!({ "type": "came_back", "address": ["ada@example.com"] }), 422),
        (json!({ "type": "came_back" }), 422),
    ] {
        assert_eq!(word(0, &say[0].1, what).await.status, status);
    }
    assert_eq!(Client::new(&p.app).send("POST", &say[0].0, Some(gone.clone())).await.status, 401);
    for _ in 0..2 {
        assert_eq!(word(0, &say[0].1, gone.clone()).await.status, 200);
    }
    assert_eq!(log(&p).await[0].1, "came_back");
    let stops = p.staff.get("/v1/message-stops").await.body;
    assert_eq!((stops.as_array().unwrap().len(), &stops[0]["person"], &stops[0]["said"]), (1, &json!("Ada Moss"), &json!("550 no such user")));
    let again = async || {
        happens(&p, "person.created", ("person", p.ada), json!({})).await;
        go(&p).await;
        log(&p).await.last().unwrap().1.clone()
    };
    assert_eq!(again().await, "not_sent");
    p.post(&format!("/v1/message-stops/{}/lift", id(&stops[0])), json!({ "how": "It works again" })).await;
    assert_eq!(again().await, "sent");

    // STOP from a phone, however the number is written. Only the phone takes it back.
    let text = async |what: &str| word(1, &say[1].1, json!({ "type": what, "address": "+1 (212) 555-0134" })).await.body["reply"].clone();
    assert!(text("stop").await.as_str().unwrap().contains("START"));
    let stop = p.staff.get("/v1/message-stops").await.body[0].clone();
    assert_eq!(stop["why"], "asked");
    assert_eq!(p.post(&format!("/v1/message-stops/{}/lift", id(&stop)), json!({ "how": "They want them" })).await.status, 409);
    let help = text("help").await;
    assert!(help.as_str().is_some_and(|h| h.contains("STOP") && !h.contains("{{")), "{help}");
    assert!(text("start").await.is_string());
    assert_eq!(p.staff.get("/v1/message-stops").await.body, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn too_many_in_a_day_come_as_one_the_next_morning(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    sql(&p, "UPDATE messages.club_rule SET most_a_day = 2").await;
    let m = member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    for _ in 0..5 {
        happens(&p, "membership.joined", ("membership", m), json!({ "club_id": p.club })).await;
    }
    go(&p).await;
    let count = async |state: &str| log(&p).await.iter().filter(|m| m.1 == state).count();
    assert_eq!((count("sent").await, count("kept").await), (2, 3));
    sql(&p, "UPDATE messages.message SET due_at = now() WHERE state = 'kept'").await;
    let (a, b) = tokio::join!(p.app.run(Job::Send, None), p.app.run(Job::Send, None));
    a.unwrap();
    b.unwrap();
    p.app.run(Job::Send, None).await.unwrap();
    assert_eq!((count("sent").await, count("gathered").await), (3, 3));
    assert_eq!(log(&p).await.iter().filter(|m| m.0 == "gathered").count(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_reminder_goes_once_and_not_for_what_was_past_when_the_club_began(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let freeze = async |who: Uuid, ends_in: i32| {
        let m = member(db, who, &[who], p.club, p.plan, "frozen").await;
        sqlx::query("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) VALUES ($1, $2, current_date - 40, (now() AT TIME ZONE 'America/New_York')::date + $3)")
            .bind(Uuid::now_v7())
            .bind(m)
            .bind(ends_in)
            .execute(db)
            .await
            .unwrap();
    };
    // Due three days ago, before the club began.
    let ben = person(db, p.club, "Ben", "1990-01-01").await;
    email(db, ben, "ben@example.com").await;
    freeze(ben, 2).await;
    freeze(p.ada, 5).await;
    p.app.run(Job::Remind, None).await.unwrap();
    assert_eq!(p.one::<i64>("SELECT count(*) FROM messages.reminded").await, 0, "nobody sends yet");
    p.sends().await;
    let (a, b) = tokio::join!(p.app.run(Job::Remind, None), p.app.run(Job::Remind, None));
    a.unwrap();
    b.unwrap();
    p.app.run(Job::Remind, None).await.unwrap();
    go(&p).await;
    assert_eq!(log(&p).await, [("freeze_ends_soon".into(), "sent".into(), Some("ada@example.com".into()))]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_question_for_what_comes_up_can_be_asked(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let db = &p.app.pool;
    let account = account(db, p.ada, p.club).await;
    let m = member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    sqlx::query("INSERT INTO billing.payment_method (id, account_id, kind, provider, token_ref, is_default, expires_on) VALUES ($1, $2, 'card', 'test', 't', true, (now() AT TIME ZONE 'America/New_York')::date + 21)")
        .bind(Uuid::now_v7())
        .bind(account)
        .execute(db)
        .await
        .unwrap();
    sqlx::query("UPDATE memberships.membership SET commitment_ends_on = (now() AT TIME ZONE 'America/New_York')::date + 30 WHERE id = $1")
        .bind(m)
        .execute(db)
        .await
        .unwrap();
    p.app.run(Job::Remind, None).await.unwrap();
    go(&p).await;
    let mut kinds: Vec<String> = log(&p).await.into_iter().map(|m| m.0).collect();
    kinds.sort();
    assert_eq!(kinds, ["method_ends_soon", "renews_soon"]);
    let card: String = p.one("SELECT body FROM messages.message WHERE kind = 'method_ends_soon'").await;
    assert!(!card.contains("4242") && card.contains("card"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_next_price_is_told_ahead_and_once(pool: PgPool) {
    let c = club::open(pool).await;
    let of = |id: &str| id.parse::<Uuid>().unwrap();
    let staff = common::with_person(&c.app, ALLOWED).await;
    let p = Place { app: c.app.clone(), staff, club: of(NORTH), other_club: of(SOUTH), desk: Uuid::nil(), plan: of(SOLO), ada: of(ADA), leo: of(DOT) };
    p.sends().await;
    for (who, at) in [(ADA, "ada@example.com"), (BEN, "ben@example.com"), (CAM, "cam@example.com")] {
        email(&c.pool, of(who), at).await;
    }
    let price = |minor: i64, on: i64, until: Option<i64>| json!({ "kind": "price", "price_minor": minor, "price_reason": "promotion", "on": day(on), "until": until.map(day) });
    let (ada, ben, cam) = (c.old(SOLO, ADA, 7900, -40, None).await, c.old(SOLO, BEN, 7900, -40, None).await, c.old(SOLO, CAM, 7900, -40, None).await);
    c.made(&ada, price(8900, 20, None)).await;
    c.made(&ben, price(4900, 0, Some(9))).await;
    // Further ahead than the club writes.
    c.made(&cam, price(8900, 45, None)).await;
    let told = async || -> Vec<(String, String)> {
        p.app.run(Job::Remind, None).await.unwrap();
        go(&p).await;
        sqlx::query_as("SELECT address, body FROM messages.message WHERE kind = 'price_will_change' ORDER BY address").fetch_all(&c.pool).await.unwrap()
    };
    let first = told().await;
    assert_eq!(first.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["ada@example.com", "ben@example.com"]);
    let long = |offset: i64| harbor::documents::long(day(offset).parse().unwrap());
    for ((_, body), words) in first.iter().zip([["$79.00".to_string(), "$89.00".into(), long(20)], ["$49.00".into(), "$79.00".into(), long(10)]]) {
        assert!(words.iter().all(|w| body.contains(w)), "{words:?}: {body}");
    }
    assert_eq!(told().await.len(), 2, "once for each price");

    // Any other message that names the price names the next one too.
    happens(&p, "membership.joined", ("membership", of(&ada)), json!({ "club_id": p.club })).await;
    go(&p).await;
    let text = newest(&p).await["text"].as_str().unwrap().to_string();
    assert!(text.contains(&format!("$79.00 ($89.00 from {})", long(20))), "{text}");
}

/// Prices that were planned while nobody was written to go out only after a person says so.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_old_price_waits_for_a_person(pool: PgPool) {
    const WAITING: &str = "/v1/message-rules/waiting-prices";
    let c = club::open(pool).await;
    let of = |id: &str| id.parse::<Uuid>().unwrap();
    let staff = common::with_person(&c.app, ALLOWED).await;
    let p = Place { app: c.app.clone(), staff, club: of(NORTH), other_club: of(SOUTH), desk: Uuid::nil(), plan: of(SOLO), ada: of(ADA), leo: of(DOT) };
    for (who, at) in [(ADA, "ada@example.com"), (BEN, "ben@example.com"), (CAM, "cam@example.com")] {
        email(&c.pool, of(who), at).await;
    }
    let price = |minor: i64, on: i64| json!({ "kind": "price", "price_minor": minor, "price_reason": "promotion", "on": day(on) });
    let (ada, ben, cam) = (c.old(SOLO, ADA, 7900, -40, None).await, c.old(SOLO, BEN, 7900, -40, None).await, c.old(SOLO, CAM, 7900, -40, None).await);
    c.made(&ada, price(8900, 20)).await;
    c.made(&ben, price(9900, 45)).await;
    assert_eq!(p.staff.get(WAITING).await.body, json!([]), "a club that sends nothing has nothing to say");
    p.sends().await;
    c.made(&cam, price(6900, 20)).await;
    let told = async || -> Vec<String> {
        p.app.run(Job::Remind, None).await.unwrap();
        go(&p).await;
        sqlx::query_scalar("SELECT address FROM messages.message WHERE kind = 'price_will_change' ORDER BY address").fetch_all(&c.pool).await.unwrap()
    };
    assert_eq!(told().await, ["cam@example.com"], "only the one planned since goes by itself");

    let list = p.staff.get(WAITING).await.body;
    let one = &list[0];
    assert_eq!((list.as_array().unwrap().len(), &one["count"], &one["at_once"]), (1, &json!(2), &json!(1)), "{list}");
    assert_eq!(one["prices"][0]["membership_id"], ada.as_str());
    assert_eq!((&one["prices"][0]["now_minor"], &one["prices"][0]["next_minor"]), (&json!(7900), &json!(8900)));
    assert_eq!((&one["prices"][0]["goes_on"], &one["prices"][1]["goes_on"]), (&json!(day(0)), &json!(day(15))));
    let answer = |send: bool, one: &Value| json!({ "club_id": NORTH, "send": send, "seen_at": one["seen_at"], "version": one["version"] });
    // A key is nobody, and another club is not theirs.
    assert_eq!(p.by_key().await.post(WAITING, answer(true, one)).await.status, 403);
    let south = Browser::staff(&p.app, "south@example.com", &[("Club manager", Some(vec![of(SOUTH)]))]).await;
    assert_eq!(south.get(WAITING).await.body, json!([]));
    assert_eq!(south.get(&format!("{WAITING}?club_id={NORTH}")).await.status, 403);
    assert_eq!(south.post(WAITING, answer(true, one)).await.status, 403);

    // Two people answer the same list, and one of them counts.
    let kai = Browser::staff(&p.app, "kai@example.com", &[("Administrator", None)]).await;
    let (a, b) = tokio::join!(kai.post(WAITING, answer(true, one)), kai.post(WAITING, answer(true, one)));
    let mut said = [a.status.as_u16(), b.status.as_u16()];
    said.sort_unstable();
    assert_eq!(said, [200, 412], "{} {}", a.body, b.body);
    assert_eq!(p.staff.get(WAITING).await.body, json!([]), "asked once");
    assert_eq!(told().await, ["ada@example.com", "cam@example.com"], "and the later one goes on its own day");
    assert_eq!(told().await.len(), 2);
    sql(&p, "UPDATE messages.club_rule SET price_days = 60").await;
    assert_eq!(told().await, ["ada@example.com", "ben@example.com", "cam@example.com"]);
}

/// A no holds, a price from another system waits whenever it comes, and beginning again asks again.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_about_old_prices_counts_for_what_was_known(pool: PgPool) {
    const WAITING: &str = "/v1/message-rules/waiting-prices";
    let c = club::open(pool).await;
    let of = |id: &str| id.parse::<Uuid>().unwrap();
    let staff = common::with_person(&c.app, ALLOWED).await;
    let p = Place { app: c.app.clone(), staff, club: of(NORTH), other_club: of(SOUTH), desk: Uuid::nil(), plan: of(SOLO), ada: of(ADA), leo: of(DOT) };
    email(&c.pool, of(ADA), "ada@example.com").await;
    email(&c.pool, of(BEN), "ben@example.com").await;
    let (ada, ben) = (c.old(SOLO, ADA, 7900, -40, None).await, c.old(SOLO, BEN, 7900, -40, None).await);
    c.made(&ada, json!({ "kind": "price", "price_minor": 8900, "price_reason": "promotion", "on": day(20) })).await;
    p.sends().await;
    let kai = Browser::staff(&p.app, "kai@example.com", &[("Administrator", None)]).await;
    let waits = async || -> Value {
        let all = kai.get(WAITING).await.body;
        all.get(0).cloned().unwrap_or_else(|| json!({ "count": 0 }))
    };
    let says = async |send: bool, one: &Value| {
        let r = kai.post(WAITING, json!({ "club_id": NORTH, "send": send, "seen_at": one["seen_at"], "version": one["version"] })).await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    let told = async || -> i64 {
        p.app.run(Job::Remind, None).await.unwrap();
        go(&p).await;
        p.one("SELECT count(*) FROM messages.message WHERE kind = 'price_will_change'").await
    };
    let first = waits().await;
    assert_eq!(first["count"], 1);
    says(false, &first).await;
    assert_eq!((told().await, waits().await["count"].clone()), (0, json!(0)));

    // It came with the records of another system after the answer.
    sqlx::query("INSERT INTO memberships.brought_price (id, membership_id, starts_on, amount_minor) VALUES (gen_random_uuid(), $1, $2::date, 9500)")
        .bind(of(&ben))
        .bind(day(10))
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(told().await, 0);
    let brought = waits().await;
    assert_eq!((&brought["count"], &brought["prices"][0]["membership_id"]), (&json!(1), &json!(ben)));
    // While records are moved in nobody is asked, and nobody can answer for what they did not see.
    sql(&p, "INSERT INTO platform.import_batch (id, name, state, started_by) VALUES (gen_random_uuid(), 'Move', 'loading', '{}')").await;
    assert_eq!(waits().await["count"], 0);
    let early = json!({ "club_id": NORTH, "send": true, "seen_at": brought["seen_at"], "version": brought["version"] });
    assert_eq!(kai.post(WAITING, early).await.status, 409);
    sql(&p, "UPDATE platform.import_batch SET state = 'failed'").await;
    says(true, &waits().await).await;
    assert_eq!(told().await, 1, "the no before it still holds");
    assert_eq!(p.one::<String>("SELECT address FROM messages.message WHERE kind = 'price_will_change'").await, "ben@example.com");

    // A message that was off and is switched on again asks about what was planned meanwhile.
    let turn = async |on: bool| {
        let kinds = p.staff.get("/v1/message-kinds").await.body;
        let k = kinds.as_array().unwrap().iter().find(|k| k["kind"] == "price_will_change").unwrap().clone();
        let r = p
            .staff
            .send(
                "PUT",
                "/v1/message-kinds/price_will_change",
                Some(json!({ "switched_on": on, "email": true, "sms": false, "any_hour": false, "version": k["version"] })),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    turn(false).await;
    let cam = c.old(SOLO, CAM, 7900, -40, None).await;
    c.made(&cam, json!({ "kind": "price", "price_minor": 8900, "price_reason": "promotion", "on": day(12) })).await;
    assert_eq!(waits().await["count"], 0, "one that is off asks nothing");
    turn(true).await;
    assert_eq!((told().await, waits().await["count"].clone()), (1, json!(1)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_user_hears_of_another_role_and_not_of_another_name(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let admin = Browser::staff(&p.app, "mo@example.com", &[("Administrator", None)]).await;
    Browser::staff(&p.app, "kai@example.com", &[("Front desk", None)]).await;
    let change = async |body: Value| {
        let all = admin.get("/v1/staff").await.body;
        let kai = all.as_array().unwrap().iter().find(|s| s["email"] == "kai@example.com").unwrap().clone();
        let r = admin.send("PATCH", &format!("/v1/staff/{}", kai["id"].as_str().unwrap()), kai["version"].as_i64(), Some(body)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        go(&p).await;
        log(&p).await
    };
    assert_eq!(change(json!({ "name": "Kai Reyes" })).await, []);
    let role: Uuid = p.one("SELECT id FROM platform.role WHERE name = 'Club manager'").await;
    let sent = change(json!({ "roles": [{ "role_id": role, "clubs": [p.club] }] })).await;
    assert_eq!(sent, [("staff_role_changed".into(), "sent".into(), Some("kai@example.com".into()))]);
    assert!(newest(&p).await["text"].as_str().unwrap().contains("Club manager"));
    // A role over a region is one like any other, at the clubs that are in it.
    let coast = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.region (id, name) VALUES ($1, 'Coast')").bind(coast).execute(&p.app.pool).await.unwrap();
    let role: Uuid = p.one("SELECT id FROM platform.role WHERE name = 'Finance'").await;
    change(json!({ "roles": [{ "role_id": role, "clubs": [], "regions": [coast] }] })).await;
    assert!(newest(&p).await["text"].as_str().unwrap().contains("Finance"));
    let hears = async |club: Option<Uuid>| {
        let all: Vec<String> =
            sqlx::query_scalar("SELECT email FROM platform.staff_user WHERE id IN (SELECT platform.staff_who_may('billing.read', $1)) ORDER BY email")
                .bind(club)
                .fetch_all(&p.app.pool)
                .await
                .unwrap();
        all.contains(&"kai@example.com".to_string())
    };
    assert!(!hears(Some(p.club)).await, "no club is in the region yet");
    sqlx::query("INSERT INTO platform.club_region (club_id, region_id) VALUES ($1, $2)").bind(p.club).bind(coast).execute(&p.app.pool).await.unwrap();
    assert!(hears(Some(p.club)).await && !hears(None).await);
}

/// Everybody reads who writes to them and why, and nobody is called a member who is none.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_says_truthfully_why_it_comes(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let db = &p.app.pool;
    let club: String = p.one("SELECT c.name FROM platform.club c JOIN messages.club_rule r ON r.club_id = c.id WHERE r.sends_from IS NOT NULL").await;
    let ends = async |why: &str| {
        go(&p).await;
        let text = newest(&p).await["text"].as_str().unwrap().to_string();
        assert!(text.contains(&format!("You are getting this {why}.")), "{why}: {text}");
        assert!(!text.replace("12 Harbor Street", "").contains("Harbor"), "{text}");
    };
    // Somebody new, who has bought nothing yet.
    happens(&p, "person.created", ("person", p.ada), json!({})).await;
    ends(&format!("because you have an account at {club}")).await;
    let m = member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    happens(&p, "membership.joined", ("membership", m), json!({ "club_id": p.club })).await;
    ends(&format!("because you are a member of {club}")).await;
    // A parent who is no member hears of the child.
    sql(&p, "UPDATE memberships.membership SET state = 'ended', ends_on = starts_on").await;
    let waiver = p.template("waiver", "Waiver", "At your own risk, {{full_name}}.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": waiver, "age_to": 17 })).await;
    p.made(&format!("/v1/people/{}/sign-links", p.leo), json!({ "address": "https://harbor.example.com", "send": true })).await;
    ends("because you are a parent or guardian of Leo").await;
}

/// A card payment of 50.00 in this state.
async fn card(p: &Place, account: Uuid, state: &str) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, taken_minor, currency, state, cause, decline_text, actor, settled_at)
         VALUES ($1, $2, $3, 'card', 5000, CASE WHEN $4 = 'paid' THEN 5000 END, 'USD', $4, 'staff', 'Card ending 4242 refused', '{}', now())",
    )
    .bind(id)
    .bind(p.club)
    .bind(account)
    .bind(state)
    .execute(&p.app.pool)
    .await
    .unwrap();
    id
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_is_written_about_once_and_by_why_it_failed(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let account = account(&p.app.pool, p.ada, p.club).await;
    owe(&p.app.pool, account, 5_000).await;
    let paid = card(&p, account, "paid").await;
    happens(&p, "payment.paid", ("payment", paid), json!({ "account_id": account })).await;
    for code in ["insufficient_funds", "expired_card", "do_not_honor"] {
        let id = card(&p, account, "declined").await;
        happens(&p, "payment.declined", ("payment", id), json!({ "account_id": account, "code": code })).await;
    }
    Browser::staff(&p.app, "kai@example.com", &[("Front desk", None)]).await;
    for state in ["open", "lost"] {
        sqlx::query("INSERT INTO billing.dispute (id, payment_id, provider_ref, amount_minor, state) VALUES (gen_random_uuid(), $1, $2, 2000, $2)")
            .bind(paid)
            .bind(state)
            .execute(&p.app.pool)
            .await
            .unwrap();
        happens(&p, &format!("dispute.{state}"), ("payment", paid), json!({ "account_id": account })).await;
    }
    go(&p).await;
    let mut kinds: Vec<String> = log(&p).await.into_iter().map(|m| m.0).collect();
    kinds.sort();
    kinds.dedup();
    assert_eq!(kinds, ["payment_failed", "payment_method_finished", "payment_short", "payment_taken_back", "receipt", "staff_dispute"]);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM messages.message WHERE kind = 'staff_dispute' AND staff_id IS NULL").await, 0, "a dispute is for staff");
    assert_eq!(p.one::<String>("SELECT subject FROM messages.message WHERE kind = 'payment_taken_back'").await, "About your payment to Tidewater North");
    let told: String = p.one("SELECT body FROM messages.message WHERE kind = 'payment_taken_back'").await;
    assert!(told.contains("Your bank has returned your payment of $20.00"), "{told}");
    let all: String = p.one("SELECT string_agg(subject || body || coalesce(html, ''), ' ') FROM messages.message WHERE kind <> 'way_changed'").await;
    assert!(all.contains("$50.00") && !all.contains("ending 4242"), "{all}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_will_be_charged_is_told_once_a_run_is_approved_and_not_charged_before(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let db = &p.app.pool;
    let ben = person(db, p.club, "Ben", "1990-01-01").await;
    email(db, ben, "ben@example.com").await;
    let (ada, ben) = (account(db, p.ada, p.club).await, account(db, ben, p.club).await);
    // The last run took as much from Ada as this one will, and less from Ben.
    for (account, minor) in [(ada, 5_000), (ben, 4_000)] {
        sqlx::query("INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, taken_minor, currency, state, cause, actor, settled_at) VALUES ($1, $2, $3, 'card', $4, $4, 'USD', 'paid', 'run', '{}', now())")
            .bind(Uuid::now_v7())
            .bind(p.club)
            .bind(account)
            .bind(minor)
            .execute(db)
            .await
            .unwrap();
    }
    let day = harbor::billing::settings::today("America/New_York") + chrono::Days::new(4);
    let runs = async |waits: bool| {
        let run = Uuid::now_v7();
        // The month of a run begins on its first day, which is rarely four days from now.
        sqlx::query("ALTER TABLE billing.run DROP CONSTRAINT IF EXISTS run_period_start_check").execute(db).await.unwrap();
        sqlx::query("INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, needs_approval, approved_by) VALUES ($1, $2, $3, $3 + 30, 'ready', '{}', $4, NULL)")
            .bind(run)
            .bind(p.club)
            .bind(day)
            .bind(waits)
            .execute(db)
            .await
            .unwrap();
        for account in [ada, ben] {
            sqlx::query("INSERT INTO billing.run_item (id, run_id, account_id, group_no, memberships, net_minor, tax_minor, total_minor, previous_minor, currency, how, lines, changes, odd) VALUES ($1, $2, $3, 1, '{}', 5000, 0, 5000, 5000, 'USD', 'card', '[]', '[]', '{}')")
                .bind(Uuid::now_v7())
                .bind(run)
                .bind(account)
                .execute(db)
                .await
                .unwrap();
        }
        run
    };
    let look = async || {
        p.app.run(Job::Remind, None).await.unwrap();
        go(&p).await;
        let mut sent: Vec<(String, String)> = log(&p).await.into_iter().map(|m| (m.0, m.2.unwrap())).collect();
        sent.sort();
        sent
    };
    let run = runs(true).await;
    assert!(look().await.is_empty(), "nobody approved it yet");
    sqlx::query("UPDATE billing.run SET approved_by = '{}' WHERE id = $1").bind(run).execute(db).await.unwrap();
    let told = [("payment_coming".to_string(), "ada@example.com".to_string()), ("payment_differs".into(), "ben@example.com".into())];
    assert_eq!(look().await, told);
    assert_eq!(look().await, told, "once");
    let differs: String = p.one("SELECT body FROM messages.message WHERE kind = 'payment_differs'").await;
    assert!(differs.contains("$50.00") && differs.contains("$40.00"), "{differs}");
    // Worked out again where nobody has to approve it: the same sums are not told twice, and it still waits for the day.
    sqlx::query("UPDATE billing.run SET state = 'dropped' WHERE id = $1").bind(run).execute(db).await.unwrap();
    let again = runs(false).await;
    assert_eq!(look().await, told);
    sqlx::query("UPDATE billing.run_item SET total_minor = 6000, net_minor = 6000 WHERE run_id = $1 AND account_id = $2")
        .bind(again)
        .bind(ada)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(look().await.len(), 3, "another sum is told, also without an approval");
    let boss = common::with_person(&p.app, &["billing.read", "billing.write", "billing.refund"]).await;
    let start = async || keyed(&boss, &format!("/v1/billing/runs/{again}"), Some(1), json!({ "action": "start" })).await;
    let r = start().await;
    assert_eq!((r.status.as_u16(), r.body["detail"].as_str().unwrap().contains("Members were told")), (409, true), "{}", r.body);
    sql(&p, "UPDATE messages.reminded SET due = current_date - 1").await;
    let r = start().await;
    assert_eq!(r.status, 200, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_paid_at_the_desk_gets_one_receipt(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    p.sends().await;
    let account = account(&p.app.pool, p.ada, p.club).await;
    owe(&p.app.pool, account, 5_000).await;
    let failed = card(&p, account, "declined").await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 0 })).await;
    let cash = json!([{ "method": "cash", "amount_minor": 5_000 }]);
    p.made("/v1/desk/payments", json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "payments": cash })).await;
    go(&p).await;
    assert_eq!(log(&p).await.into_iter().map(|m| m.0).collect::<Vec<_>>(), ["desk_payment"]);
    // The card had failed before that, and nobody is asked for what is paid.
    happens(&p, "payment.declined", ("payment", failed), json!({ "account_id": account, "code": "insufficient_funds" })).await;
    go(&p).await;
    let last = log(&p).await.pop().unwrap();
    assert_eq!((last.0.as_str(), last.1.as_str()), ("payment_short", "not_sent"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_is_reminded_of_once_and_only_while_it_is_still_so(pool: PgPool) {
    let t = Town::new(pool).await;
    let db = &t.app.pool;
    let staff = common::with_person(&t.app, &["messages.send", "settings.manage"]).await;
    let people = t.members(2).await;
    for (n, person) in people.iter().enumerate() {
        email(db, *person, &format!("member{n}@example.com")).await;
    }
    let s = t.add(&at(1, "18:00"), json!({ "capacity": 5 })).await;
    for who in &people {
        t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": who })).await;
    }
    let rule = json!({ "club_id": t.club, "sends_from": "2020-01-01T00:00:00Z", "quiet_from": "00:00:00", "quiet_until": "00:00:00", "most_a_day": 50, "price_days": 30, "postal": "1 Pier Road", "version": 0 });
    assert_eq!(staff.send("PUT", "/v1/message-rules", Some(rule)).await.status, 200);
    // As if all of it had been arranged three days ago, for a class in 24 hours.
    for q in [
        "UPDATE messages.club_rule SET sends_from = now() - interval '3 days'",
        "UPDATE bookings.booking SET created_at = now() - interval '3 days'",
        "UPDATE bookings.session SET ends_at = now() + interval '25 hours 1 minute', starts_at = now() + interval '24 hours 1 minute'",
        "UPDATE platform.outbox_event SET routed_at = now()",
    ] {
        sqlx::query(q).execute(db).await.unwrap();
    }
    for _ in 0..2 {
        t.app.run(Job::Remind, None).await.unwrap();
        t.app.run(Job::Route, None).await.unwrap();
    }
    let states = async || -> Vec<(String, String)> { sqlx::query_as("SELECT kind, state FROM messages.message ORDER BY id").fetch_all(db).await.unwrap() };
    let waiting = ("booking_reminder".to_string(), "waiting".to_string());
    assert_eq!(states().await, [waiting.clone(), waiting], "one each, for exactly a day ahead");
    // One gives the place up before it is due.
    sqlx::query("UPDATE bookings.booking SET state = 'cancelled', cancelled_at = now() WHERE person_id = $1").bind(people[0]).execute(db).await.unwrap();
    sqlx::query("UPDATE messages.message SET due_at = now()").execute(db).await.unwrap();
    t.app.run(Job::Send, None).await.unwrap();
    let mut ends: Vec<String> = states().await.into_iter().map(|s| s.1).collect();
    ends.sort();
    assert_eq!(ends, ["not_sent", "sent"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_changed_class_is_told_to_each_member_as_it_is_for_them(pool: PgPool) {
    let t = Town::new(pool).await;
    let db = &t.app.pool;
    let staff = common::with_person(&t.app, &["messages.send", "settings.manage"]).await;
    let people = t.members(2).await;
    for (n, person) in people.iter().enumerate() {
        email(db, *person, &format!("member{n}@example.com")).await;
    }
    let rule = json!({ "club_id": t.club, "sends_from": "2020-01-01T00:00:00Z", "quiet_from": "00:00:00", "quiet_until": "00:00:00", "most_a_day": 50, "price_days": 30, "postal": "1 Pier Road", "version": 0 });
    assert_eq!(staff.send("PUT", "/v1/message-rules", Some(rule)).await.status, 200);
    let lead = |n: usize| json!({ "instructor_id": t.coaches[n], "role": "lead" });
    let helps = |n: usize| json!({ "instructor_id": t.coaches[n], "role": "assistant" });
    let s = t.add(&at(5, "18:00"), json!({ "capacity": 1, "waitlist_size": 5, "space_id": t.room, "staff": [lead(0)] })).await;
    for who in &people {
        t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": who, "or_wait": true })).await;
    }
    let path = format!("/v1/schedule/sessions/{}", id(&s));
    // Kind, state and text of what the first (booked) and the second (waiting) are told by one change.
    let told = async |change: Value| -> Vec<(String, String, String)> {
        t.app.run(Job::Route, None).await.unwrap();
        sqlx::query("UPDATE messages.message SET test = true").execute(db).await.unwrap();
        let v = t.read(&s).await["version"].clone();
        let r = t.change("PATCH", &path, &v, change).await;
        assert_eq!(r.status, 200, "{}", r.body);
        t.app.run(Job::Route, None).await.unwrap();
        sqlx::query_as("SELECT kind, state, body FROM messages.message WHERE NOT test ORDER BY address").fetch_all(db).await.unwrap()
    };
    let kinds = |all: &[(String, String, String)]| all.iter().map(|m| (m.0.clone(), m.1.clone())).collect::<Vec<_>>();
    let sent = |a: &str, b: &str| vec![(a.to_string(), "sent".to_string()), (b.to_string(), "sent".to_string())];

    let all = told(json!({ "starts_local": at(5, "19:00"), "space_id": t.second_room })).await;
    assert_eq!(kinds(&all), sent("booking_changed", "waiting_changed"));
    for m in &all {
        assert!(m.2.contains("at 7:00 PM") && m.2.contains("at 6:00 PM") && m.2.contains("Room before"), "{}", m.2);
    }
    assert!(all[0].2.contains("The spot is still booked"), "{}", all[0].2);
    assert!(all[1].2.contains("still on the waitlist") && !all[1].2.contains("have your spot"), "{}", all[1].2);

    assert!(told(json!({ "staff": [lead(0), helps(1)] })).await.is_empty(), "an assistant is no news");
    let all = told(json!({ "staff": [helps(1)] })).await;
    assert_eq!(kinds(&all), sent("coach_off", "waiting_changed"));
    assert!(all[0].2.contains("a new coach has not been chosen yet"), "{}", all[0].2);
    let all = told(json!({ "staff": [lead(2)] })).await;
    assert_eq!(kinds(&all), sent("coach_changed", "waiting_changed"));
    assert!(!all[0].2.contains("Room before"), "{}", all[0].2);
}

/// A club that writes at any hour, and two members it reaches.
async fn two_who_hear(t: &Town) -> (Client, Vec<Uuid>) {
    let staff = common::with_person(&t.app, &["messages.send", "settings.manage"]).await;
    let people = t.members(2).await;
    for (n, person) in people.iter().enumerate() {
        email(&t.app.pool, *person, &format!("member{n}@example.com")).await;
    }
    let rule = json!({ "club_id": t.club, "sends_from": "2020-01-01T00:00:00Z", "quiet_from": "00:00:00", "quiet_until": "00:00:00", "most_a_day": 50, "price_days": 30, "postal": "1 Pier Road", "version": 0 });
    assert_eq!(staff.send("PUT", "/v1/message-rules", Some(rule)).await.status, 200);
    t.sql("UPDATE bookings.booking_rule SET opens_days = 60").await.unwrap();
    (staff, people)
}
/// Kind, reader, subject and text of all that was written since the last look.
async fn newly_told(t: &Town) -> Vec<(String, String, String, String)> {
    t.app.run(Job::Route, None).await.unwrap();
    let new = sqlx::query_as("SELECT kind, address, subject, body FROM messages.message WHERE NOT test AND state = 'sent' ORDER BY address, id")
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE messages.message SET test = true").execute(&t.app.pool).await.unwrap();
    new
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn several_classes_changed_at_once_are_one_message_to_each_member(pool: PgPool) {
    let t = Town::new(pool).await;
    let (staff, people) = two_who_hear(&t).await;
    let day = |n: i64| town::today() + chrono::Duration::days(n);
    let body = json!({ "activity_id": t.class, "club_id": t.club, "space_id": t.room, "weekdays": [day(2).weekday().number_from_monday()], "at_time": "18:00", "starts_on": day(2), "weeks_ahead": 5,
        "publishes": true, "staff": [{ "instructor_id": t.coaches[0] }] });
    let pattern = t.made("/v1/schedule/patterns", body).await["pattern"].clone();
    let weeks = t.get(&format!("/v1/schedule?club_id={}&from={}&to={}", t.club, day(0), day(34))).await["sessions"].clone();
    let weeks = weeks.as_array().unwrap();
    assert_eq!(weeks.len(), 5);
    // The first is on all five weeks, the second on one.
    for (who, on) in [(0, 5), (1, 1)] {
        for s in &weeks[..on] {
            t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": people[who] })).await;
        }
    }
    let told = async || newly_told(&t).await;
    let who = |all: &[(String, String, String, String)]| all.iter().map(|m| (m.0.clone(), m.1.clone())).collect::<Vec<_>>();
    let both = |a: &str, b: &str| vec![(a.to_string(), "member0@example.com".to_string()), (b.to_string(), "member1@example.com".to_string())];
    told().await;

    let path = format!("/v1/schedule/patterns/{}", id(&pattern));
    let r = t.change("PATCH", &path, &pattern["version"], json!({ "from": day(0), "at_time": "19:00", "space_id": t.second_room })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let all = told().await;
    assert_eq!(who(&all), both("classes_changed", "booking_changed"), "{all:?}");
    assert!(all[0].2.starts_with("Class update: Row is now every ") && all[0].2.contains(" at 7:00 PM in Studio 2 from "), "{}", all[0].2);
    assert!(all[0].3.contains("5 classes, Studio 2, was at 6:00 PM, in Studio 1") && all[0].3.matches("Row").count() == 1, "{}", all[0].3);
    assert_eq!(t.events("booking.session_changed").await.len(), 6, "each change is still written down");
    assert!(told().await.is_empty(), "once is enough");

    // Whoever switched off one of the kinds hears nothing of it here either.
    let off = json!({ "switched_on": false, "email": true, "sms": false, "any_hour": true, "version": 0 });
    let v = t.get(&format!("/v1/schedule/patterns?club_id={}", t.club)).await[0]["version"].clone();
    assert_eq!(staff.send("PUT", "/v1/message-kinds/booking_changed", Some(off)).await.status, 200);
    let r = t.change("PATCH", &path, &v, json!({ "from": day(0), "at_time": "20:00" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(told().await.is_empty());

    // The coach is replaced on two weeks at once. A third is given away without telling.
    let mut classes = Vec::new();
    for s in &weeks[..3] {
        t.made(
            &format!("/v1/instructors/{}/away", t.coaches[0]),
            json!({ "first_day": s["starts_local"].as_str().unwrap()[..10], "last_day": s["starts_local"].as_str().unwrap()[..10], "reason": "Away" }),
        )
        .await;
        let v = t.read(s).await["version"].clone();
        classes.push(json!({ "session_id": s["id"], "version": v, "action": "assign", "instructor_id": t.coaches[1], "tell_coaches": false, "tell_members": classes.len() != 1 }));
    }
    let done = t.made("/v1/schedule/uncovered", json!({ "classes": classes })).await;
    assert_eq!(done["done"], 3, "{done}");
    let all = told().await;
    assert_eq!(who(&all), both("classes_changed", "coach_changed"), "{all:?}");
    assert!(all[0].2 == "Class update: 2 classes have changed" && all[0].3.matches("now with Omar").count() == 2, "{all:?}");

    t.made(&format!("{path}/end"), json!({ "last_day": day(2), "reason": "Low season" })).await;
    let all = told().await;
    assert_eq!(who(&all), [("classes_changed".to_string(), "member0@example.com".to_string())], "{all:?}");
    assert!(all[0].2.ends_with(" is cancelled") && all[0].3.contains("2 classes, cancelled") && all[0].3.contains("Low season"), "{all:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn classes_that_move_again_together_are_told_with_the_start_each_was_booked_at(pool: PgPool) {
    let t = Town::new(pool).await;
    let (_, people) = two_who_hear(&t).await;
    let day = |n: i64| town::today() + chrono::Duration::days(n);
    let body = json!({ "activity_id": t.class, "club_id": t.club, "space_id": t.room, "weekdays": [day(2).weekday().number_from_monday()], "at_time": "18:00", "starts_on": day(2), "weeks_ahead": 2,
        "publishes": true, "staff": [{ "instructor_id": t.coaches[0] }] });
    let pattern = t.made("/v1/schedule/patterns", body).await["pattern"].clone();
    let weeks = t.get(&format!("/v1/schedule?club_id={}&from={}&to={}", t.club, day(0), day(13))).await["sessions"].clone();
    assert_eq!(weeks.as_array().unwrap().len(), 2);
    let book = async |who: Uuid, week: usize| t.made("/v1/bookings", json!({ "session_id": weeks[week]["id"], "person_id": who })).await;
    let moves = async |from: chrono::NaiveDate, to: &str| {
        let v = t.get(&format!("/v1/schedule/patterns?club_id={}", t.club)).await[0]["version"].clone();
        let r = t.change("PATCH", &format!("/v1/schedule/patterns/{}", id(&pattern)), &v, json!({ "from": from, "at_time": to })).await;
        assert_eq!(r.status, 200, "{}", r.body);
        newly_told(&t).await
    };
    book(people[0], 0).await;
    book(people[0], 1).await;
    newly_told(&t).await;

    // Only the second week moves. Whoever books both now knows one at six and one at seven.
    let all = moves(day(9), "19:00").await;
    assert_eq!(all.iter().map(|m| (m.0.as_str(), m.1.as_str())).collect::<Vec<_>>(), [("booking_changed", "member0@example.com")], "{all:?}");
    book(people[1], 0).await;
    book(people[1], 1).await;
    newly_told(&t).await;

    // Both move. The first booked both at six and reads one line. The second reads the start of each.
    let both = [("classes_changed", "member0@example.com"), ("classes_changed", "member1@example.com")];
    let all = moves(day(0), "20:00").await;
    assert_eq!(all.iter().map(|m| (m.0.as_str(), m.1.as_str())).collect::<Vec<_>>(), both, "{all:?}");
    assert!(all[0].3.contains("2 classes, Studio 1, was at 6:00 PM") && !all[0].3.contains("7:00 PM"), "{}", all[0].3);
    assert!(all[1].3.matches("was at 6:00 PM").count() == 1 && all[1].3.matches("was at 7:00 PM").count() == 1, "{}", all[1].3);

    // Back at six, the first has the start they booked, so both read the one it had last. The second week of the other was booked at seven.
    let all = moves(day(0), "18:00").await;
    assert_eq!(all.iter().map(|m| (m.0.as_str(), m.1.as_str())).collect::<Vec<_>>(), both, "{all:?}");
    assert!(all[0].3.contains("2 classes, Studio 1, was at 8:00 PM") && !all[0].3.contains("was at 6:00 PM"), "{}", all[0].3);
    assert!(all[1].3.matches("was at 8:00 PM").count() == 1 && all[1].3.matches("was at 7:00 PM").count() == 1, "{}", all[1].3);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_in_a_third_room_is_told_with_the_start_booked_and_no_room_before(pool: PgPool) {
    let t = Town::new(pool).await;
    let (_, people) = two_who_hear(&t).await;
    let third = t.space("Studio 3").await;
    let book = async |session: &Value, who: Uuid| t.made("/v1/bookings", json!({ "session_id": session["id"], "person_id": who })).await;

    // One class.
    let one = t.add(&at(5, "18:00"), json!({ "space_id": t.room })).await;
    let moves = async |to: &str, room: &str| {
        let to = json!({ "starts_local": at(5, to), "space_id": room });
        let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&one)), &t.read(&one).await["version"], to).await;
        assert_eq!(r.status, 200, "{}", r.body);
        newly_told(&t).await
    };
    book(&one, people[0]).await;
    newly_told(&t).await;
    let all = moves("19:00", &t.second_room).await;
    assert!(all.len() == 1 && all[0].3.contains("Room before") && all[0].3.contains("Studio 1"), "{all:?}");
    let all = moves("20:00", &third).await;
    assert_eq!((all.len(), all[0].0.as_str()), (1, "booking_changed"), "{all:?}");
    let text = &all[0].3;
    assert!(text.contains("at 8:00 PM") && text.contains("at 6:00 PM") && text.contains("Studio 3"), "{text}");
    assert!(!text.contains("Room before") && !text.contains("Studio 1") && !text.contains("Studio 2"), "{text}");

    // Two weeks of a class at once. The second member books when it has moved once.
    let day = |n: i64| town::today() + chrono::Duration::days(n);
    let body = json!({ "activity_id": t.class, "club_id": t.club, "space_id": t.room, "weekdays": [day(2).weekday().number_from_monday()], "at_time": "18:00", "starts_on": day(2), "weeks_ahead": 2,
        "publishes": true, "staff": [{ "instructor_id": t.coaches[0] }] });
    let pattern = t.made("/v1/schedule/patterns", body).await["pattern"].clone();
    let weeks = t.get(&format!("/v1/schedule?club_id={}&from={}&to={}", t.club, day(0), day(13))).await["sessions"].clone();
    let weeks: Vec<&Value> = weeks.as_array().unwrap().iter().filter(|s| s["id"] != one["id"]).collect();
    assert_eq!(weeks.len(), 2);
    let moves = async |to: &str, room: &str| {
        let v = t.get(&format!("/v1/schedule/patterns?club_id={}", t.club)).await[0]["version"].clone();
        let to = json!({ "from": day(0), "at_time": to, "space_id": room });
        let r = t.change("PATCH", &format!("/v1/schedule/patterns/{}", id(&pattern)), &v, to).await;
        assert_eq!(r.status, 200, "{}", r.body);
        newly_told(&t).await
    };
    for &s in &weeks {
        book(s, people[0]).await;
    }
    newly_told(&t).await;
    moves("19:00", &t.second_room).await;
    for &s in &weeks {
        book(s, people[1]).await;
    }
    newly_told(&t).await;
    let all = moves("20:00", &third).await;
    assert_eq!(
        all.iter().map(|m| (m.0.as_str(), m.1.as_str())).collect::<Vec<_>>(),
        [("classes_changed", "member0@example.com"), ("classes_changed", "member1@example.com")],
        "{all:?}"
    );
    assert!(all[0].2.contains("at 8:00 PM in Studio 3") && all[0].3.contains("2 classes, Studio 3, was at 6:00 PM"), "{all:?}");
    assert!(!all[0].3.contains("Studio 1") && !all[0].3.contains("Studio 2"), "{}", all[0].3);
    assert!(all[1].3.contains("2 classes, Studio 3, was at 7:00 PM, in Studio 2"), "{}", all[1].3);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_club_switched_off_decides_how_several_changes_are_told(pool: PgPool) {
    let t = Town::new(pool).await;
    let (staff, people) = two_who_hear(&t).await;
    let day = |n: i64| town::today() + chrono::Duration::days(n);
    let weekday = |n: i64| day(n).weekday().number_from_monday();
    let body = json!({ "activity_id": t.class, "club_id": t.club, "space_id": t.room, "weekdays": [weekday(2), weekday(3)], "at_time": "18:00", "starts_on": day(2), "weeks_ahead": 3,
        "publishes": true, "staff": [{ "instructor_id": t.coaches[0] }] });
    let pattern = t.made("/v1/schedule/patterns", body).await["pattern"].clone();
    let path = format!("/v1/schedule/patterns/{}", id(&pattern));
    let classes = t.get(&format!("/v1/schedule?club_id={}&from={}&to={}", t.club, day(0), day(20))).await["sessions"].clone();
    let on = |n: i64| classes.as_array().unwrap().iter().find(|s| s["starts_local"].as_str().unwrap().starts_with(&day(n).to_string())).unwrap()["id"].clone();
    // The first has three classes on the one day and all three on the other, the second only the last two.
    for (who, days) in [(0, &[2, 9, 16, 3, 10, 17][..]), (1, &[10, 17][..])] {
        for n in days {
            t.made("/v1/bookings", json!({ "session_id": on(*n), "person_id": people[who] })).await;
        }
    }
    newly_told(&t).await;
    let off = json!({ "switched_on": false, "email": true, "sms": false, "any_hour": true, "version": 0 });

    // One day is given up and the other moves. The club does not write about what moves.
    assert_eq!(staff.send("PUT", "/v1/message-kinds/booking_changed", Some(off.clone())).await.status, 200);
    let r = t.change("PATCH", &path, &pattern["version"], json!({ "from": day(0), "weekdays": [weekday(3)], "at_time": "19:00" })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!((&r.body["cancelled"], &r.body["changed"]), (&json!(3), &json!(3)), "{}", r.body);
    let all = newly_told(&t).await;
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!((all[0].0.as_str(), all[0].1.as_str()), ("classes_changed", "member0@example.com"));
    assert!(all[0].2.ends_with(" is cancelled") && all[0].3.contains("3 classes, cancelled") && !all[0].3.contains("7:00 PM"), "{all:?}");

    // Without the one message about several classes, each is told by its own.
    assert_eq!(staff.send("PUT", "/v1/message-kinds/classes_changed", Some(off)).await.status, 200);
    let done = t.made(&format!("{path}/end"), json!({ "last_day": day(3), "reason": "Low season" })).await;
    assert_eq!(done["cancelled"], 2, "{done}");
    let all = newly_told(&t).await;
    let who = all.iter().map(|m| (m.0.as_str(), m.1.as_str())).collect::<Vec<_>>();
    let (first, second) = (("class_cancelled", "member0@example.com"), ("class_cancelled", "member1@example.com"));
    assert_eq!(who, [first, first, second, second], "{all:?}");
    assert!(all[0].2 != all[1].2 && all[2].2 != all[3].2, "one for each class: {all:?}");
    assert!(newly_told(&t).await.is_empty(), "once is enough");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paper_is_reminded_of_once_and_the_copy_comes_by_mail(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let waiver = p.template("waiver", "Waiver", "At your own risk, {{full_name}}.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": waiver, "age_to": 17 })).await;
    p.made(&format!("/v1/people/{}/sign-links", p.leo), json!({ "address": "https://harbor.example.com", "send": true })).await;
    assert_eq!(log(&p).await[0].0, "guardian_asked");
    sql(&p, "UPDATE messages.club_rule SET sends_from = now() - interval '9 days'").await;
    sql(&p, "UPDATE documents.sign_link SET created_at = now() - interval '4 days'").await;
    for _ in 0..3 {
        p.app.run(Job::Remind, None).await.unwrap();
        go(&p).await;
        // Even as the reminder itself grows old.
        sql(&p, "UPDATE documents.sign_link SET created_at = created_at - interval '3 days'").await;
    }
    let kinds = async || log(&p).await.into_iter().map(|m| m.0).collect::<Vec<_>>();
    assert_eq!(kinds().await, ["guardian_asked", "paper_reminder"]);
    let link = async || {
        let text = newest(&p).await["text"].as_str().unwrap().to_string();
        let url = text.split_whitespace().find(|w| w.contains("/sign#")).unwrap().to_string();
        Client::new(&p.app).with("x-harbor-link", url.split_once('#').unwrap().1)
    };
    let phone = link().await;
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    let body = json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": "Ada Moss", "agreed": true, "may_sign": true });
    agrees(&phone).await;
    assert_eq!(phone.send("POST", "/v1/sign", Some(body.clone())).await.status, 200);
    go(&p).await;
    assert_eq!(kinds().await, ["guardian_asked", "paper_reminder", "paper_signed"]);
    // The copy can be read and nothing can be signed with it.
    let copy = link().await;
    let page = copy.get("/v1/sign").await.body;
    assert_eq!((&page["finished"], page["papers"].as_array().unwrap().len()), (&json!(true), 1));
    let doc = page["papers"][0]["document_id"].as_str().unwrap();
    assert!(copy.get(&format!("/v1/sign/copies/{doc}")).await.bytes.starts_with(b"%PDF"));
    copy.send("POST", "/v1/sign", Some(body)).await;
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 1);
    // And it ends with the right to sign.
    sql(&p, "UPDATE people.relationship SET ends_on = current_date - 2").await;
    assert_eq!(copy.get("/v1/sign").await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_is_reminded_of_once_whatever_day_it_was_kept_under(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let waiver = p.template("waiver", "Waiver", "At your own risk, {{full_name}}.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": waiver, "age_to": 17 })).await;
    p.made(&format!("/v1/people/{}/sign-links", p.leo), json!({ "address": "https://harbor.example.com", "send": true })).await;
    sql(&p, "UPDATE messages.club_rule SET sends_from = now() - interval '9 days'").await;
    // Eight in the evening, five days ago at the club. In UTC it was the next day.
    sql(&p, "UPDATE documents.sign_link SET created_at = ((now() AT TIME ZONE 'America/New_York')::date - 5 + time '20:00') AT TIME ZONE 'America/New_York'")
        .await;
    let told = async || p.one::<i64>("SELECT count(*) FROM platform.outbox_event WHERE type = 'sign_link.waiting'").await;
    p.app.run(Job::Remind, None).await.unwrap();
    assert_eq!(told().await, 1);
    assert!(p.one::<bool>("SELECT due::date = platform.today(NULL) - 5 FROM messages.reminded WHERE kind = 'paper_reminder'").await);
    sql(&p, "UPDATE messages.reminded SET due = (due::date + 1)::text WHERE kind = 'paper_reminder'").await;
    p.app.run(Job::Remind, None).await.unwrap();
    assert_eq!(told().await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_test_goes_to_nobody_but_yourself(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let ask = json!({ "club_id": p.club, "language": "en" });
    assert_eq!(p.by_key().await.post("/v1/message-kinds/welcome/test", ask.clone()).await.status, 403, "a key has no mailbox");
    let marta = Browser::staff(&p.app, "marta@example.com", &[("Administrator", None)]).await;
    let r = marta.post("/v1/message-kinds/welcome/test", ask).await;
    assert_eq!((r.status.as_u16(), &r.body["address"]), (201, &json!("marta@example.com")), "{}", r.body);
    p.app.run(Job::Send, None).await.unwrap();
    assert_eq!(log(&p).await, [("welcome".into(), "sent".into(), Some("marta@example.com".into()))]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_morning_message_to_staff_counts_and_names_nobody(pool: PgPool) {
    let p = place(pool).await;
    Browser::staff(&p.app, "marta@example.com", &[("Front desk", None)]).await;
    // It counts what waits at every club, so whoever works at one of them is not told.
    Browser::staff(&p.app, "kai@example.com", &[("Front desk", Some(vec![p.other_club]))]).await;
    sql(&p, "INSERT INTO messages.message (id, person_id, kind, channel, address, subject, body, state, due_at) SELECT gen_random_uuid(), id, 'welcome', 'email', 'ada@example.com', 'Hi', 'Hi', 'failed', now() FROM people.person WHERE first_name = 'Ada'").await;
    // At noon wherever this runs.
    let hour: i32 = p.one("SELECT extract(hour FROM now() AT TIME ZONE 'UTC')::int").await;
    sqlx::query("UPDATE platform.club SET time_zone = $1").bind(format!("Etc/GMT{:+}", hour - 12)).execute(&p.app.pool).await.unwrap();
    p.app.run(Job::Remind, None).await.unwrap();
    go(&p).await;
    assert_eq!(log(&p).await.len(), 1, "it is off until somebody switches it on");
    let on = json!({ "switched_on": true, "email": true, "sms": false, "any_hour": true, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/message-kinds/staff_day", Some(on)).await.status, 200);
    for _ in 0..2 {
        p.app.run(Job::Remind, None).await.unwrap();
        go(&p).await;
    }
    let all = log(&p).await;
    let to = |who: &str| all.iter().filter(|m| m.0 == "staff_day" && m.1 == "sent" && m.2.as_deref() == Some(who)).count();
    assert_eq!((to("marta@example.com"), to("kai@example.com")), (1, 0), "{all:?}");
    let body: String = p.one("SELECT body FROM messages.message WHERE kind = 'staff_day'").await;
    assert!(body.contains("since yesterday: 1") && !body.contains("Ada"), "{body}");
}
