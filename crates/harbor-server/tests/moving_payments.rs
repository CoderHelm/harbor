//! The promises of docs/moving/payments.md and docs/payments/adyen.md. Adyen is a stand-in here.
#![allow(clippy::unwrap_used)]

mod adyen_help;
mod billing_help;
mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use adyen_help::{ACCOUNT, Fake, bring, files, into_folder, item, moved};
use axum::http::StatusCode;
use billing_help::{away_after_the_answer, back_again, month};
use chrono::{Days, Months};
use common::{Browser, actor, app};
use harbor::app::{App, Job, Work};
use harbor::billing::owed::{Before, Since, billed_before, owed};
use harbor::billing::{payments, runs};
use harbor::imports::run_folder;
use harbor::moving_payments::{proving, ready};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Notify;
use uuid::Uuid;

const PRICE: i64 = 12_900;
const REFUSED: &str = "INSERT INTO billing.payment (id, club_id, account_id, method_id, provider_account_id, how, amount_minor, currency, state, cause, provider, actor)
    SELECT gen_random_uuid(), a.club_id, a.id, m.id, v.id, 'card', 100, 'USD', 'sent', 'run', 'adyen', '{}' FROM billing.account a JOIN billing.payment_method m ON m.account_id = a.id, billing.provider_account v LIMIT 1";

