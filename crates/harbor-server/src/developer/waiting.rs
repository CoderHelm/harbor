//! A membership that somebody buys on the club's own site begins when its first payment has arrived.
//!
//! Until then it is a row of its own and no membership, so nothing that asks who is a member, who may
//! come in or who owes something has to know about it. The membership and its bill are written in the
//! transaction that records the payment. When the page to pay is over without one, the row ends.

use axum::http::HeaderMap;
use chrono::{DateTime, NaiveDate, SubsecRound, TimeDelta, Timelike, Utc};
use harbor_core::membership::Life;
use harbor_core::paying::{Cause, cause};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json;
use sqlx::{Connection, FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::billed::{FirstBill, at_home, blocked, no_other, who_has_it, write};
use super::door::{Member, home};
use super::parts::{JoinAsk, JoinQuote, Money, Page};
use crate::address::Address;
use crate::app::App;
use crate::auth;
use crate::billing::agreements::{self, Wording};
use crate::billing::invoices::{Payer, hold, paid_ahead, payer};
use crate::billing::ledger::{self, Post, post};
use crate::billing::owed::month_of;
use crate::billing::{harbor, pay_links, payments, settings, stops};
use crate::change::{Answer, Secret, audit, event};
use crate::db::{not_long, today};
use crate::error::{Error, Result};
use crate::memberships::join::NewMembership;

#[derive(FromRow)]
pub(super) struct Waiting {
    pub id: Uuid,
    pub account_id: Uuid,
    pub club_id: Uuid,
    pub plan_id: Uuid,
    pub plan: String,
    pub children: Vec<Uuid>,
    pub starts_on: NaiveDate,
    pub price_minor: i64,
    pub due_minor: i64,
    pub currency: String,
    pub state: String,
    pub payment_id: Option<Uuid>,
    pub made_by: Value,
    pub expires_at: DateTime<Utc>,
    /// The day it was bought, by the clock of the club.
    pub bought_on: NaiveDate,
    pub agreed: Json<Agreed>,
}

impl Waiting {
    /// Whether the first day they chose has gone by without the payment. One that was to begin on the day it was bought has the
    /// time of its page to pay.
    fn missed(&self, today: NaiveDate) -> bool {
        self.starts_on > self.bought_on && self.starts_on < today
    }
}

/// What was shown to whoever buys it, and what they get for that. The plan may have changed or be gone when the payment arrives.
#[derive(Serialize, Deserialize)]
pub(super) struct Agreed {
    pub life: Life,
    /// The published version of the plan that was shown.
    #[serde(default)]
    pub plan_version_id: Option<Uuid>,
    pub first: FirstBill,
    /// Until when they were told that they can take it back.
    #[serde(default)]
    pub cool_off_until: Option<NaiveDate>,
    /// What comes after the first bill, as it was written on the page to pay. [`agree`] adds when and from where they went on.
    #[serde(default)]
    pub words: Option<Wording>,
    /// Whether those words say that the club keeps the card and charges it. Never true for a purchase made under older words.
    #[serde(default)]
    pub keeps: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<Given>,
}

/// When the payer went on to pay after reading the words, and from where.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Given {
    pub version: String,
    pub at: DateTime<Utc>,
    pub came_from: Option<String>,
    pub browser: Option<String>,
}

/// What a payer agreed to on the page to pay.
pub(crate) struct AgreedOnline {
    pub membership_id: Uuid,
    pub words: Wording,
    pub given: Given,
    pub keeps: bool,
}

impl Agreed {
    /// The words with the moment somebody agreed to them. None when nobody did, or when they agreed to others.
    fn by_the_payer(self, membership_id: Uuid) -> Option<AgreedOnline> {
        let (words, given) = self.words.zip(self.given)?;
        (words.version == given.version).then_some(AgreedOnline { membership_id, words, given, keeps: self.keeps })
    }
}

const ROW: &str = "SELECT w.id, w.account_id, w.club_id, w.plan_id, w.agreed #>> '{life,terms,0,plan}' AS plan, w.children, w.starts_on, w.price_minor, w.due_minor, w.currency::text AS currency, w.state,
  w.payment_id, w.made_by, w.expires_at, (w.created_at AT TIME ZONE (SELECT time_zone FROM platform.club WHERE id = w.club_id))::date AS bought_on, w.agreed FROM members.waiting_membership w";

async fn of_account(db: &mut PgConnection, account: Uuid) -> Result<Option<Waiting>> {
    let sql = format!("{ROW} WHERE w.account_id = $1 AND w.state = 'waiting'");
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(account).fetch_optional(db).await?)
}

/// The purchase to lead somebody back to who begins the same one again. One they gave up before its
/// page was opened makes room for another. The payer must be held.
pub(super) async fn same(tx: &mut PgConnection, payer: &Payer, ask: &JoinAsk) -> Result<Option<Waiting>> {
    let Some(w) = of_account(tx, payer.id).await? else { return Ok(None) };
    let (mut was, mut now) = (w.children.clone(), ask.children.clone());
    was.sort();
    now.sort();
    now.dedup();
    let open = w.payment_id.is_some();
    if w.plan_id == ask.plan_id && was == now && (open || w.expires_at > Utc::now()) {
        if open || in_its_way(tx, payer, &w).await?.is_none() {
            return Ok(Some(w));
        }
        end(tx, payer, &w, "What they had agreed to no longer held, and they chose again.").await?;
        return Ok(None);
    }
    if open {
        let said = if stage(tx, payer).await?.payment == "on_its_way" {
            format!("Your payment for {} is on its way. It begins when the payment has arrived, so you cannot choose something else now.", w.plan)
        } else {
            format!("You have begun to pay for {}, and that page is not closed yet.", w.plan)
        };
        return Err(Error::because(409, "still_paying", said));
    }
    end(tx, payer, &w, "Another membership was chosen before this one was paid.").await?;
    Ok(None)
}

