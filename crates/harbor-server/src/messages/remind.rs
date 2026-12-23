//! What is coming up: once for each thing and each time, as an event like any other.

use std::collections::{BTreeSet, HashMap};

use chrono::{Days, Months, NaiveDate, Timelike, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::prepare::live;
use crate::access::Club;
use crate::app::App;
use crate::change::event;
use crate::documents;
use crate::error::Result;
use crate::memberships;

struct Coming {
    kind: &'static str,
    event: &'static str,
    subject: &'static str,
    /// Finds `id`, the time it is `due` as text, and `data`. `$2` is how far ahead the club wants to know. What was
    /// due before a club began to send is not found.
    find: &'static str,
}

/// Everybody a run that is ready will charge, once it is approved where that is needed: the day it begins, and what is taken after their credit.
/// `usual` is what the last run took from them. A run worked out again tells nobody the same twice.
macro_rules! approved {
    () => {
        "SELECT i.id, r.period_start::text AS due, jsonb_build_object('club_id', r.club_id) AS data
   FROM billing.run r JOIN billing.run_item i ON i.run_id = r.id JOIN sending s ON s.club_id = r.club_id
   CROSS JOIN LATERAL (SELECT i.total_minor - greatest(0, -coalesce(sum(amount_minor), 0)) AS amount FROM billing.ledger_entry WHERE account_id = i.account_id AND ledger_code = 'credit') t
   LEFT JOIN LATERAL (SELECT amount_minor AS usual FROM billing.payment WHERE account_id = i.account_id AND cause = 'run' AND state = 'paid' ORDER BY id DESC LIMIT 1) u ON true
   WHERE r.kind = 'bill' AND r.state = 'ready' AND (r.approved_by IS NOT NULL OR NOT r.needs_approval) AND i.state = 'new' AND i.how IN ('card', 'bank') AND t.amount > 0
     AND s.today BETWEEN r.period_start - $2::int AND r.period_start - 1
             AND NOT EXISTS (SELECT 1 FROM messages.reminded m JOIN billing.run_item o ON o.id = m.subject_id JOIN billing.run q ON q.id = o.run_id WHERE m.kind IN ('payment_coming', 'payment_differs')
               AND q.club_id = r.club_id AND q.period_start = r.period_start AND o.account_id = i.account_id AND o.id <> i.id AND o.total_minor = i.total_minor)"
    };
}

const COMING: &[Coming] = &[
    Coming {
        kind: "freeze_ends_soon",
        event: "membership.freeze_ends_soon",
        subject: "membership",
        find: "SELECT m.id, f.ends_on::text AS due, jsonb_build_object('club_id', m.club_id) AS data
           FROM memberships.membership_freeze f JOIN memberships.membership m ON m.id = f.membership_id JOIN sending s ON s.club_id = m.club_id
           WHERE m.state = 'frozen' AND f.starts_on <= f.ends_on - $2::int AND s.today BETWEEN f.ends_on - $2::int AND f.ends_on AND f.ends_on - $2::int >= s.since",
    },
    Coming {
        kind: "renews_soon",
        event: "membership.commitment_ends_soon",
        subject: "membership",
        find: "SELECT m.id, m.commitment_ends_on::text AS due, jsonb_build_object('club_id', m.club_id) AS data
           FROM memberships.membership m JOIN sending s ON s.club_id = m.club_id
           WHERE m.state IN ('active', 'frozen') AND m.ends_on IS NULL AND m.starts_on <= m.commitment_ends_on - $2::int
             AND s.today BETWEEN m.commitment_ends_on - $2::int AND m.commitment_ends_on AND m.commitment_ends_on - $2::int >= s.since",
    },
    // A course has its own message before the first day, so its classes are not reminded of one by one.
    Coming {
        kind: "booking_reminder",
        event: "booking.starts_soon",
        subject: "booking",
        find: "SELECT b.id, c.starts_at::text AS due, jsonb_build_object('session_id', c.id, 'person_id', b.person_id, 'send_at', c.starts_at - make_interval(hours => $2)) AS data
           FROM bookings.booking b JOIN bookings.session c ON c.id = b.session_id JOIN sending s ON s.club_id = c.club_id
           WHERE b.state = 'booked' AND b.enrolment_id IS NULL AND c.state = 'published' AND c.starts_at BETWEEN now() + interval '1 hour' AND now() + make_interval(hours => $2 + 2)
             AND coalesce(b.promoted_at, b.created_at) < c.starts_at - make_interval(hours => $2) AND c.starts_at - make_interval(hours => $2) >= s.sends_from",
    },
    Coming {
        kind: "course_starts_soon",
        event: "enrolment.starts_soon",
        subject: "enrolment",
        find: "SELECT x.id, x.first::text AS due, jsonb_build_object('offering_id', x.offering_id, 'person_id', x.person_id) AS data
           FROM (SELECT e.id, e.offering_id, e.person_id, e.created_at, n.club_id, coalesce(greatest(e.starts_on, p.first), p.first, e.starts_on, n.starts_on) AS first
             FROM bookings.enrolment e JOIN bookings.offering o ON o.id = e.offering_id JOIN bookings.season n ON n.id = o.season_id
             LEFT JOIN LATERAL (SELECT min(op.starts_on) AS first FROM bookings.enrolment_part ep JOIN bookings.offering_part op ON op.id = ep.part_id WHERE ep.enrolment_id = e.id) p ON true
             WHERE e.state = 'enrolled' AND o.state = 'published') x JOIN sending s ON s.club_id = x.club_id
           WHERE s.today BETWEEN x.first - $2::int AND x.first AND x.first - $2::int >= s.since AND x.created_at::date < x.first - $2::int",
    },
    Coming {
        kind: "payment_differs",
        event: "payment.differs",
        subject: "run_item",
        find: concat!(approved!(), " AND u.usual <> t.amount"),
    },
    Coming {
        kind: "payment_coming",
        event: "payment.coming",
        subject: "run_item",
        find: concat!(approved!(), " AND (u.usual IS NULL OR u.usual = t.amount)"),
    },
    Coming {
        kind: "method_ends_soon",
        event: "payment_method.ends_soon",
        subject: "payment_method",
        find: "SELECT p.id, p.expires_on::text AS due, jsonb_build_object('club_id', a.club_id) AS data FROM billing.payment_method p JOIN billing.account a ON a.id = p.account_id JOIN sending s ON s.club_id = a.club_id
           WHERE p.is_default AND s.today BETWEEN p.expires_on - $2::int AND p.expires_on AND p.expires_on - $2::int >= s.since
             AND EXISTS (SELECT 1 FROM memberships.membership m WHERE m.account_id = a.id AND m.state <> 'ended')",
    },
    Coming {
        kind: "paper_reminder",
        event: "sign_link.waiting",
        subject: "sign_link",
        find: "SELECT l.id, l.created_at::date::text AS due, jsonb_build_object('club_id', i.club_id, 'signer_id', l.signer_person_id) AS data
           FROM documents.sign_link l CROSS JOIN LATERAL (SELECT club_id FROM documents.link_item WHERE link_id = l.id AND document_id IS NULL LIMIT 1) i JOIN sending s ON s.club_id = i.club_id
           WHERE l.purpose = 'sign' AND l.handed <> 'desk' AND l.after_link IS NULL AND l.made_by->>'kind' <> 'harbor' AND l.finished_at IS NULL AND l.ended_at IS NULL AND l.created_at + make_interval(days => $2) BETWEEN s.sends_from AND now()",
    },
    // Somebody born on 29 February has theirs on the 28th in the years between.
    Coming {
        kind: "birthday",
        event: "person.birthday",
        subject: "person",
        find: "SELECT DISTINCT ON (p.id) p.id, s.today::text AS due, jsonb_build_object('club_id', m.club_id, 'person_id', p.id) AS data
           FROM people.person p JOIN memberships.membership_person mp ON mp.person_id = p.id JOIN memberships.membership m ON m.id = mp.membership_id JOIN sending s ON s.club_id = m.club_id
           WHERE p.status = 'active' AND people.of_age(p.birth_date) AND m.state IN ('active', 'frozen') AND (mp.ends_on IS NULL OR mp.ends_on >= s.today)
             AND (p.birth_date + make_interval(years => (extract(year FROM s.today) - extract(year FROM p.birth_date))::int))::date = s.today AND $2::int IS NOT NULL
           ORDER BY p.id, (m.club_id IS NOT DISTINCT FROM p.home_club_id) DESC, m.starts_on, m.id",
    },
];

/// The day until which a run may not start, because somebody was told their money is taken on it. It counts for
/// every run of that month, so working it out again does not bring the day forward.
pub async fn told(db: &mut PgConnection, run: Uuid, today: NaiveDate) -> Result<Option<NaiveDate>> {
    Ok(sqlx::query_scalar(
        "SELECT max(m.due::date) FROM messages.reminded m JOIN billing.run_item i ON i.id = m.subject_id JOIN billing.run o ON o.id = i.run_id JOIN billing.run r ON r.club_id = o.club_id AND r.period_start = o.period_start
         WHERE r.id = $1 AND CASE WHEN m.kind IN ('payment_coming', 'payment_differs') THEN m.due::date > $2 ELSE false END",
    )
    .bind(run)
    .bind(today)
    .fetch_one(db)
    .await?)
}

const SENDING: &str = "WITH sending AS (SELECT r.club_id, r.sends_from, r.price_days, (now() AT TIME ZONE c.time_zone)::date AS today, (r.sends_from AT TIME ZONE c.time_zone)::date AS since
   FROM messages.club_rule r JOIN platform.club c ON c.id = r.club_id WHERE r.sends_from <= now())";

