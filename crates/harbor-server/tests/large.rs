//! Every long list and picker on a large organization, against the clock.
//!
//! `HARBOR_LARGE` is the address of a database filled with `src/demo_large.sql`:
//! `cargo test --test large -- --ignored --nocapture`
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Instant;

use common::{Browser, app};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

/// Nobody waits longer for a list or for names to choose from.
const AT_MOST: u128 = 300;

/// What a page asks, for somebody at every club and somebody at one.
async fn questions(pool: &PgPool) -> Vec<String> {
    let club: Uuid =
        sqlx::query_scalar("SELECT club_id FROM bookings.instructor_club WHERE live GROUP BY 1 ORDER BY count(*) DESC LIMIT 1").fetch_one(pool).await.unwrap();
    let activity: Uuid =
        sqlx::query_scalar("SELECT id FROM bookings.activity WHERE qualification_id IS NOT NULL ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    let qualification: Uuid = sqlx::query_scalar("SELECT qualification_id FROM bookings.activity WHERE id = $1").bind(activity).fetch_one(pool).await.unwrap();
    let role: Uuid = sqlx::query_scalar("SELECT id FROM platform.role WHERE name = 'Front desk'").fetch_one(pool).await.unwrap();
    let hour = format!("{}T18:00", chrono::Utc::now().date_naive() + chrono::Duration::days(1));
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
    for ask in [
        "staff?".into(),
        "staff?search=mo".into(),
        format!("staff?search=mo&scope=club:{club}"),
        "coaches?".into(),
        "coaches?search=mo".into(),
        format!("coaches?club_id={club}"),
        format!("coaches?club_id={club}&activity_id={activity}&starts_local={hour}&minutes=60"),
        format!("coaches?club_id={club}&activity_id={activity}&starts_local={hour}&minutes=60&search=mo"),
    ] {
        all.push(format!("/v1/find/{ask}"));
    }
    all
}

#[tokio::test]
#[ignore = "needs a large organization"]
async fn every_list_answers_in_time() {
    let address = std::env::var("HARBOR_LARGE").expect("HARBOR_LARGE is the address of a large organization");
    // The database says the plan of whatever takes too long.
    tracing_subscriber::fmt().with_env_filter("off,sqlx::postgres::notice=trace").with_test_writer().init();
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
        .connect(&address)
        .await
        .unwrap();
    let app = app(pool.clone());
    let everywhere = Browser::staff(&app, "large.everywhere@example.com", &[("Administrator", None)]).await;
    let club: Uuid =
        sqlx::query_scalar("SELECT club_id FROM bookings.instructor_club WHERE live GROUP BY 1 ORDER BY count(*) DESC LIMIT 1").fetch_one(&pool).await.unwrap();
    let one = Browser::staff(&app, "large.one@example.com", &[("Club manager", Some(vec![club]))]).await;
    let mut slow = Vec::new();
    for (who, name) in [(&everywhere, "everywhere"), (&one, "one club")] {
        for ask in questions(&pool).await {
            // The first time also reads from the disk and prepares the question.
            let mut took = Vec::new();
            for _ in 0..3 {
                let from = Instant::now();
                let r = who.get(&ask).await;
                assert_eq!(r.status, 200, "{ask}: {}", r.body);
                took.push(from.elapsed().as_millis());
            }
            println!("{:>5} {:>5} ms  {name}  {ask}", took[0], took[2]);
            if took[1..].iter().min().unwrap() > &AT_MOST {
                slow.push(format!("{} ms, {name}: {ask}", took[2]));
            }
        }
    }
    assert!(slow.is_empty(), "slower than {AT_MOST} ms:\n{}", slow.join("\n"));
}
