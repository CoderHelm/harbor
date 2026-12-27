//! Selling and freezing, changing a membership, and going against the terms are three rights.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::club::{ADA, BEN, CAM, Club, FAMILY, NORTH, SOLO, day, open};
use common::{Browser, app, with_key, with_person};
use harbor::db;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// The same club, with somebody else at the desk.
async fn desk(c: &Club, permissions: &[&str]) -> Club {
    let all: Vec<&str> = ["people.read", "memberships.read"].into_iter().chain(permissions.iter().copied()).collect();
    Club { app: c.app.clone(), pool: c.pool.clone(), desk: with_person(&c.app, &all).await }
}

fn sale(holder: &str, over: Value) -> Value {
    let mut ask = json!({ "plan_id": SOLO, "club_id": NORTH, "holder_id": holder, "payer_id": holder, "starts_on": day(0), "reason": "Walked in" });
    ask.as_object_mut().unwrap().extend(over.as_object().unwrap().clone());
    ask
}

async fn undo(c: &Club, made: &Value) -> u16 {
    c.post(&format!("/v1/membership-changes/{}/undo", made["id"].as_str().unwrap()), made["version"].as_i64(), json!({})).await.status.as_u16()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_may_sell_and_freeze_may_not_change_the_terms(pool: PgPool) {
    let c = open(pool).await;
    let front = desk(&c, &["memberships.sell"]).await;
    let sold = front.post("/v1/memberships", None, sale(BEN, json!({}))).await;
    assert_eq!(sold.status, 201, "{}", sold.body);
    let own = sale(CAM, json!({ "price_minor": 100, "price_reason": "staff_override" }));
    // Seeing what it would cost is no sale.
    assert_eq!(front.post("/v1/memberships/preview", None, own.clone()).await.status, 200);
    assert_eq!(front.post("/v1/memberships", None, own.clone()).await.status, 403, "a price of their own");
    assert_eq!(c.post("/v1/memberships", None, own).await.status, 201);

    let id = c.old(FAMILY, ADA, 12900, -30, None).await;
    let frozen = front.change(&id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(2), "until": day(9) })).await;
    assert_eq!(frozen.status, 201, "{}", frozen.body);
    assert_eq!(undo(&front, &frozen.body).await, 200);
    for change in [
        json!({ "kind": "cancel" }),
        json!({ "kind": "cool_off" }),
        json!({ "kind": "price", "price_minor": 1, "price_reason": "staff_override" }),
        json!({ "kind": "change_plan", "plan_id": SOLO }),
        json!({ "kind": "add_person", "person_id": BEN }),
        json!({ "kind": "free_days", "until": day(9) }),
        json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(2), "until": day(9), "fee_minor": 5000 }),
    ] {
        assert_eq!(front.change(&id, change.clone()).await.status, 403, "{change}");
    }
    let ended = c.change(&id, json!({ "kind": "cancel" })).await;
    assert_eq!(ended.status, 201, "{}", ended.body);
    assert_eq!(undo(&front, &ended.body).await, 404, "what they may not do they may not take back");
    assert_eq!(undo(&c, &ended.body).await, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_may_change_the_terms_does_not_sell_by_that(pool: PgPool) {
    let c = open(pool).await;
    let changes = desk(&c, &["memberships.write"]).await;
    let id = c.old(FAMILY, ADA, 12900, -30, None).await;
    assert_eq!(changes.post("/v1/memberships", None, sale(BEN, json!({}))).await.status, 403);
    assert_eq!(changes.change(&id, json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(2), "until": day(9) })).await.status, 403);
    assert_eq!(changes.change(&id, json!({ "kind": "cancel" })).await.status, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn going_against_the_terms_is_for_a_person_who_may(pool: PgPool) {
    let c = open(pool).await;
    let id = c.old(SOLO, ADA, 4900, -200, Some(100)).await;
    let early = json!({ "kind": "cancel", "last_day": day(40) });
    let anyway = json!({ "kind": "cancel", "last_day": day(40), "waive": true });
    let strict = desk(&c, &["memberships.sell", "memberships.write"]).await;
    assert_eq!(strict.change(&id, early.clone()).await.status, 409, "the terms are said first");
    let refused = strict.change(&id, anyway.clone()).await;
    assert_eq!(refused.status, 403);
    assert!(refused.body["detail"].as_str().unwrap().contains("exceptions"), "{}", refused.body);

    // No key is given it, and one that has it in the database is refused all the same.
    let ada = Browser::staff(&c.app, "grace@example.com", &[("Administrator", None)]).await;
    for never in harbor::auth::NEVER_FOR_A_KEY {
        assert_eq!(ada.post("/v1/keys", json!({ "name": "Robot", "permissions": [never] })).await.status, 422, "{never}");
    }
    let robot = Club { app: c.app.clone(), pool: c.pool.clone(), desk: with_key(&c.app, &["memberships.read", "memberships.write"]).await };
    sqlx::query("UPDATE platform.api_key SET permissions = permissions || '{memberships.except}'").execute(&c.pool).await.unwrap();
    assert_eq!(robot.change(&id, anyway.clone()).await.status, 403);
    assert_eq!(c.count("SELECT count(*) FROM memberships.membership_change").await, 0);
    assert_eq!(c.change(&id, anyway).await.status, 201);
}

type Held = BTreeMap<String, BTreeSet<String>>;

/// What each role, key and visit of support may do.
async fn held(pool: &PgPool) -> Held {
    let sql = "SELECT 'role ' || name, permissions FROM platform.role UNION ALL SELECT 'key ' || name, permissions FROM platform.api_key
               UNION ALL SELECT 'support', permissions FROM platform.help_grant";
    let rows: Vec<(String, Vec<String>)> = sqlx::query_as(sql).fetch_all(pool).await.unwrap();
    rows.into_iter()
        .map(|(name, all)| {
            let set: BTreeSet<String> = all.iter().cloned().collect();
            assert_eq!(set.len(), all.len(), "{name} has something twice");
            (name, set)
        })
        .collect()
}

fn role(held: &Held, name: &str) -> Vec<&'static str> {
    let new = ["memberships.sell", "memberships.write", "memberships.except", "billing.books"];
    new.into_iter().filter(|p| held[name].contains(*p)).collect()
}

