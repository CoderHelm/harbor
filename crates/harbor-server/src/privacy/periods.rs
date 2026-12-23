//! How long each kind of record is kept. Nothing goes by itself before a person has chosen it.

use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::erase;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event, expected_version};
use crate::db::today;
use crate::error::{Error, Problem, Result};

struct Kind {
    code: &'static str,
    title: &'static str,
    /// What happens when the time is up.
    then: &'static str,
    /// A proposal, in months. No proposal where a law of the club's country decides.
    proposal: Option<i32>,
    ask: &'static str,
}

const KINDS: &[Kind] = &[
    Kind {
        code: "former",
        title: "Former members",
        then: "They are erased, counted from their last membership, visit, booking or payment.",
        proposal: Some(36),
        ask: "Ask your lawyer how long a claim is still possible.",
    },
    Kind {
        code: "leads",
        title: "People who never joined",
        then: "They are erased, counted from the last contact with the club.",
        proposal: Some(12),
        ask: "Ask yourself how long an offer is still of use to them.",
    },
    Kind {
        code: "visits",
        title: "Visits",
        then: "The visit stays for the numbers, without the name.",
        proposal: Some(24),
        ask: "Ask your insurer whether it needs them for longer.",
    },
    Kind {
        code: "bookings",
        title: "Bookings",
        then: "The booking is deleted. The class keeps how many came.",
        proposal: Some(24),
        ask: "Keep them as long as a fee can be questioned.",
    },
    Kind {
        code: "messages",
        title: "Messages",
        then: "The text and the address are deleted.",
        proposal: Some(12),
        ask: "Keep them as long as you may have to show what you wrote.",
    },
    Kind {
        code: "requests",
        title: "Privacy requests",
        then: "The request and the answer are deleted, counted from the answer.",
        proposal: Some(36),
        ask: "Ask your lawyer how long you may have to show that you answered.",
    },
    Kind {
        code: "log",
        title: "Details in the audit log",
        then: "The line stays with who, when and what was done. The values before and after go.",
        proposal: Some(24),
        ask: "Ask your accountant whether changes to bills have to be shown for longer.",
    },
    Kind {
        code: "imports",
        title: "Problems of an import",
        then: "The list of rows that were refused is deleted.",
        proposal: Some(3),
        ask: "Keep it until the import is checked.",
    },
    Kind {
        code: "books",
        title: "Names on bills of erased people",
        then: "The name and address on the bill go. Numbers, amounts and dates stay.",
        proposal: None,
        ask: "Ask your accountant. The law of your country sets how long bills are kept.",
    },
    Kind {
        code: "prints",
        title: "Prints of erased people",
        then: "The print is deleted. After that an import from an old system can bring the person back, and Harbor does not notice.",
        proposal: Some(24),
        ask: "Keep them while an old system or an old file still has them.",
    },
    Kind {
        code: "moves",
        title: "Files of a move",
        then: "The files are deleted, counted from the day the move was closed. What billing needs as proof stays in Harbor.",
        proposal: Some(3),
        ask: "Keep them until the first bills after the move are checked.",
    },
];

#[derive(Serialize, ToSchema)]
pub struct Period {
    /// `former`, `leads`, `visits`, `bookings`, `messages`, `requests`, `log`, `imports`, `books`, `prints` or `moves`.
    pub kind: String,
    pub title: String,
    pub then: String,
    /// How many months the club keeps it. Empty when nobody has chosen.
    pub months: Option<i32>,
    /// It goes by itself when its time is up.
    pub by_itself: bool,
    /// A proposal and no legal advice. Empty where a law decides.
    pub proposal: Option<i32>,
    pub ask: String,
    pub chosen_by: Option<String>,
    pub chosen_at: Option<DateTime<Utc>>,
    /// When something last went, and how much on that day.
    pub last_ran_at: Option<DateTime<Utc>>,
    pub last_went: Option<i64>,
    pub version: i32,
}

