//! Whether this database was put back to an earlier state, or came from another install. Then it does not know who has paid
//! since, so Harbor charges nobody by itself until a person has compared the payments and says so.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use futures_util::{StreamExt, TryStreamExt, stream};
use harbor_core::money;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::provider::What;
use super::{harbor, on_record};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result};

pub const STOPPED: &str = "The database was restored to an earlier time, so Harbor does not charge this by itself. Nothing was taken.";
pub const FOR_MEMBERS: &str = "The club can't take payments online at the moment. Nothing was charged.";
const ASKED_BEFORE: &str = "The database was restored to an earlier time, so Harbor only asks what became of this and does not ask for it again.";
const FIRST_RESUME: &str =
    "The database was put back to an earlier state. Compare the payments with your payment provider first, and then resume billing on the Billing page.";
const ALARM: &str = "The database was put back to an earlier state, so Harbor charges nobody by itself. Open Billing, compare the payments with your payment provider, and then resume.";

/// What a server knows about the install it belongs to.
#[derive(Default)]
pub struct Home {
    /// A fingerprint of the install's own id, which is never shown or logged.
    id: Option<String>,
    from_snapshot: bool,
}

impl Home {
    pub fn new(id: Option<&str>, from_snapshot: bool) -> Self {
        let id = id.filter(|id| !id.is_empty()).map(|id| hex::encode(Sha256::digest(format!("harbor install {id}"))));
        Self { id, from_snapshot }
    }

    pub fn from_env() -> Arc<Self> {
        let said = |name| std::env::var(name).unwrap_or_default();
        Arc::new(Self::new(Some(&said("HARBOR_INSTALL_ID")), !said("HARBOR_FROM_SNAPSHOT").is_empty()))
    }
}

/// A copy of the demo and invented people pay nothing.
fn watched(app: &App) -> bool {
    app.place.is_none() && app.team.as_ref().is_none_or(|t| !t.invents())
}

pub(crate) async fn is_put_back(db: &mut PgConnection) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT billing.is_put_back()").fetch_one(db).await?)
}

/// Whether nobody has resumed yet. Notices here that the database came from another install, without looking at any file.
pub(crate) async fn stands(app: &App) -> Result<bool> {
    if !watched(app) {
        return Ok(false);
    }
    let (install, older, open): (Option<String>, bool, bool) =
        sqlx::query_as("SELECT install, older, billing.is_put_back() FROM billing.home").fetch_one(&app.pool).await?;
    if app.home.id.is_none() || install == app.home.id {
        return Ok(open);
    }
    if install.is_some() || (older && app.home.from_snapshot) {
        found(app, "elsewhere", None).await?;
        return Ok(true);
    }
    sqlx::query("UPDATE billing.home SET install = $1 WHERE install IS NULL").bind(&app.home.id).execute(&app.pool).await?;
    Ok(open)
}

/// The same, and looks in the files of every club as well.
pub async fn look(app: &App) -> Result<bool> {
    if !watched(app) || stands(app).await? {
        return is_put_back(&mut *app.pool.acquire().await?).await;
    }
    let clubs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM platform.club c WHERE EXISTS (SELECT 1 FROM billing.provider_account WHERE club_id = c.id) OR EXISTS (SELECT 1 FROM billing.on_record WHERE club_id = c.id) ORDER BY id",
    )
    .fetch_all(&app.pool)
    .await?;
    let unknown = stream::iter(clubs).map(|club| on_record::unknown(app, club)).buffer_unordered(8).try_any(|unknown| async move { unknown }).await?;
    if unknown {
        found(app, "older", None).await?;
    }
    Ok(unknown)
}

/// Writes down that the database was put back, once, and tells somebody. `asking` is a payment that was saved just now.
pub(super) async fn found(app: &App, why: &'static str, asking: Option<Uuid>) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    if why == "elsewhere" {
        // Of several servers that see it at once, one writes it down.
        let moved = sqlx::query("UPDATE billing.home SET install = $1 WHERE install IS DISTINCT FROM $1").bind(&app.home.id).execute(&mut *tx).await?;
        if moved.rows_affected() == 0 {
            return Ok(());
        }
    }
    let id = Uuid::now_v7();
    let new = sqlx::query(
        "INSERT INTO billing.put_back (id, why, knows_until) VALUES ($1, $2, (SELECT max(created_at) FROM billing.payment WHERE id IS DISTINCT FROM $3)) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(why)
    .bind(asking)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if new {
        audit(&mut tx, &harbor(), "billing.put_back", ("put_back", id), None, None, Some(json!({ "why": why }))).await?;
        event(&mut tx, &harbor(), "billing.put_back", ("put_back", id), 1, json!({})).await?;
    }
    tx.commit().await?;
    if new {
        tracing::error!(alarm = "billing_stopped", why, team = ?app.team_id(), "{ALARM}");
    }
    Ok(())
}

