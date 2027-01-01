//! Whether this database was put back to an earlier state, or came from another install. Then it does not know who has paid
//! since, so Harbor charges nobody by itself until a person has compared the payments and says so.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use futures_util::{StreamExt, TryStreamExt, stream};
use harbor_core::money;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::lost::{self, LostPayment};
use super::provider::{self, What};
use super::{harbor, on_record};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, Sent, audit, begin_change, event};
use crate::error::{Error, Problem, Result};

pub const STOPPED: &str = "The database was restored to an earlier time, so Harbor does not charge this by itself. Nothing was taken.";
const NOT_BACK: &str = "The database was restored to an earlier time, so an earlier refund of this payment may be missing. Look at the payment before you try again. Nothing was given back.";
pub const FOR_MEMBERS: &str = "The club can't take payments online at the moment. Nothing was charged.";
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
pub(super) fn watched(app: &App) -> bool {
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
    /// Only to find what is there already, so nothing can move.
    Finds,
    Stays(&'static str),
}

/// Every question passes here before it leaves. What asks for a payment or a refund is written down beside the database first. When that
/// cannot be done, this fails and nothing leaves.
pub(super) async fn way(app: &App, what: &What) -> Result<Way> {
    let payment = match what {
        What::Charge(c) => c.reference,
        What::DeskCharge(d) => d.charge.reference,
        What::PayPage(p) => p.reference,
        What::Refund(r) | What::RefundState(r) => return way_back(app, r.reference, what.moves_money()).await,
        _ => return Ok(Way::Leaves),
    };
    if !watched(app) {
        return Ok(Way::Leaves);
    }
    let (club, cause, staff, fresh, waits): (Uuid, String, bool, bool, bool) = sqlx::query_as(
        "SELECT p.club_id, p.cause, p.actor ->> 'kind' = 'staff' AND p.cause IN ('staff', 'desk'),
           p.created_at > now() - interval '10 minutes' AND (SELECT count(*) FROM billing.provider_ask WHERE subject_id = p.id) <= 1, billing.may_have_paid(p.account_id)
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
    // What a person asked for a while ago is not sent again behind their back.
    Ok(if !(stopped || waits) || (staff && fresh) { Way::Leaves } else { Way::Stays(STOPPED) })
}

/// The same for a refund. One that a person asks for leaves when they could read before that an earlier one may be missing.
async fn way_back(app: &App, refund: Uuid, first: bool) -> Result<Way> {
    if !watched(app) {
        return Ok(Way::Leaves);
    }
    let (club, staff, knew, lost): (Uuid, bool, bool, bool) = sqlx::query_as(
        "SELECT p.club_id, r.actor ->> 'kind' = 'staff' AND r.created_at > now() - interval '10 minutes' AND (SELECT count(*) FROM billing.provider_ask WHERE subject_id = r.id) <= 1,
           billing.is_put_back(), billing.may_be_given_back(p.id)
         FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE r.id = $1",
    )
    .bind(refund)
    .fetch_one(&app.pool)
    .await?;
    let mut stopped = stands(app).await?;
    if !first {
        return Ok(if stopped || lost { Way::Finds } else { Way::Leaves });
    }
    if !on_record::ask_beside(app, club, refund, stopped).await? {
        found(app, "older", None).await?;
        stopped = true;
        on_record::ask_beside(app, club, refund, true).await?;
    }
    Ok(if !(stopped || lost) || (staff && (knew || lost)) { Way::Leaves } else { Way::Stays(NOT_BACK) })
}

/// Whether the payer is charged nothing now: until a person resumes, and then until it is known what became of an earlier payment.
pub(crate) async fn waits(db: &mut PgConnection, payer: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT billing.is_put_back() OR billing.may_have_paid($1)").bind(payer).fetch_one(db).await?)
}

/// The same for whoever asks for this charge. Staff who take a payment themselves do not wait.
pub(super) async fn holds(db: &mut PgConnection, payer: Uuid, cause: &str, actor: &Value) -> Result<bool> {
    Ok(!(cause == "staff" && actor["kind"] == "staff") && waits(db, payer).await?)
}

/// Somebody put the database back together with its files, where nothing else can notice it. True when nobody had said so yet.
pub async fn restored(app: &App) -> Result<bool> {
    let before = is_put_back(&mut *app.pool.acquire().await?).await?;
    found(app, "restored", None).await?;
    Ok(!before)
}

/// Staff can take a payment while the database stands, once they have read that an earlier one may be missing. A key cannot.
pub(crate) async fn warn(db: &mut PgConnection, caller: &Caller, account: Uuid, despite: bool) -> Result<()> {
    if despite && caller.person().is_ok() || !waits(db, account).await? {
        return Ok(());
    }
    caller
        .person()
        .map_err(|_| Error::conflict("The database was put back to an earlier state. Until somebody has compared the payments, only a person can take one."))?;
    let lost: Option<(i64, String, NaiveDate)> = sqlx::query_as(
        "SELECT l.amount_minor, l.currency::text, (l.asked_at AT TIME ZONE c.time_zone)::date FROM billing.lost_payment l JOIN platform.club c ON c.id = l.club_id
         WHERE l.account_id = $1 AND l.state IN ('not_known', 'paid') ORDER BY l.asked_at DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&mut *db)
    .await?;
    if let Some((minor, currency, on)) = lost {
        return Err(Error::invalid(
            "despite_restore",
            format!(
                "Harbor asked for {} {currency} on {} and doesn't know yet whether it was paid. Look at Billing or ask them first. Nothing was taken.",
                money::format(minor, &currency),
                on.format("%B %-d, %Y")
            ),
        ));
    }
    let back: Option<(i64, String, NaiveDate)> = sqlx::query_as(
        "SELECT l.amount_minor, l.currency::text, (l.asked_at AT TIME ZONE c.time_zone)::date FROM billing.lost_refund l JOIN platform.club c ON c.id = l.club_id
         WHERE l.account_id = $1 AND l.state IN ('not_known', 'given_back') AND NOT billing.is_put_back() ORDER BY l.asked_at DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&mut *db)
    .await?;
    if let Some((minor, currency, on)) = back {
        return Err(Error::invalid(
            "despite_restore",
            format!(
                "A refund of {} {currency} from {} is not recorded yet, so what they owe may not be right. Look at Billing first. Nothing was taken.",
                money::format(minor, &currency),
                on.format("%B %-d, %Y")
            ),
        ));
    }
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

/// A person can give a payment back while the database stands, and while a refund of it has no answer, once they have read that an
/// earlier one may be missing. `payment` is held.
pub(super) async fn warn_back(db: &mut PgConnection, payment: Uuid, despite: bool) -> Result<()> {
    if despite {
        return Ok(());
    }
    let lost: Option<(i64, String, NaiveDate, String)> = sqlx::query_as(
        "SELECT l.amount_minor, l.currency::text, (l.asked_at AT TIME ZONE c.time_zone)::date, l.state FROM billing.lost_refund l JOIN platform.club c ON c.id = l.club_id
         WHERE l.payment_id = $1 AND l.state IN ('not_known', 'given_back') ORDER BY l.asked_at DESC LIMIT 1",
    )
    .bind(payment)
    .fetch_optional(&mut *db)
    .await?;
    if let Some((minor, currency, on, state)) = lost {
        let (amount, on) = (money::format(minor, &currency), on.format("%B %-d, %Y"));
        let what = if state == "given_back" {
            format!("The provider gave back {amount} {currency} of this payment on {on}, and that is not recorded here yet.")
        } else {
            format!("Harbor asked for a refund of {amount} {currency} of this payment on {on} and doesn't know yet whether it went out.")
        };
        return Err(Error::invalid("despite_restore", format!("{what} Look at Billing first. Nothing was given back now.")));
    }
    let may: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.put_back b, billing.payment p WHERE b.resumed_at IS NULL AND p.id = $1 AND p.created_at < b.found_at)",
    )
    .bind(payment)
    .fetch_one(db)
    .await?;
    if may {
        return Err(Error::invalid(
            "despite_restore",
            "The database was put back to an earlier state, so an earlier refund of this payment may be missing here. Look at the payment at the provider, or ask them first. Nothing was given back.",
        ));
    }
    Ok(())
}

/// The same for a sale that somebody brings back to the desk.
pub(crate) async fn warn_return(db: &mut PgConnection, sale: Uuid) -> Result<()> {
    let may: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.put_back b, desk.sale s WHERE b.resumed_at IS NULL AND s.id = $1 AND s.created_at < b.found_at)",
    )
    .bind(sale)
    .fetch_one(db)
    .await?;
    if may { Err(Error::invalid("despite_restore", "Harbor was restored from a backup. This sale may already have been returned.")) } else { Ok(()) }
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
    /// Whether Harbor has read its own files and every list a provider has. Before that nobody can resume.
    #[sqlx(skip)]
    pub complete: bool,
    /// Why the list is not complete yet.
    #[sqlx(skip)]
    pub trouble: Option<String>,
    /// The list of payments misses nothing from this moment on. Empty when it misses nothing at all.
    #[sqlx(skip)]
    pub complete_from: Option<DateTime<Utc>>,
    /// The backup is older than the list is complete, so whoever resumes has to say that they compared that time themselves.
    #[sqlx(skip)]
    pub compare: bool,
    /// Accounts at a provider that Harbor can't ask for disputes. Whoever resumes has to say for each that they compared them there.
    #[sqlx(skip)]
    pub disputes: Vec<DisputesAt>,
    /// The first payments that Harbor asked for and doesn't know the end of. `GET /v1/billing/put-back/payments` lists all of them.
    #[sqlx(skip)]
    pub asked: Vec<LostPayment>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct DisputesAt {
    /// One of Harbor's payment accounts there. Several clubs can share it.
    pub id: Uuid,
    pub provider: String,
    /// What the account is called at the provider, or the club when it has no name.
    pub name: String,
}

