//! Every long list and picker on a large organization, against the clock.
//!
//! `HARBOR_LARGE` is the address of a database filled with `harbor demo --large`, or of an empty one, which is filled first:
//! `cargo test --test large -- --ignored --nocapture`
//! `HARBOR_LARGE_ONLY=payments` asks only what has that word in it.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::{Duration, Instant};

use common::{Browser, app};
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

/// Nobody waits longer for a list or for names to choose from, 95 times of 100.
const AT_MOST: u128 = 300;
const TIMES: usize = 20;

/// What a page asks, for somebody at every club and somebody at one. `theirs` is where they may change something.
async fn questions(pool: &PgPool, theirs: &[Uuid]) -> Vec<String> {
    let club: Uuid =
        sqlx::query_scalar("SELECT club_id FROM bookings.instructor_club WHERE live GROUP BY 1 ORDER BY count(*) DESC LIMIT 1").fetch_one(pool).await.unwrap();
    let activity: Uuid =
        sqlx::query_scalar("SELECT id FROM bookings.activity WHERE qualification_id IS NOT NULL ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    let qualification: Uuid = sqlx::query_scalar("SELECT qualification_id FROM bookings.activity WHERE id = $1").bind(activity).fetch_one(pool).await.unwrap();
    // The largest there is around this club.
    let region: Uuid = sqlx::query_scalar(
        "SELECT id FROM platform.region WHERE platform.region_clubs(id) @> ARRAY[$1] ORDER BY cardinality(platform.region_clubs(id)) DESC LIMIT 1",
    )
    .bind(club)
    .fetch_one(pool)
    .await
    .unwrap();
    let role: Uuid = sqlx::query_scalar("SELECT id FROM platform.role WHERE name = 'Front desk'").fetch_one(pool).await.unwrap();
    let directory: Uuid = sqlx::query_scalar("SELECT id FROM platform.sign_in_provider WHERE on_at IS NOT NULL").fetch_one(pool).await.unwrap();
    let long_ago = chrono::Utc::now().date_naive() - chrono::Duration::days(90);
    let hour = format!("{}T18:00", chrono::Utc::now().date_naive() + chrono::Duration::days(1));
    let plan: Uuid = sqlx::query_scalar("SELECT id FROM catalog.plan ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    let company: Uuid = sqlx::query_scalar("SELECT id FROM people.company ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    let mut all = Vec::new();
    for (list, asks) in [
        (
            "staff",
            vec![
                String::new(),
                "sort=-name".into(),
                "sort=-last_seen,name".into(),
                "search=moss".into(),
                "search=m".into(),
                "starts=m".into(),
                format!("scope=club:{club}"),
                format!("where=role_id:any:{role}&where=status:any:active"),
                "where=can:any:billing.refund".into(),
                format!("scope=club:{club}&where=can:any:bookings.write"),
                format!("where=signs_in:any:{directory}"),
                "where=signs_in:any:password".into(),
                "where=waits_for_directory:is:yes".into(),
                "where=only_password:is:yes".into(),
                "where=status:any:invited".into(),
                format!("where=status:any:active&where=last_seen:to:{long_ago}&sort=last_seen"),
                format!("scope=region:{region}"),
                format!("scope=region:{region}&where=can:any:bookings.write"),
                format!("where=region_id:any:{region}"),
            ],
        ),
        (
            "instructors",
            vec![
                String::new(),
                "sort=-name".into(),
                "search=moss".into(),
                "starts=m".into(),
                format!("scope=club:{club}"),
                format!("where=qualification_id:any:{qualification}"),
                format!("scope=region:{region}"),
                format!("where=region_id:any:{region}"),
            ],
        ),
        (
            "people",
            vec![
                String::new(),
                "sort=-name".into(),
                "sort=-owes".into(),
                "sort=-joined".into(),
                "sort=age".into(),
                "search=moss".into(),
                "search=ada%20moss".into(),
                "search=member4711%40".into(),
                "search=555%20004%204711".into(),
                "search=mo".into(),
                "search=xq".into(),
                "starts=m".into(),
                format!("scope=club:{club}"),
                format!("scope=club:{club}&sort=-owes"),
                format!("scope=club:{club}&search=moss"),
                format!("scope=region:{region}"),
                format!("scope=region:{region}&sort=-owes"),
                format!("scope=region:{region}&search=moss"),
                format!("where=region_id:any:{region}"),
                format!("where=plan_id:any:{plan}"),
                format!("where=company_id:any:{company}"),
                "where=status:any:frozen".into(),
                "where=status:any:leaving".into(),
                "where=owes:empty:no".into(),
                "where=owes:over:9000&where=currency:any:USD".into(),
                "where=needs:empty:no".into(),
                "where=needs:any:guardian".into(),
                "where=needs:any:nobody_covered".into(),
                "where=needs:any:no_end".into(),
                "where=age:under:18&where=status:any:active".into(),
                "where=joined:from:2025-01-01&where=joined:to:2025-01-31".into(),
            ],
        ),
        (
            "unpaid",
            vec![
                String::new(),
                "sort=-late_days".into(),
                "sort=club,name".into(),
                "where=late_days:over:60".into(),
                "where=why:any:no_method,closed".into(),
                "search=moss".into(),
                format!("scope=club:{club}"),
                format!("scope=region:{region}"),
            ],
        ),
        (
            "invoices",
            vec![
                String::new(),
                "where=status:any:paid".into(),
                "where=status:any:written_off".into(),
                "where=status:any:open,overdue".into(),
                "where=status:any:overdue&sort=due_on".into(),
                "search=moss".into(),
                format!("scope=club:{club}"),
                format!("scope=club:{club}&where=status:any:paid"),
            ],
        ),
        (
            "membership-changes",
            vec![
                String::new(),
                "sort=name".into(),
                "where=kind:any:cancel".into(),
                "search=moss".into(),
                format!("scope=club:{club}"),
                format!("scope=region:{region}"),
            ],
        ),
        ("price-increases", vec![String::new(), "sort=name".into(), "where=status:any:planned".into(), "search=swim".into(), format!("scope=club:{club}")]),
        (
            "desk/entries",
            vec![String::new(), "where=reason:any:owes".into(), "search=moss".into(), format!("scope=club:{club}"), format!("scope=region:{region}")],
        ),
        ("stock", vec![String::new(), "search=towel%2077".into(), format!("scope=club:{club}"), format!("scope=region:{region}")]),
        ("plans", vec![String::new(), "sort=-members".into(), "sort=-billed".into(), "search=swim".into(), format!("scope=club:{club}")]),
        (
            "billing/clubs",
            vec![
                "limit=25".into(),
                "limit=25&sort=-to_match,name".into(),
                "limit=25&sort=-missing,name".into(),
                "limit=25&where=not_billed:empty:no&sort=-not_billed,name".into(),
                "limit=25&search=har".into(),
                "limit=25&where=waits:empty:no".into(),
                format!("scope=club:{club}"),
            ],
        ),
    ] {
        for ask in asks {
            all.push(format!("/v1/{list}/page?{ask}"));
            if !ask.contains("starts=") {
                all.push(format!("/v1/{list}/marks?{ask}"));
            }
        }
    }
    for (list, filter) in
        [("people", "status:any:frozen"), ("people", "needs:any:nobody_covered"), ("unpaid", "late_days:over:60"), ("staff", "status:any:active")]
    {
        for body in [
            serde_json::json!({ "list": list, "dry_run": true }),
            serde_json::json!({ "list": list, "where": [filter], "dry_run": true }),
            serde_json::json!({ "list": list, "scope": format!("club:{club}"), "dry_run": true }),
        ] {
            all.push(format!("/v1/list-exports {body}"));
        }
        all.push(format!("/v1/views?list={list}"));
    }
    let closed = serde_json::json!({ "on": "2099-12-24", "closed": true });
    if !theirs.is_empty() {
        all.push(format!("/v1/bulk/club-hours.day {}", serde_json::json!({ "select": { "ids": theirs }, "set": closed, "dry_run": true })));
    }
    all.push("/v1/jobs".into());
    for ask in [
        "staff?".into(),
        "staff?search=mo".into(),
        format!("staff?search=mo&scope=club:{club}"),
        "people?".into(),
        "people?search=mo".into(),
        "people?search=ada%20moss".into(),
        format!("people?search=moss&scope=club:{club}"),
        "plans?search=swim".into(),
        "clubs?search=har".into(),
        "regions?".into(),
        "companies?search=lab".into(),
        "coaches?".into(),
        "coaches?search=mo".into(),
        format!("coaches?club_id={club}"),
        format!("coaches?club_id={club}&activity_id={activity}&starts_local={hour}&minutes=60"),
        format!("coaches?club_id={club}&activity_id={activity}&starts_local={hour}&minutes=60&search=mo"),
    ] {
        all.push(format!("/v1/find/{ask}"));
    }
    all.extend(["/v1/regions", "/v1/clubs", "/v1/session"].map(String::from));
    all.extend(["", "?search=moss", "?search=mo", "?search=555%20004%204711"].map(|ask| format!("/v1/people{ask}")));
    for standing in
        ["active", "frozen", "pending", "ended", "none", "owes", "ending_soon", "no_payment_method", "no_guardian", "nobody_covered", "endless_freeze"]
    {
        all.push(format!("/v1/people?standing={standing}"));
        all.push(format!("/v1/people?standing={standing}&club_id={club}"));
    }
    all.extend(payments(pool).await);
    let only = std::env::var("HARBOR_LARGE_ONLY").unwrap_or_default();
    all.retain(|ask| ask.contains(&only));
    all
}

/// The payments of all clubs, of the club with the most, of one with a few, and of one that has had none for the longest time.
async fn payments(pool: &PgPool) -> Vec<String> {
    let clubs = paying_clubs(pool).await;
    let long_ago = chrono::Utc::now().date_naive() - chrono::Duration::days(730);
    let mut asks: Vec<String> = [
        "",
        "sort=on",
        "where=status:any:paid",
        "where=status:any:refunded",
        "where=status:any:taken_back",
        "where=status:any:declined",
        "where=status:any:open",
        "where=status:any:look",
        "where=how:any:check",
        "where=status:any:paid&where=how:any:check",
        "where=status:any:declined&where=how:any:bank",
        "where=amount:over:32000&where=currency:any:USD",
        "search=moss",
        "search=ada%20moss",
        "search=129.99",
        "search=4242",
        "search=moss%20129.99",
        "where=status:any:paid&search=moss",
    ]
    .map(String::from)
    .to_vec();
    asks.extend(["paid", "declined", "look"].map(|s| format!("where=status:any:{s}&where=on:to:{long_ago}")));
    asks.push(format!("where=on:from:{long_ago}"));
    let mut all: Vec<String> = asks.iter().flat_map(|ask| [format!("/v1/payments/page?{ask}"), format!("/v1/payments/marks?{ask}")]).collect();
    for club in clubs {
        all.push(format!("/v1/payments/page?scope=club:{club}"));
        all.push(format!("/v1/payments/page?scope=club:{club}&where=status:any:paid"));
        all.push(format!("/v1/payments?club_id={club}"));
        all.push(format!("/v1/payments?club_id={club}&state=look"));
    }
    all.extend(["/v1/payments?", "/v1/payments?state=look"].map(String::from));
    all
}

async fn paying_clubs(pool: &PgPool) -> [Uuid; 3] {
    let clubs: Vec<(Uuid, i64)> = sqlx::query_as("SELECT club_id, count(*) FROM billing.payment GROUP BY 1 ORDER BY 2").fetch_all(pool).await.unwrap();
    let old = sqlx::query_scalar("SELECT c.id FROM platform.club c CROSS JOIN LATERAL (SELECT max(created_at) AS last FROM billing.payment WHERE club_id = c.id) p ORDER BY p.last LIMIT 1")
        .fetch_one(pool)
        .await
        .unwrap();
    [clubs[clubs.len() - 1].0, clubs[0].0, old]
}

/// The large organization, which is filled first where there is none.
async fn large() -> PgPool {
    let address = std::env::var("HARBOR_LARGE").expect("HARBOR_LARGE is the address of a large organization");
    // The database says the plan of whatever takes too long.
    let _ = tracing_subscriber::fmt().with_env_filter("off,sqlx::postgres::notice=trace").with_test_writer().try_init();
    let pool = PgPoolOptions::new()
        .after_connect(|db, _| {
            Box::pin(async move {
                let plans = format!(
                    "LOAD 'auto_explain'; SET auto_explain.log_min_duration = {AT_MOST}; SET auto_explain.log_analyze = on; SET auto_explain.log_timing = off;
                     SET auto_explain.log_buffers = on; SET client_min_messages = log"
                );
                sqlx::raw_sql(sqlx::AssertSqlSafe(plans)).execute(db).await.map(|_| ())
            })
        })
        .connect_with(address.parse::<PgConnectOptions>().unwrap().options(harbor::db::FOR_LISTS))
        .await
        .unwrap();
    harbor::db::migrate(&pool).await.unwrap();
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM platform.club)").fetch_one(&pool).await.unwrap() {
        let from = Instant::now();
        harbor::demo::large(&pool, 1_000_000).await.unwrap();
        println!("filled in {} seconds", from.elapsed().as_secs());
    }
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM access.entry)").fetch_one(&pool).await.unwrap() {
        sqlx::raw_sql(MORE).execute(&pool).await.unwrap();
    }
    pool
}

