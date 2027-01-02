//! Doors and the front desk while another system decides who may come in.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::desk::{has_photo, no_photo};
use common::front::{Front, by_the_data, choice, connected, copied_plan, follows};
use common::{Client, Reply, program, with_person};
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

async fn club(pool: PgPool) -> Front {
    let f = connected(pool, &["access"]).await;
    by_the_data(&f).await;
    f.faults(system(), &[]).await;
    follows(&f, "INSERT INTO people.person_external_ref (id, person_id, system, value) VALUES (gen_random_uuid(), '{ada}', 'card', 'TW0007')").await;
    f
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
    assert_eq!((&no["allowed"], &no["words"]), (&json!(false), &json!("Please see the front desk.")), "a door says no more than that");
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
async fn a_code_of_a_phone_is_good_only_when_the_other_system_says_so(pool: PgPool) {
    let f = club(pool).await;
    copied_plan(&f).await;
    let door = door(&f).await;
    let made = |ago: i64, who: &str| format!("PT{}.{who}", chrono::Utc::now().timestamp() - ago);

    let old = at_door(&door, &made(90, "P1")).await;
    assert_eq!((&old["reason"], &old["words"]), (&json!("code_old"), &json!("This code is old. Open the app again.")));
    assert_eq!(says(&scan(&f, &made(90, "P1")).await), (json!(false), json!("code_old"), json!(null)));
    assert_eq!(at_door(&door, &made(0, "NOBODY")).await["reason"], json!("unknown"));

    // Nobody answers. The person can be read in the code, and that proves nothing.
    for fault in [Fault::Down, Fault::LostOnTheWay, Fault::Nonsense, Fault::BadGateway, Fault::WrongKey] {
        sqlx::query("UPDATE platform.connected SET missed = 0, quiet_until = NULL").execute(&f.pool).await.unwrap();
        f.next(&[fault; 6]).await;
        let no = at_door(&door, &made(0, "P1")).await;
        assert_eq!((&no["allowed"], &no["reason"]), (&json!(false), &json!("ask_desk")), "{fault:?}");
    }
    sqlx::query("UPDATE platform.connected SET missed = 3, quiet_until = now() + interval '1 minute'").execute(&f.pool).await.unwrap();
    f.next(&[]).await;
    assert_eq!(at_door(&door, &made(0, "P1")).await["reason"], json!("ask_desk"), "also while nobody is asked");
    let visits: i64 = sqlx::query_scalar("SELECT count(*) FROM access.entry WHERE let_in").fetch_one(&f.pool).await.unwrap();
    assert_eq!(visits, 0);
}

#[sqlx::test]
async fn a_code_of_a_phone_is_no_card_and_is_kept_nowhere(pool: PgPool) {
    let f = club(pool).await;
    let code = format!("PT{}.P1", chrono::Utc::now().timestamp());
    let card = json!({ "kind": "card", "value": code });
    let got = f.boss.send("POST", &format!("/v1/people/{}/cards", f.ada), Some(card)).await;
    assert_eq!(got.status, 422, "{}", got.body);
    assert_eq!(says(&scan(&f, &code).await).0, json!(true));
    // Every text in every table, so that none is forgotten.
    let tables: Vec<(String,)> = sqlx::query_as(
        "SELECT format('%I.%I', table_schema, table_name) FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('pg_catalog', 'information_schema')",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    for (table,) in tables {
        let kept: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT EXISTS (SELECT 1 FROM {table} t WHERE t::text LIKE '%' || $1 || '%')")))
            .bind(&code)
            .fetch_one(&f.pool)
            .await
            .unwrap();
        assert!(!kept, "{table} has the code");
    }
}

/// Entries on record that nobody but Harbor's data allowed.
async fn unanswered(f: &Front) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM platform.audit_log a JOIN access.entry e ON e.id = a.subject_id
         WHERE a.action = 'entry.without_answer' AND a.after ? 'data_as_of' AND a.person_id = e.person_id AND e.reason = 'without_answer'",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap()
}

#[sqlx::test]
async fn a_door_says_who_came_in_without_an_answer(pool: PgPool) {
    let f = club(pool).await;
    copied_plan(&f).await;
    let door = door(&f).await;
    let entry = |sequence: i64, reason: &str, offline: bool| json!([{ "id": Uuid::now_v7(), "sequence": sequence, "person_id": f.ada, "let_in": true, "how": "card", "reason": reason, "words": "Gold", "offline": offline, "happened_at": chrono::Utc::now() }]);
    let send = async |entry: Value| assert_eq!(door.send("POST", "/v1/machine/entries", Some(entry)).await.status, 200);
    let yes = at_door(&door, "TW0007").await;
    assert_eq!(yes["reason"], json!("ok"));
    send(entry(1, "ok", false)).await;
    assert_eq!(unanswered(&f).await, 0, "the other system said yes");

    silent(&f).await;
    let yes = at_door(&door, "TW0007").await;
    assert_eq!(
        (&yes["allowed"], &yes["reason"], &yes["words"]),
        (&json!(true), &json!("without_answer"), &json!("Gold")),
        "whoever is at the door reads no more than their plan"
    );
    send(entry(2, "without_answer", false)).await;
    assert_eq!(unanswered(&f).await, 1);
    // By the list that the door keeps for when it has no connection.
    send(entry(3, "ok", true)).await;
    assert_eq!(unanswered(&f).await, 2);
    // Harbor decides about somebody who moved, so nothing was missing. The visits before that arrive first.
    sqlx::query("UPDATE platform.connected SET quiet_until = NULL").execute(&f.pool).await.unwrap();
    for _ in 0..50 {
        f.pass(11).await;
        due(&program(&f.app).await).await.unwrap();
        let open: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.command WHERE state NOT IN ('done', 'refused')").fetch_one(&f.pool).await.unwrap();
        if open == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    sqlx::raw_sql("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here' WHERE area = 'access'").execute(&f.pool).await.unwrap();
    send(entry(4, "ok", true)).await;
    assert_eq!(unanswered(&f).await, 2);
}

/// Whether the desk is told that this code can be given to somebody, and what happens to a page that does it all the same.
async fn offered(f: &Front, code: &str) -> (Value, bool, u16) {
    let got = scan(f, code).await.body;
    let made = f.boss.send("POST", &format!("/v1/people/{}/cards", f.ada), Some(json!({ "kind": "card", "value": code }))).await;
    let decision = if got["card"].is_null() { &got["entry"] } else { &got["card"]["decision"] };
    (decision["reason"].clone(), got["may_give"] == json!(true), made.status.as_u16())
}

#[sqlx::test]
async fn a_code_nobody_has_in_either_system_can_be_given_to_somebody(pool: PgPool) {
    let f = with_cards(pool).await;
    assert_eq!(offered(&f, "TW0900").await, (json!("not_read"), false, 201), "the first time it may only have been read badly");
    let twice = f.boss.send("POST", "/v1/desk/scan", Some(json!({ "club_id": f.club, "text": "TW0901", "again": true }))).await.body;
    assert_eq!((&twice["entry"]["reason"], &twice["may_give"]), (&json!("unknown"), &json!(true)), "{twice}");
    let typed = f.boss.send("POST", "/v1/desk/scan", Some(json!({ "club_id": f.club, "text": "TW0902", "by_hand": true }))).await.body;
    assert_eq!(typed["may_give"], json!(true), "{typed}");
}

#[sqlx::test]
async fn a_code_is_given_to_nobody_while_the_other_system_does_not_answer(pool: PgPool) {
    let f = with_cards(pool).await;
    for fault in [Fault::Down, Fault::LostOnTheWay, Fault::Nonsense, Fault::BadGateway, Fault::WrongKey] {
        sqlx::query("UPDATE platform.connected SET missed = 0, quiet_until = NULL").execute(&f.pool).await.unwrap();
        f.next(&[fault; 6]).await;
        for how in ["again", "by_hand"] {
            let got = f.boss.send("POST", "/v1/desk/scan", Some(json!({ "club_id": f.club, "text": "TW0900", how: true }))).await.body;
            assert_eq!((&got["kind"], &got["may_give"]), (&json!("unknown"), &json!(false)), "{fault:?}: {got}");
            assert!(got["words"].as_str().unwrap().contains("is not responding"), "{got}");
        }
        f.next(&[fault; 6]).await;
        let made = f.boss.send("POST", &format!("/v1/people/{}/cards", f.ada), Some(json!({ "kind": "card", "value": "TW0900" }))).await;
        assert_eq!(made.status, 409, "{fault:?}: {}", made.body);
    }
}

#[sqlx::test]
async fn a_code_of_somebody_who_is_only_there_is_given_to_nobody(pool: PgPool) {
    let f = with_cards(pool).await;
    let mut s = system();
    s.people.insert("P9".into(), Person { card: Some("NEW9".into()), ..Default::default() });
    f.faults(s, &[]).await;
    assert_eq!(offered(&f, "NEW9").await, (json!("not_here_yet"), false, 409));
}

#[sqlx::test]
async fn a_code_of_two_people_is_given_to_nobody(pool: PgPool) {
    let f = with_cards(pool).await;
    let mut s = system();
    s.people.get_mut("P1").unwrap().card = None;
    s.people.get_mut("P2").unwrap().card = Some("TW0007".into());
    f.faults(s, &[]).await;
    assert_eq!(offered(&f, "TW0007").await, (json!("two_people"), false, 409));
}

#[sqlx::test]
async fn an_old_code_of_a_phone_is_given_to_nobody(pool: PgPool) {
    let f = with_cards(pool).await;
    let code = format!("PT{}.P1", chrono::Utc::now().timestamp() - 90);
    assert_eq!(offered(&f, &code).await, (json!("code_old"), false, 422));
}

#[sqlx::test]
async fn an_ended_card_is_not_offered_to_somebody_else(pool: PgPool) {
    let f = with_cards(pool).await;
    let mut lost = system();
    lost.people.get_mut("P1").unwrap().card = None;
    f.faults(lost, &[]).await;
    let got = scan(&f, "TW0007").await;
    assert_eq!((says(&got).1, &got.body["may_give"]), (json!("card_ended"), &json!(false)), "{}", got.body);
}

#[sqlx::test]
async fn a_refusal_of_the_other_system_is_read_by_staff_only(pool: PgPool) {
    let f = club(pool).await;
    let mut s = system();
    s.memberships.clear();
    f.faults(s, &[]).await;
    let (staff, door) = (scan(&f, "TW0007").await, door(&f).await);
    assert_eq!(says(&staff).1, json!("refused_there"));
    let theirs = staff.body["card"]["decision"]["words"].clone();
    let there = at_door(&door, "TW0007").await;
    assert_eq!((&there["reason"], &there["words"]), (&json!("refused_there"), &json!("Please see the front desk.")));
    assert_ne!(theirs, there["words"]);
}

#[sqlx::test]
async fn only_an_administrator_who_just_signed_in_lets_people_in_without_an_answer(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    let mut wanted = choice(&["access"]);
    wanted["doors"]["without_answer"] = json!("copy");
    let mut gates = choice(&["access"]);
    gates["doors"]["gates_without_id"] = json!(true);
    let path = format!("/v1/clubs/{}/front", f.club);
    let boss = Client { app: f.app.clone(), headers: f.boss.headers.clone() }.with("if-match", "\"1\"");
    for body in [&wanted, &gates] {
        let no = boss.send("PUT", &path, Some(body.clone())).await;
        assert_eq!(no.status, 403, "{}", no.body);
    }
    let admin = common::Browser::new(&f.app);
    admin.link("administrator@example.com").await;
    let aged = "UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'";
    sqlx::query(aged).execute(&f.pool).await.unwrap();
    for body in [&wanted, &gates] {
        let no = admin.send("PUT", &path, Some(1), Some(body.clone())).await;
        assert_eq!((no.status.as_u16(), &no.body["type"]), (403, &json!("prove_again")), "{}", no.body);
    }
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&f.pool).await.unwrap();
    let yes = admin.send("PUT", &path, Some(1), Some(wanted.clone())).await;
    assert_eq!((yes.status.as_u16(), &yes.body["doors"]["without_answer"]), (200, &json!("copy")), "{}", yes.body);
    // Whoever changes something else later leaves it as it was chosen.
    let boss = Client { app: f.app.clone(), headers: f.boss.headers.clone() }.with("if-match", "\"2\"");
    let kept = boss.send("PUT", &path, Some(wanted)).await;
    assert_eq!(kept.status, 200, "{}", kept.body);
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
    assert_eq!(says(&got), (json!(true), json!("without_answer"), json!("copy")));
    // It is said each time, with the age of the data, and it is on record.
    let words = |of: &Value| of["words"].as_str().unwrap_or_default().to_string();
    assert!(words(&got.body["entry"]).ends_with("did not answer. The data in Harbor is less than a minute old."), "{}", got.body);
    assert_eq!(words(&got.body["entry"]), words(&got.body["card"]["decision"]));
    let again = scan(&f, "TW0007").await.body;
    assert_eq!((&again["again"], &again["entry"]["reason"]), (&json!(true), &json!("without_answer")), "{again}");
    assert_eq!(unanswered(&f).await, 1);

    // The copy is too old, or the club wants the desk to look.
    for sql in ["UPDATE platform.import_batch SET finished_at = now() - interval '49 hours'", "UPDATE platform.connected SET without_answer = 'desk'"] {
        sqlx::raw_sql(sql).execute(&f.pool).await.unwrap();
        sqlx::query("UPDATE platform.connected SET missed = 0, quiet_until = NULL").execute(&f.pool).await.unwrap();
        f.next(&[Fault::Down; 6]).await;
        let no = at_door(&door, "TW0007").await;
        assert!(no["reason"] == "copy_old" || no["reason"] == "ask_desk", "{no}");
    }
    sqlx::query("UPDATE platform.import_batch SET finished_at = now()").execute(&f.pool).await.unwrap();
    // Longer ago, or a scan now would be the same visit.
    common::past_the_rules(&f.pool, "UPDATE access.entry SET happened_at = happened_at - interval '1 day'").await;
    for fault in [Fault::Down, Fault::LostOnTheWay, Fault::Nonsense, Fault::BadGateway, Fault::WrongKey] {
        sqlx::query("UPDATE platform.connected SET missed = 0, quiet_until = NULL").execute(&f.pool).await.unwrap();
        f.next(&[fault; 6]).await;
        let got = scan(&f, "TW0007").await.body;
        assert_eq!((&got["entry"]["let_in"], &got["entry"]["reason"]), (&json!(false), &json!("ask_desk")), "{fault:?}: {got}");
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
    assert_eq!(at_door(&door, "TW0007").await["words"], json!("Please see the front desk."));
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
    assert_eq!(says(&scan(&f, "TW0007").await), (json!(true), json!("ok"), json!("current_system")), "a question changes nothing there, so it is still asked");
    sqlx::raw_sql("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here' WHERE area = 'access'").execute(&f.pool).await.unwrap();
    f.faults(System::default(), &[]).await;
    assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true), "the same card opens, and nobody was asked");
    f.pass(61).await;
    due(&program(&f.app).await).await.unwrap();
    assert_eq!(f.system().await.other.visits.len(), 0, "the visit of that minute stays in Harbor");
}

