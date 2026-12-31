//! Who owes, and what is done about it. The steps are the club's own list.

use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, NaiveDate, Utc};
use harbor_core::paying::Cause;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::failures;
use super::invoices::{Payer, hold, put, reason, use_credit};
use super::ledger::{self, OWING, PAYER, Post, post};
use super::payments::{self, Began, NOT_SAVED, ON_ITS_WAY, PAID_THERE, TRIED_TODAY, Want, begin_charge, may_charge, none_just_taken, send, send_saved};
use super::refusals::REFUSED;
use super::said_paid::{self, SAID_PAID};
use super::settings::{self, Club};
use super::{harbor, stops};
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};

pub(super) async fn overdue(db: &mut PgConnection, account: Uuid, before: NaiveDate) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT billing.overdue($1, $2)").bind(account).bind(before).fetch_one(db).await?)
}

/// The days a club waits after a bill was due, when it has not said otherwise. The same as in its settings.
const GRACE: i32 = 3;

/// What a payer should have paid by yesterday and has not.
#[derive(FromRow)]
pub struct Overdue {
    pub account_id: Uuid,
    pub minor: i64,
    /// The part of it for which the days of grace are over too. Nothing while it is not the payer who has to do something: the
    /// provider refuses the club, or a person has to look at a refusal first.
    pub late_minor: i64,
    /// The day the oldest of it was due. What has no bill was due on the day it was put on the account.
    pub since: Option<NaiveDate>,
}

/// Which of these payers of a club have something overdue. A payment on its way counts as paid, for the oldest first, and nothing
/// is overdue while a later day is agreed, as with the steps. Whoever still pays in another system is left out, because it may be
/// paid there.
pub async fn overdue_of(db: &mut PgConnection, club: Uuid, accounts: &[Uuid], today: NaiveDate) -> Result<Vec<Overdue>> {
    if accounts.is_empty() {
        return Ok(Vec::new());
    }
    let grace: Option<i32> = sqlx::query_scalar("SELECT grace_days FROM billing.club_settings WHERE club_id = $1").bind(club).fetch_optional(&mut *db).await?;
    Ok(sqlx::query_as(
        "SELECT a.id AS account_id, v.minor, CASE WHEN billing.is_refused(a.id) OR billing.is_unclear(a.id) THEN 0 ELSE greatest(0, billing.overdue(a.id, billing.late_since(a.id, $2, $3)) - w.minor) END AS late_minor, (SELECT min(x.due_on) FROM (
             SELECT coalesce(t.due_on, i.due_on) AS due_on FROM billing.invoice_standing i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id
             LEFT JOIN LATERAL (SELECT n.due_on FROM (SELECT due_on, sum(amount_minor) OVER (ORDER BY position) AS through FROM billing.installment WHERE plan_id = p.id) n
               WHERE n.through > p.total_minor - i.open_minor ORDER BY n.through LIMIT 1) t ON true
             WHERE i.account_id = a.id AND i.open_minor > 0 AND billing.late(i.id, $2) > 0
             UNION ALL SELECT due_on FROM billing.old_invoice WHERE account_id = a.id AND open_minor > 0 AND due_on < $2
             UNION ALL SELECT p.day FROM billing.without_bill(a.id) w, billing.put_on(a.id, w) p WHERE w > 0 AND p.day < $2) x) AS since
         FROM billing.account a
         CROSS JOIN LATERAL (SELECT coalesce(sum(amount_minor), 0)::bigint AS minor FROM billing.payment WHERE account_id = a.id AND state IN ('sent', 'unknown', 'pending')) w
         CROSS JOIN LATERAL (SELECT billing.overdue(a.id, $2) - w.minor AS minor) v
         WHERE a.id = ANY($1) AND v.minor > 0 AND platform.may_charge(a.club_id, a.person_id)
           AND NOT EXISTS (SELECT 1 FROM billing.debt_case d WHERE d.account_id = a.id AND d.state = 'open' AND d.promised_on >= $2)",
    )
    .bind(accounts)
    .bind(today)
    .bind(grace.unwrap_or(GRACE).max(0))
    .fetch_all(db)
    .await?)
}

/// Opens or closes a payer's debt after something changed. The payer must be held.
pub async fn look(tx: &mut PgConnection, club: &Club, account: Uuid) -> Result<()> {
    let due = overdue(tx, account, club.today + Days::new(1)).await?;
    let case: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing.debt_case WHERE account_id = $1 AND state = 'open' FOR UPDATE")
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?;
    if due == 0 {
        if let Some(case) = case {
            close(tx, account, case, "settled").await?;
        }
        return Ok(());
    }
    if case.is_some() {
        return Ok(());
    }
    // A payment that was turned down is a debt at once. Anything else gets the days of grace.
    let (last, collect): (Option<String>, String) = sqlx::query_as(
        "SELECT (SELECT p.state FROM billing.payment p WHERE p.account_id = a.id AND p.cause <> 'history' AND NOT EXISTS (SELECT 1 FROM billing.untried WHERE payment_id = p.id) ORDER BY p.id DESC LIMIT 1), collect FROM billing.account a WHERE id = $1",
    )
    .bind(account)
    .fetch_one(&mut *tx)
    .await?;
    let turned_down = collect == "charge" && matches!(last.as_deref(), Some("declined" | "missed"));
    let grace: NaiveDate =
        sqlx::query_scalar("SELECT billing.late_since($1, $2, $3)").bind(account).bind(club.today).bind(club.settings.grace_days).fetch_one(&mut *tx).await?;
    if turned_down || overdue(tx, account, grace).await? > 0 {
        open(tx, club, account).await?;
    }
    Ok(())
}

/// Nobody is reminded or asked again for a membership while an import is half written. The next day looks again.
async fn import_open(db: &mut PgConnection, club: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT platform.import_open($1)").bind(club).fetch_one(db).await?)
}

