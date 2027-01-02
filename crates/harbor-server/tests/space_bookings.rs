//! Courts and fields that members book by themselves: what is free, the limits, giving back and what the club does.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use std::sync::Arc;

use chrono::{Duration, Utc};
use common::with_key;
use harbor::error::Error;
use harbor::hosted::Place;
use harbor::schedule::By;
use harbor::schedule::online::{self, FreeDay, NewSpaceBooking, SpaceBooking};
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

struct Courts {
    t: Town,
    whole: String,
    halves: [String; 2],
    people: Vec<Uuid>,
}

fn open(with: Value) -> Value {
    let mut body = json!({ "members": true, "from_minute": 480, "until_minute": 1320, "every_minutes": 30, "lengths": [60, 90], "days_ahead": 7,
        "most_ahead": 2, "most_a_day": 1, "cancel_minutes": 120 });
    for (k, v) in with.as_object().unwrap() {
        body[k] = v.clone();
    }
    body
}

fn by(person: Uuid) -> By {
    By::from(json!({ "kind": "member", "id": person, "name": "Ada Moss" }))
}

fn words(e: Error) -> (u16, String) {
    match e {
        Error::Told(p) => (p.status, p.detail),
        e => panic!("{e:?}"),
    }
}

async fn book(pool: &PgPool, person: Uuid, space: &str, starts: &str, minutes: i32) -> Result<SpaceBooking, (u16, String)> {
    let mut tx = pool.begin().await.unwrap();
    let ask = NewSpaceBooking { space_id: space.parse().unwrap(), starts_local: starts.into(), minutes, person_id: None };
    let made = online::book(&mut tx, &by(person), person, person, &ask).await.map_err(words)?;
    tx.commit().await.unwrap();
    Ok(made)
}

async fn cancel(pool: &PgPool, booking: &SpaceBooking) -> Result<SpaceBooking, (u16, String)> {
    let mut tx = pool.begin().await.unwrap();
    let after = online::cancel(&mut tx, &by(booking.person_id), booking.id).await.map_err(words)?;
    tx.commit().await.unwrap();
    Ok(after)
}

