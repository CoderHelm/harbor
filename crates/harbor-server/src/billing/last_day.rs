//! The last day another system billed a membership, said by a person when no file says it. Harbor bills the days after it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{Days, Months, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::fees::hold_people;
use super::invoices::{hold, reason};
use super::ledger::PAYER;
use super::owed::{self, For, Owed, month_of};
use super::payments::{NOT_OURS, may_charge};
use super::runs::{Before, Ways, books, dues, payers_named};
use super::{missed, settings};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::{fixed, one_moment};
use crate::error::{Error, Problem, Result, Sent};
use crate::memberships::{Known, known};

/// What one payer is billed for a month after the last billed day.
#[derive(Serialize, Debug, PartialEq, ToSchema)]
pub struct DaysToBill {
    pub account_id: Uuid,
    pub payer: Option<String>,
    /// The first day of the month.
    pub month: NaiveDate,
    /// No billing run looks back that far. The days go to the months not billed, and a person bills them or decides not to. The next
    /// billing run takes the others.
    pub by_hand: bool,
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// By what is known now.
    pub amount_minor: i64,
    /// The club adds tax to this amount on the bill.
    pub before_tax: bool,
    pub currency: String,
}

#[derive(Serialize, ToSchema)]
pub struct BilledThrough {
    pub membership_id: Uuid,
    /// The last day the other system billed.
    pub through: NaiveDate,
    /// What the plan costs each payer from the day after it to the end of this month. Empty when those days cost nothing. Extras are billed by Harbor whatever this day is, so they are not in it.
    pub bills: Vec<DaysToBill>,
}

#[derive(Deserialize, IntoParams)]
pub struct AskThrough {
    /// The last day the other system billed.
    pub through: NaiveDate,
}

