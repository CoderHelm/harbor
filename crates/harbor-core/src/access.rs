//! Who may come in. The server and a door that has lost its link both decide here,
//! so the two can never disagree about the same facts.

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, Timelike, Utc};
use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::phone_code::{self, PhoneCode, Seen, is_phone_code};
use crate::zone::Zone;

/// Days and hours a plan opens the door, by the club's own clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hours {
    /// 1 is Monday and 7 is Sunday.
    pub days: Vec<u32>,
    /// Minutes after midnight.
    pub opens: u32,
    pub closes: u32,
}

/// One plan a person is covered by, as it stands at one club.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    pub plan: String,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
    /// Frozen with no dates written down.
    #[serde(default)]
    pub frozen: bool,
    #[serde(default)]
    pub freezes: Vec<(NaiveDate, Option<NaiveDate>)>,
    /// When it opens this club. Empty when it does not.
    pub hours: Vec<Hours>,
}

/// A place somebody holds in a class at the club. It opens the door for that class, whatever the hours of their plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub class: String,
    /// When the class begins and ends, by the club's own clock.
    pub starts: NaiveDateTime,
    pub ends: NaiveDateTime,
}

impl Place {
    /// How long before the class they may come in.
    pub const EARLY_MINUTES: i64 = 30;

    fn opens(&self, at: NaiveDateTime) -> bool {
        self.starts - Duration::minutes(Self::EARLY_MINUTES) <= at && at < self.ends
    }
}

/// Everything the decision rests on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    pub closed: bool,
    /// Why somebody at the club stopped them from coming in.
    pub blocked: Option<String>,
    /// What is overdue, in words, when the club wants the desk to speak about it first.
    pub owes: Option<String>,
    /// Papers that must be signed before coming in.
    pub unsigned: Vec<String>,
    pub holds: Vec<Hold>,
    pub places: Vec<Place>,
    /// The clock of the club is not certain, so nobody is refused by a day or an hour that may be another one.
    pub clock_unsure: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct EntryDecision {
    pub allowed: bool,
    /// `ok`, `booked` when a class lets them in and not their plan, or why not: `closed`, `blocked`, `no_membership`, `ended`, `not_started`, `other_club`, `frozen`, `outside_hours`, `owes`, `unsigned`, `unknown`, `code_old`, `code_used`, `clock_wrong`, `pass_ended`, `card_ended`, `not_on_list`. At the desk also `photo` when all that is missing is a photo.
    /// Where another system decides also `refused_there`, `ask_desk`, `copy_old`, `two_people` and `not_here_yet`.
    pub reason: String,
    /// The same in a sentence for the person at the desk.
    pub words: String,
    /// The plan the answer rests on, when there is one.
    pub plan: Option<String>,
    /// The last day of that plan, when it has one.
    pub until: Option<NaiveDate>,
}

impl EntryDecision {
    pub fn no(reason: &str, words: impl Into<String>) -> Self {
        Self { allowed: false, reason: reason.into(), words: words.into(), plan: None, until: None }
    }

    fn of(self, hold: &Hold) -> Self {
        Self { plan: Some(hold.plan.clone()), ..self }
    }
}

fn clock(minute: u32) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// `at` is the club's own clock. While that is not certain, a plan that is good at any hour within a day of it is good now.
pub fn decide(facts: &Facts, at: NaiveDateTime) -> EntryDecision {
    let now = decide_at(facts, at);
    if now.allowed || !facts.clock_unsure {
        return now;
    }
    (-24..=24).map(|h| decide_at(facts, at + Duration::hours(h))).find(|d| d.allowed).unwrap_or(now)
}

