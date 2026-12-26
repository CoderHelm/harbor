//! Rights over somebody that nobody at the club has confirmed: at the front desk, where one family stands, and those of a
//! whole import at once.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::access::{AtClub, at_desk};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, Begin};
use crate::emails::{explained, in_both};
use crate::error::{Error, Problem, Result};
use crate::family;
use crate::lists::{Ask, Asked, Field, Holds, List, ListMarks, ListPlace};
use crate::people;
use crate::people_find::looked_after_by;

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
    /// The names of up to three staff of this club who can, when you cannot.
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
            "SELECT u.name FROM platform.staff_user u WHERE u.name NOT LIKE '%@%' AND u.id IN (SELECT platform.staff_who_may('people.write', $1)) AND NOT EXISTS (SELECT 1 FROM unnest($2::uuid[]) c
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

/// What stands in the way of a right `r` that `f` holds: an `email` of theirs that nobody decided about, that they are a
/// `child` who would sign or pay, or a `club` among these others that has a say. Otherwise it is `ready`.
macro_rules! why {
    ($others:literal) => {
        concat!(
            "CASE WHEN EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = f.id AND c.kind = 'email' AND c.ended_at IS NULL
                AND NOT EXISTS (SELECT 1 FROM people.email_decision d WHERE d.person_id = f.id AND d.email = lower(c.value))) THEN 'email'
               WHEN r.rights && ARRAY['sign_for', 'pay_for'] AND f.birth_date IS NOT NULL AND NOT people.of_age(f.birth_date) THEN 'child'
               WHEN cardinality(",
            $others,
            ") > 0 AND (EXISTS (SELECT 1 FROM people.listed r WHERE r.id = f.id AND ",
            looked_after_by!($others),
            ") OR EXISTS (SELECT 1 FROM people.relationship t JOIN people.listed r ON r.id = t.to_person_id WHERE t.from_person_id = f.id AND cardinality(t.rights) > 0
                 AND (t.ends_on IS NULL OR t.ends_on >= members.day(NULL)) AND ",
            looked_after_by!($others),
            ")) THEN 'club' ELSE 'ready' END"
        )
    };
}
pub(crate) use why;

/// Whether these clubs look after both.
macro_rules! both {
    ($clubs:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM people.listed r WHERE r.id = f.id AND ",
            looked_after_by!($clubs),
            ") AND EXISTS (SELECT 1 FROM people.listed r WHERE r.id = o.id AND ",
            looked_after_by!($clubs),
            ")"
        )
    };
}

/// Every right that nobody has confirmed and that is not over.
macro_rules! open {
    () => {
        "people.relationship r JOIN people.person f ON f.id = r.from_person_id AND f.status = 'active' AND NOT r.confirmed AND r.rights <> '{}'
             AND (r.ends_on IS NULL OR r.ends_on >= platform.today(NULL)) JOIN people.person o ON o.id = r.to_person_id AND o.status = 'active'"
    };
}

/// A right that still stands as the file of the import `i` gave it.
macro_rules! as_it_came {
    () => {
        "i.target_id = r.id AND i.file = 'relationships' AND i.gone_at IS NULL AND i.target_version = r.version"
    };
}
pub(crate) use as_it_came;

const RIGHTS: List = List {
    name: "rights-to-confirm",
    from: open!(),
    mine: both!("{}"),
    at: both!("{}"),
    search: "lower(f.first_name || ' ' || f.last_name || ' ' || o.first_name || ' ' || o.last_name) LIKE {}",
    short: "",
    fields: &[
        Field::new("holder", Holds::Text).sort(&["lower(f.last_name)", "lower(f.first_name)"]),
        Field::new("person", Holds::Text).sort(&["lower(o.last_name)", "lower(o.first_name)"]),
        Field::new("club", Holds::Text).join("LEFT JOIN platform.club home ON home.id = f.home_club_id").sort(&[
            "coalesce(lower(home.name), '')",
            "lower(f.last_name)",
            "lower(f.first_name)",
        ]),
        Field::new("club_id", Holds::Id).is("f.home_club_id = ANY({})"),
        Field::new("import_id", Holds::Id).is(concat!("EXISTS (SELECT 1 FROM platform.import_record i WHERE ", as_it_came!(), " AND i.batch_id = ANY({}))")),
        Field::new("right", Holds::OneOf(&["view", "book_for", "pay_for", "sign_for", "pick_up"])).is("r.rights && {}"),
        Field::new("why", Holds::OneOf(&["ready", "email", "child", "club"]))
            .is(concat!(why!("ARRAY(SELECT jsonb_array_elements_text({found})::uuid)"), " = ANY({})")),
        Field::new("ends_on", Holds::Day).is("r.ends_on").empty("r.ends_on IS NULL"),
    ],
    usual: "holder",
    sums: &[],
};

/// The clubs that somebody does not look after.
pub(crate) async fn others(db: &mut PgConnection, mine: &Option<Vec<Uuid>>) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar("SELECT id FROM platform.club WHERE id <> ALL($1)").bind(mine).fetch_all(db).await?)
}