/// A door that its club lets go by its list for so many hours, and the copy it is made from is good for longer.
async fn door_with_hours(f: &Front, hours: i32) -> Client {
    copied_plan(f).await;
    sqlx::query("UPDATE platform.connected SET copy_hours = 336, without_answer = 'copy', gates_without_id = true").execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO access.club_rule (club_id, allow_list_hours) VALUES ($1, $2)").bind(f.club).bind(hours).execute(&f.pool).await.unwrap();
    door(f).await
}

/// What the club chose, whether the other system decides, and for how long a door goes by its list.
async fn hours(f: &Front, door: &Client) -> (Value, Value, i64) {
    let rule = common::with_person(&f.app, &["access.manage"]).await.get(&format!("/v1/access/rules?club_id={}", f.club)).await.body;
    (rule["allow_list_hours"].clone(), rule["decided_there"].clone(), common::list_hours(door).await)
}

#[sqlx::test]
async fn a_list_is_good_for_a_day_at_most_while_the_other_system_decides(pool: PgPool) {
    let f = club(pool).await;
    let door = door_with_hours(&f, 100).await;
    assert_eq!(hours(&f, &door).await, (json!(100), json!(true), 24));
    let manager = common::with_person(&f.app, &["access.manage"]).await;
    // What the club chooses meanwhile is saved. A shorter time counts at once.
    let rule = |hours: i32, version: i32| json!({ "club_id": f.club, "owes_limit_minor": null, "code_seconds": 30, "allow_list_hours": hours, "guest_passes_month": 2, "version": version });
    for (version, chosen, used) in [(1, 168, 24), (2, 8, 8)] {
        let saved = manager.send("PUT", "/v1/access/rules", Some(rule(chosen, version))).await;
        assert_eq!((saved.status.as_u16(), &saved.body["decided_there"]), (200, &json!(true)), "{}", saved.body);
        assert_eq!(hours(&f, &door).await, (json!(chosen), json!(true), used));
    }
    // A connection that only passes on something else leaves the doors to Harbor's own rules.
    sqlx::query("UPDATE platform.connected SET areas = '{people}'").execute(&f.pool).await.unwrap();
    sqlx::query("UPDATE access.club_rule SET allow_list_hours = 100").execute(&f.pool).await.unwrap();
    assert_eq!(hours(&f, &door).await, (json!(100), json!(false), 100));
}

