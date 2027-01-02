//! The changes a member makes to a membership without staff, in the words a member reads. What is possible is decided by
//! `memberships::alone`, so nothing here is looser than what staff are held to.

use chrono::{Duration, NaiveDate};
use harbor_core::membership::{Cadence, What};
use harbor_core::money;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::parts::*;
use crate::auth;
use crate::documents::long;
use crate::error::{Error, Result};
use crate::memberships::alone::{self, Offers, PlanWay, Ready, Stands};
use crate::memberships::changes::{NewChange, Wanted};
use crate::memberships::freezing::FreezeWay;
use crate::messages::facts;
use crate::signing;

/// The freeze anybody can ask for, without a document or a reason.
pub(crate) const ORDINARY: &str = "ordinary";
/// How long one can be when no rule limits it.
const A_YEAR: i64 = 365;

/// Days and sums as the page gets them, which writes them the way the reader does, or in full for a message.
struct Written {
    currency: String,
    in_full: bool,
}

impl Written {
    fn day(&self, day: NaiveDate) -> String {
        if self.in_full { long(day) } else { day.to_string() }
    }
    fn sum(&self, minor: i64) -> String {
        if self.in_full { facts::money(minor, &self.currency) } else { format!("{} {}", money::format(minor, &self.currency), self.currency) }
    }
}

fn every(cadence: Cadence) -> &'static str {
    match cadence {
        Cadence::Monthly => " a month",
        Cadence::Yearly => " a year",
        Cadence::Once => "",
    }
}

fn names(all: &[String]) -> String {
    facts::names(all.to_vec()).unwrap_or_default()
}

/// What it does: the days, who it is about, what it costs and what is lost.
fn says(s: &Stands, w: &Written) -> Vec<String> {
    let mut out = Vec::new();
    let day_before = s.on - Duration::days(1);
    match &s.what {
        What::Freeze { until, fee_minor, once_on, extends, .. } => {
            let until = until.map_or(String::new(), |u| format!(" to {}", w.day(u)));
            out.push(format!("Frozen from {}{until}.", w.day(s.on)));
            if *fee_minor > 0 {
                out.push(format!("The freeze costs {}{}.", w.sum(*fee_minor), if once_on.is_some() { "" } else { " a month" }));
            }
            for_everyone(s, &mut out);
            if let Some(end) = s.after.commitment().filter(|c| *extends && Some(*c) != s.before.commitment()) {
                out.push(format!("Your minimum term gets longer by the same time, until {}.", w.day(end)));
            }
        }
        What::Unfreeze => out.push(format!("The freeze is over, and your membership goes on from {}.", w.day(s.on))),
        What::Cancel { .. } | What::BuyOut { .. } => {
            out.push(format!("Your last day is {}.", w.day(day_before)));
            if let What::BuyOut { fee_minor, .. } = &s.what {
                out.push(match fee_minor {
                    0 => "Leaving before your minimum term is over costs nothing.".into(),
                    fee => format!("Leaving before your minimum term is over costs {}. It is on your next bill.", w.sum(*fee)),
                });
            }
            for_everyone(s, &mut out);
        }
        What::ChangePlan { term, amount_minor, published, .. } => {
            let first = published.iter().flat_map(|p| &p.at_first).next();
            let price = format!("{}{}", w.sum(*amount_minor), every(term.cadence));
            out.push(format!("You are on {} from {}.", term.plan, w.day(s.on)));
            out.push(match first.and_then(|f| Some((f.amount_minor + amount_minor, f.to?))) {
                Some((less, until)) => format!("It costs {}{} until {}, and {price} after that.", w.sum(less), every(term.cadence), w.day(until)),
                None => format!("It costs {price}."),
            });
            if let Some(end) = s.after.commitment().filter(|c| *c >= s.on) {
                let what = if s.before.commitment() == Some(end) { "Your minimum term stays" } else { "Your minimum term is now" };
                out.push(format!("{what} until {}.", w.day(end)));
            }
            let notice = s.after.term_on(s.on).notice_days;
            if notice != s.before.term_on(day_before.max(s.before.starts_on)).notice_days {
                out.push(match notice {
                    0 => "To leave it you need no notice.".into(),
                    1 => "To leave it you say so 1 day ahead.".into(),
                    n => format!("To leave it you say so {n} days ahead."),
                });
            }
        }
        _ => {}
    }
    out.extend(s.lost.iter().filter(|_| !matches!(s.what, What::Freeze { .. } | What::Unfreeze)).map(|l| in_words(l, w)));
    pays(s, w, &mut out);
    out
}

