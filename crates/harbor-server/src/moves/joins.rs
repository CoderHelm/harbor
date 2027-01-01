//! What a move needs to know from billing, payments and the timetable, in one place.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use harbor_core::moving::Facts;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::turn::Turn;
use crate::billing::invoices::Line;
use crate::billing::owed::{self, Owed, Since};
use crate::billing::runs::{Before, NewPayers};
use crate::billing::settings::Club;
use crate::billing::{accounts, runs, settings};
use crate::error::Result;

/// What Harbor would bill one payer for a month, and what may explain another amount.
pub struct Expected {
    /// The person, or the company.
    pub payer: Uuid,
    pub person: Option<Uuid>,
    pub name: String,
    pub minor: i64,
    pub facts: Facts,
}

#[derive(FromRow)]
struct Held {
    payer: Uuid,
    person: Option<Uuid>,
    name: String,
    /// Somebody else pays a part of it too.
    shared: bool,
    state: String,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    cadence: String,
    plan: String,
    owed: i64,
    frozen_from: Option<NaiveDate>,
    frozen_to: Option<NaiveDate>,
}

/// What one payer pays of one membership.
pub struct PartOf {
    pub membership: Uuid,
    pub account: Uuid,
    pub payer: Uuid,
    pub person: Option<Uuid>,
    pub name: String,
    pub minor: i64,
    pub lines: Vec<Line>,
}

/// Who pays which part of what is owed, by the rules of a billing run. The parts come to the whole.
pub(crate) async fn parts(db: &mut PgConnection, club: Uuid, owed: &[Owed], before: Before<'_>) -> Result<Vec<PartOf>> {
    let club = settings::as_it_is(db, club).await?;
    parts_by(db, &club, owed, NewPayers::Named, before).await
}

/// The same, and a company that has no account yet gets one.
pub async fn parts_for_good(tx: &mut PgConnection, club: Uuid, owed: &[Owed]) -> Result<Vec<PartOf>> {
    let club = settings::club(tx, club).await?;
    parts_by(tx, &club, owed, NewPayers::Made, Before::Bills(&[])).await
}

async fn parts_by(db: &mut PgConnection, club: &Club, owed: &[Owed], new: NewPayers, before: Before<'_>) -> Result<Vec<PartOf>> {
    let mut held: BTreeMap<(Uuid, Uuid), Vec<Line>> = BTreeMap::new();
    for (account, line) in runs::parts(db, club, owed, new, before).await? {
        if let Some(membership) = line.membership_id {
            held.entry((membership, account)).or_default().push(line);
        }
    }
    let accounts: Vec<Uuid> = held.keys().map(|k| k.1).collect();
    let known: Vec<(Uuid, Uuid, Option<Uuid>, String)> = sqlx::query_as(
        "SELECT a.id, coalesce(p.id, co.id, a.id), p.id, coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name') FROM billing.account a
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id WHERE a.id = ANY($1)",
    )
    .bind(&accounts)
    .fetch_all(&mut *db)
    .await?;
    let mut known: HashMap<Uuid, (Uuid, Option<Uuid>, String)> = known.into_iter().map(|(id, payer, person, name)| (id, (payer, person, name))).collect();
    if accounts.iter().any(|a| !known.contains_key(a)) {
        known.extend(accounts::to_come(db, club.id).await?.into_iter().map(|(id, c)| (id, (c.company, None, c.name))));
        known.extend(accounts::people_to_come(db, club.id).await?.into_iter().map(|(id, (person, name))| (id, (person, Some(person), name))));
    }
    Ok(held
        .into_iter()
        .filter_map(|((membership, account), lines)| {
            let (payer, person, name) = known.get(&account).cloned()?;
            let minor = lines.iter().map(|l| l.amount_minor).sum();
            Some(PartOf { membership, account, payer, person, name, minor, lines })
        })
        .collect())
}

