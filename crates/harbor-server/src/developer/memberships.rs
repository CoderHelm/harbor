//! A member's memberships: seeing them, joining, and the changes the plan lets them make alone.

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::billed::at_home;
use super::door::{Member, home, refuse};
use super::me::{acts_for, back_to, begun, may};
use super::parts::{Asker, ChangeAsk, ChangeEffect, ChangeOptions, JoinAsk, JoinQuote, JoinedPlan, Money, Page, Shared};
use super::public::club_today;
use super::waiting;
use crate::app::App;
use crate::billing::ahead;
use crate::change::{self, Answer, Begin};
use crate::error::{Error, Problem, Result};
use crate::memberships::effect::ExpectedPart;
use crate::memberships::known;

/// A membership the member pays for, or that covers them or a child of theirs.
#[derive(Serialize, ToSchema)]
pub struct MyMembership {
    pub id: Uuid,
    #[schema(example = "Family")]
    pub plan: String,
    pub club_id: Uuid,
    pub club: String,
    /// `pending`, `active`, `frozen` or `ended`. `waiting` for one that was bought here and whose first payment has not arrived: it has
    /// not begun, and joining the same plan again leads back to its page to pay.
    pub state: String,
    pub starts_on: NaiveDate,
    pub ends_on: Option<NaiveDate>,
    /// A freeze that is on now or still to come.
    pub freeze: Option<MyFreeze>,
    /// The first names of the people it covers, for the member who pays. Otherwise only the member's own and their children's.
    pub covers: Vec<String>,
    /// Whether this member pays for it, and so may change it.
    pub pays: bool,
    /// What a period costs. Only for the member who pays.
    pub price: Option<Money>,
    /// `once`, `monthly` or `yearly`.
    pub billing_cadence: String,
    /// Only for the member who pays.
    pub commitment_ends_on: Option<NaiveDate>,
    pub notice_days: Option<i32>,
    /// Only for one that is `waiting`: `to_pay`, `on_its_way`, or `closing` while its page to pay is being closed. `refused` for one
    /// that `ended` before it began, because the bank refused a payment that was on its way.
    pub payment: Option<String>,
    /// Why the bank refused it, in words for the member.
    #[schema(example = "There was not enough money in the account.")]
    pub refused: Option<String>,
    /// While that page is being closed: when something else can be chosen. Null until the provider has said that it is closed.
    pub choose_at: Option<DateTime<Utc>>,
    /// What the next bill takes for it, by how it stands today. Only for the member who pays. Null when nothing more is billed.
    pub next_payment: Option<NextPayment>,
}

#[derive(Serialize, ToSchema)]
pub struct NextPayment {
    /// The first day it can be taken. Today for days that have begun and are not billed yet: they come with the club's next bill.
    pub on: NaiveDate,
    /// With tax, less the credit there is.
    pub amount: Money,
    /// What it is made of, one row for each month or year of a plan and an extra. When a month was not billed in its time, the
    /// next bill takes it too. The rows come to the amount.
    pub parts: Vec<NextPart>,
}

