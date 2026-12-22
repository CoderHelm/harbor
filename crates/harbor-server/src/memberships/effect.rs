//! What a change does, for the person about to make it.

use chrono::NaiveDate;
use harbor_core::membership::{Built, Cadence, Item, Life, State, What, due, next_charge, owed};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use super::store::Record;
use super::terms::PlanPrice;
use super::words::{Names, amount, describe};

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
    /// What the sum is made of, line by line. They add up to it.
    pub parts: Vec<ExpectedPart>,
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

fn parts(life: &Life, on: NaiveDate) -> Vec<ExpectedPart> {
    let mut out = Vec::new();
    for period in owed(life, on, on, 1) {
        for l in period.lines {
            let text = match &l.item {
                Item::Membership => life.term_on(l.from).plan.clone(),
                Item::Frozen => "Frozen".into(),
                Item::Free => "Free days".into(),
                Item::Addon { name, .. } => name.clone(),
            };
            let dated = l.to < NaiveDate::MAX;
            let days = (l.to - l.from).num_days() + 1;
            let some = dated && days < l.of_days;
            out.push(ExpectedPart {
                text,
                from: dated.then_some(l.from),
                to: dated.then_some(l.to),
                days: some.then_some(days),
                of_days: some.then_some(l.of_days),
                amount_minor: l.amount_minor,
                company_minor: l.company_minor,
            });
        }
    }
    out.extend(life.charges.iter().filter(|c| c.on == on).map(|c| ExpectedPart {
        text: "To leave before the commitment ends".into(),
        from: None,
        to: None,
        days: None,
        of_days: None,
        amount_minor: c.amount_minor,
        company_minor: 0,
    }));
    out
}

/// Where a membership stands, before or after a change.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Outlook {
    /// From today on, one entry for each day something changes.
    pub moments: Vec<Moment>,
    pub ends_on: Option<NaiveDate>,
    pub commitment_ends_on: Option<NaiveDate>,
    /// The next time something is paid, after what was billed already.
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
    /// Billed too much for days that cost less now. It is not given back by itself and does not come off the next payment. Below zero, too little was billed.
    pub paid_ahead_minor: i64,
    /// Owed once because of this change.
    pub fee_minor: i64,
    /// Planned changes that will not happen any more.
    pub set_aside: Vec<Set>,
    /// The published price it takes, when it takes one. Send it back as `shown` to save.
    pub plan_price: Option<PlanPrice>,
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

pub(super) fn outlook(life: &Life, today: NaiveDate, billed: Option<NaiveDate>) -> Outlook {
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
    let paid_until = billed.map_or(today, |b| b.max(today));
    // Before it starts, the first payment is the one worth knowing.
    let from = if today < life.starts_on { today.min(paid_until) } else { paid_until };
    Outlook {
        moments,
        ends_on: life.ends_on,
        commitment_ends_on: life.commitment(),
        next_payment: next_charge(life, from, 1).map(|(on, amount_minor)| ExpectedPayment { on, amount_minor, parts: parts(life, on) }),
    }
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

#[allow(clippy::too_many_arguments)]
pub(super) fn of(r: &Record, names: &Names, before: Option<&Built>, after: &Built, what: &What, on: NaiveDate, terms: Vec<Says>) -> Effect {
    let (title, text) = describe(what, r, names);
    let billed = r.row.billed_through;
    let paid_ahead_minor = match (before, billed) {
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
    let once = |life: &Life| life.charges.iter().map(|c| c.amount_minor).sum::<i64>();
    Effect {
        version: r.row.version,
        on,
        title,
        text,
        currency: r.row.currency.clone(),
        before: before.map(|b| outlook(&b.life, r.today, billed)),
        after: outlook(&after.life, r.today, billed),
        lost: before.map(|b| lost(&b.life, &after.life, what, on, r, names)).unwrap_or_default(),
        needs_waiver: terms.iter().any(|t| !t.ok),
        terms,
        paid_ahead_minor,
        fee_minor: once(&after.life) - before.map_or(0, |b| once(&b.life)),
        set_aside,
        plan_price: None,
    }
}
