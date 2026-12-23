use chrono::Duration;
use harbor::schedule::time::weekday;
use serde_json::{Value, json};

use super::town::{Town, at, today};
use super::{Walk, id};

pub async fn walk(w: &mut Walk) {
    let t = Town::new(w.app.pool.clone()).await;
    setup(w, &t).await;
    let ride = classes(w, &t).await;
    bookings(w, &t, &ride).await;
    programs(w, &t).await;
}

async fn setup(w: &mut Walk, t: &Town) {
    let group = w.does("addActivityGroup", &[], json!({ "name": "Water" })).await;
    w.does("changeActivityGroup", &[&id(&group)], json!({ "name": "Pool" })).await;
    let class = |name: &str| json!({ "group_id": t.group, "kind": "class", "name": name, "minutes": 60, "capacity": 10 });
    let made = w.does("addActivity", &[], class("Stretch")).await;
    w.does("changeActivity", &[&id(&made)], class("Slow stretch")).await;
    w.does("setActivityClub", &[&id(&made)], json!({ "club_id": t.other, "offered": true, "capacity": 7 })).await;
    let room = |name: &str| json!({ "club_id": t.club, "kind": "studio", "name": name });
    let made = w.does("addSpace", &[], room("Studio 3")).await;
    w.does("changeSpace", &[&id(&made)], room("Quiet studio")).await;
    let rule = |name: &str| json!({ "name": name, "who": "members", "opens_days": 7, "closes_minutes": 10, "cancel_minutes": 120, "late_cancel": "none", "no_show": "none", "waitlist_cutoff_minutes": 60 });
    let made = w.does("addBookingRule", &[], rule("Early birds")).await;
    w.does("changeBookingRule", &[&id(&made)], rule("Early risers")).await;
    w.does("addLevel", &[], json!({ "group_id": t.group, "name": "Beginner" })).await;
    let kind = w.does("addQualificationKind", &[], json!({ "name": "Lifeguard" })).await;

    let coach = |name: &str| json!({ "name": name, "club_ids": [t.club] });
    let made = w.does("addInstructor", &[], coach("Noor Haddad")).await;
    let coach_id = id(&made);
    let coach_id = coach_id.as_str();
    w.does("changeInstructor", &[coach_id], coach("Noor Haddad Reed")).await;
    w.does("addInstructorQualification", &[coach_id], json!({ "qualification_id": kind["id"], "expires_on": today() + Duration::days(300) })).await;
    let held = w.sql(&format!("SELECT id::text FROM bookings.instructor_qualification WHERE instructor_id = '{coach_id}'")).await;
    w.does("endInstructorQualification", &[&held], json!({})).await;
    w.does("setInstructorHours", &[coach_id], json!({ "hours": [{ "club_id": t.club, "weekday": 1, "from": "09:00", "to": "12:00" }] })).await;
    w.does("addInstructorAway", &[coach_id], json!({ "first_day": today() + Duration::days(60), "last_day": today() + Duration::days(64) })).await;
    let away = w.sql(&format!("SELECT id::text FROM bookings.instructor_away WHERE instructor_id = '{coach_id}'")).await;
    w.does("endInstructorAway", &[&away], json!({})).await;
    w.does("addPayRate", &[coach_id], json!({ "amount_minor": 3000, "basis": "hour", "currency": "USD", "starts_on": today() })).await;
    // A picture is sent as it is and not as JSON.
    w.sends("setInstructorPhoto", "PUT", &format!("/v1/instructors/{coach_id}/photo"), "image/png", b"\x89PNG mine".to_vec()).await;

    let person = t.people(1, "1990-01-01", false).await[0];
    let ask = json!({ "space_id": t.second_room, "person_id": person, "starts_local": at(9, "10:00"), "minutes": 60, "purpose": "Birthday" });
    for state in ["approved", "declined"] {
        let made = w.does("askRental", &[], ask.clone()).await;
        w.does("answerRental", &[&id(&made)], json!({ "state": state, "answer": "As we said" })).await;
    }
    let hold = json!({ "space_id": t.room, "kind": "upkeep", "title": "New floor", "starts_local": at(10, "08:00"), "minutes": 60 });
    let made = w.does("addHold", &[], hold).await;
    w.does("removeHold", &[&id(&made)], json!({})).await;
}

