//! A place that came free in a program with a price, kept for the next in line.
//!
//! Nobody moves up by itself where a place costs money, since nobody agreed to pay yet. They are told, and the place is theirs for a day
//! from then on. Whoever makes or ends an offer holds the program, so one place is offered once. Nothing here bills anybody.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Days, Duration, NaiveDate, NaiveTime, Utc};
use harbor_core::zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::programs::{self, Ends, Enrolment, Offering, Season};
use super::{By, begin, filled, site, time};
use crate::access;
use crate::app::App;
use crate::auth::Caller;
use crate::change::{self, Answer, audit};
use crate::error::{Error, Problem, Result, Sent};
use crate::messages::{self, prepare};

/// How long a place is kept, from the moment they were told.
const KEPT_HOURS: i64 = 24;
/// With less time than this nothing is offered by itself, and the desk decides.
const LEAST_HOURS: i64 = 2;

/// A place that is kept for somebody on the waitlist.
#[derive(Serialize, ToSchema, Clone, Debug)]
pub struct Offer {
    pub made_at: DateTime<Utc>,
    /// Until when it is kept. Empty while the message about it waits to go out, because the day they have begins when it does.
    pub kept_until: Option<DateTime<Utc>>,
    /// The same on the clock of the club, such as `2030-01-31T18:00`.
    pub kept_until_local: Option<String>,
    /// The message about it could not be sent or came back, so somebody should call them.
    pub not_told: bool,
    /// Whom to call when they could not be told. Only for whoever may see the phone numbers of that person.
    pub call: Option<ToCall>,
    /// Who hears about it when the place goes to the next person: `them`, `other` for whoever books for them, or `nobody` when no message
    /// can go. Only in the list of a program.
    pub tells: Option<String>,
    /// What happens to the place then: `offered` to the next person, `desk` when somebody waits who could join and it is too close to the
    /// start to offer it, or `free` for everybody when nobody else waits who can join. Only in the list of a program.
    pub next: Option<String>,
}

/// Somebody to call about a place.
#[derive(Serialize, ToSchema, Clone, Debug)]
pub struct ToCall {
    pub person_id: Uuid,
    pub name: String,
    /// Empty when there is no number on file, neither theirs nor of anybody who books for them.
    pub phone: Option<String>,
}

pub struct Open {
    pub id: Uuid,
    pub enrolment_id: Uuid,
    pub person_id: Uuid,
    pub name: String,
    pub part_ids: Vec<Uuid>,
    pub offer: Offer,
    /// From then on the place can't be taken any more, whoever was told when.
    closes: DateTime<Utc>,
}

impl Open {
    fn over(&self, now: DateTime<Utc>) -> bool {
        self.closes <= now || self.offer.kept_until.is_some_and(|at| at <= now)
    }
    /// Whether they can still take it. One whose day is over can, until it has gone to the next.
    pub fn stands(&self) -> bool {
        self.closes > Utc::now()
    }
    /// `until 15:00 on 2030-01-31`, for staff.
    pub fn until(&self) -> String {
        match self.offer.kept_until_local.as_deref().and_then(|t| t.split_once('T')) {
            Some((day, at)) => format!(" until {at} on {day}"),
            None => String::new(),
        }
    }
}

/// When a program begins for somebody with these parts: with its first class, and without one that day or any at all, with the day itself.
/// One that can be joined at any time has no such moment, so it is the end of its last day.
fn closing(zone: Zone, o: &Offering, season: &Season, parts: &[Uuid], first_class: Option<DateTime<Utc>>) -> DateTime<Utc> {
    let days = (programs::first_day(o, season, parts), programs::last_day(o, season, parts));
    shuts(zone, o.timing == "fixed", days, first_class)
}

fn shuts(zone: Zone, fixed: bool, (first, last): (NaiveDate, NaiveDate), first_class: Option<DateTime<Utc>>) -> DateTime<Utc> {
    let midnight = |d: NaiveDate| time::moment(zone, d.and_time(NaiveTime::MIN));
    if !fixed {
        return midnight(last + Days::new(1));
    }
    first_class.unwrap_or_else(|| midnight(first)).min(midnight(first + Days::new(1)))
}

/// The first class of each enrollment `e`.
const FIRST_CLASS: &str = "(SELECT min(s.starts_at) FROM bookings.session s WHERE s.offering_id = e.offering_id AND s.state <> 'cancelled'
     AND (s.part_id IS NULL OR EXISTS (SELECT 1 FROM bookings.enrolment_part x WHERE x.enrolment_id = e.id AND x.part_id = s.part_id)))";
