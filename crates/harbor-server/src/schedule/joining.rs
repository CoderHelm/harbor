//! What two records of one person have twice in the schedule, and how twice becomes once.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde_json::json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::{By, bookings, event, programs, sessions};
use crate::error::Result;

const REASON: &str = "Two records of one person were made one.";

/// What there is to know before two records become one.
#[derive(Default)]
pub struct Twice {
    /// Only a person can decide these, in the program that is named.
    pub stops: Vec<(String, Uuid)>,
    pub settles: Vec<String>,
    pub doubts: Vec<String>,
}

/// Two bookings of one session. The one that says most about what happened is kept.
#[derive(FromRow)]
struct Booked {
    session_id: Uuid,
    name: String,
    on_date: NaiveDate,
    in_program: bool,
    kept: Uuid,
    kept_state: String,
    given_up: Uuid,
    given_state: String,
    version: i32,
    pack_used: bool,
}

async fn booked(db: &mut PgConnection, keep: Uuid, gone: Uuid) -> Result<Vec<Booked>> {
    Ok(sqlx::query_as(
        "WITH both_of AS (
           SELECT b.*, row_number() OVER (PARTITION BY session_id ORDER BY array_position(ARRAY['attended', 'no_show', 'booked', 'waiting'], state),
             enrolment_id IS NULL, pack_used, coalesce(waiting_since, created_at), id) AS place
           FROM bookings.booking b WHERE person_id IN ($1, $2) AND state <> 'cancelled')
         SELECT s.id AS session_id, coalesce(s.title, o.name, a.name) AS name, s.on_date, k.enrolment_id IS NOT NULL AND g.enrolment_id IS NOT NULL AS in_program,
           k.id AS kept, k.state AS kept_state, g.id AS given_up, g.state AS given_state, g.version, g.pack_used
         FROM both_of k JOIN both_of g ON g.session_id = k.session_id AND g.place = 2 JOIN bookings.session s ON s.id = k.session_id
         JOIN bookings.activity a ON a.id = s.activity_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
         WHERE k.place = 1 ORDER BY s.starts_at, s.id",
    )
    .bind(keep)
    .bind(gone)
    .fetch_all(db)
    .await?)
}

/// Two enrollments in one program.
#[derive(FromRow)]
struct Enrolled {
    offering_id: Uuid,
    name: String,
    kept: Uuid,
    given_up: Uuid,
    version: i32,
    both_in: bool,
    differ: bool,
    /// They picked different answers to one choice.
    clash: bool,
    /// What would be given up was billed, so a person decides about the money first.
    billed: bool,
}

async fn enrolled(db: &mut PgConnection, keep: Uuid, gone: Uuid) -> Result<Vec<Enrolled>> {
    Ok(sqlx::query_as(
        "WITH both_of AS (
           SELECT e.*, ARRAY(SELECT part_id FROM bookings.enrolment_part WHERE enrolment_id = e.id ORDER BY part_id) AS parts,
             row_number() OVER (PARTITION BY offering_id ORDER BY state <> 'enrolled', coalesce(waiting_since, created_at), id) AS place
           FROM bookings.enrolment e WHERE person_id IN ($1, $2) AND state <> 'cancelled')
         SELECT o.id AS offering_id, o.name, k.id AS kept, g.id AS given_up, g.version, k.state = 'enrolled' AND g.state = 'enrolled' AS both_in, k.parts <> g.parts AS differ,
           EXISTS (SELECT 1 FROM bookings.offering_part x JOIN bookings.offering_part y ON y.choice = x.choice AND y.id <> x.id WHERE x.id = ANY(k.parts) AND y.id = ANY(g.parts)) AS clash,
           EXISTS (SELECT 1 FROM billing.place WHERE enrolment_id = g.id AND how = 'billed') AS billed
         FROM both_of k JOIN both_of g ON g.offering_id = k.offering_id AND g.place = 2 JOIN bookings.offering o ON o.id = k.offering_id
         WHERE k.place = 1 ORDER BY o.id",
    )
    .bind(keep)
    .bind(gone)
    .fetch_all(db)
    .await?)
}

