//! The payments page from above: every number adds up, and opens to rows that come to it.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, club, dispute, month, world};
use common::{Browser, actor, app, with_person};
use harbor::billing::ledger::{Post, post};
use harbor::billing::provider::{About, Payout, PayoutLine};
use harbor::billing::{money, settings};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn minor(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("no amount in {v}"))
}

fn part<'a>(half: &'a Value, number: &str) -> &'a Value {
    let parts = half.as_array().or(half["parts"].as_array()).unwrap();
    parts.iter().find(|p| p["number"] == number).unwrap_or_else(|| panic!("no {number}"))
}

fn amount(half: &Value, number: &str) -> i64 {
    minor(&part(half, number)["amount_minor"])
}

async fn invoice(w: &World, n: usize, amount: i64) -> String {
    id(&w.done("POST", "/v1/invoices", json!({ "account_id": w.accounts[n], "lines": [{ "description": "Locker", "amount_minor": amount }] })).await)
}

async fn pay(w: &World, n: usize, amount: i64, how: &str) -> String {
    let body = json!({ "account_id": w.accounts[n], "amount_minor": amount, "how": how, "reference": "104", "more_than_owed": true });
    id(&w.done("POST", "/v1/payments", body).await)
}

fn sum_of(rows: &[Value]) -> i64 {
    rows.iter().map(|r| minor(&r["amount_minor"])).sum()
}

/// All rows behind a number, page by page, and what is said about all of them.
async fn every_row(w: &World, find: &str, number: &str) -> (Vec<Value>, Value) {
    let (mut rows, mut next, mut seen) = (Vec::new(), String::new(), std::collections::BTreeSet::new());
    let mut first = Value::Null;
    loop {
        let page = w.get(&format!("/v1/money/lines?{find}&number={number}&limit=7{next}")).await;
        if first.is_null() {
            first = page.clone();
        }
        assert_eq!((&page["amount_minor"], &page["lines"]), (&first["amount_minor"], &first["lines"]), "{number} says the same on every page");
        for row in page["rows"].as_array().unwrap() {
            assert!(seen.insert(id(row)), "{number} has a row twice");
            rows.push(row.clone());
        }
        match page["next"].as_str() {
            Some(n) => next = format!("&after={n}"),
            None => return (rows, first),
        }
    }
}