fn list(found: &[(&str, i64)]) -> Vec<(String, i64)> {
    found.iter().map(|(f, n)| ((*f).to_string(), *n)).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_missed_or_charged_twice_on_the_day_of_the_switch(pool: PgPool) {
    let m = moved(app(pool), files(4), 4).await;
    let (first, last) = month();

    // While the old system charges, Harbor works things out and the database refuses to charge.
    assert_eq!(m.blockers().await, [("unproven".to_string(), 4, 0)]);
    let refused = sqlx::query(REFUSED).execute(&m.pool).await.unwrap_err().to_string();
    assert!(refused.contains("may still be billed by the current system"), "{refused}");
    let run = m.looked().await;
    assert_eq!(m.number("SELECT coalesce(sum(total_minor), 0)::bigint FROM billing.run_item").await, 0, "none of these days are Harbor's");
    assert_eq!(m.take_over().await.status, StatusCode::CONFLICT);
    assert_eq!(m.fake.taken(), []);

    assert_eq!(m.proved().await, list(&[("matched", 4)]));
    assert_eq!(m.blockers().await, []);
    let compared = m.get(&m.at("moving/last-run")).await;
    assert_eq!([&compared["same"], &compared["explained"], &compared["unexplained"]], [4, 0, 0]);
    assert_eq!(m.chargeable().await, [""; 0], "the club has switched and nobody confirmed that the old system stopped");
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    assert_eq!(m.texts("SELECT state FROM billing.run").await, ["dropped"], "what was worked out before went by the old answer");
    assert_ne!(m.act(&m.boss, run, json!({ "action": "start", "first": 1 })).await.status, StatusCode::OK);

    // The first run waits for somebody else, and begins with a few.
    let run = m.looked().await;
    assert_eq!(
        m.number("SELECT coalesce(sum(total_minor), 0)::bigint FROM billing.run_item WHERE run_id = (SELECT id FROM billing.run WHERE state = 'ready')").await,
        PRICE * 4
    );
    let mine = m.act(&m.desk, run, json!({ "action": "start", "first": 1 })).await;
    assert_eq!(mine.status, StatusCode::CONFLICT, "nobody approved it");
    assert_eq!(m.act(&m.boss, run, json!({ "action": "approve" })).await.status, StatusCode::OK);
    let all = m.act(&m.desk, run, json!({ "action": "start" })).await;
    assert_eq!((all.status, all.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("first")));
    // The answer to one of them gets lost on its way back.
    m.fake.books.lock().unwrap().lose.extend(["SHOP1".to_string(), "SHOP3".to_string()]);
    assert_eq!(m.act(&m.desk, run, json!({ "action": "start", "first": 1 })).await.status, StatusCode::OK);
    m.bill(run).await;
    assert_eq!(m.fake.taken().len(), 1);
    assert_eq!(m.get(&format!("/v1/billing/runs/{run}")).await["state"], "paused");
    assert_eq!(m.act(&m.desk, run, json!({ "action": "resume" })).await.status, StatusCode::OK);
    m.bill(run).await;
    // Once more changes nothing.
    m.bill(run).await;

    let mut taken: Vec<(String, i64)> = m.fake.taken().into_iter().map(|t| (t.payer, t.amount)).collect();
    taken.sort();
    assert_eq!(taken, list(&[("SHOP1", PRICE), ("SHOP2", PRICE), ("SHOP3", PRICE), ("SHOP4", PRICE)]));
    assert_eq!(m.texts("SELECT DISTINCT state FROM billing.payment").await, ["paid"]);
    let check = m.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!((check["memberships"].as_i64(), check["listed"].as_array().map(Vec::len)), (Some(4), Some(0)), "{check}");
    assert_eq!(m.texts("SELECT DISTINCT billed_through::text FROM memberships.membership").await, [last.to_string()]);

    // The notices come late, twice, and in any order.
    for t in m.fake.taken().iter().chain(m.fake.taken().iter()) {
        assert_eq!(m.notice(&[item("AUTHORISATION", &t.psp, "", &t.reference, PRICE, true, json!({}))]).await, StatusCode::OK);
    }
    assert_eq!(m.number("SELECT count(*) FROM billing.payment").await, 4);
    assert_eq!(m.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code = 'clearing'").await, PRICE * 4);

    // Another run for the same month finds nobody to bill.
    let again = m.looked().await;
    assert_eq!(m.act(&m.desk, again, json!({ "action": "start" })).await.status, StatusCode::OK);
    m.bill(again).await;
    assert_eq!(m.fake.taken().len(), 4);

    // Back to the old system, which gets a list of what was billed. Then Harbor may not charge.
    let turn: String = sqlx::query_scalar("SELECT '/v1/moves/' || move_id || '/turns/' || id FROM platform.move_turn").fetch_one(&m.pool).await.unwrap();
    m.back(&turn).await;
    let csv = m.lead.get(&format!("{turn}/billed.csv")).await;
    let csv = String::from_utf8(csv.bytes).unwrap();
    assert_eq!(csv.lines().count(), 5);
    assert!(csv.contains(&format!("P1,Ada1 Moss,One Club,{first},{last},129.00,USD,paid")), "{csv}");
    assert_eq!(m.chargeable().await, [""; 0]);
    assert!(sqlx::query(REFUSED).execute(&m.pool).await.is_err());
}

/// Days of three months that no system would bill for somebody whom Harbor charges, and days Harbor
/// would bill for somebody whom it does not. `paid` is how far the old system has billed.
const NOBODYS: &str = "SELECT count(*) FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id CROSS JOIN LATERAL (SELECT max(d) AS paid FROM (
      SELECT m.billed_through UNION ALL SELECT last_day FROM billing.billed_days WHERE membership_id = m.id) x(d)) o, generate_series(-40, 60) n
    WHERE CASE WHEN platform.may_charge(m.club_id, a.person_id) THEN billing.today(m.club_id) + n > o.paid AND billing.today(m.club_id) + n < billing.harbor_from(m.id)
      ELSE billing.today(m.club_id) + n >= coalesce(billing.harbor_from(m.id), '-infinity') END";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_who_comes_early_is_charged_here_once_and_nobody_else_is(pool: PgPool) {
    let mut f = files(3);
    let (first, _) = month();
    let (joined, before) = (first - Months::new(7), first - Days::new(1));
    // The first one also pays at another club, which goes on as it was.
    f.push(("clubs", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\nC2,Tidewater South,America/New_York,USD,US\n".into()));
    f[2].1 += &format!("M9,L1,C2,P1,active,{joined},{before},129.00,USD,\n");
    f[3].1 += "MP9,M9,P1\n";
    f[4].1 += &format!("T9,P1,C2,adyen,TOK9,SHOP9,card,Visa ending 1009,1009,true,{ACCOUNT}\n");
    let m = moved(app(pool), f, 3).await;
    let south: Uuid = sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source_key = 'C2'").fetch_one(&m.pool).await.unwrap();
    m.proved().await;
    let ada: Uuid = sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source_key = 'P1'").fetch_one(&m.pool).await.unwrap();
    let turn = m.turn(json!({ "what": "people", "who": { "people": [ada] } })).await;
    assert_eq!(m.chargeable().await, [""; 0], "nobody confirmed that the old system stopped for them");
    assert_eq!(m.number(NOBODYS).await, 0);
    let confirmed = m.confirm(&turn).await;
    assert_eq!(confirmed.status, StatusCode::OK, "{}", confirmed.body);
    assert_eq!(m.chargeable().await, ["P1 at C1"]);
    assert_eq!(m.number(NOBODYS).await, 0, "each day has one system that may bill it");

    let run = m.first_run().await;
    let taken = |m: &adyen_help::Mover| m.fake.taken().into_iter().map(|t| t.payer).collect::<Vec<_>>();
    assert_eq!(taken(&m), ["SHOP1"]);
    let check = m.get(&format!("/v1/billing/runs/{run}/check")).await;
    let listed: Vec<_> = check["listed"].as_array().unwrap().iter().map(|l| (l["payer"].as_str().unwrap(), l["reason"].as_str().unwrap())).collect();
    assert_eq!(listed, [("Ada2 Moss", "other_system"), ("Ada3 Moss", "other_system")]);
    let there = m.done("POST", "/v1/billing/runs", json!({ "club_id": south, "month": first })).await["id"].as_str().unwrap().parse().unwrap();
    runs::preview(&crate::common::program(&m.app).await, there).await.unwrap();
    assert_eq!(m.act(&m.desk, there, json!({ "action": "start" })).await.status, StatusCode::OK);
    m.bill(there).await;
    let again = m.looked().await;
    assert_eq!(m.act(&m.desk, again, json!({ "action": "start" })).await.status, StatusCode::OK);
    m.bill(again).await;
    assert_eq!(taken(&m), ["SHOP1"], "not at the other club, and not a second time");

    // Then the rest of the club comes.
    let confirmed = m.take_over().await;
    assert_eq!(confirmed.status, StatusCode::OK, "{}", confirmed.body);
    assert_eq!(m.chargeable().await, ["P1 at C1", "P2 at C1", "P3 at C1"]);
    assert_eq!(m.number(NOBODYS).await, 0);
    m.first_run().await;
    let mut all = taken(&m);
    all.sort();
    assert_eq!(all, ["SHOP1", "SHOP2", "SHOP3"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_who_came_early_and_goes_back_is_not_charged_here(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    let ada: Uuid = sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source_key = 'P1'").fetch_one(&m.pool).await.unwrap();
    let turn = m.turn(json!({ "what": "people", "who": { "people": [ada] } })).await;
    assert_eq!(m.confirm(&turn).await.status, StatusCode::OK);
    m.back(&turn).await;
    assert_eq!(m.chargeable().await, [""; 0]);
    assert_eq!(m.number("SELECT count(*) FROM platform.move_reason WHERE about = 'due' AND ended_at IS NULL").await, 0, "it is asked again next time");
    let run = m.looked().await;
    assert_eq!(m.number("SELECT coalesce(sum(total_minor), 0)::bigint FROM billing.run_item").await, 0);
    m.act(&m.desk, run, json!({ "action": "start" })).await;
    m.bill(run).await;
    assert_eq!(m.fake.taken(), []);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_refuses_a_day_of_the_old_system_by_itself(pool: PgPool) {
    let (first, _) = month();
    let mut f = files(1);
    // Paid through long ago, and no payments came along: nothing else in the database knows of last month.
    f[2].1 = f[2].1.replace(&(first - Days::new(1)).to_string(), &(first - Months::new(2)).to_string());
    f.retain(|file| file.0 != "payments");
    let m = moved(app(pool), f, 1).await;
    assert_eq!(m.number("SELECT count(*) FROM billing.billed_days").await, 0);
    let bills = async |day: chrono::NaiveDate| {
        let mut tx = m.pool.begin().await.unwrap();
        let days =
            "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, club_id, amount_minor, tax_rates, prices_include_tax, made_of)
           SELECT gen_random_uuid(), id, $1, $1, 'harbor', club_id, 0, '{}', false, '[]' FROM memberships.membership";
        sqlx::query(days).bind(day).execute(&mut *tx).await.map(|_| ()).map_err(|e| e.to_string())
    };
    let theirs = |said: Result<(), String>| said.is_err_and(|e| e.contains("belong to the old system"));
    assert!(theirs(bills(first).await), "nobody confirmed that the old system stopped");
    sqlx::query("UPDATE platform.run_by SET runner = 'here', charge_from = $1::date::timestamp AT TIME ZONE 'America/New_York'")
        .bind(first)
        .execute(&m.pool)
        .await
        .unwrap();
    assert!(theirs(bills(first - Days::new(1)).await));
    assert_eq!(bills(first).await, Ok(()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn harbor_never_bills_a_day_before_it_took_over(pool: PgPool) {
    let w = billing_help::world(app(pool), &["good"; 4]).await;
    let (first, last) = month();
    let change = async |n: usize, sql: &'static str, day: chrono::NaiveDate| {
        sqlx::query(sql).bind(w.accounts[n]).bind(day).execute(&w.pool).await.unwrap();
    };
    w.let_days_go_back().await;
    // Paid ahead over there, a year nobody said was paid, and somebody nobody billed since last month.
    change(1, "UPDATE memberships.membership SET billed_through = $2 WHERE account_id = $1", last).await;
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ('20000000-0000-7000-8000-0000000000aa', 'Yearly', 'yearly')")
        .execute(&w.pool)
        .await
        .unwrap();
    let year =
        "UPDATE memberships.membership SET billed_through = NULL, starts_on = $2, plan_id = '20000000-0000-7000-8000-0000000000aa' WHERE account_id = $1";
    change(2, year, first - Months::new(5)).await;
    change(3, "UPDATE memberships.membership SET billed_through = $2 WHERE account_id = $1", first + Days::new(13)).await;
    let bills = async |since| {
        let mut out = Vec::new();
        for o in owed(&mut w.pool.acquire().await.unwrap(), w.club, first, since, None).await.unwrap() {
            out.push((w.accounts.iter().position(|a| *a == o.account_id).unwrap(), o.from, o.gap));
        }
        out.sort();
        out
    };
    let middle = first + Days::new(14);
    assert_eq!(bills(Since::LastBilled).await, [(0, first, false), (3, middle, false)], "a club that never had another system");
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(bills(Since::LastBilled).await, []);
    assert_eq!(bills(Since::AnySystem).await, [(0, first, false), (3, middle, false)]);
    sqlx::query("UPDATE platform.run_by SET runner = 'here', charge_from = $1::date::timestamp AT TIME ZONE 'America/New_York'")
        .bind(middle)
        .execute(&w.pool)
        .await
        .unwrap();
    // Nobody billed the first two weeks of the first one. That is said, and Harbor bills the rest.
    assert_eq!(bills(Since::LastBilled).await, [(0, middle, true), (3, middle, false)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_usual_card_that_cannot_be_charged_is_named_before_the_switch(pool: PgPool) {
    let m = moved(app(pool), files(3), 3).await;
    m.proved().await;
    assert_eq!(m.blockers().await, []);
    // The first ran out after it was looked up, and the second is gone at the provider.
    for (label, change) in [("1001", "expires_on = current_date - 40"), ("1002", "proof = 'not_found'")] {
        let sql = format!("UPDATE billing.payment_method SET {change} WHERE last_four = '{label}'");
        sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&m.pool).await.unwrap();
    }
    assert_eq!(m.texts("SELECT DISTINCT w.rule FROM memberships.membership x CROSS JOIN LATERAL billing.pays_with(x.id) w").await, ["usual"]);
    assert_eq!(m.blockers().await, [("expired".to_string(), 1, 0), ("not_found".to_string(), 1, 0)]);
    assert_eq!(m.take_over().await.status, StatusCode::CONFLICT);
    assert_eq!(m.chargeable().await, [""; 0]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_listed_for_want_of_a_card_gets_a_link(pool: PgPool) {
    let m = moved(app(pool), files(5), 5).await;
    m.proved().await;
    let everybody = json!({ "account_ids": [], "kind": "card" });
    assert_eq!(m.desk.send("POST", &m.at("method-links"), Some(everybody.clone())).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    for (label, change) in [
        ("1001", "expires_on = current_date - 40"),
        ("1002", "proof = 'not_found'"),
        ("1003", "ended_at = now(), is_default = false"),
        ("1004", "proof = 'expiring'"),
    ] {
        let sql = format!("UPDATE billing.payment_method SET {change} WHERE last_four = '{label}'");
        sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&m.pool).await.unwrap();
    }
    let listed = m.get(&m.at("moving/open")).await;
    let mut listed: Vec<&str> = listed.as_array().unwrap().iter().map(|o| o["account_id"].as_str().unwrap()).collect();
    let made = m.done("POST", &m.at("method-links"), everybody).await;
    let mut linked: Vec<&str> = made.as_array().unwrap().iter().map(|l| l["account_id"].as_str().unwrap()).collect();
    listed.sort();
    listed.dedup();
    linked.sort();
    assert_eq!((linked.len(), &linked), (4, &listed));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_import_without_a_move_charges_nobody(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    assert_eq!(m.texts("SELECT area || ' ' || runner FROM platform.run_by").await, ["payments there"]);
    assert_eq!((m.chargeable().await, m.number(NOBODYS).await), (vec![], 0));
    let run = m.looked().await;
    assert_eq!(m.act(&m.desk, run, json!({ "action": "start" })).await.status, StatusCode::OK);
    m.bill(run).await;
    assert_eq!((m.fake.taken().len(), m.number("SELECT count(*) FROM billing.invoice").await), (0, 0));
    // Nobody can take that for a month in which all is well.
    let check = m.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!(
        (check["listed"].as_array().unwrap().len(), &check["listed"][0]["reason"], &check["excused"]),
        (2, &json!("other_system"), &json!([])),
        "{check}"
    );
    let said = m.get(&format!("/v1/run-by?club_id={}", m.club)).await;
    assert_eq!((&said[0]["area"], &said[0]["runner"], &said[0]["move_id"]), (&json!("payments"), &json!("there"), &json!(null)));
    // A club that Harbor bills already goes on being billed by it.
    sqlx::query("DELETE FROM platform.run_by").execute(&m.pool).await.unwrap();
    let mut more = files(3);
    more[2].1 = more[2].1.replace("M3,", "M3b,");
    more[3].1 = more[3].1.replace("M3,", "M3b,");
    more[5].1 = more[5].1.replace("M3,", "M3b,");
    bring(&m.app, &more).await;
    assert_eq!(m.number("SELECT count(*) FROM platform.run_by").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_is_only_billed_from_the_day_after_it_is_paid_through(pool: PgPool) {
    let mut f = files(2);
    let (first, last) = month();
    // The second has this month paid already.
    f[2].1 = f[2].1.replace(
        &format!("M2,L1,C1,P2,active,{},{}", first - Months::new(7), first - Days::new(1)),
        &format!("M2,L1,C1,P2,active,{},{last}", first - Months::new(7)),
    );
    let m = moved(app(pool), f, 2).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    let run = m.looked().await;
    m.act(&m.boss, run, json!({ "action": "approve" })).await;
    assert_eq!(m.act(&m.desk, run, json!({ "action": "start", "first": 5 })).await.status, StatusCode::OK);
    runs::bill(&crate::common::program(&m.app).await, run, None).await.unwrap();
    m.act(&m.desk, run, json!({ "action": "resume" })).await;
    m.bill(run).await;
    assert_eq!(m.fake.taken().iter().map(|t| t.payer.as_str()).collect::<Vec<_>>(), ["SHOP1"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn which_card_a_membership_is_paid_with_is_a_rule_and_never_a_guess(pool: PgPool) {
    let mut f = files(8);
    let gone = month().0 - Days::new(3);
    f[0].1 += "P9,Cy,Moss,1970-01-01\n";
    f[4].1 = format!(
        "id,payer_person_id,club_id,provider,token_ref,payer_ref,kind,label,is_default,ended_on\n\
         T1,P1,C1,adyen,TOK1,SHOP1,card,One,true,\n\
         T2a,P2,C1,adyen,TOK2a,SHOP2,card,Named,false,\nT2b,P2,C1,adyen,TOK2b,SHOP2,card,Usual,true,\n\
         T3a,P3,C1,adyen,TOK3a,SHOP3,card,Ended,false,{gone}\nT3b,P3,C1,adyen,TOK3b,SHOP3,card,Usual,true,\n\
         T4a,P4,C1,adyen,TOK4a,SHOP4,card,A,true,\nT4b,P4,C1,adyen,TOK4b,SHOP4,card,B,true,\n\
         T5a,P5,C1,adyen,TOK5a,SHOP5,card,A,false,\nT5b,P5,C1,adyen,TOK5b,SHOP5,card,B,false,\n\
         T7,P7,C1,adyen,TOK7,SHOP7,card,Seven,true,{gone}\n\
         T9,P9,C1,adyen,TOK9,SHOP9,card,Nine,true,\n"
    );
    for (n, method) in [(2, "T2a"), (3, "T3a"), (8, "T9")] {
        let old = f[2].1.lines().find(|l| l.starts_with(&format!("M{n},"))).unwrap().to_string();
        f[2].1 = f[2].1.replace(&old, &format!("{old}{method}"));
    }
    // The payer of the sixth is somebody else, and it is their default that counts.
    f[2].1 = f[2].1.replace("M6,L1,C1,P6,", "M6,L1,C1,P1,");
    f[5].1 = f[5].1.lines().next().unwrap().to_string() + "\n";
    let done = bring(&app(pool.clone()), &f).await;
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let rules: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT r.source_key, w.rule, p.source_key FROM platform.import_record r CROSS JOIN LATERAL billing.pays_with(r.target_id) w LEFT JOIN platform.import_record p ON p.target_id = w.method_id WHERE r.file = 'memberships' ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let rules: Vec<(&str, &str, Option<&str>)> = rules.iter().map(|(m, r, p)| (m.as_str(), r.as_str(), p.as_deref())).collect();
    assert_eq!(
        rules,
        [
            ("M1", "usual", Some("T1")),
            ("M2", "named", Some("T2a")),
            ("M3", "usual_instead", Some("T3b")),
            ("M4", "several_usual", None),
            ("M5", "no_usual", None),
            ("M6", "usual", Some("T1")),
            ("M7", "no_method", None),
            ("M8", "other_payer", None),
        ]
    );
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_switched_while_two_cards_are_the_usual_one(pool: PgPool) {
    let mut f = files(2);
    f[4].1 += &format!("T1b,P1,C1,adyen,TOK1b,SHOP1,card,Visa ending 2001,2001,true,{ACCOUNT}\n");
    let m = moved(app(pool), f, 2).await;
    m.fake.holds(ACCOUNT, "SHOP1", "TOK1b", "2001");
    m.proved().await;
    assert_eq!(m.blockers().await, [("several_usual".into(), 1, 0)]);
    assert_eq!(m.take_over().await.status, StatusCode::CONFLICT);
    assert_eq!(m.chargeable().await, [""; 0]);
    let choose = async |key: &'static str| {
        let card: Uuid = sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source_key = $1").bind(key).fetch_one(&m.pool).await.unwrap();
        m.done("POST", &format!("/v1/billing/methods/{card}"), json!({ "action": "use" })).await;
        m.blockers().await
    };
    assert_eq!(choose("T1b").await, [("other_method".into(), 1, 0)], "the old system charged the other one");
    assert_eq!(choose("T1").await, []);
    assert_eq!(m.take_over().await.status, StatusCode::OK);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_stored_card_gets_the_finding_it_deserves(pool: PgPool) {
    let mut f = files(8);
    // The sixth has the old system's own number, and the eighth no reference for the payer.
    f[4].1 = f[4].1.replace("adyen,TOK6,", "adyen,agreement 6,").replace(",SHOP8,", ",,");
    let m = moved(app(pool), f, 1).await;
    let year: i32 = month().0.format("%Y").to_string().parse().unwrap();
    m.fake.holds_until(ACCOUNT, "SHOP2", "TOK2", "1002", year - 1);
    m.fake.holds(ACCOUNT, "SHOP3", "TOK3", "9999");
    m.fake.holds("TidewaterBank", "SHOP5", "TOK5", "1005");
    m.fake.holds(ACCOUNT, "SHOP6", "TOK6", "1006");
    m.fake.holds(ACCOUNT, "SHOP7", "TOK7a", "1007");
    m.fake.holds(ACCOUNT, "SHOP7", "TOK7b", "1007");
    sqlx::query("INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) SELECT gen_random_uuid(), club_id, 'adyen', '{bank}', 'pretend', '{\"merchant_account\": \"TidewaterBank\"}', 'off' FROM billing.provider_account")
        .execute(&m.pool)
        .await
        .unwrap();
    let expected = [
        ("expired", 1),
        ("matched", 1),
        ("no_payer", 1),
        ("not_found", 1),
        ("other_last_four", 1),
        ("other_reference", 1),
        ("several", 1),
        ("wrong_account", 1),
    ];
    assert_eq!(m.proved().await, list(&expected));
    assert_eq!(m.fake.taken(), [], "looking charges nothing");

    // The one that fits is taken over, and one of several is chosen by a person.
    assert_eq!(m.done("POST", &m.at("proving/fix"), json!({})).await, json!({ "fixed": 1, "left": [] }));
    let several = m.get(&m.at("proving/methods?finding=several")).await[0]["method_id"].clone();
    let wrong = m.ask("POST", &m.at("proving/fix"), json!({ "fixes": [{ "method_id": several }] })).await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY, "it is not guessed");
    m.done("POST", &m.at("proving/fix"), json!({ "fixes": [{ "method_id": several, "token_ref": "TOK7b" }] })).await;
    assert_eq!(m.texts("SELECT token_ref FROM billing.payment_method WHERE proof = 'matched' ORDER BY 1").await, ["TOK1", "TOK6", "TOK7b"]);

    // The rest is taken on by name by somebody who may, and never all at once.
    let open: Vec<Value> = m.get(&m.at("moving/open")).await.as_array().unwrap().clone();
    assert_eq!(open.len(), 5, "{open:?}");
    let accept: Vec<Value> =
        open.iter().map(|o| json!({ "problem": o["problem"], "account_id": o["account_id"], "membership_id": o["membership_id"] })).collect();
    let clerk = common::with_person(&m.app, &["billing.read", "billing.write"]).await;
    let refused = billing_help::send(&clerk, "POST", &m.at("moving/exceptions"), json!({ "accept": accept, "note": "Will pay at the desk" }), None).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(m.take_over().await.status, StatusCode::CONFLICT);
    let taken = m.done("POST", &m.at("moving/exceptions"), json!({ "accept": accept, "note": "Will pay at the desk" })).await;
    assert_eq!(taken.as_array().unwrap().len(), 5);
    assert_eq!(m.number("SELECT count(*) FROM platform.audit_log WHERE action = 'switch_exception.accepted' AND person_id IS NOT NULL").await, 5);
    let together = "SELECT count(*) FROM platform.audit_log a JOIN platform.audit_log one ON one.after ->> 'part_of' = a.after ->> 'part_of'
       WHERE a.action = 'switch_exceptions.accepted' AND (a.after ->> 'count')::int = 5 AND one.action = 'switch_exception.accepted'";
    assert_eq!(m.number(together).await, 5, "one line stands for them all");
    assert_eq!(m.take_over().await.status, StatusCode::OK);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn ten_thousand_are_looked_up_once_each_with_a_stop_and_two_at_once(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    const MORE: i64 = 9_999;
    for sql in [
        "INSERT INTO people.person (id, first_name, last_name) SELECT gen_random_uuid(), 'Many' || n, 'Moss' FROM generate_series(1, 9999) n",
        "INSERT INTO billing.account (id, person_id, club_id, currency) SELECT gen_random_uuid(), p.id, c.id, 'USD' FROM people.person p, platform.club c WHERE p.first_name LIKE 'Many%'",
        "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, payer_ref, kind, is_default)
         SELECT gen_random_uuid(), a.id, 'adyen', 'TOK_' || p.first_name, 'SHOP_' || p.first_name, 'card', true FROM billing.account a JOIN people.person p ON p.id = a.person_id WHERE p.first_name LIKE 'Many%'",
    ] {
        sqlx::query(sql).execute(&m.pool).await.unwrap();
    }
    for n in 1..=MORE {
        m.fake.holds(ACCOUNT, &format!("SHOP_Many{n}"), &format!("TOK_Many{n}"), "4242");
    }
    m.done("POST", &m.at("proving"), json!({ "action": "start" })).await;
    let twice = m.ask("POST", &m.at("proving"), json!({ "action": "start" })).await;
    assert_eq!(twice.status, StatusCode::CONFLICT);
    let run: Uuid = sqlx::query_scalar("SELECT id FROM billing.proof_run").fetch_one(&m.pool).await.unwrap();

    // Somebody stops it in the middle, and goes on.
    let (app, id) = (m.app.clone(), run);
    let going = tokio::spawn(async move { proving::go_on(&crate::common::program(&app).await, id, None).await });
    while m.fake.books.lock().unwrap().looks.len() < 500 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    m.done("POST", &m.at("proving"), json!({ "action": "stop" })).await;
    assert!(going.await.unwrap().unwrap());
    let done = m.get(&m.at("proving")).await["last"]["done"].as_i64().unwrap();
    assert!((400..9_000).contains(&done), "{done} were done when it stopped");
    m.done("POST", &m.at("proving"), json!({ "action": "carry_on" })).await;
    // Time runs out, and then two workers pick it up.
    assert!(!proving::go_on(&crate::common::program(&m.app).await, run, Some(Instant::now())).await.unwrap());
    let (a, b) = tokio::join!(async { proving::go_on(&crate::common::program(&m.app).await, run, None).await }, async {
        proving::go_on(&crate::common::program(&m.app).await, run, None).await
    });
    assert!(a.unwrap() && b.unwrap());

    assert_eq!(m.findings().await, list(&[("matched", MORE + 1)]));
    let last = m.get(&m.at("proving")).await["last"].clone();
    assert_eq!((last["state"].as_str(), last["done"].as_i64(), last["total"].as_i64()), (Some("done"), Some(MORE + 1), Some(MORE + 1)));
    let looks = m.fake.books.lock().unwrap().looks.clone();
    assert_eq!((looks.len() as i64, looks.values().max()), (MORE + 1, Some(&1)), "nobody was asked about twice");
}

/// The program stopped while it waited for an answer. The work of each minute goes on, and leaves a question that may still be answered alone.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lookup_that_was_cut_off_goes_on_by_itself(pool: PgPool) {
    let m = moved(app(pool), files(3), 3).await;
    m.done("POST", &m.at("proving"), json!({ "action": "start" })).await;
    let app = crate::common::program(&App { work: Work::Here, ..m.app.clone() }).await;
    let stands = async || m.get(&m.at("proving")).await["last"]["state"].as_str().unwrap().to_string();
    for (minutes, asked) in [(14, 0), (16, 3)] {
        sqlx::query("UPDATE billing.proof_item SET state = 'asked', ask_id = $1, asked_at = now() - $2 * interval '1 minute'")
            .bind(Uuid::now_v7())
            .bind(minutes)
            .execute(&m.pool)
            .await
            .unwrap();
        app.run(Job::Follow, None).await.unwrap();
        for _ in 0..if asked == 0 { 40 } else { 600 } {
            if stands().await == "done" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!((stands().await == "done", m.fake.books.lock().unwrap().looks.len()), (asked > 0, asked), "after {minutes} minutes");
    }
    assert_eq!(m.findings().await, list(&[("matched", 3)]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_provider_that_is_down_stops_the_lookup_and_nobody_is_called_missing(pool: PgPool) {
    let m = moved(app(pool), files(3), 3).await;
    m.fake.books.lock().unwrap().down = true;
    assert_eq!(m.proved().await, list(&[("new", 3)]));
    let last = m.get(&m.at("proving")).await["last"].clone();
    assert_eq!((last["state"].as_str(), last["failure"].as_str()), (Some("stopped"), Some("Down for a moment")));
    m.fake.books.lock().unwrap().down = false;
    assert_eq!(m.proved().await, list(&[("matched", 3)]));
    assert_eq!(m.done("POST", &format!("/v1/billing/provider-accounts/{}/test", m.provider), json!({})).await["answer"], "works");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_old_system_really_took_is_held_against_what_harbor_would(pool: PgPool) {
    let mut f = files(7);
    let (first, _) = month();
    let (last, before) = (first - Months::new(1), first - Days::new(1));
    let pay = |n: usize, id: &str, amount: &str, method: &str, more: &str| {
        format!("{id},P{n},C1,M{n},{last},{last},{before},card,recurring,paid,{amount},USD,{method},adyen,{more}\n")
    };
    let head = f[5].1.lines().next().unwrap().to_string() + "\n";
    // 1 is the same. 2 paid another amount, 3 with another card, 4 nothing at all, 5 twice. 6 had a free month, and 7 paid ahead.
    f[5].1 = head
        + &pay(1, "Y1", "129.00", "T1", "OLD1")
        + &pay(2, "Y2", "99.00", "T2", "OLD2")
        + &pay(3, "Y3", "129.00", "T3x", "OLD3")
        + &pay(5, "Y5a", "129.00", "T5", "OLD5a")
        + &pay(5, "Y5b", "129.00", "T5", "OLD5b");
    f[4].1 += &format!("T3x,P3,C1,adyen,TOK3x,SHOP3,card,Visa ending 2003,2003,false,{ACCOUNT}\n");
    f.push(("price_changes", format!("id,membership_id,starts_on,ends_on,amount,currency\nF6,M6,{last},{before},0,USD\n")));
    f[5].1 += &format!("Y7,P7,C1,M7,{},{},{before},card,recurring,paid,387.00,USD,T7,adyen,OLD7\n", first - Months::new(3), first - Months::new(3));
    // Whoever paid less than the price could share the bill, so a file has to say that 2 pays alone.
    f.push(("membership_payers", "id,membership_id,person_id,company_id,pays,amount,currency,percent\nS2,M2,P2,,rest,,,\n".into()));
    let m = moved(app(pool), f, 7).await;
    m.fake.holds(ACCOUNT, "SHOP3", "TOK3x", "2003");
    m.proved().await;
    let compared = m.get(&m.at("moving/last-run")).await;
    let mut seen: Vec<(String, String, bool)> = compared["differences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["payer"].as_str().unwrap().into(), d["kind"].as_str().unwrap().into(), d["reason"].is_null()))
        .collect();
    seen.sort();
    let seen: Vec<(&str, &str, bool)> = seen.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), *c)).collect();
    assert_eq!(
        seen,
        [
            ("Ada2 Moss", "other_amount", true),
            ("Ada3 Moss", "other_method", true),
            ("Ada4 Moss", "only_here", true),
            ("Ada5 Moss", "twice_there", true),
            ("Ada7 Moss", "only_here", false)
        ],
        "{compared}"
    );
    let blockers = m.blockers().await;
    let named = |p: &str| blockers.iter().find(|b| b.0 == p).map(|b| b.1);
    assert_eq!(["other_amount", "other_method", "one_too_many", "taken_twice"].map(named), [Some(1); 4], "{blockers:?}");
    assert_eq!(m.take_over().await.status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_the_old_system_billed_are_never_corrected(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    m.first_run().await;
    // Somebody writes down a freeze that covers the end of last month and the first ten days of this one.
    let (first, _) = month();
    let what = harbor_core::membership::What::Freeze {
        until: Some(first + Days::new(9)),
        code: "ordinary".into(),
        fee_minor: 0,
        once_on: None,
        extends: false,
        note: None,
    };
    sqlx::query(
        "INSERT INTO memberships.membership_change (id, membership_id, number, kind, effective_on, details, reason, state, made_by)
         SELECT gen_random_uuid(), id, 1, $1, $2, $3, 'Asked at the desk', 'scheduled', '{\"kind\": \"staff\"}' FROM memberships.membership",
    )
    .bind(what.kind())
    .bind(first - Days::new(10))
    .bind(serde_json::to_value(&what).unwrap())
    .execute(&m.pool)
    .await
    .unwrap();
    let run = m.looked().await;
    sqlx::query("UPDATE billing.run SET state = 'running', started_by = '{}', started_at = now() WHERE id = $1").bind(run).execute(&m.pool).await.unwrap();
    m.bill(run).await;
    let corrected = m.texts("SELECT DISTINCT d.billed_by FROM billing.correction c JOIN billing.billed_days d ON d.id = c.billed_days_id").await;
    assert_eq!(corrected, ["harbor"], "this month is corrected, and last month belongs to the old system");
    let days = (month().1 - first).num_days() + 1;
    let back = m.number("SELECT -coalesce(sum(net_minor + tax_minor), 0)::bigint FROM billing.correction").await;
    assert!((back - PRICE * 10 / days).abs() <= 1, "ten days of this month: {back}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn history_is_kept_once_and_never_changes_what_is_owed(pool: PgPool) {
    let mut f = files(2);
    let (first, _) = month();
    let (last, before) = (first - Months::new(1), first - Days::new(1));
    f.push(("balances", format!("id,person_id,club_id,amount,currency,as_of\nB1,P1,C1,40.00,USD,{first}\n")));
    f.push((
        "invoices",
        format!("id,payer_person_id,club_id,membership_id,number,issued_on,due_on,period_from,period_to,amount,open,currency\nI1,P1,C1,M1,2041,{last},{last},{last},{before},129.00,40.00,USD\n"),
    ));
    let m = moved(app(pool), f.clone(), 2).await;
    let owes = "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE ledger_code = 'receivable'";
    assert_eq!(m.number(owes).await, 4_000, "the balance alone says what is owed");
    let days = "SELECT billed_by || ' ' || reference FROM billing.billed_days ORDER BY 1";
    assert_eq!(m.texts(days).await, ["old I1", "old Y2"], "a bill and its payment are the same days");
    let again = bring(&m.app, &f).await;
    assert!(again.reconcile.unwrap().agrees);
    assert_eq!((m.number(owes).await, m.number("SELECT count(*) FROM billing.old_payment").await, m.texts(days).await.len()), (4_000, 2, 2));
    assert!(!m.blockers().await.iter().any(|b| b.0 == "open_differs"));

    // A bill that leaves something else open than the balance says is named.
    let n = f.len() - 1;
    f[n].1 = f[n].1.replace("129.00,40.00", "129.00,55.00");
    bring(&m.app, &f).await;
    assert!(m.blockers().await.contains(&("open_differs".to_string(), 1, 0)));

    // The days the old system billed are taken, whoever asks for them.
    let membership: Uuid = sqlx::query_scalar("SELECT membership_id FROM billing.billed_days WHERE reference = 'Y2'").fetch_one(&m.pool).await.unwrap();
    let mut tx = m.pool.begin().await.unwrap();
    let days = Before { membership_id: membership, from: before, to: first, billed_by: "someone else", reference: None, amount_minor: None };
    assert!(billed_before(&mut tx, days).await.is_err());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_billed_twice_by_the_old_system_are_named(pool: PgPool) {
    let mut f = files(1);
    let (first, _) = month();
    let (last, before) = (first - Months::new(1), first - Days::new(1));
    f[5].1 += &format!("Y9,P1,C1,M1,{last},{},{before},card,desk,paid,60.00,USD,,,\n", last + Days::new(9));
    let m = moved(app(pool), f, 1).await;
    assert!(m.blockers().await.contains(&("days_billed_twice".to_string(), 1, 0)), "{:?}", m.blockers().await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn payments_the_old_system_makes_are_seen_and_touch_nothing(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    let by = json!({ "additionalData": { "shopperReference": "SHOP1", "shopperInteraction": "ContAuth" } });
    let paid = item("AUTHORISATION", "NEW1", "", "old-system-77", PRICE, true, by.clone());
    let no = item(
        "AUTHORISATION",
        "NEW2",
        "",
        "old-system-78",
        PRICE,
        false,
        json!({ "reason": "Not enough balance", "additionalData": { "shopperReference": "SHOP2", "shopperInteraction": "ContAuth" } }),
    );
    let stranger = item("AUTHORISATION", "NEW3", "", "web-shop-5", 900, true, json!({ "additionalData": { "shopperReference": "SOMEBODY" } }));
    for _ in 0..2 {
        assert_eq!(m.notice(&[paid.clone(), no.clone(), stranger.clone()]).await, StatusCode::OK);
    }
    assert_eq!(m.notice(&[item("REFUND", "REF9", "NEW1", "old-system-77", 2_900, true, json!({}))]).await, StatusCode::OK);
    assert_eq!(m.notice(&[item("CHARGEBACK", "DIS9", "OLD2", "old-system-2", PRICE, true, json!({ "reason": "Not recognized" }))]).await, StatusCode::OK);
    let seen = m.get(&m.at("moving/payments")).await;
    assert_eq!([&seen["count"], &seen["paid_minor"], &seen["refunded_minor"], &seen["declined"]], [4, PRICE * 3, 2_900, 1]);
    assert_eq!(m.get(&m.at("moving/payments?result=disputed")).await["payments"][0]["payment_ref"], "OLD2");
    assert_eq!(m.texts("SELECT DISTINCT outcome FROM billing.provider_notice ORDER BY 1").await, ["history", "not_ours"]);
    assert_eq!((m.number("SELECT count(*) FROM billing.payment").await, m.number("SELECT count(*) FROM billing.ledger_entry").await), (0, 0));

    // The file that comes later has the same payment, and it stays one.
    let mut f = files(2);
    let (first, _) = month();
    f[5].1 += &format!("Y8,P1,C1,M1,{first},,,card,recurring,paid,129.00,USD,T1,adyen,NEW1\n");
    assert!(bring(&m.app, &f).await.reconcile.unwrap().agrees);
    let one: (i64, i64, String) = sqlx::query_as("SELECT count(*), max(refunded_minor), max(heard_by) FROM billing.old_payment WHERE payment_ref = 'NEW1'")
        .fetch_one(&m.pool)
        .await
        .unwrap();
    assert_eq!(one, (1, 2_900, "file".into()));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_notice_that_is_not_signed_right_is_refused(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    let mut wrong = item("AUTHORISATION", "NEW1", "", "x", PRICE, true, json!({ "additionalData": { "shopperReference": "SHOP1" } }));
    wrong["amount"]["value"] = json!(1);
    assert_eq!(m.notice(&[wrong]).await, StatusCode::BAD_REQUEST);
    let mut elsewhere = item("AUTHORISATION", "NEW1", "", "x", PRICE, true, json!({}));
    elsewhere["merchantAccountCode"] = json!("SomebodyElse");
    assert_eq!(m.notice(&[elsewhere]).await, StatusCode::BAD_REQUEST);
    assert_eq!(m.number("SELECT count(*) FROM billing.provider_notice WHERE notice_id <> 'before'").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_old_payment_is_given_back_through_adyen_once(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    let old = m.get(&m.at("moving/payments")).await["payments"][0]["id"].as_str().unwrap().to_string();
    let path = format!("/v1/old-payments/{old}/take-on");
    assert_eq!(m.ask("POST", &path, json!({})).await.status, StatusCode::CONFLICT, "the old system has to know of it");
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    let payment = m.done("POST", &path, json!({})).await["payment_id"].as_str().unwrap().to_string();
    assert_eq!(m.done("POST", &path, json!({})).await["payment_id"], payment.as_str());
    assert_eq!(m.number("SELECT count(*) FROM billing.ledger_entry").await, 0);
    let refund = json!({ "amount_minor": 2_900, "reason": "Closed for a week", "owes_less": true });
    let given = m.ask("POST", &format!("/v1/payments/{payment}/refunds"), refund).await;
    assert_eq!(given.status, StatusCode::CREATED, "{}", given.body);
    assert_eq!(m.fake.books.lock().unwrap().refunds, [("OLD1".to_string(), 2_900)]);
    assert_eq!(m.texts("SELECT state FROM billing.refund").await, ["sent"], "Adyen only says it has the request");
    let reference = m.texts("SELECT id::text FROM billing.refund").await[0].clone();
    for _ in 0..2 {
        assert_eq!(m.notice(&[item("REFUND", "REF0000000000001", "OLD1", &reference, 2_900, true, json!({}))]).await, StatusCode::OK);
    }
    assert_eq!(m.texts("SELECT state FROM billing.refund").await, ["done"]);
    assert_eq!(m.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code = 'clearing'").await, -2_900);
    assert_eq!(m.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_that_vanished_waits_for_a_person_and_is_not_tried_twice(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    m.fake.books.lock().unwrap().stored.remove(&(ACCOUNT.into(), "SHOP2".into()));
    let run = m.looked().await;
    m.act(&m.boss, run, json!({ "action": "approve" })).await;
    m.act(&m.desk, run, json!({ "action": "start", "first": 9 })).await;
    m.bill(run).await;
    m.act(&m.desk, run, json!({ "action": "resume" })).await;
    m.bill(run).await;
    assert_eq!(m.fake.taken().len(), 1);
    assert_eq!(m.texts("SELECT state FROM billing.payment ORDER BY 1").await, ["missed", "paid"]);
    let debts = "SELECT count(*) FROM billing.debt_case WHERE state = 'open'";
    assert_eq!(m.number(debts).await, 0, "no bank said no, so a person looks first");
    let waits = m.texts("SELECT payment_id::text FROM billing.payment_failure WHERE kind = 'refused' AND next = 'person' AND lifted_at IS NULL").await;
    assert_eq!(waits.len(), 1);
    m.done("POST", &format!("/v1/billing/failures/{}", waits[0]), json!({ "action": "ask_for_card", "reason": "The card is gone at the provider" })).await;
    assert_eq!((m.number(debts).await, m.fake.taken().len()), (1, 1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_charge_is_not_sent_again_for_somebody_harbor_no_longer_charges(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    let account = m.account(1).await;
    let mut tx = m.pool.begin().await.unwrap();
    let payer = harbor::billing::invoices::hold(&mut tx, account).await.unwrap();
    let actor = common::actor();
    let want = payments::Want { amount: 5_000, invoice: None, run_item: None, cause: "staff", method: None, actor: &actor };
    let payments::Began::Asked(..) = payments::begin_charge(&m.app, &mut tx, &payer, want).await.unwrap() else { panic!("Harbor charges here") };
    tx.commit().await.unwrap();
    let no = "CREATE OR REPLACE FUNCTION platform.may_charge(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$ SELECT false $$";
    sqlx::query(no).execute(&m.pool).await.unwrap();
    payments::loose_ends(&crate::common::program(&m.app).await, m.club, None).await.unwrap();
    assert_eq!(m.fake.taken(), []);
    assert_eq!(m.texts("SELECT state FROM billing.payment").await, ["unknown"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_settlement_report_is_matched_to_the_line(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    let run = m.looked().await;
    m.act(&m.boss, run, json!({ "action": "approve" })).await;
    m.act(&m.desk, run, json!({ "action": "start", "first": 9 })).await;
    m.bill(run).await;
    let (first, _) = month();
    let mut csv = String::from(
        "Company Account,Merchant Account,Psp Reference,Merchant Reference,Payment Method,Creation Date,TimeZone,Type,Modification Reference,Gross Currency,Gross Debit (GC),Gross Credit (GC),Exchange Rate,Net Currency,Net Debit (NC),Net Credit (NC),Batch Number\n",
    );
    let mut line = |psp: &str, kind: &str, other: &str, gross: (&str, &str), net: (&str, &str)| {
        csv += &format!("Tidewater,{ACCOUNT},{psp},,visa,{first} 04:00:00,EST,{kind},{other},USD,{},{},1,USD,{},{},7\n", gross.0, gross.1, net.0, net.1);
    };
    for t in m.fake.taken() {
        line(&t.psp, "Settled", "", ("", "129.00"), ("", "125.90"));
    }
    // One the old system took, and one nobody knows.
    line("OLD1", "Settled", "", ("", "129.00"), ("", "126.00"));
    line("WHO", "Settled", "", ("", "10.00"), ("", "9.50"));
    line("", "MerchantPayout", "", ("", ""), ("387.30", ""));
    m.fake.books.lock().unwrap().report = csv;
    let url = format!("{}/reports/download/MerchantAccount/{ACCOUNT}/settlement_detail_report_batch_7.csv", m.fake.host);
    let ready = item("REPORT_AVAILABLE", "settlement_detail_report_batch_7.csv", "", "", 0, true, json!({ "reason": url }));
    for _ in 0..2 {
        assert_eq!(m.notice(std::slice::from_ref(&ready)).await, StatusCode::OK);
    }
    let matching = m.get(&format!("/v1/billing/matching?club_id={}", m.club)).await;
    assert_eq!((matching["payouts"][0]["net_minor"].as_i64(), matching["payouts"].as_array().unwrap().len()), (Some(38_730), 1), "{matching}");
    let problems: Vec<(&str, i64)> =
        matching["problems"].as_array().unwrap().iter().map(|p| (p["provider_ref"].as_str().unwrap(), p["unmatched_minor"].as_i64().unwrap())).collect();
    assert_eq!(problems, [("WHO", 1_000)]);
    let sums: Vec<(String, i64)> =
        sqlx::query_as("SELECT ledger_code, sum(amount_minor)::bigint FROM billing.ledger_line WHERE ledger_code IN ('bank', 'fees', 'clearing', 'unmatched', 'opening') GROUP BY 1 HAVING sum(amount_minor) <> 0 ORDER BY 1")
            .fetch_all(&m.pool)
            .await
            .unwrap();
    assert_eq!(sums, list(&[("bank", 38_730), ("fees", 970), ("opening", -12_900), ("unmatched", -1_000)]));
    // A report from anywhere else is not fetched.
    let away = item(
        "REPORT_AVAILABLE",
        "settlement_detail_report_batch_8.csv",
        "",
        "",
        0,
        true,
        json!({ "reason": "https://example.com/settlement_detail_report_batch_8.csv" }),
    );
    assert_eq!(m.notice(&[away]).await, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_of_stored_cards_needs_a_person_and_a_fresh_sign_in(pool: PgPool) {
    let m = moved(app(pool), files(3), 0).await;
    let key = common::with_key(&m.app, billing_help::EVERYTHING).await;
    let signed_in = async |minutes: i32, path: &str| {
        sqlx::query("UPDATE platform.staff_session SET proved_at = now() - make_interval(mins => $1)").bind(minutes).execute(&m.pool).await.unwrap();
        m.desk.get(path).await
    };
    let downloads = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action IN ('payment_methods.fetched', 'cards_to_move.fetched') AND subject_id = $1 AND after ->> 'count' = '3' AND after ->> 'name' = (SELECT name FROM platform.club WHERE id = $1)")
            .bind(m.club)
            .fetch_one(&m.pool)
            .await
            .unwrap()
    };
    for (before, path) in ["proving/methods.csv", "moving/to-send.csv"].map(|p| m.at(p)).iter().enumerate() {
        let before = before as i64;
        assert_eq!(key.get(path).await.status, StatusCode::FORBIDDEN, "{path}");
        let old = signed_in(11, path).await;
        assert_eq!((old.status, &old.body["type"]), (StatusCode::FORBIDDEN, &json!("prove_again")), "{path}");
        assert_eq!(downloads().await, before, "{path}");
        let file = signed_in(0, path).await;
        assert_eq!((file.status, String::from_utf8(file.bytes).unwrap().lines().count()), (StatusCode::OK, 4), "{path}");
        assert_eq!(downloads().await, before + 1, "{path}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cards_from_another_processor_are_joined_to_their_payers(pool: PgPool) {
    let mut f = files(3);
    f[4].1 = f[4].1.replace(",adyen,", ",otherpay,");
    let mut app = app(pool);
    app.address = Some("https://harbor.example.com".into());
    let mut m = moved(app, f, 0).await;
    m.desk.headers.push(("origin".into(), "https://elsewhere.example.com".into()));
    let send = String::from_utf8(m.desk.get(&m.at("moving/to-send.csv")).await.bytes).unwrap();
    assert_eq!(send.lines().count(), 4);
    let one = m.account(1).await;
    assert!(send.contains(&format!("{one},T1,SHOP1,TOK1,card,1001,")), "{send}");
    assert!(!send.contains("Ada"), "no names go along");
    let file = format!(
        "status,shopperReference,recurringDetailReference,expiryMonth,expiryYear,cardSummary,paymentMethodVariant,echodata,statusMessage,networkTxReferenceStatus,somethingNew\n\
         Success,{one},NEW1,12,2039,1001,visa,T1,,Provided,x\nSuccess,,NEW2,12,2039,1002,mc,T2,,Provided,x\nSkipped,{},,,,,,T3,Card expired,,\nSuccess,NOBODY,NEW4,12,2039,1009,visa,,,,\n",
        m.account(3).await
    );
    let post = |save: bool| {
        let path = m.at(&format!("moving/stored-file?provider=adyen&save={save}"));
        let r = m.desk.headers.iter().fold(axum::http::Request::post(path), |r, (name, value)| r.header(name, value));
        let r = r.header("content-type", "text/csv").body(axum::body::Body::from(file.clone())).unwrap();
        let app = m.app.clone();
        async move {
            use http_body_util::BodyExt;
            use tower::ServiceExt;
            let r = harbor::app::router(crate::common::program(&app).await).oneshot(r).await.unwrap();
            let status = r.status();
            (status, serde_json::from_slice::<Value>(&r.into_body().collect().await.unwrap().to_bytes()).unwrap())
        }
    };
    let tokens = "SELECT provider || ' ' || token_ref FROM billing.payment_method ORDER BY 1";
    let (status, looked) = post(false).await;
    assert_eq!((status, looked["matched"].as_i64()), (StatusCode::OK, Some(2)), "{looked}");
    assert_eq!(m.texts(tokens).await, ["otherpay TOK1", "otherpay TOK2", "otherpay TOK3"], "only looked at");
    for _ in 0..2 {
        let (_, saved) = post(true).await;
        let open: Vec<&str> = saved["open"].as_array().unwrap().iter().map(|o| o["found"].as_str().unwrap()).collect();
        assert_eq!((saved["stored"].as_i64(), open), (Some(2), vec!["skipped", "nobody"]), "{saved}");
        let why: Vec<&str> = saved["open"].as_array().unwrap().iter().map(|o| o["message"].as_str().unwrap()).collect();
        assert_eq!(why, ["The provider did not bring this one in. It says: Card expired", "Harbor does not know the number NOBODY. The card may be fine."]);
        assert_eq!(m.texts(tokens).await, ["adyen NEW1", "adyen NEW2", "otherpay TOK3"]);
    }

    // Whoever is left gets a link of their own.
    let three = m.account(3).await;
    let made = m.done("POST", &m.at("method-links"), json!({ "account_ids": [three], "kind": "card" })).await;
    let (address, secret) = made[0]["url"].as_str().unwrap().split_once('#').unwrap();
    assert_eq!(address, "https://harbor.example.com/pay", "built from Harbor's own address, whatever the request says");
    assert_eq!(m.number("SELECT count(*) FROM billing.method_link WHERE secret_hash LIKE 'hbr%'").await, 0);
    let member = common::Client::new(&m.app);
    let body = json!({ "secret": secret });
    assert_eq!(member.send("POST", "/v1/method-links/read", Some(body.clone())).await.body["state"], "new");
    let before = member.send("POST", "/v1/method-links/open", Some(json!({ "secret": secret, "agreed": "an older one" }))).await;
    assert_eq!(before.status, StatusCode::UNPROCESSABLE_ENTITY, "they agree to the words they saw");
    let words = &member.send("POST", "/v1/method-links/read", Some(body)).await.body["words"];
    let member = member.with("user-agent", "Tidewater browser").with("x-forwarded-for", "10.0.0.1").with("x-harbor-address", "203.0.113.9");
    let page = member.send("POST", "/v1/method-links/open", Some(json!({ "secret": secret, "agreed": words["version"] }))).await;
    assert_eq!(
        (page.status, page.body["state"].as_str(), page.body["url"].as_str()),
        (StatusCode::OK, Some("ready"), Some("https://test.adyen.link/PL1")),
        "{}",
        page.body
    );
    let wrong = member.send("POST", "/v1/method-links/read", Some(json!({ "secret": "somethingelse" }))).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    let session = m.fake.books.lock().unwrap().sessions[0].clone();
    assert_eq!(session["returnUrl"], "https://harbor.example.com/pay");
    assert!(!session.to_string().contains(secret), "the provider never sees it");
    assert_eq!(m.texts("SELECT x::text FROM billing.provider_ask x").await.iter().filter(|a| a.contains(secret)).count(), 0);
    let paths = m.get("/v1/openapi.json").await["paths"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert!(paths.iter().all(|p| !p.contains("{secret}")), "no address takes it");
    let details = json!({ "additionalData": { "tokenization.storedPaymentMethodId": "NEW3", "tokenization.shopperReference": session["shopperReference"], "cardSummary": "1003", "expiryDate": "12/2039" } });
    let stored = item("AUTHORISATION", "SETUP1", "", session["reference"].as_str().unwrap(), 0, true, details);
    assert_eq!(m.notice(&[stored]).await, StatusCode::OK);
    assert_eq!(m.get(&m.at("method-links")).await[0]["state"], "done");
    assert!(m.texts(tokens).await.contains(&"adyen NEW3".to_string()));

    // What they agreed to is kept with the card, and can be shown to a bank.
    let proof = m.get(&format!("/v1/billing/accounts/{three}/agreements")).await;
    let kept = proof["agreements"].as_array().unwrap().iter().find(|a| a["how"] == "link").unwrap();
    assert_eq!(
        (&kept["words"], &kept["browser"], &kept["came_from"], kept["label"].is_string()),
        (&words["text"], &json!("Tidewater browser"), &json!("203.0.113.9"), true),
        "{proof}"
    );
    assert!(sqlx::query("UPDATE billing.agreement SET words = 'something else'").execute(&m.pool).await.is_err());
    assert!(sqlx::query("DELETE FROM billing.agreement").execute(&m.pool).await.is_err());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_answer_from_the_reader_is_asked_for_and_not_charged_again(pool: PgPool) {
    let mut f = files(2);
    f.push(("balances", format!("id,person_id,club_id,amount,currency,as_of\nB1,P1,C1,40.00,USD,{}\n", month().0)));
    let m = moved(app(pool), f, 2).await;
    let reader = m.done("POST", &m.at("terminals"), json!({ "provider_account_id": m.provider, "device": "V400m-324688179", "name": "Front desk" })).await;
    m.fake.books.lock().unwrap().terminal_silent = true;
    let at = format!("/v1/terminals/{}/payments", reader["id"].as_str().unwrap());
    // What came over as owed is charged by the old system, so the reader is not asked for it.
    let no = m.ask("POST", &at, json!({ "account_id": m.account(1).await, "amount_minor": 4_000 })).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("not_possible_there")), "{}", no.body);
    assert_eq!(m.fake.books.lock().unwrap().terminal.len(), 0);
    // What is owed to Harbor is paid in person while the old system still charges the cards on file.
    let payer = m.account(2).await;
    sqlx::query(
        "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
         SELECT gen_random_uuid(), $1, current_date, x.code, x.account, x.minor, 'USD', '{}' FROM (VALUES ('receivable', $2, 4000), ('other_income', NULL, -4000)) x (code, account, minor)",
    )
    .bind(Uuid::now_v7())
    .bind(payer)
    .execute(&m.pool)
    .await
    .unwrap();
    let paid = m.done("POST", &at, json!({ "account_id": payer, "amount_minor": 4_000 })).await;
    assert_eq!(paid["state"], "paid", "{paid}");
    assert_eq!(m.fake.books.lock().unwrap().terminal.len(), 1);
    assert_eq!((owes(&m, 1).await, owes(&m, 2).await), (4_000, 0));
}

/// Whoever charges a debt takes the money for it. That is the old system until the switch, and Harbor from then on.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_old_debt_is_refused_until_the_switch_and_then_taken_once(pool: PgPool) {
    let mut f = files(1);
    f.push(("balances", format!("id,person_id,club_id,amount,currency,as_of\nB1,P1,C1,40.00,USD,{}\n", month().0)));
    let m = moved(app(pool), f, 1).await;
    let reader = m.done("POST", &m.at("terminals"), json!({ "provider_account_id": m.provider, "device": "V400m-324688179", "name": "Front desk" })).await;
    let at = format!("/v1/terminals/{}/payments", reader["id"].as_str().unwrap());
    let debt = json!({ "account_id": m.account(1).await, "amount_minor": 4_000 });
    let with = |how: &str| json!({ "account_id": debt["account_id"], "amount_minor": 4_000, "how": how });
    for (path, body) in [(at.as_str(), debt.clone()), ("/v1/payments", with("cash"))] {
        let no = m.ask("POST", path, body).await;
        assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("not_possible_there")), "{}", no.body);
    }
    assert_eq!(m.ask("POST", "/v1/payments", with("stored")).await.status, StatusCode::CONFLICT);
    let asked = || m.fake.books.lock().unwrap().terminal.len();
    assert_eq!((m.fake.taken().len(), asked()), (0, 0));
    assert_eq!(owes(&m, 1).await, 4_000);

    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    assert_eq!(m.done("POST", &at, debt.clone()).await["state"], "paid");
    assert_eq!(owes(&m, 1).await, 0);
    // It is not taken twice: first Harbor says that it was just paid, and to whoever insists that nothing is owed.
    for (insists, field) in [(false, "again"), (true, "amount_minor")] {
        let mut body = with("cash");
        body["again"] = json!(insists);
        let no = m.ask("POST", "/v1/payments", body).await;
        assert_eq!((no.status, &no.body["field"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!(field)), "{}", no.body);
    }
    // The first run takes the dues of the month, and the old debt is not in it.
    m.first_run().await;
    assert_eq!(m.fake.taken().iter().map(|t| t.amount).collect::<Vec<_>>(), [PRICE]);
    assert_eq!(asked(), 1);
    assert_eq!(owes(&m, 1).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_brought_over_goes_out_and_in_again_the_same(pool: PgPool) {
    let mut f = files(3);
    let (first, _) = month();
    f.push((
        "price_changes",
        format!(
            "id,membership_id,starts_on,ends_on,amount,currency,reason\nF1,M1,{first},{},0,USD,Free month\nF2,M2,{},,139.00,USD,New price\n",
            month().1,
            first + Months::new(2)
        ),
    ));
    f.push(("invoices", format!("id,payer_person_id,club_id,number,issued_on,amount,open,currency\nI1,P1,C1,2041,{first},20.00,0.00,USD\n")));
    let m = moved(app(pool), f, 3).await;
    let turn = first + Months::new(2);
    let prices = "SELECT amount_minor || ' ' || starts_on || coalesce(' ' || ends_on, '') FROM memberships.brought_price ORDER BY 1";
    assert_eq!(m.texts(prices).await, [format!("0 {first} {}", month().1), format!("13900 {turn}")]);
    let (out, _) = harbor::export::folder(&m.pool).await.unwrap();
    let again = harbor::imports::reconcile_folder(&crate::common::program(&m.app).await, &out).await.unwrap();
    assert!(again.agrees, "{again:?}");
    let text = |name: &str| String::from_utf8(out[name].clone()).unwrap();
    assert!(text("memberships.csv").contains("129.00"));
    assert_eq!(["price_changes.csv", "invoices.csv", "payments.csv"].map(|n| text(n).lines().count()), [3, 2, 4]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_removed_card_is_in_no_export_and_no_membership_names_it(pool: PgPool) {
    let mut f = files(2);
    f[2].1 = f[2].1.replacen("129.00,USD,\n", "129.00,USD,T1\n", 1);
    let m = moved(app(pool), f, 2).await;
    let named = m.texts("SELECT payment_method_id::text FROM memberships.membership WHERE payment_method_id IS NOT NULL").await;
    let card = named.first().unwrap();
    m.done("POST", &format!("/v1/billing/methods/{card}"), json!({ "action": "remove" })).await;
    let (out, _) = harbor::export::folder(&m.pool).await.unwrap();
    let text = |name: &str| String::from_utf8(out[name].clone()).unwrap();
    assert_eq!(text("payment_methods.csv").lines().count(), 2, "the heading and the one that is left");
    assert!(!text("payment_methods.csv").contains(card) && !text("memberships.csv").contains(card));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_free_period_that_was_taken_back_there_no_longer_counts(pool: PgPool) {
    let (first, last) = month();
    let mut f = files(3);
    let head = "id,membership_id,starts_on,ends_on,amount,currency\n";
    f.push(("price_changes", format!("{head}F1,M1,{first},{last},0,USD\nF2,M2,{first},{last},0,USD\nF3,M3,{first},{last},0,EUR\n")));
    let prices = "SELECT r.source_key FROM memberships.brought_price b JOIN platform.import_record r ON r.target_id = b.id ORDER BY 1";
    let done = bring(&app(pool.clone()), &f).await;
    let refused = |i: &harbor::imports::Import| i.counts.iter().find(|c| c.file == "price_changes").map(|c| (c.rows, c.refused));
    assert_eq!(refused(&done), Some((3, 1)), "a price in another currency is named, and never dropped");
    let kept = async || sqlx::query_scalar::<_, String>(prices).fetch_all(&pool).await.unwrap();
    assert_eq!(kept().await, ["F1", "F2"]);
    f[6].1 = format!("{head}F1,M1,{first},{last},0,USD\n");
    bring(&app(pool.clone()), &f).await;
    assert_eq!(kept().await, ["F1"]);
    // It may come back.
    f[6].1 = format!("{head}F1,M1,{first},{last},0,USD\nF2,M2,{first},{last},0,USD\n");
    bring(&app(pool.clone()), &f).await;
    assert_eq!(kept().await, ["F1", "F2"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_price_put_away_when_going_back_is_not_brought_again(pool: PgPool) {
    let (first, last) = month();
    let mut f = files(2);
    let head = "id,membership_id,starts_on,ends_on,amount,currency\n";
    f.push(("price_changes", format!("{head}F1,M1,{first},,60.00,USD\nF2,M2,{first},{last},0,USD\n")));
    bring(&app(pool.clone()), &f).await;
    let prices = async || {
        sqlx::query_as::<_, (String, i64)>(
            "SELECT r.source_key, b.amount_minor FROM memberships.brought_price b JOIN platform.import_record r ON r.target_id = b.id ORDER BY 1",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    assert_eq!(prices().await, [("F1".to_string(), 6_000), ("F2".to_string(), 0)]);
    // What going back does with a price that began and has no end: Harbor's own came after it.
    sqlx::query("DELETE FROM memberships.brought_price WHERE ends_on IS NULL").execute(&pool).await.unwrap();
    for _ in 0..2 {
        let again = bring(&app(pool.clone()), &f).await;
        let counts = again.counts.iter().find(|c| c.file == "price_changes").unwrap();
        assert_eq!((counts.created, counts.same, prices().await), (0, 2, vec![("F2".to_string(), 0)]));
    }
    // One that was changed over there since is news.
    f[6].1 = format!("{head}F1,M1,{first},,65.00,USD\nF2,M2,{first},{last},0,USD\n");
    bring(&app(pool.clone()), &f).await;
    assert_eq!(prices().await, [("F1".to_string(), 6_500), ("F2".to_string(), 0)]);
}

#[tokio::test]
async fn the_stand_in_answers_like_the_documentation() {
    let fake = Fake::start().await;
    fake.holds(ACCOUNT, "SHOP1", "TOK1", "4242");
    let list: Value = reqwest::Client::new()
        .get(format!("{}/checkout/v72/storedPaymentMethods?merchantAccount={ACCOUNT}&shopperReference=SHOP1", fake.host))
        .header("x-api-key", "test-key")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!((list["storedPaymentMethods"][0]["id"].as_str(), list["shopperReference"].as_str()), (Some("TOK1"), Some("SHOP1")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_nobody_charges_is_said_from_the_first_day(pool: PgPool) {
    let m = moved(app(pool), files(3), 3).await;
    let daily = "SELECT count(*) FROM platform.outbox_event WHERE type = 'billing.nobody_charges'";
    let said = async |why: &str| {
        let all = m.get("/v1/billing/nobody-charges").await;
        let one = &all[0];
        assert_eq!((all.as_array().unwrap().len(), &one["why"], &one["memberships"], &one["monthly_minor"]), (1, &json!(why), &json!(3), &json!(PRICE * 3)));
        let overview = m.get("/v1/overview").await;
        assert_eq!(overview["nobody_charges"], all);
        let club = overview["clubs"].as_array().unwrap().iter().find(|c| c["id"] == json!(m.club)).unwrap();
        assert!(club["monthly_minor"].is_null(), "Harbor bills nobody there: {club}");
        assert_eq!(&m.get(&format!("/v1/billing?club_id={}", m.club)).await["nobody_charges"], one);
    };
    said("nobody_said").await;

    // Whoever works at another club learns nothing of this one.
    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Saltmarsh', 'America/New_York', 'USD', 'US')")
        .bind(other)
        .execute(&m.pool)
        .await
        .unwrap();
    Browser::staff(&m.app, "ada@example.com", &[]).await;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Looks', '{people.read,billing.read}')").execute(&m.pool).await.unwrap();
    for (email, club, sees) in [("grace@example.com", other, 0), ("tess@example.com", m.club, 1)] {
        let who = Browser::staff(&m.app, email, &[("Looks", Some(vec![club]))]).await;
        let (all, today) = (who.get("/v1/billing/nobody-charges").await, who.get("/v1/overview").await);
        assert_eq!((all.body.as_array().map(Vec::len), &today.body["nobody_charges"]), (Some(sees), &all.body), "{email}");
    }

    for _ in 0..2 {
        harbor::billing::daily(&crate::common::program(&m.app).await).await;
    }
    assert_eq!(m.number(daily).await, 1, "once a day");

    // A move is planned, so the other system is known to charge until the switch.
    sqlx::query("INSERT INTO platform.move (id, name, club_id, size, switch_on, billing_day) VALUES (gen_random_uuid(), 'Tidewater', $1, 'small', current_date + 30, 1)")
        .bind(m.club)
        .execute(&m.pool)
        .await
        .unwrap();
    assert_eq!(m.get("/v1/billing/nobody-charges").await, json!([]));
    // Harbor took over, and nobody confirmed it.
    sqlx::query("UPDATE platform.run_by SET runner = 'here' WHERE club_id = $1 AND area = 'payments'").bind(m.club).execute(&m.pool).await.unwrap();
    said("not_confirmed").await;
    sqlx::query("UPDATE platform.run_by SET charge_from = now() WHERE club_id = $1 AND area = 'payments'").bind(m.club).execute(&m.pool).await.unwrap();
    assert_eq!(m.get("/v1/billing/nobody-charges").await, json!([]));
    let overview = m.get("/v1/overview").await;
    assert_eq!(overview["nobody_charges"], json!([]));
    let club = overview["clubs"].as_array().unwrap().iter().find(|c| c["id"] == json!(m.club)).unwrap();
    assert_eq!(club["monthly_minor"], json!(PRICE * 3), "{club}");
}

/// The front page asks for this on every visit, and it is one question for all the clubs.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn clubs_nobody_charges_are_found_at_once_among_many_members(pool: PgPool) {
    let m = moved(app(pool), files(3), 3).await;
    sqlx::raw_sql(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT gen_random_uuid(), 'Tidewater ' || n, 'America/New_York', 'USD', 'US' FROM generate_series(1, 6) n;
         INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), id, 'payments', 'there' FROM platform.club ON CONFLICT DO NOTHING;
         BEGIN; SET LOCAL session_replication_role = replica;
         WITH one AS (SELECT m.plan_id, m.starts_on, l.amount_minor FROM memberships.membership m JOIN memberships.membership_price_line l ON l.membership_id = m.id LIMIT 1),
           n AS MATERIALIZED (SELECT gen_random_uuid() AS person, gen_random_uuid() AS account, gen_random_uuid() AS membership, id AS club_id FROM platform.club, generate_series(1, 300) WHERE name LIKE 'Tidewater _'),
           p AS (INSERT INTO people.person (id, first_name, last_name) SELECT person, 'Ada', 'Moss' FROM n),
           a AS (INSERT INTO billing.account (id, person_id, club_id, currency) SELECT account, person, club_id, 'USD' FROM n),
           m AS (INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) SELECT membership, account, plan_id, club_id, 'active', starts_on FROM n, one)
         INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on) SELECT gen_random_uuid(), membership, amount_minor, 'USD', 'imported', starts_on FROM n, one;
         COMMIT;",
    )
    .execute(&m.pool)
    .await
    .unwrap();
    for analyzed in [false, true] {
        if analyzed {
            sqlx::raw_sql("ANALYZE memberships.membership, memberships.membership_price_line, billing.account").execute(&m.pool).await.unwrap();
        }
        // It takes far less than a second. Worked out again for every member it takes half a minute.
        let found = tokio::time::timeout(std::time::Duration::from_secs(5), m.get("/v1/billing/nobody-charges")).await;
        let found = found.unwrap_or_else(|_| panic!("no answer after five seconds, analyzed: {analyzed}"));
        let many: Vec<_> = found.as_array().unwrap().iter().filter(|c| c["memberships"] == json!(300) && c["monthly_minor"] == json!(PRICE * 300)).collect();
        assert_eq!((found.as_array().unwrap().len(), many.len()), (7, 6), "{found}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_or_account_that_changed_stays_the_same_way_to_pay(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    sqlx::query("UPDATE billing.payment_method SET kind = 'bank' WHERE token_ref = 'TOK2'").execute(&m.pool).await.unwrap();
    // The network replaced the first one's card, and Adyen kept its reference.
    m.fake.books.lock().unwrap().stored.remove(&(ACCOUNT.to_string(), "SHOP1".to_string()));
    m.fake.holds(ACCOUNT, "SHOP1", "TOK1", "7777");
    let updated = json!({ "type": "recurring.token.updated", "eventId": "E1", "data": { "merchantAccount": ACCOUNT, "storedPaymentMethodId": "TOK1", "shopperReference": "SHOP1" } });
    let details = json!({ "reasonCode": "C07", "newBankAccountNumber": "5550001234", "newBranchCode": "021000021" });
    let changed =
        json!({ "type": "ach.notificationOfChange", "data": { "pspReference": "SOMETHING", "shopperReference": "SHOP2", "notificationOfChange": details } });
    for _ in 0..2 {
        assert_eq!(m.token_notice(updated.clone()).await, StatusCode::OK);
        assert_eq!(m.token_notice(changed.clone()).await, StatusCode::OK);
    }
    let now = m.texts("SELECT token_ref || ' ' || last_four || ' ' || coalesce(new_details, '-') FROM billing.payment_method ORDER BY token_ref").await;
    assert_eq!(now, ["TOK1 7777 -", "TOK2 1002 C07"]);
    let kept = m.texts("SELECT n::text FROM billing.provider_notice n UNION ALL SELECT e::text FROM platform.outbox_event e UNION ALL SELECT a::text FROM platform.audit_log a").await;
    assert!(kept.iter().all(|k| !k.contains("5550001234")), "the new number is kept nowhere");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_is_asked_about_where_it_was_asked_for(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    m.fake.books.lock().unwrap().lose.insert("SHOP1".into());
    let run = m.first_run().await;
    // Somebody changes the settings to another address, which knows nothing of the first question.
    let elsewhere = Fake::start().await;
    elsewhere.holds(ACCOUNT, "SHOP1", "TOK1", "1001");
    sqlx::query("UPDATE billing.provider_account SET settings = settings || jsonb_build_object('test_host', $1::text)")
        .bind(&elsewhere.host)
        .execute(&m.pool)
        .await
        .unwrap();
    payments::loose_ends(&crate::common::program(&m.app).await, m.club, None).await.unwrap();
    m.bill(run).await;
    assert_eq!((m.fake.taken().len(), elsewhere.taken().len()), (1, 0));
    assert_eq!(m.texts("SELECT state FROM billing.payment").await, ["paid"]);
}

/// A member stands at a reader, and nobody knows whether they paid.
struct AtReader {
    m: adyen_help::Mover,
    account: Uuid,
    readers: Vec<String>,
}

const LOCKER: i64 = 4_000;

async fn owes_a_locker(pool: PgPool) -> (adyen_help::Mover, Uuid) {
    let m = moved(app(pool), files(1), 1).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    let account = m.account(1).await;
    m.done("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Locker", "amount_minor": LOCKER }] })).await;
    (m, account)
}

async fn no_answer_from_the_reader(pool: PgPool) -> AtReader {
    let (m, account) = owes_a_locker(pool).await;
    let mut readers = Vec::new();
    for device in ["V400m-324688179", "V400m-324688180"] {
        let made = m.done("POST", &m.at("terminals"), json!({ "provider_account_id": m.provider, "device": device, "name": device })).await;
        readers.push(format!("/v1/terminals/{}/payments", made["id"].as_str().unwrap()));
    }
    m.fake.books.lock().unwrap().terminal_away = true;
    let ask = json!({ "account_id": account, "amount_minor": LOCKER });
    assert_eq!(m.done("POST", &readers[0], ask).await["state"], "unknown");
    AtReader { m, account, readers }
}

impl AtReader {
    /// The same reader, another one, the card on file, cash and a page.
    async fn takes_nothing_else(&self) {
        let (m, account) = (&self.m, self.account);
        let ask = json!({ "account_id": account, "amount_minor": LOCKER });
        for reader in &self.readers {
            assert_eq!(m.ask("POST", reader, ask.clone()).await.status, StatusCode::CONFLICT);
        }
        for how in ["stored", "cash"] {
            let r = m.ask("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": LOCKER, "how": how })).await;
            assert_eq!(r.status, StatusCode::CONFLICT, "{how}: {}", r.body);
        }
        let link = m.ask("POST", &format!("/v1/billing/accounts/{account}/pay-link"), json!({ "kind": "card" })).await;
        assert_eq!(link.status, StatusCode::CREATED, "{}", link.body);
        let secret = link.body["url"].as_str().unwrap().split_once('#').unwrap().1;
        let page = common::Client::new(&m.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
        assert_eq!((page.status, page.body["state"].as_str()), (StatusCode::OK, Some("on_its_way")));
    }

    /// The run, and then the day of a step of the debt.
    async fn dues_and_a_step(&self) {
        let m = &self.m;
        common::age_bills(&m.pool, m.club, 30).await;
        m.first_run().await;
        sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 3").execute(&m.pool).await.unwrap();
        self.nights(2).await;
    }

    async fn nights(&self, nights: usize) {
        for _ in 0..nights {
            harbor::billing::daily(&crate::common::program(&self.m.app).await).await;
        }
    }

    /// Lets time go by at the reader, and does what Harbor does every few minutes.
    async fn minutes(&self, minutes: i32) {
        for sql in [
            "UPDATE billing.payment SET created_at = created_at - make_interval(mins => $1) WHERE terminal_id IS NOT NULL",
            "UPDATE billing.provider_ask SET created_at = created_at - make_interval(mins => $1), answered_at = answered_at - make_interval(mins => $1)",
        ] {
            sqlx::query(sql).bind(minutes).execute(&self.m.pool).await.unwrap();
        }
        crate::common::program(&self.m.app).await.run(Job::Follow, None).await.unwrap();
    }

    /// How often the reader was asked what became of the payment.
    async fn asked(&self) -> i64 {
        self.m.number("SELECT count(*) FROM billing.provider_ask WHERE what = 'desk_state'").await
    }

    /// The reader answers again, after so many hours, and does not know the payment.
    async fn does_not_know_it(&self, hours: i32) {
        {
            let mut books = self.m.fake.books.lock().unwrap();
            (books.terminal_away, books.terminal_busy) = (false, false);
            books.terminal.clear();
        }
        sqlx::query("UPDATE billing.payment SET created_at = created_at - make_interval(hours => $1) WHERE terminal_id IS NOT NULL")
            .bind(hours)
            .execute(&self.m.pool)
            .await
            .unwrap();
        common::marks_are_old(&self.m.app.files);
        self.nights(2).await;
    }

    async fn at_reader(&self) -> (Uuid, String, Option<String>) {
        let id: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment WHERE terminal_id IS NOT NULL").fetch_one(&self.m.pool).await.unwrap();
        let page = self.m.get(&format!("/v1/payments/{id}")).await;
        (id, page["state"].as_str().unwrap().into(), page["look"].as_str().map(Into::into))
    }

    fn charged(&self) -> i64 {
        self.m.fake.taken().iter().map(|t| t.amount).sum()
    }

    /// Nights in which a run, a step of the debt or a part of a plan would charge, if one could.
    async fn charges_nothing_by_itself(&self) {
        let before = self.charged();
        for _ in 0..3 {
            sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 3").execute(&self.m.pool).await.unwrap();
            self.nights(1).await;
        }
        assert_eq!(self.charged(), before);
        let method: Uuid = sqlx::query_scalar("SELECT id FROM billing.payment_method WHERE ended_at IS NULL").fetch_one(&self.m.pool).await.unwrap();
        for cause in ["run", "retry", "installment"] {
            let why: Option<String> =
                sqlx::query_scalar("SELECT billing.why_not($1, $2, $3)").bind(self.account).bind(method).bind(cause).fetch_one(&self.m.pool).await.unwrap();
            assert_eq!(why.as_deref(), Some("person"), "{cause}");
        }
    }

    /// Somebody allows it on the page Owed, and then all that is owed is charged.
    async fn allowed(&self, payment: Uuid) {
        let held = self.m.get("/v1/billing/failures?held=true").await;
        assert_eq!((held.as_array().unwrap().len(), &held[0]["payment_id"]), (1, &json!(payment)));
        self.m.done("POST", &format!("/v1/billing/failures/{payment}"), json!({ "action": "allow", "reason": "It was never taken" })).await;
        self.nights(3).await;
        assert_eq!((self.charged(), self.owes().await), (LOCKER + PRICE, 0));
    }

    /// What the payer owes, less their credit.
    async fn owes(&self) -> i64 {
        self.m.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE ledger_code IN ('receivable', 'credit')").await
    }

    /// The provider says by its notice that the payment at the reader was taken.
    async fn was_paid(&self, payment: Uuid) {
        let paid = item("AUTHORISATION", "DESK1", "", &payment.to_string(), LOCKER, true, json!({}));
        assert_eq!(self.m.notice(&[paid]).await, StatusCode::OK);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_else_is_taken_while_a_reader_owes_an_answer(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.takes_nothing_else().await;
    r.dues_and_a_step().await;
    {
        let books = r.m.fake.books.lock().unwrap();
        assert_eq!((books.taken.len(), books.pages.len(), books.terminal.len()), (0, 0, 1));
    }

    // The reader is back, and says that they had paid. Then the dues are charged, once.
    r.m.fake.books.lock().unwrap().terminal_away = false;
    r.nights(3).await;
    assert_eq!(r.charged(), PRICE);
    assert_eq!(r.m.fake.books.lock().unwrap().terminal.len(), 1);
    assert_eq!(r.owes().await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_the_reader_forgot_may_have_been_paid(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.dues_and_a_step().await;
    r.does_not_know_it(49).await;
    r.takes_nothing_else().await;
    let (payment, state, look) = r.at_reader().await;
    assert_eq!((state.as_str(), look.is_some(), r.charged()), ("unknown", true, 0), "a person is told, and nothing is charged");
    assert_eq!(r.m.fake.books.lock().unwrap().terminal.len(), 0);

    // The notice comes late. Then the dues are charged, once.
    r.was_paid(payment).await;
    r.nights(3).await;
    assert_eq!((r.at_reader().await.1.as_str(), r.at_reader().await.2), ("paid", None));
    assert_eq!((r.charged(), r.owes().await), (PRICE, 0));
}

/// Nobody presses anything.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn harbor_finds_out_within_minutes_that_somebody_left_the_reader(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.m.first_run().await;
    {
        let mut books = r.m.fake.books.lock().unwrap();
        (books.terminal_away, books.terminal_busy) = (false, true);
    }
    let before = r.asked().await;
    r.minutes(4).await;
    assert_eq!(r.asked().await, before, "nothing is asked while the request may still be on its way");
    r.minutes(2).await;
    assert_eq!((r.asked().await, r.at_reader().await.1.as_str(), r.charged()), (before + 1, "unknown", 0), "they are still there");

    {
        let mut books = r.m.fake.books.lock().unwrap();
        books.terminal_busy = false;
        for said in books.terminal.values_mut() {
            *said = json!({ "Response": { "Result": "Failure", "ErrorCondition": "Cancel" } });
        }
    }
    r.minutes(5).await;
    assert_eq!((r.asked().await, r.at_reader().await.1.as_str()), (before + 2, "declined"));

    // They pay the locker in cash, and the month that had to wait is charged.
    r.m.done("POST", "/v1/payments", json!({ "account_id": r.account, "amount_minor": LOCKER, "how": "cash" })).await;
    for _ in 0..3 {
        r.minutes(5).await;
        r.nights(1).await;
    }
    let taken: Vec<i64> = r.m.fake.taken().iter().map(|t| t.amount).collect();
    assert_eq!((taken, r.owes().await), (vec![PRICE], 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_reader_off_the_network_is_not_asked_all_the_time(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.m.first_run().await;
    let before = r.asked().await;
    for round in 1..=12 {
        r.minutes(5).await;
        // Two at once, as when one round takes longer than usual.
        crate::common::program(&r.m.app).await.run(Job::Follow, None).await.unwrap();
        assert!(r.asked().await <= before + round, "asked more than once in round {round}");
    }
    assert!(r.asked().await >= before + 6, "it is asked again and again");
    assert_eq!((r.at_reader().await.1.as_str(), r.charged()), ("unknown", 0));
    assert_eq!(r.m.fake.books.lock().unwrap().terminal.len(), 1, "no second payment was begun");

    // Less often after hours, and not by this after a day.
    r.minutes(10 * 60).await;
    let later = r.asked().await;
    r.minutes(30).await;
    assert_eq!(r.asked().await, later);
    r.minutes(60).await;
    assert_eq!(r.asked().await, later + 1);
    r.minutes(24 * 60).await;
    assert_eq!(r.asked().await, later + 1);

    // It is back, and says that they had paid.
    r.m.fake.books.lock().unwrap().terminal_away = false;
    r.nights(3).await;
    assert_eq!((r.at_reader().await.1.as_str(), r.charged(), r.owes().await), ("paid", PRICE, 0));
}

/// Harbor asks for the first time after more than two days, and the reader no longer knows.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn after_days_without_harbor_a_person_is_told_what_to_do(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    {
        let mut books = r.m.fake.books.lock().unwrap();
        books.terminal_away = false;
        books.terminal.clear();
    }
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '50 hours'").execute(&r.m.pool).await.unwrap();
    r.nights(1).await;
    let (payment, ..) = r.at_reader().await;
    let listed = r.m.get("/v1/payments?state=look").await;
    assert_eq!((listed["payments"].as_array().unwrap().len(), &listed["payments"][0]["id"]), (1, &json!(payment)), "{listed}");
    let says = listed["payments"][0]["to_do"].as_str().unwrap();
    assert!(says.contains("Look for it at the provider") && says.contains("let go of it if it is not there"), "{says}");

    // It stays listed, and is told once.
    r.dues_and_a_step().await;
    assert_eq!(r.m.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'payment.pending_long'").await, 1);
    assert_eq!((r.charged(), r.owes().await), (0, LOCKER + PRICE));

    // After somebody let go of it, the payer is listed until that is decided too.
    common::marks_are_old(&r.m.app.files);
    let go = json!({ "looked_there": true, "reason": "Not in their list of payments" });
    r.m.done("POST", &format!("/v1/payments/{payment}/let-go"), go).await;
    r.charges_nothing_by_itself().await;
    r.allowed(payment).await;
}

/// The daily work finds it first, then the reader answers this and that. It is one payment that hangs.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn that_a_payment_hangs_is_told_once_whoever_finds_it(pool: PgPool) {
    const TOLD: &str = "SELECT count(*) FROM platform.outbox_event WHERE type = 'payment.pending_long'";
    let r = no_answer_from_the_reader(pool).await;
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '50 hours'").execute(&r.m.pool).await.unwrap();
    let mut said = vec![];
    for (away, busy) in [(true, false), (false, false), (false, true), (false, false), (false, true), (false, false)] {
        {
            let mut books = r.m.fake.books.lock().unwrap();
            (books.terminal_away, books.terminal_busy) = (away, busy);
            books.terminal.clear();
        }
        r.nights(1).await;
        said.push(r.at_reader().await.2.expect("it stays listed"));
        assert_eq!(r.m.number(TOLD).await, 1, "{said:?}");
    }
    assert!(said[0] != said[1] && said[2] == said[0] && said[3] == said[1], "what is said about it changes: {said:?}");
    assert_eq!(r.charged(), 0);
}

/// A reader that was reset or exchanged forgets sooner than one that is only old.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_reader_that_does_not_know_a_payment_ends_nothing(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.dues_and_a_step().await;
    r.does_not_know_it(1).await;
    r.takes_nothing_else().await;
    let (payment, state, look) = r.at_reader().await;
    assert_eq!((state.as_str(), look.is_some(), r.charged()), ("unknown", true, 0), "a person is told, and nothing is charged");

    // Somebody looked at the provider, and need not wait for two days.
    let go = json!({ "looked_there": true, "reason": "Not in their list of payments" });
    assert_eq!(r.m.done("POST", &format!("/v1/payments/{payment}/let-go"), go).await["state"], "missed");
    r.charges_nothing_by_itself().await;
    r.allowed(payment).await;
}

/// The answer of last night is not enough to let go of a payment.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_reader_is_asked_again_when_somebody_lets_go(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.dues_and_a_step().await;
    let kept = r.m.fake.books.lock().unwrap().terminal.clone();
    r.does_not_know_it(1).await;
    let (payment, ..) = r.at_reader().await;
    let path = format!("/v1/payments/{payment}/let-go");
    let go = |silent: bool| json!({ "looked_there": true, "no_answer": silent, "reason": "Not in their list of payments" });
    let readers = |away, busy| {
        let mut books = r.m.fake.books.lock().unwrap();
        (books.terminal_away, books.terminal_busy) = (away, busy);
    };

    readers(true, false);
    let no = r.m.ask("POST", &path, go(false)).await;
    assert!(no.status == StatusCode::UNPROCESSABLE_ENTITY && no.body.to_string().contains("no_answer"), "{}", no.body);
    readers(false, true);
    let no = r.m.ask("POST", &path, go(true)).await;
    assert!(no.status == StatusCode::CONFLICT && no.body.to_string().contains("still at the card reader"), "{}", no.body);
    assert_eq!(r.at_reader().await.1, "unknown");

    // It knows the payment again, and that it was paid.
    readers(false, false);
    r.m.fake.books.lock().unwrap().terminal = kept;
    let no = r.m.ask("POST", &path, go(true)).await;
    assert!(no.status == StatusCode::CONFLICT && no.body.to_string().contains("was paid"), "{}", no.body);
    assert_eq!((r.at_reader().await.1.as_str(), r.charged()), ("paid", 0));
    r.nights(3).await;
    assert_eq!((r.charged(), r.owes().await), (PRICE, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_reader_that_stays_silent_leaves_it_to_a_person(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.dues_and_a_step().await;
    r.does_not_know_it(49).await;
    r.m.fake.books.lock().unwrap().terminal_away = true;
    let (payment, ..) = r.at_reader().await;
    let path = format!("/v1/payments/{payment}/let-go");
    let go = |silent: bool| json!({ "looked_there": true, "no_answer": silent, "reason": "Not in their list of payments" });
    assert_eq!(r.m.ask("POST", &path, go(false)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r.m.done("POST", &path, go(true)).await["state"], "missed");
    assert_eq!(r.m.number("SELECT count(*) FROM platform.audit_log WHERE action = 'payment.let_go' AND after ->> 'reader' = 'no_answer'").await, 1);
    r.charges_nothing_by_itself().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_somebody_found_at_the_provider_waits_for_its_notice(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.dues_and_a_step().await;
    r.does_not_know_it(49).await;
    let (payment, ..) = r.at_reader().await;
    let path = format!("/v1/payments/{payment}");
    let found = |number: Value| json!({ "provider_ref": number, "reason": "In their list of payments" });
    assert_eq!(r.m.ask("POST", &format!("{path}/found"), found(json!(" "))).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let told = r.m.done("POST", &format!("{path}/found"), found(json!("DESK1"))).await;
    assert_eq!((told["state"].as_str(), told["found_ref"].as_str()), (Some("unknown"), Some("DESK1")));

    // It stays listed whatever the reader says, and nothing ends it or is charged.
    let go = json!({ "looked_there": true, "reason": "Not in their list of payments" });
    for _ in 0..3 {
        r.nights(1).await;
        r.takes_nothing_else().await;
        assert!(r.at_reader().await.2.unwrap().contains("DESK1"));
        assert_eq!(r.m.ask("POST", &format!("{path}/looked"), json!({})).await.status, StatusCode::CONFLICT);
        assert_eq!(r.m.ask("POST", &format!("{path}/let-go"), go.clone()).await.status, StatusCode::CONFLICT);
    }
    assert_eq!(r.charged(), 0);

    // It was another one after all. Then it is found again, and the notice comes.
    assert_eq!(r.m.done("POST", &format!("{path}/found"), found(Value::Null)).await["found_ref"], Value::Null);
    r.takes_nothing_else().await;
    r.m.done("POST", &format!("{path}/found"), found(json!("DESK1"))).await;
    r.was_paid(payment).await;
    r.nights(3).await;
    assert_eq!((r.at_reader().await.1.as_str(), r.at_reader().await.2), ("paid", None));
    assert_eq!((r.charged(), r.owes().await), (PRICE, 0));
    let kept = "SELECT count(*) FROM platform.audit_log WHERE action IN ('payment.found_there', 'payment.not_found_there') AND after ->> 'reason' IS NOT NULL";
    assert_eq!(r.m.number(kept).await, 3);
    assert_eq!(r.m.ask("POST", &format!("{path}/found"), found(json!("DESK2"))).await.status, StatusCode::CONFLICT, "nothing waits any more");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_paid_report_is_shown_to_a_person_the_same_day(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    let (payment, ..) = r.at_reader().await;
    let looks = async || r.m.get("/v1/payments?state=look").await["payments"].as_array().unwrap().len();
    for _ in 0..2 {
        r.was_paid(payment).await;
    }
    assert_eq!((r.at_reader().await.1.as_str(), looks().await), ("paid", 0), "the same report twice is one payment");
    let owed = r.owes().await;
    let again = item("AUTHORISATION", "DESK2", "", &payment.to_string(), LOCKER, true, json!({}));
    for _ in 0..2 {
        assert_eq!(r.m.notice(std::slice::from_ref(&again)).await, StatusCode::OK);
    }
    let note = r.at_reader().await.2.expect("a person is told");
    assert_eq!(note.matches("DESK2").count(), 1, "{note}");
    assert_eq!((looks().await, r.owes().await), (1, owed), "it is listed, and counted once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_lets_go_of_a_payment_nobody_answers_for(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.dues_and_a_step().await;
    let (payment, ..) = r.at_reader().await;
    let path = format!("/v1/payments/{payment}/let-go");
    let go = |looked: bool| json!({ "looked_there": looked, "reason": "Not in their list of payments" });
    assert_eq!(r.m.ask("POST", &path, go(true)).await.status, StatusCode::CONFLICT, "Harbor still asks");
    r.does_not_know_it(49).await;
    assert_eq!(r.m.ask("POST", &path, go(false)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let owed = r.owes().await;
    assert_eq!(r.m.done("POST", &path, go(true)).await["state"], "missed");
    assert_eq!(r.m.ask("POST", &path, go(true)).await.status, StatusCode::CONFLICT, "nothing waits any more");
    assert_eq!(r.m.number("SELECT count(*) FROM platform.audit_log WHERE action = 'payment.let_go' AND after ->> 'reason' IS NOT NULL").await, 1);
    r.charges_nothing_by_itself().await;
    assert_eq!((r.charged(), r.owes().await), (0, owed));

    // They were wrong. The money counts, a person is told, and the rest is charged, once.
    r.was_paid(payment).await;
    let (_, state, look) = r.at_reader().await;
    assert_eq!((state.as_str(), look.is_some()), ("paid", true));
    assert_eq!(r.m.get("/v1/billing/failures?held=true").await, json!([]));
    r.nights(3).await;
    assert_eq!((r.charged(), r.owes().await), (PRICE, 0));
}

/// The desk stays open to somebody nothing is charged from by itself.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_was_let_go_of_can_still_pay_at_the_desk(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.dues_and_a_step().await;
    r.does_not_know_it(49).await;
    let (payment, ..) = r.at_reader().await;
    let go = json!({ "looked_there": true, "reason": "Not in their list of payments" });
    r.m.done("POST", &format!("/v1/payments/{payment}/let-go"), go).await;
    let link = r.m.ask("POST", &format!("/v1/billing/accounts/{}/pay-link", r.account), json!({ "kind": "card" })).await;
    assert_eq!(link.status, StatusCode::CREATED, "{}", link.body);
    let part = json!({ "account_id": r.account, "amount_minor": 1_000 });
    assert_eq!(r.m.done("POST", &r.readers[1], part).await["state"], "paid");
    assert_eq!(
        r.m.done("POST", "/v1/payments", json!({ "account_id": r.account, "amount_minor": 1_000, "how": "cash", "again": true })).await["state"],
        "paid"
    );
    assert_eq!(r.owes().await, LOCKER + PRICE - 2_000);
    r.charges_nothing_by_itself().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_reader_that_was_reset_after_it_began_does_not_end_the_payment(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.dues_and_a_step().await;
    {
        let mut books = r.m.fake.books.lock().unwrap();
        (books.terminal_away, books.terminal_busy) = (false, true);
    }
    r.nights(1).await;
    let (payment, state, look) = r.at_reader().await;
    assert_eq!((state.as_str(), look), ("unknown", None), "somebody is still at it");
    let go = json!({ "looked_there": true, "reason": "Not in their list of payments" });
    assert_eq!(r.m.ask("POST", &format!("/v1/payments/{payment}/let-go"), go).await.status, StatusCode::CONFLICT);

    // They pay, and the reader is reset before Harbor asks again.
    r.does_not_know_it(1).await;
    r.takes_nothing_else().await;
    assert_eq!((r.at_reader().await.1.as_str(), r.charged()), ("unknown", 0));
    r.was_paid(payment).await;
    r.nights(3).await;
    assert_eq!((r.at_reader().await.1.as_str(), r.charged(), r.owes().await), ("paid", PRICE, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_taken_in_another_currency_is_never_forgotten(pool: PgPool) {
    let r = no_answer_from_the_reader(pool).await;
    r.dues_and_a_step().await;
    let (payment, ..) = r.at_reader().await;
    let euros = |event: &str| item(event, "DESK1", "", &payment.to_string(), LOCKER, true, json!({ "currency": "EUR" }));
    assert_eq!(r.m.notice(&[euros("AUTHORISATION")]).await, StatusCode::OK);
    let note = r.at_reader().await.2.unwrap();
    assert!(note.contains("EUR"), "{note}");

    r.does_not_know_it(49).await;
    let path = format!("/v1/payments/{payment}");
    let go = |back: bool| json!({ "looked_there": true, "given_back": back, "reason": "Refunded there" });
    assert_eq!(r.m.ask("POST", &format!("{path}/looked"), json!({})).await.status, StatusCode::CONFLICT);
    assert_eq!(r.m.ask("POST", &format!("{path}/let-go"), go(false)).await.status, StatusCode::CONFLICT);
    r.takes_nothing_else().await;
    assert_eq!(r.at_reader().await, (payment, "unknown".into(), Some(note.clone())));
    assert_eq!(r.charged(), 0);

    let gone = r.m.done("POST", &format!("{path}/let-go"), go(true)).await;
    assert_eq!(gone["state"], "missed");
    assert!(gone["decline_text"].as_str().unwrap().starts_with(&note), "{gone}");
    r.charges_nothing_by_itself().await;
    r.allowed(payment).await;
}

/// A charge of the stored card that hangs. It can be let go once `days` have passed, and is not made again by itself.
async fn a_charge_that_hangs(pool: PgPool, state: &str, days: i32, waits_for: &str) {
    let (m, account) = owes_a_locker(pool).await;
    m.fake.books.lock().unwrap().mute = true;
    let asked = m.done("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": LOCKER, "how": "stored" })).await;
    let payment = asked["id"].as_str().unwrap();
    assert_eq!(asked["state"], "unknown");
    sqlx::query("UPDATE billing.payment SET state = $1, provider_ref = CASE WHEN $1 = 'pending' THEN 'SLOW1' END").bind(state).execute(&m.pool).await.unwrap();
    let path = format!("/v1/payments/{payment}/let-go");
    let go = json!({ "looked_there": true, "reason": "Their list says that it failed" });
    let no = m.ask("POST", &path, go.clone()).await;
    assert_eq!(no.status, StatusCode::CONFLICT);
    assert!(no.body.to_string().contains(waits_for), "{}", no.body);

    sqlx::query("UPDATE billing.payment SET created_at = created_at - make_interval(days => $1)").bind(days).execute(&m.pool).await.unwrap();
    harbor::billing::daily(&crate::common::program(&m.app).await).await;
    assert!(m.get(&format!("/v1/payments/{payment}")).await["look"].is_string(), "a person is told");
    sqlx::query("UPDATE billing.payment SET state = $1").bind(state).execute(&m.pool).await.unwrap();
    common::marks_are_old(&m.app.files);
    assert_eq!(m.done("POST", &path, go).await["state"], "missed");

    m.fake.books.lock().unwrap().mute = false;
    common::age_bills(&m.pool, m.club, 30).await;
    for _ in 0..3 {
        harbor::billing::daily(&crate::common::program(&m.app).await).await;
        sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 3").execute(&m.pool).await.unwrap();
    }
    assert_eq!(m.fake.taken().len(), 0, "nothing is charged until somebody allows it");
    m.done("POST", &format!("/v1/billing/failures/{payment}"), json!({ "action": "allow", "reason": "It failed for certain" })).await;
    for _ in 0..3 {
        harbor::billing::daily(&crate::common::program(&m.app).await).await;
        sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 3").execute(&m.pool).await.unwrap();
    }
    assert_eq!(m.fake.taken().iter().map(|t| t.amount).collect::<Vec<_>>(), [LOCKER]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_was_never_answered_can_be_let_go(pool: PgPool) {
    a_charge_that_hangs(pool, "sent", 3, "20 hours").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_the_bank_never_ends_can_be_let_go(pool: PgPool) {
    a_charge_that_hangs(pool, "pending", 11, "ten days").await;
}

/// Two bills are owed. The club has no step that asks for a person, and all of its steps were over
/// before somebody let go of a payment. Then somebody allows charges again.
async fn after_the_last_step(pool: PgPool) -> (adyen_help::Mover, String) {
    let (m, account) = owes_a_locker(pool).await;
    m.done("POST", "/v1/invoices", json!({ "account_id": account, "lines": [{ "description": "Towels", "amount_minor": 500 }] })).await;
    sqlx::query("UPDATE billing.debt_step SET ended_at = now() WHERE action = 'person'").execute(&m.pool).await.unwrap();
    m.fake.books.lock().unwrap().mute = true;
    let asked = m.done("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": LOCKER, "how": "stored" })).await;
    let payment = asked["id"].as_str().unwrap();
    sqlx::query("UPDATE billing.payment SET created_at = created_at - interval '3 days'").execute(&m.pool).await.unwrap();
    common::marks_are_old(&m.app.files);
    m.done("POST", &format!("/v1/payments/{payment}/let-go"), json!({ "looked_there": true, "reason": "Not in their list" })).await;
    m.fake.books.lock().unwrap().mute = false;
    common::age_bills(&m.pool, m.club, 30).await;
    harbor::billing::daily(&crate::common::program(&m.app).await).await;
    let over = "INSERT INTO billing.debt_step_done (case_id, step_id, done_on) SELECT d.id, s.id, d.opened_on FROM billing.debt_case d JOIN billing.debt_step s ON s.club_id = d.club_id WHERE s.ended_at IS NULL ON CONFLICT DO NOTHING";
    assert!(sqlx::query(over).execute(&m.pool).await.unwrap().rows_affected() > 0);
    harbor::billing::daily(&crate::common::program(&m.app).await).await;
    assert_eq!(m.fake.taken().len(), 0, "nothing is charged until somebody allows it");
    assert_eq!(m.get("/v1/billing/debts?filter=person").await["count"], 1);
    (m, format!("/v1/billing/failures/{payment}"))
}

async fn days_go_by(m: &adyen_help::Mover) {
    for _ in 0..4 {
        harbor::billing::daily(&crate::common::program(&m.app).await).await;
        sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - 1").execute(&m.pool).await.unwrap();
        sqlx::query("UPDATE billing.payment SET tried_on = tried_on - 1").execute(&m.pool).await.unwrap();
    }
}

fn allow() -> Value {
    json!({ "action": "allow", "reason": "It failed for certain" })
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_owed_is_charged_once_after_somebody_allows_it(pool: PgPool) {
    let (m, path) = after_the_last_step(pool).await;
    m.done("POST", &path, allow()).await;
    assert_eq!(m.ask("POST", &path, allow()).await.status, StatusCode::CONFLICT);
    let debt = m.get("/v1/billing/debts").await["debts"][0].clone();
    assert_eq!((&debt["needs_person"], debt["next_action"].as_str()), (&json!(false), Some("retry")), "{debt}");
    days_go_by(&m).await;
    assert_eq!(m.fake.taken().iter().map(|t| t.amount).collect::<Vec<_>>(), [LOCKER + 500]);
    assert_eq!(m.get("/v1/billing/debts").await["count"], 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn allowed_twice_while_harbor_charges_is_one_try(pool: PgPool) {
    let (m, path) = after_the_last_step(pool).await;
    let (one, two, ..) = tokio::join!(
        m.ask("POST", &path, allow()),
        m.ask("POST", &path, allow()),
        async { harbor::billing::daily(&crate::common::program(&m.app).await).await },
        async { harbor::billing::daily(&crate::common::program(&m.app).await).await },
        async { harbor::billing::daily(&crate::common::program(&m.app).await).await },
    );
    let mut said = [one.status, two.status];
    said.sort();
    assert_eq!(said, [StatusCode::OK, StatusCode::CONFLICT]);
    days_go_by(&m).await;
    assert_eq!(m.fake.taken().iter().map(|t| t.amount).collect::<Vec<_>>(), [LOCKER + 500]);
    assert_eq!(m.number("SELECT count(*) FROM billing.payment WHERE cause = 'retry'").await, 1);
}

/// Harbor has no try left for them, so somebody has to call.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_cannot_pay_after_somebody_allowed_it_is_on_a_list(pool: PgPool) {
    let (m, path) = after_the_last_step(pool).await;
    for stored in m.fake.books.lock().unwrap().stored.values_mut().flatten() {
        stored["id"] = json!(format!("{}poor", stored["id"].as_str().unwrap()));
    }
    sqlx::query("UPDATE billing.payment_method SET token_ref = token_ref || 'poor'").execute(&m.pool).await.unwrap();
    m.done("POST", &path, allow()).await;
    days_go_by(&m).await;
    assert_eq!(
        (m.fake.taken().len(), m.number("SELECT count(*) FROM billing.payment WHERE cause = 'retry'").await),
        (0, 1),
        "one try, and not one every night"
    );
    assert_eq!(m.get("/v1/billing/debts?filter=person").await["count"], 1);
}

/// The card is stored where this club takes no money. Nothing is asked there, and nowhere else instead.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_in_another_account_of_the_club_is_listed_and_a_new_one_pays(pool: PgPool) {
    let (m, account) = owes_a_locker(pool).await;
    common::age_bills(&m.pool, m.club, 30).await;
    sqlx::query("UPDATE billing.payment_method SET merchant_account = 'TidewaterOther'").execute(&m.pool).await.unwrap();
    for _ in 0..3 {
        days_go_by(&m).await;
    }
    assert_eq!((m.fake.taken().len(), m.number("SELECT count(*) FROM billing.payment WHERE cause = 'retry'").await), (0, 0));
    assert_eq!(m.number("SELECT count(*) FROM billing.provider_ask WHERE what = 'charge'").await, 0);
    let listed = m.get("/v1/billing/debts?filter=person").await["debts"][0].clone();
    assert_eq!(listed["account_id"], json!(account));
    assert!(listed["cannot_charge"].as_str().unwrap().contains("kept in another account of the club"), "{listed}");
    let by_hand = m.ask("POST", "/v1/payments", json!({ "account_id": account, "amount_minor": LOCKER, "how": "stored" })).await;
    assert_eq!((by_hand.status, &by_hand.body["detail"]), (StatusCode::CONFLICT, &listed["cannot_charge"]));

    for stored in m.fake.books.lock().unwrap().stored.values_mut() {
        let mut new = stored[0].clone();
        new["id"] = json!("NEWCARD1");
        stored.push(new);
    }
    sqlx::query("UPDATE billing.payment_method SET ended_at = now(), is_default = false").execute(&m.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, payer_ref, kind, is_default)
         SELECT gen_random_uuid(), account_id, provider, 'NEWCARD1', payer_ref, kind, true FROM billing.payment_method WHERE account_id = $1",
    )
    .bind(account)
    .execute(&m.pool)
    .await
    .unwrap();
    let debt = m.get("/v1/billing/debts").await["debts"][0].clone();
    assert!(debt["cannot_charge"].is_null(), "{debt}");
    days_go_by(&m).await;
    assert_eq!(m.fake.taken().iter().map(|t| (t.token.as_str(), t.amount)).collect::<Vec<_>>(), [("NEWCARD1", LOCKER)]);
    assert_eq!(m.get("/v1/billing/debts").await["count"], 0);
}

/// What payer `n` owes.
async fn owes(m: &adyen_help::Mover, n: usize) -> i64 {
    sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE account_id = $1 AND ledger_code = 'receivable'")
        .bind(m.account(n).await)
        .fetch_one(&m.pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_that_leaves_without_the_name_of_its_payment_is_owed_or_listed_at_once(pool: PgPool) {
    let m = moved(app(pool), files(3), 3).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    m.first_run().await;
    let of = |n: usize| m.fake.taken().into_iter().find(|t| t.payer == format!("SHOP{n}")).unwrap();
    for n in 1..=3 {
        let (t, name) = (of(n), format!("DIS{n}"));
        let won = json!({ "additionalData": { "disputeStatus": "Won" } });
        assert_eq!(m.notice(&[item("CHARGEBACK", &name, &t.psp, &t.reference, PRICE, true, json!({}))]).await, StatusCode::OK);
        assert_eq!(m.notice(&[item("CHARGEBACK_REVERSED", &name, &t.psp, &t.reference, PRICE, true, won)]).await, StatusCode::OK);
        assert_eq!(owes(&m, n).await, 0);
    }
    // A reversal that says only which dispute it is about, after the money left for good.
    let ended = |how: &str| json!({ "additionalData": { "disputeStatus": how } });
    let (t, won, lost) = (of(3), ended("Won"), ended("Lost"));
    assert_eq!(m.notice(&[item("CHARGEBACK", "DIS4", &t.psp, &t.reference, PRICE, true, lost)]).await, StatusCode::OK);
    assert_eq!(owes(&m, 3).await, PRICE);
    for _ in 0..2 {
        assert_eq!(m.notice(&[item("CHARGEBACK_REVERSED", "DIS4", "", "something", PRICE, true, won.clone())]).await, StatusCode::OK);
    }
    assert_eq!(owes(&m, 3).await, 0);
    // By Harbor's own reference, by the first dispute, and by nothing Harbor knows.
    let left = [("DISX", of(1).reference), ("DIS2", "something".into()), ("DISY", "something".into())];
    for (name, reference) in &left {
        for _ in 0..2 {
            assert_eq!(m.notice(&[item("SECOND_CHARGEBACK", name, "", reference, PRICE, true, json!({}))]).await, StatusCode::OK);
        }
    }
    assert_eq!((owes(&m, 1).await, owes(&m, 2).await, owes(&m, 3).await), (PRICE, PRICE, 0));
    let listed = async || -> Vec<String> {
        let all = m.get(&format!("/v1/billing/notices?club_id={}", m.club)).await;
        all.as_array().unwrap().iter().map(|n| format!("{} {}", n["why"].as_str().unwrap(), n["provider_ref"].as_str().unwrap())).collect()
    };
    assert_eq!(listed().await, ["waiting DISY"], "on the list the same day");
    assert_eq!(m.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'notice.needs_a_person'").await, 1);

    // One that does not say how much is not counted, and not lost either.
    let t = of(3);
    assert_eq!(m.notice(&[item("CHARGEBACK", "DISZ", &t.psp, &t.reference, 0, true, json!({}))]).await, StatusCode::OK);
    assert_eq!((owes(&m, 3).await, listed().await.len()), (0, 2));
}

/// A charge the old system made at a moment.
fn there(n: usize, psp: &str, at: chrono::DateTime<chrono::Utc>) -> Value {
    let more = json!({ "eventDate": at.to_rfc3339(), "additionalData": { "shopperReference": format!("SHOP{n}"), "shopperInteraction": "ContAuth" } });
    item("AUTHORISATION", psp, "", "old-system-9", PRICE, true, more)
}

/// Payers who were charged there beside Harbor, and whether Harbor took something as well.
async fn beside(m: &adyen_help::Mover) -> Vec<(String, bool)> {
    let all = m.get(&format!("/v1/billing/paid-there?club_id={}", m.club)).await;
    let mut out: Vec<(String, bool)> =
        all.as_array().unwrap().iter().map(|p| (p["payer"].as_str().unwrap().into(), !p["harbor_payment_id"].is_null())).collect();
    out.sort();
    out
}

async fn payers_here(m: &adyen_help::Mover) -> Vec<String> {
    let mut out: Vec<String> = m.fake.taken().into_iter().map(|t| t.payer).collect();
    out.sort();
    out
}

async fn another_run(m: &adyen_help::Mover) {
    let run = m.looked().await;
    assert_eq!(m.act(&m.desk, run, json!({ "action": "start" })).await.status, StatusCode::OK);
    m.bill(run).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_paid_the_old_system_first_is_held_back_and_listed(pool: PgPool) {
    let m = moved(app(pool), files(4), 4).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    // It ran after its last files and before Harbor began to charge.
    let files: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT max(taken_at) FROM platform.import_batch").fetch_one(&m.pool).await.unwrap();
    let early = files + chrono::Duration::milliseconds(1);
    // Long before the files, which have it.
    let known = early - chrono::Duration::days(20);
    for _ in 0..2 {
        assert_eq!(m.notice(&[there(1, "NEW1", early), there(2, "NEW2", chrono::Utc::now()), there(3, "NEW3", known)]).await, StatusCode::OK);
    }
    let held = [("Ada1 Moss".to_string(), false), ("Ada2 Moss".to_string(), false)];
    assert_eq!(beside(&m).await, held, "before any run");
    assert_eq!(m.number("SELECT count(*) FROM platform.outbox_event WHERE type = 'old_payment.needs_a_person'").await, 2);

    let run = m.first_run().await;
    harbor::billing::daily(&crate::common::program(&m.app).await).await;
    assert_eq!(payers_here(&m).await, ["SHOP3", "SHOP4"]);
    let why: Vec<String> = sqlx::query_scalar("SELECT state || ': ' || note FROM billing.run_item WHERE run_id = $1 AND state NOT IN ('paid', 'charging')")
        .bind(run)
        .fetch_all(&m.pool)
        .await
        .unwrap();
    assert_eq!(why, [format!("held: {}", payments::PAID_THERE), format!("held: {}", payments::PAID_THERE)]);
    another_run(&m).await;
    assert_eq!(m.fake.taken().len(), 2, "also in the next run");

    // One of them had paid their dues there. The other had bought something.
    let (first, last) = month();
    let all = m.get("/v1/billing/paid-there").await;
    for (n, days) in [(1, true), (2, false)] {
        let p = all.as_array().unwrap().iter().find(|p| p["payer"] == format!("Ada{n} Moss")).unwrap();
        let membership: Uuid =
            sqlx::query_scalar("SELECT id FROM memberships.membership WHERE account_id = $1").bind(m.account(n).await).fetch_one(&m.pool).await.unwrap();
        let days = if days { json!([{ "membership_id": membership, "from": first, "to": last }]) } else { json!([]) };
        let path = format!("/v1/old-payments/{}/what-for", p["id"].as_str().unwrap());
        let body = json!({ "days": days, "reason": "Asked the old system" });
        m.done("POST", &path, body.clone()).await;
        assert_eq!(m.ask("POST", &path, body).await.status, StatusCode::CONFLICT, "said once");
    }
    assert!(beside(&m).await.is_empty());
    another_run(&m).await;
    assert_eq!(payers_here(&m).await, ["SHOP2", "SHOP3", "SHOP4"], "nobody paid twice and nobody was missed");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_fits_two_clubs_holds_both_until_a_person_says_whose_it_was(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    // The same person pays at another club, with a card of its own and one name at the provider.
    let far = billing_help::club(m.app.clone(), "b", &["good"]).await;
    for sql in [
        "UPDATE billing.provider_account SET state = 'off' WHERE club_id = $1",
        "INSERT INTO platform.run_by (id, club_id, area, runner, charge_from) VALUES (gen_random_uuid(), $1, 'payments', 'here', now() - interval '1 hour')",
        "UPDATE billing.payment_method SET provider = 'adyen', payer_ref = 'SHOP1' WHERE account_id IN (SELECT id FROM billing.account WHERE club_id = $1)",
    ] {
        sqlx::query(sql).bind(far.club).execute(&m.pool).await.unwrap();
    }
    m.fake.switch_on(&m.pool, far.club, ACCOUNT, &["card"]).await;
    m.fake.holds(ACCOUNT, "SHOP1", "tok_good_b0", "2002");
    let near = m.account(1).await;
    for _ in 0..2 {
        assert_eq!(m.notice(&[there(1, "NEW1", chrono::Utc::now())]).await, StatusCode::OK);
    }

    let all = m.get("/v1/billing/paid-there").await;
    let [paid] = all.as_array().unwrap().as_slice() else { panic!("{} on the list", all.as_array().unwrap().len()) };
    let mut fits: Vec<&str> = paid["fits"].as_array().unwrap().iter().map(|f| f["account_id"].as_str().unwrap()).collect();
    fits.sort_unstable();
    let mut both = [near.to_string(), far.accounts[0].to_string()];
    both.sort();
    assert!(fits == both && paid["account_id"].is_null() && paid["fits_elsewhere"] == false, "one entry for both");
    assert_eq!(m.get("/v1/billing/notices").await, json!([]), "and not on another list as well");
    let events = "SELECT count(*) FROM platform.outbox_event WHERE type = 'old_payment.needs_a_person'";
    assert_eq!(m.number(events).await, 1);

    // Neither club charges.
    m.first_run().await;
    // Until the other club has billed somebody, each of its runs begins with a small group, which is everybody there.
    let far_bills = async || {
        let run = far.looked(false).await;
        for sql in ["UPDATE billing.run_item SET first = true WHERE run_id = $1", "UPDATE billing.run SET first_only = true, approved_by = '{}' WHERE id = $1"]
        {
            sqlx::query(sql).bind(run).execute(&m.pool).await.unwrap();
        }
        far.say_start(run).await;
        m.bill(run).await;
    };
    far_bills().await;
    harbor::billing::daily(&crate::common::program(&m.app).await).await;
    assert_eq!(payers_here(&m).await, ["SHOP2"]);

    // Whoever works at one club is not told at which other one somebody is a member.
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Books', '{billing.read,billing.write}')").execute(&m.pool).await.unwrap();
    let books = Browser::staff(&m.app, "bo@example.com", &[("Books", Some(vec![far.club]))]).await;
    let seen = books.get("/v1/billing/paid-there").await.body;
    assert!(seen[0]["fits"].as_array().unwrap().len() == 1 && seen[0]["fits_elsewhere"] == true, "one that they see, and that there is more");
    let hidden = [m.club.to_string(), near.to_string()];
    assert!(!hidden.iter().any(|h| seen.to_string().contains(h)), "the other club shows");
    let path = format!("/v1/old-payments/{}/what-for", paid["id"].as_str().unwrap());
    let theirs = books.post(&path, json!({ "days": [], "account_id": near, "reason": "Not ours" })).await;
    assert_eq!(theirs.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!hidden.iter().any(|h| theirs.body.to_string().contains(h)), "the answer names it");

    // Somebody has to say whose it was. The days of a membership say it too.
    assert_eq!(m.ask("POST", &path, json!({ "days": [], "reason": "Asked" })).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let (first, last) = month();
    let membership: Uuid = sqlx::query_scalar("SELECT id FROM memberships.membership WHERE account_id = $1").bind(near).fetch_one(&m.pool).await.unwrap();
    let body = json!({ "days": [{ "membership_id": membership, "from": first, "to": last }], "reason": "Asked the old system" });
    m.done("POST", &path, body.clone()).await;
    assert_eq!(m.ask("POST", &path, body).await.status, StatusCode::CONFLICT, "said once");
    let whose: Option<Uuid> = sqlx::query_scalar("SELECT account_id FROM billing.old_payment WHERE payment_ref = 'NEW1'").fetch_one(&m.pool).await.unwrap();
    assert!(whose == Some(near), "it belongs to the payer who was named");
    assert_eq!(m.get("/v1/billing/paid-there").await, json!([]));

    another_run(&m).await;
    far_bills().await;
    assert_eq!(payers_here(&m).await, ["SHOP1", "SHOP2"]);
    assert_eq!(far.number("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state = 'paid'").await, 1, "the other club took its own month");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_paid_both_systems_is_listed_the_same_day(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    m.first_run().await;
    assert!(beside(&m).await.is_empty());
    assert_eq!(m.notice(&[there(1, "NEW1", chrono::Utc::now()), there(2, "NEW2", chrono::Utc::now())]).await, StatusCode::OK);
    assert_eq!(beside(&m).await, [("Ada1 Moss".to_string(), true), ("Ada2 Moss".to_string(), true)]);

    // Harbor billed these days, so they cannot count for both. One of the two has to go back.
    let all = m.get("/v1/billing/paid-there").await;
    let old = |n: usize| all.as_array().unwrap().iter().find(|p| p["payer"] == format!("Ada{n} Moss")).unwrap()["id"].as_str().unwrap().to_string();
    let (first, last) = month();
    let membership: Uuid =
        sqlx::query_scalar("SELECT id FROM memberships.membership WHERE account_id = $1").bind(m.account(1).await).fetch_one(&m.pool).await.unwrap();
    let days = json!({ "days": [{ "membership_id": membership, "from": first, "to": last }], "reason": "Paid there" });
    assert_eq!(m.ask("POST", &format!("/v1/old-payments/{}/what-for", old(1)), days).await.status, StatusCode::CONFLICT);
    // Given back through Harbor, or in the old system.
    let payment = m.done("POST", &format!("/v1/old-payments/{}/take-on", old(1)), json!({})).await["payment_id"].as_str().unwrap().to_string();
    let refund = json!({ "amount_minor": PRICE, "reason": "Paid twice", "owes_less": true });
    assert_eq!(m.ask("POST", &format!("/v1/payments/{payment}/refunds"), refund).await.status, StatusCode::CREATED);
    assert_eq!(beside(&m).await, [("Ada2 Moss".to_string(), true)]);
    assert_eq!(m.notice(&[item("REFUND", "REF8", "NEW2", "old-system-9", PRICE, true, json!({}))]).await, StatusCode::OK);
    assert!(beside(&m).await.is_empty());
    assert_eq!((owes(&m, 1).await, owes(&m, 2).await), (0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_charges_nobody_who_was_charged_there_meanwhile(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    assert_eq!(m.notice(&[there(1, "NEW1", chrono::Utc::now())]).await, StatusCode::OK);
    assert_eq!(sqlx::query(REFUSED).execute(&m.pool).await.unwrap().rows_affected(), 0);
    let why = "SELECT billing.why_not(account_id, id, 'run') FROM billing.payment_method";
    assert_eq!(sqlx::query_scalar::<_, Option<String>>(why).fetch_one(&m.pool).await.unwrap().as_deref(), Some("there"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn before_the_switch_harbor_says_what_the_notices_leave_out(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    sqlx::query("DELETE FROM billing.provider_notice").execute(&m.pool).await.unwrap();
    let told = async || m.get(&m.at("moving/ready")).await["notices"].clone();
    assert_eq!(told().await, json!({ "heard": 0, "no_payer": 0, "no_how": 0, "still": false }));
    let without = |psp: &str, more: Value| item("AUTHORISATION", psp, "", "old-system-9", PRICE, true, json!({ "additionalData": more }));
    let notices = [
        without("HEARD1", json!({})),
        without("HEARD2", json!({ "shopperReference": "SHOP1" })),
        // A sale at the desk of somebody who is not known says nothing about dues.
        without("HEARD3", json!({ "shopperInteraction": "POS" })),
    ];
    for n in &notices {
        for _ in 0..2 {
            assert_eq!(m.notice(std::slice::from_ref(n)).await, StatusCode::OK);
        }
    }
    assert_eq!(told().await, json!({ "heard": 2, "no_payer": 1, "no_how": 1, "still": true }));
    assert_eq!(m.notice(&[there(1, "HEARD4", chrono::Utc::now())]).await, StatusCode::OK);
    assert_eq!(told().await, json!({ "heard": 3, "no_payer": 1, "no_how": 1, "still": false }));
}

async fn unseen(m: &adyen_help::Mover) -> Option<String> {
    ready::unseen_open(&mut m.pool.acquire().await.unwrap(), m.club, false, None).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn payments_do_not_move_while_the_old_system_could_charge_unseen(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    assert_eq!(unseen(&m).await, None);
    let old = |psp: &str, more: Value| item("AUTHORISATION", psp, "", "old-system-9", PRICE, true, json!({ "additionalData": more }));
    let waits = |others: &[&str]| ["old_charges_unseen"].iter().chain(others).map(|p| (p.to_string(), 1, 0)).collect::<Vec<_>>();
    // The confirmation has to refuse this by itself, whatever was asked in the steps before it.
    let refused = "Harbor cannot charge these members yet. One thing about their payments is still to be looked at.";

    // Nothing heard, then one that does not say who paid, then one that does not say how.
    sqlx::query("DELETE FROM billing.provider_notice").execute(&m.pool).await.unwrap();
    assert!(unseen(&m).await.unwrap().starts_with("No notice about a payment of the old system came from Adyen"));
    let no = m.take_over().await;
    assert_eq!((m.blockers().await, no.status, no.body["detail"].as_str()), (waits(&[]), StatusCode::CONFLICT, Some(refused)), "{}", no.body);
    // Once one of them paid there this month, Harbor would charge the other one too many.
    for (psp, more, says, others) in [
        ("HEARD1", json!({}), "does not say who paid", &[][..]),
        ("HEARD2", json!({ "shopperReference": "SHOP1" }), "does not say how somebody paid", &["one_too_many"][..]),
    ] {
        assert_eq!(m.notice(&[old(psp, more)]).await, StatusCode::OK);
        assert!(unseen(&m).await.unwrap().contains(says));
        assert_eq!((m.blockers().await, m.take_over().await.status), (waits(others), StatusCode::CONFLICT));
    }
    assert_eq!(m.chargeable().await, [""; 0]);

    // The settings at the provider are turned on, and the other one paid as well.
    assert_eq!(m.notice(&[there(2, "HEARD3", chrono::Utc::now())]).await, StatusCode::OK);
    assert_eq!((unseen(&m).await, m.blockers().await), (None, vec![]));
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    assert_eq!(m.get("/v1/billing/unseen").await, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_lets_it_move_unseen_is_named_until_it_is_settled(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    m.proved().await;
    sqlx::query("DELETE FROM billing.provider_notice").execute(&m.pool).await.unwrap();
    let accept = json!({ "note": "I compare the payouts", "accept": [{ "problem": "old_charges_unseen" }] });
    let taken = m.done("POST", &m.at("moving/exceptions"), accept).await;
    let path = format!("/v1/switch-exceptions/{}", taken[0]["id"].as_str().unwrap());
    let settle = json!({ "reason": "It is turned off for good" });
    assert_eq!(m.ask("POST", &format!("{path}/settle"), settle.clone()).await.status, StatusCode::CONFLICT, "nobody is charged here yet");
    assert_eq!(unseen(&m).await, None);
    assert_eq!(m.take_over().await.status, StatusCode::OK);

    let list = m.get(&format!("/v1/billing/unseen?club_id={}", m.club)).await;
    assert_eq!(
        (list.as_array().unwrap().len(), list[0]["note"].as_str(), list[0]["accepted_by"].is_string()),
        (1, Some("I compare the payouts"), true),
        "{list}"
    );
    assert!(
        list[0]["said"]
            .as_str()
            .unwrap()
            .ends_with("Harbor will not notice when the old system charges somebody too. Compare the payouts of both every day for the first month.")
    );
    assert_eq!(m.ask("DELETE", &path, json!({})).await.status, StatusCode::CONFLICT, "it moved because of this");
    assert_eq!(m.done("POST", &format!("{path}/settle"), settle.clone()).await, settle);
    assert_eq!(m.get("/v1/billing/unseen").await, json!([]));
    assert_eq!(m.ask("POST", &format!("{path}/settle"), settle).await.status, StatusCode::CONFLICT);
    assert_eq!(m.number("SELECT count(*) FROM platform.audit_log WHERE action IN ('switch_exception.accepted', 'switch_exception.settled')").await, 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn turning_the_settings_on_after_the_switch_settles_it(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    m.proved().await;
    sqlx::query("DELETE FROM billing.provider_notice").execute(&m.pool).await.unwrap();
    m.done("POST", &m.at("moving/exceptions"), json!({ "note": "I compare the payouts", "accept": [{ "problem": "old_charges_unseen" }] })).await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    assert_eq!(m.notice(&[there(1, "NEW1", chrono::Utc::now())]).await, StatusCode::OK);
    assert_eq!(m.get("/v1/billing/unseen").await, json!([]));
    assert_eq!(beside(&m).await, [("Ada1 Moss".to_string(), false)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_delivery_touches_how_somebody_pays_whom_harbor_charges(pool: PgPool) {
    let m = moved(app(pool), files(2), 2).await;
    let with = |from: &str, to: &str| {
        let mut all = files(2);
        let methods = &mut all.iter_mut().find(|f| f.0 == "payment_methods").unwrap().1;
        assert!(methods.contains(from));
        *methods = methods.replace(from, to);
        all
    };
    let ways = async || m.texts("SELECT to_jsonb(p)::text FROM billing.payment_method p ORDER BY id").await;
    // While the old system charges, a delivery changes what is stored.
    let before = ways().await;
    let done = bring(&m.app, &with("TOK1,SHOP1", "TOK8,SHOP1")).await;
    assert_eq!(done.counts.iter().find(|c| c.file == "payment_methods").map(|c| (c.updated, c.held)), Some((1, 0)));
    assert_ne!(ways().await, before);
    bring(&m.app, &files(2)).await;
    m.proved().await;
    assert_eq!(m.take_over().await.status, StatusCode::OK);

    let before = ways().await;
    let first = format!("T1,P1,C1,adyen,TOK1,SHOP1,card,Visa ending 1001,1001,true,{ACCOUNT}\n");
    let changed = with("TOK1,SHOP1,card,Visa ending 1001,1001", "TOK9,SHOP1,card,Visa ending 9009,9009");
    let ended = {
        let mut all = with(&first, &first.replace('\n', ",2020-01-01\n"));
        let methods = &mut all.iter_mut().find(|f| f.0 == "payment_methods").unwrap().1;
        *methods =
            methods.replace("merchant_account\n", "merchant_account,ended_on\n").replace(&format!("1002,true,{ACCOUNT}\n"), &format!("1002,true,{ACCOUNT},\n"));
        all
    };
    let added = with(&first, &format!("{}T9,P1,C1,adyen,TOK9,SHOP1,card,Visa ending 9009,9009,true,{ACCOUNT}\n", first.replace(",true,", ",false,")));
    let gone = with(&first, "");
    for (name, all, held) in [("changed", changed, 1), ("ended", ended, 1), ("added", added, 2), ("gone", gone, 0)] {
        // Not even when whoever loads it asks to replace what is in Harbor.
        for overwrite in [false, true] {
            let done = run_folder(&m.app, &into_folder(&all), "old", overwrite, &actor()).await.unwrap();
            assert_eq!(done.state, "done", "{name}: {:?}", done.failure);
            let count = done.counts.iter().find(|c| c.file == "payment_methods").unwrap();
            assert_eq!((count.created, count.updated, count.held), (0, 0, held), "{name}");
            assert_eq!(ways().await, before, "{name}");
        }
    }
    let waits = "SELECT source_key FROM platform.incoming_change WHERE file = 'payment_methods' AND settled_at IS NULL ORDER BY 1";
    assert_eq!(m.texts(waits).await, ["T1", "T1", "T1", "T9"], "each waits for a person once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_provider_that_never_tells_of_the_old_system_stops_the_switch_too(pool: PgPool) {
    let m = moved(app(pool), files(1), 1).await;
    sqlx::query("UPDATE billing.payment_method SET provider = 'stripe'").execute(&m.pool).await.unwrap();
    assert_eq!(unseen(&m).await, None, "nobody pays through an account that is not used");
    sqlx::query("UPDATE billing.provider_account SET provider = 'stripe'").execute(&m.pool).await.unwrap();
    assert!(unseen(&m).await.unwrap().starts_with("Harbor does not see at Stripe whom another system charges."));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_taken_on_for_one_group_is_asked_again_for_the_next_and_for_the_club(pool: PgPool) {
    let m = moved(app(pool), files(5), 5).await;
    m.proved().await;
    sqlx::query("DELETE FROM billing.provider_notice").execute(&m.pool).await.unwrap();
    let open = async |what: &'static str, turn: Option<Uuid>| -> bool {
        ready::unseen_open(&mut m.pool.acquire().await.unwrap(), m.club, what == "people", turn).await.unwrap().is_some()
    };
    let person = async |key: &'static str| -> Uuid {
        sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE file = 'people' AND source_key = $1").bind(key).fetch_one(&m.pool).await.unwrap()
    };
    let accept = |more: Value| {
        let mut body = json!({ "note": "I compare the payouts", "accept": [{ "problem": "old_charges_unseen" }] });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    let turn_of = |path: &str| path.rsplit('/').next().unwrap().parse::<Uuid>().unwrap();

    // Taken on before there is a turn: it counts for the next one, and for no other.
    m.done("POST", &m.at("moving/exceptions"), accept(json!({ "covers": "people" }))).await;
    assert_eq!((open("people", None).await, open("club", None).await), (false, true));
    let first = m.turn(json!({ "what": "people", "who": { "people": [person("P1").await] } })).await;
    assert_eq!((open("people", Some(turn_of(&first))).await, open("people", None).await, open("club", None).await), (false, true, true));
    assert_eq!(m.confirm(&first).await.status, StatusCode::OK);
    assert_eq!(m.chargeable().await, ["P1 at C1"]);

    // The second group is another decision.
    let second = m.turn(json!({ "what": "people", "who": { "people": [person("P2").await, person("P3").await] } })).await;
    assert_eq!((open("people", Some(turn_of(&second))).await, m.confirm(&second).await.status), (true, StatusCode::CONFLICT));
    m.done("POST", &m.at("moving/exceptions"), accept(json!({ "turn": turn_of(&second) }))).await;
    assert_eq!((open("people", Some(turn_of(&second))).await, open("people", None).await), (false, true));
    assert_eq!(m.confirm(&second).await.status, StatusCode::OK);
    assert_eq!(m.chargeable().await, ["P1 at C1", "P2 at C1", "P3 at C1"]);

    // And so is the rest of the club.
    assert_eq!((m.blockers().await, m.take_over().await.status), (vec![("old_charges_unseen".into(), 1, 0)], StatusCode::CONFLICT));
    m.done("POST", &m.at("moving/exceptions"), accept(json!({}))).await;
    assert!(!open("club", None).await);
    assert_eq!(m.take_over().await.status, StatusCode::OK);
    assert_eq!(m.chargeable().await.len(), 5);

    // Each is listed with its size, and settled by itself.
    let listed = async || m.get("/v1/billing/unseen").await.as_array().unwrap().clone();
    let of = |u: &Value| (u["covers"].as_str().unwrap().to_string(), u["size"].as_i64(), u["group"].is_string());
    let all = listed().await;
    assert_eq!(all.iter().map(of).collect::<Vec<_>>(), [("people".into(), Some(1), true), ("people".into(), Some(2), true), ("club".into(), Some(5), false)]);
    let path = format!("/v1/switch-exceptions/{}", all[0]["id"].as_str().unwrap());
    assert_eq!(m.ask("DELETE", &path, json!({})).await.status, StatusCode::CONFLICT);
    m.done("POST", &format!("{path}/settle"), json!({ "reason": "Asked them" })).await;
    assert_eq!(listed().await.len(), 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_part_of_a_bill_is_not_taken_twice_at_a_reader(pool: PgPool) {
    let (m, account) = owes_a_locker(pool).await;
    let bill = m.texts("SELECT id::text FROM billing.invoice ORDER BY id DESC LIMIT 1").await.remove(0);
    let made = m.done("POST", &m.at("terminals"), json!({ "provider_account_id": m.provider, "device": "V400m-324688179", "name": "Desk" })).await;
    let reader = format!("/v1/terminals/{}/payments", made["id"].as_str().unwrap());
    let ask = |again: bool| json!({ "account_id": account, "amount_minor": 1_000, "invoice_id": bill, "again": again });
    assert_eq!(m.done("POST", &reader, ask(false)).await["state"], "paid");
    let told = m.ask("POST", &reader, ask(false)).await;
    assert_eq!((told.status, told.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("again")), "{}", told.body);
    assert_eq!(m.fake.books.lock().unwrap().terminal.len(), 1);
    assert_eq!(m.done("POST", &reader, ask(true)).await["state"], "paid");
    assert_eq!(m.fake.books.lock().unwrap().terminal.len(), 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_reader_that_took_the_money_is_believed_once_it_can_be_written_down(pool: PgPool) {
    let (m, account) = owes_a_locker(pool).await;
    let made = m.done("POST", &m.at("terminals"), json!({ "provider_account_id": m.provider, "device": "V400m-324688179", "name": "Desk" })).await;
    let reader = format!("/v1/terminals/{}/payments", made["id"].as_str().unwrap());
    sqlx::raw_sql(
        "CREATE FUNCTION public.cannot() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'not now'; END $$;
         CREATE TRIGGER cannot BEFORE UPDATE ON billing.payment FOR EACH ROW EXECUTE FUNCTION public.cannot()",
    )
    .execute(&m.pool)
    .await
    .unwrap();
    let ask = json!({ "account_id": account, "amount_minor": LOCKER });
    let said = m.ask("POST", &reader, ask.clone()).await;
    assert_eq!((said.status, said.body["state"].as_str()), (StatusCode::CREATED, Some("sent")), "{}", said.body);
    assert_eq!(m.ask("POST", &reader, ask).await.status, StatusCode::CONFLICT);
    sqlx::raw_sql("DROP TRIGGER cannot ON billing.payment").execute(&m.pool).await.unwrap();
    for _ in 0..2 {
        payments::loose_ends(&crate::common::program(&m.app).await, m.club, None).await.unwrap();
    }
    assert_eq!(m.texts("SELECT state FROM billing.payment WHERE terminal_id IS NOT NULL").await, ["paid"]);
    assert_eq!(m.number("SELECT count(*) FROM billing.payment WHERE terminal_id IS NOT NULL").await, 1);
    let owed = m.number("SELECT coalesce(sum(open_minor), 0)::bigint FROM billing.invoice_standing").await;
    let books = m.fake.books.lock().unwrap();
    assert_eq!((books.terminal.len(), books.taken.len(), owed), (1, 0, 0), "the reader took it once");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn stopping_a_payment_is_never_called_nothing(pool: PgPool) {
    let at = no_answer_from_the_reader(pool).await;
    let (payment, ..) = at.at_reader().await;
    away_after_the_answer(&at.m.pool, "payment").await;
    let said = at.m.ask("POST", &format!("/v1/payments/{payment}/cancel"), json!({})).await;
    back_again(&at.m.pool, "payment").await;
    assert_eq!((said.status, said.body["state"].as_str()), (StatusCode::OK, Some("unknown")), "{}", said.body);
    assert_eq!(at.m.fake.books.lock().unwrap().cancels.len(), 1);
    at.takes_nothing_else().await;
}

/// A club where nobody has said who charges, and that has nothing to charge by itself. Its one member left and owes for a locker.
/// Then the first cards of another system arrive.
struct FirstCards {
    m: adyen_help::Mover,
    queue: App,
    desk: common::Client,
    pay: Value,
}

impl FirstCards {
    async fn new(pool: PgPool) -> Self {
        let m = moved(app(pool), files(1), 1).await;
        let left = "UPDATE memberships.membership SET state = 'ended', ends_on = billing.today(club_id) - 1 WHERE club_id = $1";
        for sql in ["DELETE FROM platform.run_by WHERE club_id = $1", left] {
            sqlx::query(sql).bind(m.club).execute(&m.pool).await.unwrap();
        }
        let queue = App { work: Work::Queue, ..m.app.clone() };
        let desk = common::with_person(&queue, billing_help::EVERYTHING).await;
        let payer: Uuid = sqlx::query_scalar("SELECT account_id FROM billing.payment_method").fetch_one(&m.pool).await.unwrap();
        let bill = json!({ "account_id": payer, "lines": [{ "description": "Locker", "amount_minor": 5_000 }] });
        assert_eq!(billing_help::send(&desk, "POST", "/v1/invoices", bill, None).await.status, StatusCode::CREATED);
        let pay = json!({ "account_id": payer, "amount_minor": 5_000, "how": "stored" });
        Self { m, queue, desk, pay }
    }

    async fn is_asked_for(&self) -> String {
        let made = billing_help::send(&self.desk, "POST", "/v1/payments", self.pay.clone(), None).await;
        assert_eq!((made.status, made.body["state"].as_str()), (StatusCode::CREATED, Some("sent")), "{}", made.body);
        self.queue.files.list("payments/asks").await.unwrap().remove(0)
    }

    async fn cards_arrive(&self) {
        assert_eq!(bring(&self.queue, &files(2)).await.state, "done");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_waits_is_not_sent_once_cards_of_another_system_arrive(pool: PgPool) {
    let c = FirstCards::new(pool).await;
    let key = c.is_asked_for().await;
    c.cards_arrive().await;
    payments::tell(&c.queue.files, &HashMap::new(), &key).await.unwrap();
    assert!(c.m.fake.taken().is_empty());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_is_not_repeated_once_cards_of_another_system_arrive(pool: PgPool) {
    let c = FirstCards::new(pool).await;
    let key = c.is_asked_for().await;
    let wait = Arc::new((Notify::new(), Notify::new()));
    c.m.fake.books.lock().unwrap().wait = Some(wait.clone());
    let files = c.queue.files.clone();
    let asking = tokio::spawn(async move { payments::tell(&files, &HashMap::new(), &key).await.unwrap() });
    wait.0.notified().await;
    c.cards_arrive().await;
    c.m.fake.books.lock().unwrap().mute = true;
    wait.1.notify_one();
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    c.m.fake.books.lock().unwrap().mute = false;
    asking.await.unwrap();
    assert!(c.m.fake.taken().is_empty());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_asked_for_after_cards_of_another_system_arrived(pool: PgPool) {
    let c = FirstCards::new(pool).await;
    c.cards_arrive().await;
    let made = billing_help::send(&c.desk, "POST", "/v1/payments", c.pay.clone(), None).await;
    assert!(!made.status.is_success(), "{}", made.body);
    assert!(c.queue.files.list("payments/asks").await.unwrap().is_empty());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_that_harbor_charges_goes_on_when_cards_of_another_system_arrive(pool: PgPool) {
    let c = FirstCards::new(pool).await;
    sqlx::query("UPDATE memberships.membership SET state = 'active', ends_on = NULL WHERE club_id = $1").bind(c.m.club).execute(&c.m.pool).await.unwrap();
    let key = c.is_asked_for().await;
    c.cards_arrive().await;
    for _ in 0..2 {
        payments::tell(&c.queue.files, &HashMap::new(), &key).await.unwrap();
    }
    assert_eq!(c.m.fake.taken().len(), 1);
}
