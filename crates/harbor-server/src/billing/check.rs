//! Whether a run left anybody out. It counts the days of every membership one by one and does not
//! use what the run worked out, so a mistake there cannot hide itself here.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use chrono::{DateTime, Months, NaiveDate, Utc};
use harbor_core::membership::{Addon, Billed, Cadence, Item, Life, State as Is, due, once, period, unbilled};
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::corrections::{self, Unsettled, first_day};
use super::elsewhere::{self, OtherPayer, Waiting};
use super::fees::{self, BookingFee, Which};
use super::ledger::PAYER;
use super::owed::{self, AT_CLUB, billed_once, once_key};
use super::runs::Tally;
use super::settings;
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::memberships::known;

const NO_LAST_DAY: &str = "no_last_day";

#[derive(Serialize, ToSchema)]
pub struct RunCheck {
    /// Every membership that runs on some day of the month. Each is in exactly one of the three lists.
    pub memberships: i64,
    /// Billed for the whole month: `paid`, `written_off` when nothing is left to pay and a part was given up, `on_its_way`, or `invoiced`
    /// when it is paid later.
    pub billed: Vec<Tally>,
    /// Nothing to bill, for a reason: `frozen`, `endless_freeze` when nothing says until when, `free`, `paid_ahead`,
    /// `billed_before` by another system, `by_hand` when somebody billed the month afterwards, or `let_go` when somebody decided not to.
    pub excused: Vec<Tally>,
    /// The names behind a freeze that nothing ends, also when a fee was billed for it. They are in one of the other lists too.
    pub endless_freezes: Vec<LeftOver>,
    /// Somebody has to look at these.
    pub listed: Vec<LeftOver>,
    /// They cost something else now than when their days were billed. The next run corrects that by itself, by this amount.
    /// They are in one of the lists above too.
    pub corrected_next: Vec<LeftOver>,
    /// Payers with nothing left to bill here, who have credit from a correction. Somebody has to give it back.
    pub credit_left: Vec<LeftOver>,
    /// Something was changed for days that another system billed. Harbor never corrects those.
    pub old_days: Vec<LeftOver>,
    /// Fees for late cancels and no shows that were noted before the preview and are on no bill, and billed ones that are to be given back.
    pub booking_fees: Vec<BookingFee>,
    /// What the ones on no bill come to.
    pub booking_fees_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct LeftOver {
    pub membership_id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub payer: Option<String>,
    pub plan: String,
    /// `not_billed`, `no_last_day` when nobody knows until when another system billed the membership, so no run bills it yet,
    /// `other_system` when nobody confirmed yet that Harbor charges this payer, `no_price` when nothing says what it costs,
    /// `not_paid`, `unknown` when the provider never said what became of a charge, or `paid_too_much`. `fixed_above` when somebody who pays a
    /// fixed amount of a year was billed more than that for it: the row names them, and the amount is what is above it. For billed days that cost something
    /// else now and are not corrected: `credit_unclear` when a person may have given it back already, `payment_open` when the payment for
    /// them is disputed, was taken back or has no answer, `other_club` when the membership has moved, or `cost_changed`. The amount is then
    /// what is still owed, or below zero what is to be given back.
    /// The lists of their own have `endless_freeze`, `corrected_next`, `credit_left` and `old_days`.
    pub reason: String,
    /// The days of the month nobody was billed for.
    pub days: i64,
    /// For `not_paid`, `unknown` and `paid_too_much` what the bill comes to. When several here are on one bill it is with the
    /// first of them, and zero with the others, so the amounts can be added up.
    /// For days that were not billed, what they cost by what is known now, whoever pays it and without tax that is
    /// added. A year that nobody was billed for counts whole.
    pub amount_minor: i64,
    pub note: Option<String>,
    /// Who else pays a part and keeps all of it from being billed. The payer of this row can do nothing about it.
    pub in_the_way: Vec<OtherPayer>,
    /// The credit to explain, for `credit_unclear`.
    pub credit_id: Option<Uuid>,
}

impl RunCheck {
    /// Those without a last billed day are counted by themselves, over all months.
    fn to_look_at(&self) -> impl Iterator<Item = &LeftOver> {
        self.listed.iter().filter(|l| l.reason != NO_LAST_DAY)
    }

    /// How many somebody has to look at.
    pub fn left_over(&self) -> usize {
        self.to_look_at().count() + self.credit_left.len() + self.old_days.len() + self.booking_fees.len()
    }

