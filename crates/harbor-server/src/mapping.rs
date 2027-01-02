//! Files as another system wrote them: Harbor says what it thinks each column is, a person corrects it.

use std::collections::{BTreeMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use harbor_core::bring::{self, FieldKind, Recipe, Review, SUBJECTS, Sketch, Subject};
use harbor_core::zone::day_of_import;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row as _;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::audit;
use crate::error::{Error, Problem, Result, Sent};
use crate::imports::{Import, fetch};

/// What was seen in the files, and whether an earlier answer fits them.
#[derive(Serialize, Deserialize)]
struct Seen {
    tables: Vec<Sketch>,
    remembered: bool,
}

/// Keeps the first look at the files with a first guess, and waits for a person.
pub(crate) async fn ask(app: &App, batch: Uuid, tables: Vec<Sketch>) -> Result<()> {
    let mut recipe = bring::guess(&tables);
    let settled: Vec<Value> = sqlx::query_scalar(
        "SELECT recipe FROM platform.import_batch WHERE recipe IS NOT NULL AND source IS NOT NULL AND id <> $1 ORDER BY created_at DESC LIMIT 20",
    )
    .bind(batch)
    .fetch_all(&app.pool)
    .await?;
    let before = settled.into_iter().filter_map(|r| serde_json::from_value::<Recipe>(r).ok()).find_map(|old| bring::reuse(&old, recipe.clone(), &tables));
    let remembered = before.is_some();
    if let Some(before) = before {
        recipe = before;
    } else if let Some((zone, currency, country)) =
        sqlx::query_as::<_, (String, String, String)>("SELECT time_zone, currency::text, country::text FROM platform.club ORDER BY id LIMIT 1")
            .fetch_optional(&app.pool)
            .await?
    {
        let d = &mut recipe.defaults;
        (d.time_zone, d.country) = (zone, country);
        if d.currency.is_empty() {
            d.currency = currency;
        }
    }
    sqlx::query(
        "UPDATE platform.import_batch SET state = 'mapping', sketch = $2, recipe = $3, failure = NULL, updated_at = now() WHERE id = $1 AND state = 'checking'",
    )
    .bind(batch)
    .bind(json!(Seen { tables, remembered }))
    .bind(json!(recipe))
    .execute(&app.pool)
    .await?;
    Ok(())
}

#[derive(Serialize, ToSchema)]
pub struct FieldChoice {
    pub name: String,
    pub label: String,
    pub kind: FieldKind,
}

#[derive(Serialize, ToSchema)]
pub struct TableKind {
    pub subject: Subject,
    pub label: String,
    pub about: String,
    pub fields: Vec<FieldChoice>,
}

#[derive(Serialize, ToSchema)]
pub struct WordChoice {
    pub value: String,
    pub label: String,
}

#[derive(Serialize, ToSchema)]
pub struct Mapping {
    pub tables: Vec<Sketch>,
    pub recipe: Recipe,
    /// The answers of an earlier import from the same files are filled in.
    pub remembered: bool,
    pub review: Review,
    /// What a table can be, and what its columns can be.
    pub kinds: Vec<TableKind>,
    /// Harbor's words for each field that has only a few.
    pub words: BTreeMap<String, Vec<WordChoice>>,
}

async fn stored(app: &App, id: Uuid) -> Result<(Seen, Recipe, DateTime<Utc>)> {
    let row = sqlx::query("SELECT sketch, recipe, created_at FROM platform.import_batch WHERE id = $1")
        .bind(id)
        .fetch_optional(&app.pool)
        .await?
        .ok_or_else(|| Error::not_found("import"))?;
    let (Some(sketch), Some(recipe)) = (row.get::<Option<Value>, _>("sketch"), row.get::<Option<Value>, _>("recipe")) else {
        return Err(Error::not_found("mapping"));
    };
    Ok((serde_json::from_value(sketch)?, serde_json::from_value(recipe)?, row.get("created_at")))
}

/// The files have no day of their own, so it is the day the import was made, where the club is.
fn look(tables: &[Sketch], recipe: &Recipe, made_at: DateTime<Utc>) -> Review {
    bring::review(tables, recipe, day_of_import(&recipe.defaults.time_zone, made_at))
}

/// A key learns what is open, and gets no row and no value of the files.
fn shown_to(caller: &Caller, mut review: Review) -> Review {
    if caller.is_key() {
        review.examples.clear();
        review.unknown.iter_mut().for_each(|u| u.value.clear());
    }
    review
}

/// What the files hold and what Harbor takes each column to be. A key gets the headings, and no row and no value.
#[utoipa::path(get, path = "/v1/imports/{id}/mapping", operation_id = "readMapping", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = Mapping), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Mapping>> {
    caller.need("imports.run")?;
    let (seen, recipe, made_at) = stored(&app, id).await?;
    let kinds = SUBJECTS.iter().map(|s| TableKind {
        subject: s.subject,
        label: s.label.into(),
        about: s.about.into(),
        fields: bring::fields(s.subject).into_iter().map(|f| FieldChoice { name: f.name.into(), label: f.label.into(), kind: f.kind }).collect(),
    });
    let words = ["status", "state", "cadence", "family_role"]
        .map(|f| (f.to_string(), bring::choices(f).iter().map(|c| WordChoice { value: c.0.into(), label: c.1.into() }).collect()));
    let review = shown_to(&caller, look(&seen.tables, &recipe, made_at));
    let mut tables = seen.tables;
    if caller.is_key() {
        for t in &mut tables {
            t.head.clear();
            t.columns.iter_mut().for_each(|c| c.few.clear());
        }
    }
    Ok(Json(Mapping { recipe, remembered: seen.remembered, review, kinds: kinds.collect(), words: words.into(), tables }))
}