/// Looks at everything that comes up. Safe to run at any time and twice at once.
pub async fn run(app: &App) -> Result<()> {
    let actor = json!({ "kind": "clock", "name": "Harbor" });
    let mut db = app.pool.acquire().await?;
    let kinds = live(&mut db).await?;
    drop(db);
    for c in COMING {
        let Some(kind) = kinds.iter().find(|k| k.key == c.kind && k.on) else { continue };
        let mut tx = app.pool.begin().await?;
        let found: Vec<(Uuid, Value)> = sqlx::query_as(crate::db::fixed(format!(
            "{SENDING}, due AS ({}), fresh AS (INSERT INTO messages.reminded (kind, subject_id, due) SELECT $1, id, due FROM due ON CONFLICT DO NOTHING RETURNING subject_id, due)
             SELECT d.id, d.data FROM due d JOIN fresh f ON f.subject_id = d.id AND f.due = d.due",
            c.find
        )))
        .bind(c.kind)
        .bind(kind.ahead.unwrap_or(0))
        .fetch_all(&mut *tx)
        .await?;
        for (id, data) in found {
            event(&mut tx, &actor, c.event, (c.subject, id), 1, data).await?;
        }
        tx.commit().await?;
    }
    if kinds.iter().any(|k| k.key == "price_will_change" && k.on) {
        prices_change(app, &actor).await?;
    }
    if let Some(k) = kinds.iter().find(|k| k.key == "paper_runs_out" && k.on) {
        papers_run_out(app, &actor, k.ahead.unwrap_or(0)).await?;
    }
    if kinds.iter().any(|k| k.key == "staff_day" && k.on) {
        staff_day(app, &actor).await?;
    }
    Ok(())
}

