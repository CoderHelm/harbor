//! What a late cancel or a no show costs.

use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::Result;

/// A fee that was noted on a booking and is on no bill.
#[derive(Serialize, FromRow, ToSchema)]
pub struct BookingFee {
    pub booking_id: Uuid,
    pub person_id: Uuid,
    pub person: String,
    /// The class or court.
    pub what: String,
    pub on: NaiveDate,
    pub amount_minor: i64,
}

/// The fees at a club up to a day that nobody was billed for.
pub async fn not_billed(db: &mut PgConnection, club: Uuid, last: NaiveDate) -> Result<Vec<BookingFee>> {
    Ok(sqlx::query_as(
        "SELECT b.id AS booking_id, b.person_id, p.first_name || ' ' || p.last_name AS person, coalesce(s.title, a.name) AS what, s.on_date AS on, b.fee_minor AS amount_minor
           FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN bookings.activity a ON a.id = s.activity_id JOIN people.person p ON p.id = b.person_id
           WHERE s.club_id = $1 AND s.on_date <= $2 AND b.penalty = 'fee' AND b.fee_minor > 0 AND platform.may_charge(s.club_id, b.person_id)
           ORDER BY s.on_date, person, b.id",
    )
    .bind(club)
    .bind(last)
    .fetch_all(db)
    .await?)
}
