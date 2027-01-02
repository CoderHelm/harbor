//! Spaces with parts: whatever takes the whole takes every part it touches, and the other way round.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use common::{Client, Reply, with_key};
use harbor::copy;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};
use town::{Town, at, id, today};
use uuid::Uuid;

/// A field with two halves, and thirds laid over them on a picture of 6 squares.
struct Field {
    t: Town,
    whole: String,
    halves: [String; 2],
    thirds: [String; 3],
}

async fn spaces(t: &Town) -> Value {
    t.get("/v1/schedule/setup").await["spaces"].clone()
}

async fn one(t: &Town, space: &str) -> Value {
    spaces(t).await.as_array().unwrap().iter().find(|s| s["id"] == space).unwrap().clone()
}

async fn divide(t: &Town, whole: &str, body: Value) -> Reply {
    let version = one(t, whole).await["version"].clone();
    t.change("PUT", &format!("/v1/spaces/{whole}/parts"), &version, body).await
}

fn part(name: &str, cells: &[i32]) -> Value {
    json!({ "name": name, "cells": cells })
}

fn kept(id: &str, cells: &[i32]) -> Value {
    json!({ "id": id, "cells": cells })
}

fn by_name(reply: &Value, name: &str) -> String {
    id(reply["spaces"].as_array().unwrap().iter().find(|s| s["name"] == name).unwrap())
}

