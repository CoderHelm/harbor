//! Every kind of message Harbor knows: what sets it off, which words its text may use, and what it must say.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use harbor_core::paying::{Cause, cause};
use serde::Deserialize;
use serde_json::Value;

use super::text::{Block, MessageText, Row};

/// What a message is about. It decides which words there are to fill in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum About {
    /// Text that stands under or around other messages.
    Frame,
    Person,
    Membership,
    Price,
    Booking,
    Course,
    Sale,
    Paper,
    Guest,
    Method,
    Payment,
    Code,
    Staff,
    Day,
    /// Classes that go from one coach to another.
    Cover,
    /// Several classes of one person that changed at once.
    Classes,
    Rental,
}

pub struct Kind {
    pub key: &'static str,
    pub group: &'static str,
    pub name: &'static str,
    /// In words for staff: when it goes.
    pub when: &'static str,
    /// What sets it off. Empty when a person or another message does.
    pub event: &'static str,
    /// Which of those events it is for.
    pub only: fn(&Value) -> bool,
    pub about: About,
    /// Words, and links written as `link:pay`, without which it says nothing useful.
    pub needs: &'static [&'static str],
    /// Somebody waits for it, so it goes at night too and counts for no limit.
    pub urgent: bool,
    /// How far ahead a reminder goes: hours for a class, days for the rest.
    pub ahead: Option<i32>,
    pub from_start: bool,
    /// Only to those who said yes to news.
    pub news: bool,
    /// Whether Harbor sends it at all. One that nothing sends has a text and is shown nowhere.
    pub sent: bool,
}

const fn kind(key: &'static str, group: &'static str, name: &'static str, when: &'static str, event: &'static str, about: About) -> Kind {
    Kind { key, group, name, when, event, only: |_| true, about, needs: &[], urgent: false, ahead: None, from_start: true, news: false, sent: true }
}
impl Kind {
    const fn needs(mut self, words: &'static [&'static str]) -> Self {
        self.needs = words;
        self
    }
    const fn only(mut self, f: fn(&Value) -> bool) -> Self {
        self.only = f;
        self
    }
    const fn urgent(mut self) -> Self {
        self.urgent = true;
        self
    }
    const fn ahead(mut self, n: i32) -> Self {
        self.ahead = Some(n);
        self
    }
    const fn news(mut self) -> Self {
        self.news = true;
        self
    }
    const fn off(mut self) -> Self {
        self.from_start = false;
        self
    }
    const fn none_yet(mut self) -> Self {
        self.sent = false;
        self
    }
    pub fn for_staff(&self) -> bool {
        self.group == STAFF
    }
}

/// Why a payment did not go through, by what the event says.
pub fn why(data: &Value) -> Cause {
    data["cause"].as_str().and_then(Cause::named).unwrap_or_else(|| cause("card", data["code"].as_str().unwrap_or_default()))
}
/// The three ways a member can do something about it, and the rest.
fn because(data: &Value, which: &str) -> bool {
    let is = match why(data) {
        Cause::NoMoney => "short",
        Cause::Expired | Cause::WrongDetails | Cause::Closed => "finished",
        Cause::NeedsPayer => "needs_you",
        _ => "other",
    };
    is == which
}
/// What the payer is told about it. Whether it is tried again is said by the day, and only when there is one.
pub fn happened(cause: Cause, bank: bool) -> String {
    match cause {
        Cause::NeedsPayer => "Your bank needs you to confirm this payment yourself.".into(),
        _ => cause.told(bank).replace(" We will try again in a few days.", "").replace(" We will try again.", ""),
    }
}
/// The day a payment fails has a message of its own, which says why. A debt that no payment opened has none.
fn not_told_yet(data: &Value) -> bool {
    data["message"] != "payment_failed" || data["cause"].is_null()
}
fn is(data: &Value, name: &str, value: &str) -> bool {
    data[name] == value
}
fn only_coach(data: &Value) -> bool {
    data["changed"].as_array().is_some_and(|c| c.iter().all(|w| w == "instructor"))
}

const ACCOUNT: &str = "Account";
const MEMBERSHIP: &str = "Membership";
const PAYMENTS: &str = "Payments";
const BOOKINGS: &str = "Classes and bookings";
const COURSES: &str = "Courses and camps";
const RENTALS: &str = "Rentals";
const PAPERS: &str = "Papers";
const GUESTS: &str = "Guests";
const STAFF: &str = "For staff";
const AROUND: &str = "Around every message";

