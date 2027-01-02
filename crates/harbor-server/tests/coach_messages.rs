//! What coaches are told when a class goes from one to another, and that nobody hears of it when the tick is off.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use chrono::{Datelike, Duration};
use common::{Browser, Client, with_key, with_person};
use harbor::app::Job;
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

const SETTLE: &str = "/v1/schedule/uncovered";

/// Links every coach to a sign in with an address of their own, and lets Harbor send to an outbox.
async fn begin(t: &Town) -> Client {
    for (n, name) in ["Maya Reed", "Omar Vance", "Ines Marsh"].iter().enumerate() {
        t.sql(&format!(
            "WITH u AS (INSERT INTO platform.staff_user (id, name, email) VALUES (gen_random_uuid(), '{name}', 'coach{n}@example.com') RETURNING id)
             UPDATE bookings.instructor SET staff_user_id = (SELECT id FROM u) WHERE id = '{}'",
            t.coaches[n]
        ))
        .await
        .unwrap();
    }
    let writer = with_person(&t.app, &["messages.send", "settings.manage", "webhooks.manage"]).await;
    let setup = json!({ "address": "https://harbor.example.com", "links": {}, "language": "en", "version": 1 });
    assert_eq!(writer.send("PUT", "/v1/message-setup", Some(setup)).await.status, 200);
    writer
}
fn by(coach: &str) -> Value {
    json!([{ "instructor_id": coach }])
}
async fn maya_is_ill(t: &Town, days: i64) {
    let day = |n| (today() + Duration::days(n)).to_string();
    t.made(&format!("/v1/instructors/{}/away", t.coaches[0]), json!({ "first_day": day(1), "last_day": day(days), "reason": "Broken wrist" })).await;
}
/// Kind, reader, state and subject of all that was written since the last look.
async fn told(t: &Town) -> Vec<(String, String, String, String)> {
    t.app.run(Job::Route, None).await.unwrap();
    let new = sqlx::query_as("SELECT kind, address, state, subject FROM messages.message WHERE NOT test ORDER BY kind, address")
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
    t.sql("UPDATE messages.message SET test = true").await.unwrap();
    new
}
async fn texts(t: &Town) -> String {
    let all: Vec<String> = sqlx::query_scalar("SELECT subject || ' ' || preview || ' ' || body || ' ' || coalesce(html, '') FROM messages.message")
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
    all.join("\n")
}
fn who(all: &[(String, String, String, String)]) -> Vec<(&str, &str)> {
    all.iter().map(|m| (m.0.as_str(), m.1.as_str())).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_hears_of_what_was_done_without_telling(pool: PgPool) {
    let t = Town::new(pool).await;
    let writer = begin(&t).await;
    let hook = json!({ "name": "Books", "url": "https://books.invalid/hook", "events": ["session.covered", "cover.asked"] });
    assert_eq!(writer.send("POST", "/v1/webhooks", Some(hook)).await.status, 201);
    let maya = by(&t.coaches[0]);
    let (a, b) = (t.add(&at(3, "09:00"), json!({ "staff": maya })).await, t.add(&at(3, "14:00"), json!({ "staff": maya })).await);
    maya_is_ill(&t, 5).await;
    // One that is given away and one that is asked for, both without the tick.
    let classes = json!([
        { "session_id": id(&a), "version": a["version"], "action": "assign", "instructor_id": t.coaches[1] },
        { "session_id": id(&b), "version": b["version"], "action": "ask", "ask": [t.coaches[1], t.coaches[2]] },
    ]);
    t.made(SETTLE, json!({ "classes": classes })).await;
    assert_eq!(t.events("session.covered").await.len() + t.events("cover.asked").await.len(), 2, "what happened is written down all the same");
    assert_eq!(told(&t).await, []);
    let handed: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.webhook_delivery").fetch_one(&t.app.pool).await.unwrap();
    assert_eq!(handed, 2, "a program that listens hears of both");

    // An event that says nothing about telling is sent as ever, and one that says no is not, whatever it is about.
    for (tell, wanted) in [(json!({}), 1), (json!({ "tell": true }), 1), (json!({ "tell": false }), 0)] {
        let mut data = json!({ "club_id": t.club, "session_id": id(&a), "instructor_id": t.coaches[1], "instead_of": [] });
        data.as_object_mut().unwrap().extend(tell.as_object().unwrap().clone());
        let mut tx = t.app.pool.begin().await.unwrap();
        harbor::change::event(&mut tx, &common::actor(), "session.covered", ("session", id(&a).parse().unwrap()), 1, data).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(told(&t).await.len(), wanted, "{tell}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_coach_who_was_asked_takes_it_and_the_others_hear_who_teaches(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let s = t.add(&at(3, "16:30"), json!({ "staff": by(&t.coaches[0]) })).await;
    maya_is_ill(&t, 5).await;
    let ask = json!({ "session_id": id(&s), "version": s["version"], "action": "ask", "ask": [t.coaches[1], t.coaches[2]], "tell_coaches": true });
    let done = t.made(SETTLE, json!({ "classes": [ask] })).await;
    assert_eq!(done["classes"][0]["told_coaches"], 2);
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_asked", "coach1@example.com"), ("cover_asked", "coach2@example.com")]);
    assert!(now.iter().all(|m| m.2 == "sent" && m.3.starts_with("You are asked to cover Row on ") && m.3.ends_with(" at 4:30 PM")), "{now:?}");
    let said = texts(&t).await;
    assert!(said.contains("https://harbor.example.com/my-day") && said.contains("Take it"), "{said}");

    Browser::staff(&t.app, "boss@example.com", &[]).await;
    let omar = Browser::staff(&t.app, "coach1@example.com", &[("Coach", None)]).await;
    let day = omar.get("/v1/my-day").await.body;
    assert_eq!((day["covers"].as_array().unwrap().len(), &day["news"]), (1, &json!([])), "what they are asked stands under what they could take");
    let taken = omar.post(&format!("/v1/cover/{}/take", id(&day["covers"][0])), json!({ "instructor_id": t.coaches[1] })).await;
    assert_eq!(taken.status, 200, "{}", taken.body);
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_taken", "coach0@example.com"), ("cover_taken", "coach2@example.com")], "and not whoever took it");
    assert!(now.iter().all(|m| m.3.starts_with("Omar teaches Row on ")), "{now:?}");
    let said = texts(&t).await.to_lowercase();
    assert!(!said.contains("wrist") && !said.contains("away") && !said.contains(" ill") && !said.contains("maya cannot"), "{said}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_classes_settled_at_once_are_one_message_to_each(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let mut classes = Vec::new();
    for hour in 9..14 {
        let s = t.add(&at(3, &format!("{hour:02}:00")), json!({ "staff": by(&t.coaches[0]) })).await;
        let (to, tell) = (if hour < 12 { 1 } else { 2 }, hour != 13);
        classes.push(json!({ "session_id": id(&s), "version": s["version"], "action": "assign", "instructor_id": t.coaches[to], "tell_coaches": tell }));
    }
    maya_is_ill(&t, 5).await;
    t.made(SETTLE, json!({ "classes": classes })).await;
    let now = told(&t).await;
    let wanted = [
        ("cover_given", "coach1@example.com", "You are teaching 3 classes"),
        ("cover_given", "coach2@example.com", "You are teaching Row on "),
        ("cover_lost", "coach0@example.com", "4 classes: given to Omar and Ines"),
    ];
    assert_eq!(now.len(), 3, "{now:?}");
    for (m, w) in now.iter().zip(wanted) {
        assert!((m.0.as_str(), m.1.as_str()) == (w.0, w.1) && m.3.starts_with(w.2), "{m:?}");
    }
    let lost: String = sqlx::query_scalar("SELECT body FROM messages.message WHERE kind = 'cover_lost'").fetch_one(&t.app.pool).await.unwrap();
    assert_eq!((lost.matches("now Omar").count(), lost.matches("now Ines").count()), (3, 1), "each class with who teaches it: {lost}");
    assert!(!lost.contains("1:00 PM"), "the one that was settled without telling: {lost}");
    t.app.run(Job::Route, None).await.unwrap();
    assert_eq!(told(&t).await, [], "once is enough");
}

/// Maya's classes on one day, each given to Omar.
async fn given_to_omar(t: &Town, hours: std::ops::Range<i32>) -> Vec<Value> {
    let mut classes = Vec::new();
    for hour in hours {
        let s = t.add(&at(3, &format!("{hour:02}:00")), json!({ "staff": by(&t.coaches[0]) })).await;
        classes.push(json!({ "session_id": id(&s), "version": s["version"], "action": "assign", "instructor_id": t.coaches[1], "tell_coaches": true }));
    }
    maya_is_ill(t, 5).await;
    classes
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn classes_settled_in_parts_are_one_message_after_the_last(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let classes = given_to_omar(&t, 9..15).await;
    let set = Uuid::now_v7();
    for (n, part) in classes.chunks(2).enumerate() {
        let r = t.made(SETTLE, json!({ "classes": part, "set": { "id": set, "more": n < 2 } })).await;
        assert_eq!(r["done"], 2);
        if n < 2 {
            assert_eq!(told(&t).await, [], "nobody hears of a part");
        }
    }
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_given", "coach1@example.com"), ("cover_lost", "coach0@example.com")]);
    assert!(now.iter().all(|m| m.3.contains("6 classes")), "{now:?}");
    assert_eq!(told(&t).await, []);
    assert_eq!(t.events("cover.settled").await.len(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_page_closed_halfway_leaves_what_is_done_and_coaches_hear_of_that(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let classes = given_to_omar(&t, 9..14).await;
    let part = |n: usize, more: bool, set: Uuid| json!({ "classes": classes[n..n + 1], "set": { "id": set, "more": more } });
    let set = Uuid::now_v7();
    t.made(SETTLE, part(0, true, set)).await;
    t.made(SETTLE, part(1, true, set)).await;
    assert_eq!(t.get(&format!("{SETTLE}?club_id={}", t.club)).await["total"], 3, "the list has the rest");
    assert_eq!(told(&t).await, []);
    let late = "UPDATE bookings.settling SET touched_at = touched_at - interval '5 minutes'";
    t.sql(late).await.unwrap();
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_given", "coach1@example.com"), ("cover_lost", "coach0@example.com")]);
    assert!(now.iter().all(|m| m.3.contains("2 classes")), "{now:?}");

    // What comes for the same set later is told too, and nobody hears twice of a class.
    t.made(SETTLE, part(2, true, set)).await;
    t.made(SETTLE, part(3, false, set)).await;
    let now = told(&t).await;
    assert!(now.len() == 2 && now.iter().all(|m| m.3.contains("2 classes")), "{now:?}");

    // Of a set in which nothing could be settled nobody hears.
    let mut stale = classes[4].clone();
    stale["version"] = json!(99);
    assert_eq!(t.made(SETTLE, json!({ "classes": [stale], "set": { "id": Uuid::now_v7(), "more": true } })).await["refused"], 1);
    t.sql(late).await.unwrap();
    assert_eq!(told(&t).await, []);
    assert_eq!(t.number("SELECT count(*) FROM bookings.settling WHERE ended_at IS NULL").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_coach_reads_it_in_their_language_and_on_their_own_day(pool: PgPool) {
    let t = Town::new(pool).await;
    let writer = begin(&t).await;
    // The club wrote this message in Spanish.
    let text = json!({ "subject": "Vas a dar {{what}}", "preview": "", "blocks": [{ "type": "text", "text": "{{classes}}" }], "sms": "" });
    t.sql(&format!(
        "INSERT INTO messages.text_version (id, kind, language, number, text, published_at) VALUES (gen_random_uuid(), 'cover_given', 'es', 1, '{text}', now())"
    ))
    .await
    .unwrap();
    drop(writer);
    Browser::staff(&t.app, "boss@example.com", &[]).await;
    let omar = Browser::staff(&t.app, "coach1@example.com", &[("Coach", None)]).await;
    assert_eq!(omar.get("/v1/session/language").await.body["language"], Value::Null);
    assert_eq!(omar.send("PUT", "/v1/session/language", None, Some(json!({ "language": "es" }))).await.status, 200);
    assert_eq!(omar.get("/v1/session/language").await.body["language"], "es");
    assert_eq!(omar.send("PUT", "/v1/session/language", None, Some(json!({ "language": "Spanish" }))).await.status, 422);
    assert_eq!(with_key(&t.app, &["schedule.own"]).await.get("/v1/session/language").await.status, 403, "a key is nobody");

    let s = t.add(&at(3, "09:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    let give = async |s: &Value, to: usize| {
        let now = t.read(s).await;
        let body = json!({ "staff": by(&t.coaches[to]), "tell_coaches": true });
        let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(s)), &now["version"], body).await;
        assert_eq!(r.status, 200, "{}", r.body);
        t.app.run(Job::Route, None).await.unwrap();
    };
    give(&s, 1).await;
    let news = async || omar.get("/v1/my-day").await.body["news"].clone();
    let seen = news().await;
    assert_eq!((seen.as_array().unwrap().len(), &seen[0]["kind"]), (1, &json!("cover_given")));
    assert!(seen[0]["text"].as_str().unwrap().starts_with("Vas a dar Row"), "{seen}");
    // It is overtaken when the class goes on to somebody else, and what is true now stands there.
    give(&s, 2).await;
    let seen = news().await;
    assert_eq!(
        (seen.as_array().unwrap().len(), &seen[0]["kind"], &seen[0]["text"].as_str().unwrap().contains("given to Ines")),
        (1, &json!("cover_lost"), &true),
        "{seen}"
    );
    // Nobody reads it on the day of somebody else, and it goes when the class is over.
    let other = t.get(&format!("/v1/my-day?instructor_id={}", t.coaches[1])).await;
    assert_eq!(other["news"], json!([]));
    t.sql("UPDATE bookings.session SET starts_at = now() - interval '2 hours', ends_at = now() - interval '1 hour'").await.unwrap();
    assert_eq!(news().await, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_overtaken_before_it_goes_out_is_not_sent(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let s = t.add(&at(3, "09:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    let ask = json!({ "session_id": id(&s), "version": s["version"], "action": "ask", "ask": [t.coaches[1], t.coaches[2]], "tell_coaches": true });
    maya_is_ill(&t, 5).await;
    t.made(SETTLE, json!({ "classes": [ask] })).await;
    t.app.run(Job::Route, None).await.unwrap();
    // As if they still waited to be sent while the class was cancelled.
    t.sql("UPDATE messages.message SET state = 'waiting', due_at = now(), sent_at = NULL").await.unwrap();
    t.sql("UPDATE bookings.session SET state = 'cancelled', cancel_reason = 'No coach'").await.unwrap();
    t.app.run(Job::Send, None).await.unwrap();
    let states: Vec<String> = sqlx::query_scalar("SELECT DISTINCT state FROM messages.message").fetch_all(&t.app.pool).await.unwrap();
    assert_eq!(states, ["not_sent"]);
    // Whoever cannot sign in any more is not written to.
    Browser::staff(&t.app, "boss@example.com", &[]).await;
    let of: Uuid = t.coaches[1].parse().unwrap();
    sqlx::query("UPDATE platform.staff_user SET disabled_at = now() WHERE id = (SELECT staff_user_id FROM bookings.instructor WHERE id = $1)")
        .bind(of)
        .execute(&t.app.pool)
        .await
        .unwrap();
    let s = t.add(&at(4, "09:00"), json!({})).await;
    let ask = json!({ "session_id": id(&s), "version": s["version"], "action": "ask", "ask": [t.coaches[1], t.coaches[2]], "tell_coaches": true });
    let done = t.made(SETTLE, json!({ "classes": [ask] })).await;
    assert_eq!(done["classes"][0]["told_coaches"], 1);
    t.sql("DELETE FROM messages.message").await.unwrap();
    assert_eq!(who(&told(&t).await), [("cover_asked", "coach2@example.com")]);
}

async fn staffed(t: &Town, s: &Value, staff: Value, with: Value) -> Value {
    let now = t.read(s).await;
    let mut body = json!({ "staff": staff });
    body.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
    let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(s)), &now["version"], body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_coach_who_is_taken_off_hears_of_it_once(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let (maya, omar) = (&t.coaches[0], &t.coaches[1]);
    let two = json!([{ "instructor_id": maya }, { "instructor_id": omar, "role": "assistant" }]);
    let tell = json!({ "tell_coaches": true });
    let a = t.add(&at(3, "09:00"), json!({ "staff": by(maya) })).await;
    staffed(&t, &a, json!([]), json!({})).await;
    assert_eq!(told(&t).await, [], "nobody chose to tell");
    staffed(&t, &a, by(maya), json!({})).await;
    staffed(&t, &a, json!([]), tell.clone()).await;
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_off", "coach0@example.com")]);
    assert!(now[0].2 == "sent" && now[0].3.starts_with("You are no longer teaching Row on "), "{now:?}");

    // The assistant leads from now on. That coach was on the class before and hears nothing.
    let b = t.add(&at(3, "11:00"), json!({ "staff": two })).await;
    staffed(&t, &b, by(omar), tell.clone()).await;
    assert_eq!(who(&told(&t).await), [("cover_off", "coach0@example.com")]);

    // Two take over from one, who hears it once.
    let c = t.add(&at(3, "13:00"), json!({ "staff": by(maya) })).await;
    staffed(&t, &c, json!([{ "instructor_id": t.coaches[2], "role": "assistant" }, { "instructor_id": omar }]), tell.clone()).await;
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_given", "coach1@example.com"), ("cover_given", "coach2@example.com"), ("cover_lost", "coach0@example.com")]);
    assert!(now[2].3.ends_with("given to Omar"), "{now:?}");

    let past = t.add(&at(3, "15:00"), json!({ "staff": by(maya) })).await;
    t.went_by(&past).await;
    staffed(&t, &past, json!([]), tell).await;
    assert_eq!(told(&t).await, [], "a class that is over");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_coach_who_covers_is_replaced_and_the_request_follows_who_teaches(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let s = t.add(&at(3, "09:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    let ask = async |who: &str| t.made(&format!("/v1/schedule/sessions/{}/cover", id(&s)), json!({ "instructor_id": who })).await;
    let c = ask(&t.coaches[0]).await;
    assert_eq!(t.post(&format!("/v1/cover/{}/take", id(&c)), json!({ "instructor_id": t.coaches[1] })).await.status, 200);
    let open = ask(&t.coaches[1]).await;
    let _ = told(&t).await;

    let now = staffed(&t, &s, by(&t.coaches[2]), json!({ "tell_coaches": true })).await;
    assert_eq!(now["staff"].as_array().unwrap().iter().map(|x| &x["name"]).collect::<Vec<_>>(), ["Ines"]);
    let board = async || t.get("/v1/cover").await.as_array().unwrap().iter().map(|r| (id(r), r["state"].clone(), r["taken_by"].clone())).collect::<Vec<_>>();
    assert_eq!(board().await, [(id(&c), json!("taken"), json!("Ines"))], "what Omar asked for is gone, and what Omar took is with Ines");
    assert_eq!(who(&told(&t).await), [("cover_given", "coach2@example.com"), ("cover_lost", "coach1@example.com")], "Maya was off the class before");
    let left: String =
        sqlx::query_scalar("SELECT state FROM bookings.cover_request WHERE id = $1::text::uuid").bind(id(&open)).fetch_one(&t.app.pool).await.unwrap();
    assert_eq!(left, "withdrawn");

    // Whoever asked for cover teaches it after all, so there is nothing to cover.
    staffed(&t, &s, by(&t.coaches[0]), json!({})).await;
    assert_eq!(board().await, []);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn classes_taken_back_together_are_one_message_to_each(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let mut classes = Vec::new();
    for hour in 9..13 {
        let staff = if hour < 11 { by(&t.coaches[0]) } else { json!([]) };
        let s = t.add(&at(3, &format!("{hour:02}:00")), json!({ "staff": staff })).await;
        classes.push((s, staff));
    }
    maya_is_ill(&t, 5).await;
    let give = |s: &Value| json!({ "session_id": id(s), "version": s["version"], "action": "assign", "instructor_id": t.coaches[1], "tell_coaches": true });
    t.made(SETTLE, json!({ "classes": classes.iter().map(|(s, _)| give(s)).collect::<Vec<_>>() })).await;
    assert_eq!(who(&told(&t).await), [("cover_given", "coach1@example.com"), ("cover_lost", "coach0@example.com")]);

    let set = Uuid::now_v7();
    for (n, (s, staff)) in classes.iter().enumerate() {
        assert_eq!(told(&t).await, [], "nobody hears before the last");
        staffed(&t, s, staff.clone(), json!({ "tell_coaches": true, "set": { "id": set, "more": n < 3 } })).await;
    }
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_given", "coach0@example.com"), ("cover_off", "coach1@example.com")], "{now:?}");
    assert!(now[0].3.contains("2 classes") && now[1].3.contains("4 classes"), "{now:?}");
    let off: String = sqlx::query_scalar("SELECT body FROM messages.message WHERE kind = 'cover_off'").fetch_one(&t.app.pool).await.unwrap();
    assert_eq!(off.matches("now Maya").count(), 2, "{off}");
}

/// A day some days from now, the way a message writes it, and its day of the week.
fn day_of(days: i64) -> (String, String) {
    let d = today() + Duration::days(days);
    (d.format("%A").to_string(), d.format("%B %-d").to_string())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_whole_weekly_class_is_one_message_to_each(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let on = |days: i64| (today() + Duration::days(days)).weekday().number_from_monday();
    let weekly = json!({ "activity_id": t.class, "club_id": t.club, "space_id": t.room, "weekdays": [on(1)], "at_time": "18:00",
        "starts_on": today() + Duration::days(1), "weeks_ahead": 6, "publishes": true, "staff": by(&t.coaches[0]) });
    let mut pattern = t.made("/v1/schedule/patterns", weekly).await["pattern"].clone();
    let path = format!("/v1/schedule/patterns/{}", id(&pattern));
    let mut change = async |with: Value| {
        let mut body = json!({ "from": today() });
        body.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
        let r = t.change("PATCH", &path, &pattern["version"], body).await;
        assert_eq!(r.status, 200, "{}", r.body);
        if !r.body["pattern"].is_null() {
            pattern = r.body["pattern"].clone();
        }
        r.body
    };
    // One week is changed on its own, and stays out of everything after.
    let span = format!("/v1/schedule?club_id={}&from={}&to={}", t.club, today(), today() + Duration::days(44));
    let second = t.get(&span).await["sessions"][1].clone();
    staffed(&t, &second, by(&t.coaches[1]), json!({})).await;

    let look = change(json!({ "staff": by(&t.coaches[2]), "tell_coaches": true, "dry_run": true })).await;
    assert_eq!(look["changed"], 5);
    assert_eq!((told(&t).await, t.events("session.covered").await), (vec![], vec![]), "a look sends nothing");

    change(json!({ "staff": by(&t.coaches[2]), "tell_coaches": true })).await;
    let now = told(&t).await;
    let (day, date) = day_of(1);
    let every = format!("Row every {day} at 6:00 PM from {date}");
    assert_eq!(who(&now), [("cover_given", "coach2@example.com"), ("cover_lost", "coach0@example.com")], "and not the one of the week that stays");
    assert_eq!((now[0].3.clone(), now[1].3.clone()), (format!("You are teaching {every}"), format!("{every}: given to Ines")));
    let lines: Vec<String> = sqlx::query_scalar("SELECT body FROM messages.message").fetch_all(&t.app.pool).await.unwrap();
    assert!(lines.iter().all(|b| b.contains(&format!("every {day} at 6:00 PM from {date}, 5 classes")) && b.matches("6:00 PM").count() == 1), "{lines:?}");
    assert_eq!(told(&t).await, [], "once is enough");

    // Another time and room are one message to whoever teaches it.
    change(json!({ "at_time": "18:30", "space_id": t.second_room, "minutes": 75, "tell_coaches": true })).await;
    let now = told(&t).await;
    assert_eq!(who(&now), [("taught_moved", "coach2@example.com")]);
    assert_eq!(now[0].3, format!("New time or room: Row every {day} at 6:30 PM in Studio 2 from {date}"));
    let line: String = sqlx::query_scalar("SELECT body FROM messages.message WHERE kind = 'taught_moved'").fetch_one(&t.app.pool).await.unwrap();
    assert!(line.contains(&format!("Row, every {day} at 6:30 PM from {date}, 5 classes, 75 minutes, Studio 2")), "{line}");

    // Nobody hears when it was not chosen, or when neither the time, the room nor the coach is another.
    change(json!({ "at_time": "19:00" })).await;
    change(json!({ "staff": by(&t.coaches[0]) })).await;
    change(json!({ "capacity": 9, "tell_coaches": true })).await;
    assert_eq!(told(&t).await, []);

    // On another day of the week its classes are new ones, and go to the new coach all the same.
    let old = every.replace("6:00 PM", "7:00 PM");
    change(json!({ "staff": by(&t.coaches[1]), "weekdays": [on(2)], "tell_coaches": true })).await;
    let now = told(&t).await;
    let (day, date) = day_of(2);
    let every = format!("Row every {day} at 7:00 PM from {date}");
    assert_eq!(who(&now), [("cover_given", "coach1@example.com"), ("taught_cancelled", "coach0@example.com")]);
    assert_eq!((now[0].3.clone(), now[1].3.clone()), (format!("You are teaching {every}"), format!("Cancelled: {old}")));

    // Whoever stays on it hears of the days there are now, and not of the ones that are gone.
    change(json!({ "weekdays": [on(3)], "tell_coaches": true })).await;
    let now = told(&t).await;
    let (day, date) = day_of(3);
    let every = format!("Row every {day} at 7:00 PM from {date}");
    assert_eq!(who(&now), [("taught_moved", "coach1@example.com")]);
    assert_eq!(now[0].3, format!("New time or room: {}", every.replace(" from", " in Studio 2 from")));

    // Weeks made later are not told each time.
    change(json!({ "weeks_ahead": 8 })).await;
    assert_eq!(told(&t).await, []);

    change(json!({ "staff": [], "tell_coaches": true })).await;
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_off", "coach1@example.com")]);
    assert_eq!(now[0].3, format!("You are no longer teaching {every}"));

    // Its end is one message about all that no longer takes place.
    change(json!({ "staff": by(&t.coaches[2]) })).await;
    let end = |dry: bool, tell: bool| json!({ "last_day": today() + Duration::days(10), "reason": "Low season", "tell_coaches": tell, "dry_run": dry });
    t.made(&format!("{path}/end"), end(true, true)).await;
    assert_eq!(told(&t).await, []);
    t.made(&format!("{path}/end"), end(false, true)).await;
    let now = told(&t).await;
    assert_eq!(who(&now), [("taught_cancelled", "coach2@example.com")]);
    assert_eq!(now[0].3, format!("Cancelled: Row every {day} at 7:00 PM from {}", day_of(17).1));
    assert!(!texts(&t).await.contains("Low season"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_that_moves_or_is_cancelled_is_told_to_whoever_teaches_it(pool: PgPool) {
    let t = Town::new(pool).await;
    let writer = begin(&t).await;
    Browser::staff(&t.app, "boss@example.com", &[]).await;
    let maya = Browser::staff(&t.app, "coach0@example.com", &[("Coach", None)]).await;
    let news =
        async || maya.get("/v1/my-day").await.body["news"].as_array().unwrap().iter().map(|n| n["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let change = async |s: &Value, with: Value| {
        let now = t.read(s).await;
        let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(s)), &now["version"], with).await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    let line = async |kind: &'static str| -> String {
        sqlx::query_scalar("SELECT body FROM messages.message WHERE kind = $1 ORDER BY id DESC LIMIT 1").bind(kind).fetch_one(&t.app.pool).await.unwrap()
    };
    let (day, date) = day_of(3);
    let s = t.add(&at(3, "09:00"), json!({ "staff": by(&t.coaches[0]), "space_id": t.room })).await;

    change(&s, json!({ "starts_local": at(3, "09:30") })).await;
    assert_eq!(told(&t).await, [], "nobody chose to tell");
    change(&s, json!({ "note": "Bring a towel", "tell_coaches": true })).await;
    assert_eq!(told(&t).await, [], "neither time nor room");
    change(&s, json!({ "starts_local": at(3, "10:00"), "space_id": t.second_room, "tell_coaches": true })).await;
    let now = told(&t).await;
    assert_eq!(who(&now), [("taught_moved", "coach0@example.com")]);
    let first = format!("New time or room: Row on {day}, {date} at 10:00 AM in Studio 2");
    assert_eq!(now[0].3, first);
    let said = line("taught_moved").await;
    assert!(said.contains(&format!("Row, {day}, {date} at 10:00 AM, Studio 2, was {day}, {date} at 9:30 AM, Studio 1")), "{said}");
    assert_eq!(told(&t).await, [], "once is enough");
    t.sql("UPDATE messages.message SET test = false").await.unwrap();
    assert_eq!(news().await, [first]);

    // Taken back before anybody heard of it, and moved twice before that.
    t.sql("UPDATE messages.message SET test = true").await.unwrap();
    change(&s, json!({ "starts_local": at(3, "12:00"), "tell_coaches": true })).await;
    change(&s, json!({ "starts_local": at(3, "10:00"), "tell_coaches": true })).await;
    assert_eq!(told(&t).await, []);
    change(&s, json!({ "starts_local": at(3, "12:00"), "tell_coaches": true })).await;
    change(&s, json!({ "starts_local": at(3, "13:00"), "minutes": 90, "tell_coaches": true })).await;
    assert_eq!(who(&told(&t).await), [("taught_moved", "coach0@example.com")]);
    let said = line("taught_moved").await;
    assert!(said.contains(&format!("at 1:00 PM, 90 minutes, Studio 2, was {day}, {date} at 10:00 AM, 60 minutes")), "{said}");
    t.sql("UPDATE messages.message SET test = false").await.unwrap();
    assert_eq!(news().await.len(), 1, "what was overtaken is not read any more");
    t.sql("UPDATE messages.message SET test = true").await.unwrap();

    // To another coach at another time: one hears of the time it had, the other of the time it has.
    change(&s, json!({ "starts_local": at(3, "15:00"), "staff": by(&t.coaches[1]), "tell_coaches": true })).await;
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_given", "coach1@example.com"), ("cover_lost", "coach0@example.com")]);
    assert!(now[0].3.ends_with("at 3:00 PM") && now[1].3.contains("at 1:00 PM: given to Omar"), "{now:?}");

    let cancel = async |s: &Value, with: Value| {
        let mut body = json!({ "reason": "Broken pipe" });
        body.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
        t.made(&format!("/v1/schedule/sessions/{}/cancel", id(s)), body).await
    };
    let quiet = t.add(&at(4, "09:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    cancel(&quiet, json!({})).await;
    assert_eq!(told(&t).await, []);
    let loud = t.add(&at(4, "11:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    cancel(&loud, json!({ "tell_coaches": true })).await;
    let now = told(&t).await;
    let (day, date) = day_of(4);
    let gone = format!("Cancelled: Row on {day}, {date} at 11:00 AM");
    assert_eq!((who(&now), &now[0].2, &now[0].3), (vec![("taught_cancelled", "coach0@example.com")], &"sent".to_string(), &gone));
    assert!(!texts(&t).await.contains("pipe"), "why is not in it");
    t.sql("UPDATE messages.message SET test = false WHERE kind = 'taught_cancelled'").await.unwrap();
    assert_eq!(news().await, [gone]);
    drop(writer);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_that_move_or_are_cancelled_are_one_message_to_each(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let mut all = Vec::new();
    for hour in 9..12 {
        all.push(t.add(&at(3, &format!("{hour:02}:00")), json!({ "staff": by(&t.coaches[0]), "space_id": t.room })).await);
    }
    let set = Uuid::now_v7();
    for (n, s) in all.iter().enumerate() {
        assert_eq!(told(&t).await, []);
        let with = json!({ "space_id": t.second_room, "tell_coaches": true, "set": { "id": set, "more": n < 2 } });
        let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(s)), &s["version"], with).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let now = told(&t).await;
    assert_eq!((who(&now), now[0].3.as_str()), (vec![("taught_moved", "coach0@example.com")], "New time or room: 3 classes"));
    let said: String = sqlx::query_scalar("SELECT body FROM messages.message").fetch_one(&t.app.pool).await.unwrap();
    assert_eq!((said.matches("Studio 2, was Studio 1").count(), said.contains("minutes")), (3, false), "{said}");

    // One is given to Omar and two are cancelled, all at once: one message to Maya about the three.
    let mut classes = Vec::new();
    for (n, s) in all.iter().enumerate() {
        let version = t.read(s).await["version"].clone();
        classes.push(if n == 0 {
            json!({ "session_id": id(s), "version": version, "action": "assign", "instructor_id": t.coaches[1], "tell_coaches": true })
        } else {
            json!({ "session_id": id(s), "version": version, "action": "cancel", "reason": "No coach", "tell_coaches": true, "tell_members": false })
        });
    }
    maya_is_ill(&t, 5).await;
    let r = t.made(SETTLE, json!({ "classes": classes })).await;
    assert_eq!((&r["done"], &r["classes"][1]["told_coaches"]), (&json!(3), &json!(1)));
    let now = told(&t).await;
    assert_eq!(who(&now), [("cover_given", "coach1@example.com"), ("cover_off", "coach0@example.com")]);
    let off: String = sqlx::query_scalar("SELECT body FROM messages.message WHERE kind = 'cover_off'").fetch_one(&t.app.pool).await.unwrap();
    assert_eq!((off.matches("now Omar").count(), off.matches(", cancelled").count()), (1, 2), "{off}");

    // All of them cancelled one after the other.
    let (a, b) = (t.add(&at(4, "09:00"), json!({ "staff": by(&t.coaches[2]) })).await, t.add(&at(4, "11:00"), json!({ "staff": by(&t.coaches[2]) })).await);
    let set = Uuid::now_v7();
    for (s, more) in [(&a, true), (&b, false)] {
        assert_eq!(told(&t).await, []);
        let with = json!({ "reason": "Repairs", "tell_coaches": true, "set": { "id": set, "more": more } });
        t.made(&format!("/v1/schedule/sessions/{}/cancel", id(s)), with).await;
    }
    let now = told(&t).await;
    assert_eq!((who(&now), now[0].3.as_str()), (vec![("taught_cancelled", "coach2@example.com")], "Cancelled: 2 classes"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_cancelled_program_is_one_message_to_each_of_its_coaches(pool: PgPool) {
    let t = Town::new(pool).await;
    begin(&t).await;
    let season = t
        .made(
            "/v1/seasons",
            json!({ "club_id": t.club, "kind": "term", "state": "published", "name": "Winter", "starts_on": today(), "ends_on": today() + Duration::days(60) }),
        )
        .await;
    let p =
        t.made("/v1/programs", json!({ "season_id": id(&season), "activity_id": t.class, "name": "Learn to row", "capacity": 8, "state": "published" })).await;
    let (day, date) = day_of(3);
    let monday = i64::from((today() + Duration::days(3)).weekday().number_from_monday());
    let weekly = json!({ "activity_id": t.class, "club_id": t.club, "offering_id": id(&p), "weekdays": [monday], "at_time": "17:00", "minutes": 45, "capacity": 8,
        "starts_on": today() + Duration::days(3), "ends_on": today() + Duration::days(24), "weeks_ahead": 20, "publishes": true, "staff": by(&t.coaches[0]) });
    t.made("/v1/schedule/patterns", weekly).await;
    told(&t).await;
    let now = t.get(&format!("/v1/programs/{}", id(&p))).await;
    let body = json!({ "season_id": now["season_id"], "activity_id": now["activity_id"], "name": now["name"], "capacity": 8, "state": "cancelled", "reason": "Too few", "tell_coaches": true });
    let r = t.change("PUT", &format!("/v1/programs/{}", id(&p)), &now["version"], body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let now = told(&t).await;
    assert_eq!(who(&now), [("taught_cancelled", "coach0@example.com")]);
    assert_eq!(now[0].3, format!("Cancelled: Learn to row every {day} at 5:00 PM from {date}"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_program_names_every_coach_it_still_has_however_far_ahead(pool: PgPool) {
    let t = Town::new(pool).await;
    let on = |n: i64| today() + Duration::days(n);
    let season = t
        .made("/v1/seasons", json!({ "club_id": t.club, "kind": "term", "state": "published", "name": "Winter", "starts_on": today(), "ends_on": on(60) }))
        .await;
    let p =
        t.made("/v1/programs", json!({ "season_id": id(&season), "activity_id": t.class, "name": "Learn to row", "capacity": 8, "state": "published" })).await;
    let mut days: Vec<u32> = [3, 4].iter().map(|n| on(*n).weekday().number_from_monday()).collect();
    days.sort_unstable();
    let weekly = json!({ "activity_id": t.class, "club_id": t.club, "offering_id": id(&p), "weekdays": days, "at_time": "17:00", "minutes": 45, "capacity": 8,
        "starts_on": on(3), "ends_on": on(58), "weeks_ahead": 20, "publishes": true, "staff": by(&t.coaches[0]) });
    t.made("/v1/schedule/patterns", weekly).await;
    let path = format!("/v1/programs/{}", id(&p));
    let coaches = async || -> Vec<String> {
        t.get(&path).await["coaches"].as_array().unwrap().iter().map(|c| c["instructor_id"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(coaches().await, [t.coaches[0].clone()]);

    let all = t.get(&format!("/v1/schedule?club_id={}&from={}&to={}", t.club, on(50), on(59))).await["sessions"].clone();
    let last = all.as_array().unwrap().last().unwrap().clone();
    staffed(&t, &last, by(&t.coaches[1]), json!({})).await;
    let shown = t.get(&path).await["next_sessions"].clone();
    let shown = shown.as_array().unwrap();
    assert!(shown.len() == 12 && shown.iter().all(|s| id(s) != id(&last)), "the last one is beyond those listed");
    let mut now = coaches().await;
    now.sort();
    let mut both = t.coaches[..2].to_vec();
    both.sort();
    assert_eq!(now, both);

    t.made(&format!("/v1/schedule/sessions/{}/cancel", id(&last)), json!({ "reason": "Low season" })).await;
    assert_eq!(coaches().await, [t.coaches[0].clone()], "who has nothing left is not named");
}
