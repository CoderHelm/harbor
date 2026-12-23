//! Staff correcting the email of a member by hand. It gets no other treatment than an email that changes in any
//! other way: the one before is told and can object, what stood on it ends, and money waits for the new one.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result};
use crate::people::{self, Profile};

#[derive(Serialize, Deserialize, ToSchema)]
pub struct EmailFields {
    /// Null takes the one before away and puts none in its place.
    #[schema(example = "ada@example.com")]
    pub email: Option<String>,
    /// The id of the contact it takes the place of. Leave out for their main email.
    pub instead_of: Option<Uuid>,
    /// How you know that it is theirs. It stays in the history with your name and the time.
    #[schema(example = "Came to the desk with a passport", max_length = 200)]
    pub how: String,
}

/// A member signs in with one email at every club, and acts with it for everybody they hold rights over. So staff of one
/// club do not change it for the clubs of any of them.
pub(crate) async fn all_agree(db: &mut PgConnection, caller: &Caller, person: Uuid, mine: &Option<Vec<Uuid>>) -> Result<()> {
    let Some(mine) = mine else { return Ok(()) };
    let others: Vec<(Uuid, String, bool)> = sqlx::query_as(
        "SELECT c.id, c.name, people.at_clubs($1, ARRAY[c.id]) FROM platform.club c WHERE c.id <> ALL($2)
           AND EXISTS (SELECT 1 FROM unnest(people.acts_for($1) || $1::uuid) who WHERE people.at_clubs(who, ARRAY[c.id])) ORDER BY c.name, c.id",
    )
    .bind(person)
    .bind(mine)
    .fetch_all(db)
    .await?;
    if others.is_empty() {
        return Ok(());
    }
    let seen = caller.clubs("people.read").unwrap_or(Some(Vec::new()));
    let named: Vec<&str> = others.iter().filter(|(id, ..)| seen.as_ref().is_none_or(|s| s.contains(id))).map(|(_, name, _)| name.as_str()).collect();
    let who = match (named.as_slice(), named.len() == others.len()) {
        ([], _) => "another club".to_string(),
        (all, true) => all.join(" and "),
        (all, false) => format!("{} and another club", all.join(", ")),
    };
    let theirs = if others.iter().all(|o| o.2) { "They belong" } else { "They or somebody they act for belong" };
    Err(Error::because(
        403,
        "other_club",
        format!("{theirs} to {who} too, and the same email signs in there. Somebody who looks after members at all of these clubs has to change it."),
    ))
}

/// Writes down who decided that these emails are theirs.
pub(crate) async fn keep(db: &mut PgConnection, person: Uuid, emails: &[String], by: &Value) -> Result<()> {
    sqlx::query(
        "INSERT INTO people.email_decision AS d (person_id, email, decided_by) SELECT DISTINCT $1::uuid, lower(e), $3::jsonb FROM unnest($2::text[]) e
         ON CONFLICT (person_id, email) DO UPDATE SET decided_by = excluded.decided_by, decided_at = now() WHERE d.decided_by IS NULL",
    )
    .bind(person)
    .bind(emails)
    .bind(by)
    .execute(db)
    .await?;
    Ok(())
}

/// The emails nobody at the club has decided about. Holds their record, so that no other one arrives before this is over.
pub(crate) async fn undecided(db: &mut PgConnection, person: Uuid) -> Result<Vec<String>> {
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(person).execute(&mut *db).await?;
    Ok(sqlx::query_scalar("SELECT people.undecided_emails($1)").bind(person).fetch_one(db).await?)
}

/// Decides that these emails are theirs, for whoever looks after them everywhere.
pub(crate) async fn decide(db: &mut PgConnection, caller: &Caller, person: Uuid, mine: &Option<Vec<Uuid>>, emails: &[String], how: &str) -> Result<()> {
    if emails.is_empty() {
        return Ok(());
    }
    all_agree(db, caller, person, mine).await?;
    let actor = caller.actor();
    keep(db, person, emails, &actor).await?;
    let says = format!("{} {} theirs.", emails.join(" and "), if emails.len() == 1 { "is" } else { "are" });
    let after = json!({ "title": "Email confirmed", "says": says, "reason": how, "email": emails.join(", ") });
    audit(db, &actor, "person.email_decided", ("person", person), Some(person), None, Some(after)).await
}

