//! What a member does with a membership without staff. It goes through the same steps as a change by staff and under the same
//! published rules, and it never sets one aside.

use chrono::{Datelike, Duration, Months, NaiveDate, Utc};
use harbor_core::membership::{Built, Cadence, Life, What};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::changes::{self, NewChange, Prepared, Undo, Wanted};
use super::effect::{self, ExpectedPayment, Says};
use super::freezing::{self, FreezeWay};
use super::rules::Rules;
use super::store::{self, Record, Stored};
use super::terms::{self, PlanPrice, Terms};
use crate::access;
use crate::billing::ahead;
use crate::change::event;
use crate::error::{Error, Result};

/// A plan somebody can change to on a day, with what it costs from then on.
pub(crate) struct PlanWay {
    pub id: Uuid,
    pub on: NaiveDate,
    pub terms: Terms,
    pub price: PlanPrice,
}

/// Something the member decided that has not happened yet, so it can be taken back.
pub(crate) struct Back {
    pub change_id: Uuid,
    pub on: NaiveDate,
    pub what: What,
}

/// Leaving before the shortest stay is over.
pub(crate) struct Early {
    pub last_day: NaiveDate,
    pub fee_minor: i64,
}

#[derive(FromRow)]
pub(crate) struct Reason {
    pub id: Uuid,
    pub name: String,
}

/// What decides which changes a member is offered.
pub(crate) struct Offers {
    /// At the club.
    pub today: NaiveDate,
    pub club_id: Uuid,
    pub plan: String,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub commitment_ends_on: Option<NaiveDate>,
    pub currency: String,
    /// The freeze that is on now or planned, and the first day it can be over.
    pub frozen: Option<(NaiveDate, Option<NaiveDate>, NaiveDate)>,
    /// The kinds the rules offer. Those that staff have to be asked for are among them.
    pub freezes: Vec<FreezeWay>,
    /// What the payer owes that is late.
    pub late_minor: i64,
    pub plans: Vec<PlanWay>,
    /// The rules keep a change of plan for the front desk.
    pub plans_at_desk: bool,
    /// Why there is no plan to change to, when a rule stands in the way or all of them are for fewer people.
    pub no_plans: Option<String>,
    /// The first last day for somebody who leaves today, at no cost.
    pub first_last_day: NaiveDate,
    pub notice_days: u32,
    pub early: Option<Early>,
    pub leave_at_desk: bool,
    /// What the club offers first: `freeze` and `plan`.
    pub offer: Vec<String>,
    /// The reasons for which leaving early costs nothing. Staff have to hear them.
    pub free_for: Vec<String>,
    pub reasons: Vec<Reason>,
    pub back: Vec<Back>,
}

/// The changes of this member that can still be taken back.
fn own(r: &Record, member: Uuid) -> impl Iterator<Item = &Stored> {
    let (today, id) = (r.today, json!(member));
    let mine = move |c: &&Stored| c.made_by["kind"] == "member" && c.made_by["id"] == id;
    let ahead = move |c: &&Stored| c.state == "scheduled" && c.effective_on > today;
    let kinds = |c: &&Stored| matches!(c.details.0, What::Cancel { .. } | What::BuyOut { .. } | What::ChangePlan { .. } | What::Freeze { .. } | What::Unfreeze);
    r.changes.iter().filter(mine).filter(ahead).filter(kinds)
}

fn holder(r: &Record, life: &Life, on: NaiveDate) -> Option<Uuid> {
    life.people_on(on).find(|p| p.role == "holder").map(|p| r.known(p.person_id))
}

