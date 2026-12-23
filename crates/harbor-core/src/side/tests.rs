use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Days, NaiveDate, TimeDelta, Utc};
use proptest::prelude::*;

use super::Side::{Here, There};
use super::back::{Came, Can, Written, came, earliest};
use super::books::{self, Back, Book, Entry, Look, What};
use super::days::{Range, twice, unbilled};
use super::handover::{Data, Do, Facts, Handover, Next, Step, Why, charges, off};
use super::pretend::{Fault, PREPARED, Pretend, Write};
use super::sight::{Held, How, Notices, Seen, View, may_charge};
use super::*;

const PERIOD: u64 = 10;
const PRICE: i64 = 8000;
/// How far the other clock may be ahead.
const AHEAD: TimeDelta = TimeDelta::hours(6);
const RETRY: TimeDelta = TimeDelta::hours(72);

fn window() -> TimeDelta {
    PREPARED + TimeDelta::hours(2)
}
fn start() -> DateTime<Utc> {
    "2030-01-01T06:00:00Z".parse().unwrap()
}
fn day(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

/// Where the program dies while it works on one thing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Crash {
    Never,
    /// Saved, and nothing was sent.
    BeforeSending,
    /// Sent, and the answer was not saved.
    AfterSending,
}

#[derive(Clone, Debug)]
enum Event {
    Hours(u8),
    Refresh,
    Read,
    Hand(Fault, Crash),
    Send(Fault, Crash),
    Charge(Crash),
    Ask,
    Leave,
    Card(bool),
    /// One of the notices, in any order, also again.
    Notice(usize),
    Button,
    /// The bank takes back a payment, of Harbor or of the other system.
    Returned(Side, usize),
    /// Somebody gives back a payment Harbor took.
    Refunded(usize),
    /// The notice of what was given back or taken back reaches Harbor.
    Hear,
}

/// A charge Harbor asked the provider for. The key makes the provider answer the same way each time.
#[derive(Clone, Debug)]
struct Asked {
    key: usize,
    bill: String,
    from: NaiveDate,
}

/// What the provider did for one key of Harbor's.
#[derive(Clone, Copy, Debug)]
struct Took {
    from: NaiveDate,
    paid: bool,
    returned: bool,
    refunded: bool,
}

struct World {
    now: DateTime<Utc>,
    window: TimeDelta,
    there: Pretend,
    owner: Side,
    handover: Option<Handover>,
    counted_at: Option<DateTime<Utc>>,
    /// Since when the other system has no business charging, and until when.
    stopped: Vec<(DateTime<Utc>, Option<DateTime<Utc>>)>,
    book: Book,
    /// What is not confirmed in the other system yet, in the order it has to be written.
    unsent: BTreeSet<(u8, String)>,
    data: Data,
    asked: Option<Asked>,
    keys: usize,
    took: BTreeMap<usize, Took>,
    /// Entries whose notice has not reached Harbor.
    late: Vec<Entry>,
    tried: DateTime<Utc>,
    /// Charges of the other system the provider told Harbor of.
    heard: BTreeSet<usize>,
}

impl World {
    fn new(window: TimeDelta) -> Self {
        let now = start();
        let there = Pretend::new(now, now.date_naive() + Days::new(3), PERIOD, PRICE);
        let data = there.read().data.clone();
        let mut new = Self {
            now,
            window,
            there,
            owner: There,
            handover: None,
            counted_at: None,
            stopped: Vec::new(),
            book: Book::default(),
            unsent: BTreeSet::new(),
            data,
            asked: None,
            keys: 0,
            took: BTreeMap::new(),
            late: Vec::new(),
            tried: now,
            heard: BTreeSet::new(),
        };
        new.read();
        new
    }

    fn charges(&self) -> Option<Side> {
        charges(self.owner, self.handover.as_ref())
    }

    /// Takes in what the other system shows. Old data takes nothing back.
    fn read(&mut self) {
        let report = self.there.read().clone();
        self.data = Data { read_at: earliest(report.data.read_at, self.now, AHEAD), ..report.data };
        for entry in report.entries {
            self.book.add(entry).expect("nobody writes something else under a reference");
        }
    }

    /// Something new of Harbor's own, which has to be written to the other system too.
    fn note(&mut self, entry: Entry) {
        self.unsent.insert(entry.order());
        self.book.add(entry).expect("a reference is used once");
    }