#[sqlx::test]
async fn the_hours_a_club_chose_for_its_list_count_again_after_the_switch(pool: PgPool) {
    let f = club(pool).await;
    let door = door_with_hours(&f, 100).await;
    assert_eq!(hours(&f, &door).await, (json!(100), json!(true), 24));
    let decides = async |who: &str| {
        let sql = format!("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = '{who}' WHERE area = 'access'");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&f.pool).await.unwrap();
    };
    decides("here").await;
    assert_eq!(hours(&f, &door).await, (json!(100), json!(false), 100));
    decides("there").await;
    assert_eq!(hours(&f, &door).await, (json!(100), json!(true), 24), "and a day again when the club goes back");
}

async fn has_card(f: &Front, person: &str, card: &str, expected: bool) {
    for _ in 0..50 {
        let system = f.system().await.other;
        let theirs = &system.people[person];
        if (theirs.card.as_deref() == Some(card) || theirs.cards.iter().any(|c| c == card)) == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{person} and {card} in the other system: expected {expected}");
}

#[sqlx::test]
async fn a_card_given_out_or_switched_off_here_is_so_there_too(pool: PgPool) {
    let f = club(pool).await;
    follows(&f, "UPDATE people.person SET home_club_id = '{club}' WHERE id = '{ada}'").await;
    let cards = format!("/v1/people/{}/cards", f.ada);
    let made = f.boss.send("POST", &cards, Some(json!({ "kind": "band", "value": "TW0100" }))).await;
    assert_eq!(made.status, 201, "{}", made.body);
    has_card(&f, "P1", "TW0100", true).await;

    // The one that came from there is lost, and nobody answers at first. Harbor's own doors refuse it at once.
    f.next(&[Fault::Down]).await;
    let ended = f.boss.send("POST", &format!("{cards}/end"), Some(json!({ "value": "TW0007", "reason": "Lost" }))).await;
    assert_eq!(ended.status, 200, "{}", ended.body);
    assert_eq!(says(&scan(&f, "TW0007").await).1, json!("card_ended"));
    for _ in 0..50 {
        let asked: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.command WHERE kind = 'end_card'").fetch_one(&f.pool).await.unwrap();
        if asked == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    has_card(&f, "P1", "TW0007", true).await;
    f.pass(11).await;
    due(&program(&f.app).await).await.unwrap();
    has_card(&f, "P1", "TW0007", false).await;

    let lines: Vec<String> =
        sqlx::query_scalar("SELECT coalesce(after::text, '') FROM platform.audit_log WHERE action LIKE '%_card.%'").fetch_all(&f.pool).await.unwrap();
    assert!(lines.len() >= 4 && lines.iter().all(|l| !l.contains("TW0")), "the log names no number of a card: {lines:?}");
}

#[sqlx::test]
async fn a_card_of_somebody_else_there_is_given_to_nobody_here(pool: PgPool) {
    let f = club(pool).await;
    follows(&f, "UPDATE people.person SET home_club_id = '{club}' WHERE id = '{ada}'").await;
    let mut s = system();
    s.people.get_mut("P2").unwrap().card = Some("TW0200".into());
    f.faults(s, &[]).await;
    let made = f.boss.send("POST", &format!("/v1/people/{}/cards", f.ada), Some(json!({ "kind": "card", "value": "TW0200" }))).await;
    assert_eq!(made.status, 409, "{}", made.body);
    assert!(made.body["detail"].as_str().unwrap().starts_with("Someone else has this card in"), "{}", made.body);
    let given: i64 = sqlx::query_scalar("SELECT count(*) FROM access.entry_credential WHERE value = 'TW0200'").fetch_one(&f.pool).await.unwrap();
    assert_eq!(given, 0);
}

/// The export of the other system, in which only Ada's card changes.
async fn export(f: &Front, card: Option<&str>) {
    let rows = card.map(|c| format!("K1,P1,card,{c}\n")).unwrap_or_default();
    let files = [("old_ids", format!("id,person_id,system,value\nK2,P2,card,TW0008\n{rows}"))];
    let files: Vec<(&str, &str)> = files.iter().map(|(name, text)| (*name, text.as_str())).collect();
    let done = harbor::imports::run_folder(&f.app, &common::folder(&files), "export", false, &common::actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
}

/// A club whose cards came with the export.
async fn with_cards(pool: PgPool) -> Front {
    let f = connected(pool, &["access"]).await;
    by_the_data(&f).await;
    export(&f, Some("TW0007")).await;
    follows(&f, "UPDATE people.person SET home_club_id = '{club}' WHERE id = '{ada}'").await;
    f.faults(system(), &[]).await;
    copied_plan(&f).await;
    f
}

async fn silent(f: &Front) {
    sqlx::raw_sql("DELETE FROM access.asked; UPDATE platform.connected SET quiet_until = now() + interval '1 hour'").execute(&f.pool).await.unwrap();
}

/// The cards in the list that a door keeps for when it has no line, as many as there are.
async fn listed(door: &Client) -> usize {
    let list = door.get("/v1/machine/allow-list").await;
    assert_eq!(list.status, 200, "{}", list.body);
    let list: Value = serde_json::from_str(list.body["list"].as_str().unwrap()).unwrap();
    list["people"].as_array().unwrap().iter().map(|p| p["cards"].as_array().map_or(0, Vec::len)).sum()
}

#[sqlx::test]
async fn a_card_that_ended_there_opens_nothing_though_its_holder_may_come_in(pool: PgPool) {
    let f = with_cards(pool).await;
    let door = door(&f).await;
    assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true));
    let mut lost = system();
    lost.people.get_mut("P1").unwrap().card = None;
    f.faults(lost, &[]).await;
    let no = at_door(&door, "TW0007").await;
    assert_eq!(no["allowed"], json!(false), "Ada may come in, and this card is no longer hers");
    let staff = scan(&f, "TW0007").await;
    assert_eq!(says(&staff).1, json!("card_ended"), "{}", staff.body);

    silent(&f).await;
    assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(false), "Harbor knows it by now, also when nobody answers");

    f.faults(system(), &[]).await;
    sqlx::query("UPDATE platform.connected SET quiet_until = NULL").execute(&f.pool).await.unwrap();
    assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true), "it was found, and switched on there again");
    silent(&f).await;
    assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true));
}

