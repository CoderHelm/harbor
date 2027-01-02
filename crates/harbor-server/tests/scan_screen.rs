//! What a scan says on a screen that stands apart from the desk.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, account, entries_at, id, member, no_photo, owe_since, person, place};
use common::with_person;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

async fn at_screen(p: &Place, text: &str) -> Value {
    let r = p.post("/v1/desk/screen/scan", json!({ "club_id": p.club, "point_id": p.desk, "text": text })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_screen_says_who_comes_in(pool: PgPool) {
    let p = place(pool).await;
    for (who, card) in [(p.ada, "TW0001"), (p.leo, "TW0002")] {
        p.made(&format!("/v1/people/{who}/cards"), json!({ "value": card })).await;
    }
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    // Nobody is there to take a photo, so it holds nobody back.
    no_photo(&p.app.pool, p.ada).await;
    let yes = at_screen(&p, "TW0001").await;
    assert_eq!(yes, json!({ "answer": "yes", "entry_id": yes["entry_id"], "first_name": "Ada", "photo": null, "photo_missing": true }));
    // The same card a moment later is the same visit.
    assert_eq!(at_screen(&p, "TW0001").await["entry_id"], yes["entry_id"]);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry").await, 1);

    let nobody = at_screen(&p, "HB1ABCDEF").await;
    assert_eq!((&nobody["answer"], &nobody["first_name"]), (&json!("again"), &Value::Null));

    // The name somebody goes by is the one called out in a hall.
    sqlx::query("UPDATE people.person SET preferred_name = 'Addie' WHERE id = $1").bind(p.ada).execute(&p.app.pool).await.unwrap();
    assert_eq!(at_screen(&p, "TW0001").await["first_name"], "Addie");

    // Whoever does not want a photo is welcomed like everybody, and the screen tells nobody about it.
    assert_eq!(p.staff.send("PUT", &format!("/v1/people/{}/photo/choice", p.ada), Some(json!({ "declined": true }))).await.status, 200);
    let chosen = at_screen(&p, "TW0001").await;
    assert_eq!(chosen, json!({ "answer": "yes", "entry_id": yes["entry_id"], "first_name": "Addie", "photo": null, "photo_missing": false }));
}

/// Everybody around reads this screen, also when somebody who may see it all is signed in there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn everybody_who_has_to_see_the_desk_gets_the_same_answer(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let rule = json!({ "club_id": p.club, "owes_limit_minor": 0, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule)).await.status, 200);
    let paper = p.template("waiver", "Waiver", "I, {{signer}}, agree for {{full_name}}.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": paper, "stops_entry": true, "age_to": 17 })).await;
    let [owes, blocked, ended] =
        [person(db, p.club, "Ola", "1990-01-01").await, person(db, p.club, "Bo", "1990-01-01").await, person(db, p.club, "Eli", "1990-01-01").await];
    for (n, who) in [owes, blocked, ended, p.leo].into_iter().enumerate() {
        p.made(&format!("/v1/people/{who}/cards"), json!({ "value": format!("TW000{n}") })).await;
        keeps_a_photo(&p, who).await;
        member(db, who, &[who], p.club, p.plan, if who == ended { "ended" } else { "active" }).await;
    }
    owe_since(db, account(db, owes, p.club).await, 12_900, 40).await;
    let block = json!({ "scope": ["enter"], "reason": "Took a towel" });
    assert_eq!(p.staff.send("POST", &format!("/v1/people/{blocked}/blocks"), Some(block)).await.status, 201);
    let pass = p.made("/v1/desk/guests", json!({ "club_id": p.club, "host_person_id": p.ada, "name": "Una Berg", "extra_reason": "Birthday" })).await;
    let pass = format!("GP{}", id(&pass));

    for (text, why) in
        [("TW0000", "owes"), ("TW0001", "blocked"), ("TW0002", "ended"), ("TW0003", "unsigned"), ("ZZ990099", "unknown"), (pass.as_str(), "guest")]
    {
        // A card nobody has is read twice before it counts as whole.
        let body = json!({ "club_id": p.club, "point_id": p.desk, "text": text, "again": true });
        let mut said = p.post("/v1/desk/screen/scan", body).await.body;
        let entry: Uuid = said["entry_id"].take().as_str().unwrap().parse().unwrap();
        let written: String = sqlx::query_scalar("SELECT reason FROM access.entry WHERE id = $1").bind(entry).fetch_one(db).await.unwrap();
        assert_eq!(written, why);
        assert_eq!(said, json!({ "answer": "no", "entry_id": null, "first_name": null, "photo": null, "photo_missing": false }), "{why}");
        assert_eq!(p.staff.get(&format!("/v1/desk/screen/photos/{entry}")).await.status, 404, "{why}");
    }

    // The desk knows why, also of whoever is no member.
    let floor = async || p.staff.get(&format!("/v1/desk/floor?club_id={}", p.club)).await.body;
    let now = floor().await;
    let why: Vec<_> = now["waiting"].as_array().unwrap().iter().map(|w| w["reason"].as_str().unwrap()).collect();
    assert_eq!(why, ["owes", "blocked", "ended", "unsigned"]);
    let sent: Vec<_> = now["sent"].as_array().unwrap().iter().map(|s| (s["reason"].as_str().unwrap(), s["guest"]["name"].as_str())).collect();
    assert_eq!(sent, [("guest", Some("Una Berg")), ("unknown", None)]);
    // A guest is off the list once they are checked in, and the screen welcomes them.
    let guest = now["sent"][0].clone();
    p.made("/v1/desk/entries", json!({ "club_id": p.club, "guest_pass_id": guest["guest"]["id"], "let_in": true })).await;
    assert_eq!(floor().await["sent"].as_array().unwrap().len(), 1);
    let since = p.staff.get(&format!("/v1/desk/screen/entries/{}", guest["entry_id"].as_str().unwrap())).await.body;
    assert_eq!(since, json!({ "let_in": true, "first_name": "Una" }));
    // A card that was not recognized is forgotten after a while.
    entries_at(db, "happened_at - interval '11 minutes'").await;
    assert_eq!(floor().await["sent"], json!([]));
    // A card nobody has that was scanned at the desk itself is seen to there.
    p.post("/v1/desk/scan", json!({ "club_id": p.club, "point_id": p.desk, "text": "ZZ990099", "again": true })).await;
    assert_eq!(floor().await["sent"], json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_refused_stands_at_the_desk_and_the_screen_hears_when_they_are_let_in(pool: PgPool) {
    let p = place(pool).await;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    let no = at_screen(&p, "TW0001").await;
    let floor = p.staff.get(&format!("/v1/desk/floor?club_id={}", p.club)).await.body;
    assert_eq!((&floor["waiting"][0]["person_id"], &floor["waiting"][0]["reason"]), (&json!(p.ada), &json!("no_membership")));

    let path = format!("/v1/desk/screen/entries/{}", no["entry_id"].as_str().unwrap());
    assert_eq!(p.staff.get(&path).await.body, json!({ "let_in": false, "first_name": null }));
    let entry = p.made("/v1/desk/entries", json!({ "club_id": p.club, "person_id": p.ada, "let_in": true, "note": "Trial day" })).await;
    assert_eq!(p.staff.get(&path).await.body, json!({ "let_in": true, "first_name": "Ada" }));
    // What was taken back does not count.
    assert_eq!(p.post(&format!("/v1/desk/entries/{}/undo", id(&entry)), json!({})).await.status, 200);
    assert_eq!(p.staff.get(&path).await.body, json!({ "let_in": false, "first_name": null }));

    assert_eq!(p.staff.get(&format!("/v1/desk/screen/entries/{}", Uuid::now_v7())).await.status, 404);
    let other = with_person(&p.app, &["people.read"]).await;
    assert_eq!(other.get(&path).await.status, 403);
    let key = p.by_key().await;
    let asked = key.post("/v1/desk/screen/scan", json!({ "club_id": p.club, "text": "TW0001" })).await;
    assert_eq!(asked.status, 403, "a key is nobody who looks at a door");
}

const PICTURE: [u8; 7] = [0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

async fn keeps_a_photo(p: &Place, person: Uuid) {
    let key = format!("documents/photos/{person}");
    p.app.files.put(&key, PICTURE.to_vec()).await.unwrap();
    let sql = "INSERT INTO people.person_photo (person_id, object_key, content_type) VALUES ($1, $2, 'image/jpeg') ON CONFLICT (person_id) DO UPDATE SET object_key = excluded.object_key";
    sqlx::query(sql).bind(person).bind(key).execute(&p.app.pool).await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_photo_in_a_hall_is_of_a_grown_up_who_just_came_in(pool: PgPool) {
    let p = place(pool).await;
    for (who, card) in [(p.ada, "TW0001"), (p.leo, "TW0002")] {
        p.made(&format!("/v1/people/{who}/cards"), json!({ "value": card })).await;
        keeps_a_photo(&p, who).await;
    }
    member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let of = |entry: &Value| format!("/v1/desk/screen/photos/{}", entry.as_str().unwrap());

    let yes = at_screen(&p, "TW0001").await;
    assert_eq!((&yes["photo"], &yes["photo_missing"]), (&yes["entry_id"], &json!(false)));
    let (here, at_desk) = (p.staff.get(&of(&yes["photo"])).await, p.staff.get(&format!("/v1/people/{}/photo", p.ada)).await);
    assert_eq!((&here.bytes[..], &at_desk.bytes[..]), (&PICTURE[..], &PICTURE[..]));
    // The desk may keep it for the day. A screen in a hall keeps nothing.
    assert_eq!(here.headers["cache-control"], "no-store");
    assert_eq!(at_desk.headers["cache-control"], "private, max-age=86400");

    // A child comes in without one, and the entry opens none either.
    let child = at_screen(&p, "TW0002").await;
    assert_eq!((&child["answer"], &child["first_name"], &child["photo"], &child["photo_missing"]), (&json!("yes"), &json!("Leo"), &Value::Null, &json!(false)));
    assert_eq!(p.staff.get(&of(&child["entry_id"])).await.status, 404);
    // Of somebody without a birth date nobody knows whether they are a child.
    sqlx::query("UPDATE people.person SET birth_date = NULL WHERE id = $1").bind(p.ada).execute(&p.app.pool).await.unwrap();
    assert_eq!(at_screen(&p, "TW0001").await["photo"], Value::Null);
    assert_eq!(p.staff.get(&of(&yes["photo"])).await.status, 404);
    sqlx::query("UPDATE people.person SET birth_date = '1990-01-01' WHERE id = $1").bind(p.ada).execute(&p.app.pool).await.unwrap();

    // It is for this answer and not for later, and never for a person by their id.
    assert_eq!(p.staff.get(&format!("/v1/desk/screen/photos/{}", p.ada)).await.status, 404);
    let other = with_person(&p.app, &["people.read"]).await;
    assert_eq!(other.get(&of(&yes["photo"])).await.status, 403);
    entries_at(&p.app.pool, "now() - interval '3 minutes'").await;
    assert_eq!(p.staff.get(&of(&yes["photo"])).await.status, 404);

    // Whoever is refused is neither seen nor named.
    let block = json!({ "scope": ["enter"], "reason": "Took a towel" });
    assert_eq!(p.staff.send("POST", &format!("/v1/people/{}/blocks", p.ada), Some(block)).await.status, 201);
    let no = at_screen(&p, "TW0001").await;
    assert_eq!((&no["answer"], &no["first_name"], &no["photo"]), (&json!("no"), &Value::Null, &Value::Null));
    assert_eq!(p.staff.get(&of(&no["entry_id"])).await.status, 404);
}
