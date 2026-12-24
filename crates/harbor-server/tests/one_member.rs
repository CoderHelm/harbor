#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, club, month, world};
use common::{Browser, app, with_key, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const NOBODY: &str = "0190a000-0000-7000-8000-000000000000";

async fn as_role(w: &World, role: &str) -> Browser {
    let email = format!("{}@example.com", role.to_lowercase().replace(' ', "-"));
    Browser::staff(&w.app, &email, &[(role, Some(vec![w.club]))]).await
}

async fn person(w: &World, n: usize) -> Uuid {
    sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap()
}

async fn status(who: &Browser, path: &str) -> u16 {
    who.get(path).await.status.as_u16()
}

/// Every amount of money in an answer, by its name.
fn amounts(answer: &Value) -> Vec<String> {
    match answer {
        Value::Object(o) => o.iter().flat_map(|(k, v)| if k.ends_with("_minor") && !v.is_null() { vec![format!("{k}: {v}")] } else { amounts(v) }).collect(),
        Value::Array(all) => all.iter().flat_map(amounts).collect(),
        _ => vec![],
    }
}

/// Two members were billed. The card of the second was declined, so they owe the month.
async fn billed(pool: PgPool) -> World {
    let w = world(app(pool), &["good", "declined"]).await;
    w.billed().await;
    assert!(w.owes(1).await > 0);
    w
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_front_desk_sees_the_money_of_one_member_and_not_of_the_club(pool: PgPool) {
    let w = billed(pool).await;
    let there = club(w.app.clone(), "b", &["declined"]).await;
    there.billed().await;
    let (account, who) = (w.accounts[1], person(&w, 1).await);
    let payment = w.last(1).await.0;
    let invoice: Uuid = sqlx::query_scalar("SELECT id FROM billing.invoice WHERE account_id = $1").bind(account).fetch_one(&w.pool).await.unwrap();
    let member = billing_help::membership(&w, 1).await;
    let company: Uuid =
        sqlx::query_scalar("INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), 'Quayside Books') RETURNING id").fetch_one(&w.pool).await.unwrap();
    let theirs = w.done("POST", "/v1/billing/accounts", json!({ "club_id": w.club, "company_id": company })).await["id"].as_str().unwrap().to_string();
    let old = format!("/v1/clubs/{}/moving/payments", w.club);

    for role in ["Front desk", "Member services", "Read only"] {
        let desk = as_role(&w, role).await;
        // Counted from nothing in the messages, since the addresses hold the numbers of accounts.
        for (n, path) in [
            format!("/v1/billing/accounts?person_id={who}"),
            format!("/v1/billing/accounts/{account}"),
            format!("/v1/billing/accounts/{account}/agreements"),
            format!("/v1/billing/accounts/{account}/old-invoices"),
            format!("/v1/invoices/{invoice}"),
            format!("/v1/payments/{payment}"),
            format!("/v1/memberships/{member}/shares"),
            format!("/v1/billing/failures?account_id={account}"),
            format!("/v1/billing/failures?payment_id={payment}"),
            format!("{old}?account_id={account}"),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(status(&desk, &path).await, 200, "{role}, question {n}");
        }
        // The filter is the server's: only this account, and nothing of anybody else.
        for (path, list) in [("/v1/invoices", "invoices"), ("/v1/payments", "payments")] {
            let found = desk.get(&format!("{path}?account_id={account}")).await.body;
            let found = found[list].as_array().unwrap();
            assert!(!found.is_empty() && found.iter().all(|i| i["account_id"] == json!(account)), "{role} {path}");
        }
        for (n, path) in [
            "/v1/invoices".to_string(),
            "/v1/invoices?search=Ada1".into(),
            format!("/v1/invoices?club_id={}", w.club),
            "/v1/payments".into(),
            "/v1/payments?search=Ada1".into(),
            "/v1/billing/failures".into(),
            "/v1/billing/debts".into(),
            "/v1/billing/nobody-charges".into(),
            old.clone(),
            format!("/v1/billing?club_id={}", w.club),
            "/v1/people?standing=owes".into(),
            "/v1/people?standing=no_payment_method".into(),
            // What a company owes is for all of its people.
            format!("/v1/billing/accounts?company_id={company}"),
            format!("/v1/billing/accounts?person_id={who}&company_id={company}"),
            format!("/v1/invoices?account_id={theirs}"),
            format!("/v1/payments?account_id={theirs}"),
            format!("/v1/billing/failures?account_id={theirs}"),
            format!("{old}?account_id={theirs}"),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(status(&desk, &path).await, 403, "{role}, question {n}");
        }
        // Nobody named is not everybody.
        let all = desk.get("/v1/billing/accounts").await;
        assert_eq!((all.status.as_u16(), &all.body["field"]), (422, &json!("person_id")), "{role} {}", all.body);
        // Another club, and a company, are as good as not there.
        let missing = desk.get(&format!("/v1/billing/accounts/{NOBODY}")).await;
        for other in [there.accounts[0].to_string(), theirs.clone()] {
            let r = desk.get(&format!("/v1/billing/accounts/{other}")).await;
            assert_eq!((r.status.as_u16(), &r.body), (404, &missing.body), "{role}");
        }
        assert_eq!(status(&desk, &format!("/v1/payments/{}", there.last(0).await.0)).await, 404, "{role}");
        let elsewhere = desk.get(&format!("/v1/invoices?account_id={}", there.accounts[0])).await.body;
        assert_eq!((&elsewhere["invoices"], &elsewhere["count"], &elsewhere["open"]), (&json!([]), &json!(0), &json!([])), "{role}");

        // The list of all members and the first page say nothing of money, and the page of one member does.
        let list = desk.get("/v1/people").await.body;
        assert!(list["people"].as_array().unwrap().iter().all(|p| p["owes_minor"].is_null() && p["currency"].is_null()), "{role} {list}");
        let page = desk.get(&format!("/v1/people/{who}")).await.body;
        assert_eq!(page["accounts"][0]["owes_minor"], json!(w.owes(1).await), "{role} {page}");
        let today = desk.get("/v1/overview").await.body;
        assert_eq!((&today["clubs"][0]["monthly_minor"], &today["nobody_charges"]), (&Value::Null, &json!([])), "{role} {today}");
        let needs: Vec<&str> = today["attention"].as_array().unwrap().iter().map(|a| a["code"].as_str().unwrap()).collect();
        assert!(!needs.contains(&"owes") && !needs.contains(&"no_payment_method"), "{role} {needs:?}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_plans_the_schedule_sees_no_money(pool: PgPool) {
    let w = billed(pool).await;
    let (planner, finance) = (as_role(&w, "Schedule manager").await, as_role(&w, "Finance").await);
    let who = person(&w, 1).await;
    let page = planner.get(&format!("/v1/people/{who}")).await.body;
    assert_eq!((&page["accounts"], &page["memberships"][0]["amount_minor"]), (&json!([]), &Value::Null), "{page}");
    assert!(!page["flags"].to_string().contains("Owes"), "{page}");
    for path in [format!("/v1/billing/accounts?person_id={who}"), format!("/v1/payments/{}", w.last(1).await.0), "/v1/people?standing=owes".into()] {
        assert_eq!(status(&planner, &path).await, 403, "{path}");
    }

    let owing = finance.get("/v1/people?standing=owes").await.body;
    assert_eq!((&owing["count"], &owing["people"][0]["owes_minor"]), (&json!(1), &json!(w.owes(1).await)), "{owing}");
    let today = finance.get("/v1/overview").await.body;
    assert_eq!(today["clubs"][0]["monthly_minor"], json!(25_800), "{today}");
    assert!(today["attention"].as_array().unwrap().contains(&json!({ "code": "owes", "count": 1 })), "{today}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_overview_has_no_money_of_a_club_for_who_does_not_see_its_billing(pool: PgPool) {
    let w = billed(pool).await;
    assert!(!amounts(&as_role(&w, "Finance").await.get("/v1/overview").await.body).is_empty());
    for role in ["Front desk", "Member services", "Schedule manager", "Read only"] {
        let them = as_role(&w, role).await;
        for path in ["/v1/overview".to_string(), format!("/v1/overview?club_id={}", w.club), "/v1/clubs".into(), "/v1/people".into()] {
            let r = them.get(&path).await;
            assert_eq!((r.status.as_u16(), amounts(&r.body)), (200, vec![]), "{role} {path}");
        }
    }
    assert_eq!(status(&as_role(&w, "Coach").await, "/v1/overview").await, 403);
}

/// What the pages read that have no place in the work at a front desk.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_front_desk_is_refused_the_club_s_money_its_changes_and_its_settings(pool: PgPool) {
    let w = billed(pool).await;
    let desk = as_role(&w, "Front desk").await;
    let club = w.club;
    for path in [
        format!("/v1/billing?club_id={club}"),
        "/v1/billing/debts".into(),
        "/v1/billing/runs".into(),
        "/v1/billing/clubs".into(),
        format!("/v1/billing/matching?club_id={club}"),
        "/v1/billing/nobody-charges".into(),
        "/v1/unpaid/page".into(),
        "/v1/invoices".into(),
        "/v1/payments".into(),
        format!("/v1/clubs/{club}/moving/payments"),
        "/v1/companies".into(),
        "/v1/membership-changes".into(),
        "/v1/price-increases".into(),
        "/v1/reports".into(),
        "/v1/reports/overview".into(),
        "/v1/content/reviews".into(),
        "/v1/content/images".into(),
        "/v1/content?kind=plan".into(),
        "/v1/content/page?where=kind:any:plan".into(),
        "/v1/prices/page".into(),
        "/v1/staff".into(),
        "/v1/staff/page".into(),
        "/v1/roles".into(),
        "/v1/audit-log".into(),
        "/v1/keys".into(),
        "/v1/sign-in/settings".into(),
        "/v1/imports".into(),
        "/v1/moves".into(),
    ] {
        assert_eq!(status(&desk, &path).await, 403, "{path}");
    }
    for path in ["/v1/people", "/v1/people/page", "/v1/schedule/setup"] {
        assert_eq!(status(&desk, path).await, 200, "{path}");
    }
}

/// The page with a day of their own is for coaches only.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_session_says_who_teaches(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (desk, coach) = (as_role(&w, "Front desk").await, as_role(&w, "Coach").await);
    sqlx::query("INSERT INTO bookings.instructor (id, name, staff_user_id) SELECT gen_random_uuid(), 'Priya Santoro', id FROM platform.staff_user WHERE email = 'coach@example.com'")
        .execute(&w.pool)
        .await
        .unwrap();
    for (who, teaches) in [(&desk, false), (&coach, true)] {
        assert_eq!(who.get("/v1/session").await.body["coach"], json!(teaches));
    }
    let key = with_key(&w.app, &["schedule.read"]).await;
    assert_eq!(key.get("/v1/session").await.body["coach"], json!(false));
}

/// The rights at one club say nothing about another one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_roles_at_two_clubs_are_not_added_up(pool: PgPool) {
    let w = billed(pool).await;
    let there = club(w.app.clone(), "b", &["declined"]).await;
    there.billed().await;
    let roles = [("Front desk", Some(vec![w.club])), ("Club manager", Some(vec![there.club]))];
    let omar = Browser::staff(&w.app, "omar@example.com", &roles).await;
    let owing = omar.get("/v1/people?standing=owes").await.body;
    assert_eq!((&owing["count"], &owing["people"][0]["id"]), (&json!(1), &json!(person(&there, 0).await)), "{owing}");
    let all = omar.get("/v1/people").await.body;
    let shown: Vec<bool> = all["people"].as_array().unwrap().iter().map(|p| p["owes_minor"].is_null()).collect();
    assert_eq!((shown.len(), shown.iter().filter(|hidden| **hidden).count()), (3, 2), "{all}");
    let invoices = omar.get("/v1/invoices").await.body;
    let clubs: Vec<&Value> = invoices["invoices"].as_array().unwrap().iter().map(|i| &i["club"]).collect();
    assert_eq!(clubs, ["Tidewater b"], "{invoices}");
    for (at, says) in [(w.club, 403), (there.club, 200)] {
        assert_eq!(status(&omar, &format!("/v1/billing?club_id={at}")).await, says);
        // Each may look at one member.
        let account = if at == w.club { w.accounts[1] } else { there.accounts[0] };
        assert_eq!(status(&omar, &format!("/v1/billing/accounts/{account}")).await, 200);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn billing_a_club_takes_seeing_it_and_a_key_keeps_what_it_was_given(pool: PgPool) {
    let w = billed(pool).await;
    let run = json!({ "club_id": w.club, "month": month().0, "compare": true });
    let desk = with_person(&w.app, &["billing.write", "accounts.read"]).await.with("idempotency-key", "desk");
    assert_eq!(desk.send("POST", "/v1/billing/runs", Some(run.clone())).await.status, 403);
    let deposit = json!({ "club_id": w.club, "kind": "wire", "amount_minor": 1, "received_on": month().0, "payment_ids": [] });
    assert_eq!(desk.send("POST", "/v1/billing/deposits", Some(deposit)).await.status, 403);
    let cash = json!({ "account_id": w.accounts[1], "amount_minor": 500, "how": "cash" });
    let taken = desk.send("POST", "/v1/payments", Some(cash)).await;
    assert_eq!(taken.status, 201, "{}", taken.body);
    let key = with_key(&w.app, &["billing.write"]).await.with("idempotency-key", "key");
    let worked_out = key.send("POST", "/v1/billing/runs", Some(run)).await;
    assert_eq!(worked_out.status, 202, "{}", worked_out.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_charges_a_club_is_said_to_whoever_sees_its_billing(pool: PgPool) {
    let w = billed(pool).await;
    let who = person(&w, 1).await;
    for area in ["people", "payments"] {
        sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, $2, 'there')")
            .bind(w.club)
            .bind(area)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    let areas = |said: Value| said.as_array().unwrap().iter().map(|r| r["area"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let (club, one) = (format!("/v1/run-by?club_id={}", w.club), format!("/v1/run-by?club_id={}&person_id={who}", w.club));
    for (role, of_club, of_one) in [
        ("Front desk", vec!["people"], vec!["payments", "people"]),
        ("Member services", vec!["people"], vec!["payments", "people"]),
        ("Schedule manager", vec!["people"], vec!["people"]),
        ("Finance", vec!["payments", "people"], vec!["payments", "people"]),
    ] {
        let them = as_role(&w, role).await;
        assert_eq!(areas(them.get(&club).await.body), of_club, "{role}, the club");
        assert_eq!(areas(them.get(&one).await.body), of_one, "{role}, one member");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn moving_the_payments_of_a_club_is_refused_to_whoever_sees_one_member(pool: PgPool) {
    let w = billed(pool).await;
    for role in ["Front desk", "Member services", "Schedule manager", "Read only", "Coach"] {
        let them = as_role(&w, role).await;
        for part in [
            "proving",
            "proving/methods",
            "proving/methods.csv",
            "method-links",
            "billing",
            "moving/ready",
            "moving/open",
            "moving/exceptions",
            "moving/payments",
            "moving/pays-with",
            "moving/last-run",
            "moving/to-send.csv",
        ] {
            assert_eq!(status(&them, &format!("/v1/clubs/{}/{part}", w.club)).await, 403, "{role}: {part}");
        }
        assert_eq!(status(&them, "/v1/billing/nobody-charges").await, 403, "{role}");
    }
}
