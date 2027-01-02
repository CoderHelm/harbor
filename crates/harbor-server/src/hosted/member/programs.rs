//! Programs with a price as a member finds and buys them, for themselves or for a child.
//!
//! A place is sold by the same steps as at the desk. What a member may do is decided here and there, never by the page.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use crate::app::App;
use crate::billing::places::{self, PlaceQuote, Seller};
use crate::billing::settings;
use crate::change::{self, Answer, Begin};
use crate::developer::door::Member;
use crate::developer::me::{acts_for, may};
use crate::developer::public::club_today;
use crate::error::{Error, Result};
use crate::schedule::programs::{self, Meets, NewEnrolment, Offering, ProgramPart};
use crate::schedule::{By, offers};

/// A program, without anything written for staff.
#[derive(Serialize)]
pub struct Program {
    id: Uuid,
    club_id: Uuid,
    name: String,
    activity: String,
    about: Option<String>,
    starts_on: NaiveDate,
    ends_on: NaiveDate,
    min_age: Option<i32>,
    max_age: Option<i32>,
    /// `open`, `waitlist` or `full`.
    state: &'static str,
    places_left: i32,
    /// Whoever finds it or a part of it full can join the waitlist.
    can_wait: bool,
    /// As the club writes its prices.
    price_minor: i64,
    currency: String,
    tax_included: bool,
    /// Tax comes on top of this price.
    tax_added: bool,
    parts: Vec<Part>,
    meets: Vec<Met>,
}

#[derive(Serialize)]
struct Part {
    id: Uuid,
    name: String,
    choice: Option<String>,
    starts_on: Option<NaiveDate>,
    ends_on: Option<NaiveDate>,
    full: bool,
}

#[derive(Serialize)]
struct Met {
    weekdays: Vec<i32>,
    at_time: String,
    minutes: i32,
    part_id: Option<Uuid>,
}

impl From<&ProgramPart> for Part {
    fn from(p: &ProgramPart) -> Self {
        let full = p.capacity.is_some_and(|c| p.taken + p.kept >= c);
        Self { id: p.id, name: p.name.clone(), choice: p.choice.clone(), starts_on: p.starts_on, ends_on: p.ends_on, full }
    }
}

impl From<&Meets> for Met {
    fn from(m: &Meets) -> Self {
        Self { weekdays: m.weekdays.clone(), at_time: m.at_time.clone(), minutes: m.minutes, part_id: m.part_id }
    }
}

/// A program in the list.
#[derive(Serialize)]
pub struct Listed {
    #[serde(flatten)]
    program: Program,
    /// Somebody of the family who has no place in it and waits for none could still join. Empty where none of them has or waits for one.
    more: Option<bool>,
}

/// A program with whom it could be for.
#[derive(Serialize)]
pub struct Whole {
    #[serde(flatten)]
    program: Program,
    people: Vec<For>,
}

/// The member, or a child they may book for. Nobody else is ever named.
#[derive(Serialize)]
struct For {
    person_id: Uuid,
    /// Why they can't get a place now.
    why: Option<String>,
    /// The place they have, or wait for.
    place_id: Option<Uuid>,
    /// `enrolled` or `waiting`.
    place: Option<String>,
}

async fn seen(db: &mut PgConnection, o: &Offering) -> Result<Program> {
    // Asked for by `for_sale` and `one`, so it is there.
    let price = o.price.as_ref().ok_or_else(|| Error::not_found("program"))?;
    let club = settings::club(db, o.club_id).await?;
    let (starts_on, ends_on) = programs::dates(o, &programs::season(db, o.season_id).await?);
    let free = o.taken + o.kept < o.capacity && !programs::passed_over(db, o, None).await?;
    Ok(Program {
        id: o.id,
        club_id: o.club_id,
        name: o.name.clone(),
        activity: o.activity.clone(),
        about: o.description.clone(),
        starts_on,
        ends_on,
        min_age: o.min_age,
        max_age: o.max_age,
        state: match () {
            () if free => "open",
            () if o.waiting < o.waitlist_size => "waitlist",
            () => "full",
        },
        can_wait: o.waiting < o.waitlist_size,
        places_left: if free { o.capacity - o.taken - o.kept } else { 0 },
        price_minor: price.amount_minor,
        currency: price.currency.clone(),
        tax_included: club.settings.prices_include_tax,
        tax_added: places::adds_tax(db, &club, price).await?,
        parts: o.parts.iter().map(Into::into).collect(),
        meets: o.meets.iter().map(Into::into).collect(),
    })
}