fn decide_at(facts: &Facts, at: NaiveDateTime) -> EntryDecision {
    if facts.closed {
        return EntryDecision::no("closed", "This record is closed.");
    }
    if let Some(why) = &facts.blocked {
        return EntryDecision::no("blocked", format!("There is a restriction on this account. {why}"));
    }
    let today = at.date();
    let minute = at.hour() * 60 + at.minute();
    let day = at.weekday().number_from_monday();
    // Of everything that says no, the one staff can do most about is told.
    let mut best: (u8, EntryDecision) = (0, EntryDecision::no("no_membership", "No membership."));
    let mut open: Option<&Hold> = None;
    for h in &facts.holds {
        let freeze = h.freezes.iter().find(|(from, to)| *from <= today && to.is_none_or(|t| t >= today));
        let no = if h.to.is_some_and(|t| t < today) {
            (1, EntryDecision::no("ended", format!("{} ended on {}.", h.plan, h.to.unwrap_or(today))))
        } else if h.hours.is_empty() {
            (2, EntryDecision::no("other_club", format!("{} is not valid at this club.", h.plan)))
        } else if h.from > today {
            (3, EntryDecision::no("not_started", format!("{} starts on {}.", h.plan, h.from)))
        } else if h.frozen || freeze.is_some() {
            let until = freeze.and_then(|f| f.1);
            (4, EntryDecision::no("frozen", until.map_or(format!("{} is frozen.", h.plan), |d| format!("{} is frozen until {d}.", h.plan))))
        } else if h.hours.iter().any(|w| w.days.contains(&day) && w.opens <= minute && minute < w.closes) {
            if open.is_none_or(|o| o.to.is_some_and(|t| h.to.is_none_or(|n| n > t))) {
                open = Some(h);
            }
            continue;
        } else {
            let times = h.hours.iter().filter(|w| w.days.contains(&day)).map(|w| format!("{} to {}", clock(w.opens), clock(w.closes))).collect::<Vec<_>>();
            let words = if times.is_empty() {
                format!("{} does not include today.", h.plan)
            } else {
                format!("{} is valid from {} today.", h.plan, times.join(" and "))
            };
            (5, EntryDecision::no("outside_hours", words))
        };
        if no.0 > best.0 {
            // What has ended is no plan any more.
            best = if no.0 == 1 { no } else { (no.0, no.1.of(h)) };
        }
    }
    let yes = match (open, facts.places.iter().filter(|p| p.opens(at)).min_by_key(|p| p.starts)) {
        (Some(hold), _) => EntryDecision { allowed: true, reason: "ok".into(), words: hold.plan.clone(), plan: Some(hold.plan.clone()), until: hold.to },
        (None, Some(p)) => EntryDecision {
            allowed: true,
            reason: "booked".into(),
            words: format!("Booked for {} at {}.", p.class, p.starts.format("%H:%M")),
            plan: None,
            until: None,
        },
        (None, None) => return best.1,
    };
    let stops = |no: EntryDecision| EntryDecision { plan: yes.plan.clone(), ..no };
    if let Some(owes) = &facts.owes {
        return stops(EntryDecision::no("owes", owes));
    }
    if let Some(first) = facts.unsigned.first() {
        let more = if facts.unsigned.len() > 1 { format!(" and {} more", facts.unsigned.len() - 1) } else { String::new() };
        return stops(EntryDecision::no("unsigned", format!("To sign first: {first}{more}.")));
    }
    yes
}

const LETTERS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const CODE: &str = "HB1";
/// The person, the second it was made, and the signature.
const CODE_BYTES: usize = 84;
/// A phone and a door may disagree about the time by this much.
const CLOCKS_DIFFER: i64 = 20;

/// Capital letters and digits only: every scanner types them the same way on every keyboard.
pub(crate) fn write32(bytes: &[u8]) -> String {
    let (mut out, mut hold, mut bits) = (String::new(), 0u32, 0);
    for b in bytes {
        hold = (hold << 8) | u32::from(*b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(LETTERS[(hold >> bits) as usize & 31] as char);
        }
    }
    if bits > 0 {
        out.push(LETTERS[(hold << (5 - bits)) as usize & 31] as char);
    }
    out
}