/// Every account whose disputes only a person can compare, also one that is off and took payments not long ago.
async fn disputes_at(db: &mut PgConnection) -> Result<Vec<DisputesAt>> {
    Ok(sqlx::query_as(
        "SELECT DISTINCT ON (a.provider, a.key_name, a.settings ->> 'merchant_account') a.id, a.provider, coalesce(a.settings ->> 'merchant_account', c.name) AS name
         FROM billing.provider_account a JOIN platform.club c ON c.id = a.club_id
         WHERE a.provider <> ALL($1) AND (a.state = 'on' OR EXISTS (SELECT 1 FROM billing.payment p WHERE p.club_id = a.club_id AND p.provider_account_id = a.id AND p.created_at > now() - interval '120 days'))
         ORDER BY a.provider, a.key_name, a.settings ->> 'merchant_account', a.id",
    )
    .bind(provider::LISTS)
    .fetch_all(db)
    .await?)
}

#[derive(Serialize, ToSchema)]
pub struct PutBackNow {
    /// Empty unless the database was restored and nobody has resumed yet. Until then Harbor charges nobody by itself.
    pub put_back: Option<PutBack>,
    /// How many payments wait for somebody to say what became of them. Their payers are charged nothing by Harbor itself until then, also after the rest was resumed.
    pub unanswered: i64,
}

