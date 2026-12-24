//! Two teams whose clubs both still have their payments taken by another system. No payment of one ever reaches the
//! other: not to pay it, look it up, say how it ended, or wait for it.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;

use common::payer::{Club, club};
use common::{Client, program, someone};
use harbor::connected::{command, debits};
use harbor::db;
use harbor_core::acting::faults::Fault;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

async fn beside(pool: &PgPool, name: &str) -> PgPool {
    db::connect(pool.connect_options().as_ref().clone().database(name), 5).await.unwrap()
}

/// Each has a database, files, staff and keys of its own. The same export came into both, so the other systems know
/// both payers as `P1`.
struct Two {
    a: Club,
    b: Club,
    second: String,
    pool: PgPool,
}

impl Two {
    async fn new(pool: PgPool, bank: (bool, bool)) -> Self {
        let second = format!("second_{}", Uuid::now_v7().simple());
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {second}"))).execute(&pool).await.unwrap();
        let other = beside(&pool, &second).await;
        db::migrate(&other).await.unwrap();
        Self { a: club(pool.clone(), bank.0).await, b: club(other, bank.1).await, second, pool }
    }
    /// The test takes away only the database it was given.
    async fn end(self) {
        self.b.f.pool.close().await;
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE {} WITH (FORCE)", self.second))).execute(&self.pool).await.unwrap();
    }
}

/// Every row of a team, one mark for each table.
async fn whole(team: &Club) -> BTreeMap<String, String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', schemaname, tablename) FROM pg_tables WHERE schemaname NOT IN ('pg_catalog', 'information_schema') ORDER BY 1",
    )
    .fetch_all(&team.f.pool)
    .await
    .unwrap();
    let mut marks = BTreeMap::new();
    for table in tables {
        let sql = format!("SELECT count(*) || ' ' || coalesce(md5(string_agg(t::text, '|' ORDER BY t::text)), '') FROM {table} t");
        marks.insert(table, sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(&team.f.pool).await.unwrap());
    }
    marks
}

fn same(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>, what: &str) {
    let changed: Vec<_> = after.iter().filter(|(table, mark)| before.get(*table) != Some(*mark)).map(|(table, _)| table).collect();
    assert!(changed.is_empty(), "{what} changed the other team: {changed:?}");
}

fn taken(amount: i64) -> Vec<(String, i64)> {
    vec![("program".to_string(), amount)]
}

async fn owed(team: &Club) -> i64 {
    team.f.system().await.other.people["P1"].owes_minor
}

async fn open_requests(team: &Club) -> Vec<String> {
    let list = team.staff.get("/v1/requests?open=true").await.body;
    list.as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect()
}

#[sqlx::test]
async fn a_payment_of_one_team_is_taken_only_there(pool: PgPool) {
    let two = Two::new(pool, (false, false)).await;
    let (a, b) = (&two.a, &two.b);
    let pay = |team: &Club, amount: i64| json!({ "account_id": team.account, "amount_minor": amount, "how": "stored" });

    // Two browsers may even choose the same key for their request.
    let key = Uuid::now_v7();
    let (before_a, before_b) = (whole(a).await, whole(b).await);
    let first = a.send(key, pay(a, 8000)).await;
    assert_eq!((first.status.as_u16(), &first.body["state"]), (202, &json!("done")), "{}", first.body);
    same(&before_b, &whole(b).await, "a payment");
    let after_a = whole(a).await;
    assert_ne!(before_a, after_a);
    let second = b.send(key, pay(b, 3000)).await;
    assert_eq!((second.status.as_u16(), &second.body["state"]), (202, &json!("done")), "{}", second.body);
    assert_ne!(first.body["id"], second.body["id"]);
    same(&after_a, &whole(a).await, "a payment with the same key");
    assert_eq!((a.payments().await, b.payments().await), (taken(8000), taken(3000)));
    assert_eq!((owed(a).await, owed(b).await), (0, 5000));

    // Somebody with every right in one team, who knows every id of the other.
    let all = ["settings.manage", "imports.run", "people.read", "billing.read", "billing.write", "memberships.read", "desk.use"];
    let boss = someone(&b.f.app, &all).await;
    let move_id: Uuid = sqlx::query_scalar("SELECT id FROM platform.move").fetch_one(&a.f.pool).await.unwrap();
    let request = first.body["id"].as_str().unwrap();
    let (before_a, before_b) = (whole(a).await, whole(b).await);
    for (method, path, body) in [
        ("POST", "/v1/payments".to_string(), Some(pay(a, 1000))),
        ("GET", format!("/v1/requests/{request}"), None),
        ("POST", format!("/v1/requests/{request}/settle"), Some(json!({ "done": true, "note": "I looked there" }))),
        ("POST", format!("/v1/moves/{move_id}/turns"), Some(json!({ "what": "club" }))),
        ("GET", format!("/v1/clubs/{}/front", a.f.club), None),
    ] {
        let no = boss.send(method, &path, body).await;
        assert_eq!(no.status, 404, "{method} {path}: {}", no.body);
    }
    // The sign-in and the key of one team open nothing in the other.
    for theirs in [&a.staff, &a.person, &a.f.boss] {
        let stranger = Client { app: b.f.app.clone(), headers: theirs.headers.clone() }.with("idempotency-key", &Uuid::now_v7().to_string());
        for no in [stranger.send("POST", "/v1/payments", Some(pay(b, 1000))).await, stranger.get("/v1/requests?open=true").await] {
            assert_eq!(no.status, 401, "{}", no.body);
        }
    }
    same(&before_a, &whole(a).await, "somebody who tries");
    same(&before_b, &whole(b).await, "a stranger");
    two.end().await;
}

