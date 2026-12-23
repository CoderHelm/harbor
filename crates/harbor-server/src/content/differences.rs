//! What was published about unpaid balances, bookings and accounting, where Harbor follows something else.
//!
//! These have their own pages now and are no longer published. Whoever looks after the rules is told once, with
//! both, and nothing is changed for them.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use harbor_core::content::Values;
use serde::Serialize;
use serde_json::json;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{OpenClub, open_clubs, today, who};
use crate::app::App;
use crate::auth::Caller;
use crate::catalog::{self, Version};
use crate::change::{self, Answer, Begin, audit};
use crate::error::{Error, Problem, Result};

/// The same two answers for one or more places.
#[derive(Serialize, ToSchema)]
#[schema(as = ContentUnlike)]
pub struct Unlike {
    /// Clubs, or a plan at a club.
    pub places: Vec<String>,
    pub published: String,
    /// What Harbor does.
    pub applied: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ContentDifference)]
pub struct Difference {
    pub version_id: Uuid,
    /// The record it is from.
    pub id: Uuid,
    pub kind: String,
    pub title: String,
    pub lines: Vec<Unlike>,
}

/// Published answers beside the applied ones, for each place where they are not the same.
type Pairs = BTreeMap<(String, String), Vec<String>>;

fn times(n: i64, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

async fn debts(db: &mut PgConnection, v: &Version, clubs: &[&OpenClub]) -> Result<Pairs> {
    let word = |action: &str| match action {
        "retry" => "try the payment again",
        "message" => "send a message",
        "call" | "person" => "ask staff to call",
        "stop_booking" => "stop new bookings",
        "stop_entry" | "block" => "stop entry",
        _ => "end the membership",
    };
    let say = |steps: &BTreeSet<(i64, &str)>| {
        if steps.is_empty() { "No steps".into() } else { steps.iter().map(|(day, what)| format!("Day {day}, {what}")).collect::<Vec<_>>().join(". ") }
    };
    let steps: BTreeSet<(i64, &str)> =
        v.rows("steps").filter_map(|s: &Values| Some((s.get("after_days")?.as_i64()?, word(s.get("action")?.as_str()?)))).collect();
    let rows: Vec<(Uuid, i32, String)> =
        sqlx::query_as("SELECT club_id, after_days, action FROM billing.debt_step WHERE ended_at IS NULL").fetch_all(db).await?;
    let mut out = Pairs::new();
    for club in clubs {
        let real: BTreeSet<(i64, &str)> = rows.iter().filter(|r| r.0 == club.id).map(|r| (r.1.into(), word(&r.2))).collect();
        if real != steps {
            out.entry((say(&steps), say(&real))).or_default().push(club.name.clone());
        }
    }
    Ok(out)
}

async fn bookings(db: &mut PgConnection, v: &Version) -> Result<Pairs> {
    let say = |opens: i64, closes: i64, cancel: i64, late: &str, missed: &str| {
        let costs = |what: &str| match what {
            "lose_session" => "uses the session",
            "fee" => "costs a fee",
            "pause" => "stops booking for a while",
            _ => "costs nothing",
        };
        let cancel = if cancel % 60 == 0 { times(cancel / 60, "hour") } else { times(cancel, "minute") };
        format!(
            "Opens {} before and closes {} before. Free to cancel until {cancel} before. Cancelling late {}. Not turning up {}",
            times(opens, "day"),
            times(closes, "minute"),
            costs(late),
            costs(missed)
        )
    };
    // The first time it happens, as what is applied knows no other.
    let first = |when: &str| {
        v.rows("penalties")
            .filter(|p| p.get("when").and_then(|w| w.as_str()) == Some(when))
            .min_by_key(|p| p.get("from_time").and_then(|n| n.as_i64()).unwrap_or(1))
            .and_then(|p| p.get("what")?.as_str())
            .unwrap_or("nothing")
    };
    let number = |field: &str| v.number(field).unwrap_or(0);
    let published = say(number("opens_days"), number("closes_minutes"), number("cancel_hours") * 60, first("late_cancel"), first("no_show"));
    let real: Option<(String, i32, i32, i32, String, String)> =
        sqlx::query_as("SELECT name, opens_days, closes_minutes, cancel_minutes, late_cancel, no_show FROM bookings.booking_rule WHERE is_default")
            .fetch_optional(db)
            .await?;
    let (place, applied) = match real {
        Some((name, opens, closes, cancel, late, missed)) => (name, say(opens.into(), closes.into(), cancel.into(), &late, &missed)),
        None => return Ok(Pairs::new()),
    };
    Ok(if published == applied { Pairs::new() } else { Pairs::from([((published, applied), vec![place])]) })
}

async fn accounts(db: &mut PgConnection, v: &Version, every: &[Version], clubs: &[&OpenClub]) -> Result<Pairs> {
    #[derive(sqlx::FromRow)]
    struct Booked {
        club_id: Uuid,
        club: String,
        plan_id: Uuid,
        plan: String,
        account: String,
        number: Option<String>,
        tax: String,
    }
    let rows: Vec<Booked> = sqlx::query_as(
        "SELECT s.club_id, c.name AS club, p.id AS plan_id, p.name AS plan, coalesce(l.name, a.name) AS account, l.export_code AS number, coalesce(t.name, x.tax) AS tax
         FROM billing.club_settings s JOIN platform.club c ON c.id = s.club_id CROSS JOIN catalog.plan p
         LEFT JOIN billing.accounting_map m ON m.club_id = s.club_id AND m.plan_id = p.id
         CROSS JOIN LATERAL (SELECT coalesce(m.ledger_code, s.default_ledger_code) AS code, coalesce(m.tax_category, s.default_tax) AS tax) x
         JOIN billing.ledger_account a ON a.code = x.code
         LEFT JOIN billing.club_ledger l ON l.club_id = s.club_id AND l.code = x.code
         LEFT JOIN billing.tax_category t ON t.club_id = s.club_id AND t.code = x.tax
         WHERE s.club_id = ANY($1) ORDER BY p.name, c.name",
    )
    .bind(clubs.iter().map(|c| c.id).collect::<Vec<_>>())
    .fetch_all(db)
    .await?;
    let rank = |v: &Version, plan: Uuid, club: Uuid| {
        let named = v.ids("products").contains(&plan);
        let here = v.clubs.is_empty() || v.clubs.contains(&club);
        (here && (named || v.words("kinds").contains(&"plan"))).then_some((named, !v.clubs.is_empty(), v.starts_on, v.item_id))
    };
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    let (account, tax) = (v.text("account").unwrap_or_default(), v.text("tax").unwrap_or_default());
    let mut out = Pairs::new();
    for r in rows {
        let wins = every.iter().filter_map(|o| Some((rank(o, r.plan_id, r.club_id)?, o.item_id))).max().is_some_and(|w| w.1 == v.item_id);
        let agrees = (same(account, &r.account) || r.number.as_ref().is_some_and(|n| same(account, n))) && same(tax, &r.tax);
        if wins && !agrees {
            let applied = format!("{}, tax {}", r.number.map_or(r.account.clone(), |n| format!("{n} {}", r.account)), r.tax);
            out.entry((format!("{account}, tax {tax}"), applied)).or_default().push(format!("{} at {}", r.plan, r.club));
        }
    }
    Ok(out)
}

/// What was published about unpaid balances, bookings and accounting and is not what Harbor does, until somebody has seen it.
#[utoipa::path(get, path = "/v1/content/differences", operation_id = "listContentDifferences", tag = "Content", responses((status = 200, body = [Difference])))]
pub async fn differences(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Difference>>> {
    caller.need("content.publish")?;
    let mut db = app.pool.acquire().await?;
    let seen: Vec<Uuid> = sqlx::query_scalar("SELECT version_id FROM catalog.difference_seen").fetch_all(&mut *db).await?;
    let on = today(&mut db, &[]).await?;
    let all = catalog::in_effect(&mut db, &["debt_policy", "booking_policy", "account_map"], None, on).await?;
    let maps: Vec<Version> = all.iter().filter(|v| v.kind == "account_map").cloned().collect();
    let open = open_clubs(&mut db).await?;
    let mut out = Vec::new();
    for v in all.iter().filter(|v| !seen.contains(&v.version_id)) {
        let clubs: Vec<&OpenClub> = open.iter().filter(|c| v.clubs.is_empty() || v.clubs.contains(&c.id)).collect();
        let pairs = match v.kind.as_str() {
            "debt_policy" => debts(&mut db, v, &clubs).await?,
            "booking_policy" => bookings(&mut db, v).await?,
            _ => accounts(&mut db, v, &maps, &clubs).await?,
        };
        if !pairs.is_empty() {
            let lines = pairs.into_iter().map(|((published, applied), places)| Unlike { places, published, applied }).collect();
            out.push(Difference { version_id: v.version_id, id: v.item_id, kind: v.kind.clone(), title: v.title.clone(), lines });
        }
    }
    Ok(Json(out))
}

/// Say that you have seen a difference. Nothing else changes, and nobody is told about it again.
#[utoipa::path(post, path = "/v1/content/differences/{version_id}/seen", operation_id = "seeContentDifference", tag = "Content", params(("version_id" = Uuid, Path)),
    responses((status = 200), (status = 404, body = Problem)))]
pub async fn see_difference(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("content.publish")?;
    let mut change = match change::begin(&app, &caller, &headers, &(), &format!("POST /v1/content/differences/{id}/seen")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let old = catalog::version(tx, id).await?;
    if !["debt_policy", "booking_policy", "account_map"].contains(&old.kind.as_str()) {
        return Err(Error::not_found("difference"));
    }
    let actor = caller.actor();
    let fresh = sqlx::query("INSERT INTO catalog.difference_seen (version_id, by) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(json!(who(&actor)))
        .execute(&mut **tx)
        .await?;
    if fresh.rows_affected() > 0 {
        audit(tx, &actor, "content.difference_seen", ("content", old.item_id), None, None, Some(json!({ "kind": old.kind, "title": old.title }))).await?;
    }
    let answer = Answer::unversioned(StatusCode::OK, &json!({}))?;
    change.finish(&app, answer).await
}