    /// Who they are: payers, memberships and bookings.
    pub fn left_who(&self) -> Vec<Uuid> {
        let rows = self.to_look_at().chain(&self.credit_left).chain(&self.old_days).flat_map(|l| [l.account_id, l.membership_id]);
        rows.chain(self.booking_fees.iter().map(|f| f.booking_id)).collect::<HashSet<_>>().into_iter().collect()
    }
}

#[derive(FromRow)]
struct About {
    id: Uuid,
    account_id: Uuid,
    person_id: Option<Uuid>,
    payer: Option<String>,
    /// The first day Harbor bills it, after another system did.
    harbor_from: Option<NaiveDate>,
    note: Option<String>,
}

/// Days that were billed, or something owed once, and what became of the money.
#[derive(FromRow)]
struct Stretch {
    membership_id: Uuid,
    /// For something owed once, which has no days of its own.
    once_key: Option<String>,
    addon_id: Option<Uuid>,
    first_day: NaiveDate,
    last_day: NaiveDate,
    billed_by: String,
    /// Harbor may still correct these days.
    settles: bool,
    amount_minor: Option<i64>,
    /// What corrections changed that by.
    corrected_minor: i64,
    /// The fee on joining that was billed with them, or by itself.
    joining_minor: i64,
    /// The invoices it is on: one for each payer.
    invoices: Vec<Uuid>,
}

#[derive(FromRow)]
struct Standing {
    id: Uuid,
    total_minor: i64,
    open_minor: i64,
    /// The payer gets an invoice and pays it later.
    later: bool,
    moving: bool,
    unknown: bool,
    too_much: bool,
    /// At least a part of it was given up, and not paid.
    written_off: bool,
}

/// A bill by hand of the release before, which did not record its days. No run corrects it.
const WITHOUT_DAYS: &str = "s.how = 'billed' AND s.settled_at IS NOT NULL AND s.change_id IS NULL AND NOT EXISTS (SELECT 1 FROM billing.billed_days d
    WHERE d.membership_id = s.membership_id AND d.addon_id IS NOT DISTINCT FROM s.addon_id AND d.first_day = s.first_day)";