/// 200,000 rows for each list that the large organization has none for. What follows from a row is not worked out.
const MORE: &str = r#"
BEGIN;
SET LOCAL session_replication_role = replica;
INSERT INTO memberships.membership_change (id, membership_id, number, kind, effective_on, details, reason, state, made_by)
  SELECT gen_random_uuid(), id, 1, CASE n % 2 WHEN 0 THEN 'freeze' ELSE 'cancel' END, platform.today(club_id) + 2 + n::int % 60,
    CASE n % 2 WHEN 0 THEN jsonb_build_object('what', 'freeze', 'until', platform.today(club_id) + 92 + n::int % 60, 'code', 'travel', 'fee_minor', 0, 'extends', false, 'note', NULL)
      ELSE jsonb_build_object('what', 'cancel', 'asked_on', platform.today(club_id)) END, 'Asked at the desk', 'scheduled', '{"kind": "staff", "name": "Jo Ek"}'
  FROM (SELECT id, club_id, row_number() OVER (ORDER BY id) AS n FROM memberships.membership WHERE state = 'active' AND ends_on IS NULL LIMIT 200000) m;
INSERT INTO memberships.price_increase (id, plan_id, club_id, effective_on, how, amount, own_prices, reason, state, made_by, created_at)
  SELECT gen_random_uuid(), p.ids[1 + n % cardinality(p.ids)], c.ids[1 + n % cardinality(c.ids)], platform.today(NULL) + n % 700 - 350, 'by', 500, false, 'New prices for the year',
    CASE n % 5 WHEN 0 THEN 'draft' ELSE 'done' END, '{"kind": "staff", "name": "Jo Ek"}', now() - n * interval '5 minutes'
  FROM generate_series(1, 200000) n, (SELECT array_agg(id ORDER BY id) AS ids FROM catalog.plan) p, (SELECT array_agg(id ORDER BY id) AS ids FROM platform.club) c;
