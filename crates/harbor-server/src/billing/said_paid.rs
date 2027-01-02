//! Files of another system that call days paid which Harbor has not billed yet, or has billed itself. Whoever pays for them is
//! not charged before a person has said which of the two is right.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::fees::hold_people;
use super::invoices::{hold, reason};
use super::ledger::PAYER;
use super::owed::{Before, billed_before, brought_with_a_price};
use super::payments::{PAID_THERE, paid_there};
use super::{by_itself, harbor, slips, stops};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::{fixed, one_moment};
use crate::error::{Error, Problem, Result, Sent};
use crate::imports::twice::{Arrival, ArrivalChange, in_words};

const BROUGHT: &str = brought_with_a_price!();

/// Why such a payer is not billed. The day stands beside it.
pub const SAID_PAID: &str = "The files of the other system say that this is paid already. Say whether they are right before Harbor charges.";
/// Where only one sentence can stand for a payment the other system took, and for what its files say.
pub(super) const EITHER: &str = "The old system took a payment too, or its files say that this is paid. Say what is right before Harbor charges.";
/// For days somebody would decide about while the question is open.
pub(super) const SAY_FIRST: &str = "The files of the other system say that this is paid already. Say whether they are right first.";
/// For whoever shares a membership with one.
pub(super) const SHARES: &str = "The files of the other system say that somebody who shares a membership with this payer has paid already. Say whether they are right before Harbor charges.";
/// The payers who wait for such an answer at the club of run $1.
pub(super) const ASKED: &str = "(SELECT h.account_id FROM billing.held_by_question h WHERE h.club_id = (SELECT club_id FROM billing.run WHERE id = $1))";

/// What stands beside whoever a run left out for this.
const WAITS: [&str; 2] = [SAID_PAID, SHARES];

/// The groups of run $1 that don't go on in it. Nobody has answered about them, a later run of the same month took them and bills them,
/// or a person has dropped that run since, and then they stay in the list of whoever is not billed. Only whoever was left out here is
/// asked about, because during a move there can be many questions. `waits` is the place of `WAITS`.
fn still_asked(waits: &str) -> String {
    format!(
        "(SELECT g.group_no FROM billing.run_item g JOIN billing.run r ON r.id = g.run_id WHERE g.run_id = $1 AND g.state = 'held'
           AND (g.account_id IN (SELECT p.account_id FROM (SELECT DISTINCT unnest(memberships) AS id FROM billing.run_item WHERE run_id = $1 AND state = 'held') m CROSS JOIN LATERAL billing.payers_of(m.id) p (account_id)
               WHERE EXISTS (SELECT 1 FROM billing.days_in_question q WHERE q.membership_id = m.id AND q.holds OFFSET 0) GROUP BY p.account_id)
             OR billing.said_paid_to(g.account_id) IS NOT NULL
             OR EXISTS (SELECT 1 FROM billing.run n JOIN billing.run_item x ON x.run_id = n.id AND x.account_id = g.account_id
               WHERE n.club_id = r.club_id AND n.kind = 'bill' AND n.period_start = r.period_start AND (n.created_at, n.id) > (r.created_at, r.id)
                 AND (n.state <> 'dropped' AND (x.state NOT IN ('new', 'held', 'gone') OR x.state <> 'gone' AND g.note = ANY({waits}))
                   OR g.note = ANY({waits}) AND EXISTS (SELECT 1 FROM platform.audit_log l WHERE l.subject_id = n.id AND l.action = 'billing_run.dropped' AND l.actor ->> 'kind' <> 'harbor'
                     AND l.occurred_at > greatest(n.created_at, (SELECT max(coalesce(s.answered_at, s.gone_at)) FROM billing.said_paid s WHERE s.membership_id = ANY(g.memberships))))))))"
    )
}