pub async fn check(db: &mut PgConnection, run: Uuid) -> Result<RunCheck> {
    let (club, first, last, previewed_at): (Uuid, NaiveDate, NaiveDate, Option<DateTime<Utc>>) =
        sqlx::query_as("SELECT club_id, period_start, period_end, previewed_at FROM billing.run WHERE id = $1")
            .bind(run)
            .fetch_optional(&mut *db)
            .await?
            .ok_or_else(|| Error::not_found("billing run"))?;
    let members = format!(
        "SELECT m.id, m.account_id, a.person_id, {PAYER} AS payer, billing.harbor_from(m.id) AS harbor_from,
           (SELECT i.note FROM billing.run_item i WHERE i.run_id = $4 AND (m.id = ANY(i.memberships) OR m.id = ANY(i.in_part)) AND i.note IS NOT NULL LIMIT 1) AS note
         FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
         WHERE {AT_CLUB} AND m.starts_on <= $3 AND (m.ends_on IS NULL OR m.ends_on >= $2 OR m.id IN (SELECT s.membership_id FROM billing.missed_days s WHERE s.club_id = $1 AND {WITHOUT_DAYS}))
           AND NOT (m.state = 'ended' AND m.ends_on IS NULL) ORDER BY payer, m.id"
    );
    let abouts: Vec<About> = sqlx::query_as(fixed(members)).bind(club).bind(first).bind(last).bind(run).fetch_all(&mut *db).await?;
    let ids: Vec<Uuid> = abouts.iter().map(|a| a.id).collect();
    let mut abouts: HashMap<Uuid, About> = abouts.into_iter().map(|a| (a.id, a)).collect();
    let mut by: HashMap<Uuid, Vec<Stretch>> = HashMap::new();
    let booking_fees = fees::to_do(db, club, Which { until: previewed_at, ..Which::default() }).await?;
    let mut out = RunCheck {
        memberships: 0,
        billed: Vec::new(),
        excused: Vec::new(),
        endless_freezes: Vec::new(),
        listed: Vec::new(),
        corrected_next: Vec::new(),
        credit_left: credit_left(db, club, last).await?,
        old_days: Vec::new(),
        booking_fees_minor: booking_fees.iter().filter(|f| f.reason != "give_back").map(|f| f.amount_minor).sum(),
        booking_fees,
    };
    let the_club = settings::club(db, club).await?;
    let mut bills: HashMap<Uuid, Vec<(Uuid, i64)>> = HashMap::new();
    let (mut billed, mut excused) = (BTreeMap::new(), BTreeMap::new());
    let mut waiting = Waiting::new();
    for some in ids.chunks(500) {
        let found = stretches(db, some).await?;
        let standings = standings(db, found.iter().flat_map(|s| s.invoices.iter().copied()).collect()).await?;
        for s in found {
            by.entry(s.membership_id).or_default().push(s);
        }
        let all = known(db, some).await?;
        let done = billed_once(db, &all).await?;
        let pending = corrections::of(db, &the_club, &all).await?;
        let to_fix: HashSet<Uuid> = pending.fixes.iter().map(|f| f.membership_id).collect();
        let unsettled: HashMap<Uuid, Unsettled> = pending.unsettled.into_iter().map(|u| (u.membership_id, u)).collect();
        let first_days = first_day(db, some).await?;
        let above = above_fixed(db, &all, last).await?;
        let no_last_day: HashSet<Uuid> = owed::nobody_said(db, some).await?.into_iter().collect();
        let changed = changed_since(db, some, first - Months::new(1)).await?;
        let endless: HashSet<Uuid> = sqlx::query_scalar("SELECT membership_id FROM memberships.endless_freeze WHERE membership_id = ANY($1)")
            .bind(some)
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
        for k in all {
            let days: Vec<NaiveDate> =
                first.iter_days().take_while(|d| *d <= last).filter(|d| runs(&k.life, *d) && k.life.term_on(*d).club_id == club).collect();
            let harbor_from = abouts.get(&k.membership_id).and_then(|a| a.harbor_from).unwrap_or(NaiveDate::MIN);
            let fees = once(&k.life, first.max(harbor_from), last).into_iter().filter(|l| l.club_id == club);
            let (paid, open): (Vec<_>, Vec<_>) = fees.partition(|l| matches!(&l.item, Item::Once { change_id, .. } if done.contains(&once_key(*change_id))));
            let sum = |lines: &[harbor_core::membership::Line]| lines.iter().map(|l| l.amount_minor).sum::<i64>();
            let m = Member {
                life: &k.life,
                days: &days,
                billed_through: k.billed_through,
                no_last_day: no_last_day.contains(&k.membership_id),
                harbor_from,
                fees: sum(&paid),
                open_fees: sum(&open),
                by_hand: by.get(&k.membership_id).map_or(0, |known| hand_off(&k.life, known)),
                corrected_next: to_fix.contains(&k.membership_id),
                unsettled: unsettled.get(&k.membership_id),
            };
            let fees: Vec<String> = k.life.charges.iter().filter(|c| c.on >= first && c.on <= last).map(|c| once_key(c.change_id)).collect();
            let mut known = by.remove(&k.membership_id).unwrap_or_default();
            known.retain(|s| s.once_key.as_ref().is_none_or(|o| fees.contains(o)));
            let off = off(&k.life, &known);
            let Some(place) = place(&m, &known, &standings, (first, last), off) else { continue };
            let Some(about) = abouts.remove(&k.membership_id) else { continue };
            let above = above.get(&k.membership_id);
            let place = match above {
                Some(a) if !matches!(place, Place::Listed(..)) => Place::Listed("fixed_above", 0, a.taken - a.fixed),
                _ => place,
            };
            out.memberships += 1;
            let left = |reason: &str, days: i64, amount_minor: i64| LeftOver {
                membership_id: k.membership_id,
                account_id: about.account_id,
                person_id: about.person_id,
                payer: about.payer.clone(),
                plan: k.life.term_on(last).plan.clone(),
                reason: reason.into(),
                days,
                amount_minor,
                note: about.note.clone(),
                in_the_way: Vec::new(),
                credit_id: None,
            };
            if off != 0 && m.corrected_next {
                out.corrected_next.push(left("corrected_next", 0, off));
            }
            // The last day another system billed, and whether something was changed on a day up to it.
            let old = first_days.get(&k.membership_id).and_then(|f| f.pred_opt()).or(k.billed_through);
            if let Some((old, on)) = old.zip(changed.get(&k.membership_id)).filter(|(old, on)| on <= &old) {
                out.old_days.push(left("old_days", (old - *on).num_days() + 1, 0));
            }
            let frozen = days.iter().filter(|d| k.life.freeze_on(**d).is_some()).count() as i64;
            let endless = frozen > 0 && endless.contains(&k.membership_id);
            if endless {
                out.endless_freezes.push(left("endless_freeze", frozen, 0));
            }
            match place {
                Place::Excused("frozen") if endless => tally(&mut excused, "endless_freeze", 0),
                Place::Billed(key, amount) => tally(&mut billed, key, amount),
                Place::Excused(key) => tally(&mut excused, key, 0),
                Place::Listed(reason, days, amount_minor) => {
                    let mut row = left(reason, days, amount_minor);
                    if reason == "not_billed" {
                        waiting.insert(k.membership_id, still_open(&m, &known, club, (first, last)));
                    }
                    if let Some(u) = m.unsettled.filter(|u| u.reason == reason) {
                        (row.note, row.credit_id) = (Some(u.note.clone()), u.credit_id);
                    }
                    if reason == "cost_changed" && m.by_hand != 0 {
                        row.note = Some("These days were billed by hand, so correct the bill by hand.".into());
                    }
                    if let Some(a) = above.filter(|_| reason == "fixed_above") {
                        let amount = |minor| harbor_core::money::format(minor, &the_club.currency);
                        (row.account_id, row.person_id, row.payer) = (a.account_id, a.person_id, a.payer.clone());
                        row.note = Some(format!(
                            "They pay a fixed {} {} for the year and were billed {}. If that is wrong, give them the difference as credit for this membership.",
                            amount(a.fixed),
                            the_club.currency,
                            amount(a.taken)
                        ));
                    }
                    if ["not_paid", "unknown", "paid_too_much"].contains(&reason) {
                        let each = |s: &Standing| (s.id, if reason == "paid_too_much" { s.total_minor } else { s.open_minor });
                        bills.insert(k.membership_id, on_bills(&known, (first, last)).iter().filter_map(|i| standings.get(i)).map(each).collect());
                    }
                    out.listed.push(row);
                }
            }
        }
    }
    let in_the_way = if waiting.is_empty() { HashMap::new() } else { elsewhere::in_the_way(db, club, &waiting).await? };
    for row in &mut out.listed {
        if let Some(them) = in_the_way.get(&row.membership_id) {
            row.note = Some(them.iter().map(OtherPayer::text).collect::<Vec<_>>().join(" "));
            row.in_the_way = them.clone();
        }
    }
    for names in [&mut out.listed, &mut out.endless_freezes, &mut out.corrected_next, &mut out.old_days] {
        names.sort_by(|a, b| (&a.payer, a.membership_id).cmp(&(&b.payer, b.membership_id)));
    }
    let mut shown: HashMap<Uuid, String> = HashMap::new();
    for row in &mut out.listed {
        let on = bills.remove(&row.membership_id).unwrap_or_default();
        if let Some(other) = on.iter().find_map(|b| shown.get(&b.0)) {
            row.note = Some(format!("On the same bill as {other}."));
            row.amount_minor = on.iter().filter(|b| !shown.contains_key(&b.0)).map(|b| b.1).sum();
        }
        let name = format!("{} of {}", row.plan, row.payer.as_deref().unwrap_or("somebody else"));
        for (bill, _) in on {
            shown.entry(bill).or_insert_with(|| name.clone());
        }
    }
    let listed = |all: BTreeMap<&str, (i64, i64)>| all.into_iter().map(|(key, (count, amount_minor))| Tally { key: key.into(), count, amount_minor }).collect();
    // A whole club may wait for its move or for its last billed days, and must not hide whoever was really missed.
    let planned: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.move WHERE club_id = $1 AND state IN ('preparing', 'switched'))")
        .bind(club)
        .fetch_one(&mut *db)
        .await?;
    if !planned {
        for l in out.listed.iter_mut().filter(|l| l.reason == "other_system" && l.note.is_none()) {
            l.note = Some("No move is planned here, so Harbor charges nothing until somebody switches.".into());
        }
    }
    out.listed.sort_by_key(|l| l.reason == NO_LAST_DAY || planned && l.reason == "other_system");
    out.billed = listed(billed);
    out.excused = listed(excused);
    Ok(out)
}