#[sqlx::test]
async fn the_next_read_takes_ended_cards_away(pool: PgPool) {
    let f = with_cards(pool).await;
    let door = door(&f).await;
    silent(&f).await;
    assert_eq!((at_door(&door, "TW0007").await["allowed"].clone(), listed(&door).await), (json!(true), 1));

    export(&f, None).await;
    silent(&f).await;
    assert_eq!((at_door(&door, "TW0007").await["allowed"].clone(), listed(&door).await), (json!(false), 0));
    let cards = f.boss.get(&format!("/v1/people/{}/cards", f.ada)).await.body;
    assert!(cards[0]["ended_at"].is_string(), "{cards}");

    export(&f, Some("TW0007")).await;
    silent(&f).await;
    assert_eq!((at_door(&door, "TW0007").await["allowed"].clone(), listed(&door).await), (json!(true), 1), "it is in the export again");
}

#[sqlx::test]
async fn cards_the_old_system_ends_after_a_switch_go_on_here(pool: PgPool) {
    let f = with_cards(pool).await;
    let door = door(&f).await;
    sqlx::raw_sql("SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here', since = now() - interval '1 second' WHERE area = 'access'")
        .execute(&f.pool)
        .await
        .unwrap();
    export(&f, None).await;
    assert_eq!(at_door(&door, "TW0007").await["allowed"], json!(true));
}

