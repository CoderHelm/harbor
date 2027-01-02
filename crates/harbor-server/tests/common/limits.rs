//! Limits count in stretches of time that begin on the clock, so a test that counts can run while one of them ends.

use sqlx::PgPool;

/// Makes a count full, in this stretch of time and the next.
pub async fn fill(pool: &PgPool, name: &str, seconds: i32, most: i32) {
    assert!(put(pool, name, seconds, Some(most)).await > 0, "nothing is counted as {name}");
}

/// Before each try: what was counted so far stands in this stretch of time and in the next, whichever the try falls into.
pub async fn carry(pool: &PgPool, name: &str, seconds: i32) {
    put(pool, name, seconds, None).await;
}

async fn put(pool: &PgPool, name: &str, seconds: i32, n: Option<i32>) -> u64 {
    sqlx::query(
        "INSERT INTO members.rate (bucket, starts_at, n)
         SELECT r.bucket, to_timestamp((floor(extract(epoch FROM now()) / $2) + later) * $2), coalesce($3, max(r.n))
         FROM members.rate r CROSS JOIN generate_series(0, 1) AS later WHERE r.bucket LIKE $1 || ':%' GROUP BY r.bucket, later
         ON CONFLICT (bucket, starts_at) DO UPDATE SET n = excluded.n",
    )
    .bind(name)
    .bind(seconds)
    .bind(n)
    .execute(pool)
    .await
    .unwrap()
    .rows_affected()
}