/// The month as Harbor would bill it, by the same rules as a billing run. Bills nobody.
pub async fn month(db: &mut PgConnection, club: Uuid, month: NaiveDate) -> Result<HashMap<Uuid, Expected>> {
    let end = month + Months::new(1);
    let held: Vec<Held> = sqlx::query_as(
        "SELECT w.payer, w.person_id AS person, w.name, count(*) OVER (PARTITION BY m.id) > 1 AS shared, m.state, m.starts_on, m.ends_on, c.billing_cadence AS cadence, c.name AS plan,
           coalesce((SELECT sum(e.amount_minor) FROM billing.ledger_entry e WHERE e.account_id = w.account_id AND e.ledger_code = 'receivable'), 0)::bigint AS owed,
           f.starts_on AS frozen_from, f.ends_on AS frozen_to
         FROM platform.who_pays($1) w JOIN memberships.membership m ON m.id = w.membership_id JOIN catalog.plan c ON c.id = m.plan_id
         LEFT JOIN LATERAL (SELECT starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = m.id AND starts_on < $3 AND (ends_on IS NULL OR ends_on >= $2) ORDER BY starts_on LIMIT 1) f ON true
         WHERE (w.starts_on IS NULL OR w.starts_on < $3) AND (w.ends_on IS NULL OR w.ends_on >= $2)",
    )
    .bind(club)
    .bind(month)
    .bind(end)
    .fetch_all(&mut *db)
    .await?;
    let mut out: HashMap<Uuid, Expected> = HashMap::new();
    let mut plans: HashMap<Uuid, Vec<String>> = HashMap::new();
    let mut sharing: HashSet<Uuid> = HashSet::new();
    for h in held {
        let e = out.entry(h.payer).or_insert_with(|| Expected {
            payer: h.payer,
            person: h.person,
            name: h.name.clone(),
            minor: 0,
            facts: Facts { owed_minor: h.owed, ..Facts::default() },
        });
        let f = &mut e.facts;
        let over = h.starts_on >= end || h.ends_on.is_some_and(|d| d < month) || h.cadence == "once";
        if over {
            f.ended |= h.ends_on.is_some_and(|d| d < month);
            continue;
        }
        let whole_freeze = h.state == "frozen" && h.frozen_from.is_none()
            || h.frozen_from.is_some_and(|d| d <= month) && h.frozen_to.is_none_or(|d| d + chrono::Days::new(1) >= end);
        if whole_freeze {
            f.frozen = true;
            continue;
        }
        if h.shared {
            sharing.insert(h.payer);
        }
        plans.entry(h.payer).or_default().push(h.plan);
        if h.cadence == "yearly" {
            f.yearly = true;
            if h.starts_on.month() != month.month() {
                continue;
            }
        }
        let inside = |d: NaiveDate| (d > month && d < end).then_some(d);
        f.part_of_month =
            f.part_of_month.or(inside(h.starts_on)).or(h.ends_on.and_then(inside)).or(h.frozen_from.and_then(inside)).or(h.frozen_to.and_then(inside));
    }
    let owed = owed::owed(db, club, month, Since::Never, None).await?;
    for p in parts(db, club, &owed, Before::Nothing).await? {
        let new = || Expected { payer: p.payer, person: p.person, name: p.name.clone(), minor: 0, facts: Facts::default() };
        out.entry(p.payer).or_insert_with(new).minor += p.minor;
    }
    // A reason for a plan holds for everyone on it, and says nothing about how a bill is shared.
    for (payer, mut plans) in plans.into_iter().filter(|(p, _)| !sharing.contains(p)) {
        plans.dedup();
        if let ([one], Some(e)) = (plans.as_slice(), out.get_mut(&payer)) {
            e.facts.plan = Some(one.clone());
        }
    }
    Ok(out)
}

/// Members who are frozen now with no last day. Nobody bills them for the plan until somebody ends the freeze.
pub async fn endless_freezes(db: &mut PgConnection, club: Uuid) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT p.first_name || ' ' || p.last_name FROM people.person p WHERE p.id IN (SELECT person_id FROM memberships.endless_freeze WHERE club_id = $1)
         ORDER BY lower(p.last_name), lower(p.first_name), p.id",
    )
    .bind(club)
    .fetch_all(db)
    .await?)
}

/// How many bills Harbor made for a club since a moment.
pub async fn first_bills(db: &mut PgConnection, club: Uuid, since: DateTime<Utc>) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT count(*) FROM billing.invoice WHERE club_id = $1 AND created_at >= $2").bind(club).bind(since).fetch_one(db).await?)
}

