//! Changes take effect on their day. This looks at every membership whose day has come, one at a
//! time, so it can stop anywhere. A day nobody ran it is made up for, in order.

use std::time::Instant;

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::Connection;
use uuid::Uuid;

use super::changes::rewrite;
use super::store;
use crate::app::App;
use crate::change::{audit, event};
use crate::error::Result;

/// Returns whether everything due is done. When it is not, start it again.
pub async fn run(app: &App, now: DateTime<Utc>, deadline: Option<Instant>) -> Result<bool> {
    let mut last = Uuid::nil();
    let here = store::run_here(&mut *app.pool.acquire().await?).await?;
    let sql = format!(
        "SELECT m.id FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id
         WHERE m.state <> 'ended' AND m.id > $1 AND (m.next_on IS NULL OR m.next_on <= platform.local($2, c.zone_moments, c.zone_offsets)::date) AND {here} ORDER BY m.id LIMIT 200"
    );
    loop {
        let ready: Vec<(Uuid,)> = sqlx::query_as(crate::db::fixed(sql.clone())).bind(last).bind(now).fetch_all(&app.pool).await?;
        if ready.is_empty() {
            return Ok(true);
        }
        for (id,) in ready {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Ok(false);
            }
            // One that cannot be read must not keep the others waiting. It is tried again next time.
            if let Err(e) = one(app, id, now).await {
                tracing::error!(error = %e, membership = %id, "a membership could not be brought up to date");
            }
            last = id;
        }
    }
}

async fn one(app: &App, id: Uuid, now: DateTime<Utc>) -> Result<()> {
    let mut db = app.pool.acquire().await?;
    let mut tx = db.begin().await?;
    store::hold(&mut tx, Some(id), &[]).await?;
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
