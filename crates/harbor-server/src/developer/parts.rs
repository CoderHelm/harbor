//! The join with the modules that hold classes, prices, paperwork and bills.
//!
//! The routes in `public`, `me` and `memberships` decide who may ask about whom. By the time a
//! function here is called that is settled: every person id in it is the member, or a child the
//! member has the right for. What a class or a bill is, and whether a rule of the club allows a
//! change, is decided behind this trait.
//!
//! It is the same whether Harbor decides or another system does. Every id is Harbor's own, before
//! and after that changes. A change may answer that nobody knows yet, and a copy says how old it is.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::door::refuse;
use crate::error::Result;

pub type Later<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
pub type Shared = Arc<dyn Parts>;

/// What a change came to. A clear no is an error with its reason, and never one of these.
#[derive(Clone, Debug)]
pub enum Outcome<T> {
    Done(T),
    /// Whoever decides has not said. The id is the one of the open request.
    Checking(Uuid),
}

/// Something read, and when it was true. That is now, when Harbor decides.
#[derive(Clone, Debug)]
pub struct Read<T> {
    pub data: T,
    pub as_of: DateTime<Utc>,
}

impl<T> Read<T> {
    pub fn now(data: T) -> Self {
        Self { data, as_of: Utc::now() }
    }
}

/// The things Harbor reads from its own tables, which hold copies while another system decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copied {
    Memberships,
    Balance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    Book,
    CancelBooking,
    Join,
    ChangeMembership,
    Pay,
}

impl RequestKind {
    /// What a sign-in must have been given to see it.
    pub fn scope(self) -> &'static str {
        match self {
            Self::Book | Self::CancelBooking => "bookings",
            Self::Join | Self::ChangeMembership => "membership",
            Self::Pay => "billing",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    /// It was asked for and is not decided. Do not ask for it again.
    Checking,
    Done,
    Refused,
}

/// A change that was asked for and could not be decided at once.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct MyRequest {
    pub id: Uuid,
    pub what: RequestKind,
    pub state: RequestState,
    pub asked_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    /// The booking or membership it is about, under the id it keeps.
    pub result_id: Option<Uuid>,
    /// The payment provider's page to send the member to, once there is one.
    pub pay_url: Option<String>,
    /// Why it was refused: a stable name, as in the `type` of a problem.
    #[schema(example = "class_full")]
    pub reason: Option<String>,
    /// The same in words for the member.
    pub detail: Option<String>,
}

/// The phone that is to show entry codes. Codes are signed with the key its sign-in is tied to.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct PassAsk {
    /// What to call the phone, such as `iPhone`.
    pub device: Option<String>,
    /// Use this phone in place of the one that has the pass now.
    #[serde(rename = "move", default)]
    pub moves: bool,
}

