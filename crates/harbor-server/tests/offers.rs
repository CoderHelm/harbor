//! A free place in a program with a price: who is offered it, how long it is kept, and what happens when nobody says anything.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::BTreeSet;

use billing_help::{EVERYTHING, World, send, world};
use chrono::{DateTime, Days, Duration, NaiveDate, Utc};
use common::desk::email;
use common::{Client, Reply, app, program as as_program, with_key, with_person};
use harbor::app::Job;
use harbor::schedule::offers;
use harbor::schedule::time::{write, zone};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

struct Club {
    w: World,
    staff: Client,
    /// She pays and books for every child here.
    ada: Uuid,
    program: String,
}

fn today() -> NaiveDate {
    harbor::billing::settings::today("America/New_York")
}
fn id(v: &Value) -> String {
    v["id"].as_str().unwrap_or_else(|| panic!("no id in {v}")).to_string()
}
fn time(v: &Value) -> DateTime<Utc> {
    v.as_str().unwrap_or_else(|| panic!("no time: {v}")).parse().unwrap()
}
/// Close enough for a test that took a while.
fn about(a: DateTime<Utc>, b: DateTime<Utc>) -> bool {
    (a - b).abs() < Duration::minutes(2)
}

impl Club {
    /// A program with two places, for 400 dollars, that starts on a day. The club writes to its members.
    async fn new(pool: PgPool, starts: NaiveDate) -> Self {
        let w = world(app(pool), &["good"]).await;
        let mut may = EVERYTHING.to_vec();
        may.extend(["schedule.read", "schedule.write", "bookings.write", "desk.use", "people.write", "messages.send"]);
        let staff = with_person(&w.app, &may).await;
        let ada = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
        let mut c = Self { w, staff, ada, program: String::new() };
        let group = c.ok("POST", "/v1/activity-groups", json!({ "name": "Water" })).await;
        let class = json!({ "group_id": group["id"], "kind": "class", "name": "Learn to Sail", "minutes": 60, "capacity": 10 });
        let class = c.ok("POST", "/v1/activities", class).await;
        let season =
            json!({ "club_id": c.w.club, "kind": "term", "name": "Winter", "starts_on": starts, "ends_on": starts + Days::new(55), "state": "published" });
        let season = c.ok("POST", "/v1/seasons", season).await;
        let made =
            json!({ "season_id": season["id"], "activity_id": class["id"], "name": "Junior Sailing", "capacity": 2, "waitlist_size": 8, "state": "published" });
        c.program = id(&c.ok("POST", "/v1/programs", made).await);
        let version = c.detail().await["version"].as_i64();
        let r = send(&c.staff, "PUT", &format!("/v1/programs/{}/price", c.program), json!({ "money": "here", "amount_minor": 40_000 }), version).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let rule = json!({ "club_id": c.w.club, "sends_from": "2020-01-01T00:00:00Z", "quiet_from": "00:00:00", "quiet_until": "00:00:00", "most_a_day": 50, "price_days": 30,
            "postal": "1 Pier Road", "version": 0 });
        let r = c.staff.send("PUT", "/v1/message-rules", Some(rule)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        c
    }
    async fn soon(pool: PgPool) -> Self {
        Self::new(pool, today() + Days::new(5)).await
    }
    async fn ask(&self, method: &str, path: &str, body: Value) -> Reply {
        send(&self.staff, method, path, body, None).await
    }
    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let r = self.ask(method, path, body).await;
        assert!(r.status.is_success(), "{method} {path}: {} {}", r.status, r.body);
        r.body
    }
    async fn detail(&self) -> Value {
        let r = self.staff.get(&format!("/v1/programs/{}", self.program)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }
    async fn sql(&self, text: &'static str) {
        sqlx::query(text).execute(&self.w.pool).await.unwrap();
    }
    async fn kids(&self, many: usize) -> Vec<Uuid> {
        let ids: Vec<Uuid> = (0..many).map(|_| Uuid::now_v7()).collect();
        sqlx::query("INSERT INTO people.person (id, first_name, last_name, birth_date) SELECT id, 'Kid', 'Moss ' || n, current_date - 3650 FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n)")
            .bind(&ids)
            .execute(&self.w.pool)
            .await
            .unwrap();
        for kid in &ids {
            self.cares(self.ada, *kid, "{book_for,pay_for,view}").await;
        }
        ids
    }
    async fn cares(&self, who: Uuid, kid: Uuid, rights: &str) {
        sqlx::query(
            "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) VALUES (gen_random_uuid(), $1, $2, 'guardian', $3::text[])",
        )
        .bind(who)
        .bind(kid)
        .bind(rights)
        .execute(&self.w.pool)
        .await
        .unwrap();
    }
    fn path(&self) -> String {
        format!("/v1/programs/{}/enrolments", self.program)
    }
    /// Staff enroll somebody who agrees to pay.
    async fn sell(&self, kid: Uuid) -> Reply {
        let q = self.staff.get(&format!("/v1/programs/{}/quote?person_id={kid}", self.program)).await.body;
        self.ask("POST", &self.path(), json!({ "person_id": kid, "payer_id": q["payer_id"], "seen": q["seen"], "agreed": true })).await
    }
    /// Both places are taken by the first two, and the others wait in their order.
    async fn full(&self, kids: &[Uuid]) -> Vec<Value> {
        let mut all = Vec::new();
        for (n, kid) in kids.iter().enumerate() {
            let r = if n < 2 { self.sell(*kid).await } else { self.ask("POST", &self.path(), json!({ "person_id": kid, "or_wait": true })).await };
            assert_eq!((r.status.as_u16(), &r.body["state"]), (201, &json!(if n < 2 { "enrolled" } else { "waiting" })), "{}", r.body);
            all.push(r.body);
        }
        all
    }
    async fn end(&self, enrolment: &Value) -> Value {
        self.ok("POST", &format!("/v1/enrolments/{}/cancel", id(enrolment)), json!({ "reason": null })).await
    }
    async fn give_on(&self, enrolment: &Value, reason: &str) -> Reply {
        self.ask("POST", &format!("/v1/enrolments/{}/offer/end", id(enrolment)), json!({ "reason": reason })).await
    }
    /// The work that comes by, with the rights Harbor has at a club.
    async fn look(&self) -> bool {
        offers::look(&as_program(&self.w.app).await).await.unwrap()
    }
    /// Messages go out, and then the work comes by.
    async fn tell(&self) {
        self.w.app.run(Job::Route, None).await.unwrap();
        self.look().await;
    }
    /// So many hours go by for the places that are kept and for what was sent about them.
    async fn hours(&self, hours: i32) {
        for sql in [
            "UPDATE bookings.offer SET made_at = made_at - make_interval(hours => $1), told_at = told_at - make_interval(hours => $1) WHERE ended_at IS NULL",
            "UPDATE messages.message SET sent_at = sent_at - make_interval(hours => $1), created_at = created_at - make_interval(hours => $1)",
        ] {
            sqlx::query(sql).bind(hours).execute(&self.w.pool).await.unwrap();
        }
    }
    /// Who has a place kept, in the order of the line.
    async fn kept(&self) -> Vec<(Uuid, Value)> {
        let waits = self.detail().await["waitlist"].clone();
        let all = waits.as_array().unwrap().iter().filter(|w| !w["offer"].is_null());
        all.map(|w| (w["person_id"].as_str().unwrap().parse().unwrap(), w["offer"].clone())).collect()
    }
    async fn kept_for(&self) -> Vec<Uuid> {
        self.kept().await.into_iter().map(|k| k.0).collect()
    }
    async fn waiting(&self) -> Vec<Uuid> {
        self.detail().await["waitlist"].as_array().unwrap().iter().map(|w| w["person_id"].as_str().unwrap().parse().unwrap()).collect()
    }
    /// Kind, state, address and whom it is about, oldest first. Only of what is about a free place or leaving.
    async fn wrote(&self) -> Vec<(String, String, Option<String>, Option<Uuid>)> {
        sqlx::query_as("SELECT kind, state, address, about_id FROM messages.message WHERE kind IN ('course_offer', 'course_offer_over', 'course_cancelled', 'course_place') ORDER BY id")
            .fetch_all(&self.w.pool)
            .await
            .unwrap()
    }
    /// How each offer ended.
    async fn ends(&self) -> Vec<Option<String>> {
        sqlx::query_scalar("SELECT ended_how FROM bookings.offer ORDER BY id").fetch_all(&self.w.pool).await.unwrap()
    }
    async fn bills(&self) -> (i64, i64) {
        (self.w.owes(0).await, self.w.number("SELECT count(*) FROM billing.place WHERE club_id = $1").await)
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_free_place_is_kept_for_the_next_in_line_for_a_day(pool: PgPool) {
    let c = Club::soon(pool).await;
    email(&c.w.pool, c.ada, "ada@example.com").await;
    let kids = c.kids(5).await;
    let all = c.full(&kids).await;
    assert!(!c.look().await && c.kept().await.is_empty(), "nothing is free");
    let bills = c.bills().await;
    c.end(&all[0]).await;
    // The day begins when the message goes out, so until then there is no end.
    let kept = c.kept().await;
    assert_eq!((kept.len(), kept[0].0, &kept[0].1["kept_until"], &kept[0].1["not_told"]), (1, kids[2], &Value::Null, &json!(false)));
    let o = c.detail().await;
    assert_eq!((&o["taken"], &o["kept"], &o["waiting"]), (&json!(1), &json!(1), &json!(3)));
    c.hours(30).await;
    c.look().await;
    assert_eq!(c.kept_for().await, [kids[2]], "nobody loses time by a message that has not gone");
    c.tell().await;
    let until = time(&c.kept().await[0].1["kept_until"]);
    assert!(about(until, Utc::now() + Duration::hours(24)), "{until}");
    assert_eq!(c.kept().await[0].1["kept_until_local"], write(zone("America/New_York").unwrap(), until));
    let offer = |kid: Uuid| ("course_offer".to_string(), "sent".to_string(), Some("ada@example.com".to_string()), Some(kid));
    assert_eq!(c.wrote().await.last(), Some(&offer(kids[2])));
    // Almost a day later it is still theirs, however often the work comes by.
    c.hours(23).await;
    c.look().await;
    assert!(!c.look().await);
    assert_eq!(c.kept_for().await, [kids[2]]);
    // A day later it goes to the next. Whoever let it pass is off the waitlist and told so, once.
    c.hours(2).await;
    assert!(c.look().await);
    assert_eq!((c.kept_for().await, c.waiting().await), (vec![kids[3]], vec![kids[3], kids[4]]));
    c.tell().await;
    c.tell().await;
    let wrote = c.wrote().await;
    assert_eq!(wrote.iter().filter(|m| m.3 == Some(kids[2])).map(|m| m.0.as_str()).collect::<Vec<_>>(), ["course_offer", "course_offer_over"]);
    assert_eq!(wrote.iter().filter(|m| m.3 == Some(kids[3])).count(), 1);
    assert_eq!(c.bills().await, bills, "nobody is billed by an offer");
    // They join again at the end of the line.
    c.ok("POST", &c.path(), json!({ "person_id": kids[2], "or_wait": true })).await;
    assert_eq!(c.waiting().await, [kids[3], kids[4], kids[2]]);
    // Taken in time it is a place like any other, with one bill.
    let sold = c.sell(kids[3]).await;
    assert_eq!((sold.status.as_u16(), &sold.body["state"], &sold.body["place"]["how"]), (201, &json!("enrolled"), &json!("billed")), "{}", sold.body);
    assert_eq!(c.bills().await, (bills.0 + 40_000, bills.1 + 1));
    assert_eq!((c.ends().await, c.kept_for().await), (vec![Some("let_pass".into()), Some("taken".into())], vec![]));
    assert!(!c.look().await);
    c.w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_free_places_are_two_offers_and_two_runs_at_once_make_no_more(pool: PgPool) {
    let c = Club::soon(pool).await;
    email(&c.w.pool, c.ada, "ada@example.com").await;
    let kids = c.kids(6).await;
    let all = c.full(&kids).await;
    c.end(&all[0]).await;
    c.end(&all[1]).await;
    assert_eq!(c.kept_for().await, kids[2..4]);
    c.tell().await;
    assert_eq!(c.wrote().await.iter().filter(|m| m.0 == "course_offer").count(), 2);
    // Both days are over, and two machines look at once.
    c.hours(25).await;
    let app = as_program(&c.w.app).await;
    let (a, b) = tokio::join!(offers::look(&app), offers::look(&app));
    a.unwrap();
    b.unwrap();
    assert_eq!((c.kept_for().await, c.waiting().await), (kids[4..].to_vec(), kids[4..].to_vec()));
    assert_eq!(c.ends().await, [Some("let_pass".into()), Some("let_pass".into()), None, None]);
    // A place that came free without anybody ending one, such as by a change in the database, is found by the work.
    c.ok("POST", &c.path(), json!({ "person_id": kids[2], "or_wait": true })).await;
    c.sql("UPDATE bookings.offering SET capacity = 3").await;
    assert!(c.look().await);
    assert_eq!(c.kept_for().await, [kids[4], kids[5], kids[2]]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_late_run_gives_everybody_their_whole_day(pool: PgPool) {
    let c = Club::soon(pool).await;
    email(&c.w.pool, c.ada, "ada@example.com").await;
    let kids = c.kids(4).await;
    let all = c.full(&kids).await;
    c.end(&all[0]).await;
    c.w.app.run(Job::Route, None).await.unwrap();
    // The work comes by ten hours after the message went out, and counts from the message.
    c.hours(10).await;
    c.look().await;
    assert!(about(time(&c.kept().await[0].1["kept_until"]), Utc::now() + Duration::hours(14)));
    // It stands still for two days. The place has not gone to the next yet, so it can still be taken.
    c.hours(48).await;
    assert_eq!(c.sell(kids[2]).await.status, 201);
    // And the next one has a whole day from their own message.
    c.end(&all[1]).await;
    c.hours(48).await;
    c.tell().await;
    assert_eq!(c.kept_for().await, [kids[3]]);
    assert!(about(time(&c.kept().await[0].1["kept_until"]), Utc::now() + Duration::hours(24)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_cannot_be_told_keeps_the_place_and_the_desk_sees_it(pool: PgPool) {
    let c = Club::soon(pool).await;
    let kids = c.kids(9).await;
    let all = c.full(&kids).await;
    c.end(&all[0]).await;
    let untold = async |kid: Uuid, why: &str| {
        let kept = c.kept().await;
        assert_eq!((kept.len(), kept[0].0, &kept[0].1["not_told"]), (1, kid, &json!(true)), "{why}");
        assert!(about(time(&kept[0].1["kept_until"]), Utc::now() + Duration::hours(24)), "{why}: {}", kept[0].1);
    };
    c.tell().await;
    untold(kids[2], "nobody has an address").await;
    c.hours(23).await;
    c.look().await;
    assert_eq!(c.kept_for().await, [kids[2]], "it stays theirs for the day");
    // The address is there now, and the kind of message is switched off.
    email(&c.w.pool, c.ada, "ada@example.com").await;
    c.sql("INSERT INTO messages.kind_rule (kind, switched_on, email, sms, any_hour) VALUES ('course_offer', false, true, false, true)").await;
    c.give_on(&all[2], "Called, they are away").await;
    c.tell().await;
    untold(kids[3], "the kind is off").await;
    c.sql("DELETE FROM messages.kind_rule").await;
    // The way out is switched off while the message waits.
    c.give_on(&all[3], "Called").await;
    c.w.app.run(Job::Route, None).await.unwrap();
    c.sql("UPDATE messages.message SET state = 'waiting', sent_at = NULL, due_at = now() + interval '1 hour' WHERE kind = 'course_offer' AND state = 'sent'")
        .await;
    c.look().await;
    assert_eq!(c.kept().await[0].1["kept_until"], Value::Null, "it can still go");
    c.sql("UPDATE messages.adapter SET switched_on = false").await;
    c.look().await;
    untold(kids[4], "the way is off").await;
    c.sql("UPDATE messages.adapter SET switched_on = true").await;
    // It goes out after all, hours later, and they have a day from then.
    c.hours(5).await;
    c.sql("UPDATE messages.message SET due_at = now() WHERE state = 'waiting'").await;
    c.tell().await;
    let kept = c.kept().await;
    assert_eq!((kept[0].0, &kept[0].1["not_told"]), (kids[4], &json!(false)));
    assert!(about(time(&kept[0].1["kept_until"]), Utc::now() + Duration::hours(24)));
    // One that came back is no word, and takes no time away.
    c.hours(4).await;
    c.sql("UPDATE messages.message SET state = 'came_back' WHERE kind = 'course_offer' AND state = 'sent'").await;
    c.look().await;
    let kept = c.kept().await;
    assert_eq!((kept[0].0, &kept[0].1["not_told"]), (kids[4], &json!(true)));
    assert!(about(time(&kept[0].1["kept_until"]), Utc::now() + Duration::hours(20)));
    // A club that does not write to its members at all.
    c.sql("UPDATE messages.club_rule SET sends_from = NULL").await;
    c.give_on(&all[4], "Called").await;
    c.tell().await;
    untold(kids[5], "the club sends nothing").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_child_s_place_is_told_to_the_parent_who_may_book(pool: PgPool) {
    let c = Club::soon(pool).await;
    email(&c.w.pool, c.ada, "ada@example.com").await;
    let kids = c.kids(4).await;
    // The other parent signs for the child and may not book. A grandparent may book, and does not pay.
    let others: Vec<Uuid> = vec![Uuid::now_v7(), Uuid::now_v7()];
    sqlx::query("INSERT INTO people.person (id, first_name, last_name, birth_date) SELECT unnest($1::uuid[]), 'Ben', 'Moss', '1975-01-01'")
        .bind(&others)
        .execute(&c.w.pool)
        .await
        .unwrap();
    for (n, (who, rights)) in others.iter().zip(["{sign_for,view}", "{book_for}"]).enumerate() {
        email(&c.w.pool, *who, &format!("ben{n}@example.com")).await;
        c.cares(*who, kids[2], rights).await;
    }
    c.sql("UPDATE people.relationship SET created_at = created_at - interval '1 year' WHERE NOT 'pay_for' = ANY(rights)").await;
    let all = c.full(&kids).await;
    c.end(&all[0]).await;
    c.tell().await;
    let to = |kind: &str| (kind.to_string(), "sent".to_string(), Some("ada@example.com".to_string()), Some(kids[2]));
    assert_eq!(c.wrote().await.last(), Some(&to("course_offer")));
    let text: String = sqlx::query_scalar("SELECT body FROM messages.message WHERE kind = 'course_offer'").fetch_one(&c.w.pool).await.unwrap();
    assert!(text.contains("24 hours") && text.contains("Junior Sailing") && text.contains("Nothing is charged until you say yes"), "{text}");
    // The one who pays has no address any more, so whoever else may book hears that it is over.
    c.sql("UPDATE people.person_contact SET ended_at = now() WHERE value = 'ada@example.com'").await;
    c.hours(25).await;
    c.look().await;
    c.tell().await;
    let over = c.wrote().await.into_iter().find(|m| m.0 == "course_offer_over").unwrap();
    assert_eq!((over.1.as_str(), over.2.as_deref(), over.3), ("sent", Some("ben1@example.com"), Some(kids[2])));
}

/// The start of a program ends an offer before the day is over, and shortly before it nothing is offered by itself.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_place_is_kept_until_the_program_starts_at_the_latest(pool: PgPool) {
    let clock = zone("America/New_York").unwrap();
    // On a whole minute, as classes begin.
    let first = DateTime::from_timestamp((Utc::now().timestamp() / 60 + 5 * 60) * 60, 0).unwrap();
    let local = write(clock, first);
    let c = Club::new(pool, local[..10].parse().unwrap()).await;
    email(&c.w.pool, c.ada, "ada@example.com").await;
    let o = c.detail().await;
    let class = json!({ "activity_id": o["activity_id"], "club_id": c.w.club, "offering_id": c.program, "starts_local": local, "publish": true });
    c.ok("POST", "/v1/schedule/sessions", class).await;
    let kids = c.kids(5).await;
    let all = c.full(&kids).await;
    c.end(&all[0]).await;
    c.tell().await;
    let kept = c.kept().await;
    assert_eq!((kept[0].0, time(&kept[0].1["kept_until"]), &kept[0].1["kept_until_local"]), (kids[2], first, &json!(local)));
    let text: String = sqlx::query_scalar("SELECT body FROM messages.message WHERE kind = 'course_offer'").fetch_one(&c.w.pool).await.unwrap();
    assert!(text.contains("Kept no later than"), "{text}");
    // With less than two hours left the next one is not offered it. Nobody is passed over by chance either: the desk decides, with a reason.
    c.sql("UPDATE bookings.session SET starts_at = starts_at - interval '220 minutes', ends_at = ends_at - interval '220 minutes'").await;
    let kept = c.kept().await;
    assert_eq!((kept.len(), kept[0].0), (1, kids[2]), "what was offered stands until the start");
    assert_eq!(kept[0].1["next"], "desk", "nobody is offered it by itself any more");
    c.end(&all[2]).await;
    c.look().await;
    assert_eq!((c.kept_for().await, c.waiting().await), (vec![], vec![kids[3], kids[4]]));
    let no = c.sell(kids[4]).await;
    assert!(no.status == 422 && no.body["detail"].as_str().unwrap().contains("waiting longer"), "{}", no.body);
    assert_eq!(c.sell(kids[3]).await.status, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_taken_off_when_the_start_came_before_the_message(pool: PgPool) {
    let c = Club::soon(pool).await;
    email(&c.w.pool, c.ada, "ada@example.com").await;
    let kids = c.kids(4).await;
    let all = c.full(&kids).await;
    c.end(&all[0]).await;
    c.sql("UPDATE bookings.season SET starts_on = starts_on - 20").await;
    c.look().await;
    assert_eq!((c.waiting().await, c.kept_for().await, c.ends().await), (kids[2..].to_vec(), vec![], vec![Some("too_late".into())]));
    // The message does not go out afterwards, because it is no longer so.
    c.tell().await;
    assert_eq!(c.wrote().await.iter().filter(|m| m.0 == "course_offer").map(|m| m.1.as_str()).collect::<Vec<_>>(), ["not_sent"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_see_the_place_as_taken_and_give_it_on_with_a_reason(pool: PgPool) {
    let c = Club::soon(pool).await;
    email(&c.w.pool, c.ada, "ada@example.com").await;
    let kids = c.kids(6).await;
    let all = c.full(&kids[..5]).await;
    c.end(&all[0]).await;
    c.tell().await;
    // Neither somebody new nor the next in line gets it, and staff read for whom it is kept and until when.
    let until = c.kept().await[0].1["kept_until_local"].as_str().unwrap().to_string();
    let (day, at) = until.split_once('T').unwrap();
    for kid in [kids[5], kids[3]] {
        let no = c.sell(kid).await;
        let said = no.body["detail"].as_str().unwrap().to_string();
        assert!(no.status == 409 && said.contains(&format!("is kept for Kid Moss 3 until {at} on {day}")), "{said}");
    }
    // Nor can the program become smaller than what is taken and kept.
    let o = c.detail().await;
    let mut smaller = json!({ "capacity": 1 });
    for name in ["season_id", "activity_id", "name", "waitlist_size", "state"] {
        smaller[name] = o[name].clone();
    }
    let no = send(&c.staff, "PUT", &format!("/v1/programs/{}", c.program), smaller, o["version"].as_i64()).await;
    assert_eq!((no.status.as_u16(), no.body["field"].as_str()), (422, Some("capacity")), "{}", no.body);
    // It takes a reason, the right to book, and a place that is kept.
    assert_eq!(c.give_on(&all[2], "  ").await.status, 422);
    assert_eq!(c.give_on(&all[3], "Called").await.status, 409);
    let reader = with_key(&c.w.app, &["schedule.read"]).await;
    let path = format!("/v1/enrolments/{}/offer/end", id(&all[2]));
    assert_eq!(send(&reader, "POST", &path, json!({ "reason": "Called" }), None).await.status, 403);
    assert_eq!(c.kept_for().await, [kids[2]]);
    let bills = c.bills().await;
    let gone = c.give_on(&all[2], "They moved to another town").await;
    assert_eq!((gone.status.as_u16(), &gone.body["state"], &gone.body["reason"]), (200, &json!("cancelled"), &Value::Null), "{}", gone.body);
    assert_eq!((c.kept_for().await, c.waiting().await), (vec![kids[3]], vec![kids[3], kids[4]]));
    assert_eq!(c.give_on(&all[2], "Again").await.status, 409);
    let noted: Value = sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'enrolment.went_on'").fetch_one(&c.w.pool).await.unwrap();
    assert_eq!((&noted["name"], &noted["reason"]), (&json!("Junior Sailing"), &json!("They moved to another town")));
    c.tell().await;
    let text: String = sqlx::query_scalar("SELECT body FROM messages.message WHERE kind = 'course_offer_over'").fetch_one(&c.w.pool).await.unwrap();
    assert!(text.contains("join the waitlist again") && !text.contains("another town"), "{text}");
    // Leaving is the same for the next in line.
    c.end(&all[3]).await;
    assert_eq!((c.kept_for().await, c.bills().await), (vec![kids[4]], bills));
    assert_eq!(c.ends().await, [Some("given_on".into()), Some("left".into()), None]);
}

/// However somebody goes off the waitlist, no place stays kept for them.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_place_stays_kept_for_somebody_who_is_removed(pool: PgPool) {
    let c = Club::soon(pool).await;
    let kids = c.kids(4).await;
    let all = c.full(&kids).await;
    c.end(&all[0]).await;
    let for_nobody = || async {
        let sql = "SELECT count(*) FROM bookings.offer f JOIN bookings.enrolment e ON e.id = f.enrolment_id WHERE f.ended_at IS NULL AND e.state <> 'waiting'";
        sqlx::query_scalar::<_, i64>(sql).fetch_one(&c.w.pool).await.unwrap()
    };
    // Removed as anybody else on the waitlist, the place goes to the next.
    c.end(&all[2]).await;
    assert_eq!((c.kept_for().await, for_nobody().await), (vec![kids[3]], 0));
    // And with nobody next it is free for everybody.
    c.end(&all[3]).await;
    let o = c.detail().await;
    assert_eq!((&o["taken"], &o["kept"], &o["waiting"], for_nobody().await), (&json!(1), &json!(0), &json!(0), 0));
    assert_eq!(c.ends().await, [Some("left".into()), Some("left".into())]);
    let new = c.kids(1).await[0];
    assert_eq!(c.sell(new).await.status, 201);
    // The same when the whole program is cancelled.
    let waits = c.kids(1).await[0];
    c.ok("POST", &c.path(), json!({ "person_id": waits, "or_wait": true })).await;
    c.end(&all[1]).await;
    assert_eq!(c.kept_for().await, [waits]);
    let o = c.detail().await;
    let mut gone = json!({ "capacity": 2, "state": "cancelled", "reason": "The boats are broken" });
    for name in ["season_id", "activity_id", "name", "waitlist_size"] {
        gone[name] = o[name].clone();
    }
    let r = send(&c.staff, "PUT", &format!("/v1/programs/{}", c.program), gone, o["version"].as_i64()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!((&c.detail().await["kept"], for_nobody().await), (&json!(0), 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_read_whom_to_call_and_what_happens_to_the_place(pool: PgPool) {
    let c = Club::soon(pool).await;
    let kids = c.kids(4).await;
    let all = c.full(&kids).await;
    c.end(&all[0]).await;
    c.tell().await;
    let offer = async |by: &Client| {
        let r = by.get(&format!("/v1/programs/{}", c.program)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body["waitlist"].as_array().unwrap().iter().find(|w| !w["offer"].is_null()).unwrap()["offer"].clone()
    };
    // No number is on file, neither the child's nor the parent's, and no message can go to anybody.
    let first = offer(&c.staff).await;
    assert_eq!(
        (&first["not_told"], &first["call"]["phone"], &first["tells"], &first["next"]),
        (&json!(true), &Value::Null, &json!("nobody"), &json!("offered"))
    );
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES (gen_random_uuid(), $1, 'phone', '+12125550148', true)")
        .bind(c.ada)
        .execute(&c.w.pool)
        .await
        .unwrap();
    let call = offer(&c.staff).await["call"].clone();
    assert_eq!((call["person_id"].as_str(), call["phone"].as_str()), (Some(c.ada.to_string().as_str()), Some("+12125550148")), "{call}");
    // Whoever sees the schedule and no people reads that nobody was told, and no number.
    let reader = with_key(&c.w.app, &["schedule.read"]).await;
    let seen = offer(&reader).await;
    assert_eq!((&seen["not_told"], &seen["call"]), (&json!(true), &Value::Null), "{seen}");
    // With an address whoever books for the child would hear of it.
    email(&c.w.pool, c.ada, "ada@example.com").await;
    assert_eq!(offer(&c.staff).await["tells"], "other");
    c.sql("UPDATE people.person SET birth_date = '1990-01-01' WHERE first_name = 'Kid'").await;
    assert_eq!(offer(&c.staff).await["tells"], "other", "somebody grown up without an address of their own");
    email(&c.w.pool, kids[2], "kid@example.com").await;
    assert_eq!(offer(&c.staff).await["tells"], "them");
    c.sql("UPDATE messages.adapter SET switched_on = false").await;
    assert_eq!(offer(&c.staff).await["tells"], "nobody");
    // The only other one who waits is too old by now, so the place would be free for everybody. And it is.
    c.sql("UPDATE people.person SET birth_date = current_date - 3650 WHERE first_name = 'Kid'").await;
    c.sql("UPDATE bookings.offering SET min_age = 5, max_age = 11").await;
    sqlx::query("UPDATE people.person SET birth_date = current_date - 7000 WHERE id = $1").bind(kids[3]).execute(&c.w.pool).await.unwrap();
    assert_eq!(offer(&c.staff).await["next"], "free");
    assert_eq!(c.give_on(&all[2], "They called").await.status, 200);
    let o = c.detail().await;
    assert_eq!((&o["taken"], &o["kept"], &o["waiting"]), (&json!(1), &json!(0), &json!(1)));
    let new = c.kids(1).await[0];
    assert_eq!(c.sell(new).await.status, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_in_line_who_may_still_join_is_asked(pool: PgPool) {
    let c = Club::soon(pool).await;
    email(&c.w.pool, c.ada, "ada@example.com").await;
    let kids = c.kids(5).await;
    let all = c.full(&kids).await;
    // The first of those who wait is too old by now. The second was let in with a reason.
    c.sql("UPDATE bookings.offering SET min_age = 5, max_age = 11").await;
    sqlx::query("UPDATE people.person SET birth_date = current_date - 7000 WHERE id = ANY($1)").bind(&kids[2..4]).execute(&c.w.pool).await.unwrap();
    sqlx::query("UPDATE bookings.enrolment SET reason = 'Helps the coach' WHERE person_id = $1").bind(kids[3]).execute(&c.w.pool).await.unwrap();
    c.end(&all[0]).await;
    assert_eq!(c.kept_for().await, [kids[3]]);
    // That reason is still good when they take it.
    assert_eq!(c.sell(kids[3]).await.status, 201);
    c.end(&all[1]).await;
    assert_eq!(c.kept_for().await, [kids[4]]);
    assert_eq!(c.waiting().await.into_iter().collect::<BTreeSet<_>>(), BTreeSet::from([kids[2], kids[4]]), "nobody loses their place in line by it");
    // Once Harbor asks for no money people move up by themselves, as before.
    let version = c.detail().await["version"].as_i64();
    let r = send(&c.staff, "PUT", &format!("/v1/programs/{}/price", c.program), json!({ "money": "outside" }), version).await;
    assert_eq!(r.status, 200, "{}", r.body);
    c.look().await;
    let o = c.detail().await;
    assert_eq!((&o["taken"], &o["kept"], &o["waiting"]), (&json!(2), &json!(0), &json!(1)), "{o}");
}
