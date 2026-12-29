//! Worlds in which things happen in an order nobody thought of. A seed gives the same world every
//! time, and one that breaks a rule is made shorter until only what matters is left.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::bank::{Back, Book, Charge, Event, Next, OfDebits, State};
use crate::person::Press;
use crate::reader::{AtReader, READER};
use crate::relay::Cut;
use crate::world::{FINANCE, MERCHANT, Member, NO_WORD, PRICE, REFUSED, World, list, number, says, string, token};

const DESK: &str = "V400m-100000001";
/// Whom the steps are about: a card, a card and a spare one, a bank account, a card, and a company
/// that pays a part for the last of them.
const PAYERS: usize = 5;
const MOST_OF_A_DAY: i64 = 21;
/// Longer than every step the club takes about a debt by itself.
const ALL_STEPS: u32 = 14;
/// The one with the bank account. What the bank takes back there cannot be won.
const DEBITS: usize = 2;

/// One thing that happens. One that makes no sense at its moment is left out, so that a shorter
/// list of steps is a story as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Days(u32),
    NightsWithoutNotices(u32),
    /// This month's bills, with a power cut at one of the statements when there is a number.
    Bill(Option<u64>),
    CardRefuses(usize),
    AnswersGetLost(usize),
    RequestGetsLost(usize),
    KeysRefusedForANight,
    /// From the moment the next charge or refund is made, for most of a day.
    KeysRefusedAfterNext,
    /// The function that asks the provider stops right before it saves the next answer.
    StopsBeforeSaving,
    /// The month is billed. The provider makes a charge and refuses the keys from then on, what Harbor should
    /// have written down is lost at that statement or with that function, and no word comes for some nights.
    ForgetsAndIsRefused(u64, u32),
    DebitArrives(usize),
    StaffCharge(usize),
    StaffChargeTwice(usize),
    Cash(usize),
    Reader(usize),
    ReaderUnheard(usize),
    Refund(usize, bool),
    CreditNote(usize),
    PaysByInvoice(usize),
    RemovesCard(usize),
    UsesSpare,
    Dispute(usize),
    DisputeWon(usize),
    DisputeLost(usize),
    DisputedAgain(usize),
    CaptureFails(usize),
    RefundComesBack,
    Payout,
    NoticesTwice,
    NoticesBackwards,
    PowerCut,
    DebitsSay(OfDebits),
}

/// A small generator of its own, so that a seed means the same with every version of everything.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }
}

/// What happens in the world of a seed.
pub fn steps(seed: u64) -> Vec<Step> {
    let mut dice = Dice::new(seed);
    let many = 8 + dice.below(10);
    // This takes no throw of the dice, so a seed still means what it meant before.
    let of_debits = [OfDebits::Nothing, OfDebits::UnderWay, OfDebits::Taken][(seed / 2 % 3) as usize];
    let mut all = vec![Step::DebitsSay(of_debits)];
    all.extend((0..many).map(|_| {
        let n = dice.below(PAYERS as u64) as usize;
        match dice.below(41) {
            0..=4 => Step::Days(1 + dice.below(9) as u32),
            5 => Step::Days(28),
            6 => Step::NightsWithoutNotices(1 + dice.below(4) as u32),
            7 | 8 => Step::Bill((dice.below(3) == 0).then(|| 1 + dice.below(200))),
            9 | 10 => Step::CardRefuses(n),
            11 | 12 => Step::AnswersGetLost(n),
            13 => Step::RequestGetsLost(n),
            14 => Step::KeysRefusedForANight,
            15 | 16 => Step::DebitArrives(DEBITS),
            17 => Step::StaffCharge(n),
            18 => Step::StaffChargeTwice(n),
            19 => Step::Cash(n),
            20 => Step::Reader(n),
            21 => Step::ReaderUnheard(n),
            22 | 23 => Step::Refund(n, dice.below(2) == 0),
            24 => Step::CreditNote(n),
            25 => Step::PaysByInvoice(n),
            26 => Step::RemovesCard(n),
            27 => Step::UsesSpare,
            28 => Step::Dispute(n),
            29 => Step::DisputeWon(n),
            30 => Step::DisputeLost(n),
            31 => Step::DisputedAgain(n),
            32 => Step::CaptureFails(n),
            33 => Step::RefundComesBack,
            34 => Step::Payout,
            35 => Step::KeysRefusedAfterNext,
            36 => Step::StopsBeforeSaving,
            37..=39 => Step::ForgetsAndIsRefused(1 + dice.below(200), 2 + dice.below(12) as u32),
            _ => match dice.below(3) {
                0 => Step::NoticesTwice,
                1 => Step::NoticesBackwards,
                _ => Step::PowerCut,
            },
        }
    }));
    all
}

