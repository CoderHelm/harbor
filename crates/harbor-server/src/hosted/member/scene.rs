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
use crate::schedule::sessions::{self, Session};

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
    if let Err(e) = paper(&mut tx, &one).await {
        tracing::error!(error = %e, "the member of a demo has no paper to sign");
    }
    let usual = came(&mut tx, &one).await.unwrap_or_else(|e| {
        tracing::error!(error = %e, "the member of a demo has no class they usually take");
        Vec::new()
    });
    let together = together(&mut tx, &one).await.unwrap_or_else(|e| {
        tracing::error!(error = %e, "the member of a demo has no class that a child can have as well");
        Vec::new()
    });
    // What they can book by themselves stays free.
    let kept: Vec<Uuid> = usual.into_iter().chain(together).collect();
    if let Err(e) = bookings(&mut tx, &one, &actor, &kept).await {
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
    plan_id: Uuid,
    has_card: bool,
}

/// Whoever holds a membership and pays it alone, a parent whose membership is for a child as well before others, at the club with the most to do. Only what cannot be made is
/// asked here. The rest is a wish and made where it is missing: a paper of a child to sign, nothing owed, a card that works, a child with lessons.
async fn pick(tx: &mut PgConnection) -> Result<Option<One>> {
    Ok(sqlx::query_as(
        "SELECT x.id, x.name, x.club_id, x.account_id, x.plan_id, x.has_card FROM (
           SELECT p.id, p.first_name || ' ' || p.last_name AS name, m.club_id, a.id AS account_id, m.plan_id, m.commitment_ends_on, m.starts_on <= platform.today(m.club_id) - 35 AS long,
             EXISTS (SELECT 1 FROM billing.payment_method w WHERE w.account_id = a.id AND w.is_default AND w.ended_at IS NULL AND w.kind = 'card' AND w.provider = 'demo'
               AND w.token_ref !~ '_(declined|expired|stolen|silent|pending)$' AND (w.expires_on IS NULL OR w.expires_on > platform.today(m.club_id) + 40)) AS has_card,
             (SELECT coalesce(sum(l.amount_minor), 0) FROM billing.ledger_entry l WHERE l.account_id = a.id AND l.ledger_code = 'receivable') = 0 AS owes_nothing,
             (SELECT count(*) FROM bookings.session s WHERE s.club_id = m.club_id AND s.state = 'published' AND s.starts_at > now()) AS to_do,
             k.children, k.lessons, k.on_it, k.unsigned
           FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN people.person p ON p.id = a.person_id JOIN platform.club c ON c.id = m.club_id
           CROSS JOIN LATERAL (SELECT count(*) AS children, count(*) FILTER (WHERE EXISTS (SELECT 1 FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
               WHERE b.person_id = y.id AND b.state = 'booked' AND s.starts_at > now())) AS lessons,
               count(*) FILTER (WHERE EXISTS (SELECT 1 FROM memberships.membership_person o WHERE o.membership_id = m.id AND o.person_id = y.id AND o.ends_on IS NULL)) AS on_it,
               count(*) FILTER (WHERE NOT EXISTS (SELECT 1 FROM documents.document d WHERE d.person_id = y.id AND d.kind = 'waiver' AND d.signed_name IS NOT NULL)) AS unsigned
             FROM people.relationship r JOIN people.person y ON y.id = r.to_person_id WHERE r.from_person_id = p.id AND r.rights @> ARRAY['view', 'book_for', 'sign_for']
               AND y.status = 'active' AND NOT people.is_adult(y)) k
           WHERE m.state = 'active' AND m.ends_on IS NULL AND m.starts_on <= platform.today(m.club_id) AND p.status = 'active' AND people.is_adult(p) AND p.home_club_id = m.club_id
             AND c.state = 'open' AND c.name <> $1 AND platform.may_charge(m.club_id, p.id)
             AND EXISTS (SELECT 1 FROM memberships.membership_person mp WHERE mp.membership_id = m.id AND mp.person_id = p.id AND mp.ends_on IS NULL)
             AND NOT EXISTS (SELECT 1 FROM memberships.membership_share h WHERE h.membership_id = m.id)
             AND NOT EXISTS (SELECT 1 FROM billing.split h WHERE h.membership_id = m.id)
             AND NOT EXISTS (SELECT 1 FROM people.block b WHERE b.person_id = p.id AND b.lifted_at IS NULL)
             AND NOT EXISTS (SELECT 1 FROM memberships.membership_freeze f WHERE f.membership_id = m.id AND (f.ends_on IS NULL OR f.ends_on >= platform.today(m.club_id)))) x
         ORDER BY x.children BETWEEN 1 AND 3 DESC, x.on_it > 0 DESC, x.to_do DESC, x.long DESC, x.unsigned > 0 DESC, x.owes_nothing DESC, x.has_card DESC, x.lessons > 0 DESC, x.commitment_ends_on NULLS FIRST, x.id LIMIT 1",
    )
    .bind(NOT_MOVED)
    .fetch_optional(tx)
    .await?)
}

