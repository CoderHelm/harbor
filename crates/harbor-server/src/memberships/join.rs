//! Selling a membership.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use chrono::{Months, NaiveDate, Utc};
use harbor_core::membership::{Built, Charge, Cover, Life, Price, Published, Share, Term, What};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use sqlx::types::Json as Stored;
use utoipa::ToSchema;
use uuid::Uuid;

use super::changes::{SELL, SetPrice, WRITE, account, agreement, by_hand, named, person_name, reason};
use super::effect::{Outlook, outlook};
use super::terms::{self, PlanPrice};
use super::words::amount;
use super::{Known, store};
use crate::access::blocked;
use crate::app::App;
use crate::auth::Caller;
use crate::billing::ahead;
use crate::billing::elsewhere::{self, Payer};
use crate::change::{Answer, audit, event};
use crate::connected::command::{Command, SentRequest};
use crate::connected::{self, reply};
use crate::error::{Error, Problem, Result, Sent};

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct NewMembership {
    pub plan_id: Uuid,
    pub club_id: Uuid,
    /// Who holds it.
    pub holder_id: Uuid,
    /// Everyone else it covers.
    #[serde(default)]
    pub covers: Vec<Uuid>,
    /// Who pays. They need not be covered.
    pub payer_id: Uuid,
    /// Leave out for today.
    pub starts_on: Option<NaiveDate>,
    /// Leave out for the plan's own price.
    #[serde(flatten)]
    pub price: Option<SetPrice>,
    pub agreement_id: Option<Uuid>,
    /// The code of an offer.
    pub code: Option<String>,
    /// The `plan_price` its preview gave. Needed to save, unless the price is set by hand.
    pub shown: Option<PlanPrice>,
    /// Why they join, or how they found the club. Needed to save.
    #[serde(default)]
    pub reason: String,
    /// The amount of the `joining_fee` its preview gave, in the smallest unit. Needed to save when there is one to pay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_joining_fee: Option<i64>,
    /// Sells it without the fee on joining, and why. Only a person with `memberships.except` may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leave_out_joining_fee: Option<String>,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct JoiningFee {
    pub amount_minor: i64,
    pub currency: String,
    /// The name of the payer. They pay all of it, also when a company pays a part of the price.
    pub paid_by: String,
    /// Set when somebody chose to sell it without the fee.
    pub left_out: bool,
}

impl JoiningFee {
    /// Refuses to ask for a fee that is not the one on the screen.
    fn was_shown(&self, shown: Option<i64>) -> Result<()> {
        let now = amount(self.amount_minor, &self.currency);
        let (kind, status, detail) = match shown {
            Some(s) if s == self.amount_minor => return Ok(()),
            Some(_) => ("price_changed", 409, format!("The joining fee is not the one that was shown any more. It is {now} now. Nothing was saved.")),
            None => ("invalid", 422, format!("There is a joining fee of {now}. Look at it first, and send back what the preview gives.")),
        };
        Err(Error::Told(Box::new(Problem { kind: kind.into(), status, detail, field: Some("shown_joining_fee".into()), blocked_by: None })))
    }
}

/// What selling it would mean.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Quote {
    pub plan: String,
    pub cadence: String,
    pub starts_on: NaiveDate,
    pub currency: String,
    /// The whole price of a period.
    pub price_minor: i64,
    /// The plan's published price, also to see a price set by hand against. Send it back as `shown` to save.
    pub plan_price: PlanPrice,
    /// What the plan asks for once, on the first bill. It is a part of `outlook.next_payment` too, unless it is left out.
    pub joining_fee: Option<JoiningFee>,
    /// What the payer pays for the first period, which may be only the rest of a month.
    pub first_minor: i64,
    pub first_until: Option<NaiveDate>,
    /// What a company pays of the first period.
    pub company_minor: i64,
    pub company: Option<String>,
    pub outlook: Outlook,
    pub commitment_ends_on: Option<NaiveDate>,
    pub notice_days: u32,
    /// The last day it can be taken back at no cost.
    pub cool_off_until: NaiveDate,
    /// Worth a look before saving. None of these stop it.
    pub warnings: Vec<String>,
}

struct Ready {
    life: Life,
    account_id: Uuid,
    today: NaiveDate,
    quote: Quote,
}

