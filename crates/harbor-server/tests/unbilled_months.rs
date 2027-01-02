//! A month nobody was billed for waits until somebody bills it or decides not to, also when later months are billed since.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{EVERYTHING, World, ago, change, club, club_files, end_of, left_out, membership, month, send, world};
use chrono::{Datelike, Days, Months, NaiveDate, NaiveTime, Utc};
use common::club::Club;
use common::{A_NEW_KEY, Browser, Client, actor, app, folder, list_file, program, with_key, with_person};
use harbor::app::Job;
use harbor::billing::owed::{Before, billed_before};
use harbor::db::migrate;
use harbor::imports::run_folder;
use harbor::memberships::changes::{NewChange, Wanted, make_at};
use harbor_core::membership::{Cadence, What};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// Harbor has billed a payer up to a day, as far as is known.
async fn through(w: &World, n: usize, day: Option<NaiveDate>) {
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE account_id = $1").bind(w.accounts[n]).bind(day).execute(&w.pool).await.unwrap();
}

/// Nobody billed a payer for the last two months. A run of this month bills the last one with it, and passes over the one before.
async fn passed_over(w: &World, n: usize) -> NaiveDate {
    through(w, n, Some(ago(2) - Days::new(1))).await;
    left_out(w, n, 2).await;
    left_out(w, n, 1).await;
    w.billed().await;
    ago(2)
}

/// Each month that waits, whose it is and what it comes to.
async fn listed(w: &World) -> Vec<(NaiveDate, Uuid, i64)> {
    let found = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let rows = found["months"].as_array().unwrap();
    assert_eq!(found["count"].as_u64(), Some(rows.len() as u64));
    let mut out = Vec::new();
    for m in rows {
        let at = |name: &str| m[name].as_str().unwrap().to_string();
        assert_eq!((at("club_id"), at("currency").as_str()), (w.club.to_string(), "USD"));
        assert!(at("person").starts_with("Ada"), "{m}");
        out.push((at("month").parse().unwrap(), at("account_id").parse().unwrap(), m["amount_minor"].as_i64().unwrap()));
    }
    out
}

/// The months the overview names, and how much waits for somebody in all.
async fn waits(w: &World) -> (i64, Vec<(NaiveDate, i64)>) {
    let page = w.get(&format!("/v1/billing/clubs/page?where=id:any:{}", w.club)).await;
    let row = &page["rows"][0];
    let months = row["left_out"].as_array().unwrap().iter().map(|l| (l["month"].as_str().unwrap().parse().unwrap(), l["payers"].as_i64().unwrap()));
    (row["waits"].as_i64().unwrap(), months.collect())
}

async fn address(w: &World, n: usize, month: NaiveDate, act: &str) -> String {
    format!("/v1/billing/unbilled/{}/{month}/{act}", membership(w, n).await)
}

/// Bills this month again, and says how many bills that made.
async fn another_run(w: &World) -> i64 {
    let bills = "SELECT count(*) FROM billing.invoice WHERE club_id = $1 AND kind = 'invoice'";
    let before = w.number(bills).await;
    w.billed().await;
    w.number(bills).await - before
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_later_bills_passed_over_is_still_named(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    let other = club(app, "b", &["good"]).await;
    other.billed().await;
    let then = passed_over(&w, 0).await;
    assert_eq!(w.provider_took().await, 3 * PRICE, "two months of one and one of the other");
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
    assert_eq!(waits(&w).await, (1, vec![(then, 1)]));
    assert_eq!((listed(&other).await, waits(&other).await), (vec![], (0, vec![])));
    for (asked, club) in [("empty:no", w.club), ("over:0", w.club), ("empty:yes", other.club)] {
        let found = w.get(&format!("/v1/billing/clubs/page?where=not_billed:{asked}&sort=-not_billed,name")).await;
        let ids: Vec<&str> = found["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, [club.to_string()], "{asked}");
    }
    // The list keeps views and writes a file, which says the same as the page.
    let (boss, desk) =
        (Browser::staff(&w.app, "boss@example.com", &[("Administrator", None)]).await, Browser::staff(&w.app, "jo@example.com", &[("Front desk", None)]).await);
    let view = json!({ "list": "billing/clubs", "name": "Left out", "query": "where=not_billed:empty:no&sort=-not_billed" });
    let kept = boss.post("/v1/views", view).await;
    assert_eq!(kept.status, StatusCode::CREATED, "{}", kept.body);
    assert_eq!(
        (boss.get("/v1/views?list=billing/clubs").await.body[0]["name"].as_str(), desk.get("/v1/views?list=billing/clubs").await.status),
        (Some("Left out"), StatusCode::FORBIDDEN)
    );
    let file = list_file(
        &w.app,
        &boss,
        json!({ "list": "billing/clubs", "where": ["not_billed:empty:no"], "columns": ["name", "waits", "first", "not_billed", "months", "state"] }),
    )
    .await;
    let row = &w.get(&format!("/v1/billing/clubs/page?where=id:any:{}", w.club)).await["rows"][0];
    let month = then.format("%Y-%m").to_string();
    assert_eq!(
        file,
        [
            ["Club", "Waiting", "What to look at", "Not billed", "Months not billed", "Status"],
            [row["name"].as_str().unwrap(), "1", &format!("1 payer was not billed for {month}"), "1", &month, "Done"]
        ]
    );
    // Another run changes nothing about it, and bills nobody twice.
    assert_eq!(another_run(&w).await, 0);
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
    let refused = w.ask("POST", "/v1/billing/runs", json!({ "club_id": w.club, "month": then, "compare": false })).await;
    assert_eq!((refused.status, refused.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("month")), "a run could not bill it");
    w.sound().await;
}

/// Three runs in a row left somebody out, and none came after them.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_month_that_runs_left_out_is_named(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    through(&w, 0, Some(ago(3) - Days::new(1))).await;
    for months in [3, 2, 1] {
        left_out(&w, 0, months).await;
    }
    assert_eq!(listed(&w).await, [3, 2, 1].map(|months| (ago(months), w.accounts[0], PRICE)));
    for (settled, left) in [(2, vec![3, 1]), (1, vec![3]), (3, vec![])] {
        let path = address(&w, 0, ago(settled), "let-go").await;
        w.done("POST", &path, json!({ "amount_minor": PRICE, "reason": "On us" })).await;
        let left: Vec<_> = left.into_iter().map(|months| (ago(months), w.accounts[0], PRICE)).collect();
        assert_eq!(listed(&w).await, left);
        assert_eq!(waits(&w).await.0, left.len().min(1) as i64);
    }
    w.sound().await;
}

/// Whoever joins after the run of the month is billed by the next one. When they leave before it, nobody can be sure that it comes, so
/// their days are listed until then.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_sold_after_a_run_are_listed_once_the_member_leaves(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let (this, today) = (month().0, harbor::billing::settings::today("America/New_York"));
    let id = membership(&w, 1).await;
    let begins = async |day: NaiveDate| {
        for sql in [
            "UPDATE memberships.membership SET starts_on = $2 WHERE id = $1",
            "UPDATE memberships.membership_price_line SET starts_on = $2 WHERE membership_id = $1",
            "UPDATE memberships.membership_person SET starts_on = $2 WHERE membership_id = $1",
        ] {
            sqlx::query(sql).bind(id).bind(day).execute(&w.pool).await.unwrap();
        }
    };
    through(&w, 1, None).await;
    sqlx::query("DELETE FROM platform.import_record WHERE target_id = $1").bind(id).execute(&w.pool).await.unwrap();
    let next = end_of(this) + Days::new(1);
    begins(next).await;
    w.billed().await;
    begins(today).await;
    assert_eq!(listed(&w).await, [], "the next run bills them");
    assert_eq!(every_day(&w).await, 0, "and so it does");

    let ask = NewChange { on: None, reason: "They move away".into(), reason_id: None, waive: true, change: Wanted::Cancel { last_day: Some(today) } };
    let mut tx = w.pool.begin().await.unwrap();
    make_at(&mut tx, &actor(), id, &ask, Utc::now()).await.unwrap();
    tx.commit().await.unwrap();
    let up_to = |day: u32| PRICE * i64::from(day) / i64::from(end_of(this).day());
    let one_day = up_to(today.day()) - up_to(today.day() - 1);
    assert_eq!(listed(&w).await, [(this, w.accounts[1], one_day)]);

    // The next run does come, and bills them although they are gone by then.
    let run = w.looked_at(next, false).await;
    w.say_start(run).await;
    assert!(harbor::billing::runs::bill(&program(&w.app).await, run, None).await.unwrap());
    assert_eq!(listed(&w).await, []);
    let billed: i64 = sqlx::query_scalar("SELECT coalesce(sum(net_minor + tax_minor), 0)::bigint FROM billing.invoice_line WHERE membership_id = $1")
        .bind(id)
        .fetch_one(&w.pool)
        .await
        .unwrap();
    assert_eq!(billed, one_day);
    w.sound().await;
}

/// Loads the files again with other days for both memberships, and says yes to what waits. Gives back how many waited.
async fn load(w: &World, billed: NaiveDate, ends_on: Option<NaiveDate>) -> usize {
    let files = club_files("a", &["good", "good"], billed, ends_on);
    let asked = run_folder(&w.app, &files, "a", true, &actor()).await.unwrap();
    let waiting: Vec<_> = asked.counts.iter().flat_map(|c| &c.waiting).map(|a| json!({ "number": a.number, "other": a.other, "same": false })).collect();
    if !waiting.is_empty() {
        let boss = with_person(&w.app, &["imports.run"]).await;
        let said = boss.send("POST", &format!("/v1/imports/{}/arrivals", asked.id), Some(json!({ "choices": waiting }))).await;
        assert_eq!(said.status, StatusCode::ACCEPTED, "{}", said.body);
        program(&w.app).await.run(Job::Check(asked.id), None).await.unwrap();
    }
    let done = run_folder(&w.app, &files, "a", true, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?} {:?}", done.failure, done.counts);
    let last: Vec<Option<NaiveDate>> =
        sqlx::query_scalar("SELECT DISTINCT ends_on FROM memberships.membership WHERE club_id = $1").bind(w.club).fetch_all(&w.pool).await.unwrap();
    assert_eq!(last, [ends_on], "both memberships are as the file says");
    sqlx::query("DELETE FROM platform.run_by WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    waiting.len()
}

/// An import that says somebody stays after all opens the rest of a month as a change at the desk does.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_an_import_opens_are_listed_at_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let first = month().0;
    let last = first + Days::new(9);
    assert_eq!(load(&w, first - Days::new(1), Some(last)).await, 0);
    w.billed().await;
    assert_eq!(listed(&w).await, []);
    // Harbor charges both by now, so a person says yes to what the file changes.
    assert_eq!(load(&w, last, None).await, 2);
    let rest = PRICE - PRICE * 10 / i64::from(end_of(first).day());
    let mut found = listed(&w).await;
    found.sort_by_key(|f| w.accounts.iter().position(|a| *a == f.1));
    assert_eq!(found, [(first, w.accounts[0], rest), (first, w.accounts[1], rest)]);
}