/// Opens a debt now, unless there is one.
pub async fn open(tx: &mut PgConnection, club: &Club, account: Uuid) -> Result<()> {
    let unclear: bool = sqlx::query_scalar("SELECT billing.is_unclear($1)").bind(account).fetch_one(&mut *tx).await?;
    if unclear || !may_charge(tx, account).await? || import_open(tx, club.id).await? {
        return Ok(());
    }
    let id = Uuid::now_v7();
    let made = sqlx::query("INSERT INTO billing.debt_case (id, club_id, account_id, opened_on) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(club.id)
        .bind(account)
        .bind(club.today)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if made > 0 {
        event(tx, &harbor(), "debt.opened", ("account", account), 1, json!({ "debt_id": id })).await?;
    }
    Ok(())
}

async fn close(tx: &mut PgConnection, account: Uuid, case: Uuid, state: &str) -> Result<()> {
    sqlx::query("UPDATE billing.debt_case SET state = $2, promised_on = NULL, promised_minor = NULL, closed_at = now(), version = version + 1, updated_at = now() WHERE id = $1")
        .bind(case)
        .bind(state)
        .execute(&mut *tx)
        .await?;
    let lifted = sqlx::query("UPDATE billing.account SET blocked_since = NULL, version = version + 1 WHERE id = $1 AND blocked_since IS NOT NULL")
        .bind(account)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let actor = harbor();
    event(tx, &actor, &format!("debt.{state}"), ("account", account), 2, json!({ "debt_id": case })).await?;
    if lifted > 0 {
        event(tx, &actor, "account.unblocked", ("account", account), 2, json!({})).await?;
    }
    Ok(())
}

/// Opens new debts and takes the steps that are due. Each step is taken once for a debt.
pub async fn daily(app: &App, club: Uuid) -> Result<()> {
    let c = settings::to_bill(&mut *app.pool.acquire().await?, club).await?;
    let mut went = super::runs::held_back(app, &c).await;
    // Not while a run is still working on them, or the provider refuses the club.
    let late: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM billing.account a WHERE a.club_id = $1 AND NOT platform.import_open($1) AND platform.may_charge(a.club_id, a.person_id) AND NOT EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = a.id AND state = 'open')
           AND (EXISTS (SELECT 1 FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable' GROUP BY account_id HAVING sum(amount_minor) > 0))
           AND NOT EXISTS (SELECT 1 FROM billing.payment WHERE account_id = a.id AND state IN ('sent', 'unknown', 'pending'))
           AND NOT EXISTS (SELECT 1 FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE i.account_id = a.id AND r.state IN ('running', 'paused') AND i.state IN ('new', 'invoiced', 'charging'))
           AND NOT billing.is_refused(a.id) AND NOT billing.is_unclear(a.id) AND billing.overdue(a.id, billing.late_since(a.id, $2, $3)) > 0 ORDER BY a.id",
    )
    .bind(club)
    .bind(c.today)
    .bind(c.settings.grace_days)
    .fetch_all(&app.pool)
    .await?;
    for account in late {
        let mut tx = app.pool.begin().await?;
        let payer = hold(&mut tx, account).await?;
        let used = use_credit(&mut tx, &c, &payer, &harbor()).await?;
        look(&mut tx, &c, account).await?;
        if used > 0 && !payments::may_settle(app, &mut tx, account).await? {
            continue;
        }
        tx.commit().await?;
    }
    let cases: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT d.id, d.account_id FROM billing.debt_case d JOIN billing.account a ON a.id = d.account_id
         WHERE d.club_id = $1 AND d.state = 'open' AND NOT platform.import_open($1) AND platform.may_charge(a.club_id, a.person_id)
           AND NOT billing.is_refused(a.id) ORDER BY d.id",
    )
    .bind(club)
    .fetch_all(&app.pool)
    .await?;
    for (case, account) in cases {
        if let Err(e) = Box::pin(steps(app, &c, case, account)).await {
            tracing::error!(%case, error = %e, "the steps of a debt could not be taken");
            went = Err(e);
        }
    }
    went.and(compare(app, club).await)
}