#[sqlx::test(migrations = false)]
async fn an_update_leaves_everybody_what_they_could_do(pool: PgPool) {
    let changes: Vec<_> = db::MIGRATIONS.iter().filter(|m| m.version < 55).cloned().collect();
    sqlx::migrate::Migrator::with_migrations(changes).run(&pool).await.unwrap();
    let someone = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.staff_user (id, email, name) VALUES ($1, 'kai@example.com', 'Kai Rowe')").bind(someone).execute(&pool).await.unwrap();
    // Every mix of the permissions that are split, in roles and in keys.
    let old = ["people.read", "memberships.read", "memberships.write", "billing.read", "billing.write"];
    for n in 1..32usize {
        let mix: Vec<&str> = old.iter().enumerate().filter(|(bit, _)| n & (1 << bit) != 0).map(|(_, p)| *p).collect();
        sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ($1, $2)").bind(format!("Mix {n}")).bind(&mix).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO platform.api_key (id, name, key_prefix, key_hash, permissions) VALUES ($1, $2, 'hbr_test', $2, $3)")
            .bind(Uuid::now_v7())
            .bind(format!("Mix {n}"))
            .bind(&mix)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO platform.help_grant (id, staff_user_id, permissions, made_by, until) VALUES ($1, $2, '{memberships.read,memberships.write}', '{}', now() + interval '1 hour')")
        .bind(Uuid::now_v7())
        .bind(someone)
        .execute(&pool)
        .await
        .unwrap();
    let before = held(&pool).await;
    db::migrate(&pool).await.unwrap();
    let after = held(&pool).await;

    assert_eq!(before.len(), after.len());
    for (name, had) in &before {
        let has = &after[name];
        assert!(has.is_superset(had), "{name} lost something");
        // Nothing new but the parts of what they had. For a key and for support, no exceptions.
        let mut may: BTreeSet<String> = had.clone();
        if had.contains("memberships.write") {
            may.insert("memberships.sell".into());
            if name.starts_with("role ") {
                may.insert("memberships.except".into());
            }
        }
        if name.starts_with("role ") && had.contains("billing.read") && had.contains("billing.write") {
            may.insert("billing.books".into());
        }
        // Working on the bills of a club takes seeing them, and whoever sees them sees those of each member.
        if name.starts_with("role ") && had.contains("billing.write") {
            may.insert("billing.read".into());
        }
        if may.contains("billing.read") {
            may.insert("accounts.read".into());
            if name.starts_with("role ") {
                may.insert("reports.read".into());
            }
        }
        // The one thing an update adds: a coach may say that they are away themselves. It is about their own classes only,
        // and gives none of them to anybody, so nobody has to be asked first.
        if name == "role Coach" {
            may.insert("schedule.away".into());
        }
        assert_eq!(has, &may, "{name}");
    }
    let offered: Vec<(String, Vec<String>)> =
        sqlx::query_as("SELECT name, offered FROM platform.role WHERE offered <> '{}' ORDER BY name").fetch_all(&pool).await.unwrap();
    let offered: Vec<_> = offered.iter().map(|(name, more)| (name.as_str(), more.join(" "))).collect();
    assert_eq!(
        offered,
        [("Club manager", "export.read".to_string()), ("Front desk", "memberships.sell".to_string()), ("Schedule manager", "reports.read".to_string())]
    );
    let away: Vec<(String, String)> =
        sqlx::query_as("SELECT name, array_to_string(offered_away, ' ') FROM platform.role WHERE offered_away <> '{}' ORDER BY name")
            .fetch_all(&pool)
            .await
            .unwrap();
    let away: Vec<_> = away.iter().map(|(name, gone)| (name.as_str(), gone.as_str())).collect();
    assert_eq!(
        away,
        [
            ("Front desk", "billing.read reports.read content.read"),
            ("Member services", "billing.read billing.books reports.read content.read"),
            ("Read only", "billing.read reports.read"),
            ("Schedule manager", "content.read"),
        ]
    );

    // Either answer ends the question.
    let app = app(pool.clone());
    let ada = Browser::staff(&app, "ada@example.com", &[("Administrator", None)]).await;
    let roles = ada.get("/v1/roles").await.body;
    let desk = roles["roles"].as_array().unwrap().iter().find(|r| r["name"] == "Front desk").unwrap().clone();
    assert_eq!((&desk["offered"], &desk["offered_away"]), (&json!(["memberships.sell"]), &json!(["billing.read", "reports.read", "content.read"])));
    let same = json!({ "name": desk["name"], "about": desk["about"], "permissions": desk["permissions"] });
    let kept = ada.send("PUT", &format!("/v1/roles/{}", desk["id"].as_str().unwrap()), desk["version"].as_i64(), Some(same)).await;
    assert_eq!((kept.status.as_u16(), &kept.body["offered"], &kept.body["offered_away"]), (200, &json!([]), &json!([])), "{}", kept.body);
}

