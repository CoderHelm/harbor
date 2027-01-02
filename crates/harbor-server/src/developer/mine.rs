//! What the routes of a member ask of the rest of Harbor, answered by the modules that hold it.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderName;
use axum::http::header::CACHE_CONTROL;
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::membership::What;
use harbor_core::money;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::door::Member;
use super::me::{acts_for, size};
use super::parts::*;
use super::{bills, classes, papers, shelf};
use crate::access::{self, EntryCode};
use crate::app::App;
use crate::change::looked;
use crate::connected::door;
use crate::error::{Error, Problem, Result};
use crate::memberships::changes::{self, Alone, NewChange, Wanted};
use crate::memberships::effect::Outlook;
use crate::memberships::freezing::{BY_THEMSELVES, FreezeWay};

pub struct Mine;

const REASON: &str = "Asked for by the member";

fn wanted(ask: &ChangeAsk) -> NewChange {
    let (on, change) = match ask {
        ChangeAsk::Freeze { from, until } => {
            (Some(*from), Wanted::Freeze { freeze_kind: BY_THEMSELVES.into(), until: Some(*until), fee_minor: None, paper_seen: false })
        }
        ChangeAsk::Cancel { last_day } => (None, Wanted::Cancel { last_day: *last_day }),
    };
    NewChange { on, reason: REASON.into(), reason_id: None, waive: false, change }
}

/// The effect in the words a member needs: the days, what it costs, and the next payment.
fn told(ask: &ChangeAsk, done: &Alone) -> ChangeEffect {
    let Alone { effect, what, last_payment } = done;
    let sum = |minor: i64| format!("{} {}", money::format(minor, &effect.currency), effect.currency);
    let mut says = Vec::new();
    let (mut from, mut fee) = (effect.on, None);
    match ask {
        ChangeAsk::Freeze { from: first, until } => {
            from = *first;
            says.push(format!("Frozen from {first} to {until}."));
            if let What::Freeze { fee_minor, once_on, .. } = what
                && *fee_minor > 0
            {
                says.push(format!("The freeze costs {}{}.", sum(*fee_minor), if once_on.is_some() { "" } else { " a month" }));
                fee = Some(Money { amount_minor: *fee_minor, currency: effect.currency.clone() });
            }
        }
        ChangeAsk::Cancel { .. } => {
            if let Some(last) = effect.after.ends_on {
                says.push(format!("Your last day is {last}."));
            }
        }
    }
    says.extend(payments(&effect.after, last_payment.as_ref(), &sum));
    if effect.paid_ahead_minor > 0 {
        says.push(format!("{} that you have paid ahead comes off it.", sum(effect.paid_ahead_minor)));
    }
    ChangeEffect { says, from, fee }
}

/// The next payment and the last one, as far as they are known.
fn payments(after: &Outlook, last: Option<&(NaiveDate, i64)>, sum: impl Fn(i64) -> String) -> Vec<String> {
    let ends = |(on, amount): &(NaiveDate, i64)| format!("Your last payment is {} on {on}.", sum(*amount));
    match (&after.next_payment, last) {
        (Some(p), Some(l)) if p.on == l.0 => vec![ends(l)],
        (Some(p), last) => {
            let next = format!("Your next payment is {} on {}.", sum(p.amount_minor), p.on);
            let rest = after
                .no_last_day
                .then(|| "It's without the membership itself. We don't know yet when your next payment for that is. The front desk can tell you more.".into());
            [next].into_iter().chain(rest).chain(last.map(ends)).collect()
        }
        (None, _) if after.no_last_day => vec!["We don't know yet when your next payment is. The front desk can tell you more.".into()],
        (None, _) => vec!["There is nothing more to pay.".into()],
    }
}

async fn changed(tx: &mut PgConnection, actor: &serde_json::Value, id: Uuid, ask: &ChangeAsk, keep: bool) -> Result<ChangeEffect> {
    if let ChangeAsk::Freeze { from, .. } = ask {
        let offers = changes::offers(tx, id).await?;
        if *from <= offers.today {
            return Err(Error::invalid("from", "Choose a day after today."));
        }
    }
    Ok(told(ask, &changes::alone(tx, actor, id, &wanted(ask), keep).await?))
}