/// Writes down what is bought, and what was shown to whoever buys it.
pub(super) async fn begin(tx: &mut PgConnection, payer: &Payer, w: &Waiting) -> Result<()> {
    sqlx::query(
        "INSERT INTO members.waiting_membership (id, account_id, club_id, plan_id, children, starts_on, price_minor, due_minor, currency, made_by, agreed) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(w.id)
    .bind(w.account_id)
    .bind(w.club_id)
    .bind(w.plan_id)
    .bind(&w.children)
    .bind(w.starts_on)
    .bind(w.price_minor)
    .bind(w.due_minor)
    .bind(&w.currency)
    .bind(&w.made_by)
    .bind(&w.agreed)
    .execute(&mut *tx)
    .await?;
    set_aside(tx, payer, w).await?;
    say(tx, &w.made_by, "membership.waiting", payer, w, 1, None).await
}

/// Keeps the credit that the page counts on, so that no other bill uses it and what the page asks for stays right. What was paid
/// ahead goes first, as with every bill.
async fn set_aside(tx: &mut PgConnection, payer: &Payer, w: &Waiting) -> Result<()> {
    let uses = w.agreed.first.total_minor - w.due_minor;
    let ahead = paid_ahead(tx, payer.id).await?.min(uses);
    let credit = uses - ahead;
    if ahead < 0 || credit < 0 || credit > ledger::credit(tx, payer.id).await? {
        return Err(Error::conflict("Your credit at this club has just changed. Look at the price again before you join."));
    }
    let lines = [("receivable", Some(payer.id), ahead), ("credit", Some(payer.id), credit), ("set_aside", Some(payer.id), -uses)];
    move_credit(tx, payer, w, "set_aside", "Set aside for a membership bought online", &lines).await
}

/// Gives back what was set aside, to where it came from. However often it is asked for, that happens once.
async fn give_back(tx: &mut PgConnection, payer: &Payer, w: &Waiting) -> Result<()> {
    let aside: Vec<(String, i64)> = sqlx::query_as(
        "SELECT ledger_code, -sum(amount_minor)::bigint FROM billing.ledger_line WHERE source_id = $1 AND kind IN ('set_aside', 'set_aside_back')
         GROUP BY ledger_code HAVING sum(amount_minor) <> 0 ORDER BY ledger_code",
    )
    .bind(w.id)
    .fetch_all(&mut *tx)
    .await?;
    let lines: Vec<_> = aside.iter().map(|(code, minor)| (code.as_str(), Some(payer.id), *minor)).collect();
    move_credit(tx, payer, w, "set_aside_back", "No longer set aside", &lines).await
}

async fn move_credit(tx: &mut PgConnection, payer: &Payer, w: &Waiting, kind: &str, memo: &str, lines: &[(&str, Option<Uuid>, i64)]) -> Result<()> {
    let club = settings::club(tx, payer.club_id).await?;
    post(tx, Post { club: club.id, kind, source: w.id, on: club.today, currency: &payer.currency, memo, actor: &w.made_by }, lines).await
}

/// What somebody is told who looks at the same purchase again: what they agreed to.
pub(super) fn quote(w: &Waiting) -> Result<JoinQuote> {
    let (life, money) = (&w.agreed.life, |amount_minor| Money { amount_minor, currency: w.currency.clone() });
    let term = life.terms.first().ok_or_else(|| Error::not_found("plan"))?;
    Ok(JoinQuote {
        plan: term.plan.clone(),
        starts_on: w.starts_on,
        due_now: money(w.due_minor),
        due_from: w.agreed.first.days().map(|d| d.0),
        due_to: w.agreed.first.days().map(|d| d.1),
        then: money(w.agreed.first.of_a_period(w.price_minor)),
        billing_cadence: term.cadence.text().into(),
        commitment_ends_on: life.commitment_ends_on,
        notice_days: i32::try_from(term.notice_days).unwrap_or(i32::MAX),
        cool_off_until: w.agreed.cool_off_until,
    })
}

async fn say(tx: &mut PgConnection, by: &Value, action: &str, payer: &Payer, w: &Waiting, version: i32, reason: Option<&str>) -> Result<()> {
    let after = json!({ "plan": w.plan, "club_id": w.club_id, "on": w.starts_on, "amount_minor": w.due_minor, "currency": w.currency, "reason": reason, "with_id": w.payment_id });
    audit(tx, by, action, ("membership", w.id), payer.person_id, None, Some(after)).await?;
    event(tx, by, action, ("membership", w.id), version, json!({ "account_id": w.account_id, "plan_id": w.plan_id, "club_id": w.club_id })).await
}

/// Takes it back. Nobody owes anything for it, and its links stop working.
async fn end(tx: &mut PgConnection, payer: &Payer, w: &Waiting, why: &str) -> Result<()> {
    close(tx, payer, w, why).await?;
    sqlx::query(
        "UPDATE billing.method_link SET expires_at = now() WHERE id IN (SELECT link_id FROM members.way_back WHERE waiting_id = $1) AND expires_at > now()",
    )
    .bind(w.id)
    .execute(tx)
    .await?;
    Ok(())
}

async fn close(tx: &mut PgConnection, payer: &Payer, w: &Waiting, why: &str) -> Result<()> {
    sqlx::query("UPDATE members.waiting_membership SET state = 'ended', why_ended = $2, settled_at = now() WHERE id = $1 AND state = 'waiting'")
        .bind(w.id)
        .bind(why)
        .execute(&mut *tx)
        .await?;
    give_back(tx, payer, w).await?;
    say(tx, &harbor(), "membership.taken_back", payer, w, 2, Some(why)).await
}

/// What a link asks for, when it was made to buy a membership: nothing more once that does not wait any longer. None for a link to
/// pay what is owed.
pub(crate) async fn asks(db: &mut PgConnection, link: Uuid) -> Result<Option<i64>> {
    let sql = "SELECT CASE WHEN w.state = 'waiting' THEN w.due_minor ELSE 0 END FROM members.way_back b JOIN members.waiting_membership w ON w.id = b.waiting_id WHERE b.link_id = $1";
    Ok(sqlx::query_scalar(sql).bind(link).fetch_optional(db).await?)
}

/// The purchase a link was made for, whatever became of it.
pub(super) async fn of_link(db: &mut PgConnection, link: Uuid) -> Result<Option<Waiting>> {
    let sql = format!("{ROW} JOIN members.way_back b ON b.waiting_id = w.id WHERE b.link_id = $1");
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(link).fetch_optional(db).await?)
}

