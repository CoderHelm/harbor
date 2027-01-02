//! Who speaks for a school, and what a renter is told when dates are held, confirmed, moved or cancelled.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use chrono::Duration;
use common::desk::email;
use common::{Client, Reply, with_key, with_person};
use harbor::app::Job;
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

const RENTALS: &str = "/v1/rental-agreements";
const DESK: &[&str] = &["schedule.read", "schedule.write", "bookings.write", "people.read", "people.write", "memberships.write"];

async fn send(app: &harbor::app::App, who: &Client, method: &str, path: &str, version: &Value, body: Option<Value>) -> Reply {
    let mut client = Client::new(app);
    client.headers = who.headers.clone();
    client.with("if-match", &format!("\"{version}\"")).send(method, path, body).await
}
fn said(r: &Reply) -> &str {
    r.body["detail"].as_str().unwrap_or_default()
}

struct School {
    t: Town,
    desk: Client,
    school: Uuid,
    /// Two adults with an address, and a child.
    people: Vec<Uuid>,
    child: Uuid,
}

impl School {
    async fn new(pool: PgPool) -> Self {
        let t = Town::new(pool).await;
        let desk = with_person(&t.app, DESK).await;
        let people = t.people(2, "1980-01-01", false).await;
        for (n, person) in people.iter().enumerate() {
            email(&t.app.pool, *person, &format!("contact{n}@example.com")).await;
        }
        let child = t.people(1, "2020-01-01", false).await[0];
        let made = desk.send("POST", "/v1/companies", Some(json!({ "name": "Saltmarsh School", "sort": "school" }))).await;
        assert_eq!((made.status.as_u16(), &made.body["sort"]), (201, &json!("school")), "{}", made.body);
        let school = id(&made.body).parse().unwrap();
        let writer = with_person(&t.app, &["messages.send", "settings.manage"]).await;
        let setup = json!({ "address": "https://harbor.example.com", "links": {}, "language": "en", "version": 1 });
        assert_eq!(writer.send("PUT", "/v1/message-setup", Some(setup)).await.status, 200);
        let rule = json!({ "club_id": t.club, "sends_from": "2020-01-01T00:00:00Z", "quiet_from": "00:00:00", "quiet_until": "00:00:00", "most_a_day": 50, "price_days": 30, "postal": "1 Pier Road", "version": 0 });
        assert_eq!(writer.send("PUT", "/v1/message-rules", Some(rule)).await.status, 200);
        Self { t, desk, school, people, child }
    }

    async fn add(&self, person: Uuid, roles: Value) -> Reply {
        self.desk.send("POST", &format!("/v1/companies/{}/contacts", self.school), Some(json!({ "person_id": person, "roles": roles }))).await
    }

    fn weeks(&self, many: i64) -> Vec<Value> {
        (0..many).map(|n| json!({ "space_id": self.t.room, "starts_local": at(3 + 7 * n, "17:00"), "minutes": 60 })).collect()
    }

    async fn rents(&self, many: i64, with: Value) -> Reply {
        let mut body = json!({ "club_id": self.t.club, "company_id": self.school, "title": "Winter training", "dates": self.weeks(many) });
        for (k, v) in with.as_object().unwrap() {
            body[k] = v.clone();
        }
        self.desk.send("POST", RENTALS, Some(body)).await
    }

