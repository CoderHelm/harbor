//! Harbor in front of another system: what goes there, once, and what happens when an answer is lost.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::Utc;
use common::front::{Front, choice, connected, followed};
use common::program;
use harbor::connected::command::{Command, New, due, open, read, settled};
use harbor::connected::{About, Way, way};
use harbor_core::acting::Act;
use harbor_core::acting::faults::Fault;
use harbor_core::acting::pretend::{Membership, Person, System};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// Asks for something there, as the desk does.
async fn ask_in(f: &Front, area: &'static str, key: &str, act: Act) -> Command {
    let mut tx = f.pool.begin().await.unwrap();
    let about = About { club: f.club, area, person: Some(f.ada), activity: None };
    let Way::There(link) = way(&mut tx, about).await.unwrap() else { panic!("Harbor decides") };
    let actor = common::actor();
    let new = New { about, key: key.into(), subject: Uuid::now_v7(), act, asked: json!({}), actor: &actor, payer: None, member: None };
    let made = open(&mut tx, &link, new).await.unwrap();
    tx.commit().await.unwrap();
    made
}

/// A visit. Harbor writes it again by itself, because nobody waits for it.
async fn ask(f: &Front, key: &str) -> Command {
    ask_in(f, "access", key, Act::WriteVisit { person: "P1".into(), place: "Front".into(), at: Utc::now() }).await
}

/// A place in a class. When it was not done, somebody has to hear of it.
async fn ask_place(f: &Front) -> Command {
    ask_in(f, "classes", "place 1", Act::Book { person: "P1".into(), session: "S1".into(), or_wait: false }).await
}

async fn place(f: &Front) -> Command {
    let made = ask_place(f).await;
    settled(&f.app, made.id).await.unwrap()
}

async fn visit(f: &Front) -> Command {
    let made = ask(f, "visit 1").await;
    settled(&f.app, made.id).await.unwrap()
}

async fn now(f: &Front, id: Uuid) -> Command {
    read(&mut f.pool.acquire().await.unwrap(), id).await.unwrap()
}

async fn visits(f: &Front) -> usize {
    f.system().await.other.visits.len()
}

/// Time goes by, and Harbor goes on with what is due.
async fn later(f: &Front, seconds: i32) {
    f.pass(seconds).await;
    due(&program(&f.app).await).await.unwrap();
}

/// Harbor takes over the doors, as a switch does.
async fn take(f: &Front) -> Result<(), String> {
    let mut tx = f.pool.begin().await.unwrap();
    sqlx::query("SELECT platform.changing_hands()").execute(&mut *tx).await.unwrap();
    sqlx::query("UPDATE platform.run_by SET runner = 'here' WHERE club_id = $1 AND area = 'access'")
        .bind(f.club)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.as_database_error().and_then(|e| e.code()).unwrap_or_default().to_string())?;
    tx.commit().await.unwrap();
    Ok(())
}

async fn hold(f: &Front) {
    sqlx::query("UPDATE platform.connected SET holding_until = now() + interval '1 minute'").execute(&f.pool).await.unwrap();
}

async fn list(f: &Front) -> Vec<Value> {
    f.boss.get("/v1/requests?open=true").await.body.as_array().unwrap().clone()
}

