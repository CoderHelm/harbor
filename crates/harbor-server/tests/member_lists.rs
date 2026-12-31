//! The lists of members, of who owes and of plans. They read rows that are kept ready, and have to say what the tables
//! behind them say.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;

use common::{Browser, app};
use harbor::{app::App, demo, people_find};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool};
use tokio::sync::{Mutex, OnceCell};
use uuid::Uuid;

/// The invented clubs with 1,200 members, their bills and their debts. They are made once, and every test gets a copy.
async fn filled(pool: &PgPool) -> (App, Browser) {
    static MADE: OnceCell<String> = OnceCell::const_new();
    static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());
    let own = pool.connect_options().get_database().unwrap().to_string();
    let mut beside = beside(pool).await;
    let made = MADE
        .get_or_init(|| async {
            let mut beside = self::beside(pool).await;
            let done = Box::pin(demo::clubs(&app(pool.clone()), 1_200, false, true)).await.unwrap();
            assert_eq!(done.state, "done", "{:?}", done.failure);
            // Nothing says which test is the last, so what a run left behind goes a day later.
            let now = chrono::Utc::now().timestamp();
            let left: Vec<String> =
                sqlx::query_scalar("SELECT datname::text FROM pg_database WHERE datname LIKE 'filled\\_%'").fetch_all(&mut beside).await.unwrap();
            for old in left.iter().filter(|d| d.split('_').nth(1).and_then(|at| at.parse().ok()).is_some_and(|at: i64| at < now - 86_400)) {
                sqlx::query(AssertSqlSafe(format!("DROP DATABASE IF EXISTS \"{old}\" WITH (FORCE)"))).execute(&mut beside).await.unwrap();
            }
            let name = format!("filled_{now}_{}", std::process::id());
            copy(&mut beside, &own, &name).await;
            name
        })
        .await;
    {
        let _one = ONE_AT_A_TIME.lock().await;
        sqlx::query(AssertSqlSafe(format!("DROP DATABASE \"{own}\" WITH (FORCE)"))).execute(&mut beside).await.unwrap();
        copy(&mut beside, made, &own).await;
    }
    let app = app(pool.clone());
    let boss = Browser::staff(&app, "boss@example.com", &[]).await;
    (app, boss)
}
/// A connection to the same server, beside the database of the test.
async fn beside(pool: &PgPool) -> PgConnection {
    PgConnection::connect_with(&pool.connect_options().as_ref().clone().database("postgres")).await.unwrap()
}
async fn copy(beside: &mut PgConnection, from: &str, to: &str) {
    sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1").bind(from).execute(&mut *beside).await.unwrap();
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE \"{to}\" TEMPLATE \"{from}\""))).execute(beside).await.unwrap();
}

