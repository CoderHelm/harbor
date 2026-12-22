//! Which system charges a club. The database refuses a charge or a bill from the wrong one,
//! and what is here only says so in words before it comes to that.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::ready;
use crate::app::App;
use crate::auth::Caller;
use crate::billing::settings;
use crate::change::{Answer, audit, event};
use crate::error::{Error, Problem, Result};

#[derive(Serialize, FromRow, ToSchema)]
pub struct Charging {
    /// `card` or `bank`.
    pub kind: String,
    /// `old` while the system the club came from still charges, or `harbor`.
    pub owner: String,
    /// The first day Harbor bills.
    pub from_on: Option<NaiveDate>,
    pub set_by: Option<String>,
    pub updated_at: DateTime<Utc>,
    pub version: i32,
}

pub async fn of(db: &mut PgConnection, club: Uuid) -> Result<Vec<Charging>> {
    Ok(sqlx::query_as(
        "SELECT kind, owner, from_on, set_by ->> 'name' AS set_by, updated_at, version FROM billing.charging WHERE club_id = $1 ORDER BY kind DESC",
    )
    .bind(club)
    .fetch_all(db)
    .await?)
}

/// Whether Harbor may charge a card or a bank account at a club today.
pub async fn ours(db: &mut PgConnection, club: Uuid, kind: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT billing.harbor_charges($1, $2, billing.today($1))").bind(club).bind(kind).fetch_one(db).await?)
}