/// Both have a payment on its way when the regular work runs, a bank answers and one of them switches.
#[sqlx::test]
async fn a_payment_on_its_way_is_looked_up_ended_and_waited_for_only_by_its_team(pool: PgPool) {
    let two = Two::new(pool, (true, false)).await;
    let (a, b) = (&two.a, &two.b);
    let debit = a.pay(8000).await;
    b.next(Fault::AnswerLost).await;
    let lost = b.pay(5000).await;
    let id = |reply: &common::Reply| reply.body["id"].as_str().unwrap().to_string();
    assert_eq!((&debit.body["state"], &lost.body["state"]), (&json!("checking"), &json!("checking")));
    assert_eq!((open_requests(a).await, open_requests(b).await), (vec![id(&debit)], vec![id(&lost)]));

    // Both could be looked up now. The work of one team looks up its own.
    a.f.pass(3700).await;
    b.f.pass(6).await;
    let before = whole(a).await;
    command::due(&program(&b.f.app).await).await.unwrap();
    same(&before, &whole(a).await, "the regular work");
    assert_eq!(b.request(&lost).await["state"], "done");
    assert_eq!((a.payments().await.len(), b.payments().await), (1, taken(5000)));

    // What is open in one team does not stop the switch of the other, and stops its own.
    assert_eq!(b.switch().await, Ok(()));
    assert!(a.switch().await.unwrap_err().contains("Ada Moss"));
    let before = whole(b).await;
    a.f.pass(3700).await;
    command::due(&program(&a.f.app).await).await.unwrap();
    assert!(a.request(&debit).await["by_hand"].as_str().unwrap().contains("bank"));

    // Whether the last payment has ended is asked in the team's own system.
    let turn = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO platform.move_turn (id, move_id, what, name, state, snapshot_key, started_by, switched_at) SELECT $1, id, 'club', 'All', 'switched', 'x', '{}', now() FROM platform.move",
    )
    .bind(turn)
    .execute(&a.f.pool)
    .await
    .unwrap();
    debits::ask(&a.f.app, a.f.club, turn, &[(a.f.ada, vec![a.account])]).await.unwrap();
    let open = async || sqlx::query_scalar::<_, bool>("SELECT platform.last_charge_open($1)").bind(a.account).fetch_one(&a.f.pool).await.unwrap();
    assert!(open().await, "the bank has not collected it");
    let paid = a.f.system().await.other.payments[0].id.clone();
    a.there("/payments/end", json!({ "id": paid })).await;
    sqlx::query("UPDATE platform.last_charge SET said_at = said_at - interval '2 hours'").execute(&a.f.pool).await.unwrap();
    a.f.pass(3700).await;
    let waiting = whole(a).await;
    command::due(&program(&b.f.app).await).await.unwrap();
    same(&waiting, &whole(a).await, "the regular work after the bank's answer");
    command::due(&program(&a.f.app).await).await.unwrap();
    assert_eq!((a.request(&debit).await["state"].as_str(), open().await), (Some("done"), false));
    assert_eq!(a.switch().await, Ok(()));

    // Everything the first team did in between left the second as it was.
    same(&before, &whole(b).await, "a debit, its end and a switch");
    two.end().await;
}