/// Every number of these days against the rows it opens to, read page by page, and against the books themselves.
async fn opens(w: &World, find: &str) -> Value {
    let all = w.get(&format!("/v1/money?{find}")).await;
    for (half, codes) in [("owed", vec!["receivable"]), ("held", vec!["clearing", "undeposited", "unmatched"])] {
        let half = &all[half];
        let parts: i64 = half["parts"].as_array().unwrap().iter().map(|p| minor(&p["amount_minor"])).sum();
        assert_eq!(minor(&half["start_minor"]) + parts, minor(&half["end_minor"]), "{half}");
        assert_eq!(half["other_minor"], 0, "{half}");
        let books: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE ledger_code = ANY($1) AND currency = $2 AND entry_date <= $3::date AND (NOT $4 OR club_id = $5)",
        )
        .bind(codes)
        .bind(all["currency"].as_str().unwrap())
        .bind(all["to"].as_str().unwrap().parse::<chrono::NaiveDate>().unwrap())
        .bind(find.contains("scope=club:"))
        .bind(w.club)
        .fetch_one(&w.pool)
        .await
        .unwrap();
        assert_eq!(minor(&half["end_minor"]), books, "{half}");
    }
    let bills = &all["bills"];
    assert_eq!(minor(&bills["to_pay_minor"]) - minor(&bills["paid_minor"]), minor(&bills["open_minor"]));
    let parts = [&all["owed"]["parts"], &all["held"]["parts"], &all["beside"]];
    for part in parts.iter().flat_map(|p| p.as_array().unwrap()) {
        let number = part["number"].as_str().unwrap();
        let (rows, page) = every_row(w, find, number).await;
        assert_eq!((&page["amount_minor"], &page["lines"]), (&part["amount_minor"], &part["lines"]), "{number}");
        let (sum, lines) = (sum_of(&rows), rows.len() as i64);
        assert_eq!((sum, lines), (minor(&part["amount_minor"]), minor(&part["lines"])), "{number}");
    }
    // What is owed and on its way at the end, and what failed.
    let failed = w.get(&format!("/v1/money/not-paid?{find}")).await["total"].clone();
    let (owed_end, held_end, failed_sum) = (minor(&all["owed"]["end_minor"]), minor(&all["held"]["end_minor"]), minor(&failed["bills_minor"]));
    for (number, whole) in [("owed", owed_end), ("held", held_end), ("failed", failed_sum)] {
        let (rows, page) = every_row(w, find, number).await;
        assert_eq!((sum_of(&rows), minor(&page["amount_minor"])), (whole, whole), "{number}: {rows:?}");
        assert!(rows.iter().all(|r| r["kind"] != "rest" && r["amount_minor"] != 0), "{number} has something that cannot be told apart: {rows:?}");
        if number != "owed" {
            assert_eq!(minor(&page["lines"]), rows.len() as i64, "{number}");
        }
    }
    assert_eq!(every_row(w, find, "failed").await.0.len() as i64, minor(&failed["bills"]));
    let places = all["held_by"].as_array().unwrap();
    assert_eq!(sum_of(places), held_end, "{places:?}");
    for place in places {
        let provider = place["provider"].as_str().map_or(String::new(), |p| format!("&provider={p}"));
        let (rows, _) = every_row(w, &format!("{find}&code={}{provider}", place["code"].as_str().unwrap()), "held").await;
        assert_eq!(sum_of(&rows), minor(&place["amount_minor"]), "{place}: {rows:?}");
    }
    for (what, ends) in [
        ("club", [Some(owed_end), Some(held_end), Some(failed_sum)]),
        ("way", [None, None, Some(failed_sum)]),
        ("provider", [None, Some(held_end), Some(failed_sum)]),
        ("plan", [None; 3]),
    ] {
        let rows = w.get(&format!("/v1/money/by/{what}?{find}")).await;
        for (key, whole) in ["owed_minor", "held_minor", "failed_minor"].into_iter().zip(ends) {
            let of: Vec<Option<i64>> = rows.as_array().unwrap().iter().map(|r| r[key].as_i64()).collect();
            match whole {
                Some(whole) => assert_eq!(of.iter().map(|o| o.unwrap()).sum::<i64>(), whole, "{what}: {key}"),
                None => assert!(of.iter().all(Option::is_none), "{what}: {key} cannot be known"),
            }
        }
    }
    // Told apart by club, way and provider, they come to the same.
    for (what, halves) in [("club", vec!["owed", "held"]), ("way", vec!["held"]), ("provider", vec!["held"])] {
        let rows = w.get(&format!("/v1/money/by/{what}?{find}")).await;
        for half in halves {
            for part in all[half]["parts"].as_array().unwrap() {
                let of: i64 = rows
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|r| r["parts"].as_array().unwrap())
                    .filter(|p| p["number"] == part["number"])
                    .map(|p| minor(&p["amount_minor"]))
                    .sum();
                assert_eq!(of, minor(&part["amount_minor"]), "{what}: {}", part["number"]);
            }
        }
    }
    all
}

fn this_month(w: &World) -> String {
    let (first, last) = month();
    format!("scope=club:{}&from={first}&to={last}", w.club)
}

