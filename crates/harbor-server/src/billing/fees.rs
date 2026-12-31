//! What a late cancel or a no show costs. The booking says that there is a fee, and the next bill of whoever pays for the
//! membership has it. The invoice line has a key made of the booking's id, and the database takes that key once.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::accounts::account_for;
use super::invoices::{self, Invoice, Line, New, hold, limit, reason};
use super::settings::{self, Club};
use super::{debts, stops};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::imports::{HALF_WRITTEN, half_written};

pub(super) const KEY: &str = "booking:";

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
    pub person_id: Uuid,
    person: String,
    what: String,
    on: NaiveDate,
    missed: bool,
    pub amount_minor: i64,
    /// The own payer of the membership they came with. Empty when no person pays for them.
    pub account_id: Option<Uuid>,
    pub membership_id: Option<Uuid>,
    pub club_id: Uuid,
    /// `not_billed` when the next bill has it, or why it never will by itself.
    reason: String,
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
    /// Also the ones that Harbor may not bill by itself.
    pub refused: bool,
}

/// The fees a run at this club would bill. Whoever pays a membership at another club gets them there.
pub(super) async fn open(db: &mut PgConnection, club: impl Into<Option<Uuid>>, which: Which<'_>) -> Result<Vec<Fee>> {
    let sql = format!(
        "SELECT b.id AS booking_id, b.person_id, p.first_name || ' ' || p.last_name AS person, coalesce(s.title, a.name) AS what, s.on_date AS on, b.state = 'no_show' AS missed,
           b.fee_minor AS amount_minor, pay.account_id, pay.membership_id, own.club_id,
           CASE WHEN own.may THEN 'not_billed' ELSE coalesce(platform.why_not_charged(own.club_id, own.person_id, own.at), 'before_harbor') END AS reason
         FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN bookings.activity a ON a.id = s.activity_id JOIN people.person p ON p.id = b.person_id
           JOIN platform.club c ON c.id = s.club_id
         LEFT JOIN LATERAL (SELECT o.id AS account_id, o.club_id, o.person_id, m.id AS membership_id
           FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN billing.account o ON o.id = m.account_id
           WHERE mp.person_id = b.person_id AND o.person_id IS NOT NULL AND o.currency = c.currency AND mp.starts_on <= s.on_date AND (mp.ends_on IS NULL OR mp.ends_on >= s.on_date)
             AND m.starts_on <= s.on_date AND (m.ends_on IS NULL OR m.ends_on >= s.on_date)
           ORDER BY o.club_id = s.club_id DESC, m.starts_on DESC, m.id LIMIT 1) pay ON true
         CROSS JOIN LATERAL (SELECT x.*, platform.may_charge_for(x.club_id, x.person_id, x.at) AS may
           FROM (SELECT coalesce(pay.club_id, s.club_id) AS club_id, coalesce(pay.person_id, b.person_id) AS person_id, coalesce(b.cancelled_at, s.ends_at) AS at) x) own
         WHERE b.penalty = 'fee' AND b.fee_minor > 0 AND ($1::uuid IS NULL OR own.club_id = $1) AND ($2::uuid[] IS NULL OR b.id = ANY($2))
           AND ($3::uuid IS NULL OR b.person_id IN (SELECT person_id FROM billing.account WHERE id = $3 UNION SELECT mp.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id WHERE m.account_id = $3))
           AND ($4::timestamptz IS NULL OR own.at <= $4)
           AND (own.may OR $5)
           AND NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = '{KEY}' || b.id)
         ORDER BY s.on_date, b.id {}",
        if which.hold { "FOR NO KEY UPDATE OF b SKIP LOCKED" } else { "" }
    );
    let mut found: Vec<Fee> =
        sqlx::query_as(fixed(sql)).bind(club.into()).bind(which.bookings).bind(which.account).bind(which.until).bind(which.refused).fetch_all(&mut *db).await?;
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

/// Keeps the people on these memberships and bookings from becoming one with somebody else until the end of the transaction.
/// Taken after the accounts, and before the memberships and the bookings, by everyone who takes more than one of them.
pub(super) async fn hold_people(tx: &mut PgConnection, memberships: &[Uuid], bookings: &[Uuid]) -> Result<()> {
    let sql = "SELECT 1 FROM people.person WHERE id IN (SELECT person_id FROM memberships.membership_person WHERE membership_id = ANY($1)
                 UNION SELECT person_id FROM bookings.booking WHERE id = ANY($2)) ORDER BY id FOR KEY SHARE";
    sqlx::query(sql).bind(memberships).bind(bookings).execute(tx).await?;
    Ok(())
}

