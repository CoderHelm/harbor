//! Changes to a membership: worked out against its terms, shown before they are saved, and undone before they happen.

use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{Datelike, Duration, Months, NaiveDate};
use harbor_core::membership::{Built, Cadence, Change, Life, State as Standing, Term, What, build, due, months_frozen};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json as Stored;
use utoipa::ToSchema;
use uuid::Uuid;

use super::effect::{self, Effect, Says};
use super::exceptions::{self, Given};
use super::freezing::{self, FreezeWay};
use super::rules::{LeavingTerms, Rules};
use super::store::{self, Record};
use super::terms::{self, PlanPrice};
use super::words::{Names, amount, describe};
use crate::app::App;
use crate::auth::Caller;
use crate::billing::ahead;
use crate::billing::elsewhere::{self, Payer};
use crate::billing::owed::{may_open, opened};
use crate::change::{self, Answer, Begin, audit, event};
use crate::connected::command::SentRequest;
use crate::connected::{self, Link, reply};
use crate::error::{Error, Problem, Result, Sent};
use crate::people;

/// Selling at the price of the plan, and freezing as the terms allow.
pub(super) const SELL: &str = "memberships.sell";
/// Every other change, and a price or a fee set by hand.
pub(super) const WRITE: &str = "memberships.write";

/// What to change. Days are days at the club.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Wanted {
    /// Stop it for a while. Without `until` it stays frozen until someone ends it.
    Freeze {
        /// A code from the list of freeze kinds, such as `medical`.
        freeze_kind: String,
        until: Option<NaiveDate>,
        /// Leave out for what the rule says. Zero for no fee.
        fee_minor: Option<i64>,
        /// Say true when you have seen the paper that the rule asks for.
        #[serde(default)]
        paper_seen: bool,
    },
    Unfreeze,
    /// Leave. Without `last_day` it is the first one the terms allow.
    Cancel {
        last_day: Option<NaiveDate>,
    },
    /// Leave before the commitment is over, for a price.
    BuyOut {
        last_day: Option<NaiveDate>,
        /// Leave out for what the terms say.
        fee_minor: Option<i64>,
    },
    /// Take the purchase back within the days the terms allow, as if it was never made.
    CoolOff,
    ChangePlan {
        plan_id: Uuid,
        #[serde(flatten)]
        price: Option<SetPrice>,
        /// Who stays covered, when the new plan covers fewer people.
        keep: Option<Vec<Uuid>>,
        /// The code of an offer.
        code: Option<String>,
        /// The `plan_price` its preview gave. Needed to save, unless the price is set by hand.
        shown: Option<PlanPrice>,
    },
    TransferClub {
        club_id: Uuid,
        /// Leave out to keep the price, or for the new club's own when its currency is another one.
        price_minor: Option<i64>,
        /// Take the price the plan has at the new club.
        #[serde(default)]
        take_price: bool,
        /// The `plan_price` its preview gave. Needed to save when the new club's price is taken.
        shown: Option<PlanPrice>,
    },
    TransferPerson {
        person_id: Uuid,
        /// Leave out to have the new holder pay when the old one did.
        payer_id: Option<Uuid>,
    },
    ChangePayer {
        payer_id: Uuid,
    },
    /// Move the last day. Without `ends_on` it goes on with no last day.
    Extend {
        ends_on: Option<NaiveDate>,
    },
    FreeDays {
        until: NaiveDate,
    },
    Price {
        #[serde(flatten)]
        price: SetPrice,
        /// The last day of a price for a while. The usual price comes back after it.
        until: Option<NaiveDate>,
    },
    AddPerson {
        person_id: Uuid,
    },
    RemovePerson {
        person_id: Uuid,
    },
    AddAddon {
        name: String,
        price_minor: i64,
        /// `once`, `monthly` or `yearly`.
        cadence: String,
        until: Option<NaiveDate>,
        /// Whether it goes on, and is paid for, during a freeze.
        while_frozen: bool,
    },
    EndAddon {
        addon_id: Uuid,
    },
    /// A company pays part of it.
    StartShare {
        agreement_id: Uuid,
    },
    EndShare,
}

/// A price set by hand.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SetPrice {
    pub price_minor: i64,
    /// A code from the list of price reasons, such as `staff_override`.
    pub price_reason: String,
    /// The staff member who approved it. Needed for a membership at no cost.
    pub approved_by: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct NewChange {
    /// The day it takes effect. Leave out for today. A cancel goes by its last day instead.
    pub on: Option<NaiveDate>,
    /// Why, in your own words. Kept for good, and needed to save when no `reason_id` is given.
    #[serde(default)]
    pub reason: String,
    /// Why somebody leaves or freezes, from the reasons in the membership choices. It is counted as "Not recorded" without one.
    pub reason_id: Option<Uuid>,
    /// Set the terms aside where they say no.
    #[serde(default)]
    pub waive: bool,
    #[serde(flatten)]
    pub change: Wanted,
}

impl Wanted {
    /// The permission it takes. Going against the terms takes `Caller::may_except` beside it.
    pub(super) fn right(&self) -> &'static str {
        if matches!(self, Wanted::Freeze { fee_minor: None | Some(0), .. } | Wanted::Unfreeze) { SELL } else { WRITE }
    }
}

/// The permission to take a change back.
fn right_to_undo(what: &What) -> &'static str {
    if matches!(what, What::Freeze { .. } | What::Unfreeze) { SELL } else { WRITE }
}

pub(super) struct Worked {
    pub on: NaiveDate,
    pub what: What,
    pub says: Vec<Says>,
    pub given: Given,
    /// The published price it takes.
    pub price: Option<PlanPrice>,
    /// Said of a fee that is higher than what it can be for.
    pub too_much: Option<String>,
}

pub(super) fn reason(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(Error::invalid("reason", "Say why. It stays on the member's record."));
    }
    if text.chars().count() > 500 {
        return Err(Error::invalid("reason", "Keep it under 500 characters."));
    }
    if harbor_core::check::holds_card_number(text) {
        return Err(Error::invalid("reason", "This seems to hold a card number. Never write one here."));
    }
    Ok(text.into())
}

/// The reason that was chosen from the list. It has to be one for this change, and still offered.
async fn chosen(db: &mut PgConnection, ask: &NewChange) -> Result<Option<(Uuid, String)>> {
    let Some(id) = ask.reason_id else { return Ok(None) };
    let (leaving, freezing) =
        (matches!(ask.change, Wanted::Cancel { .. } | Wanted::BuyOut { .. } | Wanted::CoolOff), matches!(ask.change, Wanted::Freeze { .. }));
    sqlx::query_as("SELECT id, name FROM memberships.reason WHERE id = $1 AND offered AND (for_leaving AND $2 OR for_freezing AND $3)")
        .bind(id)
        .bind(leaving)
        .bind(freezing)
        .fetch_optional(db)
        .await?
        .map(Some)
        .ok_or_else(|| Error::invalid("reason_id", "Choose one of the reasons on the list."))
}

/// The payer's account at a club, made if they have none there.
pub(super) async fn account(db: &mut PgConnection, person: Uuid, club: Uuid, currency: &str) -> Result<Uuid> {
    let known: Option<(Option<Uuid>, Option<NaiveDate>)> =
        sqlx::query_as("SELECT merged_into, birth_date FROM people.person WHERE id = $1").bind(person).fetch_optional(&mut *db).await?;
    let (merged, born) = known.ok_or_else(|| Error::invalid("payer_id", "There is no such person."))?;
    let today = crate::db::today(&mut *db, Some(club)).await?;
    if born.is_some_and(|b| today.years_since(b).is_none_or(|y| y < 18)) {
        return Err(Error::invalid("payer_id", "Someone under 18 cannot be the payer. Choose an adult."));
    }
    let person = merged.unwrap_or(person);
    let find = "SELECT id FROM billing.account WHERE person_id = $1 AND club_id = $2 AND currency = $3";
    let held: Option<(Uuid,)> = sqlx::query_as(find).bind(person).bind(club).bind(currency).fetch_optional(&mut *db).await?;
    if let Some((id,)) = held {
        return Ok(id);
    }
    sqlx::query("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING")
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(club)
        .bind(currency)
        .execute(&mut *db)
        .await?;
    let (id,): (Uuid,) = sqlx::query_as(find).bind(person).bind(club).bind(currency).fetch_one(db).await?;
    Ok(id)
}

