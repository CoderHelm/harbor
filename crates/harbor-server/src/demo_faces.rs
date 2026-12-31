//! Faces for the invented members of the demo. Each is drawn from a number, so nobody real is ever in it.

use sqlx::PgPool;

const PLACE: &str = "demo/faces/";
const GROUNDS: [&str; 6] = ["#cfd8dc", "#d9d3c7", "#c9d6cf", "#d6d0dc", "#d8dcd2", "#dcd3cf"];
const SKINS: [&str; 6] = ["#6f4630", "#8d5b3f", "#b67b55", "#c98f66", "#e3b48f", "#f0c8a4"];
const HAIRS: [&str; 6] = ["#14100d", "#22160f", "#3a2a20", "#5b3a22", "#8a5a30", "#8b8580"];
const SHIRTS: [&str; 7] = ["#2f4858", "#7a2e2e", "#e9e4da", "#35506b", "#4d5f45", "#3b3f46", "#b08a3e"];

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

/// The picture for a key that `add` wrote. A key of a real photo has none.
pub fn drawn(key: &str) -> Option<String> {
    let n: usize = key.strip_prefix(PLACE)?.parse().ok()?;
    let pick = |from: &[&'static str], by: usize| from[n / by % from.len()];
    let (ground, skin, hair, shirt) = (pick(&GROUNDS, 1), pick(&SKINS, 7), pick(&HAIRS, 43), pick(&SHIRTS, 257));
    let behind = match n / 1801 % 4 {
        0 => format!("<path d='M50 112c0-52 28-80 70-80s70 28 70 80v74H50z' fill='{hair}'/>"),
        1 => format!("<circle cx='120' cy='34' r='22' fill='{hair}'/>"),
        _ => String::new(),
    };
    Some(format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 240 240' width='240' height='240'><rect width='240' height='240' fill='{ground}'/>{behind}\
         <path d='M18 240c4-46 42-62 102-62s98 16 102 62z' fill='{shirt}'/><path d='M98 148h44v38c-12 14-32 14-44 0z' fill='{skin}'/>\
         <ellipse cx='120' cy='112' rx='47' ry='56' fill='{skin}'/><path d='M71 108c-4-44 18-66 49-66s53 22 49 66c-6-22-18-36-30-40-18 8-50 8-58 14-6 6-8 14-10 26z' fill='{hair}'/>\
         <g fill='#2a211c'><circle cx='102' cy='114' r='4'/><circle cx='138' cy='114' r='4'/></g><path d='M104 138c8 9 24 9 32 0' fill='none' stroke='#2a211c' stroke-width='3.5' stroke-linecap='round'/></svg>"
    ))
}
