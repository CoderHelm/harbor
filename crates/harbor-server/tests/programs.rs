//! Seasons, what runs in them, who is enrolled, teams and games.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use chrono::{Duration, Utc};
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

/// A public season that starts in some days and lasts four weeks, with a program for children.
async fn season(t: &Town, starts: i64, with: Value) -> Value {
    let mut body = json!({ "club_id": t.club, "kind": "term", "name": format!("Term {starts}"), "starts_on": today() + Duration::days(starts), "ends_on": today() + Duration::days(starts + 27), "state": "published" });
    for (k, v) in with.as_object().unwrap() {
        body[k] = v.clone();
    }
    t.made("/v1/seasons", body).await
}
async fn program(t: &Town, season: &Value, with: Value) -> Value {
    let mut body = json!({ "season_id": season["id"], "activity_id": t.class, "name": "Splash", "capacity": 2, "waitlist_size": 2, "state": "published" });
    for (k, v) in with.as_object().unwrap() {
        body[k] = v.clone();
    }
    t.made("/v1/programs", body).await
}
async fn weekly(t: &Town, program: &Value, part: Value, starts: i64, weeks: i64) -> Value {
    let day = today() + Duration::days(starts);
    t.made(
        "/v1/schedule/patterns",
        json!({ "activity_id": t.class, "club_id": t.club, "offering_id": program["id"], "part_id": part, "weekdays": [harbor::schedule::time::weekday(day)], "at_time": "16:00",
            "starts_on": day, "ends_on": day + Duration::days(7 * weeks - 1), "weeks_ahead": 20, "publishes": true }),
    )
    .await
}
fn enrol_path(p: &Value) -> String {
    format!("/v1/programs/{}/enrolments", id(p))
}
async fn enrol(t: &Town, p: &Value, who: Uuid) -> Value {
    t.made(&enrol_path(p), json!({ "person_id": who, "or_wait": true })).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_enrollment_has_a_place_in_every_session(pool: PgPool) {
    let t = Town::new(pool).await;
    let p = program(&t, &season(&t, 5, json!({})).await, json!({})).await;
    assert_eq!(weekly(&t, &p, Value::Null, 5, 4).await["made"].as_array().unwrap().len(), 4);
    let kids = t.people(4, "2018-01-01", false).await;
    let first = enrol(&t, &p, kids[0]).await;
    enrol(&t, &p, kids[1]).await;
    assert_eq!(enrol(&t, &p, kids[2]).await["state"], "waiting");
    assert_eq!(t.number("SELECT count(*) FROM bookings.booking WHERE state = 'booked' AND covered_by = 'enrolment'").await, 8);
    // A session added later has them too, and nobody books into it from outside.
    let extra = t.add(&at(20, "09:00"), json!({ "offering_id": p["id"] })).await;
    assert_eq!((extra["taken"].clone(), extra["capacity"].clone()), (json!(2), json!(2)));
    assert!(t.refused("/v1/bookings", json!({ "session_id": extra["id"], "person_id": kids[3] }), 422).await.contains("part of a program"));

    t.made(&format!("/v1/enrolments/{}/cancel", id(&first)), json!({ "reason": "Moving away" })).await;
    let now = t.get(&format!("/v1/programs/{}", id(&p))).await;
    assert_eq!((now["taken"].clone(), now["waitlist"].clone()), (json!(2), json!([])));
    assert_eq!(t.events("enrolment.promoted").await.len(), 1);
    assert_eq!(t.number("SELECT count(*) FROM bookings.booking WHERE state = 'booked'").await, 10, "the next in line has every session that was given up");
    let e = t.sql("UPDATE bookings.offering SET capacity = 1").await.unwrap_err();
    assert!(e.contains("offering_not_oversold"), "{e}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_blocked_from_booking_is_not_enrolled(pool: PgPool) {
    let t = Town::new(pool).await;
    let p = program(&t, &season(&t, 5, json!({})).await, json!({})).await;
    let kid = t.people(1, "2018-01-01", false).await[0];
    let block = |scope: &str| {
        format!(
            "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), '{kid}', '{{{scope}}}', 'Took a towel', current_date - 1, '{{}}')"
        )
    };
    t.sql(&block("enter")).await.unwrap();
    t.sql(&block("book")).await.unwrap();
    for body in [json!({ "person_id": kid }), json!({ "person_id": kid, "reason": "Only this once" })] {
        assert_eq!(t.refused(&enrol_path(&p), body, 422).await, "Ada may not book: Took a towel");
    }
    t.sql("UPDATE people.block SET lifted_at = now(), lifted_by = '{}' WHERE 'book' = ANY(scope)").await.unwrap();
    enrol(&t, &p, kid).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_name_does_not_take_a_season_back(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = season(&t, 5, json!({})).await;
    let body = json!({ "club_id": t.club, "kind": "term", "name": "Spring", "starts_on": s["starts_on"], "ends_on": s["ends_on"] });
    let now = t.change("PUT", &format!("/v1/seasons/{}", id(&s)), &s["version"], body).await.body;
    assert_eq!((now["name"].clone(), now["state"].clone()), (json!("Spring"), json!("published")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_place_in_a_program_goes_to_one(pool: PgPool) {
    let t = Town::new(pool).await;
    let p = program(&t, &season(&t, 5, json!({})).await, json!({ "capacity": 1, "waitlist_size": 3 })).await;
    weekly(&t, &p, Value::Null, 5, 3).await;
    let kids = t.people(40, "2018-01-01", false).await;
    let path = enrol_path(&p);
    let all = futures_util::future::join_all(kids.iter().map(|k| t.post(&path, json!({ "person_id": k, "or_wait": true })))).await;
    let count = |state: &str| all.iter().filter(|r| r.body["state"] == state).count();
    assert_eq!((count("enrolled"), count("waiting"), all.iter().filter(|r| r.body["type"] == "full").count()), (1, 3, 36));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn sign_up_opens_in_three_steps(pool: PgPool) {
    let t = Town::new(pool).await;
    let before = season(&t, -10, json!({})).await;
    let old = program(&t, &before, json!({ "timing": "rolling" })).await;
    let returning = t.people(1, "1990-01-01", false).await[0];
    enrol(&t, &old, returning).await;
    let (member, guest) = (t.members(1).await[0], t.people(1, "1990-01-01", false).await[0]);
    let hours = |h: i64| json!(Utc::now() + Duration::hours(h));
    let mut next =
        season(&t, 30, json!({ "follows_id": before["id"], "returning_opens_at": hours(-1), "members_open_at": hours(24), "everyone_opens_at": hours(48) }))
            .await;
    let p = program(&t, &next, json!({ "capacity": 9 })).await;
    let path = enrol_path(&p);
    enrol(&t, &p, returning).await;
    for who in [member, guest] {
        assert!(t.refused(&path, json!({ "person_id": who }), 422).await.starts_with("Sign up for Ada opens on"));
    }
    let mut open = next.clone();
    open["members_open_at"] = hours(-1);
    let r = t.change("PUT", &format!("/v1/seasons/{}", id(&next)), &next["version"], open).await;
    assert_eq!(r.status, 200, "{}", r.body);
    next = r.body;
    enrol(&t, &p, member).await;
    t.refused(&path, json!({ "person_id": guest }), 422).await;
    // Staff may, with a reason.
    let let_in = t.made(&path, json!({ "person_id": guest, "reason": "Asked in person" })).await;
    assert_eq!(let_in["reason"], "Asked in person");
    let mut wrong = next.clone();
    wrong["everyone_opens_at"] = hours(-5);
    assert_eq!(t.change("PUT", &format!("/v1/seasons/{}", id(&next)), &next["version"], wrong).await.status, 422);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn sign_up_for_members_is_for_members_of_the_club(pool: PgPool) {
    let t = Town::new(pool).await;
    let hours = |h: i64| json!(Utc::now() + Duration::hours(h));
    let away = season(&t, 30, json!({ "club_id": t.other, "members_open_at": hours(-1), "everyone_opens_at": hours(48) })).await;
    let away = program(&t, &away, json!({ "capacity": 9 })).await;
    let here = season(&t, 30, json!({ "name": "Term here", "members_open_at": hours(-1), "everyone_opens_at": hours(48) })).await;
    let here = program(&t, &here, json!({ "capacity": 9 })).await;
    let (member, frozen) = (t.members(1).await[0], t.members(1).await[0]);
    let freeze = "INSERT INTO memberships.membership_freeze (id, membership_id, starts_on) SELECT gen_random_uuid(), membership_id, '2020-02-01' FROM memberships.membership_person WHERE person_id = $1";
    sqlx::query(freeze).bind(frozen).execute(&t.app.pool).await.unwrap();
    for (p, who) in [(&away, member), (&here, frozen)] {
        assert!(t.refused(&enrol_path(p), json!({ "person_id": who }), 422).await.starts_with("Sign up for Ada opens on"));
    }
    enrol(&t, &here, member).await;
    let every = "INSERT INTO access.plan_access (id, plan_id, every_club) VALUES (gen_random_uuid(), $1, true)";
    sqlx::query(every).bind(t.plan).execute(&t.app.pool).await.unwrap();
    enrol(&t, &away, member).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn ages_and_levels_are_asked_for_and_a_coach_passes_a_level(pool: PgPool) {
    let t = Town::new(pool).await;
    let mut levels = Vec::new();
    for name in ["Splash", "Floaters"] {
        levels.push(id(&t.made("/v1/levels", json!({ "group_id": t.group, "name": name })).await));
    }
    let s = season(&t, 5, json!({})).await;
    let one = program(&t, &s, json!({ "name": "Level one", "level_taught_id": levels[0], "min_age": 4, "max_age": 12 })).await;
    let two = program(&t, &s, json!({ "name": "Level two", "level_needed_id": levels[0] })).await;
    let (kid, grown) = (t.people(1, &(today() - Duration::days(365 * 7)).to_string(), false).await[0], t.people(1, "1980-01-01", false).await[0]);
    assert!(t.refused(&enrol_path(&one), json!({ "person_id": grown }), 422).await.contains("outside the ages for Level one"));
    assert_eq!(t.refused(&enrol_path(&two), json!({ "person_id": kid }), 422).await, "Ada has not passed Splash yet.");
    enrol(&t, &one, kid).await;
    let pass = format!("/v1/programs/{}/levels", id(&one));
    t.refused(&pass, json!({ "person_id": grown, "level_id": levels[0] }), 422).await;
    assert_eq!(t.made(&pass, json!({ "person_id": kid, "level_id": levels[0] })).await["level"], "Splash");
    t.refused(&pass, json!({ "person_id": kid, "level_id": levels[0] }), 409).await;
    enrol(&t, &two, kid).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_camp_has_weeks_and_choices_with_their_own_places(pool: PgPool) {
    let t = Town::new(pool).await;
    let p = program(&t, &season(&t, 5, json!({})).await, json!({ "name": "Camp", "capacity": 10 })).await;
    let parts_path = format!("/v1/programs/{}/parts", id(&p));
    let mut last = Value::Null;
    for (name, choice, places) in
        [("Week one", Value::Null, 1), ("Week two", Value::Null, 5), ("Climb", json!("Afternoon"), 5), ("Paint", json!("Afternoon"), 5)]
    {
        last = t.made(&parts_path, json!({ "name": name, "choice": choice, "capacity": places })).await;
    }
    let part = |name: &str| last["parts"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["id"].clone();
    let one = t.add(&at(6, "09:00"), json!({ "offering_id": p["id"], "part_id": part("Week one") })).await;
    let two = t.add(&at(13, "09:00"), json!({ "offering_id": p["id"], "part_id": part("Week two") })).await;
    let kids = t.people(3, "2018-01-01", false).await;
    let ask = |kid: Uuid, names: &[&str]| json!({ "person_id": kid, "part_ids": names.iter().map(|n| part(n)).collect::<Vec<_>>(), "or_wait": true });
    let path = enrol_path(&p);
    assert_eq!(t.refused(&path, ask(kids[0], &["Week one"]), 422).await, "Choose one for Afternoon.");
    assert_eq!(t.refused(&path, ask(kids[0], &["Climb"]), 422).await, "Choose at least one part.");
    let first = t.made(&path, ask(kids[0], &["Week one", "Climb"])).await;
    assert_eq!(t.made(&path, ask(kids[1], &["Week one", "Paint"])).await["state"], "waiting", "the week is full, although the camp is not");
    assert_eq!(t.made(&path, ask(kids[2], &["Week two", "Paint"])).await["state"], "enrolled");
    assert_eq!((t.read(&one).await["taken"].clone(), t.read(&two).await["taken"].clone()), (json!(1), json!(1)));
    t.made(&format!("/v1/enrolments/{}/cancel", id(&first)), json!({})).await;
    assert_eq!(t.read(&one).await["roster"][0]["person_id"], json!(kids[1]));
    let counts: Vec<(String, i32)> = sqlx::query_as("SELECT name, taken FROM bookings.offering_part ORDER BY created_at").fetch_all(&t.app.pool).await.unwrap();
    assert_eq!(counts, [("Week one".into(), 1), ("Week two".into(), 1), ("Climb".into(), 0), ("Paint".into(), 2)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_season_rolls_forward_as_a_plan_and_nobody_sees_it(pool: PgPool) {
    let t = Town::new(pool).await;
    let old = season(&t, 1, json!({})).await;
    let p = program(&t, &old, json!({})).await;
    weekly(&t, &p, Value::Null, 1, 4).await;
    t.add(&at(3, "10:00"), json!({ "offering_id": p["id"], "title": "Open day" })).await;
    let path = format!("/v1/seasons/{}/roll", id(&old));
    let ask = |dry: bool| json!({ "name": "Next term", "starts_on": today() + Duration::days(36), "dry_run": dry });
    let look = t.made(&path, ask(true)).await;
    assert_eq!((look["programs"].clone(), look["sessions"].clone(), look["season"].clone()), (json!(["Splash"]), json!(5), Value::Null));
    assert_eq!(t.number("SELECT count(*) FROM bookings.season").await, 1);
    let done = t.made(&path, ask(false)).await;
    assert_eq!((done["season"]["follows"].clone(), done["season"]["state"].clone()), (json!("Term 1"), json!("planned")));
    assert_eq!(t.number("SELECT count(*) FROM bookings.session WHERE state = 'planned'").await, 5);
    assert_eq!(t.number("SELECT count(*) FROM bookings.enrolment").await, 0);
    let clocks: i64 = t.number("SELECT count(DISTINCT to_char(starts_at AT TIME ZONE 'America/New_York', 'HH24:MI')) FROM bookings.session").await;
    assert_eq!(clocks, 2, "the same times on the wall, whatever the clock did in between");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cancelling_a_program_ends_everything_in_it(pool: PgPool) {
    let t = Town::new(pool).await;
    let p = program(&t, &season(&t, 5, json!({})).await, json!({})).await;
    weekly(&t, &p, Value::Null, 5, 4).await;
    enrol(&t, &p, t.people(1, "2018-01-01", false).await[0]).await;
    let now = t.get(&format!("/v1/programs/{}", id(&p))).await;
    let mut body = json!({ "season_id": now["season_id"], "activity_id": now["activity_id"], "name": now["name"], "capacity": 2, "waitlist_size": 2, "state": "cancelled" });
    let path = format!("/v1/programs/{}", id(&p));
    assert_eq!(t.change("PUT", &path, &now["version"], body.clone()).await.status, 422);
    body["reason"] = json!("The pool is closed");
    let r = t.change("PUT", &path, &now["version"], body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(t.number("SELECT count(*) FROM bookings.session WHERE state <> 'cancelled'").await, 0);
    assert_eq!(t.number("SELECT count(*) FROM bookings.booking WHERE state <> 'cancelled'").await, 0);
    assert_eq!(t.events("enrolment.cancelled").await.len(), 1);
    t.app.run(harbor::app::Job::Schedule, None).await.unwrap();
    assert_eq!(t.number("SELECT count(*) FROM bookings.session").await, 4, "and nothing makes them again");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_league_has_teams_games_and_a_table(pool: PgPool) {
    let t = Town::new(pool).await;
    let p =
        program(&t, &season(&t, -2, json!({ "kind": "league" })).await, json!({ "name": "Futsal", "capacity": 20, "team_size": 2, "timing": "rolling" })).await;
    let who = t.people(5, "1990-01-01", false).await;
    let path = format!("/v1/programs/{}", id(&p));
    t.made(&format!("{path}/teams"), json!({ "name": "Rovers", "captain_id": who[0] })).await;
    t.refused(&format!("{path}/teams"), json!({ "name": "rovers" }), 422).await;
    t.refused(&format!("{path}/teams"), json!({ "name": "Tide", "captain_id": who[0] }), 409).await;
    let table = t.made(&format!("{path}/teams"), json!({ "name": "Tide", "captain_id": who[1] })).await;
    let team = |table: &Value, name: &str| table.as_array().unwrap().iter().find(|x| x["name"] == name).unwrap().clone();
    let (rovers, tide) = (id(&team(&table, "Rovers")), id(&team(&table, "Tide")));

    let game = json!({ "home_team_id": rovers, "away_team_id": tide, "starts_local": at(1, "19:00"), "space_id": t.room });
    let g = t.made(&format!("{path}/games"), game.clone()).await;
    assert_eq!((g["name"].clone(), g["taken"].clone(), g["state"].clone()), (json!("Rovers v Tide"), json!(2), json!("published")));
    t.refused(&format!("{path}/games"), game, 409).await;

    // An invitation is accepted, and the new player is in the league and in the game.
    let invited = t.made(&format!("/v1/teams/{rovers}/invites"), json!({ "person_id": who[2] })).await;
    let member = |table: &Value, n: Uuid| {
        team(table, "Rovers")["players"].as_array().unwrap().iter().find(|x| x["person_id"] == json!(n)).unwrap()["id"].as_str().unwrap().to_string()
    };
    let answer = |m: &str| format!("/v1/team-members/{m}/answer");
    let m = member(&invited, who[2]);
    t.made(&answer(&m), json!({ "state": "playing" })).await;
    assert_eq!(t.read(&g).await["taken"], 3);
    let invited = t.made(&format!("/v1/teams/{rovers}/invites"), json!({ "person_id": who[3] })).await;
    assert_eq!(t.refused(&answer(&member(&invited, who[3])), json!({ "state": "playing" }), 409).await, "The team is complete with 2 players.");
    t.made(&answer(&m), json!({ "state": "left" })).await;
    assert_eq!(t.read(&g).await["taken"], 2);

    let score = format!("/v1/games/{}/score", id(&g));
    assert_eq!(t.staff.send("PUT", &score, Some(json!({ "home": 3, "away": 1 }))).await.status, 409, "it has not been played");
    t.went_by(&g).await;
    assert_eq!(t.staff.send("PUT", &score, Some(json!({ "home": 3, "away": 1 }))).await.status, 200);
    let teams = t.get(&path).await["teams"].clone();
    assert_eq!((teams[0]["name"].clone(), teams[0]["points"].clone(), teams[1]["lost"].clone()), (json!("Rovers"), json!(3), json!(1)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_game_needs_no_coach(pool: PgPool) {
    let t = Town::new(pool).await;
    let with = json!({ "name": "Futsal", "capacity": 20, "team_size": 2, "timing": "rolling", "state": "planned" });
    let p = program(&t, &season(&t, 0, json!({ "kind": "league" })).await, with).await;
    let path = format!("/v1/programs/{}", id(&p));
    t.made(&format!("{path}/teams"), json!({ "name": "Rovers" })).await;
    let table = t.made(&format!("{path}/teams"), json!({ "name": "Tide" })).await;
    let game = json!({ "home_team_id": table[0]["id"], "away_team_id": table[1]["id"], "starts_local": at(2, "19:00"), "space_id": t.room });
    let g = t.made(&format!("{path}/games"), game).await;
    assert_eq!((g["state"].clone(), g["staff"].clone(), g["needs_coach"].clone()), (json!("planned"), json!([]), json!(false)));
    let look = t.made("/v1/schedule/publish", json!({ "club_id": t.club, "from": today(), "to": today() + Duration::days(7), "dry_run": true })).await;
    assert_eq!(look["items"][0]["concerns"], json!(["Its program is still planned"]));
    // The same activity as a class still asks for one.
    assert_eq!(t.add(&at(3, "19:00"), json!({})).await["needs_coach"], true);
}
