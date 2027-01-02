//! An update that is taken back leaves the newer rules of the time zones in the database, and the program before goes by them.
//! The rules belong to the whole program, so this is alone in its file.
#![allow(clippy::unwrap_used)]

use harbor::{db, zones};
use harbor_core::zone::{self, Zone};
use sqlx::PgPool;

const LATER: &str = "2099a";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_newer_rules_stay(pool: PgPool) {
    db::migrate(&pool).await.unwrap();
    let own = Zone::of_club("America/Winnipeg");
    let sql = format!(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), 'Tidewater', 'America/Winnipeg', 'CAD', 'CA');
         UPDATE platform.zone SET release = '{LATER}';
         UPDATE platform.zone SET moments = '{{2098-01-01T00:00:00Z}}', offsets = '{{-18000,-14400}}' WHERE name = 'America/Winnipeg';
         INSERT INTO platform.zone (name, moments, offsets, release) VALUES ('Atlantic/Tidewater', '{{}}', '{{-3600}}', '{LATER}');
         UPDATE platform.club SET zone_offsets = zone_offsets"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&pool).await.unwrap();
    assert_eq!(Zone::of_club("America/Winnipeg"), own);

    // Every new connection looks.
    let again = db::connect(pool.connect_options().as_ref().clone(), 1).await.unwrap();
    assert_eq!(zone::rules().release(), LATER);
    assert_eq!(Zone::of_club("America/Winnipeg").offsets(), [-18_000, -14_400]);
    assert_eq!(Zone::of_club("Atlantic/Tidewater").offsets(), [-3_600]);
    assert_eq!(Zone::of_club("America/New_York").offsets()[0], -18_000, "the others are as they were");
    assert!(zones::unsure(&mut again.acquire().await.unwrap()).await.unwrap().is_empty());

    // The program before starts again, and brings its own rules back to nobody.
    db::migrate(&again).await.unwrap();
    let (release, offsets): (String, Vec<i32>) =
        sqlx::query_as("SELECT z.release, c.zone_offsets FROM platform.club c JOIN platform.zone z ON z.name = c.time_zone").fetch_one(&again).await.unwrap();
    assert_eq!((release.as_str(), offsets), (LATER, vec![-18_000, -14_400]));
    again.close().await;
}