/// No run came for months. The next one is about the membership and no longer about an extra that was paid once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_extra_that_no_run_reaches_any_more_is_listed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    through(&w, 0, Some(ago(1) - Days::new(1))).await;
    let on = ago(3) + Days::new(4);
    let extra =
        What::AddAddon { addon_id: Uuid::now_v7(), name: "Ten visits".into(), amount_minor: 2_000, cadence: Cadence::Once, until: None, while_frozen: false };
    change(&w, 0, on, extra).await;
    w.billed().await;
    assert_eq!(listed(&w).await, [(ago(3), w.accounts[0], 2_000)]);
    let path = address(&w, 0, ago(3), "bill").await;
    assert_eq!(w.ask("POST", &path, json!({ "amount_minor": 2_000 })).await.status, StatusCode::CREATED);
    assert_eq!((listed(&w).await, another_run(&w).await), (vec![], 0));
    w.sound().await;
    assert_eq!(every_day(&w).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_month_is_billed_by_hand_while_the_clock_is_not_certain(pool: PgPool) {
    migrate(&pool).await.unwrap();
    let w = world(app(pool.clone()), &["good"]).await;
    let then = passed_over(&w, 0).await;
    let bill = address(&w, 0, then, "bill").await;
    let later =
        "UPDATE platform.zone SET offsets = ARRAY(SELECT o + 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n) WHERE name = 'America/New_York'";
    assert_eq!(sqlx::query(later).execute(&pool).await.unwrap().rows_affected(), 1);
    let r = w.ask("POST", &bill, json!({ "amount_minor": PRICE })).await;
    assert_eq!((r.status, r.body["type"].as_str()), (StatusCode::CONFLICT, Some("zone_rules")), "{}", r.body);
    migrate(&pool).await.unwrap();
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
    assert_eq!(w.ask("POST", &bill, json!({ "amount_minor": PRICE })).await.status, StatusCode::CREATED);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_is_billed_by_hand_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let then = passed_over(&w, 0).await;
    let (took, bill) = (w.provider_took().await, address(&w, 0, then, "bill").await);
    let wrong = w.ask("POST", &bill, json!({ "amount_minor": PRICE - 1 })).await;
    assert_eq!(wrong.status, StatusCode::CONFLICT, "{}", wrong.body);
    assert_eq!(listed(&w).await.len(), 1);

    // Two people press at once, and one of them presses twice.
    let ask = async |key: &str| {
        let desk = Client { app: w.app.clone(), headers: w.desk.headers.clone() }.with("idempotency-key", key);
        desk.send("POST", &bill, Some(json!({ "amount_minor": PRICE }))).await
    };
    let (a, b) = tokio::join!(ask("one"), ask("two"));
    let won = if a.status == StatusCode::CREATED { "one" } else { "two" };
    let again = ask(won).await;
    let made = [&a, &b, &again].iter().filter(|r| r.status == StatusCode::CREATED).map(|r| r.body["invoices"][0]["id"].clone()).collect::<Vec<Value>>();
    assert!(!made.is_empty() && made.iter().all(|id| *id == made[0]), "{} {} {}", a.body, b.body, again.body);
    let bills = "SELECT count(*) FROM billing.invoice i WHERE i.club_id = $1 AND EXISTS (SELECT 1 FROM billing.invoice_line WHERE invoice_id = i.id AND once_key LIKE 'missed:%')";
    assert_eq!(w.number(bills).await, 1);
    assert_eq!((w.owes(0).await, w.provider_took().await), (PRICE, took), "it is owed, and nobody was charged");
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
    assert_eq!(w.ask("POST", &bill, json!({ "amount_minor": PRICE })).await.status, StatusCode::CONFLICT);
    assert_eq!(another_run(&w).await, 0);
    let who = "SELECT actor ->> 'kind' || ' ' || (after ->> 'amount_minor') FROM platform.audit_log WHERE action = 'membership.month_billed' AND after ->> 'club_id' = $1::text";
    assert_eq!(w.text(who).await, [format!("staff {PRICE}")]);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_somebody_lets_go_is_never_billed(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let then = passed_over(&w, 0).await;
    let go = address(&w, 0, then, "let-go").await;
    let empty = w.ask("POST", &go, json!({ "amount_minor": PRICE, "reason": " " })).await;
    assert_eq!((empty.status, empty.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("reason")));
    w.done("POST", &go, json!({ "amount_minor": PRICE, "reason": "The pool was closed" })).await;
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
    for act in ["let-go", "bill"] {
        let r = w.ask("POST", &address(&w, 0, then, act).await, json!({ "amount_minor": PRICE, "reason": "Again" })).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{act}: {}", r.body);
    }
    assert_eq!(another_run(&w).await, 0);
    assert_eq!(w.owes(0).await, 0);
    let who = "SELECT concat_ws(' ', actor ->> 'kind', after ->> 'reason', actor ->> 'name' <> '') FROM platform.audit_log WHERE action = 'membership.month_not_billed' AND after ->> 'club_id' = $1::text";
    assert_eq!(w.text(who).await, ["staff The pool was closed t"]);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_was_decided_is_left_alone_by_the_next_run(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    // Nobody was billed for last month, and this month is not billed yet. A run would bill both.
    for n in 0..2 {
        through(&w, n, Some(ago(1) - Days::new(1))).await;
        left_out(&w, n, 1).await;
        sqlx::query("UPDATE billing.run SET created_at = created_at - interval '1 hour' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    }
    let last = ago(1);
    assert_eq!(listed(&w).await.len(), 2);
    w.done("POST", &address(&w, 0, last, "let-go").await, json!({ "amount_minor": PRICE, "reason": "On us" })).await;
    w.done("POST", &address(&w, 1, last, "bill").await, json!({ "amount_minor": PRICE })).await;
    assert_eq!(listed(&w).await, []);
    w.billed().await;
    let days = "SELECT count(*) FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id WHERE m.club_id = $1";
    assert_eq!(w.number(days).await, 4, "this month of each, and the one that was billed by hand");
    assert_eq!((w.owes(0).await, w.owes(1).await), (0, PRICE));
    assert_eq!(w.provider_took().await, 3 * PRICE);
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
    w.sound().await;
    // The database holds to it, whatever asks.
    let again = sqlx::query(
        "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, club_id, amount_minor, tax_rates, prices_include_tax, made_of) VALUES (gen_random_uuid(), $1, $2, $3, 'harbor', $4, 0, '{}', false, '[]')",
    )
    .bind(membership(&w, 0).await)
    .bind(last)
    .bind(end_of(last))
    .bind(w.club)
    .execute(&w.pool)
    .await;
    assert!(again.is_err());
}

/// One run left out two months. Whatever is decided about the later one, the other still waits.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_month_before_still_waits_when_a_later_one_is_settled(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    for (n, act) in ["bill", "let-go"].iter().enumerate() {
        through(&w, n, Some(ago(2) - Days::new(1))).await;
        left_out(&w, n, 1).await;
        sqlx::query("UPDATE billing.run SET created_at = created_at - interval '1 hour' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
        let own = async || listed(&w).await.into_iter().filter(|l| l.1 == w.accounts[n]).map(|l| (l.0, l.2)).collect::<Vec<_>>();
        assert_eq!(own().await, [(ago(2), PRICE), (ago(1), PRICE)]);
        w.done("POST", &address(&w, n, ago(1), act).await, json!({ "amount_minor": PRICE, "reason": "On us" })).await;
        assert_eq!(own().await, [(ago(2), PRICE)], "{act}");
    }
    w.billed().await;
    for n in 0..2 {
        assert!(listed(&w).await.contains(&(ago(2), w.accounts[n], PRICE)));
        w.done("POST", &address(&w, n, ago(2), "bill").await, json!({ "amount_minor": PRICE })).await;
    }
    assert_eq!((listed(&w).await, w.owes(0).await, w.owes(1).await), (vec![], 2 * PRICE, PRICE));
    w.sound().await;
}

/// The run takes the month a run before left out, while a person bills it by hand or lets it go.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_and_a_person_at_the_same_moment_settle_a_month_once(pool: PgPool) {
    let w = world(app(pool), &["good"; 12]).await;
    for n in 0..12 {
        through(&w, n, Some(ago(1) - Days::new(1))).await;
        left_out(&w, n, 1).await;
    }
    let run = w.started().await;
    let mut asks = Vec::new();
    for n in 0..12 {
        asks.push(address(&w, n, ago(1), if n % 3 == 0 { "let-go" } else { "bill" }).await);
    }
    let program = common::program(&w.app).await;
    let person = async {
        let mut said = Vec::new();
        for path in &asks {
            said.push(w.ask("POST", path, json!({ "amount_minor": PRICE, "reason": "On us" })).await);
        }
        said
    };
    let (billed, said) = tokio::join!(harbor::billing::runs::bill(&program, run, None), person);
    assert!(billed.unwrap());
    let mut by_hand = 0;
    for (n, said) in said.iter().enumerate() {
        let id = membership(&w, n).await;
        let by_the_run: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM billing.billed_days d JOIN billing.invoice_line l ON l.billed_days_id = d.id JOIN billing.invoice i ON i.id = l.invoice_id
             WHERE d.membership_id = $1 AND d.first_day = $2 AND i.run_id IS NOT NULL",
        )
        .bind(id)
        .bind(ago(1))
        .fetch_one(&w.pool)
        .await
        .unwrap();
        let (state, note): (String, Option<String>) = sqlx::query_as("SELECT state, note FROM billing.run_item WHERE run_id = $1 AND account_id = $2")
            .bind(run)
            .bind(w.accounts[n])
            .fetch_one(&w.pool)
            .await
            .unwrap();
        if said.status.is_success() {
            by_hand += 1;
            assert_eq!(by_the_run, 0, "member {n}");
            assert!(!["held", "gone"].contains(&state.as_str()) || note.is_some(), "member {n}, {state}");
        } else {
            assert_eq!((said.status, by_the_run), (StatusCode::CONFLICT, 1), "member {n}, {}", said.body);
            assert!(said.body["detail"].as_str().is_some_and(|d| !d.is_empty()), "{}", said.body);
        }
    }
    println!("{by_hand} by hand and {} by the run", 12 - by_hand);
    w.billed().await;
    assert_eq!(listed(&w).await, []);
    for (n, said) in said.iter().enumerate() {
        let id = membership(&w, n).await;
        let on_bills: i64 = sqlx::query_scalar("SELECT sum(net_minor + tax_minor)::bigint FROM billing.invoice_line WHERE membership_id = $1")
            .bind(id)
            .fetch_one(&w.pool)
            .await
            .unwrap();
        let let_go = said.status.is_success() && n % 3 == 0;
        assert_eq!(on_bills, if let_go { PRICE } else { 2 * PRICE }, "member {n}");
    }
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_another_system_billed_never_wait(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    // Paid up to last month over there, and nothing known about when it was billed.
    through(&w, 1, None).await;
    let then = passed_over(&w, 2).await;
    assert_eq!(listed(&w).await, [(then, w.accounts[2], PRICE)], "only the one Harbor had billed before");
    // The other system turns out to have billed that month.
    let mut tx = w.pool.begin().await.unwrap();
    let days = Before {
        membership_id: membership(&w, 2).await,
        from: then,
        to: end_of(then),
        billed_by: "old system",
        reference: Some("B7"),
        amount_minor: Some(PRICE),
    };
    assert!(billed_before(&mut tx, days).await.unwrap());
    tx.commit().await.unwrap();
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (1, vec![])), "the other one waits for its last billed day");
    assert_eq!(every_day(&w).await, 0);
    let r = w.ask("POST", &address(&w, 2, then, "bill").await, json!({ "amount_minor": PRICE })).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_frozen_or_ended_membership_that_owes_nothing_never_waits(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let freeze = What::Freeze { until: Some(end_of(ago(2))), code: "ordinary".into(), fee_minor: 0, once_on: None, extends: false, note: None };
    change(&w, 0, ago(2), freeze).await;
    for n in 0..2 {
        through(&w, n, Some(ago(2) - Days::new(1))).await;
        left_out(&w, n, 2).await;
        sqlx::query("UPDATE billing.run SET created_at = created_at - interval '1 hour' WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    }
    sqlx::query("UPDATE memberships.membership SET ends_on = $2, state = 'ended' WHERE account_id = $1")
        .bind(w.accounts[1])
        .bind(ago(2) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    w.billed().await;
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
    assert_eq!(every_day(&w).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_extra_that_was_passed_over_is_named_and_billed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let locker =
        What::AddAddon { addon_id: Uuid::now_v7(), name: "Locker".into(), amount_minor: 1_500, cadence: Cadence::Monthly, until: None, while_frozen: true };
    change(&w, 0, ago(2), locker).await;
    w.billed().await;
    let then = ago(2);
    assert_eq!(listed(&w).await, [(then, w.accounts[0], 1_500)], "the plan was billed for that month and the locker was not");
    w.done("POST", &address(&w, 0, then, "bill").await, json!({ "amount_minor": 1_500 })).await;
    assert_eq!((listed(&w).await, w.owes(0).await), (vec![], 1_500));
    w.sound().await;
    assert_eq!(every_day(&w).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_shares_the_bill_gets_their_part(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on) VALUES (gen_random_uuid(), $1, $2, 4000, $3)")
        .bind(membership(&w, 0).await)
        .bind(w.accounts[1])
        .bind(ago(4))
        .execute(&w.pool)
        .await
        .unwrap();
    let then = passed_over(&w, 0).await;
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)], "one line for the whole month");
    let made = w.done("POST", &address(&w, 0, then, "bill").await, json!({ "amount_minor": PRICE })).await;
    assert_eq!(made["invoices"].as_array().unwrap().len(), 2);
    assert_eq!((w.owes(0).await, w.owes(1).await), (PRICE - 4_000, 4_000));
    assert_eq!(listed(&w).await, []);
    w.sound().await;
    assert_eq!(every_day(&w).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_a_person_decides_and_only_where_harbor_charges(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let then = passed_over(&w, 0).await;
    let body = json!({ "amount_minor": PRICE, "reason": "On us" });
    let key = with_key(&w.app, &["billing.read", "billing.write", "billing.refund"]).await.with("idempotency-key", A_NEW_KEY);
    let small = with_person(&w.app, &["billing.read", "billing.write"]).await.with("idempotency-key", A_NEW_KEY);
    for act in ["bill", "let-go"] {
        let r = key.send("POST", &address(&w, 0, then, act).await, Some(body.clone())).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "a key, {act}: {}", r.body);
        let r = key.send("POST", &address(&w, 0, then, act).await, Some(json!({}))).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "a key with nothing in its request, {act}: {}", r.body);
    }
    // A club begins with a limit below this amount.
    let r = small.send("POST", &address(&w, 0, then, "let-go").await, Some(body.clone())).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "above the limit: {}", r.body);

    // Another system charges this club again.
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    let why = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    assert!(why["months"].as_array().unwrap().iter().all(|m| m["cannot_bill"].is_string()), "{why}");
    let r = w.ask("POST", &address(&w, 0, then, "bill").await, body).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(w.number("SELECT count(*) FROM billing.missed_days WHERE club_id = $1 AND settled_at IS NOT NULL").await, 0);
}

/// Two rows for the same days only ever stand side by side when a person billed the days by hand and they were given back since.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_keeps_each_day_once_among_what_waits_and_what_is_decided(pool: PgPool) {
    let app = app(pool);
    let w = world(app, &["tok_a"]).await;
    let m = membership(&w, 0).await;
    let kinds = [
        ("open", None, false),
        ("let go", Some("let_go"), false),
        ("billed", Some("billed"), false),
        ("given back", None, true),
        ("given back, let go", Some("let_go"), true),
    ];
    let add = async |db: &mut sqlx::PgConnection, (_, how, given): (&str, Option<&str>, bool), first: NaiveDate| {
        let sql = "INSERT INTO billing.missed_days (id, membership_id, club_id, first_day, last_day, settled_at, settled_by, how, reason, given_back)
             VALUES (gen_random_uuid(), $1, $2, $3, $3 + 9, CASE WHEN $4 IS NOT NULL THEN now() END, CASE WHEN $4 IS NOT NULL THEN '{}'::jsonb END, $4, CASE WHEN $4 = 'let_go' THEN 'A gift' END, CASE WHEN $5 THEN gen_random_uuid() END)";
        sqlx::query(sql).bind(m).bind(w.club).bind(first).bind(how).bind(given).execute(db).await
    };
    let refused = |e: sqlx::Error| e.as_database_error().and_then(|e| e.constraint()).map(String::from);
    for a in kinds {
        for b in kinds {
            for (days, over) in [(5, true), (10, false)] {
                let mut tx = w.pool.begin().await.unwrap();
                add(&mut *tx, a, ago(1)).await.unwrap();
                let second = add(&mut *tx, b, ago(1) + Days::new(days)).await;
                let side_by_side = !over || (a.2 != b.2 && [a, b].iter().any(|k| k.1 == Some("billed")));
                assert_eq!(second.is_ok(), side_by_side, "{} and {}, {days} days later: {second:?}", a.0, b.0);
                if let Err(e) = second {
                    assert!(refused(e).unwrap().ends_with("_once"));
                }
                tx.rollback().await.unwrap();
            }
        }
    }
    let mut db = w.pool.acquire().await.unwrap();
    let billed = add(&mut *db, ("given back, billed", Some("billed"), true), ago(1)).await.unwrap_err();
    assert_eq!(refused(billed).as_deref(), Some("missed_given_back_not_billed"));
}

/// These payers were billed up to four months ago, and no run took the month after that. They left at its end.
async fn left(w: &World, who: std::ops::Range<usize>) -> NaiveDate {
    for n in who {
        billed_once(w, n, ago(4)).await;
        ends(w, n, end_of(ago(3))).await;
    }
    ago(3)
}

/// The bill of a month from before the club came to Harbor.
async fn billed_once(w: &World, n: usize, month: NaiveDate) {
    through(w, n, Some(end_of(month - Months::new(1)))).await;
    let mut tx = w.pool.begin().await.unwrap();
    let days =
        Before { membership_id: membership(w, n).await, from: month, to: end_of(month), billed_by: "old system", reference: None, amount_minor: Some(PRICE) };
    assert!(billed_before(&mut tx, days).await.unwrap());
    tx.commit().await.unwrap();
}

async fn ends(w: &World, n: usize, day: NaiveDate) {
    sqlx::query("UPDATE memberships.membership SET ends_on = $2, state = 'ended' WHERE account_id = $1")
        .bind(w.accounts[n])
        .bind(day)
        .execute(&w.pool)
        .await
        .unwrap();
}

/// A run that was done for each of these months, and left nobody out.
async fn runs(w: &World, months: &[u32]) {
    for m in months {
        sqlx::query(
            "INSERT INTO billing.run (id, club_id, period_start, period_end, state, created_by, started_at, finished_at, created_at) VALUES (gen_random_uuid(), $1, $2, $3, 'done', '{}', $2, $2, $2)",
        )
        .bind(w.club)
        .bind(ago(*m))
        .bind(end_of(ago(*m)))
        .execute(&w.pool)
        .await
        .unwrap();
    }
}

/// How many rows the look at every day adds to what is listed or decided already.
async fn every_day(w: &World) -> u64 {
    harbor::billing::missed::look_at_every_day(&program(&w.app).await, w.club).await.unwrap()
}

async fn at_night(w: &World) {
    let left = harbor::billing::daily(&program(&w.app).await).await;
    assert!(left.is_empty(), "{left:?}");
}

/// Asks for one thing for many, and gives back the look.
async fn looked(who: &Client, act: &str, ids: &[Uuid], set: &Value) -> Value {
    let r = send(who, "POST", &format!("/v1/bulk/{act}"), json!({ "select": { "ids": ids }, "set": set, "dry_run": true }), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    r.body
}

async fn done_to_many(who: &Client, act: &str, ids: &[Uuid], set: &Value, mark: &Value) -> common::Reply {
    send(who, "POST", &format!("/v1/bulk/{act}"), json!({ "select": { "ids": ids }, "set": set, "mark": mark }), None).await
}

async fn chosen(w: &World, who: std::ops::Range<usize>, month: NaiveDate) -> (Vec<Uuid>, Value) {
    let mut ids = Vec::new();
    for n in who {
        ids.push(membership(w, n).await);
    }
    let amounts: serde_json::Map<String, Value> = ids.iter().map(|id| (id.to_string(), json!(PRICE))).collect();
    (ids, json!({ "club_id": w.club, "month": month, "amounts": amounts, "reason": "They were told it is free" }))
}

fn why_not(look: &Value) -> Vec<(String, i64)> {
    look["cannot"].as_array().unwrap().iter().map(|c| (c["key"].as_str().unwrap().into(), c["count"].as_i64().unwrap())).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_no_run_took_is_found_for_whoever_left(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    let then = left(&w, 0..1).await;
    // One left before the first run, one goes on, and one is said to have left only later.
    through(&w, 1, None).await;
    ends(&w, 1, end_of(ago(5))).await;
    for n in 2..4 {
        billed_once(&w, n, ago(4)).await;
    }
    runs(&w, &[4, 1]).await;
    for _ in 0..2 {
        at_night(&w).await;
        assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)], "once, however often it is looked for");
    }
    ends(&w, 3, then + Days::new(9)).await;
    at_night(&w).await;
    assert_eq!(listed(&w).await.len(), 2);
    // The last day is moved again, and only the days between are added.
    ends(&w, 3, end_of(then)).await;
    at_night(&w).await;
    let both = listed(&w).await;
    assert_eq!(both.iter().map(|l| (l.0, l.2)).collect::<Vec<_>>(), [(then, PRICE), (then, PRICE)]);
    let page = w.get(&format!("/v1/billing/unbilled?club_id={}&month={then}", w.club)).await;
    assert_eq!(page["in_months"], json!([{ "month": then, "count": 2, "amount_minor": 2 * PRICE, "ended": 2, "ended_minor": 2 * PRICE }]));
    assert!(page["months"].as_array().unwrap().iter().all(|m| m["ended_on"] == json!(end_of(then))), "{page}");
    assert_eq!(w.get(&format!("/v1/billing/unbilled?club_id={}&month={}", w.club, ago(2))).await["count"], 0);
    // Nobody is billed for it by itself.
    assert_eq!((w.owes(0).await, w.owes(3).await), (0, 0));

    // The next bill of the one that goes on finds its days. The look at night adds nothing to them.
    w.billed().await;
    let before = listed(&w).await;
    assert_eq!(before.iter().filter(|l| l.1 == w.accounts[2]).map(|l| (l.0, l.2)).collect::<Vec<_>>(), [(then, PRICE), (ago(2), PRICE)]);
    at_night(&w).await;
    assert_eq!(listed(&w).await, before);
    w.sound().await;
}

/// The page names what the bill then has, and no day is on two bills, however often the last day is moved.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_last_day_that_is_moved_bills_each_day_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let then = left(&w, 0..3).await;
    for n in 0..3 {
        ends(&w, n, then + Days::new(9)).await;
    }
    runs(&w, &[4, 1]).await;
    at_night(&w).await;
    let of = async |n: usize| listed(&w).await.into_iter().filter(|l| l.0 == then && l.1 == w.accounts[n]).map(|l| l.2).sum::<i64>();
    let ten_days = of(0).await;
    assert!(ten_days > 0 && ten_days < PRICE, "{ten_days}");
    let bills = async |n: usize, amount: i64| {
        w.done("POST", &address(&w, n, then, "bill").await, json!({ "amount_minor": amount })).await;
    };

    // They stayed until the end of the month after all. Until the next night the page and the bill have the ten days only.
    ends(&w, 0, end_of(then)).await;
    ends(&w, 1, end_of(then)).await;
    assert_eq!((of(0).await, of(1).await), (ten_days, ten_days));
    bills(0, ten_days).await;
    at_night(&w).await;
    assert_eq!((of(0).await, of(1).await), (PRICE - ten_days, PRICE), "the rest of the month, and all of it");
    bills(0, PRICE - ten_days).await;
    bills(1, PRICE).await;
    at_night(&w).await;
    assert_eq!((w.owes(0).await, w.owes(1).await, of(0).await, of(1).await), (PRICE, PRICE, 0, 0));

    // This one never left. The next bill finds the other days, and not the ten a second time.
    sqlx::query("UPDATE memberships.membership SET ends_on = NULL, state = 'active' WHERE account_id = $1").bind(w.accounts[2]).execute(&w.pool).await.unwrap();
    w.billed().await;
    assert_eq!(of(2).await, PRICE);
    bills(2, PRICE).await;
    let whole = "SELECT count(*) FROM (SELECT membership_id FROM billing.missed_days WHERE club_id = $1 AND how = 'billed' GROUP BY membership_id
      HAVING range_agg(daterange(first_day, last_day, '[]')) = datemultirange(daterange(min(first_day), (min(first_day) + interval '1 month')::date))) x";
    assert_eq!(w.number(whole).await, 3, "every day of the month is settled");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_passes_when_the_runs_that_start_by_themselves_were_off(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let then = left(&w, 0..1).await;
    at_night(&w).await;
    assert_eq!(listed(&w).await, [], "nothing says that Harbor was to bill it");
    sqlx::query("INSERT INTO billing.by_itself_time (club_id, from_month) VALUES ($1, $2)").bind(w.club).bind(ago(2)).execute(&w.pool).await.unwrap();
    at_night(&w).await;
    assert_eq!(listed(&w).await, [], "it began after that month");
    sqlx::query("UPDATE billing.by_itself_time SET from_month = $2 WHERE club_id = $1").bind(w.club).bind(then).execute(&w.pool).await.unwrap();
    at_night(&w).await;
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_are_billed_for_a_month_at_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let then = left(&w, 0..3).await;
    runs(&w, &[4, 1]).await;
    at_night(&w).await;
    let took = w.provider_took().await;
    let (ids, mut set) = chosen(&w, 0..3, then).await;
    let look = looked(&w.desk, "unbilled.bill", &ids, &set).await;
    assert_eq!((&look["can"], &look["cannot"], &look["effect"][0]["value"]), (&json!(3), &json!([]), &json!("387.00 USD")), "{look}");
    assert_eq!(w.owes(0).await, 0, "a look bills nobody");
    // An amount that is not what it comes to is left out.
    set["amounts"][ids[2].to_string()] = json!(PRICE - 1);
    let look = looked(&w.desk, "unbilled.bill", &ids, &set).await;
    assert_eq!((&look["can"], why_not(&look)), (&json!(2), vec![("changed".into(), 1)]));

    // Two people press at once. Each of the two is billed once.
    let other = with_person(&w.app, &["billing.read", "billing.write"]).await;
    let second = looked(&other, "unbilled.bill", &ids, &set).await;
    let (a, b) =
        tokio::join!(done_to_many(&w.desk, "unbilled.bill", &ids, &set, &look["mark"]), done_to_many(&other, "unbilled.bill", &ids, &set, &second["mark"]));
    assert!([&a, &b].iter().all(|r| [StatusCode::ACCEPTED, StatusCode::CONFLICT].contains(&r.status)), "{} {}", a.body, b.body);
    assert_eq!((w.owes(0).await, w.owes(1).await, w.owes(2).await), (PRICE, PRICE, 0));
    let bills = "SELECT count(*) FROM billing.invoice i WHERE i.club_id = $1 AND EXISTS (SELECT 1 FROM billing.invoice_line WHERE invoice_id = i.id AND once_key LIKE 'missed:%')";
    assert_eq!((w.number(bills).await, w.provider_took().await), (2, took), "an invoice for each, and nobody is charged");
    let lines = "SELECT DISTINCT after ->> 'count' || ' ' || (after ->> 'part_of' IS NOT NULL) FROM platform.audit_log WHERE action = 'membership.month_billed' AND after ->> 'club_id' = $1::text";
    assert_eq!(w.text(lines).await, ["2 true"]);
    assert_eq!(listed(&w).await, [(then, w.accounts[2], PRICE)]);
    at_night(&w).await;
    assert_eq!(listed(&w).await, [(then, w.accounts[2], PRICE)], "what was billed does not come back");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_person_lets_go_in_a_day_counts_together(pool: PgPool) {
    let w = world(app(pool), &["good"; 12]).await;
    let then = left(&w, 0..12).await;
    runs(&w, &[4, 1]).await;
    at_night(&w).await;
    sqlx::query("UPDATE billing.club_settings SET refund_limit_minor = $2 WHERE club_id = $1").bind(w.club).bind(2 * PRICE).execute(&w.pool).await.unwrap();
    let small = with_person(&w.app, &["billing.read", "billing.write"]).await;
    let body = json!({ "amount_minor": PRICE, "reason": "On us" });

    // All together are above the limit, so none of them is let go.
    let (ids, set) = chosen(&w, 0..3, then).await;
    let look = looked(&small, "unbilled.let-go", &ids, &set).await;
    assert_eq!((&look["can"], why_not(&look), &look["mark"]), (&json!(0), vec![("limit".into(), 3)], &Value::Null));
    let mut none = set.clone();
    none["reason"] = json!(" ");
    let r = send(&small, "POST", "/v1/bulk/unbilled.let-go", json!({ "select": { "ids": ids }, "set": none, "dry_run": true }), None).await;
    assert_eq!((r.status, r.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("reason")));

    // Ten small pieces, one after another.
    let mut went = 0;
    for n in 0..10 {
        let r = send(&small, "POST", &address(&w, n, then, "let-go").await, body.clone(), None).await;
        assert_eq!(r.status, if n < 2 { StatusCode::OK } else { StatusCode::FORBIDDEN }, "{n}: {}", r.body);
        went += i64::from(r.status == StatusCode::OK);
    }
    assert_eq!((went, listed(&w).await.len()), (2, 10));
    let (ids, set) = chosen(&w, 2..3, then).await;
    assert_eq!(why_not(&looked(&small, "unbilled.let-go", &ids, &set).await), [("limit".into(), 1)], "a choice of one counts what went before");

    // Another person has a limit of their own. Pressing twice in the same moment does not get past it.
    let other = with_person(&w.app, &["billing.read", "billing.write"]).await;
    assert_eq!(send(&other, "POST", &address(&w, 2, then, "let-go").await, body.clone(), None).await.status, StatusCode::OK);
    let (one, two) = (address(&w, 3, then, "let-go").await, address(&w, 4, then, "let-go").await);
    let (a, b) = tokio::join!(send(&other, "POST", &one, body.clone(), None), send(&other, "POST", &two, body.clone(), None));
    let mut said = [a.status, b.status];
    said.sort();
    assert_eq!(said, [StatusCode::OK, StatusCode::FORBIDDEN], "{} {}", a.body, b.body);

    // Whoever may give back more lets the rest go at once, and nobody is ever billed for it.
    let rest: Vec<Uuid> = listed(&w).await.into_iter().map(|l| l.1).collect();
    let (mut ids, mut amounts) = (Vec::new(), serde_json::Map::new());
    for n in 0..12 {
        if rest.contains(&w.accounts[n]) {
            ids.push(membership(&w, n).await);
            amounts.insert(ids[ids.len() - 1].to_string(), json!(PRICE));
        }
    }
    let set = json!({ "club_id": w.club, "month": then, "amounts": amounts, "reason": "The pool was closed" });
    let look = looked(&w.desk, "unbilled.let-go", &ids, &set).await;
    assert_eq!(look["can"], json!(8), "{look}");
    let r = done_to_many(&w.desk, "unbilled.let-go", &ids, &set, &look["mark"]).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    at_night(&w).await;
    assert_eq!(listed(&w).await, []);
    assert_eq!(w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'membership.month_not_billed' AND after ->> 'club_id' = $1::text").await, 12);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 0);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_key_decides_about_many(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let then = left(&w, 0..1).await;
    runs(&w, &[4, 1]).await;
    at_night(&w).await;
    let (ids, set) = chosen(&w, 0..1, then).await;
    let (key, reads) = (with_key(&w.app, &["billing.read", "billing.write"]).await, with_person(&w.app, &["billing.read"]).await);
    for act in ["unbilled.bill", "unbilled.let-go"] {
        for who in [&key, &reads] {
            let r = send(who, "POST", &format!("/v1/bulk/{act}"), json!({ "select": { "ids": ids }, "set": set, "dry_run": true }), None).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{act}: {}", r.body);
        }
    }
    assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)]);
}

