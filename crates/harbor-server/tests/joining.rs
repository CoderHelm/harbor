//! Two records of one person become one, and what both had in the schedule is there once.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use chrono::Duration;
use common::{Client, with_person};
use harbor::schedule::outside::{self, OutsideBooking, Ref};
use harbor::schedule::sessions::Make;
use harbor::schedule::{By, time};
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

struct Desk {
    town: Town,
    desk: Client,
}

impl Desk {
    async fn open(pool: PgPool) -> Self {
        let town = Town::new(pool).await;
        let desk = with_person(&town.app, &["people.read", "people.write"]).await;
        Self { town, desk }
    }
    async fn look(&self, keep: Uuid, gone: Uuid) -> Value {
        let r = self.desk.get(&format!("/v1/people/{keep}/merge/{gone}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }
    async fn join(&self, keep: Uuid, gone: Uuid) -> (u16, Value) {
        let both = self.look(keep, gone).await;
        let mut client = Client::new(&self.town.app);
        client.headers = self.desk.headers.clone();
        let r = client
            .with("if-match", &format!("\"{}\"", both["keep"]["version"]))
            .with("idempotency-key", &Uuid::now_v7().to_string())
            .send(
                "POST",
                &format!("/v1/people/{keep}/merge"),
                Some(json!({ "other_id": gone, "other_version": both["other"]["version"], "reason": "Same card" })),
            )
            .await;
        (r.status.as_u16(), r.body)
    }
    /// Makes them one, and checks what must hold after every merge.
    async fn joined(&self, keep: Uuid, gone: Uuid) {
        let (status, body) = self.join(keep, gone).await;
        assert_eq!(status, 200, "{body}");
        let t = &self.town;
        for table in ["booking", "enrolment"] {
            let sql = format!("SELECT count(*) FROM bookings.{table} WHERE person_id = $1 OR booked_by_id = $1");
            let (left,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(gone).fetch_one(&t.app.pool).await.unwrap();
            assert_eq!(left, 0, "every {table} moved");
        }
        for (what, wrong) in [
            (
                "places",
                "SELECT count(*) FROM bookings.session s WHERE (taken, waiting) <> (SELECT count(*) FILTER (WHERE state IN ('booked', 'attended', 'no_show')), count(*) FILTER (WHERE state = 'waiting') FROM bookings.booking WHERE session_id = s.id)",
            ),
            (
                "enrollments",
                "SELECT count(*) FROM bookings.offering o WHERE (taken, waiting) <> (SELECT count(*) FILTER (WHERE state = 'enrolled'), count(*) FILTER (WHERE state = 'waiting') FROM bookings.enrolment WHERE offering_id = o.id)",
            ),
            (
                "parts",
                "SELECT count(*) FROM bookings.offering_part p WHERE taken <> (SELECT count(*) FROM bookings.enrolment_part x JOIN bookings.enrolment e ON e.id = x.enrolment_id WHERE x.part_id = p.id AND e.state = 'enrolled')",
            ),
            ("packs", "SELECT count(*) FROM bookings.pack p WHERE used <> (SELECT count(*) FROM bookings.booking WHERE pack_id = p.id AND pack_used)"),
        ] {
            assert_eq!(t.number(wrong).await, 0, "{what} are counted right");
        }
    }
}

async fn book(t: &Town, s: &Value, p: Uuid) -> Value {
    t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": p, "or_wait": true })).await
}
/// Who has a place, and who waits, in order.
async fn who(t: &Town, s: &Value) -> (Vec<Uuid>, Vec<Uuid>) {
    let now = t.read(s).await;
    let ids = |list: &str| now[list].as_array().unwrap().iter().map(|r| r["person_id"].as_str().unwrap().parse().unwrap()).collect();
    (ids("roster"), ids("waitlist"))
}
fn has(list: &Value, words: &str) -> bool {
    list.as_array().unwrap().iter().any(|t| t.as_str().unwrap().contains(words))
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_places_in_one_class_become_one_and_the_next_in_line_moves_up(pool: PgPool) {
    let d = Desk::open(pool).await;
    let t = &d.town;
    let (keep, next) = (t.members(1).await[0], t.members(1).await[0]);
    let gone = t.people(1, "1990-05-06", false).await[0];
    let pack = "INSERT INTO bookings.pack (id, person_id, entitlement, name, sessions) VALUES (gen_random_uuid(), '{}', 'classes', 'Pack', 3)";
    t.sql(&pack.replace("{}", &gone.to_string())).await.unwrap();
    let s = t.add(&at(3, "18:00"), json!({})).await;
    let (kept, given) = (book(t, &s, keep).await, book(t, &s, gone).await);
    assert_eq!(given["covered_by"], "pack");
    book(t, &s, next).await;
    assert_eq!(who(t, &s).await.1, [next]);

    let both = d.look(keep, gone).await;
    assert_eq!(both["stops"], json!([]));
    assert_eq!(
        both["settles"],
        json!([format!("Both are booked into Row on {}. One spot is released. The session is returned to the pack.", today() + Duration::days(3))])
    );
    d.joined(keep, gone).await;
    let (roster, waitlist) = who(t, &s).await;
    assert!(roster.len() == 2 && roster.contains(&keep) && roster.contains(&next) && waitlist.is_empty(), "{roster:?} {waitlist:?}");
    assert_eq!(t.number("SELECT sum(used)::bigint FROM bookings.pack").await, 0);
    let told = t.events("booking.cancelled").await;
    assert_eq!((told.len(), told[0]["person_id"].clone(), told[0]["kept_id"].clone()), (1, json!(keep), kept["id"].clone()));
    assert_eq!(t.events("booking.promoted").await.len(), 1);
    // The other pack is theirs now and pays for the next class.
    assert_eq!(t.number("SELECT count(*) FROM bookings.pack p JOIN people.person x ON x.id = p.person_id WHERE x.merged_into IS NULL").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn on_the_waitlist_the_earlier_place_in_line_is_kept(pool: PgPool) {
    let d = Desk::open(pool).await;
    let t = &d.town;
    let small = t.activity(json!({ "name": "Small", "capacity": 1, "waitlist_size": 5 })).await;
    let mut p = Vec::new();
    for _ in 0..4 {
        p.push(t.members(1).await[0]);
    }
    let [first, between, keep, gone] = p[..] else { panic!() };
    let s = t.add(&at(3, "18:00"), json!({ "activity_id": small })).await;
    for x in [first, gone, between, keep] {
        book(t, &s, x).await;
    }
    // In another class one has the place and the other waits for it.
    let other = t.add(&at(4, "18:00"), json!({ "activity_id": small })).await;
    for x in [gone, between, keep] {
        book(t, &other, x).await;
    }
    let both = d.look(keep, gone).await;
    assert!(has(&both["settles"], "The earlier place in line is kept") && has(&both["settles"], "The place is kept"), "{both}");
    d.joined(keep, gone).await;
    assert_eq!(who(t, &s).await, (vec![first], vec![keep, between]));
    assert_eq!(who(t, &other).await, (vec![keep], vec![between]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_happened_in_a_class_stays_known_and_is_not_charged_twice(pool: PgPool) {
    let d = Desk::open(pool).await;
    let t = &d.town;
    let (keep, gone) = (t.members(1).await[0], t.members(1).await[0]);
    let (one, two) = (t.add(&at(1, "08:00"), json!({})).await, t.add(&at(1, "10:00"), json!({})).await);
    let mut marks = Vec::new();
    for (s, states) in [(&one, ["no_show", "attended"]), (&two, ["attended", "attended"])] {
        for (who, state) in [keep, gone].into_iter().zip(states) {
            marks.push((id(s), json!({ "marks": [{ "booking_id": book(t, s, who).await["id"], "state": state }] })));
        }
        // Two hours apart, so that both can be put into the past.
        let sql = "UPDATE bookings.session SET starts_at = now() - interval '9 hours' + ($h$ || ' hours')::interval, ends_at = now() - interval '8 hours' + ($h$ || ' hours')::interval WHERE id = '{}'";
        t.sql(&sql.replace("$h$", if s == &one { "'0'" } else { "'2'" }).replace("{}", &id(s))).await.unwrap();
    }
    for (s, mark) in marks {
        t.made(&format!("/v1/schedule/sessions/{s}/attendance"), mark).await;
    }
    assert!(has(&d.look(keep, gone).await["doubts"], "Both attended Row"), "two people may have been there");
    d.joined(keep, gone).await;
    for s in [&one, &two] {
        let roster = t.read(s).await["roster"].clone();
        assert_eq!(roster.as_array().unwrap().len(), 1);
        assert_eq!((roster[0]["person_id"].clone(), roster[0]["state"].clone(), roster[0]["penalty"].clone()), (json!(keep), json!("attended"), Value::Null));
    }
    assert_eq!(t.number("SELECT count(*) FROM bookings.booking WHERE penalty IS NOT NULL OR fee_minor IS NOT NULL").await, 0);
}

async fn season(t: &Town, kind: &str) -> Value {
    let (from, to) = (today() - Duration::days(1), today() + Duration::days(27));
    t.made("/v1/seasons", json!({ "club_id": t.club, "kind": kind, "name": "Now", "starts_on": from, "ends_on": to, "state": "published" })).await
}
async fn program(t: &Town, kind: &str, with: Value) -> Value {
    let mut body = json!({ "season_id": season(t, kind).await["id"], "activity_id": t.class, "capacity": 2, "waitlist_size": 2, "timing": "rolling", "state": "published" });
    for (k, v) in with.as_object().unwrap() {
        body[k] = v.clone();
    }
    t.made("/v1/programs", body).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_enrollment_is_left_with_the_parts_of_both(pool: PgPool) {
    let d = Desk::open(pool).await;
    let t = &d.town;
    let p = program(t, "camp", json!({ "name": "Camp" })).await;
    let mut now = Value::Null;
    for (name, choice) in [("Week one", Value::Null), ("Week two", Value::Null), ("Climb", json!("Afternoon")), ("Paint", json!("Afternoon"))] {
        now = t.made(&format!("/v1/programs/{}/parts", id(&p)), json!({ "name": name, "choice": choice })).await;
    }
    let part = |name: &str| now["parts"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["id"].clone();
    let one = t.add(&at(3, "09:00"), json!({ "offering_id": p["id"], "part_id": part("Week one") })).await;
    let two = t.add(&at(10, "09:00"), json!({ "offering_id": p["id"], "part_id": part("Week two") })).await;
    let kids = t.people(4, "2018-01-01", false).await;
    let [keep, gone, next, last] = kids[..] else { panic!() };
    let path = format!("/v1/programs/{}/enrolments", id(&p));
    let ask = |kid: Uuid, names: &[&str]| json!({ "person_id": kid, "part_ids": names.iter().map(|n| part(n)).collect::<Vec<_>>(), "or_wait": true });
    t.made(&path, ask(keep, &["Week one", "Climb"])).await;
    let second = t.made(&path, ask(gone, &["Week two", "Paint"])).await;
    assert_eq!(t.made(&path, ask(next, &["Week two", "Climb"])).await["state"], "waiting");

    // Two answers to one choice are for a person to settle, in the program that is named.
    let stop = d.look(keep, gone).await["stops"][0].clone();
    assert_eq!((stop["program_id"].clone(), stop["person_id"].clone()), (p["id"].clone(), Value::Null));
    let (status, body) = d.join(keep, gone).await;
    assert_eq!((status, body["detail"].clone()), (409, stop["text"].clone()));
    t.made(&format!("/v1/enrolments/{}/cancel", id(&second)), json!({})).await;
    let waiting = t.made(&path, ask(gone, &["Week two", "Climb"])).await;
    assert_eq!(waiting["state"], "waiting", "the next child has the place now");
    assert_eq!(d.look(keep, gone).await["stops"][0]["program_id"], p["id"], "one is in and the other waits for another week");
    let roster = t.get(&format!("/v1/programs/{}", id(&p))).await["enrolments"].clone();
    let theirs = roster.as_array().unwrap().iter().find(|e| e["person_id"] == json!(next)).unwrap().clone();
    t.made(&format!("/v1/enrolments/{}/cancel", id(&theirs)), json!({})).await;

    // Both are in now, with different weeks and the same afternoon.
    t.made(&path, ask(last, &["Week one", "Paint"])).await;
    assert!(has(&d.look(keep, gone).await["settles"], "with the parts of both"));
    d.joined(keep, gone).await;
    let now = t.get(&format!("/v1/programs/{}", id(&p))).await;
    assert_eq!((now["taken"].clone(), now["waiting"].clone()), (json!(2), json!(0)), "the place that came free went to the one waiting");
    let mine = now["enrolments"].as_array().unwrap().iter().find(|e| e["person_id"] == json!(keep)).unwrap().clone();
    assert_eq!(mine["part_ids"].as_array().unwrap().len(), 3);
    assert_eq!((who(t, &one).await.0.len(), who(t, &two).await.0), (2, vec![keep]));
    let astray = t
        .number("SELECT count(*) FROM bookings.booking b JOIN bookings.enrolment e ON e.id = b.enrolment_id WHERE b.state = 'booked' AND e.state = 'cancelled'")
        .await;
    assert_eq!(astray, 0, "every place belongs to the enrollment that is left");
    // Ending it gives back both weeks.
    t.made(&format!("/v1/enrolments/{}/cancel", id(&mine)), json!({})).await;
    assert_eq!(who(t, &two).await.0, Vec::<Uuid>::new());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_player_is_on_one_team_once(pool: PgPool) {
    let d = Desk::open(pool).await;
    let t = &d.town;
    let p = program(t, "league", json!({ "name": "Futsal", "capacity": 20, "team_size": 4 })).await;
    let people = t.people(3, "1990-01-01", false).await;
    let [keep, gone, rival] = people[..] else { panic!() };
    let path = format!("/v1/programs/{}", id(&p));
    let mut teams = Vec::new();
    for (name, captain) in [("Rovers", gone), ("Tide", rival)] {
        let table = t.made(&format!("{path}/teams"), json!({ "name": name, "captain_id": captain })).await;
        teams.push(id(table.as_array().unwrap().iter().find(|x| x["name"] == name).unwrap()));
    }
    let game = t.made(&format!("{path}/games"), json!({ "home_team_id": teams[0], "away_team_id": teams[1], "starts_local": at(1, "19:00") })).await;
    let play = async |team: &str| {
        let table = t.made(&format!("/v1/teams/{team}/invites"), json!({ "person_id": keep })).await;
        let players = table.as_array().unwrap().iter().find(|x| x["id"] == team).unwrap()["players"].clone();
        let member = id(players.as_array().unwrap().iter().find(|x| x["person_id"] == json!(keep)).unwrap());
        t.made(&format!("/v1/team-members/{member}/answer"), json!({ "state": "playing" })).await;
        member
    };
    let member = play(&teams[1]).await;
    let stop = d.look(keep, gone).await["stops"][0].clone();
    assert_eq!(
        (stop["text"].clone(), stop["program_id"].clone()),
        (json!("In Futsal one plays for Tide and the other for Rovers. Remove one of them from their team first."), p["id"].clone())
    );
    assert_eq!(d.join(keep, gone).await.0, 409);
    t.made(&format!("/v1/team-members/{member}/answer"), json!({ "state": "left" })).await;

    // Invited under one record and playing under the other: they play.
    t.made(&format!("/v1/teams/{}/invites", teams[0]), json!({ "person_id": keep })).await;
    d.joined(keep, gone).await;
    let now = t.get(&path).await;
    let rovers = now["teams"].as_array().unwrap().iter().find(|x| x["name"] == "Rovers").unwrap().clone();
    let players = rovers["players"].as_array().unwrap();
    assert_eq!((players.len(), players[0]["person_id"].clone(), players[0]["state"].clone()), (1, json!(keep), json!("playing")), "{rovers}");
    assert_eq!((rovers["captain_id"].clone(), now["taken"].clone(), t.read(&game).await["taken"].clone()), (json!(keep), json!(2), json!(2)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_level_passed_twice_was_passed_on_the_earlier_day(pool: PgPool) {
    let d = Desk::open(pool).await;
    let t = &d.town;
    let people = t.people(2, "2018-01-01", false).await;
    let (keep, gone) = (people[0], people[1]);
    for (name, passes) in [
        ("Splash", vec![(keep, "2026-05-01", "Omar"), (gone, "2025-05-01", "Maya")]),
        ("Floaters", vec![(keep, "2026-06-01", "Omar"), (gone, "2026-07-01", "Maya")]),
        ("Fins", vec![(gone, "2026-08-01", "Ines")]),
    ] {
        let level = id(&t.made("/v1/levels", json!({ "group_id": t.group, "name": name })).await);
        for (who, on, by) in passes {
            t.sql(&format!("INSERT INTO bookings.person_level (id, person_id, level_id, passed_on, recorded_by) VALUES (gen_random_uuid(), '{who}', '{level}', '{on}', '{by}')")).await.unwrap();
        }
    }
    assert!(has(&d.look(keep, gone).await["settles"], "Both passed Splash. The earlier day is kept."));
    d.joined(keep, gone).await;
    let of = async |who: Uuid| -> Vec<(String, String, String)> {
        sqlx::query_as("SELECT l.name, p.passed_on::text, p.recorded_by FROM bookings.person_level p JOIN bookings.level l ON l.id = p.level_id WHERE p.person_id = $1 ORDER BY l.rank")
            .bind(who)
            .fetch_all(&t.app.pool)
            .await
            .unwrap()
    };
    let row = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    assert_eq!(of(keep).await, [row("Splash", "2025-05-01", "Maya"), row("Floaters", "2026-06-01", "Omar"), row("Fins", "2026-08-01", "Ines")]);
    assert_eq!(of(gone).await, [row("Splash", "2026-05-01", "Omar"), row("Floaters", "2026-07-01", "Maya")], "nothing is thrown away");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_who_also_teaches_keeps_both(pool: PgPool) {
    let d = Desk::open(pool).await;
    let t = &d.town;
    let (keep, gone) = (t.members(1).await[0], t.members(1).await[0]);
    t.sql(&format!("UPDATE people.person SET first_name = 'Maya' WHERE id IN ('{keep}', '{gone}')")).await.unwrap();
    // Maya leads one class, and is booked into two that run at the same time.
    let led = t.add(&at(2, "09:00"), json!({ "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    let (one, two) = (t.add(&at(3, "18:00"), json!({})).await, t.add(&at(3, "18:30"), json!({})).await);
    book(t, &one, keep).await;
    book(t, &two, gone).await;
    assert!(has(&d.look(keep, gone).await["doubts"], "They are in two classes at the same time"));
    let before = t.get(&format!("/v1/instructors/{}", t.coaches[0])).await;
    d.joined(keep, gone).await;
    assert_eq!(t.get(&format!("/v1/instructors/{}", t.coaches[0])).await, before);
    assert_eq!(t.read(&led).await["staff"][0]["instructor_id"], json!(t.coaches[0]));
    assert_eq!((who(t, &one).await.0, who(t, &two).await.0), (vec![keep], vec![keep]), "both places are theirs until somebody says which one goes");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_kept_elsewhere_can_be_copied_again_after_a_merge(pool: PgPool) {
    let d = Desk::open(pool).await;
    let t = &d.town;
    let (keep, gone) = (t.members(1).await[0], t.members(1).await[0]);
    let by = By::quietly(json!({ "kind": "import", "name": "Copy" }));
    let mut tx = t.app.pool.begin().await.unwrap();
    let site = harbor::schedule::site(&mut tx, t.club).await.unwrap();
    let r = |value: &'static str| Ref { system: "old", value };
    let starts = time::moment(site.zone, format!("{}:00", at(2, "18:00")).parse().unwrap());
    let class = Make { publish: true, ..Make::new(t.class.parse().unwrap(), starts) };
    let session = outside::put_session(&mut tx, &by, &site, r("C1"), &class, None).await.unwrap();
    let of =
        |person_id| OutsideBooking { session_id: session, person_id, booked_by_id: None, state: "booked".into(), late: false, made_at: chrono::Utc::now() };
    outside::put_booking(&mut tx, &by, r("B1"), &of(keep)).await.unwrap();
    outside::put_booking(&mut tx, &by, r("B2"), &of(gone)).await.unwrap();
    tx.commit().await.unwrap();
    d.joined(keep, gone).await;

    let mut tx = t.app.pool.begin().await.unwrap();
    for value in ["B1", "B2"] {
        outside::put_booking(&mut tx, &by, r(value), &of(keep)).await.unwrap();
    }
    tx.commit().await.unwrap();
    assert_eq!(who(t, &json!({ "id": session })).await.0, [keep]);
}

/// Somebody books the class while the two records become one. Neither waits for the other for ever.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn booking_goes_on_while_records_become_one(pool: PgPool) {
    let d = Desk::open(pool).await;
    let t = &d.town;
    let big = t.activity(json!({ "name": "Big", "capacity": 200 })).await;
    let s = t.add(&at(3, "18:00"), json!({ "activity_id": big })).await;
    let (keep, gone) = (t.members(1).await[0], t.members(1).await[0]);
    book(t, &s, keep).await;
    book(t, &s, gone).await;
    let others = t.members(20).await;
    let rush = futures_util::future::join_all(others.iter().map(|p| t.post("/v1/bookings", json!({ "session_id": s["id"], "person_id": p }))));
    let ((status, body), all) = tokio::join!(d.join(keep, gone), rush);
    assert_eq!(status, 200, "{body}");
    assert!(all.iter().all(|r| r.status == 201));
    assert_eq!(t.read(&s).await["taken"], 21);
}
