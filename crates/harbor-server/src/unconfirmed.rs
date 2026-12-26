//! Rights over somebody that nobody at the club has confirmed: at the front desk, where one family stands, and those of a
//! whole import at once.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{AtClub, at_desk};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin};
use crate::emails::{explained, in_both};
use crate::error::{Error, Problem, Result};
use crate::family;
use crate::people;

/// What waits between somebody and those who are known at this desk.
const HERE: &str = "FROM people.relationship t JOIN people.person f ON f.id = t.from_person_id JOIN people.person o ON o.id = t.to_person_id
   WHERE $1 IN (t.from_person_id, t.to_person_id) AND NOT t.confirmed AND t.rights <> '{}' AND f.status = 'active' AND o.status = 'active'
     AND (t.ends_on IS NULL OR t.ends_on >= platform.today($2))
     AND access.at_desk(CASE WHEN f.id = $1 THEN o.id ELSE f.id END, ARRAY[$2]::uuid[], ARRAY[$2]::uuid[])";

/// The same in a sentence for each, for the card at the desk.
pub async fn told(db: &mut PgConnection, person: Uuid, club: Uuid) -> Result<Vec<(Uuid, String)>> {
    let rows: Vec<(Uuid, String, String, Vec<String>)> = sqlx::query_as(crate::db::fixed(format!(
        "SELECT t.id, f.first_name || ' ' || f.last_name, o.first_name || ' ' || o.last_name, t.rights {HERE} ORDER BY t.id LIMIT 5"
    )))
    .bind(person)
    .bind(club)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, holder, whom, rights)| (id, format!("Nobody has confirmed that {holder} can {} {whom}.", family::in_words(&rights))))
        .collect())
}

/// A right that waits to be confirmed, and who can do it.
#[derive(Serialize, FromRow, ToSchema)]
pub struct RightAtDesk {
    pub id: Uuid,
    /// Send it along when you confirm, so that nobody confirms more than was on the screen.
    pub version: i32,
    pub holder_id: Uuid,
    #[schema(example = "Ada Moss")]
    pub holder: String,
    pub person_id: Uuid,
    #[schema(example = "Leo Moss")]
    pub person: String,
    pub rights: Vec<String>,
    pub ends_on: Option<NaiveDate>,
    /// You can confirm it with `confirmEmails`.
    #[sqlx(default)]
    pub can_confirm: bool,
    /// Emails of the holder that nobody has decided about. They are confirmed along with the right. Empty when you cannot confirm it.
    pub emails: Vec<String>,
    /// Up to three staff who can, when you cannot.
    #[sqlx(default)]
    #[schema(example = json!(["Marta Quill"]))]
    pub who_can: Vec<String>,
}

/// Rights over this person, and of this person over others, that nobody has confirmed. Such a right signs, pays and books nothing.
#[utoipa::path(get, path = "/v1/desk/people/{id}/rights", operation_id = "listRightsAtDesk", tag = "Front desk", params(("id" = Uuid, Path), AtClub),
    responses((status = 200, body = [RightAtDesk]), (status = 404, body = Problem)))]
pub async fn here(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<AtClub>) -> Result<Json<Vec<RightAtDesk>>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let id = at_desk(&mut db, &caller, id).await?;
    let mut rows: Vec<RightAtDesk> = sqlx::query_as(crate::db::fixed(format!(
        "SELECT t.id, t.version, f.id AS holder_id, f.first_name || ' ' || f.last_name AS holder, o.id AS person_id, o.first_name || ' ' || o.last_name AS person, t.rights, t.ends_on,
           people.undecided_emails(f.id) AS emails {HERE} ORDER BY t.id LIMIT 5"
    )))
    .bind(id)
    .bind(q.club_id)
    .fetch_all(&mut *db)
    .await?;
    let mine = in_both(caller.clubs_or_none("people.write"), caller.clubs_or_none("people.read"));
    for r in &mut rows {
        // Every club that knows the holder or anybody they hold rights over has a say.
        let needed: Vec<Uuid> = sqlx::query_scalar(
            "SELECT c.id FROM platform.club c WHERE EXISTS (SELECT 1 FROM unnest(people.acts_for($1) || $1::uuid) who WHERE people.at_clubs(who, ARRAY[c.id]))",
        )
        .bind(r.holder_id)
        .fetch_all(&mut *db)
        .await?;
        r.can_confirm = caller.person().is_ok() && mine.as_ref().is_none_or(|m| !needed.is_empty() && needed.iter().all(|c| m.contains(c)));
        if r.can_confirm {
            continue;
        }
        r.emails.clear();
        r.who_can = sqlx::query_scalar(
            "SELECT u.name FROM platform.staff_user u WHERE u.id IN (SELECT platform.staff_who_may('people.write', $1)) AND NOT EXISTS (SELECT 1 FROM unnest($2::uuid[]) c
               WHERE u.id NOT IN (SELECT platform.staff_who_may('people.write', c)) OR u.id NOT IN (SELECT platform.staff_who_may('people.read', c))) ORDER BY u.name, u.id LIMIT 3",
        )
        .bind(q.club_id)
        .bind(&needed)
        .fetch_all(&mut *db)
        .await?;
    }
    Ok(Json(rows))
}

