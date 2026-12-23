//! What files bring that only a person decides: rights over somebody, another birth date, and that somebody is an adult.
//! Brought in by anybody else, such as a key, the rest is loaded and these wait on the import's page.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result};
use crate::{family, people};

/// The files that can bring something of the kind.
pub(crate) const ASKED: &[&str] = &["people", "household_members", "relationships"];
/// How many are shown and settled at a time, so that whoever allows them has seen them.
const PAGE: i64 = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow)]
struct Tie {
    from_person_id: Uuid,
    to_person_id: Uuid,
    kind: String,
    #[serde(default)]
    rights: Vec<String>,
    starts_on: Option<NaiveDate>,
    ends_on: Option<NaiveDate>,
}
const TIE: &str = "SELECT id, from_person_id, to_person_id, kind, rights, starts_on, ends_on FROM people.relationship WHERE id = ANY($1) FOR UPDATE";

impl Tie {
    /// Whether everything the other one allows is allowed by this one already.
    fn covers(&self, new: &Tie, today: NaiveDate) -> bool {
        let over = new.ends_on.is_some_and(|d| d < today);
        over || new.rights.is_empty()
            || self.from_person_id == new.from_person_id
                && self.to_person_id == new.to_person_id
                && new.rights.iter().all(|r| self.rights.contains(r))
                && self.starts_on.is_none_or(|d| d <= today || new.starts_on.is_some_and(|n| n >= d))
                && self.ends_on.is_none_or(|d| new.ends_on.is_some_and(|n| n <= d))
    }

    /// What stands until somebody decides: no more than both of them allow.
    fn until_then(before: Option<&Tie>, new: &Tie) -> Tie {
        let none = Tie { rights: Vec::new(), ..new.clone() };
        let Some(before) = before.filter(|b| b.from_person_id == new.from_person_id && b.to_person_id == new.to_person_id) else { return none };
        let starts_on = before.starts_on.max(new.starts_on);
        let ends_on = [before.ends_on, new.ends_on].into_iter().flatten().min();
        if ends_on.zip(starts_on).is_some_and(|(end, start)| end < start) {
            return none;
        }
        let rights = new.rights.iter().filter(|r| before.rights.contains(r)).cloned().collect();
        Tie { rights, starts_on, ends_on, ..new.clone() }
    }
}

struct Ask {
    stands: Value,
    wants: Value,
}

/// What was taken out of rows before they are written, by the record it is about.
#[derive(Default)]
pub(crate) struct Held {
    asks: HashMap<Uuid, Ask>,
    /// People who count as children for something other than a date or what staff said.
    children: Vec<Uuid>,
}

/// Takes out of these rows what waits for a person, and leaves in its place what is there now.
pub(crate) async fn hold_back(db: &mut PgConnection, file: &str, mut rows: Vec<(Uuid, &mut Value)>) -> Result<Held> {
    if !ASKED.contains(&file) || rows.is_empty() {
        return Ok(Held::default());
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
    let named = |column: &str| rows.iter().filter_map(|r| r.1[column].as_str()?.parse::<Uuid>().ok()).collect::<Vec<_>>();
    let children = sqlx::query_scalar(
        "SELECT p.id FROM people.person p WHERE p.birth_date IS NULL AND p.adult_said IS NULL AND NOT people.is_adult(p) AND p.id = ANY($2 || CASE $1
           WHEN 'people' THEN $3 WHEN 'household_members' THEN ARRAY(SELECT person_id FROM people.household_member WHERE id = ANY($3))
           ELSE ARRAY(SELECT to_person_id FROM people.relationship WHERE id = ANY($3)) END)",
    )
    .bind(file)
    .bind([named("person_id"), named("to_person_id")].concat())
    .bind(&ids)
    .fetch_all(&mut *db)
    .await?;
    let asks = match file {
        "relationships" => hold_ties(db, &ids, &mut rows).await?,
        "people" => hold_people(db, &ids, &mut rows).await?,
        _ => HashMap::new(),
    };
    Ok(Held { asks, children })
}

