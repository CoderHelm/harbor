//! Billing: invoices, the monthly run, payments, debts and matching, all on one ledger.

/// Begins a change, or gives back the answer a repeat already got.
macro_rules! begin {
    ($app:expr, $caller:expr, $headers:expr, $body:expr, $route:expr) => {
        match crate::change::begin(&$app, &$caller, &$headers, &$body, $route).await? {
            crate::change::Begin::New(change) => change,
            crate::change::Begin::Repeat(answer) => return Ok(answer),
        }
    };
}

pub mod accounts;
pub mod check;
pub mod compare;
pub mod debts;
pub mod demo;
pub mod invoices;
pub mod ledger;
pub mod matching;
pub mod overview;
pub mod owed;
pub mod payments;
pub mod provider;
pub mod runs;
pub mod settings;
pub mod stops;
pub mod terminals;

use serde_json::{Value, json};

use crate::app::App;

/// Who did it when nobody pressed a button.
pub fn harbor() -> Value {
    json!({ "kind": "harbor", "name": "Harbor" })
}

/// What is done every day: loose ends, debts, installments and payouts. One club's trouble does not hold up another's.
pub async fn daily(app: &App) {
    let clubs: Vec<uuid::Uuid> = match sqlx::query_scalar("SELECT id FROM platform.club WHERE state <> 'closed' ORDER BY id").fetch_all(&app.pool).await {
        Ok(clubs) => clubs,
        Err(e) => return tracing::error!(error = %e, "the daily billing work could not start"),
    };
    for club in clubs {
        for (what, done) in [
            ("asking again about payments", payments::loose_ends(app, club, None).await),
            ("installments", debts::installments(app, club).await),
            ("debts", debts::daily(app, club).await),
            ("payouts", matching::ask_payouts(app, club).await),
        ] {
            if let Err(e) = done {
                tracing::error!(%club, what, error = %e, "part of the daily billing work failed");
            }
        }
    }
}