async fn steps(app: &App, club: &Club, case: Uuid, account: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let payer = hold(&mut tx, account).await?;
    let used = use_credit(&mut tx, club, &payer, &harbor()).await?;
    look(&mut tx, club, account).await?;
    if used > 0 && !payments::may_settle(app, &mut tx, account).await? {
        return Ok(());
    }
    let row: Option<(NaiveDate, Option<NaiveDate>)> =
        sqlx::query_as("SELECT opened_on, promised_on FROM billing.debt_case WHERE id = $1 AND state = 'open' FOR UPDATE")
            .bind(case)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((opened_on, promised_on)) = row else {
        tx.commit().await?;
        return Ok(());
    };
    let actor = harbor();
    match promised_on {
        // They said they would pay, so nothing happens until that day has passed.
        Some(day) if day >= club.today => {
            tx.commit().await?;
            return Ok(());
        }
        Some(_) => {
            sqlx::query("UPDATE billing.debt_case SET promised_on = NULL, promised_minor = NULL, promises_broken = promises_broken + 1, version = version + 1, updated_at = now() WHERE id = $1")
                .bind(case)
                .execute(&mut *tx)
                .await?;
            event(&mut tx, &actor, "debt.promise_broken", ("account", account), 1, json!({ "debt_id": case })).await?;
        }
        None => {}
    }
    let days = (club.today - opened_on).num_days() as i32;
    let mut due: Vec<(Option<Uuid>, String, Option<String>)> = sqlx::query_as(
        "SELECT s.id, s.action, s.message FROM billing.debt_case d CROSS JOIN LATERAL billing.steps_left(d) s WHERE d.id = $1 AND s.after_days <= $2 ORDER BY s.after_days, s.place, s.id",
    )
    .bind(case)
    .bind(days)
    .fetch_all(&mut *tx)
    .await?;
    // Whoever may be paying, or is about to be charged by a run, is not told, listed or kept out.
    let being_charged: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.payment WHERE account_id = $1 AND state IN ('sent', 'unknown', 'pending'))
           OR EXISTS (SELECT 1 FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE i.account_id = $1 AND r.state = 'running' AND i.state IN ('new', 'invoiced'))",
    )
    .bind(account)
    .fetch_one(&mut *tx)
    .await?;
    if being_charged {
        tx.commit().await?;
        return Ok(());
    }
    let allowed: bool = sqlx::query_scalar("SELECT billing.try_allowed($1)").bind(account).fetch_one(&mut *tx).await?;
    if allowed && !due.iter().any(|(_, action, _)| action == "retry") {
        due.insert(0, (None, "retry".into(), None));
    }
    let mut ask = None;
    for (step, action, message) in &due {
        let mut payment = None;
        match action.as_str() {
            "retry" if ask.is_none() && payer.collect == "charge" => {
                let amount = overdue(&mut tx, account, club.today + Days::new(1)).await?;
                if amount > 0 {
                    let want = Want { amount, invoice: None, run_item: None, cause: "retry", method: None, actor: &actor };
                    match begin_charge(&mut tx, &payer, want).await? {
                        Began::Asked(id, asked) => {
                            payment = Some(id);
                            ask = Some(*asked);
                        }
                        // Nothing was tried, so this step and all that follow it stay due.
                        Began::No(ON_ITS_WAY | TRIED_TODAY | PAID_THERE | SAID_PAID | NOT_SAVED | REFUSED) => break,
                        // Due again once somebody has looked, or there is a way to pay. The other steps go on.
                        Began::No(_) => continue,
                    }
                }
            }
            // After days without this work, several tries can be due. They count as the one that is made.
            "retry" => {}
            // What follows a try waits for its answer.
            _ if ask.is_some() => continue,
            "block" => {
                sqlx::query("UPDATE billing.account SET blocked_since = coalesce(blocked_since, $2), version = version + 1 WHERE id = $1")
                    .bind(account)
                    .bind(club.today)
                    .execute(&mut *tx)
                    .await?;
                audit(&mut tx, &actor, "account.blocked", ("account", account), payer.person_id, None, None).await?;
                event(&mut tx, &actor, "account.blocked", ("account", account), 1, json!({ "debt_id": case })).await?;
            }
            "message" => {
                // Whoever writes the message says what happened, which is not the same for a dispute and an empty account.
                let cause: Option<String> = sqlx::query_scalar("SELECT (billing.last_failure($1, created_at)).cause FROM billing.debt_case WHERE id = $2")
                    .bind(account)
                    .bind(case)
                    .fetch_one(&mut *tx)
                    .await?;
                event(&mut tx, &actor, "debt.message_due", ("account", account), 1, json!({ "debt_id": case, "message": message, "cause": cause })).await?;
            }
            "person" => event(&mut tx, &actor, "debt.needs_a_person", ("account", account), 1, json!({ "debt_id": case })).await?,
            _ => {}
        }
        let Some(step) = step else { continue };
        sqlx::query("INSERT INTO billing.debt_step_done (case_id, step_id, payment_id, done_on) VALUES ($1, $2, $3, $4)")
            .bind(case)
            .bind(step)
            .bind(payment)
            .bind(club.today)
            .execute(&mut *tx)
            .await?;
        stops::here().await;
    }
    tx.commit().await?;
    if let Some(ask) = ask {
        send(app, ask).await?;
    }
    Ok(())
}

