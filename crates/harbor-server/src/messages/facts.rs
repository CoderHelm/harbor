//! What there is to say about something that happened: who hears of it, and the words to fill in.
//! Health answers, whole card numbers and birth dates are never among them.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use harbor_core::paying::{Cause, Next};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::kinds::{self, About};
use super::text::Values;
use crate::access::Club;
use crate::documents::{home_club, long, price_in_words};
use crate::error::Result;
use crate::memberships::prices_of;

/// Something that happened, as a message sees it.
#[derive(Clone)]
pub struct Happened {
    pub id: Uuid,
    pub kind: String,
    pub occurred_at: DateTime<Utc>,
    pub subject_type: String,
    pub subject_id: Uuid,
    pub data: Value,
}
impl Happened {
    pub fn id_in(&self, name: &str) -> Option<Uuid> {
        self.data[name].as_str().and_then(|v| Uuid::try_parse(v).ok())
    }
    fn subject(&self, kind: &str, name: &str) -> Option<Uuid> {
        if self.subject_type == kind { Some(self.subject_id) } else { self.id_in(name) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum To {
    /// The person, or for a child whoever may sign for them.
    Person(Uuid),
    /// Someone Harbor knows only by an address.
    Address(String),
    Staff,
}

pub struct Facts {
    pub club: Option<Uuid>,
    pub to: To,
    /// Who it is about.
    pub about: Option<Uuid>,
    pub values: Values,
    pub links: HashMap<String, String>,
    /// What must still be so when it goes.
    pub holds: Option<Value>,
}
impl Facts {
    pub fn new(club: Option<Uuid>, to: To, about: Option<Uuid>) -> Self {
        Self { club, to, about, values: Values::new(), links: HashMap::new(), holds: None }
    }
    pub fn say(&mut self, word: &'static str, value: impl Into<Option<String>>) {
        if let Some(v) = value.into() {
            self.values.insert(word, v);
        }
    }
}

/// A sum the way it is read. Codes stand behind it where a sign would leave a doubt.
pub fn money(minor: i64, currency: &str) -> String {
    let sum = harbor_core::money::format(minor.abs(), currency);
    let minus = if minor < 0 { "-" } else { "" };
    match currency {
        "USD" => format!("{minus}${sum}"),
        "EUR" => format!("{minus}€{sum}"),
        "GBP" => format!("{minus}£{sum}"),
        _ => format!("{minus}{sum} {currency}"),
    }
}

/// How a day and a time are written in a country.
pub(super) fn written(country: &str) -> (&'static str, &'static str) {
    if ["US", "CA", "AU", "NZ", "PH", "IN"].contains(&country) { ("%B %-d", "%-I:%M %p") } else { ("%-d %B", "%H:%M") }
}

/// A day and a time on the club's clock.
pub(super) fn moment(club: &Club, country: &str, when: DateTime<Utc>) -> String {
    let (day, at) = written(country);
    club.clock(when).format(&format!("%A, {day} at {at}")).to_string()
}

/// What comes back every week, such as "every Monday and Wednesday at 6:00 PM in Studio 2 from January 13". `all` is in the order of time.
pub(super) fn every_week(club: &Club, country: &str, all: &[DateTime<Utc>], room: Option<String>) -> String {
    let Some(first) = all.first().map(|w| club.clock(*w)) else { return String::new() };
    let days: BTreeMap<u32, String> = all.iter().map(|w| club.clock(*w)).map(|w| (w.weekday().number_from_monday(), w.format("%A").to_string())).collect();
    let on = if days.len() == 7 { Some("day".into()) } else { names(days.into_values().collect()) };
    let (day, at) = written(country);
    let room = room.map(|r| format!(" in {r}")).unwrap_or_default();
    format!("every {} at {}{room} from {}", on.unwrap_or_default(), first.format(at), first.format(day))
}

/// Something a person typed. Mailboxes make a link of what looks like an address, so it no longer does.
pub fn tame(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut before = ' ';
    for c in name.chars() {
        if before == '.' && c.is_alphanumeric() {
            out.push(' ');
        }
        out.push(if c.is_control() || matches!(c, '/' | '\\' | '@' | '*') { ' ' } else { c });
        before = c;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) async fn first_name(db: &mut PgConnection, person: Uuid) -> Result<String> {
    let name: Option<(String,)> =
        sqlx::query_as("SELECT coalesce(preferred_name, first_name) FROM people.person WHERE id = $1").bind(person).fetch_optional(db).await?;
    Ok(tame(&name.unwrap_or_default().0))
}

/// Everything there is to say about it, or nothing when it is gone or concerns nobody.
pub async fn gather(db: &mut PgConnection, about: About, e: &Happened) -> Result<Option<Facts>> {
    match about {
        About::Person => person(db, e).await,
        About::Membership | About::Price => membership(db, e).await,
        About::Booking => booking(db, e).await,
        About::Course => course(db, e).await,
        About::Sale => sale(db, e).await,
        About::Guest => guest(db, e).await,
        About::Method => method(db, e).await,
        About::Staff | About::Day => staff(db, e).await,
        About::Rental => rental(db, e).await,
        About::Paper => crate::signing::facts(db, e).await,
        About::Payment => match e.kind.split('.').next() {
            Some("debt") => debt(db, e).await,
            Some("invoice") => parts(db, e).await,
            _ if e.subject_type == "run_item" => before(db, e).await,
            _ => payment(db, e).await,
        },
        // A text around others and a code are filled in by whoever sends them.
        // What coaches are told has more than one reader, each with classes of their own.
        About::Frame | About::Code | About::Cover | About::Classes => Ok(None),
    }
}

async fn person(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    let Some(id) = e.subject("person", "person_id") else { return Ok(None) };
    let known: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM people.person WHERE id = $1 AND status = 'active'").bind(id).fetch_optional(&mut *db).await?;
    if known.is_none() {
        return Ok(None);
    }
    let club = match e.id_in("club_id") {
        Some(c) => Some(c),
        None => home_club(db, id).await?,
    };
    Ok(Some(Facts::new(club, To::Person(id), Some(id))))
}

/// A membership is written about once, to the one who pays for it, however many it covers.
async fn membership(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    #[derive(FromRow)]
    struct Row {
        club_id: Uuid,
        payer: Option<Uuid>,
        plan: String,
        starts_on: NaiveDate,
        ends_on: Option<NaiveDate>,
        commitment_ends_on: Option<NaiveDate>,
        frozen_from: Option<NaiveDate>,
        frozen_until: Option<NaiveDate>,
        people: Vec<String>,
    }
    let Some(id) = e.subject("membership", "membership_id") else { return Ok(None) };
    let row: Option<Row> = sqlx::query_as(
        "WITH d AS (SELECT platform.today(m.club_id) AS today, m.id FROM memberships.membership m WHERE m.id = $1)
         SELECT m.club_id, a.person_id AS payer, pl.name AS plan, m.starts_on, m.ends_on, m.commitment_ends_on, f.starts_on AS frozen_from, f.ends_on AS frozen_until,
           ARRAY(SELECT coalesce(p.preferred_name, p.first_name) FROM memberships.membership_person mp JOIN people.person p ON p.id = mp.person_id
             WHERE mp.membership_id = m.id AND (mp.ends_on IS NULL OR mp.ends_on >= d.today) ORDER BY (mp.role = 'holder') DESC, p.birth_date, p.id) AS people
         FROM d JOIN memberships.membership m ON m.id = d.id JOIN catalog.plan pl ON pl.id = m.plan_id JOIN billing.account a ON a.id = m.account_id
         LEFT JOIN LATERAL (SELECT starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = m.id AND (ends_on IS NULL OR ends_on >= d.today) ORDER BY starts_on LIMIT 1) f ON true",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let Some(r) = row else { return Ok(None) };
    let Some(payer) = r.payer else { return Ok(None) };
    let mut f = Facts::new(Some(r.club_id), To::Person(payer), Some(payer));
    f.say("for_whom", names(r.people.iter().map(|n| tame(n)).collect()));
    f.say("plan", tame(&r.plan));
    let prices = Box::pin(prices_of(&mut *db, id)).await?;
    if prices.iter().any(|p| p.amount_minor > 0) {
        f.say("price", price_in_words(&prices, money));
    }
    f.say("starts_on", long(r.starts_on));
    f.say("ends_on", r.ends_on.map(long));
    f.say("commitment_ends_on", r.commitment_ends_on.map(long));
    f.say("frozen_from", r.frozen_from.map(long));
    f.say("frozen_until", r.frozen_until.map(long));
    f.say("old_price", prices.first().map(|p| money(p.amount_minor, &p.currency)));
    f.say("new_price", prices.get(1).map(|p| money(p.amount_minor, &p.currency)));
    f.say("changes_on", prices.get(1).map(|p| long(p.on)));
    Ok(Some(f))
}

pub fn names(all: Vec<String>) -> Option<String> {
    match all.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        [most @ .., last] => Some(format!("{} and {last}", most.join(", "))),
    }
}

async fn booking(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    #[derive(FromRow)]
    struct Row {
        person_id: Uuid,
        club_id: Uuid,
        country: String,
        name: String,
        room: Option<String>,
        note: Option<String>,
        cancel_reason: Option<String>,
        starts_at: DateTime<Utc>,
        free_until: DateTime<Utc>,
        coaches: Vec<String>,
    }
    let Some(id) = e.subject("booking", "booking_id") else { return Ok(None) };
    let row: Option<Row> = sqlx::query_as(
        "SELECT b.person_id, s.club_id, c.country::text AS country, coalesce(s.title, o.name, a.name) AS name, sp.name AS room, s.note, s.cancel_reason, s.starts_at,
           s.starts_at - make_interval(mins => r.cancel_minutes) AS free_until,
           ARRAY(SELECT i.name FROM bookings.session_staff st JOIN bookings.instructor i ON i.id = st.instructor_id WHERE st.session_id = s.id AND st.removed_at IS NULL AND st.role <> 'assistant' ORDER BY st.id) AS coaches
         FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN platform.club c ON c.id = s.club_id JOIN bookings.activity_at a ON a.id = s.activity_id AND a.club_id = s.club_id
         JOIN bookings.booking_rule r ON r.id = a.rule_id LEFT JOIN bookings.offering o ON o.id = s.offering_id LEFT JOIN bookings.space sp ON sp.id = s.space_id WHERE b.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let Some(r) = row else { return Ok(None) };
    // Nobody needs to hear about a class that is over.
    if r.starts_at <= Utc::now() {
        return Ok(None);
    }
    let club = Club::read(&mut *db, r.club_id).await?;
    let mut f = Facts::new(Some(r.club_id), To::Person(r.person_id), Some(r.person_id));
    f.say("for_whom", first_name(db, r.person_id).await?);
    f.say("class", tame(&r.name));
    f.say("starts", moment(&club, &r.country, r.starts_at));
    f.say("room", r.room.map(|n| tame(&n)));
    let old = &e.data["was"];
    f.say("old_starts", old["starts_at"].as_str().and_then(|t| t.parse().ok()).map(|t| moment(&club, &r.country, t)));
    if let Some(space) = old["space_id"].as_str().and_then(|s| s.parse::<Uuid>().ok()) {
        let name: Option<String> =
            sqlx::query_scalar("SELECT name FROM bookings.space WHERE id = $1 AND club_id = $2").bind(space).bind(r.club_id).fetch_optional(&mut *db).await?;
        f.say("old_room", name.map(|n| tame(&n)));
    }
    f.say("coach", names(r.coaches.iter().map(|n| tame(n)).collect()));
    f.say("note", r.note.map(|n| tame(&n)));
    f.say("reason", r.cancel_reason.map(|n| tame(&n)));
    f.say("cancel_by", (r.free_until > Utc::now()).then(|| moment(&club, &r.country, r.free_until)));
    f.holds = Some(json!({ "booking": id, "starts_at": r.starts_at, "reminder": e.kind == "booking.starts_soon" }));
    if e.kind == "booking.promoted" && !f.values.contains_key("cancel_by") {
        // A late place can still be given up until the class begins.
        f.say("cancel_by", moment(&club, &r.country, r.starts_at));
    }
    Ok(Some(f))
}

/// Dates named one by one in a message. The rest is counted.
const NAMED: usize = 12;

/// One date of a rental on a line.
fn rented(club: &Club, country: &str, starts: DateTime<Utc>, ends: DateTime<Utc>, space: &str) -> String {
    format!("{} to {}, {}", moment(club, country, starts), club.clock(ends).format(written(country).1), tame(space))
}

/// The answer to a request for a space.
async fn rental_answer(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    let row: Option<(Uuid, String, Uuid, String, DateTime<Utc>, DateTime<Utc>, String, Option<String>)> = sqlx::query_as(
        "SELECT s.club_id, c.country::text, r.person_id, r.purpose, r.starts_at, r.ends_at, s.name, r.answer
         FROM bookings.rental_request r JOIN bookings.space s ON s.id = r.space_id JOIN platform.club c ON c.id = s.club_id WHERE r.id = $1 AND r.starts_at > now()",
    )
    .bind(e.subject_id)
    .fetch_optional(&mut *db)
    .await?;
    let Some((club_id, country, person, purpose, starts, ends, space, answer)) = row else { return Ok(None) };
    let club = Club::read(db, club_id).await?;
    let mut f = Facts::new(Some(club_id), To::Person(person), Some(person));
    f.say("title", tame(&purpose));
    f.say("count", "1 date".to_string());
    f.say("dates", format!("- {}", rented(&club, &country, starts, ends, &space)));
    f.say("reason", answer.map(|a| tame(&a)));
    Ok(Some(f))
}

async fn rental(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    #[derive(FromRow)]
    struct Row {
        club_id: Uuid,
        country: String,
        title: String,
        number: i32,
        state: String,
        held_until: Option<DateTime<Utc>>,
        company: Option<String>,
        reader: Option<Uuid>,
    }
    if e.subject_type == "rental_request" {
        return rental_answer(db, e).await;
    }
    if e.subject_type != "rental_agreement" {
        return Ok(None);
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT r.club_id, c.country::text AS country, r.title, r.number, r.state, r.held_until, co.name AS company,
           CASE WHEN r.company_id IS NULL THEN r.person_id WHEN rentals.books_for(r.company_id, r.booked_by_id) THEN r.booked_by_id END AS reader
         FROM rentals.agreement r JOIN platform.club c ON c.id = r.club_id LEFT JOIN people.company co ON co.id = r.company_id WHERE r.id = $1",
    )
    .bind(e.subject_id)
    .fetch_optional(&mut *db)
    .await?;
    let Some(r) = row else { return Ok(None) };
    let Some(reader) = r.reader else { return Ok(None) };
    let wanted = match e.kind.as_str() {
        "rental.held" | "rental.hold_ends_soon" => "held",
        "rental.confirmed" => "confirmed",
        _ => "",
    };
    // What came after it says it all.
    if !wanted.is_empty() && r.state != wanted {
        return Ok(None);
    }
    let club = Club::read(&mut *db, r.club_id).await?;
    // The dates this is about: one, those that were given back, or all that are to come.
    let one = e.id_in("date_id");
    let gone: Option<Vec<Uuid>> = e.data["dates"].as_array().map(|a| a.iter().filter_map(|i| i.as_str()?.parse().ok()).collect());
    let dates: Vec<(DateTime<Utc>, DateTime<Utc>, String)> = sqlx::query_as(
        "SELECT d.starts_at, d.ends_at, s.name FROM rentals.date d JOIN bookings.space s ON s.id = d.space_id
         WHERE d.agreement_id = $1 AND d.starts_at > now() AND CASE WHEN $2::uuid IS NOT NULL THEN d.id = $2 AND (d.state = 'kept' OR $4) WHEN $3::uuid[] IS NOT NULL THEN d.id = ANY($3) ELSE d.state = 'kept' END
         ORDER BY d.starts_at, d.id",
    )
    .bind(e.subject_id)
    .bind(one)
    .bind(gone)
    .bind(e.kind == "rental.date_cancelled")
    .fetch_all(&mut *db)
    .await?;
    let day = written(&r.country).0;
    let line = |starts, ends, space: &str| rented(&club, &r.country, starts, ends, space);
    let Some(last) = dates.last() else { return Ok(None) };
    let mut lines: Vec<String> = dates.iter().take(NAMED).map(|(a, b, s)| format!("- {}", line(*a, *b, s))).collect();
    if dates.len() > NAMED {
        lines.push(format!("- And {} more, the last one on {}", dates.len() - NAMED, club.clock(last.0).format(day)));
    }
    let mut f = Facts::new(Some(r.club_id), To::Person(reader), Some(reader));
    f.say("title", tame(&r.title));
    f.say("number", r.number.to_string());
    f.say("renter", r.company.map(|n| tame(&n)));
    f.say("count", format!("{} {}", dates.len(), if dates.len() == 1 { "date" } else { "dates" }));
    f.say("dates", lines.join("\n"));
    let (others,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM rentals.date WHERE agreement_id = $1 AND state = 'kept' AND starts_at > now() AND id IS DISTINCT FROM $2)",
    )
    .bind(e.subject_id)
    .bind(one)
    .fetch_one(&mut *db)
    .await?;
    f.say("others", others.then(|| "Your other dates stay as they are.".to_string()));
    f.say("by_club", (e.data["by_club"] == true).then(|| "We had to cancel this and are sorry.".to_string()));
    f.say(
        "held_until",
        r.held_until.map(|at| {
            let local = club.clock(at);
            // The end of a day is midnight of the next one.
            if local.time() == chrono::NaiveTime::MIN {
                format!("the end of {}", (local - chrono::Duration::minutes(1)).format(&format!("%A, {day}")))
            } else {
                moment(&club, &r.country, at)
            }
        }),
    );
    let was = &e.data["was"];
    let at = |name: &str| was[name].as_str().and_then(|t| t.parse::<DateTime<Utc>>().ok());
    if let (Some(a), Some(b), Some(space)) = (at("starts_at"), at("ends_at"), was["space_id"].as_str().and_then(|s| s.parse::<Uuid>().ok())) {
        let space: Option<String> = sqlx::query_scalar("SELECT name FROM bookings.space WHERE id = $1").bind(space).fetch_optional(db).await?;
        f.say("old_date", line(a, b, &space.unwrap_or_default()));
    }
    if e.kind == "rental.hold_ends_soon" {
        f.holds = Some(json!({ "rental": e.subject_id, "held_until": r.held_until }));
    }
    Ok(Some(f))
}

async fn course(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    #[derive(FromRow)]
    struct Row {
        person_id: Uuid,
        club_id: Uuid,
        course: String,
        season: String,
        description: Option<String>,
        reason: Option<String>,
        starts_on: NaiveDate,
        ends_on: NaiveDate,
        parts: Vec<String>,
    }
    let Some(id) = e.subject("enrolment", "enrolment_id") else { return Ok(None) };
    let row: Option<Row> = sqlx::query_as(
        "SELECT e.person_id, n.club_id, o.name AS course, n.name AS season, o.description, e.reason, coalesce(greatest(e.starts_on, p.first), p.first, n.starts_on) AS starts_on, coalesce(p.last, n.ends_on) AS ends_on,
           coalesce(p.names, '{}') AS parts
         FROM bookings.enrolment e JOIN bookings.offering o ON o.id = e.offering_id JOIN bookings.season n ON n.id = o.season_id
         LEFT JOIN LATERAL (SELECT array_agg(op.name ORDER BY op.starts_on NULLS LAST, op.id) AS names, min(op.starts_on) AS first, max(op.ends_on) AS last FROM bookings.enrolment_part ep
           JOIN bookings.offering_part op ON op.id = ep.part_id WHERE ep.enrolment_id = e.id) p ON true WHERE e.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let Some(r) = row else { return Ok(None) };
    let club = Club::read(&mut *db, r.club_id).await?;
    if r.ends_on < club.today() {
        return Ok(None);
    }
    let mut f = Facts::new(Some(r.club_id), To::Person(r.person_id), Some(r.person_id));
    f.say("for_whom", first_name(db, r.person_id).await?);
    f.say("course", tame(&r.course));
    f.say("season", tame(&r.season));
    f.say("part", (!r.parts.is_empty()).then(|| r.parts.iter().map(|p| tame(p)).collect::<Vec<_>>().join(", ")));
    f.say("starts_on", long(r.starts_on));
    f.say("ends_on", long(r.ends_on));
    f.say("about_course", r.description.map(|d| tame(&d)));
    f.say("reason", r.reason.filter(|_| e.data["by_club"] == true).map(|d| tame(&d)));
    f.holds = Some(json!({ "enrolment": id, "reminder": e.kind == "enrolment.starts_soon" }));
    Ok(Some(f))
}

async fn sale(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    #[derive(FromRow)]
    struct Row {
        club_id: Uuid,
        person_id: Option<Uuid>,
        number: i64,
        kind: String,
        currency: String,
        tax_minor: i64,
        total_minor: i64,
        reason: Option<String>,
        sold_on: NaiveDate,
        items: Vec<String>,
        methods: Vec<String>,
    }
    let Some(id) = e.subject("sale", "sale_id") else { return Ok(None) };
    let row: Option<Row> = sqlx::query_as(
        "SELECT s.club_id, s.person_id, s.number, s.kind, s.currency::text AS currency, s.tax_minor, s.total_minor, s.reason, s.sold_on,
           ARRAY(SELECT CASE WHEN quantity > 1 THEN quantity || ' x ' ELSE '' END || name FROM desk.sale_line WHERE sale_id = s.id ORDER BY id) AS items,
           ARRAY(SELECT DISTINCT m.name FROM desk.sale_payment p JOIN desk.pay_method m ON m.code = p.method WHERE p.sale_id = s.id ORDER BY 1) AS methods
         FROM desk.sale s WHERE s.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let Some(r) = row else { return Ok(None) };
    let Some(person) = r.person_id else { return Ok(None) };
    let mut f = Facts::new(Some(r.club_id), To::Person(person), Some(person));
    f.say("number", r.number.to_string());
    f.say("items", (!r.items.is_empty()).then(|| r.items.iter().map(|i| tame(i)).collect::<Vec<_>>().join(", ")));
    f.say("amount", money(r.total_minor, &r.currency));
    f.say("tax", (r.tax_minor > 0).then(|| money(r.tax_minor, &r.currency)));
    f.say("method", (!r.methods.is_empty()).then(|| r.methods.join(" and ")));
    f.say("paid_on", long(r.sold_on));
    f.say("reason", r.reason.filter(|_| r.kind == "return").map(|t| tame(&t)));
    Ok(Some(f))
}

async fn guest(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    let Some(id) = e.subject("guest_pass", "guest_id") else { return Ok(None) };
    let row: Option<(Uuid, Option<Uuid>, String, Option<String>, NaiveDate)> = sqlx::query_as(
        "SELECT club_id, host_person_id, name, contact, valid_on FROM access.guest_pass WHERE id = $1 AND cancelled_at IS NULL AND used_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let Some((club, host, name, Some(contact), on)) = row else { return Ok(None) };
    let mut f = Facts::new(Some(club), To::Address(contact), None);
    let name = tame(&name);
    f.say("first_name", name.split_whitespace().next().map(Into::into));
    f.say("guest", name);
    if let Some(host) = host {
        f.say("host", first_name(db, host).await?);
    }
    f.say("comes_on", long(on));
    Ok(Some(f))
}

/// The card is named by what it is and its last four digits. No other detail of it is in a message.
async fn method(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    let Some(id) = e.subject("payment_method", "payment_method_id") else { return Ok(None) };
    let row: Option<(Uuid, Option<Uuid>, String, Option<String>, Option<NaiveDate>)> = sqlx::query_as(
        "SELECT a.club_id, a.person_id, m.kind, m.last_four, m.expires_on FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE m.id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    let Some((club, Some(person), kind, last_four, ends)) = row else { return Ok(None) };
    let mut f = Facts::new(Some(club), To::Person(person), Some(person));
    f.say("method", paid_by(&kind, last_four.as_deref()));
    f.say("runs_out", ends.map(|d| d.format("%B %Y").to_string()));
    Ok(Some(f))
}

/// What was paid with, in words, with the last four digits when they are known. No reference is in a message.
fn paid_by(how: &str, last_four: Option<&str>) -> String {
    let what = match how {
        "bank" => "bank account",
        "wire" => "bank transfer",
        other => other,
    };
    last_four.map_or_else(|| what.into(), |digits| format!("{what} ending in {digits}"))
}

/// A payment that arrived, is on its way, did not work or went back, for whoever pays.
async fn payment(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    #[derive(FromRow)]
    struct Row {
        club_id: Uuid,
        payer: Option<Uuid>,
        how: String,
        last_four: Option<String>,
        currency: String,
        amount: i64,
        paid_on: Option<NaiveDate>,
        items: Vec<String>,
        numbers: Vec<String>,
        next_try: Option<NaiveDate>,
        at_desk: bool,
        at_reader: bool,
        cause: Option<String>,
        who_paid: Option<String>,
    }
    let Some(id) = e.subject("payment", "payment_id") else { return Ok(None) };
    let row: Option<Row> = sqlx::query_as(
        "WITH d AS (SELECT p.id, p.club_id, p.account_id, p.method_id, p.invoice_id, p.run_item_id, p.terminal_id, p.how, p.currency, p.amount_minor, p.taken_minor, p.received_on,
             platform.today(c.id) AS today, platform.local(p.settled_at, c.zone_moments, c.zone_offsets)::date AS settled_on FROM billing.payment p JOIN platform.club c ON c.id = p.club_id WHERE p.id = $1),
           bills AS (SELECT i.id, i.number, i.prefix FROM billing.invoice i, d WHERE i.kind = 'invoice' AND (i.id = d.invoice_id OR i.id IN (SELECT invoice_id FROM billing.settlement WHERE source_id = d.id)
             OR i.id = (SELECT invoice_id FROM billing.run_item WHERE id = d.run_item_id)))
         SELECT d.club_id, a.person_id AS payer, d.how, (SELECT last_four FROM billing.payment_method WHERE id = d.method_id) AS last_four, d.currency::text AS currency, coalesce(r.amount_minor, (SELECT amount_minor FROM billing.dispute WHERE $3 AND payment_id = d.id ORDER BY updated_at DESC, id DESC LIMIT 1), d.taken_minor, d.amount_minor) AS amount,
           coalesce(d.received_on, d.settled_on) AS paid_on,
           ARRAY(SELECT l.description FROM billing.invoice_line l JOIN bills b ON b.id = l.invoice_id ORDER BY b.number, l.position LIMIT 4) AS items,
           ARRAY(SELECT prefix || lpad(number::text, 5, '0') FROM bills ORDER BY number) AS numbers,
           CASE WHEN f.next IN ('again', 'nobodys_fault') AND billing.cannot_charge(d.account_id, NULL, 'retry') IS NULL THEN (SELECT min(k.opened_on + s.after_days) FROM billing.debt_case k JOIN billing.debt_step s ON s.club_id = k.club_id AND s.action = 'retry' AND s.ended_at IS NULL
             WHERE k.account_id = d.account_id AND k.state = 'open' AND k.promised_on IS NULL AND k.opened_on + s.after_days > d.today) END AS next_try,
           EXISTS (SELECT 1 FROM desk.balance_payment WHERE payment_id = d.id) AS at_desk, d.terminal_id IS NOT NULL AS at_reader, f.cause,
           (SELECT concat_ws(' ', coalesce(preferred_name, first_name), last_name) FROM people.person WHERE id = a.person_id) AS who_paid
         FROM d JOIN billing.account a ON a.id = d.account_id LEFT JOIN billing.refund r ON r.payment_id = d.id AND r.id = $2 LEFT JOIN billing.payment_failure f ON f.payment_id = d.id",
    )
    .bind(id)
    .bind(e.id_in("refund_id"))
    .bind(e.kind.starts_with("dispute."))
    .fetch_optional(db)
    .await?;
    let Some(r) = row else { return Ok(None) };
    // A dispute that opens is for staff. Everything else is for whoever pays.
    let (to, about) = match r.payer {
        _ if e.kind == "dispute.open" => (To::Staff, None),
        Some(payer) => (To::Person(payer), Some(payer)),
        None => return Ok(None),
    };
    // The desk has a receipt of its own, cash given back is in their hand, and a card reader says no by itself.
    let by_hand = ["cash", "check", "wire"].contains(&r.how.as_str());
    if (e.kind == "payment.paid" && r.at_desk) || (e.kind == "payment.refunded" && by_hand) || (e.kind == "payment.declined" && r.at_reader) {
        return Ok(None);
    }
    let mut f = Facts::new(Some(r.club_id), to, about);
    f.say("amount", money(r.amount, &r.currency));
    f.say("method", paid_by(&r.how, r.last_four.as_deref()));
    f.say("paid_on", r.paid_on.map(long));
    f.say("items", (!r.items.is_empty()).then(|| r.items.iter().map(|i| tame(i)).collect::<Vec<_>>().join(", ")));
    f.say("number", (!r.numbers.is_empty()).then(|| r.numbers.join(", ")));
    f.say("next_try", r.next_try.map(long));
    f.say("who_paid", r.who_paid.map(|n| tame(&n)));
    let cause = r.cause.as_deref().and_then(Cause::named);
    if e.kind == "payment.declined" {
        f.say("what_happened", Some(kinds::happened(cause.unwrap_or_else(|| kinds::why(&e.data)), r.how == "bank")));
        f.holds = Some(json!({ "declined": id }));
    }
    Ok(Some(f))
}

/// A payment that will be taken on the day a run begins.
async fn before(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    type Row = (Uuid, Option<Uuid>, String, Option<String>, String, i64, Option<i64>, NaiveDate, Vec<String>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT r.club_id, a.person_id, i.how, (SELECT last_four FROM billing.payment_method WHERE id = i.method_id), i.currency::text,
           (i.total_minor - coalesce(i.credit_used_minor, greatest(0, -coalesce((SELECT sum(amount_minor) FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'credit'), 0))))::bigint,
           (SELECT amount_minor FROM billing.payment WHERE account_id = a.id AND cause = 'run' AND state = 'paid' ORDER BY id DESC LIMIT 1), coalesce(platform.local(r.due_at, c.zone_moments, c.zone_offsets)::date, r.period_start),
           ARRAY(SELECT l ->> 'description' FROM jsonb_array_elements(i.lines) l WHERE l ->> 'description' IS NOT NULL LIMIT 4)
         FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id JOIN platform.club c ON c.id = r.club_id JOIN billing.account a ON a.id = i.account_id WHERE i.id = $1 AND r.state = 'ready' AND i.state = 'new'",
    )
    .bind(e.subject_id)
    .fetch_optional(db)
    .await?;
    let Some((club, Some(payer), how, last_four, currency, amount, usual, on, items)) = row else { return Ok(None) };
    if amount <= 0 {
        return Ok(None);
    }
    let mut f = Facts::new(Some(club), To::Person(payer), Some(payer));
    f.say("amount", money(amount, &currency));
    f.say("usual_amount", usual.map(|u| money(u, &currency)));
    f.say("pays_on", long(on));
    f.say("method", paid_by(&how, last_four.as_deref()));
    f.say("items", (!items.is_empty()).then(|| items.iter().map(|i| tame(i)).collect::<Vec<_>>().join(", ")));
    f.holds = Some(json!({ "run_item": e.subject_id }));
    Ok(Some(f))
}

/// What somebody is late with. A bill that is not due yet is not in it.
async fn debt(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    let Some(account) = e.subject("account", "account_id") else { return Ok(None) };
    let row: Option<(Uuid, Option<Uuid>, String, i64, Vec<String>, Option<String>)> = sqlx::query_as(
        "WITH d AS (SELECT a.id, a.club_id, a.person_id, a.currency, platform.today(a.club_id) + 1 AS before FROM billing.account a WHERE a.id = $1)
         SELECT d.club_id, d.person_id, d.currency::text, billing.overdue(d.id, d.before),
           ARRAY(SELECT l.description FROM billing.invoice i JOIN billing.invoice_line l ON l.invoice_id = i.id WHERE i.account_id = d.id AND i.kind = 'invoice' AND billing.late(i.id, d.before) > 0
             ORDER BY i.due_on, i.number, l.position LIMIT 4),
           (SELECT m.kind FROM billing.payment_method m JOIN billing.payment_failure f ON f.method_id = m.id WHERE f.account_id = d.id ORDER BY f.updated_at DESC, f.id DESC LIMIT 1) FROM d",
    )
    .bind(account)
    .fetch_optional(db)
    .await?;
    let Some((club, Some(payer), currency, late, items, how)) = row else { return Ok(None) };
    if late <= 0 {
        return Ok(None);
    }
    let mut f = Facts::new(Some(club), To::Person(payer), Some(payer));
    f.say("owes", money(late, &currency));
    // What another try may settle needs no words. The rest is for them to put right.
    if let Some(c) = e.data["cause"].as_str().and_then(Cause::named).filter(|c| !matches!(c.next(), Next::Again | Next::NobodysFault)) {
        f.say("what_happened", Some(kinds::happened(c, how.as_deref() == Some("bank"))));
    }
    f.say("items", (!items.is_empty()).then(|| items.iter().map(|i| tame(i)).collect::<Vec<_>>().join(", ")));
    f.holds = Some(json!({ "owing": account, "minor": late }));
    Ok(Some(f))
}

/// A bill that is paid in parts.
async fn parts(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    let Some(invoice) = e.subject("invoice", "invoice_id") else { return Ok(None) };
    type Row = (Uuid, Option<Uuid>, String, i64, Option<String>, Option<String>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT i.club_id, a.person_id, i.currency::text, p.total_minor, m.kind, m.last_four FROM billing.invoice i JOIN billing.account a ON a.id = i.account_id JOIN billing.installment_plan p ON p.invoice_id = i.id
         LEFT JOIN billing.payment_method m ON m.account_id = a.id AND m.is_default AND m.ended_at IS NULL AND a.collect = 'charge' WHERE i.id = $1",
    )
    .bind(invoice)
    .fetch_optional(&mut *db)
    .await?;
    let Some((club, Some(payer), currency, total, how, last_four)) = row else { return Ok(None) };
    let all: Vec<(i64, NaiveDate)> = sqlx::query_as(
        "SELECT n.amount_minor, n.due_on FROM billing.installment n JOIN billing.installment_plan p ON p.id = n.plan_id WHERE p.invoice_id = $1 ORDER BY n.position",
    )
    .bind(invoice)
    .fetch_all(db)
    .await?;
    let mut f = Facts::new(Some(club), To::Person(payer), Some(payer));
    f.say("amount", money(total, &currency));
    f.say("parts", names(all.iter().map(|(minor, on)| format!("{} on {}", money(*minor, &currency), long(*on))).collect()));
    f.say("method", how.map(|h| paid_by(&h, last_four.as_deref())));
    Ok(Some(f))
}

async fn staff(db: &mut PgConnection, e: &Happened) -> Result<Option<Facts>> {
    let club = e.subject("club", "club_id");
    let mut f = Facts::new(club, To::Staff, None);
    if club.is_none() {
        // It is about every club, so it goes by the name and the day of the first, or speaks of them all.
        let all: Vec<(Uuid,)> = sqlx::query_as("SELECT id FROM platform.club ORDER BY created_at, id LIMIT 2").fetch_all(&mut *db).await?;
        if let Some((first,)) = all.first() {
            let first = Club::read(&mut *db, *first).await?;
            f.say("today", Some(long(first.today())));
            f.say("club", Some(if all.len() == 1 { tame(&first.name) } else { "your clubs".into() }));
        }
    }
    if e.subject_type == "staff_user" {
        let roles: Option<String> = sqlx::query_scalar(
            "SELECT string_agg(DISTINCT r.name, ', ' ORDER BY r.name) FROM platform.staff_role h JOIN platform.role r ON r.id = h.role_id WHERE h.staff_user_id = $1",
        )
        .bind(e.subject_id)
        .fetch_one(&mut *db)
        .await?;
        f.say("role", roles);
        f.about = Some(e.subject_id);
    }
    f.say("to_do", e.data["to_do"].as_array().map(|all| all.iter().filter_map(Value::as_str).map(|t| format!("- {t}")).collect::<Vec<_>>().join("\n")));
    Ok(Some(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_never_a_link() {
        assert_eq!(tame("Ada www.example.com/x"), "Ada www. example. com x");
        assert_eq!(tame("J. St.John\n# Moss"), "J. St. John # Moss");
        assert_eq!(tame("me@example.com **free**"), "me example. com free");
    }

    #[test]
    fn a_card_is_named_by_its_last_digits_when_they_are_known() {
        assert_eq!(paid_by("card", Some("4242")), "card ending in 4242");
        assert_eq!(
            (paid_by("card", None), paid_by("bank", Some("0017")), paid_by("cash", None)),
            ("card".into(), "bank account ending in 0017".into(), "cash".into())
        );
    }

    #[test]
    fn sums_and_names_read_well() {
        assert_eq!((money(18900, "USD"), money(-500, "EUR"), money(1200, "JPY")), ("$189.00".into(), "-€5.00".into(), "1200 JPY".into()));
        let list = |n: &[&str]| names(n.iter().map(|s| (*s).into()).collect());
        assert_eq!(list(&["Ada", "Leo", "Mia"]).as_deref(), Some("Ada, Leo and Mia"));
        assert_eq!(list(&[]), None);
    }
}