fn for_everyone(s: &Stands, out: &mut Vec<String>) {
    if s.people.len() > 1 {
        out.push(format!("This is for everyone on the membership: {}.", names(&s.people)));
    }
}

/// Taking a change back, told by what goes on.
fn says_back(s: &Stands, w: &Written) -> Vec<String> {
    let mut out = vec![match &s.what {
        What::Cancel { .. } | What::BuyOut { .. } => "Your membership goes on, and no last day is planned.".into(),
        What::ChangePlan { .. } => format!("You stay on {}.", s.after.term_on(s.on).plan),
        What::Unfreeze => match s.after.freeze_on(s.on).and_then(|f| f.to) {
            Some(to) => format!("The freeze goes on until {}.", w.day(to)),
            None => "The freeze goes on.".into(),
        },
        _ => "The freeze is called off, and your membership goes on.".into(),
    }];
    if let Some(ends) = s.after.ends_on {
        out[0] = format!("Your last day is {} again.", w.day(ends));
    }
    pays(s, w, &mut out);
    out
}

fn pays(s: &Stands, w: &Written, out: &mut Vec<String>) {
    let last = s.last_payment.map(|(on, amount)| format!("Your last payment is {} on {}.", w.sum(amount), w.day(on)));
    // It belongs to the payment that is said right before it.
    let off = (s.paid_ahead_minor > 0).then(|| format!("It already takes off {} that you paid ahead.", w.sum(s.paid_ahead_minor)));
    match &s.next_payment {
        Some(p) if p.amount_minor == 0 => {
            out.push(format!("There is nothing to pay on {}.", w.day(p.on)));
            out.extend(last);
        }
        Some(p) => {
            if s.last_payment.is_none_or(|(on, _)| on != p.on) {
                out.push(format!("Your next payment is {} on {}.", w.sum(p.amount_minor), w.day(p.on)));
                out.extend(off);
                out.extend(last);
            } else {
                out.extend(last);
                out.extend(off);
            }
        }
        None => out.push("There is nothing more to pay.".into()),
    }
    match s.paid_ahead_minor {
        0 => {}
        less if less > 0 && s.next_payment.as_ref().is_some_and(|p| p.amount_minor == 0) => {
            out.push(format!("{} that you have paid ahead comes off your bills.", w.sum(less)))
        }
        less if less > 0 && s.next_payment.is_some() => {}
        less if less > 0 => out.push(format!("{} that you have paid ahead stays with the club as your credit.", w.sum(less))),
        more => out.push(format!("That includes {} more for days that were on a bill before.", w.sum(-more))),
    }
    if s.owes_minor > 0 {
        out.push(format!("You still owe {} from before.", w.sum(s.owes_minor)));
    }
}

/// Sentences that are shared with the pages of staff have their days written like 2027-01-31, and their sums like 12.00 USD.
fn in_words(text: &str, w: &Written) -> String {
    if !w.in_full {
        return text.into();
    }
    let mut out: Vec<String> = Vec::new();
    for word in text.split(' ') {
        let bare = word.trim_end_matches(['.', ',']);
        let rest = &word[bare.len()..];
        if let Ok(day) = bare.parse::<NaiveDate>() {
            out.push(format!("{}{rest}", long(day)));
        } else if bare == w.currency && out.last().is_some_and(|n| n.ends_with(|c: char| c.is_ascii_digit())) {
            let sum = out.pop().unwrap_or_default();
            let read = money::parse(&sum.replace(',', ""), &w.currency).ok();
            out.push(read.map_or(format!("{sum} {word}"), |minor| format!("{}{rest}", facts::money(minor, &w.currency))));
        } else {
            out.push(word.into());
        }
    }
    out.join(" ")
}

pub async fn contact(db: &mut PgConnection, club: Uuid) -> Result<ClubContact> {
    let sql = "SELECT c.name, r.phone, r.postal AS address FROM platform.club c LEFT JOIN messages.club_rule r ON r.club_id = c.id WHERE c.id = $1";
    Ok(sqlx::query_as(sql).bind(club).fetch_one(db).await?)
}

