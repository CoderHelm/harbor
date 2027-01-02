//! Whether this database was put back to an earlier state, or came from another install. Then it does not know who has paid
//! since, so Harbor charges nobody by itself until a person has compared the payments and says so.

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

use super::invoices::Payer;
use super::provider::What;
use super::{harbor, on_record};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::error::{Error, Problem, Result};
use crate::files::not_allowed;

pub const STOPPED: &str = "The database was restored to an earlier time, so Harbor does not charge this by itself. Nothing was taken.";
pub const FOR_MEMBERS: &str = "The club can't take payments online at the moment. Nothing was charged.";
/// On a run that had begun before the restore.
pub(super) const RUN_WAITS: &str = "The database was restored to an earlier time, so this run waits. It continues when somebody resumes automatic charges.";
const FIRST_RESUME: &str =
    "The database was put back to an earlier state. Compare the payments with your payment provider first, and then resume billing on the Billing page.";
const ALARM: &str = "The database was put back to an earlier state, so Harbor charges nobody by itself. Open Billing, compare the payments with your payment provider, and then resume.";

/// Where the mark of this database stands among the files. Beside the files of the clubs, whose names are ids.
const MARK: &str = "moves/asked/install.json";

#[derive(Serialize, Deserialize)]
struct Mark {
    id: Uuid,
    /// Whether somebody had paid when it was written.
    paid: bool,
}

/// What a server knows about the install it belongs to.
#[derive(Default)]
pub struct Home {
    /// A fingerprint of the install's own id, which is never shown or logged.
    id: Option<String>,
    from_snapshot: bool,
    /// A command that somebody typed, which may look in another folder than the server does.
    typed: bool,
}

impl Home {
    pub fn new(id: Option<&str>, from_snapshot: bool) -> Self {
        let id = id.filter(|id| !id.is_empty()).map(|id| hex::encode(Sha256::digest(format!("harbor install {id}"))));
        Self { id, from_snapshot, typed: false }
    }

    pub fn from_env() -> Self {
        let said = |name| std::env::var(name).unwrap_or_default();
        Self::new(Some(&said("HARBOR_INSTALL_ID")), !said("HARBOR_FROM_SNAPSHOT").is_empty())
    }

    /// The same for a command. It neither says that a database was put back nor changes what the server wrote about that.
    #[must_use]
    pub fn typed(self) -> Self {
        Self { typed: true, ..self }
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
    stands_in(app, &mut *app.pool.acquire().await?).await
}

async fn stands_in(app: &App, db: &mut PgConnection) -> Result<bool> {
    let (install, older, open): (Option<String>, bool, bool) =
        sqlx::query_as("SELECT install, older, billing.is_put_back() FROM billing.home").fetch_one(&mut *db).await?;
    if app.home.id.is_none() || install == app.home.id {
        return Ok(open);
    }
    if install.is_some() || (older && app.home.from_snapshot) {
        found(app, "elsewhere", None).await?;
        return Ok(true);
    }
    if !app.home.typed {
        sqlx::query("UPDATE billing.home SET install = $1 WHERE install IS NULL").bind(&app.home.id).execute(&app.pool).await?;
    }
    Ok(open)
}

/// The same, and looks in the files of every club as well.
pub async fn look(app: &App) -> Result<bool> {
    if !watched(app) || stands(app).await? {
        return is_put_back(&mut *app.pool.acquire().await?).await;
    }
    let why = strange(app, &mut *app.pool.acquire().await?).await?;
    if let Some(why) = why {
        found(app, why, None).await?;
        return Ok(true);
    }
    let clubs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM platform.club c WHERE EXISTS (SELECT 1 FROM billing.provider_account WHERE club_id = c.id) OR EXISTS (SELECT 1 FROM billing.on_record WHERE club_id = c.id) ORDER BY id",
    )
    .fetch_all(&app.pool)
    .await?;
    let unknown = stream::iter(clubs).map(|club| unknown_at(app, club)).buffer_unordered(8).try_any(|unknown| async move { unknown }).await?;
    if unknown {
        found(app, "older", None).await?;
    }
    Ok(unknown)
}

