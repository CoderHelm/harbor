//! The invented member a visitor is, and what waits for them: two classes, a place on a waitlist and a small bill.
//!
//! It is made when a visitor first looks at the member's side of their copy, through the same steps a member takes.

use chrono::NaiveDate;
use serde_json::{Value, json};
use sqlx::{Acquire, PgConnection};
use uuid::Uuid;

use super::bills::{self, Card};
use super::{classes, papers};
use crate::app::App;
use crate::billing::invoices::{self, Line, New};
use crate::billing::settings;
use crate::db;
use crate::demo::{DESK, NOT_MOVED};
use crate::demo_faces;
use crate::developer::parts::Asker;
use crate::error::{Error, Result};

/// The line in the notes about what was imported that says who the member is.
const FILE: &str = "member";

/// The member of this copy, unless a visitor closed their record or made it one with another.
pub async fn member(db: &mut PgConnection) -> Result<Option<(Uuid, String)>> {
    Ok(sqlx::query_as(
        "SELECT p.id, p.first_name || ' ' || p.last_name FROM platform.import_record r JOIN people.person p ON p.id = r.target_id
         WHERE r.source = $1 AND r.file = $2 AND r.source_key = $2 AND p.status = 'active' AND people.is_adult(p) AND p.home_club_id IS NOT NULL",
    )
    .bind(DESK)
    .bind(FILE)
    .fetch_optional(db)
    .await?)
}

/// The member, picked and made ready when nobody was yet.
pub async fn ready(app: &App) -> Result<Uuid> {
    if let Some((id, _)) = member(&mut *app.pool.acquire().await?).await? {
        return Ok(id);
    }
    let mut tx = app.pool.begin().await?;
    // Two pages of one visitor may ask at the same moment.
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(db::lock_key("the member of a demo")).execute(&mut *tx).await?;
    if let Some((id, _)) = member(&mut tx).await? {
        return Ok(id);
    }
    let one = pick(&mut tx).await?.ok_or_else(|| Error::conflict("Nobody in this copy has a membership to look at any more."))?;
    sqlx::query(
        "INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
         SELECT $1, $2, $2, $2, $3, 1, id FROM platform.import_batch ORDER BY id LIMIT 1
         ON CONFLICT (source, file, source_key) DO UPDATE SET target_id = excluded.target_id, updated_at = now()",
    )
    .bind(DESK)
    .bind(FILE)
    .bind(one.id)
    .execute(&mut *tx)
    .await?;
    demo_faces::give(&mut tx, one.id).await?;
    let actor = json!({ "kind": "member", "id": one.id, "name": one.name });
    // What cannot be made is left out. The visitor goes in all the same.
    if let Err(e) = card_and_bill(&mut tx, &one, &actor).await {
        tracing::error!(error = %e, "the member of a demo has no bill to pay");
    }
    if let Err(e) = bookings(&mut tx, &one, &actor).await {
        tracing::error!(error = %e, "the member of a demo has nothing booked");
    }
    if let Err(e) = programs(&mut tx, &one).await {
        tracing::error!(error = %e, "the member of a demo finds no program to buy");
    }
    tx.commit().await?;
    app.publish().await;
    Ok(one.id)
}

#[derive(sqlx::FromRow)]
struct One {
    id: Uuid,
    name: String,
    club_id: Uuid,
    account_id: Uuid,
    has_card: bool,
}