pub(crate) fn read32(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut hold, mut bits) = (Vec::new(), 0u32, 0);
    for c in text.bytes() {
        let value = LETTERS.iter().position(|l| *l == c.to_ascii_uppercase())? as u32;
        hold = (hold << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((hold >> bits) as u8);
        }
    }
    Some(out)
}

fn code_message(person: Uuid, at: u32) -> Vec<u8> {
    [b"harbor entry code 1".as_slice(), person.as_bytes(), &at.to_be_bytes()].concat()
}

/// A code for a member's phone. It says who and when, and only Harbor can write one.
pub fn write_code(key: &Ed25519KeyPair, person: Uuid, at: DateTime<Utc>) -> String {
    let at = at.timestamp() as u32;
    let signed = key.sign(&code_message(person, at));
    format!("{CODE}{}", write32(&[person.as_bytes().as_slice(), &at.to_be_bytes(), signed.as_ref()].concat()))
}

pub fn is_code(text: &str) -> bool {
    text.len() > 100 && text.get(..3).is_some_and(|t| t.eq_ignore_ascii_case(CODE))
}

/// Only a part of a card or a code came from the scanner.
pub fn cut_short() -> EntryDecision {
    EntryDecision::no("not_read", "The card didn't scan completely. Please scan it again, slowly.")
}

/// Whether this can only be a part of a code of Harbor, or of a card of a club that said how long its cards are.
pub fn is_part(text: &str, card_lengths: &[i32]) -> bool {
    let after = |p: &str| text.get(..p.len()).filter(|t| t.eq_ignore_ascii_case(p)).map(|_| &text[p.len()..]);
    // The lines of a guest's code always stand at the same places. A club may have lines in its own numbers elsewhere.
    let of_guest = |rest: &str| {
        (9..36).contains(&rest.len()) && rest.bytes().enumerate().all(|(n, b)| if [8, 13, 18, 23].contains(&n) { b == b'-' } else { b.is_ascii_hexdigit() })
    };
    let letters = text.chars().count() as i32;
    after(CODE).is_some() || after("GP").is_some_and(of_guest) || (!card_lengths.contains(&letters) && card_lengths.iter().any(|l| *l > letters))
}

/// Who a code belongs to, or why it is no good.
pub fn read_code(public_keys: &[Vec<u8>], text: &str, seconds: i64, now: DateTime<Utc>) -> Result<Uuid, EntryDecision> {
    let forged = || EntryDecision::no("unknown", "We don't recognize this code.");
    if is_code(text) && text.len() != CODE.len() + (CODE_BYTES * 8).div_ceil(5) {
        return Err(cut_short());
    }
    let bytes = read32(text.get(3..).unwrap_or_default()).filter(|b| b.len() == CODE_BYTES).ok_or_else(forged)?;
    let (person, at, signed) = (&bytes[..16], &bytes[16..20], &bytes[20..]);
    let person = Uuid::from_slice(person).map_err(|_| forged())?;
    let at = u32::from_be_bytes([at[0], at[1], at[2], at[3]]);
    let message = code_message(person, at);
    if !public_keys.iter().any(|k| UnparsedPublicKey::new(&ED25519, k).verify(&message, signed).is_ok()) {
        return Err(forged());
    }
    let old = now.timestamp() - i64::from(at);
    if old > seconds + CLOCKS_DIFFER || old < -CLOCKS_DIFFER {
        return Err(EntryDecision::no("code_old", "This code has expired. Open the app again for a new one."));
    }
    Ok(person)
}

/// One person a door may open for without asking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Listed {
    pub id: Uuid,
    /// Fingerprints of their cards, never the numbers.
    pub cards: Vec<String>,
    /// The phones that may show a code for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phones: Vec<Phone>,
    pub holds: Vec<Hold>,
    /// The classes they have a place in while the list is good.
    #[serde(default)]
    pub places: Vec<Place>,
}

