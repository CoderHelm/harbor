//! Who is at a billing run, and how often it was tried. A run that did not reach its end is taken up
//! again by the regular work, and waits for a person after a few tries that came no further.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::fees::{self, KEY, Which};
use super::owed::{self, month_of};
use super::payments::NOT_OURS;
use super::{harbor, missed};
use crate::app::App;
use crate::change::event;
use crate::db::{fixed, lock_key};
use crate::error::{BUSY, Error, Result};
use crate::zones::UNSURE;

/// So often Harbor tries by itself.
pub(super) const MOST: i32 = 5;

/// How many minutes it waits after each of them, so that a run outlives more than an hour of trouble.
const WAITS: [i32; 4] = [1, 5, 15, 60];

/// After a try that found somebody else at the run, or no database.
pub(super) const SOON: Duration = Duration::from_secs(60);

const STOPPED: &str = "Harbor itself stopped before the end each time.";
const CUT_OFF: &str = "The connection to the database was lost.";
const CLOCK: &str = "Harbor and its database do not agree on the clock of this club, so nothing is billed until they do.";

/// A try that left somebody out.
#[derive(Clone, Copy)]
pub(super) struct Missed {
    pub why: &'static str,
    /// It went wrong at the same payer as often as Harbor tries by itself.
    pub often: bool,
}

/// The connection broke, or there was none to be had.
pub(super) fn is_cut_off(e: &Error) -> bool {
    let Error::Broken(e) = e else { return false };
    match e.downcast_ref::<sqlx::Error>() {
        // 08 is a broken connection, and 57P a database that is stopping or starting.
        Some(sqlx::Error::Database(e)) => e.code().is_some_and(|c| c.starts_with("08") || c.starts_with("57P")),
        Some(sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::WorkerCrashed) => true,
        _ => false,
    }
}

/// What staff are told. The rest is in the program's own log.
pub(super) fn words(e: &Error) -> &'static str {
    if is_cut_off(e) {
        return CUT_OFF;
    }
    match e {
        Error::Told(p) if p.kind == super::payments::BEING_ASKED => "A payment of somebody here was being asked for at that moment.",
        Error::Told(p) if p.detail == BUSY => "Somebody else was changing the same thing for too long.",
        Error::Told(p) if p.kind == UNSURE => CLOCK,
        _ => "Something went wrong in Harbor, and its log says what.",
    }
}

/// The right to work on a run. The lock belongs to this connection, so it ends with whoever holds it.
pub(super) struct Mine {
    run: Uuid,
    held_by: PgConnection,
    tries: i32,
    /// How many payers were left when this try began.
    waiting: i32,
}

fn key(run: Uuid) -> i64 {
    lock_key(&format!("billing run {run}"))
}

/// None when somebody else is at it and does not end within a few seconds.
pub(super) async fn take(app: &App, run: Uuid) -> Result<Option<Mine>> {
    let mut held_by = app.pool.acquire().await?.detach();
    // A server that lost its power says no goodbye, so the database has to find out by itself. This connection is
    // quiet while many payers are charged, which can take longer than a team's connections may be.
    sqlx::raw_sql("SET idle_session_timeout = '20min'; SET tcp_keepalives_idle = 30; SET tcp_keepalives_interval = 10; SET tcp_keepalives_count = 3; SET lock_timeout = '5s'")
        .execute(&mut held_by)
        .await?;
    match sqlx::query("SELECT pg_advisory_lock($1)").bind(key(run)).execute(&mut held_by).await {
        Ok(_) => Ok(Some(Mine { run, held_by, tries: 0, waiting: 0 })),
        Err(e) if e.as_database_error().and_then(|e| e.code()).as_deref() == Some("55P03") => {
            held_by.close().await?;
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// Whether a run is free to be taken up.
pub(super) async fn nobody_at(app: &App, run: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)").bind(key(run)).fetch_one(&app.pool).await?)
}

/// How many payers are still to be billed or charged, and how many are being charged.
async fn left(db: &mut PgConnection, run: Uuid) -> sqlx::Result<(i32, i32)> {
    sqlx::query_as("SELECT count(*) FILTER (WHERE state IN ('new', 'invoiced'))::int, count(*) FILTER (WHERE state = 'charging')::int FROM billing.run_item WHERE run_id = $1")
        .bind(run)
        .fetch_one(db)
        .await
}

/// When a run is to be tried again, as long as that is still to come.
pub(super) async fn waits_until(app: &App, run: Uuid) -> Result<Option<DateTime<Utc>>> {
    let sql = "SELECT w.next_at FROM billing.run_work w JOIN billing.run r ON r.id = w.run_id WHERE r.id = $1 AND r.state = 'running' AND w.next_at > now()";
    Ok(sqlx::query_scalar(sql).bind(run).fetch_optional(&app.pool).await?)
}

/// Whether a run still goes on and has somebody to bill or charge.
pub(super) async fn somebody_left(app: &App, run: Uuid) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id WHERE r.id = $1 AND r.state = 'running' AND i.state IN ('new', 'invoiced'))";
    Ok(sqlx::query_scalar(sql).bind(run).fetch_one(&app.pool).await?)
}

