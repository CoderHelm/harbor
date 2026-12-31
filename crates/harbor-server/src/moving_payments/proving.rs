//! Looking every stored way to pay up at the provider before anybody is charged with it.
//! It charges nothing, goes at the provider's pace, and carries on where it stopped.

use std::collections::HashMap;
use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Months, NaiveDate, Utc};
use harbor_core::paying::{Expected, Finding, Listed, judge};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::{App, Job, Work};
use crate::auth::Caller;
use crate::billing::ledger::PAYER;
use crate::billing::owed::month_of;
use crate::billing::payments::{provider_account, question, send};
use crate::billing::provider::{Answer as Said, Look, What};
use crate::billing::settings;
use crate::change::{Answer, audit, begin_change, event, fetched};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};

/// How many payers one question asks about.
const AT_A_TIME: i64 = 50;

/// Asks about the payers that are left. False when time ran out before the end.
pub async fn go_on(app: &App, run: Uuid, deadline: Option<Instant>) -> Result<bool> {
    loop {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
        let mut tx = app.pool.begin().await?;
        // Two at once take turns here, and the second finds the first one's question.
        let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.proof_run WHERE id = $1 AND state = 'running' FOR UPDATE")
            .bind(run)
            .fetch_optional(&mut *tx)
            .await?;
        let Some(club) = club else { return Ok(true) };
        // A question that never came back is asked again, since looking changes nothing.
        sqlx::query(
            "UPDATE billing.proof_item SET state = 'new', ask_id = NULL WHERE run_id = $1 AND state = 'asked' AND asked_at < now() - interval '15 minutes'",
        )
        .bind(run)
        .execute(&mut *tx)
        .await?;
        let waiting: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM billing.proof_item WHERE run_id = $1 AND state = 'asked' LIMIT 1").bind(run).fetch_optional(&mut *tx).await?;
        if waiting.is_some() {
            tx.commit().await?;
            return Ok(true);
        }
        let next: Option<Uuid> =
            sqlx::query_scalar("SELECT provider_account_id FROM billing.proof_item WHERE run_id = $1 AND state = 'new' ORDER BY provider_account_id LIMIT 1")
                .bind(run)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(account) = next else {
            sqlx::query("UPDATE billing.proof_run SET state = 'done', finished_at = now(), updated_at = now(), version = version + 1 WHERE id = $1")
                .bind(run)
                .execute(&mut *tx)
                .await?;
            event(&mut tx, &crate::billing::harbor(), "proving.finished", ("club", club), 1, json!({ "proof_run_id": run })).await?;
            tx.commit().await?;
            return Ok(true);
        };
        let payers: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT payer_ref FROM billing.proof_item WHERE run_id = $1 AND state = 'new' AND provider_account_id = $2 ORDER BY 1 LIMIT $3",
        )
        .bind(run)
        .bind(account)
        .bind(AT_A_TIME)
        .fetch_all(&mut *tx)
        .await?;
        let account = provider_account(&mut tx, account).await?;
        let other_accounts: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT x FROM (SELECT settings ->> 'merchant_account' AS x FROM billing.provider_account WHERE provider = $2 AND club_id = $1
               UNION SELECT m.merchant_account FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.provider = $2) o
             WHERE x IS NOT NULL AND x IS DISTINCT FROM $3 ORDER BY 1 LIMIT 10",
        )
        .bind(club)
        .bind(&account.provider)
        .bind(account.settings.get("merchant_account").and_then(Value::as_str))
        .fetch_all(&mut *tx)
        .await?;
        let ask = question(&mut tx, &account, "look", run, What::Look(Look { payers: payers.clone(), other_accounts })).await?;
        sqlx::query("UPDATE billing.proof_item SET state = 'asked', ask_id = $4, asked_at = now() WHERE run_id = $1 AND state = 'new' AND provider_account_id = $2 AND payer_ref = ANY($3)")
            .bind(run)
            .bind(account.id)
            .bind(&payers)
            .bind(ask.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        send(app, ask).await?;
        if app.work == Work::Queue {
            // The answer starts the next turn.
            return Ok(true);
        }
    }
}