/// Whether another system bills this payer now. What is owed once on joining is then its business, also later.
async fn billed_there(db: &mut PgConnection, club: Uuid, account: Uuid) -> Result<bool> {
    let sql = "SELECT platform.runner($1, 'payments', person_id) = 'there' FROM billing.account WHERE id = $2";
    Ok(sqlx::query_scalar::<_, Option<bool>>(sql).bind(club).bind(account).fetch_one(db).await?.unwrap_or(false))
}

/// The id a membership that is only looked at is known under.
const NOT_SOLD: Uuid = Uuid::nil();

async fn prepare(db: &mut PgConnection, caller: &Caller, may: &str, ask: &NewMembership, id: Uuid) -> Result<Ready> {
    named(db, caller, may, "holder_id", ask.holder_id).await?;
    named(db, caller, may, "payer_id", ask.payer_id).await?;
    for p in &ask.covers {
        named(db, caller, may, "covers", *p).await?;
    }
    let today = store::club_today(db, ask.club_id).await?;
    let starts_on = ask.starts_on.unwrap_or(today);
    if starts_on < today {
        return Err(Error::invalid("starts_on", "Choose today or a later day."));
    }
    if starts_on > today + Months::new(24) {
        return Err(Error::invalid("starts_on", "Choose a day within the next two years."));
    }
    let terms = terms::of(db, ask.plan_id, ask.club_id).await?;
    let list = terms::price(db, ask.plan_id, ask.club_id, Some(ask.holder_id), starts_on, ask.code.as_deref()).await?;
    let mut everyone = vec![ask.holder_id];
    everyone.extend(ask.covers.iter().filter(|p| **p != ask.holder_id));
    everyone.sort();
    everyone.dedup();
    if everyone.len() > terms.covers as usize {
        return Err(Error::invalid("covers", format!("{} covers up to {} people, and {} are chosen.", terms.plan, terms.covers, everyone.len())));
    }
    let mut warnings = Vec::new();
    for p in &everyone {
        let name = person_name(db, *p, if *p == ask.holder_id { "holder_id" } else { "covers" }).await?;
        if let Some((_, why)) = blocked(db, ask.club_id, &[*p], "buy", today).await?.into_iter().next() {
            return Err(Error::conflict(format!("{name} is blocked from buying: {why}")));
        }
        let held: Vec<(String,)> = sqlx::query_as(
            "SELECT pl.name FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN catalog.plan pl ON pl.id = m.plan_id
             WHERE mp.person_id = $1 AND m.state <> 'ended' AND (mp.ends_on IS NULL OR mp.ends_on >= $2) AND (m.ends_on IS NULL OR m.ends_on >= $2)",
        )
        .bind(p)
        .bind(starts_on)
        .fetch_all(&mut *db)
        .await?;
        for (plan,) in held {
            warnings.push(format!("{name} is already covered by {plan} on that day."));
        }
        let unsigned: Option<(Uuid,)> = sqlx::query_as(
            "SELECT p.id FROM people.person p WHERE p.id = $1 AND p.birth_date > $2::date - interval '18 years' AND NOT EXISTS (SELECT 1 FROM people.relationship
               WHERE to_person_id = p.id AND 'sign_for' = ANY(rights) AND (ends_on IS NULL OR ends_on >= $2))",
        )
        .bind(p)
        .bind(today)
        .fetch_optional(&mut *db)
        .await?;
        if unsigned.is_some() {
            warnings.push(format!("{name} is under 18 and nobody is recorded who can sign for them."));
        }
    }
    let payer = person_name(db, ask.payer_id, "payer_id").await?;
    let account_id = account(db, ask.payer_id, ask.club_id, &terms.currency).await?;
    let (pays,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = $1 AND is_default)")
        .bind(account_id)
        .fetch_one(&mut *db)
        .await?;
    let (price, extras) = match &ask.price {
        Some(p) if p.price_minor != list.price_minor || p.price_reason != "list_price" => {
            by_hand(db, p).await?;
            let note = Some(ask.reason.trim().to_string());
            let reason = p.price_reason.clone();
            (Price { from: starts_on, to: None, amount_minor: p.price_minor, reason, note, approved_by: p.approved_by, versions: vec![] }, vec![])
        }
        _ => {
            let Published { versions, at_first } = list.published();
            let reason = list.reason().into();
            (Price { from: starts_on, to: None, amount_minor: list.price_minor, reason, note: list.note(), approved_by: None, versions }, at_first)
        }
    };
    let amount_minor = price.amount_minor;
    if amount_minor > 0 && !pays {
        warnings.push("No way to pay is chosen for the payer at this club.".into());
    }
    let shares = match ask.agreement_id {
        None => vec![],
        Some(id) => match agreement(db, id, ask.holder_id, ask.plan_id, starts_on).await? {
            What::StartShare { agreement_id, company_id, company, basis_points, until } => {
                vec![Share { from: starts_on, to: until, agreement_id, company_id, company, basis_points }]
            }
            _ => vec![],
        },
    };
    for s in &shares {
        elsewhere::refuse(db, ask.club_id, account_id, Payer::Company(s.company_id)).await?;
    }
    if let Some(why) = &ask.leave_out_joining_fee {
        caller.person()?;
        caller.need_at("memberships.except", ask.club_id)?;
        if why.trim().is_empty() {
            return Err(Error::invalid("leave_out_joining_fee", "Say why the fee is left out."));
        }
    }
    let mut joining = terms.joining_minor.map(|amount_minor| JoiningFee {
        amount_minor,
        currency: terms.currency.clone(),
        paid_by: payer,
        left_out: ask.leave_out_joining_fee.is_some(),
    });
    if joining.is_some() && billed_there(db, ask.club_id, account_id).await? {
        joining = None;
        warnings.push("Another system bills this payer, so Harbor does not ask for the joining fee, also not later.".into());
    }
    let charge =
        |f: &JoiningFee| Charge { on: starts_on, amount_minor: f.amount_minor, what: "joining".into(), change_id: id, tax_category: terms.joining_tax.clone() };
    let commitment = terms.commitment_from(starts_on);
    let life = Life {
        starts_on,
        ends_on: None,
        void_from: None,
        commitment_ends_on: commitment,
        terms: vec![Term {
            from: starts_on,
            plan_id: ask.plan_id,
            plan: terms.plan.clone(),
            cadence: terms.cadence,
            covers: terms.covers,
            notice_days: terms.notice_days,
            club_id: ask.club_id,
            account_id,
            currency: terms.currency.clone(),
        }],
        prices: vec![price],
        extras,
        freezes: vec![],
        people: everyone
            .iter()
            .map(|p| Cover { person_id: *p, role: if *p == ask.holder_id { "holder" } else { "covered" }.into(), from: starts_on, to: None })
            .collect(),
        addons: vec![],
        shares,
        charges: joining.iter().filter(|f| !f.left_out).map(charge).collect(),
        free: vec![],
    };
    let first = harbor_core::membership::owed(&life, starts_on, starts_on, 1).into_iter().next();
    let rules = super::rules::Rules::load(db, ask.plan_id, ask.club_id, &terms.currency, today, today).await?;
    let next = ahead::of(db, &Known { membership_id: id, version: 1, billed_through: None, life: life.clone() }).await?.next;
    let quote = Quote {
        plan: terms.plan.clone(),
        cadence: terms.cadence.text().into(),
        starts_on,
        currency: terms.currency.clone(),
        price_minor: amount_minor,
        plan_price: list,
        joining_fee: joining,
        first_minor: first.as_ref().map_or(0, |f| f.total()),
        first_until: first.as_ref().map(|f| f.to).filter(|t| *t < NaiveDate::MAX),
        company_minor: first.as_ref().map_or(0, |f| f.lines.iter().map(|l| l.company_minor).sum()),
        company: life.shares.first().map(|s| s.company.clone()),
        outlook: outlook(&life, starts_on, next),
        commitment_ends_on: commitment,
        notice_days: terms.notice_days,
        cool_off_until: today + chrono::Duration::days(rules.leaving().cooling_days),
        warnings,
    };
    Ok(Ready { life, account_id, today, quote })
}