/// What the story itself remembers while the steps go by.
struct Memory {
    reader: String,
    /// Bills of which staff said that they are not owed any more.
    forgiven: HashSet<String>,
    by_invoice: HashSet<usize>,
    removed: HashSet<usize>,
    /// Refunds that came back, and payments whose dispute was lost or came twice.
    done: HashSet<String>,
}

fn untouched(book: &Book, c: &Charge) -> bool {
    !book.refunds.iter().any(|r| r.payment == c.psp && r.state != Back::Refused) && !book.disputes.iter().any(|d| d.payment == c.psp)
}

/// Fails when the provider took more than the one charge nobody knows the end of. The bank can write that one down a moment
/// after Harbor asked for it, so it is told by its reference. No other charge has this reference, whoever it was taken from.
fn charged_beside(book: &Book, payment: &str, name: &str, shopper: &str, since: DateTime<Utc>) -> Result<()> {
    let own: Vec<_> = book.charges.iter().filter(|c| c.reference == payment).collect();
    ensure!(own.len() < 2, "the charge {payment} of {name} was made {} times: {own:?}", own.len());
    ensure!(own.iter().all(|c| c.shopper == shopper), "the charge {payment} of {name} was taken from somebody else: {own:?}");
    let more: Vec<_> = book.charges.iter().filter(|c| c.reference != payment && c.shopper == shopper && c.token != READER && c.at > since).collect();
    ensure!(more.is_empty(), "{name} was charged while nobody knew how the charge {payment} ended: {more:?}");
    Ok(())
}

impl World {
    /// Lives through some steps and holds the books against each other at the end.
    pub async fn live(steps: &[Step]) -> Result<()> {
        Self::lived(steps).await?.proven().await
    }

    /// The same up to the day on which nothing waits any more.
    pub async fn lived(steps: &[Step]) -> Result<Self> {
        let mut w = Self::open(vec![Member::card(), Member::with_a_spare_card(), Member::debit(), Member::card()]).await?;
        w.company_pays(3, PRICE - 2_900, "visa").await?;
        // Many worlds are lived through to make one shorter, and a broken rule says by itself what was paid.
        w.told_all.store(true, std::sync::atomic::Ordering::Relaxed);
        (w.looked_after, w.grumbles) = (true, &[REFUSED, NO_WORD]);
        let mut m =
            Memory { reader: w.add_reader(DESK).await?, forgiven: HashSet::new(), by_invoice: HashSet::new(), removed: HashSet::new(), done: HashSet::new() };
        for (at, step) in steps.iter().enumerate() {
            w.step(&mut m, *step).await.with_context(|| format!("step {at}, {step:?}"))?;
        }
        if w.may_bill().await? {
            w.bill().await?;
        }
        // Whoever still holds a reader puts the card away, and nobody presses anything any more.
        w.bank(Event::NobodyAtReader { device: DESK.into() }).await?;
        w.live_on(3, true).await?;
        w.rested = true;
        // The request for a charge can get lost in the last of these nights. It is on a list then, and the
        // next night asks for it again. That is work that was begun, and not something a new start moves.
        for _ in 0..2 {
            if w.charges_without_an_answer().await?.is_empty() {
                break;
            }
            w.goes_on().await?;
            w.holds().await?;
            w.live_on(1, true).await?;
        }
        w.goes_on().await?;
        w.a_person_ends_the_others().await?;
        w.goes_on().await?;
        Ok(w)
    }

