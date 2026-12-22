//! An update that is taken back starts the program before it, over a database that has already gone on.
#![allow(clippy::unwrap_used)]

use sqlx::PgPool;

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