#[sqlx::test]
async fn a_card_from_harbor_that_ended_there_opens_nothing(pool: PgPool) {
    let f = with_cards(pool).await;
    let made = f.boss.send("POST", &format!("/v1/people/{}/cards", f.ada), Some(json!({ "kind": "card", "value": "TW0300" }))).await;
    assert_eq!(made.status, 201, "{}", made.body);
    has_card(&f, "P1", "TW0300", true).await;
    for _ in 0..50 {
        let done: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.command WHERE kind = 'give_card' AND state = 'done')").fetch_one(&f.pool).await.unwrap();
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(says(&scan(&f, "TW0300").await).0, json!(true));
    f.faults(system(), &[]).await;
    assert_eq!(says(&scan(&f, "TW0300").await).1, json!("card_ended"));
}

#[sqlx::test]
async fn a_door_is_asked_about_by_the_id_it_has_there(pool: PgPool) {
    let f = club(pool).await;
    let door = door(&f).await;
    let front = f.boss.get(&format!("/v1/clubs/{}/front", f.club)).await.body;
    let place = &front["places"][0];
    assert_eq!((&place["name"], &place["id_there"]), (&json!("Front"), &Value::Null));
    let app = f.boss.get("/v1/feeds/old/app").await.body;
    assert_eq!(app["doors_without_id"], json!(["Tidewater North, Front"]), "{app}");
    let mut chosen = common::front::choice(&["access"]);
    chosen["places"] = json!([{ "point_id": place["point_id"], "id_there": " 4r2 " }]);
    let boss = Client { app: f.app.clone(), headers: f.boss.headers.clone() }.with("if-match", "\"1\"");
    let saved = boss.send("PUT", &format!("/v1/clubs/{}/front", f.club), Some(chosen)).await;
    assert_eq!((saved.status.as_u16(), &saved.body["places"][0]["id_there"]), (200, &json!("4r2")), "{}", saved.body);
    assert_eq!(f.boss.get("/v1/feeds/old/app").await.body["doors_without_id"], json!([]));
    let entry = json!([{ "id": Uuid::now_v7(), "sequence": 1, "person_id": f.ada, "let_in": true, "how": "card", "reason": "ok", "words": "Gold", "offline": true, "happened_at": chrono::Utc::now() }]);
    assert_eq!(door.send("POST", "/v1/machine/entries", Some(entry)).await.status, 200);
    assert_eq!(visits(&f, 1).await, 1);
    assert_eq!(f.system().await.other.visits[0].place, "4r2");
}

