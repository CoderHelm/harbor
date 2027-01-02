//! Who is at the desk of a club now: those who could not come in and wait for somebody, those who came in, and
//! what people took along and have to give back.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{Club, at_desk, facts, rule};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::check_in_screens::{self, NoPhoto};
use crate::connected::door;
use crate::desk::{Guest, Loan, day_start, guests_of, photo_first, without_photo};
use crate::error::{Error, Problem, Result, Sent};
use crate::machines::{self, NotWorking};
use crate::people;

/// Whoever was refused longer ago than this has left.
const WAITS_HOURS: i32 = 2;
/// A desk that says nothing for this long no longer has its person.
const TAKEN_MINUTES: i64 = 5;

/// Somebody who was not let in and has not come in since.
#[derive(Serialize, Deserialize, FromRow, Clone, ToSchema)]
pub struct InLine {
    pub person_id: Uuid,
    pub name: String,
    /// Tells two of the same name apart.
    pub born_in: Option<i32>,
    pub photo: Option<i32>,
    /// Why, as in `EntryDecision`, as it stands now. It is `ok` once nothing is in the way any more.
    pub reason: String,
    pub words: String,
    /// When they were first refused on this visit.
    pub since: DateTime<Utc>,
    /// Who at the desk is seeing to them now.
    pub taken_by: Option<String>,
    /// It is the desk that asks.
    pub mine: bool,
    /// The last time they were refused.
    #[serde(skip)]
    #[schema(ignore)]
    entry_id: Uuid,
}

/// Somebody who came in today, once however often they came.
#[derive(Serialize, FromRow, ToSchema)]
pub struct CameIn {
    /// The last time they came in.
    pub entry_id: Uuid,
    /// The front desk asks them for a photo: there is none, and they did not say that they do not want one.
    pub photo_needed: bool,
    pub happened_at: DateTime<Utc>,
    /// How often they came in today.
    pub times: i64,
    pub person_id: Option<Uuid>,
    pub name: Option<String>,
    pub photo: Option<i32>,
    /// `code`, `card`, `no_card` or `guest`.
    pub how: String,
    pub note: Option<String>,
    /// The class they are booked into, nearest to when they came.
    pub class: Option<String>,
    /// Its start as the clock of the club shows it, such as `2030-01-31T18:00`.
    pub class_starts_local: Option<String>,
    /// It can still be undone.
    pub fresh: bool,
}

/// Somebody a screen sent to the desk who is no member that Harbor knows.
#[derive(Serialize, ToSchema)]
pub struct SentHere {
    pub entry_id: Uuid,
    pub happened_at: DateTime<Utc>,
    /// `guest`, or why the card is nobody's here, as in `EntryDecision`.
    pub reason: String,
    pub guest: Option<Guest>,
}