/// Asks the club's current system for it, when that one still decides.
async fn pass_on(tx: &mut PgConnection, caller: &Caller, ask: &NewMembership, q: &Quote) -> Result<Option<Command>> {
    let Some(link) = connected::members::passed_on(tx, ask.club_id, Some(ask.payer_id)).await? else { return Ok(None) };
    connected::members::join(tx, &link, ask, q.price_minor, q.starts_on, &q.currency, &caller.actor()).await.map(Some)
}

/// See what a membership would cost and mean. Nothing is saved.
#[utoipa::path(post, path = "/v1/memberships/preview", operation_id = "previewMembership", tag = "Memberships", request_body = NewMembership,
    responses((status = 200, body = Quote), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, body: Sent<NewMembership>) -> Result<Json<Quote>> {
    caller.need_any(&["memberships.read"])?;
    let Json(body) = body?;
    caller.need_at("memberships.read", body.club_id)?;
    let mut tx = app.pool.begin().await?;
    let ready = prepare(&mut tx, &caller, "memberships.read", &body, NOT_SOLD).await?;
    pass_on(&mut tx, &caller, &body, &ready.quote).await?;
    Ok(Json(ready.quote))
}

#[derive(Serialize, ToSchema)]
pub struct Joined {
    pub id: Uuid,
    pub version: i32,
    pub state: String,
    pub starts_on: NaiveDate,
}

