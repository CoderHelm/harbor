//! Who owes, and what is done about it. The steps are the club's own list.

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
use super::ledger::{self, PAYER, Post, post};
use super::payments::{Began, NOT_SAVED, ON_ITS_WAY, PAID_THERE, TRIED_TODAY, Want, begin_charge, may_charge, none_just_taken, send, send_saved};
use super::settings::{self, Club};
use super::{harbor, stops};
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};

async fn overdue(db: &mut PgConnection, account: Uuid, before: NaiveDate) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT billing.overdue($1, $2)").bind(account).bind(before).fetch_one(db).await?)
}

/// The days a club waits after a bill was due, when it has not said otherwise. The same as in its settings.
const GRACE: i32 = 3;

/// A bill that was due before this day is late for the club. The steps for a debt and the desk both go by it.
fn late_before(today: NaiveDate, grace_days: i32) -> NaiveDate {
    today - Days::new(grace_days.max(0) as u64)
}

/// What a payer should have paid by yesterday and has not.
#[derive(FromRow)]
pub struct Overdue {
    pub account_id: Uuid,
    pub minor: i64,
    /// The part of it for which the days of grace are over too.
    pub late_minor: i64,
    /// The day the oldest of it was due. None for a balance that came over without a bill.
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
        "SELECT a.id AS account_id, v.minor, greatest(0, billing.overdue(a.id, $3) - w.minor) AS late_minor, (SELECT min(x.due_on) FROM (
             SELECT coalesce(t.due_on, i.due_on) AS due_on FROM billing.invoice_standing i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id
             LEFT JOIN LATERAL (SELECT n.due_on FROM (SELECT due_on, sum(amount_minor) OVER (ORDER BY position) AS through FROM billing.installment WHERE plan_id = p.id) n
               WHERE n.through > p.total_minor - i.open_minor ORDER BY n.through LIMIT 1) t ON true
             WHERE i.account_id = a.id AND i.open_minor > 0 AND billing.late(i.id, $2) > 0
             UNION ALL SELECT due_on FROM billing.old_invoice WHERE account_id = a.id AND open_minor > 0 AND due_on < $2) x) AS since
         FROM billing.account a
         CROSS JOIN LATERAL (SELECT coalesce(sum(amount_minor), 0)::bigint AS minor FROM billing.payment WHERE account_id = a.id AND state IN ('sent', 'unknown', 'pending')) w
         CROSS JOIN LATERAL (SELECT billing.overdue(a.id, $2) - w.minor AS minor) v
         WHERE a.id = ANY($1) AND v.minor > 0 AND platform.may_charge(a.club_id, a.person_id)
           AND NOT EXISTS (SELECT 1 FROM billing.debt_case d WHERE d.account_id = a.id AND d.state = 'open' AND d.promised_on >= $2)",
    )
    .bind(accounts)
    .bind(today)
    .bind(late_before(today, grace.unwrap_or(GRACE)))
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
        "SELECT (SELECT state FROM billing.payment WHERE account_id = a.id AND cause <> 'history' ORDER BY id DESC LIMIT 1), collect FROM billing.account a WHERE id = $1",
    )
    .bind(account)
    .fetch_one(&mut *tx)
    .await?;
    let turned_down = collect == "charge" && matches!(last.as_deref(), Some("declined" | "missed"));
    let grace = late_before(club.today, club.settings.grace_days);
    if turned_down || overdue(tx, account, grace).await? > 0 {
        open(tx, club, account).await?;
    }
    Ok(())
}

/// Opens a debt now, unless there is one.
pub async fn open(tx: &mut PgConnection, club: &Club, account: Uuid) -> Result<()> {
    if !may_charge(tx, account).await? {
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
    let c = settings::club(&mut *app.pool.acquire().await?, club).await?;
    super::runs::held_back(app, &c).await?;
    let grace = late_before(c.today, c.settings.grace_days);
    // Not while a run is still working on them.
    let late: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM billing.account a WHERE a.club_id = $1 AND platform.may_charge(a.club_id, a.person_id) AND NOT EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = a.id AND state = 'open')
           AND (EXISTS (SELECT 1 FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable' GROUP BY account_id HAVING sum(amount_minor) > 0))
           AND NOT EXISTS (SELECT 1 FROM billing.payment WHERE account_id = a.id AND state IN ('sent', 'unknown', 'pending'))
           AND NOT EXISTS (SELECT 1 FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE i.account_id = a.id AND r.state IN ('running', 'paused') AND i.state IN ('new', 'invoiced', 'charging'))
           AND billing.overdue(a.id, $2) > 0 ORDER BY a.id",
    )
    .bind(club)
    .bind(grace)
    .fetch_all(&app.pool)
    .await?;
    for account in late {
        let mut tx = app.pool.begin().await?;
        let payer = hold(&mut tx, account).await?;
        use_credit(&mut tx, &c, &payer, &harbor()).await?;
        look(&mut tx, &c, account).await?;
        tx.commit().await?;
    }
    let cases: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT d.id, d.account_id FROM billing.debt_case d JOIN billing.account a ON a.id = d.account_id
         WHERE d.club_id = $1 AND d.state = 'open' AND platform.may_charge(a.club_id, a.person_id) ORDER BY d.id",
    )
    .bind(club)
    .fetch_all(&app.pool)
    .await?;
    for (case, account) in cases {
        if let Err(e) = Box::pin(steps(app, &c, case, account)).await {
            tracing::error!(%case, error = %e, "the steps of a debt could not be taken");
        }
    }
    Ok(())
}

