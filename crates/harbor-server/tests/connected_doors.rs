//! Doors and the front desk while another system decides who may come in.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::front::{Front, connected, copied_plan, follows};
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

async fn club(pool: PgPool) -> Front {
    let f = connected(pool, &["access"]).await;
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
    assert_eq!((&no["allowed"], &no["words"]), (&json!(false), &json!("Please ask at the front desk.")), "a door says no more than that");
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
    sqlx::query("UPDATE platform.import_batch SET finished_at = now()").execute(&f.pool).await.unwrap();
    for fault in [Fault::Down, Fault::LostOnTheWay, Fault::Nonsense, Fault::BadGateway, Fault::WrongKey] {
        sqlx::query("UPDATE platform.connected SET missed = 0, quiet_until = NULL").execute(&f.pool).await.unwrap();
        f.next(&[fault; 6]).await;
        let got = scan(&f, "TW0007").await;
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
    assert_eq!(at_door(&door, "TW0007").await["words"], json!("Please ask at the front desk."));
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
async fn a_card_of_somebody_else_there_is_shown_to_staff(pool: PgPool) {
    let f = club(pool).await;
    follows(&f, "UPDATE people.person SET home_club_id = '{club}' WHERE id = '{ada}'").await;
    let mut s = system();
    s.people.get_mut("P2").unwrap().card = Some("TW0200".into());
    f.faults(s, &[]).await;
    let made = f.boss.send("POST", &format!("/v1/people/{}/cards", f.ada), Some(json!({ "kind": "card", "value": "TW0200" }))).await;
    assert_eq!(made.status, 201, "Harbor's doors know it: {}", made.body);
    for _ in 0..50 {
        let open = f.boss.get("/v1/requests?open=true").await.body;
        if open.as_array().unwrap().iter().any(|r| r["what"] == "give_card" && r["state"] == "refused") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("nobody hears that it opens nothing there");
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
