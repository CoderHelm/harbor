//! What was done against the rules, and what waits for a second person because it goes far against them.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as Stored;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::changes::{self, Made, NewChange, Prepared, Wanted, holder, prepare, save};
use super::words::describe;
use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::billing::slips::decided;
use crate::catalog;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result, Sent};

/// How far a change goes against the rules.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Given {
    /// What is not asked for that the rule asks for.
    pub minor: i64,
    /// Days more, or sooner, than the rule allows.
    pub days: i64,
}

/// The rule by which a second person has to say yes at this club, when one does.
pub(super) async fn needs_two(db: &mut PgConnection, club: Uuid, today: NaiveDate, given: Given, currency: &str) -> Result<Option<String>> {
    let rules = catalog::rules(db, club, today).await?;
    let Some(limit) = rules.exceptions() else { return Ok(None) };
    let over = limit.money("second_amount").is_some_and(|(most, of)| of == currency && given.minor > most);
    let over = over || limit.number("second_days").is_some_and(|most| given.days > most);
    Ok(over.then(|| limit.title.clone()))
}

fn broken(p: &Prepared) -> Vec<String> {
    p.worked.says.iter().filter(|s| !s.ok).map(|s| s.text.clone()).collect()
}

/// Saves a change that goes against the rules and keeps what was set aside, or lets it wait for a second person.
pub(super) async fn keep(tx: &mut PgConnection, caller: &Caller, p: &Prepared, ask: &NewChange) -> Result<(StatusCode, Made)> {
    let club = p.record.row.club_id;
    caller.may_except(club)?;
    let by = caller.person()?;
    let waits = needs_two(tx, club, p.record.today, p.worked.given, &p.record.row.currency).await?.is_some();
    if waits {
        let other = "SELECT EXISTS (SELECT FROM memberships.exception WHERE membership_id = $1 AND state = 'waiting')";
        if sqlx::query_scalar(other).bind(p.record.row.id).fetch_one(&mut *tx).await? {
            return Err(Error::conflict("Another exception for this membership waits for an answer. That one has to be answered first."));
        }
    }
    let made = if waits {
        let (title, text) = describe(&p.worked.what, &p.record, &p.names);
        let id = Uuid::now_v7();
        Made { id, membership_id: p.record.row.id, version: p.record.row.version, on: p.worked.on, state: "waiting".into(), title, text }
    } else {
        decided(tx, club, p.record.row.id, &p.worked.what, &caller.actor()).await?;
        save(tx, &caller.actor(), p, None).await?
    };
    // The day that was meant stays the day, also when the answer comes later.
    let mut asked = ask.clone();
    match &mut asked.change {
        Wanted::Cancel { last_day } | Wanted::BuyOut { last_day, .. } => *last_day = Some(p.worked.on - Duration::days(1)),
        Wanted::CoolOff => {}
        _ => asked.on = Some(p.worked.on),
    }
    let id = if waits { made.id } else { Uuid::now_v7() };
    sqlx::query(
        "INSERT INTO memberships.exception (id, membership_id, club_id, ask, title, text, broken, gives_up_minor, over_days, currency, state, change_id, asked_by, asked_by_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(id)
    .bind(p.record.row.id)
    .bind(club)
    .bind(Stored(&asked))
    .bind(&made.title)
    .bind(&made.text)
    .bind(broken(p))
    .bind(p.worked.given.minor)
    .bind(p.worked.given.days as i32)
    .bind(&p.record.row.currency)
    .bind(if waits { "waiting" } else { "made" })
    .bind((!waits).then_some(made.id))
    .bind(caller.actor())
    .bind(by)
    .execute(&mut *tx)
    .await?;
    if waits {
        let person = holder(&p.record, &p.before.life);
        let after = json!({ "exception": id, "change": p.worked.what.kind(), "on": made.on, "says": made.text });
        audit(tx, &caller.actor(), "membership.exception_asked", ("membership", p.record.row.id), person, None, Some(after)).await?;
        let data = json!({ "exception_id": id, "kind": p.worked.what.kind() });
        event(tx, &caller.actor(), "membership.exception_waits", ("membership", p.record.row.id), made.version, data).await?;
    }
    Ok((if waits { StatusCode::ACCEPTED } else { StatusCode::CREATED }, made))
}

#[derive(Serialize, FromRow, ToSchema)]
#[schema(as = MembershipException)]
pub struct Exception {
    pub id: Uuid,
    pub membership_id: Uuid,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub club_id: Uuid,
    pub club: String,
    pub title: String,
    pub text: String,
    /// What the rules say about it, one line for each that was set aside.
    pub broken: Vec<String>,
    /// What the member does not pay because of it.
    pub gives_up_minor: i64,
    /// Days more, or sooner, than the rules allow.
    pub over_days: i32,
    pub currency: String,
    /// Why, in the words of whoever asked.
    pub reason: String,
    /// `waiting`, `made` or `refused`.
    pub state: String,
    pub asked_by: String,
    pub asked_at: DateTime<Utc>,
    /// The second person, where one was needed.
    pub answered_by: Option<String>,
    pub answered_at: Option<DateTime<Utc>>,
    pub note: Option<String>,
    /// Whether you may answer it. Nobody answers their own.
    pub yours_to_answer: bool,
}

#[derive(Serialize, ToSchema)]
#[schema(as = MembershipExceptions)]
pub struct Exceptions {
    pub exceptions: Vec<Exception>,
    /// Send this back as `after` for more.
    pub next: Option<Uuid>,
    /// How many wait for a second person, for the same club.
    pub waiting: i64,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Which {
    pub club_id: Option<Uuid>,
    /// `waiting`, `made` or `refused`.
    pub state: Option<String>,
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

const ROWS: &str = "SELECT e.id, e.membership_id, who.id AS person_id, who.first_name || ' ' || who.last_name AS person, e.club_id, c.name AS club, e.title, e.text, e.broken,
    e.gives_up_minor, e.over_days, e.currency::text AS currency, coalesce(nullif(e.ask ->> 'reason', ''), r.name, '') AS reason, e.state, e.asked_by ->> 'name' AS asked_by, e.asked_at,
    e.answered_by ->> 'name' AS answered_by, e.answered_at, e.note,
    e.state = 'waiting' AND e.asked_by_id <> $1 AND e.club_id = ANY($2) AS yours_to_answer
  FROM memberships.exception e JOIN platform.club c ON c.id = e.club_id LEFT JOIN memberships.reason r ON r.id::text = e.ask ->> 'reason_id'
  LEFT JOIN LATERAL (SELECT p.id, p.first_name, p.last_name FROM memberships.membership_person m JOIN people.person p ON p.id = m.person_id
    WHERE m.membership_id = e.membership_id AND m.role = 'holder' ORDER BY m.starts_on DESC, m.id LIMIT 1) who ON true";

/// The list says what was given up across a club, so seeing one member's membership is not enough for it.
const SEEN_BY: &[&str] = &["memberships.write", "memberships.except", "billing.read"];

/// The clubs whose exceptions somebody may answer.
async fn answers_at(db: &mut PgConnection, caller: &Caller) -> Result<Vec<Uuid>> {
    if caller.person().is_err() {
        return Ok(Vec::new());
    }
    Ok(match caller.clubs("memberships.except") {
        Err(_) => Vec::new(),
        Ok(Some(at)) => at,
        Ok(None) => sqlx::query_scalar("SELECT id FROM platform.club").fetch_all(db).await?,
    })
}

/// What was done against the rules, latest first, and what waits for a second person.
#[utoipa::path(get, path = "/v1/membership-exceptions", operation_id = "listMembershipExceptions", tag = "Memberships", params(Which),
    responses((status = 200, body = Exceptions)))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<Which>) -> Result<Json<Exceptions>> {
    let clubs = overlap(caller.clubs("memberships.read")?, caller.clubs_of(SEEN_BY)?);
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut db = app.pool.acquire().await?;
    let mine = answers_at(&mut db, &caller).await?;
    let sql = format!(
        "{ROWS} WHERE ($3::uuid[] IS NULL OR e.club_id = ANY($3)) AND ($4::uuid IS NULL OR e.club_id = $4) AND ($5::text IS NULL OR e.state = $5) AND ($6::uuid IS NULL OR e.id < $6)
         ORDER BY e.id DESC LIMIT $7"
    );
    let mut exceptions: Vec<Exception> = sqlx::query_as(crate::db::fixed(sql))
        .bind(caller.id())
        .bind(mine)
        .bind(&clubs)
        .bind(q.club_id)
        .bind(&q.state)
        .bind(q.after)
        .bind(limit + 1)
        .fetch_all(&mut *db)
        .await?;
    let more = exceptions.len() as i64 > limit;
    exceptions.truncate(limit as usize);
    let next = exceptions.last().filter(|_| more).map(|e| e.id);
    let waiting = sqlx::query_scalar(
        "SELECT count(*) FROM memberships.exception WHERE state = 'waiting' AND ($1::uuid[] IS NULL OR club_id = ANY($1)) AND ($2::uuid IS NULL OR club_id = $2)",
    )
    .bind(&clubs)
    .bind(q.club_id)
    .fetch_one(&mut *db)
    .await?;
    Ok(Json(Exceptions { exceptions, next, waiting }))
}

#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = ExceptionAnswer)]
pub struct Said {
    pub approved: bool,
    /// Needed for a no.
    pub note: Option<String>,
}

/// Say yes or no to an exception that waits. It takes `memberships.except`, a person, and somebody else than who asked. With a yes the change is made as it was asked for, or not at all when it would now go further against the rules.
#[utoipa::path(post, path = "/v1/membership-exceptions/{id}/answer", operation_id = "answerMembershipException", tag = "Memberships", params(("id" = Uuid, Path)), request_body = Said,
    responses((status = 200, body = Exception), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn answer(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<Said>) -> Result<Answer> {
    caller.need_any(&["memberships.except"])?;
    let by = caller.person()?;
    let Json(body) = body?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/membership-exceptions/{id}/answer")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    type Row = (Uuid, Uuid, String, Uuid, Value, Stored<NewChange>, i64, i32);
    let row: Option<Row> = sqlx::query_as(
        "SELECT membership_id, club_id, state, asked_by_id, asked_by, ask, gives_up_minor, over_days FROM memberships.exception WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (membership, club, state, asker, asked_by, Stored(ask), minor, days) = row.ok_or_else(|| Error::not_found("exception"))?;
    caller.need_of("memberships.except", club, "exception")?;
    if state != "waiting" {
        return Err(Error::conflict("This was answered already."));
    }
    if asker == by {
        return Err(Error::forbidden("Somebody else has to answer this. You asked for it."));
    }
    let note = body.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let note = match note {
        Some(n) => Some(changes::reason(n).map_err(|_| Error::invalid("note", "Keep it under 500 characters, and without a card number."))?),
        None if body.approved => None,
        None => return Err(Error::invalid("note", "Say why not. Whoever asked reads it.")),
    };
    let mut made = None;
    if body.approved {
        let p = prepare(tx, &caller, ask.change.right(), membership, &ask).await.map_err(|e| match e {
            Error::Told(no) if no.status == 422 => {
                Error::conflict(format!("It can no longer be done as it was asked for. {} Say no, and have it asked for again.", no.detail))
            }
            other => other,
        })?;
        changes::price_was_shown(&p, &ask)?;
        if changes::other_payer(&p.record, &p.before.life, p.worked.on, &p.worked.what) {
            caller.proved_person()?;
        }
        if p.record.row.club_id != club || p.worked.given.minor > minor || p.worked.given.days > i64::from(days) {
            return Err(Error::conflict(
                "The membership is not as it was, and this would now go further against the rules. Say no, and have it asked for again.",
            ));
        }
        decided(tx, club, p.record.row.id, &p.worked.what, &caller.actor()).await?;
        made = Some(save(tx, &asked_by, &p, None).await?.id);
    }
    sqlx::query(
        "UPDATE memberships.exception SET state = $2, change_id = $3, answered_by = $4, answered_by_id = $5, answered_at = now(), note = $6 WHERE id = $1",
    )
    .bind(id)
    .bind(if body.approved { "made" } else { "refused" })
    .bind(made)
    .bind(caller.actor())
    .bind(by)
    .bind(&note)
    .execute(&mut **tx)
    .await?;
    let sql = format!("{ROWS} WHERE e.id = $3");
    let e: Exception = sqlx::query_as(crate::db::fixed(sql)).bind(by).bind(Vec::<Uuid>::new()).bind(id).fetch_one(&mut **tx).await?;
    let after = json!({ "exception": id, "approved": body.approved, "note": note, "says": e.text });
    audit(tx, &caller.actor(), "membership.exception_answered", ("membership", membership), e.person_id, None, Some(after)).await?;
    let version: i32 = sqlx::query_scalar("SELECT version FROM memberships.membership WHERE id = $1").bind(membership).fetch_one(&mut **tx).await?;
    let data = json!({ "exception_id": id, "approved": body.approved, "change_id": made });
    event(tx, &caller.actor(), "membership.exception_answered", ("membership", membership), version, data).await?;
    let answer = Answer::new(StatusCode::OK, version, &e)?;
    change.finish(&app, answer).await
}
