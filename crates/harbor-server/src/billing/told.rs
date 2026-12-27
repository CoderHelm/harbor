//! What members are told about a payment that differs from the usual one. Harbor works a month out when the days of that message
//! begin, and at the hour of the run it charges nobody more than an amount they were told, or knew, in time. Whoever would be
//! charged more is told the new amount first, and charged from its own day on.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Days, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::types::Json as Stored;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::by_itself;
use super::owed::month_of;
use super::runs::{self, NewItem, NewPayers, RunLine};
use super::settings::{self, Club};
use crate::app::App;
use crate::db::not_long;
use crate::error::Result;
use crate::messages;

/// The message about an amount that is not the usual one.
pub(super) const KIND: &str = "payment_differs";
/// A month is worked out for its run so many days before. A message with no more days than that comes from the run.
pub(super) const BY_THE_RUN: i32 = 3;
/// How long until a month that could not be worked out is tried again.
const AGAIN: chrono::Duration = chrono::Duration::hours(1);

pub(super) const NOTE: &str = "The amount has grown since they were told. Harbor tells them the new one first, and charges it by itself once its day has come.";
pub(super) const SHARES: &str =
    "Somebody who shares a membership with this payer is told a new amount first. Harbor bills them together once its day has come.";

/// One payer in a run, or in a month that was worked out.
#[derive(FromRow)]
pub(super) struct Item {
    pub id: Uuid,
    pub account_id: Uuid,
    pub group_no: i32,
    /// By a card or a bank account.
    pub is_charged: bool,
    /// What is left after their credit.
    pub minor: i64,
    pub currency: String,
    pub lines: Value,
    /// Somebody has to say first that the amount is right.
    pub asks: bool,
}

/// What an amount is made of, with tax.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
struct MadeOf {
    memberships: BTreeMap<Uuid, i64>,
    bookings: BTreeMap<Uuid, i64>,
    other: i64,
}

/// What a card or a bank account of a payer is charged for a month.
#[derive(Clone, Default)]
struct Charge {
    minor: i64,
    currency: String,
    made_of: MadeOf,
    items: Vec<String>,
    months: BTreeSet<NaiveDate>,
    /// Nobody answered for an amount far above the usual one.
    asks: bool,
}

/// All ways to pay of one payer together. Credit has been taken off.
fn charges(items: &[Item]) -> Result<HashMap<Uuid, Charge>> {
    let mut out: HashMap<Uuid, Charge> = HashMap::new();
    for i in items.iter().filter(|i| i.group_no > 0 && i.is_charged) {
        let c = out.entry(i.account_id).or_default();
        c.minor += i.minor;
        c.currency.clone_from(&i.currency);
        c.asks |= i.asks;
        for l in serde_json::from_value::<Vec<RunLine>>(i.lines.clone())? {
            if l.to_credit {
                continue;
            }
            let minor = l.net_minor + l.tax_minor;
            match (l.booking_id, l.membership_id) {
                (Some(id), _) => *c.made_of.bookings.entry(id).or_default() += minor,
                (None, Some(id)) => *c.made_of.memberships.entry(id).or_default() += minor,
                (None, None) => c.made_of.other += minor,
            }
            if c.items.len() < 4 && !c.items.contains(&l.description) {
                c.items.push(l.description);
            }
            c.months.extend(l.from.filter(|_| !l.corrects).map(|from| month_of(from).0));
        }
    }
    Ok(out)
}

#[derive(Clone, FromRow)]
struct Row {
    id: Uuid,
    account_id: Uuid,
    amount_minor: i64,
    made_of: Stored<MadeOf>,
    tells: bool,
    again: bool,
    charged_from: NaiveDate,
    created_at: DateTime<Utc>,
}