/// Someone a form names has to be someone the caller may see.
pub(super) async fn named(db: &mut PgConnection, caller: &Caller, may: &str, field: &str, id: Uuid) -> Result<()> {
    people::seen(db, caller, may, id).await.map(|_| ()).map_err(people::no_such(field))
}

pub(super) async fn person_name(db: &mut PgConnection, id: Uuid, field: &str) -> Result<String> {
    let row: Option<(String, String, Option<Uuid>)> =
        sqlx::query_as("SELECT first_name || ' ' || last_name, status, merged_into FROM people.person WHERE id = $1").bind(id).fetch_optional(db).await?;
    match row {
        None => Err(Error::invalid(field, "There is no such person.")),
        Some((name, _, Some(_))) => Err(Error::invalid(field, format!("This record of {name} was made one with another. Use that one."))),
        Some((name, status, _)) if status == "closed" => Err(Error::invalid(field, format!("The record of {name} is closed."))),
        Some((name, ..)) => Ok(name),
    }
}

/// Checks a price set by hand: its reason is one staff may use, and a free one has an approver.
pub(super) async fn by_hand(db: &mut PgConnection, p: &SetPrice) -> Result<()> {
    if p.price_minor < 0 {
        return Err(Error::invalid("price_minor", "A price cannot be below zero."));
    }
    let kind: Option<(bool, bool, String)> =
        sqlx::query_as("SELECT by_hand, is_free, name FROM memberships.price_reason WHERE code = $1").bind(&p.price_reason).fetch_optional(&mut *db).await?;
    let (hand, free, name) = kind.filter(|k| k.0).ok_or_else(|| Error::invalid("price_reason", "Choose one of the reasons for a price."))?;
    debug_assert!(hand);
    if free {
        if p.price_minor != 0 {
            return Err(Error::invalid("price_minor", format!("{name} memberships cost nothing. Set the price to zero, or choose another reason.")));
        }
        let approver = p.approved_by.ok_or_else(|| Error::invalid("approved_by", "Someone has to approve a membership at no cost."))?;
        let known: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM platform.staff_user WHERE id = $1 AND disabled_at IS NULL").bind(approver).fetch_optional(db).await?;
        known.ok_or_else(|| Error::invalid("approved_by", "There is no such member of staff."))?;
    } else if p.price_minor == 0 {
        return Err(Error::invalid("price_reason", "A price of zero is a complimentary or an employee membership. Choose one of those, with who approved it."));
    }
    Ok(())
}

/// An agreement a member may use, with who they are to the company.
pub(crate) async fn agreement(db: &mut PgConnection, id: Uuid, holder: Uuid, plan: Uuid, on: NaiveDate) -> Result<What> {
    type Agreement = (Uuid, String, Option<Uuid>, i32, i32, NaiveDate, Option<NaiveDate>);
    let row: Option<Agreement> = sqlx::query_as(
        "SELECT c.id, c.name, a.plan_id, a.basis_points, a.family_allowed, a.starts_on, a.ends_on
         FROM people.company_agreement a JOIN people.company c ON c.id = a.company_id WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let (company_id, company, only_plan, basis_points, family, starts, ends) =
        row.ok_or_else(|| Error::invalid("agreement_id", "There is no such agreement."))?;
    if on < starts || ends.is_some_and(|e| on > e) {
        return Err(Error::conflict(format!("The agreement with {company} does not cover {on}.")));
    }
    if only_plan.is_some_and(|p| p != plan) {
        return Err(Error::conflict(format!("The agreement with {company} is for another plan.")));
    }
    let employee: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM people.company_employee WHERE company_id = $1 AND person_id = $2 AND left_on IS NULL")
        .bind(company_id)
        .bind(holder)
        .fetch_optional(&mut *db)
        .await?;
    if employee.is_none() {
        // Family counts through the household of someone on the list.
        let relatives: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT e.person_id FROM people.company_employee e JOIN people.household_member them ON them.person_id = e.person_id AND them.left_on IS NULL
             JOIN people.household_member me ON me.household_id = them.household_id AND me.left_on IS NULL
             WHERE e.company_id = $1 AND e.left_on IS NULL AND me.person_id = $2",
        )
        .bind(company_id)
        .bind(holder)
        .fetch_all(&mut *db)
        .await?;
        if relatives.is_empty() {
            return Err(Error::conflict(format!("They are not on the list of {company}, and nobody in their household is.")));
        }
        let (used,): (i64,) = sqlx::query_as(
            "SELECT count(DISTINCT m.id) FROM people.household_member them JOIN people.household_member me ON me.household_id = them.household_id AND me.left_on IS NULL
             JOIN memberships.membership_person mp ON mp.person_id = me.person_id AND mp.role = 'holder' JOIN memberships.membership m ON m.id = mp.membership_id AND m.state <> 'ended'
             JOIN memberships.membership_share s ON s.membership_id = m.id AND s.company_id = $1 AND (s.ends_on IS NULL OR s.ends_on >= platform.today(m.club_id))
             WHERE them.person_id = ANY($2) AND them.left_on IS NULL AND me.person_id <> ALL($2) AND me.person_id <> $3",
        )
        .bind(company_id)
        .bind(relatives.iter().map(|r| r.0).collect::<Vec<_>>())
        .bind(holder)
        .fetch_one(db)
        .await?;
        if used >= i64::from(family) {
            let allowed = if family == 0 { "does not cover family".into() } else { format!("covers {family} of the family, and that is used up") };
            return Err(Error::conflict(format!("The agreement with {company} {allowed}.")));
        }
    }
    Ok(What::StartShare { agreement_id: id, company_id, company, basis_points: basis_points as u32, until: ends })
}

pub(super) fn days(n: i64) -> String {
    if n == 1 { "1 day".into() } else { format!("{n} days") }
}

/// The first last day the terms allow for someone who asks today.
pub(super) fn earliest_end(life: &Life, today: NaiveDate, leaving: &LeavingTerms) -> NaiveDate {
    let notice = leaving.after(today + Duration::days(life.term_on(today).notice_days.into()));
    let first = life.commitment().map_or(notice, |c| c.max(notice));
    life.ends_on.map_or(first, |e| e.min(first))
}

/// What the days from a last day until the end of the commitment would cost.
fn left_of(life: &Life, last_day: NaiveDate) -> i64 {
    let Some(end) = life.commitment().filter(|c| *c > last_day) else { return 0 };
    due(life, last_day + Duration::days(1), end, 1).iter().map(|l| l.amount_minor).sum()
}

/// The first day of the month before.
fn month_before(day: NaiveDate) -> NaiveDate {
    day.with_day(1).unwrap_or(day) - Months::new(1)
}

/// Refuses a day that has passed when a bill of this membership was made after it, since that bill has settled the day.
async fn no_bill_since(db: &mut PgConnection, r: &Record, day: NaiveDate, field: &'static str) -> Result<()> {
    let made: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT max(greatest(d.created_at, k.created_at)) FROM billing.billed_days d LEFT JOIN billing.correction k ON k.billed_days_id = d.id WHERE d.membership_id = $1 AND d.last_day >= $2",
    )
    .bind(r.row.id)
    .bind(day)
    .fetch_one(db)
    .await?;
    match made.map(|at| store::today_in(&r.row.time_zone, at)).filter(|made| *made > day) {
        Some(made) => Err(Error::invalid(field, format!("These days are on the bill of {}. Choose a later day.", crate::documents::long(made)))),
        None => Ok(()),
    }
}

