//! What coaches are told when classes go from one to another. Classes settled at once are one message to each of them.
//! It never says why somebody cannot teach.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::facts::{Facts, Happened, To, every_week, moment, names, tame};
use super::prepare::{self, Live};
use crate::access::Club;
use crate::error::Result;

/// Several classes were settled together, and all of them are done.
pub const SETTLED: &str = "cover.settled";

/// Something that was told to a coach and is still so.
#[derive(Serialize, FromRow, ToSchema)]
pub struct CoachNews {
    pub id: Uuid,
    /// `cover_given`, `cover_lost`, `cover_off` or `cover_taken`.
    pub kind: String,
    /// In the language of the coach.
    pub text: String,
    pub said_at: DateTime<Utc>,
}

/// The newest of what somebody was told about classes that are still to come. What they are asked to cover is not among it,
/// because it stands under the classes they could take.
pub async fn news(db: &mut PgConnection, staff: Uuid) -> Result<Vec<CoachNews>> {
    Ok(sqlx::query_as(
        "SELECT id, kind, subject AS text, created_at AS said_at FROM messages.message
         WHERE staff_id = $1 AND kind IN ('cover_given', 'cover_lost', 'cover_off', 'cover_taken') AND NOT test AND created_at > now() - interval '60 days' AND messages.coach_holds(holds)
         ORDER BY id DESC LIMIT 10",
    )
    .bind(staff)
    .fetch_all(db)
    .await?)
}

fn ids(v: &Value) -> Vec<Uuid> {
    v.as_array().into_iter().flatten().filter_map(|i| i.as_str()?.parse().ok()).collect()
}

/// A class one reader hears of, who teaches it now, and the request for it.
struct Said {
    session: Uuid,
    by: Option<Uuid>,
    request: Option<Uuid>,
}

#[derive(FromRow)]
struct Class {
    id: Uuid,
    name: String,
    starts_at: DateTime<Utc>,
    room: Option<String>,
    club_id: Uuid,
    country: String,
}

/// This event alone, or all that were settled together, as far as coaches are told. One of several waits until all are done.
async fn together(db: &mut PgConnection, kind: &Live, e: &Happened) -> Result<(Uuid, Vec<Happened>)> {
    let Some(part) = e.id_in("part_of") else { return Ok((e.id, vec![e.clone()])) };
    if e.kind != SETTLED {
        return Ok((part, vec![]));
    }
    let all: Vec<(Uuid, Uuid, Value)> = sqlx::query_as(
        "SELECT id, subject_id, data FROM platform.outbox_event WHERE type IN ('cover.asked', 'session.covered') AND data ->> 'part_of' = $1 AND type = $2
           AND data -> 'tell' IS DISTINCT FROM 'false' ORDER BY id",
    )
    .bind(part.to_string())
    .bind(&kind.event)
    .fetch_all(db)
    .await?;
    Ok((part, all.into_iter().map(|(id, subject_id, data)| Happened { id, kind: kind.event.clone(), subject_id, data, ..e.clone() }).collect()))
}

/// Coaches who were already told that they could take this class.
async fn asked_before(db: &mut PgConnection, session: Uuid) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT (holds ->> 'coach')::uuid FROM messages.message WHERE kind = 'cover_asked' AND state IN ('sending', 'sent', 'unsure', 'would_send') AND holds -> 'sessions' ? $1",
    )
    .bind(session.to_string())
    .fetch_all(db)
    .await?)
}