    fn may_charge(&self) -> Result<(), Held> {
        let late = self.heard.iter().map(|n| &self.there.charges[*n]).filter(|c| self.counted_at.is_some_and(|t| c.at > t));
        let seen: Vec<Seen> = late.map(|_| Seen { how: How::OnFile, dealt_with: false }).collect();
        may_charge(&View {
            now: self.now,
            charges: self.charges(),
            read_at: Some(self.data.read_at),
            at_most: TimeDelta::days(1_000),
            notices: Notices { heard_at: Some(self.now), proved_at: Some(self.now) },
            run_began: None,
            seen: &seen,
            waiting: self.data.waiting,
            billed_twice: !twice(&self.book.days()).is_empty(),
        })
    }

    fn facts(&self) -> Facts {
        Facts {
            now: self.now,
            open: self.unsent.len() + twice(&self.book.days()).len(),
            waiting: usize::from(self.asked.is_some()),
            last_day: self.book.last_day(),
            owes_minor: self.book.owes_minor(),
            copy: Some(self.data.clone()),
            window: self.window,
        }
    }

    fn hand(&mut self, fault: Fault, crash: Crash) {
        let Some(h) = self.handover.clone() else { return };
        match h.next(&self.facts()) {
            Next::Go(new) => {
                if new.step == Step::Released {
                    self.counted_at = new.counted_at;
                }
                self.handover = Some(new);
            }
            Next::Do(Do::Stop) if crash != Crash::BeforeSending => {
                self.there.write(&Write::Stop, fault);
                if crash == Crash::Never {
                    self.stopped.push((self.now, None));
                    self.handover = Some(h.told(self.now));
                }
            }
            Next::Do(Do::Start) if crash != Crash::BeforeSending => {
                if !self.there.billing {
                    self.there.write(&Write::Start, fault);
                }
                if self.there.billing {
                    self.stopped.iter_mut().filter(|s| s.1.is_none()).for_each(|s| s.1 = Some(self.now));
                }
            }
            Next::Do(Do::Record) => self.read(),
            Next::Do(Do::Write) => {
                let missing: Vec<_> = self.book.missing(&self.there.read().entries).into_iter().filter(|e| e.by == Here).map(Entry::order).collect();
                self.unsent.extend(missing);
            }
            Next::Done => self.owner = h.to,
            _ => {}
        }
    }

    fn send(&mut self, fault: Fault, crash: Crash) {
        let Some(first) = self.unsent.first().cloned() else { return };
        let entry = self.book.get(&first.1).unwrap().clone();
        let off = off(self.owner, self.handover.as_ref());
        let look = |there: &Pretend| books::next(&entry, Some(&there.find(&entry.reference)), false, off);
        match look(&self.there) {
            books::Write::Done => {}
            books::Write::Write if crash == Crash::BeforeSending => return,
            books::Write::Write => {
                self.there.write(&Write::Elsewhere(entry.clone()), fault);
                if crash == Crash::AfterSending {
                    return;
                }
            }
            books::Write::Person(Look::Twice) => self.there.tidy(),
            // A person does it, once, and sees that it is there.
            books::Write::Person(_) => {
                self.there.write(&Write::Elsewhere(entry.clone()), Fault::None);
            }
        }
        if look(&self.there) == books::Write::Done {
            self.unsent.remove(&first);
        }
    }

    fn charge(&mut self, crash: Crash) {
        if self.asked.is_none() {
            if self.may_charge().is_err() {
                return;
            }
            let open = self.book.oldest_open().map(|(bill, _)| bill.to_string());
            let next = self.book.last_day().and_then(|d| d.succ_opt()).filter(|d| *d <= self.now.date_naive());
            let bill = match (open, next) {
                (Some(_), _) if self.now - self.tried < RETRY => return,
                (Some(bill), _) => bill,
                (None, None) => return,
                (None, Some(from)) => {
                    let what = What::Bill { from, to: from + Days::new(PERIOD - 1), amount_minor: PRICE };
                    let reference = format!("H-bill-{from}");
                    self.note(Entry { reference: reference.clone(), by: Here, what });
                    reference
                }
            };
            let Some(What::Bill { from, .. }) = self.book.get(&bill).map(|e| e.what.clone()) else { panic!("{bill} is no bill") };
            self.keys += 1;
            self.tried = self.now;
            self.asked = Some(Asked { key: self.keys, bill, from });
        }
        if crash == Crash::BeforeSending {
            return;
        }
        let Some(asked) = self.asked.clone() else { return };
        let took = Took { from: asked.from, paid: self.there.card_works, returned: false, refunded: false };
        let paid = self.took.entry(asked.key).or_insert(took).paid;
        if crash == Crash::AfterSending {
            return;
        }
        if paid {
            self.note(Entry { reference: format!("H-paid-{}", asked.key), by: Here, what: What::Paid { bill: asked.bill, amount_minor: PRICE } });
        }
        self.asked = None;
    }