impl Mine {
    /// Counts this try. False when there is nothing to do, or when it was tried too often.
    pub async fn begin(&mut self, app: &App) -> Result<bool> {
        let mut tx = app.pool.begin().await?;
        let running: Option<bool> =
            sqlx::query_scalar("SELECT true FROM billing.run WHERE id = $1 AND state = 'running'").bind(self.run).fetch_optional(&mut *tx).await?;
        if running.is_none() {
            return Ok(false);
        }
        let (waiting, charging) = left(&mut tx, self.run).await?;
        // Coming back only to ask about a payment is no new try.
        let counts = waiting > 0 || charging == 0;
        self.tries = sqlx::query_scalar(
            "INSERT INTO billing.run_work AS w (run_id, tries, waiting) VALUES ($1, 1, $2) ON CONFLICT (run_id) DO UPDATE SET waiting = excluded.waiting, updated_at = now(), next_at = NULL,
               tries = CASE WHEN NOT $3 THEN w.tries WHEN excluded.waiting < w.waiting THEN 1 ELSE w.tries + 1 END RETURNING tries",
        )
        .bind(self.run)
        .bind(waiting)
        .bind(counts)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        self.waiting = waiting;
        if self.tries > MOST {
            self.not_done(app, Missed { why: STOPPED, often: true }).await?;
            return Ok(false);
        }
        Ok(true)
    }

    /// Whether the lock is still held. Without it somebody else may be at the run.
    pub async fn still(&mut self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&mut self.held_by).await?;
        Ok(())
    }

    /// Time ran out, which is no trouble.
    pub async fn late(&self, app: &App) -> Result<()> {
        sqlx::query("UPDATE billing.run_work SET tries = 0, next_at = NULL, updated_at = now() WHERE run_id = $1").bind(self.run).execute(&app.pool).await?;
        Ok(())
    }

    /// Says on the run what went wrong, and when it is tried again. Pauses it when it was tried often enough. A try that brought
    /// somebody further begins the count anew, so that small troubles in a large run do not add up. A clock that is not certain is
    /// no failed try: the run waits until it is, however long that takes, and nobody has to let it go on.
    pub async fn not_done(&self, app: &App, missed: Missed) -> Result<Option<DateTime<Utc>>> {
        let mut tx = app.pool.begin().await?;
        let waiting = left(&mut tx, self.run).await?.0;
        let clock = missed.why == CLOCK;
        let tries = if waiting < self.waiting { 0 } else { self.tries - i32::from(clock) };
        let pause = !clock && (missed.often || tries >= MOST);
        let who = match waiting {
            0 => "nobody is waiting, but the run did not reach its end".to_string(),
            1 => "1 payer is not done yet".into(),
            n => format!("{n} payers are not done yet"),
        };
        let says = if pause {
            format!("Harbor tried {MOST} times, and {who}. {} See who is waiting, and then go on.", missed.why)
        } else {
            let who = who.replacen("nobody", "Nobody", 1);
            format!("{who}. {}", missed.why)
        };
        let version: Option<i32> = sqlx::query_scalar(
            "UPDATE billing.run SET failure = $2, state = CASE WHEN $3 THEN 'paused' ELSE state END, updated_at = CASE WHEN $3 THEN now() ELSE updated_at END, version = version + 1
             WHERE id = $1 AND state = 'running' AND ($3 OR failure IS DISTINCT FROM $2) RETURNING version",
        )
        .bind(self.run)
        .bind(says)
        .bind(pause)
        .fetch_optional(&mut *tx)
        .await?;
        if let (true, Some(version)) = (pause, version) {
            tracing::warn!(run = %self.run, "a billing run paused after several tries");
            event(&mut tx, &harbor(), "billing_run.trouble", ("billing_run", self.run), version, json!({})).await?;
        }
        // One payer may have had more tries than the run since it last came further.
        let next = sqlx::query_scalar(
            "UPDATE billing.run_work SET tries = $2, waiting = $3, updated_at = now(), next_at = CASE WHEN NOT $4 THEN now() + make_interval(mins => ($5::int[])[
               least(cardinality($5::int[]), greatest(1, $2, (SELECT max(tries) FROM billing.run_item WHERE run_id = $1 AND state IN ('new', 'invoiced'))))]) END WHERE run_id = $1 RETURNING next_at",
        )
        .bind(self.run)
        .bind(tries)
        .bind(waiting)
        .bind(pause)
        .bind(if clock { &WAITS[..1] } else { &WAITS[..] })
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        tx.commit().await?;
        Ok(next)
    }

    pub async fn let_go(self) {
        if let Err(e) = crate::db::let_go(self.held_by, key(self.run)).await {
            tracing::warn!(run = %self.run, error = %e, "the connection that held a billing run did not end well");
        }
    }
}

