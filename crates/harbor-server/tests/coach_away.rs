//! A coach who is away or sick: the absence is always saved, and the classes are work until somebody settles them.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use std::collections::{HashMap, HashSet};
use std::time::Instant;

macro_rules! measured {
    ($($a:tt)*) => { std::io::Write::write_all(&mut std::io::stderr(), format!("MEASURED {}\n", format!($($a)*)).as_bytes()).unwrap() };
}

use chrono::Duration;
use common::{Browser, with_key, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

const SETTLE: &str = "/v1/schedule/uncovered";

fn day(n: i64) -> String {
    (today() + Duration::days(n)).to_string()
}
fn by(coach: &str) -> Value {
    json!([{ "instructor_id": coach }])
}
fn away(t: &Town, coach: usize) -> String {
    format!("/v1/instructors/{}/away", t.coaches[coach])
}
fn days(from: i64, to: i64) -> Value {
    json!({ "first_day": day(from), "last_day": day(to), "reason": "Flu" })
}
fn names(rows: &Value) -> Vec<&str> {
    rows.as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect()
}
async fn settle(t: &Town, classes: Value) -> Vec<Value> {
    t.made(SETTLE, json!({ "classes": classes })).await["classes"].as_array().unwrap().clone()
}
async fn list(t: &Town) -> Vec<Value> {
    t.get(&format!("{SETTLE}?club_id={}", t.club)).await["classes"].as_array().unwrap().clone()
}
/// Signs somebody in who is this coach.
async fn coach(t: &Town, n: usize) -> Browser {
    Browser::staff(&t.app, "boss@example.com", &[]).await;
    let signed_in = Browser::staff(&t.app, "coach@example.com", &[("Coach", None)]).await;
    t.sql(&format!(
        "UPDATE bookings.instructor SET staff_user_id = (SELECT id FROM platform.staff_user WHERE email = 'coach@example.com') WHERE id = '{}'",
        t.coaches[n]
    ))
    .await
    .unwrap();
    signed_in
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_absence_is_saved_and_taken_back_without_touching_a_class(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(3, "18:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    t.add(&at(5, "18:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    assert_eq!((&s["uncovered"], &s["staff"][0]["away"]), (&json!(false), &json!(false)));

    let saved = t.made(&away(&t, 0), days(3, 3)).await;
    assert_eq!((&saved["uncovered"], &saved["away"]["reason"], &saved["name"]), (&json!(1), &json!("Flu"), &json!("Maya")));
    // Twice over the same days is no mistake: the second may be longer than the first.
    t.made(&away(&t, 0), days(2, 4)).await;
    let now = t.read(&s).await;
    assert_eq!((&now["uncovered"], &now["staff"][0]["away"], &now["version"]), (&json!(true), &json!(true), &s["version"]));
    let table = t.get(&format!("/v1/schedule?club_id={}&from={}&to={}", t.club, day(0), day(6))).await;
    assert_eq!(table["uncovered"], 1);
    assert_eq!(names(&json!(list(&t).await)), ["Row"]);
    assert!(t.events("booking.session_changed").await.is_empty() && t.events("session.changed").await.is_empty());

    let gone = t.get(&format!("/v1/instructors/{}", t.coaches[0])).await["away"].clone();
    for a in gone.as_array().unwrap() {
        t.made(&format!("/v1/instructor-away/{}/end", id(a)), json!({})).await;
    }
    let back = t.read(&s).await;
    assert_eq!((&back["uncovered"], &back["staff"]), (&json!(false), &s["staff"]), "it is theirs again");

    // Hours of a day, and not a minute more.
    let morning = json!({ "first_day": day(3), "last_day": day(3), "to_time": "18:00" });
    assert_eq!(t.made(&away(&t, 0), morning).await["uncovered"], 0);
    let evening = json!({ "first_day": day(3), "last_day": day(3), "from_time": "18:59" });
    assert_eq!(t.made(&away(&t, 0), evening).await["uncovered"], 1);
    t.refused(&away(&t, 0), json!({ "first_day": day(3), "last_day": day(3), "from_time": "18:00", "to_time": "18:00" }), 422).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn why_somebody_is_away_is_for_few_eyes(pool: PgPool) {
    let t = Town::new(pool).await;
    t.made(&away(&t, 0), days(3, 3)).await;
    let path = format!("/v1/instructors/{}", t.coaches[0]);
    let reader = with_key(&t.app, &["schedule.read"]).await;
    let seen = reader.get(&path).await.body["away"][0].clone();
    assert_eq!((seen["starts_at"].is_string(), &seen["reason"]), (true, &Value::Null));
    assert_eq!(reader.get(SETTLE).await.status, 403, "who is free, and why, is for whoever may give a class away");
    assert_eq!(t.get(&path).await["away"][0]["reason"], Value::Null, "a key writes it down and does not read it");
    assert_eq!(with_person(&t.app, &["schedule.read", "schedule.write"]).await.get(&path).await.body["away"][0]["reason"], "Flu");
    let written: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE after::text ILIKE '%flu%'").fetch_one(&t.app.pool).await.unwrap();
    assert_eq!(written, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_preview_names_every_class_and_the_best_for_each(pool: PgPool) {
    let t = Town::new(pool).await;
    let kind = id(&t.made("/v1/qualifications", json!({ "name": "Rowing" })).await);
    let hard = t.activity(json!({ "name": "Row Hard", "qualification_id": kind })).await;
    for c in &t.coaches[..2] {
        t.made(&format!("/v1/instructors/{c}/qualifications"), json!({ "qualification_id": kind })).await;
    }
    let far = id(&t.made("/v1/instructors", json!({ "name": "Abel", "club_ids": [t.other] })).await);
    let maya = by(&t.coaches[0]);
    let one = t.add(&at(3, "09:00"), json!({ "staff": maya })).await;
    t.add(&at(3, "18:00"), json!({ "activity_id": hard, "staff": maya })).await;
    t.add(&at(4, "10:00"), json!({ "club_id": t.other, "staff": maya })).await;
    t.add(&at(3, "09:30"), json!({ "staff": by(&t.coaches[1]) })).await;
    for p in t.members(3).await {
        t.made("/v1/bookings", json!({ "session_id": id(&one), "person_id": p, "or_wait": true })).await;
    }
    let seen = t.get(&format!("{}/preview?first_day={}&last_day={}", away(&t, 0), day(3), day(4))).await;
    assert_eq!((names(&seen["classes"]), &seen["elsewhere"]), (vec!["Row", "Row Hard", "Row"], &json!(0)));
    let row = &seen["classes"][0];
    assert_eq!((&row["absent"][0]["name"], &row["uncovered"], &row["can"], &row["people"]), (&json!("Maya"), &json!(true), &json!(true), &json!(3)));
    assert_eq!(names(&row["coaches"]), ["Ines", "Abel"], "Omar teaches until half past, and the same club comes first");
    assert_eq!((&row["coaches"][0]["why"], &row["coaches"][0]["signs_in"]), (&json!(["here", "few_classes"]), &json!(false)));
    assert_eq!(names(&seen["classes"][1]["coaches"]), ["Omar"], "nobody else is qualified");
    assert_eq!(names(&seen["classes"][2]["coaches"])[0], "Abel", "nobody else is at home there only");
    assert_eq!(t.get(&format!("/v1/instructors/{}", t.coaches[0])).await["away"], json!([]), "nothing was saved");

    // Whoever may not see the other club hears how many there are, and nothing else.
    Browser::staff(&t.app, "boss@example.com", &[]).await;
    let here = Browser::staff(&t.app, "manager@example.com", &[("Club manager", Some(vec![t.club]))]).await;
    let seen = here.get(&format!("{}/preview?first_day={}&last_day={}", away(&t, 0), day(3), day(4))).await.body;
    assert_eq!((names(&seen["classes"]), &seen["elsewhere"]), (vec!["Row", "Row Hard"], &json!(1)));
    assert!(!seen.to_string().contains(&far) && !seen.to_string().contains("Tidewater Foundry"));
    // They may save the absence all the same: it changes no class at the other club.
    assert_eq!(here.post(&away(&t, 0), days(3, 4)).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_are_settled_at_once_and_each_whole_or_not_at_all(pool: PgPool) {
    let t = Town::new(pool).await;
    let maya = by(&t.coaches[0]);
    let mut all = Vec::new();
    for hour in 9..14 {
        all.push(t.add(&at(3, &format!("{hour:02}:00")), json!({ "staff": maya })).await);
    }
    let person = t.members(1).await[0];
    for s in &all {
        t.made("/v1/bookings", json!({ "session_id": id(s), "person_id": person })).await;
    }
    t.add(&at(3, "10:30"), json!({ "club_id": t.club, "staff": by(&t.coaches[1]) })).await;
    t.made(&away(&t, 0), days(3, 3)).await;
    let v: Vec<Value> = futures_util::future::join_all(all.iter().map(|s| t.read(s))).await.iter().map(|s| s["version"].clone()).collect();
    let (omar, ines) = (&t.coaches[1], &t.coaches[2]);
    let said = settle(
        &t,
        json!([
            { "session_id": id(&all[0]), "version": v[0], "action": "assign", "instructor_id": omar, "tell_members": true, "tell_coaches": true },
            { "session_id": id(&all[1]), "version": v[1], "action": "assign", "instructor_id": omar, "tell_members": true },
            { "session_id": id(&all[2]), "version": v[2], "action": "ask", "ask": [ines], "note": "Flu" },
            { "session_id": id(&all[3]), "version": v[3], "action": "cancel", "reason": "Nobody can teach it" },
            { "session_id": id(&all[4]), "version": v[4], "action": "cancel" },
        ]),
    )
    .await;
    let done: Vec<bool> = said.iter().map(|c| c["done"].as_bool().unwrap()).collect();
    assert_eq!(done, [true, false, true, true, false], "{said:?}");
    assert_eq!((&said[0]["coach"], &said[0]["told_members"], &said[0]["told_coaches"]), (&json!("Omar"), &json!(1), &json!(0)), "Omar and Maya cannot sign in");
    assert!(said[1]["why"].as_str().unwrap().starts_with("Omar is teaching Row"), "{}", said[1]);
    assert_eq!((&said[4]["field"], &said[4]["told_members"]), (&json!("reason"), &json!(0)));

    let (given, still, asked, off) = (t.read(&all[0]).await, t.read(&all[1]).await, t.read(&all[2]).await, t.read(&all[3]).await);
    assert_eq!((&given["staff"][0]["name"], &given["staff"][0]["role"], &given["uncovered"]), (&json!("Omar"), &json!("cover"), &json!(false)));
    assert_eq!(given["staff"].as_array().unwrap().len(), 1);
    assert_eq!((&still["staff"][0]["name"], &still["version"], &still["uncovered"]), (&json!("Maya"), &v[1], &json!(true)), "left as it was");
    assert_eq!((asked["staff"][0]["cover_id"].is_string(), &off["state"]), (true, &json!("cancelled")));
    let part: Value =
        sqlx::query_scalar("SELECT after -> 'part_of' FROM platform.audit_log WHERE action = 'cover.given'").fetch_one(&t.app.pool).await.unwrap();
    // Only the one that was ticked tells the people booked. The others say that nobody is told.
    assert_eq!(t.events("booking.session_changed").await.len(), 1);
    assert_eq!(t.events("booking.cancelled").await[0]["tell"], false);
    assert_eq!(t.events("cover.asked").await[0]["tell"], false);
    assert_eq!(
        t.events("session.covered").await,
        [json!({ "club_id": t.club, "session_id": id(&all[0]), "instructor_id": omar, "instead_of": [t.coaches[0]], "part_of": part })]
    );

    // What was left undone is still work, and what was asked for is on the list with whoever was asked.
    let left = list(&t).await;
    assert_eq!(left.len(), 3);
    assert_eq!((&left[1]["asked"][0]["name"], names(&left[1]["absent"])), (&json!("Ines"), vec!["Maya"]));
    let log: Vec<(String, Value)> =
        sqlx::query_as("SELECT action, after FROM platform.audit_log WHERE after ? 'part_of' ORDER BY id").fetch_all(&t.app.pool).await.unwrap();
    let said: Vec<&str> = log.iter().map(|l| l.0.as_str()).collect();
    assert_eq!(said, ["cover.given", "cover.asked", "session.cancelled", "cover.settled"]);
    assert!(log.iter().all(|l| l.1["part_of"] == log[0].1["part_of"]));
    assert_eq!((&log[3].1["count"], &log[0].1["instead_of"]), (&json!(3), &json!("Maya")));

    // Undoing it puts back whoever is away, and tells as few people as doing it did.
    let undo = json!({ "staff": [{ "instructor_id": t.coaches[0], "role": "lead" }], "tell_members": false });
    let undone = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&all[0])), &given["version"], undo).await;
    assert_eq!((undone.status.as_u16(), &undone.body["uncovered"]), (200, &json!(true)), "{}", undone.body);
    assert_eq!(t.events("booking.session_changed").await.len(), 1);
    assert_eq!(t.events("session.covered").await.len(), 1);
    // The coaches hear of a change by hand when that is ticked, and only those it changes something for.
    let back = json!({ "staff": [{ "instructor_id": omar, "role": "lead" }], "tell_members": false, "tell_coaches": true });
    let back = t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&all[0])), &undone.body["version"], back).await;
    assert_eq!(back.status, 200, "{}", back.body);
    let told = t.events("session.covered").await;
    assert_eq!(told[1], json!({ "club_id": t.club, "session_id": id(&all[0]), "instructor_id": omar, "instead_of": [t.coaches[0]] }));
    let same = json!({ "note": "Bring a towel", "tell_coaches": true });
    assert_eq!(t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&all[0])), &back.body["version"], same).await.status, 200);
    assert_eq!(t.events("session.covered").await.len(), 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn of_two_who_settle_the_same_class_the_second_is_told(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(3, "18:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    t.made(&away(&t, 0), days(3, 3)).await;
    let version = &list(&t).await[0]["version"];
    let give = |n: usize| json!({ "classes": [{ "session_id": id(&s), "version": version, "action": "assign", "instructor_id": t.coaches[1 + n % 2] }] });
    let all = futures_util::future::join_all((0..10).map(|n| t.post(SETTLE, give(n)))).await;
    let (won, lost): (Vec<_>, Vec<_>) = all.iter().map(|r| &r.body["classes"][0]).partition(|c| c["done"] == true);
    assert_eq!((won.len(), lost.len()), (1, 9));
    let teaches = format!("{} teaches it now.", won[0]["coach"].as_str().unwrap());
    assert!(lost.iter().all(|c| c["why"] == json!(teaches)), "{lost:?}");

    // The same for a class that was cancelled, and for one others were asked for.
    for (settled, says) in
        [(json!({ "action": "cancel", "reason": "Flood" }), "It was cancelled a moment ago."), (json!({ "action": "ask" }), "Others were asked a moment ago.")]
    {
        let s = t.add(&at(3, "20:00"), json!({})).await;
        let mut first = json!({ "session_id": id(&s), "version": s["version"] });
        let second = json!([{ "session_id": id(&s), "version": s["version"], "action": "assign", "instructor_id": t.coaches[1] }]);
        first.as_object_mut().unwrap().extend(settled.as_object().unwrap().clone());
        assert_eq!(settle(&t, json!([first])).await[0]["done"], true, "{says}");
        assert_eq!(settle(&t, second).await[0]["why"], says);
        // Whoever knows of it may still give the class to somebody, and then nobody is asked any more.
        if settled["action"] == "ask" {
            let known = json!([{ "session_id": id(&s), "version": t.read(&s).await["version"], "action": "assign", "instructor_id": t.coaches[1] }]);
            assert_eq!(settle(&t, known).await[0]["done"], true);
            assert_eq!(t.number("SELECT count(*) FROM bookings.cover_request WHERE state = 'open'").await, 0);
        }
    }
    let twice = json!({ "classes": [{ "session_id": id(&s), "version": 1, "action": "ask" }, { "session_id": id(&s), "version": 1, "action": "ask" }] });
    t.refused(SETTLE, twice, 422).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_coach_says_it_themselves_and_does_nothing_else(pool: PgPool) {
    let t = Town::new(pool).await;
    let maya = coach(&t, 0).await;
    let mine = t.add(&at(3, "18:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    let theirs = t.add(&at(3, "18:00"), json!({ "staff": by(&t.coaches[1]) })).await;
    let seen = maya.get(&format!("{}/preview?first_day={}&last_day={}", away(&t, 0), day(3), day(3))).await.body;
    assert_eq!(
        (&seen["classes"][0]["can"], &seen["classes"][0]["only_ask"], names(&seen["classes"][0]["coaches"])),
        (&json!(true), &json!(true), vec!["Ines"])
    );
    let saved = maya.post(&away(&t, 0), days(3, 3)).await;
    assert_eq!((saved.status.as_u16(), &saved.body["uncovered"]), (200, &json!(1)), "{}", saved.body);
    assert_eq!(maya.get("/v1/my-day").await.body["away"][0]["reason"], "Flu");

    let class = |s: &Value, what: Value| {
        let mut c = json!({ "session_id": id(s), "version": s["version"] });
        c.as_object_mut().unwrap().extend(what.as_object().unwrap().clone());
        json!({ "classes": [c] })
    };
    for (s, what) in [
        (&mine, json!({ "action": "assign", "instructor_id": t.coaches[2] })),
        (&mine, json!({ "action": "cancel", "reason": "Ill" })),
        (&theirs, json!({ "action": "ask" })),
    ] {
        assert_eq!(maya.post(SETTLE, class(s, what)).await.body["classes"][0]["done"], false);
    }
    assert_eq!(maya.post(SETTLE, class(&mine, json!({ "action": "ask" }))).await.body["classes"][0]["done"], true);
    assert_eq!(maya.post(&away(&t, 1), days(3, 3)).await.status, 404, "never for somebody else");
    assert_eq!(maya.get(&format!("{}/preview?first_day={}&last_day={}", away(&t, 1), day(3), day(3))).await.status, 404);
    let own = id(&saved.body["away"]);
    assert_eq!(maya.post(&format!("/v1/instructor-away/{own}/end"), json!({})).await.status, 200);
    let other = id(&t.made(&away(&t, 1), days(5, 5)).await["away"]);
    assert_eq!(maya.post(&format!("/v1/instructor-away/{other}/end"), json!({})).await.status, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_asked_by_name_may_take_it_and_nobody_else(pool: PgPool) {
    let t = Town::new(pool).await;
    let far = id(&t.made("/v1/instructors", json!({ "name": "Abel", "club_ids": [t.other] })).await);
    // Nobody was ever on this one.
    let s = t.add(&at(3, "18:00"), json!({})).await;
    t.add(&at(3, "18:30"), json!({ "staff": by(&t.coaches[1]) })).await;
    let ask = |who: Value| json!([{ "session_id": id(&s), "version": s["version"], "action": "ask", "ask": who }]);
    let busy = settle(&t, ask(json!([far, t.coaches[1]]))).await;
    assert!(busy[0]["why"].as_str().unwrap().starts_with("Omar is teaching Row"), "{busy:?}");
    assert_eq!(t.number("SELECT count(*) FROM bookings.cover_request").await, 0, "nobody is asked when one of them cannot");
    let stranger = settle(&t, ask(json!([Uuid::now_v7()]))).await;
    assert_eq!(stranger[0]["field"], "ask");
    assert_eq!(settle(&t, ask(json!([far]))).await[0]["done"], true);
    let open = t.get(&format!("/v1/cover?club_id={}", t.club)).await[0].clone();
    assert_eq!((names(&open["candidates"]), &open["asked_by"], &open["told"]), (vec!["Abel"], &Value::Null, &json!(false)));
    let take = format!("/v1/cover/{}/take", id(&open));
    t.made(&take, json!({ "instructor_id": far })).await;
    let now = t.read(&s).await;
    assert_eq!((&now["staff"][0]["name"], &now["staff"][0]["role"], &now["uncovered"]), (&json!("Abel"), &json!("lead"), &json!(false)));
    assert_eq!(t.events("cover.taken").await[0]["tell"], false, "whoever asked told nobody");

    // The same by the button on one class, where telling is a choice too.
    for (day, tells) in [(4, None), (5, Some(true))] {
        let s = t.add(&at(day, "18:00"), json!({ "staff": by(&t.coaches[0]) })).await;
        let mut ask = json!({ "instructor_id": t.coaches[0] });
        if let Some(tells) = tells {
            ask["tell_coaches"] = json!(tells);
        }
        let open = t.made(&format!("/v1/schedule/sessions/{}/cover", id(&s)), ask).await;
        assert_eq!(open["told"], tells.is_some());
        t.made(&format!("/v1/cover/{}/take", id(&open)), json!({ "instructor_id": t.coaches[1] })).await;
        for kind in ["cover.asked", "cover.taken", "session.covered"] {
            assert_eq!(t.events(kind).await.last().unwrap()["tell"] == false, tells.is_none(), "{kind}");
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_was_away_is_not_paid_and_whoever_taught_is(pool: PgPool) {
    let t = Town::new(pool).await;
    for c in &t.coaches[..2] {
        let rate = json!({ "basis": "session", "amount_minor": 3_000, "currency": "USD", "starts_on": day(-30) });
        t.made(&format!("/v1/instructors/{c}/rates"), rate).await;
    }
    let mut all = Vec::new();
    for n in 1..4 {
        all.push(t.add(&at(n, "18:00"), json!({ "staff": by(&t.coaches[0]) })).await);
    }
    t.made(&away(&t, 0), days(1, 2)).await;
    let give = json!([{ "session_id": id(&all[0]), "version": t.read(&all[0]).await["version"], "action": "assign", "instructor_id": t.coaches[1] }]);
    assert_eq!(settle(&t, give).await[0]["done"], true);
    // Time passes: one was covered, one nobody taught, and one was taught before somebody wrote down an absence for that day.
    for s in &all {
        t.sql(&format!(
            "UPDATE bookings.session SET starts_at = starts_at - interval '9 days', ends_at = ends_at - interval '9 days', on_date = on_date - 9 WHERE id = '{}'",
            id(s)
        ))
        .await
        .unwrap();
    }
    t.sql("UPDATE bookings.instructor_away SET starts_at = starts_at - interval '9 days', ends_at = ends_at - interval '9 days', created_at = created_at - interval '9 days'")
        .await
        .unwrap();
    t.made(&away(&t, 0), days(-6, -6)).await;
    let rows = t.get(&format!("/v1/payroll?club_id={}&from={}&to={}", t.club, day(-10), day(0))).await;
    let paid: Vec<(&str, &str)> =
        rows.as_array().unwrap().iter().map(|r| (r["instructor"].as_str().unwrap(), &r["starts_local"].as_str().unwrap()[..10])).collect();
    let (first, third) = (day(-8), day(-6));
    assert_eq!(paid, [("Maya", third.as_str()), ("Omar", first.as_str())]);
    let report = t.get(&format!("/v1/reports/coaches?from={}&to={}", day(-9), day(-3))).await;
    assert_eq!(report["total"]["minutes"], 120, "the reports count what payroll pays");
    let behind = t.get(&format!("/v1/reports/rows/page?number=taught&from={}&day={}&by=coach&key={}", day(-9), day(-3), t.coaches[0])).await;
    assert_eq!(behind["rows"].as_array().unwrap().len(), 1);

    // Coming back sooner never pays for what was missed. Only a manager says that an absence that is over was a mistake.
    let missed = id(&all[1]);
    let paid_for_missed = async || {
        let rows = t.get(&format!("/v1/payroll?club_id={}&from={}&to={}", t.club, day(-10), day(0))).await;
        rows.as_array().unwrap().iter().any(|r| r["session_id"] == json!(missed))
    };
    t.sql("UPDATE bookings.instructor_away SET ends_at = now() + interval '1 day' WHERE created_at < now() - interval '8 days'").await.unwrap();
    let absence: String = sqlx::query_scalar("SELECT id::text FROM bookings.instructor_away ORDER BY created_at LIMIT 1").fetch_one(&t.app.pool).await.unwrap();
    let end = format!("/v1/instructor-away/{absence}/end");
    let maya = coach(&t, 0).await;
    assert_eq!(maya.post(&end, json!({})).await.status, 200);
    assert!(!paid_for_missed().await);
    assert_eq!(maya.post(&end, json!({})).await.status, 409);
    assert!(!paid_for_missed().await);
    t.made(&end, json!({})).await;
    assert!(paid_for_missed().await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_weekly_class_made_during_an_absence_is_still_theirs(pool: PgPool) {
    let t = Town::new(pool).await;
    t.made(&away(&t, 0), days(0, 60)).await;
    let first = today() + Duration::days(7);
    let weekday = chrono::Datelike::weekday(&first).number_from_monday();
    let weekly = json!({
        "activity_id": t.class, "club_id": t.club, "weekdays": [weekday], "at_time": "18:00", "starts_on": first, "weeks_ahead": 4, "publishes": true, "staff": by(&t.coaches[0]),
    });
    let made = t.made("/v1/schedule/patterns", weekly).await;
    assert_eq!(made["gaps"], json!([]), "{made}");
    let left = list(&t).await;
    assert_eq!((names(&left[0]["absent"]), &left[0]["uncovered"]), (vec!["Maya"], &json!(true)));
    let gone = t.get(&format!("/v1/instructors/{}", t.coaches[0])).await["away"][0].clone();
    t.made(&format!("/v1/instructor-away/{}/end", id(&gone)), json!({})).await;
    assert!(list(&t).await.is_empty());
}

/// The classes of a big club: 180 coaches, 900 classes in a week, and coaches who also teach at a second club.
async fn big(t: &Town, ahead: i64) {
    t.sql(&format!(
        "WITH q AS (INSERT INTO bookings.qualification_kind (id, name) SELECT gen_random_uuid(), 'Kind ' || n FROM generate_series(1, 6) n RETURNING id, name),
           a AS (INSERT INTO bookings.activity (id, group_id, kind, name, minutes, capacity, rule_id, qualification_id, qualification_level)
             SELECT gen_random_uuid(), '{group}', 'class', 'Class ' || n, 60, 20, (SELECT rule_id FROM bookings.activity WHERE id = '{class}'), (SELECT id FROM q WHERE name = 'Kind ' || (1 + n % 6)), 1
             FROM generate_series(1, 30) n RETURNING id)
         SELECT 1 FROM a;
         INSERT INTO bookings.instructor (id, name) SELECT gen_random_uuid(), 'Coach ' || lpad(n::text, 3, '0') FROM generate_series(1, 180) n;
         INSERT INTO bookings.instructor_club (instructor_id, club_id) SELECT id, '{club}' FROM bookings.instructor WHERE name LIKE 'Coach %';
         INSERT INTO bookings.instructor_club (instructor_id, club_id) SELECT id, '{other}' FROM bookings.instructor WHERE name LIKE 'Coach %5';
         INSERT INTO bookings.instructor_qualification (id, instructor_id, qualification_id, level)
           SELECT gen_random_uuid(), i.id, k.id, 1 FROM bookings.instructor i, bookings.qualification_kind k WHERE i.name LIKE 'Coach %' AND (right(i.name, 3)::int + right(k.name, 1)::int) % 3 = 0;
         INSERT INTO bookings.session (id, activity_id, club_id, starts_at, ends_at, on_date, capacity, waitlist_size, turnover_minutes, state, published_at)
           SELECT gen_random_uuid(), (SELECT id FROM bookings.activity WHERE name = 'Class ' || (1 + ((d + 56) * 7 + n) % 30)), '{club}', s, s + interval '1 hour', (s AT TIME ZONE 'America/New_York')::date, 20, 5, 0, 'published', now()
           FROM generate_series(-56, {ahead}) d, generate_series(0, 128) n,
             LATERAL (SELECT ((current_date + d) + make_interval(hours => 6 + n % 15)) AT TIME ZONE 'America/New_York' AS s) x;
         INSERT INTO bookings.session_staff (id, session_id, instructor_id, role)
           SELECT gen_random_uuid(), s.id, i.id, 'lead' FROM (SELECT id, on_date, row_number() OVER (PARTITION BY starts_at ORDER BY id) + 12 * extract(hour FROM starts_at)::int AS n FROM bookings.session) s
           JOIN bookings.instructor i ON i.name = 'Coach ' || lpad((1 + s.n % 180)::text, 3, '0') WHERE s.n % 40 <> 0;
         ANALYZE;",
        group = t.group,
        class = t.class,
        club = t.club,
        other = t.other,
    ))
    .await
    .unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_big_club_does_not_wait_and_every_suggestion_can_be_taken(pool: PgPool) {
    let t = Town::new(pool).await;
    big(&t, 20).await;
    let week = t.number("SELECT count(*) FROM bookings.session WHERE on_date BETWEEN current_date + 1 AND current_date + 7").await;
    assert!(week >= 900, "{week}");
    let who: String = sqlx::query_scalar("SELECT id::text FROM bookings.instructor WHERE name = 'Coach 074'").fetch_one(&t.app.pool).await.unwrap();
    let reads = [
        ("preview of a week", format!("/v1/instructors/{who}/away/preview?first_day={}&last_day={}", day(1), day(7))),
        ("classes to settle in two weeks", format!("{SETTLE}?club_id={}", t.club)),
        ("a week of the timetable", format!("/v1/schedule?club_id={}&from={}&to={}", t.club, day(1), day(7))),
    ];
    for (what, path) in reads {
        t.get(&path).await;
        let mut took: Vec<u128> = Vec::new();
        for _ in 0..5 {
            let began = Instant::now();
            t.get(&path).await;
            took.push(began.elapsed().as_millis());
        }
        took.sort();
        measured!("{what}: {} ms, {took:?}", took[2]);
    }

    // The first choice for every class at once, without giving a reason.
    t.made(&format!("/v1/instructors/{who}/away"), days(1, 20)).await;
    let left = list(&t).await;
    assert!(left.len() > 40, "{}", left.len());
    let classes: Vec<Value> = left
        .iter()
        .filter(|c| c["coaches"][0].is_object())
        .take(50)
        .map(|c| json!({ "session_id": c["session_id"], "version": c["version"], "action": "assign", "instructor_id": c["coaches"][0]["id"] }))
        .collect();
    assert!(classes.len() > 40, "{}", classes.len());
    let began = Instant::now();
    let said = settle(&t, json!(classes)).await;
    measured!("{} classes settled in {} ms", said.len(), began.elapsed().as_millis());
    let refused: Vec<&Value> = said.iter().filter(|c| c["done"] != true).collect();
    assert!(refused.is_empty(), "{refused:?}");
}

/// 200 in parts of 50, where every other one was changed by somebody in the meantime.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn of_two_hundred_settled_in_parts_each_is_whole_or_untouched(pool: PgPool) {
    let t = Town::new(pool).await;
    big(&t, 20).await;
    let ill: Vec<String> =
        sqlx::query_scalar("SELECT id::text FROM bookings.instructor WHERE name BETWEEN 'Coach 060' AND 'Coach 083'").fetch_all(&t.app.pool).await.unwrap();
    for who in &ill {
        t.made(&format!("/v1/instructors/{who}/away"), days(1, 20)).await;
    }
    let (mut busy, mut classes) = (HashSet::new(), Vec::new());
    let left = t.get(&format!("{SETTLE}?club_id={}&to={}", t.club, day(20))).await;
    measured!("{} of {} classes on the list", left["classes"].as_array().unwrap().len(), left["total"]);
    for c in left["classes"].as_array().unwrap() {
        let free = c["coaches"].as_array().unwrap().iter().find(|w| busy.insert(format!("{} {}", w["id"], c["starts_local"])));
        if let Some(coach) = free {
            classes.push(json!({ "session_id": c["session_id"], "version": c["version"], "action": "assign", "instructor_id": coach["id"] }));
        }
    }
    classes.truncate(200);
    assert_eq!(classes.len(), 200);
    let stale: Vec<String> = classes.iter().skip(1).step_by(2).map(|c| c["session_id"].as_str().unwrap().into()).collect();
    t.sql(&format!("UPDATE bookings.session SET version = version + 1 WHERE id IN ('{}')", stale.join("', '"))).await.unwrap();
    let staffed = async || -> HashMap<String, String> {
        let on: Vec<(String, String)> = sqlx::query_as("SELECT session_id::text, instructor_id::text FROM bookings.session_staff WHERE removed_at IS NULL")
            .fetch_all(&t.app.pool)
            .await
            .unwrap();
        on.into_iter().collect()
    };
    let before = staffed().await;
    t.refused(SETTLE, json!({ "classes": classes[..51] }), 422).await;
    let mut said = Vec::new();
    for part in classes.chunks(50) {
        let began = Instant::now();
        let r = t.made(SETTLE, json!({ "classes": part })).await;
        measured!("50 classes, half of them refused: {} ms", began.elapsed().as_millis());
        assert_eq!((&r["done"], &r["refused"]), (&json!(25), &json!(25)));
        said.extend(r["classes"].as_array().unwrap().clone());
    }
    let now = staffed().await;
    let mut again = Vec::new();
    for (sent, answer) in classes.iter().zip(&said) {
        let id = sent["session_id"].as_str().unwrap();
        assert_eq!(answer["session_id"], id, "in the order they were sent");
        let given = now.get(id).map(String::as_str) == sent["instructor_id"].as_str();
        assert_eq!((given, &answer["done"], answer["why"].is_null()), (!stale.contains(&id.to_string()), &json!(given), given), "{answer}");
        if !given {
            assert_eq!(now.get(id), before.get(id), "it is as it was");
            let mut sent = sent.clone();
            sent["version"] = json!(sent["version"].as_i64().unwrap() + 1);
            again.push(sent);
        }
    }
    assert_eq!((t.events("session.covered").await.len(), t.number("SELECT count(*) FROM platform.audit_log WHERE action = 'cover.given'").await), (100, 100));
    for part in again.chunks(50) {
        let began = Instant::now();
        assert_eq!(t.made(SETTLE, json!({ "classes": part })).await["done"], 50);
        measured!("50 classes settled: {} ms", began.elapsed().as_millis());
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_who_takes_a_class_and_one_who_gives_it_away_never_both_have_it(pool: PgPool) {
    let t = Town::new(pool).await;
    for round in 0..4 {
        let s = t.add(&at(3 + round, "18:00"), json!({ "staff": by(&t.coaches[0]) })).await;
        t.made(&away(&t, 0), days(3 + round, 3 + round)).await;
        let ask = json!([{ "session_id": id(&s), "version": s["version"], "action": "ask" }]);
        assert_eq!(settle(&t, ask).await[0]["done"], true);
        let open = t.get(&format!("/v1/cover?club_id={}", t.club)).await[0].clone();
        assert_eq!(names(&open["candidates"]), ["Ines", "Omar"]);
        let (take, version) = (format!("/v1/cover/{}/take", id(&open)), t.read(&s).await["version"].clone());
        let give = json!({ "classes": [{ "session_id": id(&s), "version": version, "action": "assign", "instructor_id": t.coaches[2] }] });
        let (omar, ines, given) = futures_util::join!(
            t.post(&take, json!({ "instructor_id": t.coaches[1] })),
            t.post(&take, json!({ "instructor_id": t.coaches[2] })),
            t.post(SETTLE, give)
        );
        let took = [omar.status == 200, ines.status == 200, given.body["classes"][0]["done"] == true];
        assert_eq!(took.iter().filter(|w| **w).count(), 1, "{} {} {}", omar.body, ines.body, given.body);
        let now = t.read(&s).await;
        let who = if took[0] { "Omar" } else { "Ines" };
        assert_eq!((names(&now["staff"]), &now["uncovered"]), (vec![who], &json!(false)));
        if !took[2] {
            assert_eq!(given.body["classes"][0]["why"], json!(format!("{who} teaches it now.")));
        }
        assert_eq!(t.number("SELECT count(*) FROM bookings.cover_request WHERE state = 'open'").await, 0);
        assert_eq!(t.events("session.covered").await.len(), round as usize + 1);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_away_too_is_not_suggested_and_cannot_be_given_the_class(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(3, "18:00"), json!({ "staff": by(&t.coaches[0]) })).await;
    t.made(&away(&t, 0), days(3, 3)).await;
    assert_eq!(names(&list(&t).await[0]["coaches"]), ["Ines", "Omar"]);
    // Ines falls ill while somebody still has the list with that name on the screen.
    let ill = t.made(&away(&t, 2), json!({ "first_day": day(3), "last_day": day(3), "from_time": "18:30", "reason": "Flu" })).await;
    assert_eq!(ill["uncovered"], 0);
    let version = list(&t).await[0]["version"].clone();
    let class = |what: Value| {
        let mut c = json!({ "session_id": id(&s), "version": version });
        c.as_object_mut().unwrap().extend(what.as_object().unwrap().clone());
        json!([c])
    };
    for what in [json!({ "action": "assign", "instructor_id": t.coaches[2] }), json!({ "action": "ask", "ask": [t.coaches[1], t.coaches[2]] })] {
        let said = settle(&t, class(what)).await[0].clone();
        assert!(said["done"] == false && said["why"].as_str().unwrap().starts_with("Ines is away"), "{said}");
        assert!(!said.to_string().contains("Flu"));
    }
    assert_eq!(names(&list(&t).await[0]["coaches"]), ["Omar"]);
    assert_eq!(settle(&t, class(json!({ "action": "ask" }))).await[0]["done"], true);
    let open = t.get(&format!("/v1/cover?club_id={}", t.club)).await[0].clone();
    assert_eq!(names(&open["candidates"]), ["Omar"]);
    // Asked first and ill after: they cannot take it any more.
    t.made(&away(&t, 1), days(3, 3)).await;
    let late = t.post(&format!("/v1/cover/{}/take", id(&open)), json!({ "instructor_id": t.coaches[1] })).await;
    assert!(late.status == 409 && late.body["detail"].as_str().unwrap().starts_with("Omar is away"), "{}", late.body);
    assert_eq!(names(&t.read(&s).await["staff"]), ["Maya"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_at_another_club_counts_by_the_moment_and_not_by_the_clock(pool: PgPool) {
    let t = Town::new(pool).await;
    // Four in the afternoon in Denver is six in the evening in New York.
    t.add(&at(3, "16:00"), json!({ "club_id": t.other, "staff": by(&t.coaches[1]) })).await;
    t.add(&at(3, "18:00"), json!({ "club_id": t.other, "staff": by(&t.coaches[2]) })).await;
    let s = t.add(&at(3, "18:30"), json!({ "staff": by(&t.coaches[0]) })).await;
    t.made(&away(&t, 0), days(3, 3)).await;
    let row = list(&t).await[0].clone();
    assert_eq!((names(&row["coaches"]), &row["more"]), (vec![], &json!(0)), "Ines would have half an hour to get to Denver");
    let give = |n: usize| json!([{ "session_id": id(&s), "version": s["version"], "action": "assign", "instructor_id": t.coaches[n] }]);
    let said = settle(&t, give(1)).await[0].clone();
    assert_eq!(said["done"], false);
    let why = said["why"].as_str().unwrap();
    assert!(why.starts_with("Omar is teaching Row at Tidewater Foundry, 18:00 to 19:00"), "{why}");
    assert_eq!(settle(&t, give(2)).await[0]["done"], true, "a person may know better how long the way is");
}

/// The next days on which the clocks in New York go forward and back.
fn changes() -> [i64; 2] {
    let zone = harbor::schedule::time::zone("America/New_York").unwrap();
    let long = |n: i64| {
        let day = today() + Duration::days(n);
        let (from, to) = harbor::schedule::time::span(zone, day, day);
        (to - from).num_hours()
    };
    [23, 25].map(|hours| (2..370).find(|n| long(*n) == hours).unwrap())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_absence_keeps_to_the_days_of_the_club_when_the_clocks_change(pool: PgPool) {
    let t = Town::new(pool).await;
    let hours = [("00:00", "03:00"), ("08:00", "10:00")].map(|(from, to)| json!({ "club_id": t.club, "weekday": 7, "from": from, "to": to }));
    let set = t.staff.send("PUT", &format!("/v1/instructors/{}/hours", t.coaches[1]), Some(json!({ "hours": hours }))).await;
    assert_eq!(set.status, 200, "{}", set.body);
    for n in changes() {
        let maya = by(&t.coaches[0]);
        t.add(&at(n - 1, "23:00"), json!({ "staff": maya })).await;
        t.add(&at(n, "00:00"), json!({ "staff": maya })).await;
        t.add(&at(n, "09:00"), json!({ "staff": maya })).await;
        t.add(&at(n, "23:00"), json!({ "staff": maya })).await;
        t.add(&at(n + 1, "00:00"), json!({ "staff": maya })).await;
        let seen = t.get(&format!("{}/preview?first_day={}&last_day={}", away(&t, 0), day(n), day(n))).await;
        assert_eq!((&seen["starts_local"], &seen["ends_local"]), (&json!(at(n, "00:00")), &json!(at(n + 1, "00:00"))));
        let classes = seen["classes"].as_array().unwrap();
        let starts: Vec<&str> = classes.iter().map(|c| &c["starts_local"].as_str().unwrap()[11..]).collect();
        assert_eq!(starts, ["00:00", "09:00", "23:00"]);
        let within = |c: &Value| {
            let omar = c["coaches"].as_array().unwrap().iter().find(|c| c["name"] == "Omar").unwrap().clone();
            let has = |w: &str| omar["why"].as_array().unwrap().iter().any(|x| x == w);
            assert!(has("within_hours") != has("outside_hours"), "{omar}");
            has("within_hours")
        };
        assert_eq!(classes.iter().map(within).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(names(&classes[2]["coaches"]), ["Ines", "Omar"], "outside the hours set comes last and is not left out");
        assert_eq!(t.made(&away(&t, 0), days(n, n)).await["uncovered"], 3);
        // Two hours on the clock in the night of the change, which last one hour or three.
        let night = t.add(&at(n, "01:00"), json!({ "minutes": if n == changes()[0] { 60 } else { 180 } })).await;
        let now = t.get(&format!("{SETTLE}?club_id={}&from={}&to={}", t.club, day(n), day(n))).await;
        let row = now["classes"].as_array().unwrap().iter().find(|c| c["session_id"] == night["id"]).unwrap().clone();
        assert!(within(&row), "{row}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_year_away_at_a_big_club_is_looked_at_in_one_go(pool: PgPool) {
    let t = Town::new(pool).await;
    big(&t, 366).await;
    let who: String = sqlx::query_scalar("SELECT id::text FROM bookings.instructor WHERE name = 'Coach 074'").fetch_one(&t.app.pool).await.unwrap();
    let path = format!("/v1/instructors/{who}/away/preview?first_day={}&last_day={}", day(1), day(365));
    let mut took: Vec<u128> = Vec::new();
    let mut seen = Value::Null;
    for _ in 0..4 {
        let began = Instant::now();
        seen = t.get(&path).await;
        took.push(began.elapsed().as_millis());
    }
    let classes = seen["classes"].as_array().unwrap();
    took.sort();
    measured!("preview of a year, {} classes: {} ms, {took:?}", classes.len(), took[1]);
    assert!(classes.len() > 200, "{}", classes.len());
    assert!(classes.iter().all(|c| c["coaches"][0].is_object()));
}
