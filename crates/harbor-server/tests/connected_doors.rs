//! Doors and the front desk while another system decides who may come in.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::front::{Front, connected};
use common::{Client, Reply, program};
use harbor::connected::command::due;
use harbor_core::acting::faults::Fault;
use harbor_core::acting::pretend::{Membership, Person, System};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// Ada carries the card TW0007 in both systems. Only the invented one has a membership for her, so a yes is never Harbor's own.
fn system() -> System {
    let mut s = System::default();
    s.people.insert("P1".into(), Person { card: Some("TW0007".into()), ..Default::default() });
    s.people.insert("P2".into(), Person::default());
    let gold = Membership {
        person: "P1".into(),
        plan: "gold".into(),
        starts_on: "2020-01-01".parse().unwrap(),
        ends_on: None,
        frozen: None,
        mark: None,
        made_at: Default::default(),
    };
    s.memberships.insert("M1".into(), gold);
    s
}

async fn follows(f: &Front, sql: &str) {
    let mut tx = f.pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.replace("{ada}", &f.ada.to_string()).replace("{club}", &f.club.to_string()))).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

async fn club(pool: PgPool) -> Front {
    let f = connected(pool, &["access"]).await;
    f.faults(system(), &[]).await;
    follows(&f, "INSERT INTO people.person_external_ref (id, person_id, system, value) VALUES (gen_random_uuid(), '{ada}', 'card', 'TW0007')").await;
    f
}

/// The copy says that Ada has a plan here as well.
async fn copied_plan(f: &Front) {
    follows(
        f,
        "INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ('20000000-0000-7000-8000-000000000001', 'Gold', 'monthly');
         INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ('50000000-0000-7000-8000-000000000001', '{ada}', '{club}', 'USD');
         INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on)
           VALUES ('60000000-0000-7000-8000-000000000001', '50000000-0000-7000-8000-000000000001', '20000000-0000-7000-8000-000000000001', '{club}', 'active', '2020-01-01');
         INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on)
           VALUES (gen_random_uuid(), '60000000-0000-7000-8000-000000000001', '{ada}', 'holder', '2020-01-01');",
    )
    .await;
}

async fn scan(f: &Front, text: &str) -> Reply {
    let got = f.boss.send("POST", "/v1/desk/scan", Some(json!({ "club_id": f.club, "text": text }))).await;
    assert_eq!(got.status, 200, "{}", got.body);
    got
}

fn says(r: &Reply) -> (Value, Value, Value) {
    let (card, entry) = (&r.body["card"]["decision"], &r.body["entry"]);
    let decision = if card.is_null() { entry } else { card };
    (entry["let_in"].clone(), decision["reason"].clone(), r.body["said"]["by"].clone())
}

/// A door, paired as in a club.
async fn door(f: &Front) -> Client {
    let point: Uuid = sqlx::query_scalar("INSERT INTO access.point (id, club_id, name, kind) VALUES (gen_random_uuid(), $1, 'Front', 'door') RETURNING id")
        .bind(f.club)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO access.machine (id, club_id, point_id, name, kind, key_hash, paired_at) VALUES (gen_random_uuid(), $1, $2, 'Front door', 'door', $3, now())")
        .bind(f.club)
        .bind(point)
        .bind(harbor::auth::hash("hbm_test"))
        .execute(&f.pool)
        .await
        .unwrap();
    Client::new(&f.app).with("x-harbor-machine", "hbm_test")
}

async fn at_door(door: &Client, text: &str) -> Value {
    let got = door.send("POST", "/v1/machine/check", Some(json!({ "text": text }))).await;
    assert_eq!(got.status, 200, "{}", got.body);
    got.body["decision"].clone()
}

/// Waits for what was sent without anybody waiting for it.
async fn visits(f: &Front, many: usize) -> usize {
    for _ in 0..50 {
        if f.system().await.other.visits.len() >= many {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    f.system().await.other.visits.len()
}

#[sqlx::test]
async fn the_other_system_decides_who_comes_in(pool: PgPool) {
    let f = club(pool).await;
    let first = scan(&f, "TW0007").await;
    assert_eq!(says(&first), (json!(true), json!("ok"), json!("current_system")), "{}", first.body);
    assert_eq!(visits(&f, 1).await, 1, "the visit is written there as well");
    scan(&f, "TW0007").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(visits(&f, 1).await, 1, "a second scan a moment later is the same visit");

    let mut s = system();
    s.memberships.clear();
    f.faults(s, &[]).await;
    sqlx::query("DELETE FROM access.asked").execute(&f.pool).await.unwrap();
    let door = door(&f).await;
    let no = at_door(&door, "TW0007").await;
    assert_eq!((&no["allowed"], &no["words"]), (&json!(false), &json!("Please ask at the desk.")), "a door says no more than that");
}

#[sqlx::test]
async fn a_code_of_the_other_system_opens_here(pool: PgPool) {
    let f = club(pool).await;
    let code = format!("PT{}.P1", chrono::Utc::now().timestamp());
    assert_eq!(says(&scan(&f, &code).await).0, json!(true));
    let door = door(&f).await;
    assert_eq!(at_door(&door, &code).await["allowed"], json!(true));

    let mut s = system();
    s.people.insert("P9".into(), Person { card: Some("NEW9".into()), ..Default::default() });
    f.faults(s, &[]).await;
    assert_eq!(at_door(&door, "NEW9").await["reason"], json!("not_here_yet"));
    assert_eq!(at_door(&door, "NOBODY").await["reason"], json!("unknown"));
}

#[sqlx::test]
async fn no_answer_is_never_a_no(pool: PgPool) {
    let f = club(pool).await;
    copied_plan(&f).await;
    let door = door(&f).await;
    // More than one scan needs, because the visit of the scan before may still be on its way and meets them too.
    for fault in [Fault::Down, Fault::LostOnTheWay, Fault::Nonsense, Fault::BadGateway, Fault::WrongKey] {
        sqlx::query("UPDATE platform.connected SET missed = 0, quiet_until = NULL").execute(&f.pool).await.unwrap();
        f.next(&[fault; 6]).await;
        assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true), "{fault:?}");
    }
    sqlx::query("UPDATE platform.connected SET missed = 0, quiet_until = NULL").execute(&f.pool).await.unwrap();
    f.next(&[Fault::Down; 6]).await;
    let got = scan(&f, "TW0007").await;
    assert_eq!(says(&got), (json!(true), json!("ok"), json!("copy")));

    // The copy is too old, or the club wants the desk to look.
    for sql in ["UPDATE platform.import_batch SET finished_at = now() - interval '49 hours'", "UPDATE platform.connected SET without_answer = 'desk'"] {
        sqlx::raw_sql(sql).execute(&f.pool).await.unwrap();
        sqlx::query("UPDATE platform.connected SET missed = 0, quiet_until = NULL").execute(&f.pool).await.unwrap();
        f.next(&[Fault::Down; 6]).await;
        let no = at_door(&door, "TW0007").await;
        assert!(no["reason"] == "copy_old" || no["reason"] == "ask_desk", "{no}");
    }
}

