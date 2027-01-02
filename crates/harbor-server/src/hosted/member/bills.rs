//! Paying what a member owes with an invented card, and the card that is kept.
//!
//! The pretend provider of the demo answers here. No card number is asked for anywhere.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use chrono::{Datelike, Months, NaiveDate};
use harbor_core::money;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::App;
use crate::billing::invoices::{self, Payer};
use crate::billing::payments::{self, Began, Want};
use crate::billing::{ledger, places, settings};
use crate::change::{self, Answer, Begin, audit, event};
use crate::developer::door::Member;
use crate::error::{Error, Result};

/// The cards a visitor can choose from. All of them are invented.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Card {
    Visa,
    Mastercard,
}

impl Card {
    fn label(self) -> &'static str {
        match self {
            Self::Visa => "Visa ending 4242",
            Self::Mastercard => "Mastercard ending 4444",
        }
    }
    fn last_four(self) -> &'static str {
        &self.label()[self.label().len() - 4..]
    }
}

/// Makes this card the one the payer pays with. The payer is held.
pub async fn store(tx: &mut PgConnection, payer: &Payer, card: Card, today: NaiveDate, actor: &Value) -> Result<()> {
    sqlx::query("UPDATE billing.payment_method SET is_default = false, said_default = false, version = version + 1, updated_at = now() WHERE account_id = $1 AND (is_default OR said_default)")
        .bind(payer.id)
        .execute(&mut *tx)
        .await?;
    let token = format!("tok_demo_own_{}_{}", card.last_four(), payer.id.simple());
    let known: Option<Uuid> = sqlx::query_scalar(
        "UPDATE billing.payment_method SET is_default = true, ended_at = NULL, ended_on = NULL, version = version + 1, updated_at = now() WHERE account_id = $1 AND token_ref = $2 RETURNING id",
    )
    .bind(payer.id)
    .bind(&token)
    .fetch_optional(&mut *tx)
    .await?;
    let id = match known {
        Some(id) => id,
        None => {
            let id = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label, expires_on, is_default, last_four) VALUES ($1, $2, 'demo', $3, 'card', $4, $5, true, $6)",
            )
            .bind(id)
            .bind(payer.id)
            .bind(&token)
            .bind(card.label())
            .bind(last_of_month(today + Months::new(38)))
            .bind(card.last_four())
            .execute(&mut *tx)
            .await?;
            id
        }
    };
    payments::works_here(tx, id).await?;
    audit(tx, actor, "payment_method.added", ("account", payer.id), payer.person_id, None, Some(json!({ "label": card.label(), "with_id": id }))).await?;
    event(tx, actor, "payment_method.added", ("account", payer.id), 1, json!({ "payment_method_id": id })).await?;
    Ok(())
}

fn last_of_month(day: NaiveDate) -> NaiveDate {
    let first = day.with_day(1).unwrap_or(day);
    (first + Months::new(1)).pred_opt().unwrap_or(day)
}

/// The member's own account at a club, held until the change is done.
async fn own(tx: &mut PgConnection, me: &Member, club: Uuid) -> Result<Payer> {
    let account: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1 AND club_id = $2 ORDER BY created_at, id LIMIT 1")
        .bind(me.id)
        .bind(club)
        .fetch_optional(&mut *tx)
        .await?;
    invoices::hold(tx, account.ok_or_else(|| Error::not_found("account"))?).await
}

#[derive(Serialize, Deserialize)]
pub struct NewCard {
    club_id: Uuid,
    card: Card,
}

#[derive(Serialize)]
struct Kept {
    pays_with: String,
}

/// Pays with another card from now on.
pub async fn card(State(app): State<App>, me: Member, headers: HeaderMap, Json(body): Json<NewCard>) -> Result<Answer> {
    me.asks("billing")?;
    let mut change = match change::begin_for(&app, me.key(), &headers, &body, "POST /v1/demo/me/card").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let payer = own(tx, &me, body.club_id).await?;
    let club = settings::club(tx, payer.club_id).await?;
    store(tx, &payer, body.card, club.today, &me.actor()).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &Kept { pays_with: body.card.label().into() })?).await
}

#[derive(Serialize, Deserialize)]
pub struct Pay {
    club_id: Uuid,
    /// The bill it is for. Leave out for everything the member owes at the club.
    invoice_id: Option<Uuid>,
    /// The sum the member saw, which is all that is open. Nothing is taken when it is another one by now.
    amount_minor: i64,
    /// Leave out for the card that is on file.
    card: Option<Card>,
}

#[derive(Serialize)]
struct Paid {
    /// `paid`, or `on_its_way` while the answer is not there.
    state: &'static str,
    /// The payment that was asked for, so that the same request asked again hears what became of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    payment_id: Option<Uuid>,
}

/// What became of a payment. While no answer is there, `asked` stands.
async fn became(app: &App, id: Uuid, asked: Answer) -> Result<Answer> {
    let state: String = sqlx::query_scalar("SELECT state FROM billing.payment WHERE id = $1").bind(id).fetch_one(&app.pool).await?;
    match state.as_str() {
        "paid" => Answer::unversioned(StatusCode::OK, &Paid { state: "paid", payment_id: Some(id) }),
        "declined" | "missed" => Err(Error::conflict("The card was declined. Nothing was taken. Choose another card.")),
        _ => Ok(asked),
    }
}

