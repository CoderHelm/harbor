//! Half a year behind the demo. Harbor's own code does the work of one day after the other, always today, and in
//! between everything that was done so far is moved back by the days to the next one. No part of the server can write
//! a day that has passed, and this is the only place that moves one.
//!
//! It needs the marks of [`Made`], which only a database has that this run of the program has just made for the demo.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Days, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone, Utc};
use harbor_core::zone::Zone;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::billing::owed::month_of;
use crate::db::fixed;
use crate::error::{Error, Result};

/// Another one each time the program starts.
static RUN: LazyLock<String> = LazyLock::new(|| format!("being made for the demo by {:032x}", rand::random::<u128>()));

/// A database that is being made for the demo at this moment, by this run of the program.
#[derive(Debug)]
pub struct Made(());

impl Made {
    /// Marks a new database. Only for whoever has just made it.
    pub(crate) async fn mark(db: &PgPool) -> Result<()> {
        comment(db, Some(&RUN)).await
    }

    /// Takes the mark away again, so nothing in the database can be moved from then on.
    pub(crate) async fn finish(db: &PgPool) -> Result<()> {
        comment(db, None).await
    }

    /// None for every other database, and for one that an earlier run left behind.
    pub async fn here(db: &mut PgConnection) -> Result<Option<Self>> {
        let said: Option<String> =
            sqlx::query_scalar("SELECT shobj_description(oid, 'pg_database') FROM pg_database WHERE datname = current_database()").fetch_one(db).await?;
        Ok((said.as_ref() == Some(&*RUN)).then_some(Self(())))
    }
}

async fn comment(db: &PgPool, said: Option<&str>) -> Result<()> {
    let name: String = sqlx::query_scalar("SELECT quote_ident(current_database())").fetch_one(db).await?;
    // Only letters, digits and spaces are ever written here.
    let said = said.map_or("NULL".into(), |s| format!("'{s}'"));
    sqlx::query(fixed(format!("COMMENT ON DATABASE {name} IS {said}"))).execute(db).await?;
    Ok(())
}

/// Days on which something happened, with the moment beside them. They move.
pub const MOVES: &[(&str, &str)] = &[
    ("billing.account", "blocked_since created_at"),
    ("billing.agreement", "agreed_at"),
    ("billing.billed_days", "created_at"),
    ("billing.by_itself", "decided_at looked_at paused_at updated_at"),
    ("billing.club_settings", "updated_at"),
    ("billing.comparison", "created_at"),
    ("billing.confirmed", "confirmed_at"),
    ("billing.correction", "created_at"),
    ("billing.credit_about", "updated_at"),
    ("billing.debt_case", "closed_at created_at opened_on promised_on updated_at"),
    ("billing.debt_step", "ended_at set_at"),
    ("billing.debt_step_done", "done_on"),
    ("billing.deposit", "created_at received_on"),
    ("billing.dispute", "created_at updated_at"),
    ("billing.gift_card", "created_at"),
    ("billing.gift_card_move", "created_at"),
    ("billing.installment", "due_on"),
    ("billing.installment_plan", "created_at"),
    ("billing.invoice", "created_at due_on issued_on"),
    ("billing.ledger_entry", "created_at entry_date"),
    ("billing.ledger_txn", "created_at"),
    ("billing.method_link", "asked_at closing_at created_at expires_at gone_at listed_at opened_at"),
    ("billing.method_setup", "created_at updated_at"),
    ("billing.missed_days", "found_at settled_at"),
    ("billing.not_banked", "since taken_on"),
    ("billing.open_invoice", "due_on issued_on"),
    ("billing.opening_balance", "as_of created_at updated_at"),
    ("billing.owing", "sure_until"),
    ("billing.pages_stopped", "until"),
    ("billing.payment", "created_at hangs_since received_on settled_at tried_on"),
    ("billing.payment_failure", "answer_by created_at lifted_at reminded_at updated_at waits_since"),
    ("billing.payment_method", "agreed_on created_at ended_at ended_on proved_at updated_at"),
    ("billing.payout", "arrived_on created_at"),
    ("billing.payout_report", "arrived_at read_at"),
    ("billing.payout_usual", "first"),
    ("billing.place", "sold_at"),
    ("billing.place_end", "decided_at ended_at"),
    ("billing.price", "created_at ended_at"),
    ("billing.proof_item", "asked_at"),
    ("billing.proof_run", "created_at finished_at updated_at"),
    ("billing.provider_account", "created_at payouts_to updated_at"),
    ("billing.provider_ask", "answered_at created_at"),
    ("billing.provider_notice", "received_at"),
    ("billing.provider_refusal", "began_at ended_at"),
    ("billing.refund", "created_at settled_at"),
    ("billing.run", "asked_at created_at finished_at previewed_at reminded_at started_at told_at updated_at"),
    ("billing.run_item", "confirmed_at updated_at"),
    ("billing.run_work", "next_at still_since updated_at"),
    ("billing.settlement", "created_at"),
    ("billing.shared_fee", "ended_at made_at"),
    ("billing.shared_line", "placed_at"),
    ("billing.shared_payout", "arrived_on created_at"),
    ("billing.split", "created_at"),
    ("billing.switch_exception", "created_at settled_at"),
    ("billing.tax_rate", "created_at"),
    ("billing.terminal", "created_at ended_at"),
    ("billing.unpaid", "late_since told_on"),
    ("billing.untried", "at"),
    ("billing.write_off", "created_at decided_at"),
];

