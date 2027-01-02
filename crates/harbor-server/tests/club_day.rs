//! What begins, ends or falls due goes by the day it is at the club. Each test runs where the day is
//! behind UTC and where it is ahead of it. At any hour one of the two is on another day than UTC.
#![allow(clippy::unwrap_used)]

mod common;
mod town;

use std::fs::{read_dir, read_to_string};
use std::path::{Path, PathBuf};

use chrono::{Datelike, Days, Months, NaiveDate, Utc};
use common::club::*;
use harbor::demo;
use harbor::imports::{read_own, run_folder};
use harbor_core::bring;
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, id};
use uuid::Uuid;

const BEHIND: &str = "Pacific/Pago_Pago";
const AHEAD: &str = "Pacific/Kiritimati";

macro_rules! on_both_sides {
    ($($name:ident)*) => { $(mod $name {
        #[sqlx::test]
        async fn behind(pool: sqlx::PgPool) { super::$name(pool, super::BEHIND).await }
        #[sqlx::test]
        async fn ahead(pool: sqlx::PgPool) { super::$name(pool, super::AHEAD).await }
    })* };
}

on_both_sides! {
    the_day_of_a_club
    a_debt_moves_on_the_clubs_day
    a_company_stops_paying_after_the_clubs_day
    a_company_counts_what_holds_today
    an_agreement_may_end_today_and_no_sooner
    a_price_rises_tomorrow_at_the_soonest
    a_payer_is_eighteen_on_the_day
    a_right_holds_from_its_first_day_to_its_last
    a_block_holds_to_the_end_of_its_last_day
    a_person_and_a_household_begin_today
    a_freeze_that_is_brought_along_is_settled_today
    files_without_a_day_are_of_the_clubs_day
    a_pack_can_be_used_to_the_end_of_its_last_day
    a_program_called_off_ends_the_day_before
    a_payer_is_asked_about_to_the_end_of_their_last_day
    an_instructor_is_qualified_to_the_end_of_the_last_day
    a_membership_ends_soon_until_its_last_day_is_over
    a_month_counts_who_started_up_to_today
    the_stories_of_the_demo_are_told_on_the_clubs_day
}

fn today(zone: &str) -> NaiveDate {
    Utc::now().with_timezone(&zone.parse::<harbor_core::zone::Zone>().unwrap()).date_naive()
}

/// Both clubs in one time zone, and the day it is there.
async fn there(pool: PgPool, zone: &str) -> (Club, NaiveDate) {
    let c = open(pool).await;
    sqlx::query("UPDATE platform.club SET time_zone = $1").bind(zone).execute(&c.pool).await.unwrap();
    (c, today(zone))
}

async fn sql(c: &Club, text: String) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(text)).execute(&c.pool).await.unwrap();
}

async fn ok(c: &Club, method: &str, path: &str, version: Option<i64>, body: Value) -> Value {
    let r = c.send(method, path, version, body).await;
    assert!(r.status.is_success(), "{path} {} {}", r.status, r.body);
    r.body
}

/// Sells at the price that is shown first.
async fn sold(c: &Club, ask: Value) -> Value {
    let r = c.sell(ask).await;
    assert_eq!(r.status, 201, "{}", r.body);
    r.body
}

async fn no(c: &Club, method: &str, path: &str, version: Option<i64>, body: Value, says: &str) {
    let r = c.send(method, path, version, body).await;
    assert!(r.status.is_client_error() && r.body.to_string().contains(says), "{} {} does not say {says}", r.status, r.body);
}

async fn the_day_of_a_club(pool: PgPool, zone: &str) {
    let ask = async |pool: &PgPool, club: Option<&str>| {
        sqlx::query_scalar::<_, NaiveDate>("SELECT platform.today($1::uuid)").bind(club).fetch_one(pool).await.unwrap()
    };
    assert_eq!(ask(&pool, None).await, Utc::now().date_naive(), "nothing is known without a club");
    let (c, day) = there(pool, zone).await;
    assert_eq!((ask(&c.pool, Some(NORTH)).await, ask(&c.pool, None).await), (day, day));
    let other = if zone == AHEAD { BEHIND } else { AHEAD };
    sqlx::query("UPDATE platform.club SET time_zone = $1 WHERE id = $2::uuid").bind(other).bind(SOUTH).execute(&c.pool).await.unwrap();
    assert_eq!((ask(&c.pool, Some(NORTH)).await, ask(&c.pool, Some(SOUTH)).await), (day, today(other)));
    assert_eq!(ask(&c.pool, None).await, today(BEHIND), "for no club in particular it is the earliest");
}