/// Works a request out against the terms, into a change that has everything decided.
pub(super) async fn work_out(db: &mut PgConnection, r: &Record, life: &Life, ask: &NewChange) -> Result<Worked> {
    let today = r.today;
    let on = ask.on.unwrap_or_else(|| today.max(life.starts_on));
    if on > today + Months::new(60) {
        return Err(Error::invalid("on", "Choose a day within the next five years."));
    }
    let term = life.term_on(on);
    let currency = &term.currency;
    let mut says = Vec::new();
    let mut says_if = |ok: bool, text: String| says.push(Says { ok, text });
    let (mut backdate, mut too_much) = (0, None);
    // One that was wrong and undone can be entered again for the days it was for.
    let back = month_before(today);
    let mut given = Given::default();
    let mut takes_effect = on;
    let mut listed = None;
    let holder = life.people_on(on).find(|p| p.role == "holder").map(|p| r.known(p.person_id));
    let what = match &ask.change {
        Wanted::Freeze { freeze_kind, until, fee_minor, paper_seen } => {
            // One that begins in the past still goes by the rules of today.
            let rules = Rules::of(db, r, term.plan_id, term.club_id, currency, on.max(today)).await?;
            let (name, rule) = (rules.name(freeze_kind)?.to_string(), rules.freeze(freeze_kind));
            if rule.is_none() {
                says_if(false, format!("{name} freezes are not offered for {} at this club.", term.plan));
            }
            backdate = rule.as_ref().map_or(0, |f| f.back_days);
            let extends = rule.as_ref().is_none_or(|f| f.extends_commitment);
            if until.is_some_and(|u| u < on) {
                return Err(Error::invalid("until", "The last day is before the first."));
            }
            let (asked, once) = rule.as_ref().map_or((0, false), |f| (f.fee_minor, f.fee_once));
            let fee = fee_minor.unwrap_or(asked);
            if fee < 0 {
                return Err(Error::invalid("fee_minor", "A fee cannot be below zero."));
            }
            if fee < asked {
                says_if(false, format!("The rule asks {} {}.", amount(asked, currency), if once { "once" } else { "for each month of a freeze" }));
            }
            let months = months_frozen(on, *until);
            given.minor = (asked - fee).max(0) * if once { 1 } else { months };
            // Not being there cannot cost more than being there. A plan that costs nothing has only what the rule asks.
            let price = life.price_on(on).max(life.base_on(on).map_or(0, |p| p.amount_minor));
            let month = match term.cadence {
                Cadence::Yearly => (price + 11) / 12,
                _ => price,
            };
            let most = match month {
                0 => asked,
                m if once => m.saturating_mul(months),
                m => m,
            };
            if fee > most {
                too_much = Some(if once {
                    format!("This freeze can cost {} at most, which is the price of the months it is for.", amount(most, currency))
                } else {
                    format!("A month of this freeze can cost {} at most, which is the price of a month.", amount(most, currency))
                });
            }
            if let Some(f) = &rule {
                let counted = rules.codes_that_count().into_iter().map(Into::into).collect();
                let standing = freezing::standing(db, r, life, counted).await?;
                given.days = standing.over(f, on, *until);
                for s in standing.says(f, on, *until) {
                    says_if(s.ok, s.text);
                }
                if let Some(paper) = &f.paper {
                    says_if(*paper_seen, format!("{}: {}.", paper, if *paper_seen { "seen" } else { "nobody has seen it yet" }));
                }
            }
            if extends && life.commitment().is_some_and(|c| c >= on) {
                says_if(true, "The days are added to the end of the commitment.".into());
            }
            What::Freeze {
                until: *until,
                code: freeze_kind.clone(),
                fee_minor: fee,
                once_on: (once && fee > 0).then(|| on.max(today)),
                extends,
                note: Some(if ask.reason.trim().is_empty() { name } else { ask.reason.trim().into() }),
            }
        }
        Wanted::Unfreeze => What::Unfreeze,
        Wanted::Cancel { last_day } | Wanted::BuyOut { last_day, .. } => {
            let buying = matches!(ask.change, Wanted::BuyOut { .. });
            let term = life.term_on(today);
            let leaving = Rules::of(db, r, term.plan_id, term.club_id, &term.currency, today).await?.leaving();
            let notice_end = leaving.after(today + Duration::days(term.notice_days.into()));
            let first = if buying { notice_end } else { earliest_end(life, today, &leaving) };
            let free = ask.reason_id.is_some_and(|id| leaving.free_for.contains(&id));
            let pending = today < life.starts_on;
            let last = last_day.unwrap_or(if pending { today } else { first });
            if last < today && !(buying && last >= back) {
                return Err(Error::invalid("last_day", "Choose today or a later day."));
            }
            if last < today {
                no_bill_since(db, r, last, "last_day").await?;
                backdate = (today - last).num_days();
                says_if(false, "That day has passed.".into());
            }
            takes_effect = last + Duration::days(1);
            if pending {
                takes_effect = today;
                says_if(true, "It has not started, so it is called off and nothing is owed.".into());
                if buying {
                    return Err(Error::conflict("It has not started. Cancel it instead, which costs nothing."));
                }
                What::Cancel { asked_on: today }
            } else {
                if life.ends_on.is_none_or(|e| e > last) {
                    given.days = (notice_end - last).num_days().max(0);
                }
                let whole = if leaving.ends_with_month { ", to the end of the month" } else { "" };
                if term.notice_days > 0 {
                    says_if(
                        last >= notice_end || life.ends_on.is_some_and(|e| e <= last),
                        format!("{} of notice{whole}, so not before {notice_end}.", days(term.notice_days.into())),
                    );
                } else if leaving.ends_with_month {
                    says_if(last >= notice_end || life.ends_on.is_some_and(|e| e <= last), format!("To the end of the month, so not before {notice_end}."));
                }
                let commitment = life.commitment().filter(|c| *c >= today);
                if buying {
                    let end = commitment
                        .filter(|c| *c > last)
                        .ok_or_else(|| Error::conflict("The commitment is over by then. Cancel it instead, which costs nothing."))?;
                    let (asked, how) = if free { (0, String::new()) } else { leaving.cost(life, last, currency) };
                    let Wanted::BuyOut { fee_minor, .. } = &ask.change else { unreachable!("matched above") };
                    let fee = fee_minor.unwrap_or(asked);
                    if fee < 0 {
                        return Err(Error::invalid("fee_minor", "A fee cannot be below zero."));
                    }
                    given.minor = (asked - fee).max(0);
                    let left = left_of(life, last);
                    if fee > left {
                        too_much = Some(format!("Leaving early can cost {} at most, which is what is left until {end}.", amount(left, currency)));
                    }
                    says_if(
                        fee >= asked,
                        if free {
                            format!("Leaving before {end} costs nothing for this reason.")
                        } else {
                            format!("Leaving before {end} costs {}. The rule asks {how}.", amount(asked, currency))
                        },
                    );
                    What::BuyOut { asked_on: today, fee_minor: fee }
                } else {
                    given.minor = if free { 0 } else { leaving.cost(life, last, currency).0 };
                    match commitment {
                        Some(end) if free && last < end => says_if(true, format!("Committed until {end}, and for this reason leaving before costs nothing.")),
                        Some(end) => says_if(last >= end, format!("Committed until {end}.")),
                        None => says_if(true, "No commitment left.".into()),
                    }
                    What::Cancel { asked_on: today }
                }
            }
        }
        Wanted::CoolOff => {
            takes_effect = today;
            let cooling = Rules::of(db, r, term.plan_id, term.club_id, currency, today).await?.leaving().cooling_days;
            let bought = match (r.row.how.as_deref(), r.row.began_at) {
                (Some("joined"), Some(at)) => store::today_in(&r.row.time_zone, at),
                _ => life.starts_on,
            };
            let until = bought + Duration::days(cooling);
            given.days = (today - until).num_days().max(0);
            says_if(today <= until, format!("Bought on {bought}. It can be taken back within {}, until {until}.", days(cooling)));
            What::CoolOff
        }
        Wanted::ChangePlan { plan_id, price, keep, code, .. } => {
            if *plan_id == term.plan_id {
                return Err(Error::invalid("plan_id", "It is already on this plan."));
            }
            let new = terms::of(db, *plan_id, term.club_id).await?;
            if new.currency != *currency {
                return Err(Error::conflict(format!("That plan is sold in {}, and this membership is paid in {currency}.", new.currency)));
            }
            let list = terms::price(db, *plan_id, term.club_id, holder, on, code.as_deref()).await?;
            let (amount_minor, why, note, approved_by, published) = match price {
                Some(p) => {
                    by_hand(db, p).await?;
                    (p.price_minor, p.price_reason.clone(), Some(ask.reason.clone()), p.approved_by, None)
                }
                None => (list.price_minor, list.reason().into(), list.note(), None, Some(list.published())),
            };
            listed = published.is_some().then_some(list);
            let now = life.commitment().filter(|c| *c >= on);
            if let Some(rule) = Rules::of(db, r, term.plan_id, term.club_id, currency, on.max(today)).await?.changing(*plan_id) {
                if rule.begins_with_month && on.day() != 1 {
                    says_if(false, format!("{}: a change begins on the first day of a month.", rule.rule));
                }
                if let Some(end) = now.filter(|_| rule.no_cheaper && new.cadence == term.cadence && amount_minor < life.price_on(on)) {
                    says_if(false, format!("{}: not to a cheaper plan before the commitment is over on {end}.", rule.rule));
                }
                if let Some(most) = rule.times_a_year {
                    let since = on - Months::new(12);
                    let before = r.changes.iter().filter(|c| c.state != "undone" && c.effective_on > since && c.effective_on <= on);
                    let done = before.filter(|c| matches!(c.details.0, What::ChangePlan { .. })).count() as i64 + 1;
                    says_if(done <= most, format!("{}: change {done} of the {most} allowed in twelve months.", rule.rule));
                }
            }
            let commitment = new.commitment_from(on);
            match (now, commitment) {
                (Some(old), Some(c)) if c > old => says_if(true, format!("The new plan has a commitment of {} months, until {c}.", new.commitment_months)),
                (None, Some(c)) => says_if(true, format!("The new plan has a commitment of {} months, until {c}.", new.commitment_months)),
                (Some(old), _) => says_if(true, format!("The commitment until {old} stays.")),
                (None, None) => {}
            }
            let keep = keep.as_ref().map(|k| k.iter().map(|p| r.written_as(life, on, *p)).collect());
            What::ChangePlan {
                from_plan: term.plan_id,
                term: Term { plan_id: *plan_id, plan: new.plan, cadence: new.cadence, covers: new.covers, notice_days: new.notice_days, ..term.clone() },
                amount_minor,
                reason: why,
                note,
                approved_by,
                commitment_ends_on: commitment,
                keep,
                published,
            }
        }
        Wanted::TransferClub { club_id, price_minor, take_price, .. } => {
            if *club_id == term.club_id {
                return Err(Error::invalid("club_id", "It is already at this club."));
            }
            let there = terms::of(db, term.plan_id, *club_id).await?;
            let fixed: Option<String> = sqlx::query_scalar(
                "SELECT a.currency::text FROM billing.split s JOIN billing.account a ON a.id = s.account_id
                 WHERE s.membership_id = $1 AND s.amount_minor IS NOT NULL AND a.currency <> $2 AND (s.ends_on IS NULL OR s.ends_on >= $3) LIMIT 1",
            )
            .bind(r.row.id)
            .bind(&there.currency)
            .bind(on)
            .fetch_optional(&mut *db)
            .await?;
            if let Some(agreed) = fixed {
                let text = format!(
                    "Someone pays a fixed amount in {agreed} for this membership, and that club bills in {}. End their part first, and add it again after the move.",
                    there.currency
                );
                return Err(Error::invalid("club_id", text));
            }
            let keeps = price_minor.is_none() && !take_price && there.currency == *currency;
            // A price by hand is still for a plan that is sold there.
            let list = if keeps { None } else { Some(terms::price(db, term.plan_id, *club_id, holder, on, None).await?) };
            let amount_minor = match (price_minor, &list) {
                (Some(p), _) if *p < 0 => return Err(Error::invalid("price_minor", "A price cannot be below zero.")),
                (Some(p), _) => *p,
                (None, Some(list)) => list.price_minor,
                (None, None) => life.base_on(on).map_or(0, |p| p.amount_minor),
            };
            listed = list.filter(|_| price_minor.is_none());
            let (payer,): (Uuid,) =
                sqlx::query_as("SELECT person_id FROM billing.account WHERE id = $1").bind(r.known(term.account_id)).fetch_one(&mut *db).await?;
            let account_id = account(db, payer, *club_id, &there.currency).await?;
            What::TransferClub {
                from_club: term.club_id,
                club_id: *club_id,
                account_id,
                currency: there.currency,
                amount_minor,
                published: listed.as_ref().map(PlanPrice::published),
            }
        }
        Wanted::TransferPerson { person_id, payer_id } => {
            person_name(db, *person_id, "person_id").await?;
            let holder = life.people_on(on).find(|p| p.role == "holder").map(|p| p.person_id).ok_or_else(|| Error::conflict("Nobody holds it on that day."))?;
            if r.known(holder) == *person_id {
                return Err(Error::invalid("person_id", "They already hold it."));
            }
            let (payer,): (Uuid,) =
                sqlx::query_as("SELECT person_id FROM billing.account WHERE id = $1").bind(r.known(term.account_id)).fetch_one(&mut *db).await?;
            let account_id = match payer_id {
                Some(p) => account(db, *p, term.club_id, currency).await?,
                None if payer == r.known(holder) => account(db, *person_id, term.club_id, currency).await?,
                None => term.account_id,
            };
            What::TransferPerson { from_person: holder, to_person: r.written_as(life, on, *person_id), account_id }
        }
        Wanted::ChangePayer { payer_id } => {
            person_name(db, *payer_id, "payer_id").await?;
            let account_id = account(db, *payer_id, term.club_id, currency).await?;
            if account_id == r.known(term.account_id) {
                return Err(Error::invalid("payer_id", "They already pay for it."));
            }
            What::ChangePayer { account_id }
        }
        Wanted::Extend { ends_on } => What::Extend { ends_on: *ends_on },
        Wanted::FreeDays { until } => What::FreeDays { until: *until },
        Wanted::Price { price, until } => {
            by_hand(db, price).await?;
            if until.is_none() && price.price_minor == life.price_on(on) {
                return Err(Error::invalid("price_minor", "That is what it costs already."));
            }
            What::Price {
                plan_id: term.plan_id,
                amount_minor: price.price_minor,
                reason: price.price_reason.clone(),
                note: Some(ask.reason.clone()),
                approved_by: price.approved_by,
                until: *until,
            }
        }
        Wanted::AddPerson { person_id } => {
            person_name(db, *person_id, "person_id").await?;
            says_if(true, format!("{} covers up to {} people.", term.plan, term.covers));
            if life.people_on(on).any(|p| r.known(p.person_id) == *person_id) {
                return Err(Error::invalid("person_id", "They are already covered."));
            }
            What::AddPerson { person_id: *person_id, role: "covered".into() }
        }
        Wanted::RemovePerson { person_id } => What::RemovePerson { person_id: r.written_as(life, on, *person_id) },
        Wanted::AddAddon { name, price_minor, cadence, until, while_frozen } => {
            let name = name.trim();
            if name.is_empty() || name.chars().count() > 100 {
                return Err(Error::invalid("name", "Give the extra a name of up to 100 characters."));
            }
            if *price_minor < 0 {
                return Err(Error::invalid("price_minor", "A price cannot be below zero."));
            }
            let cadence = Cadence::read(cadence).ok_or_else(|| Error::invalid("cadence", "It is paid once, monthly or yearly."))?;
            What::AddAddon { addon_id: Uuid::now_v7(), name: name.into(), amount_minor: *price_minor, cadence, until: *until, while_frozen: *while_frozen }
        }
        Wanted::EndAddon { addon_id } => What::EndAddon { addon_id: *addon_id },
        Wanted::StartShare { agreement_id } => {
            let holder =
                life.people_on(on).find(|p| p.role == "holder").map(|p| r.known(p.person_id)).ok_or_else(|| Error::conflict("Nobody holds it on that day."))?;
            agreement(db, *agreement_id, holder, term.plan_id, on).await?
        }
        Wanted::EndShare => What::EndShare,
    };
    if takes_effect < today - Duration::days(backdate) {
        let how_far = if backdate == 0 { "Choose today or a later day.".into() } else { format!("This kind may begin up to {} back.", days(backdate)) };
        if !matches!(ask.change, Wanted::Freeze { .. }) || on < back {
            return Err(Error::invalid("on", how_far));
        }
        no_bill_since(db, r, on, "on").await?;
        says.push(Says { ok: false, text: how_far });
    }
    if let Some(text) = &too_much {
        says.push(Says { ok: false, text: text.clone() });
    }
    // Nothing is given up by what the rules allow.
    if says.iter().all(|s| s.ok) {
        given = Given::default();
    }
    Ok(Worked { on: takes_effect, what, says, given, price: listed, too_much })
}