/// Whom the page names without an amount, because nobody knows until when another system billed them.
async fn not_known(w: &World) -> Vec<Uuid> {
    let page = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let rows = page["not_known"].as_array().unwrap();
    assert!(rows.iter().all(|m| m["person"].as_str().is_some_and(|p| p.starts_with("Ada")) && m.get("amount_minor").is_none()), "{page}");
    rows.iter().map(|m| m["membership_id"].as_str().unwrap().parse().unwrap()).collect()
}

/// They came from another system and left before Harbor ever billed them, so no bill of theirs looks back. The runs passed them over.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_was_brought_and_left_before_the_first_bill_is_found(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good"]).await;
    // Billed there until the end of a month. One left ten days later, one on that day, and one stays.
    for n in 0..3 {
        through(&w, n, Some(end_of(ago(4)))).await;
    }
    ends(&w, 0, ago(3) + Days::new(9)).await;
    ends(&w, 1, end_of(ago(4))).await;
    // Of this one no file said until when it was billed.
    through(&w, 3, None).await;
    ends(&w, 3, end_of(ago(3))).await;
    runs(&w, &[4, 3, 2, 1]).await;
    assert_eq!(every_day(&w).await, 3);
    let ten_days = PRICE * 10 / i64::from(end_of(ago(3)).day());
    let of = async |n: usize| listed(&w).await.into_iter().filter(|l| l.1 == w.accounts[n]).map(|l| (l.0, l.2)).collect::<Vec<_>>();
    assert_eq!(of(0).await, [(ago(3), ten_days)], "from the day after the last one billed there");
    assert_eq!(of(1).await, []);
    assert_eq!(of(2).await, [(ago(3), PRICE), (ago(2), PRICE)], "the next run looks at the month after these");
    assert_eq!((of(3).await, not_known(&w).await), (vec![], vec![membership(&w, 3).await]), "named, and never with a guess");
    for n in 0..4 {
        assert_eq!(w.owes(n).await, 0, "it lists and bills nobody");
    }
    assert_eq!(every_day(&w).await, 0, "once");

    // Harbor began to charge at the club on a day, and that says it.
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner, charge_from) VALUES (gen_random_uuid(), $1, 'payments', 'here', $2::date + interval '18 hours')")
        .bind(w.club)
        .bind(ago(3) + Days::new(9))
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(every_day(&w).await, 1);
    let whole = i64::from(end_of(ago(3)).day());
    assert_eq!((of(3).await, not_known(&w).await), (vec![(ago(3), PRICE - PRICE * 9 / whole)], vec![]), "from that day on");
}