/// What these memberships owe that has fallen due and nobody has billed.
pub async fn owed_now(db: &mut PgConnection, club: Uuid, memberships: &[Uuid]) -> Result<Vec<Owed>> {
    let club = settings::as_it_is(db, club).await?;
    let today = club.today;
    let owed = owed::owed(db, club.id, today, Since::AnySystem, Some(memberships)).await?;
    Ok(owed.into_iter().filter(|o| o.from <= today).collect())
}

/// Days still to come that the previous system billed already, up to the day given for each membership.
pub async fn owed_ahead(db: &mut PgConnection, club: Uuid, through: &HashMap<Uuid, NaiveDate>) -> Result<Vec<Owed>> {
    let today = settings::as_it_is(db, club).await?.today;
    let mut month = owed::month_of(today).0;
    let mut out = Vec::new();
    // Longer than a year ahead is a mistake in the file, and its first year is enough to ask about it.
    for _ in 0..14 {
        let ids: Vec<Uuid> = through.iter().filter(|t| *t.1 >= month && *t.1 > today).map(|t| *t.0).collect();
        if ids.is_empty() {
            break;
        }
        let owed = owed::owed(db, club, month, Since::AnySystem, Some(&ids)).await?;
        let ahead = |o: &Owed| o.what == owed::For::Plan && o.from > today && o.from >= month && through.get(&o.membership_id).is_some_and(|t| o.from <= *t);
        out.extend(owed.into_iter().filter(ahead));
        month = month + Months::new(1);
    }
    Ok(out)
}

/// Somebody of a switch who pays for a membership that stays in Harbor, and whose it is.
pub async fn pays_for_who_stays(db: &mut PgConnection, club: Uuid, turn: Uuid) -> Result<Option<(String, String)>> {
    Ok(sqlx::query_as(
        "WITH these AS (SELECT person_id FROM platform.person_here WHERE turn_id = $2)
         SELECT w.name, p.first_name || ' ' || p.last_name FROM platform.who_pays($1) w JOIN memberships.membership m ON m.id = w.membership_id JOIN billing.account o ON o.id = m.account_id
         JOIN people.person p ON p.id = o.person_id
         WHERE m.state <> 'ended' AND (w.ends_on IS NULL OR w.ends_on >= platform.today($1)) AND w.person_id IN (SELECT person_id FROM these) AND p.id NOT IN (SELECT person_id FROM these)
           AND platform.runner($1, 'payments', p.id) = 'here' ORDER BY 1, 2 LIMIT 1",
    )
    .bind(club)
    .bind(turn)
    .fetch_optional(db)
    .await?)
}

/// A paid membership from the previous system that has no last billed day. What was billed for it nobody has said.
#[derive(FromRow)]
pub struct Unsaid {
    pub membership_id: Uuid,
    /// The person or the company that pays.
    pub payer: Option<Uuid>,
    pub name: String,
    pub plan: String,
    /// The period it is in.
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub amount_minor: i64,
    pub currency: String,
}

/// These memberships as far as nobody has said how far they are billed, whatever they cost just now. Without a list, all of the club.
pub async fn unsaid(db: &mut PgConnection, club: Uuid, memberships: Option<&[Uuid]>) -> Result<Vec<Unsaid>> {
    Ok(sqlx::query_as(
        "SELECT m.id AS membership_id, coalesce(h.id, co.id) AS payer, coalesce(h.first_name || ' ' || h.last_name, co.name, 'A payer without a name') AS name, p.name AS plan, b.day AS \"from\", (b.day + CASE p.billing_cadence WHEN 'yearly' THEN interval '1 year' ELSE interval '1 month' END)::date - 1 AS \"to\",
           l.amount_minor, l.currency::text AS currency
         FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id CROSS JOIN LATERAL (SELECT billing.today($1) AS today) t
           LEFT JOIN billing.account a ON a.id = m.account_id LEFT JOIN people.person h ON h.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id
           CROSS JOIN LATERAL (SELECT CASE p.billing_cadence WHEN 'yearly' THEN (m.starts_on + date_part('year', age(t.today, m.starts_on)) * interval '1 year')::date
             ELSE greatest(m.starts_on, date_trunc('month', t.today)::date) END AS day) b
           JOIN LATERAL (SELECT sum(x.amount_minor)::bigint AS amount_minor, min(x.currency) AS currency FROM memberships.membership_price_line x
             WHERE x.membership_id = m.id AND (x.ends_on IS NULL OR x.ends_on >= t.today)) l ON l.amount_minor > 0
         WHERE m.club_id = $1 AND ($2::uuid[] IS NULL OR m.id = ANY($2)) AND p.billing_cadence <> 'once' AND m.billed_through IS NULL AND m.state <> 'ended' AND m.starts_on < t.today AND (m.ends_on IS NULL OR m.ends_on >= t.today)
           AND NOT EXISTS (SELECT 1 FROM billing.billed_days d WHERE d.membership_id = m.id AND d.addon_id IS NULL)
           AND EXISTS (SELECT 1 FROM platform.import_record r WHERE r.file = 'memberships' AND r.source <> 'harbor' AND r.target_id = m.id)
         ORDER BY lower(coalesce(h.last_name, co.name)), lower(h.first_name), m.id",
    )
    .bind(club)
    .bind(memberships)
    .fetch_all(db)
    .await?)
}

