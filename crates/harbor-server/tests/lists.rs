//! Long lists: filters, order, places and totals, and the pickers that go with them.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use std::collections::BTreeSet;

use chrono::Duration;
use common::{Browser, app};
use harbor::app::App;
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

/// Two clubs, and staff whose names repeat, so that only the id tells some of them apart.
async fn many(pool: PgPool, how_many: i32) -> (App, Browser, Uuid, Uuid) {
    let app = app(pool);
    let boss = Browser::staff(&app, "boss@example.com", &[]).await;
    let (north, south) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'America/New_York', 'USD', 'US'),
           ($2, 'Tidewater Foundry', 'America/New_York', 'USD', 'US')",
    )
    .bind(north)
    .bind(south)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO platform.staff_user (id, email, name, number, last_sign_in_at) SELECT gen_random_uuid(), 'coach' || n || '@example.com',
           (ARRAY['Ada', 'Ben', 'Ines', 'Maya', 'Omar'])[1 + n % 5] || ' ' || (ARRAY['Moss', 'Rowe', 'Vale'])[1 + n % 3], 'T' || n,
           CASE WHEN n % 4 > 0 THEN timestamptz '2026-01-01 12:00Z' + make_interval(hours => n) END FROM generate_series(1, $1) n",
    )
    .bind(how_many)
    .execute(&app.pool)
    .await
    .unwrap();
    // In turn everywhere, at one club, at the other, and with no role yet.
    sqlx::query(
        "INSERT INTO platform.role_grant (staff_user_id, role_id, clubs) SELECT u.id, r.id, CASE substr(u.number, 2)::int % 4 WHEN 1 THEN ARRAY[$1] WHEN 2 THEN ARRAY[$2] END
         FROM platform.staff_user u JOIN platform.role r ON r.name = 'Front desk' WHERE substr(u.number, 2)::int % 4 < 3",
    )
    .bind(north)
    .bind(south)
    .execute(&app.pool)
    .await
    .unwrap();
    (app, boss, north, south)
}