/// A program a member can look at: published and with a price. Every other one is not there.
async fn one(db: &mut PgConnection, me: &Member, id: Uuid) -> Result<Offering> {
    let o = programs::offering(db, id).await?;
    let (_, today) = club_today(db, &me.site, o.club_id).await?;
    programs::for_sale(db, o.club_id, today).await?.into_iter().find(|x| x.id == id).ok_or_else(|| Error::not_found("program"))
}

#[derive(Deserialize)]
pub struct Find {
    club_id: Uuid,
}

/// The programs of a club that can be bought.
pub async fn list(State(app): State<App>, me: Member, Query(q): Query<Find>) -> Result<Json<Vec<Listed>>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let (_, today) = club_today(&mut db, &me.site, q.club_id).await?;
    let mut all = Vec::new();
    for o in programs::for_sale(&mut db, q.club_id, today).await? {
        let program = seen(&mut db, &o).await?;
        let more = if family_in(&mut db, &me, o.id).await? {
            let people = whom(&mut db, &me, &o).await?;
            Some(program.state != "full" && people.iter().any(|p| p.place.is_none() && p.why.is_none()))
        } else {
            None
        };
        all.push(Listed { program, more });
    }
    Ok(Json(all))
}

/// Whether the member or a child they may book for has a place in it or waits for one.
async fn family_in(db: &mut PgConnection, me: &Member, program: Uuid) -> Result<bool> {
    let people = acts_for(db, me, "book_for").await?;
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM bookings.enrolment WHERE offering_id = $1 AND person_id = ANY($2) AND state IN ('enrolled', 'waiting'))",
    )
    .bind(program)
    .bind(people)
    .fetch_one(db)
    .await?)
}

/// The member and the children they may book for, each with the place they have or why they can't get one.
async fn whom(db: &mut PgConnection, me: &Member, o: &Offering) -> Result<Vec<For>> {
    let season = programs::season(db, o.season_id).await?;
    let pays = acts_for(db, me, "pay_for").await?;
    let mut people = Vec::new();
    for person_id in acts_for(db, me, "book_for").await? {
        let has: Option<(Uuid, String)> =
            sqlx::query_as("SELECT id, state FROM bookings.enrolment WHERE offering_id = $1 AND person_id = $2 AND state IN ('enrolled', 'waiting')")
                .bind(o.id)
                .bind(person_id)
                .fetch_optional(&mut *db)
                .await?;
        let why = match &has {
            Some(_) => None,
            None if !pays.contains(&person_id) => Some("Someone else pays for them. Please see the front desk.".into()),
            None => programs::why_not(db, o, &season, person_id).await?,
        };
        let (place_id, place) = has.unzip();
        people.push(For { person_id, why, place_id, place });
    }
    Ok(people)
}

pub async fn read(State(app): State<App>, me: Member, Path(id): Path<Uuid>) -> Result<Json<Whole>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let o = one(&mut db, &me, id).await?;
    let people = whom(&mut db, &me, &o).await?;
    Ok(Json(Whole { program: seen(&mut db, &o).await?, people }))
}

#[derive(Deserialize)]
pub struct Who {
    person_id: Uuid,
}

#[derive(Serialize)]
pub struct Quote {
    #[serde(flatten)]
    quote: PlaceQuote,
    /// What happens to the money when the place is given up.
    given_up: &'static str,
}

/// Only for somebody the member may book and pay for.
async fn both(db: &mut PgConnection, me: &Member, person: Uuid) -> Result<()> {
    may(db, me, person, "book_for").await?;
    may(db, me, person, "pay_for").await
}

