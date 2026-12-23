//! From draft to a fixed version, and the day it starts to count.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::NaiveDate;
use harbor_core::content::Values;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::check::{first_day, look, pass};
use super::{Going, ItemAnswer, Stored, by_code, covers, differs, hold, ids_in, item, kind_of, names, reach, said, who};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::db::lock_key;
use crate::error::{Error, Problem, Result};

/// Publishes these drafts as one. The caller holds them, and has checked nothing yet.
pub(super) async fn go(tx: &mut PgConnection, caller: &Caller, set: &[Stored], asked: Option<NaiveDate>, release: Option<Uuid>) -> Result<NaiveDate> {
    let on = first_day(tx, set, asked).await?;
    let kinds = by_code(tx).await?;
    pass(&look(tx, caller, &kinds, set, on).await?)?;
    let actor = caller.actor();
    // One line stands for a release of several, and each of them has its own under it.
    let part = release.filter(|_| set.len() > 1);
    for d in set {
        let (version, number) = (Uuid::now_v7(), d.newest.unwrap_or(0) + 1);
        let was: Option<Value> = sqlx::query_scalar("SELECT body FROM catalog.standing_version WHERE item_id = $1 ORDER BY number DESC LIMIT 1")
            .bind(d.item_id)
            .fetch_optional(&mut *tx)
            .await?;
        let changed = match was.as_ref().and_then(Value::as_object) {
            Some(was) => differs(kind_of(&kinds, &d.kind)?, was, &d.body, &names(tx, &[ids_in(was), ids_in(&d.body)].concat()).await?),
            None => Value::Null,
        };
        let clubs = d.clubs();
        sqlx::query(
            "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, retires, starts_on, origin, restored_from, written_by, approval_id, published_by, release_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'harbor', $9, $10, $11, $12, $13)",
        )
        .bind(version)
        .bind(d.item_id)
        .bind(number)
        .bind(&d.title)
        .bind(Value::Object(d.body.clone()))
        .bind(&clubs)
        .bind(d.retires)
        .bind(on)
        .bind(d.restored_from)
        .bind(json!(d.writers))
        .bind(d.approval_id)
        .bind(json!(who(&actor)))
        .bind(release)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO catalog.due (version_id, club_id, starts_on) SELECT $1, id, $2 FROM platform.club WHERE cardinality($3::uuid[]) = 0 OR id = ANY($3)",
        )
        .bind(version)
        .bind(on)
        .bind(&clubs)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM catalog.draft WHERE item_id = $1").bind(d.item_id).execute(&mut *tx).await?;
        let what = if d.retires { "content.taken_away" } else { "content.published" };
        let more = json!({ "number": number, "starts_on": on, "part_of": part, "changed": changed });
        audit(tx, &actor, what, ("content", d.item_id), None, None, Some(said(&d.kind, &d.title, &d.body, more))).await?;
        event(
            tx,
            &actor,
            "content.published",
            ("content", d.item_id),
            number,
            json!({ "kind": d.kind, "version_id": version, "number": number, "starts_on": on, "retires": d.retires }),
        )
        .await?;
    }
    arrived(tx, true).await?;
    Ok(on)
}

/// One publication at a time, so that two that are fine alone cannot be wrong together.
pub(super) async fn alone(tx: &mut PgConnection) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key("content publish")).execute(tx).await?;
    Ok(())
}

/// Notes every version whose day has come at a club: once for each club, with an event. With `tell`, one that was
/// published before and waited for its day gets a line in the log.
pub(super) async fn arrived(tx: &mut PgConnection, tell: bool) -> Result<usize> {
    // The row goes with the event in one transaction, so nobody else can say it again.
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "DELETE FROM catalog.due d USING platform.club c WHERE c.id = d.club_id AND d.starts_on <= (now() AT TIME ZONE c.time_zone)::date RETURNING d.version_id, d.club_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    if rows.is_empty() {
        return Ok(0);
    }
    #[derive(sqlx::FromRow)]
    struct Come {
        id: Uuid,
        item_id: Uuid,
        kind: String,
        number: i32,
        title: String,
        #[sqlx(json)]
        body: Values,
        retires: bool,
        published_by: Value,
        waited: bool,
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
    let come: Vec<Come> =
        sqlx::query_as("SELECT id, item_id, kind, number, title, body, retires, published_by, published_at < now() AS waited FROM catalog.standing_version WHERE id = ANY($1) ORDER BY starts_on, number")
            .bind(&ids)
            .fetch_all(&mut *tx)
            .await?;
    for v in &come {
        for (_, club) in rows.iter().filter(|r| r.0 == v.id) {
            let data = json!({ "kind": v.kind, "version_id": v.id, "number": v.number, "club_id": club, "retires": v.retires });
            event(tx, &v.published_by, "content.in_effect", ("content", v.item_id), v.number, data).await?;
        }
        if tell && v.waited {
            let clubs: Vec<Uuid> = rows.iter().filter(|r| r.0 == v.id).map(|r| r.1).collect();
            let at: Vec<String> =
                sqlx::query_scalar("SELECT name FROM platform.club WHERE id = ANY($1) ORDER BY name").bind(&clubs).fetch_all(&mut *tx).await?;
            let at = if at.len() > 3 { format!("{} clubs", at.len()) } else { at.join(", ") };
            let club = if let [club] = clubs[..] { Some(club) } else { None };
            let more = json!({ "number": v.number, "at": at, "club_id": club, "state": v.retires.then_some("gone") });
            let actor = json!({ "kind": "harbor", "name": "Harbor", "started_by": v.published_by });
            audit(tx, &actor, "content.in_effect", ("content", v.item_id), None, None, Some(said(&v.kind, &v.title, &v.body, more))).await?;
        }
        if v.kind == "plan" && !v.retires {
            // Memberships, imports and exports read this copy.
            sqlx::query(
                "INSERT INTO catalog.plan AS t (id, name, description, billing_cadence, commitment_months, notice_days, people_covered, content_version_id)
                 SELECT item_id, title, body ->> 'description', body ->> 'billing_cadence', (body ->> 'commitment_months')::int, (body ->> 'notice_days')::int, coalesce((body ->> 'people_covered')::int, 1), id
                 FROM catalog.version WHERE id = $1
                 ON CONFLICT (id) DO UPDATE SET name = excluded.name, description = excluded.description, billing_cadence = excluded.billing_cadence, commitment_months = excluded.commitment_months,
                   notice_days = excluded.notice_days, people_covered = excluded.people_covered, content_version_id = excluded.content_version_id, version = t.version + 1, updated_at = now()
                 WHERE t.content_version_id IS DISTINCT FROM excluded.content_version_id",
            )
            .bind(v.id)
            .execute(&mut *tx)
            .await?;
        }
    }
    if come.iter().any(|v| matches!(v.kind.as_str(), "plan" | "entitlement")) {
        sqlx::query("SELECT catalog.note_plan_reach()").execute(&mut *tx).await?;
    }
    Ok(rows.len())
}

