//! What Harbor does in another system while that system still decides.
//!
//! None of the systems looked at so far documents a way to have a repeated request recognised. So what got no answer is
//! looked up, and never sent again. For each thing it can do, a connector says how to look and from when "not there" counts.
//!
//! A connector has no network, no clock and no key. It says which call to make next, reads the reply and says what it
//! means. Whoever runs it makes the call and adds the key. So one connector works on a laptop, on AWS and in a test.

pub mod faults;
pub mod pretend;
pub mod trial;

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, PoisonError, RwLock};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::connectors::plain_id;

/// One change in the other system. Every id in it is the other system's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum Act {
    Book {
        person: String,
        session: String,
        /// Take a place in line when the class is full.
        or_wait: bool,
    },
    CancelBooking {
        booking: String,
        person: String,
        session: String,
    },
    ShowUp {
        booking: String,
        person: String,
        session: String,
        came: bool,
    },
    /// Somebody came in, and Harbor has already opened the door.
    WriteVisit {
        person: String,
        place: String,
        at: DateTime<Utc>,
    },
    /// Harbor gave this card out. From now on it opens the doors there as well.
    GiveCard {
        person: String,
        text: String,
        /// `card`, `band` or `barcode`.
        kind: String,
    },
    /// The card was switched off in Harbor, such as a lost one.
    EndCard {
        person: String,
        text: String,
    },
    AddPerson {
        /// Where they belong.
        club: String,
        details: Details,
    },
    ChangePerson {
        person: String,
        details: Details,
    },
    Join {
        person: String,
        plan: String,
        starts_on: NaiveDate,
        /// What the member was shown. Another price there is a refusal.
        price_minor: i64,
        currency: String,
    },
    Freeze {
        membership: String,
        /// Who holds it. Some systems find a membership only through its person.
        person: String,
        from: NaiveDate,
        until: NaiveDate,
    },
    EndFreeze {
        membership: String,
        person: String,
        on: NaiveDate,
    },
    CancelMembership {
        membership: String,
        person: String,
        last_day: NaiveDate,
    },
    /// Charges what somebody has on file there, for what they owe there. That system knows the debt, so it takes the
    /// money. Asked for more than they owe by now, it refuses.
    Pay {
        person: String,
        amount_minor: i64,
        currency: String,
    },
}

/// What is left out stays as it is there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Details {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub birth_date: Option<NaiveDate>,
    pub email: Option<String>,
    pub phone: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Book,
    CancelBooking,
    ShowUp,
    WriteVisit,
    GiveCard,
    EndCard,
    AddPerson,
    ChangePerson,
    Join,
    Freeze,
    EndFreeze,
    CancelMembership,
    Pay,
}

impl Act {
    /// Whose it is there, when it could come twice.
    pub fn payer(&self) -> Option<&str> {
        match self {
            Self::Pay { person, .. } | Self::Join { person, .. } => Some(person),
            _ => None,
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Book { .. } => Kind::Book,
            Self::CancelBooking { .. } => Kind::CancelBooking,
            Self::ShowUp { .. } => Kind::ShowUp,
            Self::WriteVisit { .. } => Kind::WriteVisit,
            Self::GiveCard { .. } => Kind::GiveCard,
            Self::EndCard { .. } => Kind::EndCard,
            Self::AddPerson { .. } => Kind::AddPerson,
            Self::ChangePerson { .. } => Kind::ChangePerson,
            Self::Join { .. } => Kind::Join,
            Self::Freeze { .. } => Kind::Freeze,
            Self::EndFreeze { .. } => Kind::EndFreeze,
            Self::CancelMembership { .. } => Kind::CancelMembership,
            Self::Pay { .. } => Kind::Pay,
        }
    }
}

impl Kind {
    /// Two of these are two of them there. Before one is sent, Harbor asks which ones are there with its mark.
    pub fn could_come_twice(self) -> bool {
        matches!(self, Self::Pay | Self::Join)
    }

