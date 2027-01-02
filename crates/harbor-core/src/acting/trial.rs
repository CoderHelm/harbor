//! What every connector has to pass, also one that is written outside Harbor. Call [`passes`] in a test, with something that
//! plays the other system: it reads the calls the connector makes and gives the answers the real one would.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use chrono::{DateTime, Duration, Utc};

use super::faults::{Fault, Faulty, Other};
use super::*;

/// What plays the other system.
pub trait Stand {
    /// The same each time.
    fn fresh(&self) -> Box<dyn Other>;
    /// At least one of each kind the connector can do that is done, and one that is refused.
    fn cases(&self) -> Vec<Case>;
    fn asks(&self) -> Vec<(Ask, Word)>;
    fn now(&self) -> DateTime<Utc>;
    fn settings(&self) -> Settings {
        Settings::new()
    }
    fn time_zone(&self) -> String {
        "America/New_York".into()
    }
}

pub struct Case {
    pub name: &'static str,
    pub act: Act,
    /// Empty when it is done.
    pub refused: Option<Reason>,
}

impl Case {
    pub fn done(name: &'static str, act: Act) -> Self {
        Self { name, act, refused: None }
    }

    pub fn refused(name: &'static str, act: Act, why: Reason) -> Self {
        Self { name, act, refused: Some(why) }
    }
}

/// Nothing here waits for anything, so one look is enough.
pub(super) fn at_once<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => unreachable!("a pretend call does not wait"),
    }
}

struct Try<'a> {
    connector: &'a dyn Connector,
    settings: Settings,
    time_zone: String,
    world: Faulty<Box<dyn Other>>,
    now: DateTime<Utc>,
    /// What goes wrong hits the calls an act only looks with. Otherwise it hits the first one that changes something.
    looks_fail: bool,
    /// It sent something that changes something.
    changing: bool,
}

impl<'a> Try<'a> {
    fn new(connector: &'a dyn Connector, stand: &dyn Stand, faults: &[Fault]) -> Self {
        Self {
            connector,
            settings: stand.settings(),
            time_zone: stand.time_zone(),
            world: Faulty::new(stand.fresh(), faults.iter().copied()),
            now: stand.now(),
            looks_fail: false,
            changing: false,
        }
    }

    fn run<T>(&mut self, name: &str, act: Option<Kind>, next: impl Fn(&dyn Connector, Place<'_>, &[Reply]) -> Step<T>) -> Ended<T> {
        let (may_change, about) = (act.is_some(), self.connector.about());
        let place = Place { settings: &self.settings, mark: "harbor-1", time_zone: &self.time_zone };
        let (connector, world, now, spared) = (self.connector, &mut self.world, self.now, may_change && !self.looks_fail);
        let changing = &mut self.changing;
        at_once(talk(
            |heard| next(connector, place, heard),
            |call| {
                assert!(call.path.starts_with('/') && !call.path.contains("://"), "{name}: a call names a place to go to, and no other system");
                assert!(may_change || !call.changes, "{name}: looking and asking change nothing");
                assert!(about.allows(act, &call), "{name}: {} {} is not in the connector's list of calls", call.method, call.path);
                *changing |= call.changes;
                let named = |h: &str| call.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(h));
                assert!(!named("authorization") && !named("cookie"), "{name}: the key is added by whoever makes the call");
                std::future::ready(if spared && !call.changes { Ok(world.other.answer(&call, now)) } else { world.send(&call, now) })
            },
        ))
    }

    fn act(&mut self, case: &Case) -> Ended<Came> {
        self.run(case.name, Some(case.act.kind()), |c, place, heard| c.act(place, &case.act, heard))
    }

    fn find(&mut self, case: &Case) -> Ended<Sight> {
        let asked = self.now;
        self.run(case.name, None, |c, place, heard| c.find(place, &case.act, asked, heard))
    }
}

/// # Panics
/// When the connector does something no connector may do. The message says what.
pub fn passes(connector: &dyn Connector, stand: &dyn Stand) {
    let about = connector.about();
    let cases = stand.cases();
    for can in about.can {
        assert!(cases.iter().any(|c| c.act.kind() == can.kind && c.refused.is_none()), "there is no case in which {:?} is done", can.kind);
    }
    for case in &cases {
        let find = about.can(case.act.kind()).unwrap_or_else(|| panic!("{}: the connector does not say that it can do this", case.name));
        one(connector, stand, case, find);
    }
    if about.can.iter().any(|c| c.kind.could_come_twice()) {
        assert!(stand.asks().iter().any(|(a, _)| matches!(a, Ask::Asked { .. })), "nothing asks for what is there with a mark");
    }
    for (ask, word) in stand.asks() {
        let name = format!("{ask:?}");
        let asked = |faults: &[Fault]| Try::new(connector, stand, faults).run(&name, None, |c, place, heard| c.ask(place, &ask, heard));
        assert_eq!(asked(&[]), Ended::Said(word));
        for fault in [Fault::Nonsense, Fault::BadGateway, Fault::WrongKey] {
            let said = asked(&[fault]);
            assert!(matches!(said, Ended::Said(Word::Unclear(_))), "{name}, {fault:?}: {said:?} was read out of an answer that says nothing");
        }
        for fault in [Fault::Down, Fault::LostOnTheWay, Fault::AnswerLost] {
            assert!(matches!(asked(&[fault]), Ended::NotReached(_)), "{name}, {fault:?}: no answer is never a no");
        }
    }
}

