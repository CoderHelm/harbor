//! Whether a club's payments can move: what would be missed, taken twice, or refused.
//! `payments_ready` is the one answer, for the switch itself and for whoever shows it.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::paying::{Compared, LastRunKind};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::last_run;
use crate::app::App;
use crate::auth::Caller;
use crate::billing::accounts::{account_for, to_come};
use crate::billing::invoices::reason;
use crate::billing::ledger::PAYER;
use crate::change::{Answer, audit, begin_change};
use crate::db::{fixed, one_moment};
use crate::error::{Error, Problem, Result};
use crate::privacy::kept_back::findable;

#[derive(Serialize, FromRow, ToSchema)]
pub struct RuleCount {
    /// Which rule decides what a membership is paid with: `named`, `usual` for the payer's default, `usual_instead` when the named one
    /// cannot be used, or why there is none: `no_method`, `no_usual`, `several_usual` or `other_payer`.
    pub rule: String,
    pub count: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Blocker {
    pub problem: String,
    pub count: i64,
    /// How many of them somebody took on by name.
    pub accepted: i64,
}

#[derive(Serialize, ToSchema)]
pub struct PaymentsReady {
    pub ready: bool,
    /// Memberships that will be billed.
    pub memberships: i64,
    /// Payers who will be charged.
    pub payers: i64,
    /// Their ways to pay that the provider confirmed.
    pub proven: i64,
    pub rules: Vec<RuleCount>,
    pub blockers: Vec<Blocker>,
    pub notices: OldNotices,
}

/// What the provider's notices of the last 31 days said about payments the old system took.
/// Without them Harbor cannot see whom the old system still charges, and the switch waits.
#[derive(Serialize, FromRow, ToSchema)]
pub struct OldNotices {
    pub heard: i64,
    /// Do not say who paid. Harbor would not notice that the old system charged somebody too.
    pub no_payer: i64,
    /// Do not say whether the payer was there. Harbor holds these payers back until a person decides.
    pub no_how: i64,
    /// Whether the latest one still leaves something out.
    pub still: bool,
}

async fn old_notices(db: &mut PgConnection, club: Uuid) -> Result<OldNotices> {
    Ok(sqlx::query_as(
        "WITH n AS (SELECT n.lacks, n.received_at, n.notice_id FROM billing.provider_notice n JOIN billing.provider_account v ON v.id = n.provider_account_id
             WHERE n.lacks IS NOT NULL AND n.received_at > now() - interval '31 days' AND (v.club_id = $1 OR EXISTS (SELECT 1 FROM billing.provider_account o
               WHERE o.club_id = $1 AND o.provider = v.provider AND o.settings ->> 'merchant_account' = v.settings ->> 'merchant_account')))
         SELECT count(*) AS heard, count(*) FILTER (WHERE lacks = 'payer') AS no_payer, count(*) FILTER (WHERE lacks = 'how') AS no_how,
           coalesce((SELECT lacks <> 'nothing' FROM n ORDER BY received_at DESC, notice_id DESC LIMIT 1), false) AS still FROM n",
    )
    .bind(club)
    .fetch_one(db)
    .await?)
}

impl PaymentsReady {
    /// Refuses while something is open that nobody took on by name.
    pub fn or_refuse(self) -> Result<()> {
        let open: i64 = self.blockers.iter().map(|b| b.count - b.accepted).sum();
        match open {
            0 => Ok(()),
            1 => Err(Error::conflict("Harbor cannot charge these members yet. One thing about their payments is still to be looked at.")),
            _ => Err(Error::conflict(format!("Harbor cannot charge these members yet. {open} things about their payments are still to be looked at."))),
        }
    }
}

/// One thing that stops the switch. Without an account it is about the whole club.
struct Found {
    problem: &'static str,
    account: Option<Uuid>,
    membership: Option<Uuid>,
    note: Option<String>,
    /// An exception that is older than this was about something else.
    since: Option<DateTime<Utc>>,
}

impl Found {
    fn new(problem: &'static str, account: Option<Uuid>, membership: Option<Uuid>) -> Found {
        Found { problem, account, membership, note: None, since: None }
    }
}

#[derive(FromRow)]
struct Member {
    id: Uuid,
    account_id: Uuid,
    method_id: Option<Uuid>,
    rule: Option<String>,
    invoice: bool,
    pays: bool,
    proof: Option<String>,
    expired: bool,
    finished: bool,
    merchant_differs: bool,
    /// The card is good at another club of the payer, which collects somewhere else.
    not_here: bool,
    provider_on: bool,
}