/// A right over somebody that nobody has confirmed.
#[derive(Serialize, FromRow, ToSchema)]
pub struct OpenRight {
    pub id: Uuid,
    pub holder_id: Uuid,
    #[schema(example = "Ada Moss")]
    pub holder: String,
    pub person_id: Uuid,
    #[schema(example = "Leo Moss")]
    pub person: String,
    pub rights: Vec<String>,
    pub ends_on: Option<NaiveDate>,
    /// Where the holder is at home.
    pub club: Option<String>,
    /// `ready` when it can be confirmed. `email`: nobody has decided whose an email of the holder is. `child`: the holder is
    /// under 18 and would sign or pay for somebody. `club`: a club that you do not look after knows the holder or somebody they act for.
    pub why: String,
}

#[derive(Serialize, ToSchema)]
pub struct OpenRights {
    pub rows: Vec<OpenRight>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// A page of the rights over somebody that nobody has confirmed. Filter by `import_id` for those that one import brought and that still are as it brought them.
#[utoipa::path(get, path = "/v1/rights-to-confirm/page", operation_id = "pageRightsToConfirm", tag = "People", params(Ask),
    responses((status = 200, body = OpenRights), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<OpenRights>> {
    let (asked, others) = question(&app, &caller, &ask).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let rows = sqlx::query_as(concat!(
        "SELECT r.id, f.id AS holder_id, f.first_name || ' ' || f.last_name AS holder, o.id AS person_id, o.first_name || ' ' || o.last_name AS person, r.rights, r.ends_on, home.name AS club, ",
        why!("$2::uuid[]"),
        " AS why FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n) JOIN people.relationship r ON r.id = x.id JOIN people.person f ON f.id = r.from_person_id JOIN people.person o ON o.id = r.to_person_id
          LEFT JOIN platform.club home ON home.id = f.home_club_id ORDER BY x.n"
    ))
    .bind(ids)
    .bind(others)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(OpenRights { rows, place }))
}

/// Places spread over the list of rights to confirm, for moving through it quickly.
#[utoipa::path(get, path = "/v1/rights-to-confirm/marks", operation_id = "markRightsToConfirm", tag = "People", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let (asked, _) = question(&app, &caller, &ask).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

async fn question(app: &App, caller: &Caller, ask: &Ask) -> Result<(Asked, Vec<Uuid>)> {
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    let mut db = app.pool.acquire().await?;
    let others = others(&mut db, &mine).await?;
    Ok((RIGHTS.read(&mut db, ask, mine).await?.with(json!(others)), others))
}

/// An import with rights that nobody has confirmed.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ImportWithRights {
    pub id: Uuid,
    #[schema(example = "Members and families")]
    pub name: String,
    pub by: Option<String>,
    pub finished_at: Option<DateTime<Utc>>,
    /// How many can be confirmed together.
    pub ready: i64,
    /// How many have to be looked at one by one.
    pub left_out: i64,
}

