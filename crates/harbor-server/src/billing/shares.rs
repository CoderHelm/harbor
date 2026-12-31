//! Who shares the bill of a membership: a person or a company pays a part of it from one day to
//! another, and everybody can see what each of them pays next before anything is saved.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Months, NaiveDate, Utc};
use harbor_core::membership::{Item, within};
use harbor_core::money;
use harbor_core::tax::part;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::accounts::{self, BillingAccount, account_for, seen};
use super::corrections;
use super::elsewhere;
use super::ledger::PAYER;
use super::owed::{self, For, Owed, Since};
use super::runs::{Before, Ways, books, dues, payers_named, payers_of};
use super::settings::{self, Club};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::memberships::{Known, known};

/// The share of whoever pays everything that the others leave.
const REST: i32 = 1_000_000;

/// How many different bills are shown ahead.
const AHEAD: usize = 4;

/// Everybody who pays for one membership, and what each pays on the next bills.
#[derive(Serialize, ToSchema)]
pub struct MembershipShares {
    pub membership_id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    pub plan: String,
    /// Who holds it.
    pub person_id: Option<Uuid>,
    pub member: Option<String>,
    pub currency: String,
    /// The membership's own payer, who pays what the others leave.
    pub account_id: Uuid,
    pub payer_id: Option<Uuid>,
    pub payer: Option<String>,
    /// The price of a whole period on `opens_on`.
    pub price_minor: i64,
    /// `monthly`, `yearly` or `once`.
    pub cadence: String,
    /// The last day Harbor has billed. Nothing up to it can be shared differently any more.
    pub billed_until: Option<NaiveDate>,
    /// The first day that nobody has billed yet.
    pub opens_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    /// What companies pay by an agreement. Those days cannot be shared in another way.
    pub agreements: Vec<AgreementPart>,
    pub parts: Vec<SharePart>,
    /// The next bill, and each one after it that is shared differently or has another price.
    pub bills: Vec<NextBill>,
    /// Who changed what, the latest first. Empty in a preview.
    pub changes: Vec<ShareChange>,
}

#[derive(Serialize, ToSchema)]
pub struct AgreementPart {
    pub company: String,
    /// In hundredths of a percent, so 5000 is half.
    pub basis_points: u32,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
}

/// A part that somebody pays.
#[derive(Serialize, FromRow, ToSchema)]
pub struct SharePart {
    pub id: Uuid,
    pub account_id: Uuid,
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    pub payer: Option<String>,
    /// In millionths. 1000000 is whatever the others leave.
    pub share_ppm: Option<i32>,
    pub amount_minor: Option<i64>,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub note: Option<String>,
    pub version: i32,
}

/// One bill ahead, for this membership only.
#[derive(Serialize, ToSchema)]
pub struct NextBill {
    pub on: NaiveDate,
    pub total_minor: i64,
    pub payers: Vec<BillPayer>,
}

