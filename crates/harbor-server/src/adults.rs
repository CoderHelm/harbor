//! Staff saying whether somebody is an adult, for a record without a birth date.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};
use crate::people;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AdultAsk {
    /// Null takes back what was said before.
    pub adult: Option<bool>,
    /// How you know. It stays in the history with your name and the time.
    #[schema(example = "Saw an identity card", max_length = 200)]
    pub how: String,
}

#[derive(Serialize, ToSchema)]
pub struct AdultSaid {
    pub person_id: Uuid,
    pub birth_date: Option<NaiveDate>,
    /// What staff said. Null when nobody said anything.
    pub adult_said: Option<bool>,
}

/// Say whether somebody without a birth date is an adult. A birth date written down later counts for more.
/// Only a person can do this, and anything but "no" may let them sign in, so it takes one who signed in within the last ten
/// minutes.
#[utoipa::path(put, path = "/v1/people/{id}/adult", operation_id = "sayAdult", tag = "People", params(("id" = Uuid, Path)), request_body = AdultAsk,
    responses((status = 200, body = AdultSaid), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, description = "There is a birth date", body = Problem), (status = 422, body = Problem)))]
pub async fn say(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<AdultAsk>) -> Result<Answer> {
    let mine = caller.clubs("people.write")?;
    caller.person()?;
    let Json(body) = body?;
    if body.adult != Some(false) {
        caller.just_proved()?;
    }
    let how = body.how.trim();
    if how.is_empty() {
        return Err(Error::invalid("how", "Write how you know."));
    }
    if how.chars().count() > 200 {
        return Err(Error::invalid("how", "This is longer than 200 characters."));
    }
    if harbor_core::check::holds_card_number(how) {
        return Err(Error::invalid("how", "This seems to hold a card number. Never write one here."));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("PUT /v1/people/{id}/adult")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let id = people::known_at(tx, id, &mine).await?;
    let was = people::counts_as(tx, id).await?;
    let (birth_date, before): (Option<NaiveDate>, Option<bool>) =
        sqlx::query_as("SELECT birth_date, adult_said FROM people.person WHERE id = $1").bind(id).fetch_one(&mut **tx).await?;
    if birth_date.is_some() {
        return Err(Error::conflict("Their birth date says how old they are."));
    }
    let version: i32 =
        sqlx::query_scalar("UPDATE people.person SET adult_said = $2, version = version + 1, updated_at = now() WHERE id = $1 RETURNING version")
            .bind(id)
            .bind(body.adult)
            .fetch_one(&mut **tx)
            .await?;
    people::turned(tx, &caller, id, &was).await?;
    let actor = caller.actor();
    let after = json!({ "adult_said": body.adult, "reason": how });
    audit(tx, &actor, "person.adult_said", ("person", id), Some(id), Some(json!({ "adult_said": before })), Some(after)).await?;
    event(tx, &actor, "person.updated", ("person", id), version, json!({ "changed": ["adult_said"] })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, version, &AdultSaid { person_id: id, birth_date, adult_said: body.adult })?).await
}
