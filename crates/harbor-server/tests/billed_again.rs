//! No file makes Harbor bill days a second time.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::collections::BTreeSet;

use adyen_help::moved;
use axum::http::StatusCode;
use billing_help::{World, month, send, world};
use chrono::{Days, Months, NaiveDate};
use common::{Client, actor, app, folder, with_key, with_person};
use harbor::app::Job;
use harbor::billing::runs;
use harbor::imports::{Counts, Import, run_folder, zip_up};
use harbor_core::check::Folder;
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
        let why = if day.is_empty() { "billed_through is empty".to_string() } else { format!("billed up to {until}") };
        assert!(said[0].1.contains(&why) && (day.is_empty() || said[0].1.contains("give the member a credit")), "{said:?}");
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
    let freeze = |from: NaiveDate, to: NaiveDate| [("freezes", format!("id,membership_id,starts_on,ends_on\nF1,Ma0,{from},{to}\n"))];
    for (from, to) in [(first, last), (first - Months::new(4), first - Months::new(3))] {
        let i = load(&w, &files(&[row("Ma0", last)], &freeze(from, to)), true).await;
        assert_eq!(i.counts.iter().map(|c| c.refused).sum::<i64>(), 0);
        assert_eq!(took(&w).await, MONTH);
    }
    // Paid ahead over there, by one month.
    let i = load(&w, &files(&[row("Ma0", last + Months::new(1))], &[]), true).await;
    assert_eq!((memberships(&i).refused, memberships(&i).updated), (0, 1));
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

async fn loaded(w: &World, who: &Client, id: Uuid) -> Value {
    let r = send(who, "POST", &format!("/v1/imports/{id}/load"), json!({ "overwrite": true }), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    crate::common::program(&w.app).await.run(Job::Load(id), None).await.unwrap();
    let done = who.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!((&done["state"], &done["reconcile"]["agrees"]), (&json!("done"), &json!(true)), "{done}");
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
    let mut new = files(&[row("Mb0", "")], &[]);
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
    for day in [(before() - Months::new(1)).to_string(), String::new()] {
        let i = run_folder(&app, &files(&[row("Ma0", day)], &[]), "corrected", false, &actor()).await.unwrap();
        assert_eq!((memberships(&i).updated, memberships(&i).refused), (1, 0));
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

    for rows in [[row("Ma0", "")], [row("Ma0", before() - Months::new(1))], [row("Ma9", before())]] {
        let (id, counts) = sent(&w, &who, &method(&rows)).await;
        assert_eq!(counts["refused"].as_i64().unwrap() + counts["kept"].as_i64().unwrap(), 1, "{counts}");
        assert_eq!(loaded(&w, &who, id).await["refused"], 1);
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
        assert!(no.body["detail"].as_str().unwrap().contains("Say for each who billed it"), "{}", no.body);
        assert_eq!(m.chargeable().await, [""; 0]);
        for d in due.as_array().unwrap() {
            let answer = json!({ "memberships": [d["membership_id"]], "through": d["to"], "reason": "Their report of the last run" });
            let r = send(&m.lead, "PUT", &format!("{turn}/unbilled"), answer, None).await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        }
        assert_eq!(m.lead.get(&format!("{turn}/unbilled")).await.body, json!([]));
        assert!(!confirm().await.body["detail"].as_str().unwrap_or_default().contains("Say for each who billed it"));
        m.back(&turn).await;
    }
    assert_eq!(m.number("SELECT count(*) FROM memberships.membership WHERE billed_through IS NULL").await, 0);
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
    a_file_that_comes_while_credit_waits(pool, &[row("Ma0", before())], "Harbor would bill those days again").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_membership_while_credit_waits(pool: PgPool) {
    a_file_that_comes_while_credit_waits(pool, &[row("Ma0", month().1), row("Mn", before())], "the same membership or a second one").await;
}
