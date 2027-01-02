//! A booking and the door give the same answer: nobody has a place in a class they are not let in for.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use chrono::{DateTime, Duration, Utc};
use harbor::access::may_enter;
use harbor::demo;
use harbor_core::access::{SignedList, decide_offline, open_list};
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id};
use uuid::Uuid;

/// The plan is good from ten to four on every day, at its own club.
async fn from_ten_to_four(t: &Town) {
    let sql = "INSERT INTO access.plan_access (id, plan_id, days, opens, closes) VALUES (gen_random_uuid(), $1, '{1,2,3,4,5,6,7}', 600, 960)";
    sqlx::query(sql).bind(t.plan).execute(&t.app.pool).await.unwrap();
}

async fn ten_classes(t: &Town, person: Uuid) {
    let sql = "INSERT INTO bookings.pack (id, person_id, entitlement, name, sessions) VALUES (gen_random_uuid(), $1, 'classes', 'Ten classes', 10)";
    sqlx::query(sql).bind(person).execute(&t.app.pool).await.unwrap();
}

fn begins(class: &Value) -> DateTime<Utc> {
    class["starts_at"].as_str().unwrap().parse().unwrap()
}

/// What a door of a club says some minutes after a class begins, or before it.
async fn door(t: &Town, club: Uuid, person: Uuid, class: &Value, minutes: i64) -> String {
    let mut db = t.app.pool.acquire().await.unwrap();
    let said = may_enter(&mut db, person, club, begins(class) + Duration::minutes(minutes)).await.unwrap();
    assert_eq!(said.allowed, ["ok", "booked"].contains(&said.reason.as_str()), "{}", said.words);
    said.reason
}

fn wants(class: &Value, person: Uuid) -> Value {
    json!({ "session_id": class["id"], "person_id": person })
}

fn anyway(class: &Value, person: Uuid) -> Value {
    json!({ "session_id": class["id"], "person_id": person, "reason": "Agreed with a manager" })
}

