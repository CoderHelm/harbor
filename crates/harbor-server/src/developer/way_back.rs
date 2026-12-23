//! What the page to pay tells whoever opened it from the club's own site: where they came from,
//! what they buy and what came of it.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::waiting::{self, Waiting};
use crate::app::App;
use crate::auth;
use crate::billing::invoices::{self, Line, TaxLine};
use crate::billing::ledger;
use crate::error::Result;
use crate::moving_payments::links::LinkSecret;

/// Where a payer came from, and what the page is about.
#[derive(Default, Serialize, ToSchema)]
pub struct WayBack {
    /// The club that asks for the money. Null for a link that does not work.
    pub club: Option<String>,
    /// The page of the club's own site. Null for a link that staff sent, and for one that does not work.
    #[schema(example = "https://www.example.com/account")]
    pub url: Option<String>,
    /// The plan that is bought with the link. Null for a link to pay what is owed.
    pub buys: Option<String>,
    /// Whether that membership has begun. A payment that comes too late begins nothing, and the club looks at it.
    pub begun: bool,
    /// How far a purchase is that waits: `to_pay`, `on_its_way`, or `closing` while its page to pay is being closed.
    pub payment: Option<String>,
    /// Why nothing began, when the bank refused a payment that was on its way.
    #[schema(example = "There was not enough money in the account.")]
    pub refused: Option<String>,
    /// While the page to pay for it is being closed: when they can choose again on the site. Null until the provider has said that it is closed.
    pub choose_at: Option<DateTime<Utc>>,
    /// What they agreed to. Null for a link to pay what is owed.
    pub purchase: Option<Purchase>,
    /// The payment made with the link, once it has arrived.
    pub paid: Option<LinkPaid>,
}

