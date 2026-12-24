//! Proving billing: the bills the current system made for a month, beside what Harbor works out for it.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use harbor_core::money;
use harbor_core::moving::{Cause, Differs, Facts, causes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{MoveRow, hold, joins, one, reasons};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result, Sent};

const MOST: usize = 200_000;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewProof {
    /// Any day of the month that was billed.
    pub month: NaiveDate,
    pub file_name: String,
    /// A CSV with one column that names the payer (number in the current system, Harbor id or email) and one with the amount.
    pub csv: String,
    pub payer_column: Option<String>,
    pub amount_column: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Sums {
    /// Payers whose bill is the same to the last cent.
    pub same: i64,
    pub differ: i64,
    pub here_minor: i64,
    pub there_minor: i64,
    pub currency: String,
    pub payer_column: String,
    pub amount_column: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[schema(as = BillingProof)]
pub struct Proof {
    pub id: Uuid,
    pub month: NaiveDate,
    pub file_name: String,
    pub by: String,
    pub created_at: DateTime<Utc>,
    pub sums: Sums,
    /// The few reasons behind the differences, the largest first.
    pub causes: Vec<Cause>,
    /// Nothing is left that nobody explained.
    pub explained: bool,
}

type Row = (Uuid, NaiveDate, String, Value, Value, Value, DateTime<Utc>);

/// The latest proof of each month, newest first.
async fn latest(db: &mut PgConnection, about: &MoveRow) -> Result<Vec<Proof>> {
    let rows: Vec<Row> =
        sqlx::query_as("SELECT DISTINCT ON (month) id, month, file_name, result, causes, actor, created_at FROM platform.move_proof WHERE move_id = $1 ORDER BY month DESC, created_at DESC, id DESC")
            .bind(about.id)
            .fetch_all(&mut *db)
            .await?;
    let said = reasons(db, about, "billing").await?;
    rows.into_iter()
        .map(|(id, month, file_name, sums, causes, actor, created_at)| {
            let mut causes: Vec<Cause> = serde_json::from_value(causes)?;
            for c in &mut causes {
                // A cause named by a plan holds for every month. A group of odd ones out is explained payer by payer.
                let one_by_one = || {
                    let all: Option<Vec<_>> = c.payers.iter().map(|p| said.get(&format!("payer {}", p.key))).collect();
                    all.and_then(|a| a.first().map(|r| (*r).clone()))
                };
                (c.reason, c.reason_by) =
                    said.get(&format!("{} {month}", c.key)).or_else(|| said.get(&c.key).filter(|_| lasting(&c.key))).cloned().or_else(one_by_one).unzip();
            }
            let explained = causes.iter().all(|c| c.reason.is_some());
            let by = actor["name"].as_str().unwrap_or("Harbor").into();
            Ok(Proof { id, month, file_name, by, created_at, sums: serde_json::from_value(sums)?, causes, explained })
        })
        .collect()
}

/// Whether a reason given for this cause in one month also holds for the next.
/// Who is in the other groups changes, so those are looked at every month.
fn lasting(cause: &str) -> bool {
    cause.starts_with("plan:") || matches!(cause, "tax" | "rounding")
}

pub struct Standing {
    pub proved: bool,
    pub evidence: String,
    pub open: Vec<String>,
}

pub async fn standing(db: &mut PgConnection, about: &MoveRow) -> Result<Standing> {
    let all = latest(db, about).await?;
    let say = |p: &Proof| {
        let open: Vec<String> =
            p.causes.iter().filter(|c| c.reason.is_none()).map(|c| format!("{}: {} ({} payers).", month_name(p.month), c.title, c.payers.len())).collect();
        open
    };
    let (proved, evidence) = match all.as_slice() {
        [] => (false, "No month was compared yet.".to_string()),
        [one] => (false, format!("{} was compared. The month before or after it is still to come.", month_name(one.month))),
        [a, b, ..] if b.month + Months::new(1) != a.month => {
            (false, format!("{} and {} were compared, and they do not follow each other.", month_name(b.month), month_name(a.month)))
        }
        [a, b, ..] if a.explained && b.explained => {
            (true, format!("{} and {} have no difference left that nobody explained.", month_name(b.month), month_name(a.month)))
        }
        _ => (false, "Two months in a row were compared, and some differences have no reason yet.".into()),
    };
    Ok(Standing { proved, evidence, open: all.iter().take(2).flat_map(say).collect() })
}

pub(crate) fn month_name(d: NaiveDate) -> String {
    d.format("%B %Y").to_string()
}

fn column(head: &csv::StringRecord, asked: Option<&str>, known: &[&str], field: &str, what: &str) -> Result<usize> {
    let plain = |h: &str| h.trim().trim_start_matches('\u{feff}').to_lowercase().replace([' ', '-'], "_");
    let found = match asked.filter(|a| !a.trim().is_empty()) {
        Some(asked) => head.iter().position(|h| plain(h) == plain(asked)),
        None => known.iter().find_map(|k| head.iter().position(|h| plain(h) == *k)),
    };
    found.ok_or_else(|| Error::invalid(field, format!("Harbor cannot tell which column has the {what}. Name it.")))
}

fn amount(text: &str, currency: &str) -> Option<i64> {
    let text = text.trim();
    let (text, sign) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')).map_or((text, 1), |t| (t, -1));
    let plain: String = text.chars().filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-')).collect();
    // Anything but digits, a point and a currency sign is not an amount.
    let odd = text.chars().any(|c| c.is_alphabetic());
    if odd { None } else { money::parse(&plain, currency).ok().map(|n| n * sign) }
}

/// The payer a file means, or none when nobody or more than one fits.
async fn who(db: &mut PgConnection, about: &MoveRow, written: &[String]) -> Result<HashMap<String, Vec<Uuid>>> {
    let known: Vec<(String, Uuid)> = sqlx::query_as(
        "SELECT lower(source_key), target_id FROM platform.import_record WHERE source = $2 AND file = 'people' AND lower(source_key) = ANY($1)
         UNION SELECT p.id::text, p.id FROM people.person p WHERE p.id::text = ANY($1)
         UNION SELECT lower(e.value), e.person_id FROM people.person_external_ref e WHERE lower(e.value) = ANY($1)
         UNION SELECT lower(c.value), c.person_id FROM people.person_contact c WHERE c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = ANY($1)
         UNION SELECT lower(o.name), o.id FROM people.company o WHERE lower(o.name) = ANY($1)",
    )
    .bind(written)
    .bind(&about.source)
    .fetch_all(db)
    .await?;
    let mut out: HashMap<String, Vec<Uuid>> = HashMap::new();
    for (w, p) in known {
        out.entry(w).or_default().push(p);
    }
    Ok(out)
}

async fn compare(db: &mut PgConnection, about: &MoveRow, body: &NewProof) -> Result<(Sums, Vec<Cause>)> {
    let club = about.club()?;
    let currency: String = sqlx::query_scalar("SELECT currency::text FROM platform.club WHERE id = $1").bind(club).fetch_one(&mut *db).await?;
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(body.csv.as_bytes());
    let unread = |e: csv::Error| Error::invalid("csv", format!("The file could not be read. {e}"));
    let head = reader.headers().map_err(unread)?.clone();
    let payers = ["payer_id", "payer", "member_id", "member_number", "member_no", "person_id", "customer_id", "id", "email", "member"];
    let payer_at = column(&head, body.payer_column.as_deref(), &payers, "payer_column", "payer")?;
    let amount_at = column(&head, body.amount_column.as_deref(), &["amount", "total", "amount_due", "billed", "charge", "price"], "amount_column", "amount")?;
    let mut rows: Vec<(u64, String, String)> = Vec::new();
    for record in reader.records() {
        let record = record.map_err(unread)?;
        if record.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        if rows.len() == MOST {
            return Err(Error::invalid("csv", format!("This file has more than {MOST} rows.")));
        }
        let cell = |n: usize| record.get(n).unwrap_or_default().trim().to_string();
        rows.push((record.position().map_or(0, csv::Position::line), cell(payer_at), cell(amount_at)));
    }
    if rows.is_empty() {
        return Err(Error::invalid("csv", "There are no bills in this file."));
    }
    let mut written: Vec<String> = rows.iter().map(|r| r.1.to_lowercase()).filter(|w| !w.is_empty()).collect();
    written.sort_unstable();
    written.dedup();
    let who = who(db, about, &written).await?;
    let mut here = joins::month(db, club, body.month).await?;

    let mut sums = Sums {
        currency: currency.clone(),
        payer_column: head.get(payer_at).unwrap_or_default().trim_start_matches('\u{feff}').into(),
        amount_column: head.get(amount_at).unwrap_or_default().into(),
        here_minor: here.values().map(|e| e.minor).sum(),
        ..Sums::default()
    };
    let mut differ: Vec<Differs> = Vec::new();
    // Several rows for one payer are one bill.
    let mut there: BTreeMap<Uuid, (i64, Vec<u64>, String)> = BTreeMap::new();
    for (line, w, text) in rows {
        let minor = amount(&text, &currency);
        let fits = who.get(&w.to_lowercase()).map(Vec::as_slice).unwrap_or_default();
        // Two people can share an email. The one who pays is meant.
        let paying: Vec<Uuid> = fits.iter().copied().filter(|p| here.contains_key(p)).collect();
        let person = match (paying.as_slice(), fits) {
            ([one], _) | ([], [one]) => Some(*one),
            _ => None,
        };
        sums.there_minor += minor.unwrap_or(0);
        match (person, minor) {
            (Some(person), Some(minor)) => {
                let bill = there.entry(person).or_insert_with(|| (0, Vec::new(), w));
                bill.0 += minor;
                bill.1.push(line);
            }
            _ => differ.push(Differs {
                key: if w.is_empty() { format!("line {line}") } else { w.to_lowercase() },
                payer: if w.is_empty() { format!("Line {line}") } else { w },
                there_minor: minor.unwrap_or(0),
                lines: vec![line],
                facts: Facts { unknown: person.is_none(), unreadable: minor.is_none(), ..Facts::default() },
                ..Differs::default()
            }),
        }
    }
    let covered: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT p.person_id FROM memberships.membership_person p JOIN memberships.membership m ON m.id = p.membership_id JOIN billing.account a ON a.id = m.account_id
         WHERE p.person_id = ANY($1) AND a.person_id IS DISTINCT FROM p.person_id AND m.state <> 'ended'",
    )
    .bind(there.keys().copied().collect::<Vec<_>>())
    .fetch_all(&mut *db)
    .await?;
    let named: Vec<(Uuid, String, bool)> = sqlx::query_as(
        "SELECT id, first_name || ' ' || last_name, true FROM people.person WHERE id = ANY($1) UNION ALL SELECT id, name, false FROM people.company WHERE id = ANY($1)",
    )
    .bind(there.keys().copied().collect::<Vec<_>>())
    .fetch_all(db)
    .await?;
    let names: HashMap<Uuid, (String, bool)> = named.into_iter().map(|(id, name, person)| (id, (name, person))).collect();
    for (payer, (minor, lines, w)) in there {
        let expected = here.remove(&payer);
        let ours = expected.as_ref().map_or(0, |e| e.minor);
        if ours == minor {
            sums.same += 1;
            continue;
        }
        let mut facts = expected.map(|e| e.facts).unwrap_or_default();
        facts.paid_by_other = covered.contains(&payer);
        let (name, person) = names.get(&payer).cloned().unwrap_or((w, false));
        differ.push(Differs {
            key: payer.to_string(),
            person_id: person.then(|| payer.to_string()),
            payer: name,
            here_minor: ours,
            there_minor: minor,
            lines,
            facts,
        });
    }
    for e in here.into_values().filter(|e| e.minor != 0) {
        differ.push(Differs {
            key: e.payer.to_string(),
            person_id: e.person.map(|p| p.to_string()),
            payer: e.name,
            here_minor: e.minor,
            facts: e.facts,
            ..Differs::default()
        });
    }
    sums.differ = differ.len() as i64;
    Ok((sums, causes(differ)))
}

/// The months compared so far, newest first, with what is behind the differences.
#[utoipa::path(get, path = "/v1/moves/{id}/proofs", operation_id = "listBillingProofs", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = [Proof])))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<Proof>>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    Ok(Json(latest(&mut db, &about).await?))
}

