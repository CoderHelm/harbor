//! A payment at a club whose current system still bills. That system knows the debt, so it takes the money from what the
//! payer has on file there. Harbor asks once and keeps no copy: what is owed comes with the next update.

use harbor_core::acting::Act;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use super::command::{Command, New, open};
use super::{About, Link, Way, not_there, their_id, way};
use crate::billing::invoices::Payer;
use crate::billing::payments::NewPayment;
use crate::error::{Error, Result};
use crate::moves::owner;

/// How a payment of this payer is passed on, when it is.
pub async fn passed_on(tx: &mut PgConnection, payer: &Payer) -> Result<Option<Box<Link>>> {
    match way(tx, About { club: payer.club_id, area: "payments", person: payer.person_id, activity: None }).await {
        Ok(Way::There(link)) => Ok(Some(link)),
        Ok(Way::Here) | Err(Error::Told(_)) => Ok(None),
        Err(broken) => Err(broken),
    }
}

/// Refuses money in the hand for what the other system bills, before anything is said about what they owe here.
pub async fn in_hand(tx: &mut PgConnection, payer: &Payer, p: &NewPayment) -> Result<()> {
    let (may, open): (bool, bool) = sqlx::query_as("SELECT platform.may_take($1, $2, $3), platform.last_charge_open($1)")
        .bind(payer.id)
        .bind(p.amount_minor)
        .bind(p.invoice_id)
        .fetch_one(tx)
        .await?;
    if may { Ok(()) } else { Err(owner::taken_there(open)) }
}

/// Asks for the payment.
pub async fn ask(tx: &mut PgConnection, link: &Link, payer: &Payer, p: &NewPayment, actor: &Value) -> Result<Command> {
    let person = payer.person_id.ok_or_else(|| not_there("A company pays here. Take its payment in your current system."))?;
    if p.method_id.is_some() || p.invoice_id.is_some() || p.reference.is_some() || p.received_on.is_some() {
        return Err(not_there("Your current system charges what they usually pay with, for what they owe. Remove the other details."));
    }
    let theirs = their_id(tx, &link.source, "people", person).await?;
    let theirs = theirs.ok_or_else(|| not_there("Your current system does not know this person yet."))?;
    let new = New {
        about: About { club: link.club, area: "payments", person: Some(person), activity: None },
        key: format!("payment {}", payer.id),
        subject: Uuid::now_v7(),
        act: Act::Pay { person: theirs, amount_minor: p.amount_minor, currency: payer.currency.clone() },
        asked: serde_json::to_value(p)?,
        actor,
        payer: Some(person),
        member: None,
    };
    open(tx, link, new).await
}
