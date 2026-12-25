//! Finding instructors among thousands: a page of the list, and the picker that knows who is qualified and free.

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as Stored;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{Site, day, site, time, within};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};
use crate::lists::{self, Ask, Choice, ChoiceList, Field, Holds, List, ListMarks, ListPlace, Seek};
use crate::staff_find::ClubName;

const COMING: &str = "(SELECT count(*) FROM bookings.instructor_use u JOIN bookings.session_staff st ON st.id = u.source_id
  WHERE u.instructor_id = r.id AND u.live AND u.during && tstzrange(now(), now() + interval '7 days'))";
const AT: &str = "EXISTS (SELECT 1 FROM bookings.instructor_club WHERE instructor_id = r.id AND live AND club_id = ANY({}))";
const RUNS_OUT: &str = "(SELECT min(expires_on) FROM bookings.instructor_qualification WHERE instructor_id = r.id AND ended_at IS NULL)";

pub(crate) static INSTRUCTORS: List = List {
    name: "instructors",
    from: "bookings.instructor r",
    mine: AT,
    at: AT,
    many: None,
    search: "lower(r.name) LIKE {}",
    short: "",
    fields: &[
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new("status", Holds::OneOf(&["active", "left"])).is("r.state = ANY({})"),
        Field::new("club_id", Holds::Id).is(AT),
        Field::new("region_id", Holds::Region).is("EXISTS (SELECT 1 FROM bookings.instructor_club WHERE instructor_id = r.id AND live AND club_id = ANY({}))"),
        Field::new("qualification_id", Holds::Id).is("EXISTS (SELECT 1 FROM bookings.instructor_qualification WHERE instructor_id = r.id
          AND ended_at IS NULL AND (expires_on IS NULL OR expires_on >= {today}) AND qualification_id = ANY({}))"),
        Field::new("activity_id", Holds::Id).is("EXISTS (SELECT 1 FROM bookings.activity a WHERE a.id = ANY({}) AND (a.qualification_id IS NULL
          OR EXISTS (SELECT 1 FROM bookings.instructor_qualification q WHERE q.instructor_id = r.id AND q.qualification_id = a.qualification_id
            AND q.level >= a.qualification_level AND q.ended_at IS NULL AND (q.expires_on IS NULL OR q.expires_on >= {today}))))"),
        Field::new("runs_out", Holds::Day)
            .is(RUNS_OUT)
            .empty("NOT EXISTS (SELECT 1 FROM bookings.instructor_qualification WHERE instructor_id = r.id AND ended_at IS NULL AND expires_on IS NOT NULL)")
            .sort(&["coalesce((SELECT min(expires_on) FROM bookings.instructor_qualification WHERE instructor_id = r.id AND ended_at IS NULL), 'infinity')"]),
        Field::new("next_week", Holds::Number).is(COMING).sort(&[COMING]),
        Field::new("signs_in", Holds::Yes).is("r.staff_user_id IS NOT NULL"),
    ],
    usual: "name",
    sums: &[],
};