/// Charges the parts of installment plans that are due. A debt that is open already has its own steps.
pub async fn installments(app: &App, club: Uuid) -> Result<()> {
    let c = settings::to_bill(&mut *app.pool.acquire().await?, club).await?;
    let tomorrow = c.today + Days::new(1);
    let due: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT i.account_id, i.id FROM billing.installment_plan p JOIN billing.invoice i ON i.id = p.invoice_id JOIN billing.account a ON a.id = i.account_id
         WHERE i.club_id = $1 AND a.collect = 'charge' AND NOT platform.import_open($1) AND platform.may_charge(a.club_id, a.person_id) AND billing.late(i.id, $2) > 0 AND NOT EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = a.id AND state = 'open') ORDER BY i.id",
    )
    .bind(club)
    .bind(tomorrow)
    .fetch_all(&app.pool)
    .await?;
    for (account, invoice) in due {
        let mut tx = app.pool.begin().await?;
        let payer = hold(&mut tx, account).await?;
        let actor = harbor();
        if use_credit(&mut tx, &c, &payer, &actor).await? > 0 && !payments::may_settle(app, &mut tx, account).await? {
            continue;
        }
        let amount: i64 = sqlx::query_scalar("SELECT billing.late($1, $2)").bind(invoice).bind(tomorrow).fetch_one(&mut *tx).await?;
        let want = Want { amount, invoice: Some(invoice), run_item: None, cause: "installment", method: None, actor: &actor };
        let began = if amount > 0 && payer.collect == "charge" { begin_charge(&mut tx, &payer, want).await? } else { Began::No("") };
        tx.commit().await?;
        if let Began::Asked(_, ask) = began {
            send(app, *ask).await?;
        }
    }
    Ok(())
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DebtFind {
    pub club_id: Option<Uuid>,
    /// `first` for what needs somebody soonest, `amount`, `oldest` or `name`.
    pub sort: Option<String>,
    /// `person`, `promised`, `no_method`, `declined`, `blocked` or `write_off`.
    pub filter: Option<String>,
    pub search: Option<String>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Debt {
    /// The debt, once Harbor collects it. Empty while it does not, and `waits` says why.
    pub id: Option<Uuid>,
    pub club_id: Uuid,
    pub club: String,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    /// All that is not paid, with what is not due yet.
    pub open_minor: i64,
    /// What should have been paid by now.
    pub due_minor: i64,
    pub currency: String,
    /// The club sends invoices, and does not charge a card or a bank account.
    pub by_invoice: bool,
    pub opened_on: Option<NaiveDate>,
    pub days: Option<i32>,
    pub promised_on: Option<NaiveDate>,
    pub promised_minor: Option<i64>,
    pub promise_note: Option<String>,
    pub promises_broken: i32,
    pub blocked_since: Option<NaiveDate>,
    /// The usual way to pay, when there is one.
    pub method: Option<String>,
    pub method_expired: bool,
    /// What became of the last card or bank payment. `returned` when it was paid and the money was taken back.
    pub last_state: Option<String>,
    pub last_text: Option<String>,
    pub last_at: Option<DateTime<Utc>>,
    /// A payment has no answer yet, so another one cannot be asked for.
    pub in_flight: bool,
    pub tries: i64,
    /// Whether the steps have come to one that needs a person, or a payment waits for one.
    pub needs_person: bool,
    /// Whether another way to pay has to be asked for: there is none, or this one cannot be charged. Not for who pays by invoice, or while a promise or a payment is open.
    pub ask_for_card: bool,
    /// Why the last payment did not work, such as `no_money`, `closed` or `disputed`.
    pub cause: Option<String>,
    /// What the payer can be told about it.
    #[sqlx(skip)]
    pub to_say: Option<String>,
    /// Why Harbor does not try again by itself, although nothing is on its way. A person has to do something about it.
    #[sqlx(skip)]
    pub cannot_charge: Option<String>,
    #[serde(skip)]
    pub not_tried: Option<String>,
    /// Whether the provider said something about an earlier payment that nobody has looked at. Only known for one account.
    #[serde(skip)]
    #[sqlx(skip)]
    pub news: bool,
    #[serde(skip)]
    pub kind: String,
    /// The next step that will be taken. Trying again is left out when it could not take any money.
    pub next_action: Option<String>,
    /// Why nothing is done about it yet: `payment` is on its way, `run` for a billing run that is not finished, `not_ours` when Harbor
    /// may not charge them, `not_due`, or `grace` for the days a club waits after the day it was due. Empty once it is collected.
    pub waits: Option<String>,
    /// The day of the next step. While it `waits`, the day it is due or the day the steps begin. Empty when that is not known.
    pub next_on: Option<NaiveDate>,
    #[schema(value_type = Option<Object>)]
    pub write_off: Option<Value>,
    pub version: i32,
}

impl Debt {
    fn say(&mut self) {
        self.cannot_charge = self.not_tried.as_deref().map(|why| if why == "there" { said_paid::EITHER } else { failures::says(why) }.into());
        self.to_say = self.cause.as_deref().and_then(Cause::named).map(|c| match c {
            Cause::Disputed if self.last_state.as_deref() == Some("returned") => failures::given_back(Some("it is owed".into()), self.cannot_charge.is_some()),
            _ => c.told(self.kind == "bank").into(),
        });
    }
}

#[derive(Serialize, ToSchema)]
pub struct DebtPage {
    pub debts: Vec<Debt>,
    /// How many accounts. Somebody can have one at each club.
    pub count: i64,
    /// How many people and how many companies those accounts belong to.
    pub people: i64,
    pub companies: i64,
    /// All that is not paid, by currency.
    pub total: Vec<super::invoices::Sum>,
    /// How many clubs this is about, and for how many of them `needs_person` has been worked out by the rules of today. For the
    /// others it is what it was before, until the regular work has reached them. Amounts are always those of now.
    pub clubs: i64,
    pub clubs_up_to_date: i64,
    /// Whether clubs are waiting because their rules have changed.
    pub new_rules: bool,
}

fn rows() -> String {
    format!(
        "SELECT d.id, a.club_id, c.name AS club, a.id AS account_id, a.person_id, a.company_id, {PAYER} AS payer, o.open_minor, v.due_minor, a.currency::text AS currency,
           a.collect = 'invoice' AS by_invoice, d.opened_on, t.today - d.opened_on AS days, d.promised_on, d.promised_minor, d.promise_note, coalesce(d.promises_broken, 0) AS promises_broken,
           a.blocked_since, m.label AS method, coalesce(m.expires_on < t.today, false) AS method_expired, l.state AS last_state, l.text AS last_text, l.created_at AS last_at, v.in_flight,
           (SELECT count(*) FROM billing.payment p WHERE p.account_id = a.id AND p.created_at >= d.created_at - interval '1 minute' AND p.how IN ('card', 'bank')
             AND NOT EXISTS (SELECT 1 FROM billing.untried WHERE payment_id = p.id)) AS tries,
           d.id IS NOT NULL AND billing.needs_person(d, y.why) AS needs_person, coalesce(w.not_tried IN ('none', 'elsewhere', 'another', 'rest', 'bank_limit'), false) AS ask_for_card,
           w.not_tried, w.cause, coalesce(m.kind, 'card') AS kind, CASE WHEN w.allowed THEN 'retry' ELSE n.action END AS next_action, h.waits,
           CASE WHEN d.id IS NOT NULL THEN greatest(d.promised_on + 1, CASE WHEN w.allowed THEN t.today ELSE d.opened_on + n.after_days END) WHEN h.waits = 'not_due' THEN f.due_on
             WHEN h.waits = 'grace' AND f.due_on + g.days >= t.today THEN f.due_on + g.days + 1 END AS next_on,
           (SELECT jsonb_build_object('id', w.id, 'amount_minor', w.amount_minor, 'reason', w.reason, 'by', w.asked_by ->> 'name', 'by_id', coalesce(w.asked_by -> 'made_by' ->> 'id', w.asked_by ->> 'id'))
              FROM billing.write_off w WHERE w.case_id = d.id AND w.state = 'asked') AS write_off,
           coalesce(d.version, 0) AS version
         FROM billing.account a JOIN ({OWING}) o ON o.account_id = a.id JOIN platform.club c ON c.id = a.club_id
         LEFT JOIN billing.debt_case d ON d.account_id = a.id AND d.state = 'open'
         CROSS JOIN LATERAL (SELECT platform.local(now(), c.zone_moments, c.zone_offsets)::date AS today) t
         CROSS JOIN LATERAL (SELECT coalesce((SELECT grace_days FROM billing.club_settings WHERE club_id = c.id), 3) AS days) g
         LEFT JOIN billing.payment_method m ON m.account_id = a.id AND m.is_default AND m.ended_at IS NULL
         LEFT JOIN LATERAL billing.last_try(a.id) l ON true
         CROSS JOIN LATERAL (SELECT billing.overdue(a.id, t.today + 1) AS due_minor, coalesce(l.state IN ('sent', 'unknown', 'pending'), false) AS in_flight) v
         LEFT JOIN LATERAL (SELECT billing.cannot_charge(a.id, NULL, 'retry') AS why OFFSET 0) y ON d.id IS NOT NULL
         LEFT JOIN LATERAL (SELECT (billing.last_failure(a.id, d.created_at)).cause, billing.try_allowed(a.id, y.why) AS allowed, billing.not_tried(d, y.why) AS not_tried) w ON d.id IS NOT NULL
         LEFT JOIN LATERAL (SELECT s.action, s.after_days FROM billing.steps_left(d) s WHERE s.action <> 'retry' OR y.why IS NULL
           ORDER BY s.after_days, s.place, s.id LIMIT 1) n ON d.id IS NOT NULL
         CROSS JOIN LATERAL (SELECT CASE WHEN d.id IS NOT NULL THEN NULL WHEN v.in_flight THEN 'payment' WHEN NOT platform.may_charge(a.club_id, a.person_id) THEN 'not_ours'
           WHEN EXISTS (SELECT 1 FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE i.account_id = a.id AND r.state IN ('running', 'paused') AND i.state IN ('new', 'invoiced', 'charging')) THEN 'run'
           WHEN v.due_minor = 0 THEN 'not_due' ELSE 'grace' END AS waits) h
         LEFT JOIN LATERAL (SELECT min(x.due_on) AS due_on FROM (
             SELECT i.due_on FROM billing.invoice_standing i WHERE i.account_id = a.id AND i.open_minor > 0
             UNION SELECT e.due_on FROM billing.invoice_standing i JOIN billing.installment_plan q ON q.invoice_id = i.id JOIN billing.installment e ON e.plan_id = q.id WHERE i.account_id = a.id AND i.open_minor > 0
             UNION SELECT p.day FROM billing.without_bill(a.id) w, billing.put_on(a.id, w) p WHERE w > 0) x
           WHERE h.waits IN ('not_due', 'grace') AND billing.overdue(a.id, x.due_on + 1) > 0) f ON true"
    )
}

/// Works out again what time, new rules or a question about paid days may have changed, for a minute at most. What is left waits for the
/// next time. Until then the lists show what was kept, and say so.
pub async fn refresh(app: &App) -> Result<()> {
    refresh_some(app, TOGETHER, Duration::from_secs(60)).await
}

/// As many payers at once, and the first of them also when there is no time. Whoever is worked out each time takes turns, so that all of them
/// are reached when the time is not enough for one round.
pub async fn refresh_some(app: &App, together: usize, limit: Duration) -> Result<()> {
    let due: Vec<(Uuid, bool)> = sqlx::query_as(
        "SELECT a.account_id, a.sure_until = '-infinity' FROM billing.debt_case d JOIN billing.owing a ON a.account_id = d.account_id LEFT JOIN billing.owing_rules r ON r.club_id = a.club_id
         WHERE d.state = 'open' AND (a.sure_until <= now() OR a.rules <> coalesce(r.number, 0) OR a.account_id IN (
             SELECT x.payer FROM (SELECT DISTINCT membership_id AS id FROM billing.said_paid WHERE answered_at IS NULL AND gone_at IS NULL) q JOIN memberships.membership m ON m.id = q.id
               JOIN billing.account o ON o.id = m.account_id CROSS JOIN LATERAL (SELECT billing.today(m.club_id) - 62 AS day OFFSET 0) l CROSS JOIN LATERAL (
               SELECT m.account_id AS payer UNION ALL SELECT s.account_id FROM billing.split s WHERE s.membership_id = m.id AND (s.ends_on IS NULL OR s.ends_on >= l.day)
               UNION ALL SELECT c.id FROM memberships.membership_share h JOIN billing.account c ON c.company_id = h.company_id AND c.club_id = m.club_id AND c.currency = o.currency
                 WHERE h.membership_id = m.id AND (h.ends_on IS NULL OR h.ends_on >= l.day)) x))
         ORDER BY a.sure_until = '-infinity', a.sure_until = '-infinity' AND a.account_id <= (SELECT after FROM billing.owing_turn), a.account_id",
    )
    .fetch_all(&app.pool)
    .await?;
    let begun = Instant::now();
    for some in due.chunks(together) {
        let payers: Vec<Uuid> = some.iter().map(|d| d.0).collect();
        sqlx::query("SELECT billing.keep_owing($1)").bind(payers).execute(&app.pool).await?;
        if let Some((last, true)) = some.last() {
            sqlx::query("INSERT INTO billing.owing_turn (after) VALUES ($1) ON CONFLICT (one) DO UPDATE SET after = excluded.after")
                .bind(last)
                .execute(&app.pool)
                .await?;
        }
        if begun.elapsed() >= limit {
            break;
        }
    }
    sqlx::query(
        "UPDATE billing.owing_rules r SET done = r.number WHERE r.club_id IN (SELECT club_id FROM billing.owing_rules WHERE done <> number FOR UPDATE SKIP LOCKED)
           AND NOT EXISTS (SELECT 1 FROM billing.debt_case d JOIN billing.owing a ON a.account_id = d.account_id WHERE d.state = 'open' AND a.club_id = r.club_id AND a.rules <> r.number)",
    )
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// How many payers are held at once while their rows are written.
const TOGETHER: usize = 50;

/// Compares what is kept about the payers of a club with the ledger, and puts right what differs.
async fn compare(app: &App, club: Uuid) -> Result<()> {
    let off: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.owing_off($1) AS id ORDER BY id").bind(club).fetch_all(&app.pool).await?;
    let mut mended = 0;
    for some in off.chunks(TOGETHER) {
        mended += sqlx::query_scalar::<_, i64>("SELECT billing.keep_owing($1, true)").bind(some).fetch_one(&app.pool).await?;
    }
    if mended > 0 {
        tracing::error!(alarm = "who_owes", %club, mended, "the list of who owes was not what the ledger says, and is put right");
    }
    let bills: Vec<(Uuid, i64, i64, Vec<String>)> =
        sqlx::query_as("SELECT bill, kept, open, differs FROM billing.mend_open($1)").bind(club).fetch_all(&app.pool).await?;
    for (invoice, kept, open, differs) in bills {
        tracing::error!(alarm = "who_owes", %club, %invoice, kept, open, differs = %differs.join(", "), "the lists kept something else about this invoice than it says, and it is put right");
    }
    Ok(())
}

/// Everyone with something that is not paid. The filters find only what is being collected.
#[utoipa::path(get, path = "/v1/billing/debts", operation_id = "findDebts", tag = "Billing", params(DebtFind), responses((status = 200, body = DebtPage)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<DebtFind>) -> Result<Json<DebtPage>> {
    let clubs = caller.clubs("billing.read")?;
    let order = match q.sort.as_deref() {
        // Promises that were broken and debts at their last step first, then what a call can settle, then the largest.
        None | Some("" | "first") => {
            "write_off DESC, needs_person DESC, id IS NOT NULL DESC, promised_on IS NULL DESC, no_method DESC, open_minor DESC, opened_on"
        }
        Some("amount") => "open_minor DESC, opened_on",
        Some("oldest") => "opened_on NULLS LAST, open_minor DESC",
        Some("name") => "payer",
        Some(_) => return Err(Error::invalid("sort", "That is not something debts can be sorted by.")),
    };
    // Clubs of whose payers some have to be worked out again, because of new rules or because time went on.
    const BEHIND: &str = "SELECT club_id, true AS new_rules FROM billing.owing_rules WHERE done <> number
        UNION ALL SELECT club_id, false FROM billing.owing WHERE sure_until < 'infinity' AND sure_until > '-infinity' AND sure_until <= now()";
    const NO_METHOD: &str = "(a.method_until IS NULL OR a.method_until < c.today)";
    const WRITE_OFF: &str = "coalesce(d.id IN (SELECT case_id FROM billing.write_off WHERE state = 'asked'), false)";
    let filter = match q.filter.as_deref() {
        None | Some("") => "true",
        Some("person") => "d.id IS NOT NULL AND a.needs_person",
        Some("promised") => "d.promised_on IS NOT NULL",
        Some("no_method") => &format!("d.id IS NOT NULL AND {NO_METHOD}"),
        Some("declined") => "d.id IS NOT NULL AND a.declined",
        Some("blocked") => "d.id IS NOT NULL AND EXISTS (SELECT 1 FROM billing.account b WHERE b.id = a.account_id AND b.blocked_since IS NOT NULL)",
        Some("write_off") => WRITE_OFF,
        Some(_) => return Err(Error::invalid("filter", "That is not something debts can be filtered by.")),
    };
    // The name is wide, and only one order asks for it.
    let name = if order == "payer" { "a.payer" } else { "NULL::text" };
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let sql = format!(
        "WITH k AS MATERIALIZED (
           SELECT a.account_id, a.person_id, a.company_id, a.currency, a.open_minor, d.id, d.opened_on, d.promised_on, {NO_METHOD} AS no_method, {WRITE_OFF} AS write_off, d.id IS NOT NULL AND a.needs_person AS needs_person, {name} AS payer
           FROM billing.owing a JOIN (SELECT id, platform.local(now(), zone_moments, zone_offsets)::date AS today FROM platform.club OFFSET 0) c ON c.id = a.club_id
             LEFT JOIN (SELECT id, account_id, opened_on, promised_on FROM billing.debt_case WHERE state = 'open') d ON d.account_id = a.account_id
           WHERE a.open_minor > 0 AND ($1::uuid[] IS NULL OR a.club_id = ANY($1)) AND ($2::uuid IS NULL OR a.club_id = $2) AND ($3::text IS NULL OR a.payer LIKE $3) AND {filter}),
         p AS MATERIALIZED (SELECT account_id, needs_person, row_number() OVER (ORDER BY {order}, account_id) AS place FROM k ORDER BY place LIMIT $4 OFFSET $5),
         s AS (SELECT currency::text AS currency, count(*) AS n, sum(open_minor)::bigint AS minor FROM k GROUP BY 1)
         SELECT ARRAY(SELECT account_id FROM p ORDER BY place), ARRAY(SELECT needs_person FROM p ORDER BY place), (SELECT coalesce(sum(n), 0)::bigint FROM s),
           (SELECT count(*) FROM (SELECT FROM k WHERE person_id IS NOT NULL GROUP BY person_id) x), (SELECT count(*) FROM (SELECT FROM k WHERE company_id IS NOT NULL GROUP BY company_id) x),
           ARRAY(SELECT currency FROM s ORDER BY currency), ARRAY(SELECT minor FROM s ORDER BY currency)"
    );
    type Found = (Vec<Uuid>, Vec<bool>, i64, i64, i64, Vec<String>, Vec<i64>);
    // Read for the filters it has: a plan that is kept for all of them is a slow one for some.
    let (page, needs, count, people, companies, currencies, sums): Found = sqlx::query_as(fixed(sql))
        .persistent(false)
        .bind(&clubs)
        .bind(q.club_id)
        .bind(&search)
        .bind(q.limit.unwrap_or(50).clamp(1, 200))
        .bind(q.offset.unwrap_or(0).max(0))
        .fetch_one(&app.pool)
        .await?;
    let mut debts: Vec<Debt> = sqlx::query_as(fixed(format!("{} WHERE a.id = ANY($1)", rows()))).bind(&page).fetch_all(&app.pool).await?;
    debts.sort_by_key(|d| page.iter().position(|id| *id == d.account_id));
    // As they were sorted and filtered.
    for d in &mut debts {
        d.needs_person = page.iter().position(|id| *id == d.account_id).is_some_and(|n| needs[n]);
    }
    debts.iter_mut().for_each(Debt::say);
    let total = currencies.into_iter().zip(sums).map(|(currency, amount_minor)| super::invoices::Sum { currency, amount_minor }).collect();
    let (at_clubs, up_to_date, new_rules): (i64, i64, bool) = sqlx::query_as(fixed(format!(
        "SELECT count(*), count(*) FILTER (WHERE b.club_id IS NULL), coalesce(bool_or(b.new_rules), false) FROM platform.club c
           LEFT JOIN (SELECT club_id, bool_or(new_rules) AS new_rules FROM ({BEHIND}) x GROUP BY club_id) b ON b.club_id = c.id
         WHERE ($1::uuid[] IS NULL OR c.id = ANY($1)) AND ($2::uuid IS NULL OR c.id = $2)"
    )))
    .bind(&clubs)
    .bind(q.club_id)
    .fetch_one(&app.pool)
    .await?;
    Ok(Json(DebtPage { debts, count, people, companies, total, clubs: at_clubs, clubs_up_to_date: up_to_date, new_rules }))
}

