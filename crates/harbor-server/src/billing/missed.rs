//! Months nobody was billed for. They wait until a person bills them or decides not to, also when later months were billed since.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Months, NaiveDate, Utc};
use harbor_core::membership::Billed;
use harbor_core::money;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::fees::hold_people;
use super::invoices::{self, Invoice, Line, New, hold, limit, reason};
use super::ledger::PAYER;
use super::owed::{self, For, Owed, Since, Whose, month_of};
use super::part;
use super::payments::{NOT_OURS, PAID_THERE, PART_NOT_OURS, may_charge, paid_there};
use super::runs::{Before, Ways, books, dues, payers};
use super::settings::{self, Club};
use super::slips::{self, RaisedPrice};
use super::stops;
use super::tries::{self, Reach};
use crate::app::{App, Job, Work};
use crate::auth::Caller;
use crate::bulk::actions::{Choice, Looked, Part, Seen};
use crate::change::{Answer, audit, begin_change, event};
use crate::db::{fixed, lock_key, one_moment};
use crate::error::{Error, Problem, Result, Sent};
use crate::memberships::known;

/// So many are shown. How many there are is told as well.
const SHOWN: usize = 500;
/// So many of one month.
const OF_A_MONTH: usize = 5_000;

/// Looks for what no run bills any more: months that passed without one, of memberships that have ended since. Nobody is billed for
/// them by itself. They are listed until a person decides. It keeps no mark, since a day in the past can be typed as the last one later on.
pub async fn look(app: &App, club: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let this = month_of(crate::db::today(&mut tx, Some(club)).await?).0;
    // A run takes in the month before its own. A club that starts its runs by hand has missed a month when it billed one before and one after.
    let months: Vec<NaiveDate> = sqlx::query_scalar(
        "WITH run AS (SELECT period_start AS month FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND rest_of IS NULL AND started_at IS NOT NULL AND state IN ('running', 'paused', 'done'))
         SELECT DISTINCT g::date FROM (SELECT from_month AS first, least((until_month - interval '1 month')::date, $2) AS last FROM billing.by_itself_time WHERE club_id = $1
             UNION ALL SELECT min(month), least(max(month), $2) FROM run HAVING count(*) > 0) x
           LEFT JOIN platform.run_by b ON b.club_id = $1 AND b.area = 'payments' AND b.activity_id IS NULL
           CROSS JOIN LATERAL generate_series(greatest(x.first, date_trunc('month', b.charge_day)::date)::timestamp, x.last::timestamp, interval '1 month') g
         WHERE NOT EXISTS (SELECT 1 FROM run WHERE month IN (g::date, (g + interval '1 month')::date)) ORDER BY 1",
    )
    .bind(club)
    .bind(this - Months::new(2))
    .fetch_all(&mut *tx)
    .await?;
    owed::passed_by(&mut tx, club, &months, this - Months::new(1)).await?;
    Ok(tx.commit().await?)
}

/// The look at every day once a run is done. The run stays done when this cannot be asked, and the next night asks again.
pub async fn look_after(app: &App, run: Uuid) {
    let look = async {
        let club: Option<Uuid> =
            sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1 AND state = 'done'").bind(run).fetch_optional(&app.pool).await?;
        match club {
            // It gets a worker of its own, since the run may have used most of the time of this one.
            Some(club) if app.work == Work::Queue => app.start(Job::EveryDay(EveryDay { club: Some(club), after: None, night: None })).await,
            Some(club) => look_at_every_day(app, club).await.map(drop),
            None => Ok(()),
        }
    };
    if let Err(e) = Box::pin(look).await {
        tracing::warn!(%run, error = %e, "the days after a billing run could not be looked at");
    }
}

/// Lists each day that is neither billed, nor decided, nor listed, whatever way it came to be so. Whoever makes a day open lists it at
/// once, so this finds nothing as long as they all do. It bills nobody.
/// Says how many rows it added.
pub async fn look_at_every_day(app: &App, club: Uuid) -> Result<u64> {
    Ok(look_from(app, club, None, None).await?.0)
}

/// So many memberships are read at once.
const READ: usize = 1_000;

/// The same from after one membership on, until time is up. Also says after which one to go on, when there are more.
pub async fn look_from(app: &App, club: Uuid, after: Option<Uuid>, deadline: Option<Instant>) -> Result<(u64, Option<Uuid>)> {
    // Asked only after something was done, so that whoever goes on always comes further.
    let over = || deadline.is_some_and(|d| Instant::now() >= d);
    let mut db = one_moment(&app.pool).await?;
    let listed = on_the_list(&mut db, Some(&[club]), None).await?;
    let holes = owed::with_a_hole(&mut db, club, after).await?;
    drop(db);
    let mut found: BTreeMap<(NaiveDate, &str), u64> = BTreeMap::new();
    let (last, mut go_on) = (holes.last().copied(), None);
    'all: for some in holes.chunks(READ) {
        let mut db = one_moment(&app.pool).await?;
        let mut ids: Vec<Uuid> = owed::overlooked(&mut db, club, Whose::Known(some), &listed).await?.iter().map(|o| o.membership_id).collect();
        drop(db);
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            list(app, club, id, &mut found).await?;
            stops::here().await;
            if over() && Some(id) != last {
                go_on = Some(id);
                break 'all;
            }
        }
        if over() && some.last().copied() != last {
            go_on = some.last().copied();
            break;
        }
    }
    for ((month, how), days) in &found {
        tracing::warn!(%club, %month, how, days, "days that nobody was billed for were on no list");
    }
    Ok((found.into_values().sum(), go_on))
}

/// Lists the days of one membership, by month and by how they came to be open.
async fn list(app: &App, club: Uuid, id: Uuid, found: &mut BTreeMap<(NaiveDate, &str), u64>) -> Result<()> {
    // Asked again while nobody else can bill it or decide.
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT id FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(id).execute(&mut *tx).await?;
    let listed = on_the_list(&mut tx, None, Some(id)).await?;
    for o in owed::overlooked(&mut tx, club, Whose::Known(&[id]), &listed).await? {
        let new = o.keep(&mut tx).await?;
        let left_out: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE r.club_id = $1 AND i.state = 'held' AND i.memberships && ARRAY[$2::uuid]
               AND r.period_start IN ($3::date, ($3::date + interval '1 month')::date))",
        )
        .bind(club)
        .bind(id)
        .bind(o.month())
        .fetch_one(&mut *tx)
        .await?;
        let how = if left_out {
            "left out by a run"
        } else if o.billed {
            "changed since a run"
        } else {
            "never in a run"
        };
        if new > 0 {
            *found.entry((o.month(), how)).or_default() += new;
        }
    }
    Ok(tx.commit().await?)
}

/// The look at every day of each club whose night it was at a moment, or of one club after its billing run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EveryDay {
    /// The club it is at. Empty at the beginning of a night.
    pub club: Option<Uuid>,
    /// The last membership it looked at there.
    pub after: Option<Uuid>,
    /// Goes on with the clubs after this one. They are those of this moment, however long it takes.
    pub night: Option<DateTime<Utc>>,
}