/// Payers who were not billed for a month and still owe something for it.
#[derive(Serialize, ToSchema)]
pub struct LeftOutOfRun {
    /// The run that left them out. Empty when no run waits for an answer about them.
    pub run_id: Option<Uuid>,
    /// The first day of the month that is not billed.
    pub month: NaiveDate,
    pub payers: i64,
}

/// What was not billed at one club and is still open.
#[derive(Default)]
pub(super) struct StillOpen {
    /// The newest month first.
    pub runs: Vec<LeftOutOfRun>,
    /// Payers among them whom the newest run does not count, each once.
    pub older: i64,
    /// Memberships from another system when nobody knows until when it billed them.
    pub no_last_day: i64,
}

#[derive(FromRow)]
pub(super) struct Held {
    pub club_id: Uuid,
    pub run_id: Uuid,
    pub month: NaiveDate,
    pub account_id: Uuid,
    pub memberships: Vec<Uuid>,
    pub bookings: Vec<Uuid>,
}

/// Payers whom finished runs left out, the newest month first. The question skips those whose days were billed since, which are
/// nearly all of them. Whoever another system charges is not among them.
pub(super) async fn held(db: &mut PgConnection, clubs: Option<&[Uuid]>, only: Option<Uuid>) -> Result<Vec<Held>> {
    let sql = format!(
        "SELECT r.club_id, r.id AS run_id, r.period_start AS month, i.account_id, i.memberships, ARRAY(SELECT (l ->> 'booking_id')::uuid FROM jsonb_array_elements(i.lines) l WHERE l ->> 'booking_id' IS NOT NULL) AS bookings
         FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id
         WHERE i.state = 'held' AND (i.tries > 0 OR i.note IS DISTINCT FROM '{NOT_OURS}') AND r.kind = 'bill' AND r.state = 'done' AND ($1::uuid[] IS NULL OR r.club_id = ANY($1)) AND ($2::uuid IS NULL OR $2 = ANY(i.memberships))
           AND (EXISTS (SELECT 1 FROM memberships.membership m WHERE m.id = ANY(i.memberships) AND (m.billed_through IS NULL OR m.billed_through + 1 < r.period_start + interval '1 month'
               OR EXISTS (SELECT 1 FROM memberships.membership_addon WHERE membership_id = m.id)
               OR EXISTS (SELECT 1 FROM memberships.membership_change WHERE membership_id = m.id AND kind IN ('buy_out', 'add_addon'))
               OR EXISTS (SELECT 1 FROM memberships.membership_start s WHERE s.membership_id = m.id AND s.life -> 'charges' <> '[]'
                 AND NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = 'once:' || m.id))))
             OR EXISTS (SELECT 1 FROM jsonb_array_elements(i.lines) l WHERE l ->> 'booking_id' IS NOT NULL AND NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = '{KEY}' || (l ->> 'booking_id'))))
         ORDER BY r.club_id, r.period_start DESC, r.finished_at DESC, r.id"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(clubs).bind(only).fetch_all(db).await?)
}

/// Which runs are asked about a membership. The newest one answers for its month and the one before, and an older one only for what no
/// newer one reaches.
#[derive(Default)]
pub(super) struct Reach(HashMap<(Uuid, Uuid), Vec<NaiveDate>>);

impl Reach {
    /// Runs have to come newest month first.
    pub fn asks(&mut self, club: Uuid, membership: Uuid, month: NaiveDate) -> bool {
        let asked = self.0.entry((club, membership)).or_default();
        let new = !asked.iter().any(|run| owed::reaches(*run, month));
        if new {
            asked.push(month);
        }
        new
    }
}