    /// Whether this month still has to be billed and a run can begin. First somebody looks after a run that waits for the provider.
    async fn may_bill(&mut self) -> Result<bool> {
        Ok((!self.looked_after || self.somebody_says_it_works().await?) && self.month_is_open()?)
    }

    /// The provider refuses a club for less than a day here. After that nothing may stand still any more.
    async fn goes_on(&mut self) -> Result<()> {
        for _ in 0..3 {
            if self.somebody_says_it_works().await? {
                if !self.month_is_open()? {
                    return Ok(());
                }
                self.bill().await?;
            } else {
                self.live_on(1, true).await?;
            }
        }
        bail!("somebody said on three days that the provider accepts the club, and Harbor still charges nobody")
    }

    /// Charges of stored cards and accounts that Harbor asked for and has heard nothing about, with their
    /// payer. What a reader does not say is a matter of its own.
    async fn charges_without_an_answer(&self) -> Result<Vec<(String, String, DateTime<Utc>)>> {
        Ok(sqlx::query_as(
            "SELECT id::text, account_id::text, created_at FROM billing.payment WHERE state IN ('sent', 'unknown') AND method_id IS NOT NULL ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// A charge that has no end two nights after the provider answers again has none that Harbor can find out.
    /// So each of them is on the list for a person, with words that say what to do. Nothing else is taken from
    /// the payer until that person looked at the provider and said that it is not there.
    pub async fn a_person_ends_the_others(&mut self) -> Result<()> {
        let open = self.charges_without_an_answer().await?;
        if open.is_empty() {
            return Ok(());
        }
        self.wait_for_a_person(&open).await?;
        self.live_on(ALL_STEPS, true).await?;
        self.wait_for_a_person(&open).await?;
        // A debit that is still under way sends no word, so whoever looks finds it there. Once it has arrived, Harbor
        // has to know by itself.
        let there: Vec<Charge> = self.book().await?.charges.into_iter().filter(|c| c.state == State::Pending).collect();
        let (under_way, gone): (Vec<_>, Vec<_>) = open.iter().map(|(payment, ..)| payment).partition(|p| there.iter().any(|c| c.reference == **p));
        for payment in under_way {
            let c = there.iter().find(|c| c.reference == *payment).context("the debit is not there any more")?;
            self.bank(Event::Settle { payment: c.psp.clone() }).await?;
            self.deliver().await?;
            let now = self.get(&format!("/v1/payments/{payment}")).await?;
            ensure!(now["state"] == "paid", "a debit arrived after nobody knew of it, and Harbor says {}: {c:?}", now["state"]);
        }
        let who = self.sign_in().await?;
        for payment in gone {
            let looked = json!({ "looked_there": true, "reason": "It is not in the provider's records" });
            let said = self.press(&who, &Press::new(format!("/v1/payments/{payment}/let-go"), looked)).await?.done()?;
            ensure!(said["state"] == "missed", "a person let go of a charge, and it is {}", said["state"]);
        }
        self.live_on(1, true).await
    }

    async fn wait_for_a_person(&self, open: &[(String, String, DateTime<Utc>)]) -> Result<()> {
        let page = self.get(&format!("/v1/payments?club_id={}&state=look&limit=200", self.club)).await?;
        let book = self.book().await?;
        for (payment, account, since) in open {
            let listed = list(&page["payments"]).iter().find(|p| p["id"] == *payment);
            let Some(listed) = listed else {
                let (row, at): (Value, DateTime<Utc>) =
                    sqlx::query_as("SELECT to_jsonb(p), now() FROM billing.payment p WHERE id = $1::uuid").bind(payment).fetch_one(&self.pool).await?;
                bail!("Harbor cannot find out how the charge {payment} ended, and no list tells a person to look. It is {at} for the database: {row}");
            };
            ensure!(
                matches!(string(listed, "/state").as_str(), "sent" | "unknown"),
                "nobody said how the charge {payment} ended, and it is {}",
                listed["state"]
            );
            // Where to look, for which reference, and what to do when it is not there.
            let said = says(listed);
            let place = if string(listed, "/provider") == "stripe" { "the account of the key proof" } else { MERCHANT };
            ensure!([place, payment.as_str(), "let go of it"].iter().all(|w| said.contains(w)), "nothing says what to do about it: {listed}");
            let payer = self.told.iter().find(|t| t.account == *account).context("nobody knows the payer of a charge")?;
            let there: Vec<_> = book.charges.iter().filter(|c| c.reference == *payment && c.state != State::Pending).collect();
            ensure!(there.is_empty(), "the provider has the charge {payment} of {}, sent word of it, and Harbor does not know: {there:?}", payer.name);
            charged_beside(&book, payment, &payer.name, &payer.shopper, *since)?;
        }
        Ok(())
    }

    fn month_is_open(&self) -> Result<bool> {
        let today = self.today()?;
        Ok(self.billed.is_none_or(|through| through < today))
    }

    pub async fn owes(&self, n: usize) -> Result<i64> {
        Ok(number(&self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?, "/owes_minor"))
    }

    fn barred(&self, n: usize) -> bool {
        self.bars.iter().any(|b| b.shopper == self.shopper(n) && b.until.is_none())
    }

    /// The latest charge of a member that arrived and of which no money went back.
    async fn plain_charge(&self, n: usize) -> Result<Option<Charge>> {
        let book = self.book().await?;
        Ok(book.charges.iter().rev().find(|c| c.shopper == self.shopper(n) && c.state == State::Taken && untouched(&book, c)).cloned())
    }

    /// A charge of a member whose dispute has come to nothing yet.
    async fn disputed(&self, m: &Memory, n: usize, withdrawn: bool) -> Result<Option<String>> {
        let book = self.book().await?;
        let theirs = |psp: &str| book.charges.iter().any(|c| c.psp == psp && c.shopper == self.shopper(n));
        Ok(book.disputes.iter().find(|d| d.withdrawn == withdrawn && theirs(&d.payment) && !m.done.contains(&d.payment)).map(|d| d.payment.clone()))
    }

    /// A payment that covers one whole month, and the bill of it.
    async fn paid_month(&self, n: usize) -> Result<Option<(String, String)>> {
        let month = self.told[n].monthly;
        for p in self.payments(n).await?.iter().rev().filter(|p| p["state"] == "paid" && p["amount_minor"] == month && p["cause"] != "history") {
            let id = string(p, "/id");
            let paid: Value = self.get(&format!("/v1/payments/{id}")).await?["paid"].clone();
            if let [one] = list(&paid)
                && one["amount_minor"] == month
            {
                return Ok(Some((id, string(one, "/invoice_id"))));
            }
        }
        Ok(None)
    }

    fn not_owed(&mut self, m: &mut Memory, n: usize, bill: String) {
        if m.forgiven.insert(bill) {
            self.told[n].forgiven += self.told[n].monthly;
        }
    }

    /// From one day to the next, and no month goes by without its bills.
    pub async fn live_on(&mut self, days: u32, notices: bool) -> Result<()> {
        for _ in 0..days {
            if self.may_bill().await? {
                self.bill().await?;
            }
            if notices {
                self.days(1).await?;
            } else {
                self.nights_without_word(1).await?;
            }
        }
        Ok(())
    }

    async fn step(&mut self, m: &mut Memory, step: Step) -> Result<()> {
        match step {
            Step::DebitsSay(what) => self.bank(Event::DebitsSay(what)).await?,
            Step::Days(days) => self.live_on(days, true).await?,
            Step::NightsWithoutNotices(nights) => self.live_on(nights, false).await?,
            Step::Bill(_) if !self.may_bill().await? => {}
            Step::Bill(None) => drop(self.bill().await?),
            // The functions are not behind the relay, so the one that bills is stopped after some time.
            Step::Bill(Some(at)) if self.rented.is_some() => {
                if let Some(cloud) = self.cloud() {
                    cloud.stop(if at % 2 == 0 { "worker" } else { "payments" }, Duration::from_millis(at * 5));
                }
                self.bill().await?;
            }
            Step::Bill(Some(at)) => {
                let cut = if at % 2 == 0 { Cut::Before(at) } else { Cut::After(at) };
                self.bill_through_a_power_cut(cut).await?;
            }
            Step::CardRefuses(n) => self.next(n, vec![Next::Refuse("12".into())]).await?,
            Step::AnswersGetLost(n) => self.next(n, vec![Next::LoseAnswer; 3]).await?,
            Step::RequestGetsLost(n) => self.next(n, vec![Next::LoseRequest; 3]).await?,
            Step::KeysRefusedForANight => {
                self.bank(Event::KeysRefused(true)).await?;
                self.live_on(1, true).await?;
                self.bank(Event::KeysRefused(false)).await?;
            }
            Step::KeysRefusedAfterNext => self.bank(Event::KeysRefusedAfterNext { hours: MOST_OF_A_DAY }).await?,
            Step::StopsBeforeSaving => {
                if let Some(cloud) = self.cloud() {
                    cloud.stop_before_saving(1, false);
                }
            }
            Step::ForgetsAndIsRefused(at, nights) => {
                while !self.may_bill().await? {
                    self.live_on(1, true).await?;
                }
                self.bank(Event::KeysRefusedAfterNext { hours: MOST_OF_A_DAY }).await?;
                if let Some(cloud) = self.cloud() {
                    cloud.stop_before_saving(1 + at as usize % 3, false);
                    let run = self.preview().await?;
                    self.act(&run, json!({ "action": "start" })).await?;
                    // The end of a run brings the notices with it, and this is about nights without them.
                    self.until_quiet(Duration::from_secs(1)).await?;
                } else {
                    self.bill_through_a_power_cut(Cut::After(at)).await?;
                }
                self.live_on(nights, false).await?;
            }
            Step::DebitArrives(n) => {
                let book = self.book().await?;
                if let Some(c) = book.charges.iter().find(|c| c.shopper == self.shopper(n) && c.state == State::Pending) {
                    self.bank(Event::Settle { payment: c.psp.clone() }).await?;
                }
            }
            Step::StaffCharge(n) | Step::StaffChargeTwice(n) => {
                let owes = self.owes(n).await?;
                if owes > 0 && !self.barred(n) {
                    if matches!(step, Step::StaffCharge(_)) {
                        self.charge(n, owes, None).await?.went()?;
                    } else {
                        self.charge_twice_without_a_key(n, owes).await?;
                    }
                }
            }
            Step::Cash(n) => {
                let owes = self.owes(n).await?;
                if owes > 0 {
                    self.cash(n, owes).await?;
                }
            }
            Step::Reader(n) | Step::ReaderUnheard(n) => {
                let owes = self.owes(n).await?;
                if owes > 0 {
                    let shopper = self.shopper(n);
                    let what = if matches!(step, Step::Reader(_)) { AtReader::Pays { shopper } } else { AtReader::PaysUnheard { shopper } };
                    self.at_reader(DESK, vec![what]).await?;
                    if !self.pay_at_reader(&m.reader, n, owes).await?.went()? {
                        // Harbor did not ask, so nobody holds a card to it.
                        self.bank(Event::NobodyAtReader { device: DESK.into() }).await?;
                    }
                }
            }
            Step::Refund(n, still_owed) => {
                if let Some((payment, bill)) = self.paid_month(n).await? {
                    let body = json!({ "reason": "Asked at the desk", "owes_less": !still_owed });
                    if self.post_as(FINANCE, &format!("/v1/payments/{payment}/refunds"), body).await?.went()? && !still_owed {
                        self.not_owed(m, n, bill);
                    }
                }
            }
            Step::CreditNote(n) => {
                if let Some((_, bill)) = self.paid_month(n).await?
                    && self.post_as(FINANCE, &format!("/v1/invoices/{bill}/credit"), json!({ "reason": "Agreed with the manager" })).await?.went()?
                {
                    self.not_owed(m, n, bill);
                }
            }
            Step::PaysByInvoice(n) => {
                if m.by_invoice.insert(n) {
                    self.pays_by_invoice(n).await?;
                    if n == 1 {
                        self.bar_token(n, crate::world::spare(n), "they pay by invoice from now on")?;
                    }
                }
            }
            Step::RemovesCard(n) => {
                if m.removed.insert(n) && self.change_method(n, &format!("100{n}"), "remove").await? {
                    self.bar(n, "the card was removed")?;
                }
            }
            Step::UsesSpare => drop(self.use_spare_card(1).await?),
            Step::Dispute(n) => {
                if let Some(c) = self.plain_charge(n).await? {
                    let reason = if n == DEBITS { "R10 Customer advises not authorized" } else { "10.4 Other fraud" };
                    self.bank(Event::Chargeback { payment: c.psp, reason: reason.into() }).await?;
                    self.deliver().await?;
                    if c.token != READER {
                        self.bar_token(n, c.token, DISPUTED)?;
                    }
                }
            }
            Step::DisputeWon(n) => {
                if n != DEBITS
                    && let Some(payment) = self.disputed(m, n, true).await?
                {
                    self.bank(Event::DisputeWon { payment }).await?;
                    let (now, shopper) = (self.clock.now()?, self.shopper(n));
                    for b in self.bars.iter_mut().filter(|b| b.shopper == shopper && b.why == DISPUTED && b.until.is_none()) {
                        b.until = Some(now);
                    }
                }
            }
            Step::DisputeLost(n) => {
                if let Some(payment) = self.disputed(m, n, true).await? {
                    self.bank(Event::DisputeLost { payment: payment.clone() }).await?;
                    m.done.insert(payment);
                }
            }
            Step::DisputedAgain(n) => {
                if let Some(payment) = self.disputed(m, n, false).await? {
                    self.bank(Event::SecondChargeback { payment: payment.clone() }).await?;
                    self.deliver().await?;
                    let token = self.book().await?.charges.iter().find(|c| c.psp == payment).map_or_else(|| token(n), |c| c.token.clone());
                    if token != READER {
                        self.bar_token(n, token, DISPUTED)?;
                    }
                    m.done.insert(payment);
                }
            }
            Step::CaptureFails(n) => {
                if let Some(c) = self.plain_charge(n).await?
                    && !self.book().await?.moves.iter().any(|v| v.psp == c.psp && v.batch.is_some())
                {
                    self.bank(Event::CaptureFailed { payment: c.psp }).await?;
                }
            }
            Step::RefundComesBack => {
                let book = self.book().await?;
                if let Some(r) = book.refunds.iter().find(|r| r.state == Back::Given && !m.done.contains(&r.psp)) {
                    self.bank(Event::RefundReturned { refund: r.psp.clone() }).await?;
                    m.done.insert(r.psp.clone());
                }
            }
            Step::Payout => {
                if self.book().await?.moves.iter().any(|v| v.batch.is_none()) {
                    self.payout().await?;
                }
            }
            Step::NoticesTwice => self.notices_come(2),
            Step::NoticesBackwards => drop(self.deliver_backwards().await?),
            Step::PowerCut => {
                self.power_cut().await?;
                self.start().await?;
            }
        }
        Ok(())
    }
}

const DISPUTED: &str = "a charge on it was disputed";

/// The rules a world broke, as in "rule 1", or what else went wrong.
fn broke(e: &anyhow::Error) -> Vec<String> {
    let said = format!("{e:#}");
    let rules: Vec<String> = said.lines().filter(|l| l.starts_with("rule ")).filter_map(|l| l.split(':').next()).map(Into::into).collect();
    if rules.is_empty() { vec!["the story could not go on".into()] } else { rules }
}

/// Leaves out steps as long as the same rule still breaks, and no longer than this.
pub async fn shorten(steps: Vec<Step>, first: anyhow::Error, within: Duration) -> (Vec<Step>, anyhow::Error) {
    let (begun, rule) = (Instant::now(), broke(&first).remove(0));
    let (mut best, mut why) = (steps, first);
    let mut size = best.len().div_ceil(2);
    loop {
        let (mut at, mut shorter) = (0, false);
        while at < best.len() {
            if begun.elapsed() > within {
                return (best, why);
            }
            let less: Vec<Step> = best.iter().enumerate().filter(|(i, _)| *i < at || *i >= at + size).map(|(_, s)| *s).collect();
            match World::live(&less).await {
                Err(e) if broke(&e).contains(&rule) => (best, why, shorter) = (less, e, true),
                _ => at += size,
            }
        }
        if size == 1 && !shorter {
            return (best, why);
        }
        size = size.div_ceil(2).max(1);
    }
}

/// Lives through the worlds of some seeds and says of each that breaks a rule what is left of it.
pub async fn worlds(seeds: impl IntoIterator<Item = u64>, shorten_for: Duration) -> Result<()> {
    let (mut lived, mut wrong) = (0, Vec::new());
    for seed in seeds {
        lived += 1;
        let all = steps(seed);
        if let Err(e) = World::live(&all).await {
            let (left, why) = shorten(all, e, shorten_for).await;
            eprintln!("PROOF_SEED={seed}: {left:?}\n{why:#}");
            wrong.push(seed);
        }
    }
    ensure!(wrong.is_empty(), "{} of {lived} worlds broke a rule, from the seeds {wrong:?}", wrong.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_gives_the_same_world_every_time() {
        assert_eq!(steps(7), steps(7));
        assert_ne!(steps(7), steps(8));
        assert!((0..100).all(|s| (9..19).contains(&steps(s).len())));
    }

    #[test]
    fn every_kind_of_step_happens() {
        let kinds: HashSet<String> = (0..300).flat_map(steps).map(|s| format!("{s:?}").chars().take_while(|c| c.is_alphabetic()).collect()).collect();
        assert_eq!(kinds.len(), 32, "{kinds:?}");
    }

    #[test]
    fn a_charge_without_an_end_is_not_taken_for_a_second_one() {
        let since = DateTime::UNIX_EPOCH;
        let charge = |psp: &str, reference: &str, shopper: &str, token: &str| Charge {
            psp: psp.into(),
            merchant: MERCHANT.into(),
            reference: reference.into(),
            shopper: shopper.into(),
            token: token.into(),
            amount: 12_900,
            currency: "USD".into(),
            method: "sepadirectdebit".into(),
            state: State::Pending,
            asked_by: "harbor-key".into(),
            at: since + chrono::TimeDelta::milliseconds(1),
        };
        let beside = |charges: Vec<Charge>| charged_beside(&Book { charges, ..Book::default() }, "ours", "Ada2", "SHOP2", since);
        let own = charge("1", "ours", "SHOP2", "TOK2");
        assert!(beside(vec![]).is_ok());
        assert!(beside(vec![own.clone()]).is_ok());
        assert!(beside(vec![own.clone(), charge("2", "another", "SHOP1", "TOK1")]).is_ok());
        assert!(beside(vec![own.clone(), charge("2", "another", "SHOP2", "TOK2")]).is_err());
        assert!(beside(vec![own.clone(), charge("2", "ours", "SHOP2", "TOK2")]).is_err());
        assert!(beside(vec![own.clone(), charge("2", "ours", "SHOP2", "SPARE2")]).is_err());
        assert!(beside(vec![own.clone(), charge("2", "ours", "SHOP1", "TOK1")]).is_err());
        assert!(beside(vec![own, Charge { at: since - chrono::TimeDelta::days(1), ..charge("2", "ours", "SHOP2", "TOK2") }]).is_err());
        assert!(beside(vec![charge("1", "ours", "SHOP1", "TOK1")]).is_err());
    }

    #[test]
    fn a_broken_rule_is_told_from_a_story_that_stopped() {
        assert_eq!(broke(&anyhow::anyhow!("\nrule 1: a\nrule 4: b")), ["rule 1", "rule 4"]);
        assert_eq!(broke(&anyhow::anyhow!("no database")), ["the story could not go on"]);
    }
}