#[derive(Serialize, ToSchema)]
pub struct NextPart {
    pub what: String,
    /// The days it is for. Null for tax, credit and what is owed once.
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    /// Below zero for what is taken off.
    pub amount: Money,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct MyFreeze {
    pub starts_on: NaiveDate,
    /// The last day. Null when it has no end yet.
    pub ends_on: Option<NaiveDate>,
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    plan: String,
    club_id: Uuid,
    club: String,
    state: String,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    pays: bool,
    amount_minor: i64,
    currency: String,
    billing_cadence: String,
    commitment_ends_on: Option<NaiveDate>,
    notice_days: Option<i32>,
}

/// The member's memberships, and those that cover their children.
#[utoipa::path(get, path = "/v1/me/memberships", operation_id = "listMyMemberships", tag = "Me", responses((status = 200, body = [MyMembership]), (status = 401, body = Problem)))]
pub async fn list(State(app): State<App>, me: Member) -> Result<Json<Vec<MyMembership>>> {
    me.asks("membership")?;
    let mut db = app.pool.acquire().await?;
    let people = acts_for(&mut db, &me, "view").await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT m.id, pl.name AS plan, m.club_id, c.name AS club, m.state, m.starts_on, m.ends_on, a.person_id = $1 AS pays, a.currency::text AS currency, pl.billing_cadence,
           coalesce((SELECT sum(l.amount_minor) FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.starts_on <= greatest(m.starts_on, platform.today(m.club_id))
             AND (l.ends_on IS NULL OR l.ends_on >= platform.today(m.club_id))), 0)::bigint AS amount_minor, m.commitment_ends_on, pl.notice_days
         FROM memberships.membership m JOIN catalog.plan pl ON pl.id = m.plan_id JOIN platform.club c ON c.id = m.club_id JOIN billing.account a ON a.id = m.account_id
         WHERE a.person_id = $1 OR EXISTS (SELECT 1 FROM memberships.membership_person mp WHERE mp.membership_id = m.id AND mp.person_id = ANY($2) AND (mp.ends_on IS NULL OR mp.ends_on >= platform.today(m.club_id)))
         ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id",
    )
    .bind(me.id)
    .bind(&people)
    .fetch_all(&mut *db)
    .await?;
    let bought = waiting::of_person(&mut db, me.id, None).await?;
    let mut all = Vec::with_capacity(rows.len() + 1);
    for w in bought.into_iter().filter(|w| w.payer_id == me.id) {
        let stage = waiting::stage_of(&mut db, w.id).await?;
        all.push(MyMembership {
            id: w.id,
            plan: w.plan,
            club_id: w.club_id,
            club: w.club,
            state: "waiting".into(),
            starts_on: w.starts_on,
            ends_on: None,
            freeze: None,
            covers: w.covers,
            pays: true,
            price: Some(Money { amount_minor: w.price_minor, currency: w.currency }),
            billing_cadence: w.billing_cadence,
            commitment_ends_on: None,
            notice_days: None,
            payment: Some(stage.payment.into()),
            refused: None,
            choose_at: stage.choose_at,
            next_payment: None,
        });
    }
    for w in waiting::refused_lately(&mut db, me.id).await? {
        let refused = waiting::why_refused(&mut db, w.id).await?.map(Into::into);
        all.push(MyMembership {
            id: w.id,
            plan: w.plan,
            club_id: w.club_id,
            club: w.club,
            state: "ended".into(),
            starts_on: w.starts_on,
            ends_on: None,
            freeze: None,
            covers: w.covers,
            pays: true,
            price: Some(Money { amount_minor: w.price_minor, currency: w.currency }),
            billing_cadence: w.billing_cadence,
            commitment_ends_on: None,
            notice_days: None,
            payment: Some("refused".into()),
            refused,
            choose_at: None,
            next_payment: None,
        });
    }
    // Members keep the terms they bought, whatever the plan says by now.
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let mut bought: HashMap<Uuid, _> = known(&mut db, &ids).await?.into_iter().map(|k| (k.membership_id, k)).collect();
    for mut r in rows {
        let today = crate::db::today(&mut db, Some(r.club_id)).await?;
        let mut next_payment = None;
        if let Some(k) = bought.remove(&r.id) {
            if r.pays && r.state != "ended" {
                let next = Box::pin(ahead::of(&mut db, &k)).await?.next.filter(|n| n.amount_minor > 0);
                let money = |amount_minor| Money { amount_minor, currency: r.currency.clone() };
                let part = |p: ExpectedPart| NextPart { what: p.text, from: p.from, to: p.to, amount: money(p.amount_minor) };
                next_payment = next.map(|n| NextPayment { on: n.on, amount: money(n.amount_minor), parts: n.parts.into_iter().map(part).collect() });
            }
            let term = k.life.term_on(today);
            (r.billing_cadence, r.notice_days) = (term.cadence.text().into(), i32::try_from(term.notice_days).ok());
            r.plan.clone_from(&term.plan);
        }
        let freeze = sqlx::query_as("SELECT starts_on, ends_on FROM memberships.membership_freeze WHERE membership_id = $1 AND (ends_on IS NULL OR ends_on >= $2) ORDER BY starts_on LIMIT 1")
            .bind(r.id)
            .bind(today)
            .fetch_optional(&mut *db)
            .await?;
        let covers = sqlx::query_scalar(
            "SELECT p.first_name FROM memberships.membership_person mp JOIN people.person p ON p.id = mp.person_id
             WHERE mp.membership_id = $1 AND (mp.ends_on IS NULL OR mp.ends_on >= $4) AND ($2 OR p.id = ANY($3)) ORDER BY mp.role DESC, p.birth_date, p.id",
        )
        .bind(r.id)
        .bind(r.pays)
        .bind(&people)
        .bind(today)
        .fetch_all(&mut *db)
        .await?;
        all.push(MyMembership {
            id: r.id,
            plan: r.plan,
            club_id: r.club_id,
            club: r.club,
            state: r.state,
            starts_on: r.starts_on,
            ends_on: r.ends_on,
            freeze,
            covers,
            pays: r.pays,
            price: r.pays.then_some(Money { amount_minor: r.amount_minor, currency: r.currency }),
            billing_cadence: r.billing_cadence,
            commitment_ends_on: r.commitment_ends_on.filter(|_| r.pays),
            notice_days: r.notice_days.filter(|_| r.pays),
            payment: None,
            refused: None,
            choose_at: None,
            next_payment,
        });
    }
    Ok(Json(all))
}