/// Why nobody may pay for this purchase any more, in words for the payer. Money that is taken for something that cannot begin
/// would only have to be given back.
pub(super) async fn in_its_way(db: &mut PgConnection, payer: &Payer, w: &Waiting) -> Result<Option<&'static str>> {
    let first = &w.agreed.first;
    let aside: i64 = sqlx::query_scalar(
        "SELECT coalesce(-sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE source_id = $1 AND kind IN ('set_aside', 'set_aside_back') AND ledger_code = 'set_aside'",
    )
    .bind(w.id)
    .fetch_one(&mut *db)
    .await?;
    if !first.adds_up() || w.due_minor <= 0 || first.total_minor - w.due_minor != aside {
        return Ok(Some("The amount is not the one you agreed to any more."));
    }
    if w.missed(today(db, Some(w.club_id)).await?) {
        return Ok(Some("Its first day is over."));
    }
    if !payments::may_charge(db, payer.id).await? {
        return Ok(Some("The club does not take your payments here any more."));
    }
    let people: Vec<Uuid> = payer.person_id.into_iter().chain(w.children.iter().copied()).collect();
    if blocked(db, w.club_id, &people).await? {
        return Ok(Some("Please talk to the club first."));
    }
    if who_has_it(db, w.plan_id, &people, w.starts_on).await?.is_some() {
        return Ok(Some("Somebody it is for has this plan by now."));
    }
    Ok(None)
}

/// Lets nobody go on to pay for a purchase that no longer holds. The payer must be held.
pub(crate) async fn still_holds(tx: &mut PgConnection, payer: &Payer, link: Uuid) -> Result<()> {
    let Some(w) = of_link(tx, link).await?.filter(|w| w.state == "waiting") else { return Ok(()) };
    match in_its_way(tx, payer, &w).await? {
        Some(why) => Err(Error::because(409, "changed", format!("{why} Nothing was taken."))),
        None => Ok(()),
    }
}

/// What the payer agrees to by going on to pay.
pub(crate) async fn words(db: &mut PgConnection, link: Uuid) -> Result<Option<Wording>> {
    Ok(of_link(db, link).await?.and_then(|w| w.agreed.0.words))
}

/// Keeps when and from where the payer agreed to the words on the page. The first time counts.
pub(crate) async fn agree(tx: &mut PgConnection, link: Uuid, version: Option<&str>, from: &Address, headers: &HeaderMap) -> Result<()> {
    let Some(w) = of_link(tx, link).await?.filter(|w| w.state == "waiting") else { return Ok(()) };
    let Some(words) = &w.agreed.words else { return Ok(()) };
    if w.agreed.given.is_some() {
        return Ok(());
    }
    if version != Some(words.version.as_str()) {
        return Err(Error::invalid("agreed", "Read what comes after the first payment, and agree to it."));
    }
    let given = Given { version: words.version.clone(), at: Utc::now(), came_from: from.known().map(str::to_string), browser: agreements::browser(headers) };
    sqlx::query("UPDATE members.waiting_membership SET agreed = agreed || jsonb_build_object('given', $2::jsonb) WHERE id = $1")
        .bind(w.id)
        .bind(Json(given))
        .execute(tx)
        .await?;
    Ok(())
}

/// Whether the page to pay for a link stores the card too, because its words say so.
pub(crate) async fn keeps(db: &mut PgConnection, link: Uuid) -> Result<bool> {
    Ok(of_link(db, link).await?.is_some_and(|w| w.state == "waiting" && w.agreed.keeps && w.agreed.words.is_some()))
}

/// What allows the club to keep the card of a payment that has arrived: words that say so, read before the payer went on, for a
/// membership that has begun and is not over. None when any of that is missing.
pub(crate) async fn agreed_to_keep(tx: &mut PgConnection, payment: Uuid) -> Result<Option<AgreedOnline>> {
    let Some(w) = of_payment(tx, payment).await?.filter(|w| w.state == "begun" && w.agreed.keeps) else { return Ok(None) };
    let id = w.id;
    let there: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM memberships.membership WHERE id = $1 AND state <> 'ended')").bind(id).fetch_one(tx).await?;
    Ok(w.agreed.0.by_the_payer(id).filter(|_| there))
}

