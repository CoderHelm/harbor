//! The last day of a membership is moved, earlier and later, after its days were billed or let go. Each day is paid for once.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, ago, change, club, end_of, left_out, membership, month, send, world};
use chrono::{Datelike, Days, Months, NaiveDate, Utc};
use common::{actor, app, with_person};
use harbor::memberships::changes::{NewChange, Wanted, make_at};
use harbor_core::membership::{Cadence, Term, What};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PRICE: i64 = 12_900;

/// Nobody was billed for the month before the last one, and the bills after it passed over it.
async fn passed_over(w: &World) -> NaiveDate {
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1")
        .bind(w.club)
        .bind(ago(2) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    w.billed().await;
    ago(2)
}

/// Staff move the last day, or let the member stay. They did so three months ago, when the member had not left yet.
async fn ends(w: &World, n: usize, day: Option<NaiveDate>) {
    let id = membership(w, n).await;
    let last: Option<NaiveDate> = sqlx::query_scalar("SELECT ends_on FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    let change = match (last, day) {
        (last, day) if last == day => return,
        (Some(last), Some(day)) if day > last => Wanted::Extend { ends_on: Some(day) },
        (_, None) => Wanted::Extend { ends_on: None },
        (_, last_day) => Wanted::Cancel { last_day },
    };
    let ask = NewChange { on: None, reason: "They asked for it".into(), reason_id: None, waive: true, change };
    let mut tx = w.pool.begin().await.unwrap();
    make_at(&mut tx, &actor(), id, &ask, ago(3).and_hms_opt(17, 0, 0).unwrap().and_utc()).await.unwrap();
    tx.commit().await.unwrap();
    let now: Option<NaiveDate> = sqlx::query_scalar("SELECT ends_on FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    assert_eq!(now, day);
}

/// What the page says a member still owes for a month that nobody billed.
async fn waits(w: &World, n: usize, month: NaiveDate) -> i64 {
    let id = membership(w, n).await;
    let found = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let own = |m: &&Value| m["membership_id"] == json!(id) && m["month"] == json!(month);
    found["months"].as_array().unwrap().iter().filter(own).map(|m| m["amount_minor"].as_i64().unwrap()).sum()
}

async fn decide(w: &World, n: usize, month: NaiveDate, act: &str, amount: i64) {
    let path = format!("/v1/billing/unbilled/{}/{month}/{act}", membership(w, n).await);
    w.done("POST", &path, json!({ "amount_minor": amount, "reason": "On us" })).await;
}

/// All that was billed for a month and not given back, on bills by hand too. It is the same with every way of writing it down.
async fn billed_for(w: &World, n: usize, month: NaiveDate) -> i64 {
    let bills = "SELECT coalesce(sum(CASE i.kind WHEN 'credit_note' THEN -1 ELSE 1 END * (l.net_minor + l.tax_minor)), 0)::bigint
         FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id LEFT JOIN billing.correction c ON c.id = l.correction_id LEFT JOIN billing.billed_days d ON d.id = coalesce(l.billed_days_id, c.billed_days_id)
         WHERE l.membership_id = $1 AND (d.first_day BETWEEN $2 AND $3 OR (d.id IS NULL AND l.once_key LIKE 'missed:%'))";
    sqlx::query_scalar(bills).bind(membership(w, n).await).bind(month).bind(end_of(month)).fetch_one(&w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_after_a_bill_by_hand_are_open_when_the_last_day_moves_later(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let then = passed_over(&w).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    let ten_days = waits(&w, 0, then).await;
    assert!(ten_days > 0 && ten_days < PRICE, "{ten_days}");
    decide(&w, 0, then, "bill", ten_days).await;
    ends(&w, 0, Some(end_of(then))).await;
    assert_eq!(waits(&w, 0, then).await, PRICE - ten_days, "the days that are on no bill");
    decide(&w, 0, then, "bill", PRICE - ten_days).await;
    assert_eq!((waits(&w, 0, then).await, billed_for(&w, 0, then).await), (0, PRICE));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_a_person_let_go_stay_let_go_and_no_others_do(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let then = passed_over(&w).await;
    decide(&w, 0, then, "let-go", PRICE).await;
    ends(&w, 1, Some(then + Days::new(9))).await;
    let ten_days = waits(&w, 1, then).await;
    decide(&w, 1, then, "let-go", ten_days).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    w.billed().await;
    assert_eq!((waits(&w, 0, then).await, waits(&w, 1, then).await), (0, 0));
    for n in 0..2 {
        ends(&w, n, Some(end_of(then))).await;
    }
    assert_eq!((waits(&w, 0, then).await, waits(&w, 1, then).await), (0, PRICE - ten_days));
    assert_eq!((billed_for(&w, 0, then).await, billed_for(&w, 1, then).await), (0, 0));
    w.sound().await;
}

/// Three runs in a row left the member out, and a person answered for the oldest month alone.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_open_again_are_listed_whichever_runs_wait_for_the_member(pool: PgPool) {
    for newest_later in [false, true] {
        let w = club(app(pool.clone()), if newest_later { "b" } else { "a" }, &["good"]).await;
        w.let_days_go_back().await;
        sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1")
            .bind(w.club)
            .bind(ago(3) - Days::new(1))
            .execute(&w.pool)
            .await
            .unwrap();
        for months in if newest_later { vec![3, 2] } else { vec![3, 2, 1] } {
            left_out(&w, 0, months).await;
        }
        ends(&w, 0, Some(ago(3) + Days::new(2))).await;
        let three = waits(&w, 0, ago(3)).await;
        assert!(three > 0 && three < PRICE, "{three}");
        decide(&w, 0, ago(3), "let-go", three).await;
        assert_eq!(waits(&w, 0, ago(3)).await, 0);
        ends(&w, 0, None).await;
        assert_eq!((waits(&w, 0, ago(3)).await, waits(&w, 0, ago(2)).await), (PRICE - three, PRICE), "the newest run later: {newest_later}");
        if newest_later {
            left_out(&w, 0, 1).await;
        }
        for (months, owed) in [(3, PRICE - three), (2, PRICE), (1, PRICE)] {
            assert_eq!(waits(&w, 0, ago(months)).await, owed, "{months} months ago, the newest run later: {newest_later}");
        }
        decide(&w, 0, ago(3), "bill", PRICE - three).await;
        assert_eq!((waits(&w, 0, ago(3)).await, billed_for(&w, 0, ago(3)).await), (0, PRICE - three));
        w.sound().await;
    }
}

/// What the run that waits for somebody counts, and who is named for which month.
async fn counted(w: &World, run: Uuid) -> (i32, Value) {
    let left: i32 = sqlx::query_scalar("SELECT left_over::int FROM billing.run WHERE id = $1").bind(run).fetch_one(&w.pool).await.unwrap();
    let page = w.get(&format!("/v1/billing?club_id={}", w.club)).await;
    let named: Vec<Value> = page["left_out"].as_array().unwrap().iter().map(|l| json!([l["month"], l["payers"]])).collect();
    (left, json!(named))
}

/// The run of the month after still looks at the days that opened, and they are on the list by themselves too.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_a_waiting_run_looks_at_too_are_listed_and_billed_once(pool: PgPool) {
    let w = club(app(pool), "a", &["good"]).await;
    w.let_days_go_back().await;
    let back = "UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1";
    sqlx::query(back).bind(w.club).bind(ago(3) - Days::new(1)).execute(&w.pool).await.unwrap();
    let run = left_out(&w, 0, 2).await;
    let before = counted(&w, run).await;
    ends(&w, 0, Some(ago(3) + Days::new(2))).await;
    let three = waits(&w, 0, ago(3)).await;
    assert!(three > 0 && three < PRICE, "{three}");
    decide(&w, 0, ago(3), "let-go", three).await;
    ends(&w, 0, None).await;

    let rest = PRICE - three;
    let list = w.get(&format!("/v1/billing/unbilled?club_id={}", w.club)).await;
    let rows: Vec<Value> = list["months"].as_array().unwrap().iter().map(|m| json!([m["month"], m["from"], m["to"], m["amount_minor"]])).collect();
    let then = ago(3) + Days::new(3);
    assert_eq!(json!(rows), json!([[ago(3), then, end_of(ago(3)), rest], [ago(2), ago(2), end_of(ago(2)), PRICE]]));
    assert_eq!((&list["count"], counted(&w, run).await), (&json!(2), (1, json!([[ago(2), 1], [ago(3), 1]]))));

    decide(&w, 0, ago(3), "bill", rest).await;
    assert_eq!((billed_for(&w, 0, ago(3)).await, waits(&w, 0, ago(3)).await, waits(&w, 0, ago(2)).await), (rest, 0, PRICE));
    assert_eq!(counted(&w, run).await, before, "the run waits for its own month, as at first");
    decide(&w, 0, ago(2), "bill", PRICE).await;
    assert_eq!((billed_for(&w, 0, ago(2)).await, counted(&w, run).await), (PRICE, (0, json!([]))));
    w.billed().await;
    assert_eq!((billed_for(&w, 0, ago(3)).await, billed_for(&w, 0, ago(2)).await), (rest, PRICE), "no run bills them again");
    w.sound().await;
}

/// Some days of a month are kept by themselves, then a run of that month leaves the member out, and then more of its days open.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_open_beside_kept_ones_are_listed_with_them(pool: PgPool) {
    let w = club(app(pool), "a", &["good", "good"]).await;
    w.let_days_go_back().await;
    let then = ago(2);
    let back = "UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1";
    sqlx::query(back).bind(w.club).bind(then - Days::new(1)).execute(&w.pool).await.unwrap();
    left_out(&w, 1, 2).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    let kept: (NaiveDate, NaiveDate) = sqlx::query_as("SELECT first_day, last_day FROM billing.missed_days WHERE membership_id = $1")
        .bind(membership(&w, 0).await)
        .fetch_one(&w.pool)
        .await
        .unwrap();
    assert_eq!(kept, (then, then + Days::new(9)));
    let ten = waits(&w, 0, then).await;
    left_out(&w, 0, 2).await;
    assert_eq!(waits(&w, 0, then).await, ten, "kept and with the run, and listed once");
    ends(&w, 0, Some(end_of(then))).await;
    assert_eq!(waits(&w, 0, then).await, PRICE);
    decide(&w, 0, then, "bill", PRICE).await;
    assert_eq!((waits(&w, 0, then).await, billed_for(&w, 0, then).await), (0, PRICE));
    w.sound().await;
}

/// A person decides about a month after the run was started, so the run bills the member nothing. It still bills the member's payer for
/// a part of another membership.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_a_run_left_out_of_a_bill_are_listed_until_the_next_one(pool: PgPool) {
    let w = club(app(pool), "a", &["good", "good"]).await;
    w.let_days_go_back().await;
    let back = "UPDATE memberships.membership SET billed_through = $2 WHERE account_id = $1";
    sqlx::query(back).bind(w.accounts[1]).bind(ago(1) - Days::new(1)).execute(&w.pool).await.unwrap();
    shared(&w, json!({ "amount_minor": 5_000 })).await;
    left_out(&w, 1, 1).await;
    let run = w.started().await;
    decide(&w, 1, ago(1), "let-go", PRICE).await;
    assert!(harbor::billing::runs::bill(&common::program(&w.app).await, run, None).await.unwrap());
    assert_eq!(paid_by(&w, ago(0)).await, (PRICE - 5_000, 5_000));
    assert_eq!((waits(&w, 1, ago(1)).await, waits(&w, 1, ago(0)).await, billed_for(&w, 1, ago(0)).await), (0, PRICE, 0));
    w.billed().await;
    assert_eq!((waits(&w, 1, ago(0)).await, billed_for(&w, 1, ago(0)).await, billed_for(&w, 1, ago(1)).await), (0, PRICE, 0));
    w.sound().await;
}

/// Another payer has a part of what the first member pays.
async fn shared(w: &World, part: Value) {
    let split = "INSERT INTO billing.split (id, membership_id, account_id, amount_minor, share_ppm, starts_on)
         SELECT gen_random_uuid(), $1, $2, (x ->> 'amount_minor')::bigint, (x ->> 'share_ppm')::int, $3 FROM (SELECT $4::jsonb AS x) y";
    sqlx::query(split).bind(membership(w, 0).await).bind(w.accounts[1]).bind(ago(4)).bind(part).execute(&w.pool).await.unwrap();
}

/// What the member and the other payer were billed for a month of the first membership, less what they got back.
async fn paid_by(w: &World, month: NaiveDate) -> (i64, i64) {
    let sql = "SELECT coalesce(sum(x.minor) FILTER (WHERE x.account_id = $4), 0)::bigint, coalesce(sum(x.minor) FILTER (WHERE x.account_id = $5), 0)::bigint
         FROM billing.billed_days d CROSS JOIN LATERAL (
           SELECT i.account_id, l.net_minor + l.tax_minor AS minor FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.billed_days_id = d.id
           UNION ALL SELECT account_id, net_minor + tax_minor FROM billing.correction WHERE billed_days_id = d.id) x
         WHERE d.membership_id = $1 AND d.first_day BETWEEN $2 AND $3";
    let q = sqlx::query_as(sql).bind(membership(w, 0).await).bind(month).bind(end_of(month));
    q.bind(w.accounts[0]).bind(w.accounts[1]).fetch_one(&w.pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fixed_amount_counts_once_a_month_however_many_bills_it_comes_in(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    shared(&w, json!({ "amount_minor": 5_000 })).await;
    let then = passed_over(&w).await;
    assert_eq!((paid_by(&w, ago(1)).await, paid_by(&w, ago(0)).await), ((7_900, 5_000), (7_900, 5_000)), "each month has its own");
    ends(&w, 0, Some(then + Days::new(9))).await;
    let ten = waits(&w, 0, then).await;
    decide(&w, 0, then, "bill", ten).await;
    assert_eq!(paid_by(&w, then).await, (0, ten));
    ends(&w, 0, None).await;
    decide(&w, 0, then, "bill", PRICE - ten).await;
    assert_eq!(paid_by(&w, then).await, (PRICE - 5_000, 5_000), "the second bill takes what is left");
    w.billed().await;
    assert_eq!(paid_by(&w, then).await, (PRICE - 5_000, 5_000), "nothing is divided anew");

    // Five days are left of the first bill, and what was given back is free for the next one, once.
    ends(&w, 0, Some(then + Days::new(4))).await;
    w.billed().await;
    let five = PRICE * 5 / i64::from(end_of(then).day());
    assert_eq!(paid_by(&w, then).await, (0, five));
    ends(&w, 0, None).await;
    w.billed().await;
    assert_eq!(paid_by(&w, then).await, (PRICE - 5_000, 5_000));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_a_credit_gave_back_of_a_fixed_amount_is_taken_once_by_a_later_bill(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    shared(&w, json!({ "amount_minor": 5_000 })).await;
    let then = passed_over(&w).await;
    let of = i64::from(end_of(then).day());
    ends(&w, 0, Some(then + Days::new(9))).await;
    decide(&w, 0, then, "bill", PRICE * 10 / of).await;
    ends(&w, 0, Some(then + Days::new(4))).await;
    w.billed().await;
    assert_eq!(paid_by(&w, then).await, (0, PRICE * 5 / of));
    // The bill by hand comes before the run that asks for the days of the first one again.
    ends(&w, 0, None).await;
    decide(&w, 0, then, "bill", PRICE - PRICE * 10 / of).await;
    assert_eq!(paid_by(&w, then).await.1, 5_000);
    w.billed().await;
    assert_eq!(paid_by(&w, then).await, (PRICE - 5_000, 5_000));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_takes_what_is_left_of_a_fixed_amount_as_its_preview_says(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    shared(&w, json!({ "amount_minor": 5_000 })).await;
    w.let_days_go_back().await;
    let then = ago(1);
    let through = "UPDATE memberships.membership SET billed_through = $2 WHERE id = $1";
    sqlx::query(through).bind(membership(&w, 0).await).bind(then - Days::new(1)).execute(&w.pool).await.unwrap();
    left_out(&w, 0, 1).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    let ten = waits(&w, 0, then).await;
    decide(&w, 0, then, "bill", ten).await;
    ends(&w, 0, None).await;
    // The next run bills the rest of that month and this one.
    let id = membership(&w, 0).await;
    let ahead = w.get(&format!("/v1/memberships/{id}/shares")).await["bills"][0]["payers"].clone();
    let shown = |account: Uuid| ahead.as_array().unwrap().iter().find(|p| p["account_id"] == json!(account)).unwrap()["total_minor"].as_i64().unwrap();
    assert_eq!((shown(w.accounts[0]), shown(w.accounts[1])), (2 * PRICE - ten - (10_000 - ten), 10_000 - ten));
    w.billed().await;
    assert_eq!((paid_by(&w, then).await, paid_by(&w, ago(0)).await), ((7_900, 5_000), (7_900, 5_000)));
    w.sound().await;
}

/// The member and the other payer over all the months.
async fn paid_in_all(w: &World) -> (i64, i64) {
    let mut out = (0, 0);
    for month in (0..=5).map(ago) {
        let (own, other) = paid_by(w, month).await;
        out = (out.0 + own, out.1 + other);
    }
    out
}

async fn yearly_plan(w: &World) -> Uuid {
    let plan = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Yearly', 'yearly')").bind(plan).execute(&w.pool).await.unwrap();
    plan
}

/// The bills of a year begin in one month and end in another one, and the year has one fixed amount.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_fixed_amount_counts_once_in_a_year_that_is_billed_in_parts(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET plan_id = $2, starts_on = $3, billed_through = NULL WHERE id = $1")
        .bind(membership(&w, 0).await)
        .bind(yearly_plan(&w).await)
        .bind(ago(4) + Days::new(14))
        .execute(&w.pool)
        .await
        .unwrap();
    shared(&w, json!({ "amount_minor": 5_000 })).await;
    left_out(&w, 0, 4).await;
    ends(&w, 0, Some(ago(1) + Days::new(19))).await;
    let first = waits(&w, 0, ago(4)).await;
    assert!(first > 0 && first < 5_000, "{first}");
    decide(&w, 0, ago(4), "bill", first).await;
    assert_eq!(paid_in_all(&w).await, (0, first));
    let to: NaiveDate = sqlx::query_scalar("SELECT last_day FROM billing.billed_days WHERE membership_id = $1 AND billed_by = 'harbor'")
        .bind(membership(&w, 0).await)
        .fetch_one(&w.pool)
        .await
        .unwrap();
    assert_eq!(to, ago(1) + Days::new(19), "one bill over four months");
    ends(&w, 0, None).await;
    w.billed().await;
    assert_eq!(paid_in_all(&w).await, (PRICE - 5_000, 5_000), "the rest of the year takes what is left");
    w.billed().await;
    assert_eq!(paid_in_all(&w).await, (PRICE - 5_000, 5_000));
    w.sound().await;
}

/// A year from two months ago at one price, changed to a plan paid by the month at another price after 19 days. The months since are billed,
/// and then a person bills the first one by hand. The other payer has a fixed amount.
async fn year_cut_short(w: &World, year: i64, month: i64) -> Uuid {
    w.let_days_go_back().await;
    let id = membership(w, 0).await;
    let monthly: Uuid = sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    let yearly = yearly_plan(w).await;
    let then = ago(2);
    let change_plan = What::ChangePlan {
        from_plan: yearly,
        term: Term {
            from: then + Days::new(19),
            plan_id: monthly,
            plan: "Monthly".into(),
            cadence: Cadence::Monthly,
            covers: 1,
            notice_days: 0,
            club_id: w.club,
            account_id: w.accounts[0],
            currency: "USD".into(),
        },
        amount_minor: month,
        reason: "list_price".into(),
        note: None,
        approved_by: None,
        commitment_ends_on: None,
        keep: None,
        published: None,
    };
    sqlx::query("UPDATE memberships.membership SET plan_id = $2, starts_on = $3, billed_through = $4 WHERE id = $1")
        .bind(id)
        .bind(yearly)
        .bind(then)
        .bind(then - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE memberships.membership_price_line SET amount_minor = $2 WHERE membership_id = $1").bind(id).bind(year).execute(&w.pool).await.unwrap();
    let change = change(w, 0, then + Days::new(19), change_plan).await;
    shared(w, json!({ "amount_minor": 5_000 })).await;
    w.billed().await;
    assert_eq!((paid_by(w, ago(1)).await, paid_by(w, ago(0)).await.1), ((month - 5_000, 5_000), 5_000));
    let open = waits(w, 0, then).await;
    assert!(open > 0, "{open}");
    decide(w, 0, then, "bill", open).await;
    assert_eq!(paid_by(w, then).await, ((open - 5_000).max(0), open.min(5_000)));
    change
}

/// A year that was cut short by a plan paid by the month has nothing to do with the bills of the months after it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_months_after_a_year_take_nothing_of_its_fixed_amount(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    year_cut_short(&w, PRICE, PRICE).await;
    w.sound().await;
}

/// Whom the check after a run names for more than a fixed amount, and how much more.
async fn above(w: &World, run: Uuid) -> Vec<(Uuid, i64)> {
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    let id = json!(membership(w, 0).await);
    for list in ["listed", "corrected_next", "credit_left", "old_days"] {
        println!("{list}: {}", check[list]);
    }
    let named = check["listed"].as_array().unwrap().iter().filter(|l| l["reason"] == "fixed_above");
    named
        .map(|l| {
            assert_eq!(l["membership_id"], id);
            assert!(l["note"].as_str().unwrap().contains("a fixed 50.00 USD for the year and were billed"), "{l}");
            (l["account_id"].as_str().unwrap().parse().unwrap(), l["amount_minor"].as_i64().unwrap())
        })
        .collect()
}

/// The change to the plan paid by the month is undone after months of it were billed. They are part of the year again, which has one
/// fixed amount, and nobody takes back what the bills of these months took. The bill for the rest of the year takes only what is left. When
/// more than one amount was taken, the check says so until a person gave it back.
async fn the_year_is_whole_again(w: &World, year: i64, month: i64, taken: Option<i64>) -> Uuid {
    let change = year_cut_short(w, year, month).await;
    let undone = "UPDATE memberships.membership_change SET state = 'undone', undone_at = now(), undone_by = made_by WHERE id = $1";
    sqlx::query(undone).bind(change).execute(&w.pool).await.unwrap();
    let named: Vec<(Uuid, i64)> = taken.iter().map(|t| (w.accounts[1], t - 5_000)).collect();
    let whole = (ago(2) + Months::new(12) - ago(2)).num_days();
    let days = (end_of(ago(0)) + Days::new(1) - ago(2)).num_days();
    for _ in 0..2 {
        let run = w.billed().await;
        let (own, other) = paid_in_all(w).await;
        assert_eq!(own + other, year * days / whole, "what the days so far cost in a year");
        assert!(taken.map_or(other <= 5_000, |t| other == t), "{other}");
        assert_eq!(above(w, run).await, named);
        w.sound().await;
    }
    let run = w.looked_at(month_after(), false).await;
    w.say_start(run).await;
    assert!(harbor::billing::runs::bill(&common::program(&w.app).await, run, None).await.unwrap());
    let (so_far, rest) = (paid_in_all(w).await, paid_by(w, month_after()).await);
    let other = taken.unwrap_or(5_000);
    assert_eq!((so_far.0 + rest.0, so_far.1 + rest.1), (year - other, other), "the rest takes only what is left");
    assert_eq!(above(w, run).await, named);
    w.sound().await;
    run
}

fn month_after() -> NaiveDate {
    ago(0) + Months::new(1)
}

/// Each month costs less in the year than the fixed amount, so what they cost now leaves some of it for the rest.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cheap_months_that_are_part_of_a_year_again_leave_the_rest_of_its_fixed_amount(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    the_year_is_whole_again(&w, PRICE, PRICE, None).await;
}

/// Credit for this membership counts in full. A credit note is for all that is on the bill, so only the part of this membership counts.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn dear_months_that_are_part_of_a_year_again_keep_their_bills_and_are_named(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let run = the_year_is_whole_again(&w, 120_000, PRICE, Some(15_000)).await;
    let credit = async |amount: i64| {
        let body = json!({ "amount_minor": amount, "reason": "Taken twice", "membership_id": membership(&w, 0).await });
        w.done("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[1]), body).await;
    };
    credit(6_000).await;
    assert_eq!(above(&w, run).await, [(w.accounts[1], 4_000)]);
    let shared = membership(&w, 0).await;
    let sql = "SELECT i.id FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id JOIN billing.billed_days d ON d.id = l.billed_days_id WHERE i.account_id = $1 AND l.membership_id = $2 AND d.first_day = $3 AND i.kind = 'invoice'";
    let bill: Uuid = sqlx::query_scalar(sql).bind(w.accounts[1]).bind(shared).bind(ago(1)).fetch_one(&w.pool).await.unwrap();
    w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": 1_000, "reason": "Taken twice" })).await;
    let of_it = "SELECT sum(l.net_minor + l.tax_minor)::bigint FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id WHERE i.credits_id = $1 AND l.membership_id = $2";
    let part: i64 = sqlx::query_scalar(of_it).bind(bill).bind(shared).fetch_one(&w.pool).await.unwrap();
    assert!(part > 0 && part < 1_000, "their own membership is on the same bill, so only a part is for this one: {part}");
    assert_eq!(above(&w, run).await, [(w.accounts[1], 4_000 - part)]);
    credit(4_000 - part).await;
    assert_eq!(above(&w, run).await, []);
    w.sound().await;
}

/// A person can say that credit is for a membership this payer paid a part of, also when the part has ended, and for no other.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn credit_is_only_for_a_membership_that_the_payer_was_billed_for(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    shared(&w, json!({ "amount_minor": 5_000 })).await;
    let shared = membership(&w, 0).await;
    let parts = async |list: &str| {
        let account = w.get(&format!("/v1/billing/accounts/{}", w.accounts[1])).await;
        account[list].as_array().unwrap().iter().map(|s| s["membership_id"].as_str().unwrap().parse().unwrap()).collect::<Vec<Uuid>>()
    };
    let ends = "UPDATE billing.split SET ends_on = $2 WHERE membership_id = $1";
    let gone = Utc::now().date_naive() - Days::new(2);
    assert_eq!((parts("splits").await, parts("ended_splits").await), (vec![shared], vec![]));
    sqlx::query(ends).bind(shared).bind(gone).execute(&w.pool).await.unwrap();
    assert_eq!((parts("splits").await, parts("ended_splits").await), (vec![], vec![]), "nothing was billed for it");
    sqlx::query(ends).bind(shared).bind(None::<NaiveDate>).execute(&w.pool).await.unwrap();
    w.billed().await;
    sqlx::query(ends).bind(shared).bind(gone).execute(&w.pool).await.unwrap();
    assert_eq!((parts("splits").await, parts("ended_splits").await), (vec![], vec![shared]));

    let body = json!({ "amount_minor": 1_000, "reason": "Taken twice", "membership_id": shared });
    w.done("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[1]), body.clone()).await;
    let r = w.ask("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[2]), body).await;
    assert_eq!((r.status, &r.body["field"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!("membership_id")), "{}", r.body);
    let given = "SELECT e.account_id, count(DISTINCT t.id) FROM billing.ledger_txn t JOIN billing.ledger_entry e ON e.txn_id = t.id WHERE t.kind = 'credit_given' AND e.account_id IS NOT NULL GROUP BY 1";
    let given: Vec<(Uuid, i64)> = sqlx::query_as(given).fetch_all(&w.pool).await.unwrap();
    assert_eq!(given, [(w.accounts[1], 1)], "nothing is given when it is refused");
    w.sound().await;
}

/// A day costs the same by the month and by the year, so nothing about the days themselves has changed.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn months_of_the_same_price_that_are_part_of_a_year_again_are_named(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let year = (ago(2) + Months::new(12) - ago(2)).num_days();
    the_year_is_whole_again(&w, 430 * year, 430 * i64::from(end_of(ago(1)).day()), Some(15_000)).await;
}

/// A person takes the bill of the other payer off again. The month has had its fixed amount all the same.
async fn taken_off_by_a_person(w: &World, takes_off: impl AsyncFnOnce(&World, Uuid, i64)) {
    shared(w, json!({ "amount_minor": 5_000 })).await;
    let then = passed_over(w).await;
    ends(w, 0, Some(then + Days::new(19))).await;
    let first = waits(w, 0, then).await;
    assert!(first > 5_000 && first < PRICE, "{first}");
    decide(w, 0, then, "bill", first).await;
    assert_eq!(paid_by(w, then).await, (first - 5_000, 5_000));
    let sql = "SELECT i.id FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id JOIN billing.billed_days d ON d.id = l.billed_days_id WHERE i.account_id = $1 AND d.first_day = $2 AND i.kind = 'invoice'";
    let bill: Uuid = sqlx::query_scalar(sql).bind(w.accounts[1]).bind(then).fetch_one(&w.pool).await.unwrap();
    takes_off(w, bill, 5_000).await;
    ends(w, 0, None).await;
    decide(w, 0, then, "bill", PRICE - first).await;
    assert_eq!(paid_by(w, then).await, (PRICE - 5_000, 5_000), "the rest of the month is the member's");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_credit_note_by_a_person_frees_nothing_of_a_fixed_amount(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    taken_off_by_a_person(&w, async |w, bill, amount| {
        w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": amount, "reason": "On us" })).await;
    })
    .await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_credit_to_the_payer_frees_nothing_of_a_fixed_amount(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    taken_off_by_a_person(&w, async |w, _, amount| {
        let body = json!({ "amount_minor": amount, "reason": "On us", "membership_id": membership(w, 0).await });
        w.done("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[1]), body).await;
    })
    .await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_that_is_written_off_keeps_its_fixed_amount(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    taken_off_by_a_person(&w, async |w, bill, amount| {
        let debt = Uuid::now_v7();
        sqlx::query("INSERT INTO billing.debt_case (id, club_id, account_id, opened_on) VALUES ($1, $2, $3, platform.today($2))")
            .bind(debt)
            .bind(w.club)
            .bind(w.accounts[1])
            .execute(&w.pool)
            .await
            .unwrap();
        let asked = w.done("POST", &format!("/v1/billing/debts/{debt}/write-off"), json!({ "amount_minor": amount, "reason": "Moved abroad" })).await;
        let other = with_person(&w.app, &["billing.read", "billing.refund"]).await;
        let path = format!("/v1/billing/write-offs/{}", asked["debt"]["write_off"]["id"].as_str().unwrap());
        let r = send(&other, "POST", &path, json!({ "approve": true }), None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let gone = "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.settlement WHERE invoice_id = $1 AND kind = 'write_off'";
        assert_eq!(sqlx::query_scalar::<_, i64>(gone).bind(bill).fetch_one(&w.pool).await.unwrap(), amount);
    })
    .await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_share_in_percent_is_taken_of_each_bill(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    shared(&w, json!({ "share_ppm": 500_000 })).await;
    let then = passed_over(&w).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    let ten = waits(&w, 0, then).await;
    decide(&w, 0, then, "bill", ten).await;
    ends(&w, 0, None).await;
    decide(&w, 0, then, "bill", PRICE - ten).await;
    let half = |minor: i64| (minor + 1) / 2;
    assert_eq!(paid_by(&w, then).await.1, half(ten) + half(PRICE - ten));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_were_given_back_are_billed_again_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let then = passed_over(&w).await;
    decide(&w, 0, then, "bill", PRICE).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    w.billed().await;
    let ten_days = billed_for(&w, 0, then).await;
    assert!(ten_days > 0 && ten_days < PRICE, "the days after the last one are given back: {ten_days}");
    ends(&w, 0, Some(end_of(then))).await;
    for _ in 0..2 {
        w.billed().await;
        assert_eq!((waits(&w, 0, then).await, billed_for(&w, 0, then).await), (0, PRICE));
    }
    w.sound().await;
}

/// The run of a month left two members out, and a person decided about their first ten days. Then the last day moves.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_open_after_a_decision_are_listed_at_once(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1")
        .bind(w.club)
        .bind(ago(1) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    let then = ago(1);
    let mut rest = Vec::new();
    for (n, act) in ["bill", "let-go"].into_iter().enumerate() {
        left_out(&w, n, 1).await;
        ends(&w, n, Some(then + Days::new(9))).await;
        let ten_days = waits(&w, n, then).await;
        decide(&w, n, then, act, ten_days).await;
        assert_eq!(waits(&w, n, then).await, 0);
        ends(&w, n, None).await;
        assert_eq!(waits(&w, n, then).await, PRICE - ten_days, "{act}: the days nobody decided about");
        rest.push(PRICE - ten_days);
    }
    // The next run looks one month back and bills them by itself.
    w.billed().await;
    assert_eq!((waits(&w, 0, then).await, billed_for(&w, 0, then).await), (0, PRICE));
    assert_eq!((waits(&w, 1, then).await, billed_for(&w, 1, then).await), (0, rest[1]));
    w.sound().await;
}

/// No run comes any more for a member who has left and whose month is long over.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_of_a_member_who_is_gone_wait_for_a_person(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1")
        .bind(w.club)
        .bind(ago(3) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    let then = ago(3);
    left_out(&w, 0, 3).await;
    ends(&w, 0, Some(then + Days::new(9))).await;
    let ten_days = waits(&w, 0, then).await;
    decide(&w, 0, then, "bill", ten_days).await;
    ends(&w, 0, Some(then + Days::new(19))).await;
    let more = waits(&w, 0, then).await;
    assert!(more > 0 && more < PRICE - ten_days, "{more}");
    w.billed().await;
    assert_eq!(waits(&w, 0, then).await, more, "a run does not bill what is this old");
    decide(&w, 0, then, "bill", more).await;
    assert_eq!((waits(&w, 0, then).await, billed_for(&w, 0, then).await), (0, ten_days + more));
    w.sound().await;
}

/// The same after a run that billed the days there were.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_open_after_a_run_are_listed_at_once(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let this = month().0;
    ends(&w, 0, Some(this + Days::new(9))).await;
    w.billed().await;
    let ten_days = billed_for(&w, 0, this).await;
    assert_eq!(waits(&w, 0, this).await, 0);
    ends(&w, 0, None).await;
    assert_eq!(waits(&w, 0, this).await, PRICE - ten_days);
    for _ in 0..2 {
        w.billed().await;
        assert_eq!((waits(&w, 0, this).await, billed_for(&w, 0, this).await), (0, PRICE));
    }
    w.sound().await;
}

/// The same for days that a run billed.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_a_run_billed_follow_the_last_day(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    passed_over(&w).await;
    let last = ago(1);
    assert_eq!(billed_for(&w, 0, last).await, PRICE);
    let mut seen = Vec::new();
    for day in [last + Days::new(9), end_of(last), last + Days::new(19), last + Days::new(9), end_of(last)] {
        ends(&w, 0, Some(day)).await;
        w.billed().await;
        w.billed().await;
        seen.push(billed_for(&w, 0, last).await);
    }
    assert!(seen[0] < seen[2] && seen[2] < PRICE, "{seen:?}");
    assert_eq!((seen[1], seen[3], seen[4]), (PRICE, seen[0], PRICE));
    w.sound().await;
}

/// Makes the bill by hand of a member look like one of the release before. It recorded no days, and settled the whole month.
async fn as_before(w: &World, n: usize, month: NaiveDate) {
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    let id = membership(w, n).await;
    for sql in [
        "UPDATE billing.invoice_line l SET billed_days_id = NULL, period_start = NULL, period_end = NULL FROM billing.billed_days d WHERE d.id = l.billed_days_id AND d.membership_id = $1 AND d.first_day = $2",
        "DELETE FROM billing.billed_days WHERE membership_id = $1 AND first_day = $2",
        "DELETE FROM billing.missed_days WHERE membership_id = $1 AND settled_at IS NULL AND first_day > $2 AND first_day < $2 + interval '1 month'",
        "UPDATE billing.missed_days SET last_day = ($2 + interval '1 month')::date - 1 WHERE membership_id = $1 AND first_day = $2",
    ] {
        assert!(sqlx::query(sql).bind(id).bind(month).execute(&mut *tx).await.unwrap().rows_affected() < 2);
    }
    tx.commit().await.unwrap();
}

/// Such a bill is final. Nobody is billed or paid back for it by itself, and the page says who has to do it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_older_bill_by_hand_stays_settled_and_the_page_says_to_correct_it_by_hand(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let then = passed_over(&w).await;
    ends(&w, 1, Some(then + Days::new(9))).await;
    let ten_days = waits(&w, 1, then).await;
    let billed = [PRICE, ten_days, PRICE];
    for (n, amount) in billed.into_iter().enumerate() {
        decide(&w, n, then, "bill", amount).await;
        as_before(&w, n, then).await;
    }
    let by_hand = async || -> Vec<(Value, i64)> {
        let run = w.billed().await;
        for (n, amount) in billed.into_iter().enumerate() {
            assert_eq!((waits(&w, n, then).await, billed_for(&w, n, then).await), (0, amount), "member {n}");
        }
        let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
        let mut found = Vec::new();
        for l in check["listed"].as_array().unwrap().iter().filter(|l| l["reason"] == "cost_changed") {
            assert_eq!(l["note"], "These days were billed by hand, so correct the bill by hand.");
            found.push((l["membership_id"].clone(), l["amount_minor"].as_i64().unwrap()));
        }
        found.sort_by_key(|f| f.1);
        found
    };
    assert_eq!(by_hand().await, []);

    ends(&w, 0, Some(then + Days::new(9))).await;
    ends(&w, 1, Some(end_of(then))).await;
    let off = [(json!(membership(&w, 0).await), ten_days - PRICE), (json!(membership(&w, 1).await), PRICE - ten_days)];
    for _ in 0..2 {
        assert_eq!(by_hand().await, off);
    }
    w.sound().await;
}

/// The same row of numbers for the same seed.
struct Any(u64);

impl Any {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Some days on a bill: what was billed for them, and each correction after it in turn.
#[derive(sqlx::FromRow)]
struct OnBill {
    first_day: NaiveDate,
    last_day: NaiveDate,
    billed: i64,
    corrected: Vec<i64>,
}

impl OnBill {
    fn amount(&self) -> i64 {
        self.billed + self.corrected.iter().sum::<i64>()
    }
}

/// Each day a member was here is on one bill or was let go, and each bill has what its days cost now.
/// Says how many months were billed in more than one part and came to their whole price.
async fn every_day_once(w: &World, price: i64) -> usize {
    let mut in_parts = 0;
    for n in 0..w.accounts.len() {
        let id = membership(w, n).await;
        let last: Option<NaiveDate> = sqlx::query_scalar("SELECT ends_on FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
        let here = |day: NaiveDate| last.is_none_or(|l| day <= l);
        let bills: Vec<OnBill> = sqlx::query_as(
            "SELECT d.first_day, d.last_day, (SELECT coalesce(sum(net_minor + tax_minor), 0)::bigint FROM billing.invoice_line WHERE billed_days_id = d.id) AS billed,
               ARRAY(SELECT sum(net_minor + tax_minor)::bigint FROM billing.correction WHERE billed_days_id = d.id GROUP BY created_at ORDER BY created_at) AS corrected
             FROM billing.billed_days d WHERE d.membership_id = $1 AND d.billed_by = 'harbor' ORDER BY 1",
        )
        .bind(id)
        .fetch_all(&w.pool)
        .await
        .unwrap();
        let let_go: Vec<(NaiveDate, NaiveDate)> =
            sqlx::query_as("SELECT first_day, last_day FROM billing.missed_days WHERE membership_id = $1 AND how = 'let_go'")
                .bind(id)
                .fetch_all(&w.pool)
                .await
                .unwrap();
        let about = |what: &str, day: NaiveDate| format!("{what}: member {n}, {day}, the last day is {last:?}");
        for day in ago(3).iter_days().take_while(|d| *d <= month().1) {
            let on_bills = bills.iter().filter(|b| b.first_day <= day && day <= b.last_day).count();
            let times = on_bills + let_go.iter().filter(|g| g.0 <= day && day <= g.1).count();
            assert!(times == 1 || (times == 0 && !here(day)), "{}, let go {let_go:?}", about(&format!("settled {times} times"), day));
        }
        for b in &bills {
            let begins = i64::from(b.first_day.day0());
            let first = b.first_day - Days::new(begins as u64);
            assert!(b.last_day <= end_of(first));
            let of = (end_of(first) - first).num_days() + 1;
            let days = b.first_day.iter_days().take_while(|d| *d <= b.last_day && here(*d)).count() as i64;
            // What a month comes to up to a day, in whole cents. So its parts add up to the whole, however it is cut.
            let up_to = |days: i64| price * days / of;
            assert_eq!(b.amount(), up_to(begins + days) - up_to(begins), "{}", about("the price of the days", b.first_day));
            // Whatever way cents are counted, it is less than one away from the exact share.
            assert!((b.amount() * of - price * days).abs() < of, "{} {} for {days} days", about("a cent off", b.first_day), b.amount());
            let mut left = b.billed;
            for c in &b.corrected {
                left += c;
                assert!(
                    left >= 0 && left <= price,
                    "{} {} {:?}",
                    about("more given back than billed, or billed than it costs", b.first_day),
                    b.billed,
                    b.corrected
                );
            }
        }
        for first in [3, 2, 1, 0].map(ago) {
            let parts: Vec<&OnBill> = bills.iter().filter(|b| first <= b.first_day && b.first_day <= end_of(first)).collect();
            let covered = |day: NaiveDate| here(day) && parts.iter().any(|b| b.first_day <= day && day <= b.last_day);
            if first.iter_days().take_while(|d| *d <= end_of(first)).all(covered) {
                assert_eq!(parts.iter().map(|b| b.amount()).sum::<i64>(), price, "{} in {} parts", about("a whole month", first), parts.len());
                in_parts += usize::from(parts.len() > 1);
            }
        }
        let loose: i64 =
            sqlx::query_scalar("SELECT count(*) FROM billing.invoice_line WHERE membership_id = $1 AND billed_days_id IS NULL AND correction_id IS NULL")
                .bind(id)
                .fetch_one(&w.pool)
                .await
                .unwrap();
        assert_eq!(loose, 0, "every line says which days it is for");
    }
    in_parts
}

/// What is open in a month whose run is over is on the list at that moment, with exactly what it costs, and nothing else is.
async fn open_days_are_listed(w: &World, n: usize, price: i64) {
    let id = membership(w, n).await;
    let last: Option<NaiveDate> = sqlx::query_scalar("SELECT ends_on FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&w.pool).await.unwrap();
    let done: Vec<(NaiveDate, NaiveDate)> = sqlx::query_as(
        "SELECT first_day, last_day FROM billing.billed_days WHERE membership_id = $1 UNION ALL SELECT first_day, last_day FROM billing.missed_days WHERE membership_id = $1 AND how = 'let_go'",
    )
    .bind(id)
    .fetch_all(&w.pool)
    .await
    .unwrap();
    let runs: Vec<NaiveDate> =
        sqlx::query_scalar("SELECT period_start FROM billing.run WHERE club_id = $1 AND started_at IS NOT NULL").bind(w.club).fetch_all(&w.pool).await.unwrap();
    for first in [3, 2, 1, 0].map(ago).into_iter().filter(|m| runs.contains(m)) {
        let of = (end_of(first) - first).num_days() + 1;
        let costs = |day: &NaiveDate| price * i64::from(day.day()) / of - price * i64::from(day.day0()) / of;
        let open = |day: &NaiveDate| last.is_none_or(|l| *day <= l) && !done.iter().any(|d| d.0 <= *day && *day <= d.1);
        let owed: i64 = first.iter_days().take_while(|d| *d <= end_of(first)).filter(open).map(|d| costs(&d)).sum();
        assert_eq!(waits(w, n, first).await, owed, "listed for {first}: member {n}, the last day is {last:?}, settled {done:?}");
    }
}

/// Whoever is listed gets a bill, and the next runs put the rest right.
async fn settled(w: &World) {
    w.billed().await;
    for n in 0..w.accounts.len() {
        for m in [3, 2, 1, 0] {
            let left = waits(w, n, ago(m)).await;
            if left > 0 {
                decide(w, n, ago(m), "bill", left).await;
            }
            assert_eq!(waits(w, n, ago(m)).await, 0);
        }
    }
    w.billed().await;
}

/// The last day moves, runs come, and a person bills or lets go what is listed, in any order.
async fn in_any_order(w: &World, price: i64, rounds: u64, seed: u64) {
    println!("SEED={seed}");
    let mut any = Any(seed);
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1")
        .bind(w.club)
        .bind(ago(3) - Days::new(1))
        .execute(&w.pool)
        .await
        .unwrap();
    // One of them has another payer for a fixed amount.
    shared(w, json!({ "amount_minor": 5_000 })).await;
    for n in 0..w.accounts.len() {
        for months in [3, 2, 1] {
            left_out(w, n, months).await;
        }
    }
    let days = (month().1 - ago(3)).num_days() as u64 + 1;
    for round in 1..=rounds {
        let n = any.below(w.accounts.len() as u64) as usize;
        match any.below(11) {
            0 => {
                println!("{round}: {n} stays");
                ends(w, n, None).await;
            }
            1..=3 => {
                let day = ago(3) + Days::new(any.below(days));
                println!("{round}: {n} ends on {day}");
                ends(w, n, Some(day)).await;
            }
            4 | 5 => {
                println!("{round}: a run");
                w.billed().await;
            }
            6 | 7 => {
                let month = ago(any.below(4) as u32);
                let left = waits(w, n, month).await;
                let act = if any.below(3) == 0 { "let-go" } else { "bill" };
                let wait = any.below(400);
                println!("{round}: a run, and after {wait} ms {n}, {month}, {act} {left}");
                let path = format!("/v1/billing/unbilled/{}/{month}/{act}", membership(w, n).await);
                let person = async {
                    tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                    w.ask("POST", &path, json!({ "amount_minor": left, "reason": "On us" })).await
                };
                let (_, said) = tokio::join!(w.billed(), person);
                if said.status.is_success() {
                    assert_eq!(waits(w, n, month).await, 0);
                } else {
                    assert_eq!(said.status, StatusCode::CONFLICT, "{}", said.body);
                    assert!(said.body["detail"].as_str().is_some_and(|d| !d.is_empty()), "{}", said.body);
                }
            }
            8 => {
                let months = any.below(3) as u32 + 1;
                println!("{round}: the run of {} left {n} out", ago(months));
                left_out(w, n, months).await;
            }
            _ => {
                let month = ago(any.below(4) as u32);
                let left = waits(w, n, month).await;
                let act = if any.below(3) == 0 { "let-go" } else { "bill" };
                println!("{round}: {n}, {month}, {act} {left}");
                if left > 0 {
                    decide(w, n, month, act, left).await;
                    assert_eq!(waits(w, n, month).await, 0);
                }
            }
        }
        open_days_are_listed(w, n, price).await;
        for month in [3, 2, 1, 0].map(ago) {
            let (own, other) = paid_by(w, month).await;
            assert!(own >= 0 && (0..=5_000).contains(&other), "{month}: {own} and {other} of a fixed 5000");
        }
        if round % 20 == 0 {
            println!("{round}: all is settled");
            settled(w).await;
            let in_parts = every_day_once(w, price).await;
            println!("{round}: {in_parts} whole months in more than one part");
        }
    }
    w.sound().await;
}

async fn seeded(pool: PgPool, seed: u64, uneven: bool) {
    let w = club(app(pool), "b", &["good", "good", "good", "good"]).await;
    let price = if uneven { 9_973 } else { PRICE };
    if uneven {
        let plan_id: Uuid =
            sqlx::query_scalar("SELECT plan_id FROM memberships.membership WHERE club_id = $1 LIMIT 1").bind(w.club).fetch_one(&w.pool).await.unwrap();
        for n in 0..4 {
            change(&w, n, ago(4), What::Price { plan_id, amount_minor: price, reason: "list_price".into(), note: None, approved_by: None, until: None }).await;
        }
    }
    in_any_order(&w, price, 200, seed).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a000(pool: PgPool) {
    seeded(pool, 10987209294117552405, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a001(pool: PgPool) {
    seeded(pool, 8554525368598566533, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a002(pool: PgPool) {
    seeded(pool, 1607244414922292287, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a003(pool: PgPool) {
    seeded(pool, 6659112193821304031, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a004(pool: PgPool) {
    seeded(pool, 6306747426158309271, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a005(pool: PgPool) {
    seeded(pool, 94146627790360023, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a006(pool: PgPool) {
    seeded(pool, 17863972507817608125, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a007(pool: PgPool) {
    seeded(pool, 2851885413158271459, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a008(pool: PgPool) {
    seeded(pool, 3636389920731857159, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a009(pool: PgPool) {
    seeded(pool, 8089799205228908793, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a010(pool: PgPool) {
    seeded(pool, 3132921475977530453, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a011(pool: PgPool) {
    seeded(pool, 2294711456262423809, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a012(pool: PgPool) {
    seeded(pool, 2872286564373073555, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a013(pool: PgPool) {
    seeded(pool, 5430882725578404353, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a014(pool: PgPool) {
    seeded(pool, 10031181241388997039, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a015(pool: PgPool) {
    seeded(pool, 12321330132225116829, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a016(pool: PgPool) {
    seeded(pool, 16824553543096888413, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a017(pool: PgPool) {
    seeded(pool, 12063506563219259637, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a018(pool: PgPool) {
    seeded(pool, 15500839504030574303, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a019(pool: PgPool) {
    seeded(pool, 15335274692847057333, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a020(pool: PgPool) {
    seeded(pool, 12054250270052095445, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a021(pool: PgPool) {
    seeded(pool, 6182481366903174861, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a022(pool: PgPool) {
    seeded(pool, 1453631723553278359, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a023(pool: PgPool) {
    seeded(pool, 17002210857470617609, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a024(pool: PgPool) {
    seeded(pool, 6695447568432798943, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a025(pool: PgPool) {
    seeded(pool, 15378720927572518847, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a026(pool: PgPool) {
    seeded(pool, 12317588121953607391, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a027(pool: PgPool) {
    seeded(pool, 13775856534045025695, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a028(pool: PgPool) {
    seeded(pool, 18159070890677857833, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a029(pool: PgPool) {
    seeded(pool, 13930034317315394449, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a030(pool: PgPool) {
    seeded(pool, 14773418148692301401, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a031(pool: PgPool) {
    seeded(pool, 10729027926334946233, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a032(pool: PgPool) {
    seeded(pool, 12155161376922142323, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a033(pool: PgPool) {
    seeded(pool, 13662118860333047485, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a034(pool: PgPool) {
    seeded(pool, 6177520209181257907, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a035(pool: PgPool) {
    seeded(pool, 10612018750175079799, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a036(pool: PgPool) {
    seeded(pool, 12702892412877474267, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a037(pool: PgPool) {
    seeded(pool, 4070906942020105201, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a038(pool: PgPool) {
    seeded(pool, 3172509837767466833, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_a039(pool: PgPool) {
    seeded(pool, 6560031429819280303, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b040(pool: PgPool) {
    seeded(pool, 14500433664563636037, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b041(pool: PgPool) {
    seeded(pool, 16920119575008495991, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b042(pool: PgPool) {
    seeded(pool, 15241397549393966935, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b043(pool: PgPool) {
    seeded(pool, 13014921942514670613, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b044(pool: PgPool) {
    seeded(pool, 16051263274431904803, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b045(pool: PgPool) {
    seeded(pool, 11592239657269305757, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b046(pool: PgPool) {
    seeded(pool, 4575320190044267999, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b047(pool: PgPool) {
    seeded(pool, 17026015762846306379, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b048(pool: PgPool) {
    seeded(pool, 10920520041235034239, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b049(pool: PgPool) {
    seeded(pool, 18161890902156118177, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b050(pool: PgPool) {
    seeded(pool, 8893139266858976573, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b051(pool: PgPool) {
    seeded(pool, 18217085498602555385, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b052(pool: PgPool) {
    seeded(pool, 10934958188205821117, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b053(pool: PgPool) {
    seeded(pool, 10289835581983304715, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b054(pool: PgPool) {
    seeded(pool, 3260950301027593101, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b055(pool: PgPool) {
    seeded(pool, 7607007690410412583, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b056(pool: PgPool) {
    seeded(pool, 2854241762544334117, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b057(pool: PgPool) {
    seeded(pool, 11150538467236094521, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b058(pool: PgPool) {
    seeded(pool, 11361281632677197087, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b059(pool: PgPool) {
    seeded(pool, 12778772065024783341, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b060(pool: PgPool) {
    seeded(pool, 3308875224423972973, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b061(pool: PgPool) {
    seeded(pool, 8599640830552194177, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b062(pool: PgPool) {
    seeded(pool, 8283858407781153161, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b063(pool: PgPool) {
    seeded(pool, 17241448200223749877, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b064(pool: PgPool) {
    seeded(pool, 12360644219793043535, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b065(pool: PgPool) {
    seeded(pool, 6643452451759068391, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b066(pool: PgPool) {
    seeded(pool, 18170454633843734921, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b067(pool: PgPool) {
    seeded(pool, 6781519954855527087, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b068(pool: PgPool) {
    seeded(pool, 2054455660649152525, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b069(pool: PgPool) {
    seeded(pool, 15017386145100022301, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b070(pool: PgPool) {
    seeded(pool, 15905783582016185135, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b071(pool: PgPool) {
    seeded(pool, 11973087301064446627, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b072(pool: PgPool) {
    seeded(pool, 7752542171659957757, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b073(pool: PgPool) {
    seeded(pool, 1342458115703734285, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b074(pool: PgPool) {
    seeded(pool, 5615622893823606463, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b075(pool: PgPool) {
    seeded(pool, 17913489592082498809, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b076(pool: PgPool) {
    seeded(pool, 12843133757458018801, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b077(pool: PgPool) {
    seeded(pool, 16256523171950919893, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b078(pool: PgPool) {
    seeded(pool, 4220297533984438669, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_b079(pool: PgPool) {
    seeded(pool, 17235951439929176443, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c080(pool: PgPool) {
    seeded(pool, 7950265298570739023, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c081(pool: PgPool) {
    seeded(pool, 6724643716752940889, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c082(pool: PgPool) {
    seeded(pool, 4426101675777674801, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c083(pool: PgPool) {
    seeded(pool, 12854920582219863233, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c084(pool: PgPool) {
    seeded(pool, 8969552190445070975, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c085(pool: PgPool) {
    seeded(pool, 1091575490160958299, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c086(pool: PgPool) {
    seeded(pool, 6970821508554341667, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c087(pool: PgPool) {
    seeded(pool, 3962904894684183989, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c088(pool: PgPool) {
    seeded(pool, 1316620599745271147, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c089(pool: PgPool) {
    seeded(pool, 7522288900968460471, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c090(pool: PgPool) {
    seeded(pool, 16093573770419382751, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c091(pool: PgPool) {
    seeded(pool, 13439184648990079547, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c092(pool: PgPool) {
    seeded(pool, 10190203364651195471, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c093(pool: PgPool) {
    seeded(pool, 8554028590186748133, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c094(pool: PgPool) {
    seeded(pool, 15107461672523258887, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c095(pool: PgPool) {
    seeded(pool, 15480606794478937437, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c096(pool: PgPool) {
    seeded(pool, 1612569236528515863, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c097(pool: PgPool) {
    seeded(pool, 12965518417754602705, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c098(pool: PgPool) {
    seeded(pool, 7717930696661222931, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c099(pool: PgPool) {
    seeded(pool, 9554036263076815579, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c100(pool: PgPool) {
    seeded(pool, 17015815955008746087, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c101(pool: PgPool) {
    seeded(pool, 4253357499682700061, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c102(pool: PgPool) {
    seeded(pool, 5265043833132822875, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c103(pool: PgPool) {
    seeded(pool, 14864710255930643773, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c104(pool: PgPool) {
    seeded(pool, 13222137265199831331, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c105(pool: PgPool) {
    seeded(pool, 6454372469510754973, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c106(pool: PgPool) {
    seeded(pool, 14423020850652350495, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c107(pool: PgPool) {
    seeded(pool, 14241685438254825479, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c108(pool: PgPool) {
    seeded(pool, 9425625029674519381, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c109(pool: PgPool) {
    seeded(pool, 16106401516559721969, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c110(pool: PgPool) {
    seeded(pool, 6546392729704911701, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c111(pool: PgPool) {
    seeded(pool, 4450573631232093887, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c112(pool: PgPool) {
    seeded(pool, 5668640911295044651, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c113(pool: PgPool) {
    seeded(pool, 17889287848526534023, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c114(pool: PgPool) {
    seeded(pool, 15917881225759814703, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c115(pool: PgPool) {
    seeded(pool, 11413020743136681809, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c116(pool: PgPool) {
    seeded(pool, 12031930240986883511, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c117(pool: PgPool) {
    seeded(pool, 4572661435845318485, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c118(pool: PgPool) {
    seeded(pool, 14815933576262228271, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_c119(pool: PgPool) {
    seeded(pool, 6975949471529737635, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d120(pool: PgPool) {
    seeded(pool, 9765835214655059593, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d121(pool: PgPool) {
    seeded(pool, 8549068503631416029, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d122(pool: PgPool) {
    seeded(pool, 7315654224690427823, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d123(pool: PgPool) {
    seeded(pool, 8682745937606574213, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d124(pool: PgPool) {
    seeded(pool, 10232935775346413201, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d125(pool: PgPool) {
    seeded(pool, 3782159097335946229, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d126(pool: PgPool) {
    seeded(pool, 17866497257094424305, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d127(pool: PgPool) {
    seeded(pool, 9596335288622889863, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d128(pool: PgPool) {
    seeded(pool, 14804075310778312655, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d129(pool: PgPool) {
    seeded(pool, 13929695011667046803, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d130(pool: PgPool) {
    seeded(pool, 10585071282736207797, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d131(pool: PgPool) {
    seeded(pool, 3784645850239468299, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d132(pool: PgPool) {
    seeded(pool, 4806558062938535243, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d133(pool: PgPool) {
    seeded(pool, 6204955918070546103, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d134(pool: PgPool) {
    seeded(pool, 12468594197685742983, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d135(pool: PgPool) {
    seeded(pool, 14115484216999610049, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d136(pool: PgPool) {
    seeded(pool, 9336637767783726197, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d137(pool: PgPool) {
    seeded(pool, 10483916995823185789, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d138(pool: PgPool) {
    seeded(pool, 4954832915974622835, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d139(pool: PgPool) {
    seeded(pool, 9152822445797735107, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d140(pool: PgPool) {
    seeded(pool, 16392866484292776721, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d141(pool: PgPool) {
    seeded(pool, 14743933816428899047, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d142(pool: PgPool) {
    seeded(pool, 1111248999905868163, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d143(pool: PgPool) {
    seeded(pool, 1672864159450954067, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d144(pool: PgPool) {
    seeded(pool, 15417773272622584435, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d145(pool: PgPool) {
    seeded(pool, 12640235172230157143, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d146(pool: PgPool) {
    seeded(pool, 4171202949888155433, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d147(pool: PgPool) {
    seeded(pool, 13420419519504207131, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d148(pool: PgPool) {
    seeded(pool, 8879853186828625851, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d149(pool: PgPool) {
    seeded(pool, 3425194103857031187, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d150(pool: PgPool) {
    seeded(pool, 723467503017488469, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d151(pool: PgPool) {
    seeded(pool, 7939770656627709043, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d152(pool: PgPool) {
    seeded(pool, 13154050880275349763, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d153(pool: PgPool) {
    seeded(pool, 2525877610556226329, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d154(pool: PgPool) {
    seeded(pool, 3392103994331801669, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d155(pool: PgPool) {
    seeded(pool, 443565639752967805, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d156(pool: PgPool) {
    seeded(pool, 15606420938209492031, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d157(pool: PgPool) {
    seeded(pool, 18033237014899576539, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d158(pool: PgPool) {
    seeded(pool, 17191917606807024589, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_d159(pool: PgPool) {
    seeded(pool, 1170554536343028673, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e160(pool: PgPool) {
    seeded(pool, 11402868045134291159, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e161(pool: PgPool) {
    seeded(pool, 10684098336001837597, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e162(pool: PgPool) {
    seeded(pool, 2121207639814244767, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e163(pool: PgPool) {
    seeded(pool, 5743852992424522059, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e164(pool: PgPool) {
    seeded(pool, 1778388206140305697, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e165(pool: PgPool) {
    seeded(pool, 2782935619601155617, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e166(pool: PgPool) {
    seeded(pool, 2157984596646165349, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e167(pool: PgPool) {
    seeded(pool, 3886368612716731871, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e168(pool: PgPool) {
    seeded(pool, 8240766314071402215, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e169(pool: PgPool) {
    seeded(pool, 10736733059610948611, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e170(pool: PgPool) {
    seeded(pool, 8005557247209204313, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e171(pool: PgPool) {
    seeded(pool, 14920103638386817169, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e172(pool: PgPool) {
    seeded(pool, 8445136395415507095, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e173(pool: PgPool) {
    seeded(pool, 15487000495504475639, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e174(pool: PgPool) {
    seeded(pool, 9044328496512983529, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e175(pool: PgPool) {
    seeded(pool, 3425406199385663759, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e176(pool: PgPool) {
    seeded(pool, 2198567051477603907, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e177(pool: PgPool) {
    seeded(pool, 18187152187270819493, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e178(pool: PgPool) {
    seeded(pool, 12852011070751629725, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e179(pool: PgPool) {
    seeded(pool, 11896541332642359529, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e180(pool: PgPool) {
    seeded(pool, 5778601827749934541, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e181(pool: PgPool) {
    seeded(pool, 6162643967677681141, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e182(pool: PgPool) {
    seeded(pool, 2872321454282241343, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e183(pool: PgPool) {
    seeded(pool, 13469334502810534541, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e184(pool: PgPool) {
    seeded(pool, 1926623103370458211, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e185(pool: PgPool) {
    seeded(pool, 3213467301159475735, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e186(pool: PgPool) {
    seeded(pool, 5737739630909695553, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e187(pool: PgPool) {
    seeded(pool, 2298974871352209343, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e188(pool: PgPool) {
    seeded(pool, 2751996549006512299, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e189(pool: PgPool) {
    seeded(pool, 13699278025375510933, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e190(pool: PgPool) {
    seeded(pool, 14034037748969414843, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e191(pool: PgPool) {
    seeded(pool, 7950849369708873545, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e192(pool: PgPool) {
    seeded(pool, 7282494460822949785, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e193(pool: PgPool) {
    seeded(pool, 15015319654582878293, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e194(pool: PgPool) {
    seeded(pool, 7186381322107026493, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e195(pool: PgPool) {
    seeded(pool, 11285010805902274291, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e196(pool: PgPool) {
    seeded(pool, 445749605413925671, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e197(pool: PgPool) {
    seeded(pool, 17155424952190630323, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e198(pool: PgPool) {
    seeded(pool, 18412000816127714187, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn seed_e199(pool: PgPool) {
    seeded(pool, 10917293561361515383, true).await;
}
