//! What a club needs to answer people about their data: what is held, a copy of it, and erasing it.

pub mod copy;
pub mod held;

use sqlx::PgConnection;
use uuid::Uuid;

/// A person's own id and those of every record that became one with it, the record that is used first.
pub async fn ids(db: &mut PgConnection, person: Uuid) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "WITH RECURSIVE up AS (SELECT id, merged_into, 0 AS step FROM people.person WHERE id = $1
             UNION ALL SELECT p.id, p.merged_into, up.step + 1 FROM people.person p JOIN up ON p.id = up.merged_into WHERE up.step < 50),
           top AS (SELECT id FROM up WHERE merged_into IS NULL),
           whole AS (SELECT id, 0 AS step FROM top UNION ALL SELECT p.id, whole.step + 1 FROM people.person p JOIN whole ON p.merged_into = whole.id WHERE whole.step < 50)
         SELECT id FROM whole GROUP BY id ORDER BY min(step), id",
    )
    .bind(person)
    .fetch_all(db)
    .await
}