INSERT INTO access.entry (id, club_id, person_id, let_in, how, reason, words, actor, happened_at)
  SELECT gen_random_uuid(), home_club_id, id, n % 20 <> 0, 'card', CASE n % 20 WHEN 0 THEN 'owes' ELSE 'ok' END, CASE n % 20 WHEN 0 THEN 'Please see the front desk' ELSE 'Come in' END,
    '{"kind": "staff", "name": "Jo Ek"}', now() - n * interval '7 seconds'
  FROM (SELECT id, home_club_id, row_number() OVER (ORDER BY id) AS n FROM people.person WHERE home_club_id IS NOT NULL LIMIT 200000) p;
INSERT INTO desk.item (id, name, category) SELECT gen_random_uuid(), 'Towel ' || n, (ARRAY['Towels', 'Drinks', 'Balls'])[1 + n % 3] FROM generate_series(1, 800) n;
INSERT INTO desk.item_club (item_id, club_id, price_minor, currency, on_hand, low_at)
  SELECT i.id, c.id, 500, c.currency, (random() * 40)::int, 5 FROM desk.item i CROSS JOIN platform.club c;
COMMIT;
ANALYZE memberships.membership_change, memberships.price_increase, access.entry, desk.item, desk.item_club;
"#;

/// All members in one file, within the time that longer work has. What it takes in memory is seen from outside, with `/usr/bin/time`.
#[tokio::test]
#[ignore = "needs a large organization"]
async fn a_file_of_every_member_is_written_in_time() {
    let pool = large().await;
    let app = app(pool.clone());
    let who = Browser::staff(&app, "large.everywhere@example.com", &[("Administrator", None)]).await;
    let asked = who.post("/v1/list-exports", serde_json::json!({ "list": "people", "sort": "-owes" })).await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    let id: Uuid = asked.body["job_id"].as_str().unwrap().parse().unwrap();
    let from = Instant::now();
    app.run(harbor::app::Job::Long(id), None).await.unwrap();
    let took = from.elapsed().as_secs();
    let job = who.get(&format!("/v1/jobs/{id}")).await.body;
    println!("{took} seconds: {job}");
    let there: i64 = sqlx::query_scalar("SELECT count(*) FROM people.person WHERE merged_into IS NULL").fetch_one(&pool).await.unwrap();
    assert_eq!((&job["state"], job["done"].as_i64()), (&serde_json::json!("done"), Some(there)));
    assert!(took < 600, "{took} seconds");
}