/// The public half of a phone's key. It checks codes and makes none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Phone {
    pub pass: Uuid,
    /// 65 bytes, written with the digits 0 to 9 and a to f. Empty for an app that signs nothing, and then only Harbor's codes work.
    pub key: String,
    /// The list may be good for longer than the sign-in of this phone, or than a child is a child.
    pub until: DateTime<Utc>,
}

/// What a machine keeps so that doors work while the link is down.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AllowList {
    pub club: Uuid,
    pub time_zone: String,
    pub issued_at: DateTime<Utc>,
    pub good_until: DateTime<Utc>,
    pub code_seconds: i64,
    /// How long Harbor may take to answer a scan, when it asks another system first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u32>,
    pub salt: String,
    pub people: Vec<Listed>,
}

/// The list as it travels: the exact text that was signed, and the signature over it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SignedList {
    pub list: String,
    pub signature: String,
}

fn list_message(list: &str) -> Vec<u8> {
    [b"harbor allow list 1".as_slice(), list.as_bytes()].concat()
}

pub fn sign_list(key: &Ed25519KeyPair, list: &AllowList) -> Result<SignedList, serde_json::Error> {
    let list = serde_json::to_string(list)?;
    let signature = hex::encode(key.sign(&list_message(&list)).as_ref());
    Ok(SignedList { list, signature })
}

/// The list, when Harbor signed it and it is for this club.
pub fn open_list(public_key: &[u8], club: Uuid, signed: &SignedList) -> Result<AllowList, &'static str> {
    let signature = hex::decode(&signed.signature).map_err(|_| "the signature cannot be read")?;
    UnparsedPublicKey::new(&ED25519, public_key).verify(&list_message(&signed.list), &signature).map_err(|_| "the list was not signed by this Harbor")?;
    let list: AllowList = serde_json::from_str(&signed.list).map_err(|_| "the list cannot be read")?;
    if list.club != club {
        return Err("the list is for another club");
    }
    Ok(list)
}

pub fn card_print(salt: &str, card: &str) -> String {
    let mut print = hex::encode(Sha256::digest(format!("{salt}\n{}", card.trim().to_lowercase())));
    print.truncate(32);
    print
}

/// Decides from the list alone. `seen` is what this door read before, so that a code opens it once.
pub fn decide_offline(list: &AllowList, public_key: &[u8], seen: &mut Seen, text: &str, now: DateTime<Utc>) -> (Option<Uuid>, EntryDecision) {
    // A clock set back would make an old list good again, so a list from the future is refused too.
    if now > list.good_until || now + chrono::Duration::minutes(10) < list.issued_at {
        return (None, EntryDecision::no("not_on_list", "This door has been offline too long. Please go to the front desk."));
    }
    let found = if is_code(text) {
        match read_code(&[public_key.to_vec()], text, list.code_seconds, now) {
            Ok(person) => list.people.iter().find(|p| p.id == person).ok_or(Some(person)),
            Err(no) => return (None, no),
        }
    } else if is_phone_code(text) {
        let Some(code) = PhoneCode::read(text) else { return (None, phone_code::unknown()) };
        let owner = list.people.iter().find_map(|p| p.phones.iter().find(|f| f.pass == code.pass).map(|f| (p, f)));
        let Some((person, phone)) = owner else {
            return (None, EntryDecision::no("not_on_list", "Not on the list this door has. Ask at the desk."));
        };
        let checked = match code.harbors {
            true => code.check_harbors(&[public_key.to_vec()], true, now),
            false => code.check(&hex::decode(&phone.key).unwrap_or_default(), now),
        };
        if let Err(no) = checked {
            // Without the right signature anybody may have made it.
            return ((no.reason != "unknown").then_some(person.id), no);
        }
        if now >= phone.until {
            return (Some(person.id), phone_code::ended());
        }
        if !seen.may(&code, now) {
            return (Some(person.id), phone_code::used());
        }
        Ok(person)
    } else {
        let print = card_print(&list.salt, text);
        list.people.iter().find(|p| p.cards.contains(&print)).ok_or(None)
    };
    match found {
        Err(person) => (person, EntryDecision::no("not_on_list", "This door can't confirm your check-in. Please go to the front desk.")),
        Ok(p) => {
            // A machine that does not know this zone yet has no clock to refuse anybody by.
            let zone: Option<Zone> = list.time_zone.parse().ok();
            let facts = Facts { holds: p.holds.clone(), places: p.places.clone(), clock_unsure: zone.is_none(), ..Default::default() };
            (Some(p.id), decide(&facts, zone.map_or(now.naive_utc(), |z| now.with_timezone(&z).naive_local())))
        }
    }
}