/// What a phone needs to show entry codes, also without a network.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Pass {
    /// Harbor's time. A phone signs with this time, whatever its own clock says.
    pub now: DateTime<Utc>,
    /// The phone has to reach Harbor again before this.
    pub good_until: DateTime<Utc>,
    /// How long a code is good for after it was made.
    pub code_seconds: i32,
    /// The member first, then the children they may act for.
    pub people: Vec<PassPerson>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct PassPerson {
    pub person_id: Uuid,
    #[schema(example = "Ada Moss")]
    pub name: String,
    pub code: PassCode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Drawn {
    Qr,
    Code128,
}

/// How this person's code comes about.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PassCode {
    /// The phone makes a new one every few seconds, with the key of its sign-in and this id.
    Made { pass_id: Uuid },
    /// Shown as it is.
    Given {
        text: String,
        drawn: Drawn,
        /// Null when that is not known. Then ask again while it is shown, at most once a minute.
        good_until: Option<DateTime<Utc>>,
        /// The pass that takes over the day Harbor's own codes are used.
        ready_pass_id: Option<Uuid>,
    },
    /// There is no code to show, and why.
    None {
        /// A stable name, as in the `type` of a problem.
        reason: String,
        detail: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Money {
    /// In the currency's smallest unit.
    #[schema(example = 28900)]
    pub amount_minor: i64,
    #[schema(example = "USD")]
    pub currency: String,
}

/// A plan the club shows on its website.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct PublicPlan {
    pub id: Uuid,
    /// The published version these words and terms came from. The same id always means the same ones.
    pub version_id: Uuid,
    #[schema(example = "Family")]
    pub name: String,
    pub description: Option<String>,
    /// `once`, `monthly` or `yearly`.
    #[schema(example = "monthly")]
    pub billing_cadence: String,
    /// How many people one membership covers.
    pub people_covered: i32,
    pub commitment_months: Option<i32>,
    pub notice_days: Option<i32>,
    /// Null when the club wants people to ask.
    pub price: Option<Money>,
    /// What it includes, line by line.
    pub includes: Vec<String>,
    /// Whether somebody can join it by themselves.
    pub can_join: bool,
}

/// A class in the timetable, as everybody may see it.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct Class {
    pub id: Uuid,
    #[schema(example = "Ride 45")]
    pub name: String,
    /// The kind of activity.
    #[schema(example = "Cycling")]
    pub group: String,
    pub description: Option<String>,
    /// The day at the club.
    pub date: NaiveDate,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    /// The coach's name as the club shows it.
    #[schema(example = "Ana B.")]
    pub coach: Option<String>,
    #[schema(example = "Studio 1")]
    pub room: Option<String>,
    pub places: i32,
    pub places_left: i32,
    /// `open`, `waitlist` when full with room to wait, `full`, `not_yet` before booking opens, `closed` or `cancelled`.
    #[schema(example = "open")]
    pub state: String,
    /// When booking opens, while it is `not_yet`.
    pub opens_at: Option<DateTime<Utc>>,
}

/// One person's place in a class.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct MemberBooking {
    pub id: Uuid,
    pub person_id: Uuid,
    pub class_id: Uuid,
    #[schema(example = "Ride 45")]
    pub name: String,
    pub club_id: Uuid,
    pub time_zone: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub coach: Option<String>,
    pub room: Option<String>,
    /// `booked`, `waiting`, `attended`, `missed` or `cancelled`, or `checking` while nobody knows yet.
    #[schema(example = "booked")]
    pub state: String,
    /// Their place in line, while they wait.
    pub in_line: Option<i32>,
    /// Until when it can be cancelled at no cost.
    pub free_until: Option<DateTime<Utc>>,
    /// What cancelling after that costs, in words. Null when it costs nothing.
    #[schema(example = "You lose the session.")]
    pub late_cost: Option<String>,
    pub can_cancel: bool,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct NewBookingAsk {
    pub class_id: Uuid,
    /// Who it is for. Leave out for the member. Otherwise a child they may book for.
    pub person_id: Option<Uuid>,
    /// Join the waitlist when the class is full.
    #[serde(default)]
    pub or_wait: bool,
}

/// Upcoming bookings come soonest first, past ones newest first.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum When {
    Upcoming,
    Past,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct JoinAsk {
    pub plan_id: Uuid,
    pub club_id: Uuid,
    /// Leave out for today.
    pub starts_on: Option<NaiveDate>,
    /// The children it also covers. Each one a child the member may pay for.
    #[serde(default)]
    pub children: Vec<Uuid>,
}

/// What a membership would cost and mean.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct JoinQuote {
    pub plan: String,
    pub starts_on: NaiveDate,
    /// What is paid now, which may be for part of a month.
    pub due_now: Money,
    /// What each period costs after that.
    pub then: Money,
    /// `once`, `monthly` or `yearly`.
    pub billing_cadence: String,
    pub commitment_ends_on: Option<NaiveDate>,
    pub notice_days: i32,
    /// The last day it can be taken back at no cost.
    pub cool_off_until: Option<NaiveDate>,
}