/// Every other list in one file. A list without a row says nothing about the time.
#[tokio::test]
#[ignore = "needs a large organization"]
async fn a_file_of_each_other_list_is_written_in_time() {
    let pool = large().await;
    let app = app(pool.clone());
    let who = Browser::staff(&app, "large.everywhere@example.com", &[("Administrator", None)]).await;
    for list in ["payments", "invoices", "unpaid", "companies", "staff", "membership-changes", "price-increases", "desk/entries", "stock"] {
        let asked = who.post("/v1/list-exports", serde_json::json!({ "list": list })).await;
        assert_eq!(asked.status, 202, "{list}: {}", asked.body);
        let id: Uuid = asked.body["job_id"].as_str().unwrap().parse().unwrap();
        let from = Instant::now();
        app.run(harbor::app::Job::Long(id), None).await.unwrap();
        let took = from.elapsed().as_secs();
        let job = who.get(&format!("/v1/jobs/{id}")).await.body;
        println!("{took:>5} seconds  {:>8} rows  {list}", job["done"]);
        assert!(job["state"] == "done" && job["done"].as_i64() > Some(0), "{list}: {job}");
        assert!(took < 600, "{list}: {took} seconds");
    }
}

#[tokio::test]
#[ignore = "needs a large organization"]
async fn every_list_answers_in_time() {
    let pool = large().await;
    let app = app(pool.clone());
    let [all_clubs, own_club, own_country] = ["everywhere", "one.club", "country"].map(|who| format!("large.{who}@example.com"));
    let everywhere = Browser::staff(&app, &all_clubs, &[("Administrator", None)]).await;
    let club: Uuid =
        sqlx::query_scalar("SELECT club_id FROM bookings.instructor_club WHERE live GROUP BY 1 ORDER BY count(*) DESC LIMIT 1").fetch_one(&pool).await.unwrap();
    let one = Browser::staff(&app, &own_club, &[("Administrator", Some(vec![club]))]).await;
    let country = Browser::staff(&app, &own_country, &[]).await;
    sqlx::query(
        "INSERT INTO platform.role_over (staff_user_id, role_id, region_id) SELECT u.id, r.id, g.id FROM platform.staff_user u, platform.role r, platform.region g
         WHERE u.email = 'large.country@example.com' AND r.name = 'Club manager' AND g.name = 'United States' ON CONFLICT DO NOTHING",
    )
    .execute(&pool)
    .await
    .unwrap();
    let [large, small, old] = paying_clubs(&pool).await;
    let all: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.club").fetch_all(&pool).await.unwrap();
    // Where there is no list of plans, nothing is asked of it.
    let plans = everywhere.get("/v1/plans/page?").await.status != 404;
    // Another club than their own is refused.
    let refused =
        |ask: &str, clubs: &[Uuid]| ["scope=club:", "club_id="].iter().any(|at| ask.contains(at)) && !clubs.iter().any(|club| ask.contains(&club.to_string()));
    let there: Vec<Uuid> =
        sqlx::query_scalar("SELECT unnest(platform.region_clubs(id)) FROM platform.region WHERE name = 'United States'").fetch_all(&pool).await.unwrap();
    let mut people = Vec::new();
    for (who, email, name, clubs) in
        [(everywhere, all_clubs, "everywhere", all), (one, own_club, "one club", vec![club]), (country, own_country, "a country", there)]
    {
        // The opening hours are not for whoever manages the clubs of a country.
        let mut asks = questions(&pool, if name == "a country" { &[] } else { &clubs }).await;
        asks.retain(|ask| (plans || !ask.starts_with("/v1/plans/")) && !(ask.starts_with("/v1/payments") && refused(ask, &clubs)));
        people.push((who, email, name, asks));
    }
    if !plans {
        println!("left out: there is no list of plans here, so nothing is asked of it");
    }
    for (clubs, name) in [(vec![large], "large club"), (vec![small], "small club"), (vec![old], "old club"), (vec![small, old], "two clubs")] {
        let email = format!("{}@example.com", name.replace(' ', "."));
        let who = Browser::staff(&app, &email, &[("Club manager", Some(clubs.clone()))]).await;
        let mut asks = payments(&pool).await;
        asks.retain(|ask| !refused(ask, &clubs));
        people.push((who, email, name, asks));
    }
    let mut slow = Vec::new();
    for (who, email, name, mut asks) in people {
        // Whoever waited long for their turn is signed out by then.
        who.link(&email).await;
        if name == "one club" {
            asks.retain(|ask| !ask.contains("/payments"));
        }
        // The last page is asked for from the last mark, as when somebody pulls the bar all the way down.
        if asks.iter().any(|ask| ask == "/v1/payments/page?") {
            let marks = who.get("/v1/payments/marks?").await;
            assert_eq!(marks.status, 200, "{name}: {}", marks.body);
            if let Some(last) = marks.body["marks"].as_array().unwrap().last().and_then(|m| m["after"].as_str()) {
                asks.push(format!("/v1/payments/page?after={last}"));
            }
        }
        // Setting Harbor up is for administrators only.
        if name == "everywhere" {
            asks.push("/v1/setup".into());
        }
        for ask in asks {
            // The first time also reads from the disk and prepares the question.
            let mut took = Vec::new();
            for _ in 0..=TIMES {
                let from = Instant::now();
                let r = match ask.split_once(' ') {
                    Some((path, body)) => who.post(path, serde_json::from_str(body).unwrap()).await,
                    None => who.get(&ask).await,
                };
                assert_eq!(r.status, 200, "{ask}: {}", r.body);
                took.push(from.elapsed().as_millis());
            }
            let first = took.remove(0);
            took.sort_unstable();
            let (usual, most) = (took[TIMES / 2], took[TIMES * 95 / 100 - 1]);
            println!("{first:>5} {most:>5} ms {usual:>5} ms  {name}  {ask}");
            if most > AT_MOST {
                slow.push(format!("{most} ms, {name}: {ask}"));
            }
        }
    }
    assert!(slow.is_empty(), "slower than {AT_MOST} ms:\n{}", slow.join("\n"));
}