fn cost(minor: i64, currency: &str) -> Option<Money> {
    (minor > 0).then(|| Money { amount_minor: minor, currency: currency.into() })
}

fn freeze(way: FreezeWay, late_minor: i64, currency: &str) -> FreezeOption {
    let long = |last: NaiveDate| ((last - way.on).num_days() + 1).clamp(1, A_YEAR) as i32;
    let least = long(way.shortest);
    FreezeOption {
        first_day: way.first_day,
        least_days: least,
        most_days: way.longest.map_or(A_YEAR as i32, long).max(least),
        fee: cost(way.terms.fee_minor, currency),
        fee_once: way.terms.fee_once,
        days_left: way.days_left.map(|n| n as i32),
        times_left: way.times_left.map(|n| n as i32),
        ask_desk: way.terms.desk_only || way.terms.paper.is_some(),
        needs_document: way.terms.paper,
        pay_first: cost(if way.terms.not_while_owing { late_minor } else { 0 }, currency),
        no: way.no,
        kind: way.terms.code,
        name: way.terms.name,
    }
}

fn plan(way: PlanWay) -> PlanOption {
    let money = |amount_minor| Money { amount_minor, currency: way.price.currency.clone() };
    let first = way.price.at_first.first();
    PlanOption {
        plan_id: way.id,
        from: way.on,
        price: money(way.price.price_minor),
        first_price: first.map(|f| money(f.price_minor)),
        first_price_until: first.map(|f| f.until),
        billing_cadence: way.terms.cadence.text().into(),
        commitment_months: (way.terms.commitment_months > 0).then_some(way.terms.commitment_months as i32),
        people_covered: way.terms.covers as i32,
        name: way.terms.plan,
    }
}

const ASK: &str = "please talk to the front desk";

pub async fn options(db: &mut PgConnection, member: Uuid, id: Uuid, on: Option<NaiveDate>) -> Result<ChangeOptions> {
    let o = alone::offers(db, id, member, on, false).await?;
    let club = contact(db, o.club_id).await?;
    let take_back: Vec<TakeBackOption> = o
        .back
        .iter()
        .map(|b| TakeBackOption {
            change_id: b.change_id,
            kind: if matches!(b.what, What::BuyOut { .. }) { "cancel".into() } else { b.what.kind().into() },
            on: if matches!(b.what, What::Cancel { .. } | What::BuyOut { .. }) { b.on - Duration::days(1) } else { b.on },
            plan: if let What::ChangePlan { term, .. } = &b.what { Some(term.plan.clone()) } else { None },
        })
        .collect();
    let mut out = ChangeOptions { take_back, club, ..Default::default() };
    if let Some(ends) = o.ends_on {
        let own = out.take_back.iter().any(|b| b.kind == "cancel");
        out.note = (!own).then(|| format!("This membership ends on {ends}. To keep it, {ASK}."));
        return Ok(out);
    }
    if o.starts_on > o.today {
        out.note = Some(format!("This membership begins on {}. To change it before that, {ASK}.", o.starts_on));
        return Ok(out);
    }
    match o.frozen {
        Some((from, until, first_day)) if from <= o.today && until.is_none_or(|u| u >= first_day) => {
            out.unfreeze = Some(UnfreezeOption { frozen_from: from, frozen_until: until, first_day });
        }
        Some(_) => {
            if !out.take_back.iter().any(|b| b.kind == "freeze") {
                out.note = Some(format!("To change this freeze, {ASK}."));
            }
        }
        None => {
            out.freezes = o.freezes.into_iter().map(|w| freeze(w, o.late_minor, &o.currency)).collect();
            out.freeze = out.freezes.iter().find(|f| f.kind == ORDINARY && !f.ask_desk && f.no.is_none()).cloned();
            if out.freezes.is_empty() {
                out.note = Some(format!("{} can't be frozen.", o.plan));
            }
        }
    }
    out.plans = o.plans.into_iter().map(plan).collect();
    out.plans_note = o.no_plans.or_else(|| o.plans_at_desk.then(|| format!("To change to another plan, {ASK}.")));
    out.cancel = Some(CancelOption {
        first_last_day: o.first_last_day,
        notice_days: o.notice_days as i32,
        commitment_ends_on: o.commitment_ends_on,
        early: o.early.map(|e| EarlyOption { last_day: e.last_day, fee: Money { amount_minor: e.fee_minor, currency: o.currency.clone() } }),
        offer: o.offer,
        reasons: o.reasons.into_iter().map(|r| ReasonOption { id: r.id, name: r.name }).collect(),
        free_for: o.free_for,
        ask_desk: o.leave_at_desk,
    });
    Ok(out)
}