async fn page(who: &Browser, query: &str) -> Value {
    let r = who.get(&format!("/v1/staff/page?{query}")).await;
    assert_eq!(r.status, 200, "{query}: {}", r.body);
    r.body
}
fn names(page: &Value, field: &str) -> Vec<String> {
    page["rows"].as_array().unwrap().iter().map(|r| r[field].as_str().unwrap_or_default().to_string()).collect()
}
/// From the top to the end, a page at a time.
async fn all(who: &Browser, query: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut now = page(who, query).await;
    loop {
        ids.extend(names(&now, "id"));
        let Some(next) = now["next"].as_str() else { return ids };
        now = page(who, &format!("{query}&after={next}")).await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_row_comes_once_in_every_order(pool: PgPool) {
    let (app, boss, ..) = many(pool, 200).await;
    let everyone: Vec<String> = sqlx::query_scalar("SELECT id::text FROM platform.staff_user").fetch_all(&app.pool).await.unwrap();
    let everyone: BTreeSet<String> = everyone.into_iter().collect();
    for sort in ["name", "-name", "number", "last_seen", "-last_seen", "name,-last_seen", "-name,number"] {
        let down = all(&boss, &format!("sort={sort}&limit=17")).await;
        assert_eq!(down.len(), everyone.len(), "{sort}");
        assert_eq!(down.iter().cloned().collect::<BTreeSet<_>>(), everyone, "{sort}");
        // Back up from the middle, in the same order.
        let first = page(&boss, &format!("sort={sort}&limit=100")).await;
        let mut place = first["next"].as_str().unwrap().to_string();
        let mut up = Vec::new();
        loop {
            let above = page(&boss, &format!("sort={sort}&limit=17&before={place}")).await;
            assert_eq!(above["next"], json!(place));
            up.splice(0..0, names(&above, "id"));
            let Some(prev) = above["prev"].as_str() else { break };
            place = prev.to_string();
        }
        assert_eq!(up, down[..100], "{sort}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn filters_hold_together_and_an_unknown_one_is_said(pool: PgPool) {
    let (app, boss, north, south) = many(pool, 200).await;
    let count = async |query: &str| page(&boss, query).await["total"]["count"].as_i64().unwrap();
    assert_eq!(count("").await, 201);
    assert_eq!(count(&format!("scope=club:{north}")).await, 101);
    assert_eq!(count(&format!("where=club_id:any:{north},{south}")).await, 100);
    assert_eq!(count(&format!("where=club_id:none:{north}")).await, 151);
    assert_eq!(count("where=every_club:is:yes").await, 51);
    assert_eq!(count("where=status:any:waiting").await, 50);
    assert_eq!(count(&format!("where=club_id:any:{north}&where=last_seen:empty:yes")).await, 0);
    assert_eq!(count("search=ADA%20moss").await, 13);
    assert_eq!(count("search=moss%20ada").await, 13);
    let two = names(&page(&boss, "limit=2").await, "id").join(",");
    assert_eq!((count(&format!("where=id:any:{two}")).await, count(&format!("where=id:none:{two}")).await), (2, 199));
    // Fifty look after the desk everywhere, fifty at each club, and one runs all of it.
    assert_eq!(count("where=can:any:bookings.write").await, 151);
    assert_eq!(count("where=can:any:settings.manage").await, 1);
    // What somebody may do at one club does not count for another where they do something else.
    sqlx::query("INSERT INTO platform.role_grant (staff_user_id, role_id, clubs) SELECT u.id, r.id, ARRAY[$1] FROM platform.staff_user u, platform.role r WHERE u.number = 'T1' AND r.name = 'Finance'")
        .bind(south)
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(count(&format!("scope=club:{north}&where=can:any:billing.refund")).await, 1);
    assert_eq!(count(&format!("scope=club:{south}&where=can:any:billing.refund")).await, 2);
    // A sign is a sign, and not a pattern.
    assert_eq!(count("search=%25").await, 0);
    // Both days are included, on the clock of the clubs.
    assert_eq!(count("where=last_seen:from:2026-01-02&where=last_seen:to:2026-01-02").await, 18);
    for (query, field, says) in [
        ("where=wage:over:5", "where", "wage is not a field to filter by"),
        ("where=status:over:5", "where", "status cannot be asked with over"),
        ("where=status:any:gone", "where", "status is never gone"),
        ("where=club_id:any:north", "where", "by id"),
        ("where=status", "where", "field:operator:value"),
        ("sort=wage", "sort", "wage is not a field to sort by"),
        ("sort=name,number,last_seen", "sort", "one field or two"),
        ("after=abc", "after", "another question"),
        ("scope=club:0190a000-0000-7000-8000-000000000000", "scope", "no such club"),
    ] {
        let r = boss.get(&format!("/v1/staff/page?{query}")).await;
        assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some(field)), "{query}: {}", r.body);
        assert!(r.body["detail"].as_str().unwrap().contains(says), "{query}: {}", r.body);
    }
    // A place in one list is no place in another.
    let next = page(&boss, "limit=5").await["next"].as_str().unwrap().to_string();
    assert_eq!(boss.get(&format!("/v1/staff/page?limit=5&sort=-name&after={next}")).await.status, 422);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_list_begins_where_it_is_asked_to(pool: PgPool) {
    let (_, boss, ..) = many(pool, 200).await;
    let from = page(&boss, "sort=name&starts=M&limit=5").await;
    assert_eq!(names(&from, "name")[0], "Maya Moss");
    assert!(from["prev"].is_string() && from["total"].is_null());
    let above = page(&boss, &format!("sort=name&limit=5&before={}", from["prev"].as_str().unwrap())).await;
    assert!(names(&above, "name").iter().all(|n| n.starts_with("Ines")));
    assert_eq!(names(&page(&boss, "sort=-name&starts=m&limit=5").await, "name")[0], "Maya Vale");
    assert_eq!(names(&page(&boss, "sort=name&starts=a&limit=5").await, "name")[0], "Ada Moss");
    let row = page(&boss, "sort=-last_seen&starts=2026-01-04&limit=1").await["rows"][0]["last_seen_at"].clone();
    assert_eq!(row, "2026-01-05T03:00:00Z", "the last of that day in New York, which was the next day already in UTC");

    let everything = all(&boss, "limit=200").await;
    // A part of the list has its own marks, counted from where it begins.
    let half = page(&boss, "limit=100").await["next"].as_str().unwrap().to_string();
    let end = page(&boss, &format!("limit=30&after={half}")).await["next"].as_str().unwrap().to_string();
    let part = boss.get(&format!("/v1/staff/marks?after={half}&until={end}")).await.body["marks"].clone();
    assert_eq!((part.as_array().unwrap().len(), &part[0]["after"], &part[7]["position"]), (30, &json!(half), &json!(7)));
    let there = page(&boss, &format!("limit=1&after={}", part[7]["after"].as_str().unwrap())).await;
    assert_eq!(there["rows"][0]["id"], json!(everything[107]));

    let marks = boss.get("/v1/staff/marks").await.body["marks"].clone();
    let marks = marks.as_array().unwrap();
    assert!((50..=101).contains(&marks.len()), "{}", marks.len());
    for mark in marks {
        let after = mark["after"].as_str().map(|a| format!("&after={a}")).unwrap_or_default();
        let there = page(&boss, &format!("limit=1{after}")).await;
        let position = mark["position"].as_u64().unwrap() as usize;
        assert_eq!(names(&there, "id")[0], everything[position], "{mark}");
        assert_eq!(names(&there, "name")[0].to_lowercase(), mark["value"], "{mark}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn someone_with_one_club_sees_that_club_and_no_other(pool: PgPool) {
    let (app, _, north, south) = many(pool, 200).await;
    let manager = Browser::staff(&app, "manager@example.com", &[("Club manager", Some(vec![north]))]).await;
    // Those at the club, those who wait for a role, and themselves.
    assert_eq!(page(&manager, "").await["total"], json!({ "count": 101, "exact": true }));
    assert_eq!(all(&manager, "limit=30").await.len(), 101);
    assert_eq!(page(&manager, &format!("scope=club:{north}")).await["total"]["count"], 51);
    // A club that is not theirs is answered like one that is not there.
    let other = manager.get(&format!("/v1/staff/page?scope=club:{south}")).await;
    let nowhere = manager.get(&format!("/v1/staff/page?scope=club:{}", Uuid::now_v7())).await;
    assert_eq!((other.status, &other.body), (nowhere.status, &nowhere.body));
    assert_eq!(other.status, 422);
    let marks = manager.get("/v1/staff/marks").await.body;
    assert!(marks["marks"].as_array().unwrap().iter().all(|m| m["position"].as_i64().unwrap() < 101));
    let elsewhere: String = sqlx::query_scalar("SELECT staff_user_id::text FROM platform.role_grant WHERE clubs = ARRAY[$1] LIMIT 1")
        .bind(south)
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(manager.get(&format!("/v1/find/staff?ids={elsewhere}")).await.body["rows"], json!([]));
    let found = manager.get("/v1/find/staff?limit=500").await.body;
    assert_eq!((found["rows"].as_array().unwrap().len(), found["more"].as_bool()), (50, Some(true)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_very_long_list_says_about_how_many(pool: PgPool) {
    let (app, boss, ..) = many(pool, 8).await;
    sqlx::raw_sql("INSERT INTO people.person (id, first_name, last_name) SELECT gen_random_uuid(), 'Ada', 'Moss ' || n FROM generate_series(1, 12000) n")
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query("ANALYZE").execute(&app.pool).await.unwrap();
    let total = boss.get("/v1/people/page").await.body["total"].clone();
    assert_eq!(total["exact"], false);
    assert!((10_001..=14_000).contains(&total["count"].as_i64().unwrap()), "{total}");
    // Where every row is read to find some, they are counted as well.
    assert_eq!(boss.get("/v1/people/page?search=moss").await.body["total"], json!({ "count": 12_000, "exact": true }));
    assert_eq!(page(&boss, "where=status:any:off").await["total"], json!({ "count": 0, "exact": true }));
}

/// The database measures a new column by itself only once a part of the table has changed. Until then it guesses, and a list that
/// goes by the guess reads everything.
#[test]
fn a_step_measures_what_it_adds_to_a_list() {
    let mut lists = String::new();
    let mut folders = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                lists += &Some(std::fs::read_to_string(&path).unwrap()).filter(|s| s.contains(": List = List {")).unwrap_or_default();
            }
        }
    }
    let words: BTreeSet<&str> = lists.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
    let mut found = 0;
    // The other steps up to 91 are in use and stay as they are.
    for step in harbor::db::MIGRATIONS.iter().filter(|m| [65, 90].contains(&m.version) || m.version > 91) {
        for change in step.sql.as_str().split("ALTER TABLE ").skip(1) {
            let change = change.split(';').next().unwrap();
            let table = change.split_whitespace().next().unwrap();
            for column in change.split("ADD COLUMN ").skip(1).map(|c| c.split_whitespace().next().unwrap()).filter(|c| words.contains(c)) {
                // The list of rules has a day of the same name. Those of a run and of an export are in no list.
                if column == "asked_at" && ["billing.run", "platform.export_person"].contains(&table) {
                    continue;
                }
                found += 1;
                let measured = [format!("ANALYZE {table} ({column})"), format!("ANALYZE {table};")].iter().any(|a| step.sql.as_str().contains(a));
                assert!(measured, "step {} adds {column} to {table}, which a list reads. End it with ANALYZE {table} ({column});", step.version);
            }
        }
    }
    assert!(found > 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_number_belongs_to_one_member_of_staff(pool: PgPool) {
    let (_, boss, ..) = many(pool, 8).await;
    let row = page(&boss, "search=T3").await["rows"][0].clone();
    let path = format!("/v1/staff/{}", id(&row));
    let version = row["version"].as_i64();
    assert_eq!(boss.send("PATCH", &path, version, Some(json!({ "number": "t4" }))).await.body["field"], "number");
    let now = boss.send("PATCH", &path, version, Some(json!({ "number": " A-7 " }))).await.body;
    assert_eq!(now["number"], "A-7");
    let now = boss.send("PATCH", &path, now["version"].as_i64(), Some(json!({ "name": "Ada Vale" }))).await.body;
    assert_eq!(now["number"], "A-7", "a change that does not name it leaves it");
    let now = boss.send("PATCH", &path, now["version"].as_i64(), Some(json!({ "number": "" }))).await.body;
    assert_eq!(now["number"], Value::Null);
}

type Said = (String, String, String, bool, bool);
/// Everyone the picker gives, with the part of the list they are in, what is said about them, and whether they can be chosen and need a reason.
async fn coaches(t: &Town, query: &str) -> Vec<Said> {
    let found = t.get(&format!("/v1/find/coaches?{query}")).await;
    let text = |r: &Value, f: &str| r[f].as_str().unwrap_or_default().to_string();
    let said = |r: &Value| (text(r, "name"), text(r, "group"), text(r, "problem"), r["can"].as_bool().unwrap(), r["asks_reason"].as_bool().unwrap());
    found["rows"].as_array().unwrap().iter().map(said).collect()
}
fn row(name: &str, group: &str, problem: &str, can: bool, asks_reason: bool) -> Said {
    (name.into(), group.into(), problem.into(), can, asks_reason)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_picker_puts_who_is_qualified_and_free_first(pool: PgPool) {
    let t = Town::new(pool).await;
    let kind = id(&t.made("/v1/qualifications", json!({ "name": "Ride" })).await);
    let ride = t.activity(json!({ "name": "Ride 45", "qualification_id": kind, "capacity": 9 })).await;
    let (maya, omar, ines) = (&t.coaches[0], &t.coaches[1], &t.coaches[2]);
    for who in [maya, omar] {
        t.made(&format!("/v1/instructors/{who}/qualifications"), json!({ "qualification_id": kind })).await;
    }
    let ask = format!("activity_id={ride}&club_id={}&starts_local={}&minutes=60", t.club, at(3, "18:00"));
    // Ines comes first by name, and does not hold it.
    let not = row("Ines", "not_qualified", "Does not hold Ride", true, true);
    assert_eq!(coaches(&t, &ask).await, [row("Maya", "likely", "", true, false), row("Omar", "likely", "", true, false), not.clone()]);

    // Whoever teaches it here most comes first.
    let before = t.add(&at(1, "10:00"), json!({ "activity_id": ride, "staff": [{ "instructor_id": omar }] })).await;
    t.went_by(&before).await;
    assert_eq!(coaches(&t, &ask).await[0].0, "Omar");

    // Busy next door, and the class being changed does not count against its own instructor.
    let class = t.add(&at(3, "17:30"), json!({ "activity_id": ride, "staff": [{ "instructor_id": omar }] })).await;
    let busy = row("Omar", "busy", "Teaches Ride 45 until 18:30", false, false);
    assert_eq!(coaches(&t, &ask).await, [row("Maya", "likely", "", true, false), busy, not]);
    assert_eq!(coaches(&t, &format!("{ask}&except_session_id={}", id(&class))).await[0], row("Omar", "likely", "", true, false));
    // What the picker says is what the schedule does.
    let with = |who: &String| t.session(&at(3, "18:00"), json!({ "activity_id": ride, "staff": [{ "instructor_id": who }] }));
    t.refused("/v1/schedule/sessions", with(omar), 409).await;
    t.refused("/v1/schedule/sessions", with(ines), 422).await;

    t.made(&format!("/v1/instructors/{maya}/away"), json!({ "first_day": today() + Duration::days(3), "last_day": today() + Duration::days(3) })).await;
    let back = format!("Away until {}", today() + Duration::days(4));
    assert_eq!(coaches(&t, &format!("{ask}&search=may")).await, [row("Maya", "busy", &back, false, false)]);
    let lost = t.staff.get(&format!("/v1/find/coaches?activity_id={ride}&starts_local={}", at(3, "18:00"))).await;
    assert_eq!((lost.status.as_u16(), lost.body["field"].as_str()), (422, Some("club_id")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_picker_does_not_name_a_class_at_a_club_one_may_not_see(pool: PgPool) {
    let t = Town::new(pool).await;
    t.add(&at(3, "16:00"), json!({ "club_id": t.other, "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Planner', '{schedule.read}')").execute(&t.app.pool).await.unwrap();
    // The first person to come in may do everything.
    Browser::staff(&t.app, "ada@example.com", &[]).await;
    let one = Browser::staff(&t.app, "one@example.com", &[("Planner", Some(vec![t.club]))]).await;
    let both = Browser::staff(&t.app, "both@example.com", &[("Planner", Some(vec![t.club, t.other]))]).await;
    // Four in Denver is six in New York.
    let ask = format!("/v1/find/coaches?club_id={}&starts_local={}&search=maya", t.club, at(3, "18:00"));
    assert_eq!(one.get(&ask).await.body["rows"][0]["problem"], "Teaches elsewhere until 19:00");
    assert_eq!(both.get(&ask).await.body["rows"][0]["problem"], "Teaches Row at Tidewater Foundry until 19:00");
    let r = one.get(&format!("/v1/find/coaches?club_id={}", t.other)).await;
    assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some("club_id")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn instructors_are_found_by_what_they_may_teach(pool: PgPool) {
    let t = Town::new(pool).await;
    let kind = id(&t.made("/v1/qualifications", json!({ "name": "Ride" })).await);
    let ride = t.activity(json!({ "name": "Ride 45", "qualification_id": kind })).await;
    for (who, until) in [(&t.coaches[0], json!(today() + Duration::days(20))), (&t.coaches[1], Value::Null)] {
        t.made(&format!("/v1/instructors/{who}/qualifications"), json!({ "qualification_id": kind, "expires_on": until })).await;
    }
    let found = async |query: &str| names(&t.get(&format!("/v1/instructors/page?{query}")).await, "name");
    assert_eq!(found("").await, ["Ines", "Maya", "Omar"]);
    assert_eq!(found(&format!("where=activity_id:any:{ride}")).await, ["Maya", "Omar"]);
    assert_eq!(found(&format!("where=qualification_id:none:{kind}")).await, ["Ines"]);
    assert_eq!(found(&format!("where=runs_out:to:{}", today() + Duration::days(30))).await, ["Maya"]);
    assert_eq!(found("where=runs_out:empty:yes&sort=-name").await, ["Omar", "Ines"]);
    assert_eq!(found("sort=runs_out").await[0], "Maya");
    t.add(&at(3, "16:00"), json!({ "staff": [{ "instructor_id": t.coaches[2] }] })).await;
    assert_eq!(found("where=next_week:over:0").await, ["Ines"]);
    let maya = t.get("/v1/instructors/page?search=may").await["rows"][0].clone();
    assert_eq!((maya["club_count"].clone(), maya["clubs"][0]["name"].clone()), (json!(2), json!("Tidewater Foundry")));
    assert_eq!(maya["qualifications"][0]["name"], "Ride");
}

/// A directory that everybody has signed in with whose number leaves `rest` when it is divided by `by`, and a password for the others.
async fn ways(app: &App, by: i32, rest: i32) -> Uuid {
    let directory = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains, checked_at, tried_at, on_at)
         VALUES ($1, 'openid', 'Microsoft', 'https://login.tidewater.example.com', 'harbor', 'https://desk.example.com/sign-in', '{example.com}', now(), now(), now())",
    )
    .bind(directory)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO platform.staff_identity (id, staff_user_id, provider_id, issuer, subject, email)
         SELECT gen_random_uuid(), id, CASE WHEN substr(number, 2)::int % $2 = $3 THEN $1 END, 'https://login.tidewater.example.com', number, email
         FROM platform.staff_user WHERE number IS NOT NULL",
    )
    .bind(directory)
    .bind(by)
    .bind(rest)
    .execute(&app.pool)
    .await
    .unwrap();
    directory
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_are_found_by_how_they_sign_in(pool: PgPool) {
    let (app, boss, ..) = many(pool, 200).await;
    let count = async |query: &str| page(&boss, query).await["total"]["count"].as_i64().unwrap();
    // The same half that is even everywhere or at the south club.
    let directory = ways(&app, 2, 0).await;
    assert_eq!(count(&format!("where=signs_in:any:{directory}")).await, 100);
    assert_eq!(count("where=signs_in:any:password").await, 100);
    assert_eq!(count(&format!("where=signs_in:any:password,{directory}")).await, 200);
    assert_eq!(count("where=signs_in:none:password").await, 101);
    assert_eq!(count("where=signs_in:empty:yes").await, 1);
    assert_eq!(count("where=waits_for_directory:is:yes").await, 0);
    sqlx::query("UPDATE platform.role SET needs_directory = true WHERE name = 'Front desk'").execute(&app.pool).await.unwrap();
    // One club has the odd ones, who came with a password. Whoever has no role waits for nothing.
    let waiting = page(&boss, "where=waits_for_directory:is:yes&limit=200").await;
    assert_eq!(waiting["total"]["count"], 50);
    for row in waiting["rows"].as_array().unwrap() {
        assert_eq!(
            (&row["roles"][0]["waits"], &row["ways"][0]["name"], &row["ways"][0]["provider_id"]),
            (&json!(true), &json!("Email and password"), &Value::Null)
        );
    }
    let came = page(&boss, &format!("where=signs_in:any:{directory}&where=status:any:active&limit=1")).await;
    assert_eq!((&came["rows"][0]["roles"][0]["waits"], &came["rows"][0]["ways"][0]["name"]), (&json!(false), &json!("Microsoft")));
}

/// What the page of the staff asks, at 6,000 people over 250 clubs.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn six_thousand_staff_answer_in_time(pool: PgPool) {
    let owner = pool.clone();
    let (app, boss, ..) = many(pool, 6000).await;
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT gen_random_uuid(), 'Tidewater ' || n, 'America/New_York', 'USD', 'US' FROM generate_series(3, 250) n")
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query(
        "WITH c AS (SELECT id, row_number() OVER (ORDER BY id) - 1 AS n FROM platform.club)
         UPDATE platform.role_grant g SET clubs = ARRAY[c.id] FROM platform.staff_user u, c WHERE u.id = g.staff_user_id AND g.clubs IS NOT NULL AND c.n = substr(u.number, 2)::int % 250",
    )
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO platform.staff_session (token_hash, staff_user_id, expires_at, ended_at, created_at, last_seen_at, device)
         SELECT 'none ' || u.id || d, u.id, now(), now(), now() - make_interval(days => d), now() - make_interval(days => d), 'Chrome on Windows'
         FROM platform.staff_user u CROSS JOIN generate_series(1, 10) d WHERE u.number IS NOT NULL",
    )
    .execute(&app.pool)
    .await
    .unwrap();
    let directory = ways(&app, 20, 1).await;
    let (desk, club): (Uuid, Uuid) =
        sqlx::query_as("SELECT r.id, g.clubs[1] FROM platform.role_grant g JOIN platform.role r ON r.id = g.role_id WHERE g.clubs IS NOT NULL LIMIT 1")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    sqlx::query("UPDATE platform.role SET needs_directory = true WHERE id = $1").bind(desk).execute(&app.pool).await.unwrap();
    sqlx::raw_sql("ANALYZE").execute(&owner).await.unwrap();
    let mut slow = Vec::new();
    for ask in [
        "limit=100".to_string(),
        "limit=100&sort=-last_seen".into(),
        "limit=100&search=moss".into(),
        format!("limit=100&scope=club:{club}"),
        format!("limit=100&where=role_id:any:{desk}"),
        format!("limit=100&where=signs_in:any:{directory}"),
        "limit=100&where=signs_in:any:password".into(),
        "limit=100&where=waits_for_directory:is:yes".into(),
        "limit=100&where=only_password:is:yes".into(),
        "limit=100&where=status:any:invited".into(),
        "limit=100&where=status:any:active&where=last_seen:to:2026-09-25&sort=last_seen".into(),
    ] {
        let mut took = Vec::new();
        for _ in 0..11 {
            let from = std::time::Instant::now();
            page(&boss, &ask).await;
            took.push(from.elapsed().as_millis());
        }
        // The first one also prepares the question.
        let first = took.remove(0);
        took.sort_unstable();
        println!("{first:>5} ms first, {:>5} ms usually, {:>5} ms at most  {ask}", took[5], took[9]);
        if took[5] > 300 {
            slow.push(ask);
        }
    }
    assert!(slow.is_empty(), "slower than 300 ms: {slow:?}");
}