async fn a_debt_moves_on_the_clubs_day(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    c.old(SOLO, ADA, 4900, -400, None).await;
    c.old(SOLO, CAM, 4900, -400, None).await;
    sql(&c, format!(
        "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
         SELECT gen_random_uuid(), '70000000-0000-7000-8000-000000000001', '2024-01-01', code, a.id, amount, 'USD', '{{\"name\":\"Test\"}}' FROM billing.account a, (VALUES ('receivable', 2500), ('opening', -2500)) x(code, amount) WHERE a.person_id = '{CAM}'"
    ))
    .await;
    let both = c.desk.get(&format!("/v1/people/{ADA}/merge/{CAM}")).await.body;
    let body = json!({ "other_id": CAM, "other_version": both["other"]["version"], "reason": "Same card" });
    ok(&c, "POST", &format!("/v1/people/{ADA}/merge"), both["keep"]["version"].as_i64(), body).await;
    let days: Vec<NaiveDate> =
        sqlx::query_scalar("SELECT DISTINCT entry_date FROM billing.ledger_entry WHERE entry_date > '2024-01-01'").fetch_all(&c.pool).await.unwrap();
    assert_eq!(days, [day]);
}

async fn company(c: &Club, day: NaiveDate) -> (Value, String) {
    let co = ok(c, "POST", "/v1/companies", None, json!({ "name": "Gull Boatyard" })).await;
    let path = format!("/v1/companies/{}", co["id"].as_str().unwrap());
    let half = json!({ "name": "Half", "who_qualifies": "Payroll", "basis_points": 5000, "family_allowed": 0, "starts_on": day - Days::new(10) });
    let co = ok(c, "POST", &format!("{path}/agreements"), None, half).await;
    (co["agreements_list"][0].clone(), path)
}

async fn a_company_stops_paying_after_the_clubs_day(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let (agreement, path) = company(&c, day).await;
    ok(&c, "POST", &format!("{path}/people"), None, json!({ "people": [{ "person_id": ADA }] })).await;
    let ask = json!({ "plan_id": SOLO, "club_id": NORTH, "holder_id": ADA, "payer_id": ADA, "starts_on": day, "agreement_id": agreement["id"], "reason": "Through work" });
    let held = sold(&c, ask).await;
    let list = c.desk.get(&path).await.body;
    let place = &list["people"][0];
    ok(&c, "POST", &format!("/v1/company-people/{}/leave", place["id"].as_str().unwrap()), place["version"].as_i64(), json!({})).await;
    let held = c.read(held["id"].as_str().unwrap()).await;
    assert_eq!(held["shares"][0]["to"], json!(day), "today is the last day they share: {held}");
    let left: NaiveDate = sqlx::query_scalar("SELECT left_on FROM people.company_employee").fetch_one(&c.pool).await.unwrap();
    assert_eq!(left, day);
}

async fn a_company_counts_what_holds_today(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let (agreement, path) = company(&c, day).await;
    ok(&c, "POST", &format!("{path}/people"), None, json!({ "people": [{ "person_id": ADA }] })).await;
    let ask = json!({ "plan_id": SOLO, "club_id": NORTH, "holder_id": ADA, "payer_id": ADA, "starts_on": day, "agreement_id": agreement["id"], "reason": "Through work" });
    sold(&c, ask).await;
    let billing = common::with_key(&c.app, &["billing.read", "people.read"]).await;
    let counts = async || {
        let (one, all, paying) = (c.desk.get(&path).await.body, c.desk.get("/v1/companies").await.body, billing.get("/v1/billing/companies").await.body);
        assert_eq!((&all[0]["shares"], &all[0]["agreements"]), (&one["shares"], &one["agreements"]));
        let plan = one["people"][0]["plan"].is_string();
        (one["shares"].as_i64().unwrap(), one["agreements_list"][0]["used_by"].as_i64().unwrap(), paying[0]["members"].as_i64().unwrap(), plan)
    };
    let (before, after) = (day - Days::new(1), day + Days::new(1));
    for (from, to, held) in [(day, day, 1), (day, after, 1), (before, before, 0), (after, after, 0)] {
        sql(&c, format!("UPDATE memberships.membership_share SET starts_on = '{from}', ends_on = '{to}'")).await;
        assert_eq!(counts().await, (held, held, held, to >= day), "from {from} to {to}");
    }
    for (last, still) in [(day, 1), (before, 0)] {
        sql(&c, format!("UPDATE people.company_agreement SET ends_on = '{last}'")).await;
        assert_eq!(c.desk.get(&path).await.body["agreements"], still, "to {last}");
    }
}

async fn an_agreement_may_end_today_and_no_sooner(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let (agreement, _) = company(&c, day).await;
    let (path, version) = (format!("/v1/company-agreements/{}", agreement["id"].as_str().unwrap()), agreement["version"].as_i64());
    let until = |day: NaiveDate| json!({ "who_qualifies": "Payroll", "family_allowed": 0, "ends_on": day });
    no(&c, "PATCH", &path, version, until(day - Days::new(1)), "Choose today or a later day").await;
    ok(&c, "PATCH", &path, version, until(day)).await;
}