/// Compare a month the current system billed with what Harbor works out. Nobody is billed.
#[utoipa::path(post, path = "/v1/moves/{id}/proofs", operation_id = "addBillingProof", tag = "Moving data", params(("id" = Uuid, Path)), request_body = NewProof, responses((status = 201, body = Proof), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewProof>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need(permission)?;
    }
    let Json(mut body) = body?;
    body.month = body.month.with_day(1).unwrap_or(body.month);
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/proofs"));
    let tx = &mut change.tx;
    let about = hold(tx, &caller, "billing.write", id).await?;
    about.preparing()?;
    let (sums, causes) = compare(tx, &about, &body).await?;
    let new = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.move_proof (id, move_id, month, file_name, result, causes, actor) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(new)
        .bind(id)
        .bind(body.month)
        .bind(body.file_name.chars().take(200).collect::<String>())
        .bind(json!(sums))
        .bind(json!(causes))
        .bind(caller.actor())
        .execute(&mut **tx)
        .await?;
    audit(
        tx,
        &caller.actor(),
        "move.billing_compared",
        ("move", id),
        None,
        None,
        Some(json!({ "month": body.month, "same": sums.same, "differ": sums.differ })),
    )
    .await?;
    event(tx, &caller.actor(), "move.billing_compared", ("move", id), 1, json!({ "month": body.month, "same": sums.same, "differ": sums.differ })).await?;
    let made = latest(tx, &about).await?.into_iter().find(|p| p.id == new).ok_or_else(|| Error::not_found("month"))?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    change.finish(&app, answer).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_read_as_people_write_them_and_words_are_not_zero() {
        for (text, minor) in [("129.00", Some(12_900)), ("$1,290.50", Some(129_050)), ("(45.00)", Some(-4_500)), ("free", None), ("", None), ("12 USD", None)] {
            assert_eq!(amount(text, "USD"), minor, "{text}");
        }
    }
}