/// The next price of each membership that will have another one, also when a price for a while ends. A price
/// decided late is written about at once. A new plan brings its price along and has a message of its own.
async fn prices_change(app: &App, actor: &Value) -> Result<()> {
    let mut after = Uuid::nil();
    loop {
        let some: Vec<(Uuid, Uuid, i32, NaiveDate, NaiveDate)> = sqlx::query_as(crate::db::fixed(format!(
            "{SENDING} SELECT m.id, m.club_id, s.price_days, s.today, s.since FROM memberships.membership m JOIN sending s ON s.club_id = m.club_id
             WHERE m.id > $1 AND m.state <> 'ended' AND (
               EXISTS (SELECT 1 FROM memberships.membership_change c WHERE c.membership_id = m.id AND c.state = 'scheduled' AND c.effective_on BETWEEN s.today + 1 AND s.today + s.price_days)
               OR EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.ends_on BETWEEN s.today AND s.today + s.price_days - 1)
               OR EXISTS (SELECT 1 FROM memberships.brought_price b WHERE b.membership_id = m.id
                 AND (b.starts_on BETWEEN s.today + 1 AND s.today + s.price_days OR b.ends_on BETWEEN s.today AND s.today + s.price_days - 1)))
             ORDER BY m.id LIMIT 500"
        )))
        .bind(after)
        .fetch_all(&app.pool)
        .await?;
        let Some(last) = some.last() else { return Ok(()) };
        after = last.0;
        let mut tx = app.pool.begin().await?;
        let ids: Vec<Uuid> = some.iter().map(|m| m.0).collect();
        let mut prices: HashMap<Uuid, _> = memberships::prices(&mut tx, &ids).await?.into_iter().collect();
        for (id, club, ahead, today, since) in some {
            let prices = match prices.remove(&id) {
                Some(Ok(prices)) => prices,
                Some(Err(e)) => {
                    tracing::error!(error = %e, membership = %id, "nobody was told of its next price");
                    continue;
                }
                None => continue,
            };
            let [now, next, ..] = prices.as_slice() else { continue };
            let due = next.on - Days::new(ahead.unsigned_abs().into());
            let told_from = next.known_on.map_or(due, |k| k.max(due));
            if now.plan_id == next.plan_id && today >= due && told_from >= since && first_time(&mut tx, "price_will_change", id, &next.on.to_string()).await? {
                event(&mut tx, actor, "membership.price_changes_soon", ("membership", id), 1, json!({ "club_id": club })).await?;
            }
        }
        tx.commit().await?;
    }
}