#[tokio::test]
#[ignore = "needs a large organization"]
async fn the_page_over_all_clubs_says_what_every_line_of_the_books_says() {
    let pool = large().await;
    let app = app(pool.clone());
    let everywhere = Browser::staff(&app, "large.everywhere@example.com", &[("Administrator", None)]).await;
    let slow: Vec<Value> = sqlx::query_scalar(include_str!("billing_help/every_club.sql")).bind(None::<Vec<Uuid>>).fetch_all(&pool).await.unwrap();
    let all = everywhere.get("/v1/billing/clubs").await.body;
    let all = all.as_array().unwrap();
    assert_eq!(all.len(), slow.len());
    for (line, slow) in all.iter().zip(&slow) {
        for (name, value) in slow.as_object().unwrap() {
            assert_eq!(&line[name], value, "{name} of {}", line["club"]);
        }
    }
}

#[tokio::test]
#[ignore = "needs a large organization"]
async fn the_books_are_read_only_for_whoever_asks() {
    let pool = large().await;
    let app = app(pool.clone());
    let everywhere = Browser::staff(&app, "large.everywhere@example.com", &[("Administrator", None)]).await;
    let club: Uuid = sqlx::query_scalar("SELECT club_id FROM billing.payment GROUP BY 1 ORDER BY count(*) DESC LIMIT 1").fetch_one(&pool).await.unwrap();
    // Whoever reads a line of the books waits as long as this holds them.
    let mut held = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE billing.ledger_entry IN ACCESS EXCLUSIVE MODE").execute(&mut *held).await.unwrap();
    for ask in ["/v1/billing/clubs".into(), format!("/v1/billing?club_id={club}")] {
        let r = tokio::time::timeout(Duration::from_secs(10), everywhere.get(&ask)).await.unwrap_or_else(|_| panic!("{ask} reads the books"));
        assert_eq!(r.status, 200, "{ask}: {}", r.body);
    }
    let sums = format!("/v1/billing?club_id={club}&sums=true");
    assert!(tokio::time::timeout(Duration::from_secs(2), everywhere.get(&sums)).await.is_err(), "the sums come from the books");
    held.rollback().await.unwrap();
    assert!(everywhere.get(&sums).await.body["sums"]["on_the_way_minor"].is_i64());
}