#[sqlx::test]
async fn a_club_chooses_what_is_passed_on(pool: PgPool) {
    let f = followed(pool).await;
    let before = f.boss.get(&format!("/v1/clubs/{}/front", f.club)).await;
    assert_eq!(before.status, 200, "{}", before.body);
    assert!(before.body["areas"].as_array().unwrap().iter().all(|a| a["state"] == "followed"), "{}", before.body);
    assert_eq!(before.body["doors"]["without_answer"], "desk", "nobody is let in without an answer, unless the club chose it");

    let refused = f.save(0, &["documents"]).await;
    assert_eq!(refused.status, 422);
    assert!(refused.body["detail"].as_str().unwrap().contains("transferred with the switch"), "{}", refused.body);

    let about = |area| About { club: f.club, area, person: None, activity: None };
    let mut db = f.pool.acquire().await.unwrap();
    assert!(way(&mut db, about("access")).await.is_err(), "nothing is passed on that nobody chose");

    let saved = f.save(0, &["access"]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let state = |area: &str| saved.body["areas"].as_array().unwrap().iter().find(|a| a["area"] == area).unwrap()["state"].clone();
    assert_eq!((state("access"), state("classes")), (json!("connected"), json!("followed")));
    assert!(matches!(way(&mut db, about("access")).await.unwrap(), Way::There(_)));
    assert!(way(&mut db, about("classes")).await.is_err());
    assert_eq!(f.save(0, &["classes"]).await.status, 412, "somebody else changed it meanwhile");

    let mut wrong = choice(&["access"]);
    wrong["doors"]["door_ms"] = json!(60_000);
    let headers = common::Client { app: f.app.clone(), headers: f.boss.headers.clone() }.with("if-match", "\"1\"");
    assert_eq!(headers.send("PUT", &format!("/v1/clubs/{}/front", f.club), Some(wrong)).await.status, 422);
}

#[sqlx::test]
async fn it_is_done_there_once_however_often_it_is_sent(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    let made = ask(&f, "visit 1").await;
    let (a, b) = tokio::join!(settled(&f.app, made.id), settled(&f.app, made.id));
    a.unwrap();
    b.unwrap();
    settled(&f.app, made.id).await.unwrap();
    assert_eq!(now(&f, made.id).await.state, "done");
    assert_eq!(visits(&f).await, 1);
}

#[sqlx::test]
async fn the_same_asked_twice_is_one_request(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    let (a, b) = tokio::join!(ask(&f, "visit 1"), ask(&f, "visit 1"));
    assert_eq!(a.id, b.id);
    settled(&f.app, a.id).await.unwrap();
    assert_eq!(visits(&f).await, 1);
    assert_ne!(ask(&f, "visit 1").await.id, a.id, "once it is known how the first ended, it can be asked anew");
}

#[sqlx::test]
async fn a_lost_answer_is_found_and_never_sent_again(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    for fault in [Fault::AnswerLost, Fault::Nonsense, Fault::BadGatewayAfter] {
        let before = visits(&f).await;
        f.next(&[fault]).await;
        let made = visit(&f).await;
        assert_eq!(made.state, "not_known", "{fault:?}");
        assert!(made.refusal().is_none(), "nobody is told no");
        later(&f, 6).await;
        assert_eq!(now(&f, made.id).await.state, "done", "{fault:?}");
        assert_eq!(visits(&f).await, before + 1, "{fault:?}");
        // The next one looks for its own visit.
        f.pass(3600).await;
    }
}

#[sqlx::test]
async fn not_there_counts_only_when_it_can_no_longer_arrive(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    f.next(&[Fault::Late(12)]).await;
    let made = visit(&f).await;
    later(&f, 6).await;
    let looked = now(&f, made.id).await;
    assert_eq!((looked.state.as_str(), looked.looked), ("not_known", 1), "it may still be on its way");
    later(&f, 20).await;
    assert_eq!(now(&f, made.id).await.state, "done");
    assert_eq!(visits(&f).await, 1);
}

#[sqlx::test]
async fn what_never_arrived_is_said_to_be_so(pool: PgPool) {
    let f = connected(pool, &["access", "classes"]).await;
    f.next(&[Fault::LostOnTheWay]).await;
    let made = place(&f).await;
    later(&f, 6).await;
    assert_eq!(now(&f, made.id).await.state, "not_known");
    later(&f, 20).await;
    let ended = now(&f, made.id).await;
    assert_eq!((ended.state.as_str(), ended.reason.as_deref()), ("refused", Some("not_reachable")));
    let open = list(&f).await;
    assert_eq!((open.len(), &open[0]["not_told"]), (1, &json!(true)), "whoever asked has gone, so staff see it: {open:?}");
    let told = f.boss.send("POST", &format!("/v1/requests/{}/told", made.id), None).await;
    assert_eq!(told.status, 200, "{}", told.body);
    assert!(list(&f).await.is_empty());
}

#[sqlx::test]
async fn nothing_was_done_when_nothing_answers(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    for fault in [Fault::Down, Fault::WrongKey] {
        f.next(&[fault]).await;
        let ended = visit(&f).await;
        assert_eq!((ended.state.as_str(), ended.reason.as_deref()), ("refused", Some("not_reachable")), "{fault:?}");
    }
    assert_eq!(visits(&f).await, 0);
}

#[sqlx::test]
async fn what_stopped_halfway_goes_on(pool: PgPool) {
    let f = connected(pool, &["access", "classes"]).await;
    // Harbor stopped before it sent this one, and before it wrote down the answer of the other.
    let (first, second) = (ask(&f, "visit 1").await, ask(&f, "visit 2").await);
    sqlx::query("UPDATE platform.command SET state = 'sent', sent_at = now(), look_at = now() + interval '60 seconds' WHERE id = $1")
        .bind(second.id)
        .execute(&f.pool)
        .await
        .unwrap();
    due(&program(&f.app).await).await.unwrap();
    assert_eq!(now(&f, first.id).await.state, "saved", "somebody may still be about to send it");
    later(&f, 61).await;
    assert_eq!(now(&f, first.id).await.state, "done");
    assert_ne!(now(&f, second.id).await.state, "sent");
    assert_eq!(visits(&f).await, 1, "the second is looked for, and not sent again");

    let old = ask_place(&f).await;
    later(&f, 300).await;
    let old = now(&f, old.id).await;
    assert_eq!((old.state.as_str(), old.sent_at), ("refused", None), "nobody expects this any more");
}

#[sqlx::test]
async fn harbor_takes_over_only_when_nothing_is_on_its_way(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    f.next(&[Fault::AnswerLost]).await;
    let made = visit(&f).await;
    assert_eq!(take(&f).await, Err("HB016".into()));
    later(&f, 6).await;
    assert_eq!(now(&f, made.id).await.state, "done");
    assert_eq!(take(&f).await, Ok(()));
    let mut db = f.pool.acquire().await.unwrap();
    assert!(matches!(way(&mut db, About { club: f.club, area: "access", person: None, activity: None }).await.unwrap(), Way::Here));
}

#[sqlx::test]
async fn what_a_switch_held_goes_on_once_in_the_system_that_decides(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    // The switch did not happen, so it goes there.
    hold(&f).await;
    let made = visit(&f).await;
    assert_eq!((made.state.as_str(), visits(&f).await), ("held", 0));
    assert_eq!(list(&f).await[0]["held"], json!(true), "staff see that it waits");
    later(&f, 61).await;
    let made = now(&f, made.id).await;
    assert_eq!((made.state.as_str(), made.here, visits(&f).await), ("done", false, 1));

    // The switch happened, so nothing is sent.
    hold(&f).await;
    let made = visit(&f).await;
    assert_eq!(take(&f).await, Ok(()), "what is held was never sent, and blocks nothing");
    later(&f, 61).await;
    let made = now(&f, made.id).await;
    assert_eq!((made.state.as_str(), made.here, visits(&f).await), ("done", true, 1));
}

#[sqlx::test]
async fn what_was_held_ends_where_somebody_sees_it(pool: PgPool) {
    let f = connected(pool, &["access", "classes"]).await;
    hold(&f).await;
    let made = place(&f).await;
    // The switch failed, and the other system does not answer either.
    f.next(&[Fault::Down]).await;
    later(&f, 61).await;
    let ended = now(&f, made.id).await;
    assert_eq!((ended.state.as_str(), ended.reason.as_deref()), ("refused", Some("not_reachable")));
    let told: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.outbox_event WHERE type = 'request.refused' AND subject_id = $1")
        .bind(made.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(told, 1, "whoever asked is told by it");
    assert_eq!(list(&f).await[0]["not_told"], json!(true));

    assert_eq!(ended.words.as_deref(), Some("This was not done. Please try again."));

    // Nobody went on with it for a long time.
    hold(&f).await;
    let made = place(&f).await;
    later(&f, 700).await;
    let ended = now(&f, made.id).await;
    assert_eq!((ended.state.as_str(), ended.sent_at), ("refused", None));
}

#[sqlx::test]
async fn a_person_settles_what_cannot_be_found_out(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    f.next(&[Fault::AnswerLost]).await;
    let made = visit(&f).await;
    let path = format!("/v1/requests/{}/settle", made.id);
    let said = |done: bool, note: &str| f.boss.send("POST", &path, Some(json!({ "done": done, "note": note })));
    assert_eq!(said(false, "It is not there").await.status, 409, "it may still arrive");
    assert_eq!(said(true, " ").await.status, 422);
    let settled = said(true, "The visit is there").await;
    assert_eq!((settled.status.as_u16(), &settled.body["state"]), (200, &json!("done")), "{}", settled.body);
    assert_eq!(said(true, "Again").await.status, 409);
}

#[sqlx::test]
async fn the_database_refuses_a_second_sending(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    let made = visit(&f).await;
    for sql in [
        "UPDATE platform.command SET state = 'saved', decided_at = NULL WHERE id = $1",
        "UPDATE platform.command SET sent_at = now() WHERE id = $1",
        "DELETE FROM platform.command WHERE id = $1",
    ] {
        assert!(sqlx::query(sql).bind(made.id).execute(&f.pool).await.is_err(), "{sql}");
    }
}

#[sqlx::test]
async fn what_was_held_and_sent_is_never_called_refused_while_nobody_knows(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    for fault in [Fault::AnswerLost, Fault::BadGatewayAfter, Fault::Late(8)] {
        let before = visits(&f).await;
        hold(&f).await;
        let made = visit(&f).await;
        f.next(&[fault]).await;
        // The switch failed, so it is sent. It is done there, and the answer is lost.
        later(&f, 61).await;
        // Long after everything that was never sent was given up.
        for seconds in [0, 1, 4] {
            f.pass(seconds).await;
            let open = f.boss.get(&format!("/v1/requests/{}", made.id)).await.body;
            assert_eq!((&open["state"], &open["reason"]), (&json!("checking"), &Value::Null), "{fault:?}: {open}");
            assert_eq!(open["detail"], json!("We are checking whether this went through. Please do not do it again yet."));
        }
        later(&f, 700).await;
        later(&f, 700).await;
        assert_eq!(now(&f, made.id).await.state, "done", "{fault:?}");
        assert_eq!(visits(&f).await, before + 1, "{fault:?}");
        let said: Vec<String> =
            sqlx::query_scalar("SELECT type FROM platform.outbox_event WHERE subject_id = $1").bind(made.id).fetch_all(&f.pool).await.unwrap();
        assert_eq!(said, ["request.done"], "nobody ever hears that it was refused");
    }
}

#[sqlx::test]
async fn what_somebody_just_sent_is_not_given_up(pool: PgPool) {
    let f = connected(pool, &["access"]).await;
    let made = ask(&f, "visit 1").await;
    // One program is sending it at the moment another one finds it too old to send.
    f.pass(300).await;
    f.next(&[Fault::AnswerLost]).await;
    let works = program(&f.app).await;
    let (sent, given_up) = tokio::join!(settled(&works, made.id), due(&works));
    sent.unwrap();
    given_up.unwrap();
    let ended = now(&f, made.id).await;
    assert_eq!(ended.sent_at.is_some(), ended.state != "refused", "refused only when nobody sent it: {ended:?}");
}

/// A club that passes memberships on, where Ada and somebody else each have one there.
async fn with_memberships(pool: PgPool) -> (Front, Uuid) {
    let f = connected(pool, &["memberships"]).await;
    let mut system = System::default();
    for id in ["1", "2"] {
        system.people.insert(format!("P{id}"), Person::default());
        let one = Membership {
            person: format!("P{id}"),
            plan: "monthly".into(),
            starts_on: common::day(),
            ends_on: None,
            frozen: None,
            mark: None,
            made_at: Default::default(),
        };
        system.memberships.insert(format!("M{id}"), one);
    }
    f.faults(system, &[]).await;
    let other = sqlx::query_scalar("SELECT id FROM people.person WHERE id <> $1 ORDER BY id LIMIT 1").bind(f.ada).fetch_one(&f.pool).await.unwrap();
    (f, other)
}

/// Asks for a freeze there. It decides what the payer pays.
async fn freeze(f: &Front, membership: &str, payer: Uuid, days: u64) -> harbor::error::Result<Command> {
    let mut tx = f.pool.begin().await.unwrap();
    let about = About { club: f.club, area: "memberships", person: Some(payer), activity: None };
    let Way::There(link) = way(&mut tx, about).await? else { panic!("Harbor decides") };
    let act = Act::Freeze { membership: membership.into(), person: "P1".into(), from: common::day(), until: common::day() + chrono::Days::new(days) };
    let actor = common::actor();
    let key = format!("membership {membership}");
    let new = New { about, key, subject: Uuid::now_v7(), act, asked: json!({}), actor: &actor, payer: Some(payer), member: None };
    let made = open(&mut tx, &link, new).await?;
    tx.commit().await.unwrap();
    Ok(made)
}

fn kind(refused: harbor::error::Result<Command>) -> (u16, String) {
    match refused {
        Err(harbor::error::Error::Told(no)) => (no.status, no.kind),
        other => panic!("{other:?}"),
    }
}

#[sqlx::test]
async fn a_payer_has_one_request_about_money_at_a_time(pool: PgPool) {
    let (f, other) = with_memberships(pool).await;
    f.next(&[Fault::LostOnTheWay]).await;
    let first = freeze(&f, "M1", f.ada, 7).await.unwrap();
    assert_eq!(settled(&f.app, first.id).await.unwrap().state, "not_known");
    assert_eq!(freeze(&f, "M1", f.ada, 7).await.unwrap().id, first.id, "the same again is the first one");
    for (membership, days) in [("M1", 14), ("M2", 7)] {
        assert_eq!(kind(freeze(&f, membership, f.ada, days).await), (409, "still_checking".into()), "{membership} for {days} days");
    }
    let made = freeze(&f, "M2", other, 7).await.unwrap();
    assert_eq!(settled(&f.app, made.id).await.unwrap().state, "done", "somebody else does not wait for it");

    // Harbor looks again and again, finds nothing, and still does not say that it was not done.
    for _ in 0..4 {
        later(&f, 4000).await;
    }
    let open = now(&f, first.id).await;
    assert_eq!(open.state, "not_known");
    assert!(open.by_hand.is_some(), "a person has to look");
    assert_eq!(kind(freeze(&f, "M1", f.ada, 14).await), (409, "still_checking".into()));
    let said = json!({ "done": false, "note": "It is not there" });
    let path = format!("/v1/requests/{}/settle", first.id);
    let key = common::with_key(&f.app, &["desk.use", "memberships.sell"]).await;
    let no = key.send("POST", &path, Some(said.clone())).await;
    assert_eq!(no.status, 403, "a key says nothing about money: {}", no.body);
    let desk = common::someone(&f.app, &["desk.use"]).await;
    assert_eq!(desk.send("POST", &path, Some(said.clone())).await.status, 403, "whoever may not freeze a membership does not say that it was done");
    let person = common::someone(&f.app, &["desk.use", "memberships.sell"]).await;
    let settled_by_hand = person.send("POST", &path, Some(said)).await;
    assert_eq!(settled_by_hand.status, 200, "{}", settled_by_hand.body);
    assert_ne!(freeze(&f, "M1", f.ada, 14).await.unwrap().id, first.id);
}

#[sqlx::test]
async fn nothing_about_money_waits_for_a_switch(pool: PgPool) {
    let (f, _) = with_memberships(pool).await;
    // Saved a moment before, and nobody has sent it.
    let made = freeze(&f, "M1", f.ada, 7).await.unwrap();
    hold(&f).await;
    let held = sqlx::query("UPDATE platform.command SET state = 'held' WHERE id = $1").bind(made.id).execute(&f.pool).await;
    assert!(held.is_err(), "the database refuses it as well");
    later(&f, 11).await;
    let ended = now(&f, made.id).await;
    assert_eq!((ended.state.as_str(), ended.sent_at), ("refused", None));

    let refused = freeze(&f, "M1", f.ada, 7).await;
    let Err(harbor::error::Error::Told(no)) = &refused else { panic!("{refused:?}") };
    assert_eq!((no.status, no.detail.as_str()), (503, "This was not done. Please try again."));
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.command WHERE decided_at IS NULL").fetch_one(&f.pool).await.unwrap();
    assert_eq!(open, 0, "nothing is left that a switch could carry over");
    assert_eq!(f.system().await.other.memberships["M1"].frozen, None);
}

#[sqlx::test]
async fn a_switch_waits_for_money_and_names_the_payer(pool: PgPool) {
    let (f, _) = with_memberships(pool).await;
    f.next(&[Fault::AnswerLost]).await;
    let made = freeze(&f, "M1", f.ada, 7).await.unwrap();
    settled(&f.app, made.id).await.unwrap();
    let name: String =
        sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(f.ada).fetch_one(&f.pool).await.unwrap();
    // Also when another area is the one that changes.
    for area in ["memberships", "access"] {
        let mut tx = f.pool.begin().await.unwrap();
        sqlx::query("SELECT platform.changing_hands()").execute(&mut *tx).await.unwrap();
        let taken = sqlx::query("UPDATE platform.run_by SET runner = 'here' WHERE club_id = $1 AND area = $2").bind(f.club).bind(area).execute(&mut *tx).await;
        let Some(harbor::error::Error::Told(no)) = harbor::moves::owner::refused(&taken.unwrap_err()) else { panic!("{area}") };
        assert!(no.status == 409 && no.detail.contains(&name), "{area}: {}", no.detail);
    }
    later(&f, 6).await;
    assert_eq!(now(&f, made.id).await.state, "done");
    assert_eq!(take(&f).await, Ok(()));
}

#[sqlx::test]
async fn two_records_become_one_only_when_nothing_of_theirs_is_open(pool: PgPool) {
    let (f, other) = with_memberships(pool).await;
    f.next(&[Fault::AnswerLost]).await;
    let made = freeze(&f, "M1", f.ada, 7).await.unwrap();
    settled(&f.app, made.id).await.unwrap();
    let staff = common::with_key(&f.app, &["people.write"]).await;
    let stops = async || staff.get(&format!("/v1/people/{other}/merge/{}", f.ada)).await.body["stops"].to_string();
    let one = stops().await;
    assert!(one.contains("no confirmed result in your current system yet") && one.contains(&f.ada.to_string()), "{one}");
    let moves = "UPDATE platform.command SET payer_id = $2, person_id = $2 WHERE id = $1";
    let early = sqlx::query(moves).bind(made.id).bind(other).execute(&f.pool).await.unwrap_err();
    assert_eq!(early.as_database_error().unwrap().code().unwrap(), "HB017");
    for _ in 0..4 {
        later(&f, 4000).await;
    }
    assert_eq!(now(&f, made.id).await.state, "done", "it was found there");
    assert_eq!(stops().await, "[]");
    sqlx::query(moves).bind(made.id).bind(other).execute(&f.pool).await.unwrap();
}
