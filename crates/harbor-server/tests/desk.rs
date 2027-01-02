//! Coming in, guests, cards and sales, on a real database.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::NaiveDate;
use common::desk::{ALLOWED, Place, account, entries_at, has_photo, id, keyed, member, no_photo, owe, owe_since, person, place};
use common::{Client, with_key, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_scan_lets_in_or_says_why_not(pool: PgPool) {
    let p = place(pool).await;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    let no = p.scan("tw0001").await;
    assert_eq!(
        (no["kind"].as_str(), no["card"]["decision"]["reason"].as_str(), no["entry"]["let_in"].as_bool()),
        (Some("person"), Some("no_membership"), Some(false))
    );

    let m = member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let yes = p.scan("TW0001").await;
    assert_eq!((&yes["card"]["decision"]["allowed"], &yes["entry"]["let_in"], &yes["again"]), (&json!(true), &json!(true), &json!(false)));
    // The same card a moment later is the same visit.
    let again = p.scan("TW0001").await;
    assert_eq!((&again["again"], &again["entry"]["id"]), (&json!(true), &yes["entry"]["id"]));

    // Everything that can stop someone, through the whole path.
    let db = &p.app.pool;
    let ask = async || {
        let r = p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await;
        r.body["decision"]["reason"].as_str().unwrap().to_string()
    };
    assert_eq!(ask().await, "ok");
    sqlx::query("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on) VALUES ($1, $2, current_date - 2)")
        .bind(Uuid::now_v7())
        .bind(m)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(ask().await, "frozen");
    sqlx::query("DELETE FROM memberships.membership_freeze").execute(db).await.unwrap();
    let other = p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.other_club)).await;
    assert_eq!(other.body["decision"]["reason"], "other_club");
    let hours = json!({ "stretches": [{ "every_club": true, "days": [1, 2, 3, 4, 5, 6, 7], "opens": 0, "closes": 1440 }] });
    assert_eq!(p.staff.send("PUT", &format!("/v1/access/plans/{}", p.plan), Some(hours)).await.status, 200);
    let other = p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.other_club)).await;
    assert_eq!(other.body["decision"]["reason"], "ok");

    // Owing stops nobody until the club says so.
    let a = account(db, p.ada, p.club).await;
    owe(db, a, 12_900).await;
    assert_eq!(ask().await, "ok");
    let rule = |limit: Value, version| json!({ "club_id": p.club, "owes_limit_minor": limit, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": version });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule(json!(10_000), 0))).await.status, 200);
    assert_eq!(ask().await, "owes");
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule(json!(20_000), 0))).await.status, 412);
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule(json!(20_000), 1))).await.status, 200);
    assert_eq!(ask().await, "ok");
    sqlx::query("UPDATE people.person SET status = 'closed' WHERE id = $1").bind(p.ada).execute(db).await.unwrap();
    assert_eq!(ask().await, "closed");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_unpaid_bill_is_a_question_at_the_door_and_never_a_wall(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let step = async |action: &str| {
        sqlx::query("UPDATE billing.debt_step SET ended_at = now() WHERE ended_at IS NULL").execute(db).await.unwrap();
        sqlx::query("INSERT INTO billing.debt_step (id, club_id, after_days, action) VALUES ($1, $2, 14, $3)")
            .bind(Uuid::now_v7())
            .bind(p.club)
            .bind(action)
            .execute(db)
            .await
            .unwrap();
    };
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let a = account(db, p.ada, p.club).await;
    step("block").await;
    owe(db, a, 12_900).await;
    let ask = async |who: Uuid| p.staff.get(&format!("/v1/desk/people/{who}?club_id={}", p.club)).await.body["decision"].clone();
    assert_eq!(ask(p.ada).await["reason"], "ok", "a debt says nothing before its step comes");
    sqlx::query("UPDATE billing.account SET blocked_since = current_date WHERE id = $1").bind(a).execute(db).await.unwrap();
    let since: NaiveDate = sqlx::query_scalar("SELECT platform.today($1) - 10").bind(p.club).fetch_one(db).await.unwrap();
    // The one who pays, and whoever comes in on that plan.
    for who in [p.ada, p.leo] {
        let d = ask(who).await;
        assert_eq!((&d["allowed"], &d["reason"]), (&json!(false), &json!("owes")));
        assert_eq!(d["words"], format!("Overdue: 129.00 USD since {since}."));
        assert!(d["plan"].is_string(), "the plan is there all the same: {d}");
    }
    // Staff let the person in with a reason, which stays with their name.
    let manager = p.signed_in().await;
    let let_in = |note: Value| manager.post("/v1/desk/entries", json!({ "club_id": p.club, "person_id": p.ada, "let_in": true, "note": note }));
    assert_eq!(let_in(Value::Null).await.status, 422);
    let r = let_in(json!("Pays on Friday")).await;
    assert_eq!((r.status.as_u16(), &r.body["overruled"], &r.body["note"]), (201, &json!(true), &json!("Pays on Friday")), "{}", r.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE action = 'door.opened_by_hand'").await, 1);
    // A club without the step does not ask, and one that has it again does.
    step("person").await;
    assert_eq!(ask(p.ada).await["reason"], "ok");
    step("block").await;
    assert_eq!(ask(p.ada).await["reason"], "owes");
    // Nothing owed, nothing asked.
    owe(db, a, -12_900).await;
    assert_eq!(ask(p.ada).await["reason"], "ok");
}

/// A bill of the club, due so many days from today by its clock.
async fn bill(db: &PgPool, account: Uuid, amount: i64, days: i32) -> Uuid {
    let id = Uuid::now_v7();
    let mut tx = db.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO billing.invoice (id, club_id, account_id, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on, bill_to, bill_from, actor)
         SELECT $1, c.id, a.id, 'T-', 'USD', $3, 0, $3, d.today - 40, d.today + $4, '{}', '{}', '{}' FROM billing.account a JOIN platform.club c ON c.id = a.club_id
           CROSS JOIN LATERAL (SELECT (now() AT TIME ZONE c.time_zone)::date AS today) d WHERE a.id = $2",
    )
    .bind(id)
    .bind(account)
    .bind(amount)
    .bind(days)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("INSERT INTO billing.invoice_line (id, invoice_id, position, description, net_minor, tax_minor, tax_category, ledger_code) VALUES ($1, $2, 1, 'Coaching', $3, 0, 'standard', 'income')")
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(amount)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    owe(db, account, amount).await;
    id
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_what_is_overdue_stops_somebody(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let a = account(db, p.ada, p.club).await;
    let rule = json!({ "club_id": p.club, "owes_limit_minor": 0, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule)).await.status, 200);
    let card = async || p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await.body;
    let reason = async || card().await["decision"]["reason"].as_str().unwrap().to_string();
    let grace = async |days: i32| {
        sqlx::query(
            "INSERT INTO billing.club_settings (club_id, grace_days) VALUES ($1, $2) ON CONFLICT (club_id) DO UPDATE SET grace_days = excluded.grace_days",
        )
        .bind(p.club)
        .bind(days)
        .execute(db)
        .await
        .unwrap()
    };
    let today: NaiveDate =
        sqlx::query_scalar("SELECT (now() AT TIME ZONE time_zone)::date FROM platform.club WHERE id = $1").bind(p.club).fetch_one(db).await.unwrap();

    grace(0).await;
    bill(db, a, 9_900, 14).await;
    assert_eq!(reason().await, "ok", "not due yet");
    bill(db, a, 3_000, 0).await;
    assert_eq!(reason().await, "ok", "due today");
    bill(db, a, 4_500, -1).await;
    let says = card().await;
    let yesterday = today.pred_opt().unwrap();
    assert_eq!((&says["decision"]["reason"], &says["decision"]["words"]), (&json!("owes"), &json!(format!("Overdue: 45.00 USD since {yesterday}."))));
    let payer = &says["payers"][0];
    assert_eq!((&payer["owes_minor"], &payer["overdue_minor"], &payer["overdue_since"]), (&json!(17_400), &json!(4_500), &json!(yesterday)));

    // A payment that has no answer yet covers what it is for, and no more than that.
    let pays = async |amount: i64| {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, currency, state, cause, actor) VALUES ($1, $2, $3, 'bank', $4, 'USD', 'pending', 'staff', '{}')")
            .bind(id)
            .bind(p.club)
            .bind(a)
            .bind(amount)
            .execute(db)
            .await
            .unwrap();
        id
    };
    let ends = async |id: Uuid| sqlx::query("UPDATE billing.payment SET state = 'declined' WHERE id = $1").bind(id).execute(db).await.unwrap();
    let whole = pays(4_500).await;
    assert_eq!(reason().await, "ok", "on its way");
    ends(whole).await;
    assert_eq!(reason().await, "owes", "it did not arrive");
    let part = pays(4_000).await;
    assert_eq!(card().await["decision"]["words"], format!("Overdue: 5.00 USD since {yesterday}."));
    ends(part).await;

    // A later day that was agreed counts until it has passed.
    sqlx::query("INSERT INTO billing.debt_case (id, club_id, account_id, opened_on, promised_on, promised_minor) VALUES ($1, $2, $3, $4, $4, 4500)")
        .bind(Uuid::now_v7())
        .bind(p.club)
        .bind(a)
        .bind(today)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(reason().await, "ok", "agreed for today");
    sqlx::query("UPDATE billing.debt_case SET promised_on = $1").bind(yesterday).execute(db).await.unwrap();
    assert_eq!(reason().await, "owes", "the agreed day has passed");

    // Another system still takes their payments, so it may be paid there.
    sqlx::query("INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), $1, 'payments', 'there')")
        .bind(p.club)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(reason().await, "ok", "paid elsewhere");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_stopped_before_the_days_of_grace_are_over(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let a = account(db, p.ada, p.club).await;
    let rule = json!({ "club_id": p.club, "owes_limit_minor": 0, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule)).await.status, 200);
    // A club that never set its days waits three. One that did waits as long as it said.
    sqlx::query("DELETE FROM billing.club_settings WHERE club_id = $1").bind(p.club).execute(db).await.unwrap();
    bill(db, a, 4_500, -3).await;
    let card = async || p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await.body;
    let said = card().await;
    assert_eq!((&said["decision"]["reason"], &said["payers"][0]["overdue_minor"]), (&json!("ok"), &json!(4_500)), "the last of three days, and it is shown");
    assert!(said["payers"][0]["overdue_since"].is_string());
    // A club whose settings were opened and left as they are waits as long as one that never opened them.
    let fresh = "INSERT INTO billing.club_settings (club_id) VALUES ($1)";
    sqlx::query(fresh).bind(p.club).execute(db).await.unwrap();
    assert_eq!(card().await["decision"]["reason"], "ok");
    for (days, reason) in [(2, "owes"), (3, "ok"), (0, "owes"), (10, "ok")] {
        sqlx::query(
            "INSERT INTO billing.club_settings (club_id, grace_days) VALUES ($1, $2) ON CONFLICT (club_id) DO UPDATE SET grace_days = excluded.grace_days",
        )
        .bind(p.club)
        .bind(days)
        .execute(db)
        .await
        .unwrap();
        assert_eq!(card().await["decision"]["reason"], reason, "{days} days of grace, three days after");
    }
    sqlx::query("DELETE FROM billing.club_settings WHERE club_id = $1").bind(p.club).execute(db).await.unwrap();
    bill(db, a, 1_000, -4).await;
    assert_eq!(card().await["decision"]["reason"], "owes", "the day after three days of grace");
    sqlx::query(fresh).bind(p.club).execute(db).await.unwrap();
    assert_eq!(card().await["decision"]["reason"], "owes", "the same with fresh settings");
}

