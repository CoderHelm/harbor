//! A month nobody was billed for waits until somebody bills it or decides not to, also when later months are billed since.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, ago, change, club, club_files, end_of, left_out, membership, month, world};
use chrono::{Datelike, Days, NaiveDate, Utc};
use common::{A_NEW_KEY, Browser, Client, actor, app, list_file, program, with_key, with_person};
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

/// An import that says somebody stays after all opens the rest of a month as a change at the desk does.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_an_import_opens_are_listed_at_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let first = month().0;
    let last = first + Days::new(9);
    let boss = with_person(&w.app, &["imports.run"]).await;
    let import = async |billed: NaiveDate, ends_on: Option<NaiveDate>, waits: usize| {
        let files = club_files("a", &["good", "good"], billed, ends_on);
        let asked = run_folder(&w.app, &files, "a", true, &actor()).await.unwrap();
        let waiting: Vec<_> = asked.counts.iter().flat_map(|c| &c.waiting).map(|a| json!({ "number": a.number, "other": a.other, "same": false })).collect();
        assert_eq!(waiting.len(), waits, "{:?}", asked.counts);
        if waits > 0 {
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
    };
    import(first - Days::new(1), Some(last), 0).await;
    w.billed().await;
    assert_eq!(listed(&w).await, []);
    // Harbor charges both by now, so a person says yes to what the file changes.
    import(last, None, 2).await;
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

/// Files call a month paid that was passed over. Nobody bills it by hand before somebody has said who is right, and then once at most.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_that_files_call_paid_is_billed_by_hand_only_after_an_answer(pool: PgPool) {
    let app = app(pool);
    for (name, harbor_is_right) in [("a", true), ("b", false)] {
        let w = club(app.clone(), name, &["good", "good"]).await;
        let then = passed_over(&w, 0).await;
        let (id, took) = (membership(&w, 0).await, w.provider_took().await);
        sqlx::query("INSERT INTO billing.said_paid (id, membership_id, source, paid_to) VALUES (gen_random_uuid(), $1, 'files', $2)")
            .bind(id)
            .bind(end_of(then))
            .execute(&w.pool)
            .await
            .unwrap();
        let (bill, month) = (address(&w, 0, then, "bill").await, json!({ "amount_minor": PRICE }));
        let made =
            "SELECT count(*) FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE i.club_id = $1 AND l.once_key LIKE 'missed:%'";
        let days = "SELECT count(*) FROM billing.missed_days WHERE club_id = $1 AND settled_at IS NOT NULL";
        let no = w.ask("POST", &bill, month.clone()).await;
        assert!(no.status == StatusCode::CONFLICT && no.body.to_string().contains("files of the other system"), "{}", no.body);
        assert_eq!((w.number(made).await, w.number(days).await), (0, 0), "nothing is left of the try");
        assert_eq!(listed(&w).await, [(then, w.accounts[0], PRICE)], "it still waits");
        let no =
            sqlx::query("UPDATE billing.missed_days SET settled_at = now(), settled_by = '{}', how = 'billed' WHERE membership_id = $1 AND settled_at IS NULL")
                .bind(id)
                .execute(&w.pool)
                .await
                .unwrap_err();
        assert!(no.to_string().contains("somebody has to say first"), "the database refuses it as well: {no}");

        let asked = w.get(&format!("/v1/billing/said-paid?club_id={}", w.club)).await["days"][0]["id"].clone();
        let says = json!({ "ids": [asked], "harbor_is_right": harbor_is_right, "reason": "Asked the other system" });
        w.done("POST", &format!("/v1/clubs/{}/billing/said-paid", w.club), says).await;
        let r = w.ask("POST", &bill, month.clone()).await;
        assert_eq!(r.status, if harbor_is_right { StatusCode::CREATED } else { StatusCode::CONFLICT }, "{}", r.body);
        assert_eq!(w.ask("POST", &bill, month).await.status, StatusCode::CONFLICT, "not a second time");
        let once = i64::from(harbor_is_right);
        assert_eq!((w.number(made).await, w.owes(0).await), (once, once * PRICE));
        assert_eq!((listed(&w).await, another_run(&w).await, w.provider_took().await), (vec![], 0, took));
        w.sound().await;
    }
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
    assert_eq!((listed(&w).await, waits(&w).await), (vec![], (0, vec![])));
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
