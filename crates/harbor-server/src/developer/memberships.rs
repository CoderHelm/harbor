//! A member's memberships: seeing them, joining, and the changes the plan lets them make alone.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::door::{Member, refuse};
use super::me::{acts_for, back_to, begun, may};
use super::parts::{AgreedChange, Asker, ChangeAsk, ChangeEffect, ChangeOptions, JoinAsk, JoinQuote, JoinedPlan, Money, Shared};
use super::public::club_today;
use crate::app::App;
use crate::billing::ahead;
use crate::change::{self, Answer, Begin};
use crate::connected::mine::{self as asked, MyRequest};
use crate::error::{Error, Problem, Result};
use crate::memberships::{self, Known};

/// A membership the member pays for, or that covers them or a child of theirs.
#[derive(Serialize, ToSchema)]
pub struct MyMembership {
    pub id: Uuid,
    #[schema(example = "Family")]
    pub plan: String,
    pub club_id: Uuid,
    pub club: String,
    /// `pending`, `active`, `frozen` or `ended`.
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
    /// The next bill there will be for it, as it stands today. Only for the member who pays. Null when nothing more is to come, and where another system bills it.
    pub next_payment: Option<NextPayment>,
}

#[derive(Serialize, ToSchema)]
pub struct NextPayment {
    /// The first day it is for, at the club. A card can be charged on another day.
    pub on: NaiveDate,
    /// With tax, and with credit taken off.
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
    billed_here: bool,
    amount_minor: i64,
    currency: String,
    billing_cadence: String,
    commitment_ends_on: Option<NaiveDate>,
}

/// The member's memberships, and those that cover their children.
#[utoipa::path(get, path = "/v1/me/memberships", operation_id = "listMyMemberships", tag = "Me", responses((status = 200, body = [MyMembership]), (status = 401, body = Problem)))]
pub async fn list(State(app): State<App>, me: Member) -> Result<Json<Vec<MyMembership>>> {
    me.asks("membership")?;
    let mut db = app.pool.acquire().await?;
    let people = acts_for(&mut db, &me, "view").await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT m.id, pl.name AS plan, m.club_id, c.name AS club, m.state, m.starts_on, m.ends_on, a.person_id = $1 AS pays, platform.billed_by_harbor(m.club_id, a.person_id) AS billed_here, a.currency::text AS currency, pl.billing_cadence,
           coalesce((SELECT x.amount_minor FROM memberships.price_on(m.id, platform.today(m.club_id)) x), 0) AS amount_minor, m.commitment_ends_on
         FROM memberships.membership m JOIN catalog.plan pl ON pl.id = m.plan_id JOIN platform.club c ON c.id = m.club_id JOIN billing.account a ON a.id = m.account_id
         WHERE a.person_id = $1 OR EXISTS (SELECT 1 FROM memberships.membership_person mp WHERE mp.membership_id = m.id AND mp.person_id = ANY($2) AND (mp.ends_on IS NULL OR mp.ends_on >= platform.today(m.club_id)))
         ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id",
    )
    .bind(me.id)
    .bind(&people)
    .fetch_all(&mut *db)
    .await?;
    // What they signed, which may differ from the plan as it is sold today.
    let ids: Vec<Uuid> = rows.iter().filter(|r| r.pays).map(|r| r.id).collect();
    let known: HashMap<Uuid, Known> = memberships::known(&mut db, &ids).await?.into_iter().map(|k| (k.membership_id, k)).collect();
    let mut all = Vec::with_capacity(rows.len());
    for r in rows {
        let today = crate::db::today(&mut db, Some(r.club_id)).await?;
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
        let next_payment = match known.get(&r.id).filter(|_| r.state != "ended" && r.billed_here) {
            Some(k) => ahead::of(&mut db, k).await?.next.filter(|p| p.amount_minor > 0),
            None => None,
        }
        .map(|p| NextPayment { on: p.on, amount: Money { amount_minor: p.amount_minor, currency: r.currency.clone() } });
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
            notice_days: known.get(&r.id).map(|k| k.life.term_on(today).notice_days as i32).filter(|n| *n > 0),
            next_payment,
        });
    }
    Ok(Json(all))
}

