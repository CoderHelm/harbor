//! A family at the desk: several at once, the card of another, and what the desk is told about each.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, entries_at, id, member, no_photo, person, place};
use common::{Client, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// Ada and Leo with a membership and a card each, and Uma without one, in one household.
async fn at_home(pool: PgPool) -> (Place, Uuid) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let uma = person(db, p.club, "Uma", "1984-04-04").await;
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    p.made(&format!("/v1/people/{}/cards", p.leo), json!({ "value": "TW0002" })).await;
    let home = Uuid::now_v7();
    sqlx::query("INSERT INTO people.household (id, name, primary_person_id) VALUES ($1, 'Moss', $2)").bind(home).bind(p.ada).execute(db).await.unwrap();
    for who in [p.ada, p.leo, uma] {
        joins(&p, home, who).await;
    }
    (p, uma)
}

async fn joins(p: &Place, home: Uuid, who: Uuid) {
    sqlx::query("INSERT INTO people.household_member (id, household_id, person_id, role) VALUES ($1, $2, $3, 'other')")
        .bind(Uuid::now_v7())
        .bind(home)
        .bind(who)
        .execute(&p.app.pool)
        .await
        .unwrap();
}

/// The visits that count.
async fn visits(p: &Place) -> i64 {
    p.one("SELECT count(*) FROM access.entry e WHERE let_in AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)").await
}

