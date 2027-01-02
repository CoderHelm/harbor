//! Rentals: many dates for one renter, holds that end by themselves, and who may read a name.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use chrono::Duration;
use common::{Browser, Client, Reply, program, with_key, with_person};
use harbor::app::Job;
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

const RENTALS: &str = "/v1/rental-agreements";
const DESK: &[&str] = &["schedule.read", "schedule.write", "bookings.write", "people.read", "memberships.write"];

async fn send(app: &harbor::app::App, who: &Client, method: &str, path: &str, version: Option<&Value>, body: Option<Value>) -> Reply {
    let mut client = Client::new(app);
    client.headers = who.headers.clone();
    if let Some(v) = version {
        client = client.with("if-match", &format!("\"{v}\""));
    }
    client.send(method, path, body).await
}

struct Hall {
    t: Town,
    desk: Client,
    renter: Uuid,
}

impl Hall {
    async fn new(pool: PgPool) -> Self {
        let t = Town::new(pool).await;
        let desk = with_person(&t.app, DESK).await;
        let renter = t.people(1, "1980-01-01", false).await[0];
        Self { t, desk, renter }
    }

    /// Every seventh day from three days on, for an hour.
    fn weeks(&self, many: i64) -> Vec<Value> {
        (0..many).map(|n| json!({ "space_id": self.t.room, "starts_local": at(3 + 7 * n, "17:00"), "minutes": 60 })).collect()
    }

    fn ask(&self, dates: Vec<Value>, with: Value) -> Value {
        let mut body = json!({ "club_id": self.t.club, "person_id": self.renter, "title": "Winter training", "people": 20, "dates": dates });
        for (k, v) in with.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    }

    async fn made(&self, dates: Vec<Value>, with: Value) -> Value {
        let r = self.desk.send("POST", RENTALS, Some(self.ask(dates, with))).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.body
    }

    async fn does(&self, rental: &Value, what: &str, body: Option<Value>) -> Reply {
        send(&self.t.app, &self.desk, "POST", &format!("{RENTALS}/{}/{what}", id(rental)), Some(&rental["version"]), body).await
    }

    async fn read(&self, rental: &Value) -> Value {
        self.desk.get(&format!("{RENTALS}/{}", id(rental))).await.body
    }

    async fn class_at(&self, day: i64, clock: &str) -> Reply {
        self.t.post("/v1/schedule/sessions", self.t.session(&at(day, clock), json!({ "space_id": self.t.room }))).await
    }

    /// The day somebody chose is over.
    async fn day_is_over(&self, rental: &Value) {
        let sql = "UPDATE rentals.agreement SET held_until = now() - interval '1 minute' WHERE id = $1::uuid";
        assert_eq!(sqlx::query(sql).bind(id(rental)).execute(&self.t.app.pool).await.unwrap().rows_affected(), 1);
    }

    async fn holds(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM bookings.space_hold WHERE removed_at IS NULL").fetch_one(&self.t.app.pool).await.unwrap()
    }
}

fn soon() -> String {
    (today() + Duration::days(2)).to_string()
}