/// The hour of a club's night in which every day of its memberships is looked at. A night that is missed is made up for by the next.
const AT_NIGHT: f64 = 3.0;

impl EveryDay {
    async fn clubs(&self, app: &App) -> Result<Vec<Uuid>> {
        let Some(night) = self.night else { return Ok(self.club.into_iter().collect()) };
        let sql = "SELECT id FROM platform.club WHERE state <> 'closed' AND extract(hour FROM platform.local($1, zone_moments, zone_offsets))::float8 = $2
                     AND ($3::uuid IS NULL OR id >= $3) ORDER BY id";
        Ok(sqlx::query_scalar(sql).bind(night).bind(AT_NIGHT).bind(self.club).fetch_all(&app.pool).await?)
    }

    /// Looks until time is up. Gives back what could not be done, and where the next worker goes on.
    pub async fn look(self, app: &App, deadline: Option<Instant>) -> Result<(Vec<&'static str>, Option<Self>)> {
        let clubs = self.clubs(app).await?;
        let mut left = Vec::new();
        for (n, club) in clubs.iter().copied().enumerate() {
            let after = self.after.filter(|_| self.club == Some(club));
            let place = Mutex::new(None);
            let does = || async {
                let (_, go_on) = look_from(app, club, after, deadline).await?;
                *place.lock().unwrap_or_else(PoisonError::into_inner) = go_on;
                Ok(())
            };
            left.extend(part(app, "days that are on no list", Some(club), does).await);
            let go_on = place.into_inner().unwrap_or_else(PoisonError::into_inner);
            if go_on.is_some() {
                return Ok((left, Some(Self { club: Some(club), after: go_on, ..self })));
            }
            if let Some(next) = clubs.get(n + 1).filter(|_| deadline.is_some_and(|d| Instant::now() >= d)) {
                return Ok((left, Some(Self { club: Some(*next), after: None, ..self })));
            }
        }
        Ok((left, None))
    }
}

/// The days that wait with a run that left them out, or in a row of their own, for each membership.
async fn on_the_list(db: &mut PgConnection, clubs: Option<&[Uuid]>, only: Option<Uuid>) -> Result<HashMap<Uuid, Vec<Billed>>> {
    Ok(days_of(&Box::pin(find(db, clubs, only)).await?))
}

fn days_of(all: &[Month]) -> HashMap<Uuid, Vec<Billed>> {
    let mut out: HashMap<Uuid, Vec<Billed>> = HashMap::new();
    for (_, o) in all.iter().flat_map(|m| &m.owed) {
        let addon_id = match o.what {
            For::Plan => None,
            For::Extra(id) => Some(id),
            For::Once(_) => continue,
        };
        out.entry(o.membership_id).or_default().push(Billed { addon_id, from: o.from, to: o.to });
    }
    out
}

/// Each membership with days that may be owed, when nobody knows until when another system billed it, and who pays for it.
async fn without_a_day(db: &mut PgConnection, club: Uuid, month: NaiveDate, listed: &HashMap<Uuid, Vec<Billed>>) -> Result<Vec<(Uuid, Uuid)>> {
    let mut found: Vec<(Uuid, Uuid)> =
        owed::overlooked(db, club, Whose::NotKnown(month), listed).await?.into_iter().map(|o| (o.membership_id, o.account_id)).collect();
    found.dedup_by_key(|f| f.0);
    Ok(found)
}

/// The month their page is about: that of the newest run that is done, or this one at a club that has none yet.
async fn month_shown(db: &mut PgConnection, club: Uuid) -> Result<NaiveDate> {
    Ok(match owed::newest_done(db, club).await? {
        Some(month) => month,
        None => month_of(crate::db::today(db, Some(club)).await?).0,
    })
}

/// How many memberships a run of this month bills nothing for, because nobody knows until when another system billed them.
pub(super) async fn wait_for_a_day(db: &mut PgConnection, club: Uuid, month: NaiveDate) -> Result<i64> {
    let found = owed::overlooked(db, club, Whose::NotKnown(month), &HashMap::new()).await?;
    // A run looks one month back. Whoever left before that is in none.
    let here = found.iter().filter(|o| !o.billed && o.last_day() >= month - Months::new(1));
    Ok(here.map(|o| o.membership_id).collect::<HashSet<_>>().len() as i64)
}

/// How many there are at each club that has some. Only a club that Harbor charged from the start can have them, since a switch asks
/// about each first.
pub(super) async fn no_last_day(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<HashMap<Uuid, i64>> {
    let at: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT c.id FROM platform.club c WHERE ($1::uuid[] IS NULL OR c.id = ANY($1)) AND NOT EXISTS (SELECT 1 FROM platform.run_by WHERE club_id = c.id AND area = 'payments')
           AND EXISTS (SELECT 1 FROM memberships.membership m WHERE m.club_id = c.id AND m.billed_through IS NULL AND ",
        owed::brought_with_a_price!(),
        ") ORDER BY c.id"
    ))
    .bind(clubs)
    .fetch_all(&mut *db)
    .await?;
    let mut out = HashMap::new();
    for club in at {
        let listed = on_the_list(db, Some(&[club]), None).await?;
        let month = month_shown(db, club).await?;
        let many = without_a_day(db, club, month, &listed).await?.len() as i64;
        if many > 0 {
            out.insert(club, many);
        }
    }
    Ok(out)
}

/// Their names for the page.
async fn not_known(db: &mut PgConnection, club: Uuid, listed: &HashMap<Uuid, Vec<Billed>>) -> Result<Vec<BilledUntilUnknown>> {
    let month = month_shown(db, club).await?;
    let mut found = without_a_day(db, club, month, listed).await?;
    found.truncate(SHOWN);
    let (memberships, accounts): (Vec<Uuid>, Vec<Uuid>) = found.into_iter().unzip();
    let mut costs: HashMap<Uuid, i64> = HashMap::new();
    for o in owed::owed(db, club, month, Since::Never, Some(&memberships)).await?.iter().filter(|o| o.what == For::Plan) {
        *costs.entry(o.membership_id).or_default() += o.amount();
    }
    let sql = format!(
        "SELECT m.id AS membership_id, m.club_id, {PAYER} AS payer, h.id AS person_id, h.first_name || ' ' || h.last_name AS person, p.name AS plan, m.starts_on, m.ends_on, a.currency::text AS currency
         FROM unnest($1::uuid[], $2::uuid[]) x(id, account_id) JOIN memberships.membership m ON m.id = x.id JOIN billing.account a ON a.id = x.account_id JOIN catalog.plan p ON p.id = m.plan_id
           LEFT JOIN LATERAL (SELECT person_id FROM memberships.membership_person WHERE membership_id = m.id ORDER BY role = 'holder' DESC, starts_on DESC, person_id LIMIT 1) w ON true
           LEFT JOIN people.person h ON h.id = w.person_id
         ORDER BY lower(h.last_name), lower(h.first_name), m.id"
    );
    let mut rows: Vec<BilledUntilUnknown> = sqlx::query_as(fixed(sql)).bind(memberships).bind(accounts).fetch_all(db).await?;
    for row in rows.iter_mut().filter(|r| r.ends_on.is_none_or(|on| on >= month)) {
        row.month_minor = Some(costs.get(&row.membership_id).copied().unwrap_or(0));
    }
    Ok(rows)
}