/// What the payer of a membership agreed to when it was bought online. None for one that was not, or that has not begun.
pub(crate) async fn agreed_online(db: &mut PgConnection, membership: Uuid) -> Result<Option<AgreedOnline>> {
    let agreed: Option<Json<Agreed>> =
        sqlx::query_scalar("SELECT agreed FROM members.waiting_membership WHERE id = $1 AND state = 'begun'").bind(membership).fetch_optional(db).await?;
    Ok(agreed.and_then(|a| a.0.by_the_payer(membership)))
}

/// The payment that a payer has a page open for, by how the provider knows them. Only one with which a card is stored.
pub(crate) async fn pays_now(db: &mut PgConnection, same: &[Uuid], payer: Option<&str>) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT p.id FROM members.waiting_membership w JOIN billing.payment p ON p.id = w.payment_id
         WHERE p.provider_account_id = ANY($1) AND w.agreed ->> 'keeps' = 'true' AND w.state = 'waiting'
           AND (p.account_id::text = $2 OR EXISTS (SELECT 1 FROM billing.payment_method m WHERE m.account_id = p.account_id AND m.provider = p.provider AND m.payer_ref = $2))
         ORDER BY p.id DESC LIMIT 1",
    )
    .bind(same)
    .bind(payer)
    .fetch_optional(db)
    .await?)
}

/// The page to pay was asked for, so from now on only the provider's word ends the wait.
pub(crate) async fn opened(tx: &mut PgConnection, link: Uuid, payment: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE members.waiting_membership w SET payment_id = $2 FROM members.way_back b WHERE b.link_id = $1 AND w.id = b.waiting_id AND w.state = 'waiting'",
    )
    .bind(link)
    .bind(payment)
    .execute(tx)
    .await?;
    Ok(())
}

async fn of_payment(db: &mut PgConnection, payment: Uuid) -> Result<Option<Waiting>> {
    Ok(sqlx::query_as(crate::db::fixed(format!("{ROW} WHERE w.payment_id = $1 FOR UPDATE OF w"))).bind(payment).fetch_optional(db).await?)
}

/// What came of a purchase whose payment has arrived.
#[derive(Default)]
pub(crate) struct Arrived {
    /// The first bill, which the payment is for.
    pub bill: Option<Uuid>,
    /// Why a person has to look, when nothing began.
    pub look: Option<String>,
}

/// The first payment has arrived, so the membership begins and gets its bill. The money is recorded
/// whatever comes of that: when it cannot begin, it is the payer's credit and a person is told.
pub(crate) async fn paid(tx: &mut PgConnection, payer: &Payer, payment: Uuid, amount_minor: i64) -> Result<Arrived> {
    let Some(w) = of_payment(tx, payment).await?.filter(|w| w.state != "begun") else { return Ok(Arrived::default()) };
    let (way, today) = (way(tx, payment).await?, today(tx, Some(w.club_id)).await?);
    let why = if w.state == "ended" {
        "The page to pay was over by then, so it had been taken back.".to_string()
    } else if way.old && !way.on_it {
        "The money came more than a day after the page to pay was over.".to_string()
    } else if w.missed(today) && !way.on_it {
        format!("It was to begin on {}, and the money came after that day.", w.starts_on.format("%b %-d, %Y"))
    } else if amount_minor < w.due_minor {
        "Less was taken than its first bill comes to.".to_string()
    } else {
        // Whatever this writes is undone when it cannot begin, and the payment is recorded all the same.
        let mut inner = tx.begin().await?;
        match Box::pin(start(&mut inner, payer, &w, way.first_day(&w, today))).await {
            Ok(bill) => {
                inner.commit().await?;
                stops::here().await;
                return Ok(Arrived { bill, look: None });
            }
            Err(e) => {
                inner.rollback().await?;
                match e {
                    e if e.is_busy() => return Err(e),
                    Error::Told(p) => p.detail,
                    Error::Broken(e) => {
                        tracing::error!(membership = %w.id, error = %format!("{e:#}"), "a membership that was paid for did not begin");
                        "Harbor could not begin it.".to_string()
                    }
                }
            }
        }
    };
    if w.state == "waiting" {
        close(tx, payer, &w, &why).await?;
    }
    let look = format!(
        "They paid online for {}, and the membership has not begun. {why} The money is their credit. Sell them the membership, or give the money back.",
        w.plan
    );
    Ok(Arrived { bill: None, look: Some(look) })
}

/// How a payment came here.
#[derive(FromRow)]
struct Way {
    /// The provider had said that the payer was done, so it was only waited for. A debit takes the bank days.
    on_it: bool,
    /// A page can be paid on for an hour, and Harbor waits a day for an answer after that. What was agreed holds for that long
    /// when nothing is heard.
    old: bool,
    bank: bool,
}

async fn way(db: &mut PgConnection, payment: Uuid) -> Result<Way> {
    Ok(sqlx::query_as(
        "SELECT p.state = 'pending' OR coalesce(l.page_state IN ('paying', 'done'), false) AS on_it, p.created_at < now() - interval '25 hours' AS old, p.how = 'bank' AS bank
         FROM billing.payment p LEFT JOIN billing.method_link l ON l.payment_id = p.id WHERE p.id = $1",
    )
    .bind(payment)
    .fetch_one(db)
    .await?)
}