/// Records what the provider holds for the payers of one question.
pub async fn heard(tx: &mut PgConnection, run: Uuid, ask: Uuid, look: &Look, said: &Said) -> Result<()> {
    let row: Option<(Uuid, NaiveDate)> =
        sqlx::query_as("SELECT club_id, next_run FROM billing.proof_run WHERE id = $1 FOR UPDATE").bind(run).fetch_optional(&mut *tx).await?;
    let Some((club, next_run)) = row else { return Ok(()) };
    let held = match said {
        Said::Held(held) => held,
        Said::Refused { why, .. } | Said::Unknown { why } => {
            sqlx::query("UPDATE billing.proof_item SET state = 'new', ask_id = NULL WHERE run_id = $1 AND ask_id = $2 AND state = 'asked'")
                .bind(run)
                .bind(ask)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "UPDATE billing.proof_run SET state = 'stopped', failure = $2, updated_at = now(), version = version + 1 WHERE id = $1 AND state = 'running'",
            )
            .bind(run)
            .bind(why)
            .execute(tx)
            .await?;
            return Ok(());
        }
        _ => return Ok(()),
    };
    #[derive(FromRow)]
    struct Item {
        method_id: Uuid,
        payer_ref: String,
        token_ref: String,
        kind: String,
        last_four: Option<String>,
        own: Option<String>,
    }
    let today = settings::club(tx, club).await?.today;
    let items: Vec<Item> = sqlx::query_as(
        "SELECT i.method_id, i.payer_ref, m.token_ref, m.kind, m.last_four, p.settings ->> 'merchant_account' AS own
         FROM billing.proof_item i JOIN billing.payment_method m ON m.id = i.method_id JOIN billing.provider_account p ON p.id = i.provider_account_id
         WHERE i.run_id = $1 AND i.ask_id = $2 AND i.state = 'asked' ORDER BY i.method_id",
    )
    .bind(run)
    .bind(ask)
    .fetch_all(&mut *tx)
    .await?;
    let by: HashMap<&str, _> = held.iter().map(|h| (h.payer.as_str(), h)).collect();
    let mut found: Vec<Value> = Vec::new();
    for i in &items {
        // Whoever is not in the answer has not been looked up yet, and is asked about again.
        let Some(h) = by.get(i.payer_ref.as_str()) else { continue };
        let expected = Expected { token: i.token_ref.clone(), kind: i.kind.clone(), last_four: i.last_four.clone() };
        let elsewhere = i.own.as_ref().is_some_and(|own| *own != h.account);
        let (mut finding, one) = judge(&expected, &h.methods, next_run, today);
        if elsewhere && !matches!(finding, Finding::NotFound) {
            finding = Finding::WrongAccount;
        }
        let same = one.filter(|l| l.token == i.token_ref);
        found.push(json!({
            "method": i.method_id, "finding": finding.code(),
            "found": { "account": h.account, "fits": one, "methods": if finding == Finding::Several { h.methods.as_slice() } else { &[] } },
            "expires_on": same.and_then(|l| l.expires_on), "last_four": same.and_then(|l| l.last_four.clone()), "label": same.map(|l| l.label.clone()),
            "same_account": same.and_then(|l| l.same_account.clone()),
        }));
    }
    let found = Value::Array(found);
    // The version stays, so that a corrected list from the old system still comes in.
    sqlx::query(
        "UPDATE billing.payment_method m SET proof = r.finding, proved_at = now(), proof_found = r.found, expires_on = coalesce(r.expires_on, m.expires_on), last_four = coalesce(m.last_four, r.last_four),
           label = coalesce(m.label, r.label), same_account = coalesce(r.same_account, m.same_account), updated_at = now(),
           works_at = CASE WHEN r.finding = 'matched' THEN billing.place((SELECT club_id FROM billing.account WHERE id = m.account_id), m.provider, m.kind) ELSE m.works_at END,
           finished = CASE WHEN m.finished_cause = 'expired' AND r.expires_on > platform.today((SELECT club_id FROM billing.account WHERE id = m.account_id)) THEN NULL ELSE m.finished END,
           finished_cause = CASE WHEN m.finished_cause = 'expired' AND r.expires_on > platform.today((SELECT club_id FROM billing.account WHERE id = m.account_id)) THEN NULL ELSE m.finished_cause END
         FROM jsonb_to_recordset($1) r(method uuid, finding text, found jsonb, expires_on date, last_four text, label text, same_account text) WHERE m.id = r.method",
    )
    .bind(&found)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE billing.proof_item i SET state = 'done', finding = r.finding FROM jsonb_to_recordset($2) r(method uuid, finding text) WHERE i.run_id = $1 AND i.method_id = r.method")
        .bind(run)
        .bind(&found)
        .execute(&mut *tx)
        .await?;
    if held.is_empty() && !look.payers.is_empty() {
        sqlx::query("UPDATE billing.proof_run SET state = 'stopped', failure = 'The provider answered without saying anything about these payers.', updated_at = now(), version = version + 1 WHERE id = $1 AND state = 'running'").bind(run).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE billing.proof_item SET state = 'new', ask_id = NULL WHERE run_id = $1 AND ask_id = $2 AND state = 'asked'")
        .bind(run)
        .bind(ask)
        .execute(tx)
        .await?;
    Ok(())
}