/// The rows of a month, the newest first.
async fn rows(db: &mut PgConnection, club: Uuid, month: NaiveDate, accounts: &[Uuid]) -> Result<HashMap<Uuid, Vec<Row>>> {
    let all: Vec<Row> = sqlx::query_as(
        "SELECT id, account_id, amount_minor, made_of, tells, again, charged_from, created_at FROM billing.told WHERE club_id = $1 AND month = $2 AND account_id = ANY($3) ORDER BY created_at DESC, id DESC",
    )
    .bind(club)
    .bind(month)
    .bind(accounts)
    .fetch_all(db)
    .await?;
    let mut out: HashMap<Uuid, Vec<Row>> = HashMap::new();
    for r in all {
        out.entry(r.account_id).or_default().push(r);
    }
    Ok(out)
}

/// What the last run that charged them took, from all their ways to pay.
async fn usual(db: &mut PgConnection, accounts: &[Uuid]) -> Result<HashMap<Uuid, i64>> {
    let all: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT l.account_id, coalesce(s.minor, l.amount_minor) FROM unnest($1::uuid[]) a(id)
         CROSS JOIN LATERAL (SELECT p.account_id, p.amount_minor, i.run_id FROM billing.payment p LEFT JOIN billing.run_item i ON i.id = p.run_item_id
           WHERE p.account_id = a.id AND p.cause = 'run' AND p.state = 'paid' ORDER BY p.id DESC LIMIT 1) l
         LEFT JOIN LATERAL (SELECT sum(p.amount_minor)::bigint AS minor FROM billing.run_item i JOIN billing.payment p ON p.run_item_id = i.id
           WHERE i.run_id = l.run_id AND i.account_id = a.id AND p.cause = 'run' AND p.state = 'paid') s ON true",
    )
    .bind(accounts)
    .fetch_all(db)
    .await?;
    Ok(all.into_iter().collect())
}

/// How many days ahead the message goes, when it is on and the club sends.
async fn days(db: &mut PgConnection, club: Uuid) -> Result<Option<i32>> {
    let sends: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM messages.club_rule WHERE club_id = $1 AND sends_from <= now())")
        .bind(club)
        .fetch_one(&mut *db)
        .await?;
    let kind = messages::prepare::one(db, KIND).await?;
    Ok(kind.ahead.filter(|days| sends && kind.on && *days > BY_THE_RUN))
}

/// Whether it is time to work out what members are told about a month, which is due at this moment. Marks it as asked for.
pub(super) async fn is_time(tx: &mut PgConnection, club: Uuid, month: NaiveDate, due: NaiveDate, today: NaiveDate) -> Result<bool> {
    let Some(days) = days(tx, club).await? else { return Ok(false) };
    if today + Days::new(days.unsigned_abs().into()) < due {
        return Ok(false);
    }
    let asked: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO billing.told_month AS t (club_id, month, asked_at) VALUES ($1, $2, now())
         ON CONFLICT (club_id, month) DO UPDATE SET asked_at = now() WHERE t.looked_at IS NULL AND t.asked_at < $3 RETURNING club_id",
    )
    .bind(club)
    .bind(month)
    .bind(Utc::now() - AGAIN)
    .fetch_optional(tx)
    .await?;
    Ok(asked.is_some())
}

/// Works out what the next run of a club will charge, and writes down who has to be told. It makes no run and charges nobody.
pub async fn look(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    not_long(&mut tx).await?;
    by_itself::hold(&mut tx, id).await?;
    let Some((month, due)) = by_itself::told_next(&mut tx, id).await? else { return Ok(()) };
    let open: Option<NaiveDate> = sqlx::query_scalar("SELECT month FROM billing.told_month WHERE club_id = $1 AND month = $2 AND looked_at IS NULL")
        .bind(id)
        .bind(month)
        .fetch_optional(&mut *tx)
        .await?;
    if open.is_none() || days(&mut tx, id).await?.is_none() {
        return Ok(());
    }
    let club = settings::to_bill(&mut tx, id).await?;
    let mut items = Box::pin(runs::work_out(&mut tx, &club, month, false, NewPayers::Named)).await?;
    runs::use_up(&mut tx, &mut items).await?;
    let charges = charges(&items.iter().map(NewItem::told).collect::<Vec<_>>())?;
    let accounts: Vec<Uuid> = charges.keys().copied().collect();
    let usual = usual(&mut tx, &accounts).await?;
    // Somebody whose new amount for this month has its own day is charged then, and pays the usual next time.
    let pending: HashSet<Uuid> = sqlx::query_scalar("SELECT account_id FROM billing.told WHERE account_id = ANY($1) AND again AND charged_from > $2")
        .bind(&accounts)
        .bind(club.today)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
    let mut new = Vec::new();
    for (account, c) in charges {
        if !c.asks && !pending.contains(&account) {
            let usual = usual.get(&account).copied();
            new.push(New::of(account, c, usual, false, due));
        }
    }
    write(&mut tx, &club, month, new).await?;
    sqlx::query("UPDATE billing.told_month SET looked_at = now() WHERE club_id = $1 AND month = $2").bind(id).bind(month).execute(&mut *tx).await?;
    super::stops::here().await;
    tx.commit().await?;
    Ok(())
}

