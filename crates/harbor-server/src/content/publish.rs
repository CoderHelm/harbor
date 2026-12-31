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
use super::{Going, ItemAnswer, Stored, by_code, covers, hold, item, reach, said, who};
use crate::app::App;
use crate::auth::Caller;
use crate::bulk::actions::Part;
use crate::change::{self, Answer, Begin, audit, event};
use crate::db::lock_key;
use crate::error::{Error, Problem, Result, Sent};

/// Publishes these drafts as one. The caller holds them, and has checked nothing yet. `part` is the larger work they belong to,
/// when that is no release.
pub(super) async fn go(
    tx: &mut PgConnection,
    caller: &Caller,
    set: &[Stored],
    asked: Option<NaiveDate>,
    release: Option<Uuid>,
    part: Option<Part>,
) -> Result<NaiveDate> {
    let kinds = by_code(tx).await?;
    let on = first_day(tx, &kinds, set, asked).await?;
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
        let what = if d.retires { "content.taken_away" } else { "content.published" };
        let more = json!({ "number": number, "starts_on": on, "part_of": part.map(|p| p.of).or(release), "count": part.map(|p| p.count).or(release.map(|_| set.len() as i64)) });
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
        "DELETE FROM catalog.due d USING platform.club c WHERE c.id = d.club_id AND d.starts_on <= platform.local(now(), c.zone_moments, c.zone_offsets)::date RETURNING d.version_id, d.club_id",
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
                "INSERT INTO catalog.plan AS t (id, name, description, billing_cadence, commitment_months, notice_days, at_clubs, people_covered, joining_fee, joining_fee_tax, coaching, content_version_id)
                 SELECT item_id, title, body ->> 'description', body ->> 'billing_cadence', (body ->> 'commitment_months')::int, (body ->> 'notice_days')::int, coalesce(body -> 'at_clubs', '[]'), coalesce((body ->> 'people_covered')::int, 1),
                   body -> 'joining_fee', body ->> 'joining_fee_tax', coalesce((body ->> 'coaching')::boolean, false), id
                 FROM catalog.version WHERE id = $1
                 ON CONFLICT (id) DO UPDATE SET name = excluded.name, description = excluded.description, billing_cadence = excluded.billing_cadence, commitment_months = excluded.commitment_months,
                   notice_days = excluded.notice_days, at_clubs = excluded.at_clubs, people_covered = excluded.people_covered, joining_fee = excluded.joining_fee, joining_fee_tax = excluded.joining_fee_tax,
                   coaching = excluded.coaching, content_version_id = excluded.content_version_id, version = t.version + 1, updated_at = now()
                 WHERE t.content_version_id IS DISTINCT FROM excluded.content_version_id",
            )
            .bind(v.id)
            .execute(&mut *tx)
            .await?;
        }
        if v.kind == "freeze_kind" && !v.retires {
            // A freeze that was made is kept under the code, so that stays when the name changes.
            sqlx::query(
                "INSERT INTO memberships.freeze_kind AS k (code, name, has_fee, counts, position, item_id)
                 SELECT CASE WHEN n.code = '' OR EXISTS (SELECT 1 FROM memberships.freeze_kind WHERE code = n.code) THEN v.item_id::text ELSE n.code END,
                   v.title, true, true, (SELECT coalesce(max(position), 0) + 1 FROM memberships.freeze_kind), v.item_id
                 FROM catalog.version v CROSS JOIN LATERAL (SELECT trim('_' FROM regexp_replace(lower(v.title), '[^a-z0-9]+', '_', 'g')) AS code) n WHERE v.id = $1
                 ON CONFLICT (item_id) DO UPDATE SET name = excluded.name",
            )
            .bind(v.id)
            .execute(&mut *tx)
            .await?;
        }
    }
    if come.iter().any(|v| v.kind == "reason") {
        // One that was taken away is no longer offered. What was counted under it stays.
        sqlx::query(
            "INSERT INTO memberships.reason AS r (id, name, for_leaving, for_freezing, about_health, offered, sort)
             SELECT item_id, title, coalesce((body ->> 'for_leaving')::boolean, false), coalesce((body ->> 'for_freezing')::boolean, false), coalesce((body ->> 'about_health')::boolean, false),
               NOT retires, (SELECT coalesce(max(sort), 0) + 1 FROM memberships.reason WHERE sort < 1000)
             FROM (SELECT DISTINCT ON (item_id) * FROM catalog.standing_version WHERE id = ANY($1) ORDER BY item_id, starts_on DESC, number DESC) v
             WHERE item_id IN (SELECT id FROM catalog.item WHERE kind = 'reason')
             ON CONFLICT (id) DO UPDATE SET offered = excluded.offered, name = CASE WHEN excluded.offered THEN excluded.name ELSE r.name END,
               for_leaving = CASE WHEN excluded.offered THEN excluded.for_leaving ELSE r.for_leaving END, for_freezing = CASE WHEN excluded.offered THEN excluded.for_freezing ELSE r.for_freezing END,
               about_health = CASE WHEN excluded.offered THEN excluded.about_health ELSE r.about_health END",
        )
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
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
pub async fn publish_item(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Going>) -> Result<Answer> {
    caller.need_any(&["content.publish"])?;
    let Json(body) = body?;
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
pub async fn call_off(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<CallOff>) -> Result<Answer> {
    caller.need_any(&["content.publish"])?;
    let Json(body) = body?;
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
        "SELECT v.starts_on IS NULL OR EXISTS (SELECT 1 FROM platform.club c WHERE (v.clubs = '{}' OR c.id = ANY(v.clubs)) AND v.starts_on <= platform.local(now(), c.zone_moments, c.zone_offsets)::date)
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
    change.finish(&app, answer).await
}