/// Checks Ada in by hand, with a word about the photo or without one.
async fn checks_in(f: &Front, by: &Client, photo: Value, note: Option<&str>) -> Reply {
    by.send("POST", "/v1/desk/entries", Some(json!({ "club_id": f.club, "person_id": f.ada, "let_in": true, "photo": photo, "note": note }))).await
}

async fn came_in(f: &Front) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM access.entry WHERE let_in").fetch_one(&f.pool).await.unwrap()
}

#[sqlx::test]
async fn a_photo_is_asked_for_only_after_the_yes_of_the_other_system(pool: PgPool) {
    let f = club(pool).await;
    no_photo(&f.pool, f.ada).await;
    let card = format!("/v1/desk/people/{}?club_id={}", f.ada, f.club);
    let floor = format!("/v1/desk/floor?club_id={}", f.club);
    let found = format!("/v1/desk/find?club_id={}&text=ada", f.club);

    // Its yes comes first. Nobody is in yet, so no visit is written there.
    let yes = scan(&f, "TW0007").await;
    assert_eq!(says(&yes), (json!(false), json!("photo"), json!("current_system")), "{}", yes.body);
    assert_eq!(f.boss.get(&card).await.body["decision"]["reason"], json!("photo"));
    assert_eq!(f.boss.get(&floor).await.body["waiting"][0]["reason"], json!("photo"));
    let without = checks_in(&f, &f.boss, Value::Null, None).await;
    assert_eq!((without.status.as_u16(), &without.body["field"]), (422, &json!("photo")), "{}", without.body);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((came_in(&f).await, visits(&f, 0).await), (0, 0));

    // In a list nobody has said yes, so a photo is no word there.
    let hit = f.boss.get(&found).await.body["people"][0].clone();
    assert!(hit["person_id"] == json!(f.ada) && hit["reason"] != "photo", "{hit}");

    // Whoever stands at the desk may skip it. That takes no manager and no reason.
    let desk = with_person(&f.app, &["desk.use"]).await;
    let made = checks_in(&f, &desk, json!("skipped"), None).await;
    assert_eq!((made.status.as_u16(), &made.body["overruled"], &made.body["reason"]), (201, &json!(false), &json!("ok")), "{}", made.body);
    assert_eq!(visits(&f, 1).await, 1);
}