#[derive(Serialize, ToSchema)]
pub struct Floor {
    /// The one who waits longest first.
    pub waiting: Vec<InLine>,
    /// Guests who scanned at a screen, for two hours or until they are checked in, and cards that were not recognized there, for ten minutes.
    pub sent: Vec<SentHere>,
    /// The last forty people, newest first.
    pub came_in: Vec<CameIn>,
    /// Different people checked in today.
    pub in_today: i64,
    /// How many letters and digits a card of this club has, when the club said so. A scanner that pauses is waited for.
    pub card_lengths: Vec<i32>,
    /// How many machines of this club are paired and in use.
    pub machines: i64,
    /// What of them does not work now, machines that are quiet first.
    pub not_working: Vec<NotWorking>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AtDesk {
    pub club_id: Uuid,
    /// The number of this window, as in `TakeWaiting`.
    pub desk_id: Option<Uuid>,
}

/// The desk that asks, and who stands there. One person can have two desks open at once.
fn holder(caller: &Caller, desk: Option<Uuid>) -> (Uuid, &str) {
    let (own, name) = match caller {
        Caller::Staff { session, name, .. } => (*session, name),
        Caller::Key { id, name, .. } => (*id, name),
    };
    (desk.unwrap_or(own), name)
}

/// Those at the desk of one club, in the order they are served.
async fn waiting(db: &mut PgConnection, club: Uuid, holder: Uuid) -> Result<Vec<InLine>> {
    Ok(sqlx::query_as(
        "WITH seen AS (
           SELECT e.id, e.person_id, e.happened_at, e.reason, e.words, e.let_in OR e.reason = 'turned_away' AS over FROM access.entry e
           WHERE e.club_id = $1 AND e.person_id IS NOT NULL AND e.happened_at > now() - make_interval(hours => $3)
             AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)),
         last AS (SELECT DISTINCT ON (person_id) * FROM seen ORDER BY person_id, happened_at DESC, id DESC)
         SELECT l.id AS entry_id, l.person_id, p.first_name || ' ' || p.last_name AS name, extract(year FROM p.birth_date)::int AS born_in, ph.version AS photo, l.reason, l.words,
           (SELECT min(s.happened_at) FROM seen s WHERE s.person_id = l.person_id AND NOT s.over
              AND NOT EXISTS (SELECT 1 FROM seen o WHERE o.person_id = l.person_id AND o.over AND o.happened_at > s.happened_at)) AS since,
           t.name AS taken_by, coalesce(t.holder = $2, false) AS mine
         FROM last l JOIN people.person p ON p.id = l.person_id LEFT JOIN people.person_photo ph ON ph.person_id = l.person_id
         LEFT JOIN LATERAL (SELECT k.holder, k.name FROM access.entry_taken k JOIN seen s ON s.id = k.entry_id
           WHERE s.person_id = l.person_id AND k.until > now() ORDER BY k.until DESC LIMIT 1) t ON true
         WHERE NOT l.over ORDER BY since, l.person_id",
    )
    .bind(club)
    .bind(holder)
    .bind(WAITS_HOURS)
    .fetch_all(db)
    .await?)
}

/// Guests and unknown cards that a screen sent to the desk.
async fn sent(db: &mut PgConnection, club: Uuid) -> Result<Vec<SentHere>> {
    let rows: Vec<(Uuid, DateTime<Utc>, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT * FROM (
           SELECT DISTINCT ON (coalesce(e.guest_pass_id, e.id)) e.id, e.happened_at, e.reason, e.guest_pass_id FROM access.entry e
           WHERE e.club_id = $1 AND e.happened_at > now() - make_interval(hours => $2) AND e.person_id IS NULL AND NOT e.let_in AND e.actor ? 'screen'
             AND e.reason NOT IN ('not_read', 'code_old') AND (e.guest_pass_id IS NOT NULL OR e.happened_at > now() - interval '10 minutes')
             AND NOT EXISTS (SELECT 1 FROM access.entry o WHERE o.guest_pass_id = e.guest_pass_id AND o.club_id = $1 AND o.happened_at > e.happened_at
               AND (o.let_in OR o.reason = 'turned_away') AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = o.id))
           ORDER BY coalesce(e.guest_pass_id, e.id), e.happened_at DESC) x ORDER BY happened_at DESC LIMIT 20",
    )
    .bind(club)
    .bind(WAITS_HOURS)
    .fetch_all(&mut *db)
    .await?;
    let mut guests = guests_of(db, &rows.iter().filter_map(|r| r.3).collect::<Vec<_>>()).await?;
    Ok(rows
        .into_iter()
        .map(|(entry_id, happened_at, reason, pass)| {
            let guest = guests.iter().position(|g| Some(g.id) == pass).map(|n| guests.swap_remove(n));
            SentHere { entry_id, happened_at, reason, guest }
        })
        .collect())
}

