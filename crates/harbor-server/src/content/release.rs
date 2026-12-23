//! Changes that go out together, and the calendar of what is about to change.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::content;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::check::{checked, per_item};
use super::draft::day;
use super::publish::{alone, go};
use super::read::summary;
use super::{By, Found, STORED, Status, Stored, by_code, covers, drafts, ids_in, kind_of, names, overlaps, reach, seen, sees, stored, title, today};
use crate::app::App;
use crate::auth::Caller;
use crate::catalog;
use crate::change::{self, Answer, Begin, audit, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

#[derive(Serialize, FromRow, ToSchema)]
#[schema(as = ContentReleaseRow)]
pub struct ReleaseRow {
    pub id: Uuid,
    pub name: String,
    pub starts_on: Option<NaiveDate>,
    pub published_at: Option<DateTime<Utc>>,
    /// How many records are in it.
    pub items: i64,
    pub version: i32,
}

/// Releases with something in them for the clubs of the caller, or that the caller began. It counts only those records.
const RELEASES: &str = "SELECT * FROM (
   SELECT r.id, r.name, r.starts_on, r.published_at, r.version, r.created_at, r.created_by,
     (SELECT count(*) FROM catalog.draft d WHERE d.release_id = r.id AND ($1::uuid[] IS NULL OR coalesce(jsonb_array_length(d.body -> 'clubs'), 0) = 0
        OR EXISTS (SELECT 1 FROM jsonb_array_elements_text(d.body -> 'clubs') c WHERE c::uuid = ANY($1))))
     + (SELECT count(*) FROM catalog.version v WHERE v.release_id = r.id AND ($1::uuid[] IS NULL OR cardinality(v.clubs) = 0 OR v.clubs && $1)) AS items
   FROM catalog.release r) r WHERE ($1::uuid[] IS NULL OR items > 0 OR created_by ->> 'id' = $2::text)";

/// Releases that are being put together, then the ones that went out.
#[utoipa::path(get, path = "/v1/content/releases", operation_id = "listReleases", tag = "Content", responses((status = 200, body = [ReleaseRow])))]
pub async fn releases(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ReleaseRow>>> {
    let allowed = drafts(&caller)?;
    let sql = format!("{RELEASES} ORDER BY published_at DESC NULLS FIRST, starts_on NULLS LAST, created_at DESC LIMIT 100");
    Ok(Json(sqlx::query_as(fixed(sql)).bind(allowed).bind(caller.id()).fetch_all(&app.pool).await?))
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentReleaseItem)]
pub struct ReleaseItem {
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    pub summary: Vec<String>,
    pub retires: bool,
    /// Missing once it is published.
    pub status: Option<Status>,
    pub changes: Vec<content::Change>,
    /// How many things have to be put right in it.
    pub to_fix: usize,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentRelease)]
pub struct Release {
    pub id: Uuid,
    pub name: String,
    pub starts_on: Option<NaiveDate>,
    pub version: i32,
    pub created_by: By,
    pub published_at: Option<DateTime<Utc>>,
    pub published_by: Option<By>,
    pub items: Vec<ReleaseItem>,
    /// Everything the check found, for a release that has not gone out.
    pub found: Vec<Found>,
    pub ready: bool,
    pub memberships: i64,
}

#[derive(FromRow)]
struct Head {
    name: String,
    starts_on: Option<NaiveDate>,
    version: i32,
    created_by: Value,
    published_at: Option<DateTime<Utc>>,
    published_by: Option<Value>,
}

async fn head(db: &mut PgConnection, id: Uuid, lock: bool) -> Result<Head> {
    let sql = format!(
        "SELECT name, starts_on, version, created_by, published_at, published_by FROM catalog.release WHERE id = $1 {}",
        if lock { "FOR NO KEY UPDATE" } else { "" }
    );
    sqlx::query_as(fixed(sql)).bind(id).fetch_optional(db).await?.ok_or_else(|| Error::not_found("release"))
}

