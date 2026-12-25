//! A class planned for six stays at six when the rules of its time zone change, and a person sees what was moved.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use common::with_person;
use harbor::db::migrate;
use serde_json::{Value, json};
use sqlx::PgPool;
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

/// As if all of New York had been planned while its clock was thought to be an hour ahead of what it is.
async fn by_older_rules(t: &Town) {
    t.sql(
        "UPDATE platform.zone SET release = '2000a', offsets = ARRAY(SELECT o + 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n) WHERE name = 'America/New_York';
         UPDATE platform.club SET zone_offsets = '{}', clock_release = '2000a' WHERE time_zone = 'America/New_York';
         DO $$ DECLARE s record; BEGIN
           FOR s IN SELECT s.id FROM bookings.session s JOIN platform.club c ON c.id = s.club_id WHERE c.time_zone = 'America/New_York' AND s.starts_at > now() ORDER BY s.starts_at LOOP
             UPDATE bookings.session SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour' WHERE id = s.id;
           END LOOP;
         END $$;
         UPDATE bookings.space_hold SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour';
         UPDATE bookings.rental_request SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour';
         UPDATE bookings.instructor_away SET starts_at = starts_at - interval '1 hour', ends_at = ends_at - interval '1 hour';
         UPDATE bookings.season SET everyone_opens_at = everyone_opens_at - interval '1 hour';",
    )
    .await
    .unwrap();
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
    let changed = t.events("session.changed").await.len();
    migrate(&pool).await.unwrap();
    assert_eq!(shown(&t).await, before);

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
    t.add(&at(9, "16:30"), json!({ "club_id": t.other, "staff": ines })).await;
    migrate(&pool).await.unwrap();

    let (first, now) = (t.read(&first).await, t.read(&class).await);
    assert_eq!((first["starts_local"].as_str(), now["starts_local"].as_str()), (Some(at(9, "17:00").as_str()), Some(at(9, "18:00").as_str())));
    assert_eq!((first["staff"].as_array().unwrap().len(), &now["staff"]), (1, &json!([])));
    let told = list(&t).await;
    assert_eq!((told["moved"].as_i64(), told["stay"].as_i64()), (Some(2), Some(0)));
    assert_eq!((&told["items"][0]["record_id"], &told["items"][0]["needs_coach"]), (&class["id"], &json!(true)));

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

    t.sql(&format!("UPDATE bookings.session SET state = 'cancelled', cancel_reason = 'No room' WHERE id = '{}'", id(&class))).await.unwrap();
    assert_eq!(list(&t).await["stay"], 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_start_puts_right_what_the_releases_before_planned(pool: PgPool) {
    // Planned by a release that still knew winter hours in Vancouver. No release has brought its rules yet.
    let t = Town::new(pool.clone()).await;
    t.sql("UPDATE platform.club SET time_zone = 'America/Vancouver' WHERE name = 'Tidewater Foundry'").await.unwrap();
    let add = |club: uuid::Uuid, name: &str, at: &str| {
        format!(
            "INSERT INTO bookings.session (id, activity_id, club_id, title, starts_at, ends_at, on_date, capacity) VALUES (gen_random_uuid(), '{}', '{club}', '{name}', '{at}', '{at}'::timestamptz + interval '1 hour', '2030-01-15', 5);",
            t.class
        )
    };
    let all = [
        add(t.other, "Winter", "2030-01-16T02:00:00Z"),
        add(t.other, "Copied", "2030-01-16T04:00:00Z"),
        add(t.other, "Called off", "2030-01-16T06:00:00Z"),
        add(t.club, "New York", "2030-01-15T23:00:00Z"),
        "UPDATE bookings.session SET state = 'cancelled', cancel_reason = 'Snow' WHERE title = 'Called off';
         INSERT INTO bookings.external_ref (kind, system, value, record_id) SELECT 'session', 'before', 'C-1', id FROM bookings.session WHERE title = 'Copied';"
            .into(),
        format!("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), '{}', 'classes', 'there');", t.other),
    ];
    t.sql(&all.concat()).await.unwrap();
    migrate(&pool).await.unwrap();
    let hours: Vec<(String, String)> = sqlx::query_as(
        "SELECT s.title, to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD HH24:MI') FROM bookings.session s JOIN platform.club c ON c.id = s.club_id ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let is = |name: &str| hours.iter().find(|h| h.0 == name).unwrap().1.clone();
    assert_eq!((is("Winter"), is("New York")), ("2030-01-15 18:00".into(), "2030-01-15 18:00".into()));
    // Its own system says when it is, and a class that is called off is not planned any more.
    assert_eq!((is("Copied"), is("Called off")), ("2030-01-15 21:00".into(), "2030-01-15 23:00".into()));
    let told = list(&t).await;
    assert_eq!(
        (told["moved"].as_i64(), told["items"][0]["name"].as_str(), told["items"][0]["at_local"].as_str()),
        (Some(1), Some("Winter"), Some("2030-01-15T18:00"))
    );
}