/// Who waits at the desk of a club, and who came in.
#[utoipa::path(get, path = "/v1/desk/floor", operation_id = "readFloor", tag = "Front desk", params(AtDesk), responses((status = 200, body = Floor)))]
pub async fn floor(State(app): State<App>, caller: Caller, Query(q): Query<AtDesk>) -> Result<Json<Floor>> {
    caller.need_at("desk.use", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = Club::read(&mut db, q.club_id).await?;
    let start = day_start(&club, club.today());
    let mut waiting = waiting(&mut db, club.id, holder(&caller, q.desk_id).0).await?;
    // Whoever has paid or signed since they were refused is not shown with the old reason.
    let (now, ids) = (Utc::now(), waiting.iter().map(|w| w.person_id).collect::<Vec<_>>());
    let (facts, faceless) = (facts(&mut db, &club, &ids, now).await?, without_photo(&mut db, &club, &ids, now).await?);
    let elsewhere = door::decides_there(&mut db, club.id).await?;
    for w in waiting.iter_mut().filter(|w| w.reason != "card_ended") {
        // What the other system said stays said until it is asked again. A photo that was missing after its yes is Harbor's to see.
        if elsewhere && (door::is_theirs(&w.reason) || (w.reason == "photo" && faceless.contains(&w.person_id))) {
            continue;
        }
        if let Some(f) = facts.get(&w.person_id) {
            let d = photo_first(harbor_core::access::decide(f, club.clock(now)), !elsewhere && faceless.contains(&w.person_id));
            (w.reason, w.words) = (d.reason, d.words);
        }
    }
    let reminds = check_in_screens::of(&mut db, club.id).await?.no_photo != NoPhoto::Off;
    let mut came_in: Vec<CameIn> = sqlx::query_as(
        "WITH today AS (SELECT e.*, coalesce(e.person_id, e.guest_pass_id) AS who FROM access.entry e WHERE e.club_id = $1 AND e.let_in AND e.happened_at >= $2
           AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)),
         last AS (SELECT DISTINCT ON (who) *, count(*) OVER (PARTITION BY who) AS times FROM today ORDER BY who, happened_at DESC, id DESC),
         page AS (SELECT * FROM last ORDER BY happened_at DESC, id DESC LIMIT 40)
         SELECT e.id AS entry_id, e.happened_at, e.times, e.person_id, coalesce(p.first_name || ' ' || p.last_name, g.name) AS name, ph.version AS photo, e.how, e.note,
           e.person_id IS NOT NULL AND ph.person_id IS NULL AND NOT EXISTS (SELECT 1 FROM people.no_photo n WHERE n.person_id = e.person_id) AS photo_needed,
           b.class, b.class_starts_local, e.machine_id IS NULL AND e.happened_at > now() - interval '9 minutes' AS fresh
         FROM page e LEFT JOIN people.person p ON p.id = e.person_id LEFT JOIN access.guest_pass g ON g.id = e.guest_pass_id
         LEFT JOIN people.person_photo ph ON ph.person_id = e.person_id
         LEFT JOIN LATERAL (SELECT coalesce(s.title, o.name, a.name) AS class, to_char(platform.local(s.starts_at, c.zone_moments, c.zone_offsets), 'YYYY-MM-DD\"T\"HH24:MI') AS class_starts_local
           FROM bookings.booking k JOIN bookings.session s ON s.id = k.session_id JOIN platform.club c ON c.id = s.club_id JOIN bookings.activity a ON a.id = s.activity_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
           WHERE k.person_id = e.person_id AND s.club_id = $1 AND s.state = 'published' AND k.state IN ('booked', 'attended')
             AND s.starts_at BETWEEN e.happened_at - interval '30 minutes' AND e.happened_at + interval '3 hours' ORDER BY s.starts_at LIMIT 1) b ON true
         ORDER BY e.happened_at DESC, e.id DESC",
    )
    .bind(club.id)
    .bind(start)
    .fetch_all(&mut *db)
    .await?;
    came_in.iter_mut().for_each(|c| c.photo_needed &= reminds);
    let in_today = sqlx::query_scalar(
        "SELECT count(DISTINCT coalesce(person_id, guest_pass_id)) FROM access.entry e WHERE club_id = $1 AND let_in AND happened_at >= $2
           AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)",
    )
    .bind(club.id)
    .bind(start)
    .fetch_one(&mut *db)
    .await?;
    let card_lengths = rule(&mut db, club.id).await?.card_lengths;
    let (machines, not_working) = machines::not_working(&mut db, club.id).await?;
    let sent = sent(&mut db, club.id).await?;
    Ok(Json(Floor { waiting, sent, came_in, in_today, card_lengths, machines, not_working }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct TakeWaiting {
    pub club_id: Uuid,
    /// This person. Without one it is the next in line that nobody has.
    pub person_id: Option<Uuid>,
    /// The one this desk is done with. The next in line is then the one after them.
    pub leaving: Option<Uuid>,
    /// Take them although another desk has them.
    #[serde(default)]
    pub over: bool,
    /// A number that one window of a desk made up for itself, so that the same person can stand at two desks. Without it the session or the key is the desk.
    pub desk_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct TakenWaiting {
    /// Empty when nobody waits that no other desk has.
    pub person: Option<InLine>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct LeaveWaiting {
    pub club_id: Uuid,
    pub person_id: Uuid,
    /// The number of this window, as in `TakeWaiting`.
    pub desk_id: Option<Uuid>,
}

/// The desks of a club take turns, so nobody is given to two of them.
async fn one_desk(tx: &mut PgConnection, club: Uuid) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("waiting {club}"))).execute(tx).await?;
    Ok(())
}

async fn give_up(tx: &mut PgConnection, club: Uuid, person: Uuid, holder: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE access.entry_taken t SET until = now() FROM access.entry e WHERE e.id = t.entry_id AND e.club_id = $1 AND e.person_id = $2 AND t.holder = $3 AND t.until > now()",
    )
    .bind(club)
    .bind(person)
    .bind(holder)
    .execute(tx)
    .await?;
    Ok(())
}

