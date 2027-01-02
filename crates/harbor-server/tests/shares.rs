//! Bills that several people and companies share, from the files to the first bill of each.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::time::Instant;

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, month, send};
use chrono::{DateTime, Days, Months, NaiveDate, Utc};
use common::{Client, Reply, actor, app, folder, with_person};
use harbor::app::{App, Job};
use harbor::export;
use harbor::imports::{self, Import, run_folder};
use harbor_core::check::Folder;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const THREE: &str = "S1,M1,ada,,amount,40.00,USD,\nS2,M1,ben,,percent,,,25\nS3,M1,,quayside,rest,,,\n";

/// Ada has a membership that others may share, and Cleo one that is hers alone. Ben has no way to pay.
fn files(payer: &str, payers: Option<&str>) -> Folder {
    let (first, _) = month();
    let (joined, billed) = (first - Months::new(5), first - Days::new(1));
    let mut memberships = String::from("id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n");
    for (id, who) in [("M1", payer), ("M2", "cleo")] {
        memberships += &format!("{id},L1,Ca,{who},active,{joined},{billed},129.00,USD\n");
    }
    let mut f = folder(&[
        ("clubs", "id,name,time_zone,currency,country\nCa,Tidewater a,America/New_York,USD,US\n"),
        ("people", "id,first_name,last_name,birth_date\nada,Ada,Moss,1980-02-03\nben,Ben,Moss,1981-02-03\ncleo,Cleo,Hart,1982-02-03\n"),
        ("companies", "id,name\nquayside,Quayside Books\n"),
        ("plans", "id,name,billing_cadence\nL1,One Club,monthly\n"),
        ("memberships", &memberships),
        ("membership_people", "id,membership_id,person_id\nX1,M1,ada\nX2,M2,cleo\n"),
        (
            "payment_methods",
            "id,payer_person_id,payer_company_id,club_id,provider,token_ref,kind,label,is_default\nT1,ada,,Ca,demo,tok_good_1,card,Visa ending 4242,true\n\
             T2,,quayside,Ca,demo,tok_good_2,card,Visa ending 4343,true\nT3,cleo,,Ca,demo,tok_good_3,card,Visa ending 4444,true\n",
        ),
    ]);
    if let Some(rows) = payers {
        let text = format!("id,membership_id,person_id,company_id,pays,amount,currency,percent\n{rows}");
        f.insert("membership_payers.csv".into(), text.into_bytes());
    }
    f
}

async fn load(app: &App, files: &Folder) -> Import {
    let done = run_folder(app, files, "files", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    done
}

fn agrees(i: &Import) -> bool {
    i.reconcile.as_ref().unwrap().agrees
}

async fn desk(app: &App) -> World {
    let club = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&app.pool).await.unwrap();
    let w = World { app: app.clone(), pool: app.pool.clone(), desk: with_person(app, EVERYTHING).await, club, accounts: vec![] };
    let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.provider_account)").fetch_one(&app.pool).await.unwrap();
    if !there {
        w.set(json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } })).await;
    }
    w
}

/// A move of the club to Harbor, and somebody who leads it.
struct Move {
    lead: Client,
    path: String,
}

impl Move {
    async fn of(app: &App) -> Move {
        let club = desk(app).await.club;
        let lead =
            common::someone(app, &["imports.run", "people.read", "people.write", "settings.manage", "billing.read", "billing.write", "billing.refund"]).await;
        let about = json!({ "name": "Tidewater a", "club_id": club, "source": "old", "size": "small", "switch_on": month().1 + Days::new(20), "billing_day": 1, "lead": "Rosa" });
        let mut it = Move { lead, path: String::new() };
        it.path = format!("/v1/moves/{}", it.does("POST", "/v1/moves", about).await["id"].as_str().unwrap());
        it
    }

    async fn does(&self, method: &str, path: &str, body: Value) -> Value {
        let r = self.lead.send(method, path, Some(body)).await;
        assert!(r.status.is_success(), "{method} {path}: {} {}", r.status, r.body);
        r.body
    }

    async fn sees(&self, path: &str) -> Value {
        let r = self.lead.get(path).await;
        assert!(r.status.is_success(), "{path}: {} {}", r.status, r.body);
        r.body
    }

    /// Answers what is asked about shared bills. Harbor is right wherever it and the files differ.
    async fn answers(&self) {
        let pool = &self.lead.app.pool;
        if open(pool).await.as_deref() == Some("not_said") {
            let last: Uuid =
                sqlx::query_scalar("SELECT id FROM platform.import_batch WHERE state = 'done' ORDER BY id DESC LIMIT 1").fetch_one(pool).await.unwrap();
            self.does("POST", &format!("/v1/imports/{last}/nobody-shares"), json!({ "name": "Rosa Hale" })).await;
        }
        let path = format!("{}/who-pays", self.path);
        for m in self.sees(&path).await["memberships"].as_array().unwrap().iter().filter(|m| m["reason"].is_null()) {
            self.does("POST", &path, json!({ "keys": [m["key"]], "reason": "They changed it here" })).await;
        }
    }

    async fn work(&self, turn: &str) {
        self.lead.app.run(Job::Turn(turn.parse().unwrap()), None).await.unwrap();
    }

    /// Switches the club, brings the files once more and says that the other system stopped. From here on Harbor charges.
    async fn switched(&self, files: &Folder) -> String {
        self.switched_and(files, None).await
    }

    /// The same, where somebody says up to which day the other system billed.
    async fn switched_and(&self, files: &Folder, paid: Option<NaiveDate>) -> String {
        let turn = self.begun().await;
        self.confirmed(&turn, files, paid).await;
        turn
    }

    /// Switches the club. Nobody is charged by Harbor yet.
    async fn begun(&self) -> String {
        self.answers().await;
        for gate in ["data", "billing", "payments", "staff", "back"] {
            self.does("PUT", &format!("{}/gates/{gate}/pass", self.path), json!({ "reason": "This is only a test club." })).await;
        }
        let turn = self.does("POST", &format!("{}/turns", self.path), json!({ "what": "club" })).await["id"].as_str().unwrap().to_string();
        self.work(&turn).await;
        turn
    }