async fn a_price_rises_tomorrow_at_the_soonest(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let rise =
        |club: Option<&str>, on: NaiveDate| json!({ "plan_id": FAMILY, "club_id": club, "effective_on": on, "how": "to", "amount": 14900, "reason": "Costs" });
    no(&c, "POST", "/v1/price-increases", None, rise(Some(NORTH), day), "still ahead").await;
    ok(&c, "POST", "/v1/price-increases", None, rise(Some(NORTH), day + Days::new(1))).await;
    // For every club the day must not have begun at any of them.
    sqlx::query("UPDATE platform.club SET time_zone = $1 WHERE id = $2::uuid").bind(AHEAD).bind(SOUTH).execute(&c.pool).await.unwrap();
    no(&c, "POST", "/v1/price-increases", None, rise(None, today(AHEAD)), "still ahead").await;
    ok(&c, "POST", "/v1/price-increases", None, rise(None, today(AHEAD) + Days::new(1))).await;
}

async fn a_payer_is_eighteen_on_the_day(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let ask = json!({ "plan_id": SOLO, "club_id": NORTH, "holder_id": BEN, "payer_id": BEN, "starts_on": day, "reason": "Walked in" });
    let born = async |day: NaiveDate| {
        sqlx::query("UPDATE people.person SET birth_date = $1 WHERE id = $2::uuid").bind(day - Months::new(18 * 12)).bind(BEN).execute(&c.pool).await.unwrap();
    };
    born(day + Days::new(1)).await;
    no(&c, "POST", "/v1/memberships", None, ask.clone(), "under 18").await;
    born(day).await;
    sold(&c, ask).await;
}

async fn a_right_holds_from_its_first_day_to_its_last(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let tie = |ends: NaiveDate| json!({ "from_person_id": ADA, "to_person_id": DOT, "kind": "guardian", "rights": ["book_for"], "ends_on": ends });
    no(&c, "POST", "/v1/relationships", None, tie(day - Days::new(1)), "Choose today or a later day").await;
    ok(&c, "POST", "/v1/relationships", None, tie(day)).await;
    let began: NaiveDate = sqlx::query_scalar("SELECT starts_on FROM people.relationship").fetch_one(&c.pool).await.unwrap();
    assert_eq!(began, day);
    let may = async |from: NaiveDate, to: NaiveDate| {
        sqlx::query("UPDATE people.relationship SET starts_on = $1, ends_on = $2").bind(from).bind(to).execute(&c.pool).await.unwrap();
        let mut db = c.pool.acquire().await.unwrap();
        harbor::schedule::rules::books_for(&mut db, ADA.parse::<Uuid>().unwrap(), DOT.parse::<Uuid>().unwrap()).await.unwrap()
    };
    assert!(may(day, day).await);
    assert!(!may(day - Days::new(5), day - Days::new(1)).await);
    assert!(!may(day + Days::new(1), day + Days::new(5)).await);
}

async fn a_block_holds_to_the_end_of_its_last_day(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let ask = json!({ "plan_id": SOLO, "club_id": NORTH, "holder_id": ADA, "payer_id": ADA, "starts_on": day, "reason": "Walked in" });
    let until = async |last: NaiveDate| {
        sql(&c, format!(
            "DELETE FROM people.block; INSERT INTO people.block (id, person_id, club_id, scope, reason, starts_on, ends_on, made_by) VALUES (gen_random_uuid(), '{ADA}', '{NORTH}', '{{buy}}', 'Unpaid', '{}', '{last}', '{{\"name\":\"Test\"}}')",
            day - Days::new(5)
        ))
        .await;
    };
    until(day).await;
    no(&c, "POST", "/v1/memberships", None, ask.clone(), "blocked from buying").await;
    until(day - Days::new(1)).await;
    sold(&c, ask).await;
}

async fn a_person_and_a_household_begin_today(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let new = ok(&c, "POST", "/v1/people", None, json!({ "first_name": "Ida", "last_name": "Quay", "birth_date": day, "home_club_id": NORTH })).await;
    ok(&c, "POST", "/v1/households", None, json!({ "name": "Quay", "person_id": new["id"] })).await;
    let days: Vec<NaiveDate> =
        sqlx::query_scalar("SELECT joined_on FROM people.person WHERE last_name = 'Quay' UNION ALL SELECT joined_on FROM people.household_member")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert_eq!(days, [day, day]);
}