/// They cost nothing in the file, which had no last billed day for them, and got a price in Harbor.
async fn priced_since(w: &World, n: usize, from: NaiveDate) {
    through(w, n, None).await;
    let id = membership(w, n).await;
    sqlx::query("UPDATE memberships.membership_price_line SET amount_minor = 0 WHERE membership_id = $1").bind(id).execute(&w.pool).await.unwrap();
    let plan_id = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    change(w, n, from, What::Price { plan_id, amount_minor: PRICE, reason: "list_price".into(), note: None, approved_by: None, until: None }).await;
}

/// Two runs left somebody out who was free in the file. The first bill has the month before, and the one ahead of it has to be decided.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_was_free_in_the_file_keeps_the_days_before_the_first_bill(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    priced_since(&w, 0, ago(2)).await;
    left_out(&w, 0, 2).await;
    left_out(&w, 0, 1).await;
    w.billed().await;
    assert_eq!(w.provider_took().await, 2 * PRICE);
    assert_eq!(listed(&w).await, [(ago(2), w.accounts[0], PRICE)]);
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_was_free_in_the_file_and_left_before_the_first_bill_is_found(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    priced_since(&w, 0, ago(3)).await;
    ends(&w, 0, end_of(ago(3))).await;
    runs(&w, &[4, 3, 2, 1]).await;
    assert_eq!(not_known(&w).await, Vec::<Uuid>::new(), "Harbor set the price, so it knows what is owed");
    assert_eq!(every_day(&w).await, 1);
    assert_eq!(listed(&w).await, [(ago(3), w.accounts[0], PRICE)]);
    assert_eq!((every_day(&w).await, w.owes(0).await), (0, 0));
}

