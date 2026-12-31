//! Who owes is one number wherever it is shown, and a payment is late only by what the provider usually needs.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, club, send, world};
use chrono::{Days, NaiveDate};
use common::app;
use harbor::billing::provider::{About, Payout, PayoutLine};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

fn today() -> NaiveDate {
    harbor::billing::settings::today("America/New_York")
}

async fn bill(w: &World, account: Uuid, amount_minor: i64, due_on: NaiveDate) {
    let lines = json!([{ "description": "Lockers", "amount_minor": amount_minor }]);
    w.done("POST", "/v1/invoices", json!({ "account_id": account, "due_on": due_on, "lines": lines })).await;
}

async fn account(w: &World, whose: Value) -> Uuid {
    let mut body = whose;
    body["club_id"] = json!(w.club);
    w.done("POST", "/v1/billing/accounts", body).await["id"].as_str().unwrap().parse().unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_owes_is_one_number_everywhere(pool: PgPool) {
    let app = app(pool);
    let here = world(app.clone(), &["good", "declined", "pending", "", "good", "good", "good"]).await;
    let there = club(app.clone(), "b", &["declined", "good"]).await;
    here.billed().await;
    there.billed().await;

    // One bill is not due yet, one is due today, and one person has more credit than a bill comes to.
    bill(&here, here.accounts[0], 2_000, today() + Days::new(20)).await;
    for (n, credit) in [(4, 5_000), (5, 1_000)] {
        here.done("POST", &format!("/v1/billing/accounts/{}/credit", here.accounts[n]), json!({ "amount_minor": credit, "reason": "Sorry" })).await;
        bill(&here, here.accounts[n], 3_000, today()).await;
    }
    assert_eq!((here.owes(4).await, here.credit(4).await, here.owes(5).await), (0, 2_000, 2_000));
    // Somebody owes at both clubs, and a company owes too.
    let person: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(here.accounts[1]).fetch_one(&app.pool).await.unwrap();
    let company: Uuid = sqlx::query_scalar("INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), 'Quayside Books') RETURNING id")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    let second = account(&there, json!({ "person_id": person })).await;
    bill(&there, second, 1_500, today()).await;
    let books = account(&here, json!({ "company_id": company })).await;
    let r = send(&here.desk, "PATCH", &format!("/v1/billing/accounts/{books}"), json!({ "collect": "invoice" }), Some(1)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    bill(&here, books, 4_000, today() + Days::new(24)).await;

    let clubs = here.get("/v1/billing/clubs").await;
    let accounts = |id: Uuid| clubs.as_array().unwrap().iter().find(|c| c["club_id"] == json!(id)).unwrap()["debts"].as_i64();
    assert_eq!((accounts(here.club), accounts(there.club)), (Some(6), Some(2)));
    for (at, people, companies, count) in [(String::new(), 6, 1, 8), (format!("club_id={}", here.club), 5, 1, 6), (format!("club_id={}", there.club), 2, 0, 2)]
    {
        let today = here.get(&format!("/v1/overview?{at}")).await;
        let today = today["attention"].as_array().unwrap().iter().find(|a| a["code"] == "owes").unwrap()["count"].as_i64();
        let members = here.get(&format!("/v1/people?standing=owes&{at}")).await;
        let owed = here.get(&format!("/v1/billing/debts?{at}")).await;
        assert_eq!((today, members["count"].as_i64(), owed["people"].as_i64()), (Some(people + companies), Some(people), Some(people)), "{at}");
        let unpaid = here.get(&format!("/v1/unpaid/page?{}", at.replace("club_id=", "scope=club:"))).await;
        assert_eq!(unpaid["total"], json!({ "count": people + companies, "exact": true }), "{at}");
        assert_eq!(unpaid["sums"]["owes_minor"], owed["total"], "{at}");
        assert_eq!(unpaid["rows"].as_array().unwrap().iter().filter(|r| r["kind"] == "company").count() as i64, companies, "{at}");
        assert_eq!((owed["companies"].as_i64(), owed["count"].as_i64()), (Some(companies), Some(count)), "{at}");
        assert_eq!(owed["debts"].as_array().map(Vec::len), Some(count as usize), "{at}");
        assert!(members["people"].as_array().unwrap().iter().all(|p| p["owes_minor"].as_i64() > Some(0)), "{members}");
    }

    // The company says as much of its debt as a person, and is found by its name, by what it is and by the club.
    let row = &here.get("/v1/unpaid/page?where=kind:any:company").await["rows"][0];
    assert_eq!(
        (&row["id"], &row["name"], &row["kind"], &row["status"]),
        (&json!(company), &json!("Quayside Books"), &json!("company"), &json!("none")),
        "{row}"
    );
    assert_eq!((&row["owes_minor"], &row["why"], &row["invoices"], &row["late_days"]), (&json!(4_000), &json!("invoice"), &json!(1), &json!(0)), "{row}");
    for (query, count) in [("search=quayside", 1), ("where=kind:any:person", 6), ("where=why:any:invoice", 1), ("sort=name", 7)] {
        assert_eq!(here.get(&format!("/v1/unpaid/page?{query}")).await["total"]["count"], count, "{query}");
    }
    for (club, count) in [(here.club, 1), (there.club, 0)] {
        let found = here.get(&format!("/v1/unpaid/page?where=kind:any:company&where=club_id:any:{club}")).await;
        assert_eq!(found["total"]["count"], count);
    }
    let clubs = here.get("/v1/clubs/page").await;
    for (club, count) in [(here.club, 6), (there.club, 2)] {
        assert_eq!(clubs["rows"].as_array().unwrap().iter().find(|c| c["id"] == json!(club)).unwrap()["owing"], count);
    }

    // Whoever is not being collected from says why, with a day only where one is known.
    let page = here.get(&format!("/v1/billing/debts?club_id={}", here.club)).await;
    let list = page["debts"].as_array().unwrap();
    let says = |account: Uuid| {
        let d = list.iter().find(|d| d["account_id"] == json!(account)).unwrap();
        (d["id"].is_null(), d["waits"].as_str(), d["next_on"].as_str().map(String::from), d["by_invoice"].as_bool().unwrap())
    };
    let day = |n: u64| Some((today() + Days::new(n)).to_string());
    assert_eq!(says(here.accounts[0]), (true, Some("not_due"), day(20), false));
    assert_eq!((says(here.accounts[1]).0, says(here.accounts[1]).1), (false, None));
    assert_eq!(says(here.accounts[2]), (true, Some("payment"), None, false));
    assert_eq!((says(here.accounts[3]).0, says(here.accounts[3]).1), (false, None));
    assert_eq!(says(here.accounts[5]), (true, Some("grace"), day(4), false));
    assert_eq!(says(books), (true, Some("not_due"), day(24), true));
    let total: i64 = list.iter().map(|d| d["open_minor"].as_i64().unwrap()).sum();
    assert_eq!(page["total"][0]["amount_minor"].as_i64(), Some(total));

    // The filters find only what is being collected.
    for (filter, count) in [("person", 1), ("promised", 0), ("no_method", 1), ("declined", 1), ("blocked", 0), ("write_off", 0)] {
        assert_eq!(here.get(&format!("/v1/billing/debts?club_id={}&filter={filter}", here.club)).await["count"], count, "{filter}");
    }
    here.sound().await;
    there.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payment_is_late_only_where_payouts_are_reported(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good", "good"]).await;
    w.billed().await;
    // Taken so many days ago, one for each payer.
    for (n, days) in [10, 10, 3, 2, 30].into_iter().enumerate() {
        sqlx::query("UPDATE billing.payment SET settled_at = ($2::date + time '12:00') AT TIME ZONE 'America/New_York' WHERE account_id = $1")
            .bind(w.accounts[n])
            .bind(today() - Days::new(days))
            .execute(&w.pool)
            .await
            .unwrap();
    }
    let path = format!("/v1/billing/matching?club_id={}", w.club);
    let before = w.get(&path).await;
    assert_eq!((before["reports"].as_bool(), before["late"].as_array().map(Vec::len)), (Some(false), Some(0)), "{before}");

    let (a, b) = (w.last(0).await.2, w.last(1).await.2);
    let line = |n: &str, provider_ref: Option<String>| PayoutLine {
        what: None,
        line_ref: n.into(),
        kind: "payment".into(),
        provider_ref,
        payment_ref: None,
        gross_minor: 12_900,
        fee_minor: 345,
    };
    let lines = vec![line("1", a), line("2", b)];
    let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: today() - Days::new(8), net_minor, currency: "USD".into(), lines };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "1").await, 200);

    // Two days are usual here. Three are more, and what a payout from before the reports can have held is not guessed at.
    let after = w.get(&path).await;
    let late = after["late"].as_array().unwrap();
    assert_eq!((after["reports"].as_bool(), late.len()), (Some(true), 1), "{after}");
    let late = (&late[0]["payment_id"], late[0]["days"].as_i64(), late[0]["usual_days"].as_i64());
    assert_eq!(late, (&json!(w.last(2).await.0), Some(3), Some(2)));
    assert_eq!(w.get("/v1/billing/clubs").await[0]["late"], 1);
    // It is only shown. Nobody owes anything for it.
    assert_eq!((w.owes(2).await, w.get("/v1/billing/debts").await["count"].as_i64()), (0, Some(0)));
    w.sound().await;
}