/// Lets those whom a run left out go on in it, with `note` when they have to wait for another run. How many there were.
pub(super) async fn let_go_on(tx: &mut PgConnection, run: Uuid, notes: &[&str], note: Option<&str>) -> Result<u64> {
    let sql = format!(
        "UPDATE billing.run_item SET state = CASE WHEN $3::text IS NULL THEN 'new' ELSE state END, note = $3, updated_at = now() WHERE run_id = $1 AND state = 'held' AND note = ANY($2)
           AND group_no NOT IN (SELECT group_no FROM billing.run_item WHERE run_id = $1 AND odd && '{{large,raised}}' AND confirmed_at IS NULL) AND group_no NOT IN {}",
        still_asked("$4")
    );
    let notes: Vec<&str> = notes.iter().copied().chain(WAITS).collect();
    Ok(sqlx::query(fixed(sql)).bind(run).bind(notes).bind(note).bind(WAITS.as_slice()).execute(tx).await?.rows_affected())
}

const FIRST_DAY: &str = "CASE WHEN q.settled_to >= m.starts_on THEN q.settled_to + 1 ELSE m.starts_on END";

/// So many are shown, and answered at once. How many there are is told as well.
const SHOWN: i64 = 500;

/// The day up to which files say that a payer has paid, while nobody has answered.
pub(super) async fn until(db: &mut PgConnection, account: Uuid) -> Result<Option<NaiveDate>> {
    Ok(sqlx::query_scalar("SELECT billing.said_paid_to($1)").bind(account).fetch_one(db).await?)
}

/// Of these memberships, the ones with an open question about this day or a later one.
pub(super) async fn asked_about(db: &mut PgConnection, days: &[(Uuid, NaiveDate)]) -> Result<HashSet<Uuid>> {
    let (ids, from): (Vec<Uuid>, Vec<NaiveDate>) = days.iter().copied().unzip();
    let found: Vec<Uuid> = sqlx::query_scalar(
        "SELECT x.id FROM unnest($1::uuid[], $2::date[]) x(id, day) WHERE EXISTS (SELECT 1 FROM billing.said_paid s WHERE s.membership_id = x.id AND s.answered_at IS NULL AND s.gone_at IS NULL)
           AND EXISTS (SELECT 1 FROM billing.days_in_question q WHERE q.membership_id = x.id AND q.paid_to >= x.day OFFSET 0)",
    )
    .bind(ids)
    .bind(from)
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().collect())
}

/// Why another system is in the way of a payer.
pub(super) async fn there(db: &mut PgConnection, account: Uuid) -> Result<Option<&'static str>> {
    if until(db, account).await?.is_some() {
        return Ok(Some(SAID_PAID));
    }
    Ok(paid_there(db, account).await?.then_some(PAID_THERE))
}

/// Keeps what files say about the last billed day of memberships, and asks a person where Harbor bills and has to hear of it. An
/// earlier day than Harbor's is the usual case and asks nothing. The same file read again asks nothing either.
pub(crate) async fn note(db: &mut PgConnection, source: &str, batch: Uuid, said: &[(Uuid, Option<NaiveDate>)]) -> Result<()> {
    // Two rows can be one membership, under its old number and a new one. The later day counts.
    let mut last: BTreeMap<Uuid, Option<NaiveDate>> = BTreeMap::new();
    for (id, day) in said {
        let kept = last.entry(*id).or_default();
        *kept = (*kept).max(*day);
    }
    let (ids, days): (Vec<Uuid>, Vec<Option<NaiveDate>>) = last.into_iter().unzip();
    sqlx::query(
        "INSERT INTO billing.last_word AS w (membership_id, source, paid_to, batch_id) SELECT f.id, $1, f.day, $4 FROM unnest($2::uuid[], $3::date[]) f(id, day)
         ON CONFLICT (membership_id, source) DO UPDATE SET paid_to = excluded.paid_to, batch_id = excluded.batch_id, said_at = now() WHERE w.paid_to IS DISTINCT FROM excluded.paid_to",
    )
    .bind(source)
    .bind(&ids)
    .bind(&days)
    .bind(batch)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "UPDATE billing.said_paid s SET gone_at = now() FROM unnest($2::uuid[], $3::date[]) f(id, day)
         WHERE s.source = $1 AND s.membership_id = f.id AND s.answered_at IS NULL AND s.gone_at IS NULL AND f.day IS DISTINCT FROM s.paid_to",
    )
    .bind(source)
    .bind(&ids)
    .bind(&days)
    .execute(&mut *db)
    .await?;
    ask(db, source, Some(batch), &ids, &days).await
}

