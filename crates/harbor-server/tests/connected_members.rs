//! What a member hears in the club's own app while another system still gives the places.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use aws_lc_rs::rand::SystemRandom;
use axum::body::Body;
use axum::http::Request;
use chrono::{DateTime, Days, Duration, NaiveDate, SubsecRound, Utc};
use common::front::{Front, followed_with};
use common::members::{Device, HOME, Reply, World};
use common::program;
use harbor::app::behind;
use harbor::connected::command::due;
use harbor::developer::parts::{Asker, CancelOption, ChangeAsk, ChangeEffect, ChangeOptions, EarlyOption, FreezeOption, Later, MemberBooking, Money, Parts};
use harbor::error::Error;
use harbor_core::acting::faults::Fault;
use harbor_core::acting::pretend::{Membership, Person, Session, System};
use harbor_core::phone_code::{message, write};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

/// Reads classes and bookings, and refuses to change them: whatever is changed here was passed on.
struct OnlyReads;

#[derive(FromRow)]
struct Row {
    id: Uuid,
    person_id: Uuid,
    session_id: Uuid,
    club_id: Uuid,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    state: String,
}

impl Parts for OnlyReads {
    fn options<'a>(&'a self, _: &'a mut PgConnection, _: Asker<'a>, _: Uuid, _: Option<NaiveDate>) -> Later<'a, ChangeOptions> {
        let fee = Some(Money { amount_minor: 1500, currency: "USD".into() });
        let freeze = FreezeOption {
            kind: "ordinary".into(),
            name: "Freeze".into(),
            first_day: common::day(),
            least_days: 7,
            most_days: 60,
            fee,
            fee_once: false,
            days_left: None,
            times_left: None,
            needs_document: None,
            ask_desk: false,
            no: None,
            pay_first: None,
        };
        let early = Some(EarlyOption { last_day: common::day() + Days::new(3), fee: Money { amount_minor: 9000, currency: "USD".into() } });
        let cancel = CancelOption {
            first_last_day: common::day() + Days::new(30),
            notice_days: 30,
            commitment_ends_on: None,
            early,
            offer: vec!["freeze".into()],
            reasons: vec![],
            free_for: vec![],
            ask_desk: false,
        };
        Box::pin(async move { Ok(ChangeOptions { freezes: vec![freeze.clone()], freeze: Some(freeze), cancel: Some(cancel), ..ChangeOptions::default() }) })
    }
    fn preview_change<'a>(&'a self, _: &'a mut PgConnection, _: Asker<'a>, _: Uuid, ask: &'a ChangeAsk) -> Later<'a, ChangeEffect> {
        let from = match ask {
            ChangeAsk::Freeze { from, .. } => *from,
            ChangeAsk::Cancel { last_day, .. } => last_day.unwrap_or(common::day() + Days::new(30)),
            _ => common::day(),
        };
        let soon = matches!(ask, ChangeAsk::Cancel { .. }) && from < common::day() + Days::new(30);
        Box::pin(async move {
            if soon {
                return Err(Error::invalid("last_day", "The plan asks for 30 days of notice."));
            }
            let fee = Some(Money { amount_minor: 1500, currency: "USD".into() });
            Ok(ChangeEffect { says: vec!["Harbor's own words.".into()], from, fee, sign_first: vec![], seen: format!("as of {from}") })
        })
    }
    fn class_club<'a>(&'a self, db: &'a mut PgConnection, class: Uuid) -> Later<'a, Option<Uuid>> {
        Box::pin(async move { Ok(sqlx::query_scalar("SELECT club_id FROM bookings.session WHERE id = $1").bind(class).fetch_optional(db).await?) })
    }
    fn booking_of<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, Option<Uuid>> {
        Box::pin(async move { Ok(sqlx::query_scalar("SELECT person_id FROM bookings.booking WHERE id = $1").bind(booking).fetch_optional(db).await?) })
    }
    fn booking<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, MemberBooking> {
        Box::pin(async move {
            let sql = "SELECT b.id, b.person_id, b.session_id, s.club_id, s.starts_at, s.ends_at, b.state FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.id = $1";
            let r: Row = sqlx::query_as(sql).bind(booking).fetch_one(db).await?;
            Ok(MemberBooking {
                id: r.id,
                person_id: r.person_id,
                class_id: r.session_id,
                name: "Row".into(),
                club_id: r.club_id,
                time_zone: "America/New_York".into(),
                starts_at: r.starts_at,
                ends_at: r.ends_at,
                coach: None,
                room: None,
                state: r.state,
                in_line: None,
                in_line_at: None,
                free_until: None,
                late_cost: None,
                can_cancel: true,
                moved_from: None,
                cancelled_by_club: false,
            })
        })
    }
}

