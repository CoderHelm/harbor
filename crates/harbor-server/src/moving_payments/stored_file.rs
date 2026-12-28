//! Cards on their way from another processor: the list that says who is who, and the file the
//! provider gives back. Neither ever holds a card number.

use std::collections::HashMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use harbor_core::paying::{Joined, Match, Payer, join, read_output};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Connection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::billing::ledger::PAYER;
use crate::change::{audit, event, fetched};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

pub const MAX_BYTES: usize = 32 * 1024 * 1024;

/// The payers of a club with the reference each will have at the new provider, for whoever sends the cards.
/// Only for a person who signed in within the last ten minutes.
#[utoipa::path(get, path = "/v1/clubs/{id}/moving/to-send.csv", operation_id = "downloadCardsToMove", tag = "Moving payments", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "text/csv", body = String), (status = 403, body = Problem)))]
pub async fn to_send(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<axum::response::Response> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, id)?;
    }
    caller.proved_person()?;
    let rows: Vec<(String, String, String, String, String, String, String)> = sqlx::query_as(
        "SELECT a.id::text, coalesce((SELECT min(source_key) FROM platform.import_record WHERE file = 'payment_methods' AND target_id = m.id), m.id::text), coalesce(m.payer_ref, ''), m.token_ref, m.kind, coalesce(m.last_four, ''),
           coalesce(m.expires_on::text, '')
         FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.ended_at IS NULL ORDER BY 1, 2",
    )
    .bind(id)
    .fetch_all(&app.pool)
    .await?;
    let mut csv = csv::Writer::from_writer(Vec::new());
    let broken = |e: csv::Error| Error::Broken(e.into());
    csv.write_record(["shopperReference", "echodata", "old_payer_reference", "old_stored_reference", "kind", "last_four", "expires_on"]).map_err(broken)?;
    let count = rows.len();
    for (account, echo, payer, token, kind, four, expires) in rows {
        csv.write_record([account, echo, payer, token, kind, four, expires]).map_err(broken)?;
    }
    let file = super::history::file("cards-to-move.csv", csv)?;
    fetched(&app, &caller, "cards_to_move.fetched", id, json!({ "count": count })).await?;
    Ok(file)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Reading {
    /// Whose file it is, such as `adyen`.
    pub provider: String,
    /// Store what was found. Without it the file is only read.
    #[serde(default)]
    pub save: bool,
}

/// Read only after the caller is known to have the right.
type Asked = std::result::Result<Query<Reading>, QueryRejection>;

#[derive(Serialize, ToSchema)]
pub struct FileRow {
    pub line: u64,
    /// `reference`, `echo`, `skipped`, `nobody`, `several`, `disagrees` or `no_token`.
    pub found: Match,
    pub payer: Option<String>,
    pub account_id: Option<Uuid>,
    pub label: String,
    pub message: String,
}

#[derive(Serialize, ToSchema)]
pub struct FileRead {
    pub rows: i64,
    pub matched: i64,
    /// Stored now, or that would be.
    pub stored: i64,
    /// Every row that was not matched, and the ones that could not be stored.
    pub open: Vec<FileRow>,
    /// Payers with a way to pay on file that no row of the file is about.
    pub not_in_file: Vec<String>,
    pub saved: bool,
}