async fn unknown_at(app: &App, club: Uuid) -> Result<bool> {
    on_record::unknown(app, &mut *app.pool.acquire().await?, club).await
}

/// The same for one club, right before somebody takes money there or Harbor charges by itself. So whoever comes first after a restore
/// is stopped like everybody after them. `db` can be in the middle of a change.
pub(super) async fn noticed(app: &App, db: &mut PgConnection, club: Uuid) -> Result<bool> {
    if !watched(app) {
        return Ok(false);
    }
    if stands_in(app, db).await? {
        return Ok(true);
    }
    let why = match strange(app, db).await? {
        None if on_record::unknown(app, db, club).await? => Some("older"),
        why => why,
    };
    if let Some(why) = why {
        found(app, why, None).await?;
    }
    Ok(why.is_some())
}

async fn marks(app: &App, db: &mut PgConnection) -> Result<(Option<Uuid>, Option<Mark>)> {
    let here = sqlx::query_scalar("SELECT mark FROM billing.home").fetch_one(db).await?;
    let there = app.files.get(MARK).await?;
    Ok((here, there.map(|bytes| serde_json::from_slice(&bytes)).transpose()?))
}

/// One server at a time compares or writes the marks.
async fn alone(tx: &mut PgConnection) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('billing home', 0))").execute(tx).await?;
    Ok(())
}

/// Why the folder of files is not the one of this database, if it is another. Where neither was ever marked, both are now.
async fn strange(app: &App, db: &mut PgConnection) -> Result<Option<&'static str>> {
    let same = |(here, there): &(Option<Uuid>, Option<Mark>)| here.is_some() && *here == there.as_ref().map(|m| m.id);
    if same(&marks(app, db).await?) {
        return Ok(None);
    }
    // Another server may be writing them right now.
    let mut tx = app.pool.begin().await?;
    alone(&mut tx).await?;
    let now = marks(app, &mut tx).await?;
    if same(&now) {
        return Ok(None);
    }
    Ok(match now {
        (Some(_), None) => Some("files"),
        (Some(_), Some(_)) => Some("older"),
        (None, Some(there)) => {
            // Only the end of a server between the two writings leaves this too. Where anybody was ever charged, a person looks.
            if app.home.typed || there.paid || on_record::any(app).await? {
                return Ok(Some("older"));
            }
            sqlx::query("UPDATE billing.home SET mark = $1").bind(there.id).execute(&mut *tx).await?;
            tx.commit().await?;
            None
        }
        (None, None) => {
            if !app.home.typed {
                mark(app, &mut tx).await?;
                tx.commit().await?;
            }
            None
        }
    })
}

/// Gives the database and its folder a new mark.
async fn mark(app: &App, tx: &mut PgConnection) -> Result<()> {
    let paid = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.payment)").fetch_one(&mut *tx).await?;
    let new = Mark { id: Uuid::now_v7(), paid };
    app.files.put(MARK, serde_json::to_vec(&new)?).await?;
    sqlx::query("UPDATE billing.home SET mark = $1").bind(new.id).execute(tx).await?;
    Ok(())
}

/// Stops a command that somebody typed when it would work in the folder of another database.
pub async fn right_folder(app: &App) -> Result<()> {
    match strange(app, &mut *app.pool.acquire().await?).await? {
        Some(why) => Err(not_from_a_command(app, why)),
        None => Ok(()),
    }
}

fn not_from_a_command(app: &App, why: &str) -> Error {
    let why = if why == "elsewhere" {
        "This database belongs to another install. Set HARBOR_INSTALL_ID to the value the server has.".into()
    } else {
        format!(
            "The files in {} do not fit this database. Set HARBOR_FILES to the folder the server uses. If the database was restored, start the server, compare the payments and resume under Billing first.",
            app.files.at()
        )
    };
    Error::Broken(anyhow::anyhow!("{why} Nothing was done."))
}