const PARTS: &str = "ARRAY(SELECT x.part_id FROM bookings.enrolment_part x WHERE x.enrolment_id = e.id ORDER BY x.part_id)";

/// The places of a program that are kept for somebody now.
pub async fn open(db: &mut PgConnection, o: &Offering) -> Result<Vec<Open>> {
    #[derive(FromRow)]
    struct Row {
        id: Uuid,
        enrolment_id: Uuid,
        person_id: Uuid,
        name: String,
        made_at: DateTime<Utc>,
        told_at: Option<DateTime<Utc>>,
        reached: bool,
        part_ids: Vec<Uuid>,
        first_class: Option<DateTime<Utc>>,
    }
    if o.kept == 0 {
        return Ok(Vec::new());
    }
    let rows: Vec<Row> = sqlx::query_as(crate::db::fixed(format!(
        "SELECT f.id, f.enrolment_id, e.person_id, p.first_name || ' ' || p.last_name AS name, f.made_at, f.told_at,
           EXISTS (SELECT 1 FROM messages.message m WHERE m.event_id = f.event_id AND m.state IN ('sent', 'would_send')) AS reached, {PARTS} AS part_ids, {FIRST_CLASS} AS first_class
         FROM bookings.offer f JOIN bookings.enrolment e ON e.id = f.enrolment_id JOIN people.person p ON p.id = e.person_id
         WHERE f.offering_id = $1 AND f.ended_at IS NULL ORDER BY e.waiting_since, e.id"
    )))
    .bind(o.id)
    .fetch_all(&mut *db)
    .await?;
    let season = programs::season(db, o.season_id).await?;
    let zone = site(db, o.club_id).await?.zone;
    Ok(rows
        .into_iter()
        .map(|r| {
            let closes = closing(zone, o, &season, &r.part_ids, r.first_class);
            let kept_until = r.told_at.map(|t| (t + Duration::hours(KEPT_HOURS)).min(closes));
            let offer = Offer {
                made_at: r.made_at,
                kept_until,
                kept_until_local: kept_until.map(|t| time::write(zone, t)),
                not_told: r.told_at.is_some() && !r.reached,
                call: None,
                tells: None,
                next: None,
            };
            Open { id: r.id, enrolment_id: r.enrolment_id, person_id: r.person_id, name: r.name, part_ids: r.part_ids, offer, closes }
        })
        .collect())
}

/// The place kept for one enrollment, if there is one.
pub async fn of(db: &mut PgConnection, o: &Offering, enrolment: Uuid) -> Result<Option<Open>> {
    Ok(open(db, o).await?.into_iter().find(|f| f.enrolment_id == enrolment))
}

/// The moment from which an offered place can't be taken any more, for the message about it.
pub async fn closes(db: &mut PgConnection, enrolment: Uuid) -> Result<Option<DateTime<Utc>>> {
    let o: Option<Uuid> = sqlx::query_scalar("SELECT offering_id FROM bookings.enrolment WHERE id = $1").bind(enrolment).fetch_optional(&mut *db).await?;
    let Some(o) = o else { return Ok(None) };
    let o = programs::offering(db, o).await?;
    Ok(of(db, &o, enrolment).await?.map(|f| f.closes))
}

/// Somebody on the waitlist.
#[derive(FromRow)]
pub struct Waits {
    pub id: Uuid,
    pub person_id: Uuid,
    pub version: i32,
    pub reason: Option<String>,
    pub part_ids: Vec<Uuid>,
    /// A place is kept for them already.
    pub offered: bool,
    first_class: Option<DateTime<Utc>>,
}

/// Everybody who waits for a place in a program, in the order of the line.
pub async fn line(db: &mut PgConnection, offering: Uuid) -> Result<Vec<Waits>> {
    Ok(sqlx::query_as(crate::db::fixed(format!(
        "SELECT e.id, e.person_id, e.version, e.reason, {PARTS} AS part_ids, EXISTS (SELECT 1 FROM bookings.offer f WHERE f.enrolment_id = e.id AND f.ended_at IS NULL) AS offered,
           {FIRST_CLASS} AS first_class
         FROM bookings.enrolment e WHERE e.offering_id = $1 AND e.state = 'waiting' ORDER BY e.waiting_since, e.id"
    )))
    .bind(offering)
    .fetch_all(db)
    .await?)
}