/// Something bought on account, or a balance that was brought along, has no bill and so no day to be paid by. It gets the days
/// of grace too, from the day it was put on the account, at the door as in the lists.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_has_no_bill_gets_the_days_of_grace_too(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    let person = p.signed_in().await;
    let books = with_key(&p.app, &["people.read", "billing.read"]).await;
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let a = account(db, p.ada, p.club).await;
    let rule = json!({ "club_id": p.club, "owes_limit_minor": 0, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule)).await.status, 200);
    let today: NaiveDate = sqlx::query_scalar("SELECT platform.today($1)").bind(p.club).fetch_one(db).await.unwrap();
    // Whether the payer and the family are asked, what the desk shows as overdue and since when. The door, the rule for one payer,
    // the list of clubs and the days on the list of who owes all say the same.
    let see = async |asked: bool, overdue: i64, since: Option<i64>| {
        for who in [p.ada, p.leo] {
            let card = p.staff.get(&format!("/v1/desk/people/{who}?club_id={}", p.club)).await.body;
            assert_eq!(card["decision"]["reason"], if asked { "owes" } else { "ok" }, "{}", card["decision"]);
            let payer =
                card["payers"].as_array().unwrap().iter().find(|x| x["owes_minor"].as_i64() > Some(0)).cloned().unwrap_or(json!({ "overdue_minor": 0 }));
            assert_eq!(payer["overdue_minor"], overdue);
            assert_eq!(payer["overdue_since"], json!(since.map(|n| today - chrono::Days::new(n as u64))));
        }
        let clubs = books.get("/v1/clubs/page?limit=50").await.body;
        let club = clubs["rows"].as_array().unwrap().iter().find(|c| c["id"] == json!(p.club)).unwrap().clone();
        let one: i64 = sqlx::query_scalar("SELECT billing.overdue($1, $2)").bind(a).bind(today).fetch_one(db).await.unwrap();
        assert_eq!((one, club["overdue_minor"].as_i64()), (overdue, Some(overdue)));
    };
    let listed = async || {
        let since: Option<NaiveDate> = sqlx::query_scalar("SELECT late_since FROM billing.unpaid_since($1)").bind(a).fetch_one(db).await.unwrap();
        since.map(|d| (today - d).num_days())
    };

    // Bought today at the desk of a club whose limit is zero: owed, and nobody is asked.
    let balls = item(&p, "Balls", 2000, 10).await;
    let sold = person
        .made(
            "/v1/desk/sales",
            json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [{ "item_id": balls, "quantity": 1, "unit_minor": 2000 }],
                "payments": [{ "method": "on_account", "amount_minor": 2160, "payer_id": p.ada }] }),
        )
        .await;
    see(false, 0, None).await;
    assert_eq!(listed().await, Some(0));

    // A balance from three days ago is on its last day of grace, and shown. A day later they are asked, for that part only.
    owe_since(db, a, 5000, 3).await;
    see(false, 5000, Some(3)).await;
    owe_since(db, a, 700, 4).await;
    see(true, 5700, Some(4)).await;
    assert_eq!(listed().await, Some(4));
    let words = p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.leo, p.club)).await.body["decision"]["words"].clone();
    assert_eq!(words, format!("Overdue: 57.00 USD since {}.", today - chrono::Days::new(4)));

    // Money received pays the oldest first, whatever the day it came.
    owe_since(db, a, -500, 0).await;
    see(true, 5700 - 500, Some(4)).await;
    owe_since(db, a, -200, 0).await;
    see(false, 5000, Some(3)).await;
    // What is given back at the desk is taken off its own sale and leaves the older part as it is.
    let back = json!({ "point_id": p.desk, "reason": "Wrong size", "lines": [{ "line_id": sold["lines"][0]["id"], "quantity": 1, "to_shelf": true }],
        "payments": [{ "method": "on_account", "amount_minor": 2160, "payer_id": p.ada }] });
    person.made(&format!("/v1/desk/sales/{}/returns", id(&sold)), back).await;
    see(false, 5000, Some(3)).await;

    // A bill keeps its own day beside it.
    bill(db, a, 1000, -5).await;
    see(true, 6000, Some(5)).await;
}

/// Bought on account and scanned a moment later: nobody is stopped. The same balance stops them, and whoever comes in on their
/// plan, once the days of grace are over, and only where the club stops for debts.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn bought_on_account_and_scanned_a_moment_later_stops_nobody(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let cards = [(p.ada, "TW0001"), (p.leo, "TW0002")];
    for (who, value) in cards {
        p.made(&format!("/v1/people/{who}/cards"), json!({ "value": value })).await;
    }
    let stops_above = async |limit: Value, version: i64| {
        let rule =
            json!({ "club_id": p.club, "owes_limit_minor": limit, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": version });
        assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule)).await.status, 200);
    };
    stops_above(json!(0), 0).await;
    let today: NaiveDate = sqlx::query_scalar("SELECT platform.today($1)").bind(p.club).fetch_one(db).await.unwrap();
    let scanned = async |reason: &str, overdue: i64| {
        for (_, value) in cards {
            let card = p.scan(value).await["card"].clone();
            assert_eq!(card["decision"]["reason"], reason, "{value}: {}", card["decision"]);
            let payer = card["payers"].as_array().unwrap().iter().find(|x| x["person_id"] == json!(p.ada)).unwrap().clone();
            assert_eq!((&payer["owes_minor"], &payer["overdue_minor"]), (&json!(2_160), &json!(overdue)), "{value}");
        }
    };

    let balls = item(&p, "Balls", 2_000, 10).await;
    let sale = json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [{ "item_id": balls, "quantity": 1, "unit_minor": 2_000 }],
        "payments": [{ "method": "on_account", "amount_minor": 2_160, "payer_id": p.ada }] });
    p.made("/v1/desk/sales", sale).await;
    scanned("ok", 0).await;

    // The same sale as it looks some days later. What is in the books is never changed, so the test steps around that.
    let days_pass = async |days: i32| {
        let mut tx = db.begin().await.unwrap();
        sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
        let moved = sqlx::query("UPDATE billing.ledger_entry SET entry_date = entry_date - $1").bind(days).execute(&mut *tx).await.unwrap();
        assert!(moved.rows_affected() > 0);
        tx.commit().await.unwrap();
    };
    days_pass(3).await;
    scanned("ok", 2_160).await;
    days_pass(1).await;
    scanned("owes", 2_160).await;
    let said = p.scan("TW0001").await["card"]["decision"].clone();
    assert_eq!((&said["allowed"], &said["words"]), (&json!(false), &json!(format!("Overdue: 21.60 USD since {}.", today - chrono::Days::new(4)))));

    // A higher limit, or a club that does not stop for debts, lets them in with the same balance.
    stops_above(json!(2_160), 1).await;
    scanned("ok", 2_160).await;
    stops_above(Value::Null, 2).await;
    scanned("ok", 2_160).await;
}

/// A debt that opens at once after a declined payment stops nobody for what was only bought today.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_declined_payment_of_before_stops_nobody_for_what_was_bought_today(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    let a = account(db, p.ada, p.club).await;
    let rule = json!({ "club_id": p.club, "owes_limit_minor": 0, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule)).await.status, 200);
    let sql = async |sql: &str| assert_eq!(sqlx::query(sqlx::AssertSqlSafe(sql.to_string())).bind(a).execute(db).await.unwrap().rows_affected(), 1, "{sql}");
    owe(db, a, 4_500).await;
    sql("INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, currency, state, cause, actor) SELECT gen_random_uuid(), club_id, id, 'card', 4500, 'USD', 'declined', 'staff', '{}' FROM billing.account WHERE id = $1").await;
    let scanned = async || p.scan("TW0001").await["card"]["decision"]["reason"].clone();
    assert_eq!(scanned().await, "owes");
    owe_since(db, a, -4_500, 0).await;
    assert_eq!(scanned().await, "ok", "settled in another way");

    let balls = item(&p, "Balls", 500, 10).await;
    let sale = json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [{ "item_id": balls, "quantity": 1, "unit_minor": 500 }],
        "payments": [{ "method": "on_account", "amount_minor": 540, "payer_id": p.ada }] });
    p.signed_in().await.made("/v1/desk/sales", sale).await;
    sql("INSERT INTO billing.debt_case (id, club_id, account_id, opened_on) SELECT gen_random_uuid(), club_id, id, platform.today(club_id) FROM billing.account WHERE id = $1").await;
    let owes: i64 = sqlx::query_scalar("SELECT billing.overdue($1, platform.today($2) + 1)").bind(a).bind(p.club).fetch_one(db).await.unwrap();
    assert_eq!((owes, scanned().await), (540, json!("ok")), "it is owed, and nobody is asked for it yet");
}