/// Gives an activity with numbered places.
async fn classes(w: &mut Walk, t: &Town) -> String {
    let staff = |n: usize| json!([{ "instructor_id": t.coaches[n] }]);
    let made = w.does("addSession", &[], t.session(&at(12, "09:00"), json!({ "space_id": t.room, "staff": staff(0) }))).await;
    w.does("changeSession", &[&id(&made)], json!({ "starts_local": at(12, "10:00"), "note": "Bring a towel" })).await;
    let cover = w.does("askCover", &[&id(&made)], json!({ "instructor_id": t.coaches[0], "note": "Away" })).await;
    w.does("takeCover", &[&id(&cover)], json!({ "instructor_id": t.coaches[1] })).await;
    let cover = w.does("askCover", &[&id(&made)], json!({ "instructor_id": t.coaches[1] })).await;
    w.does("withdrawCover", &[&id(&cover)], json!({})).await;
    w.does("cancelSession", &[&id(&made)], json!({ "reason": "The pool is closed" })).await;

    w.does("addSession", &[], t.session(&at(13, "09:00"), json!({ "staff": staff(0), "publish": false }))).await;
    let ask = json!({ "club_id": t.club, "from": today(), "to": today() + Duration::days(20) });
    let look = t.made("/v1/schedule/publish", json!({ "club_id": t.club, "from": today(), "to": today() + Duration::days(20), "dry_run": true })).await;
    let mut publish = ask;
    publish["seen"] = look["seen"].clone();
    w.does("publishSchedule", &[], publish).await;

    let first = today() + Duration::days(21);
    let week = json!({ "activity_id": t.class, "club_id": t.club, "weekdays": [weekday(first)], "at_time": "16:00", "starts_on": first, "weeks_ahead": 6, "publishes": true });
    let made = w.does("addPattern", &[], week).await;
    let pattern =
        if made["pattern"].is_object() { id(&made["pattern"]) } else { w.sql("SELECT id::text FROM bookings.pattern ORDER BY id DESC LIMIT 1").await };
    w.does("changePattern", &[&pattern], json!({ "from": first, "at_time": "17:00" })).await;
    w.does("endPattern", &[&pattern], json!({ "last_day": first + Duration::days(8), "reason": "The term is over" })).await;

    t.activity(json!({ "name": "Ride", "picks_spot": true, "capacity": 4 })).await
}

async fn bookings(w: &mut Walk, t: &Town, ride: &str) {
    let spots: Vec<Value> = (1..=4).map(|n| json!({ "label": n.to_string(), "row_no": 1, "col_no": n, "open": true })).collect();
    let room = id(&t.made("/v1/spaces", json!({ "club_id": t.club, "kind": "studio", "name": "Ride room", "spots": spots })).await);
    let s = t.add(&at(3, "18:00"), json!({ "activity_id": ride, "space_id": room })).await;
    let who = t.members(3).await;
    let seats = t.read(&s).await["spots"].clone();
    let booked = w.does("addBooking", &[], json!({ "session_id": s["id"], "person_id": who[0], "spot_id": seats[0]["id"] })).await;
    w.does("chooseSpot", &[&id(&booked)], json!({ "spot_id": seats[2]["id"] })).await;
    w.does("cancelBooking", &[&id(&booked)], json!({})).await;

    let full = t.add(&at(4, "18:00"), json!({})).await;
    let mut all = Vec::new();
    for p in &who {
        all.push(w.does("addBooking", &[], json!({ "session_id": full["id"], "person_id": p, "or_wait": true })).await);
    }
    // So close to the start nobody moves up by themselves.
    let soon = "starts_at = now() + interval '30 minutes', ends_at = now() + interval '90 minutes', on_date = (now() AT TIME ZONE 'America/New_York')::date";
    w.sql(&format!("UPDATE bookings.session SET {soon} WHERE id = '{}' RETURNING id::text", id(&full))).await;
    w.does("cancelBooking", &[&id(&all[1])], json!({ "waive": "The train was late" })).await;
    w.does("promoteBooking", &[&id(&all[2])], json!({})).await;
    t.went_by(&full).await;
    let mark = |n: usize, state: &str| json!({ "marks": [{ "booking_id": all[n]["id"], "state": state }] });
    w.does("markAttendance", &[&id(&full)], mark(0, "attended")).await;
    w.does("markAttendance", &[&id(&full)], mark(2, "no_show")).await;
    w.does("markAttendance", &[&id(&full)], mark(0, "booked")).await;

    let hour = t.activity(json!({ "name": "Coaching", "kind": "appointment", "capacity": 1 })).await;
    let day = today() + Duration::days(3);
    let hours = json!({ "hours": [{ "club_id": t.club, "weekday": weekday(day), "from": "09:00", "to": "12:00" }] });
    t.staff.send("PUT", &format!("/v1/instructors/{}/hours", t.coaches[2]), Some(hours)).await;
    w.does("bookAppointment", &[], json!({ "activity_id": hour, "club_id": t.club, "instructor_id": t.coaches[2], "person_id": who[0], "starts_local": at(3, "09:00"), "reason": "Trial" })).await;
}