#[sqlx::test(migrations = false)]
async fn a_new_organization_begins_with_a_desk_that_sells(pool: PgPool) {
    db::migrate(&pool).await.unwrap();
    let has = held(&pool).await;
    assert_eq!(role(&has, "role Front desk"), ["memberships.sell"]);
    assert_eq!(role(&has, "role Club manager"), ["memberships.sell", "memberships.write", "memberships.except", "billing.books"]);
    assert_eq!(role(&has, "role Member services"), ["memberships.sell", "memberships.write"]);
    assert_eq!(role(&has, "role Finance"), ["billing.books"]);
    assert_eq!(role(&has, "role Read only"), [""; 0]);
    for name in ["Front desk", "Member services", "Read only"] {
        let has = &has[&format!("role {name}")];
        assert!(has.contains("accounts.read") && !has.contains("billing.read"), "{name}");
    }
    let reports: BTreeSet<&str> = has.iter().filter(|(_, may)| may.contains("reports.read")).map(|(name, _)| name.as_str()).collect();
    assert_eq!(reports, BTreeSet::from(["role Club manager", "role Finance", "role Schedule manager"]));
    let exports: Vec<&str> = has.iter().filter(|(_, may)| may.contains("export.read")).map(|(name, _)| name.as_str()).collect();
    assert_eq!(exports, ["role Club manager"]);
    let offered: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.role WHERE offered <> '{}' OR offered_away <> '{}'").fetch_one(&pool).await.unwrap();
    assert_eq!(offered, 0);
}