/// All of a club that nobody has answered for in this move.
pub async fn unanswered(db: &mut PgConnection, club: Uuid, move_id: Uuid) -> Result<Vec<Unsaid>> {
    let said: HashSet<String> =
        sqlx::query_scalar("SELECT split_part(key, ' ', 1) FROM platform.move_reason WHERE move_id = $1 AND about = 'due' AND ended_at IS NULL")
            .bind(move_id)
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
    let all = unsaid(db, club, None).await?;
    Ok(all.into_iter().filter(|u| !said.contains(&u.membership_id.to_string())).collect())
}

/// Records what the previous system billed, where Harbor keeps what it billed itself.
pub async fn billed_there(tx: &mut PgConnection, membership_id: Uuid, from: NaiveDate, to: NaiveDate, source: &str, why: &str) -> Result<()> {
    owed::billed_before(tx, owed::Before { membership_id, from, to, billed_by: source, reference: Some(why), amount_minor: None }).await?;
    Ok(())
}

/// Ends what was said about bills that fell due, since after another switch it has to be asked again.
pub async fn forget_due(tx: &mut PgConnection, move_id: Uuid, club: Uuid, turn: Uuid, people: bool) -> Result<()> {
    sqlx::query(
        "UPDATE platform.move_reason r SET ended_at = now() FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
         WHERE r.move_id = $1 AND r.about = 'due' AND r.ended_at IS NULL AND m.id::text = split_part(r.key, ' ', 1) AND m.club_id = $2
           AND CASE WHEN $4 THEN EXISTS (SELECT 1 FROM platform.person_here h WHERE h.turn_id = $3 AND h.person_id = a.person_id)
             ELSE NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.club_id = $2 AND h.person_id = a.person_id AND h.ended_at IS NULL) END",
    )
    .bind(move_id)
    .bind(club)
    .bind(turn)
    .bind(people)
    .execute(tx)
    .await?;
    Ok(())
}

/// Somebody a membership covers.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct PaidFor {
    pub name: String,
    /// Their number in the current system. Nothing for somebody who joined in Harbor.
    pub old_id: Option<String>,
}

/// Days of a membership Harbor billed to one payer. With several payers there is a row for each.
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct BilledHere {
    /// The number of the membership in the current system. Nothing for one that was sold in Harbor.
    pub membership_old_id: Option<String>,
    /// Whose membership it is, which may be somebody else than the payer: everybody it covered on these days.
    #[sqlx(json)]
    pub members: Vec<PaidFor>,
    /// The number of the payer in the current system.
    pub old_id: Option<String>,
    pub payer: String,
    pub plan: String,
    #[serde(rename = "from")]
    #[sqlx(rename = "first_day")]
    pub from: NaiveDate,
    #[serde(rename = "to")]
    #[sqlx(rename = "last_day")]
    pub to: NaiveDate,
    /// Their part, with tax.
    pub amount_minor: i64,
    pub currency: String,
    /// `paid`, `open`, `on its way` for a bank payment that is not settled, `written off` when nothing is left to pay and a part
    /// was given up, or `credited` when all of it was taken back.
    pub state: String,
    /// The whole bill these days are on, which can hold more than them. Nothing where nobody had anything to pay.
    pub bill_minor: Option<i64>,
    /// What was paid on that bill, also with credit or a gift card.
    pub paid_minor: i64,
    /// What was written off of it. Nobody paid that.
    pub written_off_minor: i64,
}