/// Refuses a published price that is not the one that was on the screen, also when a second person allows the change later.
pub(super) fn price_was_shown(p: &Prepared, ask: &NewChange) -> Result<()> {
    match (&p.worked.price, &ask.change) {
        (Some(price), Wanted::ChangePlan { shown, .. } | Wanted::TransferClub { shown, .. }) => price.was_shown(shown.as_ref()),
        _ => Ok(()),
    }
}

/// Tries a change with every other one, and says in full why it cannot be.
pub(super) fn fold(r: &Record, names: &Names, all: &[Change], new: Option<Uuid>) -> Result<Built> {
    let built = build(&r.start, all).map_err(|e| match r.changes.iter().find(|c| c.id == e.change).filter(|_| Some(e.change) != new) {
        Some(c) => {
            let (title, _) = describe(&c.details.0, r, names);
            Error::conflict(format!("\"{title}\" on {} would no longer work. {} Undo that one first.", c.effective_on, e.why))
        }
        None => Error::conflict(e.why),
    })?;
    match built.idle.iter().find(|i| Some(i.0) == new) {
        Some((_, why)) => Err(Error::conflict(why.clone())),
        None => Ok(built),
    }
}

pub(super) struct Prepared {
    pub record: Record,
    pub names: Names,
    pub before: Built,
    pub after: Built,
    pub id: Uuid,
    pub worked: Worked,
}

