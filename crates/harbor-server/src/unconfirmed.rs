//! Rights over somebody that nobody at the club has confirmed: at the front desk, where one family stands, and those of a
//! whole import at once.

use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::access::{AtClub, at_desk};
use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{self, Answer, Begin};
use crate::db::fixed;
use crate::emails::{explained, in_both};
use crate::error::{Error, Problem, Result, Sent};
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

/// Whether one of these other clubs has a say about a right `r` of `people.open_right`, because it looks after the holder or
/// somebody they act for. The same for a row of `people.open_person`, with who that is. It is asked about a holder whom the caller looks after, so a single club is never one of the others.
macro_rules! others_say {
    ($others:literal) => {
        others_say!($others, "r.holder_id")
    };
    ($others:literal, $holder:literal) => {
        concat!(
            "(cardinality(",
            $others,
            ") > 0 AND (r.one_club IS NULL AND r.clubs && ",
            $others,
            " OR r.plan_ids && ARRAY(SELECT plan_id FROM catalog.plan_reach WHERE cardinality(clubs) = 0 OR clubs && ",
            $others,
            ")) AND (NOT r.by_day OR EXISTS (SELECT 1 FROM unnest(people.acts_for(",
            $holder,
            ") || ",
            $holder,
            ") who WHERE people.at_clubs(who, ",
            $others,
            "))))"
        )
    };
}
pub(crate) use others_say;

/// What stands in the way of such a right: an `email` of the holder that nobody decided about, that they are a `child` who
/// would sign or pay, or a `club` among these others that has a say. Otherwise it is `ready`. The day is `d.day`.
macro_rules! why {
    ($others:literal) => {
        concat!("CASE WHEN r.email_open THEN 'email' WHEN r.grown_on > d.day THEN 'child' WHEN ", others_say!($others), " THEN 'club' ELSE 'ready' END")
    };
}
pub(crate) use why;

/// The same as a test, written so that the database can tell how many it finds.
macro_rules! is_why {
    ($day:literal, $others:literal) => {
        concat!(
            "('email' = ANY({}) AND r.email_open OR 'child' = ANY({}) AND NOT r.email_open AND r.grown_on > ",
            $day,
            " OR 'club' = ANY({}) AND NOT r.email_open AND r.grown_on <= ",
            $day,
            " AND ",
            others_say!($others),
            " OR 'ready' = ANY({}) AND NOT r.email_open AND r.grown_on <= ",
            $day,
            " AND NOT ",
            others_say!($others),
            ")"
        )
    };
}

/// Every right that nobody has confirmed and that is not over, with the day.
macro_rules! open {
    ($sample:literal) => {
        concat!("people.open_right r ", $sample, " JOIN (SELECT platform.today(NULL) AS day OFFSET 0) d ON r.ends_on IS NULL OR r.ends_on >= d.day")
    };
}
pub(crate) use open;

/// Whether these clubs look after both. Most families are at one club, and then that says it. The last part is the exact one,
/// and only those are asked it who could be known here at all.
macro_rules! both {
    ($clubs:literal) => {
        concat!(
            "(r.one_club = ANY(",
            $clubs,
            ") OR r.one_club IS NULL AND r.all_placed AND r.clubs <@ ",
            $clubs,
            " OR (r.one_club IS NULL AND r.clubs && ",
            $clubs,
            " OR r.plan_ids && ARRAY(SELECT plan_id FROM catalog.plan_reach WHERE cardinality(clubs) = 0 OR clubs && ",
            $clubs,
            ")) AND (SELECT count(*) FROM (SELECT r.holder_id UNION ALL SELECT r.person_id) x (who) JOIN people.listed r ON r.id = x.who AND ",
            looked_after_by!($clubs),
            ") = 2)"
        )
    };
}

