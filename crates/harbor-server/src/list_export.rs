//! Writing a list to a file for a spreadsheet: the rows of one question, in the order that was seen.

use std::path::PathBuf;
use std::time::Instant;

use anyhow::Context;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use harbor_core::money;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use tokio::io::AsyncWriteExt;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::{App, Job};
use crate::auth::{Caller, overlap};
use crate::change::{Answer, audit, begin_change};
use crate::db;
use crate::error::{Error, Problem, Result, Sent};
use crate::list_kinds::{Column, Holds, Kind, covers, kind};
use crate::lists::{self, Ask, Asked, ListTotal};
use crate::long_jobs::{Held, went_wrong};

/// Rows read at once. Only these are in memory.
const AT_ONCE: i64 = 2_000;

#[derive(Deserialize, Serialize, Clone, ToSchema)]
pub struct ListExportAsk {
    /// The name of the list, such as `people`.
    pub list: String,
    /// `scope`, `search`, `where` and `sort` as the page of the list takes them.
    pub scope: Option<String>,
    pub search: Option<String>,
    #[serde(default, rename = "where")]
    pub filters: Vec<String>,
    pub sort: Option<String>,
    /// Which columns, by their key. All of them when this is empty.
    #[serde(default)]
    pub columns: Vec<String>,
    /// `csv`, which is also what you get without it.
    pub format: Option<String>,
    /// Only say how many rows there are and which clubs are left out.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ListExportStart {
    /// The work, to be followed at `/v1/jobs/{id}`. Null for a look.
    pub job_id: Option<Uuid>,
    pub rows: ListTotal,
    /// Clubs you see in this list and may not take data out of. Their rows are not in the file.
    pub clubs_left_out: i64,
    /// Columns you asked for and may not see at all of these clubs. They are not in the file.
    pub columns_left_out: Vec<String>,
}

struct Understood {
    kind: &'static Kind,
    asked: Asked,
    columns: Vec<&'static Column>,
    hidden: Vec<String>,
    name: String,
    left_out: i64,
}

/// Reads the question with the rights of this moment. Only clubs count where somebody may see the list and take data out.
async fn understand(db: &mut PgConnection, caller: &Caller, body: &ListExportAsk) -> Result<Understood> {
    let kind = kind(&body.list)?;
    let sees = kind.clubs(caller, &body.filters, body.sort.as_deref())?;
    let takes = caller.clubs("export.read")?;
    let at = lists::scope(&mut *db, body.scope.as_deref(), sees.as_deref()).await?;
    let looked_at = at.as_ref().or(sees.as_ref());
    let both = overlap(sees.clone(), takes.clone());
    if let Some(both) = &both
        && !looked_at.map_or(!both.is_empty(), |l| l.iter().any(|c| both.contains(c)))
    {
        return Err(Error::forbidden("Your role lets you see this list and not take it out of Harbor. Ask an administrator if you need it."));
    }
    let left_out = sqlx::query_scalar(
        "SELECT count(*) FROM platform.club WHERE state <> 'closed' AND ($1::uuid[] IS NULL OR id = ANY($1)) AND NOT ($2::uuid[] IS NULL OR id = ANY($2))",
    )
    .bind(looked_at)
    .bind(&takes)
    .fetch_one(&mut *db)
    .await?;
    // The database takes no text with a zero in it.
    let clean = |text: &String| text.replace('\0', "");
    let some = |text: &Option<String>| text.as_ref().map(clean).filter(|t| !t.trim().is_empty());
    let ask = Ask {
        scope: body.scope.clone(),
        search: some(&body.search),
        filters: body.filters.iter().map(clean).collect(),
        sort: some(&body.sort),
        ..Ask::default()
    };
    let asked = kind.read(&mut *db, caller, at.as_deref().or(both.as_deref()), &ask, both.clone()).await?;
    let clubs = asked.clubs().map(Vec::as_slice);
    if let Some(wrong) = body.columns.iter().find(|c| !kind.columns.iter().any(|k| k.key == *c)) {
        let mut all: Vec<&str> = kind.columns.iter().map(|c| c.key).collect();
        all.dedup();
        return Err(Error::invalid("columns", format!("{wrong} is not a column of this list. Use any of {}.", all.join(", "))));
    }
    let mut columns: Vec<&Column> = Vec::new();
    if body.columns.is_empty() {
        columns.extend(kind.columns);
    }
    for key in &body.columns {
        if !columns.iter().any(|c| c.key == key) {
            columns.extend(kind.columns.iter().filter(|c| c.key == key));
        }
    }
    let hidden = columns.extract_if(.., |c| !kind.may_see(caller, c.key, clubs)).map(|c| c.title.to_string()).collect();
    // An amount says nothing without its currency.
    if let Some(at) = columns.iter().position(|c| matches!(c.holds, Holds::Money))
        && !columns.iter().any(|c| c.from == "currency")
    {
        columns.splice(at + 1..at + 1, kind.columns.iter().find(|c| c.from == "currency"));
    }
    let name = match at.as_deref() {
        Some([club]) => {
            let club: String = sqlx::query_scalar("SELECT name FROM platform.club WHERE id = $1").bind(club).fetch_one(&mut *db).await?;
            format!("{}, {club}", kind.title)
        }
        _ => kind.title.to_string(),
    };
    Ok(Understood { kind, asked, columns, hidden, name, left_out })
}