/// The account that a bill of this member is on, held until the change is done.
async fn payer_of(tx: &mut PgConnection, me: &Member, club: Uuid, bill: Uuid) -> Result<Payer> {
    let account: Option<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE i.id = $1 AND i.kind = 'invoice' AND a.person_id = $2 AND i.club_id = $3",
    )
    .bind(bill)
    .bind(me.id)
    .bind(club)
    .fetch_optional(&mut *tx)
    .await?;
    invoices::hold(tx, account.ok_or_else(|| Error::not_found("bill"))?).await
}

const NOT_DECIDED: &str = "The club is still working out what you owe for this. Nothing was taken.";

/// What is open on the bill, or without one on all bills but those the club still decides about.
async fn open(tx: &mut PgConnection, payer: &Payer, bill: Option<Uuid>) -> Result<i64> {
    let Some(bill) = bill else { return Ok(ledger::owes(tx, payer.id).await? - places::undecided(tx, payer.id).await?) };
    Ok(sqlx::query_scalar("SELECT open_minor FROM billing.invoice_standing WHERE id = $1").bind(bill).fetch_one(tx).await?)
}

/// Pays one bill, or everything the member owes at one club.
pub async fn pay(State(app): State<App>, me: Member, headers: HeaderMap, Json(body): Json<Pay>) -> Result<Answer> {
    me.asks("billing")?;
    let mut change = match change::begin_for(&app, me.key(), &headers, &body, "POST /v1/demo/me/payments").await? {
        Begin::New(change) => change,
        // Kept before the provider answered, so it says on its way whatever came of it.
        Begin::Repeat(answer) => {
            return match answer.body["payment_id"].as_str().and_then(|id| id.parse().ok()) {
                Some(id) => became(&app, id, answer).await,
                None => Ok(answer),
            };
        }
    };
    let tx = &mut change.tx;
    let bill = body.invoice_id;
    let payer = match bill {
        Some(bill) => payer_of(tx, &me, body.club_id, bill).await?,
        None => own(tx, &me, body.club_id).await?,
    };
    if let Some(bill) = bill
        && places::is_undecided(tx, bill).await?
    {
        return Err(Error::conflict(NOT_DECIDED));
    }
    let club = settings::club(tx, payer.club_id).await?;
    let owes = open(tx, &payer, bill).await?;
    if owes <= 0 {
        if bill.is_none() && places::undecided(tx, payer.id).await? > 0 {
            return Err(Error::conflict(NOT_DECIDED));
        }
        return Err(Error::conflict(if bill.is_some() { "Nothing is open on this bill. Nothing was taken." } else { "Everything is paid already." }));
    }
    // Whoever presses twice pays once: what was paid is not owed any more, and while a charge is on its way no other begins.
    if owes != body.amount_minor {
        return Err(Error::conflict(format!(
            "{} {} {} now. Nothing was taken. Look at your bills again.",
            if bill.is_some() { "What is open on this bill is" } else { "You owe" },
            money::format(owes, &payer.currency),
            payer.currency
        )));
    }
    let actor = me.actor();
    if let Some(card) = body.card {
        store(tx, &payer, card, club.today, &actor).await?;
    }
    // Credit pays the oldest bills first, so it may have paid a part of this one, all of it or nothing.
    invoices::use_credit(tx, &club, &payer, &actor).await?;
    let owes = open(tx, &payer, bill).await?;
    if owes <= 0 {
        return change.finish(&app, Answer::unversioned(StatusCode::OK, &Paid { state: "paid", payment_id: None })?).await;
    }
    let want = Want { amount: owes, invoice: bill, run_item: None, cause: "staff", method: None, actor: &actor };
    let (id, ask) = match payments::begin_charge(tx, &payer, want).await? {
        Began::Asked(id, ask) => (id, ask),
        Began::No(payments::ON_ITS_WAY) => return Err(Error::conflict("A payment is on its way already. Nothing was taken now. Look again in a few minutes.")),
        Began::No(_) => return Err(Error::conflict("This card can't be charged. Nothing was taken. Choose another card.")),
    };
    let before = change.finish(&app, Answer::unversioned(StatusCode::OK, &Paid { state: "on_its_way", payment_id: Some(id) })?).await?;
    if let Err(e) = payments::send(&app, *ask).await {
        tracing::error!(%id, error = %e, "what became of a payment could not be written down yet");
        return Ok(before);
    }
    app.publish().await;
    became(&app, id, before).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_ends_with_its_month_and_four_digits() {
        assert_eq!([Card::Visa, Card::Mastercard].map(Card::last_four), ["4242", "4444"]);
        let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(last_of_month(day(2028, 2, 10)), day(2028, 2, 29));
        assert_eq!(last_of_month(day(2029, 12, 31)), day(2029, 12, 31));
    }
}