struct Phone {
    f: Front,
    class: Uuid,
    /// Ada's sign-in.
    bearer: String,
    /// The club's app, for more sign-ins.
    w: World,
    /// Cleo's, who has nothing to do with Ada.
    other: String,
}

async fn phone(pool: PgPool) -> Phone {
    let starts = (Utc::now() + Duration::days(2)).trunc_subsecs(0);
    let sessions = format!("id,class_type_id,club_id,starts_at,capacity\nS1,T1,C1,{},1\n", starts.to_rfc3339());
    let f = followed_with(
        pool,
        &[
            ("people", "id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Moss,2016-05-06\nP3,Cleo,Hart,1985-02-03\n"),
            ("contacts", "id,person_id,kind,value,is_primary\nE1,P1,email,ada@example.com,true\nE3,P3,email,cleo@example.com,true\n"),
            ("plans", "id,name,billing_cadence\nmonthly,One Club,monthly\n"),
            (
                "memberships",
                "id,payer_person_id,club_id,plan_id,state,starts_on,amount,currency,billed_through\nMP1,P1,C1,monthly,active,2024-01-01,80.00,USD,2030-05-31\n",
            ),
            ("membership_people", "id,membership_id,person_id,role\nX1,MP1,P1,holder\n"),
            ("class_types", "id,name,minutes,capacity\nT1,Row,45,1\n"),
            ("class_sessions", &sessions),
        ],
    )
    .await;
    assert_eq!(f.save(0, &["classes"]).await.status, 200);
    let mut system = System::default();
    for p in ["P1", "P3"] {
        system.people.insert(p.into(), Person::default());
        let one = Membership {
            person: p.into(),
            plan: "monthly".into(),
            starts_on: common::day(),
            ends_on: None,
            frozen: None,
            mark: None,
            made_at: Default::default(),
        };
        system.memberships.insert(format!("M{p}"), one);
    }
    system.sessions.insert("S1".into(), Session { places: 1, line: 1, starts_at: starts, opens_at: None });
    f.faults(system, &[]).await;
    sqlx::query("UPDATE members.setting SET address = $1").bind(HOME).execute(&f.pool).await.unwrap();
    let mut w = World { app: f.app.clone(), key: String::new(), id: Uuid::nil(), old: None };
    (w.id, w.key) = w.site("Tidewater website").await;
    let mut signed = Vec::new();
    for email in ["ada@example.com", "cleo@example.com"] {
        signed.push(format!("Bearer {}", common::members::text(&w.sign_in(email, None).await, "access_token")));
    }
    let class = sqlx::query_scalar("SELECT id FROM bookings.session").fetch_one(&f.pool).await.unwrap();
    let other = signed.pop().unwrap();
    Phone { f, class, bearer: signed.pop().unwrap(), other, w }
}