/// Write a list to a file.
///
/// The file holds the rows and the order you ask for. With `dry_run` nothing is written, and the answer says how many rows it would be.
/// A list of people is only written for somebody who signed in within the last ten minutes.
#[utoipa::path(post, path = "/v1/list-exports", operation_id = "exportList", tag = "Lists", request_body = ListExportAsk,
    responses((status = 200, description = "A look, with `dry_run`", body = ListExportStart), (status = 202, body = ListExportStart), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<ListExportAsk>) -> Result<Response> {
    let me = caller.person()?;
    caller.need_any(&["export.read"])?;
    let Json(body) = body?;
    if body.format.as_deref().is_some_and(|f| f != "csv") {
        return Err(Error::invalid("format", "A list is written as csv."));
    }
    let what = understand(&mut *app.pool.acquire().await?, &caller, &body).await?;
    let rows = what.asked.total(&app.pool).await?;
    if body.dry_run {
        return Ok(Json(ListExportStart { job_id: None, rows, clubs_left_out: what.left_out, columns_left_out: what.hidden }).into_response());
    }
    if what.kind.personal {
        caller.proved_person()?;
    }
    Ok(start(&app, &caller, &headers, body, me, what, rows).await?.into_response())
}

async fn start(app: &App, caller: &Caller, headers: &HeaderMap, body: ListExportAsk, me: Uuid, what: Understood, rows: ListTotal) -> Result<Answer> {
    let mut change = begin_change!(*app, *caller, *headers, body, "POST /v1/list-exports");
    let tx = &mut *change.tx;
    if let Some(place) = &app.place {
        place.allow_list_export(tx).await?;
    }
    let id = Uuid::now_v7();
    let session = if let Caller::Staff { session, .. } = caller { Some(*session) } else { None };
    sqlx::query(
        "INSERT INTO platform.long_job (id, kind, name, asked_by, identity_id, ask, total, clubs_left_out)
         VALUES ($1, 'export', $2, $3, (SELECT identity_id FROM platform.staff_session WHERE id = $4), $5, $6, $7)",
    )
    .bind(id)
    .bind(&what.name)
    .bind(me)
    .bind(session)
    .bind(serde_json::to_value(&body)?)
    .bind(rows.count)
    .bind(what.left_out)
    .execute(&mut *tx)
    .await?;
    let answer =
        Answer::unversioned(StatusCode::ACCEPTED, &ListExportStart { job_id: Some(id), rows, clubs_left_out: what.left_out, columns_left_out: what.hidden })?;
    let answer = change.finish(app, answer).await?;
    app.start(Job::Long(id)).await?;
    Ok(answer)
}