#[sqlx::test]
async fn no_word_about_a_photo_opens_past_a_no_of_the_other_system(pool: PgPool) {
    let f = club(pool).await;
    no_photo(&f.pool, f.ada).await;
    copied_plan(&f).await;
    let mut s = system();
    s.memberships.clear();
    f.faults(s, &[]).await;

    // By Harbor's own data only the photo is missing. The other system says no, and nobody hears of a photo.
    let no = scan(&f, "TW0007").await;
    assert_eq!(says(&no), (json!(false), json!("refused_there"), json!("current_system")), "{}", no.body);
    let read = async |path: &str| f.boss.get(&format!("/v1/desk/{path}club_id={}", f.club)).await;
    assert_eq!(read(&format!("people/{}?", f.ada)).await.body["decision"]["reason"], json!("refused_there"));
    assert_eq!(read("floor?").await.body["waiting"][0]["reason"], json!("refused_there"), "it stays said");
    let desk = with_person(&f.app, &["desk.use"]).await;
    for photo in [json!("skipped"), json!("declined"), Value::Null] {
        assert_eq!(checks_in(&f, &desk, photo.clone(), None).await.status, 403, "{photo}");
        assert_eq!(checks_in(&f, &desk, photo.clone(), Some("No photo today")).await.status, 403, "{photo}");
    }
    let refusals = "SELECT count(*) FROM people.photo_refusal";
    assert_eq!((came_in(&f).await, sqlx::query_scalar::<_, i64>(refusals).fetch_one(&f.pool).await.unwrap()), (0, 0));
    // A photo is no yes either.
    has_photo(&f.pool, f.ada).await;
    assert_eq!(checks_in(&f, &desk, Value::Null, None).await.status, 403);
    assert_eq!(says(&scan(&f, "TW0007").await).1, json!("refused_there"));

    // The same while it does not answer and the club wants the desk to look.
    no_photo(&f.pool, f.ada).await;
    sqlx::query("UPDATE platform.connected SET without_answer = 'desk'").execute(&f.pool).await.unwrap();
    silent(&f).await;
    assert_eq!(says(&scan(&f, "TW0007").await).1, json!("ask_desk"));
    assert_eq!(checks_in(&f, &desk, json!("skipped"), None).await.status, 403);
    assert_eq!(came_in(&f).await, 0);
    // Where it chose Harbor's data, the photo follows that, and the entry still says that nobody answered.
    by_the_data(&f).await;
    assert_eq!(says(&scan(&f, "TW0007").await).1, json!("photo"));
    assert_eq!(checks_in(&f, &desk, json!("skipped"), None).await.body["reason"], json!("without_answer"));
    assert_eq!(unanswered(&f).await, 1);
}

/// What the screen says that stands apart from the desk, and the reason in the entry log, which staff read.
async fn at_screen(f: &Front, text: &str) -> (Value, Option<String>) {
    let got = f.boss.send("POST", "/v1/desk/screen/scan", Some(json!({ "club_id": f.club, "text": text }))).await;
    assert_eq!(got.status, 200, "{}", got.body);
    let entry: Option<Uuid> = serde_json::from_value(got.body["entry_id"].clone()).unwrap();
    let reason = sqlx::query_scalar("SELECT reason FROM access.entry WHERE id = $1").bind(entry).fetch_optional(&f.pool).await.unwrap();
    (got.body, reason)
}

#[sqlx::test]
async fn a_screen_asks_the_other_system_and_says_no_more_than_yes_or_no(pool: PgPool) {
    let f = club(pool).await;
    no_photo(&f.pool, f.ada).await;
    // Nobody is there to take a photo, so its yes is enough, and the visit is written there too.
    let (yes, reason) = at_screen(&f, "TW0007").await;
    assert_eq!((&yes["answer"], &yes["first_name"], reason.as_deref()), (&json!("yes"), &json!("Ada"), Some("ok")), "{yes}");
    assert_eq!(visits(&f, 1).await, 1);

    let mut s = system();
    s.memberships.clear();
    f.faults(s, &[]).await;
    sqlx::raw_sql("DELETE FROM access.asked; INSERT INTO access.entry_undone (entry_id, actor) SELECT id, '{}' FROM access.entry")
        .execute(&f.pool)
        .await
        .unwrap();
    let (no, reason) = at_screen(&f, "TW0007").await;
    assert_eq!((&no["answer"], &no["first_name"], reason.as_deref()), (&json!("no"), &Value::Null, Some("refused_there")), "{no}");
}

#[sqlx::test]
async fn a_screen_never_says_yes_without_an_answer(pool: PgPool) {
    let f = club(pool).await;
    copied_plan(&f).await;
    silent(&f).await;
    // This club lets people in by the data in Harbor. The desk says so beside its yes, and the screen has no room for that.
    let (no, reason) = at_screen(&f, "TW0007").await;
    assert_eq!((&no["answer"], reason.as_deref()), (&json!("no"), Some("ask_desk")), "{no}");
    assert_eq!(came_in(&f).await, 0);
    let desk = scan(&f, "TW0007").await;
    assert_eq!((says(&desk).0, says(&desk).1), (json!(true), json!("without_answer")), "{}", desk.body);
}

/// Ben, who is P2 in the other system, and Ada live together.
async fn with_ben(f: &Front) -> Uuid {
    let ben: Uuid = sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source = 'old' AND file = 'people' AND source_key = 'P2'")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    has_photo(&f.pool, ben).await;
    let home = Uuid::now_v7();
    sqlx::query("INSERT INTO people.household (id, name, primary_person_id) VALUES ($1, 'Home', $2)").bind(home).bind(f.ada).execute(&f.pool).await.unwrap();
    for who in [f.ada, ben] {
        sqlx::query("INSERT INTO people.household_member (id, household_id, person_id, role) VALUES (gen_random_uuid(), $1, $2, 'other')")
            .bind(home)
            .bind(who)
            .execute(&f.pool)
            .await
            .unwrap();
    }
    ben
}