#[derive(FromRow)]
struct Row {
    months: Option<i32>,
    by_itself: bool,
    chosen_by: Option<String>,
    chosen_at: Option<DateTime<Utc>>,
    last_ran_at: Option<DateTime<Utc>>,
    last_went: Option<i64>,
    version: i32,
}

async fn one(db: &mut PgConnection, kind: &Kind) -> Result<Period> {
    let row: Row = sqlx::query_as(
        "SELECT p.months, p.by_itself, p.chosen_by->>'name' AS chosen_by, p.chosen_at, s.ran_at AS last_ran_at, s.went AS last_went, p.version FROM privacy.period p
         LEFT JOIN LATERAL (SELECT max(ran_at) AS ran_at, sum(went)::bigint AS went FROM privacy.sweep WHERE kind = p.kind AND ran_at > (SELECT max(ran_at) - interval '12 hours' FROM privacy.sweep WHERE kind = p.kind)) s ON true WHERE p.kind = $1",
    )
    .bind(kind.code)
    .fetch_one(db)
    .await?;
    let Row { months, by_itself, chosen_by, chosen_at, last_ran_at, last_went, version } = row;
    let (title, then, ask) = (kind.title.into(), kind.then.into(), kind.ask.into());
    Ok(Period { kind: kind.code.into(), title, then, months, by_itself, proposal: kind.proposal, ask, chosen_by, chosen_at, last_ran_at, last_went, version })
}

pub async fn all(db: &mut PgConnection) -> Result<Vec<Period>> {
    let mut out = Vec::new();
    for kind in KINDS {
        out.push(one(&mut *db, kind).await?);
    }
    Ok(out)
}

/// How long the club keeps each kind of record.
#[utoipa::path(get, path = "/v1/privacy/periods", operation_id = "listPeriods", tag = "Privacy", responses((status = 200, body = [Period])))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<Vec<Period>>> {
    caller.need("settings.manage")?;
    Ok(Json(all(&mut *app.pool.acquire().await?).await?))
}

fn find(code: &str) -> Result<&'static Kind> {
    KINDS.iter().find(|k| k.code == code).ok_or_else(|| Error::not_found("kind"))
}

