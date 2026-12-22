//! What a membership owes for a month. The preview, the run and the comparison all
//! ask here, so they can never disagree.
//!
//! It goes by the price lines, the freezes and the cadence of the plan.

use std::collections::HashMap;

use chrono::{Datelike, Days, Months, NaiveDate};
use harbor_core::tax::part;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct Owed {
    pub membership_id: Uuid,
    pub plan_id: Uuid,
    pub plan: String,
    /// The first person covered, for the words on the bill.
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    /// The membership's own payer.
    pub account_id: Uuid,
    pub currency: String,
    /// The days it is for.
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub parts: Vec<Part>,
    pub frozen_days: i64,
    /// Whole days it is charged for, of the days in the month. The same when nothing is left out.
    pub days: i64,
    pub of_days: i64,
    /// It was not billed for longer than this looks back, so older months are left out.
    pub gap: bool,
    pub cadence: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub price_line: Uuid,
    pub reason: String,
    pub note: Option<String>,
    pub amount_minor: i64,
    /// The price for the whole month or year.
    pub full_minor: i64,
}

impl Owed {
    pub fn amount(&self) -> i64 {
        self.parts.iter().map(|p| p.amount_minor).sum()
    }
}

#[derive(FromRow, Clone)]
struct Terms {
    id: Uuid,
    account_id: Uuid,
    plan_id: Uuid,
    plan: String,
    cadence: String,
    currency: String,
    state: String,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    billed_through: Option<NaiveDate>,
    /// The first day Harbor bills it, after another system did.
    harbor_from: Option<NaiveDate>,
    person_id: Option<Uuid>,
    person: Option<String>,
}

#[derive(FromRow, Clone)]
struct Price {
    membership_id: Uuid,
    id: Uuid,
    amount_minor: i64,
    reason: String,
    note: Option<String>,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
}

/// The first and last day of the month a day is in.
pub fn month_of(day: NaiveDate) -> (NaiveDate, NaiveDate) {
    let first = day.with_day(1).unwrap_or(day);
    (first, first + Months::new(1) - Days::new(1))
}

/// How to count what was billed before.
#[derive(Clone, Copy, PartialEq)]
pub enum Since {
    /// Only what has not been billed yet, from the day Harbor bills.
    LastBilled,
    /// The same, whoever has to bill it.
    AnySystem,
    /// The month by itself, as if nothing had been billed. Used to compare months.
    Never,
}

/// What each membership of a club owes for the month that `month` is in. `only` narrows it to some memberships.
pub async fn owed(db: &mut PgConnection, club: Uuid, month: NaiveDate, prorate: bool, since: Since, only: Option<&[Uuid]>) -> Result<Vec<Owed>> {
    let (first, last) = month_of(month);
    let mut terms: Vec<Terms> = sqlx::query_as(
        "SELECT m.id, m.account_id, m.plan_id, p.name AS plan, p.billing_cadence AS cadence, a.currency::text AS currency, m.state, m.starts_on, m.ends_on,
           greatest(m.billed_through, (SELECT max(last_day) FROM billing.billed_days WHERE membership_id = m.id)) AS billed_through, billing.harbor_from(m.id) AS harbor_from, w.person_id, w.person
         FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id JOIN billing.account a ON a.id = m.account_id
         LEFT JOIN LATERAL (SELECT mp.person_id, pe.first_name || ' ' || pe.last_name AS person FROM memberships.membership_person mp JOIN people.person pe ON pe.id = mp.person_id
           WHERE mp.membership_id = m.id ORDER BY mp.role DESC, mp.starts_on, mp.id LIMIT 1) w ON true
         WHERE m.club_id = $1 AND m.starts_on <= $3 AND (m.ends_on IS NULL OR m.ends_on >= $2::date - interval '1 month') AND ($4::uuid[] IS NULL OR m.id = ANY($4))
         ORDER BY m.id",
    )
    .bind(club)
    .bind(first)
    .bind(last)
    .bind(only)
    .fetch_all(&mut *db)
    .await?;
    let mut since = since;
    if since == Since::AnySystem {
        terms.iter_mut().for_each(|t| t.harbor_from = None);
        since = Since::LastBilled;
    }
    let ids: Vec<Uuid> = terms.iter().map(|t| t.id).collect();
    let mut prices: HashMap<Uuid, Vec<Price>> = HashMap::new();
    let lines: Vec<Price> =
        sqlx::query_as("SELECT membership_id, id, amount_minor, reason, note, starts_on, ends_on FROM memberships.membership_price_line WHERE membership_id = ANY($1) ORDER BY starts_on, id")
            .bind(&ids)
            .fetch_all(&mut *db)
            .await?;
    for l in lines {
        prices.entry(l.membership_id).or_default().push(l);
    }
    let mut freezes: HashMap<Uuid, Vec<(NaiveDate, Option<NaiveDate>)>> = HashMap::new();
    let rows: Vec<(Uuid, NaiveDate, Option<NaiveDate>)> =
        sqlx::query_as("SELECT membership_id, starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = ANY($1)")
            .bind(&ids)
            .fetch_all(db)
            .await?;
    for (id, from, to) in rows {
        freezes.entry(id).or_default().push((from, to));
    }
    Ok(terms
        .into_iter()
        .flat_map(|t| {
            let (p, f) = (prices.get(&t.id).map(Vec::as_slice).unwrap_or_default(), freezes.get(&t.id).map(Vec::as_slice).unwrap_or_default());
            of(&t, p, f, first, last, prorate, since)
        })
        .collect())
}