/// Such days are on a bill from before, and the database keeps each day on one bill.
const GIVEN_BACK: &str =
    "Harbor gave these days back before the club returned to its old system, and they are owed again. Bill them there. Then choose not to bill them here.";

/// What a membership owes for one month and nobody was billed for. The fee on joining is by itself.
struct Month {
    club_id: Uuid,
    membership_id: Uuid,
    month: NaiveDate,
    joining_fee: bool,
    /// The run that left it out, while a run can still bill it.
    run_id: Option<Uuid>,
    /// Each with the row it waits in, once later days are billed.
    owed: Vec<(Option<Uuid>, Owed)>,
    /// Some of the days stand on a bill already and were given back, so no bill can have them again.
    billed_before: bool,
    /// What the same run left out of the months before. Once this month is settled, that run says nothing about them any more.
    before: Vec<Owed>,
}

impl Month {
    fn amount(&self) -> i64 {
        self.owed.iter().map(|o| o.1.amount()).sum()
    }
}

/// The oldest month first.
async fn find(db: &mut PgConnection, clubs: Option<&[Uuid]>, only: Option<Uuid>) -> Result<Vec<Month>> {
    let asked = left_out(db, clubs, only).await?;
    let only = only.map(|o| [o]);
    worked_out(db, clubs, only.as_ref().map(|o| &o[..]), &asked).await
}

/// The club, the month of the run and the membership, and the run.
type LeftOut = ((Uuid, NaiveDate, Uuid), Uuid);

/// What runs left out, and which of them is asked about it.
async fn left_out(db: &mut PgConnection, clubs: Option<&[Uuid]>, only: Option<Uuid>) -> Result<Vec<LeftOut>> {
    let (mut out, mut reach) = (Vec::new(), Reach::default());
    for h in tries::held(db, clubs, only).await? {
        for m in h.memberships.iter().filter(|m| only.is_none_or(|o| o == **m)) {
            if reach.asks(h.club_id, *m, h.month) {
                out.push(((h.club_id, h.month, *m), h.run_id));
            }
        }
    }
    Ok(out)
}

/// The first `SHOWN` of what [`find`] finds at a club, without working out the others. Every membership begins at the earliest month it
/// can have here, so once the next one begins after a row, nothing comes before that row any more.
async fn find_first(db: &mut PgConnection, club: Uuid, month: Option<NaiveDate>) -> Result<Vec<Month>> {
    // The database has no day before this one and none after that.
    let days = month.map_or((NaiveDate::from_ymd_opt(1, 1, 1).unwrap_or_default(), NaiveDate::from_ymd_opt(9999, 12, 31).unwrap_or_default()), month_of);
    let asked = left_out(db, Some(&[club]), None).await?;
    let mut from: HashMap<Uuid, NaiveDate> = HashMap::new();
    let runs = asked.iter().filter(|(a, _)| month.is_none_or(|m| owed::reaches(a.1, m))).map(|(a, _)| (a.2, owed::floor_of(a.1)));
    for (membership, day) in owed::kept_from(db, club, days).await?.into_iter().chain(runs) {
        let begins = month_of(day).0.max(days.0);
        from.entry(membership).and_modify(|f| *f = begins.min(*f)).or_insert(begins);
    }
    let mut from: Vec<(NaiveDate, Uuid)> = from.into_iter().map(|(membership, begins)| (begins, membership)).collect();
    from.sort_unstable();
    let mut out: Vec<Month> = Vec::new();
    for (n, some) in from.chunks(SHOWN).enumerate() {
        let only: Vec<Uuid> = some.iter().map(|s| s.1).collect();
        let these: HashSet<Uuid> = only.iter().copied().collect();
        let asked: Vec<LeftOut> = asked.iter().filter(|(a, _)| these.contains(&a.2)).copied().collect();
        out.extend(worked_out(db, Some(&[club]), Some(&only), &asked).await?.into_iter().filter(|m| month.is_none_or(|of| of == m.month)));
        let next = from.get((n + 1) * SHOWN);
        if next.is_none_or(|next| out.iter().filter(|m| (m.month, m.membership_id) < *next).count() >= SHOWN) {
            break;
        }
    }
    out.sort_by_key(|m| (m.month, m.membership_id, m.joining_fee));
    out.truncate(SHOWN);
    Ok(out)
}

/// What is owed of all this, by month and membership.
async fn worked_out(db: &mut PgConnection, clubs: Option<&[Uuid]>, only: Option<&[Uuid]>, asked: &[LeftOut]) -> Result<Vec<Month>> {
    let (asked, runs): (Vec<(Uuid, NaiveDate, Uuid)>, Vec<Uuid>) = asked.iter().copied().unzip();
    let mut out: BTreeMap<(NaiveDate, Uuid, Uuid, bool), Month> = BTreeMap::new();
    let mut add = |club_id: Uuid, run_id: Option<Uuid>, row: Option<Uuid>, o: Owed| {
        let (month, membership_id) = (month_of(o.from).0, o.membership_id);
        let joining_fee = o.what == For::Once(membership_id);
        let new = || Month { club_id, membership_id, month, joining_fee, run_id, owed: Vec::new(), billed_before: false, before: Vec::new() };
        out.entry((month, club_id, membership_id, joining_fee)).or_insert_with(new).owed.push((row, o));
    };
    let kept = owed::kept(db, clubs, only).await?;
    let mut seen: HashSet<(Uuid, For, NaiveDate)> = kept.iter().flat_map(|k| &k.1).map(|o| (o.membership_id, o.what, o.from)).collect();
    for ((a, run), found) in asked.iter().zip(runs).zip(owed::each(db, &asked).await?) {
        for o in found.into_iter().filter(|o| o.amount() != 0 && seen.insert((o.membership_id, o.what, o.from))) {
            add(a.0, Some(run), None, o);
        }
    }
    let mut again = HashSet::new();
    for (row, found) in kept {
        for o in found {
            if row.billed_before {
                again.insert((month_of(o.from).0, row.club_id, row.membership_id, false));
            }
            add(row.club_id, None, Some(row.id), o);
        }
    }
    for at in again {
        if let Some(m) = out.get_mut(&at) {
            m.billed_before = true;
        }
    }
    // One that is paid once is found before the days that come ahead of it.
    let mut months: Vec<Month> = out.into_values().collect();
    for m in &mut months {
        m.owed.sort_by_key(|o| o.1.from);
    }
    Ok(months)
}

