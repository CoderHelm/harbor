//! The invented member a visitor is, and what waits for them: two classes, a place on a waitlist and a small bill.
//!
//! It is made when a visitor first looks at the member's side of their copy, through the same steps a member takes.

use chrono::NaiveDate;
use serde_json::{Value, json};
use sqlx::{Acquire, PgConnection};
use uuid::Uuid;

use super::bills::{self, Card};
use crate::app::App;
use crate::billing::invoices::{self, Line, New};
use crate::billing::settings;
use crate::db;
use crate::demo::{DESK, NOT_MOVED};
use crate::demo_faces;
use crate::developer::parts::Asker;
use crate::developer::{classes, papers};
use crate::error::{Error, Result};
use crate::schedule::bookings::standing;
use crate::schedule::rules::Cover;
use crate::schedule::sessions;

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
    if let Err(e) = came(&mut tx, &one).await {
        tracing::error!(error = %e, "the member of a demo came to no class yet");
    }
    if let Err(e) = bookings(&mut tx, &one, &actor).await {
        tracing::error!(error = %e, "the member of a demo has nothing booked");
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
    /// The next date of each class they usually take. Nothing else is booked for them at those times.
    #[sqlx(skip)]
    usual: Vec<Uuid>,
    /// What the member and a child could both have this week, in order. Nothing else is booked for them at those times.
    #[sqlx(skip)]
    together: Vec<Uuid>,
}

/// Whoever holds a membership and pays it alone, a parent whose membership is for a child as well before others, at the club with the most to do. The rest is a wish as well: a card
/// that works, nothing owed, a child with lessons, a paper to sign. First of all
/// comes what every member here has: classes they usually take. Then a class that they and a child can both have.
async fn pick(tx: &mut PgConnection) -> Result<Option<One>> {
    let some: Vec<One> = sqlx::query_as(
        "SELECT x.id, x.name, x.club_id, x.account_id, x.has_card FROM (
           SELECT p.id, p.first_name || ' ' || p.last_name AS name, m.club_id, a.id AS account_id, m.commitment_ends_on, m.starts_on <= platform.today(m.club_id) - 35 AS long,
             EXISTS (SELECT 1 FROM billing.payment_method w WHERE w.account_id = a.id AND w.is_default AND w.ended_at IS NULL AND w.kind = 'card' AND w.provider = 'demo'
               AND w.token_ref !~ '_(declined|expired|stolen|silent|pending)$' AND (w.expires_on IS NULL OR w.expires_on > platform.today(m.club_id) + 40)) AS has_card,
             (SELECT coalesce(sum(l.amount_minor), 0) FROM billing.ledger_entry l WHERE l.account_id = a.id AND l.ledger_code = 'receivable') = 0 AS owes_nothing,
             (SELECT count(*) FROM bookings.session s WHERE s.club_id = m.club_id AND s.state = 'published' AND s.starts_at > now()) AS to_do,
             k.children, k.lessons, k.on_it
           FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id JOIN platform.club c ON c.id = m.club_id
           CROSS JOIN LATERAL (SELECT count(*) AS children, count(*) FILTER (WHERE EXISTS (SELECT 1 FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
               WHERE b.person_id = y.id AND b.state = 'booked' AND s.starts_at > now())) AS lessons,
               count(*) FILTER (WHERE EXISTS (SELECT 1 FROM memberships.membership_person o WHERE o.membership_id = m.id AND o.person_id = y.id AND o.ends_on IS NULL)) AS on_it
             FROM people.relationship r JOIN people.person y ON y.id = r.to_person_id WHERE r.from_person_id = p.id AND r.rights @> ARRAY['view', 'book_for', 'sign_for']
               AND y.status = 'active' AND NOT people.is_adult(y)) k
           WHERE m.state = 'active' AND m.ends_on IS NULL AND m.starts_on <= platform.today(m.club_id) AND p.status = 'active' AND people.is_adult(p) AND p.home_club_id = m.club_id
             AND c.state = 'open' AND c.name <> $1 AND platform.may_charge(m.club_id, p.id)
             AND EXISTS (SELECT 1 FROM memberships.membership_person mp WHERE mp.membership_id = m.id AND mp.person_id = p.id AND mp.ends_on IS NULL)
             AND NOT EXISTS (SELECT 1 FROM memberships.membership_share h WHERE h.membership_id = m.id)
             AND NOT EXISTS (SELECT 1 FROM billing.split h WHERE h.membership_id = m.id)
             AND NOT EXISTS (SELECT 1 FROM people.block b WHERE b.person_id = p.id AND b.lifted_at IS NULL)
             AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND (f.ends_on IS NULL OR f.ends_on >= platform.today(m.club_id)))) x
         ORDER BY x.children BETWEEN 1 AND 3 DESC, x.on_it > 0 DESC, x.to_do DESC, x.long DESC, x.owes_nothing DESC, x.has_card DESC, x.lessons > 0 DESC, x.commitment_ends_on NULLS FIRST, x.id LIMIT 40",
    )
    .bind(NOT_MOVED)
    .fetch_all(&mut *tx)
    .await?;
    let mut best: Option<((bool, bool, bool), One)> = None;
    for mut one in some {
        let children: Vec<Uuid> =
            sqlx::query_scalar("SELECT r.to_person_id FROM people.relationship r WHERE r.from_person_id = $1 AND 'sign_for' = ANY(r.rights)")
                .bind(one.id)
                .fetch_all(&mut *tx)
                .await?;
        let everybody: Vec<Uuid> = children.into_iter().chain([one.id]).collect();
        let waits = !papers::open(tx, one.id, &everybody).await?.is_empty();
        // Some have missed every class they booked, on so many days that none is left for one they came to. So it is tried, and only the one
        // who is taken keeps it.
        let mut tried = tx.begin().await?;
        came(&mut tried, &one).await?;
        one.usual = usual(&mut tried, &one).await?;
        tried.rollback().await?;
        one.together = together(tx, &one).await?;
        let has = (!one.usual.is_empty(), !one.together.is_empty(), waits);
        if best.as_ref().is_none_or(|(most, _)| has > *most) {
            best = Some((has, one));
        }
        if has == (true, true, true) {
            break;
        }
    }
    Ok(best.map(|(_, one)| one))
}

