//! Erasing a person (Article 17): what would go and what has to stay, a second member of staff who agrees, and then
//! the function `privacy.erase` of the database, which looks at everything again itself.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::held::{self, End};
use super::{ids, prints};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::billing::payments;
use crate::billing::provider::{self, Answer as Answered, Ask, Forget, What};
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::keeping::words;

/// The ids of everybody who was erased, outside the database. Ids and nothing else.
pub const LIST: &str = "documents/erased/people.json";

async fn listed(app: &App) -> Result<Vec<Uuid>> {
    Ok(app.files.get(LIST).await?.map(|bytes| serde_json::from_slice(&bytes)).transpose()?.unwrap_or_default())
}

/// Something that has to be settled first.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ErasureStop {
    /// `hold`, `membership`, `owes`, `credit`, `payment`, `refund`, `card`, `dispute` or `there`.
    pub code: String,
    pub text: String,
}

/// One kind of record.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ErasurePart {
    pub what: String,
    pub rows: i64,
}

/// Something that stays, with the reason.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct ErasureStays {
    pub what: String,
    pub rows: i64,
    pub why: String,
    /// The day it goes. Empty when the club has not chosen how long it is kept, or something holds it.
    pub until: Option<NaiveDate>,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct ErasureTask {
    pub id: Uuid,
    pub what: String,
    /// How that system calls them, and why it did not work when Harbor asked it.
    pub note: Option<String>,
    pub done_by: Option<String>,
    pub done_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, Deserialize, FromRow, ToSchema)]
