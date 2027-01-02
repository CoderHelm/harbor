//! Rooms that are closed once or every week, one or many at a time, and what happens to what is in them.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use chrono::{Datelike, Duration, NaiveDate};
use common::someone;
use harbor::schedule::closures;
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

const CLOSURES: &str = "/v1/schedule/closures";
const RIGHTS: [&str; 5] = ["schedule.read", "schedule.write", "bookings.write", "people.read", "audit.read"];

/// A town where a person who signed in does everything.
async fn town(pool: PgPool) -> Town {
    let mut t = Town::new(pool).await;
    t.staff = someone(&t.app, &RIGHTS).await;
    t
}

fn day(days: i64) -> NaiveDate {
    today() + Duration::days(days)
}

fn weekday(days: i64) -> u32 {
    day(days).weekday().number_from_monday()
}

/// An hour from 06:00 in these rooms. `with` says what is different.
fn closing(t: &Town, rooms: &[&str], with: Value) -> Value {
    let mut body =
        json!({ "club_id": t.club, "space_ids": rooms, "kind": "upkeep", "title": "Deep clean", "at_time": "06:00", "minutes": 60, "starts_on": day(3) });
    for (k, v) in with.as_object().unwrap() {
        body[k] = v.clone();
    }
    body
}

fn counts(v: &Value) -> [i64; 5] {
    ["closed", "opened", "missed", "can_cancel", "people"].map(|f| v[f].as_i64().unwrap())
}

async fn list(t: &Town) -> Vec<Value> {
    t.get(&format!("{CLOSURES}?club_id={}", t.club)).await.as_array().unwrap().clone()
}

async fn holds(t: &Town, days: i64) -> Vec<Value> {
    t.get(&format!("/v1/schedule?club_id={}&from={}&to={}", t.club, day(days), day(days))).await["holds"].as_array().unwrap().clone()
}