/// A refusal the page can tell apart from the others.
fn refused(kind: &str, detail: String) -> Error {
    Error::because(409, kind, detail)
}

fn at_desk(club: &ClubContact, what: &str) -> Error {
    let how = club.phone.as_ref().map_or(String::new(), |p| format!(" The number is {p}."));
    refused("ask_the_desk", format!("{what} The front desk at {} does it for you.{how}", club.name))
}

/// Refuses what the options do not hold, in the words of the member, and gives what staff would ask for.
async fn wanted(db: &mut PgConnection, member: Uuid, id: Uuid, ask: &ChangeAsk) -> Result<NewChange> {
    let on = match ask {
        ChangeAsk::Freeze { from, .. } => Some(*from),
        ChangeAsk::ChangePlan { on, .. } => Some(*on),
        _ => None,
    };
    let o: Offers = alone::offers(db, id, member, on, true).await?;
    let club = contact(db, o.club_id).await?;
    let mut reason = None;
    let (on, change) = match ask {
        ChangeAsk::Freeze { from, until, freeze_kind } => {
            if *from <= o.today {
                return Err(Error::invalid("from", "Choose a day after today."));
            }
            let code = freeze_kind.as_deref().unwrap_or(ORDINARY);
            let way = o.freezes.into_iter().find(|w| w.terms.code == code);
            let way = way.ok_or_else(|| at_desk(&club, "This kind of freeze can't be made here."))?;
            if way.terms.desk_only {
                return Err(at_desk(&club, "A freeze is made at the club."));
            }
            if let Some(paper) = &way.terms.paper {
                return Err(at_desk(&club, &format!("Somebody has to see this first: {}.", paper.trim_end_matches('.'))));
            }
            if let Some(no) = way.no {
                let owing = way.terms.not_while_owing && o.late_minor > 0;
                return Err(if owing { refused("pay_first", no) } else { Error::conflict(no) });
            }
            (Some(*from), Wanted::Freeze { freeze_kind: code.into(), until: Some(*until), fee_minor: None, paper_seen: false })
        }
        ChangeAsk::Unfreeze { on } => {
            let (from, _, first) = o.frozen.ok_or_else(|| Error::conflict("This membership isn't frozen."))?;
            if from > o.today {
                return Err(Error::conflict(format!("The freeze has not begun. It starts on {from}.")));
            }
            let on = on.unwrap_or(first);
            if on < first {
                return Err(Error::invalid("on", format!("The first day you can come back is {first}.")));
            }
            (Some(on), Wanted::Unfreeze)
        }
        ChangeAsk::ChangePlan { plan_id, on } => {
            if *on <= o.today {
                return Err(Error::invalid("on", "Choose a day after today."));
            }
            match o.plans.iter().find(|p| p.id == *plan_id) {
                Some(p) if p.on == *on => {}
                Some(p) => return Err(Error::invalid("on", format!("A change of plan begins on the first day of a month. The next one is {}.", p.on))),
                None => return Err(o.no_plans.map_or_else(|| at_desk(&club, "You can't change to this plan here."), Error::conflict)),
            }
            (Some(*on), Wanted::ChangePlan { plan_id: *plan_id, price: None, keep: None, code: None, shown: None })
        }
        ChangeAsk::Cancel { last_day, reason_id } | ChangeAsk::LeaveEarly { last_day, reason_id } => {
            if o.leave_at_desk {
                return Err(at_desk(&club, "Leaving is done at the club."));
            }
            if let Some(ends) = o.ends_on {
                return Err(Error::conflict(format!("This membership ends on {ends} already.")));
            }
            reason = *reason_id;
            let early = matches!(ask, ChangeAsk::LeaveEarly { .. });
            let first = o.first_last_day;
            if o.starts_on <= o.today && !early && last_day.is_some_and(|d| d < first) {
                return Err(Error::invalid("last_day", too_soon(&o)));
            }
            if early {
                let e = o.early.as_ref().ok_or_else(|| Error::conflict(format!("You can leave on {first} and it costs nothing.")))?;
                let last = last_day.unwrap_or(e.last_day);
                if last < e.last_day {
                    return Err(Error::invalid("last_day", format!("The first last day is {}.", e.last_day)));
                }
                (None, Wanted::BuyOut { last_day: Some(last), fee_minor: None })
            } else {
                (None, Wanted::Cancel { last_day: *last_day })
            }
        }
        ChangeAsk::TakeBack { .. } => unreachable!("taken back by another way"),
    };
    let text = if reason.is_some() { String::new() } else { "Asked for by the member".into() };
    Ok(NewChange { on, reason: text, reason_id: reason, waive: false, change })
}