/// Days of the calendar: the months that are billed and the hour they are billed at, how long a card can be used, since when a tax is asked for,
/// the days of a program somebody has a place in, and the days a price is for sale.
/// What another system says it did has the days that system gave.
/// How far a provider's list has been read is about the provider, and the demo asks none.
pub const STAYS: &[(&str, &str)] = &[
    ("billing.billed_days", "first_day last_day period_start there_until"),
    ("billing.billed_in_part", "period_start said_at until"),
    ("billing.by_itself", "month once_at said_late said_month"),
    ("billing.by_itself_time", "from_month until_month"),
    ("billing.gift_card", "expires_on"),
    ("billing.invoice", "period_end period_start"),
    ("billing.invoice_line", "period_end period_start"),
    ("billing.last_word", "paid_to said_at"),
    ("billing.missed_days", "first_day last_day"),
    ("billing.old_invoice", "created_at due_on issued_on period_from period_to updated_at"),
    ("billing.old_payment", "created_at decided_at paid_on period_from period_to taken_at updated_at"),
    ("billing.owing", "method_until"),
    ("billing.payment_method", "expires_on"),
    ("billing.place", "first_on last_on"),
    ("billing.price", "sold_from sold_to"),
    ("billing.proof_run", "next_run"),
    ("billing.provider_look", "created_at listed_to read_to updated_at worked_at"),
    ("billing.run", "due_at period_end period_start"),
    ("billing.said_paid", "after answered_at gone_at paid_to told_at"),
    ("billing.split", "ends_on starts_on"),
    ("billing.tax_rate", "ends_on starts_on"),
];

/// Moments that are written inside something else.
const INSIDE: &[(&str, &str, &str)] = &[
    ("billing.provider_ask", "body", "{what,charge,asked_at}"),
    ("billing.provider_ask", "body", "{what,refund,asked_at}"),
    ("billing.provider_notice", "about", "{dispute,answer_by}"),
];

/// The lines that say who did what. Only the ones written since the work began move.
const TOLD: &[(&str, &str)] = &[("platform.audit_log", "occurred_at"), ("platform.outbox_event", "occurred_at published_at")];

/// How many months are billed before this one.
const MONTHS: u32 = 5;

/// One day of work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Day {
    pub on: NaiveDate,
    /// The day the demo is made.
    pub today: NaiveDate,
}

