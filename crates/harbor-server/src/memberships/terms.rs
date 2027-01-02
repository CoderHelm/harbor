//! What a plan's own terms say. The rules for freezes and for leaving are in [`super::rules`].

use axum::Json;
use axum::extract::{Query, State};
use chrono::{Months, NaiveDate};
use harbor_core::membership::{Cadence, Price, Published};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::changes::{SELL, WRITE};
use super::words::amount;
use crate::app::App;
use crate::auth::Caller;
use crate::catalog::{self, Shelf, Version, Who};
use crate::error::{Error, Problem, Result};

#[derive(Clone, Debug, sqlx::FromRow)]
struct Row {
    name: String,
    billing_cadence: String,
    commitment_months: Option<i32>,
    notice_days: Option<i32>,
    people_covered: i32,
    currency: String,
    joining_minor: Option<i64>,
    joining_tax: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Terms {
    pub plan: String,
    pub cadence: Cadence,
    pub covers: u32,
    pub commitment_months: u32,
    pub notice_days: u32,
    pub currency: String,
    /// What is asked for once, with the first bill. None is nothing.
    pub joining_minor: Option<i64>,
    /// The tax category of that fee, when it is not taxed like the plan.
    pub joining_tax: Option<String>,
}

impl Terms {
    /// The last day of the commitment for someone who begins on this day.
    pub fn commitment_from(&self, day: NaiveDate) -> Option<NaiveDate> {
        (self.commitment_months > 0).then(|| (day + Months::new(self.commitment_months)).pred_opt().unwrap_or(day))
    }
}

/// The terms of a plan at a club. What it costs there is another question: [`price`].
pub async fn of(db: &mut PgConnection, plan: Uuid, club: Uuid) -> Result<Terms> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT p.name, p.billing_cadence, catalog.term_at(p, c.id, 'commitment_months') AS commitment_months, catalog.term_at(p, c.id, 'notice_days') AS notice_days, p.people_covered, c.currency::text AS currency,
           catalog.joining_fee_at(p, c.id, c.currency) AS joining_minor,
           CASE WHEN p.joining_fee_tax = 'fees' THEN (SELECT coalesce(fee_tax, default_tax) FROM billing.club_settings WHERE club_id = c.id) END AS joining_tax
         FROM catalog.plan p CROSS JOIN platform.club c
         WHERE p.id = $1 AND c.id = $2",
    )
    .bind(plan)
    .bind(club)
    .fetch_optional(db)
    .await?;
    let r = row.ok_or_else(|| Error::invalid("plan_id", "There is no such plan at this club."))?;
    Ok(Terms {
        plan: r.name,
        cadence: Cadence::read(&r.billing_cadence).unwrap_or(Cadence::Monthly),
        covers: r.people_covered.max(1) as u32,
        commitment_months: r.commitment_months.unwrap_or(0) as u32,
        notice_days: r.notice_days.unwrap_or(0) as u32,
        currency: r.currency,
        joining_minor: r.joining_minor.filter(|m| *m > 0),
        joining_tax: r.joining_tax,
    })
}

/// A lower price at the beginning.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AtFirst {
    /// Its last day.
    pub until: NaiveDate,
    pub price_minor: i64,
}

/// What a plan costs somebody at a club from a day on, as it was published. The preview shows it, and
/// saving sends it back, so that nobody is charged a price that was not on the screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PlanPrice {
    pub on: NaiveDate,
    /// The price of a period, once it is no longer lower for a while.
    pub price_minor: i64,
    pub currency: String,
    /// One after another, from `on`.
    pub at_first: Vec<AtFirst>,
    /// The offers it is lower for.
    pub offers: Vec<String>,
    /// Whether one of them stays.
    pub lasting: bool,
    /// The published versions it was taken from, the plan's own price first.
    pub versions: Vec<Uuid>,
}

impl PlanPrice {
    /// The code of the reason a membership pays this.
    pub fn reason(&self) -> &'static str {
        if self.lasting { "promotion" } else { "list_price" }
    }

    pub fn note(&self) -> Option<String> {
        (!self.offers.is_empty()).then(|| self.offers.join(", "))
    }

    /// How a membership keeps it.
    pub fn published(&self) -> Published {
        let mut from = self.on;
        let mut at_first = Vec::with_capacity(self.at_first.len());
        for f in &self.at_first {
            at_first.push(Price {
                from,
                to: Some(f.until),
                amount_minor: f.price_minor - self.price_minor,
                reason: "promotion".into(),
                note: self.note(),
                approved_by: None,
                versions: self.versions.clone(),
            });
            from = f.until.succ_opt().unwrap_or(f.until);
        }
        Published { versions: self.versions.clone(), at_first }
    }

    /// Whether somebody pays the same on every day. A new version may say something else.
    fn costs_as(&self, other: &PlanPrice) -> bool {
        (self.on, self.price_minor, &self.currency, &self.at_first) == (other.on, other.price_minor, &other.currency, &other.at_first)
    }

    /// Refuses to save anything at a price that is not the one on the screen.
    pub fn was_shown(&self, shown: Option<&PlanPrice>) -> Result<()> {
        let refused = |kind: &str, status, detail| {
            Err(Error::Told(Box::new(Problem { kind: kind.into(), status, detail, field: Some("shown".into()), blocked_by: None })))
        };
        match shown {
            None => refused("invalid", 422, "Look at the price first, and send back the plan_price that the preview gives.".into()),
            Some(s) if s.costs_as(self) => Ok(()),
            Some(_) => {
                let first: String = self.at_first.iter().map(|f| format!("{} until {}, then ", amount(f.price_minor, &self.currency), f.until)).collect();
                let now = format!("{first}{}", amount(self.price_minor, &self.currency));
                refused("price_changed", 409, format!("The price is not the one that was shown any more. From {} it is {now}. Nothing was saved.", self.on))
            }
        }
    }
}

