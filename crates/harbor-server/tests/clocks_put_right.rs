//! A class planned for six stays at six when the rules of its time zone change, and a person sees what was moved.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use common::{Browser, with_person};
use harbor::app::Job;
use harbor::db::migrate;
use harbor::schedule::outside::{self, OutsideBooking, Ref};
use harbor::schedule::sessions::Make;
use harbor::schedule::{By, time};
use harbor_core::zone;
use serde_json::{Value, json};
use sqlx::{Acquire, PgConnection, PgPool};
use town::{Town, at, id};

/// Everything saved for later, as the clock of its club shows it.
async fn shown(t: &Town) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT x.what, platform.local(x.at, c.zone_moments, c.zone_offsets)::text FROM (
           SELECT 'class ' || id AS what, club_id, starts_at AS at FROM bookings.session UNION ALL SELECT 'end ' || id, club_id, ends_at FROM bookings.session
           UNION ALL SELECT 'hold ' || h.id, s.club_id, h.starts_at FROM bookings.space_hold h JOIN bookings.space s ON s.id = h.space_id
           UNION ALL SELECT 'rental ' || r.id, s.club_id, r.starts_at FROM bookings.rental_request r JOIN bookings.space s ON s.id = r.space_id
           UNION ALL SELECT 'away ' || id, $1, starts_at FROM bookings.instructor_away UNION ALL SELECT 'back ' || id, $1, ends_at FROM bookings.instructor_away
           UNION ALL SELECT 'season ' || id, club_id, everyone_opens_at FROM bookings.season) x
         JOIN platform.club c ON c.id = x.club_id ORDER BY 1",
    )
    .bind(t.club)
    .fetch_all(&t.app.pool)
    .await
    .unwrap()
}

/// As if all of New York had been planned by a release that thought its clock an hour ahead of what it is.
async fn by_older_rules(t: &Town) {
    t.sql(
        "INSERT INTO platform.zone_known SELECT name, '2000a', moments, ARRAY(SELECT o + 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n) FROM platform.zone WHERE name = 'America/New_York';
         SELECT set_config('harbor.clock', '2000a', false);
         DO $$ DECLARE one record; BEGIN
           FOR one IN SELECT s.id FROM bookings.session s JOIN platform.club c ON c.id = s.club_id WHERE c.time_zone = 'America/New_York' AND s.starts_at > now() ORDER BY s.starts_at LOOP
             UPDATE bookings.session SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour' WHERE id = one.id;
           END LOOP;
         END $$;
         UPDATE bookings.space_hold SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour';
         UPDATE rentals.date SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour';
         UPDATE bookings.rental_request SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour';
         UPDATE bookings.instructor_away SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour';
         UPDATE bookings.season SET everyone_opens_at = everyone_opens_at - interval '1 hour';
         SELECT set_config('harbor.clock', '', false);",
    )
    .await
    .unwrap();
}

/// A class in Vancouver, as a program saves it whose rules are these. One from before the marks says nothing.
fn plan(t: &Town, club: uuid::Uuid, name: &str, at: &str, rules: &str) -> String {
    format!(
        "SELECT set_config('harbor.clock', '{rules}', false);
         INSERT INTO bookings.session (id, activity_id, club_id, title, starts_at, ends_at, on_date, capacity) VALUES (gen_random_uuid(), '{}', '{club}', '{name}', '{at}', '{at}'::timestamptz + interval '1 hour', '2030-01-15', 5);
         SELECT set_config('harbor.clock', '', false);",
        t.class
    )
}

/// The name, the hour on the clock of its club and the version of every class.
async fn hours(t: &Town) -> Vec<(String, String, i32)> {
    sqlx::query_as(
        "SELECT s.title, to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD HH24:MI'), s.version
         FROM bookings.session s JOIN platform.club c ON c.id = s.club_id ORDER BY 1",
    )
    .fetch_all(&t.app.pool)
    .await
    .unwrap()
}