impl Day {
    pub fn ago(self) -> i64 {
        (self.today - self.on).num_days()
    }
    /// Days since the month was billed.
    pub fn since_billing(self) -> i64 {
        i64::from(self.on.day0())
    }
    /// How many months were billed after this one.
    pub fn months_ago(self) -> i32 {
        (self.today.year() - self.on.year()) * 12 + self.today.month0() as i32 - self.on.month0() as i32
    }
    pub fn is_first(self) -> bool {
        self.months_ago() == MONTHS as i32 && self.on.day() == 1
    }
    /// The morning for a run, and the hours a desk is open for the rest.
    fn hour(self) -> u32 {
        if self.on.day() == 1 { 6 } else { 9 + (self.on.num_days_from_ce().unsigned_abs() * 5) % 7 }
    }
    /// The minute this day's work is said to have begun. Today it is now, or the last minute that is still today at every club.
    fn at(self, now: NaiveDateTime, last: NaiveDateTime) -> NaiveDateTime {
        let hour = NaiveTime::from_hms_opt(self.hour(), 4 + self.on.day() % 40, 0).unwrap_or_default();
        if self.on == self.today { now.min(last) } else { self.on.and_time(hour) }
    }
}

/// Every day on which something happens, oldest first: the first of each month and the days its reminders are due, the
/// days the bills that are late were written, and the last two.
pub fn days(today: NaiveDate) -> Vec<Day> {
    let first = month_of(today).0;
    let begins = first - Months::new(MONTHS);
    let mut all: BTreeSet<NaiveDate> = [59, 41, 34, 33, 27, 20, 19, 16, 13, 9, 8, 2, 1, 0].into_iter().map(|n| today - Days::new(n)).collect();
    for month in (0..=MONTHS).map(|n| first - Months::new(n)) {
        all.extend([0, 3, 7, 8, 14, 21].into_iter().map(|n| month + Days::new(n)).filter(|d| *d <= today));
    }
    all.into_iter().filter(|d| *d >= begins).map(|on| Day { on, today }).collect()
}

/// The last minute that is still this day at every club. For two hours each night it is over at some of them, and what is
/// dated today cannot have happened later.
pub fn last_minute<'a>(today: NaiveDate, zones: impl IntoIterator<Item = &'a str>) -> Option<DateTime<Utc>> {
    let midnight = today.succ_opt()?.and_time(NaiveTime::MIN);
    let ends = zones.into_iter().filter_map(|name| {
        let zone = Zone::of_club(name);
        // Where the clock skips midnight, the next day begins an hour later on it.
        let begins = zone.from_local_datetime(&midnight).earliest().or_else(|| zone.from_local_datetime(&(midnight + TimeDelta::hours(1))).earliest())?;
        Some(begins.to_utc() - TimeDelta::minutes(1))
    });
    ends.min()
}

/// What was there before the work began, and how far the last day was moved so far.
pub struct Past {
    /// The lines of the activity and the events that were there before.
    before: Vec<Uuid>,
    zone: String,
    /// See [`last_minute`].
    last: DateTime<Utc>,
    /// How far this day's work is from where it belongs.
    away: Option<(TimeDelta, i64)>,
    moved: (TimeDelta, i64),
}

impl Past {
    pub async fn begin(db: &mut PgConnection, zone: &str, last: DateTime<Utc>) -> Result<Self> {
        let before = sqlx::query_scalar("SELECT id FROM platform.audit_log UNION ALL SELECT id FROM platform.outbox_event").fetch_all(db).await?;
        Ok(Self { before, zone: zone.into(), last, away: None, moved: Default::default() })
    }

    /// Makes room for the work of a day: all that was done so far goes back by the days that lie between.
    pub async fn turn_to(&mut self, db: &PgPool, day: Day) -> Result<()> {
        let (now, last) = self.clock(db).await?;
        let away = (day.at(now, last) - now, (day.on - now.date()).num_days());
        if let Some(was) = self.away {
            self.go(db, (was.0 - away.0, was.1 - away.1)).await?;
        }
        self.away = Some(away);
        Ok(())
    }

    /// Puts today's work where it belongs when it is not said to have happened now.
    pub async fn today_is_done(&mut self, db: &PgPool) -> Result<()> {
        let (now, last) = self.clock(db).await?;
        let by = (now.min(last) - now, self.away.take().map_or(0, |away| away.1));
        if by == Default::default() { Ok(()) } else { self.go(db, by).await }
    }