async fn now(db: &mut PgConnection, caller: &Caller) -> Result<PutBackNow> {
    let put_back: Option<PutBack> =
        sqlx::query_as("SELECT id, why, found_at, knows_until FROM billing.put_back WHERE resumed_at IS NULL").fetch_optional(&mut *db).await?;
    // The desk is told that charges wait, and not whose or how much.
    let (asked, unanswered) = match caller.clubs("billing.read") {
        Ok(clubs) => lost::first(db, &clubs).await?,
        Err(_) => Default::default(),
    };
    let Some(put_back) = put_back else { return Ok(PutBackNow { put_back: None, unanswered }) };
    let disputes = if caller.need_any(&["billing.read", "billing.write"]).is_ok() { disputes_at(db).await? } else { Vec::new() };
    let reads = lost::reads(db, put_back.id).await?;
    let put_back = PutBack {
        complete: reads.complete(),
        trouble: reads.trouble(),
        complete_from: reads.complete_from,
        compare: reads.confirm,
        disputes,
        asked,
        ..put_back
    };
    Ok(PutBackNow { put_back: Some(put_back), unanswered })
}

/// Whether the database was restored to an earlier time and Harbor waits for a person before it charges anybody by itself.
#[utoipa::path(get, path = "/v1/billing/put-back", operation_id = "getPutBack", tag = "Billing", responses((status = 200, body = PutBackNow), (status = 403, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<PutBackNow>> {
    caller.need_any(&["billing.read", "billing.write", "accounts.read", "desk.use"])?;
    Ok(Json(now(&mut *app.pool.acquire().await?, &caller).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct GoOn {
    /// That the payments from before the list is complete were compared with the payment provider. Needed when `compare` is true.
    #[serde(default)]
    pub compared: bool,
    /// The ids from `disputes` whose disputes since the backup were compared at the provider. Needed for each of them.
    #[serde(default)]
    pub disputes: Vec<Uuid>,
}

/// Let Harbor charge by itself again after a restore. Only a person who just signed in can, once the payments are compared.
#[utoipa::path(post, path = "/v1/billing/put-back/{id}/go-on", operation_id = "goOnAfterRestore", tag = "Billing", params(("id" = Uuid, Path)), request_body = GoOn,
    responses((status = 200, body = PutBackNow), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn go_on(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<GoOn>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.need("billing.write")?;
    caller.proved_person()?;
    let Json(q) = body?;
    lost::now(&app).await?;
    let mut change = begin_change!(app, caller, headers, q, &format!("POST /v1/billing/put-back/{id}/go-on"));
    let tx = &mut change.tx;
    let open: Option<bool> =
        sqlx::query_scalar("SELECT resumed_at IS NULL FROM billing.put_back WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut **tx).await?;
    if open.ok_or_else(|| Error::not_found("restore"))? {
        let reads = lost::reads(tx, id).await?;
        if !reads.complete() {
            let why = reads.trouble().unwrap_or_else(|| "Harbor is still reading which payments were made since the backup.".into());
            return Err(Error::conflict(format!("{why} Until it has read all of them, nobody can resume. It tries again every minute.")));
        }
        if reads.confirm && !q.compared {
            return Err(Error::invalid(
                "compared",
                "Harbor's list does not reach back to the backup. Once you resume, Harbor charges everybody whose payment is not recorded here by then, also if they have paid. Compare the payments and refunds of that time with your payment provider, record what is missing, and say that you did.",
            ));
        }
        let (at, actor) = (disputes_at(tx).await?, caller.actor());
        if let Some(one) = at.iter().find(|a| !q.disputes.contains(&a.id)) {
            return Err(Error::invalid(
                "disputes",
                format!(
                    "Harbor can't find out about disputes that reached {} at {} since the backup. Compare them there, and say that you did.",
                    one.name,
                    provider::name(&one.provider)
                ),
            ));
        }
        for one in &at {
            let said = json!({ "provider": one.provider, "name": one.name });
            audit(tx, &actor, "billing.disputes_compared", ("provider_account", one.id), None, None, Some(said)).await?;
        }
        sqlx::query("UPDATE billing.put_back SET resumed_at = now(), resumed_by = $2 WHERE id = $1").bind(id).bind(&actor).execute(&mut **tx).await?;
        on_record::begin_anew(tx).await?;
        let said = (reads.confirm && q.compared).then(|| json!({ "compared": true, "complete_from": reads.complete_from }));
        audit(tx, &actor, "billing.resumed", ("put_back", id), None, None, said).await?;
        event(tx, &actor, "billing.resumed", ("put_back", id), 2, json!({})).await?;
    }
    let answer = Answer::unversioned(StatusCode::OK, &now(tx, &caller).await?)?;
    let answer = change.finish(&app, answer).await?;
    // Runs that were in the middle go on as they were.
    app.start(Job::Follow).await?;
    Ok(answer)
}