/// What is published for sale at a club on a day.
struct Place {
    club: Uuid,
    name: String,
    currency: String,
    on: NaiveDate,
    versions: Vec<Version>,
}

async fn place(db: &mut PgConnection, club: Uuid, on: NaiveDate) -> Result<Place> {
    let found: Option<(String, String)> =
        sqlx::query_as("SELECT name, currency::text FROM platform.club WHERE id = $1").bind(club).fetch_optional(&mut *db).await?;
    let (name, currency) = found.ok_or_else(|| Error::invalid("club_id", "There is no such club."))?;
    let versions = catalog::in_effect(db, &["plan", "price", "offer"], Some(club), on).await?;
    Ok(Place { club, name, currency, on, versions })
}

impl Place {
    fn sells(&self, plan: Uuid) -> bool {
        self.versions.iter().any(|v| v.item_id == plan)
    }

    /// The published price, or why there is none to sell it at.
    fn price(&self, plan: Uuid, name: &str, who: Option<&Who>, code: Option<&str>) -> std::result::Result<PlanPrice, String> {
        let (club, on) = (&self.name, self.on);
        if !self.sells(plan) {
            return Err(format!("{name} is not sold at {club} on {on}."));
        }
        let none = || format!("{name} has no published price at {club} on {on}. Publish one to sell it.");
        let whole = Shelf::from(&self.versions, self.club, on).price(plan, who, code).ok_or_else(none)?;
        if whole.currency != self.currency {
            return Err(format!(
                "The price of {name} is in {}, and {club} is paid in {}. Publish one in {} to sell it.",
                whole.currency, self.currency, self.currency
            ));
        }
        Ok(self.laid_out(plan, who, code, whole))
    }

    /// The price of each stretch of time. When an offer is over, the others are worked out again
    /// without it, for a part of the full price is more than the same part of a lower one.
    fn laid_out(&self, plan: Uuid, who: Option<&Who>, code: Option<&str>, whole: catalog::Price) -> PlanPrice {
        let on = self.on;
        let after = |months: i64| on.checked_add_months(Months::new(u32::try_from(months).ok()?));
        // An offer of more months than a calendar holds stays.
        let months = |v: &Version| v.number("first_months").filter(|m| after(*m).is_some());
        let offers: Vec<&Version> = whole.lines.iter().skip(1).filter_map(|l| self.versions.iter().find(|v| v.item_id == l.item_id)).collect();
        // Either every offer that goes with others was used, or a single one that does not.
        let together = offers.iter().any(|v| v.yes("combines"));
        let used = |v: &Version| if together { v.yes("combines") } else { offers.iter().any(|o| o.item_id == v.item_id) };
        let mut ends: Vec<i64> =
            if offers.is_empty() { vec![] } else { self.versions.iter().filter(|v| v.kind == "offer" && used(v)).filter_map(months).collect() };
        ends.retain(|m| *m > 0);
        ends.sort_unstable();
        ends.dedup();
        let from = |month: i64| {
            let left: Vec<Version> = self.versions.iter().filter(|v| v.kind != "offer" || (used(v) && months(v).is_none_or(|m| m > month))).cloned().collect();
            Shelf::from(&left, self.club, on).price(plan, who, code)
        };
        let mut price = PlanPrice { on, price_minor: 0, currency: whole.currency.clone(), at_first: vec![], offers: vec![], lasting: false, versions: vec![] };
        let mut begins = 0;
        for end in ends.into_iter().map(Some).chain([None]) {
            let now = from(begins).unwrap_or_else(|| whole.clone());
            for (n, line) in now.lines.iter().enumerate() {
                if !price.versions.contains(&line.version_id) {
                    price.versions.push(line.version_id);
                }
                if n > 0 && !price.offers.contains(&line.what) {
                    price.offers.push(line.what.clone());
                }
            }
            match end.and_then(|m| Some((m, after(m)?.pred_opt()?))) {
                Some((month, until)) => {
                    match price.at_first.last_mut() {
                        Some(last) if last.price_minor == now.amount_minor => last.until = until,
                        _ => price.at_first.push(AtFirst { until, price_minor: now.amount_minor }),
                    }
                    begins = month;
                }
                None => {
                    price.price_minor = now.amount_minor;
                    price.lasting = now.lines.len() > 1;
                }
            }
        }
        while price.at_first.last().is_some_and(|f| f.price_minor == price.price_minor) {
            price.at_first.pop();
        }
        price
    }
}

