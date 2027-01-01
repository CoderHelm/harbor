//! What a club chose for the front desk and the scan screens, and what no choice can change.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, entries_at, member, no_photo, place};
use common::{Client, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PATH: &str = "/v1/access/screens";

async fn saves(by: &Client, club: Option<Uuid>, version: i64, settings: Value) -> common::Reply {
    by.send("PUT", PATH, Some(json!({ "club_id": club, "version": version, "settings": settings }))).await
}

/// What an open screen of a club goes by.
async fn holds(p: &Place, club: Uuid) -> Value {
    let r = p.staff.get(&format!("/v1/desk/screen?club_id={club}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body["screens"].clone()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_follows_the_settings_for_all_until_it_has_its_own(pool: PgPool) {
    let p = place(pool).await;
    let plain = holds(&p, p.club).await;
    assert_eq!(
        (&plain["answers"], &plain["no_photo"], &plain["words"]["welcome"], &plain["photo"]),
        (&json!("soft"), &json!("ask"), &Value::Null, &json!(true))
    );

    let all = saves(&p.staff, None, 0, json!({ "words": { "waiting": "  Scan   here " }, "answers": "strong" })).await;
    assert_eq!(all.status, 200, "{}", all.body);
    assert_eq!(all.body["settings"]["words"]["waiting"], "Scan here");
    assert_eq!(holds(&p, p.club).await["words"]["waiting"], "Scan here");

    let own = saves(&p.staff, Some(p.club), 0, json!({ "words": { "waiting": "Hold your card here" }, "sounds": { "again": "none" } })).await;
    assert_eq!((own.status.as_u16(), &own.body["own"]), (200, &json!(true)));
    let here = holds(&p, p.club).await;
    assert_eq!(
        (&here["words"]["waiting"], &here["answers"], &here["sounds"]),
        (&json!("Hold your card here"), &json!("soft"), &json!({ "yes": "soft", "no": "soft", "again": "none" }))
    );
    assert_eq!(holds(&p, p.other_club).await["words"]["waiting"], "Scan here");

    // An emptied field is Harbor's own word again, and not that of the other clubs.
    let version = own.body["version"].as_i64().unwrap();
    let emptied = saves(&p.staff, Some(p.club), version, json!({ "words": { "waiting": " " } })).await;
    assert_eq!(emptied.body["settings"]["words"]["waiting"], Value::Null);
    // Somebody else changed it meanwhile.
    assert_eq!(saves(&p.staff, Some(p.club), version, json!({})).await.status, 412);

    let follow = p.post("/v1/access/screens/follow", json!({ "club_id": p.club, "version": emptied.body["version"] })).await;
    assert_eq!((follow.status.as_u16(), &follow.body["own"]), (200, &json!(false)));
    assert_eq!(holds(&p, p.club).await["words"]["waiting"], "Scan here");
    let again = saves(&p.staff, Some(p.club), follow.body["version"].as_i64().unwrap(), json!({ "amount": false })).await;
    assert_eq!((again.status.as_u16(), &again.body["settings"]["amount"]), (200, &json!(false)));

    // Each change is kept with what it was before.
    let kept: Vec<(String, Option<Value>, Option<Value>)> =
        sqlx::query_as("SELECT action, before, after FROM platform.audit_log WHERE subject_type = 'check_in_screens' ORDER BY id")
            .fetch_all(&p.app.pool)
            .await
            .unwrap();
    let actions: Vec<&str> = kept.iter().map(|k| k.0.as_str()).collect();
    assert_eq!(actions, ["check_in_screens.set", "check_in_screens.set", "check_in_screens.set", "check_in_screens.followed", "check_in_screens.set"]);
    assert_eq!(kept[1].1.as_ref().unwrap()["words"]["waiting"], "Scan here");
    assert_eq!(kept[1].2.as_ref().unwrap()["words"]["waiting"], "Hold your card here");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_club_can_write(pool: PgPool) {
    let p = place(pool).await;
    let (forty, eighty) = ("W".repeat(40), "\u{e9}".repeat(80));
    for (field, words, fits) in [
        ("welcome", "Good to see you, {first name}".to_owned(), true),
        ("welcome", "{first name}, {first name}".to_owned(), false),
        ("see_desk", "Sorry, {first name}".to_owned(), false),
        ("cannot", "No, {first name}".to_owned(), false),
        ("checked_in", forty.clone(), true),
        ("checked_in", format!("{forty}W"), false),
        ("see_desk_more", eighty.clone(), true),
        ("see_desk_more", format!("{eighty}e"), false),
        ("waiting", "Scan \u{7} here".to_owned(), false),
        // It is kept as it was written, and a page shows it as text.
        ("waiting", "<b>Scan</b> & go".to_owned(), true),
    ] {
        let version = p.staff.get(PATH).await.body["version"].as_i64().unwrap();
        let r = saves(&p.staff, None, version, json!({ "words": { field: words } })).await;
        if fits {
            assert_eq!((r.status.as_u16(), &r.body["settings"]["words"][field]), (200, &json!(words)), "{}", r.body);
        } else {
            assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!(format!("words.{field}"))), "{words}: {}", r.body);
        }
    }
    let version = p.staff.get(PATH).await.body["version"].as_i64().unwrap();
    for wrong in [json!({ "logo": Uuid::now_v7() }), json!({ "photo_years_child": -1 }), json!({ "answers": "green" }), json!({ "accent": "#ff0000" })] {
        assert_eq!(saves(&p.staff, None, version, wrong.clone()).await.status, 422, "{wrong}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_can_change_it(pool: PgPool) {
    let p = place(pool).await;
    // Whoever sets the entry rules of a club sets its screens, and never those of all clubs.
    let doors = with_person(&p.app, &["access.manage"]).await;
    assert_eq!(saves(&doors, None, 0, json!({})).await.status, 403);
    let sets = with_person(&p.app, &["settings.manage"]).await;
    let one_club = "UPDATE platform.role_grant SET clubs = ARRAY[$1] WHERE role_id IN (SELECT id FROM platform.role WHERE name LIKE 'person-%')";
    sqlx::query(one_club).bind(p.club).execute(&p.app.pool).await.unwrap();
    for (version, here) in [(0, &doors), (1, &sets)] {
        assert_eq!(saves(here, Some(p.club), version, json!({})).await.status, 200);
        assert_eq!(saves(here, None, 0, json!({})).await.status, 403);
        assert_eq!(saves(here, Some(p.other_club), 0, json!({})).await.status, 404);
        assert_eq!(here.get(&format!("{PATH}?club_id={}", p.other_club)).await.status, 404);
        let follow = json!({ "club_id": p.other_club, "version": 0 });
        assert_eq!(here.send("POST", &format!("{PATH}/follow"), Some(follow)).await.status, 404);
    }
    let desk = with_person(&p.app, &["desk.use"]).await;
    assert_eq!(saves(&desk, Some(p.club), 2, json!({})).await.status, 403);
    assert_eq!(desk.get(PATH).await.status, 403);
    assert_eq!(saves(&p.by_key().await.staff, Some(p.club), 2, json!({})).await.status, 403);
}

/// A club can show less on a scan screen, and nothing it sets shows more.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_scan_screen_shows_no_more_than_it_may(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    for (who, card) in [(p.ada, "TW0001"), (p.leo, "TW0002")] {
        p.made(&format!("/v1/people/{who}/cards"), json!({ "value": card })).await;
        let key = format!("documents/photos/{who}");
        p.app.files.put(&key, vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3]).await.unwrap();
        sqlx::query("UPDATE people.person_photo SET object_key = $2 WHERE person_id = $1").bind(who).bind(key).execute(db).await.unwrap();
    }
    let scan = async |card: &str| p.post("/v1/desk/screen/scan", json!({ "club_id": p.club, "text": card })).await.body;
    let photo = async |id: &Value| p.staff.get(&format!("/v1/desk/screen/photos/{}", id.as_str().unwrap())).await.status.as_u16();

    let shows = saves(&p.staff, None, 0, json!({ "photo": true, "first_name": true, "words": { "welcome": "Hi {first name}" } })).await;
    assert_eq!(shows.status, 200, "{}", shows.body);
    let no = scan("TW0001").await;
    assert_eq!(no, json!({ "answer": "no", "entry_id": no["entry_id"], "first_name": null, "photo": null, "photo_missing": false }));
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let (ada, leo) = (scan("TW0001").await, scan("TW0002").await);
    assert_eq!((&ada["first_name"], photo(&ada["photo"]).await), (&json!("Ada"), 200));
    assert_eq!((&leo["first_name"], &leo["photo"], photo(&leo["entry_id"]).await), (&json!("Leo"), &Value::Null, 404));

    let less = saves(&p.staff, None, 1, json!({ "photo": false, "first_name": false })).await;
    assert_eq!(less.status, 200, "{}", less.body);
    let ada = scan("TW0001").await;
    assert_eq!((&ada["answer"], &ada["first_name"], &ada["photo"], photo(&ada["entry_id"]).await), (&json!("yes"), &Value::Null, &Value::Null, 404));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn members_without_a_photo_are_asked_as_the_club_wants(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    no_photo(&p.app.pool, p.ada).await;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    for (version, choice, reason, reminded, on_screen) in [(0, "ask", "photo", true, true), (1, "remind", "ok", true, true), (2, "off", "ok", false, false)] {
        assert_eq!(saves(&p.staff, None, version, json!({ "no_photo": choice })).await.status, 200);
        let desk = p.post("/v1/desk/scan", json!({ "club_id": p.club, "text": "TW0001" })).await.body;
        assert_eq!(desk["entry"]["reason"], reason, "{choice}");
        let screen = p.post("/v1/desk/screen/scan", json!({ "club_id": p.club, "text": "TW0001" })).await.body;
        assert_eq!((&screen["answer"], &screen["photo_missing"]), (&json!("yes"), &json!(on_screen)), "{choice}");
        let floor = p.staff.get(&format!("/v1/desk/floor?club_id={}", p.club)).await.body;
        assert_eq!(floor["came_in"][0]["photo_needed"], json!(reminded), "{choice}");
        // As if it was yesterday.
        entries_at(&p.app.pool, "happened_at - interval '2 days'").await;
    }
}