#[derive(Serialize, Deserialize, ToSchema)]
pub struct QualificationHeld {
    pub qualification_id: Uuid,
    pub name: String,
    pub level: i32,
    pub expires_on: Option<NaiveDate>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct InstructorRow {
    pub id: Uuid,
    pub name: String,
    /// The number of their staff record.
    pub number: Option<String>,
    pub has_photo: bool,
    pub staff_user_id: Option<Uuid>,
    /// `active` or `left`.
    pub status: String,
    /// The first three clubs they teach at, by name.
    #[schema(value_type = Vec<ClubName>)]
    pub clubs: Stored<Vec<ClubName>>,
    pub club_count: i64,
    #[schema(value_type = Vec<QualificationHeld>)]
    pub qualifications: Stored<Vec<QualificationHeld>>,
    /// Sessions in the next seven days.
    pub next_week: i64,
    pub version: i32,
}

#[derive(Serialize, ToSchema)]
pub struct InstructorPage {
    pub rows: Vec<InstructorRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// These rows of the list of instructors, in this order.
pub(crate) async fn rows(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<InstructorRow>> {
    let sql = format!(
        "SELECT r.id, r.name, (SELECT number FROM platform.staff_user WHERE id = r.staff_user_id) AS number, r.photo_key IS NOT NULL AS has_photo, r.staff_user_id,
           r.state AS status, r.version, {COMING} AS next_week,
           coalesce((SELECT jsonb_agg(jsonb_build_object('id', c.id, 'name', c.name) ORDER BY c.name, c.id) FROM (SELECT c.id, c.name FROM bookings.instructor_club ic
             JOIN platform.club c ON c.id = ic.club_id WHERE ic.instructor_id = r.id AND ic.live ORDER BY c.name, c.id LIMIT 3) c), '[]') AS clubs,
           (SELECT count(*) FROM bookings.instructor_club WHERE instructor_id = r.id AND live) AS club_count,
           coalesce((SELECT jsonb_agg(jsonb_build_object('qualification_id', k.id, 'name', k.name, 'level', q.level, 'expires_on', q.expires_on) ORDER BY k.name, q.expires_on)
             FROM bookings.instructor_qualification q JOIN bookings.qualification_kind k ON k.id = q.qualification_id
             WHERE q.instructor_id = r.id AND q.ended_at IS NULL), '[]') AS qualifications
         FROM bookings.instructor r JOIN unnest($1::uuid[]) WITH ORDINALITY o (id, n) ON o.id = r.id ORDER BY o.n"
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(ids).fetch_all(db).await?)
}

/// A page of the list of instructors.
#[utoipa::path(get, path = "/v1/instructors/page", operation_id = "pageInstructors", tag = "Instructors", params(Ask),
    responses((status = 200, body = InstructorPage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<InstructorPage>> {
    let mine = caller.clubs("schedule.read")?;
    let asked = INSTRUCTORS.read(&mut *app.pool.acquire().await?, &ask, mine).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    Ok(Json(InstructorPage { rows: rows(&mut *app.pool.acquire().await?, &ids).await?, place }))
}

/// Places spread over the list of instructors, for moving through it quickly.
#[utoipa::path(get, path = "/v1/instructors/marks", operation_id = "markInstructors", tag = "Instructors", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let mine = caller.clubs("schedule.read")?;
    let asked = INSTRUCTORS.read(&mut *app.pool.acquire().await?, &ask, mine).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CoachSeek {
    /// `club:<id>`. Every club you may see when it is left out.
    pub scope: Option<String>,
    /// Words to look for. The likely ones come when it is left out.
    pub search: Option<String>,
    /// The names of these instead, up to 100 ids with commas between them.
    pub ids: Option<String>,
    /// 20 when it is left out, and 50 at most.
    pub limit: Option<i64>,
    /// What they are to teach. Says who is qualified for it.
    pub activity_id: Option<Uuid>,
    /// Where. Only those who teach at this club are found.
    pub club_id: Option<Uuid>,
    /// When it starts on the club's clock, such as `2030-01-31T18:00`. Says who is free.
    pub starts_local: Option<String>,
    /// How long it is. An hour when it is left out.
    pub minutes: Option<i32>,
    /// A session whose own instructors do not count as busy because of it.
    pub except_session_id: Option<Uuid>,
}

#[derive(FromRow)]
struct Coach {
    id: Uuid,
    name: String,
    number: Option<String>,
    detail: Option<String>,
    gone: bool,
    qualified: bool,
    needs: Option<String>,
    ran_out: Option<NaiveDate>,
    outside: bool,
    /// Until when they are taken.
    until: Option<DateTime<Utc>>,
    what: Option<String>,
    where_id: Option<Uuid>,
    where_name: Option<String>,
}

impl Coach {
    /// The name of a class or a club is only for somebody who may see that club.
    fn taken(&self, at: &Site, on: Option<NaiveDate>, mine: &Option<Vec<Uuid>>) -> Option<String> {
        let until = time::local(at.zone, self.until?);
        let until = if Some(until.date()) == on || self.where_id.is_some() { until.format("%H:%M").to_string() } else { day(until.date()) };
        Some(match (self.where_id, &self.what, &self.where_name) {
            (None, ..) => format!("Away until {until}"),
            (Some(club), Some(what), _) if club == at.id => format!("Teaches {what} until {until}"),
            (Some(club), Some(what), Some(name)) if mine.as_ref().is_none_or(|m| m.contains(&club)) => format!("Teaches {what} at {name} until {until}"),
            _ => format!("Teaches elsewhere until {until}"),
        })
    }

    fn found(self, at: Option<&Site>, on: Option<NaiveDate>, mine: &Option<Vec<Uuid>>) -> Choice {
        let taken = at.and_then(|at| self.taken(at, on, mine));
        let lacks = match (&self.needs, self.ran_out) {
            (Some(what), Some(on)) => format!("{what} ran out on {}", day(on)),
            (Some(what), None) => format!("Does not hold {what}"),
            _ => String::new(),
        };
        let (can, asks_reason) = (taken.is_none(), !self.qualified || self.gone);
        let group = match () {
            () if asks_reason => "not_qualified",
            () if taken.is_some() || self.outside => "busy",
            () => "likely",
        };
        let problem = match () {
            () if taken.is_some() => taken,
            () if self.gone => Some("No longer teaches here".into()),
            () if !self.qualified => Some(lacks),
            () if self.outside => Some("Outside their hours".into()),
            () => None,
        };
        Choice { id: self.id, name: self.name, number: self.number, detail: self.detail, state: None, problem, group: Some(group.into()), can, asks_reason }
    }
}

// $1 ids, $2 the clubs looked at, $3 the activity, $4 the club, $5 to $7 when, on the club's clock from $8 to $9, $10 the session, $11 the words.
const COACHES: &str = "WITH day AS MATERIALIZED (SELECT platform.today($4) AS today),
   need AS (SELECT a.qualification_id, a.qualification_level, k.name FROM bookings.activity a
     JOIN bookings.qualification_kind k ON k.id = a.qualification_id WHERE a.id = $3),
   taught AS (SELECT st.instructor_id, count(*) AS times FROM bookings.session s JOIN bookings.session_staff st ON st.session_id = s.id AND st.removed_at IS NULL
     WHERE s.club_id = $4 AND ($3::uuid IS NULL OR s.activity_id = $3) AND s.on_date BETWEEN (SELECT today - 56 FROM day) AND (SELECT today FROM day) AND s.state <> 'cancelled' GROUP BY 1),
   who AS (SELECT i.id, i.name, i.staff_user_id, i.state = 'left' AS gone, need.name AS needs, coalesce(taught.times, 0) AS times,
       need.qualification_id IS NULL OR EXISTS (SELECT 1 FROM bookings.instructor_qualification q WHERE q.instructor_id = i.id AND q.qualification_id = need.qualification_id
         AND q.level >= need.qualification_level AND q.ended_at IS NULL AND ($4::uuid IS NULL OR q.club_id IS NULL OR q.club_id = $4)
         AND (q.expires_on IS NULL OR q.expires_on >= coalesce($7::date, (SELECT today FROM day)))) AS qualified,
       (SELECT max(q.expires_on) FROM bookings.instructor_qualification q WHERE q.instructor_id = i.id AND q.qualification_id = need.qualification_id
         AND q.level >= need.qualification_level AND q.ended_at IS NULL AND ($4::uuid IS NULL OR q.club_id IS NULL OR q.club_id = $4)) AS ran_out,
       $7::date IS NOT NULL AND EXISTS (SELECT 1 FROM bookings.instructor_hours h WHERE h.instructor_id = i.id AND h.club_id = $4 AND h.ended_at IS NULL)
         AND NOT EXISTS (SELECT 1 FROM bookings.instructor_hours h WHERE h.instructor_id = i.id AND h.club_id = $4 AND h.ended_at IS NULL
           AND h.weekday = extract(isodow FROM $7::date) AND h.from_time <= $8::time AND h.to_time >= $9::time) AS outside,
       busy.until, busy.source_id
     FROM bookings.instructor i LEFT JOIN need ON true LEFT JOIN taught ON taught.instructor_id = i.id
     LEFT JOIN LATERAL (SELECT upper(u.during) AS until, u.source_id FROM bookings.instructor_use u WHERE u.live AND u.instructor_id = i.id
       AND u.during && tstzrange($5, $6) AND $5::timestamptz IS NOT NULL
       AND NOT EXISTS (SELECT 1 FROM bookings.session_staff WHERE id = u.source_id AND session_id = $10) ORDER BY lower(u.during) LIMIT 1) busy ON true
     WHERE CASE WHEN $1::uuid[] IS NULL THEN i.state = 'active' ELSE i.id = ANY($1) END
       AND ($2::uuid[] IS NULL OR EXISTS (SELECT 1 FROM bookings.instructor_club WHERE instructor_id = i.id AND live AND club_id = ANY($2)))
       AND lower(i.name) LIKE ALL ($11::text[])),
   best AS (SELECT *, CASE WHEN NOT qualified THEN 3 WHEN until IS NOT NULL OR outside THEN 2 ELSE 1 END AS part FROM who
     ORDER BY part, times DESC, lower(name), id LIMIT $12)
   SELECT w.id, w.name, u.number, w.gone, w.needs, w.qualified, w.ran_out, w.outside, w.until, coalesce(s.title, o.name, a.name) AS what, s.club_id AS where_id, c.name AS where_name,
     (SELECT CASE WHEN count(*) = 1 THEN min(cl.name) ELSE count(*) || ' clubs' END FROM bookings.instructor_club ic JOIN platform.club cl ON cl.id = ic.club_id
       WHERE ic.instructor_id = w.id AND ic.live HAVING count(*) > 0) AS detail
   FROM best w LEFT JOIN platform.staff_user u ON u.id = w.staff_user_id LEFT JOIN bookings.session_staff st ON st.id = w.source_id
   LEFT JOIN bookings.session s ON s.id = st.session_id LEFT JOIN bookings.activity a ON a.id = s.activity_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
   LEFT JOIN platform.club c ON c.id = s.club_id ORDER BY w.part, w.times DESC, lower(w.name), w.id";

/// Find an instructor to choose. Those who are qualified and free come first, and among them whoever teaches this here most.
#[utoipa::path(get, path = "/v1/find/coaches", operation_id = "findCoaches", tag = "Instructors", params(CoachSeek),
    responses((status = 200, body = ChoiceList), (status = 422, body = Problem)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<CoachSeek>) -> Result<Json<ChoiceList>> {
    let mine = caller.clubs("schedule.read")?;
    let seek = Seek { scope: q.scope, search: q.search, ids: q.ids, limit: q.limit };
    let ids = seek.ids()?;
    let mut db = app.pool.acquire().await?;
    let mut clubs = lists::scope(&mut db, seek.scope.as_deref(), mine.as_deref()).await?.or_else(|| mine.clone());
    let at = match q.club_id {
        Some(club) => {
            let gone = || Error::invalid("club_id", "There is no such club here.");
            if mine.as_ref().is_some_and(|m| !m.contains(&club)) {
                return Err(gone());
            }
            let at = site(&mut db, club).await.map_err(|_| gone())?;
            if ids.is_none() {
                clubs = Some(vec![club]);
            }
            Some(at)
        }
        None => None,
    };
    let when = match (&q.starts_local, &at) {
        (Some(text), Some(at)) => {
            let minutes = q.minutes.unwrap_or(60);
            within("minutes", minutes, 5, 1440)?;
            let local = time::read("starts_local", text)?;
            let from = time::moment(at.zone, local);
            let to = from + Duration::minutes(minutes.into());
            // Hours never go past midnight, so a class that does is outside of them.
            let ends = time::local(at.zone, to);
            Some((from, to, local, if ends.date() == local.date() { ends.time() } else { chrono::NaiveTime::from_hms_opt(23, 59, 59).unwrap_or_default() }))
        }
        (Some(_), None) => return Err(Error::invalid("club_id", "Say at which club, since the time is on its clock.")),
        _ => None,
    };
    let rows: Vec<Coach> = sqlx::query_as(COACHES)
        .bind(ids)
        .bind(clubs)
        .bind(q.activity_id)
        .bind(q.club_id)
        .bind(when.map(|w| w.0))
        .bind(when.map(|w| w.1))
        .bind(when.map(|w| w.2.date()))
        .bind(when.map(|w| w.2.time()))
        .bind(when.map(|w| w.3))
        .bind(q.except_session_id)
        .bind(seek.words())
        .bind(seek.limit() + 1)
        .fetch_all(&mut *db)
        .await?;
    let on = when.map(|w| w.2.date());
    let rows = rows.into_iter().map(|c| c.found(at.as_ref(), on, &mine)).collect();
    Ok(Json(ChoiceList::new(rows, seek.limit())))
}
