//! A made up club system, and the connector that acts in it. It is what Harbor shows and tests with where there is no
//! other system, and the example to start a connector from.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::faults::Other;
use super::*;

/// The invented app that the reading half knows by the same code.
pub const CODE: &str = "harbour-cloud";
/// How long a code it gives is good for.
const CODE_SECONDS: i64 = 60;
/// How long a request may still be on its way there after the caller gave up.
pub const LATE_SECONDS: u32 = 20;
const fn right(area: &'static str, name: &'static str) -> Right {
    Right { area, name }
}
const RIGHTS: &[Right] = &[
    right("access", "Read codes and cards"),
    right("access", "Write visits"),
    right("access", "Change cards"),
    right("classes", "Book"),
    right("classes", "Cancel bookings"),
    right("classes", "Mark attendance"),
    right("people", "Add members"),
    right("people", "Change members"),
    right("memberships", "Sell memberships"),
    right("memberships", "Freeze memberships"),
    right("memberships", "End memberships"),
    right("payments", "Take payments"),
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct System {
    pub people: BTreeMap<String, Person>,
    pub sessions: BTreeMap<String, Session>,
    pub bookings: BTreeMap<String, Booking>,
    pub memberships: BTreeMap<String, Membership>,
    pub visits: Vec<Visit>,
    pub payments: Vec<Payment>,
    /// What each plan costs, in the smallest unit.
    pub prices: BTreeMap<String, i64>,
    /// What cancelling within 12 hours, or not coming, costs.
    pub late_fee_minor: i64,
    /// Rights that Harbor's key was not given.
    pub lacks: Vec<String>,
    changes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub details: Details,
    pub card: Option<String>,
    /// More cards, which a program gave them.
    pub cards: Vec<String>,
    pub blocked: bool,
    pub owes_minor: i64,
    /// Pays by bank debit, which has no end until the bank says so.
    pub by_bank: bool,
    /// The note a program left with it.
    pub mark: Option<String>,
    /// What the phone of somebody who is signed in to the members' app there shows with each question.
    pub signed_in: Option<String>,
}

impl Person {
    fn has(&self, card: &str) -> bool {
        self.card.as_deref() == Some(card) || self.cards.iter().any(|c| c == card)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub places: usize,
    pub line: usize,
    pub starts_at: DateTime<Utc>,
    /// Nobody can book before.
    #[serde(default)]
    pub opens_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Booking {
    pub person: String,
    pub session: String,
    /// `booked`, `waiting`, `cancelled`, `came` or `missed`.
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Membership {
    pub person: String,
    pub plan: String,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    pub frozen: Option<(NaiveDate, NaiveDate)>,
    pub mark: Option<String>,
    #[serde(default)]
    pub made_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    pub person: String,
    pub place: String,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Payment {
    pub id: String,
    pub person: String,
    pub amount_minor: i64,
    pub at: DateTime<Utc>,
    /// `staff`, `run` for its own monthly one, or `program`.
    pub by: String,
    /// The note of the program that asked.
    pub note: Option<String>,
    /// `collected`, `on_its_way` or `returned`.
    pub state: String,
}

type Said = Result<Value, (u16, &'static str, &'static str)>;

fn no(why: &'static str, words: &'static str) -> (u16, &'static str, &'static str) {
    (409, why, words)
}

fn details(said: &Value) -> Details {
    let text = |name: &str| said[name].as_str().map(str::to_owned);
    Details {
        first_name: text("first_name"),
        last_name: text("last_name"),
        birth_date: said["birth_date"].as_str().and_then(|d| d.parse().ok()),
        email: text("email"),
        phone: text("phone"),
    }
}

const GONE: (u16, &str, &str) = (404, "not_found", "It is not here.");

impl System {
    fn id(&mut self, of: &str) -> String {
        self.changes += 1;
        format!("{of}-{}", self.changes)
    }

    fn covered(&self, person: &str, day: NaiveDate) -> bool {
        self.memberships.values().any(|m| {
            m.person == person && m.starts_on <= day && m.ends_on.is_none_or(|e| e >= day) && !m.frozen.is_some_and(|(from, until)| from <= day && day <= until)
        })
    }

    fn in_state(&self, session: &str, state: &str) -> usize {
        self.bookings.values().filter(|b| b.session == session && b.state == state).count()
    }

    fn pay(&mut self, person: &str, amount_minor: i64, (by, note): (&str, Option<String>), now: DateTime<Utc>) -> String {
        let id = self.id("payment");
        let mut state = "collected";
        if let Some(payer) = self.people.get_mut(person) {
            payer.owes_minor = (payer.owes_minor - amount_minor).max(0);
            if payer.by_bank && by != "staff" {
                state = "on_its_way";
            }
        }
        self.payments.push(Payment { id: id.clone(), person: person.into(), amount_minor, at: now, by: by.into(), note, state: state.into() });
        id
    }

    fn handle(&mut self, path: &str, body: &Value, now: DateTime<Utc>) -> Said {
        let text = |name: &str| body[name].as_str().unwrap_or_default().to_string();
        let day = |name: &str| text(name).parse::<NaiveDate>().map_err(|_| (400, "bad_request", "A day is missing."));
        let today = now.date_naive();
        if self.lacks.iter().any(|r| right_for(path, body) == Some(r.as_str())) {
            return Err((403, "no_right", "The key has no right to do this."));
        }
        match path {
            "/key" => Ok(json!({ "lacks": self.lacks })),
            "/codes/who" => {
                let said = text("text");
                let by_card = self.people.iter().find(|(_, p)| p.has(&said)).map(|(id, _)| id.clone());
                let by_code = said
                    .strip_prefix("PT")
                    .and_then(|rest| rest.split_once('.'))
                    .and_then(|(at, id)| Some((now.timestamp() - at.parse::<i64>().ok()?, id)))
                    .filter(|(_, id)| self.people.contains_key(*id));
                let good = by_code.filter(|(age, _)| (0..CODE_SECONDS).contains(age)).map(|(_, id)| id.to_string());
                let old = by_card.is_none() && by_code.is_some_and(|(age, _)| age >= CODE_SECONDS);
                Ok(json!({ "person": by_card.or(good), "old": old }))
            }
            "/codes/new" => {
                let person = text("person");
                self.people.get(&person).ok_or(GONE)?;
                Ok(json!({ "text": format!("PT{}.{person}", now.timestamp()), "good_until": now + Duration::seconds(CODE_SECONDS) }))
            }
            "/cards/new" => {
                let (person, card) = (text("person"), text("text"));
                if self.people.iter().any(|(id, p)| *id != person && p.has(&card)) {
                    return Err(no("taken", "Somebody else has this card."));
                }
                let theirs = self.people.get_mut(&person).ok_or(GONE)?;
                if !theirs.has(&card) {
                    theirs.cards.push(card);
                    self.changes += 1;
                }
                Ok(json!({}))
            }
            "/cards/end" => {
                let (person, card) = (text("person"), text("text"));
                let theirs = self.people.get_mut(&person).ok_or(GONE)?;
                if theirs.has(&card) {
                    theirs.cards.retain(|c| *c != card);
                    theirs.card.take_if(|c| *c == card);
                    self.changes += 1;
                }
                Ok(json!({}))
            }
            "/entry" => {
                let person = text("person");
                let known = self.people.get(&person).ok_or(GONE)?;
                let (allowed, words) = match () {
                    () if known.blocked => (false, "Please ask at the desk."),
                    () if !self.covered(&person, today) => (false, "No membership for today."),
                    () => (true, "Welcome."),
                };
                Ok(json!({ "allowed": allowed, "words": words }))
            }
            "/bookings/new" => {
                let (person, session) = (text("person"), text("session"));
                let known = self.people.get(&person).ok_or(GONE)?;
                let class = self.sessions.get(&session).ok_or(GONE)?.clone();
                if known.blocked {
                    return Err(no("blocked", "They cannot book."));
                }
                if self.bookings.values().any(|b| b.person == person && b.session == session && b.state != "cancelled") {
                    return Err(no("double", "They have a place already."));
                }
                if class.starts_at <= now {
                    return Err(no("started", "The class has started."));
                }
                if class.opens_at.is_some_and(|at| now < at) {
                    return Err(no("too_early", "Booking has not opened."));
                }
                if !self.covered(&person, class.starts_at.date_naive()) {
                    return Err(no("no_plan", "No membership covers this class."));
                }
                let state = if self.in_state(&session, "booked") < class.places {
                    "booked"
                } else if body["or_wait"] == true && self.in_state(&session, "waiting") < class.line {
                    "waiting"
                } else {
                    return Err(no("full", "The class is full."));
                };
                let id = self.id("booking");
                self.bookings.insert(id.clone(), Booking { person, session: session.clone(), state: state.into() });
                Ok(json!({ "id": id, "state": state, "in_line": (state == "waiting").then(|| self.in_state(&session, "waiting")) }))
            }
            "/bookings/cancel" => {
                let id = text("id");
                let found = self.bookings.get(&id).ok_or(GONE)?.clone();
                if found.state == "cancelled" {
                    return Err(no("cancelled", "It was cancelled before."));
                }
                if self.sessions.get(&found.session).is_some_and(|s| s.starts_at <= now) {
                    return Err(no("too_late", "The class has started."));
                }
                self.changes += 1;
                self.bookings.entry(id).and_modify(|b| b.state = "cancelled".into());
                // The next in line gets the place, as in every such system.
                if found.state == "booked" {
                    let next = self.bookings.iter_mut().find(|(_, b)| b.session == found.session && b.state == "waiting");
                    if let Some((_, next)) = next {
                        next.state = "booked".into();
                    }
                }
                let late = found.state == "booked" && self.sessions.get(&found.session).is_some_and(|s| s.starts_at - now < Duration::hours(12));
                Ok(json!({ "state": "cancelled", "fee": if late { self.late_fee_minor } else { 0 } }))
            }
            "/bookings/came" => {
                let state = if body["came"] == true { "came" } else { "missed" };
                let found = self.bookings.get_mut(&text("id")).ok_or(GONE)?;
                if found.state == "cancelled" {
                    return Err(no("cancelled", "It was cancelled before."));
                }
                found.state = state.into();
                self.changes += 1;
                Ok(json!({ "state": state, "fee": if state == "missed" { self.late_fee_minor } else { 0 } }))
            }
            "/bookings/list" => {
                let (person, session) = (text("person"), text("session"));
                let rows = self.bookings.iter().filter(|(_, b)| b.person == person && b.session == session);
                Ok(rows.map(|(id, b)| json!({ "id": id, "state": b.state })).collect())
            }
            "/visits/new" => {
                let at = text("at").parse().map_err(|_| (400, "bad_request", "The time is missing."))?;
                self.people.get(&text("person")).ok_or(GONE)?;
                self.changes += 1;
                self.visits.push(Visit { person: text("person"), place: text("place"), at });
                Ok(json!({}))
            }
            "/visits/list" => Ok(json!(self.visits.iter().filter(|v| v.person == text("person")).collect::<Vec<_>>())),
            "/payments/new" => {
                let owes = self.people.get(&text("person")).ok_or(GONE)?.owes_minor;
                let amount = body["amount_minor"].as_i64().filter(|a| *a > 0).ok_or((400, "bad_request", "The amount is missing."))?;
                let note = Some(text("note")).filter(|n| !n.is_empty());
                if note.is_some() && amount > owes {
                    return Err(no("owes", "They owe less than this now."));
                }
                let id = self.pay(&text("person"), amount, (if note.is_some() { "program" } else { "staff" }, note), now);
                Ok(json!({ "id": id }))
            }
            "/people/owes" => {
                self.people.get_mut(&text("person")).ok_or(GONE)?.owes_minor = body["amount_minor"].as_i64().unwrap_or(0);
                Ok(json!({}))
            }
            // Its own monthly run: everybody who owes something, once.
            "/payments/run" => {
                let due: Vec<(String, i64)> = self.people.iter().filter(|(_, p)| p.owes_minor > 0).map(|(id, p)| (id.clone(), p.owes_minor)).collect();
                for (person, owes) in &due {
                    self.pay(person, *owes, ("run", None), now);
                }
                Ok(json!({ "charged": due.len() }))
            }
            // What the bank said in the end about a debit.
            "/payments/end" => {
                let (id, returned) = (text("id"), body["returned"] == true);
                let found = self.payments.iter_mut().find(|p| p.id == id && p.state == "on_its_way").ok_or(GONE)?;
                found.state = if returned { "returned" } else { "collected" }.into();
                let (person, amount) = (found.person.clone(), found.amount_minor);
                if let Some(payer) = self.people.get_mut(&person).filter(|_| returned) {
                    payer.owes_minor += amount;
                }
                self.changes += 1;
                Ok(json!({}))
            }
            "/payments/list" => {
                let (person, note) = (text("person"), text("note"));
                let rows = self.payments.iter().filter(|p| p.person == person || (!note.is_empty() && p.note.as_ref() == Some(&note)));
                Ok(rows.map(|p| json!({ "id": p.id, "state": p.state, "amount_minor": p.amount_minor, "at": p.at, "note": p.note })).collect())
            }
            "/people/new" => {
                let details = details(&body["details"]);
                let id = self.id("person");
                self.people.insert(id.clone(), Person { details, mark: Some(text("note")), ..Default::default() });
                Ok(json!({ "id": id }))
            }
            "/people/change" => {
                let new = details(&body["details"]);
                let old = &mut self.people.get_mut(&text("person")).ok_or(GONE)?.details;
                old.first_name = new.first_name.or(old.first_name.take());
                old.last_name = new.last_name.or(old.last_name.take());
                old.birth_date = new.birth_date.or(old.birth_date);
                old.email = new.email.or(old.email.take());
                old.phone = new.phone.or(old.phone.take());
                self.changes += 1;
                Ok(json!({}))
            }
            "/people/list" => {
                let (id, note) = (text("person"), text("note"));
                let rows = self.people.iter().filter(|(p, v)| **p == id || (!note.is_empty() && v.mark.as_ref() == Some(&note)));
                Ok(rows.map(|(id, p)| json!({ "id": id, "details": p.details, "cards": p.cards.iter().chain(&p.card).collect::<Vec<_>>() })).collect())
            }
            "/memberships/new" => {
                let (person, plan) = (text("person"), text("plan"));
                self.people.get(&person).ok_or(GONE)?;
                if self.prices.get(&plan).ok_or(GONE)? != &body["price"].as_i64().unwrap_or(-1) {
                    return Err(no("price", "The price is another one now."));
                }
                let made = Membership { person, plan, starts_on: day("starts_on")?, ends_on: None, frozen: None, mark: Some(text("note")), made_at: now };
                let id = self.id("membership");
                self.memberships.insert(id.clone(), made);
                Ok(json!({ "id": id }))
            }
            "/memberships/change" => {
                let freeze = body["freeze"].as_object().map(|_| {
                    let one = |name: &str| body["freeze"][name].as_str().and_then(|d| d.parse::<NaiveDate>().ok());
                    one("from").zip(one("until"))
                });
                let found = self.memberships.get_mut(&text("id")).ok_or(GONE)?;
                if found.ends_on.is_some_and(|d| d < today) {
                    return Err(no("ended", "It has ended."));
                }
                match (freeze, body["last_day"].as_str(), body["thaw"].as_str()) {
                    (Some(Some(_)), ..) if found.frozen.is_some() => return Err(no("frozen", "It is frozen already.")),
                    (Some(Some(days)), ..) => found.frozen = Some(days),
                    (_, Some(last), _) => found.ends_on = last.parse().ok(),
                    (_, _, Some(_)) => found.frozen = None,
                    _ => return Err((400, "bad_request", "Nothing to change.")),
                }
                self.changes += 1;
                Ok(json!({}))
            }
            "/memberships/list" => {
                let (id, person, note) = (text("id"), text("person"), text("note"));
                let rows = self.memberships.iter().filter(|(m, v)| **m == id || v.person == person || (!note.is_empty() && v.mark.as_ref() == Some(&note)));
                let row = |(id, m): (&String, &Membership)| json!({ "id": id, "ends_on": m.ends_on, "frozen": m.frozen, "plan": m.plan, "starts_on": m.starts_on, "price": self.prices.get(&m.plan), "at": m.made_at, "note": m.mark, "next_on": m.next_on(today) });
                Ok(rows.map(row).collect())
            }
            _ => Err(GONE),
        }
    }
}

impl Membership {
    /// It is charged every month on the day it began.
    fn next_on(&self, today: NaiveDate) -> Option<NaiveDate> {
        let on = (0..).map_while(|n| self.starts_on.checked_add_months(chrono::Months::new(n))).find(|d| *d > today)?;
        self.ends_on.is_none_or(|end| end >= on).then_some(on)
    }
}

impl System {
    /// The side of it that members' phones ask. Harbor's key is nothing there.
    fn member(&mut self, call: &Call, now: DateTime<Utc>) -> Reply {
        let sent = call.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("authorization")).map(|(_, value)| value.as_str());
        let who =
            self.people.iter().find(|(name, p)| p.signed_in.as_ref().is_some_and(|token| sent == Some(&basic(name, token)))).map(|(name, _)| name.clone());
        match who {
            Some(person) => self.asked("/codes/new", &json!({ "person": person }), now),
            None => Reply { status: 401, body: String::new() },
        }
    }

    /// What it says to somebody who asks it directly, with the question already read.
    pub fn asked(&mut self, path: &str, body: &Value, now: DateTime<Utc>) -> Reply {
        match self.handle(path, body, now) {
            Ok(said) => Reply { status: 200, body: json!({ "ok": said }).to_string() },
            Err((status, why, words)) => Reply { status, body: json!({ "why": why, "words": words }).to_string() },
        }
    }
}

impl Other for System {
    fn answer(&mut self, call: &Call, now: DateTime<Utc>) -> Reply {
        if call.path == MEMBERS[0].path {
            return self.member(call, now);
        }
        let body = serde_json::from_str(&call.body).unwrap_or(Value::Null);
        self.asked(&call.path, &body, now)
    }

    fn changes(&self) -> u64 {
        self.changes
    }
}

/// The connector.
pub struct Pretend;

/// What a key has to be allowed for a change.
fn right_for(path: &str, body: &Value) -> Option<&'static str> {
    Some(match path {
        "/memberships/new" => "Sell memberships",
        "/memberships/change" if body["last_day"].is_string() => "End memberships",
        "/memberships/change" => "Freeze memberships",
        "/people/new" => "Add members",
        "/people/change" => "Change members",
        "/cards/new" | "/cards/end" => "Change cards",
        _ => return None,
    })
}

/// The way a name and what belongs to it are sent along.
pub fn basic(name: &str, secret: &str) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::from("Basic ");
    for three in format!("{name}:{secret}").as_bytes().chunks(3) {
        let bits = three.iter().fold(0_u32, |bits, b| bits << 8 | u32::from(*b)) << (8 * (3 - three.len()));
        for n in 0..4 {
            text.push(if n <= three.len() { LETTERS[(bits >> (18 - 6 * n) & 63) as usize] as char } else { '=' });
        }
    }
    text
}

const MEMBERS: &[May] = &[May { act: None, method: "GET", path: "/my/code" }];

const LOOK: Find = Find::After(LATE_SECONDS);
const CAN: &[Can] = &[
    Can { kind: Kind::Book, find: LOOK },
    Can { kind: Kind::CancelBooking, find: LOOK },
    Can { kind: Kind::ShowUp, find: LOOK },
    Can { kind: Kind::WriteVisit, find: LOOK },
    Can { kind: Kind::GiveCard, find: LOOK },
    Can { kind: Kind::EndCard, find: LOOK },
    Can { kind: Kind::AddPerson, find: LOOK },
    Can { kind: Kind::ChangePerson, find: LOOK },
    Can { kind: Kind::Join, find: LOOK },
    Can { kind: Kind::Freeze, find: LOOK },
    Can { kind: Kind::EndFreeze, find: LOOK },
    Can { kind: Kind::CancelMembership, find: LOOK },
    Can { kind: Kind::Pay, find: LOOK },
];

const fn does(act: Kind, path: &'static str) -> May {
    May { act: Some(act), method: "POST", path }
}
const fn looks(path: &'static str) -> May {
    May { act: None, method: "POST", path }
}
const CALLS: &[May] = &[
    does(Kind::Book, "/bookings/new"),
    does(Kind::CancelBooking, "/bookings/cancel"),
    does(Kind::ShowUp, "/bookings/came"),
    does(Kind::WriteVisit, "/visits/new"),
    does(Kind::GiveCard, "/cards/new"),
    does(Kind::EndCard, "/cards/end"),
    does(Kind::AddPerson, "/people/new"),
    does(Kind::ChangePerson, "/people/change"),
    does(Kind::Join, "/memberships/new"),
    does(Kind::Freeze, "/memberships/change"),
    does(Kind::EndFreeze, "/memberships/change"),
    does(Kind::CancelMembership, "/memberships/change"),
    does(Kind::Pay, "/payments/new"),
    looks("/bookings/list"),
    looks("/visits/list"),
    looks("/people/list"),
    looks("/memberships/list"),
    looks("/payments/list"),
    looks("/codes/who"),
    looks("/codes/new"),
    looks("/entry"),
    looks("/key"),
];

const STRANGE: &str = "The answer was not one that Harbor knows.";

/// The answer, if it is one this system gives.
fn read(reply: &Reply) -> Option<Result<Value, (String, String)>> {
    let body: Value = serde_json::from_str(&reply.body).ok()?;
    match reply.status {
        200 => body.get("ok").cloned().map(Ok),
        404 | 409 => Some(Err((body["why"].as_str()?.into(), body["words"].as_str()?.into()))),
        _ => None,
    }
}

fn reason(why: &str) -> Reason {
    match why {
        "full" => Reason::ClassFull,
        "double" => Reason::AlreadyBooked,
        "started" => Reason::BookingClosed,
        "too_early" => Reason::BookingNotOpen,
        "no_plan" => Reason::PlanNeeded,
        "blocked" => Reason::Blocked,
        "cancelled" => Reason::AlreadyCancelled,
        "too_late" => Reason::TooLate,
        "price" | "owes" => Reason::ChangedMeanwhile,
        _ => Reason::RefusedThere,
    }
}

/// What the payments with the note of one request say. Two of them are never a yes: somebody has to give one back.
fn paid(reply: &Reply) -> Sight {
    let Some(Ok(Value::Array(rows))) = read(reply) else { return Sight::Unclear(STRANGE.into()) };
    match rows.as_slice() {
        [] => Sight::NotThere,
        [one] => match one["state"].as_str() {
            Some("collected") => Sight::There(Made { id: one["id"].as_str().map(Into::into), ..Made::default() }),
            Some("on_its_way") => Sight::Open(Still::OnItsWay, "The bank has not collected this payment yet, and can still return it.".into()),
            Some("returned") => Sight::Open(Still::TakenBack, "The bank returned this payment. Record it as not done, and inform the payer.".into()),
            _ => Sight::Unclear(STRANGE.into()),
        },
        many => Sight::Open(Still::TooOften, format!("This payment is there {} times. Refund the excess.", many.len())),
    }
}

/// This invented system knows only dollars.
fn marked(person: &str, row: &Value, membership: bool) -> Option<Marked> {
    let (person, currency, text) = (person.to_string(), "USD".to_string(), |name: &str| row[name].as_str());
    let act = if membership {
        Act::Join { person, plan: text("plan")?.into(), starts_on: text("starts_on")?.parse().ok()?, price_minor: row["price"].as_i64()?, currency }
    } else {
        Act::Pay { person, amount_minor: row["amount_minor"].as_i64()?, currency }
    };
    Some(Marked { mark: text("note").filter(|n| !n.is_empty())?.into(), act, at: text("at")?.parse().ok()? })
}

impl Connector for Pretend {
    fn about(&self) -> About {
        About {
            code: CODE,
            name: "Harbour Cloud",
            key: KeyIn::Bearer,
            can: CAN,
            calls: CALLS,
            knows_codes: true,
            codes_begin: Some("PT"),
            knows_entry: true,
            needs_door: false,
            gives_codes: true,
            members: MEMBERS,
            knows_charges: true,
            asking_is_a_visit: Counts::No,
            rights: RIGHTS,
            knows_rights: true,
            unknown: &[],
        }
    }

    fn act(&self, place: Place<'_>, act: &Act, heard: &[Reply]) -> Step<Came> {
        let Some(reply) = heard.first() else {
            let (path, body) = match act {
                Act::Book { person, session, or_wait } => ("/bookings/new", json!({ "person": person, "session": session, "or_wait": or_wait })),
                Act::CancelBooking { booking, .. } => ("/bookings/cancel", json!({ "id": booking })),
                Act::ShowUp { booking, came, .. } => ("/bookings/came", json!({ "id": booking, "came": came })),
                Act::WriteVisit { person, place, at } => ("/visits/new", json!({ "person": person, "place": place, "at": at })),
                Act::GiveCard { person, text, .. } => ("/cards/new", json!({ "person": person, "text": text })),
                Act::EndCard { person, text } => ("/cards/end", json!({ "person": person, "text": text })),
                Act::AddPerson { details, .. } => ("/people/new", json!({ "details": details, "note": place.mark })),
                Act::ChangePerson { person, details } => ("/people/change", json!({ "person": person, "details": details })),
                Act::Join { person, plan, starts_on, price_minor, .. } => {
                    ("/memberships/new", json!({ "person": person, "plan": plan, "starts_on": starts_on, "price": price_minor, "note": place.mark }))
                }
                Act::Freeze { membership, from, until, .. } => ("/memberships/change", json!({ "id": membership, "freeze": { "from": from, "until": until } })),
                Act::EndFreeze { membership, on, .. } => ("/memberships/change", json!({ "id": membership, "thaw": on })),
                Act::CancelMembership { membership, last_day, .. } => ("/memberships/change", json!({ "id": membership, "last_day": last_day })),
                Act::Pay { person, amount_minor, .. } => ("/payments/new", json!({ "person": person, "amount_minor": amount_minor, "note": place.mark })),
            };
            return Step::Send(Call::json(path, &body, true));
        };
        if reply.status == 403 {
            return Step::Say(Came::NoRight("Harbor's key has no right to do this in the other system.".into()));
        }
        if matches!(reply.status, 401 | 429) {
            return Step::Say(Came::NotTaken("The other system did not accept Harbor's key.".into()));
        }
        // A yes to one payment does not say that there is only one, or that a bank has collected it.
        if let (Act::Pay { .. }, Some(Ok(_))) = (act, read(reply)) {
            let Some(list) = heard.get(1) else { return Step::Send(Call::json("/payments/list", &json!({ "note": place.mark }), false)) };
            return Step::Say(match paid(list) {
                Sight::There(made) => Came::Done(made),
                Sight::Open(still, why) => Came::Open(still, why),
                Sight::NotThere => Came::Unclear(STRANGE.into()),
                Sight::Unclear(why) => Came::Unclear(why),
            });
        }
        Step::Say(match read(reply) {
            Some(Ok(said)) => Came::Done(Made {
                id: said["id"].as_str().map(Into::into),
                waiting: said["state"] == "waiting",
                in_line: said["in_line"].as_i64().and_then(|n| i32::try_from(n).ok()),
                cost: said["fee"].as_i64().map(|fee_minor| Cost { fee_minor, loses_session: false }),
            }),
            Some(Err((why, words))) => Came::Refused(No { reason: reason(&why), words }),
            None => Came::Unclear(STRANGE.into()),
        })
    }

    fn find(&self, place: Place<'_>, act: &Act, _: DateTime<Utc>, heard: &[Reply]) -> Step<Sight> {
        let Some(reply) = heard.first() else {
            let (path, body) = match act {
                Act::Book { person, session, .. } | Act::CancelBooking { person, session, .. } | Act::ShowUp { person, session, .. } => {
                    ("/bookings/list", json!({ "person": person, "session": session }))
                }
                Act::WriteVisit { person, .. } => ("/visits/list", json!({ "person": person })),
                Act::AddPerson { .. } => ("/people/list", json!({ "note": place.mark })),
                Act::ChangePerson { person, .. } | Act::GiveCard { person, .. } | Act::EndCard { person, .. } => ("/people/list", json!({ "person": person })),
                Act::Join { .. } => ("/memberships/list", json!({ "note": place.mark })),
                Act::Freeze { membership, .. } | Act::EndFreeze { membership, .. } | Act::CancelMembership { membership, .. } => {
                    ("/memberships/list", json!({ "id": membership }))
                }
                Act::Pay { .. } => ("/payments/list", json!({ "note": place.mark })),
            };
            return Step::Send(Call::json(path, &body, false));
        };
        if let Act::Pay { .. } = act {
            return Step::Say(paid(reply));
        }
        let Some(Ok(Value::Array(rows))) = read(reply) else { return Step::Say(Sight::Unclear(STRANGE.into())) };
        let found = rows.iter().find(|row| match act {
            Act::Book { .. } => row["state"] != "cancelled",
            Act::CancelBooking { booking, .. } => row["id"] == json!(booking) && row["state"] == "cancelled",
            Act::ShowUp { booking, came, .. } => row["id"] == json!(booking) && row["state"] == if *came { "came" } else { "missed" },
            Act::WriteVisit { place, at, .. } => row["place"] == json!(place) && row["at"] == json!(at),
            Act::GiveCard { text, .. } => row["cards"].as_array().is_some_and(|c| c.contains(&json!(text))),
            Act::EndCard { text, .. } => row["cards"].as_array().is_some_and(|c| !c.contains(&json!(text))),
            Act::AddPerson { .. } | Act::Join { .. } | Act::Pay { .. } => true,
            Act::ChangePerson { details, .. } => {
                json!(details).as_object().is_some_and(|new| new.iter().all(|(name, value)| value.is_null() || row["details"][name] == *value))
            }
            Act::Freeze { from, until, .. } => row["frozen"] == json!([from, until]),
            Act::EndFreeze { .. } => row["frozen"].is_null(),
            Act::CancelMembership { last_day, .. } => row["ends_on"] == json!(last_day),
        });
        Step::Say(found.map_or(Sight::NotThere, |row| {
            Sight::There(Made { id: row["id"].as_str().map(Into::into), waiting: row["state"] == "waiting", ..Made::default() })
        }))
    }

    fn ask(&self, _: Place<'_>, ask: &Ask, heard: &[Reply]) -> Step<Word> {
        let Some(reply) = heard.first() else {
            let (path, body) = match ask {
                Ask::WhoHas { text, .. } => ("/codes/who", json!({ "text": text })),
                Ask::MayEnter { person, place } => ("/entry", json!({ "person": person, "place": place })),
                Ask::CodeFor { person } => ("/codes/new", json!({ "person": person })),
                Ask::LastCharge { person } | Ask::Asked { person } => ("/payments/list", json!({ "person": person })),
                Ask::Goes { membership, .. } => ("/memberships/list", json!({ "id": membership })),
                Ask::Rights => ("/key", json!({})),
            };
            return Step::Send(Call::json(path, &body, false));
        };
        if let Ask::Asked { person } = ask {
            let Some(Ok(Value::Array(payments))) = read(reply) else { return Step::Say(Word::Unclear(STRANGE.into())) };
            let Some(second) = heard.get(1) else { return Step::Send(Call::json("/memberships/list", &json!({ "person": person }), false)) };
            let Some(Ok(Value::Array(memberships))) = read(second) else { return Step::Say(Word::Unclear(STRANGE.into())) };
            let asked = payments.iter().filter_map(|p| marked(person, p, false)).chain(memberships.iter().filter_map(|m| marked(person, m, true)));
            let mut asked: Vec<Marked> = asked.collect();
            asked.sort_by_key(|m| m.at);
            return Step::Say(Word::Asked(asked));
        }
        let word = match (ask, read(reply)) {
            (Ask::WhoHas { .. }, Some(Ok(said))) if said["old"] == true => Some(Word::Old),
            (Ask::WhoHas { .. }, Some(Ok(said))) if said.get("person").is_some() => Some(Word::Person(said["person"].as_str().map(Into::into))),
            (Ask::MayEnter { .. }, Some(Ok(said))) => {
                said["allowed"].as_bool().map(|allowed| Word::Enter { allowed, words: said["words"].as_str().unwrap_or_default().into() })
            }
            (Ask::CodeFor { .. }, Some(Ok(said))) => said["text"].as_str().map(|text| Word::Code {
                text: text.into(),
                drawn: Drawn::Qr,
                good_until: said["good_until"].as_str().and_then(|t| t.parse().ok()),
            }),
            (Ask::LastCharge { .. }, Some(Ok(Value::Array(rows)))) => Some(Word::LastCharge { ended: rows.iter().all(|r| r["state"] != "on_its_way") }),
            (Ask::Goes { membership, .. }, Some(Ok(Value::Array(rows)))) => rows.iter().find(|r| r["id"] == json!(membership)).map(|r| {
                let last_day = r["ends_on"].as_str().and_then(|d| d.parse().ok());
                Word::Goes { last_day, next_charge_on: r["next_on"].as_str().and_then(|d| d.parse().ok()), next_charge_minor: r["price"].as_i64() }
            }),
            (Ask::Rights, Some(Ok(said))) => {
                said["lacks"].as_array().map(|all| Word::Lacks(all.iter().filter_map(|r| Some(r.as_str()?.to_string())).collect()))
            }
            _ => None,
        };
        Step::Say(word.unwrap_or_else(|| Word::Unclear(STRANGE.into())))
    }

    fn members_code(&self, reply: &Reply) -> Option<String> {
        read(reply)?.ok()?["text"].as_str().map(Into::into)
    }

    fn members_hosts(&self, _: &Settings) -> Vec<String> {
        vec!["members.example.com".into()]
    }

    fn is_called(&self, person: &str, name: &str) -> bool {
        person == name
    }
}

#[cfg(test)]
mod tests {
    use super::super::trial::{self, Case, Stand};
    use super::*;

    struct Club;

    fn now() -> DateTime<Utc> {
        "2026-03-02T09:00:00Z".parse().unwrap()
    }

    impl Stand for Club {
        fn fresh(&self) -> Box<dyn Other> {
            let mut s = System { prices: [("gold".to_string(), 12_000)].into(), ..Default::default() };
            let covered = |person: &str, frozen| Membership {
                person: person.into(),
                plan: "gold".into(),
                starts_on: "2026-01-01".parse().unwrap(),
                ends_on: None,
                frozen,
                mark: None,
                made_at: now(),
            };
            for (id, card, blocked) in [("ada", Some("0042"), false), ("ben", None, false), ("cy", None, false), ("dee", None, true)] {
                s.people.insert(id.into(), Person { card: card.map(Into::into), blocked, ..Default::default() });
            }
            for (id, by_bank) in [("ada", false), ("cy", true)] {
                s.people.entry(id.into()).and_modify(|p| (p.owes_minor, p.by_bank) = (12_000, by_bank));
            }
            s.payments.push(Payment { person: "cy".into(), amount_minor: 500, state: "on_its_way".into(), by: "run".into(), ..Default::default() });
            let days = ("2026-03-01".parse().unwrap(), "2026-03-31".parse().unwrap());
            s.memberships = [("m-ada".to_string(), covered("ada", None)), ("m-ben".to_string(), covered("ben", Some(days)))].into();
            let class = |places, line| Session { places, line, starts_at: now() + Duration::hours(5), opens_at: None };
            s.sessions = [("ride".to_string(), class(5, 0)), ("small".to_string(), class(0, 3)), ("full".to_string(), class(0, 0))].into();
            s.bookings.insert("b-ada".into(), Booking { person: "ada".into(), session: "swim".into(), state: "booked".into() });
            Box::new(s)
        }

        fn cases(&self) -> Vec<Case> {
            let day = |d: &str| d.parse().unwrap();
            let book = |person: &str, session: &str, or_wait| Act::Book { person: person.into(), session: session.into(), or_wait };
            let join = |price_minor| Act::Join { person: "cy".into(), plan: "gold".into(), starts_on: day("2026-03-02"), price_minor, currency: "USD".into() };
            let pay = |amount_minor| Act::Pay { person: "ada".into(), amount_minor, currency: "USD".into() };
            let details = Details { email: Some("ada@example.com".into()), ..Default::default() };
            vec![
                Case::done("a place", book("ada", "ride", false)),
                Case::done("a place in line", book("ada", "small", true)),
                Case::refused("a full class", book("ada", "full", true), Reason::ClassFull),
                Case::refused("no plan", book("cy", "ride", false), Reason::PlanNeeded),
                Case::refused("a blocked member", book("dee", "ride", false), Reason::Blocked),
                Case::done("a place given back", Act::CancelBooking { booking: "b-ada".into(), person: "ada".into(), session: "swim".into() }),
                Case::done("somebody came", Act::ShowUp { booking: "b-ada".into(), person: "ada".into(), session: "swim".into(), came: true }),
                Case::done("a visit", Act::WriteVisit { person: "ada".into(), place: "door".into(), at: now() }),
                Case::done("a card", Act::GiveCard { person: "ada".into(), text: "TW0009".into(), kind: "card".into() }),
                Case::refused("somebody else's card", Act::GiveCard { person: "ben".into(), text: "0042".into(), kind: "card".into() }, Reason::RefusedThere),
                Case::done("a lost card", Act::EndCard { person: "ada".into(), text: "0042".into() }),
                Case::done("a new person", Act::AddPerson { club: "c1".into(), details: details.clone() }),
                Case::done("a new address", Act::ChangePerson { person: "ada".into(), details }),
                Case::done("a new member", join(12_000)),
                Case::refused("another price", join(9_000), Reason::ChangedMeanwhile),
                Case::done("a freeze", Act::Freeze { membership: "m-ada".into(), person: "ada".into(), from: day("2026-04-01"), until: day("2026-04-30") }),
                Case::refused(
                    "a second freeze",
                    Act::Freeze { membership: "m-ben".into(), person: "ben".into(), from: day("2026-04-01"), until: day("2026-04-30") },
                    Reason::RefusedThere,
                ),
                Case::done("the end of a freeze", Act::EndFreeze { membership: "m-ben".into(), person: "ben".into(), on: day("2026-03-10") }),
                Case::done("the end", Act::CancelMembership { membership: "m-ada".into(), person: "ada".into(), last_day: day("2026-06-30") }),
                Case::done("a payment", pay(12_000)),
                Case::refused("more than they owe", pay(12_001), Reason::ChangedMeanwhile),
            ]
        }

        fn asks(&self) -> Vec<(Ask, Word)> {
            let enter = |person: &str| Ask::MayEnter { person: person.into(), place: "door".into() };
            let says = |allowed, words: &str| Word::Enter { allowed, words: words.into() };
            let last = |person: &str| Ask::LastCharge { person: person.into() };
            vec![
                (last("ada"), Word::LastCharge { ended: true }),
                (last("cy"), Word::LastCharge { ended: false }),
                (Ask::Asked { person: "cy".into() }, Word::Asked(vec![])),
                (Ask::WhoHas { text: "0042".into(), had_by: None }, Word::Person(Some("ada".into()))),
                (Ask::WhoHas { text: "9999".into(), had_by: Some("ada".into()) }, Word::Person(None)),
                (Ask::WhoHas { text: "PT1772441900.ada".into(), had_by: None }, Word::Old),
                (Ask::WhoHas { text: "PT1772442000.nobody".into(), had_by: None }, Word::Person(None)),
                (Ask::Rights, Word::Lacks(vec![])),
                (
                    Ask::Goes { membership: "m-ada".into(), person: "ada".into() },
                    Word::Goes { last_day: None, next_charge_on: "2026-04-01".parse().ok(), next_charge_minor: Some(12_000) },
                ),
                (enter("ada"), says(true, "Welcome.")),
                (enter("ben"), says(false, "No membership for today.")),
                (enter("dee"), says(false, "Please ask at the desk.")),
                (
                    Ask::CodeFor { person: "ada".into() },
                    Word::Code { text: "PT1772442000.ada".into(), drawn: Drawn::Qr, good_until: Some(now() + Duration::seconds(CODE_SECONDS)) },
                ),
            ]
        }

        fn now(&self) -> DateTime<Utc> {
            now()
        }
    }

    #[test]
    fn it_passes_what_every_connector_has_to_pass() {
        trial::passes(&Pretend, &Club);
    }

    #[test]
    fn a_code_ends_after_a_minute() {
        let mut other = Club.fresh();
        let mut who = |after: i64| {
            let call = Call::json("/codes/who", &json!({ "text": "PT1772442000.ada" }), false);
            read(&other.answer(&call, now() + Duration::seconds(after))).unwrap().unwrap()["person"].clone()
        };
        assert_eq!([who(0), who(59), who(60), who(-1)], [json!("ada"), json!("ada"), Value::Null, Value::Null]);
    }

    /// Who is signed in, when the members' side gets this name and this sign-in and answers in this way.
    fn signed_in(name: &str, token: &str, late: i64, change: impl FnOnce(Reply) -> Result<Reply, Lost>) -> Ended<SignedIn> {
        let mut system = System::default();
        for (id, token) in [("ada", "green-lamp"), ("ben", "red-lamp")] {
            system.people.insert(id.into(), Person { signed_in: Some(token.into()), ..Default::default() });
        }
        let (system, settings) = (std::cell::RefCell::new(system), Settings::new());
        let member = |mut call: Call| {
            assert!(call.headers.iter().all(|(n, _)| n != "authorization"), "a connector never holds somebody's sign-in");
            call.headers.push(("authorization".into(), basic(name, token)));
            std::future::ready(change(system.borrow_mut().answer(&call, now())))
        };
        let ask = |call: Call| std::future::ready(Ok(system.borrow_mut().answer(&call, now() + Duration::seconds(late))));
        trial::at_once(whose_sign_in(&Pretend, Place { settings: &settings, mark: "", time_zone: "" }, name, member, ask))
    }

    #[test]
    fn a_sign_in_there_is_somebody_only_when_everything_agrees() {
        let says = |text: &str| Reply { status: 200, body: json!({ "ok": { "text": text } }).to_string() };
        assert_eq!(signed_in("ada", "green-lamp", 1, Ok), Ended::Said(SignedIn::As("ada".into())));
        for (what, name, token, late) in [
            ("no sign-in", "ada", "", 1),
            ("another one", "ada", "blue-lamp", 1),
            ("somebody else's", "ada", "red-lamp", 1),
            ("nobody", "", "green-lamp", 1),
            ("an old code", "ada", "green-lamp", 61),
        ] {
            assert_eq!(signed_in(name, token, late, Ok), Ended::Said(SignedIn::Nobody), "{what}");
        }
        assert_eq!(signed_in("ada", "green-lamp", 0, |_| Ok(says("PT1772442000.ben"))), Ended::Said(SignedIn::Nobody), "the code is of another person");
        for (what, reply) in [
            ("a card", says("0042")),
            ("a page", Reply { status: 200, body: "<html></html>".into() }),
            ("a failure", Reply { status: 500, ..says("PT1772442000.ada") }),
        ] {
            assert_eq!(signed_in("ada", "green-lamp", 0, |_| Ok(reply)), Ended::Said(SignedIn::Unclear), "{what}");
        }
        let lost = signed_in("ada", "green-lamp", 0, |_| Err(Lost { left: true, words: "No answer.".into() }));
        assert_eq!(lost, Ended::NotReached("No answer.".into()));
    }

    #[test]
    fn a_name_and_a_secret_are_written_as_browsers_do() {
        assert_eq!([basic("Aladdin", "open sesame"), basic("a", "b"), basic("ab", "")], ["Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==", "Basic YTpi", "Basic YWI6"]);
        assert_eq!(basic("a", ""), "Basic YTo=");
    }

    fn pays(other: &mut dyn Other, person: &str, next: &mut dyn FnMut(&mut dyn Other, &Call) -> Reply) -> Came {
        let act = Act::Pay { person: person.into(), amount_minor: 5_000, currency: "USD".into() };
        let settings = Settings::new();
        let mut heard = Vec::new();
        loop {
            match Pretend.act(Place { settings: &settings, mark: "harbor-1", time_zone: "" }, &act, &heard) {
                Step::Say(came) => return came,
                Step::Send(call) => heard.push(next(other, &call)),
            }
        }
    }

    #[test]
    fn a_payment_that_is_there_twice_or_with_a_bank_is_not_a_yes() {
        let mut once = |other: &mut dyn Other, call: &Call| other.answer(call, now());
        let mut other = Club.fresh();
        assert!(matches!(pays(&mut *other, "cy", &mut once), Came::Open(Still::OnItsWay, _)));
        let mut twice = |other: &mut dyn Other, call: &Call| {
            if call.changes {
                other.answer(call, now());
            }
            other.answer(call, now())
        };
        assert!(matches!(pays(&mut *Club.fresh(), "ada", &mut twice), Came::Open(Still::TooOften, why) if why.contains("2 times")));
    }

    #[test]
    fn its_own_run_charges_what_is_still_owed_and_a_returned_debit_is_owed_again() {
        let mut other = Club.fresh();
        let mut say = |path: &str, body: Value| read(&other.answer(&Call::json(path, &body, true), now())).unwrap();
        say("/payments/new", json!({ "person": "ada", "amount_minor": 12_000, "note": "harbor-1" })).unwrap();
        assert_eq!(say("/payments/run", json!({})).unwrap()["charged"], 1, "Ada has paid, and Cy has not");
        assert_eq!(say("/payments/run", json!({})).unwrap()["charged"], 0);
        let cys = say("/payments/list", json!({ "person": "cy" })).unwrap();
        say("/payments/end", json!({ "id": cys[1]["id"], "returned": true })).unwrap();
        assert_eq!(say("/payments/run", json!({})).unwrap()["charged"], 1);
    }
}
