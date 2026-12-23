//! Who did what, to whom, where and why: written with every change, and never edited.

pub mod ask;
pub mod reading;
pub mod refused;
pub mod words;

use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::App;
use crate::error::{Error, Result};

/// What a line says about a person. It is kept beside the line, so that it can go when the person is erased.
const PRIVATE: &[&str] = &["first_name", "last_name", "preferred_name", "birth_date", "email", "phone", "says", "reason", "household", "other", "note"];

pub struct Line<'a> {
    pub actor: &'a Value,
    pub action: &'a str,
    pub subject: (&'a str, Uuid),
    pub person: Option<Uuid>,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

/// Takes out what is private, and gives it.
fn part(all: &mut Option<Value>) -> Option<Value> {
    let map = all.as_mut()?.as_object_mut()?;
    let taken: Map<String, Value> = PRIVATE.iter().filter_map(|k| Some((k.to_string(), map.remove(*k)?))).filter(|(_, v)| !v.is_null()).collect();
    (!taken.is_empty()).then(|| taken.into())
}

/// Writes a line, in the transaction of the change it is about.
pub async fn write(tx: &mut PgConnection, line: Line<'_>) -> Result<()> {
    put(tx, Uuid::now_v7(), line).await
}

async fn put(tx: &mut PgConnection, id: Uuid, line: Line<'_>) -> Result<()> {
    let Line { actor, action, subject, person, mut before, mut after } = line;
    if cfg!(debug_assertions) && words::row(action, None).is_none() {
        return Err(Error::Broken(anyhow::anyhow!("{action} has no sentence in src/history/words")));
    }
    if let Some(all) = after.as_mut().and_then(Value::as_object_mut) {
        // Whether these are there says something, so one without a value is left out.
        all.retain(|k, v| !(v.is_null() && ["part_of", "count", "with_id", "club_id"].contains(&k.as_str())));
    }
    let with = after.as_ref().and_then(|a| a["with_id"].as_str()).and_then(|w| w.parse::<Uuid>().ok());
    let private = person.map(|_| (part(&mut before), part(&mut after)));
    let mut actor = actor.clone();
    if matches!(actor["kind"].as_str(), Some("member" | "person"))
        && let Some(a) = actor.as_object_mut()
    {
        // A member is found by their id, so that nothing is left here when they are erased.
        a.remove("name");
    }
    let (was, now) = private.unwrap_or_default();
    let salt = (was.is_some() || now.is_some()).then(crate::auth::secret);
    // The club and the print of what is private stand in the line itself. The columns only repeat them.
    sqlx::query(
        "WITH told AS (SELECT set_config('harbor.told', 'yes', true)),
           more AS (SELECT jsonb_strip_nulls(jsonb_build_object('club_id', coalesce(($8::jsonb->>'club_id')::uuid, platform.club_of($4, $5, $6)),
             'print', CASE WHEN $9::text IS NOT NULL THEN platform.print_of($9, $10, $11) END)) AS more)
         INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, person_id, before, after)
         SELECT $1, $2, $3, $4, $5, $6, $7, CASE WHEN more = '{}' THEN $8::jsonb ELSE coalesce($8::jsonb, '{}') || more END FROM told, more",
    )
    .bind(id)
    .bind(&actor)
    .bind(action)
    .bind(subject.0)
    .bind(subject.1)
    .bind(person)
    .bind(before)
    .bind(after)
    .bind(&salt)
    .bind(&was)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    if let Some(salt) = salt {
        sqlx::query("INSERT INTO platform.audit_private (line_id, person_id, with_id, salt, before, after) VALUES ($1, $2, $3, $4, $5, $6)")
            .bind(id)
            .bind(person)
            .bind(with)
            .bind(salt)
            .bind(was)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    if words::row(action, None).is_some_and(|r| r.1.split(' ').any(|t| t == "access")) {
        // Told from here, so that no change of access can leave a line and no event.
        crate::change::event(tx, &actor, "access.changed", ("audit_entry", id), 1, json!({ "action": action })).await?;
    }
    Ok(())
}

/// Whether this transaction has written a line.
pub async fn told(tx: &mut PgConnection) -> Result<bool> {
    let said: Option<String> = sqlx::query_scalar("SELECT current_setting('harbor.told', true)").fetch_one(tx).await?;
    Ok(said.as_deref() == Some("yes"))
}

/// A change left no line. It is written down as just that, and Settings shows it until it is a month old.
pub async fn gap(tx: &mut PgConnection, actor: &Value, route: &str) -> Result<()> {
    tracing::error!(route, "a change left no line in the audit log");
    let who = actor["id"].as_str().and_then(|i| i.parse().ok()).unwrap_or_default();
    write(tx, Line { actor, action: "change.unrecorded", subject: ("route", who), person: None, before: None, after: Some(json!({ "route": route })) }).await?;
    Ok(())
}

/// Someone looked at something sensitive. The same look again within the hour is the same line.
pub async fn looked(app: &App, actor: &Value, action: &str, subject: (&str, Uuid), person: Option<Uuid>, after: Option<Value>) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let (there,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM platform.audit_log WHERE actor_id IS NOT DISTINCT FROM ($1::jsonb->>'id')::uuid AND action = $2 AND subject_id = $3
           AND person_id IS NOT DISTINCT FROM $4 AND occurred_at > now() - interval '1 hour')",
    )
    .bind(actor)
    .bind(action)
    .bind(subject.1)
    .bind(person)
    .fetch_one(&mut *tx)
    .await?;
    if !there {
        write(&mut tx, Line { actor, action, subject, person, before: None, after }).await?;
    }
    tx.commit().await?;
    Ok(())
}
