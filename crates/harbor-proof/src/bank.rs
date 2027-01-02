//! A stand-in for Adyen, written from its public documentation. It keeps a book of its own of what
//! every card was charged. What the documentation leaves open is said where it is decided.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::page::{Habits, OnPage, Pages};
use crate::payouts::{Beside, Cost, OfPayouts, PaidOut, Paying};
use crate::reader::{AtReader, READER, Readers};

/// Keys are kept for 7 to 14 days. The shortest is the hardest on whoever relies on them.
const KEYS_LAST: TimeDelta = TimeDelta::days(7);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Taken from the card or account.
    Taken,
    Refused,
    /// A bank debit that has not been settled.
    Pending,
    /// Authorised, and then the money never came.
    CaptureFailed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Charge {
    pub psp: String,
    pub merchant: String,
    pub reference: String,
    pub shopper: String,
    pub token: String,
    pub amount: i64,
    pub currency: String,
    pub method: String,
    pub state: State,
    /// Which of the merchant's keys asked for it, to tell two systems apart.
    pub asked_by: String,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Back {
    /// Accepted, and not given yet.
    Asked,
    Given,
    Refused,
    /// Given, and sent back by the bank.
    Returned,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Refund {
    pub psp: String,
    pub payment: String,
    pub reference: String,
    pub amount: i64,
    pub state: Back,
    pub at: DateTime<Utc>,
    /// When the bank sent it back.
    pub back_at: Option<DateTime<Utc>>,
}

impl Refund {
    /// Whether the payer had this money at that moment, as far as the bank knew.
    pub fn was_away(&self, at: DateTime<Utc>) -> bool {
        matches!(self.state, Back::Given | Back::Returned) && self.at <= at && self.back_at.is_none_or(|back| back > at)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Dispute {
    pub psp: String,
    pub payment: String,
    pub amount: i64,
    /// The merchant does not have this money.
    pub withdrawn: bool,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Book {
    pub charges: Vec<Charge>,
    pub refunds: Vec<Refund>,
    pub disputes: Vec<Dispute>,
    pub moves: Vec<Move>,
    pub costs: Vec<Cost>,
    pub payouts: Vec<PaidOut>,
    /// The charges the provider made a second time on its own, though it was asked once.
    pub taken_again: Vec<String>,
    /// The pages to pay on that were made.
    pub pages: Vec<String>,
    /// The methods somebody wanted to charge and the merchant account that was named does not hold.
    pub not_held: Vec<String>,
    /// Requests nobody who uses a key rightly would send.
    pub misuse: Vec<String>,
}

/// Money that moved, as a settlement report has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Move {
    /// The payment it is about.
    pub psp: String,
    /// The refund or dispute that moved it, or empty for the payment itself.
    pub by: String,
    pub kind: String,
    /// Below zero when it left the merchant.
    pub amount: i64,
    pub fee: i64,
    pub at: DateTime<Utc>,
    /// The payout it was part of, once there was one.
    pub batch: Option<u32>,
}

/// What happens to the next request about a stored method.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Next {
    Refuse(String),
    /// It is done as usual, and the answer gets lost.
    LoseAnswer,
    /// The request never arrives.
    LoseRequest,
    /// It is turned down with this code before any bank is asked, so nothing is in the book.
    TurnDown(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stored {
    pub merchant: String,
    pub shopper: String,
    pub token: String,
    /// `visa`, or a bank debit such as `sepadirectdebit`.
    pub method: String,
    pub last_four: String,
}

/// Something that happens at the bank or the provider, and that no merchant asks for.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Store(Stored),
    /// A stored method was deleted at the provider, which tells the merchant so. A charge with it would still go through
    /// here, so that one Harbor sends all the same is seen.
    StoredIsGone {
        token: String,
    },
    /// Somebody types a card or bank account into the page that was asked for last.
    StoredOnPage {
        token: String,
        method: String,
        last_four: String,
    },
    Next {
        token: String,
        what: Vec<Next>,
    },
    /// Charges are made as usual, and their answers wait until this is taken back.
    AnswersWait {
        on: bool,
    },
    /// Every charge of this method is made at once and answered after so many seconds, which is never when there are none.
    /// Only the next one is slow when it says `once`.
    Slow {
        token: String,
        seconds: Option<u64>,
        once: bool,
    },
    /// Every key is refused until this is taken back.
    KeysRefused(bool),
    /// The list of all refunds cannot be read until this is taken back. Those of one payment can.
    RefundsUnread(bool),
    /// Another company at the provider, or the same one where money is real. It has a key and a merchant account
    /// of its own, and nothing that others were asked is known there. `LIVE` before a key says that it is only
    /// good at the other address.
    Company {
        key: String,
        merchant: String,
    },
    /// A kind of card is not switched on for the account, so each request to charge one is turned down. Or it is again.
    KindOff {
        method: String,
        off: bool,
    },
    /// This key opens nothing, until a company has it.
    KeyIsWrong(String),
    /// The notices that were not sent yet wait until this is taken back. Later ones go out as usual.
    NoticesWait(bool),
    /// The notices that were not sent yet never arrive.
    NoticesLost,
    /// The disputes and reports of fraud since the last time go into a file, and a notice says where it is.
    DisputeReport,
    /// The report over a whole month, which has every row of the daily ones once more. The documentation names no row for one that was lost.
    DisputesOfTheMonth,
    /// Something about a payment that no documentation speaks of.
    SomethingNew {
        payment: String,
    },
    /// So many requests for a refund never get an answer. They are `done` all the same, or never arrive.
    RefundsLost {
        many: u32,
        done: bool,
    },
    /// Every key is refused for so many hours, from the moment the next charge or refund is made.
    KeysRefusedAfterNext {
        hours: i64,
    },
    /// Charges and refunds are made as usual, and the answers of one kind wait until this is taken back:
    /// those that refuse a key, and all others.
    AnswersHeld {
        refusals: bool,
        others: bool,
    },
    /// What the provider says of a bank debit while it is under way.
    DebitsSay(OfDebits),
    Payouts(OfPayouts),
    /// A pending bank debit arrives.
    Settle {
        payment: String,
    },
    /// The bank sends a pending debit back, and says why.
    DebitFails {
        payment: String,
        code: String,
    },
    Chargeback {
        payment: String,
        reason: String,
    },
    /// The card holder told the bank that a payment was fraud. No money moves with that, and no dispute may ever follow.
    FraudReported {
        payment: String,
    },
    /// Nobody defended the dispute in time.
    DisputeLost {
        payment: String,
    },
    DisputeWon {
        payment: String,
    },
    SecondChargeback {
        payment: String,
    },
    CaptureFailed {
        payment: String,
    },
    /// The provider takes the same payment once more, under another number.
    TakenAgain {
        payment: String,
    },
    /// The provider tried again by itself, and this time it got the money.
    CapturedAfterAll {
        payment: String,
    },
    RefundReturned {
        refund: String,
    },
    /// The bank or the card scheme refuses a refund that went out. A notice can be lost.
    RefundFails {
        refund: String,
        told: bool,
    },
    /// Nobody processed a refund within 30 days, so the club has the amount again for now. The payer has the money all the
    /// same. A club hears of it by a notice only when it asked for those.
    RefundNotCleared {
        refund: String,
        told: bool,
    },
    /// Such a refund is processed after all and booked once more. No notice tells of it.
    RefundClearedLate {
        refund: String,
    },
    /// The money of a payment did not come within 30 days, and goes out of the next payout. The same is true of its notice.
    NotReceived {
        payment: String,
        told: bool,
    },
    /// Such money comes after all and is booked once more. No notice tells of it.
    ReceivedLate {
        payment: String,
    },
    /// Whether notices about a dispute name the payment in `originalReference`, which a
    /// merchant has to switch on for some of them.
    NameOriginals(bool),
    /// From now on a notice about a dispute names the last day to answer it, so many days after it was opened.
    DaysToAnswer(i64),
    /// The club answered a dispute at the provider, and its bank has not decided yet.
    DisputeAnswered {
        payment: String,
    },
    /// The payer does something on a page to pay on.
    OnPage {
        url: String,
        how: OnPage,
    },
    PageHabits(Habits),
    /// The provider gives back whatever it is asked for, also more than was paid.
    RefundsUnchecked,
    /// What happens at a card reader when it is next asked for a payment.
    AtReader {
        device: String,
        what: Vec<AtReader>,
    },
    /// Whoever was about to use a reader has left.
    NobodyAtReader {
        device: String,
    },
    /// A reader was reset, and knows no payment from before.
    ReaderForgets {
        device: String,
    },
    /// No request to charge this method arrives any more, or they do again.
    ChargesLost {
        token: String,
        lost: bool,
    },
    /// Requests to charge this method stand at the door and nothing is taken yet, until this is taken back. One that is to get
    /// lost is lost all the same.
    ChargesWait {
        token: String,
        on: bool,
    },
    /// Nobody hears anything about charges of this method, neither from asking for one nor from a list. The next request
    /// `arrives` and is done all the same, or it does not. No later one arrives.
    Silent {
        token: String,
        arrives: bool,
    },
    /// The provider can be heard again about this method.
    Speaks {
        token: String,
    },
    /// A reader is off the network and answers nothing, or is back. What it knows stays.
    ReaderSilent {
        device: String,
        silent: bool,
    },
    /// A reader answers nobody who asks what became of a payment until this many have asked, and then all at once.
    ReaderHoldsAnswers {
        device: String,
        until: u32,
    },
    /// A request that was slow reaches the reader.
    ArrivesAtReader {
        device: String,
    },
    /// The member a reader waits for holds the card to it.
    FinishAtReader {
        device: String,
        shopper: String,
    },
    /// Pays out all that moved since the last time, and announces the report.
    Payout,
}

/// What stands before a key that arrives at the address where money is real.
pub const LIVE: &str = "live/";

struct Company {
    key: String,
    merchant: String,
}

struct Answered {
    at: DateTime<Utc>,
    request: Value,
    status: u16,
    body: Value,
}

/// A page on which a card or bank account is typed in.
struct Page {
    merchant: String,
    shopper: String,
    reference: String,
    currency: String,
}

/// Which answers wait, and how many came to be held.
#[derive(Default)]
struct Held {
    refusals: bool,
    others: bool,
    came: u32,
}

pub struct Bank {
    pub book: Book,
    pub(crate) stored: Vec<Stored>,
    pages: Vec<Page>,
    pub(crate) pay_pages: Pages,
    pub(crate) next: HashMap<String, VecDeque<Next>>,
    lost: HashSet<String>,
    /// The methods whose requests stand at the door, and how many came to stand there.
    door: HashMap<String, u32>,
    /// The methods nobody hears anything about, and whether the next request still arrives.
    silent: HashMap<String, bool>,
    pub answers_wait: bool,
    slow: HashMap<String, (Option<u64>, bool)>,
    /// How many requests to charge each method came, repeated ones as well.
    pub asked: HashMap<String, u32>,
    pub(crate) readers: Readers,
    companies: Vec<Company>,
    wrong_keys: Vec<String>,
    kinds_off: HashSet<String>,
    /// The company that is asking, of which 0 is the first.
    asker: usize,
    refunds_lost: (u32, bool),
    /// By company, since each has a book of its own.
    keys: HashMap<(usize, String), Answered>,
    pub(crate) keys_last: TimeDelta,
    /// It was asked as Stripe is asked.
    pub(crate) at_stripe: bool,
    /// Why a charge was refused or disputed, by its reference.
    pub(crate) codes: HashMap<String, String>,
    keys_refused: bool,
    pub(crate) refunds_unread: bool,
    refuses_after_next: Option<TimeDelta>,
    refuses_until: Option<DateTime<Utc>>,
    held: Held,
    name_originals: bool,
    days_to_answer: Option<i64>,
    refunds_unchecked: bool,
    /// Notices that were not taken yet, in the order they were made.
    pub outbox: Vec<Notice>,
    /// All it ever said, whether or not it arrived.
    pub said: Vec<Notice>,
    /// How much of that the last report of disputes had.
    disputes_told: usize,
    dispute_reports: Vec<(String, String)>,
    kept_back: Vec<Notice>,
    /// What a story wants it to say instead of what the real ones say.
    of_debits: Option<OfDebits>,
    made: u64,
    pub(crate) batches: u32,
    pub paying: Paying,
    /// Where the reports are fetched, as this program knows its own address.
    pub address: String,
}

impl Default for Bank {
    fn default() -> Self {
        Self {
            book: Book::default(),
            stored: Vec::new(),
            pages: Vec::new(),
            pay_pages: Pages::default(),
            next: HashMap::new(),
            lost: HashSet::new(),
            door: HashMap::new(),
            silent: HashMap::new(),
            answers_wait: false,
            slow: HashMap::new(),
            asked: HashMap::new(),
            readers: Readers::default(),
            companies: Vec::new(),
            wrong_keys: Vec::new(),
            kinds_off: HashSet::new(),
            asker: 0,
            refunds_lost: (0, false),
            keys: HashMap::new(),
            keys_last: KEYS_LAST,
            at_stripe: false,
            codes: HashMap::new(),
            keys_refused: false,
            refunds_unread: false,
            refuses_after_next: None,
            refuses_until: None,
            held: Held::default(),
            name_originals: true,
            days_to_answer: None,
            refunds_unchecked: false,
            outbox: Vec::new(),
            said: Vec::new(),
            disputes_told: 0,
            dispute_reports: Vec::new(),
            kept_back: Vec::new(),
            of_debits: None,
            made: 0,
            batches: 0,
            paying: Paying::default(),
            address: String::new(),
        }
    }
}

/// Under this name the question which ways to pay are stored stands at the door.
pub const LISTS: &str = "stored methods";
/// How the name of a report begins, before the number of the payout.
pub const REPORT: &str = "settlement_detail_report_batch_";

/// What a provider says of a bank debit when it is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OfDebits {
    /// Its answer says that it was received. The next word is that it arrived or failed. So does Adyen in Europe.
    Nothing,
    /// A notice says as well that it is under way. So does Stripe.
    UnderWay,
    /// It says at once that it was taken, and the bank may still take it back. So does Adyen in the United States.
    Taken,
}

/// An item of a standard notice, before it is signed.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Notice {
    pub merchant: String,
    pub event: String,
    pub psp: String,
    pub original: String,
    pub reference: String,
    pub amount: i64,
    pub currency: String,
    pub success: bool,
    pub method: String,
    pub reason: String,
    pub shopper: String,
    /// The method that was stored with it, and its last digits.
    pub stored: Option<(String, String)>,
    /// The page it was paid on.
    pub page: Option<String>,
    /// The last day to answer a dispute.
    pub answer_by: Option<DateTime<Utc>>,
    pub at: DateTime<Utc>,
}

pub(crate) struct About<'a> {
    pub original: &'a str,
    pub reference: &'a str,
    pub amount: i64,
    pub success: bool,
    pub reason: &'a str,
}

/// An answer. None is one that never arrives.
pub type Said = Option<(u16, Value)>;

pub(crate) fn no(status: u16, code: &str, message: &str) -> (u16, Value) {
    (status, json!({ "status": status, "errorCode": code, "message": message, "errorType": "validation" }))
}

pub(crate) fn text(v: &Value, path: &str) -> String {
    v.pointer(path).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// The number of the payout in the name of its report.
pub fn number_in(file: &str) -> Option<u32> {
    file.strip_prefix(REPORT)?.strip_suffix(".csv")?.parse().ok()
}

/// Bank debits, which can be taken back without a dispute.
pub(crate) fn debit(method: &str) -> bool {
    matches!(method, "ach" | "sepadirectdebit" | "directdebit_GB" | "eft_directdebit_CA")
}

impl Bank {
    pub(crate) fn number(&mut self) -> String {
        self.made += 1;
        format!("PSP{:013}", self.made)
    }

    /// The company a key belongs to. None when it is not good at the address it was sent to.
    fn company(&self, key: &str) -> Option<usize> {
        if let Some(n) = self.companies.iter().position(|c| c.key == key) {
            return Some(n + 1);
        }
        let elsewhere =
            key.starts_with(LIVE) || self.wrong_keys.iter().any(|k| k == key) || self.companies.iter().any(|c| c.key.strip_prefix(LIVE) == Some(key));
        (!elsewhere).then_some(0)
    }

    /// Whoever comes next with a request holds this key. False when it opens nothing.
    pub fn is_asked_by(&mut self, key: &str) -> bool {
        let company = self.company(key);
        self.asker = company.unwrap_or(0);
        company.is_some()
    }

    /// The merchant account of whoever asks, when it is not the first company.
    pub fn own_merchant(&self) -> Option<String> {
        self.asker.checked_sub(1).map(|n| self.companies[n].merchant.clone())
    }

    pub(crate) fn may_use(&self, merchant: &str) -> bool {
        match self.own_merchant() {
            Some(own) => own == merchant,
            None => !self.companies.iter().any(|c| c.merchant == merchant && !c.key.starts_with(LIVE)),
        }
    }

    /// Whether this charge is in the book of whoever asks.
    pub(crate) fn in_own_book(&self, c: &Charge) -> bool {
        self.company(&c.asked_by) == Some(self.asker)
    }

    /// What becomes of a request for a refund: whether it arrives, and whether its answer does.
    pub fn refund_comes(&mut self) -> (bool, bool) {
        let (many, done) = self.refunds_lost;
        self.refunds_lost.0 = many.saturating_sub(1);
        if many == 0 { (true, true) } else { (done, false) }
    }

    pub fn refuses_keys(&self) -> Option<(u16, Value)> {
        let refused = self.keys_refused || self.refuses_until.is_some_and(|until| Utc::now() < until);
        refused.then(|| no(401, "000", "HTTP Status Response - Unauthorized"))
    }

    /// The keys are no good any more, if that was to follow what was just made.
    fn then_refuse(&mut self) {
        if let Some(after) = self.refuses_after_next.take() {
            self.refuses_until = Some(Utc::now() + after);
        }
    }

    /// An answer is ready to go. Gives whether it refuses a key.
    pub fn answer_comes(&mut self, status: u16) -> bool {
        self.held.came += 1;
        status == 401
    }

    pub fn holds_an_answer(&self, refusal: bool) -> bool {
        if refusal { self.held.refusals } else { self.held.others }
    }

    /// How many answers were ready since they began to be held.
    pub fn answers_ready(&self) -> u32 {
        self.held.came
    }

    pub(crate) fn knows(&self, key: &str) -> bool {
        self.keys.contains_key(&(self.asker, key.to_string()))
    }

    /// The first answer to a key, for as long as the key is known.
    pub(crate) fn repeat(&mut self, key: &str, request: &Value, now: DateTime<Utc>) -> Option<(u16, Value)> {
        let known = self.keys.get(&(self.asker, key.to_string())).filter(|k| now - k.at < self.keys_last)?;
        // The documentation does not say what becomes of another request under a used key, so nobody may count on it.
        if known.request != *request {
            self.book.misuse.push(format!("the key {key} was used for another request"));
        }
        Some((known.status, known.body.clone()))
    }

    pub(crate) fn keep(&mut self, key: &str, request: &Value, now: DateTime<Utc>, (status, body): (u16, Value)) -> (u16, Value) {
        self.keys.insert((self.asker, key.into()), Answered { at: now, request: request.clone(), status, body: body.clone() });
        (status, body)
    }

    /// A fee is taken from what comes in, and not given back with a refund.
    pub(crate) fn moved(&mut self, c: &Charge, by: &str, kind: &str, amount: i64, now: DateTime<Utc>) {
        let fee = if kind == "Settled" { 30 } else { 0 };
        self.book.moves.push(Move { psp: c.psp.clone(), by: by.into(), kind: kind.into(), amount, fee, at: now, batch: None });
    }

    /// The settlement details report of one payout.
    pub fn report(&self, merchant: &str, batch: u32) -> Option<String> {
        let rows: Vec<&Move> = self.book.moves.iter().filter(|m| m.batch == Some(batch)).collect();
        let paid = self.book.payouts.iter().find(|p| p.batch == batch)?;
        let (day, currency) = (paid.at.format("%Y-%m-%d %H:%M:%S"), &paid.currency);
        let money = |minor: i64| money(minor, currency);
        // A column holds either what left or what came.
        let sides = |minor: i64| if minor < 0 { (money(-minor), String::new()) } else { (String::new(), money(minor)) };
        let mut out = String::from(
            "Company Account,Merchant Account,Psp Reference,Merchant Reference,Payment Method,Creation Date,TimeZone,Type,Modification Reference,Gross Currency,Gross Debit (GC),Gross Credit (GC),Exchange Rate,Net Currency,Net Debit (NC),Net Credit (NC),Commission (NC),Batch Number\n",
        );
        let mut whole = paid.differs;
        for cost in self.book.costs.iter().filter(|c| c.batch == Some(batch)) {
            let (debit, credit) = sides(cost.amount);
            for n in 0..cost.many {
                whole += cost.amount;
                let (psp, kind, about) = match cost.what {
                    Beside::Fee => (String::new(), "Fee", "Monthly fee"),
                    Beside::Other => (String::new(), "MiscCosts", "Something else"),
                    Beside::Elsewhere => (format!("ELSEWHERE{batch}N{n}"), "Settled", ""),
                };
                out += &format!("Tidewater,{merchant},{psp},,,{day},UTC,{kind},{about},{currency},{debit},{credit},1,{currency},{debit},{credit},,{batch}\n");
            }
        }
        for m in rows {
            let c = self.book.charges.iter().find(|c| c.psp == m.psp)?;
            let ((debit, credit), (net_debit, net_credit)) = (sides(m.amount), sides(m.amount - m.fee));
            let commission = if m.fee > 0 { money(m.fee) } else { String::new() };
            whole += m.amount - m.fee;
            out += &format!(
                "Tidewater,{merchant},{},{},{},{},UTC,{},{},{},{debit},{credit},1,{},{net_debit},{net_credit},{commission},{batch}\n",
                m.psp,
                c.reference,
                c.method,
                m.at.format("%Y-%m-%d %H:%M:%S"),
                m.kind,
                m.by,
                c.currency,
                c.currency
            );
        }
        let (net_debit, net_credit) = sides(-whole);
        out += &format!("Tidewater,{merchant},,,,{day},UTC,MerchantPayout,\"TX{batch} batch {batch}\",,,,,{currency},{net_debit},{net_credit},,{batch}\n");
        Some(out)
    }

    /// Puts a notice about a payment in the outbox. It says success, unless told otherwise.
    pub(crate) fn tell(&mut self, c: &Charge, event: &str, psp: &str, about: About, now: DateTime<Utc>) {
        self.says(Notice {
            merchant: c.merchant.clone(),
            event: event.into(),
            psp: psp.into(),
            original: about.original.into(),
            reference: about.reference.into(),
            amount: about.amount,
            currency: c.currency.clone(),
            success: about.success,
            method: c.method.clone(),
            reason: about.reason.into(),
            // The provider does not know who held a card to a reader.
            shopper: if c.token == READER { String::new() } else { c.shopper.clone() },
            stored: None,
            page: self.page_of(c),
            answer_by: self.days_to_answer.filter(|_| event == "CHARGEBACK").map(|days| now + TimeDelta::days(days)),
            at: now,
        });
    }

    /// Whether nobody hears what became of the charges of this payer, or of anybody when none is named.
    pub(crate) fn silent_about(&self, shopper: Option<&String>) -> bool {
        self.stored.iter().any(|s| self.silent.contains_key(&s.token) && shopper.is_none_or(|x| *x == s.shopper))
    }

    /// Whether a request to charge this has to stand at the door.
    pub fn stands_at_the_door(&self, token: &str) -> bool {
        let gets_lost = self.lost.contains(token) || self.next.get(token).and_then(VecDeque::front) == Some(&Next::LoseRequest);
        self.door.contains_key(token) && !gets_lost
    }

    pub fn comes_to_the_door(&mut self, token: &str) {
        if let Some(came) = self.door.get_mut(token) {
            *came += 1;
        }
    }

    /// How many requests came to stand at the door for each method.
    pub fn at_the_door(&self) -> HashMap<String, u32> {
        self.door.clone()
    }

    /// How long the answer to this request takes. None is one that nobody ever hears.
    pub fn takes(&mut self, token: &str) -> Option<u64> {
        *self.asked.entry(token.into()).or_default() += 1;
        let (seconds, once) = self.slow.get(token).copied().unwrap_or((Some(0), false));
        if once {
            self.slow.remove(token);
        }
        seconds
    }

    /// `POST /payments` with a stored method.
    pub fn pay(&mut self, asked_by: &str, key: &str, request: &Value, now: DateTime<Utc>) -> Said {
        let token = text(request, "/paymentMethod/storedPaymentMethodId");
        if self.lost.contains(&token) {
            return None;
        }
        if let Some(arrives) = self.silent.get_mut(&token) {
            if std::mem::take(arrives) {
                self.paid(asked_by, key, request, now, &token, None);
            }
            return None;
        }
        let next = self.next.get_mut(&token).and_then(VecDeque::pop_front);
        if next == Some(Next::LoseRequest) {
            return None;
        }
        let said = self.paid(asked_by, key, request, now, &token, next.as_ref());
        (next != Some(Next::LoseAnswer)).then_some(said)
    }

    fn paid(&mut self, asked_by: &str, key: &str, request: &Value, now: DateTime<Utc>, token: &str, next: Option<&Next>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        if key.len() > 64 {
            return no(422, "702", "The idempotency key is too long");
        }
        if key.is_empty() {
            self.book.misuse.push(format!("a charge of {token} was asked for without a key"));
        } else if let Some(said) = self.repeat(key, request, now) {
            return said;
        }
        let (merchant, shopper) = (text(request, "/merchantAccount"), text(request, "/shopperReference"));
        if !self.may_use(&merchant) {
            return no(403, "901", "Invalid Merchant Account");
        }
        let (amount, currency) = (request.pointer("/amount/value").and_then(Value::as_i64).unwrap_or(0), text(request, "/amount/currency"));
        if amount <= 0 || currency.len() != 3 {
            return no(422, "100", "No amount specified");
        }
        let Some(method) = self.stored.iter().find(|s| s.merchant == merchant && s.shopper == shopper && s.token == token).map(|s| s.method.clone()) else {
            self.book.not_held.push(token.into());
            return no(422, "800", "Contract not found");
        };
        if self.kinds_off.contains(&method) {
            return self.keep(key, request, now, no(422, "905_1", "Could not find an acquirer account for this kind"));
        }
        if let Some(Next::TurnDown(code)) = next {
            return self.keep(key, request, now, no(422, code, "This cannot be done now"));
        }
        let (psp, reference) = (self.number(), text(request, "/reference"));
        let refusal = if let Some(Next::Refuse(code)) = next { Some(code.clone()) } else { None };
        let of_debits = self.of_debits.unwrap_or(match method.as_str() {
            _ if self.at_stripe => OfDebits::UnderWay,
            "ach" => OfDebits::Taken,
            _ => OfDebits::Nothing,
        });
        let state = if refusal.is_some() {
            State::Refused
        } else if debit(&method) && of_debits != OfDebits::Taken {
            State::Pending
        } else {
            State::Taken
        };
        let c = Charge {
            psp: psp.clone(),
            merchant,
            reference: reference.clone(),
            shopper,
            token: token.into(),
            amount,
            currency,
            method,
            state,
            asked_by: asked_by.into(),
            at: now,
        };
        self.book.charges.push(c.clone());
        self.then_refuse();
        let body = match (state, refusal) {
            (State::Refused, Some(code)) => {
                self.codes.insert(psp.clone(), code.clone());
                self.tell(&c, "AUTHORISATION", &psp, About { original: "", reference: &reference, amount, success: false, reason: "Refused" }, now);
                json!({ "pspReference": psp, "resultCode": "Refused", "refusalReason": "Refused", "refusalReasonCode": code, "merchantReference": reference })
            }
            (State::Pending, _) => {
                if of_debits == OfDebits::UnderWay {
                    self.tell(&c, "PENDING", &psp, About { original: "", reference: &reference, amount, success: true, reason: "" }, now);
                }
                json!({ "pspReference": psp, "resultCode": "Received", "merchantReference": reference })
            }
            _ => {
                self.moved(&c, "", "Settled", amount, now);
                self.tell(&c, "AUTHORISATION", &psp, About { original: "", reference: &reference, amount, success: true, reason: "" }, now);
                json!({ "pspReference": psp, "resultCode": "Authorised", "merchantReference": reference, "amount": request["amount"] })
            }
        };
        if key.is_empty() { (200, body) } else { self.keep(key, request, now, (200, body)) }
    }

    /// `POST /payments/{psp}/refunds`. Whether it can be given is said in a notice.
    pub fn refund(&mut self, payment: &str, key: &str, request: &Value, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        if let Some(said) = self.repeat(key, request, now) {
            return said;
        }
        let Some(c) = self.book.charges.iter().find(|c| c.psp == payment && self.in_own_book(c)).cloned() else {
            return no(422, "167", "Original pspReference required for this operation");
        };
        let amount = request.pointer("/amount/value").and_then(Value::as_i64).unwrap_or(0);
        let (psp, reference) = (self.number(), text(request, "/reference"));
        let before: i64 = self.book.refunds.iter().filter(|r| r.payment == payment && matches!(r.state, Back::Asked | Back::Given)).map(|r| r.amount).sum();
        let why = if c.state != State::Taken {
            "Transaction hasn't been captured, refund not possible"
        } else if amount <= 0 || before + amount > c.amount && !self.refunds_unchecked {
            "Requested refund amount too high"
        } else {
            ""
        };
        let state = if why.is_empty() { Back::Given } else { Back::Refused };
        self.book.refunds.push(Refund { psp: psp.clone(), payment: payment.into(), reference: reference.clone(), amount, state, at: now, back_at: None });
        self.then_refuse();
        if state == Back::Given {
            self.moved(&c, &psp, "Refunded", -amount, now);
        }
        self.tell(&c, "REFUND", &psp, About { original: payment, reference: &reference, amount, success: why.is_empty(), reason: why }, now);
        let body = json!({ "merchantAccount": c.merchant, "paymentPspReference": payment, "pspReference": psp, "reference": reference, "status": "received", "amount": request["amount"] });
        self.keep(key, request, now, (201, body))
    }

    /// `POST /cancels`, for a payment known only by the merchant's reference.
    pub fn cancel(&mut self, key: &str, request: &Value, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        if let Some(said) = self.repeat(key, request, now) {
            return said;
        }
        let (psp, about) = (self.number(), text(request, "/paymentReference"));
        if let Some(n) = self.book.charges.iter().position(|c| c.reference == about && c.state == State::Taken && self.in_own_book(c)) {
            self.book.charges[n].state = State::Cancelled;
            let c = self.book.charges[n].clone();
            self.never_came(&c, &psp, now);
            self.tell(&c, "TECHNICAL_CANCEL", &psp, About { original: &c.psp, reference: &c.reference, amount: c.amount, success: true, reason: "" }, now);
        }
        let body = json!({ "paymentReference": about, "pspReference": psp, "reference": request["reference"], "status": "received" });
        self.keep(key, request, now, (201, body))
    }

    /// `GET /storedPaymentMethods`.
    pub fn list(&self, merchant: &str, shopper: &str) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        let methods: Vec<Value> = self
            .stored
            .iter()
            .filter(|s| s.merchant == merchant && s.shopper == shopper)
            .map(|s| {
                let models = json!(["CardOnFile", "Subscription", "UnscheduledCardOnFile"]);
                if debit(&s.method) {
                    json!({ "id": s.token, "type": s.method, "name": "Bank account", "lastFour": s.last_four, "supportedRecurringProcessingModels": models })
                } else {
                    json!({ "id": s.token, "type": "scheme", "brand": s.method, "name": "VISA", "lastFour": s.last_four, "expiryMonth": "12", "expiryYear": "2099", "supportedRecurringProcessingModels": models })
                }
            })
            .collect();
        (200, json!({ "merchantAccount": merchant, "shopperReference": shopper, "storedPaymentMethods": methods }))
    }

    pub(crate) fn charge_at(&self, payment: &str) -> Result<usize, String> {
        self.book.charges.iter().position(|c| c.psp == payment).ok_or_else(|| format!("there is no payment {payment}"))
    }

    fn dispute_at(&self, payment: &str) -> Result<usize, String> {
        self.book.disputes.iter().position(|d| d.payment == payment).ok_or_else(|| format!("{payment} is not disputed"))
    }

    /// A step of a dispute. All of its notices carry the reference of the dispute.
    fn dispute(&mut self, payment: &str, event: &str, withdrawn: bool, reason: &str, now: DateTime<Utc>) -> Result<(), String> {
        let (c, d) = (self.book.charges[self.charge_at(payment)?].clone(), self.dispute_at(payment)?);
        self.book.disputes[d].withdrawn = withdrawn;
        let d = self.book.disputes[d].clone();
        let original = if self.name_originals || event == "CHARGEBACK" { payment } else { "" };
        match event {
            "CHARGEBACK" => self.moved(&c, &d.psp, "Chargeback", -d.amount, now),
            "SECOND_CHARGEBACK" => self.moved(&c, &d.psp, "SecondChargeback", -d.amount, now),
            "CHARGEBACK_REVERSED" => self.moved(&c, &d.psp, "ChargebackReversed", d.amount, now),
            _ => {}
        }
        self.tell(&c, event, &d.psp, About { original, reference: &c.reference, amount: d.amount, success: true, reason }, now);
        Ok(())
    }

    fn given(&self, refund: &str) -> Result<(Charge, Refund), String> {
        let r = self.book.refunds.iter().find(|r| r.psp == refund && r.state == Back::Given).ok_or("this refund was not given")?;
        Ok((self.book.charges[self.charge_at(&r.payment)?].clone(), r.clone()))
    }

    /// A refund did not reach the payer, and the club has the money again.
    fn refund_is_back(&mut self, refund: &str, kind: &str, word: Option<&str>, now: DateTime<Utc>) -> Result<(), String> {
        let n = self.book.refunds.iter().position(|r| r.psp == refund && r.state == Back::Given).ok_or("this refund was not given")?;
        self.book.refunds[n].state = Back::Returned;
        self.book.refunds[n].back_at = Some(now);
        let r = self.book.refunds[n].clone();
        let c = self.book.charges[self.charge_at(&r.payment)?].clone();
        self.moved(&c, &r.psp, kind, r.amount, now);
        if let Some(word) = word {
            let about = About { original: &r.payment, reference: &r.reference, amount: r.amount, success: true, reason: "The account is closed" };
            self.tell(&c, word, &r.psp, about, now);
        }
        Ok(())
    }

    /// Money that was authorised and not taken is in no payout. What was paid out already goes back in the next payout.
    fn never_came(&mut self, c: &Charge, by: &str, now: DateTime<Utc>) {
        self.book.moves.retain(|m| m.psp != c.psp || m.batch.is_some() || m.kind == "CaptureFailed");
        let paid_out: i64 = self.book.moves.iter().filter(|m| m.psp == c.psp && matches!(m.kind.as_str(), "Settled" | "CaptureFailed")).map(|m| m.amount).sum();
        if paid_out > 0 {
            self.moved(c, by, "CaptureFailed", -paid_out, now);
        }
    }

    fn says(&mut self, n: Notice) {
        self.said.push(n.clone());
        self.outbox.push(n);
    }

    /// One file for each merchant account, with a row for each step that is told of in a notice as well.
    fn report_disputes(&mut self, from: usize, now: DateTime<Utc>) -> Result<(), String> {
        let new: Vec<(Notice, &str)> = self.said[from..].iter().filter_map(|n| Some((n.clone(), record_of(&n.event)?))).collect();
        self.disputes_told = self.said.len();
        let merchants: BTreeSet<&str> = new.iter().map(|(n, _)| n.merchant.as_str()).collect();
        if merchants.is_empty() {
            return Err("nothing was disputed since the last report".into());
        }
        for merchant in merchants {
            let mut out = String::from(
                "Company Account,Merchant Account,Psp Reference,Merchant Reference,Payment Method,Record Date,Dispute Currency,Dispute Amount,Record Type,Dispute PSP Reference,Dispute Reason,Payment Currency,CB Reason Code,NoF Reason Code\n",
            );
            for (n, record) in new.iter().filter(|(n, _)| n.merchant == merchant) {
                let payment = if n.original.is_empty() { self.book.disputes.iter().find(|d| d.psp == n.psp).map_or("", |d| &d.payment) } else { &n.original };
                let (code, words) = n.reason.split_once(' ').filter(|_| *record == "Chargeback").unwrap_or(("", &n.reason));
                out += &format!(
                    "Tidewater,{merchant},{payment},{},{},{},{},{},{record},{},{words},{},{code},{}\n",
                    n.reference,
                    n.method,
                    n.at.format("%Y-%m-%d %H:%M:%S"),
                    n.currency,
                    money(n.amount, &n.currency),
                    n.psp,
                    n.currency,
                    if n.event == FRAUD { "6" } else { "" }
                );
            }
            let file = format!("dispute_report_{}.csv", self.dispute_reports.len() + 1);
            let url = format!("{}/reports/download/MerchantAccount/{merchant}/{file}", self.address);
            self.dispute_reports.push((format!("{merchant}/{file}"), out));
            self.says(Notice {
                merchant: merchant.into(),
                event: "REPORT_AVAILABLE".into(),
                psp: file,
                original: String::new(),
                reference: String::new(),
                amount: 0,
                currency: String::new(),
                success: true,
                method: String::new(),
                reason: url,
                shopper: String::new(),
                stored: None,
                page: None,
                answer_by: None,
                at: now,
            });
        }
        Ok(())
    }

    pub fn dispute_report(&self, merchant: &str, file: &str) -> Option<String> {
        let name = format!("{merchant}/{file}");
        self.dispute_reports.iter().find(|(n, _)| *n == name).map(|(_, text)| text.clone())
    }

    /// Announces the report of a payout.
    pub(crate) fn report_is_ready(&mut self, batch: u32, merchant: &str, currency: &str, now: DateTime<Utc>) {
        let file = format!("{REPORT}{batch}.csv");
        let url = format!("{}/reports/download/MerchantAccount/{merchant}/{file}", self.address);
        self.says(Notice {
            merchant: merchant.into(),
            event: "REPORT_AVAILABLE".into(),
            psp: file,
            original: String::new(),
            reference: String::new(),
            amount: 0,
            currency: currency.into(),
            success: true,
            method: String::new(),
            reason: url,
            shopper: String::new(),
            stored: None,
            page: None,
            answer_by: None,
            at: now,
        });
    }

    /// `POST /sessions` for a page at the provider that stores a method and takes nothing.
    pub fn session(&mut self, key: &str, request: &Value, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(refused) = self.refuses_keys() {
            return refused;
        }
        if text(request, "/returnUrl").is_empty() || text(request, "/shopperReference").len() < 3 {
            return no(422, "100", "Required field is missing");
        }
        self.store_page(key, request, now)
    }

    /// The same without the rules of one provider about what a request looks like.
    pub(crate) fn store_page(&mut self, key: &str, request: &Value, now: DateTime<Utc>) -> (u16, Value) {
        if let Some(said) = self.repeat(key, request, now) {
            return said;
        }
        self.pages.push(Page {
            merchant: text(request, "/merchantAccount"),
            shopper: text(request, "/shopperReference"),
            reference: text(request, "/reference"),
            currency: text(request, "/amount/currency"),
        });
        let id = format!("CS{}", self.number());
        let url = format!("https://pages.invalid/{id}");
        self.keep(key, request, now, (201, json!({ "id": id, "url": url, "mode": "hosted", "expiresAt": now + TimeDelta::hours(1) })))
    }

    fn stored_on_page(&mut self, token: String, method: String, last_four: String, now: DateTime<Utc>) -> Result<(), String> {
        let page = self.pages.pop().ok_or("no page is open")?;
        let psp = self.number();
        self.says(Notice {
            merchant: page.merchant.clone(),
            event: "AUTHORISATION".into(),
            psp,
            original: String::new(),
            reference: page.reference,
            amount: 0,
            currency: page.currency,
            success: true,
            method: method.clone(),
            reason: String::new(),
            shopper: page.shopper.clone(),
            stored: Some((token.clone(), last_four.clone())),
            page: None,
            answer_by: None,
            at: now,
        });
        self.stored.push(Stored { merchant: page.merchant, shopper: page.shopper, token, method, last_four });
        Ok(())
    }

    pub fn happen(&mut self, event: Event, now: DateTime<Utc>) -> Result<(), String> {
        match event {
            Event::Store(s) => self.stored.push(s),
            Event::StoredIsGone { token } => {
                let s = self.stored.iter().find(|s| s.token == token).cloned().ok_or("nothing is stored under this")?;
                let psp = self.number();
                self.says(Notice {
                    merchant: s.merchant,
                    event: GONE.into(),
                    psp,
                    original: String::new(),
                    reference: String::new(),
                    amount: 0,
                    currency: String::new(),
                    success: true,
                    method: s.method,
                    reason: String::new(),
                    shopper: s.shopper,
                    stored: Some((token, s.last_four)),
                    page: None,
                    answer_by: None,
                    at: now,
                });
            }
            Event::StoredOnPage { token, method, last_four } => self.stored_on_page(token, method, last_four, now)?,
            Event::Next { token, what } => self.next.entry(token).or_default().extend(what),
            Event::AnswersWait { on } => self.answers_wait = on,
            Event::Slow { token, seconds, once } => {
                self.slow.insert(token, (seconds, once));
            }
            Event::ChargesLost { token, lost: true } => {
                self.lost.insert(token);
            }
            Event::ChargesLost { token, lost: false } => {
                self.lost.remove(&token);
            }
            Event::ChargesWait { token, on: true } => {
                self.door.insert(token, 0);
            }
            Event::ChargesWait { token, on: false } => {
                self.door.remove(&token);
            }
            Event::Silent { token, arrives } => {
                self.silent.insert(token, arrives);
            }
            Event::Speaks { token } => {
                self.silent.remove(&token);
            }
            Event::KeysRefused(refused) => {
                self.keys_refused = refused;
                (self.refuses_after_next, self.refuses_until) = (None, None);
            }
            Event::RefundsUnread(unread) => self.refunds_unread = unread,
            Event::Company { key, merchant } => {
                if !self.companies.iter().any(|c| c.key == key) {
                    self.companies.push(Company { key, merchant });
                }
            }
            Event::KindOff { method, off: true } => {
                self.kinds_off.insert(method);
            }
            Event::KindOff { method, off: false } => {
                self.kinds_off.remove(&method);
            }
            Event::KeyIsWrong(key) => self.wrong_keys.push(key),
            Event::DebitsSay(what) => self.of_debits = Some(what),
            Event::NoticesWait(true) => self.kept_back.append(&mut self.outbox),
            Event::NoticesWait(false) => {
                self.kept_back.append(&mut self.outbox);
                self.outbox = std::mem::take(&mut self.kept_back);
            }
            Event::NoticesLost => self.outbox.clear(),
            Event::DisputeReport => self.report_disputes(self.disputes_told, now)?,
            Event::DisputesOfTheMonth => self.report_disputes(0, now)?,
            Event::SomethingNew { payment } => {
                let (c, psp) = (self.book.charges[self.charge_at(&payment)?].clone(), self.number());
                let about = About { original: &payment, reference: &c.reference, amount: c.amount, success: true, reason: "" };
                self.tell(&c, "SOMETHING_NEW", &psp, about, now);
            }
            Event::RefundsLost { many, done } => self.refunds_lost = (many, done),
            Event::KeysRefusedAfterNext { hours } => self.refuses_after_next = Some(TimeDelta::hours(hours)),
            Event::AnswersHeld { refusals, others } => {
                let came = if self.held.refusals || self.held.others { self.held.came } else { 0 };
                self.held = Held { refusals, others, came };
            }
            Event::NameOriginals(named) => self.name_originals = named,
            Event::Payouts(what) => self.of_payouts(what, now),
            Event::DaysToAnswer(days) => self.days_to_answer = Some(days),
            Event::DisputeAnswered { payment } => self.dispute(&payment, "INFORMATION_SUPPLIED", true, "", now)?,
            Event::OnPage { url, how } => self.on_page(&url, how, now)?,
            Event::PageHabits(habits) => self.pay_pages.habits = habits,
            Event::RefundsUnchecked => self.refunds_unchecked = true,
            Event::Payout => self.pay_out(now)?,
            Event::AtReader { device, what } => self.at_reader(device, what),
            Event::NobodyAtReader { device } => self.nobody_at_reader(&device, now),
            Event::ReaderForgets { device } => self.reader_forgets(&device),
            Event::ReaderSilent { device, silent } => self.reader_silent(device, silent),
            Event::ReaderHoldsAnswers { device, until } => self.reader_holds_answers(device, until),
            Event::ArrivesAtReader { device } => self.arrives_at_reader(&device)?,
            Event::FinishAtReader { device, shopper } => self.finish_at_reader(&device, &shopper, now)?,
            Event::Settle { payment } => {
                let n = self.charge_at(&payment)?;
                if self.book.charges[n].state != State::Pending {
                    return Err(format!("{payment} is not pending"));
                }
                self.book.charges[n].state = State::Taken;
                let c = self.book.charges[n].clone();
                self.moved(&c, "", "Settled", c.amount, now);
                self.tell(&c, "AUTHORISATION", &c.psp, About { original: "", reference: &c.reference, amount: c.amount, success: true, reason: "" }, now);
            }
            Event::DebitFails { payment, code } => {
                let n = self.charge_at(&payment)?;
                if self.book.charges[n].state != State::Pending {
                    return Err(format!("{payment} is not pending"));
                }
                self.book.charges[n].state = State::Refused;
                let c = self.book.charges[n].clone();
                self.codes.insert(payment, code.clone());
                self.tell(&c, "AUTHORISATION", &c.psp, About { original: "", reference: &c.reference, amount: c.amount, success: false, reason: &code }, now);
            }
            Event::Chargeback { payment, reason } => {
                let n = self.charge_at(&payment)?;
                if self.book.charges[n].state != State::Taken {
                    return Err(format!("{payment} was not taken"));
                }
                let (psp, amount) = (self.number(), self.book.charges[n].amount);
                self.codes.insert(psp.clone(), reason.clone());
                self.book.disputes.push(Dispute { psp, payment: payment.clone(), amount, withdrawn: true, at: now });
                self.dispute(&payment, "CHARGEBACK", true, &reason, now)?;
            }
            Event::TakenAgain { payment } => {
                let mut c = self.book.charges[self.charge_at(&payment)?].clone();
                if c.state != State::Taken {
                    return Err(format!("{payment} was not taken"));
                }
                (c.psp, c.at) = (self.number(), now);
                self.book.taken_again.push(c.psp.clone());
                self.book.charges.push(c.clone());
                self.moved(&c, "", "Settled", c.amount, now);
                self.tell(&c, "AUTHORISATION", &c.psp, About { original: "", reference: &c.reference, amount: c.amount, success: true, reason: "" }, now);
            }
            Event::FraudReported { payment } => {
                let (c, psp) = (self.book.charges[self.charge_at(&payment)?].clone(), self.number());
                if c.state != State::Taken {
                    return Err(format!("{payment} was not taken"));
                }
                let about = About { original: &payment, reference: &c.reference, amount: c.amount, success: true, reason: "Card Not Present Fraud" };
                self.tell(&c, FRAUD, &psp, about, now);
            }
            Event::DisputeLost { payment } => self.dispute(&payment, "DISPUTE_DEFENSE_PERIOD_ENDED", true, "", now)?,
            Event::DisputeWon { payment } => self.dispute(&payment, "CHARGEBACK_REVERSED", false, "", now)?,
            Event::SecondChargeback { payment } => self.dispute(&payment, "SECOND_CHARGEBACK", true, "", now)?,
            Event::CaptureFailed { payment } => {
                let n = self.charge_at(&payment)?;
                self.book.charges[n].state = State::CaptureFailed;
                let (c, psp) = (self.book.charges[n].clone(), self.number());
                self.never_came(&c, &psp, now);
                self.tell(
                    &c,
                    "CAPTURE_FAILED",
                    &psp,
                    About { original: &payment, reference: &c.reference, amount: c.amount, success: true, reason: "Capture failed" },
                    now,
                );
            }
            Event::CapturedAfterAll { payment } => {
                let n = self.charge_at(&payment)?;
                if self.book.charges[n].state != State::CaptureFailed {
                    return Err(format!("{payment} did not fail"));
                }
                self.book.charges[n].state = State::Taken;
                let (c, psp) = (self.book.charges[n].clone(), self.number());
                self.moved(&c, "", "Settled", c.amount, now);
                self.tell(
                    &c,
                    "CAPTURE",
                    &psp,
                    About { original: &payment, reference: &c.reference, amount: c.amount, success: true, reason: "Transaction Auto-recaptured" },
                    now,
                );
            }
            Event::NotReceived { payment, told } => {
                let n = self.charge_at(&payment)?;
                if self.book.charges[n].state != State::Taken {
                    return Err(format!("{payment} was not taken"));
                }
                self.book.charges[n].state = State::CaptureFailed;
                let (c, psp) = (self.book.charges[n].clone(), self.number());
                self.moved(&c, &psp, "SettledReversed", -c.amount, now);
                if told {
                    let about = About { original: &payment, reference: &c.reference, amount: c.amount, success: true, reason: "" };
                    self.tell(&c, "SETTLED_REVERSED", &psp, about, now);
                }
            }
            Event::RefundReturned { refund } => self.refund_is_back(&refund, "RefundedReversed", Some("REFUNDED_REVERSED"), now)?,
            Event::RefundFails { refund, told } => self.refund_is_back(&refund, "RefundFailed", told.then_some("REFUND_FAILED"), now)?,
            Event::RefundNotCleared { refund, told } => {
                let (c, r) = self.given(&refund)?;
                self.moved(&c, &r.psp, "RefundNotCleared", r.amount, now);
                if told {
                    let about = About { original: &r.payment, reference: &r.reference, amount: r.amount, success: true, reason: "" };
                    self.tell(&c, "REFUND_NOT_CLEARED", &r.psp, about, now);
                }
            }
            Event::RefundClearedLate { refund } => {
                let (c, r) = self.given(&refund)?;
                self.moved(&c, &r.psp, "Refunded", -r.amount, now);
            }
            Event::ReceivedLate { payment } => {
                let n = self.charge_at(&payment)?;
                if self.book.charges[n].state != State::CaptureFailed {
                    return Err(format!("the money of {payment} is not missing"));
                }
                self.book.charges[n].state = State::Taken;
                let c = self.book.charges[n].clone();
                self.moved(&c, "", "Settled", c.amount, now);
            }
        }
        Ok(())
    }
}

/// The notice about a stored method that was deleted.
pub(crate) const GONE: &str = "recurring.token.disabled";

/// The notice that passes on what a card holder told the bank.
pub(crate) const FRAUD: &str = "NOTIFICATION_OF_FRAUD";

/// What a report of disputes calls something that a notice tells of.
fn record_of(event: &str) -> Option<&'static str> {
    Some(match event {
        "CHARGEBACK" => "Chargeback",
        "SECOND_CHARGEBACK" => "SecondChargeback",
        "CHARGEBACK_REVERSED" => "ChargebackReversed",
        FRAUD => "NotificationOfFraud",
        _ => return None,
    })
}