/// The door goes by the same days as the steps for a debt, and asks nobody for what the club or the provider has to settle.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_stopped_for_a_card_the_provider_did_not_ask_for(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let a = account(db, p.ada, p.club).await;
    let rule = json!({ "club_id": p.club, "owes_limit_minor": 0, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule)).await.status, 200);
    bill(db, a, 4_500, -10).await;
    let sql = async |sql: &str| sqlx::query(sqlx::AssertSqlSafe(sql.to_string())).bind(a).execute(db).await.unwrap().rows_affected();
    sql("INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name, settings, state) SELECT gen_random_uuid(), club_id, 'demo', '{card}', 'one', '{}', 'on' FROM billing.account WHERE id = $1").await;
    sql("INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, is_default) VALUES (gen_random_uuid(), $1, 'demo', 'tok_good', 'card', true)").await;
    let card = async || p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await.body;
    let reason = async || card().await["decision"]["reason"].as_str().unwrap().to_string();
    assert_eq!(reason().await, "owes");

    sql("INSERT INTO billing.provider_refusal (id, provider_account_id, said, began_at) SELECT gen_random_uuid(), o.id, 'No such key.', now() - interval '9 days' FROM billing.provider_account o JOIN billing.account a ON a.club_id = o.club_id WHERE a.id = $1").await;
    let said = card().await;
    assert_eq!(
        (&said["decision"]["reason"], &said["payers"][0]["overdue_minor"]),
        (&json!("ok"), &json!(4_500)),
        "the provider refuses the club, and it is shown"
    );
    let ends = "UPDATE billing.provider_refusal SET ended_at = now(), ended_by = '{}' WHERE $1::uuid IS NOT NULL";
    assert_eq!(sql(ends).await, 1);
    assert_eq!(reason().await, "ok", "those days are no days of grace");
    assert_eq!(sql("UPDATE billing.provider_refusal SET began_at = now() - interval '2 days' WHERE $1::uuid IS NOT NULL").await, 1);
    assert_eq!(reason().await, "owes", "enough days are left without them");

    sql("INSERT INTO billing.payment (id, club_id, account_id, method_id, how, amount_minor, currency, state, cause, actor) SELECT gen_random_uuid(), a.club_id, a.id, m.id, 'card', 4500, 'USD', 'missed', 'staff', '{}' FROM billing.account a JOIN billing.payment_method m ON m.account_id = a.id WHERE a.id = $1").await;
    sql("INSERT INTO billing.payment_failure (id, payment_id, account_id, method_id, kind, code, cause, next) SELECT gen_random_uuid(), id, account_id, method_id, 'refused', 'refused', 'unknown', 'person' FROM billing.payment WHERE account_id = $1").await;
    assert_eq!(reason().await, "ok", "somebody has to look at it first");
    assert_eq!(sql("UPDATE billing.payment_failure SET lifted_at = now(), lifted_by = '{}' WHERE account_id = $1").await, 1);
    assert_eq!(reason().await, "owes");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn of_a_bill_in_parts_only_the_parts_that_were_due_count(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let a = account(db, p.ada, p.club).await;
    let bill = bill(db, a, 9_000, -30).await;
    let plan = Uuid::now_v7();
    let mut tx = db.begin().await.unwrap();
    sqlx::query("INSERT INTO billing.installment_plan (id, invoice_id, total_minor, actor) VALUES ($1, $2, 9000, '{}')")
        .bind(plan)
        .bind(bill)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO billing.installment (id, plan_id, position, due_on, amount_minor)
         SELECT gen_random_uuid(), $1, n, (now() AT TIME ZONE c.time_zone)::date + 30 * n - 45, 3000 FROM platform.club c, generate_series(1, 3) n WHERE c.id = $2",
    )
    .bind(plan)
    .bind(p.club)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let payer = p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await.body["payers"][0].clone();
    let first: NaiveDate = sqlx::query_scalar("SELECT min(due_on) FROM billing.installment").fetch_one(db).await.unwrap();
    assert_eq!((&payer["owes_minor"], &payer["overdue_minor"], &payer["overdue_since"]), (&json!(9_000), &json!(3_000), &json!(first)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn ten_scans_at_once_are_one_visit(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    let scans: Vec<_> = (0..10).map(|_| p.scan("TW0001")).collect();
    let mut fresh = 0;
    for s in futures(scans).await {
        fresh += usize::from(s["again"] == json!(false));
    }
    assert_eq!((fresh, p.one::<i64>("SELECT count(*) FROM access.entry").await), (1, 1));
}

/// Runs them at the same time, on this one thread: every wait in the database lets the others go on.
async fn futures<F: Future>(all: Vec<F>) -> Vec<F::Output> {
    let mut all: Vec<_> = all.into_iter().map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        for (f, out) in all.iter_mut().filter(|a| a.1.is_none()) {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(cx) {
                *out = Some(v);
            }
        }
        if all.iter().all(|a| a.1.is_some()) { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
    })
    .await;
    all.into_iter().map(|a| a.1.unwrap()).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_card_that_was_cut_short_lets_nobody_in_and_is_counted(pool: PgPool) {
    let p = place(pool).await;
    for who in [p.ada, p.leo] {
        member(&p.app.pool, who, &[who], p.club, p.plan, "active").await;
    }
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "10048213" })).await;
    p.made(&format!("/v1/people/{}/cards", p.leo), json!({ "value": "8213" })).await;
    let scan = |text: &str, more: Value| {
        let mut body = json!({ "club_id": p.club, "point_id": p.desk, "text": text });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    let answer = async |text: &str, more: Value| p.post("/v1/desk/scan", scan(text, more)).await.body;
    let reason = |a: &Value| a["entry"]["reason"].as_str().map(String::from);

    // The end of Ada's card is Leo's number. It opens nothing until the same came twice.
    let end = answer("8213", json!({})).await;
    assert_eq!(
        (&end["kind"], &end["card"], &end["entry"]["let_in"], reason(&end).unwrap()),
        (&json!("unknown"), &Value::Null, &json!(false), "not_read".into())
    );
    assert_eq!(answer("8213", json!({ "again": true })).await["card"]["first_name"], "Leo");
    assert_eq!(answer("10048213", json!({})).await["card"]["first_name"], "Ada");

    // Without knowing how a card looks, one scan is not enough to say that nobody has it.
    let first = answer("55501234", json!({})).await;
    assert_eq!(
        (reason(&first).unwrap().as_str(), &first["words"]),
        ("not_read", &json!("The card may not have scanned completely. Please scan it again, slowly."))
    );
    let second = answer("55501234", json!({ "again": true })).await;
    assert_eq!((reason(&second).unwrap().as_str(), &second["words"]), ("unknown", &json!("Card not recognized.")));
    // What a hand typed is no scan, and is not written down.
    let typed = answer("55501234", json!({ "by_hand": true })).await;
    assert_eq!((&typed["entry"], &typed["words"]), (&Value::Null, &json!("Card not recognized.")));

    let rule = |lengths: Value, version: i32| json!({ "club_id": p.club, "owes_limit_minor": null, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "card_lengths": lengths, "version": version });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule(json!([3]), 0))).await.status, 422);
    // The reader of a door sends a number whole, so there nobody's is nobody's until the club says how long its cards are.
    let made = p.made("/v1/access/machines", json!({ "point_id": p.desk, "club_id": p.club, "name": "Left", "kind": "desk" })).await;
    let paired = Client::new(&p.app).with("x-harbor-pair", made["code"].as_str().unwrap()).send("POST", "/v1/machine/pair", None).await;
    let machine = Client::new(&p.app).with("x-harbor-machine", paired.body["key"].as_str().unwrap());
    let door = async |text: &str| machine.send("POST", "/v1/machine/check", Some(json!({ "text": text }))).await.body["decision"]["reason"].clone();
    assert_eq!((door("100482").await, door("8213").await), (json!("unknown"), json!("ok")));
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule(json!([8]), 0))).await.status, 200);
    assert_eq!((door("100482").await, door("55501234").await), (json!("not_read"), json!("unknown")));
    let floor = p.staff.get(&format!("/v1/desk/floor?club_id={}", p.club)).await.body;
    assert_eq!(floor["card_lengths"], json!([8]));
    assert_eq!(reason(&answer("5550123", json!({})).await).unwrap(), "not_read", "one is missing");
    assert_eq!(reason(&answer("55501234", json!({})).await).unwrap(), "unknown", "it is whole at once");
    // A club with both kinds of number needs no second scan.
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule(json!([4, 8]), 1))).await.status, 200);
    assert_eq!(answer("8213", json!({})).await["card"]["first_name"], "Leo");

    let read = p.staff.get(&format!("/v1/desk/readings?club_id={}", p.club)).await.body;
    assert_eq!((&read[0]["point_id"], &read[0]["not_read"], &read[0]["nobodys"]), (&json!(p.desk), &json!(3), &json!(2)), "{read}");
    let listed = p.staff.get(&format!("/v1/desk/entries?club_id={}&reason=not_read", p.club)).await.body;
    assert_eq!(listed["entries"].as_array().unwrap().len(), 3);
    assert!(listed["entries"].as_array().unwrap().iter().all(|e| e["person_id"].is_null()), "nobody is named: {listed}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn codes_change_and_cards_end(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let code = p.staff.get(&format!("/v1/people/{}/entry-code", p.ada)).await.body;
    assert!(code["picture"].as_str().unwrap().contains("<svg"));
    assert_eq!(p.scan(code["code"].as_str().unwrap()).await["entry"]["how"], "code");
    let mut forged = code["code"].as_str().unwrap().to_string();
    forged.replace_range(20..21, if &forged[20..21] == "A" { "B" } else { "A" });
    assert_eq!(p.scan(&forged).await["kind"], "unknown");
    let cut = p.scan(&forged[..130]).await;
    assert_eq!(
        (&cut["kind"], &cut["entry"]["reason"], &cut["words"]),
        (&json!("unknown"), &json!("not_read"), &json!("The card didn't scan completely. Please scan it again, slowly."))
    );

    let cards = format!("/v1/people/{}/cards", p.ada);
    // A card from the old system works, and can be switched off.
    sqlx::query("INSERT INTO people.person_external_ref (id, person_id, system, value) VALUES ($1, $2, 'card', 'OLD7'), ($3, $2, 'legacy', 'P-77')")
        .bind(Uuid::now_v7())
        .bind(p.ada)
        .bind(Uuid::now_v7())
        .execute(&p.app.pool)
        .await
        .unwrap();
    assert_eq!(p.scan("old7").await["kind"], "person");
    assert_eq!(p.scan("P-77").await["kind"], "unknown", "an old number that is not a card opens nothing");
    assert_eq!(p.post(&format!("/v1/people/{}/cards", p.leo), json!({ "value": "OLD7" })).await.status, 409);
    assert_eq!(p.post(&format!("{cards}/end"), json!({ "value": "OLD7", "reason": "" })).await.status, 422);
    assert_eq!(p.post(&format!("{cards}/end"), json!({ "value": "OLD7", "reason": "Lost" })).await.status, 200);
    let lost = p.scan("OLD7").await;
    assert_eq!((&lost["card"]["decision"]["reason"], &lost["entry"]["let_in"]), (&json!("card_ended"), &json!(false)));
    // Found again by someone else, the plastic can be used once more.
    p.made(&format!("/v1/people/{}/cards", p.leo), json!({ "value": "OLD7" })).await;
    assert_eq!(p.scan("OLD7").await["card"]["first_name"], "Leo");
    assert_eq!(p.post(&cards, json!({ "value": "4111 1111 1111 1111" })).await.status, 422);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn letting_in_against_the_rules_needs_a_reason_and_can_be_taken_back(pool: PgPool) {
    let p = place(pool).await;
    let body = |let_in: bool, note: Value| json!({ "club_id": p.club, "person_id": p.ada, "let_in": let_in, "note": note });
    // It goes against the rules of the club, so it takes a person who may do that. The front desk alone may not, and no key may.
    let front = with_person(&p.app, &["people.read", "desk.use"]).await;
    assert_eq!(front.send("POST", "/v1/desk/entries", Some(body(true, json!("Trial day")))).await.status, 403);
    assert_eq!(front.send("POST", "/v1/desk/entries", Some(body(false, json!("Came to the wrong club")))).await.status, 201);
    assert_eq!(p.by_key().await.post("/v1/desk/entries", body(true, json!("Trial day"))).await.status, 403);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry WHERE let_in").await, 0);
    let manager = p.signed_in().await;
    let ask = |let_in: bool, note: Value| manager.post("/v1/desk/entries", body(let_in, note));
    let r = ask(true, json!(null)).await;
    assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some("note")));
    assert_eq!(ask(false, json!(" ")).await.status, 422);
    let r = ask(true, json!("Trial day")).await;
    assert_eq!((r.status.as_u16(), &r.body["overruled"], &r.body["reason"]), (201, &json!(true), &json!("no_membership")));
    let undo = format!("/v1/desk/entries/{}/undo", id(&r.body));
    let now = p.staff.get(&format!("/v1/desk/entries?club_id={}", p.club)).await.body;
    assert_eq!(
        (&now["in_today"], &now["entries"][0]["time_zone"]),
        (&json!(1), &json!("America/New_York")),
        "the count and the list go by the clock of the club"
    );
    assert_eq!(p.post(&undo, json!({})).await.body["undone"], true);
    assert_eq!(p.post(&undo, json!({})).await.status, 409);
    let page = p.staff.get(&format!("/v1/desk/entries?club_id={}", p.club)).await.body;
    assert_eq!((&page["in_today"], page["entries"].as_array().unwrap().len()), (&json!(0), 2), "taken back, it stays in the log");
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE action IN ('door.opened_by_hand', 'entry.undone')").await, 2);
    // The log itself cannot be changed, whoever asks.
    for sql in ["UPDATE access.entry SET let_in = false", "DELETE FROM access.entry", "TRUNCATE access.entry CASCADE"] {
        assert!(sqlx::query(sql).execute(&p.app.pool).await.is_err(), "{sql}");
    }
}