impl Courts {
    /// A field in halves. Members may book all three.
    async fn new(pool: PgPool, with: Value) -> Self {
        let mut t = Town::new(pool).await;
        // Members come in there, as in the demo.
        let place = Arc::new(Place { name: "tests".into(), ends_at: Utc::now() + Duration::days(1), staff: vec![] });
        t.app.place = Some(place.clone());
        t.staff.app.place = Some(place);
        let whole = t.space("Field 1").await;
        let parts = json!({ "rows": 1, "across": 2, "parts": [{ "name": "Half field A", "cells": [1] }, { "name": "Half field B", "cells": [2] }] });
        let r = t.change("PUT", &format!("/v1/spaces/{whole}/parts"), &json!(1), parts).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let half = |n: &str| id(r.body["spaces"].as_array().unwrap().iter().find(|s| s["name"] == n).unwrap());
        let c = Self { whole, halves: [half("Half field A"), half("Half field B")], people: t.members(3).await, t };
        for space in [&c.whole, &c.halves[0], &c.halves[1]] {
            c.set(space, open(with.clone())).await;
        }
        c
    }
    async fn set(&self, space: &str, body: Value) -> Value {
        let r = self.t.staff.send("PUT", &format!("/v1/spaces/{space}/online"), Some(body)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }
    async fn free(&self, days: i64) -> FreeDay {
        let mut db = self.t.app.pool.acquire().await.unwrap();
        online::free_day(&mut db, self.t.club, Some(today() + Duration::days(days)), self.people[0]).await.unwrap()
    }
    /// How long somebody can stay from then on. Nothing when it is not free.
    async fn stay(&self, name: &str, clock: &str) -> Vec<i32> {
        let free = self.free(3).await;
        let space = free.spaces.iter().find(|s| s.name == name).unwrap();
        space.times.iter().find(|t| t.starts_local.ends_with(clock)).map(|t| t.lengths.clone()).unwrap_or_default()
    }
    async fn books(&self, person: usize, space: &str, clock: &str) -> Result<SpaceBooking, (u16, String)> {
        book(&self.t.app.pool, self.people[person], space, &at(3, clock), 60).await
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_half_that_is_booked_keeps_the_whole_and_not_the_other_half(pool: PgPool) {
    let c = Courts::new(pool, json!({})).await;
    let made = c.books(0, &c.halves[0], "18:00").await.unwrap();
    assert_eq!((made.space.as_str(), made.state.as_str(), made.can_cancel, made.minutes), ("Half field A", "booked", true, 60));
    assert_eq!(made.cancel_until_local, at(3, "16:00"));
    assert_eq!((c.stay("Half field A", "18:00").await, c.stay("Field 1", "18:00").await), (vec![], vec![]));
    assert_eq!((c.stay("Field 1", "17:00").await, c.stay("Half field B", "18:00").await), (vec![60], vec![60, 90]));
    let taken = (409, "That time has just been taken. Choose another.".to_string());
    assert_eq!(c.books(1, &c.whole, "18:30").await.unwrap_err(), taken);
    c.books(1, &c.halves[1], "18:00").await.unwrap();

    // Staff cannot put a class there either, and hear why. To the member a class is only a time that is not there.
    let no = c.t.refused("/v1/schedule/sessions", c.t.session(&at(3, "18:30"), json!({ "space_id": c.whole })), 409).await;
    assert!(no.contains("Field 1"), "{no}");
    c.t.add(&at(3, "10:00"), json!({ "space_id": c.halves[0] })).await;
    assert_eq!((c.stay("Field 1", "10:00").await, c.books(2, &c.whole, "10:00").await.unwrap_err()), (vec![], taken));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_free_leaves_room_to_set_up_and_to_clear(pool: PgPool) {
    let c = Courts::new(pool, json!({})).await;
    let half = c.t.get("/v1/schedule/setup").await["spaces"].as_array().unwrap().iter().find(|s| s["name"] == "Half field A").unwrap().clone();
    let body = json!({ "club_id": c.t.club, "kind": half["kind"], "name": "Half field A", "setup_minutes": 10, "clearing_minutes": 20 });
    let saved = c.t.change("PUT", &format!("/v1/spaces/{}", c.halves[0]), &half["version"], body).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    c.books(0, &c.halves[0], "18:00").await.unwrap();
    let hold = c.t.get(&format!("/v1/schedule?club_id={}&from={}&to={}", c.t.club, today(), today() + Duration::days(4))).await["holds"][0].clone();
    assert_eq!((&hold["setup_minutes"], &hold["turnover_minutes"]), (&json!(10), &json!(20)));
    // It is kept from 17:50 to 19:20. The next one there needs 10 minutes more, and one before it 20.
    assert_eq!((c.stay("Half field A", "19:30").await, c.stay("Half field A", "19:00").await), (vec![60, 90], vec![]));
    assert_eq!((c.stay("Half field A", "16:30").await, c.stay("Half field A", "17:00").await), (vec![60], vec![]));
    // The whole has no minutes of its own, but those of its half count.
    assert_eq!((c.stay("Field 1", "19:00").await, c.stay("Field 1", "19:30").await, c.stay("Field 1", "16:30").await), (vec![], vec![60, 90], vec![60]));
    assert_eq!(c.stay("Half field B", "18:00").await, [60, 90]);
    // Somebody who asks all the same hears only that it is taken.
    let no = c.books(1, &c.halves[0], "17:00").await.unwrap_err();
    assert_eq!(no, (409, "That time has just been taken. Choose another.".into()));
    c.books(1, &c.halves[0], "16:30").await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_at_the_same_moment_get_one_booking(pool: PgPool) {
    let c = Courts::new(pool.clone(), json!({})).await;
    let start = |person: Uuid, space: String, clock: &str| {
        let (pool, starts) = (pool.clone(), at(3, clock));
        tokio::spawn(async move { book(&pool, person, &space, &starts, 60).await })
    };
    // Two people, one for the whole and one for a half.
    let (a, b) = (start(c.people[0], c.whole.clone(), "18:00"), start(c.people[1], c.halves[0].clone(), "18:00"));
    let (a, b) = (a.await.unwrap(), b.await.unwrap());
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1, "{:?} {:?}", a.err(), b.err());
    // One person on two phones, where one booking a day is the most.
    let (a, b) = (start(c.people[2], c.halves[0].clone(), "10:00"), start(c.people[2], c.halves[1].clone(), "14:00"));
    let (a, b) = (a.await.unwrap(), b.await.unwrap());
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    let said = a.err().or(b.err()).unwrap();
    assert_eq!(said, (409, "You have 1 booking on this day, which is the most here. Choose another day.".into()));
    assert_eq!(c.t.number("SELECT count(*) FROM spaces.booking").await, 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_limits_and_the_days_are_the_clubs(pool: PgPool) {
    let c = Courts::new(pool, json!({ "most_ahead": 1, "most_a_day": 2 })).await;
    let (pool, ada) = (&c.t.app.pool, c.people[0]);
    let first = c.books(0, &c.halves[0], "18:00").await.unwrap();
    let many = "You have 1 booking ahead, which is the most here. Cancel one to book this.";
    assert_eq!(c.books(0, &c.halves[0], "20:00").await.unwrap_err(), (409, many.into()));
    // One that was given back counts no more.
    assert_eq!(cancel(pool, &first).await.unwrap().state, "cancelled");
    c.books(0, &c.halves[0], "20:00").await.unwrap();

    let far = book(pool, c.people[1], &c.whole, &at(9, "18:00"), 60).await.unwrap_err();
    assert_eq!(far, (422, format!("This day can be booked from {}.", (today() + Duration::days(2)).format("%B %-d"))));
    let ahead = c.free(9).await;
    assert_eq!((ahead.spaces[0].opens_on, ahead.spaces[0].times.len()), (Some(today() + Duration::days(2)), 0));
    assert_eq!(ahead.last_day, Some(today() + Duration::days(7)));
    for (clock, minutes) in [("18:10", 60), ("07:30", 60), ("21:30", 60), ("18:00", 45)] {
        assert_eq!(book(pool, c.people[1], &c.whole, &at(3, clock), minutes).await.unwrap_err().0, 422, "{clock} for {minutes}");
    }

    // Somebody without a membership, somebody who may not book, and a space that is closed to members or was never opened.
    let guest = c.t.people(1, "1990-01-01", false).await[0];
    assert!(book(pool, guest, &c.whole, &at(3, "12:00"), 60).await.unwrap_err().1.starts_with("Booking is for members"));
    let block = format!(
        "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), '{}', '{{book}}', 'Owes a racket', '2020-01-01', '{{}}')",
        c.people[2]
    );
    c.t.sql(&block).await.unwrap();
    let blocked = c.books(2, &c.whole, "12:00").await.unwrap_err();
    assert_eq!(blocked, (409, "Booking is not possible here at the moment. Please see the front desk.".into()), "it does not say why");
    c.set(&c.whole, open(json!({ "members": false }))).await;
    for space in [&c.whole, &c.t.room] {
        assert_eq!(book(pool, c.people[1], space, &at(3, "12:00"), 60).await.unwrap_err().0, 404);
    }
    assert_eq!(c.free(3).await.spaces.len(), 2);
    let mut db = pool.acquire().await.unwrap();
    let names = online::free_day(&mut db, c.t.club, None, guest).await.unwrap();
    assert_eq!((names.spaces.len(), names.spaces[0].times.len(), names.note), (2, 0, None), "without a day only what there is");
    drop(db);
    assert_eq!(c.t.number(Box::leak(format!("SELECT count(*) FROM spaces.booking WHERE person_id = '{ada}' AND ended_at IS NULL").into_boxed_str())).await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_booked_stays_when_the_club_changes_its_settings(pool: PgPool) {
    let c = Courts::new(pool, json!({})).await;
    let made = c.books(0, &c.halves[0], "18:00").await.unwrap();
    let after = c.set(&c.halves[0], open(json!({ "until_minute": 720, "lengths": [30], "cancel_minutes": 4320 }))).await;
    assert_eq!(after["ahead"], 1);
    let off = c.set(&c.halves[0], open(json!({ "members": false }))).await;
    assert_eq!((&off["ahead"], &off["online"]["members"]), (&json!(1), &json!(false)));
    let mut db = c.t.app.pool.acquire().await.unwrap();
    let mine = online::of(&mut db, &[c.people[0]], false, 100).await.unwrap();
    assert_eq!((mine.len(), &mine[0].state, mine[0].cancel_until), (1, &made.state, made.cancel_until), "with the hour it was booked with");
    drop(db);
    assert_eq!(cancel(&c.t.app.pool, &made).await.unwrap().state, "cancelled");

    for (field, wrong) in [
        ("lengths", json!([])),
        ("lengths", json!([900])),
        ("every_minutes", json!(7)),
        ("until_minute", json!(480)),
        ("most_a_day", json!(0)),
        ("days_ahead", json!(400)),
    ] {
        let r = c.t.staff.send("PUT", &format!("/v1/spaces/{}/online", c.whole), Some(open(json!({ field: wrong })))).await;
        assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!(field)), "{}", r.body);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_the_hour_only_the_club_can_cancel_and_the_member_is_told(pool: PgPool) {
    let c = Courts::new(pool, json!({ "cancel_minutes": 10080 })).await;
    let made = c.books(0, &c.halves[0], "18:00").await.unwrap();
    assert!(!made.can_cancel);
    assert_eq!(cancel(&c.t.app.pool, &made).await.unwrap_err(), (409, "It is too late to cancel this here. Please see the front desk.".into()));

    // Staff see who it is. Without the right to read people it is only a time that is kept.
    let path = format!("/v1/schedule?club_id={}&from={}&to={}", c.t.club, today(), today() + Duration::days(4));
    let hold = c.t.get(&path).await["holds"][0].clone();
    assert_eq!((&hold["title"], &hold["kind"], &hold["booking_id"]), (&json!("Reserved"), &json!("member"), &json!(made.id)));
    assert_eq!((&hold["person"], &hold["person_id"]), (&json!("Ada Moss 1"), &json!(c.people[0])));
    let less = with_key(&c.t.app, &["schedule.read"]).await.get(&path).await.body["holds"][0].clone();
    assert_eq!((&less["title"], &less["person"], &less["person_id"]), (&json!("Reserved"), &Value::Null, &Value::Null));

    let off = c.t.made(&format!("/v1/space-bookings/{}/cancel", made.id), json!({ "reason": "The floor is wet" })).await;
    assert_eq!((&off["state"], &off["reason"]), (&json!("cancelled_by_club"), &json!("The floor is wet")));
    assert_eq!(c.stay("Half field A", "18:00").await, [60, 90]);
    let told = c.t.events("space_booking.cancelled").await;
    assert_eq!((told.len(), &told[0]["by"], &told[0]["person_id"]), (1, &json!("club"), &json!(c.people[0])));
    // It stays in sight of the member until its time is over.
    let mut db = c.t.app.pool.acquire().await.unwrap();
    assert_eq!(online::of(&mut db, &[c.people[0]], false, 100).await.unwrap()[0].state, "cancelled_by_club");
    drop(db);
    c.t.refused(&format!("/v1/space-bookings/{}/cancel", made.id), json!({ "reason": "Again" }), 409).await;

    // On the page of the person, for whoever may see that club.
    let its = c.t.get(&format!("/v1/people/{}/bookings", c.people[0])).await["spaces"].clone();
    assert_eq!((its.as_array().unwrap().len(), &its[0]["space"], &its[0]["state"]), (1, &json!("Half field A"), &json!("cancelled_by_club")));

    // Opening the room again in the calendar is the same, and so is what the program from before does.
    let second = c.books(0, &c.halves[0], "18:00").await.unwrap();
    let hold = c.t.get(&path).await["holds"][0].clone();
    c.t.made(&format!("/v1/schedule/holds/{}/remove", id(&hold)), json!({})).await;
    let third = c.books(1, &c.halves[0], "18:00").await.unwrap();
    c.t.sql(&format!("UPDATE bookings.space_hold SET removed_at = now() WHERE id = (SELECT hold_id FROM spaces.booking WHERE id = '{}')", third.id))
        .await
        .unwrap();
    for booking in [second.id, third.id] {
        let mut db = c.t.app.pool.acquire().await.unwrap();
        assert_eq!(online::one(&mut db, booking).await.unwrap().state, "cancelled_by_club");
    }
    let kind = json!({ "space_id": c.whole, "kind": "member", "title": "x", "starts_local": at(3, "12:00"), "minutes": 60 });
    c.t.refused("/v1/schedule/holds", kind, 422).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn where_members_cannot_come_in_nothing_of_it_is_offered(pool: PgPool) {
    let t = Town::new(pool).await;
    let path = format!("/v1/spaces/{}/online", t.room);
    let nowhere = t.staff.get("/v1/nothing-here").await;
    for r in [t.staff.get(&path).await, t.staff.send("PUT", &path, Some(open(json!({})))).await] {
        assert_eq!((r.status, &r.body), (nowhere.status, &nowhere.body));
    }
    assert_eq!(t.number("SELECT count(*) FROM spaces.online").await, 0);
    assert!(!t.staff.get("/v1/session").await.body["has"].as_array().unwrap().contains(&json!("members")));
    let told = t.staff.get("/v1/openapi.json").await.body["paths"].clone();
    let paths = told.as_object().unwrap();
    assert!(paths.contains_key("/v1/spaces/{id}/parts") && !paths.keys().any(|p| p.contains("space-bookings") || p.ends_with("/online")));
    let kinds = with_key(&t.app, &["messages.send"]).await.get("/v1/message-kinds").await.body;
    assert!(kinds.as_array().unwrap().iter().all(|k| k["kind"] != "space_cancelled"));
}