async fn a_freeze_that_is_brought_along_is_settled_today(pool: PgPool, zone: &str) {
    let app = common::app(pool.clone());
    let files = common::folder(&[
        ("clubs", &format!("id,name,time_zone,currency,country\nC1,Tidewater North,{zone},USD,US\n")),
        ("plans", "id,name,billing_cadence\nL1,One Club,monthly\n"),
        (
            "memberships",
            "id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\nM1,L1,C1,P1,frozen,2024-01-01,2024-01-31,49.00,USD\n",
        ),
        ("membership_people", "id,membership_id,person_id\nMP1,M1,P1\n"),
        ("freezes", "id,membership_id,starts_on\nF1,M1,2024-02-01\n"),
    ]);
    let done = run_folder(&app, &files, "old", false, &common::actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let next: Option<NaiveDate> = sqlx::query_scalar("SELECT next_on FROM memberships.membership").fetch_one(&pool).await.unwrap();
    assert_eq!(next, Some(today(zone)));
}

async fn files_without_a_day_are_of_the_clubs_day(_: PgPool, zone: &str) {
    let day = today(zone);
    let folder = tempfile::tempdir().unwrap();
    let text = format!(
        "Member ID,First Name,Last Name,Membership Type,Start Date,Expiration Date,Monthly Dues,Account Balance\n1,Ada,Moss,Solo,2024-01-01,{day},49.00,10.00\n2,Cam,Reed,Solo,2024-01-01,{},49.00,0\n3,Eve,Lund,Solo,{day},,49.00,0\n",
        day - Days::new(1)
    );
    std::fs::write(folder.path().join("members.csv"), &text).unwrap();
    let tables = bring::read(&bring_folder(&text)).unwrap();
    let mut recipe = bring::guess(&tables.iter().map(bring::sketch).collect::<Vec<_>>());
    recipe.defaults = serde_json::from_value(
        json!({ "club": "Tidewater", "time_zone": zone, "currency": "USD", "country": "US", "cadence": "monthly", "balance_means": "owed" }),
    )
    .unwrap();
    std::fs::write(folder.path().join(bring::RECIPE_FILE), serde_json::to_vec(&recipe).unwrap()).unwrap();
    let (made, _) = read_own(folder.path()).unwrap();
    let file = |name: &str| String::from_utf8(made[name].clone()).unwrap();
    let (memberships, balances) = (file("memberships.csv"), file("balances.csv"));
    let state = |line: usize| ["active", "ended", "pending"].into_iter().find(|s| memberships.lines().nth(line).unwrap().split(',').any(|c| c == *s));
    assert_eq!((state(1), state(2), state(3)), (Some("active"), Some("ended"), Some("active")), "{memberships}");
    assert!(balances.lines().nth(1).unwrap().contains(&day.to_string()), "{balances}");
}

fn bring_folder(text: &str) -> harbor_core::check::Folder {
    harbor_core::check::Folder::from([("members.csv".to_string(), text.as_bytes().to_vec())])
}

async fn town(pool: PgPool, zone: &str) -> (Town, NaiveDate) {
    let t = Town::new(pool).await;
    sqlx::query("UPDATE platform.club SET time_zone = $1").bind(zone).execute(&t.app.pool).await.unwrap();
    (t, today(zone))
}

async fn a_pack_can_be_used_to_the_end_of_its_last_day(pool: PgPool, zone: &str) {
    let (t, day) = town(pool, zone).await;
    let who = t.people(1, "1990-05-06", false).await[0];
    let last = async |last: NaiveDate| {
        t.sql(&format!("DELETE FROM bookings.pack; INSERT INTO bookings.pack (id, person_id, entitlement, name, sessions, expires_on) VALUES (gen_random_uuid(), '{who}', 'classes', 'Ten classes', 10, '{last}')")).await.unwrap();
    };
    let shown = async || t.get(&format!("/v1/people/{who}/bookings")).await["packs"].as_array().unwrap().len();
    last(day - Days::new(1)).await;
    assert_eq!(shown().await, 0);
    last(day).await;
    assert_eq!(shown().await, 1);
    // What a class costs goes by the day of the class. Late in the evening is another day in UTC.
    let class = day + Days::new(2);
    let session = t.add(&format!("{class}T{}", if zone == AHEAD { "06:00" } else { "20:00" }), json!({})).await;
    let ask = json!({ "session_id": session["id"], "person_id": who });
    last(class - Days::new(1)).await;
    assert!(t.refused("/v1/bookings", ask.clone(), 422).await.contains("no membership or pack"));
    last(class).await;
    assert_eq!(t.made("/v1/bookings", ask).await["covered_by"], "pack");
}

async fn a_program_called_off_ends_the_day_before(pool: PgPool, zone: &str) {
    let (t, day) = town(pool, zone).await;
    let season = json!({ "club_id": t.club, "kind": "term", "name": "Term", "starts_on": day, "ends_on": day + Days::new(27), "state": "published" });
    let season = t.made("/v1/seasons", season).await;
    let mut program = json!({ "season_id": season["id"], "activity_id": t.class, "name": "Splash", "capacity": 2, "waitlist_size": 2, "state": "published" });
    let made = t.made("/v1/programs", program.clone()).await;
    let first = day + Days::new(1);
    let weekly = json!({ "activity_id": t.class, "club_id": t.club, "offering_id": made["id"], "weekdays": [harbor::schedule::time::weekday(first)], "at_time": "16:00",
        "starts_on": first, "ends_on": first + Days::new(20), "weeks_ahead": 20, "publishes": true });
    t.made("/v1/schedule/patterns", weekly).await;
    t.sql(&format!("UPDATE bookings.pattern SET starts_on = '{}'", day - Days::new(20))).await.unwrap();
    let path = format!("/v1/programs/{}", id(&made));
    let now = t.get(&path).await;
    program["state"] = json!("cancelled");
    program["reason"] = json!("The pool is closed");
    let r = t.change("PUT", &path, &now["version"], program).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let ends: NaiveDate = sqlx::query_scalar("SELECT ends_on FROM bookings.pattern").fetch_one(&t.app.pool).await.unwrap();
    assert_eq!(ends, day - Days::new(1));
    assert_eq!(t.number("SELECT count(*) FROM bookings.session WHERE state <> 'cancelled'").await, 0);
}

/// Before a switch every payer is looked at, also one who pays a part for the last time today.
async fn a_payer_is_asked_about_to_the_end_of_their_last_day(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let family = c.old(FAMILY, ADA, 12900, -400, None).await;
    sql(&c, format!(
        "WITH a AS (INSERT INTO billing.account (id, person_id, club_id, currency) VALUES (gen_random_uuid(), '{BEN}', '{NORTH}', 'USD') RETURNING id)
         INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on, ends_on) SELECT gen_random_uuid(), '{family}', id, 4000, '2024-01-01', '{day}' FROM a"
    ))
    .await;
    let payers = async || {
        let mut db = c.pool.acquire().await.unwrap();
        let all = harbor::moves::joins::payers(&mut db, NORTH.parse().unwrap(), Uuid::nil()).await.unwrap();
        all.into_iter().filter_map(|p| p.person_id).collect::<Vec<Uuid>>()
    };
    let ben: Uuid = BEN.parse().unwrap();
    assert!(payers().await.contains(&ben));
    sql(&c, format!("UPDATE billing.split SET ends_on = '{}'", day - Days::new(1))).await;
    let left = payers().await;
    assert!(!left.contains(&ben) && left.contains(&ADA.parse().unwrap()));
}