/// The account that has the fee for a booking on a bill, or would get it. None when nobody has an account for it yet.
async fn pays(db: &mut PgConnection, booking: Uuid) -> Result<Option<Uuid>> {
    let sql = "SELECT i.account_id FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.once_key = $1";
    let billed: Option<Uuid> = sqlx::query_scalar(sql).bind(key(booking)).fetch_optional(&mut *db).await?;
    if billed.is_some() {
        return Ok(billed);
    }
    let Some(fee) = open(db, None::<Uuid>, Which { bookings: Some(&[booking]), refused: true, ..Which::default() }).await?.pop() else { return Ok(None) };
    if fee.account_id.is_some() {
        return Ok(fee.account_id);
    }
    let sql =
        "SELECT a.id FROM billing.account a JOIN platform.club c ON c.id = a.club_id WHERE a.person_id = $1 AND a.club_id = $2 AND a.currency = c.currency";
    Ok(sqlx::query_scalar(sql).bind(fee.person_id).bind(fee.club_id).fetch_optional(db).await?)
}

/// Holds whoever pays the fee, then who booked, and then the booking. Two people may have been made one while it waited, so
/// it looks again, and lets go of what it held when somebody else pays now.
async fn hold_all(tx: &mut PgConnection, booking: Uuid) -> Result<()> {
    for _ in 0..3 {
        let account = pays(tx, booking).await?;
        let mut held = tx.begin().await?;
        if let Some(a) = account {
            hold(&mut held, a).await?;
        }
        hold_people(&mut held, &[], &[booking]).await?;
        sqlx::query("SELECT 1 FROM bookings.booking WHERE id = $1 FOR UPDATE").bind(booking).execute(&mut *held).await?;
        if pays(&mut held, booking).await? == account {
            return Ok(held.commit().await?);
        }
        held.rollback().await?;
    }
    Err(Error::conflict("Someone else is changing this right now. Try again."))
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
    /// - `not_billed`: the next bill has it.
    /// - `before_harbor`: from before Harbor began to charge this payer.
    /// - `went_back`: another system charges the payer again since.
    /// - `theirs`: another system runs and charges this payer.
    /// - `credit_waits`: an import could not bring credit of this payer, and nobody has decided about it.
    /// - `give_back`: it was billed, and the booking has no fee any more.
    ///
    /// Harbor never bills those in the middle by itself. Somebody bills them once, or lets them go.
    pub reason: String,
    /// Why one that is to be given back has to wait, and what settles it: what was paid for the bill is disputed or on its way back.
    pub waits: Option<String>,
}