const MEMBERS: &str = "SELECT m.id, m.account_id, w.method_id, w.rule, a.collect = 'invoice' AS invoice,
    coalesce((SELECT bool_or(l.amount_minor > 0) FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND (l.ends_on IS NULL OR l.ends_on >= $2)), false)
      OR EXISTS (SELECT 1 FROM memberships.brought_price b WHERE b.membership_id = m.id AND b.amount_minor > 0 AND (b.ends_on IS NULL OR b.ends_on >= $2)) AS pays,
    -- one that runs out before the next run is no matter when the usual one can take over
    CASE WHEN x.proof = 'expiring' AND EXISTS (SELECT 1 FROM billing.payment_method u WHERE u.account_id = a.id AND u.id <> x.id AND u.is_default AND u.proof = 'matched' AND billing.usable(u, $2)) THEN 'matched' ELSE x.proof END AS proof, x.finished IS NOT NULL AS finished,
    coalesce(x.expires_on < $2, false) AS expired, coalesce(x.merchant_account <> (v.settings ->> 'merchant_account'), false) AS merchant_differs, v.id IS NOT NULL AS provider_on, coalesce(billing.stored_elsewhere(x), false) AS not_here
  FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id CROSS JOIN LATERAL billing.pays_with(m.id) w
    LEFT JOIN billing.payment_method x ON x.id = w.method_id
    LEFT JOIN billing.provider_account v ON v.club_id = m.club_id AND v.state = 'on' AND v.provider = x.provider AND x.kind = ANY(v.kinds)
  WHERE m.club_id = $1 AND m.account_id = ANY($3) AND m.state <> 'ended' AND (m.ends_on IS NULL OR m.ends_on >= $2) ORDER BY m.id";

/// Harbor may not see whom the old system still charges. It is watched after the switch as well.
const UNSEEN: &str = "old_charges_unseen";

/// Findings of the last lookup that are safe to charge.
const FINE: &str = "matched";

fn proof_problem(proof: Option<&str>) -> Option<&'static str> {
    match proof {
        None => Some("unproven"),
        Some(FINE) => None,
        Some(other) => harbor_core::paying::Finding::ALL.iter().map(|f| f.code()).find(|c| *c == other).or(Some("unproven")),
    }
}

impl Member {
    /// Why Harbor could not charge for this membership, or nothing.
    fn problem(&self) -> Option<&'static str> {
        if !self.pays || self.invoice {
            return None;
        }
        match self.rule.as_deref() {
            Some("no_method") => Some("no_method"),
            Some("no_usual") => Some("no_usual"),
            Some("several_usual") => Some("several_usual"),
            Some("other_payer") => Some("other_payer"),
            _ if !self.provider_on => Some("no_provider"),
            _ if self.not_here => Some("not_here"),
            _ if self.merchant_differs => Some("wrong_account"),
            _ if self.finished => Some("finished"),
            // It may have run out since it was looked up.
            _ if self.expired => Some("expired"),
            _ => proof_problem(self.proof.as_deref()),
        }
    }
}

/// Problems that go away when the payer stores another card. For the others somebody has to decide.
const NEEDS_ANOTHER: [&str; 7] = ["no_method", "not_here", "expired", "finished", "expiring", "not_found", "not_for_subscriptions"];

/// The payers of a club who have to store a way to pay.
pub(super) async fn need_another(db: &mut PgConnection, club: Uuid) -> Result<Vec<Uuid>> {
    let accounts: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.account WHERE club_id = $1").bind(club).fetch_all(&mut *db).await?;
    let today: NaiveDate = sqlx::query_scalar("SELECT billing.today($1)").bind(club).fetch_one(&mut *db).await?;
    let members: Vec<Member> = sqlx::query_as(MEMBERS).bind(club).bind(today).bind(&accounts).fetch_all(db).await?;
    Ok(members.iter().filter(|m| m.problem().is_some_and(|p| NEEDS_ANOTHER.contains(&p))).map(|m| m.account_id).collect())
}

/// Why Harbor may not see whom the old system goes on charging, or nothing once that is seen or somebody took it on.
/// What was taken on for some people counts for their turn alone. Before the turn is saved there is none to name.
pub async fn unseen_open(db: &mut PgConnection, club: Uuid, some_people: bool, turn: Option<Uuid>) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT billing.unseen_open($1, $2, $3)")
        .bind(club)
        .bind(if some_people { "people" } else { "club" })
        .bind(turn)
        .fetch_one(db)
        .await?)
}

