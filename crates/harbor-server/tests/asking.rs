//! Requests about personal data, data that is kept and not used, how long things are kept, consent, and breaches.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, agrees, email, id, member, person, place};
use common::{Browser, Client};
use harbor::app::Job;
use harbor::privacy::{held, periods};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

async fn admin(p: &Place) -> Browser {
    Browser::staff(&p.app, "ivy@example.com", &[("Administrator", None)]).await
}
async fn sql(p: &Place, text: &'static str) {
    sqlx::query(text).execute(&p.app.pool).await.unwrap();
}
async fn happens(p: &Place, kind: &str, who: Uuid) {
    let mut tx = p.app.pool.begin().await.unwrap();
    harbor::change::event(&mut tx, &common::actor(), kind, ("person", who), 1, json!({})).await.unwrap();
    tx.commit().await.unwrap();
    p.app.run(Job::Route, None).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_is_due_in_a_month(pool: PgPool) {
    let p = place(pool).await;
    for (kind, came, waited, longer, due) in [
        ("copy", "2027-03-05", 0, false, "2027-04-05"),
        ("copy", "2027-01-31", 0, false, "2027-02-28"),
        ("erase", "2028-01-31", 0, false, "2028-02-29"),
        ("erase", "2027-01-31", 6, false, "2027-03-06"),
        ("copy", "2027-01-31", 0, true, "2027-04-30"),
        ("complaint", "2027-01-31", 0, false, "2027-03-02"),
    ] {
        let said: String = sqlx::query_scalar("SELECT privacy.due_on($1, $2::date, $3, $4)::text")
            .bind(kind)
            .bind(came)
            .bind(waited)
            .bind(longer)
            .fetch_one(&p.app.pool)
            .await
            .unwrap();
        assert_eq!(said, due, "{kind} {came} {waited} {longer}");
    }

    let ivy = admin(&p).await;
    let today = p.one::<chrono::NaiveDate>("SELECT platform.today(NULL)").await;
    let day = |back: u64| (today - chrono::Days::new(back)).to_string();
    let ask =
        |kind: &str, back: u64| json!({ "person_id": p.ada, "kind": kind, "what": "Please send me everything", "came_by": "email", "came_in": day(back) });
    let r = ivy.post("/v1/privacy-requests", ask("copy", 40)).await;
    assert_eq!((r.status.as_u16(), &r.body["late"], &r.body["state"]), (201, &json!(true), &json!("open")), "{}", r.body);
    let path = format!("/v1/privacy-requests/{}", id(&r.body));
    // The month stops while the club waits for proof, and moves by as many days.
    let change = |more: Value| {
        let mut body = json!({ "proof_asked_on": day(39) });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    let r = ivy.send("PUT", &path, Some(1), Some(change(json!({})))).await;
    assert_eq!((r.status.as_u16(), &r.body["due_on"], &r.body["late"]), (200, &Value::Null, &json!(false)), "{}", r.body);
    let r = ivy.send("PUT", &path, Some(2), Some(change(json!({ "proven_on": day(1) })))).await;
    assert_eq!(r.body["field"], "proven_how");
    let r = ivy.send("PUT", &path, Some(2), Some(change(json!({ "proven_on": day(1), "proven_how": "Showed a card at the desk" })))).await;
    assert_eq!((r.status.as_u16(), &r.body["late"]), (200, &json!(false)), "{}", r.body);
    let due: String = p.one("SELECT (came_in + interval '1 month')::date + 38 || '' FROM privacy.request").await;
    assert_eq!(r.body["due_on"], json!(due));
    // Longer only with the reason, told in time, and once.
    let longer = |told: String| json!({ "why": "There are three systems to look in", "told_on": told });
    assert_eq!(ivy.send("POST", &format!("{path}/longer"), Some(2), Some(longer(day(0)))).await.status, 412);
    assert_eq!(ivy.send("POST", &format!("{path}/longer"), Some(3), Some(longer(day(0)))).await.status, 200);
    assert_eq!(ivy.send("POST", &format!("{path}/longer"), Some(4), Some(longer(day(0)))).await.status, 409);
    let late = ivy.post("/v1/privacy-requests", ask("erase", 50)).await.body;
    assert_eq!(
        ivy.send("POST", &format!("/v1/privacy-requests/{}/longer", id(&late)), Some(1), Some(longer(day(0)))).await.status,
        409,
        "the first month is over"
    );
    // Due first comes first. Answered ones leave the list.
    let list = ivy.get("/v1/privacy-requests").await.body;
    let kinds = async |find: &str| -> Vec<Value> {
        ivy.get(&format!("/v1/privacy-requests?{find}")).await.body.as_array().unwrap().iter().map(|r| r["kind"].clone()).collect()
    };
    assert_eq!(kinds("kind=erase").await, ["erase"]);
    assert_eq!(kinds("search=nobody+of+that+name").await.len(), 0);
    let whole = list.as_array().unwrap().len();
    assert_eq!(kinds("skip=1").await.len(), whole - 1);
    let name = list[0]["person"].as_str().or(list[0]["asker"].as_str()).unwrap().split(' ').next().unwrap().to_uppercase();
    assert!(!kinds(&format!("search={name}")).await.is_empty(), "capitals do not matter");
    assert_eq!((list.as_array().unwrap().len(), &list[0]["id"]), (2, &late["id"]));
    let answer = json!({ "state": "refused", "answer": "The books have to stay. You can complain to the authority.", "answered_on": day(0) });
    assert_eq!(ivy.send("POST", &format!("/v1/privacy-requests/{}/answer", id(&late)), Some(1), Some(answer.clone())).await.status, 200);
    assert_eq!(ivy.send("POST", &format!("/v1/privacy-requests/{}/answer", id(&late)), Some(2), Some(answer)).await.status, 409);
    assert_eq!(ivy.get("/v1/privacy-requests").await.body.as_array().unwrap().len(), 1);
    assert_eq!(ivy.get("/v1/privacy-requests?state=closed").await.body.as_array().unwrap().len(), 1);
    // Their words are on the request and not in the log.
    assert!(!p.one::<String>("SELECT string_agg(l::text, ' ') FROM platform.audit_log l").await.contains("send me everything"));
    let bad = json!({ "kind": "copy", "what": "x", "came_by": "email", "came_in": day(0) });
    assert_eq!(ivy.post("/v1/privacy-requests", bad).await.body["field"], "asker");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn data_that_is_not_used_is_kept_and_not_used(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let ivy = admin(&p).await;
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let desk = async || p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await.body["decision"]["reason"].clone();
    assert_eq!(desk().await, "ok");
    let path = format!("/v1/people/{}/limits", p.ada);
    let limit = |goes_on: Value, how: Option<&str>| json!({ "what": "use", "why": "Says the birth date is wrong", "goes_on": goes_on, "agreed_how": how });
    assert_eq!(ivy.post(&path, limit(json!([]), None)).await.status, 409, "Harbor bills this membership");
    assert_eq!(ivy.post(&path, limit(json!(["billing"]), None)).await.body["field"], "agreed_how");
    let made = ivy.post(&path, limit(json!(["billing"]), Some("Said at the desk"))).await;
    assert_eq!(made.status, 201, "{}", made.body);
    assert_eq!(ivy.post(&path, limit(json!(["billing"]), Some("Again"))).await.status, 409);

    assert_eq!(desk().await, "blocked");
    happens(&p, "person.created", p.ada).await;
    assert_eq!(p.one::<i64>("SELECT count(*) FROM messages.message WHERE state IN ('sent', 'waiting')").await, 0);
    // A program does not get to know them, in no way. Staff still find them.
    assert_eq!(p.staff.get(&format!("/v1/people/{}", p.ada)).await.status, 404);
    assert_eq!(p.staff.get("/v1/people?search=Ada").await.body["people"], json!([]));
    assert_eq!(ivy.get("/v1/people?search=Ada").await.body["people"].as_array().unwrap().len(), 1);
    assert_eq!(ivy.get(&format!("/v1/people/{}/privacy", p.ada)).await.body["limits"][0]["goes_on"], json!(["billing"]));

    // They are told before it ends.
    let end = format!("/v1/limits/{}/end", id(&made.body));
    let tomorrow = (p.one::<chrono::NaiveDate>("SELECT platform.today(NULL)").await + chrono::Days::new(2)).to_string();
    assert_eq!(ivy.post(&end, json!({ "told_on": tomorrow })).await.status, 422);
    assert_eq!(ivy.post(&end, json!({ "told_on": p.one::<chrono::NaiveDate>("SELECT platform.today(NULL)").await })).await.status, 204);
    assert_eq!(desk().await, "ok");
    happens(&p, "person.created", p.ada).await;
    assert_eq!(p.one::<i64>("SELECT count(*) FROM messages.message WHERE state = 'sent'").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_to_news_holds_at_once(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let ivy = admin(&p).await;
    let made = p.made("/v1/message-kinds", json!({ "name": "New in the club", "event_type": "person.updated", "news": true })).await;
    let on = json!({ "switched_on": true, "email": true, "sms": false, "any_hour": true, "version": made["version"] });
    let r = p.staff.send("PUT", &format!("/v1/message-kinds/{}", made["kind"].as_str().unwrap()), Some(on)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let yes = json!({ "channel": "email", "purpose": "news", "agreed": true, "how": "Ticked it" });
    let consents = format!("/v1/people/{}/consents", p.ada);
    assert_eq!(ivy.post(&consents, yes.clone()).await.status, 201);
    assert!(p.one::<bool>("SELECT wording_id IS NOT NULL FROM messages.consent").await, "with the words they agreed to");
    // One that is written and waits to go out, and then they object.
    let mut waits = Uuid::nil();
    for turn in 0..2 {
        happens(&p, "person.updated", p.ada).await;
        waits = p.one("SELECT id FROM messages.message ORDER BY id DESC LIMIT 1").await;
        let state: String = p.one("SELECT state FROM messages.message ORDER BY id DESC LIMIT 1").await;
        assert_eq!(state, if turn == 0 { "sent" } else { "not_sent" });
        if turn == 0 {
            sql(&p, "UPDATE messages.message SET state = 'waiting', sent_at = NULL, due_at = now()").await;
            let ask = json!({ "person_id": p.ada, "kind": "object", "what": "No more offers", "came_by": "phone", "came_in": p.one::<chrono::NaiveDate>("SELECT platform.today(NULL)").await, "no_news": true });
            assert_eq!(ivy.post("/v1/privacy-requests", ask).await.status, 201);
            p.app.run(Job::Route, None).await.unwrap();
            assert_eq!(p.one::<String>("SELECT state FROM messages.message").await, "not_sent");
        }
    }
    assert!(!waits.is_nil());
    assert_eq!(ivy.post(&consents, yes).await.status, 409, "a tick does not undo what they asked for");
    // What they hold is still written about.
    happens(&p, "person.created", p.ada).await;
    assert_eq!(p.one::<String>("SELECT state FROM messages.message ORDER BY id DESC LIMIT 1").await, "sent");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_goes_before_a_person_has_chosen(pool: PgPool) {
    let p = place(pool).await;
    held::write_down(&p.app.pool).await.unwrap();
    let ivy = admin(&p).await;
    let db = &p.app.pool;
    let (gone, stays, new) =
        (person(db, p.club, "Cleo", "1980-01-01").await, person(db, p.club, "Dov", "1980-01-01").await, person(db, p.club, "Eli", "1980-01-01").await);
    for (who, state) in [(gone, "ended"), (stays, "active")] {
        member(db, who, &[who], p.club, p.plan, state).await;
    }
    sql(&p, "UPDATE people.person SET created_at = now() - interval '9 years' WHERE first_name IN ('Cleo', 'Dov')").await;
    sql(&p, "UPDATE memberships.membership SET ends_on = '2020-06-01' WHERE state = 'ended'").await;
    sqlx::query("INSERT INTO access.entry (id, club_id, person_id, let_in, how, reason, words, actor, happened_at) SELECT gen_random_uuid(), $1, w, true, 'no_card', 'ok', 'Dov came', '{}', now() - make_interval(years => y) FROM unnest($2::uuid[]) w, unnest(ARRAY[0, 5]) y")
        .bind(p.club)
        .bind(vec![stays])
        .execute(db)
        .await
        .unwrap();
    let visits = async || p.one::<i64>("SELECT count(*) FROM access.entry WHERE person_id IS NOT NULL").await;

    let list = ivy.get("/v1/privacy/periods").await.body;
    assert!(list.as_array().unwrap().iter().all(|k| k["months"].is_null() && k["by_itself"] == false), "{list}");
    let books = list.as_array().unwrap().iter().find(|k| k["kind"] == "books").unwrap();
    assert!(books["proposal"].is_null(), "a law decides that one");
    periods::sweep(&p.app, None).await.unwrap();
    assert_eq!((visits().await, p.one::<i64>("SELECT count(*) FROM people.person WHERE erased_at IS NOT NULL").await), (2, 0));

    // Not without having seen the number.
    let look = async |kind: &str| ivy.get(&format!("/v1/privacy/periods/{kind}/preview?months=24")).await.body["rows"].clone();
    assert_eq!((look("visits").await, look("former").await, look("leads").await), (json!(1), json!(1), json!(0)));
    let choose = async |kind: &str, seen: Value| {
        ivy.send("PUT", &format!("/v1/privacy/periods/{kind}"), Some(1), Some(json!({ "months": 24, "by_itself": true, "seen_rows": seen }))).await
    };
    assert_eq!(choose("visits", Value::Null).await.status, 409);
    for kind in ["visits", "former", "leads"] {
        let r = choose(kind, look(kind).await).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    periods::sweep(&p.app, None).await.unwrap();
    // The visit is still counted, without a name.
    assert_eq!((visits().await, p.one::<i64>("SELECT count(*) FROM access.entry").await), (1, 2));
    let erased: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM people.person WHERE erased_at IS NOT NULL").fetch_all(db).await.unwrap();
    assert_eq!(erased, [gone], "not {stays}, who is a member, and not {new}, who is new");
    let again = ivy.get("/v1/privacy/periods").await.body;
    assert_eq!(again.as_array().unwrap().iter().find(|k| k["kind"] == "visits").unwrap()["last_went"], 1);
    // The database looks for itself whether somebody chose it.
    assert!(sqlx::query("SELECT privacy.clear('messages', NULL)").execute(db).await.is_err());
    // A program chooses nothing.
    let r = p.if_match(2, "PUT", "/v1/privacy/periods/visits", json!({ "months": 1, "by_itself": false })).await;
    assert_eq!(r.status, 403, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn old_messages_bookings_and_log_details_go(pool: PgPool) {
    let p = place(pool).await;
    held::write_down(&p.app.pool).await.unwrap();
    p.sends().await;
    let ivy = admin(&p).await;
    happens(&p, "person.created", p.ada).await;
    happens(&p, "person.created", p.ada).await;
    sql(&p, "UPDATE messages.message SET created_at = now() - interval '3 years' WHERE id = (SELECT min(id::text)::uuid FROM messages.message)").await;
    sql(&p, "INSERT INTO platform.audit_log (id, occurred_at, actor, action, subject_type, subject_id, before) VALUES (gen_random_uuid(), now() - interval '3 years', '{}', 'person.updated', 'person', gen_random_uuid(), '{\"phone\": \"old\"}')").await;
    let kept = p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE after IS NOT NULL").await;
    for kind in ["messages", "bookings", "log", "imports", "requests", "prints", "books", "moves"] {
        let rows = ivy.get(&format!("/v1/privacy/periods/{kind}/preview?months=24")).await.body["rows"].clone();
        assert_eq!(rows, json!(i32::from(["messages", "log"].contains(&kind))), "{kind}");
        let r = ivy.send("PUT", &format!("/v1/privacy/periods/{kind}"), Some(1), Some(json!({ "months": 24, "by_itself": true, "seen_rows": rows }))).await;
        assert_eq!(r.status, 200, "{kind}: {}", r.body);
    }
    periods::sweep(&p.app, None).await.unwrap();
    assert_eq!(p.one::<i64>("SELECT count(*) FROM messages.message").await, 1);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE before->>'phone' = 'old'").await, 0);
    assert!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE after IS NOT NULL").await > kept, "newer details stay");
    // And the log is only added to again.
    assert!(sqlx::query("UPDATE platform.audit_log SET after = NULL").execute(&p.app.pool).await.is_err());
}

/// A club with many years of records does not get through them in one go. What is left is carried on with.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_records_go_a_part_at_a_time(pool: PgPool) {
    let p = place(pool).await;
    held::write_down(&p.app.pool).await.unwrap();
    let ivy = admin(&p).await;
    sqlx::query("INSERT INTO access.entry (id, club_id, person_id, let_in, how, reason, words, actor, happened_at) SELECT gen_random_uuid(), $1, $2, true, 'no_card', 'ok', 'Ada came', '{}', now() - make_interval(months => m) FROM generate_series(1, 40) m")
        .bind(p.club)
        .bind(p.ada)
        .execute(&p.app.pool)
        .await
        .unwrap();
    // More people than go at a time.
    sqlx::query("INSERT INTO people.person (id, first_name, last_name, home_club_id, created_at) SELECT gen_random_uuid(), 'Lead', 'Number ' || n, $1, now() - interval '5 years' FROM generate_series(1, 103) n")
        .bind(p.club)
        .execute(&p.app.pool)
        .await
        .unwrap();
    for kind in ["visits", "leads"] {
        let path = format!("/v1/privacy/periods/{kind}");
        let rows = ivy.get(&format!("{path}/preview?months=24")).await.body["rows"].clone();
        let r = ivy.send("PUT", &path, Some(1), Some(json!({ "months": 24, "by_itself": true, "seen_rows": rows }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let visits = async || p.one::<i64>("SELECT count(*) FROM access.entry WHERE person_id IS NOT NULL").await;
    let leads = async || p.one::<i64>("SELECT count(*) FROM people.person WHERE first_name = 'Lead'").await;
    assert_eq!((visits().await, leads().await), (40, 103));
    // Each time there is time for one part only.
    let mut turns = 0;
    while !periods::sweep(&p.app, Some(std::time::Instant::now())).await.unwrap() {
        turns += 1;
        assert!(turns < 200, "it never ends");
    }
    assert!(turns > 10, "{turns}");
    assert_eq!(leads().await, 0);
    let left = visits().await;
    assert!((23..=25).contains(&left), "{left} visits are left");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn health_answers_need_a_yes_and_go_with_a_no(pool: PgPool) {
    let p = place(pool).await;
    let ivy = admin(&p).await;
    member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let questions = json!([{ "key": "swims", "label": "Can Leo swim?", "type": "yes_no", "needed": true }, { "key": "asthma", "label": "Anything about breathing?", "type": "text", "health": true }]);
    let waiver = p.template("waiver", "Waiver", "I agree.", questions).await;
    p.made("/v1/document-requirements", json!({ "template_id": waiver })).await;
    let made = p.post(&format!("/v1/people/{}/sign-links", p.leo), json!({ "address": "https://harbor.example.com" })).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let url = made.body["url"].as_str().unwrap().to_string();
    let phone = Client::new(&p.app).with("x-harbor-link", url.split_once("/sign#").unwrap().1);
    agrees(&phone).await;
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    assert!(paper["health_words"].as_str().unwrap().contains("taken back"));
    let sign = |answers: Value, health: bool| {
        json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": "Ada Moss", "agreed": true,
            "may_sign": true, "answers": answers, "health_agreed": health })
    };
    let answers = json!({ "swims": true, "asthma": "An inhaler" });
    let r = phone.send("POST", "/v1/sign", Some(sign(answers.clone(), false))).await;
    assert_eq!(r.body["field"], "health_agreed", "{}", r.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 0);
    assert_eq!(phone.send("POST", "/v1/sign", Some(sign(answers, true))).await.status, 200);
    let path = format!("/v1/people/{}/agreed", p.leo);
    let said = ivy.get(&path).await.body;
    assert_eq!((&said[0]["about"], &said[0]["agreed"], &said[0]["given_by"]), (&json!("health"), &json!(true), &json!("Ada Moss")));
    assert_eq!(said[0]["words"], paper["health_words"]);

    // Changed words do not change what somebody agreed to.
    let words = json!({ "about": "health", "words": "The club keeps these answers for the trainer." });
    assert_eq!(ivy.post("/v1/privacy/wordings", words).await.body["number"], 2);
    assert_eq!(ivy.get(&path).await.body[0]["words"], paper["health_words"]);
    assert!(sqlx::query("UPDATE privacy.wording SET words = 'x'").execute(&p.app.pool).await.is_err());

    // Before the years are over nobody can delete an answer, but for the one who takes the yes back.
    assert!(sqlx::query("DELETE FROM documents.answer").execute(&p.app.pool).await.is_err());
    let no = json!({ "about": "health", "agreed": false, "how": "Said at the desk" });
    assert_eq!(ivy.post(&path, no).await.status, 201);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.answer WHERE health").await, 0);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.answer").await, 1, "the other answer stays with the paper");
    // A child's yes comes from somebody who may sign for it.
    let yes = |by: Option<Uuid>| json!({ "about": "photo", "agreed": true, "how": "Said at the desk", "given_by_id": by });
    assert_eq!(ivy.post(&path, yes(None)).await.body["field"], "given_by_id");
    assert_eq!(ivy.post(&path, yes(Some(p.leo))).await.body["field"], "given_by_id");
    assert_eq!(ivy.post(&path, yes(Some(p.ada))).await.status, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_breach_says_whose_data_and_by_when(pool: PgPool) {
    let p = place(pool).await;
    let ivy = admin(&p).await;
    let ben = person(&p.app.pool, p.club, "Ben", "1980-01-01").await;
    email(&p.app.pool, ben, "ben@example.com").await;
    let note = |who: Uuid| (format!("/v1/people/{who}/consents"), json!({ "channel": "email", "purpose": "service", "agreed": true, "how": "Said so" }));
    let (path, body) = note(p.leo);
    p.made(&path, body).await;
    let (path, body) = note(ben);
    assert_eq!(ivy.post(&path, body).await.status, 201);
    let key: Uuid = p.one("SELECT id FROM platform.api_key LIMIT 1").await;
    let now = chrono::Utc::now();
    let hours = |h: i64| (now - chrono::Duration::hours(h)).to_rfc3339();
    let fields = |more: Value| {
        let mut body =
            json!({ "name": "A key was public", "what": "A key stood in a public file.", "known_at": hours(80), "began_at": hours(90), "account_id": key });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    let made = ivy.post("/v1/breaches", fields(json!({}))).await;
    assert_eq!((made.status.as_u16(), &made.body["late"]), (201, &json!(true)), "{}", made.body);
    let path = format!("/v1/breaches/{}", id(&made.body));
    let seen = ivy.get(&format!("{path}/people")).await.body;
    assert_eq!((&seen["count"], &seen["people"][0]["name"]), (&json!(1), &json!("Leo Moss")), "{seen}");
    // A child is written to through a parent.
    let file = String::from_utf8(ivy.get(&format!("{path}/people.csv")).await.bytes).unwrap();
    assert!(file.contains("Leo Moss,ada@example.com") && !file.contains("Ben"), "{file}");
    let put = async |v: i64, more: Value| ivy.send("PUT", &path, Some(v), Some(fields(more))).await;
    assert_eq!(put(1, json!({ "authority_told_at": hours(1) })).await.body["field"], "late_why");
    assert_eq!(put(1, json!({ "closed": true })).await.body["field"], "risk");
    assert_eq!(put(1, json!({ "closed": true, "risk": "some" })).await.body["field"], "authority_told_at");
    let r = put(1, json!({ "closed": true, "risk": "none" })).await;
    assert_eq!((r.status.as_u16(), &r.body["late"]), (200, &json!(false)), "{}", r.body);
    // No key opens any of it.
    let r = common::with_key(&p.app, harbor::auth::PERMISSIONS).await.get(&format!("{path}/people.csv")).await;
    assert_eq!(r.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_record_of_processing_says_what_is_open(pool: PgPool) {
    let p = place(pool).await;
    let ivy = admin(&p).await;
    let open = ivy.get("/v1/privacy/record").await.body["open"].as_array().unwrap().len();
    let nobody = Client::new(&p.app);
    assert_eq!(nobody.get("/v1/privacy/notice").await.status, 404);
    let settings = json!({ "controller": "Tidewater Clubs", "address": "12 Quay Road", "contact_name": null, "contact_email": "privacy@example.com", "officer": null, "representative": null,
        "authority": "The authority of the country", "child_age": 15, "region": "Dublin", "receivers": [{ "name": "Payroll office", "what": "Hours of staff", "place": null }], "security": null });
    let mut wrong = settings.clone();
    wrong["child_age"] = json!(12);
    assert_eq!(ivy.send("PUT", "/v1/privacy/settings", Some(1), Some(wrong)).await.body["field"], "child_age");
    let r = ivy.send("PUT", "/v1/privacy/settings", Some(1), Some(settings)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(ivy.post("/v1/privacy/notices", json!({ "link": "javascript:alert(1)" })).await.status, 422);
    assert_eq!(ivy.post("/v1/privacy/notices", json!({ "words": "We keep what we need." })).await.status, 201);
    assert_eq!(nobody.get("/v1/privacy/notice").await.body["words"], "We keep what we need.");
    let record = ivy.get("/v1/privacy/record").await.body;
    assert_eq!(record["open"].as_array().unwrap().len(), open - 6, "{}", record["open"]);
    let file = String::from_utf8(ivy.get("/v1/privacy/record.csv").await.bytes).unwrap();
    for word in ["Tidewater Clubs", "Health answers", "Payroll office", "Dublin", "Not chosen yet"] {
        assert!(file.contains(word), "{word}");
    }
}