/// What a plan costs its holder at a club from this day on. Without a published price it cannot be sold.
pub async fn price(db: &mut PgConnection, plan: Uuid, club: Uuid, holder: Option<Uuid>, on: NaiveDate, code: Option<&str>) -> Result<PlanPrice> {
    let known: Option<(String,)> = sqlx::query_as("SELECT name FROM catalog.plan WHERE id = $1").bind(plan).fetch_optional(&mut *db).await?;
    let (name,) = known.ok_or_else(|| Error::invalid("plan_id", "There is no such plan at this club."))?;
    let who = match holder {
        Some(p) => Some(Who::of(db, p, on).await?),
        None => None,
    };
    let place = place(db, club, on).await?;
    let find = |code| {
        place
            .price(plan, &name, who.as_ref(), code)
            .map_err(|detail| Error::Told(Box::new(Problem { kind: "no_price".into(), status: 409, detail, field: Some("plan_id".into()), blocked_by: None })))
    };
    let price = find(None)?;
    let Some(code) = code.map(str::trim).filter(|c| !c.is_empty()) else { return Ok(price) };
    let with = find(Some(code))?;
    if with == price {
        return Err(Error::invalid("code", format!("The code {code} takes nothing off {name} on {on}.")));
    }
    Ok(with)
}

/// The plans people can join online at a club on a day, by name, with what each costs this holder there.
pub(super) async fn online(db: &mut PgConnection, club: Uuid, holder: Option<Uuid>, on: NaiveDate) -> Result<Vec<(Uuid, PlanPrice)>> {
    let who = match holder {
        Some(p) => Some(Who::of(db, p, on).await?),
        None => None,
    };
    let place = place(db, club, on).await?;
    let mut plans: Vec<&Version> = place.versions.iter().filter(|v| v.kind == "plan" && v.yes("join_online")).collect();
    plans.sort_by_key(|v| (v.title.to_lowercase(), v.item_id));
    Ok(plans.into_iter().filter_map(|v| Some((v.item_id, place.price(v.item_id, &v.title, who.as_ref(), None).ok()?))).collect())
}

/// The currency of a club, and what each of these plans costs there somebody nothing is known about. None is not for sale.
pub async fn listed(db: &mut PgConnection, club: Uuid, on: NaiveDate, plans: &[Uuid]) -> Result<(String, Vec<Option<i64>>)> {
    let place = place(db, club, on).await?;
    let prices = plans.iter().map(|p| place.price(*p, "", None, None).ok().map(|p| p.price_minor)).collect();
    Ok((place.currency, prices))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SaleAt {
    pub club_id: Uuid,
    /// The day it begins. Leave out for today.
    pub on: Option<NaiveDate>,
}

/// A plan somebody can join on, or why they cannot.
#[derive(Serialize, ToSchema)]
pub struct PlanForSale {
    pub id: Uuid,
    pub name: String,
    pub billing_cadence: String,
    pub commitment_months: Option<i32>,
    pub people_covered: i32,
    /// What it costs somebody nothing is known about. An offer may make it less.
    pub price: Option<PlanPrice>,
    /// Why it cannot be sold, when it has no price.
    pub why: Option<String>,
}

/// The plans of a club on a day, with their published prices.
#[utoipa::path(get, path = "/v1/plans-for-sale", operation_id = "listPlansForSale", tag = "Memberships", params(SaleAt),
    responses((status = 200, body = [PlanForSale]), (status = 422, body = Problem)))]
pub async fn for_sale(State(app): State<App>, caller: Caller, Query(q): Query<SaleAt>) -> Result<Json<Vec<PlanForSale>>> {
    if caller.clubs_of(&["memberships.read", SELL, WRITE])?.is_some_and(|mine| !mine.contains(&q.club_id)) {
        return Err(Error::not_found("club"));
    }
    let mut db = app.pool.acquire().await?;
    let on = match q.on {
        Some(day) => day,
        None => catalog::today(&mut db, q.club_id).await?,
    };
    let place = place(&mut db, q.club_id, on).await?;
    type Row = (Uuid, String, String, Option<i32>, i32);
    let plans: Vec<Row> = sqlx::query_as("SELECT p.id, p.name, p.billing_cadence, nullif(catalog.term_at(p, $1, 'commitment_months'), 0), p.people_covered FROM catalog.plan p ORDER BY lower(p.name), p.id")
        .bind(q.club_id)
        .fetch_all(&mut *db)
        .await?;
    let sold = plans.into_iter().filter(|p| place.sells(p.0));
    Ok(Json(
        sold.map(|(id, name, billing_cadence, commitment_months, people_covered)| {
            let (price, why) = match place.price(id, &name, None, None) {
                Ok(price) => (Some(price), None),
                Err(why) => (None, Some(why)),
            };
            PlanForSale { id, name, billing_cadence, commitment_months, people_covered, price, why }
        })
        .collect(),
    ))
}