#[derive(Serialize)]
struct New {
    id: Uuid,
    account_id: Uuid,
    amount_minor: i64,
    usual_minor: Option<i64>,
    currency: String,
    made_of: MadeOf,
    items: Vec<String>,
    months: BTreeSet<NaiveDate>,
    tells: bool,
    again: bool,
    charged_from: NaiveDate,
}

impl New {
    fn of(account_id: Uuid, c: Charge, usual_minor: Option<i64>, again: bool, charged_from: NaiveDate) -> Self {
        Self {
            id: Uuid::now_v7(),
            account_id,
            amount_minor: c.minor,
            usual_minor,
            currency: c.currency,
            made_of: c.made_of,
            items: c.items,
            months: c.months,
            // Before the first payment there is no usual amount to compare with. They know what they agreed to.
            tells: c.minor > 0 && usual_minor.is_some_and(|u| u != c.minor),
            again,
            charged_from,
        }
    }
}

async fn write(tx: &mut PgConnection, club: &Club, month: NaiveDate, new: Vec<New>) -> Result<()> {
    for some in new.chunks(1000) {
        sqlx::query(
            "INSERT INTO billing.told (id, club_id, month, account_id, amount_minor, usual_minor, currency, made_of, items, months, tells, again, told_on, charged_from)
             SELECT id, $1, $2, account_id, amount_minor, usual_minor, currency, made_of, ARRAY(SELECT jsonb_array_elements_text(items)), ARRAY(SELECT jsonb_array_elements_text(months)::date ORDER BY 1), tells, again, $3, charged_from
             FROM jsonb_to_recordset($4) AS x(id uuid, account_id uuid, amount_minor bigint, usual_minor bigint, currency text, made_of jsonb, items jsonb, months jsonb, tells boolean, again boolean, charged_from date)",
        )
        .bind(club.id)
        .bind(month)
        .bind(club.today)
        .bind(serde_json::to_value(some)?)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Who of a month has to wait, because they would be charged more than they were told or knew in time.
#[derive(Default)]
pub(super) struct Waits {
    /// The payers whose own amount has grown.
    grown: HashMap<Uuid, Grown>,
    /// The groups they are billed with, and the day from which the group is charged.
    groups: HashMap<i32, NaiveDate>,
}

struct Grown {
    charge: Charge,
    usual: Option<i64>,
    from: NaiveDate,
    /// They have to be told now. Otherwise they were, and their day has not come, or the look at the next month tells them.
    tell: bool,
}

impl Waits {
    /// The day before which this payer is not charged, and whether it is for their own amount.
    pub fn of(&self, group: i32, account: Uuid) -> Option<(NaiveDate, bool)> {
        self.groups.get(&group).map(|from| (*from, self.grown.contains_key(&account)))
    }

    /// Writes down whoever has to be told now. The regular work makes the messages.
    pub async fn tell(self, tx: &mut PgConnection, club: &Club, month: NaiveDate) -> Result<()> {
        let new = self.grown.into_iter().filter(|(_, g)| g.tell).map(|(account, g)| {
            let mut one = New::of(account, g.charge, g.usual, true, g.from);
            // Nothing was charged before, and the amount is a new one all the same.
            one.tells = one.amount_minor > 0;
            one
        });
        write(tx, club, month, new.collect()).await
    }
}

/// Sets aside whoever a run would charge more than they were told, and writes down what they are told now. True when somebody waits.
pub(super) async fn tell_run(tx: &mut PgConnection, club: &Club, run: Uuid) -> Result<bool> {
    let month: Option<NaiveDate> = sqlx::query_scalar(
        "SELECT r.period_start FROM billing.run r WHERE r.id = $1 AND EXISTS (SELECT 1 FROM billing.run_item WHERE run_id = r.id AND state = 'new' AND charged_from IS NOT NULL)",
    )
    .bind(run)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(month) = month else { return Ok(false) };
    // The run may have waited for a while, and the days count from now on.
    let items: Vec<Item> = sqlx::query_as(
        "SELECT i.id, i.account_id, i.group_no, i.how IN ('card', 'bank') AS is_charged, i.total_minor - coalesce(i.credit_used_minor, 0) AS minor, i.currency::text AS currency, i.lines, false AS asks
         FROM billing.run_item i WHERE i.run_id = $1 AND i.state = 'new' AND i.group_no IN (SELECT group_no FROM billing.run_item WHERE run_id = $1 AND charged_from IS NOT NULL)",
    )
    .bind(run)
    .fetch_all(&mut *tx)
    .await?;
    let waits = waits(tx, club, month, &items).await?;
    let days: Vec<(Uuid, NaiveDate)> = items.iter().filter_map(|i| Some((i.id, waits.of(i.group_no, i.account_id)?.0))).collect();
    let (ids, from): (Vec<Uuid>, Vec<NaiveDate>) = days.into_iter().unzip();
    sqlx::query("UPDATE billing.run_item i SET charged_from = x.day FROM unnest($2::uuid[], $3::date[]) x(id, day) WHERE i.id = x.id AND i.run_id = $1 AND i.state = 'new' AND i.charged_from IS NOT NULL")
        .bind(run)
        .bind(ids)
        .bind(from)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE billing.run_item SET state = 'held', note = CASE WHEN grown THEN $2 ELSE $3 END, credit_used_minor = 0, updated_at = now() WHERE run_id = $1 AND state = 'new' AND charged_from IS NOT NULL")
        .bind(run)
        .bind(NOTE)
        .bind(SHARES)
        .execute(&mut *tx)
        .await?;
    waits.tell(tx, club, month).await?;
    Ok(true)
}

/// Finds who has to wait. `items` have their credit taken off already.
pub(super) async fn waits(db: &mut PgConnection, club: &Club, month: NaiveDate, items: &[Item]) -> Result<Waits> {
    let looked: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT looked_at FROM billing.told_month WHERE club_id = $1 AND month = $2 AND looked_at IS NOT NULL")
            .bind(club.id)
            .bind(month)
            .fetch_optional(&mut *db)
            .await?;
    let Some(looked) = looked else { return Ok(Waits::default()) };
    let days = days(db, club.id).await?;
    let charges = charges(items)?;
    let accounts: Vec<Uuid> = charges.keys().copied().collect();
    let (rows, usual) = (rows(db, club.id, month, &accounts).await?, usual(db, &accounts).await?);
    // Where nothing was worked out for them, the last payment is what they know.
    let nothing = MadeOf::default();
    let mut found = Vec::new();
    for (account, c) in charges {
        let theirs = rows.get(&account).map_or(&[][..], Vec::as_slice);
        let last = theirs.iter().find(|r| r.charged_from <= club.today);
        let knew = last.map_or_else(|| usual.get(&account).copied().unwrap_or(0), |r| r.amount_minor);
        // An amount somebody has to answer for waits for that.
        if c.minor > knew && !c.asks {
            let before = last.map_or(&nothing, |r| &r.made_of.0);
            found.push((account, last.map_or(looked, |r| r.created_at), before.clone(), knew, c));
        }
    }
    if found.is_empty() {
        return Ok(Waits::default());
    }
    let known = known(db, &found.iter().map(|f| (f.0, f.1, f.4.made_of.memberships.keys().copied().collect())).collect::<Vec<_>>()).await?;
    let not_reached = not_reached(db, club, &found.iter().map(|f| f.0).collect::<Vec<_>>(), &rows).await?;
    let (next_month, next_day) = by_itself::next_day(db, club.id, month).await?;
    let mut out = Waits::default();
    for (account, _, before, knew, charge) in found {
        let more = |now: i64, id: &Uuid, of: &BTreeMap<Uuid, i64>| (now - of.get(id).copied().unwrap_or(0)).max(0);
        let memberships: i64 =
            charge.made_of.memberships.iter().filter(|(id, _)| known.contains(&(account, **id))).map(|(id, now)| more(*now, id, &before.memberships)).sum();
        // A fee that was not there is from something they booked since.
        let bookings: i64 = charge.made_of.bookings.iter().filter(|(id, _)| !before.bookings.contains_key(id)).map(|(_, now)| (*now).max(0)).sum();
        if charge.minor - memberships - bookings <= knew {
            continue;
        }
        let pending = rows.get(&account).and_then(|r| r.iter().find(|r| r.again)).filter(|r| r.charged_from > club.today);
        let (from, tell) = match (pending, days) {
            (Some(p), _) if p.amount_minor >= charge.minor => (p.charged_from, false),
            // It cannot be told any more, so nobody waits for it. A day that was named still counts.
            (Some(p), None) => (p.charged_from, false),
            (None, None) => continue,
            (None, Some(_)) if not_reached.contains(&account) => continue,
            (_, Some(days)) => {
                let from = club.today + Days::new(days.unsigned_abs().into());
                // Too close to the run of the next month, which takes both. They are told what both come to.
                if from + Days::new(u64::from(BY_THE_RUN.unsigned_abs()) + 1) < next_day { (from, true) } else { (next_day.max(next_month), false) }
            }
        };
        out.grown.insert(account, Grown { charge, usual: usual.get(&account).copied(), from, tell });
    }
    for i in items.iter().filter(|i| i.group_no > 0) {
        if let Some(g) = out.grown.get(&i.account_id) {
            let day = out.groups.entry(i.group_no).or_insert(g.from);
            *day = (*day).max(g.from);
        }
    }
    Ok(out)
}

/// The memberships of a payer that cost more only because of what the payer knows: they joined, a member changed something in the app,
/// or the staff changed the plan at its list price and the payer was sent the message about it. One other change since then, and it is
/// not among them. An extra has no list price.
async fn known(db: &mut PgConnection, of: &[(Uuid, DateTime<Utc>, Vec<Uuid>)]) -> Result<HashSet<(Uuid, Uuid)>> {
    let (mut accounts, mut since, mut memberships) = (Vec::new(), Vec::new(), Vec::new());
    for (account, at, theirs) in of {
        for m in theirs {
            accounts.push(*account);
            since.push(*at);
            memberships.push(*m);
        }
    }
    let found: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT q.account_id, q.membership_id FROM unnest($1::uuid[], $2::timestamptz[], $3::uuid[]) q(account_id, since, membership_id)
         JOIN billing.account a ON a.id = q.account_id
         CROSS JOIN LATERAL (SELECT EXISTS (SELECT 1 FROM memberships.membership_start s WHERE s.membership_id = q.membership_id AND s.how = 'joined' AND s.made_at > q.since) AS new) j
         CROSS JOIN LATERAL (SELECT count(*) AS n, bool_and(c.made_by ->> 'kind' = 'member' OR c.kind = 'change_plan' AND c.details ->> 'reason' = 'list_price'
             AND EXISTS (SELECT 1 FROM messages.message g JOIN platform.outbox_event e ON e.id = g.event_id
               WHERE g.person_id = a.person_id AND g.kind = 'membership_changed' AND g.state = 'sent' AND g.created_at > q.since AND e.data ->> 'change_id' = c.id::text)) AS all_known
           FROM memberships.membership_change c WHERE c.membership_id = q.membership_id AND c.made_at > q.since AND c.state IN ('scheduled', 'done')) c
         WHERE CASE WHEN c.n > 0 THEN c.all_known ELSE j.new END",
    )
    .bind(accounts)
    .bind(since)
    .bind(memberships)
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().collect())
}