async fn an_instructor_is_qualified_to_the_end_of_the_last_day(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let desk = common::with_key(&c.app, &["schedule.read"]).await;
    let (kind, class) = (Uuid::now_v7(), Uuid::now_v7());
    sql(&c, format!(
        "INSERT INTO bookings.qualification_kind (id, name) VALUES ('{kind}', 'Ride');
         WITH g AS (INSERT INTO bookings.activity_group (id, name) VALUES (gen_random_uuid(), 'Riding') RETURNING id),
           r AS (INSERT INTO bookings.booking_rule (id, name) VALUES (gen_random_uuid(), 'Riding') RETURNING id)
         INSERT INTO bookings.activity (id, group_id, rule_id, kind, name, minutes, capacity, qualification_id) SELECT '{class}', g.id, r.id, 'class', 'Ride 45', 45, 9, '{kind}' FROM g, r;
         INSERT INTO bookings.instructor (id, name) VALUES ('{class}', 'Maya');
         INSERT INTO bookings.instructor_club (instructor_id, club_id) VALUES ('{class}', '{NORTH}');
         INSERT INTO bookings.instructor_qualification (id, instructor_id, qualification_id, expires_on) VALUES (gen_random_uuid(), '{class}', '{kind}', '{day}')"
    ))
    .await;
    // At North, and wherever: the picker, and both filters of the list.
    let found = async || {
        let mut all = Vec::new();
        for club in [Some(NORTH), None] {
            let (at, scope) = (club.map(|c| format!("&club_id={c}")).unwrap_or_default(), club.map(|c| format!("&scope=club:{c}")).unwrap_or_default());
            let rows = desk.get(&format!("/v1/find/coaches?activity_id={class}{at}")).await.body["rows"].clone();
            all.push(rows[0]["group"] == "likely");
            for asked in [format!("qualification_id:any:{kind}"), format!("activity_id:any:{class}")] {
                let rows = desk.get(&format!("/v1/instructors/page?where={asked}{scope}")).await.body["rows"].clone();
                all.push(rows.as_array().unwrap().len() == 1);
            }
        }
        all
    };
    assert_eq!(found().await, [true; 6]);
    // Next door, on the other side of the day line, changes nothing for North.
    let other = if zone == AHEAD { BEHIND } else { AHEAD };
    sql(&c, format!("UPDATE platform.club SET time_zone = '{other}' WHERE id = '{SOUTH}'")).await;
    assert_eq!(found().await, [true; 6]);
    sql(&c, format!("UPDATE platform.club SET time_zone = '{zone}'; UPDATE bookings.instructor_qualification SET expires_on = '{}'", day - Days::new(1))).await;
    assert_eq!(found().await, [false; 6]);
}

async fn a_membership_ends_soon_until_its_last_day_is_over(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    sql(&c, format!("UPDATE people.person SET home_club_id = '{NORTH}' WHERE id = '{ADA}'")).await;
    let held = c.old(SOLO, ADA, 4900, -400, None).await;
    for (ends, soon) in [(day, true), (day - Days::new(1), false), (day + Days::new(30), true), (day + Days::new(31), false)] {
        sql(&c, format!("UPDATE memberships.membership SET ends_on = '{ends}' WHERE id = '{held}'")).await;
        for club in ["", format!("&club_id={NORTH}").as_str()] {
            let found = c.desk.get(&format!("/v1/people?standing=ending_soon{club}")).await.body.to_string();
            assert_eq!(found.contains(ADA), soon, "{ends} {club} {found}");
        }
        for at in ["", format!("?scope=club:{NORTH}").as_str()] {
            let counted = c.desk.get(&format!("/v1/overview{at}")).await.body["totals"]["ending_soon"].as_i64();
            assert_eq!(counted, Some(soon as i64), "{ends} {at}");
        }
    }
}