pub static KINDS: &[Kind] = &[
    kind("welcome", ACCOUNT, "Welcome", "When a person is added", "person.created", About::Person),
    kind("birthday", ACCOUNT, "Birthday", "In the morning, to adult members who agreed to get news", "person.birthday", About::Person).news().off(),
    kind("sign_in_code", ACCOUNT, "Code to sign in", "When someone asks for a code", "sign_in.code_asked", About::Code).needs(&["code"]).urgent().none_yet(),
    kind("password_changed", ACCOUNT, "Password changed", "After the change", "sign_in.password_changed", About::Person).urgent().none_yet(),
    kind("new_device", ACCOUNT, "New device", "When someone signs in on a device for the first time", "sign_in.new_device", About::Person).urgent().none_yet(),
    kind("membership_started", MEMBERSHIP, "Membership started", "When someone joins", "membership.joined", About::Membership).needs(&["plan"]),
    kind("membership_changed", MEMBERSHIP, "Membership changed", "When a change of plan or club takes effect", "membership.change_applied", About::Membership)
        .needs(&["plan"])
        .only(|d| ["change_plan", "transfer_club", "add_addon", "end_addon"].iter().any(|k| is(d, "kind", k))),
    kind("membership_frozen", MEMBERSHIP, "Freeze starts", "On the first day", "membership.state_changed", About::Membership)
        .needs(&["plan", "frozen_until"])
        .only(|d| is(d, "to", "frozen")),
    kind("freeze_ends_soon", MEMBERSHIP, "Freeze ends soon", "A few days before the last day", "membership.freeze_ends_soon", About::Membership)
        .needs(&["frozen_until"])
        .ahead(5),
    kind("renews_soon", MEMBERSHIP, "Commitment ends soon", "A few days before the commitment ends", "membership.commitment_ends_soon", About::Membership)
        .needs(&["commitment_ends_on"])
        .ahead(30),
    kind("price_will_change", MEMBERSHIP, "Price will change", "As far ahead as the club's notice period", "membership.price_changes_soon", About::Price)
        .needs(&["old_price", "new_price", "changes_on"]),
    kind("membership_cancelled", MEMBERSHIP, "Membership cancelled", "When a cancellation is made", "membership.change_made", About::Membership)
        .needs(&["plan", "ends_on"])
        .only(|d| ["cancel", "buy_out", "cool_off"].iter().any(|k| is(d, "kind", k))),
    kind("membership_ended", MEMBERSHIP, "Membership ended", "After the last day", "membership.state_changed", About::Membership)
        .needs(&["plan"])
        .only(|d| is(d, "to", "ended")),
    kind("trial_ends_soon", MEMBERSHIP, "Trial ends soon", "A few days before", "membership.trial_ends_soon", About::Price)
        .needs(&["new_price", "changes_on"])
        .ahead(3)
        .none_yet(),
    kind("receipt", PAYMENTS, "Receipt", "When a payment arrives", "payment.paid", About::Payment).needs(&["amount"]),
    kind("desk_receipt", PAYMENTS, "Receipt from the desk", "After a sale at the front desk", "sale.made", About::Sale)
        .needs(&["amount"])
        .only(|d| !d["person_id"].is_null()),
    kind("desk_payment", PAYMENTS, "Payment taken at the desk", "When a balance is paid at the front desk", "payment.taken", About::Sale).needs(&["amount"]),
    kind("desk_return", PAYMENTS, "Refund at the desk", "When something is returned", "sale.returned", About::Sale)
        .needs(&["amount"])
        .only(|d| !d["person_id"].is_null()),
    kind("payment_coming", PAYMENTS, "Upcoming payment", "A few days before, once the billing run is approved", "payment.coming", About::Payment)
        .needs(&["amount", "pays_on", "method"])
        .ahead(5),
    kind(
        "payment_differs",
        PAYMENTS,
        "Payment amount changes",
        "A few days before a payment that differs from the last one",
        "payment.differs",
        About::Payment,
    )
    .needs(&["amount", "usual_amount", "pays_on"])
    .ahead(10),
    kind("payment_short", PAYMENTS, "Not enough money", "When the bank says so", "payment.declined", About::Payment)
        .needs(&["amount"])
        .only(|d| because(d, "short")),
    kind("payment_method_finished", PAYMENTS, "Card or account no longer works", "When the bank says so", "payment.declined", About::Payment)
        .needs(&["amount", "link:card"])
        .only(|d| because(d, "finished")),
    kind("payment_needs_you", PAYMENTS, "Payment needs approval", "When their bank asks them to confirm it", "payment.declined", About::Payment)
        .needs(&["amount", "link:pay"])
        .only(|d| because(d, "needs_you")),
    kind("payment_taken_back", PAYMENTS, "Payment returned by the bank", "When a payment that went through is returned", "dispute.lost", About::Payment)
        .needs(&["amount"]),
    kind("payment_failed", PAYMENTS, "Payment failed", "For any other reason", "payment.declined", About::Payment)
        .needs(&["amount"])
        .only(|d| because(d, "other")),
    kind("bank_on_its_way", PAYMENTS, "Bank payment processing", "When a bank payment is started", "payment.pending", About::Payment).needs(&["amount"]),
    kind("method_ends_soon", PAYMENTS, "Card expires soon", "A few days before", "payment_method.ends_soon", About::Method).needs(&["runs_out"]).ahead(21),
    kind("still_owed", PAYMENTS, "Unpaid balance", "On the days the club set for unpaid balances", "debt.message_due", About::Payment)
        .needs(&["owes"])
        .only(not_told_yet),
    kind("installments", PAYMENTS, "Payment plan", "When it is agreed", "invoice.installments_agreed", About::Payment).needs(&["parts", "amount"]),
    kind("refund_started", PAYMENTS, "Refund on its way", "When it is sent", "payment.refund_sent", About::Payment).needs(&["amount"]).none_yet(),
    kind("refund_done", PAYMENTS, "Refund complete", "When the bank confirms it", "payment.refunded", About::Payment).needs(&["amount"]),
    kind("pay_link", PAYMENTS, "Link to pay", "When staff send one", "pay_link.sent", About::Payment).needs(&["amount", "link:pay"]).urgent().none_yet(),
    kind("card_link", PAYMENTS, "Link to add a payment method", "When staff send one", "method_link.sent", About::Payment)
        .needs(&["link:card"])
        .urgent()
        .none_yet(),
    kind("booking_made", BOOKINGS, "Booking confirmed", "When a class is booked", "booking.made", About::Booking).needs(&["class", "starts"]),
    kind("booking_waiting", BOOKINGS, "On the waitlist", "When a class is full", "booking.waiting", About::Booking).needs(&["class", "starts"]),
    kind("booking_place", BOOKINGS, "Off the waitlist", "When a spot opens up", "booking.promoted", About::Booking)
        .needs(&["class", "starts", "cancel_by"])
        .urgent(),
    kind("booking_cancelled", BOOKINGS, "Booking cancelled", "When a member cancels", "booking.cancelled", About::Booking)
        .needs(&["class", "starts"])
        .only(|d| d["by_club"] != true),
    kind("class_cancelled", BOOKINGS, "Class cancelled", "When the club cancels it", "booking.cancelled", About::Booking)
        .needs(&["class", "starts"])
        .only(|d| d["by_club"] == true)
        .urgent(),
    kind("booking_changed", BOOKINGS, "Class changed", "When its time or room changes", "booking.session_changed", About::Booking)
        .needs(&["class", "starts"])
        .only(|d| d["waiting"] != true && !only_coach(d))
        .urgent(),
    kind(
        "waiting_changed",
        BOOKINGS,
        "Class changed, waitlist",
        "When a class they are on the waitlist for changes",
        "booking.session_changed",
        About::Booking,
    )
    .needs(&["class", "starts"])
    .only(|d| d["waiting"] == true)
    .urgent(),
    kind("coach_changed", BOOKINGS, "New coach", "When only the coach changes", "booking.session_changed", About::Booking)
        .needs(&["class", "coach"])
        .only(|d| d["waiting"] != true && only_coach(d) && d["has_coach"] != false),
    kind("coach_off", BOOKINGS, "No coach", "When the coach is taken off and no other is chosen yet", "booking.session_changed", About::Booking)
        .needs(&["class", "starts"])
        .only(|d| d["waiting"] != true && only_coach(d) && d["has_coach"] == false),
    kind(
        "classes_changed",
        BOOKINGS,
        "Several classes changed",
        "When several of their classes change or are cancelled at once",
        super::together::ENDED,
        About::Classes,
    )
    .needs(&["what", "classes"])
    .urgent(),
    kind("booking_reminder", BOOKINGS, "Reminder", "A few hours before", "booking.starts_soon", About::Booking).needs(&["class", "starts"]).ahead(24),
    kind("course_joined", COURSES, "Course enrollment", "When someone is enrolled", "enrolment.made", About::Course).needs(&["course", "starts_on"]),
    kind("course_waiting", COURSES, "Course waitlist", "When it is full", "enrolment.waiting", About::Course).needs(&["course"]),
    kind("course_place", COURSES, "Off the waitlist", "When a spot opens up", "enrolment.promoted", About::Course).needs(&["course", "starts_on"]),
    kind("course_starts_soon", COURSES, "Starts soon, and what to bring", "A few days before the first day", "enrolment.starts_soon", About::Course)
        .needs(&["course", "starts_on"])
        .ahead(4),
    kind("course_cancelled", COURSES, "Enrollment cancelled", "When it is cancelled", "enrolment.cancelled", About::Course).needs(&["course"]),
    // One that becomes a rental with dates hears of that instead.
    kind("rental_approved", RENTALS, "Request approved", "When a request for a space is approved", "rental.approved", About::Rental)
        .needs(&["title", "dates"])
        .only(|d| d["agreement_id"].is_null()),
    kind("rental_declined", RENTALS, "Request declined", "When a request for a space is declined", "rental.declined", About::Rental)
        .needs(&["title", "dates", "reason"]),
    kind("rental_held", RENTALS, "Dates held", "When dates are held for a renter, or held longer", "rental.held", About::Rental).needs(&[
        "title",
        "dates",
        "held_until",
    ]),
    kind("rental_confirmed", RENTALS, "Rental confirmed", "When a rental is confirmed", "rental.confirmed", About::Rental).needs(&["title", "dates"]),
    kind("rental_moved", RENTALS, "Date moved", "When one date of a rental gets another time or room", "rental.moved", About::Rental)
        .needs(&["title", "dates", "old_date"])
        .urgent(),
    kind("rental_date_cancelled", RENTALS, "Date cancelled", "When one date of a rental is cancelled", "rental.date_cancelled", About::Rental)
        .needs(&["title", "dates"])
        .urgent(),
    kind("rental_cancelled", RENTALS, "Rental cancelled", "When all dates of a rental are cancelled", "rental.cancelled", About::Rental)
        .needs(&["title", "dates"])
        .urgent(),
    kind("rental_hold_ends", RENTALS, "Hold ends soon", "A day before a hold ends, once", "rental.hold_ends_soon", About::Rental)
        .needs(&["title", "held_until"])
        .urgent(),
    kind("rental_hold_ended", RENTALS, "Hold ended", "When nobody confirmed a rental in time", "rental.hold_ended", About::Rental).needs(&["title", "dates"]),
    kind("course_balance", COURSES, "Remaining balance", "Before it is due", "enrolment.balance_due", About::Payment)
        .needs(&["amount", "pays_on"])
        .ahead(7)
        .none_yet(),
    kind("paper_to_sign", PAPERS, "Paper to sign", "When staff send a link", "", About::Paper).needs(&["link:sign"]).urgent(),
    kind("guardian_asked", PAPERS, "Paper for a guardian to sign", "When the paper is for a child", "", About::Paper)
        .needs(&["link:sign", "for_whom"])
        .urgent(),
    kind("paper_reminder", PAPERS, "Reminder to sign", "A few days later, if it is not signed", "sign_link.waiting", About::Paper)
        .needs(&["link:sign"])
        .ahead(3),
    kind("paper_runs_out", PAPERS, "Signature expires soon", "A few days before it has to be signed again", "document.runs_out_soon", About::Paper)
        .needs(&["link:sign", "papers", "runs_out"])
        .ahead(14),
    kind("paper_signed", PAPERS, "Signed copy", "When everything is signed", "sign_link.finished", About::Paper).needs(&["link:sign"]).urgent(),
    kind("sign_code", PAPERS, "Code to sign", "When the club asks for a code before signing", "", About::Code).needs(&["code"]).urgent(),
    kind("guest_pass", GUESTS, "Guest pass", "When a guest with an email is expected", "guest.added", About::Guest).needs(&["comes_on"]),
    kind("member_referred", GUESTS, "Referral joined", "When someone they referred joins", "referral.joined", About::Person).none_yet(),
    kind("staff_invited", STAFF, "Invitation", "When someone is given access", "staff.invited", About::Staff).needs(&["link:office"]).urgent(),
    kind("staff_role_changed", STAFF, "Access changed", "When a role is given or taken", "staff.changed", About::Staff)
        .only(|d| d["changed"].as_array().is_some_and(|c| c.iter().any(|w| w == "roles")))
        .urgent(),
    kind("staff_day", STAFF, "Daily to do list", "Every morning when something needs attention", "staff.day_began", About::Day).needs(&["to_do"]).off(),
    kind("cover_asked", STAFF, "Asked to cover a class", "When a coach is asked to take over a class", "cover.asked", About::Cover)
        .needs(&["classes", "link:cover"])
        .urgent(),
    kind("cover_given", STAFF, "Put on a class", "When a coach is given a class", "session.covered", About::Cover)
        .needs(&["classes"])
        .only(|d| d["took_it"] != true)
        .urgent(),
    kind("cover_lost", STAFF, "Class given to another coach", "When a class of theirs goes to another coach", "session.covered", About::Cover)
        .needs(&["classes", "coach"])
        .only(|d| d["took_it"] != true)
        .urgent(),
    kind("cover_off", STAFF, "Taken off a class", "When a coach is taken off a class and no other coach is put on it", "session.covered", About::Cover)
        .needs(&["classes"])
        .urgent(),
    kind("taught_moved", STAFF, "Class at a new time or room", "When a class they teach gets a new time or room", "session.changed", About::Cover)
        .needs(&["classes"])
        .urgent(),
    kind("taught_cancelled", STAFF, "Class they teach is cancelled", "When a class they teach is cancelled", "session.cancelled", About::Cover)
        .needs(&["classes"])
        .urgent(),
    kind(
        "cover_taken",
        STAFF,
        "Class is covered",
        "When another coach takes a class they asked about, or were asked to cover",
        "session.covered",
        About::Cover,
    )
    .needs(&["classes", "coach"])
    .urgent(),
    kind("staff_dispute", STAFF, "Payment disputed", "When a payer disputes a payment with their bank", "dispute.open", About::Payment).needs(&["amount"]),
    kind("gathered", AROUND, "Daily summary", "The morning after a day with many messages", "", About::Frame).needs(&["messages"]),
    kind("footer", AROUND, "Footer", "Always", "", About::Frame).needs(&["link:stop"]),
    kind("sms_help", AROUND, "Answer to HELP", "When someone texts HELP", "", About::Frame).needs(&["club"]).off(),
];