/// Payers whom a message does not reach: the one about this month did not go out or came back, or there is no address. They are charged
/// as the run says, and the run says how many they are.
async fn not_reached(db: &mut PgConnection, club: &Club, accounts: &[Uuid], rows: &HashMap<Uuid, Vec<Row>>) -> Result<HashSet<Uuid>> {
    let told: Vec<(Uuid, Uuid)> = rows.values().flatten().filter(|r| r.tells && !r.again).map(|r| (r.account_id, r.id)).collect();
    let went: HashSet<Uuid> =
        sqlx::query_scalar("SELECT (holds ->> 'told')::uuid FROM messages.message WHERE holds ? 'told' AND holds ->> 'told' = ANY($1) AND state = 'sent'")
            .bind(told.iter().map(|t| t.1.to_string()).collect::<Vec<_>>())
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
    let mut out: HashSet<Uuid> = told.iter().filter(|t| !went.contains(&t.1)).map(|t| t.0).collect();
    let kind = messages::prepare::one(db, KIND).await?;
    let channels: Vec<&str> = [("email", kind.email), ("sms", kind.sms)].into_iter().filter(|c| c.1).map(|c| c.0).collect();
    let rest: Vec<Uuid> = accounts.iter().filter(|a| !out.contains(a)).copied().collect();
    let people: Vec<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT id, person_id FROM billing.account WHERE id = ANY($1)").bind(rest).fetch_all(&mut *db).await?;
    let at = crate::access::Club::read(&mut *db, club.id).await?;
    for (account, person) in people {
        let mut address = false;
        for channel in &channels {
            if let (false, Some(person)) = (address, person) {
                address = messages::reader(db, person, channel, Some(&at)).await?.1.is_some();
            }
        }
        if !address {
            out.insert(account);
        }
    }
    Ok(out)
}