/// Imports that brought rights over somebody which nobody at the club has confirmed, newest first, up to 50. Harbor knows only the last import of each right.
#[utoipa::path(get, path = "/v1/rights-to-confirm", operation_id = "listImportsWithRights", tag = "People", responses((status = 200, body = [ImportWithRights])))]
pub async fn imports(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ImportWithRights>>> {
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    let mut db = app.pool.acquire().await?;
    let others = others(&mut db, &mine).await?;
    let sql = concat!(
        "SELECT b.id, b.name, b.started_by ->> 'name' AS by, b.finished_at, x.ready, x.left_out FROM platform.import_batch b JOIN (
           SELECT batch_id, count(*) FILTER (WHERE why = 'ready') AS ready, count(*) FILTER (WHERE why <> 'ready') AS left_out FROM (
             SELECT DISTINCT i.batch_id, r.id, ",
        why!("$2::uuid[]"),
        " AS why FROM ",
        open!(),
        " JOIN platform.import_record i ON ",
        as_it_came!(),
        " WHERE $1::uuid[] IS NULL OR ",
        both!("$1::uuid[]"),
        ") w GROUP BY batch_id) x ON x.batch_id = b.id ORDER BY b.created_at DESC, b.id LIMIT 50"
    );
    Ok(Json(sqlx::query_as(sql).bind(mine).bind(others).fetch_all(&mut *db).await?))
}

/// What confirming the rights of one import would do. The rights themselves are in `pageRightsToConfirm`.
#[derive(Serialize, ToSchema)]
pub struct ImportedRights {
    #[schema(example = "Members and families")]
    pub name: String,
    /// How many would be confirmed. Send it along, so that nobody confirms others than were counted.
    pub ready: i64,
    /// When they were counted. Send it along too.
    pub as_of: DateTime<Utc>,
    /// How many of this import are confirmed already.
    pub confirmed: i64,
    /// Left out: nobody has decided whose an email of the holder is.
    pub email_undecided: i64,
    /// Left out: a club that you do not look after knows the holder or somebody they act for.
    pub other_clubs: i64,
    /// Left out: the holder is under 18 and would sign or pay for somebody.
    pub too_young: i64,
}

/// How many rights over somebody one import brought that can be confirmed together, how many are confirmed, and how many are left out and why.
#[utoipa::path(get, path = "/v1/rights-to-confirm/{id}", operation_id = "readImportedRights", tag = "People", params(("id" = Uuid, Path)),
    responses((status = 200, body = ImportedRights), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<ImportedRights>> {
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    let mut tx = app.pool.begin().await?;
    // The numbers are all of the same moment.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    let missing = || Error::not_found("import with rights to confirm");
    let name: String =
        sqlx::query_scalar("SELECT name FROM platform.import_batch WHERE id = $1").bind(id).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
    let others = others(&mut tx, &mine).await?;
    let (as_of, ready, email_undecided, other_clubs, too_young): (DateTime<Utc>, i64, i64, i64, i64) = sqlx::query_as(concat!(
        "SELECT now(), count(*) FILTER (WHERE why = 'ready'), count(*) FILTER (WHERE why = 'email'), count(*) FILTER (WHERE why = 'club'), count(*) FILTER (WHERE why = 'child') FROM (SELECT ",
        why!("$3::uuid[]"),
        " AS why FROM ",
        open!(),
        " WHERE EXISTS (SELECT 1 FROM platform.import_record i WHERE ",
        as_it_came!(),
        " AND i.batch_id = $1) AND ($2::uuid[] IS NULL OR ",
        both!("$2::uuid[]"),
        ")) x"
    ))
    .bind(id)
    .bind(&mine)
    .bind(&others)
    .fetch_one(&mut *tx)
    .await?;
    let confirmed: i64 = sqlx::query_scalar(concat!(
        "SELECT count(*) FROM people.relationship r JOIN people.person f ON f.id = r.from_person_id JOIN people.person o ON o.id = r.to_person_id
         WHERE r.confirmed AND r.rights <> '{}' AND EXISTS (SELECT 1 FROM platform.import_record i WHERE i.target_id = r.id AND i.file = 'relationships' AND i.batch_id = $1) AND ($2::uuid[] IS NULL OR ",
        both!("$2::uuid[]"),
        ")"
    ))
    .bind(id)
    .bind(&mine)
    .fetch_one(&mut *tx)
    .await?;
    if ready + email_undecided + other_clubs + too_young + confirmed == 0 {
        return Err(missing());
    }
    Ok(Json(ImportedRights { name, ready, as_of, confirmed, email_undecided, other_clubs, too_young }))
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
    /// By this call.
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
    let sql = concat!(
        "SELECT r.id, f.id FROM ",
        open!(),
        " WHERE EXISTS (SELECT 1 FROM platform.import_record i WHERE ",
        as_it_came!(),
        " AND i.batch_id = $1) AND ($2::uuid[] IS NULL OR ",
        both!("$2::uuid[]"),
        ") AND r.updated_at <= $4 AND ($5::uuid[] IS NULL OR r.id = ANY($5)) AND ",
        why!("$3::uuid[]"),
        " = 'ready' ORDER BY r.id"
    );
    Ok(sqlx::query_as(sql).bind(import).bind(mine).bind(others).bind(as_of).bind(only).fetch_all(db).await?)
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
        return Err(Error::conflict("Something changed since these were counted. Look at them again."));
    }
    let some = &all[..all.len().min(AT_ONCE)];
    // Whoever changes one of them or brings an email meanwhile is waited for, and what they changed is left out.
    people::lock(tx, &some.iter().map(|r| r.1).collect::<Vec<_>>()).await?;
    let ids: Vec<Uuid> = some.iter().map(|r| r.0).collect();
    sqlx::query("SELECT 1 FROM people.relationship WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&ids).execute(&mut **tx).await?;
    let mut sure: Vec<Uuid> = ready(tx, id, &mine, &others, body.as_of, Some(&ids)).await?.into_iter().map(|r| r.0).collect();
    if mine.is_some() {
        // The list of members can be a moment behind, and this gives rights.
        sure = sqlx::query_scalar(
            "SELECT t.id FROM people.relationship t WHERE t.id = ANY($1) AND people.at_clubs(t.from_person_id, $2) AND people.at_clubs(t.to_person_id, $2)
               AND (cardinality($3::uuid[]) = 0 OR NOT EXISTS (SELECT 1 FROM unnest(people.acts_for(t.from_person_id) || t.from_person_id) who WHERE people.at_clubs(who, $3))) ORDER BY t.id",
        )
        .bind(&sure)
        .bind(&mine)
        .bind(&others)
        .fetch_all(&mut **tx)
        .await?;
    }
    let confirmed = family::confirm_ties(tx, &caller.actor(), &sure, &json!({ "reason": how, "with_id": id })).await? as i64;
    let done = ImportedConfirmed { confirmed, left: (all.len() - some.len()) as i64 };
    if confirmed > 0 {
        let told = json!({ "confirmed": confirmed, "left": done.left, "reason": how });
        change::audit(tx, &caller.actor(), "import.rights_confirmed", ("import", id), None, None, Some(told)).await?;
    }
    change.finish(&app, Answer::unversioned(StatusCode::OK, &done)?).await
}
