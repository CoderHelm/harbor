//! Links with which a payer pays what is due by themselves, on the provider's own page. While
//! such a page is open nothing else is charged, so the same money is never taken twice.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::accounts::{origin, provider_for};
use super::invoices::{Payer, hold};
use super::payments::{self, NOT_OURS, Pay, Payment, question, send};
use super::provider::{About, Answer as Said, Ask, KEYS_LAST, Notice, Outcome, PageNow, PayPage, What};
use super::{failures, harbor, ledger, provider_said, settings};
use crate::app::App;
use crate::auth::{self, Caller};
use crate::change::{Answer, Secret, audit, event};
use crate::db::{fixed, not_long};
use crate::error::{Error, Problem, Result, Sent};

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewPayLink {
    /// `card` or `bank`.
    pub kind: String,
    /// Make it although notices came in that Harbor can't read, and one could be about a payment that somebody let go of. Look it up at the provider first. Only for a person who has just signed in.
    #[serde(default)]
    pub despite_unread: bool,
}

#[derive(Serialize, ToSchema)]
pub struct PayLinkMade {
    /// Shown this once. Harbor keeps only what it takes to recognize it.
    pub url: Secret,
    /// What is due now. Whoever opens the link pays what is due then.
    pub amount_minor: i64,
    pub currency: String,
    pub expires_at: DateTime<Utc>,
}

/// Make a link with which a payer pays what is due. It replaces the one made before, and works for 30 days.
#[utoipa::path(post, path = "/v1/billing/accounts/{id}/pay-link", operation_id = "makePayLink", tag = "Billing", params(("id" = Uuid, Path)), request_body = NewPayLink,
    responses((status = 201, body = PayLinkMade), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewPayLink>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    if !["card", "bank"].contains(&body.kind.as_str()) {
        return Err(Error::invalid("kind", "Choose a card or a bank account."));
    }
    let mut tx = app.pool.begin().await?;
    not_long(&mut tx).await?;
    let payer = hold(&mut tx, id).await?;
    caller.need_of("billing.write", payer.club_id, "account")?;
    if !payments::may_charge(&mut tx, id).await? {
        return Err(Error::conflict(NOT_OURS));
    }
    let waits = payments::let_go_unclear(&app, &mut tx, id, None).await?;
    payments::past_unread(&mut tx, &caller, payer.person_id, waits, body.despite_unread).await?;
    provider_for(&mut tx, payer.club_id, &body.kind).await?;
    let amount_minor = due(&mut tx, &payer).await?;
    if amount_minor <= 0 {
        return Err(Error::conflict("Nothing is due, so there is nothing to pay."));
    }
    sqlx::query("UPDATE billing.method_link SET expires_at = now() WHERE account_id = $1 AND what = 'pay' AND expires_at > now()")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let secret = auth::secret();
    let expires_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO billing.method_link (id, account_id, what, kind, secret_hash, expires_at, made_by) VALUES ($1, $2, 'pay', $3, $4, now() + interval '30 days', $5) RETURNING expires_at",
    )
    .bind(Uuid::now_v7())
    .bind(id)
    .bind(&body.kind)
    .bind(auth::hash(&secret))
    .bind(caller.actor())
    .fetch_one(&mut *tx)
    .await?;
    audit(
        &mut tx,
        &caller.actor(),
        "pay_link.made",
        ("account", id),
        payer.person_id,
        None,
        Some(json!({ "amount_minor": amount_minor, "currency": payer.currency, "kind": body.kind })),
    )
    .await?;
    event(&mut tx, &caller.actor(), "pay_link.made", ("account", id), 1, json!({})).await?;
    tx.commit().await?;
    app.publish().await;
    let url = Secret(format!("{}/pay#{secret}", origin(&app, &headers)));
    Answer::unversioned(StatusCode::CREATED, &PayLinkMade { url, amount_minor, currency: payer.currency, expires_at })
}

/// What a payer owes today, as the steps of a debt count it, less the credit that pays it.
async fn due(db: &mut PgConnection, payer: &Payer) -> Result<i64> {
    let sql = format!("SELECT {} FROM billing.account a WHERE a.id = $1", due_of_a());
    Ok(sqlx::query_scalar(fixed(sql)).bind(payer.id).fetch_one(db).await?)
}

/// The same for an account `a`.
fn due_of_a() -> String {
    format!("greatest(0, billing.overdue(a.id, billing.today(a.club_id) + 1) - {})::bigint", ledger::free_credit_of("a.id"))
}

/// How long a payer has for a page. Nothing else is charged meanwhile.
const OPEN_FOR: TimeDelta = TimeDelta::hours(1);
/// Between the first time a provider says that a page is closed and the second. A payment begun
/// just before the closing can still wait for the payer to confirm it with their bank, which
/// takes minutes and not hours.
const ASK_TWICE: TimeDelta = TimeDelta::minutes(30);