/// Publish a draft, now or from a later day. It becomes a version that is never edited afterwards.
/// Needs `If-Match` with the version of the draft you read.
#[utoipa::path(post, path = "/v1/content/{id}/publish", operation_id = "publishContent", tag = "Content", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = Going,
    responses((status = 200, body = ItemAnswer), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn publish_item(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<Going>) -> Result<Answer> {
    caller.need_any(&["content.publish"])?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/content/{id}/publish {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    alone(tx).await?;
    reach(tx, &caller, "content.publish", id).await?;
    let draft = hold(tx, id, expected).await?;
    if let Some(release) = draft.release_id {
        let name: String = sqlx::query_scalar("SELECT name FROM catalog.release WHERE id = $1").bind(release).fetch_one(&mut **tx).await?;
        return Err(Error::conflict(format!("This goes out with the release {name}. Publish that, or take this out of it first.")));
    }
    go(tx, &caller, &[draft], body.starts_on, None).await?;
    let made = item(tx, &caller, id).await?;
    let answer = Answer::unversioned(StatusCode::OK, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ContentCallOff)]
pub struct CallOff {
    pub version_id: Uuid,
}

/// Call off a published version before its day. What is in effect stays.
#[utoipa::path(post, path = "/v1/content/{id}/call-off", operation_id = "callOffContent", tag = "Content", params(("id" = Uuid, Path)), request_body = CallOff,
    responses((status = 200, body = ItemAnswer), (status = 409, body = Problem)))]
pub async fn call_off(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<CallOff>) -> Result<Answer> {
    caller.need_any(&["content.publish"])?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/content/{id}/call-off")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    alone(tx).await?;
    reach(tx, &caller, "content.publish", id).await?;
    let old = crate::catalog::version(tx, body.version_id).await?;
    if old.item_id != id {
        return Err(Error::not_found("version"));
    }
    covers(&caller, "content.publish", &old.clubs)?;
    // Its day may have come at one club and not yet at another. From then on it stands.
    let begun: bool = sqlx::query_scalar(
        "SELECT v.starts_on IS NULL OR EXISTS (SELECT 1 FROM platform.club c WHERE (v.clubs = '{}' OR c.id = ANY(v.clubs)) AND v.starts_on <= (now() AT TIME ZONE c.time_zone)::date)
         FROM catalog.version v WHERE v.id = $1",
    )
    .bind(old.version_id)
    .fetch_one(&mut **tx)
    .await?;
    if begun {
        return Err(Error::conflict("This is in effect already. Bring back an earlier version instead."));
    }
    let actor = caller.actor();
    let fresh = sqlx::query("INSERT INTO catalog.called_off (version_id, by) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(old.version_id)
        .bind(json!(who(&actor)))
        .execute(&mut **tx)
        .await?;
    if fresh.rows_affected() > 0 {
        sqlx::query("DELETE FROM catalog.due WHERE version_id = $1").bind(old.version_id).execute(&mut **tx).await?;
        audit(
            tx,
            &actor,
            "content.called_off",
            ("content", id),
            None,
            None,
            Some(said(&old.kind, &old.title, &old.values, json!({ "number": old.number, "starts_on": old.starts_on }))),
        )
        .await?;
        event(tx, &actor, "content.called_off", ("content", id), old.number, json!({ "kind": old.kind, "version_id": old.version_id, "number": old.number }))
            .await?;
    }
    let made = item(tx, &caller, id).await?;
    let answer = Answer::unversioned(StatusCode::OK, &made)?;
    if fresh.rows_affected() == 0 {
        change.nothing_new();
    }
    change.finish(&app, answer).await
}
