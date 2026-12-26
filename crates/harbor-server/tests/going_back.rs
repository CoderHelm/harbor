//! An update that is taken back starts the program before it, over a database that has already gone on.
#![allow(clippy::unwrap_used)]

use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_program_starts_over_changes_a_later_release_made(pool: PgPool) {
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES (999999, 'from a later release', true, '\\x00', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    harbor::db::migrate(&pool).await.unwrap();

    // A change this program does know, and that is not the one it knows, still stops it.
    sqlx::query("UPDATE _sqlx_migrations SET checksum = '\\x00' WHERE version = 1").execute(&pool).await.unwrap();
    assert!(harbor::db::migrate(&pool).await.is_err());
}

/// Stops on booking had a table of their own, and the release before writes under that name.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_release_before_still_stops_somebody_from_booking(pool: PgPool) {
    let ada = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person (id, first_name, last_name) VALUES ($1, 'Ada', 'Lund')").bind(ada).execute(&pool).await.unwrap();
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO bookings.booking_block (id, person_id, reason, ends_on) VALUES (gen_random_uuid(), $1, 'Three classes missed', platform.today(NULL) + 7) RETURNING id",
    )
    .bind(ada)
    .fetch_one(&pool)
    .await
    .unwrap();
    // It holds for this release as well, and nothing else is blocked with it.
    let of = "SELECT count(*) FROM people.block WHERE id = $1 AND scope = '{book}' AND club_id IS NULL AND starts_on = platform.today(NULL) AND ends_on = starts_on + 7 AND reason = $2";
    let there = async |reason: &str| sqlx::query_scalar::<_, i64>(of).bind(id).bind(reason).fetch_one(&pool).await.unwrap();
    assert_eq!(there("Three classes missed").await, 1);
    let again =
        "INSERT INTO bookings.booking_block (id, person_id, reason) VALUES ($1, $2, 'Owes a towel') ON CONFLICT (id) DO UPDATE SET reason = excluded.reason";
    sqlx::query(again).bind(id).bind(ada).execute(&pool).await.unwrap();
    assert_eq!(there("Owes a towel").await, 1);
    let mut tx = pool.begin().await.unwrap();
    let held: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM bookings.booking_block WHERE person_id = $1 FOR UPDATE").bind(ada).fetch_all(&mut *tx).await.unwrap();
    assert_eq!(held, [id]);
    sqlx::query("UPDATE bookings.booking_block SET reason = 'Paid late' WHERE id = $1").bind(id).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(there("Paid late").await, 1);
    sqlx::query("DELETE FROM bookings.booking_block WHERE id = $1").bind(id).execute(&pool).await.unwrap();
    assert_eq!(there("Paid late").await, 0);
}
