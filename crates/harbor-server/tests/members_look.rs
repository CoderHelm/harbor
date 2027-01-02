//! What a club chose for how it looks to its members, and what stays as it is when nobody chose anything.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, place};
use common::{Client, with_key, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PATH: &str = "/v1/members/look";

async fn saves(by: &Client, club: Option<Uuid>, version: i64, look: Value) -> common::Reply {
    by.send("PUT", PATH, Some(json!({ "club_id": club, "version": version, "look": look }))).await
}

async fn read(p: &Place, club: Option<Uuid>) -> Value {
    let r = p.staff.get(&club.map_or(PATH.to_string(), |c| format!("{PATH}?club_id={c}"))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

async fn image(p: &Place, state: &str) -> Uuid {
    let id = Uuid::now_v7();
    let add = "INSERT INTO catalog.image (id, name, alt, state, size_bytes, width, height, added_by) VALUES ($1, 'mark.png', 'A mark', $2, 100, 40, 20, '{}')";
    sqlx::query(add).bind(id).bind(state).execute(&p.app.pool).await.unwrap();
    id
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_without_any_of_it_looks_as_it_did(pool: PgPool) {
    let p = place(pool).await;
    for club in [None, Some(p.club)] {
        let now = read(&p, club).await;
        assert_eq!((&now["own"], &now["version"]), (&json!(false), &json!(0)));
        assert_eq!(now["look"], json!({ "color": null, "shades": null, "logo": null, "picture": null, "coaches": false }));
    }
    let rows: i64 = p.one("SELECT count(*) FROM members.look").await;
    assert_eq!(rows, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_follows_the_look_of_all_until_it_has_its_own(pool: PgPool) {
    let p = place(pool).await;
    let logo = image(&p, "ready").await;
    let all = saves(&p.staff, None, 0, json!({ "color": " #14532D ", "logo": logo })).await;
    assert_eq!(all.status, 200, "{}", all.body);
    assert_eq!((&all.body["look"]["color"], &all.body["look"]["shades"]["light"]["button"]), (&json!("#14532d"), &json!("#14532d")));
    assert_eq!(read(&p, Some(p.club)).await["look"], all.body["look"]);

    // Its own takes the place of the shared one whole.
    let own = saves(&p.staff, Some(p.club), 0, json!({ "color": "#7a1420" })).await;
    assert_eq!((&own.body["own"], &own.body["look"]["logo"]), (&json!(true), &Value::Null));
    assert_eq!(read(&p, Some(p.other_club)).await["look"]["color"], "#14532d");
    assert_eq!(saves(&p.staff, Some(p.club), 0, json!({})).await.status, 412);

    let follow = p.post("/v1/members/look/follow", json!({ "club_id": p.club, "version": own.body["version"] })).await;
    assert_eq!((follow.status.as_u16(), &follow.body["own"], &follow.body["look"]["color"]), (200, &json!(false), &json!("#14532d")));

    // Each change is kept with what it was before, and without the shades, which nobody chose.
    let kept: Vec<(String, Option<Value>, Option<Value>)> =
        sqlx::query_as("SELECT action, before, after FROM platform.audit_log WHERE subject_type = 'members_look' ORDER BY id")
            .fetch_all(&p.app.pool)
            .await
            .unwrap();
    assert_eq!(kept.iter().map(|k| k.0.as_str()).collect::<Vec<_>>(), ["members_look.set", "members_look.set", "members_look.followed"]);
    assert_eq!(kept[1].1, Some(json!({ "color": "#14532d", "logo": logo, "picture": null, "coaches": false })));
    assert_eq!(kept[1].2, Some(json!({ "color": "#7a1420", "logo": null, "picture": null, "coaches": false })));
    let told: i64 = p.one("SELECT count(*) FROM platform.outbox_event WHERE type = 'members_look.changed'").await;
    assert_eq!(told, 3);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_color_is_taken_and_what_is_none_is_refused_in_words(pool: PgPool) {
    let p = place(pool).await;
    for color in ["red", "#12345"] {
        let r = saves(&p.staff, None, 0, json!({ "color": color })).await;
        assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!("color")), "{color}: {}", r.body);
        assert!(r.body["detail"].as_str().unwrap().contains("such as #0b57a4"), "{color}: {}", r.body);
    }
    // A bright one keeps its color and has dark words. What was tried is what is saved.
    let tried = p.staff.get("/v1/members/look/shades?color=%23ffd100").await;
    assert_eq!((tried.status.as_u16(), &tried.body["light"]["button"]), (200, &json!("#ffd100")));
    assert_ne!(tried.body["light"]["on_button"], "#ffffff");
    let saved = saves(&p.staff, None, 0, json!({ "color": "#ffd100" })).await;
    assert_eq!((saved.status.as_u16(), &saved.body["look"]["shades"]), (200, &tried.body));
    assert_eq!(p.staff.get("/v1/members/look/shades?color=blue").await.status, 422);
    for wrong in [json!({ "logo": Uuid::now_v7() }), json!({ "picture": image(&p, "waiting").await })] {
        assert_eq!(saves(&p.staff, None, 1, wrong.clone()).await.status, 422, "{wrong}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_update_never_changes_how_a_club_looks(pool: PgPool) {
    let p = place(pool).await;
    saves(&p.staff, None, 0, json!({ "color": "#14532d" })).await;
    // As another version of Harbor would have worked them out.
    sqlx::query("UPDATE members.look SET settings = jsonb_set(settings, '{shades,light,link}', '\"#123456\"')").execute(&p.app.pool).await.unwrap();
    let logo = image(&p, "ready").await;
    let same = saves(&p.staff, None, 1, json!({ "color": "#14532d", "logo": logo })).await;
    assert_eq!((same.status.as_u16(), &same.body["look"]["shades"]["light"]["link"]), (200, &json!("#123456")));
    let other = saves(&p.staff, None, 2, json!({ "color": "#14532e" })).await;
    assert_ne!(other.body["look"]["shades"]["light"]["link"], "#123456");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_sets_one_club_changes_no_other_and_the_library_says_where_a_picture_is(pool: PgPool) {
    let p = place(pool).await;
    let picture = image(&p, "ready").await;
    assert_eq!(saves(&p.staff, None, 0, json!({ "picture": picture })).await.status, 200);
    let editor = with_person(&p.app, &["content.read"]).await;
    assert_eq!(editor.get("/v1/content/images").await.body["images"][0]["shown_by"], json!(["How members see the club"]));

    let one = with_person(&p.app, &["settings.manage"]).await;
    let only = "UPDATE platform.role_grant SET clubs = ARRAY[$1] WHERE role_id IN (SELECT id FROM platform.role WHERE name LIKE 'person-%')";
    sqlx::query(only).bind(p.club).execute(&p.app.pool).await.unwrap();
    assert_eq!(saves(&one, None, 1, json!({})).await.status, 403);
    assert_eq!(saves(&one, Some(p.other_club), 0, json!({})).await.status, 403);
    assert_eq!(saves(&one, Some(p.club), 0, json!({ "color": "#14532d" })).await.status, 200);
    assert_eq!(read(&p, None).await["look"]["picture"], json!(picture));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_the_coach_can_agree_and_another_word_ends_it(pool: PgPool) {
    let p = place(pool).await;
    let person = async |permissions: &[&str]| {
        let it = with_person(&p.app, permissions).await;
        let id: Uuid = it.get("/v1/session").await.body["id"].as_str().unwrap().parse().unwrap();
        (it, id)
    };
    let (own, own_id) = person(&["schedule.own"]).await;
    let (planner, _) = person(&["schedule.read", "schedule.write"]).await;
    let (stranger, _) = person(&["schedule.own"]).await;
    let coach = Uuid::now_v7();
    sqlx::query("INSERT INTO bookings.instructor (id, name, staff_user_id) VALUES ($1, 'Ana de Brandt', $2)")
        .bind(coach)
        .bind(own_id)
        .execute(&p.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO bookings.instructor_club (instructor_id, club_id) VALUES ($1, $2)").bind(coach).bind(p.club).execute(&p.app.pool).await.unwrap();
    let path = format!("/v1/instructors/{coach}/members");
    let put = async |by: &Client, body: Value| by.send("PUT", &path, Some(body)).await;

    let first = own.get(&path).await.body;
    assert_eq!(
        (&first["name"], &first["yours"], &first["agreed_at"], &first["adult"], &first["club_shows"]),
        (&json!("Ana B."), &json!(true), &Value::Null, &Value::Null, &json!(false))
    );
    assert_eq!(stranger.get(&path).await.status, 404);
    assert_eq!(put(&stranger, json!({ "version": 1, "text": "x" })).await.status, 404);

    // Nobody says how old they are themselves, and without it there is no yes.
    assert_eq!(put(&own, json!({ "version": 1, "text": "I teach yoga.", "adult": true })).await.status, 403);
    assert_eq!(put(&own, json!({ "version": 1, "text": "I teach yoga.", "agrees": true })).await.status, 409);
    let said = put(&planner, json!({ "version": 1, "text": "I teach yoga.", "adult": true })).await;
    assert_eq!(
        (said.status.as_u16(), &said.body["adult"], &said.body["agreed_at"], &said.body["yours"]),
        (200, &json!(true), &Value::Null, &json!(false)),
        "{}",
        said.body
    );

    // Neither somebody who runs the schedule, nor an administrator, nor a key can say yes for them.
    let (administrator, _) = person(harbor::auth::PERMISSIONS).await;
    let key = with_key(&p.app, harbor::auth::PERMISSIONS).await;
    for by in [&planner, &administrator, &key] {
        let r = put(by, json!({ "version": 2, "text": "I teach yoga.", "agrees": true })).await;
        assert_eq!((r.status.as_u16(), &r.body["detail"]), (403, &json!("Only the coach can agree to this, signed in as themself.")));
    }
    assert_eq!(put(&own, json!({ "version": 1, "text": "I teach yoga.", "agrees": true })).await.status, 412);
    assert_eq!(put(&own, json!({ "version": 2, "text": "a".repeat(241), "agrees": true })).await.status, 422);
    assert_eq!(put(&own, json!({ "version": 2, "text": "  ", "agrees": true })).await.status, 422);
    let yes = put(&own, json!({ "version": 2, "text": "I teach yoga.", "agrees": true, "with_photo": true })).await;
    // There is no photo yet, so none was agreed to.
    assert_eq!((yes.status.as_u16(), yes.body["agreed_at"].is_string(), &yes.body["with_photo"]), (200, true, &json!(false)), "{}", yes.body);

    // The same words leave the yes alone, and others end it.
    let same = put(&planner, json!({ "version": 3, "text": "I teach yoga." })).await.body;
    assert_eq!((&same["version"], &same["agreed_at"]), (&json!(3), &yes.body["agreed_at"]));
    let other = put(&planner, json!({ "version": 3, "text": "Teaches yoga." })).await.body;
    assert_eq!((&other["version"], &other["agreed_at"]), (&json!(4), &Value::Null));

    // So does another photo, which the coach can send as well.
    put(&own, json!({ "version": 4, "text": "I teach yoga.", "agrees": true })).await;
    let mut r = axum::http::Request::builder().method("PUT").uri(format!("/v1/instructors/{coach}/photo"));
    for (n, v) in &own.headers {
        r = r.header(n, v);
    }
    let sent = tower::ServiceExt::oneshot(harbor::app::router(p.app.clone()), r.body(axum::body::Body::from(common::phone_picture())).unwrap()).await.unwrap();
    assert_eq!(sent.status(), 204);
    let now = own.get(&path).await.body;
    assert_eq!((&now["has_photo"], &now["agreed_at"]), (&json!(true), &Value::Null));
    assert_eq!(own.get(&format!("/v1/instructors/{coach}/photo")).await.status, 200);
    let both = put(&own, json!({ "version": now["version"], "text": "I teach yoga.", "agrees": true, "with_photo": true })).await.body;
    assert_eq!(both["with_photo"], true);

    // It is taken back at any time, and ends with the sign-in it came from.
    let gone = put(&own, json!({ "version": both["version"], "text": "I teach yoga.", "agrees": false })).await.body;
    assert_eq!((&gone["agreed_at"], &gone["with_photo"]), (&Value::Null, &json!(false)));
    let again = put(&own, json!({ "version": gone["version"], "text": "I teach yoga.", "agrees": true })).await.body;
    let left = json!({ "name": "Ana de Brandt", "club_ids": [p.club], "left": true });
    let as_planner = Client { app: p.app.clone(), headers: planner.headers.clone() };
    let gone = as_planner.with("if-match", &format!("\"{}\"", again["version"])).send("PUT", &format!("/v1/instructors/{coach}"), Some(left)).await;
    assert_eq!(gone.status, 200, "{}", gone.body);
    assert_eq!(planner.get(&path).await.body["agreed_at"], Value::Null);

    let kept: Vec<String> =
        sqlx::query_scalar("SELECT action FROM platform.audit_log WHERE subject_type = 'instructor' AND action LIKE 'instructor.members%' ORDER BY id")
            .fetch_all(&p.app.pool)
            .await
            .unwrap();
    let short: Vec<&str> = kept.iter().map(|k| k.trim_start_matches("instructor.members_")).collect();
    assert_eq!(short, ["changed", "agreed", "ended", "agreed", "agreed", "ended", "agreed"]);
}