impl Way {
    /// The day a membership begins: the one they chose, or today when that went by while the money was on its way. A card that
    /// was paid with just before midnight still begins on the day it was bought.
    fn first_day(&self, w: &Waiting, today: NaiveDate) -> NaiveDate {
        let as_shown = !self.bank && !self.old && w.starts_on == w.bought_on;
        if self.on_it && !as_shown { w.starts_on.max(today) } else { w.starts_on }
    }
}

/// The bank said no. That is only news for whoever had gone and waited for the payment to arrive.
pub(crate) async fn refused(tx: &mut PgConnection, payment: Uuid, code: &str) -> Result<()> {
    if way(tx, payment).await?.on_it {
        sqlx::query("UPDATE members.waiting_membership SET refused = $2 WHERE payment_id = $1 AND state <> 'begun'")
            .bind(payment)
            .bind(code)
            .execute(tx)
            .await?;
    }
    Ok(())
}

/// Why a payment that was on its way did not arrive, in words for the payer. None while it may still, and for a purchase that
/// ended otherwise.
pub(super) async fn why_refused(db: &mut PgConnection, id: Uuid) -> Result<Option<&'static str>> {
    let found: Option<(String, String)> = sqlx::query_as(
        "SELECT p.how, w.refused FROM members.waiting_membership w JOIN billing.payment p ON p.id = w.payment_id
         WHERE w.id = $1 AND w.state = 'ended' AND w.refused IS NOT NULL AND p.state <> 'paid'",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(found.map(|(how, code)| match cause(&how, &code) {
        Cause::NoMoney => "There was not enough money in the account.",
        Cause::WrongDetails => "The bank could not find the account.",
        Cause::Closed => "This account cannot be used for payments.",
        Cause::Expired => "The card has expired.",
        Cause::NoPermission => "The bank was told that this payment was not agreed to.",
        Cause::BankAway => "The bank could not be reached.",
        _ => "The bank did not say why.",
    }))
}

async fn start(tx: &mut PgConnection, payer: &Payer, w: &Waiting, starts_on: NaiveDate) -> Result<Option<Uuid>> {
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    if !payments::may_charge(tx, payer.id).await? {
        return Err(Error::conflict("Another system charges this payer by now."));
    }
    let person = payer.person_id.ok_or_else(|| Error::not_found("person"))?;
    let club = settings::club(tx, w.club_id).await?;
    let mut life = w.agreed.life.clone().beginning(starts_on);
    for term in &mut life.terms {
        term.account_id = w.account_id;
    }
    // Two records of one person may have become one since.
    for cover in &mut life.people {
        cover.person_id =
            sqlx::query_scalar("SELECT coalesce(merged_into, id) FROM people.person WHERE id = $1").bind(cover.person_id).fetch_one(&mut *tx).await?;
    }
    let people: Vec<Uuid> = life.people.iter().map(|c| c.person_id).collect();
    let new = NewMembership {
        plan_id: w.plan_id,
        club_id: w.club_id,
        holder_id: person,
        covers: people.iter().copied().filter(|p| *p != person).collect(),
        payer_id: person,
        starts_on: Some(starts_on),
        price: None,
        agreement_id: None,
        reason: "Joined online".into(),
    };
    if blocked(tx, w.club_id, &people).await? {
        return Err(Error::conflict("Somebody it covers is blocked from buying by now."));
    }
    no_other(tx, w.plan_id, &people, starts_on).await?;
    give_back(tx, payer, w).await?;
    let sold = Box::pin(write(tx, &w.made_by, w.id, &club, payer, life, &new, Some(&w.agreed.first), starts_on != w.starts_on)).await?;
    sqlx::query("UPDATE members.waiting_membership SET state = 'begun', starts_on = $2, settled_at = now() WHERE id = $1")
        .bind(w.id)
        .bind(starts_on)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE billing.payment SET invoice_id = $2 WHERE id = $1").bind(w.payment_id).bind(sold.bill).execute(&mut *tx).await?;
    let month = month_of(club.today).0;
    if starts_on < month {
        // The run for this month may be over already, and then somebody has to bill the month. Its check names the membership.
        sqlx::query(
            "UPDATE billing.run SET left_over = coalesce(left_over, 0) + 1, version = version + 1, updated_at = now()
             WHERE id = (SELECT id FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state = 'done' AND period_start = $2 ORDER BY id DESC LIMIT 1)",
        )
        .bind(w.club_id)
        .bind(month)
        .execute(&mut *tx)
        .await?;
    }
    stops::here().await;
    Ok(sold.bill)
}

/// The page to pay is over, and nothing was paid on it.
pub(crate) async fn gone(tx: &mut PgConnection, payment: Uuid) -> Result<()> {
    let Some(w) = of_payment(tx, payment).await?.filter(|w| w.state == "waiting") else { return Ok(()) };
    // The provider never made a page, so they may try once more with the same link.
    let was_open: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.method_link WHERE payment_id = $1 AND page_ref IS NOT NULL)")
        .bind(payment)
        .fetch_one(&mut *tx)
        .await?;
    if !was_open && w.expires_at > Utc::now() {
        sqlx::query("UPDATE members.waiting_membership SET payment_id = NULL WHERE id = $1").bind(w.id).execute(tx).await?;
        return Ok(());
    }
    let payer = hold(tx, w.account_id).await?;
    let refused: bool = sqlx::query_scalar("SELECT refused IS NOT NULL FROM members.waiting_membership WHERE id = $1").bind(w.id).fetch_one(&mut *tx).await?;
    let why = if refused { "The bank refused the payment. Nothing was taken." } else { "The page to pay was over, and nothing was paid." };
    end(tx, &payer, &w, why).await?;
    stops::here().await;
    Ok(())
}

