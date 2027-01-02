//! How a space is divided into parts. Whatever takes the whole takes every part it touches, and the other way round.
//! The database keeps that promise by itself. Here it is said in words, and before anything is saved.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::setup::{Space, record, space};
use super::{By, Said, Site, begin, event, filled, lock_schedule, site, time, within};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, audit};
use crate::error::{BlockedBy, Error, Problem, Result, Sent};

/// Of one floor. More would not fit into a picture that somebody can read.
const MOST: usize = 40;
/// How many bookings in each other's way are listed.
const LISTED: i64 = 50;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SpacePart {
    /// A space the club has already. It keeps its name and its bookings.
    pub id: Option<Uuid>,
    /// The name of a new part. It is set up and cleared in the same minutes as the whole, until you change that.
    pub name: Option<String>,
    /// How many people fit into a new part.
    pub holds: Option<i32>,
    /// The squares it covers, counted from 1, row by row.
    pub cells: Vec<i32>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SpaceDivision {
    /// How many squares the picture has from top to bottom, 12 at most, and across, 24 at most.
    pub rows: i32,
    pub across: i32,
    /// Every part there is from now on. An empty list makes it one space again.
    pub parts: Vec<SpacePart>,
    /// Parts that are no longer there. Nothing new can be put in them. They need to be free from now on.
    #[serde(default)]
    pub close: Vec<Uuid>,
    /// Parts that become spaces of their own, with all their bookings. They and the whole can then be used at the same time.
    #[serde(default)]
    pub let_go: Vec<Uuid>,
    /// Only say what would happen.
    #[serde(default)]
    pub dry_run: bool,
}

/// Two bookings that could not both stay.
#[derive(Serialize, ToSchema)]
pub struct Meeting {
    pub one: BlockedBy,
    pub other: BlockedBy,
}

#[derive(Serialize, ToSchema)]
pub struct DivisionResult {
    /// The whole and then its parts, as they are now or would be.
    pub spaces: Vec<Space>,
    /// Bookings from now on that would be in each other's way, the first 50. While there are any, nothing can be saved.
    pub in_the_way: Vec<Meeting>,
    pub in_the_way_count: i64,
}

#[derive(FromRow)]
struct Met {
    one: Uuid,
    other: Uuid,
    all_of_them: i64,
}

/// Bookings from now on that would share a square at the same time. `parts` is how the floor would be divided.
async fn meetings(db: &mut PgConnection, site: &Site, whole: Uuid, parts: &Value) -> Result<(Vec<Meeting>, i64)> {
    let met: Vec<Met> = sqlx::query_as(
        "WITH part AS (SELECT (p ->> 'space_id')::uuid AS id, ARRAY(SELECT c::int FROM jsonb_array_elements_text(p -> 'cells') c) AS cells FROM jsonb_array_elements($2) p),
           pair AS (SELECT a.id AS one, b.id AS other FROM part a JOIN part b ON a.id < b.id AND a.cells && b.cells UNION ALL SELECT $1, id FROM part)
         SELECT u.source_id AS one, v.source_id AS other, count(*) OVER () AS all_of_them
         FROM pair JOIN bookings.space_use u ON u.space_id = pair.one AND u.live AND u.during && tstzrange(now(), NULL)
           JOIN bookings.space_use v ON v.space_id = pair.other AND v.live AND v.during && u.during AND v.during && tstzrange(now(), NULL)
         ORDER BY greatest(lower(u.during), lower(v.during)), u.source_id, v.source_id LIMIT $3",
    )
    .bind(whole)
    .bind(parts)
    .bind(LISTED)
    .fetch_all(&mut *db)
    .await?;
    let all = met.first().map_or(0, |m| m.all_of_them);
    let ids: Vec<Uuid> = met.iter().flat_map(|m| [m.one, m.other]).collect();
    let named = uses(db, site, &ids).await?;
    let find = |id: Uuid| named.iter().find(|n| n.id == id).cloned();
    Ok((met.iter().filter_map(|m| Some(Meeting { one: find(m.one)?, other: find(m.other)? })).collect(), all))
}

/// What these uses are.
pub(super) async fn uses(db: &mut PgConnection, site: &Site, ids: &[Uuid]) -> Result<Vec<BlockedBy>> {
    type Row = (bool, Uuid, String, Uuid, String, DateTime<Utc>, DateTime<Utc>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT s.id IS NOT NULL, u.source_id, coalesce(s.title, o.name, a.name, h.title, ''), sp.id, sp.name, coalesce(s.starts_at, h.starts_at), coalesce(s.ends_at, h.ends_at)
         FROM bookings.space_use u JOIN bookings.space sp ON sp.id = u.space_id LEFT JOIN bookings.session s ON s.id = u.source_id
         LEFT JOIN bookings.activity a ON a.id = s.activity_id LEFT JOIN bookings.offering o ON o.id = s.offering_id LEFT JOIN bookings.space_hold h ON h.id = u.source_id
         WHERE u.source_id = ANY($1) ORDER BY lower(u.during), u.source_id",
    )
    .bind(ids)
    .fetch_all(db)
    .await?;
    let made = |(is_session, id, name, space_id, space, starts, ends): Row| BlockedBy {
        kind: if is_session { "session" } else { "hold" }.into(),
        id,
        name,
        space_id,
        space,
        starts_local: time::write(site.zone, starts),
        minutes: (ends - starts).num_minutes() as i32,
    };
    Ok(rows.into_iter().map(made).collect())
}

/// Refuses to close a part that still has bookings from now on.
async fn free_from_now(db: &mut PgConnection, site: &Site, part: &Space) -> Result<()> {
    let ahead: Vec<Uuid> = sqlx::query_scalar(
        "SELECT source_id FROM bookings.space_use WHERE space_id = $1 AND live AND during && tstzrange(now(), NULL) ORDER BY lower(during), source_id",
    )
    .bind(part.id)
    .fetch_all(&mut *db)
    .await?;
    let Some(first) = uses(db, site, ahead.get(..1).unwrap_or_default()).await?.pop() else { return Ok(()) };
    let many = if ahead.len() == 1 { "1 booking".to_string() } else { format!("{} bookings", ahead.len()) };
    let detail =
        format!("{} has {many} ahead. The first is {} on {}. Move or cancel them first.", part.name, first.name, first.starts_local.replace('T', " at "));
    Err(Error::Told(Box::new(Problem {
        kind: "conflict".into(),
        status: StatusCode::CONFLICT.as_u16(),
        detail,
        field: Some("close".into()),
        blocked_by: Some(first),
    })))
}

fn checked(body: &SpaceDivision) -> Result<()> {
    within("rows", body.rows, 1, 12)?;
    within("across", body.across, 1, 24)?;
    if body.parts.len() > MOST {
        return Err(Error::invalid("parts", format!("A space can have at most {MOST} parts.")));
    }
    let squares = body.rows * body.across;
    if body.parts.iter().any(|p| p.cells.is_empty() || p.cells.iter().any(|c| !(1..=squares).contains(c))) {
        return Err(Error::invalid("parts", "Give every part at least one square of the picture."));
    }
    let mut ids: Vec<Uuid> = body.parts.iter().filter_map(|p| p.id).chain(body.close.iter().copied()).chain(body.let_go.iter().copied()).collect();
    let named = ids.len();
    ids.sort();
    ids.dedup();
    if ids.len() != named {
        return Err(Error::invalid("parts", "A space is in this list twice."));
    }
    for p in &body.parts {
        if let Some(n) = p.holds {
            within("holds", n, 1, 100_000)?;
        }
    }
    Ok(())
}

async fn all_of(db: &mut PgConnection, whole: Uuid) -> Result<Vec<Space>> {
    let parts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT p.space_id FROM spaces.part p JOIN bookings.space s ON s.id = p.space_id WHERE p.floor_id = $1 ORDER BY lower(s.name), s.id",
    )
    .bind(whole)
    .fetch_all(&mut *db)
    .await?;
    let mut out = vec![space(db, whole).await?];
    for id in parts {
        out.push(space(db, id).await?);
    }
    Ok(out)
}