async fn day(db: &mut PgConnection, months: i32) -> Result<NaiveDate> {
    let months = u32::try_from(months).ok().filter(|m| *m <= 1200).ok_or_else(|| Error::invalid("months", "Choose 0 to 1200 months."))?;
    today(db, None).await?.checked_sub_months(Months::new(months)).ok_or_else(|| Error::invalid("months", "Choose 0 to 1200 months."))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Would {
    pub months: i32,
}

#[derive(Serialize, ToSchema)]
pub struct WouldGo {
    /// Everything before this day.
    pub before: NaiveDate,
    pub rows: i64,
}

/// How much would go today with this many months. Nothing is changed.
#[utoipa::path(get, path = "/v1/privacy/periods/{kind}/preview", operation_id = "previewPeriod", tag = "Privacy", params(("kind" = String, Path), Would),
    responses((status = 200, body = WouldGo), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, Path(kind): Path<String>, Query(q): Query<Would>) -> Result<Json<WouldGo>> {
    caller.need("settings.manage")?;
    let kind = find(&kind)?;
    let mut db = app.pool.acquire().await?;
    let before = day(&mut db, q.months).await?;
    let rows = sqlx::query_scalar("SELECT privacy.waiting($1, $2)").bind(kind.code).bind(before).fetch_one(&mut *db).await?;
    Ok(Json(WouldGo { before, rows }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PeriodChoice {
    pub months: i32,
    /// Delete by itself when the time is up. Look at the preview first: what is gone cannot be brought back.
    pub by_itself: bool,
    /// The number of rows the preview showed. Needed to switch it on.
    pub seen_rows: Option<i64>,
}

/// Choose how long one kind of record is kept.
#[utoipa::path(put, path = "/v1/privacy/periods/{kind}", operation_id = "choosePeriod", tag = "Privacy", params(("kind" = String, Path), ("If-Match" = String, Header)), request_body = PeriodChoice,
    responses((status = 200, body = Period), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn choose(State(app): State<App>, caller: Caller, Path(kind): Path<String>, headers: HeaderMap, Json(body): Json<PeriodChoice>) -> Result<Answer> {
    caller.need("settings.manage")?;
    caller.proved_person()?;
    let kind = find(&kind)?;
    let expected = expected_version(&headers)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("PUT /v1/privacy/periods/{} {expected}", kind.code));
    let tx = &mut change.tx;
    let version: i32 = sqlx::query_scalar("SELECT version FROM privacy.period WHERE kind = $1 FOR UPDATE").bind(kind.code).fetch_one(&mut **tx).await?;
    if version != expected {
        return Err(Error::stale());
    }
    let before = day(tx, body.months).await?;
    if body.by_itself {
        let rows: i64 = sqlx::query_scalar("SELECT privacy.waiting($1, $2)").bind(kind.code).bind(before).fetch_one(&mut **tx).await?;
        if body.seen_rows != Some(rows) {
            return Err(Error::conflict(format!("With this, {rows} would go today. Look at the number and confirm it.")));
        }
    }
    let actor = caller.actor();
    let was = one(tx, kind).await?;
    sqlx::query("UPDATE privacy.period SET months = $2, by_itself = $3, chosen_by = $4, chosen_at = now(), version = version + 1 WHERE kind = $1")
        .bind(kind.code)
        .bind(body.months)
        .bind(body.by_itself)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let now = one(tx, kind).await?;
    let line = |p: &Period| json!({ "kind": p.kind, "months": p.months, "by_itself": p.by_itself });
    let about = Uuid::nil();
    audit(tx, &actor, "period.chosen", ("period", about), None, Some(line(&was)), Some(line(&now))).await?;
    event(tx, &actor, "period.chosen", ("period", about), now.version, json!({ "kind": kind.code })).await?;
    change.finish(&app, Answer::new(StatusCode::OK, now.version, &now)?).await
}

// ------------------------------------------------------------- once a day

/// Everything whose time is up, for the kinds a person has switched on. One that fails does not keep the others.
/// Says whether it got to the end before its time was up.
pub async fn sweep(app: &App, deadline: Option<Instant>) -> Result<bool> {
    let on: Vec<(String, i32, Value)> =
        sqlx::query_as("SELECT kind, months, chosen_by FROM privacy.period WHERE by_itself ORDER BY kind").fetch_all(&app.pool).await?;
    for (kind, months, chosen_by) in on {
        loop {
            match Box::pin(clear(app, &kind, months, &chosen_by, deadline)).await {
                Ok(Went::All) => break,
                Ok(Went::Some) if late(deadline) => return Ok(false),
                Ok(Went::Some) => {}
                Err(e) => {
                    tracing::error!(kind, error = %e, "records whose time is up are still there");
                    break;
                }
            }
        }
    }
    Ok(true)
}

fn late(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|d| Instant::now() >= d)
}

/// Whether there may be more of a kind.
enum Went {
    All,
    Some,
}

/// How many people or books go before the time is looked at again.
const AT_ONCE: i64 = 100;

async fn clear(app: &App, kind: &str, months: i32, chosen_by: &Value, deadline: Option<Instant>) -> Result<Went> {
    let before = day(&mut *app.pool.acquire().await?, months).await?;
    let mut more = Went::All;
    let went: i64 = match kind {
        "former" | "leads" => people(app, kind, before, chosen_by, deadline).await?,
        "books" => books(app, before).await?,
        "moves" => super::moved::clear(app, before).await?,
        _ => {
            let (went, all) = by_month(app, kind, before, deadline).await?;
            if !all {
                more = Went::Some;
            }
            went
        }
    };
    if went == 0 {
        return Ok(more);
    }
    if ["former", "leads", "books"].contains(&kind) {
        more = Went::Some;
    }
    if ["former", "leads", "books", "moves"].contains(&kind) {
        sqlx::query("INSERT INTO privacy.sweep (id, kind, before, went) VALUES ($1, $2, $3, $4)")
            .bind(Uuid::now_v7())
            .bind(kind)
            .bind(before)
            .bind(went)
            .execute(&app.pool)
            .await?;
    }
    let mut db = app.pool.acquire().await?;
    let about = Uuid::nil();
    let actor = json!({ "kind": "clock", "name": "Harbor" });
    audit(&mut db, &actor, "period.cleared", ("period", about), None, None, Some(json!({ "kind": kind, "before": before, "rows": went }))).await?;
    Ok(more)
}

/// Records there can be millions of go a month at a time, each month on its own.
async fn by_month(app: &App, kind: &str, before: NaiveDate, deadline: Option<Instant>) -> Result<(i64, bool)> {
    let oldest: Option<NaiveDate> = sqlx::query_scalar("SELECT privacy.oldest($1)").bind(kind).fetch_one(&app.pool).await?;
    let (mut up_to, mut went) = (oldest.unwrap_or(before).min(before), 0);
    loop {
        up_to = up_to.checked_add_months(Months::new(1)).unwrap_or(before).min(before);
        went += sqlx::query_scalar::<_, i64>("SELECT privacy.clear($1, $2)").bind(kind).bind(up_to).fetch_one(&app.pool).await?;
        if up_to >= before {
            return Ok((went, true));
        }
        if late(deadline) {
            return Ok((went, false));
        }
    }
}

/// People go one by one, the same way as when they ask for it. Whoever chose the time has agreed to it.
async fn people(app: &App, kind: &str, before: NaiveDate, chosen_by: &Value, deadline: Option<Instant>) -> Result<i64> {
    let past: Vec<Uuid> = sqlx::query_scalar("SELECT * FROM privacy.past($1, $2) LIMIT $3").bind(kind).bind(before).bind(AT_ONCE).fetch_all(&app.pool).await?;
    let mut went = 0;
    for person in past {
        let erasure = Uuid::now_v7();
        // Looked at once more, one person at a time: they may have come back since.
        let made = sqlx::query(
            "INSERT INTO privacy.erasure (id, person_id, why, asked_by, agreed_by, agreed_at) SELECT $1, $2, 'Their time was up', '{\"kind\": \"clock\", \"name\": \"Harbor\"}', $3, now()
             WHERE EXISTS (SELECT 1 FROM privacy.past($4, $5) x WHERE x = $2) ON CONFLICT DO NOTHING",
        )
        .bind(erasure)
        .bind(person)
        .bind(chosen_by)
        .bind(kind)
        .bind(before)
        .execute(&app.pool)
        .await?;
        if made.rows_affected() > 0 {
            // One that fails is tried again the next day, and does not keep the others.
            if let Err(e) = erase::now(app, erasure).await {
                tracing::error!(erasure = %erasure, error = %e, "a person whose time is up is still there");
            }
            went += 1;
        }
        if late(deadline) {
            break;
        }
    }
    if went > 0 {
        erase::after(app).await?;
    }
    Ok(went)
}

async fn books(app: &App, before: NaiveDate) -> Result<i64> {
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT e.id FROM privacy.erasure e WHERE e.done_at IS NOT NULL AND e.books_done_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM billing.ledger_entry l JOIN billing.account a ON a.id = l.account_id WHERE a.person_id = ANY (privacy.ids_of(e.person_id)) AND l.created_at >= $1)
           AND NOT EXISTS (SELECT 1 FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id = ANY (privacy.ids_of(e.person_id)) AND i.issued_on >= $1) LIMIT $2",
    )
    .bind(before)
    .bind(AT_ONCE)
    .fetch_all(&app.pool)
    .await?;
    for erasure in &due {
        sqlx::query("SELECT privacy.finish_books($1)").bind(erasure).execute(&app.pool).await?;
    }
    Ok(due.len() as i64)
}