async fn steps(app: &App, club: &Club, case: Uuid, account: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let payer = hold(&mut tx, account).await?;
    use_credit(&mut tx, club, &payer, &harbor()).await?;
    look(&mut tx, club, account).await?;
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
                        Began::No(ON_ITS_WAY | TRIED_TODAY | PAID_THERE | NOT_SAVED) => break,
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
    let c = settings::club(&mut *app.pool.acquire().await?, club).await?;
    let tomorrow = c.today + Days::new(1);
    let due: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT i.account_id, i.id FROM billing.installment_plan p JOIN billing.invoice i ON i.id = p.invoice_id JOIN billing.account a ON a.id = i.account_id
         WHERE i.club_id = $1 AND a.collect = 'charge' AND platform.may_charge(a.club_id, a.person_id) AND billing.late(i.id, $2) > 0 AND NOT EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = a.id AND state = 'open') ORDER BY i.id",
    )
    .bind(club)
    .bind(tomorrow)
    .fetch_all(&app.pool)
    .await?;
    for (account, invoice) in due {
        let mut tx = app.pool.begin().await?;
        let payer = hold(&mut tx, account).await?;
        let actor = harbor();
        use_credit(&mut tx, &c, &payer, &actor).await?;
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
    pub id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    /// What should have been paid by now.
    pub due_minor: i64,
    pub currency: String,
    pub opened_on: NaiveDate,
    pub days: i32,
    pub promised_on: Option<NaiveDate>,
    pub promised_minor: Option<i64>,
    pub promise_note: Option<String>,
    pub promises_broken: i32,
    pub blocked_since: Option<NaiveDate>,
    /// The usual way to pay, when there is one.
    pub method: Option<String>,
    pub method_expired: bool,
    pub last_state: Option<String>,
    pub last_text: Option<String>,
    pub last_at: Option<DateTime<Utc>>,
    /// A payment has no answer yet, so another one cannot be asked for.
    pub in_flight: bool,
    pub tries: i64,
    /// Whether the steps have come to one that needs a person, or a payment waits for one.
    pub needs_person: bool,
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
    #[serde(skip)]
    pub kind: String,
    pub next_action: Option<String>,
    pub next_on: Option<NaiveDate>,
    #[schema(value_type = Option<Object>)]
    pub write_off: Option<Value>,
    pub version: i32,
}

impl Debt {
    fn say(&mut self) {
        self.to_say = self.cause.as_deref().and_then(Cause::named).map(|c| c.told(self.kind == "bank").into());
        self.cannot_charge = self.not_tried.as_deref().map(|why| failures::says(why).into());
    }
}

#[derive(Serialize, ToSchema)]
pub struct DebtPage {
    pub debts: Vec<Debt>,
    pub count: i64,
    /// All of them together, by currency.
    pub total: Vec<super::invoices::Sum>,
}

fn rows() -> String {
    format!(
        "SELECT d.id, d.club_id, c.name AS club, d.account_id, a.person_id, {PAYER} AS payer, billing.overdue(a.id, t.today + 1) AS due_minor, a.currency::text AS currency, d.opened_on,
           t.today - d.opened_on AS days, d.promised_on, d.promised_minor, d.promise_note, d.promises_broken, a.blocked_since, m.label AS method, coalesce(m.expires_on < t.today, false) AS method_expired,
           l.state AS last_state, l.decline_text AS last_text, l.created_at AS last_at, coalesce(l.state IN ('sent', 'unknown', 'pending'), false) AS in_flight,
           (SELECT count(*) FROM billing.payment WHERE account_id = a.id AND created_at >= d.created_at - interval '1 minute' AND how IN ('card', 'bank')) AS tries,
           billing.needs_person(d) AS needs_person, billing.not_tried(d) AS not_tried, w.cause, coalesce(m.kind, 'card') AS kind,
           CASE WHEN w.allowed THEN 'retry' ELSE n.action END AS next_action, greatest(d.promised_on + 1, CASE WHEN w.allowed THEN t.today ELSE d.opened_on + n.after_days END) AS next_on,
           (SELECT jsonb_build_object('id', w.id, 'amount_minor', w.amount_minor, 'reason', w.reason, 'by', w.asked_by ->> 'name', 'by_id', coalesce(w.asked_by -> 'made_by' ->> 'id', w.asked_by ->> 'id'))
              FROM billing.write_off w WHERE w.case_id = d.id AND w.state = 'asked') AS write_off,
           d.version
         FROM billing.debt_case d JOIN billing.account a ON a.id = d.account_id JOIN platform.club c ON c.id = d.club_id
         CROSS JOIN LATERAL (SELECT (now() AT TIME ZONE c.time_zone)::date AS today) t
         LEFT JOIN billing.payment_method m ON m.account_id = a.id AND m.is_default AND m.ended_at IS NULL
         LEFT JOIN LATERAL (SELECT state, decline_text, created_at FROM billing.payment WHERE account_id = a.id AND how IN ('card', 'bank') AND cause <> 'history' ORDER BY id DESC LIMIT 1) l ON true
         LEFT JOIN LATERAL (SELECT (billing.last_failure(a.id, d.created_at)).cause, billing.try_allowed(a.id) AS allowed) w ON true
         LEFT JOIN LATERAL (SELECT s.action, s.after_days FROM billing.steps_left(d) s ORDER BY s.after_days, s.place, s.id LIMIT 1) n ON true
         WHERE d.state = 'open'"
    )
}

