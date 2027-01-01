//! When the payment provider turns a club down and not a payer, such as for a wrong key or an account that may not charge.
//! Which answers mean that is said beside each provider's code.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::harbor;
use super::invoices::{Sum, hold};
use super::payments::same_place;
use super::runs;
use super::settings::{self, BillingSettings, ProviderAccount};
use crate::app::{App, Job};
use crate::auth::{Caller, overlap};
use crate::change::{Answer, audit, begin_change, event};
use crate::db::one_moment;
use crate::error::{Error, Problem, Result, Sent};
use crate::imports::{HALF_WRITTEN, half_written};

/// Why nobody is charged.
pub const REFUSED: &str = "The payment provider does not accept this club's key. Nobody was charged.";
/// An account that the provider refuses, for whoever sees the settings.
#[derive(Clone, Serialize, ToSchema)]
pub struct RefusedConnection {
    pub since: DateTime<Utc>,
    /// What it means for the club.
    pub text: String,
    /// The provider's own words.
    pub said: String,
    /// Other clubs that use the same key and wait as well, as far as you may see them.
    pub other_clubs: Vec<String>,
}

/// Whether the provider refuses this account, as far as anybody knows.
pub async fn is_open(db: &mut PgConnection, account: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.provider_refusal WHERE provider_account_id = $1 AND ended_at IS NULL)")
        .bind(account)
        .fetch_one(db)
        .await?)
}

/// Writes down that a provider refused a club, for every account that uses the same key. An answer to a question from before
/// somebody said that it works again, or from before the provider accepted the key for a later question, is old news.
pub(super) async fn note(tx: &mut PgConnection, account: Uuid, ask: Uuid, said: &str) -> Result<()> {
    let mut same = same_place(tx, account).await?;
    same.sort();
    for id in same.iter().copied() {
        let club: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO billing.provider_refusal (id, provider_account_id, said) SELECT $1, $2, $3
             WHERE NOT EXISTS (SELECT 1 FROM billing.provider_refusal r JOIN billing.provider_ask k ON k.id = $4 WHERE r.provider_account_id = $2 AND r.ended_at >= k.created_at)
               AND NOT EXISTS (SELECT 1 FROM billing.provider_ask k JOIN billing.provider_ask l ON l.provider_account_id = ANY($5) AND l.answered_at > k.created_at
                 WHERE k.id = $4 AND l.created_at > k.created_at AND l.answer NOT IN ('refused', 'unknown'))
             ON CONFLICT DO NOTHING RETURNING (SELECT club_id FROM billing.provider_account WHERE id = $2)",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(said)
        .bind(ask)
        .bind(&same)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(club) = club {
            let actor = harbor();
            audit(tx, &actor, "provider_account.refused", ("provider_account", id), None, None, Some(json!({ "club_id": club, "reason": said }))).await?;
            event(tx, &actor, "provider_account.refused", ("provider_account", id), 1, json!({ "club_id": club })).await?;
        }
    }
    Ok(())
}