/// Writes the file of a job that was taken on. What it says to somebody who may no longer do this is an [`Error::Told`].
pub async fn write(app: &App, job: &Held, deadline: Option<Instant>) -> Result<()> {
    let folder = std::env::temp_dir().join(format!("harbor-list-{}-{}", job.id, job.tries));
    let done = write_in(app, job, deadline, &folder.with_extension("csv")).await;
    tokio::fs::remove_file(folder.with_extension("csv")).await.ok();
    done
}

async fn write_in(app: &App, job: &Held, deadline: Option<Instant>, path: &PathBuf) -> Result<()> {
    let body: ListExportAsk = serde_json::from_value(job.ask.clone())?;
    let mut tx = db::one_moment(&app.pool).await?;
    let caller = job.caller(&mut tx).await?;
    let Understood { kind, asked, columns, name, left_out, .. } = understand(&mut tx, &caller, &body).await?;
    let mut file = tokio::io::BufWriter::new(tokio::fs::File::create(path).await.context("could not begin a file")?);
    // A spreadsheet takes the file for plain old text without this, and spoils every accent.
    file.write_all("\u{feff}".as_bytes()).await.context("could not write a file")?;
    file.write_all(&lines(|csv| csv.write_record(columns.iter().map(|c| c.title)))?).await.context("could not write a file")?;
    asked.begin(&mut tx).await?;
    let mut done = 0;
    loop {
        let ids = Asked::go_on(&mut tx, AT_ONCE).await?;
        if ids.is_empty() {
            break;
        }
        let rows = (kind.rows)(&mut tx, &caller, &asked, &ids).await?;
        let written = lines(|csv| rows.iter().try_for_each(|row| csv.write_record(columns.iter().map(|c| cell(c, row)))))?;
        file.write_all(&written).await.context("could not write a file")?;
        done += rows.len() as i64;
        if !job.beat(app, done).await? {
            return Ok(());
        }
        if deadline.is_some_and(|d| d <= Instant::now()) {
            return Err(went_wrong("This is too much for one file. Choose fewer rows, for example those of one club."));
        }
    }
    drop(tx);
    file.flush().await.context("could not write a file")?;
    let size = file.get_ref().metadata().await.context("could not write a file")?.len() as i64;
    drop(file);
    let key = format!("exports/{}.csv", job.id);
    app.files.put_file(&key, path).await?;

    let shown = |what: &str| columns.iter().any(|c| what.split(':').next() == Some(c.key));
    let also = kind.also.iter().filter(|a| shown(a.0) && covers(&caller, a.1, asked.clubs().map(Vec::as_slice))).map(|a| a.1);
    let rights: Vec<&str> = [kind.right, "export.read"].into_iter().chain(also).collect();
    let mut tx = app.pool.begin().await?;
    let ended = sqlx::query(
        "UPDATE platform.long_job SET state = 'done', done = $3, total = $3, finished_at = now(), beat_at = now(), name = $4, object_key = $5, size_bytes = $6, clubs = $7, clubs_left_out = $8, rights = $9
         WHERE id = $1 AND tries = $2 AND state = 'running'",
    )
    .bind(job.id)
    .bind(job.tries)
    .bind(done)
    .bind(&name)
    .bind(key)
    .bind(size)
    .bind(asked.clubs())
    .bind(left_out)
    .bind(rights)
    .execute(&mut *tx)
    .await?;
    if ended.rows_affected() == 0 {
        return Ok(());
    }
    // What was typed to search may be somebody's name, and this log is never edited. So it only says that words were searched for.
    let filter = json!({ "list": (kind.list)().name, "name": name, "where": body.filters, "searched": body.search.is_some_and(|s| !s.trim().is_empty()),
        "columns": columns.iter().map(|c| c.title).collect::<Vec<_>>(), "count": done, "clubs_left_out": left_out });
    audit(&mut tx, &caller.actor(), "list.exported", ("long_job", job.id), None, None, Some(filter)).await?;
    Ok(tx.commit().await?)
}

fn lines(write: impl FnOnce(&mut csv::Writer<Vec<u8>>) -> csv::Result<()>) -> Result<Vec<u8>> {
    let mut csv = csv::Writer::from_writer(Vec::new());
    write(&mut csv).context("could not write a row")?;
    Ok(csv.into_inner().context("could not write a row")?)
}