async fn options(db: &mut PgConnection, id: Uuid) -> Result<ChangeOptions> {
    let o = changes::offers(db, id).await?;
    if let Some(ends) = o.ends_on {
        return Ok(ChangeOptions { freeze: None, cancel: None, note: Some(format!("This membership ends on {ends}. To keep it, please see the front desk.")) });
    }
    if !o.started {
        return Ok(ChangeOptions { note: Some("This membership has not started yet. To change it, please see the front desk.".into()), ..Default::default() });
    }
    let (freeze, note) = match o.freeze {
        _ if o.frozen.is_some() => (None, Some("To change this freeze, please see the front desk.".into())),
        None => (None, Some("To freeze this membership, please see the front desk.".into())),
        Some(FreezeWay { no: Some(no), .. }) => (None, Some(format!("This membership can't be frozen now. {no}"))),
        Some(way) => {
            let long = |last: NaiveDate| ((last - way.first_day).num_days() + 1).clamp(1, 365) as i32;
            let fee = Some(way.terms.fee_minor).filter(|f| *f > 0).map(|amount_minor| Money { amount_minor, currency: o.currency.clone() });
            let least = long(way.shortest);
            (
                Some(FreezeOption {
                    first_day: way.first_day,
                    least_days: least,
                    most_days: way.longest.map_or(365, long).max(least),
                    fee,
                    fee_once: way.terms.fee_once,
                }),
                None,
            )
        }
    };
    Ok(ChangeOptions { freeze, cancel: Some(CancelOption { first_last_day: o.first_last_day, notice_days: o.notice_days as i32 }), note })
}

