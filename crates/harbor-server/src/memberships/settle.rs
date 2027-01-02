//! Changes take effect on their day. This looks at every membership whose day has come, one at a
//! time, so it can stop anywhere. A day nobody ran it is made up for, in order.

use std::collections::HashSet;
use std::time::Instant;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::changes::rewrite;
use super::store;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{audit, event};
use crate::error::{Error, Problem, Result};

/// How long one that failed is left alone. The regular work comes every hour, so this is once a day.
const AGAIN: Duration = Duration::hours(23);

/// Returns whether everything due is done. When it is not, start it again.
pub async fn run(app: &App, now: DateTime<Utc>, deadline: Option<Instant>) -> Result<bool> {
    let mut last = Uuid::nil();
    let here = store::run_here(&mut *app.pool.acquire().await?).await?;
    let sql = format!(
        "SELECT m.id FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id
         WHERE m.state <> 'ended' AND m.id > $1 AND (m.next_on IS NULL OR m.next_on <= platform.local($2, c.zone_moments, c.zone_offsets)::date) AND {here}
           AND NOT EXISTS (SELECT 1 FROM platform.job_try t WHERE t.kind = 'membership' AND t.job_id = m.id AND t.last_at > $3 AND t.last_at >= m.updated_at) ORDER BY m.id LIMIT 200"
    );
    loop {
        let ready: Vec<(Uuid,)> = sqlx::query_as(crate::db::fixed(sql.clone())).bind(last).bind(now).bind(now - AGAIN).fetch_all(&app.pool).await?;
        if ready.is_empty() {
            return Ok(true);
        }
        for (id,) in ready {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Ok(false);
            }
            // One that cannot be read must not keep the others waiting.
            if let Err(e) = one(app, id, now).await {
                failed(app, id, now, &e).await?;
            }
            last = id;
        }
    }
}

/// Notes it for the people who look after it, and for the next try. Only the first time is an error.
async fn failed(app: &App, id: Uuid, now: DateTime<Utc>, why: &Error) -> Result<()> {
    let tries: i16 = sqlx::query_scalar(
        "INSERT INTO platform.job_try AS t (kind, job_id, tries, last_at) VALUES ('membership', $1, 1, $2)
         ON CONFLICT (kind, job_id) DO UPDATE SET tries = least(t.tries, 999) + 1, last_at = excluded.last_at RETURNING tries",
    )
    .bind(id)
    .bind(now)
    .fetch_one(&app.pool)
    .await?;
    if tries == 1 {
        tracing::error!(error = %why, membership = %id, "a membership could not be brought up to date");
    } else {
        tracing::warn!(error = %why, membership = %id, tries, "a membership still cannot be brought up to date");
    }
    Ok(())
}

/// Brings those of these up to date whose day has come, and gives back the ones that could not be.
pub(crate) async fn catch_up(app: &App, memberships: &[Uuid]) -> Result<HashSet<Uuid>> {
    let here = store::run_here(&mut *app.pool.acquire().await?).await?;
    let sql = format!(
        "SELECT m.id FROM memberships.membership m WHERE m.id = ANY($1) AND m.state <> 'ended' AND {here}
           AND (m.next_on <= platform.today(m.club_id) OR EXISTS (SELECT 1 FROM platform.job_try t WHERE t.kind = 'membership' AND t.job_id = m.id)) ORDER BY m.id"
    );
    let late: Vec<Uuid> = sqlx::query_scalar(crate::db::fixed(sql)).bind(memberships).fetch_all(&app.pool).await?;
    let mut left = HashSet::new();
    for id in late {
        let now = Utc::now();
        if let Err(e) = one(app, id, now).await {
            failed(app, id, now, &e).await?;
            left.insert(id);
        }
    }
    Ok(left)
}

/// It is up to date, so nothing is noted about it any more.
pub(super) async fn is_right(db: &mut PgConnection, id: Uuid) -> Result<()> {
    sqlx::query("DELETE FROM platform.job_try WHERE kind = 'membership' AND job_id = $1").bind(id).execute(db).await?;
    Ok(())
}

/// Tries again to bring a membership up to date that Harbor could not. Only a person can. Nothing happens to one that is up to date.
#[utoipa::path(post, path = "/v1/memberships/{id}/catch-up", operation_id = "catchUpMembership", tag = "Memberships", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn again(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<StatusCode> {
    caller.person()?;
    caller.need_any(&["memberships.write"])?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM memberships.membership WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    caller.need_of("memberships.write", club.ok_or_else(|| Error::not_found("membership"))?, "membership")?;
    if catch_up(&app, &[id]).await?.is_empty() {
        return Ok(StatusCode::NO_CONTENT);
    }
    Err(Error::conflict("Harbor still can't update this membership. Ask the people who run your Harbor to look at it."))
}

async fn one(app: &App, id: Uuid, now: DateTime<Utc>) -> Result<()> {
    let mut db = app.pool.acquire().await?;
    let mut tx = db.begin().await?;
    let r = store::open_at(&mut tx, id, now).await?;
    let new = r.row.next_on.is_none();
    // Someone may have changed it while this waited.
    if r.row.state == "ended" || r.row.next_on.is_some_and(|d| d > r.today) {
        return Ok(());
    }
    let built = r.built()?;
    let life = &built.life;
    let mut due: Vec<_> = r.changes.iter().filter(|c| c.state == "scheduled" && c.effective_on <= r.today).collect();
    due.sort_by_key(|c| (c.effective_on, c.number));
    let done: Vec<Uuid> = due.iter().map(|c| c.id).collect();
    let version = if r.row.how.is_none() { store::write_brought(&mut tx, &r, life).await? } else { rewrite(&mut tx, &r, &built, &done).await? };
    if new && r.changes.is_empty() && life.state_on(r.today).text() == r.row.state {
        // Only its next day was worked out. Nothing about it is different.
        tx.commit().await?;
        return Ok(());
    }
    let actor = json!({ "kind": "clock", "name": "Harbor" });
    let holder = super::changes::holder(&r, life);
    // Each day in order, as if this had run every day.
    let mut days: Vec<_> = due.iter().map(|c| c.effective_on).collect();
    let since = r.row.next_on.unwrap_or(r.today);
    days.extend(life.turns().into_iter().filter(|d| *d >= since && *d <= r.today));
    days.push(r.today);
    days.sort();
    days.dedup();
    let mut state = r.row.state.clone();
    for day in days {
        for c in due.iter().filter(|c| c.effective_on == day) {
            let idle = built.idle.iter().any(|i| i.0 == c.id);
            sqlx::query("UPDATE memberships.membership_change SET state = $2, settled_at = now() WHERE id = $1")
                .bind(c.id)
                .bind(if idle { "passed_over" } else { "done" })
                .execute(&mut *tx)
                .await?;
            let what = if idle { "membership.change_passed_over" } else { "membership.change_applied" };
            let data = json!({ "change_id": c.id, "kind": c.details.0.kind(), "effective_on": day });
            event(&mut tx, &actor, what, ("membership", id), version, data).await?;
        }
        let then = life.state_on(day).text();
        if then != state {
            let data = json!({ "from": state, "to": then, "on": day });
            event(&mut tx, &actor, "membership.state_changed", ("membership", id), version, data).await?;
            audit(
                &mut tx,
                &actor,
                "membership.state_changed",
                ("membership", id),
                holder,
                Some(json!({ "state": state })),
                Some(json!({ "state": then, "on": day, "plan": life.term_on(day).plan })),
            )
            .await?;
            state = then.into();
        }
    }
    tx.commit().await?;
    Ok(())
}
