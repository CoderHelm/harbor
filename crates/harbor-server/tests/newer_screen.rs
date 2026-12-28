//! The release before works on beside a database that already has screens at the entrance.
#![allow(clippy::unwrap_used)]

mod common;

use common::Client;
use common::desk::place;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_release_before_reads_a_screen_and_never_takes_it_for_a_door(pool: PgPool) {
    let p = place(pool).await;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO access.machine (id, club_id, point_id, name, kind, screen_key_hash, paired_at, last_seen_at, pair_hash, pair_expires_at)
         VALUES ($1, $2, $3, 'Tablet', 'screen', $4, now(), now() - interval '3 days', $5, now() + interval '5 minutes')",
    )
    .bind(id)
    .bind(p.club)
    .bind(p.desk)
    .bind(harbor::auth::hash("hbs_key"))
    .bind(harbor::auth::hash("ABCD-EFGH-JKLM"))
    .execute(&p.app.pool)
    .await
    .unwrap();
    let list = p.staff.get("/v1/access/machines").await;
    assert_eq!((list.status.as_u16(), &list.body[0]["kind"], &list.body[0]["kind_name"]), (200, &json!("screen"), &json!("Screen at the entrance")));
    println!("listed as {}", list.body[0]["state"]);
    let floor = p.staff.get(&format!("/v1/desk/floor?club_id={}", p.club)).await;
    println!("floor {} {}", floor.status, floor.body["not_working"]);
    assert_eq!(floor.status, 200);
    let setup = p.staff.get("/v1/setup").await;
    println!("setup {}", setup.status);
    assert_eq!(setup.status, 200, "{}", setup.body);

    let key = Client::new(&p.app).with("x-harbor-machine", "hbs_key");
    assert_eq!(key.get("/v1/machine/allow-list").await.status, 401);
    assert_eq!(key.send("POST", "/v1/machine/check", Some(json!({ "text": "x" }))).await.status, 401);
    let pair = Client::new(&p.app).with("x-harbor-pair", "ABCD-EFGH-JKLM").send("POST", "/v1/machine/pair", None).await;
    println!("pairing answers {}", pair.status);
    assert!(!pair.status.is_success());
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.machine WHERE key_hash IS NOT NULL").await, 0);

    assert_eq!(p.post(&format!("/v1/access/machines/{id}/code"), json!({})).await.status, 201);
    assert_eq!(p.post(&format!("/v1/access/machines/{id}/switch-off"), json!({ "reason": "Lost" })).await.status, 200);
}
