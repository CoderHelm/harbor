//! The switch of a club that Harbor stood in front of, and what was compared before it.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::{Duration, SubsecRound, Utc};
use common::front::{Front, followed_with};
use common::{Client, Reply, someone, with_key};
use harbor::app::Job;
use harbor_core::acting::faults::Fault;
use harbor_core::acting::pretend::{Membership, Person, Session, System};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

struct Club {
    f: Front,
    boss: Client,
    staff: Client,
    class: Uuid,
    move_id: String,
}

/// A class with room for one. Harbor knows a plan that covers it only there, so the two may differ.
async fn club(pool: PgPool) -> Club {
    let starts = (Utc::now() + Duration::days(2)).trunc_subsecs(0);
    let sessions = format!("id,class_type_id,club_id,starts_at,capacity\nS1,T1,C1,{},1\n", starts.to_rfc3339());
    let f = followed_with(pool, &[("class_types", "id,name,minutes,capacity\nT1,Row,45,1\n"), ("class_sessions", &sessions)]).await;
    let saved = f.save(0, &["classes"]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let mut system = System::default();
    system.people.insert("P1".into(), Person::default());
    let one = Membership { person: "P1".into(), plan: "monthly".into(), starts_on: common::day(), ends_on: None, frozen: None, mark: None };
    system.memberships.insert("M1".into(), one);
    system.sessions.insert("S1".into(), Session { places: 1, line: 0, starts_at: starts });
    f.faults(system, &[]).await;
    let class = sqlx::query_scalar("SELECT id FROM bookings.session").fetch_one(&f.pool).await.unwrap();
    let staff = with_key(&f.app, &["bookings.write", "schedule.read", "people.read", "desk.use"]).await;
    let boss = someone(&f.app, &["imports.run", "people.read", "billing.read", "billing.write", "memberships.read", "schedule.read"]).await;
    let move_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM platform.move").fetch_one(&f.pool).await.unwrap().to_string();
    Club { f, boss, staff, class, move_id }
}

impl Club {
    async fn book(&self) -> Reply {
        self.staff.send("POST", "/v1/bookings", Some(json!({ "session_id": self.class, "person_id": self.f.ada }))).await
    }
    async fn front(&self) -> Value {
        let front = self.boss.get(&format!("/v1/clubs/{}/front", self.f.club)).await;
        assert_eq!(front.status, 200, "{}", front.body);
        front.body
    }
    async fn pass(&self) {
        let last: Uuid = sqlx::query_scalar("SELECT id FROM platform.import_batch ORDER BY finished_at DESC LIMIT 1").fetch_one(&self.f.pool).await.unwrap();
        self.boss.send("POST", &format!("/v1/imports/{last}/nobody-shares"), Some(json!({ "name": "Rosa Hale" }))).await;
        for gate in ["data", "billing", "payments", "staff", "back"] {
            let path = format!("/v1/moves/{}/gates/{gate}/pass", self.move_id);
            let passed = self.boss.send("PUT", &path, Some(json!({ "reason": "This is only a test club." }))).await;
            assert_eq!(passed.status, 200, "{}", passed.body);
        }
    }
    async fn press(&self, rehearsal: bool) -> Reply {
        self.boss.send("POST", &format!("/v1/moves/{}/turns", self.move_id), Some(json!({ "what": "club", "rehearsal": rehearsal }))).await
    }
    async fn differ(&self) -> Value {
        let all = self.boss.get(&format!("/v1/clubs/{}/front/compared", self.f.club)).await;
        assert_eq!(all.status, 200, "{}", all.body);
        all.body
    }
    /// Somebody looked at every difference.
    async fn looked(&self) {
        for d in self.differ().await["open"].as_array().unwrap() {
            let path = format!("/v1/clubs/{}/front/compared/{}/look", self.f.club, d["id"].as_str().unwrap());
            let said = self.boss.send("POST", &path, Some(json!({ "note": "The plan is loaded on Monday" }))).await;
            assert_eq!(said.status, 200, "{}", said.body);
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_harbor_would_have_said_is_compared_and_looked_at_before_a_switch(pool: PgPool) {
    let c = club(pool).await;
    assert_eq!(c.book().await.status, 201);
    let asked: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.command WHERE would IS NOT NULL").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(asked, 1);
    // The class filled up here in the meantime, so Harbor would say no to somebody the other system still takes.
    sqlx::query("UPDATE platform.command SET would = 'refused', would_words = 'Row is full.'").execute(&c.f.pool).await.unwrap();
    let all = c.differ().await;
    assert_eq!((&all["compared"], &all["agreed"]), (&json!(1), &json!(0)));
    assert_eq!((&all["open"][0]["there"], &all["open"][0]["harbor"]), (&json!("booked"), &json!("refused")));
    c.pass().await;
    let no = c.press(false).await;
    assert_eq!(no.status, 409);
    assert!(no.body["detail"].as_str().unwrap().contains("nobody has looked"), "{}", no.body);
    assert!(!c.front().await["in_the_way"].as_array().unwrap().is_empty());
    c.looked().await;
    assert_eq!(c.differ().await["open"], json!([]));
    assert_eq!(c.front().await["in_the_way"], json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_switch_waits_for_the_last_answer_and_then_harbor_decides(pool: PgPool) {
    let c = club(pool).await;
    c.f.next(&[Fault::AnswerLost]).await;
    assert_eq!(c.book().await.status, 202);
    c.f.pass(6).await;
    c.pass().await;
    let started = c.press(false).await;
    assert_eq!(started.status, 202, "{}", started.body);
    c.f.app.run(Job::Turn(started.body["id"].as_str().unwrap().parse().unwrap()), None).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM platform.command").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(state, "done", "the booking was found there first");
    let front = c.front().await;
    if front["switched_at"].is_null() {
        // Harbor would have said something else about it, and that is known only now. Then nothing has changed.
        assert_eq!(front["holding_until"], json!(null), "nobody waits any longer");
        c.looked().await;
        let again = c.press(false).await;
        c.f.app.run(Job::Turn(again.body["id"].as_str().unwrap().parse().unwrap()), None).await.unwrap();
    }
    let front = c.front().await;
    assert!(front["areas"].as_array().unwrap().iter().all(|a| a["state"] == "harbor"), "{front}");
    assert_eq!((&front["money_since"], &front["holding_until"]), (&json!(false), &json!(null)));
    let bookings: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings.booking").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!((bookings, c.f.system().await.other.bookings.len()), (1, 1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_rehearsal_never_takes_what_is_passed_on(pool: PgPool) {
    let c = club(pool).await;
    let no = c.press(true).await;
    assert_eq!(no.status, 409);
    assert!(no.body["detail"].as_str().unwrap().contains("Stop passing it on"), "{}", no.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_log_says_who_asked_and_how_it_ended(pool: PgPool) {
    let c = club(pool).await;
    c.f.next(&[Fault::AnswerLost]).await;
    assert_eq!(c.book().await.status, 202);
    c.f.pass(6).await;
    harbor::connected::command::due(&c.f.app).await.unwrap();
    let lines: Vec<(String, String, Value)> =
        sqlx::query_as("SELECT action, actor ->> 'kind', after FROM platform.audit_log WHERE starts_with(action, 'book.') ORDER BY occurred_at, id")
            .fetch_all(&c.f.pool)
            .await
            .unwrap();
    let actions: Vec<&str> = lines.iter().map(|l| l.0.as_str()).collect();
    assert_eq!(actions, ["book.asked", "book.not_known", "book.done"]);
    for (action, kind, after) in &lines {
        assert_eq!(kind, &lines[0].1, "{action} names whoever asked");
        assert_eq!((&after["club_id"], &after["with_id"]), (&json!(c.f.club), &json!(c.class)));
    }
}