#[derive(Serialize, ToSchema)]
pub struct BillPayer {
    pub account_id: Uuid,
    pub payer: Option<String>,
    pub lines: Vec<BillPayerLine>,
    pub tax_minor: i64,
    pub total_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct BillPayerLine {
    pub description: String,
    pub detail: Option<String>,
    /// Before tax.
    pub net_minor: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ShareChange {
    pub at: DateTime<Utc>,
    pub by: Option<String>,
    /// `added`, `changed`, `ended` or `removed`.
    pub what: String,
    pub payer: Option<String>,
    pub share_ppm: Option<i32>,
    pub amount_minor: Option<i64>,
    pub starts_on: Option<NaiveDate>,
    pub ends_on: Option<NaiveDate>,
    pub note: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewSplit {
    pub membership_id: Uuid,
    /// Who pays the part: one of these.
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    /// A share in millionths, for a person, or a fixed amount a month, or a year for a
    /// plan paid by the year. It counts once, however many bills that time comes in. 1000000 is whatever the
    /// others leave. A company that pays a share does so by an agreement.
    pub share_ppm: Option<i32>,
    pub amount_minor: Option<i64>,
    /// The part counts for every bill that begins on this day or later.
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub note: Option<String>,
}

/// What somebody pays from a day on. Every field is replaced.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct SplitChange {
    /// The first day of the new part. The days before it stay as they were.
    pub from: NaiveDate,
    pub share_ppm: Option<i32>,
    pub amount_minor: Option<i64>,
    pub ends_on: Option<NaiveDate>,
    pub note: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EndSplit {
    /// The last day they pay it. Without one the part is taken away as if it had never been, which
    /// works until Harbor has billed days of it.
    pub ends_on: Option<NaiveDate>,
}

/// One thing to look at before it is done: a new part, or the change or end of the one named in `split_id`.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct SplitWish {
    pub add: Option<NewSplit>,
    pub split_id: Option<Uuid>,
    pub change: Option<SplitChange>,
    pub end: Option<EndSplit>,
}

/// A membership that is held while its payers change.
struct Held {
    id: Uuid,
    club: Club,
    /// The account of its own payer.
    own: Uuid,
    /// The person or company behind it.
    own_payer: Uuid,
    /// The last day Harbor has billed.
    billed: Option<NaiveDate>,
}

/// The parts of a membership that are there already.
#[derive(FromRow)]
struct Kept {
    /// The person or company, whichever club the account is at.
    payer_id: Uuid,
    payer: Option<String>,
    share_ppm: Option<i32>,
    amount_minor: Option<i64>,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
}

impl Kept {
    fn rest(&self) -> bool {
        self.share_ppm == Some(REST)
    }
    fn meets(&self, from: NaiveDate, to: Option<NaiveDate>) -> bool {
        to.is_none_or(|t| self.starts_on <= t) && self.ends_on.is_none_or(|e| from <= e)
    }
    fn who(&self) -> &str {
        self.payer.as_deref().unwrap_or("Somebody")
    }
}

async fn kept(db: &mut PgConnection, membership: Uuid) -> Result<Vec<Kept>> {
    let sql = format!(
        "SELECT coalesce(a.person_id, a.company_id, a.id) AS payer_id, {PAYER} AS payer, s.share_ppm, s.amount_minor, s.starts_on, s.ends_on
         FROM billing.split s JOIN billing.account a ON a.id = s.account_id WHERE s.membership_id = $1 ORDER BY s.created_at, s.id"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(membership).fetch_all(db).await?)
}

/// The last day of a membership that Harbor has billed. An extra can be billed further ahead, and its first day settles who pays it.
async fn billed_until(db: &mut PgConnection, membership: Uuid) -> Result<Option<NaiveDate>> {
    let sql =
        "SELECT max(CASE WHEN addon_id IS NULL THEN last_day ELSE first_day END) FROM billing.billed_days WHERE membership_id = $1 AND billed_by = 'harbor'";
    Ok(sqlx::query_scalar(sql).bind(membership).fetch_one(db).await?)
}

/// A run holds the same row before it bills, so the two take turns. The payers come first, and then the people, because
/// everybody who holds a membership takes them in that order. `new` is somebody who is about to pay.
async fn hold(tx: &mut PgConnection, caller: &Caller, membership: Uuid, new: Option<Uuid>, what: &str) -> Result<Held> {
    let sql = "SELECT 1 FROM billing.account WHERE person_id = $2 OR id IN (SELECT account_id FROM memberships.membership WHERE id = $1
                 UNION SELECT account_id FROM billing.split WHERE membership_id = $1) ORDER BY id FOR KEY SHARE";
    sqlx::query(sql).bind(membership).bind(new).execute(&mut *tx).await?;
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR KEY SHARE").bind(new).execute(&mut *tx).await?;
    let row: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT club_id, account_id FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(membership).fetch_optional(&mut *tx).await?;
    let (club, own) = row.ok_or_else(|| Error::not_found(what))?;
    caller.need_of("billing.write", club, what)?;
    let own_payer = payer_of(tx, own).await?;
    Ok(Held { id: membership, club: settings::club(tx, club).await?, own, own_payer, billed: billed_until(tx, membership).await? })
}

/// Who an account belongs to. A part names an account of the club where it was agreed on, so two parts are compared by this.
async fn payer_of(tx: &mut PgConnection, account: Uuid) -> Result<Uuid> {
    Ok(payers_of(tx, &[account]).await?.get(&account).copied().unwrap_or(account))
}

/// Refuses a day that Harbor has billed, because whoever paid for it would get another bill.
fn not_billed(held: &Held, field: &str, day: NaiveDate) -> Result<()> {
    match held.billed {
        Some(b) if day <= b => {
            let next = b.succ_opt().unwrap_or(b);
            Err(Error::invalid(field, format!("This membership is billed until {b} already. Choose {next} or later.")))
        }
        _ => Ok(()),
    }
}

fn one_way(share_ppm: Option<i32>, amount_minor: Option<i64>) -> Result<()> {
    match (share_ppm, amount_minor) {
        (Some(s), None) if (1..=REST).contains(&s) => Ok(()),
        (None, Some(a)) if a > 0 => Ok(()),
        (Some(_), None) => Err(Error::invalid("share_ppm", "Choose a share above 0 and up to 100 percent.")),
        (None, Some(_)) => Err(Error::invalid("amount_minor", "Choose an amount above zero.")),
        _ => Err(Error::invalid("share_ppm", "Choose a share of up to 100 percent, or a fixed amount.")),
    }
}

fn in_order(from: NaiveDate, to: Option<NaiveDate>) -> Result<()> {
    if to.is_some_and(|e| e < from) { Err(Error::invalid("ends_on", "The last day is before the first one.")) } else { Ok(()) }
}

/// Refuses parts that come to more than the price on some bill, and a part that no bill would ever ask for.
async fn adds_up(db: &mut PgConnection, held: &Held, from: NaiveDate, to: Option<NaiveDate>, amount: bool) -> Result<()> {
    let k = the(db, held.id).await?;
    let club = club_of(db, &k, held.club.clone()).await?;
    let months = owed::coming(db, &k, &club, Since::AnySystem, 25).await?;
    let plans: Vec<&Owed> = months.iter().flat_map(|m| &m.1).filter(|o| o.what == For::Plan).collect();
    let within_it = |o: &&&Owed| within(from, to, o.from);
    if !plans.iter().any(|o| within_it(&o)) {
        let soon: Vec<String> = plans.iter().filter(|o| o.from >= from).take(2).map(|o| o.from.to_string()).collect();
        return Err(match soon.as_slice() {
            [] if from > club.today + Months::new(24) => Error::invalid("starts_on", "Choose a day within the next two years."),
            [] => Error::invalid("starts_on", "Nothing more is billed for this membership after that day."),
            days => Error::invalid(
                "ends_on",
                format!("No bill begins between these days, so nobody would pay this part. The next ones begin on {}.", days.join(" and ")),
            ),
        });
    }
    let parts = kept(db, held.id).await?;
    for o in plans.iter().filter(within_it) {
        let price = o.lines.iter().find(|l| l.item == Item::Membership).map_or(0, |l| l.whole_minor);
        // In free time and while frozen there is no price to share.
        if price <= 0 {
            continue;
        }
        let now = || parts.iter().filter(|p| within(p.starts_on, p.ends_on, o.from) && !p.rest());
        let ppm: i64 = now().filter_map(|p| p.share_ppm).map(i64::from).sum();
        let sum = now().filter_map(|p| p.amount_minor).fold(part(price, ppm, i64::from(REST)), i64::saturating_add);
        if sum > price {
            let write = |n: i64| format!("{} {}", money::format(n, &club.currency), club.currency);
            let field = if amount { "amount_minor" } else { "share_ppm" };
            let text =
                format!("On the bill of {} the parts would come to {}, and the membership costs {}. Make a part smaller.", o.from, write(sum), write(price));
            return Err(Error::invalid(field, text));
        }
    }
    Ok(())
}

/// Refuses what two people cannot both do on the same days.
fn fits(held: &Held, parts: &[Kept], payer: Uuid, share_ppm: Option<i32>, from: NaiveDate, to: Option<NaiveDate>) -> Result<()> {
    let mut others = parts.iter().filter(|p| p.payer_id != payer && p.rest() && p.meets(from, to));
    if share_ppm == Some(REST)
        && let Some(p) = others.next()
    {
        return Err(Error::invalid("share_ppm", format!("{} pays the rest in those days already. Only one can.", p.who())));
    }
    // Shares are of the whole price, so they can be too much where the sums still round to it.
    if let Some(mine) = share_ppm.filter(|s| *s < REST) {
        let taken =
            |day: NaiveDate| parts.iter().filter(|p| !p.rest() && within(p.starts_on, p.ends_on, day)).filter_map(|p| p.share_ppm).map(i64::from).sum::<i64>();
        // It can only grow on a day when a part begins.
        let days = std::iter::once(from).chain(parts.iter().filter(|p| p.meets(from, to)).map(|p| p.starts_on.max(from)));
        if let Some(day) = days.filter(|d| taken(*d) + i64::from(mine) > i64::from(REST)).min() {
            return Err(Error::invalid("share_ppm", format!("On {day} the shares would come to more than 100 percent. Make a part smaller.")));
        }
    }
    // Its own payer pays whatever is left, so a part for them means something only when somebody else has the rest.
    let covered = parts.iter().any(|p| p.payer_id != payer && p.rest() && p.starts_on <= from && p.ends_on.is_none_or(|e| to.is_some_and(|t| t <= e)));
    if payer == held.own_payer && (share_ppm == Some(REST) || !covered) {
        return Err(Error::invalid("person_id", "They pay for this membership already, and pay what the others leave. Let somebody else pay the rest first."));
    }
    Ok(())
}

/// Parts are taken in the order they were made, so whoever pays the rest has to come last.
async fn rest_last(tx: &mut PgConnection, membership: Uuid) -> Result<()> {
    let sql = "UPDATE billing.split SET created_at = clock_timestamp() WHERE membership_id = $1 AND share_ppm = 1000000";
    sqlx::query(sql).bind(membership).execute(tx).await?;
    Ok(())
}

/// A part as it stands, for the history.
async fn as_it_is(tx: &mut PgConnection, id: Uuid) -> Result<Value> {
    let sql = "SELECT jsonb_build_object('split_id', id, 'account_id', account_id, 'share_ppm', share_ppm, 'amount_minor', amount_minor, 'starts_on', starts_on, 'ends_on', ends_on, 'note', note)
         FROM billing.split WHERE id = $1";
    Ok(sqlx::query_scalar(sql).bind(id).fetch_one(tx).await?)
}

async fn insert(tx: &mut PgConnection, membership: Uuid, account: Uuid, s: &SplitChange) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, share_ppm, rest, amount_minor, starts_on, ends_on, note) VALUES ($1, $2, $3, $4, $4 IS NOT DISTINCT FROM 1000000, $5, $6, $7, nullif(trim($8), ''))")
        .bind(id)
        .bind(membership)
        .bind(account)
        .bind(s.share_ppm)
        .bind(s.amount_minor)
        .bind(s.from)
        .bind(s.ends_on)
        .bind(&s.note)
        .execute(tx)
        .await?;
    Ok(id)
}