// --------------------------------------------------------- those of a whole import

/// The rights of one import that still stand as its file gave them and that nobody has confirmed, each with why it is left
/// out. `$1` is the import, `$2` the clubs of whoever asks and `$3` all the others.
const OF_IMPORT: &str = "SELECT t.id, f.id AS holder_id, f.first_name || ' ' || f.last_name AS holder, o.id AS person_id, o.first_name || ' ' || o.last_name AS person, t.rights, t.ends_on, t.updated_at,
     CASE WHEN people.undecided_emails(f.id) <> '{}' THEN 'email'
       WHEN cardinality($3::uuid[]) > 0 AND EXISTS (SELECT 1 FROM unnest(people.acts_for(f.id) || f.id) who WHERE people.at_clubs(who, $3)) THEN 'club'
       WHEN t.rights && '{sign_for,pay_for}' AND f.birth_date IS NOT NULL AND NOT people.of_age(f.birth_date) THEN 'child' END AS why
   FROM people.relationship t JOIN platform.import_record r ON r.target_id = t.id AND r.file = 'relationships' AND r.gone_at IS NULL AND r.target_version = t.version
     JOIN people.person f ON f.id = t.from_person_id JOIN people.person o ON o.id = t.to_person_id
   WHERE r.batch_id = $1 AND NOT t.confirmed AND t.rights <> '{}' AND (t.ends_on IS NULL OR t.ends_on >= platform.today(NULL)) AND f.status = 'active' AND o.status = 'active'
     AND people.at_clubs(f.id, $2) AND people.at_clubs(o.id, $2)";

/// The clubs that somebody does not look after.
async fn others(db: &mut PgConnection, mine: &Option<Vec<Uuid>>) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar("SELECT id FROM platform.club WHERE id <> ALL($1)").bind(mine).fetch_all(db).await?)
}

/// An import with rights that nobody has confirmed.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ImportWithRights {
    pub id: Uuid,
    #[schema(example = "Members and families")]
    pub name: String,
    pub by: Option<String>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// Imports that brought rights over somebody which nobody at the club has confirmed, newest first, up to 50. Harbor knows only the last import of each right.