/// The places that are kept, with what staff need to know before they call somebody or give a place to the next.
pub(super) async fn for_staff(db: &mut PgConnection, caller: &Caller, o: &Offering, season: &Season) -> Result<Vec<Open>> {
    let mut kept = open(db, o).await?;
    if kept.is_empty() {
        return Ok(kept);
    }
    let club = access::Club::read(&mut *db, o.club_id).await?;
    let zone = site(db, o.club_id).await?.zone;
    // Whoever else waits and could join: with these parts, and whether there is still time to offer them a place.
    let mut others: Vec<(Vec<Uuid>, bool)> = Vec::new();
    for w in line(db, o.id).await?.into_iter().filter(|w| !w.offered) {
        if programs::may_join(db, o, season, &w).await? {
            let in_time = in_time(zone, o, season, &w);
            others.push((w.part_ids, in_time));
        }
    }
    for f in &mut kept {
        if f.offer.not_told {
            let (who, phone) = messages::booker(db, f.person_id, "sms", Some(&club)).await?;
            // A number is shown to whoever sees it on the page or the card of that person.
            f.offer.call = match access::at_desk(db, caller, who).await {
                Ok(person_id) => {
                    let name = sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM people.person WHERE id = $1")
                        .bind(person_id)
                        .fetch_one(&mut *db)
                        .await?;
                    Some(ToCall { person_id, name, phone })
                }
                Err(Error::Told(_)) => None,
                Err(e) => return Err(e),
            };
        }
        let tells = match prepare::heard(db, "course_offer_over", f.person_id, o.club_id).await? {
            Some(who) if who == f.person_id => "them",
            Some(_) => "other",
            None => "nobody",
        };
        let after = without(o, &f.part_ids);
        let mut fit = others.iter().filter(|(parts, _)| programs::no_room(&after, parts, false).is_none()).peekable();
        let next = if fit.peek().is_none() {
            "free"
        } else if o.price.is_some() && fit.any(|(_, in_time)| *in_time) {
            "offered"
        } else {
            "desk"
        };
        (f.offer.tells, f.offer.next) = (Some(tells.into()), Some(next.into()));
    }
    Ok(kept)
}

/// The program as it is once a place that is kept in these parts of it is not any more.
fn without(o: &Offering, parts: &[Uuid]) -> Offering {
    let mut o = o.clone();
    o.kept -= 1;
    for p in o.parts.iter_mut().filter(|p| parts.contains(&p.id)) {
        p.kept -= 1;
    }
    o
}

/// Whether there is enough time left to offer them a place without the desk.
fn in_time(zone: Zone, o: &Offering, season: &Season, w: &Waits) -> bool {
    closing(zone, o, season, &w.part_ids, w.first_class) - Utc::now() >= Duration::hours(LEAST_HOURS)
}

/// Offers each free place to the next in line who may still join. The caller holds the program.
pub(super) async fn make(tx: &mut PgConnection, actor: &By, id: Uuid) -> Result<()> {
    let o = programs::offering(tx, id).await?;
    // A quiet change copies what happened in another system, and moves nobody.
    if actor.quiet || o.price.is_none() || o.waiting <= o.kept || o.taken + o.kept >= o.capacity {
        return Ok(());
    }
    let season = programs::season(tx, o.season_id).await?;
    let zone = site(tx, o.club_id).await?.zone;
    for w in line(tx, id).await?.into_iter().filter(|w| !w.offered) {
        let o = programs::offering(tx, id).await?;
        if programs::no_room(&o, &w.part_ids, false).is_some() {
            continue;
        }
        if !in_time(zone, &o, &season, &w) || !programs::may_join(tx, &o, &season, &w).await? {
            continue;
        }
        let (offer, event) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query("INSERT INTO bookings.offer (id, enrolment_id, offering_id, event_id) VALUES ($1, $2, $3, $4)")
            .bind(offer)
            .bind(w.id)
            .bind(id)
            .bind(event)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE bookings.enrolment SET version = version + 1, updated_at = now() WHERE id = $1").bind(w.id).execute(&mut *tx).await?;
        let mut data = json!({ "offering_id": id, "person_id": w.person_id, "offer_id": offer });
        if !actor.tells {
            data["tell"] = json!(false);
        }
        change::event_as(tx, event, actor, "enrolment.offered", ("enrolment", w.id), w.version + 1, data).await?;
        audit(tx, actor, "enrolment.offered", ("enrolment", w.id), Some(w.person_id), None, Some(json!({ "name": o.name }))).await?;
    }
    Ok(())
}