fn sound(recipe: &Recipe, tables: &[Sketch]) -> Result<()> {
    let bad = |m: String| Err(Error::invalid("tables", m));
    let mut names = HashSet::new();
    for t in &recipe.tables {
        if !names.insert(&t.name) || !tables.iter().any(|s| s.name == t.name) {
            return bad(format!("{} is not one of the files.", t.name));
        }
        let mut used = HashSet::new();
        for field in t.columns.values() {
            let Some(f) = bring::field(t.subject, field) else { return bad(format!("{field} is not something a column of {} can be.", t.name)) };
            if !used.insert(field) {
                return bad(format!("Two columns of {} are both \"{}\". Keep one.", t.name, f.label));
            }
        }
    }
    Ok(())
}

/// Try answers without saving them. Shows a person how people will be in Harbor.
#[utoipa::path(post, path = "/v1/imports/{id}/mapping/try", operation_id = "tryMapping", tag = "Moving data", params(("id" = Uuid, Path)), request_body = Recipe, responses((status = 200, body = Review), (status = 422, body = Problem)))]
pub async fn attempt(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, recipe: Sent<Recipe>) -> Result<Json<Review>> {
    caller.need("imports.run")?;
    let Json(recipe) = recipe?;
    let (seen, _, made_at) = stored(&app, id).await?;
    sound(&recipe, &seen.tables)?;
    Ok(Json(shown_to(&caller, look(&seen.tables, &recipe, made_at))))
}

/// Save what the files are and check every row. Read the import again until it is `ready`.
#[utoipa::path(put, path = "/v1/imports/{id}/mapping", operation_id = "saveMapping", tag = "Moving data", params(("id" = Uuid, Path)), request_body = Recipe, responses((status = 202, body = Import), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn save(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, recipe: Sent<Recipe>) -> Result<(StatusCode, Json<Import>)> {
    caller.need("imports.run")?;
    let Json(recipe) = recipe?;
    let (seen, _, made_at) = stored(&app, id).await?;
    sound(&recipe, &seen.tables)?;
    if let Some(need) = look(&seen.tables, &recipe, made_at).needs.into_iter().find(|n| n.must) {
        return Err(Error::invalid("mapping", need.message));
    }
    let mut tx = app.pool.begin().await?;
    let saved = sqlx::query(
        "UPDATE platform.import_batch SET state = 'checking', recipe = $2, failure = NULL, taken_up = 0, updated_at = now()
         WHERE id = $1 AND (state IN ('mapping', 'ready') OR state = 'failed' AND rows_done = 0)",
    )
    .bind(id)
    .bind(json!(recipe))
    .execute(&mut *tx)
    .await?;
    if saved.rows_affected() == 0 {
        return Err(Error::conflict("This import has moved on, so its columns cannot be changed now."));
    }
    audit(&mut tx, &caller.actor(), "import.columns_matched", ("import", id), None, None, None).await?;
    tx.commit().await?;
    let now = fetch(&app, id).await?.shown_to(&caller);
    app.start(Job::Check(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(now)))
}

/// The answers as a file. Kept beside the next export, it lets a move run by itself.
#[utoipa::path(get, path = "/v1/imports/{id}/mapping.json", operation_id = "mappingFile", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = Recipe)))]
pub async fn file(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    caller.need("imports.run")?;
    let (_, recipe, _) = stored(&app, id).await?;
    Ok((
        [(header::CONTENT_TYPE, "application/json"), (header::CONTENT_DISPOSITION, "attachment; filename=\"mapping.json\"")],
        serde_json::to_string_pretty(&recipe)?,
    )
        .into_response())
}