pub async fn billed_here(db: &mut PgConnection, club: Uuid, source: &str, turn: &Turn) -> Result<Vec<BilledHere>> {
    Ok(sqlx::query_as(
        "WITH bills AS (
         SELECT d.membership_id, d.first_day, d.last_day, own.id AS own, own.person_id AS holder, bill.id, bill.account_id, coalesce(bill.amount_minor, d.amount_minor, 0) AS amount_minor
         FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id JOIN billing.account own ON own.id = m.account_id
         LEFT JOIN LATERAL (SELECT i.id, i.account_id, sum(l.net_minor + l.tax_minor) AS amount_minor FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
           WHERE l.billed_days_id = d.id AND l.period_start IS NOT NULL AND i.kind = 'invoice' GROUP BY i.id) bill ON true
         WHERE m.club_id = $1 AND d.billed_by = 'harbor' AND d.created_at >= $3
         UNION ALL
         SELECT x.membership_id, x.first_day, x.last_day, x.account_id, own.person_id, i.id, i.account_id, i.total_minor
         FROM platform.move_part x JOIN memberships.membership m ON m.id = x.membership_id JOIN billing.account own ON own.id = m.account_id JOIN billing.invoice i ON i.id = x.invoice_id
         WHERE m.club_id = $1 AND i.created_at >= $3)
         SELECT (SELECT source_key FROM platform.import_record r WHERE r.source = $2 AND r.file = 'memberships' AND r.target_id = m.id LIMIT 1) AS membership_old_id,
           (SELECT coalesce(jsonb_agg(jsonb_build_object('name', q.first_name || ' ' || q.last_name,
               'old_id', (SELECT source_key FROM platform.import_record r WHERE r.source = $2 AND r.file = 'people' AND r.target_id = q.id LIMIT 1))
               ORDER BY lower(q.last_name), lower(q.first_name), q.id), '[]')
             FROM people.person q WHERE q.id IN (SELECT x.person_id FROM memberships.membership_person x
               WHERE x.membership_id = m.id AND x.starts_on <= b.last_day AND (x.ends_on IS NULL OR x.ends_on >= b.first_day))) AS members,
           (SELECT source_key FROM platform.import_record r WHERE r.source = $2 AND r.file = 'people' AND r.target_id = p.id LIMIT 1) AS old_id,
           coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name') AS payer, c.name AS plan, b.first_day, b.last_day, b.amount_minor::bigint AS amount_minor,
           a.currency::text AS currency, CASE WHEN s.credited_minor > 0 AND s.credited_minor = s.total_minor THEN 'credited' WHEN s.open_minor <= 0 AND i.written_off_minor > 0 THEN 'written off'
             WHEN b.id IS NULL OR s.open_minor <= 0 THEN 'paid' WHEN EXISTS (SELECT 1 FROM billing.payment y WHERE y.invoice_id = b.id AND y.state = 'pending') THEN 'on its way' ELSE 'open' END AS state,
           i.total_minor AS bill_minor, coalesce(s.settled_minor - i.written_off_minor, 0) AS paid_minor, coalesce(i.written_off_minor, 0) AS written_off_minor
         FROM bills b JOIN memberships.membership m ON m.id = b.membership_id JOIN catalog.plan c ON c.id = m.plan_id JOIN billing.account a ON a.id = coalesce(b.account_id, b.own)
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id
         LEFT JOIN billing.invoice i ON i.id = b.id LEFT JOIN billing.invoice_standing s ON s.id = b.id
         WHERE $4 <> 'people' OR EXISTS (SELECT 1 FROM platform.person_here h WHERE h.turn_id = $5 AND h.person_id IN (b.holder, p.id))
         ORDER BY lower(coalesce(p.last_name, co.name)), lower(p.first_name), b.first_day",
    )
    .bind(club)
    .bind(source)
    .bind(turn.switched_at)
    .bind(&turn.what)
    .bind(turn.id)
    .fetch_all(db)
    .await?)
}