    /// Now, and the last minute of today, on the clock everything is moved by.
    async fn clock(&self, db: &PgPool) -> Result<(NaiveDateTime, NaiveDateTime)> {
        Ok(sqlx::query_as("SELECT platform.local(now(), moments, offsets), platform.local($2, moments, offsets) FROM platform.zone WHERE name = $1")
            .bind(&self.zone)
            .bind(self.last)
            .fetch_one(db)
            .await?)
    }

    async fn go(&mut self, db: &PgPool, by: (TimeDelta, i64)) -> Result<()> {
        move_all(db, &self.zone, by, &self.before).await?;
        self.moved = (self.moved.0 + by.0, self.moved.1 + by.1);
        Ok(())
    }

    /// Puts what a club brought from its old system back to today, because Harbor does not bill it yet.
    pub async fn came_today(&self, db: &PgPool, club: Uuid) -> Result<()> {
        let mut tx = db.begin().await?;
        let off = Off::all(&mut tx).await?;
        let by = (-self.moved.0, -self.moved.1);
        for (table, only) in [
            ("billing.opening_balance", "account_id IN (SELECT id FROM billing.account WHERE club_id = $4)"),
            ("billing.ledger_entry", "txn_id IN (SELECT txn_id FROM billing.ledger_line WHERE club_id = $4)"),
            ("billing.ledger_txn", "club_id = $4"),
        ] {
            let columns = MOVES.iter().find(|m| m.0 == table).map(|m| m.1).unwrap_or_default();
            let sql = format!("{} WHERE {only}", sets(&mut tx, table, columns).await?);
            sqlx::query(fixed(sql)).bind(&self.zone).bind(by.0.num_seconds() as f64).bind(by.1 as i32).bind(club).execute(&mut *tx).await?;
        }
        off.on_again(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

/// `UPDATE` of the days ($3) and the moments ($2) of a table, by the clock of a zone ($1).
async fn sets(db: &mut PgConnection, table: &str, columns: &str) -> Result<String> {
    let names: Vec<&str> = columns.split(' ').collect();
    let types: Vec<(String, bool)> = sqlx::query_as(
        "SELECT attname::text, atttypid = 'date'::regtype FROM pg_attribute WHERE attrelid = $1::regclass AND attname = ANY($2) AND NOT attisdropped ORDER BY attnum",
    )
    .bind(table)
    .bind(&names)
    .fetch_all(db)
    .await?;
    let missing = names.iter().find(|n| !types.iter().any(|t| t.0 == **n));
    if let Some(missing) = missing {
        return Err(Error::Broken(anyhow::anyhow!("{table} has no {missing}")));
    }
    let set = types.iter().map(|(c, day)| if *day { format!("{c} = {c} + $3::int") } else { format!("{c} = {}", moment(c)) });
    // Every statement has the same three values, whatever it needs.
    Ok(format!(
        "UPDATE {table} SET {} FROM (SELECT moments, offsets FROM platform.zone WHERE name = $1::text AND $2::float8 IS NOT NULL AND $3::int IS NOT NULL) z",
        set.collect::<Vec<_>>().join(", ")
    ))
}

fn moment(what: &str) -> String {
    format!("platform.moment(platform.local({what}, z.moments, z.offsets) + make_interval(secs => $2::float8), z.moments, z.offsets)")
}

/// Moves everything that has to do with money by this long and by this many days, in one transaction. Refuses a database
/// that this run of the program is not making for the demo right now.
pub async fn move_all(db: &PgPool, zone: &str, (long, days): (TimeDelta, i64), before: &[Uuid]) -> Result<()> {
    let mut tx = db.begin().await?;
    let off = Off::all(&mut tx).await?;
    let (secs, days) = (long.num_seconds() as f64, days as i32);
    for (table, columns) in MOVES {
        let sql = sets(&mut tx, table, columns).await?;
        sqlx::query(fixed(sql)).bind(zone).bind(secs).bind(days).execute(&mut *tx).await?;
    }
    for (table, columns) in TOLD {
        let sql = format!("{} WHERE id <> ALL($4)", sets(&mut tx, table, columns).await?);
        sqlx::query(fixed(sql)).bind(zone).bind(secs).bind(days).bind(before).execute(&mut *tx).await?;
    }
    for (table, column, path) in INSIDE {
        let moved = moment(&format!("({column} #>> '{path}')::timestamptz"));
        let sql = format!(
            "UPDATE {table} SET {column} = jsonb_set({column}, '{path}', to_jsonb({moved})) FROM platform.zone z WHERE z.name = $1 AND {column} #>> '{path}' IS NOT NULL"
        );
        sqlx::query(fixed(sql)).bind(zone).bind(secs).execute(&mut *tx).await?;
    }
    off.on_again(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

/// The tables whose own rules are off until this transaction ends well. If it does not, they were never off.
struct Off(Vec<String>);

impl Off {
    async fn all(tx: &mut PgConnection) -> Result<Self> {
        let made = Made::here(tx).await?;
        if made.is_none() {
            return Err(Error::conflict("Only a database that is being made for the demo right now has its days moved. Nothing was changed."));
        }
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT tgrelid::regclass::text FROM pg_trigger WHERE NOT tgisinternal AND tgrelid::regclass::text = ANY($1) ORDER BY 1",
        )
        .bind(MOVES.iter().chain(TOLD).map(|m| m.0).collect::<Vec<_>>())
        .fetch_all(&mut *tx)
        .await?;
        for table in &tables {
            sqlx::query(fixed(format!("ALTER TABLE {table} DISABLE TRIGGER USER"))).execute(&mut *tx).await?;
        }
        Ok(Self(tables))
    }

    async fn on_again(self, tx: &mut PgConnection) -> Result<()> {
        for table in self.0 {
            sqlx::query(fixed(format!("ALTER TABLE {table} ENABLE TRIGGER USER"))).execute(&mut *tx).await?;
        }
        Ok(())
    }
}

/// Asks the database whether every rule is at work again and the books are right. The demo is not used if one of them is not.
pub async fn sound(db: &PgPool) -> Result<()> {
    for (what, sql) in [
        ("a rule of a table is off", "SELECT count(*) FROM pg_trigger WHERE tgenabled <> 'O'"),
        ("the ledger is not even", "SELECT count(*) FROM (SELECT 1 FROM billing.ledger_line GROUP BY txn_id, currency HAVING sum(amount_minor) <> 0) x"),
        (
            "days were billed for another amount than the bill says",
            "SELECT count(*) FROM billing.billed_days d WHERE d.billed_by = 'harbor' AND d.amount_minor <> (SELECT coalesce(sum(l.net_minor), 0) FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.billed_days_id = d.id AND i.kind = 'invoice')",
        ),
        ("the list of who owes is not what the ledger says", "SELECT count(*) FROM platform.club c CROSS JOIN LATERAL billing.owing_off(c.id)"),
        (
            "the list of who is late is not what the bills say",
            "SELECT count(*) FROM (SELECT account_id, person_id, late_since, why, tries, told_on, invoices FROM billing.unpaid EXCEPT SELECT account_id, person_id, late_since, why, tries, told_on, invoices FROM billing.to_unpaid) x",
        ),
        ("the number of an invoice is missing", "SELECT count(*) FROM (SELECT 1 FROM billing.invoice GROUP BY club_id, kind HAVING max(number) <> count(*)) x"),
        (
            "the numbers of invoices do not rise with their days",
            "SELECT count(*) FROM (SELECT issued_on < lag(issued_on) OVER (PARTITION BY club_id, kind ORDER BY number) AS falls FROM billing.invoice) x WHERE falls",
        ),
        (
            "something is dated after today",
            "SELECT count(*) FROM billing.invoice i JOIN platform.club c ON c.id = i.club_id WHERE i.issued_on > platform.local(now(), c.zone_moments, c.zone_offsets)::date OR i.created_at > now()",
        ),
        ("a payment is dated after today", "SELECT count(*) FROM billing.payment WHERE greatest(created_at, settled_at) > now()"),
    ] {
        let found: i64 = sqlx::query_scalar(fixed(sql.into())).fetch_one(db).await?;
        if found > 0 {
            return Err(Error::Broken(anyhow::anyhow!("The demo was not made: {what} ({found}).")));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn d(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    #[test]
    fn the_days_count_back_from_the_day_the_demo_is_made() {
        // The first and the last of a month, the end of February, both changes of the clock, and a new year.
        for today in ["2027-01-01", "2027-01-31", "2028-02-29", "2027-03-01", "2027-03-14", "2027-11-07", "2026-12-25", "2027-03-31"] {
            let today = d(today);
            let days = days(today);
            assert!(days.windows(2).all(|w| w[0].on < w[1].on), "{today}: each day once, oldest first");
            assert_eq!(days.last().unwrap().on, today);
            assert!(days[0].is_first() && days.iter().filter(|x| x.is_first()).count() == 1, "{today}: it begins with a month");
            let billed: Vec<i32> = days.iter().filter(|x| x.on.day() == 1).map(|x| x.months_ago()).collect();
            assert_eq!(billed, [5, 4, 3, 2, 1, 0], "{today}");
            for late in [59, 34, 19] {
                assert!(days.iter().any(|x| x.ago() == late), "{today}: the bill of {late} days ago");
            }
        }
        assert_eq!(days(d("2027-01-31"))[0].on, d("2026-08-01"));
        assert_eq!(days(d("2027-01-01"))[0].on, d("2026-08-01"));
    }

    #[test]
    fn the_work_of_a_day_is_done_while_the_club_is_open_and_today_is_now() {
        let now = d("2027-01-31").and_hms_opt(2, 7, 9).unwrap();
        for day in days(now.date()) {
            let at = day.at(now, now.date().and_hms_opt(21, 59, 0).unwrap());
            assert_eq!(at.date(), day.on);
            assert!(day.on == now.date() && at == now || (6..=15).contains(&day.hour()), "{at}");
        }
    }

    #[test]
    fn what_is_dated_a_day_happened_on_that_day_at_every_club() {
        let zones: Vec<&str> = crate::demo::CLUBS.iter().map(|c| c.1).collect();
        // The first of a month, days of a reminder, an ordinary one, and both changes of the clock.
        for first in ["2027-01-01", "2027-01-04", "2027-01-08", "2027-01-15", "2027-01-19", "2027-03-13", "2027-03-14", "2027-11-06", "2027-11-07"] {
            // From the evening until it is the next day everywhere, with 05:17 UTC among them.
            for minutes in 0..=360 {
                let now = d(first).and_hms_opt(0, 0, 0).unwrap().and_utc() + TimeDelta::minutes(25 * 60 + minutes);
                let today = crate::demo::day_at(now);
                let last = last_minute(today, zones.iter().copied()).unwrap();
                // The clock all clubs count by meanwhile: the one where the day begins last.
                let zone = Zone::of_club("America/Denver");
                let on = |t: DateTime<Utc>| t.with_timezone(&zone).naive_local();
                let mut before = None;
                for day in days(today) {
                    let at = zone.from_local_datetime(&day.at(on(now), on(last))).earliest().unwrap().to_utc();
                    assert!(at <= now, "{now}: {} lies ahead", day.on);
                    assert!(before < Some(at), "{now}: {} is before what it follows", day.on);
                    before = Some(at);
                    for name in &zones {
                        assert_eq!(at.with_timezone(&Zone::of_club(name)).date_naive(), day.on, "{now} at a club in {name}");
                    }
                }
                let over = zones.iter().any(|name| now.with_timezone(&Zone::of_club(name)).date_naive() > today);
                assert!(if over { before == Some(last) } else { before > Some(now - TimeDelta::minutes(2)) }, "{now}: {before:?}");
            }
        }
    }

    #[test]
    fn a_day_ends_where_it_ends_first() {
        let at = |day, zones: &[&str]| last_minute(d(day), zones.iter().copied()).unwrap().to_rfc3339();
        assert_eq!(at("2027-01-01", &["America/Denver", "America/New_York", "America/Chicago"]), "2027-01-02T04:59:00+00:00");
        // Between midnight and one in Chicago the day is over in New York as well, and there it ended first.
        assert_eq!(at("2027-01-01", &["America/Denver", "America/Chicago"]), "2027-01-02T05:59:00+00:00");
        // Clocks in Cairo go from midnight to one.
        assert_eq!(at("2027-04-29", &["Africa/Cairo"]), "2027-04-29T21:59:00+00:00");
    }
}