/// A club that runs in Harbor alone weighs by itself how long a door without its link may go by its list.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_in_harbor_alone_chooses_how_long_a_list_is_good(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let made = p.made("/v1/access/machines", json!({ "point_id": p.desk, "club_id": p.club, "name": "Left", "kind": "desk" })).await;
    let paired = Client::new(&p.app).with("x-harbor-pair", made["code"].as_str().unwrap()).send("POST", "/v1/machine/pair", None).await;
    let machine = Client::new(&p.app).with("x-harbor-machine", paired.body["key"].as_str().unwrap());
    let rule = |hours: i32, version: i32| json!({ "club_id": p.club, "owes_limit_minor": null, "code_seconds": 30, "allow_list_hours": hours, "guest_passes_month": 2, "version": version });
    let put = async |hours, version| p.staff.send("PUT", "/v1/access/rules", Some(rule(hours, version))).await;
    assert_eq!(put(169, 0).await.status, 422);
    for (version, hours) in [72, 168].into_iter().enumerate() {
        let saved = put(hours, version as i32).await;
        assert_eq!((saved.status.as_u16(), &saved.body["allow_list_hours"]), (200, &json!(hours)), "{}", saved.body);
        let read = p.staff.get(&format!("/v1/access/rules?club_id={}", p.club)).await.body;
        assert_eq!((&read["allow_list_hours"], &read["decided_there"]), (&json!(hours), &json!(false)));
        assert_eq!(common::list_hours(&machine).await, i64::from(hours));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_who_is_blocked_comes_in_nowhere(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    let made = p.made("/v1/access/machines", json!({ "point_id": p.desk, "club_id": p.club, "name": "Left", "kind": "desk" })).await;
    let paired = Client::new(&p.app).with("x-harbor-pair", made["code"].as_str().unwrap()).send("POST", "/v1/machine/pair", None).await;
    assert_eq!(paired.status, 200, "{}", paired.body);
    let machine = Client::new(&p.app).with("x-harbor-machine", paired.body["key"].as_str().unwrap());
    let check = async || machine.send("POST", "/v1/machine/check", Some(json!({ "text": "TW0001" }))).await.body["decision"].clone();
    let on_list = async || machine.get("/v1/machine/allow-list").await.body["list"].as_str().unwrap().contains(&p.ada.to_string());
    assert_eq!((check().await["allowed"].clone(), on_list().await), (json!(true), true));

    let block = p.made(&format!("/v1/people/{}/blocks", p.ada), json!({ "scope": ["enter", "buy"], "reason": "Took a towel", "club_id": p.club })).await;
    let desk = p.scan("TW0001").await;
    let decision = &desk["card"]["decision"];
    assert_eq!((&decision["reason"], &desk["entry"]["let_in"]), (&json!("blocked"), &json!(false)));
    assert!(decision["words"].as_str().unwrap().contains("Took a towel"));
    // A door says no and does not say why, also without its link.
    let door = check().await;
    assert_eq!((&door["allowed"], &door["words"]), (&json!(false), &json!("Please see the front desk.")));
    assert!(!on_list().await);
    // A reason at the desk does not lift it.
    let anyway = json!({ "club_id": p.club, "person_id": p.ada, "let_in": true, "note": "Only for today" });
    assert_eq!(p.post("/v1/desk/entries", anyway).await.status, 409);
    let towel = item(&p, "Towel", 500, 5).await;
    let sale = json!({ "club_id": p.club, "person_id": p.ada, "lines": [{ "item_id": towel, "quantity": 1, "unit_minor": 500 }], "payments": [] });
    let r = p.post("/v1/desk/sales", sale).await;
    assert!(r.status == 409 && r.body["detail"].as_str().unwrap().contains("Took a towel"), "{}", r.body);
    // The rest of the family, and once it is lifted.
    let leo = p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.leo, p.club)).await.body;
    assert_eq!(leo["decision"]["reason"], "ok");
    sqlx::query("UPDATE people.block SET lifted_at = now(), lifted_by = '{}' WHERE id = $1").bind(id(&block)).execute(&p.app.pool).await.unwrap();
    assert_eq!(check().await["allowed"], true);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_block_holds_at_the_door_from_the_moment_it_is_made(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let path = format!("/v1/people/{}/blocks", p.ada);
    let ask = async || p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await.body["decision"]["reason"].clone();
    p.made(&path, json!({ "scope": ["book", "buy", "sign_in"], "reason": "Took a towel" })).await;
    assert_eq!(ask().await, "ok", "a door asks only about coming in");
    // A day begins last in Pago Pago and first on Kiritimati.
    for (zone, club) in [("Pacific/Pago_Pago", Some(p.club)), ("Pacific/Pago_Pago", None), ("Pacific/Kiritimati", Some(p.club)), ("Pacific/Kiritimati", None)] {
        sqlx::query("UPDATE platform.club SET time_zone = $2 WHERE id = $1").bind(p.club).bind(zone).execute(&p.app.pool).await.unwrap();
        p.made(&path, json!({ "scope": ["enter"], "reason": "Took a towel", "club_id": club })).await;
        assert_eq!(ask().await, "blocked", "{zone}");
        sqlx::query("UPDATE people.block SET lifted_at = now(), lifted_by = '{}' WHERE lifted_at IS NULL").execute(&p.app.pool).await.unwrap();
        assert_eq!(ask().await, "ok", "{zone}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn guests_are_counted_and_a_pass_works_once(pool: PgPool) {
    let p = place(pool).await;
    let ask = |name: &str, extra: Value| p.post("/v1/desk/guests", json!({ "club_id": p.club, "host_person_id": p.ada, "name": name, "extra_reason": extra }));
    // Four at once, and two are left.
    let all = futures(vec![ask("Una", json!(null)), ask("Dov", json!(null)), ask("Tre", json!(null)), ask("Kai", json!(null))]).await;
    assert_eq!(all.iter().filter(|r| r.status == 201).count(), 2);
    assert_eq!(ask("Mina", json!("Birthday party")).await.status, 201);
    let pass = id(&all.iter().find(|r| r.status == 201).unwrap().body);
    assert_eq!(p.scan(&format!("GP{pass}")).await["kind"], "guest");
    let enter = || p.post("/v1/desk/entries", json!({ "club_id": p.club, "guest_pass_id": pass, "let_in": true }));
    let both = futures(vec![enter(), enter()]).await;
    let mut codes: Vec<u16> = both.iter().map(|r| r.status.as_u16()).collect();
    codes.sort_unstable();
    assert_eq!(codes, [201, 409]);
    assert_eq!(p.post(&format!("/v1/desk/guests/{pass}/cancel"), json!({})).await.status, 409);
}

async fn item(p: &Place, name: &str, price: i64, on_hand: i32) -> Uuid {
    id(&p.made("/v1/stock", json!({ "club_id": p.club, "name": name, "barcodes": [format!("BC-{name}")], "price_minor": price, "tax_rate": 800, "counted": true, "on_hand": on_hand })).await)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sale_paid_in_several_ways_is_made_whole_or_not_at_all(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let balls = item(&p, "Balls", 1000, 10).await;
    let check = json!({ "method": "check", "reference": "41", "amount_minor": 500 });
    let sale = |pay: Value| json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [{ "item_id": balls, "quantity": 1, "unit_minor": 1000 }], "payments": pay });
    let whole = sale(json!([check, { "method": "cash", "amount_minor": 580 }]));
    let made = async || {
        (
            p.one::<i64>("SELECT count(*) FROM desk.sale").await,
            p.one::<i64>("SELECT count(*) FROM desk.sale_payment").await,
            p.one::<i64>("SELECT count(*) FROM billing.ledger_entry").await,
            p.one::<i32>("SELECT on_hand FROM desk.item_club").await,
        )
    };
    // The check is good and the drawer is closed, or the sum is short, or the second way is not taken here.
    let refused = [
        whole.clone(),
        sale(json!([check, { "method": "check", "reference": "42", "amount_minor": 579 }])),
        sale(json!([check, { "method": "wire", "reference": "W1", "amount_minor": 580 }])),
        sale(json!([check, { "method": "check", "reference": "42", "amount_minor": 1080 }, { "method": "check", "reference": "43", "amount_minor": -500 }])),
    ];
    for body in refused {
        assert_eq!(p.post("/v1/desk/sales", body).await.status, 422);
        assert_eq!(made().await, (0, 0, 0, 10), "no half a sale");
    }
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await;
    // The page closed before the answer came. It asks again with the same key, also while the first is still under way.
    let ask = async || {
        let mut c = Client::new(&p.app);
        c.headers.clone_from(&p.staff.headers);
        c.with("idempotency-key", "one-sale").send("POST", "/v1/desk/sales", Some(whole.clone())).await
    };
    let (first, second) = tokio::join!(ask(), ask());
    let third = ask().await;
    assert_eq!((first.status.as_u16(), second.status.as_u16(), third.status.as_u16()), (201, 201, 201), "{}", first.body);
    assert!(first.body["id"] == second.body["id"] && first.body["id"] == third.body["id"]);
    let (sales, payments, _, on_hand) = made().await;
    assert_eq!((sales, payments, on_hand), (1, 2, 9));
    assert_eq!((on(&p, "undeposited").await, on(&p, "desk_sales").await, on(&p, "tax").await), (1080, -1000, -80));
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_return_puts_back_what_is_whole_and_not_what_is_damaged(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let (balls, towel) = (item(&p, "Balls", 1000, 10).await, item(&p, "Towel", 500, 10).await);
    let pay = json!([{ "method": "check", "reference": "41", "amount_minor": 1620 }]);
    let lines = json!([{ "item_id": balls, "quantity": 1, "unit_minor": 1000 }, { "item_id": towel, "quantity": 1, "unit_minor": 500 }]);
    let sold = p.made("/v1/desk/sales", json!({ "club_id": p.club, "point_id": p.desk, "lines": lines, "payments": pay })).await;
    let line = |of: Uuid| sold["lines"].as_array().unwrap().iter().find(|l| l["item_id"] == json!(of)).unwrap()["id"].clone();
    let back = json!([{ "line_id": line(balls), "quantity": 1, "to_shelf": true }, { "line_id": line(towel), "quantity": 1, "to_shelf": false }]);
    let r = p.post(&format!("/v1/desk/sales/{}/returns", id(&sold)), json!({ "point_id": p.desk, "reason": "Torn", "lines": back, "payments": pay })).await;
    assert_eq!((r.status.as_u16(), &r.body["total_minor"]), (201, &json!(1620)), "{}", r.body);
    assert_eq!((p.scan("BC-Balls").await["item"]["on_hand"].clone(), p.scan("BC-Towel").await["item"]["on_hand"].clone()), (json!(10), json!(9)));
    balanced(&p).await;
}

/// What the desk is told Ada or Leo pays for one, and what a sale of it at that price answers.
async fn sells(p: &Place, to: Option<Uuid>, item: Uuid, unit: i64) -> common::Reply {
    let total = unit + (unit * 800 + 5_000) / 10_000;
    let sale = json!({ "club_id": p.club, "person_id": to, "lines": [{ "item_id": item, "quantity": 1, "unit_minor": unit }], "payments": [{ "method": "check", "reference": "41", "amount_minor": total }] });
    p.post("/v1/desk/sales", sale).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn members_pay_their_own_price(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let other: Uuid =
        p.one("INSERT INTO catalog.plan (id, name, billing_cadence, people_covered) VALUES (gen_random_uuid(), 'Swim', 'monthly', 1) RETURNING id").await;
    let shake = item(&p, "Shake", 1000, 20).await;
    let path = format!("/v1/stock/{shake}");
    let edit = async |price: i64, rates: Value| {
        let was = p.scan("BC-Shake").await["item"].clone();
        let mut terms = json!({ "club_id": p.club, "name": "Shake", "barcodes": ["BC-Shake"], "price_minor": price, "tax_rate": 800, "counted": true });
        if !rates.is_null() {
            terms["rates"] = rates;
        }
        p.if_match(was["version"].as_i64().unwrap() as i32, "PUT", &path, terms).await
    };
    let every = json!([{ "price_minor": 800 }, { "plan_id": p.plan, "price_minor": 700 }]);
    for wrong in [json!([{ "price_minor": 1000 }]), json!([{ "price_minor": -1 }]), json!([{ "price_minor": 800 }, { "price_minor": 700 }])] {
        assert_eq!(edit(1000, wrong).await.status, 422);
    }
    assert_eq!(edit(1000, json!([{ "plan_id": Uuid::now_v7(), "price_minor": 700 }])).await.status, 409, "no such membership");
    assert_eq!(edit(1000, every).await.status, 200);
    assert_eq!(p.scan("BC-Shake").await["item"]["rates"][1]["plan"], "Family");

    // Nobody named, and somebody without a membership, pay the usual price. So does Ada, who only pays for Leo's.
    let covers_leo = member(&p.app.pool, p.ada, &[p.leo], p.club, p.plan, "active").await;
    for to in [None, Some(p.ada)] {
        assert_eq!((sells(&p, to, shake, 700).await.status.as_u16(), sells(&p, to, shake, 1000).await.status.as_u16()), (409, 201));
    }
    let card = async |who: Uuid| p.staff.get(&format!("/v1/desk/people/{who}?club_id={}", p.club)).await.body["member_of"].clone();
    assert_eq!((card(p.ada).await, card(p.leo).await), (json!([]), json!([p.plan])));
    // Leo has the price of the plan, whoever pays. The usual price is refused, so nobody is charged too much unseen.
    let usual = sells(&p, Some(p.leo), shake, 1000).await;
    assert!(usual.status == 409 && usual.body["detail"].as_str().unwrap().contains("7.00"), "{}", usual.body);
    let sold = sells(&p, Some(p.leo), shake, 700).await;
    let line = &sold.body["lines"][0];
    assert_eq!(
        (sold.status.as_u16(), &line["unit_minor"], &line["list_minor"], &line["tax_minor"]),
        (201, &json!(700), &json!(1000), &json!(56)),
        "{}",
        sold.body
    );
    // A plan without a price of its own has the one for every member.
    let una = person(&p.app.pool, p.club, "Una", "1990-01-01").await;
    member(&p.app.pool, una, &[una], p.club, other, "active").await;
    assert_eq!((sells(&p, Some(una), shake, 700).await.status.as_u16(), sells(&p, Some(una), shake, 800).await.status.as_u16()), (409, 201));

    // What comes back is what was paid, also when the price has changed since.
    assert_eq!(edit(1000, json!([])).await.status, 200);
    assert_eq!((sells(&p, Some(p.leo), shake, 700).await.status.as_u16(), sells(&p, Some(p.leo), shake, 1000).await.status.as_u16()), (409, 201));
    let back = json!({ "reason": "Not opened", "lines": [{ "line_id": line["id"], "quantity": 1, "to_shelf": true }], "payments": [{ "method": "check", "reference": "41", "amount_minor": 756 }] });
    let back = p.post(&format!("/v1/desk/sales/{}/returns", id(&sold.body)), back).await;
    assert_eq!((back.status.as_u16(), &back.body["total_minor"]), (201, &json!(756)), "{}", back.body);

    // Left out, the prices stay, and then they have to be lower than the new usual one.
    assert_eq!(edit(1000, json!([{ "price_minor": 800 }])).await.status, 200);
    assert_eq!((edit(800, Value::Null).await.status.as_u16(), edit(900, Value::Null).await.status.as_u16()), (422, 200));
    assert_eq!(sells(&p, Some(p.leo), shake, 800).await.status, 201);
    // Not while the membership is frozen, nor after it has ended.
    sqlx::query("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on) VALUES (gen_random_uuid(), $1, '2020-02-01')")
        .bind(covers_leo)
        .execute(&p.app.pool)
        .await
        .unwrap();
    assert_eq!((sells(&p, Some(p.leo), shake, 800).await.status.as_u16(), card(p.leo).await), (409, json!([])));
    sqlx::query("UPDATE memberships.membership_freeze SET ends_on = '2020-03-01'").execute(&p.app.pool).await.unwrap();
    assert_eq!(sells(&p, Some(p.leo), shake, 800).await.status, 201);
    sqlx::query("UPDATE memberships.membership SET ends_on = '2020-04-01' WHERE id = $1").bind(covers_leo).execute(&p.app.pool).await.unwrap();
    assert_eq!(sells(&p, Some(p.leo), shake, 800).await.status, 409);
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_of_another_club_has_the_price_where_it_opens_the_door(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let shake = id(&p
        .made("/v1/stock", json!({ "club_id": p.club, "name": "Shake", "barcodes": ["BC-Shake"], "price_minor": 1000, "tax_rate": 800, "counted": true, "on_hand": 9, "rates": [{ "price_minor": 800 }] }))
        .await);
    member(&p.app.pool, p.ada, &[p.ada], p.other_club, p.plan, "active").await;
    assert_eq!((sells(&p, Some(p.ada), shake, 800).await.status.as_u16(), sells(&p, Some(p.ada), shake, 1000).await.status.as_u16()), (409, 201));
    sqlx::query(
        "INSERT INTO access.plan_access (id, plan_id, every_club, days, opens, closes) VALUES (gen_random_uuid(), $1, true, '{1,2,3,4,5,6,7}', 0, 1440)",
    )
    .bind(p.plan)
    .execute(&p.app.pool)
    .await
    .unwrap();
    assert_eq!(sells(&p, Some(p.ada), shake, 800).await.status, 201);
    // A club that gets the item for the first time starts at the same prices.
    p.made(
        &format!("/v1/stock/{shake}/movements"),
        json!({ "club_id": p.club, "kind": "transfer", "to_club_id": p.other_club, "quantity": 2, "reason": "They ran out" }),
    )
    .await;
    assert_eq!(p.one::<i64>("SELECT count(*) FROM desk.item_rate WHERE price_minor = 800").await, 2);
    // Whoever works at the desk sells at these prices and does not set them.
    let desk = Place { staff: with_person(&p.app, &["desk.use"]).await, ..p };
    let terms = json!({ "club_id": desk.club, "name": "Shake", "barcodes": [], "price_minor": 1000, "tax_rate": 800, "counted": true, "rates": [{ "price_minor": 1 }] });
    assert_eq!(desk.if_match(1, "PUT", &format!("/v1/stock/{shake}"), terms).await.status, 403);
}

async fn balanced(p: &Place) {
    assert_eq!(
        p.one::<i64>("SELECT count(*) FROM (SELECT txn_id FROM billing.ledger_entry GROUP BY txn_id, currency HAVING sum(amount_minor) <> 0) x").await,
        0
    );
}

async fn on(p: &Place, code: &str) -> i64 {
    sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE ledger_code = $1")
        .bind(code)
        .fetch_one(&p.app.pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_takes_no_money_at_the_desk_and_gives_none_back(pool: PgPool) {
    let p = place(pool).await;
    let key = p.by_key().await;
    let balls = item(&p, "Balls", 500, 10).await;
    let account = common::desk::account(&p.app.pool, p.ada, p.club).await;
    owe(&p.app.pool, account, 540).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await;
    let sale = |pay: &Value| json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [{ "item_id": balls, "quantity": 1, "unit_minor": 500 }], "payments": pay });
    let (cash, check) = (json!([{ "method": "cash", "amount_minor": 540 }]), json!([{ "method": "check", "amount_minor": 540, "reference": "41" }]));
    let halves = json!([{ "method": "cash", "amount_minor": 40 }, { "method": "check", "amount_minor": 500, "reference": "41" }]);
    for pay in [&cash, &check, &halves, &json!([{ "method": "on_account", "amount_minor": 540, "payer_id": p.ada }])] {
        assert_eq!(key.post("/v1/desk/sales", sale(pay)).await.status, 403, "{pay}");
    }
    let owed = json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "payments": cash });
    assert_eq!(key.post("/v1/desk/payments", owed.clone()).await.status, 403);
    let sold = p.made("/v1/desk/sales", sale(&cash)).await;
    let back = json!({ "point_id": p.desk, "reason": "Wrong size", "lines": [{ "line_id": sold["lines"][0]["id"], "quantity": 1, "to_shelf": true }], "payments": cash });
    let path = format!("/v1/desk/sales/{}/returns", id(&sold));
    assert_eq!(key.post(&path, back.clone()).await.status, 403);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM desk.sale").await, 1);
    assert_eq!(p.post(&path, back).await.status, 201);
    p.made("/v1/desk/payments", owed).await;
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sale_posts_to_the_ledger_and_comes_back_once(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let balls = item(&p, "Balls", 500, 10).await;
    assert_eq!(p.scan("BC-Balls").await["item"]["on_hand"], 10);
    let drawer = id(&p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await);
    // Two of them at 5.00, with 8 percent on top.
    let sale = |unit: i64, pay: Value| json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [{ "item_id": balls, "quantity": 2, "unit_minor": unit }], "payments": pay });
    let cash = |n: i64| json!([{ "method": "cash", "amount_minor": n }]);
    assert_eq!(p.post("/v1/desk/sales", sale(400, cash(864))).await.status, 409, "the price changed since");
    assert_eq!(p.post("/v1/desk/sales", sale(500, cash(1000))).await.status, 422);
    assert_eq!(p.post("/v1/desk/sales", sale(500, json!([{ "method": "gift_card", "amount_minor": 1080 }]))).await.status, 422, "not a way this club takes");
    assert_eq!(p.scan("BC-Balls").await["item"]["on_hand"], 10, "a refused sale leaves nothing behind");
    let offered = p.staff.get(&format!("/v1/desk/pay-methods?club_id={}", p.club)).await.body;
    let offered: Vec<&str> = offered.as_array().unwrap().iter().map(|m| m["code"].as_str().unwrap()).collect();
    assert_eq!(offered, ["cash", "on_account", "credit", "gift_card", "check", "wire"], "only what a desk can take");
    let choice = json!({ "club_id": p.club, "methods": ["cash", "card_terminal"] });
    assert_eq!(p.staff.send("PUT", "/v1/desk/pay-methods", Some(choice)).await.status, 422);
    let sold = p
        .made(
            "/v1/desk/sales",
            sale(500, json!([{ "method": "cash", "amount_minor": 80 }, { "method": "on_account", "amount_minor": 1000, "payer_id": p.ada }])),
        )
        .await;
    assert_eq!((on(&p, "undeposited").await, on(&p, "receivable").await, on(&p, "desk_sales").await, on(&p, "tax").await), (80, 1000, -1000, -80));
    assert_eq!(p.scan("BC-Balls").await["item"]["on_hand"], 8);
    // Leo is paid for by Ada, so Ada's account may be used, and Leo's own cannot stand in for a stranger's.
    let stranger = person(&p.app.pool, p.club, "Una", "1990-01-01").await;
    assert_eq!(p.post("/v1/desk/sales", sale(500, json!([{ "method": "on_account", "amount_minor": 1080, "payer_id": stranger }]))).await.status, 422);

    // Two returns of the same two, at once: only one goes through.
    let returns = format!("/v1/desk/sales/{}/returns", id(&sold));
    let back = || {
        p.post(&returns, json!({ "point_id": p.desk, "reason": "Wrong size", "lines": [{ "line_id": sold["lines"][0]["id"], "quantity": 2, "to_shelf": true }], "payments": [{ "method": "cash", "amount_minor": 80 }, { "method": "on_account", "amount_minor": 1000, "payer_id": p.ada }] }))
    };
    let mut codes: Vec<u16> = futures(vec![back(), back()]).await.iter().map(|r| r.status.as_u16()).collect();
    codes.sort_unstable();
    assert_eq!(codes, [201, 409]);
    let sales = p.staff.get("/v1/desk/sales").await.body;
    let returned = sales.as_array().unwrap().iter().find(|s| s["kind"] == "return").unwrap().clone();
    assert_eq!((&returned["returns_id"], &returned["returns_number"]), (&sold["id"], &sold["number"]), "it names the sale it returns");
    assert_eq!((on(&p, "undeposited").await, on(&p, "receivable").await, on(&p, "desk_sales").await), (0, 0, 0));
    assert_eq!(on(&p, "tax").await, 0, "the tax goes back with it, on the account that bills use");
    assert_eq!(p.scan("BC-Balls").await["item"]["on_hand"], 10);

    // Ten short: it needs a note, and the difference is posted.
    p.made("/v1/desk/sales", sale(500, cash(1080))).await;
    let path = format!("/v1/desk/drawers/{drawer}/count");
    let count = |n: i64, note: Value| p.post(&path, json!({ "counted_minor": n, "note": note }));
    let short = count(11_070, json!(null)).await;
    let why = short.body["detail"].as_str().unwrap();
    assert!(short.status == 422 && !why.contains(|c: char| c.is_ascii_digit()) && !why.contains("short"), "it says only that it does not agree: {why}");
    let counted = count(11_070, json!("A coin fell behind the counter")).await;
    assert_eq!((counted.status.as_u16(), &counted.body["expected_minor"]), (200, &json!(11_080)));
    assert_eq!(on(&p, "drawer_difference").await, 10);
    // The day to the cent: what was sold, its tax, and the coin that is missing are what lies in the drawer.
    assert_eq!((on(&p, "desk_sales").await, on(&p, "tax").await, on(&p, "undeposited").await), (-1000, -80, 1070));
    assert_eq!(p.post("/v1/desk/sales", sale(500, cash(1080))).await.status, 422, "a counted drawer takes no more cash");
    balanced(&p).await;
}

/// What was handed over is in the books as that, whatever account credit the payer has. Credit is used when somebody chooses it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whatever_is_handed_over_is_booked_as_that_and_no_credit_is_used(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let office = with_person(&p.app, &["billing.read", "billing.write", "billing.refund"]).await;
    let send = async |path: &str, body: Value| {
        let r = keyed(&office, path, None, body).await;
        assert!(r.status.is_success(), "{} {}", r.status, r.body);
        r.body
    };
    let account = common::desk::account(&p.app.pool, p.ada, p.club).await;
    send(&format!("/v1/billing/accounts/{account}/credit"), json!({ "amount_minor": 9_000, "reason": "Broken shower", "something_else": true })).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 0 })).await;
    p.staff.send("PUT", "/v1/desk/pay-methods", Some(json!({ "club_id": p.club, "methods": ["cash", "check", "wire"] }))).await;
    let racket = item(&p, "Racket", 5_500, 10).await;
    let today = harbor::billing::settings::today("America/New_York");
    for how in ["cash", "check", "wire"] {
        for way in SELLS {
            let before = (on(&p, "undeposited").await + on(&p, "bank").await, on(&p, "credit").await, on(&p, "receivable").await);
            let paid = |amount: i64| json!([{ "method": how, "amount_minor": amount, "reference": (how != "cash").then_some("1042") }]);
            let (taken, owed_less) = match way {
                "/v1/desk/sales" => {
                    let lines = json!([{ "item_id": racket, "quantity": 1, "unit_minor": 5_500 }]);
                    p.made(way, json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": lines, "payments": paid(5_940) })).await;
                    (5_940, 0)
                }
                "/v1/billing/gift-cards" => {
                    send(way, json!({ "account_id": account, "amount_minor": 5_500, "how": how, "reference": "1042" })).await;
                    (5_500, 0)
                }
                "/v1/payments" => {
                    send(way, json!({ "account_id": account, "amount_minor": 5_500, "how": how, "more_than_owed": true, "again": true })).await;
                    (5_500, 5_500)
                }
                "/v1/billing/deposits" => {
                    let deposit = json!({ "club_id": p.club, "kind": how, "amount_minor": 5_500, "received_on": today, "payment_ids": [] });
                    let made = send(way, deposit).await;
                    send(&format!("{way}/{}/match", id(&made)), json!({ "account_id": account })).await;
                    (5_500, 5_500)
                }
                _ => {
                    // Nothing is owed. Money that is not taken is in no book, and the credit stays.
                    let refused = p.post(way, json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "payments": paid(5_500) })).await;
                    assert_eq!(refused.status, 422, "{}", refused.body);
                    (0, 0)
                }
            };
            let after = (on(&p, "undeposited").await + on(&p, "bank").await, on(&p, "credit").await, on(&p, "receivable").await);
            assert_eq!(after, (before.0 + taken, before.1 - owed_less, before.2), "{way}, {how}");
        }
    }
    balanced(&p).await;
}