    /// It decides what somebody pays. Then a payer has one at a time, it is never held back for later, and only a person
    /// says that it was not done, however sure Harbor is.
    pub fn is_money(self) -> bool {
        matches!(self, Self::Join | Self::Freeze | Self::EndFreeze | Self::CancelMembership | Self::Pay)
    }

    /// Harbor has done its part already, and nobody waits for the answer. So Harbor asks again when it was surely not done.
    pub fn is_news(self) -> bool {
        matches!(self, Self::WriteVisit | Self::GiveCard | Self::EndCard)
    }

    /// Money leaves somebody's account when it is done.
    pub fn takes_money(self) -> bool {
        matches!(self, Self::Pay | Self::Join)
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Book => "book",
            Self::CancelBooking => "cancel_booking",
            Self::ShowUp => "show_up",
            Self::WriteVisit => "write_visit",
            Self::GiveCard => "give_card",
            Self::EndCard => "end_card",
            Self::AddPerson => "add_person",
            Self::ChangePerson => "change_person",
            Self::Join => "join",
            Self::Freeze => "freeze",
            Self::EndFreeze => "end_freeze",
            Self::CancelMembership => "cancel_membership",
            Self::Pay => "pay",
        }
    }
}

/// A question. It is asked again freely, and no answer is never a no.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum Ask {
    /// Whose code or card this is.
    WhoHas {
        text: String,
        /// The person who had it by what Harbor has from this system. A system that lists the cards of a person can say more
        /// quickly whether it is still theirs. An answer of nobody means that it is a card of nobody any more.
        #[serde(default)]
        had_by: Option<String>,
    },
    MayEnter {
        person: String,
        /// The id of the door there. Empty when it is not known, and then this is only about the person.
        place: String,
    },
    /// The code this person shows at the door.
    CodeFor { person: String },
    /// Whether everything this person was charged there has ended, or a bank may still collect or return some of it.
    LastCharge { person: String },
    /// What programs asked for there that could come twice: every payment of this person, and every membership.
    Asked { person: String },
    /// Whether this membership has a last day there, and what is charged for it next.
    Goes { membership: String, person: String },
    /// Which of the rights that Harbor needs its key does not have.
    Rights,
}

/// How the key goes along. The connector itself never sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyIn {
    /// `Authorization: Basic`. The name is the setting called `user`, and the key is the password.
    Basic {
        user: &'static str,
    },
    /// `Authorization: Bearer`.
    Bearer,
    Header(&'static str),
}

/// Whether Harbor can find out how something ended when the answer was lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Find {
    /// "Not there" counts only this many seconds after it was sent. Before that it may still be on its way.
    After(u32),
    /// Looking can show that it is there. Not finding it says nothing, because nobody knows how late something may still
    /// arrive. Then a person looks. Says what to look at.
    WhenThere(&'static str),
    /// It cannot be looked up, and a person has to. Says what to look at.
    ByHand(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub struct Can {
    pub kind: Kind,
    pub find: Find,
}

/// Something the key has to be allowed in the other system, by the name it has there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Right {
    /// The kind of data it is for: `access`, `classes`, `people`, `memberships` or `payments`.
    pub area: &'static str,
    pub name: &'static str,
}

/// One call the connector may make. Any other is not made for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct May {
    /// The act it is for. Empty for looking and asking, which change nothing.
    pub act: Option<Kind>,
    pub method: &'static str,
    /// The path, with `{}` in place of an id.
    pub path: &'static str,
}

/// Whether a question is counted as a visit by the system that is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counts {
    /// Harbor writes no visit of its own.
    Yes,
    /// Harbor writes the visit.
    No,
    /// Nobody has found out. Harbor writes no visit, since it could be a second one, and shows staff how many may be missing.
    NotKnown,
}

