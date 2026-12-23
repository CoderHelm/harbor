//! Selling a membership.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use chrono::{Months, NaiveDate, Utc};
use harbor_core::membership::{Built, Cover, Life, Price, Share, Term, What};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json as Stored;
use utoipa::ToSchema;
use uuid::Uuid;

use super::changes::{SetPrice, account, agreement, by_hand, named, person_name, reason};
use super::effect::{Outlook, outlook};
use super::{Known, store, terms};
use crate::app::App;
use crate::auth::Caller;
use crate::billing::ahead;
use crate::billing::elsewhere::{self, Payer};
use crate::change::{self, Answer, Begin, audit, event};
use crate::error::{Error, Problem, Result};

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
    /// Why they join, or how they found the club. Needed to save.
    #[serde(default)]
    pub reason: String,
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
    /// The plan's own price, to see a price set by hand against.
    pub list_minor: Option<i64>,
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

pub(crate) struct Ready {
    life: Life,
    pub(crate) account_id: Uuid,
    today: NaiveDate,
    pub(crate) quote: Quote,
}

impl Ready {
    /// Holds on to a price somebody was shown before.
    pub(crate) fn keep_price(&mut self, minor: i64) {
        self.life.prices.iter_mut().for_each(|p| p.amount_minor = minor);
        self.quote.price_minor = minor;
    }
}

async fn prepare(db: &mut PgConnection, caller: &Caller, ask: &NewMembership) -> Result<Ready> {
    named(db, caller, "holder_id", ask.holder_id).await?;
    named(db, caller, "payer_id", ask.payer_id).await?;
    for p in &ask.covers {
        named(db, caller, "covers", *p).await?;
    }
    ready(db, ask).await
}

/// Works it out for people who are known to be the caller's to name.
pub(crate) async fn ready(db: &mut PgConnection, ask: &NewMembership) -> Result<Ready> {
    let today = store::club_today(db, ask.club_id).await?;
    let starts_on = ask.starts_on.unwrap_or(today);
    if starts_on < today {
        return Err(Error::invalid("starts_on", "Choose today or a later day."));
    }
    if starts_on > today + Months::new(24) {
        return Err(Error::invalid("starts_on", "Choose a day within the next two years."));
    }
    let terms = terms::of(db, ask.plan_id, ask.club_id, starts_on).await?;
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
        let blocked: Option<(String,)> = sqlx::query_as(
            "SELECT reason FROM people.block WHERE person_id = $1 AND 'buy' = ANY(scope) AND lifted_at IS NULL AND (club_id IS NULL OR club_id = $2)
               AND starts_on <= $3 AND (ends_on IS NULL OR ends_on >= $3) LIMIT 1",
        )
        .bind(p)
        .bind(ask.club_id)
        .bind(today)
        .fetch_optional(&mut *db)
        .await?;
        if let Some((why,)) = blocked {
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
    person_name(db, ask.payer_id, "payer_id").await?;
    let account_id = account(db, ask.payer_id, ask.club_id, &terms.currency).await?;
    let (pays,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = $1 AND is_default)")
        .bind(account_id)
        .fetch_one(&mut *db)
        .await?;
    let (amount_minor, why, note, approved_by) = match &ask.price {
        Some(p) if Some(p.price_minor) != terms.price_minor || p.price_reason != "list_price" => {
            by_hand(db, p).await?;
            (p.price_minor, p.price_reason.clone(), Some(ask.reason.trim().to_string()), p.approved_by)
        }
        _ => {
            let list = terms.price_minor.ok_or_else(|| Error::invalid("price_minor", "Nobody has set a price for this plan yet. Enter one."))?;
            (list, "list_price".into(), None, None)
        }
    };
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
        prices: vec![Price { from: starts_on, to: None, amount_minor, reason: why, note, approved_by }],
        extras: vec![],
        freezes: vec![],
        people: everyone
            .iter()
            .map(|p| Cover { person_id: *p, role: if *p == ask.holder_id { "holder" } else { "covered" }.into(), from: starts_on, to: None })
            .collect(),
        addons: vec![],
        shares,
        charges: vec![],
        free: vec![],
    };
    let first = harbor_core::membership::owed(&life, starts_on, starts_on, 1).into_iter().next();
    let next = ahead::of(db, &Known { membership_id: Uuid::nil(), version: 1, billed_through: None, life: life.clone() }).await?.next;
    let quote = Quote {
        plan: terms.plan.clone(),
        cadence: terms.cadence.text().into(),
        starts_on,
        currency: terms.currency.clone(),
        price_minor: amount_minor,
        list_minor: terms.price_minor,
        first_minor: first.as_ref().map_or(0, |f| f.total()),
        first_until: first.as_ref().map(|f| f.to).filter(|t| *t < NaiveDate::MAX),
        company_minor: first.as_ref().map_or(0, |f| f.lines.iter().map(|l| l.company_minor).sum()),
        company: life.shares.first().map(|s| s.company.clone()),
        outlook: outlook(&life, starts_on, next),
        commitment_ends_on: commitment,
        notice_days: terms.notice_days,
        cool_off_until: today + chrono::Duration::days(terms.cool_off_days),
        warnings,
    };
    Ok(Ready { life, account_id, today, quote })
}