/// Says that Harbor bills a membership for these days. The database refuses a day it has already.
/// The invoice lines for them have to follow in the same transaction.
pub async fn billed(tx: &mut PgConnection, o: &Owed) -> Result<()> {
    sqlx::query("INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, amount_minor) VALUES ($1, $2, $3, $4, 'harbor', $5)")
        .bind(Uuid::now_v7())
        .bind(o.membership_id)
        .bind(o.from)
        .bind(o.to)
        .bind(o.amount())
        .execute(&mut *tx)
        .await?;
    through(tx, o.membership_id, o.to).await
}

/// Days another system billed before the club came to Harbor.
pub struct Before<'a> {
    pub membership_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// A name for that system. `harbor` is taken.
    pub billed_by: &'a str,
    pub reference: Option<&'a str>,
    pub amount_minor: Option<i64>,
}

/// Records days that were billed before, so that Harbor never bills them. False when exactly
/// this was recorded already. Days that meet any billed ones are refused.
pub async fn billed_before(tx: &mut PgConnection, b: Before<'_>) -> Result<bool> {
    if b.billed_by.trim().is_empty() || b.billed_by == "harbor" {
        return Err(Error::invalid("billed_by", "Name the system that billed these days."));
    }
    if b.to < b.from {
        return Err(Error::invalid("to", "The last day comes before the first."));
    }
    // Held, so that a run which is about to bill this membership waits or has finished.
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(b.membership_id).fetch_optional(&mut *tx).await?;
    if found.is_none() {
        return Err(Error::not_found("membership"));
    }
    let met: Vec<(NaiveDate, NaiveDate, String, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT first_day, last_day, billed_by, reference, amount_minor FROM billing.billed_days WHERE membership_id = $1 AND first_day <= $3 AND last_day >= $2 ORDER BY first_day",
    )
    .bind(b.membership_id)
    .bind(b.from)
    .bind(b.to)
    .fetch_all(&mut *tx)
    .await?;
    if let Some((from, to, by, reference, amount)) = met.first() {
        if (*from, *to, by.as_str(), reference.as_deref(), *amount) == (b.from, b.to, b.billed_by, b.reference, b.amount_minor) {
            return Ok(false);
        }
        return Err(Error::conflict(format!("This membership is billed from {from} to {to} already, by {by}.")));
    }
    sqlx::query(
        "INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, reference, amount_minor) VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::now_v7())
    .bind(b.membership_id)
    .bind(b.from)
    .bind(b.to)
    .bind(b.billed_by)
    .bind(b.reference)
    .bind(b.amount_minor)
    .execute(&mut *tx)
    .await?;
    through(tx, b.membership_id, b.to).await?;
    Ok(true)
}

async fn through(tx: &mut PgConnection, membership: Uuid, day: NaiveDate) -> Result<()> {
    sqlx::query("UPDATE memberships.membership SET billed_through = $2, version = version + 1, updated_at = now() WHERE id = $1 AND (billed_through IS NULL OR billed_through < $2)")
        .bind(membership)
        .bind(day)
        .execute(tx)
        .await?;
    Ok(())
}

fn of(t: &Terms, prices: &[Price], freezes: &[(NaiveDate, Option<NaiveDate>)], first: NaiveDate, last: NaiveDate, prorate: bool, since: Since) -> Vec<Owed> {
    // One month back at most. Somebody has to look at anything older.
    let floor = first - Months::new(1);
    let begins = match (since, t.billed_through) {
        (Since::Never, _) => t.starts_on.max(first),
        (_, Some(b)) => b + Days::new(1),
        (_, None) => t.starts_on,
    };
    // Days before Harbor took over are never billed here. When nobody billed them, somebody has to look.
    let ours = t.harbor_from.filter(|_| since == Since::LastBilled).unwrap_or(NaiveDate::MIN);
    let unbilled = begins < ours && begins <= last;
    let begins = begins.max(ours);
    let blank = |from, to, gap| Owed {
        membership_id: t.id,
        plan_id: t.plan_id,
        plan: t.plan.clone(),
        person_id: t.person_id,
        person: t.person.clone(),
        account_id: t.account_id,
        currency: t.currency.clone(),
        from,
        to,
        parts: Vec::new(),
        frozen_days: 0,
        days: 1,
        of_days: 1,
        gap,
        cadence: t.cadence.clone(),
    };
    let on = |day: NaiveDate| prices.iter().filter(move |p| p.starts_on <= day && p.ends_on.is_none_or(|e| e >= day));
    let whole = |p: &Price| Part { price_line: p.id, reason: p.reason.clone(), note: p.note.clone(), amount_minor: p.amount_minor, full_minor: p.amount_minor };
    let running = |day: NaiveDate| t.ends_on.is_none_or(|e| e >= day);
    match t.cadence.as_str() {
        "once" => {
            let due = t.starts_on;
            let not_yet = since == Since::Never || t.billed_through.is_none();
            if !not_yet || due < ours || due > last || due < if since == Since::Never { first } else { floor } {
                return Vec::new();
            }
            let mut o = blank(due, due, false);
            o.parts = on(due).map(whole).collect();
            vec![o]
        }
        "yearly" => {
            // Due on the day after the last paid year, or on the day it started.
            let base = t.billed_through.map_or(t.starts_on, |b| b + Days::new(1));
            let year =
                |n: i32| if n < 0 { base.checked_sub_months(Months::new(n.unsigned_abs() * 12)) } else { base.checked_add_months(Months::new(n as u32 * 12)) };
            let earliest = if since == Since::Never { first } else { floor };
            let years = if since == Since::LastBilled && t.billed_through.is_some() { 0..=0 } else { -80..=80 };
            let Some(due) = years.filter_map(year).find(|d| *d >= earliest.max(t.starts_on).max(ours) && *d <= last) else { return Vec::new() };
            if !running(due) {
                return Vec::new();
            }
            let mut o = blank(due, due + Months::new(12) - Days::new(1), false);
            o.parts = on(due).map(whole).collect();
            vec![o]
        }
        _ => {
            let mut out = Vec::new();
            let gap = begins < floor || unbilled;
            let mut month = month_of(begins.max(floor)).0;
            while month <= last {
                let end = month_of(month).1;
                let (from, to) = (begins.max(month).max(t.starts_on), t.ends_on.map_or(end, |e| e.min(end)));
                if from <= to {
                    out.push(monthly(t, prices, freezes, blank(from, to, gap), end, prorate));
                }
                month = month + Months::new(1);
            }
            out
        }
    }
}

fn monthly(t: &Terms, prices: &[Price], freezes: &[(NaiveDate, Option<NaiveDate>)], mut o: Owed, month_end: NaiveDate, prorate: bool) -> Owed {
    // Marked frozen with no dates to go by means frozen until somebody says otherwise.
    let always = t.state == "frozen" && freezes.is_empty();
    let frozen = |day: NaiveDate| always || freezes.iter().any(|(a, b)| *a <= day && b.is_none_or(|b| b >= day));
    let days: Vec<NaiveDate> = o.from.iter_days().take_while(|d| *d <= o.to).collect();
    let live: Vec<NaiveDate> = days.iter().copied().filter(|d| !frozen(*d)).collect();
    o.of_days = i64::from(month_end.day());
    o.frozen_days = (days.len() - live.len()) as i64;
    o.days = live.len() as i64;
    for p in prices {
        let covered = live.iter().filter(|d| p.starts_on <= **d && p.ends_on.is_none_or(|e| e >= **d)).count() as i64;
        let applies = days.iter().any(|d| p.starts_on <= *d && p.ends_on.is_none_or(|e| e >= *d));
        if !applies {
            continue;
        }
        let amount_minor = if covered == 0 {
            0
        } else if prorate {
            part(p.amount_minor, covered, o.of_days)
        } else {
            p.amount_minor
        };
        o.parts.push(Part { price_line: p.id, reason: p.reason.clone(), note: p.note.clone(), amount_minor, full_minor: p.amount_minor });
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn d(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn terms(cadence: &str, starts: &str, billed: Option<&str>) -> Terms {
        Terms {
            id: Uuid::nil(),
            account_id: Uuid::nil(),
            plan_id: Uuid::nil(),
            plan: "One Club".into(),
            cadence: cadence.into(),
            currency: "USD".into(),
            state: "active".into(),
            starts_on: d(starts),
            ends_on: None,
            billed_through: billed.map(d),
            harbor_from: None,
            person_id: None,
            person: None,
        }
    }

    fn price(amount: i64, from: &str, to: Option<&str>) -> Price {
        Price {
            membership_id: Uuid::nil(),
            id: Uuid::nil(),
            amount_minor: amount,
            reason: "list_price".into(),
            note: None,
            starts_on: d(from),
            ends_on: to.map(d),
        }
    }

    fn march(t: &Terms, p: &[Price], f: &[(NaiveDate, Option<NaiveDate>)]) -> Vec<(NaiveDate, NaiveDate, i64)> {
        of(t, p, f, d("2030-03-01"), d("2030-03-31"), true, Since::LastBilled).iter().map(|o| (o.from, o.to, o.amount())).collect()
    }

    #[test]
    fn a_whole_month_costs_the_whole_price() {
        let t = terms("monthly", "2029-01-15", Some("2030-02-28"));
        assert_eq!(march(&t, &[price(12_900, "2029-01-15", None)], &[]), [(d("2030-03-01"), d("2030-03-31"), 12_900)]);
        // Billed already, so nothing is left.
        assert_eq!(march(&terms("monthly", "2029-01-15", Some("2030-03-31")), &[price(12_900, "2029-01-15", None)], &[]), []);
    }

    #[test]
    fn part_of_a_month_costs_part_of_the_price() {
        let p = [price(12_900, "2029-01-15", None)];
        assert_eq!(march(&terms("monthly", "2030-03-13", None), &p, &[]), [(d("2030-03-13"), d("2030-03-31"), 7_906)]);
        let mut ends = terms("monthly", "2029-01-15", Some("2030-02-28"));
        ends.ends_on = Some(d("2030-03-10"));
        assert_eq!(march(&ends, &p, &[])[0].2, 4_161);
        let t = terms("monthly", "2029-01-15", Some("2030-02-28"));
        let frozen = of(&t, &p, &[(d("2030-02-20"), Some(d("2030-03-10")))], d("2030-03-01"), d("2030-03-31"), true, Since::LastBilled);
        assert_eq!((frozen[0].amount(), frozen[0].frozen_days, frozen[0].days), (8_739, 10, 21));
        // Frozen with no end owes nothing, and still counts as looked at.
        assert_eq!(march(&t, &p, &[(d("2030-01-01"), None)]), [(d("2030-03-01"), d("2030-03-31"), 0)]);
    }

    #[test]
    fn a_price_that_changes_in_the_month_is_shared_by_days() {
        let t = terms("monthly", "2029-01-15", Some("2030-02-28"));
        let p = [price(3_100, "2029-01-15", Some("2030-03-10")), price(6_200, "2030-03-11", None)];
        assert_eq!(march(&t, &p, &[])[0].2, 1_000 + 4_200);
    }

    #[test]
    fn a_missed_month_is_caught_up_and_older_ones_wait_for_a_person() {
        let p = [price(12_900, "2020-01-01", None)];
        let months = march(&terms("monthly", "2029-01-15", Some("2030-01-31")), &p, &[]);
        assert_eq!(months.iter().map(|m| m.2).collect::<Vec<_>>(), [12_900, 12_900]);
        let old = of(&terms("monthly", "2020-01-01", None), &p, &[], d("2030-03-01"), d("2030-03-31"), true, Since::LastBilled);
        assert_eq!((old.len(), old[0].gap), (2, true));
    }

    #[test]
    fn harbor_never_bills_a_day_before_it_took_over() {
        let p = [price(12_900, "2020-01-01", None)];
        let from = |day: &str, billed| Terms { harbor_from: Some(d(day)), ..terms("monthly", "2029-01-15", billed) };
        let bills = |t: &Terms| {
            of(t, &p, &[], d("2030-03-01"), d("2030-03-31"), true, Since::LastBilled).iter().map(|o| (o.from, o.amount(), o.gap)).collect::<Vec<_>>()
        };
        assert_eq!(bills(&from("2030-03-01", Some("2030-02-28"))), [(d("2030-03-01"), 12_900, false)]);
        // February was billed by nobody, and that is said.
        assert_eq!(bills(&from("2030-03-01", Some("2030-01-31"))), [(d("2030-03-01"), 12_900, true)]);
        // The old system was paid further ahead than the day of the switch.
        assert_eq!(bills(&from("2030-03-01", Some("2030-03-31"))), []);
        assert_eq!(bills(&from("9999-12-31", Some("2030-02-28"))), []);
        let yearly = Terms { harbor_from: Some(d("2030-03-15")), ..terms("yearly", "2027-03-10", Some("2030-03-09")) };
        assert_eq!(bills(&yearly), []);
    }

    #[test]
    fn a_year_is_due_once_a_year() {
        let p = [price(189_000, "2020-01-01", None)];
        assert_eq!(march(&terms("yearly", "2027-03-20", Some("2030-03-19")), &p, &[]), [(d("2030-03-20"), d("2031-03-19"), 189_000)]);
        assert_eq!(march(&terms("yearly", "2027-03-20", Some("2031-03-19")), &p, &[]), []);
        assert_eq!(march(&terms("yearly", "2027-06-20", None), &p, &[]), []);
        assert_eq!(march(&terms("once", "2030-03-02", None), &p, &[])[0].2, 189_000);
        assert_eq!(march(&terms("once", "2030-03-02", Some("2030-03-02")), &p, &[]), []);
    }

    proptest! {
        #[test]
        fn a_month_cut_in_two_never_costs_much_more_or_less(price_minor in 0i64..5_000_000, cut in 1u64..30) {
            let whole = [price(price_minor, "2029-01-01", None)];
            let mut a = terms("monthly", "2029-01-01", Some("2030-02-28"));
            a.ends_on = Some(d("2030-03-01") + Days::new(cut - 1));
            let mut b = terms("monthly", "2029-01-01", None);
            b.starts_on = d("2030-03-01") + Days::new(cut);
            let sum = march(&a, &whole, &[])[0].2 + march(&b, &whole, &[])[0].2;
            prop_assert!((sum - price_minor).abs() <= 1);
        }
    }
}