/// Who charges a club. Empty for one that never had another system, where Harbor does.
#[utoipa::path(get, path = "/v1/clubs/{id}/charging", operation_id = "readCharging", tag = "Moving payments", params(("id" = Uuid, Path)), responses((status = 200, body = [Charging])))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<Charging>>> {
    caller.need_at("billing.read", id)?;
    Ok(Json(of(&mut *app.pool.acquire().await?, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ChargingChange {
    /// `card`, `bank`, or both when left out.
    pub kind: Option<String>,
    /// `harbor` to take over, or `old` to give it back.
    pub owner: String,
    /// The first day Harbor bills. Needed to take over.
    pub from_on: Option<NaiveDate>,
    /// Said by whoever does it: the old system will not charge from that day on.
    #[serde(default)]
    pub old_system_stopped: bool,
    pub reason: Option<String>,
}

/// Hand the charging of a club to Harbor, or back to the old system. Harbor only takes over once
/// nothing is left to look at, apart from what somebody accepted by name.
#[utoipa::path(post, path = "/v1/clubs/{id}/charging", operation_id = "changeCharging", tag = "Moving payments", params(("id" = Uuid, Path)), request_body = ChargingChange,
    responses((status = 200, body = [Charging]), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn change(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<ChargingChange>) -> Result<Answer> {
    caller.need_at("billing.write", id)?;
    caller.need_at("settings.manage", id)?;
    let kinds = match body.kind.as_deref() {
        None => vec!["card", "bank"],
        Some(k @ ("card" | "bank")) => vec![k],
        Some(_) => return Err(Error::invalid("kind", "Choose card or bank, or leave it out for both.")),
    };
    let mut change = begin!(app, caller, headers, body, &format!("POST /v1/clubs/{id}/charging"));
    let tx = &mut change.tx;
    let club = settings::club(tx, id).await?;
    // A run that is about to start waits here, and then sees who charges now.
    sqlx::query("SELECT club_id FROM billing.club_settings WHERE club_id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    let before = of(tx, id).await?;
    let busy: Option<i32> = sqlx::query_scalar("SELECT 1 FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state IN ('running', 'paused') LIMIT 1")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
    if busy.is_some() {
        return Err(Error::conflict("A billing run has started and is not finished. Finish it first."));
    }
    let actor = caller.actor();
    let (from_on, done) = match body.owner.as_str() {
        "harbor" => {
            let from = body.from_on.ok_or_else(|| Error::invalid("from_on", "Choose the first day Harbor bills."))?;
            if from < club.today - Days::new(31) || from > club.today + Days::new(62) {
                return Err(Error::invalid("from_on", "Choose a day within a month before today or two months after."));
            }
            if !body.old_system_stopped {
                return Err(Error::invalid("old_system_stopped", "Say that the old system will not charge from this day on. Otherwise members pay twice."));
            }
            let kind = if kinds.len() == 1 { Some(kinds[0]) } else { None };
            let state = ready::payments_ready(tx, id, kind, Some(from)).await?;
            if !state.ready {
                let open: i64 = state.blockers.iter().map(|b| b.count - b.accepted).sum();
                return Err(Error::conflict(format!(
                    "Harbor cannot take over yet. {open} {} still to be looked at.",
                    if open == 1 { "thing has" } else { "things have" }
                )));
            }
            (Some(from), "charging.taken_over")
        }
        "old" => {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM billing.payment WHERE club_id = $1 AND how = ANY($2) AND cause <> 'history' AND state IN ('sent', 'unknown', 'pending')",
            )
            .bind(id)
            .bind(&kinds)
            .fetch_one(&mut **tx)
            .await?;
            if waiting > 0 {
                return Err(Error::conflict(format!(
                    "{waiting} payments Harbor asked for have no answer yet. Wait for them, or the old system may charge the same members again."
                )));
            }
            if body.reason.as_deref().is_none_or(|r| r.trim().is_empty()) {
                return Err(Error::invalid("reason", "Say why the old system charges again."));
            }
            (None, "charging.given_back")
        }
        _ => return Err(Error::invalid("owner", "Choose harbor or old.")),
    };
    for kind in &kinds {
        sqlx::query(
            "INSERT INTO billing.charging AS c (club_id, kind, owner, from_on, set_by) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (club_id, kind) DO UPDATE SET owner = excluded.owner, from_on = excluded.from_on, set_by = excluded.set_by, version = c.version + 1, updated_at = now()",
        )
        .bind(id)
        .bind(kind)
        .bind(&body.owner)
        .bind(from_on)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    }
    // What was worked out before went by the old answer.
    sqlx::query("UPDATE billing.run SET state = 'dropped', updated_at = now(), version = version + 1 WHERE club_id = $1 AND kind = 'bill' AND state IN ('previewing', 'ready')").bind(id).execute(&mut **tx).await?;
    let was: Vec<_> = before.iter().map(|b| json!({ "kind": b.kind, "owner": b.owner, "from_on": b.from_on })).collect();
    audit(tx, &actor, done, ("club", id), None, Some(json!(was)), Some(json!({ "kinds": kinds, "from_on": from_on, "reason": body.reason }))).await?;
    event(tx, &actor, done, ("club", id), 1, json!({ "kinds": kinds, "from_on": from_on })).await?;
    let answer = Answer { status: StatusCode::OK, version: None, body: serde_json::to_value(of(tx, id).await?)? };
    change.finish(&app, answer).await
}

/// What Harbor charged since it took over, by membership and days, for an old system that takes over again.
#[utoipa::path(get, path = "/v1/clubs/{id}/charging/billed.csv", operation_id = "downloadBilledDays", tag = "Moving payments", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn billed(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<axum::response::Response> {
    caller.need_at("billing.read", id)?;
    let rows: Vec<(String, String, String, String, String, String, String, String)> = sqlx::query_as(
        "SELECT coalesce((SELECT source_key FROM platform.import_record WHERE target_id = m.id AND file = 'memberships' ORDER BY source LIMIT 1), m.id::text),
           coalesce((SELECT source_key FROM platform.import_record WHERE target_id = a.person_id AND file = 'people' ORDER BY source LIMIT 1), a.person_id::text, ''),
           d.first_day::text, d.last_day::text, coalesce(d.amount_minor, 0)::text, a.currency::text,
           coalesce((SELECT string_agg(DISTINCT p.state, ' ') FROM billing.invoice_line l JOIN billing.payment p ON p.invoice_id = l.invoice_id WHERE l.membership_id = m.id AND l.period_start = d.first_day), 'not charged'),
           coalesce((SELECT string_agg(DISTINCT p.provider_ref, ' ') FROM billing.invoice_line l JOIN billing.payment p ON p.invoice_id = l.invoice_id WHERE l.membership_id = m.id AND l.period_start = d.first_day), '')
         FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id JOIN billing.account a ON a.id = m.account_id
         WHERE m.club_id = $1 AND d.billed_by = 'harbor' ORDER BY d.first_day, 2, 1",
    )
    .bind(id)
    .fetch_all(&app.pool)
    .await?;
    let mut csv = csv::Writer::from_writer(Vec::new());
    csv.write_record(["membership", "payer", "first_day", "last_day", "amount", "currency", "payment", "payment_ref"]).map_err(|e| Error::Broken(e.into()))?;
    for (membership, payer, from, to, amount, currency, state, reference) in rows {
        let amount = harbor_core::money::format(amount.parse().unwrap_or(0), &currency);
        csv.write_record([&membership, &payer, &from, &to, &amount, &currency, &state, &reference]).map_err(|e| Error::Broken(e.into()))?;
    }
    super::history::file("billed-by-harbor.csv", csv)
}