/// The people a turn of the guided move brings over early. None for a turn of a whole club.
pub async fn payers_of(db: &mut PgConnection, turn: Uuid) -> Result<Option<Vec<Uuid>>> {
    let what: String = sqlx::query_scalar("SELECT what FROM platform.move_turn WHERE id = $1")
        .bind(turn)
        .fetch_optional(&mut *db)
        .await?
        .ok_or_else(|| Error::not_found("turn"))?;
    if what != "people" {
        return Ok(None);
    }
    Ok(Some(sqlx::query_scalar("SELECT person_id FROM platform.person_here WHERE turn_id = $1 AND ended_at IS NULL").bind(turn).fetch_all(db).await?))
}

/// What there is to look at. Without a list of payers it is everybody of the club whom Harbor does not charge yet.
async fn look(db: &mut PgConnection, club: Uuid, payers: Option<&[Uuid]>) -> Result<(Vec<Member>, Vec<Found>)> {
    let today: NaiveDate = sqlx::query_scalar("SELECT billing.today($1)").bind(club).fetch_one(&mut *db).await?;
    let accounts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM billing.account a WHERE a.club_id = $1 AND CASE WHEN $2::uuid[] IS NOT NULL THEN a.person_id = ANY($2)
           ELSE NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = a.person_id AND h.club_id = a.club_id AND h.ended_at IS NULL AND h.charge_from IS NOT NULL) END",
    )
    .bind(club)
    .bind(payers)
    .fetch_all(&mut *db)
    .await?;
    let members: Vec<Member> = sqlx::query_as(MEMBERS).bind(club).bind(today).bind(&accounts).fetch_all(&mut *db).await?;
    let mut found: Vec<Found> = members.iter().filter_map(|m| m.problem().map(|p| Found::new(p, Some(m.account_id), Some(m.id)))).collect();
    match last_run::hold(db, club, None).await? {
        // Said of each of them, so that taking it on for a few does not cover the whole club later.
        None if payers.is_some() => {
            let paying: HashSet<Uuid> = members.iter().filter(|m| m.pays).map(|m| m.account_id).collect();
            found.extend(paying.into_iter().map(|a| Found::new("no_last_run", Some(a), None)));
        }
        None if members.iter().any(|m| m.pays) => found.push(Found::new("no_last_run", None, None)),
        None => {}
        Some(run) => {
            // Who is charged with nothing yet is on the list for that, and not for another card as well.
            let undecided: HashSet<Uuid> =
                members.iter().filter(|m| matches!(m.problem(), Some("no_method" | "no_usual" | "several_usual" | "other_payer"))).map(|m| m.id).collect();
            let said = |c: &Compared<Uuid>| c.kind == LastRunKind::OtherMethod && c.membership.is_some_and(|m| undecided.contains(&m));
            let open = run.compared.iter().filter(|c| c.reason.is_none() && !said(c));
            found.extend(open.filter_map(|c| Some(Found::new(last_run::problem(c.kind)?, Some(c.payer), c.membership))));
        }
    }
    if members.iter().any(|m| m.pays) {
        let unseen: Option<String> = sqlx::query_scalar("SELECT billing.old_charges_unseen($1)").bind(club).fetch_one(&mut *db).await?;
        if unseen.is_some() {
            found.push(Found { note: unseen, ..Found::new(UNSEEN, None, None) });
        }
    }
    // What the old bills leave open has to be what the balance says, or one of the two is wrong.
    let differ: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT a.id FROM billing.account a JOIN (SELECT account_id, sum(open_minor) AS open FROM billing.old_invoice GROUP BY 1) i ON i.account_id = a.id
         LEFT JOIN billing.opening_balance b ON b.account_id = a.id WHERE a.club_id = $1 AND i.open > 0 AND i.open <> greatest(coalesce(b.amount_minor, 0), 0) ORDER BY 1",
    )
    .bind(club)
    .fetch_all(&mut *db)
    .await?;
    found.extend(differ.into_iter().map(|(a,)| Found::new("open_differs", Some(a), None)));
    // Days the old system billed more than once, or that meet days billed since.
    let twice: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT m.account_id, m.id FROM (SELECT membership_id, period_from, period_to FROM billing.old_payment UNION SELECT membership_id, period_from, period_to FROM billing.old_invoice) x
         JOIN memberships.membership m ON m.id = x.membership_id WHERE m.club_id = $1 AND x.period_from IS NOT NULL AND x.period_to >= $2::date - 62
           AND NOT EXISTS (SELECT 1 FROM billing.billed_days d WHERE d.membership_id = m.id AND d.first_day = x.period_from AND d.last_day = x.period_to) ORDER BY 1, 2",
    )
    .bind(club)
    .bind(today)
    .fetch_all(&mut *db)
    .await?;
    found.extend(twice.into_iter().map(|(a, m)| Found::new("days_billed_twice", Some(a), Some(m))));
    let mut accounts: HashSet<Uuid> = accounts.into_iter().collect();
    if payers.is_none() {
        accounts.extend(to_come(db, club).await?.into_keys());
    }
    found.retain(|f| f.account.is_none_or(|a| accounts.contains(&a)));
    // Rows of the last files that were not taken. Nobody can say what they would have changed.
    let refused: Vec<(String, i64, DateTime<Utc>)> = sqlx::query_as(
        "SELECT file, refused, finished_at FROM (SELECT DISTINCT ON (b.source, c ->> 'file') c ->> 'file' AS file, (c ->> 'refused')::bigint AS refused, b.finished_at FROM platform.import_batch b, jsonb_array_elements(b.counts) c
           WHERE b.state = 'done' AND jsonb_typeof(b.counts) = 'array' ORDER BY b.source, c ->> 'file', b.finished_at DESC) x
         WHERE refused > 0 AND file IN ('people', 'plans', 'memberships', 'membership_people', 'freezes', 'price_changes', 'payment_methods', 'balances', 'invoices', 'payments') ORDER BY 1",
    )
    .fetch_all(db)
    .await?;
    if !refused.is_empty() {
        let note = refused.iter().map(|(f, n, _)| format!("{n} in {f}.csv")).collect::<Vec<_>>().join(", ");
        let since = refused.iter().map(|r| r.2).max();
        found.push(Found { note: Some(note), since, ..Found::new("rows_refused", None, None) });
    }
    Ok((members, found))
}