/// The plans the rules let this membership change to on a day, or on the first one after it that they allow.
async fn plans(db: &mut PgConnection, r: &Record, life: &Life, asked: NaiveDate) -> Result<(Vec<PlanWay>, bool, Option<String>)> {
    let term = life.term_on(asked);
    let next_month = |day: NaiveDate| if day.day() == 1 { day } else { day.with_day(1).unwrap_or(day) + Months::new(1) };
    let covered = life.people_on(asked).count();
    let commitment = life.commitment().filter(|c| *c >= asked);
    let (mut out, mut at_desk, mut too_small, mut no) = (Vec::new(), false, false, None);
    let rules = Rules::of(db, r, term.plan_id, term.club_id, &term.currency, asked).await?;
    let mut shelf: Vec<(NaiveDate, Vec<(Uuid, PlanPrice)>)> = Vec::new();
    for month in [false, true] {
        let on = if month { next_month(asked) } else { asked };
        if !shelf.iter().any(|s| s.0 == on) {
            shelf.push((on, terms::online(db, term.club_id, holder(r, life, on), on).await?));
        }
    }
    let ids: Vec<Uuid> = shelf[0].1.iter().map(|p| p.0).filter(|p| *p != term.plan_id).collect();
    for id in ids {
        let rule = rules.changing(id);
        if rule.as_ref().is_some_and(|x| x.desk_only) {
            at_desk = true;
            continue;
        }
        let on = if rule.as_ref().is_some_and(|x| x.begins_with_month) { next_month(asked) } else { asked };
        let Some(price) = shelf.iter().find(|s| s.0 == on).and_then(|s| s.1.iter().find(|p| p.0 == id)).map(|p| p.1.clone()) else { continue };
        let new = terms::of(db, id, term.club_id).await?;
        if new.currency != term.currency || new.cadence == Cadence::Once || life.ends_on.is_some_and(|e| on > e) {
            continue;
        }
        if (new.covers as usize) < covered {
            too_small = true;
            continue;
        }
        if let Some(rule) = &rule {
            if let Some(end) = commitment.filter(|_| rule.no_cheaper && new.cadence == term.cadence && price.price_minor < life.price_on(on)) {
                no = Some(format!("You can change to a cheaper plan from {} on, when your minimum term is over.", end + Duration::days(1)));
                continue;
            }
            if let Some(most) = rule.times_a_year {
                let since = on - Months::new(12);
                let done = r.changes.iter().filter(|c| c.state != "undone" && c.effective_on > since && c.effective_on <= on);
                let mut done: Vec<NaiveDate> = done.filter(|c| matches!(c.details.0, What::ChangePlan { .. })).map(|c| c.effective_on).collect();
                done.sort();
                // The next one is possible when this one is a year old.
                if let Some(oldest) = done.len().checked_sub(most.max(1) as usize).and_then(|n| done.get(n)) {
                    let again = *oldest + Months::new(12);
                    let times = if most == 1 { "once".into() } else { format!("{most} times") };
                    no = Some(format!("You can change your plan {times} in twelve months. The next time is from {again} on."));
                    continue;
                }
            }
        }
        out.push(PlanWay { id, on, terms: new, price });
    }
    if out.is_empty() && too_small {
        no = no.or_else(|| Some("The other plans are for fewer people than yours covers now. To change to one of them, please talk to the front desk.".into()));
    }
    Ok((out, at_desk, no))
}