/// Payers with a charge that has left Harbor and is not settled. It may be taken at any moment. For some people it
/// is everyone who pays a part of what they have, also a company or a parent who is not one of them. A page to pay
/// on is such a charge from before the provider is asked for it until it is known to be closed.
pub async fn open_charges(db: &mut PgConnection, club: Uuid, turn: Option<Uuid>) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name') FROM billing.payment y JOIN billing.account a ON a.id = y.account_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id
         WHERE y.club_id = $1 AND y.state IN ('sent', 'unknown', 'pending') AND ($2::uuid IS NULL OR y.account_id IN (SELECT account_id FROM platform.pays_for($1, ARRAY(SELECT person_id FROM platform.person_here WHERE turn_id = $2)))) ORDER BY 1",
    )
    .bind(club)
    .bind(turn)
    .fetch_all(db)
    .await?)
}

/// Whoever pays a part of what these people have, is not one of them, and is still charged by the current system.
/// Harbor bills nobody for a membership while it may not charge everyone who pays for it.
#[derive(FromRow)]
pub struct Outside {
    pub name: String,
    pub company: bool,
}

pub async fn pays_from_outside(db: &mut PgConnection, club: Uuid, people: &[Uuid]) -> Result<Option<Outside>> {
    Ok(sqlx::query_as(
        "SELECT w.name, w.company_id IS NOT NULL AS company FROM platform.who_pays($1) w JOIN memberships.membership m ON m.id = w.membership_id JOIN billing.account o ON o.id = m.account_id
         WHERE m.state <> 'ended' AND (w.ends_on IS NULL OR w.ends_on >= (SELECT platform.today($1))) AND (w.person_id = ANY($2)) IS NOT TRUE AND platform.runner($1, 'payments', w.person_id) = 'there'
           AND (o.person_id = ANY($2) OR EXISTS (SELECT 1 FROM memberships.membership_person p WHERE p.membership_id = m.id AND p.person_id = ANY($2) AND p.ends_on IS NULL))
         ORDER BY 1 LIMIT 1",
    )
    .bind(club)
    .bind(people)
    .fetch_optional(db)
    .await?)
}

/// Whether Harbor can collect from one payer after the switch.
#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct PayerReady {
    /// The person or the company. A reason names the payer by it.
    pub id: Uuid,
    /// Nothing for a company.
    pub person_id: Option<Uuid>,
    pub name: String,
    /// `matched`: the payment provider knows this payment method. `unproven`: Harbor holds a reference
    /// nobody has checked with the provider. `missing`: there is none a run could charge. `invoice`: they get a
    /// bill and pay it themselves.
    pub state: String,
    pub label: Option<String>,
    /// Why this payer needs none, and who said so.
    pub reason: Option<String>,
    pub reason_by: Option<String>,
    /// Their plans that came without a last billed day. Harbor charges nobody here until somebody has said who billed them.
    #[sqlx(default)]
    pub no_last_day: Vec<String>,
}

impl PayerReady {
    /// Harbor collects from them, or a person said why it need not.
    pub fn ready(&self) -> bool {
        matches!(self.state.as_str(), "matched" | "invoice") || self.reason.is_some()
    }
}

/// Every active payer of a club, also of a part of a bill. One who pays with several is only `matched` when all of them are.
pub async fn payers(db: &mut PgConnection, club: Uuid, move_id: Uuid) -> Result<Vec<PayerReady>> {
    let mut payers: Vec<PayerReady> = sqlx::query_as(
        "WITH paid AS (
           SELECT w.payer, w.account_id, w.person_id, w.name, w.sorted_by, w.collect, CASE WHEN w.own THEN (billing.pays_with(w.membership_id)).method_id ELSE u.id END AS method_id
           FROM platform.who_pays($1) w JOIN memberships.membership m ON m.id = w.membership_id JOIN catalog.plan c ON c.id = m.plan_id
             LEFT JOIN billing.payment_method u ON u.account_id = w.account_id AND u.is_default AND billing.usable(u, billing.today($1))
           WHERE m.state <> 'ended' AND (w.ends_on IS NULL OR w.ends_on >= billing.today($1)) AND c.billing_cadence <> 'once'
             AND memberships.pays_from(m.id, billing.today($1)))
         SELECT w.payer AS id, w.person_id, w.name, w.state, w.label, r.reason, r.actor ->> 'name' AS reason_by
         FROM (SELECT DISTINCT ON (p.payer, p.account_id) p.*, t.label,
             CASE WHEN p.collect = 'invoice' THEN 'invoice' WHEN t.id IS NULL THEN 'missing' WHEN t.proof = 'matched' THEN 'matched' ELSE 'unproven' END AS state
           FROM paid p LEFT JOIN billing.payment_method t ON t.id = p.method_id AND p.collect <> 'invoice'
           ORDER BY p.payer, p.account_id, t.id IS NOT NULL, t.proof = 'matched' NULLS FIRST, t.id) w
         LEFT JOIN platform.move_reason r ON r.move_id = $2 AND r.about = 'payer' AND r.key = w.payer::text AND r.ended_at IS NULL
         ORDER BY w.state <> 'missing', w.sorted_by, w.payer",
    )
    .bind(club)
    .bind(move_id)
    .fetch_all(&mut *db)
    .await?;
    let mut open: HashMap<Uuid, Vec<String>> = HashMap::new();
    for u in unanswered(db, club, move_id).await? {
        open.entry(u.payer.unwrap_or_default()).or_default().push(u.plan);
    }
    for p in &mut payers {
        p.no_last_day = open.remove(&p.id).unwrap_or_default();
    }
    Ok(payers)
}

