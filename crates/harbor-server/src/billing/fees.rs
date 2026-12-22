//! What a late cancel or a no show costs. The booking says that there is a fee, and the next bill of whoever pays for the
//! membership has it. The invoice line has a key made of the booking's id, and the database takes that key once.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::accounts::account_for;
use super::invoices::{self, Line, hold, limit, reason};
use super::settings::{self, Club};
use super::{debts, stops};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

const KEY: &str = "booking:";

fn key(booking: Uuid) -> String {
    format!("{KEY}{booking}")
}

/// The booking an invoice line is the fee for.
pub(super) fn booking(once_key: &str) -> Option<Uuid> {
    once_key.strip_prefix(KEY)?.parse().ok()
}

/// A fee that is on no bill yet, with who gets it.
#[derive(Clone, Debug, FromRow)]
pub(super) struct Fee {
    pub booking_id: Uuid,
    person_id: Uuid,
    person: String,
    what: String,
    on: NaiveDate,
    missed: bool,
    pub amount_minor: i64,
    /// The own payer of the membership they came with. Empty when no person pays for them.
    pub account_id: Option<Uuid>,
    pub membership_id: Option<Uuid>,
}

#[derive(Default)]
pub(super) struct Which<'a> {
    pub bookings: Option<&'a [Uuid]>,
    /// Only for people on a membership this account pays, or the account's own.
    pub account: Option<Uuid>,
    /// Noted up to this moment.
    pub until: Option<DateTime<Utc>>,
    /// Hold them, so that nobody lets one go meanwhile. One that somebody is changing right now is left out.
    pub hold: bool,
}

/// The fees a run at this club would bill. Whoever pays a membership at another club gets them there.
pub(super) async fn open(db: &mut PgConnection, club: Uuid, which: Which<'_>) -> Result<Vec<Fee>> {
    let sql = format!(
        "SELECT b.id AS booking_id, b.person_id, p.first_name || ' ' || p.last_name AS person, coalesce(s.title, a.name) AS what, s.on_date AS on, b.state = 'no_show' AS missed,
           b.fee_minor AS amount_minor, pay.account_id, pay.membership_id
         FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN bookings.activity a ON a.id = s.activity_id JOIN people.person p ON p.id = b.person_id
           JOIN platform.club c ON c.id = s.club_id
         LEFT JOIN LATERAL (SELECT o.id AS account_id, o.club_id, o.person_id, m.id AS membership_id
           FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN billing.account o ON o.id = m.account_id
           WHERE mp.person_id = b.person_id AND o.person_id IS NOT NULL AND o.currency = c.currency AND mp.starts_on <= s.on_date AND (mp.ends_on IS NULL OR mp.ends_on >= s.on_date)
             AND m.starts_on <= s.on_date AND (m.ends_on IS NULL OR m.ends_on >= s.on_date)
           ORDER BY o.club_id = s.club_id DESC, m.starts_on DESC, m.id LIMIT 1) pay ON true
         WHERE b.penalty = 'fee' AND b.fee_minor > 0 AND coalesce(pay.club_id, s.club_id) = $1 AND ($2::uuid[] IS NULL OR b.id = ANY($2))
           AND ($3::uuid IS NULL OR b.person_id IN (SELECT person_id FROM billing.account WHERE id = $3 UNION SELECT mp.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id WHERE m.account_id = $3))
           AND ($4::timestamptz IS NULL OR coalesce(b.cancelled_at, s.ends_at) <= $4)
           AND platform.may_charge_for(coalesce(pay.club_id, s.club_id), coalesce(pay.person_id, b.person_id), coalesce(b.cancelled_at, s.ends_at))
           AND NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = '{KEY}' || b.id)
         ORDER BY s.on_date, b.id {}",
        if which.hold { "FOR NO KEY UPDATE OF b SKIP LOCKED" } else { "" }
    );
    let mut found: Vec<Fee> = sqlx::query_as(fixed(sql)).bind(club).bind(which.bookings).bind(which.account).bind(which.until).fetch_all(&mut *db).await?;
    if let Some(account) = which.account {
        let own: Option<Uuid> = sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(account).fetch_one(db).await?;
        found.retain(|f| f.account_id.map_or(own == Some(f.person_id), |a| a == account));
    }
    Ok(found)
}

