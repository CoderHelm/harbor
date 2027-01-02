//! What tells two of one name apart: where someone works or is a member, and a number or an email when that is the same too.

use std::collections::HashMap;

use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::ask::{AuditChoiceOf, AuditUnsure, Kind};
use crate::auth::Caller;
use crate::error::Result;
use crate::staff;

pub(super) async fn tell(db: &mut PgConnection, caller: &Caller, unsure: &mut [AuditUnsure]) -> Result<()> {
    for u in unsure {
        let mut own = HashMap::new();
        for c in &mut u.choices {
            let (about, last) = match c.kind {
                Kind::Staff => works(db, caller, c.value).await?,
                Kind::Member => belongs(db, c.value).await?,
                Kind::Key => ("API key".into(), None),
                Kind::Club => ("Club".into(), None),
            };
            c.about = about;
            own.extend(last.map(|l| (c.value, l)));
        }
        let same = |c: &AuditChoiceOf| u.choices.iter().filter(|o| (&o.label, &o.about) == (&c.label, &c.about)).count() > 1;
        let twice: Vec<bool> = u.choices.iter().map(same).collect();
        for (c, _) in u.choices.iter_mut().zip(twice).filter(|c| c.1) {
            if let Some(last) = own.get(&c.value) {
                c.about = format!("{}, {last}", c.about);
            }
        }
    }
    Ok(())
}

/// "Front desk at Tidewater North" and the email, for those who look after this person. Anyone else reads only that they work here.
async fn works(db: &mut PgConnection, caller: &Caller, id: Uuid) -> Result<(String, Option<String>)> {
    let Some((roles, email)) = staff::known_as(db, caller, id).await? else { return Ok(("Staff".into(), None)) };
    let all: Vec<String> = roles
        .into_iter()
        .map(|(role, clubs)| match clubs {
            Some(c) if c.is_empty() => role,
            Some(c) if c.len() > 2 => format!("{role} at {} clubs", c.len()),
            clubs => super::words::roles(&json!([{ "role": role, "clubs": clubs }])).unwrap_or(role),
        })
        .collect();
    Ok((if all.is_empty() { "Staff".into() } else { all.join(", ") }, Some(email)))
}

async fn belongs(db: &mut PgConnection, id: Uuid) -> Result<(String, Option<String>)> {
    let (club, number, email): (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT (SELECT name FROM platform.club WHERE id = p.home_club_id), (SELECT min(value) FROM people.person_external_ref WHERE person_id = p.id),
           (SELECT value FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1)
         FROM people.person p WHERE p.id = $1",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    let about = club.map_or("Member".into(), |c| format!("Member at {c}"));
    Ok((about, number.map(|n| format!("number {n}")).or(email)))
}