/// The membership somebody just joined.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct JoinedPlan {
    pub membership_id: Uuid,
    /// `active`, or `pending` until its first day or its first payment.
    pub state: String,
    pub starts_on: NaiveDate,
    /// The payment provider's page to send the member to. Null when there is nothing to pay now.
    pub pay_url: Option<String>,
}

/// What a member may change about a membership by themselves.
#[derive(Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ChangeOptions {
    /// Null when the plan does not allow it here.
    pub freeze: Option<FreezeOption>,
    pub cancel: Option<CancelOption>,
    /// Why something is missing, in words, when there is a reason to give.
    pub note: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct FreezeOption {
    pub first_day: NaiveDate,
    pub least_days: i32,
    pub most_days: i32,
    pub fee: Option<Money>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct CancelOption {
    /// The first last day the plan allows.
    pub first_last_day: NaiveDate,
    pub notice_days: i32,
}

/// What to change.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChangeAsk {
    /// Stop it for a while.
    Freeze { from: NaiveDate, until: NaiveDate },
    /// Leave. Without `last_day` it is the first one the plan allows.
    Cancel { last_day: Option<NaiveDate> },
}

/// What a change does, before or after it is made.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct ChangeEffect {
    /// The effect in plain sentences.
    #[schema(example = json!(["Frozen from January 3 to January 31.", "Your next payment is $145.00 on February 1."]))]
    pub says: Vec<String>,
    pub from: NaiveDate,
    pub fee: Option<Money>,
}

/// A document that still has to be signed.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct Paper {
    pub id: Uuid,
    #[schema(example = "Liability waiver")]
    pub title: String,
    /// Who it is about.
    pub person_id: Uuid,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct Receipt {
    pub id: Uuid,
    pub number: String,
    pub date: NaiveDate,
    pub club_id: Uuid,
    #[schema(example = "Family, December")]
    pub what: String,
    pub total: Money,
    /// `paid`, `open`, `refunded` or `part_refunded`.
    pub state: String,
}

/// An address on Harbor's or the payment provider's own site to send the member to.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct Page {
    pub url: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PaymentPurpose {
    /// Pay what is owed.
    Pay,
    /// Store a card or a bank account for later payments.
    StoreMethod,
}

/// Who asks for a change: written to the audit log and the event, as for staff.
pub struct Asker<'a> {
    pub person: Uuid,
    pub actor: &'a Value,
}