/// A month of a membership that nobody was billed for.
#[derive(Serialize, ToSchema)]
pub struct UnbilledMonth {
    pub membership_id: Uuid,
    /// The first day of the month.
    pub month: NaiveDate,
    /// Whether this is the fee on joining, which is decided apart from the days of its month.
    pub joining_fee: bool,
    pub club_id: Uuid,
    pub account_id: Uuid,
    /// Whoever pays for the membership.
    pub payer: Option<String>,
    pub person_id: Option<Uuid>,
    /// Whoever holds it.
    pub person: Option<String>,
    pub plan: String,
    /// The last day of the membership, when it is over.
    pub ended_on: Option<NaiveDate>,
    /// The days nobody was billed for. A year is owed whole from its first day.
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// What the days cost by what is known now, whoever pays it and without tax that is added.
    pub amount_minor: i64,
    pub currency: String,
    /// The run that left it out. Empty when no run waits for an answer about it, because later months were billed since or the days opened
    /// afterwards. The next run still bills it when it is at most one month back.
    pub run_id: Option<Uuid>,
    /// Why it cannot be billed right now. Empty when it can.
    pub cannot_bill: Option<String>,
    /// The prices in it that are far above what they were, while nobody has said that they are right. Billing the month by hand answers
    /// for this one bill only.
    pub raised: Vec<RaisedPrice>,
    /// The whole bill of the payer was far above what others pay, and nobody has said that it is right.
    pub large: bool,
}

#[derive(Serialize, ToSchema)]
pub struct UnbilledMonths {
    /// How many there are. The oldest 500 are shown, or 5,000 of the month that was asked for. Empty with `rows_only`, as are `in_months`
    /// and `not_known`.
    pub count: Option<i64>,
    pub months: Vec<UnbilledMonth>,
    /// What each month comes to, also what is not shown.
    pub in_months: Option<Vec<UnbilledIn>>,
    /// Memberships from another system when neither a file nor the club says until when that system billed them, so nobody knows which
    /// days are owed here. Those Harbor has never billed are in no run until somebody gives that day. Load the memberships again with the
    /// last billed day. The first 500.
    pub not_known: Option<Vec<BilledUntilUnknown>>,
}

/// A membership from another system for which nobody knows until when it was billed there.
#[derive(Serialize, FromRow, ToSchema)]
pub struct BilledUntilUnknown {
    pub membership_id: Uuid,
    pub club_id: Uuid,
    pub payer: Option<String>,
    pub person_id: Option<Uuid>,
    /// Whoever holds it.
    pub person: Option<String>,
    pub plan: String,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    /// What the month of the newest run that is done costs by what is known now, whoever pays it and without tax that is added. The
    /// month of today when the club has no such run. Empty for somebody who had left before it.
    #[sqlx(default)]
    pub month_minor: Option<i64>,
    pub currency: String,
}

/// All of one month that nobody was billed for.
#[derive(Serialize, ToSchema)]
pub struct UnbilledIn {
    /// The first day of the month.
    pub month: NaiveDate,
    /// How many memberships.
    pub count: i64,
    pub amount_minor: i64,
    /// How many of these memberships are over.
    pub ended: i64,
    pub ended_minor: i64,
}

#[derive(Deserialize, IntoParams)]
pub struct UnbilledFind {
    pub club_id: Uuid,
    /// Only this month, by any of its days.
    pub month: Option<NaiveDate>,
    /// Only the first 500 rows, without anything that has to be added up over all of them. At a club with many this answers much sooner.
    #[serde(default)]
    pub rows_only: bool,
}

/// The months nobody was billed for at a club, the oldest first. Each stays here until it is billed, costs nothing any more, or a
/// person decides not to bill it. Days that another system billed are never here.
#[utoipa::path(get, path = "/v1/billing/unbilled", operation_id = "listUnbilledMonths", tag = "Billing", params(UnbilledFind),
    responses((status = 200, body = UnbilledMonths), (status = 404, body = Problem)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<UnbilledFind>) -> Result<Json<UnbilledMonths>> {
    caller.need_at("billing.read", q.club_id)?;
    let mut db = one_moment(&app.pool).await?;
    let club = settings::as_it_is(&mut db, q.club_id).await?;
    let only = q.month.map(|m| month_of(m).0);
    let all = if q.rows_only { Box::pin(find_first(&mut db, club.id, only)).await? } else { Box::pin(find(&mut db, Some(&[club.id]), None)).await? };
    let listed = days_of(&all);
    let ended: HashMap<Uuid, NaiveDate> =
        sqlx::query_as("SELECT id, ends_on FROM memberships.membership WHERE id = ANY($1) AND ends_on < $2 AND state <> 'cancelled'")
            .bind(all.iter().map(|m| m.membership_id).collect::<Vec<_>>())
            .bind(club.today)
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
    let mut in_months: Vec<UnbilledIn> = Vec::new();
    let mut last = None;
    for m in &all {
        if in_months.last().is_none_or(|i| i.month != m.month) {
            in_months.push(UnbilledIn { month: m.month, count: 0, amount_minor: 0, ended: 0, ended_minor: 0 });
        }
        let (Some(i), amount) = (in_months.last_mut(), m.amount()) else { continue };
        // The fee on joining comes right after the days of the same membership.
        let one_more = i64::from(last.replace((m.membership_id, m.month)) != Some((m.membership_id, m.month)));
        i.count += one_more;
        i.amount_minor += amount;
        if ended.contains_key(&m.membership_id) {
            i.ended += one_more;
            i.ended_minor += amount;
        }
    }
    let all: Vec<Month> = all.into_iter().filter(|m| only.is_none_or(|o| o == m.month)).collect();
    let count = all.len() as i64;
    let all: Vec<Month> = all.into_iter().take(if only.is_some() { OF_A_MONTH } else { SHOWN }).collect();
    #[derive(FromRow)]
    struct Payer {
        id: Uuid,
        name: Option<String>,
        ours: bool,
        paid_there: bool,
    }
    let sql = format!(
        "SELECT a.id, {PAYER} AS name, platform.may_charge(a.club_id, a.person_id) AS ours, billing.paid_there(a.id) AS paid_there FROM billing.account a WHERE a.id = ANY($1)"
    );
    let ids: Vec<Uuid> = all.iter().flat_map(|m| m.owed.first()).map(|o| o.1.account_id).collect();
    let rows: Vec<Payer> = sqlx::query_as(fixed(sql)).bind(ids).fetch_all(&mut *db).await?;
    let payers: HashMap<Uuid, Payer> = rows.into_iter().map(|p| (p.id, p)).collect();
    let asked: Vec<(Uuid, NaiveDate)> = all.iter().map(|m| (m.membership_id, m.month)).collect();
    let waits = slips::waits(&mut db, club.id, &asked).await?;
    let mut months = Vec::with_capacity(all.len());
    for m in all {
        let (mut raised, large) = waits.get(&(m.membership_id, m.month)).cloned().unwrap_or_default();
        raised.retain(|r| (r.kind == slips::Kind::Joining) == m.joining_fee);
        let amount_minor = m.amount();
        let (from, to) = (m.owed.iter().map(|o| o.1.from).min().unwrap_or(m.month), m.owed.iter().map(|o| o.1.to).max().unwrap_or(m.month));
        let Some((_, first)) = m.owed.into_iter().next() else { continue };
        let payer = payers.get(&first.account_id);
        months.push(UnbilledMonth {
            membership_id: m.membership_id,
            month: m.month,
            joining_fee: m.joining_fee,
            club_id: m.club_id,
            account_id: first.account_id,
            payer: payer.and_then(|p| p.name.clone()),
            person_id: first.person_id,
            person: first.person,
            plan: first.plan,
            ended_on: ended.get(&m.membership_id).copied(),
            from,
            to,
            amount_minor,
            currency: club.currency.clone(),
            run_id: m.run_id,
            cannot_bill: if m.billed_before {
                Some(GIVEN_BACK)
            } else {
                payer.and_then(|p| if !p.ours { Some(NOT_OURS) } else { p.paid_there.then_some(PAID_THERE) })
            }
            .map(Into::into),
            raised,
            large,
        });
    }
    if q.rows_only {
        return Ok(Json(UnbilledMonths { count: None, months, in_months: None, not_known: None }));
    }
    let not_known = Some(not_known(&mut db, club.id, &listed).await?);
    Ok(Json(UnbilledMonths { count: Some(count), months, in_months: Some(in_months), not_known }))
}