/// See to somebody who waits at the desk, or to the next in line. Other desks see who has them, for five minutes or until they are left.
#[utoipa::path(post, path = "/v1/desk/waiting/take", operation_id = "takeWaiting", tag = "Front desk", request_body = TakeWaiting,
    responses((status = 200, body = TakenWaiting), (status = 409, body = Problem)))]
pub async fn take(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<TakeWaiting>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/waiting/take");
    let tx = &mut change.tx;
    let club = Club::read(tx, body.club_id).await?;
    let (me, name) = holder(&caller, body.desk_id);
    one_desk(tx, club.id).await?;
    let line = waiting(tx, club.id, me).await?;
    let free = |w: &&InLine| w.mine || w.taken_by.is_none();
    let chosen = match body.person_id {
        Some(person) => {
            let person = people::now(&mut *tx, person).await?;
            let found = line.iter().find(|w| w.person_id == person);
            if let Some(w) = found.filter(|w| !free(w) && !body.over) {
                return Err(Error::conflict(format!("{} is already being helped by {}.", w.name, w.taken_by.as_deref().unwrap_or("another desk"))));
            }
            found
        }
        None => {
            let after = body.leaving.and_then(|l| line.iter().position(|w| w.person_id == l)).map_or(0, |at| at + 1);
            line[after..].iter().chain(&line[..after]).filter(free).find(|w| Some(w.person_id) != body.leaving)
        }
    };
    if let Some(left) = body.leaving {
        give_up(tx, club.id, left, me).await?;
    }
    let person = match chosen {
        None => None,
        Some(w) => {
            sqlx::query(
                "INSERT INTO access.entry_taken (entry_id, holder, name, until) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (entry_id) DO UPDATE SET holder = excluded.holder, name = excluded.name, until = excluded.until",
            )
            .bind(w.entry_id)
            .bind(me)
            .bind(name)
            .bind(Utc::now() + Duration::minutes(TAKEN_MINUTES))
            .execute(&mut **tx)
            .await?;
            Some(InLine { taken_by: Some(name.to_string()), mine: true, ..w.clone() })
        }
    };
    change.finish(&app, Answer::unversioned(StatusCode::OK, &TakenWaiting { person })?).await
}