/// Writes down who did it. The history belongs to whoever pays, or to whoever holds it when that is a company.
async fn tell(tx: &mut PgConnection, caller: &Caller, held: &Held, action: &str, before: Option<Value>, after: Option<Value>) -> Result<()> {
    let sql = "SELECT coalesce((SELECT person_id FROM billing.account WHERE id = $1),
                 (SELECT person_id FROM memberships.membership_person WHERE membership_id = $2 ORDER BY role = 'holder' DESC, starts_on, id LIMIT 1))";
    let person: Option<Uuid> = sqlx::query_scalar(sql).bind(held.own).bind(held.id).fetch_one(&mut *tx).await?;
    let account = after.as_ref().or(before.as_ref()).map(|v| v["account_id"].clone());
    let actor = caller.actor();
    audit(tx, &actor, action, ("membership", held.id), person, before, after).await?;
    event(tx, &actor, action, ("membership", held.id), 1, json!({ "account_id": account })).await
}

async fn add(tx: &mut PgConnection, caller: &Caller, new: NewSplit) -> Result<Held> {
    if new.person_id.is_some() == new.company_id.is_some() {
        return Err(Error::invalid("company_id", "Choose a person or a company."));
    }
    one_way(new.share_ppm, new.amount_minor)?;
    in_order(new.starts_on, new.ends_on)?;
    if new.company_id.is_some() && new.share_ppm.is_some() {
        return Err(Error::invalid("share_ppm", "A company pays a share by an agreement. Here it can pay a fixed amount."));
    }
    let held = hold(tx, caller, new.membership_id, new.person_id, "membership").await?;
    let person = seen(tx, caller, new.person_id).await?;
    let account = account_for(tx, (held.club.id, &held.club.currency), person, new.company_id).await?;
    let own_currency: String = sqlx::query_scalar("SELECT currency::text FROM billing.account WHERE id = $1").bind(held.own).fetch_one(&mut *tx).await?;
    if own_currency != held.club.currency {
        return Err(Error::conflict("This membership is billed in another currency than the club's, so it cannot be shared."));
    }
    elsewhere::refuse(tx, held.club.id, held.own, elsewhere::Payer::Account(account)).await?;
    let (parts, payer) = (kept(tx, held.id).await?, payer_of(tx, account).await?);
    if parts.iter().any(|p| p.payer_id == payer && p.meets(new.starts_on, new.ends_on)) {
        return Err(Error::conflict("They pay a part of this membership in those days already. Change that one instead."));
    }
    not_billed(&held, "starts_on", new.starts_on)?;
    fits(&held, &parts, payer, new.share_ppm, new.starts_on, new.ends_on)?;
    let part = SplitChange { from: new.starts_on, share_ppm: new.share_ppm, amount_minor: new.amount_minor, ends_on: new.ends_on, note: new.note };
    let id = insert(tx, held.id, account, &part).await?;
    rest_last(tx, held.id).await?;
    adds_up(tx, &held, part.from, part.ends_on, part.amount_minor.is_some()).await?;
    let after = as_it_is(tx, id).await?;
    tell(tx, caller, &held, "bill.split", None, Some(after)).await?;
    Ok(held)
}