    /// Money Harbor took goes back. Harbor hears of it later.
    fn give_back(&mut self, n: usize, how: Back) {
        let done = self.asked.as_ref().map(|a| a.key);
        let mut all: Vec<_> = self.took.iter_mut().filter(|(key, t)| t.paid && !t.returned && !t.refunded && Some(**key) != done).collect();
        let count = all.len();
        if count == 0 {
            return;
        }
        let (key, took) = &mut all[n % count];
        match how {
            Back::Returned => took.returned = true,
            Back::Refunded => took.refunded = true,
        }
        let what = What::Back { payment: format!("H-paid-{key}"), how, amount_minor: PRICE };
        self.late.push(Entry { reference: format!("H-back-{key}"), by: Here, what });
    }

    fn ask(&mut self) {
        if let Some(h) = &self.handover {
            if h.next(&self.facts()) != Next::Done {
                return;
            }
            self.owner = h.to;
        }
        let to = if self.owner == Here { There } else { Here };
        self.handover = Some(Handover::ask(self.owner, to, self.now));
    }

    fn event(&mut self, e: &Event) {
        match e {
            Event::Hours(n) => {
                for _ in 0..*n {
                    self.now += TimeDelta::hours(1);
                    self.there.hour(self.now);
                }
            }
            Event::Refresh => self.there.refresh(self.now),
            Event::Read => self.read(),
            Event::Hand(fault, crash) => self.hand(*fault, *crash),
            Event::Send(fault, crash) => self.send(*fault, *crash),
            Event::Charge(crash) => self.charge(*crash),
            Event::Ask => self.ask(),
            Event::Leave => {
                if let Some(Ok(new)) = self.handover.as_ref().map(Handover::leave) {
                    self.handover = new;
                }
            }
            Event::Card(works) => self.there.card_works = *works,
            Event::Notice(n) => {
                if !self.there.charges.is_empty() {
                    self.heard.insert(n % self.there.charges.len());
                }
            }
            Event::Button => self.there.press(self.now),
            Event::Returned(Here, n) => self.give_back(*n, Back::Returned),
            Event::Returned(There, n) => {
                if !self.there.charges.is_empty() {
                    self.there.returned(n % self.there.charges.len());
                }
            }
            Event::Refunded(n) => self.give_back(*n, Back::Refunded),
            Event::Hear => std::mem::take(&mut self.late).into_iter().for_each(|e| self.note(e)),
        }
    }

    /// Everything works for a while.
    fn calm(&mut self, days: u32) {
        self.there.card_works = true;
        let quarter = [Event::Hours(6), Event::Refresh, Event::Read, Event::Charge(Crash::Never), Event::Hand(Fault::None, Crash::Never), Event::Hear];
        for _ in 0..days * 4 {
            quarter.iter().for_each(|e| self.event(e));
            while !self.unsent.is_empty() {
                self.event(&Event::Send(Fault::None, Crash::Never));
            }
        }
    }

    /// The first day of each period Harbor was paid for and still has the money, or gave it back itself.
    fn harbor_took(&self) -> impl Iterator<Item = NaiveDate> {
        self.took.values().filter(|t| t.paid && !t.returned).map(|t| t.from)
    }

    /// Periods that money was taken for more than once, whoever took it.
    fn paid_twice(&self) -> BTreeSet<NaiveDate> {
        let mut once = BTreeSet::new();
        let there = self.there.charges.iter().filter(|c| c.paid && !c.returned).map(|c| c.from);
        self.harbor_took().chain(there).filter(|d| !once.insert(*d)).collect()
    }