/// Looks up the month again and holds everybody it is about: the payers, the people, the membership. Also says whether anything
/// else of the month still waits.
async fn held(
    tx: &mut PgConnection,
    caller: &Caller,
    membership: Uuid,
    month: NaiveDate,
    joining_fee: bool,
) -> Result<(Club, Month, HashMap<Uuid, invoices::Payer>, bool)> {
    let nothing = || Error::conflict("Nothing is left to decide for this month. It was billed since, or it costs nothing any more.");
    let may = |club| caller.need_of("billing.read", club, "membership").and_then(|()| caller.need_of("billing.write", club, "membership"));
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM memberships.membership WHERE id = $1").bind(membership).fetch_optional(&mut *tx).await?;
    let own = club.ok_or_else(|| Error::not_found("membership"))?;
    let month = month_of(month).0;
    let one = async |tx: &mut PgConnection| -> Result<Option<(Month, bool)>> {
        let mut all = Box::pin(find(tx, None, Some(membership))).await?;
        let Some(at) = all.iter().position(|m| m.month == month && m.joining_fee == joining_fee) else { return Ok(None) };
        let mut found = all.remove(at);
        let more = all.iter().any(|m| m.month == month);
        if !joining_fee {
            let older = all.into_iter().filter(|m| m.run_id.is_some() && m.club_id == found.club_id && m.month < month);
            found.before = older.flat_map(|m| m.owed).filter(|o| o.0.is_none()).map(|o| o.1).collect();
        }
        Ok(Some((found, more)))
    };
    let Some((before, _)) = one(tx).await? else {
        may(own)?;
        return Err(nothing());
    };
    may(before.club_id)?;
    let club = settings::to_bill(tx, before.club_id).await?;
    let mut who = who(tx, &club, &before).await?;
    who.sort_unstable();
    who.dedup();
    let mut held = HashMap::new();
    for account in &who {
        held.insert(*account, hold(tx, *account).await?);
    }
    hold_people(tx, &[membership], &[]).await?;
    sqlx::query("SELECT id FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(membership).execute(&mut *tx).await?;
    // From here on nobody takes over or goes back until this is saved, so the answer stays true.
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    let (now, more) = one(tx).await?.ok_or_else(nothing)?;
    if now.club_id != club.id || self::who(tx, &club, &now).await?.iter().any(|a| !held.contains_key(a)) {
        return Err(Error::conflict("Somebody else is changing this right now. Try again."));
    }
    Ok((club, now, held, more))
}

/// Everybody who pays a part of it.
async fn who(tx: &mut PgConnection, club: &Club, m: &Month) -> Result<Vec<Uuid>> {
    let owed: Vec<Owed> = m.owed.iter().map(|o| o.1.clone()).collect();
    let mut out: Vec<Uuid> =
        dues(&owed, &payers(tx, club, &owed, Before::Bills(&[])).await?, &books(tx, club.id).await?, &Ways::default(), club).into_keys().map(|k| k.0).collect();
    out.extend(owed.iter().map(|o| o.account_id));
    Ok(out)
}

fn same(club: &Club, m: &Month, told: i64) -> Result<()> {
    let now = m.amount();
    if now == told {
        return Ok(());
    }
    let amount = |minor| money::format(minor, &club.currency);
    Err(Error::conflict(format!("This month comes to {} {} now and not {}. Look at it again.", amount(now), club.currency, amount(told))))
}

/// Writes down what became of the days, and of no others. The database keeps each day once, and no run bills one that is settled here.
async fn settle(tx: &mut PgConnection, m: &Month, more: bool, how: &str, why: Option<&str>, actor: &Value) -> Result<()> {
    let mut rows = HashSet::new();
    for (row, o) in &m.owed {
        let done = match (row, o.what) {
            (Some(id), _) if !rows.insert(*id) => continue,
            (Some(id), _) => {
                let (from, to): (Vec<NaiveDate>, Vec<NaiveDate>) = m.owed.iter().filter(|o| o.0 == Some(*id)).map(|o| (o.1.from, o.1.to)).unzip();
                let (Some(first), Some(last)) = (from.first(), to.first()) else { continue };
                // What costs nothing today stays open. It has a price again when the last day of the membership is moved.
                let all: Option<(NaiveDate, NaiveDate)> =
                    sqlx::query_as("SELECT first_day, last_day FROM billing.missed_days WHERE id = $1 AND settled_at IS NULL FOR UPDATE")
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await?;
                let Some(all) = all else { return Err(Error::conflict("Somebody has decided about this month already.")) };
                let done = sqlx::query(
                    "UPDATE billing.missed_days SET first_day = $5, last_day = $6, settled_at = now(), settled_by = $2, how = $3, reason = $4 WHERE id = $1 AND settled_at IS NULL",
                )
                .bind(id)
                .bind(actor)
                .bind(how)
                .bind(why)
                .bind(first)
                .bind(last)
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    "INSERT INTO billing.missed_days (id, membership_id, addon_id, given_back, extra, club_id, first_day, last_day, found_at, settled_at, settled_by, how, reason)
                     SELECT gen_random_uuid(), d.membership_id, d.addon_id, d.given_back, d.extra, d.club_id, x.first_day, x.last_day, d.found_at, x.settled_at, x.settled_by, x.how, x.reason FROM billing.missed_days d
                       CROSS JOIN LATERAL (SELECT f AS first_day, t AS last_day, d.settled_at, d.settled_by, d.how, d.reason FROM unnest($2::date[], $3::date[]) p(f, t) WHERE f <> d.first_day
                         UNION ALL SELECT lower(r), upper(r) - 1, NULL, NULL, NULL, NULL
                         FROM unnest(datemultirange(daterange($4, $5, '[]')) - (SELECT range_agg(daterange(f, t, '[]')) FROM unnest($2::date[], $3::date[]) p(f, t))) r) x
                     WHERE d.id = $1",
                )
                .bind(id)
                .bind(&from)
                .bind(&to)
                .bind(all.0)
                .bind(all.1)
                .execute(&mut *tx)
                .await?;
                done
            }
            // The line of something owed once has a key of its own.
            (None, For::Once(_)) if how == "billed" => continue,
            (None, what) => {
                let (addon, change) = match what {
                    For::Plan => (None, None),
                    For::Extra(id) => (Some(id), None),
                    For::Once(id) => (None, Some(id)),
                };
                sqlx::query(
                    "INSERT INTO billing.missed_days (id, membership_id, addon_id, change_id, club_id, first_day, last_day, settled_at, settled_by, how, reason)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, now(), $8, $9, $10) ON CONFLICT DO NOTHING",
                )
                .bind(o.id)
                .bind(o.membership_id)
                .bind(addon)
                .bind(change)
                .bind(m.club_id)
                .bind(o.from)
                .bind(o.to)
                .bind(actor)
                .bind(how)
                .bind(why)
                .execute(&mut *tx)
                .await?
            }
        };
        if done.rows_affected() != 1 {
            return Err(Error::conflict("Somebody has decided about this month already."));
        }
        stops::here().await;
        if row.is_none() {
            owed::older(tx, o).await?;
        }
    }
    for o in &m.before {
        owed::keep(tx, o, m.club_id).await?;
    }
    // What is left of its months is on the list by itself from here on.
    for k in known(tx, &[m.membership_id]).await? {
        owed::opened(tx, &k).await?;
    }
    if more {
        return Ok(());
    }
    // The newest run counted it among what somebody has to look at.
    sqlx::query(
        "UPDATE billing.run r SET left_over = r.left_over - 1, version = r.version + 1, updated_at = now(), left_who = CASE
             WHEN EXISTS (SELECT 1 FROM memberships.membership o WHERE o.account_id = m.account_id AND o.id <> m.id AND o.id = ANY(r.left_who)) THEN array_remove(r.left_who, m.id)
             ELSE array_remove(array_remove(r.left_who, m.id), m.account_id) END
         FROM memberships.membership m
         WHERE m.id = $2 AND r.period_start = $3 AND r.state = 'done' AND r.left_over > 0 AND m.id = ANY(r.left_who)
           AND r.id = (SELECT id FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state <> 'dropped' ORDER BY created_at DESC, id DESC LIMIT 1)",
    )
    .bind(m.club_id)
    .bind(m.membership_id)
    .bind(m.month)
    .execute(&mut *tx)
    .await?;
    // A run that set them aside has nothing left to ask or to bill, once all their memberships are settled.
    sqlx::query("SELECT id FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state = 'done' AND period_start = $2 ORDER BY id FOR UPDATE")
        .bind(m.club_id)
        .bind(m.month)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE billing.run_item i SET state = 'gone', note = $4, updated_at = now() FROM billing.run r
         WHERE r.id = i.run_id AND r.club_id = $1 AND r.kind = 'bill' AND r.state = 'done' AND r.period_start = $3 AND i.state = 'held' AND $2 = ANY(i.memberships)
           AND NOT EXISTS (SELECT 1 FROM jsonb_array_elements(i.lines) l WHERE l ->> 'booking_id' IS NOT NULL)
           AND NOT EXISTS (SELECT 1 FROM unnest(i.memberships) m(id) WHERE NOT EXISTS (SELECT 1 FROM billing.missed_days d
             WHERE d.membership_id = m.id AND d.addon_id IS NULL AND d.change_id IS NULL AND d.settled_at IS NOT NULL AND daterange(d.first_day, d.last_day, '[]') && daterange(r.period_start, r.period_end, '[]')))",
    )
    .bind(m.club_id)
    .bind(m.membership_id)
    .bind(m.month)
    .bind(if how == "billed" { "Somebody billed this month by hand." } else { "Somebody decided not to bill this month." })
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// The line as it is on a bill by hand. It names its days in words too and has a key that the database takes once.
fn by_hand(mut line: Line, rows: &HashMap<Uuid, Uuid>, n: usize) -> Line {
    let Some((from, to)) = line.period else {
        // The fee on joining is billed without the days here.
        line.days = None;
        return line;
    };
    if let Some(days) = line.days {
        let days_of = format!("{} to {}", from.format("%b %-d, %Y"), to.format("%b %-d, %Y"));
        line.detail = Some(line.detail.map_or(days_of.clone(), |d| format!("{days_of}, {d}")));
        line.once_key = Some(format!("missed:{}:{n}", rows.get(&days).unwrap_or(&days)));
    }
    line
}