/// Looks at both records and changes nothing.
pub async fn look(db: &mut PgConnection, keep: Uuid, gone: Uuid) -> Result<Twice> {
    let mut found = Twice::default();
    for e in enrolled(db, keep, gone).await? {
        let name = e.name;
        if e.billed {
            found
                .stops
                .push((format!("Both are in {name}, and there is a bill for one of the places. End one of the two enrollments there first."), e.offering_id));
        } else if e.differ && (e.clash || !e.both_in) {
            found
                .stops
                .push((format!("Both are in {name}, with choices that cannot both be kept. End one of the two enrollments there first."), e.offering_id));
        } else if e.differ {
            found.settles.push(format!("Both are in {name}. It becomes one enrollment with the parts of both."));
        } else {
            found.settles.push(format!("Both are in {name}. It becomes one enrollment."));
        }
    }
    let teams: Vec<(Uuid, String, String, String, bool)> = sqlx::query_as(
        "SELECT o.id, o.name, x.name, y.name, x.id = y.id FROM bookings.team_member a JOIN bookings.team_member b ON b.offering_id = a.offering_id
         JOIN bookings.team x ON x.id = a.team_id JOIN bookings.team y ON y.id = b.team_id JOIN bookings.offering o ON o.id = a.offering_id
         WHERE a.person_id = $1 AND b.person_id = $2 AND a.state = 'playing' AND b.state = 'playing' ORDER BY o.id",
    )
    .bind(keep)
    .bind(gone)
    .fetch_all(&mut *db)
    .await?;
    for (program, league, one, two, same) in teams {
        if same {
            found.settles.push(format!("Both play for {one}. It becomes one place in the team."));
        } else {
            found.stops.push((format!("In {league} one plays for {one} and the other for {two}. Take one of them off the team there first."), program));
        }
    }

    let (mut classes, mut came) = (Vec::new(), Vec::new());
    for b in booked(db, keep, gone).await? {
        let (name, on) = (b.name, b.on_date);
        if (b.kept_state.as_str(), b.given_state.as_str()) == ("attended", "attended") {
            came.push(format!("Both came to {name} on {on}."));
        }
        if b.in_program {
            continue;
        }
        let mut says = match (b.kept_state.as_str(), b.given_state.as_str()) {
            ("waiting", _) => format!("Both are on the waitlist of {name} on {on}. The earlier place in line is kept."),
            (_, "waiting") => format!("One has a place in {name} on {on} and the other is on its waitlist. The place is kept."),
            _ => format!("Both are booked into {name} on {on}. One place is given up."),
        };
        if b.pack_used {
            says.push_str(" The session goes back to the pack.");
        }
        classes.push(says);
    }
    const MOST: usize = 5;
    let more = classes.len().saturating_sub(MOST);
    found.settles.extend(classes.into_iter().take(MOST));
    if more > 0 {
        found.settles.push(format!("The same for {more} more {}.", if more == 1 { "class" } else { "classes" }));
    }
    let levels: Vec<(String,)> = sqlx::query_as(
        "SELECT l.name FROM bookings.person_level a JOIN bookings.person_level b ON b.level_id = a.level_id JOIN bookings.level l ON l.id = a.level_id
         WHERE a.person_id = $1 AND b.person_id = $2 ORDER BY l.group_id, l.rank",
    )
    .bind(keep)
    .bind(gone)
    .fetch_all(&mut *db)
    .await?;
    found.settles.extend(levels.into_iter().map(|(level,)| format!("Both passed {level}. The earlier day is kept.")));

    // One person is never in two places.
    let apart: Vec<(String, String, NaiveDate)> = sqlx::query_as(
        "SELECT coalesce(s.title, x.name), coalesce(t.title, y.name), s.on_date FROM bookings.booking a JOIN bookings.session s ON s.id = a.session_id
         JOIN bookings.booking b ON b.person_id = $2 AND b.state IN ('booked', 'attended') JOIN bookings.session t ON t.id = b.session_id
         JOIN bookings.activity x ON x.id = s.activity_id JOIN bookings.activity y ON y.id = t.activity_id
         WHERE a.person_id = $1 AND a.state IN ('booked', 'attended') AND s.id <> t.id AND s.state <> 'cancelled' AND t.state <> 'cancelled'
           AND s.starts_at < t.ends_at AND t.starts_at < s.ends_at ORDER BY s.starts_at DESC, s.id LIMIT 3",
    )
    .bind(keep)
    .bind(gone)
    .fetch_all(&mut *db)
    .await?;
    found.doubts.extend(came.into_iter().rev().take(3));
    found.doubts.extend(apart.into_iter().map(|(one, two, on)| format!("They are in two classes at the same time on {on}: {one} and {two}.")));
    Ok(found)
}