#[derive(Clone, Debug)]
pub struct About {
    /// The same code as the connector's reading half.
    pub code: &'static str,
    pub name: &'static str,
    pub key: KeyIn,
    pub can: &'static [Can],
    /// Every call it makes.
    pub calls: &'static [May],
    /// It can say whose code something is.
    pub knows_codes: bool,
    /// What every code on a phone of this system begins with. Harbor knows one by it, and never lets anybody in for it alone,
    /// since everybody can write such a text.
    pub codes_begin: Option<&'static str>,
    /// It can say whether somebody may come in.
    pub knows_entry: bool,
    /// It says who may come in only for a door that is named by its id there. A yes for one door is none for another.
    pub needs_door: bool,
    /// It can say which code somebody shows.
    pub gives_codes: bool,
    /// The one call of the members' own app that gives the code of whoever is signed in there. It goes to one of [`Connector::members_hosts`],
    /// with the name and the sign-in of that member as `Authorization: Basic`. Empty when there is no such call.
    pub members: &'static [May],
    /// It can say whether what somebody was charged has ended.
    pub knows_charges: bool,
    /// Whether asking if somebody may come in writes a visit there.
    pub asking_is_a_visit: Counts,
    /// What the key needs to be allowed there, for the person who makes it.
    pub rights: &'static [Right],
    /// It can say which of them the key has.
    pub knows_rights: bool,
    /// What nobody could find out about this system, in sentences. Staff see it.
    pub unknown: &'static [&'static str],
}

impl About {
    pub fn can(&self, kind: Kind) -> Option<Find> {
        self.can.iter().find(|c| c.kind == kind).map(|c| c.find)
    }

    /// Whether Harbor asks this system for it. What takes money goes only to the invented one.
    pub fn passes(&self, kind: Kind) -> bool {
        self.can(kind).is_some() && (self.code == pretend::CODE || !kind.takes_money())
    }

    /// Whether this call is on the list, for this act or for looking and asking.
    pub fn allows(&self, act: Option<Kind>, call: &Call) -> bool {
        let path = call.path.split_once('?').map_or(call.path.as_str(), |(path, _)| path);
        self.calls.iter().any(|may| {
            let fits = if call.changes { may.act.is_some() && may.act == act } else { may.act.is_none() || may.act == act };
            fits && may.method == call.method && path_fits(may.path, path)
        })
    }
}

fn path_fits(listed: &str, path: &str) -> bool {
    let (listed, path): (Vec<_>, Vec<_>) = (listed.split('/').collect(), path.split('/').collect());
    listed.len() == path.len() && listed.iter().zip(&path).all(|(l, p)| if *l == "{}" { plain_id(p) } else { l == p })
}

/// What the club filled in for a system besides the key, by name.
pub type Settings = BTreeMap<String, String>;

/// What a connector knows besides the act.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub settings: &'a Settings,
    /// Harbor's own name for this command, for systems that keep a note with what is made.
    pub mark: &'a str,
    /// The time zone of the club, such as `America/New_York`, for systems that want the time on its clock. Empty when a
    /// question is about no club.
    pub time_zone: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub method: String,
    /// What follows the address the club gave. It starts with `/`, so a call cannot go anywhere else.
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// It may change something there. Without an answer to such a call nobody knows what happened.
    pub changes: bool,
}

impl Call {
    pub fn json(path: impl Into<String>, body: &Value, changes: bool) -> Self {
        Self {
            method: "POST".into(),
            path: path.into(),
            headers: vec![("content-type".into(), "application/json".into()), ("accept".into(), "application/json".into())],
            body: body.to_string(),
            changes,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub status: u16,
    pub body: String,
}

/// No reply came.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lost {
    /// False only when it is certain that nothing left, such as when no connection could be made.
    pub left: bool,
    pub words: String,
}

pub enum Step<T> {
    Send(Call),
    Say(T),
}

/// What was made or changed there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Made {
    /// Its id there, to read it back by.
    pub id: Option<String>,
    /// For a booking: a place in line and not in the class.
    pub waiting: bool,
    /// The place in line, when it is said.
    pub in_line: Option<i32>,
    /// What cancelling late or not coming cost there. None when the answer does not say.
    pub cost: Option<Cost>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    pub fee_minor: i64,
    /// The session counts as used.
    pub loses_session: bool,
}

