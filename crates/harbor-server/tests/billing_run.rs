//! The promises made about billing runs in docs/spec/10-billing.md.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use axum::http::StatusCode;
use billing_help::{World, club, membership, month, on, send, world};
use common::{app, with_key, with_person};
use harbor::billing::{debts, payments, runs, stops};
use serde_json::json;
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

/// Everyone the run could meet: fine, declined, lost on the way there, lost on the way back, short, nothing on file.
const EVERYONE: &[&str] = &["good", "declined", "lost", "timeout", "wrong", ""];
const PRICE: i64 = 12_900;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn killed_at_any_step_a_run_bills_and_charges_everyone_once(pool: PgPool) {
    let app = app(pool);
    let mut steps = 0;
    for n in 1.. {
        let w = club(app.clone(), &format!("k{n}x"), EVERYONE).await;
        let run = w.started().await;
        // Killed once more while it picks up the pieces, and then left to finish.
        let mut said = Vec::new();
        for after in [n, 1 + n % 7, usize::MAX] {
            let went = stops::run(after, runs::bill(&crate::common::program(&app).await, run, None)).await;
            said.push(went.map(|went| went.map_err(|e| format!("{e:?}"))));
            if said.last().unwrap().is_some() {
                break;
            }
            w.nobody_at_a_run().await;
        }
        let finished = said[0].is_some();
        steps += usize::from(!finished);
        // A try that gave up says so on the run, and the regular work would go on with it later. Here nothing is in the way of any try.
        assert_eq!(said.last().unwrap(), &Some(Ok(true)), "stop {n}: what each try answered: {said:?}");
        let failure = w.text("SELECT concat_ws(': ', state, failure) FROM billing.run WHERE club_id = $1 AND failure IS NOT NULL").await;
        assert!(failure.is_empty(), "stop {n}: a try gave up, {failure:?}: {said:?}");
        payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
        // A charge that was saved just before the end leaves only now, and its answer can get lost as well.
        assert!(nobody_is_charged_beside_an_open_payment(&w).await, "stop {n}: {:?}", stands(&w).await);
        payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();

        w.sound().await;
        assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1 AND kind = 'invoice'").await, 6, "stop {n}: one invoice each");
        // Fine, lost on the way back, and short by 1.00. The one that got lost on the way there was never charged.
        let took = PRICE * 3 - 100;
        assert_eq!(w.provider_took().await, took, "stop {n}: what the provider took");
        assert_eq!(
            w.number("SELECT coalesce(sum(taken_minor), 0)::bigint FROM billing.payment WHERE club_id = $1 AND state = 'paid'").await,
            took,
            "stop {n}: what Harbor says it took: {:?}",
            stands(&w).await
        );
        assert_eq!(
            w.number("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = $1 AND ledger_code = 'clearing'").await,
            took,
            "stop {n}: the ledger"
        );
        let mut owes = Vec::new();
        for account in 0..EVERYONE.len() {
            owes.push(w.owes(account).await);
        }
        assert_eq!(owes, [0, PRICE, PRICE, 0, 100, PRICE], "stop {n}: who still owes");
        assert_eq!(w.text("SELECT state FROM billing.run WHERE club_id = $1").await, ["done"], "stop {n}");
        assert_eq!(
            w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state IN ('sent', 'unknown', 'pending')").await,
            0,
            "stop {n}: nothing is left open"
        );
        if finished {
            break;
        }
    }
    assert!(steps > 40, "it was killed at only {steps} places");
}

/// What became of every payment, for whoever reads a failure.
async fn stands(w: &World) -> Vec<String> {
    w.text(
        "SELECT concat_ws(', ', m.token_ref, p.state, p.amount_minor, p.decline_text, p.look, (SELECT string_agg(concat_ws(' ', k.what, k.answer), ' then ' ORDER BY k.id) FROM billing.provider_ask k WHERE k.subject_id = p.id))
         FROM billing.payment p JOIN billing.payment_method m ON m.id = p.method_id WHERE p.club_id = $1 ORDER BY p.id",
    )
    .await
}

