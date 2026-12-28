//! The promises made in docs/spec/05-moving-your-data.md.
#![allow(clippy::unwrap_used)]

mod common;

use common::{actor, app, day, folder, with_key, with_person};
use harbor::app::Job;
use harbor::imports::{Import, preview_folder, reconcile_folder, run_folder};
use harbor::{demo, export};
use serde_json::json;
use sqlx::PgPool;

fn sums(i: &Import) -> (i64, i64, i64, i64, i64) {
    let sum = |f: fn(&harbor::imports::Counts) -> i64| i.counts.iter().map(f).sum();
    (sum(|c| c.created), sum(|c| c.updated), sum(|c| c.same), sum(|c| c.kept), sum(|c| c.refused))
}

async fn number(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_export_loaded_elsewhere_exports_the_same(pool: PgPool) {
    let app = app(pool.clone());
    let done = run_folder(&app, &demo::tidewater(300, false, day()), "demo", false, &actor()).await.unwrap();
    assert_eq!((done.state.as_str(), sums(&done).4), ("done", 0), "{:?}", done.failure);
    // What staff said about people without a birth date moves too: yes, no, and nothing said.
    sqlx::query("UPDATE people.person p SET birth_date = NULL, adult_said = x.said FROM (SELECT id, (ARRAY[true, false, NULL])[row_number() OVER (ORDER BY id)] AS said FROM people.person ORDER BY id LIMIT 3) x WHERE p.id = x.id")
        .execute(&pool)
        .await
        .unwrap();
    let (first, rows) = export::folder(&pool).await.unwrap();
    assert!(rows > 1_000);

    // An empty install: every table cleared, by an owner who may.
    sqlx::raw_sql(
        "SET session_replication_role = replica;
         TRUNCATE platform.club, people.person, catalog.plan, platform.import_batch, platform.audit_log CASCADE;
         RESET session_replication_role;",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(number(&pool, "SELECT count(*) FROM memberships.membership").await, 0);

    let said = "SELECT count(*) FILTER (WHERE adult_said) * 10 + count(*) FILTER (WHERE NOT adult_said) FROM people.person";
    let back = run_folder(&app, &first, "export", false, &actor()).await.unwrap();
    assert_eq!((back.state.as_str(), sums(&back).0, sums(&back).4), ("done", rows, 0), "{:?}", back.failure);
    assert_eq!(number(&pool, said).await, 11);
    let (second, _) = export::folder(&pool).await.unwrap();
    for (name, bytes) in &first {
        assert!(second[name] == *bytes, "{name} differs");
    }

    // And over an install that already has it all, it changes nothing.
    let again = run_folder(&app, &second, "export", false, &actor()).await.unwrap();
    assert_eq!(sums(&again), (0, 0, rows, 0, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_same_folder_twice_changes_nothing(pool: PgPool) {
    let app = app(pool.clone());
    let files = demo::tidewater(120, false, day());
    let first = run_folder(&app, &files, "one", false, &actor()).await.unwrap();
    let ledger = number(&pool, "SELECT count(*) FROM billing.ledger_entry").await;
    let again = run_folder(&app, &files, "two", false, &actor()).await.unwrap();
    assert_eq!(sums(&again), (0, 0, sums(&first).0, 0, 0));
    assert_eq!(number(&pool, "SELECT count(*) FROM billing.ledger_entry").await, ledger);
    assert_eq!(number(&pool, "SELECT max(version)::bigint FROM people.person").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn work_done_in_harbor_is_kept_unless_told_otherwise(pool: PgPool) {
    let app = app(pool.clone());
    run_folder(&app, &folder(&[]), "one", false, &actor()).await.unwrap();
    sqlx::query("UPDATE people.person SET preferred_name = 'Addie', adult_said = true, version = version + 1 WHERE first_name = 'Ada'")
        .execute(&pool)
        .await
        .unwrap();
    let newer = folder(&[("people", "id,first_name,last_name,birth_date\nP1,Adaline,Moss,1980-02-03\nP2,Benjamin,Moss,2016-05-06\n")]);

    let (_, plan) = preview_folder(&app, &newer, false).await.unwrap();
    assert_eq!((plan[1].updated, plan[1].kept), (1, 1));
    let kept = run_folder(&app, &newer, "two", false, &actor()).await.unwrap();
    assert_eq!(kept.counts, plan);
    assert!(kept.reconcile.unwrap().agrees);
    assert_eq!(number(&pool, "SELECT count(*) FROM people.person WHERE first_name IN ('Ada', 'Benjamin')").await, 2);

    let over = run_folder(&app, &newer, "three", true, &actor()).await.unwrap();
    assert_eq!((over.counts[1].updated, over.counts[1].kept, over.counts[1].same), (1, 0, 1));
    // Files without the column take back nothing that staff said.
    assert_eq!(number(&pool, "SELECT count(*) FROM people.person WHERE first_name = 'Adaline' AND adult_said").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_row_the_database_refuses_does_not_hold_back_the_rest(pool: PgPool) {
    let app = app(pool.clone());
    run_folder(&app, &folder(&[("payment_methods", "id,payer_person_id,club_id,provider,token_ref,kind\nT1,P1,C1,demo,tok_1,card\n")]), "one", false, &actor())
        .await
        .unwrap();
    // Files say how payers pay only while another system charges them.
    common::charged_elsewhere(&pool, true).await;
    // T2 repeats a reference that is only known to the database.
    let next = folder(&[("payment_methods", "id,payer_person_id,club_id,provider,token_ref,kind\nT2,P1,C1,demo,tok_1,card\nT3,P1,C1,demo,tok_3,card\n")]);
    let done = run_folder(&app, &next, "two", false, &actor()).await.unwrap();
    let c = done.counts.iter().find(|c| c.file == "payment_methods").unwrap();
    assert_eq!((c.created, c.refused, c.missing), (1, 1, 1));
    let why: String = sqlx::query_scalar("SELECT message FROM platform.import_problem WHERE batch_id = $1").bind(done.id).fetch_one(&pool).await.unwrap();
    assert_eq!(why, "This payment reference is already stored in Harbor under another row.");
    // It was refused after the check, and the proof still accounts for it.
    let proof = done.reconcile.unwrap();
    let f = proof.files.iter().find(|f| f.file == "payment_methods").unwrap();
    assert_eq!((f.rows, f.loaded, f.refused, f.unaccounted), (2, 1, 1, 0));
    assert!(proof.agrees);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_changed_balance_posts_to_the_ledger_and_edits_nothing(pool: PgPool) {
    let app = app(pool.clone());
    let owes = |amount: &str| folder(&[("balances", &format!("id,person_id,club_id,amount,currency,as_of\nB1,P1,C1,{amount},USD,2030-01-31\n"))]);
    for (amount, minor, lines) in [("120.00", 12_000, 2), ("75.50", 7_550, 6), ("0.00", 0, 8), ("-10.00", -1_000, 10)] {
        let done = run_folder(&app, &owes(amount), amount, false, &actor()).await.unwrap();
        assert!(done.reconcile.unwrap().agrees, "{amount}");
        assert_eq!(number(&pool, "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE ledger_code = 'receivable'").await, minor);
        assert_eq!(number(&pool, "SELECT count(*) FROM billing.ledger_entry").await, lines);
        assert_eq!(number(&pool, "SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry").await, 0);
    }
}

/// A balance that is brought along is due on the day its file gives. Brought again it keeps that day, and only what is new begins
/// on the new one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_balance_brought_along_is_due_on_the_day_in_its_file(pool: PgPool) {
    let app = app(pool.clone());
    let bring = async |name: &str, amount: &str, days: u64| {
        let on = day() - chrono::Days::new(days);
        let files = folder(&[("balances", &format!("id,person_id,club_id,amount,currency,as_of\nB1,P1,C1,{amount},USD,{on}\n"))]);
        assert!(run_folder(&app, &files, name, false, &actor()).await.unwrap().reconcile.unwrap().agrees, "{name}");
    };
    // What is late once so many days have passed since.
    let late = async |days: i32| -> i64 {
        sqlx::query_scalar("SELECT billing.overdue(id, $1 - $2) FROM billing.account").bind(day()).bind(days).fetch_one(&pool).await.unwrap()
    };
    bring("first", "40.00", 5).await;
    assert_eq!((late(5).await, late(4).await), (0, 4_000));
    bring("the same a day later", "40.00", 4).await;
    assert_eq!((late(5).await, late(4).await), (0, 4_000), "no new day for the same balance");
    bring("more of it", "55.00", 1).await;
    assert_eq!((late(4).await, late(1).await, late(0).await), (4_000, 4_000, 5_500));
    bring("less of it", "15.00", 0).await;
    assert_eq!((late(4).await, late(1).await, late(0).await), (0, 0, 1_500), "the oldest is paid first");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_ledger_refuses_edits_and_lines_that_do_not_balance(pool: PgPool) {
    let line = "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, amount_minor, currency, actor) VALUES (gen_random_uuid(), gen_random_uuid(), '2030-01-01', 'opening', 5, 'USD', '{}')";
    let e = sqlx::query(line).execute(&pool).await.unwrap_err().to_string();
    assert!(e.contains("does not balance"), "{e}");
    for sql in [
        "UPDATE billing.ledger_entry SET memo = 'x'",
        "DELETE FROM billing.ledger_entry",
        "UPDATE platform.audit_log SET action = 'x'",
        "DELETE FROM platform.audit_log",
    ] {
        let e = sqlx::query(sql).execute(&pool).await.unwrap_err().to_string();
        assert!(e.contains("only added to"), "{e}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_stopped_load_carries_on_with_the_same_counts(pool: PgPool) {
    let app = app(pool.clone());
    let files = demo::tidewater(80, false, day());
    let whole = run_folder(&app, &files, "whole", false, &actor()).await.unwrap();
    sqlx::raw_sql(
        // Emptying the clubs empties the imports too, and it is this one that carries on.
        "CREATE TEMP TABLE batch AS TABLE platform.import_batch;
         CREATE TEMP TABLE file AS TABLE platform.import_file;
         SET session_replication_role = replica;
         TRUNCATE platform.club, people.person, catalog.plan, platform.import_record, platform.audit_log CASCADE;
         INSERT INTO platform.import_batch TABLE batch;
         INSERT INTO platform.import_file TABLE file;
         RESET session_replication_role;",
    )
    .execute(&pool)
    .await
    .unwrap();
    // Load the same import again, out of time after every chunk.
    sqlx::query("UPDATE platform.import_batch SET state = 'loading', rows_done = 0, counts = '[]' WHERE id = $1").bind(whole.id).execute(&pool).await.unwrap();
    let mut turns = 0;
    loop {
        turns += 1;
        assert!(turns < 200, "it never finished");
        if harbor::imports::load(&crate::common::program(&app).await, whole.id, Some(std::time::Instant::now())).await.unwrap() {
            break;
        }
    }
    let counts: serde_json::Value =
        sqlx::query_scalar("SELECT counts FROM platform.import_batch WHERE id = $1 AND state = 'done'").bind(whole.id).fetch_one(&pool).await.unwrap();
    assert!(turns > 5);
    assert_eq!(counts, serde_json::to_value(&whole.counts).unwrap());
    assert!(reconcile_folder(&app, &files).await.unwrap().agrees);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_load_held_up_by_another_is_handed_back_and_never_called_done(pool: PgPool) {
    let app = app(pool.clone());
    let done = run_folder(&app, &folder(&[]), "one", false, &actor()).await.unwrap();
    let state = "SELECT state FROM platform.import_batch";
    sqlx::query("UPDATE platform.import_batch SET state = 'loading'").execute(&pool).await.unwrap();
    let source: String = sqlx::query_scalar("SELECT source FROM platform.import_batch").fetch_one(&pool).await.unwrap();
    let key = harbor::db::lock_key(&format!("import {source}"));
    let mut other = pool.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock($1)").bind(key).execute(&mut *other).await.unwrap();

    assert!(!harbor::imports::load(&crate::common::program(&app).await, done.id, Some(std::time::Instant::now())).await.unwrap());
    assert_eq!(sqlx::query_scalar::<_, String>(state).fetch_one(&pool).await.unwrap(), "loading");

    // The other one finishes while this one waits. What it finished stays finished.
    let waiting = tokio::spawn({
        let app = app.clone();
        async move { harbor::imports::load(&crate::common::program(&app).await, done.id, None).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!waiting.is_finished());
    sqlx::query("UPDATE platform.import_batch SET state = 'done'").execute(&pool).await.unwrap();
    sqlx::query("SELECT pg_advisory_unlock($1)").bind(key).execute(&mut *other).await.unwrap();
    assert!(waiting.await.unwrap().unwrap());
    assert_eq!(sqlx::query_scalar::<_, String>(state).fetch_one(&pool).await.unwrap(), "done");
}

/// Somebody holds this load before it can save its first rows, or before it can say that it is done.
async fn held_up(pool: &PgPool, when: &str) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let sql = format!(
        "CREATE FUNCTION public.held() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_advisory_xact_lock(1, 1); RETURN NEW; END $$;
         CREATE TRIGGER held BEFORE UPDATE ON platform.import_batch FOR EACH ROW WHEN ({when}) EXECUTE FUNCTION public.held()"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(pool).await.unwrap();
    let mut gate = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(1, 1)").execute(&mut *gate).await.unwrap();
    gate
}

/// Waits until the load is held up, and gives the connection that holds the lock of its source.
async fn who_holds(pool: &PgPool, source: &str) -> i32 {
    let waits = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";
    for _ in 0..1_000 {
        if number(pool, waits).await > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let holds = "SELECT pid FROM pg_locks WHERE locktype = 'advisory' AND granted AND objsubid = 1 AND (classid::bigint << 32 | objid::bigint) = $1 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";
    sqlx::query_scalar(holds).bind(harbor::db::lock_key(&format!("import {source}"))).fetch_one(pool).await.unwrap()
}

/// An import that is checked and about to be loaded.
async fn about_to_load(app: &harbor::app::App) -> (uuid::Uuid, String) {
    let done = run_folder(app, &demo::tidewater(5, false, day()), "one", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    sqlx::query_as("UPDATE platform.import_batch SET state = 'loading', rows_done = 0, counts = '[]', finished_at = NULL WHERE id = $1 RETURNING id, source")
        .bind(done.id)
        .fetch_one(&app.pool)
        .await
        .unwrap()
}

const HOW: &str = "SELECT concat_ws(' ', state, failure) FROM platform.import_batch";

/// The database closes quiet connections of a team, here after a second.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_load_that_takes_long_keeps_its_lock(pool: PgPool) {
    let app = app(pool.clone());
    let (id, source) = about_to_load(&app).await;
    let gate = held_up(&pool, "NEW.rows_done > OLD.rows_done").await;
    let quiet = pool.connect_options().as_ref().clone().options([("idle_session_timeout", "1s")]);
    let quiet = sqlx::postgres::PgPoolOptions::new().max_connections(8).connect_with(quiet).await.unwrap();
    let theirs = crate::common::program(&harbor::app::App { pool: quiet.clone(), ..app }).await;
    let others = async {
        let first = who_holds(&pool, &source).await;
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        assert_eq!(who_holds(&pool, &source).await, first, "the lock was lost");
        gate.commit().await.unwrap();
    };
    let (done, ()) = tokio::join!(harbor::imports::load(&theirs, id, None), others);
    assert!(done.unwrap());
    assert_eq!(sqlx::query_scalar::<_, String>(HOW).fetch_one(&pool).await.unwrap(), "done");
    quiet.close().await;
}

async fn a_load_that_loses_its_lock(pool: PgPool, when: &str, to_its_end: bool) {
    let app = app(pool.clone());
    let (id, source) = about_to_load(&app).await;
    let gate = held_up(&pool, when).await;
    let program = crate::common::program(&app).await;
    let others = async {
        let holder = who_holds(&pool, &source).await;
        sqlx::query("SELECT pg_terminate_backend($1)").bind(holder).execute(&pool).await.unwrap();
        gate.commit().await.unwrap();
    };
    let (done, ()) = tokio::join!(harbor::imports::load(&program, id, None), others);
    assert_eq!(done.unwrap(), to_its_end);
    let how = async || sqlx::query_scalar::<_, String>(HOW).fetch_one(&pool).await.unwrap();
    assert_eq!(how().await, if to_its_end { "done" } else { "loading" });
    let saved = number(&pool, "SELECT rows_done::bigint FROM platform.import_batch").await;
    assert!(saved > 0);
    // Whoever takes it up again carries on from there.
    assert!(harbor::imports::load(&program, id, None).await.unwrap());
    assert_eq!(how().await, "done");
    assert!(reconcile_folder(&app, &demo::tidewater(5, false, day())).await.unwrap().agrees);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_load_that_loses_its_lock_stops_and_is_taken_up_again(pool: PgPool) {
    a_load_that_loses_its_lock(pool, "NEW.rows_done > OLD.rows_done", false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lock_that_is_lost_at_the_very_end_fails_no_load(pool: PgPool) {
    a_load_that_loses_its_lock(pool, "NEW.state = 'done'", true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_primary_takes_over_and_events_go_out_once(pool: PgPool) {
    let app = app(pool.clone());
    let mail = |a: &str, b: &str| {
        folder(&[("contacts", &format!("id,person_id,kind,value,is_primary\nK1,P1,email,a@example.com,{a}\nK2,P1,email,b@example.com,{b}\n"))])
    };
    run_folder(&app, &mail("true", "false"), "one", false, &actor()).await.unwrap();
    let done = run_folder(&app, &mail("false", "true"), "two", false, &actor()).await.unwrap();
    assert_eq!(sums(&done).1, 2);
    let primary: String = sqlx::query_scalar("SELECT value FROM people.person_contact WHERE is_primary").fetch_one(&pool).await.unwrap();
    assert_eq!(primary, "b@example.com");
    assert_eq!(number(&pool, "SELECT count(*) FROM platform.outbox_event WHERE type = 'import.finished' AND published_at IS NOT NULL").await, 2);
    assert_eq!(harbor::events::publish(&pool, &app.files, None).await.unwrap(), 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn uploaded_files_go_after_a_week(pool: PgPool) {
    let app = app(pool.clone());
    let done = run_folder(&app, &folder(&[]), "one", false, &actor()).await.unwrap();
    let key = format!("imports/{}/0", done.id);
    // A program died here while it stored a file.
    let harbor::files::Files::Folder(root) = &app.files else { unreachable!() };
    let half = root.join(format!("imports/{}/.{}", done.id, uuid::Uuid::now_v7()));
    std::fs::write(&half, b"half").unwrap();
    crate::common::program(&app).await.run(Job::Tidy, None).await.unwrap();
    assert!(app.files.get(&key).await.unwrap().is_some() && half.exists());
    std::fs::File::options().write(true).open(&half).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(90_000)).unwrap();
    sqlx::query("UPDATE platform.import_batch SET updated_at = now() - interval '8 days'").execute(&pool).await.unwrap();
    crate::common::program(&app).await.run(Job::Tidy, None).await.unwrap();
    assert!(app.files.get(&key).await.unwrap().is_none() && !half.exists());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_systems_files_are_asked_about_then_loaded_and_remembered(pool: PgPool) {
    let app = app(pool.clone());
    let boss = with_key(&app, &["imports.run", "people.read"]).await;
    let text = "Member ID,First Name,Last Name,Email,Membership Type,Start Date,Dues,Membership Status,Paid Through\n1,Ada,Moss,ada@example.com,Swim,01/15/2030,$80.00,Active,02/14/2030\n2,Ben,Reed,,Swim,02/01/2030,free,Active,\n3,Cy,Ito,,Swim,02/01/2030,$80.00,Trial,\n";
    let bring = async |name: &str| {
        let made = boss.send("POST", "/v1/imports", Some(json!({ "files": [{ "name": name, "size": text.len() }] }))).await;
        assert_eq!(made.status, 201, "{}", made.body);
        let id = made.body["id"].as_str().unwrap().to_string();
        app.files.put(&format!("imports/{id}/0"), text.as_bytes().to_vec()).await.unwrap();
        assert_eq!(boss.send("POST", &format!("/v1/imports/{id}/check"), None).await.status, 202);
        crate::common::program(&app).await.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
        id
    };
    let id = bring("members 05.csv").await;
    assert_eq!(boss.get(&format!("/v1/imports/{id}")).await.body["state"], "mapping");
    let path = format!("/v1/imports/{id}/mapping");
    let seen = boss.get(&path).await.body;
    assert_eq!((&seen["remembered"], &seen["recipe"]["tables"][0]["columns"]["Dues"]), (&json!(false), &json!("price")));
    let mut recipe = seen["recipe"].clone();

    // Nothing is checked while something needed is not known.
    let early = boss.send("PUT", &path, Some(recipe.clone())).await;
    assert_eq!((early.status.as_u16(), early.body["detail"].as_str().unwrap()), (422, "What is your club called?"));
    recipe["defaults"] = json!({ "club": "Tidewater", "time_zone": "America/New_York", "currency": "USD", "country": "US", "cadence": "monthly" });
    recipe["source"] = json!("tidewater-old");
    // Names and values are for a person to look at.
    let person = with_person(&app, &["imports.run"]).await;
    let tried = person.send("POST", &format!("{path}/try"), Some(recipe.clone())).await.body;
    assert_eq!((&tried["needs"], &tried["unknown"][0]["value"], &tried["examples"][0]["name"]), (&json!([]), &json!("Trial"), &json!("Ada Moss")));
    recipe["values"] = json!({ "state": { "trial": "skip" } });
    let mut twice = recipe.clone();
    twice["tables"][0]["columns"]["Email"] = json!("price");
    assert_eq!(boss.send("PUT", &path, Some(twice)).await.status, 422);
    assert_eq!(boss.send("PUT", &path, Some(recipe)).await.status, 202);
    let id: uuid::Uuid = id.parse().unwrap();
    crate::common::program(&app).await.run(Job::Check(id), None).await.unwrap();

    // Problems name the line in the file that was sent.
    let problems = boss.get(&format!("/v1/imports/{id}/problems")).await.body;
    let of = |n: usize| (problems[n]["their_file"].as_str().unwrap(), problems[n]["their_line"].as_i64().unwrap(), problems[n]["severity"].as_str().unwrap());
    assert_eq!(of(0), ("members 05.csv", 3, "refused"));
    assert!(problems.as_array().unwrap().iter().any(|p| p["their_line"] == 4 && p["message"].as_str().unwrap().starts_with("Left out")));
    // It is the first of a new club, so a person has to look at what the program sent.
    let load = format!("/v1/imports/{id}/load");
    assert_eq!(boss.send("POST", &load, Some(json!({}))).await.status, 403);
    let sum = boss.get(&format!("/v1/imports/{id}")).await.body["files_sum"].clone();
    assert_eq!(person.send("POST", &load, Some(json!({ "files_sum": sum }))).await.status, 202);
    crate::common::program(&app).await.run(Job::Load(id), None).await.unwrap();
    let done = boss.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!((&done["state"], &done["source"], &done["reconcile"]["agrees"]), (&json!("done"), &json!("tidewater-old"), &json!(true)), "{done}");
    assert_eq!(number(&pool, "SELECT count(*) FROM people.person").await, 3);
    assert_eq!(number(&pool, "SELECT count(*) FROM memberships.membership").await, 1);

    // Next month the answers are there already, and nothing has changed.
    let id = bring("members 06.csv").await;
    let seen = boss.get(&format!("/v1/imports/{id}/mapping")).await.body;
    assert_eq!((&seen["remembered"], &seen["recipe"]["source"], &seen["review"]["needs"]), (&json!(true), &json!("tidewater-old"), &json!([])));
    assert_eq!(boss.send("PUT", &format!("/v1/imports/{id}/mapping"), Some(seen["recipe"].clone())).await.status, 202);
    crate::common::program(&app).await.run(Job::Check(id.parse().unwrap()), None).await.unwrap();
    let ready = boss.get(&format!("/v1/imports/{id}")).await.body;
    assert_eq!(ready["preview"].as_array().unwrap().iter().map(|c| c["created"].as_i64().unwrap() + c["updated"].as_i64().unwrap()).sum::<i64>(), 0, "{ready}");
}
