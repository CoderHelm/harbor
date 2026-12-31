//! Courts, lanes and fields a member books by themselves, or for a child.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use chrono::NaiveDate;
use serde::Deserialize;
use sqlx::PgConnection;
use utoipa::IntoParams;
use uuid::Uuid;

use super::door::Member;
use super::me::{acts_for, begun, may};
use super::parts::{Asker, Shared, When};
use crate::app::App;
use crate::change::{self, Answer, Begin};
use crate::error::{Error, Problem, Result, Sent};
use crate::schedule::online::{FreeDay, NewSpaceBooking, SpaceBooking};

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FreeFind {
    pub club_id: Uuid,
    /// The day, on the club's calendar. Leave out for the spaces alone, without their times.
    pub day: Option<NaiveDate>,
    /// Who it is for. Leave out for the member.
    pub person_id: Option<Uuid>,
}

/// The spaces members can book at a club, and what is free on one day.
#[utoipa::path(get, path = "/v1/me/spaces", operation_id = "listFreeSpaces", tag = "Me", params(FreeFind),
    responses((status = 200, body = FreeDay), (status = 404, body = Problem)))]
pub async fn free(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Query(q): Query<FreeFind>) -> Result<Json<FreeDay>> {
    me.asks("bookings")?;
    me.site.shows(q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let person = q.person_id.unwrap_or(me.id);
    may(&mut db, &me, person, "book_for").await?;
    Ok(Json(parts.free_spaces(&mut db, q.club_id, q.day, person).await?))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SpaceBookingFind {
    /// One child, or the member. Leave out for everybody the member may see.
    pub person_id: Option<Uuid>,
    /// `upcoming` or `past`. Leave out for `upcoming`.
    #[param(inline)]
    pub when: Option<When>,
}

/// Spaces booked by the member and by the children they may see. The nearest 100.
#[utoipa::path(get, path = "/v1/me/space-bookings", operation_id = "listMySpaceBookings", tag = "Me", params(SpaceBookingFind),
    responses((status = 200, body = [SpaceBooking]), (status = 404, body = Problem)))]
pub async fn list(
    State(app): State<App>,
    Extension(parts): Extension<Shared>,
    me: Member,
    Query(q): Query<SpaceBookingFind>,
) -> Result<Json<Vec<SpaceBooking>>> {
    me.asks("bookings")?;
    let mut db = app.pool.acquire().await?;
    let people = match q.person_id {
        Some(person) => {
            may(&mut db, &me, person, "view").await?;
            vec![person]
        }
        None => acts_for(&mut db, &me, "view").await?,
    };
    Ok(Json(parts.space_bookings(&mut db, &people, q.when.unwrap_or(When::Upcoming)).await?))
}

/// Book a space, for the member or for a child they may book for.
#[utoipa::path(post, path = "/v1/me/space-bookings", operation_id = "bookSpace", tag = "Me", request_body = NewSpaceBooking,
    responses((status = 201, body = SpaceBooking), (status = 404, body = Problem), (status = 409, description = "Taken, or more than somebody can have", body = Problem),
      (status = 422, body = Problem)))]
pub async fn book(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, headers: HeaderMap, body: Sent<NewSpaceBooking>) -> Result<Answer> {
    me.asks("bookings")?;
    let Json(body) = body?;
    let person = body.person_id.unwrap_or(me.id);
    // Asked before the change begins too, since a repeat is answered with what was kept.
    may(&mut *app.pool.acquire().await?, &me, person, "book_for").await?;
    let mut change = begun!(app, me, headers, &body, "POST /v1/me/space-bookings");
    let tx = &mut change.tx;
    may(tx, &me, person, "book_for").await?;
    me.site.shows(parts.space_club(tx, body.space_id).await?)?;
    let actor = me.actor();
    let made = parts.book_space(tx, Asker { person: me.id, actor: &actor }, person, &body).await?;
    change.finish(&app, Answer::unversioned(StatusCode::CREATED, &made)?).await
}

/// Whether the member may cancel this one. When not, there is no such booking.
async fn may_cancel(db: &mut PgConnection, parts: &Shared, me: &Member, booking: Uuid) -> Result<()> {
    let person = parts.space_booking(db, booking).await?.person_id;
    let mine = acts_for(db, me, "book_for").await?.contains(&person);
    if mine { Ok(()) } else { Err(Error::not_found("booking")) }
}

/// Cancel a booked space. The booking says until when that can be done.
#[utoipa::path(delete, path = "/v1/me/space-bookings/{id}", operation_id = "cancelMySpaceBooking", tag = "Me", params(("id" = Uuid, Path)),
    responses((status = 200, body = SpaceBooking), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn cancel(State(app): State<App>, Extension(parts): Extension<Shared>, me: Member, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    me.asks("bookings")?;
    may_cancel(&mut *app.pool.acquire().await?, &parts, &me, id).await?;
    let mut change = begun!(app, me, headers, &id, "DELETE /v1/me/space-bookings");
    let tx = &mut change.tx;
    may_cancel(tx, &parts, &me, id).await?;
    let actor = me.actor();
    let after = parts.cancel_space(tx, Asker { person: me.id, actor: &actor }, id).await?;
    change.finish(&app, Answer::unversioned(StatusCode::OK, &after)?).await
}