pub struct ErasureAsked {
    pub id: Uuid,
    pub why: String,
    pub asked_by: Option<String>,
    pub asked_by_id: Option<Uuid>,
    pub asked_at: DateTime<Utc>,
    pub agreed_by: Option<String>,
    pub agreed_at: Option<DateTime<Utc>>,
    /// Somebody else could agree, so whoever asked cannot.
    pub others_may_agree: bool,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Erasing {
    /// What has to be settled first. Empty when they can be erased.
    pub stops: Vec<ErasureStop>,
    pub goes: Vec<ErasurePart>,
    pub stays: Vec<ErasureStays>,
    /// Asked for and not done yet.
    pub asked: Option<ErasureAsked>,
    /// When they were erased.
    pub erased_at: Option<DateTime<Utc>>,
    /// They also work here. Their account as staff stays.
    pub works_here: bool,
    /// What staff do in other systems.
    pub elsewhere: Vec<ErasureTask>,
}

fn told(code: &str, about: &str) -> String {
    match code {
        "hold" => format!("Their records are on hold: {about}."),
        "membership" => format!("{about} is not over. End it, or take them off it."),
        "owes" => "They owe money. Collect it or write it off.".into(),
        "credit" => "They have credit. Pay it back or use it up.".into(),
        "payment" => "A payment is not decided yet.".into(),
        "refund" => "A refund is not decided yet.".into(),
        "card" => "They have a page open to store a card.".into(),
        "dispute" => "A bank is still looking at a payment.".into(),
        "there" => "Your current system still runs their data. Erase them there first. The time to answer them does not stop meanwhile.".into(),
        other => format!("Something is not settled: {other}."),
    }
}

async fn stops(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<ErasureStop>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT DISTINCT code, coalesce(about, '') FROM privacy.stops($1) ORDER BY 1, 2").bind(ids).fetch_all(db).await?;
    let mut out: Vec<ErasureStop> = rows.into_iter().map(|(code, about)| ErasureStop { text: told(&code, &about), code }).collect();
    out.dedup_by(|a, b| a.text == b.text);
    Ok(out)
}

/// The person behind a request.
const BY: &str = "SELECT e.id, e.why, e.asked_by->>'name' AS asked_by, (e.asked_by->>'id')::uuid AS asked_by_id, e.asked_at, e.agreed_by->>'name' AS agreed_by, e.agreed_at,
    EXISTS (SELECT 1 FROM platform.staff_who_may('people.write', NULL) d JOIN platform.staff_who_may('settings.manage', NULL) s ON s = d WHERE d IS DISTINCT FROM (e.asked_by->>'id')::uuid) AS others_may_agree
  FROM privacy.erasure e WHERE e.person_id = $1 AND e.done_at IS NULL AND e.stopped_at IS NULL";

async fn look(db: &mut PgConnection, person: Uuid) -> Result<Erasing> {
    let ids = ids(&mut *db, person).await?;
    let first = *ids.first().ok_or_else(|| Error::not_found("person"))?;
    let erased_at: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT erased_at FROM people.person WHERE id = $1").bind(first).fetch_one(&mut *db).await?;
    let (mut goes, mut stays) = (Vec::new(), Vec::new());
    for h in held::all().filter(|h| !h.of.is_empty() && !matches!(h.end, End::Shell)) {
        let rows: i64 = sqlx::query_scalar(fixed(format!("SELECT count(*) FROM {} t WHERE {}", h.table, h.of))).bind(&ids).fetch_one(&mut *db).await?;
        if rows == 0 {
            continue;
        }
        let what = h.what.to_string();
        let mut stay = |why: &str| stays.push(ErasureStays { what: what.clone(), rows, why: why.into(), until: None });
        match h.end {
            End::Goes => goes.push(ErasurePart { what, rows }),
            End::Loose(_) => stay("It stays without their name, for the numbers in reports."),
            End::Books(..) => stay("The club keeps it for its books. It cannot be used for anything else."),
            End::Log => stay("The lines stay. What they say about the person goes."),
            End::Stays(why) => stay(why),
            End::Papers | End::Shell | End::NotAPerson => {}
        }
    }
    // Each paper with its day, and the health answers on it by themselves, as the club keeps those for their own time.
    let papers: Vec<(String, Option<NaiveDate>)> = sqlx::query_as(
        "SELECT d.title, documents.kept_until(d.person_id, d.kind, greatest(documents.day_of(d.created_at, d.club_id), d.good_until)) FROM documents.document d WHERE d.person_id = ANY($1)
         UNION ALL SELECT 'Health answers on ' || d.title, CASE WHEN privacy.health_chosen() THEN documents.kept_until(d.person_id, 'health', greatest(documents.day_of(d.created_at, d.club_id), d.good_until)) END
           FROM documents.document d WHERE d.person_id = ANY($1) AND EXISTS (SELECT 1 FROM documents.answer a WHERE a.document_id = d.id AND a.health) ORDER BY 1",
    )
    .bind(&ids)
    .fetch_all(&mut *db)
    .await?;
    let today = crate::db::today(&mut *db, None).await?;
    for (what, until) in papers {
        match until {
            Some(day) if day <= today => goes.push(ErasurePart { what, rows: 1 }),
            until => stays.push(ErasureStays { what, rows: 1, why: "It may be needed when there is a claim.".into(), until }),
        }
    }
    // An import that waits for staff has files nobody has looked through yet. They go a week after the last work on it.
    let waiting: Vec<(String, i64, NaiveDate)> = sqlx::query_as(
        "SELECT b.name, count(*), (b.updated_at + interval '8 days')::date FROM platform.import_batch b JOIN platform.import_file f ON f.batch_id = b.id
         WHERE b.files_removed_at IS NULL AND b.state NOT IN ('done', 'failed') AND b.created_at < coalesce($1, now()) GROUP BY b.id ORDER BY b.id",
    )
    .bind(erased_at)
    .fetch_all(&mut *db)
    .await?;
    stays.extend(waiting.into_iter().map(|(name, rows, until)| ErasureStays {
        what: format!("Files of the import {name}"),
        rows,
        why: "The import has not ended, and its files may name them. Harbor does not load their row.".into(),
        until: Some(until),
    }));
    let elsewhere = sqlx::query_as(
        "SELECT w.id, w.what, w.note, w.done_by->>'name' AS done_by, w.done_at FROM privacy.elsewhere w JOIN privacy.erasure e ON e.id = w.erasure_id WHERE e.person_id = ANY($1) ORDER BY w.id",
    )
    .bind(&ids)
    .fetch_all(&mut *db)
    .await?;
    let works_here = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform.staff_user u JOIN people.person_contact c ON lower(c.value) = lower(u.email) AND c.kind = 'email' WHERE c.person_id = ANY($1))",
    )
    .bind(&ids)
    .fetch_one(&mut *db)
    .await?;
    let stops = if erased_at.is_some() { Vec::new() } else { stops(&mut *db, &ids).await? };
    let asked = sqlx::query_as(fixed(BY.into())).bind(first).fetch_optional(&mut *db).await?;
    Ok(Erasing { stops, goes, stays, asked, erased_at, works_here, elsewhere })
}