/// The list of clubs says how many there are, and finds a club where only that waits.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_list_of_clubs_counts_whoever_has_no_last_billed_day(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good", "good"]).await;
    let other = club(app, "b", &["good"]).await;
    other.billed().await;
    for n in 0..2 {
        through(&w, n, None).await;
        ends(&w, n, end_of(ago(3))).await;
    }
    runs(&w, &[4, 3, 2, 1]).await;
    every_day(&w).await;
    assert_eq!(not_known(&w).await.len(), 2);
    let found = w.get("/v1/billing/clubs/page?where=not_billed:empty:no&sort=-not_billed,name").await;
    let rows = found["rows"].as_array().unwrap();
    assert_eq!(rows.iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), [w.club.to_string()]);
    let months: i64 = rows[0]["left_out"].as_array().unwrap().iter().map(|l| l["payers"].as_i64().unwrap()).sum();
    assert_eq!((rows[0]["no_last_day"].as_i64(), rows[0]["waits"].as_i64()), (Some(2), Some(2 + months)));
    assert_eq!(w.get(&format!("/v1/billing?club_id={}", w.club)).await["no_last_day"], 2);
    let all = w.get("/v1/billing/clubs").await;
    let of = |id: Uuid| all.as_array().unwrap().iter().find(|c| c["club_id"] == json!(id)).unwrap()["no_last_day"].clone();
    assert_eq!((of(w.club), of(other.club)), (json!(2), json!(0)));
    let boss = Browser::staff(&w.app, "boss@example.com", &[("Administrator", None)]).await;
    let file =
        list_file(&w.app, &boss, json!({ "list": "billing/clubs", "where": ["not_billed:empty:no"], "columns": ["name", "not_billed", "months"] })).await;
    assert_eq!(file[1][1], (2 + months).to_string());
    assert!(file[1][2].ends_with("2 members without a last billed day"), "{file:?}");
}

/// The file is loaded again with the last billed day, and then it is known what is owed.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_with_the_last_billed_day_answers_what_nobody_knew(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    for n in 0..2 {
        through(&w, n, None).await;
        ends(&w, n, end_of(ago(3))).await;
    }
    runs(&w, &[4, 3, 2, 1]).await;
    assert_eq!((every_day(&w).await, not_known(&w).await.len(), listed(&w).await), (0, 2, vec![]));
    load(&w, end_of(ago(4)), Some(end_of(ago(3)))).await;
    assert_eq!((every_day(&w).await, not_known(&w).await.len()), (2, 0));
    assert_eq!(listed(&w).await.iter().map(|l| (l.0, l.2)).collect::<Vec<_>>(), [(ago(3), PRICE); 2]);
}

/// Loads the last billed day of everybody in the files, with a yes where it is asked for. Says what was asked about the first member and
/// what the load did with the memberships and told of the day.
async fn a_day_comes(w: &World, day: NaiveDate) -> (Value, Value, Vec<String>) {
    let files = club_files("a", &["good", "good"], day, None);
    let asked = run_folder(&w.app, &files, "a", true, &actor()).await.unwrap();
    let waiting: Vec<_> = asked.counts.iter().flat_map(|c| &c.waiting).collect();
    let about: Vec<Value> = waiting.iter().filter(|a| a.number == "Ma0").map(|a| json!(a.differs)).collect();
    if !waiting.is_empty() {
        let choices: Vec<_> = waiting.iter().map(|a| json!({ "number": a.number, "other": a.other, "same": false })).collect();
        let boss = with_person(&w.app, &["imports.run"]).await;
        let said = boss.send("POST", &format!("/v1/imports/{}/arrivals", asked.id), Some(json!({ "choices": choices }))).await;
        assert_eq!(said.status, StatusCode::ACCEPTED, "{}", said.body);
        program(&w.app).await.run(Job::Check(asked.id), None).await.unwrap();
    }
    let done = run_folder(&w.app, &files, "a", true, &actor()).await.unwrap();
    let counts = done.counts.iter().find(|c| c.file == "memberships").unwrap();
    let told = "SELECT message FROM platform.import_problem WHERE batch_id = $1 AND file = 'memberships' AND source_key = 'Ma0'";
    let told = sqlx::query_scalar(told).bind(done.id).fetch_all(&w.pool).await.unwrap();
    (json!(about), json!({ "updated": counts.updated, "kept": counts.kept }), told)
}