/// Notes when people were told. The last message that went out counts, and nobody loses time by a message that is sent again later. Where
/// none can go out, the day begins once that is clear. A message that still waits or is being tried leaves it open.
async fn hear(db: &mut PgConnection, program: Option<Uuid>) -> Result<()> {
    sqlx::query(
        "UPDATE bookings.offer f SET told_at = x.at FROM (
           SELECT o.id, CASE WHEN m.went IS NOT NULL THEN greatest(o.told_at, m.went)
               WHEN o.told_at IS NOT NULL OR m.waits OR EXISTS (SELECT 1 FROM platform.outbox_event e WHERE e.id = o.event_id AND e.routed_at IS NULL) THEN o.told_at
               ELSE now() END AS at
             FROM bookings.offer o CROSS JOIN LATERAL (
               SELECT max(CASE g.state WHEN 'sent' THEN g.sent_at WHEN 'would_send' THEN g.created_at END) AS went,
                 coalesce(bool_or(g.state = 'sending' OR g.state IN ('waiting', 'kept') AND a.switched_on), false) AS waits
               FROM messages.message g LEFT JOIN messages.adapter a ON a.id = g.adapter_id WHERE g.event_id = o.event_id) m
             WHERE o.ended_at IS NULL AND ($1::uuid IS NULL OR o.offering_id = $1)) x
         WHERE x.id = f.id AND f.ended_at IS NULL AND x.at IS DISTINCT FROM f.told_at",
    )
    .bind(program)
    .execute(db)
    .await?;
    Ok(())
}

/// Programs with something to do: a place is kept in them, or one is free while somebody waits. Once a program has begun, the desk decides.
const TO_LOOK_AT: &str = "SELECT o.id FROM bookings.offering o JOIN bookings.season n ON n.id = o.season_id
   WHERE EXISTS (SELECT 1 FROM bookings.offer f WHERE f.offering_id = o.id AND f.ended_at IS NULL)
     OR (o.money = 'here' AND o.state = 'published' AND n.state = 'published' AND o.waiting > 0 AND o.taken < o.capacity AND n.ends_on >= platform.today(n.club_id)
       AND (o.timing = 'rolling' OR n.starts_on >= platform.today(n.club_id) OR EXISTS (SELECT 1 FROM bookings.offering_part p WHERE p.offering_id = o.id AND p.starts_on >= platform.today(n.club_id))))
   ORDER BY o.id";

/// Goes through every place that is kept, and every free one somebody waits for. Comes by often, and a late one shortens nobody's time.
/// Answers whether anything was offered or went on.
pub async fn look(app: &App) -> Result<bool> {
    hear(&mut *app.pool.acquire().await?, None).await?;
    let programs: Vec<Uuid> = sqlx::query_scalar(TO_LOOK_AT).fetch_all(&app.pool).await?;
    let mut changed = false;
    for id in programs {
        match Box::pin(one(app, id)).await {
            Ok(did) => changed |= did,
            Err(e) => tracing::error!(program = %id, error = %e, "the places that are kept in a program could not be looked at"),
        }
    }
    Ok(changed)
}

async fn one(app: &App, id: Uuid) -> Result<bool> {
    let seen = {
        let mut db = app.pool.acquire().await?;
        let o = programs::offering(&mut db, id).await?;
        let now = Utc::now();
        // Most often nothing is due, and then nobody is kept waiting for it.
        let kept = open(&mut db, &o).await?;
        o.money != "here" || (o.waiting > o.kept && o.taken + o.kept < o.capacity) || kept.iter().any(|f| f.over(now))
    };
    if !seen {
        return Ok(false);
    }
    let actor = By::from(json!({ "kind": "harbor", "name": "Harbor" }));
    let mut tx = app.pool.begin().await?;
    let o = programs::held(&mut tx, id).await?;
    let before = state(&mut tx, id).await?;
    hear(&mut tx, Some(id)).await?;
    let season = programs::season(&mut tx, o.season_id).await?;
    // While a program is not sold nobody could take the place, so nobody lets it pass either.
    let sold = o.money == "here" && o.price.is_some() && o.state == "published" && season.state == "published";
    let now = Utc::now();
    for f in open(&mut tx, &o).await?.into_iter().filter(|f| f.over(now)) {
        if f.offer.kept_until.is_none() {
            // Nobody could be told in time. They stay on the waitlist, and the desk decides.
            finish(&mut tx, f.id, "too_late").await?;
        } else if sold {
            finish(&mut tx, f.id, "let_pass").await?;
            let o = programs::offering(&mut tx, id).await?;
            let who = programs::enrolment(&mut tx, f.enrolment_id).await?;
            programs::end(&mut tx, &actor, &o, &who, &[], Ends::WentOn(None)).await?;
        }
    }
    programs::promote(&mut tx, &actor, id).await?;
    let changed = state(&mut tx, id).await? != before;
    tx.commit().await?;
    Ok(changed)
}