/// Pauses the runs of all clubs whose provider refuses them, as long as somebody in them waits to be billed or charged.
pub async fn stop_runs(app: &App) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let paused: Vec<(Uuid, i32)> = sqlx::query_as(
        "UPDATE billing.run r SET state = 'paused', refused = true, version = r.version + 1, failure = $1
         WHERE r.id IN (SELECT id FROM billing.run WHERE state = 'running' AND club_id IN (
               SELECT o.club_id FROM billing.provider_refusal x JOIN billing.provider_account o ON o.id = x.provider_account_id AND o.state = 'on' WHERE x.ended_at IS NULL)
             ORDER BY id FOR UPDATE)
           AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state IN ('new', 'invoiced'))
         RETURNING r.id, r.version",
    )
    .bind(REFUSED)
    .fetch_all(&mut *tx)
    .await?;
    for (run, version) in paused {
        tracing::warn!(%run, "a billing run paused because the payment provider refuses the club");
        event(&mut tx, &harbor(), "billing_run.trouble", ("billing_run", run), version, json!({})).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Why a run must not begin or go on at all: nobody in it who pays by card or bank could be charged.
pub(super) async fn no_way(app: &App, db: &mut PgConnection, run: Uuid) -> Result<Option<String>> {
    let ways: Vec<(Option<String>, bool)> = sqlx::query_as(
        "SELECT DISTINCT o.provider, EXISTS (SELECT 1 FROM billing.provider_refusal x WHERE x.provider_account_id = o.id AND x.ended_at IS NULL)
         FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id JOIN billing.payment_method m ON m.id = i.method_id
           LEFT JOIN billing.provider_account o ON o.club_id = r.club_id AND o.provider = m.provider AND o.state = 'on' AND m.kind = ANY (o.kinds)
         WHERE i.run_id = $1 AND i.how IN ('card', 'bank') AND i.total_minor > 0 AND i.state IN ('new', 'invoiced')",
    )
    .bind(run)
    .fetch_all(&mut *db)
    .await?;
    if ways.iter().any(|(_, refused)| *refused) {
        return certain(db, run, REFUSED.into()).await.map(Some);
    }
    let why = |provider: &Option<String>| match provider {
        Some(provider) => super::provider::refused(app, provider).map(Into::into),
        None => Some("This club has no payment provider that is switched on. Nobody was charged.".to_string()),
    };
    // While one of them works, the others are listed when the run ends.
    let all: Option<Vec<String>> = ways.iter().map(|(provider, _)| why(provider)).collect();
    match all.and_then(|all| all.into_iter().next()) {
        Some(why) => certain(db, run, why).await.map(Some),
        None => Ok(None),
    }
}

/// Says that nobody was charged only where no payment of the run was taken or can still turn out to be.
async fn certain(db: &mut PgConnection, run: Uuid, why: String) -> Result<String> {
    let Some(short) = why.strip_suffix(" Nobody was charged.") else { return Ok(why) };
    let nobody: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM billing.payment p JOIN billing.run_item i ON i.id = p.run_item_id WHERE i.run_id = $1 AND p.state NOT IN ('declined', 'missed'))",
    )
    .bind(run)
    .fetch_one(db)
    .await?;
    Ok(if nobody { why } else { short.to_owned() })
}