/// Checks these in together: the reason each of them gets, and whether they came in.
async fn together(f: &Front, people: &[Uuid]) -> Vec<(String, bool)> {
    let people: Vec<Value> = people.iter().map(|p| json!({ "person_id": p })).collect();
    let got = f.boss.send("POST", "/v1/desk/entries/family", Some(json!({ "club_id": f.club, "person_id": f.ada, "people": people }))).await;
    assert_eq!(got.status, 200, "{}", got.body);
    got.body.as_array().unwrap().iter().map(|a| (a["decision"]["reason"].as_str().unwrap().into(), a["entry"]["let_in"] == json!(true))).collect()
}

#[sqlx::test]
async fn the_other_system_answers_for_each_of_a_family(pool: PgPool) {
    let f = club(pool).await;
    let ben = with_ben(&f).await;
    copied_plan(&f).await;
    let said = |ada: (&str, bool), ben: (&str, bool)| vec![(ada.0.to_string(), ada.1), (ben.0.to_string(), ben.1)];
    // It has a membership for Ada only. Her visit is written there too, and what Harbor has about Ben lets nobody in.
    assert_eq!(together(&f, &[f.ada, ben]).await, said(("ok", true), ("refused_there", false)));
    assert_eq!((visits(&f, 1).await, came_in(&f).await), (1, 1));
    // Another desk presses as well. She has her visit, so nobody is asked and nothing is told a second time.
    let asked = "SELECT max(asked_at) FROM access.asked WHERE person_id = $1";
    let before: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(asked).bind(f.ada).fetch_one(&f.pool).await.unwrap();
    assert_eq!(together(&f, &[f.ada, ben]).await, said(("ok", true), ("refused_there", false)));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((visits(&f, 1).await, came_in(&f).await), (1, 1));
    assert_eq!(sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(asked).bind(f.ada).fetch_one(&f.pool).await.unwrap(), before);

    // A photo is asked for after its yes, and never after its no.
    sqlx::raw_sql("INSERT INTO access.entry_undone (entry_id, actor) SELECT id, '{}' FROM access.entry").execute(&f.pool).await.unwrap();
    no_photo(&f.pool, f.ada).await;
    no_photo(&f.pool, ben).await;
    assert_eq!(together(&f, &[f.ada, ben]).await, said(("photo", false), ("refused_there", false)));
    has_photo(&f.pool, f.ada).await;

    // Nobody answers, and this club goes by the data in Harbor. The entry says so.
    silent(&f).await;
    assert_eq!(together(&f, &[f.ada]).await, [("without_answer".to_string(), true)]);
    assert_eq!(unanswered(&f).await, 1);
    // Another club wants the desk to look.
    let taken_back = "INSERT INTO access.entry_undone (entry_id, actor) SELECT id, '{}' FROM access.entry WHERE reason = 'without_answer'";
    sqlx::raw_sql(taken_back).execute(&f.pool).await.unwrap();
    sqlx::query("UPDATE platform.connected SET without_answer = 'desk'").execute(&f.pool).await.unwrap();
    assert_eq!(together(&f, &[f.ada, ben]).await, said(("ask_desk", false), ("ask_desk", false)));
}

#[sqlx::test]
async fn the_right_person_comes_in_by_the_word_of_the_other_system(pool: PgPool) {
    let f = club(pool).await;
    let ben = with_ben(&f).await;
    let card = scan(&f, "TW0007").await;
    assert_eq!(says(&card).0, json!(true), "{}", card.body);
    let instead = |entry: &Value, who: Uuid| (format!("/v1/desk/entries/{}/instead", entry.as_str().unwrap()), json!({ "person_id": who }));

    // It was Ben with the card of Ada. The other system has no membership for him.
    let (path, body) = instead(&card.body["entry"]["id"], ben);
    let no = f.boss.send("POST", &path, Some(body)).await;
    assert_eq!((no.status.as_u16(), &no.body["let_in"], &no.body["reason"]), (200, &json!(false), &json!("refused_there")), "{}", no.body);

    // The other way round it says yes to Ada, and her visit is written there.
    let before = visits(&f, 1).await;
    let desk = with_person(&f.app, &["desk.use", "memberships.except"]).await;
    let ben_in =
        desk.send("POST", "/v1/desk/entries", Some(json!({ "club_id": f.club, "person_id": ben, "let_in": true, "note": "Agreed with a manager" }))).await;
    assert_eq!(ben_in.status, 201, "{}", ben_in.body);
    let known = visits(&f, before + 1).await;
    let (path, body) = instead(&ben_in.body["id"], f.ada);
    let yes = f.boss.send("POST", &path, Some(body)).await;
    assert_eq!((yes.status.as_u16(), &yes.body["let_in"], &yes.body["reason"]), (200, &json!(true), &json!("ok")), "{}", yes.body);
    assert_eq!(visits(&f, known + 1).await, known + 1);
}