/// Whoever holds a membership and pays it alone, a parent before others, at the club with the most to do. The rest is a wish as well: a card
/// that works, nothing owed, a child with lessons, a paper to sign.
async fn pick(tx: &mut PgConnection) -> Result<Option<One>> {
    let some: Vec<One> = sqlx::query_as(
        "SELECT x.id, x.name, x.club_id, x.account_id, x.has_card FROM (
           SELECT p.id, p.first_name || ' ' || p.last_name AS name, m.club_id, a.id AS account_id, m.commitment_ends_on,
             EXISTS (SELECT 1 FROM billing.payment_method w WHERE w.account_id = a.id AND w.is_default AND w.ended_at IS NULL AND w.kind = 'card' AND w.provider = 'demo'
               AND w.token_ref !~ '_(declined|expired|stolen|silent|pending)$' AND (w.expires_on IS NULL OR w.expires_on > platform.today(m.club_id) + 40)) AS has_card,
             (SELECT coalesce(sum(l.amount_minor), 0) FROM billing.ledger_entry l WHERE l.account_id = a.id AND l.ledger_code = 'receivable') = 0 AS owes_nothing,
             (SELECT count(*) FROM bookings.session s WHERE s.club_id = m.club_id AND s.state = 'published' AND s.starts_at > now()) AS to_do,
             k.children, k.lessons
           FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id JOIN platform.club c ON c.id = m.club_id
           CROSS JOIN LATERAL (SELECT count(*) AS children, count(*) FILTER (WHERE EXISTS (SELECT 1 FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
               WHERE b.person_id = y.id AND b.state = 'booked' AND s.starts_at > now())) AS lessons
             FROM people.relationship r JOIN people.person y ON y.id = r.to_person_id WHERE r.from_person_id = p.id AND r.rights @> ARRAY['view', 'book_for', 'sign_for']
               AND y.status = 'active' AND NOT people.is_adult(y)) k
           WHERE m.state = 'active' AND m.ends_on IS NULL AND m.starts_on <= platform.today(m.club_id) AND p.status = 'active' AND people.is_adult(p) AND p.home_club_id = m.club_id
             AND c.state = 'open' AND c.name <> $1 AND platform.may_charge(m.club_id, p.id)
             AND EXISTS (SELECT 1 FROM memberships.membership_person mp WHERE mp.membership_id = m.id AND mp.person_id = p.id AND mp.ends_on IS NULL)
             AND NOT EXISTS (SELECT 1 FROM memberships.membership_share h WHERE h.membership_id = m.id)
             AND NOT EXISTS (SELECT 1 FROM billing.split h WHERE h.membership_id = m.id)
             AND NOT EXISTS (SELECT 1 FROM people.block b WHERE b.person_id = p.id AND b.lifted_at IS NULL)
             AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND (f.ends_on IS NULL OR f.ends_on >= platform.today(m.club_id)))) x
         ORDER BY x.children BETWEEN 1 AND 3 DESC, x.to_do DESC, x.owes_nothing DESC, x.has_card DESC, x.lessons > 0 DESC, x.commitment_ends_on NULLS FIRST, x.id LIMIT 12",
    )
    .bind(NOT_MOVED)
    .fetch_all(&mut *tx)
    .await?;
    let mut first = None;
    for one in some {
        let children: Vec<Uuid> =
            sqlx::query_scalar("SELECT r.to_person_id FROM people.relationship r WHERE r.from_person_id = $1 AND 'sign_for' = ANY(r.rights)")
                .bind(one.id)
                .fetch_all(&mut *tx)
                .await?;
        let everybody: Vec<Uuid> = children.into_iter().chain([one.id]).collect();
        let waits = !papers::open(tx, one.id, &everybody).await?.is_empty();
        if waits {
            return Ok(Some(one));
        }
        first = first.or(Some(one));
    }
    Ok(first)
}

async fn card_and_bill(tx: &mut PgConnection, one: &One, actor: &Value) -> Result<()> {
    let mut tx = tx.begin().await?;
    let payer = invoices::hold(&mut tx, one.account_id).await?;
    let club = settings::club(&mut tx, one.club_id).await?;
    if !one.has_card {
        bills::store(&mut tx, &payer, Card::Visa, club.today, actor).await?;
    }
    let guest = Line {
        description: "Guest pass".into(),
        detail: None,
        amount_minor: 3_000,
        tax_category: "sales".into(),
        ledger_code: "other_income".into(),
        membership_id: None,
        plan_id: None,
        person_id: Some(one.id),
        period: None,
        days: None,
        once_key: None,
        fixed: None,
    };
    let desk = json!({ "kind": "harbor", "name": "Harbor" });
    let new = New { lines: vec![guest], due_on: None, period: None, run_id: None, taxed_on: club.today, actor: &desk };
    invoices::issue(&mut tx, &club, &payer, new).await?;
    Ok(tx.commit().await?)
}

