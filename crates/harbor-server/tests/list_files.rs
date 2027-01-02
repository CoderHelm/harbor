//! Saved views, and lists that are written to a file: who may, what is in it, and how long it lasts.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Browser, app, list_file, program, whole};
use harbor::app::{App, Job};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

struct Town {
    app: App,
    boss: Browser,
    north: Uuid,
    south: Uuid,
}

/// Two clubs with members, more of them than are read at once, and a role that exports members.
async fn town(pool: PgPool, members: i32) -> Town {
    let app = app(pool);
    let boss = Browser::staff(&app, "boss@example.com", &[]).await;
    let (north, south) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'America/New_York', 'USD', 'US'),
           ($2, 'Tidewater Foundry', 'America/New_York', 'USD', 'US')",
    )
    .bind(north)
    .bind(south)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO people.person (id, first_name, last_name, home_club_id)
         SELECT gen_random_uuid(), (ARRAY['Ada', 'Ben', 'Ines', 'Maya', 'Omar'])[1 + n % 5], 'Moss ' || n,
           CASE n % 2 WHEN 0 THEN $1 ELSE $2 END FROM generate_series(1, $3) n",
    )
    .bind(north)
    .bind(south)
    .bind(members)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO people.person_contact (id, person_id, kind, value, is_primary)
         SELECT gen_random_uuid(), p.id, k.kind, CASE k.kind WHEN 'email' THEN 'member' || n.n || '@example.com' ELSE '+1555010' || lpad(n.n, 4, '0') END, true
         FROM people.person p CROSS JOIN LATERAL (SELECT substr(p.last_name, 6) AS n) n CROSS JOIN (VALUES ('email'), ('phone')) k (kind)",
    )
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Exports', ARRAY['people.read', 'export.read']), ('Looks', ARRAY['people.read', 'content.read'])")
        .execute(&app.pool)
        .await
        .unwrap();
    Town { app, boss, north, south }
}