/// Whatever is taken from a payer waits until it is known what became of the payment before it.
async fn nobody_is_charged_beside_an_open_payment(w: &World) -> bool {
    let taken = w.provider_took().await;
    let open = "SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state IN ('sent', 'unknown')";
    let (tries, before) = (w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await, w.number(open).await);
    debts::daily(&crate::common::program(&w.app).await, w.club).await.unwrap();
    before == w.number(open).await && taken == w.provider_took().await && tries == w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1").await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_charge_that_first_leaves_after_the_run_is_taken_once(pool: PgPool) {
    let app = app(pool);
    for n in 1.. {
        let w = club(app.clone(), &format!("s{n}x"), &["timeout"]).await;
        let run = w.started().await;
        assert!(
            stops::run(n, runs::bill(&crate::common::program(&app).await, run, None)).await.is_none(),
            "it is killed between saving a charge and asking for it"
        );
        if w.text("SELECT state FROM billing.payment WHERE club_id = $1").await != ["sent"] {
            continue;
        }
        assert_eq!(w.provider_took().await, 0);

        // Now it leaves for the first time, and the answer gets lost.
        payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
        assert_eq!((w.text("SELECT state FROM billing.payment WHERE club_id = $1").await, w.provider_took().await), (vec!["unknown".to_string()], PRICE));
        // The days on which a debt is tried again go by, and the run is picked up once more.
        for days in [3, 7, 14] {
            sqlx::query("UPDATE billing.payment SET tried_on = tried_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
            sqlx::query("UPDATE billing.debt_case SET opened_on = opened_on - $1::int").bind(days).execute(&w.pool).await.unwrap();
            assert!(nobody_is_charged_beside_an_open_payment(&w).await, "{:?}", stands(&w).await);
        }
        assert_eq!((w.owes(0).await, w.provider_took().await), (PRICE, PRICE), "it is held, not owed and tried again");

        payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
        assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
        assert_eq!(w.text("SELECT state FROM billing.payment WHERE club_id = $1").await, ["paid"], "{:?}", stands(&w).await);
        assert_eq!(w.text("SELECT state FROM billing.run WHERE club_id = $1").await, ["done"]);
        debts::daily(&crate::common::program(&app).await, w.club).await.unwrap();
        assert_eq!((w.owes(0).await, w.provider_took().await), (0, PRICE));
        w.sound().await;
        break;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_preview_killed_halfway_starts_over(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    let run = w.started().await;
    for n in 1..=2 {
        sqlx::query("DELETE FROM billing.run_item WHERE run_id = $1").bind(run).execute(&w.pool).await.unwrap();
        sqlx::query("UPDATE billing.run SET state = 'previewing', previewed_at = NULL, started_by = NULL, started_at = NULL WHERE id = $1")
            .bind(run)
            .execute(&w.pool)
            .await
            .unwrap();
        assert!(stops::run(n, runs::preview(&crate::common::program(&app).await, run)).await.is_none());
        assert_eq!(w.number("SELECT count(*) FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1").await, 0);
        runs::preview(&crate::common::program(&app).await, run).await.unwrap();
        assert_eq!(w.text("SELECT state FROM billing.run WHERE club_id = $1").await, ["ready"]);
        assert_eq!(w.number("SELECT count(*) FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1").await, 2);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn many_workers_on_one_run_charge_nobody_twice(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"; 20]).await;
    let run = w.started().await;
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let app = app.clone();
            tokio::spawn(async move { runs::bill(&crate::common::program(&app).await, run, None).await })
        })
        .collect();
    for worker in workers {
        assert!(worker.await.unwrap().unwrap());
    }
    payments::loose_ends(&crate::common::program(&app).await, w.club, None).await.unwrap();
    w.sound().await;
    assert_eq!(w.provider_took().await, PRICE * 20);
    assert_eq!(w.number("SELECT count(*) FROM billing.payment WHERE club_id = $1 AND state = 'paid'").await, 20);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 20);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn two_people_starting_at_once_start_one_run(pool: PgPool) {
    let w = world(app(pool), &["good", "good"]).await;
    let ask = json!({ "club_id": w.club, "month": month().0 });
    // Both look at the month at once, and the later look takes the place of the first.
    let (a, b) = tokio::join!(w.ask("POST", "/v1/billing/runs", ask.clone()), w.ask("POST", "/v1/billing/runs", ask.clone()));
    assert_eq!((a.status, b.status), (StatusCode::ACCEPTED, StatusCode::ACCEPTED));
    assert_eq!(w.number("SELECT count(*) FROM billing.run WHERE club_id = $1 AND state = 'previewing'").await, 1);
    for r in [&a, &b] {
        runs::preview(&crate::common::program(&w.app).await, r.body["id"].as_str().unwrap().parse().unwrap()).await.unwrap();
    }
    let run = w.get(&format!("/v1/billing/runs?club_id={}", w.club)).await[0].clone();
    let (path, version) = (format!("/v1/billing/runs/{}", run["id"].as_str().unwrap()), run["version"].as_i64());
    let start = json!({ "action": "start" });
    let (a, b) = tokio::join!(send(&w.desk, "POST", &path, start.clone(), version), send(&w.desk, "POST", &path, start.clone(), version));
    let mut both = [a.status, b.status];
    both.sort_unstable();
    assert_eq!(both, [StatusCode::OK, StatusCode::PRECONDITION_FAILED]);
    assert!(runs::bill(&crate::common::program(&w.app).await, run["id"].as_str().unwrap().parse().unwrap(), None).await.unwrap());
    assert_eq!(w.provider_took().await, PRICE * 2);

    // The same month again finds nothing left to bill.
    let again = w.looked(false).await;
    let again = w.get(&format!("/v1/billing/runs/{again}")).await;
    assert_eq!((again["state"].as_str(), again["total_minor"].as_i64()), (Some("ready"), Some(0)));
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paused_run_bills_nobody_until_it_goes_on(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    let run = w.started().await;
    let path = format!("/v1/billing/runs/{run}");
    let version = w.get(&path).await["version"].as_i64();
    let r = send(&w.desk, "POST", &path, json!({ "action": "pause" }), version).await;
    assert_eq!((r.status, r.body["state"].as_str()), (StatusCode::OK, Some("paused")));
    assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
    assert_eq!((w.provider_took().await, w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await), (0, 0));

    // A paused run keeps its place, so nobody can look at another month meanwhile.
    let r = w.ask("POST", "/v1/billing/runs", json!({ "club_id": w.club, "month": month().0 })).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = send(&w.desk, "POST", &path, json!({ "action": "resume" }), r_version(&w, &path).await).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
    assert_eq!(w.provider_took().await, PRICE * 2);
    assert_eq!(w.get(&path).await["state"], "done");
    w.sound().await;
}

async fn r_version(w: &billing_help::World, path: &str) -> Option<i64> {
    w.get(path).await["version"].as_i64()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn out_of_time_a_run_says_so_and_goes_on_later(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    let run = w.started().await;
    assert!(!runs::bill(&crate::common::program(&app).await, run, Some(std::time::Instant::now())).await.unwrap());
    assert_eq!(w.provider_took().await, 0);
    // One that never goes on is noticed, and one that has only just stopped is not.
    assert_eq!(harbor::watch::overdue(&crate::common::program(&app).await).await.unwrap(), []);
    for table in ["run", "run_item"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE billing.{table} SET updated_at = now() - interval '3 hours'"))).execute(&w.pool).await.unwrap();
    }
    assert_eq!(harbor::watch::overdue(&crate::common::program(&app).await).await.unwrap(), [("billing_stopped", 1)]);
    assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
    assert_eq!(w.provider_took().await, PRICE * 2);
    assert_eq!(harbor::watch::overdue(&crate::common::program(&app).await).await.unwrap(), []);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_changed_after_the_preview_is_held_and_not_billed(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good", "good"]).await;
    let run = w.started().await;
    // One price goes up, and one membership is billed elsewhere, both after somebody looked.
    sqlx::query(
        "UPDATE memberships.membership_price_line SET amount_minor = 99900 WHERE membership_id = (SELECT id FROM memberships.membership WHERE account_id = $1)",
    )
    .bind(w.accounts[0])
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE account_id = $1")
        .bind(w.accounts[1])
        .bind(month().1)
        .execute(&w.pool)
        .await
        .unwrap();
    assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
    assert_eq!(
        w.text("SELECT i.state FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 ORDER BY i.state").await,
        ["gone", "held", "paid"]
    );
    assert_eq!(w.provider_took().await, PRICE);
    w.sound().await;
}

/// A price that holds from today may be missing from one that could not be updated, so its payer waits and the others are billed.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_has_a_membership_that_cannot_be_updated_is_not_billed(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let (broken, late) = (billing_help::membership(&w, 0).await, billing_help::membership(&w, 1).await);
    sqlx::query("UPDATE memberships.membership SET next_on = platform.today(club_id) - 1 WHERE id = ANY($1)")
        .bind(vec![broken, late])
        .execute(&w.pool)
        .await
        .unwrap();
    let breaks = format!(
        "CREATE FUNCTION public.breaks() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'it breaks'; END $$;
         CREATE TRIGGER breaks BEFORE UPDATE OF next_on ON memberships.membership FOR EACH ROW WHEN (NEW.id = '{broken}') EXECUTE FUNCTION public.breaks()"
    );
    sqlx::raw_sql(AssertSqlSafe(breaks)).execute(&w.pool).await.unwrap();
    let run = w.billed().await;
    let states: Vec<(Uuid, String, Option<String>)> =
        sqlx::query_as("SELECT account_id, state, note FROM billing.run_item WHERE run_id = $1").bind(run).fetch_all(&w.pool).await.unwrap();
    let of = |n: usize| states.iter().find(|s| s.0 == w.accounts[n]).map(|s| (s.1.as_str(), s.2.as_deref())).unwrap();
    assert_eq!(of(0), ("held", Some("Harbor couldn't update this membership, so it was not billed. Open it and choose Try again.")));
    assert_eq!((of(1).0, of(2).0), ("paid", "paid"));
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.club_id = $1").await, 2);
    assert_eq!(
        w.number("SELECT count(*) FROM platform.job_try t JOIN memberships.membership m ON m.id = t.job_id WHERE t.kind = 'membership' AND m.club_id = $1")
            .await,
        1
    );
    w.sound().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_preview_explains_every_cent_of_the_change(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "", "good"]).await;
    let (first, last) = month();
    w.let_days_go_back().await;
    // One is frozen for the first half of the month, one has a new price, and one began this month.
    let half = first + chrono::Days::new(14);
    let membership = "(SELECT id FROM memberships.membership WHERE account_id = $1)";
    let run = |sql: String, account, a: chrono::NaiveDate, b: chrono::NaiveDate| {
        let pool = w.pool.clone();
        async move { sqlx::query(sqlx::AssertSqlSafe(sql)).bind(account).bind(a).bind(b).execute(&pool).await.unwrap() }
    };
    run(
        format!("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on) VALUES (gen_random_uuid(), {membership}, $2, $3)"),
        w.accounts[0],
        first,
        half,
    )
    .await;
    run(
        "UPDATE memberships.membership SET starts_on = $2, billed_through = NULL WHERE account_id = $1 AND $3::date IS NOT NULL".into(),
        w.accounts[2],
        first,
        last,
    )
    .await;
    w.made_here(self::membership(&w, 2).await).await;
    sqlx::query(
        "UPDATE memberships.membership_price_line SET starts_on = $2 WHERE membership_id = (SELECT id FROM memberships.membership WHERE account_id = $1)",
    )
    .bind(w.accounts[2])
    .bind(first)
    .execute(&w.pool)
    .await
    .unwrap();

    let id = w.looked(false).await;
    let run = w.get(&format!("/v1/billing/runs/{id}")).await;
    assert_eq!(run["state"], "ready", "{run}");
    let changes: i64 = run["by_change"].as_array().unwrap().iter().map(|c| c["amount_minor"].as_i64().unwrap()).sum();
    assert_eq!(run["net_minor"].as_i64().unwrap() - run["previous_minor"].as_i64().unwrap(), changes, "{run}");
    let kinds: Vec<&str> = run["by_change"].as_array().unwrap().iter().map(|c| c["key"].as_str().unwrap()).collect();
    assert!(kinds.contains(&"started") && kinds.contains(&"frozen"), "{kinds:?}");
    let lines: i64 = run["by_line"].as_array().unwrap().iter().map(|c| c["amount_minor"].as_i64().unwrap()).sum();
    assert_eq!(run["net_minor"].as_i64().unwrap(), lines);
    assert_eq!(run["odd"][0]["key"], "no_method");

    // Any total opens to the payers it is made of.
    let frozen = w.get(&format!("/v1/billing/runs/{id}/items?change=frozen")).await;
    assert_eq!(frozen["count"], 1);
    assert!(frozen["items"][0]["lines"][0]["detail"].as_str().unwrap().contains("frozen for 15"), "{frozen}");
    let odd = w.get(&format!("/v1/billing/runs/{id}/items?odd=any")).await;
    assert_eq!((odd["count"].as_i64(), odd["items"][0]["odd"][0].as_str()), (Some(1), Some("no_method")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_for_comparing_lists_every_difference_and_bills_nobody(pool: PgPool) {
    let w = world(app(pool), &["good", "good", "good"]).await;
    let path = format!("/v1/billing/runs/{}", w.looked(true).await);
    let version = r_version(&w, &path).await;
    assert_eq!(send(&w.desk, "POST", &path, json!({ "action": "start" }), version).await.status, StatusCode::CONFLICT);

    // The same, in two rows; one cent less; and a stranger. The third member is not there.
    let csv = "Member ID,Amount\nPa0,100.00\nPa0,29.00\nPa1,\"$128.99\"\nP999,5.00\nPa1x,free\n";
    let r = w.ask("POST", &format!("{path}/comparisons"), json!({ "file_name": "old.csv", "csv": csv, "with_tax": false })).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let result = &r.body["result"];
    let counts: Vec<i64> = ["same", "different", "only_here", "only_there", "not_found"].iter().map(|k| result[k].as_i64().unwrap()).collect();
    assert_eq!(counts, [1, 1, 1, 0, 2], "{result}");
    assert_eq!((result["here_minor"].as_i64(), result["there_minor"].as_i64()), (Some(PRICE * 3), Some(PRICE * 2 - 1 + 500)));
    let different = result["differences"].as_array().unwrap().iter().find(|d| d["kind"] == "different").unwrap();
    assert_eq!((different["here_minor"].as_i64(), different["there_minor"].as_i64()), (Some(12_900), Some(12_899)));
    assert_eq!(different["made_of"][0], "One Club: 129.00");

    let r = w.ask("POST", &format!("{path}/comparisons"), json!({ "file_name": "old.csv", "csv": "who,what\n1,2\n", "with_tax": false })).await;
    assert_eq!((r.status, r.body["field"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("payer_column")));
    assert_eq!(w.get(&format!("{path}/comparisons")).await.as_array().unwrap().len(), 1);
    assert_eq!(w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_bill_shared_with_a_company_is_two_invoices_and_no_lost_cent(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
    w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 88_750, "starts_on": "2020-01-01" } })).await;
    let plan = w.get(&format!("/v1/clubs/{}/billing", w.club)).await["plans"][0]["plan_id"].clone();
    w.set(json!({ "plan": { "plan_id": plan, "ledger_code": "income", "tax_category": "sales" } })).await;
    let company: uuid::Uuid =
        sqlx::query_scalar("INSERT INTO people.company (id, name) VALUES (gen_random_uuid(), 'Quayside Books') RETURNING id").fetch_one(&w.pool).await.unwrap();
    let membership: uuid::Uuid = sqlx::query_scalar("SELECT id FROM memberships.membership").fetch_one(&w.pool).await.unwrap();
    let split = |amount: i64| json!({ "membership_id": membership, "company_id": company, "amount_minor": amount, "starts_on": "2020-01-01" });
    let r = w.ask("POST", "/v1/billing/splits", split(0)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    w.done("POST", "/v1/billing/splits", split(4_300)).await;
    assert_eq!(w.ask("POST", "/v1/billing/splits", split(1)).await.status, StatusCode::CONFLICT);

    w.billed().await;
    w.sound().await;
    let nets: Vec<(i64, i64)> = sqlx::query_as("SELECT net_minor, tax_minor FROM billing.invoice ORDER BY net_minor").fetch_all(&w.pool).await.unwrap();
    assert_eq!(nets, [(4_300, 382), (8_600, 763)]);
    // The member was charged, and the company got a bill to pay later.
    assert_eq!((w.owes(0).await, w.provider_took().await), (0, 9_363));
    let theirs = w.get(&format!("/v1/billing/accounts?company_id={company}")).await;
    assert_eq!((theirs[0]["owes_minor"].as_i64(), theirs[0]["collect"].as_str()), (Some(4_682), Some("invoice")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn runs_are_for_people_who_may(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let reader = with_key(&w.app, &["billing.read"]).await;
    let ask = json!({ "club_id": w.club, "month": month().0 });
    assert_eq!(send(&reader, "POST", "/v1/billing/runs", ask, None).await.status, StatusCode::FORBIDDEN);
    let nobody = with_key(&w.app, &["people.read"]).await;
    for path in ["/v1/billing/runs", "/v1/invoices", "/v1/payments", "/v1/billing/debts"] {
        assert_eq!(nobody.get(path).await.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(reader.get(path).await.status, StatusCode::OK, "{path}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_refuses_to_bill_a_day_twice(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let (first, last) = month();
    w.billed().await;
    let id = membership(&w, 0).await;
    let days = |from: chrono::NaiveDate, to: chrono::NaiveDate, by: &'static str| {
        sqlx::query("INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, club_id, amount_minor, tax_rates, prices_include_tax, made_of) SELECT gen_random_uuid(), $1, $2, $3, $4, club_id, 0, '{}', false, '[]' FROM memberships.membership WHERE id = $1")
            .bind(id)
            .bind(from)
            .bind(to)
            .bind(by)
            .execute(&w.pool)
    };
    // One day in the middle, by anybody.
    let one = first + chrono::Days::new(9);
    let e = days(one, one, "old system").await.unwrap_err();
    assert_eq!(e.as_database_error().unwrap().constraint(), Some("billed_once"));
    // Days that came over as paid already.
    assert!(days(first - chrono::Days::new(40), first - chrono::Days::new(20), "harbor").await.is_err());
    assert!(sqlx::query("DELETE FROM billing.billed_days").execute(&w.pool).await.is_err());

    // A line for days that were saved with another invoice.
    let copy = "INSERT INTO billing.invoice_line (id, invoice_id, position, description, net_minor, tax_minor, tax_category, ledger_code, membership_id, period_start, period_end, billed_days_id, once_key)
      SELECT gen_random_uuid(), invoice_id, 9, 'again', 0, 0, tax_category, ledger_code, membership_id, period_start - 1, period_end, billed_days_id, 'another' FROM billing.invoice_line";
    assert!(sqlx::query(copy).execute(&w.pool).await.unwrap_err().to_string().contains("without saving the days"));

    // Even when the date on the membership is lost, nothing is billed again.
    w.let_days_go_back().await;
    sqlx::query("UPDATE memberships.membership SET billed_through = $1").bind(first - chrono::Days::new(1)).execute(&w.pool).await.unwrap();
    let again = w.looked(false).await;
    assert_eq!(w.get(&format!("/v1/billing/runs/{again}")).await["total_minor"], 0);
    assert_eq!(w.number("SELECT count(*) FROM billing.billed_days WHERE $1::uuid IS NOT NULL AND last_day >= first_day").await, 1);
    assert!(last > first);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_another_system_billed_are_never_billed_again(pool: PgPool) {
    use harbor::billing::owed::{Before, billed_before};
    let app = app(pool);
    let w = world(app.clone(), &["good", "good", "good"]).await;
    let (first, last) = month();
    let ids = [membership(&w, 0).await, membership(&w, 1).await];
    let before = |membership_id, from, to| Before { membership_id, from, to, billed_by: "old system", reference: Some("B1"), amount_minor: Some(PRICE) };
    let mut tx = w.pool.begin().await.unwrap();
    assert!(billed_before(&mut tx, before(ids[0], first, last)).await.unwrap());
    assert!(!billed_before(&mut tx, before(ids[0], first, last)).await.unwrap(), "the same again changes nothing");
    assert!(billed_before(&mut tx, before(ids[0], last, last)).await.is_err());
    // Billed up to the tenth there, so Harbor bills from the eleventh.
    assert!(billed_before(&mut tx, before(ids[1], first, first + chrono::Days::new(9))).await.unwrap());
    tx.commit().await.unwrap();

    let run = w.billed().await;
    w.sound().await;
    let from: Vec<chrono::NaiveDate> =
        sqlx::query_scalar("SELECT first_day FROM billing.billed_days WHERE billed_by = 'harbor' ORDER BY 1").fetch_all(&w.pool).await.unwrap();
    assert_eq!(from, [first, first + chrono::Days::new(10)]);
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!(check["excused"], json!([{ "key": "billed_before", "count": 1, "amount_minor": 0 }]), "{check}");
    assert_eq!(
        (check["billed"][0]["key"].as_str(), check["billed"][0]["count"].as_i64(), check["listed"].as_array().unwrap().len()),
        (Some("paid"), Some(2), 0),
        "{check}"
    );

    // Recorded too late: Harbor billed those days, and says so.
    let mut tx = w.pool.begin().await.unwrap();
    assert!(billed_before(&mut tx, before(membership(&w, 2).await, first, last)).await.is_err());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_check_names_everybody_who_was_missed(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "declined", "", "good", "good", "good"]).await;
    let (first, last) = month();
    let set = |sql: &'static str, n: usize| sqlx::query(sql).bind(w.accounts[n]).execute(&w.pool);
    set("UPDATE memberships.membership_price_line SET amount_minor = 0 WHERE membership_id = (SELECT id FROM memberships.membership WHERE account_id = $1)", 3)
        .await
        .unwrap();
    sqlx::query("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on) SELECT gen_random_uuid(), id, $2 FROM memberships.membership WHERE account_id = $1")
        .bind(w.accounts[4])
        .bind(first)
        .execute(&w.pool)
        .await
        .unwrap();
    set("UPDATE memberships.membership SET state = 'frozen' WHERE account_id = $1", 4).await.unwrap();
    let run = w.started().await;
    // Changed after somebody looked, so it is held back.
    set(
        "UPDATE memberships.membership_price_line SET amount_minor = 99900 WHERE membership_id = (SELECT id FROM memberships.membership WHERE account_id = $1)",
        5,
    )
    .await
    .unwrap();
    assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
    w.sound().await;

    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!(check["memberships"], 6);
    assert_eq!(check["billed"], json!([{ "key": "paid", "count": 1, "amount_minor": PRICE }]), "{check}");
    assert_eq!(
        check["excused"],
        json!([{ "key": "endless_freeze", "count": 1, "amount_minor": 0 }, { "key": "free", "count": 1, "amount_minor": 0 }]),
        "{check}"
    );
    let endless = check["endless_freezes"].as_array().unwrap();
    assert_eq!((endless.len(), endless[0]["payer"].as_str()), (1, Some("Ada4 Mossa")), "nothing says when it ends: {check}");
    let listed: Vec<(&str, i64)> = check["listed"].as_array().unwrap().iter().map(|l| (l["reason"].as_str().unwrap(), l["days"].as_i64().unwrap())).collect();
    assert_eq!(listed, [("not_paid", 0), ("not_paid", 0), ("not_billed", (last - first).num_days() + 1)], "{check}");
    assert!(check["listed"][2]["note"].as_str().unwrap().contains("changed after the preview"));
    assert_eq!(w.get(&format!("/v1/billing/runs/{run}")).await["left_over"], 3);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_open_bill_for_two_memberships_is_counted_once(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["declined", "good"]).await;
    let sql = "UPDATE memberships.membership SET account_id = $1 WHERE account_id = $2";
    sqlx::query(sql).bind(w.accounts[0]).bind(w.accounts[1]).execute(&w.pool).await.unwrap();
    let run = w.billed().await;
    w.sound().await;
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    let listed: Vec<(&str, i64)> =
        check["listed"].as_array().unwrap().iter().map(|l| (l["reason"].as_str().unwrap(), l["amount_minor"].as_i64().unwrap())).collect();
    assert_eq!(listed, [("not_paid", 2 * PRICE), ("not_paid", 0)], "{check}");
    assert!(check["listed"][1]["note"].as_str().unwrap().starts_with("On the same bill as One Club of Ada0"), "{check}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_payer_with_several_memberships_pays_each_once_in_one_charge(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good", "good"]).await;
    let (first, last) = month();
    // The second member's membership is paid by the first, who also joins a third in the month.
    sqlx::query("UPDATE memberships.membership SET account_id = $1 WHERE account_id = $2")
        .bind(w.accounts[0])
        .bind(w.accounts[1])
        .execute(&w.pool)
        .await
        .unwrap();
    w.billed().await;
    assert_eq!((w.provider_took().await, w.number("SELECT count(*) FROM billing.invoice WHERE club_id = $1").await), (PRICE * 2, 1));

    sqlx::query(
        "WITH m AS (INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) SELECT gen_random_uuid(), account_id, plan_id, club_id, 'active', $1 FROM memberships.membership LIMIT 1 RETURNING id)
         INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, starts_on, reason) SELECT gen_random_uuid(), id, 5000, 'USD', $1, 'imported' FROM m",
    )
    .bind(first)
    .execute(&w.pool)
    .await
    .unwrap();
    let run = w.billed().await;
    w.sound().await;
    assert_eq!((w.provider_took().await, w.owes(0).await), (PRICE * 2 + 5_000, 0));
    let payments: Vec<i64> =
        sqlx::query_scalar("SELECT taken_minor FROM billing.payment WHERE state = 'paid' ORDER BY taken_minor").fetch_all(&w.pool).await.unwrap();
    assert_eq!(payments, [5_000, PRICE * 2]);
    let check = w.get(&format!("/v1/billing/runs/{run}/check")).await;
    assert_eq!((check["billed"][0]["count"].as_i64(), check["listed"].as_array().unwrap().len()), (Some(3), 0), "{check}");
    assert_eq!(w.number("SELECT count(*) FROM billing.billed_days WHERE $1::uuid IS NOT NULL").await, 3);
    assert!(last > first);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_run_waits_for_somebody_else_to_approve_it(pool: PgPool) {
    let w = world(app(pool), &["good"]).await;
    let settings = format!("/v1/clubs/{}/billing", w.club);
    let version = w.get(&settings).await["settings"]["version"].as_i64().or(w.get(&settings).await["version"].as_i64());
    let r = send(&w.desk, "PATCH", &settings, json!({ "approve_runs": true }), version).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let path = format!("/v1/billing/runs/{}", w.looked(false).await);
    let start = json!({ "action": "start" });
    let approve = json!({ "action": "approve" });
    assert_eq!(send(&w.desk, "POST", &path, start.clone(), r_version(&w, &path).await).await.status, StatusCode::CONFLICT);
    assert_eq!(send(&w.desk, "POST", &path, approve.clone(), r_version(&w, &path).await).await.status, StatusCode::FORBIDDEN, "not by whoever worked it out");
    let clerk = with_person(&w.app, &["billing.read", "billing.write"]).await;
    assert_eq!(send(&clerk, "POST", &path, approve.clone(), r_version(&w, &path).await).await.status, StatusCode::FORBIDDEN);
    let (run, me) = (w.get(&path).await, w.desk.get("/v1/session").await.body);
    assert_eq!((&run["worked_out_by"], &run["worked_out_by_id"]), (&me["name"], &me["id"]));
    // The database holds it too.
    assert!(sqlx::query("UPDATE billing.run SET state = 'running'").execute(&w.pool).await.is_err());
    let finance = with_person(&w.app, billing_help::EVERYTHING).await;
    let r = send(&finance, "POST", &path, approve, r_version(&w, &path).await).await;
    assert_eq!((r.status, r.body["state"].as_str()), (StatusCode::OK, Some("ready")), "{}", r.body);
    assert_eq!(send(&w.desk, "POST", &path, start, r_version(&w, &path).await).await.status, StatusCode::OK);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_small_group_goes_first_and_the_rest_waits(pool: PgPool) {
    let app = app(pool);
    let w = world(app.clone(), &["good"; 6]).await;
    let run = w.looked(false).await;
    let path = format!("/v1/billing/runs/{run}");
    let r = send(&w.desk, "POST", &path, json!({ "action": "start", "first": 2 }), r_version(&w, &path).await).await;
    assert_eq!((r.status, r.body["first_only"].as_bool()), (StatusCode::OK, Some(true)), "{}", r.body);
    // Cut off in the first group, and picked up again.
    assert!(stops::run(4, runs::bill(&crate::common::program(&app).await, run, None)).await.is_none());
    w.nobody_at_a_run().await;
    assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
    assert_eq!((w.provider_took().await, w.get(&path).await["state"].as_str()), (PRICE * 2, Some("paused")));
    assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
    assert_eq!(w.provider_took().await, PRICE * 2, "nobody else is billed until somebody says so");
    let r = send(&w.desk, "POST", &path, json!({ "action": "resume" }), r_version(&w, &path).await).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(runs::bill(&crate::common::program(&app).await, run, None).await.unwrap());
    let done = w.get(&path).await;
    assert_eq!((w.provider_took().await, done["state"].as_str(), done["left_over"].as_i64()), (PRICE * 6, Some("done"), Some(0)));
    w.sound().await;
}

/// Somebody who joins in the middle of a month is told days, tax and a sum, and the bill has the same three.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_days_and_the_tax_said_are_the_ones_billed(pool: PgPool) {
    let app = app(pool);
    let (first, last) = month();
    let joined = on(20);
    for (name, included) in [("a", true), ("b", false)] {
        let w = club(app.clone(), name, &["good"]).await;
        w.set(json!({ "tax_category": { "code": "sales", "name": "Sales tax" } })).await;
        w.set(json!({ "tax_rate": { "category": "sales", "name": "State", "rate_ppm": 80_000, "starts_on": "2020-01-01" } })).await;
        sqlx::query("UPDATE billing.club_settings SET default_tax = 'sales', prices_include_tax = $2 WHERE club_id = $1")
            .bind(w.club)
            .bind(included)
            .execute(&w.pool)
            .await
            .unwrap();
        let m = membership(&w, 0).await;
        w.let_days_go_back().await;
        w.made_here(m).await;
        sqlx::query("UPDATE memberships.membership SET starts_on = $2, billed_through = NULL WHERE id = $1")
            .bind(m)
            .bind(joined)
            .execute(&w.pool)
            .await
            .unwrap();
        let said = {
            let mut db = w.pool.acquire().await.unwrap();
            let known = harbor::memberships::known(&mut db, &[m]).await.unwrap().remove(0);
            harbor::billing::ahead::of(&mut db, &known).await.unwrap().next.unwrap()
        };
        w.billed().await;
        let (from, to): (chrono::NaiveDate, chrono::NaiveDate) =
            sqlx::query_as("SELECT first_day, last_day FROM billing.billed_days WHERE membership_id = $1 AND billed_by = 'harbor'")
                .bind(m)
                .fetch_one(&w.pool)
                .await
                .unwrap();
        let (net, tax, total): (i64, i64, i64) =
            sqlx::query_as("SELECT net_minor, tax_minor, total_minor FROM billing.invoice WHERE club_id = $1").bind(w.club).fetch_one(&w.pool).await.unwrap();
        // Both ends count: the 20th to the 31st are twelve days.
        assert_eq!((from, to), (joined, last));
        assert_eq!(said.parts[0].days, Some((to - from).num_days() + 1), "{said:?}");
        assert_eq!(said.parts[0].of_days, Some((last - first).num_days() + 1), "{said:?}");
        assert!(tax > 0);
        assert_eq!(said.amount_minor, total, "{said:?}");
        assert_eq!(said.parts.iter().map(|p| p.amount_minor).sum::<i64>(), total, "{said:?}");
        if included {
            assert_eq!((said.parts.len(), said.parts[0].amount_minor, said.tax_included_minor), (1, total, Some(tax)), "{said:?}");
        } else {
            assert_eq!((said.parts[0].amount_minor, said.parts[1].text.as_str(), said.parts[1].amount_minor), (net, "Tax", tax), "{said:?}");
            assert_eq!(said.tax_included_minor, None);
        }
        assert_eq!(w.provider_took().await, total);
        w.sound().await;
    }
}
