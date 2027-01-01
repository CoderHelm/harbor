//! Money from the desk on its way to the bank: the cash of a drawer that was counted, and checks and wires
//! from sales. Cash given back leaves a drawer, so what is counted in it stays right.

use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::db::{fixed, lock_key};
use crate::error::{Error, Result};

/// Money taken at the desk and not in the bank yet.
#[derive(Serialize, FromRow, ToSchema)]
pub struct DeskMoney {
    pub id: Uuid,
    /// The desk it was taken at.
    pub desk: Option<String>,
    /// The number on the receipt. None for the cash of a whole drawer.
    pub number: Option<i64>,
    /// `cash`, `check` or `wire`.
    pub how: String,
    pub reference: Option<String>,
    /// For a drawer, what was counted less what it began with. Below zero when more was given back than taken.
    pub amount_minor: i64,
    pub currency: String,
    pub taken_on: NaiveDate,
    pub days: i32,
}

const WAITING: &str = "SELECT x.id, x.desk, x.number, x.how, x.reference, x.amount_minor, x.currency, x.taken_on, platform.local(now(), c.zone_moments, c.zone_offsets)::date - x.taken_on AS days
  FROM (SELECT d.id, d.club_id, p.name AS desk, NULL::bigint AS number, 'cash' AS how, NULL::text AS reference, d.counted_minor - d.float_minor AS amount_minor, d.currency::text AS currency,
      platform.local(d.closed_at, z.zone_moments, z.zone_offsets)::date AS taken_on
    FROM desk.drawer d JOIN access.point p ON p.id = d.point_id JOIN platform.club z ON z.id = d.club_id WHERE d.closed_at IS NOT NULL AND d.counted_minor <> d.float_minor
    UNION ALL
    SELECT sp.id, s.club_id, p.name, s.number, sp.method, sp.reference, sp.amount_minor, s.currency::text, s.sold_on
    FROM desk.sale_payment sp JOIN desk.sale s ON s.id = sp.sale_id LEFT JOIN access.point p ON p.id = s.point_id
    WHERE s.kind = 'sale' AND sp.method IN ('check', 'wire') AND NOT EXISTS (SELECT 1 FROM desk.sale_payment WHERE hands_back = sp.id)) x JOIN platform.club c ON c.id = x.club_id
  WHERE NOT EXISTS (SELECT 1 FROM desk.deposit_part WHERE drawer_id = x.id OR sale_payment_id = x.id)";

pub async fn waiting(db: &mut PgConnection, club: Uuid) -> Result<Vec<DeskMoney>> {
    Ok(sqlx::query_as(fixed(format!("{WAITING} AND x.club_id = $1 ORDER BY x.taken_on, x.id LIMIT 300"))).bind(club).fetch_all(db).await?)
}

/// Returns of a sale, and a deposit of its checks, take turns.
pub async fn hold_sale(tx: &mut PgConnection, sale: Uuid) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock_key(&format!("return {sale}"))).execute(tx).await?;
    Ok(())
}

/// Holds what goes into a deposit, and answers with what it comes to. Refused when part of it went into another.
pub async fn hold(tx: &mut PgConnection, club: Uuid, currency: &str, ids: &[Uuid]) -> Result<i64> {
    sqlx::query("SELECT id FROM desk.drawer WHERE id = ANY($1) ORDER BY id FOR UPDATE").bind(ids).execute(&mut *tx).await?;
    let sales: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT sale_id FROM desk.sale_payment WHERE id = ANY($1) ORDER BY sale_id").bind(ids).fetch_all(&mut *tx).await?;
    for sale in sales {
        hold_sale(tx, sale).await?;
    }
    let found: Vec<DeskMoney> = sqlx::query_as(fixed(format!("{WAITING} AND x.club_id = $1 AND x.currency = $2 AND x.id = ANY($3)")))
        .bind(club)
        .bind(currency)
        .bind(ids)
        .fetch_all(tx)
        .await?;
    if found.len() != ids.len() {
        return Err(Error::conflict("Some of this money is already in another deposit, or was refunded. Reload the list."));
    }
    Ok(found.iter().map(|m| m.amount_minor).sum())
}

/// Writes down that it went to the bank, and with a drawer the payments that were in it.
pub async fn banked(tx: &mut PgConnection, deposit: Uuid, ids: &[Uuid]) -> Result<()> {
    for sql in [
        "INSERT INTO desk.deposit_part (id, deposit_id, drawer_id) SELECT gen_random_uuid(), $1, id FROM desk.drawer WHERE id = ANY($2)",
        "INSERT INTO desk.deposit_part (id, deposit_id, sale_payment_id) SELECT gen_random_uuid(), $1, id FROM desk.sale_payment WHERE id = ANY($2)",
        "INSERT INTO billing.deposit_payment (payment_id, deposit_id) SELECT b.payment_id, $1 FROM desk.balance_payment b JOIN desk.sale_payment sp ON sp.id = b.sale_payment_id WHERE sp.drawer_id = ANY($2)",
    ] {
        sqlx::query(sql).bind(deposit).bind(ids).execute(&mut *tx).await?;
    }
    Ok(())
}

/// Takes a refund of cash from the drawer at the desk that took it. False when the payment was not cash from a
/// desk. Refused while no drawer is open there, since then nobody can hand it over and no count would show it.
pub async fn hand_out(tx: &mut PgConnection, payment: Uuid, refund: Uuid, amount: i64) -> Result<bool> {
    let desk: Option<(Uuid, Uuid, String, bool)> = sqlx::query_as(
        "SELECT p.id, d.club_id, p.name, p.closed_at IS NOT NULL FROM desk.balance_payment b JOIN desk.sale_payment sp ON sp.id = b.sale_payment_id
         JOIN desk.drawer d ON d.id = sp.drawer_id JOIN access.point p ON p.id = d.point_id WHERE b.payment_id = $1",
    )
    .bind(payment)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((point, club, name, gone)) = desk else { return Ok(false) };
    // A desk that no longer exists has no drawer. Then it can only be the one that is open at the club.
    let open: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM desk.drawer WHERE closed_at IS NULL AND CASE WHEN $3 THEN club_id = $2 ELSE point_id = $1 END ORDER BY id FOR UPDATE",
    )
    .bind(point)
    .bind(club)
    .bind(gone)
    .fetch_all(&mut *tx)
    .await?;
    let [drawer] = open[..] else {
        return Err(Error::conflict(if gone {
            "This was paid in cash, so the refund comes from a cash drawer. Open one drawer at this club, and only one, then try again.".to_string()
        } else {
            format!("This was paid in cash, so the refund comes from the drawer at {name}. Open that drawer first.")
        }));
    };
    sqlx::query("INSERT INTO desk.drawer_refund (refund_id, drawer_id, amount_minor) VALUES ($1, $2, $3)")
        .bind(refund)
        .bind(drawer)
        .bind(amount)
        .execute(tx)
        .await?;
    Ok(true)
}