pub(super) fn may_touch(r: &Record) -> Result<()> {
    if r.state() == Standing::Ended {
        return Err(Error::conflict("This membership has ended. Sell a new one instead."));
    }
    Ok(())
}

/// Everything up to saving. The same steps make the preview and the change, so they cannot differ. `may` is the permission it takes.
pub(super) async fn prepare(db: &mut PgConnection, caller: &Caller, may: &str, id: Uuid, ask: &NewChange) -> Result<Prepared> {
    let record = store::open(db, id).await?;
    caller.need_of(may, record.row.club_id, "membership")?;
    match &ask.change {
        Wanted::TransferClub { club_id, .. } => caller.need_at(may, *club_id)?,
        Wanted::AddPerson { person_id } => named(db, caller, may, "person_id", *person_id).await?,
        Wanted::ChangePayer { payer_id } => named(db, caller, may, "payer_id", *payer_id).await?,
        Wanted::TransferPerson { person_id, payer_id } => {
            named(db, caller, may, "person_id", *person_id).await?;
            if let Some(payer) = payer_id {
                named(db, caller, may, "payer_id", *payer).await?;
            }
        }
        _ => {}
    }
    may_touch(&record)?;
    let before = record.built()?;
    let worked = work_out(db, &record, &before.life, ask).await?;
    let new_payer = match &worked.what {
        What::StartShare { company_id, .. } => Some(Payer::Company(*company_id)),
        What::ChangePayer { account_id } | What::TransferPerson { account_id, .. } => Some(Payer::Account(*account_id)),
        _ => None,
    };
    if let Some(payer) = new_payer {
        elsewhere::refuse(db, record.row.club_id, record.row.account_id, payer).await?;
    }
    explained(db, record, before, worked, ask, &caller.actor()).await
}

/// With the reason that was chosen, whose name stands where nothing else was written.
async fn explained(db: &mut PgConnection, record: Record, before: Built, worked: Worked, ask: &NewChange, actor: &Value) -> Result<Prepared> {
    let chosen = chosen(db, ask).await?;
    let text = match &chosen {
        Some((_, name)) if ask.reason.trim().is_empty() => name.as_str(),
        _ => &ask.reason,
    };
    let mut p = place(db, record, before, worked, text, actor).await?;
    if let (Some((id, name)), Some(made)) = (chosen, p.record.changes.last_mut()) {
        (made.reason_id, made.reason_name) = (Some(id), Some(name));
    }
    Ok(p)
}

/// Puts a change that is worked out among the others, and refuses it when it does not fit.
pub(super) async fn place(db: &mut PgConnection, mut record: Record, before: Built, worked: Worked, reason: &str, actor: &Value) -> Result<Prepared> {
    let id = Uuid::now_v7();
    record.changes.push(store::Stored {
        id,
        membership_id: record.row.id,
        number: record.changes.last().map_or(1, |c| c.number + 1),
        effective_on: worked.on,
        details: Stored(worked.what.clone()),
        reason: reason.into(),
        reason_id: None,
        reason_name: None,
        waived: worked.says.iter().any(|s| !s.ok),
        state: "scheduled".into(),
        made_by: actor.clone(),
        made_at: record.now,
        undone_by: None,
    });
    let names = Names::load(db, std::slice::from_ref(&record)).await?;
    let after = fold(&record, &names, &record.live_changes(), Some(id))?;
    Ok(Prepared { record, names, before, after, id, worked })
}

/// Makes a change as if it was asked for at another moment. The invented clubs get their past this way.
pub async fn make_at(tx: &mut PgConnection, actor: &Value, id: Uuid, ask: &NewChange, now: chrono::DateTime<chrono::Utc>) -> Result<Made> {
    let record = store::open_at(tx, id, now).await?;
    may_touch(&record)?;
    let before = record.built()?;
    let worked = work_out(tx, &record, &before.life, ask).await?;
    let p = explained(tx, record, before, worked, ask, actor).await?;
    save(tx, actor, &p, None).await
}

/// The link, when the club's current system decides about this membership and Harbor passes it on.
async fn passed_on(tx: &mut PgConnection, caller: &Caller, right: &str, id: Uuid) -> Result<Option<(Box<Link>, store::Row, Option<Uuid>)>> {
    let row = store::open(tx, id).await?.row;
    caller.need_of(right, row.club_id, "membership")?;
    let payer = connected::members::payer(tx, row.account_id).await?;
    Ok(connected::members::passed_on(tx, row.club_id, payer).await?.map(|link| (link, row, payer)))
}

/// What came of a change that somebody made alone.
pub(crate) struct Alone {
    pub effect: Effect,
    pub what: What,
    /// The day and the sum of the last bill, for a membership that ends.
    pub last_payment: Option<(NaiveDate, i64)>,
}