/// Fees at a club, or of one payer, that are on no bill yet, and billed ones that are not owed any more.
pub(super) async fn to_do(db: &mut PgConnection, club: Uuid, which: Which<'_>) -> Result<Vec<BookingFee>> {
    #[derive(FromRow)]
    struct Back {
        #[sqlx(flatten)]
        fee: BookingFee,
        invoice_id: Uuid,
        currency: String,
    }
    let account = which.account;
    let back: Vec<Back> = sqlx::query_as(
        "SELECT b.id AS booking_id, b.person_id, p.first_name || ' ' || p.last_name AS person, coalesce(s.title, a.name) AS what, s.on_date AS on, l.description = 'No show fee' AS missed,
           l.net_minor + l.tax_minor AS amount_minor, 'give_back' AS reason, NULL::text AS waits, i.id AS invoice_id, i.currency::text AS currency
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
    let bills: Vec<Uuid> = back.iter().map(|b| b.invoice_id).collect();
    let behind = if bills.is_empty() { HashMap::new() } else { invoices::behind(db, &bills).await? };
    let mut out: Vec<BookingFee> = back
        .into_iter()
        .map(|b| BookingFee { waits: behind.get(&b.invoice_id).and_then(|x| x.why_not_yet(b.fee.amount_minor, &b.currency)), ..b.fee })
        .collect();
    out.extend(open(db, club, Which { refused: true, ..which }).await?.into_iter().map(|f| BookingFee {
        booking_id: f.booking_id,
        person_id: f.person_id,
        person: f.person,
        what: f.what,
        on: f.on,
        missed: f.missed,
        amount_minor: f.amount_minor,
        reason: f.reason,
        waits: None,
    }));
    Ok(out)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct BillFee {
    /// Yes, the other system has not charged this fee and will not.
    pub not_charged_elsewhere: bool,
}

/// Bill a fee that Harbor does not bill by itself, because another system charged the payer at the time or does now. It is billed once. Only a person can.
#[utoipa::path(post, path = "/v1/bookings/{id}/bill-fee", operation_id = "billBookingFee", tag = "Billing", params(("id" = Uuid, Path)), request_body = BillFee,
    responses((status = 201, body = Invoice), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn bill(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<BillFee>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    if !body.not_charged_elsewhere {
        return Err(Error::invalid("not_charged_elsewhere", "First make sure the other system did not charge it."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/bookings/{id}/bill-fee"));
    let tx = &mut change.tx;
    hold_all(tx, id).await?;
    let row: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT s.club_id, b.person_id FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.id = $1")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (club, person) = row.ok_or_else(|| Error::not_found("booking"))?;
    caller.need_of("billing.write", club, "booking")?;
    let fee = open(tx, None::<Uuid>, Which { bookings: Some(&[id]), refused: true, ..Which::default() }).await?.pop();
    let fee = fee.ok_or_else(|| Error::conflict("There is no fee on this booking, or it is already on a bill."))?;
    if fee.reason == "not_billed" {
        return Err(Error::conflict("This fee is added to the next bill automatically."));
    }
    // The membership that pays for this person may still be on its way.
    if half_written(tx, fee.club_id).await? {
        return Err(Error::conflict(HALF_WRITTEN));
    }
    let club = settings::to_bill(tx, fee.club_id).await?;
    let (line, why) = (fee.line(&club), fee.reason.clone());
    let (account, _) = with_payers(tx, &club, vec![fee]).await?.remove(0);
    let payer = hold(tx, account).await?;
    let actor = caller.actor();
    let made =
        invoices::issue(tx, &club, &payer, New { lines: vec![line], due_on: None, period: None, run_id: None, taxed_on: club.today, actor: &actor }).await?;
    audit(tx, &actor, "booking.fee_billed", ("booking", id), Some(person), None, Some(json!({ "invoice_id": made.id, "was": why }))).await?;
    let invoice = invoices::one(tx, made.id).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &invoice)?;
    change.finish(&app, answer).await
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
    /// Why a fee that was billed is not off the bill yet, and what settles it. It stays listed under `booking_fees` of the payer's
    /// account and of the check after a run, until somebody gives it back.
    pub waits: Option<String>,
}

/// Let the fee for a late cancel or a no show go. One that is on a bill is taken off with a credit note, which needs `billing.write`. While the payment for that bill is disputed or on its way back, the fee is let go and `waits` says when it can come off the bill. Only a person can.
#[utoipa::path(post, path = "/v1/bookings/{id}/waive-fee", operation_id = "waiveBookingFee", tag = "Billing", params(("id" = Uuid, Path)), request_body = WaiveFee,
    responses((status = 200, body = WaivedFee), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn waive(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<WaiveFee>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["bookings.write"])?;
    let Json(body) = body?;
    let why = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/bookings/{id}/waive-fee"));
    let tx = &mut change.tx;
    hold_all(tx, id).await?;
    let row: Option<(Uuid, Uuid, bool)> = sqlx::query_as(
        "SELECT s.club_id, b.person_id, b.penalty IS NOT DISTINCT FROM 'fee' FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (club, person, has_fee) = row.ok_or_else(|| Error::not_found("booking"))?;
    caller.need_of("bookings.write", club, "booking")?;
    let billed: Option<(Uuid, Uuid, i64, bool)> = sqlx::query_as(
        "SELECT i.id, i.account_id, l.net_minor + l.tax_minor, EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = $2)
         FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.once_key = $1",
    )
    .bind(key(id))
    .bind(format!("booking-back:{id}"))
    .fetch_optional(&mut **tx)
    .await?;
    let actor = caller.actor();
    let mut waits = None;
    let credit_note_id = match billed {
        Some((.., true)) => return Err(Error::conflict("This fee was already credited back.")),
        Some((invoice, account, amount, false)) => {
            let payer = hold(tx, account).await?;
            caller.need_at("billing.write", payer.club_id)?;
            caller.just_proved()?;
            let club = settings::club(tx, payer.club_id).await?;
            limit(&caller, &club, amount)?;
            waits = invoices::behind(tx, &[invoice]).await?.remove(&invoice).and_then(|b| b.why_not_yet(amount, &payer.currency));
            match &waits {
                // It was let go before, so there is nothing new to say.
                Some(why) if !has_fee => return Err(Error::conflict(why.clone())),
                Some(_) => None,
                None => {
                    let note = invoices::fee_back(tx, &club, &payer, invoice, id, why, &actor).await?;
                    debts::look(tx, &club, payer.id).await?;
                    Some(note)
                }
            }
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
    let about = json!({ "reason": why, "credit_note_id": credit_note_id, "waits": waits });
    audit(tx, &actor, "booking.fee_waived", ("booking", id), Some(person), None, Some(about)).await?;
    event(tx, &actor, "booking.fee_waived", ("booking", id), after, json!({ "person_id": person, "credit_note_id": credit_note_id })).await?;
    stops::here().await;
    let answer = Answer::new(StatusCode::OK, after, &WaivedFee { booking_id: id, credit_note_id, waits })?;
    change.finish(&app, answer).await
}