async fn change(t: &Town, c: &Value, with: Value) -> Value {
    let r = t.change("PATCH", &format!("{CLOSURES}/{}", id(c)), &c["version"], with).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

/// The daily work, until everything is done.
async fn a_day_goes_by(t: &Town) {
    assert!(closures::extend_all(&t.app, None).await.unwrap());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_date_in_use_is_told_and_closes_when_it_comes_free(pool: PgPool) {
    let t = town(pool).await;
    let class = t.add(&at(10, "06:30"), json!({ "space_id": t.room })).await;
    let ask = closing(&t, &[&t.room], json!({ "weekdays": [weekday(3)] }));
    let mut dry = ask.clone();
    dry["dry_run"] = json!(true);
    let look = t.post(CLOSURES, dry).await;
    assert_eq!((look.status.as_u16(), counts(&look.body), &look.body["classes"]), (200, [11, 0, 1, 1, 0], &json!(1)), "{}", look.body);
    assert_eq!((t.number("SELECT count(*) FROM spaces.closure").await, t.number("SELECT count(*) FROM bookings.space_hold").await), (0, 0));

    let made = t.made(CLOSURES, ask).await;
    assert_eq!((counts(&made), &made["job_id"]), ([11, 0, 1, 1, 0], &Value::Null));
    let way = &made["in_the_way"][0];
    assert_eq!((&way["kind"], &way["name"], &way["starts_local"]), (&json!("session"), &json!("Row"), &json!(at(10, "06:30"))));
    let its = list(&t).await.remove(0);
    assert_eq!((&its["ahead"], &its["missed"], &its["next_on"], id(&its["in_the_way"][0])), (&json!(11), &json!(1), &json!(day(3)), id(&class)));
    assert_eq!(holds(&t, 3).await[0]["closure_id"], its["id"]);

    // Still in the way, so a day later it still stands there.
    a_day_goes_by(&t).await;
    assert_eq!(list(&t).await[0]["missed"], 1);
    t.made(&format!("/v1/schedule/sessions/{}/cancel", id(&class)), json!({ "reason": "Ill" })).await;
    // One date is opened again by hand. It stays open.
    t.made(&format!("/v1/schedule/holds/{}/remove", id(&holds(&t, 3).await[0])), json!({})).await;
    a_day_goes_by(&t).await;
    let its = list(&t).await.remove(0);
    assert_eq!((&its["ahead"], &its["missed"], holds(&t, 3).await.len(), holds(&t, 10).await.len()), (&json!(11), &json!(0), 0, 1));

    // A class cannot be planned over it.
    let said = t.refused("/v1/schedule/sessions", t.session(&at(10, "06:30"), json!({ "space_id": t.room })), 409).await;
    assert!(said.starts_with("Studio 1 is taken by Deep clean"), "{said}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_rooms_close_in_one_go_and_each_date_stands_by_itself(pool: PgPool) {
    let t = town(pool).await;
    let mut rooms = Vec::new();
    for n in 1..=10 {
        rooms.push(t.space(&format!("Room {n}")).await);
    }
    let field = t.space("Field 1").await;
    let parts = json!({ "rows": 1, "across": 2, "parts": [{ "name": "Half A", "cells": [1] }, { "name": "Half B", "cells": [2] }, { "name": "Wide A", "cells": [1, 2] }] });
    let divided = t.change("PUT", &format!("/v1/spaces/{field}/parts"), &json!(1), parts).await;
    let part = |n: &str| id(divided.body["spaces"].as_array().unwrap().iter().find(|s| s["name"] == n).unwrap());
    t.add(&at(4, "12:00"), json!({ "space_id": rooms[0] })).await;
    t.add(&at(4, "18:00"), json!({ "space_id": rooms[0] })).await;
    t.add(&at(4, "12:00"), json!({ "space_id": part("Half B") })).await;

    // The whole club for a day, so the parts of the field are closed with it.
    let mut all: Vec<&str> = rooms.iter().map(String::as_str).collect();
    let halves = [part("Half A"), part("Half B")];
    all.extend([t.room.as_str(), field.as_str(), halves[0].as_str(), halves[1].as_str()]);
    let whole = json!({ "at_time": "00:00", "minutes": 1440, "starts_on": day(4), "title": "Snow" });
    let made = t.made(CLOSURES, closing(&t, &all, whole)).await;
    assert_eq!((counts(&made), &made["classes"], &made["days"]), ([10, 0, 2, 3, 0], &json!(3), &json!(1)));
    assert_eq!(made["closure"]["rooms"].as_array().unwrap().len(), 12);
    assert_eq!(holds(&t, 4).await.len(), 10);

    // Two parts that share a part of the floor cannot both be closed.
    let said = t.refused(CLOSURES, closing(&t, &[&halves[0], &part("Wide A")], json!({ "starts_on": day(6) })), 422).await;
    assert_eq!(said, "Half A and Wide A share a part of the floor. Choose Field 1, or only one of the two.");
    t.made(CLOSURES, closing(&t, &[&halves[0], &halves[1]], json!({ "starts_on": day(6) }))).await;

    let other = id(&t.made("/v1/spaces", json!({ "club_id": t.other, "kind": "studio", "name": "Studio 9" })).await);
    t.refused(CLOSURES, closing(&t, &[&t.room, &other], json!({})), 422).await;
    t.refused(CLOSURES, closing(&t, &[], json!({})), 422).await;
    t.refused(CLOSURES, closing(&t, &[&t.room], json!({ "kind": "member" })), 422).await;
    t.refused(CLOSURES, closing(&t, &[&t.room], json!({ "weekdays": [1], "minutes": 1500 })), 422).await;
    t.refused(CLOSURES, closing(&t, &[&t.room], json!({ "weekdays": [1], "ends_on": day(2) })), 422).await;
    // Days that follow each other without a gap do not stand in each other's way, also where the room asks for minutes.
    let studio = t.get("/v1/schedule/setup").await["spaces"].as_array().unwrap().iter().find(|s| s["id"] == t.second_room.as_str()).unwrap().clone();
    let asks = json!({ "club_id": t.club, "kind": "studio", "name": "Studio 2", "setup_minutes": 15, "clearing_minutes": 15 });
    assert_eq!(t.change("PUT", &format!("/v1/spaces/{}", t.second_room), &studio["version"], asks).await.status, 200);
    let every = json!({ "weekdays": [1, 2, 3, 4, 5, 6, 7], "at_time": "00:00", "minutes": 1440, "kind": "own_use", "ends_on": day(16) });
    assert_eq!(counts(&t.made(CLOSURES, closing(&t, &[&t.second_room], every)).await), [14, 0, 0, 0, 0]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_in_the_way_is_cancelled_with_one_message_and_a_rental_stays(pool: PgPool) {
    let t = town(pool).await;
    let people = t.members(3).await;
    let mut classes = Vec::new();
    for days in [3, 10] {
        let class = t.add(&at(days, "06:00"), json!({ "space_id": t.room })).await;
        for p in &people[..2] {
            t.made("/v1/bookings", json!({ "session_id": class["id"], "person_id": p })).await;
        }
        classes.push(class);
    }
    // One that a member booked, and a rental.
    let hold = Uuid::now_v7();
    t.sql(&format!(
        "INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at) VALUES ('{hold}', '{}', 'member', 'Booked by a member', '{} America/New_York', '{} America/New_York');
         INSERT INTO spaces.booking (id, hold_id, person_id, booked_by_id, cancel_until) VALUES (gen_random_uuid(), '{hold}', '{p}', '{p}', now())",
        t.second_room,
        at(3, "06:30"),
        at(3, "07:30"),
        p = people[2],
    ))
    .await
    .unwrap();
    t.made(
        "/v1/schedule/holds",
        json!({ "space_id": t.second_room, "kind": "rental", "title": "Karate club", "starts_local": at(10, "06:00"), "minutes": 30 }),
    )
    .await;

    let ask = closing(&t, &[&t.room, &t.second_room], json!({ "weekdays": [weekday(3)], "ends_on": day(10), "cancel": true }));
    // Nobody is cancelled without a word.
    t.refused(CLOSURES, ask.clone(), 422).await;
    let mut told = ask.clone();
    told["reason"] = json!("The pipes are mended");
    // Somebody who may not cancel bookings leaves those of members. Nothing is saved by a look.
    let narrow = Town::new_like(&t, someone(&t.app, &["schedule.read", "schedule.write"]).await);
    let mut dry = told.clone();
    dry["dry_run"] = json!(true);
    let look = narrow.made(CLOSURES, dry.clone()).await;
    assert_eq!((counts(&look), &look["bookings"], &look["rentals"]), ([0, 0, 4, 2, 2], &json!(1), &json!(1)));
    assert_eq!(counts(&t.made(CLOSURES, dry).await), [0, 0, 4, 3, 3]);

    let made = t.made(CLOSURES, told).await;
    let job = t.get(&format!("/v1/jobs/{}", made["job_id"].as_str().unwrap())).await;
    assert_eq!((&job["state"], &job["done"], &job["failed"]), (&json!("done"), &json!(3), &json!(0)), "{job}");
    for class in &classes {
        let now = t.read(class).await;
        assert_eq!((&now["state"], &now["cancel_reason"]), (&json!("cancelled"), &json!("The pipes are mended")), "{now}");
    }
    // Each of the two had two classes, and hears of both at once.
    let heard = t.events("booking.several_changed").await;
    assert_eq!(heard.iter().map(|e| e["events"].as_array().unwrap().len()).collect::<Vec<_>>(), [2, 2]);
    assert_eq!(t.events("space_booking.cancelled").await.len(), 1);
    // The rooms closed in their place, and the rental is where it was.
    let its = list(&t).await.remove(0);
    assert_eq!((&its["ahead"], &its["missed"], &its["in_the_way"][0]["kind"]), (&json!(3), &json!(1), &json!("rental")));
    assert_eq!(t.number("SELECT count(*) FROM bookings.space_hold WHERE kind = 'rental' AND removed_at IS NULL").await, 1);

    // A key cannot cancel for many.
    let key = Town::new_like(&t, common::with_key(&t.app, &RIGHTS).await);
    key.add(&at(5, "06:00"), json!({ "space_id": t.room })).await;
    let by_key = closing(&t, &[&t.room], json!({ "starts_on": day(5), "cancel": true, "reason": "No" }));
    assert!(key.refused(CLOSURES, by_key, 403).await.contains("A key cannot"));
    assert_eq!(t.number("SELECT count(*) FROM spaces.closure").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_begins_on_its_day_and_an_end_opens_the_rest(pool: PgPool) {
    let t = town(pool).await;
    let made = t.made(CLOSURES, closing(&t, &[&t.room], json!({ "weekdays": [weekday(3)] }))).await["closure"].clone();
    // From the second week on it is later, and in two rooms.
    let later = json!({ "from": day(9), "at_time": "20:00", "space_ids": [t.room, t.second_room], "title": "Floor work" });
    let after = change(&t, &made, later).await;
    assert_eq!(counts(&after), [22, 11, 0, 0, 0]);
    let first = holds(&t, 3).await;
    assert_eq!((first.len(), &first[0]["starts_local"]), (1, &json!(at(3, "06:00"))));
    let second = holds(&t, 10).await;
    assert_eq!(second.iter().map(|h| h["starts_local"].as_str().unwrap()).collect::<Vec<_>>(), [at(10, "20:00"), at(10, "20:00")]);
    assert_eq!(second[0]["title"], "Floor work");
    // Somebody else has changed it since.
    let stale = t.change("PATCH", &format!("{CLOSURES}/{}", id(&made)), &made["version"], json!({ "from": day(0) })).await;
    assert_eq!(stale.status, 412);
    // Without one of the rooms, and then it ends after the third week.
    let one = change(&t, &after["closure"], json!({ "from": day(0), "space_ids": [t.room] })).await;
    assert_eq!(counts(&one), [0, 11, 0, 0, 0]);
    let ended = change(&t, &one["closure"], json!({ "from": day(0), "ends_on": day(17) })).await;
    assert_eq!((counts(&ended), &ended["closure"]["ahead"]), ([0, 9, 0, 0, 0], &json!(3)));
    a_day_goes_by(&t).await;
    assert_eq!(list(&t).await[0]["ahead"], 3);
    assert_eq!((holds(&t, 17).await.len(), holds(&t, 24).await.len()), (1, 0));
    // It goes on after all, and what was opened by its end is closed again.
    let on = change(&t, &ended["closure"], json!({ "from": day(0), "ends_on": "" })).await;
    assert_eq!(counts(&on), [9, 0, 0, 0, 0]);

    // One stretch of three days moves as a whole, and a day before it begins opens its rooms.
    let once = t.made(CLOSURES, closing(&t, &[&t.second_room], json!({ "starts_on": day(30), "minutes": 4320 }))).await["closure"].clone();
    let moved = change(&t, &once, json!({ "from": day(40) })).await;
    assert_eq!((counts(&moved), holds(&t, 31).await.len(), holds(&t, 41).await.len()), ([1, 1, 0, 0, 0], 0, 1));
    let none = change(&t, &moved["closure"], json!({ "from": day(40), "ends_on": day(39) })).await;
    assert_eq!((counts(&none), list(&t).await.len()), ([0, 1, 0, 0, 0], 1));
}
