//! What a club's website and apps read: published records in effect, and nothing else.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::NaiveDate;
use harbor_core::content::{self, FieldType, Values};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{Kinds, by_code, ids_in, names, overlaps, title, today};
use crate::app::App;
use crate::auth::{self, Caller};
use crate::catalog::{self, Price, Shelf, Version};
use crate::error::{Error, Problem, Result};

#[derive(Serialize, ToSchema)]
pub struct Published {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    /// The version this came from. The same id always means the same words.
    pub version_id: Uuid,
    pub number: i32,
    /// None is every club.
    pub clubs: Vec<Uuid>,
    #[schema(value_type = Object)]
    pub values: Values,
    /// Each running text again as HTML, ready to put on a page.
    pub html: BTreeMap<String, String>,
    /// What it costs somebody nothing is known about, when you ask about one club.
    pub price: Option<Price>,
}

#[derive(Serialize, ToSchema)]
pub struct PublishedPage {
    /// The day this is for.
    pub on: NaiveDate,
    pub records: Vec<Published>,
    pub next: Option<Uuid>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FindPublished {
    /// Such as `plan`, `page` or `news`.
    pub kind: Option<String>,
    /// Ask about one club to get its prices.
    pub club_id: Option<Uuid>,
    /// The web address of a page.
    pub path: Option<String>,
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AtClub {
    pub club_id: Option<Uuid>,
}

/// Everything public in effect, with the date and how long the answer holds.
struct Now {
    on: NaiveDate,
    /// Seconds until the day changes there, and with it perhaps the answer.
    left: i64,
    kinds: Kinds,
    versions: Vec<Version>,
}

async fn now(db: &mut PgConnection, club: Option<Uuid>) -> Result<Now> {
    let on = match club {
        Some(c) => catalog::today(db, c).await?,
        None => today(db, &[]).await?,
    };
    let left: f64 = sqlx::query_scalar(
        "SELECT coalesce(min(extract(epoch FROM ((now() AT TIME ZONE time_zone)::date + 1)::timestamp - (now() AT TIME ZONE time_zone))), 60)::float8 FROM platform.club WHERE $1::uuid IS NULL OR id = $1",
    )
    .bind(club)
    .fetch_one(&mut *db)
    .await?;
    let kinds = by_code(db).await?;
    let mut versions = catalog::in_effect(db, &[], club, on).await?;
    versions.retain(|v| kinds.get(&v.kind).is_some_and(|k| !k.ended));
    Ok(Now { on, left: left as i64, kinds, versions })
}

/// An answer that a browser or a cache may keep for a minute, but never past the end of the day
/// at the club, when what is in effect may change. Its tag is made from the versions in it, so
/// the moment anything is published the tag is another one.
fn answer(headers: &HeaderMap, now: &Now, asked: &str, body: impl FnOnce() -> Result<Response>) -> Result<Response> {
    let mut seen = format!("{asked}\n{}", now.on);
    for v in &now.versions {
        seen.push_str(&v.version_id.to_string());
    }
    let tag = format!("W/\"{}\"", &auth::hash(&seen)[..32]);
    let same = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).is_some_and(|t| t.split(',').any(|t| t.trim() == tag));
    let mut reply = if same { StatusCode::NOT_MODIFIED.into_response() } else { body()? };
    let value = |text: String| HeaderValue::from_str(&text).map_err(|e| Error::Broken(e.into()));
    let h = reply.headers_mut();
    h.insert(header::ETAG, value(tag)?);
    h.insert(header::CACHE_CONTROL, value(format!("public, max-age={}", now.left.clamp(0, 60)))?);
    h.insert(header::VARY, HeaderValue::from_static("x-api-key, cookie"));
    Ok(reply)
}

fn publish(now: &Now, v: &Version, known: &content::Names, shelf: Option<&Shelf>) -> Option<Published> {
    let kind = now.kinds.get(&v.kind)?;
    let values = kind.public_values(&v.values);
    let image = |id: Uuid| Some((format!("/v1/published/images/{id}/1600"), known.get(&id)?.clone()));
    let texts = kind.fields.iter().filter(|f| f.kind == FieldType::Rich && !f.private);
    Some(Published {
        id: v.item_id,
        title: title(kind, &v.values, known),
        version_id: v.version_id,
        number: v.number,
        clubs: v.clubs.clone(),
        html: texts.filter_map(|f| Some((f.name.clone(), content::html(values.get(&f.name)?, &image)))).collect(),
        price: shelf.filter(|_| kind.sold).and_then(|s| s.price(v.item_id, None, None)),
        values,
        kind: v.kind.clone(),
    })
}

/// Published records in effect today. Ask again with `If-None-Match` to hear only when something changed.
#[utoipa::path(get, path = "/v1/published", operation_id = "listPublished", tag = "Published", params(FindPublished),
    responses((status = 200, body = PublishedPage), (status = 304, description = "Nothing changed")))]