async fn a_month_counts_who_started_up_to_today(pool: PgPool, zone: &str) {
    let (c, day) = there(pool, zone).await;
    let held = c.old(SOLO, ADA, 4900, -400, None).await;
    for (starts, counted) in [(day, 1), (day + Days::new(1), 0)] {
        sql(&c, format!("UPDATE memberships.membership SET starts_on = '{starts}' WHERE id = '{held}'")).await;
        let months = c.desk.get("/v1/overview").await.body["months"].clone();
        let months = months.as_array().unwrap();
        assert_eq!((months.len(), &months[11]["month"]), (12, &json!(day.with_day(1).unwrap())));
        assert_eq!(months.iter().map(|m| m["started"].as_i64().unwrap()).sum::<i64>(), counted, "{starts}");
    }
}

async fn the_stories_of_the_demo_are_told_on_the_clubs_day(pool: PgPool, zone: &str) {
    let (app, day) = (common::app(pool.clone()), today(zone));
    let mut files = demo::tidewater(400, false, day);
    let clubs = String::from_utf8(files["clubs.csv"].clone()).unwrap();
    let moved = ["America/New_York", "America/Chicago", "America/Denver"].iter().fold(clubs, |all, here| all.replace(here, zone));
    files.insert("clubs.csv".into(), moved.into_bytes());
    let import = run_folder(&app, &files, "Tidewater demo", false, &json!({ "kind": "command", "name": "Test" })).await.unwrap();
    assert_eq!(import.state, "done", "{:?}", import.failure);
    harbor::content::demo::prices(&app).await.unwrap();
    harbor::demo_memberships::more(&app, false).await.unwrap();

    // Each was asked for on a day at the club, and begins so many days after it.
    let asked: Vec<(String, i32)> = sqlx::query_as(
        "SELECT DISTINCT n.reason, n.effective_on - platform.local(n.made_at, c.zone_moments, c.zone_offsets)::date
         FROM memberships.membership_change n JOIN memberships.membership m ON m.id = n.membership_id JOIN platform.club c ON c.id = m.club_id
         WHERE n.reason IN ('Asked at the desk', 'Promised when the pool was closed', 'Working abroad for a month') ORDER BY 1, 2",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let asked: Vec<_> = asked.iter().map(|(why, after)| (why.as_str(), *after)).collect();
    assert_eq!(asked, [("Asked at the desk", 0), ("Promised when the pool was closed", 0), ("Working abroad for a month", 42)]);
    let others: Vec<(String, i32)> = sqlx::query_as(
        "SELECT DISTINCT * FROM (SELECT 'agreement', starts_on - $1::date FROM people.company_agreement UNION ALL SELECT 'block', starts_on - $1::date FROM people.block
           UNION ALL SELECT 'increase', effective_on - $1::date FROM memberships.price_increase) x (what, after) ORDER BY 1",
    )
    .bind(day)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(others, [("agreement".to_string(), -400), ("block".to_string(), -3), ("increase".to_string(), 54)]);
}

#[sqlx::test]
async fn money_goes_by_its_own_club_and_never_by_the_earliest(pool: PgPool) {
    let (c, day) = there(pool, AHEAD).await;
    sqlx::query("UPDATE platform.club SET time_zone = $1 WHERE id = $2::uuid").bind(BEHIND).bind(SOUTH).execute(&c.pool).await.unwrap();
    let earliest = today(BEHIND);
    assert!(earliest < day);

    let rise = json!({ "plan_id": FAMILY, "club_id": NORTH, "effective_on": day, "how": "to", "amount": 14900, "reason": "Costs" });
    no(&c, "POST", "/v1/price-increases", None, rise, "still ahead").await;

    // Eighteen today at the club they pay.
    sqlx::query("UPDATE people.person SET birth_date = $1 WHERE id = $2::uuid").bind(day - Months::new(18 * 12)).bind(CAM).execute(&c.pool).await.unwrap();
    let ask = |holder: &str, payer: &str| json!({ "plan_id": SOLO, "club_id": NORTH, "holder_id": holder, "payer_id": payer, "starts_on": day, "reason": "Walked in" });
    sold(&c, ask(CAM, CAM)).await;

    // A right to book holds until its last day is over everywhere.
    sql(&c, format!("INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights, ends_on) VALUES (gen_random_uuid(), '{ADA}', '{DOT}', 'guardian', '{{book_for}}', '{earliest}')")).await;
    let mut db = c.pool.acquire().await.unwrap();
    assert!(harbor::schedule::rules::books_for(&mut db, ADA.parse().unwrap(), DOT.parse().unwrap()).await.unwrap());
}