/// Why something was refused. Programs go by it, so a reason is never renamed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    ClassFull,
    AlreadyBooked,
    BookingNotOpen,
    BookingClosed,
    PlanNeeded,
    LimitReached,
    Overlaps,
    Blocked,
    Owes,
    Unsigned,
    AlreadyCancelled,
    TooLate,
    /// It is no longer what the caller was shown, such as another price.
    ChangedMeanwhile,
    NotPossibleThere,
    /// Any reason that fits none of the others. The words say it.
    RefusedThere,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct No {
    pub reason: Reason,
    /// In plain words for the person who asked.
    pub words: String,
}

/// Why something that is there has no end yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Still {
    /// A bank has yet to collect it, or can still return it. Nobody can say how it ends before the bank does.
    OnItsWay,
    /// It is there more than once. Somebody has to give one back.
    TooOften,
    /// It was taken back there, so it is not done. A person tells whoever asked.
    TakenBack,
}

impl Still {
    pub fn text(self) -> &'static str {
        match self {
            Self::OnItsWay => "on_its_way",
            Self::TooOften => "too_often",
            Self::TakenBack => "taken_back",
        }
    }
}

/// What came of an act.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Came {
    Done(Made),
    Refused(No),
    /// It was turned away before anybody looked at it, such as for a wrong key. Nothing changed there.
    NotTaken(String),
    /// The key has no right to do this there. Nothing changed, and the same again would end the same way.
    NoRight(String),
    /// It is there, and its end is not. Says what to look at.
    Open(Still, String),
    /// The reply does not say. Nobody knows whether it was done.
    Unclear(String),
}