/// A person says that the provider accepts the club again. It counts for every account with the same key at the clubs where they
/// may say so. The days it took do not count against anybody who owes.
pub(super) async fn ended(tx: &mut PgConnection, caller: &Caller, club: Uuid) -> Result<bool> {
    let waits: Vec<Uuid> = sqlx::query_scalar(
        "SELECT o.id FROM billing.provider_refusal r JOIN billing.provider_account o ON o.id = r.provider_account_id WHERE o.club_id = $1 AND r.ended_at IS NULL ORDER BY o.id",
    )
    .bind(club)
    .fetch_all(&mut *tx)
    .await?;
    if waits.is_empty() {
        return Ok(false);
    }
    let mut same = Vec::new();
    for id in waits {
        same.extend(same_place(tx, id).await?);
    }
    // Two people at once take turns, so that no day is taken off twice.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('harbor refusals'))").execute(&mut *tx).await?;
    // Payers, then debts, then refusals, in the order that an answer of the provider takes them.
    let payers: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM billing.account WHERE id IN (SELECT d.account_id FROM billing.debt_case d JOIN billing.provider_account o ON o.club_id = d.club_id
           WHERE d.state = 'open' AND o.id = ANY ($1) AND ($2::uuid[] IS NULL OR o.club_id = ANY ($2))) ORDER BY id FOR UPDATE",
    )
    .bind(&same)
    .bind(reach(caller)?)
    .fetch_all(&mut *tx)
    .await?;
    let moved: Vec<Uuid> = sqlx::query_scalar(
        "WITH late AS (
           SELECT d.id, platform.local(r.began_at, c.zone_moments, c.zone_offsets)::date AS began, platform.local(now(), c.zone_moments, c.zone_offsets)::date AS today
           FROM billing.provider_refusal r JOIN billing.provider_account o ON o.id = r.provider_account_id AND o.state = 'on' JOIN platform.club c ON c.id = o.club_id
             JOIN billing.debt_case d ON d.club_id = o.club_id AND d.state = 'open' JOIN billing.account a ON a.id = d.account_id AND a.collect = 'charge'
             JOIN billing.payment_method m ON m.account_id = a.id AND m.is_default AND m.ended_at IS NULL AND m.provider = o.provider AND m.kind = ANY (o.kinds)
           WHERE r.ended_at IS NULL AND o.id = ANY ($1) AND ($2::uuid[] IS NULL OR o.club_id = ANY ($2)) AND a.id = ANY ($3))
         UPDATE billing.debt_case d SET opened_on = d.opened_on + (l.today - greatest(l.began, d.opened_on)), version = d.version + 1, updated_at = now(),
           promised_on = CASE WHEN d.promised_on >= l.began THEN greatest(d.promised_on, l.today) ELSE d.promised_on END
         FROM late l WHERE d.id = l.id AND l.today > greatest(l.began, d.opened_on) RETURNING d.id",
    )
    .bind(&same)
    .bind(reach(caller)?)
    .bind(&payers)
    .fetch_all(&mut *tx)
    .await?;
    let actor = caller.actor();
    let over: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE billing.provider_refusal r SET ended_at = now(), ended_by = $3 FROM billing.provider_account o
         WHERE o.id = r.provider_account_id AND r.ended_at IS NULL AND o.id = ANY ($1) AND ($2::uuid[] IS NULL OR o.club_id = ANY ($2)) RETURNING o.id, o.club_id",
    )
    .bind(&same)
    .bind(reach(caller)?)
    .bind(&actor)
    .fetch_all(&mut *tx)
    .await?;
    let part_of = Uuid::now_v7();
    for (id, club) in &over {
        let detail = json!({ "club_id": club, "part_of": part_of, "count": over.len(), "debts_moved": moved.len() });
        audit(tx, &actor, "provider_account.works_again", ("provider_account", *id), None, None, Some(detail)).await?;
        event(tx, &actor, "provider_account.works_again", ("provider_account", *id), 1, json!({ "club_id": club })).await?;
    }
    Ok(!over.is_empty())
}

/// The clubs where somebody may bill, or all.
fn reach(caller: &Caller) -> Result<Option<Vec<Uuid>>> {
    let mut clubs = None;
    for permission in caller.bills_a_club() {
        clubs = overlap(clubs, caller.clubs(permission)?);
    }
    Ok(clubs)
}

/// A run that stands still only because the provider refused its club.
#[derive(Serialize, FromRow, ToSchema)]
pub struct PausedRun {
    pub run_id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    pub month: NaiveDate,
    /// Who is still to be billed or charged.
    pub payers: i64,
    #[sqlx(skip)]
    pub sums: Vec<Sum>,
}

/// What goes on when the provider accepts the club's key again, as far as you may bill there.
#[derive(Serialize, ToSchema)]
pub struct PausedRuns {
    pub runs: Vec<PausedRun>,
    pub clubs: i64,
    pub payers: i64,
    /// One sum for each currency.
    pub sums: Vec<Sum>,
}