/// Read the file a provider gave back after moving cards, or a report of its stored cards, and join it to the payers.
#[utoipa::path(post, path = "/v1/clubs/{id}/moving/stored-file", operation_id = "readStoredFile", tag = "Moving payments", params(("id" = Uuid, Path), Reading), request_body(content = String, content_type = "text/csv"),
    responses((status = 200, body = FileRead), (status = 422, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, q: Asked, body: Bytes) -> Result<Json<FileRead>> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, id)?;
    }
    let Query(q) = q.map_err(|e| Error::invalid("provider", e.body_text()))?;
    if q.save {
        caller.proved_person()?;
    }
    let provider = q.provider.trim().to_lowercase();
    if provider.is_empty() {
        return Err(Error::invalid("provider", "Say which provider the file is from."));
    }
    let rows = read_output(&body).map_err(|e| Error::invalid("file", e))?;
    let mut tx = app.pool.begin().await?;
    let sql = format!("SELECT a.id, {PAYER} FROM billing.account a WHERE a.club_id = $1 ORDER BY a.id FOR UPDATE");
    let accounts: Vec<(Uuid, Option<String>)> = sqlx::query_as(fixed(sql)).bind(id).fetch_all(&mut *tx).await?;
    let mut names: HashMap<Uuid, Vec<String>> = accounts.iter().map(|a| (a.0, vec![a.0.to_string()])).collect();
    let known: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT m.account_id, m.payer_ref FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.payer_ref IS NOT NULL
         UNION SELECT a.id, r.source_key FROM billing.account a JOIN platform.import_record r ON r.file = 'people' AND r.target_id = a.person_id WHERE a.club_id = $1
         UNION SELECT a.id, r.value FROM billing.account a JOIN people.person_external_ref r ON r.person_id = a.person_id WHERE a.club_id = $1 AND r.system <> 'card'
         UNION SELECT m.account_id, r.source_key FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id JOIN platform.import_record r ON r.file = 'payment_methods' AND r.target_id = m.id WHERE a.club_id = $1",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    known.into_iter().for_each(|(a, name)| names.entry(a).or_default().push(name));
    let payers: Vec<Payer<Uuid>> = names.into_iter().map(|(id, names)| Payer { id, names }).collect();
    let joined = join(rows, &payers);
    let called: HashMap<Uuid, Option<String>> = accounts.into_iter().collect();
    let mut out = FileRead { rows: joined.len() as i64, matched: 0, stored: 0, open: Vec::new(), not_in_file: Vec::new(), saved: q.save };
    let mut seen = Vec::new();
    for j in joined {
        let row = |found, message: String| FileRow {
            line: j.row.line,
            found,
            payer: j.payer.and_then(|p| called.get(&p).cloned().flatten()),
            account_id: j.payer,
            label: label(&j),
            message,
        };
        let Some(payer) = j.payer else {
            out.open.push(row(j.by, why(&j)));
            continue;
        };
        out.matched += 1;
        seen.push(payer);
        if store(&mut tx, payer, &provider, &j).await? {
            out.stored += 1;
        } else {
            out.open.push(row(j.by, "This stored card is on file for another payer.".into()));
        }
    }
    let sql = format!(
        "SELECT DISTINCT {PAYER} FROM billing.account a JOIN billing.payment_method m ON m.account_id = a.id AND m.ended_at IS NULL WHERE a.club_id = $1 AND NOT a.id = ANY($2) AND ({PAYER}) IS NOT NULL ORDER BY 1 LIMIT 1000"
    );
    out.not_in_file = sqlx::query_scalar(fixed(sql)).bind(id).bind(&seen).fetch_all(&mut *tx).await?;
    if q.save {
        let actor = caller.actor();
        audit(&mut tx, &actor, "stored_file.read", ("club", id), None, None, Some(json!({ "rows": out.rows, "count": out.stored, "provider": provider })))
            .await?;
        event(&mut tx, &actor, "stored_file.read", ("club", id), 1, json!({ "stored": out.stored })).await?;
        tx.commit().await?;
        app.publish().await;
    } else {
        tx.rollback().await?;
    }
    Ok(Json(out))
}

/// Why a row of the file was not matched, in words that do not blame the card for a number that nobody knows.
fn why(j: &Joined<Uuid>) -> String {
    let number = if j.row.payer_ref.is_empty() { &j.row.echo } else { &j.row.payer_ref };
    let said = j.row.message.as_str();
    match j.by {
        Match::Skipped if said.is_empty() => "The provider did not bring this one in.".into(),
        Match::Skipped => format!("The provider did not bring this one in. It says: {said}"),
        Match::Nobody if number.is_empty() => "The row has no number for the payer.".into(),
        Match::Nobody => format!("Harbor does not know the number {number}. The card may be fine."),
        Match::Several => format!("The number {number} fits more than one payer in Harbor."),
        Match::Disagrees => "The two numbers in this row lead to two different payers in Harbor.".into(),
        Match::NoToken => "The row has no reference for a stored card or bank account.".into(),
        Match::Reference | Match::Echo => said.into(),
    }
}

