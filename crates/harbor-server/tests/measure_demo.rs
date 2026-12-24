//! What the page over all clubs costs on the invented clubs of `harbor demo`.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Instant;

use common::{Browser, app};
use sqlx::PgPool;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_clubs_cost(pool: PgPool) {
    let filled = app(pool.clone());
    harbor::demo::fill(&filled, 1_200, false).await.unwrap();
    harbor::moves::demo::fill(&filled).await.unwrap();
    // As in a database that has run for a while.
    sqlx::raw_sql("ANALYZE").execute(&pool).await.unwrap();
    let mut said = String::new();
    for (compiles, most) in [(true, 3), (false, 4)] {
        let mut options = (*pool.connect_options()).clone();
        if !compiles {
            options = options.options(harbor::db::FOR_LISTS);
        }
        let one = app(harbor::db::options(most).connect_with(options).await.unwrap());
        let who = Browser::staff(&one, &format!("measure{most}@example.com"), &[("Administrator", None)]).await;
        for path in ["/v1/billing/clubs", "/v1/billing/clubs/page?limit=25"] {
            let mut took = Vec::new();
            let mut many = 0;
            for _ in 0..10 {
                let from = Instant::now();
                let r = who.get(path).await;
                if r.status != 200 {
                    break;
                }
                took.push(from.elapsed().as_millis());
                many = r.body.as_array().or(r.body["rows"].as_array()).unwrap().len();
            }
            said += &format!("\nMEASURED compiling {compiles}: {path}, {many} clubs, first to tenth {took:?} ms");
        }
        one.pool.close().await;
    }
    panic!("{said}");
}