/// Why a last day is too soon, and the days that are not.
fn too_soon(o: &Offers) -> String {
    let first = o.first_last_day;
    let Some(end) = o.commitment_ends_on else {
        return match o.notice_days {
            0 => format!("The first last day is {first}."),
            1 => format!("You say so 1 day ahead, so the first last day is {first}."),
            n => format!("You say so {n} days ahead, so the first last day is {first}."),
        };
    };
    let early =
        o.early.as_ref().map_or(String::new(), |e| format!(", or leave on {} for {} {}", e.last_day, money::format(e.fee_minor, &o.currency), o.currency));
    format!("Your plan has a minimum term until {end}. You can end it on {first}{early}.")
}

async fn work_out(tx: &mut PgConnection, by: &Asker<'_>, id: Uuid, ask: &ChangeAsk) -> Result<(Ready, ChangeEffect)> {
    let ready = if let ChangeAsk::TakeBack { change_id } = ask {
        alone::undo(tx, by.person, id, *change_id).await?
    } else {
        let wanted = wanted(tx, by.person, id, ask).await?;
        alone::work_out(tx, by.actor, id, &wanted).await?
    };
    let s = &ready.stands;
    let sign_first = match ask {
        ChangeAsk::ChangePlan { plan_id, .. } => signing::added_by_plan(tx, by.person, id, *plan_id).await?.iter().map(super::papers::paper).collect(),
        _ => Vec::new(),
    };
    let says = told(ask, s, false);
    let fee = match &s.what {
        _ if matches!(ask, ChangeAsk::TakeBack { .. }) => None,
        What::Freeze { fee_minor, .. } | What::BuyOut { fee_minor, .. } => cost(*fee_minor, &s.currency),
        _ => None,
    };
    let from = if matches!(s.what, What::Cancel { .. } | What::BuyOut { .. }) { s.on - Duration::days(1) } else { s.on };
    // The version changes with every change, so one that was looked at before another cannot be saved after it.
    let seen = auth::hash(&json!([ask, s.version, says, from, fee, s.price]).to_string());
    Ok((ready, ChangeEffect { says, from, fee, sign_first, seen }))
}

fn told(ask: &ChangeAsk, s: &Stands, in_full: bool) -> Vec<String> {
    let w = Written { currency: s.currency.clone(), in_full };
    if matches!(ask, ChangeAsk::TakeBack { .. }) { says_back(s, &w) } else { says(s, &w) }
}

pub async fn preview(tx: &mut PgConnection, by: Asker<'_>, id: Uuid, ask: &ChangeAsk) -> Result<ChangeEffect> {
    Ok(work_out(tx, &by, id, ask).await?.1)
}

/// Whether what the member said yes to is still what it does.
pub(crate) fn agreed(body: &AgreedChange, now: &ChangeEffect) -> Result<()> {
    match &body.seen {
        None => Err(Error::invalid("seen", "Look at what changes first, and send back what the preview gives.")),
        Some(seen) if *seen != now.seen => {
            Err(refused("changed_since", "Something changed since you looked, so nothing was saved. Look at it again before you say yes.".into()))
        }
        Some(_) => Ok(()),
    }
}

/// Makes the change that was shown. When the price, a rule or the membership is another one since, nothing is saved.
pub async fn make(tx: &mut PgConnection, by: Asker<'_>, id: Uuid, body: &AgreedChange) -> Result<ChangeEffect> {
    let (ready, effect) = work_out(tx, &by, id, &body.ask).await?;
    agreed(body, &effect)?;
    if let Some(paper) = effect.sign_first.first() {
        return Err(refused("sign_first", format!("Sign this first: {}.", paper.title)));
    }
    let says = told(&body.ask, &ready.stands, true);
    alone::save(tx, by.actor, ready, &says).await?;
    Ok(effect)
}