/// Months on the list of those not billed that the last files call paid. A person who has answered for these days is not asked again.
const CALLED_PAID: &str = "FROM billing.missed_days d JOIN billing.last_word w ON w.membership_id = d.membership_id AND w.paid_to >= d.first_day
    WHERE d.settled_at IS NULL AND d.addon_id IS NULL AND d.change_id IS NULL
      AND NOT EXISTS (SELECT 1 FROM billing.said_paid s WHERE s.membership_id = w.membership_id AND s.source = w.source
        AND (s.answered_at IS NOT NULL AND s.paid_to >= d.last_day OR s.paid_to = w.paid_to AND (s.answered_at IS NOT NULL OR s.gone_at IS NULL)))";

/// The memberships of a club with such a month.
pub(super) async fn called_paid(db: &mut PgConnection, club: Uuid) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(fixed(format!("SELECT DISTINCT d.membership_id {CALLED_PAID} AND d.club_id = $1"))).bind(club).fetch_all(db).await?)
}

/// Asks about the months of this membership that the last files call paid.
pub(super) async fn recall(db: &mut PgConnection, membership: Uuid) -> Result<()> {
    let sql = format!("SELECT DISTINCT w.source, w.batch_id, w.paid_to {CALLED_PAID} AND d.membership_id = $1 ORDER BY w.source");
    let words: Vec<(String, Option<Uuid>, NaiveDate)> = sqlx::query_as(fixed(sql)).bind(membership).fetch_all(&mut *db).await?;
    for (source, batch, day) in words {
        ask(db, &source, batch, &[membership], &[Some(day)]).await?;
    }
    Ok(())
}

async fn ask(db: &mut PgConnection, source: &str, batch: Option<Uuid>, ids: &[Uuid], days: &[Option<NaiveDate>]) -> Result<()> {
    let new: Vec<(Uuid, NaiveDate, i32, Uuid)> = sqlx::query_as(
        "WITH told AS MATERIALIZED (
           SELECT m.id, m.club_id, a.person_id, f.day, billing.settled_to(m.id) AS settled_to, m.ends_on, m.state = 'ended' AND (m.ends_on IS NULL OR m.void_from IS NOT NULL) AS done,
             (SELECT max(s.paid_to) FROM billing.said_paid s WHERE s.membership_id = m.id AND s.answered_at IS NOT NULL AND s.paid_to < f.day) AS after
           FROM unnest($2::uuid[], $3::date[]) f(id, day) JOIN memberships.membership m ON m.id = f.id JOIN billing.account a ON a.id = m.account_id WHERE f.day IS NOT NULL),
         asks AS MATERIALIZED (
           SELECT t.id, t.club_id, t.person_id, t.day, t.after FROM told t
           WHERE t.settled_to < t.day AND NOT t.done AND (t.ends_on IS NULL OR t.ends_on > t.settled_to)
               AND EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = t.id AND l.amount_minor > 0 AND (l.ends_on IS NULL OR l.ends_on > t.settled_to))
             OR billing.billed_too(t.id, t.after, t.day) IS NOT NULL)
         INSERT INTO billing.said_paid AS s (id, membership_id, source, paid_to, after, batch_id)
         SELECT gen_random_uuid(), a.id, $1, a.day, a.after, $4 FROM asks a WHERE platform.billed_by_harbor(a.club_id, a.person_id) AND platform.harbor_began(a.club_id, a.person_id)
         ON CONFLICT (membership_id, source, paid_to) DO UPDATE SET gone_at = NULL, batch_id = excluded.batch_id, told_at = now() WHERE s.answered_at IS NULL AND s.gone_at IS NOT NULL
         RETURNING s.membership_id, s.paid_to, (SELECT version FROM memberships.membership WHERE id = s.membership_id), (SELECT club_id FROM memberships.membership WHERE id = s.membership_id)",
    )
    .bind(source)
    .bind(ids)
    .bind(days)
    .bind(batch)
    .fetch_all(&mut *db)
    .await?;
    for (id, paid_to, version, club) in new {
        event(db, &harbor(), "membership.days_in_question", ("membership", id), version, json!({ "club_id": club, "to": paid_to })).await?;
    }
    Ok(())
}