/// Divide a space into parts, or change how it is divided. Needs `If-Match`. With `dry_run` nothing is saved.
#[utoipa::path(put, path = "/v1/spaces/{id}/parts", operation_id = "divideSpace", tag = "Schedule", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = SpaceDivision,
    responses((status = 200, body = DivisionResult), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn divide(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, mut headers: HeaderMap, body: Sent<SpaceDivision>) -> Result<Answer> {
    caller.need_any(&["schedule.write"])?;
    let Json(body) = body?;
    if body.dry_run {
        headers.remove("idempotency-key");
    }
    let expected = change::expected_version(&headers)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("PUT /v1/spaces/{id}/parts {expected}"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let club = space(tx, id).await?.club_id;
    caller.need_of("schedule.write", club, "space")?;
    // The answer names what is booked there.
    caller.need_at("schedule.read", club)?;
    checked(&body)?;
    crate::db::not_long(tx).await?;
    lock_schedule(tx, club).await?;
    let site = site(tx, club).await?;
    sqlx::query("SELECT 1 FROM bookings.space WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    let before = all_of(tx, id).await?;
    if before[0].version != expected {
        return Err(Error::stale());
    }
    if before[0].floor_id.is_some() {
        return Err(Error::invalid("parts", format!("{} is a part itself. Divide the whole instead.", before[0].name)));
    }
    for part in &before[1..] {
        let stays = body.parts.iter().any(|p| p.id == Some(part.id));
        if !stays && !body.close.contains(&part.id) && !body.let_go.contains(&part.id) {
            return Err(Error::invalid("parts", format!("Say what becomes of {}: close it, or keep it as a space of its own.", part.name)));
        }
    }
    for gone in body.close.iter().chain(&body.let_go) {
        let part = before[1..].iter().find(|p| p.id == *gone).ok_or_else(|| Error::invalid("close", format!("This is not a part of {}.", before[0].name)))?;
        if body.close.contains(gone) {
            free_from_now(tx, &site, part).await?;
            sqlx::query("UPDATE bookings.space SET state = 'closed' WHERE id = $1").bind(gone).execute(&mut **tx).await?;
        }
    }
    // Before anything about them is looked up: a space of another club is refused in the same words as one there is not.
    let named: Vec<Uuid> = body.parts.iter().filter_map(|p| p.id).collect();
    let here: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings.space WHERE id = ANY($1) AND club_id = $2 AND id <> $3")
        .bind(&named)
        .bind(club)
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
    if here != named.len() as i64 {
        return Err(Error::invalid("parts", "Choose spaces of the same club as parts."));
    }
    let mut parts = Vec::new();
    for p in &body.parts {
        let part = match p.id {
            Some(part) => part,
            None => {
                let (part, name) = (Uuid::now_v7(), filled("name", p.name.as_deref().unwrap_or_default())?);
                sqlx::query("INSERT INTO bookings.space (id, club_id, kind, name, holds, setup_minutes, clearing_minutes) VALUES ($1, $2, $3, $4, $5, $6, $7)")
                    .bind(part)
                    .bind(club)
                    .bind(&before[0].kind)
                    .bind(name)
                    .bind(p.holds)
                    .bind(before[0].setup_minutes)
                    .bind(before[0].clearing_minutes)
                    .execute(&mut **tx)
                    .await
                    .said()?;
                let made = space(tx, part).await?;
                record(tx, &actor, "space", part, None, &made, made.version).await?;
                part
            }
        };
        parts.push(json!({ "space_id": part, "cells": p.cells }));
    }
    let parts = Value::Array(parts);
    let (in_the_way, in_the_way_count) = meetings(tx, &site, id, &parts).await?;
    if let Some(first) = in_the_way.first() {
        if body.dry_run {
            return Answer::new(StatusCode::OK, expected, &DivisionResult { spaces: before, in_the_way, in_the_way_count });
        }
        let (one, other) = (&first.one, &first.other);
        let detail = format!("{} on {} and {} on {} are at the same time. Move or cancel one of them first.", one.name, one.space, other.name, other.space);
        return Err(Error::Told(Box::new(Problem {
            kind: "conflict".into(),
            status: StatusCode::CONFLICT.as_u16(),
            detail,
            field: Some("parts".into()),
            blocked_by: Some(other.clone()),
        })));
    }
    sqlx::query("SELECT spaces.divide($1, $2, $3, $4)").bind(id).bind(body.rows).bind(body.across).bind(&parts).execute(&mut **tx).await.said()?;
    let after = DivisionResult { spaces: all_of(tx, id).await?, in_the_way, in_the_way_count };
    let version = after.spaces[0].version;
    if body.dry_run {
        return Answer::new(StatusCode::OK, expected, &after);
    }
    let names = |of: &[Space]| json!({ "parts": of[1..].iter().map(|s| s.name.clone()).collect::<Vec<_>>() });
    audit(tx, &actor, "space.divided", ("space", id), None, Some(names(&before)), Some(names(&after.spaces))).await?;
    event(tx, &actor, "space.updated", ("space", id), version, json!({})).await?;
    let answer = Answer::new(StatusCode::OK, version, &after)?;
    change.finish(&app, answer).await
}