/// What is being collected from a payer.
pub async fn of(db: &mut PgConnection, account: Uuid) -> Result<Option<Debt>> {
    let sql = format!("{} WHERE d.id IS NOT NULL AND a.id = $1", rows());
    let mut debt: Option<Debt> = sqlx::query_as(fixed(sql)).bind(account).fetch_optional(db).await?;
    if let Some(d) = &mut debt {
        d.say();
    }
    Ok(debt)
}

/// Finds an open debt and holds its payer.
async fn held(tx: &mut PgConnection, caller: &Caller, id: Uuid, permission: &str, what: &str) -> Result<(Payer, Club)> {
    let account: Option<Uuid> = sqlx::query_scalar("SELECT account_id FROM billing.debt_case WHERE id = $1").bind(id).fetch_optional(&mut *tx).await?;
    let payer = hold(tx, account.ok_or_else(|| Error::not_found("debt"))?).await?;
    caller.need_of(permission, payer.club_id, what)?;
    let open: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM billing.debt_case WHERE id = $1 AND state = 'open' FOR UPDATE").bind(id).fetch_optional(&mut *tx).await?;
    open.ok_or_else(|| Error::conflict("This debt has been settled already."))?;
    let club = settings::club(tx, payer.club_id).await?;
    Ok((payer, club))
}