/// One type of class at a club, and what comes along when Harbor takes it over.
#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct ClassKind {
    pub activity_id: Uuid,
    pub name: String,
    /// `there`, `here`, or empty for a club that never followed another system.
    pub runner: Option<String>,
    pub since: Option<DateTime<Utc>>,
    /// Weekly times.
    pub series: i64,
    pub sessions: i64,
    /// Sessions ahead with nobody to teach them.
    pub without_coach: i64,
    /// Sessions ahead with no room.
    pub without_room: i64,
    pub booked: i64,
    pub waiting: i64,
    /// Changes that came from the current system since, and were not applied.
    pub incoming: i64,
}

/// Every type of class with something ahead, or a weekly time that goes on.
pub async fn classes(db: &mut PgConnection, club: Uuid, source: Option<&str>) -> Result<Vec<ClassKind>> {
    Ok(sqlx::query_as(
        "WITH ahead AS (SELECT * FROM bookings.session WHERE club_id = $1 AND starts_at > now() AND state = 'published' AND offering_id IS NULL),
           weekly AS (SELECT * FROM bookings.pattern WHERE club_id = $1 AND offering_id IS NULL AND (ends_on IS NULL OR ends_on >= (SELECT platform.today($1)))),
           late AS (SELECT coalesce(t.target_id, s.activity_id) AS activity_id FROM platform.incoming_change c
             LEFT JOIN platform.import_record t ON t.source = c.source AND t.file = 'class_types' AND t.source_key = c.values ->> 'class_type_id'
             LEFT JOIN platform.import_record x ON x.source = c.source AND x.file = 'class_sessions' AND x.source_key = c.values ->> 'session_id'
             LEFT JOIN bookings.session s ON s.id = x.target_id WHERE c.club_id = $1 AND c.source = $2 AND c.settled_at IS NULL)
         SELECT a.id AS activity_id, a.name, platform.runner($1, 'classes', NULL, a.id) AS runner,
           (SELECT since FROM platform.run_by r WHERE r.club_id = $1 AND r.area = 'classes' AND (r.activity_id = a.id OR r.activity_id IS NULL) ORDER BY r.activity_id NULLS LAST LIMIT 1) AS since,
           (SELECT count(*) FROM weekly w WHERE w.activity_id = a.id) AS series, (SELECT count(*) FROM ahead s WHERE s.activity_id = a.id) AS sessions,
           (SELECT count(*) FROM ahead s WHERE s.activity_id = a.id AND NOT EXISTS (SELECT 1 FROM bookings.session_staff t WHERE t.session_id = s.id AND t.removed_at IS NULL)) AS without_coach,
           (SELECT count(*) FROM ahead s WHERE s.activity_id = a.id AND s.space_id IS NULL) AS without_room,
           coalesce((SELECT sum(s.taken) FROM ahead s WHERE s.activity_id = a.id), 0)::bigint AS booked, coalesce((SELECT sum(s.waiting) FROM ahead s WHERE s.activity_id = a.id), 0)::bigint AS waiting,
           (SELECT count(*) FROM late l WHERE l.activity_id = a.id) AS incoming
         FROM bookings.activity a WHERE a.id IN (SELECT activity_id FROM ahead UNION SELECT activity_id FROM weekly) ORDER BY lower(a.name), a.id",
    )
    .bind(club)
    .bind(source)
    .fetch_all(db)
    .await?)
}