pub async fn quote(State(app): State<App>, me: Member, Path(id): Path<Uuid>, Query(q): Query<Who>) -> Result<Json<Quote>> {
    me.asks("billing")?;
    let mut db = app.pool.acquire().await?;
    both(&mut db, &me, q.person_id).await?;
    let o = one(&mut db, &me, id).await?;
    Ok(Json(Quote { quote: places::quote_for(&mut db, &o, q.person_id, &me).await?, given_up: places::GIVEN_UP }))
}

/// Nothing else is taken from a member: no reason, no other payer, and not that it is paid elsewhere.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Take {
    person_id: Uuid,
    #[serde(default)]
    part_ids: Vec<Uuid>,
    seen: Option<String>,
    #[serde(default)]
    agreed: bool,
    #[serde(default)]
    or_wait: bool,
}

/// Takes a place and makes its bill, or joins the waitlist. What is on the bill is paid after that.
pub async fn take(State(app): State<App>, me: Member, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<Take>) -> Result<Answer> {
    me.asks("bookings")?;
    me.asks("billing")?;
    // Asked before the change begins too, since a repeat is answered with what was kept.
    both(&mut *app.pool.acquire().await?, &me, body.person_id).await?;
    let mut change = match change::begin_for(&app, me.key(), &headers, &body, &format!("POST /v1/demo/me/programs/{id}/places")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    both(tx, &me, body.person_id).await?;
    one(tx, &me, id).await?;
    let n = NewEnrolment {
        person_id: body.person_id,
        booked_by_id: Some(me.id),
        part_ids: body.part_ids,
        or_wait: body.or_wait,
        payer_id: Some(me.id),
        seen: body.seen,
        agreed: body.agreed,
        ..NewEnrolment::default()
    };
    let made = programs::take(&app, tx, Seller::Member(&me), id, &n).await?;
    let place = of(tx, &me, &[body.person_id], Some(made.id)).await?.pop().ok_or_else(|| Error::not_found("place"))?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &place)?).await
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    program_id: Uuid,
    person_id: Uuid,
    state: String,
    name: String,
    club_id: Uuid,
    time_zone: String,
    part_ids: Vec<Uuid>,
    first_on: NaiveDate,
    last_on: NaiveDate,
    in_line: Option<i32>,
    ended_at: Option<DateTime<Utc>>,
    invoice_id: Option<Uuid>,
    total_minor: Option<i64>,
    open_minor: Option<i64>,
    credited_minor: Option<i64>,
    currency: Option<String>,
    /// `waits`, `kept`, `taken_off` or `changed`.
    decided: Option<String>,
}

/// A place in a program that was bought, or one that somebody waits for.
#[derive(Serialize)]
pub struct Place {
    id: Uuid,
    program_id: Uuid,
    person_id: Uuid,
    /// `held`, `waiting` or `ended`.
    state: &'static str,
    name: String,
    club_id: Uuid,
    time_zone: String,
    first_on: NaiveDate,
    last_on: NaiveDate,
    /// The parts they have or wait for.
    part_ids: Vec<Uuid>,
    /// Where they stand on the waitlist.
    in_line: Option<i32>,
    /// A place came free and is kept for them, so they can take it.
    free: bool,
    /// Until when it is kept. Empty while the message about it has not gone out.
    kept_until: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
    /// Only for whoever pays it.
    bill: Option<Bill>,
}

#[derive(Serialize)]
struct Bill {
    id: Uuid,
    total_minor: i64,
    open_minor: i64,
    /// What the club took off.
    off_minor: i64,
    currency: String,
    /// Once the place has ended: `waits` until the club has decided, then `kept` or `taken_off`.
    decided: Option<String>,
}