/// A release with nothing in it for the caller is as good as not there.
async fn in_sight(db: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<()> {
    let sql = format!("{RELEASES} AND id = $3");
    let found: Option<ReleaseRow> = sqlx::query_as(fixed(sql)).bind(sees(caller)).bind(caller.id()).bind(id).fetch_optional(db).await?;
    found.map(|_| ()).ok_or_else(|| Error::not_found("release"))
}

async fn inside(db: &mut PgConnection, release: Uuid) -> Result<Vec<Stored>> {
    // Always locked in one order, so two people never wait for each other.
    sqlx::query("SELECT 1 FROM catalog.draft WHERE release_id = $1 ORDER BY item_id FOR UPDATE").bind(release).execute(&mut *db).await?;
    let sql = format!("{STORED} WHERE d.release_id = $1 ORDER BY d.title, d.item_id");
    Ok(sqlx::query_as(fixed(sql)).bind(release).fetch_all(db).await?)
}

/// What of it is for the clubs of the caller.
async fn release(db: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<Release> {
    let h = head(db, id, false).await?;
    let allowed = sees(caller);
    let kinds = by_code(db).await?;
    let mut out = Release {
        id,
        name: h.name,
        starts_on: h.starts_on,
        version: h.version,
        created_by: super::who(&h.created_by),
        published_at: h.published_at,
        published_by: h.published_by.as_ref().map(super::who),
        items: Vec::new(),
        found: Vec::new(),
        ready: false,
        memberships: 0,
    };
    if h.published_at.is_some() {
        let went: Vec<(Uuid, Uuid)> =
            sqlx::query_as("SELECT item_id, id FROM catalog.version WHERE release_id = $1 ORDER BY title, item_id").bind(id).fetch_all(&mut *db).await?;
        for (item, version) in went {
            let here = |v: &super::VersionView| v.version_id == version && overlaps(&allowed, &content::clubs(&v.values));
            let Some(v) = super::read::versions(db, &kinds, item).await?.into_iter().find(here) else { continue };
            let kind: String = sqlx::query_scalar("SELECT kind FROM catalog.item WHERE id = $1").bind(item).fetch_one(&mut *db).await?;
            let known = names(db, &ids_in(&v.values)).await?;
            let words = summary(kind_of(&kinds, &kind)?, &v.values, &known);
            out.items.push(ReleaseItem { id: item, kind, title: v.title, summary: words, retires: v.retires, status: None, changes: v.changes, to_fix: 0 });
        }
        return Ok(out);
    }
    let sql = format!("{STORED} WHERE d.release_id = $1 ORDER BY d.title, d.item_id");
    let set: Vec<Stored> = sqlx::query_as(fixed(sql)).bind(id).fetch_all(&mut *db).await?;
    // A day that has gone by is something to put right here, and not a reason to show nothing.
    let gone = match h.starts_on {
        Some(d) => d < today(db, &[]).await?,
        None => false,
    };
    let check = checked(db, caller, &set, h.starts_on.filter(|_| !gone)).await?;
    let to_fix = per_item(&check.found);
    for d in set.iter().filter(|d| overlaps(&allowed, &d.clubs())) {
        let kind = kind_of(&kinds, &d.kind)?;
        let view = super::read::draft_view(db, kind, d).await?;
        let known = names(db, &ids_in(&d.body)).await?;
        out.items.push(ReleaseItem {
            id: d.item_id,
            kind: d.kind.clone(),
            title: title(kind, &d.body, &known),
            summary: summary(kind, &d.body, &known),
            retires: d.retires,
            status: Some(view.status),
            changes: view.changes,
            to_fix: to_fix.get(&d.item_id).copied().unwrap_or(0),
        });
    }
    out.ready = check.ready && !gone;
    out.memberships = check.memberships;
    out.found = check.found.into_iter().filter(|f| allowed.is_none() || out.items.iter().any(|i| i.id == f.id)).collect();
    Ok(out)
}

/// One release, with what is in it and what is left to do.
#[utoipa::path(get, path = "/v1/content/releases/{id}", operation_id = "readRelease", tag = "Content", params(("id" = Uuid, Path)),
    responses((status = 200, body = Release), (status = 404, body = Problem)))]