/// A copy is made at night, a payment is asked for in the morning, and at noon the club is put back to the night. The
/// other system is not put back, and it says what this database does not know any more.
#[sqlx::test]
async fn a_database_put_back_to_an_older_day_never_asks_for_a_payment_again(pool: PgPool) {
    // Ada owes 80.00 there, so the other system would take 30.00 a second time.
    for by_bank in [false, true] {
        let [day, night] = ["day", "night"].map(|n| format!("{n}_{}", Uuid::now_v7().simple()));
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {day}"))).execute(&pool).await.unwrap();
        let first = beside(&pool, &day).await;
        db::migrate(&first).await.unwrap();
        let c = club(first, by_bank).await;
        c.f.pool.close().await;
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {night} TEMPLATE {day}"))).execute(&pool).await.unwrap();

        let morning = c.over(beside(&pool, &day).await);
        let (key, body) = (Uuid::now_v7(), json!({ "account_id": c.account, "amount_minor": 3000, "how": "stored" }));
        assert_eq!(morning.send(key, body.clone()).await.status, 202);
        let paid = morning.payments().await;
        assert_eq!(paid, taken(3000));

        let noon = c.over(beside(&pool, &night).await);
        noon.f.faults(morning.f.system().await.other, &[]).await;
        assert_eq!(open_requests(&noon).await, Vec::<String>::new(), "it knows nothing of the morning");
        // The browser asks with the same key, and the answer to it is gone too.
        let no = noon.send(key, body.clone()).await;
        assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("changed_meanwhile")), "{}", no.body);
        assert!(no.body["detail"].as_str().unwrap().contains("A payment of $30.00 was taken there"), "{}", no.body);
        assert_eq!(noon.payments().await, paid, "it is asked for once");
        let mark = noon.f.system().await.other.payments[0].note.clone().unwrap();
        let found = noon.staff.get(&format!("/v1/requests/{mark}")).await.body;
        assert_eq!((&found["person"], &found["asked_by"]), (&json!("Ada Moss"), &json!("Harbour Cloud")), "{found}");
        let log: Vec<String> =
            sqlx::query_scalar("SELECT action FROM platform.audit_log WHERE actor ->> 'kind' = 'former' ORDER BY id").fetch_all(&noon.f.pool).await.unwrap();
        let again = noon.pay(3000).await;
        if by_bank {
            // It is on its way with the bank, and stops everything a payment on its way stops.
            assert_eq!((found["state"].as_str(), log), (Some("checking"), vec!["pay.found".to_string()]));
            assert_eq!(again.body["type"], "still_checking", "{}", again.body);
            assert!(noon.switch().await.unwrap_err().contains("Ada Moss"));
        } else {
            assert_eq!((found["state"].as_str(), log), (Some("done"), vec!["pay.found".to_string(), "pay.done".to_string()]));
            assert_eq!(again.body["state"], "done", "the rest is still owed: {}", again.body);
            assert_eq!(noon.payments().await.len(), 2);
        }
        for (club, name) in [(&morning, &day), (&noon, &night)] {
            club.f.pool.close().await;
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)"))).execute(&pool).await.unwrap();
        }
    }
}

/// Harbor cannot see what is there, so it adds nothing to it.
#[sqlx::test]
async fn a_payment_is_not_sent_while_nobody_can_say_what_is_there(pool: PgPool) {
    let c = club(pool, false).await;
    for fault in [Fault::Down, Fault::LostOnTheWay, Fault::Nonsense, Fault::BadGateway, Fault::WrongKey] {
        // The payments cannot be had, or the memberships.
        for faults in [vec![fault], vec![Fault::Slow(0), fault]] {
            c.f.next(&faults).await;
            let no = c.pay(5000).await;
            assert_eq!((no.status.as_u16(), &no.body["detail"]), (503, &json!("This was not done. Please try again.")), "{faults:?}: {}", no.body);
        }
    }
    assert_eq!(c.payments().await, []);
    assert_eq!(c.pay(5000).await.body["state"], "done");
}