    /// The membership runs from the first day on and has no end.
    fn live(&self) -> Vec<Range> {
        vec![(start().date_naive(), NaiveDate::MAX)]
    }

    /// Days nobody billed by the books of both, and those of them Harbor shows to nobody.
    fn forgotten(&self) -> Vec<Range> {
        let mut both = self.book.days();
        both.extend(self.there.entries.iter().filter_map(|e| match e.what {
            What::Bill { from, to, .. } => Some((from, to)),
            _ => None,
        }));
        both.extend(unbilled(&self.live(), &self.book.days(), self.now.date_naive()));
        unbilled(&self.live(), &both, self.now.date_naive())
    }
}

fn fault() -> impl Strategy<Value = Fault> {
    prop_oneof![4 => Just(Fault::None), 1 => Just(Fault::LostAfter), 1 => Just(Fault::LostBefore), 1 => Just(Fault::Twice), 1 => Just(Fault::Refused)]
}
fn crash() -> impl Strategy<Value = Crash> {
    prop_oneof![4 => Just(Crash::Never), 1 => Just(Crash::BeforeSending), 1 => Just(Crash::AfterSending)]
}
fn event() -> impl Strategy<Value = Event> {
    prop_oneof![
        6 => (1..30u8).prop_map(Event::Hours),
        4 => Just(Event::Refresh),
        4 => Just(Event::Read),
        8 => (fault(), crash()).prop_map(|(f, c)| Event::Hand(f, c)),
        5 => (fault(), crash()).prop_map(|(f, c)| Event::Send(f, c)),
        5 => crash().prop_map(Event::Charge),
        2 => Just(Event::Ask),
        1 => Just(Event::Leave),
        1 => any::<bool>().prop_map(Event::Card),
        3 => any::<usize>().prop_map(Event::Notice),
        1 => (prop_oneof![Just(Here), Just(There)], any::<usize>()).prop_map(|(s, n)| Event::Returned(s, n)),
        1 => any::<usize>().prop_map(Event::Refunded),
        2 => Just(Event::Hear),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(600))]

    #[test]
    fn nobody_pays_twice_and_no_day_is_forgotten(events in prop::collection::vec(event(), 0..400), ahead in 0..=AHEAD.num_hours()) {
        let mut w = World::new(window());
        w.there.ahead = TimeDelta::hours(ahead);
        for e in &events {
            w.event(e);
            prop_assert!(w.paid_twice().is_empty(), "{:?} paid twice after {e:?}", w.paid_twice());
            prop_assert!(twice(&w.book.days()).is_empty(), "{:?} billed twice after {e:?}", twice(&w.book.days()));
            prop_assert!(w.forgotten().is_empty(), "{:?} is on no list after {e:?}", w.forgotten());
        }
        w.calm(120);
        prop_assert!(w.paid_twice().is_empty(), "{:?} paid twice", w.paid_twice());
        if let Some(h) = &w.handover {
            prop_assert_eq!(h.next(&w.facts()), Next::Done, "stuck in {:?} with {:?}", h, w.facts());
        }
        prop_assert_eq!(unbilled(&w.live(), &w.book.days(), w.now.date_naive()), vec![], "days were never made good");
        prop_assert_eq!(w.there.last_day(), w.book.last_day());
        prop_assert_eq!(w.there.owes_minor(), w.book.owes_minor());
    }

    #[test]
    fn a_button_pressed_there_is_found_and_holds_the_payer(
        events in prop::collection::vec(prop_oneof![9 => event(), 1 => Just(Event::Button)], 0..400),
    ) {
        let mut w = World::new(window());
        for e in &events {
            let (held, before) = (w.may_charge() == Err(Held::ChargedThere), w.keys);
            w.event(e);
            prop_assert!(!held || w.keys == before, "Harbor began a charge although the other side had charged");
        }
        // Once every notice is in, each period that both took has a charge from a time in which the other side was stopped.
        let harbor: BTreeSet<NaiveDate> = w.harbor_took().collect();
        prop_assert_eq!(harbor.len(), w.harbor_took().count(), "Harbor took a period twice by itself");
        for from in harbor {
            let both: Vec<_> = w.there.charges.iter().filter(|c| c.from == from && c.paid && !c.returned).collect();
            let found = |at: DateTime<Utc>| w.stopped.iter().any(|(a, b)| at > *a && b.is_none_or(|b| at <= b));
            prop_assert!(both.is_empty() || both.iter().any(|c| found(c.at)), "{from} was paid to both and nobody would see it: {both:?} {:?}", w.stopped);
        }
    }
}