/// Only the member who pays may change a membership. For anybody else there is no such membership.
async fn mine(db: &mut PgConnection, me: &Member, id: Uuid) -> Result<()> {
    let pays: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = $1 AND a.person_id = $2 AND m.state <> 'ended')",
    )
    .bind(id)
    .bind(me.id)
    .fetch_one(db)
    .await?;
    if pays { Ok(()) } else { Err(Error::not_found("membership")) }
}

// -------------------------------------------------------------------- joining

/// Joining, and where to come back to after paying.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct NewJoin {
    #[serde(flatten)]
    pub ask: JoinAsk,
    /// A page of one of the app's allowed origins, or one of its redirect addresses.
    #[schema(example = "https://www.example.com/account")]
    pub return_url: String,
}

async fn may_join(db: &mut PgConnection, me: &Member, ask: &JoinAsk) -> Result<()> {
    if !me.site.may_join {
        return Err(refuse(403, "join_closed", "People cannot join through this app."));
    }
    let (_, today) = club_today(db, &me.site, ask.club_id).await?;
    if ask.starts_on.is_some_and(|d| d < today) {
        return Err(Error::invalid("starts_on", "Choose today or a later day."));
    }
    for child in &ask.children {
        may(db, me, *child, "pay_for").await?;
    }
    Ok(())
}

/// See what joining would cost and mean. Nothing is saved.
#[utoipa::path(post, path = "/v1/me/memberships/quote", operation_id = "quoteMembership", tag = "Me", request_body = JoinAsk,
    responses((status = 200, body = JoinQuote), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem)))]
pub async fn quote(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Json(body): Json<JoinAsk>) -> Result<Json<JoinQuote>> {
    me.asks("membership")?;
    // Dropped at the end, so nothing a quote touches stays.
    let mut tx = app.pool.begin().await?;
    may_join(&mut tx, &me, &body).await?;
    let actor = me.actor();
    Ok(Json(parts.quote(&mut tx, Asker { person: me.id, actor: &actor, harbor: app.address.as_deref() }, &body).await?))
}

/// Join. When there is something to pay, send the member to `pay_url`. The membership begins when that payment has arrived, and
/// until then its `state` is `waiting`. When the page is over without a payment, it is taken back and nothing is owed.
#[utoipa::path(post, path = "/v1/me/memberships", operation_id = "joinPlan", tag = "Me", request_body = NewJoin,
    responses((status = 201, body = JoinedPlan), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn join(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, headers: HeaderMap, Json(body): Json<NewJoin>) -> Result<Answer> {
    me.asks("membership")?;
    back_to(&me, &body.return_url)?;
    may_join(&mut *app.pool.acquire().await?, &me, &body.ask).await?;
    let mut change = match change::begin_for(&app, me.key(), &headers, &body, "POST /v1/me/memberships").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return waiting::again(&app, &me, &headers, answer, "pay_url").await,
    };
    let tx = &mut change.tx;
    may_join(tx, &me, &body.ask).await?;
    let (actor, harbor) = (me.actor(), home(&app, &headers));
    let made = parts.join(tx, Asker { person: me.id, actor: &actor, harbor: harbor.as_deref() }, &body.ask, &body.return_url).await?;
    change.finish(&app, waiting::kept(Answer::unversioned(StatusCode::CREATED, &made)?, "pay_url", made.pay_url.as_ref(), made.link)).await
}