/// The amounts of a month matter until its run is over, and what somebody was told is kept for a year.
pub async fn tidy(app: &App) -> Result<()> {
    let month = month_of(Utc::now().date_naive()).0;
    for (sql, before) in [
        ("DELETE FROM billing.told WHERE month < $1 AND NOT tells", month - Months::new(1)),
        ("DELETE FROM billing.told WHERE month < $1", month - Months::new(12)),
        ("DELETE FROM billing.told_month WHERE month < $1", month - Months::new(12)),
    ] {
        sqlx::query(sql).bind(before).execute(&app.pool).await?;
    }
    Ok(())
}

/// How many payers a run charges another amount than the usual without knowing that the message about it went out.
pub(super) const NOT_TOLD: &str = "SELECT count(DISTINCT i.account_id) FROM billing.run r JOIN platform.club c ON c.id = r.club_id JOIN billing.run_item i ON i.run_id = r.id
   CROSS JOIN LATERAL (SELECT t.id, t.tells FROM billing.told t WHERE t.club_id = r.club_id AND t.month = r.period_start AND t.account_id = i.account_id AND t.charged_from <= platform.local(r.started_at, c.zone_moments, c.zone_offsets)::date
     ORDER BY t.created_at DESC, t.id DESC LIMIT 1) t
   WHERE r.id = $1 AND r.kind = 'bill' AND r.started_at IS NOT NULL AND i.how IN ('card', 'bank') AND i.total_minor > coalesce(i.credit_used_minor, 0) AND i.state NOT IN ('held', 'gone')
     AND t.tells AND NOT EXISTS (SELECT 1 FROM messages.message m WHERE m.holds ? 'told' AND m.holds ->> 'told' = t.id::text AND m.state = 'sent')";