async fn hold_ties(db: &mut PgConnection, ids: &[Uuid], rows: &mut [(Uuid, &mut Value)]) -> Result<HashMap<Uuid, Ask>> {
    #[derive(FromRow)]
    struct Now {
        id: Uuid,
        #[sqlx(flatten)]
        tie: Tie,
    }
    let now: Vec<Now> = sqlx::query_as(TIE).bind(ids).fetch_all(&mut *db).await?;
    let now: HashMap<Uuid, Tie> = now.into_iter().map(|n| (n.id, n.tie)).collect();
    let usual: Vec<(String, Vec<String>)> = sqlx::query_as("SELECT code, default_rights FROM people.relationship_kind").fetch_all(&mut *db).await?;
    let usual: HashMap<String, Vec<String>> = usual.into_iter().collect();
    let today = crate::db::today(db, None).await?;
    let mut asks = HashMap::new();
    for (id, values) in rows {
        let mut new = values.clone();
        if new["rights"].is_null() {
            new["rights"] = json!(usual.get(new["kind"].as_str().unwrap_or_default()).cloned().unwrap_or_default());
        }
        let new: Tie = serde_json::from_value(new)?;
        let before = now.get(id);
        let nothing = Tie { rights: Vec::new(), ..new.clone() };
        if before.unwrap_or(&nothing).covers(&new, today) {
            continue;
        }
        let stands = Tie::until_then(before, &new);
        for (name, value) in [("rights", json!(stands.rights)), ("starts_on", json!(stands.starts_on)), ("ends_on", json!(stands.ends_on))] {
            values[name] = value;
        }
        asks.insert(*id, Ask { stands: json!(stands), wants: json!(new) });
    }
    Ok(asks)
}

async fn hold_people(db: &mut PgConnection, ids: &[Uuid], rows: &mut [(Uuid, &mut Value)]) -> Result<HashMap<Uuid, Ask>> {
    let dates: Vec<Option<NaiveDate>> = rows.iter().map(|(_, v)| v["birth_date"].as_str().and_then(|d| d.parse().ok())).collect();
    // What there is now, and whether the date in the row makes an adult of a child.
    let now: Vec<(Uuid, Option<NaiveDate>, Option<bool>, bool)> = sqlx::query_as(
        "SELECT p.id, p.birth_date, p.adult_said, NOT people.is_adult(p) AND coalesce(people.of_age(x.born), false) FROM people.person p JOIN unnest($1::uuid[], $2::date[]) x(id, born) ON x.id = p.id",
    )
    .bind(ids)
    .bind(&dates)
    .fetch_all(db)
    .await?;
    let now: HashMap<Uuid, (Option<NaiveDate>, Option<bool>, bool)> = now.into_iter().map(|(id, born, said, grown)| (id, (born, said, grown))).collect();
    let mut asks = HashMap::new();
    for ((id, values), born) in rows.iter_mut().zip(dates) {
        let (mut stands, mut wants) = (Map::new(), Map::new());
        let (was, said, grown) = now.get(id).copied().unwrap_or_default();
        if was.is_some() && born != was || was.is_none() && grown {
            stands.insert("birth_date".into(), json!(was));
            wants.insert("birth_date".into(), json!(born));
            values["birth_date"] = json!(was);
        }
        if values["adult_said"] == json!(true) && said != Some(true) && values["birth_date"].is_null() {
            stands.insert("adult_said".into(), json!(said));
            wants.insert("adult_said".into(), json!(true));
            values["adult_said"] = json!(said);
        }
        if !wants.is_empty() {
            asks.insert(*id, Ask { stands: stands.into(), wants: wants.into() });
        }
    }
    Ok(asks)
}

impl Held {
    /// Writes down what waits of the rows that were written. What they say now takes the place of what earlier files said.
    pub(crate) async fn keep(self, db: &mut PgConnection, batch: Uuid, file: &str, written: &[(Uuid, &Value)]) -> Result<()> {
        if !ASKED.contains(&file) {
            return Ok(());
        }
        let ids: Vec<Uuid> = written.iter().map(|w| w.0).collect();
        if file == "relationships" {
            sqlx::query("DELETE FROM platform.import_ask WHERE target_id = ANY($1) AND settled_at IS NULL").bind(&ids).execute(&mut *db).await?;
        } else if file == "people" {
            let said: Vec<Uuid> = written.iter().filter(|w| !w.1["adult_said"].is_null()).map(|w| w.0).collect();
            sqlx::query("UPDATE platform.import_ask SET wants = wants - 'birth_date' - CASE WHEN target_id = ANY($2) THEN 'adult_said' ELSE '' END WHERE target_id = ANY($1) AND settled_at IS NULL")
                .bind(&ids)
                .bind(said)
                .execute(&mut *db)
                .await?;
            sqlx::query("DELETE FROM platform.import_ask WHERE target_id = ANY($1) AND settled_at IS NULL AND wants = '{}'")
                .bind(&ids)
                .execute(&mut *db)
                .await?;
        }
        let of = if file == "relationships" { file } else { "people" };
        for (target, ask) in self.asks.iter().filter(|a| ids.contains(a.0)) {
            put(db, batch, of, *target, ask).await?;
        }
        // Another category, place or tie can make an adult of somebody too. They stay a child until somebody says so.
        let grown: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE people.person p SET adult_said = false WHERE id = ANY($1) AND birth_date IS NULL AND adult_said IS NULL AND people.is_adult(p) RETURNING id",
        )
        .bind(&self.children)
        .fetch_all(&mut *db)
        .await?;
        for id in grown {
            put(db, batch, "people", id, &Ask { stands: json!({ "adult_said": false }), wants: json!({ "adult_said": true }) }).await?;
        }
        Ok(())
    }
}