/// Sell a membership. A price other than the plan's own needs `memberships.write` as well. Only a person can.
#[utoipa::path(post, path = "/v1/memberships", operation_id = "joinMembership", tag = "Memberships", request_body = NewMembership,
    responses((status = 201, body = Joined), (status = 202, description = "The club's current system was asked, and its answer is not here yet", body = SentRequest),
        (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn join(State(app): State<App>, caller: Caller, headers: HeaderMap, body: Sent<NewMembership>) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&[SELL])?;
    let Json(mut body) = body?;
    caller.need_at(SELL, body.club_id)?;
    body.reason = reason(&body.reason)?;
    let mut change = reply::begin!(&app, &caller, &headers, &body, "POST /v1/memberships");
    let tx = &mut change.tx;
    let id = Uuid::now_v7();
    let ready = prepare(tx, &caller, SELL, &body, id).await?;
    if body.price.as_ref().is_some_and(|p| p.price_minor != ready.quote.plan_price.price_minor || p.price_reason != "list_price") {
        caller.need_at(WRITE, body.club_id)?;
    }
    if body.price.is_none() {
        ready.quote.plan_price.was_shown(body.shown.as_ref())?;
    }
    if let Some(asked) = pass_on(tx, &caller, &body, &ready.quote).await? {
        return reply::finish(&app, change, &[asked]).await;
    }
    if let Some(fee) = ready.quote.joining_fee.as_ref().filter(|f| !f.left_out) {
        fee.was_shown(body.shown_joining_fee)?;
    }
    let (life, actor) = (ready.life, caller.actor());
    let state = life.state_on(ready.today).text();
    sqlx::query("INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on, commitment_ends_on, version) VALUES ($1, $2, $3, $4, $5, $6, $7, 0)")
        .bind(id)
        .bind(ready.account_id)
        .bind(body.plan_id)
        .bind(body.club_id)
        .bind(state)
        .bind(life.starts_on)
        .bind(life.commitment_ends_on)
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO memberships.membership_start (membership_id, how, life, reason, made_by, made_at) VALUES ($1, 'joined', $2, $3, $4, $5)")
        .bind(id)
        .bind(Stored(&life))
        .bind(&body.reason)
        .bind(&actor)
        .bind(Utc::now())
        .execute(&mut **tx)
        .await?;
    let built = Built { life, idle: vec![] };
    let version = store::write(tx, id, &built.life, None, ready.today).await?;
    let q = &ready.quote;
    let left_out = q.joining_fee.as_ref().zip(body.leave_out_joining_fee.as_deref());
    let says = left_out
        .map(|(f, why)| format!("Without the joining fee of {} {}: {}", harbor_core::money::format(f.amount_minor, &f.currency), f.currency, why.trim()));
    let mut after = json!({ "state": state, "plan": q.plan, "price_minor": q.price_minor, "currency": q.currency, "on": q.starts_on, "reason": body.reason,
        "joining_fee_minor": q.joining_fee.as_ref().filter(|f| !f.left_out).map(|f| f.amount_minor), "says": says });
    if built.life.prices.iter().any(|p| !p.versions.is_empty()) {
        after["price_versions"] = json!(q.plan_price.versions);
    }
    audit(tx, &actor, "membership.joined", ("membership", id), Some(body.holder_id), None, Some(after)).await?;
    let data = json!({ "account_id": ready.account_id, "plan_id": body.plan_id, "club_id": body.club_id, "starts_on": q.starts_on, "state": state });
    event(tx, &actor, "membership.joined", ("membership", id), version, data).await?;
    let answer = Answer::new(StatusCode::CREATED, version, &Joined { id, version, state: state.into(), starts_on: q.starts_on })?;
    change.finish(&app, answer).await
}