pub async fn read_release(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    drafts(&caller)?;
    let mut db = app.pool.acquire().await?;
    in_sight(&mut db, &caller, id).await?;
    let found = release(&mut db, &caller, id).await?;
    Ok(([(header::ETAG, change::etag(found.version)?)], Json(found)).into_response())
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentNewRelease)]
pub struct NewRelease {
    pub name: String,
    /// The day it should go out, in each club's own time zone. Missing is the moment it is published.
    pub starts_on: Option<NaiveDate>,
    /// Records with a draft to put in it.
    #[serde(default)]
    pub add: Vec<Uuid>,
}

fn name(text: &str) -> Result<&str> {
    match text.trim() {
        "" => Err(Error::invalid("name", "This is needed.")),
        t if t.chars().count() > 200 => Err(Error::invalid("name", "This is longer than 200 characters.")),
        t => Ok(t),
    }
}

/// Put a release together.
#[utoipa::path(post, path = "/v1/content/releases", operation_id = "addRelease", tag = "Content", request_body = NewRelease,
    responses((status = 201, body = Release), (status = 422, body = Problem)))]
pub async fn add_release(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(body): Json<NewRelease>) -> Result<Answer> {
    caller.need_any(&["content.write"])?;
    let title = name(&body.name)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/content/releases").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let id = make(tx, &caller, title, body.starts_on).await?;
    for item in &body.add {
        put_in(tx, &caller, id, *item).await?;
    }
    let made = release(tx, &caller, id).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    change.finish(&app, answer).await
}