async fn paused(db: &mut PgConnection, caller: &Caller, club: Uuid) -> Result<PausedRuns> {
    let own: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE club_id = $1 AND state = 'on' ORDER BY id").bind(club).fetch_all(&mut *db).await?;
    let mut same = own.clone();
    for id in own {
        same.extend(same_place(db, id).await?);
    }
    // One whose club is refused at another account too would only stop again.
    let mut runs: Vec<PausedRun> = sqlx::query_as(
        "SELECT r.id AS run_id, r.club_id, c.name AS club, r.period_start AS month, (SELECT count(DISTINCT i.account_id) FROM billing.run_item i WHERE i.run_id = r.id AND i.state IN ('new', 'invoiced') AND i.total_minor > 0) AS payers
         FROM billing.run r JOIN platform.club c ON c.id = r.club_id
         WHERE r.state = 'paused' AND r.refused AND ($2::uuid[] IS NULL OR r.club_id = ANY ($2))
           AND EXISTS (SELECT 1 FROM billing.provider_account o WHERE o.club_id = r.club_id AND o.state = 'on' AND o.id = ANY ($1))
           AND NOT EXISTS (SELECT 1 FROM billing.provider_refusal x JOIN billing.provider_account o ON o.id = x.provider_account_id
             WHERE x.ended_at IS NULL AND o.club_id = r.club_id AND o.state = 'on' AND o.id <> ALL ($1))
         ORDER BY c.name, r.id",
    )
    .bind(&same)
    .bind(reach(caller)?)
    .fetch_all(&mut *db)
    .await?;
    let sums: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT run_id, currency::text, sum(total_minor)::bigint FROM billing.run_item WHERE run_id = ANY ($1) AND state IN ('new', 'invoiced') AND total_minor > 0 GROUP BY 1, 2 ORDER BY 1, 2",
    )
    .bind(runs.iter().map(|r| r.run_id).collect::<Vec<_>>())
    .fetch_all(&mut *db)
    .await?;
    let mut all: BTreeMap<String, i64> = BTreeMap::new();
    for (run, currency, amount_minor) in sums {
        *all.entry(currency.clone()).or_default() += amount_minor;
        if let Some(r) = runs.iter_mut().find(|r| r.run_id == run) {
            r.sums.push(Sum { currency, amount_minor });
        }
    }
    Ok(PausedRuns {
        clubs: runs.iter().map(|r| r.club_id).collect::<BTreeSet<_>>().len() as i64,
        payers: runs.iter().map(|r| r.payers).sum(),
        sums: all.into_iter().map(|(currency, amount_minor)| Sum { currency, amount_minor }).collect(),
        runs,
    })
}