/// Joining a plan and the provider's own page are left out, so asking for them answers that they are not there.
impl Parts for Mine {
    fn plans<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Vec<PublicPlan>> {
        Box::pin(shelf::shown(db, club, on))
    }
    fn timetable<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, from: NaiveDate, to: NaiveDate) -> Later<'a, Vec<Class>> {
        Box::pin(classes::timetable(db, club, from, to))
    }
    fn bookings<'a>(&'a self, db: &'a mut PgConnection, people: &'a [Uuid], when: When, after: Option<Uuid>, limit: i64) -> Later<'a, Vec<MemberBooking>> {
        Box::pin(classes::of(db, people, when, after, limit))
    }
    fn class_club<'a>(&'a self, db: &'a mut PgConnection, class: Uuid) -> Later<'a, Option<Uuid>> {
        Box::pin(classes::club_of(db, class))
    }
    fn book<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid, class: Uuid, or_wait: bool) -> Later<'a, MemberBooking> {
        Box::pin(classes::book(tx, by, person, class, or_wait))
    }
    fn booking<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, MemberBooking> {
        Box::pin(classes::one(db, booking))
    }
    fn booking_of<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, Option<Uuid>> {
        Box::pin(classes::person_of(db, booking))
    }
    fn cancel_booking<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, booking: Uuid) -> Later<'a, MemberBooking> {
        Box::pin(classes::cancel(tx, by, booking))
    }

    fn options<'a>(&'a self, db: &'a mut PgConnection, membership: Uuid) -> Later<'a, ChangeOptions> {
        Box::pin(options(db, membership))
    }
    fn preview_change<'a>(&'a self, db: &'a mut PgConnection, membership: Uuid, ask: &'a ChangeAsk) -> Later<'a, ChangeEffect> {
        Box::pin(async move { changed(db, &serde_json::Value::Null, membership, ask, false).await })
    }
    fn change<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, membership: Uuid, ask: &'a ChangeAsk) -> Later<'a, ChangeEffect> {
        Box::pin(changed(tx, by.actor, membership, ask, true))
    }

    fn papers<'a>(&'a self, db: &'a mut PgConnection, signer: Uuid, people: &'a [Uuid]) -> Later<'a, Vec<Paper>> {
        Box::pin(papers::open(db, signer, people))
    }
    fn sign_link<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid) -> Later<'a, Page> {
        Box::pin(papers::link(tx, by, person))
    }

    fn receipts<'a>(&'a self, db: &'a mut PgConnection, payer: Uuid, after: Option<Uuid>, limit: i64) -> Later<'a, Vec<Receipt>> {
        Box::pin(bills::receipts(db, payer, after, limit))
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Whose {
    /// A child under 18 the member may book for. Leave out for the member's own.
    person_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct MyEntryCode {
    /// Who it lets in.
    person_id: Uuid,
    #[serde(flatten)]
    code: EntryCode,
    /// Everybody whose code this member can show: the member first, then the children.
    people: Vec<Uuid>,
}

/// The code for a door of Harbor: the member's own, or that of a child of theirs. It is good for a short while, so the page asks again
/// before it ends. A child is let in by the same rules as with a code of their own.
#[utoipa::path(get, path = "/v1/me/entry-code", operation_id = "readMyEntryCode", tag = "Me", params(Whose),
    responses((status = 200, body = MyEntryCode), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub async fn entry_code(State(app): State<App>, me: Member, Query(q): Query<Whose>) -> Result<([(HeaderName, &'static str); 1], Json<MyEntryCode>)> {
    me.asks("entry")?;
    let mut tx = app.pool.begin().await?;
    let mut people = Vec::new();
    for person in acts_for(&mut tx, &me, "book_for").await? {
        if person == me.id || door::takes_codes_for(&mut tx, person).await? {
            people.push(person);
        }
    }
    let person = q.person_id.unwrap_or(me.id);
    // Somebody who is not there and somebody whose code is not theirs to show read the same.
    if !people.contains(&person) {
        return Err(Error::not_found("person"));
    }
    if person != me.id {
        looked(&mut tx, &me.actor(), "entry_code.shown", ("person", person), person, json!({})).await?;
    }
    let code = access::code_of(&mut tx, person).await?;
    tx.commit().await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(MyEntryCode { person_id: person, code, people })))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberMessage {
    id: Uuid,
    channel: String,
    subject: String,
    /// Null when it held a link that signs or pays. That link is only in the message itself.
    body: Option<String>,
    sent_at: DateTime<Utc>,
    club: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Find {
    /// 1 to 100. Leave out for 25.
    limit: Option<i64>,
    /// The `next` of the page before.
    after: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct MemberMessages {
    messages: Vec<MemberMessage>,
    /// Send it as `after` for more. Null at the end.
    next: Option<Uuid>,
}

/// What the club wrote to the member, newest first. What would have gone is here as well where Harbor may send nothing.
#[utoipa::path(get, path = "/v1/me/messages", operation_id = "listMyMessages", tag = "Me", params(Find), responses((status = 200, body = MemberMessages), (status = 401, body = Problem)))]
pub async fn messages(State(app): State<App>, me: Member, Query(q): Query<Find>) -> Result<Json<MemberMessages>> {
    me.asks("profile")?;
    let size = size(q.limit);
    let mut messages: Vec<MemberMessage> = sqlx::query_as(
        "SELECT m.id, m.channel, m.subject, CASE WHEN NOT m.has_link THEN regexp_replace(m.body, '(/[a-z]+)#\\S+', '\\1', 'g') END AS body, coalesce(m.sent_at, m.created_at) AS sent_at, c.name AS club
         FROM messages.message m LEFT JOIN platform.club c ON c.id = m.club_id
         WHERE m.person_id = $1 AND NOT m.test AND m.kind NOT IN ('sign_code', 'sign_in_code') AND m.state IN ('sent', 'would_send')
           AND ($2::uuid IS NULL OR m.id < (SELECT id FROM messages.message WHERE id = $2 AND person_id = $1)) ORDER BY m.id DESC LIMIT $3",
    )
    .bind(me.id)
    .bind(q.after)
    .bind(size as i64 + 1)
    .fetch_all(&app.pool)
    .await?;
    let next = (messages.len() > size).then(|| messages[size - 1].id);
    messages.truncate(size);
    Ok(Json(MemberMessages { messages, next }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memberships::effect::ExpectedPayment;

    #[test]
    fn a_payment_that_nobody_knows_yet_is_not_called_none() {
        let day = |month| NaiveDate::from_ymd_opt(2027, month, 1).unwrap_or_default();
        let says = |next: Option<i64>, no_last_day, last: Option<(NaiveDate, i64)>| {
            let next_payment = next.map(|amount_minor| ExpectedPayment { on: day(2), amount_minor, parts: vec![], tax_included_minor: None });
            let after = Outlook { moments: vec![], ends_on: None, commitment_ends_on: None, next_payment, no_last_day };
            payments(&after, last.as_ref(), |minor| money::format(minor, "USD"))
        };
        assert_eq!(says(None, true, None), ["We don't know yet when your next payment is. The front desk can tell you more."]);
        assert_eq!(says(None, false, None), ["There is nothing more to pay."]);
        assert_eq!(
            says(Some(1_500), true, None),
            [
                "Your next payment is 15.00 on 2027-02-01.",
                "It's without the membership itself. We don't know yet when your next payment for that is. The front desk can tell you more."
            ]
        );
        assert_eq!(says(Some(1_500), false, Some((day(2), 1_500))), ["Your last payment is 15.00 on 2027-02-01."]);
        assert_eq!(says(Some(1_500), false, Some((day(3), 700))), ["Your next payment is 15.00 on 2027-02-01.", "Your last payment is 7.00 on 2027-03-01."]);
    }
}
