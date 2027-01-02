//! When a text goes out: on a day by each club's own clock, after a second person read it, and never in the past.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::{Days, Months, NaiveDate};
use common::desk::{Place, agrees, email, id, keyed, member, person, place};
use common::{Client, Reply, with_person};
use harbor::app::Job;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// These two are more than a day apart, so it is never the same day in both.
const AHEAD: &str = "Pacific/Kiritimati";
const BEHIND: &str = "Pacific/Pago_Pago";

async fn sql(p: &Place, text: &'static str) {
    sqlx::query(text).execute(&p.app.pool).await.unwrap();
}
async fn in_zone(p: &Place, club: Uuid, zone: &str) {
    sqlx::query("UPDATE platform.club SET time_zone = $2 WHERE id = $1").bind(club).bind(zone).execute(&p.app.pool).await.unwrap();
}
async fn paper(p: &Place, id: Uuid) -> Value {
    p.staff.get(&format!("/v1/document-templates/{id}")).await.body
}
async fn draft(who: &Client, id: Uuid, version: i32, body: &str) -> Reply {
    let c = Client { app: who.app.clone(), headers: who.headers.clone() }.with("if-match", &format!("\"{version}\""));
    c.send("PUT", &format!("/v1/document-templates/{id}/draft"), Some(json!({ "title": "Waiver", "body": body }))).await
}
async fn publish(who: &Client, id: Uuid, version: i64, on: Option<NaiveDate>) -> Reply {
    keyed(who, &format!("/v1/document-templates/{id}/publish"), Some(version), json!({ "starts_on": on })).await
}
async fn opened(p: &Place, who: Uuid, club: Uuid) -> Client {
    let r = p.post(&format!("/v1/people/{who}/sign-links"), json!({ "address": "https://harbor.example.com", "club_id": club })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    Client::new(&p.app).with("x-harbor-link", r.body["url"].as_str().unwrap().split_once('#').unwrap().1)
}
async fn shown(phone: &Client) -> Value {
    phone.get("/v1/sign").await.body["papers"][0].clone()
}
/// Signs all that the page asks for, a child's paper too.
async fn signs(phone: &Client) -> Reply {
    agrees(phone).await;
    let page = phone.get("/v1/sign").await;
    for x in page.body["papers"].as_array().unwrap() {
        let body = json!({ "person_id": x["person_id"], "template_version_id": x["template_version_id"], "text_sha256": x["text_sha256"], "name": "Ada Moss", "agreed": true, "may_sign": true });
        let r = phone.send("POST", "/v1/sign", Some(body)).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    page
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_text_begins_at_midnight_by_the_clock_of_each_club(pool: PgPool) {
    let p = place(pool).await;
    let waiver = p.template("waiver", "Waiver", "The first text.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": waiver, "each_version": true })).await;
    in_zone(&p, p.club, BEHIND).await;
    in_zone(&p, p.other_club, BEHIND).await;
    let today: NaiveDate = p.one("SELECT platform.last_today()").await;
    let day = today + Days::new(1);
    assert_eq!(draft(&p.staff, waiver, 0, "The second text.").await.status, 200);
    let r = publish(&p.staff, waiver, 1, Some(today)).await;
    assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!("starts_on")), "that day has begun");
    let r = publish(&p.staff, waiver, 1, Some(day)).await;
    assert_eq!((r.status.as_u16(), &r.body["versions"][0]["state"], &r.body["versions"][1]["state"]), (200, &json!("waits"), &json!("live")), "{}", r.body);
    let row = p.staff.get("/v1/document-templates").await.body[0].clone();
    assert_eq!((&row["live_on"], &row["next_on"]), (&Value::Null, &json!(day)));

    let (early, late) = (opened(&p, p.ada, p.club).await, opened(&p, p.ada, p.other_club).await);
    for phone in [&early, &late] {
        let x = shown(phone).await;
        assert_eq!((&x["body"], &x["newer_since"]), (&json!("The first text."), &Value::Null));
    }
    // Midnight passes at one club and not at the other.
    in_zone(&p, p.club, AHEAD).await;
    let (x, y) = (shown(&early).await, shown(&late).await);
    assert_eq!((&x["body"], &x["newer_since"]), (&json!("The first text."), &json!(day)), "the page keeps the text it was made with and says so");
    assert_eq!((&y["body"], &y["newer_since"]), (&json!("The first text."), &Value::Null));
    assert_eq!(shown(&opened(&p, p.ada, p.club).await).await["body"], "The second text.");
    assert_eq!(shown(&opened(&p, p.ada, p.other_club).await).await["body"], "The first text.");
    // What is signed on the old page is the old text, and the club that wants each text asks again.
    assert_eq!(signs(&early).await.status, 200);
    let need = async |club: Uuid| p.staff.get(&format!("/v1/people/{}/papers?club_id={club}", p.ada)).await.body["needed"].clone();
    assert_eq!((&need(p.club).await[0]["why"], need(p.other_club).await), (&json!("new_text"), json!([])));
    // It has begun somewhere, so somebody may have signed it.
    let off = async |number: i32| p.post(&format!("/v1/document-templates/{waiver}/call-off"), json!({ "number": number })).await;
    assert_eq!(off(2).await.status, 409);
    assert_eq!(off(9).await.status, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_text_that_waits_can_be_called_off_and_is_not_passed_over(pool: PgPool) {
    let p = place(pool).await;
    let waiver = p.template("waiver", "Waiver", "The first text.", json!([])).await;
    let today: NaiveDate = p.one("SELECT platform.last_today()").await;
    let on = |days: u64| Some(today + Days::new(days));
    draft(&p.staff, waiver, 0, "For the spring.").await;
    assert_eq!(publish(&p.staff, waiver, 1, on(1000)).await.status, 422);
    assert_eq!(publish(&p.staff, waiver, 1, on(20)).await.status, 200);
    draft(&p.staff, waiver, 0, "A mend for now.").await;
    for sooner in [None, on(5)] {
        let r = publish(&p.staff, waiver, 1, sooner).await;
        assert!(r.status == 409 && r.body["detail"].as_str().unwrap().contains("Version 2 begins on"), "{}", r.body);
    }
    let off = async || p.post(&format!("/v1/document-templates/{waiver}/call-off"), json!({ "number": 2 })).await;
    let r = off().await;
    assert_eq!((r.status.as_u16(), &r.body["versions"][1]["state"]), (200, &json!("called_off")), "{}", r.body);
    assert_eq!(off().await.status, 409);
    assert_eq!(publish(&p.staff, waiver, 1, None).await.status, 200);
    let now = paper(&p, waiver).await;
    let states: Vec<&str> = now["versions"].as_array().unwrap().iter().map(|v| v["state"].as_str().unwrap()).collect();
    assert_eq!(states, ["live", "called_off", "earlier"]);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE action = 'template.called_off'").await, 1);
    assert!(sqlx::query("DELETE FROM documents.text_called_off").execute(&p.app.pool).await.is_err());

    // The only text of a paper somebody has to sign stays.
    let made = p.made("/v1/document-templates", json!({ "name": "Pool", "kind": "waiver", "title": "Pool", "body": "Walk." })).await;
    assert_eq!(publish(&p.staff, id(&made), 1, on(3)).await.status, 200);
    p.made("/v1/document-requirements", json!({ "template_id": id(&made) })).await;
    assert_eq!(p.staff.get(&format!("/v1/people/{}/papers?club_id={}", p.ada, p.club)).await.body["needed"], json!([]), "its day has not come");
    assert_eq!(p.post(&format!("/v1/document-templates/{}/call-off", id(&made)), json!({ "number": 1 })).await.status, 409);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paper_goes_out_only_as_a_second_person_read_it(pool: PgPool) {
    let p = place(pool).await;
    let switch = |on: bool, version: i32| json!({ "second_person": on, "version": version });
    let way = "/v1/document-approval";
    assert_eq!(p.staff.get(way).await.body, switch(false, 1));
    let key = p.by_key().await.staff;
    sql(&p, "UPDATE platform.role SET permissions = array_remove(permissions, 'documents.write') WHERE name LIKE 'person-%'").await;
    assert_eq!(key.send("PUT", way, Some(switch(true, 1))).await.status, 409, "nobody could approve anything");
    let all = ["documents.read", "documents.write", "settings.manage"];
    let (marta, ben) = (with_person(&p.app, &all).await, with_person(&p.app, &all).await);
    assert_eq!(marta.send("PUT", way, Some(switch(true, 1))).await.status, 200);
    assert_eq!(marta.send("PUT", way, Some(switch(true, 1))).await.status, 412);

    let r = keyed(&marta, "/v1/document-templates", None, json!({ "name": "Waiver", "kind": "waiver", "title": "Waiver", "body": "Walk." })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let waiver = id(&r.body);
    let path = format!("/v1/document-templates/{waiver}");
    assert_eq!(publish(&marta, waiver, 1, None).await.status, 409);
    let r = keyed(&marta, &format!("{path}/ask"), Some(1), json!({ "note": "The pool part is new" })).await;
    assert_eq!((r.status.as_u16(), &r.body["review"]["asked_note"]), (200, &json!("The pool part is new")), "{}", r.body);
    let answers = async |who: &Client, version: i64, approved: bool, note: Option<&str>| {
        keyed(who, &format!("{path}/answer"), Some(version), json!({ "approved": approved, "note": note })).await
    };
    assert_eq!(answers(&marta, 1, true, None).await.status, 403, "nobody approves their own words");
    assert_eq!(answers(&key, 1, true, None).await.status, 403, "a key reads nothing");
    assert_eq!(answers(&ben, 1, false, None).await.status, 422);
    assert_eq!(answers(&ben, 1, false, Some("Say where")).await.status, 200);
    assert_eq!(publish(&marta, waiver, 1, None).await.status, 409, "it was sent back");
    assert_eq!(answers(&ben, 1, true, None).await.body["review"]["same_text"], true);
    // One word changed, and the answer is for another text.
    assert_eq!(draft(&marta, waiver, 1, "Walk at the pool.").await.status, 200);
    assert_eq!(publish(&marta, waiver, 2, None).await.status, 409);
    assert_eq!(answers(&ben, 1, true, None).await.status, 412);
    let held = "UPDATE documents.template_version SET published_at = now(), published_by = '{}'";
    assert!(sqlx::query(held).execute(&p.app.pool).await.unwrap_err().to_string().contains("was not approved by a second person"));
    assert!(sqlx::query("DELETE FROM documents.text_approval").execute(&p.app.pool).await.is_err());
    assert_eq!(answers(&ben, 2, true, None).await.status, 200);
    assert_eq!(publish(&marta, waiver, 2, None).await.status, 200);

    // To stop asking takes somebody who just signed in, and no key.
    assert_eq!(key.send("PUT", way, Some(switch(false, 2))).await.status, 403);
    sql(&p, "UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    let r = marta.send("PUT", way, Some(switch(false, 2))).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("prove_again")));
    sql(&p, "UPDATE platform.staff_session SET proved_at = now()").await;
    assert_eq!(marta.send("PUT", way, Some(switch(false, 2))).await.status, 200);
    let lines: Vec<String> =
        sqlx::query_scalar("SELECT action FROM platform.audit_log WHERE action LIKE 'paper_approval.%' ORDER BY id").fetch_all(&p.app.pool).await.unwrap();
    assert_eq!(lines, ["paper_approval.switched_on", "paper_approval.switched_off"]);
    assert_eq!(draft(&marta, waiver, 0, "Walk.").await.status, 200);
    assert_eq!(publish(&marta, waiver, 1, None).await.status, 200);
}

async fn sent(p: &Place) -> Vec<(String, String)> {
    p.app.run(Job::Route, None).await.unwrap();
    sqlx::query_as("SELECT kind, state FROM messages.message ORDER BY id").fetch_all(&p.app.pool).await.unwrap()
}
async fn newest(p: &Place) -> Value {
    let id: Uuid = p.one("SELECT id FROM messages.message ORDER BY id DESC LIMIT 1").await;
    serde_json::from_slice::<Value>(&p.app.files.get(&format!("outbox/{id}.json")).await.unwrap().unwrap()).unwrap()["email"].clone()
}
async fn made_person(p: &Place) {
    let mut tx = p.app.pool.begin().await.unwrap();
    harbor::change::event(&mut tx, &common::actor(), "person.created", ("person", p.ada), 1, json!({})).await.unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_message_changes_on_its_day_at_each_club(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    in_zone(&p, p.club, BEHIND).await;
    in_zone(&p, p.other_club, BEHIND).await;
    let path = "/v1/message-kinds/welcome";
    let save = async |subject: &str| {
        let text = json!({ "subject": subject, "preview": "", "blocks": [{ "type": "text", "text": "Hello." }], "sms": "" });
        let r = p.staff.send("PUT", &format!("{path}/draft"), Some(json!({ "language": "en", "text": text, "version": 0 }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    let publish = async |on: Option<NaiveDate>| p.post(&format!("{path}/publish"), json!({ "language": "en", "version": 1, "starts_on": on })).await;
    let subject = async || {
        made_person(&p).await;
        sent(&p).await;
        newest(&p).await["subject"].as_str().unwrap().to_string()
    };
    save("One").await;
    assert_eq!(publish(None).await.status, 200);
    let today: NaiveDate = p.one("SELECT platform.last_today()").await;
    save("Two").await;
    assert_eq!(publish(Some(today)).await.status, 422);
    let r = publish(Some(today + Days::new(1))).await;
    assert_eq!((r.status.as_u16(), &r.body["number"], &r.body["state"]), (200, &json!(2), &json!("waits")), "{}", r.body);
    assert_eq!(subject().await, "One");
    // Nothing goes out in between and is then written over.
    save("Three").await;
    assert_eq!(publish(None).await.status, 409);
    assert_eq!(p.post(&format!("{path}/back"), json!({ "language": "en" })).await.status, 409);
    in_zone(&p, p.club, AHEAD).await;
    assert_eq!(subject().await, "Two", "it is that day at the club that sends");
    let shown = async |club: Uuid| p.staff.get(&format!("{path}/text?club_id={club}")).await.body["text"]["subject"].clone();
    assert_eq!((shown(p.club).await, shown(p.other_club).await), (json!("Two"), json!("One")));

    let off = async |number: i32| p.post(&format!("{path}/call-off"), json!({ "language": "en", "number": number })).await;
    assert_eq!(off(2).await.status, 409, "its day has come somewhere");
    let far: NaiveDate = p.one("SELECT platform.last_today() + 9").await;
    assert_eq!(publish(Some(far)).await.status, 200);
    let r = off(3).await;
    assert_eq!((r.status.as_u16(), &r.body["state"]), (200, &json!("called_off")), "{}", r.body);
    assert_eq!((off(3).await.status.as_u16(), off(7).await.status.as_u16()), (409, 404));
    // An earlier text brought back while a draft is open has the higher number. The draft still wins once it goes out.
    save("Four").await;
    assert_eq!(p.post(&format!("{path}/back"), json!({ "language": "en", "number": 1 })).await.status, 200);
    assert_eq!(subject().await, "One");
    let r = publish(None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(subject().await, "Four");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paper_that_runs_out_is_written_about_once_and_not_when_it_was_signed_again(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    // For a while already, so the day to write about these papers is not one from before it began.
    sql(&p, "UPDATE messages.club_rule SET sends_from = now() - interval '60 days'").await;
    let db = &p.app.pool;
    let waiver = p.template("waiver", "Waiver", "I agree.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": waiver, "renew_months": 12 })).await;
    let (ben, eva) = (person(db, p.club, "Ben", "1990-01-01").await, person(db, p.club, "Eva", "1990-01-01").await);
    email(db, ben, "ben@example.com").await;
    email(db, eva, "eva@example.com").await;
    let today: NaiveDate = p.one("SELECT (now() AT TIME ZONE 'America/New_York')::date").await;
    let signed = async |who: Uuid, on: NaiveDate| {
        let body = json!({ "signed_in": "Old Desk", "papers": [{ "person_id": who, "template_id": waiver, "signed_on": on, "signed_name": "Somebody" }] });
        assert_eq!(p.post("/v1/documents/signed-before", body).await.body["written"], 1);
    };
    let soon = today - Months::new(12) + Days::new(10);
    for who in [p.ada, ben] {
        member(db, who, &[who], p.club, p.plan, "active").await;
        signed(who, soon).await;
    }
    // This one has two months left, and nobody asks a member who left.
    member(db, eva, &[eva], p.club, p.plan, "active").await;
    signed(eva, today - Months::new(10)).await;
    let gone = person(db, p.club, "Kai", "1990-01-01").await;
    member(db, gone, &[gone], p.club, p.plan, "ended").await;
    signed(gone, soon).await;
    let (a, b) = tokio::join!(p.app.run(Job::Remind, None), p.app.run(Job::Remind, None));
    a.unwrap();
    b.unwrap();
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.outbox_event WHERE type = 'document.runs_out_soon'").await, 2);
    // Ben signs before the message is written.
    signed(ben, today).await;
    assert_eq!(sent(&p).await, [("paper_runs_out".into(), "sent".into())]);
    let mail = newest(&p).await;
    let text = mail["text"].as_str().unwrap();
    assert!(text.contains("Waiver for Ada Moss") && !text.contains("{{"), "{text}");
    let token = text.split_whitespace().find_map(|w| w.split_once("/sign#")).unwrap().1;
    let phone = Client::new(&p.app).with("x-harbor-link", token);
    assert_eq!(signs(&phone).await.status, 200);
    sql(&p, "DELETE FROM messages.reminded WHERE kind = 'papers_looked_at'").await;
    p.app.run(Job::Remind, None).await.unwrap();
    assert_eq!(sent(&p).await.iter().filter(|m| m.0 == "paper_runs_out").count(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_birthday_is_only_for_adults_who_said_yes_to_news(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let db = &p.app.pool;
    let today: NaiveDate = p.one("SELECT (now() AT TIME ZONE 'America/New_York')::date").await;
    let born = |years: u32| (today - Months::new(12 * years)).to_string();
    let mut all = Vec::new();
    for (name, years, state, yes) in [("Ada", 40, "active", true), ("Ben", 40, "active", false), ("Eva", 40, "ended", true), ("Kai", 12, "active", true)] {
        let who = person(db, p.club, name, &born(years)).await;
        email(db, who, &format!("{}@example.com", name.to_lowercase())).await;
        member(db, p.ada, &[who], p.club, p.plan, state).await;
        if yes {
            // Written as it is kept, since none is taken for a child any more and an older one may be there.
            sqlx::query(
                "INSERT INTO messages.consent (id, person_id, channel, purpose, agreed, how, actor) VALUES ($1, $2, 'email', 'news', true, 'Ticked it', '{}')",
            )
            .bind(Uuid::now_v7())
            .bind(who)
            .execute(db)
            .await
            .unwrap();
        }
        all.push(who);
    }
    p.app.run(Job::Remind, None).await.unwrap();
    assert!(sent(&p).await.is_empty(), "it is off until a club switches it on");
    let on = json!({ "switched_on": true, "email": true, "sms": false, "any_hour": false, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/message-kinds/birthday", Some(on)).await.status, 200);
    for _ in 0..2 {
        p.app.run(Job::Remind, None).await.unwrap();
    }
    let who: Vec<Uuid> =
        sqlx::query_scalar("SELECT subject_id FROM platform.outbox_event WHERE type = 'person.birthday' ORDER BY id").fetch_all(db).await.unwrap();
    assert!(who.len() == 2 && who.contains(&all[0]) && who.contains(&all[1]), "one adult who left and one child are not greeted");
    assert_eq!(sent(&p).await.iter().filter(|m| m.1 == "sent").count(), 1);
    let written: Vec<String> = sqlx::query_scalar("SELECT address FROM messages.message WHERE state = 'sent'").fetch_all(db).await.unwrap();
    assert_eq!(written, ["ada@example.com"]);
}