/// Holds what both have a part in. Comes before the people are held, because a booking holds its session first too.
pub async fn hold(tx: &mut PgConnection, keep: Uuid, gone: Uuid) -> Result<()> {
    let both = "SELECT offering_id FROM bookings.enrolment WHERE person_id IN ($1, $2) AND state <> 'cancelled' GROUP BY offering_id HAVING count(*) > 1";
    for sql in [
        format!("SELECT 1 FROM bookings.offering WHERE id IN ({both}) ORDER BY id FOR UPDATE"),
        format!(
            "SELECT 1 FROM bookings.session WHERE id IN (SELECT session_id FROM bookings.booking WHERE person_id IN ($1, $2) AND state <> 'cancelled' GROUP BY session_id HAVING count(*) > 1)
               OR (offering_id IN ({both}) AND starts_at > now()) ORDER BY id FOR UPDATE"
        ),
    ] {
        sqlx::query(crate::db::fixed(sql)).bind(keep).bind(gone).execute(&mut *tx).await?;
    }
    Ok(())
}

/// Places that came free, for whoever is next.
#[derive(Default)]
pub struct Freed {
    sessions: Vec<Uuid>,
    offerings: Vec<Uuid>,
}

/// Makes once of everything both records have, and moves the levels and teams. The other tables can then simply change their person.
pub async fn settle(tx: &mut PgConnection, by: &By, moved: &mut BTreeMap<String, u64>, keep: Uuid, gone: Uuid) -> Result<Freed> {
    let mut freed = Freed::default();
    for b in booked(tx, keep, gone).await? {
        bookings::refund(tx, b.given_up).await?;
        sqlx::query(
            "UPDATE bookings.booking SET state = 'cancelled', cancelled_at = now(), late = false, penalty = NULL, fee_minor = NULL, reason = $2, version = version + 1, updated_at = now() WHERE id = $1",
        )
        .bind(b.given_up)
        .bind(REASON)
        .execute(&mut *tx)
        .await?;
        let data = json!({ "session_id": b.session_id, "person_id": keep, "kept_id": b.kept });
        event(tx, by, "booking.cancelled", ("booking", b.given_up), b.version + 1, data).await?;
        freed.sessions.push(b.session_id);
    }
    for e in enrolled(tx, keep, gone).await? {
        for sql in [
            "UPDATE bookings.enrolment_part p SET enrolment_id = $1 WHERE enrolment_id = $2 AND NOT EXISTS (SELECT 1 FROM bookings.enrolment_part WHERE enrolment_id = $1 AND part_id = p.part_id)",
            "UPDATE bookings.booking SET enrolment_id = $1 WHERE enrolment_id = $2",
            "UPDATE bookings.enrolment k SET starts_on = CASE WHEN g.starts_on IS NOT NULL THEN least(k.starts_on, g.starts_on) END, version = k.version + 1, updated_at = now()
               FROM bookings.enrolment g WHERE k.id = $1 AND g.id = $2 AND k.state = g.state",
        ] {
            sqlx::query(sql).bind(e.kept).bind(e.given_up).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE bookings.enrolment SET state = 'cancelled', reason = $2, version = version + 1, updated_at = now() WHERE id = $1")
            .bind(e.given_up)
            .bind(REASON)
            .execute(&mut *tx)
            .await?;
        let data = json!({ "offering_id": e.offering_id, "person_id": keep, "kept_id": e.kept });
        event(tx, by, "enrolment.cancelled", ("enrolment", e.given_up), e.version + 1, data).await?;
        freed.offerings.push(e.offering_id);
    }

    // On one team twice, the stronger answer stays. The second row stays with the closed record.
    let teams: Vec<(Uuid, Uuid, String, bool)> = sqlx::query_as(
        "SELECT k.id, g.id, g.state, array_position(o.states, g.state) < array_position(o.states, k.state)
         FROM bookings.team_member k JOIN bookings.team_member g ON g.team_id = k.team_id, (VALUES (ARRAY['playing', 'invited', 'declined', 'left'])) o(states)
         WHERE k.person_id = $1 AND g.person_id = $2",
    )
    .bind(keep)
    .bind(gone)
    .fetch_all(&mut *tx)
    .await?;
    for (kept, other, state, stronger) in teams {
        sqlx::query("UPDATE bookings.team_member SET state = 'left', updated_at = now() WHERE id = $1").bind(other).execute(&mut *tx).await?;
        if stronger {
            sqlx::query("UPDATE bookings.team_member SET state = $2, updated_at = now() WHERE id = $1").bind(kept).bind(state).execute(&mut *tx).await?;
        }
    }
    // The earlier day goes to the record that is kept, and the later one stays with the closed record.
    sqlx::query(
        "UPDATE bookings.person_level x SET passed_on = y.passed_on, recorded_by = y.recorded_by, offering_id = y.offering_id, note = y.note
         FROM bookings.person_level y, bookings.person_level k, bookings.person_level g
         WHERE k.person_id = $1 AND g.person_id = $2 AND g.level_id = k.level_id AND g.passed_on < k.passed_on
           AND ((x.id = k.id AND y.id = g.id) OR (x.id = g.id AND y.id = k.id))",
    )
    .bind(keep)
    .bind(gone)
    .execute(&mut *tx)
    .await?;
    for (table, sql) in [
        (
            "bookings.team_member",
            "UPDATE bookings.team_member g SET person_id = $1, updated_at = now() WHERE person_id = $2 AND NOT EXISTS (SELECT 1 FROM bookings.team_member WHERE person_id = $1 AND team_id = g.team_id)",
        ),
        (
            "bookings.person_level",
            "UPDATE bookings.person_level g SET person_id = $1 WHERE person_id = $2 AND NOT EXISTS (SELECT 1 FROM bookings.person_level WHERE person_id = $1 AND level_id = g.level_id)",
        ),
    ] {
        let n = sqlx::query(sql).bind(keep).bind(gone).execute(&mut *tx).await?.rows_affected();
        if n > 0 {
            moved.insert(table.into(), n);
        }
    }
    Ok(freed)
}

/// Comes last, when everything belongs to the record that stays: the next in line move up.
pub async fn finish(tx: &mut PgConnection, by: &By, keep: Uuid, freed: Freed) -> Result<()> {
    // Nobody books for themselves on behalf of someone.
    for sql in [
        "UPDATE bookings.booking SET booked_by_id = NULL WHERE person_id = $1 AND booked_by_id = $1",
        "UPDATE bookings.enrolment SET booked_by_id = NULL WHERE person_id = $1 AND booked_by_id = $1",
    ] {
        sqlx::query(sql).bind(keep).execute(&mut *tx).await?;
    }
    for id in freed.offerings {
        programs::promote(tx, by, id).await?;
    }
    for id in freed.sessions {
        // A class that is kept in another system has its waitlist there.
        let (here,): (bool,) =
            sqlx::query_as("SELECT coalesce((SELECT p.makes FROM bookings.pattern p JOIN bookings.session s ON s.pattern_id = p.id WHERE s.id = $1), true)")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        if here && sessions::one(tx, id).await?.offering_id.is_none() {
            bookings::promote(tx, by, id).await?;
        }
    }
    Ok(())
}