pub fn find(key: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.key == key)
}

/// Something to fill in, with how it looks once it is.
pub struct Word {
    pub name: &'static str,
    pub label: &'static str,
    pub example: &'static str,
}
const fn w(name: &'static str, label: &'static str, example: &'static str) -> Word {
    Word { name, label, example }
}

const EVERYWHERE: &[Word] = &[w("first_name", "First name of the reader", "Ada"), w("club", "Club", "Tidewater North"), w("today", "Today", "March 3, 2027")];
const PLAN: &[Word] = &[
    w("for_whom", "Who it is for", "Ada and Leo"),
    w("plan", "Plan", "Family"),
    w("price", "Price", "$189.00"),
    w("starts_on", "First day", "March 1, 2027"),
    w("ends_on", "Last day", "June 30, 2027"),
    w("commitment_ends_on", "Commitment ends", "February 29, 2028"),
    w("frozen_from", "Frozen from", "April 1, 2027"),
    w("frozen_until", "Frozen until", "April 30, 2027"),
];
const PRICE: &[Word] = &[w("old_price", "Price now", "$179.00"), w("new_price", "New price", "$189.00"), w("changes_on", "Day it changes", "May 1, 2027")];
const CLASS: &[Word] = &[
    w("for_whom", "Who it is for", "Leo"),
    w("class", "Class", "Junior swim"),
    w("starts", "Day and time", "Thursday, March 4 at 4:30 PM"),
    w("room", "Room", "Pool, lanes 1 to 3"),
    w("old_starts", "Day and time before a change", "Thursday, March 4 at 3:30 PM"),
    w("old_room", "Room before a change", "Pool, lane 5"),
    w("coach", "Coach", "Marta Reyes"),
    w("cancel_by", "Free cancellation until", "Wednesday, March 3 at 4:30 PM"),
    w("note", "Note on the class", "Bring goggles"),
    w("reason", "Reason it was cancelled", "The pool is being repaired"),
];
const CLASSES: &[Word] = &[
    w("for_whom", "Who it is for", "Leo"),
    w("what", "What changed, in a few words", "Junior swim is now every Thursday at 4:30 PM"),
    w("classes", "The classes as they are now", "- Junior swim, every Thursday at 4:30 PM from March 4, 6 classes, Pool, was at 3:30 PM"),
    w("reason", "Reason they were cancelled", "The pool is being repaired"),
];
const RENTAL: &[Word] = &[
    w("title", "Purpose of the rental", "Winter training"),
    w("number", "Number of the rental", "12"),
    w("renter", "Company, school or club that rents", "Saltmarsh School"),
    w("count", "How many dates", "3 dates"),
    w(
        "dates",
        "The dates",
        "- Tuesday, March 9 at 5:00 PM to 6:30 PM, Sports Hall\n- Tuesday, March 16 at 5:00 PM to 6:30 PM, Sports Hall\n- Tuesday, March 23 at 5:00 PM to 6:30 PM, Sports Hall",
    ),
    w("old_date", "The date before it moved", "Monday, March 8 at 5:00 PM to 6:30 PM, Sports Hall"),
    w("held_until", "When the hold ends", "the end of Friday, March 5"),
    w("reason", "The club's answer to a request", "The hall is closed for repairs that week."),
    w("others", "Said while other dates stay", "Your other dates stay as they are."),
    w("by_club", "Said only when the club cancels", "We had to cancel this and are sorry."),
];
const COURSE: &[Word] = &[
    w("for_whom", "Who it is for", "Leo"),
    w("course", "Course or camp", "Summer camp"),
    w("season", "Season", "Summer 2027"),
    w("part", "Weeks or choices", "Week 2, Sailing"),
    w("starts_on", "First day", "July 5, 2027"),
    w("ends_on", "Last day", "July 9, 2027"),
    w("about_course", "Its description", "Bring a hat, a towel and lunch"),
    w("reason", "Why the club cancelled it", "Too few signed up"),
];
const SALE: &[Word] = &[
    w("number", "Receipt number", "1042"),
    w("items", "What it was for", "2 x Towel, Goggles"),
    w("amount", "Amount", "$38.50"),
    w("tax", "Tax included", "$2.88"),
    w("method", "How it was paid", "Cash"),
    w("paid_on", "Day", "March 3, 2027"),
    w("reason", "Reason for the return", "Wrong size"),
];
const PAPER: &[Word] = &[
    w("papers", "Papers, one on each line", "Waiver for juniors"),
    w("for_whom", "Who they are for", "Leo"),
    w("works_until", "Day the link expires", "March 10, 2027"),
    w("runs_out", "Day it has to be signed again", "March 3, 2027"),
];
const GUEST: &[Word] = &[w("guest", "Guest", "Sam Okafor"), w("host", "Who invited them", "Ada"), w("comes_on", "Day", "March 6, 2027")];
const METHOD: &[Word] = &[w("method", "Card or bank account", "card ending in 4242"), w("runs_out", "Month it expires", "April 2027")];
const PAYMENT: &[Word] = &[
    w("amount", "Amount", "$189.00"),
    w("usual_amount", "Usual amount", "$179.00"),
    w("pays_on", "Day it is taken", "April 1, 2027"),
    w("paid_on", "Day it was paid", "March 1, 2027"),
    w("method", "Card or bank account", "card ending in 4242"),
    w("items", "What it is for", "Family plan, March 2027"),
    w("number", "Invoice number", "INV-2041"),
    w("what_happened", "What happened, and what they can do", "Your bank did not accept your payment."),
    w("next_try", "Next attempt", "March 6, 2027"),
    w("owes", "Balance due", "$189.00"),
    w("parts", "Installments and their dates", "$63.00 on April 1, May 1 and June 1"),
    w("who_paid", "Who paid", "Ada Moss"),
];
const CODE: &[Word] = &[w("code", "Code", "318 204"), w("minutes", "Minutes until it expires", "10")];
const DAY: &[Word] = &[w("to_do", "What needs attention, one on each line", "4 members have a paper to sign")];
const FRAME: &[Word] = &[
    w("messages", "The messages, one on each line", "Booked for Leo: Junior swim, Thursday, March 4 at 4:30 PM"),
    w("phone", "Phone of the club", "+1 212 555 0134"),
    w("why_you", "Why they get it", "You are getting this because you are a member of Tidewater North."),
];
const COVER: &[Word] = &[
    w("what", "The class, or how many there are", "Junior swim on Thursday, March 4 at 4:30 PM"),
    w("classes", "The classes, one on each line", "- Junior swim, Thursday, March 4 at 4:30 PM, Pool"),
    w("coach", "Who teaches now", "Marta Reyes"),
];
const STAFF_WORDS: &[Word] = &[w("role", "Role", "Front desk")];