/// A paper to sign. Where every child's is signed, the club asks for its house rules as well, from the adults on this plan.
async fn paper(tx: &mut PgConnection, one: &One) -> Result<()> {
    let mut tx = tx.begin().await?;
    let children: Vec<Uuid> = sqlx::query_scalar("SELECT r.to_person_id FROM people.relationship r WHERE r.from_person_id = $1 AND 'sign_for' = ANY(r.rights)")
        .bind(one.id)
        .fetch_all(&mut *tx)
        .await?;
    let everybody: Vec<Uuid> = children.into_iter().chain([one.id]).collect();
    if papers::open(&mut tx, one.id, &everybody).await?.is_empty() {
        sqlx::query(
            "INSERT INTO documents.requirement (id, template_id, club_id, plan_id, age_from, signer)
             SELECT gen_random_uuid(), t.id, $1, $2, 18, 'self' FROM documents.template t WHERE t.kind = 'form' AND documents.live_version(t.id, platform.today($1)) IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM documents.document d WHERE d.template_id = t.id AND d.person_id = $3) ORDER BY t.id LIMIT 1",
        )
        .bind(one.club_id)
        .bind(one.plan_id)
        .bind(one.id)
        .execute(&mut *tx)
        .await?;
        if papers::open(&mut tx, one.id, &everybody).await?.is_empty() {
            return Err(Error::conflict("No paper of this club is left for them to sign."));
        }
    }
    Ok(tx.commit().await?)
}

/// At most so many classes that two can book are kept free.
const KEPT: usize = 3;
/// There are at least so many where the week has them, so that one is left after the first is booked.
const MADE: usize = 2;