/// Payers at a club with credit from a correction, and no membership that goes on after a day.
async fn credit_left(db: &mut PgConnection, club: Uuid, last: NaiveDate) -> Result<Vec<LeftOver>> {
    #[derive(FromRow)]
    struct Row {
        membership_id: Uuid,
        account_id: Uuid,
        person_id: Option<Uuid>,
        payer: Option<String>,
        plan: String,
        credit: i64,
    }
    let sql = format!(
        "SELECT x.membership_id, a.id AS account_id, a.person_id, {PAYER} AS payer, p.name AS plan, x.credit FROM (
           SELECT DISTINCT ON (c.account_id) c.account_id, d.membership_id,
             (SELECT coalesce(-sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE account_id = c.account_id AND ledger_code = 'credit') AS credit
           FROM billing.correction c JOIN billing.billed_days d ON d.id = c.billed_days_id WHERE c.how = 'credit' AND d.club_id = $1 ORDER BY c.account_id, c.id DESC) x
         JOIN billing.account a ON a.id = x.account_id JOIN memberships.membership m ON m.id = x.membership_id JOIN catalog.plan p ON p.id = m.plan_id
         WHERE x.credit > 0
           AND NOT EXISTS (SELECT 1 FROM memberships.membership o WHERE o.account_id = a.id AND o.state <> 'ended' AND (o.ends_on IS NULL OR o.ends_on > $2))
           AND NOT EXISTS (SELECT 1 FROM billing.split s JOIN billing.account o ON o.id = s.account_id JOIN memberships.membership p ON p.id = s.membership_id
             WHERE (o.id = a.id OR o.person_id = a.person_id OR o.company_id = a.company_id) AND p.club_id = a.club_id AND (s.ends_on IS NULL OR s.ends_on > $2))
           AND NOT EXISTS (SELECT 1 FROM memberships.membership_share s WHERE s.company_id = a.company_id AND (s.ends_on IS NULL OR s.ends_on > $2))
         ORDER BY payer, a.id"
    );
    let rows: Vec<Row> = sqlx::query_as(fixed(sql)).bind(club).bind(last).fetch_all(db).await?;
    let left = |r: Row| LeftOver {
        membership_id: r.membership_id,
        account_id: r.account_id,
        person_id: r.person_id,
        payer: r.payer,
        plan: r.plan,
        reason: "credit_left".into(),
        days: 0,
        amount_minor: r.credit,
        note: None,
        in_the_way: Vec::new(),
        credit_id: None,
    };
    Ok(rows.into_iter().map(left).collect())
}

/// Somebody who was billed more in a year than the fixed amount they pay of it.
#[derive(FromRow)]
struct Above {
    membership_id: Uuid,
    account_id: Uuid,
    person_id: Option<Uuid>,
    payer: Option<String>,
    fixed: i64,
    taken: i64,
}