/// Writes one kind of message to every coach it concerns. Answers how many it made.
pub async fn tell(tx: &mut PgConnection, kind: &Live, e: &Happened) -> Result<usize> {
    let (part, all) = together(tx, kind, e).await?;
    // Taken off a class that nobody new was put on. Such a coach hears in the same message of what went to others with it.
    let off: BTreeSet<Uuid> = all.iter().filter(|one| one.id_in("instructor_id").is_none()).flat_map(|one| ids(&one.data["instead_of"])).collect();
    let mut readers: BTreeMap<Uuid, Vec<Said>> = BTreeMap::new();
    for one in &all {
        let Some(session) = one.id_in("session_id") else { continue };
        let (by, instead) = (one.id_in("instructor_id"), ids(&one.data["instead_of"]));
        let who: Vec<Uuid> = match kind.key.as_str() {
            "cover_asked" => ids(&one.data["offered_to"]),
            "cover_given" => by.into_iter().collect(),
            "cover_lost" => instead.into_iter().filter(|w| !off.contains(w)).collect(),
            "cover_off" => instead.into_iter().filter(|w| off.contains(w)).collect(),
            _ if by.is_none() => vec![],
            _ => {
                let took_it = one.data["took_it"] == true;
                let asked = asked_before(tx, session).await?.into_iter().filter(|w| !instead.contains(w)).collect::<Vec<_>>();
                asked.into_iter().chain(instead.iter().copied().filter(|_| took_it)).filter(|w| Some(*w) != by).collect()
            }
        };
        let request = (one.kind == "cover.asked").then_some(one.subject_id);
        for w in who.into_iter().collect::<BTreeSet<_>>() {
            readers.entry(w).or_default().push(Said { session, by, request });
        }
    }
    let sessions: Vec<Uuid> = readers.values().flatten().map(|s| s.session).collect::<BTreeSet<_>>().into_iter().collect();
    let classes: Vec<Class> = sqlx::query_as(
        "SELECT s.id, coalesce(s.title, o.name, a.name) AS name, s.starts_at, sp.name AS room, s.club_id, c.country::text AS country
         FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id JOIN platform.club c ON c.id = s.club_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
         LEFT JOIN bookings.space sp ON sp.id = s.space_id WHERE s.id = ANY($1) AND s.starts_at > now() AND s.state <> 'cancelled' ORDER BY s.starts_at, s.id",
    )
    .bind(&sessions)
    .fetch_all(&mut *tx)
    .await?;
    let mut clubs: HashMap<Uuid, Club> = HashMap::new();
    for c in &classes {
        if let Entry::Vacant(new) = clubs.entry(c.club_id) {
            new.insert(Club::read(tx, c.club_id).await?);
        }
    }
    let known: Vec<Uuid> = readers.keys().copied().chain(readers.values().flatten().filter_map(|s| s.by)).collect();
    let known: Vec<(Uuid, String, Option<Uuid>)> =
        sqlx::query_as("SELECT id, name, staff_user_id FROM bookings.instructor WHERE id = ANY($1)").bind(&known).fetch_all(&mut *tx).await?;
    let known: HashMap<Uuid, (String, Option<Uuid>)> = known.into_iter().map(|(id, name, staff)| (id, (tame(&name), staff))).collect();
    let weekly = e.id_in("pattern_id").is_some();
    let mut made = 0;
    for (coach, said) in readers {
        let Some((_, Some(staff))) = known.get(&coach) else { continue };
        let theirs: Vec<(&Class, &Said)> = classes.iter().filter_map(|c| said.iter().find(|s| s.session == c.id).map(|s| (c, s))).collect();
        let Some((first, _)) = theirs.first() else { continue };
        let name = |s: &Said| s.by.and_then(|w| known.get(&w)).map(|w| w.0.clone());
        let when = |c: &Class| clubs.get(&c.club_id).map(|club| moment(club, &c.country, c.starts_at)).unwrap_or_default();
        let mut by: Vec<String> = Vec::new();
        for n in theirs.iter().filter_map(|(_, s)| name(s)) {
            if !by.contains(&n) {
                by.push(n);
            }
        }
        let several_clubs = theirs.iter().any(|(c, _)| c.club_id != first.club_id);
        // Of a change to a whole weekly class, all that is alike is one line.
        let mut lines: Vec<Vec<(&Class, &Said)>> = Vec::new();
        for &(c, s) in &theirs {
            let at = |c: &Class| clubs.get(&c.club_id).map(|club| club.clock(c.starts_at).time());
            let alike = |l: &&mut Vec<(&Class, &Said)>| {
                l.first().is_some_and(|(x, y)| (&x.name, &x.room, x.club_id, at(x), y.by) == (&c.name, &c.room, c.club_id, at(c), s.by))
            };
            match lines.iter_mut().filter(|_| weekly).find(alike) {
                Some(l) => l.push((c, s)),
                None => lines.push(vec![(c, s)]),
            }
        }
        let every = |l: &[(&Class, &Said)]| {
            let all: Vec<_> = l.iter().map(|(c, _)| c.starts_at).collect();
            l.first().and_then(|(c, _)| clubs.get(&c.club_id).map(|club| every_week(club, &c.country, &all))).unwrap_or_default()
        };
        let line = |l: &Vec<(&Class, &Said)>| {
            let (c, s) = l.first()?;
            let club = clubs.get(&c.club_id).filter(|_| several_clubs).map(|club| tame(&club.name));
            let now = name(s).filter(|_| by.len() > 1 || kind.key == "cover_off").map(|n| format!("now {n}"));
            let (when, many) = if l.len() > 1 { (every(l), Some(format!("{} classes", l.len()))) } else { (when(c), None) };
            let parts = [Some(tame(&c.name)), Some(when), many, c.room.as_deref().map(tame), club, now];
            Some(format!("- {}", parts.into_iter().flatten().collect::<Vec<_>>().join(", ")))
        };
        let mut f = Facts::new(Some(first.club_id), To::Staff, Some(*staff));
        let what = match lines.as_slice() {
            _ if theirs.len() == 1 => format!("{} on {}", tame(&first.name), when(first)),
            [one] => format!("{} {}", tame(&first.name), every(one)),
            _ => format!("{} classes", theirs.len()),
        };
        f.say("what", what);
        f.say("classes", lines.iter().filter_map(line).collect::<Vec<_>>().join("\n"));
        f.say("coach", names(by.clone()));
        let is = match kind.key.as_str() {
            "cover_asked" => "asked",
            "cover_given" => "teaches",
            _ => "teaches_not",
        };
        f.holds = Some(json!({
            "coach": coach, "is": is, "sessions": theirs.iter().map(|(c, _)| c.id).collect::<Vec<_>>(), "covers": theirs.iter().filter_map(|(_, s)| s.request).collect::<Vec<_>>(),
        }));
        let around = prepare::around(tx, f.club).await?;
        made += prepare::send(tx, kind, &f, &around, Some(&Happened { id: part, ..e.clone() })).await?;
    }
    Ok(made)
}
