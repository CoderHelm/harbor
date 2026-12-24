//! What a member hears in the club's own app while another system still gives the places.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use chrono::{DateTime, Duration, SubsecRound, Utc};
use common::front::{Front, followed_with};
use common::members::{HOME, Reply, World};
use harbor::app::router_with;
use harbor::connected::command::due;
use harbor::developer::parts::{Later, MemberBooking, Parts};
use harbor_core::acting::faults::Fault;
use harbor_core::acting::pretend::{Membership, Person, Session, System};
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
                free_until: None,
                late_cost: None,
                can_cancel: true,
            })
        })
    }
}

struct Phone {
    f: Front,
    class: Uuid,
    /// Ada's sign-in.
    bearer: String,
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
    system.sessions.insert("S1".into(), Session { places: 1, line: 1, starts_at: starts });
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
    Phone { f, class, bearer: signed.pop().unwrap(), other }
}

impl Phone {
    async fn send(&self, bearer: &str, key: &str, method: &str, path: &str, body: Option<Value>) -> Reply {
        let r = Request::builder().method(method).uri(path).header("authorization", bearer).header("idempotency-key", key);
        let r = match body {
            Some(b) => r.header("content-type", "application/json").body(Body::from(b.to_string())),
            None => r.body(Body::empty()),
        };
        let (parts, body) = router_with(self.f.app.clone(), Arc::new(OnlyReads)).oneshot(r.unwrap()).await.unwrap().into_parts();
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

    p.f.pass(60).await;
    due(&p.f.app).await.unwrap();
    let now = p.ada("GET", url, None).await;
    assert_eq!((&now.body["state"], &now.body["booking"]["state"]), (&json!("done"), &json!("booked")), "{}", now.text);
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
async fn what_staff_asked_for_is_not_the_members_to_read(pool: PgPool) {
    let p = phone(pool).await;
    p.f.next(&[Fault::AnswerLost]).await;
    let staff = common::with_key(&p.f.app, &["bookings.write", "schedule.read", "people.read", "desk.use"]).await;
    let asked = staff.send("POST", "/v1/bookings", Some(json!({ "session_id": p.class, "person_id": p.f.ada, "or_wait": false }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    let same = p.ada("POST", "/v1/me/bookings", p.ask()).await;
    assert_eq!((same.status, same.error()), (409, "still_checking"), "{}", same.text);
    let theirs = p.ada("GET", &format!("/v1/me/requests/{}", asked.body["id"].as_str().unwrap()), None).await;
    assert_eq!(theirs.status, 404, "{}", theirs.text);
}