async fn of(db: &mut PgConnection, me: &Member, people: &[Uuid], only: Option<Uuid>) -> Result<Vec<Place>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT e.id, e.offering_id AS program_id, e.person_id, e.state, o.name, n.club_id, c.time_zone, ARRAY(SELECT part_id FROM bookings.enrolment_part WHERE enrolment_id = e.id) AS part_ids,
           coalesce(p.first_on, n.starts_on) AS first_on, coalesce(p.last_on, n.ends_on) AS last_on,
           CASE WHEN e.state = 'waiting' THEN (SELECT count(*)::int FROM bookings.enrolment w WHERE w.offering_id = e.offering_id AND w.state = 'waiting'
             AND (w.waiting_since, w.id) <= (e.waiting_since, e.id)) END AS in_line,
           CASE WHEN e.state = 'cancelled' THEN coalesce(x.ended_at, e.updated_at) END AS ended_at,
           i.id AS invoice_id, i.total_minor, i.open_minor, i.credited_minor, i.currency::text AS currency, CASE WHEN x.place_id IS NOT NULL THEN coalesce(x.decided, 'waits') END AS decided
         FROM bookings.enrolment e JOIN bookings.offering o ON o.id = e.offering_id JOIN bookings.season n ON n.id = o.season_id JOIN platform.club c ON c.id = n.club_id
         LEFT JOIN billing.place p ON p.enrolment_id = e.id LEFT JOIN billing.place_end x ON x.place_id = p.id
         LEFT JOIN billing.invoice_standing i ON i.id = p.invoice_id AND EXISTS (SELECT 1 FROM billing.account a WHERE a.id = p.account_id AND a.person_id = $2)
         WHERE e.person_id = ANY($1) AND ($3::uuid IS NULL OR e.id = $3) AND (p.id IS NOT NULL OR e.state = 'waiting' AND o.money = 'here')
           AND ($3::uuid IS NOT NULL OR CASE WHEN e.state = 'cancelled' THEN e.updated_at > now() - interval '1 year' ELSE coalesce(p.last_on, n.ends_on) >= platform.today(n.club_id) END)
         ORDER BY e.state = 'cancelled', first_on, e.id LIMIT 100",
    )
    .bind(people)
    .bind(me.id)
    .bind(only)
    .fetch_all(&mut *db)
    .await?;
    let mut all = Vec::new();
    for r in rows {
        let kept = if r.state == "waiting" {
            let o = programs::offering(db, r.program_id).await?;
            offers::of(db, &o, r.id).await?.filter(offers::Open::stands)
        } else {
            None
        };
        let bill = match (r.invoice_id, r.total_minor, r.open_minor, r.credited_minor, r.currency) {
            (Some(id), Some(total_minor), Some(open_minor), Some(off_minor), Some(currency)) => {
                Some(Bill { id, total_minor, open_minor, off_minor, currency, decided: r.decided })
            }
            _ => None,
        };
        all.push(Place {
            id: r.id,
            program_id: r.program_id,
            person_id: r.person_id,
            state: match r.state.as_str() {
                "enrolled" => "held",
                "waiting" => "waiting",
                _ => "ended",
            },
            name: r.name,
            club_id: r.club_id,
            time_zone: r.time_zone,
            first_on: r.first_on,
            last_on: r.last_on,
            part_ids: r.part_ids,
            in_line: r.in_line,
            free: kept.is_some(),
            kept_until: kept.and_then(|f| f.offer.kept_until),
            ended_at: r.ended_at,
            bill,
        });
    }
    Ok(all)
}

/// The places of the member and of the children they may book for.
pub async fn places(State(app): State<App>, me: Member) -> Result<Json<Vec<Place>>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let people = acts_for(&mut db, &me, "book_for").await?;
    Ok(Json(of(&mut db, &me, &people, None).await?))
}

/// Leaves the waitlist. Whoever has a place gives it up at the desk, where the money is decided with it.
pub async fn leave(State(app): State<App>, me: Member, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    me.asks("bookings")?;
    let mut change = match change::begin_for(&app, me.key(), &headers, &id, "DELETE /v1/demo/me/places").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let person: Option<Uuid> = sqlx::query_scalar("SELECT person_id FROM bookings.enrolment WHERE id = $1").bind(id).fetch_optional(&mut **tx).await?;
    let none = || Error::not_found("place");
    let person = person.ok_or_else(none)?;
    if !acts_for(tx, &me, "book_for").await?.contains(&person) {
        return Err(none());
    }
    programs::leave_waitlist(tx, &By::from(me.actor()), id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &serde_json::json!({ "id": id, "state": "left" }))?).await
}