fn said(r: &Reply) -> &str {
    r.body["detail"].as_str().unwrap_or_default()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn ten_dates_are_kept_at_once_or_none(pool: PgPool) {
    let h = Hall::new(pool).await;
    assert_eq!(h.class_at(17, "17:30").await.status, 201);
    let look = json!({ "club_id": h.t.club, "person_id": h.renter, "dates": h.weeks(10) });
    let r = h.desk.send("POST", &format!("{RENTALS}/preview"), Some(look)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let taken: Vec<bool> = r.body["dates"].as_array().unwrap().iter().map(|d| !d["taken"].is_null()).collect();
    assert_eq!(taken, (0..10).map(|n| n == 2).collect::<Vec<_>>());
    assert!(r.body["dates"][2]["taken"].as_str().unwrap().contains("Studio 1 is taken by Row"), "{}", r.body);
    assert_eq!(r.body["adult"], json!(true));

    let r = h.desk.send("POST", RENTALS, Some(h.ask(h.weeks(10), json!({})))).await;
    assert_eq!(r.status, 409);
    assert!(said(&r).starts_with("1 of 10 dates is not available. Studio 1 is taken by Row"), "{}", r.body);
    assert_eq!(h.holds().await, 0);

    let mut free = h.weeks(10);
    free.remove(2);
    let made = h.made(free, json!({})).await;
    assert_eq!((&made["number"], &made["state"], &made["bills"], &made["left"]), (&json!(1), &json!("confirmed"), &json!("outside"), &json!(9)));
    assert_eq!((made["renter"].as_str().unwrap(), made["held_until"].is_null()), ("Ada Moss 1", true));
    assert_eq!(h.holds().await, 9);
    let r = h.class_at(3, "17:30").await;
    assert_eq!(r.status, 409);
    assert!(said(&r).contains("is taken by rental 1,") && !said(&r).contains("Ada") && !said(&r).contains("training"), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_date_keeps_the_minutes_its_room_is_set_up_and_cleared_in(pool: PgPool) {
    let h = Hall::new(pool).await;
    h.t.sql(&format!("UPDATE bookings.space SET setup_minutes = 15, clearing_minutes = 30 WHERE id = '{}'", h.t.room)).await.unwrap();
    let date = |clock: &str| json!({ "space_id": h.t.room, "starts_local": at(3, clock), "minutes": 60 });
    let r = h.desk.send("POST", RENTALS, Some(h.ask(vec![date("17:00"), date("18:30")], json!({})))).await;
    assert_eq!(r.status, 409);
    assert!(said(&r).starts_with("1 of 2 dates is not available. Another date of this rental is in the way of Studio 1"), "{}", r.body);

    let made = h.made(vec![date("17:00"), date("19:00")], json!({})).await;
    let around = "SELECT count(*) FROM bookings.space_hold WHERE (setup_minutes, turnover_minutes) = (15, 30) AND removed_at IS NULL";
    assert_eq!(h.t.number(around).await, 2);
    assert_eq!(h.class_at(3, "20:15").await.status, 409, "it is still cleared then");
    // Moved into a room without any.
    let other = json!({ "space_id": h.t.second_room, "starts_local": at(3, "17:00"), "minutes": 60 });
    let moved = h.does(&made, &format!("dates/{}/move", id(&made["dates"][0])), Some(other)).await;
    assert_eq!(moved.status, 200, "{}", moved.body);
    assert_eq!(h.t.number(around).await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn dates_are_looked_at_together_and_one_by_one(pool: PgPool) {
    let h = Hall::new(pool).await;
    let twice = vec![
        json!({ "space_id": h.t.room, "starts_local": at(3, "17:00"), "minutes": 60 }),
        json!({ "space_id": h.t.room, "starts_local": at(3, "17:30"), "minutes": 60 }),
    ];
    let r = h.desk.send("POST", RENTALS, Some(h.ask(twice, json!({})))).await;
    assert_eq!(r.status, 409);
    assert!(said(&r).contains("has the same space twice"), "{}", r.body);
    for (dates, why) in [
        (vec![], "Add at least one date."),
        (vec![json!({ "space_id": Uuid::now_v7(), "starts_local": at(3, "17:00"), "minutes": 60 })], "There is no such space."),
        (vec![h.weeks(1)[0].clone(); 201], "Add 200 dates at most. Make a second rental for the others."),
    ] {
        let r = h.desk.send("POST", RENTALS, Some(h.ask(dates, json!({})))).await;
        assert_eq!((r.status.as_u16(), said(&r)), (422, why));
    }
    let past = vec![json!({ "space_id": h.t.room, "starts_local": at(-1, "17:00"), "minutes": 60 })];
    let r = h.desk.send("POST", RENTALS, Some(h.ask(past, json!({})))).await;
    assert_eq!((r.status.as_u16(), said(&r)), (409, "This time has passed."));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_who_want_the_same_evening_do_not_both_get_it(pool: PgPool) {
    let h = Hall::new(pool).await;
    let (a, b) = tokio::join!(
        h.desk.send("POST", RENTALS, Some(h.ask(h.weeks(3), json!({ "title": "One" })))),
        h.desk.send("POST", RENTALS, Some(h.ask(h.weeks(3), json!({ "title": "Two" })))),
    );
    let mut answers = [a.status.as_u16(), b.status.as_u16()];
    answers.sort_unstable();
    assert_eq!((answers, h.holds().await), ([201, 409], 3));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_hold_ends_by_itself_and_its_spaces_are_free(pool: PgPool) {
    let h = Hall::new(pool).await;
    let held = h.made(h.weeks(2), json!({ "held_until": soon() })).await;
    assert_eq!((&held["state"], held["held_until_local"].as_str().unwrap()), (&json!("held"), format!("{}T00:00", today() + Duration::days(3)).as_str()));
    let app = common::program(&h.t.app).await;
    app.run(Job::Follow, None).await.unwrap();
    assert_eq!(h.read(&held).await["state"], json!("held"));
    h.day_is_over(&held).await;
    app.run(Job::Follow, None).await.unwrap();
    let ended = h.read(&held).await;
    assert_eq!((&ended["state"], &ended["left"], &ended["dates"][0]["state"]), (&json!("ended"), &json!(0), &json!("cancelled")));
    assert_eq!(h.holds().await, 0);
    app.run(Job::Follow, None).await.unwrap();
    let told: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'rental.hold_ended'").fetch_one(&h.t.app.pool).await.unwrap();
    assert_eq!(told, 1);
    let r = h.does(&ended, "confirm", None).await;
    assert_eq!((r.status.as_u16(), said(&r)), (409, "The hold for this rental has ended, and its spaces are free again. Make a new one."));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_needs_the_space_ends_a_hold_that_is_over(pool: PgPool) {
    let h = Hall::new(pool).await;
    let held = h.made(h.weeks(2), json!({ "held_until": soon() })).await;
    assert_eq!(h.class_at(3, "17:00").await.status, 409);
    h.day_is_over(&held).await;
    assert_eq!(h.class_at(3, "17:00").await.status, 201);
    assert_eq!(h.read(&held).await["state"], json!("ended"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_late_yes_counts_while_nobody_took_the_space(pool: PgPool) {
    let h = Hall::new(pool).await;
    let held = h.made(h.weeks(2), json!({ "held_until": soon() })).await;
    h.day_is_over(&held).await;
    let r = h.does(&held, "confirm", None).await;
    assert_eq!((r.status.as_u16(), &r.body["state"], &r.body["version"]), (200, &json!("confirmed"), &json!(2)));
    assert_eq!(h.holds().await, 2);
    let again = h.does(&r.body, "confirm", None).await;
    assert_eq!((again.status.as_u16(), said(&again)), (409, "This rental is already confirmed."));
    assert_eq!(h.does(&held, "cancel", Some(json!({ "reason": "x" }))).await.status, 412);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_hold_is_never_longer_than_until_the_first_date(pool: PgPool) {
    let h = Hall::new(pool).await;
    let far = (today() + Duration::days(30)).to_string();
    let held = h.made(h.weeks(2), json!({ "held_until": far })).await;
    assert_eq!(held["held_until_local"], json!(at(3, "17:00")));
    let r = h.does(&held, "hold", Some(json!({ "held_until": soon() }))).await;
    assert_eq!((r.status.as_u16(), &r.body["held_until_local"]), (200, &json!(at(3, "00:00"))));
    let r = h.does(&r.body, "hold", Some(json!({ "held_until": (today() - Duration::days(1)).to_string() }))).await;
    assert_eq!((r.status.as_u16(), said(&r)), (422, "This day has passed. Choose a later one."));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_date_moves_and_one_is_cancelled_and_the_others_stay(pool: PgPool) {
    let h = Hall::new(pool).await;
    let made = h.made(h.weeks(3), json!({})).await;
    let date = |n: usize| made["dates"][n]["id"].as_str().unwrap().to_string();
    assert_eq!(h.class_at(10, "19:00").await.status, 201);
    let to = |clock: &str| json!({ "space_id": h.t.room, "starts_local": at(10, clock), "minutes": 60 });
    let r = h.does(&made, &format!("dates/{}/move", date(1)), Some(to("18:30"))).await;
    assert_eq!(r.status, 409, "{}", r.body);
    // Half an hour later is over its own time, which is not in the way.
    let r = h.does(&made, &format!("dates/{}/move", date(1)), Some(to("17:30"))).await;
    assert_eq!((r.status.as_u16(), &r.body["dates"][1]["starts_local"], &r.body["dates"][1]["by_hand"]), (200, &json!(at(10, "17:30")), &json!(true)));
    let r = h.does(&r.body, &format!("dates/{}/cancel", date(0)), Some(json!({ "reason": "Holiday" }))).await;
    assert_eq!(
        (r.status.as_u16(), &r.body["dates"][0]["state"], &r.body["left"], &r.body["state"]),
        (200, &json!("cancelled"), &json!(2), &json!("confirmed"))
    );
    assert_eq!(h.class_at(3, "17:00").await.status, 201);
    let again = h.does(&r.body, &format!("dates/{}/cancel", date(0)), Some(json!({ "reason": "x" }))).await;
    assert_eq!((again.status.as_u16(), said(&again)), (409, "This date was already cancelled."));
    let r = h.does(&r.body, "cancel", Some(json!({ "reason": "The roof leaks", "by_club": true }))).await;
    assert_eq!(
        (r.status.as_u16(), &r.body["state"], &r.body["dates"][2]["state"], &r.body["reason"]),
        (200, &json!("cancelled"), &json!("called_off"), &json!("The roof leaks"))
    );
    assert_eq!((r.body["dates"][0]["reason"].clone(), h.holds().await), (json!("Holiday"), 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_date_ends_the_rental_and_a_date_that_began_stays(pool: PgPool) {
    let h = Hall::new(pool).await;
    let made = h.made(h.weeks(2), json!({})).await;
    let mut tx = h.t.app.pool.begin().await.unwrap();
    for table in ["rentals.date", "bookings.space_hold"] {
        let sql = format!(
            "UPDATE {table} SET starts_at = now() - interval '10 minutes', ends_at = now() + interval '50 minutes' WHERE starts_at < now() + interval '5 days'"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    let date = |n: usize| made["dates"][n]["id"].as_str().unwrap().to_string();
    let why = Some(json!({ "reason": "x" }));
    let r = h.does(&made, &format!("dates/{}/cancel", date(0)), why.clone()).await;
    assert_eq!((r.status.as_u16(), said(&r)), (409, "This date has begun, so it can no longer be changed."));
    let r = h.does(&made, "cancel", why.clone()).await;
    assert_eq!((r.status.as_u16(), &r.body["dates"][0]["state"], &r.body["dates"][1]["state"]), (200, &json!("kept"), &json!("cancelled")));

    let one = h.made(vec![json!({ "space_id": h.t.second_room, "starts_local": at(4, "09:00"), "minutes": 60 })], json!({})).await;
    let r = h.does(&one, &format!("dates/{}/cancel", one["dates"][0]["id"].as_str().unwrap()), why).await;
    assert_eq!((r.status.as_u16(), &r.body["state"]), (200, &json!("cancelled")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_child_never_rents_and_an_unknown_age_is_asked(pool: PgPool) {
    let h = Hall::new(pool).await;
    let born = (today() - Duration::days(11 * 366)).to_string();
    let child = h.t.people(1, &born, false).await[0];
    let r = h.desk.send("POST", RENTALS, Some(h.ask(h.weeks(1), json!({ "person_id": child, "adult": true })))).await;
    assert_eq!((r.status.as_u16(), said(&r)), (422, "Ada Moss 1 is 11. Choose the parent who rents."));

    let unknown = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person (id, first_name, last_name) VALUES ($1, 'Noor', 'Haddad')").bind(unknown).execute(&h.t.app.pool).await.unwrap();
    let r = h.desk.send("POST", &format!("{RENTALS}/preview"), Some(json!({ "club_id": h.t.club, "person_id": unknown, "dates": h.weeks(1) }))).await;
    assert!(r.body["adult"].is_null() && r.status == 200, "{}", r.body);
    let r = h.desk.send("POST", RENTALS, Some(h.ask(h.weeks(1), json!({ "person_id": unknown })))).await;
    assert_eq!((r.status.as_u16(), said(&r)), (409, "Is Noor Haddad an adult? Only an adult can rent."));
    assert!(r.body["type"] == "adult_unknown", "{}", r.body);
    let held = h.made(h.weeks(1), json!({ "person_id": unknown, "adult": true, "held_until": soon() })).await;
    // A birth date that came in since says otherwise.
    sqlx::query("UPDATE people.person SET birth_date = $2::text::date WHERE id = $1").bind(unknown).bind(&born).execute(&h.t.app.pool).await.unwrap();
    assert_eq!(h.does(&held, "confirm", None).await.status, 422);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_company_rents_and_only_for_whoever_may_find_companies(pool: PgPool) {
    let h = Hall::new(pool).await;
    let school: Uuid = sqlx::query_scalar("INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), 'Saltmarsh School') RETURNING id")
        .fetch_one(&h.t.app.pool)
        .await
        .unwrap();
    let ask = h.ask(h.weeks(2), json!({ "person_id": null, "company_id": school }));
    let coach = with_person(&h.t.app, &["schedule.read", "bookings.write", "people.read"]).await;
    assert_eq!(coach.send("POST", RENTALS, Some(ask.clone())).await.status, 403);
    let r = h.desk.send("POST", RENTALS, Some(ask)).await;
    assert_eq!((r.status.as_u16(), &r.body["renter"]), (201, &json!("Saltmarsh School")));
    for body in [json!({ "company_id": school }), json!({ "person_id": null })] {
        let r = h.desk.send("POST", RENTALS, Some(h.ask(h.weeks(1), body))).await;
        assert_eq!((r.status.as_u16(), said(&r)), (422, "Choose who rents: one person or one company."));
    }
    let r = h.desk.get(&format!("{RENTALS}/page?search=saltmarsh")).await;
    assert_eq!((r.status.as_u16(), r.body["rows"].as_array().unwrap().len(), &r.body["rows"][0]["renter"]), (200, 1, &json!("Saltmarsh School")), "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_rents_is_read_only_by_a_person_on_the_staff(pool: PgPool) {
    let h = Hall::new(pool).await;
    let made = h.made(h.weeks(1), json!({ "held_until": soon() })).await;
    h.t.made(
        "/v1/schedule/holds",
        json!({ "space_id": h.t.second_room, "kind": "rental", "title": "Party of Ada Moss", "starts_local": at(3, "09:00"), "minutes": 60 }),
    )
    .await;
    let path = format!("/v1/schedule?club_id={}&from={}&to={}", h.t.club, today(), today() + Duration::days(9));
    let key = with_key(&h.t.app, &["schedule.read"]).await;
    let seen = key.get(&path).await.body;
    let holds = seen["holds"].as_array().unwrap();
    assert_eq!(holds.len(), 2);
    for one in holds {
        assert_eq!((&one["title"], one["renter"].is_null(), one["rental_id"].is_null()), (&json!("Reserved"), true, true));
    }
    assert!(!seen.to_string().contains("Moss") && !seen.to_string().contains("training"), "{seen}");
    let seen = h.desk.get(&path).await.body;
    let hall = seen["holds"].as_array().unwrap().iter().find(|x| x["rental_id"] == made["id"]).unwrap().clone();
    assert_eq!((&hall["title"], &hall["renter"], hall["held_until_local"].is_null()), (&json!("Winter training"), &json!("Ada Moss 1"), false));
    // Nothing that is sent on to other programs says it either.
    let sent: Vec<String> =
        sqlx::query_scalar("SELECT data::text FROM platform.outbox_event WHERE type LIKE 'rental.%'").fetch_all(&h.t.app.pool).await.unwrap();
    assert!(!sent.is_empty() && sent.iter().all(|e| !e.contains("Moss") && !e.contains("training")), "{sent:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_of_rentals_takes_the_right_to_export_and_to_see_people(pool: PgPool) {
    let h = Hall::new(pool).await;
    h.made(h.weeks(2), json!({ "held_until": soon() })).await;
    let app = &h.t.app;
    h.t.sql(
        "INSERT INTO platform.role (name, permissions) VALUES ('Exports', '{export.read,schedule.read,people.read}'), ('Looks', '{schedule.read,people.read}'), ('Timetable', '{export.read,schedule.read}')",
    )
    .await
    .unwrap();
    let ask = json!({ "list": "rental-agreements" });
    for (role, views) in [("Looks", 200), ("Timetable", 403)] {
        let who = Browser::staff(app, &format!("{}@example.com", role.to_lowercase()), &[(role, None)]).await;
        assert_eq!(who.get("/v1/views?list=rental-agreements").await.status, views, "{role}");
        assert_eq!(who.post("/v1/list-exports", ask.clone()).await.status, 403, "{role}");
    }
    let elsewhere = Browser::staff(app, "elsewhere@example.com", &[("Exports", Some(vec![h.t.other]))]).await;
    let look = json!({ "list": "rental-agreements", "dry_run": true });
    assert_eq!(elsewhere.post("/v1/list-exports", look).await.body["rows"]["count"], 0, "another club");

    let who = Browser::staff(app, "exports@example.com", &[("Exports", Some(vec![h.t.club]))]).await;
    let r = who.post("/v1/list-exports", ask).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let job: Uuid = r.body["job_id"].as_str().unwrap().parse().unwrap();
    program(app).await.run(Job::Long(job), None).await.unwrap();
    let r = who.get(&format!("/v1/jobs/{job}/file")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let text = String::from_utf8(r.bytes.to_vec()).unwrap();
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(lines[0], "Purpose,Rented by,Status,Held until,Next date,Room,Dates left,Payment,Club,Rental number");
    assert_eq!(lines.len(), 2, "{text}");
    for part in ["Winter training,Ada Moss 1,Held,", &at(3, "17:00").replace('T', " "), ",2,Paid outside Harbor,"] {
        assert!(lines[1].contains(part), "{part}: {text}");
    }
    // The file is gone for whoever may no longer see people.
    h.t.sql("UPDATE platform.role SET permissions = '{export.read,schedule.read}' WHERE name = 'Exports'").await.unwrap();
    assert_eq!(who.get(&format!("/v1/jobs/{job}/file")).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_club_has_its_own_rentals(pool: PgPool) {
    let h = Hall::new(pool).await;
    let made = h.made(h.weeks(1), json!({})).await;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Rentals there', $1)").bind(DESK).execute(&h.t.app.pool).await.unwrap();
    let there = Browser::staff(&h.t.app, "omar@example.com", &[("Rentals there", Some(vec![h.t.other]))]).await;
    let path = format!("{RENTALS}/{}", id(&made));
    let nobody = format!("{RENTALS}/{}", Uuid::now_v7());
    let (one, none) = (there.get(&path).await, there.get(&nobody).await);
    assert_eq!((one.status.as_u16(), &one.body), (404, &none.body));
    let page = there.get(&format!("{RENTALS}/page")).await.body;
    assert_eq!(page["rows"], json!([]), "{page}");
    let r = there.post(RENTALS, h.ask(h.weeks(1), json!({}))).await;
    assert_eq!(r.status, 403, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_request_becomes_a_rental_once(pool: PgPool) {
    let h = Hall::new(pool).await;
    let ask = json!({ "space_id": h.t.room, "person_id": h.renter, "purpose": "Birthday", "people": 20, "starts_local": at(3, "17:00"), "minutes": 60 });
    let request = id(&h.t.made("/v1/rentals", ask).await);
    h.made(h.weeks(2), json!({ "request_id": request })).await;
    let listed = h.desk.get("/v1/rentals").await.body;
    assert_eq!(listed[0]["state"], json!("approved"), "{listed}");
    let later = vec![json!({ "space_id": h.t.room, "starts_local": at(5, "17:00"), "minutes": 60 })];
    let r = h.desk.send("POST", RENTALS, Some(h.ask(later, json!({ "request_id": request })))).await;
    assert_eq!((r.status.as_u16(), said(&r)), (409, "This request was already approved."));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_space_of_a_rental_is_changed_only_in_the_rental(pool: PgPool) {
    let h = Hall::new(pool).await;
    h.made(h.weeks(1), json!({})).await;
    let hold: Uuid = sqlx::query_scalar("SELECT hold_id FROM rentals.date").fetch_one(&h.t.app.pool).await.unwrap();
    let r = h.t.post(&format!("/v1/schedule/holds/{hold}/remove"), json!({})).await;
    assert_eq!((r.status.as_u16(), said(&r)), (409, "This time is kept for rental 1. Cancel or move the date there."));
    // A program from before rentals does not know that, and the database refuses it.
    let freed = sqlx::query("UPDATE bookings.space_hold SET removed_at = now() WHERE id = $1").bind(hold).execute(&h.t.app.pool).await;
    assert!(freed.unwrap_err().to_string().contains("kept for a rental"));
}