    async fn confirmed(&self, turn: &str, files: &Folder, paid: Option<NaiveDate>) {
        self.off(turn).await;
        let last = load(&self.lead.app, files).await;
        self.answers().await;
        self.settles(turn, paid).await;
        let yes = self.confirms(turn, last.id).await;
        assert_eq!(yes.status, StatusCode::OK, "{}", yes.body);
    }

    async fn payers(&self, turn: &str) -> usize {
        self.sees(&format!("{}/turns/{turn}/payers", self.path)).await.as_array().unwrap().len()
    }

    /// Says that the other system bills nobody any more.
    async fn off(&self, turn: &str) {
        self.does("POST", &format!("{}/turns/{turn}/off", self.path), json!({ "payers": self.payers(turn).await })).await;
    }

    /// Says who billed the days that are due, and takes on whatever is open about paying.
    async fn settles(&self, turn: &str, paid: Option<NaiveDate>) {
        let app = &self.lead.app;
        let path = format!("{}/turns/{turn}", self.path);
        let due = self.sees(&format!("{path}/unbilled")).await;
        let due: Vec<&Value> = due.as_array().unwrap().iter().filter(|d| d["reason"].is_null()).map(|d| &d["membership_id"]).collect();
        if !due.is_empty() {
            self.does("PUT", &format!("{path}/unbilled"), json!({ "memberships": due, "through": paid, "reason": "They stopped before the first" })).await;
        }
        let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&app.pool).await.unwrap();
        let open = self.sees(&format!("/v1/clubs/{club}/moving/open?turn={turn}")).await;
        let open: Vec<Value> = open
            .as_array()
            .unwrap()
            .iter()
            .map(|o| json!({ "problem": o["problem"], "account_id": o["account_id"], "membership_id": o["membership_id"] }))
            .collect();
        if !open.is_empty() {
            let taken_on = json!({ "accept": open, "turn": turn, "note": "Will pay at the desk" });
            self.does("POST", &format!("/v1/clubs/{club}/moving/exceptions"), taken_on).await;
        }
    }

    async fn confirms(&self, turn: &str, last: Uuid) -> Reply {
        let made_at: DateTime<Utc> =
            sqlx::query_scalar("SELECT created_at FROM platform.import_batch WHERE id = $1").bind(last).fetch_one(&self.lead.app.pool).await.unwrap();
        let body = json!({ "payers": self.payers(turn).await, "made_at": made_at, "settled": "Report 13" });
        self.lead.send("POST", &format!("{}/turns/{turn}/confirm", self.path), Some(body)).await
    }

    /// Goes back, once the other system has the list of shared bills.
    async fn back(&self, turn: &str) {
        let path = format!("{}/turns/{turn}", self.path);
        let mark = self.sees(&format!("{path}/shares")).await["mark"].clone();
        self.does("POST", &format!("{path}/back"), json!({ "reason": "The new reader does not work", "shares": mark })).await;
        self.work(turn).await;
    }

    /// Deals with what was changed while Harbor ran the club. What somebody owes stays with Harbor, and the other system is right about the rest.
    async fn deals_with_changes(&self, turn: &str) -> Vec<String> {
        let mut dealt = Vec::new();
        for c in self.sees(&format!("{}/turns/{turn}/changes", self.path)).await.as_array().unwrap().iter().filter(|c| c["state"] == "open") {
            let state = if c["file"] == "debts" || c["file"] == "balances" { "harbor" } else { "theirs" };
            let path = format!("{}/changes/{}", self.path, c["id"].as_str().unwrap());
            let r = send(&self.lead, "PUT", &path, json!({ "state": state }), c["version"].as_i64()).await;
            assert_eq!(r.status, StatusCode::OK, "{c}: {}", r.body);
            dealt.push(format!("{} {} {}", c["file"], c["kind"], c["after"]["amount"]).replace('"', ""));
        }
        dealt.sort();
        dealt
    }
}

/// Moves the club to Harbor with these files.
async fn switch(app: &App, files: &Folder) {
    Move::of(app).await.switched(files).await;
}

/// A club that Harbor bills already, before any member comes from another system. Somebody has said that Harbor charges for those who come.
async fn billed_here_before(app: &App, comes: &Folder) {
    let mut only = files("ada", None);
    only.retain(|name, _| name == "clubs.csv" || !name.ends_with(".csv"));
    load(app, &only).await;
    assert_eq!(bills(app).await, []);
    allowed(app, comes).await;
}

/// Somebody looks at what these files would change for the members Harbor charges, and says yes to all of it.
async fn allowed(app: &App, files: &Folder) {
    let id = sent(app, files).await;
    imports::check(app, id).await.unwrap();
    let boss = common::someone(app, &["imports.run"]).await;
    let seen = boss.get(&format!("/v1/imports/{id}")).await.body;
    let waiting = seen["preview"].as_array().unwrap().iter().flat_map(|c| c["waiting"].as_array().unwrap());
    let mut choices: Vec<Value> = waiting.map(|d| json!({ "number": d["number"], "other": d["other"], "same": false })).collect();
    choices.dedup();
    assert!(!choices.is_empty(), "nothing waits for an answer");
    let said = boss.send("POST", &format!("/v1/imports/{id}/arrivals"), Some(json!({ "choices": choices }))).await;
    assert_eq!(said.status, StatusCode::ACCEPTED, "{}", said.body);
}

/// Bills the month. The first run after a switch is approved by somebody else and begins with one payer.
async fn run(app: &App) -> Uuid {
    run_of(app, month().0).await
}