/// The tests above have to be able to fail: without the quiet time a prepared charge still goes out.
#[test]
fn without_the_quiet_time_somebody_pays_twice() {
    for (window, twice) in [(TimeDelta::zero(), true), (window(), false)] {
        let mut w = World::new(window);
        // The charge for the 5th is prepared, and then the payer changes hands.
        w.event(&Event::Hours(56));
        w.event(&Event::Ask);
        for _ in 0..90 {
            for e in [Event::Hand(Fault::None, Crash::Never), Event::Hours(1), Event::Refresh, Event::Charge(Crash::Never), Event::Read] {
                w.event(&e);
            }
        }
        assert_eq!((w.charges(), !w.paid_twice().is_empty()), (Some(Here), twice));
    }
}

fn facts(now: DateTime<Utc>, read_at: DateTime<Utc>, billing: bool) -> Facts {
    let last_day = Some(day("2030-01-31"));
    let copy = Some(Data { read_at, billing, waiting: 0, last_day, owes_minor: 0 });
    Facts { now, open: 0, waiting: 0, last_day, owes_minor: 0, copy, window: window() }
}
fn at(hours: i64) -> DateTime<Utc> {
    start() + TimeDelta::hours(hours)
}
fn went(h: &Handover, f: &Facts) -> Handover {
    match h.next(f) {
        Next::Go(h) => h,
        other => panic!("{:?} does not go on: {other:?}", h.step),
    }
}

#[test]
fn an_answer_is_no_proof_that_it_stopped() {
    let h = went(&Handover::ask(There, Here, at(0)), &facts(at(1), at(0), true));
    assert_eq!((h.step, charges(There, Some(&h))), (Step::Stopping, None));
    let h = h.told(at(1));
    assert_eq!(h.next(&facts(at(2), at(1), false)), Next::Wait(Why::NoProof), "data from before says nothing");
    assert_eq!(h.next(&Facts { copy: None, ..facts(at(2), at(1), false) }), Next::Wait(Why::NoProof));
    assert_eq!(went(&h, &facts(at(3), at(2), true)).step, Step::Stopping, "it said yes and went on");
    let h = went(&h, &facts(at(3), at(2), false));
    assert_eq!(h.next(&facts(at(20), at(19), false)), Next::Wait(Why::Quiet));
    assert_eq!(h.next(&Facts { waiting: 1, ..facts(at(50), at(49), false) }), Next::Wait(Why::Results));
    let h = went(&h, &facts(at(50), at(49), false));
    assert_eq!(h.next(&Facts { owes_minor: 500, ..facts(at(51), at(50), false) }), Next::Wait(Why::Differ));
    let h = went(&h, &facts(at(51), at(50), false));
    assert_eq!((h.step, h.first_day, charges(There, Some(&h))), (Step::Released, Some(day("2030-02-01")), Some(Here)));
    assert_eq!(h.counted_at, Some(at(50)));
}

#[test]
fn a_change_of_mind_goes_the_same_way() {
    let asked = Handover::ask(There, Here, at(0));
    assert_eq!(asked.leave(), Ok(None));
    let h = went(&asked, &facts(at(1), at(0), true)).told(at(1)).leave().unwrap().unwrap();
    assert_eq!((h.step, h.to, charges(There, Some(&h))), (Step::Proving, There, None), "it may not go back on before it is counted");
    assert!(Handover { step: Step::Released, ..h }.leave().is_err());
}