/// Whether a question about money may leave now.
pub(super) enum Way {
    Leaves,
    /// It may have been asked before the restore, so it is only looked for.
    Looks(&'static str),
    Stays(&'static str),
}

/// Every question passes here before it leaves. What asks for a payment is written down beside the database first. When that
/// cannot be done, this fails and nothing leaves.
pub(super) async fn way(app: &App, what: &What) -> Result<Way> {
    let payment = match what {
        What::Charge(c) => c.reference,
        What::DeskCharge(d) => d.charge.reference,
        What::PayPage(p) => p.reference,
        _ => return Ok(Way::Leaves),
    };
    if !watched(app) {
        return Ok(Way::Leaves);
    }
    let (club, cause, staff, fresh): (Uuid, String, bool, bool) = sqlx::query_as(
        "SELECT p.club_id, p.cause, p.actor ->> 'kind' = 'staff' AND p.cause IN ('staff', 'desk'),
           p.created_at > now() - interval '10 minutes' AND (SELECT count(*) FROM billing.provider_ask WHERE subject_id = p.id) <= 1
         FROM billing.payment p WHERE p.id = $1",
    )
    .bind(payment)
    .fetch_one(&app.pool)
    .await?;
    let mut stopped = stands(app).await?;
    // The runs keep a record of their own.
    if cause != "run" && !on_record::ask_beside(app, club, payment, stopped).await? {
        found(app, "older", Some(payment)).await?;
        stopped = true;
        on_record::ask_beside(app, club, payment, true).await?;
    }
    Ok(match (stopped, fresh) {
        (false, _) => Way::Leaves,
        (true, false) => Way::Looks(ASKED_BEFORE),
        (true, true) if staff => Way::Leaves,
        (true, true) => Way::Stays(STOPPED),
    })
}

/// Whether whoever asks for this charge has to wait for a person to resume. Staff who take a payment themselves do not.
pub(super) async fn holds(db: &mut PgConnection, cause: &str, actor: &Value) -> Result<bool> {
    Ok(!(cause == "staff" && actor["kind"] == "staff") && is_put_back(db).await?)
}

/// Somebody put the database back together with its files, where nothing else can notice it. True when nobody had said so yet.
pub async fn restored(app: &App) -> Result<bool> {
    let before = is_put_back(&mut *app.pool.acquire().await?).await?;
    found(app, "restored", None).await?;
    Ok(!before)
}

/// Staff can take a payment while the database stands, once they have read that an earlier one may be missing. A key cannot.
pub(crate) async fn warn(db: &mut PgConnection, caller: &Caller, account: Uuid, despite: bool) -> Result<()> {
    if despite && caller.person().is_ok() || !is_put_back(db).await? {
        return Ok(());
    }
    caller
        .person()
        .map_err(|_| Error::conflict("The database was put back to an earlier state. Until somebody has compared the payments, only a person can take one."))?;
    let last: Option<(i64, String, NaiveDate)> = sqlx::query_as(
        "SELECT p.amount_minor, p.currency::text, (p.created_at AT TIME ZONE c.time_zone)::date FROM billing.payment p JOIN platform.club c ON c.id = p.club_id
         WHERE p.account_id = $1 AND p.state = 'paid' ORDER BY p.created_at DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(db)
    .await?;
    let known = match last {
        Some((minor, currency, on)) => {
            format!("The last payment Harbor knows of is {} {currency} on {}", money::format(minor, &currency), on.format("%B %-d, %Y"))
        }
        None => "Harbor knows of no payment from them".into(),
    };
    Err(Error::invalid(
        "despite_restore",
        format!(
            "The database was put back to an earlier state, so they may already have made an earlier payment that is missing here. {known}. Ask them first. Nothing was taken."
        ),
    ))
}

/// Refuses what only a person may decide to begin again.
pub(super) async fn first_resume(db: &mut PgConnection) -> Result<()> {
    if is_put_back(db).await? { Err(Error::conflict(FIRST_RESUME)) } else { Ok(()) }
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PutBack {
    pub id: Uuid,
    /// `older` when payments or billing runs are missing that Harbor asked for, `elsewhere` when the database came from another install, or `restored` when somebody said so with `harbor restored`.
    pub why: String,
    pub found_at: DateTime<Utc>,
    /// The newest payment in the restored database. Compare every payment since then with the payment provider.
    pub knows_until: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
pub struct PutBackNow {
    /// Empty unless the database was restored and nobody has resumed yet. Until then Harbor charges nobody by itself.
    pub put_back: Option<PutBack>,
}

async fn now(db: &mut PgConnection) -> Result<PutBackNow> {
    let put_back = sqlx::query_as("SELECT id, why, found_at, knows_until FROM billing.put_back WHERE resumed_at IS NULL").fetch_optional(db).await?;
    Ok(PutBackNow { put_back })
}

/// Whether the database was restored to an earlier time and Harbor waits for a person before it charges anybody by itself.
#[utoipa::path(get, path = "/v1/billing/put-back", operation_id = "getPutBack", tag = "Billing", responses((status = 200, body = PutBackNow), (status = 403, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<PutBackNow>> {
    caller.need_any(&["billing.read", "billing.write", "accounts.read", "desk.use"])?;
    Ok(Json(now(&mut *app.pool.acquire().await?).await?))
}

/// Let Harbor charge by itself again after a restore. Only a person who just signed in can, once the payments are compared.
#[utoipa::path(post, path = "/v1/billing/put-back/{id}/go-on", operation_id = "goOnAfterRestore", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = PutBackNow), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn go_on(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.need("billing.write")?;
    caller.proved_person()?;
    let mut change = begin_change!(app, caller, headers, (), &format!("POST /v1/billing/put-back/{id}/go-on"));
    let tx = &mut change.tx;
    let open: Option<bool> =
        sqlx::query_scalar("SELECT resumed_at IS NULL FROM billing.put_back WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?;
    if open.ok_or_else(|| Error::not_found("restore"))? {
        let actor = caller.actor();
        sqlx::query("UPDATE billing.put_back SET resumed_at = now(), resumed_by = $2 WHERE id = $1").bind(id).bind(&actor).execute(&mut **tx).await?;
        on_record::begin_anew(tx).await?;
        audit(tx, &actor, "billing.resumed", ("put_back", id), None, None, None).await?;
        event(tx, &actor, "billing.resumed", ("put_back", id), 2, json!({})).await?;
    }
    let answer = Answer::unversioned(StatusCode::OK, &now(tx).await?)?;
    let answer = change.finish(&app, answer).await?;
    // Runs that were in the middle go on as they were.
    app.start(Job::Follow).await?;
    Ok(answer)
}