/// Only the member who pays may change a membership. For anybody else there is no such membership.
pub(super) async fn mine(db: &mut PgConnection, me: &Member, id: Uuid) -> Result<()> {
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
    asked::sold_here(db, ask.club_id, me.id).await?;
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
    Ok(Json(parts.quote(&mut tx, me.id, &body).await?))
}

/// Join. When there is something to pay, send the member to `pay_url`.
#[utoipa::path(post, path = "/v1/me/memberships", operation_id = "joinPlan", tag = "Me", request_body = NewJoin,
    responses((status = 201, body = JoinedPlan), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn join(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, headers: HeaderMap, Json(body): Json<NewJoin>) -> Result<Answer> {
    me.asks("membership")?;
    back_to(&me, &body.return_url)?;
    me.sure(&app).await?;
    may_join(&mut *app.pool.acquire().await?, &me, &body.ask).await?;
    let mut change = begun!(app, me, headers, &body, "POST /v1/me/memberships");
    let tx = &mut change.tx;
    may_join(tx, &me, &body.ask).await?;
    let actor = me.actor();
    let made = parts.join(tx, Asker { person: me.id, actor: &actor }, &body.ask, &body.return_url).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

// -------------------------------------------------------------------- changing

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OnDay {
    /// The day a freeze or another plan would begin. Limits and prices are given for it. Leave out for the first possible day.
    pub on: Option<NaiveDate>,
}

/// `Ada`, `Ada and Ben`, or `Ada, Ben and Kai`.
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [all @ .., last] => format!("{} and {last}", all.join(", ")),
    }
}

/// What becomes of the classes that are booked in the time of a freeze: the booking stays, and the door does not open for it. The
/// classes of another adult are theirs to know, so those are not counted or named.
async fn also(db: &mut PgConnection, me: &Member, id: Uuid, ask: &ChangeAsk, effect: &mut ChangeEffect) -> Result<()> {
    let ChangeAsk::Freeze { from, until, .. } = ask else { return Ok(()) };
    let on_it: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT p.id, p.first_name FROM memberships.membership_person mp JOIN people.person p ON p.id = mp.person_id
         WHERE mp.membership_id = $1 AND mp.starts_on <= $3 AND (mp.ends_on IS NULL OR mp.ends_on >= $2) GROUP BY p.id ORDER BY p.id <> $4, p.birth_date NULLS LAST, p.id",
    )
    .bind(id)
    .bind(from)
    .bind(until)
    .bind(me.id)
    .fetch_all(&mut *db)
    .await?;
    let own = acts_for(db, me, "book_for").await?;
    let theirs: Vec<Uuid> = on_it.iter().map(|p| p.0).filter(|p| own.contains(p)).collect();
    // A pack, or another membership that is good on the day, still covers the class.
    let booked: Vec<(String, Uuid, String, NaiveDate)> = sqlx::query_as(
        "SELECT coalesce(s.title, a.name), p.id, p.first_name, s.on_date FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
           JOIN bookings.activity a ON a.id = s.activity_id JOIN people.person p ON p.id = b.person_id
         WHERE b.person_id = ANY($2) AND b.state = 'booked' AND b.covered_by = 'membership' AND s.state = 'published' AND s.ends_at > now() AND s.on_date BETWEEN $3 AND $4
           AND NOT EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
             WHERE mp.person_id = b.person_id AND m.id <> $1 AND m.state IN ('active', 'pending', 'frozen') AND greatest(m.starts_on, mp.starts_on) <= s.on_date
               AND coalesce(least(m.ends_on, mp.ends_on), s.on_date) >= s.on_date
               AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND f.starts_on <= s.on_date AND coalesce(f.ends_on, s.on_date) >= s.on_date))
         ORDER BY s.starts_at, b.id",
    )
    .bind(id)
    .bind(&theirs)
    .bind(from)
    .bind(until)
    .fetch_all(&mut *db)
    .await?;
    let named: Vec<String> = booked
        .iter()
        .map(|(class, person, name, on)| if *person == me.id { format!("{class} on {on}") } else { format!("{class} for {name} on {on}") })
        .collect();
    const STAYS: &str = "stays booked, but the membership does not open the door for it. To give the place to somebody else, cancel it.";
    const STAY: &str = "They stay booked, but the membership does not open the door for them. To give the places to others, cancel them.";
    match named.len() {
        0 => {}
        1 => effect.says.push(format!("{} {STAYS}", named[0])),
        n @ 2..=3 => effect.says.push(format!("{n} booked classes are in this time: {}. {STAY}", listed(&named))),
        n => effect.says.push(format!("{n} booked classes are in this time. {STAY}")),
    }
    let others: Vec<String> = on_it.into_iter().filter(|p| !own.contains(&p.0)).map(|p| p.1).collect();
    if !others.is_empty() {
        effect.says.push(format!("A class that {} booked for this time stays booked, but the membership does not open the door for it.", listed(&others)));
    }
    Ok(())
}