/// What else the files change of memberships, as long as nobody has said yes to it. Whoever answers for the days sees both.
pub(crate) fn besides(waiting: &[Arrival]) -> Vec<(Uuid, Value)> {
    let change = |a: &Arrival| a.differs.iter().filter(|c| c.what != "billed_through").cloned().collect::<Vec<_>>();
    waiting.iter().map(|a| (a.membership_id, change(a))).filter(|(_, c)| !c.is_empty()).filter_map(|(id, c)| Some((id?, json!(c)))).collect()
}

/// Files that change nothing else any more take that back.
pub(crate) async fn settled_besides(db: &mut PgConnection, source: &str, said: &[(Uuid, Option<NaiveDate>)]) -> Result<()> {
    sqlx::query("UPDATE billing.said_paid SET differs = NULL WHERE source = $1 AND membership_id = ANY($2) AND answered_at IS NULL AND gone_at IS NULL AND differs IS NOT NULL")
        .bind(source)
        .bind(said.iter().map(|s| s.0).collect::<Vec<_>>())
        .execute(db)
        .await?;
    Ok(())
}

pub(crate) async fn differs_besides(db: &mut PgConnection, source: &str, differ: &[(Uuid, Value)]) -> Result<()> {
    if differ.is_empty() {
        return Ok(());
    }
    let (ids, what): (Vec<Uuid>, Vec<&Value>) = differ.iter().map(|d| (d.0, &d.1)).unzip();
    sqlx::query(
        "UPDATE billing.said_paid s SET differs = f.differs FROM unnest($2::uuid[], $3::jsonb[]) f(id, differs)
         WHERE s.source = $1 AND s.membership_id = f.id AND s.answered_at IS NULL AND s.gone_at IS NULL",
    )
    .bind(source)
    .bind(ids)
    .bind(what)
    .execute(db)
    .await?;
    Ok(())
}

/// Lets payers go on in the run that left them out when nobody has to answer any more: a later file took the question back, or the days are settled.
/// Whoever answers does this at once.
pub async fn take_up(app: &App) -> Result<()> {
    let runs: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT r.id, r.club_id FROM billing.run r WHERE r.kind = 'bill' AND r.state IN ('done', 'running', 'paused')
           AND NOT EXISTS (SELECT 1 FROM billing.run n WHERE n.club_id = r.club_id AND n.kind = 'bill' AND n.state <> 'dropped' AND n.period_start > r.period_start)
           AND EXISTS (SELECT 1 FROM billing.run_item i WHERE i.run_id = r.id AND i.state = 'held' AND i.note = ANY($1)) ORDER BY r.club_id, r.id",
    )
    .bind(WAITS.as_slice())
    .fetch_all(&app.pool)
    .await?;
    for (run, club) in runs {
        // Nearly always all of them still wait, and then nothing is held.
        let sql = format!(
            "SELECT EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = $1 AND state = 'held' AND note = ANY($2) AND group_no NOT IN {})",
            still_asked("$2")
        );
        let free: bool = sqlx::query_scalar(fixed(sql)).bind(run).bind(WAITS.as_slice()).fetch_one(&app.pool).await?;
        if !free {
            continue;
        }
        if let Err(e) = goes_on_in(app, club, run).await {
            tracing::error!(error = %e, %run, "payers nobody is asked about any more could not go on in this run");
        }
    }
    Ok(())
}

async fn goes_on_in(app: &App, club: Uuid, run: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    by_itself::hold(&mut tx, &[club]).await?;
    sqlx::query("SELECT id FROM billing.run WHERE id = $1 FOR UPDATE").bind(run).execute(&mut *tx).await?;
    let goes_on = slips::go_on(&mut tx, club, run, &harbor()).await?;
    tx.commit().await?;
    if goes_on { app.start(Job::Bill(run)).await } else { Ok(()) }
}