/// Gives everybody whom nobody pays for an account of their own.
pub(super) async fn with_payers(tx: &mut PgConnection, club: &Club, fees: Vec<Fee>) -> Result<Vec<(Uuid, Fee)>> {
    let mut out = Vec::new();
    for f in fees {
        let account = match f.account_id {
            Some(a) => a,
            None => account_for(tx, (club.id, &club.currency), Some(f.person_id), None).await?,
        };
        out.push((account, f));
    }
    Ok(out)
}

impl Fee {
    pub fn line(&self, club: &Club) -> Line {
        let s = &club.settings;
        Line {
            description: if self.missed { "No show fee" } else { "Late cancel fee" }.into(),
            detail: Some(format!("{}, {}", self.what, self.on.format("%b %-d"))),
            amount_minor: self.amount_minor,
            tax_category: s.fee_tax.clone().unwrap_or_else(|| s.default_tax.clone()),
            ledger_code: s.fee_ledger_code.clone(),
            membership_id: None,
            plan_id: None,
            person_id: Some(self.person_id),
            period: None,
            days: None,
            once_key: Some(key(self.booking_id)),
            fixed: None,
        }
    }
}

/// The fees that were billed in the month a day begins, by payer, to hold the next month against.
pub(super) async fn billed_in(db: &mut PgConnection, club: &Club, month: NaiveDate) -> Result<Vec<(Uuid, Line)>> {
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT i.account_id, sum(CASE WHEN $3 THEN l.net_minor + l.tax_minor ELSE l.net_minor END)::bigint FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
           JOIN billing.run r ON r.id = i.run_id WHERE i.club_id = $1 AND r.period_start = $2 AND l.once_key LIKE 'booking:%' GROUP BY 1",
    )
    .bind(club.id)
    .bind(month)
    .bind(club.settings.prices_include_tax)
    .fetch_all(db)
    .await?;
    let line = |amount_minor| Line {
        description: String::new(),
        detail: None,
        amount_minor,
        tax_category: String::new(),
        ledger_code: String::new(),
        membership_id: None,
        plan_id: None,
        person_id: None,
        period: None,
        days: None,
        once_key: None,
        fixed: None,
    };
    Ok(rows.into_iter().map(|(account, amount)| (account, line(amount))).collect())
}

/// A fee for a late cancel or a no show that something is still to be done about.
#[derive(Serialize, FromRow, ToSchema)]
pub struct BookingFee {
    pub booking_id: Uuid,
    pub person_id: Uuid,
    pub person: String,
    /// The class or court.
    pub what: String,
    pub on: NaiveDate,
    /// They did not come. Otherwise they cancelled late.
    pub missed: bool,
    /// The fee as the club writes prices. One that is to be given back is with its tax.
    pub amount_minor: i64,
    /// `not_billed`, or `give_back` when it was billed and the booking has no fee any more.
    pub reason: String,
}