/// Everyone who owes something that is due.
#[utoipa::path(get, path = "/v1/billing/debts", operation_id = "findDebts", tag = "Billing", params(DebtFind), responses((status = 200, body = DebtPage)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<DebtFind>) -> Result<Json<DebtPage>> {
    let clubs = caller.clubs("billing.read")?;
    let order = match q.sort.as_deref() {
        // Promises that were broken and debts at their last step first, then what a call can settle, then the largest.
        None | Some("" | "first") => {
            "write_off IS NOT NULL DESC, needs_person DESC, promised_on IS NULL DESC, (method IS NULL OR method_expired) DESC, due_minor DESC, opened_on"
        }
        Some("amount") => "due_minor DESC, opened_on",
        Some("oldest") => "opened_on, due_minor DESC",
        Some("name") => "lower(payer)",
        Some(_) => return Err(Error::invalid("sort", "That is not something debts can be sorted by.")),
    };
    let filter = match q.filter.as_deref() {
        None | Some("") => "true",
        Some("person") => "needs_person",
        Some("promised") => "promised_on IS NOT NULL",
        Some("no_method") => "(method IS NULL OR method_expired)",
        Some("declined") => "last_state = 'declined'",
        Some("blocked") => "blocked_since IS NOT NULL",
        Some("write_off") => "write_off IS NOT NULL",
        Some(_) => return Err(Error::invalid("filter", "That is not something debts can be filtered by.")),
    };
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let found = format!(
        "SELECT * FROM ({}) x WHERE ($1::uuid[] IS NULL OR club_id = ANY($1)) AND ($2::uuid IS NULL OR club_id = $2) AND ($3::text IS NULL OR lower(payer) LIKE $3) AND {filter}",
        rows()
    );
    let page = format!("{found} ORDER BY {order}, id LIMIT $4 OFFSET $5");
    let mut debts: Vec<Debt> = sqlx::query_as(fixed(page))
        .bind(&clubs)
        .bind(q.club_id)
        .bind(&search)
        .bind(q.limit.unwrap_or(50).clamp(1, 200))
        .bind(q.offset.unwrap_or(0).max(0))
        .fetch_all(&app.pool)
        .await?;
    debts.iter_mut().for_each(Debt::say);
    let sums = format!("SELECT currency, sum(due_minor)::bigint, count(*) FROM ({found}) y GROUP BY currency ORDER BY currency");
    let sums: Vec<(String, i64, i64)> = sqlx::query_as(fixed(sums)).bind(&clubs).bind(q.club_id).bind(&search).fetch_all(&app.pool).await?;
    let count = sums.iter().map(|s| s.2).sum();
    Ok(Json(DebtPage { debts, count, total: sums.into_iter().map(|(currency, amount_minor, _)| super::invoices::Sum { currency, amount_minor }).collect() }))
}

pub async fn of(db: &mut PgConnection, account: Uuid) -> Result<Option<Debt>> {
    let sql = format!("{} AND d.account_id = $1", rows());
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
pub async fn promise(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewPromise>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/debts/{id}/promise"));
    let tx = &mut change.tx;
    let (payer, club) = held(tx, &caller, id, "billing.write", "debt").await?;
    if body.on.is_some_and(|on| on < club.today || on > club.today + Days::new(90)) {
        return Err(Error::invalid("on", "Choose a day from today and no more than 90 days away."));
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

/// Charge what is due now, on the usual way to pay.
#[utoipa::path(post, path = "/v1/billing/debts/{id}/charge", operation_id = "chargeDebt", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = DebtNow), (status = 409, body = Problem)))]
pub async fn charge(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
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
pub async fn write_off(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewWriteOff>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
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
pub async fn decide(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<DebtDecision>) -> Result<Answer> {
    caller.need_any(&["billing.refund"])?;
    caller.proved_person()?;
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