pub async fn list_published(State(app): State<App>, caller: Caller, headers: HeaderMap, Query(q): Query<FindPublished>) -> Result<Response> {
    let mine = caller.clubs("content.read")?;
    if let Some(club) = q.club_id {
        caller.need_at("content.read", club)?;
    }
    let mut db = app.pool.acquire().await?;
    let mut now = now(&mut db, q.club_id).await?;
    now.versions.retain(|v| overlaps(&mine, &v.clubs));
    let known = names(&mut db, &now.versions.iter().flat_map(|v| ids_in(&v.values)).collect::<Vec<_>>()).await?;
    // The name of an image is not in a version, and changes the HTML.
    let mut asked = format!("{:?}{:?}{:?}{:?}{:?}", q.kind, q.club_id, q.path, q.after, q.limit);
    known.iter().collect::<BTreeMap<_, _>>().into_iter().for_each(|(_, n)| asked.push_str(n));
    answer(&headers, &now, &asked, || {
        let shelf = q.club_id.map(|c| Shelf::from(&now.versions, c, now.on));
        let public = |v: &&Version| now.kinds.get(&v.kind).is_some_and(|k| k.public) && v.runs(now.on);
        let wanted = |v: &&Version| q.kind.as_ref().is_none_or(|k| *k == v.kind) && q.path.as_deref().is_none_or(|p| v.text("path") == Some(p));
        let mut found: Vec<&Version> = now.versions.iter().filter(public).filter(wanted).collect();
        found.sort_by(|a, b| (!a.yes("pinned"), &a.title, a.item_id).cmp(&(!b.yes("pinned"), &b.title, b.item_id)));
        if let Some(after) = q.after {
            let at = found.iter().position(|v| v.item_id == after).ok_or_else(|| Error::invalid("after", "Start from the first page again."))?;
            found.drain(..=at);
        }
        let limit = q.limit.unwrap_or(100).clamp(1, 200) as usize;
        let more = found.len() > limit;
        found.truncate(limit);
        let next = found.last().filter(|_| more).map(|v| v.item_id);
        Ok(Json(PublishedPage { on: now.on, next, records: found.into_iter().filter_map(|v| publish(&now, v, &known, shelf.as_ref())).collect() })
            .into_response())
    })
}

/// One published record in effect today.
#[utoipa::path(get, path = "/v1/published/{id}", operation_id = "readPublished", tag = "Published", params(("id" = Uuid, Path), AtClub),
    responses((status = 200, body = Published), (status = 304, description = "Nothing changed"), (status = 404, body = Problem)))]
pub async fn read_published(State(app): State<App>, caller: Caller, headers: HeaderMap, Path(id): Path<Uuid>, Query(q): Query<AtClub>) -> Result<Response> {
    let mine = caller.clubs("content.read")?;
    if let Some(club) = q.club_id {
        caller.need_at("content.read", club)?;
    }
    let mut db = app.pool.acquire().await?;
    let mut now = now(&mut db, q.club_id).await?;
    now.versions.retain(|v| overlaps(&mine, &v.clubs));
    let found = now
        .versions
        .iter()
        .find(|v| v.item_id == id && v.runs(now.on) && now.kinds.get(&v.kind).is_some_and(|k| k.public))
        .ok_or_else(|| Error::not_found("published record"))?;
    let known = names(&mut db, &ids_in(&found.values)).await?;
    let mut asked = format!("{id}{:?}", q.club_id);
    known.iter().collect::<BTreeMap<_, _>>().into_iter().for_each(|(_, n)| asked.push_str(n));
    answer(&headers, &now, &asked, || {
        let shelf = q.club_id.map(|c| Shelf::from(&now.versions, c, now.on));
        let record = publish(&now, found, &known, shelf.as_ref()).ok_or_else(|| Error::not_found("published record"))?;
        Ok(Json(record).into_response())
    })
}