/// The bills of the year a day is in, less what was given back for them, by hand too. A year has one fixed amount, but months that were
/// billed one by one before they became part of it had one each. No run takes that back, so a person has to see it.
async fn above_fixed(db: &mut PgConnection, all: &[crate::memberships::Known], day: NaiveDate) -> Result<HashMap<Uuid, Above>> {
    let (mut ids, mut from, mut to) = (Vec::new(), Vec::new(), Vec::new());
    for k in all {
        let day = day.max(k.life.starts_on);
        let cadence = k.life.term_on(day).cadence;
        if cadence == Cadence::Yearly {
            let year = period(cadence, k.life.cadence_began(day), 1, day);
            ids.push(k.membership_id);
            from.push(year.0);
            to.push(year.1);
        }
    }
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        "WITH days AS (
           SELECT w.membership_id, w.first_day AS begins, coalesce(o.person_id, o.company_id, o.id) AS payer, s.amount_minor AS fixed, d.id, d.prices_include_tax
           FROM unnest($1::uuid[], $2::date[], $3::date[]) w (membership_id, first_day, last_day)
           JOIN memberships.membership m ON m.id = w.membership_id
           JOIN billing.billed_days d ON d.membership_id = m.id AND d.addon_id IS NULL AND d.billed_by = 'harbor' AND d.first_day BETWEEN w.first_day AND w.last_day
           JOIN billing.split s ON s.membership_id = m.id AND s.amount_minor IS NOT NULL AND d.first_day BETWEEN s.starts_on AND coalesce(s.ends_on, 'infinity')
           JOIN billing.account o ON o.id = s.account_id JOIN billing.account own ON own.id = m.account_id
           WHERE coalesce(o.person_id, o.company_id, o.id) <> coalesce(own.person_id, own.company_id, own.id) OR EXISTS (SELECT 1 FROM billing.split r WHERE r.membership_id = m.id AND r.rest AND d.first_day BETWEEN r.starts_on AND coalesce(r.ends_on, 'infinity'))
         ), parts AS (
           SELECT y.membership_id, y.payer, a.id AS account_id, y.begins, y.fixed, l.invoice_id, l.net_minor + CASE WHEN y.prices_include_tax THEN l.tax_minor ELSE 0 END AS minor
           FROM days y JOIN billing.invoice_line l ON l.billed_days_id = y.id AND coalesce(l.once_key, '') NOT LIKE 'once:%' JOIN billing.invoice i ON i.id = l.invoice_id
             JOIN billing.account a ON a.id = i.account_id AND coalesce(a.person_id, a.company_id, a.id) = y.payer
           UNION ALL
           SELECT y.membership_id, y.payer, a.id, y.begins, y.fixed, NULL, c.net_minor + CASE WHEN y.prices_include_tax THEN c.tax_minor ELSE 0 END
           FROM days y JOIN billing.correction c ON c.billed_days_id = y.id AND c.given_id IS NULL
             JOIN billing.account a ON a.id = c.account_id AND coalesce(a.person_id, a.company_id, a.id) = y.payer
         ), sums AS (
           SELECT membership_id, max(account_id::text)::uuid AS account_id, array_agg(DISTINCT account_id) AS accounts, begins, max(fixed) AS fixed, sum(minor) AS minor, array_agg(DISTINCT invoice_id) AS invoices
           FROM parts GROUP BY membership_id, payer, begins
         ), left_of AS (
           SELECT s.membership_id, s.account_id, s.fixed, (s.minor
             - coalesce((SELECT sum(l.net_minor + CASE WHEN n.prices_include_tax THEN l.tax_minor ELSE 0 END) FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id
                 LEFT JOIN billing.club_settings n ON n.club_id = i.club_id WHERE i.credits_id = ANY(s.invoices) AND l.membership_id = s.membership_id AND coalesce(l.once_key, '') NOT LIKE 'once:%'), 0)
             + coalesce((SELECT sum(e.amount_minor) FROM billing.credit_about b JOIN billing.ledger_txn t ON t.source_id = b.credit_id AND t.kind = 'credit_given'
                 JOIN billing.ledger_entry e ON e.txn_id = t.id AND e.ledger_code = 'credit' AND e.account_id = ANY(s.accounts) WHERE b.membership_id = s.membership_id AND e.entry_date >= s.begins), 0))::bigint AS taken
           FROM sums s
         )
         SELECT DISTINCT ON (x.membership_id) x.membership_id, x.account_id, a.person_id, {PAYER} AS payer, x.fixed, x.taken
         FROM left_of x JOIN billing.account a ON a.id = x.account_id WHERE x.taken > x.fixed ORDER BY x.membership_id, x.taken - x.fixed DESC, x.account_id"
    );
    let rows: Vec<Above> = sqlx::query_as(fixed(sql)).bind(ids).bind(from).bind(to).fetch_all(db).await?;
    Ok(rows.into_iter().map(|a| (a.membership_id, a)).collect())
}

/// The first day from a day on for which somebody changed what a membership costs.
async fn changed_since(db: &mut PgConnection, memberships: &[Uuid], from: NaiveDate) -> Result<HashMap<Uuid, NaiveDate>> {
    let rows: Vec<(Uuid, NaiveDate)> = sqlx::query_as(
        "SELECT membership_id, min(effective_on) FROM memberships.membership_change WHERE membership_id = ANY($1) AND effective_on >= $2 AND state <> 'undone'
           AND details ->> 'what' IN ('freeze', 'unfreeze', 'cancel', 'buy_out', 'cool_off', 'change_plan', 'free_days', 'price', 'change_payer', 'start_share', 'end_share') GROUP BY 1",
    )
    .bind(memberships)
    .bind(from)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().collect())
}