    async fn does(&self, rental: &Value, what: &str, body: Value) -> Value {
        let r = send(&self.t.app, &self.desk, "POST", &format!("{RENTALS}/{}/{what}", id(rental)), &rental["version"], Some(body)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }

    /// Kind and reader of all that was written since the last look, with the texts.
    async fn told(&self) -> (Vec<(String, String)>, String) {
        self.t.app.run(Job::Route, None).await.unwrap();
        let new: Vec<(String, String, String, String)> =
            sqlx::query_as("SELECT kind, coalesce(address, ''), subject || ' ' || body, state FROM messages.message WHERE NOT test ORDER BY id")
                .fetch_all(&self.t.app.pool)
                .await
                .unwrap();
        self.t.sql("UPDATE messages.message SET test = true").await.unwrap();
        assert!(new.iter().all(|m| m.3 == "sent"), "{new:?}");
        (new.iter().map(|m| (m.0.clone(), m.1.clone())).collect(), new.into_iter().map(|m| m.2).collect::<Vec<_>>().join("\n"))
    }
}

fn to(kind: &str, who: usize) -> Vec<(String, String)> {
    vec![(kind.into(), format!("contact{who}@example.com"))]
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_school_has_contacts_who_are_adults_and_one_of_them_gets_the_bills(pool: PgPool) {
    let s = School::new(pool).await;
    let r = s.add(s.people[0], json!(["bills", "books", "books"])).await;
    assert_eq!((r.status.as_u16(), &r.body[0]["roles"], &r.body[0]["email"]), (201, &json!(["books", "bills"]), &json!("contact0@example.com")), "{}", r.body);
    let first = r.body[0].clone();
    for (person, roles, why) in [
        (s.people[0], json!(["signs"]), "This person is a contact already."),
        (s.people[1], json!(["bills"]), "Another contact gets the bills. Change that one first."),
        (s.people[1], json!([]), "Choose at least one thing this contact does."),
        (s.people[1], json!(["pays"]), "Choose at least one thing this contact does."),
        (Uuid::now_v7(), json!(["books"]), "There is no such person."),
    ] {
        let r = s.add(person, roles).await;
        assert_eq!((r.status.as_u16(), said(&r)), (422, why));
    }
    let r = s.add(s.child, json!(["books"])).await;
    assert_eq!(r.status, 422);
    assert!(said(&r).ends_with("is a child. Only an adult can be a contact."), "{}", r.body);
    assert_eq!(s.add(s.people[1], json!(["signs"])).await.status, 201);

    let one = format!("/v1/company-contacts/{}", id(&first));
    let r = send(&s.t.app, &s.desk, "PATCH", &one, &first["version"], Some(json!({ "roles": ["books"] }))).await;
    assert_eq!((r.status.as_u16(), &r.body[0]["roles"], &r.body[0]["version"]), (200, &json!(["books"]), &json!(2)), "{}", r.body);
    assert_eq!(send(&s.t.app, &s.desk, "POST", &format!("{one}/end"), &first["version"], None).await.status, 412);
    let r = send(&s.t.app, &s.desk, "POST", &format!("{one}/end"), &json!(2), None).await;
    assert_eq!((r.status.as_u16(), r.body.as_array().unwrap().len()), (200, 1));
    assert_eq!(send(&s.t.app, &s.desk, "POST", &format!("{one}/end"), &json!(3), None).await.status, 409);
    // The same person can come back.
    assert_eq!(s.add(s.people[0], json!(["books"])).await.status, 201);

    let key = with_key(&s.t.app, DESK).await;
    let body = json!({ "person_id": s.people[1], "roles": ["books"] });
    assert_eq!(key.send("POST", &format!("/v1/companies/{}/contacts", s.school), Some(body)).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_unknown_age_is_asked_for_a_contact(pool: PgPool) {
    let s = School::new(pool).await;
    sqlx::query("UPDATE people.person SET birth_date = NULL, adult_said = NULL WHERE id = $1").bind(s.people[0]).execute(&s.t.app.pool).await.unwrap();
    let r = s.add(s.people[0], json!(["books"])).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (409, &json!("adult_unknown")), "{}", r.body);
    let body = json!({ "person_id": s.people[0], "roles": ["books"], "adult": true });
    assert_eq!(s.desk.send("POST", &format!("/v1/companies/{}/contacts", s.school), Some(body)).await.status, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_contact_who_booked_hears_of_every_change(pool: PgPool) {
    let s = School::new(pool).await;
    assert_eq!(s.add(s.people[0], json!(["books"])).await.status, 201);
    let r = s.rents(3, json!({ "booked_by_id": s.people[1] })).await;
    assert_eq!((r.status.as_u16(), said(&r)), (422, "This person does not book for the company. Choose another contact."));
    let day = (today() + Duration::days(2)).to_string();
    let r = s.rents(3, json!({ "booked_by_id": s.people[0], "held_until": day })).await;
    assert_eq!((r.status.as_u16(), &r.body["contact"]["has_email"], &r.body["contact"]["books"]), (201, &json!(true), &json!(true)), "{}", r.body);
    let held = r.body;
    let (told, text) = s.told().await;
    assert_eq!(told, to("rental_held", 0));
    assert!(text.contains("3 dates") && text.contains("Winter training") && text.contains("Saltmarsh School") && text.contains("the end of"), "{text}");

    let sure = s.does(&held, "confirm", Value::Null).await;
    assert_eq!(s.told().await.0, to("rental_confirmed", 0));

    let first = format!("dates/{}", sure["dates"][0]["id"].as_str().unwrap());
    let moved = s.does(&sure, &format!("{first}/move"), json!({ "space_id": s.t.room, "starts_local": at(4, "18:00"), "minutes": 60 })).await;
    let (told, text) = s.told().await;
    assert_eq!(told, to("rental_moved", 0));
    assert!(text.contains("Before") && text.contains("Your other dates stay as they are."), "{text}");

    let less = s.does(&moved, &format!("{first}/cancel"), json!({ "reason": "The coach called us names", "by_club": true })).await;
    let (told, text) = s.told().await;
    assert_eq!(told, to("rental_date_cancelled", 0));
    assert!(text.contains("We had to cancel this and are sorry.") && !text.contains("called us names"), "{text}");

    // From here on another one of the school hears of it.
    assert_eq!(s.add(s.people[1], json!(["books", "signs"])).await.status, 201);
    let other = s.does(&less, "contact", json!({ "booked_by_id": s.people[1] })).await;
    assert!(s.told().await.0.is_empty());
    s.does(&other, "cancel", json!({ "reason": "No school" })).await;
    let (told, text) = s.told().await;
    assert_eq!(told, to("rental_cancelled", 1));
    assert!(text.contains("2 dates") && !text.contains("We had to cancel") && !text.contains("No school"), "{text}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_hears_of_it_without_a_contact_or_when_staff_say_so(pool: PgPool) {
    let s = School::new(pool).await;
    let none = s.rents(2, json!({})).await.body;
    assert_eq!(none["contact"], Value::Null);
    let first = format!("dates/{}/cancel", none["dates"][0]["id"].as_str().unwrap());
    s.does(&none, &first, json!({ "reason": "x" })).await;
    assert!(s.told().await.0.is_empty());

    let contact = s.add(s.people[0], json!(["books"])).await.body[0].clone();
    let one = s.does(&s.desk.get(&format!("{RENTALS}/{}", id(&none))).await.body, "contact", json!({ "booked_by_id": s.people[0] })).await;
    let second = format!("dates/{}/move", one["dates"][1]["id"].as_str().unwrap());
    let moved = s.does(&one, &second, json!({ "space_id": s.t.room, "starts_local": at(11, "18:00"), "minutes": 60, "tell": false })).await;
    assert!(s.told().await.0.is_empty());
    // One who no longer books for the school hears nothing, and the rental says so.
    let end = format!("/v1/company-contacts/{}/end", id(&contact));
    assert_eq!(send(&s.t.app, &s.desk, "POST", &end, &contact["version"], None).await.status, 200);
    let now = s.desk.get(&format!("{RENTALS}/{}", id(&moved))).await.body;
    assert_eq!(now["contact"]["books"], json!(false));
    s.does(&now, "cancel", json!({ "reason": "x" })).await;
    assert!(s.told().await.0.is_empty());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_hold_that_ends_soon_is_said_once_and_again_when_it_is_held_longer(pool: PgPool) {
    let s = School::new(pool).await;
    s.add(s.people[0], json!(["books"])).await;
    let day = (today() + Duration::days(2)).to_string();
    let held = s.rents(2, json!({ "booked_by_id": s.people[0], "held_until": day })).await.body;
    s.told().await;
    let soon = "UPDATE rentals.agreement SET held_until = now() + interval '20 hours', hold_told_at = NULL";
    let app = common::program(&s.t.app).await;
    app.run(Job::Follow, None).await.unwrap();
    assert!(s.told().await.0.is_empty(), "it is more than a day away");
    s.t.sql(soon).await.unwrap();
    for _ in 0..2 {
        app.run(Job::Follow, None).await.unwrap();
    }
    assert_eq!(s.told().await.0, to("rental_hold_ends", 0));
    let held = s.desk.get(&format!("{RENTALS}/{}", id(&held))).await.body;
    let longer = s.does(&held, "hold", json!({ "held_until": day })).await;
    assert_eq!(s.told().await.0, to("rental_held", 0));
    // Confirmed between the look and the message.
    s.t.sql(soon).await.unwrap();
    app.run(Job::Follow, None).await.unwrap();
    s.does(&longer, "confirm", Value::Null).await;
    assert_eq!(s.told().await.0, to("rental_confirmed", 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_hold_that_ended_is_said_with_its_dates(pool: PgPool) {
    let s = School::new(pool).await;
    s.add(s.people[0], json!(["books"])).await;
    let day = (today() + Duration::days(2)).to_string();
    s.rents(2, json!({ "booked_by_id": s.people[0], "held_until": day })).await;
    s.told().await;
    s.t.sql("UPDATE rentals.agreement SET held_until = now() - interval '1 minute'").await.unwrap();
    common::program(&s.t.app).await.run(Job::Follow, None).await.unwrap();
    let (told, text) = s.told().await;
    assert_eq!(told, to("rental_hold_ended", 0));
    assert!(text.contains("Winter training") && text.matches("Studio 1").count() >= 2, "{text}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_asked_for_a_space_hears_the_answer(pool: PgPool) {
    let s = School::new(pool).await;
    let ask = |day| json!({ "space_id": s.t.room, "person_id": s.people[1], "purpose": "Choir practice", "starts_local": at(day, "20:00"), "minutes": 60 });
    let no = s.desk.send("POST", "/v1/rentals", Some(ask(5))).await.body;
    let r =
        s.desk.send("POST", &format!("/v1/rentals/{}/answer", id(&no)), Some(json!({ "state": "declined", "answer": "The hall is closed that week." }))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (told, text) = s.told().await;
    assert_eq!(told, to("rental_declined", 1));
    assert!(text.contains("The hall is closed that week.") && text.contains("Choir practice"), "{text}");
    // One that becomes a rental is told of once, with its dates.
    let yes = s.desk.send("POST", "/v1/rentals", Some(ask(6))).await.body;
    let dates = json!([{ "space_id": s.t.room, "starts_local": at(6, "20:00"), "minutes": 60 }]);
    let r = s.rents(1, json!({ "company_id": null, "person_id": s.people[1], "request_id": id(&yes), "dates": dates })).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(s.told().await.0, to("rental_confirmed", 1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_contact_with_two_records_is_one_after_they_are_joined(pool: PgPool) {
    let s = School::new(pool).await;
    s.add(s.people[0], json!(["books"])).await;
    s.add(s.people[1], json!(["signs", "bills"])).await;
    let held = s.rents(2, json!({ "booked_by_id": s.people[0] })).await.body;
    // The town's people differ in name and address, which does not stop a person from joining them.
    let staff = with_person(&s.t.app, &["people.read", "people.write", "accounts.read", "memberships.write"]).await.with("idempotency-key", "joined-once");
    let body = json!({ "other_id": s.people[0], "other_version": 1, "reason": "The same teacher" });
    let r = send(&s.t.app, &staff, "POST", &format!("/v1/people/{}/merge", s.people[1]), &json!(1), Some(body)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let contacts = s.desk.get(&format!("/v1/companies/{}/contacts", s.school)).await.body;
    let mut roles: Vec<&str> = contacts[0]["roles"].as_array().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
    roles.sort_unstable();
    assert_eq!((contacts.as_array().unwrap().len(), roles), (1, vec!["bills", "books", "signs"]), "{contacts}");
    let now = s.desk.get(&format!("{RENTALS}/{}", id(&held))).await.body;
    assert_eq!((&now["contact"]["person_id"], &now["contact"]["books"]), (&json!(s.people[1]), &json!(true)));
}