/// A membership that is bought, exactly as it was shown to whoever agreed to it.
#[derive(Serialize, ToSchema)]
pub struct Purchase {
    pub lines: Vec<PurchaseLine>,
    pub taxes: Vec<PurchaseTax>,
    /// Whether the lines include the taxes already.
    pub tax_included: bool,
    /// What they had with the club already, and what is taken off.
    pub credit_minor: i64,
    pub due_minor: i64,
    pub currency: String,
    pub starts_on: NaiveDate,
    /// Whether they agreed that the club keeps the card they pay with and charges it from then on.
    pub keeps_card: bool,
    /// What a whole period costs after that, with tax.
    pub then_minor: i64,
    /// The first day of the next bill. Null for what is paid once.
    pub then_on: Option<NaiveDate>,
    /// `once`, `monthly` or `yearly`.
    pub billing_cadence: String,
    pub notice_days: i32,
    pub commitment_ends_on: Option<NaiveDate>,
    /// Who pays, when that is somebody else than who bought it: the first name and the first letter of the last.
    #[schema(example = "Ada M.")]
    pub payer: Option<String>,
    /// Why it can no longer be paid for. Then nothing is taken.
    pub changed: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct PurchaseLine {
    pub what: String,
    /// The days it is for. Null for what is owed once.
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub amount_minor: i64,
}

impl PurchaseLine {
    pub(super) fn of(l: &Line) -> Self {
        Self { what: l.description.clone(), from: l.period.map(|p| p.0), to: l.period.map(|p| p.1), amount_minor: l.amount_minor }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct PurchaseTax {
    pub name: String,
    pub amount_minor: i64,
}

impl PurchaseTax {
    /// One for each name, however many kinds of things are taxed by it.
    pub(super) fn of(taxes: &[TaxLine]) -> Vec<Self> {
        let mut out: Vec<Self> = Vec::new();
        for t in taxes.iter().filter(|t| t.tax_minor != 0) {
            match out.iter_mut().find(|o| o.name == t.name) {
                Some(o) => o.amount_minor += t.tax_minor,
                None => out.push(Self { name: t.name.clone(), amount_minor: t.tax_minor }),
            }
        }
        out
    }
}

/// A payment that has arrived.
#[derive(Serialize, FromRow, ToSchema)]
pub struct LinkPaid {
    pub amount_minor: i64,
    pub currency: String,
    /// The day by the clock of the club.
    pub on: NaiveDate,
    /// The card or account. Null when the provider did not say.
    #[schema(example = "Visa ending 4242")]
    pub with: Option<String>,
    /// The card that was kept with it and that the club charges next. Null when none was kept, and once another one is charged.
    #[schema(example = "Visa ending 4242")]
    pub kept: Option<String>,
    /// It arrived after the time to pay was over.
    pub late: bool,
    /// What the club has given back of it.
    pub given_back_minor: i64,
    /// Whether what is left of it is still their credit, when it began nothing.
    #[sqlx(default)]
    pub still_credit: bool,
}

#[derive(FromRow)]
struct Behind {
    id: Uuid,
    account_id: Uuid,
    payment_id: Option<Uuid>,
    club: String,
    url: Option<String>,
}

/// Read what the page behind a link to pay is about, and where to send the payer after it. Whoever has the link needs no sign in.
#[utoipa::path(post, path = "/v1/method-links/way-back", operation_id = "readWayBack", tag = "Moving payments", security(()), request_body = LinkSecret, responses((status = 200, body = WayBack)))]
pub async fn read(State(app): State<App>, Json(body): Json<LinkSecret>) -> Result<Json<WayBack>> {
    let mut db = app.pool.acquire().await?;
    let link: Option<Behind> = sqlx::query_as(
        "SELECT l.id, l.account_id, l.payment_id, c.name AS club, b.url FROM billing.method_link l JOIN billing.account a ON a.id = l.account_id
           JOIN platform.club c ON c.id = a.club_id LEFT JOIN members.way_back b ON b.link_id = l.id WHERE l.secret_hash = $1",
    )
    .bind(auth::hash(&body.secret))
    .fetch_optional(&mut *db)
    .await?;
    let Some(link) = link else { return Ok(Json(WayBack::default())) };
    let bought = waiting::of_link(&mut db, link.id).await?;
    let waits = bought.as_ref().filter(|w| w.state == "waiting");
    let stage = match waits {
        Some(w) => Some(waiting::stage_of(&mut db, w.id).await?),
        None => None,
    };
    let refused = match &bought {
        Some(w) => waiting::why_refused(&mut db, w.id).await?,
        None => None,
    };
    let payment = bought.as_ref().map_or(link.payment_id, |w| w.payment_id);
    let mut paid = match payment {
        Some(id) => paid(&mut db, id).await?,
        None => None,
    };
    if let Some(p) = &mut paid {
        p.still_credit = ledger::credit(&mut db, link.account_id).await? >= p.amount_minor - p.given_back_minor;
    }
    Ok(Json(WayBack {
        club: Some(link.club),
        url: link.url,
        buys: bought.as_ref().map(|w| w.plan.clone()),
        begun: bought.as_ref().is_some_and(|w| w.state == "begun"),
        payment: stage.as_ref().map(|s| s.payment.into()),
        refused: refused.map(Into::into),
        choose_at: stage.and_then(|s| s.choose_at),
        purchase: match &bought {
            Some(w) => Some(purchase(&mut db, w).await?),
            None => None,
        },
        paid,
    }))
}

async fn purchase(db: &mut PgConnection, w: &Waiting) -> Result<Purchase> {
    let (quote, first) = (waiting::quote(w)?, &w.agreed.first);
    let payer = invoices::payer(db, w.account_id).await?;
    let another: Option<String> = sqlx::query_scalar(
        "SELECT first_name || coalesce(' ' || nullif(left(last_name, 1), '') || '.', '') FROM people.person
         WHERE id = $1 AND id IS DISTINCT FROM (SELECT coalesce(merged_into, id) FROM people.person WHERE id::text = $2)",
    )
    .bind(payer.person_id)
    .bind(w.made_by["id"].as_str())
    .fetch_optional(&mut *db)
    .await?;
    let changed = if w.state == "waiting" { waiting::in_its_way(db, &payer, w).await? } else { None };
    Ok(Purchase {
        lines: first.lines.clone(),
        taxes: first.taxes.clone(),
        tax_included: first.tax_included(),
        credit_minor: first.total_minor - w.due_minor,
        due_minor: w.due_minor,
        currency: w.currency.clone(),
        starts_on: w.starts_on,
        keeps_card: w.agreed.keeps,
        then_minor: quote.then.amount_minor,
        then_on: first.next_on,
        billing_cadence: quote.billing_cadence,
        notice_days: quote.notice_days,
        commitment_ends_on: quote.commitment_ends_on,
        payer: another,
        changed: changed.map(Into::into),
    })
}

async fn paid(db: &mut PgConnection, payment: Uuid) -> Result<Option<LinkPaid>> {
    Ok(sqlx::query_as(
        "SELECT p.taken_minor AS amount_minor, p.currency::text AS currency, (p.settled_at AT TIME ZONE c.time_zone)::date AS \"on\", p.paid_with AS \"with\",
           (SELECT m.label FROM billing.payment_method m JOIN billing.agreement g ON g.method_id = m.id AND g.payment_id = p.id WHERE m.is_default AND m.finished IS NULL) AS kept,
           w.state IS DISTINCT FROM 'begun' AND (p.settled_at > p.created_at + interval '25 hours' OR coalesce(w.state = 'ended' AND (w.settled_at < p.settled_at
             OR w.starts_on < (p.settled_at AT TIME ZONE c.time_zone)::date AND w.starts_on > (w.created_at AT TIME ZONE c.time_zone)::date), false)) AS late,
           (SELECT coalesce(sum(r.amount_minor), 0) FROM billing.refund r WHERE r.payment_id = p.id AND r.state = 'done')::bigint AS given_back_minor
         FROM billing.payment p JOIN platform.club c ON c.id = p.club_id LEFT JOIN members.waiting_membership w ON w.payment_id = p.id
         WHERE p.id = $1 AND p.state = 'paid'",
    )
    .bind(payment)
    .fetch_optional(db)
    .await?)
}