#[test]
fn harbor_charges_only_while_it_can_see() {
    let now = start();
    let ago = |h: i64| Some(now - TimeDelta::hours(h));
    let look = |charges, proved_at, read_at, run_began, seen: &[Seen]| {
        let notices = Notices { heard_at: ago(30), proved_at };
        may_charge(&View { now, charges, read_at, at_most: TimeDelta::hours(24), notices, run_began, seen, waiting: 0, billed_twice: false })
    };
    let blind = Err(Held::Blind { heard_at: ago(30) });
    assert_eq!(look(Some(Here), ago(2), ago(1), None, &[]), Ok(()));
    assert_eq!(look(None, ago(2), ago(1), None, &[]), Err(Held::NotOurs));
    assert_eq!(look(Some(There), ago(2), ago(1), None, &[]), Err(Held::NotOurs));
    assert_eq!(look(Some(Here), None, ago(1), None, &[]), blind, "silence proves nothing");
    assert_eq!(look(Some(Here), ago(25), ago(1), None, &[]), blind);
    assert_eq!(look(Some(Here), ago(2), ago(1), ago(1), &[]), blind, "a run wants a proof of its own");
    assert_eq!(look(Some(Here), ago(2), ago(25), None, &[]), Err(Held::OldData { read_at: ago(25) }));
    let paid = |how, dealt_with| look(Some(Here), ago(2), ago(1), None, &[Seen { how, dealt_with }]);
    assert_eq!(paid(How::OnFile, false), Err(Held::ChargedThere));
    assert_eq!(paid(How::OnFile, true), Ok(()));
    assert_eq!(paid(How::InPerson { may_be_ours: true }, false), Err(Held::PaidThere));
    assert_eq!(paid(How::InPerson { may_be_ours: false }, false), Ok(()));
}

#[test]
fn what_harbor_wrote_is_not_a_change_when_it_comes_back() {
    let w = Written { before: "555 0100", after: "555 0101", landed_at: Some(at(5)) };
    assert_eq!(came(&w, &"555 0101", at(9)), Came::Echo);
    assert_eq!(came(&w, &"555 0100", at(4)), Came::Old);
    assert_eq!(came(&w, &"555 0100", at(6)), Came::Change, "somebody put it back");
    assert_eq!(came(&w, &"555 0199", at(6)), Came::Change);
    assert_eq!(came(&Written { landed_at: None, ..w }, &"555 0100", at(6)), Came::Old);
}

#[test]
fn a_payer_is_not_handed_over_without_a_way_to_prove_it() {
    let all = Can { say_when: true, shown_back: true, show_billing: true, stop: true, start: true, record: true, find: true, undo: true, a_minute: 60 };
    assert!(all.missing().is_empty() && all.by_itself());
    assert!(Can { stop: false, start: false, record: false, ..all }.missing().is_empty(), "a person can do these");
    assert_eq!(Can { say_when: false, ..all }.missing(), ["say how old its data is"]);
    assert_eq!(Can { shown_back: false, ..all }.missing(), ["show a test change in newer data"]);
    assert_eq!(Can { show_billing: false, ..all }.missing(), ["show whether it bills a payer"]);
    assert!(!Can { find: false, ..all }.by_itself());
}

#[test]
fn days_nobody_billed_are_listed_with_their_holes() {
    let on = |a: u32, b: u32| (NaiveDate::from_ymd_opt(2030, 1, a).unwrap(), NaiveDate::from_ymd_opt(2030, 1, b).unwrap());
    let today = day("2030-01-25");
    let live = [on(3, 31)];
    assert_eq!(unbilled(&live, &[on(1, 10), on(15, 20)], today), [on(11, 14), on(21, 25)], "the last billed day alone would hide the first");
    assert_eq!(unbilled(&live, &[], today), [on(3, 25)]);
    assert_eq!(unbilled(&live, &[on(1, 31)], today), []);
    assert_eq!(unbilled(&[on(26, 31)], &[], today), []);
    assert_eq!(twice(&[on(1, 10), on(8, 20), on(9, 9), on(21, 25)]), [on(8, 10)]);
}

proptest! {
    #[test]
    fn the_lists_of_days_are_right_day_by_day(
        live in prop::collection::vec((0u64..40, 0u64..15), 0..4),
        billed in prop::collection::vec((0u64..40, 0u64..15), 0..6),
        today in 0u64..50,
    ) {
        let first = day("2030-01-01");
        let ranges = |all: &[(u64, u64)]| all.iter().map(|(a, n)| (first + Days::new(*a), first + Days::new(a + n))).collect::<Vec<Range>>();
        let (live, billed, today) = (ranges(&live), ranges(&billed), first + Days::new(today));
        let times = |all: &[Range], d: NaiveDate| all.iter().filter(|(a, b)| *a <= d && d <= *b).count();
        let (open, double) = (unbilled(&live, &billed, today), twice(&billed));
        for d in first.iter_days().take(70) {
            prop_assert_eq!(times(&open, d), usize::from(d <= today && times(&live, d) > 0 && times(&billed, d) == 0), "{}", d);
            prop_assert_eq!(times(&double, d), usize::from(times(&billed, d) > 1), "{}", d);
        }
    }
}

