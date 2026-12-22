//! Moving a club here for good, or back again: what every step refuses, and that nothing is lost.
#![allow(clippy::unwrap_used)]

mod common;

use axum::http::StatusCode;
use common::{Client, actor, app, day, with_key};
use harbor::app::{App, Job};
use harbor::imports::{Import, run_folder};
use harbor_core::check::Folder;
use harbor_core::format::{MANIFEST, manifest};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ALL: &[&str] =
    &["people.read", "people.write", "imports.run", "export.read", "audit.read", "settings.manage", "billing.read", "billing.write", "schedule.read"];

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
            "id,plan_id,club_id,payer_person_id,state,starts_on,amount,currency\nm1,solo,N,ada,active,2020-01-01,80.00,USD\nm2,solo,N,ada,active,2020-01-01,50.00,USD\nm3,solo,S,di,active,2020-01-01,80.00,USD\nm4,solo,N,fay,active,2020-01-01,80.00,USD\n",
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

async fn load(app: &App, files: &Folder) -> Import {
    let done = run_folder(app, files, "export", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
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

/// Lets a club switch although nothing is proved.
async fn pass(boss: &Client, id: &str) {
    for gate in ["data", "billing", "payments", "staff", "back"] {
        let r = boss.send("PUT", &format!("/v1/moves/{id}/gates/{gate}/pass"), Some(json!({ "reason": "This is only a test club." }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
}

async fn turn(app: &App, boss: &Client, id: &str, body: Value) -> Value {
    let asked = boss.send("POST", &format!("/v1/moves/{id}/turns"), Some(body)).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    let turn: Uuid = asked.body["id"].as_str().unwrap().parse().unwrap();
    app.run(Job::Turn(turn), None).await.unwrap();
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
    app.run(Job::Turn(turn.parse().unwrap()), None).await.unwrap();
    now(boss, id, turn).await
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

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_is_followed_is_read_only_and_says_where_to_change_it(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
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
    assert!(!may_charge(&pool, club, ada).await && may_charge(&pool, id(&pool, "clubs", "S").await, di).await);

    // The same export again is quiet, and a newer one still comes in.
    let quiet = sums(&load(&app, &clubs(&[])).await);
    assert_eq!((quiet.0, quiet.1, quiet.3), (0, 0, 0));
    assert_eq!(sums(&load(&app, &clubs(&[("contacts", "0101", "0199")])).await).1, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_itself_refuses_a_write_in_the_wrong_place(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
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
        ("payments", "UPDATE billing.payment_method SET label = 'x' WHERE token_ref = 'tok_ada'"),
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
    try_all("off", "HB012").await;
    try_all("on", "").await;
    sqlx::query("UPDATE platform.run_by SET runner = 'here'").execute(&pool).await.unwrap();
    try_all("on", "HB013").await;
    try_all("off", "").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_delivery_that_looks_odd_waits_and_changes_nothing(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
    start(&boss, "Tidewater North").await;
    let choice = json!({ "every_minutes": 5, "full_every_days": 1, "shrink_percent": 20, "stopped": false });
    assert_eq!(boss.send("PUT", "/v1/feeds/old", Some(choice.clone())).await.status, 200);
    assert_eq!(boss.send("PUT", "/v1/feeds/old", Some(choice)).await.status, 428);

    let send = async |name: &str, files: Folder, ready: Value| {
        for (file, bytes) in files {
            app.files.put(&format!("incoming/old/{name}/{file}"), bytes).await.unwrap();
        }
        // Without the last file nothing is taken, because more may be on the way.
        app.run(Job::Follow, None).await.unwrap();
        let before: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.import_batch WHERE name = $1").bind(name).fetch_one(&pool).await.unwrap();
        app.files.put(&format!("incoming/old/{name}/ready.json"), ready.to_string().into_bytes()).await.unwrap();
        app.run(Job::Follow, None).await.unwrap();
        let batch: Uuid = sqlx::query_scalar("SELECT id FROM platform.import_batch WHERE name = $1 ORDER BY created_at DESC LIMIT 1")
            .bind(name)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(before, 0, "{name}");
        app.run(Job::Check(batch), None).await.unwrap();
        app.run(Job::Load(batch), None).await.unwrap();
        assert!(app.files.list("incoming/").await.unwrap().is_empty());
        boss.get(&format!("/v1/imports/{batch}")).await.body
    };
    let part = |name: &str, text: &str| Folder::from([(MANIFEST.to_string(), manifest("old").into_bytes()), (format!("{name}.csv"), text.as_bytes().to_vec())]);
    let phone = part("contacts", "id,person_id,kind,value,is_primary\nk1,ada,phone,+12025550177,true\n");

    let first = send("0", phone.clone(), json!({ "whole": false })).await;
    assert!(first["state"] == "ready" && first["held_why"][0].as_str().unwrap().starts_with("The first delivery"), "{first}");
    assert_eq!(send("1", clubs(&[]), json!({ "taken_at": "2030-01-01T10:00:00Z" })).await["state"], "done");
    let part = send("2", phone, json!({ "whole": false, "taken_at": "2030-01-01T10:05:00Z" })).await;
    assert_eq!((&part["state"], &part["counts"][0]["updated"], &part["counts"][0]["missing"]), (&json!("done"), &json!(1), &json!(0)), "{part}");

    // An older export that took longer to arrive must not undo a newer one.
    let old = send("3", clubs(&[]), json!({ "taken_at": "2030-01-01T10:01:00Z" })).await;
    assert_eq!(old["state"], "ready", "{old}");
    assert!(old["held_why"][0].as_str().unwrap().contains("newer or equal"), "{old}");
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
    assert_eq!(boss.send("POST", &format!("/v1/imports/{batch}/load"), Some(json!({}))).await.status, 202);
    app.run(Job::Load(batch), None).await.unwrap();
    let marked: Vec<String> = sqlx::query_scalar("SELECT source_key FROM platform.import_record WHERE gone_at IS NOT NULL").fetch_all(&pool).await.unwrap();
    assert_eq!(marked, ["k2"]);
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM people.person_contact").fetch_one(&pool).await.unwrap(), 2);

    // Silence is told once.
    sqlx::query("UPDATE platform.import_batch SET finished_at = finished_at - interval '1 hour'").execute(&pool).await.unwrap();
    for _ in 0..2 {
        app.run(Job::Follow, None).await.unwrap();
    }
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.outbox_event WHERE type = 'import.late'").fetch_one(&pool).await.unwrap(), 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn gates_hold_a_club_until_someone_with_the_right_says_why(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
    let clerk = with_key(&app, &["imports.run", "people.read"]).await;
    let (north, south) = (start(&boss, "Tidewater North").await, start(&boss, "Tidewater South").await);
    load(&app, &clubs(&[])).await;

    let path = format!("/v1/moves/{north}/turns");
    let refused = clerk.send("POST", &path, Some(json!({ "what": "club" }))).await;
    assert_eq!(refused.status, 409);
    for gate in ["The data agrees", "Billing matches", "Every payer can be charged", "Desk staff", "Going back was rehearsed"] {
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
    assert_eq!((&of(&north)["state"], &of(&south)["state"], &of(&south)["next"]), (&json!("switched"), &json!("preparing"), &json!("look")), "{all}");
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
    let boss = with_key(&app, ALL).await;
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
    app.run(Job::Turn(first["id"].as_str().unwrap().parse().unwrap()), None).await.unwrap();
    assert_eq!(rename(&boss, ada, "Addie").await.body["type"], "run_there");

    let second = boss.send("POST", &path, Some(json!({ "what": "club" }))).await.body["id"].as_str().unwrap().to_string();
    let job = Job::Turn(second.parse().unwrap());
    let runs = (0..4).map(|_| {
        let app = app.clone();
        tokio::spawn(async move { app.run(job, None).await })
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
    assert_eq!(boss.send("POST", &confirm, Some(json!({ "payers": 3 }))).await.status, 422);
    assert!(!may_charge(&pool, club, ada).await);
    assert_eq!(boss.send("POST", &confirm, Some(json!({ "payers": 2 }))).await.status, 200);
    assert!(may_charge(&pool, club, ada).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn there_and_back_loses_no_change_and_doubles_no_money(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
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
async fn some_people_first_with_everyone_who_pays_for_them(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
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
    assert_eq!(off, "number,name,plans\nada,Ada Moss,Solo\n");
    assert_eq!(boss.send("POST", &format!("{turns}/confirm"), Some(json!({ "payers": 1 }))).await.status, 200);
    assert!(may_charge(&pool, club, ada).await && !may_charge(&pool, club, fay).await);

    let next = load(&app, &clubs(&[("contacts", "0101", "0198"), ("memberships", "fay,active,2020-01-01,80.00", "fay,active,2020-01-01,85.00")])).await;
    assert_eq!((sums(&next).1, sums(&next).3), (1, 1), "{:?}", next.counts);
    assert!(next.reconcile.unwrap().agrees);
    let returned = back(&app, &boss, &north, &moved).await;
    assert_eq!((&returned["state"], &returned["open_changes"]), (&json!("back"), &json!(1)));
    assert!(!may_charge(&pool, club, ada).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn trying_a_few_members_brings_only_them_and_what_they_hold(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
    let bring = async |chosen: Value| {
        let zip = harbor::imports::zip_up(&clubs(&[])).unwrap();
        let made = boss.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "all.zip", "size": zip.len() }] }))).await.body;
        let id: Uuid = made["id"].as_str().unwrap().parse().unwrap();
        app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();
        boss.send("POST", &format!("/v1/imports/{id}/check"), None).await;
        app.run(Job::Check(id), None).await.unwrap();
        let asked = boss.send("POST", &format!("/v1/imports/{id}/load"), Some(json!({ "chosen": chosen }))).await;
        assert_eq!(asked.status, 202, "{}", asked.body);
        app.run(Job::Load(id), None).await.unwrap();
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
    let boss = with_key(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    let batch = async |files: &Folder| {
        let zip = harbor::imports::zip_up(files).unwrap();
        let made = boss.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": "all.zip", "size": zip.len() }] }))).await.body;
        let id: Uuid = made["id"].as_str().unwrap().parse().unwrap();
        app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();
        boss.send("POST", &format!("/v1/imports/{id}/check"), None).await;
        app.run(Job::Check(id), None).await.unwrap();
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
    app.run(Job::Load(last), None).await.unwrap();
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
    let boss = with_key(&app, ALL).await;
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

    let there = turn(&app, &boss, &north, json!({ "what": "club", "rehearsal": true })).await;
    assert_eq!(rename(&boss, id(&pool, "people", "fay").await, "Fee").await.status, 200);
    assert!(!may_charge(&pool, club, id(&pool, "people", "fay").await).await);
    assert_eq!(
        boss.send("POST", &format!("/v1/moves/{north}/turns/{}/confirm", there["id"].as_str().unwrap()), Some(json!({ "payers": 2 }))).await.status,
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
    // Their own value counts again.
    load(&app, &clubs(&[])).await;
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM people.person WHERE preferred_name IS NOT NULL").fetch_one(&pool).await.unwrap(), 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn billing_is_proved_by_two_months_with_every_difference_explained(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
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

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_type_of_class_is_taken_over_and_handed_back_with_its_bookings(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
    let north = start(&boss, "Tidewater North").await;
    load(&app, &clubs(&[])).await;
    assert_eq!(boss.get(&format!("/v1/moves/{north}/classes")).await.body["no_timetable"], true);
    // The least a timetable has, so that the guards can be tried without the rest of it.
    sqlx::raw_sql(
        "CREATE SCHEMA IF NOT EXISTS bookings;
         CREATE TABLE bookings.activity (id uuid PRIMARY KEY, name text NOT NULL);
         CREATE TABLE bookings.pattern (id uuid PRIMARY KEY, activity_id uuid NOT NULL, club_id uuid NOT NULL);
         CREATE TABLE bookings.session (id uuid PRIMARY KEY, activity_id uuid NOT NULL, club_id uuid NOT NULL, space_id uuid, starts_at timestamptz NOT NULL, state text NOT NULL);
         CREATE TABLE bookings.booking (id uuid PRIMARY KEY, session_id uuid NOT NULL, person_id uuid NOT NULL, state text NOT NULL);
         INSERT INTO bookings.activity VALUES ('00000000-0000-0000-0000-00000000000a', 'Morning swim'), ('00000000-0000-0000-0000-00000000000b', 'Slow yoga');
         INSERT INTO bookings.session SELECT gen_random_uuid(), a.id, c.id, NULL, now() + interval '2 days', 'published' FROM bookings.activity a, platform.club c WHERE c.name = 'Tidewater North';
         SELECT platform.place_guards();",
    )
    .execute(&pool)
    .await
    .unwrap();
    let book = async |activity: &str| {
        sqlx::query("INSERT INTO bookings.booking SELECT gen_random_uuid(), s.id, (SELECT id FROM people.person WHERE first_name = 'Fay'), 'booked' FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id WHERE a.name = $1")
            .bind(activity)
            .execute(&pool)
            .await
            .map(|d| d.rows_affected())
            .map_err(|e| e.into_database_error().unwrap().code().unwrap().to_string())
    };
    assert_eq!(book("Morning swim").await, Err("HB012".into()));
    let swim = "00000000-0000-0000-0000-00000000000a";
    let taken = turn(&app, &boss, &north, json!({ "what": "classes", "activities": [swim] })).await;
    assert_eq!((&taken["state"], &taken["name"]), (&json!("switched"), &json!("Morning swim")));
    assert_eq!((book("Morning swim").await, book("Slow yoga").await), (Ok(1), Err("HB012".into())));
    let kinds = boss.get(&format!("/v1/moves/{north}/classes")).await.body["kinds"].clone();
    assert_eq!((&kinds[0]["runner"], &kinds[0]["booked"], &kinds[1]["runner"]), (&json!("here"), &json!(1), &json!("there")), "{kinds}");
    // People of the club are still followed.
    assert_eq!(rename(&boss, id(&pool, "people", "ada").await, "Addie").await.body["type"], "run_there");
    let returned = back(&app, &boss, &north, &taken).await;
    assert_eq!(returned["open_changes"], 1);
    let list = boss.get(&format!("/v1/moves/{north}/turns/{}/changes", taken["id"].as_str().unwrap())).await.body;
    assert_eq!((&list[0]["file"], &list[0]["kind"], &list[0]["person"]), (&json!("class_bookings"), &json!("added"), &json!("Fay Lund")));
    assert_eq!(book("Morning swim").await, Err("HB012".into()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_move_closes_when_the_first_weeks_are_done_or_someone_says_why(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, ALL).await;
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