async fn put(db: &mut PgConnection, batch: Uuid, file: &str, target: Uuid, ask: &Ask) -> Result<()> {
    sqlx::query(
        "INSERT INTO platform.import_ask AS a (id, batch_id, file, target_id, stands, wants) VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (target_id) WHERE settled_at IS NULL DO UPDATE SET batch_id = excluded.batch_id, stands = a.stands || excluded.stands, wants = a.wants || excluded.wants",
    )
    .bind(Uuid::now_v7())
    .bind(batch)
    .bind(file)
    .bind(target)
    .bind(&ask.stands)
    .bind(&ask.wants)
    .execute(db)
    .await?;
    Ok(())
}

/// Nobody has to decide what makes no difference: that somebody is an adult who counts as one anyway, and a tie the
/// other system does not have any more.
pub(crate) async fn drop_idle(db: &mut PgConnection, batch: Uuid) -> Result<()> {
    sqlx::query(
        "DELETE FROM platform.import_ask a USING platform.import_batch b WHERE b.id = $1 AND a.settled_at IS NULL AND (
           a.batch_id = b.id AND a.wants = '{\"adult_said\": true}' AND EXISTS (SELECT 1 FROM people.person p WHERE p.id = a.target_id AND people.is_adult(p))
           OR a.file = 'relationships' AND EXISTS (SELECT 1 FROM platform.import_record r WHERE r.source = b.source AND r.file = a.file AND r.target_id = a.target_id AND r.gone_at IS NOT NULL))",
    )
    .bind(batch)
    .execute(db)
    .await?;
    Ok(())
}

// --------------------------------------------------------------------- routes