/// The classes of the next days that have room for the member and a child of theirs, and that both may book. Nobody of the family has a place in
/// them yet: whoever has one is not refused, so that is asked here.
async fn together(tx: &mut PgConnection, one: &One) -> Result<Vec<Uuid>> {
    let all: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT s.id, y.id FROM people.relationship r JOIN people.person y ON y.id = r.to_person_id AND y.status = 'active' AND NOT people.is_adult(y)
           JOIN bookings.session s ON s.club_id = $1 AND s.state = 'published' AND s.offering_id IS NULL AND s.taken + 2 <= s.capacity
             AND s.starts_at BETWEEN now() + interval '28 hours' AND now() + interval '6 days'
           JOIN bookings.activity_at t ON t.id = s.activity_id AND t.club_id = s.club_id
         WHERE r.from_person_id = $2 AND 'book_for' = ANY(r.rights) AND (t.min_age IS NULL OR t.min_age <= extract(year FROM age(s.on_date, y.birth_date)))
           AND NOT EXISTS (SELECT 1 FROM bookings.booking b WHERE b.session_id = s.id AND b.state <> 'cancelled'
             AND (b.person_id = $2 OR b.person_id IN (SELECT f.to_person_id FROM people.relationship f WHERE f.from_person_id = $2)))
         ORDER BY s.starts_at, s.id, y.id",
    )
    .bind(one.club_id)
    .bind(one.id)
    .fetch_all(&mut *tx)
    .await?;
    let mut both = Vec::new();
    for (class, child) in all {
        if both.contains(&class) {
            continue;
        }
        let s = sessions::one(tx, class).await?;
        if standing(tx, &s, one.id).await?.1.is_empty() && standing(tx, &s, child).await?.1.is_empty() {
            both.push(class);
        }
    }
    Ok(both)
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