/// What looking for it found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Sight {
    There(Made),
    NotThere,
    /// As in [`Came::Open`].
    Open(Still, String),
    /// Looking did not settle it.
    Unclear(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Drawn {
    Qr,
    Code128,
}

/// Something a program asked for there, by the mark that came with it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marked {
    pub mark: String,
    pub act: Act,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Word {
    /// Empty only when it is certain that nobody there has it. A door refuses a copied card then. A system that knows
    /// only some kinds of codes answers `Unclear` for the others.
    Person(Option<String>),
    /// A code of a phone that was good a moment ago. The phone shows a new one.
    Old,
    Enter {
        allowed: bool,
        words: String,
    },
    Code {
        text: String,
        drawn: Drawn,
        good_until: Option<DateTime<Utc>>,
    },
    LastCharge {
        ended: bool,
    },
    /// Oldest first, with whatever mark each one has.
    Asked(Vec<Marked>),
    /// Without a last day it goes on. The next charge is only what the other system says itself.
    Goes {
        last_day: Option<NaiveDate>,
        next_charge_on: Option<NaiveDate>,
        next_charge_minor: Option<i64>,
    },
    /// The names of the rights the key does not have. Empty when it has all of them.
    Lacks(Vec<String>),
    Unclear(String),
}

/// The half of a connector that acts. `heard` are the replies so far, so a connector that needs two calls looks at how many
/// there are.
pub trait Connector: Send + Sync {
    fn about(&self) -> About;
    fn act(&self, place: Place<'_>, act: &Act, heard: &[Reply]) -> Step<Came>;
    /// Looks for what an act would have made. It never changes anything there.
    fn find(&self, place: Place<'_>, act: &Act, asked_at: DateTime<Utc>, heard: &[Reply]) -> Step<Sight>;
    fn ask(&self, place: Place<'_>, ask: &Ask, heard: &[Reply]) -> Step<Word>;
    /// The code in the reply to the call in [`About::members`].
    fn members_code(&self, _: &Reply) -> Option<String> {
        None
    }
    /// Every host where the members' own app asks this club's system. A member's sign-in is shown to no other.
    fn members_hosts(&self, _: &Settings) -> Vec<String> {
        Vec::new()
    }
    /// Whether somebody who signs in there under this name is this person. It compares the one id of that person there, and
    /// never an email or anything else that two people can share.
    fn is_called(&self, _person: &str, _name: &str) -> bool {
        false
    }
}

/// Whose sign-in something is, as another system says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignedIn {
    /// Its id there.
    As(String),
    /// It is good for nobody, or not for the one who was named.
    Nobody,
    /// The answer does not say.
    Unclear,
}

/// Asks the other system whose sign-in this is, in two steps that have to agree: the members' address gives the code of
/// whoever is signed in, and the system itself says whose code that is. The name that came with it has to be that person's.
/// The code goes no further than this.
pub async fn whose_sign_in<M, A, S, R>(it: &dyn Connector, place: Place<'_>, name: &str, member: M, ask: S) -> Ended<SignedIn>
where
    M: FnOnce(Call) -> A,
    A: Future<Output = Result<Reply, Lost>>,
    S: FnMut(Call) -> R,
    R: Future<Output = Result<Reply, Lost>>,
{
    let about = it.about();
    // Only a code that ends by itself shows that somebody is signed in now.
    let (Some(may), Some(begins)) = (about.members.first(), about.codes_begin) else { return Ended::Said(SignedIn::Nobody) };
    let call = Call {
        method: may.method.into(),
        path: may.path.into(),
        headers: vec![("accept".into(), "application/json".into())],
        body: String::new(),
        changes: false,
    };
    let reply = match member(call).await {
        Ok(reply) => reply,
        Err(lost) => return Ended::NotReached(lost.words),
    };
    if matches!(reply.status, 401 | 403) {
        return Ended::Said(SignedIn::Nobody);
    }
    let code = it.members_code(&reply).filter(|code| reply.status == 200 && code.starts_with(begins) && code.len() <= 200);
    let Some(text) = code else { return Ended::Said(SignedIn::Unclear) };
    let question = Ask::WhoHas { text, had_by: None };
    match talk(|heard| it.ask(place, &question, heard), ask).await {
        Ended::Said(Word::Person(Some(person))) if it.is_called(&person, name) => Ended::Said(SignedIn::As(person)),
        Ended::Said(Word::Person(_) | Word::Old) => Ended::Said(SignedIn::Nobody),
        Ended::Said(_) => Ended::Said(SignedIn::Unclear),
        Ended::NotReached(why) | Ended::NotKnown(why) => Ended::NotReached(why),
    }
}

static ADDED: RwLock<Vec<Arc<dyn Connector>>> = RwLock::new(Vec::new());

/// Adds a connector that is not part of Harbor. The program that runs Harbor does it once, when it starts.
pub fn add(it: Arc<dyn Connector>) {
    ADDED.write().unwrap_or_else(PoisonError::into_inner).push(it);
}

pub fn find(code: &str) -> Option<Arc<dyn Connector>> {
    if code == pretend::CODE {
        return Some(Arc::new(pretend::Pretend));
    }
    ADDED.read().unwrap_or_else(PoisonError::into_inner).iter().find(|c| c.about().code == code).cloned()
}

/// How a talk ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Ended<T> {
    Said(T),
    /// Nothing that could change anything was sent.
    NotReached(String),
    /// Something that may change things was sent, and nobody knows what came of it.
    NotKnown(String),
}

/// A connector that asks for more calls than this is going in circles.
const MOST_CALLS: usize = 8;

/// Makes one call after the other until the connector has its answer.
pub async fn talk<T, F, S, R>(mut next: F, mut send: S) -> Ended<T>
where
    F: FnMut(&[Reply]) -> Step<T>,
    S: FnMut(Call) -> R,
    R: Future<Output = Result<Reply, Lost>>,
{
    let mut heard = Vec::new();
    let mut may_have_changed = false;
    let end = |changed: bool, words: String| if changed { Ended::NotKnown(words) } else { Ended::NotReached(words) };
    loop {
        let call = match next(&heard) {
            Step::Say(answer) => return Ended::Said(answer),
            Step::Send(call) => call,
        };
        if heard.len() == MOST_CALLS || !call.path.starts_with('/') {
            return end(may_have_changed, "The connector asked for a call it may not make.".into());
        }
        let changes = call.changes;
        match send(call).await {
            Ok(reply) => heard.push(reply),
            Err(lost) => return end(may_have_changed || (changes && lost.left), lost.words),
        }
        may_have_changed |= changes;
    }
}