/// Somebody came without a last billed day, and a change was made in Harbor. No day of the plan is billed, so a file still gives the day.
/// It brings nothing else, and the days after it are billed once.
async fn the_day_still_comes(w: World, ask: Value) {
    let (first, whole) = (ago(0), i64::from(end_of(ago(0)).day()));
    through(&w, 0, None).await;
    let id = membership(&w, 0).await;
    let mut tx = w.pool.begin().await.unwrap();
    let ask: NewChange = serde_json::from_value(ask).unwrap();
    make_at(&mut tx, &actor(), id, &ask, first.and_time(NaiveTime::from_hms_opt(17, 0, 0).unwrap()).and_utc()).await.unwrap();
    tx.commit().await.unwrap();
    w.billed().await;
    let before = w.provider_took().await;
    assert_eq!(not_known(&w).await, [id]);
    const HELD: &str = "SELECT jsonb_build_array(m.account_id, m.plan_id, m.ends_on, to_jsonb(s),
        (SELECT jsonb_agg(c.details ORDER BY c.number) FROM memberships.membership_change c WHERE c.membership_id = m.id),
        (SELECT jsonb_agg(l.amount_minor ORDER BY l.starts_on, l.id) FROM memberships.membership_price_line l WHERE l.membership_id = m.id))
      FROM memberships.membership m JOIN memberships.membership_start s ON s.membership_id = m.id WHERE m.id = $1";
    let held = async || sqlx::query_scalar::<_, Value>(HELD).bind(id).fetch_one(&w.pool).await.unwrap();
    let ours = held().await;

    let day = first + Days::new(9);
    let what = json!([{ "what": "billed_through", "before": "none", "now": day.to_string() }]);
    let (asked, did, _) = a_day_comes(&w, day).await;
    assert_eq!((asked, &did["updated"]), (json!([what]), &json!(1)));
    assert_eq!((not_known(&w).await, held().await == ours), (vec![], true), "the day is known, and all else stays as it is in Harbor");
    assert_eq!(a_day_comes(&w, day).await, (json!([]), json!({ "updated": 0, "kept": 1 }), vec![]), "the same file again brings nothing");
    another_run(&w).await;
    assert_eq!(w.provider_took().await - before, PRICE - PRICE * 10 / whole);

    // Harbor billed the plan by now, so another day is not followed.
    for other in [end_of(first) + Days::new(5), first + Days::new(4)] {
        let (asked, did, told) = a_day_comes(&w, other).await;
        assert_eq!((asked, &did["kept"], told.len()), (json!([]), &json!(1), 1), "{told:?}");
        assert!(told[0].contains(&format!("up to {}", end_of(first))) && told[0].contains(&format!("{other}, isn't followed")), "{told:?}");
    }
    assert_eq!(a_day_comes(&w, day).await.2, Vec::<String>::new(), "that day is known");
    assert_eq!(another_run(&w).await, 0);
    let billed: NaiveDate = sqlx::query_scalar("SELECT billed_through FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    assert_eq!(billed, end_of(first));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_billed_day_still_comes_after_an_extra_was_billed(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    the_day_still_comes(
        w,
        json!({ "kind": "add_addon", "on": ago(0), "reason": "Asked", "name": "Locker", "price_minor": 1_500, "cadence": "monthly", "while_frozen": true }),
    )
    .await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_billed_day_still_comes_after_a_freeze(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    the_day_still_comes(
        w,
        json!({ "kind": "freeze", "on": ago(0) + Months::new(1), "reason": "Asked", "freeze_kind": "ordinary", "fee_minor": 0, "waive": true }),
    )
    .await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_billed_day_still_comes_after_a_change_of_plan(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence, people_covered) VALUES ($1, 'Two Clubs', 'monthly', 1)")
        .bind(other)
        .execute(&w.pool)
        .await
        .unwrap();
    let club = Club { app: w.app.clone(), pool: w.pool.clone(), desk: with_person(&w.app, &[]).await };
    club.price(&other.to_string(), &[], 15_900, -1).await;
    let ask = json!({ "kind": "change_plan", "on": ago(0) + Months::new(1), "reason": "Asked", "plan_id": other, "price_minor": 15_900, "price_reason": "staff_override", "waive": true });
    the_day_still_comes(w, ask).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_billed_day_still_comes_after_a_change_of_payer(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let other: Uuid = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(w.accounts[1]).fetch_one(&w.pool).await.unwrap();
    the_day_still_comes(w, json!({ "kind": "change_payer", "on": ago(0) + Months::new(1), "reason": "Asked", "payer_id": other, "waive": true })).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_last_billed_day_still_comes_after_a_new_price(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let ask =
        json!({ "kind": "price", "on": ago(0) + Months::new(1), "reason": "Asked", "price_minor": 13_900, "price_reason": "staff_override", "waive": true });
    the_day_still_comes(w, ask).await;
}

/// What the page says each of them costs in the month it is about.
async fn costs(w: &World) -> Vec<Value> {
    let page = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    page["not_known"].as_array().unwrap().iter().map(|m| json!([m["month_minor"], m["currency"]])).collect()
}

/// Who a run names to look at, with the reason, the days and the amount.
async fn looked_at(w: &World, run: Uuid) -> Vec<Value> {
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    let rows = check["listed"].as_array().unwrap().iter();
    rows.map(|l| json!([l["membership_id"], l["reason"], l["days"], l["amount_minor"]])).collect()
}

/// One came with no last billed day. No run bills it anything, not even the run's own month, and the preview says that it waits. Harbor
/// goes on from the day a file gives.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_billed_before_it_is_known_until_when_they_were(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    through(&w, 0, None).await;
    sold_here(&w, 1, ago(0)).await;
    let (run, id) = (w.looked_at(ago(0), false).await, membership(&w, 0).await);
    let of_run = async || w.get(&format!("/v1/billing/runs/{run}")).await;
    let before = of_run().await;
    assert_eq!((before["no_last_day"].as_i64(), before["payers"].as_i64(), before["total_minor"].as_i64()), (Some(1), Some(2), Some(2 * PRICE)));
    assert_eq!((not_known(&w).await, costs(&w).await), (vec![id], vec![json!([PRICE, "USD"])]), "before any run is done as well");
    w.say_start(run).await;
    assert!(harbor::billing::runs::bill(&program(&w.app).await, run, None).await.unwrap());
    assert_eq!((w.provider_took().await, w.owes(0).await), (2 * PRICE, 0), "the one sold here is billed as ever");
    assert_eq!((of_run().await["no_last_day"].as_i64(), not_known(&w).await, costs(&w).await), (Some(1), vec![id], vec![json!([PRICE, "USD"])]));
    assert_eq!((waits(&w).await, listed(&w).await), ((1, vec![]), vec![]), "counted once");
    let days = i64::from(end_of(ago(0)).day());
    assert_eq!(looked_at(&w, run).await, [json!([id, "no_last_day", days, PRICE])]);
    assert_eq!((every_day(&w).await, another_run(&w).await), (0, 0));

    let known = harbor::memberships::known(&mut w.pool.acquire().await.unwrap(), &[id]).await.unwrap().remove(0);
    let ahead = harbor::billing::ahead::of(&mut w.pool.acquire().await.unwrap(), &known).await.unwrap();
    assert!(ahead.no_last_day && ahead.next.is_none(), "{:?}", ahead.next);

    // The old system billed the first ten days of this month.
    through(&w, 0, Some(ago(0) + Days::new(9))).await;
    assert_eq!((not_known(&w).await, of_run().await["no_last_day"].as_i64(), another_run(&w).await), (vec![], Some(0), 1));
    let whole = i64::from(end_of(ago(0)).day());
    assert_eq!(w.provider_took().await, 3 * PRICE - PRICE * 10 / whole);
    w.sound().await;
}

/// Whoever had left before the run's month costs nothing there, and no run waits for them. An extra that Harbor sold is billed meanwhile.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_extra_is_billed_while_the_last_billed_day_is_not_known(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    for n in 0..2 {
        through(&w, n, None).await;
    }
    ends(&w, 1, end_of(ago(3))).await;
    let locker = Wanted::AddAddon { name: "Locker".into(), price_minor: 1_500, cadence: "monthly".into(), until: None, while_frozen: true };
    let ask = NewChange { on: Some(ago(0)), reason: "They want a locker".into(), reason_id: None, waive: false, change: locker };
    let mut tx = w.pool.begin().await.unwrap();
    make_at(&mut tx, &actor(), membership(&w, 0).await, &ask, ago(0).and_time(NaiveTime::from_hms_opt(17, 0, 0).unwrap()).and_utc()).await.unwrap();
    tx.commit().await.unwrap();
    let run = w.billed().await;
    assert_eq!(w.provider_took().await, 1_500);
    assert_eq!(w.get(&format!("/v1/billing/runs/{run}")).await["no_last_day"], 1);
    let days = i64::from(end_of(ago(0)).day());
    assert_eq!(looked_at(&w, run).await, [json!([membership(&w, 0).await, "no_last_day", days, PRICE])], "what the extra cost is paid");
    // A member who leaves is told of the next bill for the extra, and of none as the last one.
    let mut db = w.pool.acquire().await.unwrap();
    let mut known = harbor::memberships::known(&mut db, &[membership(&w, 0).await]).await.unwrap().remove(0);
    known.life.ends_on = Some(end_of(ago(0) + Months::new(2)));
    let ahead = harbor::billing::ahead::of(&mut db, &known).await.unwrap();
    assert_eq!((ahead.no_last_day, ahead.next.map(|p| p.amount_minor)), (true, Some(1_500)));
    assert_eq!(harbor::billing::ahead::last(&mut db, &known).await.unwrap(), None);
    drop(db);
    let mut all = costs(&w).await;
    all.sort_by_key(|c| c[0].as_i64());
    assert_eq!(all, [json!([null, "USD"]), json!([PRICE, "USD"])]);
    w.sound().await;
}

/// Somebody who is frozen since before the first bill owes the days until the freeze, and nothing for it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_was_brought_and_froze_before_the_first_bill_owes_the_days_before(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let freeze = What::Freeze { until: None, code: "ordinary".into(), fee_minor: 0, once_on: None, extends: false, note: None };
    change(&w, 0, ago(3) + Days::new(9), freeze).await;
    through(&w, 0, Some(end_of(ago(4)))).await;
    runs(&w, &[4, 3, 2, 1]).await;
    every_day(&w).await;
    assert_eq!(listed(&w).await, [(ago(3), w.accounts[0], PRICE * 9 / i64::from(end_of(ago(3)).day()))]);
    assert_eq!(every_day(&w).await, 0);
}

/// Makes a membership one that was sold in Harbor on a day, with no other system behind it.
async fn sold_here(w: &World, n: usize, on: NaiveDate) {
    through(w, n, None).await;
    let id = membership(w, n).await;
    w.made_here(id).await;
    sqlx::query("UPDATE memberships.membership SET starts_on = $2 WHERE id = $1").bind(id).bind(on).execute(&w.pool).await.unwrap();
}

/// Takes what waits off the list, as a fault somewhere else could.
async fn lost(w: &World) -> u64 {
    sqlx::query("DELETE FROM billing.missed_days WHERE club_id = $1 AND settled_at IS NULL").bind(w.club).execute(&w.pool).await.unwrap().rows_affected()
}

/// What is known of the days before Harbor's first bill, for each membership.
async fn there_until(w: &World, n: usize) -> Vec<Option<NaiveDate>> {
    let sql = "SELECT there_until FROM billing.billed_days WHERE membership_id = $1 AND billed_by = 'harbor' ORDER BY first_day";
    sqlx::query_scalar(sql).bind(membership(w, n).await).fetch_all(&w.pool).await.unwrap()
}

/// The months before the first bill come back to the list, however they got lost, and nothing another system billed comes with them.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_before_the_first_bill_are_found_again(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good", "good", "good"]).await;
    // Two were sold here, and one of them left before any bill. One was billed there for a month, and one for half a year ahead.
    sold_here(&w, 0, ago(3)).await;
    sold_here(&w, 1, ago(3)).await;
    ends(&w, 1, end_of(ago(3))).await;
    through(&w, 2, Some(end_of(ago(3)))).await;
    through(&w, 3, Some(end_of(ago(0)))).await;
    through(&w, 4, Some(ago(2) + Days::new(9))).await;
    runs(&w, &[3, 2]).await;
    w.billed().await;
    every_day(&w).await;
    let all = listed(&w).await;
    let of = |n: usize| all.iter().filter(|l| l.1 == w.accounts[n]).map(|l| (l.0, l.2)).collect::<Vec<_>>();
    assert_eq!((of(0), of(1)), (vec![(ago(3), PRICE), (ago(2), PRICE)], vec![(ago(3), PRICE)]));
    assert_eq!((of(2), of(3)), (vec![(ago(2), PRICE)], vec![]), "from the day after the last one billed there");
    let whole = i64::from(end_of(ago(2)).day());
    assert_eq!(of(4), [(ago(2), PRICE - PRICE * 10 / whole)]);
    let owes = (w.owes(0).await, w.owes(2).await, w.provider_took().await);

    assert_eq!(lost(&w).await, 5);
    assert_eq!(every_day(&w).await, 5);
    assert_eq!(listed(&w).await, all, "all of them, and no other");
    assert_eq!((w.owes(0).await, w.owes(2).await, w.provider_took().await), owes, "it lists and bills nobody");
    assert_eq!((every_day(&w).await, not_known(&w).await), (0, vec![]));
    w.sound().await;
}

/// A club's first run comes months after Harbor has to bill. What it passes over is found again when it is lost, and nothing from
/// before the day Harbor began to charge.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn months_before_the_first_run_are_found_again(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    through(&w, 0, Some(end_of(ago(4)))).await;
    sold_here(&w, 1, ago(3)).await;
    w.billed().await;
    let all = listed(&w).await;
    let found = |all: &[(NaiveDate, Uuid, i64)]| all.iter().map(|l| (l.0, l.2)).collect::<Vec<_>>();
    assert_eq!(found(&all), [(ago(3), PRICE), (ago(3), PRICE), (ago(2), PRICE), (ago(2), PRICE)]);
    assert_eq!(every_day(&w).await, 0);
    assert_eq!((lost(&w).await, every_day(&w).await), (4, 4));
    assert_eq!(listed(&w).await, all);

    sqlx::query(
        "INSERT INTO platform.run_by (id, club_id, area, runner, charge_from) VALUES (gen_random_uuid(), $1, 'payments', 'here', $2::date + time '12:00')",
    )
    .bind(w.club)
    .bind(ago(2))
    .execute(&w.pool)
    .await
    .unwrap();
    assert_eq!((lost(&w).await, every_day(&w).await), (4, 2));
    assert_eq!(found(&listed(&w).await), [(ago(2), PRICE), (ago(2), PRICE)]);
}

/// Somebody joined after the last run. The next one bills those days, so they are on no list.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_the_next_run_bills_is_not_listed(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    sold_here(&w, 0, ago(1) + Days::new(9)).await;
    runs(&w, &[3, 2, 1]).await;
    assert_eq!((every_day(&w).await, listed(&w).await), (0, vec![]));
    w.billed().await;
    let whole = i64::from(end_of(ago(1)).day());
    assert_eq!(w.provider_took().await, 2 * PRICE - PRICE * 9 / whole);
    assert_eq!((every_day(&w).await, listed(&w).await), (0, vec![]));
    w.sound().await;
}