/// What a machine is given once, when it is paired.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Paired {
    pub machine_id: Uuid,
    pub name: String,
    pub club_id: Uuid,
    pub club: String,
    /// Its own key. It is shown to nobody and works for this club's doors and nothing else.
    pub key: String,
    /// Checks codes and allow lists.
    pub public_key: String,
    /// The last number taken from it. A machine that is paired again counts on from here.
    pub sequence: i64,
}

/// Someone who came to a machine. The machine numbers them, and Harbor takes each number once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct MachineEntry {
    pub id: Uuid,
    pub sequence: i64,
    pub person_id: Option<Uuid>,
    pub let_in: bool,
    /// `code` or `card`.
    pub how: String,
    pub reason: String,
    pub words: String,
    pub offline: bool,
    pub happened_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Device {
    pub name: String,
    /// `scanner` or `door`.
    pub kind: String,
    pub working: bool,
    pub detail: Option<String>,
}

/// How a machine is doing.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MachineReport {
    pub program_version: String,
    pub platform: String,
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MachineCheck {
    /// What the scanner read.
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MachineAnswer {
    pub person_id: Option<Uuid>,
    pub decision: EntryDecision,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EntriesTaken {
    /// Every entry up to this number is safe in Harbor.
    pub sequence: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::KeyPair;

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }
    fn at(text: &str) -> NaiveDateTime {
        text.parse().unwrap()
    }
    fn hold(from: &str, to: Option<&str>) -> Hold {
        let hours = vec![Hours { days: (1..=7).collect(), opens: 0, closes: 1440 }];
        Hold { plan: "One Club".into(), from: day(from), to: to.map(day), frozen: false, freezes: vec![], hours }
    }
    fn key() -> Ed25519KeyPair {
        Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap().as_ref()).unwrap()
    }

    #[test]
    fn a_clock_that_is_not_certain_refuses_nobody_for_a_day_or_an_hour() {
        let noon = at("2030-06-05T12:00:00");
        let says = |facts: Facts| decide(&Facts { clock_unsure: true, ..facts }, noon).reason;
        let holds = |h: Hold| Facts { holds: vec![h], ..Default::default() };
        let good = hold("2030-01-01", None);
        assert_eq!(says(holds(hold("2030-01-01", Some("2030-06-04")))), "ok");
        assert_eq!(says(holds(hold("2030-06-06", None))), "ok");
        assert_eq!(says(holds(Hold { hours: vec![Hours { days: vec![3], opens: 780, closes: 1440 }], ..good.clone() })), "ok");
        assert_eq!(says(holds(Hold { freezes: vec![(day("2030-06-05"), Some(day("2030-06-30")))], ..good.clone() })), "ok");
        // What no clock changes stays as it is.
        assert_eq!(says(holds(hold("2030-01-01", Some("2030-06-02")))), "ended");
        assert_eq!(says(holds(Hold { hours: vec![], ..good.clone() })), "other_club");
        assert_eq!(says(Facts { blocked: Some("Took a towel.".into()), ..holds(good.clone()) }), "blocked");
        assert_eq!(says(Facts::default()), "no_membership");
    }

    #[test]
    fn each_no_has_its_reason() {
        let noon = at("2030-06-05T12:00:00"); // a Wednesday
        let says = |holds: Vec<Hold>| decide(&Facts { holds, ..Default::default() }, noon).reason;
        let good = hold("2030-01-01", None);
        assert_eq!(says(vec![]), "no_membership");
        assert_eq!(says(vec![good.clone()]), "ok");
        assert_eq!(says(vec![hold("2030-01-01", Some("2030-06-05"))]), "ok");
        assert_eq!(says(vec![hold("2030-01-01", Some("2030-06-04"))]), "ended");
        assert_eq!(says(vec![hold("2030-06-06", None)]), "not_started");
        assert_eq!(says(vec![Hold { hours: vec![], ..good.clone() }]), "other_club");
        assert_eq!(says(vec![Hold { frozen: true, ..good.clone() }]), "frozen");
        assert_eq!(says(vec![Hold { freezes: vec![(day("2030-06-05"), Some(day("2030-06-05")))], ..good.clone() }]), "frozen");
        assert_eq!(says(vec![Hold { freezes: vec![(day("2030-05-05"), Some(day("2030-06-04")))], ..good.clone() }]), "ok");
        let off_peak = Hold { hours: vec![Hours { days: vec![1, 2, 3, 4, 5], opens: 600, closes: 720 }], ..good.clone() };
        assert_eq!(says(vec![off_peak.clone()]), "outside_hours");
        // One good plan is enough, whatever the others say.
        assert_eq!(says(vec![off_peak, hold("2020-01-01", Some("2021-01-01")), good.clone()]), "ok");
        let owes = Facts { owes: Some("Owes 129.00 USD.".into()), unsigned: vec!["Waiver".into()], holds: vec![good], ..Default::default() };
        assert_eq!((decide(&owes, noon).reason.as_str(), decide(&owes, noon).plan.as_deref()), ("owes", Some("One Club")));
        assert_eq!(decide(&Facts { owes: None, ..owes.clone() }, noon).reason, "unsigned");
        assert_eq!(decide(&Facts { blocked: Some("Took a towel.".into()), ..owes.clone() }, noon).reason, "blocked");
        assert_eq!(decide(&Facts { closed: true, ..owes }, noon).reason, "closed");
    }

    #[test]
    fn a_place_in_a_class_opens_the_door_for_that_class() {
        let class = Place { class: "Strength Hour".into(), starts: at("2030-06-05T07:15:00"), ends: at("2030-06-05T08:15:00") };
        let off_peak = Hold { hours: vec![Hours { days: vec![1, 2, 3, 4, 5], opens: 600, closes: 960 }], ..hold("2030-01-01", None) };
        let facts = Facts { holds: vec![off_peak], places: vec![class.clone()], ..Default::default() };
        let says = |facts: &Facts, clock: &str| decide(facts, at(&format!("2030-06-05T{clock}"))).reason;
        for (clock, reason) in
            [("06:44:59", "outside_hours"), ("06:45:00", "booked"), ("08:14:59", "booked"), ("08:15:00", "outside_hours"), ("10:00:00", "ok")]
        {
            assert_eq!(says(&facts, clock), reason, "{clock}");
        }
        let yes = decide(&facts, at("2030-06-05T07:07:00"));
        assert_eq!((yes.allowed, yes.words.as_str(), yes.plan), (true, "Booked for Strength Hour at 07:15.", None));
        // Somebody with a pack has no plan at all.
        assert_eq!(says(&Facts { places: vec![class], ..Default::default() }, "07:07:00"), "booked");
        // Whatever stops a member stops somebody with a place.
        assert_eq!(says(&Facts { owes: Some("Overdue: 45.00 USD.".into()), ..facts.clone() }, "07:07:00"), "owes");
        assert_eq!(says(&Facts { unsigned: vec!["Waiver".into()], ..facts.clone() }, "07:07:00"), "unsigned");
        assert_eq!(says(&Facts { blocked: Some("House rules.".into()), ..facts.clone() }, "07:07:00"), "blocked");
        assert_eq!(says(&Facts { closed: true, ..facts }, "07:07:00"), "closed");
    }

    #[test]
    fn a_code_is_good_for_a_short_while_and_cannot_be_made_up() {
        let (key, other, now, who) = (key(), key(), Utc::now(), Uuid::now_v7());
        let keys = [key.public_key().as_ref().to_vec()];
        let code = write_code(&key, who, now);
        assert!(is_code(&code) && code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()));
        let after = |s| now + chrono::Duration::seconds(s);
        assert_eq!(read_code(&keys, &code, 30, after(45)), Ok(who));
        assert_eq!(read_code(&keys, &code.to_lowercase(), 30, now), Ok(who));
        assert_eq!(read_code(&keys, &code, 30, after(51)).unwrap_err().reason, "code_old");
        assert_eq!(read_code(&keys, &code, 30, after(-21)).unwrap_err().reason, "code_old");
        assert_eq!(read_code(&keys, &write_code(&other, who, now), 30, now).unwrap_err().reason, "unknown");
        let mut changed = code.into_bytes();
        changed[10] = if changed[10] == b'A' { b'B' } else { b'A' };
        let code = String::from_utf8(changed).unwrap();
        assert_eq!(read_code(&keys, &code, 30, now).unwrap_err().reason, "unknown");
        assert_eq!(read_code(&keys, &code[..130], 30, now).unwrap_err().reason, "not_read", "the end is missing");
        for junk in ["", "HB1", "TW1000007", "HB1é"] {
            assert!(!is_code(junk) && read_code(&keys, junk, 30, now).is_err(), "{junk}");
        }
    }

    #[test]
    fn a_part_of_a_card_is_not_taken_for_a_card_nobody_has() {
        for part in ["HB1AGRKP5", "hb1", "GP019b1c30-77aa-7"] {
            assert!(is_part(part, &[]), "{part}");
        }
        for whole in ["10048213", "TW1000007", "GP-14", "GP14-0012-7", "GP2000"] {
            assert!(!is_part(whole, &[]), "without a length nobody can tell: {whole}");
        }
        assert!(is_part("10048", &[8]) && is_part("100482", &[5, 8]));
        assert!(!is_part("10048213", &[8]) && !is_part("10048", &[5, 8]) && !is_part("4006381333931", &[8]));
    }

    #[test]
    fn a_list_works_alone_until_it_is_old() {
        let (key, now, club, who) = (key(), Utc::now(), Uuid::now_v7(), Uuid::now_v7());
        let public = key.public_key().as_ref().to_vec();
        let salt = Uuid::now_v7().to_string();
        let card = card_print(&salt, "TW0007");
        let list = AllowList {
            club,
            time_zone: "America/New_York".into(),
            issued_at: now,
            good_until: now + chrono::Duration::hours(24),
            code_seconds: 30,
            wait_ms: None,
            salt,
            people: vec![Listed { id: who, cards: vec![card], phones: vec![], holds: vec![hold("2020-01-01", None)], places: vec![] }],
        };
        let signed = sign_list(&key, &list).unwrap();
        assert!(!signed.list.contains("TW0007"));
        assert_eq!(open_list(&public, club, &signed).unwrap(), list);
        assert!(open_list(&public, Uuid::now_v7(), &signed).is_err());
        let changed = SignedList { list: signed.list.replace("2020", "2019"), ..signed };
        assert!(open_list(&public, club, &changed).is_err());

        let ask = |text: &str, when| decide_offline(&list, &public, &mut Seen::default(), text, when);
        assert_eq!((ask("tw0007 ", now).0, ask("tw0007", now).1.allowed), (Some(who), true));
        assert!(ask(&write_code(&key, who, now), now).1.allowed);
        assert_eq!(ask(&write_code(&key, club, now), now).1.reason, "not_on_list");
        assert_eq!(ask("nobody", now).1.reason, "not_on_list");
        assert!(!ask("tw0007", now + chrono::Duration::hours(25)).1.allowed);
        assert!(!ask("tw0007", now - chrono::Duration::hours(1)).1.allowed);
    }
}