/// Where money that was handed over comes in.
const SELLS: [&str; 5] = ["/v1/billing/deposits", "/v1/billing/gift-cards", "/v1/desk/payments", "/v1/desk/sales", "/v1/payments"];

/// A new way to take money that is handed over has to be in the test above.
#[test]
fn no_way_to_take_money_by_hand_is_forgotten() {
    let api: Value = serde_json::from_str(include_str!("../../../web/openapi.json")).unwrap();
    let mut found: Vec<&str> = Vec::new();
    for (path, ways) in api["paths"].as_object().unwrap() {
        let of = &ways["post"]["requestBody"]["content"]["application/json"]["schema"]["$ref"];
        let Some(name) = of.as_str().and_then(|r| r.rsplit('/').next()) else { continue };
        let has = api["components"]["schemas"][name]["properties"].clone();
        let says = |field: &str| has[field]["description"].as_str().is_some_and(|d| d.contains("`cash`"));
        // What goes back is no money that comes in.
        if (says("how") || says("kind") || has["payments"]["items"]["$ref"].as_str().is_some_and(|r| r.ends_with("/PayWith"))) && !path.ends_with("/returns") {
            found.push(path);
        }
    }
    found.sort_unstable();
    assert_eq!(found, SELLS);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_toward_a_balance_is_a_payment_like_any_other(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let db = &p.app.pool;
    let account = common::desk::account(db, p.ada, p.club).await;
    owe(db, account, 1_500).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 0 })).await;
    let pays = |parts: Value| p.post("/v1/desk/payments", json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "payments": parts }));
    let cash = |n: i64| json!([{ "method": "cash", "amount_minor": n }]);
    assert_eq!(pays(cash(1_600)).await.status, 422, "more than is owed");
    let r = pays(json!([{ "method": "cash", "amount_minor": 500 }, { "method": "check", "amount_minor": 300, "reference": "1042" }])).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!((on(&p, "receivable").await, on(&p, "undeposited").await), (700, 800));
    let taken: Vec<(String, i64, String, Option<String>)> =
        sqlx::query_as("SELECT how, taken_minor, state, reference FROM billing.payment ORDER BY amount_minor").fetch_all(db).await.unwrap();
    assert_eq!(taken, [("check".into(), 300, "paid".into(), Some("1042".into())), ("cash".into(), 500, "paid".into(), None)]);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM desk.balance_payment").await, 2);
    let drawers = p.staff.get(&format!("/v1/desk/drawers?club_id={}", p.club)).await.body;
    assert_eq!((&drawers[0]["taken_minor"], &drawers[0]["expected_minor"]), (&json!(null), &json!(null)), "nothing is said before the count");
    let counted = p.post(&format!("/v1/desk/drawers/{}/count", id(&drawers[0])), json!({ "counted_minor": 500 })).await;
    assert_eq!((counted.status.as_u16(), &counted.body["taken_minor"], &counted.body["expected_minor"]), (200, &json!(500), &json!(500)));
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 0 })).await;

    // The rest, from two desks at once: only what is owed is taken.
    let mut codes: Vec<u16> = futures(vec![pays(cash(700)), pays(cash(700))]).await.iter().map(|r| r.status.as_u16()).collect();
    codes.sort_unstable();
    assert_eq!((codes, on(&p, "receivable").await), (vec![201, 422], 0));
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sale_on_account_is_a_payment_only_once_it_is_paid(pool: PgPool) {
    let p = place(pool).await;
    let (person, office) = (p.signed_in().await, with_person(&p.app, &["billing.read"]).await);
    let balls = item(&p, "Balls", 500, 10).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 0 })).await;
    let sale = json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [{ "item_id": balls, "quantity": 1, "unit_minor": 500 }],
        "payments": [{ "method": "on_account", "amount_minor": 540, "payer_id": p.ada }] });
    person.made("/v1/desk/sales", sale).await;
    let listed = async || office.get("/v1/payments/page").await.body;
    assert_eq!(listed().await["total"]["count"], 0, "it is owed, and nobody has paid");
    p.made("/v1/desk/payments", json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "payments": [{ "method": "cash", "amount_minor": 540 }] }))
        .await;
    let paid = listed().await;
    assert_eq!(paid["total"]["count"], 1);
    let row = &paid["rows"][0];
    assert_eq!((&row["how"], &row["standing"], &row["taken_minor"], &row["in_short"]), (&json!("cash"), &json!("paid"), &json!(540), &Value::Null));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_desks_that_see_the_same_debt_take_it_once(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let db = &p.app.pool;
    let account = common::desk::account(db, p.ada, p.club).await;
    owe(db, account, 9_000).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 0 })).await;
    let pays = |n: i64, owed: i64, again: bool| {
        let body = json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "payments": [{ "method": "cash", "amount_minor": n }], "owed_minor": owed, "again": again });
        p.post("/v1/desk/payments", body)
    };
    assert_eq!(pays(3_000, 9_000, false).await.status, 201);
    // The other screen still shows what was owed before.
    let late = pays(3_000, 9_000, true).await;
    let why = late.body["detail"].as_str().unwrap();
    assert!(late.status == 409 && why.contains("60.00 USD now") && why.contains("90.00 USD when"), "{why}");
    // The same sum once more has to be meant.
    let twice = pays(3_000, 6_000, false).await;
    assert_eq!((twice.status.as_u16(), &twice.body["field"]), (422, &json!("again")), "{}", twice.body);
    assert_eq!(on(&p, "receivable").await, 6_000);
    assert_eq!(pays(3_000, 6_000, true).await.status, 201);
    assert_eq!((on(&p, "receivable").await, p.one::<i64>("SELECT count(*) FROM billing.payment").await), (3_000, 2));
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn cash_given_back_leaves_the_drawer_and_the_rest_reaches_the_bank_once(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let db = &p.app.pool;
    let office = with_person(&p.app, &["billing.read", "billing.write", "billing.refund"]).await;
    let send = async |path: &str, body: Value| keyed(&office, path, None, body).await;
    let waits = async || office.get(&format!("/v1/billing/matching?club_id={}", p.club)).await.body;
    let account = common::desk::account(db, p.ada, p.club).await;
    owe(db, account, 5_000).await;
    let open = async || id(&p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 10_000 })).await);
    let count = async |drawer: Uuid, n: i64| p.post(&format!("/v1/desk/drawers/{drawer}/count"), json!({ "counted_minor": n })).await;
    let first = open().await;
    let cash = json!([{ "method": "cash", "amount_minor": 5_000 }]);
    p.made("/v1/desk/payments", json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "payments": cash })).await;
    assert_eq!(waits().await["by_hand"], json!([]), "it lies in a drawer that is still open");
    assert_eq!(count(first, 15_000).await.status, 200);
    let bag = waits().await["desk"].clone();
    assert_eq!((bag.as_array().unwrap().len(), &bag[0]["amount_minor"], &bag[0]["id"]), (1, &json!(5_000), &json!(first)));

    // Given back from the billing screen: out of an open drawer, or not at all.
    let payment: Uuid = p.one("SELECT id FROM billing.payment").await;
    let refund = format!("/v1/payments/{payment}/refunds");
    let back = json!({ "amount_minor": 2_000, "reason": "Paid too much" });
    let r = send(&refund, back.clone()).await;
    assert_eq!((r.status.as_u16(), r.body["detail"].as_str().unwrap().contains("Open that drawer first")), (409, true), "{}", r.body);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM billing.refund").await, 0);
    let second = open().await;
    let r = send(&refund, back).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(on(&p, "undeposited").await, 3_000);
    let counted = count(second, 8_000).await;
    assert_eq!((counted.status.as_u16(), &counted.body["expected_minor"]), (200, &json!(8_000)), "the drawer adds up without a note");

    // The office reads beside each drawer whether its cash is in the bank. The desk reads its own drawers without that.
    let banked = async |who: &Client| {
        let all = who.get(&format!("/v1/desk/drawers?club_id={}", p.club)).await.body;
        all.as_array().unwrap().iter().map(|d| (d["banked"].clone(), d["banked_on"].clone())).collect::<Vec<_>>()
    };
    let nothing = vec![(Value::Null, Value::Null); 2];
    assert_eq!((banked(&office).await, banked(&p.staff).await), (vec![(json!(false), Value::Null); 2], nothing.clone()));

    // One deposit takes both drawers, and two people recording it at once make one.
    let today = harbor::billing::settings::today("America/New_York");
    let deposit = json!({ "club_id": p.club, "kind": "cash", "amount_minor": 3_000, "received_on": today, "payment_ids": [], "desk_ids": [first, second] });
    let (a, b) = tokio::join!(send("/v1/billing/deposits", deposit.clone()), send("/v1/billing/deposits", deposit));
    let mut codes = [a.status.as_u16(), b.status.as_u16()];
    codes.sort_unstable();
    assert_eq!(codes, [201, 409], "{} {}", a.body, b.body);
    assert_eq!((on(&p, "undeposited").await, on(&p, "bank").await, waits().await["desk"].clone()), (0, 3_000, json!([])));
    assert_eq!(p.one::<i64>("SELECT count(*) FROM billing.deposit_payment").await, 1);
    assert_eq!((banked(&office).await, banked(&p.staff).await), (vec![(json!(true), json!(today)); 2], nothing));
    let alone = json!({ "club_id": p.club, "kind": "cash", "amount_minor": 5_000, "received_on": today, "payment_ids": [payment] });
    assert_eq!(send("/v1/billing/deposits", alone).await.status, 409, "it went with its drawer");
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_check_goes_to_the_bank_or_back_and_never_both(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let balls = item(&p, "Balls", 500, 10).await;
    let office = with_person(&p.app, &["billing.read", "billing.write"]).await;
    let send = async |body: Value| keyed(&office, "/v1/billing/deposits", None, body).await;
    let waits = async || office.get(&format!("/v1/billing/matching?club_id={}", p.club)).await.body["desk"].clone();
    let sell = async |number: &str| {
        let paid = json!([{ "method": "check", "amount_minor": 1_080, "reference": number }]);
        p.made(
            "/v1/desk/sales",
            json!({ "club_id": p.club, "point_id": p.desk, "lines": [{ "item_id": balls, "quantity": 2, "unit_minor": 500 }], "payments": paid }),
        )
        .await
    };
    let back = async |sold: &Value, quantity: i64, minor: i64| {
        let paid = json!([{ "method": "check", "amount_minor": minor, "reference": "Back" }]);
        let lines = json!([{ "line_id": sold["lines"][0]["id"], "quantity": quantity, "to_shelf": true }]);
        p.post(&format!("/v1/desk/sales/{}/returns", id(sold)), json!({ "point_id": p.desk, "reason": "Wrong size", "lines": lines, "payments": paid })).await
    };
    // The very check goes back, so there is nothing to bring to the bank.
    let first = sell("1042").await;
    assert_eq!(waits().await[0]["reference"], "1042");
    assert_eq!(back(&first, 2, 1_080).await.status, 201);
    assert_eq!((waits().await, on(&p, "undeposited").await, on(&p, "bank").await), (json!([]), 0, 0));
    // Half of one is a new check from the club, and theirs still goes to the bank.
    let second = sell("1043").await;
    assert_eq!(back(&second, 1, 540).await.status, 201);
    assert_eq!((on(&p, "undeposited").await, on(&p, "bank").await), (1_080, -540));
    let today = harbor::billing::settings::today("America/New_York");
    let deposit =
        json!({ "club_id": p.club, "kind": "check", "amount_minor": 1_080, "received_on": today, "payment_ids": [], "desk_ids": [waits().await[0]["id"]] });
    assert_eq!(send(deposit.clone()).await.status, 201);
    assert_eq!(send(deposit).await.status, 409);
    assert_eq!(back(&second, 1, 540).await.status, 201);
    assert_eq!((waits().await, on(&p, "undeposited").await, on(&p, "bank").await), (json!([]), 0, 0));
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_taken_while_a_card_charge_has_no_answer(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let db = &p.app.pool;
    let account = common::desk::account(db, p.ada, p.club).await;
    owe(db, account, 1_500).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 0 })).await;
    sqlx::query("INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, currency, state, cause, actor) VALUES (gen_random_uuid(), $1, $2, 'card', 1500, 'USD', 'sent', 'staff', '{}')")
        .bind(p.club)
        .bind(account)
        .execute(db)
        .await
        .unwrap();
    let pays = || {
        p.post(
            "/v1/desk/payments",
            json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "payments": [{ "method": "cash", "amount_minor": 1500 }] }),
        )
    };
    for state in ["sent", "unknown", "pending"] {
        sqlx::query("UPDATE billing.payment SET state = $1").bind(state).execute(db).await.unwrap();
        let r = pays().await;
        assert!(r.status == 409 && r.body["detail"].as_str().unwrap().contains("still on its way"), "{state}: {}", r.body);
    }
    assert_eq!((on(&p, "receivable").await, p.one::<i64>("SELECT count(*) FROM desk.sale").await), (1_500, 0));
    sqlx::query("UPDATE billing.payment SET state = 'declined'").execute(db).await.unwrap();
    assert_eq!(pays().await.status, 201);
    assert_eq!(on(&p, "receivable").await, 0);
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_repeated_sale_is_one_sale(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let water = item(&p, "Water", 200, 5).await;
    let mut till = Client::new(&p.app);
    till.headers.clone_from(&p.staff.headers);
    let till = till.with("idempotency-key", "receipt 1");
    let body = json!({ "club_id": p.club, "lines": [{ "item_id": water, "quantity": 1, "unit_minor": 200 }], "payments": [{ "method": "check", "amount_minor": 216, "reference": "1042" }] });
    let all = futures((0..6).map(|_| till.send("POST", "/v1/desk/sales", Some(body.clone()))).collect()).await;
    assert!(all.iter().all(|r| r.status == 201 && r.body["id"] == all[0].body["id"]), "{:?}", all.iter().map(|r| (r.status, &r.body)).collect::<Vec<_>>());
    assert_eq!((p.one::<i64>("SELECT count(*) FROM desk.sale").await, p.one::<i32>("SELECT on_hand FROM desk.item_club").await), (1, 4));
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn asking_how_a_sale_ended_makes_none(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let other = p.signed_in().await;
    let water = item(&p, "Water", 200, 50).await;
    let by = |who: &Place, key: &str| {
        let mut c = Client::new(&p.app);
        c.headers.clone_from(&who.staff.headers);
        c.with("idempotency-key", key)
    };
    let me = id(&p.staff.get("/v1/session").await.body);
    let sale = json!({ "club_id": p.club, "person_id": p.ada, "lines": [{ "item_id": water, "quantity": 1, "unit_minor": 200 }], "payments": [{ "method": "on_account", "amount_minor": 216, "payer_id": p.ada }] });
    let asked = json!({ "club_id": p.club, "sent_by": me });
    let sell = async |key: &str| by(&p, key).send("POST", "/v1/desk/sales", Some(sale.clone())).await;
    let ask = async |key: &str| by(&p, key).send("POST", "/v1/desk/sales/ended", Some(asked.clone())).await;

    let made = sell("one").await;
    assert_eq!(made.status, 201, "{}", made.body);
    for _ in 0..2 {
        let end = ask("one").await;
        assert_eq!((end.status.as_u16(), &end.body["sale"]["id"]), (200, &made.body["id"]), "{}", end.body);
    }
    // One that never came is not made by asking, and not when it comes after that.
    assert_eq!(ask("two").await.body, json!({ "sale": null }));
    let late = sell("two").await;
    assert_eq!((late.status.as_u16(), &late.body["type"]), (422, &json!("key_reused")));
    assert_eq!(ask("two").await.body, json!({ "sale": null }));
    assert_eq!((p.one::<i64>("SELECT count(*) FROM desk.sale").await, on(&p, "receivable").await), (1, 216));

    // Nobody else hears of it, and their question uses nothing up.
    assert_eq!(by(&other, "one").send("POST", "/v1/desk/sales/ended", Some(asked.clone())).await.status, 409);
    let elsewhere = json!({ "club_id": p.other_club, "sent_by": me });
    assert_eq!(by(&p, "one").send("POST", "/v1/desk/sales/ended", Some(elsewhere)).await.status, 404);
    assert_eq!(ask("one").await.body["sale"]["id"], made.body["id"]);

    // Sent and asked about at the same moment, both hear the same.
    let mut sold = 1;
    for round in 0..12 {
        let key = format!("race {round}");
        let (path, body) = if round % 2 == 0 {
            (["/v1/desk/sales", "/v1/desk/sales/ended"], [&sale, &asked])
        } else {
            (["/v1/desk/sales/ended", "/v1/desk/sales"], [&asked, &sale])
        };
        let both = futures(
            (0..2)
                .map(|n| {
                    let (key, path, body) = (key.clone(), path[n], body[n].clone());
                    let c = by(&p, &key);
                    async move { c.send("POST", path, Some(body)).await }
                })
                .collect(),
        )
        .await;
        let (sent, end) = if round % 2 == 0 { (&both[0], &both[1]) } else { (&both[1], &both[0]) };
        assert_eq!(end.status, 200, "{}", end.body);
        if sent.status == 201 {
            assert_eq!(end.body["sale"]["id"], sent.body["id"]);
            sold += 1;
        } else {
            assert_eq!((sent.status.as_u16(), &end.body["sale"]), (422, &Value::Null), "{}", sent.body);
        }
    }
    assert_eq!((p.one::<i64>("SELECT count(*) FROM desk.sale").await, on(&p, "receivable").await), (sold, sold * 216));
    balanced(&p).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_count_is_always_the_sum_of_its_movements(pool: PgPool) {
    let p = place(pool).await;
    let towel = item(&p, "Towel", 900, 20).await;
    let path = format!("/v1/stock/{towel}/movements");
    let go = |kind: &str, n: i32, more: Value| {
        let mut body = json!({ "club_id": p.club, "kind": kind, "quantity": n });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        p.post(&path, body)
    };
    assert_eq!(go("write_off", 2, json!({})).await.status, 422);
    assert_eq!(go("write_off", 2, json!({ "reason": "Torn" })).await.body["on_hand"], 18);
    assert_eq!(go("transfer", 30, json!({ "to_club_id": p.other_club })).await.status, 422);
    let moves: Vec<_> = (0..5).map(|_| go("transfer", 3, json!({ "to_club_id": p.other_club }))).collect();
    assert!(futures(moves).await.iter().all(|r| r.status == 201));
    assert_eq!(go("recount", 7, json!({})).await.body["on_hand"], 7);
    let wrong: i64 = p
        .one("SELECT count(*) FROM desk.item_club c WHERE on_hand <> (SELECT coalesce(sum(quantity), 0) FROM desk.stock_movement m WHERE m.item_id = c.item_id AND m.club_id = c.club_id)")
        .await;
    assert_eq!((wrong, p.one::<i64>("SELECT sum(on_hand)::bigint FROM desk.item_club").await), (0, 22));
    assert!(sqlx::query("UPDATE desk.stock_movement SET quantity = 1").execute(&p.app.pool).await.is_err());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_desk_is_told_what_to_do(pool: PgPool) {
    let p = place(pool).await;
    no_photo(&p.app.pool, p.leo).await;
    member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    sqlx::query("UPDATE people.person SET birth_date = (now() AT TIME ZONE 'America/New_York')::date - interval '9 years' WHERE id = $1")
        .bind(p.leo)
        .execute(&p.app.pool)
        .await
        .unwrap();
    let note =
        p.made(&format!("/v1/people/{}/notes", p.leo), json!({ "body": "Left a racket here", "at_desk": true, "club_id": p.club, "club_only": true })).await;
    let read = async || p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.leo, p.club)).await.body;
    let codes = |card: &Value| card["todos"].as_array().unwrap().iter().map(|t| t["code"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let card = read().await;
    assert_eq!(codes(&card), ["note", "birthday"]);
    assert!(card["todos"][1]["text"].as_str().unwrap().contains("turns 9"));
    assert_eq!(card["payers"][1]["name"], "Ada Moss");
    assert_eq!(p.post(&format!("/v1/desk/notes/{}/done", id(&note)), json!({})).await.status, 204);
    assert_eq!(codes(&read().await), ["birthday"]);
    let photo = common::phone_picture();
    let put = async |who: &common::Client, bytes: Vec<u8>| {
        let mut r = axum::http::Request::builder().method("PUT").uri(format!("/v1/people/{}/photo", p.leo));
        for (n, v) in &who.headers {
            r = r.header(n, v);
        }
        tower::ServiceExt::oneshot(harbor::app::router(p.app.clone()), r.body(axum::body::Body::from(bytes)).unwrap()).await.unwrap().status().as_u16()
    };
    assert_eq!(put(&p.staff, b"<svg onload=alert(1)>".to_vec()).await, 422);
    assert_eq!(put(&p.staff, [0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3].to_vec()).await, 422);
    // Whoever sends it, a person or another system, only what the picture shows is kept.
    let other = common::with_key(&p.app, &["desk.use"]).await;
    for who in [&p.staff, &other] {
        assert_eq!(put(who, photo.clone()).await, 204);
        let kept = p.staff.get(&format!("/v1/people/{}/photo", p.leo)).await.bytes;
        assert_eq!((common::holds(&photo, common::TAKEN_WITH), common::holds(&kept, common::TAKEN_WITH), common::holds(&kept, b"Exif")), (true, false, false));
        assert!(kept.starts_with(&[0xFF, 0xD8, 0xFF]));
    }
    // The desk says when it was added, by the clock of the club.
    let today: NaiveDate =
        sqlx::query_scalar("SELECT (now() AT TIME ZONE time_zone)::date FROM platform.club WHERE id = $1").bind(p.club).fetch_one(&p.app.pool).await.unwrap();
    assert_eq!((card["photo_from"].is_null(), &read().await["photo_from"]), (true, &json!(today)));
}

/// A photo is written again before it is kept, in one place. A second way in would have to do the same.
#[test]
fn a_photo_of_a_person_comes_in_by_one_way_only() {
    fn files(at: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { files(&path, found) } else { found.push(path) }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut all = Vec::new();
    files(&src, &mut all);
    let writes = |words: &[&str]| {
        let text = |p: &std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default();
        let mut found: Vec<String> =
            all.iter().filter(|p| words.iter().any(|w| text(p).contains(w))).map(|p| p.strip_prefix(&src).unwrap().display().to_string()).collect();
        found.sort();
        found
    };
    // The demo's own are drawn.
    assert_eq!(writes(&["INTO people.person_photo", "UPDATE people.person_photo"]), ["demo_faces.rs", "desk.rs"]);
    assert_eq!(writes(&["SET photo_key"]), ["schedule/instructors.rs"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_refused_by_a_clock_that_is_not_certain(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    harbor::db::migrate(db).await.unwrap();
    let m = member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let rule = json!({ "club_id": p.club, "owes_limit_minor": 0, "code_seconds": 30, "allow_list_hours": 24, "guest_passes_month": 2, "version": 0 });
    assert_eq!(p.staff.send("PUT", "/v1/access/rules", Some(rule)).await.status, 200);
    let a = account(db, p.ada, p.club).await;
    bill(db, a, 12_900, -30).await;
    let read = async || p.staff.get(&format!("/v1/desk/people/{}?club_id={}", p.ada, p.club)).await.body;
    let told = |card: &Value| card["todos"].as_array().unwrap().iter().any(|t| t["code"] == "clock");
    let card = read().await;
    assert_eq!((card["decision"]["reason"].as_str(), told(&card)), (Some("owes"), false), "{card}");

    let shift =
        "UPDATE platform.zone SET offsets = ARRAY(SELECT o + 3600 FROM unnest(offsets) WITH ORDINALITY x(o, n) ORDER BY n) WHERE name = 'America/New_York'";
    sqlx::query(shift).execute(db).await.unwrap();
    let card = read().await;
    assert_eq!((card["decision"]["reason"].as_str(), told(&card)), (Some("ok"), true), "{card}");
    assert!(card["todos"].as_array().unwrap().iter().any(|t| t["code"] == "owes"), "what they owe is still said: {card}");
    // A membership that ended long ago is over by any clock.
    sqlx::query("UPDATE memberships.membership SET ends_on = current_date - 10 WHERE id = $1").bind(m).execute(db).await.unwrap();
    assert_eq!(read().await["decision"]["reason"], "ended");

    // An update brings the rules together again.
    sqlx::query("UPDATE memberships.membership SET ends_on = NULL WHERE id = $1").bind(m).execute(db).await.unwrap();
    harbor::db::migrate(db).await.unwrap();
    let card = read().await;
    assert_eq!((card["decision"]["reason"].as_str(), told(&card)), (Some("owes"), false));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_said_about_what_is_not_there(pool: PgPool) {
    let p = place(pool).await;
    let none = Uuid::now_v7();
    // A list of what belongs to something is not empty when that something is not there.
    for path in [
        format!("/v1/desk/people/{}?club_id={none}", p.ada),
        format!("/v1/desk/people/{none}?club_id={}", p.club),
        format!("/v1/desk/find?club_id={none}&text=ada"),
        format!("/v1/desk/floor?club_id={none}"),
        format!("/v1/desk/entries?club_id={none}"),
        format!("/v1/desk/guests?club_id={none}"),
        format!("/v1/desk/plans?club_id={none}"),
        format!("/v1/desk/sales?club_id={none}"),
        format!("/v1/desk/sales/{none}"),
        format!("/v1/desk/drawers?club_id={none}"),
        format!("/v1/desk/pay-methods?club_id={none}"),
        format!("/v1/stock?club_id={none}"),
        format!("/v1/stock/{none}/movements?club_id={}", p.club),
        format!("/v1/access/rules?club_id={none}"),
        format!("/v1/document-rules?club_id={none}"),
        format!("/v1/documents/unsigned?club_id={none}"),
        format!("/v1/document-templates/{none}"),
        format!("/v1/document-templates/{none}/publish"),
        format!("/v1/message-rules?club_id={none}"),
        format!("/v1/people/{none}/cards"),
        format!("/v1/people/{none}/entry-code"),
        format!("/v1/webhooks/{none}"),
        format!("/v1/webhooks/{none}/deliveries"),
        format!("/v1/webhook-deliveries/{none}"),
    ] {
        let r = p.staff.get(&path).await;
        assert_eq!(r.status, 404, "{path}: {}", r.body);
    }
    // An item of one club has no movements to show at the other.
    let made = p
        .made("/v1/stock", json!({ "club_id": p.club, "name": "Lock", "barcodes": [], "price_minor": 900, "tax_rate": 0, "counted": true, "on_hand": 3 }))
        .await;
    let moved = async |club: Uuid| p.staff.get(&format!("/v1/stock/{}/movements?club_id={club}", id(&made))).await.status;
    assert_eq!((moved(p.club).await, moved(p.other_club).await), (axum::http::StatusCode::OK, axum::http::StatusCode::NOT_FOUND));
}

/// A key counts, writes down what came and reads. Everything somebody at the desk answers for is left to them.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_counts_the_stock_and_neither_sells_nor_lets_anybody_in(pool: PgPool) {
    let p = place(pool).await;
    let club = p.club;
    let item = json!({ "club_id": club, "name": "Balls", "barcodes": ["777"], "price_minor": 500, "tax_rate": 0, "counted": true, "on_hand": 4 });
    let balls = id(&p.made("/v1/stock", item.clone()).await);
    let key = common::with_key(&p.app, ALLOWED).await;
    let asks = async |path: &str, body: Value| {
        let again = Client { app: p.app.clone(), headers: key.headers.clone() }.with("idempotency-key", &Uuid::now_v7().to_string());
        again.send("POST", path, Some(body)).await
    };
    let moves = format!("/v1/stock/{balls}/movements");
    let came = asks(&moves, json!({ "club_id": club, "kind": "delivery", "quantity": 6 })).await;
    assert_eq!((came.status.as_u16(), &came.body["on_hand"]), (201, &json!(10)), "{}", came.body);
    let counted = asks(&moves, json!({ "club_id": club, "kind": "recount", "quantity": 9 })).await;
    assert_eq!((counted.status.as_u16(), &counted.body["on_hand"]), (201, &json!(9)), "{}", counted.body);
    let pass = json!({ "club_id": club, "host_person_id": p.ada, "name": "Ben Ortiz" });
    assert_eq!(asks("/v1/desk/guests", pass).await.status, 201);
    for path in ["/v1/desk/entries", "/v1/desk/sales", "/v1/stock"] {
        assert_eq!(key.get(&format!("{path}?club_id={club}")).await.status, 200, "{path}");
    }

    let rows = async || -> (i64, i64, i64, i64) {
        sqlx::query_as("SELECT (SELECT count(*) FROM access.entry), (SELECT count(*) FROM desk.sale), (SELECT count(*) FROM desk.drawer), (SELECT count(*) FROM desk.stock_movement)")
            .fetch_one(&p.app.pool)
            .await
            .unwrap()
    };
    let before = rows().await;
    let line = json!([{ "item_id": balls, "quantity": 1, "unit_minor": 500 }]);
    for (path, body) in [
        (moves.as_str(), json!({ "club_id": club, "kind": "write_off", "quantity": 1, "reason": "Broken" })),
        ("/v1/desk/scan", json!({ "club_id": club, "point_id": p.desk, "text": "777" })),
        ("/v1/desk/entries", json!({ "club_id": club, "person_id": p.ada, "let_in": true, "note": "Trial" })),
        ("/v1/desk/sales", json!({ "club_id": club, "point_id": p.desk, "lines": line, "payments": [{ "method": "check", "amount_minor": 500 }] })),
        ("/v1/desk/payments", json!({ "club_id": club, "person_id": p.ada, "payments": [{ "method": "check", "amount_minor": 500 }] })),
        ("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 1_000 })),
        ("/v1/desk/guests", json!({ "club_id": club, "name": "Ben Ortiz", "extra_reason": "Trial" })),
        ("/v1/stock", item),
    ] {
        let r = asks(path, body).await;
        assert_eq!((r.status.as_u16(), &r.body["detail"]), (403, &json!("Only a person who signed in can do this. A key cannot.")), "{path}");
    }
    let code = key.get(&format!("/v1/people/{}/entry-code", p.ada)).await;
    assert_eq!(code.status, 403, "it opens the door as that member");
    assert_eq!(rows().await, before);
}

/// What the desk says of somebody at the club: the reason, and whether they are asked for a photo.
async fn asked(p: &Place, who: Uuid) -> (String, bool) {
    let card = p.staff.get(&format!("/v1/desk/people/{who}?club_id={}", p.club)).await.body;
    (card["decision"]["reason"].as_str().unwrap().into(), card["photo_declined"].as_bool().unwrap())
}

async fn checks_in(p: &Place, who: Uuid, photo: Value) -> common::Reply {
    p.post("/v1/desk/entries", json!({ "club_id": p.club, "person_id": who, "let_in": true, "photo": photo })).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn somebody_without_a_photo_is_asked_for_one_and_may_skip_it(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    p.made(&format!("/v1/people/{}/cards", p.ada), json!({ "value": "TW0001" })).await;
    member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    no_photo(db, p.ada).await;

    let first = p.scan("TW0001").await;
    assert_eq!((&first["card"]["decision"]["reason"], &first["card"]["decision"]["plan"]), (&json!("photo"), &json!("Family")));
    assert_eq!((&first["entry"]["let_in"], &first["entry"]["reason"]), (&json!(false), &json!("photo")));
    let floor = p.staff.get(&format!("/v1/desk/floor?club_id={}", p.club)).await.body;
    assert_eq!((&floor["waiting"][0]["reason"], &floor["in_today"]), (&json!("photo"), &json!(0)));
    let found = p.staff.get(&format!("/v1/desk/find?club_id={}&text=ada", p.club)).await.body;
    assert_eq!((&found["people"][0]["allowed"], &found["people"][0]["reason"]), (&json!(false), &json!("photo")));

    // Without a word about the photo nobody is checked in. It takes no manager and no reason to skip it.
    assert_eq!(checks_in(&p, p.ada, Value::Null).await.status, 422);
    let desk = with_person(&p.app, &["desk.use"]).await;
    let skipped = keyed(&desk, "/v1/desk/entries", None, json!({ "club_id": p.club, "person_id": p.ada, "let_in": true, "photo": "skipped" })).await;
    assert_eq!((skipped.status.as_u16(), &skipped.body["overruled"], &skipped.body["reason"]), (201, &json!(false), &json!("ok")), "{}", skipped.body);
    assert_eq!(asked(&p, p.ada).await, ("ok".into(), false));
    entries_at(db, "happened_at - interval '2 minutes'").await;
    assert_eq!(p.scan("TW0001").await["entry"]["let_in"], true, "the same day nobody asks again");
    // On another day, and when the visit was taken back, they are asked again.
    entries_at(db, "happened_at - interval '1 day'").await;
    assert_eq!(asked(&p, p.ada).await.0, "photo");
    let again = checks_in(&p, p.ada, json!("skipped")).await.body;
    assert_eq!(p.post(&format!("/v1/desk/entries/{}/undo", id(&again)), json!({})).await.status, 200);
    assert_eq!(asked(&p, p.ada).await.0, "photo");

    // What has to be settled comes first.
    let block = json!({ "scope": ["enter"], "reason": "House rules" });
    assert_eq!(p.staff.send("POST", &format!("/v1/people/{}/blocks", p.ada), Some(block)).await.status, 201);
    assert_eq!(asked(&p, p.ada).await.0, "blocked");
    assert_eq!(checks_in(&p, p.ada, json!("skipped")).await.status, 409, "skipping a photo opens nothing else");
    sqlx::query("DELETE FROM people.block").execute(db).await.unwrap();
    has_photo(db, p.ada).await;
    assert_eq!(asked(&p, p.ada).await.0, "ok");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_photo_by_choice_is_said_once_and_can_be_taken_back(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    for who in [p.ada, p.leo] {
        no_photo(db, who).await;
    }
    let of = |who: Uuid| format!("/v1/people/{who}/photo/choice");
    assert_eq!(p.staff.get(&of(p.ada)).await.body, json!({ "photo": null, "declined": false, "by_parent": false, "said_at": null, "said_to": null }));

    let entry = checks_in(&p, p.ada, json!("declined")).await;
    assert_eq!((entry.status.as_u16(), &entry.body["let_in"]), (201, &json!(true)), "{}", entry.body);
    let lines = async || p.one::<String>("SELECT coalesce(string_agg(action, ' ' ORDER BY id), '') FROM platform.audit_log WHERE action LIKE 'photo.%'").await;
    assert_eq!(lines().await, "photo.declined");
    let said = p.staff.get(&of(p.ada)).await.body;
    assert_eq!((&said["declined"], &said["by_parent"], said["said_to"].is_string()), (&json!(true), &json!(false), true));
    // Taking back the visit is not taking back the choice.
    assert_eq!(p.post(&format!("/v1/desk/entries/{}/undo", id(&entry.body)), json!({})).await.status, 200);
    assert_eq!(asked(&p, p.ada).await, ("ok".into(), true));
    checks_in(&p, p.ada, json!("declined")).await;
    assert_eq!(lines().await, "photo.declined", "said twice is written down once");

    // It needs no photo to put it right, and a key speaks for nobody.
    let key = p.by_key().await;
    assert_eq!(
        keyed(&key.staff, "/v1/desk/entries", None, json!({ "club_id": p.club, "person_id": p.leo, "let_in": true, "photo": "declined" })).await.status,
        403
    );
    assert_eq!(key.staff.send("PUT", &of(p.ada), Some(json!({ "declined": false }))).await.status, 403);
    assert_eq!(p.staff.send("PUT", &of(p.ada), Some(json!({ "declined": false }))).await.body["declined"], false);
    assert_eq!(lines().await, "photo.declined photo.asked_again");
    entries_at(db, "happened_at - interval '1 day'").await;
    assert_eq!(asked(&p, p.ada).await, ("photo".into(), false));

    // The parent decides for a child, and staff see the birth date to ask for.
    assert_eq!(checks_in(&p, p.leo, json!("declined")).await.status, 201);
    let card = async |by: &Client| by.get(&format!("/v1/desk/people/{}?club_id={}", p.leo, p.club)).await.body;
    let sees = card(&p.staff).await;
    assert_eq!((&sees["child"], &sees["photo_declined"], sees["born"].is_string()), (&json!(true), &json!(true), true));
    let desk = with_person(&p.app, &["desk.use"]).await;
    assert_eq!(card(&desk).await["born"], Value::Null, "not for whoever may not see it on their page");
    assert_eq!(p.staff.get(&of(p.leo)).await.body["by_parent"], true);
    // At 18 they are asked themselves.
    sqlx::query("UPDATE people.person SET birth_date = current_date - interval '18 years 2 days' WHERE id = $1").bind(p.leo).execute(db).await.unwrap();
    entries_at(db, "happened_at - interval '1 day'").await;
    assert_eq!(asked(&p, p.leo).await, ("photo".into(), false));
    checks_in(&p, p.leo, json!("declined")).await;
    assert_eq!(p.staff.get(&of(p.leo)).await.body["by_parent"], false);

    // Whoever has a photo has nothing to say no to here, and a photo that is added ends the choice.
    has_photo(db, p.ada).await;
    assert_eq!(p.staff.send("PUT", &of(p.ada), Some(json!({ "declined": true }))).await.status, 409);
    let mut r = axum::http::Request::builder().method("PUT").uri(format!("/v1/people/{}/photo", p.leo));
    for (n, v) in &p.staff.headers {
        r = r.header(n, v);
    }
    let put = tower::ServiceExt::oneshot(harbor::app::router(p.app.clone()), r.body(axum::body::Body::from(common::phone_picture())).unwrap()).await.unwrap();
    assert_eq!((put.status().as_u16(), p.one::<i64>("SELECT count(*) FROM people.photo_refusal").await), (204, 0));
}
