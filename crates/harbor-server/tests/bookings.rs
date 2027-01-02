//! Places: who may have one, who gets the last one, and what happens when one comes free.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use std::collections::BTreeMap;

use common::{Client, Reply, with_key};
use futures_util::StreamExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use town::{Town, at, id, minutes_away, today};
use uuid::Uuid;

/// One rush at a time, so that all of them fit into the connections a database allows.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const BLOCK: &str = "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) VALUES";

/// How many can be at it in one moment, and how many come. Never more than that reach for a place at once, so the others only wait.
const AT_ONCE: u32 = 40;
const CROWD: i32 = 200;

/// Whoever is told to come back does, as the docs say: after a while, with the same key.
async fn until_told(t: &Town, body: &Value) -> Reply {
    let key = Uuid::now_v7().to_string();
    for _ in 0..60 {
        let mut client = Client::new(&t.app).with("idempotency-key", &key);
        client.headers.extend(t.staff.headers.clone());
        let r = client.send("POST", "/v1/bookings", Some(body.clone())).await;
        assert!(r.status != 500, "a fault in Harbor: {}", r.body);
        if !r.headers.contains_key("retry-after") {
            return r;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    panic!("never got an answer about {body}")
}

/// Everybody asks for something of one session. It is held until every connection waits for it, so on any machine they all
/// reach for the same place. Answers how many were told what, by status and type.
async fn rush(pool: &PgPool, t: &mut Town, options: PgConnectOptions, session: &Value, asks: Vec<Value>) -> BTreeMap<String, usize> {
    let _one = ONE.lock().await;
    let wide = PgPoolOptions::new().max_connections(AT_ONCE).acquire_timeout(std::time::Duration::from_secs(120)).connect_with(options).await.unwrap();
    let narrow = std::mem::replace(&mut t.app.pool, wide.clone());
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM bookings.session WHERE id = $1::text::uuid FOR UPDATE").bind(id(session)).execute(&mut *held).await.unwrap();
    let all_wait = async {
        let waiting = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
        let mut most = 0;
        for _ in 0..600 {
            sqlx::query("SELECT pg_stat_clear_snapshot()").execute(&mut *held).await.unwrap();
            most = most.max(sqlx::query_scalar::<_, i64>(waiting).fetch_one(&mut *held).await.unwrap());
            if most == i64::from(AT_ONCE) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        held.rollback().await.unwrap();
        most
    };
    let (many, town) = (asks.len(), &*t);
    let answers = futures_util::stream::iter(asks).map(|body| async move { until_told(town, &body).await }).buffer_unordered(many).collect::<Vec<_>>();
    let (most, answers) = tokio::join!(all_wait, answers);
    assert_eq!(most, i64::from(AT_ONCE), "so many reached for it at the same time");
    t.app.pool = narrow;
    wide.close().await;
    let mut told = BTreeMap::new();
    for r in answers {
        *told.entry(format!("{} {}", r.status.as_u16(), r.body["type"].as_str().unwrap_or("booked"))).or_default() += 1;
    }
    told
}

fn told<const N: usize>(all: [(&str, i32); N]) -> BTreeMap<String, usize> {
    all.map(|(what, many)| (what.to_string(), many as usize)).into()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_crowd_wants_the_last_place_and_one_gets_it(options: PgPoolOptions, connect: PgConnectOptions) {
    let pool = options.connect_with(connect.clone()).await.unwrap();
    let mut t = Town::new(pool.clone()).await;
    let s = t.add(&at(3, "18:00"), json!({ "capacity": 3, "waitlist_size": 0 })).await;
    let people = t.members(CROWD + 2).await;
    for p in &people[..2] {
        t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": p })).await;
    }
    let asks = people[2..].iter().map(|p| json!({ "session_id": s["id"], "person_id": p })).collect();
    assert_eq!(rush(&pool, &mut t, connect, &s, asks).await, told([("201 booked", 1), ("409 full", CROWD - 1)]));
    assert_eq!(t.read(&s).await["taken"], 3);
    assert_eq!(t.number("SELECT count(*) FROM bookings.booking WHERE state = 'booked'").await, 3);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_crowd_wants_five_waitlist_places(options: PgPoolOptions, connect: PgConnectOptions) {
    let pool = options.connect_with(connect.clone()).await.unwrap();
    let mut t = Town::new(pool.clone()).await;
    let s = t.add(&at(3, "18:00"), json!({ "capacity": 1, "waitlist_size": 5 })).await;
    let people = t.members(CROWD).await;
    let asks = people.iter().map(|p| json!({ "session_id": s["id"], "person_id": p, "or_wait": true })).collect();
    assert_eq!(rush(&pool, &mut t, connect, &s, asks).await, told([("201 booked", 6), ("409 full", CROWD - 6)]));
    let now = t.read(&s).await;
    assert_eq!((now["taken"].clone(), now["waiting"].clone()), (json!(1), json!(5)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_crowd_wants_the_same_bike(options: PgPoolOptions, connect: PgConnectOptions) {
    let pool = options.connect_with(connect.clone()).await.unwrap();
    let mut t = Town::new(pool.clone()).await;
    let ride = t.activity(json!({ "name": "Ride", "picks_spot": true, "capacity": 900 })).await;
    let spots: Vec<Value> = (1..=20).map(|n| json!({ "label": n.to_string(), "row_no": (n - 1) / 5 + 1, "col_no": (n - 1) % 5 + 1, "open": true })).collect();
    let room = id(&t.made("/v1/spaces", json!({ "club_id": t.club, "kind": "studio", "name": "Ride Room", "spots": spots })).await);
    let s = t.add(&at(3, "18:00"), json!({ "activity_id": ride, "space_id": room, "capacity": 900 })).await;
    let bike = t.read(&s).await["spots"][6]["id"].clone();
    let people = t.members(CROWD).await;
    let asks = people.iter().map(|p| json!({ "session_id": s["id"], "person_id": p, "spot_id": bike })).collect();
    assert_eq!(rush(&pool, &mut t, connect, &s, asks).await, told([("201 booked", 1), ("409 conflict", CROWD - 1)]));
    assert_eq!(t.number("SELECT count(*) FROM bookings.booking WHERE spot_id IS NOT NULL").await, 1);

    // In a full class the bike is no reason to turn away somebody who would wait.
    let small = t.add(&at(4, "18:00"), json!({ "activity_id": ride, "space_id": room, "capacity": 1, "waitlist_size": 1 })).await;
    let ask = |p: Uuid| json!({ "session_id": small["id"], "person_id": p, "spot_id": bike, "or_wait": true });
    assert_eq!(t.made("/v1/bookings", ask(people[0])).await["state"], "booked");
    assert_eq!(t.made("/v1/bookings", ask(people[1])).await["state"], "waiting");
}

/// Somebody else is at the class and does not let go of it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_gone_is_said_at_once_and_a_long_wait_ends_with_come_back(pool: PgPool) {
    let t = Town::new(pool.clone()).await;
    let (filled, free) = (t.add(&at(3, "18:00"), json!({ "capacity": 1, "waitlist_size": 0 })).await, t.add(&at(4, "18:00"), json!({})).await);
    let people = t.members(3).await;
    t.made("/v1/bookings", json!({ "session_id": filled["id"], "person_id": people[0] })).await;
    let mut other = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM bookings.session FOR UPDATE").execute(&mut *other).await.unwrap();

    let desk = common::with_key(&t.app, &["bookings.write"]).await.with("idempotency-key", "one press");
    let ask = |s: &Value, p: usize| Some(json!({ "session_id": s["id"], "person_id": people[p], "or_wait": true }));
    let begun = std::time::Instant::now();
    let r = t.post("/v1/bookings", ask(&filled, 1).unwrap()).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (409, &json!("full")), "{}", r.body);
    // Who has it already hears that, and not that it is full.
    assert_eq!(t.refused("/v1/bookings", ask(&filled, 0).unwrap(), 409).await, "They are already booked.");
    assert!(begun.elapsed().as_secs() < 9, "nobody waited for the class");

    let r = desk.send("POST", "/v1/bookings", ask(&free, 2)).await;
    assert_eq!((r.status.as_u16(), &r.body["type"], r.headers["retry-after"].to_str().unwrap()), (409, &json!("in_use"), "3"), "{}", r.body);
    assert!(r.body["detail"].as_str().unwrap().contains("Nothing was changed."));
    other.rollback().await.unwrap();
    let r = desk.send("POST", "/v1/bookings", ask(&free, 2)).await;
    assert_eq!((r.status.as_u16(), &r.body["state"]), (201, &json!("booked")), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_refuses_one_too_many_whatever_the_program_does(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(3, "18:00"), json!({})).await;
    let people = t.members(3).await;
    let put = |p: Uuid| format!("INSERT INTO bookings.booking (id, session_id, person_id, state) VALUES (gen_random_uuid(), '{}', '{p}', 'booked')", id(&s));
    t.sql(&put(people[0])).await.unwrap();
    assert!(t.sql(&put(people[0])).await.unwrap_err().contains("booking_once"));
    t.sql(&put(people[1])).await.unwrap();
    assert!(t.sql(&put(people[2])).await.unwrap_err().contains("session_not_oversold"));
}

/// Books someone and answers what stands in the way.
async fn why_not(t: &Town, s: &Value, p: Uuid) -> String {
    t.refused("/v1/bookings", json!({ "session_id": s["id"], "person_id": p }), 422).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn each_reason_to_refuse_is_said_and_staff_may_give_one_to_allow(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(3, "18:00"), json!({ "capacity": 20 })).await;
    let guest = t.people(1, "1990-01-01", false).await[0];
    assert!(why_not(&t, &s, guest).await.starts_with("Ada has no membership or pack that covers this"));
    let made = t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": guest, "reason": "Trial visit" })).await;
    assert_eq!((made["covered_by"].clone(), made["reason"].clone()), (json!("staff"), json!("Trial visit")));

    let member = t.members(1).await[0];
    t.sql(&format!("{BLOCK} (gen_random_uuid(), '{member}', '{{book}}', 'Three classes missed', current_date, '{{}}')")).await.unwrap();
    assert_eq!(why_not(&t, &s, member).await, "Ada may not book: Three classes missed");
    let check = t.get(&format!("/v1/bookings/check?session_id={}&person_id={member}", id(&s))).await;
    assert_eq!(
        (check["refusals"][0]["code"].clone(), check["covered_by"].clone(), check["places_left"].clone()),
        (json!("blocked"), json!("One Club"), json!(19))
    );

    t.sql("INSERT INTO documents.template (id, name, kind) VALUES ('0199a000-0000-7000-8000-000000000001', 'Waiver', 'waiver');
         INSERT INTO documents.template_version (id, template_id, number, title, body, published_at, published_by) VALUES (gen_random_uuid(), '0199a000-0000-7000-8000-000000000001', 1, 'Waiver', 'I can swim.', now(), '{}')")
        .await
        .unwrap();
    let junior = t.activity(json!({ "name": "Junior", "min_age": 6, "max_age": 9, "document_needed": "Waiver" })).await;
    let j = t.add(&at(3, "10:00"), json!({ "activity_id": junior })).await;
    let said = why_not(&t, &j, guest).await;
    assert!(said.starts_with("This session is for ages 6 to 9. Ada will be"), "{said}");
    assert!(said.contains("Ada still needs to sign: Waiver.") && said.contains("This is for members"), "every reason is said at once: {said}");
    // The age on the day counts and not the age today.
    let turns_six = format!("{}", (today() + chrono::Duration::days(3)).checked_sub_months(chrono::Months::new(72)).unwrap());
    let child = t.people(1, &turns_six, true).await[0];
    assert_eq!(why_not(&t, &j, child).await, "Ada still needs to sign: Waiver.");
    t.sql(&format!("INSERT INTO documents.document (id, person_id, template_id, kind, title, body, signed_name, signed_as, signed_through, signed_in, recorded_by)
                    VALUES (gen_random_uuid(), '{child}', '0199a000-0000-7000-8000-000000000001', 'waiver', 'Waiver', '', 'June Moss', 'guardian', 'before', 'Old Desk', '{{}}')"))
        .await
        .unwrap();
    t.made("/v1/bookings", json!({ "session_id": j["id"], "person_id": child })).await;

    // Two places at one time.
    let same = t.add(&at(3, "18:30"), json!({ "capacity": 5 })).await;
    let busy = t.members(1).await[0];
    t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": busy })).await;
    assert!(why_not(&t, &same, busy).await.contains("already booked into Row at 18:00"));
    // Too early to book, by the usual fourteen days.
    let far = t.add(&at(20, "18:00"), json!({})).await;
    assert!(why_not(&t, &far, busy).await.starts_with("Booking opens on"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_frozen_or_ended_membership_covers_nothing_on_that_day(pool: PgPool) {
    let t = Town::new(pool).await;
    let (soon, later) = (t.add(&at(3, "18:00"), json!({})).await, t.add(&at(10, "18:00"), json!({})).await);
    let p = t.members(1).await[0];
    t.sql(&format!(
        "INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) SELECT gen_random_uuid(), membership_id, '{}', '{}' FROM memberships.membership_person WHERE person_id = '{p}'",
        today() + chrono::Duration::days(8),
        today() + chrono::Duration::days(12)
    ))
    .await
    .unwrap();
    t.made("/v1/bookings", json!({ "session_id": soon["id"], "person_id": p })).await;
    assert!(why_not(&t, &later, p).await.contains("no membership or pack"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_someone_with_the_right_books_for_another(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(3, "18:00"), json!({})).await;
    let people = t.members(2).await;
    let ask = json!({ "session_id": s["id"], "person_id": people[1], "booked_by_id": people[0] });
    assert_eq!(t.refused("/v1/bookings", ask.clone(), 403).await, "They do not hold the right to book for this person.");
    t.sql(&format!(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) VALUES (gen_random_uuid(), '{}', '{}', 'guardian', '{{book_for}}')",
        people[0], people[1]
    ))
    .await
    .unwrap();
    let mut sneaky = ask.clone();
    sneaky["reason"] = json!("Let me in");
    t.refused("/v1/bookings", sneaky, 403).await;
    assert_eq!(t.made("/v1/bookings", ask).await["booked_by"], "Ada Moss 1");
}

async fn book(t: &Town, s: &Value, p: Uuid) -> Value {
    t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": p, "or_wait": true })).await
}
async fn cancel(t: &Town, b: &Value, body: Value) -> Value {
    t.made(&format!("/v1/bookings/{}/cancel", id(b)), body).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_next_in_line_moves_up_until_the_waitlist_closes(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(3, "18:00"), json!({ "capacity": 1, "waitlist_size": 3 })).await;
    let p = t.members(4).await;
    let first = book(&t, &s, p[0]).await;
    for x in &p[1..] {
        assert_eq!(book(&t, &s, *x).await["state"], "waiting");
    }
    // The first in line may not book any more, so the second moves up and the first keeps their place.
    t.sql(&format!("{BLOCK} (gen_random_uuid(), '{}', '{{book}}', 'Owes a towel', current_date, '{{}}')", p[1])).await.unwrap();
    cancel(&t, &first, json!({})).await;
    let now = t.read(&s).await;
    assert_eq!(now["roster"][0]["person_id"], json!(p[2]));
    assert_eq!(now["waitlist"].as_array().unwrap().iter().map(|w| w["person_id"].clone()).collect::<Vec<_>>(), [json!(p[1]), json!(p[3])]);
    assert_eq!(t.events("booking.promoted").await.len(), 1);

    // Half an hour before it starts nobody is moved up by surprise. Staff still can.
    let seated = now["roster"][0].clone();
    t.sql(&format!("UPDATE bookings.session SET starts_at = now() + interval '30 minutes', ends_at = now() + interval '90 minutes' WHERE id = '{}'", id(&s)))
        .await
        .unwrap();
    cancel(&t, &seated, json!({})).await;
    let now = t.read(&s).await;
    assert_eq!((now["taken"].clone(), now["waiting"].clone()), (json!(0), json!(2)));
    assert!(minutes_away(&now["waitlist_until"]) < 0);
    let up = t.made(&format!("/v1/bookings/{}/promote", now["waitlist"][1]["id"].as_str().unwrap()), json!({})).await;
    assert_eq!((up["state"].clone(), up["person_id"].clone()), (json!("booked"), json!(p[3])));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn more_places_move_people_up_and_fewer_never_push_anyone_out(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(3, "18:00"), json!({ "capacity": 1, "waitlist_size": 3 })).await;
    for p in t.members(3).await {
        book(&t, &s, p).await;
    }
    let path = format!("/v1/schedule/sessions/{}", id(&s));
    let v = t.read(&s).await["version"].clone();
    let r = t.change("PATCH", &path, &v, json!({ "capacity": 3 })).await;
    assert_eq!((r.body["taken"].clone(), r.body["waiting"].clone()), (json!(3), json!(0)), "{}", r.body);
    let r = t.change("PATCH", &path, &r.body["version"], json!({ "capacity": 2 })).await;
    assert_eq!((r.status.as_u16(), r.body["detail"].clone()), (422, json!("3 people are booked. Cancel some of them first.")));
}

/// Gives someone ten classes and answers how many are used.
async fn pack(t: &Town, p: Uuid, sessions: i32) {
    t.sql(&format!("INSERT INTO bookings.pack (id, person_id, entitlement, name, sessions) VALUES (gen_random_uuid(), '{p}', 'classes', 'Pack', {sessions})"))
        .await
        .unwrap();
}
async fn used(t: &Town) -> i64 {
    t.number("SELECT sum(used)::bigint FROM bookings.pack").await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_pack_pays_and_gets_back_what_the_rules_say(pool: PgPool) {
    let t = Town::new(pool).await;
    let p = t.people(1, "1990-01-01", false).await[0];
    pack(&t, p, 3).await;
    let s = t.add(&at(3, "18:00"), json!({})).await;
    let b = book(&t, &s, p).await;
    assert_eq!((b["covered_by"].clone(), used(&t).await), (json!("pack"), 1));
    cancel(&t, &b, json!({})).await;
    assert_eq!(used(&t).await, 0, "in time, so it comes back");

    // Late, inside twelve hours: the session is lost, unless staff let it go.
    let to_soon = format!("UPDATE bookings.session SET starts_at = now() + interval '5 hours', ends_at = now() + interval '6 hours' WHERE id = '{}'", id(&s));
    t.sql(&to_soon).await.unwrap();
    let b = book(&t, &s, p).await;
    let gone = cancel(&t, &b, json!({})).await;
    assert_eq!((gone["late"].clone(), gone["penalty"].clone(), used(&t).await), (json!(true), json!("lose_session"), 1));
    let b = book(&t, &s, p).await;
    let waived = json!({ "waive": "Train was late" });
    t.refused(&format!("/v1/bookings/{}/cancel", id(&b)), waived.clone(), 403).await;
    let desk = common::with_person(&t.app, &["bookings.write"]).await.with("idempotency-key", "the train");
    let gone = desk.send("POST", &format!("/v1/bookings/{}/cancel", id(&b)), Some(waived)).await.body;
    assert_eq!((gone["penalty"].clone(), gone["reason"].clone(), used(&t).await), (Value::Null, json!("Train was late"), 1));

    // The club cancels: it always comes back.
    book(&t, &s, p).await;
    assert_eq!(used(&t).await, 2);
    t.made(&format!("/v1/schedule/sessions/{}/cancel", id(&s)), json!({ "reason": "Flood" })).await;
    assert_eq!(used(&t).await, 1);
    let e = t.sql("UPDATE bookings.pack SET used = 4").await.unwrap_err();
    assert!(e.contains("pack_not_overdrawn"), "{e}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_late_fee_is_kept_once_when_the_answer_was_lost(pool: PgPool) {
    let t = Town::new(pool).await;
    t.sql("UPDATE bookings.booking_rule SET late_cancel = 'fee', fee_minor = 1500").await.unwrap();
    let s = t.add(&at(3, "18:00"), json!({})).await;
    let b = book(&t, &s, t.members(1).await[0]).await;
    t.sql(&format!("UPDATE bookings.session SET starts_at = now() + interval '5 hours', ends_at = now() + interval '6 hours' WHERE id = '{}'", id(&s)))
        .await
        .unwrap();
    let path = format!("/v1/bookings/{}/cancel", id(&b));
    let desk = common::with_key(&t.app, &["bookings.write"]).await.with("idempotency-key", "cancel 1");
    let (one, two) = tokio::join!(desk.send("POST", &path, Some(json!({}))), desk.send("POST", &path, Some(json!({}))));
    let three = desk.send("POST", &path, Some(json!({}))).await;
    assert_eq!((one.status.as_u16(), one.body["fee_minor"].clone()), (200, json!(1500)), "{}", one.body);
    for again in [two, three] {
        assert_eq!((again.status, &again.body), (one.status, &one.body));
    }
    // Asked anew, it is cancelled already and costs nothing more.
    t.refused(&path, json!({}), 409).await;
    assert_eq!(t.events("booking.cancelled").await.len(), 1);
    assert_eq!(t.number("SELECT sum(fee_minor)::bigint FROM bookings.booking").await, 1500);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_session_in_a_pack_is_used_once(pool: PgPool) {
    let t = Town::new(pool).await;
    let p = t.people(1, "1990-01-01", false).await[0];
    pack(&t, p, 1).await;
    let mut asks = Vec::new();
    for hour in 8..18 {
        let s = t.add(&at(3, &format!("{hour:02}:00")), json!({})).await;
        asks.push(json!({ "session_id": s["id"], "person_id": p }));
    }
    let all = futures_util::future::join_all(asks.into_iter().map(|b| t.post("/v1/bookings", b))).await;
    assert_eq!(all.iter().filter(|r| r.status == 201).count(), 1);
    assert_eq!(used(&t).await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn being_there_and_not_being_there(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(1, "18:00"), json!({})).await;
    let guest = t.people(1, "1990-01-01", false).await[0];
    pack(&t, guest, 5).await;
    let (a, b) = (book(&t, &s, t.members(1).await[0]).await, book(&t, &s, guest).await);
    let path = format!("/v1/schedule/sessions/{}/attendance", id(&s));
    let mark = |b: &Value, state: &str| json!({ "marks": [{ "booking_id": b["id"], "state": state }] });
    assert!(t.refused(&path, mark(&b, "no_show"), 409).await.contains("has not started"));
    t.made(&path, mark(&a, "attended")).await;
    t.went_by(&s).await;
    t.made(&path, mark(&b, "no_show")).await;
    let roster = t.read(&s).await["roster"].clone();
    let of = |b: &Value| roster.as_array().unwrap().iter().find(|r| r["id"] == b["id"]).unwrap().clone();
    assert_eq!((of(&a)["state"].clone(), of(&b)["penalty"].clone()), (json!("attended"), json!("lose_session")));
    // Undone, with nothing charged twice.
    t.made(&path, mark(&b, "booked")).await;
    t.made(&path, mark(&b, "attended")).await;
    assert_eq!(used(&t).await, 1);
    assert_eq!(t.events("booking.missed").await.len(), 1);
    t.refused(&format!("/v1/bookings/{}/cancel", id(&a)), json!({}), 409).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_room_gives_everyone_a_new_seat(pool: PgPool) {
    let t = Town::new(pool).await;
    let ride = t.activity(json!({ "name": "Ride", "picks_spot": true, "capacity": 4 })).await;
    let spots = |n: i32| (1..=n).map(|c| json!({ "label": c.to_string(), "row_no": 1, "col_no": c, "open": true })).collect::<Vec<_>>();
    let mut rooms = Vec::new();
    for name in ["Ride A", "Ride B"] {
        rooms.push(id(&t.made("/v1/spaces", json!({ "club_id": t.club, "kind": "studio", "name": name, "spots": spots(4) })).await));
    }
    let s = t.add(&at(3, "18:00"), json!({ "activity_id": ride, "space_id": rooms[0] })).await;
    let p = t.members(2).await;
    let seat = t.read(&s).await["spots"][2]["id"].clone();
    let a = t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": p[0], "spot_id": seat })).await;
    assert_eq!((a["spot"].clone(), book(&t, &s, p[1]).await["spot"].clone()), (json!("3"), json!("1")));
    t.refused("/v1/bookings", json!({ "session_id": s["id"], "person_id": t.members(1).await[0], "spot_id": seat }), 409).await;
    let v = t.read(&s).await["version"].clone();
    assert_eq!(t.change("PATCH", &format!("/v1/schedule/sessions/{}", id(&s)), &v, json!({ "space_id": rooms[1] })).await.status, 200);
    let now = t.read(&s).await;
    let mine: Vec<&Value> = now["roster"].as_array().unwrap().iter().map(|r| &r["spot_id"]).collect();
    let there: Vec<&Value> = now["spots"].as_array().unwrap().iter().map(|r| &r["id"]).collect();
    assert!(mine.iter().all(|m| there.contains(m)) && mine[0] != mine[1]);
    let moved = t.made(&format!("/v1/bookings/{}/spot", id(&a)), json!({ "spot_id": there[3] })).await;
    assert_eq!(moved["spot"], "4");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_appointment_is_offered_only_where_it_can_be_kept(pool: PgPool) {
    let t = Town::new(pool).await;
    let hour = t.activity(json!({ "name": "Coaching", "kind": "appointment", "capacity": 1 })).await;
    let day = today() + chrono::Duration::days(3);
    let weekday = harbor::schedule::time::weekday(day);
    let hours = json!({ "hours": [{ "club_id": t.club, "weekday": weekday, "from": "09:00", "to": "12:00" }] });
    assert_eq!(t.staff.send("PUT", &format!("/v1/instructors/{}/hours", t.coaches[0]), Some(hours)).await.status, 200);
    t.add(&at(3, "10:00"), json!({ "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    let find = format!("/v1/appointments/openings?activity_id={hour}&club_id={}&from={day}&to={day}", t.club);
    let open = t.get(&find).await;
    let clocks: Vec<&str> = open.as_array().unwrap().iter().map(|o| &o["starts_local"].as_str().unwrap()[11..]).collect();
    assert_eq!(clocks, ["09:00", "11:00"]);
    let p = t.members(2).await;
    let ask =
        |p: Uuid, clock: &str| json!({ "activity_id": hour, "club_id": t.club, "instructor_id": t.coaches[0], "person_id": p, "starts_local": at(3, clock) });
    let two = tokio::join!(t.post("/v1/appointments", ask(p[0], "09:00")), t.post("/v1/appointments", ask(p[1], "09:00")));
    let mut statuses = [two.0.status.as_u16(), two.1.status.as_u16()];
    statuses.sort();
    assert_eq!(statuses, [201, 409]);
    assert_eq!(t.refused("/v1/appointments", ask(p[1], "14:00"), 422).await, "This is outside the hours they can be booked.");
    assert_eq!(t.get(&find).await.as_array().unwrap().len(), 1);
    let mine = t.get(&format!("/v1/people/{}/bookings", p[0])).await;
    let other = t.get(&format!("/v1/people/{}/bookings", p[1])).await;
    assert_eq!(mine["upcoming"].as_array().unwrap().len() + other["upcoming"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_block_stops_booking_only_when_it_says_so_and_only_where_it_holds(pool: PgPool) {
    let t = Town::new(pool).await;
    let desk = with_key(&t.app, &["people.read", "people.write"]).await;
    let (soon, later) = (t.add(&at(2, "18:00"), json!({ "capacity": 9 })).await, t.add(&at(9, "18:00"), json!({ "capacity": 9 })).await);
    let p = t.members(1).await[0];
    let block = async |scope: Value, club: Option<Uuid>, ends: Option<i64>| {
        let ends = ends.map(|d| today() + chrono::Duration::days(d));
        let r = desk
            .send("POST", &format!("/v1/people/{p}/blocks"), Some(json!({ "scope": scope, "reason": "Took a towel", "club_id": club, "ends_on": ends })))
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.body
    };
    let codes = async |s: &Value| {
        let check = t.get(&format!("/v1/bookings/check?session_id={}&person_id={p}", id(s))).await;
        check["refusals"].as_array().unwrap().iter().map(|r| r["code"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    block(json!(["enter", "buy", "sign_in"]), None, None).await;
    block(json!(["book"]), Some(t.other), None).await;
    assert_eq!(codes(&soon).await, [""; 0]);

    let stop = block(json!(["book"]), Some(t.club), Some(4)).await;
    assert_eq!(codes(&soon).await, ["blocked"]);
    assert_eq!(codes(&later).await, [""; 0], "it ends before that day");
    assert_eq!(why_not(&t, &soon, p).await, "Ada may not book: Took a towel");
    // A reason does not lift it, just as at the door.
    let anyway = json!({ "session_id": soon["id"], "person_id": p, "reason": "Only for today" });
    assert_eq!(t.refused("/v1/bookings", anyway, 422).await, "Ada may not book: Took a towel");

    let lifted = desk.with("if-match", "\"1\"").send("POST", &format!("/v1/blocks/{}/lift", id(&stop)), Some(json!({}))).await;
    assert_eq!(lifted.status, 200, "{}", lifted.body);
    book(&t, &soon, p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_sees_what_comes_next_and_the_last_twenty(pool: PgPool) {
    let t = Town::new(pool).await;
    let (s, p) = (t.add(&at(30, "18:00"), json!({})).await, t.members(2).await);
    // 60 days back and 60 ahead of now, one session a day, and both of them in each.
    let days = format!(
        "INSERT INTO bookings.session (id, activity_id, club_id, starts_at, ends_at, on_date, capacity, waitlist_size, state, published_at)
           SELECT gen_random_uuid(), activity_id, club_id, x.at, x.at + interval '1 hour', x.at::date, capacity, waitlist_size, state, published_at
           FROM bookings.session, generate_series(-60, 60) n, LATERAL (SELECT now() + make_interval(days => n, hours => 2) AS at) x WHERE id = '{}' AND n <> 0;
         INSERT INTO bookings.booking (id, session_id, person_id, state, covered_by)
           SELECT gen_random_uuid(), s.id, p, CASE WHEN s.ends_at > now() THEN 'booked' ELSE 'attended' END, 'membership'
           FROM bookings.session s, unnest(ARRAY['{}', '{}']::uuid[]) p WHERE s.id <> '{}';
         UPDATE bookings.booking b SET state = 'cancelled', late = s.on_date = (now() + interval '3 days 2 hours')::date FROM bookings.session s
           WHERE s.id = b.session_id AND b.person_id = '{}' AND s.on_date IN ((now() + interval '1 day 2 hours')::date, (now() + interval '3 days 2 hours')::date)",
        id(&s),
        p[0],
        p[1],
        id(&s),
        p[0]
    );
    t.sql(&days).await.unwrap();
    let seen = t.get(&format!("/v1/people/{}/bookings", p[0])).await;
    let starts = |list: &str| -> Vec<chrono::DateTime<chrono::Utc>> {
        seen[list].as_array().unwrap().iter().map(|b| b["starts_at"].as_str().unwrap().parse().unwrap()).collect()
    };
    let from_today = |d: &chrono::DateTime<chrono::Utc>| (*d - chrono::Utc::now()).num_days();
    // What they cancelled in time is gone. What they cancelled late stays, as the newest of the past.
    let (next, past) = (starts("upcoming"), starts("past"));
    assert_eq!((next.len(), past.len()), (50, 20));
    assert_eq!(next.iter().take(3).map(from_today).collect::<Vec<_>>(), [2, 4, 5]);
    assert_eq!(past.iter().take(3).map(from_today).collect::<Vec<_>>(), [3, 0, -1]);
    assert!(next.is_sorted() && past.iter().rev().is_sorted());
    assert_eq!((seen["past"][0]["late"].clone(), seen["past"][1]["name"].clone()), (json!(true), s["name"].clone()));
}