/// Where to go on.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct GoOn {
    /// Where to come back to after paying, on one of the app's origins.
    #[schema(example = "https://www.example.com/account")]
    pub return_url: String,
}

/// Go on paying for a membership that is `waiting`. Send the member to `url`.
#[utoipa::path(post, path = "/v1/me/memberships/{id}/payment-page", operation_id = "goOnPaying", tag = "Me", params(("id" = Uuid, Path)), request_body = GoOn,
    responses((status = 201, body = Page), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn go_on(State(app): State<App>, me: Member, Path(id): Path<Uuid>, headers: HeaderMap, Json(body): Json<GoOn>) -> Result<Answer> {
    me.asks("membership")?;
    back_to(&me, &body.return_url)?;
    let mut change = match change::begin_for(&app, me.key(), &headers, &body, &format!("POST /v1/me/memberships/{id}/payment-page")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return waiting::again(&app, &me, &headers, answer, "url").await,
    };
    let harbor = home(&app, &headers);
    let page = waiting::go_on(&mut change.tx, me.id, id, at_home(harbor.as_deref())?, &body.return_url).await?;
    change.finish(&app, waiting::kept(Answer::unversioned(StatusCode::CREATED, &page)?, "url", Some(&page.url), page.link)).await
}

#[derive(Serialize, ToSchema)]
pub struct GivenUp {
    /// `ended`: something else can be chosen now. `closing`: the page to pay is being closed, which takes about half an hour, so that
    /// nobody pays twice. It is `ended` after that.
    pub state: String,
    /// While it is `closing`: when something else can be chosen. Null until the provider has said that the page is closed.
    pub choose_at: Option<DateTime<Utc>>,
}

/// Give up a membership that is `waiting`, to choose something else. It is refused with `on_its_way` while a payment is on its way.
#[utoipa::path(delete, path = "/v1/me/memberships/{id}/payment-page", operation_id = "giveUpPaying", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = GivenUp), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn give_up(State(app): State<App>, me: Member, Path(id): Path<Uuid>) -> Result<Json<GivenUp>> {
    me.asks("membership")?;
    let (state, choose_at) = waiting::give_up(&app, me.id, &me.actor(), id).await?;
    Ok(Json(GivenUp { state: state.into(), choose_at }))
}

// -------------------------------------------------------------------- changing

/// What the member may change about a membership by themselves. The plan decides.
#[utoipa::path(get, path = "/v1/me/memberships/{id}/options", operation_id = "readMembershipOptions", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = ChangeOptions), (status = 404, body = Problem)))]
pub async fn options(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Path(id): Path<Uuid>) -> Result<Json<ChangeOptions>> {
    me.asks("membership")?;
    let mut db = app.pool.acquire().await?;
    mine(&mut db, &me, id).await?;
    Ok(Json(parts.options(&mut db, id).await?))
}

/// See what a freeze or a cancellation does. Nothing is saved.
#[utoipa::path(post, path = "/v1/me/memberships/{id}/changes/preview", operation_id = "previewMyChange", tag = "Me", params(("id" = Uuid, Path)), request_body = ChangeAsk,
    responses((status = 200, body = ChangeEffect), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn preview(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    Path(id): Path<Uuid>,
    Json(body): Json<ChangeAsk>,
) -> Result<Json<ChangeEffect>> {
    me.asks("membership")?;
    let mut tx = app.pool.begin().await?;
    mine(&mut tx, &me, id).await?;
    Ok(Json(parts.preview_change(&mut tx, id, &body).await?))
}

/// Freeze or cancel, where the plan allows it.
#[utoipa::path(post, path = "/v1/me/memberships/{id}/changes", operation_id = "changeMyMembership", tag = "Me", params(("id" = Uuid, Path)), request_body = ChangeAsk,
    responses((status = 201, body = ChangeEffect), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn change(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ChangeAsk>,
) -> Result<Answer> {
    me.asks("membership")?;
    let mut change = begun!(app, me, headers, &body, &format!("POST /v1/me/memberships/{id}/changes"));
    let tx = &mut change.tx;
    mine(tx, &me, id).await?;
    let actor = me.actor();
    let effect = parts.change(tx, Asker { person: me.id, actor: &actor, harbor: app.address.as_deref() }, id, &body).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &effect)?).await
}