/// Takes back what nobody opened the page to pay for. Without a page there is no payment to wait for.
pub async fn sweep(app: &App) -> Result<()> {
    let left: Vec<Uuid> = sqlx::query_scalar(
        "SELECT account_id FROM members.waiting_membership WHERE state = 'waiting' AND payment_id IS NULL
           AND (expires_at < now() OR starts_on < platform.today(club_id)) ORDER BY expires_at LIMIT 500",
    )
    .fetch_all(&app.pool)
    .await?;
    for account in left {
        let mut tx = app.pool.begin().await?;
        not_long(&mut tx).await?;
        let payer = hold(&mut tx, account).await?;
        if let Some(w) = of_account(&mut tx, account).await?.filter(|w| w.payment_id.is_none()) {
            if w.expires_at < Utc::now() {
                end(&mut tx, &payer, &w, "Nobody opened the page to pay within a day.").await?;
            } else if w.missed(today(&mut tx, Some(w.club_id)).await?) {
                end(&mut tx, &payer, &w, "Its first day came, and nobody had paid.").await?;
            }
        }
        stops::here().await;
        tx.commit().await?;
    }
    app.publish().await;
    Ok(())
}

/// The purchase of this person that still waits, with its payer held.
async fn held(tx: &mut PgConnection, person: Uuid, id: Uuid) -> Result<(Payer, Waiting)> {
    let account: Option<Uuid> = sqlx::query_scalar(
        "SELECT w.account_id FROM members.waiting_membership w JOIN billing.account a ON a.id = w.account_id WHERE w.id = $1 AND a.person_id = $2",
    )
    .bind(id)
    .bind(person)
    .fetch_optional(&mut *tx)
    .await?;
    let payer = hold(tx, account.ok_or_else(|| Error::not_found("membership"))?).await?;
    let w = of_account(tx, payer.id).await?.filter(|w| w.id == id);
    Ok((payer, w.ok_or_else(|| Error::because(409, "not_waiting", "This does not wait for a payment any more. Look at your memberships."))?))
}

/// The way to its page for somebody who goes on with it.
pub(super) async fn go_on(tx: &mut PgConnection, person: Uuid, id: Uuid, harbor: &str, back: &str) -> Result<Page> {
    let (_, w) = held(tx, person, id).await?;
    let link = link_of(tx, w.id).await?;
    Ok(Page { url: link_again(tx, person, link, harbor, Some(back)).await?, link: Some(link) })
}

/// How far a purchase is that waits, in the words of the API.
pub(super) struct Stage {
    pub payment: &'static str,
    /// When something else can be chosen, while the page is being closed. None until the provider has said once that it is closed.
    pub choose_at: Option<DateTime<Utc>>,
}

async fn stage(db: &mut PgConnection, payer: &Payer) -> Result<Stage> {
    let payment = match pay_links::shown(db, Uuid::nil(), payer).await?.state {
        "on_its_way" => "on_its_way",
        "closing" => "closing",
        _ => "to_pay",
    };
    let over_at = if payment == "closing" { pay_links::over_at(db, payer.id).await? } else { None };
    // People read a time without its seconds, and then it has to have come.
    let choose_at = over_at.map(|at| if at.second() == 0 { at } else { at + TimeDelta::seconds(60 - i64::from(at.second())) }.trunc_subsecs(0));
    Ok(Stage { payment, choose_at })
}

pub(super) async fn stage_of(db: &mut PgConnection, id: Uuid) -> Result<Stage> {
    let account: Uuid = sqlx::query_scalar("SELECT account_id FROM members.waiting_membership WHERE id = $1").bind(id).fetch_one(&mut *db).await?;
    let payer = payer(db, account).await?;
    stage(db, &payer).await
}

/// Somebody wants to choose something else. What no page was opened for ends at once. A page that is open is closed the way staff
/// close one, and the purchase ends when the provider has said for certain that nobody paid.
pub(super) async fn give_up(app: &App, person: Uuid, by: &Value, id: Uuid) -> Result<(&'static str, Option<DateTime<Utc>>)> {
    let paying = || Error::because(409, "on_its_way", "Your payment is on its way, so this cannot be given up now. From a bank account it can take some days.");
    let mut tx = app.pool.begin().await?;
    not_long(&mut tx).await?;
    let (payer, w) = held(&mut tx, person, id).await?;
    let stage_now = stage(&mut tx, &payer).await?;
    if stage_now.payment == "on_its_way" {
        return Err(paying());
    }
    if stage_now.payment == "closing" {
        return Ok(("closing", stage_now.choose_at));
    }
    audit(&mut tx, by, "membership.given_up", ("membership", w.id), payer.person_id, None, Some(json!({ "plan": w.plan, "club_id": w.club_id }))).await?;
    if w.payment_id.is_none() {
        end(&mut tx, &payer, &w, "They chose something else before they paid.").await?;
        stops::here().await;
        tx.commit().await?;
        app.publish().await;
        return Ok(("ended", None));
    }
    stops::here().await;
    tx.commit().await?;
    pay_links::close(app, payer.id).await?;
    let mut db = app.pool.acquire().await?;
    let (state, account): (String, Uuid) =
        sqlx::query_as("SELECT state, account_id FROM members.waiting_membership WHERE id = $1").bind(id).fetch_one(&mut *db).await?;
    match state.as_str() {
        "ended" => Ok(("ended", None)),
        "begun" => Err(Error::because(409, "not_waiting", "This was paid just now, and your membership has begun.")),
        _ => {
            let payer = self::payer(&mut db, account).await?;
            let stage = stage(&mut db, &payer).await?;
            if stage.payment == "on_its_way" { Err(paying()) } else { Ok(("closing", stage.choose_at)) }
        }
    }
}

