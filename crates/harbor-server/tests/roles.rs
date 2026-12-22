#![allow(clippy::unwrap_used)]

mod common;
mod town;

use std::collections::{BTreeSet, HashMap};

use common::{Browser, Client, actor, app, folder};
use harbor::app::App;
use harbor::{auth, imports};
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id};
use uuid::Uuid;

const NOBODY: &str = "0190a000-0000-7000-8000-000000000000";

/// What a route asks of its caller.
#[derive(PartialEq)]
enum Asks {
    /// Works for anyone, signed in or not.
    Nothing,
    /// Anyone who is signed in, about themselves.
    SignedIn,
    /// Any role at all.
    AnyRole,
    /// This permission.
    May(&'static str),
    /// Each of these.
    Both(&'static str, &'static str),
    /// One of these is enough.
    Either(&'static str, &'static str),
}
use Asks::{AnyRole, Both, Either, May, Nothing, SignedIn};

/// Every route, what it asks for, and a body it can read or the query of a GET. A new route has to be added here.
fn routes() -> Vec<(&'static str, Asks, Value)> {
    let none = || json!({});
    let role = || json!({ "name": "X", "permissions": ["people.read"] });
    let query = |q: &str| Value::from(q);
    vec![
        ("health", Nothing, none()),
        ("signInOptions", Nothing, none()),
        ("signInWithLink", Nothing, json!({ "token": "x" })),
        ("beginSignIn", Nothing, json!({ "purpose": "sign_in", "address": "https://harbor.example.com" })),
        ("finishSignIn", Nothing, json!({ "state": "x" })),
        ("signOut", Nothing, none()),
        ("readSession", SignedIn, none()),
        ("readProfile", SignedIn, none()),
        ("lockSession", SignedIn, none()),
        ("endSession", SignedIn, none()),
        ("listClubs", AnyRole, none()),
        ("readOverview", May("people.read"), none()),
        ("listPlans", May("people.read"), none()),
        ("findPeople", May("people.read"), none()),
        ("readPerson", May("people.read"), none()),
        ("addPerson", May("people.write"), json!({ "first_name": "A", "last_name": "B" })),
        ("changePerson", May("people.write"), none()),
        ("addNote", May("people.write"), json!({ "body": "Hello" })),
        ("listImports", May("imports.run"), none()),
        ("newImport", May("imports.run"), json!({ "files": [] })),
        ("importTemplate", May("imports.run"), none()),
        ("readImport", May("imports.run"), none()),
        ("checkImport", May("imports.run"), none()),
        ("loadImport", May("imports.run"), none()),
        ("readMapping", May("imports.run"), none()),
        ("saveMapping", May("imports.run"), json!({ "source": "x", "tables": [] })),
        ("tryMapping", May("imports.run"), json!({ "source": "x", "tables": [] })),
        ("mappingFile", May("imports.run"), none()),
        ("importProblems", May("imports.run"), none()),
        ("importProblemsFile", May("imports.run"), none()),
        ("startExport", May("export.read"), none()),
        ("readExport", May("export.read"), none()),
        ("downloadExport", May("export.read"), none()),
        ("readAuditLog", May("audit.read"), none()),
        ("readUpdates", May("settings.manage"), none()),
        ("startUpdate", May("settings.manage"), json!({ "version": "x" })),
        ("readSignInSettings", May("settings.manage"), none()),
        ("saveSignInSettings", May("settings.manage"), json!({ "idle_minutes": 30, "session_hours": 12 })),
        ("listProviders", May("settings.manage"), none()),
        (
            "addProvider",
            May("settings.manage"),
            json!({ "kind": "x", "name": "x", "issuer": "x", "client_id": "x", "client_secret": "x", "address": "x", "domains": [] }),
        ),
        ("changeProvider", May("settings.manage"), none()),
        ("removeProvider", May("settings.manage"), none()),
        ("switchProviderOn", May("settings.manage"), none()),
        ("switchProviderOff", May("settings.manage"), none()),
        ("addGroupRule", Both("settings.manage", "staff.manage"), json!({ "group_value": "x", "role_id": NOBODY })),
        ("removeGroupRule", Both("settings.manage", "staff.manage"), none()),
        ("listStaff", May("staff.manage"), none()),
        ("inviteStaff", May("staff.manage"), json!({ "name": "X", "email": "x@example.com", "way": "nowhere" })),
        ("changeStaff", May("staff.manage"), none()),
        ("endStaffSessions", May("staff.manage"), none()),
        ("resetSecondStep", May("staff.manage"), none()),
        ("listRoles", May("staff.manage"), none()),
        ("addRole", May("staff.manage"), role()),
        ("changeRole", May("staff.manage"), role()),
        ("removeRole", May("staff.manage"), none()),
        ("listKeys", May("settings.manage"), none()),
        ("makeKey", May("settings.manage"), role()),
        ("revokeKey", May("settings.manage"), none()),
        ("addActivity", May("schedule.write"), json!({ "group_id": NOBODY, "kind": "x", "name": "x", "minutes": 30, "capacity": 30 })),
        ("changeActivity", May("schedule.write"), json!({ "group_id": NOBODY, "kind": "x", "name": "x", "minutes": 30, "capacity": 30 })),
        ("setActivityClub", May("schedule.write"), json!({ "club_id": NOBODY, "offered": true })),
        ("addActivityGroup", May("schedule.write"), json!({ "name": "x" })),
        ("changeActivityGroup", May("schedule.write"), json!({ "name": "x" })),
        (
            "bookAppointment",
            May("bookings.write"),
            json!({ "activity_id": NOBODY, "club_id": NOBODY, "instructor_id": NOBODY, "person_id": NOBODY, "starts_local": "x" }),
        ),
        ("listOpenings", May("schedule.read"), query(&format!("activity_id={NOBODY}&club_id={NOBODY}&from=2030-01-07&to=2030-01-07"))),
        (
            "addBookingRule",
            May("schedule.write"),
            json!({ "name": "x", "who": "x", "opens_days": 30, "closes_minutes": 30, "cancel_minutes": 30, "waitlist_cutoff_minutes": 30, "late_cancel": "x", "no_show": "x" }),
        ),
        (
            "changeBookingRule",
            May("schedule.write"),
            json!({ "name": "x", "who": "x", "opens_days": 30, "closes_minutes": 30, "cancel_minutes": 30, "waitlist_cutoff_minutes": 30, "late_cancel": "x", "no_show": "x" }),
        ),
        ("addBooking", May("bookings.write"), json!({ "session_id": NOBODY, "person_id": NOBODY })),
        ("checkBooking", May("schedule.read"), query(&format!("session_id={NOBODY}&person_id={NOBODY}"))),
        ("cancelBooking", May("bookings.write"), none()),
        ("promoteBooking", May("bookings.write"), none()),
        ("chooseSpot", May("bookings.write"), json!({ "spot_id": NOBODY })),
        ("listCover", May("schedule.read"), none()),
        ("takeCover", Either("schedule.own", "schedule.read"), json!({ "instructor_id": NOBODY })),
        ("withdrawCover", May("schedule.write"), none()),
        ("cancelEnrollment", May("bookings.write"), none()),
        ("setScore", May("bookings.write"), json!({ "home": 30, "away": 30 })),
        ("endInstructorAway", May("schedule.write"), none()),
        ("endInstructorQualification", May("schedule.write"), none()),
        ("listInstructors", May("schedule.read"), none()),
        ("addInstructor", May("schedule.write"), json!({ "name": "x", "club_ids": [] })),
        ("listInstructorExceptions", May("schedule.read"), none()),
        ("readInstructor", May("schedule.read"), none()),
        ("changeInstructor", May("schedule.write"), json!({ "name": "x", "club_ids": [] })),
        ("addInstructorAway", May("schedule.write"), json!({ "first_day": "2030-01-07", "last_day": "2030-01-07" })),
        ("setInstructorHours", May("schedule.write"), json!({ "hours": [] })),
        ("readInstructorPhoto", May("schedule.read"), none()),
        ("setInstructorPhoto", May("schedule.write"), none()),
        ("addInstructorQualification", May("schedule.write"), json!({ "qualification_id": NOBODY })),
        ("addPayRate", May("schedule.write"), json!({ "basis": "x", "amount_minor": 30, "currency": "x", "starts_on": "2030-01-07" })),
        ("addLevel", May("schedule.write"), json!({ "group_id": NOBODY, "name": "x" })),
        ("readMyDay", Either("schedule.own", "schedule.read"), none()),
        ("readPayroll", May("schedule.write"), query(&format!("club_id={NOBODY}&from=2030-01-07&to=2030-01-07"))),
        ("readPayrollFile", May("schedule.write"), query(&format!("club_id={NOBODY}&from=2030-01-07&to=2030-01-07"))),
        ("listPersonBookings", May("schedule.read"), none()),
        ("addProgram", May("schedule.write"), json!({ "season_id": NOBODY, "activity_id": NOBODY, "name": "x", "capacity": 30 })),
        ("readProgram", May("schedule.read"), none()),
        ("changeProgram", May("schedule.write"), json!({ "season_id": NOBODY, "activity_id": NOBODY, "name": "x", "capacity": 30 })),
        ("enroll", May("bookings.write"), json!({ "person_id": NOBODY })),
        ("addGame", May("schedule.write"), json!({ "home_team_id": NOBODY, "away_team_id": NOBODY, "starts_local": "x" })),
        ("passLevel", May("bookings.write"), json!({ "person_id": NOBODY, "level_id": NOBODY })),
        ("addProgramPart", May("schedule.write"), json!({ "name": "x" })),
        ("addTeam", May("bookings.write"), json!({ "name": "x" })),
        ("addQualificationKind", May("schedule.write"), json!({ "name": "x" })),
        ("listRentals", May("schedule.read"), none()),
        ("askRental", May("bookings.write"), json!({ "space_id": NOBODY, "person_id": NOBODY, "purpose": "x", "starts_local": "x", "minutes": 30 })),
        ("answerRental", May("schedule.write"), json!({ "state": "x" })),
        ("readSchedule", May("schedule.read"), query(&format!("club_id={NOBODY}&from=2030-01-07&to=2030-01-07"))),
        ("addHold", May("schedule.write"), json!({ "space_id": NOBODY, "kind": "x", "title": "x", "starts_local": "x", "minutes": 30 })),
        ("removeHold", May("schedule.write"), none()),
        ("listPatterns", May("schedule.read"), query(&format!("club_id={NOBODY}"))),
        ("addPattern", May("schedule.write"), json!({ "activity_id": NOBODY, "club_id": NOBODY, "weekdays": [], "at_time": "x", "starts_on": "2030-01-07" })),
        ("changePattern", May("schedule.write"), json!({ "from": "2030-01-07" })),
        ("endPattern", May("schedule.write"), json!({ "last_day": "2030-01-07", "reason": "x" })),
        ("publishSchedule", May("schedule.write"), json!({ "club_id": NOBODY, "from": "2030-01-07", "to": "2030-01-07" })),
        ("addSession", May("schedule.write"), json!({ "activity_id": NOBODY, "club_id": NOBODY, "starts_local": "x" })),
        ("readScheduledSession", Either("schedule.own", "schedule.read"), none()),
        ("changeSession", May("schedule.write"), none()),
        ("markAttendance", Either("schedule.own", "bookings.write"), json!({ "marks": [] })),
        ("cancelSession", May("schedule.write"), json!({ "reason": "x" })),
        ("askCover", May("schedule.write"), json!({ "instructor_id": NOBODY })),
        ("readScheduleSetup", May("schedule.read"), none()),
        ("listSeasons", May("schedule.read"), query(&format!("club_id={NOBODY}"))),
        ("addSeason", May("schedule.write"), json!({ "club_id": NOBODY, "kind": "x", "name": "x", "starts_on": "2030-01-07", "ends_on": "2030-01-07" })),
        ("changeSeason", May("schedule.write"), json!({ "club_id": NOBODY, "kind": "x", "name": "x", "starts_on": "2030-01-07", "ends_on": "2030-01-07" })),
        ("rollSeason", May("schedule.write"), json!({ "name": "x", "starts_on": "2030-01-07" })),
        ("addSpace", May("schedule.write"), json!({ "club_id": NOBODY, "kind": "x", "name": "x" })),
        ("changeSpace", May("schedule.write"), json!({ "club_id": NOBODY, "kind": "x", "name": "x" })),
        ("answerTeamInvite", May("bookings.write"), json!({ "state": "x" })),
        ("inviteToTeam", May("bookings.write"), json!({ "person_id": NOBODY })),
    ]
}

/// Every route there is: its method, path and name.
fn spec() -> Vec<(String, String, String)> {
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut all = Vec::new();
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for (method, about) in methods.as_object().unwrap() {
            let path = path.replace("{id}", NOBODY).replace("{rule}", NOBODY);
            all.push((method.to_uppercase(), path, about["operationId"].as_str().unwrap().to_string()));
        }
    }
    all
}