/// List the billing runs that stand still only because the payment provider refused this club's key, at every club with the same key
/// where you may bill. A run that somebody paused, or that met other trouble too, is not among them.
#[utoipa::path(get, path = "/v1/clubs/{id}/billing/works-again", operation_id = "listRunsToGoOn", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = PausedRuns), (status = 403, body = Problem)))]
pub async fn to_go_on(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<PausedRuns>> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, id)?;
    }
    let mut tx = one_moment(&app.pool).await?;
    Ok(Json(paused(&mut tx, &caller, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct WorksAgain {
    /// The paused billing runs that go on at once, of those that `listRunsToGoOn` names. The others wait until somebody lets them.
    #[serde(default)]
    pub runs: Vec<Uuid>,
}

/// Adds to a club's accounts whether the provider refuses them.
pub(super) async fn show(db: &mut PgConnection, caller: &Caller, accounts: &mut [ProviderAccount]) -> Result<()> {
    for a in accounts {
        let open: Option<(DateTime<Utc>, String)> =
            sqlx::query_as("SELECT began_at, said FROM billing.provider_refusal WHERE provider_account_id = $1 AND ended_at IS NULL")
                .bind(a.id)
                .fetch_optional(&mut *db)
                .await?;
        let Some((since, said)) = open else { continue };
        let other_clubs = sqlx::query_scalar(
            "SELECT DISTINCT c.name FROM billing.provider_refusal r JOIN billing.provider_account o ON o.id = r.provider_account_id AND o.state = 'on' JOIN platform.club c ON c.id = o.club_id
             WHERE r.ended_at IS NULL AND o.id = ANY ($1) AND o.id <> $2 AND ($3::uuid[] IS NULL OR o.club_id = ANY ($3)) ORDER BY 1",
        )
        .bind(same_place(db, a.id).await?)
        .bind(a.id)
        .bind(caller.clubs("billing.read")?)
        .fetch_all(&mut *db)
        .await?;
        a.refused = Some(RefusedConnection { since, text: REFUSED.into(), said, other_clubs });
    }
    Ok(())
}

/// Puts back the payers of a run whose charges the provider turned down alike, once it paused for that. One that is turned down
/// again after that stays with its payer.
pub(super) async fn alike(tx: &mut PgConnection, run: Uuid) -> Result<()> {
    let all: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT p.account_id, p.id FROM billing.run_item i JOIN billing.payment p ON p.run_item_id = i.id JOIN billing.payment_failure f ON f.payment_id = p.id
         WHERE i.run_id = $1 AND i.state = 'declined' AND p.state = 'missed' AND p.provider_ref IS NULL AND f.kind = 'refused'
           AND NOT EXISTS (SELECT 1 FROM billing.untried u WHERE u.run_item_id = i.id AND u.why = 'alike') ORDER BY 1, 2",
    )
    .bind(run)
    .fetch_all(&mut *tx)
    .await?;
    for (account, payment) in all {
        hold(tx, account).await?;
        undo(tx, payment, "alike").await?;
    }
    Ok(())
}

pub(super) async fn undo(tx: &mut PgConnection, payment: Uuid, why: &str) -> Result<()> {
    sqlx::query("SELECT billing.undo_try($1, $2)").bind(payment).bind(why).execute(tx).await?;
    Ok(())
}

/// Says that the payment provider accepts the club again, so that Harbor charges as before. The billing runs that are named go on in
/// the same step, each payer is charged once, and every other run waits. Only a person who signed in just now can say it.
#[utoipa::path(post, path = "/v1/clubs/{id}/billing/works-again", operation_id = "chargeAgain", tag = "Billing", params(("id" = Uuid, Path)), request_body = WorksAgain,
    responses((status = 200, body = BillingSettings), (status = 403, body = Problem), (status = 409, body = Problem)))]
pub async fn works_again(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<WorksAgain>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, id)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{id}/billing/works-again"));
    let tx = &mut change.tx;
    // Runs before refusals, as whoever lets a single run go on takes them.
    let held: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, club_id FROM billing.run WHERE id = ANY ($1) ORDER BY id FOR UPDATE").bind(&body.runs).fetch_all(&mut **tx).await?;
    let waiting: BTreeSet<Uuid> = paused(tx, &caller, id).await?.runs.into_iter().map(|r| r.run_id).collect();
    if body.runs.iter().any(|run| !waiting.contains(run)) {
        return Err(Error::conflict("One of these runs does not wait for this any more. Look at the list again."));
    }
    for club in held.iter().map(|h| h.1).collect::<BTreeSet<_>>() {
        if half_written(tx, club).await? {
            return Err(Error::conflict(HALF_WRITTEN));
        }
    }
    if !ended(tx, &caller, id).await? && held.is_empty() {
        return Err(Error::conflict("The payment provider does not refuse this club."));
    }
    let (actor, part_of) = (caller.actor(), Uuid::now_v7());
    for (run, _) in &held {
        let detail = json!({ "part_of": part_of, "count": held.len() });
        runs::goes_to(tx, *run, "running", "billing_run.resumed", &actor, Some(detail)).await?;
    }
    let after = settings::all(&app, &caller, &mut change.tx, id).await?;
    let answer = Answer::new(StatusCode::OK, after.settings.version, &after)?;
    let answer = change.finish(&app, answer).await?;
    let begun = join_all(held.iter().map(|(run, _)| app.start(Job::Bill(*run)))).await;
    for (e, run) in begun.into_iter().zip(&held).filter_map(|(went, (run, _))| went.err().map(|e| (e, run))) {
        // The regular work takes up a run that nobody goes on with.
        tracing::error!(%run, error = %e, "a billing run could not go on at once");
    }
    Ok(answer)
}