/// The programs still to come get a price and are open for members. One of two that a child of the member could join is full.
async fn programs(tx: &mut PgConnection, one: &One) -> Result<()> {
    let mut tx = tx.begin().await?;
    let next: Vec<(Uuid, Uuid, bool, bool)> = sqlx::query_as(
        "SELECT o.id, n.id, n.kind = 'camp', n.kind <> 'camp' AND o.level_needed_id IS NULL AND EXISTS (SELECT 1 FROM people.relationship r JOIN people.person p ON p.id = r.to_person_id
           WHERE r.from_person_id = $2 AND 'book_for' = ANY(r.rights) AND extract(year FROM age(n.starts_on, p.birth_date)) BETWEEN o.min_age AND o.max_age) FROM bookings.offering o JOIN bookings.season n ON n.id = o.season_id
         WHERE n.club_id = $1 AND n.state = 'published' AND o.state = 'published' AND o.money = 'outside' AND o.team_size IS NULL AND n.starts_on > platform.today($1) ORDER BY n.starts_on, lower(o.name), o.id",
    )
    .bind(one.club_id)
    .bind(one.id)
    .fetch_all(&mut *tx)
    .await?;
    let desk = json!({ "kind": "harbor", "name": "Harbor" });
    for (id, season, camp, _) in &next {
        sqlx::query("INSERT INTO billing.price (id, offering_id, amount_minor, actor) VALUES ($1, $2, $3, $4)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(if *camp { 32_000_i64 } else { 18_000 })
            .bind(&desk)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE bookings.offering SET money = 'here', version = version + 1, updated_at = now() WHERE id = $1").bind(id).execute(&mut *tx).await?;
        sqlx::query("UPDATE bookings.season SET members_open_at = now(), version = version + 1, updated_at = now() WHERE id = $1 AND members_open_at > now()")
            .bind(season)
            .execute(&mut *tx)
            .await?;
    }
    if let [_, .., (full, ..)] = next.iter().filter(|n| n.3).collect::<Vec<_>>()[..] {
        sqlx::query("UPDATE bookings.offering SET capacity = taken, version = version + 1, updated_at = now() WHERE id = $1 AND taken > 0")
            .bind(full)
            .execute(&mut *tx)
            .await?;
    }
    Ok(tx.commit().await?)
}

/// Two classes on two of the next days, and a place on the waitlist of one that is full.
async fn bookings(tx: &mut PgConnection, one: &One, actor: &Value) -> Result<()> {
    let near: Vec<(Uuid, Uuid, NaiveDate, bool)> = sqlx::query_as(
        "SELECT s.id, s.activity_id, s.on_date, s.taken >= s.capacity FROM bookings.session s
         WHERE s.club_id = $1 AND s.state = 'published' AND s.offering_id IS NULL AND (s.taken < s.capacity OR s.waiting < s.waitlist_size)
           AND s.starts_at BETWEEN now() + interval '26 hours' AND now() + interval '6 days' ORDER BY s.starts_at, s.id LIMIT 90",
    )
    .bind(one.club_id)
    .fetch_all(&mut *tx)
    .await?;
    let (mut booked, mut waits): (Vec<(Uuid, NaiveDate)>, bool) = (Vec::new(), false);
    for (class, activity, day, full) in near {
        if booked.iter().any(|b| b.0 == activity || b.1 == day) || if full { waits } else { booked.len() >= 2 } {
            continue;
        }
        let mut this = tx.begin().await?;
        match classes::book(&mut this, Asker { person: one.id, actor }, one.id, class, full).await {
            Ok(_) => {
                this.commit().await?;
                if full { waits = true } else { booked.push((activity, day)) }
            }
            // Another plan, another age, another time. The next one may do.
            Err(Error::Told(_)) => this.rollback().await?,
            Err(e) => return Err(e),
        }
        if waits && booked.len() >= 2 {
            break;
        }
    }
    Ok(())
}
