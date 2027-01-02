//! Rentals: one renter with many dates. Each date keeps its space with an ordinary hold, so nothing else can use it then.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::minutes::Stay;
use super::{By, Said, Site, begin, event, filled, sessions, site, take_schedule, time, within};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, expected_version};
use crate::companies;
use crate::db::fixed;
use crate::error::{BlockedBy, Error, Problem, Result, Sent};
use crate::lists::{Ask, Field, Holds, List, ListMarks, ListPlace};
use crate::people;

/// What everybody reads who is not staff, where a space is kept for a rental.
pub const RESERVED: &str = "Reserved";
const MOST: usize = 200;
/// How many hours before the end of a hold the renter hears of it.
const SOON: i64 = 24;

const NEXT: &str = "(SELECT min(starts_at) FROM rentals.date WHERE agreement_id = r.id AND state = 'kept' AND ends_at > now())";

pub(crate) static RENTALS: List = List {
    name: "rental-agreements",
    from: "rentals.agreement r",
    mine: "r.club_id = ANY({})",
    at: "r.club_id = ANY({})",
    many: None,
    search: "lower(r.title) LIKE {} OR r.number::text LIKE {} OR EXISTS (SELECT 1 FROM people.person WHERE id = r.person_id AND lower(first_name || ' ' || last_name) LIKE {})
       OR EXISTS (SELECT 1 FROM people.company WHERE id = r.company_id AND lower(name) LIKE {})",
    short: "",
    fields: &[
        Field::new("number", Holds::Number).is("r.number").sort(&["r.number::bigint"]),
        Field::new("title", Holds::Text).sort(&["lower(r.title)"]),
        Field::new("state", Holds::OneOf(&["held", "confirmed", "cancelled", "ended"])).is("r.state = ANY({})"),
        Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
        Field::new("next", Holds::Moment)
            .is(NEXT)
            .empty("NOT EXISTS (SELECT 1 FROM rentals.date WHERE agreement_id = r.id AND state = 'kept' AND ends_at > now())")
            .sort(&["coalesce((SELECT min(starts_at) FROM rentals.date WHERE agreement_id = r.id AND state = 'kept' AND ends_at > now()), 'infinity')"]),
        Field::new("held_until", Holds::Moment).is("r.held_until").sort(&["coalesce(r.held_until, 'infinity')"]),
    ],
    usual: "next",
    sums: &[],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct RentalAgreementRow {
    pub id: Uuid,
    pub version: i32,
    /// Counted for each club, from 1.
    pub number: i32,
    pub club_id: Uuid,
    pub club: String,
    /// Who rents: a person or a company.
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    pub renter: String,
    pub title: String,
    pub people: Option<i32>,
    /// `held` until a day, `confirmed`, `cancelled`, or `ended` when nobody confirmed it in time.
    pub state: String,
    /// When a hold ends.
    pub held_until: Option<DateTime<Utc>>,
    /// The same on the club's clock.
    pub held_until_local: Option<String>,
    /// How it is paid. `outside` is outside Harbor, which sends no bill for it.
    pub bills: String,
    /// The next date, on the club's clock.
    pub next_local: Option<String>,
    /// Where the next date is.
    pub next_space: Option<String>,
    /// Dates still to come, and all that were not cancelled.
    pub left: i64,
    pub dates_kept: i64,
}

#[derive(Serialize, ToSchema)]
pub struct RentalAgreementPage {
    pub rows: Vec<RentalAgreementRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct RentalDate {
    pub id: Uuid,
    pub space_id: Uuid,
    pub space: String,
    pub starts_local: String,
    pub minutes: i32,
    /// `kept`, `cancelled`, or `called_off` by the club.
    pub state: String,
    /// Whether it was changed by itself after it was agreed.
    pub by_hand: bool,
    /// Why it was cancelled.
    pub reason: Option<String>,
    /// Whether it has begun, so that it can no longer be changed.
    pub begun: bool,
}

/// Who hears of a rental: the person who rents, or the contact who booked it for a company.
#[derive(Serialize, FromRow, ToSchema)]
pub struct RentalContact {
    pub person_id: Uuid,
    pub name: String,
    /// False when there is no email address on file, so that messages do not reach them.
    pub has_email: bool,
    /// Whether they still book for the company. Always true for a person who rents.
    pub books: bool,
}

#[derive(Serialize, ToSchema)]
pub struct RentalAgreement {
    #[serde(flatten)]
    pub about: RentalAgreementRow,
    /// Null when a company rents and nobody was chosen, so that nobody hears of it.
    pub contact: Option<RentalContact>,
    /// Why it was cancelled.
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Every date, the first one first.
    pub dates: Vec<RentalDate>,
}

const CLOCK: &str = "YYYY-MM-DD\"T\"HH24:MI";

async fn rows(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<RentalAgreementRow>> {
    let sql = format!(
        "SELECT r.id, r.version, r.number, r.club_id, c.name AS club, r.person_id, r.company_id, coalesce(co.name, p.first_name || ' ' || p.last_name) AS renter, r.title, r.people,
           r.state, r.held_until, to_char(platform.local(r.held_until, c.zone_moments, c.zone_offsets), '{CLOCK}') AS held_until_local, r.bills,
           to_char(platform.local(n.starts_at, c.zone_moments, c.zone_offsets), '{CLOCK}') AS next_local, n.space AS next_space,
           (SELECT count(*) FROM rentals.date WHERE agreement_id = r.id AND state = 'kept' AND ends_at > now()) AS \"left\",
           (SELECT count(*) FROM rentals.date WHERE agreement_id = r.id AND state = 'kept') AS dates_kept
         FROM rentals.agreement r JOIN unnest($1::uuid[]) WITH ORDINALITY o (id, n) ON o.id = r.id JOIN platform.club c ON c.id = r.club_id
         LEFT JOIN people.person p ON p.id = r.person_id LEFT JOIN people.company co ON co.id = r.company_id
         LEFT JOIN LATERAL (SELECT d.starts_at, s.name AS space FROM rentals.date d JOIN bookings.space s ON s.id = d.space_id
           WHERE d.agreement_id = r.id AND d.state = 'kept' AND d.ends_at > now() ORDER BY d.starts_at, d.id LIMIT 1) n ON true ORDER BY o.n"
    );
    Ok(sqlx::query_as(fixed(sql)).bind(ids).fetch_all(db).await?)
}

/// The same for a file, where a time stands as the clock of the club shows it.
pub(crate) async fn rows_in_words(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Value>> {
    let rows = rows(db, ids).await?.into_iter().map(|mut r| {
        for at in [&mut r.held_until_local, &mut r.next_local].into_iter().flatten() {
            *at = at.replace('T', " ");
        }
        Ok(serde_json::to_value(r)?)
    });
    rows.collect()
}

/// A page of the rentals. Only a person can read it, since it names the renters.
#[utoipa::path(get, path = "/v1/rental-agreements/page", operation_id = "pageRentalAgreements", tag = "Schedule", params(Ask),
    responses((status = 200, body = RentalAgreementPage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<RentalAgreementPage>> {
    let mine = caller.clubs("schedule.read")?;
    caller.person()?;
    let asked = RENTALS.read(&mut *app.pool.acquire().await?, &ask, mine).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    Ok(Json(RentalAgreementPage { rows: rows(&mut *app.pool.acquire().await?, &ids).await?, place }))
}

/// Places spread over the list of rentals, for moving through it quickly. Only a person can read them.
#[utoipa::path(get, path = "/v1/rental-agreements/marks", operation_id = "markRentalAgreements", tag = "Schedule", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let mine = caller.clubs("schedule.read")?;
    caller.person()?;
    let asked = RENTALS.read(&mut *app.pool.acquire().await?, &ask, mine).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

async fn agreement(db: &mut PgConnection, id: Uuid) -> Result<RentalAgreement> {
    let about = rows(&mut *db, &[id]).await?.pop().ok_or_else(|| Error::not_found("rental"))?;
    let (reason, created_at) = sqlx::query_as("SELECT reason, created_at FROM rentals.agreement WHERE id = $1").bind(id).fetch_one(&mut *db).await?;
    let sql = format!(
        "SELECT d.id, d.space_id, s.name AS space, to_char(platform.local(d.starts_at, c.zone_moments, c.zone_offsets), '{CLOCK}') AS starts_local,
           (extract(epoch FROM d.ends_at - d.starts_at) / 60)::int AS minutes, d.state, d.by_hand, d.reason, d.starts_at <= now() AS begun
         FROM rentals.date d JOIN bookings.space s ON s.id = d.space_id JOIN platform.club c ON c.id = s.club_id WHERE d.agreement_id = $1 ORDER BY d.starts_at, d.id"
    );
    let dates = sqlx::query_as(fixed(sql)).bind(id).fetch_all(&mut *db).await?;
    let contact = sqlx::query_as(
        "SELECT p.id AS person_id, p.first_name || ' ' || p.last_name AS name, r.company_id IS NULL OR rentals.books_for(r.company_id, p.id) AS books,
           EXISTS (SELECT 1 FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL) AS has_email
         FROM rentals.agreement r JOIN people.person p ON p.id = coalesce(r.person_id, r.booked_by_id) WHERE r.id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(RentalAgreement { about, contact, reason, created_at, dates })
}

/// One rental with all of its dates. Only a person can read it, since it names the renter.
#[utoipa::path(get, path = "/v1/rental-agreements/{id}", operation_id = "readRentalAgreement", tag = "Schedule", params(("id" = Uuid, Path)),
    responses((status = 200, body = RentalAgreement), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Answer> {
    caller.need_any(&["schedule.read"])?;
    caller.person()?;
    let found = agreement(&mut *app.pool.acquire().await?, id).await?;
    caller.need_of("schedule.read", found.about.club_id, "rental")?;
    Answer::new(StatusCode::OK, found.about.version, &found)
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewRentalDate {
    pub space_id: Uuid,
    /// When it starts on the club's clock, such as `2030-01-31T18:00`.
    pub starts_local: String,
    #[schema(minimum = 15, maximum = 1440)]
    pub minutes: i32,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RentalLook {
    pub club_id: Uuid,
    /// Who rents. Says whether they are known to be an adult.
    pub person_id: Option<Uuid>,
    #[schema(max_items = 200)]
    pub dates: Vec<NewRentalDate>,
}

#[derive(Serialize, ToSchema)]
pub struct LookedDate {
    pub space_id: Uuid,
    pub starts_local: String,
    pub minutes: i32,
    /// What is in the way. Null when the space is free.
    pub taken: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct RentalPreview {
    /// In the order they were sent.
    pub dates: Vec<LookedDate>,
    /// Whether the person who rents is an adult. Null when Harbor does not know, and then `adult` has to be sent with the rental.
    pub adult: Option<bool>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewRentalAgreement {
    pub club_id: Uuid,
    /// Who rents: a person or a company, exactly one.
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    /// The contact of the company who books it and gets the messages. Nobody gets them when it is left out.
    pub booked_by_id: Option<Uuid>,
    #[schema(example = "Winter training")]
    pub title: String,
    pub people: Option<i32>,
    #[schema(max_items = 200)]
    pub dates: Vec<NewRentalDate>,
    /// Holds the spaces until the end of this day, and at most until the first date begins. Confirmed at once when it is left out.
    pub held_until: Option<NaiveDate>,
    /// Say that the person is an adult, where Harbor does not know.
    #[serde(default)]
    pub adult: bool,
    /// The request this answers, which becomes approved.
    pub request_id: Option<Uuid>,
}

pub(super) struct Slot {
    space: Uuid,
    stay: Stay,
    minutes: i32,
    pub taken: Option<String>,
    /// The way to it, for whoever may read the schedule.
    by: Option<BlockedBy>,
}

/// A space that can be rented, with the minutes it is kept free around each use.
#[derive(FromRow)]
struct Room {
    id: Uuid,
    name: String,
    setup_minutes: i32,
    clearing_minutes: i32,
    /// Itself and every space that shares a part of its floor.
    touches: Vec<Uuid>,
}

/// Each date with what is in the way. `except` is a hold that may be there.
pub(super) async fn look(db: &mut PgConnection, by: &By, site: &Site, dates: &[NewRentalDate], except: Uuid) -> Result<Vec<Slot>> {
    if dates.is_empty() {
        return Err(Error::invalid("dates", "Add at least one date."));
    }
    if dates.len() > MOST {
        return Err(Error::invalid("dates", format!("Add {MOST} dates at most. Make a second rental for the others.")));
    }
    let asked: Vec<Uuid> = dates.iter().map(|d| d.space_id).collect();
    let open: Vec<Room> = sqlx::query_as(
        "SELECT id, name, setup_minutes, clearing_minutes, ARRAY(SELECT spaces.touching(id)) AS touches FROM bookings.space WHERE club_id = $1 AND id = ANY($2) AND state = 'open'",
    )
    .bind(site.id)
    .bind(asked)
    .fetch_all(&mut *db)
    .await?;
    let mut out: Vec<Slot> = Vec::with_capacity(dates.len());
    for d in dates {
        within("minutes", d.minutes, 15, 1440)?;
        let room = open.iter().find(|r| r.id == d.space_id).ok_or_else(|| Error::invalid("space_id", "There is no such space."))?;
        let starts = time::moment(site.zone, time::read("starts_local", &d.starts_local)?);
        let stay = Stay { starts, ends: starts + Duration::minutes(d.minutes.into()), setup: room.setup_minutes, turnover: room.clearing_minutes };
        let own = out.iter().find(|o| room.touches.contains(&o.space) && o.stay.from() < stay.to() && o.stay.to() > stay.from());
        let (taken, it) = if starts <= Utc::now() {
            (Some("This time has passed.".into()), None)
        } else if let Some(own) = own {
            let when = time::say(site.zone, stay.starts, stay.ends);
            let why = if own.space == room.id && own.stay.starts < stay.ends && own.stay.ends > stay.starts {
                format!("This rental has the same space twice, {when}.")
            } else {
                format!("Another date of this rental is in the way of {}, {when}.", room.name)
            };
            (Some(why), None)
        } else {
            let fills = sessions::space_taken(&mut *db, site, room.id, stay, except).await?;
            fills.map_or((None, None), |f| {
                let (why, it) = f.words(by, site);
                (Some(why), it)
            })
        };
        out.push(Slot { space: room.id, stay, minutes: d.minutes, taken, by: it });
    }
    Ok(out)
}

/// Refuses dates that are not free, with the first reason.
fn all_free(slots: &[Slot]) -> Result<()> {
    let mut taken = slots.iter().filter_map(|s| s.taken.as_ref().map(|why| (why, &s.by)));
    let Some((why, by)) = taken.next() else { return Ok(()) };
    let (many, all) = (1 + taken.count(), slots.len());
    let why = if all == 1 { why.clone() } else { format!("{many} of {all} dates {} not available. {why}", if many == 1 { "is" } else { "are" }) };
    Err(sessions::taken(why, by.clone()))
}

struct Renter {
    name: String,
    born: Option<NaiveDate>,
    said: Option<bool>,
    adult: bool,
}

impl Renter {
    async fn read(db: &mut PgConnection, id: Uuid) -> Result<Self> {
        let row: Option<(String, Option<NaiveDate>, Option<bool>, bool)> =
            sqlx::query_as("SELECT first_name || ' ' || last_name, birth_date, adult_said, people.is_adult(p) FROM people.person p WHERE id = $1")
                .bind(id)
                .fetch_optional(db)
                .await?;
        let (name, born, said, adult) = row.ok_or_else(|| Error::not_found("person"))?;
        Ok(Self { name, born, said, adult })
    }

    /// Null when nothing tells how old they are.
    fn known(&self) -> Option<bool> {
        (!self.adult || self.born.is_some() || self.said.is_some()).then_some(self.adult)
    }

    fn may_rent(&self, said: bool, site: &Site) -> Result<()> {
        match self.known() {
            Some(true) => Ok(()),
            None if said => Ok(()),
            None => Err(Error::because(409, "adult_unknown", format!("Is {} an adult? Only an adult can rent.", self.name))),
            Some(false) => {
                let years = self.born.map(|b| age(b, time::today(site.zone)));
                let why = years.map_or_else(|| format!("{} is a child.", self.name), |n| format!("{} is {n}.", self.name));
                Err(Error::invalid("person_id", format!("{why} Choose the parent who rents.")))
            }
        }
    }
}

fn age(born: NaiveDate, today: NaiveDate) -> i32 {
    today.year() - born.year() - i32::from((today.month(), today.day()) < (born.month(), born.day()))
}

/// Look at many dates before a rental is made: which are free, and what is in the way of the others. Nothing is kept. Only a person can do this.
#[utoipa::path(post, path = "/v1/rental-agreements/preview", operation_id = "previewRentalAgreement", tag = "Schedule", request_body = RentalLook,
    responses((status = 200, body = RentalPreview), (status = 422, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, body: Sent<RentalLook>) -> Result<Json<RentalPreview>> {
    caller.need_any(&["bookings.write"])?;
    caller.person()?;
    let Json(body) = body?;
    caller.need_at("bookings.write", body.club_id)?;
    let mut db = app.pool.acquire().await?;
    let adult = match body.person_id {
        Some(id) => {
            let id = people::seen(&mut db, &caller, "bookings.write", id).await.map_err(people::no_such("person_id"))?;
            Renter::read(&mut db, id).await?.known()
        }
        None => Some(true),
    };
    let site = site(&mut db, body.club_id).await?;
    let slots = look(&mut db, &By::of(&caller), &site, &body.dates, Uuid::nil()).await?;
    let dates = slots
        .into_iter()
        .map(|s| LookedDate { space_id: s.space, starts_local: time::write(site.zone, s.stay.starts), minutes: s.minutes, taken: s.taken })
        .collect();
    Ok(Json(RentalPreview { dates, adult }))
}

/// When a hold until this day ends: with the day, or when the first date begins.
fn hold_ends(site: &Site, day: NaiveDate, first: DateTime<Utc>) -> Result<DateTime<Utc>> {
    let ends = time::span(site.zone, day, day).1.min(first);
    if day < time::today(site.zone) || ends <= Utc::now() {
        return Err(Error::invalid("held_until", "This day has passed. Choose a later one."));
    }
    Ok(ends)
}

/// Whoever hears today that a hold ends tomorrow needs no second message about it.
fn told_already(until: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let now = Utc::now();
    (until < now + Duration::hours(SOON + 12)).then_some(now)
}

/// Someone who books for the company, as whoever changes the rental chose them.
async fn books_for(tx: &mut PgConnection, company: Option<Uuid>, person: Uuid) -> Result<Uuid> {
    let known: Option<Uuid> = sqlx::query_scalar(
        "SELECT person_id FROM people.company_contact WHERE company_id = $1 AND person_id = $2 AND ended_at IS NULL AND 'books' = ANY (roles) FOR SHARE",
    )
    .bind(company)
    .bind(person)
    .fetch_optional(tx)
    .await?;
    known.ok_or_else(|| Error::invalid("booked_by_id", "This person does not book for the company. Choose another contact."))
}

pub(super) struct Agreed {
    pub club: Uuid,
    pub person: Option<Uuid>,
    pub company: Option<Uuid>,
    pub booked_by: Option<Uuid>,
    pub title: String,
    pub people: Option<i32>,
    /// Held until then, or confirmed.
    pub until: Option<DateTime<Utc>>,
    pub adult_said: bool,
}

impl Agreed {
    /// Answers its id, and the holds in the order of the dates. The caller holds the club's schedule, and every date is free.
    pub async fn save(&self, tx: &mut PgConnection, slots: &[Slot]) -> Result<(Uuid, Vec<Uuid>)> {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO rentals.agreement (id, club_id, number, person_id, company_id, title, people, state, held_until, adult_said, booked_by_id, hold_told_at)
             SELECT $1, $2, coalesce(max(number), 0) + 1, $3, $4, $5, $6, CASE WHEN $7::timestamptz IS NULL THEN 'confirmed' ELSE 'held' END, $7, $8, $9, $10
             FROM rentals.agreement WHERE club_id = $2",
        )
        .bind(id)
        .bind(self.club)
        .bind(self.person)
        .bind(self.company)
        .bind(&self.title)
        .bind(self.people)
        .bind(self.until)
        .bind(self.adult_said)
        .bind(self.booked_by)
        .bind(self.until.and_then(told_already))
        .execute(&mut *tx)
        .await?;
        let holds: Vec<Uuid> = slots.iter().map(|_| Uuid::now_v7()).collect();
        let spaces: Vec<Uuid> = slots.iter().map(|s| s.space).collect();
        let starts: Vec<DateTime<Utc>> = slots.iter().map(|s| s.stay.starts).collect();
        let ends: Vec<DateTime<Utc>> = slots.iter().map(|s| s.stay.ends).collect();
        let setups: Vec<i32> = slots.iter().map(|s| s.stay.setup).collect();
        let clearings: Vec<i32> = slots.iter().map(|s| s.stay.turnover).collect();
        sqlx::query(
            "INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at, setup_minutes, turnover_minutes)
             SELECT id, space, 'rental', $5, a, b, before, after
             FROM unnest($1::uuid[], $2::uuid[], $3::timestamptz[], $4::timestamptz[], $6::int[], $7::int[]) x (id, space, a, b, before, after)",
        )
        .bind(&holds)
        .bind(&spaces)
        .bind(&starts)
        .bind(&ends)
        .bind(RESERVED)
        .bind(setups)
        .bind(clearings)
        .execute(&mut *tx)
        .await
        .said()?;
        sqlx::query(
            "INSERT INTO rentals.date (id, agreement_id, hold_id, space_id, starts_at, ends_at)
             SELECT gen_random_uuid(), $5, id, space, a, b FROM unnest($1::uuid[], $2::uuid[], $3::timestamptz[], $4::timestamptz[]) x (id, space, a, b)",
        )
        .bind(&holds)
        .bind(&spaces)
        .bind(&starts)
        .bind(&ends)
        .bind(id)
        .execute(tx)
        .await?;
        Ok((id, holds))
    }
}

/// Hold or confirm many dates at once for one renter. Every date has to be free, or nothing is kept. Harbor sends no bill for it. Only a person can do this.
#[utoipa::path(post, path = "/v1/rental-agreements", operation_id = "addRentalAgreement", tag = "Schedule", request_body = NewRentalAgreement,
    responses((status = 201, body = RentalAgreement), (status = 409, description = "A space is taken, or it is not known whether the renter is an adult", body = Problem), (status = 422, body = Problem)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewRentalAgreement>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    caller.person()?;
    let Json(mut body) = body?;
    caller.need_at("bookings.write", body.club_id)?;
    let title = filled("title", &body.title)?;
    if let Some(n) = body.people {
        within("people", n, 1, 100_000)?;
    }
    if body.person_id.is_some() == body.company_id.is_some() {
        return Err(Error::invalid("person_id", "Choose who rents: one person or one company."));
    }
    let mut change = begin!(&app, &caller, &headers, &body, "POST /v1/rental-agreements");
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let site = site(tx, body.club_id).await?;
    if let Some(id) = body.person_id {
        let id = people::seen(tx, &caller, "bookings.write", id).await.map_err(people::no_such("person_id"))?;
        body.person_id = Some(id);
        Renter::read(tx, id).await?.may_rent(body.adult, &site)?;
    }
    if let Some(id) = body.company_id {
        // Who may choose a company is who may find one.
        caller.need_any(&["people.read"])?;
        caller.need_any(companies::SEEN_BY)?;
        let (there,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM people.company WHERE id = $1)").bind(id).fetch_one(&mut **tx).await?;
        if !there {
            return Err(Error::invalid("company_id", "There is no such company."));
        }
    }
    if let Some(id) = body.booked_by_id {
        books_for(tx, body.company_id, id).await?;
    }
    take_schedule(tx, site.id, None).await?;
    if let Some(id) = body.request_id {
        let row: Option<(String, Uuid)> = sqlx::query_as(
            "SELECT r.state, s.club_id FROM bookings.rental_request r JOIN bookings.space s ON s.id = r.space_id WHERE r.id = $1 FOR UPDATE OF r",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
        let (state, _) = row.filter(|r| r.1 == site.id).ok_or_else(|| Error::invalid("request_id", "There is no such request."))?;
        if state != "asked" {
            return Err(Error::conflict(format!("This request was already {state}.")));
        }
    }
    let slots = look(tx, &actor, &site, &body.dates, Uuid::nil()).await?;
    all_free(&slots)?;
    let first = slots.iter().map(|s| s.stay.starts).min().unwrap_or_else(Utc::now);
    let until = body.held_until.map(|day| hold_ends(&site, day, first)).transpose()?;
    let state = if until.is_some() { "held" } else { "confirmed" };
    let agreed = Agreed {
        club: site.id,
        person: body.person_id,
        company: body.company_id,
        booked_by: body.booked_by_id,
        title: title.clone(),
        people: body.people,
        until,
        adult_said: body.adult && body.person_id.is_some(),
    };
    let (id, holds) = agreed.save(tx, &slots).await?;
    if let Some(request) = body.request_id {
        sqlx::query("UPDATE bookings.rental_request SET state = 'approved', hold_id = $2, version = version + 1, updated_at = now() WHERE id = $1")
            .bind(request)
            .bind(holds.first())
            .execute(&mut **tx)
            .await?;
        audit(tx, &actor, "rental.answered", ("rental_request", request), body.person_id, None, Some(json!({ "state": "approved" }))).await?;
        event(tx, &actor, "rental.approved", ("rental_request", request), 2, json!({ "club_id": site.id, "hold_id": holds.first(), "agreement_id": id }))
            .await?;
    }
    let made = agreement(tx, id).await?;
    let about =
        json!({ "number": made.about.number, "renter": made.about.renter, "title": title, "dates": slots.len(), "held_until": made.about.held_until_local });
    audit(tx, &actor, &format!("rental.{state}"), ("rental_agreement", id), body.person_id, None, Some(about)).await?;
    event(tx, &actor, &format!("rental.{state}"), ("rental_agreement", id), 1, json!({ "club_id": site.id, "dates": slots.len() })).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &made)?;
    change.finish(&app, answer).await
}

struct Kept {
    site: Site,
    state: String,
    version: i32,
    person: Option<Uuid>,
    company: Option<Uuid>,
    adult_said: bool,
}

/// The rental, held, with the club's schedule. Its own hold does not end while it is being changed.
async fn held(tx: &mut PgConnection, caller: &Caller, headers: &HeaderMap, id: Uuid) -> Result<Kept> {
    let expected = expected_version(headers)?;
    let row: Option<(Uuid, String, i32, Option<Uuid>, Option<Uuid>, bool)> =
        sqlx::query_as("SELECT club_id, state, version, person_id, company_id, adult_said FROM rentals.agreement WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let (club, state, version, person, company, adult_said) = row.ok_or_else(|| Error::not_found("rental"))?;
    caller.need_of("bookings.write", club, "rental")?;
    if version != expected {
        return Err(Error::stale());
    }
    let site = site(tx, club).await?;
    take_schedule(tx, club, Some(id)).await?;
    Ok(Kept { site, state, version, person, company, adult_said })
}

impl Kept {
    fn lives(&self) -> Result<()> {
        match self.state.as_str() {
            "held" | "confirmed" => Ok(()),
            "ended" => Err(Error::conflict("The hold for this rental has ended, and its spaces are free again. Make a new one.")),
            _ => Err(Error::conflict("This rental was cancelled.")),
        }
    }

    /// Notes the change with one version for the rental and all of its dates.
    async fn save(&self, tx: &mut PgConnection, actor: &By, id: Uuid, what: &str, before: Option<Value>, after: Value) -> Result<Answer> {
        self.say(tx, actor, id, what, before, after, json!({})).await
    }

    /// `more` goes with the event, and names nobody.
    #[allow(clippy::too_many_arguments)]
    async fn say(&self, tx: &mut PgConnection, actor: &By, id: Uuid, what: &str, before: Option<Value>, after: Value, mut more: Value) -> Result<Answer> {
        more["club_id"] = json!(self.site.id);
        let version = self.version + 1;
        sqlx::query("UPDATE rentals.agreement SET version = $2, updated_at = now() WHERE id = $1").bind(id).bind(version).execute(&mut *tx).await?;
        audit(tx, actor, what, ("rental_agreement", id), self.person, before, Some(after)).await?;
        event(tx, actor, what, ("rental_agreement", id), version, more).await?;
        Answer::new(StatusCode::OK, version, &agreement(tx, id).await?)
    }
}

/// Confirm a rental that is held. Needs `If-Match`. It works as long as the spaces are still kept. Only a person can do this.
#[utoipa::path(post, path = "/v1/rental-agreements/{id}/confirm", operation_id = "confirmRentalAgreement", tag = "Schedule",
    params(("id" = Uuid, Path), ("If-Match" = String, Header)),
    responses((status = 200, body = RentalAgreement), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem)))]
pub async fn confirm(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    caller.person()?;
    let mut change = begin!(&app, &caller, &headers, &id, &format!("POST /v1/rental-agreements/{id}/confirm"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let its = held(tx, &caller, &headers, id).await?;
    its.lives()?;
    if its.state == "confirmed" {
        return Err(Error::conflict("This rental is already confirmed."));
    }
    if let Some(person) = its.person {
        Renter::read(tx, person).await?.may_rent(its.adult_said, &its.site)?;
    }
    sqlx::query("UPDATE rentals.agreement SET state = 'confirmed', held_until = NULL WHERE id = $1").bind(id).execute(&mut **tx).await?;
    let answer = its.save(tx, &actor, id, "rental.confirmed", None, json!({ "state": "confirmed" })).await?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct HoldLonger {
    /// Holds the spaces until the end of this day, and at most until the first date begins.
    pub held_until: NaiveDate,
}

/// Hold a rental until another day. Needs `If-Match`. Only a person can do this.
#[utoipa::path(post, path = "/v1/rental-agreements/{id}/hold", operation_id = "holdRentalAgreement", tag = "Schedule",
    params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = HoldLonger,
    responses((status = 200, body = RentalAgreement), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn hold(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<HoldLonger>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    caller.person()?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/rental-agreements/{id}/hold"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let its = held(tx, &caller, &headers, id).await?;
    its.lives()?;
    if its.state == "confirmed" {
        return Err(Error::conflict("This rental is already confirmed."));
    }
    let first: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT min(starts_at) FROM rentals.date WHERE agreement_id = $1 AND state = 'kept'").bind(id).fetch_one(&mut **tx).await?;
    let until = hold_ends(&its.site, body.held_until, first.unwrap_or_else(Utc::now))?;
    sqlx::query("UPDATE rentals.agreement SET held_until = $2, hold_told_at = $3 WHERE id = $1")
        .bind(id)
        .bind(until)
        .bind(told_already(until))
        .execute(&mut **tx)
        .await?;
    let answer = its.save(tx, &actor, id, "rental.held", None, json!({ "held_until": time::write(its.site.zone, until) })).await?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RentalContactChange {
    /// A contact who books for the company.
    pub booked_by_id: Uuid,
}

/// Choose who hears of a rental of a company from now on. Needs `If-Match`. Only a person can do this.
#[utoipa::path(post, path = "/v1/rental-agreements/{id}/contact", operation_id = "changeRentalContact", tag = "Schedule",
    params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = RentalContactChange,
    responses((status = 200, body = RentalAgreement), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn contact(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RentalContactChange>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    caller.person()?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/rental-agreements/{id}/contact"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let its = held(tx, &caller, &headers, id).await?;
    if its.company.is_none() {
        return Err(Error::conflict("A person rents this, and gets the messages."));
    }
    let who = books_for(tx, its.company, body.booked_by_id).await?;
    sqlx::query("UPDATE rentals.agreement SET booked_by_id = $2 WHERE id = $1").bind(id).bind(who).execute(&mut **tx).await?;
    let (name,): (String,) = sqlx::query_as("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1").bind(who).fetch_one(&mut **tx).await?;
    let answer = its.save(tx, &actor, id, "rental.contact_changed", None, json!({ "contact": name })).await?;
    change.finish(&app, answer).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RentalCancel {
    /// Why. It stays in the history, and the renter does not see it.
    pub reason: String,
    /// Whether the club calls it off, and not the renter.
    #[serde(default)]
    pub by_club: bool,
    /// Whether the renter hears of it. They do when it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tell: Option<bool>,
}

impl RentalCancel {
    fn state(&self) -> &'static str {
        if self.by_club { "called_off" } else { "cancelled" }
    }
}

/// Gives the space of these dates back.
async fn let_dates_go(tx: &mut PgConnection, dates: &[Uuid], state: &str, reason: &str) -> Result<()> {
    sqlx::query("UPDATE bookings.space_hold h SET removed_at = now(), version = h.version + 1 FROM rentals.date d WHERE d.hold_id = h.id AND d.id = ANY($1) AND h.removed_at IS NULL")
        .bind(dates)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE rentals.date SET state = $2, reason = $3, updated_at = now() WHERE id = ANY($1)")
        .bind(dates)
        .bind(state)
        .bind(reason)
        .execute(tx)
        .await?;
    Ok(())
}

/// Cancel a rental with every date that has not begun. Needs `If-Match`. Their spaces are free at once. Only a person can do this.
#[utoipa::path(post, path = "/v1/rental-agreements/{id}/cancel", operation_id = "cancelRentalAgreement", tag = "Schedule",
    params(("id" = Uuid, Path), ("If-Match" = String, Header)), request_body = RentalCancel,
    responses((status = 200, body = RentalAgreement), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn cancel(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<RentalCancel>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    caller.person()?;
    let Json(body) = body?;
    let reason = filled("reason", &body.reason)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/rental-agreements/{id}/cancel"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let its = held(tx, &caller, &headers, id).await?;
    its.lives()?;
    let dates: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM rentals.date WHERE agreement_id = $1 AND state = 'kept' AND starts_at > now() ORDER BY starts_at, id")
            .bind(id)
            .fetch_all(&mut **tx)
            .await?;
    if dates.is_empty() {
        return Err(Error::conflict("Every date of this rental has begun or is over, so there is nothing to cancel."));
    }
    let_dates_go(tx, &dates, body.state(), &reason).await?;
    ends(tx, id, "cancelled", &reason).await?;
    let after = json!({ "reason": reason, "by_club": body.by_club, "dates": dates.len() });
    let more = json!({ "by_club": body.by_club, "dates": dates, "tell": body.tell.unwrap_or(true) });
    let answer = its.say(tx, &actor, id, "rental.cancelled", None, after, more).await?;
    change.finish(&app, answer).await
}

async fn ends(tx: &mut PgConnection, id: Uuid, state: &str, reason: &str) -> Result<()> {
    sqlx::query("UPDATE rentals.agreement SET state = $2, held_until = NULL, reason = $3 WHERE id = $1").bind(id).bind(state).bind(reason).execute(tx).await?;
    Ok(())
}

#[derive(FromRow)]
struct One {
    hold_id: Uuid,
    space_id: Uuid,
    space: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
}

impl One {
    /// A date that can still be changed.
    async fn read(tx: &mut PgConnection, agreement: Uuid, date: Uuid) -> Result<Self> {
        let row: Option<(String, bool)> = sqlx::query_as("SELECT state, starts_at <= now() FROM rentals.date WHERE id = $1 AND agreement_id = $2")
            .bind(date)
            .bind(agreement)
            .fetch_optional(&mut *tx)
            .await?;
        match row {
            None => return Err(Error::not_found("date")),
            Some((state, _)) if state != "kept" => return Err(Error::conflict("This date was already cancelled.")),
            Some((_, true)) => return Err(Error::conflict("This date has begun, so it can no longer be changed.")),
            Some(_) => {}
        }
        Ok(sqlx::query_as("SELECT d.hold_id, d.space_id, s.name AS space, d.starts_at, d.ends_at FROM rentals.date d JOIN bookings.space s ON s.id = d.space_id WHERE d.id = $1")
            .bind(date)
            .fetch_one(tx)
            .await?)
    }

    /// As a message needs it.
    fn at(&self) -> Value {
        json!({ "space_id": self.space_id, "starts_at": self.starts_at, "ends_at": self.ends_at })
    }

    fn says(&self, site: &Site) -> Value {
        json!({ "space": self.space, "starts_local": time::write(site.zone, self.starts_at), "minutes": (self.ends_at - self.starts_at).num_minutes() })
    }
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RentalMove {
    pub space_id: Uuid,
    /// When it starts on the club's clock, such as `2030-01-31T18:00`.
    pub starts_local: String,
    #[schema(minimum = 15, maximum = 1440)]
    pub minutes: i32,
    /// Whether the renter hears of it. They do when it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tell: Option<bool>,
}

/// Move one date of a rental to another time or space of the club. Needs `If-Match` with the version of the rental. Only a person can do this.
#[utoipa::path(post, path = "/v1/rental-agreements/{id}/dates/{date}/move", operation_id = "moveRentalDate", tag = "Schedule",
    params(("id" = Uuid, Path), ("date" = Uuid, Path), ("If-Match" = String, Header)), request_body = RentalMove,
    responses((status = 200, body = RentalAgreement), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn move_date(
    State(app): State<App>,
    caller: Caller,
    Path((id, date)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Sent<RentalMove>,
) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    caller.person()?;
    let Json(body) = body?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/rental-agreements/{id}/dates/{date}/move"));
    let (tx, actor) = (&mut change.tx, By::of(&caller));
    let its = held(tx, &caller, &headers, id).await?;
    its.lives()?;
    let was = One::read(tx, id, date).await?;
    let wanted = NewRentalDate { space_id: body.space_id, starts_local: body.starts_local, minutes: body.minutes };
    let slots = look(tx, &actor, &its.site, &[wanted], was.hold_id).await?;
    all_free(&slots)?;
    let to = &slots[0];
    if (to.space, to.stay.starts, to.stay.ends) == (was.space_id, was.starts_at, was.ends_at) {
        return Err(Error::invalid("starts_local", "This is where the date is already."));
    }
    sqlx::query("UPDATE bookings.space_hold SET space_id = $2, starts_at = $3, ends_at = $4, setup_minutes = $5, turnover_minutes = $6, version = version + 1 WHERE id = $1")
        .bind(was.hold_id)
        .bind(to.space)
        .bind(to.stay.starts)
        .bind(to.stay.ends)
        .bind(to.stay.setup)
        .bind(to.stay.turnover)
        .execute(&mut **tx)
        .await
        .said()?;
    sqlx::query("UPDATE rentals.date SET space_id = $2, starts_at = $3, ends_at = $4, by_hand = true, updated_at = now() WHERE id = $1")
        .bind(date)
        .bind(to.space)
        .bind(to.stay.starts)
        .bind(to.stay.ends)
        .execute(&mut **tx)
        .await?;
    // A hold ends at the latest when the first date begins.
    sqlx::query("UPDATE rentals.agreement SET held_until = least(held_until, $2) WHERE id = $1 AND state = 'held'")
        .bind(id)
        .bind(to.stay.starts)
        .execute(&mut **tx)
        .await?;
    let now = One::read(tx, id, date).await?;
    let more = json!({ "date_id": date, "was": was.at(), "now": now.at(), "tell": body.tell.unwrap_or(true) });
    let answer = its.say(tx, &actor, id, "rental.moved", Some(was.says(&its.site)), now.says(&its.site), more).await?;
    change.finish(&app, answer).await
}

/// Cancel one date of a rental. Needs `If-Match` with the version of the rental. Its space is free at once. With the last date the rental is cancelled. Only a person can do this.
#[utoipa::path(post, path = "/v1/rental-agreements/{id}/dates/{date}/cancel", operation_id = "cancelRentalDate", tag = "Schedule",
    params(("id" = Uuid, Path), ("date" = Uuid, Path), ("If-Match" = String, Header)), request_body = RentalCancel,
    responses((status = 200, body = RentalAgreement), (status = 404, body = Problem), (status = 409, body = Problem), (status = 412, body = Problem), (status = 422, body = Problem)))]
pub async fn cancel_date(
    State(app): State<App>,
    caller: Caller,
    Path((id, date)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Sent<RentalCancel>,
) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    caller.person()?;
    let Json(body) = body?;
    let reason = filled("reason", &body.reason)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/rental-agreements/{id}/dates/{date}/cancel"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let its = held(tx, &caller, &headers, id).await?;
    its.lives()?;
    let was = One::read(tx, id, date).await?;
    let_dates_go(tx, &[date], body.state(), &reason).await?;
    let (left,): (bool,) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM rentals.date WHERE agreement_id = $1 AND state = 'kept')").bind(id).fetch_one(&mut **tx).await?;
    if !left {
        ends(tx, id, "cancelled", &reason).await?;
    }
    let after = json!({ "reason": reason, "by_club": body.by_club });
    let more = json!({ "date_id": date, "was": was.at(), "by_club": body.by_club, "tell": body.tell.unwrap_or(true) });
    let answer = its.say(tx, &actor, id, "rental.date_cancelled", Some(was.says(&its.site)), after, more).await?;
    change.finish(&app, answer).await
}

/// Lets go of the spaces of holds that ended at a club. The caller holds its schedule. One that somebody is changing right now is
/// left to them, and so is `except`.
pub async fn let_ended_go(tx: &mut PgConnection, club: Uuid, except: Option<Uuid>) -> Result<()> {
    let over: Vec<(Uuid, i32, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, version, person_id FROM rentals.agreement WHERE club_id = $1 AND state = 'held' AND held_until <= now() AND id IS DISTINCT FROM $2
         ORDER BY id FOR UPDATE SKIP LOCKED",
    )
    .bind(club)
    .bind(except)
    .fetch_all(&mut *tx)
    .await?;
    let actor = By::from(json!({ "kind": "system", "name": "Harbor" }));
    for (id, version, person) in over {
        let dates: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM rentals.date WHERE agreement_id = $1 AND state = 'kept' ORDER BY id").bind(id).fetch_all(&mut *tx).await?;
        let_dates_go(tx, &dates, "cancelled", "The hold ended.").await?;
        ends(tx, id, "ended", "The hold ended.").await?;
        sqlx::query("UPDATE rentals.agreement SET version = $2, updated_at = now() WHERE id = $1").bind(id).bind(version + 1).execute(&mut *tx).await?;
        audit(tx, &actor, "rental.hold_ended", ("rental_agreement", id), person, None, Some(json!({ "dates": dates.len() }))).await?;
        event(tx, &actor, "rental.hold_ended", ("rental_agreement", id), version + 1, json!({ "club_id": club, "dates": dates })).await?;
    }
    Ok(())
}

/// The same at every club that has one, each saved on its own.
pub async fn follow(app: &App) -> Result<()> {
    let clubs: Vec<Uuid> = sqlx::query_scalar("SELECT DISTINCT club_id FROM rentals.agreement WHERE state = 'held' AND held_until <= now() ORDER BY 1")
        .fetch_all(&app.pool)
        .await?;
    for club in clubs {
        let mut tx = app.pool.begin().await?;
        take_schedule(&mut tx, club, None).await?;
        tx.commit().await?;
    }
    ending_soon(app).await
}

/// Says once for each hold that it ends soon. One that is being changed right now is looked at the next time.
async fn ending_soon(app: &App) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let soon: Vec<(Uuid, i32, Uuid)> = sqlx::query_as(
        "UPDATE rentals.agreement SET hold_told_at = now() WHERE id IN (SELECT id FROM rentals.agreement WHERE state = 'held' AND hold_told_at IS NULL AND held_until > now()
           AND held_until <= now() + make_interval(hours => $1) ORDER BY id LIMIT 500 FOR UPDATE SKIP LOCKED) RETURNING id, version, club_id",
    )
    .bind(SOON as i32)
    .fetch_all(&mut *tx)
    .await?;
    let actor = By::from(json!({ "kind": "system", "name": "Harbor" }));
    for (id, version, club) in soon {
        event(&mut tx, &actor, "rental.hold_ends_soon", ("rental_agreement", id), version, json!({ "club_id": club })).await?;
    }
    tx.commit().await?;
    Ok(())
}