async fn stretches(db: &mut PgConnection, memberships: &[Uuid]) -> Result<Vec<Stretch>> {
    let sql = format!(
        "SELECT d.membership_id, NULL::text AS once_key, d.addon_id, d.first_day, d.last_day, d.billed_by, EXISTS (SELECT 1 FROM billing.days_to_settle t WHERE t.id = d.id) AS settles, d.amount_minor,
           (SELECT coalesce(sum(c.net_minor + CASE WHEN d.prices_include_tax THEN c.tax_minor ELSE 0 END), 0)::bigint FROM billing.correction c WHERE c.billed_days_id = d.id) AS corrected_minor,
           (SELECT coalesce(sum(l.net_minor + CASE WHEN d.prices_include_tax THEN l.tax_minor ELSE 0 END), 0)::bigint FROM billing.invoice_line l WHERE l.billed_days_id = d.id AND l.once_key LIKE 'once:%') AS joining_minor,
           ARRAY(SELECT DISTINCT l.invoice_id FROM billing.invoice_line l WHERE l.billed_days_id = d.id) AS invoices
         FROM billing.billed_days d WHERE d.membership_id = ANY($1)
         UNION ALL
         SELECT l.membership_id, l.once_key, NULL, i.issued_on, i.issued_on, 'harbor', false, NULL, 0,
           CASE WHEN l.billed_days_id IS NULL AND l.once_key = 'once:' || l.membership_id THEN l.net_minor ELSE 0 END, ARRAY[i.id]
         FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE l.membership_id = ANY($1) AND l.once_key LIKE 'once:%'
         UNION ALL
         SELECT s.membership_id, NULL, s.addon_id, s.first_day, s.last_day, CASE s.how WHEN 'billed' THEN 'by_hand' ELSE 'let_go' END, false,
           CASE WHEN {WITHOUT_DAYS} THEN (SELECT sum(l.net_minor + CASE WHEN c.prices_include_tax THEN l.tax_minor ELSE 0 END)::bigint FROM billing.invoice_line l WHERE l.membership_id = s.membership_id AND starts_with(l.once_key, 'missed:' || s.id || ':')) END,
           0, 0, '{{}}'::uuid[]
         FROM billing.missed_days s LEFT JOIN billing.club_settings c ON c.club_id = s.club_id WHERE s.membership_id = ANY($1) AND s.settled_at IS NOT NULL AND s.change_id IS NULL
         ORDER BY 1, 4"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(memberships).fetch_all(db).await?)
}

async fn standings(db: &mut PgConnection, invoices: Vec<Uuid>) -> Result<HashMap<Uuid, Standing>> {
    let rows: Vec<Standing> = sqlx::query_as(
        "SELECT s.id, s.total_minor, s.open_minor, a.collect = 'invoice' AS later,
           EXISTS (SELECT 1 FROM billing.payment p WHERE p.invoice_id = s.id AND p.state IN ('sent', 'pending')) AS moving,
           EXISTS (SELECT 1 FROM billing.payment p WHERE p.invoice_id = s.id AND p.state = 'unknown') AS unknown,
           (SELECT coalesce(sum(p.taken_minor), 0) FROM billing.payment p WHERE p.invoice_id = s.id AND p.cause = 'run' AND p.state = 'paid') > s.total_minor AS too_much,
           (SELECT i.written_off_minor > 0 FROM billing.invoice i WHERE i.id = s.id) AS written_off
         FROM billing.invoice_standing s JOIN billing.account a ON a.id = s.account_id WHERE s.id = ANY($1)",
    )
    .bind(invoices)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|s| (s.id, s)).collect())
}

fn tally<'a>(all: &mut BTreeMap<&'a str, (i64, i64)>, key: &'a str, amount: i64) {
    let t = all.entry(key).or_default();
    t.0 += 1;
    t.1 += amount;
}

#[derive(Debug, PartialEq)]
enum Place {
    Billed(&'static str, i64),
    Excused(&'static str),
    Listed(&'static str, i64, i64),
}

struct Member<'a> {
    life: &'a Life,
    /// The days of the month it runs at this club.
    days: &'a [NaiveDate],
    billed_through: Option<NaiveDate>,
    /// Nobody knows until when another system billed it, so no run bills its own days.
    no_last_day: bool,
    /// Extras and what is owed once were the other system's before this day.
    harbor_from: NaiveDate,
    /// What was billed of what is owed once this month, and what was not.
    fees: i64,
    open_fees: i64,
    /// How much more days cost now that are on a bill by hand which recorded none. Nothing corrects those by itself.
    by_hand: i64,
    /// The next run corrects it by itself, or a person has to decide first.
    corrected_next: bool,
    unsettled: Option<&'a Unsettled>,
}

fn runs(life: &Life, day: NaiveDate) -> bool {
    life.void_from.is_none() && matches!(life.state_on(day), Is::Active | Is::Frozen)
}

/// What the days of a stretch cost by what is known now.
fn cost(life: &Life, s: &Stretch) -> i64 {
    let ours = |item: &Item| match item {
        Item::Addon { id, .. } => s.addon_id == Some(*id),
        _ => s.addon_id.is_none(),
    };
    due(life, s.first_day, s.last_day, 1).iter().filter(|l| ours(&l.item)).map(|l| l.amount_minor + l.company_minor).sum()
}

/// How much more the days that Harbor billed and may still correct cost now than what they were billed and corrected to.
fn off(life: &Life, known: &[Stretch]) -> i64 {
    let ours = known.iter().filter(|s| s.settles);
    let days: i64 = ours.map(|s| cost(life, s) - s.amount_minor.unwrap_or(0) - s.corrected_minor).sum();
    // A purchase that was taken back owes no fee either.
    days - if life.void_from.is_some() { known.iter().map(|s| s.joining_minor).sum() } else { 0 }
}

/// The same for a bill by hand from before such bills recorded their days.
fn hand_off(life: &Life, known: &[Stretch]) -> i64 {
    // What is paid once has no days that could change.
    let once = |s: &Stretch| match s.addon_id {
        Some(id) => life.addons.iter().any(|a| a.id == id && a.cadence == Cadence::Once),
        None => life.term_on(s.first_day).cadence == Cadence::Once,
    };
    known.iter().filter(|s| s.billed_by == "by_hand" && !once(s)).filter_map(|s| Some(cost(life, s) - s.amount_minor?)).sum()
}

/// The bills Harbor made for what falls in the month.
fn on_bills(known: &[Stretch], (first, last): (NaiveDate, NaiveDate)) -> BTreeSet<Uuid> {
    let here = known.iter().filter(|s| s.billed_by == "harbor" && (s.once_key.is_some() || (s.first_day <= last && s.last_day >= first)));
    here.flat_map(|s| s.invoices.iter().copied()).collect()
}

/// Which days of a membership are on record as billed.
struct Covered<'a> {
    m: &'a Member<'a>,
    known: &'a [Stretch],
    /// The first day on record.
    begins: Option<NaiveDate>,
    /// Looks at extras alone.
    extras_only: bool,
}

impl<'a> Covered<'a> {
    fn new(m: &'a Member<'a>, known: &'a [Stretch]) -> Self {
        Self { m, known, begins: known.iter().filter(|s| s.once_key.is_none() && s.addon_id.is_none()).map(|s| s.first_day).min(), extras_only: false }
    }