/// Bills one month, or the fee on joining alone. Another amount than `told` is refused. Gives back the invoices and the version of
/// the membership.
async fn bill_one(
    tx: &mut PgConnection,
    caller: &Caller,
    (id, month, joining_fee): (Uuid, NaiveDate, bool),
    told: i64,
    part: Option<Part>,
) -> Result<(Vec<Uuid>, i32)> {
    let (club, m, held, more) = Box::pin(self::held(tx, caller, id, month, joining_fee)).await?;
    same(&club, &m, told)?;
    if m.billed_before {
        return Err(Error::conflict(GIVEN_BACK));
    }
    let actor = caller.actor();
    let owed: Vec<Owed> = m.owed.iter().map(|o| o.1.clone()).collect();
    let rows: HashMap<Uuid, Uuid> = m.owed.iter().filter_map(|(row, o)| Some((o.id, (*row)?))).collect();
    let own = owed.first().map(|o| (o.account_id, o.person_id));
    let due = dues(&owed, &payers(tx, &club, &owed, Before::Bills(&[])).await?, &books(tx, club.id).await?, &Ways::default(), &club);
    let rates = settings::rates(tx, club.id, m.month).await?;
    settle(tx, &m, more, "billed", None, &actor).await?;
    let bills: Vec<_> = due.into_iter().map(|((account, _), d)| (account, d.bill(&rates, &club))).filter(|(_, bill)| bill.priced.total() != 0).collect();
    for (account, _) in &bills {
        if !may_charge(tx, *account).await? {
            return Err(Error::conflict(if own.is_some_and(|o| o.0 == *account) { NOT_OURS } else { PART_NOT_OURS }));
        }
        if paid_there(tx, *account).await? {
            return Err(Error::conflict(PAID_THERE));
        }
    }
    for o in &owed {
        owed::record(tx, o, &club, &rates).await?;
    }
    stops::here().await;
    let (mut made, mut n) = (Vec::new(), 0);
    for (account, bill) in bills {
        let period = bill.lines.iter().filter_map(|l| l.period).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        let mut lines = Vec::with_capacity(bill.lines.len());
        for line in bill.lines {
            lines.push(by_hand(line, &rows, n));
            n += 1;
        }
        let payer = held.get(&account).ok_or_else(|| Error::not_found("account"))?;
        made.push(Box::pin(invoices::issue(tx, &club, payer, New { lines, due_on: None, period, run_id: None, taxed_on: m.month, actor: &actor })).await?.id);
    }
    if made.is_empty() {
        return Err(Error::conflict("This month comes to nothing, so there is nothing to bill."));
    }
    let about =
        json!({ "club_id": club.id, "month": m.month, "joining_fee": m.joining_fee, "amount_minor": told, "currency": club.currency, "invoices": made });
    let about = with_part(about, part);
    audit(tx, &actor, "membership.month_billed", ("membership", id), own.and_then(|o| o.1), None, Some(about)).await?;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
    event(tx, &actor, "membership.month_billed", ("membership", id), version, json!({ "club_id": club.id, "month": m.month, "invoice_ids": made })).await?;
    Ok((made, version))
}