/// Another link to the same page, for whoever may have it. Harbor keeps no link, so an earlier one
/// cannot be shown again. However many there are, they lead to the one page a payer can have open.
pub(super) async fn link_again(tx: &mut PgConnection, person: Uuid, link: Uuid, harbor: &str, back: Option<&str>) -> Result<Secret> {
    let (id, secret) = (Uuid::now_v7(), auth::secret());
    let made = sqlx::query(
        "INSERT INTO billing.method_link (id, account_id, what, kind, secret_hash, expires_at, made_by)
         SELECT $1, l.account_id, l.what, l.kind, $2, greatest(l.expires_at, now() + interval '1 hour'), l.made_by
         FROM billing.method_link l JOIN billing.account a ON a.id = l.account_id WHERE l.id = $3 AND a.person_id = $4",
    )
    .bind(id)
    .bind(auth::hash(&secret))
    .bind(link)
    .bind(person)
    .execute(&mut *tx)
    .await?;
    if made.rows_affected() == 0 {
        return Err(Error::not_found("page"));
    }
    sqlx::query("INSERT INTO members.way_back (link_id, url, waiting_id) SELECT $1, coalesce($3, url), waiting_id FROM members.way_back WHERE link_id = $2")
        .bind(id)
        .bind(link)
        .bind(back)
        .execute(tx)
        .await?;
    Ok(Secret(format!("{harbor}/pay#{secret}")))
}

/// The first link that was made for it.
pub(super) async fn link_of(db: &mut PgConnection, id: Uuid) -> Result<Uuid> {
    Ok(sqlx::query_scalar("SELECT link_id FROM members.way_back WHERE waiting_id = $1 ORDER BY link_id LIMIT 1").bind(id).fetch_one(db).await?)
}

/// What a repeat of a request needs to give the same answer. An address that opens a page is not
/// kept, only the id of its link. One without an id opens nothing by itself, and is kept as it is.
pub(super) fn kept(answer: Answer, field: &str, url: Option<&Secret>, link: Option<Uuid>) -> Answer {
    match (link, url) {
        (Some(link), _) => answer.keeping("link_id", json!(link)),
        (None, Some(url)) => answer.keeping(field, json!(url.0)),
        (None, None) => answer,
    }
}

/// The answer to a repeat, with a link that works and with how the purchase stands by now.
pub(super) async fn again(app: &App, me: &Member, headers: &HeaderMap, mut answer: Answer, field: &str) -> Result<Answer> {
    let Some(body) = answer.body.as_object_mut() else { return Ok(answer) };
    body.remove("shown_once");
    let Some(link) = body.remove("link_id").and_then(|l| l.as_str()?.parse::<Uuid>().ok()) else { return Ok(answer) };
    let mut tx = app.pool.begin().await?;
    if let Some(id) = body.get("membership_id").and_then(|m| m.as_str()?.parse::<Uuid>().ok()) {
        let sql = "SELECT coalesce(m.state, w.state), coalesce(m.starts_on, w.starts_on) FROM members.waiting_membership w LEFT JOIN memberships.membership m ON m.id = w.id WHERE w.id = $1";
        let now: Option<(String, NaiveDate)> = sqlx::query_as(sql).bind(id).fetch_optional(&mut *tx).await?;
        if let Some((state, starts_on)) = now {
            let over = state != "waiting";
            body.insert("state".into(), json!(state));
            body.insert("starts_on".into(), json!(starts_on));
            if over {
                return Ok(answer);
            }
        }
    }
    if asks(&mut tx, link).await? == Some(0) {
        return Err(Error::because(409, "not_waiting", "This does not wait for a payment any more. Look at your memberships."));
    }
    let harbor = home(app, headers);
    let url = link_again(&mut tx, me.id, link, at_home(harbor.as_deref())?, None).await?;
    body.insert(field.into(), json!(url.0));
    tx.commit().await?;
    Ok(answer)
}

/// A membership that was bought online and is not one yet.
#[derive(Serialize, FromRow, ToSchema)]
pub struct WaitingMembership {
    /// The id the membership will have.
    pub id: Uuid,
    pub plan: String,
    /// `once`, `monthly` or `yearly`.
    pub billing_cadence: String,
    pub club_id: Uuid,
    pub club: String,
    /// The first day they chose. When the payment is on its way for longer, the membership begins when it arrives.
    pub starts_on: NaiveDate,
    /// Who it will cover, by first name.
    pub covers: Vec<String>,
    /// The price of a period.
    pub price_minor: i64,
    /// What the page to pay asks for.
    pub due_minor: i64,
    pub currency: String,
    pub payer_id: Uuid,
    pub payer_name: String,
    /// Whether the page to pay was opened.
    pub opened: bool,
    pub since: DateTime<Utc>,
}