/// A change a member makes without staff, as far as the terms allow it. What would need a term set aside is refused in its words.
/// Nothing is saved without `keep`.
pub(crate) async fn alone(tx: &mut PgConnection, actor: &Value, id: Uuid, ask: &NewChange, keep: bool) -> Result<Alone> {
    let record = store::open(tx, id).await?;
    may_touch(&record)?;
    let before = record.built()?;
    let worked = work_out(tx, &record, &before.life, ask).await?;
    if let Some(no) = worked.says.iter().find(|s| !s.ok).map(|s| &s.text).or(worked.too_much.as_ref()) {
        return Err(Error::conflict(no.clone()));
    }
    let p = place(tx, record, before, worked, &ask.reason, actor).await?;
    let ahead = (ahead::of(tx, &p.record.known_as(&p.before.life)).await?, ahead::of(tx, &p.record.known_as(&p.after.life)).await?);
    let effect = effect::of(&p.record, &p.names, Some(&p.before), &p.after, &p.worked.what, p.worked.on, p.worked.says.clone(), ahead);
    let last_payment = ahead::last(tx, &p.record.known_as(&p.after.life)).await?;
    if keep {
        save(tx, actor, &p, None).await?;
    }
    Ok(Alone { effect, what: p.worked.what, last_payment })
}

/// What decides which changes a member is offered.
pub(crate) struct Offers {
    /// At the club.
    pub today: NaiveDate,
    pub started: bool,
    pub ends_on: Option<NaiveDate>,
    /// The first day of a freeze that is on now or planned.
    pub frozen: Option<NaiveDate>,
    /// The first last day for somebody who leaves today.
    pub first_last_day: NaiveDate,
    pub notice_days: u32,
    pub currency: String,
    /// The freeze the rules offer. Nothing when none is offered without staff.
    pub freeze: Option<FreezeWay>,
}

pub(crate) async fn offers(db: &mut PgConnection, id: Uuid) -> Result<Offers> {
    let record = store::open(db, id).await?;
    let (life, today) = (record.built()?.life, record.today);
    let term = life.term_on(today);
    let leaving = Rules::of(db, &record, term.plan_id, term.club_id, &term.currency, today).await?.leaving();
    Ok(Offers {
        today,
        started: life.starts_on <= today,
        ends_on: life.ends_on,
        frozen: life.freezes.iter().find(|f| f.to.is_none_or(|to| to >= today)).map(|f| f.from),
        first_last_day: earliest_end(&life, today, &leaving),
        notice_days: term.notice_days,
        currency: term.currency.clone(),
        freeze: freezing::by_themselves(db, &record, &life).await?,
    })
}

/// Whether somebody else's card is charged after this than by the life it is held against. Moving club keeps the payer.
pub(super) fn other_payer(r: &Record, life: &Life, on: NaiveDate, what: &What) -> bool {
    match what {
        What::ChangePayer { .. } => true,
        What::TransferPerson { account_id, .. } => r.known(*account_id) != r.known(life.term_on(on).account_id),
        _ => false,
    }
}

/// Who would be charged at the club a membership moves to, and has stored nothing there. A card is never taken along, since the payer
/// allowed only the club they gave it to.
async fn no_way_to_pay(db: &mut PgConnection, caller: &Caller, p: &Prepared) -> Result<Option<String>> {
    let What::TransferClub { club_id, account_id, currency, .. } = &p.worked.what else { return Ok(None) };
    let rows: Vec<(String, bool)> = sqlx::query_as(
        "SELECT p.first_name || ' ' || p.last_name, bool_or(x.own) FROM (
           SELECT person_id, true AS own FROM billing.account WHERE id = $1
           UNION ALL SELECT a.person_id, false FROM billing.split s JOIN billing.account a ON a.id = s.account_id WHERE s.membership_id = $2 AND (s.ends_on IS NULL OR s.ends_on >= $3)) x
         JOIN people.person p ON p.id = x.person_id LEFT JOIN billing.account h ON h.person_id = p.id AND h.club_id = $4 AND h.currency = $5
         WHERE coalesce(h.collect, 'charge') <> 'invoice'
           AND NOT EXISTS (SELECT 1 FROM billing.payment_method m WHERE m.account_id = h.id AND m.is_default AND billing.usable(m, platform.today($4)))
         GROUP BY p.id ORDER BY bool_or(x.own) DESC, lower(p.last_name), lower(p.first_name), p.id",
    )
    .bind(p.record.known(*account_id))
    .bind(p.record.row.id)
    .bind(p.worked.on)
    .bind(club_id)
    .bind(currency)
    .fetch_all(&mut *db)
    .await?;
    // Who else pays is for those who may see the bills.
    let sees = caller.need_at("accounts.read", p.record.row.club_id).is_ok();
    let mut names: Vec<String> = rows.iter().filter(|r| r.1 || sees).map(|r| r.0.clone()).collect();
    let others = rows.len() - names.len();
    if others > 0 {
        names.push(if others == 1 { "another payer".into() } else { format!("{others} other payers") });
    }
    let Some(last) = names.pop() else { return Ok(None) };
    let club: String = sqlx::query_scalar("SELECT name FROM platform.club WHERE id = $1").bind(club_id).fetch_one(db).await?;
    let mut who = if names.is_empty() { last } else { format!("{} and {last}", names.join(", ")) };
    if let Some(first) = who.get(..1).map(str::to_uppercase) {
        who.replace_range(..1, &first);
    }
    let (have, bills) = if rows.len() == 1 { ("has", "Their bill waits") } else { ("have", "Their bills wait") };
    Ok(Some(format!("{who} {have} no way to pay at {club}. {bills} until they add one.")))
}

/// See exactly what a change would do. Nothing is saved.
#[utoipa::path(post, path = "/v1/memberships/{id}/changes/preview", operation_id = "previewMembershipChange", tag = "Memberships", params(("id" = Uuid, Path)), request_body = NewChange,
    responses((status = 200, body = Effect), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, body: Sent<NewChange>) -> Result<Json<Effect>> {
    caller.need_any(&["memberships.read"])?;
    let Json(body) = body?;
    // Dropped at the end, with anything it had to make on the way.
    let mut tx = app.pool.begin().await?;
    let mut p = prepare(&mut tx, &caller, "memberships.read", id, &body).await?;
    let mut current_system = None;
    if let Some((link, row, payer)) = passed_on(&mut tx, &caller, "memberships.read", id).await? {
        // What cannot be asked for there is said now. Its terms count, and nobody here knows them for certain.
        connected::members::change(&mut tx, &link, &row, payer, &body, &caller.actor(), None).await?;
        current_system = Some(connected::members::may_charge(&link, &body));
        p.worked.says = vec![Says { ok: true, text: "What you see here is worked out from Harbor's copy.".into() }];
    }
    let ahead = (ahead::of(&mut tx, &p.record.known_as(&p.before.life)).await?, ahead::of(&mut tx, &p.record.known_as(&p.after.life)).await?);
    let no_way_to_pay = no_way_to_pay(&mut tx, &caller, &p).await?;
    let second_person = exceptions::needs_two(&mut tx, p.record.row.club_id, p.record.today, p.worked.given, &p.record.row.currency).await?;
    let effect = effect::of(&p.record, &p.names, Some(&p.before), &p.after, &p.worked.what, p.worked.on, p.worked.says, ahead);
    // Where another system decides, no second person here has a say, and no bill of Harbor waits.
    let (second_person, no_way_to_pay) = if current_system.is_some() { (None, None) } else { (second_person, no_way_to_pay) };
    Ok(Json(Effect { second_person, plan_price: p.worked.price, no_way_to_pay, current_system, ..effect }))
}

