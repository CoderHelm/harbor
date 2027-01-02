//! The timetable: what can never overlap, patterns, publishing, instructors, cover and rentals.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use std::slice;
use std::time::{Duration as Time, Instant};

use chrono::Datelike;
use common::{with_key, with_person};
use harbor::app::Job;
use harbor::schedule::outside::{self, Blocked, OutsideBooking, Ref};
use harbor::schedule::patterns::NewPattern;
use harbor::schedule::sessions::Make;
use harbor::schedule::{By, demo, patterns, time};
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_room_holds_one_thing_at_a_time_and_says_what_is_in_the_way(pool: PgPool) {
    let t = Town::new(pool).await;
    let first = t.add(&at(3, "18:00"), json!({ "space_id": t.room, "turnover_minutes": 15 })).await;
    let day = at(3, "18:00")[..10].to_string();
    let path = "/v1/schedule/sessions";
    let said = t.refused(path, t.session(&at(3, "18:30"), json!({ "space_id": t.room })), 409).await;
    assert_eq!(said, format!("Studio 1 is taken by Row, 18:00 to 19:00 on {day}, and is kept free for 15 minutes after."));
    // The time after it counts too, and another room does not.
    t.refused(path, t.session(&at(3, "19:00"), json!({ "space_id": t.room })), 409).await;
    t.add(&at(3, "19:15"), json!({ "space_id": t.room })).await;
    t.add(&at(3, "18:30"), json!({ "space_id": t.second_room })).await;

    let hold = |title: &str, clock: &str| json!({ "space_id": t.room, "kind": "upkeep", "title": title, "starts_local": at(3, clock), "minutes": 60 });
    t.refused("/v1/schedule/holds", hold("Floor", "17:30"), 409).await;
    let kept = t.made("/v1/schedule/holds", hold("Floor", "17:00")).await;
    let said = t.refused(path, t.session(&at(3, "16:30"), json!({ "space_id": t.room })), 409).await;
    assert!(said.starts_with("Studio 1 is taken by Floor, 17:00 to 18:00"), "{said}");
    t.made(&format!("/v1/schedule/holds/{}/remove", id(&kept)), json!({})).await;
    t.add(&at(3, "16:30"), json!({ "space_id": t.room })).await;

    // Cancelling frees the room, and moving is checked as well.
    let moved = t.change("PATCH", &format!("{path}/{}", id(&first)), &first["version"], json!({ "starts_local": at(3, "19:30") })).await;
    assert_eq!(moved.status, 409, "{}", moved.body);
    t.made(&format!("{path}/{}/cancel", id(&first)), json!({ "reason": "Flood" })).await;
    t.add(&at(3, "18:00"), json!({ "space_id": t.room })).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_instructor_is_in_one_place_across_clubs(pool: PgPool) {
    let t = Town::new(pool).await;
    let maya = json!([{ "instructor_id": t.coaches[0] }]);
    t.add(&at(3, "18:00"), json!({ "staff": maya })).await;
    let said = t.refused("/v1/schedule/sessions", t.session(&at(3, "18:30"), json!({ "staff": maya })), 409).await;
    assert!(said.starts_with("Maya is teaching Row, 18:00 to 19:00"), "{said}");
    // 16:30 in Denver is 18:30 in New York.
    let there = json!({ "club_id": t.other, "staff": maya });
    let said = t.refused("/v1/schedule/sessions", t.session(&at(3, "16:30"), there.clone()), 409).await;
    assert!(said.starts_with("Maya is teaching Row at Tidewater Harbour, 16:00 to 17:00"), "{said}");
    t.add(&at(3, "17:00"), there).await;

    let away = json!({ "first_day": today() + chrono::Duration::days(3), "last_day": today() + chrono::Duration::days(4), "reason": "Travel" });
    let path = format!("/v1/instructors/{}/away", t.coaches[0]);
    assert_eq!(t.made(&path, away).await["uncovered"], 2, "it is saved, and both classes need somebody");
    t.made(&path, json!({ "first_day": today() + chrono::Duration::days(5), "last_day": today() + chrono::Duration::days(6) })).await;
    let said = t.refused("/v1/schedule/sessions", t.session(&at(5, "10:00"), json!({ "staff": maya })), 409).await;
    assert!(said.starts_with("Maya is away"), "{said}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_itself_refuses_an_overlap(pool: PgPool) {
    let t = Town::new(pool).await;
    let a = t.add(&at(3, "18:00"), json!({ "space_id": t.room, "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    let b = t.add(&at(3, "19:00"), json!({ "space_id": t.room, "staff": [{ "instructor_id": t.coaches[1] }] })).await;
    let e = t.sql(&format!("UPDATE bookings.session SET starts_at = starts_at - interval '5 minutes' WHERE id = '{}'", id(&b))).await.unwrap_err();
    assert!(e.contains("space_in_one_use"), "{e}");
    let e = t
        .sql(&format!(
            "UPDATE bookings.session SET space_id = NULL WHERE id = '{0}'; UPDATE bookings.session_staff SET instructor_id = '{1}' WHERE session_id = '{0}';
             UPDATE bookings.session SET starts_at = starts_at - interval '5 minutes' WHERE id = '{0}'",
            id(&b),
            t.coaches[0]
        ))
        .await
        .unwrap_err();
    assert!(e.contains("instructor_in_one_place"), "{e}");
    let e = t.sql(&format!("UPDATE bookings.session SET state = 'cancelled' WHERE id = '{}'", id(&a))).await.unwrap_err();
    assert!(e.contains("check"), "{e}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_at_once_get_one_room_once(pool: PgPool) {
    let t = Town::new(pool).await;
    let body = t.session(&at(3, "18:00"), json!({ "space_id": t.room, "staff": [{ "instructor_id": t.coaches[0] }] }));
    let all = futures_util::future::join_all((0..30).map(|_| t.post("/v1/schedule/sessions", body.clone()))).await;
    let made = all.iter().filter(|r| r.status == 201).count();
    let refused = all.iter().filter(|r| r.status == 409).count();
    assert_eq!((made, refused), (1, 29));
    // Two instructors trade places in two rooms at once, over and over, without waiting for each other for ever.
    let (a, b) = (
        t.add(&at(4, "09:00"), json!({ "staff": [{ "instructor_id": t.coaches[0] }] })).await,
        t.add(&at(4, "09:00"), json!({ "staff": [{ "instructor_id": t.coaches[1] }] })).await,
    );
    for round in 0..5 {
        let give = |s: &Value, coach: usize| (format!("/v1/schedule/sessions/{}", id(s)), json!({ "staff": [{ "instructor_id": t.coaches[coach] }] }));
        let (one, two) = (t.read(&a).await, t.read(&b).await);
        let ((pa, ba), (pb, bb)) = (give(&a, (round + 1) % 2), give(&b, round % 2));
        let (ra, rb) = tokio::join!(t.change("PATCH", &pa, &one["version"], ba), t.change("PATCH", &pb, &two["version"], bb));
        for r in [ra, rb] {
            assert!(r.status == 200 || r.status == 409, "{} {}", r.status, r.body);
        }
    }
}

fn weekday(days: i64) -> i32 {
    (today() + chrono::Duration::days(days)).weekday().number_from_monday() as i32
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_pattern_keeps_its_time_through_clock_changes(pool: PgPool) {
    let t = Town::new(pool).await;
    let body = json!({ "activity_id": t.class, "club_id": t.club, "space_id": t.room, "weekdays": [weekday(1)], "at_time": "18:00", "starts_on": today(), "weeks_ahead": 52 });
    let made = t.made("/v1/schedule/patterns", body).await;
    assert_eq!(made["made"].as_array().unwrap().len(), 52);
    let clocks: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT to_char(starts_at AT TIME ZONE 'America/New_York', 'HH24:MI'), to_char(starts_at AT TIME ZONE 'UTC', 'HH24:MI') FROM bookings.session ORDER BY 2",
    )
    .fetch_all(&t.app.pool)
    .await
    .unwrap();
    // One time on the wall, two in the world: a year holds both of the clock's changes.
    assert_eq!(clocks, [("18:00".to_string(), "22:00".to_string()), ("18:00".into(), "23:00".into())]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn patterns_carry_on_after_a_stop_and_never_make_a_session_twice(pool: PgPool) {
    let t = Town::new(pool).await;
    let pattern = |clock: &str| json!({ "activity_id": t.class, "club_id": t.club, "weekdays": [1, 2, 3, 4, 5, 6, 7], "at_time": clock, "starts_on": today() + chrono::Duration::days(1), "weeks_ahead": 2 });
    for clock in ["08:00", "10:00", "12:00"] {
        t.made("/v1/schedule/patterns", pattern(clock)).await;
    }
    assert_eq!(t.number("SELECT count(*) FROM bookings.session").await, 42);
    // A week goes by: the last seven days were never made.
    t.sql("DELETE FROM bookings.session WHERE pattern_date > current_date + 7; UPDATE bookings.pattern SET made_through = current_date + 7").await.unwrap();
    let left = t.number("SELECT count(*) FROM bookings.session").await;
    assert!(
        !patterns::extend_all(&crate::common::program(&t.app).await, Some(Instant::now() - Time::from_secs(1))).await.unwrap(),
        "no time left, so it says it is not done"
    );
    assert_eq!(t.number("SELECT count(*) FROM bookings.session").await, left);
    let runs = (0..4).map(|_| async { crate::common::program(&t.app).await.run(Job::Schedule, None).await });
    for run in futures_util::future::join_all(runs).await {
        run.unwrap();
    }
    assert_eq!(t.number("SELECT count(*) FROM bookings.session").await, 42);
    assert_eq!(t.number("SELECT count(*) FROM (SELECT DISTINCT pattern_id, pattern_date FROM bookings.session) x").await, 42);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_date_a_pattern_cannot_fill_is_told_and_filled_when_it_can_be(pool: PgPool) {
    let t = Town::new(pool).await;
    let day = weekday(2);
    let other = t.add(&at(9, "18:30"), json!({ "space_id": t.room })).await;
    let busy = t.add(&at(16, "18:00"), json!({ "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    let body = |dry: bool| {
        json!({ "activity_id": t.class, "club_id": t.club, "space_id": t.room, "weekdays": [day], "at_time": "18:00", "starts_on": today() + chrono::Duration::days(1),
        "weeks_ahead": 3, "staff": [{ "instructor_id": t.coaches[0] }], "dry_run": dry })
    };
    let look = t.made("/v1/schedule/patterns", body(true)).await;
    assert_eq!((look["pattern"].clone(), look["made"].as_array().unwrap().len()), (Value::Null, 2));
    assert_eq!(t.number("SELECT count(*) FROM bookings.session").await, 2, "a look changes nothing");

    let made = t.made("/v1/schedule/patterns", body(false)).await;
    let gaps = made["gaps"].as_array().unwrap();
    assert!(gaps[0]["why"].as_str().unwrap().starts_with("Studio 1 is taken by Row"), "{gaps:?}");
    // The class still takes place without its instructor, and waits for one.
    assert!(gaps[1]["why"].as_str().unwrap().starts_with("Maya is teaching"), "{gaps:?}");
    let listed = t.get(&format!("/v1/schedule/patterns?club_id={}", t.club)).await;
    assert_eq!(listed[0]["gaps"].as_array().unwrap().len(), 2);

    for s in [&other, &busy] {
        t.made(&format!("/v1/schedule/sessions/{}/cancel", id(s)), json!({ "reason": "Not needed" })).await;
    }
    crate::common::program(&t.app).await.run(Job::Schedule, None).await.unwrap();
    let listed = t.get(&format!("/v1/schedule/patterns?club_id={}", t.club)).await;
    assert_eq!(listed[0]["gaps"].as_array().unwrap().len(), 1, "the room is free now, and only the instructor is missing");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_look_at_a_pattern_writes_nothing_and_needs_no_line(pool: PgPool) {
    let t = Town::new(pool).await;
    let kept = async || {
        t.number("SELECT (SELECT count(*) FROM platform.audit_log) + (SELECT count(*) FROM platform.outbox_event) + (SELECT count(*) FROM bookings.pattern) + (SELECT count(*) FROM bookings.session)").await
    };
    let new = |dry: bool| json!({ "activity_id": t.class, "club_id": t.club, "weekdays": [weekday(1)], "at_time": "18:00", "starts_on": today() + chrono::Duration::days(1), "weeks_ahead": 2, "dry_run": dry });
    let before = kept().await;
    let look = t.post("/v1/schedule/patterns", new(true)).await;
    assert_eq!((look.status.as_u16(), look.body["made"].as_array().map(Vec::len)), (200, Some(2)), "{}", look.body);
    assert_eq!(kept().await, before);

    // Saved for real it has its line.
    let pattern = t.made("/v1/schedule/patterns", new(false)).await["pattern"].clone();
    assert_eq!(t.number("SELECT count(*) FROM platform.audit_log WHERE action = 'pattern.added'").await, 1);
    let before = kept().await;
    let path = format!("/v1/schedule/patterns/{}", id(&pattern));
    let look = t.change("PATCH", &path, &pattern["version"], json!({ "from": today(), "at_time": "19:00", "dry_run": true })).await;
    assert_eq!((look.status.as_u16(), &look.body["changed"]), (200, &json!(2)), "{}", look.body);
    assert_eq!(kept().await, before);
    assert_eq!(t.number("SELECT count(*) FROM platform.audit_log WHERE action = 'change.unrecorded'").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_to_a_pattern_leaves_alone_what_was_changed_by_hand(pool: PgPool) {
    let t = Town::new(pool).await;
    let body = json!({ "activity_id": t.class, "club_id": t.club, "weekdays": [weekday(1), weekday(2)], "at_time": "18:00", "starts_on": today() + chrono::Duration::days(1), "weeks_ahead": 2, "publishes": true });
    let pattern = t.made("/v1/schedule/patterns", body).await["pattern"].clone();
    let span = format!("/v1/schedule?club_id={}&from={}&to={}", t.club, today(), today() + chrono::Duration::days(20));
    let sessions = t.get(&span).await["sessions"].clone();
    assert_eq!(sessions.as_array().unwrap().len(), 4);
    let own = &sessions[0];
    let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(own)), &own["version"], json!({ "minutes": 90 })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let person = t.members(1).await[0];
    t.made("/v1/bookings", json!({ "session_id": sessions[1]["id"], "person_id": person })).await;

    let path = format!("/v1/schedule/patterns/{}", id(&pattern));
    let edit = |dry: bool| json!({ "from": today(), "at_time": "19:00", "dry_run": dry });
    let look = t.change("PATCH", &path, &pattern["version"], edit(true)).await;
    assert_eq!((look.body["changed"].clone(), look.body["booked"].clone()), (json!(3), json!(1)), "{}", look.body);
    let done = t.change("PATCH", &path, &pattern["version"], edit(false)).await;
    assert_eq!(done.status, 200, "{}", done.body);
    let after = t.get(&span).await["sessions"].clone();
    let clocks: Vec<&str> = after.as_array().unwrap().iter().map(|s| &s["starts_local"].as_str().unwrap()[11..]).collect();
    assert_eq!(clocks, ["18:00", "19:00", "19:00", "19:00"]);
    assert_eq!(t.events("booking.session_changed").await.len(), 1);
    assert_eq!(changes(&t, person).await, [(Some("18:00".into()), false)]);
    assert_eq!(t.change("PATCH", &path, &pattern["version"], edit(false)).await.status, 412);

    let ended = t.made(&format!("{path}/end"), json!({ "last_day": today() + chrono::Duration::days(3), "reason": "Low season" })).await;
    assert_eq!(ended["cancelled"], 2);
    crate::common::program(&t.app).await.run(Job::Schedule, None).await.unwrap();
    assert_eq!(t.number("SELECT count(*) FROM bookings.session WHERE state <> 'cancelled'").await, 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn publishing_shows_first_and_then_does_exactly_that(pool: PgPool) {
    let t = Town::new(pool).await;
    let planned = json!({ "publish": false });
    let a = t.add(&at(3, "18:00"), planned.clone()).await;
    t.add(&at(3, "20:00"), json!({ "publish": false, "space_id": t.room, "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    t.add(&at(12, "18:00"), planned.clone()).await;
    let person = t.members(1).await[0];
    let booking = json!({ "session_id": a["id"], "person_id": person });
    assert!(t.refused("/v1/bookings", booking.clone(), 422).await.contains("still planned"));

    let ask = |dry: bool, seen: Value| json!({ "club_id": t.club, "from": today(), "to": today() + chrono::Duration::days(7), "dry_run": dry, "seen": seen });
    let look = t.made("/v1/schedule/publish", ask(true, Value::Null)).await;
    assert_eq!(look["published"], false);
    assert_eq!(look["items"][0]["concerns"], json!(["Nobody teaches it yet", "It has no room"]));
    assert_eq!(look["items"][1]["concerns"], json!([]));
    // Somebody adds one more in between, so the review is out of date.
    t.add(&at(4, "18:00"), planned).await;
    assert_eq!(t.post("/v1/schedule/publish", ask(false, look["seen"].clone())).await.status, 412);
    assert_eq!(t.number("SELECT count(*) FROM bookings.session WHERE state = 'published'").await, 0);
    let look = t.made("/v1/schedule/publish", ask(true, Value::Null)).await;
    let done = t.made("/v1/schedule/publish", ask(false, look["seen"].clone())).await;
    assert_eq!((done["published"].clone(), done["items"].as_array().unwrap().len()), (json!(true), 3));
    assert_eq!(t.events("session.published").await.len(), 3);
    t.made("/v1/bookings", booking).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn open_time_needs_no_coach_unless_it_asks_for_one(pool: PgPool) {
    let t = Town::new(pool).await;
    let kind = t.made("/v1/qualifications", json!({ "name": "Lifeguard" })).await["id"].clone();
    let court = t.activity(json!({ "kind": "open_time", "name": "Open Court" })).await;
    let swim = t.activity(json!({ "kind": "open_time", "name": "Open Swim", "qualification_id": kind })).await;
    let alone = |activity: &str| json!({ "activity_id": activity, "publish": false });
    t.add(&at(3, "08:00"), alone(&court)).await;
    t.add(&at(3, "10:00"), alone(&swim)).await;
    t.add(&at(3, "12:00"), alone(&t.class)).await;
    let look = t.made("/v1/schedule/publish", json!({ "club_id": t.club, "from": today(), "to": today() + chrono::Duration::days(7), "dry_run": true })).await;
    let said: Vec<&Value> = look["items"].as_array().unwrap().iter().map(|i| &i["concerns"]).collect();
    assert_eq!(said, [&json!(["It has no room"]), &json!(["Nobody teaches it yet", "It has no room"]), &json!(["Nobody teaches it yet", "It has no room"])]);

    let every_week = json!({ "activity_id": court, "club_id": t.club, "weekdays": [weekday(2)], "at_time": "15:00", "starts_on": today() });
    t.made("/v1/schedule/patterns", every_week).await;
    assert_eq!(t.get(&format!("/v1/schedule/patterns?club_id={}", t.club)).await[0]["needs_coach"], false);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn everyone_booked_is_told_of_a_change_and_of_a_cancellation(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(5, "18:00"), json!({ "space_id": t.room, "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    let people = t.members(3).await;
    for p in &people {
        t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": p, "or_wait": true })).await;
    }
    let path = format!("/v1/schedule/sessions/{}", id(&s));
    let v = t.read(&s).await["version"].clone();
    // A note tells nobody. A room and an instructor do.
    let r = t.change("PATCH", &path, &v, json!({ "note": "Bring a towel" })).await;
    assert_eq!((r.status.as_u16(), t.events("booking.session_changed").await.len()), (200, 0));
    let r = t.change("PATCH", &path, &r.body["version"], json!({ "space_id": t.second_room, "staff": [{ "instructor_id": t.coaches[1] }] })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let told = t.events("booking.session_changed").await;
    assert_eq!((told.len(), told[0]["changed"].clone()), (3, json!(["room", "instructor"])));
    assert!(!told.iter().any(|e| e.to_string().contains("Moss")), "ids only, never names");
    assert_eq!(t.change("PATCH", &path, &v, json!({ "note": "Old" })).await.status, 412);

    assert_eq!(t.refused(&format!("{path}/cancel"), json!({ "reason": "  " }), 422).await, "This is needed.");
    t.made(&format!("{path}/cancel"), json!({ "reason": "Storm" })).await;
    let after = t.read(&s).await;
    assert_eq!((after["taken"].clone(), after["waiting"].clone(), after["cancel_reason"].clone()), (json!(0), json!(0), json!("Storm")));
    assert_eq!(t.events("booking.cancelled").await.len(), 3);
    assert_eq!(t.events("booking.promoted").await.len(), 0);
}

/// What somebody's bookings keep of a change by the club, in the order they were made: the start they booked, by the club's
/// clock, and whether the club cancelled it.
async fn changes(t: &Town, person: Uuid) -> Vec<(Option<String>, bool)> {
    sqlx::query_as(
        "SELECT to_char(moved_from AT TIME ZONE 'America/New_York', 'HH24:MI'), called_off FROM bookings.booking WHERE person_id = $1 ORDER BY created_at, id",
    )
    .bind(person)
    .fetch_all(&t.app.pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_booking_keeps_the_start_it_was_made_for_and_who_gave_it_up(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(5, "17:00"), json!({ "space_id": t.room, "capacity": 2, "waitlist_size": 3 })).await;
    let p = t.members(4).await;
    let book = async |who: Uuid| t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": who, "or_wait": true })).await;
    let moves = async |to: String| {
        let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&s)), &t.read(&s).await["version"], json!({ "starts_local": to })).await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    let (none, five) = ((None, false), (Some("17:00".to_string()), false));
    let first = book(p[0]).await;
    book(p[1]).await;
    assert_eq!(book(p[2]).await["state"], "waiting");
    assert_eq!(changes(&t, p[0]).await, slice::from_ref(&none));

    // However often it moves, the start they booked stays, also for whoever waits. Back at that start, nothing is left.
    moves(at(5, "18:00")).await;
    moves(at(6, "19:00")).await;
    for who in &p[..3] {
        assert_eq!(changes(&t, *who).await, slice::from_ref(&five));
    }
    moves(at(5, "17:00")).await;
    assert_eq!(changes(&t, p[2]).await, slice::from_ref(&none));

    // Given up and booked again after a move, the new time is the one they booked.
    moves(at(5, "18:00")).await;
    t.made(&format!("/v1/bookings/{}/cancel", id(&first)), json!({})).await;
    book(p[0]).await;
    assert_eq!(changes(&t, p[0]).await, [five.clone(), none.clone()]);

    // The club cancels it for those who are still in it or wait, and not for whoever left before.
    book(p[3]).await;
    let left = t.get(&format!("/v1/schedule/sessions/{}", id(&s))).await;
    let of = left["waitlist"].as_array().unwrap().iter().find(|w| w["person_id"] == json!(p[3])).unwrap().clone();
    t.made(&format!("/v1/bookings/{}/cancel", id(&of)), json!({})).await;
    t.made(&format!("/v1/schedule/sessions/{}/cancel", id(&s)), json!({ "reason": "Storm" })).await;
    assert_eq!(changes(&t, p[0]).await, [five.clone(), (None, true)]);
    assert_eq!(changes(&t, p[1]).await, [(five.0, true)]);
    assert_eq!(changes(&t, p[3]).await, [none]);
    assert_eq!(t.number("SELECT count(*) FROM bookings.booking WHERE state <> 'cancelled'").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_that_moves_again_is_told_with_the_start_each_has_booked(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(5, "17:00"), json!({ "space_id": t.room, "capacity": 2, "waitlist_size": 3 })).await;
    let p = t.members(4).await;
    let book = async |who: Uuid| t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": who, "or_wait": true })).await;
    let change = async |to: Value| {
        let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&s)), &t.read(&s).await["version"], to).await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    // The start each of them read last as the one before, by the clock of the club.
    let told = async |who: Uuid| -> Option<String> {
        sqlx::query_scalar(
            "SELECT to_char((data -> 'was' ->> 'starts_at')::timestamptz AT TIME ZONE 'America/New_York', 'HH24:MI') FROM platform.outbox_event
             WHERE type = 'booking.session_changed' AND data ->> 'person_id' = $1 ORDER BY id DESC LIMIT 1",
        )
        .bind(who.to_string())
        .fetch_one(&t.app.pool)
        .await
        .unwrap()
    };
    book(p[0]).await;
    book(p[1]).await;
    assert_eq!(book(p[2]).await["state"], "waiting");
    let five = Some("17:00".to_string());

    change(json!({ "starts_local": at(5, "18:00") })).await;
    assert_eq!((told(p[0]).await, told(p[2]).await), (five.clone(), five.clone()));
    // Whoever books now knows only of six.
    book(p[3]).await;
    change(json!({ "starts_local": at(5, "19:00") })).await;
    assert_eq!((told(p[0]).await, told(p[2]).await, told(p[3]).await), (five.clone(), five, Some("18:00".into())));
    // Another room says nothing of the time, however often it moved.
    change(json!({ "space_id": t.second_room })).await;
    assert_eq!((told(p[0]).await, told(p[3]).await), (None, None));
    // Back at the start they booked, they read from where it came.
    change(json!({ "starts_local": at(5, "17:00") })).await;
    assert_eq!((told(p[0]).await, told(p[2]).await, told(p[3]).await), (Some("19:00".into()), Some("19:00".into()), Some("18:00".into())));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_start_and_a_room_that_never_went_together_are_not_told_as_one(pool: PgPool) {
    let t = Town::new(pool).await;
    let third = t.space("Studio 3").await;
    let s = t.add(&at(5, "18:00"), json!({ "space_id": t.room, "capacity": 2, "waitlist_size": 3 })).await;
    let p = t.members(2).await;
    let book = async |who: Uuid| t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": who })).await;
    let change = async |to: &str, room: &str| {
        let to = json!({ "starts_local": at(5, to), "space_id": room });
        let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&s)), &t.read(&s).await["version"], to).await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    // The start and the room each of them was told as the ones before, and whether the room is among what changed.
    let told = async |who: Uuid| -> (Option<String>, Option<String>, bool) {
        sqlx::query_as(
            "SELECT to_char((data -> 'was' ->> 'starts_at')::timestamptz AT TIME ZONE 'America/New_York', 'HH24:MI'), data -> 'was' ->> 'space_id', data -> 'changed' ? 'room'
             FROM platform.outbox_event WHERE type = 'booking.session_changed' AND data ->> 'person_id' = $1 ORDER BY id DESC LIMIT 1",
        )
        .bind(who.to_string())
        .fetch_one(&t.app.pool)
        .await
        .unwrap()
    };
    let was = |at: &str, room: Option<&String>| (Some(at.to_string()), room.cloned(), true);
    book(p[0]).await;
    change("19:00", &t.second_room).await;
    assert_eq!(told(p[0]).await, was("18:00", Some(&t.room)));
    book(p[1]).await;
    // At six it was never in the second room. Whoever booked at seven knows it there.
    change("20:00", &third).await;
    assert_eq!((told(p[0]).await, told(p[1]).await), (was("18:00", None), was("19:00", Some(&t.second_room))));
    // Back at six, the first is told where it was last.
    change("18:00", &t.room).await;
    assert_eq!((told(p[0]).await, told(p[1]).await), (was("20:00", Some(&third)), was("19:00", None)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_qualification_is_warned_of_before_and_needs_a_reason_after(pool: PgPool) {
    let t = Town::new(pool).await;
    let kind = id(&t.made("/v1/qualifications", json!({ "name": "Lifeguard" })).await);
    let swim = t.activity(json!({ "name": "Swim", "qualification_id": kind, "qualification_level": 2 })).await;
    let on = |days: i64, reason: Value| {
        t.session(&at(days, "10:00"), json!({ "activity_id": swim, "staff": [{ "instructor_id": t.coaches[0], "reason": reason }] }))
    };
    let path = "/v1/schedule/sessions";
    assert!(t.refused(path, on(3, Value::Null), 422).await.starts_with("Maya does not hold Lifeguard at level 2."));
    let holds = format!("/v1/instructors/{}/qualifications", t.coaches[0]);
    t.made(&holds, json!({ "qualification_id": kind, "level": 1 })).await;
    t.refused(path, on(3, Value::Null), 422).await;
    // One that counts only at the other club does not count here.
    t.made(&holds, json!({ "qualification_id": kind, "level": 2, "club_id": t.other })).await;
    t.refused(path, on(3, Value::Null), 422).await;
    t.made(&holds, json!({ "qualification_id": kind, "level": 2, "expires_on": today() + chrono::Duration::days(10) })).await;
    t.made(path, on(3, Value::Null)).await;
    assert!(t.refused(path, on(11, Value::Null), 422).await.contains("runs out on"));

    for _ in 0..2 {
        crate::common::program(&t.app).await.run(Job::Schedule, None).await.unwrap();
    }
    assert_eq!(t.events("instructor.qualification_expiring").await.len(), 1, "warned once");
    assert_eq!(t.get("/v1/instructors/exceptions").await, json!([]));
    t.made(path, on(11, json!("New card is on its way"))).await;
    let listed = t.get("/v1/instructors/exceptions").await;
    assert_eq!((listed[0]["instructor"].clone(), listed[0]["reason"].clone()), (json!("Maya"), json!("New card is on its way")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_to_accept_cover_has_it(pool: PgPool) {
    let t = Town::new(pool).await;
    let kind = id(&t.made("/v1/qualifications", json!({ "name": "Rowing" })).await);
    let row = t.activity(json!({ "name": "Row Hard", "qualification_id": kind })).await;
    for c in &t.coaches {
        t.made(&format!("/v1/instructors/{c}/qualifications"), json!({ "qualification_id": kind })).await;
    }
    let extra = id(&t.made("/v1/instructors", json!({ "name": "Unfit", "club_ids": [t.club] })).await);
    let s = t.add(&at(3, "18:00"), json!({ "activity_id": row, "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    let ask = format!("/v1/schedule/sessions/{}/cover", id(&s));
    let c = t.made(&ask, json!({ "instructor_id": t.coaches[0], "note": "Dentist" })).await;
    let names: Vec<&str> = c["candidates"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Ines", "Omar"], "qualified and free, and never the one asking");
    assert_eq!(t.events("cover.asked").await[0]["offered_to"].as_array().unwrap().len(), 2);
    t.refused(&ask, json!({ "instructor_id": t.coaches[0] }), 409).await;

    let take = format!("/v1/cover/{}/take", id(&c));
    t.refused(&take, json!({ "instructor_id": extra }), 409).await;
    let all = futures_util::future::join_all((0..10).map(|n| t.post(&take, json!({ "instructor_id": t.coaches[1 + n % 2] })))).await;
    assert_eq!(all.iter().filter(|r| r.status == 200).count(), 1);
    let late = all.iter().find(|r| r.status == 409).unwrap();
    assert!(late.body["detail"].as_str().unwrap().ends_with("has already taken it."), "{}", late.body);
    let staff = t.read(&s).await["staff"].clone();
    assert_eq!((staff.as_array().unwrap().len(), staff[0]["role"].clone()), (1, json!("cover")));
    // Maya is free again at that time.
    t.add(&at(3, "18:00"), json!({ "staff": [{ "instructor_id": t.coaches[0] }] })).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn pay_stays_as_it_was_on_the_day(pool: PgPool) {
    let t = Town::new(pool).await;
    let maya = &t.coaches[0];
    let rate = |minor: i64, from: i64, basis: &str| json!({ "basis": basis, "amount_minor": minor, "currency": "USD", "starts_on": today() + chrono::Duration::days(from) });
    t.made(&format!("/v1/instructors/{maya}/rates"), rate(3_000, -30, "hour")).await;
    let taught = t.add(&at(1, "18:00"), json!({ "minutes": 90, "staff": [{ "instructor_id": maya }] })).await;
    let ahead = t.add(&at(5, "18:00"), json!({ "staff": [{ "instructor_id": maya }] })).await;
    t.went_by(&taught).await;
    t.sql(&format!("UPDATE bookings.session SET starts_at = ends_at - interval '90 minutes' WHERE id = '{}'", id(&taught))).await.unwrap();
    t.made(&format!("/v1/instructors/{maya}/rates"), rate(9_900, -1, "session")).await;
    let ahead_rate: i64 = sqlx::query_scalar("SELECT pay_minor FROM bookings.session_staff WHERE session_id = $1::text::uuid")
        .bind(id(&ahead))
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
    assert_eq!(ahead_rate, 9_900, "what is still to come takes the new rate");

    let span = format!("club_id={}&from={}&to={}", t.club, today() - chrono::Duration::days(3), today() + chrono::Duration::days(10));
    let rows = t.get(&format!("/v1/payroll?{span}")).await;
    assert_eq!(rows.as_array().unwrap().len(), 1, "only what was taught");
    assert_eq!((rows[0]["minutes"].clone(), rows[0]["amount_minor"].clone()), (json!(90), json!(4_500)));
    // The same numbers are open to the program that pays the coaches, and the file only to a person who just signed in.
    let path = format!("/v1/payroll.csv?{span}");
    assert_eq!(t.staff.get(&path).await.status, 403);
    let person = with_person(&t.app, &["schedule.write"]).await;
    t.sql("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await.unwrap();
    let old = person.get(&path).await;
    assert_eq!((old.status.as_u16(), &old.body["type"]), (403, &json!("prove_again")));
    let kept = "SELECT actor ->> 'kind', after FROM platform.audit_log WHERE action = 'payroll.fetched' AND subject_id = $1";
    let downloads = async || sqlx::query_as::<_, (String, Value)>(kept).bind(t.club).fetch_all(&t.app.pool).await.unwrap();
    assert!(downloads().await.is_empty());
    t.sql("UPDATE platform.staff_session SET proved_at = now()").await.unwrap();
    // A name that a spreadsheet would run is written as text.
    t.sql(&format!("UPDATE bookings.instructor SET name = '=cmd()' WHERE id = '{maya}'")).await.unwrap();
    let file = person.get(&path).await;
    let text = String::from_utf8(file.bytes).unwrap();
    assert!(text.starts_with("instructor_id,instructor,date"), "{text}");
    assert!(text.contains(",'=cmd(),") && text.contains(",90,1.50,0,hour,30.00,45.00,USD"), "{text}");
    let (from, to) = (today() - chrono::Duration::days(3), today() + chrono::Duration::days(10));
    assert_eq!(downloads().await, [("staff".to_string(), json!({ "name": "Tidewater Harbour", "from": from, "to": to, "count": 1 }))]);
    // Pay is not for everyone who can see the schedule.
    let reader = with_key(&t.app, &["schedule.read"]).await;
    assert_eq!(reader.get(&format!("/v1/instructors/{maya}")).await.body["rates"], Value::Null);
    assert_eq!(reader.get(&format!("/v1/payroll?{span}")).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_rental_keeps_the_room_only_once_it_is_approved(pool: PgPool) {
    let t = Town::new(pool).await;
    let person = t.people(1, "1980-01-01", false).await[0];
    let ask = json!({ "space_id": t.room, "person_id": person, "purpose": "Birthday", "people": 20, "starts_local": at(6, "14:00"), "minutes": 120 });
    let a = t.made("/v1/rentals", ask.clone()).await;
    let b = t.made("/v1/rentals", ask).await;
    t.add(&at(6, "17:00"), json!({ "space_id": t.room })).await;
    t.refused(&format!("/v1/rentals/{}/answer", id(&a)), json!({ "state": "declined" }), 422).await;
    t.made(&format!("/v1/rentals/{}/answer", id(&a)), json!({ "state": "approved" })).await;
    let said = t.refused("/v1/schedule/sessions", t.session(&at(6, "15:00"), json!({ "space_id": t.room })), 409).await;
    assert!(said.contains("Birthday"), "{said}");
    t.refused(&format!("/v1/rentals/{}/answer", id(&b)), json!({ "state": "approved" }), 409).await;
    let listed = t.get("/v1/rentals").await;
    assert_eq!((listed[0]["state"].clone(), listed[0]["taken"].clone()), (json!("asked"), json!(true)));
    t.made(&format!("/v1/rentals/{}/answer", id(&b)), json!({ "state": "declined", "answer": "The room is taken" })).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_can_differ_and_everything_else_stays_shared(pool: PgPool) {
    let t = Town::new(pool).await;
    let r = t.staff.send("PUT", &format!("/v1/activities/{}/club", t.class), Some(json!({ "club_id": t.other, "offered": true, "capacity": 7 }))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let here = t.add(&at(3, "10:00"), json!({})).await;
    let there = t.add(&at(3, "10:00"), json!({ "club_id": t.other })).await;
    assert_eq!((here["capacity"].clone(), there["capacity"].clone(), there["minutes"].clone()), (json!(2), json!(7), json!(60)));
    t.staff.send("PUT", &format!("/v1/activities/{}/club", t.class), Some(json!({ "club_id": t.other, "offered": false }))).await;
    let said = t.refused("/v1/schedule/sessions", t.session(&at(4, "10:00"), json!({ "club_id": t.other })), 422).await;
    assert_eq!(said, "Row is not offered at Tidewater Foundry.");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn each_key_does_only_what_it_may_and_a_repeat_does_nothing(pool: PgPool) {
    let t = Town::new(pool).await;
    let reader = with_key(&t.app, &["schedule.read"]).await;
    let body = t.session(&at(3, "18:00"), json!({}));
    for path in ["/v1/schedule/sessions", "/v1/bookings", "/v1/activity-groups"] {
        let b = match path {
            "/v1/bookings" => json!({ "session_id": t.club, "person_id": t.club }),
            "/v1/activity-groups" => json!({ "name": "X" }),
            _ => body.clone(),
        };
        assert_eq!(reader.send("POST", path, Some(b)).await.status, 403, "{path}");
    }
    let staff = with_key(&t.app, &["schedule.read", "schedule.write"]).await.with("idempotency-key", "once");
    let first = staff.send("POST", "/v1/schedule/sessions", Some(body.clone())).await;
    let again = staff.send("POST", "/v1/schedule/sessions", Some(body)).await;
    assert_eq!((first.status.as_u16(), first.body.clone()), (201, again.body));
    assert_eq!(t.number("SELECT count(*) FROM bookings.session").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_demo_schedule_is_whole_and_made_once(pool: PgPool) {
    let app = common::app(pool);
    let done = harbor::imports::run_folder(&app, &harbor::demo::tidewater(500, false, common::day()), "demo", false, &common::actor()).await.unwrap();
    assert_eq!(done.state, "done");
    demo::seed(&app).await.unwrap();
    let count = async |sql: &'static str| sqlx::query_scalar::<_, i64>(sql).fetch_one(&app.pool).await.unwrap();
    let sessions = count("SELECT count(*) FROM bookings.session").await;
    assert!(sessions > 400, "{sessions}");
    demo::seed(&app).await.unwrap();
    assert_eq!(count("SELECT count(*) FROM bookings.session").await, sessions);
    // What the database counted is what is there.
    assert_eq!(
        count("SELECT count(*) FROM bookings.session s WHERE taken <> (SELECT count(*) FROM bookings.booking WHERE session_id = s.id AND state IN ('booked', 'attended', 'no_show')) OR waiting <> (SELECT count(*) FROM bookings.booking WHERE session_id = s.id AND state = 'waiting')").await,
        0
    );
    assert!(count("SELECT count(*) FROM bookings.session WHERE state = 'planned'").await > 20);
    assert!(count("SELECT count(*) FROM bookings.session WHERE waiting > 0").await > 5);
    let missing = count("SELECT count(*) FROM bookings.pattern p WHERE NOT EXISTS (SELECT 1 FROM bookings.session WHERE pattern_id = p.id)").await;
    assert!(missing <= 5, "only the next term's lessons are too far off to be made yet: {missing}");
    let empty: Vec<(String, chrono::NaiveDate)> = sqlx::query_as(
        "SELECT c.name, d.day FROM platform.club c CROSS JOIN LATERAL (SELECT (now() AT TIME ZONE c.time_zone)::date + n AS day FROM generate_series(0, 6) n) d
         WHERE (SELECT count(*) FROM bookings.session s WHERE s.club_id = c.id AND s.on_date = d.day AND s.state = 'published') < 4",
    )
    .fetch_all(&app.pool)
    .await
    .unwrap();
    assert_eq!(empty, [], "every club has classes on every day");
    // Each club has a class that needs a coach and one that people wait for.
    for wanted in ["NOT EXISTS (SELECT 1 FROM bookings.session_staff WHERE session_id = s.id AND removed_at IS NULL)", "s.waiting > 0"] {
        let sql = format!(
            "SELECT count(DISTINCT s.club_id) FROM bookings.session s WHERE s.starts_at > now() AND s.offering_id IS NULL AND s.state = 'published' AND {wanted}"
        );
        assert_eq!(sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql)).fetch_one(&app.pool).await.unwrap(), 4, "{wanted}");
    }
    let ny = time::zone("America/New_York").unwrap();
    assert_eq!(time::today(ny), today());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_schedule_kept_elsewhere_is_copied_quietly_and_then_carried_on_here(pool: PgPool) {
    let t = Town::new(pool).await;
    let people = t.members(4).await;
    let by = By::quietly(json!({ "kind": "import", "name": "Copy" }));
    let r = |value: &'static str| Ref { system: "old", value };
    let mut tx = t.app.pool.begin().await.unwrap();
    let site = harbor::schedule::site(&mut tx, t.club).await.unwrap();
    let day = |n: i64| today() + chrono::Duration::days(n);
    let weekly: NewPattern = serde_json::from_value(json!({
        "activity_id": t.class, "club_id": t.club, "space_id": t.room, "weekdays": [weekday(1)], "at_time": "18:00", "capacity": 2, "starts_on": day(1), "weeks_ahead": 3,
    }))
    .unwrap();
    let pattern = outside::put_pattern(&mut tx, &site, r("S1"), &weekly).await.unwrap();
    assert_eq!(outside::put_pattern(&mut tx, &site, r("S1"), &weekly).await.unwrap(), pattern);
    let starts = |clock: &str| time::moment(site.zone, format!("{}T{clock}:00", day(1)).parse().unwrap());
    let class = Make {
        space_id: Some(t.room.parse().unwrap()),
        minutes: Some(60),
        capacity: Some(2),
        waitlist_size: Some(0),
        pattern: Some((pattern, day(1))),
        publish: true,
        ..Make::new(t.class.parse().unwrap(), starts("18:00"))
    };
    let session = outside::put_session(&mut tx, &by, &site, r("C1"), &class, None).await.unwrap();
    // One more is booked there than there are places, and one waits.
    let mut copies = Vec::new();
    for (value, person, state) in [("B1", people[0], "booked"), ("B2", people[1], "booked"), ("B3", people[2], "booked"), ("B4", people[3], "waiting")] {
        let b = OutsideBooking { session_id: session, person_id: person, booked_by_id: None, state: state.into(), late: false, made_at: chrono::Utc::now() };
        outside::put_booking(&mut tx, &by, r(value), &b).await.unwrap();
        copies.push(b);
    }
    // The next copy: it starts later, one booking is gone, and everything else is sent again.
    let later = Make { starts_at: starts("18:30"), ..class.clone() };
    assert_eq!(outside::put_session(&mut tx, &by, &site, r("C1"), &later, None).await.unwrap(), session);
    copies[0].state = "cancelled".into();
    for (value, b) in ["B1", "B2", "B3", "B4"].into_iter().zip(&copies) {
        outside::put_booking(&mut tx, &by, r(value), b).await.unwrap();
    }
    let blocked = Blocked { from: starts("06:00"), to: starts("08:00"), title: "Cleaning", removed: false };
    outside::put_hold(&mut tx, r("H1"), t.room.parse().unwrap(), "upkeep", &blocked).await.unwrap();
    outside::put_hold(&mut tx, r("H1"), t.room.parse().unwrap(), "upkeep", &blocked).await.unwrap();
    outside::put_away(&mut tx, r("A1"), t.coaches[0].parse().unwrap(), &blocked).await.unwrap();
    tx.commit().await.unwrap();

    let path = format!("/v1/schedule/sessions/{session}");
    let copy = t.get(&path).await;
    assert_eq!((copy["taken"].clone(), copy["waiting"].clone(), copy["capacity"].clone()), (json!(2), json!(1), json!(3)));
    assert_eq!(&copy["starts_local"].as_str().unwrap()[11..], "18:30");
    let shown = t.get(&format!("/v1/schedule?club_id={}&from={}&to={}", t.club, today(), day(2))).await;
    assert_eq!((shown["sessions"].as_array().unwrap().len(), shown["holds"].as_array().unwrap().len(), shown["busy"].as_array().unwrap().len()), (1, 1, 1));
    assert_eq!(t.number("SELECT count(*) FROM platform.outbox_event WHERE type ~ '^(booking|session|pattern)'").await, 0, "nobody is told of a copy");

    // It is changed where it is kept, and Harbor makes nothing of its own.
    crate::common::program(&t.app).await.run(Job::Schedule, None).await.unwrap();
    assert_eq!(t.number("SELECT count(*) FROM bookings.session").await, 1);
    let r1 = t.change("PATCH", &path, &copy["version"], json!({ "minutes": 45 })).await;
    assert_eq!((r1.status.as_u16(), r1.body["detail"].clone()), (409, json!("This class is still kept in old. Change it there.")));
    let booking = copy["roster"][0]["id"].as_str().unwrap();
    t.refused(&format!("/v1/bookings/{booking}/cancel"), json!({}), 409).await;

    // It is gone there, and publishing here does not bring it back.
    let mut tx = t.app.pool.begin().await.unwrap();
    outside::gone(&mut tx, &by, "session", session).await.unwrap();
    tx.commit().await.unwrap();
    let mine = t.add(&at(1, "20:00"), json!({ "publish": false })).await;
    let done = t.made("/v1/schedule/publish", json!({ "club_id": t.club, "from": today(), "to": day(2) })).await;
    let public: Vec<_> = done["items"].as_array().unwrap().iter().map(|i| i["session"]["id"].clone()).collect();
    assert_eq!(public, [mine["id"].clone()]);
    assert_eq!(t.get(&path).await["state"], "planned");
    let mut tx = t.app.pool.begin().await.unwrap();
    outside::put_session(&mut tx, &by, &site, r("C1"), &later, None).await.unwrap();
    tx.commit().await.unwrap();
    let copy = t.get(&path).await;
    assert_eq!(copy["state"], "published");

    let mut tx = t.app.pool.begin().await.unwrap();
    let here = By::from(json!({ "kind": "staff", "name": "Grace" }));
    let (made, gaps) = outside::take_over(&mut tx, &here, &site, pattern).await.unwrap();
    assert_eq!((made, gaps.len()), (vec![day(8), day(15)], 0), "it goes on after what was copied");
    assert!(outside::put_pattern(&mut tx, &site, r("S1"), &weekly).await.is_err(), "a late copy changes nothing");
    tx.commit().await.unwrap();
    assert_eq!(t.change("PATCH", &path, &copy["version"], json!({ "minutes": 45 })).await.status, 200);
    t.made(&format!("/v1/bookings/{booking}/cancel"), json!({})).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_single_class_kept_elsewhere_is_changed_only_there_until_harbor_runs_it(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    let by = By::quietly(json!({ "kind": "import", "name": "Copy" }));
    let mut tx = pool.begin().await.unwrap();
    let site = harbor::schedule::site(&mut tx, t.club).await.unwrap();
    let starts = time::moment(site.zone, format!("{}T18:00:00", today() + chrono::Duration::days(1)).parse().unwrap());
    let class = Make { publish: true, ..Make::new(t.class.parse().unwrap(), starts) };
    let one = Ref { system: "old", value: "C1" };
    let session = outside::put_session(&mut tx, &by, &site, one, &class, None).await.unwrap();
    tx.commit().await.unwrap();

    let path = format!("/v1/schedule/sessions/{session}");
    let copy = t.get(&path).await;
    let refused = t.change("PATCH", &path, &copy["version"], json!({ "minutes": 45 })).await;
    assert_eq!((refused.status.as_u16(), refused.body["detail"].clone()), (409, json!("This class is still kept in old. Change it there.")));
    let person = t.members(1).await[0];
    t.refused("/v1/bookings", json!({ "session_id": session, "person_id": person }), 409).await;
    t.refused(&format!("{path}/cancel"), json!({ "reason": "Low season" }), 409).await;

    let mut tx = pool.begin().await.unwrap();
    outside::gone(&mut tx, &by, "session", session).await.unwrap();
    tx.commit().await.unwrap();
    let publish = json!({ "club_id": t.club, "from": today(), "to": today() + chrono::Duration::days(3) });
    assert_eq!(t.made("/v1/schedule/publish", publish).await["items"], json!([]));
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(outside::put_session(&mut tx, &by, &site, one, &class, None).await.unwrap(), session);
    tx.commit().await.unwrap();

    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'classes', 'here')")
        .bind(t.club)
        .execute(&pool)
        .await
        .unwrap();
    let copy = t.get(&path).await;
    assert_eq!(t.change("PATCH", &path, &copy["version"], json!({ "minutes": 45 })).await.status, 200);
    t.made("/v1/bookings", json!({ "session_id": session, "person_id": person })).await;
}