/// Decides that one month is not billed. Gives back its first day and the version of the membership.
async fn let_one_go(
    tx: &mut PgConnection,
    caller: &Caller,
    (id, month, joining_fee): (Uuid, NaiveDate, bool),
    (told, why): (i64, &str),
    part: Option<Part>,
) -> Result<(NaiveDate, i32)> {
    one_at_a_time(tx, caller).await?;
    let (club, m, _, more) = Box::pin(held(tx, caller, id, month, joining_fee)).await?;
    same(&club, &m, told)?;
    limit(caller, &club, told + gone_today(tx, caller, club.id).await?)?;
    let actor = caller.actor();
    settle(tx, &m, more, "let_go", Some(why), &actor).await?;
    let person = m.owed.first().and_then(|o| o.1.person_id);
    let about = json!({ "club_id": club.id, "month": m.month, "joining_fee": m.joining_fee, "amount_minor": told, "currency": club.currency, "reason": why });
    let about = with_part(about, part);
    audit(tx, &actor, "membership.month_not_billed", ("membership", id), person, None, Some(about)).await?;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(id).fetch_one(&mut *tx).await?;
    event(tx, &actor, "membership.month_not_billed", ("membership", id), version, json!({ "club_id": club.id, "month": m.month })).await?;
    Ok((m.month, version))
}

/// Two decisions of one person in the same moment would not see each other's amount. This comes before anybody else is held.
async fn one_at_a_time(tx: &mut PgConnection, caller: &Caller) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key(&format!("let go {}", caller.person()?))).execute(tx).await?;
    Ok(())
}

/// What this person has let go at the club today. The limit is for all of it, or a large amount would go in small pieces.
async fn gone_today(tx: &mut PgConnection, caller: &Caller, club: Uuid) -> Result<i64> {
    let actor = caller.actor();
    let who = actor["id"].as_str().unwrap_or_default();
    Ok(sqlx::query_scalar(
        "SELECT coalesce(sum((l.after ->> 'amount_minor')::bigint), 0)::bigint FROM platform.audit_log l JOIN platform.club c ON c.id = $1
         WHERE l.occurred_at >= platform.moment(platform.today(c.id)::timestamp, c.zone_moments, c.zone_offsets)
           AND l.action = 'membership.month_not_billed' AND l.actor ->> 'id' = $2 AND l.after ->> 'club_id' = c.id::text",
    )
    .bind(club)
    .bind(who)
    .fetch_one(tx)
    .await?)
}