#[utoipa::path(get, path = "/v1/rights-to-confirm", operation_id = "listImportsWithRights", tag = "People", responses((status = 200, body = [ImportWithRights])))]
pub async fn imports(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ImportWithRights>>> {
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    let sql = "SELECT b.id, b.name, b.started_by ->> 'name' AS by, b.finished_at FROM platform.import_batch b WHERE EXISTS (
         SELECT 1 FROM people.relationship t JOIN platform.import_record r ON r.target_id = t.id AND r.file = 'relationships' AND r.gone_at IS NULL AND r.target_version = t.version
         WHERE r.batch_id = b.id AND NOT t.confirmed AND t.rights <> '{}' AND (t.ends_on IS NULL OR t.ends_on >= platform.today(NULL))
           AND people.at_clubs(t.from_person_id, $1) AND people.at_clubs(t.to_person_id, $1)) ORDER BY b.created_at DESC LIMIT 50";
    Ok(Json(sqlx::query_as(sql).bind(mine).fetch_all(&app.pool).await?))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ImportedRight {
    pub id: Uuid,
    pub holder_id: Uuid,
    #[schema(example = "Ada Moss")]
    pub holder: String,
    pub person_id: Uuid,
    #[schema(example = "Leo Moss")]
    pub person: String,
    pub rights: Vec<String>,
    pub ends_on: Option<NaiveDate>,
}

/// What confirming the rights of one import would do.
#[derive(Serialize, ToSchema)]
pub struct ImportedRights {
    /// How many would be confirmed. Send it along, so that nobody confirms others than were counted.
    pub ready: i64,
    /// When they were counted. Send it along too.
    pub as_of: DateTime<Utc>,
    /// Left out: nobody has decided whose an email of the holder is.
    pub email_undecided: i64,
    /// Left out: a club that you do not look after knows the holder or somebody they act for.
    pub other_clubs: i64,
    /// Left out: the holder is under 18 and would sign or pay for somebody.
    pub too_young: i64,
    /// Up to 100 of those that would be confirmed.
    pub rights: Vec<ImportedRight>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AfterRight {
    /// The `id` of the last right you have.
    pub after: Option<Uuid>,
}

/// The rights over somebody that one import brought and that can be confirmed together, with how many are left out and why.
#[utoipa::path(get, path = "/v1/rights-to-confirm/{id}", operation_id = "readImportedRights", tag = "People", params(("id" = Uuid, Path), AfterRight),
    responses((status = 200, body = ImportedRights), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<AfterRight>) -> Result<Json<ImportedRights>> {
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    let mut tx = app.pool.begin().await?;
    // The numbers and the list are of the same moment.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    let others = others(&mut tx, &mine).await?;
    let (as_of, ready, email_undecided, other_clubs, too_young): (DateTime<Utc>, i64, i64, i64, i64) = sqlx::query_as(crate::db::fixed(format!(
        "SELECT now(), count(*) FILTER (WHERE why IS NULL), count(*) FILTER (WHERE why = 'email'), count(*) FILTER (WHERE why = 'club'), count(*) FILTER (WHERE why = 'child') FROM ({OF_IMPORT}) x"
    )))
    .bind(id)
    .bind(&mine)
    .bind(&others)
    .fetch_one(&mut *tx)
    .await?;
    if ready + email_undecided + other_clubs + too_young == 0 {
        return Err(Error::not_found("import with rights to confirm"));
    }
    let rights =
        sqlx::query_as(crate::db::fixed(format!("SELECT * FROM ({OF_IMPORT}) x WHERE why IS NULL AND ($4::uuid IS NULL OR id > $4) ORDER BY id LIMIT 100")))
            .bind(id)
            .bind(&mine)
            .bind(&others)
            .bind(q.after)
            .fetch_all(&mut *tx)
            .await?;
    Ok(Json(ImportedRights { ready, as_of, email_undecided, other_clubs, too_young, rights }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ConfirmImported {
    /// As `readImportedRights` gave it, or `left` of the call before.
    pub ready: i64,
    pub as_of: DateTime<Utc>,
    /// How you know. It stays in the history of each of them, with your name and the time.
    #[schema(example = "Compared with the signed forms", max_length = 200)]
    pub how: String,
}

#[derive(Serialize, ToSchema)]
pub struct ImportedConfirmed {
    pub confirmed: i64,
    /// Still to do. Call again with this as `ready` until it is 0.
    pub left: i64,
}

/// The rights of an import that can be confirmed and have not changed since, with who holds them.
async fn ready(
    db: &mut PgConnection,
    import: Uuid,
    mine: &Option<Vec<Uuid>>,
    others: &[Uuid],
    as_of: DateTime<Utc>,
    only: Option<&[Uuid]>,
) -> Result<Vec<(Uuid, Uuid)>> {
    let sql = format!("SELECT id, holder_id FROM ({OF_IMPORT}) x WHERE why IS NULL AND updated_at <= $4 AND ($5::uuid[] IS NULL OR id = ANY($5)) ORDER BY id");
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(import).bind(mine).bind(others).bind(as_of).bind(only).fetch_all(db).await?)
}

/// How many are confirmed in one call.
const AT_ONCE: usize = 1000;

/// Confirm the rights of one import that you looked at, up to 1000 in one call. From then on their holders act for these
/// people. A person who signed in within the last ten minutes does this. Nothing is confirmed when others would be than
/// those you counted.
#[utoipa::path(post, path = "/v1/rights-to-confirm/{id}", operation_id = "confirmImportedRights", tag = "People", params(("id" = Uuid, Path)), request_body = ConfirmImported,
    responses((status = 200, body = ImportedConfirmed), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn confirm(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<ConfirmImported>) -> Result<Answer> {
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    caller.proved_person()?;
    let how = explained(&body.how)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/rights-to-confirm/{id}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let others = others(tx, &mine).await?;
    let all = ready(tx, id, &mine, &others, body.as_of, None).await?;
    if all.is_empty() || all.len() as i64 != body.ready {
        return Err(Error::conflict("This changed since you opened it. Look at it again."));
    }
    let some = &all[..all.len().min(AT_ONCE)];
    // Whoever changes one of them or brings an email meanwhile is waited for, and what they changed is left out.
    people::lock(tx, &some.iter().map(|r| r.1).collect::<Vec<_>>()).await?;
    let ids: Vec<Uuid> = some.iter().map(|r| r.0).collect();
    sqlx::query("SELECT 1 FROM people.relationship WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&ids).execute(&mut **tx).await?;
    let sure: Vec<Uuid> = ready(tx, id, &mine, &others, body.as_of, Some(&ids)).await?.into_iter().map(|r| r.0).collect();
    family::confirm_ties(tx, &caller.actor(), &sure, &json!({ "reason": how, "with_id": id })).await?;
    let done = ImportedConfirmed { confirmed: sure.len() as i64, left: (all.len() - some.len()) as i64 };
    change.finish(&app, Answer::unversioned(StatusCode::OK, &done)?).await
}