/// Every other open bill, and every other balance without a bill, has been due for a while.
async fn some_late(pool: &PgPool) {
    sqlx::raw_sql(
        "SET session_replication_role = replica;
         UPDATE billing.invoice SET due_on = due_on - 40, issued_on = issued_on - 40 WHERE id IN (SELECT id FROM (SELECT id, row_number() OVER (ORDER BY id) AS n FROM billing.invoice_standing WHERE open_minor > 0) x WHERE n % 2 = 0);
         UPDATE billing.ledger_entry SET entry_date = entry_date - 40 WHERE account_id IN (SELECT account_id FROM (SELECT account_id, row_number() OVER (PARTITION BY club_id ORDER BY account_id) AS n
           FROM billing.owing WHERE open_minor > 0 AND billing.without_bill(account_id) > 0) x WHERE n % 2 = 1);
         SET session_replication_role = origin; SELECT billing.keep_owing(array_agg(id)) FROM billing.account; SELECT billing.unpaid_again(array_agg(id)) FROM people.person;
         SELECT count(*) FROM platform.club c, billing.mend_open(c.id);",
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn page(who: &Browser, list: &str, query: &str) -> Value {
    let r = who.get(&format!("/v1/{list}/page?{query}")).await;
    assert_eq!(r.status, 200, "{list} {query}: {}", r.body);
    r.body
}
fn ids(page: &Value) -> Vec<Uuid> {
    page["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().parse().unwrap()).collect()
}
/// Every row, a page at a time.
async fn all(who: &Browser, list: &str, query: &str) -> Vec<Uuid> {
    let mut rows = Vec::new();
    let mut now = page(who, list, &format!("limit=200&{query}")).await;
    loop {
        rows.extend(ids(&now));
        let Some(next) = now["next"].as_str() else { return rows };
        now = page(who, list, &format!("limit=200&{query}&after={next}")).await;
    }
}
async fn asked(pool: &PgPool, sql: &str) -> Vec<Uuid> {
    sqlx::query_scalar(AssertSqlSafe(sql)).fetch_all(pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"))
}
async fn number(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(sql)).fetch_one(pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"))
}
/// Rows that are kept and differ from what they are made of.
async fn off(pool: &PgPool) -> i64 {
    number(
        pool,
        "SELECT (SELECT count(*) FROM (TABLE people.listed EXCEPT TABLE people.to_list) x) + (SELECT count(*) FROM (TABLE people.to_list EXCEPT TABLE people.listed) x)
           + (SELECT count(*) FROM (TABLE billing.unpaid EXCEPT TABLE billing.to_unpaid) x) + (SELECT count(*) FROM (SELECT * FROM billing.to_unpaid WHERE person_id IS NOT NULL EXCEPT TABLE billing.unpaid) x)
           + (SELECT count(*) FROM people.touched) + (SELECT count(*) FROM people.list_later) + (SELECT count(*) FROM platform.club c, billing.owing_off(c.id)) + (SELECT count(*) FROM platform.club c, billing.mend_open(c.id))",
    )
    .await
}
async fn busiest(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("SELECT club_id FROM billing.debt_case WHERE state = 'open' GROUP BY 1 ORDER BY count(*) DESC, 1 LIMIT 1").fetch_one(pool).await.unwrap()
}

const OWES: &str = "(SELECT a.person_id, sum(l.amount_minor) AS owes FROM billing.account a JOIN billing.ledger_entry l ON l.account_id = a.id AND l.ledger_code = 'receivable'
  WHERE a.person_id IS NOT NULL AND CLUB GROUP BY a.id HAVING sum(l.amount_minor) > 0)";
/// The same with the companies.
fn payers(club: &str) -> String {
    OWES.replace("a.person_id,", "coalesce(a.person_id, a.company_id) AS id,").replace("a.person_id IS NOT NULL AND CLUB", club)
}
const NAME: &str = "lower(p.last_name), lower(p.first_name), p.id";
const HAS: &str = "EXISTS (SELECT 1 FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id WHERE o.person_id = p.id AND";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn members_are_found_as_the_tables_say(pool: PgPool) {
    let (_, boss) = filled(&pool).await;
    sqlx::query("UPDATE people.person SET birth_date = NULL, joined_on = NULL WHERE id IN (SELECT id FROM people.person ORDER BY id LIMIT 3)")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(off(&pool).await, 0);
    let club = busiest(&pool).await;
    let plan: Uuid = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE state = 'active' GROUP BY 1 ORDER BY count(*) DESC, 1 LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let company: Uuid = sqlx::query_scalar("SELECT company_id FROM people.company_employee WHERE left_on IS NULL GROUP BY 1 ORDER BY count(*) DESC, 1 LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let owes = |club: &str| OWES.replace("CLUB", club);
    let every = owes("true");
    let at = owes(&format!("a.club_id = '{club}'"));
    let day = "platform.today(NULL)";
    for (query, only, order) in [
        (String::new(), "true".to_string(), NAME.to_string()),
        ("sort=-name".into(), "true".into(), "lower(p.last_name) DESC, lower(p.first_name) DESC, p.id DESC".into()),
        ("sort=joined".into(), "true".into(), "coalesce(p.joined_on, '-infinity'), p.id".into()),
        // The youngest first, and before them whoever never said.
        ("sort=age".into(), "true".into(), "p.birth_date DESC NULLS FIRST, p.id DESC".into()),
        ("sort=-age".into(), "true".into(), "p.birth_date NULLS LAST, p.id".into()),
        ("sort=-owes".into(), "true".into(), format!("coalesce((SELECT sum(owes) FROM {every} x WHERE x.person_id = p.id), 0) DESC, p.id DESC")),
        ("where=owes:empty:no".into(), format!("p.id IN (SELECT person_id FROM {every} x)"), NAME.into()),
        ("where=owes:over:9000".into(), format!("(SELECT sum(owes) FROM {every} x WHERE x.person_id = p.id) > 9000"), NAME.into()),
        ("where=owes:under:9000&where=owes:empty:no".into(), format!("(SELECT sum(owes) FROM {every} x WHERE x.person_id = p.id) < 9000"), NAME.into()),
        (format!("scope=club:{club}&where=owes:over:0"), format!("p.id IN (SELECT person_id FROM {at} x)"), NAME.into()),
        (format!("scope=club:{club}"), format!("(p.home_club_id = '{club}' OR EXISTS (SELECT 1 FROM billing.account WHERE person_id = p.id AND club_id = '{club}') OR {HAS} m.club_id = '{club}'))"), NAME.into()),
        (format!("where=club_id:any:{club}"), format!("p.home_club_id = '{club}'"), NAME.into()),
        (format!("where=plan_id:any:{plan}"), format!("{HAS} m.plan_id = '{plan}' AND m.state <> 'ended')"), NAME.into()),
        (format!("where=company_id:any:{company}"), format!("p.id IN (SELECT person_id FROM people.company_employee WHERE company_id = '{company}' AND left_on IS NULL)"), NAME.into()),
        ("where=status:any:none".into(), format!("NOT {HAS} true)"), NAME.into()),
        ("where=status:any:frozen".into(), format!("{HAS} m.state = 'frozen') AND NOT {HAS} m.state = 'active')"), NAME.into()),
        ("where=status:any:active,leaving".into(), format!("{HAS} m.state = 'active')"), NAME.into()),
        ("where=status:none:active,leaving".into(), format!("NOT {HAS} m.state = 'active')"), NAME.into()),
        ("where=age:under:18".into(), format!("p.birth_date > {day} - interval '18 years'"), NAME.into()),
        ("where=age:over:17&where=age:under:30".into(), format!("p.birth_date <= {day} - interval '18 years' AND p.birth_date > {day} - interval '30 years'"), NAME.into()),
        ("where=joined:from:2025-01-01&where=joined:to:2025-12-31".into(), "p.joined_on BETWEEN '2025-01-01' AND '2025-12-31'".into(), NAME.into()),
        (
            "search=lena".into(),
            "(lower(concat_ws(' ', p.first_name, p.last_name, p.preferred_name)) LIKE '%lena%' OR EXISTS (SELECT 1 FROM people.person_contact WHERE person_id = p.id AND ended_at IS NULL AND lower(value) LIKE '%lena%')
              OR EXISTS (SELECT 1 FROM people.person_external_ref WHERE person_id = p.id AND lower(value) LIKE '%lena%'))"
                .into(),
            NAME.into(),
        ),
        // One or two letters are how a name begins.
        ("search=an".into(), "(lower(p.first_name) LIKE 'an%' OR lower(p.last_name) LIKE 'an%')".into(), NAME.into()),
    ] {
        let sql = format!("SELECT p.id FROM people.person p WHERE p.merged_into IS NULL AND {only} ORDER BY {order}");
        let want = asked(&pool, &sql).await;
        assert_eq!(all(&boss, "people", &query).await, want, "{query}");
        assert!(!want.is_empty() || query.contains("company"), "{query} finds nobody, so it proves nothing");
        assert_eq!(page(&boss, "people", &format!("limit=1&{query}")).await["total"], json!({ "count": want.len(), "exact": true }), "{query}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_owes_is_said_with_why_and_the_sum_is_that_of_the_rows(pool: PgPool) {
    let (_, boss) = filled(&pool).await;
    let club = busiest(&pool).await;
    some_late(&pool).await;
    let every = payers("true");
    let want = asked(&pool, &format!("SELECT id FROM {every} x GROUP BY 1 ORDER BY sum(owes) DESC, 1 DESC")).await;
    assert!(want.len() > 20);
    assert_eq!(all(&boss, "unpaid", "").await, want);

    // What the page adds up is what its rows say, for any choice of them.
    let some = want.iter().step_by(3).take(7).map(Uuid::to_string).collect::<Vec<_>>().join(",");
    for query in
        [String::new(), format!("scope=club:{club}"), "where=late_days:over:20".into(), "where=why:any:no_method".into(), format!("where=id:any:{some}")]
    {
        let (mut sum, mut count) = (0, 0);
        let first = page(&boss, "unpaid", &format!("limit=50&{query}")).await;
        let mut now = first.clone();
        loop {
            for r in now["rows"].as_array().unwrap() {
                sum += r["owes_minor"].as_i64().unwrap();
                count += 1;
                assert!(!query.contains("late_days") || r["late_days"].as_i64().unwrap() > 20, "{r}");
                assert!(!query.contains("why") || r["why"] == "no_method", "{r}");
            }
            let Some(next) = now["next"].as_str() else { break };
            now = page(&boss, "unpaid", &format!("limit=50&{query}&after={next}")).await;
            assert!(now["sums"].is_null() && now["total"].is_null());
        }
        assert!(count > 0, "{query}");
        assert_eq!(first["total"]["count"], count, "{query}");
        assert_eq!(first["sums"]["owes_minor"], json!([{ "currency": "USD", "amount_minor": sum }]), "{query}");
    }
    for sort in ["late_days", "-late_days", "why", "told_on", "club", "tries", "name"] {
        let rows = all(&boss, "unpaid", &format!("sort={sort}")).await;
        assert_eq!(rows.iter().collect::<BTreeSet<_>>(), want.iter().collect(), "{sort}");
        assert_eq!(rows.len(), want.len(), "{sort}");
    }
    // Late since the first bill that is open, whatever other bill is open. What is owed without a bill has a day of its own.
    let late: Vec<(Uuid, i64, i64)> = sqlx::query_as(
        "SELECT a.person_id, greatest(0, platform.today(NULL) - min(i.due_on))::bigint, count(*) FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id
         WHERE i.open_minor > 0 AND a.person_id IS NOT NULL AND billing.without_bill(a.id) = 0 AND NOT EXISTS (SELECT 1 FROM billing.installment_plan WHERE invoice_id = i.id)
           AND NOT EXISTS (SELECT 1 FROM billing.old_invoice WHERE account_id = a.id) GROUP BY 1 HAVING count(DISTINCT a.id) = 1 ORDER BY 1 LIMIT 20",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(late.iter().any(|l| l.1 > 0) && late.iter().any(|l| l.1 == 0), "{late:?}");
    for (who, days, invoices) in late {
        let row = page(&boss, "unpaid", &format!("where=id:any:{who}")).await["rows"][0].clone();
        assert_eq!((row["late_days"].as_i64(), row["invoices"].as_i64()), (Some(days), Some(invoices)), "{row}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn amounts_are_compared_in_one_currency(pool: PgPool) {
    let (_, boss) = filled(&pool).await;
    let club = busiest(&pool).await;
    sqlx::query(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), 'Tidewater Leith', 'Europe/London', 'GBP', 'GB')",
    )
    .execute(&pool)
    .await
    .unwrap();
    for query in ["where=owes:over:100", "where=owes:over:100&where=currency:any:USD,GBP"] {
        let r = boss.get(&format!("/v1/people/page?{query}")).await;
        assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some("where")), "{query}: {}", r.body);
        assert!(r.body["detail"].as_str().unwrap().contains("GBP, USD"), "{}", r.body);
    }
    let count = async |query: &str| page(&boss, "people", query).await["total"]["count"].as_i64().unwrap();
    let dollars = count("where=owes:over:100&where=currency:any:USD").await;
    assert!(dollars > 0);
    assert_eq!(count("where=owes:over:100&where=currency:any:GBP").await, 0);
    // One club has one, and whether somebody owes at all needs none.
    assert!(count(&format!("scope=club:{club}&where=owes:over:100")).await > 0);
    assert!(count("where=owes:empty:no").await >= dollars);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_is_in_the_list_with_the_change(pool: PgPool) {
    let (app, boss) = filled(&pool).await;
    let who = async |sql: &str| asked(&pool, sql).await[0];
    let one = who("SELECT id FROM people.person WHERE merged_into IS NULL ORDER BY id LIMIT 1").await;
    let found = async |query: &str| ids(&page(&boss, "people", query).await);
    let run = async |sql: String| sqlx::raw_sql(AssertSqlSafe(sql)).execute(&pool).await.map(|_| ());

    assert!(found("search=zebulon").await.is_empty());
    run(format!("UPDATE people.person SET first_name = 'Zebulon', birth_date = '1931-05-06' WHERE id = '{one}'")).await.unwrap();
    assert_eq!(found("search=zebulon").await, [one]);
    assert_eq!(found("where=age:over:94&search=zebulon").await, [one]);
    // A phone number is found however it is written.
    run(format!("INSERT INTO people.person_contact (id, person_id, kind, value) VALUES (gen_random_uuid(), '{one}', 'phone', '+12128430177')")).await.unwrap();
    for phone in ["(212)%20843-0177", "212.843.0177", "%2B12128430177", "8430177"] {
        assert_eq!(found(&format!("search={phone}")).await, [one], "{phone}");
    }
    run(format!("INSERT INTO people.person_external_ref (id, person_id, system, value) VALUES (gen_random_uuid(), '{one}', 'old', 'QX-100-200')"))
        .await
        .unwrap();
    for number in ["qx-100-200", "qx100200", "x-100-2"] {
        assert_eq!(found(&format!("search={number}")).await, [one], "{number}");
    }
    run(format!("UPDATE people.person_contact SET ended_at = now() WHERE person_id = '{one}'")).await.unwrap();
    assert!(found("search=8430177").await.is_empty());

    // The rest of what a row is made of, each in a transaction of its own, and the list right after each.
    let payer = who("SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.state = 'active' AND a.person_id IS NOT NULL ORDER BY m.id LIMIT 1").await;
    let account = who(&format!("SELECT account_id FROM memberships.membership WHERE id = '{payer}'")).await;
    let other =
        who(&format!("SELECT id FROM catalog.plan WHERE id <> (SELECT plan_id FROM memberships.membership WHERE id = '{payer}') ORDER BY id LIMIT 1")).await;
    let child = who("SELECT to_person_id FROM people.relationship WHERE 'sign_for' = ANY(rights) ORDER BY 1 LIMIT 1").await;
    for (change, sql) in [
        format!("UPDATE memberships.membership SET state = 'frozen' WHERE id = '{payer}'"),
        format!("UPDATE memberships.membership SET plan_id = '{other}' WHERE id = '{payer}'"),
        format!("UPDATE memberships.membership_person SET ends_on = greatest(starts_on, current_date) WHERE membership_id = '{payer}'"),
        format!("UPDATE billing.payment_method SET is_default = false WHERE account_id = '{account}'"),
        format!("DELETE FROM people.relationship WHERE to_person_id = '{child}'"),
        format!("UPDATE people.person SET status = 'closed' WHERE id = '{child}'"),
        format!("UPDATE memberships.membership_price_line SET amount_minor = 0 WHERE membership_id = '{payer}'"),
        "UPDATE catalog.plan SET billing_cadence = 'once' WHERE billing_cadence = 'monthly'".into(),
        format!("UPDATE billing.account SET collect = 'invoice', terms_days = 30 WHERE id = '{account}'"),
        format!("UPDATE people.person SET home_club_id = NULL, joined_on = NULL WHERE id = '{one}'"),
        "UPDATE people.company_employee SET left_on = greatest(added_on, current_date) WHERE id = (SELECT id FROM people.company_employee WHERE left_on IS NULL ORDER BY id LIMIT 1)".into(),
    ]
    .into_iter()
    .enumerate()
    {
        run(sql).await.unwrap_or_else(|e| panic!("change {change}: {e}"));
        assert_eq!(off(&pool).await, 0, "change {change}");
    }
    // Two become one, and the other one is gone from the list.
    run("INSERT INTO people.person (id, first_name, last_name) SELECT gen_random_uuid(), 'Wilhelmina', 'Twice' FROM generate_series(1, 2)".into())
        .await
        .unwrap();
    let two: Vec<(Uuid, i32)> =
        sqlx::query_as("SELECT p.id, p.version FROM people.person p WHERE last_name = 'Twice' ORDER BY p.id").fetch_all(&pool).await.unwrap();
    let merged = boss
        .send(
            "POST",
            &format!("/v1/people/{}/merge", two[0].0),
            Some(two[0].1.into()),
            Some(json!({ "other_id": two[1].0, "other_version": two[1].1, "reason": "The same person twice." })),
        )
        .await;
    assert_eq!(merged.status, 200, "{}", merged.body);
    assert_eq!(found(&format!("where=id:any:{},{}", two[0].0, two[1].0)).await, [two[0].0]);
    assert_eq!(off(&pool).await, 0);

    // Somebody else holds the row for too long: what was changed stays, and the list has it a moment later.
    let mut slow = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM people.listed WHERE id = $1 FOR UPDATE").bind(one).execute(&mut *slow).await.unwrap();
    run(format!("UPDATE people.person SET first_name = 'Ottoline' WHERE id = '{one}'")).await.unwrap();
    slow.rollback().await.unwrap();
    assert!(found("search=ottoline").await.is_empty());
    people_find::later(&app).await.unwrap();
    assert_eq!(found("search=ottoline").await, [one]);
    assert_eq!(off(&pool).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_changes_at_once_are_both_in_the_list(pool: PgPool) {
    let (_, _) = filled(&pool).await;
    let who = asked(&pool, "SELECT id FROM people.person WHERE merged_into IS NULL ORDER BY id LIMIT 40").await;
    let change = |turn: usize| {
        let (pool, mut who) = (pool.clone(), who.clone());
        if turn % 2 == 1 {
            who.reverse();
        }
        async move {
            let mut tx = pool.begin().await.unwrap();
            for id in &who {
                sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value) VALUES (gen_random_uuid(), $1, 'email', $2)")
                    .bind(id)
                    .bind(format!("turn{turn}@example.com"))
                    .execute(&mut *tx)
                    .await
                    .unwrap();
            }
            tx.commit().await.unwrap();
        }
    };
    tokio::join!(change(0), change(1), change(2), change(3));
    assert_eq!(off(&pool).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_with_one_club_sees_its_members_and_what_they_owe_there(pool: PgPool) {
    let (app, boss) = filled(&pool).await;
    let club = busiest(&pool).await;
    let manager = Browser::staff(&app, "manager@example.com", &[("Club manager", Some(vec![club]))]).await;
    let theirs = asked(
        &pool,
        &format!("SELECT p.id FROM people.person p WHERE p.merged_into IS NULL AND people.at_clubs(p.id, ARRAY['{club}']::uuid[]) ORDER BY {NAME}"),
    )
    .await;
    assert_eq!(all(&manager, "people", "").await, theirs);
    // Many clubs are asked for in another way, with the same answer. The others have nobody.
    let mut clubs: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO platform.club (id, name, time_zone, currency, country)
         SELECT gen_random_uuid(), 'Empty ' || n, time_zone, currency, country FROM platform.club, generate_series(1, 60) n WHERE id = $1 RETURNING id",
    )
    .bind(club)
    .fetch_all(&pool)
    .await
    .unwrap();
    clubs.push(club);
    let region: Uuid =
        sqlx::query_scalar("INSERT INTO platform.region (id, name) VALUES (gen_random_uuid(), 'Everywhere here') RETURNING id").fetch_one(&pool).await.unwrap();
    sqlx::query("INSERT INTO platform.club_region (club_id, region_id) SELECT unnest($1::uuid[]), $2 ON CONFLICT (club_id) DO UPDATE SET region_id = excluded.region_id")
        .bind(&clubs)
        .bind(region)
        .execute(&pool)
        .await
        .unwrap();
    let of_many = Browser::staff(&app, "of.many@example.com", &[("Club manager", Some(clubs))]).await;
    assert_eq!(all(&of_many, "people", "").await, theirs);
    for query in ["search=mo", "sort=-owes", "sort=-joined", "where=status:any:active", "where=needs:empty:no"] {
        assert_eq!(all(&of_many, "people", query).await, all(&manager, "people", query).await, "{query}");
        let (many, one) = (format!("scope=region:{region}&{query}"), format!("scope=club:{club}&{query}"));
        assert_eq!(all(&boss, "people", &many).await, all(&boss, "people", &one).await, "{query}");
        let marks = async |who: &Browser| {
            who.get(&format!("/v1/people/marks?{query}")).await.body["marks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| (m["position"].clone(), m["value"].clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(marks(&of_many).await, marks(&manager).await, "{query}");
    }
    for standing in ["active", "ended", "none", "no_guardian", "no_payment_method"] {
        let path = format!("/v1/people?standing={standing}");
        assert_eq!(of_many.get(&path).await.body, manager.get(&path).await.body, "{standing}");
    }
    let everyone = all(&boss, "people", "").await;
    assert!(theirs.len() < everyone.len(), "somebody has nothing to do with this club");
    let other = everyone.iter().find(|p| !theirs.contains(p)).unwrap();
    assert!(ids(&page(&manager, "people", &format!("where=id:any:{other}")).await).is_empty());
    assert_eq!(manager.get(&format!("/v1/find/people?ids={other}")).await.body["rows"], json!([]));
    let at = payers(&format!("a.club_id = '{club}'"));
    let owing = asked(&pool, &format!("SELECT id FROM {at} x GROUP BY 1 ORDER BY sum(owes) DESC, 1 DESC")).await;
    assert_eq!(all(&manager, "unpaid", "").await, owing);
    let sum = number(&pool, &format!("SELECT sum(owes)::bigint FROM {at} x")).await;
    assert_eq!(page(&manager, "unpaid", "").await["sums"]["owes_minor"][0]["amount_minor"], sum);
    // What is owed is not for everybody who may see the members.
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Greeter', '{people.read,content.read}')").execute(&pool).await.unwrap();
    let greeter = Browser::staff(&app, "greeter@example.com", &[("Greeter", Some(vec![club]))]).await;
    assert_eq!(greeter.get("/v1/unpaid/page").await.status, 403);
    assert_eq!(all(&greeter, "people", "").await, theirs);
    let rows = page(&greeter, "people", "limit=200").await["rows"].clone();
    assert!(rows.as_array().unwrap().iter().all(|r| r["owes_minor"].is_null() && r["needs"] != "way_to_pay"), "{rows}");
    for asks in [
        "sort=-owes",
        "sort=name,owes",
        "where=owes:empty:no",
        "where=way_to_pay:any:none",
        "where=billing:any:waits",
        "where=needs:any:guardian,way_to_pay",
        "where=currency:any:USD",
    ] {
        for part in ["page", "marks"] {
            assert_eq!(greeter.get(&format!("/v1/people/{part}?{asks}")).await.status, 403, "{part} {asks}");
        }
    }
    for (who, needs) in [(&greeter, "guardian,nobody_covered,no_end"), (&manager, "guardian,nobody_covered,no_end,way_to_pay")] {
        assert_eq!(all(who, "people", "where=needs:empty:no").await, all(who, "people", &format!("where=needs:any:{needs}")).await, "{needs}");
    }
    assert_eq!(greeter.get("/v1/find/companies").await.status, 403);
    // Somebody who reads the bills of one of their two clubs learns what is owed there, and nothing of the other.
    let second: Uuid =
        sqlx::query_scalar("SELECT club_id FROM billing.owing WHERE open_minor > 0 AND club_id <> $1 GROUP BY 1 ORDER BY count(*) DESC, 1 LIMIT 1")
            .bind(club)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Biller', '{people.read,billing.read}')").execute(&pool).await.unwrap();
    let both = Browser::staff(&app, "both@example.com", &[("Greeter", Some(vec![second])), ("Biller", Some(vec![club]))]).await;
    // The list of members has the people of them.
    let people = OWES.replace("CLUB", &format!("a.club_id = '{club}'"));
    let owing = asked(&pool, &format!("SELECT person_id FROM {people} x GROUP BY 1 ORDER BY sum(owes) DESC, 1 DESC")).await;
    assert_eq!(all(&both, "people", "sort=-owes&where=owes:empty:no").await, owing);
    let only = page(&both, "people", "limit=200&sort=-owes&where=owes:empty:no").await;
    assert_eq!(only["rows"], page(&manager, "people", "limit=200&sort=-owes&where=owes:empty:no").await["rows"]);
    let there = page(&both, "people", &format!("limit=200&scope=club:{second}")).await;
    assert!(there["rows"].as_array().unwrap().iter().all(|r| r["owes_minor"].is_null()));
    assert_eq!(both.get(&format!("/v1/people/page?scope=club:{second}&where=owes:empty:no")).await.status, 403);
    let plans = page(&greeter, "content", "where=kind:any:plan").await;
    assert!(plans["rows"].as_array().unwrap().iter().all(|r| r["billed_minor"].is_null()), "no amount without the billing");
    assert_eq!(greeter.get("/v1/content/page?sort=-billed").await.status, 422);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn plans_say_what_they_cost_and_what_hangs_on_them(pool: PgPool) {
    let (app, boss) = filled(&pool).await;
    let club = busiest(&pool).await;
    const BILLED: &str = "SELECT coalesce(sum(CASE p.billing_cadence WHEN 'monthly' THEN x.amount_minor WHEN 'yearly' THEN x.amount_minor / 12.0 ELSE 0 END) FILTER (WHERE m.state = 'active'), 0)::bigint
      FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id LEFT JOIN memberships.prices_on(NULL, platform.today(NULL)) x ON x.membership_id = m.id
      WHERE m.state IN ('active', 'frozen')";
    let same = async || {
        for (scope, only) in [(String::new(), "true".to_string()), (format!("scope=club:{club}"), format!("m.club_id = '{club}'"))] {
            let plans = page(&boss, "content", &format!("limit=200&where=kind:any:plan&{scope}")).await;
            let rows = plans["rows"].as_array().unwrap();
            assert!(rows.len() > 2);
            for r in rows {
                let its = format!("m.plan_id = '{}' AND {only}", r["id"].as_str().unwrap());
                let members = number(&pool, &format!("SELECT count(*) FROM memberships.membership m WHERE m.state IN ('active', 'frozen') AND {its}")).await;
                // One club goes by its own day, and all of them by the day that each has reached.
                let billed = if only == "true" { BILLED.to_string() } else { BILLED.replace("today(NULL)", &format!("today('{club}')")) };
                let billed = number(&pool, &format!("{billed} AND {its}")).await;
                assert_eq!(r["members"], members, "{r}");
                assert!((r["billed_minor"].as_i64().unwrap() - billed).abs() <= 3, "{billed}: {r}");
            }
        }
    };
    same().await;
    let priced = page(&boss, "content", "where=kind:any:plan&where=price:over:0&sort=-price").await;
    assert!(priced["total"]["count"].as_i64().unwrap() > 0);
    // Counted ahead and counted at once say the same, also after a change that nobody has counted yet.
    harbor::plan_find::keep_counts(&app).await.unwrap();
    same().await;
    let one = asked(&pool, "SELECT id FROM memberships.membership WHERE state = 'active' ORDER BY id LIMIT 1").await[0];
    sqlx::query("UPDATE memberships.membership SET state = 'frozen' WHERE id = $1").bind(one).execute(&pool).await.unwrap();
    same().await;
    sqlx::query("UPDATE memberships.membership_price_line SET amount_minor = amount_minor + 1200 WHERE membership_id = $1")
        .bind(one)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE memberships.membership SET state = 'active' WHERE id = $1").bind(one).execute(&pool).await.unwrap();
    same().await;
    // A price that ended yesterday counts today for nobody, though nothing was changed.
    harbor::plan_find::keep_counts(&app).await.unwrap();
    sqlx::query("UPDATE catalog.plan_count SET month_minor = month_minor + 1").execute(&pool).await.unwrap();
    sqlx::query("UPDATE catalog.plan_counted SET until = platform.today(NULL) - 1").execute(&pool).await.unwrap();
    same().await;
    assert_eq!(boss.get("/v1/find/plans?search=a").await.status, 200);
    let clubs = boss.get("/v1/find/clubs?search=tidewater").await.body;
    assert!(clubs["rows"].as_array().unwrap().len() > 1);
    assert_eq!(boss.get("/v1/find/companies").await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_standing_finds_whom_the_tables_say(pool: PgPool) {
    let (app, boss) = filled(&pool).await;
    let club = busiest(&pool).await;
    let manager = Browser::staff(&app, "manager@example.com", &[("Club manager", Some(vec![club]))]).await;
    // A membership that nobody is on any more. Whoever was on it is not the one who pays.
    let alone = asked(
        &pool,
        "SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.state = 'active' AND a.person_id IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM memberships.membership_person WHERE membership_id = m.id AND person_id = a.person_id) ORDER BY m.id LIMIT 1",
    )
    .await[0];
    sqlx::query("DELETE FROM memberships.membership_person WHERE membership_id = $1").bind(alone).execute(&pool).await.unwrap();
    // Frozen, and nothing says until when.
    sqlx::query("UPDATE memberships.membership SET state = 'frozen' WHERE id = (SELECT id FROM memberships.membership WHERE state = 'active' AND id <> $1 ORDER BY id LIMIT 1)")
        .bind(alone)
        .execute(&pool)
        .await
        .unwrap();
    let pays = |only: &str| {
        format!(
            "p.id IN (SELECT a.person_id FROM billing.account a JOIN memberships.membership m ON m.account_id = a.id JOIN catalog.plan l ON l.id = m.plan_id WHERE {only})"
        )
    };
    for (standing, only) in [
        ("active", format!("{HAS} m.state = 'active')")),
        ("frozen", format!("{HAS} m.state = 'frozen')")),
        ("pending", format!("{HAS} m.state = 'pending')")),
        ("ended", format!("{HAS} m.state = 'ended')")),
        ("none", format!("NOT {HAS} true)")),
        ("ending_soon", pays("m.state = 'active' AND m.ends_on BETWEEN platform.today(NULL) AND platform.today(NULL) + 30")),
        ("nobody_covered", pays("m.state IN ('active', 'frozen') AND NOT EXISTS (SELECT 1 FROM memberships.membership_person WHERE membership_id = m.id)")),
        (
            "no_payment_method",
            pays(
                "m.state = 'active' AND l.billing_cadence <> 'once' AND NOT EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = a.id AND is_default)
                 AND memberships.ever_costs(m.id)",
            ),
        ),
        (
            "no_guardian",
            "p.status = 'active' AND p.birth_date > platform.today(NULL) - interval '18 years' AND NOT EXISTS (SELECT 1 FROM people.relationship
               WHERE to_person_id = p.id AND 'sign_for' = ANY(rights) AND (ends_on IS NULL OR ends_on >= platform.today(NULL)))"
                .into(),
        ),
        ("endless_freeze", "p.id IN (SELECT person_id FROM memberships.endless_freeze)".into()),
        ("owes", format!("p.id IN (SELECT person_id FROM {} x)", OWES.replace("CLUB", "true"))),
    ] {
        for (who, query, at) in [
            (&boss, String::new(), "true".to_string()),
            (&boss, format!("&club_id={club}"), format!("p.home_club_id = '{club}'")),
            (&manager, String::new(), format!("people.at_clubs(p.id, ARRAY['{club}']::uuid[])")),
        ] {
            let there = format!("p.id IN (SELECT person_id FROM {} x)", OWES.replace("CLUB", &format!("a.club_id = '{club}'")));
            let only = if standing == "owes" && at != "true" { there } else { format!("{only} AND {at}") };
            // Somebody asks for one club, so its own day counts.
            let only = if standing == "ending_soon" && !query.is_empty() { only.replace("today(NULL)", &format!("today('{club}')")) } else { only };
            let want = asked(&pool, &format!("SELECT p.id FROM people.person p WHERE p.merged_into IS NULL AND {only} ORDER BY {NAME}")).await;
            let mut found = Vec::new();
            let mut after = String::new();
            loop {
                let page = who.get(&format!("/v1/people?limit=200&standing={standing}{query}{after}")).await.body;
                assert_eq!(page["count"], want.len().min(1000), "{standing} {query}");
                found.extend(page["people"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().parse::<Uuid>().unwrap()));
                let Some(next) = page["next"].as_str() else { break };
                after = format!("&after={next}");
            }
            assert_eq!(found, want, "{standing} {query}");
            assert!(!want.is_empty() || at != "true" || standing == "pending", "{standing} finds nobody");
        }
    }
    // The number of the front page and the list behind it are one count.
    for (needs, standing) in
        [("way_to_pay", "no_payment_method"), ("guardian", "no_guardian"), ("nobody_covered", "nobody_covered"), ("no_end", "endless_freeze")]
    {
        let list = all(&boss, "people", &format!("where=needs:any:{needs}")).await;
        let before = boss.get(&format!("/v1/people?limit=200&standing={standing}")).await.body;
        assert_eq!(json!(list.len()), before["count"], "{needs}");
        assert!(!list.is_empty(), "{needs}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_large_organization_is_whole_and_its_lists_are_right(pool: PgPool) {
    let app = app(pool.clone());
    demo::large(&pool, 3_000).await.unwrap();
    assert_eq!(off(&pool).await, 0);
    assert!(demo::large(&pool, 10).await.unwrap_err().to_string().contains("empty"));
    let (token, _) = harbor::auth::sign_in_link(&pool, "staff1@tidewater.example.com", "").await.unwrap();
    assert!(!token.is_empty());
    let boss = Browser::staff(&app, "boss@example.com", &[("Administrator", None)]).await;
    for list in ["people", "unpaid", "content", "staff", "instructors"] {
        assert!(page(&boss, list, "").await["total"]["count"].as_i64().unwrap() > 50, "{list}");
    }
    // Four countries, so a price is asked for in one currency.
    assert_eq!(boss.get("/v1/content/page?where=price:over:100").await.status, 422);
    let plans = page(&boss, "content", "where=kind:any:plan&where=price:over:100&where=currency:any:EUR").await;
    assert!(plans["rows"].as_array().unwrap().iter().all(|r| r["currency"] == "EUR"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn records_of_every_kind_are_found_by_what_they_say(pool: PgPool) {
    let (_, boss) = filled(&pool).await;
    let club = busiest(&pool).await;
    let rows = |p: &Value| p["rows"].as_array().unwrap().clone();
    let every = all(&boss, "content", "").await;
    // A draft that was thrown away before anybody published it is no record any more.
    let written = "SELECT count(*) FROM catalog.item i WHERE EXISTS (SELECT 1 FROM catalog.draft WHERE item_id = i.id) OR EXISTS (SELECT 1 FROM catalog.version WHERE item_id = i.id)";
    assert_eq!(every.len() as i64, number(&pool, written).await, "a record is one row");
    assert_eq!(every.iter().collect::<BTreeSet<_>>().len(), every.len());
    // A price is called after what it is for, and says its own amount.
    let price = &rows(&page(&boss, "content", "where=kind:any:price&where=state:any:live&sort=-price&limit=1").await)[0];
    let its =
        "(SELECT v.body FROM catalog.standing_version v WHERE v.item_id = 'ID' ORDER BY number DESC LIMIT 1)".replace("ID", price["id"].as_str().unwrap());
    assert_eq!(price["amount_minor"], number(&pool, &format!("SELECT ({its} -> 'amount' ->> 'amount_minor')::bigint")).await);
    let product: String = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT v.body ->> 'name' FROM catalog.standing_version v WHERE v.item_id::text = coalesce({its} -> 'product' ->> 0, {its} ->> 'product') ORDER BY number DESC LIMIT 1"
    )))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(price["name"].as_str().unwrap().starts_with(&product), "a price is called after its product");
    // At one club there is what is for that club or for every club.
    let here = page(&boss, "content", &format!("scope=club:{club}&limit=200&where=kind:any:price&where=state:any:live")).await;
    assert_eq!(
        here["total"]["count"],
        number(
            &pool,
            &format!(
                "SELECT count(*) FROM (SELECT DISTINCT ON (item_id) clubs, retires FROM catalog.standing_version WHERE kind = 'price' AND (starts_on IS NULL OR starts_on <= platform.today(NULL))
                   ORDER BY item_id, starts_on DESC NULLS LAST, number DESC) n WHERE NOT retires AND (cardinality(clubs) = 0 OR '{club}' = ANY(clubs))"
            )
        )
        .await
    );
    // A draft is its own state, and beside what is live it says so.
    let made = boss.post("/v1/content", json!({ "kind": "retail", "values": { "name": "Towel left behind" } })).await;
    assert!(made.status.is_success(), "{}", made.body);
    let draft = rows(&page(&boss, "content", "search=towel+left").await);
    assert_eq!((draft.len(), &draft[0]["state"], &draft[0]["draft"], &draft[0]["amount_minor"]), (1, &json!("draft"), &json!("writing"), &Value::Null));
    assert_eq!(boss.get("/v1/content/page?where=kind:any:nothing").await.status, 422);
    assert_eq!(boss.get("/v1/content/marks?where=kind:any:price").await.status, 200);

    // The hours of the clubs: one row a club, whoever wrote them.
    let hours = page(&boss, "club-hours", "limit=200").await;
    assert_eq!(rows(&hours).len() as i64, number(&pool, "SELECT count(*) FROM platform.club WHERE state <> 'closed'").await);
    let set = rows(&page(&boss, "club-hours", "limit=200&where=set:is:yes").await);
    assert!(!set.is_empty() && set.iter().all(|r| r["live"] == true && r["phone"].is_string()), "hours that are set, each with a phone");
    assert!(
        set[0]["week"].as_array().unwrap().iter().all(|w| w["opens"].is_string() && !w["days"].as_array().unwrap().is_empty()),
        "each line of a week has its days"
    );
    let days: Vec<&str> = set[0]["ahead"].as_array().unwrap().iter().map(|d| d["on"].as_str().unwrap()).collect();
    assert!(days.is_sorted(), "{days:?}");
    assert_eq!(boss.get("/v1/club-hours/marks").await.status, 200);
}

/// A product has one row, and its price at each club is the one somebody joining there pays.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn prices_say_which_clubs_have_none(pool: PgPool) {
    let (_, boss) = filled(&pool).await;
    let rows = page(&boss, "prices", "limit=200").await["rows"].as_array().unwrap().clone();
    let clubs: Vec<Uuid> = asked(&pool, "SELECT id FROM platform.club WHERE state <> 'closed' ORDER BY id").await;
    let mut db = pool.acquire().await.unwrap();
    let mut seen = 0;
    for row in &rows {
        let id: Uuid = row["id"].as_str().unwrap().parse().unwrap();
        let each = boss.get(&format!("/v1/content/{id}/prices")).await;
        assert_eq!(each.status, 200, "{}", each.body);
        let each = each.body.as_array().unwrap().clone();
        let paid: Vec<i64> = each.iter().filter_map(|c| c["amount_minor"].as_i64()).collect();
        assert_eq!((row["clubs"].as_u64(), row["missing"].as_u64()), (Some(paid.len() as u64), Some((each.len() - paid.len()) as u64)), "{row}");
        assert_eq!((row["lowest_minor"].as_i64(), row["highest_minor"].as_i64()), (paid.iter().min().copied(), paid.iter().max().copied()), "{row}");
        for club in &clubs {
            let on = sqlx::query_scalar("SELECT platform.today($1)").bind(club).fetch_one(&mut *db).await.unwrap();
            let shelf = harbor::catalog::Shelf::load(&mut db, *club, on).await.unwrap();
            if shelf.item(id).is_none() {
                continue;
            }
            let its = each.iter().find(|c| c["club_id"] == club.to_string()).unwrap();
            assert_eq!(its["price_id"].as_str().map(String::from), shelf.standing_price(id).map(|p| p.item_id.to_string()), "{its}");
            seen += 1;
        }
    }
    assert!(seen > clubs.len());
    // Something sold nowhere yet at a price is the row to look for before a sale fails.
    let made = boss.post("/v1/content", json!({ "kind": "retail", "values": { "name": "Swim cap" } })).await;
    assert!(made.status.is_success(), "{}", made.body);
    sqlx::query("ALTER TABLE catalog.version DISABLE TRIGGER USER").execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO catalog.version (id, item_id, number, title, body, starts_on, origin, written_by, published_by)
         SELECT gen_random_uuid(), i.id, 1, 'Swim cap', '{\"name\": \"Swim cap\"}', '2020-01-01', 'harbor', '[]', '{}' FROM catalog.draft d JOIN catalog.item i ON i.id = d.item_id WHERE d.title = 'Swim cap'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let bare = page(&boss, "prices", "where=missing:over:0").await;
    let cap = &bare["rows"].as_array().unwrap()[0];
    assert_eq!(
        (&cap["name"], &cap["clubs"], cap["missing"].as_u64(), &cap["lowest_minor"]),
        (&json!("Swim cap"), &json!(0), Some(clubs.len() as u64), &Value::Null)
    );
    assert_eq!(boss.get(&format!("/v1/content/{}/prices", Uuid::nil())).await.status, 404);
    assert_eq!(boss.get("/v1/prices/marks").await.status, 200);
}

/// Where Harbor bills nobody, it says who does in place of nothing, and such clubs come last whichever way the list goes. Money that
/// is open in Harbor is always there: where it bills some members already, and at a club that went back.
async fn who_bills(pool: &PgPool, boss: &Browser, clubs: &[Value]) {
    let id = |c: &Value| c["id"].as_str().unwrap().to_string();
    let (mixed, back) = (id(&clubs[0]), id(&clubs[1]));
    assert!(clubs[1]["overdue_minor"].as_i64() > Some(0), "{}", clubs[1]);
    let (moving, silent) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    let (theirs, unsure, membership, before): (Uuid, Uuid, Uuid, i64) = sqlx::query_as(
        "WITH one AS (SELECT a.person_id, (array_agg(m.id))[1] AS membership, max(l.amount_minor) AS price, row_number() OVER (ORDER BY a.person_id) AS n FROM billing.account a
           JOIN memberships.membership m ON m.account_id = a.id JOIN catalog.plan p ON p.id = m.plan_id JOIN memberships.membership_price_line l ON l.membership_id = m.id
           WHERE a.club_id = $1 AND a.person_id IS NOT NULL GROUP BY a.person_id
           HAVING count(*) = 1 AND bool_and(m.state = 'active' AND p.billing_cadence = 'monthly' AND l.starts_on <= current_date - 1 AND l.ends_on IS NULL AND l.amount_minor > 0 AND l.reason = 'imported')
             AND NOT EXISTS (SELECT 1 FROM memberships.membership_start s JOIN memberships.membership b ON b.id = s.membership_id JOIN billing.account o ON o.id = b.account_id WHERE o.person_id = a.person_id))
         SELECT x.person_id, y.person_id, x.membership, x.price FROM one x JOIN one y ON x.n = 1 AND y.n = 2",
    )
    .bind(mixed.parse::<Uuid>().unwrap())
    .fetch_one(pool)
    .await
    .unwrap();
    // It came with another price from yesterday on, and that is the one Harbor bills.
    let price = before + 700;
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO memberships.brought_price (id, membership_id, amount_minor, starts_on) VALUES (gen_random_uuid(), '{membership}', {price}, current_date - 1);
         INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('{moving}', 'Saltmarsh Moving', 'America/New_York', 'USD', 'US'), ('{silent}', 'Saltmarsh Silent', 'America/New_York', 'USD', 'US');
         INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), c, 'payments', 'there' FROM unnest('{{{moving},{silent},{mixed},{back}}}'::uuid[]) c;
         INSERT INTO platform.move (id, name, club_id, source, size, switch_on, billing_day) SELECT c, 'Moving', c, 'old-books', 'small', '2030-01-01', 1 FROM unnest('{{{moving},{mixed},{back}}}'::uuid[]) c;
         INSERT INTO platform.move_turn (id, move_id, what, name, state, snapshot_key, started_by, switched_at, returned_at) VALUES
           ('{mixed}', '{mixed}', 'people', 'First', 'switched', 'none', '{{}}', now() - interval '9 days', NULL),
           ('{back}', '{back}', 'people', 'First', 'back', 'none', '{{}}', now() - interval '9 days', now() - interval '1 day');
         INSERT INTO platform.person_here (turn_id, person_id, club_id, since, charge_from, ended_at) VALUES
           ('{mixed}', '{theirs}', '{mixed}', now() - interval '9 days', now() - interval '8 days', NULL),
           ('{mixed}', '{unsure}', '{mixed}', now() - interval '9 days', NULL, NULL),
           ('{back}', '{theirs}', '{back}', now() - interval '9 days', now() - interval '8 days', now() - interval '1 day')"
    )))
    .execute(pool)
    .await
    .unwrap();
    for by in ["overdue", "-overdue", "monthly", "-monthly", "owing", "-owing"] {
        let rows = page(boss, "clubs", &format!("sort={by}&limit=200")).await["rows"].as_array().unwrap().clone();
        let mut last = BTreeSet::from([moving.clone(), silent.clone()]);
        if by.ends_with("monthly") {
            last.insert(back.clone());
        }
        assert_eq!(rows[rows.len() - last.len()..].iter().map(id).collect::<BTreeSet<_>>(), last, "{by}");
        for c in &rows {
            let before = clubs.iter().find(|b| b["id"] == c["id"]);
            let (who, monthly) = match id(c) {
                at if at == moving => ("other_system", Value::Null),
                at if at == silent => ("nobody_said", Value::Null),
                at if at == back => ("other_system", Value::Null),
                at if at == mixed => ("some_members", json!(price)),
                _ => ("harbor", before.unwrap()["monthly_minor"].clone()),
            };
            assert_eq!((&c["billed_by"], &c["monthly_minor"]), (&json!(who), &monthly), "{by}: {c}");
            for what in ["overdue_minor", "owing"] {
                assert_eq!(c[what], before.map_or(Value::Null, |b| b[what].clone()), "{by} {what}: {c}");
            }
        }
    }
    let most = page(boss, "clubs", "sort=-overdue&limit=1").await;
    assert_eq!(most["rows"][0]["id"], mixed, "it stands by its amount");
    // Read in pages of one, every club comes once.
    let (mut after, mut seen) = (String::new(), Vec::new());
    loop {
        let one = page(boss, "clubs", &format!("sort=-overdue&limit=1{after}")).await;
        seen.extend(one["rows"].as_array().unwrap().iter().map(id));
        let Some(next) = one["next"].as_str() else { break };
        after = format!("&after={next}");
    }
    assert_eq!((seen.len(), seen.iter().collect::<BTreeSet<_>>().len()), (clubs.len() + 2, clubs.len() + 2));
    let today = boss.get("/v1/overview").await.body;
    for c in today["clubs"].as_array().unwrap() {
        assert_eq!(c["monthly_minor"].is_null(), [&moving, &silent, &back].contains(&&id(c)), "{c}");
        if id(c) == mixed {
            assert_eq!(c["monthly_minor"], price, "{c}");
        }
    }
    sqlx::raw_sql(AssertSqlSafe(format!(
        "DELETE FROM platform.person_here; DELETE FROM platform.move_turn; DELETE FROM platform.move; DELETE FROM platform.run_by WHERE area = 'payments'; DELETE FROM memberships.brought_price WHERE membership_id = '{membership}'; DELETE FROM platform.club WHERE id IN ('{moving}', '{silent}')"
    )))
    .execute(pool)
    .await
    .unwrap();
}

/// The clubs, their invoices and the companies say the same as the tables, and only what somebody may see.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn clubs_invoices_and_companies_say_what_the_tables_say(pool: PgPool) {
    let (app, boss) = filled(&pool).await;
    // The demo has overdue amounts from the start at the club that asks about them at the door.
    let door = "SELECT count(*) FROM billing.account a JOIN access.club_rule r ON r.club_id = a.club_id AND r.owes_limit_minor = 0 WHERE billing.overdue(a.id, billing.late_since(a.id, platform.today(a.club_id), 0)) > 0";
    assert!(number(&pool, door).await > 0);
    some_late(&pool).await;
    sqlx::query("DELETE FROM platform.run_by WHERE area = 'payments'").execute(&pool).await.unwrap();
    // One club bills in another currency, and owes more than all others in its numbers.
    let other: Uuid = sqlx::query_scalar(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), 'Tidewater Quay', 'Europe/London', 'GBP', 'GB') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let clubs = page(&boss, "clubs", "sort=-overdue&limit=200").await["rows"].as_array().unwrap().clone();
    assert_eq!(clubs.last().unwrap()["id"], other.to_string(), "the currency few clubs use comes last");
    let of = |c: &Value, what: &str| c[what].as_i64().unwrap();
    let usual: Vec<i64> = clubs.iter().filter(|c| c["currency"] != "GBP").map(|c| of(c, "overdue_minor")).collect();
    assert!(usual.is_sorted_by(|a, b| a >= b) && usual[0] > 0, "{usual:?}");
    for c in &clubs {
        let at = c["id"].as_str().unwrap();
        let late = format!("SELECT coalesce(sum(billing.overdue(a.id, platform.today(NULL))), 0)::bigint FROM billing.account a WHERE a.club_id = '{at}'");
        assert_eq!(of(c, "overdue_minor"), number(&pool, &late).await, "{c}");
        assert_eq!(of(c, "active"), number(&pool, &format!("SELECT count(*) FROM memberships.membership WHERE state = 'active' AND club_id = '{at}'")).await);
        let owing = format!("SELECT count(DISTINCT coalesce(person_id, company_id)) FROM billing.owing WHERE open_minor > 0 AND club_id = '{at}'");
        assert_eq!(of(c, "owing"), number(&pool, &owing).await, "{c}");
        // Each number is the one that is found where it leads.
        for (what, list) in
            [("owing", format!("unpaid/page?scope=club:{at}")), ("no_way_to_pay", format!("people/page?where=needs:any:way_to_pay&where=club_id:any:{at}"))]
        {
            let found = boss.get(&format!("/v1/{list}")).await.body;
            assert_eq!(found["total"], json!({ "count": of(c, what), "exact": true }), "{what} {at}");
        }
    }

    // A balance that came along from the system before has no bill in Harbor, and is due all the same.
    let along = "SELECT count(*) FROM billing.owing w WHERE w.open_minor > 0 AND NOT EXISTS (SELECT 1 FROM billing.invoice_standing s WHERE s.account_id = w.account_id AND s.open_minor > 0)";
    assert!(number(&pool, along).await > 0);
    who_bills(&pool, &boss, &clubs).await;

    let states = [
        ("paid,written_off", "i.kind = 'invoice' AND s.open_minor = 0 AND s.credited_minor < i.total_minor"),
        (
            "paid",
            "i.kind = 'invoice' AND s.open_minor = 0 AND s.credited_minor < i.total_minor AND i.id NOT IN (SELECT invoice_id FROM billing.settlement WHERE kind = 'write_off')",
        ),
        ("written_off", "i.id IN (SELECT invoice_id FROM billing.settlement WHERE kind = 'write_off') AND s.open_minor = 0"),
        ("credited", "i.kind = 'invoice' AND s.credited_minor = i.total_minor"),
        ("credit_note", "i.kind = 'credit_note'"),
        ("open,overdue", "s.open_minor > 0 AND EXISTS (SELECT 1 FROM billing.owing w WHERE w.account_id = i.account_id AND w.open_minor > 0)"),
    ];
    for (state, sql) in states {
        let from = format!("FROM billing.invoice i LEFT JOIN billing.invoice_standing s ON s.id = i.id WHERE {sql}");
        let some = page(&boss, "invoices", &format!("where=status:any:{state}")).await;
        assert_eq!(some["total"], json!({ "count": number(&pool, &format!("SELECT count(*) {from}")).await, "exact": true }), "{state}");
        let (sum, column) = if state == "paid" { ("total_minor", "i.total_minor") } else { ("open_minor", "s.open_minor") };
        let is: i64 = some["sums"][sum].as_array().into_iter().flatten().map(|m| of(m, "amount_minor")).sum();
        if state == "paid" || state.starts_with("open") {
            assert_eq!(is, number(&pool, &format!("SELECT sum({column})::bigint {from}")).await, "{state}");
        }
        let alone = page(&boss, "invoices", &format!("where=status:any:{state}&only=sums")).await;
        assert_eq!((&alone["sums"], &alone["rows"], &alone["total"]), (&some["sums"], &json!([]), &some["total"]), "{state}");
    }
    // What is not paid is found in another way when only that is wanted, and it is the same.
    for more in [
        "",
        "&sort=due_on",
        "&sort=-due_on",
        "&sort=-open",
        "&sort=open,issued_on",
        "&where=total:over:5000&where=currency:any:USD",
        "&where=run_id:empty:no",
        "&search=an",
    ] {
        let (alone, among) = (
            all(&boss, "invoices", &format!("where=status:any:open,overdue{more}")).await,
            all(&boss, "invoices", &format!("where=open:empty:no{more}")).await,
        );
        assert_eq!(alone, among, "{more}");
    }
    assert!(!all(&boss, "invoices", "where=status:any:open").await.is_empty());
    let overdue = page(&boss, "invoices", "where=status:any:overdue&sort=due_on&limit=200").await;
    let days: Vec<i64> = overdue["rows"].as_array().unwrap().iter().map(|r| of(r, "late_days")).collect();
    assert!(!days.is_empty() && days.iter().all(|d| *d > 0) && days.is_sorted_by(|a, b| a >= b), "{days:?}");
    let same_day = asked(&pool, "SELECT id FROM billing.invoice ORDER BY issued_on DESC, id DESC").await;
    assert_eq!(all(&boss, "invoices", "").await, same_day, "the newest first, also within a day");
    for field in ["total", "open"] {
        let count =
            async |currency: &str| page(&boss, "invoices", &format!("where={field}:over:0&where=currency:any:{currency}")).await["total"]["count"].as_i64();
        assert!(count("USD").await > Some(0), "{field}");
        assert_eq!(count("GBP").await, Some(0), "{field}: no invoice is in this currency");
    }
    let one = &overdue["rows"][0];
    for by in ["number", "payer"] {
        let word = one[by].as_str().unwrap().replace(' ', "%20");
        assert!(ids(&page(&boss, "invoices", &format!("search={word}&limit=200")).await).contains(&one["id"].as_str().unwrap().parse().unwrap()), "by {by}");
    }

    let companies = page(&boss, "companies", "limit=200").await;
    let known = asked(&pool, "SELECT id FROM people.company ORDER BY lower(name), id").await;
    assert_eq!(ids(&companies), known);
    for c in companies["rows"].as_array().unwrap() {
        let on = format!("SELECT count(*) FROM people.company_employee WHERE left_on IS NULL AND company_id = '{}'", c["id"].as_str().unwrap());
        assert_eq!(of(c, "people"), number(&pool, &on).await, "{}", c["id"]);
    }

    // Somebody with one club sees that one, and without the billing no amount and no order by one.
    let club = busiest(&pool).await;
    let manager = Browser::staff(&app, "manager@example.com", &[("Club manager", Some(vec![club]))]).await;
    let theirs = page(&manager, "clubs", "where=active:over:0").await;
    assert_eq!(ids(&theirs), [club]);
    assert!(theirs["rows"][0]["overdue_minor"].is_i64());
    // The numbers of two clubs put them in the order they have among all, and the clubs that were not asked for are not in it.
    let two: Vec<Uuid> =
        asked(&pool, "SELECT club_id FROM billing.owing WHERE open_minor > 0 GROUP BY club_id ORDER BY sum(open_minor) DESC, club_id LIMIT 2").await;
    let both = Browser::staff(&app, "both@example.com", &[("Club manager", Some(two.clone()))]).await;
    for by in ["active", "frozen", "owing", "overdue", "monthly", "no_way_to_pay"].into_iter().flat_map(|f| [f.to_string(), format!("-{f}")]) {
        let everyone = page(&boss, "clubs", &format!("sort={by}&limit=200")).await["rows"].as_array().unwrap().clone();
        let of_all: Vec<Value> = everyone.into_iter().filter(|c| two.iter().any(|t| c["id"] == t.to_string())).collect();
        assert_eq!(page(&both, "clubs", &format!("sort={by}")).await["rows"], json!(of_all), "{by}");
        assert_eq!(ids(&page(&both, "clubs", &format!("sort={by}&scope=club:{}", two[0])).await), [two[0]], "{by}");
    }
    let at_club = asked(&pool, &format!("SELECT id FROM billing.invoice WHERE club_id = '{club}' ORDER BY issued_on DESC, id DESC")).await;
    assert_eq!(all(&manager, "invoices", "").await, at_club);
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Greeter', '{people.read}')").execute(&pool).await.unwrap();
    let greeter = Browser::staff(&app, "greeter@example.com", &[("Greeter", Some(vec![club]))]).await;
    let seen = page(&greeter, "clubs", &format!("where=id:any:{club}")).await;
    assert!(["owing", "overdue_minor", "no_way_to_pay", "monthly_minor"].iter().all(|f| seen["rows"][0][f].is_null()), "{seen}");
    assert!(seen["rows"][0]["billed_by"].is_null(), "{seen}");
    for sort in ["overdue", "monthly"] {
        assert_eq!(greeter.get(&format!("/v1/clubs/page?sort=-{sort}")).await.status, 403, "{sort}");
    }
    assert_eq!(greeter.get("/v1/invoices/page").await.status, 403);
    // Nor whom the money is missing from: neither as a filter, nor as a line of the overview.
    for filter in ["owes:empty:no", "needs:any:way_to_pay", "way_to_pay:any:none"] {
        assert_eq!(greeter.get(&format!("/v1/people/page?where={filter}")).await.status, 403, "{filter}");
    }
    // Whoever misses something is found by them, but not somebody who only has no way to pay.
    let missing = page(&greeter, "people", "where=needs:empty:no&limit=200").await;
    let needs: Vec<&str> = missing["rows"].as_array().unwrap().iter().map(|r| r["needs"].as_str().unwrap_or("nothing they may see")).collect();
    assert!(!needs.is_empty() && needs.iter().all(|n| ["guardian", "nobody_covered", "no_end"].contains(n)), "{needs:?}");
    let today = greeter.get("/v1/overview").await.body;
    let codes: BTreeSet<&str> = today["attention"].as_array().unwrap().iter().map(|a| a["code"].as_str().unwrap()).collect();
    assert!(!codes.contains("owes") && !codes.contains("no_payment_method") && !codes.is_empty(), "{codes:?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn amounts_of_two_currencies_are_kept_apart(pool: PgPool) {
    let (_, boss) = filled(&pool).await;
    sqlx::raw_sql(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), 'Tidewater Quay', 'Europe/London', 'GBP', 'GB');
         UPDATE billing.owing SET currency = 'GBP', open_minor = open_minor * 3 WHERE open_minor > 0 AND person_id IN (
           SELECT person_id FROM (SELECT DISTINCT person_id FROM billing.owing WHERE open_minor > 0 AND person_id IS NOT NULL ORDER BY 1) x LIMIT 3)",
    )
    .execute(&pool)
    .await
    .unwrap();
    for (list, only) in [("people", "&where=owes:empty:no"), ("unpaid", "")] {
        for (sort, first) in [("-owes", "USD"), ("owes", "GBP")] {
            let rows = page(&boss, list, &format!("sort={sort}&limit=200{only}")).await["rows"].as_array().unwrap().clone();
            let all: Vec<(&str, i64)> = rows.iter().map(|r| (r["currency"].as_str().unwrap(), r["owes_minor"].as_i64().unwrap())).collect();
            assert!(all.len() > 4 && all[0].0 == first, "{list} {sort} {all:?}");
            let change = all.iter().position(|a| a.0 != first).unwrap();
            assert!(all[change..].iter().all(|a| a.0 != first), "{list} {sort} {all:?}");
            for part in [&all[..change], &all[change..]] {
                assert!(part.is_sorted_by(|a, b| if first == "USD" { a.1 >= b.1 } else { a.1 <= b.1 }), "{list} {sort} {all:?}");
            }
        }
        // Page by page nobody is missed where one currency ends and the next begins.
        let whole = ids(&page(&boss, list, &format!("sort=-owes&limit=200{only}")).await);
        let (mut found, mut after) = (Vec::new(), String::new());
        loop {
            let some = page(&boss, list, &format!("sort=-owes&limit=2{only}{after}")).await;
            found.extend(ids(&some));
            let Some(next) = some["next"].as_str() else { break };
            after = format!("&after={next}");
        }
        assert_eq!(found, whole, "{list}");
        // An amount to begin at is one of a currency.
        assert_eq!(boss.get(&format!("/v1/{list}/page?sort=-owes&starts=5000")).await.status, 422);
        page(&boss, list, "sort=-owes&starts=5000&where=currency:any:USD").await;
    }
}

/// A page never waits for money that takes long to add up, and says how to ask for it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn sums_that_take_long_come_by_themselves(pool: PgPool) {
    let (_, boss) = filled(&pool).await;
    let quick = page(&boss, "invoices", "").await;
    assert_eq!((quick["sums"]["open_minor"].is_array(), &quick["sums_later"]), (true, &json!(false)), "{}", quick["sums"]);

    let mut held = pool.begin().await.unwrap();
    sqlx::query("LOCK billing.open_invoice IN ACCESS EXCLUSIVE MODE").execute(&mut *held).await.unwrap();
    let (slow, ()) = tokio::join!(page(&boss, "invoices", ""), async {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        held.rollback().await.unwrap();
    });
    assert_eq!((&slow["sums"], &slow["sums_later"], &slow["total"]), (&Value::Null, &json!(true), &quick["total"]));
    assert_eq!(ids(&slow), ids(&quick));
    let alone = page(&boss, "invoices", "only=sums").await;
    assert_eq!((&alone["sums"], &alone["sums_later"], &alone["rows"]), (&quick["sums"], &json!(false), &json!([])));
    assert_eq!(boss.get("/v1/invoices/page?only=rows").await.status, 422);
}