/// Something sold or returned at a desk, as it stands in the books.
async fn at_the_desk(w: &World, kind: &str, lines: &[(&str, Option<Uuid>, i64)]) {
    sqlx::query("INSERT INTO billing.ledger_account VALUES ('desk_sales', 'Desk sales', 'income'), ('drawer_difference', 'Drawer over and short', 'expense') ON CONFLICT DO NOTHING")
        .execute(&w.pool)
        .await
        .unwrap();
    let mut tx = w.pool.begin().await.unwrap();
    let actor = actor();
    let p = Post { club: w.club, kind, source: Uuid::now_v7(), on: settings::today("America/New_York"), currency: "USD", memo: "At the desk", actor: &actor };
    post(&mut tx, p, lines).await.unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_number_opens_to_rows_that_come_to_it(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "", "stolen"]).await;
    w.billed().await;
    let provider_ref = async |n: usize| w.last(n).await.2;
    let line = |n: &str, provider_ref: Option<String>, gross_minor| PayoutLine {
        line_ref: n.into(),
        kind: "payment".into(),
        provider_ref,
        payment_ref: None,
        gross_minor,
        fee_minor: 345,
    };
    let lines = vec![line("1", provider_ref(0).await, 12_900), line("2", Some("demo_nobody".into()), 700)];
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor: 12_910, currency: "USD".into(), lines };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "1").await, 200);
    w.done("POST", &format!("/v1/payments/{}/refunds", w.last(0).await.0), json!({ "amount_minor": 2_000, "reason": "Closed pool" })).await;
    assert_eq!(w.notice(dispute(w.last(1).await.0, 12_900, "open"), "2").await, 200);

    // Cash that goes to the bank ten short, and a gift.
    let bill = invoice(&w, 2, 5_000).await;
    let cash = pay(&w, 2, 5_000, "cash").await;
    let short =
        json!({ "club_id": w.club, "kind": "cash", "amount_minor": 4_990, "received_on": month().0, "payment_ids": [cash], "difference_reason": "Short" });
    w.done("POST", "/v1/billing/deposits", short).await;
    w.done("POST", &format!("/v1/invoices/{bill}/credit"), json!({ "amount_minor": 1_000, "reason": "Broken lock" })).await;
    w.done("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[2]), json!({ "amount_minor": 300, "reason": "Sorry" })).await;
    invoice(&w, 2, 1_100).await;

    let debts = w.get("/v1/billing/debts").await;
    let debt = debts["debts"].as_array().unwrap().iter().find(|d| d["account_id"] == json!(w.accounts[3])).unwrap().clone();
    let asked = w.done("POST", &format!("/v1/billing/debts/{}/write-off", id(&debt)), json!({ "reason": "Moved abroad" })).await;
    let other = with_person(&w.app, &["billing.read", "billing.refund"]).await;
    let path = format!("/v1/billing/write-offs/{}", asked["debt"]["write_off"]["id"].as_str().unwrap());
    assert!(billing_help::send(&other, "POST", &path, json!({ "approve": true }), None).await.status.is_success());

    let all = opens(&w, &this_month(&w)).await;
    let (owed, held) = (&all["owed"], &all["held"]);
    assert_eq!(amount(owed, "billed"), 4 * 12_900 + 5_000 + 1_100);
    assert_eq!(amount(owed, "written_off"), -12_900);
    assert_eq!(amount(held, "collected"), 2 * 12_900 + 5_000);
    assert_eq!(amount(held, "given_back"), -2_000);
    assert_eq!(amount(held, "taken_back_in_disputes"), -12_900);
    assert_eq!(minor(&all["in_disputes_minor"]), 12_900);
    assert_eq!(amount(held, "reached_the_bank"), -(12_910 + 4_990));
    assert_eq!((amount(held, "fees"), amount(held, "cash_differences")), (-690, -10));
    let bills = &all["bills"];
    let billed: i64 = 4 * 12_900 + 5_000 + 1_100;
    assert_eq!(minor(&bills["to_pay_minor"]), billed - 2_000 - 1_000 - 12_900, "less credit notes and what was written off");
    assert!(minor(&bills["paid_minor"]) <= minor(&bills["to_pay_minor"]));

    let plans = w.get(&format!("/v1/money/by/plan?{}", this_month(&w))).await;
    let of_plans: i64 = plans
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["parts"].as_array().unwrap())
        .filter(|p| p["number"] == "plan_billed")
        .map(|p| minor(&p["amount_minor"]))
        .sum();
    assert_eq!(of_plans, billed, "the plans, and what has none, come to what was billed");
    assert!(plans.as_array().unwrap().iter().any(|r| r["name"] == "One Club"), "{plans}");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_sold_at_the_desk_is_collected_and_what_is_returned_given_back(pool: PgPool) {
    let w = world(app(pool), &[""]).await;
    let owes = Some(w.accounts[0]);
    at_the_desk(&w, "desk_sale", &[("undeposited", None, 1_080), ("desk_sales", None, -1_000), ("tax", None, -80)]).await;
    at_the_desk(&w, "desk_sale", &[("undeposited", None, 500), ("receivable", owes, 700), ("desk_sales", None, -1_200)]).await;
    at_the_desk(&w, "desk_return", &[("undeposited", None, -200), ("receivable", owes, -100), ("bank", None, -50), ("desk_sales", None, 350)]).await;
    at_the_desk(&w, "drawer_count", &[("undeposited", None, -5), ("drawer_difference", None, 5)]).await;
    let all = opens(&w, &this_month(&w)).await;
    let (owed, held) = (&all["owed"], &all["held"]);
    assert_eq!((amount(held, "collected"), amount(held, "given_back"), amount(held, "drawer_differences")), (1_580, -200, -5));
    assert_eq!((amount(owed, "desk_on_account"), amount(owed, "desk_returned_to_account"), amount(owed, "billed")), (700, -100, 0));
    assert_eq!(amount(&all["beside"], "given_back_from_the_bank"), -50);
    let ways = w.get(&format!("/v1/money/by/way?{}", this_month(&w))).await;
    let desk = ways.as_array().unwrap().iter().find(|r| r["key"] == "desk").unwrap();
    assert_eq!(amount(desk, "collected"), 1_580);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whatever_happens_in_whatever_order_it_adds_up(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "", "good", "declined"]).await;
    let other = club(app.clone(), "b", &["good", ""]).await;
    other.billed().await;
    w.billed().await;
    let mut seed: u64 = 20_260_131;
    let mut any = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    let mut paid: Vec<String> = Vec::new();
    let mut cash: Vec<String> = Vec::new();
    for _ in 0..60 {
        let (n, sum) = (any(3) as usize, 100 + any(9_000) as i64);
        match any(9) {
            0..=2 => drop(invoice(&w, n, sum).await),
            3 if n != 1 => paid.push(pay(&w, n, sum, "stored").await),
            3 | 4 => {
                let how = ["cash", "check"][any(2) as usize];
                let payment = pay(&w, n, sum, how).await;
                paid.push(payment.clone());
                if how == "cash" {
                    cash.push(payment);
                }
            }
            5 if !paid.is_empty() => {
                let which = &paid[any(paid.len() as u64) as usize];
                // Refused when nothing is left to give back, which is as good.
                w.ask("POST", &format!("/v1/payments/{which}/refunds"), json!({ "amount_minor": 1 + sum / 7, "reason": "Closed pool" })).await;
            }
            6 => drop(w.ask("POST", &format!("/v1/billing/accounts/{}/credit", w.accounts[n]), json!({ "amount_minor": sum / 5, "reason": "Sorry" })).await),
            7 if !cash.is_empty() => {
                let body = json!({ "club_id": w.club, "kind": "cash", "amount_minor": sum, "received_on": month().0, "payment_ids": [cash.pop()], "difference_reason": "Counted" });
                w.ask("POST", "/v1/billing/deposits", body).await;
            }
            _ => at_the_desk(&w, "desk_sale", &[("undeposited", None, sum), ("receivable", Some(w.accounts[n]), 90), ("desk_sales", None, -sum - 90)]).await,
        }
        if any(6) == 0 {
            money::add_up(&app).await.unwrap();
        }
    }
    let (first, last) = month();
    opens(&w, &this_month(&w)).await;
    let both = opens(&w, &format!("from={first}&to={last}")).await;
    assert_eq!(both["clubs"], 2);
    // Days that begin and end within months, and a day alone.
    let today = settings::today("America/New_York");
    opens(&w, &format!("from={}&to={}", first - chrono::Days::new(40), today)).await;
    opens(&w, &format!("scope=club:{}&from={today}&to={today}", w.club)).await;
    money::add_up(&app).await.unwrap();
    assert_eq!(w.number("SELECT count(*) FROM billing.money_change WHERE club_id = $1").await, 0);
    let after = opens(&w, &format!("from={first}&to={last}")).await;
    assert_eq!(after, both, "the same once it has been added up");
    w.sound().await;
    other.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_wrong_sum_is_found_and_put_right(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"]).await;
    w.billed().await;
    money::add_up(&app).await.unwrap();
    let right = opens(&w, &this_month(&w)).await;
    let now = chrono::Utc::now();
    assert_eq!(money::check_sums(&app, w.club, now).await.unwrap(), 0);
    for sql in [
        "UPDATE billing.money_day SET amount_minor = amount_minor + 100 WHERE club_id = $1 AND kind = 'payment' AND code = 'clearing'",
        "UPDATE billing.money_month SET lines = lines + 1 WHERE club_id = $1 AND kind = 'invoice' AND code = 'receivable'",
        "DELETE FROM billing.money_month WHERE club_id = $1 AND code = 'bill'",
        "DELETE FROM billing.money_day WHERE club_id = $1",
    ] {
        sqlx::query(sql).bind(w.club).execute(&w.pool).await.unwrap();
        assert!(money::check_sums(&app, w.club, now).await.unwrap() > 0, "{sql}");
        money::add_up(&app).await.unwrap();
        assert_eq!(money::check_sums(&app, w.club, now).await.unwrap(), 0, "{sql}");
        assert_eq!(opens(&w, &this_month(&w)).await, right, "{sql}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_day_that_has_passed_is_told_as_it_stood(pool: PgPool) {
    let w = world(app(pool), &["", ""]).await;
    let bill = invoice(&w, 0, 5_000).await;
    let today = settings::today("America/New_York");
    let yesterday = today - chrono::Days::new(1);
    // As if the bill were from yesterday and the money from today.
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "ALTER TABLE billing.invoice DISABLE TRIGGER USER; UPDATE billing.invoice SET issued_on = '{yesterday}', created_at = created_at - interval '1 day' WHERE id = '{bill}'; ALTER TABLE billing.invoice ENABLE TRIGGER USER;
         TRUNCATE billing.money_change, billing.money_day, billing.money_month;
         INSERT INTO billing.money_change SELECT * FROM billing.money_off('{}', '2000-01-01', '2100-01-01')",
        w.club
    )))
    .execute(&w.pool)
    .await
    .unwrap();
    pay(&w, 0, 5_000, "cash").await;
    let find = format!("scope=club:{}&from={yesterday}&to={yesterday}", w.club);
    let now = w.get(&format!("/v1/money?{find}")).await;
    assert_eq!((minor(&now["bills"]["to_pay_minor"]), minor(&now["bills"]["paid_minor"])), (5_000, 5_000), "paid by now, although not that day");
    let then = w.get(&format!("/v1/money?{find}&as_of={yesterday}")).await;
    assert_eq!((minor(&then["bills"]["to_pay_minor"]), minor(&then["bills"]["paid_minor"])), (5_000, 0));
    assert_eq!(then["as_of"], json!(yesterday));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_that_was_declined_and_paid_later_is_saved(pool: PgPool) {
    let w = world(app(pool), &["declined", "declined", "good"]).await;
    w.billed().await;
    let find = this_month(&w);
    let before = w.get(&format!("/v1/money/not-paid?{find}")).await;
    let numbers = |v: &Value| ["tries", "bills", "bills_minor", "saved", "saved_minor"].map(|k| v[k].as_i64().unwrap());
    assert_eq!(numbers(&before["total"]), [2, 2, 25_800, 0, 0], "{before}");
    pay(&w, 0, 12_900, "cash").await;
    let after = w.get(&format!("/v1/money/not-paid?{find}")).await;
    assert_eq!(numbers(&after["total"]), [2, 2, 25_800, 1, 12_900], "{after}");
    let causes: i64 = after["why"].as_array().unwrap().iter().map(|c| c["bills_minor"].as_i64().unwrap()).sum();
    assert_eq!(causes, 25_800, "the reasons come to the whole");
    // One that was declined and turned out to be paid is still a decline, and a saved one.
    let (id, _, _) = w.last(1).await;
    assert_eq!(w.notice(billing_help::paid(id, 12_900), "late").await, 200);
    let late = w.get(&format!("/v1/money/not-paid?{find}")).await;
    assert_eq!(numbers(&late["total"]), [2, 2, 25_800, 2, 25_800], "{late}");
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_sees_the_money_of_their_own_clubs_only(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good"]).await, club(app.clone(), "b", &["good", "good"]).await);
    here.billed().await;
    there.billed().await;
    Browser::staff(&app, "ada@example.com", &[]).await;
    let desk = Browser::staff(&app, "grace@example.com", &[("Finance", Some(vec![here.club]))]).await;
    let (first, last) = month();
    let days = format!("from={first}&to={last}");
    let mine = desk.get(&format!("/v1/money?{days}")).await.body;
    assert_eq!((mine["whole"].as_bool(), mine["clubs"].as_i64(), amount(&mine["owed"], "billed")), (Some(false), Some(1), 12_900));
    let rows = desk.get(&format!("/v1/money/lines?{days}&number=billed")).await.body;
    assert_eq!((rows["lines"].as_i64(), rows["rows"].as_array().unwrap().len()), (Some(1), 1));
    let by = desk.get(&format!("/v1/money/by/club?{days}")).await.body;
    assert_eq!(by.as_array().unwrap().iter().map(|r| r["key"].clone()).collect::<Vec<_>>(), [json!(here.club)]);
    // A club that is not theirs gets the very answer of one that does not exist.
    for number in ["owed", "held", "failed"] {
        let rows = desk.get(&format!("/v1/money/lines?{days}&number={number}")).await.body;
        assert!(rows["rows"].as_array().unwrap().iter().all(|r| r["club_id"] == json!(here.club)), "{number}: {rows}");
    }
    let found = |body: &Value| body["rows"].as_array().unwrap().iter().map(|r| r["club_id"].clone()).collect::<Vec<_>>();
    let by_sum = desk.get(&format!("/v1/money/lines?{days}&number=collected&search=129.00")).await.body;
    assert_eq!(found(&by_sum), [json!(here.club)], "a search finds nothing of another club either");
    for path in [
        "/v1/money?",
        "/v1/money/by/club?",
        "/v1/money/lines?number=billed&",
        "/v1/money/lines?number=owed&",
        "/v1/money/lines?number=held&",
        "/v1/money/lines?number=failed&",
        "/v1/money/not-paid?",
    ] {
        let theirs = desk.get(&format!("{path}{days}&scope=club:{}", there.club)).await;
        let nobodys = desk.get(&format!("{path}{days}&scope=club:{}", Uuid::now_v7())).await;
        assert_eq!((theirs.status.as_u16(), &theirs.body), (422, &nobodys.body), "{path}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_on_its_way_then_is_told_by_the_books_of_that_day(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "", ""]).await;
    w.billed().await;
    let line = |n: &str, provider_ref: Option<String>, gross_minor| PayoutLine {
        line_ref: n.into(),
        kind: "payment".into(),
        provider_ref,
        payment_ref: None,
        gross_minor,
        fee_minor: 345,
    };
    let refunded = w.last(0).await;
    w.done("POST", &format!("/v1/payments/{}/refunds", refunded.0), json!({ "amount_minor": 2_000, "reason": "Closed pool" })).await;
    let (bill, cash) = (invoice(&w, 2, 5_000).await, pay(&w, 2, 5_000, "cash").await);
    assert!(!bill.is_empty());
    // All of that three days ago, and what follows today.
    let back = "disable trigger user; UPDATE billing.ledger_entry SET entry_date = entry_date - 3, created_at = created_at - interval '3 days'; ALTER TABLE billing.ledger_entry enable trigger user";
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("ALTER TABLE billing.ledger_entry {back}"))).execute(&w.pool).await.unwrap();
    let lines = vec![line("1", refunded.2, 12_900), line("2", Some("demo_nobody".into()), 700)];
    let payout = Payout { provider_ref: "po_1".into(), arrived_on: month().0, net_minor: 12_910, currency: "USD".into(), lines };
    assert_eq!(w.notice(About::Payouts(vec![payout]), "1").await, 200);
    let deposit =
        json!({ "club_id": w.club, "kind": "cash", "amount_minor": 5_000, "received_on": settings::today("America/New_York"), "payment_ids": [cash] });
    w.done("POST", "/v1/billing/deposits", deposit).await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "TRUNCATE billing.money_change, billing.money_day, billing.money_month; INSERT INTO billing.money_change SELECT * FROM billing.money_off('{}', '2000-01-01', '2100-01-01')",
        w.club
    )))
    .execute(&w.pool)
    .await
    .unwrap();
    let today = settings::today("America/New_York");
    let then = today - chrono::Days::new(2);
    let on = |day: chrono::NaiveDate| format!("scope=club:{}&from={day}&to={day}", w.club);
    let before = opens(&w, &on(then)).await;
    assert_eq!(minor(&before["held"]["end_minor"]), 2 * 12_900 - 2_000 + 5_000);
    let now = opens(&w, &on(today)).await;
    assert_eq!(minor(&now["held"]["end_minor"]), 12_900 - 2_000 - 700, "one payment, the refund of the other and a line nobody knows");
    let (rows, _) = every_row(&w, &on(today), "held").await;
    let mut sums: Vec<i64> = rows.iter().map(|r| minor(&r["amount_minor"])).collect();
    sums.sort_unstable();
    assert_eq!(sums, [-2_000, -700, 12_900]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_rows_behind_a_number_are_found_by_payer_bill_reference_and_amount(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "declined", ""]).await;
    w.billed().await;
    invoice(&w, 3, 4_200).await;
    for (account, name) in w.accounts.iter().zip(["Grace", "Ines", "Noor", "Jonah"]) {
        sqlx::query("UPDATE people.person SET first_name = $2 WHERE id = (SELECT person_id FROM billing.account WHERE id = $1)")
            .bind(account)
            .bind(name)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    let find = this_month(&w);
    let (payment, _, provider_ref) = w.last(0).await;
    let (rows, _) = every_row(&w, &find, "collected").await;
    let its = rows.iter().find(|r| r["payment_id"] == json!(payment)).unwrap().clone();
    let (payer, bill, reference) = (its["payer"].as_str().unwrap(), its["invoice"].as_str().unwrap(), its["reference"].as_str().unwrap());
    assert_eq!(Some(reference), provider_ref.as_deref());
    let first = payer.split(' ').next().unwrap();
    for search in [bill, reference, payer, &format!("{first} 129.00"), &format!("129.00 {bill}")] {
        let (found, page) = every_row(&w, &format!("{find}&search={}", search.replace(' ', "%20")), "collected").await;
        assert!(found.iter().any(|r| r["id"] == its["id"]), "{search}: {found:?}");
        assert_eq!((minor(&page["lines"]), minor(&page["amount_minor"])), (found.len() as i64, sum_of(&found)), "{search}");
        assert!(found.iter().all(|r| r["payer"] == payer), "{search} finds nobody else: {found:?}");
    }
    let (found, page) = every_row(&w, &format!("{find}&search=129.00"), "collected").await;
    assert_eq!((found.len(), minor(&page["amount_minor"])), (2, 25_800));
    assert_eq!(every_row(&w, &format!("{find}&search=1.01"), "collected").await.0.len(), 0);
    assert_eq!(every_row(&w, &format!("{find}&way=cash"), "collected").await.0.len(), 0);

    // The one who was declined owes it, and stands there with a reason.
    let (failed, _) = every_row(&w, &find, "failed").await;
    let (who, why) = (failed[0]["payer"].as_str().unwrap().replace(' ', "%20"), failed[0]["detail"].as_str().unwrap());
    assert_eq!(every_row(&w, &format!("{find}&cause={why}&saved=false&search={who}"), "failed").await.0.len(), 1);
    assert_eq!(every_row(&w, &format!("{find}&saved=true"), "failed").await.0.len(), 0);
    let (owes, _) = every_row(&w, &format!("{find}&search={who}"), "owed").await;
    assert_eq!((owes.len(), sum_of(&owes)), (1, 12_900));
    for (path, status) in [
        ("number=owed&search=129.00", 422),
        ("number=owed&way=card", 422),
        ("number=billed&cause=expired", 422),
        ("number=collected&code=clearing", 422),
        ("number=nothing", 422),
        ("number=collected&search=!!", 422),
    ] {
        assert_eq!(w.desk.get(&format!("/v1/money/lines?{find}&{path}")).await.status.as_u16(), status, "{path}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_month_is_unusual_when_none_of_the_months_before_was_like_it(pool: PgPool) {
    let w = world(app(pool), &[""]).await;
    let this = month().0 - chrono::Months::new(1);
    // Months of written off debts, the oldest first, and the one that is asked for last.
    for (back, amount) in [(7, 900), (6, 1_100), (5, 1_000), (4, 1_050), (3, 950), (2, 1_000), (1, 980), (0, 1_300)] {
        sqlx::query("INSERT INTO billing.money_change (club_id, day, known_on, currency, code, kind, amount_minor, lines) VALUES ($1, $2, $2, 'USD', 'receivable', 'write_off', $3, 1), ($1, $2, $2, 'USD', 'receivable', 'invoice', 1000, 1)")
            .bind(w.club)
            .bind(this - chrono::Months::new(back))
            .bind(-amount)
            .execute(&w.pool)
            .await
            .unwrap();
    }
    let last = this + chrono::Months::new(1) - chrono::Days::new(1);
    let said = w.get(&format!("/v1/money?scope=club:{}&from={this}&to={last}", w.club)).await;
    assert_eq!(part(&said["owed"], "written_off")["unusual"], true, "none was as far from 1,000");
    assert_eq!(part(&said["owed"], "billed")["unusual"], false);
    let half = w.get(&format!("/v1/money?scope=club:{}&from={this}&to={}", w.club, this + chrono::Days::new(9))).await;
    assert_eq!(part(&half["owed"], "written_off")["unusual"], Value::Null, "a part of a month is not held against whole ones");
    assert_eq!(
        (half["before_from"].clone(), half["before_to"].clone()),
        (json!(this - chrono::Months::new(1)), json!(this + chrono::Days::new(9) - chrono::Months::new(1)))
    );
    let short = &half["owed"];
    let earlier = w.get(&format!("/v1/money?scope=club:{}&from={}&to={}", w.club, this - chrono::Months::new(1), this - chrono::Days::new(1))).await;
    assert_eq!(short["before_start_minor"], earlier["owed"]["start_minor"], "the days between the two are not left out");
}