/// What the member may change about a membership by themselves. The club's rules decide.
#[utoipa::path(get, path = "/v1/me/memberships/{id}/options", operation_id = "readMembershipOptions", tag = "Me", params(("id" = Uuid, Path), OnDay),
    responses((status = 200, body = ChangeOptions), (status = 404, body = Problem)))]
pub async fn options(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    Path(id): Path<Uuid>,
    Query(q): Query<OnDay>,
) -> Result<Json<ChangeOptions>> {
    me.asks("membership")?;
    let mut tx = app.pool.begin().await?;
    mine(&mut tx, &me, id).await?;
    let actor = me.actor();
    let plan = parts.options(&mut tx, Asker { person: me.id, actor: &actor }, id, q.on).await?;
    Ok(Json(asked::options(&mut tx, me.id, id, plan).await?))
}

/// See what a change does. Nothing is saved.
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
    let actor = me.actor();
    let mut here = parts.preview_change(&mut tx, Asker { person: me.id, actor: &actor }, id, &body).await?;
    also(&mut tx, &me, id, &body, &mut here).await?;
    Ok(Json(asked::effect(&mut tx, me.id, id, &body, here).await?))
}

/// Make a change that was shown, where the club's rules allow it.
#[utoipa::path(post, path = "/v1/me/memberships/{id}/changes", operation_id = "changeMyMembership", tag = "Me", params(("id" = Uuid, Path)), request_body = AgreedChange,
    responses((status = 201, body = ChangeEffect), (status = 202, description = "The club was asked. `state` says whether it is done", body = MyRequest), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn change(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<AgreedChange>,
) -> Result<Answer> {
    me.asks("membership")?;
    me.sure(&app).await?;
    let mut change = match change::begin_for(&app, me.key(), &headers, &body, &format!("POST /v1/me/memberships/{id}/changes")).await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return asked::again(&app, &parts, answer).await,
    };
    let tx = &mut change.tx;
    mine(tx, &me, id).await?;
    let actor = me.actor();
    // The plan's own rules hold here too, so a member cannot ask the club's system for more than Harbor offers.
    let here = parts.preview_change(tx, Asker { person: me.id, actor: &actor }, id, &body.ask).await?;
    let by = Asker { person: me.id, actor: &actor };
    if let Some(sent) = asked::change(tx, &by, id, &body, &here).await? {
        return asked::finish(&app, &parts, change, sent).await;
    }
    let mut effect = parts.change(tx, by, id, &body).await?;
    also(tx, &me, id, &body.ask, &mut effect).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &effect)?).await
}