/// Someone who can do exactly these things, at every club.
async fn someone(app: &App, name: &str, permissions: &[&str]) -> Browser {
    let list: Vec<String> = permissions.iter().map(|p| p.to_string()).collect();
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ($1, $2)").bind(name).bind(list).execute(&app.pool).await.unwrap();
    Browser::staff(app, &format!("{}@example.com", name.replace(' ', "-")), &[(name, None)]).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_route_checks_what_its_caller_may_do(pool: PgPool) {
    let app = app(pool);
    Browser::staff(&app, "ada@example.com", &[]).await;
    let (table, spec) = (routes(), spec());
    let known: BTreeSet<&str> = table.iter().map(|r| r.0).collect();
    let there: BTreeSet<&str> = spec.iter().map(|r| r.2.as_str()).collect();
    assert_eq!(there, known, "a route is missing from the table in this test, or gone");

    // Two people for each permission: one with everything but it, one with it and little else.
    let needs = |a: &Asks| match a {
        May(p) => vec![*p],
        Both(p, q) | Either(p, q) => vec![*p, *q],
        _ => vec![],
    };
    let needed: BTreeSet<&str> = table.iter().flat_map(|r| needs(&r.1)).collect();
    let (mut people, mut neither) = (HashMap::new(), HashMap::new());
    for p in needed {
        let without: Vec<&str> = auth::PERMISSIONS.iter().copied().filter(|x| *x != p).collect();
        let with: BTreeSet<&str> = [p, "staff.manage", "people.read"].into();
        let with: Vec<&str> = with.into_iter().collect();
        people.insert(p, (someone(&app, &format!("no {p}"), &without).await, someone(&app, &format!("with {p}"), &with).await));
    }
    for (_, asks, _) in &table {
        if let Either(p, q) = asks
            && !neither.contains_key(&(*p, *q))
        {
            let without: Vec<&str> = auth::PERMISSIONS.iter().copied().filter(|x| x != p && x != q).collect();
            let name = format!("neither {p} nor {q}");
            neither.insert((*p, *q), someone(&app, &name, &without).await);
        }
    }
    let guest = Browser::new(&app);
    for (name, asks, body) in &table {
        let (method, path, _) = spec.iter().find(|r| r.2 == *name).unwrap();
        let path = &body.as_str().map_or(path.clone(), |q| format!("{path}?{q}"));
        let ask = async |b: &Browser| b.send(method, path, Some(1), (method != "GET").then(|| body.clone())).await;
        let r = ask(&guest).await;
        if *asks == Nothing {
            assert_ne!(r.body["type"], "signed_out", "{name}");
            continue;
        }
        assert_eq!((r.status.as_u16(), &r.body["type"]), (401, &json!("signed_out")), "{name} without signing in");
        let nobody = Browser::new(&app);
        nobody.link("nobody@example.com").await;
        let r = ask(&nobody).await;
        if *asks == SignedIn {
            assert!(![401, 403].contains(&r.status.as_u16()), "{name} for oneself");
            continue;
        }
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("no_role")), "{name} without a role");
        let without: Vec<&Browser> = match asks {
            Either(p, q) => vec![&neither[&(*p, *q)]],
            _ => needs(asks).into_iter().map(|p| &people[p].0).collect(),
        };
        for b in without {
            let r = ask(b).await;
            assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("forbidden")), "{name} without what it needs: {}", r.body);
        }
        let with = needs(asks);
        for p in if matches!(asks, Either(..)) { &with[..] } else { &with[..with.len().min(1)] } {
            let r = ask(&people[p].1).await;
            assert!(![401, 403].contains(&r.status.as_u16()), "{name} with {p}: {} {}", r.status, r.body);
        }
    }
    // The one route that is not in the description: a file sent straight to a local server.
    let upload = format!("/v1/imports/{NOBODY}/files/0");
    assert_eq!(guest.send("PUT", &upload, None, None).await.status, 401);
    assert_eq!(people["imports.run"].0.send("PUT", &upload, None, None).await.status, 403);
}