fn not_ready<'a, T: Send + 'a>(what: &'static str) -> Later<'a, T> {
    Box::pin(async move { Err(refuse(501, "not_ready", format!("This Harbor does not have {what} yet."))) })
}

/// Everything on a `PgConnection` that ends in a change runs inside the caller's transaction.
#[allow(unused_variables)]
pub trait Parts: Send + Sync {
    /// Whether a club's own site or app can use this Harbor. The back office offers apps only then.
    fn ready(&self) -> bool {
        true
    }
    /// The plans a club shows everybody, with what they cost on that day. Never one that is hidden.
    fn plans<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Read<Vec<PublicPlan>>> {
        not_ready("plans to show")
    }
    fn quote<'a>(&'a self, db: &'a mut PgConnection, member: Uuid, ask: &'a JoinAsk) -> Later<'a, JoinQuote> {
        not_ready("joining online")
    }
    fn join<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, ask: &'a JoinAsk, return_url: &'a str) -> Later<'a, Outcome<JoinedPlan>> {
        not_ready("joining online")
    }

    /// Published classes from one day to another, both included, in order of time.
    fn timetable<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, from: NaiveDate, to: NaiveDate) -> Later<'a, Read<Vec<Class>>> {
        not_ready("a timetable")
    }
    /// The bookings of these people, `limit` of them after the one given.
    fn bookings<'a>(
        &'a self,
        db: &'a mut PgConnection,
        people: &'a [Uuid],
        when: When,
        after: Option<Uuid>,
        limit: i64,
    ) -> Later<'a, Read<Vec<MemberBooking>>> {
        not_ready("bookings")
    }
    /// Which club a class is at. None when there is no such class to be seen.
    fn class_club<'a>(&'a self, db: &'a mut PgConnection, class: Uuid) -> Later<'a, Option<Uuid>> {
        not_ready("bookings")
    }
    fn book<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid, class: Uuid, or_wait: bool) -> Later<'a, Outcome<MemberBooking>> {
        not_ready("bookings")
    }
    /// Whose booking it is. None when there is none.
    fn booking_of<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, Option<Uuid>> {
        not_ready("bookings")
    }
    fn cancel_booking<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, booking: Uuid) -> Later<'a, Outcome<MemberBooking>> {
        not_ready("bookings")
    }

    /// What the plan lets a member change by themselves.
    fn options<'a>(&'a self, db: &'a mut PgConnection, membership: Uuid) -> Later<'a, Read<ChangeOptions>> {
        not_ready("membership changes")
    }
    fn preview_change<'a>(&'a self, db: &'a mut PgConnection, membership: Uuid, ask: &'a ChangeAsk) -> Later<'a, ChangeEffect> {
        not_ready("membership changes")
    }
    fn change<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, membership: Uuid, ask: &'a ChangeAsk) -> Later<'a, Outcome<ChangeEffect>> {
        not_ready("membership changes")
    }

    /// What each of these people still has to have signed, that this member may sign.
    fn papers<'a>(&'a self, db: &'a mut PgConnection, signer: Uuid, people: &'a [Uuid]) -> Later<'a, Read<Vec<Paper>>> {
        not_ready("documents to sign")
    }
    /// Harbor's own page where the member signs everything that is due.
    fn sign_link<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid) -> Later<'a, Page> {
        not_ready("documents to sign")
    }

    /// The bills of this payer, newest first.
    fn receipts<'a>(&'a self, db: &'a mut PgConnection, payer: Uuid, after: Option<Uuid>, limit: i64) -> Later<'a, Read<Vec<Receipt>>> {
        not_ready("receipts")
    }
    /// The provider's own page. Card details are typed there and nowhere else.
    fn payment_page<'a>(
        &'a self,
        tx: &'a mut PgConnection,
        by: Asker<'a>,
        club: Uuid,
        purpose: PaymentPurpose,
        return_url: &'a str,
    ) -> Later<'a, Outcome<Page>> {
        not_ready("online payment")
    }

    /// When what Harbor's own tables say about these people was true.
    fn as_of<'a>(&'a self, db: &'a mut PgConnection, what: Copied, people: &'a [Uuid]) -> Later<'a, DateTime<Utc>> {
        Box::pin(async { Ok(Utc::now()) })
    }

    /// One request of this member, decided or not. None when there is none of theirs with that id.
    fn request<'a>(&'a self, db: &'a mut PgConnection, member: Uuid, id: Uuid) -> Later<'a, Option<MyRequest>> {
        Box::pin(async { Ok(None) })
    }
    /// The requests of this member that are not decided, oldest first.
    fn requests<'a>(&'a self, db: &'a mut PgConnection, member: Uuid) -> Later<'a, Vec<MyRequest>> {
        Box::pin(async { Ok(vec![]) })
    }

    /// Gives this phone the pass, or renews the one it has. `people` is the member and the children
    /// they may act for. `pass_elsewhere` when another phone has it and the member did not ask to move it.
    fn pass<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, session: Uuid, people: &'a [Uuid], ask: &'a PassAsk) -> Later<'a, Pass> {
        not_ready("entry codes for phones")
    }
    /// Ends the pass this sign-in holds. Nothing happens when it holds none.
    fn end_pass<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, session: Uuid) -> Later<'a, ()> {
        not_ready("entry codes for phones")
    }
}

/// Before the other modules are joined: every function says it is not there yet.
pub struct NotYet;
impl Parts for NotYet {
    fn ready(&self) -> bool {
        false
    }
}