/// Make or schedule a change. Freezing takes `memberships.sell`, any other change or a fee set by hand `memberships.write`, and `waive` also `memberships.except`. Needs `If-Match` with the version its preview gave. Only a person can.
#[utoipa::path(post, path = "/v1/memberships/{id}/changes", operation_id = "changeMembership", tag = "Memberships", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = NewChange,
    responses((status = 201, body = Made), (status = 202, description = "It waits for a second person, or the club's current system was asked and its answer is not here yet", body = NotYet),
        (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn make(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<NewChange>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&[SELL, WRITE])?;
    let Json(mut body) = body?;
    caller.need_any(&[body.change.right()])?;
    let expected = change::expected_version(&headers)?;
    if body.reason_id.is_none() || !body.reason.trim().is_empty() {
        body.reason = reason(&body.reason)?;
    }
    let mut change = reply::begin!(&app, &caller, &headers, &body, &format!("POST /v1/memberships/{id}/changes {expected}"));
    let tx = &mut change.tx;
    if let Some((link, row, payer)) = passed_on(tx, &caller, body.change.right(), id).await? {
        if row.version != expected {
            return Err(Error::stale());
        }
        let asked = connected::members::change(tx, &link, &row, payer, &body, &caller.actor(), None).await?;
        return reply::finish(&app, change, &[asked]).await;
    }
    let p = prepare(tx, &caller, body.change.right(), id, &body).await?;
    if other_payer(&p.record, &p.before.life, p.worked.on, &p.worked.what) {
        caller.proved_person()?;
    }
    if p.record.row.version != expected {
        return Err(Error::stale());
    }
    if let Some(text) = p.worked.too_much.as_ref().filter(|_| !body.waive) {
        return Err(Error::invalid("fee_minor", text.clone()));
    }
    if let Some(no) = p.worked.says.iter().find(|s| !s.ok).filter(|_| !body.waive) {
        return Err(Error::Told(Box::new(Problem {
            kind: "terms".into(),
            status: 409,
            detail: no.text.clone(),
            field: Some("waive".into()),
            blocked_by: None,
        })));
    }
    price_was_shown(&p, &body)?;
    let (status, made) = if p.worked.says.iter().any(|s| !s.ok) {
        exceptions::keep(tx, &caller, &p, &body).await?
    } else {
        (StatusCode::CREATED, save(tx, &caller.actor(), &p, None).await?)
    };
    let answer = Answer::new(status, made.version, &made)?;
    change.finish(&app, answer).await
}

#[derive(Serialize, ToSchema)]
pub struct Made {
    /// The change, which can be undone until its day has passed.
    pub id: Uuid,
    pub membership_id: Uuid,
    /// The membership's version now.
    pub version: i32,
    pub on: NaiveDate,
    /// `done` when it is in effect already, else `scheduled`. `waiting` when a second person has to agree first: nothing
    /// is changed then, and `id` is the one of the exception.
    pub state: String,
    pub title: String,
    pub text: String,
}

/// A change that is not made yet.
#[derive(Serialize, ToSchema)]
#[serde(untagged)]
#[schema(as = ChangeNotYet)]
pub enum NotYet {
    Waits(Made),
    Asked(Box<SentRequest>),
}

pub(super) fn holder(r: &Record, life: &Life) -> Option<Uuid> {
    life.people.iter().rev().find(|p| p.role == "holder").or(life.people.first()).map(|p| r.known(p.person_id))
}

fn facts(r: &Record, life: &Life, day: NaiveDate) -> Value {
    let day = day.max(life.starts_on);
    json!({ "state": life.state_on(day).text(), "plan": life.term_on(day).plan, "ends_on": life.ends_on, "price_minor": life.price_on(day), "currency": r.row.currency })
}

/// Writes a prepared change with its rows, its audit entry and its event.
pub(super) async fn save(tx: &mut PgConnection, actor: &Value, p: &Prepared, increase: Option<Uuid>) -> Result<Made> {
    let (r, on) = (&p.record, p.worked.on);
    let stored = r.changes.last().ok_or_else(|| Error::Broken(anyhow::anyhow!("a prepared change is missing")))?;
    let kind = p.worked.what.kind();
    let state = if on <= r.today { "done" } else { "scheduled" };
    store::keep_start(tx, r, actor).await?;
    sqlx::query(
        "INSERT INTO memberships.membership_change (id, membership_id, number, kind, effective_on, details, reason, reason_id, waived, state, increase_id, made_by, made_at, settled_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, CASE WHEN $10 = 'done' THEN now() END)",
    )
    .bind(p.id)
    .bind(r.row.id)
    .bind(stored.number)
    .bind(kind)
    .bind(on)
    .bind(&stored.details)
    .bind(&stored.reason)
    .bind(stored.reason_id)
    .bind(stored.waived)
    .bind(state)
    .bind(increase)
    .bind(actor)
    .bind(stored.made_at)
    .execute(&mut *tx)
    .await?;
    let version = rewrite(tx, r, &p.after, &[p.id]).await?;
    if may_open(&p.before.life, &p.after.life, r.today) {
        opened(tx, &r.known_as(&p.after.life)).await?;
    }
    let (title, text) = describe(&p.worked.what, r, &p.names);
    let person = holder(r, &p.after.life);
    let mut after = facts(r, &p.after.life, on);
    after["change"] = json!(kind);
    after["on"] = json!(on);
    // Activity is read by more people than memberships are, and somebody's health is not for them.
    let health: Option<bool> =
        sqlx::query_scalar("SELECT about_health FROM memberships.reason WHERE id = $1").bind(stored.reason_id).fetch_optional(&mut *tx).await?;
    after["reason"] = json!(if health == Some(true) { "It is on the membership." } else { &stored.reason });
    after["says"] = json!(text);
    if let Some(price) = &p.worked.price {
        after["price_versions"] = json!(price.versions);
    }
    audit(tx, actor, "membership.changed", ("membership", r.row.id), person, Some(facts(r, &p.before.life, on)), Some(after)).await?;
    event(
        tx,
        actor,
        "membership.change_made",
        ("membership", r.row.id),
        version,
        json!({ "change_id": p.id, "kind": kind, "effective_on": on, "state": state }),
    )
    .await?;
    if state == "done" {
        event(tx, actor, "membership.change_applied", ("membership", r.row.id), version, json!({ "change_id": p.id, "kind": kind, "effective_on": on }))
            .await?;
    }
    tell_state(tx, actor, r, &p.after.life, version).await?;
    Ok(Made { id: p.id, membership_id: r.row.id, version, on, state: state.into(), title, text })
}

/// The rows as they are today, by these changes.
/// `now` are the changes that are written down as done with this, when their day has come. Any other
/// one whose day has come still waits for the daily job, so that day has to stay the next one.
pub(super) async fn rewrite(tx: &mut PgConnection, r: &Record, built: &Built, now: &[Uuid]) -> Result<i32> {
    let waits = |c: &&store::Stored| c.state == "scheduled" && (c.effective_on > r.today || !now.contains(&c.id));
    let ahead = r.changes.iter().filter(waits).map(|c| c.effective_on).min();
    store::write(tx, r.row.id, &r.current(built.life.clone()), ahead, r.today).await
}

pub(super) async fn tell_state(tx: &mut PgConnection, actor: &Value, r: &Record, life: &Life, version: i32) -> Result<()> {
    let now = life.state_on(r.today).text();
    if now != r.row.state {
        event(tx, actor, "membership.state_changed", ("membership", r.row.id), version, json!({ "from": r.row.state, "to": now, "on": r.today })).await?;
    }
    Ok(())
}

/// Whether a change can still be taken back: before its day, or on the day it was made. What `on_no_bill` finds can be until it is on a bill.
pub(super) fn can_undo(r: &Record, c: &store::Stored, on_no_bill: &HashSet<Uuid>) -> bool {
    (c.state == "scheduled" && c.effective_on > r.today)
        || (c.state == "done" && store::today_in(&r.row.time_zone, c.made_at) == r.today)
        || on_no_bill.contains(&c.id)
}

/// The new prices, extras, freezes with a fee and early ends of these memberships that no bill has. Days that were billed
/// before a price was typed were billed without it, so they do not count.
pub(super) async fn on_no_bill(db: &mut PgConnection, memberships: &[Uuid]) -> Result<HashSet<Uuid>> {
    let found: Vec<Uuid> = sqlx::query_scalar(
        "SELECT c.id FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id
         WHERE c.membership_id = ANY($1) AND c.state IN ('scheduled', 'done') AND (c.kind IN ('price', 'add_addon', 'buy_out') OR c.kind = 'freeze' AND (c.details ->> 'fee_minor')::bigint > 0)
           AND c.effective_on >= coalesce(billing.harbor_from(m.id), '-infinity')
           AND CASE c.kind WHEN 'buy_out' THEN NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = 'once:' || c.id)
             WHEN 'add_addon' THEN NOT EXISTS (SELECT 1 FROM billing.billed_days d WHERE d.membership_id = m.id AND d.addon_id = (c.details ->> 'addon_id')::uuid)
             ELSE NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = 'once:' || c.id)
               AND NOT EXISTS (SELECT 1 FROM billing.billed_days d WHERE d.membership_id = m.id AND d.addon_id IS NULL AND d.last_day >= c.effective_on
                 AND (d.created_at > c.made_at OR EXISTS (SELECT 1 FROM billing.correction k WHERE k.billed_days_id = d.id AND k.created_at > c.made_at)))
               AND (m.billed_through IS NULL OR m.billed_through < c.effective_on OR EXISTS (SELECT 1 FROM billing.billed_days d
                 WHERE d.membership_id = m.id AND d.addon_id IS NULL AND d.billed_by = 'harbor' AND c.effective_on BETWEEN d.first_day AND d.last_day)) END",
    )
    .bind(memberships)
    .fetch_all(db)
    .await?;
    Ok(found.into_iter().collect())
}