    fn on_record(&self, addon: Option<Uuid>, day: NaiveDate) -> bool {
        self.known.iter().any(|s| s.once_key.is_none() && s.addon_id == addon && s.first_day <= day && day <= s.last_day)
    }

    fn plan(&self, day: NaiveDate) -> bool {
        let m = self.m;
        // What is paid once is paid on its first day.
        let once = m.life.term_on(day).cadence == Cadence::Once;
        let day = if once { m.life.cadence_began(day) } else { day };
        // Days before the first stretch on record are covered only as far as the membership is said to be paid.
        let ahead = m.billed_through.is_some_and(|b| day <= b) && self.begins.is_none_or(|b| day < b);
        self.extras_only || (once && day < m.harbor_from) || self.on_record(None, day) || ahead
    }

    /// Extras that run on a day and are not on record for it.
    fn extras(&self, day: NaiveDate) -> Vec<&'a Addon> {
        let m = self.m;
        if day < m.harbor_from {
            return Vec::new();
        }
        let frozen = m.life.freeze_on(day).is_some();
        let owed = m.life.addons_on(day).filter(|a| a.while_frozen || !frozen);
        owed.filter(|a| {
            let paid_on = if a.cadence == Cadence::Once { a.from.max(m.life.starts_on) } else { day };
            paid_on >= m.harbor_from && !self.on_record(Some(a.id), paid_on)
        })
        .collect()
    }

    /// What the days of the month that are not on record cost. A year is owed whole, from the first day of it that is not.
    fn open_minor(&self) -> i64 {
        let life = self.m.life;
        // A day before Harbor began is counted only while Harbor has not begun at all.
        let ours = |day: NaiveDate| day >= self.m.harbor_from || self.m.days.iter().all(|d| *d < self.m.harbor_from);
        let year = |began: NaiveDate, day: NaiveDate| {
            let (from, to) = period(Cadence::Yearly, began, 1, day);
            from.iter_days().take_while(|d| *d <= to).filter(|d| ours(*d)).collect::<Vec<_>>()
        };
        let mut plan: BTreeSet<NaiveDate> = BTreeSet::new();
        let mut extras: HashMap<Uuid, BTreeSet<NaiveDate>> = HashMap::new();
        for day in self.m.days {
            if !self.plan(*day) && !plan.contains(day) {
                let began = life.cadence_began(*day);
                match life.term_on(*day).cadence {
                    Cadence::Once => plan.extend([began]),
                    Cadence::Monthly => plan.extend([*day]),
                    Cadence::Yearly => {
                        let club = life.term_on(*day).club_id;
                        let same =
                            |d: &NaiveDate| life.cadence_began(*d) == began && life.term_on(*d).cadence == Cadence::Yearly && life.term_on(*d).club_id == club;
                        plan.extend(year(began, *day).into_iter().filter(|d| same(d) && !self.plan(*d)));
                    }
                }
            }
            for a in self.extras(*day) {
                let days = extras.entry(a.id).or_default();
                match a.cadence {
                    Cadence::Once => days.extend([a.from]),
                    Cadence::Monthly => days.extend([*day]),
                    Cadence::Yearly if days.contains(day) => {}
                    Cadence::Yearly => days.extend(year(a.from, *day).into_iter().filter(|d| !self.on_record(Some(a.id), *d))),
                }
            }
        }
        let cost = |days: &BTreeSet<NaiveDate>, addon: Option<Uuid>| -> i64 {
            let ours = |item: &Item| match item {
                Item::Addon { id, .. } => addon == Some(*id),
                _ => addon.is_none(),
            };
            let lines = stretches_of(days).into_iter().flat_map(|(from, to)| due(life, from, to, 1));
            lines.filter(|l| ours(&l.item)).map(|l| l.amount_minor + l.company_minor).sum()
        };
        cost(&plan, None) + extras.iter().map(|(id, days)| cost(days, Some(*id))).sum::<i64>()
    }
}

/// Days that follow one another, as the first and last of each row of them.
fn stretches_of(days: &BTreeSet<NaiveDate>) -> Vec<(NaiveDate, NaiveDate)> {
    let mut out: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    for day in days {
        match out.last_mut().filter(|s| s.1.succ_opt() == Some(*day)) {
            Some(s) => s.1 = *day,
            None => out.push((*day, *day)),
        }
    }
    out
}

/// The bills a membership still waits for, up to the end of the month. A run looks one month back.
fn still_open(m: &Member, known: &[Stretch], club: Uuid, (first, last): (NaiveDate, NaiveDate)) -> Vec<(NaiveDate, NaiveDate)> {
    let on_record = known.iter().filter(|s| s.once_key.is_none()).map(|s| Billed { addon_id: s.addon_id, from: s.first_day, to: s.last_day });
    let paid = m.billed_through.map(|to| Billed { addon_id: None, from: NaiveDate::MIN, to });
    let mut closed: Vec<Billed> = on_record.chain(paid).collect();
    if let Some(to) = m.harbor_from.pred_opt() {
        closed.extend(std::iter::once(None).chain(m.life.addons.iter().map(|a| Some(a.id))).map(|addon_id| Billed { addon_id, from: NaiveDate::MIN, to }));
    }
    let open = unbilled(m.life, first - Months::new(1), last, 1, &closed);
    open.iter().filter(|p| m.life.term_on(p.from).club_id == club).map(|p| (p.from, p.to)).collect()
}