/// Once a day at each club: which signed papers have to be signed again soon. Papers of one person that run out on one
/// day are one message.
async fn papers_run_out(app: &App, actor: &Value, ahead: i32) -> Result<()> {
    let clubs: Vec<(Uuid, NaiveDate)> = sqlx::query_as(crate::db::fixed(format!(
        "{SENDING} SELECT club_id, since FROM sending s WHERE EXISTS (SELECT 1 FROM documents.requirement r WHERE r.ended_at IS NULL AND r.renew_months IS NOT NULL AND (r.club_id IS NULL OR r.club_id = s.club_id))"
    )))
    .fetch_all(&app.pool)
    .await?;
    for (id, since) in clubs {
        let mut tx = app.pool.begin().await?;
        let club = Club::read(&mut tx, id).await?;
        let (today, ahead) = (club.today(), Days::new(ahead.unsigned_abs().into()));
        if !first_time(&mut tx, "papers_looked_at", id, &today.to_string()).await? {
            continue;
        }
        let members: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT p.id FROM people.person p JOIN memberships.membership_person mp ON mp.person_id = p.id JOIN memberships.membership m ON m.id = mp.membership_id
             WHERE p.status = 'active' AND m.club_id = $1 AND m.state IN ('active', 'frozen', 'pending') AND (mp.ends_on IS NULL OR mp.ends_on >= $2)",
        )
        .bind(id)
        .bind(today)
        .fetch_all(&mut *tx)
        .await?;
        for (person, papers) in documents::running_out(&mut tx, &club, &members, today, today + ahead).await? {
            let mut days: BTreeSet<(NaiveDate, String)> = BTreeSet::new();
            for p in papers {
                let Some(ends) = p.last_signed_on.zip(p.renew_months).and_then(|(d, m)| d.checked_add_months(Months::new(m.unsigned_abs()))) else { continue };
                if ends - ahead >= since && first_time(&mut tx, "paper_runs_out", person, &format!("{ends} {}", p.template_version_id)).await? {
                    days.insert((ends, p.signer));
                }
            }
            for (ends, signer) in days {
                event(
                    &mut tx,
                    actor,
                    "document.runs_out_soon",
                    ("person", person),
                    1,
                    json!({ "person_id": person, "club_id": id, "runs_out_on": ends, "signer": signer }),
                )
                .await?;
            }
        }
        tx.commit().await?;
    }
    Ok(())
}

async fn first_time(tx: &mut PgConnection, kind: &str, subject: Uuid, due: &str) -> Result<bool> {
    let fresh = sqlx::query("INSERT INTO messages.reminded (kind, subject_id, due) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(kind)
        .bind(subject)
        .bind(due)
        .execute(tx)
        .await?;
    Ok(fresh.rows_affected() > 0)
}

/// Once each morning, by the clock of the first club, and only when something needs somebody.
async fn staff_day(app: &App, actor: &Value) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let clubs: Vec<(Uuid,)> = sqlx::query_as("SELECT id FROM platform.club ORDER BY created_at, id").fetch_all(&mut *tx).await?;
    let Some((first,)) = clubs.first() else { return Ok(()) };
    let clock = Club::read(&mut tx, *first).await?.clock(Utc::now());
    if clock.hour() < 7 {
        return Ok(());
    }
    if !first_time(&mut tx, "staff_day", Uuid::nil(), &clock.date().to_string()).await? {
        return Ok(());
    }
    let to_do = needs_somebody(&mut tx).await?;
    if !to_do.is_empty() {
        event(&mut tx, actor, "staff.day_began", ("staff_day", Uuid::now_v7()), 1, json!({ "to_do": to_do })).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Counts only. Who it is about is seen after signing in.
async fn needs_somebody(db: &mut PgConnection) -> Result<Vec<String>> {
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT what, n FROM (VALUES
           (1, 'Messages not delivered since yesterday', (SELECT count(*) FROM messages.message WHERE state IN ('failed', 'unsure', 'came_back') AND created_at > now() - interval '1 day')),
           (2, 'Webhook deliveries that failed since yesterday', (SELECT count(*) FROM platform.webhook_delivery WHERE state = 'failed' AND finished_at > now() - interval '1 day')),
           (3, 'Cash drawers still open from yesterday', (SELECT count(*) FROM desk.drawer WHERE closed_at IS NULL AND opened_at < now() - interval '16 hours')),
           (4, 'Signing links open for more than three days', (SELECT count(*) FROM documents.sign_link WHERE purpose = 'sign' AND made_by->>'kind' <> 'harbor' AND finished_at IS NULL AND ended_at IS NULL AND created_at BETWEEN now() - interval '7 days' AND now() - interval '3 days'))
         ) x (at, what, n) WHERE n > 0 ORDER BY at",
    )
    .fetch_all(db)
    .await?;
    Ok(counts.into_iter().map(|(what, n)| format!("{what}: {n}")).collect())
}