fn entry(reference: &str, what: What) -> Entry {
    Entry { reference: reference.into(), by: Here, what }
}
fn paid_and_back(how: Back) -> [Entry; 3] {
    [
        entry("B", What::Bill { from: day("2030-01-01"), to: day("2030-01-31"), amount_minor: PRICE }),
        entry("P", What::Paid { bill: "B".into(), amount_minor: PRICE }),
        entry("R", What::Back { payment: "P".into(), how, amount_minor: PRICE }),
    ]
}

#[test]
fn a_returned_payment_is_owed_again_and_a_refund_is_not() {
    for (how, owes) in [(Back::Returned, PRICE), (Back::Refunded, 0)] {
        let [bill, paid, back] = paid_and_back(how);
        // They may come in any order, and more than once.
        for all in [[&bill, &paid, &back, &back], [&back, &paid, &bill, &paid], [&paid, &bill, &bill, &back]] {
            let mut book = Book::default();
            all.into_iter().for_each(|e| assert!(book.add(e.clone()).is_ok()));
            assert_eq!(book.owes_minor(), owes);
            assert_eq!(book.oldest_open(), (owes > 0).then_some(("B", owes)));
            let order: Vec<&str> = book.missing(&[]).iter().map(|e| e.reference.as_str()).collect();
            assert_eq!(order, ["B", "P", "R"]);
        }
    }
    let [bill, paid, _] = paid_and_back(Back::Returned);
    let mut book = Book::default();
    assert_eq!((book.add(bill.clone()), book.add(bill)), (Ok(true), Ok(false)));
    let other = Entry { reference: "B".into(), ..paid };
    assert_eq!(book.add(other.clone()), Err(other), "a person looks at the two");
}

#[test]
fn nothing_is_written_there_a_second_time() {
    use books::{Write, next};
    let [_, paid, back] = paid_and_back(Back::Returned);
    assert_eq!(next(&paid, Some(&[]), true, true), Write::Write);
    assert_eq!(next(&paid, Some(std::slice::from_ref(&paid)), true, true), Write::Done);
    assert_eq!(next(&paid, Some(&[paid.clone(), paid.clone()]), true, true), Write::Person(Look::Twice));
    let other = Entry { what: What::Paid { bill: "B".into(), amount_minor: 1 }, ..paid.clone() };
    assert_eq!(next(&paid, Some(&[other]), true, true), Write::Person(Look::Other));
    assert_eq!(next(&paid, None, false, true), Write::Write);
    assert_eq!(next(&paid, None, true, true), Write::Person(Look::Unsure));
    assert_eq!(next(&back, Some(&[]), false, true), Write::Write);
    assert_eq!(next(&back, Some(&[]), false, false), Write::Person(Look::ChargedThere));
    assert_eq!(next(&paid, Some(&[]), false, false), Write::Write);
}

/// Why a person writes a return where the other system charges: done two times, it is charged two times.
#[test]
fn a_return_written_twice_where_they_charge_is_charged_twice() {
    for (fault, times) in [(Fault::Twice, 2), (Fault::None, 1)] {
        let mut there = Pretend::new(start(), day("2030-01-31"), PERIOD, PRICE);
        let back = What::Back { payment: "T-paid-first".into(), how: Back::Returned, amount_minor: PRICE };
        there.write(&Write::Elsewhere(entry("R", back)), fault);
        (1..24 * 20).for_each(|h| there.hour(at(h)));
        assert_eq!(there.charges.iter().filter(|c| c.paid).count(), times);
    }
}

#[test]
fn a_clock_that_is_ahead_makes_no_old_data_new() {
    let hour = TimeDelta::hours(1);
    // Taken before the stop at hour 5, by a clock that is an hour ahead, and received after it.
    assert!(earliest(at(4) + hour + TimeDelta::minutes(30), at(6), hour) < at(5));
    assert_eq!(earliest(at(9), at(6), hour), at(5), "nothing is newer than when it came");
}
