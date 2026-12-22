//! From draft to a fixed version, and the day it starts to count.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::check::{first_day, look, pass};
use super::{Going, ItemAnswer, Stored, by_code, covers, hold, item, reach, who};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::db::lock_key;
use crate::error::{Error, Problem, Result};

/// What the log says about the amount of a draft and the one club it is for, when it has them.
pub(super) fn costs(d: &Stored, mut said: Value) -> Value {
    if let Some(amount) = d.body.get("amount") {
        said["amount_minor"] = amount["amount_minor"].clone();
        said["currency"] = amount["currency"].clone();
    }
    if let [club] = d.clubs().as_slice() {
        said["club_id"] = json!(club);
    }
    said
}

/// Publishes these drafts as one. The caller holds them, and has checked nothing yet. With `part_of`, the
/// caller writes the line in the log that stands for all of them.
pub(super) async fn go(
    tx: &mut PgConnection,
    caller: &Caller,
    set: &[Stored],
    asked: Option<NaiveDate>,
    release: Option<Uuid>,
    part_of: Option<Uuid>,
) -> Result<NaiveDate> {
    let on = first_day(tx, set, asked).await?;
    let kinds = by_code(tx).await?;
    pass(&look(tx, caller, &kinds, set, on).await?)?;
    let actor = caller.actor();
    for d in set {
        let (version, number) = (Uuid::now_v7(), d.newest.unwrap_or(0) + 1);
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
        let mut said = costs(d, json!({ "kind": d.kind, "title": d.title, "number": number, "starts_on": on, "retires": d.retires }));
        if let Some(whole) = part_of {
            said["part_of"] = json!(whole);
        }
        audit(tx, &actor, "content.published", ("content", d.item_id), None, None, Some(said)).await?;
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
    if set.iter().any(|d| matches!(d.kind.as_str(), "plan" | "price")) {
        super::new_members::tidy(tx).await?;
    }
    arrived(tx).await?;
    Ok(on)
}

/// One publication at a time, so that two that are fine alone cannot be wrong together.
pub(super) async fn alone(tx: &mut PgConnection) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key("content publish")).execute(tx).await?;
    Ok(())
}

/// Notes every version whose day has come at a club: once for each club, with an event.
pub(super) async fn arrived(tx: &mut PgConnection) -> Result<usize> {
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
        retires: bool,
        published_by: Value,
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
    let come: Vec<Come> =
        sqlx::query_as("SELECT id, item_id, kind, number, retires, published_by FROM catalog.standing_version WHERE id = ANY($1) ORDER BY starts_on, number")
            .bind(&ids)
            .fetch_all(&mut *tx)
            .await?;
    for v in &come {
        for (_, club) in rows.iter().filter(|r| r.0 == v.id) {
            let data = json!({ "kind": v.kind, "version_id": v.id, "number": v.number, "club_id": club, "retires": v.retires });
            event(tx, &v.published_by, "content.in_effect", ("content", v.item_id), v.number, data).await?;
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
    go(tx, &caller, &[draft], body.starts_on, None, None).await?;
    let made = item(tx, &caller, id).await?;
    let answer = Answer { status: StatusCode::OK, version: None, body: serde_json::to_value(&made)? };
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
            Some(json!({ "kind": old.kind, "title": old.title, "number": old.number, "starts_on": old.starts_on })),
        )
        .await?;
        event(tx, &actor, "content.called_off", ("content", id), old.number, json!({ "kind": old.kind, "version_id": old.version_id, "number": old.number }))
            .await?;
    }
    let made = item(tx, &caller, id).await?;
    let answer = Answer { status: StatusCode::OK, version: None, body: serde_json::to_value(&made)? };
    change.finish(&app, answer).await
}