/// Goes on with proofs that were cut off, such as by a restart.
pub async fn carry_on(app: &App) -> Result<()> {
    let open: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.proof_run WHERE state = 'running'").fetch_all(&app.pool).await?;
    for id in open {
        app.start(Job::Prove(id)).await?;
    }
    Ok(())
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct FindingCount {
    /// `matched`, `expired`, `expiring`, `other_last_four`, `other_reference`, `several`, `wrong_account`, `not_for_subscriptions`, `not_found`, `no_payer`, or `new` when it was not looked up yet.
    pub finding: String,
    pub count: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct CardProof {
    pub id: Uuid,
    /// `running`, `stopped` or `done`.
    pub state: String,
    pub next_run: NaiveDate,
    /// Why it stopped by itself.
    pub failure: Option<String>,
    pub started_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub total: i64,
    pub done: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Proving {
    /// The last time they were looked up. None when they never were.
    pub last: Option<CardProof>,
    /// Every way to pay on file at the club, by what the provider said of it.
    pub findings: Vec<FindingCount>,
}

async fn state(db: &mut PgConnection, club: Uuid) -> Result<Proving> {
    let last = sqlx::query_as(
        "SELECT r.id, r.state, r.next_run, r.failure, r.started_by ->> 'name' AS started_by, r.created_at, r.finished_at, i.total, i.done FROM billing.proof_run r
         CROSS JOIN LATERAL (SELECT count(*) AS total, count(*) FILTER (WHERE state = 'done') AS done FROM billing.proof_item WHERE run_id = r.id) i
         WHERE r.club_id = $1 ORDER BY r.created_at DESC LIMIT 1",
    )
    .bind(club)
    .fetch_optional(&mut *db)
    .await?;
    let findings = sqlx::query_as(
        "SELECT coalesce(m.proof, 'new') AS finding, count(*) AS count FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.ended_at IS NULL GROUP BY 1 ORDER BY 2 DESC, 1",
    )
    .bind(club)
    .fetch_all(db)
    .await?;
    Ok(Proving { last, findings })
}

/// How far looking up a club's stored cards and bank accounts is, and what came of it.
#[utoipa::path(get, path = "/v1/clubs/{id}/proving", operation_id = "readProving", tag = "Moving payments", params(("id" = Uuid, Path)), responses((status = 200, body = Proving)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Proving>> {
    caller.need_at("billing.read", id)?;
    Ok(Json(state(&mut *app.pool.acquire().await?, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ProvingAction {
    /// `start`, `stop` or `carry_on`.
    pub action: String,
    /// With `start`: the day of the first charge. A card that runs out before it is listed. The first of next month when left out.
    pub next_run: Option<NaiveDate>,
    /// With `start`: only the ones that were not found to be right the last time.
    #[serde(default)]
    pub only_open: bool,
}

/// Look every stored card and bank account of a club up at its provider. Nothing is charged.
#[utoipa::path(post, path = "/v1/clubs/{id}/proving", operation_id = "changeProving", tag = "Moving payments", params(("id" = Uuid, Path)), request_body = ProvingAction,
    responses((status = 202, body = Proving), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn act(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ProvingAction>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, id)?;
    }
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{id}/proving"));
    let tx = &mut change.tx;
    let club = settings::club(tx, id).await?;
    let live: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, state FROM billing.proof_run WHERE club_id = $1 AND state IN ('running', 'stopped') FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let actor = caller.actor();
    let go = match (body.action.as_str(), live) {
        ("start", Some((_, state))) if state == "running" => return Err(Error::conflict("They are being looked up right now.")),
        ("start", old) => {
            if let Some((old, _)) = old {
                sqlx::query("UPDATE billing.proof_run SET state = 'failed', finished_at = now(), updated_at = now(), version = version + 1 WHERE id = $1")
                    .bind(old)
                    .execute(&mut **tx)
                    .await?;
            }
            let next_run = body.next_run.unwrap_or_else(|| month_of(club.today).0 + Months::new(1));
            if next_run < club.today {
                return Err(Error::invalid("next_run", "This day has passed."));
            }
            let run = Uuid::now_v7();
            sqlx::query("INSERT INTO billing.proof_run (id, club_id, next_run, started_by) VALUES ($1, $2, $3, $4)")
                .bind(run)
                .bind(id)
                .bind(next_run)
                .bind(&actor)
                .execute(&mut **tx)
                .await?;
            let items = sqlx::query(
                "INSERT INTO billing.proof_item (run_id, method_id, provider_account_id, payer_ref, state, finding)
                 SELECT $1, m.id, p.id, m.payer_ref, CASE WHEN m.payer_ref IS NULL THEN 'done' ELSE 'new' END, CASE WHEN m.payer_ref IS NULL THEN 'no_payer' END
                 FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id JOIN billing.provider_account p ON p.club_id = a.club_id AND p.provider = m.provider AND p.state = 'on' AND m.kind = ANY(p.kinds)
                 WHERE a.club_id = $2 AND m.ended_at IS NULL AND (NOT $3 OR m.proof IS DISTINCT FROM 'matched' OR billing.stored_elsewhere(m))",
            )
            .bind(run)
            .bind(id)
            .bind(body.only_open)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            if items == 0 {
                return Err(Error::conflict(
                    "There is nothing to look up. Either no way to pay was brought over, or the club's payment provider is not switched on yet.",
                ));
            }
            sqlx::query("UPDATE billing.payment_method SET proof = 'no_payer', proved_at = now(), proof_found = NULL WHERE id IN (SELECT method_id FROM billing.proof_item WHERE run_id = $1 AND finding = 'no_payer')").bind(run).execute(&mut **tx).await?;
            audit(
                tx,
                &actor,
                "proving.started",
                ("club", id),
                None,
                None,
                Some(json!({ "count": items, "next_run": next_run, "part_of": run, "with_id": run })),
            )
            .await?;
            Some(run)
        }
        ("stop", Some((run, state))) if state == "running" => {
            sqlx::query("UPDATE billing.proof_run SET state = 'stopped', failure = NULL, updated_at = now(), version = version + 1 WHERE id = $1")
                .bind(run)
                .execute(&mut **tx)
                .await?;
            audit(tx, &actor, "proving.stopped", ("club", id), None, None, Some(json!({ "with_id": run }))).await?;
            None
        }
        ("carry_on", Some((run, state))) if state == "stopped" => {
            sqlx::query("UPDATE billing.proof_run SET state = 'running', failure = NULL, updated_at = now(), version = version + 1 WHERE id = $1")
                .bind(run)
                .execute(&mut **tx)
                .await?;
            audit(tx, &actor, "proving.carried_on", ("club", id), None, None, Some(json!({ "with_id": run }))).await?;
            Some(run)
        }
        ("stop" | "carry_on", _) => return Err(Error::conflict("Nothing is being looked up that this could be done with.")),
        _ => return Err(Error::invalid("action", "Choose start, stop or carry_on.")),
    };
    let answer = Answer::unversioned(StatusCode::ACCEPTED, &state(tx, id).await?)?;
    let answer = change.finish(&app, answer).await?;
    if let Some(run) = go {
        app.start(Job::Prove(run)).await?;
    }
    Ok(answer)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MethodFind {
    /// A finding, or `open` for every one that is not matched.
    pub finding: Option<String>,
    pub search: Option<String>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ProvedMethod {
    pub method_id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub kind: String,
    pub label: Option<String>,
    pub expires_on: Option<NaiveDate>,
    pub is_default: bool,
    pub payer_ref: Option<String>,
    pub token_ref: String,
    pub finding: String,
    pub proved_at: Option<DateTime<Utc>>,
    /// The one the provider holds that fits, when the reference here is not one of its own.
    #[sqlx(json(nullable))]
    pub fits: Option<Listed>,
    /// All it holds, when several could be meant.
    #[sqlx(json)]
    pub holds: Vec<Listed>,
    pub found_in: Option<String>,
}

fn methods(tail: &str) -> String {
    format!(
        "SELECT m.id AS method_id, a.id AS account_id, a.person_id, {PAYER} AS payer, m.kind, m.label, m.expires_on, m.is_default, m.payer_ref, m.token_ref, coalesce(m.proof, 'new') AS finding, m.proved_at,
           nullif(m.proof_found -> 'fits', 'null') AS fits, coalesce(m.proof_found -> 'methods', '[]') AS holds, m.proof_found ->> 'account' AS found_in
         FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.ended_at IS NULL
           AND ($2::text IS NULL OR coalesce(m.proof, 'new') = $2 OR ($2 = 'open' AND m.proof IS DISTINCT FROM 'matched')) AND ($3::text IS NULL OR lower({PAYER}) LIKE $3) ORDER BY payer, m.id {tail}"
    )
}

/// The stored cards and bank accounts of a club, with what the provider said of each.
#[utoipa::path(get, path = "/v1/clubs/{id}/proving/methods", operation_id = "listProvedMethods", tag = "Moving payments", params(("id" = Uuid, Path), MethodFind), responses((status = 200, body = [ProvedMethod])))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<MethodFind>) -> Result<Json<Vec<ProvedMethod>>> {
    caller.need_at("billing.read", id)?;
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let rows = sqlx::query_as(fixed(methods("LIMIT $4 OFFSET $5")))
        .bind(id)
        .bind(&q.finding)
        .bind(&search)
        .bind(q.limit.unwrap_or(50).clamp(1, 200))
        .bind(q.offset.unwrap_or(0).max(0))
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(rows))
}

/// The same list as a file, to work through in the old system or at the provider.
/// Only for a person who signed in within the last ten minutes.
#[utoipa::path(get, path = "/v1/clubs/{id}/proving/methods.csv", operation_id = "downloadProvedMethods", tag = "Moving payments", params(("id" = Uuid, Path), MethodFind),
    responses((status = 200, content_type = "text/csv", body = String), (status = 403, body = Problem)))]
pub async fn download(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<MethodFind>) -> Result<axum::response::Response> {
    caller.need_at("billing.read", id)?;
    caller.proved_person()?;
    let rows: Vec<ProvedMethod> = sqlx::query_as(fixed(methods(""))).bind(id).bind(&q.finding).bind(None::<String>).fetch_all(&app.pool).await?;
    let keys: HashMap<Uuid, String> = sqlx::query_as("SELECT target_id, min(source_key) FROM platform.import_record WHERE file = 'payment_methods' GROUP BY 1")
        .fetch_all(&app.pool)
        .await?
        .into_iter()
        .collect();
    let mut csv = csv::Writer::from_writer(Vec::new());
    let broken = |e: csv::Error| Error::Broken(e.into());
    csv.write_record(["id", "payer", "kind", "label", "finding", "payer_ref", "token_ref", "provider_token_ref", "provider_label", "expires_on"])
        .map_err(broken)?;
    let count = rows.len();
    for r in rows {
        let fits = r.fits.as_ref();
        csv.write_record([
            keys.get(&r.method_id).cloned().unwrap_or_else(|| r.method_id.to_string()),
            r.payer.unwrap_or_default(),
            r.kind,
            r.label.unwrap_or_default(),
            r.finding,
            r.payer_ref.unwrap_or_default(),
            r.token_ref,
            fits.map(|f| f.token.clone()).unwrap_or_default(),
            fits.map(|f| f.label.clone()).unwrap_or_default(),
            r.expires_on.map(|d| d.to_string()).unwrap_or_default(),
        ])
        .map_err(broken)?;
    }
    let file = super::history::file("stored-methods.csv", csv)?;
    fetched(&app, &caller, "payment_methods.fetched", id, json!({ "count": count, "finding": q.finding })).await?;
    Ok(file)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Fix {
    pub method_id: Uuid,
    /// The provider's own reference for the right one. The one that fits when left out.
    pub token_ref: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Fixes {
    /// Empty takes every one where exactly one at the provider fits.
    #[serde(default)]
    pub fixes: Vec<Fix>,
}

#[derive(Serialize, ToSchema)]
pub struct Fixed {
    pub fixed: i64,
    /// Ones that could not be, because the way to pay the provider holds is on file for another entry.
    pub left: Vec<Uuid>,
}

/// Take the provider's own reference in place of a number that was only the old system's.
#[utoipa::path(post, path = "/v1/clubs/{id}/proving/fix", operation_id = "fixStoredMethods", tag = "Moving payments", params(("id" = Uuid, Path)), request_body = Fixes,
    responses((status = 200, body = Fixed), (status = 422, body = Problem)))]
pub async fn fix(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Fixes>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, id)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{id}/proving/fix"));
    let tx = &mut change.tx;
    let next_run: Option<NaiveDate> = sqlx::query_scalar("SELECT next_run FROM billing.proof_run WHERE club_id = $1 ORDER BY created_at DESC LIMIT 1")
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
    let today = settings::club(tx, id).await?.today;
    let rows: Vec<(Uuid, Uuid, Option<Uuid>, Value)> = sqlx::query_as(
        "SELECT m.id, m.account_id, a.person_id, m.proof_found FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.ended_at IS NULL AND m.proof IN ('other_reference', 'several')
           AND (cardinality($2::uuid[]) = 0 AND m.proof = 'other_reference' OR m.id = ANY($2)) ORDER BY m.id FOR UPDATE OF m",
    )
    .bind(id)
    .bind(body.fixes.iter().map(|f| f.method_id).collect::<Vec<_>>())
    .fetch_all(&mut **tx)
    .await?;
    if body.fixes.iter().any(|f| !rows.iter().any(|r| r.0 == f.method_id)) {
        return Err(Error::invalid("fixes", "One of these has nothing to choose from. Look them up again."));
    }
    let actor = caller.actor();
    let mut out = Fixed { fixed: 0, left: Vec::new() };
    for (method, account, person, found) in rows {
        let wanted = body.fixes.iter().find(|f| f.method_id == method).and_then(|f| f.token_ref.as_deref());
        let mut held: Vec<Listed> = serde_json::from_value(found["methods"].clone()).unwrap_or_default();
        held.extend(serde_json::from_value::<Option<Listed>>(found["fits"].clone()).ok().flatten());
        let one = match wanted {
            Some(token) => {
                held.into_iter().find(|l| l.token == token).ok_or_else(|| Error::invalid("token_ref", "The provider does not hold this one for the payer."))?
            }
            None if held.len() == 1 => held.remove(0),
            None => return Err(Error::invalid("token_ref", "Several could be meant. Choose one.")),
        };
        let expected = Expected { token: one.token.clone(), kind: one.kind.clone(), last_four: one.last_four.clone() };
        let proof = judge(&expected, std::slice::from_ref(&one), next_run.unwrap_or(today), today).0;
        let mut saving = Connection::begin(&mut **tx).await?;
        let done = sqlx::query(
            "UPDATE billing.payment_method m SET token_ref = $2, kind = $3, label = $4, last_four = $5, expires_on = $6, proof = $7, proved_at = now(), proof_found = NULL, version = version + 1, updated_at = now(),
               works_at = billing.place($8, m.provider, $3) WHERE id = $1",
        )
        .bind(method)
        .bind(&one.token)
        .bind(&one.kind)
        .bind(&one.label)
        .bind(&one.last_four)
        .bind(one.expires_on)
        .bind(proof.code())
        .bind(id)
        .execute(&mut *saving)
        .await;
        match done {
            Ok(_) => saving.commit().await?,
            // Somebody else has it.
            Err(e) if e.as_database_error().is_some_and(|d| d.is_unique_violation()) => {
                saving.rollback().await?;
                out.left.push(method);
                continue;
            }
            Err(e) => return Err(e.into()),
        }
        out.fixed += 1;
        audit(tx, &actor, "payment_method.reference_fixed", ("account", account), person, None, Some(json!({ "label": one.label, "with_id": method }))).await?;
    }
    let answer = Answer::unversioned(StatusCode::OK, &out)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ConnectionTest {
    pub id: Uuid,
    /// `works`, `refused` or `unknown`. None while the provider has not answered.
    pub answer: Option<String>,
    pub note: Option<String>,
}

async fn tested(db: &mut PgConnection, id: Uuid) -> Result<ConnectionTest> {
    sqlx::query_as("SELECT id, answer, note FROM billing.provider_ask WHERE id = $1 AND what = 'works'")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::not_found("connection test"))
}

/// For whoever sets providers up, and for a person who runs the billing. Without a club it is a first look, before it is known which one it is about.
fn may_try(caller: &Caller, club: Option<Uuid>, what: &'static str) -> Result<()> {
    let may = |permission: &str| club.map_or_else(|| caller.need_any(&[permission]), |club| caller.need_of(permission, club, what));
    let sets = may("settings.manage");
    if sets.is_ok() || caller.is_key() { sets } else { caller.bills_a_club().iter().try_for_each(|permission| may(permission)) }
}

/// Try a provider account's keys with a call that charges nothing.
#[utoipa::path(post, path = "/v1/billing/provider-accounts/{id}/test", operation_id = "testProviderAccount", tag = "Moving payments", params(("id" = Uuid, Path)), responses((status = 200, body = ConnectionTest)))]
pub async fn works(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<ConnectionTest>> {
    may_try(&caller, None, "payment provider")?;
    let mut tx = app.pool.begin().await?;
    let account = provider_account(&mut tx, id).await?;
    may_try(&caller, Some(account.club_id), "payment provider")?;
    let ask = question(&mut tx, &account, "works", id, What::Works).await?;
    tx.commit().await?;
    let asked = ask.id;
    send(&app, ask).await?;
    Ok(Json(tested(&mut *app.pool.acquire().await?, asked).await?))
}

/// What came of trying a provider account's keys.
#[utoipa::path(get, path = "/v1/billing/provider-tests/{id}", operation_id = "readProviderTest", tag = "Moving payments", params(("id" = Uuid, Path)), responses((status = 200, body = ConnectionTest)))]
pub async fn test_result(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<ConnectionTest>> {
    may_try(&caller, None, "connection test")?;
    let club: Option<Uuid> = sqlx::query_scalar(
        "SELECT v.club_id FROM billing.provider_ask q JOIN billing.provider_account v ON v.id = q.provider_account_id WHERE q.id = $1 AND q.what = 'works'",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    may_try(&caller, Some(club.ok_or_else(|| Error::not_found("connection test"))?), "connection test")?;
    Ok(Json(tested(&mut *app.pool.acquire().await?, id).await?))
}