/// The day each increase was made on, in the file of price increases: one for every club, then one for North.
async fn increases_made(c: &Club, at: &str) -> Vec<String> {
    let boss = common::Browser::staff(&c.app, "boss@example.com", &[("Administrator", None)]).await;
    for club in [None, Some(NORTH)] {
        let rise = json!({ "plan_id": FAMILY, "club_id": club, "effective_on": Utc::now().date_naive() + Days::new(40), "how": "to", "amount": 14900, "reason": "Costs" });
        let made = boss.post("/v1/price-increases", rise).await;
        assert_eq!(made.status, 201, "{}", made.body);
    }
    sql(c, format!("UPDATE memberships.price_increase SET created_at = '{at}'")).await;
    let file = common::list_file(&c.app, &boss, json!({ "list": "price-increases", "sort": "club", "columns": ["club", "created"] })).await;
    assert_eq!((file[0][1].as_str(), file[1][0].as_str(), file[2][0].as_str()), ("Made on", "All clubs", "Tidewater North"));
    file[1..].iter().map(|line| line[1].clone()).collect()
}

/// Two people in a course that begins in four days, which is when it is spoken of: one since eight yesterday evening, one since nine this morning.
async fn who_is_told_of_a_course(pool: PgPool, zone: &str) {
    let (t, day) = town(pool, zone).await;
    let first = day + Days::new(4);
    let season = json!({ "club_id": t.club, "kind": "term", "name": "Term", "starts_on": first, "ends_on": first + Days::new(27), "state": "published" });
    let season = t.made("/v1/seasons", season).await;
    let program = json!({ "season_id": season["id"], "activity_id": t.class, "name": "Splash", "capacity": 5, "waitlist_size": 2, "state": "published" });
    let program = t.made("/v1/programs", program).await;
    let people = t.people(2, "1990-05-06", false).await;
    let staff = common::with_person(&t.app, &["messages.send", "settings.manage"]).await;
    let rule = json!({ "club_id": t.club, "sends_from": "2020-01-01T00:00:00Z", "quiet_from": "00:00:00", "quiet_until": "00:00:00", "most_a_day": 50, "price_days": 30, "postal": "1 Pier Road", "version": 0 });
    assert_eq!(staff.send("PUT", "/v1/message-rules", Some(rule)).await.status, 200);
    t.sql("UPDATE messages.club_rule SET sends_from = now() - interval '9 days'").await.unwrap();
    for (who, since) in people.iter().zip([format!("{} 20:00", day - Days::new(1)), format!("{day} 09:00")]) {
        t.sql(&format!(
            "INSERT INTO bookings.enrolment (id, offering_id, person_id, state, created_at)
             SELECT gen_random_uuid(), '{}', '{who}', 'enrolled', platform.moment('{since}', zone_moments, zone_offsets) FROM platform.club WHERE id = '{}'",
            id(&program),
            t.club
        ))
        .await
        .unwrap();
    }
    for _ in 0..2 {
        t.app.run(harbor::app::Job::Remind, None).await.unwrap();
    }
    let told: Vec<Value> = t.events("enrolment.starts_soon").await.into_iter().map(|e| e["person_id"].clone()).collect();
    assert_eq!(told, [json!(people[0])], "once, and not on the day somebody joins");
}

#[sqlx::test]
async fn whoever_joined_a_course_yesterday_evening_is_told_when_it_begins(pool: PgPool) {
    who_is_told_of_a_course(pool, "America/New_York").await;
}

#[sqlx::test]
async fn whoever_joined_a_course_this_morning_is_not_told_the_same_day(pool: PgPool) {
    who_is_told_of_a_course(pool, "Pacific/Auckland").await;
}

#[sqlx::test]
async fn an_increase_made_in_the_evening_is_of_that_day(pool: PgPool) {
    let (c, _) = there(pool, "America/New_York").await;
    // Where it is already the next day, an increase for every club stays on the earlier one.
    sqlx::query("UPDATE platform.club SET time_zone = $1 WHERE id = $2::uuid").bind(AHEAD).bind(SOUTH).execute(&c.pool).await.unwrap();
    assert_eq!(increases_made(&c, "2025-03-05T01:00:00Z").await, ["2025-03-04", "2025-03-04"], "8 PM on March 4 in New York");
}

#[sqlx::test]
async fn an_increase_made_in_the_morning_ahead_of_utc_is_of_the_new_day(pool: PgPool) {
    let (c, _) = there(pool, "Pacific/Auckland").await;
    assert_eq!(increases_made(&c, "2025-03-04T20:00:00Z").await, ["2025-03-05", "2025-03-05"], "9 AM on March 5 in Auckland");
}

