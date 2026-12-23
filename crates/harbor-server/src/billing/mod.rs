//! Billing: invoices, the monthly run, payments, debts and matching, all on one ledger.

pub mod accounts;
pub mod agreements;
pub mod ahead;
pub mod check;
pub mod compare;
pub mod corrections;
pub mod debts;
pub mod demo;
pub mod elsewhere;
pub mod failures;
pub mod fees;
pub mod invoices;
pub mod ledger;
pub mod matching;
pub mod overview;
pub mod owed;
pub mod pay_links;
pub mod payments;
pub mod provider;
pub mod put_back;
pub mod runs;
pub mod settings;
pub mod shares;
pub mod stops;
pub mod terminals;
mod tries;

use serde_json::{Value, json};

use crate::app::App;

/// Who did it when nobody pressed a button.
pub fn harbor() -> Value {
    json!({ "kind": "harbor", "name": "Harbor" })
}

/// Who did it when the payment provider reported it.
pub(crate) async fn provider_said(db: &mut sqlx::PgConnection, provider_account: Option<uuid::Uuid>) -> crate::error::Result<Value> {
    let id: Option<String> =
        sqlx::query_scalar("SELECT provider FROM billing.provider_account WHERE id = $1").bind(provider_account).fetch_optional(db).await?;
    Ok(id.map_or_else(harbor, |id| json!({ "kind": "provider", "name": provider::name(&id) })))
}

/// What is done every day: loose ends, debts, installments and payouts. One club's trouble does not hold up another's.
pub async fn daily(app: &App) {
    if let Err(e) = put_back::look(app).await {
        tracing::error!(error = %e, "could not see whether this database is the one that asked for the last payment");
    }
    let clubs: Vec<uuid::Uuid> = match sqlx::query_scalar("SELECT id FROM platform.club WHERE state <> 'closed' ORDER BY id").fetch_all(&app.pool).await {
        Ok(clubs) => clubs,
        Err(e) => return tracing::error!(error = %e, "the daily billing work could not start"),
    };
    if let Err(e) = crate::moving_payments::nobody::daily(app).await {
        tracing::error!(error = %e, "could not look for clubs that nobody charges");
    }
    // The version before this one may still have been at work while the database was changed.
    if let Err(e) = failures::read_earlier(&app.pool).await {
        tracing::error!(error = %e, "the earlier payments that failed could not be read");
    }
    if let Err(e) = payments::left_waiting(app).await {
        tracing::error!(error = %e, "the payment notices that wait could not be read");
    }
    for club in clubs {
        for (what, done) in [
            ("asking again about payments", payments::loose_ends(app, club, None).await),
            ("installments", debts::installments(app, club).await),
            ("debts", debts::daily(app, club).await),
            ("payments that hang", failures::daily(app, club).await),
            ("payouts", matching::ask_payouts(app, club).await),
        ] {
            if let Err(e) = done {
                tracing::error!(%club, what, error = %e, "part of the daily billing work failed");
            }
        }
    }
}