/// The words there are for something.
pub fn words(about: About) -> impl Iterator<Item = &'static Word> {
    let own: &[&[Word]] = match about {
        About::Frame => &[FRAME],
        About::Person => &[],
        About::Membership => &[PLAN],
        About::Price => &[PLAN, PRICE],
        About::Booking => &[CLASS],
        About::Course => &[COURSE],
        About::Sale => &[SALE],
        About::Paper => &[PAPER],
        About::Guest => &[GUEST],
        About::Method => &[METHOD],
        About::Payment => &[PAYMENT],
        About::Code => &[CODE],
        About::Staff => &[STAFF_WORDS],
        About::Day => &[DAY],
        About::Cover => &[COVER],
        About::Classes => &[CLASSES],
        About::Rental => &[RENTAL],
    };
    EVERYWHERE.iter().chain(own.iter().copied().flatten())
}

/// What an event of a club's own choice is about, by its name.
pub fn about(event: &str) -> About {
    match event.split('.').next().unwrap_or_default() {
        _ if event == super::together::ENDED => About::Classes,
        "membership" => About::Membership,
        "booking" => About::Booking,
        "enrolment" => About::Course,
        "sale" => About::Sale,
        "guest" => About::Guest,
        "rental" => About::Rental,
        _ => About::Person,
    }
}