async fn list(t: &Town) -> Value {
    let r = with_person(&t.app, &["settings.manage"]).await.get("/v1/updates/clocks").await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn everything_planned_stays_at_its_hour(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    // Three in a row in one room with one coach: none can move before the next has.
    let coach = json!([{ "instructor_id": t.coaches[0] }]);
    let mut classes = Vec::new();
    for clock in ["17:00", "18:00", "19:00"] {
        classes.push(t.add(&at(9, clock), json!({ "space_id": t.room, "staff": coach })).await);
    }
    let elsewhere = t.add(&at(9, "18:00"), json!({ "club_id": t.other })).await;
    let member = t.members(1).await[0];
    t.made("/v1/bookings", json!({ "session_id": id(&classes[1]), "person_id": member })).await;
    t.made("/v1/schedule/holds", json!({ "space_id": t.second_room, "kind": "upkeep", "title": "New floor", "starts_local": at(10, "08:00"), "minutes": 600 }))
        .await;
    let asked = t
        .made("/v1/rentals", json!({ "space_id": t.second_room, "person_id": member, "purpose": "A party", "starts_local": at(12, "15:00"), "minutes": 120 }))
        .await;
    t.made(&format!("/v1/rentals/{}/answer", id(&asked)), json!({ "state": "approved" })).await;
    t.made(
        "/v1/rentals",
        json!({ "space_id": t.second_room, "person_id": member, "purpose": "A second party", "starts_local": at(13, "15:00"), "minutes": 120 }),
    )
    .await;
    t.made(&format!("/v1/instructors/{}/away", t.coaches[1]), json!({ "first_day": &at(20, "")[..10], "last_day": &at(21, "")[..10] })).await;
    let season = json!({ "club_id": t.club, "kind": "term", "name": "Spring", "starts_on": &at(30, "")[..10], "ends_on": &at(90, "")[..10] });
    t.made("/v1/seasons", season).await;
    t.sql(&format!(
        "UPDATE bookings.season SET everyone_opens_at = platform.moment('{}', c.zone_moments, c.zone_offsets) FROM platform.club c WHERE c.id = club_id",
        at(15, "09:00")
    ))
    .await
    .unwrap();
    let over = t.add(&at(2, "12:00"), json!({})).await;
    t.went_by(&over).await;
    let past = t.read(&over).await["starts_at"].clone();

    let before = shown(&t).await;
    by_older_rules(&t).await;
    // Listed and not moved yet, as while the regular work is at it: a person sees where, and how many.
    t.sql("SELECT platform.list_clocks((SELECT max(release) FROM platform.zone_known))").await.unwrap();
    let waits = list(&t).await["waiting"].clone();
    assert_eq!((waits.as_array().unwrap().len(), &waits[0]["club_id"], &waits[0]["left"]), (1, &json!(t.club), &json!(8)), "{waits}");
    let span = |club: uuid::Uuid| format!("/v1/schedule?club_id={club}&from={0}&to={0}", &at(9, "")[..10]);
    assert_eq!((&t.get(&span(t.club)).await["clocks_waiting"], &t.get(&span(t.other)).await["clocks_waiting"]), (&json!(3), &json!(0)));
    let changed = t.events("session.changed").await.len();
    migrate(&pool).await.unwrap();
    assert_eq!(shown(&t).await, before);
    assert_eq!((&list(&t).await["waiting"], &t.get(&span(t.club)).await["clocks_waiting"]), (&json!([]), &json!(0)));

    assert_eq!(t.read(&over).await["starts_at"], past, "what has begun is never moved");
    assert_eq!(t.read(&elsewhere).await["version"], elsewhere["version"], "the other club has another clock");
    let booked = t.read(&classes[1]).await;
    assert_eq!((booked["taken"].as_i64(), booked["starts_local"].as_str()), (Some(1), Some(at(9, "18:00").as_str())));
    assert_eq!(t.events("session.changed").await.len(), changed + 3);
    assert!(t.events("booking.session_changed").await.is_empty(), "nobody booked is told, since their hour is the same");

    // Three classes, the closure, the approved request with its time, the one still asked, the absence and the season.
    let told = list(&t).await;
    assert_eq!((told["moved"].as_i64(), told["stay"].as_i64(), told["items"].as_array().unwrap().len()), (Some(8), Some(0), 8), "{told}");
    let class = told["items"].as_array().unwrap().iter().find(|i| i["record_id"] == classes[1]["id"]).unwrap();
    assert_eq!((class["at_local"].as_str(), class["without_local"].as_str()), (Some(at(9, "18:00").as_str()), Some(at(9, "17:00").as_str())));
    assert_eq!(t.number("SELECT count(*) FROM platform.audit_log WHERE action = 'clock.put_right'").await, 1);

    migrate(&pool).await.unwrap();
    assert_eq!((shown(&t).await, list(&t).await), (before, told), "a second start changes nothing");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_coach_who_is_elsewhere_then_comes_off_and_the_class_keeps_its_hour(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    let ines = json!([{ "instructor_id": t.coaches[2] }]);
    // Two in a row: were the second to stay where it is, the first could not go to its hour either.
    let first = t.add(&at(9, "17:00"), json!({ "space_id": t.room, "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    let class = t.add(&at(9, "18:00"), json!({ "space_id": t.room, "staff": ines })).await;
    by_older_rules(&t).await;
    // Half past four in Denver is half past six in New York.
    let there = t.add(&at(9, "16:30"), json!({ "club_id": t.other, "staff": ines })).await;
    let coach = there["staff"][0]["name"].clone();
    migrate(&pool).await.unwrap();

    let (first, now) = (t.read(&first).await, t.read(&class).await);
    assert_eq!((first["starts_local"].as_str(), now["starts_local"].as_str()), (Some(at(9, "17:00").as_str()), Some(at(9, "18:00").as_str())));
    assert_eq!((first["staff"].as_array().unwrap().len(), &now["staff"]), (1, &json!([])));
    let told = list(&t).await;
    assert_eq!((told["moved"].as_i64(), told["stay"].as_i64()), (Some(2), Some(0)));
    assert_eq!((&told["items"][0]["record_id"], &told["items"][0]["needs_coach"]), (&class["id"], &json!(true)));
    let other = json!({ "id": there["id"], "name": there["name"], "club": "Tidewater Foundry", "starts_local": at(9, "16:30") });
    assert_eq!((&told["items"][0]["coach"], &told["items"][0]["other"]), (&coach, &other));
    let day = &at(9, "")[..10];
    let open = format!("/v1/schedule/uncovered?club_id={}&from={day}&to={day}", t.club);
    let row = t.get(&open).await["classes"][0].clone();
    assert_eq!((&row["session_id"], &row["came_off"]), (&class["id"], &json!({ "coach": coach, "other": other })), "{row}");
    // Somebody who only looks after the first club hears where the coach is, and not what they teach there.
    let here = Browser::staff(&t.app, "one.club@example.com", &[("Club manager", Some(vec![t.club]))]).await;
    let (row, all) = (here.get(&open).await, here.get("/v1/updates/clocks").await);
    assert_eq!((row.status, all.status), (axum::http::StatusCode::OK, axum::http::StatusCode::FORBIDDEN), "{} {}", row.body, all.body);
    assert_eq!(row.body["classes"][0]["came_off"]["other"], json!({ "id": null, "name": null, "club": "Tidewater Foundry", "starts_local": at(9, "16:30") }));

    let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&class)), &now["version"], json!({ "staff": [{ "instructor_id": t.coaches[1] }] })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(list(&t).await["items"].as_array().unwrap().iter().all(|i| i["needs_coach"] == false));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_whose_room_is_taken_then_stays_and_is_listed_until_a_person_moves_it(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    let class = t.add(&at(9, "18:00"), json!({ "space_id": t.room })).await;
    let later = t.add(&at(9, "20:00"), json!({ "space_id": t.second_room })).await;
    by_older_rules(&t).await;
    // A closure that another system runs, which says itself when it is.
    let copied = format!(
        "INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), '{}', 'classes', 'there');
         INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at) SELECT gen_random_uuid(), space_id, 'upkeep', 'New floor', ends_at, ends_at + interval '1 hour' FROM bookings.session WHERE id = '{}';
         INSERT INTO bookings.external_ref (kind, system, value, record_id) SELECT 'hold', 'before', 'H-1', id FROM bookings.space_hold;",
        t.club,
        id(&class)
    );
    t.sql(&copied).await.unwrap();
    let was = t.read(&class).await;
    migrate(&pool).await.unwrap();

    let now = t.read(&class).await;
    assert_eq!((&now["starts_at"], &now["version"]), (&was["starts_at"], &was["version"]));
    assert_eq!(t.read(&later).await["starts_local"], at(9, "20:00"), "the others are moved all the same");
    let told = list(&t).await;
    assert_eq!((told["moved"].as_i64(), told["stay"].as_i64()), (Some(1), Some(1)));
    let first = &told["items"][0];
    assert_eq!((&first["record_id"], first["stays"].as_bool()), (&class["id"], Some(true)));
    assert_eq!((first["at_local"].as_str(), first["without_local"].as_str()), (Some(at(9, "18:00").as_str()), Some(at(9, "17:00").as_str())));
    assert_eq!((&first["other"]["name"], &first["other"]["starts_local"]), (&json!("New floor"), &json!(at(9, "18:00"))));
    migrate(&pool).await.unwrap();
    assert_eq!(t.read(&class).await["version"], was["version"], "it is moved by a person now, and by no later start");

    // The other system calls it off.
    let off = format!(
        "SELECT set_config('harbor.follows', 'on', true); UPDATE bookings.session SET state = 'cancelled', cancel_reason = 'No room' WHERE id = '{}'",
        id(&class)
    );
    t.sql(&off).await.unwrap();
    assert_eq!(list(&t).await["stay"], 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_stays_as_well_when_only_a_part_of_its_room_is_taken_then(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    t.sql(&format!("SELECT spaces.divide('{}', 1, 2, '[{{\"space_id\": \"{}\", \"cells\": [1]}}]')", t.room, t.second_room)).await.unwrap();
    let class = t.add(&at(9, "18:00"), json!({ "space_id": t.room })).await;
    by_older_rules(&t).await;
    let copied = format!(
        "INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), '{}', 'classes', 'there');
         INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at) SELECT gen_random_uuid(), '{}', 'upkeep', 'New floor', ends_at, ends_at + interval '1 hour' FROM bookings.session WHERE id = '{}';
         INSERT INTO bookings.external_ref (kind, system, value, record_id) SELECT 'hold', 'before', 'H-1', id FROM bookings.space_hold;",
        t.club,
        t.second_room,
        id(&class)
    );
    t.sql(&copied).await.unwrap();
    migrate(&pool).await.unwrap();
    assert_eq!(t.read(&class).await["starts_local"], at(9, "17:00"));
    let first = &list(&t).await["items"][0];
    assert_eq!((&first["record_id"], first["stays"].as_bool(), &first["other"]["name"]), (&class["id"], Some(true), &json!("New floor")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_stays_when_its_room_could_not_be_set_up_then(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    let class = t.add(&at(9, "18:00"), json!({ "space_id": t.room, "setup_minutes": 30 })).await;
    // Planned by a release that thought the clock an hour behind, so it is to go back to where another system has a closure until six.
    let planned = format!(
        "INSERT INTO platform.zone_known SELECT name, '2000a', moments, ARRAY(SELECT o - 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n) FROM platform.zone WHERE name = 'America/New_York';
         SELECT set_config('harbor.clock', '2000a', false);
         UPDATE bookings.session SET starts_at = starts_at + interval '1 hour', ends_at = ends_at + interval '1 hour' WHERE id = '{0}';
         SELECT set_config('harbor.clock', '', false);
         INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), '{1}', 'classes', 'there');
         INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at)
           SELECT gen_random_uuid(), space_id, 'upkeep', 'New floor', starts_at - interval '2 hours', starts_at - interval '1 hour' FROM bookings.session WHERE id = '{0}';
         INSERT INTO bookings.external_ref (kind, system, value, record_id) SELECT 'hold', 'before', 'H-1', id FROM bookings.space_hold;",
        id(&class),
        t.club
    );
    t.sql(&planned).await.unwrap();
    migrate(&pool).await.unwrap();
    assert_eq!(t.read(&class).await["starts_local"], at(9, "19:00"));
    let first = &list(&t).await["items"][0];
    assert_eq!((&first["record_id"], first["stays"].as_bool(), &first["other"]["name"]), (&class["id"], Some(true), &json!("New floor")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_start_puts_right_what_the_releases_before_planned(pool: PgPool) {
    // Planned by a release that still knew winter hours in Vancouver. No release has brought its rules yet.
    let t = Town::new(pool.clone()).await;
    t.sql("UPDATE platform.club SET time_zone = 'America/Vancouver' WHERE name = 'Tidewater Foundry'").await.unwrap();
    let all = [
        plan(&t, t.other, "Winter", "2030-01-16T02:00:00Z", ""),
        plan(&t, t.other, "Copied", "2030-01-16T04:00:00Z", ""),
        plan(&t, t.other, "Called off", "2030-01-16T06:00:00Z", ""),
        plan(&t, t.club, "New York", "2030-01-15T23:00:00Z", ""),
        "UPDATE bookings.session SET state = 'cancelled', cancel_reason = 'Snow' WHERE title = 'Called off';
         INSERT INTO bookings.external_ref (kind, system, value, record_id) SELECT 'session', 'before', 'C-1', id FROM bookings.session WHERE title = 'Copied';"
            .into(),
        format!("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), '{}', 'classes', 'there');", t.other),
    ];
    t.sql(&all.concat()).await.unwrap();
    let copied = || sqlx::query_scalar::<_, Value>("SELECT to_jsonb(s) - 'clock_release' FROM bookings.session s WHERE title = 'Copied'").fetch_one(&pool);
    let as_told = copied().await.unwrap();
    migrate(&pool).await.unwrap();
    assert_eq!(copied().await.unwrap(), as_told, "only the mark of a copied one is new");
    let sent: Vec<String> =
        sqlx::query_scalar("SELECT s.title FROM platform.outbox_event e JOIN bookings.session s ON s.id = e.subject_id WHERE e.type LIKE 'session.%'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(sent, ["Winter"], "nothing about a copied one is sent out");
    // Its own system says when a copied one is, and a class that is called off is not planned any more.
    let is = [("Called off", "2030-01-15 23:00", 1), ("Copied", "2030-01-15 21:00", 1), ("New York", "2030-01-15 18:00", 1), ("Winter", "2030-01-15 18:00", 2)];
    assert_eq!(hours(&t).await, is.map(|(name, at, version)| (name.to_string(), at.to_string(), version)));
    let told = list(&t).await;
    assert_eq!(
        (told["moved"].as_i64(), told["items"][0]["name"].as_str(), told["items"][0]["at_local"].as_str()),
        (Some(1), Some("Winter"), Some("2030-01-15T18:00"))
    );
}

/// Another system runs all of the first club.
async fn run_there(t: &Town) {
    for area in ["classes", "memberships", "payments"] {
        t.sql(&format!("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), '{}', '{area}', 'there')", t.club)).await.unwrap();
    }
}

/// With what the database refuses this, or nothing. The transaction goes on after it.
async fn refusal(tx: &mut PgConnection, sql: &str) -> Option<String> {
    let mut one = tx.begin().await.unwrap();
    let r = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&mut *one).await;
    one.rollback().await.unwrap();
    r.err().map(|e| e.as_database_error().unwrap().code().unwrap().to_string())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_classes_are_let_through_where_another_system_runs_the_club(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    t.add(&at(9, "18:00"), json!({})).await;
    t.members(1).await;
    run_there(&t).await;
    let class = "UPDATE bookings.session SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour'";
    let others = [
        ("INSERT INTO bookings.session SELECT (jsonb_populate_record(s, jsonb_build_object('id', gen_random_uuid()))).* FROM bookings.session s", "HB012"),
        ("INSERT INTO bookings.booking (id, session_id) SELECT gen_random_uuid(), id FROM bookings.session", "HB012"),
        ("UPDATE memberships.membership SET version = version", "HB012"),
        ("UPDATE memberships.membership_person SET starts_on = starts_on", "HB012"),
        ("INSERT INTO billing.opening_balance (id, account_id) SELECT gen_random_uuid(), id FROM billing.account", "HB012"),
        ("INSERT INTO billing.payment (id, club_id, account_id, how) SELECT gen_random_uuid(), club_id, id, 'card' FROM billing.account", "HB014"),
    ];
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(refusal(&mut tx, class).await.as_deref(), Some("HB012"));
    sqlx::query("SELECT set_config('harbor.puts_right', 'on', true)").execute(&mut *tx).await.unwrap();
    assert_eq!(refusal(&mut tx, class).await, None);
    for (sql, code) in others {
        assert_eq!(refusal(&mut tx, sql).await.as_deref(), Some(code), "{sql}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn once_the_work_is_done_another_systems_classes_are_guarded_again(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    let blocked = t.add(&at(9, "18:00"), json!({ "space_id": t.room })).await;
    let busy = t.add(&at(10, "18:00"), json!({})).await;
    t.add(&at(11, "18:00"), json!({})).await;
    by_older_rules(&t).await;
    let closed = format!(
        "SELECT set_config('harbor.clock', (SELECT max(release) FROM platform.zone_known), false);
         INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at) SELECT gen_random_uuid(), space_id, 'upkeep', 'New floor', ends_at, ends_at + interval '1 hour' FROM bookings.session WHERE id = '{}';
         SELECT set_config('harbor.clock', '', false);",
        id(&blocked)
    );
    t.sql(&closed).await.unwrap();
    run_there(&t).await;
    t.sql("SELECT platform.list_clocks((SELECT max(release) FROM platform.zone_known))").await.unwrap();
    // Somebody is at the second one, so it is passed over.
    let mut desk = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM bookings.session WHERE id = $1::uuid FOR UPDATE").bind(id(&busy)).execute(&mut *desk).await.unwrap();

    let mut tx = pool.begin().await.unwrap();
    let both: (i32, i32) = sqlx::query_as("SELECT picked, done FROM platform.mend_clocks(10)").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(both, (3, 2));
    let states: Vec<String> = sqlx::query_scalar("SELECT state FROM platform.clock_mended ORDER BY was_at").fetch_all(&mut *tx).await.unwrap();
    assert_eq!(states, ["stays", "due", "moved"]);
    let still: Option<String> = sqlx::query_scalar("SELECT nullif(current_setting('harbor.puts_right', true), '')").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(still, None);
    let class = format!("UPDATE bookings.session SET capacity = 9 WHERE id = '{}'", id(&blocked));
    assert_eq!(refusal(&mut tx, &class).await.as_deref(), Some("HB012"));
    tx.commit().await.unwrap();
    desk.rollback().await.unwrap();
    assert!(t.sql(&class).await.unwrap_err().contains("still runs classes"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_an_older_program_plans_after_an_update_was_taken_back_is_put_right_once(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    t.sql("UPDATE platform.club SET time_zone = 'America/Vancouver' WHERE name = 'Tidewater Foundry'").await.unwrap();
    migrate(&pool).await.unwrap();
    let now = zone::rules().release();
    // Six in the evening is an hour earlier by the rules of today.
    let new = [plan(&t, t.other, "Edited", "2030-01-16T00:00:00Z", now), plan(&t, t.other, "Renamed", "2030-01-16T01:00:00Z", now)];
    t.sql(&new.concat()).await.unwrap();
    migrate(&pool).await.unwrap();
    assert!(hours(&t).await.iter().all(|h| h.2 == 1), "its own are right already");

    // The program before plans one, moves one to eight o'clock and changes a third without moving it.
    let old = plan(&t, t.other, "Old", "2030-01-16T02:00:00Z", "")
        + "UPDATE bookings.session SET starts_at = '2030-01-16T04:00:00Z', ends_at = '2030-01-16T05:00:00Z' WHERE title = 'Edited';
           UPDATE bookings.session SET starts_at = starts_at, ends_at = ends_at, capacity = 9 WHERE title = 'Renamed';";
    t.sql(&old).await.unwrap();
    migrate(&pool).await.unwrap();
    let right = [("Edited", "2030-01-15 20:00", 2), ("Old", "2030-01-15 18:00", 2), ("Renamed", "2030-01-15 18:00", 1)]
        .map(|(n, h, v)| (n.to_string(), h.to_string(), v));
    assert_eq!(hours(&t).await, right);
    let told = list(&t).await;
    for _ in 0..2 {
        migrate(&pool).await.unwrap();
    }
    assert_eq!((hours(&t).await, list(&t).await), (right.to_vec(), told), "nothing is moved a second time");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_programs_that_start_at_once_move_a_class_once(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    for day in 2..30 {
        for clock in ["17:00", "18:00", "19:00"] {
            t.add(&at(day, clock), json!({ "space_id": t.room })).await;
        }
    }
    let before = shown(&t).await;
    by_older_rules(&t).await;
    let (one, other, third) = tokio::join!(migrate(&pool), migrate(&pool), migrate(&pool));
    one.and(other).and(third).unwrap();
    assert_eq!(shown(&t).await, before);
    assert_eq!(t.number("SELECT count(*) FROM bookings.session WHERE version = 2").await, 84);
    assert_eq!(list(&t).await["moved"], 84);
    assert_eq!(t.events("session.changed").await.iter().filter(|e| e["changed"] == json!(["time"])).count(), 84);
    assert_eq!(t.number("SELECT sum((after->>'moved')::int)::bigint FROM platform.audit_log WHERE action = 'clock.put_right'").await, 84);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_program_says_by_which_rules_it_plans(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    let ours = harbor::db::connect(pool.connect_options().as_ref().clone(), 1).await.unwrap();
    migrate(&ours).await.unwrap();
    let said: Option<String> = sqlx::query_scalar("SELECT platform.clock_said()").fetch_one(&ours).await.unwrap();
    assert_eq!(said.as_deref(), Some(zone::rules().release()));
    let none: Option<String> = sqlx::query_scalar("SELECT platform.clock_said()").fetch_one(&pool).await.unwrap();
    assert_eq!(none, None);
    // Through the program's own user, as every request.
    let class = t.add(&at(9, "18:00"), json!({})).await;
    let mark: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT clock_release FROM bookings.session WHERE id = '{}'", id(&class))))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(mark.as_deref(), Some(zone::rules().release()));
    ours.close().await;
}

/// The hour each booking was made for, where the club has moved the class since.
async fn was(t: &Town) -> Vec<Option<String>> {
    sqlx::query_scalar(
        "SELECT to_char(platform.local(b.moved_from, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') FROM bookings.booking b
         JOIN bookings.session s ON s.id = b.session_id JOIN platform.club c ON c.id = s.club_id ORDER BY s.starts_at",
    )
    .fetch_all(&t.app.pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_people_were_told_of_a_new_time_is_still_so(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    let who = t.members(1).await[0];
    t.sql(&format!(
        "WITH u AS (INSERT INTO platform.staff_user (id, name, email) VALUES (gen_random_uuid(), 'Maya Reed', 'maya@example.com') RETURNING id)
         UPDATE bookings.instructor SET staff_user_id = (SELECT id FROM u) WHERE id = '{}'",
        t.coaches[0]
    ))
    .await
    .unwrap();
    let writer = with_person(&t.app, &["messages.send", "settings.manage"]).await;
    let setup = json!({ "address": "https://harbor.example.com", "links": {}, "language": "en", "version": 1 });
    assert_eq!(writer.send("PUT", "/v1/message-setup", Some(setup)).await.status, 200);

    // Two classes that were moved an hour later. The second one cannot go to its hour, because its room is closed then.
    let staff = json!([{ "instructor_id": t.coaches[0] }]);
    let mut classes = Vec::new();
    for day in [9, 10] {
        let s = t.add(&at(day, "17:00"), json!({ "space_id": t.room, "staff": staff })).await;
        t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": who })).await;
        let to = json!({ "starts_local": at(day, "18:00"), "tell_coaches": true });
        let r = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&s)), &t.read(&s).await["version"], to).await;
        assert_eq!(r.status, 200, "{}", r.body);
        classes.push(s);
    }
    t.app.run(Job::Route, None).await.unwrap();
    let holds = || async {
        sqlx::query_scalar::<_, bool>("SELECT messages.coach_holds(holds) FROM messages.message WHERE kind = 'taught_moved' AND holds -> 'sessions' ? $1")
            .bind(id(&classes[0]))
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    assert_eq!(holds().await, [true]);
    let booked_for = [Some(at(9, "17:00")), Some(at(10, "17:00"))];
    assert_eq!(was(&t).await, booked_for);

    by_older_rules(&t).await;
    // Each stood at its hour by those rules, in what was saved and in what was told.
    t.sql(
        "UPDATE bookings.booking SET moved_from = moved_from - interval '1 hour';
         UPDATE messages.message m SET holds = jsonb_set(m.holds, '{at}', (SELECT jsonb_object_agg(s.id, concat_ws(' ', extract(epoch FROM s.starts_at)::bigint, extract(epoch FROM s.ends_at)::bigint, s.space_id))
           FROM bookings.session s WHERE m.holds -> 'sessions' ? s.id::text)) WHERE kind = 'taught_moved'",
    )
    .await
    .unwrap();
    t.sql(&format!(
        "INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at) SELECT gen_random_uuid(), space_id, 'upkeep', 'New floor', ends_at, ends_at + interval '1 hour' FROM bookings.session WHERE id = '{}'",
        id(&classes[1])
    ))
    .await
    .unwrap();
    migrate(&pool).await.unwrap();

    assert_eq!(t.read(&classes[0]).await["starts_local"], at(9, "18:00"));
    assert_eq!(t.read(&classes[1]).await["starts_local"], at(10, "17:00"));
    assert_eq!(was(&t).await, booked_for, "the hour it was booked for is the same, also where the class stays");
    assert_eq!(holds().await, [true]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_system_that_corrects_its_clock_has_moved_no_class(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    let by = By::quietly(json!({ "kind": "import", "name": "Copy" }));
    let put = async |clock: &str| {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
        let site = harbor::schedule::site(&mut tx, t.club).await.unwrap();
        let starts = time::moment(site.zone, format!("{}:00", at(9, clock)).parse().unwrap());
        let class = Make { publish: true, ..Make::new(t.class.parse().unwrap(), starts) };
        let made = outside::put_session(&mut tx, &by, &site, Ref { system: "old", value: "C1" }, &class, None).await.unwrap();
        tx.commit().await.unwrap();
        made
    };
    let class = json!({ "id": put("18:00").await });
    let person_id = t.members(1).await[0];
    let booked = OutsideBooking {
        session_id: id(&class).parse().unwrap(),
        person_id,
        booked_by_id: None,
        state: "booked".into(),
        late: false,
        made_at: chrono::Utc::now(),
    };
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    outside::put_booking(&mut tx, &by, Ref { system: "old", value: "B1" }, &booked).await.unwrap();
    tx.commit().await.unwrap();
    by_older_rules(&t).await;
    t.sql(&format!("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), '{}', 'classes', 'there')", t.club)).await.unwrap();
    migrate(&pool).await.unwrap();
    assert_eq!(t.read(&class).await["starts_local"], at(9, "17:00"), "that system says when it is");

    put("18:00").await;
    assert_eq!(t.read(&class).await["starts_local"], at(9, "18:00"));
    assert_eq!(was(&t).await, [None], "it is at the hour it was booked for");
    put("19:30").await;
    assert_eq!(was(&t).await, [Some(at(9, "18:00"))]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_rental_goes_with_the_time_kept_for_it(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    migrate(&pool).await.unwrap();
    let desk = with_person(&t.app, &["schedule.read", "bookings.write", "people.read"]).await;
    let renter = t.people(1, "1980-01-01", false).await[0];
    let dates: Vec<Value> = [9, 16].iter().map(|n| json!({ "space_id": t.room, "starts_local": at(*n, "17:00"), "minutes": 60 })).collect();
    let body = json!({ "club_id": t.club, "person_id": renter, "title": "Winter training", "held_until": &at(9, "")[..10], "dates": dates });
    let made = desk.send("POST", "/v1/rental-agreements", Some(body)).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let path = format!("/v1/rental-agreements/{}", id(&made.body));
    let hours = |r: &Value| {
        let dates: Vec<Value> = r["dates"].as_array().unwrap().iter().map(|d| d["starts_local"].clone()).collect();
        (dates, r["held_until_local"].clone())
    };
    let before = hours(&made.body);
    assert_eq!(before.1, json!(at(9, "17:00")), "a hold ends at the latest with the first date");
    by_older_rules(&t).await;
    assert_ne!(hours(&desk.get(&path).await.body), before);
    migrate(&pool).await.unwrap();
    assert_eq!(hours(&desk.get(&path).await.body), before);
    assert_eq!((list(&t).await["moved"].as_i64(), list(&t).await["stay"].as_i64()), (Some(2), Some(0)));

    // The other way round the first date comes sooner than the hold ends, which then ends with it.
    t.sql("INSERT INTO platform.zone_known SELECT name, '2000b', moments, ARRAY(SELECT o - 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n) FROM platform.zone WHERE name = 'America/New_York';
         SELECT set_config('harbor.clock', '2000b', false);
         UPDATE bookings.space_hold SET starts_at = starts_at + interval '1 hour', ends_at = ends_at + interval '1 hour';
         UPDATE rentals.date SET starts_at = starts_at + interval '1 hour', ends_at = ends_at + interval '1 hour';
         UPDATE rentals.agreement SET held_until = held_until + interval '1 hour';
         SELECT set_config('harbor.clock', '', false);")
        .await
        .unwrap();
    migrate(&pool).await.unwrap();
    assert_eq!(hours(&desk.get(&path).await.body), before);
}