async fn answer(tx: &mut PgConnection, account: Uuid) -> Result<Answer> {
    let now = DebtNow { debt: of(tx, account).await? };
    Answer::new(StatusCode::OK, now.debt.as_ref().map_or(1, |d| d.version), &now)
}

/// A debt as it stands now. Empty when it is settled.
#[derive(Serialize, ToSchema)]
pub struct DebtNow {
    pub debt: Option<Debt>,
}

/// An amount somebody chose, or all of what is due.
fn within(chosen: Option<i64>, due: i64, currency: &str) -> Result<i64> {
    let amount = chosen.unwrap_or(due);
    if amount <= 0 || amount > due {
        return Err(Error::invalid("amount_minor", format!("Choose an amount above zero and up to {} {currency}.", harbor_core::money::format(due, currency))));
    }
    Ok(amount)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPromise {
    /// Leave empty to take a promise back.
    pub on: Option<NaiveDate>,
    /// All of it when empty.
    pub amount_minor: Option<i64>,
    pub note: Option<String>,
}

/// Write down that they promised to pay. No step is taken until that day has passed.
#[utoipa::path(post, path = "/v1/billing/debts/{id}/promise", operation_id = "promiseToPay", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewPromise,
    responses((status = 200, body = DebtNow), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn promise(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewPromise>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/debts/{id}/promise"));
    let tx = &mut change.tx;
    let (payer, club) = held(tx, &caller, id, "billing.write", "debt").await?;
    if body.on.is_some_and(|on| on < club.today || on > club.today + Days::new(90)) {
        return Err(Error::invalid("on", "Choose a day from today and no more than 90 days away."));
    }
    // Harbor tries the card again once the day has passed, so a sooner day takes the money sooner.
    if caller.is_key() && payer.collect == "charge" {
        let promised: Option<NaiveDate> = sqlx::query_scalar("SELECT promised_on FROM billing.debt_case WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
        if promised.is_some_and(|p| body.on.is_none_or(|on| on < p)) {
            return Err(Error::forbidden("This account is charged automatically. A person has to make this promise sooner or take it back."));
        }
    }
    let due = overdue(tx, payer.id, club.today + Days::new(1)).await?;
    let amount = within(body.amount_minor, due, &payer.currency)?;
    sqlx::query(
        "UPDATE billing.debt_case SET promised_on = $2, promised_minor = CASE WHEN $2::date IS NOT NULL THEN $3::bigint END, promise_note = nullif(trim($4), ''), version = version + 1, updated_at = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(body.on)
    .bind(amount)
    .bind(body.note.as_deref().map(|n| n.chars().take(500).collect::<String>()))
    .execute(&mut **tx)
    .await?;
    let actor = caller.actor();
    audit(
        tx,
        &actor,
        "debt.promised",
        ("account", payer.id),
        payer.person_id,
        None,
        Some(json!({ "on": body.on, "amount_minor": body.on.map(|_| amount), "note": body.note })),
    )
    .await?;
    event(tx, &actor, "debt.promised", ("account", payer.id), 1, json!({ "debt_id": id })).await?;
    let answer = answer(tx, payer.id).await?;
    change.finish(&app, answer).await
}

/// Charge what is due now, on the usual way to pay. Only a person can.
#[utoipa::path(post, path = "/v1/billing/debts/{id}/charge", operation_id = "chargeDebt", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = DebtNow), (status = 409, body = Problem)))]
pub async fn charge(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["billing.write"])?;
    let mut change = begin_change!(app, caller, headers, (), &format!("POST /v1/billing/debts/{id}/charge"));
    let tx = &mut change.tx;
    let (payer, club) = held(tx, &caller, id, "billing.write", "debt").await?;
    none_just_taken(tx, &payer).await?;
    let actor = caller.actor();
    let used = use_credit(tx, &club, &payer, &actor).await?;
    let amount = overdue(tx, payer.id, club.today + Days::new(1)).await?;
    if amount == 0 && used > 0 {
        look(tx, &club, payer.id).await?;
        let answer = answer(tx, payer.id).await?;
        return change.finish(&app, answer).await;
    }
    let ask = match begin_charge(tx, &payer, Want { amount, invoice: None, run_item: None, cause: "staff", method: None, actor: &actor }).await? {
        Began::Asked(_, ask) => ask,
        Began::No(why) => return Err(Error::conflict(why)),
    };
    let before = answer(tx, payer.id).await?;
    let before = change.finish(&app, before).await?;
    send_saved(&app, *ask).await;
    let now = async { answer(&mut *app.pool.acquire().await?, payer.id).await };
    Ok(now.await.unwrap_or(before))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewWriteOff {
    /// All of it when empty.
    pub amount_minor: Option<i64>,
    pub reason: String,
}

/// Ask to give up on a debt. Somebody else has to approve it.
#[utoipa::path(post, path = "/v1/billing/debts/{id}/write-off", operation_id = "askToWriteOff", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewWriteOff,
    responses((status = 200, body = DebtNow), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn write_off(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewWriteOff>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    let why = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/debts/{id}/write-off"));
    let tx = &mut change.tx;
    let (payer, club) = held(tx, &caller, id, "billing.write", "debt").await?;
    let due = overdue(tx, payer.id, club.today + Days::new(1)).await?;
    let amount = within(body.amount_minor, due, &payer.currency)?;
    let actor = caller.actor();
    let made = sqlx::query(
        "INSERT INTO billing.write_off (id, case_id, amount_minor, currency, reason, asked_by) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(amount)
    .bind(&payer.currency)
    .bind(why)
    .bind(&actor)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if made == 0 {
        return Err(Error::conflict("Somebody asked for this already, and it is waiting for approval."));
    }
    audit(tx, &actor, "write_off.asked", ("account", payer.id), payer.person_id, None, Some(json!({ "amount_minor": amount, "reason": why }))).await?;
    event(tx, &actor, "write_off.asked", ("account", payer.id), 1, json!({ "debt_id": id })).await?;
    let answer = answer(tx, payer.id).await?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct DebtDecision {
    pub approve: bool,
}

/// Approve or refuse a write off that somebody else asked for. Only a person can.
#[utoipa::path(post, path = "/v1/billing/write-offs/{id}", operation_id = "decideWriteOff", tag = "Billing", params(("id" = Uuid, Path)), request_body = DebtDecision,
    responses((status = 200, body = DebtNow), (status = 403, body = Problem), (status = 409, body = Problem)))]
pub async fn decide(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<DebtDecision>) -> Result<Answer> {
    caller.need_any(&["billing.refund"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/write-offs/{id}"));
    let tx = &mut change.tx;
    let case: Option<Uuid> = sqlx::query_scalar("SELECT case_id FROM billing.write_off WHERE id = $1").bind(id).fetch_optional(&mut **tx).await?;
    let case = case.ok_or_else(|| Error::not_found("write off"))?;
    let (payer, club) = held(tx, &caller, case, "billing.refund", "write off").await?;
    let row: Option<(i64, String, Value)> =
        sqlx::query_as("SELECT amount_minor, reason, asked_by FROM billing.write_off WHERE id = $1 AND state = 'asked' FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (amount, why, asked_by) = row.ok_or_else(|| Error::conflict("This was decided already."))?;
    let actor = caller.actor();
    if auth::behind(&asked_by) == auth::behind(&actor) {
        return Err(Error::forbidden("You asked for this one. Somebody else has to approve it."));
    }
    sqlx::query("UPDATE billing.write_off SET state = $2, decided_by = $3, decided_at = now() WHERE id = $1")
        .bind(id)
        .bind(if body.approve { "approved" } else { "refused" })
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    if body.approve {
        // Something may have been paid since it was asked for.
        let amount = amount.min(ledger::owes(tx, payer.id).await?);
        if amount <= 0 {
            return Err(Error::conflict("Nothing is owed any more."));
        }
        put(tx, payer.id, amount, "write_off", id, None).await?;
        let p = Post { club: club.id, kind: "write_off", source: id, on: club.today, currency: &payer.currency, memo: "Written off", actor: &actor };
        post(tx, p, &[("write_offs", None, amount), ("receivable", Some(payer.id), -amount)]).await?;
        if overdue(tx, payer.id, club.today + Days::new(1)).await? == 0 {
            close(tx, payer.id, case, "written_off").await?;
        }
    }
    let done = if body.approve { "write_off.approved" } else { "write_off.refused" };
    audit(tx, &actor, done, ("account", payer.id), payer.person_id, None, Some(json!({ "amount_minor": amount, "reason": why }))).await?;
    event(tx, &actor, done, ("account", payer.id), 1, json!({ "debt_id": case })).await?;
    let answer = answer(tx, payer.id).await?;
    change.finish(&app, answer).await
}