/// What stands between a payer and paying.
#[derive(FromRow)]
struct Open {
    id: Uuid,
    amount_minor: i64,
    cause: String,
    state: String,
    created_at: DateTime<Utc>,
    url: Option<Secret>,
    page_ref: Option<String>,
    page_state: Option<String>,
    asked_at: Option<DateTime<Utc>>,
    closing_at: Option<DateTime<Utc>>,
    gone_at: Option<DateTime<Utc>>,
}

impl Open {
    fn is_page(&self) -> bool {
        self.cause == "link" && matches!(self.state.as_str(), "sent" | "pending")
    }
    fn over_time(&self) -> bool {
        Utc::now() >= self.created_at + OPEN_FOR
    }
    /// Whether somebody could pay more there than is owed by now. What was paid there already cannot be stopped.
    fn asks_too_much(&self, due: i64) -> bool {
        self.is_page() && self.state == "sent" && self.page_state.as_deref() != Some("done") && self.amount_minor > due
    }
}

async fn open(db: &mut PgConnection, account: Uuid) -> Result<Option<Open>> {
    Ok(sqlx::query_as(
        "SELECT p.id, p.amount_minor, p.cause, p.state, p.created_at, l.url, l.page_ref, l.page_state, l.asked_at, l.closing_at, l.gone_at
         FROM billing.payment p LEFT JOIN billing.method_link l ON l.payment_id = p.id
         WHERE p.account_id = $1 AND p.state IN ('sent', 'unknown', 'pending') ORDER BY p.id DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(db)
    .await?)
}

pub(crate) struct Shown {
    pub state: &'static str,
    pub url: Option<Secret>,
    pub amount_minor: i64,
    pub currency: String,
}

/// How a link to pay stands now.
pub(crate) async fn shown(db: &mut PgConnection, link: Uuid, payer: &Payer) -> Result<Shown> {
    let currency = payer.currency.clone();
    if let Some(open) = open(db, payer.id).await? {
        let due = due(db, payer).await?;
        let state = match open.page_state.as_deref() {
            _ if !open.is_page() || open.state == "pending" => "on_its_way",
            Some("paying" | "done") => "on_its_way",
            _ if open.asks_too_much(due) => return Ok(Shown { state: if due == 0 { "settled" } else { "closing" }, url: None, amount_minor: due, currency }),
            _ if open.closing_at.is_some() || open.over_time() => "closing",
            Some("no_answer") => "failed",
            _ if open.url.is_some() => "ready",
            _ => "asked",
        };
        return Ok(Shown { state, url: open.url.filter(|_| state == "ready"), amount_minor: open.amount_minor, currency });
    }
    let last: Option<(String, bool)> =
        sqlx::query_as("SELECT p.state, l.url IS NOT NULL FROM billing.method_link l JOIN billing.payment p ON p.id = l.payment_id WHERE l.id = $1")
            .bind(link)
            .fetch_optional(&mut *db)
            .await?;
    let amount_minor = due(db, payer).await?;
    let state = match last {
        Some((state, _)) if state == "paid" && amount_minor <= 0 => "done",
        _ if amount_minor <= 0 => "settled",
        Some((state, false)) if state == "missed" => "failed",
        _ => "new",
    };
    Ok(Shown { state, url: None, amount_minor, currency })
}

/// Asks for a page for what is due now. The payer must be held. Nothing comes back when a page
/// is open already or another payment is on its way.
pub(crate) async fn begin(app: &App, tx: &mut PgConnection, payer: &Payer, link: Uuid, kind: &str, origin: &str) -> Result<Option<Ask>> {
    if let Some(open) = open(tx, payer.id).await? {
        let waited = Utc::now() - open.created_at > TimeDelta::minutes(1) || open.page_state.as_deref() == Some("no_answer");
        return if open.is_page() && (open.over_time() || (open.page_ref.is_none() && waited)) { next(tx, &open).await } else { Ok(None) };
    }
    if !payments::may_charge(tx, payer.id).await? {
        return Err(Error::conflict("The club does not take payments here yet. Ask your club how to pay."));
    }
    let stopped: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.pages_stopped WHERE club_id = $1 AND until > now())")
        .bind(payer.club_id)
        .fetch_one(&mut *tx)
        .await?;
    if stopped {
        return Err(Error::conflict("The club takes no payments here right now. Try again later, or ask your club how to pay."));
    }
    let amount_minor = due(tx, payer).await?;
    if amount_minor <= 0 {
        return Ok(None);
    }
    let account = provider_for(tx, payer.club_id, kind).await?;
    let id = Uuid::now_v7();
    let since: DateTime<Utc> = sqlx::query_scalar("SELECT created_at FROM billing.method_link WHERE id = $1").bind(link).fetch_one(&mut *tx).await?;
    let actor = json!({ "kind": "link", "id": link, "name": "The payer" });
    let new = payments::NewAsk {
        id,
        invoice: None,
        run_item: None,
        method: None,
        terminal: None,
        account: account.id,
        how: kind,
        amount: amount_minor,
        cause: "link",
        provider: &account.provider,
        actor: &actor,
    };
    let opened_at = match payments::save_new_payment(app, tx, payer, payments::Who::Payer { since: Some(since) }, &new).await? {
        payments::Saved::At(at) => at,
        payments::Saved::NotOurs(e) => return Err(e.into()),
        _ => return Ok(None),
    };
    sqlx::query(
        "UPDATE billing.method_link SET payment_id = $2, opened_at = coalesce(opened_at, now()),
           url = NULL, page_ref = NULL, page_state = NULL, asked_at = NULL, closing_at = NULL, gone_at = NULL, listed_at = NULL WHERE id = $1",
    )
    .bind(link)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    let page = PayPage {
        reference: id,
        amount_minor,
        currency: payer.currency.clone(),
        country: settings::club(tx, payer.club_id).await?.country,
        kind: kind.into(),
        return_url: format!("{origin}/pay"),
        opened_at,
        page_ref: None,
    };
    Ok(Some(question(tx, &account, "pay_page", id, What::PayPage(page)).await?))
}