/// Leave somebody who waits, so that another desk can see to them.
#[utoipa::path(post, path = "/v1/desk/waiting/leave", operation_id = "leaveWaiting", tag = "Front desk", request_body = LeaveWaiting, responses((status = 204)))]
pub async fn leave(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<LeaveWaiting>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/waiting/leave");
    let tx = &mut change.tx;
    one_desk(tx, body.club_id).await?;
    give_up(tx, body.club_id, body.person_id, holder(&caller, body.desk_id).0).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewLoan {
    pub club_id: Uuid,
    pub person_id: Uuid,
    /// What they take along, such as `Towel` or `Lock 14`.
    pub item: String,
}

/// Write down what somebody takes along and has to give back.
#[utoipa::path(post, path = "/v1/desk/loans", operation_id = "lendItem", tag = "Front desk", request_body = NewLoan,
    responses((status = 201, body = Loan), (status = 422, body = Problem)))]
pub async fn lend(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewLoan>) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    let Json(body) = body?;
    caller.need_at("desk.use", body.club_id)?;
    let item = body.item.trim();
    if item.is_empty() || item.chars().count() > 80 {
        return Err(Error::invalid("item", "Enter what they are borrowing, in up to 80 characters."));
    }
    let mut change = begin_change!(app, caller, headers, body, "POST /v1/desk/loans");
    let tx = &mut change.tx;
    let club = Club::read(tx, body.club_id).await?;
    let person = at_desk(tx, &caller, body.person_id).await.map_err(people::no_such("person_id"))?;
    let actor = caller.actor();
    let loan: Loan = sqlx::query_as("INSERT INTO desk.loan (id, club_id, person_id, item, lent_by) VALUES ($1, $2, $3, $4, $5) RETURNING id, item, lent_at")
        .bind(Uuid::now_v7())
        .bind(club.id)
        .bind(person)
        .bind(item)
        .bind(&actor)
        .fetch_one(&mut **tx)
        .await?;
    audit(tx, &actor, "loan.given", ("loan", loan.id), Some(person), None, Some(json!({ "item": item, "club_id": club.id }))).await?;
    event(tx, &actor, "loan.given", ("loan", loan.id), 1, json!({ "club_id": club.id, "person_id": person })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &loan)?).await
}

/// Take back what somebody had along.
#[utoipa::path(post, path = "/v1/desk/loans/{id}/return", operation_id = "takeLoanBack", tag = "Front desk", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn take_loan_back(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["desk.use"])?;
    let mut change = begin_change!(app, caller, headers, json!({}), &format!("POST /v1/desk/loans/{id}/return"));
    let tx = &mut change.tx;
    let loan: Option<(Uuid, Uuid, String, bool)> =
        sqlx::query_as("SELECT club_id, person_id, item, returned_at IS NOT NULL FROM desk.loan WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let (club, person, item, back) = loan.ok_or_else(|| Error::not_found("loan"))?;
    caller.need_of("desk.use", club, "loan")?;
    if back {
        return Err(Error::conflict(format!("{item} was already returned.")));
    }
    let actor = caller.actor();
    sqlx::query("UPDATE desk.loan SET returned_at = now(), returned_by = $2 WHERE id = $1").bind(id).bind(&actor).execute(&mut **tx).await?;
    audit(tx, &actor, "loan.returned", ("loan", id), Some(person), None, Some(json!({ "item": item, "club_id": club }))).await?;
    event(tx, &actor, "loan.returned", ("loan", id), 2, json!({ "club_id": club, "person_id": person })).await?;
    change.finish(&app, Answer::unversioned(StatusCode::NO_CONTENT, &Value::Null)?).await
}
