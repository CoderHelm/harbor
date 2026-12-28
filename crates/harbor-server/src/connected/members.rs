//! Memberships that the club's current system keeps. It decides about prices, notice and dues, so Harbor only asks for
//! what can be said to it exactly, and refuses the rest in words. All of it is about money.

use chrono::NaiveDate;
use harbor_core::acting::Act;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use super::command::{Command, New, open};
use super::{About, Link, Way, link, not_there, their_id, way};
use crate::error::{Error, Result};
use crate::imports;
use crate::memberships::changes::{NewChange, Wanted};
use crate::memberships::join::NewMembership;
use crate::memberships::store::{self, Row};

/// How a membership of this payer is passed on, when it is.
pub async fn passed_on(tx: &mut PgConnection, club: Uuid, payer: Option<Uuid>) -> Result<Option<Box<Link>>> {
    match way(tx, About { club, area: "memberships", person: payer, activity: None }).await {
        Ok(Way::There(link)) => Ok(Some(link)),
        Ok(Way::Here) | Err(Error::Told(_)) => Ok(None),
        Err(broken) => Err(broken),
    }
}

/// The person who pays, when it is a person and not a company.
pub async fn payer(tx: &mut PgConnection, account: Uuid) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar("SELECT person_id FROM billing.account WHERE id = $1").bind(account).fetch_one(tx).await?)
}

fn about(link: &Link, payer: Uuid) -> About {
    About { club: link.club, area: "memberships", person: Some(payer), activity: None }
}

/// What the desk says to the member before this is asked for. Harbor does not know what it costs there.
pub fn may_charge(link: &Link, c: &NewChange) -> String {
    let what = match &c.change {
        Wanted::Freeze { .. } => "this freeze",
        Wanted::Unfreeze => "ending this freeze",
        _ => "ending this membership",
    };
    format!("{} decides about this and may charge a fee for {what}. Check the cost there before you go on.", link.connector.about().name)
}

/// Asks for a freeze, its end, or a last day.
pub async fn change(tx: &mut PgConnection, link: &Link, m: &Row, payer: Option<Uuid>, c: &NewChange, actor: &Value, member: Option<Uuid>) -> Result<Command> {
    let payer = payer.ok_or_else(|| not_there("A company pays for this membership. Change it in your current system."))?;
    if c.waive {
        return Err(not_there("Your current system keeps the terms of this membership. Set them aside there."));
    }
    let membership = their_id(tx, &link.source, "memberships", m.id).await?;
    let membership = membership.ok_or_else(|| not_there("Your current system does not have this membership yet. Change it there once it does."))?;
    let holder: Option<Uuid> = sqlx::query_scalar(
        "SELECT person_id FROM memberships.membership_person WHERE membership_id = $1 AND role = 'holder' ORDER BY starts_on DESC, id LIMIT 1",
    )
    .bind(m.id)
    .fetch_optional(&mut *tx)
    .await?;
    let person = match holder {
        Some(holder) => their_id(tx, &link.source, "people", holder).await?,
        None => None,
    };
    let person = person.ok_or_else(|| not_there("Your current system does not know who holds this membership. Change it there."))?;
    let today = store::club_today(tx, m.club_id).await?;
    let on = c.on.unwrap_or(today);
    if on < today {
        return Err(Error::invalid("on", "Choose today or a later day."));
    }
    let act = match &c.change {
        Wanted::Freeze { until: None, .. } => return Err(Error::invalid("until", "Your current system needs the last day of the freeze.")),
        Wanted::Freeze { fee_minor: Some(_), .. } => return Err(not_there("Your current system decides what a freeze costs. Leave the fee out.")),
        Wanted::Freeze { until: Some(until), .. } if *until < on => return Err(Error::invalid("until", "This is before the freeze begins.")),
        Wanted::Freeze { until: Some(until), .. } => Act::Freeze { membership, person, from: on, until: *until },
        Wanted::Unfreeze => Act::EndFreeze { membership, person, on },
        Wanted::Cancel { last_day: None } => return Err(Error::invalid("last_day", "Your current system needs the last day.")),
        Wanted::Cancel { last_day: Some(day) } if *day < today => return Err(Error::invalid("last_day", "Choose today or a later day.")),
        Wanted::Cancel { last_day: Some(day) } => Act::CancelMembership { membership, person, last_day: *day },
        _ => return Err(not_there("Harbor cannot do this in your current system. Do it there, and it shows here after the next update.")),
    };
    let new = New {
        about: about(link, payer),
        key: format!("membership {}", m.id),
        subject: m.id,
        act,
        asked: serde_json::to_value(c)?,
        actor,
        payer: Some(payer),
        member,
    };
    open(tx, link, new).await
}

/// Asks for a new membership at the price that was shown. Another price there is a refusal.
pub async fn join(
    tx: &mut PgConnection,
    link: &Link,
    n: &NewMembership,
    price_minor: i64,
    starts_on: chrono::NaiveDate,
    currency: &str,
    actor: &Value,
) -> Result<Command> {
    if n.payer_id != n.holder_id
        || n.covers.iter().any(|p| *p != n.holder_id)
        || n.agreement_id.is_some()
        || n.price.as_ref().is_some_and(|p| p.price_reason != "list_price")
    {
        return Err(not_there(
            "Harbor can sell a membership in your current system only to one person who pays the usual price themselves. Sell this one there.",
        ));
    }
    let person = their_id(tx, &link.source, "people", n.holder_id).await?;
    let person = person.ok_or_else(|| not_there("Your current system does not know this person yet. Add them there first."))?;
    let plan = their_id(tx, &link.source, "plans", n.plan_id).await?;
    let plan = plan.ok_or_else(|| not_there("Your current system does not have this plan. Choose one that came from there."))?;
    let act = Act::Join { person, plan, starts_on, price_minor, currency: currency.into() };
    let new = New {
        about: about(link, n.payer_id),
        key: format!("join {}", n.holder_id),
        subject: Uuid::now_v7(),
        act,
        asked: serde_json::to_value(n)?,
        actor,
        payer: Some(n.payer_id),
        member: None,
    };
    open(tx, link, new).await
}

/// Writes a last day into the copy. A new membership and a freeze have rows of their own there, whose ids nobody said,
/// so they come with the next update. A guess here would be a second one then.
pub async fn done(tx: &mut PgConnection, command: &Command) -> Result<()> {
    let later = || Error::conflict("It is done in the other system, and shows here after the next update.");
    let Act::CancelMembership { last_day, .. } = &command.act.0 else { return Err(later()) };
    ended(tx, command, *last_day).await
}

/// Writes down that the membership ends there on this day.
pub async fn ended(tx: &mut PgConnection, command: &Command, last_day: NaiveDate) -> Result<()> {
    let later = || Error::conflict("It is done in the other system, and shows here after the next update.");
    let source = link(tx, command.club_id).await?.ok_or_else(later)?.source;
    let Act::CancelMembership { membership, .. } = &command.act.0 else { return Err(later()) };
    sqlx::query(
        "UPDATE memberships.membership SET ends_on = $2, next_on = least(next_on, platform.today($3)), version = version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(command.subject_id)
    .bind(last_day)
    .bind(command.club_id)
    .execute(&mut *tx)
    .await?;
    imports::made_there(tx, &source, "memberships", membership, command.subject_id, command.id).await
}
