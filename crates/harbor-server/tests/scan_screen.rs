//! What a scan says on a screen that stands apart from the desk.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, id, member, place};
use common::{Client, Reply, with_person};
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

/// A screen that nobody is signed in at: its id and its key.
async fn paired(p: &Place, name: &str) -> (Uuid, String) {
    let made = p.made("/v1/access/machines", json!({ "point_id": p.desk, "name": name, "kind": "screen" })).await;
    let r = pair(p, "/v1/machine/screen/pair", &made).await;
    assert_eq!((r.status.as_u16(), &r.body["name"], &r.body["machine_id"]), (200, &json!(name), &made["machine_id"]), "{}", r.body);
    (r.body["machine_id"].as_str().unwrap().parse().unwrap(), r.body["key"].as_str().unwrap().into())
}

async fn pair(p: &Place, path: &str, made: &Value) -> Reply {
    Client::new(&p.app).with("x-harbor-pair", made["code"].as_str().unwrap()).send("POST", path, None).await
}

async fn at_entrance(p: &Place, key: &str, text: &str) -> Reply {
    Client::new(&p.app).with("x-harbor-machine", key).send("POST", "/v1/machine/screen/scan", Some(json!({ "text": text }))).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_screen_nobody_is_signed_in_at_hears_one_word_and_a_first_name(pool: PgPool) {
    let p = place(pool).await;
    for (who, card) in [(p.ada, "TW0001"), (p.leo, "TW0002")] {
        p.made(&format!("/v1/people/{who}/cards"), json!({ "value": card })).await;
    }
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let (screen, key) = paired(&p, "Tablet at the entrance").await;

    let yes = at_entrance(&p, &key, "TW0001").await;
    assert_eq!((yes.status.as_u16(), yes.body), (200, json!({ "answer": "yes", "first_name": "Ada" })));
    // Sent twice, it is one visit, written down with the name of the screen.
    assert_eq!(at_entrance(&p, &key, "TW0001").await.body["answer"], "yes");
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry").await, 1);
    let actor: Value = p.one("SELECT actor FROM access.entry").await;
    assert_eq!(actor, json!({ "kind": "machine", "id": screen, "name": "Tablet at the entrance" }));

    // Whoever is blocked hears no reason there, and stands in line at the desk.
    let block = json!({ "scope": ["enter"], "reason": "Took a towel" });
    assert_eq!(p.staff.send("POST", &format!("/v1/people/{}/blocks", p.ada), Some(block)).await.status, 201);
    for (card, name) in [("TW0001", "Ada"), ("TW0002", "Leo")] {
        assert_eq!(at_entrance(&p, &key, card).await.body, json!({ "answer": "no", "first_name": name }));
    }
    let floor = p.staff.get(&format!("/v1/desk/floor?club_id={}", p.club)).await.body;
    assert_eq!(floor["waiting"].as_array().unwrap().len(), 2, "{floor}");
    assert_eq!((&floor["machines"], &floor["not_working"]), (&json!(0), &json!([])));

    // No reading of a code that is nobody's says anything about anybody.
    let nobody = at_entrance(&p, &key, "HB1ABCDEF").await.body;
    assert_eq!((&nobody["answer"], &nobody["first_name"]), (&json!("again"), &Value::Null));
    assert_eq!(at_entrance(&p, &key, " ").await.status, 422);

    let list = async || p.staff.get("/v1/access/machines").await.body;
    assert_eq!((&list().await[0]["kind"], &list().await[0]["state"]), (&json!("screen"), &json!("connected")));
    // Switched off for the night it is quiet, and that is no fault of the desk.
    let quiet = "UPDATE access.machine SET last_seen_at = now() - interval '3 days'";
    sqlx::query(quiet).execute(&p.app.pool).await.unwrap();
    assert_eq!(list().await[0]["state"], "quiet");
    assert_eq!(p.staff.get(&format!("/v1/desk/floor?club_id={}", p.club)).await.body["not_working"], json!([]));
    let looks = async || Client::new(&p.app).with("x-harbor-machine", &key).get("/v1/machine/screen").await;
    let r = looks().await;
    assert_eq!((r.status.as_u16(), r.body), (200, json!({ "card_lengths": [] })), "it says nothing about anybody");
    assert_eq!(list().await[0]["state"], "connected");

    assert_eq!(p.post(&format!("/v1/access/machines/{screen}/switch-off"), json!({ "reason": "Lost" })).await.status, 200);
    assert_eq!(at_entrance(&p, &key, "TW0001").await.status, 401);
    assert_eq!(looks().await.status, 401);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.machine WHERE screen_key_hash IS NOT NULL").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_key_of_a_screen_opens_nothing_else(pool: PgPool) {
    let p = place(pool).await;
    let (screen, key) = paired(&p, "Tablet").await;
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let (mut asked, mut machines) = (0, 0);
    for (path, methods) in spec["paths"].as_object().unwrap() {
        let mut real = String::new();
        for part in path.split('/').skip(1) {
            real.push('/');
            real.push_str(&if part.starts_with('{') { if path.contains("machines") { screen } else { p.ada }.to_string() } else { part.to_string() });
        }
        for (method, what) in methods.as_object().unwrap() {
            if ["scanAtEntrance", "readEntrance"].contains(&what["operationId"].as_str().unwrap()) {
                continue;
            }
            let method = method.to_uppercase();
            let (path, body) = if method == "GET" {
                (format!("{real}?club_id={}&text=Ada", p.club), None)
            } else {
                (real.clone(), Some(json!({ "club_id": p.club, "text": "TW0001" })))
            };
            let with = Client::new(&p.app)
                .with("x-harbor-machine", &key)
                .with("x-api-key", &key)
                .with("x-harbor-key", &key)
                .with("authorization", &format!("Bearer {key}"));
            let r = with.send(&method, &path, body.clone()).await;
            if path.starts_with("/v1/machine/") {
                assert_eq!(r.status, 401, "{method} {path}: {}", r.body);
                machines += 1;
            } else if r.status.is_success() || r.status.is_redirection() {
                // What anybody may read is not opened by the key.
                let without = Client::new(&p.app).send(&method, &path, body).await;
                assert_eq!(r.status, without.status, "{method} {path} answers the key of a screen: {}", r.body);
            }
            assert!(!r.status.is_server_error(), "{method} {path}: {}", r.body);
            asked += 1;
        }
    }
    assert!(asked > 400 && machines == 6, "{asked} routes, {machines} of machines");
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_screen_stays_a_screen_and_at_its_own_club(pool: PgPool) {
    let p = place(pool).await;
    // The code of a screen makes no door, and the code of a door makes no screen. Each still works where it belongs.
    for (kind, wrong, right) in [("screen", "/v1/machine/pair", "/v1/machine/screen/pair"), ("door", "/v1/machine/screen/pair", "/v1/machine/pair")] {
        let made = p.made("/v1/access/machines", json!({ "point_id": p.desk, "name": kind, "kind": kind })).await;
        assert_eq!(pair(&p, wrong, &made).await.status, 401, "{kind}");
        assert_eq!(pair(&p, right, &made).await.status, 200, "{kind}");
        assert_eq!(pair(&p, right, &made).await.status, 401, "{kind}: a code works once");
    }
    // The program before this one keeps every key in the one place, and the database does not let it do so for a screen.
    let before = "UPDATE access.machine SET key_hash = 'x', pair_hash = NULL, paired_at = now() WHERE kind = 'screen'";
    assert!(sqlx::query(before).execute(&p.app.pool).await.unwrap_err().to_string().contains("machine_key_of_its_kind"));

    // A name a program sends beside the scan changes nothing: the club is the one of the screen.
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    member(&p.app.pool, p.ada, &[p.ada], p.other_club, p.plan, "active").await;
    let (_, key) = paired(&p, "Tablet").await;
    let sent = json!({ "text": "TW0001", "club_id": p.other_club, "seen_by": "staff" });
    let r = Client::new(&p.app).with("x-harbor-machine", &key).send("POST", "/v1/machine/screen/scan", Some(sent)).await;
    assert!(r.status == 422 || r.body["answer"] == "no", "{}", r.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry WHERE let_in").await, 0);

    // A program with an API key makes no screens and ends none.
    let by_key = p.by_key().await;
    let new = json!({ "point_id": p.desk, "name": "x", "kind": "screen" });
    assert_eq!(by_key.post("/v1/access/machines", new).await.status, 403);

    // Somebody who tries number after number is stopped.
    let mut refused = 0;
    for n in 0..250 {
        refused += u32::from(at_entrance(&p, &key, &format!("ZZ{n:04}")).await.status == 429);
    }
    assert!(refused > 0);
}