impl Phone {
    async fn send(&self, bearer: &str, key: &str, method: &str, path: &str, body: Option<Value>) -> Reply {
        let r = Request::builder().method(method).uri(path).header("authorization", bearer).header("idempotency-key", key);
        let r = match body {
            Some(b) => r.header("content-type", "application/json").body(Body::from(b.to_string())),
            None => r.body(Body::empty()),
        };
        let (parts, body) = behind(self.f.app.clone(), Arc::new(OnlyReads)).oneshot(r.unwrap()).await.unwrap().into_parts();
        let text = String::from_utf8_lossy(&body.collect().await.unwrap().to_bytes()).into_owned();
        Reply { status: parts.status.as_u16(), headers: parts.headers, body: serde_json::from_str(&text).unwrap_or(Value::Null), text }
    }
    /// Ada's phone, whose sign-in is tied to a key of its own.
    async fn tied(&self) -> (Device, String) {
        let device = Device::new();
        let tokens = self.w.sign_in("ada@example.com", Some(&device)).await;
        (device, common::members::text(&tokens, "access_token").into())
    }
    async fn cards(&self, (device, token): &(Device, String), move_here: bool) -> Reply {
        let path = "/v1/me/entry-cards";
        let proof = device.for_token("POST", path, token);
        let body = json!({ "club_id": self.f.club, "move_here": move_here }).to_string();
        let r = Request::builder().method("POST").uri(path).header("authorization", format!("DPoP {token}")).header("dpop", proof);
        let r = r.header("content-type", "application/json").body(Body::from(body)).unwrap();
        let (parts, body) = behind(self.f.app.clone(), Arc::new(OnlyReads)).oneshot(r).await.unwrap().into_parts();
        let text = String::from_utf8_lossy(&body.collect().await.unwrap().to_bytes()).into_owned();
        Reply { status: parts.status.as_u16(), headers: parts.headers, body: serde_json::from_str(&text).unwrap_or(Value::Null), text }
    }
    async fn ada(&self, method: &str, path: &str, body: Option<Value>) -> Reply {
        self.send(&self.bearer, &Uuid::now_v7().to_string(), method, path, body).await
    }
    fn ask(&self) -> Option<Value> {
        Some(json!({ "class_id": self.class }))
    }
    async fn there(&self) -> Vec<String> {
        self.f.system().await.other.bookings.values().map(|b| format!("{} {}", b.person, b.state)).collect()
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_books_and_cancels_there_through_harbor(pool: PgPool) {
    let p = phone(pool).await;
    let made = p.ada("POST", "/v1/me/bookings", p.ask()).await;
    assert_eq!((made.status, &made.body["state"]), (201, &json!("booked")), "{}", made.text);
    assert_eq!(p.there().await, ["P1 booked"]);

    // The one place is gone. The next member hears it by the name that offers the waitlist.
    let full = p.send(&p.other, "one", "POST", "/v1/me/bookings", p.ask()).await;
    assert_eq!((full.status, full.error()), (409, "full"), "{}", full.text);

    let gone = p.ada("DELETE", &format!("/v1/me/bookings/{}", made.body["id"].as_str().unwrap()), None).await;
    assert_eq!((gone.status, &gone.body["state"]), (200, &json!("cancelled")), "{}", gone.text);
    assert_eq!(p.there().await, ["P1 cancelled"]);
    let (who, member): (String, bool) =
        sqlx::query_as("SELECT string_agg(DISTINCT actor ->> 'kind', ','), bool_and(member_id IS NOT NULL) FROM platform.command")
            .fetch_one(&p.f.pool)
            .await
            .unwrap();
    assert_eq!((who.as_str(), member), ("member", true), "the log names the member who asked");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_is_late_is_checked_and_only_its_member_can_read_it(pool: PgPool) {
    let p = phone(pool).await;
    p.f.next(&[Fault::AnswerLost]).await;
    let first = p.send(&p.bearer, "the same", "POST", "/v1/me/bookings", p.ask()).await;
    assert_eq!((first.status, &first.body["state"]), (202, &json!("checking")), "{}", first.text);
    assert_eq!(first.body["detail"], "We are checking whether this went through. Please do not do it again yet.");
    let url = first.body["url"].as_str().unwrap();
    assert_eq!(p.ada("GET", url, None).await.body["state"], "checking");
    assert_eq!(p.send(&p.other, "x", "GET", url, None).await.status, 404, "somebody else finds nothing there");
    let open = p.ada("GET", "/v1/me/requests", None).await;
    assert_eq!((open.status, open.body.as_array().unwrap().len()), (200, 1), "{}", open.text);
    assert_eq!((&open.body[0]["id"], &open.body[0]["class_id"]), (&first.body["id"], &json!(p.class)), "a page that is opened again finds it at the class");
    assert_eq!((&open.body[0]["name"], &open.body[0]["time_zone"]), (&json!("Row"), &json!("America/New_York")), "{}", open.text);
    assert!(open.body[0]["starts_at"].is_string(), "{}", open.text);
    let result = open.body[0]["result_id"].clone();
    assert_eq!(p.send(&p.other, "x", "GET", "/v1/me/requests", None).await.body, json!([]), "and nobody else does");

    p.f.pass(60).await;
    due(&program(&p.f.app).await).await.unwrap();
    let now = p.ada("GET", url, None).await;
    assert_eq!((&now.body["state"], &now.body["booking"]["state"]), (&json!("done"), &json!("booked")), "{}", now.text);
    assert_eq!(now.body["booking"]["id"], result);
    assert_eq!(p.ada("GET", "/v1/me/requests", None).await.body, json!([]), "nothing is open any more");
    let again = p.send(&p.bearer, "the same", "POST", "/v1/me/bookings", p.ask()).await;
    assert_eq!((again.status, &again.body["id"]), (201, &now.body["booking"]["id"]), "the same key hears how it ended: {}", again.text);
    assert_eq!(p.there().await, ["P1 booked"], "it was asked for once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn trouble_there_never_signs_a_member_out_and_its_words_stay_with_staff(pool: PgPool) {
    let p = phone(pool).await;
    p.f.next(&[Fault::Down]).await;
    let down = p.ada("POST", "/v1/me/bookings", p.ask()).await;
    assert_eq!((down.status, down.body["detail"].as_str().unwrap()), (503, "This was not done. Please try again."), "{}", down.text);
    let mut system = p.f.system().await.other;
    system.people.get_mut("P1").unwrap().blocked = true;
    p.f.faults(system, &[]).await;
    let no = p.ada("POST", "/v1/me/bookings", p.ask()).await;
    assert_eq!((no.status, no.body["detail"].as_str().unwrap()), (409, "This cannot be done online. Please ask the club."), "{}", no.text);
    let words: Option<String> =
        sqlx::query_scalar("SELECT words FROM platform.command WHERE state = 'refused' ORDER BY asked_at DESC LIMIT 1").fetch_one(&p.f.pool).await.unwrap();
    assert_eq!(words.as_deref(), Some("They cannot book."), "staff read what the current system said");

    p.f.next(&[Fault::WrongKey]).await;
    let closed = p.ada("POST", "/v1/me/bookings", p.ask()).await;
    assert!([202, 503].contains(&closed.status), "Harbor's own key was refused there: {} {}", closed.status, closed.text);
    assert_eq!(p.ada("GET", "/v1/me", None).await.status, 200, "the member is still signed in");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_hears_whether_the_club_has_switched(pool: PgPool) {
    let p = phone(pool).await;
    let not_yet = async || p.ada("GET", "/v1/me", None).await.body["not_yet"].clone();
    assert_eq!(not_yet().await, json!(false), "their classes are passed on already");
    assert_eq!(p.f.save(1, &[]).await.status, 200);
    assert_eq!(not_yet().await, json!(true), "Harbor only follows");
    // One membership at a club that works in Harbor is enough.
    let run = async |sql: &'static str| sqlx::raw_sql(sql).execute(&p.f.pool).await.unwrap();
    run("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here' WHERE area = 'memberships'").await;
    assert_eq!(not_yet().await, json!(false));
    run("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'there' WHERE area = 'memberships'").await;
    assert_eq!(not_yet().await, json!(true));
    run("DELETE FROM platform.connected").await;
    assert_eq!(not_yet().await, json!(true), "and without a connection");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_staff_asked_for_is_not_the_members_to_read(pool: PgPool) {
    let p = phone(pool).await;
    p.f.next(&[Fault::AnswerLost]).await;
    let staff = common::with_person(&p.f.app, &["bookings.write", "schedule.read", "people.read", "desk.use"]).await;
    let asked = staff.send("POST", "/v1/bookings", Some(json!({ "session_id": p.class, "person_id": p.f.ada, "or_wait": false }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    let same = p.ada("POST", "/v1/me/bookings", p.ask()).await;
    assert_eq!((same.status, same.error()), (409, "still_checking"), "{}", same.text);
    let theirs = p.ada("GET", &format!("/v1/me/requests/{}", asked.body["id"].as_str().unwrap()), None).await;
    assert_eq!(theirs.status, 404, "{}", theirs.text);
    assert_eq!(p.ada("GET", "/v1/me/requests", None).await.body, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_entry_card_shows_the_code_of_whoever_decides_at_the_door(pool: PgPool) {
    let p = phone(pool).await;
    // Harbor follows, and has no say at the doors.
    let ask = json!({ "club_id": p.f.club });
    let none = p.ada("POST", "/v1/me/entry-cards", Some(ask.clone())).await;
    assert_eq!((none.status, none.body["detail"].as_str().unwrap()), (409, "This cannot be done online. Please ask the club."), "{}", none.text);

    assert_eq!(p.f.save(1, &["classes", "access"]).await.status, 200);
    let shown = p.ada("POST", "/v1/me/entry-cards", Some(ask.clone())).await;
    let card = &shown.body["cards"][0];
    assert_eq!((shown.status, &card["pass"], &card["code"]["drawn"]), (200, &Value::Null, &json!("qr")), "{}", shown.text);
    let code = card["code"]["text"].as_str().unwrap();
    assert!(code.ends_with(".P1") && card["code"]["good_until"].is_string(), "{code}");
    assert_eq!(shown.headers["cache-control"], "no-store");
    let kept: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM platform.audit_log a WHERE a::text LIKE '%' || $1 || '%') + (SELECT count(*) FROM platform.outbox_event e WHERE e::text LIKE '%' || $1 || '%')")
        .bind(code)
        .fetch_one(&p.f.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0, "the code is written down nowhere");

    // Without an answer from there it is Harbor's code, and Harbor's own reader takes it.
    p.f.next(&[Fault::Down]).await;
    let down = p.ada("POST", "/v1/me/entry-cards", Some(ask.clone())).await;
    let harbors = |r: &Reply| r.body["cards"][0]["code"]["text"].as_str().unwrap().to_string();
    assert!(down.status == 200 && harbors(&down).starts_with("HB3"), "{}", down.text);
    let scan = async |text: String| p.f.boss.send("POST", "/v1/desk/scan", Some(json!({ "club_id": p.f.club, "text": text }))).await.body;
    let in_there = scan(harbors(&down)).await;
    assert_eq!((&in_there["entry"]["let_in"], &in_there["said"]["by"]), (&json!(true), &json!("current_system")), "{in_there}");
    // A phone that signs has a pass as well, once the member moved the code there.
    let mine = p.tied().await;
    assert_eq!(p.cards(&mine, false).await.error(), "pass_elsewhere");
    let own = p.cards(&mine, true).await;
    let card = &own.body["cards"][0];
    assert_eq!((own.status, card["code"]["text"].as_str().unwrap().ends_with(".P1"), card["pass"]["id"].is_string()), (200, true, true), "{}", own.text);

    // After the switch the same request gives Harbor's code. The app asks as before and learns nothing.
    sqlx::raw_sql("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here' WHERE area = 'access'").execute(&p.f.pool).await.unwrap();
    let after = p.ada("POST", "/v1/me/entry-cards", Some(json!({ "club_id": p.f.club, "move_here": true }))).await;
    let card = &after.body["cards"][0];
    assert_eq!((after.status, &card["code"]["drawn"], card["code"]["good_until"].is_string()), (200, &json!("qr"), true), "{}", after.text);
    assert!(harbors(&after).starts_with("HB3"));
    let entry = scan(harbors(&after)).await;
    assert_eq!(entry["entry"]["let_in"], json!(true), "{entry}");
}

/// A parent shows the code of a child only where the system that decides at the door knows the child.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_code_of_a_child_is_offered_only_where_the_door_knows_the_child(pool: PgPool) {
    let p = phone(pool).await;
    assert_eq!(p.f.save(1, &["classes", "access"]).await.status, 200);
    let of =
        async |name: &str| sqlx::query_scalar::<_, Uuid>("SELECT id FROM people.person WHERE first_name = $1").bind(name).fetch_one(&p.f.pool).await.unwrap();
    let (ada, ben) = (of("Ada").await, of("Ben").await);
    // The other system keeps the people, so a family comes from there, as an import brings it.
    let mut tx = p.f.pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    sqlx::query("UPDATE people.person SET home_club_id = $1 WHERE id = $2").bind(p.f.club).bind(ben).execute(&mut *tx).await.unwrap();
    sqlx::query(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) VALUES (gen_random_uuid(), $1, $2, 'guardian', '{book_for}')",
    )
    .bind(ada)
    .bind(ben)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let bens = format!("/v1/me/entry-code?person_id={ben}");
    let own = p.ada("GET", "/v1/me/entry-code", None).await;
    let listed: Vec<Uuid> = serde_json::from_value(own.body["people"].clone()).unwrap();
    assert!(listed.len() == 2 && listed.contains(&ada) && listed.contains(&ben), "{}", own.text);
    let shown = p.ada("GET", &bens, None).await;
    assert_eq!((shown.status, &shown.body["person_id"]), (200, &json!(ben)), "{}", shown.text);

    // The other system never had him, so its door would take no code for him.
    let gone = sqlx::query("DELETE FROM platform.import_record WHERE file = 'people' AND target_id = $1").bind(ben).execute(&p.f.pool).await.unwrap();
    assert_eq!(gone.rows_affected(), 1);
    let own = p.ada("GET", "/v1/me/entry-code", None).await;
    assert_eq!((own.status, &own.body["person_id"], &own.body["people"]), (200, &json!(ada), &json!([ada])), "{}", own.text);
    let (no, none) = (p.ada("GET", &bens, None).await, p.ada("GET", &format!("/v1/me/entry-code?person_id={}", Uuid::now_v7()), None).await);
    assert_eq!((no.status, &no.body), (404, &none.body), "{}", no.text);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_entry_code_is_on_one_phone_and_moves_only_when_asked(pool: PgPool) {
    let p = phone(pool).await;
    assert_eq!(p.f.save(1, &["access"]).await.status, 200);
    let (first, second) = (p.tied().await, p.tied().await);
    let one = p.cards(&first, false).await;
    assert_eq!(one.status, 200, "{}", one.text);
    let again = p.cards(&first, false).await;
    assert_eq!(again.body["cards"][0]["pass"]["id"], one.body["cards"][0]["pass"]["id"], "the same phone keeps its pass");
    let no = p.cards(&second, false).await;
    assert_eq!((no.status, no.error()), (409, "pass_elsewhere"), "{}", no.text);
    let moved = p.cards(&second, true).await;
    assert_eq!(moved.status, 200, "{}", moved.text);
    assert_eq!(p.cards(&first, false).await.error(), "pass_elsewhere");
    let live: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM access.live_pass").fetch_all(&p.f.pool).await.unwrap();
    assert_eq!(json!(live), json!([moved.body["cards"][0]["pass"]["id"]]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_code_the_phone_makes_opens_harbors_reader_before_and_after_the_switch(pool: PgPool) {
    let p = phone(pool).await;
    assert_eq!(p.f.save(1, &["access"]).await.status, 200);
    let mine = p.tied().await;
    let card = p.cards(&mine, false).await;
    assert_eq!(card.status, 200, "{}", card.text);
    let pass: Uuid = card.body["cards"][0]["pass"]["id"].as_str().unwrap().parse().unwrap();
    // Each code is a few seconds later than the one before, because a code opens once.
    let scan = async |later: i64| {
        let at = u32::try_from(Utc::now().timestamp() + later).unwrap();
        let signed = mine.0.pair.sign(&SystemRandom::new(), &message(pass, at)).unwrap();
        let text = write(pass, at, signed.as_ref().try_into().unwrap());
        let got = p.f.boss.send("POST", "/v1/desk/scan", Some(json!({ "club_id": p.f.club, "text": text }))).await;
        assert_eq!(got.status, 200, "{}", got.body);
        // The next scan is a visit of its own, long after this one.
        let later = "DELETE FROM access.asked; UPDATE access.entry SET happened_at = happened_at - interval '1 day'";
        common::past_the_rules(&p.f.pool, later).await;
        assert_eq!(got.body["again"], json!(false), "{}", got.body);
        (got.body["entry"]["let_in"].clone(), got.body["said"]["by"].clone())
    };
    assert_eq!(scan(0).await, (json!(true), json!("current_system")));
    let mut system = p.f.system().await.other;
    system.memberships.clear();
    p.f.faults(system, &[]).await;
    assert_eq!(scan(2).await, (json!(false), json!("current_system")), "without a membership there it opens nothing");

    // Harbor decides now. The other system would still refuse her, so nobody asked it.
    sqlx::raw_sql("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here' WHERE area = 'access'").execute(&p.f.pool).await.unwrap();
    assert_eq!(scan(4).await.0, json!(true));
}

fn with(mut ask: Value, seen: &str) -> Value {
    ask["seen"] = json!(seen);
    ask
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_freezes_and_leaves_there_after_hearing_that_it_may_cost_something(pool: PgPool) {
    let p = phone(pool).await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM memberships.membership").fetch_one(&p.f.pool).await.unwrap();
    let (options, changes) = (format!("/v1/me/memberships/{id}/options"), format!("/v1/me/memberships/{id}/changes"));
    let freeze = json!({ "kind": "freeze", "from": common::day(), "until": common::day() + Days::new(20) });
    // Harbor only follows.
    let none = p.ada("GET", &options, None).await;
    assert_eq!((&none.body["freeze"], &none.body["note"]), (&Value::Null, &json!("This cannot be done online. Please ask the club.")), "{}", none.text);
    assert_eq!(p.ada("POST", &changes, Some(freeze.clone())).await.status, 409);

    assert_eq!(p.f.save(1, &["classes", "memberships"]).await.status, 200);
    let may = p.ada("GET", &options, None).await;
    assert_eq!(
        (may.body["freeze"]["least_days"].as_i64(), &may.body["freeze"]["fee"]),
        (Some(7), &Value::Null),
        "the price there is not Harbor's: {}",
        may.text
    );
    assert_eq!((&may.body["cancel"]["early"], &may.body["cancel"]["offer"]), (&Value::Null, &json!([])), "only a last day can be asked for: {}", may.text);
    for other in [
        json!({ "kind": "leave_early" }),
        json!({ "kind": "unfreeze" }),
        json!({ "kind": "freeze", "from": common::day(), "until": common::day() + Days::new(20), "freeze_kind": "medical" }),
    ] {
        assert_eq!(p.ada("POST", &format!("{changes}/preview"), Some(other.clone())).await.status, 409, "{other}");
        assert_eq!(p.ada("POST", &changes, Some(other.clone())).await.status, 409, "{other}");
    }
    let shown = p.ada("POST", &format!("{changes}/preview"), Some(freeze.clone())).await;
    assert_eq!(
        (&shown.body["says"][1], &shown.body["fee"]),
        (&json!("The club may charge a fee for this. Ask the club what it costs before you go on."), &Value::Null),
        "{}",
        shown.text
    );
    assert_eq!(p.f.system().await.other.memberships["MP1"].frozen, None, "looking asks for nothing");

    assert_eq!(p.ada("POST", &changes, Some(freeze.clone())).await.status, 422, "nobody looked at it first");
    assert_eq!(p.ada("POST", &changes, Some(with(freeze.clone(), "older"))).await.body["type"], "changed_since");
    p.f.next(&[Fault::AnswerLost]).await;
    let asked = p.ada("POST", &changes, Some(with(freeze, shown.body["seen"].as_str().unwrap()))).await;
    assert_eq!((asked.status, &asked.body["state"], &asked.body["what"]), (202, &json!("checking"), &json!("freeze")), "{}", asked.text);
    let url = asked.body["url"].as_str().unwrap();
    assert_eq!(p.send(&p.other, "x", "GET", url, None).await.status, 404);
    p.f.pass(120).await;
    due(&program(&p.f.app).await).await.unwrap();
    assert_eq!(p.ada("GET", url, None).await.body["state"], "done");
    assert!(p.f.system().await.other.memberships["MP1"].frozen.is_some());

    let soon = p.ada("POST", &changes, Some(json!({ "kind": "cancel", "last_day": common::day() + Days::new(3) }))).await;
    assert_eq!(soon.status, 422, "the plan's notice holds here too: {}", soon.text);
    let leave = json!({ "kind": "cancel", "last_day": null });
    let seen = p.ada("POST", &format!("{changes}/preview"), Some(leave.clone())).await.body["seen"].as_str().unwrap().to_string();
    let left = p.ada("POST", &changes, Some(with(leave, &seen))).await;
    assert_eq!((left.status, &left.body["state"]), (202, &json!("done")), "{}", left.text);
    assert_eq!(p.f.system().await.other.memberships["MP1"].ends_on, Some(common::day() + Days::new(30)));
    let theirs = p.send(&p.other, "y", "POST", &changes, Some(json!({ "kind": "cancel", "last_day": null }))).await;
    assert_eq!(theirs.status, 404, "{}", theirs.text);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_app_shows_no_balance_and_opens_no_payment_where_another_system_bills(pool: PgPool) {
    let p = phone(pool).await;
    let shown = p.ada("GET", "/v1/me/balance", None).await;
    let one = &shown.body[0];
    assert_eq!((&one["kept_elsewhere"], &one["owes_minor"], &one["pays_with"]), (&json!(true), &Value::Null, &Value::Null), "{}", shown.text);
    let pay = json!({ "club_id": p.f.club, "purpose": "pay", "return_url": common::members::BACK });
    let no = p.ada("POST", "/v1/me/payment-pages", Some(pay)).await;
    assert_eq!((no.status, no.body["detail"].as_str().unwrap()), (409, "This cannot be done online. Please ask the club."), "{}", no.text);
}

/// The rules are kept there. What Harbor would say by its own copy is not shown as if it were certain.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_there_has_no_cover_and_no_cost_by_harbors_rules(pool: PgPool) {
    let p = phone(pool).await;
    let covers = p.ada("GET", &format!("/v1/me/classes/{}/cover", p.class), None).await;
    let ada: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Ada'").fetch_one(&p.f.pool).await.unwrap();
    let hers = covers.body.as_array().unwrap().iter().find(|c| c["person_id"] == json!(ada)).cloned();
    assert_eq!(
        hers,
        Some(json!({ "person_id": ada, "covered": true, "by": null, "why": null, "late_cost": null, "missed_cost": null, "sign_first": [] })),
        "{}",
        covers.text
    );

    sqlx::query("UPDATE bookings.booking_rule SET late_cancel = 'fee', no_show = 'fee', fee_minor = 1000").execute(&p.f.pool).await.unwrap();
    let (today, last) = (common::day(), common::day() + Days::new(7));
    let listed = p.ada("GET", &format!("/v1/me/classes?club_id={}&from={today}&to={last}", p.f.club), None).await;
    let class = &listed.body["classes"][0];
    assert_eq!((&class["state"], &class["late_cost"], &class["missed_cost"]), (&json!("open"), &Value::Null, &Value::Null), "{}", listed.text);

    let sql = "SELECT platform.billed_by_harbor($1, $2)";
    assert!(!sqlx::query_scalar::<_, bool>(sql).bind(p.f.club).bind(ada).fetch_one(&p.f.pool).await.unwrap());
    let held = p.ada("GET", "/v1/me/memberships", None).await;
    assert_eq!((&held.body[0]["pays"], &held.body[0]["next_payment"]), (&json!(true), &Value::Null), "{}", held.text);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_reads_only_their_own_visits(pool: PgPool) {
    let p = phone(pool).await;
    for (who, let_in, hours) in [("Ada", true, 2), ("Ada", false, 3), ("Cleo", true, 4), ("Ada", true, 5)] {
        sqlx::query(
            "INSERT INTO access.entry (id, club_id, person_id, let_in, how, reason, words, actor, happened_at)
             SELECT gen_random_uuid(), $1, id, $3, 'no_card', 'ok', 'ok', '{}', now() - make_interval(hours => $4) FROM people.person WHERE first_name = $2",
        )
        .bind(p.f.club)
        .bind(who)
        .bind(let_in)
        .bind(hours)
        .execute(&p.f.pool)
        .await
        .unwrap();
    }
    let first = p.ada("GET", "/v1/me/visits?limit=1", None).await;
    assert_eq!((first.body["visits"].as_array().unwrap().len(), first.body["next"].is_string()), (1, true), "{}", first.text);
    let other = &first.body["kept_elsewhere"];
    assert_eq!((&other[0]["club_id"], &other[0]["since"]), (&json!(p.f.club), &Value::Null), "the list is not all of them, and says so");
    let rest = p.ada("GET", &format!("/v1/me/visits?after={}", first.body["next"].as_str().unwrap()), None).await;
    let rest = &rest.body;
    assert_eq!((rest["visits"].as_array().unwrap().len(), &rest["next"], &rest["visits"][0]["person_id"]), (1, &Value::Null, &json!(p.f.ada)), "{rest}");

    // After the switch the day it begins, by the clock of the club.
    sqlx::query("UPDATE platform.club SET time_zone = 'America/New_York' WHERE id = $1").bind(p.f.club).execute(&p.f.pool).await.unwrap();
    let switched = "UPDATE platform.run_by SET runner = 'here', since = '2026-01-05T03:00:00Z' WHERE area = 'access'";
    sqlx::query(switched).execute(&p.f.pool).await.unwrap();
    let now = p.ada("GET", "/v1/me/visits", None).await;
    assert_eq!(now.body["kept_elsewhere"][0]["since"], "2026-01-04", "{}", now.text);
    // A club that began with Harbor has all of them.
    sqlx::query("DELETE FROM platform.run_by WHERE area = 'access'").execute(&p.f.pool).await.unwrap();
    let all = p.ada("GET", "/v1/me/visits", None).await;
    assert_eq!(all.body["kept_elsewhere"], json!([]), "{}", all.text);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_works_in_harbor_is_shown_on_its_own_site(pool: PgPool) {
    let p = phone(pool).await;
    let site = async |path: &str| {
        let r = Request::builder().uri(path).header("x-harbor-key", &p.w.key).body(Body::empty()).unwrap();
        let (parts, body) = behind(p.f.app.clone(), Arc::new(OnlyReads)).oneshot(r).await.unwrap().into_parts();
        let text = String::from_utf8_lossy(&body.collect().await.unwrap().to_bytes()).into_owned();
        (parts.status.as_u16(), serde_json::from_str::<Value>(&text).unwrap_or(Value::Null))
    };
    let schedule = format!("/v1/public/schedule?club_id={}", p.f.club);
    let (status, clubs) = site("/v1/public/clubs").await;
    assert_eq!((status, &clubs[0]["id"]), (200, &json!(p.f.club)), "{clubs}");
    // The parts of this test have no timetable to give. The club is known all the same.
    assert_eq!(site(&schedule).await.0, 501);
    // Only following, it still belongs to the other system.
    assert_eq!(p.f.save(1, &[]).await.status, 200);
    assert_eq!((site("/v1/public/clubs").await.1, site(&schedule).await.0), (json!([]), 404));
}