/// A spreadsheet works out whatever begins like this, whoever typed it. With a quote in front it stays what it is.
fn as_words(text: &str) -> String {
    let begins = text.trim_start().chars().next();
    let works = begins.is_some_and(|c| "=+-@＝＋－＠|%".contains(c)) || text.starts_with(['\t', '\r', '\n']);
    if works { format!("'{text}") } else { text.to_string() }
}

fn plain(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn cell(column: &Column, row: &Value) -> String {
    let value = &row[column.from];
    match column.holds {
        _ if value.is_null() => String::new(),
        Holds::Words => as_words(&plain(value)),
        Holds::Number => value.as_i64().map(|n| n.to_string()).unwrap_or_default(),
        Holds::Money => match (value.as_i64(), row["currency"].as_str()) {
            (Some(minor), Some(currency)) => money::format(minor, currency),
            _ => String::new(),
        },
        Holds::Says(all) => {
            let code = plain(value);
            all.iter().find(|(c, _)| *c == code).map_or_else(|| as_words(&code), |(_, says)| says.to_string())
        }
        Holds::Yes => if value == true { "Yes" } else { "No" }.to_string(),
        Holds::Names(count) => {
            let names: Vec<&str> = value.as_array().into_iter().flatten().filter_map(|v| v["name"].as_str().or(v.as_str())).collect();
            let more = row[count].as_i64().unwrap_or_default() - names.len() as i64;
            let text = names.join(", ");
            as_words(&if more > 0 { format!("{text} and {more} more") } else { text })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn holding(holds: Holds) -> Column {
        Column { key: "x", title: "X", from: "x", holds }
    }

    #[test]
    fn words_never_begin_a_formula() {
        let words = holding(Holds::Words);
        for text in ["=1+1", "+1 (555) 010 0100", "-Moss", "@SUM(A1)", "\t=1", "\r=1", "\n=1", "  =1", "＝1", "|x", "%x"] {
            assert_eq!(cell(&words, &json!({ "x": text })), format!("'{text}"));
        }
        for text in ["Ada Moss", "(555) 010 0100", "a=1", "2030-01-31", ""] {
            assert_eq!(cell(&words, &json!({ "x": text })), text);
        }
        // Names of clubs and roles are typed by people as well, and so are codes this program does not know.
        assert_eq!(cell(&holding(Holds::Names("")), &json!({ "x": [{ "name": "=A1" }, { "name": "B" }] })), "'=A1, B");
        assert_eq!(cell(&holding(Holds::Says(&[("a", "Active")])), &json!({ "x": "=A1" })), "'=A1");
    }

    #[test]
    fn amounts_and_numbers_stay_numbers() {
        let money = holding(Holds::Money);
        for (minor, currency, text) in [(-4500, "USD", "-45.00"), (4500, "USD", "45.00"), (-1500, "JPY", "-1500"), (0, "EUR", "0.00")] {
            assert_eq!(cell(&money, &json!({ "x": minor, "currency": currency })), text);
        }
        assert_eq!(cell(&money, &json!({ "x": 100, "currency": null })), "");
        assert_eq!(cell(&holding(Holds::Number), &json!({ "x": -3 })), "-3");
    }

    #[test]
    fn a_cell_reads_as_the_page_does() {
        assert_eq!(cell(&holding(Holds::Says(&[("a", "Active")])), &json!({ "x": "a" })), "Active");
        assert_eq!(cell(&holding(Holds::Yes), &json!({ "x": false })), "No");
        assert_eq!(cell(&holding(Holds::Yes), &json!({ "x": null })), "");
        assert_eq!(cell(&holding(Holds::Names("n")), &json!({ "x": [{ "name": "A" }, { "name": "B" }], "n": 9 })), "A, B and 7 more");
        // A comma, a quote and a new line stay inside their cell.
        let out = lines(|csv| csv.write_record(["Moss, Ada", "a \"b\"", "one\ntwo"])).unwrap();
        assert_eq!(out, b"\"Moss, Ada\",\"a \"\"b\"\"\",\"one\ntwo\"\n");
    }
}