async fn make(tx: &mut PgConnection, caller: &Caller, name: &str, starts_on: Option<NaiveDate>) -> Result<Uuid> {
    let (id, actor) = (Uuid::now_v7(), caller.actor());
    sqlx::query("INSERT INTO catalog.release (id, name, starts_on, created_by) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(name)
        .bind(starts_on)
        .bind(json!(super::who(&actor)))
        .execute(&mut *tx)
        .await?;
    audit(tx, &actor, "release.started", ("release", id), None, None, Some(json!({ "title": name, "starts_on": starts_on }))).await?;
    event(tx, &actor, "release.started", ("release", id), 1, json!({})).await?;
    Ok(id)
}

/// The caller holds the release.
async fn put_in(tx: &mut PgConnection, caller: &Caller, release: Uuid, item: Uuid) -> Result<()> {
    reach(tx, caller, "content.write", item).await?;
    let draft = stored(tx, item, true).await?.ok_or_else(|| Error::conflict("Only something with a draft can go in a release. Change it first."))?;
    if draft.release_id.is_some_and(|r| r != release) {
        return Err(Error::conflict(format!("{} is in another release already.", draft.title)));
    }
    sqlx::query("UPDATE catalog.draft SET release_id = $2 WHERE item_id = $1").bind(item).bind(release).execute(tx).await?;
    Ok(())
}

/// Puts a new record in the release of the one it was made for, starting a release when there is none.
/// With nothing being written for that one there is nothing to wait for, so the new record stays alone.
pub(super) async fn join(tx: &mut PgConnection, caller: &Caller, with: Uuid, item: Uuid) -> Result<()> {
    let places = seen(tx, caller, with).await?;
    let Some(first) = stored(tx, with, false).await? else { return Ok(()) };
    // A price for one club can be made for a plan of every club, by somebody who may not change that plan.
    if !places.iter().all(|at| covers(caller, "content.write", at).is_ok()) {
        return Ok(());
    }
    let release = match first.release_id {
        // The release is always held before what is in it, so two people never wait for each other.
        Some(r) => match head(tx, r, true).await?.published_at {
            None => r,
            Some(_) => return Ok(()),
        },
        None => {
            let made = make(tx, caller, &first.title, None).await?;
            put_in(tx, caller, made, with).await?;
            made
        }
    };
    put_in(tx, caller, release, item).await
}

/// Only what you send is changed.
#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentReleaseChange)]
pub struct ReleaseChange {
    pub name: Option<String>,
    /// `YYYY-MM-DD`, or empty for the moment it is published.
    pub starts_on: Option<String>,
    #[serde(default)]
    pub add: Vec<Uuid>,
    /// Records to take out. Their drafts stay.
    #[serde(default)]
    pub remove: Vec<Uuid>,
}

/// Change a release that has not gone out. Needs `If-Match`.
#[utoipa::path(patch, path = "/v1/content/releases/{id}", operation_id = "changeRelease", tag = "Content", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = ReleaseChange,
    responses((status = 200, body = Release), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change_release(
    State(app): State<App>,
    caller: Caller,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ReleaseChange>,
) -> Result<Answer> {
    caller.need_any(&["content.write"])?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PATCH /v1/content/releases/{id} {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    in_sight(tx, &caller, id).await?;
    let before = open_release(tx, id, expected).await?;
    let title = body.name.as_deref().map(name).transpose()?.unwrap_or(&before.name);
    let starts_on = match &body.starts_on {
        Some(text) => day("starts_on", text)?,
        None => before.starts_on,
    };
    if title != before.name || starts_on != before.starts_on {
        all_of_it(tx, &caller, "content.write", id).await?;
    }
    for item in &body.add {
        put_in(tx, &caller, id, *item).await?;
    }
    for item in &body.remove {
        let Some(d) = stored(tx, *item, true).await?.filter(|d| d.release_id == Some(id)) else { continue };
        reach(tx, &caller, "content.write", d.item_id).await?;
        sqlx::query("UPDATE catalog.draft SET release_id = NULL WHERE item_id = $1").bind(item).execute(&mut **tx).await?;
    }
    sqlx::query("UPDATE catalog.release SET name = $2, starts_on = $3, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(title)
        .bind(starts_on)
        .execute(&mut **tx)
        .await?;
    let (was, is) = (
        json!({ "title": (title != before.name).then_some(&before.name), "starts_on": before.starts_on.filter(|_| starts_on != before.starts_on) }),
        json!({ "title": title, "starts_on": starts_on, "added": body.add.len(), "removed": body.remove.len() }),
    );
    audit(tx, &caller.actor(), "release.changed", ("release", id), None, Some(was), Some(is)).await?;
    event(tx, &caller.actor(), "release.changed", ("release", id), expected + 1, json!({})).await?;
    let made = release(tx, &caller, id).await?;
    let answer = Answer::new(StatusCode::OK, expected + 1, &made)?;
    change.finish(&app, answer).await
}

/// The name and the day of a release, and sending it out, are for everything in it.
async fn all_of_it(tx: &mut PgConnection, caller: &Caller, permission: &str, id: Uuid) -> Result<()> {
    let items: Vec<Uuid> = sqlx::query_scalar("SELECT item_id FROM catalog.draft WHERE release_id = $1").bind(id).fetch_all(&mut *tx).await?;
    for item in items {
        reach(tx, caller, permission, item).await.map_err(|e| match e {
            Error::Told(_) => Error::forbidden("Something in this release is for clubs your role does not cover."),
            e => e,
        })?;
    }
    Ok(())
}

async fn open_release(tx: &mut PgConnection, id: Uuid, expected: i32) -> Result<Head> {
    let found = head(tx, id, true).await?;
    if found.published_at.is_some() {
        return Err(Error::conflict("This release has gone out. Start a new one."));
    }
    if found.version != expected {
        return Err(Error::stale());
    }
    Ok(found)
}

/// Publish everything in a release, all of it or nothing.
#[utoipa::path(post, path = "/v1/content/releases/{id}/publish", operation_id = "publishRelease", tag = "Content", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = Release), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn publish_release(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["content.publish"])?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &(), &format!("POST /v1/content/releases/{id}/publish {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    alone(tx).await?;
    in_sight(tx, &caller, id).await?;
    let before = open_release(tx, id, expected).await?;
    let set = inside(tx, id).await?;
    all_of_it(tx, &caller, "content.publish", id).await?;
    if set.is_empty() {
        return Err(Error::conflict("There is nothing in this release yet."));
    }
    let on = go(tx, &caller, &set, before.starts_on, Some(id)).await?;
    let actor = caller.actor();
    sqlx::query("UPDATE catalog.release SET starts_on = $2, published_at = now(), published_by = $3, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(on)
        .bind(json!(super::who(&actor)))
        .execute(&mut **tx)
        .await?;
    let first = set[0].clubs();
    let club = first.first().filter(|_| first.len() == 1 && set.iter().all(|d| d.clubs() == first));
    let part = (set.len() > 1).then_some(id);
    let after = json!({ "title": before.name, "count": set.len(), "starts_on": on, "part_of": part, "club_id": club });
    audit(tx, &actor, "release.published", ("release", id), None, None, Some(after)).await?;
    event(
        tx,
        &actor,
        "release.published",
        ("release", id),
        expected + 1,
        json!({ "starts_on": on, "items": set.iter().map(|d| d.item_id).collect::<Vec<_>>() }),
    )
    .await?;
    let made = release(tx, &caller, id).await?;
    let answer = Answer::new(StatusCode::OK, expected + 1, &made)?;
    change.finish(&app, answer).await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Between {
    pub from: NaiveDate,
    pub to: NaiveDate,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentComing)]
pub struct Coming {
    pub on: NaiveDate,
    /// `starts` or `goes` for a published version, `ends` for the last day of a price, an offer or
    /// news, and `planned` for a release that is not published yet.
    pub what: String,
    /// The record, or the release when it is planned.
    pub id: Uuid,
    pub kind: Option<String>,
    pub title: String,
    pub summary: Vec<String>,
    pub clubs: Vec<Uuid>,
    pub release: Option<String>,
}

/// What changes for members between two days.
#[utoipa::path(get, path = "/v1/content/calendar", operation_id = "readContentCalendar", tag = "Content", params(Between), responses((status = 200, body = [Coming])))]
pub async fn calendar(State(app): State<App>, caller: Caller, Query(q): Query<Between>) -> Result<Json<Vec<Coming>>> {
    let allowed = drafts(&caller)?;
    if q.to < q.from || (q.to - q.from).num_days() > 400 {
        return Err(Error::invalid("to", "Ask for a year or less."));
    }
    let mut db = app.pool.acquire().await?;
    let kinds = by_code(&mut db).await?;
    let sql = format!(
        "SELECT {}, v.retires, (SELECT name FROM catalog.release WHERE id = v.release_id) AS release FROM catalog.standing_version v WHERE v.starts_on BETWEEN $1 AND $2 ORDER BY v.starts_on, v.title, v.id",
        catalog::COLUMNS
    );
    #[derive(FromRow)]
    struct Starting {
        #[sqlx(flatten)]
        version: catalog::Version,
        retires: bool,
        release: Option<String>,
    }
    let starting: Vec<Starting> = sqlx::query_as(fixed(sql)).bind(q.from).bind(q.to).fetch_all(&mut *db).await?;
    let ending: Vec<catalog::Version> =
        catalog::in_effect(&mut db, &[], None, q.to).await?.into_iter().filter(|v| v.date("ends_on").is_some_and(|d| d >= q.from && d <= q.to)).collect();
    let known = names(&mut db, &starting.iter().map(|s| &s.version).chain(&ending).flat_map(|v| ids_in(&v.values)).collect::<Vec<_>>()).await?;
    let mut out = Vec::new();
    let mut put = |v: &catalog::Version, on: NaiveDate, what: &str, release: Option<String>| -> Result<()> {
        if overlaps(&allowed, &v.clubs) {
            let kind = kind_of(&kinds, &v.kind)?;
            out.push(Coming {
                on,
                what: what.into(),
                id: v.item_id,
                kind: Some(v.kind.clone()),
                title: title(kind, &v.values, &known),
                summary: summary(kind, &v.values, &known),
                clubs: v.clubs.clone(),
                release,
            });
        }
        Ok(())
    };
    for s in starting {
        if let Some(on) = s.version.starts_on {
            put(&s.version, on, if s.retires { "goes" } else { "starts" }, s.release)?;
        }
    }
    for v in &ending {
        if let Some(on) = v.date("ends_on") {
            put(v, on, "ends", None)?;
        }
    }
    let sql = format!("{RELEASES} AND published_at IS NULL AND starts_on BETWEEN $3 AND $4");
    let planned: Vec<ReleaseRow> = sqlx::query_as(fixed(sql)).bind(&allowed).bind(caller.id()).bind(q.from).bind(q.to).fetch_all(&mut *db).await?;
    out.extend(planned.into_iter().filter_map(|r| {
        Some(Coming { on: r.starts_on?, what: "planned".into(), id: r.id, kind: None, title: r.name, summary: Vec::new(), clubs: Vec::new(), release: None })
    }));
    out.sort_by(|a, b| (a.on, &a.title).cmp(&(b.on, &b.title)));
    Ok(Json(out))
}