fn money(minor: i64, currency: &str) -> String {
    if currency == "JPY" { minor.to_string() } else { format!("{}.{:02}", minor / 100, minor % 100) }
}

/// Signs an item over its eight fields, as the documentation describes.
pub fn sign(n: &Notice, key: &[u8]) -> String {
    let over =
        [&n.psp, &n.original, &n.merchant, &n.reference, &n.amount.to_string(), &n.currency, &n.event, &n.success.to_string()].map(String::as_str).join(":");
    sign_all(&over, key)
}

fn sign_all(over: &str, key: &[u8]) -> String {
    use base64::Engine;
    use hmac::{KeyInit, Mac};
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(key).unwrap_or_else(|_| unreachable!("a key can have any length"));
    mac.update(over.as_bytes());
    base64::prelude::BASE64_STANDARD.encode(mac.finalize().into_bytes())
}

/// A notice about a stored method has another shape, and is signed as a whole in a header. Gives the body and the signature.
pub fn token_letter(n: &Notice, key: &[u8]) -> Option<(String, String)> {
    let (token, _) = n.stored.as_ref().filter(|_| n.event == GONE)?;
    let body = json!({
        "type": n.event, "version": "1", "environment": "test", "createdAt": n.at.to_rfc3339(), "eventId": n.psp,
        "data": { "merchantAccount": n.merchant, "shopperReference": n.shopper, "storedPaymentMethodId": token, "type": n.method },
    });
    let body = body.to_string();
    let signature = sign_all(&body, key);
    Some((body, signature))
}