/// Harbor works in the database as a user who may delete only where src/grants.sql says so.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_program_itself_keeps_the_list_of_what_is_not_in_the_bank(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let open = async || w.number("SELECT count(*) FROM billing.not_banked WHERE club_id = $1").await;
    let usual = "SELECT count(*) FROM billing.payout_usual u JOIN billing.provider_account v ON v.id = u.provider_account_id WHERE v.club_id = $1";
    let usual_is_a_day =
        "SELECT count(*) FROM billing.payout_usual u JOIN billing.provider_account v ON v.id = u.provider_account_id WHERE v.club_id = $1 AND u.days = 1";
    w.billed().await;
    assert_eq!((open().await, w.number(usual).await), (2, 0));
    let payout = |n: &str, provider_ref: &str| Payout {
        provider_ref: format!("po_{n}"),
        arrived_on: today(),
        net_minor: 12_555,
        currency: "USD".into(),
        lines: vec![PayoutLine {
            what: None,
            line_ref: n.into(),
            kind: "payment".into(),
            provider_ref: Some(provider_ref.into()),
            payment_ref: None,
            gross_minor: 12_900,
            fee_minor: 345,
        }],
    };
    // Nobody knows the payment of the first one, so it says nothing about how long a payout takes.
    assert_eq!(w.notice(About::Payouts(vec![payout("1", "demo_nobody")]), "1").await, 200);
    assert_eq!((w.number("SELECT count(*) FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = $1").await, open().await, w.number(usual).await), (1, 2, 0));
    assert_eq!(w.notice(About::Payouts(vec![payout("2", &w.last(0).await.2.unwrap())]), "2").await, 200);
    assert_eq!((open().await, w.number(usual).await), (1, 1));

    // The daily work finds rows that are wrong and puts them right, as the same user.
    let wrong = "INSERT INTO billing.not_banked SELECT id, club_id, true, provider_account_id, now(), platform.today(club_id) FROM billing.payment WHERE account_id = $1";
    sqlx::query(wrong).bind(w.accounts[0]).execute(&w.pool).await.unwrap();
    sqlx::query("UPDATE billing.payout_usual SET days = 40").execute(&w.pool).await.unwrap();
    assert_eq!(open().await, 2);
    harbor::billing::daily(&common::program(&w.app).await).await;
    assert_eq!((open().await, w.number(usual_is_a_day).await), (1, 1));
    w.sound().await;
}