/// The classes of the next days that have room for the member and a child of theirs, and that both may book, each at its own time. Where there are too few, room is made.
async fn together(tx: &mut PgConnection, one: &One) -> Result<Vec<Uuid>> {
    let mut tx = tx.begin().await?;
    let all: Vec<(Uuid, Uuid, bool)> = sqlx::query_as(
        "SELECT s.id, y.id, s.taken + 2 <= s.capacity AND NOT EXISTS (SELECT 1 FROM bookings.booking b WHERE b.session_id = s.id AND b.state <> 'cancelled'
             AND (b.person_id = $2 OR b.person_id IN (SELECT f.to_person_id FROM people.relationship f WHERE f.from_person_id = $2))) AS free
         FROM people.relationship r JOIN people.person y ON y.id = r.to_person_id AND y.status = 'active' AND NOT people.is_adult(y)
           JOIN bookings.session s ON s.club_id = $1 AND s.state = 'published' AND s.offering_id IS NULL
             AND s.starts_at BETWEEN now() + interval '28 hours' AND now() + interval '6 days'
           JOIN bookings.activity_at t ON t.id = s.activity_id AND t.club_id = s.club_id
         WHERE r.from_person_id = $2 AND 'book_for' = ANY(r.rights) AND (t.min_age IS NULL OR t.min_age <= extract(year FROM age(s.on_date, y.birth_date)))
         ORDER BY free DESC, s.waiting, s.starts_at, s.id, y.id",
    )
    .bind(one.club_id)
    .bind(one.id)
    .fetch_all(&mut *tx)
    .await?;
    let (mut both, mut could): (Vec<Session>, Vec<(Session, Uuid)>) = (Vec::new(), Vec::new());
    let apart = |both: &[Session], s: &Session| both.iter().all(|b| b.ends_at <= s.starts_at || b.starts_at >= s.ends_at);
    for (class, child, free) in all {
        // The free ones come first. A few of the others are enough to make room in one.
        if both.len() == KEPT || (!free && (both.len() >= MADE || could.len() >= 8)) {
            break;
        }
        let s = sessions::one(&mut tx, class).await?;
        if !apart(&both, &s) {
            continue;
        }
        let mut stops = standing(&mut tx, &s, one.id).await?.1;
        if stops.iter().all(|r| r.code == "busy") {
            stops.extend(standing(&mut tx, &s, child).await?.1);
        }
        match (stops.is_empty(), stops.iter().all(|r| r.code == "busy")) {
            (true, _) if free => both.push(s),
            (_, true) => could.push((s, child)),
            _ => {}
        }
    }
    for (class, child) in could {
        if both.len() >= MADE {
            break;
        }
        if !apart(&both, &class) {
            continue;
        }
        // The places that the history of the demo took: of the family in this class, and of these two at the same time. A lesson of a program stays.
        let theirs: Vec<(Uuid, bool)> = sqlx::query_as(
            "SELECT b.id, b.enrolment_id IS NOT NULL FROM bookings.session s JOIN bookings.session o ON o.starts_at < s.ends_at AND o.ends_at > s.starts_at JOIN bookings.booking b ON b.session_id = o.id
             WHERE s.id = $1 AND b.state <> 'cancelled' AND (b.person_id IN ($2, $3) OR (o.id = s.id AND b.person_id IN (SELECT f.to_person_id FROM people.relationship f WHERE f.from_person_id = $2)))",
        )
        .bind(class.id)
        .bind(one.id)
        .bind(child)
        .fetch_all(&mut *tx)
        .await?;
        if theirs.iter().any(|b| b.1) {
            continue;
        }
        let ids: Vec<Uuid> = theirs.into_iter().map(|b| b.0).collect();
        sqlx::query("UPDATE bookings.booking SET state = 'cancelled', cancelled_at = now(), version = version + 1, updated_at = now() WHERE id = ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE bookings.session SET capacity = greatest(capacity, taken + 2) WHERE id = $1").bind(class.id).execute(&mut *tx).await?;
        both.push(class);
    }
    tx.commit().await?;
    if both.is_empty() { Err(Error::conflict("No class of the next days is for an adult and a child.")) } else { Ok(both.into_iter().map(|s| s.id).collect()) }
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