/// Who took a problem on, and when.
type Taken = HashMap<(Option<Uuid>, Option<Uuid>, String), (Option<String>, DateTime<Utc>)>;

#[derive(FromRow)]
struct TakenOn {
    account_id: Option<Uuid>,
    membership_id: Option<Uuid>,
    problem: String,
    by_name: Option<String>,
    created_at: DateTime<Utc>,
}

/// What was taken on. For people who move first, that is also what was taken on for their turn.
async fn accepted(db: &mut PgConnection, club: Uuid, payers: Option<&[Uuid]>) -> Result<Taken> {
    let rows: Vec<TakenOn> = sqlx::query_as(
        "SELECT account_id, membership_id, problem, accepted_by ->> 'name' AS by_name, created_at FROM billing.switch_exception WHERE club_id = $1 AND settled_at IS NULL AND (covers = 'club'
           OR turn_id IN (SELECT h.turn_id FROM platform.person_here h WHERE h.club_id = $1 AND h.person_id = ANY($2) AND h.ended_at IS NULL))",
    )
    .bind(club)
    .bind(payers)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| ((r.account_id, r.membership_id, r.problem), (r.by_name, r.created_at))).collect())
}

fn key(f: &Found) -> (Option<Uuid>, Option<Uuid>, String) {
    (f.account, f.membership, f.problem.into())
}

fn taken_by<'a>(taken: &'a Taken, f: &Found) -> Option<&'a Option<String>> {
    taken.get(&key(f)).filter(|(_, at)| f.since.is_none_or(|s| *at >= s)).map(|(by, _)| by)
}

/// The state of a club's payments before Harbor charges anybody: counts, and everything that
/// still stands in the way. With a list of payers it is about those people alone.
pub async fn payments_ready(db: &mut PgConnection, club: Uuid, payers: Option<&[Uuid]>) -> Result<PaymentsReady> {
    let (members, found) = look(db, club, payers).await?;
    let taken = accepted(db, club, payers).await?;
    let mut blockers: BTreeMap<&str, Blocker> = BTreeMap::new();
    for f in &found {
        let b = blockers.entry(f.problem).or_insert_with(|| Blocker { problem: f.problem.into(), count: 0, accepted: 0 });
        b.count += 1;
        b.accepted += i64::from(taken_by(&taken, f).is_some());
    }
    let pays: Vec<&Member> = members.iter().filter(|m| m.pays).collect();
    let mut rules: BTreeMap<&str, i64> = BTreeMap::new();
    for m in &pays {
        *rules.entry(if m.invoice { "invoice" } else { m.rule.as_deref().unwrap_or("no_method") }).or_default() += 1;
    }
    let distinct = |ids: Vec<Uuid>| ids.into_iter().collect::<HashSet<_>>().len() as i64;
    let mut blockers: Vec<Blocker> = blockers.into_values().collect();
    blockers.sort_by_key(|b| std::cmp::Reverse(b.count - b.accepted));
    Ok(PaymentsReady {
        ready: blockers.iter().all(|b| b.accepted == b.count),
        memberships: pays.len() as i64,
        payers: distinct(pays.iter().map(|m| m.account_id).collect()),
        proven: distinct(pays.iter().filter(|m| m.proof.as_deref() == Some(FINE)).filter_map(|m| m.method_id).collect()),
        rules: rules.into_iter().map(|(rule, count)| RuleCount { rule: rule.into(), count }).collect(),
        blockers,
        notices: old_notices(db, club).await?,
    })
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReadyFind {
    /// A turn of the guided move. Only the people it brings over early count then.
    pub turn: Option<Uuid>,
}

async fn of_turn(db: &mut PgConnection, club: Uuid, turn: Option<Uuid>) -> Result<Option<Vec<Uuid>>> {
    let Some(turn) = turn else { return Ok(None) };
    let here: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.move_turn t JOIN platform.move m ON m.id = t.move_id WHERE t.id = $1 AND m.club_id = $2)")
            .bind(turn)
            .bind(club)
            .fetch_one(&mut *db)
            .await?;
    if !here {
        return Err(Error::not_found("turn"));
    }
    payers_of(db, turn).await
}