/// One part, with its membership held.
async fn hold_part(tx: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<(Held, SharePart)> {
    let membership: Option<Uuid> = sqlx::query_scalar("SELECT membership_id FROM billing.split WHERE id = $1").bind(id).fetch_optional(&mut *tx).await?;
    let held = hold(tx, caller, membership.ok_or_else(|| Error::not_found("shared bill"))?, None, "shared bill").await?;
    // Read once it is held, since somebody may have taken it away in between.
    let part = parts(tx, held.id).await?.into_iter().find(|p| p.id == id).ok_or_else(|| Error::not_found("shared bill"))?;
    Ok((held, part))
}

/// Changes a part from a day on. What was billed keeps the part it was billed with.
async fn replace(tx: &mut PgConnection, caller: &Caller, id: Uuid, version: Option<i32>, to: SplitChange) -> Result<Held> {
    one_way(to.share_ppm, to.amount_minor)?;
    in_order(to.from, to.ends_on)?;
    let (held, now) = hold_part(tx, caller, id).await?;
    if version.is_some_and(|v| v != now.version) {
        return Err(Error::stale());
    }
    if let Some(e) = now.ends_on.filter(|e| *e < to.from) {
        return Err(Error::invalid("from", format!("This part ends on {e}. Add a new one for the days after it.")));
    }
    not_billed(&held, "from", to.from)?;
    if now.company_id.is_some() && to.share_ppm.is_some() {
        return Err(Error::invalid("share_ppm", "A company pays a share by an agreement. Here it can pay a fixed amount."));
    }
    let payer = payer_of(tx, now.account_id).await?;
    let others: Vec<Kept> = kept(tx, held.id).await?.into_iter().filter(|p| p.payer_id != payer || p.starts_on != now.starts_on).collect();
    if others.iter().any(|p| p.payer_id == payer && p.meets(to.from, to.ends_on)) {
        return Err(Error::conflict("They pay another part of this membership in those days already. Change that one instead."));
    }
    fits(&held, &others, payer, to.share_ppm, to.from, to.ends_on)?;
    let before = as_it_is(tx, id).await?;
    // Nothing of it is billed or past when it begins on this day or later, so it is the same part with other terms.
    let id = if to.from <= now.starts_on {
        sqlx::query("UPDATE billing.split SET share_ppm = $2, rest = $2 IS NOT DISTINCT FROM 1000000, amount_minor = $3, starts_on = $4, ends_on = $5, note = nullif(trim($6), ''), version = version + 1 WHERE id = $1")
            .bind(id)
            .bind(to.share_ppm)
            .bind(to.amount_minor)
            .bind(to.from)
            .bind(to.ends_on)
            .bind(&to.note)
            .execute(&mut *tx)
            .await?;
        id
    } else {
        sqlx::query("UPDATE billing.split SET ends_on = $2, version = version + 1 WHERE id = $1").bind(id).bind(to.from.pred_opt()).execute(&mut *tx).await?;
        insert(tx, held.id, now.account_id, &to).await?
    };
    rest_last(tx, held.id).await?;
    adds_up(tx, &held, to.from, to.ends_on, to.amount_minor.is_some()).await?;
    let after = as_it_is(tx, id).await?;
    tell(tx, caller, &held, "bill.split_changed", Some(before), Some(after)).await?;
    Ok(held)
}

async fn stop(tx: &mut PgConnection, caller: &Caller, id: Uuid, last: Option<NaiveDate>) -> Result<Held> {
    let (held, now) = hold_part(tx, caller, id).await?;
    let billed = held.billed.filter(|b| *b >= now.starts_on);
    let before = as_it_is(tx, id).await?;
    let Some(last) = last else {
        if let Some(b) = billed {
            return Err(Error::invalid("ends_on", format!("Harbor has billed days of this part, so it can only end. Choose {b} or later.")));
        }
        sqlx::query("DELETE FROM billing.split WHERE id = $1").bind(id).execute(&mut *tx).await?;
        tell(tx, caller, &held, "bill.split_removed", Some(before), None).await?;
        return Ok(held);
    };
    if last < now.starts_on {
        return Err(Error::invalid("ends_on", format!("Choose {} or later, which is when it began.", now.starts_on)));
    }
    if let Some(b) = billed.filter(|b| last < *b) {
        return Err(Error::invalid("ends_on", format!("This membership is billed until {b} already. Choose that day or later.")));
    }
    if let Some(e) = now.ends_on.filter(|e| *e < last) {
        return Err(Error::invalid("ends_on", format!("This part ends on {e} already. Change it to let it go on.")));
    }
    sqlx::query("UPDATE billing.split SET ends_on = $2, version = version + 1 WHERE id = $1").bind(id).bind(last).execute(&mut *tx).await?;
    let after = as_it_is(tx, id).await?;
    tell(tx, caller, &held, "bill.split_ended", Some(before), Some(after)).await?;
    Ok(held)
}

async fn the(db: &mut PgConnection, membership: Uuid) -> Result<Known> {
    known(db, &[membership]).await?.pop().ok_or_else(|| Error::not_found("membership"))
}

/// The first day nobody has billed.
fn opens(k: &Known) -> NaiveDate {
    k.billed_through.and_then(|b| b.succ_opt()).unwrap_or(k.life.starts_on).max(k.life.starts_on)
}

/// The club that sends the next bill.
async fn club_of(db: &mut PgConnection, k: &Known, here: Club) -> Result<Club> {
    let next = k.life.term_on(opens(k).max(here.today)).club_id;
    if next == here.id { Ok(here) } else { settings::club(db, next).await }
}

async fn parts(db: &mut PgConnection, membership: Uuid) -> Result<Vec<SharePart>> {
    let sql = format!(
        "SELECT s.id, s.account_id, a.person_id, a.company_id, {PAYER} AS payer, s.share_ppm, s.amount_minor, s.starts_on, s.ends_on, s.note, s.version
         FROM billing.split s JOIN billing.account a ON a.id = s.account_id WHERE s.membership_id = $1 ORDER BY s.starts_on, s.created_at, s.id"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(membership).fetch_all(db).await?)
}

/// What each payer gets on the bills ahead, worked out by the billing run itself.
async fn bills(db: &mut PgConnection, k: &Known, club: &Club) -> Result<Vec<NextBill>> {
    let months = owed::coming(db, k, club, Since::AnySystem, 25).await?;
    let all: Vec<Owed> = months.iter().flat_map(|m| m.1.iter().cloned()).collect();
    let fixes = corrections::of(db, club, std::slice::from_ref(k)).await?.fixes;
    let (payers, books) = (payers_named(db, club, &all, Before::Bills(&fixes)).await?, books(db, club.id).await?);
    let mut out = Vec::new();
    let mut last: Vec<(Uuid, i64)> = Vec::new();
    for (month, owed) in &months {
        let dues = dues(owed, &payers, &books, &Ways::default(), club);
        let sums: Vec<(Uuid, i64)> = dues.iter().map(|((account, _), d)| (*account, d.lines.iter().map(|l| l.1.amount_minor).sum())).collect();
        if sums == last {
            continue;
        }
        last = sums;
        let rates = settings::rates(db, club.id, *month).await?;
        let own = owed.first().map(|o| o.account_id);
        let mut bill = NextBill {
            on: owed.iter().filter(|o| o.amount() != 0).map(|o| o.from).min().unwrap_or(*month).max(club.today),
            total_minor: 0,
            payers: Vec::new(),
        };
        for ((account_id, _), due) in &dues {
            let b = due.bill(&rates, club);
            let line = |(l, sums): (&super::invoices::Line, &(i64, i64))| BillPayerLine {
                description: l.description.clone(),
                detail: l.detail.clone(),
                net_minor: sums.0,
            };
            bill.total_minor += b.priced.total();
            bill.payers.push(BillPayer {
                account_id: *account_id,
                payer: None,
                lines: b.lines.iter().zip(&b.priced.lines).map(line).collect(),
                tax_minor: b.priced.tax,
                total_minor: b.priced.total(),
            });
        }
        // Its own payer last, since they get what is left.
        bill.payers.sort_by_key(|p| Some(p.account_id) == own);
        out.push(bill);
        if out.len() == AHEAD {
            break;
        }
    }
    let ids: Vec<Uuid> = out.iter().flat_map(|b| &b.payers).map(|p| p.account_id).collect();
    let sql = format!("SELECT a.id, {PAYER} FROM billing.account a WHERE a.id = ANY($1)");
    let names: std::collections::HashMap<Uuid, Option<String>> =
        sqlx::query_as::<_, (Uuid, Option<String>)>(fixed(sql)).bind(ids).fetch_all(&mut *db).await?.into_iter().collect();
    // Somebody who has no account at this club yet gets one with the first bill.
    let behind = payers.behind();
    let sql =
        "SELECT id, first_name || ' ' || last_name FROM people.person WHERE id = ANY($1) UNION ALL SELECT id, name FROM people.company WHERE id = ANY($1)";
    let new: std::collections::HashMap<Uuid, String> =
        sqlx::query_as::<_, (Uuid, String)>(sql).bind(behind.values().copied().collect::<Vec<_>>()).fetch_all(db).await?.into_iter().collect();
    for p in out.iter_mut().flat_map(|b| &mut b.payers) {
        p.payer = names.get(&p.account_id).cloned().flatten().or_else(|| new.get(behind.get(&p.account_id)?).cloned());
    }
    Ok(out)
}

async fn changes(db: &mut PgConnection, k: &Known) -> Result<Vec<ShareChange>> {
    let accounts: Vec<Uuid> = k.life.terms.iter().map(|t| t.account_id).collect();
    let people: Vec<Uuid> = k.life.people.iter().map(|p| p.person_id).collect();
    // By person first, because that is how the log can be searched.
    let sql = format!(
        "SELECT l.occurred_at AS at, l.actor ->> 'name' AS by,
           CASE l.action WHEN 'bill.split' THEN 'added' WHEN 'bill.split_changed' THEN 'changed' WHEN 'bill.split_ended' THEN 'ended' ELSE 'removed' END AS what,
           {PAYER} AS payer, (x.v ->> 'share_ppm')::int AS share_ppm, (x.v ->> 'amount_minor')::bigint AS amount_minor,
           (x.v ->> 'starts_on')::date AS starts_on, (x.v ->> 'ends_on')::date AS ends_on, x.v ->> 'note' AS note
         FROM platform.audit_log l CROSS JOIN LATERAL (SELECT coalesce(l.after, l.before) AS v) x LEFT JOIN billing.account a ON a.id = (x.v ->> 'account_id')::uuid
         WHERE l.person_id IN (SELECT unnest($2::uuid[]) UNION SELECT person_id FROM billing.account WHERE id = ANY($3)) AND l.subject_type = 'membership' AND l.subject_id = $1
           AND l.action IN ('bill.split', 'bill.split_changed', 'bill.split_ended', 'bill.split_removed') ORDER BY l.occurred_at DESC, l.id DESC LIMIT 50"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(k.membership_id).bind(people).bind(accounts).fetch_all(db).await?)
}

async fn view(db: &mut PgConnection, membership: Uuid, here: Uuid) -> Result<MembershipShares> {
    let k = the(db, membership).await?;
    let here = settings::club(db, here).await?;
    let club = club_of(db, &k, here).await?;
    let life = &k.life;
    let opens_on = opens(&k);
    let term = life.term_on(opens_on.max(club.today));
    let holder = life.people_on(opens_on.max(club.today)).chain(&life.people).find(|p| p.role == "holder").or(life.people.first()).map(|p| p.person_id);
    let sql =
        format!("SELECT a.person_id, {PAYER}, (SELECT first_name || ' ' || last_name FROM people.person WHERE id = $2) FROM billing.account a WHERE a.id = $1");
    let (payer_id, payer, member): (Option<Uuid>, Option<String>, Option<String>) =
        sqlx::query_as(fixed(sql)).bind(term.account_id).bind(holder).fetch_one(&mut *db).await?;
    Ok(MembershipShares {
        membership_id: membership,
        club_id: club.id,
        plan: term.plan.clone(),
        person_id: holder,
        member,
        currency: term.currency.clone(),
        account_id: term.account_id,
        payer_id,
        payer,
        price_minor: life.price_on(opens_on.max(club.today)),
        cadence: term.cadence.text().into(),
        billed_until: billed_until(db, membership).await?,
        opens_on,
        ends_on: life.ends_on,
        agreements: life
            .shares
            .iter()
            .map(|s| AgreementPart { company: s.company.clone(), basis_points: s.basis_points, starts_on: s.from, ends_on: s.to })
            .collect(),
        parts: parts(db, membership).await?,
        bills: bills(db, &k, &club).await?,
        changes: changes(db, &k).await?,
        club: club.name,
    })
}

/// Everybody who pays for a membership, what each pays on the next bills, and who changed it.
#[utoipa::path(get, path = "/v1/memberships/{id}/shares", operation_id = "readShares", tag = "Billing", params(("id" = Uuid, Path)),
    responses((status = 200, body = MembershipShares), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<MembershipShares>> {
    caller.need_any(&["accounts.read"])?;
    let mut db = app.pool.acquire().await?;
    let club: Option<Uuid> = sqlx::query_scalar("SELECT club_id FROM memberships.membership WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
    let club = club.ok_or_else(|| Error::not_found("membership"))?;
    caller.need_of("accounts.read", club, "membership")?;
    Ok(Json(view(&mut db, id, club).await?))
}

/// Let somebody else pay a part of a membership. Its own payer pays what is left. Only a person can.
#[utoipa::path(post, path = "/v1/billing/splits", operation_id = "splitBill", tag = "Billing", request_body = NewSplit,
    responses((status = 201, body = BillingAccount), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn split(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewSplit>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/billing/splits");
    let held = add(&mut change.tx, &caller, body).await?;
    let account = accounts::one(&mut change.tx, held.own).await?;
    let answer = Answer::new(StatusCode::CREATED, account.version, &account)?;
    change.finish(&app, answer).await
}

/// See what a new part, a change or an end would do to the next bills. Nothing is written.
#[utoipa::path(post, path = "/v1/billing/splits/preview", operation_id = "previewSplit", tag = "Billing", request_body = SplitWish,
    responses((status = 200, body = MembershipShares), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, body: Sent<SplitWish>) -> Result<Json<MembershipShares>> {
    caller.need_any(&["billing.write"])?;
    let Json(body) = body?;
    let mut tx = app.pool.begin().await?;
    let held = match (body.add, body.split_id, body.change, body.end) {
        (Some(new), None, None, None) => add(&mut tx, &caller, new).await?,
        (None, Some(id), Some(to), None) => replace(&mut tx, &caller, id, None, to).await?,
        (None, Some(id), None, Some(end)) => stop(&mut tx, &caller, id, end.ends_on).await?,
        _ => return Err(Error::invalid("add", "Send a new part, or a part with its change or its end.")),
    };
    let mut shares = view(&mut tx, held.id, held.club.id).await?;
    tx.rollback().await?;
    shares.changes.clear();
    Ok(Json(shares))
}

/// Change what somebody pays, from a day on that is not billed yet. The days before keep what they had. Only a person can.
#[utoipa::path(post, path = "/v1/billing/splits/{id}", operation_id = "changeSplit", tag = "Billing", params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "The version of the part you read")),
    request_body = SplitChange, responses((status = 200, body = BillingAccount), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SplitChange>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/splits/{id}"));
    let held = replace(&mut change.tx, &caller, id, Some(expected), body).await?;
    let account = accounts::one(&mut change.tx, held.own).await?;
    let answer = Answer::new(StatusCode::OK, account.version, &account)?;
    change.finish(&app, answer).await
}

/// End a shared bill. From the next bill after that day its own payer pays all of it. Only a person can.
#[utoipa::path(post, path = "/v1/billing/splits/{id}/end", operation_id = "endSplit", tag = "Billing", params(("id" = Uuid, Path)), request_body = EndSplit,
    responses((status = 200, body = BillingAccount), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn end(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<EndSplit>) -> Result<Answer> {
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/splits/{id}/end"));
    let held = stop(&mut change.tx, &caller, id, body.ends_on).await?;
    let account = accounts::one(&mut change.tx, held.own).await?;
    let answer = Answer::new(StatusCode::OK, account.version, &account)?;
    change.finish(&app, answer).await
}