/// The last weeks of a member who comes often: three kinds of class, each on its own weekday, all of them covered.
async fn came(tx: &mut PgConnection, one: &One) -> Result<()> {
    let mut tx = tx.begin().await?;
    let slots: Vec<(Uuid, i32, Vec<Uuid>)> = sqlx::query_as(
        "SELECT a.group_id, extract(isodow FROM s.on_date)::int, array_agg(s.id ORDER BY s.starts_at DESC)
         FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id JOIN bookings.activity_kind k ON k.code = a.kind AND k.books = 'place' AND NOT a.picks_spot
           JOIN bookings.activity_at t ON t.id = s.activity_id AND t.club_id = s.club_id JOIN platform.club c ON c.id = s.club_id
         WHERE s.club_id = $1 AND s.state = 'published' AND s.offering_id IS NULL AND s.taken < s.capacity AND s.ends_at < now() AND s.starts_at > now() - interval '35 days'
           AND coalesce(t.min_age, 0) <= 18 AND t.max_age IS NULL
           AND NOT EXISTS (SELECT 1 FROM bookings.booking b JOIN bookings.session o ON o.id = b.session_id WHERE b.person_id = $2 AND b.state <> 'cancelled' AND o.on_date = s.on_date)
           AND EXISTS (SELECT 1 FROM bookings.session n WHERE n.activity_id = s.activity_id AND n.club_id = s.club_id AND n.state = 'published' AND n.offering_id IS NULL
             AND n.taken < n.capacity AND extract(isodow FROM n.on_date) = extract(isodow FROM s.on_date)
             AND platform.local(n.starts_at, c.zone_moments, c.zone_offsets)::time = platform.local(s.starts_at, c.zone_moments, c.zone_offsets)::time AND n.starts_at > now() + interval '26 hours' AND n.starts_at < now() + interval '8 days')
         GROUP BY a.group_id, a.id, 2, platform.local(s.starts_at, c.zone_moments, c.zone_offsets)::time HAVING count(*) >= 2 ORDER BY count(*) DESC, 1, 2, 3",
    )
    .bind(one.club_id)
    .bind(one.id)
    .fetch_all(&mut *tx)
    .await?;
    let mut taken: Vec<(Uuid, i32)> = Vec::new();
    for (group, day, ids) in slots {
        if taken.len() == 3 {
            break;
        }
        if taken.iter().any(|t| t.0 == group || t.1 == day) {
            continue;
        }
        let s = sessions::one(&mut tx, ids[0]).await?;
        let covered_by = match standing(&mut tx, &s, one.id).await?.0 {
            Some(Cover::Membership(_)) => "membership",
            Some(Cover::Open) => "open",
            _ => continue,
        };
        sqlx::query(
            "INSERT INTO bookings.booking (id, session_id, person_id, state, covered_by, created_at)
             SELECT gen_random_uuid(), s.id, $2, 'attended', $3, s.starts_at - interval '2 days' FROM bookings.session s WHERE s.id = ANY($1)",
        )
        .bind(&ids[..ids.len().min(3)])
        .bind(one.id)
        .bind(covered_by)
        .execute(&mut *tx)
        .await?;
        taken.push((group, day));
    }
    Ok(tx.commit().await?)
}

/// The next dates of what they came to at least twice, as Home shows them, where they can really have a place.
async fn usual(tx: &mut PgConnection, one: &One) -> Result<Vec<Uuid>> {
    let next: Vec<Uuid> = sqlx::query_scalar(
        "WITH came AS (
           SELECT s.activity_id, extract(isodow FROM s.on_date) AS day, platform.local(s.starts_at, c.zone_moments, c.zone_offsets)::time AS at, count(*) AS times, max(s.starts_at) AS last
           FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN platform.club c ON c.id = s.club_id
           WHERE b.person_id = $2 AND b.state = 'attended' AND s.club_id = $1 AND s.offering_id IS NULL AND s.starts_at > now() - interval '90 days'
           GROUP BY 1, 2, 3 HAVING count(*) >= 2)
         SELECT n.id FROM (SELECT DISTINCT ON (activity_id) * FROM came ORDER BY activity_id, times DESC, last DESC) m CROSS JOIN LATERAL (
           SELECT s.id, s.starts_at, s.taken < s.capacity AS room FROM bookings.session s JOIN platform.club c ON c.id = s.club_id
           WHERE s.activity_id = m.activity_id AND s.club_id = $1 AND s.state = 'published' AND s.offering_id IS NULL AND s.starts_at > now()
             AND extract(isodow FROM s.on_date) = m.day AND platform.local(s.starts_at, c.zone_moments, c.zone_offsets)::time = m.at
             AND NOT EXISTS (SELECT 1 FROM bookings.booking b WHERE b.session_id = s.id AND b.person_id = $2 AND b.state <> 'cancelled')
           ORDER BY s.starts_at LIMIT 1) n
         WHERE n.room AND n.starts_at BETWEEN now() + interval '26 hours' AND now() + interval '13 days' ORDER BY n.starts_at",
    )
    .bind(one.club_id)
    .bind(one.id)
    .fetch_all(&mut *tx)
    .await?;
    let mut free = Vec::new();
    for id in next {
        let s = sessions::one(tx, id).await?;
        if standing(tx, &s, one.id).await?.1.is_empty() {
            free.push(id);
        }
    }
    Ok(free)
}

/// Two classes on two of the next days, and a place on the waitlist of one that is full.
async fn bookings(tx: &mut PgConnection, one: &One, actor: &Value) -> Result<()> {
    let kept: Vec<Uuid> = one.together.iter().chain(&one.usual).copied().collect();
    let near: Vec<(Uuid, Uuid, NaiveDate, bool)> = sqlx::query_as(
        "SELECT s.id, s.activity_id, s.on_date, s.taken >= s.capacity FROM bookings.session s
         WHERE s.club_id = $1 AND s.state = 'published' AND s.offering_id IS NULL AND (s.taken < s.capacity OR s.waiting < s.waitlist_size)
           AND s.starts_at BETWEEN now() + interval '26 hours' AND now() + interval '6 days'
           AND NOT EXISTS (SELECT 1 FROM bookings.session t WHERE t.id = ANY($2) AND t.starts_at < s.ends_at AND t.ends_at > s.starts_at)
         ORDER BY s.starts_at, s.id LIMIT 90",
    )
    .bind(one.club_id)
    .bind(&kept)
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