/// What was let go, credited or written off was billed or decided. The bill keeps the last day of the other system through all of it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_decided_about_days_before_the_first_bill_stays_so(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "declined"]).await;
    sold_here(&w, 0, ago(2)).await;
    for n in 1..3 {
        through(&w, n, Some(end_of(ago(2)))).await;
    }
    runs(&w, &[3, 2]).await;
    w.billed().await;
    w.done("POST", &address(&w, 0, ago(2), "let-go").await, json!({ "amount_minor": PRICE, "reason": "On us" })).await;

    let bill = "SELECT i.id FROM billing.invoice i WHERE i.account_id = $1 AND i.kind = 'invoice'";
    let credited: Vec<Uuid> = sqlx::query_scalar(bill).bind(w.accounts[1]).fetch_all(&w.pool).await.unwrap();
    for id in credited {
        let total: i64 = sqlx::query_scalar("SELECT total_minor FROM billing.invoice WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
        w.done("POST", &format!("/v1/invoices/{id}/credit"), json!({ "amount_minor": total, "reason": "Billed by mistake" })).await;
    }
    let debt: Uuid = sqlx::query_scalar("SELECT id FROM billing.debt_case WHERE account_id = $1").bind(w.accounts[2]).fetch_one(&w.pool).await.unwrap();
    let asked = w.done("POST", &format!("/v1/billing/debts/{debt}/write-off"), json!({ "reason": "Moved abroad" })).await;
    let path = format!("/v1/billing/write-offs/{}", asked["debt"]["write_off"]["id"].as_str().unwrap());
    let second = with_person(&w.app, EVERYTHING).await;
    let r = send(&second, "POST", &path, json!({ "approve": true }), None).await;
    assert!(r.status.is_success(), "{}", r.status);
    assert_eq!(w.owes(2).await, 0);

    at_night(&w).await;
    assert_eq!((every_day(&w).await, listed(&w).await, not_known(&w).await), (0, vec![], vec![]));
    for n in 1..3 {
        assert_eq!(there_until(&w, n).await.into_iter().flatten().collect::<Vec<_>>(), [end_of(ago(2))], "once, with the first bill");
    }
    assert!(there_until(&w, 0).await.iter().all(Option::is_none), "nobody billed this one before Harbor");
    w.sound().await;
}

/// The release before does not know the column. The database fills it, and where nothing says how far another system billed, the
/// member is named without an amount.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_of_the_release_before_keeps_the_last_day_too(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    through(&w, 0, Some(end_of(ago(3)))).await;
    through(&w, 1, None).await;
    runs(&w, &[3, 2, 1]).await;
    for n in 0..2 {
        sqlx::query(
            "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, club_id, amount_minor, tax_rates, prices_include_tax, made_of) VALUES (gen_random_uuid(), $1, $2, $3, 'harbor', $4, 0, '{}', false, '[]')",
        )
        .bind(membership(&w, n).await)
        .bind(ago(1))
        .bind(end_of(ago(1)))
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
        through(&w, n, Some(end_of(ago(1)))).await;
    }
    assert_eq!((there_until(&w, 0).await, there_until(&w, 1).await), (vec![Some(end_of(ago(3)))], vec![None]));
    assert_eq!(every_day(&w).await, 1);
    assert_eq!(listed(&w).await, [(ago(2), w.accounts[0], PRICE)]);
    assert_eq!(not_known(&w).await, [membership(&w, 1).await], "once, and never as if nothing had been billed before");
    assert_eq!(every_day(&w).await, 0);
}

/// The other system billed a year ahead, and Harbor sold them an extra meanwhile.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_extra_is_found_while_the_plan_is_billed_elsewhere(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    through(&w, 0, Some(end_of(ago(0) + Months::new(6)))).await;
    let locker = Wanted::AddAddon { name: "Locker".into(), price_minor: 1_500, cadence: "monthly".into(), until: None, while_frozen: true };
    let ask = NewChange { on: Some(ago(2)), reason: "They want a locker".into(), reason_id: None, waive: false, change: locker };
    let mut tx = w.pool.begin().await.unwrap();
    make_at(&mut tx, &actor(), membership(&w, 0).await, &ask, ago(2).and_time(NaiveTime::from_hms_opt(17, 0, 0).unwrap()).and_utc()).await.unwrap();
    tx.commit().await.unwrap();
    runs(&w, &[3, 2, 1]).await;
    assert_eq!(every_day(&w).await, 1);
    assert_eq!(listed(&w).await, [(ago(2), w.accounts[0], 1_500)]);
    assert_eq!((every_day(&w).await, w.owes(0).await), (0, 0));
}

/// Who pays for what may be incomplete then, so a month is not billed by hand either.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_month_is_billed_by_hand_while_an_import_is_not_finished(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let then = passed_over(&w, 0).await;
    let owes = w.owes(0).await;
    let at = address(&w, 0, then, "bill").await;
    sqlx::query("UPDATE platform.import_batch SET half_written = true, state = 'failed'").execute(&w.pool).await.unwrap();
    let no = w.ask("POST", &at, json!({ "amount_minor": PRICE })).await;
    assert_eq!((no.status, no.body["detail"].as_str()), (StatusCode::CONFLICT, Some(harbor::imports::HALF_WRITTEN)));
    assert_eq!((w.owes(0).await, listed(&w).await.len()), (owes, 1));
    sqlx::query("UPDATE platform.import_batch SET half_written = false, state = 'done'").execute(&w.pool).await.unwrap();
    w.done("POST", &at, json!({ "amount_minor": PRICE })).await;
    assert_eq!(w.owes(0).await, owes + PRICE);
}

/// What is shown for a last billed day: the month, whether a person has to decide, whose it is and the amount.
fn to_bill(said: &Value) -> Vec<(NaiveDate, bool, Uuid, i64)> {
    let day = |v: &Value| v.as_str().unwrap().parse().unwrap();
    let rows = said["bills"].as_array().unwrap().iter();
    rows.map(|b| (day(&b["month"]), b["by_hand"].as_bool().unwrap(), b["account_id"].as_str().unwrap().parse().unwrap(), b["amount_minor"].as_i64().unwrap()))
        .collect()
}

fn as_shown(said: &Value) -> Value {
    said["bills"].as_array().unwrap().iter().map(|b| json!({ "account_id": b["account_id"], "month": b["month"], "amount_minor": b["amount_minor"] })).collect()
}

/// What an account was billed in all.
async fn billed_to(w: &World, n: usize) -> i64 {
    let sql = "SELECT coalesce(sum(l.net_minor), 0)::bigint FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id WHERE i.account_id = $1";
    sqlx::query_scalar(sql).bind(w.accounts[n]).fetch_one(&w.pool).await.unwrap()
}

/// What a person sees before they save the day is what is billed after it: the older months by hand, the others by the next run.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_person_says_until_when_another_system_billed(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    through(&w, 0, None).await;
    runs(&w, &[4, 3, 2, 1]).await;
    let (id, last) = (membership(&w, 0).await, ago(3) + Days::new(9));
    assert_eq!((not_known(&w).await, listed(&w).await), (vec![id], vec![]));
    let path = format!("/v1/billing/unbilled/{id}/billed-through");
    let seen = w.get(&format!("{path}?through={last}")).await;
    let whole = i64::from(end_of(ago(3)).day());
    let part = PRICE - PRICE * 10 / whole;
    let payer = w.accounts[0];
    assert_eq!(to_bill(&seen), [(ago(3), true, payer, part), (ago(2), true, payer, PRICE), (ago(1), false, payer, PRICE), (ago(0), false, payer, PRICE)]);
    assert_eq!((not_known(&w).await, listed(&w).await), (vec![id], vec![]), "it was only looked at");

    let mut body = json!({ "through": last, "reason": "Their last invoice", "shown": as_shown(&seen) });
    body["shown"][0]["amount_minor"] = json!(part + 1);
    assert_eq!(w.ask("POST", &path, body.clone()).await.status, StatusCode::CONFLICT, "something else was shown");
    body["shown"] = as_shown(&seen);
    let said = w.done("POST", &path, body.clone()).await;
    assert_eq!((&said["bills"], &said["through"]), (&seen["bills"], &json!(last)));
    assert_eq!(listed(&w).await, [(ago(3), payer, part), (ago(2), payer, PRICE)]);
    assert_eq!((not_known(&w).await, every_day(&w).await, billed_to(&w, 0).await), (vec![], 0, 0), "nobody is billed by it");
    let who = "SELECT concat_ws('|', actor ->> 'name' <> '', after ->> 'reason', after ->> 'billed_through', jsonb_array_length(after -> 'bills')) FROM platform.audit_log
       WHERE action = 'membership.billed_through_said' AND after ->> 'club_id' = $1::text";
    assert_eq!(w.text(who).await, [format!("t|Their last invoice|{last}|4")]);

    w.billed().await;
    assert_eq!(billed_to(&w, 0).await, 2 * PRICE);
    assert_eq!(listed(&w).await, [(ago(3), payer, part), (ago(2), payer, PRICE)]);
    for (month, amount) in [(ago(3), part), (ago(2), PRICE)] {
        w.done("POST", &address(&w, 0, month, "bill").await, json!({ "amount_minor": amount })).await;
    }
    assert_eq!((billed_to(&w, 0).await, listed(&w).await), (3 * PRICE + part, vec![]), "each day once");
    body["through"] = json!(last + Days::new(1));
    let late = w.ask("POST", &path, body).await;
    assert_eq!(late.status, StatusCode::CONFLICT, "Harbor has billed it: {}", late.body);
    w.sound().await;
}

/// The day before a membership began says that nothing was billed for it before.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_last_billed_day_has_to_be_possible(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    for n in 0..2 {
        through(&w, n, None).await;
    }
    ends(&w, 1, end_of(ago(3))).await;
    sold_here(&w, 2, ago(1)).await;
    runs(&w, &[4, 3, 2, 1]).await;
    let (began, left): (NaiveDate, NaiveDate) = (
        sqlx::query_scalar("SELECT starts_on FROM memberships.membership WHERE id = $1").bind(membership(&w, 0).await).fetch_one(&w.pool).await.unwrap(),
        end_of(ago(3)),
    );
    let today = harbor::db::today(&mut w.pool.acquire().await.unwrap(), Some(w.club)).await.unwrap();
    let day = Days::new(1);
    let say = async |n: usize, through: NaiveDate| {
        let path = format!("/v1/billing/unbilled/{}/billed-through", membership(&w, n).await);
        let seen = w.ask("GET", &format!("{path}?through={through}"), Value::Null).await;
        let said = w.ask("POST", &path, json!({ "through": through, "reason": "x" })).await;
        assert_eq!(seen.status, said.status, "{} and {}", seen.body, said.body);
        (said.status.as_u16(), said.body["field"].as_str().map(String::from))
    };
    let no = (422, Some("through".to_string()));
    assert_eq!(say(0, today + day).await, no, "still to come");
    assert_eq!(say(0, began - day - day).await, no, "before it began");
    assert_eq!(say(1, left + day).await, no, "after it ended");
    assert_eq!(say(2, ago(1)).await, (409, None), "no other system had it");
    assert_eq!(say(0, began - day).await.0, 200);
    assert_eq!(say(0, began - day).await, no, "the day that is known already");
    assert_eq!(say(0, ago(1) - day).await.0, 200, "a later day");
    assert_eq!(say(1, left).await.0, 200);
    assert_eq!(not_known(&w).await, Vec::<Uuid>::new());

    through(&w, 0, None).await;
    let path = format!("/v1/billing/unbilled/{}/billed-through", membership(&w, 0).await);
    let rights = ["billing.read", "billing.write"];
    let key = with_key(&w.app, &rights).await.with("idempotency-key", A_NEW_KEY);
    assert_eq!(key.send("POST", &path, Some(json!({ "through": ago(1), "reason": "x" }))).await.status, StatusCode::FORBIDDEN, "a key");
    let reads = with_person(&w.app, &["billing.read"]).await.with("idempotency-key", A_NEW_KEY);
    assert_eq!(reads.send("POST", &path, Some(json!({ "through": ago(1), "reason": "x" }))).await.status, StatusCode::FORBIDDEN);
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(w.club)
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(say(0, ago(1)).await, (409, None), "another system charges the club");
}

