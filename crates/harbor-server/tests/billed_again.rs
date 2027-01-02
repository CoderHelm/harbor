//! No file makes Harbor bill days a second time, and none that a program sends changes what somebody pays.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::time::Duration;

use adyen_help::moved;
use axum::http::StatusCode;
use billing_help::{World, ago, club, membership, month, send, world};
use chrono::{Days, Months, NaiveDate};
use common::{Client, actor, app, folder, with_key, with_person};
use harbor::app::Job;
use harbor::billing::{debts, runs, said_paid, stops};
use harbor::imports::{Counts, Import, run_folder, zip_up};
use harbor_core::check::Folder;
use harbor_core::membership::What;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const MONTH: i64 = 12_900;
const ALL: &[&str] = &["imports.run", "people.read", "billing.read", "billing.write", "billing.refund", "settings.manage"];

/// One membership of a file.
#[derive(Clone)]
struct Row {
    id: &'static str,
    /// Who pays.
    payer: &'static str,
    /// Who is covered.
    person: &'static str,
    starts: NaiveDate,
    billed: String,
}

fn joined() -> NaiveDate {
    month().0 - Months::new(5)
}

/// The end of last month, which is how far the old system billed.
fn before() -> NaiveDate {
    month().0 - Days::new(1)
}

fn row(id: &'static str, billed: impl ToString) -> Row {
    Row { id, payer: "Pa0", person: "Pa0", starts: joined(), billed: billed.to_string() }
}

fn files(rows: &[Row], more: &[(&str, String)]) -> Folder {
    let mut memberships = String::from("id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n");
    let mut covered = String::from("id,membership_id,person_id\n");
    for r in rows {
        memberships += &format!("{},La,Ca,{},active,{},{},129.00,USD\n", r.id, r.payer, r.starts, r.billed);
        covered += &format!("MP{},{},{}\n", r.id.trim_start_matches('M'), r.id, r.person);
    }
    let mut all = vec![
        ("clubs", "id,name,time_zone,currency,country\nCa,Tidewater a,America/New_York,USD,US\n".to_string()),
        (
            "people",
            "id,first_name,last_name,birth_date\nPa0,Ada0,Mossa,1980-02-03\nK1,Ben,Mossa,2016-05-06\nK2,Cleo,Mossa,2018-07-08\nN1,Di,Reed,1990-04-05\n".into(),
        ),
        ("plans", "id,name,billing_cadence\nLa,One Club,monthly\n".into()),
        ("memberships", memberships),
        ("membership_people", covered),
    ];
    all.extend(more.iter().cloned());
    folder(&all.iter().map(|(n, t)| (*n, t.as_str())).collect::<Vec<_>>())
}