/// Fees at a club, or of one payer, that are on no bill yet, and billed ones that are not owed any more.
pub(super) async fn to_do(db: &mut PgConnection, club: Uuid, which: Which<'_>) -> Result<Vec<BookingFee>> {
    let account = which.account;
    let mut out: Vec<BookingFee> = sqlx::query_as(
        "SELECT b.id AS booking_id, b.person_id, p.first_name || ' ' || p.last_name AS person, coalesce(s.title, a.name) AS what, s.on_date AS on, l.description = 'No show fee' AS missed,
           l.net_minor + l.tax_minor AS amount_minor, 'give_back' AS reason
         FROM billing.invoice_line l JOIN billing.invoice_standing i ON i.id = l.invoice_id JOIN bookings.booking b ON b.id = CASE WHEN l.once_key LIKE 'booking:%' THEN substr(l.once_key, 9)::uuid END
           JOIN bookings.session s ON s.id = b.session_id JOIN bookings.activity a ON a.id = s.activity_id JOIN people.person p ON p.id = b.person_id
         WHERE l.once_key LIKE 'booking:%' AND i.club_id = $1 AND ($2::uuid IS NULL OR i.account_id = $2) AND (b.penalty IS DISTINCT FROM 'fee' OR b.fee_minor IS NULL)
           AND NOT EXISTS (SELECT 1 FROM billing.invoice n WHERE n.credits_id = i.id AND (i.credited_minor >= i.total_minor
             OR EXISTS (SELECT 1 FROM billing.invoice_line WHERE invoice_id = n.id AND once_key = 'booking-back:' || b.id)))
         ORDER BY s.on_date, b.id",
    )
    .bind(club)
    .bind(account)
    .fetch_all(&mut *db)
    .await?;
    out.extend(open(db, club, which).await?.into_iter().map(|f| BookingFee {
        booking_id: f.booking_id,
        person_id: f.person_id,
        person: f.person,
        what: f.what,
        on: f.on,
        missed: f.missed,
        amount_minor: f.amount_minor,
        reason: "not_billed".into(),
    }));
    Ok(out)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct WaiveFee {
    pub reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct WaivedFee {
    pub booking_id: Uuid,
    /// Set when the fee was billed already. What was paid of it is then account credit.
    pub credit_note_id: Option<Uuid>,
}

/// Let the fee for a late cancel or a no show go. One that is on a bill is taken off with a credit note, which needs `billing.write`.
#[utoipa::path(post, path = "/v1/bookings/{id}/waive-fee", operation_id = "waiveBookingFee", tag = "Billing", params(("id" = Uuid, Path)), request_body = WaiveFee,
    responses((status = 200, body = WaivedFee), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn waive(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<WaiveFee>) -> Result<Answer> {
    caller.need("bookings.write")?;
    let why = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/bookings/{id}/waive-fee"));
    let tx = &mut change.tx;
    let row: Option<(Uuid, Uuid, bool)> = sqlx::query_as(
        "SELECT s.club_id, b.person_id, b.penalty IS NOT DISTINCT FROM 'fee' FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.id = $1 FOR UPDATE OF b",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (club, person, has_fee) = row.ok_or_else(|| Error::not_found("booking"))?;
    caller.need_at("bookings.write", club)?;
    let billed: Option<(Uuid, Uuid, i64, bool)> = sqlx::query_as(
        "SELECT i.id, i.account_id, l.net_minor + l.tax_minor, EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = $2)
         FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.once_key = $1",
    )
    .bind(key(id))
    .bind(format!("booking-back:{id}"))
    .fetch_optional(&mut **tx)
    .await?;
    let actor = caller.actor();
    let credit_note_id = match billed {
        Some((.., true)) => return Err(Error::conflict("This fee was given back already.")),
        Some((invoice, account, amount, false)) => {
            let payer = hold(tx, account).await?;
            caller.need_at("billing.write", payer.club_id)?;
            let club = settings::club(tx, payer.club_id).await?;
            limit(&caller, &club, amount)?;
            let note = invoices::fee_back(tx, &club, &payer, invoice, id, why, &actor).await?;
            debts::look(tx, &club, payer.id).await?;
            Some(note)
        }
        None if !has_fee => return Err(Error::conflict("There is no fee on this booking.")),
        None => None,
    };
    let after: i32 = sqlx::query_scalar(
        "UPDATE bookings.booking SET penalty = CASE WHEN penalty = 'fee' THEN NULL ELSE penalty END, fee_minor = NULL, reason = $2, version = version + 1, updated_at = now() WHERE id = $1 RETURNING version",
    )
    .bind(id)
    .bind(why)
    .fetch_one(&mut **tx)
    .await?;
    let about = json!({ "reason": why, "credit_note_id": credit_note_id });
    audit(tx, &actor, "booking.fee_waived", ("booking", id), Some(person), None, Some(about)).await?;
    event(tx, &actor, "booking.fee_waived", ("booking", id), after, json!({ "person_id": person, "credit_note_id": credit_note_id })).await?;
    stops::here().await;
    let answer = Answer::new(StatusCode::OK, after, &WaivedFee { booking_id: id, credit_note_id })?;
    change.finish(&app, answer).await
}
