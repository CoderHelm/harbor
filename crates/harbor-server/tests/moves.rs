//! Moving a club here for good, or back again: what every step refuses, and that nothing is lost.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;

use axum::http::StatusCode;
use chrono::{DateTime, Datelike, TimeZone, Utc};
use common::club::Club;
use common::{A_NEW_KEY, Browser, Client, actor, app, day, someone};
use harbor::app::{App, Job, Work};
use harbor::imports::{Import, run_folder};
use harbor::memberships::changes::{NewChange, Wanted, make_at};
use harbor_core::check::Folder;
use harbor_core::format::{MANIFEST, manifest};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ALL: &[&str] = &[
    "people.read",
    "people.write",
    "memberships.read",
    "memberships.sell",
    "memberships.write",
    "memberships.except",
    "imports.run",
    "export.read",
    "audit.read",
    "settings.manage",
    "billing.read",
    "billing.write",
    "billing.refund",
    "schedule.read",
    "schedule.write",
    "bookings.write",
];

/// Two clubs. At North, Ada pays for herself and for Ben, who is a child, and lives with Cy. At South, Di is alone.
fn clubs(change: &[(&str, &str, &str)]) -> Folder {
    let mut f = Folder::from([(MANIFEST.to_string(), manifest("old").into_bytes())]);
    for (name, text) in [
        ("clubs", "id,name,time_zone,currency,country\nN,Tidewater North,America/New_York,USD,US\nS,Tidewater South,America/New_York,USD,US\n"),
        (
            "people",
            "id,first_name,last_name,birth_date,home_club_id\nada,Ada,Moss,1980-02-03,N\nben,Ben,Moss,2016-05-06,N\ncy,Cy,Moss,1979-01-02,N\ndi,Di,Reed,1990-04-05,S\nfay,Fay,Lund,1985-07-08,N\n",
        ),
        ("contacts", "id,person_id,kind,value,is_primary\nk1,ada,phone,+12025550101,true\nk2,di,phone,+12025550102,true\n"),
        ("households", "id,name,primary_person_id\nh1,Moss family,ada\n"),
        ("household_members", "id,household_id,person_id,role\nhm1,h1,ada,primary\nhm2,h1,ben,child\nhm3,h1,cy,partner\n"),
        ("plans", "id,name,billing_cadence\nsolo,Solo,monthly\n"),
        (
            "memberships",
            "id,plan_id,club_id,payer_person_id,state,starts_on,amount,currency,billed_through\nm1,solo,N,ada,active,2020-01-01,80.00,USD,2020-01-31\nm2,solo,N,ada,active,2020-01-01,50.00,USD,2020-01-31\nm3,solo,S,di,active,2020-01-01,80.00,USD,2020-01-31\nm4,solo,N,fay,active,2020-01-01,80.00,USD,2020-01-31\n",
        ),
        ("membership_people", "id,membership_id,person_id\nmp1,m1,ada\nmp2,m2,ben\nmp3,m3,di\nmp4,m4,fay\n"),
        (
            "payment_methods",
            "id,payer_person_id,club_id,provider,token_ref,kind,is_default\nt1,ada,N,demo,tok_ada,card,true\nt2,di,S,demo,tok_di,card,true\nt3,fay,N,demo,tok_fay,card,true\n",
        ),
        ("balances", "id,person_id,club_id,amount,currency,as_of\nb1,ada,N,20.00,USD,2030-01-31\nb2,di,S,-5.00,USD,2030-01-31\n"),
    ] {
        let mut text = text.to_string();
        for (_, from, to) in change.iter().filter(|c| c.0 == name) {
            assert!(text.contains(from), "{from} is not in {name}");
            text = text.replace(from, to);
        }
        f.insert(format!("{name}.csv"), text.into_bytes());
    }
    f
}

/// What the lists take as open on a bill is what its settlements leave, whatever came from elsewhere or went back there.
async fn open_is_kept(pool: &PgPool) {
    let off = "SELECT count(*) FROM platform.club c, billing.mend_open(c.id)";
    assert_eq!(sqlx::query_scalar::<_, i64>(off).fetch_one(pool).await.unwrap(), 0);
}

async fn load(app: &App, files: &Folder) -> Import {
    let done = run_folder(app, files, "export", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    open_is_kept(&app.pool).await;
    done
}

fn sums(i: &Import) -> (i64, i64, i64, i64) {
    let s = |f: fn(&harbor::imports::Counts) -> i64| i.counts.iter().map(f).sum();
    (s(|c| c.created), s(|c| c.updated), s(|c| c.kept), s(|c| c.held))
}

async fn id(pool: &PgPool, file: &str, key: &str) -> Uuid {
    sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source = 'old' AND file = $1 AND source_key = $2")
        .bind(file)
        .bind(key)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn start(boss: &Client, name: &str) -> String {
    let made = boss
        .send(
            "POST",
            "/v1/moves",
            Some(json!({ "name": name, "source": "old", "size": "small", "switch_on": day() + chrono::Days::new(20), "billing_day": 1, "lead": "Rosa" })),
        )
        .await;
    assert_eq!(made.status, 201, "{}", made.body);
    made.body["id"].as_str().unwrap().into()
}

/// Says that nobody shares a bill, when no file does.
async fn nobody_shares(boss: &Client, id: &str) {
    let last: Option<Uuid> = sqlx::query_scalar(
        "SELECT b.id FROM platform.move m JOIN platform.import_batch b ON b.source = m.source
         WHERE m.id = $1 AND b.state = 'done' AND b.whole AND platform.shares_open(m.source) = 'not_said' ORDER BY b.finished_at DESC, b.id DESC LIMIT 1",
    )
    .bind(id.parse::<Uuid>().unwrap())
    .fetch_optional(&boss.app.pool)
    .await
    .unwrap();
    if let Some(last) = last {
        let said = boss.send("POST", &format!("/v1/imports/{last}/nobody-shares"), Some(json!({ "name": "Rosa Hale" }))).await;
        assert_eq!(said.status, 200, "{}", said.body);
    }
}

/// Lets a club switch although nothing is proved.
async fn pass(boss: &Client, id: &str) {
    nobody_shares(boss, id).await;
    for gate in ["data", "billing", "payments", "staff", "back"] {
        let r = boss.send("PUT", &format!("/v1/moves/{id}/gates/{gate}/pass"), Some(json!({ "reason": "This is only a test club." }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
}

/// Memberships on which Harbor and the last complete import do not agree who pays how much.
async fn who_pays(boss: &Client, id: &str) -> Vec<Value> {
    let all = boss.get(&format!("/v1/moves/{id}/who-pays")).await;
    assert_eq!(all.status, 200, "{}", all.body);
    all.body["memberships"].as_array().unwrap().clone()
}

/// Says for one of them that Harbor is right.
async fn harbor_is_right(boss: &Client, id: &str, about: &Value) {
    let why = json!({ "keys": [about["key"]], "reason": "They changed it here" });
    let said = boss.send("POST", &format!("/v1/moves/{id}/who-pays"), Some(why)).await;
    assert_eq!(said.status, 200, "{}", said.body);
}

/// Leaves nothing open about who pays, with Harbor right wherever the two differ.
async fn settle_who_pays(boss: &Client, id: &str) {
    nobody_shares(boss, id).await;
    for a in who_pays(boss, id).await.iter().filter(|a| a["reason"].is_null()) {
        harbor_is_right(boss, id, a).await;
    }
}

async fn turn(app: &App, boss: &Client, id: &str, body: Value) -> Value {
    settle_who_pays(boss, id).await;
    let asked = boss.send("POST", &format!("/v1/moves/{id}/turns"), Some(body)).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    let turn: Uuid = asked.body["id"].as_str().unwrap().parse().unwrap();
    crate::common::program(app).await.run(Job::Turn(turn), None).await.unwrap();
    now(boss, id, &turn.to_string()).await
}

async fn now(boss: &Client, id: &str, turn: &str) -> Value {
    let all = boss.get(&format!("/v1/moves/{id}")).await.body;
    all["turns"].as_array().unwrap().iter().find(|t| t["id"] == turn).unwrap().clone()
}

async fn back(app: &App, boss: &Client, id: &str, turn: &Value) -> Value {
    let turn = turn["id"].as_str().unwrap();
    let asked = boss.send("POST", &format!("/v1/moves/{id}/turns/{turn}/back"), Some(json!({ "reason": "Rehearsing" }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    crate::common::program(app).await.run(Job::Turn(turn.parse().unwrap()), None).await.unwrap();
    now(boss, id, turn).await
}

/// Takes on by name what is open about these payers. No provider is set up in these tests.
async fn accept(boss: &Client, id: &str, turn: &str) {
    let club = boss.get(&format!("/v1/moves/{id}")).await.body["club_id"].as_str().unwrap().to_string();
    let open = boss.get(&format!("/v1/clubs/{club}/moving/open?turn={turn}")).await.body;
    let all: Vec<_> = open
        .as_array()
        .unwrap()
        .iter()
        .map(|o| json!({ "problem": o["problem"], "account_id": o["account_id"], "membership_id": o["membership_id"] }))
        .collect();
    assert!(!all.is_empty());
    let said =
        boss.send("POST", &format!("/v1/clubs/{club}/moving/exceptions"), Some(json!({ "accept": all, "turn": turn, "note": "Will pay at the desk" }))).await;
    assert_eq!(said.status, 201, "{}", said.body);
}

/// Confirms that the other system stopped, after saying that it billed everything that fell due so far.
async fn stopped(boss: &Client, id: &str, turn: &Value, payers: i64) {
    let path = format!("/v1/moves/{id}/turns/{}", turn["id"].as_str().unwrap());
    let due = boss.get(&format!("{path}/unbilled")).await.body;
    let ids: Vec<_> = due.as_array().unwrap().iter().map(|d| d["membership_id"].clone()).collect();
    let through = due.as_array().unwrap().iter().map(|d| d["to"].as_str().unwrap()).max().map(String::from);
    if through.is_some() {
        let said = boss.send("PUT", &format!("{path}/unbilled"), Some(json!({ "memberships": ids, "through": through, "reason": "Report 12" }))).await;
        assert_eq!((said.status.as_u16(), &said.body), (200, &json!([])));
    }
    let done = let_charge(boss, &path, payers).await;
    assert_eq!(done.status, 200, "{}", done.body);
}

/// Says that all are off there, as if the last complete export was made after that, and lets Harbor charge them.
async fn let_charge(boss: &Client, path: &str, payers: i64) -> common::Reply {
    let_charge_with(boss, path, json!({ "payers": payers, "settled": "Report 13" })).await
}

async fn let_charge_with(boss: &Client, path: &str, body: Value) -> common::Reply {
    let off = boss.send("POST", &format!("{path}/off"), Some(json!({ "payers": body["payers"] }))).await;
    assert_eq!(off.status, 200, "{}", off.body);
    sqlx::query("UPDATE platform.import_batch SET taken_at = clock_timestamp(), created_at = clock_timestamp() WHERE state = 'done' AND whole")
        .execute(&boss.app.pool)
        .await
        .unwrap();
    let (id, turn) = path.strip_prefix("/v1/moves/").and_then(|p| p.split_once("/turns/")).unwrap();
    let club = boss.get(&format!("/v1/moves/{id}")).await.body["club_id"].as_str().unwrap().to_string();
    let open = boss.get(&format!("/v1/clubs/{club}/moving/open?turn={turn}")).await.body;
    if open.as_array().unwrap().iter().any(|o| o["accepted_by"].is_null()) {
        let early = boss.send("POST", &format!("{path}/confirm"), Some(body.clone())).await;
        assert_eq!(early.status, 409, "their ways to pay are not proved: {}", early.body);
        accept(boss, id, turn).await;
    }
    boss.send("POST", &format!("{path}/confirm"), Some(body)).await
}

/// What the database says to a bill for a month, or to a charge of a stored card.
async fn charge(pool: &PgPool, table: &str, club: Uuid, person: Uuid) -> Result<Uuid, String> {
    let new = Uuid::now_v7();
    let sql = match table {
        "invoice" => {
            "INSERT INTO billing.invoice (id, club_id, account_id, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on, period_start, period_end, bill_to, bill_from, actor)
             SELECT $1, $2, id, 'T-', 'USD', 100, 0, 100, current_date, current_date, current_date, current_date, '{}', '{}', '{}' FROM billing.account WHERE club_id = $2 AND person_id = $3"
        }
        "cash" => {
            "INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, taken_minor, currency, state, cause, actor)
             SELECT $1, $2, id, 'cash', 100, 100, 'USD', 'paid', 'staff', '{}' FROM billing.account WHERE club_id = $2 AND person_id = $3"
        }
        _ => {
            "INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, currency, state, cause, actor)
             SELECT $1, $2, id, 'card', 100, 'USD', 'unknown', 'staff', '{}' FROM billing.account WHERE club_id = $2 AND person_id = $3"
        }
    };
    // Rolled back for a bill, which has no lines here.
    let mut tx = pool.begin().await.unwrap();
    let done = sqlx::query(sql).bind(new).bind(club).bind(person).execute(&mut *tx).await;
    match done {
        Ok(done) => {
            assert_eq!(done.rows_affected(), 1);
            if table != "invoice" {
                tx.commit().await.unwrap();
            }
            Ok(new)
        }
        Err(e) => Err(e.into_database_error().unwrap().code().unwrap().to_string()),
    }
}

async fn rename(boss: &Client, person: Uuid, name: &str) -> common::Reply {
    let path = format!("/v1/people/{person}");
    let read = boss.get(&path).await;
    let tag = read.headers["etag"].to_str().unwrap().to_string();
    Client { app: boss.app.clone(), headers: boss.headers.clone() }.with("if-match", &tag).send("PATCH", &path, Some(json!({ "preferred_name": name }))).await
}

async fn may_charge(pool: &PgPool, club: Uuid, person: Uuid) -> bool {
    sqlx::query_scalar("SELECT platform.may_charge($1, $2)").bind(club).bind(person).fetch_one(pool).await.unwrap()
}

/// Whether Harbor is the one that bills a payer, whether that was confirmed, and whether it may charge now.
async fn whose(pool: &PgPool, club: Uuid, person: Uuid) -> (bool, bool, bool) {
    let sql = "SELECT platform.billed_by_harbor($1, $2), platform.harbor_began($1, $2), platform.may_charge($1, $2)";
    sqlx::query_as(sql).bind(club).bind(person).fetch_one(pool).await.unwrap()
}

/// Why Harbor does not bill a fee for something that happened at this time by the clock of the club. Nothing when it does.
async fn why_not(pool: &PgPool, club: Uuid, person: Uuid, at: &str) -> Option<String> {
    let sql = "SELECT $2::text::timestamp AT TIME ZONE time_zone FROM platform.club WHERE id = $1";
    let at: DateTime<Utc> = sqlx::query_scalar(sql).bind(club).bind(at).fetch_one(pool).await.unwrap();
    why_not_at(pool, club, person, at).await
}

async fn why_not_at(pool: &PgPool, club: Uuid, person: Uuid, at: DateTime<Utc>) -> Option<String> {
    let sql = "SELECT platform.may_charge_for($1, $2, $3), platform.why_not_charged($1, $2, $3)";
    let (may, why): (bool, Option<String>) = sqlx::query_as(sql).bind(club).bind(person).bind(at).fetch_one(pool).await.unwrap();
    assert_eq!(may, why.is_none(), "{at}: {why:?}");
    why
}

async fn may_bill_fee(pool: &PgPool, club: Uuid, person: Uuid, at: &str) -> bool {
    why_not(pool, club, person, at).await.is_none()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_is_followed_is_read_only_and_says_where_to_change_it(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "tidewater north").await;
    load(&app, &clubs(&[])).await;
    let (ada, di, club) = (id(&pool, "people", "ada").await, id(&pool, "people", "di").await, id(&pool, "clubs", "N").await);
    assert_eq!(boss.get(&format!("/v1/moves/{north}")).await.body["club_id"], club.to_string());

    let refused = rename(&boss, ada, "Addie").await;
    assert_eq!((refused.status, &refused.body["type"]), (StatusCode::CONFLICT, &json!("run_there")), "{}", refused.body);
    let note = boss.send("POST", &format!("/v1/people/{ada}/notes"), Some(json!({ "body": "Called." }))).await;
    assert_eq!(note.body["type"], "run_there");
    // South has no move, so it is Harbor's.
    assert_eq!(rename(&boss, di, "Dee").await.status, 200);

    let runs = boss.get(&format!("/v1/run-by?club_id={club}")).await.body;
    assert_eq!(runs.as_array().unwrap().len(), 6);
    assert!(runs.as_array().unwrap().iter().all(|r| r["runner"] == "there" && r["data_from"].is_string()), "{runs}");
    assert!(!may_charge(&pool, club, ada).await);
    let south = id(&pool, "clubs", "S").await;
    assert!(!may_charge(&pool, south, di).await, "the memberships came from another system, and nobody said that Harbor charges them");

    // The same export again is quiet, and a newer one still comes in.
    let quiet = sums(&load(&app, &clubs(&[])).await);
    assert_eq!((quiet.0, quiet.1, quiet.3), (0, 0, 0));
    assert_eq!(sums(&load(&app, &clubs(&[("contacts", "0101", "0199")])).await).1, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_plans_with_one_name_and_price_are_told_apart_by_their_old_numbers(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let two = [
        ("plans", "solo,Solo,monthly\n", "solo,Solo,monthly\nother,Solo,monthly\n"),
        ("memberships", "m2,solo,N,ada,active,2020-01-01,50.00", "m2,other,N,ada,active,2020-01-01,80.00"),
    ];
    load(&app, &clubs(&two)).await;
    let made = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Solo', 'monthly')").bind(made).execute(&pool).await.unwrap();

    let plans = boss.get("/v1/plans").await.body;
    let mut told: Vec<_> = plans.as_array().unwrap().iter().map(|p| (p["old_id"].as_str(), p["name"].as_str().unwrap(), p["usual_minor"].as_i64())).collect();
    told.sort();
    assert_eq!(told, [(None, "Solo", None), (Some("other"), "Solo", Some(8000)), (Some("solo"), "Solo", Some(8000))]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_itself_refuses_a_write_in_the_wrong_place(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let writes = [
        ("people", "UPDATE people.person SET category = 'x' WHERE first_name = 'Ada'"),
        ("people", "UPDATE people.person_contact SET value = 'x' WHERE value = '+12025550101'"),
        ("people", "UPDATE people.household SET name = 'x'"),
        ("people", "UPDATE people.household_member SET role = 'other'"),
        (
            "memberships",
            "UPDATE memberships.membership SET billed_through = '2030-01-31' WHERE club_id = (SELECT id FROM platform.club WHERE name = 'Tidewater North')",
        ),
        ("memberships", "UPDATE memberships.membership_person SET role = 'covered' WHERE person_id = (SELECT id FROM people.person WHERE first_name = 'Ben')"),
        ("memberships", "UPDATE memberships.membership_price_line SET amount_minor = 1"),
        ("memberships", "DELETE FROM memberships.membership_price_line"),
        ("payments", "UPDATE billing.opening_balance SET amount_minor = 1 WHERE amount_minor = 2000"),
    ];
    let try_all = async |follows: &str, code: &str| {
        for (area, sql) in writes {
            let mut tx = pool.begin().await.unwrap();
            sqlx::query("SELECT set_config('harbor.follows', $1, true)").bind(follows).execute(&mut *tx).await.unwrap();
            match sqlx::query(sql).execute(&mut *tx).await {
                Ok(done) => assert!(code.is_empty() && done.rows_affected() > 0, "{sql}"),
                Err(e) => {
                    let e = e.into_database_error().unwrap();
                    assert_eq!(e.code().unwrap(), code, "{sql}: {e}");
                    assert!(e.message().contains(area), "{sql}: {e}");
                }
            }
        }
    };
    // Ways to pay are made ready here while the other system still charges them.
    let label = async |follows: &str| {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SELECT set_config('harbor.follows', $1, true)").bind(follows).execute(&mut *tx).await.unwrap();
        sqlx::query("UPDATE billing.payment_method SET label = 'x' WHERE token_ref = 'tok_ada'").execute(&mut *tx).await.is_ok()
    };
    try_all("off", "HB012").await;
    try_all("on", "").await;
    assert_eq!((label("off").await, label("on").await), (true, true));
    sqlx::query("UPDATE platform.run_by SET runner = 'here'").execute(&pool).await.unwrap();
    try_all("on", "HB013").await;
    try_all("off", "").await;
    assert_eq!((label("off").await, label("on").await), (true, false));
}

/// The reference and the payer of every way to pay.
async fn ways(pool: &PgPool) -> Vec<(String, String)> {
    let sql = "SELECT m.token_ref, p.first_name FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id ORDER BY 1";
    sqlx::query_as(sql).fetch_all(pool).await.unwrap()
}

fn of_ways(i: &Value) -> (Value, Value, Value) {
    let c = i["counts"].as_array().unwrap().iter().find(|c| c["file"] == "payment_methods").unwrap();
    (c["created"].clone(), c["updated"].clone(), c["held"].clone())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_brings_the_first_ways_to_pay_of_a_club_and_changes_none_that_harbor_charges(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    // Harbor bills both clubs already, before any member comes from another system.
    let mut only = clubs(&[]);
    only.retain(|name, _| name == MANIFEST || name == "clubs.csv");
    load(&app, &only).await;
    for key in ["N", "S"] {
        bill_month(&app, id(&pool, "clubs", key).await, month(0)).await;
    }
    let first = load(&app, &clubs(&[])).await;
    assert_eq!(of_ways(&json!(first)), (json!(3), json!(0), json!(0)));
    let was = ways(&pool).await;
    assert_eq!(was.len(), 3);

    // Another card, another payer for the same card, and a card for somebody who had none.
    let changed = clubs(&[
        ("payment_methods", "tok_ada", "tok_other"),
        ("payment_methods", "t3,fay,N,demo,tok_fay,card,true", "t3,ada,N,demo,tok_fay,card,false"),
        ("payment_methods", "t2,di,S,demo,tok_di,card,true\n", "t2,di,S,demo,tok_di,card,true\nt4,cy,N,demo,tok_cy,card,true\n"),
    ]);
    for overwrite in [false, true] {
        let done = run_folder(&app, &changed, "again", overwrite, &actor()).await.unwrap();
        assert_eq!(done.state, "done", "{:?}", done.failure);
        assert_eq!((of_ways(&json!(done)), ways(&pool).await), ((json!(0), json!(0), json!(3)), was.clone()), "overwrite {overwrite}");
        let told: Vec<String> = sqlx::query_scalar(
            "SELECT source_key FROM platform.import_problem WHERE batch_id = $1 AND file = 'payment_methods' AND severity = 'warning' ORDER BY 1",
        )
        .bind(done.id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(told, ["t1", "t3", "t4"]);
    }

    // The same by a regular delivery.
    let choice = json!({ "every_minutes": 5, "full_every_days": 1, "shrink_percent": 20, "stopped": false });
    assert_eq!(boss.send("PUT", "/v1/feeds/old", Some(choice)).await.status, 200);
    let at = harbor::moves::feeds::put(&app, "old", &changed, true, Some(Utc::now())).await.unwrap();
    app.run(Job::Follow, None).await.unwrap();
    let batch: Uuid = sqlx::query_scalar("SELECT id FROM platform.import_batch WHERE name = $1").bind(at).fetch_one(&pool).await.unwrap();
    app.run(Job::Check(batch), None).await.unwrap();
    app.run(Job::Load(batch), None).await.unwrap();
    let read = boss.get(&format!("/v1/imports/{batch}")).await.body;
    // The memberships still wait for somebody to say that Harbor charges them, so nothing of it comes in by itself.
    assert!(read["state"] == "ready" && read["held_why"][0].as_str().unwrap().contains("A person has to look at it"), "{read}");
    assert_eq!(ways(&pool).await, was);
    let load = boss.send("POST", &format!("/v1/imports/{batch}/load"), Some(json!({ "files_sum": read["files_sum"] }))).await;
    assert_eq!(load.status, 202, "{}", load.body);
    app.run(Job::Load(batch), None).await.unwrap();
    let read = boss.get(&format!("/v1/imports/{batch}")).await.body;
    assert_eq!((&read["state"], of_ways(&read)), (&json!("done"), (json!(0), json!(0), json!(3))), "{read}");
    assert_eq!(ways(&pool).await, was);

    // And the database itself says no to whatever says it is an import.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    let refused = sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_other' WHERE token_ref = 'tok_ada'").execute(&mut *tx).await;
    assert_eq!(refused.unwrap_err().into_database_error().unwrap().code().unwrap(), "HB013");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_is_not_taken_from_somebody_harbor_charges_by_giving_it_to_another_payer(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let fay = id(&pool, "people", "fay").await;
    let reason = json!({ "about": "payer", "key": fay, "reason": "Matched by hand." });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
    let moved = turn(&app, &boss, &north, json!({ "what": "people", "who": { "people": [fay] } })).await;
    assert_eq!(moved["state"], "switched", "{moved}");
    let was = ways(&pool).await;
    // Ada is still run by the other system, so only what Fay has holds this back.
    let given = load(&app, &clubs(&[("payment_methods", "t3,fay,N,demo,tok_fay,card,true", "t3,ada,N,demo,tok_fay,card,false")])).await;
    assert_eq!((of_ways(&json!(given)), ways(&pool).await), ((json!(0), json!(0), json!(1)), was));

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    let give = "UPDATE billing.payment_method SET is_default = false, account_id = (SELECT account_id FROM billing.payment_method WHERE token_ref = 'tok_ada') WHERE token_ref = 'tok_fay'";
    let refused = sqlx::query(give).execute(&mut *tx).await;
    assert_eq!(refused.unwrap_err().into_database_error().unwrap().code().unwrap(), "HB013");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_delivery_that_looks_odd_waits_and_changes_nothing(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let choice = json!({ "every_minutes": 5, "full_every_days": 1, "shrink_percent": 20, "stopped": false });
    assert_eq!(boss.send("PUT", "/v1/feeds/old", Some(choice.clone())).await.status, 200);
    assert_eq!(boss.send("PUT", "/v1/feeds/old", Some(choice)).await.status, 428);

    let send = async |name: &str, files: Folder, ready: Value| {
        for (file, bytes) in files {
            app.files.put(&format!("incoming/old/{name}/{file}"), bytes).await.unwrap();
        }
        // Without the last file nothing is taken, because more may be on the way.
        crate::common::program(&app).await.run(Job::Follow, None).await.unwrap();
        let before: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.import_batch WHERE name = $1").bind(name).fetch_one(&pool).await.unwrap();
        app.files.put(&format!("incoming/old/{name}/ready.json"), ready.to_string().into_bytes()).await.unwrap();
        crate::common::program(&app).await.run(Job::Follow, None).await.unwrap();
        let batch: Uuid = sqlx::query_scalar("SELECT id FROM platform.import_batch WHERE name = $1 ORDER BY created_at DESC LIMIT 1")
            .bind(name)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(before, 0, "{name}");
        crate::common::program(&app).await.run(Job::Check(batch), None).await.unwrap();
        crate::common::program(&app).await.run(Job::Load(batch), None).await.unwrap();
        // The files go with the look after the import has come to an end.
        assert!(!app.files.list("incoming/").await.unwrap().is_empty());
        crate::common::program(&app).await.run(Job::Follow, None).await.unwrap();
        assert!(app.files.list("incoming/").await.unwrap().is_empty());
        boss.get(&format!("/v1/imports/{batch}")).await.body
    };
    let part = |name: &str, text: &str| Folder::from([(MANIFEST.to_string(), manifest("old").into_bytes()), (format!("{name}.csv"), text.as_bytes().to_vec())]);
    let phone = part("contacts", "id,person_id,kind,value,is_primary\nk1,ada,phone,+12025550177,true\n");

    let first = send("0", phone.clone(), json!({ "whole": false })).await;
    assert!(first["state"] == "ready" && first["held_why"][0].as_str().unwrap().starts_with("The first delivery"), "{first}");
    // It brings a new club with memberships, so a person looks at it first.
    let whole = send("1", clubs(&[]), json!({ "taken_at": "2030-01-01T10:00:00Z" })).await;
    assert!(
        whole["state"] == "ready" && whole["held_why"][0].as_str().unwrap().starts_with("Nobody has said yet who charges the members at Tidewater "),
        "{whole}"
    );
    let path = format!("/v1/imports/{}", whole["id"].as_str().unwrap());
    let r = boss.send("POST", &format!("{path}/load"), Some(json!({ "files_sum": whole["files_sum"] }))).await;
    assert_eq!(r.status, 202, "{}", r.body);
    crate::common::program(&app).await.run(Job::Load(whole["id"].as_str().unwrap().parse().unwrap()), None).await.unwrap();
    assert_eq!(boss.get(&path).await.body["state"], "done");
    let part = send("2", phone, json!({ "whole": false, "taken_at": "2030-01-01T10:05:00Z" })).await;
    assert_eq!((&part["state"], &part["counts"][0]["updated"], &part["counts"][0]["missing"]), (&json!("done"), &json!(1), &json!(0)), "{part}");

    // An older export that took longer to arrive must not undo a newer one.
    let old = send("3", clubs(&[]), json!({ "taken_at": "2030-01-01T10:01:00Z" })).await;
    assert_eq!(old["state"], "ready", "{old}");
    // Both by the clock of the club, which is five hours behind.
    assert!(old["held_why"][0].as_str().unwrap().starts_with("This export was made at 2030-01-01 05:01, and a newer or equal"), "{old}");
    let steps = boss.get(&format!("/v1/moves/{north}")).await.body["steps"].clone();
    let current = steps.as_array().unwrap().iter().find(|s| s["key"] == "current").unwrap();
    assert!(current["evidence"].as_str().unwrap().ends_with("The newest data is from 2030-01-01 05:05."), "{current}");
    let mut short = clubs(&[("people", "fay,Fay,Lund,1985-07-08,N\n", "")]);
    for gone in ["memberships", "membership_people", "payment_methods"] {
        short.remove(&format!("{gone}.csv"));
    }
    let short = send("4", short, json!({ "taken_at": "2030-01-01T10:10:00Z" })).await;
    assert_eq!((&short["state"], short["held_why"].as_array().unwrap().len()), (&json!("ready"), 3), "{short}");
    let phone: String = sqlx::query_scalar("SELECT value FROM people.person_contact c JOIN people.person p ON p.id = c.person_id WHERE p.first_name = 'Ada'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(phone, "+12025550177");
    let feed = &boss.get("/v1/feeds").await.body[0];
    assert_eq!((&feed["waiting"], &feed["late"], &feed["data_from"]), (&json!(2), &json!(false), &json!("2030-01-01T10:05:00Z")), "{feed}");

    // Somebody who is gone from a complete export is marked and stays.
    let gone =
        send("5", clubs(&[("contacts", "k2,di,phone,+12025550102,true\n", ""), ("contacts", "0101", "0177")]), json!({ "taken_at": "2030-01-01T10:15:00Z" }))
            .await;
    assert_eq!(gone["state"], "ready", "one of two phones is more than a fifth");
    let batch = gone["id"].as_str().unwrap().parse().unwrap();
    // Between the check and the look at what is odd, nobody loads it past that look.
    sqlx::query("UPDATE platform.import_batch SET held_why = '{}' WHERE id = $1").bind(batch).execute(&pool).await.unwrap();
    assert_eq!((&gone["loads_itself"], &boss.get(&format!("/v1/imports/{batch}")).await.body["loads_itself"]), (&json!(false), &json!(true)));
    assert_eq!(boss.send("POST", &format!("/v1/imports/{batch}/load"), Some(json!({}))).await.status, 409);
    harbor::moves::feeds::arrived(&app, batch).await.unwrap();
    assert_eq!(boss.get(&format!("/v1/imports/{batch}")).await.body["held_why"], gone["held_why"]);
    assert_eq!(boss.send("POST", &format!("/v1/imports/{batch}/load"), Some(json!({}))).await.status, 202);
    crate::common::program(&app).await.run(Job::Load(batch), None).await.unwrap();
    let marked: Vec<String> = sqlx::query_scalar("SELECT source_key FROM platform.import_record WHERE gone_at IS NOT NULL").fetch_all(&pool).await.unwrap();
    assert_eq!(marked, ["k2"]);
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM people.person_contact").fetch_one(&pool).await.unwrap(), 2);

    // Silence is told once.
    sqlx::query("UPDATE platform.import_batch SET finished_at = finished_at - interval '1 hour'").execute(&pool).await.unwrap();
    for _ in 0..2 {
        crate::common::program(&app).await.run(Job::Follow, None).await.unwrap();
    }
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.outbox_event WHERE type = 'import.late'").fetch_one(&pool).await.unwrap(), 1);

    // Nobody is there to see a wrong currency in a delivery, so it waits for somebody.
    let euros = clubs(&[("memberships", "50.00,USD", "50.00,EUR"), ("balances", "20.00,USD", "20.00,EUR")]);
    let euros = send("6", euros, json!({ "taken_at": "2030-01-01T10:20:00Z" })).await;
    let told = |file: &str| format!("1 row of {file}.csv at Tidewater North is in EUR. The club charges in USD.");
    assert_eq!((&euros["state"], &euros["held_why"]), (&json!("ready"), &json!([told("balances"), told("memberships")])), "{euros}");
    let load = format!("/v1/imports/{}/load", euros["id"].as_str().unwrap());
    assert_eq!(boss.send("POST", &load, Some(json!({}))).await.status, 409);
    assert_eq!(boss.send("POST", &load, Some(json!({ "currencies_right": true }))).await.status, 202);
}

/// Harbor with regular updates. The first starts no jobs, so whatever it should start is lost. The second does its own work.
async fn loses_jobs(pool: &PgPool) -> (App, App, Client) {
    let loses = app(pool.clone());
    let boss = someone(&loses, ALL).await;
    let choice = json!({ "every_minutes": 5, "full_every_days": 1, "shrink_percent": 20, "stopped": false });
    assert_eq!(boss.send("PUT", "/v1/feeds/old", Some(choice)).await.status, 200);
    let works = App { work: Work::Here, ..loses.clone() };
    (loses, works, boss)
}

/// A complete delivery that was laid in the folder and taken.
async fn arrives(app: &App, minute: u32) -> Uuid {
    let taken = Utc.with_ymd_and_hms(2030, 1, 1, 10, minute, 0).unwrap();
    harbor::moves::feeds::put(app, "old", &clubs(&[]), true, Some(taken)).await.unwrap();
    app.run(Job::Follow, None).await.unwrap();
    sqlx::query_scalar("SELECT id FROM platform.import_batch ORDER BY created_at DESC LIMIT 1").fetch_one(&app.pool).await.unwrap()
}

async fn state(pool: &PgPool, batch: Uuid) -> String {
    sqlx::query_scalar("SELECT state FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(pool).await.unwrap()
}

/// The regular work, after everything that is open has stood still for so long.
async fn look_after(app: &App, minutes: i32) {
    sqlx::query("UPDATE platform.import_batch SET updated_at = now() - make_interval(mins => $1) WHERE state IN ('checking', 'loading')")
        .bind(minutes)
        .execute(&app.pool)
        .await
        .unwrap();
    app.run(Job::Follow, None).await.unwrap();
}

/// It brings new clubs with memberships, so it waits until a person has looked at it.
async fn a_person_loads(boss: &Client, batch: Uuid) {
    let path = format!("/v1/imports/{batch}");
    for _ in 0..600 {
        let import = boss.get(&path).await.body;
        // Checked, and Harbor has said that it does not load this by itself.
        if import["state"] != "checking" && import["loads_itself"] != true {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let import = boss.get(&path).await.body;
    assert_eq!((&import["state"], import["needs_person"].as_array().unwrap().len()), (&json!("ready"), 2), "{import}");
    let r = boss.send("POST", &format!("{path}/load"), Some(json!({ "files_sum": import["files_sum"] }))).await;
    assert_eq!(r.status, 202, "{}", r.body);
}

async fn ends(pool: &PgPool, batch: Uuid) -> String {
    for _ in 0..600 {
        if !matches!(state(pool, batch).await.as_str(), "checking" | "ready" | "loading") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    state(pool, batch).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_delivery_whose_check_was_lost_is_checked_and_loaded_later(pool: PgPool) {
    let (loses, works, boss) = loses_jobs(&pool).await;
    let batch = arrives(&loses, 0).await;
    look_after(&works, 10).await;
    assert_eq!(state(&pool, batch).await, "checking", "its job may still wait in the queue");
    assert!(!loses.files.list("incoming/").await.unwrap().is_empty(), "nothing is removed that nobody checked");

    // Somebody is at it, however long it takes.
    let mut other = pool.acquire().await.unwrap();
    let key = harbor::db::lock_key(&format!("check import {batch}"));
    sqlx::query("SELECT pg_advisory_lock($1)").bind(key).execute(&mut *other).await.unwrap();
    look_after(&works, 600).await;
    loses.run(Job::Check(batch), None).await.unwrap();
    let tries: i16 = sqlx::query_scalar("SELECT taken_up FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&pool).await.unwrap();
    assert_eq!((state(&pool, batch).await.as_str(), tries), ("checking", 0));
    sqlx::query("SELECT pg_advisory_unlock($1)").bind(key).execute(&mut *other).await.unwrap();

    look_after(&works, 21).await;
    a_person_loads(&boss, batch).await;
    look_after(&works, 21).await;
    assert_eq!(ends(&pool, batch).await, "done");
    works.run(Job::Follow, None).await.unwrap();
    assert!(loses.files.list("incoming/").await.unwrap().is_empty());
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM people.person").fetch_one(&pool).await.unwrap(), 5);

    // The job that was thought lost comes after all, and finds nothing to do.
    let kept = "INSERT INTO platform.import_problem (batch_id, severity, file, message) VALUES ($1, 'warning', 'people', 'Look at this')";
    sqlx::query(kept).bind(batch).execute(&pool).await.unwrap();
    loses.run(Job::Check(batch), None).await.unwrap();
    loses.run(Job::Load(batch), None).await.unwrap();
    let kept: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.import_problem WHERE batch_id = $1 AND message = 'Look at this')")
        .bind(batch)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(kept && state(&pool, batch).await == "done");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_load_that_was_lost_half_way_carries_on_and_brings_nothing_twice(pool: PgPool) {
    let (loses, works, boss) = loses_jobs(&pool).await;
    let batch = arrives(&loses, 0).await;
    loses.run(Job::Check(batch), None).await.unwrap();
    a_person_loads(&boss, batch).await;
    assert_eq!(state(&pool, batch).await, "loading");
    // Its time is up after the first rows, and what it hands back is lost.
    loses.run(Job::Load(batch), Some(std::time::Duration::ZERO)).await.unwrap();
    let half = async || {
        sqlx::query_as::<_, (i32, i32, bool)>("SELECT rows_done, rows_total, half_written FROM platform.import_batch WHERE id = $1")
            .bind(batch)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let (done, total, open) = half().await;
    assert!(done > 0 && done < total && open, "{done} of {total}");

    look_after(&works, 21).await;
    assert_eq!((ends(&pool, batch).await.as_str(), half().await), ("done", (total, total, false)));
    let (kept, records): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT sum((c ->> 'created')::bigint)::bigint FROM platform.import_batch, jsonb_array_elements(counts) c WHERE id = $1), (SELECT count(*) FROM platform.import_record)",
    )
    .bind(batch)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((kept, records), (i64::from(total), i64::from(total)), "every row once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_check_that_is_lost_three_times_is_failed_and_can_be_pressed_again(pool: PgPool) {
    let (loses, works, boss) = loses_jobs(&pool).await;
    let batch = arrives(&loses, 0).await;
    let check = format!("/v1/imports/{batch}/check");
    for lost in 1..=3 {
        assert_eq!(state(&pool, batch).await, "checking", "lost {lost} times");
        assert_eq!(boss.send("POST", &check, None).await.status, 409);
        look_after(&loses, 21).await;
    }
    let told = boss.get(&format!("/v1/imports/{batch}")).await.body;
    assert!(told["state"] == "failed" && told["failure"].as_str().unwrap().contains("Press Check again."), "{told}");
    assert_eq!(boss.send("POST", &check, None).await.status, 202);

    // Lost once more. The count began again.
    look_after(&works, 21).await;
    a_person_loads(&boss, batch).await;
    look_after(&works, 21).await;
    assert_eq!(ends(&pool, batch).await, "done");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn gates_hold_a_club_until_someone_with_the_right_says_why(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let clerk = someone(&app, &["imports.run", "people.read", "billing.read"]).await;
    let (north, south) = (start(&boss, "Tidewater North").await, start(&boss, "Tidewater South").await);
    load(&app, &clubs(&[])).await;

    let path = format!("/v1/moves/{north}/turns");
    let refused = clerk.send("POST", &path, Some(json!({ "what": "club" }))).await;
    assert_eq!(refused.status, 409);
    for gate in ["Data comparison", "Billing comparison", "Payment methods", "Desk staff ready", "Rehearsal"] {
        assert!(refused.body["detail"].as_str().unwrap().contains(gate), "{gate}: {}", refused.body);
    }
    let over = format!("/v1/moves/{north}/gates/billing/pass");
    assert_eq!(clerk.send("PUT", &over, Some(json!({ "reason": "I would rather not wait." }))).await.status, 403);
    assert_eq!(boss.send("PUT", &over, Some(json!({ "reason": "because" }))).await.status, 422);
    pass(&boss, &north).await;
    let logged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM platform.audit_log WHERE action = 'move.gate_passed_over' AND after ->> 'reason' = 'This is only a test club.'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(logged, 5);
    assert_eq!(boss.send("DELETE", &over, None).await.status, 204);
    assert!(
        clerk.send("POST", &path, Some(json!({ "what": "club" }))).await.body["detail"].as_str().unwrap().starts_with("This club cannot switch yet. Billing")
    );
    pass(&boss, &north).await;
    assert_eq!(turn(&app, &clerk, &north, json!({ "what": "club" })).await["state"], "switched");

    // The other club is where it was, and exports go on changing it.
    let all = boss.get("/v1/moves").await.body;
    let of = |id: &str| all.as_array().unwrap().iter().find(|m| m["id"] == id).unwrap().clone();
    assert_eq!((&of(&north)["state"], &of(&south)["state"], &of(&south)["next"]), (&json!("switched"), &json!("preparing"), &json!("collect")), "{all}");
    let next = load(&app, &clubs(&[("contacts", "0101", "0198"), ("contacts", "0102", "0197")])).await;
    assert_eq!((sums(&next).1, sums(&next).3), (1, 1), "South changed, and North was held");
    let incoming = boss.get(&format!("/v1/moves/{north}/incoming")).await.body;
    assert_eq!((incoming.as_array().unwrap().len(), &incoming[0]["values"]["value"]), (1, &json!("+12025550198")), "{incoming}");
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/incoming/{}/settle", incoming[0]["id"].as_str().unwrap()), None).await.status, 204);
    assert_eq!(boss.get(&format!("/v1/moves/{north}/incoming")).await.body, json!([]));
    assert!(next.reconcile.unwrap().agrees);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_switch_happens_once_however_often_it_is_run_and_can_be_stopped_before(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let path = format!("/v1/moves/{north}/turns");
    let ada = id(&pool, "people", "ada").await;

    let first = boss.send("POST", &path, Some(json!({ "what": "club" }))).await.body;
    assert_eq!(boss.send("POST", &path, Some(json!({ "what": "club" }))).await.status, 409);
    // While it is under way no import may start.
    let e = run_folder(&app, &clubs(&[]), "late", false, &actor()).await.err().unwrap().to_string();
    assert!(e.contains("switching right now"), "{e}");
    assert_eq!(boss.send("POST", &format!("{path}/{}/stop", first["id"].as_str().unwrap()), None).await.body["state"], "stopped");
    crate::common::program(&app).await.run(Job::Turn(first["id"].as_str().unwrap().parse().unwrap()), None).await.unwrap();
    assert_eq!(rename(&boss, ada, "Addie").await.body["type"], "run_there");

    let second = boss.send("POST", &path, Some(json!({ "what": "club" }))).await.body["id"].as_str().unwrap().to_string();
    let job = Job::Turn(second.parse().unwrap());
    let runs = (0..4).map(|_| {
        let app = app.clone();
        tokio::spawn(async move { crate::common::program(&app).await.run(job, None).await })
    });
    for run in runs.collect::<Vec<_>>() {
        run.await.unwrap().unwrap();
    }
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.audit_log WHERE action = 'move.switched'").fetch_one(&pool).await.unwrap(), 1);
    assert_eq!(boss.send("POST", &format!("{path}/{second}/stop"), None).await.status, 409);
    assert_eq!(rename(&boss, ada, "Addie").await.status, 200);

    // Switched is not yet charged: the list and the number on it have to be confirmed.
    let club = id(&pool, "clubs", "N").await;
    assert!(!may_charge(&pool, club, ada).await);
    assert_eq!(boss.get(&format!("{path}/{second}/payers")).await.body.as_array().unwrap().len(), 2);
    let confirm = format!("{path}/{second}/confirm");
    // Three memberships are past what anybody billed, so somebody has to say who did.
    let open = boss.send("POST", &confirm, Some(json!({ "payers": 2, "settled": "Report 13" }))).await;
    assert_eq!(open.status, 409);
    assert!(open.body["detail"].as_str().unwrap().starts_with("It is open who billed some days of 3 memberships."), "{}", open.body);
    let due = boss.get(&format!("{path}/{second}/unbilled")).await.body;
    let ids: Vec<_> = due.as_array().unwrap().iter().map(|d| d["membership_id"].clone()).collect();
    let harbor = json!({ "memberships": ids, "reason": "Their last run was before the switch." });
    let said = boss.send("PUT", &format!("{path}/{second}/unbilled"), Some(harbor)).await;
    assert!(said.body.as_array().unwrap().iter().all(|d| d["reason"].is_string()), "{}", said.body);
    assert_eq!(boss.send("POST", &confirm, Some(json!({ "payers": 3 }))).await.status, 422);
    accept(&boss, &north, &second).await;
    assert!(!may_charge(&pool, club, ada).await);
    assert_eq!(let_charge(&boss, &format!("{path}/{second}"), 2).await.status, 200);
    assert!(may_charge(&pool, club, ada).await);
}

/// Every way in which it can be open who shares a bill, how it comes about, and what the answer has to say.
const SHARES_OPEN: &[(&str, &str, &str)] = &[
    ("no_import", "UPDATE platform.import_batch SET whole = false", "no complete import is in"),
    ("not_checked", "UPDATE platform.import_batch SET shares = NULL", "from before Harbor looked at shared bills"),
    ("not_said", "UPDATE platform.nobody_shares SET source = 'another'", "open the last import and say so there"),
    (
        "shown",
        "UPDATE platform.import_batch SET shares = '{\"said\": \"nobody\", \"against\": [\"m1\", \"m4\"]}'",
        "for these memberships: m1, m4. Load all files again",
    ),
    ("file_missing", "UPDATE platform.import_batch SET shares = '{\"said\": \"before\", \"against\": []}'", "An earlier import said who shares a bill"),
    (
        "of_a_later_version",
        "CREATE OR REPLACE FUNCTION platform.shares_open(source text) RETURNS text LANGUAGE sql STABLE AS $$ SELECT 'of_a_later_version' $$",
        "(of_a_later_version)",
    ),
];

async fn shares_open(pool: &PgPool) -> Option<String> {
    sqlx::query_scalar("SELECT platform.shares_open('old')").fetch_one(pool).await.unwrap()
}

/// Puts back what the test changed, so that it is settled again.
async fn settle_shares(pool: &PgPool, function: &str) {
    let mut db = pool.acquire().await.unwrap();
    for sql in [
        "UPDATE platform.import_batch SET whole = true, shares = '{\"said\": \"nobody\", \"against\": []}'",
        "UPDATE platform.nobody_shares SET source = 'old'",
    ] {
        sqlx::raw_sql(sql).execute(&mut *db).await.unwrap();
    }
    sqlx::raw_sql(sqlx::AssertSqlSafe(function.to_string())).execute(&mut *db).await.unwrap();
    drop(db);
    assert_eq!(shares_open(pool).await, None);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_switched_or_charged_while_it_is_open_who_shares_a_bill(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let real: String = sqlx::query_scalar("SELECT pg_get_functiondef('platform.shares_open(text)'::regprocedure)").fetch_one(&pool).await.unwrap();
    let (n, ada, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "ada").await, id(&pool, "people", "fay").await);
    let path = format!("/v1/moves/{north}/turns");
    let last: Uuid = sqlx::query_scalar("SELECT id FROM platform.import_batch WHERE state = 'done' AND whole ORDER BY finished_at DESC LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();

    for (why, sql, says) in SHARES_OPEN {
        sqlx::raw_sql(*sql).execute(&pool).await.unwrap();
        assert_eq!(shares_open(&pool).await.as_deref(), Some(*why));
        for body in [json!({ "what": "club" }), json!({ "what": "people", "who": { "people": [fay] } })] {
            let no = boss.send("POST", &path, Some(body)).await;
            assert_eq!(no.status, 409, "{why}: {}", no.body);
            assert!(no.body["detail"].as_str().unwrap().contains(says), "{why}: {}", no.body);
        }
        let steps = boss.get(&format!("/v1/moves/{north}")).await.body["steps"].clone();
        let way = steps.as_array().unwrap().iter().find(|s| s["key"] == "switch").unwrap()["in_the_way"].clone();
        let open = way.as_array().unwrap().iter().find(|w| w["step"] == "check" && w["message"].as_str().unwrap().contains(says));
        let to = if *why == "not_said" { json!(last) } else { Value::Null };
        assert_eq!(open.unwrap_or_else(|| panic!("{why}: {way}"))["import_id"], to, "{why}");
        settle_shares(&pool, &real).await;
    }
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.move_turn").fetch_one(&pool).await.unwrap(), 0);

    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    let confirm = format!("{path}/{}/confirm", switched["id"].as_str().unwrap());
    for (why, sql, says) in SHARES_OPEN {
        sqlx::raw_sql(*sql).execute(&pool).await.unwrap();
        let no = boss.send("POST", &confirm, Some(json!({ "payers": 2, "settled": "Report 13" }))).await;
        assert_eq!(no.status, 409, "{why}: {}", no.body);
        assert!(no.body["detail"].as_str().unwrap().contains(says), "{why}: {}", no.body);
        assert!(!may_charge(&pool, n, ada).await, "{why}");
        settle_shares(&pool, &real).await;
    }
    stopped(&boss, &north, &switched, 2).await;
    assert!(may_charge(&pool, n, ada).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_shares_a_bill_is_asked_again_inside_the_switch_however_many_press(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let clerk = someone(&app, &["imports.run", "people.read"]).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let path = format!("/v1/moves/{north}/turns");
    let club = || Some(json!({ "what": "club" }));
    // Two people press at the same moment, and one of them starts it.
    let press = async || -> Uuid {
        let (one, two) = tokio::join!(boss.send("POST", &path, club()), clerk.send("POST", &path, club()));
        let mut both = [one.status.as_u16(), two.status.as_u16()];
        both.sort();
        assert_eq!(both, [202, 409], "{} {}", one.body, two.body);
        let begun = if one.status == 202 { one.body } else { two.body };
        begun["id"].as_str().unwrap().parse().unwrap()
    };
    let run_twice = async |turn: Uuid| {
        let runs = [app.clone(), app.clone()].map(|app| tokio::spawn(async move { app.run(Job::Turn(turn), None).await }));
        for run in runs {
            run.await.unwrap().unwrap();
        }
    };

    // It was settled when they pressed, and is not when the switch happens.
    let first = press().await;
    let shown = "UPDATE platform.import_batch SET shares = '{\"said\": \"nobody\", \"against\": [\"m4\"]}'";
    sqlx::raw_sql(shown).execute(&pool).await.unwrap();
    run_twice(first).await;
    let held = now(&boss, &north, &first.to_string()).await;
    assert_eq!(held["state"], "stopped", "{held}");
    assert!(held["failure"].as_str().unwrap().contains("for these memberships: m4."), "{held}");
    assert_eq!(rename(&boss, id(&pool, "people", "ada").await, "Addie").await.body["type"], "run_there", "nothing was switched");

    sqlx::raw_sql("UPDATE platform.import_batch SET shares = '{\"said\": \"nobody\", \"against\": []}'").execute(&pool).await.unwrap();
    let second = press().await;
    let (_, late) = tokio::join!(run_twice(second), clerk.send("POST", &path, club()));
    assert_eq!(late.status, 409, "{}", late.body);
    assert_eq!(now(&boss, &north, &second.to_string()).await["state"], "switched");
    let times: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'move.switched'").fetch_one(&pool).await.unwrap();
    assert_eq!(times, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_refused_because_an_import_is_not_finished_says_so(pool: PgPool) {
    let e = sqlx::raw_sql("DO $$ BEGIN RAISE EXCEPTION 'not finished' USING ERRCODE = 'HB015'; END $$").execute(&pool).await.unwrap_err();
    let harbor::error::Error::Told(told) = harbor::error::Error::from(e) else { panic!("staff would see an error without words") };
    assert_eq!((told.status, told.detail.as_str()), (409, harbor::imports::HALF_WRITTEN));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn there_and_back_loses_no_change_and_doubles_no_money(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let (ada, fay, di) = (id(&pool, "people", "ada").await, id(&pool, "people", "fay").await, id(&pool, "people", "di").await);
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;

    assert_eq!(rename(&boss, ada, "Addie").await.status, 200);
    let note = boss.send("POST", &format!("/v1/people/{fay}/notes"), Some(json!({ "body": "Lost a glove." }))).await;
    assert_eq!(note.status, 201, "{}", note.body);
    sqlx::query("UPDATE people.person_contact SET ended_at = now() WHERE person_id = $1").bind(ada).execute(&pool).await.unwrap();
    // A member who moves to another club has not been removed.
    sqlx::query("UPDATE people.person SET home_club_id = $2, version = version + 1 WHERE id = $1")
        .bind(fay)
        .bind(id(&pool, "clubs", "S").await)
        .execute(&pool)
        .await
        .unwrap();
    // Ada pays 15.00 of the 20.00 owed.
    sqlx::query(
        "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
         SELECT gen_random_uuid(), '0190a000-0000-7000-8000-000000000001', current_date, x.code, CASE WHEN x.code = 'receivable' THEN a.id END, x.amount, 'USD', '{}'
         FROM billing.account a, (VALUES ('receivable', -1500), ('opening', 1500)) x(code, amount) WHERE a.person_id = $1",
    )
    .bind(ada)
    .execute(&pool)
    .await
    .unwrap();
    // The other club's work is not this club's change.
    assert_eq!(rename(&boss, di, "Dee").await.status, 200);

    let returned = back(&app, &boss, &north, &switched).await;
    assert_eq!((&returned["state"], &returned["open_changes"]), (&json!("back"), &json!(5)), "{returned}");
    assert_eq!(rename(&boss, ada, "Ad").await.body["type"], "run_there");
    let changes = format!("/v1/moves/{north}/turns/{}/changes", switched["id"].as_str().unwrap());
    let list = boss.get(&changes).await.body;
    let of = |file: &str, kind: &str| list.as_array().unwrap().iter().filter(|c| c["file"] == file && c["kind"] == kind).count();
    assert_eq!((of("people", "changed"), of("notes", "added"), of("contacts", "removed"), of("balances", "changed")), (2, 1, 1, 1), "{list}");
    let text = String::from_utf8(boss.get(&format!("{changes}.csv")).await.bytes).unwrap();
    assert!(text.contains("ada,Ada Moss,people,changed,preferred name,,Addie,open"), "{text}");
    assert!(text.contains("ada,Ada Moss,balances,changed,amount,20.00,5.00,open"), "{text}");
    let zip = boss.get(&format!("{changes}.zip")).await;
    assert_eq!((zip.status, &zip.bytes[..2]), (StatusCode::OK, &b"PK"[..]));

    // The current system does not have the changes yet. Its export must not undo them.
    let owes =
        "SELECT coalesce(sum(e.amount_minor), 0)::bigint FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id WHERE a.person_id = $1";
    let next = load(&app, &clubs(&[])).await;
    let name: Option<String> = sqlx::query_scalar("SELECT preferred_name FROM people.person WHERE id = $1").bind(ada).fetch_one(&pool).await.unwrap();
    assert_eq!(name.as_deref(), Some("Addie"));
    assert_eq!(sqlx::query_scalar::<_, i64>(owes).bind(ada).fetch_one(&pool).await.unwrap(), 500, "a payment taken in Harbor stays taken");
    assert!(next.warnings >= 3, "{}", next.warnings);
    assert_eq!(now(&boss, &north, switched["id"].as_str().unwrap()).await["open_changes"], 5);

    // Somebody typed them in. Harbor sees it, and says so without being told.
    let mut typed = clubs(&[
        ("people", "birth_date,home_club_id\n", "birth_date,home_club_id,preferred_name\n"),
        ("people", "1980-02-03,N", "1980-02-03,N,Addie"),
        ("people", "fay,Fay,Lund,1985-07-08,N", "fay,Fay,Lund,1985-07-08,S,"),
        ("people", "2016-05-06,N", "2016-05-06,N,"),
        ("people", "1979-01-02,N", "1979-01-02,N,"),
        ("people", "1990-04-05,S", "1990-04-05,S,"),
        ("contacts", "k1,ada,phone,+12025550101,true\n", ""),
        ("balances", "ada,N,20.00", "ada,N,5.00"),
    ]);
    let written: String = sqlx::query_scalar("SELECT to_char(written_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') FROM people.person_note")
        .fetch_one(&pool)
        .await
        .unwrap();
    typed.insert("notes.csv".into(), format!("id,person_id,body,author,written_at\nn9,fay,Lost a glove.,test,{written}\n").into_bytes());
    load(&app, &typed).await;
    let left = boss.get(&changes).await.body;
    let left: Vec<_> = left.as_array().unwrap().iter().filter(|c| c["state"] != "entered").map(|c| (c["file"].clone(), c["after"].clone())).collect();
    // The time a note was written cannot be typed into another system to the second, so that one is settled by hand.
    assert!(left.iter().all(|c| c.0 == "notes"), "{left:?}");
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM people.person_note").fetch_one(&pool).await.unwrap(), 1, "the note was not added twice");
    assert_eq!(sqlx::query_scalar::<_, i64>(owes).bind(ada).fetch_one(&pool).await.unwrap(), 500);

    // Switching again starts from fresh decisions.
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "club" }))).await.status, 409);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_changed_in_harbor_follows_its_exports_again_after_going_back(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;

    let m4 = id(&pool, "memberships", "m4").await;
    let change = async |body: Value| {
        let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(m4).fetch_one(&pool).await.unwrap();
        let made = Client { app: boss.app.clone(), headers: boss.headers.clone() }
            .with("if-match", &format!("\"{version}\""))
            .send("POST", &format!("/v1/memberships/{m4}/changes"), Some(body))
            .await;
        assert!(made.status.is_success(), "{}", made.body);
    };
    change(json!({ "kind": "price", "price_minor": 9000, "price_reason": "staff_override", "reason": "Agreed at the desk" })).await;
    change(json!({ "kind": "free_days", "until": day() + chrono::Days::new(3), "reason": "The pool was closed" })).await;
    change(
        json!({ "kind": "freeze", "freeze_kind": "medical", "on": day() + chrono::Days::new(10), "until": day() + chrono::Days::new(20), "reason": "A knee" }),
    )
    .await;

    back(&app, &boss, &north, &switched).await;
    let changes = format!("/v1/moves/{north}/turns/{}/changes", switched["id"].as_str().unwrap());
    let list = boss.get(&changes).await.body;
    let list = list.as_array().unwrap();
    let beside: Vec<_> = list.iter().filter(|c| c["file"] == "membership_changes").map(|c| c["after"]["what"].as_str().unwrap()).collect();
    assert_eq!(beside.len(), 2, "what no export shows is on the list too: {list:?}");
    assert!(list.iter().any(|c| c["file"] == "freezes" && c["kind"] == "added"), "{list:?}");
    let price = list.iter().find(|c| c["file"] == "memberships").unwrap();
    assert!(price["lines"].as_array().unwrap().contains(&json!({ "field": "amount", "was": "80.00", "now": "90.00" })), "{price}");
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM memberships.membership_change").fetch_one(&pool).await.unwrap(), 0);
    let kept: i32 = sqlx::query_scalar("SELECT jsonb_array_length(changes) FROM platform.move_membership WHERE membership_id = $1")
        .bind(m4)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 3, "nothing about it is forgotten");

    let paid = async || {
        let sql = "SELECT amount_minor FROM memberships.membership_price_line WHERE membership_id = $1";
        sqlx::query_scalar::<_, i64>(sql).bind(m4).fetch_all(&pool).await.unwrap()
    };
    assert_eq!(paid().await, [9000]);
    let at = |amount: &str| clubs(&[("memberships", "fay,active,2020-01-01,80.00", &format!("fay,active,2020-01-01,{amount}"))]);
    load(&app, &at("80.00")).await;
    assert_eq!(paid().await, [9000], "an export without the change does not undo it");
    load(&app, &at("90.00")).await;
    assert_eq!((now_of(&boss, &changes, "memberships").await, paid().await), ("entered".into(), vec![9000]));
    load(&app, &at("95.00")).await;
    assert_eq!(paid().await, [9500], "from then on its exports count as before");
}

/// The sample with a commitment on every membership.
fn committed(change: &[(&str, &str, &str)]) -> Folder {
    let until = [("memberships", "through\n", "through,commitment_ends_on\n"), ("memberships", "2020-01-31\n", "2020-01-31,2090-01-01\n")];
    clubs(&until.into_iter().chain(change.iter().copied()).collect::<Vec<_>>())
}

async fn alter(pool: &PgPool, boss: &Client, membership: Uuid, body: Value) {
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(membership).fetch_one(pool).await.unwrap();
    let made = Client { app: boss.app.clone(), headers: boss.headers.clone() }
        .with("if-match", &format!("\"{version}\""))
        .send("POST", &format!("/v1/memberships/{membership}/changes"), Some(body))
        .await;
    assert!(made.status.is_success(), "{}", made.body);
}

async fn life(pool: &PgPool, membership: Uuid) -> harbor_core::membership::Life {
    harbor::memberships::known(&mut pool.acquire().await.unwrap(), &[membership]).await.unwrap().remove(0).life
}

async fn listed(boss: &Client, path: &str, file: &str, says: &str) -> Value {
    let all = boss.get(path).await.body;
    let found = all.as_array().unwrap().iter().find(|c| c["file"] == file && c["after"].to_string().contains(says));
    found.unwrap_or_else(|| panic!("{file} {says} is not in {all}")).clone()
}

async fn deal(boss: &Client, id: &str, change: &Value, body: Value) -> common::Reply {
    Client { app: boss.app.clone(), headers: boss.headers.clone() }
        .with("if-match", &format!("\"{}\"", change["version"]))
        .send("PUT", &format!("/v1/moves/{id}/changes/{}", change["id"].as_str().unwrap()), Some(body))
        .await
}

async fn refused(pool: &PgPool, load: &Import, file: &str) -> Vec<(String, String)> {
    sqlx::query_as("SELECT source_key, message FROM platform.import_problem WHERE batch_id = $1 AND file = $2 AND severity = 'refused' ORDER BY source_key")
        .bind(load.id)
        .bind(file)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// A membership sold in Harbor, with one person on it.
async fn sold(pool: &PgPool, like: Uuid, on: chrono::NaiveDate) -> Uuid {
    let new = Uuid::now_v7();
    for sql in [
        "INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) SELECT $1, account_id, plan_id, club_id, 'active', $3 FROM memberships.membership WHERE id = $2",
        "INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on)
         SELECT gen_random_uuid(), $1, amount_minor, currency, 'imported', $3 FROM memberships.membership_price_line WHERE membership_id = $2",
        "INSERT INTO memberships.membership_person (id, membership_id, person_id, starts_on) SELECT gen_random_uuid(), $1, person_id, $3 FROM memberships.membership_person WHERE membership_id = $2",
    ] {
        sqlx::query(sql).bind(new).bind(like).bind(on).execute(pool).await.unwrap();
    }
    new
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_given_back_keeps_what_its_files_cannot_say(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &committed(&[])).await;
    let (m1, m2, m3, m4) = (
        id(&pool, "memberships", "m1").await,
        id(&pool, "memberships", "m2").await,
        id(&pool, "memberships", "m3").await,
        id(&pool, "memberships", "m4").await,
    );
    let ahead = |n: u64| day() + chrono::Days::new(n);
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO memberships.brought_price (id, membership_id, starts_on, amount_minor) VALUES (gen_random_uuid(), $1, '2021-01-01', 8000), (gen_random_uuid(), $1, $2, 9500)")
        .bind(m4)
        .bind(ahead(45))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;

    alter(&pool, &boss, m4, json!({ "kind": "price", "price_minor": 9000, "price_reason": "staff_override", "reason": "Agreed at the desk" })).await;
    let freeze =
        json!({ "kind": "freeze", "freeze_kind": "medical", "on": ahead(10), "until": ahead(20), "fee_minor": 1500, "waive": true, "reason": "A knee" });
    alter(&pool, &boss, m4, freeze).await;
    alter(&pool, &boss, m2, json!({ "kind": "buy_out", "last_day": ahead(30), "fee_minor": 24000, "waive": true, "reason": "Moves away" })).await;
    alter(&pool, &boss, m1, json!({ "kind": "cool_off", "waive": true, "reason": "Never came" })).await;
    let taken_back = life(&pool, m1).await.void_from;
    assert!(taken_back.is_some());
    back(&app, &boss, &north, &switched).await;

    let given = async |m: Uuid| {
        let sql = "SELECT given_back_at IS NOT NULL FROM memberships.membership WHERE id = $1";
        sqlx::query_scalar::<_, bool>(sql).bind(m).fetch_one(&pool).await.unwrap()
    };
    let today: chrono::NaiveDate = sqlx::query_scalar("SELECT (now() AT TIME ZONE 'America/New_York')::date").fetch_one(&pool).await.unwrap();
    assert_eq!((given(m1).await, given(m4).await, given(m3).await), (true, true, false), "what was billed before stays as it is");

    let path = format!("/v1/moves/{north}/turns/{}/changes", switched["id"].as_str().unwrap());
    let fay = async || {
        let l = life(&pool, m4).await;
        (l.price_on(today), l.price_on(ahead(50)), l.freezes.iter().map(|f| f.fee_minor).collect::<Vec<_>>())
    };
    assert_eq!(fay().await, (9000, 9500, vec![1500]));
    listed(&boss, &path, "membership_changes", "15.00").await;
    listed(&boss, &path, "membership_changes", "Nobody has billed this yet.").await;
    listed(&boss, &path, "membership_changes", "Taken back").await;
    let hers = boss.get(&format!("/v1/people/{}/timeline", id(&pool, "people", "fay").await)).await.body;
    let done: Vec<_> = hers["past"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert!(done.contains(&"price") && done.contains(&"freeze"), "her history still has it: {hers}");

    // Their export knows of nothing, so all of it stays.
    load(&app, &committed(&[])).await;
    assert_eq!((fay().await, life(&pool, m1).await.void_from), ((9000, 9500, vec![1500]), taken_back));
    let ended = listed(&boss, &path, "memberships", "ended").await;
    assert_eq!(ended["harbor_id"], m1.to_string());
    let theirs = deal(&boss, &north, &ended, json!({ "state": "theirs" })).await;
    assert_eq!(theirs.status, 200, "{}", theirs.body);
    load(&app, &committed(&[])).await;
    assert_eq!(life(&pool, m1).await.void_from, None, "their system has it running, and was chosen");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn keeping_theirs_takes_out_what_was_added_in_harbor(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let m4 = id(&pool, "memberships", "m4").await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    alter(&pool, &boss, m4, json!({ "kind": "freeze", "freeze_kind": "medical", "waive": true, "reason": "A knee" })).await;
    let new = sold(&pool, m4, day()).await;
    back(&app, &boss, &north, &switched).await;
    let path = format!("/v1/moves/{north}/turns/{}/changes", switched["id"].as_str().unwrap());

    let again = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "club" }))).await;
    assert_eq!(again.status, 409);
    assert!(again.body["detail"].as_str().unwrap().contains("still open"), "{}", again.body);

    for (file, about) in [("freezes", m4), ("memberships", new)] {
        let c = listed(&boss, &path, file, &about.to_string()).await;
        let said = deal(&boss, &north, &c, json!({ "state": "theirs" })).await;
        assert_eq!(said.status, 200, "{file}: {}", said.body);
        let c = listed(&boss, &path, file, &about.to_string()).await;
        assert_eq!(deal(&boss, &north, &c, json!({ "state": "open" })).await.status, 409, "it is gone, so it cannot wait again");
    }
    load(&app, &clubs(&[])).await;
    let state =
        async |m: Uuid| sqlx::query_scalar::<_, String>("SELECT state FROM memberships.membership WHERE id = $1").bind(m).fetch_one(&pool).await.unwrap();
    assert_eq!((state(m4).await, state(new).await), ("active".into(), "ended".into()));
    assert!(life(&pool, m4).await.freezes.is_empty());
    assert!(life(&pool, new).await.void_from.is_some());
    let next = day() + chrono::Months::new(2);
    let due = harbor::memberships::due(&mut pool.acquire().await.unwrap(), day(), next, 1, None, 100).await.unwrap();
    let who: Vec<Uuid> = due.iter().filter(|d| !d.periods.is_empty()).map(|d| d.membership_id).collect();
    assert!(who.contains(&m4) && !who.contains(&new), "she pays for one again, and once");
    let left = boss.get(&path).await.body;
    assert!(left.as_array().unwrap().iter().all(|c| c["state"] != "open"), "{left}");
    let again = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "club" }))).await;
    assert!(again.body["detail"].as_str().unwrap().starts_with("This club cannot switch yet"), "the gates are passed for one switch: {}", again.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_sold_in_harbor_and_typed_in_with_other_days_is_asked_about(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let (fay, m4) = (id(&pool, "people", "fay").await, id(&pool, "memberships", "m4").await);
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    let ahead = |n: u64| day() + chrono::Days::new(n);
    alter(&pool, &boss, m4, json!({ "kind": "freeze", "freeze_kind": "medical", "on": ahead(10), "until": ahead(20), "waive": true, "reason": "A knee" }))
        .await;
    sold(&pool, m4, ahead(1)).await;
    back(&app, &boss, &north, &switched).await;
    let path = format!("/v1/moves/{north}/turns/{}/changes", switched["id"].as_str().unwrap());

    let mut typed = clubs(&[("memberships", "m4,solo", &format!("m9,solo,N,fay,active,{},80.00,USD,never\nm4,solo", ahead(18)))]);
    typed.insert("freezes.csv".into(), format!("id,membership_id,starts_on,ends_on\nf9,m4,{},{}\n", ahead(40), ahead(50)).into_bytes());
    let held = async || {
        let sql = "SELECT (SELECT count(*) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1), (SELECT count(*) FROM memberships.membership_freeze WHERE membership_id = $2)";
        sqlx::query_as::<_, (i64, i64)>(sql).bind(fay).bind(m4).fetch_one(&pool).await.unwrap()
    };
    let first = load(&app, &typed).await;
    assert_eq!(held().await, (2, 1), "nobody is there twice");
    for (file, key) in [("memberships", "m9"), ("freezes", "f9")] {
        let asked = refused(&pool, &first, file).await;
        assert!(asked.len() == 1 && asked[0].0 == key && asked[0].1.contains("may be this one"), "{asked:?}");
        let c = listed(&boss, &path, file, "").await;
        let c = if file == "memberships" { listed(&boss, &path, file, &fay.to_string()).await } else { c };
        let said = deal(&boss, &north, &c, json!({ "state": "open", "source_key": key })).await;
        assert_eq!(said.status, 200, "{}", said.body);
    }
    let second = load(&app, &typed).await;
    assert_eq!((refused(&pool, &second, "memberships").await, refused(&pool, &second, "freezes").await), (vec![], vec![]));
    assert_eq!(held().await, (2, 1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_only_harbor_has_is_to_be_made_again_after_the_next_switch(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let m4 = id(&pool, "memberships", "m4").await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    alter(
        &pool,
        &boss,
        m4,
        json!({ "kind": "add_addon", "name": "Towels", "price_minor": 1000, "cadence": "monthly", "while_frozen": false, "reason": "Asked for it" }),
    )
    .await;
    back(&app, &boss, &north, &switched).await;
    let path = format!("/v1/moves/{north}/turns/{}/changes", switched["id"].as_str().unwrap());
    let extra = listed(&boss, &path, "membership_changes", "Towels").await;
    assert_eq!(deal(&boss, &north, &extra, json!({ "state": "harbor" })).await.status, 200);

    pass(&boss, &north).await;
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");
    let waits = async || {
        let m = boss.get(&format!("/v1/moves/{north}")).await.body;
        m["steps"].as_array().unwrap().iter().find(|s| s["key"] == "close").unwrap()["in_the_way"].to_string().contains("made again: 1")
    };
    assert!(waits().await, "an extra that nobody makes again is never billed");
    let extra = listed(&boss, &path, "membership_changes", "Towels").await;
    assert_eq!(deal(&boss, &north, &extra, json!({ "state": "entered" })).await.status, 200);
    assert!(!waits().await);
}

async fn now_of(boss: &Client, changes: &str, file: &str) -> String {
    let list = boss.get(changes).await.body;
    list.as_array().unwrap().iter().find(|c| c["file"] == file).unwrap()["state"].as_str().unwrap().into()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_added_for_a_member_who_changed_clubs_since_comes_back_too(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &with_classes(&[])).await;
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;

    let (fay, yoga, south) = (id(&pool, "people", "fay").await, id(&pool, "class_sessions", "y1").await, id(&pool, "clubs", "S").await);
    let note = boss.send("POST", &format!("/v1/people/{fay}/notes"), Some(json!({ "body": "Lost a glove." }))).await;
    assert_eq!(note.status, 201, "{}", note.body);
    let booked = boss.send("POST", "/v1/bookings", Some(json!({ "session_id": yoga, "person_id": fay, "reason": "Asked at the desk" }))).await;
    assert!(booked.status.is_success(), "{}", booked.body);
    sqlx::query(
        "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind) SELECT gen_random_uuid(), id, 'demo', 'tok_new', 'card' FROM billing.account WHERE person_id = $1",
    )
    .bind(fay)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE people.person SET home_club_id = $2, version = version + 1 WHERE id = $1").bind(fay).bind(south).execute(&pool).await.unwrap();

    back(&app, &boss, &north, &switched).await;
    let path = format!("/v1/moves/{north}/turns/{}/changes", switched["id"].as_str().unwrap());
    let open = async || {
        let list = boss.get(&path).await.body;
        let hers = list.as_array().unwrap().iter().filter(|c| c["person_id"] == fay.to_string() && c["state"] == "open");
        let mut hers: Vec<(String, String)> = hers.map(|c| (c["file"].as_str().unwrap().into(), c["kind"].as_str().unwrap().into())).collect();
        hers.sort();
        hers
    };
    let all =
        [("class_bookings", "added"), ("notes", "added"), ("payment_methods", "added"), ("people", "changed")].map(|(f, k)| (f.to_string(), k.to_string()));
    assert_eq!(open().await, all);

    // The next export knows of none of them, and takes none of them away.
    load(&app, &with_classes(&[])).await;
    assert_eq!(open().await, all);
    let kept: (i64, i64, i64, Uuid) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM people.person_note WHERE person_id = $1), (SELECT count(*) FROM bookings.booking WHERE person_id = $1 AND session_id = $2 AND state = 'booked'),
           (SELECT count(*) FROM billing.payment_method WHERE token_ref = 'tok_new'), (SELECT home_club_id FROM people.person WHERE id = $1)",
    )
    .bind(fay)
    .bind(yoga)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept, (1, 1, 1, south));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn some_people_first_with_everyone_who_pays_for_them(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let (ada, ben, cy, fay) =
        (id(&pool, "people", "ada").await, id(&pool, "people", "ben").await, id(&pool, "people", "cy").await, id(&pool, "people", "fay").await);
    let who = format!("/v1/moves/{north}/people");
    let along = boss.send("POST", &who, Some(json!({ "people": [ben] }))).await.body;
    let named: Vec<_> =
        along.as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap(), p["why"].as_str().unwrap_or("chosen"), p["must"].as_bool().unwrap())).collect();
    assert_eq!(named, [("Ben Moss", "chosen", false), ("Ada Moss", "Pays for Ben Moss", true), ("Cy Moss", "Same household as Ben Moss", false)]);
    let split = boss.send("POST", &who, Some(json!({ "people": [ben], "leave_out": [ada] }))).await;
    assert_eq!(
        (split.status.as_u16(), split.body["detail"].as_str().unwrap()),
        (422, "Ada Moss cannot stay behind while Ben Moss comes. The reason: Pays for Ben Moss.")
    );

    nobody_shares(&boss, &north).await;
    let body = json!({ "what": "people", "who": { "people": [ben], "leave_out": [cy] } });
    let refused = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(body.clone())).await;
    assert_eq!(refused.status, 409);
    assert!(refused.body["detail"].as_str().unwrap().contains("Ada Moss"), "{}", refused.body);
    let reason = json!({ "about": "payer", "key": ada, "reason": "Pays at the desk by check." });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
    let moved = turn(&app, &boss, &north, body).await;
    assert_eq!((&moved["state"], &moved["people"]), (&json!("switched"), &json!(2)));

    let club = id(&pool, "clubs", "N").await;
    assert_eq!(rename(&boss, ada, "Addie").await.status, 200);
    assert_eq!(rename(&boss, fay, "Fee").await.body["type"], "run_there");
    assert!(!may_charge(&pool, club, ada).await, "nobody confirmed that the other system stopped");
    let turns = format!("/v1/moves/{north}/turns/{}", moved["id"].as_str().unwrap());
    let off = String::from_utf8(boss.get(&format!("{turns}/payers.csv")).await.bytes).unwrap();
    assert_eq!(off, "number,name,stop billing,goes on there,pays by,last payment there\nada,Ada Moss,Solo,,card,\n");
    let (key, proved) =
        (common::with_key(&app, harbor::auth::PERMISSIONS).await, "UPDATE platform.staff_session SET proved_at = now() - make_interval(mins => $1)");
    sqlx::query(proved).bind(11).execute(&pool).await.unwrap();
    for file in ["payers.csv", "shares.csv", "billed.csv", "changes.csv", "changes.zip"] {
        let path = format!("{turns}/{file}");
        assert_eq!(key.get(&path).await.status, 403, "no key takes away {file}, which names people");
        assert_eq!(boss.get(&path).await.body["type"], "prove_again", "{file}");
    }
    sqlx::query(proved).bind(0).execute(&pool).await.unwrap();
    let fetched: Vec<Value> = sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'move.list_fetched'").fetch_all(&pool).await.unwrap();
    assert_eq!(fetched, [json!({ "file": "payers", "count": 1, "club_id": club })], "the one that was handed out, and none that was refused");
    stopped(&boss, &north, &moved, 1).await;
    assert!(may_charge(&pool, club, ada).await && !may_charge(&pool, club, fay).await);
    let from = async |at: &str| {
        let sql = "UPDATE platform.person_here h SET ended_at = NULL, charge_from = $2::text::timestamp AT TIME ZONE c.time_zone FROM platform.club c WHERE c.id = h.club_id AND h.person_id = $1";
        sqlx::query(sql).bind(ada).bind(at).execute(&pool).await.unwrap();
    };
    from("2025-03-10 15:00").await;
    assert!(!may_bill_fee(&pool, club, ada, "2025-03-10 14:59").await, "the other system charged that morning");
    assert!(may_bill_fee(&pool, club, ada, "2025-03-10 15:00").await && may_bill_fee(&pool, club, ada, "2025-04-01 09:00").await);
    assert!(!may_bill_fee(&pool, club, fay, "2025-04-01 09:00").await, "Fay is charged there");

    let next = load(&app, &clubs(&[("contacts", "0101", "0198"), ("memberships", "fay,active,2020-01-01,80.00", "fay,active,2020-01-01,85.00")])).await;
    assert_eq!((sums(&next).1, sums(&next).3), (1, 1), "{:?}", next.counts);
    assert!(next.reconcile.unwrap().agrees);
    let returned = back(&app, &boss, &north, &moved).await;
    assert_eq!((&returned["state"], &returned["open_changes"]), (&json!("back"), &json!(1)));
    let list = boss.get(&format!("{turns}/changes")).await.body;
    let only: Vec<_> = list.as_array().unwrap().iter().map(|c| (c["file"].as_str().unwrap(), c["person"].as_str().unwrap(), c["lines"].clone())).collect();
    // The days the current system billed itself are not on the list.
    assert_eq!(only, [("people", "Ada Moss", json!([{ "field": "preferred name", "was": "", "now": "Addie" }]))]);
    assert!(!may_charge(&pool, club, ada).await && !may_bill_fee(&pool, club, ada, "2025-04-01 09:00").await);
    // Harbor charges Ada again later. What happened in between was the other system's to charge.
    from("2025-06-02 08:00").await;
    assert!(!may_bill_fee(&pool, club, ada, "2025-06-02 07:59").await && may_bill_fee(&pool, club, ada, "2025-06-02 08:00").await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn trying_a_few_members_brings_only_them_and_what_they_hold(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let bring = async |chosen: Value| {
        let zip = harbor::imports::zip_up(&clubs(&[])).unwrap();
        let made = boss.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "all.zip", "size": zip.len() }] }))).await.body;
        let id: Uuid = made["id"].as_str().unwrap().parse().unwrap();
        app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();
        boss.send("POST", &format!("/v1/imports/{id}/check"), None).await;
        crate::common::program(&app).await.run(Job::Check(id), None).await.unwrap();
        let asked = boss.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({ "chosen": chosen }))).await;
        assert_eq!(asked.status, 202, "{}", asked.body);
        crate::common::program(&app).await.run(Job::Load(id), None).await.unwrap();
        boss.get(&format!("/v1/imports/{id}")).await.body
    };
    let split = bring(json!({ "people": ["ben"], "leave_out": ["ada"] })).await;
    assert_eq!((&split["state"], split["failure"].as_str().unwrap().starts_with("Ada Moss cannot stay behind")), (&json!("failed"), true), "{split}");
    let done = bring(json!({ "people": ["ben"] })).await;
    assert_eq!((&done["state"], &done["reconcile"]["agrees"]), (&json!("done"), &json!(true)), "{done}");
    let names: Vec<String> = sqlx::query_scalar("SELECT first_name FROM people.person ORDER BY 1").fetch_all(&pool).await.unwrap();
    assert_eq!(names, ["Ada", "Ben", "Cy"]);
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM memberships.membership").fetch_one(&pool).await.unwrap();
    assert_eq!((held, done["counts"].as_array().unwrap().iter().map(|c| c["left"].as_i64().unwrap()).sum::<i64>() > 0), (2, true));
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.import_record WHERE gone_at IS NOT NULL").fetch_one(&pool).await.unwrap(), 0);
    // Bringing everyone afterwards adds the rest and repeats nobody.
    load(&app, &clubs(&[])).await;
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM people.person").fetch_one(&pool).await.unwrap(), 5);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_the_last_import_changes_a_club_that_is_frozen(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let batch = async |files: &Folder| {
        let zip = harbor::imports::zip_up(files).unwrap();
        let made = boss.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "all.zip", "size": zip.len() }] }))).await.body;
        let id: Uuid = made["id"].as_str().unwrap().parse().unwrap();
        app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();
        boss.send("POST", &format!("/v1/imports/{id}/check"), None).await;
        crate::common::program(&app).await.run(Job::Check(id), None).await.unwrap();
        id
    };
    let last = batch(&clubs(&[("contacts", "0101", "0111")])).await;
    let load_last = format!("/v1/imports/{last}/load");
    assert_eq!(boss.send("POST", &load_last, Some(json!({ "last_for": north }))).await.status, 409, "not frozen yet");
    assert_eq!(boss.send("PUT", &format!("/v1/moves/{north}/freeze"), Some(json!({ "frozen": true }))).await.status, 200);

    let held = load(&app, &clubs(&[("contacts", "0101", "0133"), ("contacts", "0102", "0134")])).await;
    assert_eq!((sums(&held).1, sums(&held).3), (1, 1));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.incoming_change").fetch_one(&pool).await.unwrap(),
        0,
        "a frozen club gets it with the last import"
    );
    assert_eq!(boss.send("POST", &load_last, Some(json!({ "last_for": north }))).await.status, 202);
    crate::common::program(&app).await.run(Job::Load(last), None).await.unwrap();
    let phones: Vec<String> = sqlx::query_scalar("SELECT value FROM people.person_contact ORDER BY 1").fetch_all(&pool).await.unwrap();
    assert_eq!(phones, ["+12025550102", "+12025550111"]);

    // The sheet ticks what Harbor saw, and nobody else can.
    let sheet = boss.get(&format!("/v1/moves/{north}/sheet")).await.body;
    let line = |key: &str| sheet.as_array().unwrap().iter().find(|l| l["key"] == key).unwrap().clone();
    assert!(["freeze", "last_import", "reconcile"].iter().all(|k| line(k)["done_at"].is_string()), "{sheet}");
    assert!(line("switch")["done_at"].is_null());
    let mut tick = line("switch");
    tick["done"] = json!(true);
    let ticked = Client { app: app.clone(), headers: boss.headers.clone() }
        .with("if-match", "\"1\"")
        .send("PUT", &format!("/v1/moves/{north}/sheet/{}", tick["id"].as_str().unwrap()), Some(tick.clone()))
        .await;
    assert_eq!(ticked.status, 409);
    assert_eq!(boss.get(&format!("/v1/moves/{north}")).await.body["gates"][0]["passed"], true);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_rehearsal_goes_there_and_back_and_the_sample_is_fair(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let club = id(&pool, "clubs", "N").await;

    let sample = boss.send("POST", &format!("/v1/moves/{north}/sample"), None).await.body;
    let why = |name: &str| sample.as_array().unwrap().iter().find(|s| s["name"] == name).unwrap()["why"][0].as_str().unwrap().to_string();
    assert_eq!(sample.as_array().unwrap().len(), 4, "{sample}");
    assert_eq!(why("Fay Lund"), "An ordinary member");
    assert!(sample.to_string().contains("Solo, active, from 2020-01-01, 50.00 USD monthly, paid by Ada Moss"), "{sample}");
    for s in sample.as_array().unwrap() {
        let path = format!("/v1/moves/{north}/sample/{}", s["person_id"].as_str().unwrap());
        let with = Client { app: app.clone(), headers: boss.headers.clone() }.with("if-match", "\"1\"");
        assert_eq!(with.send("PUT", &path, Some(json!({ "state": "wrong" }))).await.status, 422);
        assert_eq!(with.send("PUT", &path, Some(json!({ "state": "right" }))).await.status, 200);
        assert_eq!(with.send("PUT", &path, Some(json!({ "state": "right" }))).await.status, 412);
    }
    load(&app, &clubs(&[("contacts", "0101", "0122")])).await;
    let again = boss.get(&format!("/v1/moves/{north}/sample")).await.body;
    let changed: Vec<_> = again.as_array().unwrap().iter().filter(|s| s["changed_since"] == true).map(|s| s["name"].clone()).collect();
    assert_eq!(changed, ["Ada Moss"]);

    let feed = json!({ "every_minutes": 1440, "full_every_days": 7, "shrink_percent": 20, "stopped": false });
    assert_eq!(boss.send("PUT", "/v1/feeds/old", Some(feed)).await.status, 200);
    assert_eq!(boss.send("PUT", &format!("/v1/moves/{north}/freeze"), Some(json!({ "frozen": true }))).await.status, 200);
    let there = turn(&app, &boss, &north, json!({ "what": "club", "rehearsal": true })).await;
    assert_eq!(rename(&boss, id(&pool, "people", "fay").await, "Fee").await.status, 200);
    assert!(!may_charge(&pool, club, id(&pool, "people", "fay").await).await);
    assert_eq!(
        boss.send("POST", &format!("/v1/moves/{north}/turns/{}/confirm", there["id"].as_str().unwrap()), Some(json!({ "payers": 2, "settled": "Report 13" })))
            .await
            .status,
        409
    );
    assert_eq!(sqlx::query_scalar::<_, String>("SELECT state FROM platform.club WHERE id = $1").bind(club).fetch_one(&pool).await.unwrap(), "planned");
    let gone = back(&app, &boss, &north, &there).await;
    assert_eq!(gone["open_changes"], 1);
    let gate = async || boss.get(&format!("/v1/moves/{north}")).await.body["gates"][4].clone();
    assert_eq!(gate().await["passed"], false);
    let change = boss.get(&format!("/v1/moves/{north}/turns/{}/changes", there["id"].as_str().unwrap())).await.body[0].clone();
    let settled = Client { app: app.clone(), headers: boss.headers.clone() }
        .with("if-match", "\"1\"")
        .send("PUT", &format!("/v1/moves/{north}/changes/{}", change["id"].as_str().unwrap()), Some(json!({ "state": "theirs" })))
        .await;
    assert_eq!(settled.status, 200, "{}", settled.body);
    assert_eq!(gate().await["passed"], true);
    // Their own value counts again, and the regular updates that were stopped for the rehearsal change the club as before.
    let ticked = async || {
        let sheet = boss.get(&format!("/v1/moves/{north}/sheet?rehearsal=true")).await.body;
        sheet.as_array().unwrap().iter().find(|l| l["key"] == "follow").unwrap()["done_at"].is_string()
    };
    assert!(!ticked().await);
    assert!(boss.get(&format!("/v1/moves/{north}")).await.body["frozen_at"].is_null());
    harbor::moves::feeds::put(&crate::common::program(&app).await, "old", &clubs(&[("contacts", "0101", "0144")]), true, Some(Utc::now())).await.unwrap();
    crate::common::program(&app).await.run(Job::Follow, None).await.unwrap();
    let new: Uuid = sqlx::query_scalar("SELECT id FROM platform.import_batch WHERE feed_id IS NOT NULL").fetch_one(&pool).await.unwrap();
    crate::common::program(&app).await.run(Job::Check(new), None).await.unwrap();
    crate::common::program(&app).await.run(Job::Load(new), None).await.unwrap();
    let phones: Vec<String> = sqlx::query_scalar("SELECT value FROM people.person_contact ORDER BY 1").fetch_all(&pool).await.unwrap();
    assert!(phones.contains(&"+12025550144".into()), "{phones:?}");
    assert!(ticked().await);
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM people.person WHERE preferred_name IS NOT NULL").fetch_one(&pool).await.unwrap(), 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn billing_is_proved_by_two_months_with_every_difference_explained(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let path = format!("/v1/moves/{north}/proofs");
    let month = async |month: &str, csv: &str| {
        let r = boss.send("POST", &path, Some(json!({ "month": month, "file_name": "run.csv", "csv": csv }))).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.body
    };
    let may = month("2030-05-14", "Member ID,Name,Billed\nADA,Ada,130.00\nfay,Fay,85.00\nzed,Zed,10.00\n").await;
    assert_eq!((&may["month"], &may["sums"]["same"], &may["sums"]["differ"]), (&json!("2030-05-01"), &json!(1), &json!(2)), "{may}");
    let keys: Vec<_> = may["causes"].as_array().unwrap().iter().map(|c| c["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["other", "unknown"]);
    let gate = async || boss.get(&format!("/v1/moves/{north}")).await.body["gates"][1].clone();
    month("2030-06-01", "Member ID,Name,Billed\nada,Ada,130.00\nfay,Fay,80.00\n").await;
    assert_eq!(gate().await["passed"], false);
    for key in ["other 2030-05-01", "unknown 2030-05-01"] {
        assert_eq!(
            boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(json!({ "about": "billing", "key": key, "reason": "A one time fee in May." })))
                .await
                .status,
            201
        );
    }
    assert_eq!(gate().await["passed"], true, "{}", gate().await);
    // A newer file for the same month takes the place of the older one, and a reason for May says nothing about June.
    month("2030-06-01", "Member ID,Name,Billed\nada,Ada,130.00\nfay,Fay,91.00\n").await;
    assert_eq!(gate().await["passed"], false);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.ledger_entry WHERE memo IS NOT NULL AND memo LIKE '%May%'").fetch_one(&pool).await.unwrap(),
        0
    );
}

/// The two clubs with a weekly swim at North and one yoga class.
fn with_classes(change: &[(&str, &str, &str)]) -> Folder {
    let mut f = clubs(&[]);
    let first = day() + chrono::Days::new(3);
    let (second, weekday) = (first + chrono::Days::new(7), first.format("%a").to_string().to_lowercase());
    for (name, text) in [
        ("class_types", "id,name,minutes,capacity\nswim,Morning swim,45,3\nyoga,Slow yoga,60,10\n".to_string()),
        ("rooms", "id,club_id,name,holds\npool,N,Pool,20\nhall,N,Hall,20\n".into()),
        ("coaches", "id,name\nco1,Iris Vale\n".into()),
        (
            "class_series",
            format!(
                "id,class_type_id,club_id,weekdays,at_time,minutes,capacity,room_id,coach_id,starts_on\nw1,swim,N,{weekday},09:00,45,3,pool,co1,2030-01-01\n"
            )
            .replace("2030-01-01", &first.to_string()),
        ),
        (
            "class_sessions",
            format!(
                "id,class_type_id,club_id,series_id,series_date,starts_at,minutes,capacity,room_id,coach_id,state\n\
                 x1,swim,N,w1,{first},{first}T14:00:00Z,45,3,pool,co1,open\nx2,swim,N,w1,{second},{second}T14:00:00Z,45,3,pool,co1,open\ny1,yoga,N,,,{first}T18:00:00Z,60,10,hall,,open\n"
            ),
        ),
        ("class_bookings", "id,session_id,person_id,state,booked_at\nq1,x1,fay,booked,2026-01-02T10:00:00Z\nq2,x1,cy,booked,2026-01-03T10:00:00Z\n".into()),
    ] {
        let mut text = text;
        for (_, from, to) in change.iter().filter(|c| c.0 == name) {
            assert!(text.contains(from), "{from} is not in {name}");
            text = text.replace(from, to);
        }
        f.insert(format!("{name}.csv"), text.into_bytes());
    }
    f
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn classes_follow_the_other_system_until_a_type_is_taken_over_and_can_go_back(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let first = load(&app, &with_classes(&[])).await;
    assert_eq!(first.counts.iter().map(|c| c.refused).sum::<i64>(), 0, "{:?}", first.counts);
    let quiet = sums(&load(&app, &with_classes(&[])).await);
    assert_eq!((quiet.0, quiet.1, quiet.3), (0, 0, 0));
    let (x1, x2) = (id(&pool, "class_sessions", "x1").await, id(&pool, "class_sessions", "x2").await);
    let session = async |id: Uuid| -> (String, i32) {
        sqlx::query_as("SELECT state, taken FROM bookings.session WHERE id = $1").bind(id).fetch_one(&pool).await.unwrap()
    };
    let kinds = async || boss.get(&format!("/v1/moves/{north}/classes")).await.body["kinds"].clone();
    let swim = kinds().await[0].clone();
    let held = |k: &Value| (k["name"].clone(), k["runner"].clone(), k["series"].clone(), k["sessions"].clone(), k["booked"].clone());
    assert_eq!(held(&swim), (json!("Morning swim"), json!("there"), json!(1), json!(2), json!(2)));

    // Staff cannot book here while the other system does.
    let ada = id(&pool, "people", "ada").await;
    let book =
        async |session: Uuid| boss.send("POST", "/v1/bookings", Some(json!({ "session_id": session, "person_id": ada, "reason": "Asked at the desk" }))).await;
    assert_eq!(book(x1).await.body["type"], "run_there");
    // A class and a booking that are gone there are taken back here, and nothing is erased.
    load(&app, &with_classes(&[("class_sessions", "\nx2,", "\nx3,"), ("class_bookings", "q2,x1,cy,booked,2026-01-03T10:00:00Z\n", "")])).await;
    assert_eq!(
        (session(x1).await, sqlx::query_scalar::<_, i64>("SELECT count(*) FROM bookings.booking").fetch_one(&pool).await.unwrap()),
        (("published".into(), 1), 2)
    );
    load(&app, &with_classes(&[])).await;
    assert_eq!((session(x1).await, session(x2).await.0.as_str()), (("published".into(), 2), "published"));

    let taken = turn(&app, &boss, &north, json!({ "what": "classes", "activities": [swim["activity_id"]] })).await;
    assert_eq!((&taken["state"], &taken["name"]), (&json!("switched"), &json!("Morning swim")), "{taken}");
    let twice: i64 = sqlx::query_scalar("SELECT count(*) FROM (SELECT 1 FROM bookings.session WHERE state = 'published' AND pattern_id IS NOT NULL GROUP BY pattern_id, pattern_date HAVING count(*) > 1) d")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(twice, 0, "no date has two classes");
    let now = kinds().await;
    assert!(now[0]["sessions"].as_i64().unwrap() > 2, "Harbor carries on after the last copied date: {now}");
    assert_eq!((&now[0]["runner"], &now[1]["runner"]), (&json!("here"), &json!("there")));
    let made = book(x1).await;
    assert_eq!(made.status, 201, "{}", made.body);
    // What still arrives is listed and changes nothing.
    load(&app, &with_classes(&[("class_bookings", "q1,x1,fay,booked", "q1,x1,fay,cancelled")])).await;
    assert_eq!((session(x1).await.1, kinds().await[0]["incoming"].clone()), (3, json!(1)));

    let returned = back(&app, &boss, &north, &taken).await;
    let list = boss.get(&format!("/v1/moves/{north}/turns/{}/changes", taken["id"].as_str().unwrap())).await.body;
    let mine: Vec<_> = list.as_array().unwrap().iter().filter(|c| c["file"] == "class_bookings").map(|c| (c["kind"].clone(), c["person"].clone())).collect();
    assert_eq!((&returned["state"], mine), (&json!("back"), vec![(json!("added"), json!("Ada Moss"))]), "{list}");
    assert_eq!(book(x1).await.body["type"], "run_there");
    assert_eq!(kinds().await[0]["sessions"], 2, "what only Harbor made is hidden again");
    // The next export does not undo the booking made here.
    load(&app, &with_classes(&[])).await;
    assert_eq!(session(x1).await.1, 3);
}

/// Ada pays at both clubs of one system.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_at_two_clubs_moves_only_with_the_club_that_is_moving(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    start(&boss, "Tidewater South").await;
    let both = |price: &str| clubs(&[("memberships", "m4,", "m9,solo,S,ada,active,2020-01-01,PRICE,USD,2020-01-31\nm4,"), ("memberships", "PRICE", price)]);
    load(&app, &both("70.00")).await;
    let (n, s, ada) = (id(&pool, "clubs", "N").await, id(&pool, "clubs", "S").await, id(&pool, "people", "ada").await);
    let reason = json!({ "about": "payer", "key": ada, "reason": "Pays at the desk by check." });
    boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await;
    let moved = turn(&app, &boss, &north, json!({ "what": "people", "who": { "people": [ada] } })).await;
    assert_eq!(moved["state"], "switched", "{moved}");
    let off = boss.get(&format!("/v1/moves/{north}/turns/{}/payers", moved["id"].as_str().unwrap())).await.body;
    assert_eq!((&off[0]["plans"], &off[0]["stays"], off.as_array().unwrap().len()), (&json!("Solo"), &json!("Solo at Tidewater South"), 1), "{off}");
    stopped(&boss, &north, &moved, 1).await;

    assert!(may_charge(&pool, n, ada).await && !may_charge(&pool, s, ada).await);
    assert!(charge(&pool, "invoice", n, ada).await.is_ok());
    assert_eq!((charge(&pool, "invoice", s, ada).await, charge(&pool, "card", s, ada).await), (Err("HB014".into()), Err("HB014".into())));
    // Written down only here, South would charge her for it again.
    assert_eq!(charge(&pool, "cash", s, ada).await, Err("HB020".into()));
    assert!(charge(&pool, "cash", n, ada).await.is_ok());
    // South still follows, for Ada as well.
    let next = load(&app, &both("75.00")).await;
    assert_eq!((sums(&next).1, sums(&next).3), (1, 0), "{:?}", next.counts);
    let there: String = sqlx::query_scalar("SELECT platform.runner($1, 'memberships', $2)").bind(s).bind(ada).fetch_one(&pool).await.unwrap();
    assert_eq!(there, "there");
}

/// The second club is followed from another system, and the payer is one person in Harbor.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_at_clubs_of_two_systems_is_never_billed_for_the_one_still_followed(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let west =
        json!({ "name": "Tidewater West", "source": "other", "size": "small", "switch_on": day() + chrono::Days::new(40), "billing_day": 1, "lead": "Rosa" });
    assert_eq!(boss.send("POST", "/v1/moves", Some(west)).await.status, 201);
    let mut f = Folder::from([(MANIFEST.to_string(), manifest("other").into_bytes())]);
    for (name, text) in [
        ("clubs", "id,name,time_zone,currency,country\nW,Tidewater West,America/New_York,USD,US\n"),
        ("people", "id,first_name,last_name,birth_date,home_club_id\n77,Ada,Moss,1980-02-03,W\n"),
        ("plans", "id,name,billing_cadence\nsolo,Solo West,monthly\n"),
        (
            "memberships",
            "id,plan_id,club_id,payer_person_id,state,starts_on,amount,currency,billed_through\nm1,solo,W,77,active,2020-01-01,40.00,USD,2020-01-31\n",
        ),
        ("membership_people", "id,membership_id,person_id\nmp1,m1,77\n"),
    ] {
        f.insert(format!("{name}.csv"), text.as_bytes().to_vec());
    }
    load(&app, &f).await;
    let (n, ada) = (id(&pool, "clubs", "N").await, id(&pool, "people", "ada").await);
    let w: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater West'").fetch_one(&pool).await.unwrap();
    // The two systems knew one person as two. In Harbor there is one.
    sqlx::query("UPDATE billing.account SET person_id = $1 WHERE club_id = $2").bind(ada).bind(w).execute(&pool).await.unwrap();
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    stopped(&boss, &north, &switched, 2).await;
    assert!(may_charge(&pool, n, ada).await && !may_charge(&pool, w, ada).await);
    assert_eq!(charge(&pool, "invoice", w, ada).await, Err("HB014".into()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn going_back_waits_for_every_payment_on_its_way(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    stopped(&boss, &north, &switched, 2).await;
    let (n, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    let payment = charge(&pool, "card", n, fay).await.unwrap();
    let path = format!("/v1/moves/{north}/turns/{}/back", switched["id"].as_str().unwrap());
    let ask = async || boss.send("POST", &path, Some(json!({ "reason": "The desk is not ready" }))).await;
    for state in ["unknown", "pending", "sent"] {
        sqlx::query("UPDATE billing.payment SET state = $2 WHERE id = $1").bind(payment).bind(state).execute(&pool).await.unwrap();
        let refused = ask().await;
        assert_eq!(refused.status, 409, "{state}");
        assert!(refused.body["detail"].as_str().unwrap().contains("on their way for Fay Lund"), "{}", refused.body);
        assert!(may_charge(&pool, n, fay).await, "nothing changed hands");
    }
    // A declined one may be tried again later, and by then the answer is no.
    sqlx::query("UPDATE billing.payment SET state = 'declined', try_again = true WHERE id = $1").bind(payment).execute(&pool).await.unwrap();
    assert_eq!(ask().await.status, 202);
    crate::common::program(&app).await.run(Job::Turn(switched["id"].as_str().unwrap().parse().unwrap()), None).await.unwrap();
    assert!(!may_charge(&pool, n, fay).await);
    assert_eq!(charge(&pool, "card", n, fay).await, Err("HB014".into()));
}

/// Pays with a company in place of the person, or with an account that says nobody at all.
async fn pays_instead(pool: &PgPool, club: Uuid, person: Uuid, company: Option<Uuid>) -> Uuid {
    let new = Uuid::now_v7();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL harbor.follows = 'on'").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO billing.account (id, company_id, club_id, currency, collect) VALUES ($1, $2, $3, 'USD', 'charge')")
        .bind(new)
        .bind(company)
        .bind(club)
        .execute(&mut *tx)
        .await
        .unwrap();
    let moved = sqlx::query(
        "UPDATE memberships.membership m SET account_id = $1 FROM memberships.membership_person p WHERE p.membership_id = m.id AND p.person_id = $2 AND m.club_id = $3",
    )
    .bind(new)
    .bind(person)
    .bind(club)
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(moved.rows_affected(), 1);
    tx.commit().await.unwrap();
    new
}

async fn company(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), $1) RETURNING id").bind(name).fetch_one(pool).await.unwrap()
}

/// The database refuses such an account. No list may count on that alone when money hangs on it.
async fn allow_no_payer(pool: &PgPool) {
    let refused =
        sqlx::query("INSERT INTO billing.account (id, club_id, currency) SELECT gen_random_uuid(), id, 'USD' FROM platform.club LIMIT 1").execute(pool).await;
    assert_eq!(refused.unwrap_err().into_database_error().unwrap().constraint(), Some("account_check1"));
    sqlx::query("ALTER TABLE billing.account DROP CONSTRAINT account_check1").execute(pool).await.unwrap();
}

async fn charge_account(pool: &PgPool, club: Uuid, account: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, currency, state, cause, actor)
         VALUES (gen_random_uuid(), $1, $2, 'card', 100, 'USD', 'unknown', 'staff', '{}') RETURNING id",
    )
    .bind(club)
    .bind(account)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn going_back_waits_for_a_payer_who_is_no_person(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    stopped(&boss, &north, &switched, 2).await;
    allow_no_payer(&pool).await;
    let n = id(&pool, "clubs", "N").await;
    let path = format!("/v1/moves/{north}/turns/{}/back", switched["id"].as_str().unwrap());
    let ask = async || boss.send("POST", &path, Some(json!({ "reason": "The desk is not ready" }))).await;
    for (company, name) in [(Some(company(&pool, "Tidewater Foods").await), "Tidewater Foods"), (None, "A payer without a name")] {
        let account: Uuid =
            sqlx::query_scalar("INSERT INTO billing.account (id, company_id, club_id, currency) VALUES (gen_random_uuid(), $1, $2, 'USD') RETURNING id")
                .bind(company)
                .bind(n)
                .fetch_one(&pool)
                .await
                .unwrap();
        let payment = charge_account(&pool, n, account).await;
        for state in ["unknown", "pending", "sent"] {
            sqlx::query("UPDATE billing.payment SET state = $2 WHERE id = $1").bind(payment).bind(state).execute(&pool).await.unwrap();
            let refused = ask().await;
            assert_eq!(refused.status, 409, "{name}, {state}");
            assert!(refused.body["detail"].as_str().unwrap().contains(&format!("on their way for {name}.")), "{}", refused.body);
        }
        sqlx::query("UPDATE billing.payment SET state = 'declined' WHERE id = $1").bind(payment).execute(&pool).await.unwrap();
    }
    assert_eq!(ask().await.status, 202);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_list_of_payers_leaves_out_one_who_is_no_person(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    allow_no_payer(&pool).await;
    let (n, foods) = (id(&pool, "clubs", "N").await, company(&pool, "Tidewater Foods").await);
    let (fay, ben) = (id(&pool, "people", "fay").await, id(&pool, "people", "ben").await);
    pays_instead(&pool, n, fay, Some(foods)).await;
    let nobody = pays_instead(&pool, n, ben, None).await;
    let names = |list: &Value, field: &str| {
        let mut all: Vec<String> = list.as_array().unwrap().iter().map(|p| p[field].as_str().unwrap().to_string()).collect();
        all.sort_unstable();
        all
    };
    let everyone = ["A payer without a name", "Ada Moss", "Tidewater Foods"];

    // Whether Harbor can charge them, and the excuse that stands for a company.
    let payers = format!("/v1/moves/{north}/payers");
    let ready = boss.get(&payers).await.body;
    assert_eq!(names(&ready, "name"), everyone, "{ready}");
    let of = |list: &Value, name: &str| list.as_array().unwrap().iter().find(|p| p["name"] == name).unwrap().clone();
    let (company_row, nobody_row) = (of(&ready, "Tidewater Foods"), of(&ready, "A payer without a name"));
    assert_eq!((&company_row["id"], &company_row["person_id"], &company_row["state"]), (&json!(foods), &Value::Null, &json!("missing")));
    assert_eq!((&nobody_row["id"], &nobody_row["person_id"]), (&json!(nobody), &Value::Null));
    let excuse = json!({ "about": "payer", "key": foods, "reason": "Pays by invoice" });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(excuse)).await.status, 201);
    assert_eq!(of(&boss.get(&payers).await.body, "Tidewater Foods")["reason"], "Pays by invoice");

    // The month compared: a company is found by its name, and what only Harbor would bill is named.
    let proof = json!({ "month": "2030-05-01", "file_name": "run.csv", "csv": "Payer,Amount\nada,80.00\ntidewater foods,85.00\n" });
    let proof = boss.send("POST", &format!("/v1/moves/{north}/proofs"), Some(proof)).await;
    assert_eq!((proof.status.as_u16(), &proof.body["sums"]["same"], &proof.body["sums"]["differ"]), (201, &json!(1), &json!(2)), "{}", proof.body);
    let mut differ: Vec<_> = proof.body["causes"].as_array().unwrap().iter().flat_map(|c| c["payers"].as_array().unwrap().clone()).collect();
    differ.sort_by_key(|d| d["payer"].as_str().unwrap().to_string());
    let told: Vec<_> = differ.iter().map(|d| (d["payer"].as_str().unwrap(), d["there_minor"].as_i64().unwrap(), d["here_minor"].as_i64().unwrap())).collect();
    assert_eq!(told, [("A payer without a name", 0, 5_000), ("Tidewater Foods", 8_500, 8_000)]);
    assert!(differ.iter().all(|d| d["person_id"].is_null()), "{differ:?}");

    // After the switch: whom the other system has to stop billing, and the days nobody has billed.
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    let path = format!("/v1/moves/{north}/turns/{}", switched["id"].as_str().unwrap());
    assert_eq!(names(&boss.get(&format!("{path}/payers")).await.body, "name"), everyone);
    assert_eq!(names(&boss.get(&format!("{path}/unbilled")).await.body, "payer"), everyone);
    stopped(&boss, &north, &switched, 3).await;

    // What Harbor billed, which the other system must not bill again.
    let billed = sqlx::query(
        "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, amount_minor, club_id, tax_rates, prices_include_tax, made_of)
         SELECT gen_random_uuid(), id, current_date + 400, current_date + 430, 'harbor', 8000, club_id, '[]', false, '[]' FROM memberships.membership WHERE club_id = $1",
    )
    .bind(n)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(billed.rows_affected(), 3);
    assert_eq!(names(&boss.get(&format!("{path}/billed")).await.body, "payer"), everyone);
}

/// Lets others pay parts of Fay's 80.00 a month: 33 percent by Cy, and 13.33 by a company.
async fn share_with(boss: &Client, pool: &PgPool, company: Option<Uuid>) -> Uuid {
    let (membership, cy) = (id(pool, "memberships", "m4").await, id(pool, "people", "cy").await);
    let part = match company {
        Some(c) => json!({ "membership_id": membership, "company_id": c, "amount_minor": 1_333, "starts_on": "2020-01-01" }),
        None => json!({ "membership_id": membership, "person_id": cy, "share_ppm": 330_000, "starts_on": "2020-01-01" }),
    };
    let r = boss.send("POST", "/v1/billing/splits", Some(part)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    membership
}

/// The same part, although the other system still charges its payer. It is there when that payer went back, for example.
async fn shared_anyway(pool: &PgPool, company: Option<Uuid>) -> Uuid {
    let (membership, cy) = (id(pool, "memberships", "m4").await, id(pool, "people", "cy").await);
    let person = if company.is_some() { None } else { Some(cy) };
    sqlx::query("INSERT INTO billing.account (id, person_id, company_id, club_id, currency, collect) SELECT gen_random_uuid(), $2, $3, club_id, 'USD', $4 FROM memberships.membership WHERE id = $1 ON CONFLICT DO NOTHING")
        .bind(membership)
        .bind(person)
        .bind(company)
        .bind(if company.is_some() { "invoice" } else { "charge" })
        .execute(pool)
        .await
        .unwrap();
    let made = sqlx::query(
        "INSERT INTO billing.split (id, membership_id, account_id, share_ppm, amount_minor, starts_on)
         SELECT gen_random_uuid(), m.id, a.id, CASE WHEN $3::uuid IS NULL THEN 330000 END, CASE WHEN $3::uuid IS NOT NULL THEN 1333 END, '2020-01-01'
         FROM memberships.membership m JOIN billing.account a ON a.club_id = m.club_id AND (a.company_id = $3 OR a.person_id = $2) WHERE m.id = $1",
    )
    .bind(membership)
    .bind(person)
    .bind(company)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(made.rows_affected(), 1);
    membership
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn everyone_who_pays_a_part_is_on_every_list_and_billed_to_the_cent(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    // Only Fay's membership falls due: it is billed until the end of last month.
    let first = harbor::billing::settings::today("America/New_York").with_day(1).unwrap();
    let (ahead, before) = (first + chrono::Months::new(3), first - chrono::Days::new(1));
    let (all, fays, fays_own) = (format!("active,2020-01-01,{ahead},"), format!("fay,active,2020-01-01,{ahead},"), format!("fay,active,2020-01-01,{before},"));
    let files = clubs(&[
        ("memberships", "currency,billed_through", "currency"),
        ("memberships", "USD,2020-01-31", "USD"),
        ("memberships", "starts_on,amount", "starts_on,billed_through,amount"),
        ("memberships", "active,2020-01-01,", &all),
        ("memberships", &fays, &fays_own),
    ]);
    load(&app, &files).await;
    let (n, cy, foods) = (id(&pool, "clubs", "N").await, id(&pool, "people", "cy").await, company(&pool, "Tidewater Foods").await);
    let membership = share_with(&boss, &pool, None).await;
    share_with(&boss, &pool, Some(foods)).await;
    let rows = |list: &Value, name: &str, field: &str| {
        let mut all: Vec<(String, Value)> = list.as_array().unwrap().iter().map(|p| (p[name].as_str().unwrap().to_string(), p[field].clone())).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    };
    let of = |ada: Value, cy: Value, fay: Value, foods: Value| {
        vec![("Ada Moss".to_string(), ada), ("Cy Moss".into(), cy), ("Fay Lund".into(), fay), ("Tidewater Foods".into(), foods)]
    };

    // Whether Harbor can collect every part. A company pays by invoice unless somebody says otherwise.
    let payers = format!("/v1/moves/{north}/payers");
    let states = async || rows(&boss.get(&payers).await.body, "name", "state");
    assert_eq!(states().await, of(json!("unproven"), json!("missing"), json!("unproven"), json!("invoice")));
    let gate = async || boss.get(&format!("/v1/moves/{north}")).await.body["gates"][2]["evidence"].clone();
    assert!(gate().await.as_str().unwrap().starts_with("3 of 4 payers cannot be charged yet."), "{}", gate().await);
    sqlx::query("UPDATE billing.account SET collect = 'charge' WHERE company_id = $1").bind(foods).execute(&pool).await.unwrap();
    assert_eq!(states().await, of(json!("unproven"), json!("missing"), json!("unproven"), json!("missing")));
    sqlx::query("UPDATE billing.account SET collect = 'invoice' WHERE company_id = $1").bind(foods).execute(&pool).await.unwrap();
    let card = "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, is_default, expires_on)
      SELECT gen_random_uuid(), id, 'demo', 'tok_cy', 'card', true, billing.today(club_id) - 1 FROM billing.account WHERE person_id = $1 AND club_id = $2";
    sqlx::query(card).bind(cy).bind(n).execute(&pool).await.unwrap();
    assert_eq!(states().await[1].1, "missing", "that card has expired");
    sqlx::query("UPDATE billing.payment_method SET expires_on = NULL WHERE token_ref = 'tok_cy'").execute(&pool).await.unwrap();
    assert_eq!(states().await[1].1, "unproven");

    // The other system billed the same parts, so nothing differs.
    let csv = "Payer,Amount\nada,130.00\nfay,40.27\ncy,26.40\nTidewater Foods,13.33\n";
    let proof = boss.send("POST", &format!("/v1/moves/{north}/proofs"), Some(json!({ "month": first, "file_name": "run.csv", "csv": csv }))).await;
    assert_eq!((&proof.body["sums"]["same"], &proof.body["sums"]["differ"]), (&json!(4), &json!(0)), "{}", proof.body);

    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    let path = format!("/v1/moves/{north}/turns/{}", switched["id"].as_str().unwrap());
    // The other system has to stop every one of them, or somebody pays twice.
    let off = boss.get(&format!("{path}/payers")).await.body;
    assert_eq!(rows(&off, "name", "plans"), of(json!("Solo"), json!("a part of Solo"), json!("Solo"), json!("a part of Solo")));
    let due = boss.get(&format!("{path}/unbilled")).await.body;
    assert_eq!((due.as_array().unwrap().len(), &due[0]["payer"], &due[0]["amount_minor"]), (1, &json!("Fay Lund"), &json!(8_000)), "{due}");
    let parts: Vec<_> = due[0]["parts"].as_array().unwrap().iter().map(|p| (p["payer"].as_str().unwrap(), p["amount_minor"].as_i64().unwrap())).collect();
    assert_eq!(parts, [("Fay Lund", 4_027), ("Cy Moss", 2_640), ("Tidewater Foods", 1_333)]);
    let ours = json!({ "memberships": [membership], "through": null, "reason": "Report 12 has none of them" });
    assert_eq!(boss.send("PUT", &format!("{path}/unbilled"), Some(ours)).await.status, 200);
    let short = boss.send("POST", &format!("{path}/confirm"), Some(json!({ "payers": 2, "settled": "Report 13" }))).await;
    assert_eq!(short.status, 422, "the two who pay a part are missing: {}", short.body);
    assert_eq!(let_charge(&boss, &path, 4).await.status, 200);

    let on = json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } });
    let provider = boss.send("POST", &format!("/v1/clubs/{n}/billing"), Some(on)).await;
    assert_eq!(provider.status, 200, "{}", provider.body);
    // Billed twice over, which changes nothing the second time.
    for _ in 0..2 {
        let run = boss.send("POST", "/v1/billing/runs", Some(json!({ "club_id": n, "month": first }))).await;
        assert_eq!(run.status, 202, "{}", run.body);
        let run: Uuid = run.body["id"].as_str().unwrap().parse().unwrap();
        harbor::billing::runs::preview(&crate::common::program(&app).await, run).await.unwrap();
        for _ in 0..2 {
            bill_all(&app, run).await;
        }
        let bills: Vec<(String, i64)> = sqlx::query_as(
            "SELECT coalesce(p.first_name || ' ' || p.last_name, co.name), i.total_minor FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id
             LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id ORDER BY 1",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(bills, [("Cy Moss".to_string(), 2_640), ("Fay Lund".into(), 4_027), ("Tidewater Foods".into(), 1_333)]);
        let taken: Vec<i64> = sqlx::query_scalar("SELECT taken_minor FROM billing.payment WHERE state = 'paid' ORDER BY 1").fetch_all(&pool).await.unwrap();
        assert_eq!(taken, [2_640, 4_027], "the company has a bill to pay itself");
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.payment").fetch_one(&pool).await.unwrap(), 2);
    }
    // What the other system must not bill again, and for whom, also when a company paid.
    let billed = boss.get(&format!("{path}/billed")).await.body;
    for b in billed.as_array().unwrap() {
        assert_eq!((&b["membership_old_id"], &b["members"]), (&json!("m4"), &json!([{ "name": "Fay Lund", "old_id": "fay" }])), "{b}");
    }
    let sheet = String::from_utf8(boss.get(&format!("{path}/billed.csv")).await.bytes).unwrap();
    assert!(sheet.lines().any(|l| l.starts_with("m4,fay,Fay Lund,,Tidewater Foods,Solo,") && l.ends_with(",13.33,USD,open,13.33,0.00,0.00")), "{sheet}");
    let billed: Vec<_> =
        billed.as_array().unwrap().iter().map(|b| (b["payer"].as_str().unwrap(), b["amount_minor"].as_i64().unwrap(), b["state"].as_str().unwrap())).collect();
    assert_eq!(billed, [("Fay Lund", 4_027, "paid"), ("Cy Moss", 2_640, "paid"), ("Tidewater Foods", 1_333, "open")]);

    // A part of the company's bill is paid and the rest given up, which nobody may enter there as paid.
    let bill: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE total_minor = 1333").fetch_one(&pool).await.unwrap();
    let settle = async |minor: i64, kind: &str| {
        let put = "INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind, source_id) VALUES (gen_random_uuid(), $1, $2, $3, $1)";
        sqlx::query(put).bind(bill).bind(minor).bind(kind).execute(&pool).await.unwrap();
    };
    let company = async || {
        let all = boss.get(&format!("{path}/billed")).await.body;
        let row = all.as_array().unwrap().iter().find(|b| b["payer"] == "Tidewater Foods").unwrap().clone();
        let sheet = String::from_utf8(boss.get(&format!("{path}/billed.csv")).await.bytes).unwrap();
        let line = sheet.lines().find(|l| l.contains(",Tidewater Foods,")).unwrap().split(",USD,").nth(1).unwrap().to_string();
        (json!([row["state"], row["bill_minor"], row["paid_minor"], row["written_off_minor"]]), line)
    };
    settle(500, "payment").await;
    settle(833, "write_off").await;
    assert_eq!(company().await, (json!(["written off", 1_333, 500, 833]), "written off,13.33,5.00,8.33".into()));
    settle(-833, "write_off").await;
    assert_eq!(company().await, (json!(["open", 1_333, 500, 0]), "open,13.33,5.00,0.00".into()));
    let credit = json!({ "amount_minor": 1_333, "reason": "Never came" });
    let credited = boss.send("POST", &format!("/v1/invoices/{bill}/credit"), Some(credit)).await;
    assert_eq!(credited.status, 201, "{}", credited.body);
    assert_eq!(company().await, (json!(["credited", 1_333, 0, 0]), "credited,13.33,0.00,0.00".into()));
}

/// The export of one month, with more rows about who pays for m4, or with that membership as `change` leaves it.
fn who_pays_m4(payer: &str, rows: &str, change: impl Fn(&str) -> String) -> Folder {
    let mut f = export(payer, month(0), "80.00");
    if !rows.is_empty() {
        let text = format!("id,membership_id,person_id,company_id,pays,amount,currency,percent\n{rows}");
        f.insert("membership_payers.csv".into(), text.into_bytes());
    }
    for name in ["memberships.csv", "membership_people.csv"] {
        let text = String::from_utf8(f[name].clone()).unwrap();
        let lines = text.lines().map(|l| if l.split(',').any(|c| c == "m4") { change(l) } else { format!("{l}\n") });
        f.insert(name.into(), lines.collect::<String>().into_bytes());
    }
    f
}

fn as_it_is(line: &str) -> String {
    format!("{line}\n")
}

/// North run by Harbor and not confirmed yet, with this month of m4 for Harbor to bill.
async fn before_confirming(app: &App, boss: &Client) -> (String, String) {
    let north = start(boss, "Tidewater North").await;
    load(app, &export("fay", month(0), "80.00")).await;
    let (n, m4) = (id(&app.pool, "clubs", "N").await, id(&app.pool, "memberships", "m4").await);
    let on = json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } });
    assert_eq!(boss.send("POST", &format!("/v1/clubs/{n}/billing"), Some(on)).await.status, 200);
    pass(boss, &north).await;
    assert_eq!(who_pays(boss, &north).await, Vec::<Value>::new());
    let switched = turn(app, boss, &north, json!({ "what": "club" })).await;
    let path = format!("/v1/moves/{north}/turns/{}", switched["id"].as_str().unwrap());
    let ours = json!({ "memberships": [m4], "through": null, "reason": "Report 12 does not have it" });
    assert_eq!(boss.send("PUT", &format!("{path}/unbilled"), Some(ours)).await.status, 200);
    (north, path)
}

/// What Harbor answers when somebody confirms and is refused.
async fn not_confirmed(boss: &Client, path: &str, payers: i64) -> String {
    let no = boss.send("POST", &format!("{path}/confirm"), Some(json!({ "payers": payers, "settled": "Report 13" }))).await;
    assert_eq!(no.status, 409, "{}", no.body);
    let (club, fay) = (id(&boss.app.pool, "clubs", "N").await, id(&boss.app.pool, "people", "fay").await);
    assert!(!may_charge(&boss.app.pool, club, fay).await);
    no.body["detail"].as_str().unwrap().to_string()
}

const HALF_BY_CY: &str = "s1,m4,cy,,percent,,,50\ns3,m4,fay,,rest,,,\n";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_who_is_only_in_a_later_file_stops_the_first_charge_until_harbor_has_them(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    load(&app, &who_pays_m4("fay", HALF_BY_CY, as_it_is)).await;
    assert_eq!(shares_open(&pool).await, None, "the question is answered");
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.split").fetch_one(&pool).await.unwrap(), 0, "and Harbor took nothing over");

    let no = not_confirmed(&boss, &path, 2).await;
    assert!(no.contains("Solo of Fay Lund (m4): the import says Cy Moss 40.00 and Fay Lund 40.00, and Harbor has Fay Lund 80.00 USD."), "{no}");
    let listed = boss.get(&format!("/v1/moves/{north}/who-pays?turn={}", path.rsplit('/').next().unwrap())).await.body["memberships"].clone();
    assert_eq!((listed.as_array().unwrap().len(), &listed[0]["says"], &listed[0]["from"]), (1, &json!(["payer"]), &json!(month(0))), "{listed}");
    assert_eq!(listed[0]["import"], json!([{ "payer": "Cy Moss", "amount_minor": 4_000 }, { "payer": "Fay Lund", "amount_minor": 4_000 }]));

    // From next month is too late for the bill of this one.
    let (n, m4, cy) = (id(&pool, "clubs", "N").await, id(&pool, "memberships", "m4").await, id(&pool, "people", "cy").await);
    let half = |from| json!({ "membership_id": m4, "person_id": cy, "share_ppm": 500_000, "starts_on": from });
    let late = boss.send("POST", "/v1/billing/splits", Some(half(month(1)))).await;
    assert_eq!(late.status, 201, "{}", late.body);
    assert!(not_confirmed(&boss, &path, 3).await.contains("Harbor has Fay Lund 80.00 USD"));
    sqlx::query("DELETE FROM billing.split").execute(&pool).await.unwrap();
    let set = boss.send("POST", "/v1/billing/splits", Some(half(month(0)))).await;
    assert_eq!(set.status, 201, "{}", set.body);

    assert_eq!(who_pays(&boss, &north).await, Vec::<Value>::new());
    let yes = let_charge(&boss, &path, 3).await;
    assert_eq!(yes.status, 200, "{}", yes.body);
    let run = bill_month(&app, n, month(0)).await;
    assert!(harbor::billing::runs::bill(&app, run, None).await.unwrap(), "a second time changes nothing");
    assert_eq!(bills(&pool).await, [("Cy".to_string(), "invoice".to_string(), 4_000, 0), ("Fay".into(), "invoice".into(), 4_000, 0)]);
    let taken: Vec<i64> = sqlx::query_scalar("SELECT taken_minor FROM billing.payment WHERE state = 'paid'").fetch_all(&pool).await.unwrap();
    assert_eq!(taken, [4_000, 4_000]);
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.payment").fetch_one(&pool).await.unwrap(), 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn saying_that_harbor_is_right_counts_until_either_side_changes(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    let broken = |l: &str| format!("{}\n", l.replace(",80.00,", ",eighty,"));
    let gone = |_: &str| String::new();
    let cases: [(&str, Folder, &str); 5] = [
        ("payer", who_pays_m4("cy", "", as_it_is), "the import says Cy Moss 80.00, and Harbor has Fay Lund 80.00"),
        ("unclear", who_pays_m4("fay", "s1,m4,cy,,percent,,,60\ns2,m4,ada,,percent,,,60\n", as_it_is), "the import does not say clearly who pays"),
        ("unread", who_pays_m4("fay", "", broken), "Harbor could not read it in the import"),
        ("missing", who_pays_m4("fay", "", gone), "the import does not have it"),
        ("payer", who_pays_m4("fay", HALF_BY_CY, as_it_is), "the import says Cy Moss 40.00 and Fay Lund 40.00"),
    ];
    let mut before = json!(null);
    for (says, files, text) in cases {
        load(&app, &files).await;
        nobody_shares(&boss, &north).await;
        let no = not_confirmed(&boss, &path, 2).await;
        assert!(no.contains(text), "{says}: {no}");
        let open = who_pays(&boss, &north).await;
        assert_eq!((open.len(), &open[0]["says"], &open[0]["reason"]), (1, &json!([says]), &json!(null)), "{open:?}");
        assert_ne!(open[0]["key"], before, "an answer about another file does not count");
        before = open[0]["key"].clone();
        harbor_is_right(&boss, &north, &open[0]).await;
        let kept = who_pays(&boss, &north).await;
        assert_eq!(kept[0]["reason"], "They changed it here");
        assert!(kept[0]["reason_by"].as_str().is_some_and(|by| !by.is_empty()), "{kept:?}");
    }
    // The same file again asks nothing new, and another payer in Harbor does.
    load(&app, &who_pays_m4("fay", HALF_BY_CY, as_it_is)).await;
    assert!(who_pays(&boss, &north).await[0]["reason"].is_string());
    share_with(&boss, &pool, None).await;
    assert!(not_confirmed(&boss, &path, 3).await.contains("Harbor has Cy Moss 26.40 and Fay Lund 53.60"));
    sqlx::query("DELETE FROM billing.split").execute(&pool).await.unwrap();

    let yes = let_charge(&boss, &path, 2).await;
    assert_eq!(yes.status, 200, "{}", yes.body);
    bill_month(&app, id(&pool, "clubs", "N").await, month(0)).await;
    assert_eq!(bills(&pool).await, [("Fay".to_string(), "invoice".to_string(), 8_000, 0)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_switched_while_a_file_after_the_last_load_names_other_payers(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &export("fay", month(0), "80.00")).await;
    pass(&boss, &north).await;
    assert_eq!(boss.send("PUT", &format!("/v1/moves/{north}/freeze"), Some(json!({ "frozen": true }))).await.status, 200);
    load(&app, &who_pays_m4("fay", HALF_BY_CY, as_it_is)).await;
    let says = "the import says Cy Moss 40.00 and Fay Lund 40.00, and Harbor has Fay Lund 80.00 USD.";
    let (path, fay) = (format!("/v1/moves/{north}/turns"), id(&pool, "people", "fay").await);
    for body in [json!({ "what": "club" }), json!({ "what": "people", "who": { "people": [fay] } })] {
        let no = boss.send("POST", &path, Some(body)).await;
        assert_eq!(no.status, 409, "{}", no.body);
        assert!(no.body["detail"].as_str().unwrap().contains(says), "{}", no.body);
    }
    // It holds up nobody else.
    let ada = id(&pool, "people", "ada").await;
    let other = boss.send("POST", &path, Some(json!({ "what": "people", "who": { "people": [ada] } }))).await;
    assert!(!other.body["detail"].as_str().unwrap_or_default().contains("do not agree"), "{}", other.body);
    if other.status == 202 {
        let stop = boss.send("POST", &format!("{path}/{}/stop", other.body["id"].as_str().unwrap()), None).await;
        assert_eq!(stop.status, 200, "{}", stop.body);
    }
    let steps = boss.get(&format!("/v1/moves/{north}")).await.body["steps"].clone();
    let way = steps.as_array().unwrap().iter().find(|s| s["key"] == "switch").unwrap()["in_the_way"].clone();
    assert!(way.as_array().unwrap().iter().any(|w| w["step"] == "who_pays" && w["message"].as_str().unwrap().contains(says)), "{way}");

    // Agreed when it was pressed, and not any more when it happens.
    let half = json!({ "membership_id": id(&pool, "memberships", "m4").await, "person_id": id(&pool, "people", "cy").await, "share_ppm": 500_000, "starts_on": "2020-01-01" });
    assert_eq!(boss.send("POST", "/v1/billing/splits", Some(half.clone())).await.status, 201);
    let pressed = boss.send("POST", &path, Some(json!({ "what": "club" }))).await;
    assert_eq!(pressed.status, 202, "{}", pressed.body);
    sqlx::query("DELETE FROM billing.split").execute(&pool).await.unwrap();
    let pressed = pressed.body["id"].as_str().unwrap().to_string();
    app.run(Job::Turn(pressed.parse().unwrap()), None).await.unwrap();
    let held = now(&boss, &north, &pressed).await;
    assert_eq!(held["state"], "stopped", "{held}");
    assert!(held["failure"].as_str().unwrap().contains(says), "{held}");

    assert_eq!(boss.send("POST", "/v1/billing/splits", Some(half)).await.status, 201);
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");
}

/// Bills everybody in a run, and says whether it was ready to begin. The first run of a club
/// pauses after its small group, and then goes on.
async fn bill_all(app: &App, run: Uuid) -> bool {
    let begin = "UPDATE billing.run SET state = 'running', first_only = billing.first_run_due(club_id), approved_by = $2, started_by = $2, started_at = now() WHERE id = $1 AND state = 'ready'";
    sqlx::query("UPDATE billing.run_item SET first = true WHERE run_id = $1 AND group_no = (SELECT min(group_no) FROM billing.run_item WHERE run_id = $1)")
        .bind(run)
        .execute(&app.pool)
        .await
        .unwrap();
    let begun = sqlx::query(begin).bind(run).bind(actor()).execute(&app.pool).await.unwrap().rows_affected();
    assert!(harbor::billing::runs::bill(&crate::common::program(app).await, run, None).await.unwrap());
    sqlx::query("UPDATE billing.run SET state = 'running' WHERE id = $1 AND state = 'paused'").bind(run).execute(&app.pool).await.unwrap();
    assert!(harbor::billing::runs::bill(&crate::common::program(app).await, run, None).await.unwrap());
    begun == 1
}

/// Works out and bills one month of a club, whichever month it is.
async fn bill_month(app: &App, club: Uuid, month: chrono::NaiveDate) -> Uuid {
    let run = Uuid::now_v7();
    let last = month + chrono::Months::new(1) - chrono::Days::new(1);
    sqlx::query("INSERT INTO billing.run (id, club_id, kind, period_start, period_end, created_by, needs_approval) VALUES ($1, $2, 'bill', $3, $4, $5, false)")
        .bind(run)
        .bind(club)
        .bind(month)
        .bind(last)
        .bind(actor())
        .execute(&app.pool)
        .await
        .unwrap();
    harbor::billing::runs::preview(&crate::common::program(app).await, run).await.unwrap();
    assert!(bill_all(app, run).await, "the preview was ready");
    run
}

/// A month counted from this one, by its first day.
fn month(n: u32) -> chrono::NaiveDate {
    harbor::billing::settings::today("America/New_York").with_day(1).unwrap() + chrono::Months::new(n)
}

/// The other system's files. Ada is paid up, and `payer` pays for m4, which is billed until the day before `next`.
fn export(payer: &str, next: chrono::NaiveDate, amount: &str) -> Folder {
    let through = next - chrono::Days::new(1);
    let paid_up = format!("active,2020-01-01,{},", month(6));
    let was = format!("fay,{paid_up}80.00");
    let now = format!("{payer},active,2020-01-01,{through},{amount}");
    clubs(&[
        ("memberships", "currency,billed_through", "currency"),
        ("memberships", "USD,2020-01-31", "USD"),
        ("memberships", "starts_on,amount", "starts_on,billed_through,amount"),
        ("memberships", "active,2020-01-01,", &paid_up),
        ("memberships", &was, &now),
        ("payment_methods", "t3,fay,N,demo,tok_fay,card,true\n", "t3,fay,N,demo,tok_fay,card,true\nt4,cy,N,demo,tok_cy,card,true\n"),
    ])
}

async fn step(boss: &Client, id: &str, key: &str) -> Value {
    let all = boss.get(&format!("/v1/moves/{id}")).await.body;
    all["steps"].as_array().unwrap().iter().find(|s| s["key"] == key).unwrap().clone()
}

/// A row of memberships.csv at North.
fn row_of(membership: &str, payer: &str) -> String {
    format!("{membership},solo,N,{payer},active,2020-01-01,{},80.00,USD\n", month(0) - chrono::Days::new(1))
}

/// The export with these rows at the end of memberships.csv.
fn with_rows(rows: &[String]) -> Folder {
    let mut f = export("fay", month(0), "80.00");
    f.get_mut("memberships.csv").unwrap().extend(rows.concat().into_bytes());
    f
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_step_with_a_fault_comes_first_also_when_it_was_done_before(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let path = format!("/v1/moves/{north}");
    let seen = async || {
        let all = boss.get(&path).await.body;
        let states = all["steps"].as_array().unwrap().iter().map(|s| (s["key"].as_str().unwrap().to_string(), s["state"].as_str().unwrap().to_string()));
        (all["next"].as_str().unwrap().to_string(), states.collect::<std::collections::HashMap<_, _>>())
    };
    // Before anything came, nothing is wrong. It is only still to do.
    let (next, states) = seen().await;
    assert_eq!(next, "collect");
    assert!(states.values().all(|s| s != "wrong"), "{states:?}");

    load(&app, &with_rows(&[])).await;
    let (next, states) = seen().await;
    assert_eq!((next.as_str(), &*states["collect"], &*states["check"], &*states["trial"]), ("collect", "doing", "done", "done"), "{states:?}");

    // A newer file brings a membership that neither system would bill.
    load(&app, &with_rows(&[row_of("m5", "fay"), row_of("m5", "cy")])).await;
    let (next, states) = seen().await;
    assert_eq!((next.as_str(), &*states["collect"], &*states["check"]), ("check", "doing", "wrong"), "{states:?}");

    load(&app, &with_rows(&[])).await;
    let (next, states) = seen().await;
    assert_eq!((next.as_str(), &*states["check"]), ("collect", "done"), "{states:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_step_says_what_is_enough(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    assert_eq!(step(&boss, &north, "collect").await["evidence"], "Nothing has come in yet.");
    load(&app, &with_rows(&[])).await;
    let asks = boss.get(&format!("/v1/moves/{north}/asks")).await.body["asks"].as_array().unwrap().clone();
    let open: Vec<&Value> = asks.iter().filter(|a| a["state"] == "wanted").collect();
    let (needed, optional): (Vec<&Value>, Vec<&Value>) = open.iter().partition(|a| a["needed"] == true);
    assert!(needed.len() == 1 && optional.len() > 1, "{asks:?}");
    let here = asks.len() - open.len();
    let one = format!("{here} of {} kinds of data are here. 1 needed one is missing.", asks.len());
    assert_eq!(step(&boss, &north, "collect").await["evidence"], one);

    let say = async |a: &Value, body: Value| {
        let r = boss.send("PUT", &format!("/v1/moves/{north}/asks/{}", a["key"].as_str().unwrap()), Some(body)).await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    for a in needed {
        say(a, json!({ "state": "here" })).await;
    }
    let collect = step(&boss, &north, "collect").await;
    assert_eq!(
        (&collect["state"], &collect["evidence"]),
        (&json!("done"), &json!(format!("Everything needed is here. {} optional kinds are missing.", optional.len())))
    );
    // What the club does without is not missing.
    for a in optional {
        say(a, json!({ "state": "none", "note": "We never kept it." })).await;
    }
    assert_eq!(step(&boss, &north, "collect").await["evidence"], "Everything needed is here.");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_switched_while_a_member_listed_with_two_payers_would_be_billed_by_nobody(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &with_rows(&[row_of("m5", "fay"), row_of("m5", "cy")])).await;
    pass(&boss, &north).await;
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM memberships.membership").fetch_one(&pool).await.unwrap(), 4);

    // Both payers and both rows, on one list and not beside the other refused rows as well.
    let open = who_pays(&boss, &north).await;
    assert_eq!((open.len(), &open[0]["says"], &open[0]["old_id"], &open[0]["payer"]), (1, &json!(["nobody"]), &json!("m5"), &json!("Cy Moss or Fay Lund")));
    assert_eq!((&open[0]["membership_id"], &open[0]["from"], &open[0]["import_minor"]), (&json!(null), &json!(month(0)), &json!(8_000)), "{open:?}");
    assert_eq!(open[0]["rows"], json!([{ "file": "memberships", "line": 6 }, { "file": "memberships", "line": 7 }]));
    assert!(open[0]["why"].as_str().unwrap().contains("they do not name the same payer: cy or fay."), "{open:?}");
    assert_eq!(boss.get(&format!("/v1/moves/{north}/refused")).await.body, json!([]));
    assert_eq!(step(&boss, &north, "check").await["evidence"], "1 membership would not be billed by either system.");

    // Every gate was passed over, and that is not an answer to this.
    let says = "One membership is paid for in your current system and not in Harbor, so nobody would be billed. Solo of Cy Moss or Fay Lund (m5), memberships line 6, memberships line 7:";
    let path = format!("/v1/moves/{north}/turns");
    let (fay, cy) = (id(&pool, "people", "fay").await, id(&pool, "people", "cy").await);
    for body in [json!({ "what": "club" }), json!({ "what": "people", "who": { "people": [fay] } }), json!({ "what": "people", "who": { "people": [cy] } })] {
        let no = boss.send("POST", &path, Some(body)).await;
        assert_eq!(no.status, 409, "{}", no.body);
        assert!(no.body["detail"].as_str().unwrap().contains(says), "{}", no.body);
    }
    let way = step(&boss, &north, "switch").await["in_the_way"].clone();
    assert!(way.as_array().unwrap().iter().any(|w| w["step"] == "who_pays" && w["message"].as_str().unwrap().contains(says)), "{way}");

    // An answer counts for these payers only.
    harbor_is_right(&boss, &north, &open[0]).await;
    assert_eq!(who_pays(&boss, &north).await[0]["reason"], "They changed it here");
    load(&app, &with_rows(&[row_of("m5", "fay"), row_of("m5", "ada")])).await;
    nobody_shares(&boss, &north).await;
    assert_eq!(who_pays(&boss, &north).await[0]["reason"], json!(null));
    assert_eq!(boss.send("POST", &path, Some(json!({ "what": "club" }))).await.status, 409);

    // Corrected in the files, it is loaded and billed like any other.
    load(&app, &with_rows(&[row_of("m5", "fay")])).await;
    nobody_shares(&boss, &north).await;
    assert_eq!(who_pays(&boss, &north).await, Vec::<Value>::new());
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_paid_membership_that_was_refused_holds_the_switch_until_each_is_decided(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let good = |id: &str| row_of(id, "fay");
    let rows = [
        good("p1").replace(",solo,", ",gold,"),
        good("p2").replace(",solo,", ",gold,"),
        good("p3").replace(",solo,", ",gold,"),
        good("e1").replace(",80.00,", ",eighty,"),
        good("w1").replace(",fay,", ",zed,"),
        good("f1").replace(",80.00,", ",0.00,").replace(",solo,", ",gold,"),
        good("o1").replace(",active,", ",ended,"),
        "x1,solo\n".into(),
        // At the other club. Fay pays here too, so it is about both.
        good("s1").replace(",N,", ",S,").replace(",solo,", ",gold,"),
        // Di pays only there, so its own move has it.
        good("s2").replace(",N,", ",S,").replace(",solo,", ",gold,").replace(",fay,", ",di,"),
    ];
    load(&app, &with_rows(&rows)).await;
    pass(&boss, &north).await;

    let open = who_pays(&boss, &north).await;
    let ids = |all: &[Value]| {
        let mut ids: Vec<String> = all.iter().map(|a| a["old_id"].as_str().unwrap().to_string()).collect();
        ids.sort();
        ids
    };
    assert_eq!(ids(&open), ["e1", "p1", "p2", "p3", "s1", "w1", "x1"], "{open:?}");
    let of = |id: &str| open.iter().find(|a| a["old_id"] == id).unwrap();
    assert!(open.iter().all(|a| a["says"] == json!(["nobody"])));
    assert_eq!((&of("p1")["cause"], &of("p1")["plan"], &of("p1")["import_minor"]), (&of("p3")["cause"], &json!("Plan gold"), &json!(8_000)));
    assert!(of("p1")["why"].as_str().unwrap().contains("gold"), "{:?}", of("p1"));
    assert_eq!((&of("e1")["import_minor"], &of("e1")["rows"][0]["line"], &of("e1")["payer"]), (&json!(null), &json!(9), &json!("Fay Lund")));
    assert_eq!((&of("w1")["payer"], &of("x1")["payer"]), (&json!("Number zed"), &json!("Nobody it names")));
    // Each refused row is on one of the two lists.
    let others = boss.get(&format!("/v1/moves/{north}/refused")).await.body;
    let mut lines: Vec<i64> = others.as_array().unwrap().iter().flat_map(|r| r["lines"].as_array().unwrap()).map(|l| l.as_i64().unwrap()).collect();
    lines.sort_unstable();
    assert_eq!(lines, [11, 12], "{others}");

    let path = format!("/v1/moves/{north}/turns");
    let no = boss.send("POST", &path, Some(json!({ "what": "club" }))).await;
    assert_eq!(no.status, 409, "{}", no.body);
    let told = no.body["detail"].as_str().unwrap();
    assert!(
        told.contains("7 memberships are paid for")
            && told.contains("4 for one cause, such as Plan gold of Fay Lund (p1), memberships line 6: plan_id points at"),
        "{told}"
    );

    // Not all at once, and not all but one.
    let say = |keys: Vec<&Value>| json!({ "keys": keys, "reason": "They pay at the desk of the hotel" });
    let together = boss.send("POST", &format!("/v1/moves/{north}/who-pays"), Some(say(vec![&of("p1")["key"], &of("p2")["key"]]))).await;
    assert_eq!((together.status, &together.body["field"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!("keys")), "{}", together.body);
    for a in &open[1..] {
        assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/who-pays"), Some(say(vec![&a["key"]]))).await.status, 200);
    }
    assert_eq!(boss.send("POST", &path, Some(json!({ "what": "club" }))).await.status, 409);
    // The same rows at other lines are the same question, and a corrected one is none.
    let moved: Vec<String> = [good("n1")].into_iter().chain(rows.iter().cloned()).collect();
    load(&app, &with_rows(&moved)).await;
    nobody_shares(&boss, &north).await;
    let left: Vec<Value> = who_pays(&boss, &north).await.into_iter().filter(|a| a["reason"].is_null()).collect();
    assert!(left.iter().all(|a| a["old_id"] == open[0]["old_id"] || a["old_id"] == "x1"), "{left:?}");
    load(&app, &with_rows(&[good("n1"), good("p1"), good("p2"), good("p3"), good("e1")])).await;
    nobody_shares(&boss, &north).await;
    assert_eq!(who_pays(&boss, &north).await, Vec::<Value>::new());
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");
}

/// Somebody with this role at one club only.
async fn finance_at(app: &App, name: &str, club: Uuid) -> Browser {
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Books', '{billing.read,billing.write}') ON CONFLICT DO NOTHING")
        .execute(&app.pool)
        .await
        .unwrap();
    Browser::staff(app, &format!("{name}@example.com"), &[("Books", Some(vec![club]))]).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refused_membership_of_another_club_is_settled_here_without_a_right_there(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, south) = (start(&boss, "Tidewater North").await, start(&boss, "Tidewater South").await);
    // Fay pays at North too.
    load(&app, &with_rows(&[row_of("s1", "fay").replace(",N,", ",S,").replace(",solo,", ",gold,")])).await;
    pass(&boss, &north).await;
    let (n, s) = (id(&pool, "clubs", "N").await, id(&pool, "clubs", "S").await);
    let (here, there) = (finance_at(&app, "nora", n).await, finance_at(&app, "sam", s).await);

    let list = format!("/v1/moves/{north}/who-pays");
    let seen = here.get(&list).await;
    assert_eq!(seen.status, 200, "{}", seen.body);
    let open = seen.body["memberships"].as_array().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    let s1 = &open[0];
    assert_eq!((&s1["old_id"], &s1["other_club"], &s1["payer"]), (&json!("s1"), &json!("Tidewater South"), &json!("Fay Lund")), "{s1}");
    assert_eq!(s1["rows"], json!([{ "file": "memberships", "line": 6 }]));
    let no = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "club" }))).await;
    assert_eq!(no.status, 409, "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("Fay Lund (s1) at Tidewater South, memberships line 6"), "{}", no.body);

    // Whoever works at the other club only does not learn that there is this move, and may say nothing about it.
    let say = json!({ "keys": [s1["key"]], "reason": "Paid at the desk there" });
    assert_eq!((there.get(&list).await.status, there.post(&list, say.clone()).await.status), (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND));
    let said = here.post(&list, say).await;
    assert_eq!(said.status, 200, "{}", said.body);
    assert_eq!((&said.body["memberships"][0]["reason_by"], &said.body["memberships"][0]["reason"]), (&json!("nora"), &json!("Paid at the desk there")));
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");

    // The other club is asked by itself.
    let own = there.get(&format!("/v1/moves/{south}/who-pays")).await.body["memberships"].clone();
    let own = own.as_array().unwrap().iter().find(|a| a["old_id"] == "s1").unwrap_or_else(|| panic!("{own}")).clone();
    assert_eq!((&own["other_club"], &own["reason"]), (&json!(null), &json!(null)), "{own}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_pays_for_somebody_in_harbor_is_told_how_to_follow(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = only_fay_is_here(&app, &boss, &pool).await;
    shared_anyway(&pool, None).await;
    settle_who_pays(&boss, &north).await;
    let (cy, ada, ben) = (id(&pool, "people", "cy").await, id(&pool, "people", "ada").await, id(&pool, "people", "ben").await);
    let body = json!({ "what": "people", "who": { "people": [cy], "leave_out": [ada, ben] } });
    let no = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(body)).await;
    assert_eq!(no.status, 409, "{}", no.body);
    let told = "Fay Lund is run by Harbor already. Paid for by Cy Moss, so they move together. Move the whole club, or try again once that has ended.";
    assert_eq!(no.body["detail"], told);
}

/// What did not come in, as the page of an import has it.
async fn out_of(boss: &Client, load: &Import) -> Value {
    boss.get(&format!("/v1/imports/{}", load.id)).await.body["reconcile"]["out"].clone()
}

/// The switch is refused and not offered as long as one of these memberships has no decision, and goes on after the last.
async fn switches_once_decided(app: &App, boss: &Client, north: &str, memberships: usize) {
    let open = who_pays(boss, north).await;
    assert_eq!(open.len(), memberships, "{open:?}");
    for a in &open {
        let no = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "club" }))).await;
        assert_eq!(no.status, 409, "{}", no.body);
        let way = step(boss, north, "switch").await["in_the_way"].clone();
        assert!(way.as_array().unwrap().iter().any(|w| w["step"] == "who_pays"), "{way}");
        harbor_is_right(boss, north, a).await;
    }
    assert_eq!(turn(app, boss, north, json!({ "what": "club" })).await["state"], "switched");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_price_of_what_did_not_come_in_is_named_and_waits_for_a_decision(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let rows = [row_of("a1", "zed"), row_of("a2", "zed"), row_of("a3", "cy").replace(",solo,", ",gold,"), row_of("a4", "zed").replace(",active,", ",ended,")];
    let load = load(&app, &with_rows(&rows)).await;
    pass(&boss, &north).await;

    let out = out_of(&boss, &load).await;
    assert_eq!((&out["memberships"], &out["price_unknown"], &out["as_before"]), (&json!(3), &json!(0), &json!(0)), "{out}");
    let prices = json!([
        { "cadence": null, "currency": "USD", "amount_minor": 8_000, "memberships": 1 },
        { "cadence": "monthly", "currency": "USD", "amount_minor": 16_000, "memberships": 2 },
    ]);
    assert_eq!(out["prices"], prices);
    assert_eq!((&out["owed"], &out["owed_unknown"]), (&json!([]), &json!(0)));
    assert_eq!((&out["club_ids"], &out["club_unknown"]), (&json!([id(&pool, "clubs", "N").await]), &json!(false)));
    // What is out is in neither sum, so the rest can agree.
    let proof = boss.get(&format!("/v1/imports/{}", load.id)).await.body["reconcile"].clone();
    assert_eq!(proof["agrees"], true, "{proof}");
    let trial = step(&boss, &north, "trial").await;
    assert_eq!(trial["evidence"], "Every row that came in is accounted for, and its money is the same on both sides.");
    switches_once_decided(&app, &boss, &north, 3).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_owed_for_a_membership_that_did_not_come_in_is_named_once(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let gold = |id: &str, payer: &str| row_of(id, payer).replace(",solo,", ",gold,");
    // Ada owes 20.00 and pays for two of them. Di has credit, at the other club.
    let mut files = with_rows(&[gold("a1", "ada"), gold("a2", "ada"), gold("a3", "di").replace(",N,", ",S,")]);
    files.get_mut("balances.csv").unwrap().extend(b"b8,zed,N,31.00,USD,2030-01-31\nb9,yan,N,0.00,USD,2030-01-31\n");
    let load = load(&app, &files).await;
    pass(&boss, &north).await;

    let out = out_of(&boss, &load).await;
    assert_eq!(out["owed"], json!([{ "currency": "USD", "owed_minor": 2_000, "credit_minor": 500 }]), "{out}");
    // A balance that did not come in is out as well, and one of nothing is not worth a word.
    assert_eq!((&out["balances"], &out["balances_unknown"]), (&json!(1), &json!(0)));
    assert_eq!(out["balances_sum"], json!([{ "currency": "USD", "owed_minor": 3_100, "credit_minor": 0 }]));
    let of = format!("/v1/imports/{}/balances", load.id);
    let lost = boss.get(&of).await.body[0].clone();
    // Whoever it is of is not in Harbor, so it cannot be entered for them.
    assert_eq!((&lost["payer"], &lost["person_id"], &lost["open"]), (&json!("Number zed"), &json!(null), &json!(true)), "{lost}");
    assert_eq!(decide(&boss, &of, &lost, "by_hand", Some(3_100)).await.status, 409);
    assert_eq!(decide(&boss, &of, &lost, "left_out", None).await.status, 200);
    switches_once_decided(&app, &boss, &north, 2).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_cannot_be_read_is_said_and_never_counted_as_nothing(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let mut files = with_rows(&[row_of("a1", "fay").replace(",80.00,", ",eighty,"), row_of("a2", "fay").replace(",USD", ","), "a3,solo\n".into()]);
    files.get_mut("balances.csv").unwrap().extend(b"b8,cy,N,some,USD,2030-01-31\n");
    let load = load(&app, &files).await;
    pass(&boss, &north).await;

    let out = out_of(&boss, &load).await;
    assert_eq!((&out["memberships"], &out["prices"], &out["price_unknown"]), (&json!(3), &json!([]), &json!(3)), "{out}");
    // The last one names nobody who pays, and no club.
    assert_eq!((&out["owed"], &out["owed_unknown"], &out["club_unknown"]), (&json!([]), &json!(1), &json!(true)));
    assert_eq!((&out["balances"], &out["balances_sum"], &out["balances_unknown"]), (&json!(1), &json!([]), &json!(1)));
    let check = step(&boss, &north, "check").await;
    assert!(
        check["in_the_way"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["message"].as_str().unwrap().starts_with("3 memberships would not be billed by either system.")),
        "{check}"
    );
    let said = check["in_the_way"].as_array().unwrap().iter().find(|w| w["step"] == "balances").unwrap()["message"].as_str().unwrap().to_string();
    assert!(said.starts_with("One balance did not come in. Cy Moss: an amount that cannot be read, balances line 4."), "{said}");
    let of = format!("/v1/imports/{}/balances", load.id);
    let lost = boss.get(&of).await.body[0].clone();
    assert_eq!((&lost["amount_text"], &lost["amount_minor"], &lost["open"]), (&json!("some"), &json!(null), &json!(true)), "{lost}");
    // It may be credit.
    assert_eq!(charge(&pool, "invoice", id(&pool, "clubs", "N").await, id(&pool, "people", "cy").await).await.unwrap_err(), "HB027");
    assert_eq!(decide(&boss, &of, &lost, "left_out", None).await.status, 200);
    switches_once_decided(&app, &boss, &north, 3).await;
}

/// Decides about a balance that did not come in.
async fn decide(boss: &Client, of: &str, about: &Value, decision: &str, amount_minor: Option<i64>) -> common::Reply {
    let body = json!({ "decision": decision, "amount_minor": amount_minor, "reason": "Asked them by phone" });
    boss.send("POST", &format!("{of}/{}", about["id"].as_str().unwrap()), Some(body)).await
}

/// The export with these rows at the end of balances.csv.
fn with_balances(rows: &str) -> Folder {
    let mut f = export("fay", month(0), "80.00");
    f.get_mut("balances.csv").unwrap().extend(rows.as_bytes());
    f
}

/// Why the club cannot switch.
async fn no_switch(boss: &Client, north: &str) -> String {
    let no = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "club" }))).await;
    assert_eq!(no.status, 409, "{}", no.body);
    let way = step(boss, north, "switch").await["in_the_way"].clone();
    let w =
        way.as_array().unwrap().iter().find(|w| w["step"] == "balances" && w["message"] == no.body["detail"]).unwrap_or_else(|| panic!("{way} {}", no.body));
    let decided_there = w["message"].as_str().unwrap().contains("open the last import");
    assert_eq!(w["import_id"].is_string(), decided_there, "it leads to where it is dealt with: {way}");
    no.body["detail"].as_str().unwrap().to_string()
}

/// Whether Harbor charges this club, as if that were all there is to it.
async fn harbor_charges(pool: &PgPool, club: Uuid, yes: bool) {
    let sql = "UPDATE platform.run_by SET runner = CASE WHEN $2 THEN 'here' ELSE 'there' END, charge_from = CASE WHEN $2 THEN now() - interval '1 day' END WHERE club_id = $1 AND area = 'payments'";
    assert_eq!(sqlx::query(sql).bind(club).bind(yes).execute(pool).await.unwrap().rows_affected(), 1);
}

async fn opening(pool: &PgPool, person: Uuid) -> Vec<(i64, i64)> {
    sqlx::query_as(
        "SELECT o.amount_minor, (SELECT sum(l.amount_minor)::bigint FROM billing.ledger_entry l WHERE l.account_id = a.id) FROM billing.opening_balance o JOIN billing.account a ON a.id = o.account_id WHERE a.person_id = $1",
    )
    .bind(person)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_credit_stops_the_switch_and_every_charge_until_somebody_decides(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let first = load(&app, &with_balances("b8,fay,N,-31.00,USD,31 January\n")).await;
    pass(&boss, &north).await;
    let of = format!("/v1/imports/{}/balances", first.id);
    let (n, fay, ada) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await, id(&pool, "people", "ada").await);

    let lost = boss.get(&of).await.body[0].clone();
    assert_eq!(
        (&lost["payer"], &lost["amount_text"], &lost["amount_minor"], &lost["currency"]),
        (&json!("Fay Lund"), &json!("-31.00"), &json!(-3_100), &json!("USD"))
    );
    assert_eq!(
        (&lost["file"], &lost["line"], &lost["club"], &lost["open"]),
        (&json!("balances"), &json!(4), &json!("Tidewater North"), &json!(true)),
        "{lost}"
    );
    assert!(no_switch(&boss, &north).await.contains("Fay Lund: 31.00 USD in credit, balances line 4."));

    // Neither the gates, nor a reason for the check step, nor some people first is a way around it.
    let why = json!({ "about": "refused", "key": "balances", "reason": "It is all right" });
    boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(why)).await;
    assert_eq!(boss.get(&format!("/v1/moves/{north}/refused")).await.body, json!([]));
    no_switch(&boss, &north).await;
    let some = |who: Uuid| json!({ "what": "people", "who": { "people": [who] } });
    let path = format!("/v1/moves/{north}/turns");
    let no = boss.send("POST", &path, Some(some(fay))).await;
    assert!(no.status == 409 && no.body["detail"].as_str().unwrap().contains("Fay Lund: 31.00 USD in credit"), "{}", no.body);

    // Even where Harbor charges, it does not charge this one.
    harbor_charges(&pool, n, true).await;
    assert_eq!(charge(&pool, "invoice", n, fay).await.unwrap_err(), "HB027");
    assert_eq!(charge(&pool, "card", n, fay).await.unwrap_err(), "HB027");
    assert_eq!(why_not(&pool, n, fay, "2030-01-01").await.as_deref(), Some("credit_waits"));
    // It is still the one that bills them, which is what an import that comes meanwhile has to go by.
    assert_eq!((whose(&pool, n, ada).await, whose(&pool, n, fay).await), ((true, true, true), (true, true, false)));
    harbor_charges(&pool, n, false).await;
    assert_eq!((whose(&pool, n, ada).await, whose(&pool, n, fay).await), ((false, false, false), (false, false, false)));

    // It is for a person who signed in a moment ago, and needs a reason.
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&pool).await.unwrap();
    let stale = decide(&boss, &of, &lost, "left_out", None).await;
    assert_eq!((stale.status.as_u16(), &stale.body["type"]), (403, &json!("prove_again")), "{}", stale.body);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&pool).await.unwrap();
    let mute = json!({ "decision": "left_out", "reason": " " });
    assert_eq!(boss.send("POST", &format!("{of}/{}", lost["id"].as_str().unwrap()), Some(mute)).await.status, 422);
    assert_eq!(decide(&boss, &of, &lost, "by_hand", None).await.status, 422);

    // To load it again is no answer until it is loaded.
    assert_eq!(decide(&boss, &of, &lost, "again", None).await.status, 200);
    assert!(no_switch(&boss, &north).await.contains("which is to be loaded again"));
    assert_eq!(charge(&pool, "invoice", n, fay).await.unwrap_err(), "HB027");

    let entered = decide(&boss, &of, &lost, "by_hand", Some(-3_100)).await;
    assert_eq!((entered.status.as_u16(), &entered.body[0]["open"], &entered.body[0]["harbor_minor"]), (200, &json!(false), &json!(-3_100)), "{}", entered.body);
    assert_eq!(opening(&pool, fay).await, [(-3_100, -3_100)]);
    harbor_charges(&pool, n, true).await;
    assert!(charge(&pool, "invoice", n, fay).await.is_ok());
    harbor_charges(&pool, n, false).await;
    let line: Value = sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'import.balance_entered' AND person_id = $1")
        .bind(fay)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        (&line["reason"], &line["amount_minor"], &line["currency"], &line["club_id"]),
        (&json!("Asked them by phone"), &json!(-3_100), &json!("USD"), &json!(n))
    );

    // The same row again is answered, and is not counted twice.
    load(&app, &with_balances("b8,fay,N,-31.00,USD,31 January\n")).await;
    nobody_shares(&boss, &north).await;
    assert_eq!(opening(&pool, fay).await, [(-3_100, -3_100)]);
    assert_eq!(boss.get(&of).await.body[0]["open"], json!(false));
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_debt_stops_the_switch_until_it_comes_in_or_is_left_out(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let first = load(&app, &with_balances("b8,fay,N,31.00,USD,31 January\n")).await;
    pass(&boss, &north).await;
    let of = format!("/v1/imports/{}/balances", first.id);
    let (n, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    assert!(no_switch(&boss, &north).await.contains("Fay Lund: 31.00 USD owed, balances line 4."));
    // A debt that nobody asks for takes nothing from anybody.
    harbor_charges(&pool, n, true).await;
    assert!(charge(&pool, "invoice", n, fay).await.is_ok());
    harbor_charges(&pool, n, false).await;
    assert_eq!(decide(&boss, &of, &boss.get(&of).await.body[0], "left_out", None).await.status, 200);
    assert!(step(&boss, &north, "switch").await["in_the_way"].as_array().unwrap().iter().all(|w| w["step"] != "balances"));

    // The decision was about this amount and about no other.
    load(&app, &with_balances("b8,fay,N,45.00,USD,31 January\n")).await;
    nobody_shares(&boss, &north).await;
    assert!(no_switch(&boss, &north).await.contains("45.00 USD owed"));

    // Files without balances answer nothing.
    let mut none = with_balances("");
    none.remove("balances.csv");
    load(&app, &none).await;
    nobody_shares(&boss, &north).await;
    assert!(no_switch(&boss, &north).await.contains("45.00 USD owed"));

    load(&app, &with_balances("b8,fay,N,45.00,USD,2030-01-31\n")).await;
    nobody_shares(&boss, &north).await;
    assert_eq!(boss.get(&of).await.body, json!([]));
    assert_eq!(opening(&pool, fay).await, [(4_500, 4_500)]);
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_balance_entered_by_hand_follows_its_row_once_that_is_right(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let first = load(&app, &with_balances("b8,fay,N,31.00,USD,31 January\n")).await;
    pass(&boss, &north).await;
    let of = format!("/v1/imports/{}/balances", first.id);
    let fay = id(&pool, "people", "fay").await;
    assert_eq!(decide(&boss, &of, &boss.get(&of).await.body[0], "by_hand", Some(3_100)).await.status, 200);
    assert_eq!(opening(&pool, fay).await, [(3_100, 3_100)]);
    load(&app, &with_balances("b8,fay,N,28.00,USD,2030-01-31\n")).await;
    assert_eq!(opening(&pool, fay).await, [(2_800, 2_800)]);
    assert_eq!(boss.get(&of).await.body, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_company_with_a_lost_credit_is_not_charged(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let mut files = with_balances("");
    files.insert("companies.csv".into(), b"id,name\nfoods,Tidewater Foods\n".to_vec());
    files.insert(
        "balances.csv".into(),
        b"id,person_id,company_id,club_id,amount,currency,as_of\nb1,ada,,N,20.00,USD,2030-01-31\nb8,,foods,N,-60.00,USD,soon\n".to_vec(),
    );
    let first = load(&app, &files).await;
    pass(&boss, &north).await;
    assert!(no_switch(&boss, &north).await.contains("Tidewater Foods: 60.00 USD in credit"));
    let (n, foods) = (id(&pool, "clubs", "N").await, id(&pool, "companies", "foods").await);
    let account: Uuid =
        sqlx::query_scalar("INSERT INTO billing.account (id, club_id, company_id, currency) VALUES (gen_random_uuid(), $1, $2, 'USD') RETURNING id")
            .bind(n)
            .bind(foods)
            .fetch_one(&pool)
            .await
            .unwrap();
    let bill = async || {
        let made = sqlx::query(
            "INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, currency, state, cause, actor) VALUES (gen_random_uuid(), $1, $2, 'card', 100, 'USD', 'unknown', 'staff', '{}')",
        )
        .bind(n)
        .bind(account)
        .execute(&pool)
        .await;
        made.map(|_| ()).map_err(|e| e.into_database_error().unwrap().code().unwrap().to_string())
    };
    harbor_charges(&pool, n, true).await;
    assert_eq!(bill().await, Err("HB027".into()));
    harbor_charges(&pool, n, false).await;
    let of = format!("/v1/imports/{}/balances", first.id);
    assert_eq!(decide(&boss, &of, &boss.get(&of).await.body[0], "by_hand", Some(-6_000)).await.status, 200);
    harbor_charges(&pool, n, true).await;
    assert_eq!(bill().await, Ok(()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_with_a_balance_in_two_files_is_asked_about(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let owes = |name: &str| json!({ "name": name, "subject": "balances", "columns": { "No": "person_id", "Club": "club", "Due": "balance" } });
    let recipe = json!({
        "source": "old",
        "defaults": { "club": "", "time_zone": "America/New_York", "currency": "USD", "country": "US", "cadence": "monthly" },
        "tables": [
            { "name": "clubs.csv", "subject": "clubs", "columns": { "No": "club_id", "Name": "name" } },
            { "name": "members.csv", "subject": "people", "columns": { "No": "person_id", "First": "first_name", "Last": "last_name" } },
            owes("dues.csv"),
            owes("shop.csv"),
        ],
        "values": {},
    });
    let files = Folder::from([
        ("mapping.json".to_string(), recipe.to_string().into_bytes()),
        ("clubs.csv".into(), b"No,Name\nN,Tidewater North\n".to_vec()),
        ("members.csv".into(), b"No,First,Last\n1,Ada,Moss\n2,Fay,Lund\n".to_vec()),
        ("dues.csv".into(), b"No,Club,Due\n1,N,20.00\n2,N,0.00\n".to_vec()),
        ("shop.csv".into(), b"No,Club,Due\n2,N,0.00\n1,N,-7.50\n".to_vec()),
    ]);
    let load = load(&app, &files).await;
    pass(&boss, &north).await;
    let of = format!("/v1/imports/{}/balances", load.id);
    let all = boss.get(&of).await.body;
    let from = |file: &str| all.as_array().unwrap().iter().find(|b| b["file"] == file).unwrap();
    let (dues, shop) = (from("dues.csv"), from("shop.csv"));
    assert_eq!(
        (all.as_array().unwrap().len(), &shop["line"], &shop["amount_minor"], &shop["amount_text"]),
        (2, &json!(3), &json!(-750), &json!("-7.50")),
        "{all}"
    );
    assert_eq!((&dues["line"], &dues["amount_minor"], &dues["amount_text"]), (&json!(2), &json!(2_000), &json!("20.00")), "{all}");
    for lost in [dues, shop] {
        assert_eq!((&lost["payer"], &lost["harbor_minor"]), (&json!("Ada Moss"), &Value::Null), "Harbor does not choose: {all}");
    }
    // Both together.
    assert_eq!(decide(&boss, &of, dues, "by_hand", Some(1_250)).await.status, 200);
    assert!(no_switch(&boss, &north).await.contains("shop.csv line 3"));
    assert_eq!(decide(&boss, &of, shop, "left_out", None).await.status, 200);
    assert_eq!(opening(&pool, id(&pool, "people", "1").await).await, [(1_250, 1_250)]);
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_balance_on_the_line_of_a_refused_member_hides_nothing(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let recipe = json!({
        "source": "old",
        "defaults": { "club": "", "time_zone": "America/New_York", "currency": "USD", "country": "US", "cadence": "monthly" },
        "tables": [
            { "name": "clubs.csv", "subject": "clubs", "columns": { "No": "club_id", "Name": "name" } },
            { "name": "members.csv", "subject": "people", "columns": { "No": "person_id", "First": "first_name", "Last": "last_name", "Born": "birth_date", "Club": "club", "Due": "balance" } },
        ],
        "values": {},
    });
    let files = Folder::from([
        ("mapping.json".to_string(), recipe.to_string().into_bytes()),
        ("clubs.csv".into(), b"No,Name\nN,Tidewater North\n".to_vec()),
        ("members.csv".into(), b"No,First,Last,Born,Club,Due\n1,Ada,Moss,1980-02-03,N,20.00\n2,Fay,Lund,1985-02-31,N,-7.50\n".to_vec()),
    ]);
    let load = load(&app, &files).await;
    let refused = boss.get(&format!("/v1/moves/{north}/refused")).await.body;
    assert_eq!((refused.as_array().unwrap().len(), &refused[0]["file"], &refused[0]["lines"]), (1, &json!("members.csv"), &json!([3])), "{refused}");
    let lost = boss.get(&format!("/v1/imports/{}/balances", load.id)).await.body;
    assert_eq!(
        (lost.as_array().unwrap().len(), &lost[0]["line"], &lost[0]["amount_minor"], &lost[0]["person_id"]),
        (1, &json!(3), &json!(-750), &json!(null)),
        "{lost}"
    );
    // Whoever it is of is unknown, so it holds some people first as well.
    pass(&boss, &north).await;
    let ada = id(&pool, "people", "1").await;
    let no = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "people", "who": { "people": [ada] } }))).await;
    assert!(no.status == 409 && no.body["detail"].as_str().unwrap().contains("7.50 USD in credit"), "{}", no.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_from_before_the_list_of_balances_is_to_be_loaded_again(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &with_balances("")).await;
    pass(&boss, &north).await;
    sqlx::query("UPDATE platform.import_batch SET balances_kept = false").execute(&pool).await.unwrap();
    assert!(no_switch(&boss, &north).await.contains("Load all files of your current system again."));
    load(&app, &with_balances("")).await;
    nobody_shares(&boss, &north).await;
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_charged_while_a_later_file_has_a_balance_that_did_not_come_in(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    let load = load(&app, &with_balances("b8,fay,N,-31.00,USD,31 January\n")).await;
    nobody_shares(&boss, &north).await;
    assert!(not_confirmed(&boss, &path, 2).await.contains("Fay Lund: 31.00 USD in credit"));
    let of = format!("/v1/imports/{}/balances", load.id);
    assert_eq!(decide(&boss, &of, &boss.get(&of).await.body[0], "by_hand", Some(-3_100)).await.status, 200);
    let yes = let_charge(&boss, &path, 2).await;
    assert_eq!(yes.status, 200, "{}", yes.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_prices_are_one_question_and_a_club_switches_from_a_complete_import(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &with_rows(&[row_of("m5", "fay"), row_of("m5", "fay").replace(",80.00,", ",95.00,")])).await;
    pass(&boss, &north).await;
    let open = who_pays(&boss, &north).await;
    assert_eq!((open.len(), &open[0]["prices"], &open[0]["import_minor"]), (1, &json!([8_000, 9_500]), &json!(null)), "{open:?}");
    assert!(open[0]["why"].as_str().unwrap().contains("they do not have the same price: 80.00 USD or 95.00 USD."), "{open:?}");
    harbor_is_right(&boss, &north, &open[0]).await;

    // Changes that came later can hold a membership that was refused.
    let changes: Uuid = sqlx::query_scalar(
        "INSERT INTO platform.import_batch (id, source, name, state, whole, started_by, finished_at) VALUES (gen_random_uuid(), 'old', 'changes', 'done', false, '{}', now()) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let path = format!("/v1/moves/{north}/turns");
    let fay = id(&pool, "people", "fay").await;
    let says = "Changes came in after the last complete import";
    let told = async |body: Value| {
        let r = boss.send("POST", &path, Some(body)).await;
        if r.status == 202 {
            let stop = boss.send("POST", &format!("{path}/{}/stop", r.body["id"].as_str().unwrap()), None).await;
            assert_eq!(stop.status, 200, "{}", stop.body);
            return String::new();
        }
        r.body["detail"].as_str().unwrap().to_string()
    };
    let (club, some) = (json!({ "what": "club" }), json!({ "what": "people", "who": { "people": [fay] } }));
    assert!(told(club.clone()).await.contains(says));
    let way = step(&boss, &north, "switch").await["in_the_way"].clone();
    assert!(way.as_array().unwrap().iter().any(|w| w["message"].as_str().unwrap().contains(says)), "{way}");
    assert!(!told(some.clone()).await.contains(says), "the changes held nothing that was refused");
    sqlx::query("INSERT INTO platform.import_problem (batch_id, severity, file, line, source_key, message) VALUES ($1, 'refused', 'memberships', 2, 'm9', 'The plan is not there.')")
        .bind(changes)
        .execute(&pool)
        .await
        .unwrap();
    assert!(told(some).await.contains(says));

    load(&app, &with_rows(&[row_of("m5", "fay")])).await;
    nobody_shares(&boss, &north).await;
    assert_eq!(turn(&app, &boss, &north, club).await["state"], "switched");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rows_left_out_by_a_word_are_counted_and_a_paid_one_holds_the_switch(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let recipe = json!({
        "source": "old",
        "defaults": { "club": "", "time_zone": "America/New_York", "currency": "USD", "country": "US", "cadence": "monthly" },
        "tables": [
            { "name": "clubs.csv", "subject": "clubs", "columns": { "No": "club_id", "Name": "name" } },
            { "name": "members.csv", "subject": "people", "columns": { "No": "person_id", "First": "first_name", "Last": "last_name" } },
            { "name": "agreements.csv", "subject": "memberships", "columns": { "No": "membership_id", "Member": "person_id", "Club": "club", "Plan": "plan", "Status": "state", "Start": "starts_on", "Paid to": "billed_through", "Price": "price" } },
        ],
        "values": { "state": { "former": "skip", "active": "active" } },
    });
    let through = month(0) - chrono::Days::new(1);
    let rows: String = [("a1", "1", "Active", "80.00"), ("a2", "2", "Former", "60.00"), ("a3", "2", "Former", "0")]
        .iter()
        .map(|(no, who, status, price)| format!("{no},{who},N,Solo,{status},2020-01-01,{through},{price}\n"))
        .collect();
    let files = Folder::from([
        ("mapping.json".to_string(), recipe.to_string().into_bytes()),
        ("clubs.csv".into(), b"No,Name\nN,Tidewater North\n".to_vec()),
        ("members.csv".into(), b"No,First,Last\n1,Ada,Moss\n2,Fay,Lund\n".to_vec()),
        ("agreements.csv".into(), format!("No,Member,Club,Plan,Status,Start,Paid to,Price\n{rows}").into_bytes()),
    ]);
    load(&app, &files).await;
    pass(&boss, &north).await;
    let all = boss.get(&format!("/v1/moves/{north}/who-pays")).await.body;
    let open = all["memberships"].as_array().unwrap();
    assert_eq!((open.len(), &open[0]["old_id"], &open[0]["payer"], &open[0]["prices"]), (1, &json!("a2"), &json!("Fay Lund"), &json!([6_000])), "{all}");
    assert_eq!(open[0]["rows"], json!([{ "file": "agreements.csv", "line": 3 }]));
    let left = &all["skipped"][0];
    assert_eq!(
        (&left["value"], &left["rows"], &left["priced"], &left["sums"]),
        (&json!("Former"), &json!(2), &json!(1), &json!([{ "amount_minor": 6_000, "currency": "USD" }])),
        "{all}"
    );
    let evidence = step(&boss, &north, "check").await["evidence"].clone();
    assert!(
        evidence.as_str().unwrap().contains("2 rows were left out because") && evidence.as_str().unwrap().contains("1 of them has a price, 60.00 USD"),
        "{evidence}"
    );
    let no = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "club" }))).await;
    assert!(no.status == 409 && no.body["detail"].as_str().unwrap().contains("(a2), agreements.csv line 3"), "{}", no.body);
    harbor_is_right(&boss, &north, &open[0]).await;
    assert_eq!(turn(&app, &boss, &north, json!({ "what": "club" })).await["state"], "switched");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_charged_while_a_later_file_has_a_member_with_two_payers(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    load(&app, &with_rows(&[row_of("m5", "fay"), row_of("m5", "cy")])).await;
    nobody_shares(&boss, &north).await;
    assert!(not_confirmed(&boss, &path, 2).await.contains("Solo of Cy Moss or Fay Lund (m5)"));
    harbor_is_right(&boss, &north, &who_pays(&boss, &north).await[0]).await;
    let yes = let_charge(&boss, &path, 2).await;
    assert_eq!(yes.status, 200, "{}", yes.body);
}

/// Every bill and credit note in the order they were made, with what is still open on it.
async fn bills(pool: &PgPool) -> Vec<(String, String, i64, i64)> {
    open_is_kept(pool).await;
    sqlx::query_as(
        "SELECT coalesce(p.first_name, co.name), i.kind, i.total_minor, coalesce(s.open_minor, 0)::bigint FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id LEFT JOIN billing.invoice_standing s ON s.id = i.id
         ORDER BY i.created_at, 1, i.id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Switches North, says that Harbor bills what fell due, and bills this month and the next one.
async fn two_months_here(app: &App, boss: &Client, north: &str, payers: i64) -> (String, Vec<Uuid>) {
    let (n, m4) = (id(&app.pool, "clubs", "N").await, id(&app.pool, "memberships", "m4").await);
    let on = json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } });
    assert_eq!(boss.send("POST", &format!("/v1/clubs/{n}/billing"), Some(on)).await.status, 200);
    pass(boss, north).await;
    let switched = turn(app, boss, north, json!({ "what": "club" })).await;
    let path = format!("/v1/moves/{north}/turns/{}", switched["id"].as_str().unwrap());
    let ours = json!({ "memberships": [m4], "through": null, "reason": "Report 12 does not have it" });
    assert_eq!(boss.send("PUT", &format!("{path}/unbilled"), Some(ours)).await.status, 200);
    let confirmed = let_charge(boss, &path, payers).await;
    assert_eq!(confirmed.status, 200, "{}", confirmed.body);
    // Next month is billed ahead, so its days are still to come when the club goes back.
    (path, vec![bill_month(app, n, month(0)).await, bill_month(app, n, month(1)).await])
}

/// The same export, with m4 shared by Fay, Cy and a company.
fn in_three(mut files: Folder) -> Folder {
    files.insert("companies.csv".into(), b"id,name\nfoods,Tidewater Foods\n".to_vec());
    let rows =
        "id,membership_id,person_id,company_id,pays,amount,currency,percent\ns1,m4,cy,,percent,,,33\ns2,m4,,foods,amount,13.33,USD,\ns3,m4,fay,,rest,,,\n";
    files.insert("membership_payers.csv".into(), rows.as_bytes().to_vec());
    files
}

/// Goes back, lets the other system change m4 in two exports, and switches again.
async fn there_and_here_again(app: &App, boss: &Client, north: &str, path: &str, files: [Folder; 2], payers: i64) {
    let mark = boss.get(&format!("{path}/shares")).await.body["mark"].clone();
    let asked = boss.send("POST", &format!("{path}/back"), Some(json!({ "reason": "The doors do not open", "shares": mark }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    crate::common::program(app).await.run(Job::Turn(path.rsplit('/').next().unwrap().parse().unwrap()), None).await.unwrap();
    here_again(app, boss, north, path, files, payers).await;
}

/// The other system changes m4 in two exports, and the club comes to Harbor again.
async fn here_again(app: &App, boss: &Client, north: &str, path: &str, files: [Folder; 2], payers: i64) {
    // Somebody typed in how far Harbor billed. After that the other system goes its own way.
    for f in &files {
        load(app, f).await;
    }
    let changes = boss.get(&format!("{path}/changes")).await.body;
    for c in changes.as_array().unwrap().iter().filter(|c| c["state"] == "open") {
        let said = deal(boss, north, c, json!({ "state": "harbor" })).await;
        assert_eq!(said.status, 200, "{c}: {}", said.body);
    }
    pass(boss, north).await;
    let again = turn(app, boss, north, json!({ "what": "club" })).await;
    assert_eq!(again["state"], "switched", "{again}");
    stopped(boss, north, &again, payers).await;
}

/// Nothing was corrected, nothing is waiting to be, and every membership of these runs is accounted for.
async fn left_alone(pool: &PgPool, runs: Vec<Uuid>) {
    let mut db = pool.acquire().await.unwrap();
    let corrected: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.correction").fetch_one(&mut *db).await.unwrap();
    assert_eq!(corrected, 0);
    for run in runs {
        let c = harbor::billing::check::check(&mut db, run).await.unwrap();
        let left: Vec<_> = c.listed.iter().chain(&c.corrected_next).map(|l| (&l.reason, l.amount_minor)).collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

/// Sold after the run of the month. No run of Harbor comes any more once the club goes back, so the days are listed by then.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_no_run_billed_are_listed_when_the_club_goes_back(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &export("fay", month(0), "80.00")).await;
    let (path, _) = two_months_here(&app, &boss, &north, 2).await;
    let (n, m4, sold) = (id(&pool, "clubs", "N").await, id(&pool, "memberships", "m4").await, Uuid::now_v7());
    let today = harbor::billing::settings::today("America/New_York");
    for sql in [
        "INSERT INTO memberships.membership SELECT (jsonb_populate_record(m, jsonb_build_object('id', $2, 'starts_on', $3, 'billed_through', NULL))).* FROM memberships.membership m WHERE id = $1",
        "INSERT INTO memberships.membership_price_line SELECT (jsonb_populate_record(l, jsonb_build_object('id', gen_random_uuid(), 'membership_id', $2, 'starts_on', $3))).* FROM memberships.membership_price_line l WHERE membership_id = $1",
        "INSERT INTO memberships.membership_person SELECT (jsonb_populate_record(p, jsonb_build_object('id', gen_random_uuid(), 'membership_id', $2, 'starts_on', $3))).* FROM memberships.membership_person p WHERE membership_id = $1",
    ] {
        sqlx::query(sql).bind(m4).bind(sold).bind(today).execute(&pool).await.unwrap();
    }
    let kept = async || {
        sqlx::query_as::<_, (Uuid, chrono::NaiveDate, chrono::NaiveDate)>(
            "SELECT membership_id, first_day, last_day FROM billing.missed_days WHERE club_id = $1",
        )
        .bind(n)
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    assert_eq!(kept().await, []);
    let mark = boss.get(&format!("{path}/shares")).await.body["mark"].clone();
    let asked = boss.send("POST", &format!("{path}/back"), Some(json!({ "reason": "The doors do not open", "shares": mark }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    crate::common::program(&app).await.run(Job::Turn(path.rsplit('/').next().unwrap().parse().unwrap()), None).await.unwrap();
    assert_eq!(kept().await, [(sold, today, today)], "the other system bills the days after it");
}

/// Fay at a club that came to Harbor and may go back.
struct Fay {
    app: App,
    boss: Client,
    north: String,
    path: String,
    n: Uuid,
    m4: Uuid,
}

impl Fay {
    async fn here(pool: &PgPool) -> Fay {
        let app = app(pool.clone());
        let boss = someone(&app, ALL).await;
        let north = start(&boss, "Tidewater North").await;
        load(&app, &export("fay", month(0), "80.00")).await;
        let (path, _) = two_months_here(&app, &boss, &north, 2).await;
        let (n, m4) = (id(pool, "clubs", "N").await, id(pool, "memberships", "m4").await);
        Fay { app, boss, north, path, n, m4 }
    }

    async fn change(&self, change: Wanted) {
        let ask = NewChange { on: None, reason: "They asked for it".into(), reason_id: None, waive: true, change };
        let mut tx = self.app.pool.begin().await.unwrap();
        make_at(&mut tx, &actor(), self.m4, &ask, Utc::now()).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn run(&self, n: u32) {
        bill_month(&self.app, self.n, month(n)).await;
    }

    async fn goes_back(&self) {
        let mark = self.boss.get(&format!("{}/shares", self.path)).await.body["mark"].clone();
        let asked = self.boss.send("POST", &format!("{}/back", self.path), Some(json!({ "reason": "The doors do not open", "shares": mark }))).await;
        assert_eq!(asked.status, 202, "{}", asked.body);
        let turn = self.path.rsplit('/').next().unwrap().parse().unwrap();
        crate::common::program(&self.app).await.run(Job::Turn(turn), None).await.unwrap();
    }

    /// What waits for a person about next month.
    async fn listed(&self) -> Option<Value> {
        let all = self.boss.get(&format!("/v1/billing/unbilled?club_id={}", self.n)).await.body;
        all["months"].as_array().unwrap().iter().find(|m| m["month"] == json!(month(1))).cloned()
    }

    async fn decide(&self, act: &str, amount: i64) -> common::Reply {
        let mut body = json!({ "amount_minor": amount });
        if act == "let-go" {
            body["reason"] = "Billed in the old system".into();
        }
        self.boss.send("POST", &format!("/v1/billing/unbilled/{}/{}/{act}", self.m4, month(1)), Some(body)).await
    }

    /// What was billed for the plan next month, with every correction.
    async fn billed(&self) -> i64 {
        let sql = "SELECT coalesce(sum(x.minor), 0)::bigint FROM billing.billed_days d CROSS JOIN LATERAL (SELECT net_minor + tax_minor AS minor FROM billing.invoice_line WHERE billed_days_id = d.id
             UNION ALL SELECT net_minor + tax_minor FROM billing.correction WHERE billed_days_id = d.id) x WHERE d.membership_id = $1 AND d.first_day = $2 AND d.addon_id IS NULL";
        sqlx::query_scalar(sql).bind(self.m4).bind(month(1)).fetch_one(&self.app.pool).await.unwrap()
    }

    async fn bills(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM billing.invoice").fetch_one(&self.app.pool).await.unwrap()
    }

    /// The days of next month in the table: first, last, an extra, given back, decided.
    async fn rows(&self) -> Vec<(u32, u32, bool, bool, bool)> {
        let sql = "SELECT first_day, last_day, addon_id IS NOT NULL, given_back IS NOT NULL, settled_at IS NOT NULL FROM billing.missed_days
             WHERE membership_id = $1 AND first_day BETWEEN $2 AND $3 ORDER BY 3, 1, 5";
        let rows: Vec<(chrono::NaiveDate, chrono::NaiveDate, bool, bool, bool)> =
            sqlx::query_as(sql).bind(self.m4).bind(month(1)).bind(next(last_day())).fetch_all(&self.app.pool).await.unwrap();
        rows.into_iter().map(|r| (r.0.day(), r.1.day(), r.2, r.3, r.4)).collect()
    }
}

/// A day of next month.
fn next(day: u32) -> chrono::NaiveDate {
    month(1).with_day(day).unwrap()
}

/// The last day of next month.
fn last_day() -> u32 {
    (month(2) - chrono::Days::new(1)).day()
}

/// What the days up to this one of next month cost at a price a month.
fn up_to(price: i64, day: u32) -> i64 {
    price * i64::from(day) / i64::from(last_day())
}

/// A run gave Fay the days after the 10th of next month back. Then they stay, up to a day or for good.
async fn given_back_and_owed_again(pool: &PgPool, stays: Option<u32>) -> Fay {
    let fay = Fay::here(pool).await;
    fay.change(Wanted::Cancel { last_day: Some(next(10)) }).await;
    fay.run(2).await;
    assert_eq!(fay.billed().await, up_to(8_000, 10));
    fay.change(Wanted::Extend { ends_on: stays.map(next) }).await;
    fay
}

/// The days wait once the club went back. Harbor never bills them, not by hand either: a person says what became of them.
async fn listed_until_a_person_decides(fay: &Fay, here: u32) {
    let found = fay.listed().await.expect("the days are listed");
    let owed = up_to(8_000, here) - up_to(8_000, 10);
    assert_eq!((&found["from"], &found["to"], &found["amount_minor"]), (&json!(next(11)), &json!(next(here)), &json!(owed)));
    assert!(found["cannot_bill"].as_str().unwrap().contains("owed again"), "{found}");
    let before = fay.bills().await;
    let by_hand = fay.decide("bill", owed).await;
    assert_eq!(by_hand.status, 409, "{}", by_hand.body);
    let done = fay.decide("let-go", owed).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert_eq!((fay.listed().await, fay.bills().await, fay.billed().await), (None, before, up_to(8_000, 10)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_given_back_and_owed_again_are_listed_when_the_club_goes_back(pool: PgPool) {
    let fay = given_back_and_owed_again(&pool, None).await;
    fay.goes_back().await;
    listed_until_a_person_decides(&fay, last_day()).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_owed_again_of_somebody_who_then_left_are_listed_when_the_club_goes_back(pool: PgPool) {
    let fay = given_back_and_owed_again(&pool, Some(20)).await;
    fay.goes_back().await;
    listed_until_a_person_decides(&fay, 20).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_owed_again_of_somebody_who_then_left_are_billed_by_a_run_that_still_comes(pool: PgPool) {
    let fay = given_back_and_owed_again(&pool, Some(20)).await;
    fay.run(3).await;
    assert_eq!(fay.billed().await, up_to(8_000, 20), "the next run asks for them");
    fay.goes_back().await;
    assert_eq!(fay.listed().await, None);
}

/// The club comes to Harbor once more. What a person decided about the days in between stays decided.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_given_back_that_a_person_let_go_stay_so_when_the_club_comes_again(pool: PgPool) {
    let fay = given_back_and_owed_again(&pool, None).await;
    fay.goes_back().await;
    let owed = up_to(8_000, last_day()) - up_to(8_000, 10);
    assert_eq!(fay.decide("let-go", owed).await.status, 200);
    here_again(&fay.app, &fay.boss, &fay.north, &fay.path, [export("fay", month(2), "80.00"), export("fay", month(2), "80.00")], 2).await;
    fay.run(2).await;
    fay.run(3).await;
    assert_eq!((fay.listed().await, fay.billed().await), (None, up_to(8_000, 10)));
    let on_bills = "SELECT count(*) FROM billing.billed_days WHERE membership_id = $1 AND billed_by = 'harbor' AND first_day >= $2 AND first_day < $3";
    let count = async |from: u32| sqlx::query_scalar::<_, i64>(on_bills).bind(fay.m4).bind(month(from)).bind(month(from + 1)).fetch_one(&pool).await.unwrap();
    assert_eq!((count(1).await, count(2).await), (1, 1), "the month after is billed as ever");
    assert_eq!(fay.rows().await, [(11, last_day(), false, true, true)]);
}

/// The membership loses an extra it got in Harbor when the club goes back. What is owed for the extra is listed all the same.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_of_an_extra_that_were_given_back_and_are_owed_again_are_listed_too(pool: PgPool) {
    let fay = Fay::here(&pool).await;
    fay.change(Wanted::AddAddon { name: "Towels".into(), price_minor: 1_000, cadence: "monthly".into(), until: None, while_frozen: false }).await;
    fay.run(2).await;
    fay.change(Wanted::Cancel { last_day: Some(next(10)) }).await;
    fay.run(3).await;
    assert_eq!(fay.billed().await, up_to(8_000, 10));
    fay.change(Wanted::Extend { ends_on: None }).await;
    fay.goes_back().await;
    let extras: i64 =
        sqlx::query_scalar("SELECT count(*) FROM memberships.membership_addon WHERE membership_id = $1").bind(fay.m4).fetch_one(&pool).await.unwrap();
    assert_eq!(extras, 0, "the membership does not have it any more");
    let of = |price: i64| up_to(price, last_day()) - up_to(price, 10);
    let found = fay.listed().await.expect("the days are listed");
    assert_eq!((&found["from"], &found["to"], &found["amount_minor"]), (&json!(next(11)), &json!(next(last_day())), &json!(of(8_000) + of(1_000))));
    let last = last_day();
    // The extra came after the run of its month and was listed then. The ten days of it that are on a bill ask for nothing more.
    assert_eq!(fay.rows().await, [(11, last, false, true, false), (1, 10, true, false, false), (11, last, true, true, false)]);
    assert_eq!(fay.decide("bill", of(8_000) + of(1_000)).await.status, 409);
    assert_eq!(fay.decide("let-go", of(8_000) + of(1_000)).await.status, 200);
    assert_eq!(fay.listed().await, None);
    assert_eq!(fay.rows().await, [(11, last, false, true, true), (1, 10, true, false, false), (11, last, true, true, true)]);
}

/// A row that waits already for some of the days, or that a person decided about, never keeps a club from going back.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_goes_back_whatever_is_listed_for_days_that_were_given_back(pool: PgPool) {
    let fay = given_back_and_owed_again(&pool, None).await;
    let last = last_day();
    let row = async |from: u32, to: u32, how: Option<&str>| {
        let sql = "INSERT INTO billing.missed_days (id, membership_id, club_id, first_day, last_day, settled_at, settled_by, how, reason)
             VALUES (gen_random_uuid(), $1, $2, $3, $4, CASE WHEN $5 IS NOT NULL THEN now() END, CASE WHEN $5 IS NOT NULL THEN '{}'::jsonb END, $5, CASE WHEN $5 = 'let_go' THEN 'A gift' END)";
        sqlx::query(sql).bind(fay.m4).bind(fay.n).bind(next(from)).bind(next(to)).bind(how).execute(&pool).await.unwrap();
    };
    row(1, 4, Some("billed")).await;
    row(8, 14, None).await;
    row(16, 17, None).await;
    row(20, 21, Some("let_go")).await;
    row(24, 25, Some("billed")).await;
    fay.goes_back().await;
    let (given, open) = (true, false);
    assert_eq!(
        fay.rows().await,
        [
            (1, 4, false, false, true),
            (8, 10, false, false, open),
            (11, 14, false, given, open),
            (15, 15, false, given, open),
            (16, 17, false, given, open),
            (18, 19, false, given, open),
            (20, 21, false, false, true),
            (22, last, false, given, open),
            (24, 25, false, false, true),
        ]
    );
    let day = |d: u32| up_to(8_000, d) - up_to(8_000, d - 1);
    let owed: i64 = (11..=last).filter(|d| ![20, 21].contains(d)).map(day).sum();
    let found = fay.listed().await.expect("the days are listed");
    assert_eq!((&found["from"], &found["to"], &found["amount_minor"]), (&json!(next(11)), &json!(next(last)), &json!(owed)), "each day once");
}

/// A server from before the update runs beside the new one for a while. It asks which days are on no bill, and these are on one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_release_before_finds_nothing_to_bill_in_days_that_were_given_back(pool: PgPool) {
    use harbor_core::membership::{Billed, unbilled};
    let fay = given_back_and_owed_again(&pool, None).await;
    fay.goes_back().await;
    assert!(fay.listed().await.is_some());
    // Both questions as that release asks them, and then what it does with the answers.
    let waiting = "SELECT id, club_id, membership_id, addon_id, first_day, last_day FROM billing.missed_days
         WHERE settled_at IS NULL AND ($1::uuid[] IS NULL OR club_id = ANY($1)) AND ($2::uuid IS NULL OR membership_id = $2) ORDER BY membership_id, first_day, id";
    type Row = (Uuid, Uuid, Uuid, Option<Uuid>, chrono::NaiveDate, chrono::NaiveDate);
    let rows: Vec<Row> = sqlx::query_as(waiting).bind(vec![fay.n]).bind(fay.m4).fetch_all(&pool).await.unwrap();
    let on_bills = "SELECT membership_id, addon_id, first_day, last_day FROM billing.billed_days WHERE membership_id = ANY($1)";
    let days: Vec<(Uuid, Option<Uuid>, chrono::NaiveDate, chrono::NaiveDate)> = sqlx::query_as(on_bills).bind(vec![fay.m4]).fetch_all(&pool).await.unwrap();
    let life = life(&pool, fay.m4).await;
    let open = |bills: &[Billed], r: &Row| {
        let before = r.4.pred_opt().map(|to| Billed { addon_id: r.3, from: chrono::NaiveDate::MIN, to });
        let closed: Vec<Billed> = bills.iter().cloned().chain(before).collect();
        unbilled(&life, r.4, r.5, 1, &closed).into_iter().filter(|p| p.addon_id == r.3).count()
    };
    let bills: Vec<Billed> = days.into_iter().map(|(_, addon_id, from, to)| Billed { addon_id, from, to }).collect();
    let given: Vec<&Row> = rows.iter().filter(|r| r.4 == next(11)).collect();
    assert_eq!(given.len(), 1);
    assert_eq!((open(&bills, given[0]), open(&[], given[0])), (0, 1), "only the bill they are on keeps them from being asked for");
    // If it billed them all the same, the database would refuse the day, whoever is in charge of the club.
    let again = "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, amount_minor, club_id, tax_rates, prices_include_tax, made_of)
         SELECT gen_random_uuid(), membership_id, $2, last_day, billed_by, amount_minor, club_id, tax_rates, prices_include_tax, made_of FROM billing.billed_days WHERE membership_id = $1 AND first_day = $3";
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    let refused = sqlx::query(again).bind(fay.m4).bind(next(11)).bind(month(1)).execute(&mut *tx).await.unwrap_err();
    assert_eq!(refused.as_database_error().and_then(|e| e.constraint()), Some("billed_once"), "{refused}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_billed_before_going_back_keep_their_payer_and_their_price(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &export("fay", month(0), "80.00")).await;
    let (path, mut runs) = two_months_here(&app, &boss, &north, 2).await;

    // Fay got 10.00 of this month back, and owes that much less.
    let payment: Uuid = sqlx::query_scalar("SELECT p.id FROM billing.invoice i JOIN billing.payment p ON p.invoice_id = i.id WHERE i.period_start = $1")
        .bind(month(0))
        .fetch_one(&pool)
        .await
        .unwrap();
    let off = json!({ "amount_minor": 1_000, "reason": "The pool was closed" });
    let refund = boss.send("POST", &format!("/v1/payments/{payment}/refunds"), Some(off)).await;
    assert!(refund.status.is_success(), "{}", refund.body);
    let given = async || {
        let sql = "SELECT to_jsonb(r)::text FROM billing.refund r UNION ALL SELECT to_jsonb(d)::text FROM billing.billed_days d WHERE last_day < $1 ORDER BY 1";
        sqlx::query_scalar::<_, String>(sql).bind(month(2)).fetch_all(&pool).await.unwrap()
    };
    let (before, was) = (bills(&pool).await, given().await);
    let row = |who: &str, kind: &str, total: i64| (who.to_string(), kind.to_string(), total, 0);
    assert_eq!(before, [row("Fay", "invoice", 8_000), row("Fay", "invoice", 8_000), row("Fay", "credit_note", 1_000)]);

    // Over there Cy pays from now on, and more.
    there_and_here_again(&app, &boss, &north, &path, [export("fay", month(2), "80.00"), export("cy", month(2), "95.00")], 2).await;
    let (n, m4) = (id(&pool, "clubs", "N").await, id(&pool, "memberships", "m4").await);
    runs.push(bill_month(&app, n, month(2)).await);

    let now = bills(&pool).await;
    assert_eq!((&now[..3], &now[3..]), (&before[..], &[row("Cy", "invoice", 9_500)][..]), "nobody is credited or charged for the days Fay paid");
    assert_eq!(given().await, was);
    let credit: i64 = sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE ledger_code = 'credit'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(credit, 0, "no account credit was made");
    let taken: Vec<i64> =
        sqlx::query_scalar("SELECT taken_minor FROM billing.payment WHERE state = 'paid' ORDER BY created_at, id").fetch_all(&pool).await.unwrap();
    assert_eq!(taken, [8_000, 8_000, 9_500]);
    left_alone(&pool, runs).await;
    // What Harbor has billed since is corrected as ever.
    let from = harbor::billing::corrections::first_day(&mut pool.acquire().await.unwrap(), &[m4]).await.unwrap();
    assert_eq!(from[&m4], month(2));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_billed_before_going_back_keep_the_parts_they_were_shared_in(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &in_three(export("fay", month(0), "80.00"))).await;
    let m4 = id(&pool, "memberships", "m4").await;
    let (path, mut runs) = two_months_here(&app, &boss, &north, 4).await;
    let row = |who: &str, total: i64, open: i64| (who.to_string(), "invoice".to_string(), total, open);
    let sorted = |mut all: Vec<(String, String, i64, i64)>| {
        all.sort();
        all
    };
    let before = sorted(bills(&pool).await);
    let shared = [row("Cy", 2_640, 0), row("Fay", 4_027, 0), row("Tidewater Foods", 1_333, 1_333)];
    assert_eq!(before, sorted(shared.iter().chain(&shared).cloned().collect()));

    there_and_here_again(&app, &boss, &north, &path, [in_three(export("fay", month(2), "80.00")), in_three(export("fay", month(2), "95.00"))], 4).await;
    // The company still pays its part of m4, so it is taken off there as well, once like everybody else.
    let turns = boss.get(&format!("/v1/moves/{north}")).await.body["turns"].clone();
    let second = turns.as_array().unwrap().iter().find(|t| !path.ends_with(t["id"].as_str().unwrap())).unwrap();
    let off = boss.get(&format!("/v1/moves/{north}/turns/{}/payers", second["id"].as_str().unwrap())).await.body;
    let mut names: Vec<&str> = off.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Ada Moss", "Cy Moss", "Fay Lund", "Tidewater Foods"]);
    // Cy pays half now and the company another amount, both said for all days there ever were.
    let more = "UPDATE billing.split SET share_ppm = CASE WHEN amount_minor IS NULL THEN 500000 END, amount_minor = CASE WHEN amount_minor IS NOT NULL THEN 2000 END WHERE membership_id = $1";
    sqlx::query(more).bind(m4).execute(&pool).await.unwrap();
    runs.push(bill_month(&app, id(&pool, "clubs", "N").await, month(2)).await);

    let new = [row("Cy", 4_750, 0), row("Fay", 2_750, 0), row("Tidewater Foods", 2_000, 2_000)];
    assert_eq!(
        sorted(bills(&pool).await),
        sorted(before.iter().chain(&new).cloned().collect()),
        "the old parts stay, and the new ones count from the second switch"
    );
    left_alone(&pool, runs).await;
}

/// A club that Harbor runs, where Fay's bill of 80.00 for this month is shared with Cy and a company.
async fn shared_month(app: &harbor::app::App, boss: &Client, pool: &PgPool) -> (String, String, Uuid) {
    let north = start(boss, "Tidewater North").await;
    let first = harbor::billing::settings::today("America/New_York").with_day(1).unwrap();
    let (ahead, before) = (first + chrono::Months::new(3), first - chrono::Days::new(1));
    let (all, fays, fays_own) = (format!("active,2020-01-01,{ahead},"), format!("fay,active,2020-01-01,{ahead},"), format!("fay,active,2020-01-01,{before},"));
    let files = clubs(&[
        ("memberships", "currency,billed_through", "currency"),
        ("memberships", "USD,2020-01-31", "USD"),
        ("memberships", "starts_on,amount", "starts_on,billed_through,amount"),
        ("memberships", "active,2020-01-01,", &all),
        ("memberships", &fays, &fays_own),
    ]);
    load(app, &files).await;
    let foods = company(pool, "Tidewater Foods").await;
    let membership = share_with(boss, pool, None).await;
    share_with(boss, pool, Some(foods)).await;
    pass(boss, &north).await;
    let switched = turn(app, boss, &north, json!({ "what": "club" })).await;
    let path = format!("/v1/moves/{north}/turns/{}", switched["id"].as_str().unwrap());
    (north, path, membership)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_goes_back_only_when_the_other_system_knows_every_share(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (_, path, membership) = shared_month(&app, &boss, &pool).await;
    let list = async || boss.get(&format!("{path}/shares")).await.body;
    let back = async |mark: Option<&Value>| {
        let body = json!({ "reason": "The doors do not open", "shares": mark });
        boss.send("POST", &format!("{path}/back"), Some(body)).await
    };
    let told = list().await;
    let rows: Vec<_> = told["shares"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["payer"].as_str().unwrap(), s["pays"].as_str().unwrap(), s["amount_minor"].as_i64().unwrap(), s["whole_minor"].as_i64().unwrap()))
        .collect();
    assert_eq!(rows, [("Fay Lund", "the rest", 4_027, 8_000), ("Cy Moss", "33 percent", 2_640, 8_000), ("Tidewater Foods", "13.33 USD", 1_333, 8_000)]);
    assert_eq!(boss.get(&format!("{path}/shares.csv")).await.status, 200);

    let refused = back(None).await;
    assert_eq!(refused.status, 409);
    assert!(refused.body["detail"].as_str().unwrap().starts_with("Several people pay one bill together"), "{}", refused.body);
    // A share that ends after the list was read is still on it, with its last day, and the old yes no longer counts.
    sqlx::query("UPDATE billing.split SET ends_on = current_date WHERE membership_id = $1 AND share_ppm IS NOT NULL")
        .bind(membership)
        .execute(&pool)
        .await
        .unwrap();
    let stale = back(Some(&told["mark"])).await;
    assert_eq!(stale.status, 409);
    assert!(stale.body["detail"].as_str().unwrap().starts_with("Something changed"), "{}", stale.body);
    let state: String = sqlx::query_scalar("SELECT state FROM platform.move_turn").fetch_one(&pool).await.unwrap();
    assert_eq!(state, "switched", "nothing went back");
    let now = list().await;
    assert_eq!(now["shares"].as_array().unwrap().len(), 3);
    assert!(now["shares"][1]["to"].is_string(), "{now}");
    let gone = back(Some(&now["mark"])).await;
    assert_eq!(gone.status, 202, "{}", gone.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_the_other_system_left_out_stays_open_until_it_is_billed_once_or_let_go(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path, membership) = shared_month(&app, &boss, &pool).await;
    let due = boss.get(&format!("{path}/unbilled")).await.body[0].clone();
    let payer = |name: &str| due["parts"].as_array().unwrap().iter().find(|p| p["payer"] == name).unwrap()["id"].clone();
    let say = async |only: Value, through: &Value| {
        let body = json!({ "memberships": [membership], "through": through, "only": only, "reason": "Report 12 has Fay only" });
        boss.send("PUT", &format!("{path}/unbilled"), Some(body)).await
    };
    assert_eq!(say(json!([Uuid::now_v7()]), &due["to"]).await.status, 422, "nobody who pays this bill");
    assert_eq!(say(json!([]), &due["to"]).await.status, 422);
    assert_eq!(say(json!([payer("Fay Lund")]), &Value::Null).await.status, 422);
    let said = say(json!([payer("Fay Lund")]), &due["to"]).await;
    assert_eq!((said.status, said.body.as_array().map(Vec::len)), (StatusCode::OK, Some(0)), "{}", said.body);

    let list = format!("/v1/moves/{north}/parts");
    let parts = async || boss.get(&list).await.body.as_array().unwrap().clone();
    let open = parts().await;
    let rows: Vec<_> = open.iter().map(|p| (p["payer"].as_str().unwrap(), p["amount_minor"].as_i64().unwrap(), p["state"].as_str().unwrap())).collect();
    assert_eq!(rows, [("Cy Moss", 2_640, "open"), ("Tidewater Foods", 1_333, "open")]);
    let shut = async || boss.send("POST", &format!("/v1/moves/{north}/close"), Some(json!({ "reason": "Done" }))).await.body.to_string();
    assert!(shut().await.contains("Open shares of bills: 2"), "{}", shut().await);

    let cy = format!("{list}/{}", open[0]["id"].as_str().unwrap());
    let foods = format!("{list}/{}", open[1]["id"].as_str().unwrap());
    let yes = json!({ "not_billed_elsewhere": true });
    // Harbor may not bill anybody before the old billing is off.
    assert_eq!(boss.send("POST", &format!("{cy}/bill"), Some(yes.clone())).await.status, 409);
    assert_eq!(let_charge(&boss, &path, 4).await.status, 200);
    assert_eq!(boss.send("POST", &format!("{cy}/bill"), Some(json!({ "not_billed_elsewhere": false }))).await.status, 422);
    // Two people press at the same moment.
    let route = format!("{cy}/bill");
    let (one, two) = tokio::join!(boss.send("POST", &route, Some(yes.clone())), boss.send("POST", &route, Some(yes.clone())));
    let mut both = [one.status.as_u16(), two.status.as_u16()];
    both.sort();
    assert_eq!(both, [201, 409], "{} {}", one.body, two.body);
    assert_eq!(boss.send("POST", &format!("{cy}/waive"), Some(json!({ "reason": "Too late" }))).await.status, 409);

    assert_eq!(boss.send("POST", &format!("{foods}/waive"), Some(json!({ "reason": " " }))).await.status, 422);
    let waived = boss.send("POST", &format!("{foods}/waive"), Some(json!({ "reason": "The company has left" }))).await;
    assert_eq!((&waived.body["state"], &waived.body["reason"]), (&json!("waived"), &json!("The company has left")), "{}", waived.body);
    assert_eq!(boss.send("POST", &format!("{foods}/bill"), Some(yes)).await.status, 409);

    let bills: Vec<(i64, i64)> =
        sqlx::query_as("SELECT i.total_minor, count(l.id) FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id GROUP BY i.id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(bills, [(2_640, 1)]);
    let states: Vec<_> = parts().await.iter().map(|p| p["state"].as_str().unwrap().to_string()).collect();
    assert_eq!(states, ["billed", "waived"]);
    assert!(!shut().await.contains("Open shares of bills"));
    // The other system hears of it when the club goes back.
    let billed = boss.get(&format!("{path}/billed")).await.body;
    assert_eq!((billed.as_array().unwrap().len(), &billed[0]["payer"], &billed[0]["amount_minor"]), (1, &json!("Cy Moss"), &json!(2_640)), "{billed}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_pays_a_part_comes_along_and_a_company_only_with_the_club(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let fay = id(&pool, "people", "fay").await;
    let who = async || boss.send("POST", &format!("/v1/moves/{north}/people"), Some(json!({ "people": [fay] }))).await.body;
    assert_eq!(who().await.as_array().unwrap().len(), 1);
    share_with(&boss, &pool, None).await;
    let along = who().await;
    let cy = along.as_array().unwrap().iter().find(|p| p["name"] == "Cy Moss").unwrap();
    assert_eq!((&cy["why"], &cy["must"]), (&json!("Pays for Fay Lund"), &json!(true)));
    share_with(&boss, &pool, Some(company(&pool, "Tidewater Foods").await)).await;
    settle_who_pays(&boss, &north).await;
    let refused = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "people", "who": { "people": [fay] } }))).await;
    assert_eq!(refused.status, 409);
    assert!(refused.body["detail"].as_str().unwrap().starts_with("Tidewater Foods pays for these people too"), "{}", refused.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn bills_that_fall_due_around_the_switch_are_named_one_by_one(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    // Fay is billed ahead. Ada is not, and neither is Ben, for whom Ada pays.
    let ahead = (day() + chrono::Months::new(2)).to_string();
    let files = clubs(&[
        ("memberships", "currency,billed_through", "currency"),
        ("memberships", "USD,2020-01-31", "USD"),
        ("memberships", "starts_on,amount", "starts_on,billed_through,amount"),
        ("memberships", "2020-01-01,", "2020-01-01,2020-01-31,"),
        ("memberships", "fay,active,2020-01-01,2020-01-31,", &format!("fay,active,2020-01-01,{ahead},")),
    ]);
    load(&app, &files).await;
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    let path = format!("/v1/moves/{north}/turns/{}/unbilled", switched["id"].as_str().unwrap());
    let due = boss.get(&path).await.body;
    let due = due.as_array().unwrap();
    assert!(due.len() == 2 && due.iter().all(|d| d["payer"] == "Ada Moss" && d["reason"].is_null()), "{due:?}");
    let early = json!({ "memberships": [due[0]["membership_id"]], "through": "2020-01-01", "reason": "Report 12" });
    assert_eq!(boss.send("PUT", &path, Some(early)).await.status, 422);
    // They billed one of them. Harbor keeps that where it keeps its own, so the days cannot be billed again.
    let theirs = json!({ "memberships": [due[0]["membership_id"]], "through": due[0]["to"], "reason": "Report 12" });
    let left = boss.send("PUT", &path, Some(theirs)).await.body;
    assert_eq!((left.as_array().unwrap().len(), &left[0]["membership_id"]), (1, &due[1]["membership_id"]), "{left}");
    let kept: (String, String) = sqlx::query_as("SELECT billed_by, reference FROM billing.billed_days").fetch_one(&pool).await.unwrap();
    assert_eq!(kept, ("old".into(), "Report 12".into()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_has_one_move_and_a_member_who_changes_club_midway_is_shown_to_a_person(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    start(&boss, "Tidewater South").await;
    load(&app, &clubs(&[])).await;
    let (n, s, di) = (id(&pool, "clubs", "N").await, id(&pool, "clubs", "S").await, id(&pool, "people", "di").await);
    let again = json!({ "name": "Tidewater North", "club_id": n, "source": "other", "size": "small", "switch_on": day() + chrono::Days::new(20), "billing_day": 1, "lead": "Rosa" });
    assert_eq!(boss.send("POST", "/v1/moves", Some(again)).await.status, 409);
    pass(&boss, &north).await;
    turn(&app, &boss, &north, json!({ "what": "club" })).await;

    // Di changes to North there, after Harbor took North over.
    let changed = clubs(&[("people", "1990-04-05,S", "1990-04-05,N"), ("memberships", "m3,solo,S,di", "m3,solo,N,di")]);
    let next = load(&app, &changed).await;
    assert_eq!((sums(&next).1, sums(&next).3), (0, 2), "{:?}", next.counts);
    let stays: (Uuid, Uuid) = sqlx::query_as("SELECT p.home_club_id, m.club_id FROM people.person p JOIN billing.account a ON a.person_id = p.id JOIN memberships.membership m ON m.account_id = a.id WHERE p.id = $1")
        .bind(di)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stays, (s, s));
    let shown = boss.get(&format!("/v1/moves/{north}/incoming")).await.body;
    assert!(shown.to_string().contains("Di Reed"), "{shown}");
    assert!(!may_charge(&pool, s, di).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_move_closes_when_the_first_weeks_are_done_or_someone_says_why(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let asks = boss.get(&format!("/v1/moves/{north}/asks")).await.body;
    assert_eq!((&asks["asks"][0]["state"], &asks["asks"][0]["measured"]), (&json!("here"), &json!(true)), "{asks}");
    assert!(asks["letter"].as_str().unwrap().contains("Rosa"));
    pass(&boss, &north).await;
    turn(&app, &boss, &north, json!({ "what": "club" })).await;
    let days = boss.get(&format!("/v1/moves/{north}/days")).await.body;
    let today = days[0]["day"].as_str().unwrap().to_string();
    assert_eq!(boss.send("PUT", &format!("/v1/moves/{north}/days/{today}"), Some(json!({ "note": "Quiet." }))).await.status, 200);
    assert_eq!(boss.send("PUT", &format!("/v1/moves/{north}/days/2020-01-01"), Some(json!({}))).await.status, 409);
    let close = format!("/v1/moves/{north}/close");
    let refused = boss.send("POST", &close, Some(json!({ "reason": "" }))).await;
    assert!(refused.body["detail"].as_str().unwrap().contains("stopped billing"), "{}", refused.body);
    assert_eq!(boss.send("POST", &close, Some(json!({ "reason": "The old contract ended early." }))).await.body["state"], "closed");
    let turn = boss.get(&format!("/v1/moves/{north}")).await.body["turns"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/turns/{turn}/back"), Some(json!({ "reason": "Too late" }))).await.status, 409);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_example_in_the_guide_goes_as_the_guide_says(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    harbor::moves::demo::fill(&app).await.unwrap();
    harbor::moves::demo::fill(&app).await.unwrap();
    let moves = boss.get("/v1/moves").await.body;
    assert_eq!(moves.as_array().unwrap().len(), 1);
    let north = format!("/v1/moves/{}", moves[0]["id"].as_str().unwrap());
    let state = async |step: &str| {
        let all = boss.get(&north).await.body;
        all["steps"].as_array().unwrap().iter().find(|s| s["key"] == step).unwrap()["state"].as_str().unwrap().to_string()
    };
    assert_eq!((state("match").await, state("trial").await), ("done".into(), "done".into()));

    // The agreement of somebody whose birth date is none, and the one that belongs to nobody. Nobody would bill either.
    let nobody = who_pays(&boss, north.rsplit('/').next().unwrap()).await;
    assert_eq!(nobody.iter().map(|a| a["says"][0].as_str().unwrap()).collect::<Vec<_>>(), ["nobody", "nobody"], "{nobody:?}");
    for a in &nobody {
        let said = json!({ "keys": [a["key"]], "reason": "Explained in the guide." });
        assert_eq!(boss.send("POST", &format!("{north}/who-pays"), Some(said)).await.status, 200);
    }
    let refused = boss.get(&format!("{north}/refused")).await.body;
    assert_eq!(refused.as_array().unwrap().iter().map(|r| r["rows"].as_i64().unwrap()).sum::<i64>(), 1, "{refused}");
    for r in refused.as_array().unwrap() {
        let said = json!({ "about": "refused", "key": r["key"], "reason": "Explained in the guide." });
        assert_eq!(boss.send("POST", &format!("{north}/reasons"), Some(said)).await.status, 201);
    }
    assert_eq!(state("check").await, "done");

    let classes = boss.get(&format!("{north}/classes")).await.body;
    let booked: Vec<_> = classes["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| (k["name"].as_str().unwrap(), k["runner"].as_str().unwrap(), k["waiting"].as_i64().unwrap()))
        .collect();
    assert!(booked.contains(&("Morning Swim", "there", 0)) && booked.contains(&("Yoga", "there", 2)), "{classes}");

    let today = chrono::Utc::now().date_naive();
    let files = harbor_core::moving::example(today);
    let compare = async |month: chrono::NaiveDate, file: &str| {
        let csv = String::from_utf8(files[file].clone()).unwrap();
        let r = boss.send("POST", &format!("{north}/proofs"), Some(json!({ "month": month, "file_name": file, "csv": csv }))).await;
        assert_eq!(r.status, 201, "{}", r.body);
        let mut found: Vec<(String, usize)> =
            r.body["causes"].as_array().unwrap().iter().map(|c| (c["key"].as_str().unwrap().into(), c["payers"].as_array().unwrap().len())).collect();
        found.sort();
        found
    };
    let expected = |more: &[(&str, usize)]| {
        let mut all: Vec<(String, usize)> =
            [("frozen", 1), ("plan:Student:-400", 3), ("unknown", 2)].iter().chain(more).map(|(k, n)| ((*k).into(), *n)).collect();
        all.sort();
        all
    };
    assert_eq!(compare(today - chrono::Months::new(1), "billed/North, last month.csv").await, expected(&[]));
    assert_eq!(compare(today, "billed/North, this month.csv").await, expected(&[("owed", 1)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_folder_handed_over_by_a_program_is_taken_once(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let at = "2030-01-01T10:00:00Z".parse().unwrap();
    let put = async || harbor::moves::feeds::put(&crate::common::program(&app).await, "old", &clubs(&[]), true, Some(at)).await;
    assert!(put().await.is_err(), "nobody follows this system yet");
    let choice = json!({ "every_minutes": 5, "full_every_days": 1, "shrink_percent": 20, "stopped": false });
    assert_eq!(boss.send("PUT", "/v1/feeds/old", Some(choice)).await.status, 200);
    for _ in 0..2 {
        put().await.unwrap();
        crate::common::program(&app).await.run(Job::Follow, None).await.unwrap();
        assert!(!app.files.list("incoming/").await.unwrap().is_empty(), "nobody has checked it yet");
    }
    let taken: Vec<(Uuid, bool)> = sqlx::query_as("SELECT id, whole FROM platform.import_batch").fetch_all(&pool).await.unwrap();
    let [(batch, true)] = taken[..] else { panic!("{taken:?}") };
    app.run(Job::Check(batch), None).await.unwrap();
    app.run(Job::Load(batch), None).await.unwrap();
    app.run(Job::Follow, None).await.unwrap();
    assert!(app.files.list("incoming/").await.unwrap().is_empty());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_frozen_without_a_last_day_is_named_and_holds_up_nothing(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let billing = async || boss.get(&format!("/v1/moves/{north}")).await.body["steps"][6].clone();
    load(&app, &clubs(&[])).await;
    let before = billing().await;
    assert!(!before["evidence"].as_str().unwrap().contains("Frozen"), "{before}");
    load(&app, &clubs(&[("memberships", "ada,active,2020-01-01,50.00", "ada,frozen,2020-01-01,50.00")])).await;
    let after = billing().await;
    assert!(after["evidence"].as_str().unwrap().ends_with("until somebody ends the freeze: Ben Moss."), "{after}");
    assert_eq!(before["in_the_way"], after["in_the_way"]);
}

/// One time a payer or the whole club was with Harbor. All of it in minutes, and nothing overlaps.
struct Stay {
    club: bool,
    rehearsal: bool,
    switched: i64,
    confirmed: Option<i64>,
    returned: Option<i64>,
}

fn expected(stays: &[Stay], at: i64) -> Option<&'static str> {
    let mut real = stays.iter().filter(|s| !s.rehearsal);
    if real.clone().any(|s| s.returned.is_none() && s.confirmed.is_some_and(|c| c <= at)) {
        return None;
    }
    if real.clone().any(|s| s.returned.is_some_and(|r| at <= r) && s.confirmed.is_some_and(|c| c <= at)) {
        return Some("went_back");
    }
    let charged_now = real.clone().any(|s| s.returned.is_none() && s.confirmed.is_some());
    let ran_then = real.any(|s| s.switched <= at && s.returned.is_none_or(|r| at <= r));
    Some(if charged_now || ran_then { "before_harbor" } else { "theirs" })
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_charged_at_a_moment_keeps_what_happened_then(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north: Uuid = start(&boss, "Tidewater North").await.parse().unwrap();
    load(&app, &clubs(&[])).await;
    let (club, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    // The two nights on which the clocks change.
    let nights: [DateTime<Utc>; 2] = ["2025-03-09T04:00:00Z".parse().unwrap(), "2025-11-02T03:00:00Z".parse().unwrap()];
    let mut seed = 20_250_101_u64;
    let mut pick = move |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) % n) as i64
    };
    let mut seen = std::collections::BTreeMap::new();
    let mut owners = std::collections::BTreeMap::new();
    for round in 0..80_usize {
        sqlx::raw_sql("DELETE FROM platform.person_here; DELETE FROM platform.move_turn; UPDATE platform.run_by SET runner = 'there', charge_from = NULL")
            .execute(&pool)
            .await
            .unwrap();
        let night = nights[round % 2];
        let clock = |minute: i64| night + chrono::Duration::minutes(minute);
        let mut after = |n: u64| [0, 1, 30, 200, 900, 2_000][pick(n) as usize];
        let (mut minute, mut stays) = (after(6), Vec::new());
        for n in 0..4_i64 {
            let switched = minute + after(6);
            let confirmed = switched + after(6);
            let returned = confirmed + after(6);
            let (never, last, rehearsal, whole) = (after(4) == 0, after(3) == 0, after(5) == 0, after(2) == 0);
            let stay = Stay { club: whole, rehearsal, switched, confirmed: (!never && !rehearsal).then_some(confirmed), returned: (!last).then_some(returned) };
            let turn = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO platform.move_turn (id, move_id, what, name, rehearsal, state, snapshot_key, started_by, switched_at, off_at, confirmed_at, returned_at)
                 SELECT $1, $2, CASE WHEN $3 THEN 'club' ELSE 'people' END, 'Turn ' || $4, $5, CASE WHEN $8::timestamptz IS NULL THEN 'switched' ELSE 'back' END, 'none', '{}',
                   $6, $7, $7, $8",
            )
            .bind(turn)
            .bind(north)
            .bind(stay.club)
            .bind(n)
            .bind(stay.rehearsal)
            .bind(clock(stay.switched))
            .bind(stay.confirmed.map(clock))
            .bind(stay.returned.map(clock))
            .execute(&pool)
            .await
            .unwrap();
            let from = "SELECT CASE WHEN t.rehearsal THEN NULL ELSE t.confirmed_at END FROM platform.move_turn t WHERE t.id = $1";
            if !stay.club {
                let sql = format!(
                    "INSERT INTO platform.person_here (turn_id, person_id, club_id, since, charge_from, ended_at) SELECT t.id, $2, $3, t.switched_at, ({from}), t.returned_at FROM platform.move_turn t WHERE t.id = $1"
                );
                sqlx::query(sqlx::AssertSqlSafe(sql)).bind(turn).bind(fay).bind(club).execute(&pool).await.unwrap();
            } else if stay.returned.is_none() {
                let sql = format!("UPDATE platform.run_by SET runner = 'here', charge_from = ({from}) WHERE club_id = $2 AND area = 'payments'");
                sqlx::query(sqlx::AssertSqlSafe(sql)).bind(turn).bind(club).execute(&pool).await.unwrap();
            }
            let over = stay.returned.is_none();
            stays.push(stay);
            minute = returned + 1;
            if over {
                break;
            }
        }
        let open = stays.last().filter(|s| s.returned.is_none() && !s.rehearsal);
        let began = open.is_some_and(|s| s.confirmed.is_some());
        assert_eq!(whose(&pool, club, fay).await, (open.is_some(), began, began), "round {round}");
        *owners.entry((open.is_some(), began)).or_insert(0) += 1;
        let turning = stays.iter().flat_map(|s| [Some(s.switched), s.confirmed, s.returned]).flatten();
        for at in turning.flat_map(|m| [m - 61, m - 1, m, m + 1, m + 61]) {
            let said = why_not_at(&pool, club, fay, clock(at)).await;
            assert_eq!(said.as_deref(), expected(&stays, at), "round {round}, minute {at}");
            *seen.entry(said.unwrap_or_else(|| "billed".into())).or_insert(0) += 1;
        }
    }
    assert_eq!(seen.keys().map(String::as_str).collect::<Vec<_>>(), ["before_harbor", "billed", "theirs", "went_back"], "{seen:?}");
    assert_eq!(owners.len(), 3, "never switched or gone back, switched and not confirmed, and confirmed: {owners:?}");
}

/// A class at this moment that this person cancelled too late.
async fn late(pool: &PgPool, club: Uuid, person: Uuid, at: DateTime<Utc>) -> Uuid {
    let (session, booking) = (Uuid::now_v7(), Uuid::now_v7());
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    sqlx::query(
        "INSERT INTO bookings.session (id, activity_id, club_id, starts_at, ends_at, on_date, capacity, state)
         SELECT $1, $2, id, $4, $4 + interval '45 minutes', ($4 AT TIME ZONE time_zone)::date, 10, 'published' FROM platform.club WHERE id = $3",
    )
    .bind(session)
    .bind(id(pool, "class_types", "yoga").await)
    .bind(club)
    .bind(at)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("INSERT INTO bookings.booking (id, session_id, person_id, state, late, penalty, fee_minor, cancelled_at) VALUES ($1, $2, $3, 'cancelled', true, 'fee', 1500, $4)")
        .bind(booking)
        .bind(session)
        .bind(person)
        .bind(at)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    booking
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fee_from_outside_harbors_days_is_billed_by_a_person_once_or_let_go(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &with_classes(&[])).await;
    let (club, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    let account: Uuid =
        sqlx::query_scalar("SELECT id FROM billing.account WHERE club_id = $1 AND person_id = $2").bind(club).bind(fay).fetch_one(&pool).await.unwrap();
    let reason = json!({ "about": "payer", "key": fay, "reason": "Pays at the desk by check." });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
    let moved = turn(&app, &boss, &north, json!({ "what": "people", "who": { "people": [fay] } })).await;
    assert_eq!(moved["state"], "switched", "{moved}");
    stopped(&boss, &north, &moved, 1).await;

    // Harbor began to charge this payer yesterday at noon. The other system may have taken what happened that morning.
    let noon = "SELECT ((now() AT TIME ZONE time_zone)::date - 1 + time '12:00') AT TIME ZONE time_zone FROM platform.club WHERE id = $1";
    let began: DateTime<Utc> = sqlx::query_scalar(noon).bind(club).fetch_one(&pool).await.unwrap();
    let hours = chrono::Duration::hours;
    sqlx::query("UPDATE platform.person_here SET since = $2, charge_from = $2 WHERE person_id = $1").bind(fay).bind(began).execute(&pool).await.unwrap();
    sqlx::query("UPDATE platform.move_turn SET switched_at = $1, off_at = $1, confirmed_at = $1").bind(began).execute(&pool).await.unwrap();
    let (old, older) = (late(&pool, club, fay, began - hours(72)).await, late(&pool, club, fay, began - hours(3)).await);
    let (new, newer) = (late(&pool, club, fay, began + hours(3)).await, late(&pool, club, fay, began + hours(5)).await);
    let fees = async || {
        let body = boss.get(&format!("/v1/billing/accounts/{account}")).await.body;
        let listed = body["booking_fees"].as_array().unwrap_or_else(|| panic!("{body}")).clone();
        let mut out: Vec<(Uuid, String)> =
            listed.iter().map(|f| (f["booking_id"].as_str().unwrap().parse().unwrap(), f["reason"].as_str().unwrap().into())).collect();
        out.sort();
        out
    };
    let are = |ids: &[Uuid], why: &str| ids.iter().map(|i| (*i, why.to_string())).collect::<Vec<_>>();
    let all = |mut a: Vec<(Uuid, String)>, b: Vec<(Uuid, String)>| {
        a.extend(b);
        a.sort();
        a
    };
    let bill = async |booking: Uuid, yes: bool| {
        boss.send("POST", &format!("/v1/bookings/{booking}/bill-fee"), Some(json!({ "not_charged_elsewhere": yes }))).await.status.as_u16()
    };
    let let_go = async |booking: Uuid| {
        let r = boss.send("POST", &format!("/v1/bookings/{booking}/waive-fee"), Some(json!({ "reason": "The current system has it" }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    assert_eq!(fees().await, all(are(&[old, older], "before_harbor"), are(&[new, newer], "not_billed")));
    assert_eq!((bill(old, false).await, bill(new, true).await), (422, 409), "it needs a yes, and the next bill has its own");
    assert_eq!((bill(old, true).await, bill(old, true).await), (201, 409));
    let_go(older).await;

    back(&app, &boss, &north, &moved).await;
    assert_eq!(fees().await, are(&[new, newer], "went_back"));
    assert_eq!((bill(new, true).await, bill(new, true).await), (201, 409));
    let_go(newer).await;

    // Even if Harbor charged this payer for all of those days later, nothing is left to bill.
    sqlx::query("UPDATE platform.person_here SET ended_at = NULL, charge_from = now() - interval '30 days' WHERE person_id = $1")
        .bind(fay)
        .execute(&pool)
        .await
        .unwrap();
    assert!(fees().await.is_empty());
    let lines: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.invoice_line WHERE once_key LIKE 'booking:%'").fetch_one(&pool).await.unwrap();
    assert_eq!(lines, 2);
    // Letting a fee go is all that may be done to a booking there.
    let refused = sqlx::query("UPDATE bookings.booking SET state = 'attended', penalty = NULL, fee_minor = NULL WHERE id = $1").bind(old).execute(&pool).await;
    assert!(refused.is_err());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_who_came_early_is_charged_with_a_card_that_can_be_charged(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let fays = "t3,fay,N,demo,tok_fay,card,true\n";
    // The first card is refused, and the one after it takes its place.
    load(&app, &clubs(&[("payment_methods", fays, "t0,fay,N,demo,4111 1111 1111 1111,card,true\nt3,fay,N,demo,tok_fay,card,true\n")])).await;
    let (club, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    let charged = async || -> Vec<String> {
        let sql = "SELECT m.token_ref FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND a.person_id = $2 AND m.is_default AND m.ended_at IS NULL";
        sqlx::query_scalar(sql).bind(club).bind(fay).fetch_all(&pool).await.unwrap()
    };
    assert_eq!(charged().await, ["tok_fay"]);

    let reason = json!({ "about": "payer", "key": fay, "reason": "Matched by hand." });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
    let moved = turn(&app, &boss, &north, json!({ "what": "people", "who": { "people": [fay] } })).await;
    assert_eq!(moved["state"], "switched", "{moved}");
    let card = id(&pool, "payment_methods", "t3").await;
    let removed = boss.send("POST", &format!("/v1/billing/methods/{card}"), Some(json!({ "action": "remove" }))).await;
    assert_eq!(removed.status, 200, "{}", removed.body);

    // The other system still has the removed card first. While Harbor runs the payments, its files change nothing.
    let two = clubs(&[("payment_methods", fays, "t3,fay,N,demo,tok_fay,card,true\nt4,fay,N,demo,tok_new,card,true\n")]);
    load(&app, &two).await;
    assert_eq!(charged().await, Vec::<String>::new());
    // Once it charges again, the card that is left is the one in use.
    back(&app, &boss, &north, &moved).await;
    load(&app, &two).await;
    assert_eq!(charged().await, ["tok_new"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn giving_a_club_to_another_system_wants_a_sign_in_from_a_moment_ago(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let grace = Browser::staff(&app, "grace@example.com", &[("Administrator", None)]).await;
    let (turns, none) = (format!("/v1/moves/{north}/turns"), Uuid::now_v7());
    let serious = [
        (turns.clone(), json!({ "what": "club" })),
        (turns.clone(), json!({ "what": "people", "who": { "people": [none] } })),
        (format!("{turns}/{none}/back"), json!({ "reason": "The desk cannot work" })),
        (format!("{turns}/{none}/off"), json!({ "payers": 0 })),
        (format!("{turns}/{none}/confirm"), json!({ "payers": 0 })),
    ];
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&pool).await.unwrap();
    for (path, body) in &serious {
        let no = grace.post(path, body.clone()).await;
        assert_eq!((no.status, &no.body["type"]), (StatusCode::FORBIDDEN, &json!("prove_again")), "{path} {body}");
    }
    let rehearsal = grace.post(&turns, json!({ "what": "club", "rehearsal": true })).await;
    assert_ne!(rehearsal.body["type"], "prove_again", "a rehearsal changes nothing for good");
    grace.link("grace@example.com").await;
    for (path, body) in &serious {
        let past = grace.post(path, body.clone()).await;
        assert_ne!(past.status, StatusCode::FORBIDDEN, "{path} {body}: {}", past.body);
    }
}

/// A charge that left Harbor and has no end yet, from before the club followed another system.
async fn on_its_way(pool: &PgPool, club: Uuid, account: Uuid, how: &str, state: &str) -> Uuid {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("ALTER TABLE billing.payment DISABLE TRIGGER may_charge").execute(&mut *tx).await.unwrap();
    let id = sqlx::query_scalar(
        "INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, currency, state, cause, actor)
         VALUES (gen_random_uuid(), $1, $2, $3, 100, 'USD', $4, 'staff', '{}') RETURNING id",
    )
    .bind(club)
    .bind(account)
    .bind(how)
    .bind(state)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query("ALTER TABLE billing.payment ENABLE TRIGGER may_charge").execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    id
}

/// Fay is run by Harbor, and nobody else at that club is. Fay's membership is shared after that.
async fn fay_first(app: &App, boss: &Client, pool: &PgPool, company: Option<Uuid>) -> (String, Uuid, Uuid) {
    let north = start(boss, "Tidewater North").await;
    load(app, &clubs(&[])).await;
    let fay = id(pool, "people", "fay").await;
    let reason = json!({ "about": "payer", "key": fay, "reason": "Pays at the desk by check." });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
    let moved = turn(app, boss, &north, json!({ "what": "people", "who": { "people": [fay] } })).await;
    assert_eq!((&moved["state"], &moved["people"]), (&json!("switched"), &json!(1)));
    let membership = shared_anyway(pool, company).await;
    let payer: Uuid = sqlx::query_scalar("SELECT account_id FROM billing.split WHERE membership_id = $1").bind(membership).fetch_one(pool).await.unwrap();
    (format!("/v1/moves/{north}/turns/{}", moved["id"].as_str().unwrap()), membership, payer)
}

async fn some_members_wait_for(pool: PgPool, name: &str, of_a_company: bool, how: &str, state: &str) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let company = if of_a_company { Some(company(&pool, name).await) } else { None };
    let (path, membership, payer) = fay_first(&app, &boss, &pool, company).await;
    let n = id(&pool, "clubs", "N").await;
    let ada: Uuid = sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1 AND club_id = $2")
        .bind(id(&pool, "people", "ada").await)
        .bind(n)
        .fetch_one(&pool)
        .await
        .unwrap();
    on_its_way(&pool, n, ada, "card", "unknown").await;
    let payment = on_its_way(&pool, n, payer, how, state).await;
    let back = async || {
        let mark = boss.get(&format!("{path}/shares")).await.body["mark"].clone();
        boss.send("POST", &format!("{path}/back"), Some(json!({ "reason": "The desk is not ready", "shares": mark }))).await
    };
    let says = format!("Payments are still on their way for {name}. ");
    let refused = back().await;
    assert_eq!(refused.status, 409);
    assert!(refused.body["detail"].as_str().unwrap().starts_with(&says), "{}", refused.body);
    // Whoever stopped paying may still have a charge out from before.
    sqlx::query("UPDATE billing.split SET ends_on = platform.today(NULL) - 1 WHERE membership_id = $1").bind(membership).execute(&pool).await.unwrap();
    let refused = back().await;
    assert_eq!(refused.status, 409);
    assert!(refused.body["detail"].as_str().unwrap().starts_with(&says), "{}", refused.body);
    sqlx::query("UPDATE billing.payment SET state = 'declined' WHERE id = $1").bind(payment).execute(&pool).await.unwrap();
    let gone = back().await;
    assert_eq!(gone.status, 202, "a charge of somebody who pays nothing for Fay holds up nobody: {}", gone.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn some_members_go_back_only_when_the_card_of_their_company_has_an_answer(pool: PgPool) {
    some_members_wait_for(pool, "Tidewater Foods", true, "card", "unknown").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn some_members_go_back_only_when_the_bank_debit_of_their_company_is_settled(pool: PgPool) {
    some_members_wait_for(pool, "Tidewater Foods", true, "bank", "pending").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn some_members_go_back_only_when_a_parent_outside_the_group_has_no_open_charge(pool: PgPool) {
    some_members_wait_for(pool, "Cy Moss", false, "card", "sent").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_charged_by_harbor_while_the_other_system_charges_whoever_else_pays(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (path, membership, _) = fay_first(&app, &boss, &pool, None).await;
    let refused = boss.send("POST", &format!("{path}/confirm"), Some(json!({ "payers": 1, "settled": "Report 13" }))).await;
    assert_eq!(refused.status, 409);
    assert!(
        refused.body["detail"].as_str().unwrap().starts_with("Cy Moss pays for these people and is still charged by the current system."),
        "{}",
        refused.body
    );
    sqlx::query("UPDATE billing.split SET ends_on = platform.today(NULL) - 1 WHERE membership_id = $1").bind(membership).execute(&pool).await.unwrap();
    let past = boss.send("POST", &format!("{path}/confirm"), Some(json!({ "payers": 1, "settled": "Report 13" }))).await;
    assert!(!past.body["detail"].as_str().unwrap_or_default().contains("Cy Moss"), "{}", past.body);
}

/// Says that Harbor bills whatever fell due, and that the other system charges these payers no more.
async fn here_from_now_on(boss: &Client, north: &str, turn: &Value) {
    let path = format!("/v1/moves/{north}/turns/{}", turn["id"].as_str().unwrap());
    let due = boss.get(&format!("{path}/unbilled")).await.body;
    let ids: Vec<_> = due.as_array().unwrap().iter().map(|d| d["membership_id"].clone()).collect();
    if !ids.is_empty() {
        let ours = json!({ "memberships": ids, "through": null, "reason": "Report 12 has none of them" });
        assert_eq!(boss.send("PUT", &format!("{path}/unbilled"), Some(ours)).await.status, 200);
    }
    settle_who_pays(boss, north).await;
    let payers = boss.get(&format!("{path}/payers")).await.body.as_array().unwrap().len();
    let done = let_charge(boss, &path, payers as i64).await;
    assert_eq!(done.status, 200, "{}", done.body);
}

/// Harbor charges Fay, whose 80.00 for this month nobody has billed. The other system charges everybody else.
async fn only_fay_is_here(app: &App, boss: &Client, pool: &PgPool) -> String {
    let north = start(boss, "Tidewater North").await;
    load(app, &export("fay", month(0), "80.00")).await;
    let (n, fay) = (id(pool, "clubs", "N").await, id(pool, "people", "fay").await);
    let on = json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } });
    assert_eq!(boss.send("POST", &format!("/v1/clubs/{n}/billing"), Some(on)).await.status, 200);
    comes(app, boss, &north, fay, &[]).await;
    assert!(may_charge(pool, n, fay).await);
    north
}

async fn comes(app: &App, boss: &Client, north: &str, person: Uuid, stay: &[Uuid]) {
    let reason = json!({ "about": "payer", "key": person, "reason": "Pays at the desk by check." });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
    let moved = turn(app, boss, north, json!({ "what": "people", "who": { "people": [person], "leave_out": stay } })).await;
    assert_eq!((&moved["state"], &moved["people"]), (&json!("switched"), &json!(1)), "{moved}");
    here_from_now_on(boss, north, &moved).await;
}

/// An agreement by which the company pays half for Fay.
async fn half_for_fay(pool: &PgPool, company: Uuid) -> Uuid {
    sqlx::query("INSERT INTO people.company_employee (id, company_id, person_id, name) VALUES (gen_random_uuid(), $1, $2, 'Fay Lund')")
        .bind(company)
        .bind(id(pool, "people", "fay").await)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query_scalar(
        "INSERT INTO people.company_agreement (id, company_id, name, who_qualifies, basis_points, starts_on) VALUES (gen_random_uuid(), $1, 'Half', 'Staff', 5000, '2020-01-01') RETURNING id",
    )
    .bind(company)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_becomes_a_payer_here_while_the_other_system_charges_them(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    only_fay_is_here(&app, &boss, &pool).await;
    let (n, m4, fay, cy) =
        (id(&pool, "clubs", "N").await, id(&pool, "memberships", "m4").await, id(&pool, "people", "fay").await, id(&pool, "people", "cy").await);
    let foods = company(&pool, "Tidewater Foods").await;
    let half = half_for_fay(&pool, foods).await;
    let said = async |path: &str, body: Value| {
        let r = Client { app: app.clone(), headers: boss.headers.clone() }.with("if-match", "\"1\"").send("POST", path, Some(body)).await;
        assert_eq!(r.status, 409, "{path}: {}", r.body);
        r.body["detail"].as_str().unwrap().to_string()
    };
    let a_person = "Cy Moss pays for this and is still charged by the current system. Bring Cy Moss to Harbor first. Until then Fay Lund pays.";
    let a_company = "Tidewater Foods pays for this and is still charged by the current system. A company comes to Harbor only with the whole club, so do this when the club has moved. Until then Fay Lund pays.";

    let part = json!({ "membership_id": m4, "person_id": cy, "share_ppm": 330_000, "starts_on": day() });
    assert_eq!(said("/v1/billing/splits", part).await, a_person);
    let part = json!({ "membership_id": m4, "company_id": foods, "amount_minor": 1_333, "starts_on": day() });
    assert_eq!(said("/v1/billing/splits", part).await, a_company);
    let (changes, later) = (format!("/v1/memberships/{m4}/changes"), day() + chrono::Days::new(40));
    // One that is planned is refused today, not on the day it would begin.
    for on in [day(), later] {
        assert_eq!(said(&changes, json!({ "kind": "start_share", "agreement_id": half, "on": on, "reason": "Works there" })).await, a_company);
        assert_eq!(said(&changes, json!({ "kind": "change_payer", "payer_id": cy, "on": on, "reason": "Asked for it" })).await, a_person);
        let given = json!({ "kind": "transfer_person", "person_id": cy, "payer_id": null, "on": on, "reason": "Asked for it" });
        assert_eq!(said(&changes, given).await, a_person);
    }
    let solo = id(&pool, "plans", "solo").await;
    let desk = Club { app: app.clone(), pool: pool.clone(), desk: Client::new(&app) };
    desk.price(&solo.to_string(), &[], 8_000, -30).await;
    let sale = json!({ "plan_id": solo, "club_id": n, "holder_id": fay, "payer_id": fay, "price_minor": 5_000, "price_reason": "staff_override", "agreement_id": half, "reason": "Asked at the desk" });
    assert_eq!(said("/v1/memberships", sale).await, a_company);

    let made: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM billing.split) + (SELECT count(*) FROM memberships.membership_share) + (SELECT count(*) FROM memberships.membership_change)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(made, 0);
    let run = bill_month(&app, n, month(0)).await;
    assert_eq!(bills(&pool).await, [("Fay".to_string(), "invoice".to_string(), 8_000, 0)]);
    left_alone(&pool, vec![run]).await;
}

/// A month waits for somebody the other system still charges. The check names them, and once Harbor charges them
/// the month is billed one time.
async fn waits_for(pool: PgPool, name: &str, of_a_company: bool, by_agreement: bool, parts: [(&str, i64); 2]) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = only_fay_is_here(&app, &boss, &pool).await;
    let (n, m4, cy) = (id(&pool, "clubs", "N").await, id(&pool, "memberships", "m4").await, id(&pool, "people", "cy").await);
    let company = if of_a_company { Some(company(&pool, name).await) } else { None };
    if by_agreement {
        let half = half_for_fay(&pool, company.unwrap()).await;
        // It came with the files, so nobody was asked who charges the company.
        sqlx::query(
            "INSERT INTO memberships.membership_share (membership_id, agreement_id, company_id, basis_points, starts_on) VALUES ($1, $2, $3, 5000, $4)",
        )
        .bind(m4)
        .bind(half)
        .bind(company)
        .bind(month(0))
        .execute(&pool)
        .await
        .unwrap();
    } else {
        shared_anyway(&pool, company).await;
    }

    let held = bill_month(&app, n, month(0)).await;
    assert_eq!(bills(&pool).await, []);
    let check = boss.get(&format!("/v1/billing/runs/{held}/check")).await.body;
    let days = (month(1) - month(0)).num_days();
    assert_eq!(check["listed"].as_array().unwrap().len(), 1, "{check}");
    let row = &check["listed"][0];
    assert_eq!((&row["payer"], &row["reason"], &row["days"], &row["amount_minor"]), (&json!("Fay Lund"), &json!("not_billed"), &json!(days), &json!(8_000)));
    let person = if company.is_some() { None } else { Some(cy) };
    assert_eq!(row["in_the_way"], json!([{ "person_id": person, "company_id": company, "name": name, "reason": "other_system" }]));
    let note = row["note"].as_str().unwrap();
    assert!(note.starts_with(&format!("{name} pays for this and is still charged by the current system. ")), "{note}");
    let notes: Vec<(String, String)> = sqlx::query_as(
        "SELECT coalesce(p.first_name || ' ' || p.last_name, c.name), i.note FROM billing.run_item i JOIN billing.account a ON a.id = i.account_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id WHERE i.run_id = $1 AND i.state = 'held'",
    )
    .bind(held)
    .fetch_all(&pool)
    .await
    .unwrap();
    let note = |who: &str| notes.iter().find(|n| n.0 == who).map(|n| n.1.as_str());
    assert_eq!(note("Fay Lund"), Some("Harbor may not charge somebody else who pays a part of this yet. The check names them."));
    assert_eq!((note(name), notes.len()), (Some("Harbor does not charge this payer yet."), 2));

    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    assert_eq!(switched["state"], "switched", "{switched}");
    here_from_now_on(&boss, &north, &switched).await;
    let runs = vec![bill_month(&app, n, month(0)).await, bill_month(&app, n, month(0)).await];
    let mut billed: Vec<_> = bills(&pool).await.into_iter().map(|(who, _, total, _)| (who, total)).collect();
    billed.sort();
    assert_eq!(billed, parts.map(|(who, total)| (who.to_string(), total)), "once, although the month was run three times");
    let taken: i64 =
        sqlx::query_scalar("SELECT coalesce(sum(taken_minor), 0)::bigint FROM billing.payment WHERE state = 'paid'").fetch_one(&pool).await.unwrap();
    let by_invoice: i64 = parts.iter().filter(|(who, _)| *who == name).map(|p| p.1).sum();
    assert_eq!(taken, 8_000 - by_invoice, "a company gets a bill to pay itself");
    left_alone(&pool, runs).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_waits_for_a_parent_who_comes_with_the_club_and_is_billed_once(pool: PgPool) {
    waits_for(pool, "Cy Moss", false, false, [("Cy", 2_640), ("Fay", 5_360)]).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_waits_for_a_company_that_comes_with_the_club_and_is_billed_once(pool: PgPool) {
    waits_for(pool, "Tidewater Foods", true, false, [("Fay", 6_667), ("Tidewater Foods", 1_333)]).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_waits_for_an_agreement_whose_company_comes_with_the_club_and_is_billed_once(pool: PgPool) {
    waits_for(pool, "Tidewater Foods", true, true, [("Fay", 4_000), ("Tidewater Foods", 4_000)]).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_whose_company_pays_everything_moves_only_with_the_club(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let (n, fay, solo) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await, id(&pool, "plans", "solo").await);
    pays_instead(&pool, n, fay, Some(company(&pool, "Tidewater Foods").await)).await;
    let on_plan = boss.send("POST", &format!("/v1/moves/{north}/people"), Some(json!({ "plans": [solo] }))).await.body;
    assert!(on_plan.as_array().unwrap().iter().any(|p| p["name"] == "Fay Lund"), "{on_plan}");
    settle_who_pays(&boss, &north).await;
    let refused = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "people", "who": { "people": [fay] } }))).await;
    assert_eq!(refused.status, 409);
    assert!(refused.body["detail"].as_str().unwrap().starts_with("Tidewater Foods pays for these people too, and a company"), "{}", refused.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_who_came_early_is_listed_again_for_a_member_who_comes_later(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let cy = id(&pool, "people", "cy").await;
    let (ada, ben) = (id(&pool, "people", "ada").await, id(&pool, "people", "ben").await);
    turn(&app, &boss, &north, json!({ "what": "people", "who": { "people": [cy], "leave_out": [ada, ben] } })).await;
    share_with(&boss, &pool, None).await;
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    let list = boss.get(&format!("/v1/moves/{north}/turns/{}/payers", switched["id"].as_str().unwrap())).await.body;
    let plans: Vec<_> = list.as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap(), p["plans"].as_str().unwrap())).collect();
    assert_eq!(plans, [("Fay Lund", "Solo"), ("Ada Moss", "Solo"), ("Cy Moss", "a part of Solo")]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_delivers_and_reads_and_decides_nothing(pool: PgPool) {
    let app = app(pool.clone());
    let key = common::with_key(&app, ALL).await.with("idempotency-key", A_NEW_KEY);
    let north = start(&key, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let (none, of) = (Uuid::now_v7(), format!("/v1/moves/{north}"));
    let why = json!({ "reason": "This is only a test club." });
    for (method, path, body) in [
        ("POST", format!("{of}/turns"), json!({ "what": "club" })),
        ("POST", format!("{of}/turns"), json!({ "what": "club", "rehearsal": true })),
        ("POST", format!("{of}/turns"), json!({ "what": "classes", "activities": [none] })),
        ("POST", format!("{of}/turns/{none}/stop"), json!({})),
        ("POST", format!("{of}/turns/{none}/back"), why.clone()),
        ("POST", format!("{of}/turns/{none}/off"), json!({ "payers": 0 })),
        ("POST", format!("{of}/turns/{none}/confirm"), json!({ "payers": 0 })),
        ("PUT", format!("{of}/turns/{none}/unbilled"), json!({ "memberships": [none], "through": null, "reason": "Report 12" })),
        ("PUT", format!("{of}/gates/billing/pass"), why.clone()),
        ("POST", format!("{of}/close"), why.clone()),
        ("POST", format!("{of}/drop"), why.clone()),
        ("POST", format!("/v1/imports/{none}/nobody-shares"), json!({ "name": "Rosa Hale" })),
        ("POST", format!("/v1/imports/{none}/never-billed"), json!({ "name": "Rosa Hale", "memberships": ["m1"] })),
        ("POST", format!("/v1/imports/{none}/balances/{none}"), json!({ "decision": "left_out", "reason": "Paid at the desk" })),
        ("POST", "/v1/feeds/old/key".into(), json!({})),
        ("POST", format!("{of}/who-pays"), json!({ "keys": ["x"], "reason": "They changed it here" })),
        ("POST", format!("{of}/reasons"), json!({ "about": "payer", "key": none, "reason": "Pays by check" })),
        ("POST", format!("{of}/parts/{none}/bill"), json!({ "not_billed_elsewhere": true })),
        ("POST", format!("{of}/parts/{none}/waive"), why),
    ] {
        let no = key.send(method, &path, Some(body.clone())).await;
        assert_eq!(no.status, StatusCode::FORBIDDEN, "{method} {path} {body}: {}", no.body);
        assert_ne!(no.body["type"], "prove_again", "{path}");
    }
    let turns: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.move_turn").fetch_one(&pool).await.unwrap();
    assert_eq!(turns, 0);
    assert_eq!(key.get(&of).await.status, 200);
    assert_eq!(key.get(&format!("{of}/payers")).await.status, 200);
}

async fn account_of(pool: &PgPool, person: Uuid, club: Uuid) -> Uuid {
    sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1 AND club_id = $2").bind(person).bind(club).fetch_one(pool).await.unwrap()
}

/// What payers owe on bills of Harbor who do not go back themselves.
async fn owed(boss: &Client, path: &str) -> Vec<Value> {
    let all = boss.get(&format!("{path}/changes")).await.body;
    all.as_array().unwrap().iter().filter(|c| c["file"] == "debts").cloned().collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_company_owes_is_collected_by_one_system_that_a_person_names(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path, membership) = shared_month(&app, &boss, &pool).await;
    let due = boss.get(&format!("{path}/unbilled")).await.body[0].clone();
    let fay = due["parts"].as_array().unwrap().iter().find(|p| p["payer"] == "Fay Lund").unwrap()["id"].clone();
    let said = json!({ "memberships": [membership], "through": due["to"], "only": [fay], "reason": "Report 12 has Fay only" });
    assert_eq!(boss.send("PUT", &format!("{path}/unbilled"), Some(said)).await.status, 200);
    assert_eq!(let_charge(&boss, &path, 4).await.status, 200);
    let parts = boss.get(&format!("/v1/moves/{north}/parts")).await.body;
    for p in parts.as_array().unwrap() {
        let bill = format!("/v1/moves/{north}/parts/{}/bill", p["id"].as_str().unwrap());
        assert_eq!(boss.send("POST", &bill, Some(json!({ "not_billed_elsewhere": true }))).await.status, 201);
    }
    let mark = boss.get(&format!("{path}/shares")).await.body["mark"].clone();
    let asked = boss.send("POST", &format!("{path}/back"), Some(json!({ "reason": "The doors do not open", "shares": mark }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    crate::common::program(&app).await.run(Job::Turn(path.rsplit('/').next().unwrap().parse().unwrap()), None).await.unwrap();

    let list = owed(&boss, &path).await;
    assert_eq!(list.len(), 1, "what Cy owes is part of the balance that goes along: {list:?}");
    let debt = &list[0];
    assert_eq!((&debt["state"], &debt["after"]["payer"], &debt["after"]["amount"]), (&json!("open"), &json!("Tidewater Foods"), &json!(1_333)));
    let open = async || {
        let sql = "SELECT open_minor FROM billing.invoice_standing WHERE id = $1";
        sqlx::query_scalar::<_, i64>(sql).bind(debt["harbor_id"].as_str().unwrap().parse::<Uuid>().unwrap()).fetch_one(&pool).await.unwrap()
    };
    let to_type_in = async || String::from_utf8(boss.get(&format!("{path}/changes.csv")).await.bytes).unwrap().contains("Tidewater Foods");
    assert_eq!((open().await, to_type_in().await), (1_333, false), "nobody has decided yet");

    let key = common::with_key(&app, ALL).await.with("idempotency-key", A_NEW_KEY);
    assert_eq!(deal(&key, &north, debt, json!({ "state": "theirs" })).await.status, StatusCode::FORBIDDEN);
    assert_eq!(deal(&boss, &north, debt, json!({ "state": "entered" })).await.status, 422);
    let stays = deal(&boss, &north, debt, json!({ "state": "harbor" })).await;
    assert_eq!((stays.status.as_u16(), open().await, to_type_in().await), (200, 1_333, false), "{}", stays.body);
    let given = deal(&boss, &north, &stays.body, json!({ "state": "theirs" })).await;
    assert_eq!((given.status.as_u16(), open().await, to_type_in().await), (200, 0, true), "{}", given.body);
    for state in ["theirs", "harbor", "open"] {
        assert_eq!(deal(&boss, &north, &given.body, json!({ "state": state })).await.status, 409, "it is given away once");
    }
    let notes: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.invoice WHERE kind = 'credit_note'").fetch_one(&pool).await.unwrap();
    assert_eq!(notes, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_parent_outside_the_group_owes_is_on_the_list_for_going_back(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (path, _, cy) = fay_first(&app, &boss, &pool, None).await;
    let north = path.split('/').nth(3).unwrap().to_string();
    let ada = account_of(&pool, id(&pool, "people", "ada").await, id(&pool, "clubs", "N").await).await;
    for (account, amount) in [(cy, 1_500), (ada, 900)] {
        let bill = json!({ "account_id": account, "lines": [{ "description": "Swim cap", "amount_minor": amount }] });
        let made = boss.send("POST", "/v1/invoices", Some(bill)).await;
        assert_eq!(made.status, 201, "{}", made.body);
    }
    let mark = boss.get(&format!("{path}/shares")).await.body["mark"].clone();
    let asked = boss.send("POST", &format!("{path}/back"), Some(json!({ "reason": "The desk is not ready", "shares": mark }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    crate::common::program(&app).await.run(Job::Turn(path.rsplit('/').next().unwrap().parse().unwrap()), None).await.unwrap();
    let list = owed(&boss, &path).await;
    let rows: Vec<_> = list.iter().map(|c| (c["after"]["payer"].as_str().unwrap(), c["after"]["amount"].as_i64().unwrap())).collect();
    assert_eq!(rows, [("Cy Moss", 1_500)], "Ada pays nothing for Fay");

    // Some of it is paid at the desk before anybody decides.
    let invoice: Uuid = list[0]["harbor_id"].as_str().unwrap().parse().unwrap();
    sqlx::query("INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind) VALUES (gen_random_uuid(), $1, 500, 'payment')")
        .bind(invoice)
        .execute(&pool)
        .await
        .unwrap();
    let refused = deal(&boss, &north, &list[0], json!({ "state": "theirs" })).await;
    assert_eq!(refused.status, 409);
    assert!(refused.body["detail"].as_str().unwrap().contains("10.00 USD is left"), "{}", refused.body);
    assert_eq!(deal(&boss, &north, &list[0], json!({ "state": "harbor" })).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_of_somebody_who_goes_back_is_named_although_another_pays_now(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let (n, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    let reason = json!({ "about": "payer", "key": fay, "reason": "Pays at the desk by check." });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
    let moved = turn(&app, &boss, &north, json!({ "what": "people", "who": { "people": [fay] } })).await;
    let path = format!("/v1/moves/{north}/turns/{}", moved["id"].as_str().unwrap());
    stopped(&boss, &north, &moved, 1).await;
    bill_month(&app, n, month(1)).await;
    let billed = async || {
        let all = boss.get(&format!("{path}/billed")).await.body;
        all.as_array().unwrap().iter().map(|b| (b["payer"].as_str().unwrap().to_string(), b["amount_minor"].as_i64().unwrap())).collect::<Vec<_>>()
    };
    assert_eq!(billed().await, [("Fay Lund".to_string(), 8_000)]);
    pays_instead(&pool, n, fay, Some(company(&pool, "Tidewater Foods").await)).await;
    assert_eq!(billed().await, [("Fay Lund".to_string(), 8_000)]);
}

/// A bank can still take a debit of the other system back, so whoever pays that way is billed once somebody says that it has ended.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_billed_while_their_last_payment_there_is_open(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let ends = (month(0) - chrono::Days::new(1)).to_string();
    let files = clubs(&[("payment_methods", "tok_fay,card", "tok_fay,bank"), ("memberships", "2020-01-31", &ends)]);
    load(&app, &files).await;
    pass(&boss, &north).await;
    let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    let (club, ada, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "ada").await, id(&pool, "people", "fay").await);
    let path = format!("/v1/moves/{north}/turns/{}", switched["id"].as_str().unwrap());
    let states = async || {
        let list = boss.get(&format!("{path}/payers")).await.body;
        let of = |p: &Value| (p["name"].as_str().unwrap().to_string(), p["last_charge"].as_str().unwrap().to_string());
        list.as_array().unwrap().iter().map(of).collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!((states().await["Ada Moss"].as_str(), states().await["Fay Lund"].as_str()), ("not_asked", "not_said"));

    let due = boss.get(&format!("{path}/unbilled")).await.body;
    let ids: Vec<_> = due.as_array().unwrap().iter().map(|d| d["membership_id"].clone()).collect();
    let ours = json!({ "memberships": ids, "through": null, "reason": "Report 12 has none of them" });
    assert_eq!(boss.send("PUT", &format!("{path}/unbilled"), Some(ours)).await.status, 200);
    let yes = let_charge_with(&boss, &path, json!({ "payers": 2 })).await;
    assert_eq!(yes.status, 200, "{}", yes.body);
    assert!(may_charge(&pool, club, ada).await && !may_charge(&pool, club, fay).await, "the others do not wait for Fay");
    assert_eq!(states().await["Fay Lund"], "open");
    let held = async || {
        let list = boss.get(&format!("{path}/payers")).await.body;
        let rows = list.as_array().unwrap().iter().filter(|p| p["held"] == true);
        rows.map(|p| (p["name"].as_str().unwrap().to_string(), p["held_minor"].as_i64().unwrap())).collect::<Vec<_>>()
    };
    let waiting = held().await;
    assert!(waiting.len() == 1 && waiting[0].0 == "Fay Lund" && waiting[0].1 > 0, "nobody is forgotten: {waiting:?}");
    let needs = async || {
        boss.get("/v1/overview").await.body["attention"]
            .as_array()
            .unwrap()
            .contains(&json!({ "code": "not_billed_yet", "list": "people", "filters": ["billing:any:waits"], "filter": "billing:any:waits", "count": 1 }))
    };
    assert!(needs().await);
    assert_eq!(boss.get("/v1/people?standing=not_billed_yet").await.body["count"], 1);
    assert_eq!(boss.get("/v1/people/page?where=billing:any:waits").await.body["rows"].as_array().unwrap().len(), 1);
    let flags = boss.get(&format!("/v1/people/{fay}")).await.body["flags"].clone();
    assert!(flags.as_array().unwrap().iter().any(|f| f["code"] == "not_billed_yet"), "{flags}");
    bill_month(&app, club, month(0)).await;
    let billed = async || bills(&pool).await.into_iter().map(|b| b.0).collect::<Vec<_>>();
    assert!(!billed().await.contains(&"Fay".to_string()));

    let say = async |body: Value| boss.send("PUT", &format!("{path}/last-charges"), Some(body)).await;
    let everybody = json!({ "payers": [fay], "settled": true, "reason": "Report 13" });
    let key = common::with_key(&app, ALL).await;
    assert_eq!(key.send("PUT", &format!("{path}/last-charges"), Some(everybody.clone())).await.status, 403, "a person says it");
    let long_ago = "UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'";
    sqlx::query(long_ago).execute(&pool).await.unwrap();
    assert_eq!(say(everybody).await.body["type"], "prove_again");
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&pool).await.unwrap();
    let tomorrow = day() + chrono::Days::new(1);
    assert_eq!(say(json!({ "payers": [fay], "settled": true, "reason": " " })).await.status, 422);
    assert_eq!(say(json!({ "payers": [fay], "settled": true, "until": tomorrow, "reason": "x" })).await.status, 422);
    assert_eq!(say(json!({ "payers": [Uuid::now_v7()], "settled": true, "reason": "x" })).await.status, 422);
    let dated = say(json!({ "payers": [fay], "settled": false, "until": tomorrow, "reason": "Collected on Friday" })).await;
    assert_eq!(dated.status, 200, "{}", dated.body);
    assert!(!may_charge(&pool, club, fay).await);
    // The day has passed. Nobody has to come back for it.
    sqlx::query("UPDATE platform.last_charge SET until = platform.today(NULL) - 2 WHERE ended_at IS NULL").execute(&pool).await.unwrap();
    assert!(may_charge(&pool, club, fay).await);
    assert_eq!(say(json!({ "payers": [fay], "settled": false, "reason": "The bank sent it back" })).await.status, 200);
    assert!(!may_charge(&pool, club, fay).await);

    assert_eq!(say(json!({ "payers": [fay], "settled": true, "reason": "Paid at the desk there" })).await.status, 200);
    assert!(may_charge(&pool, club, fay).await);
    assert!(held().await.is_empty() && !needs().await);
    bill_month(&app, club, month(0)).await;
    assert_eq!(billed().await.iter().filter(|n| *n == "Fay").count(), 1);
    let said: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action IN ('last_charge.settled', 'last_charge.open') AND person_id = $1")
            .bind(fay)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(said, 3);
}

/// Somebody found this month's bill in the other system after all, so Harbor's first one is for the next.
async fn this_month_was_billed_there(boss: &Client, path: &str, membership: Uuid) {
    let theirs = json!({ "memberships": [membership], "through": month(1) - chrono::Days::new(1), "reason": "Report 13 has it" });
    let said = boss.send("PUT", &format!("{path}/unbilled"), Some(theirs)).await;
    assert_eq!(said.status, 200, "{}", said.body);
}

/// The same file with another price for m4.
fn priced(minor: &str) -> Folder {
    export("fay", month(0), minor)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_that_changed_there_since_stops_the_first_charge_until_it_is_right_here(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    load(&app, &priced("95.00")).await;
    let no = not_confirmed(&boss, &path, 2).await;
    assert!(no.contains("Solo of Fay Lund (m4): the import says Fay Lund 95.00, and Harbor has Fay Lund 80.00 USD."), "{no}");
    let open = who_pays(&boss, &north).await;
    assert_eq!((open.len(), &open[0]["says"], &open[0]["import_minor"], &open[0]["harbor_minor"]), (1, &json!(["price"]), &json!(9_500), &json!(8_000)));

    let m4 = id(&pool, "memberships", "m4").await;
    let price = json!({ "kind": "price", "price_minor": 9_500, "price_reason": "staff_override", "reason": "As in the other system", "on": month(1) });
    alter(&pool, &boss, m4, price).await;
    // No price begins before today, so days that Harbor still has to bill at the old one stay a question.
    assert!(not_confirmed(&boss, &path, 2).await.contains("Harbor has Fay Lund 80.00 USD"));
    assert_eq!(who_pays(&boss, &north).await[0]["from"], json!(month(0)));

    this_month_was_billed_there(&boss, &path, m4).await;
    assert_eq!(who_pays(&boss, &north).await, Vec::<Value>::new());
    let yes = let_charge(&boss, &path, 2).await;
    assert_eq!(yes.status, 200, "{}", yes.body);
    bill_month(&app, id(&pool, "clubs", "N").await, month(1)).await;
    assert_eq!(bills(&pool).await, [("Fay".to_string(), "invoice".to_string(), 9_500, 0)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_payer_and_another_price_are_one_question_with_each_sides_own_amounts(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    let mut files = priced("100.00");
    files.insert("membership_payers.csv".into(), format!("id,membership_id,person_id,company_id,pays,amount,currency,percent\n{HALF_BY_CY}").into_bytes());
    load(&app, &files).await;
    let open = who_pays(&boss, &north).await;
    assert_eq!((open.len(), &open[0]["says"]), (1, &json!(["price", "payer"])), "{open:?}");
    assert_eq!(open[0]["import"], json!([{ "payer": "Cy Moss", "amount_minor": 5_000 }, { "payer": "Fay Lund", "amount_minor": 5_000 }]));
    assert_eq!(open[0]["harbor"], json!([{ "payer": "Fay Lund", "amount_minor": 8_000 }]));

    // The same answer does not count for another price.
    harbor_is_right(&boss, &north, &open[0]).await;
    let mut files = priced("110.00");
    files.insert("membership_payers.csv".into(), format!("id,membership_id,person_id,company_id,pays,amount,currency,percent\n{HALF_BY_CY}").into_bytes());
    load(&app, &files).await;
    assert!(who_pays(&boss, &north).await[0]["reason"].is_null());
    assert!(not_confirmed(&boss, &path, 2).await.contains("the import says Cy Moss 55.00 and Fay Lund 55.00"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rows_with_one_cause_are_answered_together_and_each_is_kept_by_itself(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    let text = |f: &Folder| String::from_utf8(f["memberships.csv"].clone()).unwrap();
    let mut files = priced("95.00");
    files.insert("memberships.csv".into(), text(&files).replace(",50.00,", ",55.00,").into_bytes());
    let gone = text(&files).lines().filter(|l| !l.starts_with("m1,")).map(|l| format!("{l}\n")).collect::<String>();
    files.insert("memberships.csv".into(), gone.into_bytes());
    let covers = String::from_utf8(files["membership_people.csv"].clone()).unwrap();
    files.insert("membership_people.csv".into(), covers.lines().filter(|l| !l.contains(",m1,")).map(|l| format!("{l}\n")).collect::<String>().into_bytes());
    load(&app, &files).await;
    let open = who_pays(&boss, &north).await;
    let of = |says: &str| open.iter().filter(|a| a["says"] == json!([says])).map(|a| a["key"].clone()).collect::<Vec<_>>();
    let (prices, missing) = (of("price"), of("missing"));
    assert_eq!((open.len(), prices.len(), missing.len()), (3, 2, 1), "{open:?}");
    let say =
        async |keys: Vec<Value>, reason: &str| boss.send("POST", &format!("/v1/moves/{north}/who-pays"), Some(json!({ "keys": keys, "reason": reason }))).await;
    assert_eq!(say(vec![], "Agreed at the desk").await.status, 422);
    assert_eq!(say(prices.clone(), " ").await.status, 422);
    assert_eq!(say([prices.clone(), missing.clone()].concat(), "Agreed at the desk").await.status, 422, "two causes");
    assert_eq!(say(vec![prices[0].clone(), json!("gone since")], "Agreed at the desk").await.status, 409);
    let kept = async || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.move_reason WHERE about = 'who_pays' AND ended_at IS NULL").fetch_one(&pool).await.unwrap()
    };
    assert_eq!(kept().await, 0, "nothing is kept in part");
    let said = say(prices, "Agreed at the desk").await;
    assert_eq!((said.status.as_u16(), kept().await), (200, 2), "{}", said.body);
    let told: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'move.said_harbor_is_right' AND after ->> 'cause' = 'price'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(told, 2);
    let counted: Vec<Option<i64>> = sqlx::query_scalar(
        "SELECT (after ->> 'count')::bigint FROM platform.audit_log WHERE action = 'move.said_harbor_is_right'
         AND after ->> 'part_of' = (SELECT min(after ->> 'part_of') FROM platform.audit_log WHERE action = 'move.said_harbor_is_right') ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(counted, [Some(2), None], "one line stands for what was answered together");
    assert!(not_confirmed(&boss, &path, 2).await.contains("the import does not have it"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_has_ended_here_is_no_question_and_the_list_names_its_import(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    let last = load(&app, &priced("95.00")).await;
    let list = async || boss.get(&format!("/v1/moves/{north}/who-pays")).await.body;
    let before = list().await;
    assert_eq!((&before["compared_with"]["id"], &before["newer"]), (&json!(last.id), &json!([])), "{before}");
    let add = async |whole: bool| {
        sqlx::query(
            "INSERT INTO platform.import_batch (id, source, name, state, whole, started_by) VALUES (gen_random_uuid(), 'old', 'later', 'ready', $1, '{}')",
        )
        .bind(whole)
        .execute(&pool)
        .await
        .unwrap();
    };
    add(true).await;
    add(false).await;
    let now = list().await;
    let why: Vec<_> = now["newer"].as_array().unwrap().iter().map(|n| n["why"].as_str().unwrap()).collect();
    assert_eq!((&now["compared_with"]["id"], why), (&json!(last.id), vec!["changes", "not_loaded"]));
    assert_eq!(now["memberships"].as_array().unwrap().len(), 1);

    let m4 = id(&pool, "memberships", "m4").await;
    this_month_was_billed_there(&boss, &path, m4).await;
    let open = who_pays(&boss, &north).await;
    assert_eq!((open.len(), &open[0]["from"]), (1, &json!(month(1))), "the next bill would still differ");
    let last_day = month(1) - chrono::Days::new(1);
    alter(&pool, &boss, m4, json!({ "kind": "cancel", "last_day": last_day, "waive": true, "reason": "Moves away" })).await;
    let open = who_pays(&boss, &north).await;
    assert_eq!((open.len(), &open[0]["says"]), (1, &json!(["ends_here_only"])), "the other system would go on billing");

    sqlx::query("UPDATE memberships.membership SET ends_on = platform.today(club_id) - 1 WHERE id = $1").bind(m4).execute(&pool).await.unwrap();
    assert_eq!(who_pays(&boss, &north).await, Vec::<Value>::new(), "over is no question");
}

/// The export for this month, with m4 in `state` and any other files.
fn export_m4(state: &str, more: &[(&str, &str)]) -> Folder {
    let mut files = export("fay", month(0), "80.00");
    let text = String::from_utf8(files["memberships.csv"].clone()).unwrap();
    files.insert("memberships.csv".into(), text.replace("fay,active,", &format!("fay,{state},")).into_bytes());
    for (name, text) in more {
        files.insert(format!("{name}.csv"), text.as_bytes().to_vec());
    }
    files
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_export_from_before_the_old_billing_stopped_lets_nobody_be_charged(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    let list = format!("/v1/moves/{north}/who-pays?turn={}", path.rsplit('/').next().unwrap());
    let old = async || boss.get(&list).await.body["old"].clone();
    accept(&boss, &north, path.rsplit('/').next().unwrap()).await;
    assert!(not_confirmed(&boss, &path, 2).await.starts_with("Say first that your current system bills none of them"));
    assert_eq!(old().await, Value::Null);

    let off = async |payers: i64| boss.send("POST", &format!("{path}/off"), Some(json!({ "payers": payers }))).await;
    assert_eq!(off(3).await.status, 422);
    let said = off(2).await;
    assert_eq!((said.status.as_u16(), said.body["off_at"].is_string(), &said.body["confirmed_at"]), (200, true, &Value::Null), "{}", said.body);
    let no = not_confirmed(&boss, &path, 2).await;
    assert!(no.starts_with("This list is from ") && no.ends_with(", before billing stopped there. Bring a new one."), "{no}");
    assert_eq!(old().await, json!(no));

    // Fay was frozen there after the last export. Only the new one has it.
    let freeze = format!("id,membership_id,starts_on,ends_on\nf1,m4,{},\n", day());
    load(&app, &export_m4("frozen", &[("freezes", &freeze)])).await;
    assert_eq!(old().await, Value::Null);
    let no = not_confirmed(&boss, &path, 2).await;
    assert!(no.contains("Solo of Fay Lund (m4): it is frozen in the import, and Harbor has Fay Lund 80.00 USD."), "{no}");
    let open = who_pays(&boss, &north).await;
    assert_eq!((open.len(), &open[0]["says"], &open[0]["import_state"]), (1, &json!(["frozen_there"]), &json!("frozen")), "{open:?}");
    let m4 = id(&pool, "memberships", "m4").await;
    let freeze = json!({ "kind": "freeze", "freeze_kind": "medical", "on": day(), "until": null, "reason": "As in the other system" });
    alter(&pool, &boss, m4, freeze).await;
    assert_eq!(who_pays(&boss, &north).await, Vec::<Value>::new());

    // These files do not say when they were made, so whoever confirms has to.
    let came: DateTime<Utc> = sqlx::query_scalar("SELECT created_at FROM platform.import_batch WHERE state = 'done' ORDER BY finished_at DESC LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let begin = async |made_at: Value| boss.send("POST", &format!("{path}/confirm"), Some(json!({ "payers": 2, "made_at": made_at }))).await;
    assert_eq!(begin(Value::Null).await.status, 422);
    assert_eq!(begin(json!(came + chrono::Duration::hours(1))).await.status, 422, "after it came");
    assert_eq!(begin(json!(came - chrono::Duration::days(1))).await.status, 409, "from before they were off");
    let yes = begin(json!(came)).await;
    assert_eq!(yes.status, 200, "{}", yes.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_end_that_only_one_side_knows_is_a_question_of_its_own(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (north, path) = before_confirming(&app, &boss).await;
    let m4 = id(&pool, "memberships", "m4").await;
    let last = month(2) - chrono::Days::new(1);
    let ends = async |on: Option<chrono::NaiveDate>| {
        sqlx::query("UPDATE memberships.membership SET ends_on = $2 WHERE id = $1").bind(m4).bind(on).execute(&pool).await.unwrap();
    };
    ends(Some(last)).await;
    let open = who_pays(&boss, &north).await;
    assert_eq!((open.len(), &open[0]["says"], &open[0]["from"]), (1, &json!(["ends_here_only"]), &json!(month(2))), "{open:?}");
    assert_eq!((&open[0]["import_minor"], &open[0]["harbor_minor"], &open[0]["harbor_state"]), (&json!(8_000), &json!(0), &json!("ended")));
    let no = not_confirmed(&boss, &path, 2).await;
    assert!(no.contains("the import says Fay Lund 80.00, and it ends in Harbor."), "{no}");

    ends(None).await;
    let mut files = export_m4("active", &[]);
    let text = String::from_utf8(files["memberships.csv"].clone()).unwrap();
    let end = |line: &str| match line {
        l if l.starts_with("id,") => format!("{l},ends_on\n"),
        l if l.starts_with("m4,") => format!("{l},{last}\n"),
        l => format!("{l},\n"),
    };
    files.insert("memberships.csv".into(), text.lines().map(end).collect::<String>().into_bytes());
    load(&app, &files).await;
    let open = who_pays(&boss, &north).await;
    assert_eq!((open.len(), &open[0]["says"], &open[0]["from"]), (1, &json!(["ended"]), &json!(month(2))), "{open:?}");
    let no = not_confirmed(&boss, &path, 2).await;
    assert!(no.contains("it has ended in the import, and Harbor has Fay Lund 80.00 USD."), "{no}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_was_billed_there_after_all_is_not_billed_again(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (_, path) = before_confirming(&app, &boss).await;
    let m4 = id(&pool, "memberships", "m4").await;
    let days = async || boss.get(&format!("{path}/unbilled")).await.body;
    let before = days().await;
    assert_eq!((&before[0]["reason"], &before[0]["there"]), (&json!("Report 12 does not have it"), &Value::Null), "{before}");

    // Its last run there billed this month and the next one.
    let through = month(2) - chrono::Days::new(1);
    load(&app, &export("fay", month(2), "80.00")).await;
    let now = days().await;
    assert_eq!((now.as_array().unwrap().len(), &now[0]["reason"], &now[0]["there"]), (1, &Value::Null, &json!(through)), "{now}");
    assert!(not_confirmed(&boss, &path, 2).await.starts_with("It is open who billed some days of one membership."));
    let say = async |through: chrono::NaiveDate| {
        let body = json!({ "memberships": [m4], "through": through, "reason": "The last export" });
        boss.send("PUT", &format!("{path}/unbilled"), Some(body)).await
    };
    // With only this month said, what was billed ahead is still open.
    let part = say(month(1) - chrono::Days::new(1)).await;
    assert_eq!((part.status.as_u16(), &part.body[0]["from"], &part.body[0]["there"]), (200, &json!(month(1)), &json!(through)), "{}", part.body);
    assert!(not_confirmed(&boss, &path, 2).await.starts_with("It is open who billed"));
    let all = say(through).await;
    assert_eq!((all.status.as_u16(), &all.body), (200, &json!([])));

    let yes = let_charge(&boss, &path, 2).await;
    assert_eq!(yes.status, 200, "{}", yes.body);
    let club = id(&pool, "clubs", "N").await;
    for n in [0, 1] {
        bill_month(&app, club, month(n)).await;
    }
    assert_eq!(bills(&pool).await, []);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_goes_back_alone_who_pays_for_somebody_who_stays(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let of = async |key: &str| id(&pool, "people", key).await;
    let (fay, cy, ada, ben) = (of("fay").await, of("cy").await, of("ada").await, of("ben").await);
    let reason = json!({ "about": "payer", "key": fay, "reason": "Pays at the desk by check." });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
    turn(&app, &boss, &north, json!({ "what": "people", "who": { "people": [fay] } })).await;
    let second = turn(&app, &boss, &north, json!({ "what": "people", "who": { "people": [cy], "leave_out": [ada, ben] } })).await;
    let membership = share_with(&boss, &pool, None).await;
    let path = format!("/v1/moves/{north}/turns/{}", second["id"].as_str().unwrap());
    let give = async || {
        let mark = boss.get(&format!("{path}/shares")).await.body["mark"].clone();
        boss.send("POST", &format!("{path}/back"), Some(json!({ "reason": "The desk is not ready", "shares": mark }))).await
    };
    let no = give().await;
    assert_eq!(no.status, 409, "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().starts_with("Cy Moss pays for Fay Lund, who stays in Harbor."), "{}", no.body);
    sqlx::query("UPDATE billing.split s SET ends_on = platform.today(m.club_id) - 1 FROM memberships.membership m WHERE m.id = s.membership_id AND m.id = $1")
        .bind(membership)
        .execute(&pool)
        .await
        .unwrap();
    let yes = give().await;
    assert_eq!(yes.status, 202, "{}", yes.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_moved_whom_can_be_asked_by_club_and_by_member(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let (path, _, _) = fay_first(&app, &boss, &pool, None).await;
    let (north, fay): (Uuid, Uuid) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    let mark = boss.get(&format!("{path}/shares")).await.body["mark"].clone();
    let asked = boss.send("POST", &format!("{path}/back"), Some(json!({ "reason": "The desk is not ready", "shares": mark }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    app.run(Job::Turn(path.rsplit('/').next().unwrap().parse().unwrap()), None).await.unwrap();

    let told: Vec<(String, Value, Value)> =
        sqlx::query_as("SELECT action, actor, after FROM platform.audit_log WHERE person_id = $1 AND action LIKE 'move.person_%' ORDER BY occurred_at")
            .bind(fay)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(told.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["move.person_switched", "move.person_returned"]);
    for (action, actor, after) in &told {
        assert_eq!((&after["club_id"], &after["started_by"]), (&json!(north), actor), "{action}");
        assert!(actor["name"].as_str().is_some_and(|n| !n.is_empty()), "{action}: {actor}");
    }
    let stands: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT (a.after ->> 'count')::bigint, (SELECT count(*) FROM platform.audit_log p WHERE p.after ->> 'part_of' = a.after ->> 'part_of' AND p.action = replace(a.action, 'move.', 'move.person_'))
         FROM platform.audit_log a WHERE a.action IN ('move.switched', 'move.returned')",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(stands.len() == 2 && stands.iter().all(|(said, lines)| *said > 0 && said == lines), "{stands:?}");
    let nowhere: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM platform.audit_log WHERE subject_type = 'move' AND action <> 'move.started' AND after ->> 'club_id' IS DISTINCT FROM $1::text",
    )
    .bind(north.to_string())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(nowhere, Vec::<String>::new());
    let why: String =
        sqlx::query_scalar("SELECT after ->> 'reason' FROM platform.audit_log WHERE action = 'move.return_started'").fetch_one(&pool).await.unwrap();
    assert_eq!(why, "The desk is not ready");
}

/// Prints how long the pages of a move take with many members. MEMBERS says how many, and without it 100,000.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
#[ignore = "takes minutes: cargo test --release --test moves pages_of_a_large_move -- --ignored --nocapture"]
async fn pages_of_a_large_move(pool: PgPool) {
    use std::fmt::Write as _;
    use std::time::Instant;
    let members: usize = std::env::var("MEMBERS").map_or(100_000, |n| n.parse().unwrap());
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let mut files = clubs(&[]);
    let through = month(0) - chrono::Days::new(1);
    let mut more: [(&str, String); 6] = ["people", "contacts", "memberships", "membership_people", "payment_methods", "balances"].map(|f| (f, String::new()));
    for n in 0..members {
        let club = if n % 4 == 0 { "S" } else { "N" };
        // One in a hundred cannot be read, so every list has rows on it.
        let price = if n % 100 == 7 { "eighty" } else { "80.00" };
        for (file, text) in &mut more {
            match *file {
                "people" => writeln!(text, "p{n},Ada,Moss {n},1980-02-03,{club}"),
                "contacts" => writeln!(text, "c{n},p{n},email,ada{n}@example.com,true"),
                "memberships" => writeln!(text, "a{n},solo,{club},p{n},active,2020-01-01,{price},USD,{through}"),
                "membership_people" => writeln!(text, "ap{n},a{n},p{n}"),
                "payment_methods" => writeln!(text, "w{n},p{n},{club},demo,tok_{n},card,true"),
                _ if n % 20 == 0 => writeln!(text, "o{n},p{n},{club},20.00,USD,{through}"),
                _ => Ok(()),
            }
            .unwrap();
        }
    }
    for (file, text) in more {
        files.get_mut(&format!("{file}.csv")).unwrap().extend(text.into_bytes());
    }
    for what in ["The first import", "The same again"] {
        let begun = Instant::now();
        load(&app, &files).await;
        println!("{what} of {members} members: {:.1} s", begun.elapsed().as_secs_f64());
    }
    nobody_shares(&boss, &north).await;
    let of = format!("/v1/moves/{north}");
    for page in ["", "/who-pays", "/refused"] {
        let mut took = Vec::new();
        for _ in 0..5 {
            let begun = Instant::now();
            assert_eq!(boss.get(&format!("{of}{page}")).await.status, 200);
            took.push(begun.elapsed().as_millis());
        }
        println!("GET /v1/moves/{{id}}{page}: {took:?} ms");
    }
}

/// Harbor whose program ends at a chosen write of a transaction, or right before it is saved.
struct Dies {
    app: App,
    turn: Uuid,
}

impl Dies {
    /// Counts every statement that writes, whichever table it is for. The count stays when the rest is taken back.
    async fn new(app: &App, turn: Uuid) -> Self {
        sqlx::raw_sql(
            "CREATE SEQUENCE IF NOT EXISTS public.writes; CREATE TABLE IF NOT EXISTS public.dies (at_write bigint NOT NULL);
             CREATE OR REPLACE FUNCTION public.writes() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER AS $$ BEGIN
               IF nextval('public.writes') = (SELECT at_write FROM public.dies) THEN RAISE EXCEPTION 'the program is gone'; END IF; RETURN NULL; END $$;
             CREATE OR REPLACE FUNCTION public.saves() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER AS $$ BEGIN
               IF (SELECT at_write FROM public.dies) = 0 THEN RAISE EXCEPTION 'the program is gone'; END IF; RETURN NULL; END $$;
             DO $$ DECLARE t text; BEGIN
               FOR t IN SELECT format('%I.%I', schemaname, tablename) FROM pg_tables WHERE schemaname NOT IN ('pg_catalog', 'information_schema', 'public') LOOP
                 EXECUTE 'CREATE OR REPLACE TRIGGER zz_writes AFTER INSERT OR UPDATE OR DELETE ON ' || t || ' FOR EACH STATEMENT EXECUTE FUNCTION public.writes()';
               END LOOP; END $$;
             DROP TRIGGER IF EXISTS zz_saves ON platform.outbox_event;
             CREATE CONSTRAINT TRIGGER zz_saves AFTER INSERT ON platform.outbox_event DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.saves();",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        Self { app: app.clone(), turn }
    }

    async fn run(&self, app: &App, at_write: i64) -> bool {
        sqlx::raw_sql("DELETE FROM public.dies; SELECT setval('public.writes', 1, false)").execute(&app.pool).await.unwrap();
        sqlx::query("INSERT INTO public.dies VALUES ($1)").bind(at_write).execute(&app.pool).await.unwrap();
        let done = app.run(Job::Turn(self.turn), None).await.is_ok();
        sqlx::raw_sql("DELETE FROM public.dies").execute(&app.pool).await.unwrap();
        done
    }

    /// Ends the program at every write, one after the other, until it comes to its end. What was lost has changed nothing.
    async fn at_every_step(&self) {
        let before = everything(&self.app.pool).await;
        let nowhere = std::env::temp_dir().join(format!("harbor-nowhere-{}", Uuid::now_v7()));
        std::fs::write(&nowhere, "").unwrap();
        let no_files = App { files: harbor::files::Files::Folder(nowhere), ..self.app.clone() };
        assert!(!self.run(&no_files, -1).await, "its files cannot be reached");
        assert!(!self.run(&self.app, 0).await, "gone right before it is saved");
        assert_eq!(everything(&self.app.pool).await, before);
        let mut at = 1;
        while !self.run(&self.app, at).await {
            assert_eq!(everything(&self.app.pool).await, before, "gone at write {at}");
            at += 1;
        }
        assert!(at > 4, "only {at} writes");
        let after = everything(&self.app.pool).await;
        assert!(after != before);
        // A second notice of the same job, after it was saved.
        assert!(self.run(&self.app, -1).await);
        assert_eq!(everything(&self.app.pool).await, after);
    }
}

/// A sum over the rows of every table.
async fn everything(pool: &PgPool) -> std::collections::BTreeMap<String, String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', schemaname, tablename) FROM pg_tables WHERE schemaname NOT IN ('pg_catalog', 'information_schema', 'public') ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut out = std::collections::BTreeMap::new();
    for table in tables {
        let sql = format!("SELECT coalesce(md5(string_agg(t::text, '|' ORDER BY t::text)), '') FROM {table} t");
        out.insert(table, sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap());
    }
    out
}

/// Who bills this payer: `harbor` when the database lets a bill through, `there` when the other system runs payments, or
/// `nobody` between the two. Never both.
async fn billed_by(pool: &PgPool, club: Uuid, person: Uuid) -> &'static str {
    let there: bool = sqlx::query_scalar("SELECT platform.runner($1, 'payments', $2) = 'there'").bind(club).bind(person).fetch_one(pool).await.unwrap();
    let harbor = charge(pool, "invoice", club, person).await.is_ok();
    assert_eq!(harbor, may_charge(pool, club, person).await);
    match (harbor, there) {
        (true, true) => panic!("both bill"),
        (true, false) => "harbor",
        (false, true) => "there",
        (false, false) => "nobody",
    }
}

async fn asks_for(boss: &Client, path: String, body: Option<Value>) -> Value {
    let asked = boss.send("POST", &path, body).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    asked.body
}

/// There and back, with the program gone at every step of both. `payers` is how many Harbor bills in between.
async fn lost_at_every_step(app: &App, boss: &Client, north: &str, body: Value, payers: i64) {
    let pool = &app.pool;
    let (club, ada, fay) = (id(pool, "clubs", "N").await, id(pool, "people", "ada").await, id(pool, "people", "fay").await);
    let what = body["what"].as_str().unwrap().to_string();
    let all = async || (billed_by(pool, club, ada).await, billed_by(pool, club, fay).await);
    let moved = |to: &'static str| match what.as_str() {
        "club" => (to, to),
        "people" => ("there", to),
        _ => ("there", "there"),
    };
    settle_who_pays(boss, north).await;
    let turn = asks_for(boss, format!("/v1/moves/{north}/turns"), Some(body)).await;
    let at = turn["id"].as_str().unwrap();
    assert_eq!(all().await, ("there", "there"), "asked for, and not done");
    let dies = Dies::new(app, at.parse().unwrap()).await;
    dies.at_every_step().await;
    assert_eq!(now(boss, north, at).await["state"], "switched");
    assert_eq!(all().await, moved("nobody"), "nobody confirmed anything");
    if payers > 0 {
        stopped(boss, north, &turn, payers).await;
        assert_eq!(all().await, moved("harbor"));
        assert_eq!(rename(boss, fay, "Fee").await.status, 200);
    }

    asks_for(boss, format!("/v1/moves/{north}/turns/{at}/back"), Some(json!({ "reason": "The desk cannot work" }))).await;
    assert_eq!(all().await, ("there", "there"), "from the first moment");
    dies.at_every_step().await;
    let end = now(boss, north, at).await;
    assert_eq!(end["state"], "back", "{end}");
    assert!(payers == 0 || end["open_changes"].as_i64().unwrap() > 0, "the new name is on the list: {end}");
    assert_eq!(all().await, ("there", "there"));
    let told: Vec<(String, i64)> =
        sqlx::query_as("SELECT action, count(*) FROM platform.audit_log WHERE action IN ('move.switched', 'move.returned') GROUP BY 1 ORDER BY 1")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(told, [("move.returned".to_string(), 1), ("move.switched".to_string(), 1)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_whose_switch_is_lost_at_any_step_is_billed_by_one_side(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &with_classes(&[])).await;
    pass(&boss, &north).await;
    lost_at_every_step(&app, &boss, &north, json!({ "what": "club" }), 2).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn people_whose_switch_is_lost_at_any_step_are_billed_by_one_side(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let fay = id(&pool, "people", "fay").await;
    let reason = json!({ "about": "payer", "key": fay, "reason": "Pays at the desk by check." });
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
    lost_at_every_step(&app, &boss, &north, json!({ "what": "people", "who": { "people": [fay] } }), 1).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn classes_whose_switch_is_lost_at_any_step_come_and_go_back_once(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &with_classes(&[])).await;
    let swim = id(&pool, "class_types", "swim").await;
    lost_at_every_step(&app, &boss, &north, json!({ "what": "classes", "activities": [swim] }), 0).await;
}

/// The regular work, after every switch that is open has stood still for so long.
async fn look_after_turns(app: &App, minutes: i32) {
    sqlx::query("UPDATE platform.move_turn SET begun_at = now() - make_interval(mins => $1) WHERE state IN ('switching', 'returning')")
        .bind(minutes)
        .execute(&app.pool)
        .await
        .unwrap();
    app.run(Job::Follow, None).await.unwrap();
}

async fn comes_to(boss: &Client, id: &str, turn: &str, state: &str) -> Value {
    for _ in 0..600 {
        if now(boss, id, turn).await["state"] == state {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let at = now(boss, id, turn).await;
    assert_eq!(at["state"], state, "{at}");
    at
}

async fn tries(pool: &PgPool) -> i16 {
    sqlx::query_scalar("SELECT taken_up FROM platform.move_turn ORDER BY started_at DESC LIMIT 1").fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_switch_is_taken_up_by_the_regular_work_and_charges_nobody(pool: PgPool) {
    let loses = app(pool.clone());
    let works = App { work: Work::Here, ..loses.clone() };
    let boss = someone(&loses, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&loses, &clubs(&[])).await;
    pass(&boss, &north).await;
    settle_who_pays(&boss, &north).await;
    let (club, ada) = (id(&pool, "clubs", "N").await, id(&pool, "people", "ada").await);
    let path = format!("/v1/moves/{north}/turns");
    let turn = asks_for(&boss, path.clone(), Some(json!({ "what": "club" }))).await;
    let at = turn["id"].as_str().unwrap();

    look_after_turns(&works, 4).await;
    assert_eq!((now(&boss, &north, at).await["state"].clone(), tries(&pool).await), (json!("switching"), 0), "its job may still wait in the queue");
    // Somebody is at it, however long it takes.
    let mut other = pool.acquire().await.unwrap();
    let key = harbor::db::lock_key(&format!("turn {at}"));
    sqlx::query("SELECT pg_advisory_lock($1)").bind(key).execute(&mut *other).await.unwrap();
    look_after_turns(&works, 600).await;
    assert_eq!((now(&boss, &north, at).await["state"].clone(), tries(&pool).await), (json!("switching"), 0));
    assert_eq!(boss.send("POST", &format!("{path}/{at}/go-on"), None).await.status, 409);
    sqlx::query("SELECT pg_advisory_unlock($1)").bind(key).execute(&mut *other).await.unwrap();

    // The same for a switch that is really under way, and waits for a load to end.
    let mut other = pool.acquire().await.unwrap();
    let loads = harbor::db::lock_key("moves");
    sqlx::query("SELECT pg_advisory_lock_shared($1)").bind(loads).execute(&mut *other).await.unwrap();
    let job = Job::Turn(at.parse().unwrap());
    let slow = tokio::spawn({
        let works = works.clone();
        async move { works.run(job, None).await }
    });
    let free = async || {
        let mut look = pool.begin().await.unwrap();
        sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_xact_lock($1)").bind(key).fetch_one(&mut *look).await.unwrap()
    };
    while free().await {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    look_after_turns(&works, 600).await;
    assert_eq!((now(&boss, &north, at).await["state"].clone(), tries(&pool).await), (json!("switching"), 0));
    assert_eq!(boss.send("POST", &format!("{path}/{at}/go-on"), None).await.status, 409);
    // Its program is gone.
    slow.abort();
    assert!(slow.await.unwrap_err().is_cancelled());
    sqlx::query("SELECT pg_advisory_unlock_shared($1)").bind(loads).execute(&mut *other).await.unwrap();
    while !free().await {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // Several look after it at the same moment.
    let looks = (0..4).map(|_| {
        let works = works.clone();
        tokio::spawn(async move { harbor::moves::again::take_up(&works, false).await })
    });
    for look in looks.collect::<Vec<_>>() {
        look.await.unwrap().unwrap();
    }
    let switched = comes_to(&boss, &north, at, "switched").await;
    assert_eq!((tries(&pool).await, &switched["confirmed_at"]), (1, &Value::Null));
    assert_eq!(billed_by(&pool, club, ada).await, "nobody", "only a person lets Harbor charge");
    assert_eq!(boss.send("POST", &format!("{path}/{at}/go-on"), None).await.status, 409, "it is done");

    stopped(&boss, &north, &switched, 2).await;
    asks_for(&boss, format!("{path}/{at}/back"), Some(json!({ "reason": "The desk cannot work" }))).await;
    assert_eq!((tries(&pool).await, billed_by(&pool, club, ada).await), (0, "there"));
    look_after_turns(&works, 6).await;
    comes_to(&boss, &north, at, "back").await;
    assert_eq!(billed_by(&pool, club, ada).await, "there");
    for action in ["move.switched", "move.returned"] {
        let times: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = $1").bind(action).fetch_one(&pool).await.unwrap();
        assert_eq!(times, 1, "{action}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_switch_lost_three_times_waits_for_a_person_who_goes_on(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    settle_who_pays(&boss, &north).await;
    let (club, ada) = (id(&pool, "clubs", "N").await, id(&pool, "people", "ada").await);
    let path = format!("/v1/moves/{north}/turns");
    let turn = asks_for(&boss, path.clone(), Some(json!({ "what": "club" }))).await;
    let at = turn["id"].as_str().unwrap();
    let job = Job::Turn(at.parse().unwrap());
    let told =
        async || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.outbox_event WHERE type = 'move.stands_still'").fetch_one(&pool).await.unwrap();
    let shown = async || boss.get("/v1/overview").await.body["stands_still"].as_array().unwrap().clone();
    assert_eq!((&turn["stands_still"], shown().await.len()), (&json!(false), 0));

    for lost in 1..=3 {
        assert_eq!(told().await, 0, "lost {lost} times");
        look_after_turns(&app, 6).await;
    }
    look_after_turns(&app, 600).await;
    assert_eq!((told().await, tries(&pool).await), (1, 3), "told once");
    let stands = now(&boss, &north, at).await;
    assert_eq!((&stands["state"], &stands["stands_still"]), (&json!("switching"), &json!(true)), "it is not undone by itself");
    assert!(stands["failure"].as_str().unwrap().contains("Press Go on."), "{stands}");
    let first = shown().await;
    assert_eq!((first.len(), &first[0]["turn_id"], &first[0]["club"]), (1, &json!(at), &json!("Tidewater North")), "{first:?}");
    assert_eq!(billed_by(&pool, club, ada).await, "there");

    let go_on = format!("{path}/{at}/go-on");
    let clerk = someone(&app, &["people.read"]).await;
    assert_eq!(clerk.send("POST", &go_on, None).await.status, 403);
    let went = asks_for(&boss, go_on.clone(), None).await;
    assert_eq!((&went["stands_still"], &went["failure"], shown().await.len()), (&json!(false), &Value::Null, 0), "{went}");
    app.run(job, None).await.unwrap();
    assert_eq!(now(&boss, &north, at).await["state"], "switched");

    // On the way back the reason is kept, and shown from the first time.
    asks_for(&boss, format!("{path}/{at}/back"), Some(json!({ "reason": "The desk cannot work" }))).await;
    let copy: String = sqlx::query_scalar("SELECT snapshot_key FROM platform.move_turn").fetch_one(&pool).await.unwrap();
    let held = app.files.get(&copy).await.unwrap().unwrap();
    app.files.remove(&copy).await.unwrap();
    for _ in 0..3 {
        app.run(job, None).await.unwrap();
        let stands = now(&boss, &north, at).await;
        assert_eq!((&stands["state"], &stands["stands_still"]), (&json!("returning"), &json!(true)));
        assert!(stands["failure"].as_str().unwrap().contains("cannot be read"), "{stands}");
        look_after_turns(&app, 6).await;
    }
    assert_eq!((told().await, billed_by(&pool, club, ada).await), (2, "there"));
    assert!(now(&boss, &north, at).await["failure"].as_str().unwrap().contains("cannot be read"));
    app.files.put(&copy, held).await.unwrap();
    asks_for(&boss, go_on, None).await;
    app.run(job, None).await.unwrap();
    let end = now(&boss, &north, at).await;
    assert_eq!((&end["state"], &end["failure"], shown().await.len()), (&json!("back"), &Value::Null, 0), "{end}");
}

/// Changes the card of Fay as an import would.
async fn card_of_fay(pool: &PgPool, change: &str) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    let sql = format!("UPDATE billing.payment_method SET {change} WHERE token_ref = 'tok_fay'");
    assert_eq!(sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&mut *tx).await.unwrap().rows_affected(), 1);
    tx.commit().await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_switch_of_some_that_was_cut_off_asks_again_whether_all_can_pay(pool: PgPool) {
    let loses = app(pool.clone());
    let works = App { work: Work::Here, ..loses.clone() };
    let boss = someone(&loses, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&loses, &clubs(&[])).await;
    card_of_fay(&pool, "proof = 'matched'").await;
    let (club, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    let foods = company(&pool, "Tidewater Foods").await;
    let path = format!("/v1/moves/{north}/turns");
    let stops = async |says: &str| {
        let body = json!({ "what": "people", "who": { "people": [fay] } });
        settle_who_pays(&boss, &north).await;
        let at = asks_for(&boss, path.clone(), Some(body)).await["id"].as_str().unwrap().to_string();
        match says {
            "Harbor cannot charge everyone yet: Fay Lund." => card_of_fay(&pool, "ended_at = now(), is_default = false").await,
            _ => {
                share_with(&boss, &pool, Some(foods)).await;
                // On the list of this switch, because the club's own leaves out who is being switched.
                let list = boss.get(&format!("/v1/moves/{north}/who-pays?turn={at}")).await.body["memberships"].clone();
                let right = json!({ "keys": [list[0]["key"]], "reason": "The company pays a part", "turn": at });
                let said = boss.send("POST", &format!("/v1/moves/{north}/who-pays"), Some(right)).await;
                assert_eq!((said.status.as_u16(), list.as_array().unwrap().len()), (200, 1), "{} {list}", said.body);
            }
        }
        // Its job was lost, and hours later the regular work begins it again.
        look_after_turns(&works, 300).await;
        let end = comes_to(&boss, &north, &at, "stopped").await;
        assert!(end["failure"].as_str().unwrap().starts_with(says), "{end}");
        assert_eq!(billed_by(&pool, club, fay).await, "there");
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.person_here WHERE ended_at IS NULL").fetch_one(&pool).await.unwrap();
        let off = boss.send("POST", &format!("{path}/{at}/off"), Some(json!({ "payers": 1 }))).await;
        assert_eq!((left, off.status.as_u16()), (0, 409), "{}", off.body);
    };
    stops("Harbor cannot charge everyone yet: Fay Lund.").await;
    card_of_fay(&pool, "ended_at = NULL, is_default = true").await;
    stops("Tidewater Foods pays for these people too").await;
    let said: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'move.switch_stopped' AND actor ->> 'kind' = 'system'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(said, 2);

    // With nothing open it goes through, however late.
    sqlx::query("DELETE FROM billing.split").execute(&pool).await.unwrap();
    settle_who_pays(&boss, &north).await;
    let at = asks_for(&boss, path.clone(), Some(json!({ "what": "people", "who": { "people": [fay] } }))).await["id"].as_str().unwrap().to_string();
    look_after_turns(&works, 300).await;
    comes_to(&boss, &north, &at, "switched").await;
    assert_eq!(billed_by(&pool, club, fay).await, "nobody", "only a person lets Harbor charge");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_switch_that_stops_for_an_open_change_says_which_and_where(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let first = turn(&app, &boss, &north, json!({ "what": "club" })).await;
    assert_eq!(rename(&boss, id(&pool, "people", "ada").await, "Addie").await.status, 200);
    back(&app, &boss, &north, &first).await;
    let settle = async |state: &str| {
        let list = boss.get(&format!("/v1/moves/{north}/turns/{}/changes", first["id"].as_str().unwrap())).await.body;
        assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
        let r = Client { app: app.clone(), headers: boss.headers.clone() }
            .with("if-match", &format!("\"{}\"", list[0]["version"]))
            .send("PUT", &format!("/v1/moves/{north}/changes/{}", list[0]["id"].as_str().unwrap()), Some(json!({ "state": state })))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    settle("harbor").await;
    pass(&boss, &north).await;
    settle_who_pays(&boss, &north).await;
    let path = format!("/v1/moves/{north}/turns");
    let at = asks_for(&boss, path.clone(), Some(json!({ "what": "club" }))).await["id"].as_str().unwrap().to_string();
    // Somebody opens it again before the switch happens.
    settle("open").await;
    app.run(Job::Turn(at.parse().unwrap()), None).await.unwrap();
    let end = now(&boss, &north, &at).await;
    assert_eq!(end["state"], "stopped", "{end}");
    let says = end["failure"].as_str().unwrap();
    assert!(says.starts_with("One change from the last time Harbor ran this is still open: Ada Moss (people). Under History open the switch of 20"), "{says}");
    assert!(says.ends_with(", and settle this under Changes to enter."), "{says}");
    let again = boss.send("POST", &path, Some(json!({ "what": "club" }))).await;
    assert_eq!((again.status.as_u16(), again.body["detail"].as_str()), (409, Some(says)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_late_notice_says_why(pool: PgPool) {
    let (app, _, boss) = loses_jobs(&pool).await;
    let folder = "incoming/old/broken/ready.json";
    let late = async || -> (Value, Value) {
        sqlx::raw_sql("UPDATE platform.feed SET told_late_at = NULL, created_at = now() - interval '1 hour'; DELETE FROM platform.outbox_event WHERE type = 'import.late'")
            .execute(&pool)
            .await
            .unwrap();
        app.run(Job::Follow, None).await.unwrap();
        let told: Value = sqlx::query_scalar("SELECT data FROM platform.outbox_event WHERE type = 'import.late'").fetch_one(&pool).await.unwrap();
        let feed = boss.get("/v1/feeds").await.body[0].clone();
        assert_eq!(told["why"], feed["late_why"], "{feed}");
        (told["why"].clone(), feed["not_taken"].clone())
    };
    assert_eq!(late().await, (json!("none_came"), Value::Null));

    app.files.put(folder, b"not json".to_vec()).await.unwrap();
    let (why, not_taken) = late().await;
    assert_eq!(why, "not_checked");
    assert!(not_taken.as_str().unwrap().starts_with("The file ready.json in broken cannot be read"), "{not_taken}");
    app.files.remove(folder).await.unwrap();
    assert_eq!(late().await, (json!("none_came"), Value::Null));

    arrives(&app, 0).await;
    assert_eq!(late().await.0, "not_checked");
    for (sql, why) in [
        ("UPDATE platform.import_batch SET state = 'failed'", "not_checked"),
        ("UPDATE platform.import_batch SET state = 'mapping'", "waits"),
        ("UPDATE platform.import_batch SET state = 'ready', held_why = '{Half of it is gone.}'", "waits"),
        ("UPDATE platform.import_batch SET state = 'receiving'", "none_came"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        assert_eq!(late().await.0, why, "{sql}");
    }
}

/// Fay pays 80.00 and costs something else from a day that has not come. Ada pays for two memberships.
async fn another_price_for_fay_later(pool: &PgPool, now: &str, then: i64) -> (Client, String) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[("memberships", "fay,active,2020-01-01,80.00", &format!("fay,active,2020-01-01,{now}"))])).await;
    assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/sample"), None).await.status, 200);
    pass(&boss, &north).await;
    turn(&app, &boss, &north, json!({ "what": "club" })).await;
    let m4 = id(pool, "memberships", "m4").await;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(m4).fetch_one(pool).await.unwrap();
    let ask =
        json!({ "kind": "price", "price_minor": then, "price_reason": "staff_override", "on": day() + chrono::Days::new(40), "reason": "Told in a letter" });
    let made = Client { app: app.clone(), headers: boss.headers.clone() }
        .with("if-match", &format!("\"{version}\""))
        .send("POST", &format!("/v1/memberships/{m4}/changes"), Some(ask))
        .await;
    assert_eq!(made.status, 201, "{}", made.body);
    (boss, north)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_whose_price_changes_later_still_needs_a_way_to_pay(pool: PgPool) {
    let (boss, north) = another_price_for_fay_later(&pool, "80.00", 9000).await;
    let list = boss.get(&format!("/v1/moves/{north}/payers")).await.body;
    let mut names: Vec<_> = list.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Ada Moss", "Fay Lund"], "{list}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_sample_shows_what_somebody_pays_today_when_the_price_changes_later(pool: PgPool) {
    let (boss, north) = another_price_for_fay_later(&pool, "80.00", 9000).await;
    let sample = boss.get(&format!("/v1/moves/{north}/sample")).await.body;
    let fay = sample.as_array().unwrap().iter().find(|s| s["name"] == "Fay Lund").unwrap();
    assert!(fay.to_string().contains("Solo, active, from 2020-01-01, 80.00 USD monthly"), "{fay}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_free_now_and_pays_later_is_counted_before_payments_move(pool: PgPool) {
    let (boss, _) = another_price_for_fay_later(&pool, "0.00", 9000).await;
    let club = id(&pool, "clubs", "N").await;
    let ready = boss.get(&format!("/v1/clubs/{club}/moving/ready")).await.body;
    assert_eq!((&ready["memberships"], &ready["payers"]), (&json!(3), &json!(2)), "{ready}");
}

/// Loads a credit for Fay that cannot be read in. Whether anything waits for it, and what the page of the import says of it.
async fn a_credit_lost(app: &App, boss: &Client, club: &str) -> (bool, Vec<String>) {
    let import = load(app, &with_balances(&format!("b8,fay,{club},-31.00,USD,31 January\n"))).await;
    let waits = boss.get(&format!("/v1/imports/{}/balances", import.id)).await.body.as_array().unwrap().iter().any(|b| b["open"] == json!(true));
    let sql = "SELECT message FROM platform.import_problem WHERE batch_id = $1 AND severity = 'refused' AND file = 'balances' ORDER BY id";
    (waits, sqlx::query_scalar(sql).bind(import.id).fetch_all(&app.pool).await.unwrap())
}

const GIVE_IT_HERE: &str = "Fay Lund: 31.00 USD in credit did not come in. Harbor charges them already, so nothing waits for this. Give it to them in Harbor as a credit, or they pay too much.";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_credit_lost_where_harbor_charges_is_told_and_holds_nothing(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    start(&boss, "Tidewater North").await;
    load(&app, &export("fay", month(0), "80.00")).await;
    let (n, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    let (waits, said) = a_credit_lost(&app, &boss, "N").await;
    assert!(waits && !said.iter().any(|s| s == GIVE_IT_HERE), "{said:?}");
    // Switched, and nobody has confirmed it. The first bill is still to come, so the credit has to wait for a person.
    harbor_charges(&pool, n, true).await;
    sqlx::query("UPDATE platform.run_by SET charge_from = NULL WHERE club_id = $1 AND area = 'payments'").bind(n).execute(&pool).await.unwrap();
    let (waits, said) = a_credit_lost(&app, &boss, "N").await;
    assert!(waits && !said.iter().any(|s| s == GIVE_IT_HERE), "{said:?}");
    // Confirmed.
    harbor_charges(&pool, n, true).await;
    let (waits, said) = a_credit_lost(&app, &boss, "N").await;
    assert!(!waits && said.iter().filter(|s| *s == GIVE_IT_HERE).count() == 1, "{said:?}");
    assert_eq!(whose(&pool, n, fay).await, (true, true, true));
    // So it is at a club that Harbor always ran, where nobody ever said who charges.
    sqlx::query("DELETE FROM platform.run_by WHERE club_id = $1 AND area = 'payments'").bind(n).execute(&pool).await.unwrap();
    let (waits, said) = a_credit_lost(&app, &boss, "N").await;
    assert!(!waits && said.iter().any(|s| s == GIVE_IT_HERE), "{said:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_credit_of_an_unknown_club_holds_only_where_harbor_does_not_charge_yet(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let (waits, _) = a_credit_lost(&app, &boss, "Z9").await;
    pass(&boss, &north).await;
    let (n, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    let holds = async || sqlx::query_scalar::<_, bool>("SELECT platform.credit_waits($1, $2, NULL)").bind(n).bind(fay).fetch_one(&pool).await.unwrap();
    assert_eq!((waits, holds().await), (true, true));
    assert!(no_switch(&boss, &north).await.contains("Fay Lund: 31.00 USD in credit"));
    harbor_charges(&pool, n, true).await;
    assert_eq!((holds().await, whose(&pool, n, fay).await), (false, (true, true, true)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_waits_for_somebodys_credit_says_so(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = only_fay_is_here(&app, &boss, &pool).await;
    let (n, cy) = (id(&pool, "clubs", "N").await, id(&pool, "people", "cy").await);
    let family = [id(&pool, "people", "ada").await, id(&pool, "people", "ben").await];
    comes(&app, &boss, &north, cy, &family).await;
    shared_anyway(&pool, None).await;
    let waits = async |on: bool| {
        let sql = if on {
            "INSERT INTO platform.balance_out (id, source, key, batch_id, old_id, payer_file, payer_key, club_key, currency, amount_text, amount_minor, file, line, cause, why)
             SELECT gen_random_uuid(), 'old', 'b9', id, 'b9', 'people', 'cy', 'N', 'USD', '-5.00', -500, 'balances', 2, 'as_of', 'as_of is not a date.'
             FROM platform.import_batch WHERE source = 'old' ORDER BY created_at DESC LIMIT 1"
        } else {
            "UPDATE platform.balance_out SET gone_at = now()"
        };
        assert_eq!(sqlx::query(sql).execute(&pool).await.unwrap().rows_affected(), 1);
    };
    waits(true).await;
    let held = bill_month(&app, n, month(0)).await;
    assert_eq!(bills(&pool).await, []);
    let check = boss.get(&format!("/v1/billing/runs/{held}/check")).await.body;
    let row = check["listed"].as_array().unwrap().iter().find(|l| l["payer"] == "Fay Lund").unwrap_or_else(|| panic!("{check}"));
    assert_eq!(row["in_the_way"], json!([{ "person_id": cy, "company_id": null, "name": "Cy Moss", "reason": "credit_waits" }]));
    assert!(row["note"].as_str().unwrap().starts_with("Cy Moss pays a part, and credit of Cy Moss from the switch is still open."), "{row}");
    waits(false).await;
    bill_month(&app, n, month(0)).await;
    let mut billed: Vec<_> = bills(&pool).await.into_iter().map(|(who, _, total, _)| (who, total)).collect();
    billed.sort();
    assert_eq!(billed, [("Cy".to_string(), 2_640), ("Fay".to_string(), 5_360)]);
}

/// A club that switches while somebody reads its move is before the switch or after it, and never half of both.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_move_is_read_as_it_was_at_one_moment(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    pass(&boss, &north).await;
    let asked = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "club" }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);

    for path in [format!("/v1/moves/{north}"), "/v1/moves".into()] {
        let mut switch = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE platform.move_turn IN ACCESS EXCLUSIVE MODE").execute(&mut *switch).await.unwrap();
        let done = async {
            // The reader has the move already, and waits for its turns.
            while !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM pg_locks WHERE relation = 'platform.move_turn'::regclass AND NOT granted)")
                .fetch_one(&pool)
                .await
                .unwrap()
            {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            sqlx::query("UPDATE platform.move_turn SET state = 'switched', switched_at = now(), snapshot_key = 'none'").execute(&mut *switch).await.unwrap();
            sqlx::query("UPDATE platform.move SET state = 'switched', switched_at = now()").execute(&mut *switch).await.unwrap();
            switch.commit().await.unwrap();
        };
        let both = async { tokio::join!(boss.get(&path), done) };
        // A reader that fails before it comes to the turns would be waited for without end.
        let (seen, ()) = tokio::time::timeout(std::time::Duration::from_secs(60), both).await.unwrap_or_else(|_| panic!("{path} never came to its turns"));
        assert_eq!(seen.status, 200, "{}", seen.body);
        let seen = if seen.body.is_array() { seen.body[0].clone() } else { seen.body };
        assert_eq!(seen["state"] == "switched", seen["turns"][0]["state"] == "switched", "{path}: {} and {}", seen["state"], seen["turns"][0]["state"]);
        assert_eq!(boss.get(&format!("/v1/moves/{north}")).await.body["state"], "switched");
        sqlx::query("UPDATE platform.move_turn SET state = 'switching', switched_at = NULL").execute(&pool).await.unwrap();
        sqlx::query("UPDATE platform.move SET state = 'preparing', switched_at = NULL").execute(&pool).await.unwrap();
    }
}

/// Reads everything about a move that is made from one moment. No read may fail, and none may leave anything behind.
async fn read_all(pool: &PgPool, boss: &Client, north: &str, turn: Option<&str>, state: &str, wrong: &RefCell<Vec<String>>) {
    let kept = async || {
        sqlx::query_scalar::<_, String>(
            "SELECT concat_ws(' ', (SELECT count(*) FROM billing.club_settings), (SELECT count(*) FROM billing.tax_category), (SELECT count(*) FROM billing.debt_step), (SELECT count(*) FROM billing.account))",
        )
        .fetch_one(pool)
        .await
        .unwrap()
    };
    let club = id(pool, "clubs", "N").await;
    let mut paths = vec![
        "/v1/moves".to_string(),
        format!("/v1/moves/{north}"),
        format!("/v1/moves/{north}/plan.csv"),
        format!("/v1/moves/{north}/who-pays"),
        format!("/v1/moves/{north}/sample"),
        format!("/v1/moves/{north}/proofs"),
        format!("/v1/moves/{north}/payers"),
        format!("/v1/moves/{north}/parts"),
        format!("/v1/clubs/{club}/moving/last-run"),
        format!("/v1/clubs/{club}/moving/ready"),
        format!("/v1/clubs/{club}/moving/open"),
    ];
    if let Some(turn) = turn {
        paths.push(format!("/v1/moves/{north}/turns/{turn}/unbilled"));
        paths.push(format!("/v1/clubs/{club}/moving/ready?turn={turn}"));
        paths.push(format!("/v1/clubs/{club}/moving/open?turn={turn}"));
    }
    let before = kept().await;
    for path in paths {
        let said = boss.get(&path).await;
        if said.status != 200 {
            wrong.borrow_mut().push(format!("{state}: {} {path}: {}", said.status, said.body));
        }
    }
    let after = kept().await;
    if after != before {
        wrong.borrow_mut().push(format!("{state}: reading left something behind, {before} became {after}"));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_move_can_be_read_in_every_state_and_reading_it_leaves_nothing_behind(pool: PgPool) {
    let app = app(pool.clone());
    let wrong = RefCell::new(Vec::new());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    let mut files = export("fay", month(0), "80.00");
    // The other system ran last month. This month is due, and nobody has billed it.
    let (first, last) = (month(0) - chrono::Months::new(1), month(0) - chrono::Days::new(1));
    files.insert(
        "payments.csv".into(),
        format!("id,payer_person_id,club_id,membership_id,paid_on,period_from,period_to,kind,cause,result,amount,currency,payment_method_id\ny1,fay,N,m4,{first},{first},{last},card,recurring,paid,80.00,USD,t3\n").into_bytes(),
    );
    load(&app, &files).await;
    // A company pays half for Fay. It had no bill from Harbor, so it has no account, and the club decided nothing about its bills.
    let (n, m4, foods) = (id(&pool, "clubs", "N").await, id(&pool, "memberships", "m4").await, company(&pool, "Tidewater Foods").await);
    let half = half_for_fay(&pool, foods).await;
    // It came with the files, so nobody was asked who charges the company.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO memberships.membership_share (membership_id, agreement_id, company_id, basis_points, starts_on) VALUES ($1, $2, $3, 5000, $4)")
        .bind(m4)
        .bind(half)
        .bind(foods)
        .bind(first)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let accounts = async || {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM billing.account WHERE company_id = $1 AND club_id = $2")
            .bind(foods)
            .bind(n)
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let nobody_decided = async || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.club_settings").fetch_one(&pool).await.unwrap() == 0;
    assert!(nobody_decided().await && accounts().await.is_empty());

    read_all(&pool, &boss, &north, None, "preparing", &wrong).await;
    pass(&boss, &north).await;
    let run = async |state: &str| {
        settle_who_pays(&boss, &north).await;
        let asked = boss.send("POST", &format!("/v1/moves/{north}/turns"), Some(json!({ "what": "club" }))).await;
        assert_eq!(asked.status, 202, "{}", asked.body);
        let turn = asked.body["id"].as_str().unwrap().to_string();
        read_all(&pool, &boss, &north, Some(&turn), &format!("switching {state}"), &wrong).await;
        crate::common::program(&app).await.run(Job::Turn(turn.parse().unwrap()), None).await.unwrap();
        read_all(&pool, &boss, &north, Some(&turn), &format!("switched {state}, not confirmed"), &wrong).await;
        now(&boss, &north, &turn).await
    };
    let switched = run("the first time").await;
    let path = format!("/v1/moves/{north}/turns/{}", switched["id"].as_str().unwrap());
    let mark = boss.get(&format!("{path}/shares")).await.body["mark"].clone();
    let asked = boss.send("POST", &format!("{path}/back"), Some(json!({ "reason": "The doors do not open", "shares": mark }))).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    read_all(&pool, &boss, &north, switched["id"].as_str(), "going back", &wrong).await;
    crate::common::program(&app).await.run(Job::Turn(switched["id"].as_str().unwrap().parse().unwrap()), None).await.unwrap();
    let returned = now(&boss, &north, switched["id"].as_str().unwrap()).await;
    assert_eq!(returned["state"], "back", "{returned}");
    read_all(&pool, &boss, &north, returned["id"].as_str(), "went back", &wrong).await;

    pass(&boss, &north).await;
    let switched = run("again").await;
    let turn = switched["id"].as_str().unwrap();
    assert!(nobody_decided().await && accounts().await.is_empty(), "the club is as it came, whatever was read");

    // The company is named by the account it will have, so what is taken on about it today counts once it has one.
    let last_run = boss.get(&format!("/v1/clubs/{n}/moving/last-run")).await.body;
    let of_foods = |list: &Value| list.as_array().unwrap().iter().find(|d| d["payer"] == "Tidewater Foods").cloned();
    let differs = of_foods(&last_run["differences"]).unwrap_or_else(|| panic!("{last_run}"));
    assert_eq!((&differs["kind"], &differs["here_minor"]), (&json!("only_here"), &json!(4_000)), "{differs}");
    let open = boss.get(&format!("/v1/clubs/{n}/moving/open")).await.body;
    let listed = of_foods(&open).unwrap_or_else(|| panic!("{open}"));
    assert_eq!((&listed["problem"], &listed["account_id"]), (&json!("one_too_many"), &differs["account_id"]), "{listed}");
    let due = boss.get(&format!("/v1/moves/{north}/turns/{turn}/unbilled")).await.body;
    let fays = due.as_array().unwrap().iter().find(|u| u["membership_id"] == m4.to_string()).unwrap_or_else(|| panic!("{due}"));
    assert!(fays["parts"].as_array().unwrap().iter().any(|p| p["id"] == foods.to_string() && p["amount_minor"] == 4_000), "{fays}");

    here_from_now_on(&boss, &north, &switched).await;
    assert_eq!(accounts().await.iter().map(|a| json!(a)).collect::<Vec<_>>(), [listed["account_id"].clone()]);
    read_all(&pool, &boss, &north, Some(turn), "confirmed", &wrong).await;
    let closed = boss.send("POST", &format!("/v1/moves/{north}/close"), Some(json!({ "reason": "This is only a test club." }))).await;
    assert_eq!((closed.status.as_u16(), &closed.body["state"]), (200, &json!("closed")), "{}", closed.body);
    read_all(&pool, &boss, &north, Some(turn), "closed", &wrong).await;
    assert_eq!(wrong.into_inner(), Vec::<String>::new());
}

/// How files reach a club that Harbor runs already.
#[derive(Clone, Copy, Debug, PartialEq)]
enum By {
    /// The whole export, sent by a person who lets it overwrite what is here.
    Whole,
    /// Later, only the files that changed.
    Part,
    /// The export without the ways to pay, sent by a program with its key. Only a person may load those, or overwrite.
    Key,
    /// The whole export, picked up from the folder of the regular updates.
    Folder,
}

/// Loads files the way they would come in, and gives what was done with the memberships.
async fn sent(app: &App, boss: &Client, by: By, files: &Folder) -> Value {
    let key = common::with_key(app, &["imports.run"]).await.with("idempotency-key", A_NEW_KEY);
    let who = if by == By::Key { &key } else { boss };
    let mut files = files.clone();
    if by == By::Part {
        files.retain(|name, _| [MANIFEST, "memberships.csv", "membership_people.csv"].contains(&name.as_str()));
    }
    if by == By::Key {
        files.remove("payment_methods.csv");
    }
    let import: Uuid = if by == By::Folder {
        let every = json!({ "every_minutes": 5, "full_every_days": 1, "shrink_percent": 20, "stopped": false });
        // The second time it is set up already.
        assert!([200, 428].contains(&boss.send("PUT", "/v1/feeds/old", Some(every)).await.status.as_u16()));
        harbor::moves::feeds::put(app, "old", &files, true, Some(Utc::now())).await.unwrap();
        app.run(Job::Follow, None).await.unwrap();
        sqlx::query_scalar("SELECT id FROM platform.import_batch ORDER BY created_at DESC LIMIT 1").fetch_one(&app.pool).await.unwrap()
    } else {
        let zip = harbor::imports::zip_up(&files).unwrap();
        let begun = who.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "move.zip", "size": zip.len() }] }))).await;
        assert_eq!(begun.status, 201, "{}", begun.body);
        let id = begun.body["id"].as_str().unwrap().parse().unwrap();
        app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();
        assert_eq!(who.send("POST", &format!("/v1/imports/{id}/check"), Some(json!({}))).await.status, 202);
        id
    };
    app.run(Job::Check(import), None).await.unwrap();
    let path = format!("/v1/imports/{import}");
    // The first delivery to the folder waits for a person too.
    if boss.get(&path).await.body["state"] == "ready" {
        // Only a person may replace what was changed in Harbor.
        let load = who.send("POST", &format!("{path}/load"), Some(json!({ "overwrite": by != By::Key }))).await;
        assert_eq!(load.status, 202, "{}", load.body);
    }
    app.run(Job::Load(import), None).await.unwrap();
    let done = boss.get(&path).await.body;
    assert_eq!(done["state"], "done", "{done}");
    done["counts"].as_array().unwrap().iter().find(|c| c["file"] == "memberships").unwrap().clone()
}

/// Fay moves, alone or with the club. Before anybody confirms that the other system stopped, its files name an
/// earlier last billed day for Fay and a second membership.
async fn files_before_the_confirmation(pool: PgPool, by: By, whole_club: bool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &export("fay", month(0), "80.00")).await;
    let (n, fay) = (id(&pool, "clubs", "N").await, id(&pool, "people", "fay").await);
    let on = json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } });
    assert_eq!(boss.send("POST", &format!("/v1/clubs/{n}/billing"), Some(on)).await.status, 200);
    let switched = if whole_club {
        pass(&boss, &north).await;
        turn(&app, &boss, &north, json!({ "what": "club" })).await
    } else {
        let reason = json!({ "about": "payer", "key": fay, "reason": "Pays at the desk by check." });
        assert_eq!(boss.send("POST", &format!("/v1/moves/{north}/reasons"), Some(reason)).await.status, 201);
        turn(&app, &boss, &north, json!({ "what": "people", "who": { "people": [fay] } })).await
    };
    assert_eq!(switched["state"], "switched", "{switched}");
    assert!(!may_charge(&pool, n, fay).await, "nobody has confirmed anything");

    let held = async || {
        let sql = "SELECT to_jsonb(m)::text FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = $1 ORDER BY m.id";
        sqlx::query_scalar::<_, String>(sql).bind(fay).fetch_all(&pool).await.unwrap()
    };
    let was = held().await;
    assert_eq!(was.len(), 1);
    let before = |months: u32| month(0) - chrono::Months::new(months) - chrono::Days::new(1);
    let mut files = export("fay", month(0) - chrono::Months::new(1), "80.00");
    let mut add = |file: &str, row: String| files.get_mut(file).unwrap().extend(row.into_bytes());
    add("memberships.csv", format!("m5,solo,N,fay,active,2020-01-01,{},80.00,USD\n", before(1)));
    add("membership_people.csv", "mp5,m5,fay\n".into());
    let refused_twice = async |when: &str| {
        let counts = sent(&app, &boss, by, &files).await;
        let done = ["created", "updated", "refused", "held"].map(|k| counts[k].as_i64().unwrap());
        assert_eq!(done, [0, 0, 0, 2], "{when}: {counts}");
        assert!(counts["waiting"].as_array().is_none_or(|w| w.is_empty()), "nobody is asked to let one in: {counts}");
    };
    refused_twice("before the confirmation").await;
    assert_eq!(held().await, was);

    here_from_now_on(&boss, &north, &switched).await;
    assert!(may_charge(&pool, n, fay).await);
    let mut runs = vec![bill_month(&app, n, month(0)).await];
    let once = ("Fay".to_string(), "invoice".to_string(), 8_000, 0);
    assert_eq!(bills(&pool).await, std::slice::from_ref(&once), "one bill for this month and none for the month before");

    refused_twice("after the first bills").await;
    runs.push(bill_month(&app, n, month(1)).await);
    assert_eq!(bills(&pool).await, [once.clone(), once], "one bill for each month");
    let days: Vec<(chrono::NaiveDate, chrono::NaiveDate)> =
        sqlx::query_as("SELECT period_start, period_end FROM billing.invoice ORDER BY 1").fetch_all(&pool).await.unwrap();
    assert_eq!(days, [0, 1].map(|m| (month(m), month(m + 1) - chrono::Days::new(1))));
    let taken: Vec<i64> = sqlx::query_scalar("SELECT taken_minor FROM billing.payment WHERE state = 'paid'").fetch_all(&pool).await.unwrap();
    assert_eq!(taken, [8_000, 8_000]);
    left_alone(&pool, runs).await;
}

/// Harbor bills this club by itself, as one that was here before may have been, and the hour of this month has come. The month after
/// is weeks away on any day.
async fn due_by_itself(pool: &PgPool, club: Uuid, month: chrono::NaiveDate) {
    sqlx::query(
        "INSERT INTO billing.by_itself (club_id, day, bills, decided_by, month, once_at) VALUES ($1, 28, true, $2, $3, now() - interval '1 minute')
         ON CONFLICT (club_id) DO UPDATE SET day = excluded.day, month = excluded.month, once_at = excluded.once_at",
    )
    .bind(club)
    .bind(json!({ "kind": "staff", "name": "Grace Lin" }))
    .bind(month)
    .execute(pool)
    .await
    .unwrap();
}

/// The regular work with every run it begins, until nothing is left to do.
async fn regular_work(app: &App, club: Uuid) {
    let work = crate::common::program(app).await;
    for _ in 0..12 {
        harbor::billing::by_itself::look(&work).await.unwrap();
        let sql = "SELECT id, state FROM billing.run WHERE club_id = $1 AND state IN ('previewing', 'running')";
        let open: Vec<(Uuid, String)> = sqlx::query_as(sql).bind(club).fetch_all(&app.pool).await.unwrap();
        if open.is_empty() {
            return;
        }
        for (id, state) in open {
            work.run(if state == "running" { Job::Bill(id) } else { Job::Preview(id) }, None).await.unwrap();
        }
    }
    panic!("the regular work never came to an end");
}

/// Every run Harbor began by itself: its state, whether it ever started, and why not.
async fn by_themselves(pool: &PgPool) -> Vec<(String, bool, Option<String>)> {
    sqlx::query_as("SELECT state, started_at IS NOT NULL, stopped FROM billing.run WHERE by_itself ORDER BY created_at, id").fetch_all(pool).await.unwrap()
}

async fn taken(pool: &PgPool) -> Vec<i64> {
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM billing.payment WHERE state <> 'paid'").fetch_one(pool).await.unwrap(), 0);
    sqlx::query_scalar("SELECT taken_minor FROM billing.payment ORDER BY created_at, id").fetch_all(pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_that_begins_by_itself_charges_nobody_before_somebody_lets_harbor_charge_and_nobody_after_going_back(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &export("fay", month(0), "80.00")).await;
    let (n, m4) = (id(&pool, "clubs", "N").await, id(&pool, "memberships", "m4").await);
    let on = json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } });
    assert_eq!(boss.send("POST", &format!("/v1/clubs/{n}/billing"), Some(on)).await.status, 200);
    let itself = format!("/v1/clubs/{n}/billing/by-itself");
    let not_yet = async || boss.get(&itself).await.body["not_yet"].clone();
    let nothing = async || {
        assert_eq!((bills(&pool).await.len(), taken(&pool).await.len()), (0, 0));
        assert!(by_themselves(&pool).await.iter().all(|r| !r.1), "none has started");
    };

    // The other system runs the club, and goes on charging in a rehearsal.
    due_by_itself(&pool, n, month(0)).await;
    regular_work(&app, n).await;
    assert_eq!((by_themselves(&pool).await, not_yet().await), (vec![], json!("other_system")));
    let rehearsed = turn(&app, &boss, &north, json!({ "what": "club", "rehearsal": true })).await;
    assert_eq!(rehearsed["state"], "switched");
    regular_work(&app, n).await;
    assert_eq!((by_themselves(&pool).await, not_yet().await), (vec![], json!("other_system")));
    assert_eq!(boss.get("/v1/billing/nobody-charges").await.body.as_array().unwrap().iter().filter(|c| c["club_id"] == json!(n)).count(), 0);
    back(&app, &boss, &north, &rehearsed).await;

    // Switched, there and back and there again, while nobody lets Harbor charge.
    let ours = json!({ "memberships": [m4], "through": null, "reason": "Report 12 does not have it" });
    let mut path = String::new();
    for round in 0..2 {
        load(&app, &export("fay", month(0), "80.00")).await;
        pass(&boss, &north).await;
        let switched = turn(&app, &boss, &north, json!({ "what": "club" })).await;
        assert_eq!(switched["state"], "switched", "{switched}");
        path = format!("/v1/moves/{north}/turns/{}", switched["id"].as_str().unwrap());
        assert_eq!(boss.send("PUT", &format!("{path}/unbilled"), Some(ours.clone())).await.status, 200);
        for _ in 0..2 {
            regular_work(&app, n).await;
        }
        let runs = by_themselves(&pool).await;
        let last = runs.last().unwrap();
        assert!(last.0 == "ready" && last.2.as_deref().unwrap().contains("Nobody has confirmed"), "{runs:?}");
        nothing().await;
        if round == 0 {
            back(&app, &boss, &north, &switched).await;
            regular_work(&app, n).await;
            assert_eq!((by_themselves(&pool).await.len(), not_yet().await), (runs.len(), json!("other_system")));
            nothing().await;
        }
    }

    // Whoever lets Harbor charge also says whether it bills by itself from then on.
    sqlx::query("DELETE FROM billing.by_itself").execute(&pool).await.unwrap();
    let yes = let_charge_with(&boss, &path, json!({ "payers": 2, "settled": "Report 13", "bills_by_itself": true })).await;
    assert_eq!(yes.status, 200, "{}", yes.body);
    let about = boss.get(&itself).await.body;
    assert!(about["bills"] == true && about["decided_by"].is_string() && about["not_yet"] == "first_run", "{about}");

    // The first run is a person's: somebody else approves it, and it begins with a small group.
    due_by_itself(&pool, n, month(0)).await;
    for _ in 0..2 {
        regular_work(&app, n).await;
    }
    nothing().await;
    assert!(by_themselves(&pool).await.iter().all(|r| r.0 == "dropped"), "{:?}", by_themselves(&pool).await);
    let made = boss.send("POST", "/v1/billing/runs", Some(json!({ "club_id": n, "month": month(0) }))).await;
    assert_eq!(made.status, 202, "{}", made.body);
    let run = format!("/v1/billing/runs/{}", made.body["id"].as_str().unwrap());
    harbor::billing::runs::preview(&crate::common::program(&app).await, made.body["id"].as_str().unwrap().parse().unwrap()).await.unwrap();
    let ask = async |by: &Client, body: Value| {
        let version = boss.get(&run).await.body["version"].to_string();
        Client { app: app.clone(), headers: by.headers.clone() }
            .with("if-match", &format!("\"{version}\""))
            .send("POST", &run, Some(body))
            .await
            .status
            .as_u16()
    };
    let other = someone(&app, ALL).await;
    assert_eq!(ask(&boss, json!({ "action": "start", "first": 1 })).await, 409, "somebody else has to approve it");
    assert_eq!(ask(&other, json!({ "action": "approve" })).await, 200);
    assert_eq!(ask(&boss, json!({ "action": "start" })).await, 422, "a small group first");
    regular_work(&app, n).await;
    nothing().await;
    assert_eq!(ask(&boss, json!({ "action": "start", "first": 1 })).await, 200);
    regular_work(&app, n).await;
    if boss.get(&run).await.body["state"] == "paused" {
        assert_eq!(ask(&boss, json!({ "action": "resume" })).await, 200);
        regular_work(&app, n).await;
    }
    let once = ("Fay".to_string(), "invoice".to_string(), 8_000, 0);
    assert_eq!((bills(&pool).await, taken(&pool).await, not_yet().await), (vec![once.clone()], vec![8_000], Value::Null));

    // The next month begins by itself, once.
    due_by_itself(&pool, n, month(1)).await;
    for _ in 0..2 {
        regular_work(&app, n).await;
    }
    assert_eq!((bills(&pool).await, taken(&pool).await), (vec![once.clone(), once], vec![8_000, 8_000]));
    let runs = by_themselves(&pool).await;
    assert_eq!(runs.last().unwrap(), &("done".to_string(), true, None));

    // The club goes back, and the decision that Harbor bills by itself stands. The other system charges now.
    let turns = boss.get(&format!("/v1/moves/{north}")).await.body["turns"].clone();
    let last = turns.as_array().unwrap().iter().find(|t| path.ends_with(t["id"].as_str().unwrap())).unwrap();
    assert_eq!(back(&app, &boss, &north, last).await["state"], "back");
    due_by_itself(&pool, n, month(2)).await;
    for _ in 0..2 {
        regular_work(&app, n).await;
    }
    assert_eq!((by_themselves(&pool).await, not_yet().await), (runs, json!("other_system")));
    assert_eq!(taken(&pool).await, [8_000, 8_000]);
}

macro_rules! before_the_confirmation { ($($name:ident $by:expr, $whole_club:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { files_before_the_confirmation(pool, $by, $whole_club).await }
)* } }
before_the_confirmation! {
    a_whole_export_changes_nothing_at_a_club_that_waits_for_its_confirmation By::Whole, true;
    a_later_file_changes_nothing_at_a_club_that_waits_for_its_confirmation By::Part, true;
    a_program_changes_nothing_at_a_club_that_waits_for_its_confirmation By::Key, true;
    a_regular_update_changes_nothing_at_a_club_that_waits_for_its_confirmation By::Folder, true;
    a_whole_export_changes_nothing_for_a_payer_who_waits_for_the_confirmation By::Whole, false;
    a_later_file_changes_nothing_for_a_payer_who_waits_for_the_confirmation By::Part, false;
    a_program_changes_nothing_for_a_payer_who_waits_for_the_confirmation By::Key, false;
    a_regular_update_changes_nothing_for_a_payer_who_waits_for_the_confirmation By::Folder, false;
}

/// While others have every connection but one, a look for deliveries still gets to its end.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_look_for_deliveries_needs_one_connection_at_a_time(pool: PgPool) {
    let app = app(pool.clone());
    let boss = someone(&app, ALL).await;
    let choice = json!({ "every_minutes": 5, "full_every_days": 1, "shrink_percent": 20, "stopped": false });
    assert_eq!(boss.send("PUT", "/v1/feeds/old", Some(choice)).await.status, 200);
    let at = harbor::moves::feeds::put(&app, "old", &clubs(&[]), true, Some(Utc::now())).await.unwrap();
    let one = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(5))
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let short = App { pool: one.clone(), ..app.clone() };
    harbor::moves::feeds::look(&short).await.unwrap();
    let taken: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.import_batch WHERE name = $1").bind(at).fetch_one(&pool).await.unwrap();
    assert_eq!(taken, 1);
    // Its lock is free again at once.
    let free = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";
    assert_eq!(sqlx::query_scalar::<_, i64>(free).fetch_one(&pool).await.unwrap(), 0);
    one.close().await;
}