/// A text as it is written in the files that ship with Harbor.
#[derive(Deserialize)]
struct Written {
    subject: String,
    #[serde(default)]
    preview: String,
    body: Vec<String>,
    #[serde(default)]
    sms: String,
}

/// `[Words](link)` is a button, `| Label | value` a row of a table, `@address` the club's address, and the rest is text.
fn block(line: &str, out: &mut Vec<Block>) {
    if line == "@address" {
        return out.push(Block::Address);
    }
    if let Some((text, link)) = line.strip_prefix('[').and_then(|l| l.strip_suffix(')')).and_then(|l| l.split_once("](")) {
        return out.push(Block::Button { text: text.into(), link: link.into() });
    }
    if let Some((label, value)) = line.strip_prefix("| ").and_then(|l| l.split_once(" | ")) {
        let row = Row { label: label.into(), value: value.into() };
        match out.last_mut() {
            Some(Block::Details { rows }) => rows.push(row),
            _ => out.push(Block::Details { rows: vec![row] }),
        }
        return;
    }
    out.push(Block::Text { text: line.into() });
}

fn read(file: &str) -> BTreeMap<String, MessageText> {
    let all: BTreeMap<String, Written> = serde_json::from_str(file).unwrap_or_default();
    let text = |t: Written| {
        let mut blocks = Vec::new();
        t.body.iter().for_each(|l| block(l, &mut blocks));
        MessageText { subject: t.subject, preview: t.preview, blocks, sms: t.sms }
    };
    all.into_iter().map(|(key, t)| (key, text(t))).collect()
}