fn may(caller: &Caller) -> Result<()> {
    caller.need("people.write")?;
    caller.need("settings.manage")?;
    caller.person().map(drop)
}

/// What would be deleted when this person is erased, what has to stay and until when, and what has to be settled first.
#[utoipa::path(get, path = "/v1/people/{id}/erasure", operation_id = "readErasure", tag = "Privacy", params(("id" = Uuid, Path)),
    responses((status = 200, body = Erasing), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Erasing>> {
    may(&caller)?;
    let mut db = app.pool.acquire().await?;
    Ok(Json(look(&mut db, id).await?))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AskToErase {
    /// Such as "Asked by email on 4 May". Nothing about the person.
    pub why: String,
}

fn blocked(stops: &[ErasureStop]) -> Error {
    Error::because(409, "not_settled", stops.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" "))
}

/// Ask for a person to be erased. Nothing is deleted before a second member of staff agreed.
#[utoipa::path(post, path = "/v1/people/{id}/erasure", operation_id = "askToErase", tag = "Privacy", params(("id" = Uuid, Path)), request_body = AskToErase,
    responses((status = 202, body = Erasing), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn ask(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<AskToErase>) -> Result<Answer> {
    may(&caller)?;
    caller.proved_person()?;
    let why = words("why", &body.why, "Say who asked for it, and when.")?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/people/{id}/erasure"));
    let tx = &mut change.tx;
    let person = *ids(tx, id).await?.first().ok_or_else(|| Error::not_found("person"))?;
    let gone: bool = sqlx::query_scalar("SELECT erased_at IS NOT NULL FROM people.person WHERE id = $1 FOR UPDATE").bind(person).fetch_one(&mut **tx).await?;
    if gone {
        return Err(Error::conflict("This person was erased already."));
    }
    let (erasure, actor) = (Uuid::now_v7(), caller.actor());
    let new = sqlx::query(
        "INSERT INTO privacy.erasure (id, person_id, why, asked_by) VALUES ($1, $2, $3, $4) ON CONFLICT (person_id) WHERE done_at IS NULL AND stopped_at IS NULL DO NOTHING",
    )
    .bind(erasure)
    .bind(person)
    .bind(&why)
    .bind(&actor)
    .execute(&mut **tx)
    .await?;
    if new.rows_affected() == 0 {
        return Err(Error::conflict("This was requested already."));
    }
    audit(tx, &actor, "erasure.asked", ("person", person), Some(person), None, Some(json!({ "reason": why }))).await?;
    event(tx, &actor, "erasure.asked", ("erasure", erasure), 1, json!({ "person_id": person })).await?;
    let said = look(tx, person).await?;
    change.finish(&app, Answer::unversioned(StatusCode::ACCEPTED, &said)?).await
}

/// Agree that a person is erased. It takes another member of staff than who asked, unless there is only one. What is
/// deleted cannot be brought back.
#[utoipa::path(post, path = "/v1/people/{id}/erasure/agree", operation_id = "agreeToErase", tag = "Privacy", params(("id" = Uuid, Path)),
    responses((status = 202, body = Erasing), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn agree(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    may(&caller)?;
    caller.proved_person()?;
    let staff = caller.person()?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/people/{id}/erasure/agree"));
    let tx = &mut change.tx;
    let ids = ids(tx, id).await?;
    let person = *ids.first().ok_or_else(|| Error::not_found("person"))?;
    sqlx::query("SELECT 1 FROM privacy.erasure WHERE person_id = $1 AND done_at IS NULL AND stopped_at IS NULL FOR UPDATE")
        .bind(person)
        .execute(&mut **tx)
        .await?;
    let asked: Option<ErasureAsked> = sqlx::query_as(fixed(BY.into())).bind(person).fetch_optional(&mut **tx).await?;
    let asked = asked.ok_or_else(|| Error::not_found("request"))?;
    if asked.agreed_at.is_some() {
        return Err(Error::conflict("This was approved already."));
    }
    if asked.others_may_agree && asked.asked_by_id == Some(staff) {
        return Err(Error::conflict("You asked for this yourself, so another person has to approve."));
    }
    // Harbor waits for the other system by itself, so that one can be agreed to before.
    let stops: Vec<ErasureStop> = stops(tx, &ids).await?.into_iter().filter(|s| s.code != "there").collect();
    if !stops.is_empty() {
        return Err(blocked(&stops));
    }
    let actor = caller.actor();
    sqlx::query("UPDATE privacy.erasure SET agreed_by = $2, agreed_at = now() WHERE id = $1").bind(asked.id).bind(&actor).execute(&mut **tx).await?;
    audit(tx, &actor, "erasure.agreed", ("person", person), Some(person), None, None).await?;
    let said = look(tx, person).await?;
    let answer = change.finish(&app, Answer::unversioned(StatusCode::ACCEPTED, &said)?).await?;
    app.start(Job::Erase(asked.id)).await?;
    Ok(answer)
}

/// Take a request to erase somebody back, as long as it is not done.
#[utoipa::path(post, path = "/v1/people/{id}/erasure/stop", operation_id = "stopErasing", tag = "Privacy", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn stop(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    may(&caller)?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/people/{id}/erasure/stop"));
    let tx = &mut change.tx;
    let person = *ids(tx, id).await?.first().ok_or_else(|| Error::not_found("person"))?;
    let erasure: Option<Uuid> =
        sqlx::query_scalar("UPDATE privacy.erasure SET stopped_at = now() WHERE person_id = $1 AND done_at IS NULL AND stopped_at IS NULL RETURNING id")
            .bind(person)
            .fetch_optional(&mut **tx)
            .await?;
    let erasure = erasure.ok_or_else(|| Error::not_found("request"))?;
    let actor = caller.actor();
    audit(tx, &actor, "erasure.stopped", ("person", person), Some(person), None, None).await?;
    event(tx, &actor, "erasure.stopped", ("erasure", erasure), 2, json!({ "person_id": person })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// Say that the system that still runs this person has erased them. Harbor then erases them too.
#[utoipa::path(post, path = "/v1/people/{id}/erasure/gone-there", operation_id = "confirmErasedThere", tag = "Privacy", params(("id" = Uuid, Path)),
    responses((status = 202, body = Erasing), (status = 404, body = Problem)))]
pub async fn gone_there(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    may(&caller)?;
    caller.proved_person()?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/people/{id}/erasure/gone-there"));
    let tx = &mut change.tx;
    let person = *ids(tx, id).await?.first().ok_or_else(|| Error::not_found("person"))?;
    let erasure: Option<(Uuid, bool)> = sqlx::query_as(
        "UPDATE privacy.erasure SET gone_there_at = coalesce(gone_there_at, now()) WHERE person_id = $1 AND done_at IS NULL AND stopped_at IS NULL RETURNING id, agreed_at IS NOT NULL",
    )
    .bind(person)
    .fetch_optional(&mut **tx)
    .await?;
    let (erasure, agreed) = erasure.ok_or_else(|| Error::not_found("request"))?;
    audit(tx, &caller.actor(), "erasure.gone_there", ("person", person), Some(person), None, None).await?;
    let said = look(tx, person).await?;
    let answer = change.finish(&app, Answer::unversioned(StatusCode::ACCEPTED, &said)?).await?;
    if agreed {
        app.start(Job::Erase(erasure)).await?;
    }
    Ok(answer)
}

/// Mark something in another system as done.
#[utoipa::path(post, path = "/v1/erasure-tasks/{id}/done", operation_id = "finishErasureTask", tag = "Privacy", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem)))]
pub async fn done(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    may(&caller)?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/erasure-tasks/{id}/done"));
    let tx = &mut change.tx;
    let actor = caller.actor();
    let done = sqlx::query("UPDATE privacy.elsewhere SET done_by = $2, done_at = now(), note = NULL WHERE id = $1 AND done_at IS NULL")
        .bind(id)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(Error::not_found("task"));
    }
    audit(tx, &actor, "erasure_task.done", ("erasure_task", id), None, None, None).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

/// What staff have to do by hand, worked out while the rows are still there.
async fn other_systems(db: &mut PgConnection, erasure: Uuid, ids: &[Uuid]) -> sqlx::Result<()> {
    let list: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT what FROM (
           SELECT 'The system before, ' || r.system || ': erase them there if it still has them' AS what FROM people.person_external_ref r WHERE r.person_id = ANY($1)
           UNION ALL SELECT 'Connected program ' || w.name || ': check that it erased them too' FROM platform.webhook_endpoint w WHERE w.switched_off_at IS NULL
           UNION ALL SELECT 'Sender of messages ' || a.name || ': check how long it keeps what it sent' FROM messages.message m JOIN messages.adapter a ON a.id = m.adapter_id WHERE m.person_id = ANY($1) AND m.sent_at IS NOT NULL) x ORDER BY 1",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    for what in list {
        sqlx::query("INSERT INTO privacy.elsewhere (id, erasure_id, what) VALUES ($1, $2, $3)")
            .bind(Uuid::now_v7())
            .bind(erasure)
            .bind(what)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

#[derive(FromRow)]
struct Stored {
    provider: String,
    token_ref: String,
    payer_ref: Option<String>,
    provider_account_id: Option<Uuid>,
}

/// Saves the questions that take their cards and bank accounts away at the payment provider. They are asked once the
/// erasing is saved. Whatever a provider does not do is left for staff, with the number it knows the payer by.
async fn stored_cards(tx: &mut PgConnection, erasure: Uuid, ids: &[Uuid]) -> Result<Vec<Ask>> {
    let methods: Vec<Stored> = sqlx::query_as(
        // The same card is there once however many clubs have it, and is asked about where it is known to work.
        "SELECT DISTINCT ON (m.provider, m.token_ref) m.provider, m.token_ref, m.payer_ref,
           (SELECT v.id FROM billing.provider_account v WHERE v.club_id = a.club_id AND v.provider = m.provider ORDER BY (v.state = 'on') DESC, (m.kind = ANY(v.kinds)) DESC, v.id LIMIT 1) AS provider_account_id
         FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = ANY($1)
         ORDER BY m.provider, m.token_ref, (m.works_at = billing.place(a.club_id, m.provider, m.kind)) DESC NULLS LAST, EXISTS (SELECT 1 FROM billing.provider_account v WHERE v.club_id = a.club_id AND v.provider = m.provider AND v.state = 'on') DESC, m.id",
    )
    .bind(ids)
    .fetch_all(&mut *tx)
    .await?;
    let mut asks = Vec::new();
    for m in methods {
        let ask = match m.provider_account_id {
            Some(id) => {
                let account = payments::provider_account(tx, id).await?;
                let what = What::Forget(Forget { token: m.token_ref, payer: m.payer_ref.clone() });
                Some(payments::question(tx, &account, "forget", erasure, what).await?)
            }
            None => None,
        };
        sqlx::query("INSERT INTO privacy.elsewhere (id, erasure_id, what, note, ask_id) VALUES ($1, $2, $3, $4, $5)")
            .bind(Uuid::now_v7())
            .bind(erasure)
            .bind(format!("Payment provider: remove the stored card or account at {}", provider::name(&m.provider)))
            .bind(m.payer_ref.map(|p| format!("The payer there: {p}")))
            .bind(ask.as_ref().map(|a| a.id))
            .execute(&mut *tx)
            .await?;
        asks.extend(ask);
    }
    Ok(asks)
}

/// What a provider said about taking a card away. Only a clear yes counts as done.
pub async fn card_gone(tx: &mut PgConnection, ask: Uuid, said: &Answered) -> Result<()> {
    match said {
        Answered::Forgotten => {
            sqlx::query("UPDATE privacy.elsewhere SET done_by = $2, done_at = now(), note = NULL WHERE ask_id = $1 AND done_at IS NULL")
                .bind(ask)
                .bind(json!({ "kind": "clock", "name": "Harbor" }))
                .execute(&mut *tx)
                .await?;
        }
        Answered::Refused { why } => {
            sqlx::query("UPDATE privacy.elsewhere SET note = concat_ws('. ', note, $2) WHERE ask_id = $1 AND done_at IS NULL")
                .bind(ask)
                .bind(format!("It was not removed: {why}"))
                .execute(&mut *tx)
                .await?;
        }
        // Nobody knows yet, so it is asked again each day.
        _ => return Ok(()),
    }
    // The question named the card.
    sqlx::query("UPDATE billing.provider_ask SET body = '{}' WHERE id = $1").bind(ask).execute(tx).await?;
    Ok(())
}

/// Puts the questions about stored cards that have no clear answer yet.
async fn ask_again(app: &App) -> Result<()> {
    let open: Vec<Value> = sqlx::query_scalar(
        "SELECT body FROM billing.provider_ask WHERE what = 'forget' AND body <> '{}' AND created_at < now() - interval '10 minutes' ORDER BY id LIMIT 500",
    )
    .fetch_all(&app.pool)
    .await?;
    for body in open {
        send(app, serde_json::from_value(body)?).await;
    }
    Ok(())
}

async fn send(app: &App, ask: Ask) {
    if let Err(e) = payments::send(app, ask).await {
        tracing::error!(error = %e, "a payment provider could not be asked to remove a stored card, and is asked again");
    }
}

/// Erases one person that a second member of staff agreed to, and then lets go of the files.
pub async fn run(app: &App, erasure: Uuid) -> Result<()> {
    now(app, erasure).await?;
    after(app).await
}

/// What follows once one or more people were erased.
pub(super) async fn after(app: &App) -> Result<()> {
    finish(app).await?;
    // Papers whose day has come go now, and the others on theirs.
    app.start(Job::Keep).await?;
    crate::seal::store_cuts(app).await
}

pub(super) async fn now(app: &App, erasure: Uuid) -> Result<()> {
    now_or_again(app, erasure, 5).await
}

async fn now_or_again(app: &App, erasure: Uuid, left: u8) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let person: Option<(Uuid, Value, bool)> = sqlx::query_as(
        "SELECT person_id, agreed_by, again FROM privacy.erasure WHERE id = $1 AND agreed_at IS NOT NULL AND done_at IS NULL AND stopped_at IS NULL FOR UPDATE",
    )
    .bind(erasure)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((person, actor, again)) = person {
        let ids = ids(&mut tx, person).await?;
        // In the order everything else in Harbor takes them.
        sqlx::query("SELECT 1 FROM billing.account WHERE person_id = ANY($1) ORDER BY id FOR UPDATE").bind(&ids).execute(&mut *tx).await?;
        sqlx::query("SELECT 1 FROM people.person WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&ids).execute(&mut *tx).await?;
        // Another record may have become one with theirs while this waited. What is kept and asked below is about
        // all of them, so it begins again. Whoever still changes them after that is tried again the next day.
        if self::ids(&mut tx, person).await? != ids {
            tx.rollback().await?;
            if left == 0 {
                return Err(Error::conflict("Their records are being changed. Try again in a moment."));
            }
            return Box::pin(now_or_again(app, erasure, left - 1)).await;
        }
        let stops = stops(&mut tx, &ids).await?;
        if !stops.is_empty() && !again {
            // Something changed since it was agreed to. The page says what, and it is tried again each day.
            tracing::warn!(erasure = %erasure, "a person cannot be erased yet");
            return Ok(());
        }
        prints::keep(&mut tx, erasure, &ids).await?;
        let asks = stored_cards(&mut tx, erasure, &ids).await?;
        other_systems(&mut tx, erasure, &ids).await?;
        let told: Value = sqlx::query_scalar("SELECT privacy.erase($1)").bind(erasure).fetch_one(&mut *tx).await?;
        audit(&mut tx, &actor, "person.erased", ("person", person), Some(person), None, Some(json!({ "rows": told["counts"] }))).await?;
        let versions: Vec<(Uuid, i32)> =
            sqlx::query_as("SELECT id, version FROM people.person WHERE id = ANY($1) ORDER BY id").bind(&ids).fetch_all(&mut *tx).await?;
        for (id, version) in versions {
            event(&mut tx, &actor, "person.erased", ("person", id), version, json!({ "person_id": id })).await?;
        }
        tx.commit().await?;
        for ask in asks {
            send(app, ask).await;
        }
        for session in told["sessions"].as_array().into_iter().flatten().filter_map(|s| s.as_str()?.parse().ok()) {
            if let Err(e) = places(app, session).await {
                tracing::error!(session = %session, error = %e, "nobody was moved up from the waitlist");
            }
        }
    }
    Ok(())
}

/// A place in a class is free again.
async fn places(app: &App, session: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let by = crate::schedule::By::from(json!({ "kind": "clock", "name": "Harbor" }));
    crate::schedule::sessions::held(&mut tx, &by, session).await?;
    crate::schedule::bookings::promote(&mut tx, &by, session).await?;
    tx.commit().await?;
    Ok(())
}

/// What is left to do outside the database: the list of ids, and files that go. Whatever fails is tried again each day.
pub async fn finish(app: &App) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key("the list of who was erased")).execute(&mut *tx).await?;
    let new: Vec<(Uuid, Vec<Uuid>)> =
        sqlx::query_as("SELECT id, privacy.ids_of(person_id) FROM privacy.erasure WHERE done_at IS NOT NULL AND listed_at IS NULL ORDER BY id")
            .fetch_all(&mut *tx)
            .await?;
    if !new.is_empty() {
        let mut list = listed(app).await?;
        list.extend(new.iter().flat_map(|(_, ids)| ids));
        list.sort();
        list.dedup();
        app.files.put(LIST, serde_json::to_vec(&list)?).await?;
        super::moved::take_out(app, &new.iter().flat_map(|(_, ids)| ids).copied().collect::<Vec<_>>()).await?;
        let done: Vec<Uuid> = new.iter().map(|n| n.0).collect();
        sqlx::query("UPDATE privacy.erasure SET listed_at = now() WHERE id = ANY($1)").bind(done).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    let files: Vec<String> =
        sqlx::query_scalar("SELECT object_key FROM privacy.file_to_go ORDER BY tried_at NULLS FIRST, object_key LIMIT 5000").fetch_all(&app.pool).await?;
    for key in files {
        // Files for the outside are never kept in a copy of the demo, and only a Harbor on one machine has an outbox.
        if (key.starts_with("outbox/") && (app.team.is_some() || app.place.is_some())) || (key.starts_with("outgoing/") && app.place.is_some()) {
            sqlx::query("DELETE FROM privacy.file_to_go WHERE object_key = $1").bind(&key).execute(&app.pool).await?;
            continue;
        }
        match app.files.let_go(&key).await {
            Ok(()) => sqlx::query("DELETE FROM privacy.file_to_go WHERE object_key = $1").bind(&key).execute(&app.pool).await?,
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "a file of an erased person is still there");
                sqlx::query("UPDATE privacy.file_to_go SET tries = tries + 1, tried_at = now() WHERE object_key = $1").bind(&key).execute(&app.pool).await?
            }
        };
    }
    Ok(())
}