async fn programs(w: &mut Walk, t: &Town) {
    let term = |name: &str, kind: &str, starts: i64| json!({ "club_id": t.club, "kind": kind, "name": name, "starts_on": today() + Duration::days(starts), "ends_on": today() + Duration::days(starts + 27), "state": "published" });
    let season = w.does("addSeason", &[], term("Spring", "term", 5)).await;
    w.does("changeSeason", &[&id(&season)], term("Early spring", "term", 5)).await;
    let level = w.sql("SELECT id::text FROM bookings.level LIMIT 1").await;
    let splash = |name: &str| json!({ "season_id": season["id"], "activity_id": t.class, "name": name, "capacity": 1, "waitlist_size": 2, "state": "published", "level_taught_id": level });
    let made = w.does("addProgram", &[], splash("Splash")).await;
    let program = id(&made);
    w.does("changeProgram", &[&program], splash("Big splash")).await;
    let kids = t.people(2, "2018-01-01", false).await;
    let first = w.does("enroll", &[&program], json!({ "person_id": kids[0], "or_wait": true })).await;
    w.does("enroll", &[&program], json!({ "person_id": kids[1], "or_wait": true })).await;
    w.does("passLevel", &[&program], json!({ "person_id": kids[0], "level_id": level })).await;
    w.does("cancelEnrollment", &[&id(&first)], json!({ "reason": "Moving away" })).await;
    let mut camp = splash("Camp");
    camp["capacity"] = json!(10);
    let made = w.does("addProgram", &[], camp).await;
    w.does("addProgramPart", &[&id(&made)], json!({ "name": "Week one", "capacity": 5 })).await;
    w.does("rollSeason", &[&id(&season)], json!({ "name": "Summer", "starts_on": today() + Duration::days(40) })).await;
    let mut over = splash("Big splash");
    over["state"] = json!("cancelled");
    over["reason"] = json!("The pool is closed");
    w.does("changeProgram", &[&program], over).await;

    let season = t.made("/v1/seasons", term("League", "league", -2)).await;
    let league = json!({ "season_id": season["id"], "activity_id": t.class, "name": "Futsal", "capacity": 20, "team_size": 5, "timing": "rolling", "state": "published" });
    let league = id(&t.made("/v1/programs", league).await);
    let who = t.people(4, "1990-01-01", false).await;
    w.does("addTeam", &[&league], json!({ "name": "Rovers", "captain_id": who[0] })).await;
    w.does("addTeam", &[&league], json!({ "name": "Tide", "captain_id": who[1] })).await;
    let team = async |w: &Walk, name: &str| w.sql(&format!("SELECT id::text FROM bookings.team WHERE name = '{name}'")).await;
    let (rovers, tide) = (team(w, "Rovers").await, team(w, "Tide").await);
    let game = w.does("addGame", &[&league], json!({ "home_team_id": rovers, "away_team_id": tide, "starts_local": at(1, "19:00"), "space_id": t.room })).await;
    for (n, states) in [(2, &["playing", "left"][..]), (3, &["declined"][..])] {
        w.does("inviteToTeam", &[&rovers], json!({ "person_id": who[n] })).await;
        let member = w.sql(&format!("SELECT id::text FROM bookings.team_member WHERE person_id = '{}'", who[n])).await;
        for state in states {
            w.does("answerTeamInvite", &[&member], json!({ "state": state })).await;
        }
    }
    if game.is_object() {
        t.went_by(&game).await;
    }
    w.does("setScore", &[&id(&game)], json!({ "home": 3, "away": 1 })).await;
}