fn label(j: &Joined<Uuid>) -> String {
    let mut brand = j.row.brand.clone();
    if let Some(first) = brand.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    match (&j.row.last_four, brand.as_str()) {
        (Some(four), "") => format!("Ending {four}"),
        (Some(four), brand) => format!("{brand} ending {four}"),
        (None, brand) => brand.into(),
    }
}

/// Puts the provider's reference in the place of the one it replaces, so that a membership that
/// names it keeps doing so. False when somebody else has it.
async fn store(tx: &mut sqlx::PgConnection, account: Uuid, provider: &str, j: &Joined<Uuid>) -> Result<bool> {
    let mut saving = Connection::begin(&mut *tx).await?;
    match put(&mut saving, account, provider, j).await {
        Ok(()) => saving.commit().await?,
        Err(e) if e.as_database_error().is_some_and(|d| d.is_unique_violation()) => {
            saving.rollback().await?;
            return Ok(false);
        }
        Err(e) => return Err(e.into()),
    }
    Ok(true)
}

async fn put(tx: &mut sqlx::PgConnection, account: Uuid, provider: &str, j: &Joined<Uuid>) -> sqlx::Result<()> {
    let holder: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing.payment_method WHERE provider = $1 AND token_ref = $2 AND account_id = $3")
        .bind(provider)
        .bind(&j.row.token)
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?;
    // The one that was sent along, or the only one it could be.
    let old: Vec<Uuid> = sqlx::query_scalar(
        "SELECT m.id FROM billing.payment_method m WHERE m.account_id = $1 AND m.ended_at IS NULL AND m.proof IS DISTINCT FROM 'matched' AND (m.id::text = $2
           OR EXISTS (SELECT 1 FROM platform.import_record r WHERE r.file = 'payment_methods' AND r.target_id = m.id AND r.source_key = $2)) AND $2 <> ''",
    )
    .bind(account)
    .bind(&j.row.echo)
    .fetch_all(&mut *tx)
    .await?;
    let old = match old.as_slice() {
        [one] => Some(*one),
        _ => {
            let fits: Vec<Uuid> = sqlx::query_scalar(
                "SELECT id FROM billing.payment_method WHERE account_id = $1 AND ended_at IS NULL AND kind = 'card' AND proof IS DISTINCT FROM 'matched' AND ($2::text IS NULL OR last_four IS NULL OR last_four = $2)",
            )
            .bind(account)
            .bind(&j.row.last_four)
            .fetch_all(&mut *tx)
            .await?;
            if let [one] = fits.as_slice() { Some(*one) } else { None }
        }
    };
    let payer_ref = Some(&j.row.payer_ref).filter(|p| !p.is_empty());
    let merchant = Some(&j.row.account).filter(|a| !a.is_empty());
    match holder.or(old) {
        Some(method) => {
            sqlx::query(
                "UPDATE billing.payment_method SET provider = $2, token_ref = $3, payer_ref = coalesce($4, payer_ref), label = coalesce(nullif($5, ''), label), last_four = coalesce($6, last_four), expires_on = coalesce($7, expires_on),
                   merchant_account = $8, proof = NULL, proved_at = NULL, proof_found = NULL, ended_at = NULL, version = version + 1, updated_at = now() WHERE id = $1",
            )
            .bind(method)
            .bind(provider)
            .bind(&j.row.token)
            .bind(payer_ref)
            .bind(label(j))
            .bind(&j.row.last_four)
            .bind(j.row.expires_on)
            .bind(merchant)
            .execute(tx)
            .await?;
        }
        None => {
            // It is the default only when there is nothing else to choose from.
            sqlx::query(
                "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, payer_ref, kind, label, last_four, expires_on, merchant_account, is_default)
                 VALUES ($1, $2, $3, $4, $5, 'card', $6, $7, $8, $9, NOT EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = $2 AND ended_at IS NULL))",
            )
            .bind(Uuid::now_v7())
            .bind(account)
            .bind(provider)
            .bind(&j.row.token)
            .bind(payer_ref)
            .bind(label(j))
            .bind(&j.row.last_four)
            .bind(j.row.expires_on)
            .bind(merchant)
            .execute(tx)
            .await?;
        }
    }
    Ok(())
}