/// Whether Harbor can take over a club's payments, and what stands in the way.
#[utoipa::path(get, path = "/v1/clubs/{id}/moving/ready", operation_id = "readPaymentsReady", tag = "Moving payments", params(("id" = Uuid, Path), ReadyFind), responses((status = 200, body = PaymentsReady)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<ReadyFind>) -> Result<Json<PaymentsReady>> {
    caller.need_at("billing.read", id)?;
    let mut db = one_moment(&app.pool).await?;
    let payers = of_turn(&mut db, id, q.turn).await?;
    Ok(Json(payments_ready(&mut db, id, payers.as_deref()).await?))
}

#[derive(Serialize, ToSchema)]
pub struct Open {
    pub problem: String,
    pub account_id: Option<Uuid>,
    pub membership_id: Option<Uuid>,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub plan: Option<String>,
    pub note: Option<String>,
    /// Who took it on.
    pub accepted_by: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OpenFind {
    pub turn: Option<Uuid>,
    pub problem: Option<String>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

/// Everything that stands in the way, by person.
#[utoipa::path(get, path = "/v1/clubs/{id}/moving/open", operation_id = "listOpenPayments", tag = "Moving payments", params(("id" = Uuid, Path), OpenFind), responses((status = 200, body = [Open])))]
pub async fn open(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<OpenFind>) -> Result<Json<Vec<Open>>> {
    caller.need_at("billing.read", id)?;
    let mut db = one_moment(&app.pool).await?;
    let payers = of_turn(&mut db, id, q.turn).await?;
    let (_, found) = look(&mut db, id, payers.as_deref()).await?;
    let taken = accepted(&mut db, id, payers.as_deref()).await?;
    let sql = format!("SELECT a.id, a.person_id, {PAYER} FROM billing.account a WHERE a.club_id = $1");
    let rows: Vec<(Uuid, Option<Uuid>, Option<String>)> = sqlx::query_as(fixed(sql)).bind(id).fetch_all(&mut *db).await?;
    let new = to_come(&mut db, id).await?.into_iter().map(|(a, c)| (a, (None, Some(c.name))));
    let names: HashMap<Uuid, (Option<Uuid>, Option<String>)> = rows.into_iter().map(|(a, p, n)| (a, (p, n))).chain(new).collect();
    let plans: HashMap<Uuid, String> =
        sqlx::query_as("SELECT m.id, p.name FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id WHERE m.club_id = $1")
            .bind(id)
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
    let mut out: Vec<Open> = found
        .into_iter()
        .filter(|f| q.problem.as_deref().is_none_or(|p| p == f.problem))
        .map(|f| {
            let (person_id, payer) = f.account.and_then(|a| names.get(&a).cloned()).unwrap_or_default();
            Open {
                accepted_by: taken_by(&taken, &f).map(|by| by.clone().unwrap_or_default()),
                problem: f.problem.into(),
                account_id: f.account,
                membership_id: f.membership,
                person_id,
                payer,
                plan: f.membership.and_then(|m| plans.get(&m).cloned()),
                note: f.note,
            }
        })
        .collect();
    out.sort_by(|a, b| (a.accepted_by.is_some(), &a.problem, &a.payer).cmp(&(b.accepted_by.is_some(), &b.problem, &b.payer)));
    Ok(Json(out.into_iter().skip(q.offset.unwrap_or(0)).take(q.limit.unwrap_or(100).clamp(1, 1000)).collect()))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Accept {
    pub problem: String,
    pub account_id: Option<Uuid>,
    pub membership_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewExceptions {
    /// Each one by itself. There is no way to accept all of a kind at once.
    pub accept: Vec<Accept>,
    /// The turn of the guided move whose list this is about, for people who come early.
    pub turn: Option<Uuid>,
    /// `people` when something about the whole club is only taken on for those who move first, and
    /// this is said before the first turn. It counts for the next turn, and every other one is asked again.
    pub covers: Option<String>,
    /// Why it is fine, or who takes care of it.
    pub note: String,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct SwitchException {
    pub id: Uuid,
    pub problem: String,
    pub account_id: Option<Uuid>,
    pub membership_id: Option<Uuid>,
    pub payer: Option<String>,
    /// `club`, or `people` when it was only taken on for those who move first.
    pub covers: String,
    /// Their turn. Empty while it waits for the next one.
    pub group: Option<String>,
    pub note: String,
    pub accepted_by: Option<String>,
    pub created_at: DateTime<Utc>,
}

async fn all(db: &mut PgConnection, club: Uuid) -> Result<Vec<SwitchException>> {
    let sql = format!(
        "SELECT x.id, x.problem, x.account_id, x.membership_id, (SELECT {PAYER} FROM billing.account a WHERE a.id = x.account_id) AS payer, x.covers, (SELECT name FROM platform.move_turn WHERE id = x.turn_id) AS \"group\", x.note, x.accepted_by ->> 'name' AS accepted_by, x.created_at
         FROM billing.switch_exception x WHERE x.club_id = $1 ORDER BY x.created_at DESC, x.id"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(club).fetch_all(db).await?)
}

/// What somebody took on by name before the switch.
#[utoipa::path(get, path = "/v1/clubs/{id}/moving/exceptions", operation_id = "listSwitchExceptions", tag = "Moving payments", params(("id" = Uuid, Path)), responses((status = 200, body = [SwitchException])))]
pub async fn exceptions(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<SwitchException>>> {
    caller.need_at("billing.read", id)?;
    Ok(Json(all(&mut *app.pool.acquire().await?, id).await?))
}

/// Take on listed people by name, so that they no longer stop the switch. Needs `billing.refund`.
#[utoipa::path(post, path = "/v1/clubs/{id}/moving/exceptions", operation_id = "acceptSwitchExceptions", tag = "Moving payments", params(("id" = Uuid, Path)), request_body = NewExceptions,
    responses((status = 201, body = [SwitchException]), (status = 422, body = Problem)))]
pub async fn accept(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<NewExceptions>) -> Result<Answer> {
    caller.need_at("billing.refund", id)?;
    caller.proved_person()?;
    let note = body.note.trim();
    if note.is_empty() {
        return Err(Error::invalid("note", "Say why this is fine, or who takes care of it."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/clubs/{id}/moving/exceptions"));
    let tx = &mut change.tx;
    let payers = of_turn(tx, id, body.turn).await?;
    let early = payers.is_some() || body.covers.as_deref() == Some("people");
    let (_, found) = look(tx, id, payers.as_deref()).await?;
    let actor = caller.actor();
    let part = (body.accept.len() > 1).then(Uuid::now_v7);
    let new = to_come(tx, id).await?;
    for a in &body.accept {
        let Some(open) = found.iter().find(|f| key(f) == (a.account_id, a.membership_id, a.problem.clone())) else {
            return Err(Error::invalid("accept", "One of these is not on the list any more. Load it again."));
        };
        // What is taken on about a company is kept with its account, so it needs one now.
        if let Some(c) = a.account_id.and_then(|a| new.get(&a)) {
            account_for(tx, (id, &c.currency), None, Some(c.company)).await?;
        }
        let covers = if early && a.account_id.is_none() { "people" } else { "club" };
        sqlx::query(
            "INSERT INTO billing.switch_exception (id, club_id, account_id, membership_id, problem, note, accepted_by, said, covers, turn_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             ON CONFLICT (club_id, account_id, membership_id, problem, covers, turn_id) DO UPDATE SET note = excluded.note, accepted_by = excluded.accepted_by, said = excluded.said, created_at = now(),
               settled_at = NULL, settled_by = NULL, settled_why = NULL",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(a.account_id)
        .bind(a.membership_id)
        .bind(&a.problem)
        .bind(note)
        .bind(&actor)
        .bind(&open.note)
        .bind(covers)
        .bind(body.turn.filter(|_| covers == "people" && payers.is_some()))
        .execute(&mut **tx)
        .await?;
        let person: Option<Uuid> =
            sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(a.account_id).fetch_optional(&mut **tx).await?.flatten();
        audit(
            tx,
            &actor,
            "switch_exception.accepted",
            ("club", id),
            person,
            None,
            Some(json!({ "problem": a.problem, "with_id": a.membership_id, "reason": note, "says": open.note, "covers": covers, "part_of": part })),
        )
        .await?;
    }
    if let Some(part) = part {
        let about = json!({ "count": body.accept.len(), "part_of": part });
        audit(tx, &actor, "switch_exceptions.accepted", ("club", id), None, None, Some(about)).await?;
    }
    let answer = Answer::unversioned(StatusCode::CREATED, &all(tx, id).await?)?;
    change.finish(&app, answer).await
}

/// Take an exception back, so that it stops the switch again.
#[utoipa::path(delete, path = "/v1/switch-exceptions/{id}", operation_id = "withdrawSwitchException", tag = "Moving payments", params(("id" = Uuid, Path)), responses((status = 204)))]
pub async fn withdraw(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<StatusCode> {
    caller.need_any(&["billing.refund"])?;
    let mut tx = app.pool.begin().await?;
    let row: Option<(Uuid, String, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT x.club_id, x.problem, x.membership_id, (SELECT person_id FROM billing.account WHERE id = x.account_id) FROM billing.switch_exception x WHERE x.id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let (club, problem, membership, person) = row.ok_or_else(|| Error::not_found("exception"))?;
    caller.need_of("billing.refund", club, "exception")?;
    if charged_because(&mut tx, id).await? {
        return Err(Error::conflict("Harbor charges people because of this already. Say how it was settled instead."));
    }
    sqlx::query("DELETE FROM billing.switch_exception WHERE id = $1").bind(id).execute(&mut *tx).await?;
    let about = json!({ "problem": problem, "with_id": membership });
    audit(&mut tx, &caller.actor(), "switch_exception.withdrawn", ("club", club), person, None, Some(about)).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Whether Harbor charges anybody because somebody took on that it may not see the old system's
/// charges. For the whole club that is not anybody whose turn has a decision of its own.
async fn charged_because(db: &mut PgConnection, exception: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM billing.switch_exception e WHERE e.id = $1 AND e.problem = $2 AND (
             (e.covers = 'club' AND EXISTS (SELECT 1 FROM platform.run_by r WHERE r.club_id = e.club_id AND r.area = 'payments' AND r.charge_from IS NOT NULL))
             OR EXISTS (SELECT 1 FROM platform.person_here h WHERE h.club_id = e.club_id AND h.ended_at IS NULL AND h.charge_from IS NOT NULL AND CASE e.covers WHEN 'people' THEN h.turn_id = e.turn_id
               ELSE NOT EXISTS (SELECT 1 FROM billing.switch_exception o WHERE o.turn_id = h.turn_id AND o.problem = e.problem AND o.settled_at IS NULL) END)))",
    )
    .bind(exception)
    .bind(UNSEEN)
    .fetch_one(db)
    .await?)
}

/// A club where Harbor may not see whom the old system charges, and who took that on.
#[derive(Serialize, FromRow, ToSchema)]
pub struct Unseen {
    /// The exception, to settle it with.
    pub id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    /// `club`, or `people` when it was only taken on for those who move first.
    pub covers: String,
    /// Their turn. Empty while it waits for the next one.
    pub group: Option<String>,
    /// How many people move in that turn, or pay at the club.
    pub size: Option<i64>,
    /// What Harbor cannot see, and what to do meanwhile.
    pub said: String,
    pub note: String,
    pub accepted_by: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UnseenFind {
    pub club_id: Option<Uuid>,
}

/// Clubs that moved although Harbor may not see whom the old system charges, until that is settled.
#[utoipa::path(get, path = "/v1/billing/unseen", operation_id = "listUnseenCharges", tag = "Moving payments", params(UnseenFind), responses((status = 200, body = Vec<Unseen>)))]
pub async fn unseen(State(app): State<App>, caller: Caller, Query(q): Query<UnseenFind>) -> Result<Json<Vec<Unseen>>> {
    let clubs = caller.clubs("billing.read")?;
    Ok(Json(
        sqlx::query_as(
            "SELECT e.id, e.club_id, c.name AS club, e.covers, t.name AS \"group\",
               CASE WHEN e.covers = 'club' THEN (SELECT count(DISTINCT m.account_id) FROM memberships.membership m WHERE m.club_id = e.club_id AND m.state <> 'ended')
                 WHEN t.id IS NOT NULL THEN (SELECT count(*) FROM platform.person_here h WHERE h.turn_id = t.id) END AS size, coalesce(e.said, '') AS said, e.note, e.accepted_by ->> 'name' AS accepted_by, e.created_at
             FROM billing.switch_exception e JOIN platform.club c ON c.id = e.club_id LEFT JOIN platform.move_turn t ON t.id = e.turn_id
             WHERE e.problem = $3 AND e.settled_at IS NULL AND ($1::uuid[] IS NULL OR e.club_id = ANY($1)) AND ($2::uuid IS NULL OR e.club_id = $2) ORDER BY e.created_at, e.id",
        )
        .bind(clubs)
        .bind(q.club_id)
        .bind(UNSEEN)
        .fetch_all(&app.pool)
        .await?,
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SettleUnseen {
    pub reason: String,
}

/// Say that the old system charges nobody of a club any more, so that nobody has to compare. Needs `billing.refund`.
#[utoipa::path(post, path = "/v1/switch-exceptions/{id}/settle", operation_id = "settleUnseenCharges", tag = "Moving payments", params(("id" = Uuid, Path)), request_body = SettleUnseen,
    responses((status = 200, body = SettleUnseen), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn settle(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<SettleUnseen>) -> Result<Answer> {
    caller.need_any(&["billing.refund"])?;
    caller.proved_person()?;
    let why = reason(&body.reason)?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.switch_exception WHERE id = $1 AND problem = $2")
        .bind(id)
        .bind(UNSEEN)
        .fetch_optional(&app.pool)
        .await?;
    let club = club.ok_or_else(|| Error::not_found("exception"))?;
    caller.need_of("billing.refund", club, "exception")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/switch-exceptions/{id}/settle"));
    let tx = &mut change.tx;
    if !charged_because(tx, id).await? {
        return Err(Error::conflict("Harbor charges nobody because of this yet. Take the exception back instead."));
    }
    let settled = sqlx::query("UPDATE billing.switch_exception SET settled_at = now(), settled_by = $2, settled_why = $3 WHERE id = $1 AND settled_at IS NULL")
        .bind(id)
        .bind(caller.actor())
        .bind(why)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    if settled == 0 {
        return Err(Error::conflict("This is settled already."));
    }
    audit(tx, &caller.actor(), "switch_exception.settled", ("club", club), None, None, Some(json!({ "problem": UNSEEN, "reason": why }))).await?;
    let answer = Answer::unversioned(StatusCode::OK, &body)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PaysWith {
    pub membership_id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub plan: String,
    /// As in `readPaymentsReady`.
    pub rule: String,
    pub method_id: Option<Uuid>,
    pub method: Option<String>,
    /// What the old system named, when that is not what is used.
    pub named: Option<String>,
    pub proof: Option<String>,
    pub paid_through: Option<NaiveDate>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PaysFind {
    pub rule: Option<String>,
    pub search: Option<String>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

/// What each membership is paid with, and which rule decided it.
#[utoipa::path(get, path = "/v1/clubs/{id}/moving/pays-with", operation_id = "listPaysWith", tag = "Moving payments", params(("id" = Uuid, Path), PaysFind), responses((status = 200, body = [PaysWith])))]
pub async fn pays_with(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<PaysFind>) -> Result<Json<Vec<PaysWith>>> {
    caller.need_at("billing.read", id)?;
    let findable = findable("a.person_id");
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).map(|s| crate::people::like(&s));
    let sql = format!(
        "SELECT m.id AS membership_id, a.id AS account_id, a.person_id, {PAYER} AS payer, p.name AS plan, w.rule, w.method_id, x.label AS method,
           CASE WHEN w.rule IN ('usual_instead', 'other_payer') THEN coalesce((SELECT label FROM billing.payment_method WHERE id = m.payment_method_id), m.payment_method_was) END AS named, x.proof, m.billed_through AS paid_through
         FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN catalog.plan p ON p.id = m.plan_id CROSS JOIN LATERAL billing.pays_with(m.id) w LEFT JOIN billing.payment_method x ON x.id = w.method_id
         WHERE m.club_id = $1 AND m.state <> 'ended' AND ($2::text IS NULL OR w.rule = $2) AND ($3::text IS NULL OR {findable}lower({PAYER}) LIKE $3) ORDER BY payer, m.id LIMIT $4 OFFSET $5"
    );
    Ok(Json(
        sqlx::query_as(fixed(sql))
            .bind(id)
            .bind(&q.rule)
            .bind(&search)
            .bind(q.limit.unwrap_or(50).clamp(1, 200))
            .bind(q.offset.unwrap_or(0).max(0))
            .fetch_all(&app.pool)
            .await?,
    ))
}