async fn load(w: &World, files: &Folder, overwrite: bool) -> Import {
    let done = run_folder(&w.app, files, "again", overwrite, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let proof = done.reconcile.as_ref().unwrap();
    let refused = |rows: &[Counts]| rows.iter().map(|c| c.refused).sum::<i64>();
    assert_eq!(proof.files.iter().map(|f| f.unaccounted).sum::<i64>(), 0, "every row is counted, also a refused one");
    assert_eq!(proof.files.iter().map(|f| f.refused).sum::<i64>(), refused(&done.counts));
    done
}

fn memberships(i: &Import) -> &Counts {
    i.counts.iter().find(|c| c.file == "memberships").unwrap()
}

/// What the import says about its memberships, by number.
async fn said(w: &World, i: &Import) -> Vec<(String, String)> {
    sqlx::query_as("SELECT source_key, message FROM platform.import_problem WHERE batch_id = $1 AND file = 'memberships' AND severity = 'refused' ORDER BY 1")
        .bind(i.id)
        .fetch_all(&w.pool)
        .await
        .unwrap()
}

/// Bills this month once more, and holds the books against what the provider took.
async fn took(w: &World) -> i64 {
    w.billed().await;
    w.sound().await;
    w.provider_took().await
}

async fn a_day_that_goes_back(pool: PgPool, billed: bool, overwrite: bool, day: String) {
    let w = world(app(pool), &["good"]).await;
    if billed {
        assert_eq!(took(&w).await, MONTH);
    }
    let i = load(&w, &files(&[row("Ma0", &day)], &[]), overwrite).await;
    let c = memberships(&i);
    if c.kept == 0 {
        let until = if billed { month().1 } else { before() };
        let said = said(&w, &i).await;
        assert_eq!((said.len(), said[0].0.as_str(), c.refused), (1, "Ma0", 1));
        let why = match day.as_str() {
            "" => "billed_through is empty".to_string(),
            "never" => "billed_through says never".to_string(),
            _ => format!("billed up to {until}"),
        };
        assert!(said[0].1.contains(&why) && (["", "never"].contains(&day.as_str()) || said[0].1.contains("give the member a credit")), "{said:?}");
        // The club cannot be taken for ready while it is out.
        let ready = w.get(&format!("/v1/clubs/{}/moving/ready", w.club)).await;
        assert!(ready["blockers"].as_array().unwrap().iter().any(|b| b["problem"] == "rows_refused"), "{ready}");
    }
    assert_eq!(took(&w).await, MONTH);
}

macro_rules! goes_back { ($($name:ident $billed:expr, $overwrite:expr, $day:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { a_day_that_goes_back(pool, $billed, $overwrite, $day).await }
)* } }
goes_back! {
    an_earlier_last_day_after_a_run true, true, (before() - Months::new(1)).to_string();
    an_earlier_last_day_after_a_run_is_kept_as_harbor_has_it true, false, (before() - Months::new(1)).to_string();
    an_earlier_last_day_before_the_first_run false, false, (before() - Months::new(1)).to_string();
    no_last_day_after_a_run true, true, String::new();
    no_last_day_before_the_first_run false, false, String::new();
    never_billed_after_a_run true, true, "never".into();
    never_billed_before_the_first_run false, false, "never".into();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_later_start_does_not_open_days_again(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    for day in [String::new(), "never".into(), month().1.to_string()] {
        let later = Row { starts: month().0 + Days::new(9), ..row("Ma0", day) };
        load(&w, &files(&[later], &[]), true).await;
        assert_eq!(took(&w).await, MONTH);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_changes_no_billed_day_still_comes_in(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let (first, last) = month();
    let mut freezes = "id,membership_id,starts_on,ends_on\n".to_string();
    for (id, from, to) in [("F1", first, last), ("F2", first - Months::new(4), first - Months::new(3))] {
        freezes += &format!("{id},Ma0,{from},{to}\n");
        let i = load(&w, &files(&[row("Ma0", last)], &[("freezes", freezes.clone())]), true).await;
        assert_eq!(i.counts.iter().map(|c| c.refused).sum::<i64>(), 0);
        assert_eq!(took(&w).await, MONTH);
    }
    // Paid ahead over there, by one month. Harbor would leave a month out, so somebody has to say yes first.
    let i = load(&w, &files(&[row("Ma0", last + Months::new(1))], &[]), true).await;
    assert_eq!((memberships(&i).refused, memberships(&i).updated), (1, 0));
    assert_eq!(took(&w).await, MONTH);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_membership_says_how_far_it_is_billed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let today = harbor::billing::settings::today("America/New_York");
    let new = |id, person, starts: NaiveDate, billed: String| Row { payer: "N1", person, starts, ..row(id, billed) };
    let all = [
        row("Ma0", month().1),
        new("Mn1", "N1", joined(), String::new()),
        new("Mn2", "K1", joined(), before().to_string()),
        new("Mn3", "K2", today, "never".into()),
    ];
    let i = load(&w, &files(&all, &[]), true).await;
    let said = said(&w, &i).await;
    let why = |n: usize, text: &str| assert!(said[n].1.contains(text), "{said:?}");
    assert_eq!((said.len(), memberships(&i).created), (3, 0));
    why(0, "billed_through is empty");
    why(1, "Harbor would charge for One Club of Ben Mossa");
    why(2, "Harbor would charge for One Club of Cleo Mossa");
    let days: Vec<_> = memberships(&i).waiting.iter().map(|d| (d.number.as_str(), d.billed_through)).collect();
    assert_eq!(days, [("Mn2", Some(before())), ("Mn3", None)]);
}

/// The way of a file through the API, up to the check.
async fn sent(w: &World, who: &Client, files: &Folder) -> (Uuid, Value) {
    let zip = zip_up(files).unwrap();
    let started = send(who, "POST", "/v1/imports", json!({ "files": [{ "name": "move.zip", "size": zip.len() }] }), None).await;
    assert_eq!(started.status, StatusCode::CREATED, "{}", started.body);
    let id: Uuid = started.body["id"].as_str().unwrap().parse().unwrap();
    w.app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();
    assert_eq!(send(who, "POST", &format!("/v1/imports/{id}/check"), json!({}), None).await.status, StatusCode::ACCEPTED);
    (id, checked(w, who, id).await)
}

async fn checked(w: &World, who: &Client, id: Uuid) -> Value {
    crate::common::program(&w.app).await.run(Job::Check(id), None).await.unwrap();
    let ready = who.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!(ready["state"], "ready", "{ready}");
    ready["preview"].as_array().unwrap().iter().find(|c| c["file"] == "memberships").cloned().unwrap_or_default()
}

/// Says that Harbor charges for everything that waits, and that none of it is another one.
async fn allowed(w: &World, who: &Client, id: Uuid, counts: &Value) -> Value {
    let choices: Vec<Value> =
        counts["waiting"].as_array().unwrap().iter().map(|d| json!({ "number": d["number"], "other": d["other"], "same": false })).collect();
    let r = send(who, "POST", &format!("/v1/imports/{id}/arrivals"), json!({ "choices": choices }), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    checked(w, who, id).await
}

/// Number, the other number, who, and how much.
fn waiting(counts: &Value) -> Vec<(&str, Option<&str>, &str, i64)> {
    let mut all: Vec<_> = counts["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["number"].as_str().unwrap(), d["other"].as_str(), d["person"].as_str().unwrap(), d["amount_minor"].as_i64().unwrap()))
        .collect();
    all.sort();
    all
}

/// Loads what was looked at, whatever was left out of it.
async fn put_in(w: &World, who: &Client, id: Uuid) {
    let sum = who.get(&format!("/v1/imports/{id}")).await.body["files_sum"].clone();
    let r = send(who, "POST", &format!("/v1/imports/{id}/load"), json!({ "overwrite": true, "files_sum": sum }), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    assert_eq!(who.get(&format!("/v1/imports/{id}")).await.body["state"], "done");
}

async fn loaded(w: &World, who: &Client, id: Uuid) -> Value {
    loaded_and(w, who, id, true).await
}

/// The same, where the money of the files and of Harbor may differ.
async fn loaded_and(w: &World, who: &Client, id: Uuid, agrees: bool) -> Value {
    let load = format!("/v1/imports/{id}/load");
    // Another currency than the club's is looked at by itself, before anything is loaded.
    let other = who.get(&format!("/v1/imports/{id}")).await.body["other_currency"] != json!([]);
    if other {
        let r = send(who, "POST", &load, json!({ "overwrite": true }), None).await;
        assert_eq!((r.status, &r.body["type"]), (StatusCode::CONFLICT, &json!("other_currency")), "{}", r.body);
    }
    let r = send(who, "POST", &load, json!({ "overwrite": true, "currencies_right": other }), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    let done = who.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!((&done["state"], &done["reconcile"]["agrees"]), (&json!("done"), &json!(agrees)), "{done}");
    done["counts"].as_array().unwrap().iter().find(|c| c["file"] == "memberships").cloned().unwrap_or_default()
}

async fn asked_about(pool: PgPool) -> (World, Client, Uuid) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let who = with_person(&w.app, ALL).await;
    // Only what is new, as a delivery of changes has it. The old number is not in it.
    let (id, counts) = sent(&w, &who, &files(&[row("Ma9", before())], &[])).await;
    let d = &counts["waiting"][0];
    assert_eq!(
        (&counts["refused"], &d["number"], &d["other"], &d["person"], &d["plan"]),
        (&json!(1), &json!("Ma9"), &json!("Ma0"), &json!("Ada0 Mossa"), &json!("One Club")),
        "{counts}"
    );
    (w, who, id)
}

fn choice(same: bool) -> Value {
    json!({ "choices": [{ "number": "Ma9", "other": "Ma0", "same": same }] })
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_number_stays_out_until_a_person_answers(pool: PgPool) {
    let (w, who, id) = asked_about(pool).await;
    let path = format!("/v1/imports/{id}/arrivals");
    let key = with_key(&w.app, ALL).await;
    assert_eq!(send(&key, "POST", &path, choice(true), None).await.status, StatusCode::FORBIDDEN);
    let wrong = json!({ "choices": [{ "number": "Ma9", "other": "Ma7", "same": true }] });
    assert_eq!(send(&who, "POST", &path, wrong, None).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let counts = loaded(&w, &who, id).await;
    assert_eq!((&counts["created"], &counts["refused"]), (&json!(0), &json!(1)));
    assert_eq!(took(&w).await, MONTH);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_same_membership_takes_the_new_number(pool: PgPool) {
    let (w, who, id) = asked_about(pool).await;
    let r = send(&who, "POST", &format!("/v1/imports/{id}/arrivals"), choice(true), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    let counts = checked(&w, &who, id).await;
    assert_eq!((&counts["refused"], &counts["created"], &counts["waiting"]), (&json!(0), &json!(0), &json!([])), "{counts}");
    loaded(&w, &who, id).await;
    assert_eq!(w.text("SELECT source_key FROM platform.import_record WHERE file = 'memberships' AND $1::uuid IS NOT NULL").await, ["Ma9"]);
    assert_eq!(w.number("SELECT count(*) FROM memberships.membership WHERE club_id = $1").await, 1);
    let day: Option<NaiveDate> = sqlx::query_scalar("SELECT billed_through FROM memberships.membership").fetch_one(&w.pool).await.unwrap();
    assert_eq!(day, Some(month().1), "the later day stays");
    assert_eq!(took(&w).await, MONTH);
    // The next file has the new number alone, and nobody is asked again.
    let i = load(&w, &files(&[row("Ma9", month().1)], &[]), true).await;
    assert_eq!((memberships(&i).refused, memberships(&i).created), (0, 0));
    assert_eq!(took(&w).await, MONTH);
    assert_eq!(w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'import.same_membership' AND $1::uuid IS NOT NULL").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_membership_is_billed_beside_the_first(pool: PgPool) {
    let (w, who, id) = asked_about(pool).await;
    assert_eq!(send(&who, "POST", &format!("/v1/imports/{id}/arrivals"), choice(false), None).await.status, StatusCode::ACCEPTED);
    let counts = checked(&w, &who, id).await;
    assert_eq!((&counts["refused"], &counts["created"]), (&json!(0), &json!(1)), "{counts}");
    loaded(&w, &who, id).await;
    assert_eq!(took(&w).await, 2 * MONTH, "a person said that these are two");
    assert_eq!(took(&w).await, 2 * MONTH);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_numbers_in_one_file_are_asked_about_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let who = with_person(&w.app, ALL).await;
    let new = |id, billed: NaiveDate| Row { payer: "N1", person: "N1", ..row(id, billed) };
    let both = files(&[row("Ma0", month().1), new("Mx", before()), new("My", month().1)], &[]);
    let (id, counts) = sent(&w, &who, &both).await;
    assert_eq!(waiting(&counts), [("Mx", None, "Di Reed", MONTH), ("My", Some("Mx"), "Di Reed", MONTH)]);
    let same = json!({ "choices": [{ "number": "Mx", "same": false }, { "number": "My", "other": "Mx", "same": true }] });
    assert_eq!(send(&who, "POST", &format!("/v1/imports/{id}/arrivals"), same, None).await.status, StatusCode::ACCEPTED);
    let counts = checked(&w, &who, id).await;
    assert_eq!((&counts["created"], &counts["refused"], &counts["left"]), (&json!(1), &json!(0), &json!(1)), "{counts}");
    loaded(&w, &who, id).await;
    let day: Option<NaiveDate> = sqlx::query_scalar("SELECT m.billed_through FROM memberships.membership m JOIN platform.import_record r ON r.target_id = m.id AND r.file = 'memberships' WHERE r.source_key = 'Mx'")
        .fetch_one(&w.pool)
        .await
        .unwrap();
    assert_eq!(day, Some(month().1), "the later day of the two");
    assert_eq!(took(&w).await, MONTH);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_children_of_one_payer_are_two_people(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let who = with_person(&w.app, ALL).await;
    let child = |id, person| Row { person, ..row(id, before()) };
    let all = files(&[row("Ma0", month().1), child("Mk1", "K1"), child("Mk2", "K2")], &[]);
    let (id, counts) = sent(&w, &who, &all).await;
    assert_eq!(waiting(&counts), [("Mk1", None, "Ben Mossa", MONTH), ("Mk2", None, "Cleo Mossa", MONTH)]);
    allowed(&w, &who, id, &counts).await;
    assert_eq!(loaded(&w, &who, id).await["created"], 2);
    assert_eq!(took(&w).await, 3 * MONTH);
    // One of the two comes back under another number. That child is asked about, and not the other.
    let (id, counts) = sent(&w, &who, &files(&[child("Mk3", "K2")], &[])).await;
    assert_eq!(waiting(&counts), [("Mk3", Some("Mk2"), "Cleo Mossa", MONTH)]);
    loaded(&w, &who, id).await;
    assert_eq!(took(&w).await, 3 * MONTH);
}

/// A club that Harbor charges and has not billed yet. A load does not hand it back to the other system.
async fn new_ones_before_the_first_run(pool: PgPool, load_first: bool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let new = files(&[row("Ma0", before()), Row { person: "K1", ..row("Mk1", before()) }], &[]);
    let (mut id, mut counts) = sent(&w, &who, &new).await;
    if load_first {
        assert_eq!(loaded(&w, &who, id).await["refused"], 1);
        assert_eq!(w.number("SELECT count(*) FROM platform.run_by WHERE club_id = $1").await, 0, "who charges is as it was");
        (id, counts) = sent(&w, &who, &new).await;
    }
    assert_eq!(waiting(&counts), [("Mk1", None, "Ben Mossa", MONTH)]);
    allowed(&w, &who, id, &counts).await;
    assert_eq!(loaded(&w, &who, id).await["created"], 1);
    assert_eq!(w.number("SELECT count(*) FROM platform.run_by WHERE club_id = $1").await, 0, "who charges is as it was");
    assert_eq!(who.get(&format!("/v1/imports/{id}")).await.body["charged_there"], json!([]));
    assert_eq!(took(&w).await, 2 * MONTH, "both are charged, once each");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_load_and_then_an_answer_leave_who_charges_as_it_is(pool: PgPool) {
    new_ones_before_the_first_run(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_and_then_a_load_leave_who_charges_as_it_is(pool: PgPool) {
    new_ones_before_the_first_run(pool, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_move_with_the_name_of_a_club_harbor_charges_takes_nothing_over(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let on = month().1 + Days::new(20);
    let body = json!({ "name": "Tidewater a", "source": "old", "size": "small", "switch_on": on, "billing_day": 1, "lead": "Rosa" });
    assert_eq!(send(&who, "POST", "/v1/moves", body, None).await.status, StatusCode::CREATED);
    load(&w, &files(&[row("Ma0", before())], &[]), true).await;
    assert_eq!(w.number("SELECT count(*) FROM platform.run_by WHERE club_id = $1").await, 0);
    assert_eq!(took(&w).await, MONTH);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_club_stays_with_its_system_and_the_import_says_so(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let mut new = files(&[row("Mb0", before())], &[]);
    for name in ["clubs.csv", "memberships.csv"] {
        let text = String::from_utf8(new[name].clone()).unwrap().replace("Ca,Tidewater a", "Cb,Tidewater b").replace(",Ca,", ",Cb,");
        new.insert(name.into(), text.into_bytes());
    }
    let (id, counts) = sent(&w, &who, &new).await;
    assert_eq!((&counts["created"], &counts["waiting"]), (&json!(1), &json!([])), "{counts}");
    loaded(&w, &who, id).await;
    assert_eq!(who.get(&format!("/v1/imports/{id}")).await.body["charged_there"], json!(["Tidewater b"]));
    // A run there bills nobody, and lists who is not charged with what it comes to.
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater b'").fetch_one(&w.pool).await.unwrap();
    let run: Uuid = w.done("POST", "/v1/billing/runs", json!({ "club_id": club, "month": month().0 })).await["id"].as_str().unwrap().parse().unwrap();
    runs::preview(&crate::common::program(&w.app).await, run).await.unwrap();
    w.say_start(run).await;
    runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap();
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    let l = &check["listed"][0];
    assert_eq!((&l["payer"], &l["reason"], &l["amount_minor"]), (&json!("Ada0 Mossa"), &json!("other_system"), &json!(MONTH)), "{check}");
    assert!(l["note"].as_str().unwrap().contains("No move is planned here"), "{check}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn new_numbers_between_a_refused_charge_and_the_next_try(pool: PgPool) {
    let w = world(app(pool), &["declined"]).await;
    w.billed().await;
    assert_eq!((w.provider_took().await, w.owes(0).await), (0, MONTH));
    load(&w, &files(&[row("Mx", before())], &[]), true).await;
    load(&w, &files(&[row("My", before())], &[]), true).await;
    sqlx::query("UPDATE billing.payment_method SET token_ref = 'tok_good_now'").execute(&w.pool).await.unwrap();
    took(&w).await;
    assert_eq!(w.owes(0).await + w.provider_took().await, MONTH, "one month, owed or paid");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_system_that_still_bills_may_correct_its_days(pool: PgPool) {
    let app = app(pool);
    run_folder(&app, &files(&[row("Ma0", before())], &[]), "first", false, &actor()).await.unwrap();
    // A day that is missing is no correction.
    for (day, counts) in [((before() - Months::new(1)).to_string(), (1, 0)), (String::new(), (0, 1))] {
        let i = run_folder(&app, &files(&[row("Ma0", day)], &[]), "corrected", false, &actor()).await.unwrap();
        assert_eq!((memberships(&i).updated, memberships(&i).refused), counts);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_load_between_working_out_and_charging(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    // Loaded after the month was worked out, and again after somebody started it.
    let run = w.looked(false).await;
    load(&w, &files(&[row("Ma0", "")], &[]), true).await;
    w.say_start(run).await;
    load(&w, &files(&[row("Ma0", before() - Months::new(1))], &[]), true).await;
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    load(&w, &files(&[row("Ma0", before())], &[]), true).await;
    assert_eq!(took(&w).await, MONTH);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_load_beside_a_run_that_charges(pool: PgPool) {
    let w = world(app(pool), &["good"; 6]).await;
    let run = w.started().await;
    let rows: Vec<Row> = ["Ma0", "Ma9"].into_iter().map(|id| row(id, before())).collect();
    let (old, new) = (files(&rows[..1], &[]), files(&rows[1..], &[]));
    let load_both = async {
        for f in [&old, &new] {
            assert_eq!(run_folder(&w.app, f, "beside", true, &actor()).await.unwrap().state, "done");
        }
    };
    let (billed, ()) = tokio::join!(async { runs::bill(&crate::common::program(&w.app).await, run, None).await }, load_both);
    assert!(billed.unwrap());
    assert_eq!(took(&w).await, 6 * MONTH);
}

/// A club that opened in Harbor and has billed there, and then takes in files. Everything goes through the API.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_bills_in_harbor_and_then_takes_in_files(pool: PgPool) {
    let app = app(pool.clone());
    let who = with_person(&app, ALL).await;
    let mut w = World { app: app.clone(), pool, desk: with_person(&app, ALL).await, club: Uuid::nil(), accounts: Vec::new() };
    let mut open = files(&[], &[]);
    open.retain(|name, _| !name.starts_with("membership"));
    let (id, _) = sent(&w, &who, &open).await;
    loaded(&w, &who, id).await;
    w.club = w.get("/v1/overview").await["clubs"][0]["id"].as_str().unwrap().parse().unwrap();
    w.set(json!({ "provider": { "provider": "demo", "key_name": "", "settings": {}, "on": true } })).await;
    bill(&w).await;

    let method = |rows: &[Row]| {
        files(
            rows,
            &[(
                "payment_methods",
                "id,payer_person_id,club_id,provider,token_ref,kind,label,is_default\nT1,Pa0,Ca,demo,tok_good_1,card,Visa ending 4242,true\n".into(),
            )],
        )
    };
    // Harbor charges this club, so the membership waits by name, and nobody is charged for it before a person says yes.
    let one = method(&[row("Ma0", before())]);
    let (id, counts) = sent(&w, &who, &one).await;
    assert_eq!(waiting(&counts), [("Ma0", None, "Ada0 Mossa", 12900)]);
    let without = loaded(&w, &who, id).await;
    assert_eq!((&without["created"], waiting(&without)), (&json!(0), vec![("Ma0", None, "Ada0 Mossa", 12900)]));
    bill(&w).await;
    assert_eq!(w.provider_took().await, 0);
    let (id, counts) = sent(&w, &who, &one).await;
    allowed(&w, &who, id, &counts).await;
    assert_eq!(loaded(&w, &who, id).await["created"], 1);
    assert_eq!(w.get(&format!("/v1/run-by?club_id={}", w.club)).await, json!([]), "nobody else is said to bill this club");
    bill(&w).await;
    assert_eq!(w.provider_took().await, MONTH);

    // The price of a row that does not say what was billed is in the files and not in what came in.
    for (rows, agrees) in [([row("Ma0", "")], false), ([row("Ma0", before() - Months::new(1))], true), ([row("Ma9", before())], true)] {
        let (id, counts) = sent(&w, &who, &method(&rows)).await;
        assert_eq!(counts["refused"].as_i64().unwrap() + counts["kept"].as_i64().unwrap(), 1, "{counts}");
        assert_eq!(loaded_and(&w, &who, id, agrees).await["refused"], 1);
        bill(&w).await;
        assert_eq!(w.provider_took().await, MONTH);
    }
    w.sound().await;
}

/// A month billed as the page does it.
async fn bill(w: &World) {
    let run = w.looked(false).await;
    let path = format!("/v1/billing/runs/{run}");
    let version = w.get(&path).await["version"].as_i64();
    let r = send(&w.desk, "POST", &path, json!({ "action": "start" }), version).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn harbor_charges_nobody_whose_last_day_is_not_said(pool: PgPool) {
    let mut f = adyen_help::files(4);
    let (first, _) = month();
    // The first is paid by the month and the second by the year. The third is frozen and costs nothing just now.
    f[1].1 += "L2,One Year,yearly\n";
    f[2].1 = f[2].1.replace("M2,L1", "M2,L2");
    for n in 1..=3 {
        f[5].1 = f[5].1.lines().filter(|l| !l.starts_with(&format!("Y{n},"))).map(|l| l.to_string() + "\n").collect();
    }
    f.push(("freezes", format!("id,membership_id,starts_on,ends_on\nF1,M3,{},\n", first - Months::new(3))));
    let m = moved(app(pool), f, 4).await;
    // As an import left them before Harbor asked for the day in every file.
    let mut tx = m.pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    let sql = "UPDATE memberships.membership SET billed_through = NULL WHERE id IN (SELECT target_id FROM platform.import_record WHERE file = 'memberships' AND source_key IN ('M1', 'M2', 'M3'))";
    assert_eq!(sqlx::query(sql).execute(&mut *tx).await.unwrap().rows_affected(), 3);
    tx.commit().await.unwrap();
    m.proved().await;
    // The whole club, and one of them before the others.
    // The club learns it before the switch: at the question about billing, and by name on the list of who pays.
    let path = m.the_move().await;
    let about = m.lead.get(&path).await.body;
    let said = about["gates"].as_array().unwrap().iter().find(|g| g["key"] == "billing").unwrap()["evidence"].as_str().unwrap().to_string();
    assert!(said.contains("3 memberships have no last billed day: Ada1 Moss, Ada2 Moss, Ada3 Moss."), "{said}");
    let payers = m.lead.get(&format!("{path}/payers")).await.body;
    let open: Vec<&Value> = payers.as_array().unwrap().iter().filter(|p| p["no_last_day"] != json!([])).collect();
    assert_eq!(open.iter().map(|p| p["name"].as_str().unwrap()).collect::<BTreeSet<_>>(), BTreeSet::from(["Ada1 Moss", "Ada2 Moss", "Ada3 Moss"]), "{payers}");
    let ben: Uuid = sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source_key = 'P2'").fetch_one(&m.pool).await.unwrap();
    for (what, names) in
        [(json!({ "what": "people", "who": { "people": [ben] } }), vec!["Ada2 Moss"]), (json!({ "what": "club" }), vec!["Ada1 Moss", "Ada3 Moss"])]
    {
        let turn = m.turn(what).await;
        let due = m.lead.get(&format!("{turn}/unbilled")).await.body;
        let open: Vec<&Value> = due.as_array().unwrap().iter().filter(|d| names.contains(&d["payer"].as_str().unwrap())).collect();
        assert_eq!(open.len(), names.len(), "{due}");
        let payers = m.lead.get(&format!("{turn}/payers")).await.body.as_array().unwrap().len();
        let confirm = async || send(&m.lead, "POST", &format!("{turn}/confirm"), json!({ "payers": payers }), None).await;
        let no = confirm().await;
        assert_eq!(no.status, StatusCode::CONFLICT);
        assert!(no.body["detail"].as_str().unwrap().contains("Say it for each"), "{}", no.body);
        assert_eq!(m.chargeable().await, [""; 0]);
        for d in due.as_array().unwrap() {
            let answer = json!({ "memberships": [d["membership_id"]], "through": d["to"], "reason": "Their report of the last run" });
            let r = send(&m.lead, "PUT", &format!("{turn}/unbilled"), answer, None).await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        }
        assert_eq!(m.lead.get(&format!("{turn}/unbilled")).await.body, json!([]));
        assert!(!confirm().await.body["detail"].as_str().unwrap_or_default().contains("Say it for each"));
        m.back(&turn).await;
    }
    assert_eq!(m.number("SELECT count(*) FROM memberships.membership WHERE billed_through IS NULL").await, 0);
}

/// Harbor charges the club since a switch. A file that comes later cannot bring anybody of whom it does not say how far they are billed.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_after_the_switch_has_to_say_the_last_billed_day(pool: PgPool) {
    let m = moved(app(pool), adyen_help::files(2), 2).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    let mut later = adyen_help::files(3);
    for n in [1, 3] {
        let (said, empty) = (
            format!("M{n},L1,C1,P{n},active,{},{},", month().0 - Months::new(7), before()),
            format!("M{n},L1,C1,P{n},active,{},,", month().0 - Months::new(7)),
        );
        assert!(later[2].1.contains(&said));
        later[2].1 = later[2].1.replace(&said, &empty);
    }
    let i = adyen_help::bring(&m.app, &later).await;
    assert_eq!(i.state, "done", "{:?}", i.failure);
    let refused = "SELECT DISTINCT source_key FROM platform.import_problem WHERE file = 'memberships' AND severity = 'refused' AND message LIKE 'billed_through is empty%' ORDER BY 1";
    assert_eq!(m.texts(refused).await, ["M1", "M3"]);
    assert_eq!(
        m.texts("SELECT DISTINCT billed_through::text FROM memberships.membership").await,
        [before().to_string()],
        "what was known stays, and nobody new came"
    );
    m.first_run().await;
    assert_eq!(m.number("SELECT sum(total_minor)::bigint FROM billing.invoice").await, 2 * MONTH);
    assert_eq!(m.texts("SELECT DISTINCT first_day::text FROM billing.billed_days WHERE billed_by = 'harbor'").await, [month().0.to_string()]);
}

/// The club went back and comes again. By now nobody knows how far one of them is billed, and that is asked before anybody is charged.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_switch_asks_for_the_last_billed_day_again(pool: PgPool) {
    let m = moved(app(pool), adyen_help::files(2), 2).await;
    m.proved().await;
    let turn = m.turn(json!({ "what": "club" })).await;
    assert_eq!(m.confirm(&turn).await.status, StatusCode::OK);
    m.back(&turn).await;
    let mut tx = m.pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    let sql = "UPDATE memberships.membership SET billed_through = NULL WHERE id = (SELECT target_id FROM platform.import_record WHERE file = 'memberships' AND source_key = 'M1')";
    assert_eq!(sqlx::query(sql).execute(&mut *tx).await.unwrap().rows_affected(), 1);
    tx.commit().await.unwrap();

    let turn = m.turn(json!({ "what": "club" })).await;
    let due = m.lead.get(&format!("{turn}/unbilled")).await.body;
    let one = due.as_array().unwrap().iter().find(|d| d["payer"] == "Ada1 Moss").unwrap_or_else(|| panic!("{due}"));
    let no = send(&m.lead, "POST", &format!("{turn}/confirm"), json!({ "payers": 2 }), None).await;
    assert_eq!(no.status, StatusCode::CONFLICT);
    assert!(no.body["detail"].as_str().unwrap().contains("Say it for each"), "{}", no.body);
    assert_eq!(m.chargeable().await, [""; 0]);
    let answer = json!({ "memberships": [one["membership_id"]], "through": month().1, "reason": "Their report of the last run" });
    let said = send(&m.lead, "PUT", &format!("{turn}/unbilled"), answer, None).await;
    assert_eq!(said.status, StatusCode::OK, "{}", said.body);
    let confirmed = m.confirm(&turn).await;
    assert_eq!(confirmed.status, StatusCode::OK, "{}", confirmed.body);
    m.first_run().await;
    let billed = "SELECT r.source_key || ' ' || d.first_day FROM billing.billed_days d JOIN platform.import_record r ON r.target_id = d.membership_id AND r.file = 'memberships' WHERE d.billed_by = 'harbor'";
    assert_eq!(m.texts(billed).await, [format!("M2 {}", month().0)], "this month of the first is billed there");
    assert_eq!(m.number("SELECT sum(total_minor)::bigint FROM billing.invoice").await, MONTH);
}

/// Credit of the payer of `Ma0` did not come in, so Harbor charges nothing until somebody has decided about it.
async fn credit_waits(w: &World, on: bool) {
    let sql = if on {
        "INSERT INTO platform.balance_out (id, source, key, batch_id, old_id, payer_file, payer_key, club_key, currency, amount_text, amount_minor, file, line, cause, why)
         SELECT gen_random_uuid(), 'old', 'b1', id, 'b1', 'people', 'Pa0', 'Ca', 'USD', '-5.00', -500, 'balances', 2, 'as_of', 'as_of is not a date.'
         FROM platform.import_batch WHERE source = 'old' ORDER BY created_at DESC LIMIT 1"
    } else {
        "UPDATE platform.balance_out SET gone_at = now()"
    };
    assert_eq!(sqlx::query(sql).execute(&w.pool).await.unwrap().rows_affected(), 1);
    let sql = "SELECT platform.billed_by_harbor(club_id, person_id), platform.may_charge(club_id, person_id) FROM billing.account WHERE id = $1";
    let asked: (bool, bool) = sqlx::query_as(sql).bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    assert_eq!(asked, (true, !on));
}

/// Harbor is the one that bills the payer also while it waits, so a file is held against what it billed.
async fn a_file_that_comes_while_credit_waits(pool: PgPool, rows: &[Row], says: &str) {
    let w = world(app(pool), &["good"]).await;
    assert_eq!(took(&w).await, MONTH);
    load(&w, &files(&[row("Ma0", month().1)], &[]), true).await;
    credit_waits(&w, true).await;
    let i = load(&w, &files(rows, &[]), true).await;
    let said = said(&w, &i).await;
    assert!(said.len() == 1 && said[0].1.contains(says), "{said:?}");
    assert_eq!((memberships(&i).created, memberships(&i).updated), (0, 0));
    credit_waits(&w, false).await;
    assert_eq!(took(&w).await, MONTH, "what was billed stays billed once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_earlier_last_day_while_credit_waits(pool: PgPool) {
    a_file_that_comes_while_credit_waits(pool, &[row("Ma0", before() - Months::new(1))], "Harbor would bill those days again").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_membership_while_credit_waits(pool: PgPool) {
    a_file_that_comes_while_credit_waits(pool, &[row("Ma0", month().1), row("Mn", before())], "the same membership or a second one").await;
}

/// Files with some of their text changed, one place in one file each.
fn with(mut files: Folder, changes: &[(&str, &str, &str)]) -> Folder {
    for (file, from, to) in changes {
        let text = String::from_utf8(files[*file].clone()).unwrap();
        assert_eq!(text.matches(from).count(), 1, "{from} in {file}: {text}");
        files.insert(file.to_string(), text.replace(from, to).into_bytes());
    }
    files
}

/// Somebody lets a new membership in, and before the load the next file says something else of it.
async fn an_answer_for_something_else(pool: PgPool, what: &str, changes: &[(&str, &str, &str)], more: &[(&str, String)]) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let new = Row { payer: "N1", person: "N1", ..row("Mx", before()) };
    let both = with(files(&[row("Ma0", before()), new], more), &[("plans.csv", "One Club,monthly\n", "One Club,monthly\nLb,Two Clubs,monthly\n")]);
    let (id, counts) = sent(&w, &who, &both).await;
    allowed(&w, &who, id, &counts).await;
    // The same files again are what was answered for.
    let (_, counts) = sent(&w, &who, &both).await;
    assert_eq!((&counts["waiting"], &counts["created"]), (&json!([]), &json!(1)), "{counts}");

    let (id, counts) = sent(&w, &who, &with(both, changes)).await;
    let waits = counts["waiting"].as_array().unwrap();
    assert_eq!((waits.len(), &waits[0]["number"], &counts["created"]), (1, &json!("Mx"), &json!(0)), "{counts}");
    let changed: Vec<_> = waits[0]["changed"].as_array().unwrap().iter().map(|c| c["what"].as_str().unwrap()).collect();
    assert_eq!(changed, [what], "{counts}");
    loaded(&w, &who, id).await;
    assert_eq!(w.number("SELECT count(*) FROM memberships.membership WHERE club_id = $1").await, 1);
    let i = who.get(&format!("/v1/imports/{id}/problems")).await.body;
    assert!(i.as_array().unwrap().iter().any(|p| p["message"].as_str().unwrap().starts_with("Somebody answered for this before it changed")), "{i}");
}

const MP: &str = "membership_people.csv";
const MS: &str = "memberships.csv";

macro_rules! holds_only_for_what_was_shown { ($($name:ident $what:expr, [$($change:expr),*];)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { an_answer_for_something_else(pool, $what, &[$($change),*], &[]).await }
)* } }
holds_only_for_what_was_shown! {
    a_yes_to_another_price "price", [(MS, &format!("Mx,La,Ca,N1,active,{},{},129.00", joined(), before()), &format!("Mx,La,Ca,N1,active,{},{},1290.00", joined(), before()))];
    a_yes_to_another_currency "price", [(MS, &format!("Mx,La,Ca,N1,active,{},{},129.00,USD", joined(), before()), &format!("Mx,La,Ca,N1,active,{},{},129.00,EUR", joined(), before()))];
    a_yes_to_another_cadence "cadence", [("plans.csv", "One Club,monthly", "One Club,yearly")];
    a_yes_to_another_plan "plan", [(MS, "Mx,La", "Mx,Lb")];
    a_yes_to_another_payer "payer", [(MS, "Mx,La,Ca,N1", "Mx,La,Ca,K1")];
    a_yes_to_other_people "people", [(MP, "Mx,N1", "Mx,K2")];
    a_yes_to_another_first_day "starts_on", [(MS, &format!("N1,active,{}", joined()), &format!("N1,active,{}", joined() + Months::new(1)))];
    a_yes_to_an_earlier_last_billed_day "billed_through", [(MS, &format!("N1,active,{},{}", joined(), before()), &format!("N1,active,{},{}", joined(), before() - Months::new(1)))];
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_without_a_later_price(pool: PgPool) {
    let later = |amount: &str| format!("id,membership_id,starts_on,amount,currency\nR1,Mx,{},{amount},USD\n", month().1 + Days::new(1));
    an_answer_for_something_else(pool, "later_prices", &[("price_changes.csv", ",149.00,", ",990.00,")], &[("price_changes", later("149.00"))]).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_that_was_the_same_and_then_changed_is_asked_about_again(pool: PgPool) {
    let (w, who, id) = asked_about(pool).await;
    let r = send(&who, "POST", &format!("/v1/imports/{id}/arrivals"), choice(true), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    let dearer = with(files(&[row("Ma9", before())], &[]), &[(MS, "129.00", "1290.00")]);
    let (id, counts) = sent(&w, &who, &dearer).await;
    let d = &counts["waiting"][0];
    assert_eq!((&d["number"], &d["other"], &d["changed"][0]["what"]), (&json!("Ma9"), &json!("Ma0"), &json!("price")), "{counts}");
    loaded(&w, &who, id).await;
    assert_eq!(w.number("SELECT count(*) FROM memberships.membership_price_line l JOIN memberships.membership m ON m.id = l.membership_id WHERE m.club_id = $1 AND l.amount_minor <> 12900").await, 0);
    assert_eq!(took(&w).await, MONTH);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn answers_are_for_the_files_somebody_looked_at(pool: PgPool) {
    let (_, who, id) = asked_about(pool).await;
    let path = format!("/v1/imports/{id}/arrivals");
    let with_sum = |sum: Value| json!({ "files_sum": sum, "choices": [{ "number": "Ma9", "other": "Ma0", "same": true }] });
    assert_eq!(send(&who, "POST", &path, with_sum(json!("other files")), None).await.status, StatusCode::CONFLICT);
    let sum = who.get(&format!("/v1/imports/{id}")).await.body["files_sum"].clone();
    assert_eq!(send(&who, "POST", &path, with_sum(sum), None).await.status, StatusCode::ACCEPTED);
}

// ------------------------------------------------------------ what a program sends

/// What the marked person is called, writes from and is called on.
const MARKS: [&str; 3] = ["Mossa", "marked@example.com", "2025550187"];

/// Everything a key can read of an import, and ask of it. None of it says whom it is about. Answers with what a person reads as reasons.
async fn nobody_is_named(key: &Client, who: &Client, id: Uuid) -> String {
    let at = format!("/v1/imports/{id}");
    for path in
        ["", "/problems", "/problems.csv", "/balances", "/mapping", "/mapping.json"].map(|p| format!("{at}{p}")).into_iter().chain(["/v1/imports".to_string()])
    {
        let r = key.get(&path).await;
        let text = String::from_utf8(r.bytes).unwrap();
        assert!(!MARKS.iter().any(|m| text.contains(m)), "{path}: {text}");
    }
    String::from_utf8(who.get(&format!("{at}/problems.csv")).await.bytes).unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_reads_what_was_refused_and_not_whom_it_is_about(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let (key, who) = (with_key(&w.app, ALL).await, with_person(&w.app, ALL).await);
    let new = |id, person, billed: String| Row { payer: "K1", person, ..row(id, billed) };
    let contacts = "id,person_id,kind,value\nE1,K1,email,marked@example.com\nE2,marked@example.com,phone,+12025550199\nE3,12025550187,email,ada@example.com\nE4,K1,phone,2025550187 Mossa\n";
    let rows = [row("Ma0", before() - Months::new(1)), new("Mn1", "K1", String::new()), new("Mn2", "K2", before().to_string()), row("Ma9", before())];
    let (id, counts) = sent(&w, &key, &files(&rows, &[("contacts", contacts.into())])).await;
    // The number is enough to find the row, and a person sees the name beside it.
    let numbers: BTreeSet<&str> = counts["waiting"].as_array().unwrap().iter().map(|d| d["number"].as_str().unwrap()).collect();
    assert_eq!(numbers, ["Ma9", "Mn2"].into(), "{counts}");
    assert!(counts["waiting"].as_array().unwrap().iter().all(|d| d["person"] == "" && d["payer"] == "" && d["numbers"]["payer"] != ""), "{counts}");
    let told = nobody_is_named(&key, &who, id).await;
    for sentence in [
        "Harbor would charge for One Club of Cleo Mossa",
        "Ada0 Mossa has One Club already",
        "points at \"\"marked@example.com\"\"",
        "points at \"\"12025550187\"\"",
    ] {
        assert!(told.contains(sentence), "{sentence}: {told}");
    }
    let reasons = String::from_utf8(key.get(&format!("/v1/imports/{id}/problems.csv")).await.bytes).unwrap();
    assert!(reasons.contains("points at something that is not in people.csv") && reasons.contains("Harbor would charge for a new membership"), "{reasons}");
    let r = send(&key, "POST", &format!("/v1/imports/{id}/load"), json!({}), None).await;
    assert!(!MARKS.iter().any(|m| r.body.to_string().contains(m)), "{}", r.body);
    put_in(&w, &who, id).await;
    let told = nobody_is_named(&key, &who, id).await;
    assert!(told.contains("The membership of Ada0 Mossa is billed up to"), "{told}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_reads_what_would_change_and_not_for_whom(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (key, who) = (with_key(&w.app, ALL).await, with_person(&w.app, ALL).await);
    let other = with(files(&[Row { payer: "K1", ..row("Ma0", before()) }], &[]), &[(MS, "129.00", "139.00")]);
    let (id, counts) = sent(&w, &key, &other).await;
    let its =
        |what: &str| counts["waiting"][0]["differs"].as_array().and_then(|all| all.iter().find(|c| c["what"] == what)).unwrap_or_else(|| panic!("{counts}"));
    assert_eq!((&its("price")["before"], &its("price")["now"]), (&json!("129.00 USD"), &json!("139.00 USD")));
    // Of the payer only the new number.
    assert_eq!((&its("payer")["before"], &its("payer")["now"]), (&json!(""), &json!("K1")));
    let told = nobody_is_named(&key, &who, id).await;
    assert!(told.contains("This changes what Harbor charges for Ada0 Mossa") && told.contains("who pays was Ada0 Mossa and is Ben Mossa now"), "{told}");

    // Where the other system still charges it is only told.
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    let (id, _) = sent(&w, &key, &other).await;
    let told = nobody_is_named(&key, &who, id).await;
    assert!(told.contains("This changes the membership of Ada0 Mossa"), "{told}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_reads_that_nobody_was_billed_and_not_who(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.billed().await;
    let (key, who) = (with_key(&w.app, ALL).await, with_person(&w.app, ALL).await);
    let rows = [row("Ma0", "never"), row("Ma9", before()), row("Ma9", "marked@example.com")];
    let balances = format!("id,person_id,club_id,amount,currency,as_of\nB1,Pa0,Ca,marked@example.com,USD,{0}\nB2,K1,Ca,2025550187 Mossa,USD,{0}\n", before());
    let (id, _) = sent(&w, &key, &files(&rows, &[("balances", balances)])).await;
    let path = format!("/v1/imports/{id}");
    let never = async |by: &Client| by.get(&path).await.body["never_billed"][0].clone();
    let (shown, kept) = (never(&who).await, never(&key).await);
    assert_eq!((&shown["id"], &shown["payer"]), (&json!("Ma0"), &json!("Ada0 Mossa")));
    assert_eq!((&kept["id"], &kept["payer"], &kept["amount_minor"]), (&json!("Ma0"), &json!(""), &shown["amount_minor"]));
    let told = nobody_is_named(&key, &who, id).await;
    assert!(told.contains("If Ada0 Mossa was billed for it") && told.contains("billed through marked@example.com"), "{told}");
    let reasons = String::from_utf8(key.get(&format!("{path}/problems.csv")).await.bytes).unwrap();
    for sentence in ["billed_through says never, and nobody has said that this is right.", "There are several rows for one membership"] {
        assert!(reasons.contains(sentence), "{sentence}: {reasons}");
    }

    put_in(&w, &who, id).await;
    let told = nobody_is_named(&key, &who, id).await;
    assert!(told.contains("Ada0 Mossa: the balance \"\"marked@example.com\"\" cannot be read"), "{told}");

    // The same for a balance that waits for somebody to decide.
    sqlx::query(
        "INSERT INTO platform.balance_out (id, source, key, batch_id, old_id, payer_file, payer_key, club_key, currency, amount_text, file, line, cause, why)
         SELECT gen_random_uuid(), source, 'b9', id, 'B9', 'people', 'Pa0', 'Ca', 'USD', 'marked@example.com', 'balances', 4, 'amount is not an amount.', 'amount says marked@example.com.'
         FROM platform.import_batch WHERE id = $1",
    )
    .bind(id)
    .execute(&w.pool)
    .await
    .unwrap();
    nobody_is_named(&key, &who, id).await;
    let lost = who.get(&format!("{path}/balances")).await.body;
    assert_eq!((&lost[0]["payer"], &lost[0]["amount_text"]), (&json!("Ada0 Mossa"), &json!("marked@example.com")), "{lost}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_reads_the_headings_of_a_spreadsheet_and_no_row(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (key, who) = (with_key(&w.app, ALL).await, with_person(&w.app, ALL).await);
    let text = "Member ID,First Name,Last Name,Email,Phone,Since,Kind\n1,Ada,Mossa,marked@example.com,2025550187,2030-01-15,Mossa\n1,Ada,Mossa,marked@example.com,2025550187,2030-02-15,Mossa\n";
    let started = send(&key, "POST", "/v1/imports", json!({ "files": [{ "name": "members.csv", "size": text.len() }] }), None).await;
    let id: Uuid = started.body["id"].as_str().unwrap().parse().unwrap();
    w.app.files.put(&format!("imports/{id}/0"), text.as_bytes().to_vec()).await.unwrap();
    send(&key, "POST", &format!("/v1/imports/{id}/check"), json!({}), None).await;
    crate::common::program(&w.app).await.run(Job::Check(id), None).await.unwrap();
    nobody_is_named(&key, &who, id).await;

    let path = format!("/v1/imports/{id}/mapping");
    let seen = who.get(&path).await.body;
    assert!(MARKS.iter().all(|m| seen["tables"].to_string().contains(m)), "{seen}");
    let headings = |of: &Value| of["tables"][0]["columns"].as_array().unwrap().iter().map(|c| c["heading"].clone()).collect::<Vec<_>>();
    assert_eq!(headings(&key.get(&path).await.body), headings(&seen));
    let mut recipe = seen["recipe"].clone();
    recipe["defaults"] = json!({ "club": "Tidewater a", "time_zone": "America/New_York", "currency": "USD", "country": "US", "cadence": "monthly" });
    recipe["source"] = json!("tidewater-old");
    recipe["tables"][0]["columns"]["Since"] = json!("joined_on");
    recipe["tables"][0]["columns"]["Kind"] = json!("status");
    let tried = async |by: &Client| send(by, "POST", &format!("{path}/try"), recipe.clone(), None).await.body;
    let (shown, kept) = (tried(&who).await, tried(&key).await);
    assert!(shown["examples"].to_string().contains("Ada Mossa") && shown["unknown"][0]["value"] == "Mossa", "{shown}");
    assert!(kept["unknown"][0]["field"] == "status" && !MARKS.iter().any(|m| kept.to_string().contains(m)), "{kept}");

    recipe["tables"][0]["columns"].as_object_mut().unwrap().remove("Kind");
    let saved = send(&key, "PUT", &path, recipe, None).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    crate::common::program(&w.app).await.run(Job::Check(id), None).await.unwrap();
    let told = nobody_is_named(&key, &who, id).await;
    assert!(told.contains("Ada Mossa is on an earlier row too"), "{told}");
    let reasons = String::from_utf8(key.get(&format!("/v1/imports/{id}/problems.csv")).await.bytes).unwrap();
    assert!(reasons.contains("This row has another joining day."), "{reasons}");
}

/// Everything that says what somebody pays.
async fn pays(w: &World) -> Vec<String> {
    w.text(
        "SELECT x FROM (SELECT concat_ws(' ', m.id, m.plan_id, p.billing_cadence, m.account_id, m.state, m.starts_on, m.ends_on, m.billed_through,
             (SELECT string_agg(l.amount_minor || l.reason, ',') FROM memberships.membership_price_line l WHERE l.membership_id = m.id),
             (SELECT string_agg(c.person_id::text, ',') FROM memberships.membership_person c WHERE c.membership_id = m.id),
             (SELECT count(*) FROM memberships.membership_freeze f WHERE f.membership_id = m.id), (SELECT count(*) FROM memberships.brought_price b WHERE b.membership_id = m.id)) x
           FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id WHERE m.club_id = $1
         UNION ALL SELECT concat_ws(' ', s.membership_id, s.id) FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id WHERE m.club_id = $1
         UNION ALL SELECT concat_ws(' ', t.account_id, t.token_ref, t.is_default) FROM billing.payment_method t JOIN billing.account a ON a.id = t.account_id WHERE a.club_id = $1
         UNION ALL SELECT concat_ws(' ', a.id, sum(e.amount_minor)) FROM billing.account a JOIN billing.ledger_entry e ON e.account_id = a.id WHERE a.club_id = $1 GROUP BY a.id) y ORDER BY 1",
    )
    .await
}

const PARTS: &str = "id,membership_id,person_id,company_id,pays,amount,currency,percent\n";
const FOR_A_PERSON: &str = "This changes what members pay at Tidewater a, where Harbor charges. A person has to look at it and load it.";
const THE_FIRST_TIME: &str = "Nobody has said yet who charges the members at Tidewater a. Look at this and load it yourself the first time.";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_program_changes_nothing_that_harbor_charges_for(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let key = with_key(&w.app, ALL).await;
    let is = || files(&[row("Ma0", before())], &[]);
    let more = |name: &str, text: String| files(&[row("Ma0", before())], &[(name, text)]);
    let (first, last) = month();
    let was = pays(&w).await;
    let all = [
        ("price", with(is(), &[(MS, "129.00", "990.00")])),
        ("end", with(is(), &[(MS, "state,", "state,ends_on,"), (MS, "active,", &format!("ended,{},", before()))])),
        ("payer", with(is(), &[(MS, "Ca,Pa0", "Ca,N1")])),
        ("billed further", with(is(), &[(MS, &before().to_string(), &last.to_string())])),
        ("covered", with(is(), &[(MP, "Ma0,Pa0", "Ma0,K1")])),
        ("cadence", with(is(), &[("plans.csv", "monthly", "yearly")])),
        ("another one", files(&[row("Ma0", before()), Row { payer: "N1", person: "N1", ..row("Mx", before()) }], &[])),
        ("one in place of it", files(&[row("Mx", before())], &[])),
        ("freeze", more("freezes", format!("id,membership_id,starts_on,ends_on\nF1,Ma0,{first},{last}\n"))),
        ("later price", more("price_changes", format!("id,membership_id,starts_on,amount,currency\nR1,Ma0,{first},0,USD\n"))),
        ("balance", more("balances", format!("id,person_id,club_id,amount,currency,as_of\nB1,Pa0,Ca,500.00,USD,{}\n", before()))),
        ("part of a bill", more("membership_payers", format!("{PARTS}S1,Ma0,N1,,amount,29.00,USD,\nS2,Ma0,Pa0,,rest,,,\n"))),
        (
            "card",
            more(
                "payment_methods",
                "id,payer_person_id,club_id,provider,token_ref,kind,label,is_default\nTa0,Pa0,Ca,demo,tok_of_somebody_else,card,Visa ending 1111,true\n".into(),
            ),
        ),
    ];
    for (what, files) in all {
        let (id, _) = sent(&w, &key, &files).await;
        let path = format!("/v1/imports/{id}");
        let asks = key.get(&path).await.body;
        // An import never changes a card that Harbor charges, whoever loads it, so there is nothing to look at.
        assert_eq!(asks["needs_person"], if what == "card" { json!([]) } else { json!(["Tidewater a"]) }, "{what}: {asks}");
        let r = send(&key, "POST", &format!("{path}/load"), json!({}), None).await;
        // Files with cards are refused to a key at every club, whoever charges there.
        let (kind, why) = if what == "card" { ("forbidden", "Only a person who signed in can do this. A key cannot.") } else { ("needs_person", FOR_A_PERSON) };
        assert_eq!((r.status, &r.body["type"], r.body["detail"].as_str()), (StatusCode::FORBIDDEN, &json!(kind), Some(why)), "{what}: {}", r.body);
        // One that was let through all the same stops before its first row.
        sqlx::query("UPDATE platform.import_batch SET state = 'loading' WHERE id = $1").bind(id).execute(&w.pool).await.unwrap();
        crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
        let held = key.get(&path).await.body;
        if what == "card" {
            let cards = held["counts"].as_array().unwrap().iter().find(|c| c["file"] == "payment_methods").unwrap();
            assert_eq!((&held["state"], &cards["held"], &cards["created"], &cards["updated"]), (&json!("done"), &json!(1), &json!(0), &json!(0)), "{held}");
            assert_eq!(pays(&w).await, was, "{what}");
            continue;
        }
        assert_eq!((&held["state"], &held["held_why"], &held["rows_done"]), (&json!("ready"), &json!([FOR_A_PERSON]), &json!(0)), "{what}: {held}");
        assert_eq!(pays(&w).await, was, "{what}");
    }
    // What changes nobody's bill comes in.
    let (id, _) = sent(&w, &key, &with(is(), &[("people.csv", "Ben", "Benjamin")])).await;
    assert_eq!(send(&key, "POST", &format!("/v1/imports/{id}/load"), json!({}), None).await.status, StatusCode::ACCEPTED);
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    assert_eq!(key.get(&format!("/v1/imports/{id}")).await.body["state"], "done");
    assert_eq!(w.text("SELECT first_name FROM people.person WHERE first_name LIKE 'Benj%' AND $1::uuid IS NOT NULL").await, ["Benjamin"]);
    assert_eq!(pays(&w).await, was);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_allows_the_files_they_saw(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (key, who) = (with_key(&w.app, ALL).await, with_person(&w.app, ALL).await);
    let dearer = with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", "139.00")]);
    let (id, _) = sent(&w, &key, &dearer).await;
    let (path, load) = (format!("/v1/imports/{id}"), format!("/v1/imports/{id}/load"));
    let sum = yes_to_all(&w, &who, id).await["files_sum"].clone();
    assert_eq!(send(&who, "POST", &load, json!({}), None).await.body["field"], "files_sum");
    assert_eq!(send(&who, "POST", &load, json!({ "files_sum": "of other files" }), None).await.status, StatusCode::CONFLICT);
    assert_eq!(send(&who, "POST", &load, json!({ "files_sum": sum }), None).await.status, StatusCode::ACCEPTED);
    // The program swaps the files while the load waits its turn.
    let good = w.app.files.get(&format!("imports/{id}/0")).await.unwrap().unwrap();
    let swapped = zip_up(&with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", "990.00")])).unwrap();
    w.app.files.put(&format!("imports/{id}/0"), swapped).await.unwrap();
    let was = pays(&w).await;
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    let stopped = who.get(&path).await.body;
    assert_eq!((&stopped["state"], &stopped["rows_done"]), (&json!("failed"), &json!(0)), "{stopped}");
    assert!(stopped["failure"].as_str().unwrap().contains("changed since they were checked"), "{stopped}");
    assert_eq!(pays(&w).await, was);

    w.app.files.put(&format!("imports/{id}/0"), good).await.unwrap();
    assert_eq!(send(&who, "POST", &load, json!({ "files_sum": sum }), None).await.status, StatusCode::ACCEPTED);
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    let done = who.get(&path).await.body;
    assert_eq!((&done["state"], done["allowed_by"].is_string()), (&json!("done"), true), "{done}");
    // The next one is another one.
    let next = with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", "149.00")]);
    let (next, _) = sent(&w, &key, &next).await;
    assert_eq!(send(&key, "POST", &format!("/v1/imports/{next}/load"), json!({}), None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(took(&w).await, 13_900);
    let acts = w.text("SELECT action || ' ' || (actor ->> 'kind') FROM platform.audit_log WHERE action IN ('import.started', 'import.allowed', 'import.finished') AND subject_id = (SELECT id FROM platform.import_batch WHERE allowed_by IS NOT NULL AND started_by ->> 'kind' = 'key') AND $1::uuid IS NOT NULL ORDER BY 1").await;
    assert_eq!(acts, ["import.allowed staff", "import.allowed staff", "import.finished staff", "import.started key"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_program_never_replaces_what_staff_changed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let key = with_key(&w.app, ALL).await;
    let (id, _) = sent(&w, &key, &files(&[row("Ma0", before())], &[])).await;
    let load = format!("/v1/imports/{id}/load");
    assert_eq!(send(&key, "POST", &load, json!({ "overwrite": true }), None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(send(&key, "POST", &load, json!({}), None).await.status, StatusCode::ACCEPTED);
}

/// Says that these exports come again and again, and hands one over.
async fn delivered(w: &World, who: &Client, files: &Folder) -> Value {
    let zip = zip_up(files).unwrap();
    let body = json!({ "files": [{ "name": "move.zip", "size": zip.len() }], "delivery": { "source": "old", "whole": true } });
    let started = send(who, "POST", "/v1/imports", body, None).await;
    assert_eq!(started.status, StatusCode::CREATED, "{}", started.body);
    let id: Uuid = started.body["id"].as_str().unwrap().parse().unwrap();
    w.app.files.put(&format!("imports/{id}/0"), zip).await.unwrap();
    assert_eq!(send(who, "POST", &format!("/v1/imports/{id}/check"), json!({}), None).await.status, StatusCode::ACCEPTED);
    crate::common::program(&w.app).await.run(Job::Check(id), None).await.unwrap();
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    who.get(&format!("/v1/imports/{id}")).await.body
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_delivery_waits_for_a_person_where_harbor_charges(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (key, who) = (with_key(&w.app, ALL).await, with_person(&w.app, ALL).await);
    let feed = json!({ "every_minutes": 1440, "full_every_days": 7, "shrink_percent": 50, "stopped": false });
    let r = send(&who, "PUT", "/v1/feeds/old", feed, None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let card = "id,payer_person_id,club_id,provider,token_ref,kind,label,is_default\nTa0,Pa0,Ca,demo,tok_good_a0,card,Visa ending 4242,true\n";
    let is = || files(&[row("Ma0", before())], &[("payment_methods", card.into())]);
    let priced = |to: &str| with(is(), &[(MS, "129.00", to)]);
    let was = pays(&w).await;
    // Nothing new, so nobody has to look.
    let same = delivered(&w, &key, &is()).await;
    assert_eq!(same["state"], "done", "{same}");
    let held = delivered(&w, &key, &priced("139.00")).await;
    assert_eq!((&held["state"], &held["held_why"]), (&json!("ready"), &json!([FOR_A_PERSON])), "{held}");
    assert_eq!(pays(&w).await, was);
    let id: Uuid = held["id"].as_str().unwrap().parse().unwrap();
    yes_to_all(&w, &who, id).await;
    let r = send(&who, "POST", &format!("/v1/imports/{id}/load"), json!({ "files_sum": held["files_sum"] }), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    assert_eq!(who.get(&format!("/v1/imports/{id}")).await.body["state"], "done");
    // Leave was given for that one, and not for those that come after it.
    let was = pays(&w).await;
    assert_eq!(delivered(&w, &key, &priced("149.00")).await["held_why"], json!([FOR_A_PERSON]));
    assert_eq!(pays(&w).await, was);

    // Where the other system charges, deliveries go on by themselves, until Harbor takes over.
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(delivered(&w, &key, &priced("159.00")).await["state"], "done");
    assert_ne!(pays(&w).await, was);
    let was = pays(&w).await;
    let (id, _) = sent(&w, &key, &with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", "169.00")])).await;
    assert_eq!(send(&key, "POST", &format!("/v1/imports/{id}/load"), json!({}), None).await.status, StatusCode::ACCEPTED);
    sqlx::query("DELETE FROM platform.run_by WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    assert_eq!(key.get(&format!("/v1/imports/{id}")).await.body["held_why"], json!([FOR_A_PERSON]), "a switch in between counts");
    assert_eq!(pays(&w).await, was);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_delivery_that_takes_a_price_back_waits_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (key, who) = (with_key(&w.app, ALL).await, with_person(&w.app, ALL).await);
    let later = |rows: &str| files(&[row("Ma0", before())], &[("price_changes", format!("id,membership_id,starts_on,ends_on,amount,currency\n{rows}"))]);
    let (a, b) = (month().1 + Days::new(1), month().1 + Months::new(6));
    let one = |id: &str, on: NaiveDate| format!("{id},Ma0,{on},{on},99.00,USD\n");
    load(&w, &later(&(one("R1", a) + &one("R2", b))), false).await;
    let was = pays(&w).await;
    let (id, _) = sent(&w, &key, &later(&one("R1", a))).await;
    assert_eq!(send(&key, "POST", &format!("/v1/imports/{id}/load"), json!({}), None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(pays(&w).await, was);
    let sum = who.get(&format!("/v1/imports/{id}")).await.body["files_sum"].clone();
    let load = async || {
        assert_eq!(send(&who, "POST", &format!("/v1/imports/{id}/load"), json!({ "files_sum": sum }), None).await.status, StatusCode::ACCEPTED);
        crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    };
    // Nobody said yes to what it takes back, so that price stays.
    load().await;
    assert_eq!(pays(&w).await, was);
    let (id, _) = sent(&w, &who, &later(&one("R1", a))).await;
    assert_eq!(asked(&yes_to_all(&w, &who, id).await).len(), 0);
    loaded(&w, &who, id).await;
    assert_ne!(pays(&w).await, was);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_delivery_that_takes_a_part_of_a_bill_back_waits_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let key = with_key(&w.app, ALL).await;
    let shared = |parts: &str| files(&[row("Ma0", before())], &[("membership_payers", format!("{PARTS}{parts}"))]);
    load(&w, &shared("S1,Ma0,N1,,amount,29.00,USD,\nS2,Ma0,Pa0,,rest,,,\n"), false).await;
    let was = pays(&w).await;
    let (id, _) = sent(&w, &key, &shared("S2,Ma0,Pa0,,rest,,,\n")).await;
    let r = send(&key, "POST", &format!("/v1/imports/{id}/load"), json!({}), None).await;
    assert_eq!((r.status, r.body["detail"].as_str()), (StatusCode::FORBIDDEN, Some(FOR_A_PERSON)), "{}", r.body);
    assert_eq!(pays(&w).await, was);
}

/// Harbor is the one that bills them also while it waits.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_program_changes_nothing_while_credit_waits(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (key, who) = (with_key(&w.app, ALL).await, with_person(&w.app, ALL).await);
    load(&w, &files(&[row("Ma0", before())], &[]), true).await;
    credit_waits(&w, true).await;
    let dearer = with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", "990.00")]);
    let (id, _) = sent(&w, &key, &dearer).await;
    assert_eq!(send(&key, "POST", &format!("/v1/imports/{id}/load"), json!({}), None).await.status, StatusCode::FORBIDDEN);
    let (_, counts) = sent(&w, &who, &dearer).await;
    assert_eq!(counts["waiting"][0]["differs"][0]["what"], "price", "{counts}");
    let no = sqlx::query("UPDATE memberships.membership SET billed_through = NULL").execute(&w.pool).await.unwrap_err();
    assert_eq!(no.as_database_error().unwrap().constraint(), Some("billed_days_stay"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_first_load_into_a_new_club_is_made_by_a_person(pool: PgPool) {
    let app = app(pool.clone());
    let w = World { app: app.clone(), pool, desk: with_person(&app, ALL).await, club: Uuid::nil(), accounts: Vec::new() };
    let key = with_key(&app, ALL).await;
    let (id, _) = sent(&w, &key, &files(&[row("Ma0", before())], &[])).await;
    let r = send(&key, "POST", &format!("/v1/imports/{id}/load"), json!({}), None).await;
    assert_eq!((r.status, r.body["detail"].as_str()), (StatusCode::FORBIDDEN, Some(THE_FIRST_TIME)), "{}", r.body);
    assert_eq!(w.number("SELECT count(*) FROM platform.club WHERE $1::uuid IS NOT NULL").await, 0);
    let import = w.get(&format!("/v1/imports/{id}")).await;
    let of = import["preview"].as_array().unwrap().iter().find(|c| c["file"] == "memberships").unwrap();
    assert_eq!((&of["needs_person"], &of["nobody_said"]), (&json!(["Tidewater a"]), &json!(["Tidewater a"])), "{of}");
    let sum = import["files_sum"].clone();
    assert_eq!(send(&w.desk, "POST", &format!("/v1/imports/{id}/load"), json!({ "files_sum": sum }), None).await.status, StatusCode::ACCEPTED);
    crate::common::program(&app).await.run(Job::Load(id), None).await.unwrap();
    let allowed: Value = sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'import.allowed'").fetch_one(&w.pool).await.unwrap();
    assert_eq!(allowed["clubs"], json!(["Tidewater a"]), "{allowed}");
    // Its old system goes on charging, so a program may keep it current.
    let (id, _) = sent(&w, &key, &with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", "139.00")])).await;
    assert_eq!(send(&key, "POST", &format!("/v1/imports/{id}/load"), json!({}), None).await.status, StatusCode::ACCEPTED);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_keeps_a_billed_day(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let set = async |day: Option<NaiveDate>| sqlx::query("UPDATE memberships.membership SET billed_through = $1").bind(day).execute(&w.pool).await;
    for day in [None, Some(before() - Days::new(1))] {
        let no = set(day).await.unwrap_err();
        assert_eq!(no.as_database_error().unwrap().constraint(), Some("billed_days_stay"));
    }
    set(Some(month().1)).await.unwrap();
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    set(Some(before())).await.unwrap();
}

// ------------------------------------------------------------ what files change of those Harbor charges

/// Everything that waits in an import, whichever file it stands in.
fn asked(import: &Value) -> Vec<Value> {
    let from = if import["state"] == "done" { &import["counts"] } else { &import["preview"] };
    let mut all: Vec<Value> = from.as_array().unwrap().iter().flat_map(|c| c["waiting"].as_array().unwrap().clone()).collect();
    all.dedup_by(|a, b| a["number"] == b["number"]);
    all
}

/// Says yes to all of it, and looks at the files again.
async fn yes_to_all(w: &World, who: &Client, id: Uuid) -> Value {
    let path = format!("/v1/imports/{id}");
    let import = who.get(&path).await.body;
    let choices: Vec<Value> = asked(&import).iter().map(|d| json!({ "number": d["number"], "other": d["other"], "same": false })).collect();
    let r = send(who, "POST", &format!("{path}/arrivals"), json!({ "files_sum": import["files_sum"], "choices": choices }), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    checked(w, who, id).await;
    who.get(&path).await.body
}

/// A later file says something else of a membership that Harbor charges. Nothing changes before somebody says yes, and then exactly that does.
async fn a_change_waits(pool: PgPool, what: &str, before_and_now: (&str, &str), changes: &[(&str, &str, &str)], more: &[(&str, String)]) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let both = |changes: &[(&str, &str, &str)]| {
        with(with(files(&[row("Ma0", before())], more), &[("plans.csv", "One Club,monthly\n", "One Club,monthly\nLb,Two Clubs,monthly\n")]), changes)
    };
    let was = pays(&w).await;
    let (id, _) = sent(&w, &who, &both(changes)).await;
    let path = format!("/v1/imports/{id}");
    let waits = asked(&who.get(&path).await.body);
    assert_eq!(waits.len(), 1, "{waits:?}");
    let d = &waits[0];
    assert_eq!(d["differs"], json!([{ "what": what, "before": before_and_now.0, "now": before_and_now.1 }]), "{d}");
    assert_eq!((&d["number"], &d["other"], &d["person"]), (&json!("Ma0"), &json!(null), &json!("Ada0 Mossa")), "{d}");
    assert_eq!(d["was"], json!({ "amount_minor": MONTH, "currency": "USD", "cadence": "monthly" }), "{d}");
    // The membership itself is in, so its payers are compared: the files and Harbor don't agree about them yet.
    loaded_and(&w, &who, id, what != "shared").await;
    assert_eq!(pays(&w).await, was, "nobody said yes");

    let (id, _) = sent(&w, &who, &both(changes)).await;
    assert_eq!(asked(&yes_to_all(&w, &who, id).await).len(), 0);
    loaded(&w, &who, id).await;
    assert_ne!(pays(&w).await, was);
    // It is as the files have it now, so there is nothing to ask. The yes is used up, and the way back asks again.
    let (id, _) = sent(&w, &who, &both(changes)).await;
    assert_eq!(asked(&who.get(&format!("/v1/imports/{id}")).await.body).len(), 0);
}

macro_rules! waits_for_a_yes { ($($name:ident $what:expr, $sides:expr, [$($change:expr),*], $more:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { a_change_waits(pool, $what, $sides, &[$($change),*], $more).await }
)* } }
waits_for_a_yes! {
    a_file_with_a_higher_price "price", ("129.00 USD", "1290.00 USD"), [(MS, "129.00", "1290.00")], &[];
    a_file_with_a_lower_price "price", ("129.00 USD", "99.00 USD"), [(MS, "129.00", "99.00")], &[];
    a_file_with_another_currency "price", ("129.00 USD", "129.00 EUR"), [(MS, "129.00,USD", "129.00,EUR")], &[];
    a_file_with_another_cadence "cadence", ("monthly", "yearly"), [("plans.csv", "One Club,monthly", "One Club,yearly")], &[];
    a_file_with_another_plan "plan", ("One Club", "Two Clubs"), [(MS, "Ma0,La", "Ma0,Lb")], &[];
    a_file_with_another_payer "payer", ("Ada0 Mossa", "Di Reed"), [(MS, "Ca,Pa0", "Ca,N1")], &[];
    a_file_with_another_first_day "starts_on", (&joined().to_string(), &(joined() + Months::new(1)).to_string()), [(MS, &format!("active,{}", joined()), &format!("active,{}", joined() + Months::new(1)))], &[];
    a_file_with_another_last_billed_day "billed_through", (&before().to_string(), &month().1.to_string()), [(MS, &before().to_string(), &month().1.to_string())], &[];
    a_file_with_a_later_price "later_prices", ("none", &format!("990.00 USD from {}", month().1 + Days::new(1))), [], &[("price_changes", format!("id,membership_id,starts_on,amount,currency\nR1,Ma0,{},990.00,USD\n", month().1 + Days::new(1)))];
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn until_somebody_says_yes_the_old_price_is_billed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let dearer = |to: &str| with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", to)]);
    let (id, _) = sent(&w, &who, &dearer("139.00")).await;
    yes_to_all(&w, &who, id).await;
    // The yes was to 139.00. The next file comes before that one was loaded.
    let (id, _) = sent(&w, &who, &dearer("1290.00")).await;
    let d = &asked(&who.get(&format!("/v1/imports/{id}")).await.body)[0];
    assert_eq!(d["changed"], json!([{ "what": "price", "before": "139.00 USD", "now": "1290.00 USD" }]), "{d}");
    loaded(&w, &who, id).await;
    assert_eq!(took(&w).await, MONTH);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_counts_for_one_load(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let priced = |to: &str| with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", to)]);
    for to in ["139.00", "129.00", "139.00"] {
        let was = pays(&w).await;
        let (id, _) = sent(&w, &who, &priced(to)).await;
        assert_eq!(asked(&who.get(&format!("/v1/imports/{id}")).await.body).len(), 1, "{to}");
        yes_to_all(&w, &who, id).await;
        loaded(&w, &who, id).await;
        assert_ne!(pays(&w).await, was, "{to}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_that_ended_is_not_charged_again_because_of_a_file(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let ended = with(files(&[row("Ma0", before())], &[]), &[(MS, "state,", "state,ends_on,"), (MS, "active,", &format!("ended,{},", before()))]);
    // That it ends only makes Harbor charge less, so nobody is asked.
    let (id, _) = sent(&w, &who, &ended).await;
    assert_eq!(asked(&who.get(&format!("/v1/imports/{id}")).await.body).len(), 0);
    loaded(&w, &who, id).await;
    let (id, _) = sent(&w, &who, &files(&[row("Ma0", before())], &[])).await;
    let d = asked(&who.get(&format!("/v1/imports/{id}")).await.body);
    assert_eq!(d[0]["differs"][0]["what"], "ends_on", "{d:?}");
    loaded(&w, &who, id).await;
    assert_eq!(took(&w).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn where_harbor_does_not_charge_the_files_are_followed_and_the_change_is_told(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    let was = pays(&w).await;
    let (id, _) = sent(&w, &who, &with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", "1290.00")])).await;
    let path = format!("/v1/imports/{id}");
    assert_eq!(asked(&who.get(&path).await.body).len(), 0);
    loaded(&w, &who, id).await;
    assert_ne!(pays(&w).await, was);
    let told = who.get(&format!("{path}/problems")).await.body;
    let told: Vec<_> = told.as_array().unwrap().iter().filter(|p| p["old_id"] == "Ma0").collect();
    assert_eq!((told.len(), &told[0]["severity"]), (1, &json!("warning")), "{told:?}");
    assert!(told[0]["message"].as_str().unwrap().contains("the price was 129.00 USD and is 1290.00 USD now"), "{told:?}");
}

/// Di pays this of Ada's membership, in these words, and Ada the rest.
fn parts(di: &str) -> (&'static str, String) {
    ("membership_payers", format!("{PARTS}S1,Ma0,{di}\nS2,Ma0,Pa0,,rest,,,\n"))
}

const DI: &str = "N1,,amount,40.00,USD,";
const PAYERS: &str = "membership_payers.csv";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_part_waits(pool: PgPool) {
    a_change_waits(pool, "shared", ("nobody", "Di Reed 40.00 USD"), &[], &[parts(DI)]).await;
}

/// How much Di pays of Ada's membership, as an amount, in millionths and until when.
async fn di_pays(w: &World) -> Vec<String> {
    w.text("SELECT concat_ws(' ', p.first_name, s.amount_minor, a.currency, s.share_ppm, s.ends_on) FROM billing.split s JOIN billing.account a ON a.id = s.account_id JOIN people.person p ON p.id = a.person_id WHERE a.club_id = $1 ORDER BY s.created_at, s.id").await
}

/// Di pays 40.00 of it, which a person said yes to.
async fn shared(pool: PgPool) -> (World, Client) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let (id, _) = sent(&w, &who, &files(&[row("Ma0", before())], &[parts(DI)])).await;
    yes_to_all(&w, &who, id).await;
    loaded(&w, &who, id).await;
    assert_eq!(di_pays(&w).await, ["Di 4000 USD"]);
    (w, who)
}

/// The membership itself stays as it is, and only what Di pays is another thing in the next file.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_change_of_a_part_waits_for_a_yes_to_exactly_that(pool: PgPool) {
    let (w, who) = shared(pool).await;
    let until = month().1 + Months::new(2);
    let mut was = ("Di 4000 USD".to_string(), "Di Reed 40.00 USD".to_string());
    for (row_of, kept, words) in [
        ("N1,,amount,50.00,USD,", "Di 5000 USD".to_string(), "Di Reed 50.00 USD".to_string()),
        ("N1,,percent,,,33.3333", "Di USD 333333".into(), "Di Reed 33.3333%".into()),
        ("K1,,percent,,,33.3333", "Ben USD 333333".into(), "Ben Mossa 33.3333%".into()),
    ] {
        let next = files(&[row("Ma0", before())], &[parts(row_of)]);
        let (id, _) = sent(&w, &who, &next).await;
        let d = asked(&who.get(&format!("/v1/imports/{id}")).await.body);
        assert_eq!(d[0]["differs"], json!([{ "what": "shared", "before": was.1, "now": words }]), "{d:?}");
        loaded_and(&w, &who, id, false).await;
        assert_eq!(di_pays(&w).await, [was.0.clone()], "nobody said yes");

        let (id, _) = sent(&w, &who, &next).await;
        assert_eq!(asked(&yes_to_all(&w, &who, id).await).len(), 0);
        // Another file than the one that was shown does not go by that yes.
        let (other, _) = sent(&w, &who, &files(&[row("Ma0", before())], &[parts("N1,,amount,129.00,USD,")])).await;
        assert_eq!(asked(&who.get(&format!("/v1/imports/{other}")).await.body).len(), 1);
        loaded_and(&w, &who, other, false).await;
        assert_eq!(di_pays(&w).await, [was.0.clone()]);

        let (id, _) = sent(&w, &who, &next).await;
        yes_to_all(&w, &who, id).await;
        loaded(&w, &who, id).await;
        assert_eq!(di_pays(&w).await, std::slice::from_ref(&kept));
        was = (kept, words);
    }
    // The end of a part, and a part that is gone.
    let header = PARTS.replace("percent", "percent,ends_on");
    let ends = ("membership_payers", format!("{header}S1,Ma0,K1,,percent,,,33.3333,{until}\nS2,Ma0,Pa0,,rest,,,,\n"));
    let alone = ("membership_payers", format!("{PARTS}S2,Ma0,Pa0,,rest,,,\n"));
    // The first bill is the same with an end that is still to come.
    for (next, kept, agrees) in [(ends, vec![format!("Ben USD 333333 {until}")], true), (alone, vec![], false)] {
        let stood = di_pays(&w).await;
        let next = files(&[row("Ma0", before())], &[next]);
        let (id, _) = sent(&w, &who, &next).await;
        loaded_and(&w, &who, id, agrees).await;
        assert_eq!(di_pays(&w).await, stood, "nobody said yes");
        let (id, _) = sent(&w, &who, &next).await;
        assert_eq!(asked(&yes_to_all(&w, &who, id).await).len(), 0);
        loaded(&w, &who, id).await;
        assert_eq!(di_pays(&w).await, kept);
    }
    assert_eq!(took(&w).await, MONTH);
}

/// What the question shows of everybody else who pays, in the words of `di_pays`.
fn shown(d: &Value) -> Vec<String> {
    let one = |p: &Value| {
        let first = p["name"].as_str().unwrap().split(' ').next().unwrap().to_string();
        let rest = [&p["amount_minor"], &p["currency"], &p["percent"], &p["ends_on"]];
        rest.iter().filter(|v| !v.is_null()).fold(first, |all, v| format!("{all} {}", v.to_string().replace('"', "")))
    };
    d["shared"].as_array().unwrap().iter().map(one).collect()
}

/// What everybody has on bills so far, by first name.
async fn bills(w: &World) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT p.first_name, sum(CASE i.kind WHEN 'credit_note' THEN -l.net_minor ELSE l.net_minor END)::bigint FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id JOIN billing.account a ON a.id = i.account_id
         JOIN people.person p ON p.id = a.person_id WHERE a.club_id = $1 GROUP BY 1 ORDER BY 1",
    )
    .bind(w.club)
    .fetch_all(&w.pool)
    .await
    .unwrap()
}

/// Sends and loads these files over what Harbor has, and gives back what then waits. A billed membership is asked about only then.
async fn loaded_over(w: &World, who: &Client, files: &Folder) -> (String, Value) {
    loaded_as(w, who, files, true).await
}

async fn loaded_as(w: &World, who: &Client, files: &Folder, overwrite: bool) -> (String, Value) {
    let (id, _) = sent(w, who, files).await;
    let path = format!("/v1/imports/{id}");
    let other = who.get(&path).await.body["other_currency"] != json!([]);
    let r = send(who, "POST", &format!("{path}/load"), json!({ "overwrite": overwrite, "currencies_right": other }), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    let done = who.get(&path).await.body;
    assert_eq!(done["state"], "done", "{done}");
    (path, done)
}

async fn says_yes(who: &Client, path: &str) -> crate::common::Reply {
    let choices = json!({ "choices": [{ "number": "Ma0", "same": false }] });
    send(who, "POST", &format!("{path}/arrivals"), choices, None).await
}

/// Harbor billed a month by what Di pays, so a file no longer changes that. The question shows what a yes brings, and the next bills are that.
async fn a_yes_brings_what_is_shown(pool: PgPool, part: &str, files_have: &str, agrees: bool) {
    let (w, who) = shared(pool).await;
    w.billed().await;
    let first = bills(&w).await;
    assert_eq!(first, [("Ada0".to_string(), MONTH - 4_000), ("Di".to_string(), 4_000)]);
    let header = PARTS.replace("percent", "percent,ends_on");
    let payers = ("membership_payers", format!("{header}{part}S2,Ma0,Pa0,,rest,,,,\n"));
    let next = with(files(&[row("Ma0", month().1)], &[payers]), &[(MS, "129.00", "139.00")]);
    let was = pays(&w).await;
    let (path, done) = loaded_over(&w, &who, &next).await;
    assert_eq!(pays(&w).await, was, "nobody said yes");
    let d = asked(&done).remove(0);
    let yes = says_yes(&who, &path).await;
    assert_eq!(yes.status, StatusCode::ACCEPTED, "{}", yes.body);
    let (path, done) = loaded_over(&w, &who, &next).await;
    assert_eq!((asked(&done).len(), &done["reconcile"]["agrees"]), (0, &json!(agrees)), "{done}");
    let price = "SELECT max(amount_minor)::bigint FROM memberships.membership_price_line l JOIN memberships.membership m ON m.id = l.membership_id WHERE m.club_id = $1";
    assert_eq!(w.number(price).await, 13_900);
    assert_eq!(shown(&d), di_pays(&w).await, "what was shown is what is there now");
    assert_eq!(di_pays(&w).await, ["Di 4000 USD"]);
    assert_eq!(d["differs"], json!([{ "what": "price", "before": "129.00 USD", "now": "139.00 USD" }]));
    assert_eq!(d["stays"], json!([{ "what": "shared", "before": "Di Reed 40.00 USD", "now": files_have }]));
    let one = |name: &str, number: &str, before: i64, now: i64| json!({ "name": name, "number": number, "before_minor": before, "now_minor": now });
    assert_eq!(d["pays"], json!([one("Di Reed", "N1", 4_000, 4_000), one("Ada0 Mossa", "Pa0", 8_900, 9_900)]));
    let problems = who.get(&format!("{path}/problems")).await.body;
    assert!(problems.to_string().contains("say something else about who pays for this membership"), "{problems}");

    // The files call the month paid, and Di has not paid the bill for it here. Somebody says first that Harbor is right.
    assert_eq!(answer(&w, &who, &in_question(&w).await, true).await.status, StatusCode::OK);
    let run = w.looked_at(month().0 + Months::new(1), false).await;
    w.say_start(run).await;
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    let more: Vec<i64> = bills(&w).await.iter().zip(&first).map(|(now, was)| now.1 - was.1).collect();
    assert_eq!((more, &d["price_from"]), (vec![9_900, 4_000], &json!(after_bills())), "the next bills are what was shown");
}

macro_rules! brings_what_is_shown { ($($name:ident $part:expr, $files_have:expr, $agrees:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { a_yes_brings_what_is_shown(pool, $part, $files_have, $agrees).await }
)* } }
brings_what_is_shown! {
    a_new_amount_after_a_bill_is_not_in_the_yes "S1,Ma0,N1,,amount,60.00,USD,,\n", "Di Reed 60.00 USD", false;
    a_percentage_after_a_bill_is_not_in_the_yes "S1,Ma0,N1,,percent,,,25,\n", "Di Reed 25%", false;
    another_payer_after_a_bill_is_not_in_the_yes "S1,Ma0,K1,,amount,40.00,USD,,\n", "Ben Mossa 40.00 USD", false;
    a_part_that_is_gone_after_a_bill_is_not_in_the_yes "", "nobody", false;
    an_end_after_a_bill_is_not_in_the_yes &format!("S1,Ma0,N1,,amount,40.00,USD,,{}\n", month().1 + Months::new(3)), &format!("Di Reed 40.00 USD to {}", month().1 + Months::new(3)), true;
}

/// The first day after this month, which Harbor billed.
fn after_bills() -> NaiveDate {
    month().1 + Days::new(1)
}

/// Loads these files over what Harbor has, says yes to what they ask and loads them again. Gives back the question.
async fn agreed(w: &World, who: &Client, files: &Folder) -> Value {
    let was = pays(w).await;
    let (path, done) = loaded_over(w, who, files).await;
    assert_eq!(pays(w).await, was, "nobody said yes");
    let d = asked(&done).remove(0);
    let yes = says_yes(who, &path).await;
    assert_eq!(yes.status, StatusCode::ACCEPTED, "{}", yes.body);
    let (_, done) = loaded_over(w, who, files).await;
    assert_eq!((asked(&done).len(), &done["reconcile"]["agrees"]), (0, &json!(true)), "{done}");
    let (_, done) = loaded_over(w, who, files).await;
    assert_eq!(asked(&done).len(), 0, "it is as the files have it, so nothing is asked again: {done}");
    d
}

/// Does the nightly work of every day until then, and nothing is left over on any of them.
async fn nights_to(w: &World, last: NaiveDate) {
    let program = crate::common::program(&w.app).await;
    let mut day = month().1.min(last);
    while day <= last {
        let noon = day.and_hms_opt(17, 0, 0).unwrap().and_utc();
        assert!(harbor::memberships::settle::run(&program, noon, None).await.unwrap());
        let late = "SELECT count(*) FROM memberships.membership WHERE state <> 'ended' AND (next_on IS NULL OR next_on <= $1)";
        let late: i64 = sqlx::query_scalar(late).bind(day).fetch_one(&w.pool).await.unwrap();
        assert_eq!(late, 0, "could not be brought up to date on {day}");
        day = day + Days::new(1);
    }
}

/// Bills this month, and says how much more there is on bills than before. It may be one nobody can choose yet, so the run is made here.
async fn next_bills(w: &World, of: NaiveDate) -> i64 {
    nights_to(w, of.max(month().1)).await;
    let sum = async || bills(w).await.iter().map(|b| b.1).sum::<i64>();
    let was = sum().await;
    let run: Uuid = sqlx::query_scalar(
        "INSERT INTO billing.run (id, club_id, kind, period_start, period_end, created_by, needs_approval) VALUES (gen_random_uuid(), $1, 'bill', $2, $3, $4, false) RETURNING id",
    )
    .bind(w.club)
    .bind(of)
    .bind(of + Months::new(1) - Days::new(1))
    .bind(actor())
    .fetch_one(&w.pool)
    .await
    .unwrap();
    let program = crate::common::program(&w.app).await;
    runs::preview(&program, run).await.unwrap();
    w.say_start(run).await;
    assert!(runs::bill(&program, run, None).await.unwrap());
    sum().await - was
}

/// What a membership costs on a day, as the lists say it.
async fn costs(w: &World, day: NaiveDate) -> i64 {
    sqlx::query_scalar("SELECT x.amount_minor FROM memberships.membership m CROSS JOIN memberships.price_on(m.id, $2) x WHERE m.club_id = $1")
        .bind(w.club)
        .bind(day)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

/// Harbor billed this month. The files have another price, and it holds from the day after. The month stays as it was billed.
async fn a_price_after_a_bill(pool: PgPool, price: &str, minor: i64) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    let d = agreed(&w, &who, &with(files(&[row("Ma0", month().1)], &[]), &[(MS, "129.00", price)])).await;
    assert_eq!((&d["price_from"], &d["corrects_to"], &d["cannot"]), (&json!(after_bills()), &json!(null), &json!(null)), "{d}");
    assert_eq!(d["differs"], json!([{ "what": "price", "before": "129.00 USD", "now": format!("{price} USD") }]));
    assert_eq!((costs(&w, month().1).await, costs(&w, after_bills()).await), (MONTH, minor));
    assert_eq!(next_bills(&w, month().0).await, 0, "the same month again");
    assert_eq!(next_bills(&w, after_bills()).await, minor, "only the new month, and nothing for the one before");

    // A second price, after the second bill, leaves both months as they were.
    let second = after_bills() + Months::new(1);
    let d = agreed(&w, &who, &with(files(&[row("Ma0", second - Days::new(1))], &[]), &[(MS, "129.00", "119.00")])).await;
    assert_eq!(d["price_from"], json!(second));
    assert_eq!([costs(&w, month().0).await, costs(&w, after_bills()).await, costs(&w, second).await], [MONTH, minor, 11_900]);
    assert_eq!(next_bills(&w, second).await, 11_900);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_higher_price_leaves_billed_days_alone(pool: PgPool) {
    a_price_after_a_bill(pool, "139.00", 13_900).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lower_price_leaves_billed_days_alone(pool: PgPool) {
    a_price_after_a_bill(pool, "99.00", 9_900).await;
}

/// The old price is what a later change of old days is worked out from.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_of_old_days_gives_back_the_old_price(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    agreed(&w, &who, &with(files(&[row("Ma0", month().1)], &[]), &[(MS, "129.00", "1290.00")])).await;
    assert_eq!(next_bills(&w, after_bills()).await, 129_000, "the new price, and nothing for the month before");
    let what = What::Freeze { until: Some(month().1), code: "ordinary".into(), fee_minor: 0, once_on: None, extends: false, note: None };
    billing_help::change(&w, 0, month().0, what).await;
    assert_eq!(next_bills(&w, after_bills() + Months::new(1)).await, 129_000 - MONTH, "the whole month comes back at the price it was billed at");
    w.sound().await;
}

/// Somebody says yes, and another month is billed before the files come in. That month stays as it was billed too.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_between_the_question_and_the_yes(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    let later = after_bills() + Months::new(1);
    let dearer = with(files(&[row("Ma0", month().1)], &[]), &[(MS, "129.00", "139.00")]);
    let (path, _) = loaded_over(&w, &who, &dearer).await;
    assert_eq!(says_yes(&who, &path).await.status, StatusCode::ACCEPTED);
    assert_eq!(next_bills(&w, after_bills()).await, MONTH);

    let was = pays(&w).await;
    let (path, done) = loaded_over(&w, &who, &dearer).await;
    assert_eq!(pays(&w).await, was, "the yes was for a price from another day on");
    let d = asked(&done).remove(0);
    let moved = d["changed"].as_array().unwrap().iter().find(|c| c["what"] == "price_from").unwrap_or_else(|| panic!("{d}"));
    assert_eq!((&moved["before"], &moved["now"]), (&json!(after_bills()), &json!(later)), "{d}");
    assert_eq!(says_yes(&who, &path).await.status, StatusCode::ACCEPTED);
    loaded_over(&w, &who, &dearer).await;
    assert_eq!((next_bills(&w, later).await, costs(&w, after_bills()).await), (13_900, MONTH));
    w.sound().await;
}

/// A year that was billed ahead stays, and the new price is the one of the next year.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_year_billed_ahead_keeps_its_price(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    sqlx::query("UPDATE catalog.plan SET billing_cadence = 'yearly' WHERE id = (SELECT plan_id FROM memberships.membership WHERE club_id = $1)")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    w.billed().await;
    let renews = joined() + Months::new(12);
    let yearly = ("plans.csv", "One Club,monthly", "One Club,yearly");
    let d = agreed(&w, &who, &with(files(&[row("Ma0", renews - Days::new(1))], &[]), &[yearly, (MS, "129.00", "139.00")])).await;
    assert_eq!(d["price_from"], json!(renews), "{d}");
    assert_eq!((costs(&w, after_bills()).await, costs(&w, renews).await), (MONTH, 13_900));
    assert_eq!(next_bills(&w, after_bills()).await, 0);
    let id = billing_help::membership(&w, 0).await;
    let desk = with_person(&w.app, &["memberships.read", "people.read", "billing.read"]).await;
    let ahead = desk.get(&format!("/v1/memberships/{id}")).await;
    assert_eq!(ahead.status, StatusCode::OK, "{}", ahead.body);
    assert!(ahead.body.to_string().contains("139.00 USD, as the last import brought it."), "{}", ahead.body);
    assert_eq!(next_bills(&w, renews).await, 13_900);
}

fn priced(rows: &str) -> (&'static str, String) {
    ("price_changes", format!("id,membership_id,starts_on,ends_on,amount,currency\n{rows}"))
}

/// The files give the price a date of its own. Inside days that were billed it begins with the first one that was not, and the question names both.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dated_price_begins_after_the_billed_days(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    let (inside, first) = (month().0 + Days::new(9), after_bills());
    let second = first + Months::new(1);
    // A price for a time that reaches into billed days, and the usual one from a day within them.
    let rows = format!("R1,Ma0,{inside},,149.00,USD\nR2,Ma0,{inside},{},20.00,USD\n", second - Days::new(1));
    let d = agreed(&w, &who, &files(&[row("Ma0", month().1)], &[priced(&rows)])).await;
    let now = d["differs"][0]["now"].as_str().unwrap();
    for price in
        [format!("149.00 USD from {first} ({inside} in the files)"), format!("20.00 USD from {first} ({inside} in the files) to {}", second - Days::new(1))]
    {
        assert!(now.contains(&price), "{d}");
    }
    assert_eq!((&d["differs"][0]["what"], &d["price_from"]), (&json!("later_prices"), &json!(first)), "{d}");
    assert_eq!([costs(&w, inside).await, costs(&w, month().1).await, costs(&w, first).await, costs(&w, second).await], [MONTH, MONTH, 2_000, 14_900]);
    assert_eq!(next_bills(&w, first).await, 2_000);

    // The price for a time is over and billed, and the files no longer have it. What was billed stays.
    let gone = files(&[row("Ma0", second - Days::new(1))], &[priced(&format!("R1,Ma0,{inside},,149.00,USD\n"))]);
    let (_, done) = loaded_over(&w, &who, &gone).await;
    assert_eq!(asked(&done).len(), 0, "{done}");
    assert_eq!((costs(&w, first).await, next_bills(&w, second).await), (2_000, 14_900));
    w.sound().await;
}

/// A date after the billed days holds as it is written.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_dated_price_after_the_billed_days_holds_from_its_day(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    let from = after_bills() + Months::new(1);
    let d = agreed(&w, &who, &files(&[row("Ma0", month().1)], &[priced(&format!("R1,Ma0,{from},,149.00,USD\n"))])).await;
    assert_eq!((&d["differs"][0]["now"], &d["price_from"]), (&json!(format!("149.00 USD from {from}")), &json!(null)), "{d}");
    assert_eq!((next_bills(&w, after_bills()).await, next_bills(&w, from).await), (MONTH, 14_900));
}

/// A price that is over before the first open day changes nothing any more, and the row says what to do instead.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_for_billed_days_alone_is_refused(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    let was = pays(&w).await;
    let (path, done) = loaded_over(&w, &who, &files(&[row("Ma0", month().1)], &[priced(&format!("R1,Ma0,{},{},20.00,USD\n", month().0, month().1))])).await;
    assert_eq!((asked(&done).len(), pays(&w).await), (0, was), "{done}");
    let problems = who.get(&format!("{path}/problems")).await.body;
    let p = problems.as_array().unwrap().iter().find(|p| p["old_id"] == "R1").unwrap_or_else(|| panic!("{problems}"));
    assert!(p["severity"] == "refused" && p["message"].as_str().unwrap().contains("give a credit or add a charge in Harbor"), "{p}");
    assert_eq!(next_bills(&w, after_bills()).await, MONTH);
}

/// What a month costs with this price on each of its days, as a bill has it: each price takes what is owed by its last day, less what was owed before it.
fn month_at(first: NaiveDate, price: impl Fn(NaiveDate) -> i64) -> i64 {
    let days: Vec<i64> = first.iter_days().take_while(|d| *d < first + Months::new(1)).map(price).collect();
    let all = days.len() as i64;
    let owed = |price: i64, days: i64| price * days / all;
    (1..=all).zip(&days).map(|(n, price)| owed(*price, n) - owed(*price, n - 1)).sum()
}

/// Harbor billed this month. Then the files have these prices for a time, in days from the first one that is not billed.
/// The month stays as it was billed, and the next two cost what the files say, with every night in between.
async fn prices_for_a_time(pool: PgPool, usual: &str, minor: i64, times: &[(i64, i64, i64)]) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    let (first, second) = (after_bills(), after_bills() + Months::new(1));
    let on = |n: i64| first + chrono::Duration::days(n);
    let rows: String = times.iter().enumerate().map(|(n, (from, to, price))| format!("R{n},Ma0,{},{},{}.00,USD\n", on(*from), on(*to), price / 100)).collect();
    let next = with(files(&[row("Ma0", month().1)], &[priced(&rows)]), &[(MS, "129.00", usual)]);
    agreed(&w, &who, &next).await;
    let price = |day: NaiveDate| {
        let time = times.iter().find(|(from, to, _)| (on(*from)..=on(*to)).contains(&day));
        if day < first { MONTH } else { time.map_or(minor, |t| t.2) }
    };
    for of in [first, second] {
        assert_eq!(next_bills(&w, of).await, month_at(of, price), "{of}");
        for day in [month().0, month().1, first, on(4), on(5), on(14), on(15), second] {
            assert_eq!(costs(&w, day).await, price(day), "{day}");
        }
    }
    // The files as they were bring nothing new.
    let before = bills(&w).await;
    let again = with(files(&[row("Ma0", second + Months::new(1) - Days::new(1))], &[priced(&rows)]), &[(MS, "129.00", usual)]);
    loaded_over(&w, &who, &again).await;
    assert_eq!((next_bills(&w, second + Months::new(1)).await, before), (minor, bills(&w).await.iter().map(|b| (b.0.clone(), b.1 - minor)).collect()));
    w.sound().await;
}

macro_rules! for_a_time { ($($name:ident $usual:expr, $minor:expr, $times:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { prices_for_a_time(pool, $usual, $minor, &$times).await }
)* } }
for_a_time! {
    a_time_begins_in_billed_days "129.00", 12_900, [(-10, 14, 11_900)];
    a_time_begins_in_billed_days_under_a_new_price "139.00", 13_900, [(-10, 14, 11_900)];
    a_time_follows_another "129.00", 12_900, [(-10, 4, 2_000), (5, 14, 11_900)];
    a_time_follows_another_under_a_new_price "139.00", 13_900, [(-10, 4, 2_000), (5, 14, 11_900)];
    a_time_begins_after_billed_days_under_a_new_price "139.00", 13_900, [(5, 14, 11_900)];
}

/// A time that is over within the billed days is refused, and the new price beside it waits for its yes like any other.
async fn a_time_within_billed_days(pool: PgPool, from: i64, to: i64) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    let on = |n: i64| after_bills() + chrono::Duration::days(n);
    let times = priced(&format!("R1,Ma0,{},{},20.00,USD\n", on(from), on(to)));
    let (path, done) = loaded_over(&w, &who, &with(files(&[row("Ma0", month().1)], &[times]), &[(MS, "129.00", "139.00")])).await;
    let problems = who.get(&format!("{path}/problems")).await.body;
    assert!(problems.as_array().unwrap().iter().any(|p| p["old_id"] == "R1" && p["severity"] == "refused"), "{problems}");
    assert_eq!(asked(&done).len(), 1, "{done}");
    assert_eq!(says_yes(&who, &path).await.status, StatusCode::ACCEPTED);
    loaded_over(&w, &who, &with(files(&[row("Ma0", month().1)], &[]), &[(MS, "129.00", "139.00")])).await;
    assert_eq!([next_bills(&w, after_bills()).await, next_bills(&w, after_bills() + Months::new(1)).await], [13_900, 13_900]);
    assert_eq!([costs(&w, month().0).await, costs(&w, month().1).await], [MONTH, MONTH]);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_time_lies_within_billed_days(pool: PgPool) {
    a_time_within_billed_days(pool, -12, -1).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_time_ends_in_billed_days(pool: PgPool) {
    a_time_within_billed_days(pool, -45, -10).await;
}

/// The files brought another price after a bill, and then a person gives it a price for a time in Harbor. What they change
/// of billed days comes back on the next bill, and every other billed day keeps its price.
async fn a_person_changes_it(pool: PgPool, before_the_night: bool, times: &[(NaiveDate, NaiveDate)]) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    let (first, second) = (after_bills(), after_bills() + Months::new(1));
    agreed(&w, &who, &with(files(&[row("Ma0", month().1)], &[]), &[(MS, "129.00", "139.00")])).await;
    if !before_the_night {
        nights_to(&w, month().1).await;
    }
    let desk = with_person(&w.app, &["memberships.read", "memberships.write", "memberships.except", "people.read", "billing.read"]).await;
    let path = format!("/v1/memberships/{}/changes", billing_help::membership(&w, 0).await);
    for (from, to) in times {
        let ask = json!({ "kind": "price", "price_minor": 2_000, "price_reason": "promotion", "on": from, "until": to, "reason": "Asked at the desk", "waive": true });
        let seen = send(&desk, "POST", &format!("{path}/preview"), ask.clone(), None).await;
        let made = send(&desk, "POST", &path, ask, seen.body["version"].as_i64()).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    }
    let usual = |day: NaiveDate| if day < first { MONTH } else { 13_900 };
    // It is taken off the usual price of its first day, and stays that much below it.
    let price = |day: NaiveDate| usual(day) - times.iter().find(|(from, to)| (*from..=*to).contains(&day)).map_or(0, |(from, _)| usual(*from) - 2_000);
    let back = month_at(month().0, price) - MONTH;
    assert_eq!(next_bills(&w, first).await, month_at(first, price) + back);
    assert_eq!(next_bills(&w, second).await, month_at(second, price));
    w.sound().await;
}

macro_rules! by_a_person { ($($name:ident $times:expr;)*) => { $(
    mod $name {
        use super::*;
        #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
        async fn before_the_night(pool: PgPool) { a_person_changes_it(pool, true, &$times).await }
        #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
        async fn after_the_night(pool: PgPool) { a_person_changes_it(pool, false, &$times).await }
    }
)* } }
by_a_person! {
    a_persons_time_begins_in_billed_days [(today(), after_bills() + Days::new(14))];
    a_persons_time_lies_within_billed_days [(today(), month().1)];
    a_persons_time_is_one_billed_day [(today(), today())];
    a_persons_time_follows_another [(today(), after_bills() + Days::new(4)), (after_bills() + Days::new(5), after_bills() + Days::new(14))];
}

fn today() -> NaiveDate {
    harbor::billing::settings::today("America/New_York")
}

/// What a file says once for all days can't be another thing for days that were billed, so a person makes that change in Harbor.
async fn is_changed_in_harbor(pool: PgPool, what: &str, changes: &[(&str, &str, &str)]) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    w.billed().await;
    let both = with(files(&[row("Ma0", month().1)], &[]), &[("plans.csv", "One Club,monthly\n", "One Club,monthly\nLb,Two Clubs,monthly\n")]);
    let clubs = ("clubs.csv", "Ca,Tidewater a,America/New_York,USD,US\n", "Ca,Tidewater a,America/New_York,USD,US\nCb,Tidewater b,America/New_York,USD,US\n");
    let next = with(with(both, &[clubs]), changes);
    let was = pays(&w).await;
    let (path, done) = loaded_over(&w, &who, &next).await;
    let d = asked(&done).remove(0);
    assert_eq!(d["differs"][0]["what"], what, "{d}");
    assert!(d["cannot"].as_str().unwrap().contains("in Harbor"), "{d}");
    assert_eq!(says_yes(&who, &path).await.status, StatusCode::CONFLICT);
    loaded_over(&w, &who, &next).await;
    assert_eq!(pays(&w).await, was);
    // A key reads the reason without the names.
    let problems = with_key(&w.app, ALL).await.get(&format!("{path}/problems")).await.body;
    let kind = "No file can change this any more. Make the change in Harbor.";
    assert!(problems.as_array().unwrap().iter().any(|p| p["message"] == kind), "{problems}");
    assert_eq!(next_bills(&w, after_bills()).await, MONTH);
}

macro_rules! changed_in_harbor { ($($name:ident $what:expr, $change:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { is_changed_in_harbor(pool, $what, &[$change]).await }
)* } }
changed_in_harbor! {
    another_payer_after_a_bill "payer", (MS, "Ca,Pa0", "Ca,N1");
    another_plan_after_a_bill "plan", (MS, "Ma0,La", "Ma0,Lb");
    another_club_after_a_bill "club", (MS, "La,Ca,", "La,Cb,");
    another_cadence_after_a_bill "cadence", ("plans.csv", "One Club,monthly", "One Club,yearly");
    another_first_day_after_a_bill "starts_on", (MS, &format!("active,{}", joined()), &format!("active,{}", joined() + Months::new(1)));
    another_currency_after_a_bill "price", (MS, "129.00,USD", "129.00,EUR");
}

/// A fixed amount in dollars can't stay beside a price in euros, so nobody can say yes before it is ended.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_currency_waits_for_the_end_of_a_fixed_amount(pool: PgPool) {
    let (w, who) = shared(pool).await;
    // Staff changed the part, so the files no longer do.
    sqlx::query("UPDATE billing.split SET note = 'Agreed at the desk', version = version + 1 WHERE amount_minor IS NOT NULL").execute(&w.pool).await.unwrap();
    let next = with(files(&[row("Ma0", before())], &[parts("N1,,amount,40.00,EUR,")]), &[(MS, "129.00,USD", "139.00,EUR")]);
    let was = pays(&w).await;
    let (path, done) = loaded_as(&w, &who, &next, false).await;
    let no = says_yes(&who, &path).await;
    loaded_as(&w, &who, &next, false).await;
    assert_eq!(pays(&w).await, was, "a fixed amount in one currency and the price in another");
    assert_eq!(no.status, StatusCode::CONFLICT, "{}", no.body);
    let why = "Someone pays a fixed amount in USD for this membership, and the files have it in EUR. End their part in Harbor first, and add it again after the change.";
    assert_eq!(asked(&done)[0]["cannot"], why);

    sqlx::query("UPDATE billing.split SET ends_on = $1, version = version + 1 WHERE amount_minor IS NOT NULL").bind(before()).execute(&w.pool).await.unwrap();
    let (path, done) = loaded_as(&w, &who, &next, false).await;
    let d = asked(&done).remove(0);
    assert_eq!((&d["cannot"], d["pays"].as_array().unwrap().last().unwrap()["now_minor"].as_i64()), (&json!(null), Some(13_900)), "{d}");
    assert_eq!(says_yes(&who, &path).await.status, StatusCode::ACCEPTED);
    let (_, done) = loaded_as(&w, &who, &next, false).await;
    assert_eq!(asked(&done).len(), 0);
    assert_ne!(pays(&w).await, was);
}

/// One yes is for the price and the part, and both are written by the same load, also when it is cut off after every file.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_and_a_part_are_written_together(pool: PgPool) {
    let (w, who) = shared(pool).await;
    let next = with(files(&[row("Ma0", before())], &[parts(DI)]), &[(MS, "129.00", "139.00"), (PAYERS, "40.00", "60.00")]);
    let (id, _) = sent(&w, &who, &next).await;
    yes_to_all(&w, &who, id).await;
    let r = send(&who, "POST", &format!("/v1/imports/{id}/load"), json!({ "overwrite": true }), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    let program = crate::common::program(&w.app).await;
    let price = "SELECT max(amount_minor)::bigint FROM memberships.membership_price_line l JOIN memberships.membership m ON m.id = l.membership_id WHERE m.club_id = $1";
    let mut between = 0;
    // Each turn writes a part of the files and stops.
    while !harbor::imports::load(&program, id, Some(std::time::Instant::now())).await.unwrap() {
        if w.number(price).await == 13_900 && di_pays(&w).await == ["Di 4000 USD"] {
            between += 1;
            assert!(harbor::imports::half_written(&mut w.pool.acquire().await.unwrap(), w.club).await.unwrap(), "nobody is billed in between");
            let ask = json!({ "club_id": w.club, "month": month().0, "compare": false });
            assert_eq!(w.ask("POST", "/v1/billing/runs", ask).await.status, StatusCode::CONFLICT);
        }
    }
    assert_eq!(between, 1, "the load was cut off between the two");
    assert_eq!((w.number(price).await, di_pays(&w).await), (13_900, vec!["Di 6000 USD".to_string()]));
    assert_eq!(took(&w).await, 7_900, "Di has no way to pay, and owes 60.00");
}

/// A freeze that is new or longer makes Harbor charge less. One that loses days makes it charge more, so it waits.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_that_loses_days_waits(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let from = month().0 + Months::new(1);
    let freeze = |from: NaiveDate, days: u64| {
        files(&[row("Ma0", before())], &[("freezes", format!("id,membership_id,starts_on,ends_on\nF1,Ma0,{from},{}\n", from + Days::new(days)))])
    };
    let days = async || {
        w.text("SELECT f.starts_on || ' ' || (f.ends_on - f.starts_on) FROM memberships.membership_freeze f JOIN memberships.membership m ON m.id = f.membership_id WHERE m.club_id = $1").await
    };
    for long in [10, 20] {
        let (id, _) = sent(&w, &who, &freeze(from, long)).await;
        assert_eq!(asked(&who.get(&format!("/v1/imports/{id}")).await.body).len(), 0, "new or longer");
        loaded(&w, &who, id).await;
        assert_eq!(days().await, [format!("{from} {long}")]);
    }
    for (begins, long) in [(from, 5), (from + Days::new(2), 3)] {
        let was = days().await;
        let (id, _) = sent(&w, &who, &freeze(begins, long)).await;
        let d = asked(&who.get(&format!("/v1/imports/{id}")).await.body);
        assert_eq!(d[0]["differs"][0]["what"], "freezes", "{d:?}");
        loaded(&w, &who, id).await;
        assert_eq!(days().await, was, "nobody said yes");
        let (id, _) = sent(&w, &who, &freeze(begins, long)).await;
        yes_to_all(&w, &who, id).await;
        loaded(&w, &who, id).await;
        assert_eq!(days().await, [format!("{begins} {long}")]);
    }
}

/// A complete export without a freeze would have Harbor charge for its days. One that is over stays, and that is said.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_that_is_gone_waits(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    let (first, today) = (month().0, ago(0));
    let over = (first - Months::new(3), first - Months::new(3) + Days::new(9));
    let comes = (first + Months::new(1), first + Months::new(1) + Days::new(9));
    let later = (first + Months::new(3), first + Months::new(3) + Days::new(9));
    assert!(over.1 < today && today < comes.0);
    let with_these = |all: &[(&str, (NaiveDate, NaiveDate))]| {
        let rows: String = all.iter().map(|(id, (from, to))| format!("{id},Ma0,{from},{to}\n")).collect();
        files(&[row("Ma0", before())], &[("freezes", format!("id,membership_id,starts_on,ends_on\n{rows}"))])
    };
    let here = async || {
        w.text("SELECT string_agg(f.starts_on::text, ' ' ORDER BY f.starts_on) FROM memberships.membership_freeze f JOIN memberships.membership m ON m.id = f.membership_id WHERE m.club_id = $1").await
    };
    let (id, _) = sent(&w, &who, &with_these(&[("F1", over), ("F2", comes), ("F3", later)])).await;
    loaded(&w, &who, id).await;
    let all = here().await;
    assert_eq!(all, [format!("{} {} {}", over.0, comes.0, later.0)]);

    for again in [false, true] {
        let (id, _) = sent(&w, &who, &with_these(&[("F3", later)])).await;
        let d = asked(&who.get(&format!("/v1/imports/{id}")).await.body);
        assert_eq!((d.len(), &d[0]["differs"]), (1, &json!([{ "what": "freezes", "before": format!("{} to {}", comes.0, comes.1), "now": "none" }])), "{d:?}");
        let problems = who.get(&format!("/v1/imports/{id}/problems")).await.body;
        let about = |key: &str| problems.as_array().unwrap().iter().filter(|p| p["old_id"] == key).map(|p| p["severity"].as_str().unwrap()).collect::<Vec<_>>();
        assert_eq!(about("F2"), ["refused"], "{problems}");
        assert_eq!(about("F1"), if again { vec![] } else { vec!["warning"] }, "it is said once: {problems}");
        loaded(&w, &who, id).await;
        assert_eq!(here().await, all, "nobody said yes");
    }
    let (id, _) = sent(&w, &who, &with_these(&[("F3", later)])).await;
    yes_to_all(&w, &who, id).await;
    loaded(&w, &who, id).await;
    assert_eq!(here().await, [format!("{} {}", over.0, later.0)]);
}

/// Another person on a membership whose price stays the same is no question of money.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_person_comes_in_without_a_question(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let more = with(files(&[row("Ma0", before())], &[]), &[(MP, "MPa0,Ma0,Pa0\n", "MPa0,Ma0,Pa0\nMPx,Ma0,N1\n")]);
    load(&w, &more, true).await;
    assert_eq!(
        w.number("SELECT count(*) FROM memberships.membership_person p JOIN memberships.membership m ON m.id = p.membership_id WHERE m.club_id = $1").await,
        2
    );
}

/// A new membership shows who else pays for it, and a yes holds only for that.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_to_another_part(pool: PgPool) {
    let di = ("membership_payers", format!("{PARTS}S1,Mx,K1,,amount,40.00,USD,\nS2,Mx,N1,,rest,,,\n"));
    an_answer_for_something_else(pool, "shared", &[(PAYERS, "40.00", "90.00")], &[di]).await;
}
fn next() -> (NaiveDate, NaiveDate) {
    let first = month().0 + Months::new(1);
    (first, first + Months::new(1) - Days::new(1))
}

/// What waits for somebody to say who is right.
async fn in_question(w: &World) -> Vec<Value> {
    let found = w.get(&format!("/v1/billing/said-paid?club_id={}", w.club)).await;
    let days = found["days"].as_array().unwrap().clone();
    assert_eq!(found["count"], json!(days.len()), "{found}");
    days
}

async fn answer(w: &World, who: &Client, days: &[Value], harbor_is_right: bool) -> common::Reply {
    let ids: Vec<&Value> = days.iter().map(|d| &d["id"]).collect();
    let body = json!({ "ids": ids, "harbor_is_right": harbor_is_right, "reason": "Asked the other system" });
    send(who, "POST", &format!("/v1/clubs/{}/billing/said-paid", w.club), body, None).await
}

/// Bills next month to its end.
async fn bills_next(w: &World) -> Uuid {
    let run = w.looked_at(next().0, false).await;
    let path = format!("/v1/billing/runs/{run}");
    let version = w.get(&path).await["version"].as_i64();
    let r = send(&w.desk, "POST", &path, json!({ "action": "start" }), version).await;
    if r.status.is_success() {
        assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    } else {
        assert!(r.status == StatusCode::CONFLICT && r.body.to_string().contains("waits for an answer"), "{}", r.body);
    }
    run
}

/// Harbor has billed this month for two payers. The files say that the other system was paid by one of them for the next one as well.
async fn next_month_is_paid_over_there(pool: PgPool, overwrite: bool, harbor_is_right: bool) {
    let w = world(app(pool), &["good", "good"]).await;
    assert_eq!(took(&w).await, 2 * MONTH);
    let ahead = files(&[row("Ma0", next().1)], &[]);
    let i = load(&w, &ahead, overwrite).await;
    let c = memberships(&i);
    assert_eq!((c.kept, c.refused, c.waiting.len(), c.updated), (0, 1, 1, 0), "the setting changes nothing here: {c:?}");
    let days = in_question(&w).await;
    assert_eq!((days.len(), &days[0]["paid_to"], &days[0]["not_billed"], &days[0]["import_id"]), (1, &json!(next().1), &json!(true), &json!(i.id)), "{days:?}");

    // The other payer is billed, and this one waits in the run with the reason.
    let run = bills_next(&w).await;
    assert_eq!(w.provider_took().await, 3 * MONTH);
    let items = w.get(&format!("/v1/billing/runs/{run}/items?waits=true")).await;
    let item = &items["items"][0];
    assert_eq!(
        (&items["count"], &item["account_id"], &item["state"], &item["said_paid_to"]),
        (&json!(1), &json!(w.accounts[0]), &json!("held"), &json!(next().1)),
        "{items}"
    );
    assert_eq!(item["waits_for"].as_array().unwrap().len(), 1, "{item}");

    // The database refuses the days as well, whoever asks.
    let no = sqlx::query(
        "INSERT INTO billing.billed_days (id, membership_id, club_id, first_day, last_day, billed_by, amount_minor) SELECT gen_random_uuid(), id, club_id, $2, $3, 'harbor', 12900 FROM memberships.membership WHERE account_id = $1",
    )
    .bind(w.accounts[0])
    .bind(next().0)
    .bind(next().1)
    .execute(&w.pool)
    .await
    .unwrap_err();
    assert!(no.to_string().contains("somebody has to say first"), "{no}");

    // The same file again asks nothing more.
    load(&w, &ahead, overwrite).await;
    assert_eq!(in_question(&w).await.len(), 1);
    assert_eq!(answer(&w, &with_key(&w.app, ALL).await, &days, harbor_is_right).await.status, StatusCode::FORBIDDEN);
    let who = with_person(&w.app, ALL).await;
    let r = answer(&w, &who, &days, harbor_is_right).await;
    assert_eq!((r.status, &r.body), (StatusCode::OK, &json!({ "answered": 1 })));
    assert_eq!(answer(&w, &who, &days, harbor_is_right).await.status, StatusCode::CONFLICT, "it is answered");
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    let taken = if harbor_is_right { 4 * MONTH } else { 3 * MONTH };
    assert_eq!(w.provider_took().await, taken);
    let through: Option<NaiveDate> =
        sqlx::query_scalar("SELECT billed_through FROM memberships.membership WHERE account_id = $1").bind(w.accounts[0]).fetch_one(&w.pool).await.unwrap();
    assert_eq!(through, Some(next().1));
    // An answer stays an answer.
    let i = load(&w, &ahead, overwrite).await;
    assert_eq!((memberships(&i).refused, in_question(&w).await.len()), (0, 0));
    w.sound().await;
    assert_eq!(w.provider_took().await, taken);
    let kept = if harbor_is_right { "membership.days_not_paid" } else { "membership.days_paid_elsewhere" };
    let told: Vec<String> = sqlx::query_scalar("SELECT concat_ws(' ', actor ->> 'kind', after ->> 'reason') FROM platform.audit_log WHERE action = $1")
        .bind(kept)
        .fetch_all(&w.pool)
        .await
        .unwrap();
    assert_eq!(told, ["staff Asked the other system"]);
}

macro_rules! paid_over_there { ($($name:ident $overwrite:expr, $harbor:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { next_month_is_paid_over_there(pool, $overwrite, $harbor).await }
)* } }
paid_over_there! {
    next_month_is_paid_and_harbor_keeps_its_rows false, false;
    next_month_is_paid_and_the_files_replace_them true, false;
    next_month_is_not_paid_and_harbor_keeps_its_rows false, true;
    next_month_is_not_paid_and_the_files_replace_them true, true;
}

/// Saying yes to the file on its import has the same effect.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_at_the_import_answers_for_the_days_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    assert_eq!(took(&w).await, MONTH);
    let who = with_person(&w.app, ALL).await;
    let ahead = files(&[row("Ma0", next().1)], &[]);
    let (id, _) = sent(&w, &who, &ahead).await;
    loaded(&w, &who, id).await;
    assert_eq!(in_question(&w).await.len(), 1);
    let (id, _) = sent(&w, &who, &ahead).await;
    yes_to_all(&w, &who, id).await;
    loaded(&w, &who, id).await;
    let left = in_question(&w).await;
    assert!(left.iter().all(|d| d["not_billed"] == false), "{left:?}");
    bills_next(&w).await;
    assert_eq!(w.provider_took().await, MONTH);
}

const DEARER: i64 = 13_900;

/// Two payers were billed this month. The files have another price for the first one, and call the next month paid as well.
async fn dearer_and_paid_ahead(pool: PgPool) -> (World, Client, Folder) {
    let w = world(app(pool), &["good", "good"]).await;
    assert_eq!(took(&w).await, 2 * MONTH);
    let who = with_person(&w.app, ALL).await;
    (w, who, with(files(&[row("Ma0", next().1)], &[]), &[(MS, "129.00", "139.00")]))
}

/// Loads the files as they are, and returns what waits for a yes.
async fn again(w: &World, who: &Client, files: &Folder) -> Vec<Value> {
    let (id, _) = sent(w, who, files).await;
    put_in(w, who, id).await;
    asked(&who.get(&format!("/v1/imports/{id}")).await.body)
}

/// What the first payer's membership costs on a day.
async fn costs_on(w: &World, day: NaiveDate) -> i64 {
    sqlx::query_scalar("SELECT p.amount_minor FROM memberships.membership m CROSS JOIN LATERAL memberships.price_on(m.id, $2) p WHERE m.account_id = $1")
        .bind(w.accounts[0])
        .bind(day)
        .fetch_one(&w.pool)
        .await
        .unwrap()
}

/// What it costs after next month.
async fn price(w: &World) -> i64 {
    costs_on(w, next().1 + Days::new(1)).await
}

fn another_price() -> Value {
    json!([{ "what": "price", "before": "129.00 USD", "now": "139.00 USD" }])
}

/// A yes to another price is no answer about the days, which still wait.
async fn the_price_first(pool: PgPool, harbor_is_right: bool) {
    let (w, who, there) = dearer_and_paid_ahead(pool).await;
    let waits = again(&w, &who, &there).await;
    assert_eq!(waits.len(), 1, "{waits:?}");
    let days_in = json!({ "what": "billed_through", "before": month().1, "now": next().1 });
    assert_eq!((&waits[0]["differs"], &waits[0]["also_paid"]), (&another_price(), &days_in), "{waits:?}");
    assert_eq!(waits[0]["price_from"], json!(next().0), "the new price begins in the days that the files call paid, so nobody is billed for them yet");
    let days = in_question(&w).await;
    assert_eq!((days.len(), &days[0]["differs"], &days[0]["paid_to"]), (1, &another_price(), &json!(next().1)), "{days:?}");

    let (id, _) = sent(&w, &who, &there).await;
    assert_eq!(asked(&yes_to_all(&w, &who, id).await).len(), 0);
    put_in(&w, &who, id).await;
    assert_eq!(price(&w).await, DEARER);
    for _ in 0..2 {
        let days = in_question(&w).await;
        assert_eq!(
            (days.len(), &days[0]["differs"], &days[0]["not_billed"], &days[0]["settled_to"]),
            (1, &json!([]), &json!(true), &json!(month().1)),
            "{days:?}"
        );
        assert_eq!(again(&w, &who, &there).await.len(), 0, "the price is answered");
    }
    let run = bills_next(&w).await;
    assert_eq!(w.provider_took().await, 3 * MONTH, "only the other payer");

    let r = answer(&w, &who, &in_question(&w).await, harbor_is_right).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    let taken = 3 * MONTH + if harbor_is_right { DEARER } else { 0 };
    assert_eq!(w.provider_took().await, taken);
    assert_eq!((again(&w, &who, &there).await.len(), in_question(&w).await.len()), (0, 0));
    w.sound().await;
    assert_eq!(w.provider_took().await, taken);
}

/// An answer about the days is no yes to another price, which still waits.
async fn the_days_first(pool: PgPool, harbor_is_right: bool) {
    let (w, who, there) = dearer_and_paid_ahead(pool).await;
    again(&w, &who, &there).await;
    let run = bills_next(&w).await;
    assert_eq!(w.provider_took().await, 3 * MONTH, "only the other payer");

    let days = in_question(&w).await;
    if harbor_is_right {
        let no = answer(&w, &who, &days, true).await;
        assert!(no.status == StatusCode::CONFLICT && no.body.to_string().contains("the price was 129.00 USD and is 139.00 USD now"), "{}", no.body);
        assert_eq!(in_question(&w).await.len(), 1);
        assert_eq!((&days[0]["prices_minor"], &days[0]["first_day"], &days[0]["currency"]), (&json!([MONTH]), &json!(next().0), &json!("USD")), "{days:?}");
        let other = at_the_price(&w, &who, &days, DEARER).await;
        assert!(other.status == StatusCode::CONFLICT && other.body.to_string().contains("not what you saw"), "{}", other.body);
        assert_eq!(at_the_price(&w, &with_key(&w.app, ALL).await, &days, MONTH).await.status, StatusCode::FORBIDDEN);
        assert_eq!(in_question(&w).await.len(), 1);
        let r = at_the_price(&w, &who, &days, MONTH).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let told: Value =
            sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'membership.days_not_paid'").fetch_one(&w.pool).await.unwrap();
        assert_eq!(
            (&told["amount_minor"], &told["currency"], &told["from"], &told["to"]),
            (&json!(MONTH), &json!("USD"), &json!(next().0), &json!(next().1)),
            "{told}"
        );
    } else {
        assert_eq!(answer(&w, &who, &days, false).await.status, StatusCode::OK);
    }
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    let taken = if harbor_is_right { 4 * MONTH } else { 3 * MONTH };
    assert_eq!((w.provider_took().await, price(&w).await), (taken, MONTH));
    for _ in 0..2 {
        let waits = again(&w, &who, &there).await;
        assert_eq!((waits.len(), &waits[0]["differs"], &waits[0]["also_paid"]), (1, &another_price(), &json!(null)), "{waits:?}");
        assert_eq!((in_question(&w).await.len(), price(&w).await), (0, MONTH));
    }

    let (id, _) = sent(&w, &who, &there).await;
    yes_to_all(&w, &who, id).await;
    put_in(&w, &who, id).await;
    assert_eq!((price(&w).await, in_question(&w).await.len()), (DEARER, 0));
    assert_eq!((again(&w, &who, &there).await.len(), in_question(&w).await.len()), (0, 0));
    w.sound().await;
    assert_eq!(w.provider_took().await, taken, "the new price is for later months");
}

async fn at_the_price(w: &World, who: &Client, days: &[Value], price: i64) -> common::Reply {
    let ids: Vec<&Value> = days.iter().map(|d| &d["id"]).collect();
    let body = json!({ "ids": ids, "harbor_is_right": true, "at_prices_minor": [price], "reason": "Asked the other system" });
    send(who, "POST", &format!("/v1/clubs/{}/billing/said-paid", w.club), body, None).await
}

/// Somebody lets Harbor bill the days at the old price, and the yes to the new one comes before the bill. It starts after those days.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_yes_to_the_price_starts_after_the_days_billed_at_the_old_one(pool: PgPool) {
    let (w, who, there) = dearer_and_paid_ahead(pool).await;
    again(&w, &who, &there).await;
    assert_eq!(at_the_price(&w, &who, &in_question(&w).await, MONTH).await.status, StatusCode::OK);
    let (id, _) = sent(&w, &who, &there).await;
    let waits = asked(&yes_to_all(&w, &who, id).await);
    assert_eq!((waits.len(), &waits[0]["billed_first_to"]), (1, &json!(next().1)), "{waits:?}");
    assert_eq!(waits[0]["price_from"], json!(next().1 + Days::new(1)), "{waits:?}");
    put_in(&w, &who, id).await;
    assert_eq!((price(&w).await, in_question(&w).await.len()), (MONTH, 0));
    bills_next(&w).await;
    assert_eq!(w.provider_took().await, 4 * MONTH, "both at the old price");

    let (id, _) = sent(&w, &who, &there).await;
    assert_eq!(asked(&yes_to_all(&w, &who, id).await).len(), 0);
    put_in(&w, &who, id).await;
    assert_eq!(price(&w).await, DEARER);
    // Another look at the same month finds nothing more to bill, and the month after has the new price.
    let run = w.looked_at(next().0, false).await;
    let items = w.get(&format!("/v1/billing/runs/{run}/items")).await;
    assert!(items["items"].as_array().unwrap().iter().all(|i| i["total_minor"] == 0), "{items}");
    assert_eq!((costs_on(&w, next().0).await, w.provider_took().await), (MONTH, 4 * MONTH));
    let billed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id WHERE m.account_id = $1 AND d.first_day = $2",
    )
    .bind(w.accounts[0])
    .bind(next().0)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(billed, 1);
    w.sound().await;
}

macro_rules! two_questions { ($($name:ident $order:ident, $harbor:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { $order(pool, $harbor).await }
)* } }
two_questions! {
    a_yes_to_the_price_and_then_the_files_are_right the_price_first, false;
    a_yes_to_the_price_and_then_harbor_is_right the_price_first, true;
    the_files_are_right_and_then_a_yes_to_the_price the_days_first, false;
    harbor_is_right_and_then_a_yes_to_the_price the_days_first, true;
}

/// A price from a later day on comes in a file of its own, and a yes to it says nothing about the days either.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_later_price_leaves_the_days_open_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    assert_eq!(took(&w).await, MONTH);
    let who = with_person(&w.app, ALL).await;
    let from = next().1 + Days::new(1);
    let there = files(&[row("Ma0", next().1)], &[("price_changes", format!("id,membership_id,starts_on,amount,currency\nR1,Ma0,{from},139.00,USD\n"))]);
    let waits = again(&w, &who, &there).await;
    assert_eq!((waits.len(), &waits[0]["differs"][0]["what"]), (1, &json!("later_prices")), "{waits:?}");
    let days = in_question(&w).await;
    assert_eq!((days.len(), &days[0]["not_billed"], &days[0]["differs"][0]["what"]), (1, &json!(true), &json!("later_prices")), "{days:?}");
    let (id, _) = sent(&w, &who, &there).await;
    yes_to_all(&w, &who, id).await;
    put_in(&w, &who, id).await;
    let days = in_question(&w).await;
    assert_eq!((days.len(), &days[0]["not_billed"], &days[0]["differs"]), (1, &json!(true), &json!([])), "{days:?}");
    bills_next(&w).await;
    assert_eq!(w.provider_took().await, MONTH);
}

/// The file comes when the bill is made and the card is not asked yet. Nobody is charged before the answer, and then once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_between_the_bill_and_the_card_holds_the_charge(pool: PgPool) {
    let app = app(pool);
    let stopped = async |w: &World, n: usize| {
        let run = w.started().await;
        assert!(stops::run(n, runs::bill(&crate::common::program(&w.app).await, run, None)).await.is_none(), "it stops before the end");
        w.nobody_at_a_run().await;
        run
    };
    // Other clubs show how far a run has to come.
    let mut n = 1;
    loop {
        let other = club(app.clone(), &format!("s{n}x"), &["good"]).await;
        stopped(&other, n).await;
        if other.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await > 0 {
            break;
        }
        n += 1;
    }
    let w = world(app, &["good"]).await;
    let run = stopped(&w, n).await;
    let made = w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await;
    assert_eq!((made, w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await), (1, 0));
    load(&w, &files(&[row("Ma0", month().1)], &[]), false).await;
    let days = in_question(&w).await;
    assert_eq!((days.len(), &days[0]["billed_too"], &days[0]["not_billed"]), (1, &json!("open"), &json!(false)), "{days:?}");
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    assert_eq!(w.provider_took().await, 0, "the check is at the charge too");
    let who = with_person(&w.app, ALL).await;
    let no = answer(&w, &who, &days, false).await;
    assert!(no.status == StatusCode::CONFLICT && no.body.to_string().contains("still open"), "{}", no.body);
    assert_eq!(answer(&w, &who, &days, true).await.status, StatusCode::OK);
    let club = harbor::billing::settings::club(&mut w.pool.acquire().await.unwrap(), w.club).await.unwrap();
    for _ in 0..2 {
        runs::held_back(&crate::common::program(&w.app).await, &club).await.unwrap();
        assert_eq!(w.provider_took().await, MONTH);
    }
    w.sound().await;
}

/// The card was charged when the file comes. Somebody sees that it may be paid twice, nothing is given back, and nobody waits for it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_after_the_charge_shows_what_may_be_paid_twice(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    assert_eq!(took(&w).await, MONTH);
    let there = files(&[row("Ma0", month().1)], &[]);
    load(&w, &there, false).await;
    let days = in_question(&w).await;
    assert_eq!((days.len(), &days[0]["billed_too"], &days[0]["not_billed"]), (1, &json!("closed"), &json!(false)), "{days:?}");
    assert_eq!(w.number("SELECT count(*) FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = $1").await, 0);
    bills_next(&w).await;
    assert_eq!(w.provider_took().await, 2 * MONTH, "the next month is no question");
    let who = with_person(&w.app, ALL).await;
    assert_eq!(answer(&w, &who, &days, false).await.status, StatusCode::OK);
    load(&w, &there, false).await;
    assert_eq!((in_question(&w).await.len(), w.provider_took().await), (0, 2 * MONTH));
}

/// Harbor passed over last month and billed this one. A file that calls last month paid is asked about, although Harbor's last billed day is later.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_was_passed_over_is_asked_about_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    assert_eq!(took(&w).await, MONTH);
    let there = files(&[row("Ma0", before())], &[]);
    load(&w, &there, false).await;
    assert_eq!(in_question(&w).await.len(), 0, "Harbor has only billed since");
    let last_month = month().0 - Months::new(1);
    sqlx::query("INSERT INTO billing.missed_days (id, membership_id, club_id, first_day, last_day) SELECT gen_random_uuid(), id, club_id, $2, $3 FROM memberships.membership WHERE account_id = $1")
        .bind(w.accounts[0])
        .bind(last_month)
        .bind(before())
        .execute(&w.pool)
        .await
        .unwrap();
    load(&w, &there, false).await;
    let days = in_question(&w).await;
    assert_eq!(
        (days.len(), &days[0]["paid_to"], &days[0]["not_billed"], &days[0]["settled_to"], &days[0]["billed_too"]),
        (1, &json!(before()), &json!(true), &json!(last_month - Days::new(1)), &json!(null)),
        "{days:?}"
    );
    let who = with_person(&w.app, ALL).await;
    let r = answer(&w, &who, &days, false).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(in_question(&w).await.len(), 0);
    let closed: Vec<(NaiveDate, NaiveDate)> =
        sqlx::query_as("SELECT first_day, last_day FROM billing.billed_days WHERE club_id IS NULL AND billed_by <> 'harbor' ORDER BY 1")
            .fetch_all(&w.pool)
            .await
            .unwrap();
    assert_eq!(closed, [(last_month, before())], "only the days that were open");
    let left = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    assert_eq!(left["count"], 0, "{left}");
    load(&w, &there, false).await;
    assert_eq!((in_question(&w).await.len(), took(&w).await), (0, MONTH));
}

/// Somebody has left, and Harbor has not billed their last month. A file that calls it paid is asked about like any other.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_month_of_somebody_who_left_is_asked_about_too(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.let_days_go_back().await;
    let last_month = month().0 - Months::new(1);
    sqlx::query("UPDATE memberships.membership SET billed_through = $2, ends_on = $3, state = 'ended' WHERE account_id = $1")
        .bind(w.accounts[0])
        .bind(last_month - Days::new(1))
        .bind(before())
        .execute(&w.pool)
        .await
        .unwrap();
    load(&w, &files(&[row("Ma0", before())], &[]), false).await;
    let days = in_question(&w).await;
    assert_eq!((days.len(), &days[0]["paid_to"], &days[0]["not_billed"]), (1, &json!(before()), &json!(true)), "{days:?}");
    let who = with_person(&w.app, ALL).await;
    assert_eq!(answer(&w, &who, &days, false).await.status, StatusCode::OK);
    assert_eq!(in_question(&w).await.len(), 0);
}

/// Whoever begins to pay a part while a question is open waits as well, and the regular work says so in the kept row of a debt.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_payer_of_a_membership_in_question_waits_too(pool: PgPool) {
    let w = world(app(pool), &["good", "declined"]).await;
    assert_eq!(took(&w).await, MONTH);
    load(&w, &files(&[row("Ma0", next().1)], &[]), false).await;
    let days = in_question(&w).await;
    assert_eq!(days.len(), 1);
    let row = async || -> (bool, bool, bool) {
        debts::refresh(&w.app).await.unwrap();
        let sql = "SELECT o.sure_until = '-infinity', o.needs_person, (o.*) IS NOT DISTINCT FROM (n.*) FROM billing.owing o CROSS JOIN LATERAL billing.owing_now(ARRAY[o.account_id]) n WHERE o.account_id = $1 AND o.open_minor > 0";
        sqlx::query_as(sql).bind(w.accounts[1]).fetch_one(&w.pool).await.unwrap()
    };
    let (asked, _, same) = row().await;
    assert_eq!((asked, same), (false, true), "nothing is asked about what this payer pays");
    sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on) SELECT gen_random_uuid(), id, $2, 4000, $3 FROM memberships.membership WHERE account_id = $1")
        .bind(w.accounts[0])
        .bind(w.accounts[1])
        .bind(next().0)
        .execute(&w.pool)
        .await
        .unwrap();
    let off = "SELECT count(*) FROM billing.owing_off($1)";
    assert_eq!(w.number(off).await, 0, "a row that waits for the regular work is no fault");
    assert_eq!(row().await, (true, true, true), "a person is needed before this payer is charged");
    let who = with_person(&w.app, ALL).await;
    let r = answer(&w, &who, &days, true).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let (asked, _, same) = row().await;
    assert_eq!((asked, same), (false, true), "the answer is given");
}

/// Holds a payer and their payment, as a run and a payment notice do, while `other` goes on as far as it can. Then it takes the
/// membership, as a run does. Whoever waits for the payer must not hold that one.
async fn beside<T>(w: &World, other: impl Future<Output = T>) -> T {
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM billing.account WHERE id = $1 FOR UPDATE").bind(w.accounts[0]).execute(&mut *tx).await.unwrap();
    once_it_waits(w, other, async {
        for next in [
            "SELECT 1 FROM memberships.membership WHERE account_id = $1 FOR UPDATE NOWAIT",
            "SELECT 1 FROM billing.payment WHERE account_id = $1 FOR UPDATE NOWAIT",
        ] {
            sqlx::query(next).bind(w.accounts[0]).execute(&mut *tx).await.expect("the payer is taken first");
        }
        tx.commit().await.unwrap();
    })
    .await
    .0
}

/// Does `then` when `other` has ended or waits for somebody. Says whether it waited.
async fn once_it_waits<T>(w: &World, other: impl Future<Output = T>, then: impl Future) -> (T, bool) {
    let done = Cell::new(false);
    let other = async {
        let said = other.await;
        done.set(true);
        said
    };
    let then = async {
        let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock')";
        let mut waited = false;
        for n in 0.. {
            waited = sqlx::query_scalar(waits).fetch_one(&w.pool).await.unwrap();
            if waited || done.get() {
                break;
            }
            assert!(n < 600, "it neither waits nor ends");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        then.await;
        waited
    };
    tokio::join!(other, then)
}

/// Files that ask about days, somebody who begins to pay, a payment notice and a run take turns, whoever comes first. Those whom the run
/// left out go on in it once somebody has answered, or once later files take the question back.
async fn never_in_a_circle(pool: PgPool, answered: bool) {
    let w = world(app(pool), &["good", "good"]).await;
    assert_eq!(took(&w).await, 2 * MONTH);
    let m = membership(&w, 0).await;
    let ben: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[1]).fetch_one(&w.pool).await.unwrap();

    // The run and the notice are first.
    let part = json!({ "membership_id": m, "person_id": ben, "amount_minor": 4000, "starts_on": next().0 });
    let r = beside(&w, send(&w.desk, "POST", "/v1/billing/splits", part, None)).await;
    assert!(r.status.is_success(), "{}", r.body);
    beside(&w, load(&w, &files(&[row("Ma0", next().1)], &[]), false)).await;
    assert_eq!(in_question(&w).await.len(), 1);

    // The files are first, and hold no payer: a notice goes on at once.
    sqlx::query("UPDATE billing.said_paid SET gone_at = now() WHERE membership_id = $1").bind(m).execute(&w.pool).await.unwrap();
    let mut files_first = w.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(m).execute(&mut *files_first).await.unwrap();
    sqlx::query("INSERT INTO billing.said_paid (id, membership_id, source, paid_to) SELECT gen_random_uuid(), membership_id, source, $2 FROM billing.said_paid WHERE membership_id = $1")
        .bind(m)
        .bind(next().1 + Days::new(1))
        .execute(&mut *files_first)
        .await
        .unwrap();
    let mut notice = w.pool.begin().await.unwrap();
    for held in [
        "SELECT 1 FROM billing.account WHERE id = ANY($1) ORDER BY id FOR UPDATE NOWAIT",
        "SELECT 1 FROM billing.payment WHERE account_id = ANY($1) FOR UPDATE NOWAIT",
    ] {
        sqlx::query(held).bind(&w.accounts).execute(&mut *notice).await.expect("the files hold no payer");
    }
    notice.commit().await.unwrap();

    // A run waits for them, and then leaves both payers of the membership out.
    let (run, waited) = once_it_waits(&w, bills_next(&w), async { files_first.commit().await.unwrap() }).await;
    assert!(waited, "the run came to the membership while the files held it");
    assert_eq!(w.provider_took().await, 2 * MONTH, "both payers of this membership wait");
    let left_out = async || w.get(&format!("/v1/billing/runs/{run}/items?waits=true")).await["count"].clone();
    said_paid::take_up(&w.app).await.unwrap();
    assert_eq!(left_out().await, 2, "nobody has answered yet");

    // The same run bills them, and not the next one.
    if answered {
        let who = with_person(&w.app, ALL).await;
        let r = answer(&w, &who, &in_question(&w).await, true).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    } else {
        load(&w, &files(&[row("Ma0", before())], &[]), false).await;
        assert_eq!(in_question(&w).await.len(), 0);
        said_paid::take_up(&w.app).await.unwrap();
    }
    assert_eq!(left_out().await, 0);
    assert!(runs::bill(&crate::common::program(&w.app).await, run, None).await.unwrap());
    assert_eq!((w.provider_took().await, left_out().await), (4 * MONTH, json!(0)));
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1 AND kind = 'bill'").await, 2, "one for each month");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_run_bills_whom_it_left_out_after_an_answer(pool: PgPool) {
    never_in_a_circle(pool, true).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_run_bills_whom_it_left_out_when_the_files_take_the_question_back(pool: PgPool) {
    never_in_a_circle(pool, false).await
}

/// When the time is not enough for everybody, the next round goes on after the last one, and nobody is worked out twice before all were.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_regular_work_goes_on_where_it_stopped(pool: PgPool) {
    let w = world(app(pool), &["declined"; 5]).await;
    w.billed().await;
    sqlx::query("INSERT INTO billing.said_paid (id, membership_id, source, paid_to) SELECT gen_random_uuid(), id, 'again', $2 FROM memberships.membership WHERE club_id = $1")
        .bind(w.club)
        .bind(next().1)
        .execute(&w.pool)
        .await
        .unwrap();
    debts::refresh(&w.app).await.unwrap();
    assert_eq!(w.number("SELECT count(*) FROM billing.owing WHERE club_id = $1 AND sure_until = '-infinity' AND needs_person").await, 5);
    let wrong =
        "SELECT count(*) FROM billing.owing o CROSS JOIN LATERAL billing.owing_now(ARRAY[o.account_id]) n WHERE o.club_id = $1 AND o.declined <> n.declined";
    for _ in 0..2 {
        sqlx::query("UPDATE billing.owing SET declined = NOT declined WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
        for left in [5, 3, 1, 0] {
            assert_eq!(w.number(wrong).await, left);
            if left > 0 {
                debts::refresh_some(&w.app, 2, Duration::ZERO).await.unwrap();
            }
        }
    }
}

/// Another day in a later file takes the question back, and asks its own when it is ahead too.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_newest_file_is_the_one_that_asks(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    assert_eq!(took(&w).await, MONTH);
    load(&w, &files(&[row("Ma0", next().1 + Months::new(1))], &[]), false).await;
    load(&w, &files(&[row("Ma0", next().1)], &[]), false).await;
    let days = in_question(&w).await;
    assert_eq!((days.len(), &days[0]["paid_to"]), (1, &json!(next().1)), "{days:?}");
    load(&w, &files(&[row("Ma0", before())], &[]), false).await;
    assert_eq!(in_question(&w).await.len(), 0);
    bills_next(&w).await;
    assert_eq!(w.provider_took().await, 2 * MONTH);
}

/// Harbor billed this month, and the files know nothing of it. That is every month at every club that moved.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn five_thousand_members_after_an_ordinary_month_ask_nothing(pool: PgPool) {
    const MANY: usize = 5_000;
    let w = world(app(pool), &["good"]).await;
    let all = |more: &str| {
        let mut people = String::from("id,first_name,last_name,birth_date\n");
        let mut rows = String::from("id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency,commitment_ends_on\n");
        let mut covered = String::from("id,membership_id,person_id\n");
        for n in 0..MANY {
            people += &format!("Q{n},Ada{n},Moss,1980-02-03\n");
            rows += &format!("N{n},La,Ca,Q{n},active,{},{},129.00,USD,{more}\n", joined(), before());
            covered += &format!("NP{n},N{n},Q{n}\n");
        }
        let club = "id,name,time_zone,currency,country\nCa,Tidewater a,America/New_York,USD,US\n";
        let plans = "id,name,billing_cadence\nLa,One Club,monthly\n";
        folder(&[("clubs", club), ("people", &people), ("plans", plans), ("memberships", &rows), ("membership_people", &covered)])
    };
    // They come in while the other system charges, and then Harbor does.
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    load(&w, &all(""), false).await;
    sqlx::query("DELETE FROM platform.run_by WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO billing.billed_days (id, membership_id, club_id, first_day, last_day, billed_by, amount_minor, tax_rates, prices_include_tax, made_of)
         SELECT gen_random_uuid(), id, club_id, $2, $3, 'harbor', 12900, '[]', false, '[]' FROM memberships.membership WHERE club_id = $1",
    )
    .bind(w.club)
    .bind(month().0)
    .bind(month().1)
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE memberships.membership SET billed_through = $2, version = version + 1 WHERE club_id = $1")
        .bind(w.club)
        .bind(month().1)
        .execute(&w.pool)
        .await
        .unwrap();
    for overwrite in [false, true] {
        // Every row says something new that is no money, so each of them is looked at.
        let i = load(&w, &all(&(month().1 + Months::new(if overwrite { 3 } else { 2 })).to_string()), overwrite).await;
        let c = memberships(&i);
        assert_eq!((c.refused, c.waiting.len(), in_question(&w).await.len()), (0, 0, 0), "{overwrite}: {c:?}");
        assert_eq!(c.updated, MANY as i64);
    }
    let through = "SELECT count(*) FROM memberships.membership WHERE club_id = $1 AND billed_through = (SELECT max(last_day) FROM billing.billed_days)";
    assert_eq!(w.number(through).await, MANY as i64 + 1, "Harbor's day stays");
}

/// Somebody changed the price in Harbor, and the files bring another one. Harbor keeps its own, and says so.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_in_harbor_stays_and_the_import_names_what_differs(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    assert_eq!(took(&w).await, MONTH);
    let who = with_person(&w.app, &["memberships.read", "memberships.sell", "memberships.write", "people.read"]).await;
    let id = membership(&w, 0).await;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    let ask = json!({ "kind": "price", "price_minor": 9_900, "price_reason": "staff_override", "on": next().0, "reason": "Agreed at the desk" });
    let r = send(&who, "POST", &format!("/v1/memberships/{id}/changes"), ask, Some(version.into())).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    for overwrite in [false, true] {
        let i = load(&w, &with(files(&[row("Ma0", before())], &[]), &[(MS, "129.00", "139.00")]), overwrite).await;
        let said = said(&w, &i).await;
        assert!(said.len() == 1 && said[0].1.contains("changed in Harbor") && said[0].1.contains("139.00"), "{said:?}");
        assert_eq!((memberships(&i).waiting.len(), memberships(&i).updated), (0, 0));
    }
    // Each row is told of once, whatever it says about the days.
    for (day, asks) in [(next().1, 1), (month().0 + Days::new(4), 0)] {
        let i = load(&w, &with(files(&[row("Ma0", day)], &[]), &[(MS, "129.00", "139.00")]), true).await;
        let all = all_said(&w, &i).await;
        assert!(all.len() == 1 && all[0].contains("139.00") && all[0].contains("isn't followed") == (asks == 0), "{all:?}");
        assert_eq!((memberships(&i).refused, in_question(&w).await.len()), (1, asks));
    }
}

/// All that an import says about its memberships, refused or not.
async fn all_said(w: &World, i: &Import) -> Vec<String> {
    sqlx::query_scalar("SELECT message FROM platform.import_problem WHERE batch_id = $1 AND file = 'memberships' ORDER BY 1")
        .bind(i.id)
        .fetch_all(&w.pool)
        .await
        .unwrap()
}

/// Somebody agrees on a price for later, so the membership has a change of its own and costs what it did until then.
async fn changed_at_the_desk(w: &World) {
    let who = with_person(&w.app, &["memberships.read", "memberships.sell", "memberships.write", "people.read"]).await;
    let id = membership(w, 0).await;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    let on = next().0 + Months::new(1);
    let ask = json!({ "kind": "price", "price_minor": 9_900, "price_reason": "staff_override", "on": on, "reason": "Agreed at the desk" });
    let r = send(&who, "POST", &format!("/v1/memberships/{id}/changes"), ask, Some(version.into())).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
}

async fn nothing_is_said(w: &World, files: &Folder) {
    for overwrite in [false, true] {
        let i = load(w, files, overwrite).await;
        let c = memberships(&i);
        assert_eq!((all_said(w, &i).await, c.refused, c.waiting.len(), in_question(w).await.len()), (vec![], 0, 0, 0), "{c:?}");
    }
}

/// The membership was changed in Harbor and Harbor billed it. Then a file calls the next month paid.
async fn harbor_bills_and_then_the_file(pool: PgPool, harbor_is_right: bool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    changed_at_the_desk(&w).await;
    assert_eq!(took(&w).await, MONTH);
    nothing_is_said(&w, &files(&[row("Ma0", before())], &[])).await;
    let ahead = files(&[row("Ma0", next().1)], &[]);
    for overwrite in [false, true] {
        let i = load(&w, &ahead, overwrite).await;
        let c = memberships(&i);
        assert_eq!((c.kept, c.refused, c.waiting.len(), all_said(&w, &i).await, in_question(&w).await.len()), (1, 0, 0, vec![], 1), "one question and no more");
    }
    assert_eq!(
        w.text("SELECT billed_through::text FROM memberships.membership WHERE club_id = $1").await,
        [month().1.to_string()],
        "a file alone moves no day"
    );
    assert_eq!(answer(&w, &who, &in_question(&w).await, harbor_is_right).await.status, StatusCode::OK);
    nothing_is_said(&w, &ahead).await;
    bills_next(&w).await;
    assert_eq!(w.provider_took().await, if harbor_is_right { 2 * MONTH } else { MONTH });
    assert_eq!(w.text("SELECT billed_through::text FROM memberships.membership WHERE club_id = $1").await, [next().1.to_string()]);
    nothing_is_said(&w, &ahead).await;

    let early = month().0 + Days::new(4);
    let i = load(&w, &files(&[row("Ma0", early)], &[]), true).await;
    let all = all_said(&w, &i).await;
    assert!(all.len() == 1 && all[0].contains(&format!("{early}, isn't followed")), "{all:?}");
    assert_eq!((memberships(&i).kept, memberships(&i).refused, in_question(&w).await.len()), (1, 0, 0));
    w.sound().await;
}

/// The file calls this month paid before Harbor has billed any of it, and the membership was changed in Harbor.
async fn the_file_and_then_harbor_bills(pool: PgPool, harbor_is_right: bool) {
    let w = world(app(pool), &["good"]).await;
    let who = with_person(&w.app, ALL).await;
    changed_at_the_desk(&w).await;
    let ahead = files(&[row("Ma0", month().1)], &[]);
    for overwrite in [false, true] {
        let i = load(&w, &ahead, overwrite).await;
        let c = memberships(&i);
        assert_eq!((c.refused, c.waiting.len(), all_said(&w, &i).await.len(), in_question(&w).await.len()), (1, 1, 1, 1), "{c:?}");
    }
    // Another price beside it is told of as well.
    let i = load(&w, &with(files(&[row("Ma0", month().1)], &[]), &[(MS, "129.00", "139.00")]), true).await;
    let price = all_said(&w, &i).await.into_iter().filter(|m| m.contains("changed in Harbor") && m.contains("139.00")).count();
    assert_eq!((price, memberships(&i).refused, in_question(&w).await.len()), (1, 1, 1));

    assert_eq!(answer(&w, &who, &in_question(&w).await, harbor_is_right).await.status, StatusCode::OK);
    nothing_is_said(&w, &ahead).await;
    let first = if harbor_is_right { MONTH } else { 0 };
    assert_eq!(took(&w).await, first);
    nothing_is_said(&w, &ahead).await;
    bills_next(&w).await;
    assert_eq!(w.provider_took().await, first + MONTH);
    nothing_is_said(&w, &ahead).await;
    w.sound().await;
}

macro_rules! changed_and_paid { ($($name:ident $what:ident $harbor:expr;)*) => { $(
    #[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
    async fn $name(pool: PgPool) { $what(pool, $harbor).await }
)* } }
changed_and_paid! {
    changed_here_then_billed_then_the_files_are_right harbor_bills_and_then_the_file false;
    changed_here_then_billed_then_harbor_is_right harbor_bills_and_then_the_file true;
    changed_here_then_the_files_are_right_then_billed the_file_and_then_harbor_bills false;
    changed_here_then_harbor_is_right_then_billed the_file_and_then_harbor_bills true;
}