/// Something an import brought that waits for a person.
#[derive(Serialize, ToSchema)]
pub struct ImportAsk {
    pub id: Uuid,
    /// Whom it is about.
    pub person_id: Uuid,
    pub person: String,
    /// What it would change, in words.
    #[schema(example = "Ada Moss can book for and pay for Ben Moss.")]
    pub says: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AskFind {
    /// The id of the last one you have.
    pub after: Option<Uuid>,
}

#[derive(FromRow)]
struct Open {
    id: Uuid,
    file: String,
    target_id: Uuid,
    stands: Value,
    wants: Value,
    person_id: Uuid,
    person: String,
    /// Who holds the rights, when it is about a tie.
    holder: Option<String>,
}
const OPEN: &str = "SELECT a.id, a.file, a.target_id, a.stands, a.wants, p.id AS person_id, p.first_name || ' ' || p.last_name AS person, h.first_name || ' ' || h.last_name AS holder
  FROM platform.import_ask a JOIN people.person p ON p.id = CASE a.file WHEN 'people' THEN a.target_id ELSE (a.wants->>'to_person_id')::uuid END
  LEFT JOIN people.person h ON a.file = 'relationships' AND h.id = (a.wants->>'from_person_id')::uuid
  WHERE a.batch_id = $1 AND a.settled_at IS NULL AND people.at_clubs(p.id, $2) AND (h.id IS NULL OR people.at_clubs(h.id, $2))";

impl Open {
    fn says(&self) -> Result<String> {
        let date = |of: &Value| of.as_str().map(String::from);
        if self.file == "relationships" {
            let tie: Tie = serde_json::from_value(self.wants.clone())?;
            let until = tie.ends_on.map_or(String::new(), |d| format!(", until {d}"));
            return Ok(format!("{} can {} {}{until}.", self.holder.as_deref().unwrap_or_default(), family::in_words(&tie.rights), self.person));
        }
        if self.wants.get("birth_date").is_none() {
            return Ok(format!("{} is an adult.", self.person));
        }
        Ok(match (date(&self.stands["birth_date"]), date(&self.wants["birth_date"])) {
            (Some(was), Some(new)) => format!("{} was born on {new}, not on {was}.", self.person),
            (Some(was), None) => format!("{} has no birth date. Harbor has {was}.", self.person),
            (None, Some(new)) => format!("{} was born on {new}, so they are an adult.", self.person),
            (None, None) => format!("{} has no birth date.", self.person),
        })
    }
}

/// Rights over somebody and birth dates that an import brought and that wait for a person to allow them, 100 at a time.
#[utoipa::path(get, path = "/v1/imports/{id}/waiting", operation_id = "importWaiting", tag = "Moving data", params(("id" = Uuid, Path), AskFind), responses((status = 200, body = [ImportAsk])))]
pub async fn waiting(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<AskFind>) -> Result<Json<Vec<ImportAsk>>> {
    caller.need("imports.run")?;
    let mine = caller.clubs("people.read")?;
    let open: Vec<Open> = sqlx::query_as(crate::db::fixed(format!("{OPEN} AND a.id > $3 ORDER BY a.id LIMIT {PAGE}")))
        .bind(id)
        .bind(mine)
        .bind(q.after.unwrap_or(Uuid::nil()))
        .fetch_all(&app.pool)
        .await?;
    open.into_iter().map(|a| Ok(ImportAsk { says: a.says()?, id: a.id, person_id: a.person_id, person: a.person })).collect::<Result<Vec<_>>>().map(Json)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct AsksSettled {
    /// Up to 100, as `importWaiting` gives them.
    pub ids: Vec<Uuid>,
    /// False leaves them out, and what is in Harbor stays.
    pub allow: bool,
}

#[derive(Serialize, ToSchema)]
pub struct AskProblem {
    pub id: Uuid,
    pub detail: String,
}

#[derive(Serialize, ToSchema)]
pub struct AsksDone {
    pub settled: i64,
    /// Those that wait on, with the reason.
    pub refused: Vec<AskProblem>,
}

/// Allow what waits of an import, or leave it out. A person who signed in within the last ten minutes does this, at a club that knows
/// everybody it is about.
#[utoipa::path(post, path = "/v1/imports/{id}/waiting", operation_id = "settleImportWaiting", tag = "Moving data", params(("id" = Uuid, Path)), request_body = AsksSettled,
    responses((status = 200, body = AsksDone), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub async fn settle(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<AsksSettled>) -> Result<Answer> {
    caller.need("imports.run")?;
    let mine = caller.clubs("people.write")?;
    caller.proved_person()?;
    if body.ids.is_empty() || body.ids.len() as i64 > PAGE {
        return Err(Error::invalid("ids", format!("Choose between 1 and {PAGE}.")));
    }
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/imports/{id}/waiting")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let actor = caller.actor();
    sqlx::query("SELECT 1 FROM platform.import_ask WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&body.ids).execute(&mut **tx).await?;
    let open: Vec<Open> =
        sqlx::query_as(crate::db::fixed(format!("{OPEN} AND a.id = ANY($3) ORDER BY a.id"))).bind(id).bind(&mine).bind(&body.ids).fetch_all(&mut **tx).await?;
    let mut done = Vec::new();
    let known: Vec<Uuid> = open.iter().map(|a| a.id).collect();
    let mut refused: Vec<AskProblem> = body
        .ids
        .iter()
        .filter(|id| !known.contains(id))
        .map(|id| AskProblem { id: *id, detail: "It is settled already, or your clubs do not know everybody it is about.".into() })
        .collect();
    for ask in open {
        if body.allow {
            // The rule about who runs a club's people holds here as it did for the import itself.
            let follows: bool =
                sqlx::query_scalar("SELECT coalesce(platform.person_runner($1, 'people') = 'there', false)").bind(ask.person_id).fetch_one(&mut **tx).await?;
            sqlx::query("SELECT set_config('harbor.follows', $1, true)").bind(if follows { "on" } else { "" }).execute(&mut **tx).await?;
            // What the database refuses for one of them leaves the others as they are.
            let mut one = Connection::begin(&mut **tx).await?;
            let made = if ask.file == "relationships" { allow_tie(&mut one, &caller, &ask).await } else { allow_person(&mut one, &caller, &ask).await };
            match made {
                Ok(()) => one.commit().await?,
                Err(Error::Told(p)) => {
                    one.rollback().await?;
                    refused.push(AskProblem { id: ask.id, detail: p.detail });
                    continue;
                }
                Err(e) => return Err(e),
            }
        } else {
            let after = json!({ "title": "Left out of an import", "says": ask.says()?, "with_id": id });
            audit(tx, &actor, "import.left_out", ("import", id), Some(ask.person_id), None, Some(after)).await?;
        }
        done.push(ask.id);
    }
    sqlx::query("UPDATE platform.import_ask SET settled_at = now(), settled_by = $2 WHERE id = ANY($1)")
        .bind(&done)
        .bind(json!({ "by": actor, "allowed": body.allow }))
        .execute(&mut **tx)
        .await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &AsksDone { settled: done.len() as i64, refused })?).await
}

fn changed_since() -> Error {
    Error::conflict("It was changed in Harbor since. Leave it out, and make the change there.")
}

/// The next import still knows the record as the one it wrote.
async fn still_loaded(db: &mut PgConnection, file: &str, target: Uuid, was: i32, now: i32) -> Result<()> {
    sqlx::query("UPDATE platform.import_record SET target_version = $4 WHERE target_id = $2 AND file = $1 AND target_version = $3")
        .bind(file)
        .bind(target)
        .bind(was)
        .bind(now)
        .execute(db)
        .await?;
    Ok(())
}

async fn allow_tie(tx: &mut PgConnection, caller: &Caller, ask: &Open) -> Result<()> {
    let (stands, wants): (Tie, Tie) = (serde_json::from_value(ask.stands.clone())?, serde_json::from_value(ask.wants.clone())?);
    let before = family::tie(tx, ask.target_id).await?;
    let same = (before.from_person_id, before.to_person_id, before.ends_on) == (stands.from_person_id, stands.to_person_id, stands.ends_on)
        && before.rights.len() == stands.rights.len()
        && before.rights.iter().all(|r| stands.rights.contains(r));
    if !same {
        return Err(changed_since());
    }
    let holder = ask.holder.as_deref().unwrap_or_default();
    family::old_enough(tx, wants.from_person_id, holder, &wants.rights).await?;
    sqlx::query("UPDATE people.relationship SET rights = $2, starts_on = $3, ends_on = $4, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(ask.target_id)
        .bind(&wants.rights)
        .bind(wants.starts_on)
        .bind(wants.ends_on)
        .execute(&mut *tx)
        .await?;
    let made = family::tie(tx, ask.target_id).await?;
    still_loaded(tx, &ask.file, ask.target_id, before.version, made.version).await?;
    let was = (!before.rights.is_empty()).then(|| json!({ "rights": before.rights, "ends_on": before.ends_on }));
    let (action, title) = if was.is_some() { ("relationship.changed", "Rights changed") } else { ("relationship.added", "Rights given") };
    family::tie_told(tx, caller, action, &made, was, title, ask.says()?).await
}

async fn allow_person(tx: &mut PgConnection, caller: &Caller, ask: &Open) -> Result<()> {
    let before = people::profile(tx, ask.target_id, true).await?;
    let now = json!({ "birth_date": before.birth_date, "adult_said": before.adult_said });
    let asked = ask.wants.as_object().cloned().unwrap_or_default();
    if before.status == "closed" || asked.keys().any(|k| now.get(k) != ask.stands.get(k)) {
        return Err(changed_since());
    }
    let born: Option<NaiveDate> = match asked.get("birth_date") {
        Some(date) => serde_json::from_value(date.clone())?,
        None => before.birth_date,
    };
    let said = if asked.contains_key("adult_said") { Some(true) } else { before.adult_said };
    sqlx::query("UPDATE people.person SET birth_date = $2, adult_said = $3, version = version + 1, updated_at = now() WHERE id = $1")
        .bind(ask.target_id)
        .bind(born)
        .bind(said)
        .execute(&mut *tx)
        .await?;
    let after = people::profile(tx, ask.target_id, false).await?;
    still_loaded(tx, &ask.file, ask.target_id, before.version, after.version).await?;
    let actor = caller.actor();
    let changed: Vec<&String> = asked.keys().collect();
    let was: Map<String, Value> = asked.keys().map(|k| (k.clone(), now[k].clone())).collect();
    event(tx, &actor, "person.updated", ("person", after.id), after.version, json!({ "changed": changed })).await?;
    let mut new = asked.clone();
    if new.contains_key("adult_said") {
        new.insert("reason".into(), json!("It came with an import"));
    }
    let action = if asked.contains_key("birth_date") { "person.updated" } else { "person.adult_said" };
    audit(tx, &actor, action, ("person", after.id), Some(after.id), Some(was.into()), Some(new.into())).await
}