/// How many offers there were and are, and how many people wait and take part.
async fn state(db: &mut PgConnection, id: Uuid) -> Result<(i64, i64, i32, i32)> {
    Ok(sqlx::query_as(
        "SELECT (SELECT count(*) FROM bookings.offer WHERE offering_id = o.id), (SELECT count(*) FROM bookings.offer WHERE offering_id = o.id AND ended_at IS NULL), o.taken, o.waiting
         FROM bookings.offering o WHERE o.id = $1",
    )
    .bind(id)
    .fetch_one(db)
    .await?)
}

/// Where Harbor asks for no money any more, people move up by themselves and nothing is kept.
pub(super) async fn none_kept(tx: &mut PgConnection, program: Uuid) -> Result<()> {
    sqlx::query("UPDATE bookings.offer SET ended_at = now(), ended_how = 'no_price' WHERE offering_id = $1 AND ended_at IS NULL")
        .bind(program)
        .execute(tx)
        .await?;
    Ok(())
}

async fn finish(tx: &mut PgConnection, offer: Uuid, how: &str) -> Result<()> {
    sqlx::query("UPDATE bookings.offer SET ended_at = now(), ended_how = $2 WHERE id = $1 AND ended_at IS NULL").bind(offer).bind(how).execute(tx).await?;
    Ok(())
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct GiveOn {
    /// Such as what they said on the phone. Staff only.
    pub reason: String,
}

/// Give a place that is kept for somebody to the next in line at once. Whoever it was kept for goes off the waitlist and is told. Nobody is billed.
#[utoipa::path(post, path = "/v1/enrolments/{id}/offer/end", operation_id = "giveOfferOn", tag = "Programs", params(("id" = Uuid, Path)), request_body = GiveOn,
    responses((status = 200, body = Enrolment), (status = 409, description = "No place is kept for them", body = Problem), (status = 422, body = Problem)))]
pub async fn give_on(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<GiveOn>) -> Result<Answer> {
    caller.need_any(&["bookings.write"])?;
    let Json(body) = body?;
    let reason = filled("reason", &body.reason)?;
    let mut change = begin!(&app, &caller, &headers, &body, &format!("POST /v1/enrolments/{id}/offer/end"));
    let (tx, actor) = (&mut change.tx, By::from(caller.actor()));
    let program = programs::enrolment(tx, id).await?.offering_id;
    let o = programs::held(tx, program).await?;
    caller.need_of("bookings.write", o.club_id, "enrollment")?;
    let kept = of(tx, &o, id).await?.ok_or_else(|| Error::conflict("No place is kept for them now."))?;
    finish(tx, kept.id, "given_on").await?;
    let before = programs::enrolment(tx, id).await?;
    let after = programs::end(tx, &actor, &o, &before, &[], Ends::WentOn(Some(reason))).await?;
    let answer = Answer::new(StatusCode::OK, after.version, &after.seen_by(&caller, o.club_id))?;
    change.finish(&app, answer).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_begins_on_the_clock_of_its_club() {
        let day = |d: &str| d.parse::<NaiveDate>().unwrap();
        let at = |t: &str| t.parse::<DateTime<Utc>>().unwrap();
        let (new_york, madrid) = (time::zone("America/New_York").unwrap(), time::zone("Europe/Madrid").unwrap());
        // The clocks change on the first day, which is an hour shorter in spring.
        let spring = (day("2027-03-14"), day("2027-05-30"));
        assert_eq!(shuts(new_york, true, spring, None), at("2027-03-14T05:00:00Z"));
        assert_eq!(shuts(madrid, true, spring, None), at("2027-03-13T23:00:00Z"));
        // The first class counts, and no later than the end of the first day, because nobody joins a program that started the day before.
        assert_eq!(shuts(new_york, true, spring, Some(at("2027-03-14T20:00:00Z"))), at("2027-03-14T20:00:00Z"));
        assert_eq!(shuts(new_york, true, spring, Some(at("2027-03-17T20:00:00Z"))), at("2027-03-15T04:00:00Z"));
        // One that can be joined at any time goes on until its last day is over.
        assert_eq!(shuts(new_york, false, spring, Some(at("2027-03-14T20:00:00Z"))), at("2027-05-31T04:00:00Z"));
    }
}
