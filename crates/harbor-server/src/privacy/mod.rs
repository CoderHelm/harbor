//! What a club needs to answer people about their data: what is held, a copy of it, and erasing it.

pub mod about;
pub mod breach;
pub mod consent;
pub mod copy;
pub mod erase;
pub mod held;
pub mod kept_back;
pub mod limits;
pub mod moved;
pub mod periods;
pub mod prints;
pub mod requests;

use sqlx::PgConnection;
use uuid::Uuid;

/// A person's own id and those of every record that became one with it, the record that is used first.
pub async fn ids(db: &mut PgConnection, person: Uuid) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar("SELECT unnest(privacy.ids_of($1))").bind(person).fetch_all(db).await
}