/// With `hold` nobody else changes the membership until the end of the transaction.
pub(crate) async fn offers(db: &mut PgConnection, id: Uuid, member: Uuid, on: Option<NaiveDate>, hold: bool) -> Result<Offers> {
    let r = if hold { store::open(db, id).await? } else { store::load(db, &[id], Utc::now()).await?.pop().ok_or_else(|| Error::not_found("membership"))? };
    let (life, today) = (r.built()?.life, r.today);
    let on = on.filter(|d| *d > today && *d <= today + Months::new(24));
    let term = life.term_on(today.max(life.starts_on)).clone();
    let leaving = Rules::of(db, &r, term.plan_id, term.club_id, &term.currency, today).await?.leaving();
    let first_last_day = changes::earliest_end(&life, today, &leaving);
    let notice_end = leaving.after(today + Duration::days(term.notice_days.into()));
    let commitment_ends_on = life.commitment().filter(|c| *c >= today);
    let early =
        commitment_ends_on.filter(|c| *c > notice_end).map(|_| Early { last_day: notice_end, fee_minor: leaving.cost(&life, notice_end, &term.currency).0 });
    let (freezes, late_minor) = freezing::by_themselves(db, &r, &life, on).await?;
    let frozen = life.freezes.iter().find(|f| f.to.is_none_or(|to| to >= today)).map(|f| {
        let least = freezes.iter().find(|w| Some(&w.terms.code) == f.code.as_ref()).and_then(|w| w.terms.min_days).unwrap_or(1);
        (f.from, f.to, today.max(f.from + Duration::days(least)))
    });
    let tomorrow = today + Duration::days(1);
    let (plans, plans_at_desk, no_plans) = plans(db, &r, &life, on.unwrap_or(tomorrow).max(life.starts_on)).await?;
    let free_for = sqlx::query_scalar("SELECT name FROM memberships.reason WHERE id = ANY($1) AND offered ORDER BY sort, name")
        .bind(&leaving.free_for)
        .fetch_all(&mut *db)
        .await?;
    let reasons = sqlx::query_as("SELECT id, name FROM memberships.reason WHERE offered AND for_leaving ORDER BY sort, name").fetch_all(&mut *db).await?;
    // What is on a bill already is given back by staff.
    let mine: Vec<Uuid> = own(&r, member).map(|c| c.id).collect();
    let billed: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM unnest($1::uuid[]) id WHERE EXISTS (SELECT 1 FROM billing.invoice_line WHERE once_key = 'once:' || id)")
            .bind(&mine)
            .fetch_all(&mut *db)
            .await?;
    let back = own(&r, member).filter(|c| !billed.contains(&c.id)).map(|c| Back { change_id: c.id, on: c.effective_on, what: c.details.0.clone() }).collect();
    Ok(Offers {
        today,
        club_id: term.club_id,
        plan: term.plan,
        starts_on: life.starts_on,
        ends_on: life.ends_on,
        commitment_ends_on,
        currency: term.currency,
        frozen,
        freezes,
        late_minor,
        plans,
        plans_at_desk,
        no_plans,
        first_last_day,
        notice_days: term.notice_days,
        early,
        leave_at_desk: leaving.desk_only,
        offer: leaving.offer,
        free_for,
        reasons,
        back,
    })
}

/// How a membership stands once the member has done it.
pub(crate) struct Stands {
    pub version: i32,
    pub on: NaiveDate,
    pub what: What,
    pub currency: String,
    pub before: Life,
    pub after: Life,
    pub next_payment: Option<ExpectedPayment>,
    /// The day and the sum of the last bill, for a membership that ends.
    pub last_payment: Option<(NaiveDate, i64)>,
    /// How much less the next bill takes for days that were paid already. Below zero is more.
    pub paid_ahead_minor: i64,
    /// What the payer owes that is late.
    pub owes_minor: i64,
    /// First names of everybody who is on it that day or the one before.
    pub people: Vec<String>,
    pub price: Option<PlanPrice>,
    /// Price and extras that go with it.
    pub lost: Vec<String>,
}

/// A change that is worked out and not saved yet.
pub(crate) struct Ready {
    pub stands: Stands,
    save: Save,
}

enum Save {
    Make(Box<Prepared>),
    Undo(Box<Undo>),
}

/// People can be closed off from what they pay with their own yes. Staff see why, and the member is asked to talk to them.
async fn may_buy(db: &mut PgConnection, r: &Record, life: &Life, on: NaiveDate) -> Result<()> {
    let mut people: Vec<Uuid> = life.people_on(on).map(|p| r.known(p.person_id)).collect();
    people.extend(
        sqlx::query_scalar::<_, Option<Uuid>>("SELECT person_id FROM billing.account WHERE id = $1")
            .bind(r.known(life.term_on(on).account_id))
            .fetch_one(&mut *db)
            .await?,
    );
    if access::blocked(db, life.term_on(on).club_id, &people, "buy", r.today).await?.is_empty() {
        return Ok(());
    }
    Err(Error::conflict("This can't be done online. Please talk to the front desk."))
}