/// Writes down that the database was put back, once, and tells somebody. `asking` is a payment that was saved just now.
pub(super) async fn found(app: &App, why: &'static str, asking: Option<Uuid>) -> Result<()> {
    if app.home.typed && why != "restored" {
        return Err(not_from_a_command(app, why));
    }
    let mut tx = app.pool.begin().await?;
    if why == "elsewhere" {
        // Of several servers that see it at once, one writes it down.
        let moved = sqlx::query("UPDATE billing.home SET install = $1 WHERE install IS DISTINCT FROM $1").bind(&app.home.id).execute(&mut *tx).await?;
        if moved.rows_affected() == 0 {
            return Ok(());
        }
    }
    let id = Uuid::now_v7();
    let looked_in = (why == "files").then(|| app.files.at());
    let new = sqlx::query(
        "INSERT INTO billing.put_back (id, why, looked_in, knows_until) VALUES ($1, $2, $3, (SELECT max(created_at) FROM billing.payment WHERE id IS DISTINCT FROM $4)) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(why)
    .bind(&looked_in)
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
        let files = looked_in
            .map(|at| format!(" Harbor looked for its files in {at}, and they are not there. That folder has to be kept when the server starts again."));
        tracing::error!(alarm = "billing_stopped", why, team = ?app.team_id(), "{ALARM}{}", files.unwrap_or_default());
    }
    Ok(())
}

/// Whether a question about money may leave now.
pub(super) enum Way {
    Leaves,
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
    // Staff are warned before a payment of theirs is saved. One that was saved before anybody knew of the restore is not sent.
    let (club, cause, again, warned): (Uuid, String, bool, bool) = sqlx::query_as(
        "SELECT p.club_id, p.cause, p.created_at < now() - interval '1 minute' OR (SELECT count(*) FROM billing.provider_ask WHERE subject_id = p.id) > 1, p.actor ->> 'kind' = 'staff' AND p.cause IN ('staff', 'desk')
           AND EXISTS (SELECT 1 FROM billing.put_back WHERE resumed_at IS NULL AND found_at <= p.created_at)
         FROM billing.payment p WHERE p.id = $1",
    )
    .bind(payment)
    .fetch_one(&app.pool)
    .await?;
    // Somebody looked right before it was saved. That counts for a minute, and for one question.
    let mut stopped = if again { noticed(app, &mut *app.pool.acquire().await?, club).await? } else { stands(app).await? };
    // The runs keep a record of their own.
    if cause != "run" && !on_record::ask_beside(app, club, payment, stopped).await? {
        found(app, "older", Some(payment)).await?;
        stopped = true;
        on_record::ask_beside(app, club, payment, true).await?;
    }
    // What a person asked for a while ago is not sent again behind their back.
    Ok(if !stopped || (warned && !again) { Way::Leaves } else { Way::Stays(STOPPED) })
}

/// Whether whoever asks for this charge has to wait for a person to resume. Staff who take a payment themselves are warned instead,
/// and a run has looked when it began.
pub(super) async fn holds(app: &App, db: &mut PgConnection, club: Uuid, cause: &str, actor: &Value) -> Result<bool> {
    match cause {
        "staff" if actor["kind"] == "staff" => Ok(false),
        "run" => is_put_back(db).await,
        _ => noticed(app, db, club).await,
    }
}

/// Somebody put the database back together with its files, where nothing else can notice it. True when nobody had said so yet.
pub async fn restored(app: &App) -> Result<bool> {
    let before = is_put_back(&mut *app.pool.acquire().await?).await?;
    found(app, "restored", None).await?;
    Ok(!before)
}