/// Whoever reads an email of somebody acts for everybody they hold rights over. So before they get a right, a person has
/// seen every email that nobody decided about, and sends them along.
pub(crate) async fn seen(db: &mut PgConnection, caller: &Caller, person: Uuid, mine: &Option<Vec<Uuid>>, emails: &[String]) -> Result<()> {
    let open = undecided(db, person).await?;
    let sent: Vec<String> = emails.iter().map(|e| e.trim().to_lowercase()).collect();
    if open.iter().any(|e| !sent.contains(e)) {
        let name: String =
            sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(person).fetch_one(&mut *db).await?;
        let (belong, it) = if open.len() == 1 { ("belongs", "it") } else { ("belong", "them") };
        let detail = format!(
            "Nobody has decided yet that {} {belong} to {name}. Whoever reads {it} can use these rights, so look at {it} first and confirm {it}.",
            open.join(" and ")
        );
        return Err(Error::because(409, "email_undecided", detail));
    }
    decide(db, caller, person, mine, &open, "Confirmed when rights were given").await
}

/// Correct a member's email. Whoever has the email before is told and can say that it was not them. Sign-ins that stood on
/// it end, and money online waits until somebody signs in with the new one. Sending the one that is there changes nothing but
/// says that it is theirs, which it needs before they act for somebody with it. A person who
/// signed in within the last ten minutes does this, and only one who looks after members at every club that knows this one or anybody they hold rights over.
#[utoipa::path(put, path = "/v1/people/{id}/email", operation_id = "changeEmail", tag = "People", params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = EmailFields,
    responses((status = 200, body = Profile), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn change(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<EmailFields>) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    caller.proved_person()?;
    let expected = change::expected_version(&headers)?;
    let how = body.how.trim();
    if how.is_empty() || how.chars().count() > 200 {
        return Err(Error::invalid("how", "Say how you know, in up to 200 characters."));
    }
    if harbor_core::check::holds_card_number(how) {
        return Err(Error::invalid("how", "This seems to hold a card number. Never write one here."));
    }
    let email = body.email.as_deref().map(str::trim).filter(|e| !e.is_empty());
    let email = email.map(|e| harbor_core::check::email(e).ok_or_else(|| Error::invalid("email", "This is not an email address."))).transpose()?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/people/{id}/email {expected}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &mine).await?;
    let person = people::profile(tx, id, true).await?;
    all_agree(tx, &caller, id, &mine).await?;
    if person.version != expected {
        return Err(Error::stale());
    }
    let all: Vec<(Uuid, String, bool)> = sqlx::query_as(
        "SELECT id, value, is_primary FROM people.person_contact WHERE person_id = $1 AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id FOR UPDATE",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;
    let old = match body.instead_of {
        Some(contact) => Some(all.iter().find(|c| c.0 == contact).ok_or_else(|| Error::invalid("instead_of", "They do not have this email any more."))?),
        None => all.first(),
    };
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    match (&email, old) {
        (None, None) => return Err(Error::invalid("email", "They have no email. Write one.")),
        (Some(new), Some(old)) if same(new, &old.1) => {
            let open: Vec<String> = undecided(tx, id).await?.into_iter().filter(|e| same(e, new)).collect();
            decide(tx, &caller, id, &mine, &open, how).await?;
            return change.finish(&app, Answer::new(StatusCode::OK, person.version, &person)?).await;
        }
        (Some(new), _) if all.iter().any(|c| same(new, &c.1)) => return Err(Error::conflict("They have this email already.")),
        _ => {}
    }
    if let Some(old) = old {
        sqlx::query("UPDATE people.person_contact SET ended_at = now(), is_primary = false, version = version + 1, updated_at = now() WHERE id = $1")
            .bind(old.0)
            .execute(&mut **tx)
            .await?;
    }
    if let Some(new) = &email {
        sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES ($1, $2, 'email', $3, $4)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(new)
            .bind(old.is_none_or(|o| o.2))
            .execute(&mut **tx)
            .await?;
        keep(tx, id, std::slice::from_ref(new), &caller.actor()).await?;
    }
    sqlx::query("UPDATE people.person SET version = version + 1, updated_at = now() WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let (after, actor) = (people::profile(tx, id, false).await?, caller.actor());
    let was = old.map(|o| json!({ "email": o.1 }));
    audit(tx, &actor, "person.email_changed", ("person", id), Some(id), was, Some(json!({ "email": email, "reason": how }))).await?;
    event(tx, &actor, "person.updated", ("person", id), after.version, json!({ "changed": ["email"] })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, after.version, &after)?).await
}
