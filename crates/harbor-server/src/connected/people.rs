//! People that the club's current system keeps: adding somebody there and changing their name or birth date.

use chrono::NaiveDate;
use harbor_core::acting::{Act, Details, Made};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::command::{Command, New, open};
use super::{About, Link, Way, link, not_there, their_id, way};
use crate::change::audit;
use crate::error::{Error, Result};
use crate::imports;
use crate::people::{self, NewPerson, PersonChange, Profile};

/// How somebody's record is passed on, when it is. Without a home club that is any club of theirs that is still run there.
/// What the current system keeps and Harbor does not pass on is refused where it is written, as before.
pub async fn passed_on(tx: &mut PgConnection, person: Uuid) -> Result<Option<Box<Link>>> {
    let club: Option<Uuid> = sqlx::query_scalar(
        "SELECT coalesce(p.home_club_id, (SELECT club_id FROM billing.account a WHERE a.person_id = p.id AND platform.runner(a.club_id, 'people', p.id) = 'there' ORDER BY club_id LIMIT 1))
         FROM people.person p WHERE p.id = $1",
    )
    .bind(person)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    let Some(club) = club else { return Ok(None) };
    at(tx, club, Some(person)).await
}

pub async fn at(tx: &mut PgConnection, club: Uuid, person: Option<Uuid>) -> Result<Option<Box<Link>>> {
    match way(tx, About { club, area: "people", person, activity: None }).await {
        Ok(Way::There(link)) => Ok(Some(link)),
        Ok(Way::Here) | Err(Error::Told(_)) => Ok(None),
        Err(broken) => Err(broken),
    }
}

/// Asks for a new person. The names are clean already.
pub async fn add(tx: &mut PgConnection, link: &Link, n: &NewPerson, actor: &Value) -> Result<Command> {
    if n.preferred_name.as_deref().is_some_and(|v| !v.trim().is_empty()) {
        return Err(not_there("Harbor cannot send a preferred name to your current system. Leave it out, or add them there."));
    }
    let subject = Uuid::now_v7();
    let details = Details {
        first_name: Some(n.first_name.clone()),
        last_name: Some(n.last_name.clone()),
        birth_date: n.birth_date,
        email: n.email.clone(),
        phone: n.phone.clone(),
    };
    let new = New {
        about: About { club: link.club, area: "people", person: None, activity: None },
        // Two people may have one name, so each is a request of its own. Pressing twice is caught by the key of the request.
        key: format!("person {subject}"),
        subject,
        act: Act::AddPerson { details },
        asked: serde_json::to_value(n)?,
        actor,
        payer: None,
        member: None,
    };
    let made = open(tx, link, new).await?;
    audit(tx, actor, "request.asked", ("request", made.id), None, None, Some(json!({ "what": "add_person" }))).await?;
    Ok(made)
}

/// Asks for a change of what both systems know about somebody. None when nothing is different.
pub async fn change(tx: &mut PgConnection, link: &Link, before: &Profile, c: &PersonChange, actor: &Value) -> Result<Option<Command>> {
    let differs = |new: &Option<String>, old: &Option<String>| new.as_deref().is_some_and(|n| n.trim() != old.as_deref().unwrap_or_default());
    if differs(&c.preferred_name, &before.preferred_name)
        || differs(&c.category, &before.category)
        || c.home_club_id.is_some_and(|h| Some(h) != before.home_club_id)
    {
        return Err(not_there("Your current system keeps this person, and Harbor can change only their name and birth date there. Do the rest there."));
    }
    let new = |new: &Option<String>, old: &str| new.as_deref().map(str::trim).filter(|n| *n != old).map(String::from);
    let born = match c.birth_date.as_deref().map(str::trim) {
        None => None,
        Some("") if before.birth_date.is_none() => None,
        Some("") => return Err(not_there("Harbor cannot clear a birth date in your current system. Do it there.")),
        Some(v) => Some(v.parse::<NaiveDate>().map_err(|_| Error::invalid("birth_date", "This is not a date like 2030-01-31."))?)
            .filter(|b| Some(*b) != before.birth_date),
    };
    let details =
        Details { first_name: new(&c.first_name, &before.first_name), last_name: new(&c.last_name, &before.last_name), birth_date: born, ..Default::default() };
    if details == Details::default() {
        return Ok(None);
    }
    if [&details.first_name, &details.last_name].into_iter().flatten().any(String::is_empty) {
        return Err(Error::invalid("first_name", "A first and a last name are needed."));
    }
    let person = their_id(tx, &link.source, "people", before.id).await?;
    let person = person.ok_or_else(|| not_there("Your current system does not know this person yet. Add them there first."))?;
    let new = New {
        about: About { club: link.club, area: "people", person: Some(before.id), activity: None },
        key: format!("person {}", before.id),
        subject: before.id,
        act: Act::ChangePerson { person, details },
        asked: serde_json::to_value(c)?,
        actor,
        payer: None,
        member: None,
    };
    let made = open(tx, link, new).await?;
    audit(tx, actor, "request.asked", ("request", made.id), Some(before.id), None, Some(json!({ "what": "change_person" }))).await?;
    Ok(Some(made))
}

/// Writes what was done there into the copy.
pub async fn done(tx: &mut PgConnection, command: &Command, made: &Made) -> Result<()> {
    let later = || Error::conflict("It is done in the other system, and shows here after the next update.");
    let source = link(tx, command.club_id).await?.ok_or_else(later)?.source;
    match &command.act.0 {
        Act::AddPerson { details } => {
            let theirs = made.id.clone().ok_or_else(later)?;
            let here: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.import_record WHERE source = $1 AND file = 'people' AND source_key = $2)")
                    .bind(&source)
                    .bind(&theirs)
                    .fetch_one(&mut *tx)
                    .await?;
            // An update was faster.
            if here {
                return Ok(());
            }
            people::write_new(tx, command.subject_id, details, Some(command.club_id)).await?;
            sqlx::query("INSERT INTO people.person_external_ref (id, person_id, system, value) VALUES (gen_random_uuid(), $1, $2, $3) ON CONFLICT (system, value) DO NOTHING")
                .bind(command.subject_id)
                .bind(&source)
                .bind(&theirs)
                .execute(&mut *tx)
                .await?;
            imports::made_there(tx, &source, "people", &theirs, command.subject_id, command.id).await
        }
        Act::ChangePerson { person, details } => {
            sqlx::query(
                "UPDATE people.person SET first_name = coalesce($2, first_name), last_name = coalesce($3, last_name), birth_date = coalesce($4, birth_date),
                   version = version + 1, updated_at = now() WHERE id = $1",
            )
            .bind(command.subject_id)
            .bind(&details.first_name)
            .bind(&details.last_name)
            .bind(details.birth_date)
            .execute(&mut *tx)
            .await?;
            imports::made_there(tx, &source, "people", person, command.subject_id, command.id).await
        }
        _ => Err(later()),
    }
}

/// Does in Harbor what a switch held back.
pub async fn here(tx: &mut PgConnection, command: &Command) -> Result<()> {
    if command.kind == "add_person" {
        let n: NewPerson = serde_json::from_value(command.asked.clone())?;
        return people::add(tx, &command.actor, command.subject_id, &n).await.map(|_| ());
    }
    let c: PersonChange = serde_json::from_value(command.asked.clone())?;
    let before = people::profile(tx, command.subject_id, true).await?;
    people::alter(tx, &command.actor, before, &c).await.map(|_| ())
}
