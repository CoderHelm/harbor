//! What a scan says on a screen that stands apart from the desk.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, id, member, place};
use common::with_person;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

async fn at_screen(p: &Place, text: &str, seen_by: &str) -> Value {
    let r = p.post("/v1/desk/screen/scan", json!({ "club_id": p.club, "point_id": p.desk, "text": text, "seen_by": seen_by })).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn members_read_a_first_name_and_never_a_reason(pool: PgPool) {
    let p = place(pool).await;
    for (who, card) in [(p.ada, "TW0001"), (p.leo, "TW0002")] {
        p.made(&format!("/v1/people/{who}/cards"), json!({ "value": card })).await;
    }
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let yes = at_screen(&p, "TW0001", "members").await;
    assert_eq!(yes, json!({ "answer": "yes", "entry_id": yes["entry_id"], "first_name": "Ada", "staff": null }));
    // The same card a moment later is the same visit.
    assert_eq!(at_screen(&p, "TW0001", "members").await["entry_id"], yes["entry_id"]);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry").await, 1);

    let no = at_screen(&p, "TW0002", "members").await;
    assert_eq!(no, json!({ "answer": "no", "entry_id": no["entry_id"], "first_name": "Leo", "staff": null }));
    let nobody = at_screen(&p, "HB1ABCDEF", "members").await;
    assert_eq!((&nobody["answer"], &nobody["first_name"], &nobody["staff"]), (&json!("again"), &Value::Null, &Value::Null));

    // The name somebody goes by is the one called out in a hall.
    sqlx::query("UPDATE people.person SET preferred_name = 'Addie' WHERE id = $1").bind(p.ada).execute(&p.app.pool).await.unwrap();
    assert_eq!(at_screen(&p, "TW0001", "members").await["first_name"], "Addie");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_see_whom_to_compare_and_why_not(pool: PgPool) {
    let p = place(pool).await;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let yes = at_screen(&p, "TW0001", "staff").await;
    assert_eq!(
        (&yes["answer"], &yes["staff"]["name"], &yes["staff"]["words"], &yes["staff"]["came_in_at"]),
        (&json!("yes"), &json!("Ada Moss"), &json!("Family"), &Value::Null)
    );
    assert_eq!(at_screen(&p, "TW0001", "staff").await["staff"]["came_in_at"], Value::Null, "a moment later it is the same visit");

    // Why somebody is blocked is not for a screen in a hall.
    let block = json!({ "scope": ["enter"], "reason": "Took a towel" });
    assert_eq!(p.staff.send("POST", &format!("/v1/people/{}/blocks", p.ada), Some(block)).await.status, 201);
    let no = at_screen(&p, "TW0001", "staff").await;
    assert_eq!((&no["answer"], &no["staff"]["words"]), (&json!("no"), &json!("Blocked from coming in.")));
    assert!(!no.to_string().contains("towel"), "{no}");

    // A guest is seen to at the desk, and the barcode of an item is nobody's card.
    let pass = p.made("/v1/desk/guests", json!({ "club_id": p.club, "host_person_id": p.ada, "name": "Una Berg", "extra_reason": "Birthday" })).await;
    let guest = at_screen(&p, &format!("GP{}", id(&pass)), "staff").await;
    assert_eq!(
        (&guest["answer"], &guest["staff"]["name"], &guest["staff"]["words"]),
        (&json!("ask"), &json!("Una Berg"), &json!("Guests check in at the desk."))
    );
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.guest_pass WHERE used_at IS NOT NULL").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_refused_stands_at_the_desk_and_the_screen_hears_when_they_are_let_in(pool: PgPool) {
    let p = place(pool).await;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    let no = at_screen(&p, "TW0001", "members").await;
    let floor = p.staff.get(&format!("/v1/desk/floor?club_id={}", p.club)).await.body;
    assert_eq!((&floor["waiting"][0]["person_id"], &floor["waiting"][0]["reason"]), (&json!(p.ada), &json!("no_membership")));

    let path = format!("/v1/desk/screen/entries/{}", no["entry_id"].as_str().unwrap());
    assert_eq!(p.staff.get(&path).await.body, json!({ "let_in": false }));
    let entry = p.made("/v1/desk/entries", json!({ "club_id": p.club, "person_id": p.ada, "let_in": true, "note": "Trial day" })).await;
    assert_eq!(p.staff.get(&path).await.body, json!({ "let_in": true }));
    // What was taken back does not count.
    assert_eq!(p.post(&format!("/v1/desk/entries/{}/undo", id(&entry)), json!({})).await.status, 200);
    assert_eq!(p.staff.get(&path).await.body, json!({ "let_in": false }));

    assert_eq!(p.staff.get(&format!("/v1/desk/screen/entries/{}", Uuid::now_v7())).await.status, 404);
    let other = with_person(&p.app, &["people.read"]).await;
    assert_eq!(other.get(&path).await.status, 403);
    let key = p.by_key().await;
    let asked = key.post("/v1/desk/screen/scan", json!({ "club_id": p.club, "text": "TW0001", "seen_by": "members" })).await;
    assert_eq!(asked.status, 403, "a key is nobody who looks at a door");
}