#[sqlx::test]
async fn after_three_silences_nobody_waits_for_a_while(pool: PgPool) {
    let f = club(pool).await;
    copied_plan(&f).await;
    let door = door(&f).await;
    f.next(&[Fault::Down; 12]).await;
    for _ in 0..4 {
        assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true));
    }
    f.next(&[]).await;
    assert_eq!(says(&scan(&f, "TW0007").await).2, json!("copy"), "it would answer again, and is not asked yet");
    sqlx::query("UPDATE platform.connected SET quiet_until = now()").execute(&f.pool).await.unwrap();
    assert_eq!(says(&scan(&f, "TW0007").await).2, json!("current_system"), "and then it is asked again");
}

#[sqlx::test]
async fn a_wrong_person_never_comes_in(pool: PgPool) {
    let f = club(pool).await;
    copied_plan(&f).await;
    let door = door(&f).await;
    // The card is somebody else's there now.
    let mut s = system();
    s.people.get_mut("P1").unwrap().card = None;
    s.people.get_mut("P2").unwrap().card = Some("TW0007".into());
    f.faults(s.clone(), &[]).await;
    assert_eq!(at_door(&door, "TW0007").await["reason"], json!("two_people"));
    // It was ended there.
    s.people.get_mut("P2").unwrap().card = None;
    f.faults(s, &[]).await;
    assert_eq!(at_door(&door, "TW0007").await["reason"], json!("card_ended"));
    // She is blocked here, whatever they say there.
    f.faults(system(), &[]).await;
    assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true));
    sqlx::query("INSERT INTO people.block (id, person_id, club_id, scope, reason, starts_on, made_by) VALUES (gen_random_uuid(), $1, NULL, '{enter}', 'Took a towel.', '2020-01-01', '{}')")
        .bind(f.ada)
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(at_door(&door, "TW0007").await["words"], json!("Please ask at the desk."));
    assert_eq!(says(&scan(&f, "TW0007").await).1, json!("blocked"));
}

#[sqlx::test]
async fn a_visit_reaches_the_other_system_when_it_is_back(pool: PgPool) {
    let f = club(pool).await;
    copied_plan(&f).await;
    let door = door(&f).await;
    f.next(&[Fault::Down]).await;
    let entry = json!([{ "id": Uuid::now_v7(), "sequence": 1, "person_id": f.ada, "let_in": true, "how": "card", "reason": "ok", "words": "Gold", "offline": true, "happened_at": chrono::Utc::now() }]);
    for _ in 0..2 {
        assert_eq!(door.send("POST", "/v1/machine/entries", Some(entry.clone())).await.status, 200);
    }
    for _ in 0..50 {
        let tries: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.command").fetch_one(&f.pool).await.unwrap();
        if tries == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(visits(&f, 0).await, 0);
    assert!(f.boss.get("/v1/requests?open=true").await.body.as_array().unwrap().iter().all(|r| r["state"] == "checking"), "nobody has to do anything yet");
    f.pass(11).await;
    due(&program(&f.app).await).await.unwrap();
    assert_eq!(visits(&f, 1).await, 1);
}

#[sqlx::test]
async fn doors_go_on_through_a_switch(pool: PgPool) {
    let f = club(pool).await;
    copied_plan(&f).await;
    let door = door(&f).await;
    assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true));
    sqlx::raw_sql("UPDATE platform.connected SET holding_until = now() + interval '1 minute'; DELETE FROM access.asked").execute(&f.pool).await.unwrap();
    assert_eq!(says(&scan(&f, "TW0007").await), (json!(true), json!("ok"), json!("copy")));
    sqlx::raw_sql("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here' WHERE area = 'access'").execute(&f.pool).await.unwrap();
    f.faults(System::default(), &[]).await;
    assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true), "the same card opens, and nobody was asked");
    f.pass(61).await;
    due(&program(&f.app).await).await.unwrap();
    assert_eq!(f.system().await.other.visits.len(), 0, "the visit of that minute stays in Harbor");
}
