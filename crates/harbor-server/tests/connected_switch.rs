//! The switch of a club that Harbor stood in front of, and what was compared before it.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::{Duration, SubsecRound, Utc};
use common::front::{Front, followed_with};
use common::{Client, Reply, program, someone, with_key};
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
    club_with(pool, 1).await
}

async fn club_with(pool: PgPool, places: usize) -> Club {
    let starts = (Utc::now() + Duration::days(2)).trunc_subsecs(0);
    let sessions = format!("id,class_type_id,club_id,starts_at,capacity\nS1,T1,C1,{},{places}\n", starts.to_rfc3339());
    let f = followed_with(pool, &[("class_types", "id,name,minutes,capacity\nT1,Row,45,1\n"), ("class_sessions", &sessions)]).await;
    let saved = f.save(0, &["classes"]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let mut system = System::default();
    system.people.insert("P1".into(), Person::default());
    let one = Membership {
        person: "P1".into(),
        plan: "monthly".into(),
        starts_on: common::day(),
        ends_on: None,
        frozen: None,
        mark: None,
        made_at: Default::default(),
    };
    system.memberships.insert("M1".into(), one);
    system.sessions.insert("S1".into(), Session { places, line: 0, starts_at: starts, opens_at: None });
    f.faults(system, &[]).await;
    let class = sqlx::query_scalar("SELECT id FROM bookings.session").fetch_one(&f.pool).await.unwrap();
    let staff = with_key(&f.app, &["bookings.write", "schedule.read", "people.read", "desk.use"]).await;
    let boss = someone(&f.app, &["settings.manage", "imports.run", "people.read", "billing.read", "billing.write", "memberships.read", "schedule.read"]).await;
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
    assert!(no.body["detail"].as_str().unwrap().contains("not been reviewed"), "{}", no.body);
    assert!(!c.front().await["in_the_way"].as_array().unwrap().is_empty());
    c.looked().await;
    assert_eq!(c.differ().await["open"], json!([]));
    assert_eq!(c.front().await["in_the_way"], json!([]));
}

/// Both say no to a second booking of the same class, so there is nothing for anybody to look at.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_booking_of_the_same_class_is_no_difference(pool: PgPool) {
    let c = club_with(pool, 5).await;
    // Harbor would take anybody into this class.
    sqlx::query("UPDATE bookings.booking_rule SET who = 'everyone'").execute(&c.f.pool).await.unwrap();
    assert_eq!(c.book().await.status, 201);
    let first = c.differ().await;
    let twice = c.book().await;
    assert_eq!(twice.status, 409, "{}", twice.body);
    let said: (String, String, String) =
        sqlx::query_as("SELECT there, would, would_words FROM platform.compared ORDER BY asked_at DESC LIMIT 1").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(said, ("refused".into(), "refused".into(), "They are already booked.".into()));
    let now = c.differ().await;
    assert_eq!(now["agreed"].as_i64(), first["agreed"].as_i64().map(|n| n + 1));
    assert_eq!(now["open"], first["open"]);
}

/// Each difference is looked at by a person who gives a reason. No program does it, and nothing does it by itself.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_marks_a_difference_and_each_one_alone(pool: PgPool) {
    let c = club_with(pool, 5).await;
    let booked = c.book().await;
    assert_eq!(booked.status, 201, "{}", booked.body);
    let id: Uuid = sqlx::query_scalar("SELECT id FROM bookings.booking").fetch_one(&c.f.pool).await.unwrap();
    let gone = c.staff.send("POST", &format!("/v1/bookings/{id}/cancel"), Some(json!({}))).await;
    assert!(gone.status.is_success(), "{}", gone.body);
    // Harbor's own rules say something else about both.
    sqlx::query("UPDATE platform.command SET would = CASE kind WHEN 'book' THEN 'refused' ELSE 'lose_session' END").execute(&c.f.pool).await.unwrap();
    let ids: Vec<String> = c.differ().await["open"].as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap().into()).collect();
    assert_eq!(ids.len(), 2);
    let path = |id: &str| format!("/v1/clubs/{}/front/compared/{id}/look", c.f.club);
    let why = || Some(json!({ "note": "The plan is loaded on Monday" }));
    let marked =
        async || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.command WHERE would_looked_by IS NOT NULL").fetch_one(&c.f.pool).await.unwrap();

    let program_of_somebody = with_key(&c.f.app, &["imports.run", "settings.manage"]).await;
    assert_eq!(program_of_somebody.send("POST", &path(&ids[0]), why()).await.status, 403, "a key is nobody who can look");
    assert_eq!(c.boss.send("POST", &path(&ids[0]), Some(json!({ "note": " " }))).await.status, 422, "a reason is needed");
    harbor::connected::command::due(&program(&c.f.app).await).await.unwrap();
    c.pass().await;
    assert_eq!(c.press(false).await.status, 409);
    assert_eq!(marked().await, 0, "neither the regular work nor a refused switch marks anything");

    assert_eq!(c.boss.send("POST", &path(&ids[0]), why()).await.status, 200);
    assert_eq!(marked().await, 1, "one look is for one difference");
    let no = c.press(false).await;
    assert_eq!(no.status, 409, "the other one is still open");
    assert!(no.body["detail"].as_str().unwrap().contains("not been reviewed"), "{}", no.body);
    assert_eq!(c.boss.send("POST", &path(&ids[1]), why()).await.status, 200);
    let kept: Vec<(String, String)> =
        sqlx::query_as("SELECT actor ->> 'kind', after ->> 'reason' FROM platform.audit_log WHERE action = 'difference.looked_at'")
            .fetch_all(&c.f.pool)
            .await
            .unwrap();
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(|(_, reason)| reason == "The plan is loaded on Monday"), "{kept:?}");
    let started = c.press(false).await;
    assert_eq!(started.status, 202, "{}", started.body);
}