/// The next thing to ask about a page. Only a provider that says twice that a page is closed
/// lets go of the payer, so there is always one until then. The payer must be held.
async fn next(tx: &mut PgConnection, open: &Open) -> Result<Option<Ask>> {
    let first: Option<Value> = sqlx::query_scalar("SELECT body FROM billing.provider_ask WHERE subject_id = $1 AND what = 'pay_page' ORDER BY id LIMIT 1")
        .bind(open.id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(first) = first else { return Ok(None) };
    let first: Ask = serde_json::from_value(first)?;
    let closing = open.closing_at.is_some() || open.over_time();
    sqlx::query("UPDATE billing.method_link SET asked_at = now(), closing_at = CASE WHEN $2 THEN coalesce(closing_at, now()) END WHERE payment_id = $1")
        .bind(open.id)
        .bind(closing)
        .execute(&mut *tx)
        .await?;
    let Some(page_ref) = &open.page_ref else {
        // The question may never have left. Asked again under its key, it gives the same page.
        return Ok((Utc::now() - open.created_at < KEYS_LAST).then_some(first));
    };
    let What::PayPage(page) = first.what else { return Ok(None) };
    let page = PayPage { page_ref: Some(page_ref.clone()), ..page };
    let account = payments::where_it_was_asked(tx, first.provider_account, open.id).await?;
    let close = closing && open.gone_at.is_none() && matches!(open.page_state.as_deref(), None | Some("open"));
    let (name, what) = if close { ("pay_page_close", What::PayPageClose(page)) } else { ("pay_page_state", What::PayPageState(page)) };
    Ok(Some(question(tx, &account, name, open.id, what).await?))
}

/// Asks about the page a payer has open, if any. With `close`, or when it asks for more than is owed, it is closed first. The browser of
/// whoever comes back from a page is not believed, so this is all that happens then too.
async fn look(app: &App, account: Uuid, close: bool, pause: TimeDelta) -> Result<Option<Uuid>> {
    let mut tx = app.pool.begin().await?;
    not_long(&mut tx).await?;
    let payer = hold(&mut tx, account).await?;
    let mut ask = None;
    if let Some(mut open) = open(&mut tx, account).await?.filter(Open::is_page) {
        let close = close || (open.closing_at.is_none() && open.asks_too_much(due(&mut tx, &payer).await?));
        if close {
            open.closing_at = open.closing_at.or_else(|| Some(Utc::now()));
        }
        if close || open.asked_at.is_none_or(|at| Utc::now() - at > pause) {
            ask = next(&mut tx, &open).await?;
        }
    }
    tx.commit().await?;
    match ask {
        Some(ask) => {
            let asked = ask.id;
            send(app, ask).await?;
            Ok(Some(asked))
        }
        None => Ok(None),
    }
}

/// What the page a payer has open asks for, or has just taken.
pub(super) async fn asks_for(db: &mut PgConnection, account: Uuid) -> Result<Option<i64>> {
    Ok(open(db, account).await?.filter(Open::is_page).map(|o| o.amount_minor))
}

/// The payer is back from the page. Whoever has the link can say so, so it asks only now and then.
pub(crate) async fn back(app: &App, account: Uuid) -> Result<()> {
    look(app, account, false, TimeDelta::seconds(5)).await.map(|_| ())
}

pub(super) async fn asked_by_staff(app: &App, account: Uuid) -> Result<()> {
    look(app, account, false, TimeDelta::zero()).await.map(|_| ())
}

/// Closes the page a payer has open, before staff take their money another way.
pub(super) async fn close(app: &App, account: Uuid) -> Result<()> {
    look(app, account, true, TimeDelta::zero()).await.map(|_| ())
}

/// How long whoever takes other money waits for the provider to close a page.
const CLOSES_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

/// Closes the page a payer has open and waits for the answer, as long as a request may. Says whether they have paid there.
pub(super) async fn close_and_hear(app: &App, account: Uuid) -> Result<bool> {
    let page = open(&mut *app.pool.acquire().await?, account).await?.filter(Open::is_page);
    let Some(page) = page else { return Ok(false) };
    let latest = tokio::time::Instant::now() + CLOSES_WITHIN;
    let latest = crate::asking::until().map_or(latest, |until| until.min(latest));
    let asked = look(app, account, true, TimeDelta::zero()).await?;
    loop {
        let (paid, answered): (bool, bool) = sqlx::query_as(
            "SELECT p.state = 'paid' OR l.page_state IS NOT DISTINCT FROM 'done', NOT EXISTS (SELECT 1 FROM billing.provider_ask WHERE id = $2 AND answered_at IS NULL)
             FROM billing.payment p JOIN billing.method_link l ON l.payment_id = p.id WHERE p.id = $1",
        )
        .bind(page.id)
        .bind(asked)
        .fetch_one(&app.pool)
        .await?;
        if paid || answered || tokio::time::Instant::now() >= latest {
            return Ok(paid);
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
}

/// A page a payment can still come from.
pub(super) struct NotOver {
    pub id: Uuid,
    pub amount_minor: i64,
    /// Nobody begins there any more, and what was begun before may still arrive.
    pub closed: bool,
    /// They have paid there.
    pub done: bool,
}

/// The page of a payer until it is certain how it ended.
pub(super) async fn not_over(db: &mut PgConnection, account: Uuid) -> Result<Option<NotOver>> {
    let page = open(db, account).await?.filter(Open::is_page);
    Ok(page.map(|o| NotOver { id: o.id, amount_minor: o.amount_minor, closed: o.gone_at.is_some(), done: o.page_state.as_deref() == Some("done") }))
}

/// Closes every page the payers of a club have open, and opens none for two hours. For handing the
/// club or some of its payers to another system, which may only happen once `payment` holds nothing
/// that is on its way: that takes half an hour at least. Safe to ask for again.
pub async fn close_all(app: &App, club: Uuid) -> Result<()> {
    settings::club(&mut *app.pool.acquire().await?, club).await?;
    let mut tx = app.pool.begin().await?;
    not_long(&mut tx).await?;
    sqlx::query(
        "INSERT INTO billing.pages_stopped (club_id, until) VALUES ($1, now() + interval '2 hours') ON CONFLICT (club_id) DO UPDATE SET until = excluded.until",
    )
    .bind(club)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let open: Vec<Uuid> =
        sqlx::query_scalar("SELECT account_id FROM billing.payment WHERE club_id = $1 AND cause = 'link' AND state IN ('sent', 'pending') ORDER BY id")
            .bind(club)
            .fetch_all(&app.pool)
            .await?;
    for account in open {
        if let Err(e) = close(app, account).await {
            tracing::error!(%account, error = %e, "a page to pay on could not be closed");
        }
    }
    Ok(())
}

/// Closes every page that asks for more than is still owed, follows all of them until it is known how they ended, and lists
/// those that take longer than a day.
pub async fn follow(app: &App) -> Result<()> {
    // The books say what is owed by now, so whatever made it less closes the page.
    let too_much = format!(
        "SELECT p.id, p.account_id FROM billing.payment p JOIN billing.method_link l ON l.payment_id = p.id JOIN billing.account a ON a.id = p.account_id
         WHERE p.cause = 'link' AND p.state = 'sent' AND l.closing_at IS NULL AND l.page_state IS DISTINCT FROM 'done' AND p.amount_minor > {} ORDER BY p.id",
        due_of_a()
    );
    let too_much: Vec<(Uuid, Uuid)> = sqlx::query_as(fixed(too_much)).fetch_all(&app.pool).await?;
    for (payment, account) in too_much {
        if let Err(e) = look(app, account, false, TimeDelta::zero()).await {
            tracing::error!(%payment, error = %e, "a page that asks for more than is owed could not be closed");
        }
    }
    let open: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT p.id, p.account_id FROM billing.payment p JOIN billing.method_link l ON l.payment_id = p.id
         WHERE p.cause = 'link' AND p.state IN ('sent', 'pending') AND (l.gone_at IS NULL OR l.gone_at < now() - make_interval(secs => $1))
           AND (l.asked_at IS NULL OR l.asked_at < now() - CASE WHEN l.page_state = 'done' THEN interval '1 hour' ELSE interval '4 minutes' END)
         ORDER BY l.asked_at NULLS FIRST LIMIT 500",
    )
    .bind(ASK_TWICE.num_seconds() as f64)
    .fetch_all(&app.pool)
    .await?;
    for (payment, account) in open {
        if let Err(e) = look(app, account, false, TimeDelta::zero()).await {
            tracing::error!(%payment, error = %e, "could not ask about a page to pay on");
        }
    }
    let late = "p.id = l.payment_id AND p.cause = 'link' AND p.state IN ('sent', 'pending') AND p.created_at < now() - interval '1 day'
      AND (l.listed_at IS NULL OR l.listed_at < now() - interval '1 day')";
    let open: Vec<Uuid> = sqlx::query_scalar(fixed(format!("SELECT DISTINCT p.id FROM billing.payment p JOIN billing.method_link l ON {late} ORDER BY p.id")))
        .fetch_all(&app.pool)
        .await?;
    let list = format!(
        "WITH late AS (UPDATE billing.method_link l SET listed_at = now() FROM billing.payment p WHERE p.id = $1 AND {late} RETURNING p.id, l.page_state)
         UPDATE billing.payment p SET version = p.version + 1, look = CASE WHEN p.found_ref IS NOT NULL THEN p.look WHEN late.page_state = 'done'
             THEN 'The provider says that this was paid on its page, and its notice has not come. Nothing else is charged. Look why at the provider, and have it send the notice again.'
             ELSE 'The provider has not said for a day how its page ended, so this may still be paid. Nothing else is charged. Look for it at the provider.' END
         FROM late WHERE p.id = late.id"
    );
    for id in open {
        let mut tx = app.pool.begin().await?;
        payments::held(&mut tx, id).await?;
        if sqlx::query(fixed(list.clone())).bind(id).execute(&mut *tx).await?.rows_affected() > 0 {
            failures::hangs(&mut tx, id).await?;
        }
        tx.commit().await?;
    }
    app.publish().await;
    Ok(())
}

/// Records what a provider said about a page.
pub(super) async fn heard(tx: &mut PgConnection, payment: Uuid, said: &Said) -> Result<()> {
    let (payer, pay) = payments::held(tx, payment).await?;
    if !matches!(pay.state.as_str(), "sent" | "pending") {
        // Paid is heard whatever was said before.
        return if matches!(said, Said::Charge(Outcome::Paid { .. })) { payments::charge_said(tx, payment, said).await } else { Ok(()) };
    }
    match said {
        Said::Charge(Outcome::Paid { .. }) => payments::charge_said(tx, payment, said).await,
        Said::Page { url, provider_ref } => {
            sqlx::query("UPDATE billing.method_link SET url = $2, page_ref = $3, page_state = 'open' WHERE payment_id = $1 AND page_ref IS NULL")
                .bind(payment)
                .bind(url)
                .bind(provider_ref)
                .execute(tx)
                .await?;
            Ok(())
        }
        // The provider refused to make a page. Asked for twice, the first answer may have given one.
        Said::Refused { why, .. } => {
            let page: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.method_link WHERE payment_id = $1 AND page_ref IS NOT NULL)")
                .bind(payment)
                .fetch_one(&mut *tx)
                .await?;
            if page { Ok(()) } else { over(tx, payment, why).await }
        }
        Said::Unknown { .. } => {
            sqlx::query("UPDATE billing.method_link SET page_state = 'no_answer' WHERE payment_id = $1 AND page_ref IS NULL").bind(payment).execute(tx).await?;
            Ok(())
        }
        Said::PageNow(PageNow::Done) => {
            sqlx::query("UPDATE billing.method_link SET page_state = 'done', gone_at = NULL WHERE payment_id = $1").bind(payment).execute(&mut *tx).await?;
            if pay.state == "sent" {
                sqlx::query("UPDATE billing.payment SET state = 'pending', version = version + 1 WHERE id = $1").bind(payment).execute(&mut *tx).await?;
                event(tx, &harbor(), "payment.pending", ("payment", payment), pay.version + 1, json!({ "account_id": payer.id })).await?;
            }
            Ok(())
        }
        Said::PageNow(now @ (PageNow::Open | PageNow::Paying)) => {
            sqlx::query("UPDATE billing.method_link SET page_state = $2, gone_at = NULL WHERE payment_id = $1 AND page_state IS DISTINCT FROM 'done'")
                .bind(payment)
                .bind(if *now == PageNow::Open { "open" } else { "paying" })
                .execute(tx)
                .await?;
            Ok(())
        }
        Said::PageNow(PageNow::Closed | PageNow::Ended) => {
            let gone_at: Option<DateTime<Utc>> = sqlx::query_scalar(
                "UPDATE billing.method_link SET gone_at = coalesce(gone_at, now()), closing_at = coalesce(closing_at, now()) WHERE payment_id = $1 AND page_state IS DISTINCT FROM 'done' RETURNING gone_at",
            )
            .bind(payment)
            .fetch_optional(&mut *tx)
            .await?;
            match gone_at {
                Some(at) if Utc::now() - at >= ASK_TWICE => over(tx, payment, "The page was closed without paying. Nothing was taken.").await,
                _ => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

/// Lets go of a payer nobody took money from. One that somebody found at the provider goes on waiting.
async fn over(tx: &mut PgConnection, payment: Uuid, why: &str) -> Result<()> {
    sqlx::query(
        "UPDATE billing.payment SET state = 'missed', decline_text = $2, look = NULL, settled_at = now(), version = version + 1 WHERE id = $1 AND state IN ('sent', 'unknown', 'pending') AND found_ref IS NULL",
    )
    .bind(payment)
    .bind(why)
    .execute(tx)
    .await?;
    Ok(())
}

/// A second payment on one page. It counts, so that the money can be given back.
pub(super) async fn paid_again(tx: &mut PgConnection, payer: &Payer, pay: &Pay, provider_ref: &str, amount_minor: i64, currency: &str) -> Result<()> {
    if currency != pay.currency || amount_minor <= 0 {
        let what = format!("The provider took something else on the same page, as {provider_ref}. Look at the provider, and give it back there.");
        return payments::note(tx, pay.id, Some(&what)).await;
    }
    let id = Uuid::now_v7();
    let new = sqlx::query(
        "INSERT INTO billing.payment (id, club_id, account_id, provider_account_id, how, amount_minor, taken_minor, currency, state, cause, provider, provider_ref, look, settled_at, actor)
         SELECT $1, club_id, account_id, provider_account_id, how, $3, $3, currency, 'paid', 'link', provider, $4, $5, now(), actor FROM billing.payment WHERE id = $2
         ON CONFLICT (provider, provider_ref) DO NOTHING",
    )
    .bind(id)
    .bind(pay.id)
    .bind(amount_minor)
    .bind(provider_ref)
    .bind(payments::TWICE_ON_PAGE)
    .execute(&mut *tx)
    .await?;
    if new.rows_affected() == 0 {
        return Ok(());
    }
    let club = settings::club(tx, pay.club_id).await?;
    let second = Pay { id, invoice_id: None, amount_minor, taken_minor: Some(amount_minor), provider_ref: Some(provider_ref.into()), ..pay.clone() };
    let actor = provider_said(tx, pay.provider_account_id).await?;
    payments::took(tx, &club, payer, &second, amount_minor, &actor).await?;
    let about = json!({ "amount_minor": amount_minor, "currency": currency, "with_id": pay.id });
    audit(tx, &actor, "payment.paid", ("payment", id), payer.person_id, None, Some(about)).await?;
    event(tx, &actor, "payment.paid", ("payment", id), 1, json!({ "account_id": payer.id })).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LetGo {
    /// Whoever lets go has looked in the provider's own records and found no payment.
    pub looked_there: bool,
    /// What they found there.
    pub reason: String,
    /// When the provider took something else than it was asked for, such as another currency: it was given back there.
    #[serde(default)]
    pub given_back: bool,
    /// The card reader was asked again just now and gave no answer, and they let go all the same.
    #[serde(default)]
    pub no_answer: bool,
    /// Notices came in that Harbor can't read, and one could be about this payment. They looked it up at the provider and let go all the same.
    #[serde(default)]
    pub despite_unread: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct FoundThere {
    /// The provider's own number for the payment. None when it turned out to be another one.
    pub provider_ref: Option<String>,
    /// How they know.
    pub reason: String,
}

pub(super) const LET_GO: &str = "Somebody looked at the provider and let go of it.";

async fn may_let_go(tx: &mut PgConnection, pay: &Pay) -> Result<()> {
    let page: Option<(Option<String>, Option<DateTime<Utc>>)> =
        sqlx::query_as("SELECT page_state, listed_at FROM billing.method_link WHERE payment_id = $1").bind(pay.id).fetch_optional(&mut *tx).await?;
    let Some((page_state, listed_at)) = page.filter(|_| matches!(pay.state.as_str(), "sent" | "unknown" | "pending")) else {
        return Err(Error::conflict("Nothing waits for this payment."));
    };
    // One that is unknown was paid in another currency, and is given back at the provider.
    if pay.state != "unknown" && page_state.as_deref() == Some("done") {
        return Err(Error::conflict("The provider says that this was paid. Have it send its notice again."));
    }
    if pay.state != "unknown" && listed_at.is_none() {
        return Err(Error::conflict("Harbor still asks the provider about this. A person can let go of it after a day."));
    }
    Ok(())
}

/// Asks the card reader what became of a payment, and says why that is no payment to let go of.
async fn ask_reader(app: &App, id: Uuid) -> Result<Option<String>> {
    let said = payments::reader_says(app, id).await?;
    match said.as_deref() {
        Some("begun") => Err(Error::conflict("Somebody is still at the card reader. Wait until it is done.")),
        Some("paid" | "pending") => Err(Error::conflict("The card reader says that this was paid. Open the payment again to see what it took.")),
        Some("declined") => Err(Error::conflict("The card reader says that this was refused. Nothing waits for it any more.")),
        _ => Ok(said),
    }
}

/// Stop waiting for a payment, after looking in the provider's own records. Until then nothing else is charged. It is possible after two days without an answer, or after 20 hours for a stored way to pay at Adyen, after ten days for a bank payment on its way, after a day for a page to pay on, and without that wait when a card reader says that it does not know the payment. In every case five minutes have to pass after the last question to the provider, or two hours at most when a question waits to be asked again. A card reader is asked once more at that moment. Nothing is charged from the payer by itself after that until somebody allows it.
#[utoipa::path(post, path = "/v1/payments/{id}/let-go", operation_id = "letGoOfPayment", tag = "Billing", params(("id" = Uuid, Path)), request_body = LetGo,
    responses((status = 200, body = Payment), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn let_go(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<LetGo>) -> Result<Json<Payment>> {
    caller.need_any(&["billing.refund"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut tx = app.pool.begin().await?;
    let (_, pay) = payments::held(&mut tx, id).await?;
    tx.commit().await?;
    caller.need_of("billing.refund", pay.club_id, "payment")?;
    if !body.looked_there {
        return Err(Error::invalid("looked_there", "Look for this payment at the provider first. If it was paid there, letting go could charge them twice."));
    }
    let found = super::invoices::reason(&body.reason)?;
    if let Some(number) = pay.found_ref.as_ref().filter(|_| waits(&pay)) {
        return Err(Error::conflict(format!("Somebody found this at the provider as {number}. Say first that it was another payment.")));
    }
    if !payments::record_all_that_waits(&app, &pay).await? {
        return Err(Error::conflict(payments::NOT_WRITTEN_DOWN));
    }
    let at_reader = pay.terminal_id.is_some() && matches!(pay.state.as_str(), "sent" | "unknown") && !pay.took_other();
    let reader = if at_reader { ask_reader(&app, id).await? } else { None };

    let mut tx = app.pool.begin().await?;
    not_long(&mut tx).await?;
    let (payer, pay) = payments::held(&mut tx, id).await?;
    if pay.found_ref.is_some() && waits(&pay) {
        return Err(Error::conflict("Somebody else has found this payment at the provider meanwhile."));
    }
    let waits = payments::unclear(&app, &mut tx, id).await?;
    payments::past_unread(&mut tx, &caller, payer.person_id, waits, body.despite_unread).await?;
    let (look, provider): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT look, provider FROM billing.payment WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
    if pay.took_other() && !body.given_back {
        return Err(Error::conflict("The provider took money for this. Give it back there first, and then say so here."));
    }
    let why = if pay.took_other() { format!("{} It was given back at the provider.", look.as_deref().unwrap_or_default()) } else { LET_GO.into() };
    if pay.cause == "link" {
        may_let_go(&mut tx, &pay).await?;
        over(&mut tx, id, &why).await?;
        failures::note(&mut tx, &pay, failures::Heard { kind: "declined", code: failures::LET_GO, answer_by: None }).await?;
    } else {
        let ago = Utc::now() - pay.created_at;
        let asks_for = payments::asks_for(provider.as_deref(), pay.terminal_id.is_some());
        let still = match pay.state.as_str() {
            "sent" | "unknown" if pay.took_other() || look.as_deref() == Some(payments::READER_LOST_IT) || ago >= asks_for => None,
            "sent" | "unknown" if asks_for < payments::NO_ANSWER => {
                Some("Harbor still asks the provider about this. A person can let go of it after 20 hours.")
            }
            "sent" | "unknown" => Some("Harbor still asks the provider about this. A person can let go of it after two days."),
            "pending" if ago >= payments::ON_ITS_WAY_AT_MOST => None,
            "pending" => Some("The bank is still working on this, and Harbor waits to hear how it ends. A person can let go of it after ten days."),
            _ => Some("Nothing waits for this payment."),
        };
        if let Some(still) = still {
            return Err(Error::conflict(still));
        }
        if at_reader && reader.is_none() && !body.no_answer {
            return Err(Error::invalid(
                "no_answer",
                "The card reader gives no answer at the moment, so only the provider's own records can say whether this was paid. Ask again later, or confirm that you looked there.",
            ));
        }
        if let Some(why) = payments::stop_unless_asked(&app, id).await? {
            return Err(Error::conflict(why));
        }
        let club = settings::club(&mut tx, pay.club_id).await?;
        payments::not_taken(&mut tx, &club, &pay, &why, failures::LET_GO).await?;
    }
    let reader = at_reader.then(|| reader.unwrap_or_else(|| "no_answer".into()));
    let what = json!({ "looked_there": true, "reader": reader, "given_back": pay.took_other(), "club_id": pay.club_id, "reason": found, "amount_minor": pay.amount_minor, "currency": pay.currency });
    audit(&mut tx, &caller.actor(), "payment.let_go", ("payment", id), payer.person_id, None, Some(what)).await?;
    event(&mut tx, &caller.actor(), "payment.let_go", ("payment", id), pay.version + 1, json!({ "account_id": payer.id })).await?;
    payments::stop_what_is_wrong(&app, &mut tx, Some(payer.id)).await?;
    let payment = payments::one(&mut tx, id).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(Json(payment))
}

fn waits(pay: &Pay) -> bool {
    matches!(pay.state.as_str(), "sent" | "unknown" | "pending")
}

/// Say that a payment without an answer is there at the provider, with the provider's number for it. Harbor goes on waiting for the notice, keeps the payment on the list, and charges nothing else meanwhile. Without a number, take that back.
#[utoipa::path(post, path = "/v1/payments/{id}/found", operation_id = "foundPaymentAtProvider", tag = "Billing", params(("id" = Uuid, Path)), request_body = FoundThere,
    responses((status = 200, body = Payment), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn found(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<FoundThere>) -> Result<Json<Payment>> {
    caller.need_any(&["billing.refund"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut tx = app.pool.begin().await?;
    not_long(&mut tx).await?;
    let (payer, pay) = payments::held(&mut tx, id).await?;
    caller.need_of("billing.refund", pay.club_id, "payment")?;
    let reason = super::invoices::reason(&body.reason)?;
    if !waits(&pay) {
        return Err(Error::conflict("Nothing waits for this payment."));
    }
    if pay.took_other() {
        return Err(Error::conflict("The provider has said already what it took for this."));
    }
    let number = body.provider_ref.as_deref().map(str::trim);
    if number.is_some_and(|n| n.is_empty() || n.len() > 100 || n.contains(char::is_whitespace)) {
        return Err(Error::invalid("provider_ref", "Copy the number of the payment from the provider."));
    }
    let of_another: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.payment o JOIN billing.payment p ON p.id = $1 AND o.provider = p.provider WHERE o.id <> p.id AND $2 IN (o.provider_ref, o.found_ref))
           OR EXISTS (SELECT 1 FROM billing.old_payment o JOIN billing.payment p ON p.id = $1 AND o.provider = p.provider WHERE o.payment_ref = $2)",
    )
    .bind(id)
    .bind(number)
    .fetch_one(&mut *tx)
    .await?;
    if of_another {
        return Err(Error::invalid("provider_ref", "Harbor knows this number from another payment. Look again which one belongs to this."));
    }
    if pay.found_ref.as_deref() != number {
        let look = number.map_or_else(
            || if pay.cause == "link" { payments::NOBODY_KNOWS } else { payments::NOT_THIS_ONE }.to_string(),
            |n| format!("Somebody found this at the provider as {n}. Harbor waits for the provider's notice, and charges nothing else until then. Have the provider send the notice again."),
        );
        sqlx::query("UPDATE billing.payment SET found_ref = $2, look = $3, version = version + 1 WHERE id = $1")
            .bind(id)
            .bind(number)
            .bind(look)
            .execute(&mut *tx)
            .await?;
        let action = if number.is_some() { "payment.found_there" } else { "payment.not_found_there" };
        let what = json!({ "provider_ref": number.or(pay.found_ref.as_deref()), "club_id": pay.club_id, "reason": reason, "amount_minor": pay.amount_minor, "currency": pay.currency });
        audit(&mut tx, &caller.actor(), action, ("payment", id), payer.person_id, None, Some(what)).await?;
        event(&mut tx, &caller.actor(), action, ("payment", id), pay.version + 1, json!({ "account_id": payer.id })).await?;
    }
    let payment = payments::one(&mut tx, id).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(Json(payment))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PretendToPay {
    /// Whether the pretend bank says yes.
    pub paid: bool,
}

/// Finish the demo provider's pretend page for paying. It sends the same signed notice a real provider would.
#[utoipa::path(post, path = "/v1/payments/{id}/pretend", operation_id = "pretendToPay", tag = "Billing", params(("id" = Uuid, Path)), request_body = PretendToPay,
    responses((status = 200, body = Payment), (status = 409, body = Problem)))]
pub async fn pretend(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<PretendToPay>) -> Result<Json<Payment>> {
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    let mut db = app.pool.acquire().await?;
    let Payment { row, .. } = payments::one(&mut db, id).await?;
    caller.need_of("billing.write", row.club_id, "payment")?;
    let account: Option<Uuid> = sqlx::query_scalar("SELECT provider_account_id FROM billing.payment WHERE id = $1 AND provider = 'demo' AND cause = 'link'")
        .bind(id)
        .fetch_optional(&mut *db)
        .await?
        .flatten();
    let open = open(&mut db, row.account_id).await?;
    drop(db);
    let Some(account) = account else {
        return Err(Error::conflict("Only the demo provider has a pretend page."));
    };
    if open.is_none_or(|o| o.id != id || o.closing_at.is_some()) {
        return Err(Error::conflict("This page is closed. Open your link again."));
    }
    let provider_ref = format!("demo_{}", id.simple());
    let outcome = if body.paid {
        Outcome::Paid { provider_ref: provider_ref.clone(), amount_minor: row.amount_minor, currency: row.currency }
    } else {
        Outcome::Declined {
            provider_ref: Some(provider_ref.clone()),
            code: "insufficient_funds".into(),
            text: "There was not enough money in the account.".into(),
        }
    };
    let name = if body.paid { "paid".to_string() } else { Uuid::now_v7().to_string() };
    let about = About::Charge { reference: Some(id), provider_ref, outcome };
    let notice = Notice { id: format!("page_{}_{name}", id.simple()), kind: "page".into(), about, seen: Default::default() };
    payments::pretend_notice(&app, account, &notice).await?;
    Ok(Json(payments::one(&mut *app.pool.acquire().await?, id).await?))
}