/// Works a change out as the member would make it. What would need a rule set aside is refused. Nothing is saved yet.
pub(crate) async fn work_out(tx: &mut PgConnection, actor: &Value, id: Uuid, ask: &NewChange) -> Result<Ready> {
    let record = store::open(tx, id).await?;
    changes::may_touch(&record)?;
    let before = record.built()?;
    if matches!(ask.change, Wanted::ChangePlan { .. }) {
        may_buy(tx, &record, &before.life, ask.on.unwrap_or(record.today)).await?;
    }
    // A reason can make leaving early cost nothing. That is for staff to hear, so it counts for nothing here.
    let worked = changes::work_out(tx, &record, &before.life, &NewChange { reason_id: None, waive: false, ..ask.clone() }).await?;
    if let Some(no) = worked.says.iter().find(|s: &&Says| !s.ok).map(|s| &s.text).or(worked.too_much.as_ref()) {
        return Err(Error::conflict(no.clone()));
    }
    let (on, what, price) = (worked.on, worked.what.clone(), worked.price.clone());
    let p = changes::explained(tx, record, before, worked, ask, actor).await?;
    Ok(Ready { stands: stands(tx, &p.record, &p.before, &p.after, on, what, price).await?, save: Save::Make(Box::new(p)) })
}

/// The same for taking back what the member decided earlier.
pub(crate) async fn undo(tx: &mut PgConnection, member: Uuid, id: Uuid, change: Uuid) -> Result<Ready> {
    let record = store::open(tx, id).await?;
    changes::may_touch(&record)?;
    if !own(&record, member).any(|c| c.id == change) {
        return Err(Error::not_found("change"));
    }
    let u = changes::taken_out(tx, record, change).await?;
    let (on, what) = (u.undone.effective_on, u.undone.details.0.clone());
    Ok(Ready { stands: stands(tx, &u.record, &u.before, &u.after, on, what, None).await?, save: Save::Undo(Box::new(u)) })
}

async fn stands(db: &mut PgConnection, r: &Record, before: &Built, after: &Built, on: NaiveDate, what: What, price: Option<PlanPrice>) -> Result<Stands> {
    let (was, is) = (ahead::of(db, &r.known_as(&before.life)).await?, ahead::of(db, &r.known_as(&after.life)).await?);
    let on_it: Vec<Uuid> = before.life.people_on(on.pred_opt().unwrap_or(on).max(before.life.starts_on)).map(|p| r.known(p.person_id)).collect();
    let people = sqlx::query_scalar("SELECT coalesce(preferred_name, first_name) FROM people.person WHERE id = ANY($1) ORDER BY birth_date NULLS LAST, id")
        .bind(&on_it)
        .fetch_all(&mut *db)
        .await?;
    let owes_minor = sqlx::query_scalar("SELECT billing.overdue($1, $2)").bind(r.row.account_id).bind(r.today).fetch_one(&mut *db).await?;
    Ok(Stands {
        version: r.row.version,
        on,
        currency: r.row.currency.clone(),
        lost: effect::lost_beside(&before.life, &after.life, &what, on, r, "Your"),
        what,
        before: before.life.clone(),
        after: after.life.clone(),
        next_payment: is.next,
        last_payment: ahead::last(db, &r.known_as(&after.life)).await?,
        paid_ahead_minor: was.corrected_minor - is.corrected_minor,
        owes_minor,
        people,
        price,
    })
}

/// Saves it, with what the member agreed to in words.
pub(crate) async fn save(tx: &mut PgConnection, actor: &Value, ready: Ready, says: &[String]) -> Result<()> {
    let made = match &ready.save {
        Save::Make(p) => changes::save(tx, actor, p, None).await?,
        Save::Undo(u) => changes::take_back(tx, actor, u).await?,
    };
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO memberships.agreed (id, membership_id, change_id, says) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(made.membership_id)
        .bind(made.id)
        .bind(says)
        .execute(&mut *tx)
        .await?;
    event(tx, actor, "membership.agreed", ("membership", made.membership_id), made.version, json!({ "agreed_id": id, "change_id": made.id })).await
}