/// `off` is how much more the billed days cost now. None when there is nothing to say: it ran on no day here and was billed for none.
fn place(m: &Member, known: &[Stretch], standings: &HashMap<Uuid, Standing>, (first, last): (NaiveDate, NaiveDate), off: i64) -> Option<Place> {
    // What an extra costs is billed while the days of the membership wait.
    let covered = Covered { extras_only: m.no_last_day, ..Covered::new(m, known) };
    let missing = m.days.iter().filter(|d| !covered.plan(**d) || !covered.extras(**d).is_empty()).count() as i64;
    if missing > 0 || m.open_fees > 0 {
        return Some(Place::Listed(if m.harbor_from > last { "other_system" } else { "not_billed" }, missing, m.open_fees + covered.open_minor()));
    }
    // No price is not the same as a price of nothing.
    let unpriced = m.days.iter().filter(|d| m.life.freeze_on(**d).is_none() && m.life.base_on(**d).is_none()).count() as i64;
    if unpriced > 0 {
        return Some(Place::Listed("no_price", unpriced, 0));
    }
    let here: Vec<&Stretch> = known.iter().filter(|s| s.once_key.is_some() || (s.first_day <= last && s.last_day >= first)).collect();
    let ours = || here.iter().filter(|s| s.billed_by == "harbor");
    let settled = off == 0 || m.corrected_next;
    if m.days.is_empty() && m.fees == 0 && m.by_hand == 0 && settled && ours().all(|s| s.amount_minor.unwrap_or(0) == 0) {
        return None;
    }
    let owed = m.fees + ours().filter_map(|s| s.amount_minor).sum::<i64>();
    if ours().any(|s| s.amount_minor.unwrap_or(0) > 0 && s.invoices.is_empty()) {
        return Some(Place::Listed("not_billed", 0, owed));
    }
    let bills: Vec<&Standing> = on_bills(known, (first, last)).iter().filter_map(|i| standings.get(i)).collect();
    let open: i64 = bills.iter().map(|b| b.open_minor).sum();
    if bills.iter().any(|b| b.too_much) {
        return Some(Place::Listed("paid_too_much", 0, bills.iter().map(|b| b.total_minor).sum()));
    }
    if bills.iter().any(|b| b.unknown) {
        return Some(Place::Listed("unknown", 0, open));
    }
    if let Some(u) = m.unsettled {
        return Some(Place::Listed(u.reason, 0, u.amount_minor));
    }
    if m.by_hand != 0 {
        return Some(Place::Listed("cost_changed", 0, m.by_hand));
    }
    if off != 0 && !m.corrected_next {
        return Some(Place::Listed("cost_changed", 0, off));
    }
    let unsaid = Covered::new(m, known);
    let wait = if m.no_last_day { m.days.iter().filter(|d| !unsaid.plan(**d)).count() as i64 } else { 0 };
    let unpaid = bills.iter().any(|b| b.open_minor != 0 && !b.later && !b.moving);
    if wait > 0 && !unpaid {
        return Some(Place::Listed(NO_LAST_DAY, wait, unsaid.open_minor()));
    }
    // A bill by hand charges nobody, so whoever got one is not among those a run could not charge.
    let by_hand = |s: &Stretch| here.iter().any(|h| h.billed_by == "by_hand" && (h.addon_id, h.first_day) == (s.addon_id, s.first_day));
    if owed > 0 && m.fees == 0 && ours().filter(|s| s.amount_minor.unwrap_or(0) != 0).all(|s| by_hand(s)) {
        return Some(Place::Excused("by_hand"));
    }
    if owed > 0 {
        return Some(match (open, bills.iter().all(|b| b.later || b.open_minor == 0), bills.iter().all(|b| b.moving || b.later || b.open_minor == 0)) {
            (0, _, _) if bills.iter().any(|b| b.written_off) => Place::Billed("written_off", owed),
            (0, _, _) => Place::Billed("paid", owed),
            (_, true, _) => Place::Billed("invoiced", owed),
            (_, _, true) => Place::Billed("on_its_way", owed),
            _ => Place::Listed("not_paid", 0, open),
        });
    }
    let settled = |how: &str| here.iter().any(|s| s.billed_by == how);
    Some(Place::Excused(if settled("by_hand") {
        "by_hand"
    } else if settled("let_go") {
        "let_go"
    } else if here.iter().any(|s| s.billed_by != "harbor") {
        "billed_before"
    } else if here.is_empty() {
        "paid_ahead"
    } else if m.days.iter().any(|d| m.life.freeze_on(*d).is_some()) {
        "frozen"
    } else {
        "free"
    }))
}

/// Hold a run against every membership of the month: each was billed, had a reason not to be, or is listed.
#[utoipa::path(get, path = "/v1/billing/runs/{id}/check", operation_id = "checkBillingRun", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = RunCheck), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<RunCheck>> {
    caller.need_any(&["billing.read"])?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM billing.run WHERE id = $1").bind(id).fetch_optional(&app.pool).await?;
    caller.need_of("billing.read", club.ok_or_else(|| Error::not_found("billing run"))?, "billing run")?;
    Ok(Json(check(&mut *app.pool.acquire().await?, id).await?))
}
