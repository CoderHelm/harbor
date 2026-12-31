//! Photos of the invented members of the demo: a grey head and shoulders, since there is nobody real to show.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

const PLACE: &str = "demo/faces/";
const SOMEONE: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 240 240' width='240' height='240'><rect width='240' height='240' fill='#c9ced1'/>\
    <g fill='#8d969c'><circle cx='120' cy='98' r='42'/><path d='M36 240c0-52 34-82 84-82s84 30 84 82z'/></g></svg>";

/// Most of them have a photo. One in fifteen has none, as in any club, and is asked for it at the desk.
pub async fn add(db: &PgPool) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO people.person_photo (person_id, object_key, content_type, updated_at)
         SELECT p.id, $1 || p.n, 'image/webp', now() - make_interval(days => (20 + p.n % 340)::int)
         FROM (SELECT id, ('x' || substr(md5(first_name || last_name || coalesce(birth_date::text, '')), 1, 7))::bit(28)::bigint AS n FROM people.person) p
         WHERE p.n % 15 <> 0 ON CONFLICT DO NOTHING",
    )
    .bind(PLACE)
    .execute(db)
    .await?;
    Ok(())
}

/// Gives one member a photo who has none, so that the desk lets them in when their code is scanned.
pub async fn give(db: &mut PgConnection, person: Uuid) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO people.person_photo (person_id, object_key, content_type) VALUES ($1, $2 || 'member', 'image/webp') ON CONFLICT DO NOTHING")
        .bind(person)
        .bind(PLACE)
        .execute(db)
        .await?;
    Ok(())
}

/// The picture for a key that was written here. A key of a real photo has none.
pub fn drawn(key: &str) -> Option<&'static str> {
    key.starts_with(PLACE).then_some(SOMEONE)
}