/// Where the day in UTC is right, and words of the line: what only counts, lists or warns ahead,
/// pretend data and the days of a provider. No words means the whole file. On the pages it is a time that already is the club's own, or the first ten of a list.
const UTC_IS_FINE: &[(&str, &[&str])] = &[
    ("src/billing/matching.rs", &["let since = to.map_or("]),
    ("src/billing/provider/demo.rs", &[]),
    ("src/billing/provider/stripe.rs", &["DateTime::from_timestamp("]),
    ("src/demo_large.sql", &[]),
    // AWS begins to count the emails of an account again at 09:00 UTC.
    ("src/directory.rs", &["chrono::TimeDelta::hours(9)"]),
    ("src/hosted/keeper.rs", &[]),
    ("src/main.rs", &["demo::tidewater(", "moving::example(", "chrono::Local::now()"]),
    ("src/people.rs", &["Duration::hours(14)"]),
    // Days that are over everywhere with room to spare, and a day for when there is no club at all.
    ("src/reports/mend.rs", &["let today = now.date_naive();"]),
    ("src/reports/overview.rs", &["c.today).max().unwrap_or_else("]),
    ("src/reports/span.rs", &["let over = today.unwrap_or_else("]),
    ("src/reports/staying.rs", &["c.1).min().unwrap_or_else("]),
    ("src/reports/sums.rs", &["let today = now.date_naive();", "Duration::days(OVER + now.timestamp()", "(now.date_naive() - once_more(now))"]),
    ("src/schedule/instructors.rs", &["SET warned_at = now()"]),
    ("web/src/pages/desk/front.tsx", &["all.slice(0, 10).map("]),
    ("web/src/pages/schedule/calendar/time-grid.tsx", &["now.slice(0, 10)"]),
    ("web/src/pages/schedule/calendar/work.tsx", &["localOf("]),
    ("web/src/pages/schedule/plan.ts", &["local.slice(0, 10)"]),
    ("web/src/pages/schedule/programs.tsx", &["at?.slice(0, 10)"]),
    // The server wrote it by the clock of the club.
    ("web/src/pages/updates.tsx", &["const at = (local: string)"]),
    ("migrations/0096_clocks_put_right.sql", &["s.on_date >= current_date - 2"]),
    ("migrations/0026_club_day.sql", &["platform.club c WHERE at_club IS NULL"]),
    ("migrations/0028_one_home.sql", &["current_date) FROM platform.club c"]),
];

fn files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { files(&path, out) } else { out.push(path) }
    }
}

/// A moment is made a day without asking where. On a page that is its text cut to the first ten letters.
fn in_utc(name: &str, line: &str) -> bool {
    if name.starts_with("web/") {
        let cut = |(at, _): (usize, &str)| !line[..at].ends_with("_local") && !line[..at].ends_with(".toISOString()");
        return line.contains("new Date().toISOString().slice(0, 10)") || line.match_indices(".slice(0, 10)").any(cut);
    }
    let a_time = ["current_date", "_at::date", "_at)::date", "now()::date"].iter().any(|w| line.to_lowercase().contains(w));
    a_time || line.contains(".date_naive()") && !line.contains(".with_timezone(")
}

#[test]
fn a_day_in_utc_is_seen_in_every_form() {
    for (name, line, seen) in [
        ("src/a.rs", "x.created_at::date < x.first", true),
        ("src/a.rs", "min(x.created_at)::date", true),
        ("src/a.rs", "platform.local(x.created_at, c.zone_moments, c.zone_offsets)::date", false),
        ("src/a.rs", "a.created_at.date_naive()", true),
        ("src/a.rs", "now.with_timezone(&zone).date_naive()", false),
        ("web/src/a.tsx", "date(r.created_at.slice(0, 10))", true),
        ("web/src/a.tsx", "date((r.finished_at ?? r.created_at).slice(0, 10))", true),
        ("web/src/a.tsx", "new Date().toISOString().slice(0, 10)", true),
        ("web/src/a.tsx", "[s.starts_local.slice(0, 10), s.created_at.slice(0, 10)]", true),
        ("web/src/a.tsx", "date(s.starts_local.slice(0, 10))", false),
        ("web/src/a.tsx", "new Date(+d + 864e5).toISOString().slice(0, 10)", false),
    ] {
        assert_eq!(in_utc(name, line), seen, "{line}");
    }
}

#[test]
fn nothing_new_goes_by_the_day_in_utc() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = Vec::new();
    files(&here.join("src"), &mut all);
    files(&here.join("migrations"), &mut all);
    files(&here.join("../../web/src"), &mut all);
    all.sort();
    let mut new = Vec::new();
    for path in all {
        let name = path.strip_prefix(here).unwrap().display().to_string().replace("../", "");
        // A migration that was applied is never changed.
        if name.strip_prefix("migrations/").is_some_and(|n| n < "0026") {
            continue;
        }
        let fine = UTC_IS_FINE.iter().find(|f| f.0 == name).map(|f| f.1);
        for (n, line) in read_to_string(&path).unwrap_or_default().lines().enumerate() {
            if in_utc(&name, line) && !fine.is_some_and(|words| words.is_empty() || words.iter().any(|w| line.contains(w))) {
                new.push(format!("{name}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(
        new.is_empty(),
        "These go by the day in UTC, which is another day than the club's for some hours of every day:\n{}\nIn SQL write platform.today(club_id), in Rust crate::db::today(db, Some(club)). About no club in particular: NULL or None, the earliest day at any club, and never for money. On a page useDay or dayAt of web/src/club.ts. Where UTC is right, add the line to UTC_IS_FINE in tests/club_day.rs.",
        new.join("\n")
    );
}