/// The body of one delivery.
pub fn letter(n: &Notice, key: &[u8]) -> Value {
    let mut more = json!({ "hmacSignature": sign(n, key), "shopperReference": n.shopper, "shopperInteraction": "ContAuth" });
    if let Some((token, last_four)) = &n.stored {
        more["shopperInteraction"] = "Ecommerce".into();
        more["cardSummary"] = last_four.as_str().into();
        more["tokenization.storedPaymentMethodId"] = token.as_str().into();
        more["tokenization.shopperReference"] = n.shopper.as_str().into();
        more["tokenization.store.operationType"] = "created".into();
    }
    if n.event == FRAUD {
        more["nofReasonCode"] = "6".into();
        more["nofSchemeCode"] = n.method.as_str().into();
    }
    if let Some(day) = n.answer_by {
        more["defensePeriodEndsAt"] = day.to_rfc3339().into();
    }
    if let Some(page) = &n.page {
        more["shopperInteraction"] = "Ecommerce".into();
        more["paymentLinkId"] = page.as_str().into();
    }
    json!({ "live": "false", "notificationItems": [{ "NotificationRequestItem": {
        "additionalData": more,
        "pspReference": n.psp, "originalReference": n.original, "merchantAccountCode": n.merchant, "merchantReference": n.reference,
        "amount": { "value": n.amount, "currency": n.currency }, "eventCode": n.event, "success": n.success.to_string(),
        "eventDate": n.at.to_rfc3339(), "paymentMethod": n.method, "reason": n.reason,
    } }] })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank() -> Bank {
        let mut b = Bank::default();
        for (token, method) in [("CARD", "visa"), ("DEBIT", "sepadirectdebit")] {
            let s = Stored { merchant: "Shop".into(), shopper: "S1".into(), token: token.into(), method: method.into(), last_four: "1111".into() };
            b.happen(Event::Store(s), Utc::now()).unwrap();
        }
        b
    }

    fn ask(token: &str, reference: &str) -> Value {
        json!({ "merchantAccount": "Shop", "amount": { "value": 12_900, "currency": "USD" }, "reference": reference, "shopperReference": "S1", "paymentMethod": { "storedPaymentMethodId": token } })
    }

    #[test]
    fn it_signs_like_the_example_in_the_documentation() {
        let n = Notice {
            merchant: "TestMerchant".into(),
            event: "AUTHORISATION".into(),
            psp: "7914073381342284".into(),
            original: String::new(),
            reference: "TestPayment-1407325143704".into(),
            amount: 1130,
            currency: "EUR".into(),
            success: true,
            method: String::new(),
            reason: String::new(),
            shopper: String::new(),
            stored: None,
            page: None,
            answer_by: None,
            at: Utc::now(),
        };
        let key = hex::decode("44782DEF547AAA06C910C43932B1EB0C71FC68D9D0C057550C48EC2ACF6BA056").unwrap();
        assert_eq!(sign(&n, &key), "coqCmt/IZ4E3CzPvMY8zTjQVL5hYJUiBRg8UU+iCWo0=");
    }

    #[test]
    fn a_method_stored_on_a_page_can_be_charged() {
        let (mut b, now) = (bank(), Utc::now());
        let page = json!({ "merchantAccount": "Shop", "amount": { "value": 0, "currency": "USD" }, "reference": "SETUP", "shopperReference": "SHOP9", "returnUrl": "https://club.invalid" });
        assert_eq!(b.session("page", &page, now).0, 201);
        b.happen(Event::StoredOnPage { token: "NEW".into(), method: "visa".into(), last_four: "4242".into() }, now).unwrap();
        let said = letter(&b.outbox[0], b"key");
        assert_eq!(text(&said, "/notificationItems/0/NotificationRequestItem/additionalData/tokenization.storedPaymentMethodId"), "NEW");
        assert_eq!(b.book.charges.len(), 0);
        let mut wanted = ask("NEW", "R1");
        wanted["shopperReference"] = "SHOP9".into();
        b.pay("k", "one", &wanted, now);
        assert_eq!(b.book.charges[0].state, State::Taken);
    }

    #[test]
    fn a_key_takes_the_money_once_until_it_is_forgotten() {
        let (mut b, now) = (bank(), Utc::now());
        let first = b.pay("k", "one", &ask("CARD", "R1"), now);
        assert_eq!(first, b.pay("k", "one", &ask("CARD", "R1"), now + TimeDelta::days(6)));
        assert_eq!((b.book.charges.len(), b.book.misuse.len()), (1, 0));
        b.pay("k", "one", &ask("CARD", "R1"), now + TimeDelta::days(7));
        assert_eq!(b.book.charges.len(), 2, "after a week the same request takes the money again");
        b.pay("k", "one", &ask("CARD", "R2"), now + TimeDelta::days(8));
        assert_eq!(b.book.misuse.len(), 1);
    }

    #[test]
    fn a_lost_answer_took_the_money_and_a_lost_request_did_not() {
        let (mut b, now) = (bank(), Utc::now());
        b.happen(Event::Next { token: "CARD".into(), what: vec![Next::LoseRequest, Next::LoseAnswer] }, now).unwrap();
        assert_eq!((b.pay("k", "a", &ask("CARD", "R1"), now), b.book.charges.len()), (None, 0));
        assert_eq!((b.pay("k", "a", &ask("CARD", "R1"), now), b.book.charges.len()), (None, 1));
        assert!(b.pay("k", "a", &ask("CARD", "R1"), now).is_some_and(|s| s.1["resultCode"] == "Authorised"));
        assert_eq!(b.book.charges.len(), 1);
    }

    #[test]
    fn keys_are_refused_from_the_moment_something_was_made() {
        let (mut b, now) = (bank(), Utc::now());
        b.happen(Event::KeysRefusedAfterNext { hours: 1 }, now).unwrap();
        assert!(b.pay("k", "a", &ask("CARD", "R1"), now).is_some_and(|s| s.0 == 200));
        assert!(b.pay("k", "a", &ask("CARD", "R1"), now).is_some_and(|s| s.0 == 401));
        b.happen(Event::KeysRefused(false), now).unwrap();
        assert!(b.pay("k", "a", &ask("CARD", "R1"), now).is_some_and(|s| s.0 == 200));
        assert_eq!(b.book.charges.len(), 1);
    }

    #[test]
    fn companies_know_nothing_of_each_other() {
        let (mut b, now) = (bank(), Utc::now());
        b.happen(Event::Company { key: "two".into(), merchant: "Other".into() }, now).unwrap();
        b.happen(Event::Company { key: "live/real".into(), merchant: "Shop".into() }, now).unwrap();
        b.stored.push(Stored { merchant: "Other".into(), ..b.stored[0].clone() });
        let mut asks = |who: &str, merchant: &str| {
            if !b.is_asked_by(who) {
                return 401;
            }
            let mut request = ask("CARD", "p1");
            request["merchantAccount"] = merchant.into();
            b.pay(who, merchant, &request, now).unwrap().0
        };
        assert_eq!([asks("one", "Shop"), asks("one", "Shop"), asks("one", "Other"), asks("two", "Shop")], [200, 200, 403, 403]);
        assert_eq!([asks("real", "Shop"), asks("live/one", "Shop"), asks("live/two", "Other")], [401, 401, 401]);
        assert_eq!([asks("two", "Other"), asks("live/real", "Shop")], [200, 200]);
        assert_eq!(b.book.charges.len(), 3, "each has a book of its own");
    }

    #[test]
    fn answers_of_one_kind_are_held() {
        let (mut b, now) = (bank(), Utc::now());
        b.happen(Event::AnswersHeld { refusals: true, others: true }, now).unwrap();
        let refusal = b.answer_comes(401);
        assert!(refusal && b.holds_an_answer(refusal) && b.holds_an_answer(b.answers_ready() == 0));
        b.happen(Event::AnswersHeld { refusals: true, others: false }, now).unwrap();
        assert!(b.holds_an_answer(true) && !b.holds_an_answer(false));
        assert_eq!(b.answers_ready(), 1);
    }

    #[test]
    fn requests_are_lost_for_as_long_as_it_is_said() {
        let (mut b, now) = (bank(), Utc::now());
        b.happen(Event::ChargesLost { token: "CARD".into(), lost: true }, now).unwrap();
        for _ in 0..5 {
            assert_eq!((b.pay("k", "a", &ask("CARD", "R1"), now), b.book.charges.len()), (None, 0));
        }
        b.happen(Event::ChargesLost { token: "CARD".into(), lost: false }, now).unwrap();
        assert!(b.pay("k", "a", &ask("CARD", "R1"), now).is_some());
        assert_eq!(b.book.charges.len(), 1);
    }

    #[test]
    fn a_request_stands_at_the_door_unless_it_gets_lost() {
        let (mut b, now) = (bank(), Utc::now());
        b.happen(Event::ChargesWait { token: "CARD".into(), on: true }, now).unwrap();
        b.happen(Event::Next { token: "CARD".into(), what: vec![Next::LoseRequest] }, now).unwrap();
        assert!(!b.stands_at_the_door("CARD"));
        assert_eq!(b.pay("k", "a", &ask("CARD", "R1"), now), None);
        assert!(b.stands_at_the_door("CARD") && !b.stands_at_the_door("OTHER"));
        b.comes_to_the_door("CARD");
        assert_eq!((b.at_the_door()["CARD"], b.book.charges.len()), (1, 0));
        b.happen(Event::ChargesWait { token: "CARD".into(), on: false }, now).unwrap();
        assert!(!b.stands_at_the_door("CARD"));
    }

    #[test]
    fn no_more_is_given_back_than_was_taken() {
        let (mut b, now) = (bank(), Utc::now());
        b.pay("k", "a", &ask("CARD", "R1"), now);
        let psp = b.book.charges[0].psp.clone();
        for key in ["f1", "f2"] {
            assert_eq!(b.refund(&psp, key, &json!({ "amount": { "value": 10_000, "currency": "USD" }, "reference": key }), now).0, 201);
        }
        assert_eq!(b.book.refunds.iter().map(|r| r.state).collect::<Vec<_>>(), [Back::Given, Back::Refused]);
        assert_eq!(b.outbox.iter().filter(|n| n.event == "REFUND").map(|n| n.success).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn a_payout_holds_all_that_moved_once() {
        let (mut b, now) = (bank(), Utc::now());
        b.pay("k", "a", &ask("CARD", "R1"), now);
        let psp = b.book.charges[0].psp.clone();
        b.refund(&psp, "f1", &json!({ "amount": { "value": 900, "currency": "USD" }, "reference": "f1" }), now);
        b.happen(Event::Payout, now).unwrap();
        let report = b.report("Shop", 1).unwrap();
        let rows: Vec<Vec<&str>> = report.lines().map(|l| l.split(',').collect()).collect();
        assert!(rows.iter().all(|r| r.len() == rows[0].len()), "{report}");
        // Type, what left and came before the fee, and what left and came of it.
        let said: Vec<[&str; 5]> = rows[1..].iter().map(|r| [r[7], r[10], r[11], r[14], r[15]]).collect();
        assert_eq!(said, [["Settled", "", "129.00", "", "128.70"], ["Refunded", "9.00", "", "9.00", ""], ["MerchantPayout", "", "", "119.70", ""]]);
        assert!(b.happen(Event::Payout, now).is_err(), "nothing is paid out twice");
        assert_eq!(b.report("Shop", 2), None);
    }

    #[test]
    fn a_bank_debit_arrives_later_and_can_come_back() {
        let (mut b, now) = (bank(), Utc::now());
        b.pay("k", "a", &ask("DEBIT", "R1"), now);
        let psp = b.book.charges[0].psp.clone();
        let back = || Event::Chargeback { payment: psp.clone(), reason: "R10".into() };
        assert!(b.happen(back(), now).is_err(), "nothing has been taken yet");
        b.happen(Event::Settle { payment: psp.clone() }, now).unwrap();
        b.happen(back(), now + TimeDelta::days(50)).unwrap();
        assert!(b.book.disputes[0].withdrawn);
        assert_eq!(b.outbox.iter().map(|n| n.event.as_str()).collect::<Vec<_>>(), ["AUTHORISATION", "CHARGEBACK"]);
    }

    #[test]
    fn a_debit_in_the_united_states_is_told_of_at_once() {
        let (mut b, now) = (bank(), Utc::now());
        let s = Stored { merchant: "Shop".into(), shopper: "S1".into(), token: "ACH".into(), method: "ach".into(), last_four: "1111".into() };
        b.happen(Event::Store(s), now).unwrap();
        let (_, said) = b.pay("k", "a", &ask("ACH", "R1"), now).unwrap();
        assert_eq!(text(&said, "/resultCode"), "Authorised");
        assert_eq!(b.book.charges[0].state, State::Taken);
        assert_eq!((b.outbox[0].event.as_str(), b.outbox[0].success, b.outbox[0].method.as_str()), ("AUTHORISATION", true, "ach"));
    }

    #[test]
    fn a_report_of_fraud_moves_no_money_and_names_the_payment() {
        let (mut b, now) = (bank(), Utc::now());
        b.pay("k", "a", &ask("CARD", "R1"), now);
        let (psp, moves) = (b.book.charges[0].psp.clone(), b.book.moves.len());
        b.happen(Event::FraudReported { payment: psp.clone() }, now).unwrap();
        assert_eq!((b.book.disputes.len(), b.book.moves.len()), (0, moves));
        let said = letter(b.outbox.last().unwrap(), b"key");
        let item = |at: &str| text(&said, &format!("/notificationItems/0/NotificationRequestItem{at}"));
        assert_eq!(item("/eventCode"), "NOTIFICATION_OF_FRAUD");
        assert_eq!(item("/originalReference"), psp);
        assert_ne!(item("/pspReference"), psp, "the report has a reference of its own");
        assert_eq!(item("/additionalData/nofReasonCode"), "6");
    }

    #[test]
    fn a_debit_that_was_paid_out_and_failed_goes_back_in_the_next_payout() {
        let (mut b, now) = (bank(), Utc::now());
        let word = |b: &Bank| b.outbox.iter().map(|n| n.event.clone()).collect::<Vec<_>>();
        b.happen(Event::DebitsSay(OfDebits::UnderWay), now).unwrap();
        b.pay("key", "k1", &ask("DEBIT", "pay1"), now);
        assert_eq!(word(&b), ["PENDING"]);
        let payment = b.book.charges[0].psp.clone();
        b.happen(Event::Settle { payment: payment.clone() }, now).unwrap();
        b.happen(Event::Payout, now).unwrap();
        b.happen(Event::CaptureFailed { payment }, now).unwrap();
        assert_eq!(b.book.moves.iter().map(|m| m.amount).collect::<Vec<_>>(), [12_900, -12_900]);
        b.happen(Event::DebitsSay(OfDebits::Taken), now).unwrap();
        b.pay("key", "k2", &ask("DEBIT", "pay2"), now);
        assert_eq!(b.book.charges[1].state, State::Taken);
    }
}