/// Staff can take a payment while the database stands, once they have read that an earlier one may be missing. A key cannot.
/// Every way of taking money asks here before it saves anything. Whoever is first after a restore has not read it yet, whatever
/// they send. `by_hand` is money a person holds in their hand. True when that goes on although nobody can look, and then `unchecked`
/// has to write it down.
pub(crate) async fn warn(app: &App, db: &mut PgConnection, caller: &Caller, payer: &Payer, despite: bool, by_hand: bool) -> Result<bool> {
    if is_put_back(db).await? {
        if despite && caller.person().is_ok() {
            audit(db, &caller.actor(), "payment.taken_despite_restore", ("account", payer.id), payer.person_id, None, None).await?;
            return Ok(false);
        }
    } else {
        match noticed(app, db, payer.club_id).await {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            // Nothing leaves while the files cannot be read, but a desk goes on taking cash. A right that is missing is no fault
            // that passes, and would stay hidden.
            Err(Error::Broken(e)) if by_hand && !not_allowed(&e) => {
                tracing::error!(club = %payer.club_id, error = %format!("{e:#}"), "nobody knows whether the database was put back");
                return Ok(true);
            }
            Err(e) => return Err(e),
        }
    }
    caller
        .person()
        .map_err(|_| Error::conflict("The database was put back to an earlier state. Until somebody has compared the payments, only a person can take one."))?;
    let last: Option<(i64, String, NaiveDate)> = sqlx::query_as(
        "SELECT p.amount_minor, p.currency::text, (p.created_at AT TIME ZONE c.time_zone)::date FROM billing.payment p JOIN platform.club c ON c.id = p.club_id
         WHERE p.account_id = $1 AND p.state = 'paid' ORDER BY p.created_at DESC LIMIT 1",
    )
    .bind(payer.id)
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

/// Writes down that this payment was taken while nobody could look whether the database was put back.
pub(crate) async fn unchecked(tx: &mut PgConnection, actor: &Value, payer: &Payer, payment: Uuid) -> Result<()> {
    audit(tx, actor, "payment.taken_unchecked", ("payment", payment), payer.person_id, None, None).await
}

/// Refuses what only a person may decide to begin again.
pub(super) async fn first_resume(db: &mut PgConnection) -> Result<()> {
    if is_put_back(db).await? { Err(Error::conflict(FIRST_RESUME)) } else { Ok(()) }
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PutBack {
    pub id: Uuid,
    /// `older` when payments or billing runs are missing that Harbor asked for, `elsewhere` when the database came from another install, `restored` when somebody said so with `harbor restored`, or `files` when Harbor's files are not in the folder where it looked.
    pub why: String,
    /// The folder where Harbor looked for its files, when `why` is `files`. Only for somebody who may change settings.
    pub looked_in: Option<String>,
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
    let put_back = sqlx::query_as("SELECT id, why, looked_in, found_at, knows_until FROM billing.put_back WHERE resumed_at IS NULL").fetch_optional(db).await?;
    Ok(PutBackNow { put_back })
}

/// Whether the database was restored to an earlier time and Harbor waits for a person before it charges anybody by itself.
#[utoipa::path(get, path = "/v1/billing/put-back", operation_id = "getPutBack", tag = "Billing", responses((status = 200, body = PutBackNow), (status = 403, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller) -> Result<Json<PutBackNow>> {
    caller.need_any(&["billing.read", "billing.write", "accounts.read", "desk.use"])?;
    let mut now = now(&mut *app.pool.acquire().await?).await?;
    if let Some(it) = now.put_back.as_mut().filter(|_| caller.need("settings.manage").is_err()) {
        it.looked_in = None;
    }
    Ok(Json(now))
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
        alone(tx).await?;
        mark(&app, tx).await?;
        audit(tx, &actor, "billing.resumed", ("put_back", id), None, None, None).await?;
        event(tx, &actor, "billing.resumed", ("put_back", id), 2, json!({})).await?;
    }
    let answer = Answer::unversioned(StatusCode::OK, &now(tx).await?)?;
    let answer = change.finish(&app, answer).await?;
    // Runs that were in the middle go on as they were.
    app.start(Job::Follow).await?;
    Ok(answer)
}