/// Everybody who pays a part sees their own, and is billed that.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_last_billed_day_says_what_each_payer_is_billed(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on) VALUES (gen_random_uuid(), $1, $2, 4000, $3)")
        .bind(membership(&w, 0).await)
        .bind(w.accounts[1])
        .bind(ago(4))
        .execute(&w.pool)
        .await
        .unwrap();
    through(&w, 0, None).await;
    through(&w, 1, Some(end_of(ago(0)))).await;
    runs(&w, &[2, 1]).await;
    let path = format!("/v1/billing/unbilled/{}/billed-through", membership(&w, 0).await);
    let said = w.done("POST", &path, json!({ "through": end_of(ago(1)), "reason": "Their last invoice" })).await;
    let mut found = to_bill(&said);
    found.sort_by_key(|b| b.3);
    assert_eq!(found, [(ago(0), false, w.accounts[1], 4_000), (ago(0), false, w.accounts[0], PRICE - 4_000)]);
    w.billed().await;
    assert_eq!((billed_to(&w, 0).await, billed_to(&w, 1).await), (PRICE - 4_000, 4_000));
    w.sound().await;
}

/// The amounts are before tax where the club adds it, and say so.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_last_billed_day_says_where_tax_is_added(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    through(&w, 0, None).await;
    let path = format!("/v1/billing/unbilled/{}/billed-through?through={}", membership(&w, 0).await, end_of(ago(1)));
    let says = async || {
        let bills = w.get(&path).await["bills"].clone();
        (bills[0]["amount_minor"].as_i64().unwrap(), bills[0]["before_tax"].as_bool().unwrap())
    };
    assert_eq!(says().await, (PRICE, false), "no tax here");
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 88_750, "starts_on": "2020-01-01" } })).await;
    assert_eq!(says().await, (PRICE, false), "the plan is not taxed");
    let plan = w.get(&format!("/v1/clubs/{}/billing", w.club)).await["plans"][0]["plan_id"].clone();
    w.set(json!({ "plan": { "plan_id": plan, "ledger_code": "income", "tax_category": "sales" } })).await;
    assert_eq!(says().await, (PRICE, true));
    sqlx::query("UPDATE billing.club_settings SET prices_include_tax = true WHERE club_id = $1").bind(w.club).execute(&w.pool).await.unwrap();
    assert_eq!(says().await, (PRICE, false), "it is in the price");
}

/// Two people say another day at once. One of them is told that it is known already, or that a later day is.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_last_billed_day_is_said_by_one_at_a_time(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    through(&w, 0, None).await;
    runs(&w, &[2, 1]).await;
    let path = format!("/v1/billing/unbilled/{}/billed-through", membership(&w, 0).await);
    let body = json!({ "through": end_of(ago(1)), "reason": "Their last invoice" });
    let (a, b) = tokio::join!(w.ask("POST", &path, body.clone()), w.ask("POST", &path, body.clone()));
    let mut both = [a.status.as_u16(), b.status.as_u16()];
    both.sort_unstable();
    assert_eq!(both, [200, 422], "{} and {}", a.body, b.body);
    assert_eq!(w.number("SELECT count(*) FROM platform.audit_log WHERE action = 'membership.billed_through_said' AND after ->> 'club_id' = $1::text").await, 1);
}

/// What the other system sends about one member, whose last name also says which file it is.
struct Theirs {
    name: &'static str,
    billed: Option<NaiveDate>,
    state: &'static str,
    ends: Option<NaiveDate>,
    freeze: bool,
}

/// What a load did with the membership, what it asked, and what it says about it.
async fn brings(w: &World, t: &Theirs) -> (i64, i64, usize, Vec<String>) {
    let text = |day: Option<NaiveDate>| day.map(|d| d.to_string()).unwrap_or_default();
    let (joined, from) = (ago(5), ago(0) + Months::new(2));
    let row = format!("Ma0,La,Ca,Pa0,{},{joined},{},{},129.00,USD", t.state, text(t.ends), text(t.billed));
    let files = folder(&[
        ("clubs", "id,name,time_zone,currency,country\nCa,Tidewater a,America/New_York,USD,US\n"),
        ("people", &format!("id,first_name,last_name,birth_date\nPa0,Ada0,{},1980-02-03\n", t.name)),
        ("plans", "id,name,billing_cadence\nLa,One Club,monthly\n"),
        ("memberships", &format!("id,plan_id,club_id,payer_person_id,state,starts_on,ends_on,billed_through,amount,currency\n{row}\n")),
        ("membership_people", "id,membership_id,person_id\nMPa0,Ma0,Pa0\n"),
        ("freezes", &format!("id,membership_id,starts_on,ends_on\n{}", if t.freeze { format!("F1,Ma0,{from},{}\n", end_of(from)) } else { String::new() })),
    ]);
    let done = run_folder(&w.app, &files, "a", true, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let of = done.counts.iter().find(|c| c.file == "memberships").unwrap();
    let told = "SELECT message FROM platform.import_problem WHERE batch_id = $1 AND file = 'memberships'";
    let told = sqlx::query_scalar(told).bind(done.id).fetch_all(&w.pool).await.unwrap();
    (of.updated, of.refused, done.counts.iter().map(|c| c.waiting.len()).sum(), told)
}

/// The member as Harbor has them: last name, last billed day, end and how many freezes.
async fn has(w: &World) -> (String, Option<NaiveDate>, Option<NaiveDate>, i64) {
    sqlx::query_as(
        "SELECT p.last_name, m.billed_through, m.ends_on, (SELECT count(*) FROM memberships.membership_freeze f WHERE f.membership_id = m.id)
         FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id WHERE m.club_id = $1",
    )
    .bind(w.club)
    .fetch_one(&w.pool)
    .await
    .unwrap()
}

async fn says(w: &World, through: NaiveDate) {
    let path = format!("/v1/billing/unbilled/{}/billed-through", membership(w, 0).await);
    w.done("POST", &path, json!({ "through": through, "reason": "Their last invoice" })).await;
}

/// The files of a club have no last billed day, and a person gave it. Everything else in them is still followed, every night.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn files_without_the_day_are_followed_once_a_person_gave_it(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    through(&w, 0, None).await;
    let mut file = Theirs { name: "Mossa", billed: None, state: "active", ends: None, freeze: false };
    let (_, refused, _, told) = brings(&w, &file).await;
    assert!(refused == 1 && told[0].starts_with("billed_through is empty"), "nobody knows the day: {told:?}");

    let last = ago(1) + Days::new(9);
    says(&w, last).await;
    let kept = "SELECT count(*) FROM memberships.billed_through_said s JOIN memberships.membership m ON m.id = s.membership_id
       WHERE m.club_id = $1 AND s.through = m.billed_through AND s.reason = 'Their last invoice' AND s.said_by ->> 'name' <> ''";
    assert_eq!(w.number(kept).await, 1);
    (file.name, file.freeze) = ("Reed", true);
    assert_eq!(brings(&w, &file).await, (1, 0, 0, vec![]), "the row is taken and nothing is said about the day");
    assert_eq!(has(&w).await, ("Reed".into(), Some(last), None, 1));
    assert_eq!(brings(&w, &file).await, (0, 0, 0, vec![]), "the same file again");

    w.billed().await;
    let whole = i64::from(end_of(ago(1)).day());
    let once = PRICE - PRICE * 10 / whole + PRICE;
    assert_eq!(w.provider_took().await, once);
    assert_eq!(brings(&w, &file).await, (0, 0, 0, vec![]), "the night after the bill");
    let ends = end_of(ago(0) + Months::new(2));
    (file.name, file.ends) = ("Lind", Some(ends));
    assert_eq!(brings(&w, &file).await, (1, 0, 0, vec![]));
    assert_eq!(has(&w).await, ("Lind".into(), Some(end_of(ago(0))), Some(ends), 1));
    assert_eq!((another_run(&w).await, w.provider_took().await), (0, once), "no day twice");

    file.billed = Some(last - Days::new(3));
    let (updated, refused, _, told) = brings(&w, &file).await;
    assert!((updated, refused) == (0, 1) && told[0].contains("is billed up to"), "an earlier day: {told:?}");
    file.billed = None;
    assert_eq!(brings(&w, &file).await.1, 0, "without one it is followed again");
    assert_eq!((another_run(&w).await, w.provider_took().await), (0, once));
    w.sound().await;
}

/// The day came from a file, first or after a person gave one. When the next file has none, the row stays out.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_day_that_came_from_a_file_does_not_go_missing(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let mut file = Theirs { name: "Mossa", billed: None, state: "active", ends: None, freeze: false };
    let day = has(&w).await.1;
    let (updated, refused, _, told) = brings(&w, &file).await;
    assert!((updated, refused) == (0, 1) && told[0].starts_with("billed_through is empty"), "{told:?}");
    assert_eq!(has(&w).await.1, day);

    through(&w, 0, None).await;
    says(&w, ago(1) + Days::new(9)).await;
    let later = ago(1) + Days::new(14);
    // As a file leaves it that gave a later day, once somebody said yes to it.
    sqlx::query("UPDATE memberships.membership SET billed_through = $2, version = version + 1 WHERE club_id = $1")
        .bind(w.club)
        .bind(later)
        .execute(&w.pool)
        .await
        .unwrap();
    for _ in 0..2 {
        file.name = "Reed";
        let (updated, refused, _, told) = brings(&w, &file).await;
        assert!((updated, refused) == (0, 1) && told[0].starts_with("billed_through is empty"), "{told:?}");
        assert_eq!(has(&w).await.1.max(Some(later)), has(&w).await.1);
        w.billed().await;
    }
    w.sound().await;
}

/// The files say that somebody left, and not until when they were billed. Harbor bills from the day a person gave up to the last one.
async fn is_billed_to_the_end(w: World, last: NaiveDate, ends: NaiveDate) {
    through(&w, 0, None).await;
    says(&w, last).await;
    let file = Theirs { name: "Mossa", billed: None, state: "ended", ends: Some(ends), freeze: false };
    assert_eq!(brings(&w, &file).await, (1, 0, 0, vec![]));
    assert_eq!(has(&w).await, ("Mossa".into(), Some(last), Some(ends), 0));
    w.billed().await;
    let whole = i64::from(end_of(ends.with_day(1).unwrap()).day());
    let (from, to) = (i64::from(last.day()), i64::from(ends.day()));
    let owed = PRICE * to / whole - PRICE * from / whole;
    for (month, _, amount) in listed(&w).await {
        w.done("POST", &address(&w, 0, month, "bill").await, json!({ "amount_minor": amount })).await;
    }
    assert_eq!(billed_to(&w, 0).await, owed, "the days between, once");
    assert_eq!(brings(&w, &file).await, (0, 0, 0, vec![]));
    assert_eq!((another_run(&w).await, listed(&w).await, billed_to(&w, 0).await), (0, vec![], owed));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_left_last_month_is_billed_to_the_end_after_a_day_by_hand(pool: PgPool) {
    is_billed_to_the_end(world(app(pool), &["good"]).await, ago(1) + Days::new(9), ago(1) + Days::new(19)).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_left_long_ago_is_billed_to_the_end_after_a_day_by_hand(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    runs(&w, &[2, 1]).await;
    is_billed_to_the_end(w, ago(3) + Days::new(9), ago(3) + Days::new(19)).await;
}