struct Clubs {
    app: App,
    north: Uuid,
    south: Uuid,
    ada: Uuid,
    ben: Uuid,
    cleo: Uuid,
}

/// Ada is at North, Ben at South, and Cleo is at South with a membership at each.
async fn clubs(pool: PgPool) -> Clubs {
    let app = app(pool);
    let files = folder(&[
        ("clubs", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\nC2,Tidewater South,America/New_York,USD,US\n"),
        ("people", "id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Reed,1981-05-06\nP3,Cleo,Hart,1990-05-06\n"),
    ]);
    let done = imports::run_folder(&app, &files, "x", false, &actor()).await.unwrap();
    assert!(done.failure.is_none(), "{:?}", done.failure);
    let id = async |sql: &'static str| sqlx::query_scalar::<_, Uuid>(sql).fetch_one(&app.pool).await.unwrap();
    let north = id("SELECT id FROM platform.club WHERE name = 'Tidewater North'").await;
    let south = id("SELECT id FROM platform.club WHERE name = 'Tidewater South'").await;
    let ada = id("SELECT id FROM people.person WHERE first_name = 'Ada'").await;
    let ben = id("SELECT id FROM people.person WHERE first_name = 'Ben'").await;
    let cleo = id("SELECT id FROM people.person WHERE first_name = 'Cleo'").await;
    for (person, club) in [(ada, north), (ben, south), (cleo, south)] {
        sqlx::query("UPDATE people.person SET home_club_id = $2 WHERE id = $1").bind(person).bind(club).execute(&app.pool).await.unwrap();
    }
    let plan = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Full', 'monthly')").bind(plan).execute(&app.pool).await.unwrap();
    for (person, club) in [(cleo, north), (cleo, south), (ben, south)] {
        let account = Uuid::now_v7();
        sqlx::query("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, 'USD')")
            .bind(account)
            .bind(person)
            .bind(club)
            .execute(&app.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) VALUES ($1, $2, $3, $4, 'active', '2024-01-01')")
            .bind(Uuid::now_v7())
            .bind(account)
            .bind(plan)
            .bind(club)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    Browser::staff(&app, "ada@example.com", &[]).await;
    Clubs { app, north, south, ada, ben, cleo }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn someone_at_one_club_sees_and_changes_that_club(pool: PgPool) {
    let c = clubs(pool).await;
    let desk = Browser::staff(&c.app, "grace@example.com", &[("Club manager", Some(vec![c.north]))]).await;
    let found = desk.get("/v1/people").await.body;
    let names: Vec<&str> = found["people"].as_array().unwrap().iter().map(|p| p["first_name"].as_str().unwrap()).collect();
    assert_eq!((names, &found["count"]), (vec!["Cleo", "Ada"], &json!(2)));
    assert_eq!(desk.get("/v1/clubs").await.body.as_array().unwrap().len(), 1);
    assert_eq!(desk.get(&format!("/v1/people/{}", c.ben)).await.status, 404);
    // Someone known at two clubs is seen without what they have at the other one.
    let cleo = desk.get(&format!("/v1/people/{}", c.cleo)).await.body;
    for list in ["memberships", "accounts"] {
        let at: Vec<&str> = cleo[list].as_array().unwrap().iter().map(|m| m["club"].as_str().unwrap()).collect();
        assert_eq!(at, ["Tidewater North"], "{list}");
    }
    let overview = desk.get("/v1/overview").await.body;
    assert_eq!((&overview["totals"]["people"], &overview["totals"]["active"]), (&json!(2), &json!(1)));
    assert_eq!(overview["clubs"].as_array().unwrap().len(), 1);
    assert_eq!(desk.get("/v1/plans").await.body[0]["live"], 1);

    let note = json!({ "body": "Called back." });
    assert_eq!(desk.post(&format!("/v1/people/{}/notes", c.ben), note.clone()).await.status, 404);
    assert_eq!(desk.post(&format!("/v1/people/{}/notes", c.ada), note).await.status, 201);
    let version: i32 = sqlx::query_scalar("SELECT version FROM people.person WHERE id = $1").bind(c.ada).fetch_one(&c.app.pool).await.unwrap();
    let move_to = async |p: Uuid, club: Uuid| {
        desk.send("PATCH", &format!("/v1/people/{p}"), Some(version.into()), Some(json!({ "home_club_id": club }))).await.status.as_u16()
    };
    assert_eq!(move_to(c.ben, c.north).await, 404);
    assert_eq!(move_to(c.ada, c.south).await, 403);
    assert_eq!(move_to(c.cleo, c.north).await, 403);
    let new = |club: Option<Uuid>| json!({ "first_name": "Dan", "last_name": "Vale", "home_club_id": club });
    assert_eq!(desk.post("/v1/people", new(None)).await.status, 422);
    assert_eq!(desk.post("/v1/people", new(Some(c.south))).await.status, 403);
    assert_eq!(desk.post("/v1/people", new(Some(c.north))).await.status, 201);

    // The log shows what was done to people there, and nothing about the rest.
    let log = desk.get("/v1/audit-log?limit=200").await.body;
    let entries = log["entries"].as_array().unwrap();
    assert!(!entries.is_empty() && entries.iter().all(|e| !e["person_id"].is_null() && e["person_id"] != json!(c.ben)));
    // What reaches every club is not for someone at one.
    for path in ["/v1/keys", "/v1/sign-in/providers", "/v1/imports"] {
        assert_eq!(desk.get(path).await.status, 403, "{path}");
    }
    assert_eq!(desk.post("/v1/exports", json!({})).await.status, 403);
    assert_eq!(desk.post("/v1/roles", json!({ "name": "Mine", "permissions": ["people.read"] })).await.status, 403);
}

async fn role(app: &App, name: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM platform.role WHERE name = $1").bind(name).fetch_one(&app.pool).await.unwrap()
}

async fn find(b: &Browser, email: &str) -> Value {
    let all = b.get("/v1/staff").await.body;
    all.as_array().unwrap().iter().find(|s| s["email"] == email).cloned().unwrap_or_default()
}

async fn set_roles(b: &Browser, who: &Value, roles: Value) -> common::Reply {
    b.send("PATCH", &format!("/v1/staff/{}", who["id"].as_str().unwrap()), who["version"].as_i64(), Some(json!({ "roles": roles }))).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_can_give_more_than_they_have(pool: PgPool) {
    let c = clubs(pool).await;
    let app = &c.app;
    let ada = Browser::new(app);
    ada.link("ada@example.com").await;
    let manager = Browser::staff(app, "grace@example.com", &[("Club manager", Some(vec![c.north]))]).await;
    Browser::staff(app, "ben@example.com", &[("Front desk", Some(vec![c.south]))]).await;
    Browser::new(app).link("new@example.com").await;
    let (admin, desk, club) = (role(app, "Administrator").await, role(app, "Front desk").await, role(app, "Club manager").await);
    let give = |r: Uuid, clubs: Value| json!([{ "role_id": r, "clubs": clubs }]);

    // Not to themselves.
    let me = find(&manager, "grace@example.com").await;
    for roles in [give(admin, Value::Null), give(admin, json!([c.north])), give(club, Value::Null), give(club, json!([c.north, c.south]))] {
        assert_eq!(set_roles(&manager, &me, roles).await.status, 403);
    }
    // Not to anyone else, by invitation either.
    let new = find(&manager, "new@example.com").await;
    assert_eq!(new["state"], "waiting");
    assert_eq!(set_roles(&manager, &new, give(desk, Value::Null)).await.status, 403);
    assert_eq!(set_roles(&manager, &new, give(desk, json!([c.south]))).await.status, 403);
    let invite = json!({ "name": "Eve", "email": "eve@example.com", "way": "link", "roles": give(admin, Value::Null) });
    assert_eq!(manager.post("/v1/staff", invite).await.status, 403);
    // What they do have, they can give.
    let done = set_roles(&manager, &new, give(desk, json!([c.north]))).await;
    assert_eq!((done.status.as_u16(), &done.body["state"]), (200, &json!("active")), "{}", done.body);
    // An old copy of the page changes nothing.
    assert_eq!(set_roles(&manager, &new, json!([])).await.status, 412);
    let now = find(&ada, "new@example.com").await;
    assert_eq!(set_roles(&ada, &now, give(desk, json!([]))).await.status, 422);

    // Staff elsewhere, and people with more rights, are out of reach.
    assert_eq!(find(&manager, "ben@example.com").await, Value::Null);
    assert_eq!(set_roles(&manager, &find(&ada, "ben@example.com").await, json!([])).await.status, 404);
    let boss = find(&ada, "ada@example.com").await;
    let boss = format!("/v1/staff/{}", boss["id"].as_str().unwrap());
    assert_eq!(manager.send("PATCH", &boss, Some(1), Some(json!({ "off": true }))).await.status, 404);
    assert_eq!(manager.send("DELETE", &format!("{boss}/sessions"), None, None).await.status, 404);

    // The same for roles: someone who looks after staff everywhere cannot write themselves a better one.
    let keeper = someone(app, "staff keeper", &["staff.manage", "people.read"]).await;
    let mine = role(app, "staff keeper").await;
    let better = json!({ "name": "staff keeper", "permissions": ["staff.manage", "people.read", "export.read"] });
    assert_eq!(keeper.send("PUT", &format!("/v1/roles/{mine}"), Some(1), Some(better)).await.status, 403);
    assert_eq!(keeper.post("/v1/roles", json!({ "name": "Y", "permissions": ["export.read"] })).await.status, 403);
    let less = json!({ "name": "Front desk", "permissions": ["people.read"] });
    assert_eq!(keeper.send("PUT", &format!("/v1/roles/{desk}"), Some(1), Some(less)).await.status, 403);
    assert_eq!(keeper.send("DELETE", &format!("{boss}/sessions"), None, None).await.status, 403);
    let settings = someone(app, "settings keeper", &["settings.manage", "people.read"]).await;
    assert_eq!(settings.post("/v1/keys", json!({ "name": "K", "permissions": ["people.read", "export.read"] })).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn there_is_always_an_administrator(pool: PgPool) {
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let ben = Browser::staff(&app, "ben@example.com", &[("Administrator", None)]).await;
    let (a, b) = (find(&ada, "ada@example.com").await, find(&ada, "ben@example.com").await);
    // Two administrators take the role from each other at the same moment. One of them stays.
    let (x, y) = tokio::join!(set_roles(&ada, &b, json!([])), set_roles(&ben, &a, json!([])));
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.administrator").fetch_one(&app.pool).await.unwrap();
    assert_eq!(left, 1, "{} {}", x.body, y.body);
    assert!(x.status == 200 || y.status == 200);

    let (last, email) = if x.status == 200 { (&ada, "ada@example.com") } else { (&ben, "ben@example.com") };
    let me = find(last, email).await;
    let r = set_roles(last, &me, json!([])).await;
    assert_eq!(r.status, 409, "{}", r.body);
    let path = format!("/v1/staff/{}", me["id"].as_str().unwrap());
    assert_eq!(last.send("PATCH", &path, me["version"].as_i64(), Some(json!({ "off": true }))).await.status, 409);
    let admin = role(&app, "Administrator").await;
    assert_eq!(last.send("DELETE", &format!("/v1/roles/{admin}"), None, None).await.status, 409);
    let weak = json!({ "name": "Weak", "permissions": ["people.read"] });
    assert_eq!(last.send("PUT", &format!("/v1/roles/{admin}"), Some(1), Some(weak)).await.status, 409);
    // The database says so by itself too.
    for sql in ["DELETE FROM platform.role_grant", "UPDATE platform.staff_user SET disabled_at = now()", "UPDATE platform.role SET everything = false"] {
        let e = sqlx::query(sql).execute(&app.pool).await.unwrap_err();
        assert_eq!(e.as_database_error().unwrap().code().unwrap(), "HB001", "{sql}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn access_that_is_taken_away_is_gone_at_once(pool: PgPool) {
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let ben = Browser::staff(&app, "ben@example.com", &[("Front desk", None)]).await;
    assert_eq!(ben.get("/v1/people").await.status, 200);
    let desk = format!("/v1/roles/{}", role(&app, "Front desk").await);
    let terms = |p: &str| Some(json!({ "name": "Front desk", "permissions": [p] }));
    assert_eq!(ada.send("PUT", &desk, Some(1), terms("desk.use")).await.status, 200);
    assert_eq!(ben.get("/v1/people").await.status, 403);
    assert_eq!(ada.send("PUT", &desk, Some(1), terms("people.read")).await.status, 412);
    assert_eq!(ada.send("DELETE", &desk, None, None).await.status, 409);

    let who = find(&ada, "ben@example.com").await;
    let path = format!("/v1/staff/{}", who["id"].as_str().unwrap());
    let off = ada.send("PATCH", &path, who["version"].as_i64(), Some(json!({ "off": true }))).await;
    assert_eq!((off.status.as_u16(), &off.body["state"], &off.body["open_sessions"]), (200, &json!("off"), &json!(0)));
    assert_eq!(ben.get("/v1/session").await.status, 401);
    // Not with a new link either, until they are let in again.
    let (token, _) = auth::sign_in_link(&app.pool, "ben@example.com", "Ben").await.unwrap();
    assert_eq!(ben.post("/v1/session", json!({ "token": token })).await.status, 403);
    let on = ada.send("PATCH", &path, off.body["version"].as_i64(), Some(json!({ "off": false }))).await;
    assert_eq!(on.body["state"], "active");
    ben.link("ben@example.com").await;
    assert_eq!(ada.send("DELETE", &format!("{path}/sessions"), None, None).await.status, 200);
    assert_eq!(ben.get("/v1/session").await.status, 401);
    let log = ada.get("/v1/audit-log?limit=200").await.body.to_string();
    for action in ["role.changed", "staff.off", "staff.on", "staff.signed_out", "session.started", "staff.first_administrator"] {
        assert!(log.contains(action), "{action}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_is_shown_once_and_keeps_to_its_clubs(pool: PgPool) {
    let c = clubs(pool).await;
    let ada = Browser::new(&c.app);
    ada.link("ada@example.com").await;
    let body = json!({ "name": "Website", "permissions": ["people.read"], "clubs": [c.north], "expires_at": "2999-01-01T00:00:00Z" });
    let cookie = format!("harbor={}", ada.token());
    let once = Client::new(&c.app).with("cookie", &cookie).with("x-harbor-request", "1").with("idempotency-key", "k1");
    let made = once.send("POST", "/v1/keys", Some(body.clone())).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let key = made.body["key"].as_str().unwrap().to_string();
    // A repeat finds the same key, and does not say it again.
    let again = once.send("POST", "/v1/keys", Some(body)).await;
    assert_eq!((again.status.as_u16(), &again.body["id"], &again.body["key"]), (201, &made.body["id"], &Value::Null));
    let kept: String = sqlx::query_scalar("SELECT string_agg(t::text, ' ') FROM platform.request_key t").fetch_one(&c.app.pool).await.unwrap();
    assert!(!kept.contains(&key));

    let program = Client::new(&c.app).with("x-api-key", &key);
    assert_eq!(program.get("/v1/people").await.body["count"], 2);
    assert_eq!(program.get(&format!("/v1/people/{}", c.ben)).await.status, 404);
    let listed = ada.get("/v1/keys").await;
    assert!(listed.body[0]["last_used_at"].is_string());
    assert!(!String::from_utf8(listed.bytes).unwrap().contains(&key));
    assert_eq!(ada.send("DELETE", &format!("/v1/keys/{}", made.body["id"].as_str().unwrap()), None, None).await.status, 200);
    assert_eq!(program.get("/v1/people").await.status, 401);

    // A key never decides who comes in, whatever it was given.
    let all = common::with_key(&c.app, auth::PERMISSIONS).await;
    let new = json!({ "name": "X", "permissions": ["people.read"] });
    for path in ["/v1/keys", "/v1/roles"] {
        assert_eq!(all.send("POST", path, Some(new.clone())).await.status, 403, "{path}");
    }
    assert_eq!(all.send("POST", "/v1/staff", Some(json!({ "name": "X", "email": "x@example.com", "way": "link" }))).await.status, 403);
    for (field, bad) in [
        ("expires_at", json!("2001-01-01T00:00:00Z")),
        ("permissions", json!([])),
        ("permissions", json!(["all"])),
        ("clubs", json!([])),
        ("clubs", json!([NOBODY])),
    ] {
        let mut body = new.clone();
        body[field] = bad;
        let r = ada.post("/v1/keys", body).await;
        assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!(field)));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_session_a_key_and_anything_else_never_pass_for_each_other(pool: PgPool) {
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let made = ada.post("/v1/keys", json!({ "name": "Website", "permissions": ["people.read"] })).await;
    let (key, session) = (made.body["key"].as_str().unwrap().to_string(), ada.token());
    for (header, value) in [
        ("x-api-key", session.clone()),
        ("cookie", format!("harbor={key}")),
        ("authorization", format!("Bearer {key}")),
        ("authorization", format!("Bearer {session}")),
        ("cookie", format!("harbor-door={session}")),
        ("cookie", format!("harbor-member={session}")),
    ] {
        assert_eq!(Client::new(&app).with(header, &value).get("/v1/people").await.status, 401, "{header}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_coach_sees_only_what_is_theirs(pool: PgPool) {
    let t = Town::new(pool).await;
    Browser::staff(&t.app, "ada@example.com", &[]).await;
    let maya = Browser::staff(&t.app, "maya@example.com", &[("Coach", None)]).await;
    let nobody = maya.get("/v1/my-day").await;
    assert_eq!((nobody.status.as_u16(), &nobody.body["instructor"]), (200, &Value::Null));
    sqlx::query("UPDATE bookings.instructor SET staff_user_id = (SELECT id FROM platform.staff_user WHERE email = 'maya@example.com') WHERE id = $1::uuid")
        .bind(&t.coaches[0])
        .execute(&t.app.pool)
        .await
        .unwrap();
    let mine = t.add(&at(1, "09:00"), json!({ "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    let theirs = t.add(&at(1, "09:00"), json!({ "staff": [{ "instructor_id": t.coaches[1] }] })).await;
    let person = t.members(1).await[0];
    let place = t.made("/v1/bookings", json!({ "session_id": id(&mine), "person_id": person })).await;

    let path = |s: &Value| format!("/v1/schedule/sessions/{}", id(s));
    let day = maya.get(&format!("/v1/my-day?date={}", &at(1, "")[..10])).await.body;
    assert_eq!((day["sessions"].as_array().unwrap().len(), &day["sessions"][0]["id"]), (1, &mine["id"]));
    assert_eq!(maya.get(&path(&mine)).await.body["roster"].as_array().unwrap().len(), 1);
    let marks = json!({ "marks": [{ "booking_id": place["id"], "state": "attended" }] });
    let here = maya.post(&format!("{}/attendance", path(&mine)), marks.clone()).await;
    assert_eq!(here.status, 200, "{}", here.body);

    // Nothing of anybody else, and nothing but looking and checking in.
    assert_eq!(maya.get(&path(&theirs)).await.status, 403);
    assert_eq!(maya.post(&format!("{}/attendance", path(&theirs)), marks).await.status, 403);
    for path in [
        format!("/v1/my-day?instructor_id={}", t.coaches[1]),
        format!("/v1/schedule?club_id={}&from={}&to={}", t.club, &at(0, "")[..10], &at(6, "")[..10]),
        "/v1/instructors".into(),
        format!("/v1/instructors/{}", t.coaches[0]),
        format!("/v1/payroll?club_id={}&from={}&to={}", t.club, &at(0, "")[..10], &at(6, "")[..10]),
        "/v1/people".into(),
        format!("/v1/people/{person}"),
        format!("/v1/people/{person}/bookings"),
    ] {
        assert_eq!(maya.get(&path).await.status, 403, "{path}");
    }
    assert_eq!(maya.post(&format!("{}/cancel", path(&mine)), json!({ "reason": "Ill" })).await.status, 403);
    assert_eq!(maya.post("/v1/bookings", json!({ "session_id": id(&mine), "person_id": person })).await.status, 403);

    // Cover is theirs to take, and not to give to somebody else.
    let free = t.add(&at(2, "09:00"), json!({ "staff": [{ "instructor_id": t.coaches[1] }] })).await;
    let cover = t.made(&format!("{}/cover", path(&free)), json!({ "instructor_id": t.coaches[1] })).await;
    let take = format!("/v1/cover/{}/take", id(&cover));
    assert_eq!(maya.post(&take, json!({ "instructor_id": t.coaches[2] })).await.status, 403);
    assert_eq!(maya.get(&path(&free)).await.status, 403);
    let taken = maya.post(&take, json!({ "instructor_id": t.coaches[0] })).await;
    assert_eq!(taken.status, 200, "{}", taken.body);
    assert_eq!(maya.get(&path(&free)).await.status, 200);

    // Someone who left teaches nothing.
    sqlx::query("UPDATE bookings.instructor SET state = 'left' WHERE id = $1::uuid").bind(&t.coaches[0]).execute(&t.app.pool).await.unwrap();
    assert_eq!(maya.get(&path(&mine)).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_manager_of_one_club_changes_the_schedule_there(pool: PgPool) {
    let t = Town::new(pool).await;
    Browser::staff(&t.app, "ada@example.com", &[]).await;
    let grace = Browser::staff(&t.app, "grace@example.com", &[("Schedule manager", Some(vec![t.club]))]).await;
    let ask = |club: Uuid| json!({ "activity_id": t.class, "club_id": club, "starts_local": at(3, "09:00"), "publish": true });
    let made = grace.post("/v1/schedule/sessions", ask(t.club)).await;
    assert_eq!(made.status, 201, "{}", made.body);
    assert_eq!(grace.post("/v1/schedule/sessions", ask(t.other)).await.status, 403);
    let away = t.made("/v1/schedule/sessions", ask(t.other)).await;
    let cancel = |s: &Value| format!("/v1/schedule/sessions/{}/cancel", id(s));
    assert_eq!(grace.post(&cancel(&away), json!({ "reason": "Ill" })).await.status, 403);
    assert_eq!(grace.post(&cancel(&made.body), json!({ "reason": "Ill" })).await.status, 200);

    // What other clubs share is not theirs to change: a coach who teaches at both, and what every club offers.
    let coach = t.get(&format!("/v1/instructors/{}", t.coaches[0])).await;
    let body = json!({ "name": "New name", "club_ids": [t.club] });
    assert_eq!(grace.send("PUT", &format!("/v1/instructors/{}", t.coaches[0]), coach["version"].as_i64(), Some(body)).await.status, 403);
    let class = json!({ "group_id": t.group, "kind": "class", "name": "Row", "minutes": 60, "capacity": 5, "club_id": t.club });
    assert_eq!(grace.send("PUT", &format!("/v1/activities/{}", t.class), Some(1), Some(class)).await.status, 403);
}