struct Undo {
    record: Record,
    names: Names,
    undone: store::Stored,
    before: Built,
    after: Built,
}

/// A membership as it is without one of its changes. Nothing is written. Without a version somebody only looks.
async fn without(db: &mut PgConnection, caller: &Caller, id: Uuid, expected: Option<i32>) -> Result<Undo> {
    let found: Option<(Uuid,)> =
        sqlx::query_as("SELECT membership_id FROM memberships.membership_change WHERE id = $1").bind(id).fetch_optional(&mut *db).await?;
    let (membership,) = found.ok_or_else(|| Error::not_found("change"))?;
    let mut r = store::open(db, membership).await?;
    let at = r.changes.iter().position(|c| c.id == id).ok_or_else(|| Error::not_found("change"))?;
    let undone = r.changes[at].clone();
    let may = if expected.is_some() { right_to_undo(&undone.details.0) } else { "memberships.read" };
    caller.need_of(may, r.row.club_id, "change")?;
    if expected.is_some_and(|v| v != r.row.version) {
        return Err(Error::stale());
    }
    if undone.state == "undone" {
        return Err(Error::conflict("This was undone already."));
    }
    if matches!(undone.details.0, What::BuyOut { .. } | What::Freeze { once_on: Some(_), .. }) {
        let billed: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = 'once:' || $1)").bind(id).fetch_one(&mut *db).await?;
        if billed {
            return Err(Error::conflict(
                "Its cost is on a bill already, so it cannot be undone. Give it back on the bill, and make a new change for the days.",
            ));
        }
    }
    if !can_undo(&r, &undone, &on_no_bill(db, &[membership]).await?) {
        return Err(Error::conflict(format!("This took effect on {} and is part of the record now. Make a new change instead.", undone.effective_on)));
    }
    let names = Names::load(db, std::slice::from_ref(&r)).await?;
    let before = r.built()?;
    r.changes[at].state = "undone".into();
    let after = fold(&r, &names, &r.live_changes(), None)?;
    Ok(Undo { record: r, names, undone, before, after })
}

/// How a membership goes on once a change is undone.
#[derive(Serialize, ToSchema)]
pub struct Undoing {
    pub currency: String,
    pub outlook: effect::Outlook,
}

/// What undoing a change would do. Nothing is saved.
#[utoipa::path(get, path = "/v1/membership-changes/{id}/undo", operation_id = "previewUndo", tag = "Memberships", params(("id" = Uuid, Path)),
    responses((status = 200, body = Undoing), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn undoing(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Undoing>> {
    caller.need_any(&["memberships.read"])?;
    let mut tx = app.pool.begin().await?;
    let Undo { record: r, after, .. } = without(&mut tx, &caller, id, None).await?;
    let next = ahead::of(&mut tx, &r.known_as(&after.life)).await?.next;
    Ok(Json(Undoing { currency: r.row.currency.clone(), outlook: effect::outlook(&r.current(after.life), r.today, next) }))
}

/// Undo a change that has not taken effect yet, one made today, or a price or extra that is on no bill yet. Needs `If-Match` with the membership's version. Only a person can.
#[utoipa::path(post, path = "/v1/membership-changes/{id}/undo", operation_id = "undoMembershipChange", tag = "Memberships", params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = Made), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn undo(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&[SELL, WRITE])?;
    let expected = change::expected_version(&headers)?;
    let mut change = match change::begin(&app, &caller, &headers, &json!({}), &format!("POST /v1/membership-changes/{id}/undo {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let Undo { record: r, names, undone, before, after } = without(tx, &caller, id, Some(expected)).await?;
    if other_payer(&r, &after.life, undone.effective_on, &undone.details.0) {
        caller.proved_person()?;
    }
    let actor = caller.actor();
    sqlx::query("UPDATE memberships.membership_change SET state = 'undone', undone_at = now(), undone_by = $2 WHERE id = $1")
        .bind(id)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let version = rewrite(tx, &r, &after, &[]).await?;
    if may_open(&before.life, &after.life, r.today) {
        opened(tx, &r.known_as(&after.life)).await?;
    }
    let (title, text) = describe(&undone.details.0, &r, &names);
    let kind = undone.details.0.kind();
    let mut now = facts(&r, &after.life, undone.effective_on);
    now["change"] = json!(kind);
    now["on"] = json!(undone.effective_on);
    now["says"] = json!(text);
    audit(
        tx,
        &actor,
        "membership.change_undone",
        ("membership", r.row.id),
        holder(&r, &after.life),
        Some(facts(&r, &before.life, undone.effective_on)),
        Some(now),
    )
    .await?;
    event(
        tx,
        &actor,
        "membership.change_undone",
        ("membership", r.row.id),
        version,
        json!({ "change_id": id, "kind": kind, "effective_on": undone.effective_on }),
    )
    .await?;
    tell_state(tx, &actor, &r, &after.life, version).await?;
    let made = Made { id, membership_id: r.row.id, version, on: undone.effective_on, state: "undone".into(), title, text };
    let answer = Answer::new(StatusCode::OK, version, &made)?;
    change.finish(&app, answer).await
}

/// Stops a company's part of a membership, when the agreement or the job ends.
pub(crate) async fn end_share(tx: &mut PgConnection, actor: &Value, membership: Uuid, on: NaiveDate, reason: &str) -> Result<()> {
    let r = store::open(tx, membership).await?;
    let before = r.built()?;
    let on = on.max(r.today);
    if r.state() == Standing::Ended || before.life.share_on(on).is_none() || before.life.state_on(on) == Standing::Ended {
        return Ok(());
    }
    let p =
        place(tx, r, before, Worked { on, what: What::EndShare, says: vec![], given: Given::default(), price: None, too_much: None }, reason, actor).await?;
    save(tx, actor, &p, None).await?;
    Ok(())
}