async fn made(who: &Browser, path: &str, body: Value, status: u16) -> Value {
    let r = who.post(path, body).await;
    assert_eq!(r.status, status, "{path}: {}", r.body);
    r.body
}
async fn run(t: &Town, id: Uuid) {
    program(&t.app).await.run(Job::Long(id), None).await.unwrap();
}
fn id(v: &Value) -> Uuid {
    v.as_str().unwrap().parse().unwrap()
}
/// Asks for a file, and writes it.
async fn export(t: &Town, who: &Browser, body: Value) -> Uuid {
    let job = id(&made(who, "/v1/list-exports", body, 202).await["job_id"]);
    run(t, job).await;
    job
}
async fn job(who: &Browser, id: Uuid) -> Value {
    who.get(&format!("/v1/jobs/{id}")).await.body
}
async fn lines(who: &Browser, id: Uuid) -> Vec<csv::StringRecord> {
    let r = who.get(&format!("/v1/jobs/{id}/file")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let text = r.bytes.strip_prefix("\u{feff}".as_bytes()).expect("a spreadsheet needs the mark to read the accents");
    csv::ReaderBuilder::new().has_headers(false).from_reader(text).records().map(Result::unwrap).collect()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_holds_the_rows_and_the_order_that_were_seen(pool: PgPool) {
    let t = town(pool, 4_500).await;
    let look = made(&t.boss, "/v1/list-exports", json!({ "list": "people", "sort": "-name", "dry_run": true }), 200).await;
    assert_eq!(look, json!({ "job_id": null, "rows": { "count": 4500, "exact": true }, "clubs_left_out": 0, "columns_left_out": [] }));
    assert_eq!(t.boss.get("/v1/jobs").await.body, json!([]), "a look leaves nothing behind");

    let asked = export(&t, &t.boss, json!({ "list": "people", "sort": "-name", "columns": ["name", "phone"] })).await;
    let its = lines(&t.boss, asked).await;
    assert_eq!(its[0], ["Name", "Number", "Phone"][..]);
    let mut seen = Vec::new();
    let mut after = String::new();
    loop {
        let page = t.boss.get(&format!("/v1/people/page?sort=-name&limit=200{after}")).await.body;
        seen.extend(page["rows"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap().to_string()));
        let Some(next) = page["next"].as_str() else { break };
        after = format!("&after={next}");
    }
    assert_eq!(its[1..].iter().map(|r| r[0].to_string()).collect::<Vec<_>>(), seen);
    let done = job(&t.boss, asked).await;
    assert_eq!((&done["state"], &done["done"], &done["total"], &done["name"]), (&json!("done"), &json!(4500), &json!(4500), &json!("Members")));

    // Only what the filters and the search leave, at the club that was looked at.
    let few = json!({ "list": "people", "scope": format!("club:{}", t.north), "search": "ada", "where": ["id:empty:no"], "columns": ["name"] });
    assert_eq!(t.boss.post("/v1/list-exports", few).await.status, 422, "a condition the list does not know");
    let few = json!({ "list": "people", "scope": format!("club:{}", t.north), "search": "ada", "columns": ["name"] });
    let asked = export(&t, &t.boss, few).await;
    assert_eq!(lines(&t.boss, asked).await.len(), 1 + 450);
    assert_eq!(job(&t.boss, asked).await["name"], "Members, Tidewater North");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_cell_begins_a_formula(pool: PgPool) {
    let t = town(pool, 1).await;
    sqlx::query("UPDATE people.person SET first_name = '=HYPERLINK(\"https://example.com\")', last_name = 'Moss'").execute(&t.app.pool).await.unwrap();
    let asked = export(&t, &t.boss, json!({ "list": "people", "columns": ["name", "phone", "email"] })).await;
    let its = lines(&t.boss, asked).await;
    assert_eq!((&its[1][0], &its[1][2], &its[1][3]), ("'=HYPERLINK(\"https://example.com\") Moss", "'+15550100001", "member1@example.com"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_clubs_where_somebody_may_export_are_in_it(pool: PgPool) {
    let t = town(pool, 10).await;
    let one = Browser::staff(&t.app, "one@example.com", &[("Exports", Some(vec![t.north])), ("Looks", Some(vec![t.south]))]).await;
    assert_eq!(one.get("/v1/people/page").await.body["total"]["count"], 10);
    let look = made(&one, "/v1/list-exports", json!({ "list": "people", "dry_run": true }), 200).await;
    assert_eq!((&look["rows"]["count"], &look["clubs_left_out"]), (&json!(5), &json!(1)));
    let asked = export(&t, &one, json!({ "list": "people", "columns": ["club"] })).await;
    let its = lines(&one, asked).await;
    assert_eq!(its.len(), 6);
    assert!(its[1..].iter().all(|r| &r[0] == "Tidewater North"));
    let at_the_other = json!({ "list": "people", "scope": format!("club:{}", t.south), "dry_run": true });
    assert_eq!(one.post("/v1/list-exports", at_the_other).await.status, 403);
    assert_eq!(one.post("/v1/list-exports", json!({ "list": "unpaid" })).await.status, 403, "a list this person does not see");
    let looks = Browser::staff(&t.app, "looks@example.com", &[("Looks", None)]).await;
    assert_eq!(looks.post("/v1/list-exports", json!({ "list": "people" })).await.status, 403);
    assert_eq!((one.get("/v1/bulk").await.body, looks.get("/v1/bulk").await.body), (json!(["export"]), json!([])));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rights_are_read_again_when_the_file_is_written_and_when_it_is_opened(pool: PgPool) {
    let t = town(pool, 10).await;
    let one = Browser::staff(&t.app, "one@example.com", &[("Exports", None)]).await;
    let ask = json!({ "list": "people" });
    let (early, late) = (id(&made(&one, "/v1/list-exports", ask.clone(), 202).await["job_id"]), export(&t, &one, ask.clone()).await);
    // Nobody else sees it, whatever their role.
    assert_eq!(t.boss.get("/v1/jobs").await.body, json!([]));
    for path in ["", "/file"] {
        assert_eq!(t.boss.get(&format!("/v1/jobs/{late}{path}")).await.status, 404);
    }
    assert_eq!(t.boss.send("DELETE", &format!("/v1/jobs/{late}"), None, None).await.status, 404);
    assert_eq!(one.get(&format!("/v1/jobs/{late}/file")).await.status, 200);

    // From now on at one club only: the file that is there holds more, and the one to come holds less.
    let narrow = "UPDATE platform.role_grant SET clubs = ARRAY[$1] WHERE staff_user_id = (SELECT id FROM platform.staff_user WHERE email = 'one@example.com')";
    sqlx::query(narrow).bind(t.north).execute(&t.app.pool).await.unwrap();
    assert_eq!(one.get(&format!("/v1/jobs/{late}/file")).await.status, 403);
    run(&t, early).await;
    assert_eq!(lines(&one, early).await.len(), 6);

    let early = id(&made(&one, "/v1/list-exports", ask.clone(), 202).await["job_id"]);
    let off = id(&made(&one, "/v1/list-exports", ask, 202).await["job_id"]);
    sqlx::query("UPDATE platform.role SET permissions = ARRAY['people.read'] WHERE name = 'Exports'").execute(&t.app.pool).await.unwrap();
    run(&t, early).await;
    let its = job(&one, early).await;
    assert_eq!((&its["state"], &its["file"]), (&json!("failed"), &Value::Null), "{its}");
    assert!(its["problem"].as_str().is_some_and(|p| !p.contains("went wrong")), "{its}");
    sqlx::query("UPDATE platform.staff_user SET disabled_at = now() WHERE email = 'one@example.com'").execute(&t.app.pool).await.unwrap();
    run(&t, off).await;
    let (state, key): (String, Option<String>) =
        sqlx::query_as("SELECT state, object_key FROM platform.long_job WHERE id = $1").bind(off).fetch_one(&t.app.pool).await.unwrap();
    assert_eq!((state.as_str(), key), ("failed", None));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_is_gone_after_a_day(pool: PgPool) {
    let t = town(pool, 3).await;
    let asked = export(&t, &t.boss, json!({ "list": "people" })).await;
    let key = format!("exports/{asked}.csv");
    assert!(job(&t.boss, asked).await["fetched"] == false && t.app.files.get(&key).await.unwrap().is_some());
    lines(&t.boss, asked).await;
    assert_eq!(job(&t.boss, asked).await["fetched"], true);
    // The clock alone closes it, before anything has cleaned up.
    sqlx::query("UPDATE platform.long_job SET finished_at = now() - interval '25 hours'").execute(&t.app.pool).await.unwrap();
    assert_eq!(t.boss.get(&format!("/v1/jobs/{asked}/file")).await.status, 404);
    assert_eq!(t.boss.get("/v1/jobs").await.body, json!([]));
    harbor::long_jobs::carry_on(&program(&t.app).await).await.unwrap();
    assert_eq!(t.app.files.get(&key).await.unwrap(), None);
    sqlx::query("UPDATE platform.long_job SET finished_at = now() - interval '31 days'").execute(&t.app.pool).await.unwrap();
    harbor::long_jobs::tidy(&program(&t.app).await).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.long_job").fetch_one(&t.app.pool).await.unwrap();
    assert_eq!(left, 0);

    // Somebody can take it away sooner, and only once it is done.
    let waits = id(&made(&t.boss, "/v1/list-exports", json!({ "list": "people" }), 202).await["job_id"]);
    let remove = async |id: Uuid| t.boss.send("DELETE", &format!("/v1/jobs/{id}"), None, None).await.status;
    assert_eq!(remove(waits).await, 409);
    run(&t, waits).await;
    assert_eq!(remove(waits).await, 200);
    assert_eq!(t.app.files.get(&format!("exports/{waits}.csv")).await.unwrap(), None);
    assert_eq!(remove(waits).await, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_cut_off_is_begun_again_and_done_once(pool: PgPool) {
    let t = town(pool, 3).await;
    let asked = id(&made(&t.boss, "/v1/list-exports", json!({ "list": "people" }), 202).await["job_id"]);
    let set = async |sql: &'static str| sqlx::query(sql).execute(&t.app.pool).await.unwrap();
    // Somebody is at it, so a second notice does nothing.
    set("UPDATE platform.long_job SET state = 'running', tries = 1, started_at = now(), beat_at = now()").await;
    run(&t, asked).await;
    assert_eq!(job(&t.boss, asked).await["state"], "running");
    set("UPDATE platform.long_job SET beat_at = now() - interval '6 minutes'").await;
    run(&t, asked).await;
    run(&t, asked).await;
    assert_eq!(job(&t.boss, asked).await["state"], "done");
    let logged: Vec<Value> = sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'list.exported'").fetch_all(&t.app.pool).await.unwrap();
    assert_eq!(logged.len(), 1);
    assert_eq!((&logged[0]["count"], &logged[0]["list"]), (&json!(3), &json!("people")));

    let asked = id(&made(&t.boss, "/v1/list-exports", json!({ "list": "people", "search": "ada moss" }), 202).await["job_id"]);
    set("UPDATE platform.long_job SET state = 'running', tries = 3, started_at = now(), beat_at = now() - interval '6 minutes' WHERE state = 'waiting'").await;
    run(&t, asked).await;
    let its = job(&t.boss, asked).await;
    assert_eq!((&its["state"], &its["problem"]), (&json!("failed"), &json!("Harbor was interrupted several times. Ask for it again.")));

    let asked = export(&t, &t.boss, json!({ "list": "people", "search": "ada moss" })).await;
    let logged: Value = sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'list.exported' AND subject_id = $1")
        .bind(asked)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
    // Who somebody searched for stays out of a log that nobody can edit.
    assert!(logged["searched"] == true && !logged.to_string().contains("moss"), "{logged}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_about_people_needs_a_fresh_sign_in(pool: PgPool) {
    let t = town(pool, 3).await;
    let proved = async |minutes: i32| {
        sqlx::query("UPDATE platform.staff_session SET proved_at = now() - make_interval(mins => $1)").bind(minutes).execute(&t.app.pool).await.unwrap();
    };
    let (people, plans) = (export(&t, &t.boss, json!({ "list": "people" })).await, export(&t, &t.boss, json!({ "list": "prices" })).await);
    proved(11).await;
    for list in ["people", "unpaid", "staff", "instructors", "payments", "companies", "membership-changes"] {
        let ask = json!({ "list": list });
        let r = t.boss.post("/v1/list-exports", ask).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("prove_again")), "{list}");
        made(&t.boss, "/v1/list-exports", json!({ "list": list, "dry_run": true }), 200).await;
    }
    made(&t.boss, "/v1/list-exports", json!({ "list": "prices" }), 202).await;
    for what in ["file", "link"] {
        let r = t.boss.get(&format!("/v1/jobs/{people}/{what}")).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("prove_again")), "{what}");
        assert_eq!(t.boss.get(&format!("/v1/jobs/{plans}/{what}")).await.status, 200, "{what}");
    }
    assert_eq!(job(&t.boss, people).await["fetched"], false);
    proved(9).await;
    let link = t.boss.get(&format!("/v1/jobs/{people}/link")).await.body;
    assert_eq!(t.boss.get(link["url"].as_str().unwrap()).await.status, 200);
    // The address is no way around the question whose file it is.
    let other = Browser::staff(&t.app, "other@example.com", &[("Administrator", None)]).await;
    assert_eq!(other.get(&format!("/v1/jobs/{people}/link")).await.status, 404);
    let key = common::with_key(&t.app, harbor::auth::PERMISSIONS).await;
    for what in ["file", "link"] {
        assert_eq!(key.get(&format!("/v1/jobs/{people}/{what}")).await.status, 403, "{what}");
    }
}

/// Whoever runs one club exports that club, with what they may see there, also when they help out at another one.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_manager_exports_the_club_they_run_and_only_what_they_see_there(pool: PgPool) {
    let t = town(pool, 10).await;
    let runs = Browser::staff(&t.app, "runs@example.com", &[("Club manager", Some(vec![t.north])), ("Front desk", Some(vec![t.south]))]).await;
    assert_eq!(runs.get("/v1/people/page").await.body["total"]["count"], 10, "they see the members of both");
    let ask = json!({ "list": "people", "columns": ["name", "club", "owes"] });
    let mut look = ask.clone();
    look["dry_run"] = json!(true);
    let said = made(&runs, "/v1/list-exports", look.clone(), 200).await;
    assert_eq!((&said["rows"]["count"], &said["clubs_left_out"], &said["columns_left_out"]), (&json!(5), &json!(1), &json!([])));
    let file = export(&t, &runs, ask.clone()).await;
    let its = lines(&runs, file).await;
    assert_eq!(its[0], ["Name", "Number", "Club", "Owes", "Currency"][..]);
    let page = runs.get(&format!("/v1/people/page?scope=club:{}", t.north)).await.body;
    let names = |rows: Vec<String>| rows.into_iter().collect::<std::collections::BTreeSet<_>>();
    let seen = names(page["rows"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap().to_string()).collect());
    assert_eq!(names(its[1..].iter().map(|r| r[0].to_string()).collect()), seen);
    assert!(its[1..].iter().all(|r| &r[2] == "Tidewater North"));
    look["scope"] = json!(format!("club:{}", t.south));
    assert_eq!(runs.post("/v1/list-exports", look).await.status, 403, "the club where they only help");

    // Without the bills of the club, what somebody owes is not in the file either.
    sqlx::query("UPDATE platform.role SET permissions = array_remove(permissions, 'billing.read') WHERE name = 'Club manager'")
        .execute(&t.app.pool)
        .await
        .unwrap();
    let file = export(&t, &runs, ask).await;
    let its = lines(&runs, file).await;
    assert_eq!((its.len(), &its[0]), (6, &csv::StringRecord::from(vec!["Name", "Number", "Club"])));

    for role in ["Front desk", "Member services", "Finance", "Schedule manager", "Read only"] {
        let who = Browser::staff(&t.app, &format!("{}@example.com", role.to_lowercase().replace(' ', "-")), &[(role, None)]).await;
        // Finance decides about missed months, and takes no list out either.
        let many = if role == "Finance" { json!(["unbilled.bill", "unbilled.let-go"]) } else { json!([]) };
        assert_eq!(who.get("/v1/bulk").await.body, many, "{role}");
        assert_eq!(who.post("/v1/list-exports", json!({ "list": "people", "dry_run": true })).await.status, 403, "{role}");
    }
}

/// The lists of every club are still not everything: that is for whoever looks after the whole organization.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_manager_of_every_club_exports_lists_and_takes_no_copy_of_everything(pool: PgPool) {
    let t = town(pool, 4).await;
    let runs = Browser::staff(&t.app, "runs@example.com", &[("Club manager", None)]).await;
    assert_eq!(runs.get("/v1/session").await.body["has"], json!(["bulk", "views"]), "pages ask for both only when it says so, and members have no pages here");
    let look = made(&runs, "/v1/list-exports", json!({ "list": "people", "dry_run": true }), 200).await;
    assert_eq!((&look["rows"]["count"], &look["clubs_left_out"]), (&json!(4), &json!(0)));
    let copy = id(&t.boss.post("/v1/exports", json!({})).await.body["id"]);
    program(&t.app).await.run(Job::Export(copy), None).await.unwrap();
    let nobody = Uuid::nil();
    let changed = format!("/v1/moves/{nobody}/turns/{nobody}/changes.zip");
    let files = [format!("/v1/exports/{copy}"), format!("/v1/exports/{copy}/file"), format!("/v1/exports/{copy}/link")];
    assert_eq!(runs.post("/v1/exports", json!({})).await.status, 403);
    for path in files.iter().chain([&changed]) {
        assert_eq!(runs.get(path).await.status, 403, "{path}");
    }
    for path in &files {
        assert_eq!(t.boss.get(path).await.status, 200, "{path}");
    }
    assert_eq!(t.boss.get(&changed).await.status, 404, "there is no such move, and they may ask");
}

/// What somebody owes stays with whoever may read the bills, in a file as on the page.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_says_as_much_about_money_as_the_page(pool: PgPool) {
    let t = town(pool, 4).await;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Bills', ARRAY['billing.read'])").execute(&t.app.pool).await.unwrap();
    let one = Browser::staff(&t.app, "one@example.com", &[("Exports", None), ("Bills", Some(vec![t.north]))]).await;
    let look = made(&one, "/v1/list-exports", json!({ "list": "people", "columns": ["name", "owes"], "dry_run": true }), 200).await;
    assert_eq!((&look["rows"]["count"], &look["columns_left_out"]), (&json!(4), &json!(["Owes", "Currency"])));
    let its = export(&t, &one, json!({ "list": "people", "columns": ["name", "owes"] })).await;
    assert_eq!(lines(&one, its).await[0].iter().collect::<Vec<_>>(), ["Name", "Number"]);
    // Asked about money, the page and the file both hold only the club whose bills they read.
    let way = "owes:empty:yes";
    let page = one.get(&format!("/v1/people/page?where={way}")).await.body;
    let look = made(&one, "/v1/list-exports", json!({ "list": "people", "where": [way], "dry_run": true }), 200).await;
    assert_eq!((&look["rows"], &look["columns_left_out"]), (&page["total"], &json!([])));
    assert_eq!(page["total"]["count"], 2);
    let at_the_other = json!({ "list": "people", "where": [way], "scope": format!("club:{}", t.south), "dry_run": true });
    assert_eq!(one.post("/v1/list-exports", at_the_other).await.status, 422);
    assert_eq!(one.get(&format!("/v1/people/page?where={way}&scope=club:{}", t.south)).await.status, 403);
    let looks = Browser::staff(&t.app, "looks@example.com", &[("Exports", None)]).await;
    for ask in [json!({ "list": "people", "where": ["needs:any:way_to_pay"] }), json!({ "list": "people", "sort": "-owes" })] {
        assert_eq!(looks.post("/v1/list-exports", ask).await.status, 403);
    }
    // The bills of one club are in this file, so it closes with that permission.
    let file = export(&t, &one, json!({ "list": "people", "scope": format!("club:{}", t.north), "columns": ["name", "owes"] })).await;
    assert_eq!(one.get(&format!("/v1/jobs/{file}/file")).await.status, 200);
    sqlx::query("UPDATE platform.role SET permissions = '{}' WHERE name = 'Bills'").execute(&t.app.pool).await.unwrap();
    assert_eq!(one.get(&format!("/v1/jobs/{file}/file")).await.status, 403);
}

/// A company that owes stands in the file where it stands on the page, with nothing of what only a person has.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_file_of_who_owes_holds_the_companies_too(pool: PgPool) {
    let t = town(pool, 3).await;
    let (east, books) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater East', 'Europe/Madrid', 'EUR', 'ES')")
        .bind(east)
        .execute(&t.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO people.company (id, name, contact_email) VALUES ($1, 'Quayside Books', 'bills@quayside.example.com')")
        .bind(books)
        .execute(&t.app.pool)
        .await
        .unwrap();
    // Moss 3 owes in two currencies.
    for (person, club, currency, owes) in [
        (Some("Moss 1"), t.north, "USD", 4500),
        (None, t.north, "USD", 3500),
        (Some("Moss 3"), t.north, "USD", 3000),
        (Some("Moss 3"), east, "EUR", 1000),
        (Some("Moss 2"), east, "EUR", 2000),
    ] {
        let account = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO billing.account (id, person_id, company_id, club_id, currency) VALUES ($1, (SELECT id FROM people.person WHERE last_name = $2), CASE WHEN $2 IS NULL THEN $3 END, $4, $5)",
        )
        .bind(account)
        .bind(person)
        .bind(books)
        .bind(club)
        .bind(currency)
        .execute(&t.app.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO billing.owing (account_id, club_id, currency, person_id, company_id, open_minor)
             SELECT id, club_id, currency, person_id, company_id, $2 FROM billing.account WHERE id = $1",
        )
        .bind(account)
        .bind(owes)
        .execute(&t.app.pool)
        .await
        .unwrap();
    }

    let said = async |who: &Browser, more: Value| {
        let mut ask = json!({ "list": "unpaid", "dry_run": true });
        ask.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let look = made(who, "/v1/list-exports", ask.clone(), 200).await;
        ask["dry_run"] = json!(false);
        let file = export(&t, who, ask).await;
        let rows = lines(who, file).await;
        assert_eq!(look["rows"], json!({ "count": rows.len() - 1, "exact": true }), "as many as were said before");
        rows
    };
    for sort in ["-owes", "owes", "name", "-club"] {
        let page = t.boss.get(&format!("/v1/unpaid/page?sort={sort}")).await.body;
        let rows = said(&t.boss, json!({ "sort": sort })).await;
        let at = |title: &str| rows[0].iter().position(|c| c == title).unwrap();
        let on_page = page["rows"].as_array().unwrap().iter().map(|r| {
            let kind = if r["kind"] == "company" { "Company" } else { "Person" };
            [
                r["name"].as_str().unwrap().into(),
                kind.into(),
                format!("{:.2}", r["owes_minor"].as_i64().unwrap() as f64 / 100.0),
                r["currency"].as_str().unwrap().to_string(),
            ]
        });
        let in_file = rows[1..].iter().map(|r| ["Name", "Payer", "Owes", "Currency"].map(|title| r[at(title)].to_string()));
        assert_eq!(in_file.collect::<Vec<_>>(), on_page.collect::<Vec<_>>(), "{sort}");
        assert_eq!(rows.len(), 5, "{sort}");
        let company = rows.iter().find(|r| &r[at("Payer")] == "Company").unwrap();
        assert_eq!(["Name", "Owes", "Currency", "Email"].map(|title| &company[at(title)]), ["Quayside Books", "35.00", "USD", "bills@quayside.example.com"]);
        assert_eq!(["Number", "Phone", "Membership"].map(|title| &company[at(title)]), [""; 3]);
    }
    assert_eq!(
        said(&t.boss, json!({ "where": ["kind:any:company"], "columns": ["name"] })).await[1..],
        [csv::StringRecord::from(vec!["Quayside Books", "Company", ""])]
    );

    // Asked for what only people have, neither the view nor its file holds a company.
    made(&t.boss, "/v1/views", json!({ "list": "unpaid", "name": "No membership", "query": "where=status:any:none" }), 201).await;
    let view = t.boss.get("/v1/views?list=unpaid").await.body[0]["query"].as_str().unwrap().to_string();
    let page = t.boss.get(&format!("/v1/unpaid/page?{view}")).await.body;
    assert_eq!((&page["total"]["count"], page["rows"].as_array().unwrap().iter().all(|r| r["kind"] == "person")), (&json!(3), true));
    assert_eq!(said(&t.boss, json!({ "where": ["status:any:none"] })).await.len(), 4);

    // Whoever reads the bills of another club sees the company neither here nor there.
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Bills', ARRAY['billing.read', 'export.read'])").execute(&t.app.pool).await.unwrap();
    let one = Browser::staff(&t.app, "one@example.com", &[("Bills", Some(vec![east]))]).await;
    assert_eq!(one.get("/v1/unpaid/page").await.body["total"]["count"], 2);
    assert!(said(&one, json!({})).await.iter().all(|r| !r.iter().any(|c| c == "Quayside Books")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_sold_and_when_clubs_are_open_can_be_taken_out_too(pool: PgPool) {
    let t = town(pool, 1).await;
    let plan = Uuid::now_v7();
    for (item, kind, body) in [
        (plan, "plan", json!({ "name": "One Club", "billing_cadence": "monthly" })),
        (Uuid::now_v7(), "price", json!({ "product": plan, "amount": { "amount_minor": 12900, "currency": "USD" } })),
        (
            Uuid::now_v7(),
            "club_details",
            json!({ "clubs": [t.north], "phone": "(555) 010 0100", "hours": [{ "days": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"], "opens": "06:00", "closes": "22:00" }] }),
        ),
    ] {
        sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, $2)").bind(item).bind(kind).execute(&t.app.pool).await.unwrap();
        sqlx::query(
            "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, origin, written_by, published_by)
             VALUES (gen_random_uuid(), $1, 1, $2, $3, ARRAY(SELECT c::uuid FROM jsonb_array_elements_text(coalesce($3 -> 'clubs', '[]')) c), 'import', '[]', '{}')",
        )
        .bind(item)
        .bind(kind)
        .bind(body)
        .execute(&t.app.pool)
        .await
        .unwrap();
    }
    let file = async |ask: Value| {
        let its = lines(&t.boss, export(&t, &t.boss, ask).await).await;
        its.iter().map(|r| r.iter().map(String::from).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    let plans = file(json!({ "list": "content", "where": ["kind:any:plan"], "columns": ["name", "kind", "price", "club"] })).await;
    assert_eq!(plans, [["Name", "Type", "Price", "Currency", "Billed", "Clubs"], ["One Club", "Plan", "129.00", "USD", "Monthly", "All clubs"]]);
    let prices = file(json!({ "list": "prices", "columns": ["name", "highest", "missing"] })).await;
    assert_eq!(prices, [["Product", "Highest price", "Currency", "Clubs without a price"], ["One Club", "129.00", "USD", "0"]]);
    let hours = file(json!({ "list": "club-hours", "columns": ["name", "today", "phone"] })).await;
    assert_eq!(hours, [["Club", "Open today", "Phone"], ["Tidewater Foundry", "Not set", ""], ["Tidewater North", "06:00 to 22:00", "(555) 010 0100"]]);
}

/// A list that needs one of two more permissions needs it for its views and its files too, and until the file is opened.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn companies_are_taken_out_by_whoever_sees_their_page(pool: PgPool) {
    let t = town(pool, 1).await;
    let books = Uuid::now_v7();
    sqlx::query("INSERT INTO people.company (id, name, contact_name, contact_email) VALUES ($1, 'Quayside Books', 'Ines Reed', 'ines@quayside.example.com')")
        .bind(books)
        .execute(&t.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Bills', ARRAY['billing.read'])").execute(&t.app.pool).await.unwrap();
    let file = list_file(&t.app, &t.boss, json!({ "list": "companies" })).await;
    assert_eq!(file[0], ["Company", "Agreement", "From", "Until", "Contact", "Email", "People", "Memberships paid for"]);
    assert_eq!(file[1..], [["Quayside Books", "None", "", "", "Ines Reed", "ines@quayside.example.com", "0", "0"]]);

    let one = Browser::staff(&t.app, "one@example.com", &[("Exports", None), ("Bills", Some(vec![t.north]))]).await;
    let ask = json!({ "list": "companies" });
    let mine = export(&t, &one, ask.clone()).await;
    assert_eq!((lines(&one, mine).await.len(), &job(&one, mine).await["clubs_left_out"]), (2, &json!(0)));
    let listed = async |who: &Browser| who.get("/v1/session").await.body["lists"].clone();
    assert_eq!(listed(&one).await, json!(["people", "unpaid", "invoices", "payments", "companies", "billing/clubs"]));
    sqlx::query("UPDATE platform.role SET permissions = '{}' WHERE name = 'Bills'").execute(&t.app.pool).await.unwrap();
    assert_eq!(one.get(&format!("/v1/jobs/{mine}/file")).await.status, 403);
    assert_eq!((one.get("/v1/views?list=companies").await.status.as_u16(), one.post("/v1/list-exports", ask).await.status.as_u16()), (403, 403));
    assert_eq!(listed(&one).await, json!(["people"]));
    let key = common::with_key(&t.app, harbor::auth::PERMISSIONS).await;
    assert_eq!(key.get("/v1/session").await.body["lists"], json!([]));
}

/// The pages that are lists and keep no views and write no file, and why.
const NEITHER: &[(&str, &str)] = &[
    ("clubs", "one row for each club, with numbers that need several permissions"),
    ("desk/sales", "what a club takes in is not for the desk to add up"),
    ("rules", "a rule is one sentence with its limits, and a row of a file would leave some of them out"),
];

#[test]
fn every_page_that_is_a_list_has_views_and_a_file_or_says_why_not() {
    fn read(folder: &std::path::Path, out: &mut Vec<String>) {
        for path in whole(folder) {
            if path.is_dir() {
                read(&path, out);
            } else if path.extension().is_some_and(|e| e == "tsx") {
                out.push(std::fs::read_to_string(path).unwrap());
            }
        }
    }
    let mut files = Vec::new();
    read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/pages"), &mut files);
    let mut pages: Vec<&str> = files
        .iter()
        .flat_map(|text| text.split("<ListPage<").skip(1))
        .map(|page| page.split_once(" list=\"").and_then(|(_, rest)| rest.split_once('"')).expect("a page names its list").0)
        .collect();
    pages.sort_unstable();
    let mut known: Vec<&str> = harbor::list_kinds::KINDS.iter().map(|k| (k.list)().name).chain(NEITHER.iter().map(|n| n.0)).collect();
    known.sort_unstable();
    assert_eq!(pages, known);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_program_cannot_take_a_list_out(pool: PgPool) {
    let t = town(pool, 1).await;
    let key = common::with_key(&t.app, harbor::auth::PERMISSIONS).await.with("idempotency-key", "one");
    for body in [json!({ "list": "people" }), json!({ "list": "people", "dry_run": true })] {
        assert_eq!(key.send("POST", "/v1/list-exports", Some(body)).await.status, 403);
    }
    assert_eq!(key.get("/v1/bulk").await.body, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_view_is_ones_own_until_somebody_shares_it(pool: PgPool) {
    let t = town(pool, 1).await;
    let (one, two) = (Browser::staff(&t.app, "one@example.com", &[("Looks", None)]).await, Browser::staff(&t.app, "two@example.com", &[("Looks", None)]).await);
    let ask = json!({ "list": "people", "name": " Frozen ", "query": "?where=status:any:frozen&sort=name&scope=club:x&limit=5".trim_start_matches('?') });
    let mine = made(&one, "/v1/views", ask.clone(), 201).await;
    assert_eq!(
        (&mine["name"], &mine["query"], &mine["mine"], &mine["shared"]),
        (&json!("Frozen"), &json!("where=status%3Aany%3Afrozen&sort=name"), &json!(true), &json!(false))
    );
    assert_eq!(one.post("/v1/views", json!({ "list": "people", "name": "frozen", "query": "" })).await.status, 409);
    made(&two, "/v1/views", ask, 201).await;
    let all = async |who: &Browser| who.get("/v1/views?list=people").await.body.as_array().unwrap().len();
    assert_eq!((all(&one).await, all(&two).await, all(&t.boss).await), (1, 1, 0));
    let path = format!("/v1/views/{}", mine["id"].as_str().unwrap());
    let patch = async |who: &Browser, version: i64, body: Value| who.send("PATCH", &path, Some(version), Some(body)).await;
    assert_eq!(patch(&two, 1, json!({ "name": "X" })).await.status, 404);
    assert_eq!(two.send("DELETE", &path, None, None).await.status, 404);
    assert_eq!(patch(&one, 1, json!({ "shared": true })).await.status, 403);
    assert_eq!(one.post("/v1/views", json!({ "list": "people", "name": "Y", "shared": true, "query": "" })).await.status, 403);
    assert_eq!(patch(&one, 1, json!({ "name": "Asleep" })).await.body["name"], "Asleep");
    assert_eq!(patch(&one, 1, json!({ "name": "Again" })).await.status, 412);

    let shared = made(&t.boss, "/v1/views", json!({ "list": "people", "name": "Owing", "shared": true, "query": "where=owes:empty:no" }), 201).await;
    let path = format!("/v1/views/{}", shared["id"].as_str().unwrap());
    assert_eq!((all(&one).await, all(&two).await, all(&t.boss).await), (2, 2, 1));
    assert_eq!(one.send("PATCH", &path, Some(1), Some(json!({ "name": "X" }))).await.status, 403);
    assert_eq!(one.send("DELETE", &path, None, None).await.status, 403);
    assert_eq!(t.boss.send("DELETE", &path, None, None).await.status, 200);
    assert_eq!(all(&one).await, 1);
    let logged: Vec<String> =
        sqlx::query_scalar("SELECT action FROM platform.audit_log WHERE action LIKE 'view.%' ORDER BY id").fetch_all(&t.app.pool).await.unwrap();
    assert_eq!(logged, ["view.saved", "view.saved", "view.changed", "view.saved", "view.removed"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_view_answers_with_what_somebody_may_still_ask(pool: PgPool) {
    let t = town(pool, 1).await;
    for query in ["where=nothing:any:x", "sort=nothing", "where=age:over:many"] {
        assert_eq!(t.boss.post("/v1/views", json!({ "list": "people", "name": "X", "query": query })).await.status, 422, "{query}");
    }
    assert_eq!(t.boss.post("/v1/views", json!({ "list": "nothing", "name": "X", "query": "" })).await.status, 422);
    let query = format!("where=club_id:any:{},{}&where=status:any:frozen", t.north, t.south);
    made(&t.boss, "/v1/views", json!({ "list": "people", "name": "Both", "shared": true, "query": query }), 201).await;
    made(
        &t.boss,
        "/v1/views",
        json!({ "list": "content", "name": "Most", "shared": true, "query": "where=billed:over:100&where=currency:any:USD&sort=-billed" }),
        201,
    )
    .await;
    let one = Browser::staff(&t.app, "one@example.com", &[("Looks", Some(vec![t.north]))]).await;
    let read = async |who: &Browser, list: &str| who.get(&format!("/v1/views?list={list}")).await.body[0].clone();
    let (whole, less) = (read(&t.boss, "people").await, read(&one, "people").await);
    assert_eq!(whole["left_out"], json!([]));
    assert_eq!(less["left_out"], json!(["club_id"]));
    assert_eq!(less["query"], format!("where=club_id%3Aany%3A{}&where=status%3Aany%3Afrozen", t.north));
    // What a plan brings in is for people who see the billing.
    let less = read(&one, "content").await;
    assert_eq!((&less["query"], &less["left_out"]), (&json!("where=currency%3Aany%3AUSD"), &json!(["billed"])));
    let hidden = made(&t.boss, "/v1/views", json!({ "list": "unpaid", "name": "All", "shared": true, "query": "" }), 201).await;
    assert_eq!(one.get("/v1/views?list=unpaid").await.status, 403);
    assert_eq!(one.send("DELETE", &format!("/v1/views/{}", hidden["id"].as_str().unwrap()), None, None).await.status, 404);
}