/// What somebody was shown for one payer and month.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ToSchema)]
pub struct ShownBill {
    pub account_id: Uuid,
    pub month: NaiveDate,
    pub amount_minor: i64,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SayBilledThrough {
    /// The last day the other system billed. The day before the membership began when it billed nothing.
    pub through: NaiveDate,
    /// How you know. It is kept in Activity with your name.
    pub reason: String,
    /// What `seeBilledThrough` said that each payer is billed. When it comes to something else by now, nothing is saved.
    #[serde(default)]
    pub shown: Option<Vec<ShownBill>>,
}

#[derive(FromRow)]
struct Stands {
    club_id: Uuid,
    account_id: Uuid,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    billed_through: Option<NaiveDate>,
    brought: bool,
    billed: bool,
    harbor_from: Option<NaiveDate>,
}

async fn stands(db: &mut PgConnection, id: Uuid) -> Result<Stands> {
    sqlx::query_as(concat!(
        "SELECT m.club_id, m.account_id, m.starts_on, m.ends_on, m.billed_through, ",
        owed::brought_with_a_price!(),
        " AS brought, EXISTS (SELECT 1 FROM billing.billed_days d WHERE d.membership_id = m.id AND d.addon_id IS NULL) AS billed, billing.harbor_from(m.id) AS harbor_from
         FROM memberships.membership m WHERE m.id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::not_found("membership"))
}

fn in_words(day: NaiveDate) -> String {
    day.format("%b %-d, %Y").to_string()
}

impl Stands {
    /// Whether a person may say this day.
    async fn may(&self, db: &mut PgConnection, through: NaiveDate) -> Result<()> {
        if let Some(day) = self.harbor_from {
            return Err(Error::conflict(format!(
                "Harbor took over billing for this membership on {}, so its last billed day can't change here.",
                in_words(day)
            )));
        }
        if !self.brought {
            return Err(Error::conflict("No other system billed this membership, so there is no day to give."));
        }
        if self.billed {
            return Err(Error::conflict("Harbor has already billed this membership, so this day can't change any more."));
        }
        if !may_charge(db, self.account_id).await? {
            return Err(Error::conflict(NOT_OURS));
        }
        let no = |why: String| Err(Error::invalid("through", why));
        let before = self.starts_on - Days::new(1);
        if through < before {
            return no(format!("This membership began on {}. If nothing was billed for it, enter {}.", in_words(self.starts_on), in_words(before)));
        }
        if let Some(ends) = self.ends_on.filter(|ends| through > *ends) {
            return no(format!("This membership ended on {}. Enter that day or an earlier one.", in_words(ends)));
        }
        if through > crate::db::today(db, Some(self.club_id)).await? {
            return no("This day is still to come. Enter today or an earlier day.".into());
        }
        if let Some(known) = self.billed_through.filter(|known| through <= *known) {
            return no(format!("Harbor already knows that this membership was billed up to {}. Enter a later day.", in_words(known)));
        }
        Ok(())
    }
}

/// What would be billed for the plan if the other system billed up to this day.
async fn bills(db: &mut PgConnection, mut k: Known, through: NaiveDate) -> Result<Vec<DaysToBill>> {
    k.billed_through = Some(through);
    let first = through.succ_opt().unwrap_or(through).max(k.life.starts_on);
    let clubs: BTreeSet<Uuid> = std::iter::once(k.life.term_on(first)).chain(k.life.terms.iter().filter(|t| t.from > first)).map(|t| t.club_id).collect();
    let mut out = Vec::new();
    for club in clubs {
        let club = settings::as_it_is(db, club).await?;
        let this = month_of(club.today).0;
        // A run that has begun takes nobody in any more.
        let begun: Option<NaiveDate> = sqlx::query_scalar(
            "SELECT max(period_start) FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND started_at IS NOT NULL AND state IN ('running', 'paused', 'done')",
        )
        .bind(club.id)
        .fetch_one(&mut *db)
        .await?;
        let rates = settings::rates(db, club.id, club.today).await?;
        let floor = begun.map_or(this, |month| this.max(month + Months::new(1))) - Months::new(1);
        let mut months: BTreeMap<NaiveDate, Vec<Owed>> = BTreeMap::new();
        for o in owed::between(db, &k, club.id, (month_of(first).0, month_of(this).1)).await?.into_iter().filter(|o| o.what == For::Plan) {
            months.entry(month_of(o.from).0).or_default().push(o);
        }
        for (month, owed) in months {
            let paying = payers_named(db, &club, &owed, Before::Bills(&[])).await?;
            for ((account_id, _), due) in dues(&owed, &paying, &books(db, club.id).await?, &Ways::default(), &club) {
                let amount_minor = due.lines.iter().map(|l| l.1.amount_minor).sum();
                let days = due.lines.iter().filter_map(|l| l.1.period).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
                let Some((from, to)) = days.filter(|_| amount_minor != 0) else { continue };
                let before_tax = !club.settings.prices_include_tax && due.bill(&rates, &club).priced.tax != 0;
                let currency = club.currency.clone();
                out.push(DaysToBill { account_id, payer: None, month, by_hand: month < floor, from, to, amount_minor, before_tax, currency });
            }
        }
    }
    let ids: Vec<Uuid> = out.iter().map(|b| b.account_id).collect();
    let names: HashMap<Uuid, Option<String>> =
        sqlx::query_as(fixed(format!("SELECT a.id, {PAYER} FROM billing.account a WHERE a.id = ANY($1)"))).bind(ids).fetch_all(db).await?.into_iter().collect();
    for b in &mut out {
        b.payer = names.get(&b.account_id).cloned().flatten();
    }
    out.sort_by(|a, b| (a.month, &a.payer, a.account_id).cmp(&(b.month, &b.payer, b.account_id)));
    Ok(out)
}

async fn one(db: &mut PgConnection, id: Uuid) -> Result<Known> {
    known(db, &[id]).await?.pop().ok_or_else(|| Error::not_found("membership"))
}

/// Works out what each payer is billed when the other system billed a membership up to this day. It saves nothing.
#[utoipa::path(get, path = "/v1/billing/unbilled/{membership_id}/billed-through", operation_id = "seeBilledThrough", tag = "Billing",
    params(("membership_id" = Uuid, Path), AskThrough),
    responses((status = 200, body = BilledThrough), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn see(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, Query(q): Query<AskThrough>) -> Result<Json<BilledThrough>> {
    caller.need_any(&["billing.read"])?;
    caller.need_any(&["billing.write"])?;
    let mut db = one_moment(&app.pool).await?;
    let now = stands(&mut db, id).await?;
    caller.need_of("billing.read", now.club_id, "membership")?;
    caller.need_of("billing.write", now.club_id, "membership")?;
    now.may(&mut db, q.through).await?;
    let k = one(&mut db, id).await?;
    let bills = Box::pin(bills(&mut db, k, q.through)).await?;
    Ok(Json(BilledThrough { membership_id: id, through: q.through, bills }))
}

/// Say until which day another system billed a membership, when its files don't. Harbor bills the days after it from then on, and
/// charges nobody now. It can be said as long as Harbor has billed no day of the plan, and only a later day can follow. Only a person can.
#[utoipa::path(post, path = "/v1/billing/unbilled/{membership_id}/billed-through", operation_id = "sayBilledThrough", tag = "Billing",
    params(("membership_id" = Uuid, Path)), request_body = SayBilledThrough,
    responses((status = 200, body = BilledThrough), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn say(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SayBilledThrough>) -> Result<Answer> {
    caller.need_any(&["billing.read"])?;
    caller.need_any(&["billing.write"])?;
    caller.proved_person()?;
    let Json(body) = body?;
    let why = reason(&body.reason)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/unbilled/{id}/billed-through"));
    let tx = &mut change.tx;
    let before = stands(tx, id).await?;
    caller.need_of("billing.read", before.club_id, "membership")?;
    caller.need_of("billing.write", before.club_id, "membership")?;
    let club = settings::to_bill(tx, before.club_id).await?;
    hold(tx, before.account_id).await?;
    hold_people(tx, &[id], &[]).await?;
    sqlx::query("SELECT id FROM memberships.membership WHERE id = $1 FOR UPDATE").bind(id).execute(&mut **tx).await?;
    // From here on nobody takes over or goes back until this is saved.
    sqlx::query("SELECT platform.steady()").execute(&mut **tx).await?;
    let now = stands(tx, id).await?;
    if (now.club_id, now.account_id) != (before.club_id, before.account_id) {
        return Err(Error::conflict("Somebody else is changing this right now. Try again."));
    }
    now.may(tx, body.through).await?;
    let k = one(tx, id).await?;
    let bills = Box::pin(bills(tx, k, body.through)).await?;
    if let Some(shown) = &body.shown {
        let sorted = |mut all: Vec<ShownBill>| {
            all.sort_unstable();
            all
        };
        let found = bills.iter().map(|b| ShownBill { account_id: b.account_id, month: b.month, amount_minor: b.amount_minor }).collect();
        if sorted(shown.clone()) != sorted(found) {
            return Err(Error::conflict("This comes to something else by now. Look at it again."));
        }
    }
    let version: i32 =
        sqlx::query_scalar("UPDATE memberships.membership SET billed_through = $2, version = version + 1, updated_at = now() WHERE id = $1 RETURNING version")
            .bind(id)
            .bind(body.through)
            .fetch_one(&mut **tx)
            .await?;
    Box::pin(missed::list_what_is_open(tx, club.id, id)).await?;
    let actor = caller.actor();
    let billed: Vec<_> =
        bills.iter().map(|b| json!({ "account_id": b.account_id, "month": b.month, "amount_minor": b.amount_minor, "currency": b.currency })).collect();
    let about = json!({ "club_id": club.id, "billed_through": body.through, "reason": &why, "bills": billed });
    let was = json!({ "billed_through": now.billed_through });
    sqlx::query("INSERT INTO memberships.billed_through_said (membership_id, through, said_by, reason) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(body.through)
        .bind(&actor)
        .bind(&why)
        .execute(&mut **tx)
        .await?;
    audit(tx, &actor, "membership.billed_through_said", ("membership", id), None, Some(was), Some(about)).await?;
    event(tx, &actor, "membership.billed_through_said", ("membership", id), version, json!({ "club_id": club.id })).await?;
    let answer = Answer::new(StatusCode::OK, version, &BilledThrough { membership_id: id, through: body.through, bills })?;
    change.finish(&app, answer).await
}
