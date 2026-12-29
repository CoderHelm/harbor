//! Holding a month Harbor worked out against another system's file, to prove a move before
//! the switch. Nothing is billed, whatever the file says.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

use super::ledger::PAYER;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};

/// The largest request. A file of this size has far more payers than a club.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
/// The most rows a file may have.
const MOST: usize = 200_000;
/// How many differences are kept. The counts are always of all of them.
const KEPT: usize = 2_000;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewComparison {
    pub file_name: String,
    /// A CSV with a heading row. One column names the payer by old id, Harbor id or email,
    /// and one holds the amount for the month.
    pub csv: String,
    /// The heading of the payer column. Guessed when left out.
    pub payer_column: Option<String>,
    pub amount_column: Option<String>,
    /// Whether the amounts have tax in them.
    pub with_tax: bool,
}

#[derive(Serialize, Deserialize, Default, ToSchema)]
pub struct Compared {
    pub payer_column: String,
    pub amount_column: String,
    pub with_tax: bool,
    /// Payers whose amount is the same to the last cent.
    pub same: i64,
    pub different: i64,
    pub only_here: i64,
    pub only_there: i64,
    /// Rows that could not be read, or name nobody Harbor knows.
    pub not_found: i64,
    pub here_minor: i64,
    pub there_minor: i64,
    /// The largest differences first.
    pub differences: Vec<MonthDifference>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct MonthDifference {
    /// `different`, `only_here`, `only_there` or `not_found`.
    pub kind: String,
    /// The payer as the file writes it.
    pub written: Option<String>,
    pub lines: Vec<u64>,
    pub account_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub here_minor: i64,
    pub there_minor: i64,
    /// What Harbor counted, in words.
    pub made_of: Vec<String>,
    pub why: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Comparison {
    pub id: Uuid,
    pub file_name: String,
    pub created_at: DateTime<Utc>,
    pub by: Option<String>,
    #[sqlx(json)]
    pub result: Compared,
}

fn column(headings: &csv::StringRecord, asked: Option<&str>, known: &[&str], field: &str, what: &str) -> Result<usize> {
    let plain = |h: &str| h.trim().trim_start_matches('\u{feff}').to_lowercase().replace([' ', '-'], "_");
    let found = match asked.filter(|a| !a.trim().is_empty()) {
        Some(asked) => headings.iter().position(|h| plain(h) == plain(asked)),
        None => known.iter().find_map(|k| headings.iter().position(|h| plain(h) == *k)),
    };
    found.ok_or_else(|| Error::invalid(field, format!("Harbor can't tell which column has the {what}. Choose the column.")))
}

/// Reads an amount the way another system may write it: with or without a currency sign and thousands.
fn amount(text: &str, currency: &str) -> Result<i64, String> {
    let text = text.trim();
    let (text, sign) = match text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        Some(inside) => (inside, -1),
        None => (text, 1),
    };
    let plain: String = text.chars().filter(|c| !c.is_whitespace() && *c != ',' && *c != '$').collect();
    harbor_core::money::parse(&plain, currency).map(|n| n * sign)
}

/// Holds a run made to compare against another system's file.
#[utoipa::path(post, path = "/v1/billing/runs/{id}/comparisons", operation_id = "compareBillingRun", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewComparison,
    responses((status = 201, body = Comparison), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewComparison>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/runs/{id}/comparisons"));
    let tx = &mut change.tx;
    let run: Option<(Uuid, String, String)> =
        sqlx::query_as("SELECT r.club_id, r.state, c.currency::text FROM billing.run r JOIN platform.club c ON c.id = r.club_id WHERE r.id = $1")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (club, state, currency) = run.ok_or_else(|| Error::not_found("billing run"))?;
    for permission in caller.bills_a_club() {
        caller.need_of(permission, club, "billing run")?;
    }
    if state == "previewing" || state == "failed" {
        return Err(Error::conflict("The month has not been calculated yet."));
    }

    if let Some(place) = &app.place {
        place.allow_comparison(tx, body.csv.len()).await?;
    }

    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(body.csv.as_bytes());
    let unread = |e: csv::Error| Error::invalid("csv", format!("The file could not be read. {e}"));
    let headings = reader.headers().map_err(unread)?.clone();
    let payer_at = column(
        &headings,
        body.payer_column.as_deref(),
        &["payer_id", "payer", "member_id", "person_id", "account_id", "id", "email", "member"],
        "payer_column",
        "payer",
    )?;
    let amount_at = column(&headings, body.amount_column.as_deref(), &["amount", "total", "amount_due", "charge", "price"], "amount_column", "amount")?;
    let mut rows: Vec<(u64, String, Result<i64, String>)> = Vec::new();
    for record in reader.records() {
        let record = record.map_err(unread)?;
        let line = record.position().map_or(0, csv::Position::line);
        if record.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        if rows.len() == MOST {
            return Err(Error::invalid("csv", format!("This file has more than {MOST} rows.")));
        }
        rows.push((line, record.get(payer_at).unwrap_or_default().trim().to_string(), amount(record.get(amount_at).unwrap_or_default(), &currency)));
    }

    // Any of the ways a payer can be written, to the person they are.
    let mut written: Vec<String> = rows.iter().map(|r| r.1.to_lowercase()).filter(|w| !w.is_empty()).collect();
    written.sort_unstable();
    written.dedup();
    let known: Vec<(String, Uuid)> = sqlx::query_as(
        "SELECT w, id FROM unnest($1::text[]) w JOIN people.person p ON p.id::text = w
         UNION SELECT lower(e.value), e.person_id FROM people.person_external_ref e WHERE lower(e.value) = ANY($1)
         UNION SELECT lower(c.value), c.person_id FROM people.person_contact c WHERE c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = ANY($1)
         UNION SELECT a.id::text, a.person_id FROM billing.account a WHERE a.id::text = ANY($1) AND a.person_id IS NOT NULL",
    )
    .bind(&written)
    .fetch_all(&mut **tx)
    .await?;
    let mut people: HashMap<String, Vec<Uuid>> = HashMap::new();
    for (w, person) in known {
        people.entry(w).or_default().push(person);
    }

    #[derive(FromRow)]
    struct Here {
        account_id: Uuid,
        person_id: Option<Uuid>,
        payer: Option<String>,
        net_minor: i64,
        total_minor: i64,
        #[sqlx(json)]
        lines: Vec<super::runs::RunLine>,
    }
    let sql = format!(
        "SELECT i.account_id, a.person_id, {PAYER} AS payer, i.net_minor, i.total_minor, i.lines FROM billing.run_item i JOIN billing.account a ON a.id = i.account_id WHERE i.run_id = $1 AND i.total_minor <> 0"
    );
    let here: Vec<Here> = sqlx::query_as(fixed(sql)).bind(id).fetch_all(&mut **tx).await?;
    let worth = |h: &Here| if body.with_tax { h.total_minor } else { h.net_minor };
    let by_person: HashMap<Uuid, usize> = here.iter().enumerate().filter_map(|(n, h)| Some((h.person_id?, n))).collect();

    let mut out = Compared {
        payer_column: headings.get(payer_at).unwrap_or_default().trim_start_matches('\u{feff}').into(),
        amount_column: headings.get(amount_at).unwrap_or_default().into(),
        with_tax: body.with_tax,
        here_minor: here.iter().map(worth).sum(),
        ..Compared::default()
    };
    let blank = |kind: &str| MonthDifference {
        kind: kind.into(),
        written: None,
        lines: Vec::new(),
        account_id: None,
        person_id: None,
        payer: None,
        here_minor: 0,
        there_minor: 0,
        made_of: Vec::new(),
        why: None,
    };
    // The same payer on several rows is one bill.
    let mut there: BTreeMap<Uuid, (i64, Vec<u64>, String)> = BTreeMap::new();
    for (line, w, minor) in rows {
        let who = people.get(&w.to_lowercase()).map(Vec::as_slice).unwrap_or_default();
        // Two people can share an email. The one with a bill is meant.
        let billed: Vec<Uuid> = who.iter().copied().filter(|p| by_person.contains_key(p)).collect();
        let person = match (billed.as_slice(), who) {
            ([one], _) | ([], [one]) => Ok(*one),
            ([], []) => Err("No match in Harbor.".to_string()),
            _ => Err("This matches more than one person.".to_string()),
        };
        match (person, minor) {
            (Ok(person), Ok(minor)) => {
                out.there_minor += minor;
                let entry = there.entry(person).or_insert_with(|| (0, Vec::new(), w));
                entry.0 += minor;
                entry.1.push(line);
            }
            (person, minor) => {
                out.not_found += 1;
                let there_minor = minor.as_ref().copied().unwrap_or(0);
                out.there_minor += there_minor;
                out.differences.push(MonthDifference {
                    written: Some(w),
                    lines: vec![line],
                    there_minor,
                    why: minor.err().or(person.err()),
                    ..blank("not_found")
                });
            }
        }
    }
    let mut names: Vec<Uuid> = Vec::new();
    for h in &here {
        let (amount, theirs) = (worth(h), h.person_id.and_then(|p| there.remove(&p)));
        let there_minor = theirs.as_ref().map_or(0, |t| t.0);
        if theirs.is_some() && there_minor == amount {
            out.same += 1;
            continue;
        }
        let kind = if theirs.is_some() { "different" } else { "only_here" };
        if theirs.is_some() {
            out.different += 1
        } else {
            out.only_here += 1
        }
        let (_, lines, written) = theirs.unwrap_or_default();
        out.differences.push(MonthDifference {
            written: Some(written).filter(|w| !w.is_empty()),
            lines,
            account_id: Some(h.account_id),
            person_id: h.person_id,
            payer: h.payer.clone(),
            here_minor: amount,
            there_minor,
            made_of: h
                .lines
                .iter()
                .map(|l| {
                    let detail = l.detail.as_ref().map(|d| format!(" ({d})")).unwrap_or_default();
                    format!(
                        "{}{detail}: {}",
                        l.description,
                        harbor_core::money::format(if body.with_tax { l.net_minor + l.tax_minor } else { l.net_minor }, &currency)
                    )
                })
                .collect(),
            ..blank(kind)
        });
    }
    for (person, (there_minor, lines, w)) in there {
        if there_minor == 0 {
            // Nothing there and nothing here is the same.
            out.same += 1;
            continue;
        }
        out.only_there += 1;
        names.push(person);
        out.differences.push(MonthDifference { written: Some(w), lines, person_id: Some(person), there_minor, ..blank("only_there") });
    }
    let names: HashMap<Uuid, String> = sqlx::query_as("SELECT id, first_name || ' ' || last_name FROM people.person WHERE id = ANY($1)")
        .bind(&names)
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .collect();
    for d in out.differences.iter_mut().filter(|d| d.kind == "only_there") {
        d.payer = d.person_id.and_then(|p| names.get(&p).cloned());
    }
    out.differences.sort_by_key(|d| (std::cmp::Reverse((d.here_minor - d.there_minor).abs()), d.lines.first().copied()));
    out.differences.truncate(KEPT);

    let comparison = Uuid::now_v7();
    let actor = caller.actor();
    let file_name: String = body.file_name.chars().take(200).collect();
    sqlx::query("INSERT INTO billing.comparison (id, run_id, file_name, result, actor) VALUES ($1, $2, $3, $4, $5)")
        .bind(comparison)
        .bind(id)
        .bind(&file_name)
        .bind(serde_json::to_value(&out)?)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    audit(
        tx,
        &actor,
        "billing_run.compared",
        ("billing_run", id),
        None,
        None,
        Some(json!({ "file": file_name, "differences": out.different + out.only_here + out.only_there + out.not_found })),
    )
    .await?;
    let made: Comparison = sqlx::query_as("SELECT id, file_name, created_at, actor ->> 'name' AS by, result FROM billing.comparison WHERE id = $1")
        .bind(comparison)
        .fetch_one(&mut **tx)
        .await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    change.finish(&app, answer).await
}

/// The comparisons made with a run, newest first.
#[utoipa::path(get, path = "/v1/billing/runs/{id}/comparisons", operation_id = "listComparisons", tag = "Billing", params(("id" = Uuid, Path)), responses((status = 200, body = [Comparison]), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<Comparison>>> {
    caller.need_any(&["billing.read"])?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    caller.need_of("billing.read", club.ok_or_else(|| Error::not_found("billing run"))?, "billing run")?;
    Ok(Json(
        sqlx::query_as(
            "SELECT id, file_name, created_at, actor ->> 'name' AS by, result FROM billing.comparison WHERE run_id = $1 ORDER BY created_at DESC LIMIT 20",
        )
        .bind(id)
        .fetch_all(&app.pool)
        .await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_read_as_other_systems_write_them() {
        for (text, minor) in [("129.00", 12_900), ("$1,290.50", 129_050), ("(45.00)", -4_500), (" 12 ", 1_200)] {
            assert_eq!(amount(text, "USD"), Ok(minor), "{text}");
        }
        assert!(amount("free", "USD").is_err() && amount("", "USD").is_err());
    }
}