/// Erases everybody again who was erased and is here again, because the database was put back to an earlier time.
/// Done before anything is answered: when the program starts, and before a team that was put back is opened.
pub async fn again(app: &App) -> Result<usize> {
    let listed = listed(app).await?;
    if listed.is_empty() {
        return Ok(0);
    }
    let back: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM people.person WHERE id = ANY($1) AND erased_at IS NULL AND merged_into IS NULL ORDER BY id")
        .bind(&listed)
        .fetch_all(&app.pool)
        .await?;
    let actor = json!({ "kind": "clock", "name": "Harbor" });
    for person in &back {
        let mut tx = app.pool.begin().await?;
        sqlx::query("UPDATE privacy.erasure SET stopped_at = now() WHERE person_id = $1 AND done_at IS NULL AND stopped_at IS NULL")
            .bind(person)
            .execute(&mut *tx)
            .await?;
        let erasure = Uuid::now_v7();
        sqlx::query("INSERT INTO privacy.erasure (id, person_id, why, asked_by, agreed_by, agreed_at, again) VALUES ($1, $2, 'The database was put back', $3, $3, now(), true)")
            .bind(erasure)
            .bind(person)
            .bind(&actor)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        now(app, erasure).await?;
    }
    // Their files can wait for the daily work. The person cannot.
    if !back.is_empty()
        && let Err(e) = finish(app).await
    {
        tracing::error!(error = %e, "files of erased people are still there");
    }
    Ok(back.len())
}

/// Once a day: what could not be done before, and what became possible since.
pub async fn daily(app: &App) -> Result<()> {
    again(app).await?;
    let left: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM privacy.erasure WHERE agreed_at IS NOT NULL AND done_at IS NULL AND stopped_at IS NULL ORDER BY id")
            .fetch_all(&app.pool)
            .await?;
    for erasure in left {
        // One that fails does not keep the others.
        if let Err(e) = run(app, erasure).await {
            tracing::error!(erasure = %erasure, error = %e, "a person who was to be erased is still there");
        }
    }
    sqlx::query("SELECT privacy.after_papers()").execute(&app.pool).await?;
    ask_again(app).await?;
    finish(app).await
}