/// Of these memberships, the ones where a person said that Harbor is right about this very day.
pub(crate) async fn harbor_is_right(db: &mut PgConnection, source: &str, said: &[(Uuid, NaiveDate)]) -> Result<BTreeSet<Uuid>> {
    let (ids, days): (Vec<Uuid>, Vec<NaiveDate>) = said.iter().copied().unzip();
    let found: Vec<Uuid> = sqlx::query_scalar(
        "SELECT s.membership_id FROM unnest($2::uuid[], $3::date[]) f(id, day) JOIN billing.said_paid s ON s.membership_id = f.id AND s.source = $1 AND s.paid_to = f.day AND s.answer = 'harbor'",
    )
    .bind(source)
    .bind(ids)
    .bind(days)
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().collect())
}

/// Of these last billed days in files, each with whether it is later than what Harbor billed, the ones a person is asked about or has
/// answered for.
pub(crate) async fn heard(db: &mut PgConnection, source: &str, asks: bool, days: &[(Uuid, NaiveDate, bool)]) -> Result<HashSet<(Uuid, NaiveDate)>> {
    if days.is_empty() {
        return Ok(HashSet::new());
    }
    let (ids, to, later) = days.iter().fold((Vec::new(), Vec::new(), Vec::new()), |(mut ids, mut to, mut later), d| {
        ids.push(d.0);
        to.push(d.1);
        later.push(d.2);
        (ids, to, later)
    });
    let found: Vec<(Uuid, NaiveDate)> = sqlx::query_as(
        "SELECT f.id, f.day FROM unnest($2::uuid[], $3::date[], $4::boolean[]) f(id, day, later) JOIN memberships.membership m ON m.id = f.id JOIN billing.account a ON a.id = m.account_id
         WHERE $5 AND f.later AND platform.billed_by_harbor(m.club_id, a.person_id) AND platform.harbor_began(m.club_id, a.person_id)
           OR EXISTS (SELECT 1 FROM billing.said_paid s WHERE s.membership_id = f.id AND s.source = $1 AND s.paid_to = f.day AND s.answered_at IS NOT NULL)",
    )
    .bind(source)
    .bind(ids)
    .bind(to)
    .bind(later)
    .bind(asks)
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().collect())
}