const RIGHTS: List = List {
    name: "rights-to-confirm",
    from: open!("{sample}"),
    mine: both!("{}"),
    at: both!("{}"),
    many: None,
    search: "r.words LIKE {}",
    short: "r.last_name LIKE {} OR r.first_name LIKE {} OR r.person_last LIKE {} OR r.person_first LIKE {}",
    fields: &[
        Field::new("holder", Holds::Text).sort(&["r.last_name", "r.first_name"]),
        Field::new("person", Holds::Text).sort(&["r.person_last", "r.person_first"]),
        Field::new("club", Holds::Text).join("LEFT JOIN platform.club home ON home.id = r.home_club_id").sort(&[
            "coalesce(lower(home.name), '')",
            "r.last_name",
            "r.first_name",
        ]),
        Field::new("club_id", Holds::Id).is("r.home_club_id = ANY({})"),
        Field::new("import_id", Holds::Id).is("r.import_id = ANY({})"),
        Field::new("right", Holds::OneOf(&["view", "book_for", "pay_for", "sign_for", "pick_up"])).is("r.rights && {}"),
        Field::new("why", Holds::OneOf(&["ready", "email", "child", "club"])).is(is_why!("{today}", "ARRAY(SELECT jsonb_array_elements_text({found})::uuid)")),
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
        "SELECT r.id, r.holder_id, f.first_name || ' ' || f.last_name AS holder, r.person_id, o.first_name || ' ' || o.last_name AS person, r.rights, r.ends_on, home.name AS club, ",
        why!("$2::uuid[]"),
        " AS why FROM ",
        open!(""),
        " JOIN people.person f ON f.id = r.holder_id JOIN people.person o ON o.id = r.person_id LEFT JOIN platform.club home ON home.id = r.home_club_id
          WHERE r.id = ANY($1) ORDER BY array_position($1, r.id)"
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
    /// Whether they are being confirmed right now.
    pub running: bool,
}

/// Imports that brought rights over somebody which nobody at the club has confirmed, newest first, up to 50. Harbor knows only the last import of each right.
#[utoipa::path(get, path = "/v1/rights-to-confirm", operation_id = "listImportsWithRights", tag = "People", responses((status = 200, body = [ImportWithRights])))]
pub async fn imports(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ImportWithRights>>> {
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    let mut db = app.pool.acquire().await?;
    let others = others(&mut db, &mine).await?;
    // `OFFSET 0` has the reason worked out once for each, not once for each number. Two questions, because nothing is found by clubs for somebody who looks after all of them.
    let start = concat!(
        "SELECT b.id, b.name, b.started_by ->> 'name' AS by, b.finished_at, x.ready, x.left_out, EXISTS (SELECT 1 FROM people.right_run WHERE import_id = b.id AND state = 'running') AS running
         FROM platform.import_batch b JOIN (
           SELECT import_id, count(*) FILTER (WHERE why = 'ready') AS ready, count(*) FILTER (WHERE why <> 'ready') AS left_out FROM (SELECT r.import_id, ",
        why!("$2::uuid[]"),
        " AS why FROM ",
        open!(""),
        " WHERE r.import_id IS NOT NULL AND "
    );
    let which = if mine.is_some() { both!("$1::uuid[]") } else { "$1::uuid[] IS NULL" };
    let sql = format!("{start}{which} OFFSET 0) w GROUP BY import_id) x ON x.import_id = b.id ORDER BY b.created_at DESC, b.id LIMIT 50");
    Ok(Json(sqlx::query_as(fixed(sql)).bind(mine).bind(others).fetch_all(&mut *db).await?))
}

/// Confirming the rights of one import together.
#[derive(Serialize, FromRow, ToSchema)]
pub struct RightsRun {
    /// `running`, `done`, or `stopped` when whoever started it may not confirm rights any more.
    pub state: String,
    /// How many were to be confirmed.
    pub asked: i64,
    /// How many are confirmed so far.
    pub confirmed: i64,
    /// How many are left. After the end these are the ones that changed since they were counted.
    pub left: i64,
    #[schema(example = "Grace Lin")]
    pub by: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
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
    /// How many of this import were confirmed together already.
    pub confirmed: i64,
    /// Left out: nobody has decided whose an email of the holder is.
    pub email_undecided: i64,
    /// Left out: a club that you do not look after knows the holder or somebody they act for.
    pub other_clubs: i64,
    /// Left out: the holder is under 18 and would sign or pay for somebody.
    pub too_young: i64,
    /// Whether rights of this import are being confirmed right now, by you or somebody else.
    pub running: bool,
    /// The last time they were confirmed together, which may still go on. Null when that also reached clubs you do not look after.
    #[schema(value_type = Option<RightsRun>)]
    pub run: Option<RightsRun>,
}

struct Counted {
    as_of: DateTime<Utc>,
    ready: i64,
    email: i64,
    club: i64,
    child: i64,
}

async fn count(db: &mut PgConnection, import: Uuid, mine: &Option<Vec<Uuid>>, others: &[Uuid]) -> Result<Counted> {
    let start = concat!(
        "SELECT now(), count(*) FILTER (WHERE why = 'ready'), count(*) FILTER (WHERE why = 'email'), count(*) FILTER (WHERE why = 'club'), count(*) FILTER (WHERE why = 'child') FROM (SELECT ",
        why!("$3::uuid[]"),
        " AS why FROM ",
        open!(""),
        " WHERE r.import_id = $1 AND "
    );
    let which = if mine.is_some() { both!("$2::uuid[]") } else { "$2::uuid[] IS NULL" };
    let (as_of, ready, email, club, child) =
        sqlx::query_as(fixed(format!("{start}{which} OFFSET 0) x"))).bind(import).bind(mine).bind(others).fetch_one(db).await?;
    Ok(Counted { as_of, ready, email, club, child })
}

const RUN: &str = "SELECT state, asked, confirmed, asked - confirmed AS left, asked_by ->> 'name' AS by, started_at, finished_at FROM people.right_run";

/// How many rights over somebody one import brought that can be confirmed together, how many are confirmed, how many are left out and why, and how far confirming them came.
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
    let n = count(&mut tx, id, &mine, &others).await?;
    // Somebody sees what was confirmed at the clubs they look after.
    let ours = "import_id = $1 AND ($2::uuid[] IS NULL OR clubs <@ $2)";
    let confirmed: i64 = sqlx::query_scalar(fixed(format!("SELECT coalesce(sum(confirmed), 0)::bigint FROM people.right_run WHERE {ours}")))
        .bind(id)
        .bind(&mine)
        .fetch_one(&mut *tx)
        .await?;
    let run: Option<RightsRun> =
        sqlx::query_as(fixed(format!("{RUN} WHERE {ours} ORDER BY started_at DESC, id DESC LIMIT 1"))).bind(id).bind(&mine).fetch_optional(&mut *tx).await?;
    let running: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM people.right_run WHERE import_id = $1 AND state = 'running')").bind(id).fetch_one(&mut *tx).await?;
    if n.ready + n.email + n.club + n.child == 0 && run.is_none() {
        return Err(missing());
    }
    Ok(Json(ImportedRights {
        name,
        ready: n.ready,
        as_of: n.as_of,
        confirmed,
        email_undecided: n.email,
        other_clubs: n.club,
        too_young: n.child,
        running,
        run,
    }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ConfirmImported {
    /// As `readImportedRights` gave it.
    pub ready: i64,
    pub as_of: DateTime<Utc>,
    /// How you know. It stays in the history of each of them, with your name and the time.
    #[schema(example = "Compared with the signed forms", max_length = 200)]
    pub how: String,
}

/// Confirm the rights of one import that you looked at. Harbor goes on with it by itself, and `readImportedRights` says how far
/// it is. As each one is confirmed, its holder acts for that person. Somebody who signed in within the last ten minutes does
/// this. Nothing begins when others would be confirmed than those you counted, and one that changes on the way is left out.
#[utoipa::path(post, path = "/v1/rights-to-confirm/{id}", operation_id = "confirmImportedRights", tag = "People", params(("id" = Uuid, Path)), request_body = ConfirmImported,
    responses((status = 202, body = RightsRun), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn confirm(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<ConfirmImported>) -> Result<Answer> {
    let mine = in_both(caller.clubs("people.write")?, caller.clubs("people.read")?);
    caller.proved_person()?;
    let Json(body) = body?;
    let how = explained(&body.how)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, &format!("POST /v1/rights-to-confirm/{id}")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    // Two who press at the same moment come one after the other.
    sqlx::query("SELECT 1 FROM platform.import_batch WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    if sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM people.right_run WHERE import_id = $1 AND state = 'running')").bind(id).fetch_one(&mut **tx).await? {
        return Err(Error::conflict("Rights of this import are being confirmed right now. Wait until that is done."));
    }
    let others = others(tx, &mine).await?;
    let n = count(tx, id, &mine, &others).await?;
    let changed = concat!(
        "SELECT EXISTS (SELECT 1 FROM ",
        open!(""),
        " WHERE r.import_id = $1 AND r.changed_at > $2 AND ($3::uuid[] IS NULL OR ",
        both!("$3::uuid[]"),
        "))"
    );
    let changed: bool = sqlx::query_scalar(changed).bind(id).bind(body.as_of).bind(&mine).fetch_one(&mut **tx).await?;
    if n.ready == 0 || n.ready != body.ready || changed {
        return Err(Error::conflict("Something changed since these were counted. Look at them again."));
    }
    let run = Uuid::now_v7();
    sqlx::query("INSERT INTO people.right_run (id, import_id, asked_by, how, clubs, as_of, asked, left_out) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(run)
        .bind(id)
        .bind(caller.actor())
        .bind(how)
        .bind(&mine)
        .bind(body.as_of)
        .bind(n.ready)
        .bind(n.email + n.club + n.child)
        .execute(&mut **tx)
        .await?;
    let shown: RightsRun = sqlx::query_as(fixed(format!("{RUN} WHERE id = $1"))).bind(run).fetch_one(&mut **tx).await?;
    let answer = change.finish(&app, Answer::unversioned(StatusCode::ACCEPTED, &shown)?).await?;
    app.start(Job::ConfirmRights(run)).await?;
    Ok(answer)
}

/// How many are confirmed in one save.
const AT_ONCE: i64 = 500;

/// Goes on confirming. Returns whether nothing is left to do. Each part is a save of its own that remembers where it was, so
/// this can stop anywhere, and two at once do nothing twice.
pub async fn run(app: &App, id: Uuid, deadline: Option<Instant>) -> Result<bool> {
    loop {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
        let mut tx = app.pool.begin().await?;
        let now: Option<Run> =
            sqlx::query_as("SELECT import_id, asked_by, how, clubs, as_of, asked, left_out, confirmed, after FROM people.right_run WHERE id = $1 AND state = 'running' FOR UPDATE SKIP LOCKED")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        // It is done, or somebody else is at it.
        let Some(now) = now else { return Ok(true) };
        // Whoever asked for it still has to be somebody who may.
        let may: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS (SELECT 1 FROM unnest(coalesce($2::uuid[], ARRAY[NULL]::uuid[])) c, unnest(ARRAY['people.write', 'people.read']) needed
               WHERE $1 NOT IN (SELECT platform.staff_who_may(needed, c)))",
        )
        .bind(now.asked_by["id"].as_str().and_then(|i| i.parse::<Uuid>().ok()))
        .bind(&now.clubs)
        .fetch_one(&mut *tx)
        .await?;
        let next = if may { part(&mut tx, &now).await? } else { None };
        match next {
            Some((after, confirmed)) => {
                sqlx::query("UPDATE people.right_run SET confirmed = confirmed + $2, after = $3, worked_at = now() WHERE id = $1")
                    .bind(id)
                    .bind(confirmed)
                    .bind(after)
                    .execute(&mut *tx)
                    .await?;
            }
            None => {
                sqlx::query(
                    "UPDATE people.right_run SET state = CASE WHEN $2 THEN 'done' ELSE 'stopped' END, worked_at = now(), finished_at = now() WHERE id = $1",
                )
                .bind(id)
                .bind(may)
                .execute(&mut *tx)
                .await?;
                let name: String = sqlx::query_scalar("SELECT name FROM platform.import_batch WHERE id = $1").bind(now.import_id).fetch_one(&mut *tx).await?;
                let left_out = now.left_out + now.asked - now.confirmed;
                let told = json!({ "import": name, "confirmed": now.confirmed, "left_out": left_out, "stopped": !may, "reason": now.how });
                change::audit(&mut tx, &now.asked_by, "import.rights_confirmed", ("import", now.import_id), None, None, Some(told)).await?;
            }
        }
        tx.commit().await?;
        if next.is_none() {
            return Ok(true);
        }
    }
}

#[derive(FromRow)]
struct Run {
    import_id: Uuid,
    asked_by: Value,
    how: String,
    clubs: Option<Vec<Uuid>>,
    as_of: DateTime<Utc>,
    asked: i64,
    left_out: i64,
    confirmed: i64,
    after: Option<Uuid>,
}

/// Confirms the next of them. Says which was the last it looked at, and how many are confirmed.
async fn part(tx: &mut PgConnection, now: &Run) -> Result<Option<(Uuid, i64)>> {
    let others = others(tx, &now.clubs).await?;
    let some: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, holder_id FROM people.open_right WHERE import_id = $1 AND ($2::uuid IS NULL OR id > $2) ORDER BY id LIMIT $3")
            .bind(now.import_id)
            .bind(now.after)
            .bind(AT_ONCE)
            .fetch_all(&mut *tx)
            .await?;
    let Some(last) = some.last().map(|r| r.0) else { return Ok(None) };
    // Whoever changes one of them or brings an email meanwhile is waited for, and what they changed is left out.
    people::lock(tx, &some.iter().map(|r| r.1).collect::<Vec<_>>()).await?;
    let ids: Vec<Uuid> = some.iter().map(|r| r.0).collect();
    sqlx::query("SELECT 1 FROM people.relationship WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(&ids).execute(&mut *tx).await?;
    // The lists can be a moment behind, and this gives rights. So it goes by what they are made of.
    let sure: Vec<Uuid> = sqlx::query_scalar(
        "SELECT r.id FROM people.to_open_right r WHERE r.id = ANY($1) AND r.import_id = $2 AND r.changed_at <= $3 AND (r.ends_on IS NULL OR r.ends_on >= platform.today(NULL))
           AND NOT r.email_open AND r.grown_on <= platform.today(NULL) AND NOT EXISTS (SELECT 1 FROM people.email_decision WHERE person_id = r.holder_id AND decided_at > $3)
           AND people.at_clubs(r.holder_id, $4) AND people.at_clubs(r.person_id, $4)
           AND (cardinality($5::uuid[]) = 0 OR NOT EXISTS (SELECT 1 FROM unnest(people.acts_for(r.holder_id) || r.holder_id) who WHERE people.at_clubs(who, $5))) ORDER BY r.id",
    )
    .bind(&ids)
    .bind(now.import_id)
    .bind(now.as_of)
    .bind(&now.clubs)
    .bind(&others)
    .fetch_all(&mut *tx)
    .await?;
    let confirmed = family::confirm_ties(tx, &now.asked_by, &sure, &json!({ "reason": now.how, "with_id": now.import_id })).await?;
    Ok(Some((last, confirmed as i64)))
}

/// Takes up again what nobody has worked on for a while, because a server went away in the middle.
pub async fn carry_on(app: &App) -> Result<()> {
    let left: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM people.right_run WHERE state = 'running' AND worked_at < now() - interval '5 minutes'").fetch_all(&app.pool).await?;
    for id in left {
        app.start(Job::ConfirmRights(id)).await?;
    }
    Ok(())
}