async fn as_staff(t: &Town, key: &str, path: &str, body: Value) -> common::Reply {
    common::with_person(&t.app, &["bookings.write"]).await.with("idempotency-key", key).send("POST", path, Some(body)).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_plan_covers_only_a_class_it_opens_the_club_for(pool: PgPool) {
    let t = Town::new(pool).await;
    from_ten_to_four(&t).await;
    let p = t.members(1).await[0];
    let (early, noon) = (t.add(&at(3, "07:15"), json!({})).await, t.add(&at(3, "12:00"), json!({})).await);
    assert_eq!(t.refused("/v1/bookings", wants(&early, p), 422).await, "One Club is valid from 10:00 to 16:00 that day.");
    let check = t.get(&format!("/v1/bookings/check?session_id={}&person_id={p}", id(&early))).await;
    assert_eq!((check["refusals"][0]["code"].clone(), check["refusals"][0]["staff_may"].clone()), (json!("plan_closed"), json!(true)), "{check}");
    t.made("/v1/bookings", wants(&noon, p)).await;

    // Staff may say why not. A key may not, and nobody is booked by it.
    assert!(t.refused("/v1/bookings", anyway(&early, p), 403).await.contains("A key cannot"));
    let made = as_staff(&t, "early", "/v1/bookings", anyway(&early, p)).await;
    assert_eq!((made.status.as_u16(), made.body["covered_by"].clone()), (201, json!("staff")), "{}", made.body);

    // The door of another club stays closed to a plan that is good at one, and so do its classes.
    let away = json!({ "activity_id": t.class, "club_id": t.other, "starts_local": at(3, "12:00"), "publish": true });
    let away = t.made("/v1/schedule/sessions", away).await;
    let q = t.people(1, "1990-01-01", true).await[0];
    assert_eq!(t.refused("/v1/bookings", wants(&away, q), 422).await, "One Club is not valid at this club.");
    // With a pack beside the plan, the pack pays.
    ten_classes(&t, q).await;
    assert_eq!(t.made("/v1/bookings", wants(&away, q)).await["covered_by"], "pack");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_for_members_is_for_members_of_its_club(pool: PgPool) {
    let t = Town::new(pool).await;
    let open = t.activity(json!({ "name": "Open Gym", "capacity": 20 })).await;
    let class = async |club: Uuid, clock: &str| {
        let body = json!({ "activity_id": open, "club_id": club, "starts_local": at(3, clock), "publish": true });
        t.made("/v1/schedule/sessions", body).await
    };
    let (here, away) = (class(t.club, "12:00").await, class(t.other, "12:00").await);
    let [ada, frozen, ended, later] = [t.members(1).await[0], t.members(1).await[0], t.members(1).await[0], t.members(1).await[0]];
    let packed = t.people(1, "1990-01-01", false).await[0];
    ten_classes(&t, packed).await;
    let that_day = town::today() + Duration::days(3);
    let freeze = "INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) SELECT gen_random_uuid(), membership_id, $2, $2 FROM memberships.membership_person WHERE person_id = $1";
    sqlx::query(freeze).bind(frozen).bind(that_day).execute(&t.app.pool).await.unwrap();
    let end = "UPDATE memberships.membership SET ends_on = $2 WHERE id = (SELECT membership_id FROM memberships.membership_person WHERE person_id = $1)";
    sqlx::query(end).bind(ended).bind(that_day - Duration::days(1)).execute(&t.app.pool).await.unwrap();
    let joins = "UPDATE memberships.membership_person SET starts_on = $2 WHERE person_id = $1";
    sqlx::query(joins).bind(later).bind(that_day + Duration::days(1)).execute(&t.app.pool).await.unwrap();

    let none = format!("This is for members, and Ada has no active membership on {that_day}.");
    let none = none.as_str();
    let elsewhere = "One Club is not valid at this club.";
    let refused = [
        (&away, ada, elsewhere, "plan_closed"),
        (&here, frozen, none, "members_only"),
        (&here, ended, none, "members_only"),
        (&here, later, none, "members_only"),
        (&here, packed, none, "members_only"),
    ];
    for (n, (class, person, says, code)) in refused.into_iter().enumerate() {
        assert_eq!(t.refused("/v1/bookings", wants(class, person), 422).await, says);
        let by_themselves = json!({ "session_id": class["id"], "person_id": person, "booked_by_id": person });
        assert_eq!(t.refused("/v1/bookings", by_themselves, 422).await, says);
        let staff = as_staff(&t, &format!("staff-{n}"), "/v1/bookings", wants(class, person)).await;
        assert_eq!((staff.status.as_u16(), staff.body["detail"].as_str().unwrap()), (422, says));
        let check = t.get(&format!("/v1/bookings/check?session_id={}&person_id={person}", id(class))).await;
        assert_eq!((check["refusals"].as_array().unwrap().len(), &check["refusals"][0]["code"]), (1, &json!(code)), "{check}");
    }
    // Staff may still say why somebody has a place all the same.
    assert_eq!(as_staff(&t, "anyway", "/v1/bookings", anyway(&away, ada)).await.status, 201);
    t.made("/v1/bookings", wants(&here, ada)).await;

    // A plan that is good at every club makes somebody a member at each, at its hours.
    let every = "INSERT INTO access.plan_access (id, plan_id, every_club, opens, closes) VALUES (gen_random_uuid(), $1, true, 600, 960)";
    sqlx::query(every).bind(t.plan).execute(&t.app.pool).await.unwrap();
    let (noon, early) = (class(t.other, "14:00").await, class(t.other, "07:15").await);
    t.made("/v1/bookings", json!({ "session_id": noon["id"], "person_id": ada, "booked_by_id": ada })).await;
    assert_eq!(t.refused("/v1/bookings", wants(&early, ada), 422).await, "One Club is valid from 10:00 to 16:00 that day.");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_has_a_place_comes_in_for_it(pool: PgPool) {
    let t = Town::new(pool).await;
    let (p, packed, late) = (t.members(1).await[0], t.people(1, "1990-01-01", false).await[0], t.people(1, "1990-01-01", false).await[0]);
    let class = t.add(&at(3, "07:15"), json!({})).await;
    // Booked while the plan still had these hours: a place somebody has is not taken away.
    t.made("/v1/bookings", wants(&class, p)).await;
    from_ten_to_four(&t).await;
    for who in [packed, late] {
        ten_classes(&t, who).await;
        assert_eq!(door(&t, t.club, who, &class, -8).await, "no_membership");
    }
    let place = t.made("/v1/bookings", wants(&class, packed)).await;
    let line = json!({ "session_id": class["id"], "person_id": late, "or_wait": true });
    assert_eq!(t.made("/v1/bookings", line).await["state"], "waiting");
    assert_eq!(door(&t, t.club, late, &class, -8).await, "no_membership", "the wait list holds no place");
    for (who, otherwise) in [(p, "outside_hours"), (packed, "no_membership")] {
        for (minutes, says) in [(-31, otherwise), (-30, "booked"), (0, "booked"), (59, "booked"), (60, otherwise)] {
            assert_eq!(door(&t, t.club, who, &class, minutes).await, says, "{minutes} minutes");
        }
    }
    assert_eq!(door(&t, t.other, p, &class, -8).await, "other_club");
    assert_eq!(t.number("SELECT sum(used)::bigint FROM bookings.pack").await, 1, "coming in uses nothing");

    // What stops somebody at the door stops them with a place too.
    let block = "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), $1, '{enter}', 'House rules', current_date, '{}')";
    sqlx::query(block).bind(p).execute(&t.app.pool).await.unwrap();
    assert_eq!(door(&t, t.club, p, &class, -8).await, "blocked");
    // A place that was given back opens nothing, and whoever moved up has it.
    t.made(&format!("/v1/bookings/{}/cancel", id(&place)), json!({})).await;
    assert_eq!((door(&t, t.club, packed, &class, -8).await, door(&t, t.club, late, &class, -8).await), ("no_membership".into(), "booked".into()));
    t.made(&format!("/v1/schedule/sessions/{}/cancel", id(&class)), json!({ "reason": "Flood" })).await;
    assert_eq!(door(&t, t.club, late, &class, -8).await, "no_membership", "the class was cancelled");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_place_ends_with_the_membership_that_paid_for_it(pool: PgPool) {
    let t = Town::new(pool).await;
    let p = t.members(1).await[0];
    let class = t.add(&at(3, "07:15"), json!({})).await;
    t.made("/v1/bookings", wants(&class, p)).await;
    from_ten_to_four(&t).await;
    assert_eq!(door(&t, t.club, p, &class, -8).await, "booked");
    let frozen =
        "INSERT INTO memberships.membership_freeze (id, membership_id, starts_on) SELECT gen_random_uuid(), id, '2020-02-01' FROM memberships.membership";
    t.sql(frozen).await.unwrap();
    assert_eq!(door(&t, t.club, p, &class, -8).await, "frozen");
    t.sql("UPDATE memberships.membership_freeze SET ends_on = '2020-03-01'; UPDATE memberships.membership SET ends_on = '2020-04-01'").await.unwrap();
    assert_eq!(door(&t, t.club, p, &class, -8).await, "ended");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_door_without_its_link_says_the_same(pool: PgPool) {
    let t = Town::new(pool).await;
    from_ten_to_four(&t).await;
    let (p, packed) = (t.members(1).await[0], t.people(1, "1990-01-01", false).await[0]);
    ten_classes(&t, packed).await;
    let class = t.add(&at(1, "07:15"), json!({ "capacity": 5 })).await;
    let (far, open) = (t.add(&at(5, "07:15"), json!({})).await, t.add(&at(1, "12:00"), json!({})).await);
    assert_eq!(as_staff(&t, "one", "/v1/bookings", anyway(&class, p)).await.status, 201);
    for s in [&class, &far] {
        t.made("/v1/bookings", wants(s, packed)).await;
    }
    for (who, card) in [(p, "CARD-1"), (packed, "CARD-2")] {
        let sql = "INSERT INTO access.entry_credential (id, person_id, kind, value) VALUES (gen_random_uuid(), $1, 'card', $2)";
        sqlx::query(sql).bind(who).bind(card).execute(&t.app.pool).await.unwrap();
    }
    let point = Uuid::now_v7();
    sqlx::query("INSERT INTO access.point (id, club_id, name, kind) VALUES ($1, $2, 'Pool door', 'door')")
        .bind(point)
        .bind(t.club)
        .execute(&t.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO access.club_rule (club_id, allow_list_hours) VALUES ($1, 72)").bind(t.club).execute(&t.app.pool).await.unwrap();
    let manager = common::with_person(&t.app, &["access.manage"]).await.with("idempotency-key", "machine");
    let made = manager.send("POST", "/v1/access/machines", Some(json!({ "point_id": point, "name": "Left", "kind": "door" }))).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let paired = common::Client::new(&t.app).with("x-harbor-pair", made.body["code"].as_str().unwrap()).send("POST", "/v1/machine/pair", None).await.body;
    let list = common::Client::new(&t.app).with("x-harbor-machine", paired["key"].as_str().unwrap()).get("/v1/machine/allow-list").await;
    assert_eq!(list.status, 200, "{}", list.body);
    let signed: SignedList = serde_json::from_value(list.body).unwrap();
    let public = hex::decode(paired["public_key"].as_str().unwrap()).unwrap();
    let list = open_list(&public, t.club, &signed).unwrap();
    assert!(list.people.iter().flat_map(|l| &l.places).all(|c| c.starts.date() == town::today() + Duration::days(1)), "nothing past its time");
    for (who, card) in [(p, "CARD-1"), (packed, "CARD-2")] {
        for (class, minutes) in [(&class, -31), (&class, -30), (&class, 59), (&class, 60), (&open, 0)] {
            let alone = decide_offline(&list, &public, &mut Default::default(), card, begins(class) + Duration::minutes(minutes)).1;
            assert_eq!(alone.reason, door(&t, t.club, who, class, minutes).await, "{card}, {minutes}");
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_in_the_demo_is_booked_into_a_class_and_not_let_in_for_it(pool: PgPool) {
    demo::fill(&common::app(pool.clone()), 60, false).await.unwrap();
    let booked: Vec<(Uuid, Uuid, DateTime<Utc>)> = sqlx::query_as(
        "SELECT b.person_id, s.club_id, s.starts_at FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
         WHERE b.state = 'booked' AND s.state = 'published' AND s.starts_at BETWEEN now() + interval '1 day' AND now() + interval '3 days'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(booked.len() > 20, "{} are booked", booked.len());
    let covered = "SELECT count(*) FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN platform.club c ON c.id = s.club_id, platform.local(s.starts_at, c.zone_moments, c.zone_offsets) t
         WHERE b.covered_by = 'membership' AND NOT EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id LEFT JOIN access.plan_access x ON x.plan_id = m.plan_id
           WHERE mp.person_id = b.person_id AND (x.every_club OR m.club_id = s.club_id)
             AND (x.id IS NULL OR (extract(isodow FROM t)::int = ANY(x.days) AND extract(hour FROM t) * 60 + extract(minute FROM t) >= x.opens AND extract(hour FROM t) * 60 + extract(minute FROM t) < x.closes)))";
    let outside: i64 = sqlx::query_scalar(covered).fetch_one(&pool).await.unwrap();
    assert_eq!(outside, 0, "their plan opens the club for the class");
    let mut db = pool.acquire().await.unwrap();
    for (person, club, starts) in booked {
        let said = may_enter(&mut db, person, club, starts - Duration::minutes(8)).await.unwrap();
        assert!(!["outside_hours", "other_club", "no_membership"].contains(&said.reason.as_str()), "{}", said.words);
    }
}