fn with_part(mut about: Value, part: Option<Part>) -> Value {
    if let Some(part) = part {
        (about["part_of"], about["count"]) = (json!(part.of), json!(part.count));
    }
    about
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct BillMonth {
    /// What `listUnbilledMonths` said it comes to. Another amount is refused, so nobody is billed something else than was seen.
    pub amount_minor: i64,
    /// Bill the fee on joining and not the days, as `listUnbilledMonths` said.
    #[serde(default)]
    pub joining_fee: bool,
}

#[derive(Serialize, ToSchema)]
pub struct BilledMonth {
    /// One for each payer.
    pub invoices: Vec<Invoice>,
}

/// Bill a month that nobody was billed for, once. It makes an invoice for each payer and charges nobody. Only a person can.
#[utoipa::path(post, path = "/v1/billing/unbilled/{membership_id}/{month}/bill", operation_id = "billUnbilledMonth", tag = "Billing",
    params(("membership_id" = Uuid, Path), ("month" = NaiveDate, Path, description = "A day of the month")), request_body = BillMonth,
    responses((status = 201, body = BilledMonth), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn bill(
    State(app): State<App>,
    caller: Caller,
    Path((id, month)): Path<(Uuid, NaiveDate)>,
    headers: HeaderMap,
    body: Sent<BillMonth>,
) -> Result<Answer> {
    // Whoever decides has seen the list.
    caller.need_any(&["billing.read"])?;
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/unbilled/{id}/{month}/bill"));
    let tx = &mut change.tx;
    let (made, version) = Box::pin(bill_one(tx, &caller, (id, month, body.joining_fee), body.amount_minor, None)).await?;
    stops::here().await;
    let mut invoices = Vec::with_capacity(made.len());
    for invoice in made {
        invoices.push(invoices::one(tx, invoice).await?);
    }
    let answer = Answer::new(StatusCode::CREATED, version, &BilledMonth { invoices })?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LetMonthGo {
    /// What `listUnbilledMonths` said it comes to. Another amount is refused.
    pub amount_minor: i64,
    /// Decide about the fee on joining and not the days, as `listUnbilledMonths` said.
    #[serde(default)]
    pub joining_fee: bool,
    /// Why nobody is billed. It is kept in Activity with your name.
    pub reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct MonthLetGo {
    pub membership_id: Uuid,
    pub month: NaiveDate,
    pub amount_minor: i64,
}

/// Decide that nobody is billed for a month. No run bills it afterwards, and it cannot be taken back. Only a person can. What
/// one person lets go at a club in a day is counted together, and more than the club's limit needs `billing.refund`.
#[utoipa::path(post, path = "/v1/billing/unbilled/{membership_id}/{month}/let-go", operation_id = "letUnbilledMonthGo", tag = "Billing",
    params(("membership_id" = Uuid, Path), ("month" = NaiveDate, Path, description = "A day of the month")), request_body = LetMonthGo,
    responses((status = 200, body = MonthLetGo), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn let_go(
    State(app): State<App>,
    caller: Caller,
    Path((id, month)): Path<(Uuid, NaiveDate)>,
    headers: HeaderMap,
    body: Sent<LetMonthGo>,
) -> Result<Answer> {
    // Whoever decides has seen the list.
    caller.need_any(&["billing.read"])?;
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let why = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/unbilled/{id}/{month}/let-go"));
    let tx = &mut change.tx;
    let (month, version) = Box::pin(let_one_go(tx, &caller, (id, month, body.joining_fee), (body.amount_minor, why), None)).await?;
    stops::here().await;
    let answer = Answer::new(StatusCode::OK, version, &MonthLetGo { membership_id: id, month, amount_minor: body.amount_minor })?;
    change.finish(&app, answer).await
}

/// What is asked for many memberships at once: one month of a club, with what the days and the fee on joining of each were said to come to.
#[derive(Deserialize)]
struct Many {
    club_id: Uuid,
    month: NaiveDate,
    #[serde(default)]
    amounts: HashMap<Uuid, i64>,
    #[serde(default)]
    joining_fees: HashMap<Uuid, i64>,
    reason: Option<String>,
}

impl Many {
    fn read(set: &Value) -> Result<Self> {
        let mut many: Many = serde_json::from_value(set.clone())
            .map_err(|_| Error::invalid("set", "Send club_id, month, and amounts with the amount of each membership as listUnbilledMonths says it. Fees on joining go into joining_fees the same way."))?;
        many.month = month_of(many.month).0;
        Ok(many)
    }

    /// What is still open of the chosen ones, for somebody who may decide about it.
    async fn open(&self, db: &mut PgConnection, caller: &Caller, chosen: &[Uuid]) -> Result<Vec<Month>> {
        for right in ["billing.read", "billing.write"] {
            caller.need_at(right, self.club_id)?;
        }
        let chosen: HashSet<&Uuid> = chosen.iter().collect();
        let all = Box::pin(find(db, Some(&[self.club_id]), None)).await?;
        Ok(all.into_iter().filter(|m| m.month == self.month && chosen.contains(&m.membership_id) && self.said(m).is_some()).collect())
    }

    fn said(&self, m: &Month) -> Option<i64> {
        if m.joining_fee { &self.joining_fees } else { &self.amounts }.get(&m.membership_id).copied()
    }

    fn told(&self, m: &Month) -> bool {
        self.said(m) == Some(m.amount())
    }

    /// What was said of one membership, the days first. The fee has a bill of its own.
    fn parts(&self, id: Uuid) -> impl Iterator<Item = (bool, i64)> {
        [(false, self.amounts.get(&id)), (true, self.joining_fees.get(&id))].into_iter().filter_map(|(fee, told)| Some((fee, *told?)))
    }
}

async fn look_at(db: &mut PgConnection, caller: &Caller, choice: Choice<'_>, billing: bool) -> Result<Looked> {
    let many = Many::read(choice.set)?;
    if !billing {
        reason(many.reason.as_deref().unwrap_or_default())?;
    }
    let open = many.open(db, caller, choice.chosen).await?;
    let club = settings::as_it_is(db, many.club_id).await?;
    let names: HashMap<Uuid, (Option<String>, bool, bool)> = sqlx::query_as::<_, (Uuid, Option<String>, bool, bool)>(fixed(format!(
        "SELECT a.id, {PAYER}, platform.may_charge(a.club_id, a.person_id), billing.paid_there(a.id) FROM billing.account a WHERE a.id = ANY($1)"
    )))
    .bind(open.iter().filter_map(|m| m.owed.first()).map(|o| o.1.account_id).collect::<Vec<_>>())
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .map(|(id, name, ours, there)| (id, (name, ours, there)))
    .collect();
    let asked: Vec<(Uuid, NaiveDate)> = open.iter().map(|m| (m.membership_id, m.month)).collect();
    let waits = slips::waits(db, club.id, &asked).await?;
    // Many small amounts together are one large one.
    let all: i64 = open.iter().filter(|m| many.told(m)).map(Month::amount).sum();
    let too_much = if billing { None } else { limit(caller, &club, all + gone_today(db, caller, club.id).await?).err() };
    let too_much = too_much.map(|e| if let Error::Told(p) = e { p.detail } else { "This is more than you can let go here.".into() });
    let money = |minor| format!("{} {}", money::format(minor, &club.currency), club.currency);
    let (mut rows, mut sum) = (Vec::new(), 0);
    let ids: HashSet<&Uuid> = choice.ids.iter().collect();
    let mut by: Vec<(Uuid, Vec<&Month>)> = Vec::new();
    for m in open.iter().filter(|m| ids.contains(&m.membership_id)) {
        match by.last_mut().filter(|b| b.0 == m.membership_id) {
            Some(b) => b.1.push(m),
            None => by.push((m.membership_id, vec![m])),
        }
    }
    for (id, parts) in by {
        let Some((_, first)) = parts.first().and_then(|m| m.owed.first()) else { continue };
        let payer = names.get(&first.account_id);
        let question = parts.iter().any(|m| {
            let asked = |(raised, large): &(Vec<RaisedPrice>, bool)| *large || raised.iter().any(|r| (r.kind == slips::Kind::Joining) == m.joining_fee);
            waits.get(&(id, m.month)).is_some_and(asked)
        });
        let why = if parts.len() != many.parts(id).count() || !parts.iter().all(|m| many.told(m)) {
            Some(("changed", "The amount has changed".to_string()))
        } else if let Some(why) = &too_much {
            Some(("limit", why.clone()))
        } else if !billing {
            None
        } else if parts.iter().any(|m| m.billed_before) {
            Some(("given_back", GIVEN_BACK.into()))
        } else if payer.is_none_or(|p| !p.1) {
            Some(("not_ours", NOT_OURS.into()))
        } else if payer.is_some_and(|p| p.2) {
            Some(("paid_there", PAID_THERE.into()))
        } else if question {
            Some(("price", "The price is far above usual. Open each of these and decide".into()))
        } else {
            None
        };
        let amount = parts.iter().map(|m| m.amount()).sum();
        if why.is_none() {
            sum += amount;
        }
        let name = first.person.clone().or_else(|| payer.and_then(|p| p.0.clone())).unwrap_or_else(|| "Unknown".into());
        let detail = payer.and_then(|p| p.0.clone()).filter(|p| *p != name).map_or(first.plan.clone(), |p| format!("{}, paid by {p}", first.plan));
        let cannot = why.map(|(key, why)| (key.to_string(), why));
        rows.push(Seen { id, name, detail: Some(detail), was: None, value: Some(money(amount)), note: None, cannot });
    }
    let mut effect = vec![("Comes to", money(sum))];
    if billing {
        effect.push(("What happens", "Each payer gets an invoice. No one is charged now".into()));
    }
    Ok(Looked { rows, effect })
}

pub async fn look_to_bill(db: &mut PgConnection, caller: &Caller, choice: Choice<'_>) -> Result<Looked> {
    look_at(db, caller, choice, true).await
}

pub async fn look_to_let_go(db: &mut PgConnection, caller: &Caller, choice: Choice<'_>) -> Result<Looked> {
    look_at(db, caller, choice, false).await
}

/// Holds the payers of all of them in one order, as everything does that holds several.
async fn hold_all(tx: &mut PgConnection, caller: &Caller, many: &Many, ids: &[Uuid]) -> Result<()> {
    let club = settings::to_bill(tx, many.club_id).await?;
    let mut payers = Vec::new();
    for m in many.open(tx, caller, ids).await? {
        payers.extend(who(tx, &club, &m).await?);
    }
    payers.sort_unstable();
    payers.dedup();
    for account in payers {
        hold(tx, account).await?;
    }
    Ok(())
}

pub async fn bill_many(tx: &mut PgConnection, caller: &Caller, choice: Choice<'_>, part: Part) -> Result<()> {
    let many = Many::read(choice.set)?;
    hold_all(tx, caller, &many, choice.ids).await?;
    for id in choice.ids {
        for (fee, told) in many.parts(*id) {
            Box::pin(bill_one(tx, caller, (*id, many.month, fee), told, Some(part))).await?;
        }
    }
    Ok(())
}

pub async fn let_many_go(tx: &mut PgConnection, caller: &Caller, choice: Choice<'_>, part: Part) -> Result<()> {
    let many = Many::read(choice.set)?;
    let why = reason(many.reason.as_deref().unwrap_or_default())?;
    one_at_a_time(tx, caller).await?;
    hold_all(tx, caller, &many, choice.ids).await?;
    for id in choice.ids {
        for (fee, told) in many.parts(*id) {
            Box::pin(let_one_go(tx, caller, (*id, many.month, fee), (told, why), Some(part))).await?;
        }
    }
    Ok(())
}