static SHIPPED: LazyLock<BTreeMap<&str, BTreeMap<String, MessageText>>> = LazyLock::new(|| BTreeMap::from([("en", read(include_str!("en.json")))]));

/// The text that ships with Harbor, in this language when there is one.
pub fn shipped(key: &str, language: &str) -> Option<&'static MessageText> {
    SHIPPED.get(language)?.get(key)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::super::text;
    use super::*;

    #[test]
    fn every_kind_has_a_whole_text_and_no_text_is_left_over() {
        let file: BTreeMap<String, Value> = serde_json::from_str(include_str!("en.json")).unwrap();
        let keys: BTreeSet<&str> = KINDS.iter().map(|k| k.key).collect();
        assert_eq!(keys.len(), KINDS.len(), "a key is used twice");
        assert_eq!(file.keys().map(String::as_str).collect::<BTreeSet<_>>(), keys);
        for k in KINDS {
            let t = shipped(k.key, "en").unwrap();
            let wrongs = text::wrongs(t, k.about, k.needs);
            assert!(wrongs.is_empty(), "{}: {wrongs:?}", k.key);
            let all = serde_json::to_string(t).unwrap();
            assert!(!all.contains(['\u{2013}', '\u{2014}']), "{}", k.key);
        }
    }

    /// Every file that could send something. The list of kinds and of events, what only reads an event and the demo cannot.
    fn sources(folder: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") && !["kinds.rs", "events.rs", "facts.rs", "demo_desk.rs"].iter().any(|f| path.ends_with(f)) {
                let text = std::fs::read_to_string(&path).unwrap();
                out.push(text.split("#[cfg(test)]").next().unwrap_or_default().to_string());
            }
        }
    }

    #[test]
    fn a_kind_is_shown_when_something_sends_it_and_only_then() {
        let mut files = Vec::new();
        sources(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut files);
        let sends = |k: &Kind| {
            let name = if k.event.is_empty() { k.key } else { k.event };
            // Some names are put together from two parts, such as the state a dispute is in.
            let parts = name.split_once('.').map(|(thing, what)| (format!("\"{thing}.{{"), format!("\"{what}\"")));
            files.iter().any(|f| f.contains(&format!("\"{name}\"")) || parts.as_ref().is_some_and(|(thing, what)| f.contains(thing) && f.contains(what)))
        };
        let listed = |k: &Kind| k.event.is_empty() || crate::events::MADE.contains(&k.event);
        let never: Vec<_> = KINDS.iter().filter(|k| k.sent && !(sends(k) && listed(k))).map(|k| k.key).collect();
        assert_eq!(never, Vec::<&str>::new(), "shown, and no line sends it: mark it none_yet()");
        let hidden: Vec<_> = KINDS.iter().filter(|k| !k.sent && sends(k)).map(|k| k.key).collect();
        assert_eq!(hidden, Vec::<&str>::new(), "sent, and still marked none_yet()");
    }

    #[test]
    fn a_cause_leads_to_one_message() {
        for code in ["insufficient_funds", "stolen_card", "authentication_required", "debit_not_authorized", "do_not_honor", ""] {
            let data = serde_json::json!({ "code": code });
            let sent: Vec<_> = KINDS.iter().filter(|k| k.event == "payment.declined" && (k.only)(&data)).collect();
            assert_eq!(sent.len(), 1, "{code}");
        }
    }

    #[test]
    fn a_debt_is_written_about_once_a_day_and_never_promises_a_try() {
        let still = KINDS.iter().find(|k| k.key == "still_owed").unwrap();
        let due = |message: &str, cause: Option<&str>| (still.only)(&serde_json::json!({ "message": message, "cause": cause }));
        assert!(!due("payment_failed", Some("no_money")), "the payment has a message of its own");
        assert!(due("payment_failed", None) && due("still_owed", Some("no_money")));
        for c in ["provider", "bank_away", "no_money", "bank_said_no", "too_often", "needs_payer", "unknown", "expired", "disputed", "no_permission"] {
            let said = happened(Cause::named(c).unwrap(), c == "no_money");
            assert!(!said.is_empty() && !said.contains("We will try"), "{c}: {said}");
        }
    }

    #[test]
    fn a_change_of_coach_is_not_a_change_of_time() {
        let sent = |changed: &[&str], more: serde_json::Value| {
            let mut data = more;
            data["changed"] = serde_json::json!(changed);
            KINDS.iter().filter(|k| k.event == "booking.session_changed" && (k.only)(&data)).map(|k| k.key).collect::<Vec<_>>()
        };
        let none = || serde_json::json!({});
        assert_eq!(sent(&["instructor"], none()), ["coach_changed"], "one written before has_coach was kept");
        assert_eq!(sent(&["time", "instructor"], none()), ["booking_changed"]);
        assert_eq!(sent(&["instructor"], serde_json::json!({ "has_coach": false, "waiting": false })), ["coach_off"]);
        assert_eq!(sent(&["time"], serde_json::json!({ "waiting": true })), ["waiting_changed"]);
        assert_eq!(sent(&["instructor"], serde_json::json!({ "has_coach": false, "waiting": true })), ["waiting_changed"]);
    }
}