/// Whoever was not billed for a month, by club, until they are billed, owe nothing for these days any more, or somebody decides.
/// This says who is named, who is counted and which clubs are found, so that all three say the same.
///
/// Each month of a membership is with the newest run that left it out. What it still owes is worked out the way a run does it.
pub(super) async fn still_open(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<HashMap<Uuid, StillOpen>> {
    let mut out = look(db, clubs, true).await?;
    for (club, many) in Box::pin(missed::no_last_day(db, clubs)).await? {
        out.entry(club).or_default().no_last_day = many;
    }
    Ok(out)
}

/// `passed_over` also finds the days that are kept until a person decides.
async fn look(db: &mut PgConnection, clubs: Option<&[Uuid]>, passed_over: bool) -> Result<HashMap<Uuid, StillOpen>> {
    let held = held(db, clubs, None).await?;
    let kept = if passed_over { owed::kept(db, clubs, None).await? } else { Vec::new() };
    if held.is_empty() && kept.is_empty() {
        return Ok(HashMap::new());
    }
    // What is asked of which run.
    let (mut days, mut runs, mut reach) = (Vec::new(), Vec::new(), Reach::default());
    let mut fees: HashMap<(Uuid, Uuid), Uuid> = HashMap::new();
    for h in &held {
        for id in &h.memberships {
            if reach.asks(h.club_id, *id, h.month) {
                days.push((h.club_id, h.month, *id));
                runs.push(h.run_id);
            }
        }
        for id in &h.bookings {
            fees.entry((h.club_id, *id)).or_insert(h.run_id);
        }
    }
    let waits: HashSet<_> = kept.iter().flat_map(|k| &k.1).map(|o| (o.membership_id, o.what, o.from)).collect();
    let owes = |o: &owed::Owed| o.amount() != 0 && !waits.contains(&(o.membership_id, o.what, o.from));
    let found = owed::each(db, &days).await?;
    let mut open: HashSet<(Uuid, Uuid)> =
        days.iter().zip(runs).zip(found).filter(|(_, found)| found.iter().any(owes)).map(|((d, run), _)| (run, d.2)).collect();
    if !fees.is_empty() {
        let asked: Vec<Uuid> = fees.keys().map(|k| k.1).collect();
        let found = fees::open(db, None::<Uuid>, Which { bookings: Some(&asked), ..Which::default() }).await?;
        open.extend(found.iter().filter_map(|f| Some((*fees.get(&(f.club_id, f.booking_id))?, f.booking_id))));
    }

    // Who waits for which month at which club, with the memberships and bookings it is about.
    let mut found: Vec<(Uuid, Option<Uuid>, NaiveDate, Uuid, Vec<Uuid>)> = Vec::new();
    for h in &held {
        let mine: Vec<Uuid> = h.memberships.iter().chain(&h.bookings).filter(|id| open.contains(&(h.run_id, **id))).copied().collect();
        if !mine.is_empty() {
            found.push((h.club_id, Some(h.run_id), h.month, h.account_id, mine));
        }
    }
    for (row, owed) in &kept {
        found.extend(owed.iter().map(|o| (row.club_id, None, month_of(o.from).0, o.account_id, vec![row.membership_id])));
    }

    let sql = "SELECT DISTINCT ON (club_id) club_id, left_who FROM billing.run WHERE kind = 'bill' AND state <> 'dropped' AND club_id = ANY($1) ORDER BY club_id, created_at DESC, id DESC";
    let clubs: Vec<Uuid> = found.iter().map(|f| f.0).collect::<HashSet<_>>().into_iter().collect();
    let newest: HashMap<Uuid, Vec<Uuid>> = sqlx::query_as::<_, (Uuid, Vec<Uuid>)>(sql).bind(clubs).fetch_all(&mut *db).await?.into_iter().collect();
    let mut out: HashMap<Uuid, StillOpen> = HashMap::new();
    let mut named = HashSet::new();
    // Whether the newest run counts them, for each payer.
    let mut payers: HashMap<(Uuid, Uuid), bool> = HashMap::new();
    for (club, run_id, month, account, mine) in found {
        let counted = newest.get(&club).is_some_and(|who| who.contains(&account) || mine.iter().any(|id| who.contains(id)));
        *payers.entry((club, account)).or_default() |= counted;
        if !named.insert((club, run_id, month, account)) {
            continue;
        }
        let runs = &mut out.entry(club).or_default().runs;
        match runs.iter_mut().find(|l| (l.run_id, l.month) == (run_id, month)) {
            Some(run) => run.payers += 1,
            None => runs.push(LeftOutOfRun { run_id, month, payers: 1 }),
        }
    }
    for ((club, _), counted) in payers {
        out.entry(club).or_default().older += i64::from(!counted);
    }
    out.values_mut().for_each(|o| o.runs.sort_by_key(|l| std::cmp::Reverse(l.month)));
    Ok(out)
}

/// Whether a run for a month would still bill somebody whom one left out.
pub(super) async fn run_can_bill(db: &mut PgConnection, club: Uuid, month: NaiveDate) -> Result<bool> {
    Ok(look(db, Some(&[club]), false).await?.remove(&club).unwrap_or_default().runs.iter().any(|l| l.month == month))
}