/// The last weeks of a member who comes often: three kinds of class, each on its own weekday, all of them covered. Answers the next dates of what they usually take.
/// Some people of the demo missed every class they had booked, and nearly every day. So a day with another class is good enough, at another time.
async fn came(tx: &mut PgConnection, one: &One) -> Result<Vec<Uuid>> {
    let mut tx = tx.begin().await?;
    let slots: Vec<(Uuid, i32, Vec<Uuid>)> = sqlx::query_as(
        "SELECT a.group_id, extract(isodow FROM s.on_date)::int, array_agg(s.id ORDER BY s.starts_at DESC)
         FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id JOIN bookings.activity_kind k ON k.code = a.kind AND k.books = 'place' AND NOT a.picks_spot
           JOIN bookings.activity_at t ON t.id = s.activity_id AND t.club_id = s.club_id JOIN platform.club c ON c.id = s.club_id
         WHERE s.club_id = $1 AND s.state = 'published' AND s.offering_id IS NULL AND s.taken < s.capacity AND s.ends_at < now() AND s.starts_at > now() - interval '35 days'
           AND coalesce(t.min_age, 0) <= 18 AND t.max_age IS NULL
           AND NOT EXISTS (SELECT 1 FROM bookings.booking b JOIN bookings.session o ON o.id = b.session_id WHERE b.person_id = $2 AND b.state <> 'cancelled'
             AND (o.id = s.id OR (o.starts_at < s.ends_at AND o.ends_at > s.starts_at) OR (b.state = 'attended' AND o.activity_id = s.activity_id)))
           AND EXISTS (SELECT 1 FROM bookings.session n WHERE n.activity_id = s.activity_id AND n.club_id = s.club_id AND n.state = 'published' AND n.offering_id IS NULL
             AND n.taken < n.capacity AND extract(isodow FROM n.on_date) = extract(isodow FROM s.on_date)
             AND platform.local(n.starts_at, c.zone_moments, c.zone_offsets)::time = platform.local(s.starts_at, c.zone_moments, c.zone_offsets)::time AND n.starts_at > now() + interval '28 hours' AND n.starts_at < now() + interval '8 days')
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
        let mut past = Vec::new();
        let mut covered_by = "";
        for id in ids {
            let s = sessions::one(&mut tx, id).await?;
            covered_by = match standing(&mut tx, &s, one.id).await?.0 {
                Some(Cover::Membership(_)) => "membership",
                Some(Cover::Open) => "open",
                // Before this one they were no member yet.
                _ => break,
            };
            past.push(id);
            if past.len() == 3 {
                break;
            }
        }
        if past.len() < 2 {
            continue;
        }
        sqlx::query(
            "INSERT INTO bookings.booking (id, session_id, person_id, state, covered_by, created_at)
             SELECT gen_random_uuid(), s.id, $2, 'attended', $3, s.starts_at - interval '2 days' FROM bookings.session s WHERE s.id = ANY($1)",
        )
        .bind(&past)
        .bind(one.id)
        .bind(covered_by)
        .execute(&mut *tx)
        .await?;
        taken.push((group, day));
    }
    let next = usual(&mut tx, one).await?;
    tx.commit().await?;
    if next.is_empty() { Err(Error::conflict("Nothing they came to comes again.")) } else { Ok(next) }
}

/// The next dates of what they came to at least twice, as Home shows them, where they can have a place.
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
         WHERE n.room AND n.starts_at BETWEEN now() + interval '28 hours' AND now() + interval '13 days' ORDER BY n.starts_at",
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
async fn bookings(tx: &mut PgConnection, one: &One, actor: &Value, kept: &[Uuid]) -> Result<()> {
    let near: Vec<(Uuid, Uuid, NaiveDate, bool)> = sqlx::query_as(
        "SELECT s.id, s.activity_id, s.on_date, s.taken >= s.capacity FROM bookings.session s
         WHERE s.club_id = $1 AND s.state = 'published' AND s.offering_id IS NULL AND (s.taken < s.capacity OR s.waiting < s.waitlist_size)
           AND s.starts_at BETWEEN now() + interval '26 hours' AND now() + interval '6 days'
           AND NOT EXISTS (SELECT 1 FROM bookings.session t WHERE t.id = ANY($2) AND t.starts_at < s.ends_at AND t.ends_at > s.starts_at)
         ORDER BY s.starts_at, s.id LIMIT 90",
    )
    .bind(one.club_id)
    .bind(kept)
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
    if booked.is_empty() { Err(Error::conflict("No class of the next days can be booked for them.")) } else { Ok(()) }
}