impl Field {
    async fn new(pool: PgPool) -> Self {
        let t = Town::new(pool).await;
        let whole = t.space("Field 1").await;
        let parts = json!([
            part("North half", &[1, 2, 3]),
            part("South half", &[4, 5, 6]),
            part("Third A", &[1, 2]),
            part("Third B", &[3, 4]),
            part("Third C", &[5, 6])
        ]);
        let r = divide(&t, &whole, json!({ "rows": 6, "across": 1, "parts": parts })).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let name = |n: &str| by_name(&r.body, n);
        Self { whole, halves: [name("North half"), name("South half")], thirds: [name("Third A"), name("Third B"), name("Third C")], t }
    }
    fn class(&self, space: &str, clock: &str) -> Value {
        self.t.session(&at(3, clock), json!({ "space_id": space }))
    }
    async fn books(&self, space: &str, clock: &str) -> Value {
        self.t.made("/v1/schedule/sessions", self.class(space, clock)).await
    }
    async fn cannot(&self, space: &str, clock: &str) -> Value {
        let r = self.t.post("/v1/schedule/sessions", self.class(space, clock)).await;
        assert_eq!(r.status, 409, "{}", r.body);
        r.body
    }
    async fn overlaps(&self) -> i64 {
        self.t
            .number("SELECT count(*) FROM bookings.space_use a JOIN bookings.space_use b ON a.source_id < b.source_id AND a.live AND b.live AND a.during && b.during AND b.space_id IN (SELECT spaces.touching(a.space_id))")
            .await
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_whole_and_its_parts_are_never_booked_at_once(pool: PgPool) {
    let f = Field::new(pool).await;
    let day = &at(3, "10:00")[..10];
    let whole = f.books(&f.whole, "10:00").await;
    let no = f.cannot(&f.halves[0], "10:30").await;
    assert_eq!(no["detail"], format!("North half is not free. Row is on Field 1, 10:00 to 11:00 on {day}."));
    let by = &no["blocked_by"];
    assert_eq!((&by["kind"], &by["id"], &by["space_id"], &by["space"]), (&json!("session"), &whole["id"], &json!(f.whole), &json!("Field 1")));
    assert_eq!((&by["name"], &by["starts_local"], &by["minutes"]), (&json!("Row"), &json!(at(3, "10:00")), &json!(60)));

    // The other way round, and between two ways of dividing it.
    f.books(&f.halves[0], "12:00").await;
    f.cannot(&f.whole, "12:30").await;
    f.cannot(&f.thirds[1], "12:00").await;
    f.cannot(&f.thirds[0], "12:00").await;
    // What does not touch it is free, as is the time right after.
    f.books(&f.halves[1], "12:00").await;
    f.books(&f.halves[0], "13:00").await;
    f.books(&f.thirds[2], "13:00").await;
    f.books(&f.t.room, "12:00").await;
    // Keeping it free counts the same.
    let hold = |space: &str, clock: &str| json!({ "space_id": space, "kind": "upkeep", "title": "Mowing", "starts_local": at(3, clock), "minutes": 60 });
    f.t.made("/v1/schedule/holds", hold(&f.whole, "15:00")).await;
    let no = f.cannot(&f.thirds[2], "15:00").await;
    assert_eq!((&no["blocked_by"]["kind"], &no["blocked_by"]["name"]), (&json!("hold"), &json!("Mowing")));
    f.t.refused("/v1/schedule/holds", hold(&f.halves[1], "12:30"), 409).await;
    // What is in the space itself is said as it always was.
    let own = f.cannot(&f.whole, "10:00").await;
    assert_eq!(own["detail"], format!("Field 1 is taken by Row, 10:00 to 11:00 on {day}."));

    // Moving is checked, and cancelling the whole frees every part.
    let session = format!("/v1/schedule/sessions/{}", id(&whole));
    assert_eq!(f.t.change("PATCH", &session, &whole["version"], json!({ "starts_local": at(3, "12:15") })).await.status, 409);
    f.t.made(&format!("{session}/cancel"), json!({ "reason": "Rain" })).await;
    f.books(&f.halves[0], "10:00").await;
    f.books(&f.halves[1], "10:00").await;
    assert_eq!(f.overlaps().await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_itself_refuses_a_part_of_what_is_taken(pool: PgPool) {
    let f = Field::new(pool).await;
    let role = "DO $$ BEGIN CREATE ROLE harbor_app NOLOGIN; EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL; END $$;
        GRANT USAGE ON SCHEMA bookings, platform TO harbor_app; GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA bookings, platform TO harbor_app";
    sqlx::raw_sql(role).execute(&f.t.app.pool).await.unwrap();
    // The program from before an update writes these rows, and knows nothing of the parts.
    let before = async |space: &str, clock: &str| {
        let mut tx = f.t.app.pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE harbor_app").execute(&mut *tx).await.unwrap();
        let sql = "INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at) SELECT gen_random_uuid(), $1::uuid, 'upkeep', 'x', at, at + interval '1 hour' FROM (SELECT $2::timestamp AT TIME ZONE 'America/New_York') t (at)";
        let done = sqlx::query(sql).bind(space).bind(at(3, clock)).execute(&mut *tx).await;
        if done.is_ok() {
            tx.commit().await.unwrap();
        }
        done.map(drop).map_err(|e| e.as_database_error().and_then(|d| d.constraint()).unwrap_or("something else").to_string())
    };
    assert_eq!(before(&f.whole, "10:00").await, Ok(()));
    assert_eq!(before(&f.halves[0], "10:30").await, Err("space_in_one_use".into()));
    assert_eq!(before(&f.halves[0], "11:00").await, Ok(()));
    assert_eq!(before(&f.whole, "11:30").await, Err("space_in_one_use".into()));
    assert_eq!(before(&f.halves[1], "11:00").await, Ok(()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_at_once_get_the_whole_or_its_parts_and_never_both(pool: PgPool) {
    let f = Field::new(pool).await;
    let all = [&f.whole, &f.halves[0], &f.halves[1], &f.thirds[0], &f.thirds[1], &f.thirds[2]];
    let tries = futures_util::future::join_all((0..36).map(|n| f.t.post("/v1/schedule/sessions", f.class(all[n % 6], "18:00")))).await;
    assert!(tries.iter().all(|r| r.status == 201 || r.status == 409), "{:?}", tries.iter().map(|r| r.status).collect::<Vec<_>>());
    assert!(tries.iter().any(|r| r.status == 201));
    assert_eq!(f.overlaps().await, 0);
}

/// Dividing and booking at the same moment, each on a connection of its own and past every check in the program.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_booking_made_while_the_floor_is_divided_is_seen(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    let (whole, half) = (t.space("Field 1").await, t.space("North half").await);
    let divided = format!("SELECT spaces.divide('{whole}', 1, 2, '[{{\"space_id\": \"{half}\", \"cells\": [1]}}]')");
    let hold = |space: &str, clock: &str| {
        format!(
            "INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at) VALUES (gen_random_uuid(), '{space}', 'upkeep', 'x', '{0}', '{0}'::timestamptz + interval '1 hour')",
            at(3, clock)
        )
    };
    let moved =
        format!("UPDATE bookings.space_hold SET starts_at = '{0}', ends_at = '{0}'::timestamptz + interval '1 hour' WHERE space_id = '{half}'", at(3, "10:00"));
    t.sql(&hold(&half, "20:00")).await.unwrap();

    // The floor is divided and the whole is taken in one transaction. Meanwhile somebody moves the half onto it.
    let mut first = pool.begin().await.unwrap();
    sqlx::query(AssertSqlSafe(divided)).execute(&mut *first).await.unwrap();
    sqlx::query(AssertSqlSafe(hold(&whole, "10:00"))).execute(&mut *first).await.unwrap();
    let second = tokio::spawn({
        let pool = pool.clone();
        async move { sqlx::query(AssertSqlSafe(moved)).execute(&pool).await.map(drop).map_err(|e| e.to_string()) }
    });
    let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock')";
    while !sqlx::query_scalar::<_, bool>(waits).fetch_one(&pool).await.unwrap() {
        assert!(!second.is_finished(), "it did not wait");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    first.commit().await.unwrap();
    let refused = second.await.unwrap().unwrap_err();
    assert!(refused.contains("space_in_one_use"), "{refused}");
    assert_eq!(t.number("SELECT count(*) FROM spaces.piece_use").await, 2, "the one piece they share, for each of them");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_division_that_two_bookings_forbid_changes_nothing(pool: PgPool) {
    let t = Town::new(pool).await;
    let (whole, left) = (t.space("Rink").await, t.space("Rink left").await);
    let book = async |space: &str, clock: &str| t.add(&at(3, clock), json!({ "space_id": space })).await;
    book(&whole, "10:00").await;
    let in_the_way = book(&left, "10:30").await;
    let ask = |dry: bool| json!({ "rows": 1, "across": 2, "parts": [kept(&left, &[1]), part("Rink right", &[2])], "dry_run": dry });
    let look = divide(&t, &whole, ask(true)).await;
    assert_eq!((look.status.as_u16(), &look.body["in_the_way_count"]), (200, &json!(1)), "{}", look.body);
    let met = &look.body["in_the_way"][0];
    assert_eq!((&met["one"]["space"], &met["other"]["space"], &met["other"]["id"]), (&json!("Rink"), &json!("Rink left"), &in_the_way["id"]));
    let no = divide(&t, &whole, ask(false)).await;
    assert_eq!(
        (no.status.as_u16(), &no.body["detail"]),
        (409, &json!("Row on Rink and Row on Rink left are at the same time. Move or cancel one of them first."))
    );
    assert_eq!(one(&t, &whole).await["rows"], Value::Null);
    assert!(spaces(&t).await.as_array().unwrap().iter().all(|s| s["name"] != "Rink right"), "the new part is not left behind");

    // Without it the same division works, a look at it saves nothing, and what is booked is kept apart from then on.
    t.made(&format!("/v1/schedule/sessions/{}/cancel", id(&in_the_way)), json!({ "reason": "Ice" })).await;
    assert_eq!(divide(&t, &whole, ask(true)).await.body["spaces"].as_array().unwrap().len(), 3);
    assert_eq!(one(&t, &whole).await["rows"], Value::Null);
    let done = divide(&t, &whole, ask(false)).await;
    assert_eq!(done.status, 200, "{}", done.body);
    t.refused("/v1/schedule/sessions", t.session(&at(3, "10:30"), json!({ "space_id": left })), 409).await;
    let s = one(&t, &whole).await;
    assert_eq!((&s["rows"], &s["across"], s["touches"].as_array().unwrap().len()), (&json!(1), &json!(2), 2));
    let part = one(&t, &left).await;
    assert_eq!((&part["floor_id"], &part["cells"], &part["touches"]), (&json!(whole), &json!([1]), &json!([whole])));
    assert_eq!(t.events("space.updated").await.len(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_floor_is_divided_differently_and_made_one_again(pool: PgPool) {
    let f = Field::new(pool).await;
    let (t, whole) = (&f.t, &f.whole);
    f.books(&f.thirds[0], "10:00").await;
    f.books(whole, "15:00").await;
    let halves = json!([kept(&f.halves[0], &[1]), kept(&f.halves[1], &[2])]);
    let with = |more: Value| {
        let mut body = json!({ "rows": 2, "across": 1, "parts": halves });
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    };
    let said = |r: Reply| (r.status.as_u16(), r.body["detail"].as_str().unwrap_or_default().to_string());
    // Every part that goes has to be spoken for, and one with bookings is not closed.
    assert_eq!(said(divide(t, whole, with(json!({}))).await), (422, "Say what becomes of Third A: close it, or keep it as a space of its own.".into()));
    let r = divide(t, whole, with(json!({ "close": f.thirds }))).await;
    assert_eq!(r.body["blocked_by"]["space"], "Third A");
    assert_eq!(said(r), (409, format!("Third A has 1 booking ahead. The first is Row on {}. Move or cancel them first.", at(3, "10:00").replace('T', " at "))));
    let r = divide(t, whole, with(json!({ "close": f.thirds[1..], "let_go": [f.thirds[0]] }))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (own, closed) = (one(t, &f.thirds[0]).await, one(t, &f.thirds[1]).await);
    assert_eq!((&own["state"], &own["floor_id"], &own["touches"]), (&json!("open"), &Value::Null, &json!([])));
    assert_eq!((&closed["state"], &closed["floor_id"]), (&json!("closed"), &Value::Null));
    f.books(whole, "10:00").await;
    f.cannot(&f.halves[1], "15:00").await;
    // One space again: what was kept apart is not any more, and the space itself still holds one thing at a time.
    let r = divide(t, whole, json!({ "rows": 1, "across": 1, "parts": [], "let_go": f.halves })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    f.books(&f.halves[1], "15:00").await;
    f.cannot(whole, "15:00").await;
    assert_eq!(t.number("SELECT (SELECT count(*) FROM spaces.piece_use) + (SELECT count(*) FROM spaces.piece) + (SELECT count(*) FROM spaces.floor)").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_picture_that_makes_no_sense_is_refused(pool: PgPool) {
    let f = Field::new(pool).await;
    let (t, room) = (&f.t, &f.t.room);
    let there = id(&t.made("/v1/spaces", json!({ "club_id": t.other, "kind": "studio", "name": "Studio 1" })).await);
    let of = |parts: Value| json!({ "rows": 1, "across": 2, "parts": parts });
    for (space, body, why) in [
        (room, of(json!([part("Left", &[3])])), "Give every part at least one square of the picture."),
        (room, of(json!([part("Left", &[])])), "Give every part at least one square of the picture."),
        (room, of(json!([kept(&there, &[1])])), "Choose spaces of the same club as parts."),
        (room, of(json!([kept(room, &[1])])), "Choose spaces of the same club as parts."),
        (room, of(json!([kept(&t.second_room, &[1]), kept(&t.second_room, &[2])])), "A space is in this list twice."),
        (room, of(json!([kept(&f.halves[0], &[1])])), "A part is a space of the same club. It belongs to one floor and has no parts of its own."),
        (room, of(json!([kept(&f.whole, &[1])])), "A part is a space of the same club. It belongs to one floor and has no parts of its own."),
        (&f.halves[0], of(json!([part("Quarter", &[1])])), "North half is a part itself. Divide the whole instead."),
    ] {
        let r = divide(t, space, body).await;
        assert_eq!((r.status.as_u16(), r.body["detail"].as_str().unwrap()), (422, why));
    }
    let old = t.change("PUT", &format!("/v1/spaces/{room}/parts"), &json!(99), of(json!([]))).await;
    assert_eq!(old.status, 412);
}

/// The name of a rental can be the name of a person.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_who_may_read_the_schedule_hears_what_is_in_the_way(pool: PgPool) {
    let f = Field::new(pool).await;
    let hold = |space: &str, title: &str| json!({ "space_id": space, "kind": "rental", "title": title, "starts_local": at(3, "18:00"), "minutes": 60 });
    f.t.made("/v1/schedule/holds", hold(&f.whole, "Birthday, June Harrow")).await;
    let ask = async |who: &Client, space: &str| {
        let r = who.send("POST", "/v1/schedule/sessions", Some(f.class(space, "18:00"))).await;
        assert_eq!(r.status, 409, "{}", r.body);
        r.body
    };
    let blind = with_key(&f.t.app, &["schedule.write"]).await;
    for space in [&f.whole, &f.halves[0]] {
        let no = ask(&blind, space).await;
        assert!(!no.to_string().contains("June") && no.get("blocked_by").is_none(), "{no}");
        assert!(no["detail"].as_str().unwrap().ends_with("is not free then. Choose another time or room."), "{no}");
    }
    let no = ask(&f.t.staff, &f.halves[0]).await;
    assert_eq!(no["blocked_by"]["name"], "a rental", "{no}");
    assert!(!no.to_string().contains("June"), "{no}");
    // Reading the schedule of another club is not enough.
    // Whoever comes first is the administrator, and may see everything.
    common::Browser::staff(&f.t.app, "first@example.com", &[]).await;
    sqlx::raw_sql("INSERT INTO platform.role (id, name, permissions) VALUES (gen_random_uuid(), 'Writes', '{schedule.write}'), (gen_random_uuid(), 'Reads', '{schedule.read}')")
        .execute(&f.t.app.pool)
        .await
        .unwrap();
    let both = common::Browser::staff(&f.t.app, "lena@example.com", &[("Writes", Some(vec![f.t.club])), ("Reads", Some(vec![f.t.other]))]).await;
    let no = both.send("POST", "/v1/schedule/sessions", None, Some(f.class(&f.halves[0], "18:00"))).await;
    assert_eq!((no.status.as_u16(), no.body.get("blocked_by")), (409, None), "{}", no.body);
    assert!(!no.body.to_string().contains("June"), "{}", no.body);
    // Dividing says what is booked, so it asks for both.
    let version = one(&f.t, &f.whole).await["version"].to_string();
    let r = blind
        .with("if-match", &format!("\"{version}\""))
        .send("PUT", &format!("/v1/spaces/{}/parts", f.whole), Some(json!({ "rows": 1, "across": 1, "parts": [] })))
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_but_the_program_divides_a_floor(pool: PgPool) {
    let f = Field::new(pool).await;
    let reader = format!("reader_{}", Uuid::now_v7().simple());
    let mut tx = f.t.app.pool.begin().await.unwrap();
    let begin = format!(
        "CREATE ROLE {reader}; GRANT USAGE ON SCHEMA spaces, bookings TO {reader}; GRANT SELECT ON ALL TABLES IN SCHEMA spaces, bookings TO {reader}; SET LOCAL ROLE {reader}"
    );
    sqlx::raw_sql(AssertSqlSafe(begin)).execute(&mut *tx).await.unwrap();
    for sql in [
        format!("SELECT spaces.divide('{}', 1, 1, '[]')", f.whole),
        "CREATE TEMP TABLE t (); CREATE TRIGGER t AFTER INSERT ON t FOR EACH ROW EXECUTE FUNCTION spaces.use_fills()".into(),
        "DELETE FROM spaces.piece_use".into(),
        "INSERT INTO spaces.piece SELECT * FROM spaces.piece".into(),
    ] {
        sqlx::query("SAVEPOINT one").execute(&mut *tx).await.unwrap();
        let no = sqlx::raw_sql(AssertSqlSafe(sql.clone())).execute(&mut *tx).await.unwrap_err().to_string();
        assert!(no.contains("permission denied"), "{sql}: {no}");
        sqlx::query("ROLLBACK TO one").execute(&mut *tx).await.unwrap();
    }
    // What the transaction made goes with it, the role as well.
}

/// A copy has the same pieces. A floor divided in it takes nothing away from another.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copy_keeps_every_floor_apart(pool: PgPool) {
    let f = Field::new(pool.clone()).await;
    f.books(&f.whole, "10:00").await;
    let name = format!("harbor_copy_{}", Uuid::now_v7().simple());
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}"))).execute(&pool).await.unwrap();
    let beside = sqlx::postgres::PgPoolOptions::new().max_connections(5).connect_with(pool.connect_options().as_ref().clone().database(&name)).await.unwrap();
    harbor::db::MIGRATIONS.run(&beside).await.unwrap();
    let mut tx = beside.begin().await.unwrap();
    copy::across(&pool, &mut tx, None).await.unwrap();
    tx.commit().await.unwrap();

    let there = Field { t: Town { app: common::app(beside.clone()), staff: Client::new(&common::app(beside.clone())), ..f.t }, ..f };
    let there = Field { t: Town { staff: with_key(&there.t.app, &["schedule.read", "schedule.write"]).await, ..there.t }, ..there };
    let (room, left) = (there.t.room.clone(), there.t.second_room.clone());
    let r = divide(&there.t, &room, json!({ "rows": 1, "across": 2, "parts": [kept(&left, &[1]), part("Right", &[2])] })).await;
    let floors = there.t.number("SELECT count(DISTINCT floor_id) FROM spaces.piece").await;
    there.cannot(&there.halves[1], "10:00").await;
    there.books(&there.halves[1], "12:00").await;
    there.cannot(&there.whole, "12:00").await;
    there.books(&room, "12:00").await;
    there.cannot(&left, "12:00").await;
    let overlaps = there.overlaps().await;
    drop(there);
    beside.close().await;
    sqlx::query(AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)"))).execute(&pool).await.unwrap();
    assert_eq!((r.status.as_u16(), floors, overlaps), (200, 2, 0), "{}", r.body);
}

/// One class on the whole is one class, in the schedule and in the reports.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_on_the_whole_is_counted_once(pool: PgPool) {
    let f = Field::new(pool).await;
    f.books(&f.whole, "10:00").await;
    f.t.made("/v1/schedule/sessions", f.t.session(&at(3, "12:00"), json!({ "space_id": f.whole, "publish": false }))).await;
    let day = &at(3, "10:00")[..10];
    let read = f.t.get(&format!("/v1/schedule?club_id={}&from={}&to={day}", f.t.club, today())).await;
    assert_eq!((read["sessions"].as_array().unwrap().len(), &read["sessions"][0]["space"]), (2, &json!("Field 1")));
    assert_eq!((&read["holds"], &read["planned"]), (&json!([]), &json!(1)));
}
