//! Billing: invoices, the monthly run, payments, debts and matching, all on one ledger.

pub mod accounts;
pub mod agreements;
pub mod ahead;
pub mod by_itself;
pub mod check;
pub mod compare;
pub mod corrections;
pub mod debts;
pub mod demo;
pub(crate) mod desk;
pub mod elsewhere;
pub mod failures;
pub mod fees;
pub mod invoice_find;
pub mod invoices;
pub mod ledger;
pub mod matching;
pub mod missed;
pub mod news;
mod on_record;
pub mod overview;
pub mod owed;
pub mod pay_links;
pub mod payment_find;
pub mod payments;
pub mod places;
pub mod provider;
pub mod put_back;
pub mod refusals;
pub mod runs;
pub mod settings;
pub mod shared_payouts;
pub mod shares;
pub mod slips;
pub mod stops;
pub mod terminals;
mod tries;

use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::app::{App, Work};
use crate::error::Result;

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

/// How often a part of the regular work is tried before somebody is told, and how long it waits in between.
const WAITS: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];

/// Does one part of the regular work, and again when it fails. What still fails after that sets off an alarm. The line of
/// the alarm says only which part and which club. The reasons stand in the lines before it.
async fn part<F: Future<Output = Result<()>>>(app: &App, what: &'static str, club: Option<Uuid>, does: impl Fn() -> F) -> Option<&'static str> {
    let mut waits = WAITS.into_iter();
    loop {
        let Err(e) = Box::pin(does()).await else { return None };
        tracing::warn!(?club, what, error = %e, "part of the regular billing work failed");
        let Some(wait) = waits.next() else { break };
        if app.work != Work::Caller {
            tokio::time::sleep(wait).await;
        }
    }
    tracing::error!(alarm = "billing_work", ?club, what, "part of the regular billing work could not be done");
    Some(what)
}

/// The hour of a club's night in which every day of its memberships is looked at. A night that is missed is made up for by the next.
const AT_NIGHT: f64 = 3.0;

/// What is done once a night at each club. Gives back what could not be done.
pub async fn nightly(app: &App) -> Vec<&'static str> {
    let sql = "SELECT id FROM platform.club WHERE state <> 'closed' AND extract(hour FROM platform.local(now(), zone_moments, zone_offsets))::float8 = $1 ORDER BY id";
    let Ok(clubs) = sqlx::query_scalar::<_, Uuid>(sql).bind(AT_NIGHT).fetch_all(&app.pool).await else { return vec!["the list of clubs at night"] };
    let mut left = Vec::new();
    for club in clubs {
        left.extend(part(app, "days that are on no list", Some(club), || async { missed::look_at_every_day(app, club).await.map(drop) }).await);
    }
    left
}

/// The regular work: loose ends, debts, installments and payouts. One club's trouble does not hold up another's.
/// Gives back what could not be done.
pub async fn daily(app: &App) -> Vec<&'static str> {
    let mut left = Vec::new();
    // Before anything that could charge somebody. While nobody knows, nothing does.
    let unsure = part(app, "whether the database was put back", None, || async { put_back::look(app).await.map(drop) }).await;
    left.extend(unsure);
    left.extend(part(app, "clubs that nobody charges", None, || crate::moving_payments::nobody::daily(app)).await);
    left.extend(part(app, "failed payments that hold nothing back", None, || failures::compare(app)).await);
    // The version before this one may still have been at work while the database was changed.
    left.extend(part(app, "earlier payments that failed", None, || failures::read_earlier(&app.pool)).await);
    left.extend(part(app, "payment notices that wait", None, || payments::left_waiting(app)).await);
    left.extend(part(app, "news that never came", None, || news::look(app)).await);
    left.extend(part(app, "news about a payment that could not be read", None, || payments::left_unread(app)).await);
    if unsure.is_none() {
        left.extend(part(app, "billing that starts by itself", None, || by_itself::look(app)).await);
    }
    let sql = "SELECT id FROM platform.club WHERE state <> 'closed' ORDER BY id";
    let clubs: Vec<Uuid> = match sqlx::query_scalar(sql).fetch_all(&app.pool).await {
        Ok(clubs) => clubs,
        Err(_) => {
            left.extend(part(app, "the list of clubs", None, || async { Ok(sqlx::query(sql).execute(&app.pool).await.map(drop)?) }).await);
            Vec::new()
        }
    };
    for club in clubs {
        left.extend(part(app, "asking again about payments", Some(club), || payments::loose_ends(app, club, None)).await);
        left.extend(part(app, "months that no run billed", Some(club), || missed::look(app, club)).await);
        if unsure.is_none() {
            left.extend(part(app, "installments", Some(club), || debts::installments(app, club)).await);
            left.extend(part(app, "debts", Some(club), || debts::daily(app, club)).await);
        }
        left.extend(part(app, "payments that hang", Some(club), || failures::daily(app, club)).await);
        left.extend(part(app, "payouts", Some(club), || matching::ask_payouts(app, club)).await);
        left.extend(part(app, "payments that are not in the bank", Some(club), || overview::check_banked(app, club)).await);
    }
    left
}
