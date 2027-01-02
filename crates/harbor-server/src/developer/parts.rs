//! The join with the modules that hold classes, prices, paperwork and bills.
//!
//! The routes in `public`, `me` and `memberships` decide who may ask about whom. By the time a
//! function here is called that is settled: every person id in it is the member, or a child the
//! member has the right for. What a class or a bill is, and whether a rule of the club allows a
//! change, is decided behind this trait.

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
use crate::schedule::online::{FreeDay, NewSpaceBooking, SpaceBooking};

pub type Later<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
pub type Shared = Arc<dyn Parts>;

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
    /// `booked`, `waiting`, `attended`, `missed` or `cancelled`.
    #[schema(example = "booked")]
    pub state: String,
    /// Their place in line, while they wait. Null when another system keeps the line and did not say it in the last day.
    pub in_line: Option<i32>,
    /// When another system said that place. Null when Harbor keeps the line.
    pub in_line_at: Option<DateTime<Utc>>,
    /// Until when it can be cancelled at no cost.
    pub free_until: Option<DateTime<Utc>>,
    /// What cancelling after that costs, in words. Null when it costs nothing.
    #[schema(example = "You lose the session.")]
    pub late_cost: Option<String>,
    pub can_cancel: bool,
    /// The start they booked, when the club has moved the class since.
    pub moved_from: Option<DateTime<Utc>>,
    /// The club cancelled the class. It stays among the upcoming ones until its day is over.
    #[serde(default)]
    pub cancelled_by_club: bool,
    /// A few words of the coach, when the coach agreed and the club shows them.
    #[serde(default)]
    pub coach_text: Option<String>,
    /// The same for the photo, for `/v1/me/coach-photos/{id}`.
    #[serde(default)]
    pub coach_photo: Option<Uuid>,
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
    /// What it costs: for each month of the freeze, or for all of it with `fee_once`.
    pub fee: Option<Money>,
    pub fee_once: bool,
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
    #[schema(example = json!(["Frozen from 2030-01-03 to 2030-01-31.", "Your next payment is $145.00 USD on 2030-02-01."]))]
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
    /// Whether the door stays closed for them until it is signed.
    pub at_door: bool,
    /// The booked class that asks for it. Null when it is asked of them whatever they book.
    pub before: Option<PaperFor>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct PaperFor {
    #[schema(example = "Junior Sailing")]
    pub name: String,
    pub starts_at: DateTime<Utc>,
    pub time_zone: String,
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
    pub due_on: NaiveDate,
    /// The day it was paid in full. Null while something is open.
    pub paid_on: Option<NaiveDate>,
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
    /// The plans a club shows everybody, with what they cost on that day. Never one that is hidden.
    fn plans<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, on: NaiveDate) -> Later<'a, Vec<PublicPlan>> {
        not_ready("plans to show")
    }
    fn quote<'a>(&'a self, db: &'a mut PgConnection, member: Uuid, ask: &'a JoinAsk) -> Later<'a, JoinQuote> {
        not_ready("joining online")
    }
    fn join<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, ask: &'a JoinAsk, return_url: &'a str) -> Later<'a, JoinedPlan> {
        not_ready("joining online")
    }

    /// Published classes from one day to another, both included, in order of time.
    fn timetable<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, from: NaiveDate, to: NaiveDate) -> Later<'a, Vec<Class>> {
        not_ready("a timetable")
    }
    /// The bookings of these people, `limit` of them after the one given.
    fn bookings<'a>(&'a self, db: &'a mut PgConnection, people: &'a [Uuid], when: When, after: Option<Uuid>, limit: i64) -> Later<'a, Vec<MemberBooking>> {
        not_ready("bookings")
    }
    /// Which club a class is at. None when there is no such class to be seen.
    fn class_club<'a>(&'a self, db: &'a mut PgConnection, class: Uuid) -> Later<'a, Option<Uuid>> {
        not_ready("bookings")
    }
    fn book<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid, class: Uuid, or_wait: bool) -> Later<'a, MemberBooking> {
        not_ready("bookings")
    }
    /// One booking, as its member sees it.
    fn booking<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, MemberBooking> {
        not_ready("bookings")
    }
    /// Whose booking it is. None when there is none.
    fn booking_of<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, Option<Uuid>> {
        not_ready("bookings")
    }
    fn cancel_booking<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, booking: Uuid) -> Later<'a, MemberBooking> {
        not_ready("bookings")
    }

    /// What members can book at a club on a day, and what is free.
    fn free_spaces<'a>(&'a self, db: &'a mut PgConnection, club: Uuid, day: Option<NaiveDate>, person: Uuid) -> Later<'a, FreeDay> {
        not_ready("spaces to book")
    }
    /// Which club a space is at. An error when members cannot book it.
    fn space_club<'a>(&'a self, db: &'a mut PgConnection, space: Uuid) -> Later<'a, Uuid> {
        not_ready("spaces to book")
    }
    fn space_bookings<'a>(&'a self, db: &'a mut PgConnection, people: &'a [Uuid], when: When) -> Later<'a, Vec<SpaceBooking>> {
        not_ready("spaces to book")
    }
    fn space_booking<'a>(&'a self, db: &'a mut PgConnection, booking: Uuid) -> Later<'a, SpaceBooking> {
        not_ready("spaces to book")
    }
    fn book_space<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid, ask: &'a NewSpaceBooking) -> Later<'a, SpaceBooking> {
        not_ready("spaces to book")
    }
    fn cancel_space<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, booking: Uuid) -> Later<'a, SpaceBooking> {
        not_ready("spaces to book")
    }

    /// What the plan lets a member change by themselves.
    fn options<'a>(&'a self, db: &'a mut PgConnection, membership: Uuid) -> Later<'a, ChangeOptions> {
        not_ready("membership changes")
    }
    fn preview_change<'a>(&'a self, db: &'a mut PgConnection, membership: Uuid, ask: &'a ChangeAsk) -> Later<'a, ChangeEffect> {
        not_ready("membership changes")
    }
    fn change<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, membership: Uuid, ask: &'a ChangeAsk) -> Later<'a, ChangeEffect> {
        not_ready("membership changes")
    }

    /// What each of these people still has to have signed, that this member may sign.
    fn papers<'a>(&'a self, db: &'a mut PgConnection, signer: Uuid, people: &'a [Uuid]) -> Later<'a, Vec<Paper>> {
        not_ready("documents to sign")
    }
    /// Harbor's own page where the member signs everything that is due.
    fn sign_link<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, person: Uuid) -> Later<'a, Page> {
        not_ready("documents to sign")
    }

    /// The bills of this payer, newest first.
    fn receipts<'a>(&'a self, db: &'a mut PgConnection, payer: Uuid, after: Option<Uuid>, limit: i64) -> Later<'a, Vec<Receipt>> {
        not_ready("receipts")
    }
    /// The provider's own page. Card details are typed there and nowhere else.
    fn payment_page<'a>(&'a self, tx: &'a mut PgConnection, by: Asker<'a>, club: Uuid, purpose: PaymentPurpose, return_url: &'a str) -> Later<'a, Page> {
        not_ready("online payment")
    }
}

/// Before the other modules are joined: every function says it is not there yet.
pub struct NotYet;
impl Parts for NotYet {}
