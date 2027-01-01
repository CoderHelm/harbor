//! What a change does, for the person about to make it.

use std::collections::BTreeSet;

use chrono::NaiveDate;
use harbor_core::membership::{Built, Cadence, Life, State, What, due};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use super::store::Record;
use super::terms::PlanPrice;
use super::words::{Names, amount, describe};
use crate::billing::ahead::{Ahead, Held};
use crate::billing::corrections::Waits;

/// One thing the terms say about it.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Says {
    /// False when the change goes against it, and saving needs `waive`.
    pub ok: bool,
    pub text: String,
}

/// A day on which something about the membership changes, and how it stands from then on.
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct Moment {
    pub on: NaiveDate,
    pub state: String,
    pub plan: String,
    /// What is paid for one period from that day: the price, the fee of a freeze, or zero for free days.
    pub pays_minor: i64,
    pub cadence: String,
    pub free: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct ExpectedPayment {
    pub on: NaiveDate,
    pub amount_minor: i64,
    /// What the sum is made of, line by line. They add up to it. A line that corrects days billed before says so in words, tax that
    /// is not in the prices is a line of its own, and so is credit that is used or left.
    pub parts: Vec<ExpectedPart>,
    /// Tax that is in the sum already, where prices contain it. None when it is a line of its own, or when credit pays a part.
    pub tax_included_minor: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct ExpectedPart {
    pub text: String,
    /// The days it is for. None for something owed once.
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    /// Set when the days are only part of a whole month or year.
    pub days: Option<i64>,
    pub of_days: Option<i64>,
    pub amount_minor: i64,
    /// What a company pays on top of it.
    pub company_minor: i64,
}

/// Where a membership stands, before or after a change.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Outlook {
    /// From today on, one entry for each day something changes.
    pub moments: Vec<Moment>,
    pub ends_on: Option<NaiveDate>,
    pub commitment_ends_on: Option<NaiveDate>,
    /// What the next bill takes for this membership, by the run that will take it. Other memberships of the same payer come on top.
    pub next_payment: Option<ExpectedPayment>,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Set {
    pub id: Uuid,
    pub on: NaiveDate,
    pub title: String,
    pub text: String,
    pub why: String,
}

/// Money for days Harbor has billed that the next bill cannot settle yet. It is in no other sum.
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
pub struct HeldBack {
    /// What it waits for: `dispute` for the end of a dispute, `answer` for the answer to a payment, `paid` for a bill that is open again,
    /// `credit` for a person who says what a credit was for, or `other_club` for a person who settles it by hand. Someone who cannot
    /// see the payer's payments is only told `payment` or `billing`.
    pub waits_for: String,
    /// How much the payer gets back. Below zero is more to pay. Empty when the days were billed in another currency.
    pub amount_minor: Option<i64>,
    pub text: String,
    /// Whose payments to open to give it as credit, when the reader may do that.
    pub person_id: Option<Uuid>,
}

/// Exactly what a change would do.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Effect {
    /// Send this in `If-Match` to save. It no longer fits if anything changed in between.
    pub version: i32,
    /// The day it takes effect.
    pub on: NaiveDate,
    pub title: String,
    pub text: String,
    pub currency: String,
    pub before: Option<Outlook>,
    pub after: Outlook,
    /// What the member no longer has.
    pub lost: Vec<String>,
    pub terms: Vec<Says>,
    /// Whether the terms have to be set aside to do this.
    pub needs_waiver: bool,
    /// The rule that asks for a second person before this is done, when it is set aside this far.
    pub second_person: Option<String>,
    /// How much less the next bill takes, for days Harbor has billed that this makes cheaper. Below zero is more.
    pub paid_ahead_minor: i64,
    /// What this changes for such days while something else has to happen first.
    pub held_back: Vec<HeldBack>,
    /// The same for days that another system billed. Harbor does not give this back or take it by itself.
    pub paid_elsewhere_minor: i64,
    /// Owed once because of this change.
    pub fee_minor: i64,
    /// Planned changes that will not happen any more.
    pub set_aside: Vec<Set>,
    /// The published price it takes, when it takes one. Send it back as `shown` to save.
    pub plan_price: Option<PlanPrice>,
    /// Who pays for it and has no way to pay at the club it moves to, and that their bill waits.
    pub no_way_to_pay: Option<String>,
}

fn moment(life: &Life, on: NaiveDate) -> Moment {
    let state = life.state_on(on);
    let term = life.term_on(on);
    let free = life.free.iter().any(|f| f.from <= on && on <= f.to);
    let (pays_minor, cadence) = match state {
        State::Ended => (0, term.cadence),
        State::Frozen => (life.freeze_on(on).map_or(0, |f| f.fee_minor), Cadence::Monthly),
        _ if free => (0, term.cadence),
        _ => (life.price_on(on.max(life.starts_on)), term.cadence),
    };
    Moment { on, state: state.text().into(), plan: term.plan.clone(), pays_minor, cadence: cadence.text().into(), free: free && state == State::Active }
}

pub(super) fn outlook(life: &Life, today: NaiveDate, next_payment: Option<ExpectedPayment>) -> Outlook {
    let mut moments = vec![moment(life, today)];
    for on in life.turns().into_iter().filter(|d| *d > today) {
        let m = moment(life, on);
        let last = &moments[moments.len() - 1];
        if (&m.state, &m.plan, m.pays_minor, m.free) != (&last.state, &last.plan, last.pays_minor, last.free) {
            moments.push(m);
        }
        if life.state_on(on) == State::Ended {
            break;
        }
    }
    Outlook { moments, ends_on: life.ends_on, commitment_ends_on: life.commitment(), next_payment }
}

fn lost(before: &Life, after: &Life, what: &What, on: NaiveDate, r: &Record, names: &Names) -> Vec<String> {
    let mut out = Vec::new();
    let was = on.max(before.starts_on);
    let gone: Vec<&str> = before
        .people_on(was)
        .filter(|p| after.state_on(on) != State::Ended && !after.people_on(was).any(|q| r.known(q.person_id) == r.known(p.person_id)))
        .map(|p| names.of(p.person_id))
        .collect();
    if !gone.is_empty() {
        out.push(format!("{} will no longer be covered.", gone.join(", ")));
    }
    let ended = after.state_on(on) == State::Ended;
    if ended {
        let people = before.people_on(was).count();
        if people > 1 {
            out.push(format!("All {people} people lose their access."));
        }
        out.extend(before.addons_on(was).filter(|a| a.to.is_none()).map(|a| format!("{} ends with it.", a.name)));
        if let Some(c) = before.commitment().filter(|c| *c >= on && !matches!(what, What::CoolOff)) {
            out.push(format!("The commitment until {c} is given up."));
        }
    } else if after.state_on(on) == State::Frozen {
        out.push("Nobody on it can come in while it is frozen.".into());
        out.extend(before.addons_on(was).filter(|a| !a.while_frozen).map(|a| format!("{} stops during the freeze.", a.name)));
    }
    if let Some(x) = before.extra_on(was).filter(|x| after.extra_on(was) != Some(*x) || ended)
        && matches!(what, What::ChangePlan { .. } | What::TransferClub { .. } | What::Cancel { .. } | What::BuyOut { .. })
    {
        let until = x.to.map_or(String::new(), |t| format!(" until {t}"));
        out.push(format!("The price of {}{until} is lost.", amount(before.price_on(was), &r.row.currency)));
    } else if matches!(what, What::ChangePlan { .. })
        && let Some(p) = before.base_on(was)
        && ["staff_override", "person_category", "complimentary", "employee"].contains(&p.reason.as_str())
    {
        out.push(format!("Their own price of {} is lost.", amount(p.amount_minor, &r.row.currency)));
    }
    out
}

/// What the change adds to the money that waits, each with what it waits for. `may` says what the reader may do at a club: who
/// cannot see a payment is not told what became of it.
pub(super) fn held_back(was: &Held, is: &Held, currency: &str, may: impl Fn(&str, Uuid) -> bool) -> Vec<HeldBack> {
    let mut out = Vec::new();
    let Some((payer, next)) = is.next.or(was.next) else { return out };
    for key in was.waits.keys().chain(is.waits.keys()).collect::<BTreeSet<_>>() {
        let of = |h: &Held| h.waits.get(key).and_then(|w| w.get(&payer)).copied();
        let minor = of(was).unwrap_or(0) - of(is).unwrap_or(0);
        let (waits, club) = key;
        if let Waits::Abroad(billed_in, name) = waits {
            if minor != 0 || of(was).is_some() != of(is).is_some() {
                let text = format!("Days billed in {billed_in} at {name} are settled there.");
                out.push(HeldBack { waits_for: "other_club".into(), amount_minor: None, text, person_id: None });
            }
            continue;
        }
        if minor == 0 {
            continue;
        }
        let sum = format!("{} {} for days already billed", amount(minor.abs(), currency), if minor > 0 { "back" } else { "more" });
        let sees = may("accounts.read", *club);
        let mut by_hand = false;
        let (waits_for, text) = match waits {
            Waits::Explained(_) if !sees => ("billing", format!("{sum}, once Billing has looked at it.")),
            Waits::Dispute | Waits::Answer | Waits::Paid if !sees => ("payment", format!("{sum}, once the payment for them is settled.")),
            Waits::Dispute => ("dispute", format!("{sum}, once the dispute is settled.")),
            Waits::Answer => ("answer", format!("{sum}, once the payment has an answer.")),
            Waits::Paid => ("paid", format!("{sum}, once the open bill for them is paid.")),
            Waits::Explained(credit) => ("credit", format!("{sum}, unless the credit of {credit} was for them. Someone has to say so under Billing runs.")),
            Waits::Moved(name) if minor < 0 => ("other_club", format!("{sum} at {name}. Harbor doesn't bill this by itself.")),
            Waits::Moved(name) if may("accounts.read", next) && may("billing.write", next) => {
                by_hand = true;
                ("other_club", format!("{sum} at {name}. Harbor doesn't give this back by itself. Open Payments, then choose More, Give credit."))
            }
            Waits::Moved(name) => ("other_club", format!("{sum} at {name}. Harbor doesn't give this back by itself. Billing can give it as credit.")),
            Waits::Abroad(..) => continue,
        };
        out.push(HeldBack { waits_for: waits_for.into(), amount_minor: Some(minor), text, person_id: by_hand.then_some(payer) });
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn of(
    r: &Record,
    names: &Names,
    before: Option<&Built>,
    after: &Built,
    what: &What,
    on: NaiveDate,
    terms: Vec<Says>,
    (was, is): (Ahead, Ahead),
) -> Effect {
    let (title, text) = describe(what, r, names);
    let paid_elsewhere_minor = match (before, is.billed_elsewhere) {
        (Some(b), Some(billed)) => {
            let cost = |life: &Life| due(life, life.starts_on, billed, 1).iter().map(|l| l.amount_minor).sum::<i64>();
            cost(&b.life) - cost(&after.life)
        }
        _ => 0,
    };
    let set_aside = after
        .idle
        .iter()
        .filter(|(id, _)| before.is_some_and(|b| !b.idle.iter().any(|i| i.0 == *id)))
        .filter_map(|(id, why)| {
            let c = r.changes.iter().find(|c| c.id == *id)?;
            let (title, text) = describe(&c.details.0, r, names);
            Some(Set { id: *id, on: c.effective_on, title, text, why: why.clone() })
        })
        .collect();
    let fees = |life: &Life| life.charges.iter().map(|c| c.amount_minor).sum::<i64>();
    Effect {
        version: r.row.version,
        on,
        title,
        text,
        currency: r.row.currency.clone(),
        before: before.map(|b| outlook(&b.life, r.today, was.next)),
        after: outlook(&after.life, r.today, is.next),
        lost: before.map(|b| lost(&b.life, &after.life, what, on, r, names)).unwrap_or_default(),
        needs_waiver: terms.iter().any(|t| !t.ok),
        second_person: None,
        terms,
        paid_ahead_minor: was.corrected_minor - is.corrected_minor,
        held_back: vec![],
        paid_elsewhere_minor,
        fee_minor: fees(&after.life) - before.map_or(0, |b| fees(&b.life)),
        set_aside,
        plan_price: None,
        no_way_to_pay: None,
    }
}
