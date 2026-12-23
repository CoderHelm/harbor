//! A member's memberships: seeing them, joining, and the changes the plan lets them make alone.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::door::{Member, refuse};
use super::me::{acts_for, back_to, begun, may};
use super::parts::{Asker, ChangeAsk, ChangeEffect, ChangeOptions, JoinAsk, JoinQuote, JoinedPlan, Money, Shared};
use super::public::club_today;
use crate::app::App;
use crate::change::{self, Answer, Begin};
use crate::error::{Error, Problem, Result};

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
         WHERE ($3::uuid[] IS NULL OR m.club_id = ANY($3))
           AND (a.person_id = $1 OR EXISTS (SELECT 1 FROM memberships.membership_person mp WHERE mp.membership_id = m.id AND mp.person_id = ANY($2) AND (mp.ends_on IS NULL OR mp.ends_on >= platform.today(m.club_id))))
         ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id",
    )
    .bind(me.id)
    .bind(&people)
    .bind(me.site.at())
    .fetch_all(&mut *db)
    .await?;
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
        });
    }
    Ok(Json(all))
}

/// Only the member who pays may change a membership, and only through an app of its club. For anybody else there is no such membership.
async fn mine(db: &mut PgConnection, me: &Member, id: Uuid) -> Result<()> {
    let pays: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = $1 AND a.person_id = $2 AND m.state <> 'ended'
           AND ($3::uuid[] IS NULL OR m.club_id = ANY($3)))",
    )
    .bind(id)
    .bind(me.id)
    .bind(me.site.at())
    .fetch_one(db)
    .await?;
    if pays { Ok(()) } else { Err(Error::not_found("membership")) }
}

/// Whoever reads an email that nobody at the club has decided about may not end or freeze a membership others are on. One
/// that covers nobody but the member stays theirs to change.
async fn known_for_others(db: &mut PgConnection, me: &Member, id: Uuid) -> Result<()> {
    let waits: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
             WHERE m.id = $1 AND mp.person_id <> $2 AND (mp.ends_on IS NULL OR mp.ends_on >= platform.today(m.club_id)))
           AND NOT EXISTS (SELECT 1 FROM members.session s JOIN people.email_decision d ON d.person_id = s.person_id AND d.email = s.email WHERE s.id = $3)",
    )
    .bind(id)
    .bind(me.id)
    .bind(me.session)
    .fetch_one(db)
    .await?;
    if waits {
        return Err(refuse(403, "email_undecided", "Others are on this membership, and the club has not confirmed yet that your email is yours. Ask them to."));
    }
    Ok(())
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

/// What the member may change about a membership by themselves. The plan decides.
#[utoipa::path(get, path = "/v1/me/memberships/{id}/options", operation_id = "readMembershipOptions", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = ChangeOptions), (status = 404, body = Problem)))]
pub async fn options(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Path(id): Path<Uuid>) -> Result<Json<ChangeOptions>> {
    me.asks("membership")?;
    let mut db = app.pool.acquire().await?;
    mine(&mut db, &me, id).await?;
    Ok(Json(parts.options(&mut db, id).await?))
}

/// See what a freeze or a cancellation does. Nothing is saved. When others are on the membership and nobody at the club has
/// confirmed the member's email, both this and the change are refused with `email_undecided`.
#[utoipa::path(post, path = "/v1/me/memberships/{id}/changes/preview", operation_id = "previewMyChange", tag = "Me", params(("id" = Uuid, Path)), request_body = ChangeAsk,
    responses((status = 200, body = ChangeEffect), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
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
    known_for_others(&mut tx, &me, id).await?;
    Ok(Json(parts.preview_change(&mut tx, id, &body).await?))
}

/// Freeze or cancel, where the plan allows it. Refused with `email_undecided` as its preview is.
#[utoipa::path(post, path = "/v1/me/memberships/{id}/changes", operation_id = "changeMyMembership", tag = "Me", params(("id" = Uuid, Path)), request_body = ChangeAsk,
    responses((status = 201, body = ChangeEffect), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn change(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ChangeAsk>,
) -> Result<Answer> {
    me.asks("membership")?;
    me.sure(&app).await?;
    let mut change = begun!(app, me, headers, &body, &format!("POST /v1/me/memberships/{id}/changes"));
    let tx = &mut change.tx;
    mine(tx, &me, id).await?;
    known_for_others(tx, &me, id).await?;
    let actor = me.actor();
    let effect = parts.change(tx, Asker { person: me.id, actor: &actor }, id, &body).await?;
    // The membership is held by now, so nobody can have been added to it since.
    known_for_others(tx, &me, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &effect)?).await
}