/// Days of a membership that files call paid, while Harbor has not billed them or has billed them too.
#[derive(Serialize, FromRow, ToSchema)]
pub struct DaysSaidPaid {
    pub id: Uuid,
    pub membership_id: Uuid,
    pub club_id: Uuid,
    pub account_id: Uuid,
    /// Whoever pays for the membership.
    pub payer: Option<String>,
    pub person_id: Option<Uuid>,
    /// Whom it covers.
    pub person: Option<String>,
    pub plan: String,
    /// The system the files come from.
    pub source: String,
    /// The last billed day in the files.
    pub paid_to: NaiveDate,
    /// The last day up to which everything is billed or decided in Harbor. Empty when nothing is.
    pub settled_to: Option<NaiveDate>,
    /// Harbor has not billed these days, and bills nobody for them until somebody answers.
    pub not_billed: bool,
    /// Harbor billed some of these days too, so they may be paid twice: `open` while its bill is not paid, and `closed` after that.
    pub billed_too: Option<String>,
    /// The first day that Harbor would bill, when it has not billed them.
    pub first_day: Option<NaiveDate>,
    /// What these days cost as Harbor has the membership now, each price once, the first one first. Only where something else changes too.
    pub prices_minor: Vec<i64>,
    pub currency: String,
    /// What else the files change of this membership, while nobody has said yes to it on the import. An answer about the days is no yes to it.
    #[sqlx(json)]
    pub differs: Vec<ArrivalChange>,
    /// The import that said it last.
    pub import_id: Option<Uuid>,
    pub told_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
pub struct SaidPaid {
    /// How many there are. The oldest 500 are shown.
    pub count: i64,
    pub days: Vec<DaysSaidPaid>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SaidPaidFind {
    pub club_id: Option<Uuid>,
    /// Only what this import said.
    pub import_id: Option<Uuid>,
    /// Only what this payer has to do with, also as somebody who pays a part.
    pub account_id: Option<Uuid>,
}

/// Memberships whose files say that days are paid which Harbor has not billed, or has billed itself. Their payers are not charged by
/// themselves until somebody answers with `answerDaysSaidPaid`.
#[utoipa::path(get, path = "/v1/billing/said-paid", operation_id = "listDaysSaidPaid", tag = "Moving payments", params(SaidPaidFind), responses((status = 200, body = SaidPaid)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<SaidPaidFind>) -> Result<Json<SaidPaid>> {
    let clubs = caller.clubs("billing.read")?;
    let found = "FROM billing.days_in_question q JOIN memberships.membership m ON m.id = q.membership_id JOIN billing.account a ON a.id = m.account_id
         WHERE ($1::uuid[] IS NULL OR q.club_id = ANY($1)) AND ($2::uuid IS NULL OR q.club_id = $2) AND ($3::uuid IS NULL OR q.batch_id = $3)
           AND ($4::uuid IS NULL OR $4 IN (SELECT billing.payers_of(q.membership_id))) AND platform.billed_by_harbor(m.club_id, a.person_id)";
    let sql = format!(
        "SELECT q.id, q.membership_id, q.club_id, a.id AS account_id, {PAYER} AS payer, h.person_id, h.name AS person, p.name AS plan, q.source, q.paid_to,
           nullif(q.settled_to, '-infinity') AS settled_to, q.ahead AS not_billed, q.too AS billed_too,
           (SELECT coalesce(s.differs, '[]') FROM billing.said_paid s WHERE s.id = q.id) AS differs,
           CASE WHEN q.ahead THEN {FIRST_DAY} END AS first_day, a.currency::text AS currency,
           CASE WHEN q.ahead AND EXISTS (SELECT 1 FROM billing.said_paid s WHERE s.id = q.id AND s.differs IS NOT NULL) THEN billing.prices_between(m.id, {FIRST_DAY}, q.paid_to) ELSE '{{}}' END AS prices_minor, q.batch_id AS import_id, q.told_at
         FROM (SELECT q.id, q.membership_id, q.club_id, q.source, q.paid_to, q.settled_to, q.ahead, q.too, q.batch_id, q.told_at {found} ORDER BY q.told_at, q.id LIMIT {SHOWN}) q
           JOIN memberships.membership m ON m.id = q.membership_id JOIN billing.account a ON a.id = m.account_id JOIN catalog.plan p ON p.id = m.plan_id
           LEFT JOIN LATERAL (SELECT o.person_id, x.first_name || ' ' || x.last_name AS name FROM memberships.membership_person o JOIN people.person x ON x.id = o.person_id
             WHERE o.membership_id = m.id ORDER BY o.ends_on IS NULL DESC, o.role = 'holder' DESC, o.starts_on LIMIT 1) h ON true
         ORDER BY q.told_at, q.id"
    );
    let mut db = one_moment(&app.pool).await?;
    let days: Vec<DaysSaidPaid> = sqlx::query_as(fixed(sql)).bind(&clubs).bind(q.club_id).bind(q.import_id).bind(q.account_id).fetch_all(&mut *db).await?;
    let mut count = days.len() as i64;
    if count == SHOWN {
        count = sqlx::query_scalar(fixed(format!("SELECT count(*) {found}")))
            .bind(&clubs)
            .bind(q.club_id)
            .bind(q.import_id)
            .bind(q.account_id)
            .fetch_one(&mut *db)
            .await?;
    }
    Ok(Json(SaidPaid { count, days }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AnswerSaidPaid {
    /// Which ones, by their `id`, up to 500. One answer holds for all of them.
    pub ids: Vec<Uuid>,
    /// True when nobody has paid for these days, so that Harbor bills them. False when they are paid, and Harbor never bills them.
    pub harbor_is_right: bool,
    /// Where the files change something else too: bill these days at the prices that Harbor has now, which are the `prices_minor` somebody
    /// saw. They have to be right for all of them. Without this, somebody has to say yes to the change on the import first. A yes that
    /// comes later counts once these days are billed.
    #[serde(default)]
    pub at_prices_minor: Option<Vec<i64>>,
    /// How you know. It is kept in Activity with your name.
    pub reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct SaidPaidAnswered {
    /// For how many of them.
    pub answered: i64,
}

/// Say whether days that files call paid are paid. When they are, Harbor never bills them. When they are not, Harbor bills them, and
/// whoever waited in a billing run is billed at once. Nothing is given back by itself: what was paid to both has to be given back once.
/// Only a person who signed in within the last ten minutes can do this.
#[utoipa::path(post, path = "/v1/clubs/{id}/billing/said-paid", operation_id = "answerDaysSaidPaid", tag = "Moving payments", params(("id" = Uuid, Path, description = "The club")),
    request_body = AnswerSaidPaid, responses((status = 200, body = SaidPaidAnswered), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn answer(State(app): State<App>, caller: Caller, Path(club): Path<Uuid>, headers: HeaderMap, body: Sent<AnswerSaidPaid>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_at(permission, club)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let why = reason(&body.reason)?;
    let ids: Vec<Uuid> = body.ids.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
    if ids.is_empty() || ids.len() as i64 > SHOWN {
        return Err(Error::invalid("ids", "Answer for one membership at least, and for 500 at most."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{club}/billing/said-paid"));
    let tx = &mut change.tx;
    // The same order as a run: the club, its runs, the payers, the people, the memberships.
    by_itself::hold(tx, &[club]).await?;
    sqlx::query("SELECT id FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state IN ('done', 'running', 'paused') AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = run.id AND state = 'held') ORDER BY id FOR UPDATE")
        .bind(club)
        .execute(&mut **tx)
        .await?;
    let gone = || Error::conflict("Nobody asks about one of these any more. Look at them again.");
    let memberships: Vec<Uuid> = sqlx::query_scalar("SELECT q.membership_id FROM billing.days_in_question q WHERE q.id = ANY($1) AND q.club_id = $2")
        .bind(&ids)
        .bind(club)
        .fetch_all(&mut **tx)
        .await?;
    if memberships.len() != ids.len() {
        return Err(gone());
    }
    let mut payers: Vec<Uuid> = sqlx::query_scalar("SELECT DISTINCT p FROM unnest($1::uuid[]) m CROSS JOIN LATERAL billing.payers_of(m) p")
        .bind(&memberships)
        .fetch_all(&mut **tx)
        .await?;
    payers.sort_unstable();
    for payer in &payers {
        hold(tx, *payer).await?;
    }
    hold_people(tx, &memberships, &[]).await?;
    sqlx::query("SELECT id FROM memberships.membership WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&memberships).execute(&mut **tx).await?;
    #[derive(FromRow)]
    struct Asked {
        id: Uuid,
        membership_id: Uuid,
        source: String,
        paid_to: NaiveDate,
        first_day: NaiveDate,
        /// Since when Harbor bills it. Days from then on can be on no bill and on no list.
        since: NaiveDate,
        ahead: bool,
        too: Option<String>,
        #[sqlx(json)]
        differs: Vec<ArrivalChange>,
        prices: Vec<i64>,
        currency: String,
        person_id: Option<Uuid>,
        name: Option<String>,
    }
    let sql = format!(
        "SELECT q.id, q.membership_id, q.source, q.paid_to, {FIRST_DAY} AS first_day,
           CASE WHEN h.first IS NULL THEN q.paid_to + 1 ELSE greatest(m.starts_on, s.after + 1, coalesce(h.there_until + 1, CASE WHEN {BROUGHT} THEN h.first END)) END AS since, q.ahead, q.too, coalesce(s.differs, '[]') AS differs,
           CASE WHEN q.ahead AND s.differs IS NOT NULL THEN billing.prices_between(m.id, {FIRST_DAY}, q.paid_to) ELSE '{{}}' END AS prices, a.currency::text AS currency, a.person_id, {PAYER} AS name
         FROM billing.days_in_question q JOIN billing.said_paid s ON s.id = q.id JOIN memberships.membership m ON m.id = q.membership_id JOIN billing.account a ON a.id = m.account_id
           CROSS JOIN LATERAL (SELECT min(first_day) AS first, max(there_until) AS there_until FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL AND billed_by = 'harbor') h
         WHERE q.id = ANY($1) ORDER BY q.membership_id, q.id"
    );
    let asked: Vec<Asked> = sqlx::query_as(fixed(sql)).bind(&ids).fetch_all(&mut **tx).await?;
    if asked.len() != ids.len() {
        return Err(gone());
    }
    let actor = caller.actor();
    for a in asked {
        if !body.harbor_is_right && a.too.as_deref() == Some("open") {
            let who = a.name.as_deref().unwrap_or("this payer");
            return Err(Error::conflict(format!(
                "Harbor has billed {who} for some of these days, and that bill is still open. Take it off with a credit note first, or say that Harbor is right."
            )));
        }
        let mut at_prices = None;
        if body.harbor_is_right && a.ahead && !a.differs.is_empty() {
            let who = a.name.as_deref().unwrap_or("this payer");
            let Some(seen) = &body.at_prices_minor else {
                return Err(Error::conflict(format!(
                    "The files also change what {who} is charged: {}. Say yes to that on the import first, or say that these days are billed at the price Harbor has now.",
                    in_words(&a.differs)
                )));
            };
            if *seen != a.prices {
                return Err(Error::conflict(format!("What Harbor charges {who} for these days is not what you saw. Look at it again.")));
            }
            at_prices = Some(seen);
        }
        sqlx::query("UPDATE billing.said_paid SET answer = $2, answered_by = $3, answered_at = now(), reason = $4, at_prices = $5 WHERE id = $1")
            .bind(a.id)
            .bind(if body.harbor_is_right { "harbor" } else { "files" })
            .bind(&actor)
            .bind(why)
            .bind(at_prices)
            .execute(&mut **tx)
            .await?;
        // Only what is still open is closed: later months may be billed already, and two systems may both have said it. A day that
        // nobody has noticed yet counts as well, or it would be listed as not billed later on.
        let from = if a.ahead { a.first_day.min(a.since) } else { a.since };
        if !body.harbor_is_right && from <= a.paid_to {
            let open: Vec<(NaiveDate, NaiveDate)> =
                sqlx::query_as("SELECT lower(d), upper(d) - 1 FROM unnest(datemultirange(daterange($2, $3, '[]')) - billing.settled_days($1)) d ORDER BY 1")
                    .bind(a.membership_id)
                    .bind(from)
                    .bind(a.paid_to)
                    .fetch_all(&mut **tx)
                    .await?;
            for (from, to) in open {
                billed_before(tx, Before { membership_id: a.membership_id, from, to, billed_by: &a.source, reference: None, amount_minor: None }).await?;
            }
        }
        let done = if body.harbor_is_right { "membership.days_not_paid" } else { "membership.days_paid_elsewhere" };
        let mut about = json!({ "club_id": club, "source": a.source, "from": if a.ahead { a.first_day } else { a.since.min(a.paid_to) }, "to": a.paid_to, "with_id": a.id, "differs": a.differs, "reason": why });
        if let Some(prices) = at_prices {
            about["amount_minor"] = json!(prices.first());
            about["currency"] = json!(a.currency);
            about["prices_minor"] = json!(prices);
        }
        audit(tx, &actor, done, ("membership", a.membership_id), a.person_id, None, Some(about)).await?;
        let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(a.membership_id).fetch_one(&mut **tx).await?;
        event(tx, &actor, done, ("membership", a.membership_id), version, json!({ "club_id": club, "to": a.paid_to })).await?;
        stops::here().await;
    }
    // Whoever waited for a yes to their amount as well may have had that one before.
    let runs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT r.id FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id WHERE r.club_id = $1 AND r.kind = 'bill' AND r.state IN ('done', 'running', 'paused') AND i.state = 'held' AND i.account_id = ANY($2) AND i.note = ANY($3)
           AND NOT EXISTS (SELECT 1 FROM billing.run n WHERE n.club_id = r.club_id AND n.kind = 'bill' AND n.state <> 'dropped' AND n.period_start > r.period_start) ORDER BY 1",
    )
    .bind(club)
    .bind(&payers)
    .bind([SAID_PAID, SHARES, slips::NOTE, slips::SHARES].as_slice())
    .fetch_all(&mut **tx)
    .await?;
    let mut goes_on = Vec::new();
    for run in runs {
        if slips::go_on(tx, club, run, &actor).await? {
            goes_on.push(run);
        }
    }
    let answer = Answer::unversioned(StatusCode::OK, &SaidPaidAnswered { answered: ids.len() as i64 })?;
    let answer = change.finish(&app, answer).await?;
    for run in goes_on {
        app.start(Job::Bill(run)).await?;
    }
    Ok(answer)
}
