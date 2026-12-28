//! The pass that lets a member's phone make entry codes. It stands on the sign-in of that phone and is looked up each
//! time, so that a sign-in that ended opens no door.

use chrono::{DateTime, Utc};
use harbor_core::access::Phone;
use harbor_core::phone_code::{self, PhoneCode, still_held};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::access::{Found, signing};
use crate::change::audit;
use crate::error::{Error, Result};

/// A phone has to reach Harbor again within this many days.
pub const GOOD_DAYS: i32 = 30;
/// How often a day a member may take the pass to another phone.
const MOVES: i64 = 3;

/// The phone that asks, and who holds it.
#[derive(Clone, Copy)]
pub struct Holder {
    pub person: Uuid,
    /// The sign-in of this phone.
    pub session: Uuid,
}

/// Gives this phone a pass for each of these people, or renews the ones it has. The holder is among them, and whoever
/// calls this has made sure that the holder may act for the others. It answers with the person and the pass.
pub async fn keep(tx: &mut PgConnection, actor: &Value, by: Holder, people: &[Uuid], moves: bool) -> Result<Vec<(Uuid, Uuid)>> {
    // Two phones that ask at the same moment come one after the other.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('pass ' || $1::text, 0))").bind(by.person).execute(&mut *tx).await?;
    let (elsewhere, moved): (bool, i64) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM access.live_pass WHERE holder_id = $1 AND session_id <> $2),
           (SELECT count(*) FROM access.pass WHERE holder_id = $1 AND person_id = $1 AND moved AND created_at > now() - interval '1 day')",
    )
    .bind(by.person)
    .bind(by.session)
    .fetch_one(&mut *tx)
    .await?;
    if elsewhere && !moves {
        return Err(Error::because(409, "pass_elsewhere", "Your entry code is on another phone."));
    }
    if elsewhere && moved >= MOVES {
        return Err(Error::because(409, "pass_moved_often", "Your entry code changed phones several times today. Try again tomorrow, or ask at the desk."));
    }
    sqlx::query("UPDATE access.pass SET ended_at = now() WHERE holder_id = $1 AND ended_at IS NULL AND (session_id <> $2 OR person_id <> ALL ($3))")
        .bind(by.person)
        .bind(by.session)
        .bind(people)
        .execute(&mut *tx)
        .await?;
    // The id is random and says nothing about anybody.
    let all: Vec<(Uuid, Uuid, bool)> = sqlx::query_as(
        "INSERT INTO access.pass AS p (id, session_id, holder_id, person_id, moved, good_until)
         SELECT gen_random_uuid(), $2, $1, who, $4, now() + make_interval(days => $5) FROM (SELECT DISTINCT unnest($3::uuid[]) AS who) w
         ON CONFLICT (holder_id, person_id) WHERE ended_at IS NULL DO UPDATE SET good_until = excluded.good_until
         RETURNING p.person_id, p.id, p.created_at = now()",
    )
    .bind(by.person)
    .bind(by.session)
    .bind(people)
    .bind(elsewhere)
    .bind(GOOD_DAYS)
    .fetch_all(&mut *tx)
    .await?;
    for (person, pass, new) in &all {
        if *new {
            let after = json!({ "holder_id": by.person, "from_another_phone": elsewhere });
            audit(tx, actor, "pass.given", ("pass", *pass), Some(*person), None, Some(after)).await?;
        }
    }
    Ok(all.into_iter().map(|(person, pass, _)| (person, pass)).collect())
}

/// Ends the passes of one phone.
pub async fn end(tx: &mut PgConnection, actor: &Value, by: Holder) -> Result<()> {
    let ended: Vec<(Uuid, Uuid)> =
        sqlx::query_as("UPDATE access.pass SET ended_at = now() WHERE holder_id = $1 AND session_id = $2 AND ended_at IS NULL RETURNING person_id, id")
            .bind(by.person)
            .bind(by.session)
            .fetch_all(&mut *tx)
            .await?;
    for (person, pass) in ended {
        audit(tx, actor, "pass.ended", ("pass", pass), Some(person), None, None).await?;
    }
    Ok(())
}

/// Whose code this is. The code of an app opens only the clubs of that app. A reader notes it as used, so that a picture
/// of it opens nothing. A code from Harbor is used up at one reader and not at the next, because an app asks for a new one
/// only every half a minute, and there may be a second door behind the first. Without a reader nothing is noted.
pub async fn who(db: &mut PgConnection, text: &str, club: Uuid, reader: Option<Uuid>, now: DateTime<Utc>) -> Result<Found> {
    let Some(code) = PhoneCode::read(text) else { return Ok(Found::No(None, phone_code::unknown())) };
    let pass: Option<(Uuid, Option<Vec<u8>>)> =
        sqlx::query_as("SELECT person_id, key_point FROM access.live_pass WHERE id = $1 AND (clubs IS NULL OR $2 = ANY (clubs))")
            .bind(code.pass)
            .bind(club)
            .fetch_optional(&mut *db)
            .await?;
    let Some((person, key)) = pass else { return Ok(Found::No(None, phone_code::ended())) };
    let checked = match code.harbors {
        true => code.check_harbors(&signing(&mut *db).await?.public_keys, false, now),
        false => code.check(&key.unwrap_or_default(), now),
    };
    if let Err(no) = checked {
        // Without the right signature anybody may have made it, so it says nothing about this person.
        return Ok(Found::No((no.reason != "unknown").then_some(person), no));
    }
    if let Some(reader) = reader
        && !first_use(db, &code, reader, now).await?
    {
        return Ok(Found::No(Some(person), phone_code::used()));
    }
    Ok(Found::Person(person, "code"))
}

async fn first_use(db: &mut PgConnection, code: &PhoneCode, reader: Uuid, now: DateTime<Utc>) -> Result<bool> {
    sqlx::query("DELETE FROM access.used_code WHERE pass_id = $1 AND used_at < $2 - interval '5 minutes'").bind(code.pass).bind(now).execute(&mut *db).await?;
    // Of two readers at the same moment the second waits here, and then sees the first.
    let counts_for = if code.harbors { reader } else { Uuid::nil() };
    sqlx::query("INSERT INTO access.used_code (pass_id, made_at, counts_for, reader_id, used_at) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING")
        .bind(code.pass)
        .bind(i64::from(code.at))
        .bind(counts_for)
        .bind(reader)
        .bind(now)
        .execute(&mut *db)
        .await?;
    let (by, at): (Uuid, DateTime<Utc>) =
        sqlx::query_as("SELECT reader_id, used_at FROM access.used_code WHERE pass_id = $1 AND made_at = $2 AND counts_for = $3")
            .bind(code.pass)
            .bind(i64::from(code.at))
            .bind(counts_for)
            .fetch_one(db)
            .await?;
    Ok(by == reader && still_held(at, now))
}

/// The phones that may show a code for these people, for a door without its link. Each says until when.
pub async fn phones(db: &mut PgConnection, club: Uuid, people: &[Uuid], list_ends: DateTime<Utc>) -> Result<Vec<(Uuid, Phone)>> {
    let rows: Vec<(Uuid, Uuid, Option<Vec<u8>>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT person_id, id, key_point, least(until, $2) FROM access.live_pass WHERE person_id = ANY($1) AND (clubs IS NULL OR $3 = ANY (clubs)) ORDER BY id",
    )
    .bind(people)
    .bind(list_ends)
    .bind(club)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|(person, pass, key, until)| (person, Phone { pass, key: hex::encode(key.unwrap_or_default()), until })).collect())
}