/// What waits for its first payment and would be paid by this person or cover them, at these clubs. None is every club.
pub(crate) async fn of_person(db: &mut PgConnection, person: Uuid, clubs: Option<&[Uuid]>) -> Result<Vec<WaitingMembership>> {
    Ok(sqlx::query_as(
        "SELECT w.id, w.agreed #>> '{life,terms,0,plan}' AS plan, w.agreed #>> '{life,terms,0,cadence}' AS billing_cadence, w.club_id, c.name AS club, w.starts_on, w.price_minor, w.due_minor, w.currency::text AS currency, payer.id AS payer_id,
           payer.first_name || ' ' || payer.last_name AS payer_name, w.payment_id IS NOT NULL AS opened, w.created_at AS since,
           ARRAY(SELECT o.first_name FROM people.person o WHERE o.id = payer.id OR o.id = ANY(w.children) ORDER BY o.id <> payer.id, o.birth_date, o.id) AS covers
         FROM members.waiting_membership w JOIN platform.club c ON c.id = w.club_id
           JOIN billing.account a ON a.id = w.account_id JOIN people.person payer ON payer.id = a.person_id
         WHERE w.state = 'waiting' AND (a.person_id = $1 OR $1 = ANY(w.children)) AND ($2::uuid[] IS NULL OR w.club_id = ANY($2)) ORDER BY w.created_at DESC",
    )
    .bind(person)
    .bind(clubs)
    .fetch_all(db)
    .await?)
}

/// The last thing somebody wanted to buy, when the bank refused its payment within a month. It is shown until they buy again.
pub(super) async fn refused_lately(db: &mut PgConnection, person: Uuid) -> Result<Vec<WaitingMembership>> {
    Ok(sqlx::query_as(
        "SELECT w.id, w.agreed #>> '{life,terms,0,plan}' AS plan, w.agreed #>> '{life,terms,0,cadence}' AS billing_cadence, w.club_id, c.name AS club, w.starts_on, w.price_minor, w.due_minor, w.currency::text AS currency, payer.id AS payer_id,
           payer.first_name || ' ' || payer.last_name AS payer_name, true AS opened, w.created_at AS since, ARRAY[payer.first_name] AS covers
         FROM members.waiting_membership w JOIN platform.club c ON c.id = w.club_id JOIN billing.payment p ON p.id = w.payment_id
           JOIN billing.account a ON a.id = w.account_id JOIN people.person payer ON payer.id = a.person_id
         WHERE a.person_id = $1 AND w.state = 'ended' AND w.refused IS NOT NULL AND p.state <> 'paid' AND w.settled_at > now() - interval '30 days'
           AND NOT EXISTS (SELECT 1 FROM members.waiting_membership n WHERE n.account_id = w.account_id AND n.created_at > w.created_at) ORDER BY w.created_at DESC",
    )
    .bind(person)
    .fetch_all(db)
    .await?)
}

/// What stands in the way of making two records of one person one: a purchase whose page to pay is open, which only the provider can end.
pub(crate) async fn in_the_way(db: &mut PgConnection, people: &[Uuid]) -> Result<Vec<(Uuid, String)>> {
    let open: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT a.person_id, w.account_id, w.agreed #>> '{life,terms,0,plan}', c.name FROM members.waiting_membership w JOIN billing.account a ON a.id = w.account_id
           JOIN platform.club c ON c.id = w.club_id WHERE a.person_id = ANY($1) AND w.state = 'waiting' AND w.payment_id IS NOT NULL ORDER BY w.created_at, w.id",
    )
    .bind(people)
    .fetch_all(&mut *db)
    .await?;
    let mut out = Vec::new();
    for (person, account, plan, club) in open {
        let payer = payer(db, account).await?;
        let text = if stage(db, &payer).await?.payment == "on_its_way" {
            format!("A payment for {plan} at {club}, bought online, is on its way. Make these one when it has arrived.")
        } else {
            format!(
                "{plan} at {club} was bought online, and its page to pay is open. Make these one when it is paid or over. Without a payment that is usually within two hours."
            )
        };
        out.push((person, text));
    }
    Ok(out)
}

/// Both records of one person wait to pay for something at one club, and no page was opened for either. The one of the record that goes is taken back.
pub(crate) async fn settle_two(tx: &mut PgConnection, kept: Uuid, gone: Uuid) -> Result<()> {
    if of_account(tx, kept).await?.is_none() {
        return Ok(());
    }
    if let Some(w) = of_account(tx, gone).await? {
        let payer = payer(tx, gone).await?;
        end(tx, &payer, &w, "Two records of one person were made one, and the other one waits for something too.").await?;
    }
    Ok(())
}

/// The plans that [`settle_two`] would take back.
pub(crate) async fn bought_twice(db: &mut PgConnection, keep: Uuid, gone: Uuid) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT g.agreed #>> '{life,terms,0,plan}' FROM members.waiting_membership g JOIN billing.account ga ON ga.id = g.account_id
           JOIN billing.account ka ON ka.club_id = ga.club_id AND ka.currency = ga.currency JOIN members.waiting_membership k ON k.account_id = ka.id
         WHERE ka.person_id = $1 AND ga.person_id = $2 AND k.state = 'waiting' AND g.state = 'waiting' ORDER BY g.id",
    )
    .bind(keep)
    .bind(gone)
    .fetch_all(db)
    .await?)
}