/// A type of class that moves first takes its rules with it, so its differences are looked at before, and only its own.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_type_of_class_moves_only_after_its_own_differences(pool: PgPool) {
    let c = club_with(pool, 5).await;
    assert_eq!(c.book().await.status, 201);
    sqlx::query("UPDATE platform.command SET would = 'refused', would_words = 'Row is full.'").execute(&c.f.pool).await.unwrap();
    let row: Uuid = sqlx::query_scalar("SELECT activity_id FROM bookings.session").fetch_one(&c.f.pool).await.unwrap();
    let other: Uuid = Uuid::now_v7();
    let mut db = c.f.pool.acquire().await.unwrap();
    let open = async |db: &mut sqlx::PgConnection, of: Uuid| harbor::connected::rehearsal::no_open(db, c.f.club, Some(&[of])).await.is_err();
    assert_eq!((open(&mut db, row).await, open(&mut db, other).await), (true, false), "another type is not in the way");
    drop(db);
    let path = format!("/v1/moves/{}/turns", c.move_id);
    let some = || Some(json!({ "what": "classes", "activities": [row] }));
    let no = c.boss.send("POST", &path, some()).await;
    assert_eq!(no.status, 409, "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("not been reviewed"), "{}", no.body);
    c.looked().await;
    let started = c.boss.send("POST", &path, some()).await;
    assert_eq!(started.status, 202, "{}", started.body);
}

/// The class is in two days. Both have a price for giving the place up now, or say nothing about it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_late_cancel_costs_is_compared_with_what_harbor_would_charge(pool: PgPool) {
    let c = club(pool).await;
    sqlx::query("UPDATE bookings.booking_rule SET cancel_minutes = 10000, late_cancel = 'fee', fee_minor = 1500").execute(&c.f.pool).await.unwrap();
    let give_up = async || {
        let booked = c.book().await;
        assert!(booked.status.is_success(), "{}", booked.body);
        let id: Uuid = sqlx::query_scalar("SELECT id FROM bookings.booking WHERE state = 'booked'").fetch_one(&c.f.pool).await.unwrap();
        let gone = c.staff.send("POST", &format!("/v1/bookings/{id}/cancel"), Some(json!({}))).await;
        assert!(gone.status.is_success(), "{}", gone.body);
    };
    give_up().await;
    c.looked().await;
    let mine = "SELECT there, there_minor, would, would_minor FROM platform.compared WHERE kind = 'cancel_booking' ORDER BY asked_at DESC LIMIT 1";
    type Row = (String, Option<i64>, String, Option<i64>);
    let row: Row = sqlx::query_as(mine).fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(row, ("free".into(), None, "fee".into(), Some(1500)), "Harbor would charge what the other system does not");

    // Its answer was lost, and a look only shows that the place was given up.
    let before = c.differ().await;
    sqlx::query("UPDATE platform.command SET made = made - 'cost' WHERE kind = 'cancel_booking'").execute(&c.f.pool).await.unwrap();
    let after = c.differ().await;
    assert_eq!((&before["cost_not_said"], &after["cost_not_said"], &after["cost_not_said_minor"]), (&json!(0), &json!(1), &json!(1500)));
    assert_eq!(after["open"], json!([]), "what nobody said is in nobody's way");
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
    program(&c.f.app).await.run(Job::Turn(started.body["id"].as_str().unwrap().parse().unwrap()), None).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM platform.command").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(state, "done", "the booking was found there first");
    let front = c.front().await;
    if front["switched_at"].is_null() {
        // Harbor would have said something else about it, and that is known only now. Then nothing has changed.
        assert_eq!(front["holding_until"], json!(null), "nobody waits any longer");
        c.looked().await;
        let again = c.press(false).await;
        program(&c.f.app).await.run(Job::Turn(again.body["id"].as_str().unwrap().parse().unwrap()), None).await.unwrap();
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
    assert!(no.body["detail"].as_str().unwrap().contains("Turn off the connected data"), "{}", no.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_log_says_who_asked_and_how_it_ended(pool: PgPool) {
    let c = club(pool).await;
    c.f.next(&[Fault::AnswerLost]).await;
    assert_eq!(c.book().await.status, 202);
    c.f.pass(6).await;
    harbor::connected::command::due(&program(&c.f.app).await).await.unwrap();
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