async fn run_of(app: &App, month: NaiveDate) -> Uuid {
    let w = desk(app).await;
    let run = w.looked_at(month, false).await;
    let waits: bool = sqlx::query_scalar("SELECT needs_approval FROM billing.run WHERE id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
    let to_bill: i64 =
        sqlx::query_scalar("SELECT count(*) FROM billing.run_item WHERE run_id = $1 AND total_minor > 0").bind(run).fetch_one(&w.pool).await.unwrap();
    if waits && to_bill == 0 {
        // The first run after a switch begins with a small group, and here there is nobody to begin with.
        return run;
    }
    if waits {
        let path = format!("/v1/billing/runs/{run}");
        let second = with_person(app, EVERYTHING).await;
        for (who, body) in
            [(&second, json!({ "action": "approve" })), (&w.desk, json!({ "action": "start", "first": 1 })), (&w.desk, json!({ "action": "resume" }))]
        {
            let (action, version) = (body["action"].clone(), w.get(&path).await["version"].as_i64());
            let r = send(who, "POST", &path, body, version).await;
            assert_eq!(r.status, StatusCode::OK, "{action}: {}", r.body);
            if action != "approve" {
                assert!(harbor::billing::runs::bill(app, run, None).await.unwrap());
            }
        }
    } else {
        w.say_start(run).await;
        assert!(harbor::billing::runs::bill(app, run, None).await.unwrap());
    }
    w.sound().await;
    run
}

/// Bills the month and says what each payer was asked for.
async fn bills(app: &App) -> Vec<(String, i64)> {
    run(app).await;
    asked(&app.pool).await
}

async fn asked(pool: &PgPool) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT coalesce(p.first_name, c.name), sum(l.net_minor)::bigint FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id
         JOIN billing.account a ON a.id = i.account_id LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id GROUP BY 1 ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

fn is(list: &[(&str, i64)]) -> Vec<(String, i64)> {
    list.iter().map(|(who, n)| (who.to_string(), *n)).collect()
}

/// Who pays what, as Harbor holds it.
async fn held(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT concat_ws(' ', w.membership_id, w.name, w.own, w.rest, w.share_ppm, w.fixed_minor, w.split_id) FROM platform.club c, platform.who_pays(c.id) w ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn problems(pool: &PgPool, import: &Import) -> Vec<(String, String, String)> {
    sqlx::query_as("SELECT severity, file, message FROM platform.import_problem WHERE batch_id = $1 ORDER BY id").bind(import.id).fetch_all(pool).await.unwrap()
}

async fn open(pool: &PgPool) -> Option<String> {
    sqlx::query_scalar("SELECT platform.shares_open('old')").fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn three_payers_come_in_and_go_out_with_the_same_first_bills(pool: PgPool) {
    let app = app(pool.clone());
    let done = load(&app, &files("ada", Some(THREE))).await;
    assert!(agrees(&done), "{:?}", done.reconcile);
    let line = done.reconcile.as_ref().unwrap().money.iter().find(|m| m.file == "membership_payers").unwrap();
    assert_eq!((line.files_minor, line.harbor_minor, line.payer.as_deref()), (25_800, 25_800, None));
    let told = problems(&pool, &done).await;
    assert!(told.iter().any(|p| p.0 == "warning" && p.1 == "membership_payers" && p.2.contains("ben")), "Ben has no way to pay: {told:?}");

    let (out, _) = export::folder(&pool).await.unwrap();
    let first = is(&[("Ada", 4_000), ("Ben", 3_225), ("Cleo", 12_900), ("Quayside Books", 5_675)]);
    switch(&app, &files("ada", Some(THREE))).await;
    assert_eq!(bills(&app).await, first);

    sqlx::raw_sql(
        "SET session_replication_role = replica;
         TRUNCATE platform.club, people.person, people.company, catalog.plan, platform.import_batch, platform.audit_log, billing.owing, billing.unpaid CASCADE;
         RESET session_replication_role;",
    )
    .execute(&pool)
    .await
    .unwrap();
    // Another install has other files too. With the old ones Harbor finds a run that the database does not know, and bills nobody.
    let app = common::app(pool.clone());
    assert!(agrees(&load(&app, &out).await));
    let (again, _) = export::folder(&pool).await.unwrap();
    for (name, bytes) in &out {
        assert!(again[name] == *bytes, "{name} differs");
    }
    assert_eq!(bills(&app).await, first);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_missing_cent_leaves_the_membership_out_and_the_proof_red(pool: PgPool) {
    let app = app(pool.clone());
    let short = files("ada", Some("S1,M1,ada,,amount,40.00,USD,\nS2,M1,,quayside,amount,88.99,USD,\n"));
    billed_here_before(&app, &short).await;
    let done = load(&app, &short).await;
    let told = problems(&pool, &done).await;
    assert_eq!((told[0].0.as_str(), told[0].1.as_str()), ("refused", "memberships"), "{told:?}");
    for part in ["129.00", "ada 40.00", "quayside 88.99"] {
        assert!(told[0].2.contains(part), "{part}: {}", told[0].2);
    }
    let proof = done.reconcile.as_ref().unwrap();
    assert!(!proof.agrees);
    let line = proof.money.iter().find(|m| m.file == "memberships").unwrap();
    assert_eq!((line.files_minor, line.harbor_minor), (25_800, 12_900));
    assert_eq!(bills(&app).await, is(&[("Cleo", 12_900)]), "everything else is in, and nobody is asked for the whole");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn files_without_payers_mean_what_they_always_did(pool: PgPool) {
    let app = app(pool.clone());
    let done = load(&app, &files("ada", None)).await;
    assert!(agrees(&done));
    assert!(done.reconcile.as_ref().unwrap().money.iter().all(|m| m.file != "membership_payers"));
    assert_eq!(done.shared_bills.as_ref().unwrap().said, "nobody");
    switch(&app, &files("ada", None)).await;
    assert_eq!(bills(&app).await, is(&[("Ada", 12_900), ("Cleo", 12_900)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn when_the_file_is_missing_the_next_time_the_parts_stay_and_it_is_said(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let before = held(&pool).await;
    let done = load(&app, &files("ada", None)).await;
    assert_eq!(held(&pool).await, before);
    assert_eq!(done.shared_bills.as_ref().unwrap().said, "before");
    assert!(agrees(&done), "{:?}", done.reconcile);
    assert!(problems(&pool, &done).await.iter().any(|p| p.0 == "warning" && p.2.contains("M1") && p.2.contains("keeps the parts")));
    assert_eq!(open(&pool).await.as_deref(), Some("file_missing"));
}

/// Somebody pays 40.00 of what Ada pays from the first day that is not billed, as staff write it in Harbor.
async fn shared_in_harbor(app: &App, who: &str) {
    let w = desk(app).await;
    let one = async |sql: &'static str| -> Uuid { sqlx::query_scalar(sql).fetch_one(&app.pool).await.unwrap() };
    let membership = one("SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id WHERE p.first_name = 'Ada'").await;
    let mut part = json!({ "membership_id": membership, "amount_minor": 4_000, "starts_on": month().0 });
    if who == "ben" {
        part["person_id"] = json!(one("SELECT id FROM people.person WHERE first_name = 'Ben'").await);
    } else {
        part["company_id"] = json!(one("SELECT id FROM people.company").await);
    }
    w.done("POST", "/v1/billing/splits", part).await;
}

/// The bill that was shared between the switch and the word that Harbor charges.
async fn shared_before_harbor_charges(pool: PgPool, who: &str, name: &str) {
    let app = app(pool.clone());
    let files = files("ada", None);
    load(&app, &files).await;
    let it = Move::of(&app).await;
    let turn = it.begun().await;
    shared_in_harbor(&app, who).await;
    let before = held(&pool).await;
    let done = load(&app, &files).await;
    assert_eq!(held(&pool).await, before);
    assert_eq!((done.shared_bills.as_ref().unwrap().said.as_str(), open(&pool).await), ("nobody", None), "no file ever said that somebody shares a bill");
    let told = problems(&pool, &done).await;
    assert!(told.iter().any(|p| p.0 == "warning" && p.2.contains("shared the bill of these in Harbor") && p.2.contains("M1")), "{told:?}");
    // It is not decided by itself which of the two is right.
    let asked_about = it.sees(&format!("{}/who-pays", it.path)).await;
    let m = asked_about["memberships"].as_array().unwrap().iter().find(|m| m["old_id"] == "M1").unwrap();
    assert!(m["reason"].is_null() && m["harbor"].as_array().unwrap().iter().any(|p| p["payer"] == name && p["amount_minor"] == 4_000), "{m}");
    it.confirmed(&turn, &files, None).await;
    let mut first = is(&[("Ada", 8_900), (name.split(' ').next().filter(|_| who == "ben").unwrap_or(name), 4_000), ("Cleo", 12_900)]);
    first.sort();
    assert_eq!(bills(&app).await, first);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_shared_with_a_person_in_harbor_holds_up_no_switch(pool: PgPool) {
    shared_before_harbor_charges(pool, "ben", "Ben Moss").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_shared_with_a_company_in_harbor_holds_up_no_switch(pool: PgPool) {
    shared_before_harbor_charges(pool, "quayside", "Quayside Books").await;
}

/// Cleo pays 40.00 of what Ada pays, and no file brought it.
const MADE_HERE: &str = "INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on)
    SELECT gen_random_uuid(), m.id, c.id, 4000, platform.today(m.club_id) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id AND p.first_name = 'Ada',
      billing.account c JOIN people.person q ON q.id = c.person_id AND q.first_name = 'Cleo'";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_that_a_file_brought_and_staff_replaced_still_needs_the_file(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    // Changed in place, and then ended with another one after it.
    for change in [
        "UPDATE billing.split SET version = version + 1, note = 'By phone'",
        "UPDATE billing.split SET ends_on = platform.today(NULL) - 1, version = version + 1",
        MADE_HERE,
    ] {
        sqlx::query(change).execute(&pool).await.unwrap();
        if change.contains("ends_on") {
            continue;
        }
        let before = held(&pool).await;
        // Also when it is missing a second time.
        for _ in 0..2 {
            let done = load(&app, &files("ada", None)).await;
            assert_eq!(held(&pool).await, before, "{change}");
            assert_eq!(done.shared_bills.as_ref().unwrap().said, "before", "{change}");
            assert_eq!(open(&pool).await.as_deref(), Some("file_missing"), "{change}");
        }
    }
}

/// Staff replaced the parts a file brought from the first of this month on, the next file was unclear about them, and the last
/// ones have no file about shared bills. Nothing is left then of what the files once said.
async fn replaced_after_an_unclear_file(it: &Move) -> Import {
    let app = &it.lead.app;
    for change in [
        "UPDATE billing.split SET ends_on = date_trunc('month', platform.today(NULL))::date - 1, version = version + 1",
        MADE_HERE,
        "UPDATE billing.split SET starts_on = date_trunc('month', starts_on)::date WHERE ends_on IS NULL",
    ] {
        sqlx::query(change).execute(&app.pool).await.unwrap();
    }
    let before = held(&app.pool).await;
    // The parts are a cent short of the price.
    load(app, &files("ada", Some("S1,M1,ada,,amount,40.00,USD,\nS2,M1,,quayside,amount,88.99,USD,\n"))).await;
    let told: Option<Value> =
        sqlx::query_scalar("SELECT told FROM platform.payers_told WHERE source = 'old' AND membership_key = 'M1'").fetch_one(&app.pool).await.unwrap();
    assert_eq!(told, None);

    let last = load(app, &files("ada", None)).await;
    assert_eq!((held(&app.pool).await, last.shared_bills.as_ref().unwrap().said.as_str()), (before, "nobody"));
    assert_eq!(open(&app.pool).await.as_deref(), Some("not_said"), "a person has to say who shares");
    let who = it.sees(&format!("{}/who-pays", it.path)).await;
    let m = who["memberships"].as_array().unwrap().iter().find(|m| m["old_id"] == "M1").unwrap();
    assert_eq!(m["import"], json!([{ "payer": "Ada Moss", "amount_minor": 12_900 }]));
    assert_eq!(m["harbor"], json!([{ "payer": "Ada Moss", "amount_minor": 8_900 }, { "payer": "Cleo Hart", "amount_minor": 4_000 }]));
    assert!(m["reason"].is_null(), "{m}");
    // That nobody shares is not enough.
    it.does("POST", &format!("/v1/imports/{}/nobody-shares", last.id), json!({ "name": "Rosa Hale" })).await;
    assert_eq!(open(&app.pool).await, None);
    last
}

/// Refused until somebody gives a reason for this one membership, and Harbor may charge nobody.
async fn waits_for_a_reason(it: &Move, no: &Reply) {
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    let why = no.body["detail"].as_str().unwrap();
    assert!(why.contains("do not agree on who pays") && why.contains("M1"), "{why}");
    assert_eq!((may_be_charged(it).await, asked(&it.lead.app.pool).await), (0, vec![]));
}

async fn may_be_charged(it: &Move) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM billing.account a WHERE platform.may_charge(a.club_id, a.person_id)").fetch_one(&it.lead.app.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_switch_while_it_is_open_which_payer_is_right(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let it = Move::of(&app).await;
    for gate in ["data", "billing", "payments", "staff", "back"] {
        it.does("PUT", &format!("{}/gates/{gate}/pass", it.path), json!({ "reason": "This is only a test club." })).await;
    }
    replaced_after_an_unclear_file(&it).await;
    let no = it.lead.send("POST", &format!("{}/turns", it.path), Some(json!({ "what": "club" }))).await;
    waits_for_a_reason(&it, &no).await;

    let turn = it.begun().await;
    it.confirmed(&turn, &files("ada", None), None).await;
    assert_eq!(bills(&app).await, is(&[("Ada", 8_900), ("Cleo", 16_900)]), "both memberships once, as they stand in Harbor");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn harbor_charges_nobody_while_it_is_open_which_payer_is_right(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let it = Move::of(&app).await;
    let turn = it.begun().await;
    it.off(&turn).await;
    let last = replaced_after_an_unclear_file(&it).await;
    it.settles(&turn, None).await;
    waits_for_a_reason(&it, &it.confirms(&turn, last.id).await).await;
    let w = desk(&app).await;
    w.billed().await;
    assert_eq!((asked(&pool).await, w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await), (vec![], 0));

    it.answers().await;
    let yes = it.confirms(&turn, last.id).await;
    assert_eq!(yes.status, StatusCode::OK, "{}", yes.body);
    assert!(may_be_charged(&it).await > 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_file_ends_changes_or_doubles_a_part_made_in_harbor(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", None)).await;
    let (own, _) = export::folder(&pool).await.unwrap();
    sqlx::query(MADE_HERE).execute(&pool).await.unwrap();
    let before = held(&pool).await;

    let done = load(&app, &files("ada", None)).await;
    assert_eq!((held(&pool).await, done.shared_bills.as_ref().unwrap().said.as_str()), (before.clone(), "nobody"));
    // The same payer again, and somebody else.
    for rows in ["S1,M1,cleo,,amount,40.00,USD,\nS2,M1,ada,,rest,,,\n", "S1,M1,,quayside,percent,,,50\nS2,M1,ada,,rest,,,\n"] {
        let done = load(&app, &files("ada", Some(rows))).await;
        assert_eq!(held(&pool).await, before, "{rows}");
        let told = problems(&pool, &done).await;
        assert!(told.iter().any(|p| p.0 == "refused" && p.2.contains("Make this change in Harbor")), "{rows}: {told:?}");
    }
    // Harbor's own export from before it was shared.
    let done = run_folder(&app, &own, "own", false, &actor()).await.unwrap();
    assert_eq!((held(&pool).await, done.shared_bills.as_ref().unwrap().said.as_str()), (before, "file"));
    let told = problems(&pool, &done).await;
    assert!(!told.iter().any(|p| p.2.contains("when they were loaded before")), "{told:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_next_load_never_keeps_an_old_part(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let same = held(&pool).await;
    load(&app, &files("ada", Some(THREE))).await;
    assert_eq!(held(&pool).await, same, "the same files change nothing");

    // Changed, dropped, another kind of part, another order, and nobody else any more.
    for (payer, rows, parts) in [
        ("ada", "S1,M1,ada,,rest,,,\nS2,M1,ben,,percent,,,50\n", 1),
        ("ada", "S1,M1,ada,,rest,,,\nS3,M1,,quayside,percent,,,33.33\n", 1),
        ("ada", "S4,M1,ben,,amount,100.00,USD,\nS2,M1,,quayside,percent,,,50\nS1,M1,ada,,amount,-0.01,USD,\n", 0),
        ("ada", "S3,M1,,quayside,rest,,,\nS1,M1,ada,,amount,40.00,USD,\n", 2),
        ("ada", "S9,M2,cleo,,rest,,,\n", 0),
        ("ada", "S1,M1,ada,,rest,,,\nS2,M1,ben,,amount,40.00,USD,\n", 1),
        // The very same rows, and now Ada is not the one who pays what is left by default.
        ("ben", "S1,M1,ada,,rest,,,\nS2,M1,ben,,amount,40.00,USD,\n", 2),
    ] {
        let done = load(&app, &files(payer, Some(rows))).await;
        let refused = problems(&pool, &done).await.iter().any(|p| p.0 == "refused");
        if refused {
            assert!(!agrees(&done), "{rows}");
            continue;
        }
        assert!(agrees(&done), "{rows}: {:?}", done.reconcile);
        let n: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM billing.split) + (SELECT count(*) FROM memberships.membership_share)")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, parts, "{rows}");
    }
    switch(&app, &files("ben", Some("S1,M1,ada,,rest,,,\nS2,M1,ben,,amount,40.00,USD,\n"))).await;
    assert_eq!(bills(&app).await, is(&[("Ada", 8_900), ("Ben", 4_000), ("Cleo", 12_900)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn old_files_change_nothing_about_who_harbor_bills(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    switch(&app, &files("ada", Some(THREE))).await;
    let before = held(&pool).await;
    let other = "S1,M1,ada,,rest,,,\nS2,M1,ben,,percent,,,50\n";
    for payers in [Some(other), Some("S9,M2,cleo,,rest,,,\n"), None] {
        let done = load(&app, &files("ada", payers)).await;
        assert_eq!(held(&pool).await, before, "{payers:?}");
        if payers == Some(other) {
            assert!(done.counts.iter().find(|c| c.file == "membership_payers").unwrap().held > 0, "what was left alone is counted");
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_billed_before_somebody_says_that_harbor_charges(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let w = desk(&app).await;
    let run = w.billed().await;
    assert_eq!(asked(&pool).await, []);
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, 0);
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    let listed: Vec<&str> = check["listed"].as_array().unwrap().iter().map(|l| l["reason"].as_str().unwrap()).collect();
    assert!(!listed.is_empty() && listed.iter().all(|why| *why == "other_system"), "{check}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_somebody_changed_in_harbor_stays(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    sqlx::query("UPDATE billing.split SET amount_minor = 5000, version = version + 1 WHERE amount_minor = 4000").execute(&pool).await.unwrap();
    let before = held(&pool).await;
    let done = load(&app, &files("ada", Some("S1,M1,ada,,rest,,,\nS2,M1,ben,,percent,,,50\nS5,M1,,quayside,amount,1.00,USD,\n"))).await;
    assert_eq!(held(&pool).await, before);
    assert!(problems(&pool, &done).await.iter().any(|p| p.0 == "refused" && p.2.contains("Make this change in Harbor")));
    assert!(!agrees(&done), "somebody has to look at it");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_agreement_bills_what_the_files_say(pool: PgPool) {
    let app = app(pool.clone());
    let done = load(&app, &files("ada", Some("S1,M1,,quayside,percent,,,33.33\nS2,M1,ada,,rest,,,\n"))).await;
    assert!(agrees(&done), "{:?}", done.reconcile);
    let agreements: i64 = sqlx::query_scalar("SELECT count(*) FROM memberships.membership_share").fetch_one(&pool).await.unwrap();
    assert_eq!(agreements, 1);
    switch(&app, &files("ada", Some("S1,M1,,quayside,percent,,,33.33\nS2,M1,ada,,rest,,,\n"))).await;
    assert_eq!(bills(&app).await, is(&[("Ada", 8_601), ("Cleo", 12_900), ("Quayside Books", 4_299)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn that_nobody_shares_is_said_by_a_person_and_not_against_the_files(pool: PgPool) {
    let app = app(pool.clone());
    let client = common::someone(&app, &["imports.run"]).await;
    let say = async |id: Uuid, name: &str| client.send("POST", &format!("/v1/imports/{id}/nobody-shares"), Some(json!({ "name": name }))).await;
    assert_eq!(open(&pool).await.as_deref(), Some("no_import"));
    let first = load(&app, &files("ada", None)).await;
    assert_eq!(open(&pool).await.as_deref(), Some("not_said"));
    assert_eq!(say(first.id, "  ").await.status, StatusCode::UNPROCESSABLE_ENTITY);

    sqlx::query("UPDATE platform.import_batch SET shares = '{\"said\": \"nobody\", \"against\": [\"M1\"]}'").execute(&pool).await.unwrap();
    let no = say(first.id, "Ada Moss").await;
    assert_eq!(no.status, StatusCode::CONFLICT);
    assert!(no.body["detail"].as_str().unwrap().contains("M1"), "{}", no.body);
    assert_eq!(open(&pool).await.as_deref(), Some("shown"));

    let next = load(&app, &files("ada", None)).await;
    assert_eq!(say(first.id, "Ada Moss").await.status, StatusCode::CONFLICT, "there are newer files");
    let yes = say(next.id, "Ada Moss").await;
    assert_eq!(yes.status, StatusCode::OK, "{}", yes.body);
    let said = &yes.body["shared_bills"]["nobody_shares"];
    assert_eq!(said["name"], "Ada Moss");
    assert!(said["signed_in"].as_str().is_some_and(|s| !s.is_empty()), "and the account that was signed in: {said}");
    assert_eq!(open(&pool).await, None);

    let with_file = load(&app, &files("ada", Some(THREE))).await;
    assert_eq!(open(&pool).await, None);
    assert_eq!(say(with_file.id, "Ada Moss").await.status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_went_back_brings_new_parts_and_keeps_what_was_billed(pool: PgPool) {
    let app = app(pool.clone());
    load(&app, &files("ada", Some(THREE))).await;
    let to_harbor = Move::of(&app).await;
    let turn = to_harbor.switched(&files("ada", Some(THREE))).await;
    let first = bills(&app).await;
    let (parts, before) = (held(&pool).await, ledger(&pool).await);
    let (day, last) = month();
    // The other system knows how far Harbor billed, and says something else about who pays.
    let theirs = |payer: &str, rows: &str| {
        let mut f = files(payer, Some(rows));
        let text = String::from_utf8(f["memberships.csv"].clone()).unwrap();
        f.insert("memberships.csv".into(), text.replace(&(day - Days::new(1)).to_string(), &last.to_string()).into_bytes());
        f
    };
    let other = theirs("cleo", "S1,M1,ada,,amount,10.00,USD,\nS2,M1,ben,,percent,,,50\nS4,M1,cleo,,rest,,,\n");
    run_folder(&app, &other, "files", true, &actor()).await.unwrap();
    assert_eq!(held(&pool).await, parts, "Harbor charges this club");

    to_harbor.back(&turn).await;
    let done = run_folder(&app, &other, "files", true, &actor()).await.unwrap();
    assert!(agrees(&done), "{:?} {:?}", done.reconcile, problems(&pool, &done).await);
    assert_ne!(held(&pool).await, parts);
    assert_eq!(to_harbor.deals_with_changes(&turn).await, ["balances added 3225", "debts added 5675"], "what is still owed to Harbor");
    to_harbor.switched(&other).await;
    let w = desk(&app).await;
    let again = w.looked(false).await;
    let asks: i64 =
        sqlx::query_scalar("SELECT count(*) FROM billing.run_item WHERE run_id = $1 AND total_minor <> 0").bind(again).fetch_one(&pool).await.unwrap();
    assert_eq!(asks, 0, "this month was billed before it went back");
    w.sound().await;
    assert_eq!((ledger(&pool).await, asked(&pool).await), (before, first), "what was billed before stays with whoever was billed");
}

/// What everybody owes, paid and has as credit, by the ledger.
async fn ledger(pool: &PgPool) -> Vec<(String, String, i64)> {
    sqlx::query_as(
        "SELECT coalesce(p.first_name, c.name), e.ledger_code, sum(e.amount_minor)::bigint FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id GROUP BY 1, 2 ORDER BY 1, 2",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_somebody_owes_or_paid_never_moves_to_somebody_else(pool: PgPool) {
    let app = app(pool.clone());
    billed_here_before(&app, &files("ada", Some(THREE))).await;
    load(&app, &files("ada", Some(THREE))).await;
    let first = bills(&app).await;
    let (parts, before) = (held(&pool).await, ledger(&pool).await);
    assert!(before.iter().any(|l| l.0 == "Ben" && l.1 == "receivable" && l.2 == 3_225), "Ben could not be charged and owes his part: {before:?}");
    // Other parts, nobody else any more, no file, and another payer of the membership, each also over what is here.
    for (payer, rows) in [
        ("ada", Some("S1,M1,ada,,rest,,,\nS2,M1,ben,,percent,,,50\n")),
        ("ada", Some("S9,M2,cleo,,rest,,,\n")),
        ("ada", None),
        ("cleo", Some("S2,M1,ben,,percent,,,50\nS4,M1,cleo,,rest,,,\n")),
        ("ada", Some(THREE)),
    ] {
        for overwrite in [false, true] {
            let done = run_folder(&app, &files(payer, rows), "files", overwrite, &actor()).await.unwrap();
            assert_eq!(done.state, "done", "{:?}", done.failure);
            assert_eq!(held(&pool).await, parts, "{payer} {rows:?} {overwrite}");
            let told = problems(&pool, &done).await;
            let named = told.iter().any(|p| p.2.contains("The files say something else about who pays"));
            assert_eq!(named, rows.is_some_and(|r| r != THREE), "{payer} {rows:?}: {told:?}");
            // The next run would put right what it finds billed to the wrong person.
            let w = desk(&app).await;
            w.billed().await;
            w.sound().await;
            assert_eq!(ledger(&pool).await, before, "{payer} {rows:?} {overwrite}");
            assert_eq!(asked(&pool).await, first);
        }
    }
}

/// Hands over files that nobody has looked at yet.
async fn sent(app: &App, files: &Folder) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.import_batch (id, name, state, started_by, counts) VALUES ($1, 'files', 'checking', $2, '[]')")
        .bind(id)
        .bind(actor())
        .execute(&app.pool)
        .await
        .unwrap();
    for (n, (name, bytes)) in files.iter().enumerate() {
        let key = format!("imports/{id}/{n}");
        app.files.put(&key, bytes.clone()).await.unwrap();
        sqlx::query("INSERT INTO platform.import_file (batch_id, name, object_key, size_bytes) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(name)
            .bind(key)
            .bind(bytes.len() as i64)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    id
}

/// Begins to load and stops after so many saves, as when the program is killed.
async fn stopped(app: &App, files: &Folder, saves: usize) -> Uuid {
    let id = sent(app, files).await;
    imports::check(app, id).await.unwrap();
    // The person who sent the files looked at them and pressed load.
    let begin = "UPDATE platform.import_batch SET state = 'loading', allowed_by = started_by WHERE id = $1 AND state = 'ready'";
    let n = sqlx::query(begin).bind(id).execute(&app.pool).await.unwrap();
    assert_eq!(n.rows_affected(), 1);
    for _ in 0..saves {
        assert!(!imports::load(app, id, Some(Instant::now())).await.unwrap(), "there is more to load");
    }
    id
}

async fn act(w: &World, run: Uuid, action: &str) -> StatusCode {
    let version: i32 = sqlx::query_scalar("SELECT version FROM billing.run WHERE id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
    send(&w.desk, "POST", &format!("/v1/billing/runs/{run}"), json!({ "action": action }), Some(version.into())).await.status
}

/// Tries to bill the month while an import is open. Nobody may get a bill, and everybody is on the list with the reason.
async fn nobody_is_billed(w: &World, run: Uuid) {
    assert_eq!(act(w, run, "start").await, StatusCode::CONFLICT);
    sqlx::query("UPDATE billing.run SET state = 'paused' WHERE id = $1").bind(run).execute(&w.pool).await.unwrap();
    assert_eq!(act(w, run, "resume").await, StatusCode::CONFLICT);
    // Nor when the run waited for the payment provider, and somebody says that it accepts the club again.
    sqlx::query("UPDATE billing.run SET refused = true WHERE id = $1").bind(run).execute(&w.pool).await.unwrap();
    sqlx::query("INSERT INTO billing.provider_refusal (id, provider_account_id, said) SELECT gen_random_uuid(), id, 'no' FROM billing.provider_account")
        .execute(&w.pool)
        .await
        .unwrap();
    let again = format!("/v1/clubs/{}/billing/works-again", w.club);
    assert_eq!(w.get(&again).await["runs"][0]["run_id"], json!(run));
    let no = w.ask("POST", &again, json!({ "runs": [run] })).await;
    assert_eq!((no.status, no.body["detail"].as_str()), (StatusCode::CONFLICT, Some(imports::HALF_WRITTEN)));
    sqlx::query("DELETE FROM billing.provider_refusal").execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.run SET refused = false WHERE id = $1").bind(run).execute(&w.pool).await.unwrap();
    // As if it had been started a moment before the import.
    sqlx::query("UPDATE billing.run SET state = 'ready' WHERE id = $1").bind(run).execute(&w.pool).await.unwrap();
    w.say_start(run).await;
    assert!(harbor::billing::runs::bill(&w.app, run, None).await.unwrap());
    let items: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT state, note FROM billing.run_item WHERE run_id = $1").bind(run).fetch_all(&w.pool).await.unwrap();
    assert!(!items.is_empty());
    assert!(items.iter().all(|(state, note)| state == "held" && note.as_deref() == Some(imports::HALF_WRITTEN)), "{items:?}");
    assert_eq!(asked(&w.pool).await, []);
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, 0);
    let ask = json!({ "club_id": w.club, "month": month().0, "compare": false });
    assert_eq!(w.ask("POST", "/v1/billing/runs", ask).await.status, StatusCode::CONFLICT, "and no other month is worked out");
}

async fn open_for_billing(w: &World) -> bool {
    !imports::half_written(&mut w.pool.acquire().await.unwrap(), w.club).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_that_stopped_before_the_payers_bills_nobody(pool: PgPool) {
    let app = app(pool.clone());
    billed_here_before(&app, &files("ada", Some(THREE))).await;
    // Clubs, people, companies, plans and memberships are saved. Who shares them is not.
    let id = stopped(&app, &files("ada", Some(THREE)), 5).await;
    let count = async |sql: &'static str| sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await.unwrap();
    assert_eq!((count("SELECT count(*) FROM memberships.membership").await, count("SELECT count(*) FROM billing.split").await), (2, 0));
    let w = desk(&app).await;
    assert!(!open_for_billing(&w).await);

    // A month that is worked out anyway fails, and one that saw the same half does not bill.
    let run = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.run (id, club_id, kind, period_start, period_end, created_by) VALUES ($1, $2, 'bill', $3, $4, $5)")
        .bind(run)
        .bind(w.club)
        .bind(month().0)
        .bind(month().1)
        .bind(actor())
        .execute(&pool)
        .await
        .unwrap();
    harbor::billing::runs::preview(&app, run).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM billing.run WHERE id = $1").bind(run).fetch_one(&pool).await.unwrap();
    assert_eq!(state, "failed");
    sqlx::query("UPDATE platform.import_batch SET half_written = false").execute(&pool).await.unwrap();
    let run = w.looked(false).await;
    let whole: i64 = sqlx::query_scalar("SELECT max(net_minor)::bigint FROM billing.run_item WHERE run_id = $1").bind(run).fetch_one(&pool).await.unwrap();
    assert_eq!(whole, 12_900, "this preview would ask Ada for everything");
    sqlx::query("UPDATE platform.import_batch SET half_written = true, state = 'failed'").execute(&pool).await.unwrap();
    nobody_is_billed(&w, run).await;

    sqlx::query("UPDATE platform.import_batch SET state = 'loading'").execute(&pool).await.unwrap();
    assert!(imports::load(&app, id, None).await.unwrap());
    assert!(open_for_billing(&w).await);
    assert_eq!(bills(&app).await, is(&[("Ada", 4_000), ("Ben", 3_225), ("Cleo", 12_900), ("Quayside Books", 5_675)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_that_begins_after_the_preview_bills_nobody(pool: PgPool) {
    let app = app(pool.clone());
    billed_here_before(&app, &files("ada", Some(THREE))).await;
    load(&app, &files("ada", Some(THREE))).await;
    let w = desk(&app).await;
    let run = w.looked(false).await;
    let other = files("ada", Some("S1,M1,ada,,rest,,,\nS2,M1,ben,,amount,100.00,USD,\n"));
    allowed(&app, &other).await;
    let id = stopped(&app, &other, 1).await;
    nobody_is_billed(&w, run).await;
    assert!(imports::load(&app, id, None).await.unwrap());
    assert_eq!(bills(&app).await, is(&[("Ada", 2_900), ("Ben", 10_000), ("Cleo", 12_900)]));
}

/// Next month is billed in the other system already. The files say so before the switch, in the last ones after it, or once Harbor charges.
async fn next_month_is_paid_over_there(pool: PgPool, when: &str) {
    let app = app(pool.clone());
    let (first, last) = month();
    let next = (first + Months::new(1), first + Months::new(2) - Days::new(1));
    let upto = |day: NaiveDate| {
        let mut f = files("ada", None);
        let text = String::from_utf8(f["memberships.csv"].clone()).unwrap();
        f.insert("memberships.csv".into(), text.replace(&(first - Days::new(1)).to_string(), &day.to_string()).into_bytes());
        f
    };
    let (now, ahead) = (upto(last), upto(next.1));
    load(&app, if when == "before" { &ahead } else { &now }).await;
    let it = Move::of(&app).await;
    if when != "later" {
        it.switched_and(&ahead, Some(next.1)).await;
        run_of(&app, next.0).await;
        assert_eq!((asked(&pool).await, desk(&app).await.provider_took().await), (is(&[]), 0));
        return;
    }
    it.switched_and(&now, None).await;
    let w = desk(&app).await;
    let list = format!("/v1/billing/said-paid?club_id={}", w.club);
    assert_eq!(w.get(&list).await["count"], 0, "the files of the switch agree with Harbor");
    // Read twice, and asked about once.
    for source in ["later", "again"] {
        let i = run_folder(&app, &ahead, source, false, &actor()).await.unwrap();
        let c = i.counts.iter().find(|c| c.file == "memberships").unwrap();
        assert_eq!((c.held, c.updated), (2, 0), "{c:?}");
    }
    let said = w.get(&list).await;
    assert_eq!((&said["count"], &said["days"][0]["paid_to"], &said["days"][0]["not_billed"]), (&json!(2), &json!(next.1), &json!(true)), "{said}");
    let run = w.looked_at(next.0, false).await;
    let seen = w.get(&format!("/v1/billing/runs/{run}")).await;
    assert!(seen["total_minor"] == 0 && seen["not_billed_payers"].as_i64() > Some(0), "{seen}");
    let second = with_person(&app, EVERYTHING).await;
    let path = format!("/v1/billing/runs/{run}");
    let r = send(&second, "POST", &path, json!({ "action": "approve" }), seen["version"].as_i64()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let no = send(&w.desk, "POST", &path, json!({ "action": "start", "first": 1 }), r.body["version"].as_i64()).await;
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    assert_eq!((asked(&pool).await, w.provider_took().await), (is(&[]), 0));

    let ids: Vec<&Value> = said["days"].as_array().unwrap().iter().map(|d| &d["id"]).collect();
    let yes = json!({ "ids": ids, "harbor_is_right": true, "reason": "They never took it" });
    w.done("POST", &format!("/v1/clubs/{}/billing/said-paid", w.club), yes).await;
    run_folder(&app, &ahead, "and again", false, &actor()).await.unwrap();
    assert_eq!(w.get(&list).await["count"], 0, "an answer stays an answer");
    assert_eq!(act(&w, run, "drop").await, StatusCode::OK);
    run_of(&app, next.0).await;
    assert_ne!(asked(&pool).await, is(&[]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn next_month_paid_over_there_said_before_the_switch(pool: PgPool) {
    next_month_is_paid_over_there(pool, "before").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn next_month_paid_over_there_said_by_the_last_files(pool: PgPool) {
    next_month_is_paid_over_there(pool, "last").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn next_month_paid_over_there_said_once_harbor_charges(pool: PgPool) {
    next_month_is_paid_over_there(pool, "later").await;
}