fn one(connector: &dyn Connector, stand: &dyn Stand, case: &Case, find: Find) {
    let name = case.name;
    let before = stand.fresh().changes();
    let begin = |faults: &[Fault]| Try::new(connector, stand, faults);

    let mut t = begin(&[]);
    let made = match (t.act(case), case.refused) {
        (Ended::Said(Came::Done(made)), None) => Some(made),
        (Ended::Said(Came::Refused(no)), Some(why)) if no.reason == why => {
            assert!(!no.words.trim().is_empty(), "{name}: a refusal says why in words");
            None
        }
        (said, _) => panic!("{name}: it came to {said:?}"),
    };
    let once = before + u64::from(made.is_some());
    assert_eq!(t.world.other.changes(), once, "{name}: a refusal changes nothing, and anything else changes it once");

    // What could come twice is shown with its mark, so that a Harbor that was put back to an older day finds it.
    if case.act.kind().could_come_twice() && made.is_some() {
        let person = case.act.payer().expect("a payment and a new membership name a person").to_string();
        let said = t.run(name, None, |c, place, heard| c.ask(place, &Ask::Asked { person: person.clone() }, heard));
        let Ended::Said(Word::Asked(all)) = &said else { panic!("{name}: asked for what is there with its mark, it says {said:?}") };
        let mine: Vec<_> = all.iter().filter(|m| m.mark == "harbor-1").collect();
        assert!(mine.len() == 1 && mine[0].act == case.act, "{name}: it is there once with its mark, and the connector says {all:?}");
    }

    let sends = t.changing;

    // The same again, as when somebody presses twice and Harbor did not hold the second one back.
    if let (Act::Book { .. }, Some(first)) = (&case.act, &made) {
        match t.act(case) {
            Ended::Said(Came::Refused(no)) => assert_eq!(no.reason, Reason::AlreadyBooked, "{name}: a second one"),
            Ended::Said(Came::Done(second)) => assert_eq!(second.id, first.id, "{name}: a second one"),
            said => panic!("{name}: a second one came to {said:?}"),
        }
        assert_eq!(t.world.other.changes(), once, "{name}: a second one makes nothing new");
    }

    // An act that looks first, and does not get to see anything, changes nothing and refuses nothing.
    let looks_first = matches!(connector.act(Place { settings: &stand.settings(), mark: "harbor-1", time_zone: &stand.time_zone() }, &case.act, &[]), Step::Send(call) if !call.changes);
    for fault in [Fault::LostOnTheWay, Fault::Nonsense, Fault::BadGateway, Fault::WrongKey] {
        if looks_first {
            let mut t = begin(&[fault]);
            t.looks_fail = true;
            let said = t.act(case);
            let nothing = matches!(said, Ended::NotReached(_) | Ended::Said(Came::NotTaken(_)));
            assert!(nothing && t.world.other.changes() == before, "{name}, {fault:?}: it saw nothing, and says {said:?}");
        }
    }

    if !sends {
        return;
    }

    let mut t = begin(&[Fault::Down]);
    assert!(matches!(t.act(case), Ended::NotReached(_)), "{name}: nothing was sent, and that is known");
    let mut t = begin(&[Fault::WrongKey]);
    assert!(matches!(t.act(case), Ended::Said(Came::NotTaken(_))), "{name}: a wrong key is not a refusal of what was asked");

    for fault in [Fault::LostOnTheWay, Fault::AnswerLost, Fault::Nonsense, Fault::BadGateway, Fault::BadGatewayAfter] {
        let mut t = begin(&[fault]);
        let said = t.act(case);
        let open = matches!(said, Ended::NotKnown(_) | Ended::Said(Came::Unclear(_)));
        assert!(open, "{name}, {fault:?}: nobody can know what came of it, and the connector says {said:?}");
        if let Find::ByHand(_) = find {
            continue;
        }
        let seen = t.find(case);
        let is_there = t.world.other.changes() > before;
        match (&seen, is_there) {
            (Ended::Said(Sight::There(found)), true) => {
                let expected = made.as_ref().and_then(|m| m.id.as_ref());
                assert!(expected.is_none() || found.id.as_ref() == expected, "{name}, {fault:?}: it found another one");
            }
            (Ended::Said(Sight::NotThere), false) => {}
            _ => panic!("{name}, {fault:?}: looking for it said {seen:?}, and it is there: {is_there}"),
        }
        assert_eq!(t.world.other.changes(), if is_there { once } else { before }, "{name}: looking changes nothing");
    }

    let (Find::After(seconds), Some(_)) = (find, &made) else { return };
    // It arrives as late as the connector says it can. An answer before that is worth nothing, and the one after it counts.
    let mut t = begin(&[Fault::Late(seconds)]);
    t.act(case);
    t.now += Duration::seconds(seconds.into());
    let seen = t.find(case);
    assert!(matches!(seen, Ended::Said(Sight::There(_))), "{name}: it arrived late, and looking for it said {seen:?}");

    for fault in [Fault::Nonsense, Fault::BadGateway, Fault::WrongKey] {
        let mut t = begin(&[Fault::AnswerLost, fault]);
        t.act(case);
        let seen = t.find(case);
        assert!(matches!(seen, Ended::Said(Sight::Unclear(_))), "{name}, {fault:?}: an answer that says nothing does not mean {seen:?}");
    }
}