async fn card(p: &Place, by: &Client, who: Uuid) -> Value {
    let r = by.get(&format!("/v1/desk/people/{who}?club_id={}", p.club)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

fn in_family(card: &Value, who: Uuid) -> Option<&Value> {
    card["household"].as_array().unwrap().iter().find(|h| h["person_id"] == json!(who))
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn several_are_checked_in_at_once_and_one_who_cannot_holds_up_nobody(pool: PgPool) {
    let (p, uma) = at_home(pool).await;
    no_photo(&p.app.pool, p.leo).await;
    let path = "/v1/desk/entries/family";
    let ask = |people: Value| json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "people": people });
    let three = ask(json!([{ "person_id": p.ada }, { "person_id": p.leo }, { "person_id": uma }]));

    // The same key pressed twice counts once.
    let mut desk = Client::new(&p.app);
    desk.headers.clone_from(&with_person(&p.app, &["desk.use"]).await.headers);
    let desk = desk.with("idempotency-key", "one-press");
    let first = desk.send("POST", path, Some(three.clone())).await;
    assert_eq!(first.status, 200, "{}", first.body);
    let said: Vec<(&str, bool)> =
        first.body.as_array().unwrap().iter().map(|a| (a["decision"]["reason"].as_str().unwrap(), a["entry"]["let_in"] == json!(true))).collect();
    assert_eq!(said, [("ok", true), ("photo", false), ("no_membership", false)]);
    assert_eq!(first.body[0]["entry"]["came_with"], Value::Null);
    assert_eq!(desk.send("POST", path, Some(three)).await.body, first.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry").await, 1, "nothing is written down about whoever was not checked in");

    let skipped = p.post(path, ask(json!([{ "person_id": p.leo, "photo": "skipped" }]))).await.body;
    assert_eq!((&skipped[0]["entry"]["let_in"], &skipped[0]["entry"]["came_with"]), (&json!(true), &json!("Ada Moss")), "{skipped}");
    let listed = p.staff.get("/v1/desk/entries/page?sort=-happened_at").await.body;
    assert_eq!(listed["rows"][0]["came_with"], "Ada Moss", "{listed}");

    // Somebody who does not live with them, nobody at all, one person twice, and a program.
    let stranger = person(&p.app.pool, p.club, "Ida", "1970-01-01").await;
    assert_eq!(p.post(path, ask(json!([{ "person_id": p.ada }, { "person_id": stranger }]))).await.status, 404);
    assert_eq!(p.post(path, ask(json!([]))).await.status, 422);
    assert_eq!(p.post(path, ask(json!([{ "person_id": p.ada }, { "person_id": p.ada }]))).await.status, 422);
    assert_eq!(p.by_key().await.post(path, ask(json!([{ "person_id": p.ada }]))).await.status, 403);
    assert_eq!(visits(&p).await, 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_desks_that_press_for_one_family_make_one_visit_each(pool: PgPool) {
    let (p, _) = at_home(pool).await;
    let both = json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "people": [{ "person_id": p.ada }, { "person_id": p.leo }] });
    let visits_of = |r: &Value| r.as_array().unwrap().iter().map(|a| a["entry"]["id"].clone()).collect::<Vec<_>>();
    // Each press has a key of its own.
    let (one, two) = tokio::join!(p.post("/v1/desk/entries/family", both.clone()), p.post("/v1/desk/entries/family", both.clone()));
    assert_eq!((one.status.as_u16(), two.status.as_u16()), (200, 200), "{} {}", one.body, two.body);
    assert_eq!(visits_of(&one.body), visits_of(&two.body));
    assert!(two.body.as_array().unwrap().iter().all(|a| a["decision"]["allowed"] == json!(true)), "{}", two.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry").await, 2);

    // Whoever scanned their own card at the gate a moment ago keeps that visit.
    let earlier = "ALTER TABLE access.entry DISABLE TRIGGER USER; UPDATE access.entry SET happened_at = happened_at - interval '5 minutes'; ALTER TABLE access.entry ENABLE TRIGGER USER";
    sqlx::raw_sql(earlier).execute(&p.app.pool).await.unwrap();
    let card = p.post("/v1/desk/scan", json!({ "club_id": p.club, "text": "TW0001" })).await.body;
    let after = p.post("/v1/desk/entries/family", both).await.body;
    assert_eq!(after[0]["entry"]["id"], card["entry"]["id"], "{after}");
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry").await, 4);
}

/// A club that only reminds of photos checks in a family without them, as it does one person.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_family_goes_by_what_the_club_says_about_photos(pool: PgPool) {
    let (p, _) = at_home(pool).await;
    no_photo(&p.app.pool, p.leo).await;
    assert_eq!(in_family(&card(&p, &p.staff, p.ada).await, p.leo).unwrap()["reason"], "photo");
    let remind = json!({ "club_id": p.club, "version": 0, "settings": { "no_photo": "remind" } });
    let saved = p.staff.send("PUT", "/v1/access/screens", Some(remind)).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    assert_eq!(in_family(&card(&p, &p.staff, p.ada).await, p.leo).unwrap()["allowed"], true);
    let both = json!({ "club_id": p.club, "person_id": p.ada, "people": [{ "person_id": p.ada }, { "person_id": p.leo }] });
    let came = p.post("/v1/desk/entries/family", both).await;
    assert_eq!((came.status.as_u16(), &came.body[1]["entry"]["let_in"]), (200, &json!(true)), "{}", came.body);
    assert_eq!(visits(&p).await, 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_card_of_another_ends_with_one_visit_of_the_right_person(pool: PgPool) {
    let (p, uma) = at_home(pool).await;
    let scanned = p.scan("TW0002").await["entry"].clone();
    assert_eq!((&scanned["let_in"], &scanned["person_id"]), (&json!(true), &json!(p.leo)));
    let path = format!("/v1/desk/entries/{}/instead", id(&scanned));
    let stranger = person(&p.app.pool, p.club, "Ida", "1970-01-01").await;
    assert_eq!(p.post(&path, json!({ "person_id": stranger })).await.status, 404);
    assert_eq!(p.post(&path, json!({ "person_id": p.leo })).await.status, 409);
    assert_eq!(p.by_key().await.post(&path, json!({ "person_id": p.ada })).await.status, 403);
    assert_eq!(visits(&p).await, 1, "a refused change takes nothing back");

    let right = p.post(&path, json!({ "person_id": p.ada })).await;
    assert_eq!(right.status, 200, "{}", right.body);
    let entry = &right.body;
    assert_eq!((&entry["person_id"], &entry["let_in"], &entry["how"], &entry["came_with"]), (&json!(p.ada), &json!(true), &json!("card"), &json!("Leo Moss")));
    assert_eq!(visits(&p).await, 1);
    let lines: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT action, person_id FROM platform.audit_log WHERE action LIKE 'entry.%'").fetch_all(&p.app.pool).await.unwrap();
    assert_eq!(lines, [("entry.right_person".into(), p.ada)]);
    assert_eq!(p.post(&path, json!({ "person_id": p.ada })).await.status, 409, "it is done once");
    assert_eq!(visits(&p).await, 1);
    let told: Vec<String> =
        sqlx::query_scalar("SELECT type FROM platform.outbox_event WHERE type LIKE 'entry.%' ORDER BY id").fetch_all(&p.app.pool).await.unwrap();
    assert_eq!(told, ["entry.let_in", "entry.undone", "entry.let_in"]);

    // Whoever is really there may have something to settle first. The visit of the other is taken back all the same.
    let back = format!("/v1/desk/entries/{}/instead", id(entry));
    let not_yet = p.post(&back, json!({ "person_id": uma })).await.body;
    assert_eq!((&not_yet["let_in"], &not_yet["reason"]), (&json!(false), &json!("no_membership")), "{not_yet}");
    assert_eq!(visits(&p).await, 0);

    // After ten minutes a visit stays as it is.
    entries_at(&p.app.pool, "happened_at - interval '1 hour'").await;
    let old = p.scan("TW0002").await["entry"].clone();
    entries_at(&p.app.pool, "happened_at - interval '11 minutes'").await;
    assert_eq!(p.post(&format!("/v1/desk/entries/{}/instead", id(&old)), json!({ "person_id": p.ada })).await.status, 409);
    assert_eq!(visits(&p).await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_desk_tells_a_family_apart_and_forgets_who_left(pool: PgPool) {
    let (p, uma) = at_home(pool).await;
    let db = &p.app.pool;
    let entry = p.scan("TW0002").await["entry"].clone();
    let ada = card(&p, &p.staff, p.ada).await;
    let leo = in_family(&ada, p.leo).unwrap();
    assert_eq!((&leo["in_at"], &leo["inside"], &leo["child"], &leo["born"]), (&entry["happened_at"], &json!(true), &json!(true), &Value::Null), "{leo}");
    assert_eq!((&ada["restricted"], &ada["born"]), (&json!([]), &Value::Null));

    // A twin has the same age, so the birth date is there, for whoever may read it on the member's page.
    let (home, born): (Uuid, String) =
        sqlx::query_as("SELECT m.household_id, p.birth_date::text FROM people.household_member m JOIN people.person p ON p.id = m.person_id WHERE p.id = $1")
            .bind(p.leo)
            .fetch_one(db)
            .await
            .unwrap();
    let twin = person(db, p.club, "Lia", &born).await;
    joins(&p, home, twin).await;
    let sees = card(&p, &p.staff, p.ada).await;
    for who in [p.leo, twin] {
        assert_eq!(in_family(&sees, who).unwrap()["born"], json!(born));
    }
    assert_eq!(in_family(&sees, uma).unwrap()["born"], Value::Null);
    assert_eq!(card(&p, &p.staff, twin).await["born"], json!(born));
    let desk = with_person(&p.app, &["desk.use"]).await;
    let less = card(&p, &desk, p.ada).await;
    assert!(!less.to_string().contains(&born), "{less}");
    assert_eq!(card(&p, &desk, twin).await["born"], Value::Null);

    // What a restriction covers is for the buttons. The family is told only that there is one.
    let block = json!({ "scope": ["buy", "enter"], "reason": "Took a towel", "club_id": p.club });
    assert_eq!(p.staff.send("POST", &format!("/v1/people/{uma}/blocks"), Some(block)).await.status, 201);
    assert_eq!(card(&p, &desk, uma).await["restricted"], json!(["buy", "enter"]));
    let seen = card(&p, &desk, p.ada).await;
    assert_eq!(in_family(&seen, uma).unwrap()["reason"], "blocked");
    assert!(!seen.to_string().contains("towel"), "{seen}");

    // Who left is gone at once, for both sides.
    sqlx::query("UPDATE people.household_member SET left_on = current_date WHERE person_id = $1").bind(uma).execute(db).await.unwrap();
    assert!(in_family(&card(&p, &desk, p.ada).await, uma).is_none());
    assert_eq!(card(&p, &desk, uma).await["household"], json!([]));
    let both = json!({ "club_id": p.club, "person_id": p.ada, "people": [{ "person_id": uma }] });
    assert_eq!(p.post("/v1/desk/entries/family", both).await.status, 404);
}