/// See what a membership would cost and mean. Nothing is saved.
#[utoipa::path(post, path = "/v1/memberships/preview", operation_id = "previewMembership", tag = "Memberships", request_body = NewMembership,
    responses((status = 200, body = Quote), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn preview(State(app): State<App>, caller: Caller, Json(body): Json<NewMembership>) -> Result<Json<Quote>> {
    caller.need_at("memberships.write", body.club_id)?;
    let mut tx = app.pool.begin().await?;
    Ok(Json(prepare(&mut tx, &caller, &body).await?.quote))
}

async fn pays_for(db: &mut PgConnection, payer: Uuid, holder: Uuid) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN memberships.membership_person mp ON mp.membership_id = m.id
               WHERE a.person_id = $1 AND mp.person_id = $2 AND m.state <> 'ended' AND (m.ends_on IS NULL OR m.ends_on >= current_date)
                 AND (mp.ends_on IS NULL OR mp.ends_on >= current_date))";
    Ok(sqlx::query_scalar(sql).bind(payer).bind(holder).fetch_one(db).await?)
}

#[derive(Serialize, ToSchema)]
pub struct Joined {
    pub id: Uuid,
    pub version: i32,
    pub state: String,
    pub starts_on: NaiveDate,
}

/// Sell a membership. A key can name somebody else as the payer only when they pay for a membership of the holder already.
#[utoipa::path(post, path = "/v1/memberships", operation_id = "joinMembership", tag = "Memberships", request_body = NewMembership,
    responses((status = 201, body = Joined), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn join(State(app): State<App>, caller: Caller, headers: HeaderMap, Json(mut body): Json<NewMembership>) -> Result<Answer> {
    caller.need_at("memberships.write", body.club_id)?;
    body.reason = reason(&body.reason)?;
    let mut change = match change::begin(&app, &caller, &headers, &body, "POST /v1/memberships").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    let ready = prepare(tx, &caller, &body).await?;
    if caller.person().is_err() && body.payer_id != body.holder_id && !pays_for(tx, body.payer_id, body.holder_id).await? {
        return Err(Error::forbidden("They do not pay for this person yet, so a person has to decide it. A key cannot."));
    }
    let joined = save(tx, &caller.actor(), Uuid::now_v7(), ready, &body).await?;
    let answer = Answer::new(StatusCode::CREATED, joined.version, &joined)?;
    change.finish(&app, answer).await
}

pub(crate) async fn save(tx: &mut PgConnection, actor: &Value, id: Uuid, ready: Ready, body: &NewMembership) -> Result<Joined> {
    let life = ready.life;
    let state = life.state_on(ready.today).text();
    sqlx::query("INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on, commitment_ends_on, version) VALUES ($1, $2, $3, $4, $5, $6, $7, 0)")
        .bind(id)
        .bind(ready.account_id)
        .bind(body.plan_id)
        .bind(body.club_id)
        .bind(state)
        .bind(life.starts_on)
        .bind(life.commitment_ends_on)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO memberships.membership_start (membership_id, how, life, reason, made_by, made_at) VALUES ($1, 'joined', $2, $3, $4, $5)")
        .bind(id)
        .bind(Stored(&life))
        .bind(&body.reason)
        .bind(actor)
        .bind(Utc::now())
        .execute(&mut *tx)
        .await?;
    let built = Built { life, idle: vec![] };
    let version = store::write(tx, id, &built.life, None, ready.today).await?;
    let q = &ready.quote;
    let after = json!({ "state": state, "plan": q.plan, "price_minor": q.price_minor, "currency": q.currency, "on": q.starts_on, "reason": body.reason });
    audit(tx, actor, "membership.joined", ("membership", id), Some(body.holder_id), None, Some(after)).await?;
    let data = json!({ "account_id": ready.account_id, "plan_id": body.plan_id, "club_id": body.club_id, "starts_on": q.starts_on, "state": state });
    event(tx, actor, "membership.joined", ("membership", id), version, data).await?;
    Ok(Joined { id, version, state: state.into(), starts_on: q.starts_on })
}
