//! Minutes a room is kept free around what is in it: to set it up before, and to clear it after.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use harbor::schedule::patterns;
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};

const ADD: &str = "/v1/schedule/sessions";

async fn room(t: &Town, space: &str) -> Value {
    t.get("/v1/schedule/setup").await["spaces"].as_array().unwrap().iter().find(|s| s["id"] == space).unwrap().clone()
}

/// Says what a room needs, the way its form does.
async fn needs(t: &Town, space: &str, setup: i32, clearing: i32) -> Value {
    let r = room(t, space).await;
    let body = json!({ "club_id": t.club, "kind": r["kind"], "name": r["name"], "setup_minutes": setup, "clearing_minutes": clearing });
    let saved = t.change("PUT", &format!("/v1/spaces/{space}"), &r["version"], body).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    saved.body
}

fn hold(space: &str, kind: &str, starts: &str, minutes: i32) -> Value {
    json!({ "space_id": space, "kind": kind, "title": "Karate club", "starts_local": starts, "minutes": minutes })
}

async fn ahead(t: &Town, space: &str, setup: i32, clearing: i32) -> Value {
    t.get(&format!("/v1/spaces/{space}/ahead?setup_minutes={setup}&clearing_minutes={clearing}")).await
}

fn around(v: &Value) -> (i64, i64) {
    (v["setup_minutes"].as_i64().unwrap(), v["turnover_minutes"].as_i64().unwrap())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_room_is_kept_free_before_and_after_each_use(pool: PgPool) {
    let t = Town::new(pool).await;
    let day = at(3, "10:00")[..10].to_string();
    let saved = needs(&t, &t.room, 10, 15).await;
    assert_eq!((&saved["setup_minutes"], &saved["clearing_minutes"]), (&json!(10), &json!(15)));
    // Whoever sends the form without them changes nothing about them.
    let body = json!({ "club_id": t.club, "kind": "studio", "name": "Studio 1" });
    assert_eq!(around_room(&t.change("PUT", &format!("/v1/spaces/{}", t.room), &saved["version"], body).await.body), (10, 15));

    let here = |clock: &str| t.session(&at(3, clock), json!({ "space_id": t.room }));
    let first = t.made(ADD, here("10:00")).await;
    assert_eq!(around(&first), (10, 15));
    // The one before it has to be cleared, and then this one is set up.
    let said = t.refused(ADD, here("08:40"), 409).await;
    assert_eq!(
        said,
        format!(
            "Studio 1 is taken by Row, 10:00 to 11:00 on {day}, and is kept free for 10 minutes before and 15 after. With the minutes around it, this needs Studio 1 from 08:30 to 09:55 on {day}."
        )
    );
    t.made(ADD, here("08:35")).await;
    t.refused(ADD, here("11:20"), 409).await;
    t.made(ADD, here("11:25")).await;
    // Another room has nothing of it.
    assert_eq!(around(&t.add(&at(3, "10:00"), json!({ "space_id": t.second_room })).await), (0, 0));

    // The longer of the two counts, and they are never added up.
    let wet = t.activity(json!({ "name": "Aqua", "turnover_minutes": 30 })).await;
    assert_eq!(around(&t.add(&at(4, "10:00"), json!({ "space_id": t.room, "activity_id": wet })).await), (10, 30));
    let dry = t.activity(json!({ "name": "Stretch", "turnover_minutes": 5 })).await;
    assert_eq!(around(&t.add(&at(5, "10:00"), json!({ "space_id": t.room, "activity_id": dry })).await), (10, 15));
    // Staff can say otherwise for one class, none at all as well.
    let own = t.add(&at(6, "10:00"), json!({ "space_id": t.room, "setup_minutes": 0, "turnover_minutes": 0 })).await;
    assert_eq!(around(&own), (0, 0));
    t.add(&at(6, "11:00"), json!({ "space_id": t.room, "setup_minutes": 0 })).await;
    t.refused(ADD, t.session(&at(7, "10:00"), json!({ "space_id": t.room, "setup_minutes": 241 })), 422).await;
    // More minutes for one that is there are checked like a move.
    let longer = t.change("PATCH", &format!("{ADD}/{}", id(&own)), &own["version"], json!({ "turnover_minutes": 5 })).await;
    assert_eq!(longer.status, 409, "{}", longer.body);
    let earlier = t.change("PATCH", &format!("{ADD}/{}", id(&own)), &own["version"], json!({ "setup_minutes": 45 })).await;
    assert_eq!((earlier.status.as_u16(), around(&earlier.body)), (200, (45, 0)), "{}", earlier.body);
    t.refused(ADD, t.session(&at(6, "08:10"), json!({ "space_id": t.room, "minutes": 60, "setup_minutes": 0, "turnover_minutes": 10 })), 409).await;
}

fn around_room(v: &Value) -> (i64, i64) {
    (v["setup_minutes"].as_i64().unwrap(), v["clearing_minutes"].as_i64().unwrap())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_rental_takes_the_minutes_of_its_room_and_upkeep_takes_none(pool: PgPool) {
    let t = Town::new(pool).await;
    needs(&t, &t.room, 10, 15).await;
    let holds = "/v1/schedule/holds";
    t.made(holds, hold(&t.room, "rental", &at(3, "10:00"), 60)).await;
    t.refused(holds, hold(&t.room, "upkeep", &at(3, "11:00"), 60), 409).await;
    t.made(holds, hold(&t.room, "upkeep", &at(3, "11:15"), 60)).await;
    t.refused(holds, hold(&t.room, "own_use", &at(3, "12:20"), 60), 409).await;
    let mut chosen = hold(&t.room, "own_use", &at(3, "12:20"), 60);
    (chosen["setup_minutes"], chosen["turnover_minutes"]) = (json!(5), json!(0));
    t.made(holds, chosen).await;
    let day = &at(3, "10:00")[..10];
    let shown = t.get(&format!("/v1/schedule?club_id={}&from={day}&to={day}", t.club)).await;
    let shown: Vec<_> = shown["holds"].as_array().unwrap().iter().map(|h| (h["starts_local"].as_str().unwrap()[11..].to_string(), around(h))).collect();
    assert_eq!(shown, [("10:00".into(), (10, 15)), ("11:15".into(), (0, 0)), ("12:20".into(), (5, 0))]);

    // The date of a request holds the same minutes, and it says before anybody answers that the room is not free then.
    let who = t.members(1).await[0];
    let ask = |clock: &str| json!({ "space_id": t.room, "person_id": who, "purpose": "Birthday", "starts_local": at(3, clock), "minutes": 60 });
    let tight = t.made("/v1/rentals", ask("08:40")).await;
    assert_eq!(tight["taken"], true);
    t.refused(&format!("/v1/rentals/{}/answer", id(&tight)), json!({ "state": "approved" }), 409).await;
    let fits = t.made("/v1/rentals", ask("08:35")).await;
    assert_eq!(fits["taken"], false);
    t.made(&format!("/v1/rentals/{}/answer", id(&fits)), json!({ "state": "approved" })).await;
    t.refused(holds, hold(&t.room, "upkeep", &at(3, "08:00"), 30), 409).await;
}

/// What was next to each other before somebody set minutes stays so, this week and every week. What is new keeps them.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_stands_back_to_back_stays_when_a_room_asks_for_minutes(pool: PgPool) {
    let t = Town::new(pool).await;
    let weekly = async |clock: &str| {
        let body = json!({ "activity_id": t.class, "club_id": t.club, "space_id": t.room, "weekdays": [1, 2, 3, 4, 5, 6, 7], "at_time": clock, "starts_on": today() + chrono::Duration::days(1), "weeks_ahead": 1 });
        t.made("/v1/schedule/patterns", body).await["pattern"].clone()
    };
    let (ten, eleven, alone) = (weekly("10:00").await, weekly("11:00").await, weekly("15:00").await);
    assert_eq!(t.number("SELECT count(*) FROM bookings.session").await, 21);

    // Told before anything is saved.
    let told = ahead(&t, &t.room, 10, 15).await;
    assert_eq!((&told["keep"], &told["too_close"], &told["weekly"]), (&json!(21), &json!(14), &json!(2)), "{told}");
    let pair = &told["pairs"][0];
    assert_eq!((&pair["one"]["starts_local"], &pair["other"]["starts_local"]), (&json!(at(1, "10:00")), &json!(at(1, "11:00"))));
    assert_eq!(ahead(&t, &t.room, 0, 0).await, json!({ "keep": 0, "too_close": 0, "pairs": [], "weekly": 0 }));
    assert_eq!(ahead(&t, &t.second_room, 10, 15).await["keep"], 0);

    needs(&t, &t.room, 10, 15).await;
    assert_eq!(t.number("SELECT count(*) FROM bookings.session WHERE setup_minutes + turnover_minutes = 0").await, 21);
    // The weeks still to come are made as well.
    t.sql("UPDATE bookings.pattern SET weeks_ahead = 2").await.unwrap();
    patterns::extend_all(&common::program(&t.app).await, None).await.unwrap();
    assert_eq!(t.number("SELECT count(*) FROM bookings.pattern_gap").await, 0);
    assert_eq!(t.number("SELECT count(*) FROM bookings.session").await, 42);
    assert_eq!(t.number("SELECT count(*) FROM bookings.session WHERE setup_minutes = 10 AND turnover_minutes = 15").await, 7);
    let list = t.get(&format!("/v1/schedule/patterns?club_id={}", t.club)).await;
    let of = |p: &Value| list.as_array().unwrap().iter().find(|x| x["id"] == p["id"]).unwrap().clone();
    assert_eq!((around(&of(&ten)), around(&of(&eleven))), ((0, 0), (0, 0)));
    assert_eq!((&of(&alone)["setup_minutes"], &of(&alone)["turnover_minutes"]), (&Value::Null, &Value::Null));
    // In another room it takes what that room asks for.
    let r = t
        .change("PATCH", &format!("/v1/schedule/patterns/{}", id(&eleven)), &of(&eleven)["version"], json!({ "from": today(), "space_id": t.second_room }))
        .await;
    assert_eq!((r.status.as_u16(), &r.body["pattern"]["setup_minutes"]), (200, &Value::Null), "{}", r.body);
    // What the room asks for is no choice of its own.
    let all = |setup: i32| json!({ "from": today(), "setup_minutes": setup, "turnover_minutes": 15 });
    let r = t.change("PATCH", &format!("/v1/schedule/patterns/{}", id(&ten)), &of(&ten)["version"], all(5)).await;
    assert_eq!((r.status.as_u16(), &r.body["pattern"]["setup_minutes"], &r.body["pattern"]["turnover_minutes"]), (200, &json!(5), &Value::Null), "{}", r.body);
    assert_eq!(t.number("SELECT count(*) FROM bookings.session WHERE setup_minutes = 5 AND turnover_minutes = 15").await, 14);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_takes_the_minutes_of_the_room_it_goes_to(pool: PgPool) {
    let t = Town::new(pool).await;
    needs(&t, &t.second_room, 10, 15).await;
    let change = async |s: &Value, body: Value| {
        let r = t.change("PATCH", &format!("{ADD}/{}", id(s)), &s["version"], body).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    };
    let s = t.add(&at(3, "10:00"), json!({ "space_id": t.room })).await;
    let there = change(&s, json!({ "space_id": t.second_room })).await;
    assert_eq!(around(&there), (10, 15));
    let back = change(&there, json!({ "space_id": t.room })).await;
    assert_eq!(around(&back), (0, 0));
    // Undone with the minutes it had.
    let again = change(&back, json!({ "space_id": t.second_room, "setup_minutes": 0, "turnover_minutes": 0 })).await;
    assert_eq!(around(&again), (0, 0));
    // Moved in time it keeps its own, and so does one that was made with others.
    assert_eq!(around(&change(&again, json!({ "starts_local": at(3, "12:00") })).await), (0, 0));
    let own = t.add(&at(4, "10:00"), json!({ "space_id": t.room, "setup_minutes": 30, "turnover_minutes": 40 })).await;
    assert_eq!(around(&change(&own, json!({ "space_id": t.second_room })).await), (30, 40));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn clearing_a_part_takes_only_that_part(pool: PgPool) {
    let t = Town::new(pool).await;
    needs(&t, &t.room, 10, 15).await;
    let version = room(&t, &t.room).await["version"].clone();
    let body = json!({ "rows": 1, "across": 2, "parts": [{ "name": "Left", "cells": [1] }, { "name": "Right", "cells": [2] }] });
    let floor = t.change("PUT", &format!("/v1/spaces/{}/parts", t.room), &version, body).await;
    assert_eq!(floor.status, 200, "{}", floor.body);
    let (left, right) = (&floor.body["spaces"][1], &floor.body["spaces"][2]);
    assert_eq!((around_room(left), around_room(right)), ((10, 15), (10, 15)));
    let in_room = |space: &str, clock: &str| t.session(&at(3, clock), json!({ "space_id": space }));
    let (left, right) = (id(left), id(right));
    t.made(ADD, in_room(&left, "10:00")).await;
    t.made(ADD, in_room(&right, "11:00")).await;
    // The whole waits for the clearing of both, and is set up after it.
    t.refused(ADD, in_room(&t.room, "12:20"), 409).await;
    t.made(ADD, in_room(&t.room, "12:25")).await;
    let said = t.refused(ADD, in_room(&left, "13:30"), 409).await;
    assert!(said.contains("Row is on Studio 1, 12:25 to 13:25"), "{said}");
    // More minutes for the whole: what is on a part next to it counts.
    let told = ahead(&t, &t.room, 30, 15).await;
    assert_eq!((&told["keep"], &told["too_close"]), (&json!(1), &json!(2)), "{told}");
    assert_eq!(told["pairs"][0]["one"]["space"], "Right");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_minutes_reach_past_midnight_and_over_a_change_of_the_clock(pool: PgPool) {
    let t = Town::new(pool).await;
    needs(&t, &t.room, 10, 15).await;
    let holds = "/v1/schedule/holds";
    t.add(&at(4, "00:05"), json!({ "space_id": t.room })).await;
    let said = t.refused(holds, hold(&t.room, "upkeep", &at(3, "23:00"), 60), 409).await;
    assert!(said.contains("00:05 to 01:05"), "{said}");
    t.made(holds, hold(&t.room, "upkeep", &at(3, "23:00"), 55)).await;
    // In New York the clock goes from 02:00 to 03:00 that night. Ten minutes before 03:05 is 01:55.
    t.add("2030-03-10T03:05", json!({ "space_id": t.room })).await;
    t.refused(holds, hold(&t.room, "upkeep", "2030-03-10T01:00", 60), 409).await;
    t.made(holds, hold(&t.room, "upkeep", "2030-03-10T01:00", 55)).await;
    // And that night the hour from 01:00 is there twice. A class at 02:05 is set up in the second one.
    t.add("2030-11-03T02:05", json!({ "space_id": t.room })).await;
    t.refused(holds, hold(&t.room, "upkeep", "2030-11-03T01:00", 120), 409).await;
    t.made(holds, hold(&t.room, "upkeep", "2030-11-03T01:00", 115)).await;
}

/// The program from before an update knows nothing of the new minutes. What it writes is what it always was, and is still kept apart from what has some.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn without_minutes_a_room_is_taken_as_it_always_was(pool: PgPool) {
    let t = Town::new(pool).await;
    t.add(&at(3, "10:00"), json!({ "space_id": t.room, "turnover_minutes": 15 })).await;
    let exact = "SELECT count(*) FROM bookings.space_use u JOIN bookings.session s ON s.id = u.source_id WHERE u.during = tstzrange(s.starts_at, s.ends_at + interval '15 minutes') AND u.live";
    assert_eq!(t.number(exact).await, 1);
    needs(&t, &t.room, 10, 15).await;
    t.add(&at(3, "15:00"), json!({ "space_id": t.room })).await;
    let before = async |clock: &str| {
        let starts = at(3, clock);
        t.sql(&format!(
            "INSERT INTO bookings.session (id, activity_id, club_id, space_id, starts_at, ends_at, on_date, turnover_minutes, capacity, waitlist_size, state)
             SELECT gen_random_uuid(), '{}', '{}', '{}', at, at + interval '1 hour', '{}', 0, 2, 0, 'planned' FROM (SELECT '{starts}'::timestamp AT TIME ZONE 'America/New_York') t (at)",
            t.class, t.club, t.room, &starts[..10]
        ))
        .await
    };
    assert!(before("13:55").await.unwrap_err().contains("space_in_one_use"));
    before("13:50").await.unwrap();
    assert_eq!(
        t.number("SELECT count(*) FROM bookings.space_use u JOIN bookings.session s ON s.id = u.source_id WHERE u.during = tstzrange(s.starts_at, s.ends_at)")
            .await,
        1
    );
}
