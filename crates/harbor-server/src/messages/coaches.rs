//! What coaches are told when their classes go to another, move or are cancelled. What is done at once is one message to each of them.
//! It never says why somebody cannot teach.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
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
    /// `cover_given`, `cover_lost`, `cover_off`, `cover_taken`, `taught_moved` or `taught_cancelled`.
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
         WHERE staff_id = $1 AND kind IN ('cover_given', 'cover_lost', 'cover_off', 'cover_taken', 'taught_moved', 'taught_cancelled') AND NOT test AND created_at > now() - interval '60 days' AND messages.coach_holds(holds)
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
    was: Option<Place>,
    cancelled: bool,
}

/// When and where a class is.
#[derive(Clone, PartialEq, Deserialize)]
struct Place {
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    space_id: Option<Uuid>,
}
impl Place {
    /// As `messages.coach_holds` writes it.
    fn mark(&self) -> String {
        let space = self.space_id.map(|s| format!(" {s}")).unwrap_or_default();
        format!("{} {}{space}", self.starts_at.timestamp(), self.ends_at.timestamp())
    }
    fn minutes(&self) -> i64 {
        (self.ends_at - self.starts_at).num_minutes()
    }
}

#[derive(FromRow)]
struct Class {
    id: Uuid,
    name: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    space_id: Option<Uuid>,
    club_id: Uuid,
    country: String,
}

/// This event alone, or all of this kind that belong to one set. One of several waits until all are done.
async fn together(db: &mut PgConnection, event: &str, e: &Happened) -> Result<(Uuid, Vec<Happened>)> {
    let Some(part) = e.id_in("part_of") else { return Ok((e.id, if e.kind == event { vec![e.clone()] } else { vec![] })) };
    if e.kind != SETTLED {
        return Ok((part, vec![]));
    }
    // Ids are in the order of time. The events of a set lie between its own and the one that ends it, give or take the clocks of two servers.
    let near = |id: Uuid, more: i64| {
        let at = id.get_timestamp().map_or(0, |t| t.to_unix().0 as i64) + more;
        uuid::Builder::from_unix_timestamp_millis(at.max(0) as u64 * 1000, &[0; 10]).into_uuid()
    };
    let all: Vec<(Uuid, Uuid, Value)> = sqlx::query_as(
        "SELECT id, subject_id, data FROM platform.outbox_event WHERE id BETWEEN $3 AND $4 AND data ->> 'part_of' = $1 AND type = $2
           AND data -> 'tell' IS DISTINCT FROM 'false' ORDER BY id",
    )
    .bind(part.to_string())
    .bind(event)
    .bind(near(part, -60))
    .bind(near(e.id, 60))
    .fetch_all(db)
    .await?;
    Ok((part, all.into_iter().map(|(id, subject_id, data)| Happened { id, kind: event.into(), subject_id, data, ..e.clone() }).collect()))
}

/// The classes of a weekly class that was changed as a whole, for those who still teach it. Weeks that were changed on their own are not among them.
async fn weekly_now(db: &mut PgConnection, e: &Happened) -> Result<Vec<(Uuid, Uuid)>> {
    let from = e.data["from"].as_str().and_then(|d| d.parse::<NaiveDate>().ok());
    Ok(sqlx::query_as(
        "SELECT t.instructor_id, s.id FROM bookings.session s JOIN bookings.session_staff t ON t.session_id = s.id AND t.removed_at IS NULL
         WHERE s.pattern_id = $1 AND s.pattern_date >= $2 AND NOT s.by_hand AND s.state <> 'cancelled' AND s.starts_at > now() AND t.instructor_id = ANY($3) ORDER BY s.id",
    )
    .bind(e.id_in("pattern_id"))
    .bind(from)
    .bind(ids(&e.data["moved"]))
    .fetch_all(db)
    .await?)
}

/// Whether the class was changed again before anybody heard of this. The later change says it all.
async fn changed_again(db: &mut PgConnection, e: &Happened) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM platform.outbox_event WHERE routed_at IS NULL AND type = 'session.changed' AND subject_id = $1 AND id > $2 AND data ? 'tells')",
    )
    .bind(e.subject_id)
    .bind(e.id)
    .fetch_one(db)
    .await?)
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

/// Who hears what of this event, or of a set of them. A coach hears of one set in one message, whatever became of each class.
async fn hear(tx: &mut PgConnection, kind: &str, e: &Happened) -> Result<(Uuid, BTreeMap<Uuid, Vec<Said>>)> {
    let mut readers: BTreeMap<Uuid, Vec<Said>> = BTreeMap::new();
    let was = |one: &Happened| Place::deserialize(&one.data["was"]).ok();
    let weekly = e.kind == SETTLED && e.id_in("pattern_id").is_some();
    if kind == "taught_moved" {
        if weekly {
            for (coach, session) in weekly_now(tx, e).await? {
                readers.entry(coach).or_default().push(Said { session, by: None, request: None, was: None, cancelled: false });
            }
            return Ok((e.id_in("part_of").unwrap_or(e.id), readers));
        }
        let (part, all) = together(tx, "session.changed", e).await?;
        for one in &all {
            if part == e.id && changed_again(tx, one).await? {
                continue;
            }
            for w in ids(&one.data["tells"]) {
                readers.entry(w).or_default().push(Said { session: one.subject_id, by: None, request: None, was: was(one), cancelled: false });
            }
        }
        return Ok((part, readers));
    }
    let event = if kind == "cover_asked" { "cover.asked" } else { "session.covered" };
    let (part, all) = together(tx, event, e).await?;
    let mut cancelled: BTreeMap<Uuid, Vec<Said>> = BTreeMap::new();
    if ["cover_lost", "cover_off", "taught_cancelled"].contains(&kind) {
        for one in together(tx, "session.cancelled", e).await?.1 {
            for w in ids(&one.data["tells"]) {
                cancelled.entry(w).or_default().push(Said { session: one.subject_id, by: None, request: None, was: None, cancelled: true });
            }
        }
    }
    let lost = |w: &Uuid| all.iter().any(|one| ids(&one.data["instead_of"]).contains(w));
    if kind == "taught_cancelled" {
        // Whoever stays on a weekly class hears of all its days as they are now, and so of those that are gone.
        let stay: BTreeSet<Uuid> = if weekly { weekly_now(tx, e).await?.into_iter().map(|(w, _)| w).collect() } else { BTreeSet::new() };
        cancelled.retain(|w, _| !lost(w) && !stay.contains(w));
        return Ok((part, cancelled));
    }
    // Taken off a class that nobody new was put on. Such a coach hears in the same message of what went to others or was cancelled with it.
    let off: BTreeSet<Uuid> = all
        .iter()
        .filter(|one| one.id_in("instructor_id").is_none())
        .flat_map(|one| ids(&one.data["instead_of"]))
        .chain(cancelled.keys().copied().filter(|w| lost(w)))
        .collect();
    for one in &all {
        let Some(session) = one.id_in("session_id") else { continue };
        let (by, instead) = (one.id_in("instructor_id"), ids(&one.data["instead_of"]));
        let who: Vec<Uuid> = match kind {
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
        // Whoever no longer teaches it knows it at the time it had.
        let was = was(one).filter(|_| ["cover_lost", "cover_off"].contains(&kind));
        for w in who.into_iter().collect::<BTreeSet<_>>() {
            readers.entry(w).or_default().push(Said { session, by, request, was: was.clone(), cancelled: false });
        }
    }
    if kind == "cover_off" {
        for (w, said) in cancelled {
            if off.contains(&w) {
                readers.entry(w).or_default().extend(said);
            }
        }
    }
    Ok((part, readers))
}

/// Writes one kind of message to every coach it concerns. Answers how many it made.
pub async fn tell(tx: &mut PgConnection, kind: &Live, e: &Happened) -> Result<usize> {
    let (part, readers) = hear(tx, &kind.key, e).await?;
    if readers.is_empty() {
        return Ok(0);
    }
    let moves = kind.key == "taught_moved";
    let sessions: Vec<Uuid> = readers.values().flatten().map(|s| s.session).collect::<BTreeSet<_>>().into_iter().collect();
    let cancelled: Vec<Uuid> = readers.values().flatten().filter(|s| s.cancelled).map(|s| s.session).collect();
    let classes: Vec<Class> = sqlx::query_as(
        "SELECT s.id, coalesce(s.title, o.name, a.name) AS name, s.starts_at, s.ends_at, s.space_id, s.club_id, c.country::text AS country
         FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id JOIN platform.club c ON c.id = s.club_id LEFT JOIN bookings.offering o ON o.id = s.offering_id
         WHERE s.id = ANY($1) AND s.starts_at > now() AND (s.state = 'cancelled') = (s.id = ANY($2)) ORDER BY s.starts_at, s.id",
    )
    .bind(&sessions)
    .bind(&cancelled)
    .fetch_all(&mut *tx)
    .await?;
    let spaces: Vec<Uuid> = classes
        .iter()
        .filter_map(|c| c.space_id)
        .chain(readers.values().flatten().filter_map(|s| s.was.as_ref()?.space_id))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let rooms: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM bookings.space WHERE id = ANY($1)").bind(&spaces).fetch_all(&mut *tx).await?;
    let rooms: HashMap<Uuid, String> = rooms.into_iter().map(|(id, name)| (id, tame(&name))).collect();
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
    let weekly = e.id_in("pattern_id").or(e.id_in("offering_id")).is_some();
    let mut made = 0;
    for (coach, said) in readers {
        let Some((_, Some(staff))) = known.get(&coach) else { continue };
        // Where each class is, or was for whoever no longer teaches it.
        let theirs: Vec<(&Class, &Said, Place)> = classes
            .iter()
            .filter_map(|c| said.iter().find(|s| s.session == c.id).map(|s| (c, s, Place { starts_at: c.starts_at, ends_at: c.ends_at, space_id: c.space_id })))
            // Put back before anybody heard of it.
            .filter(|(_, s, at)| !moves || s.was.as_ref() != Some(at))
            .map(|(c, s, at)| (c, s, s.was.clone().filter(|_| !moves).unwrap_or(at)))
            .collect();
        let Some((first, ..)) = theirs.first() else { continue };
        let name = |s: &Said| s.by.and_then(|w| known.get(&w)).map(|w| w.0.clone());
        let when = |c: &Class, at: &Place| clubs.get(&c.club_id).map(|club| moment(club, &c.country, at.starts_at)).unwrap_or_default();
        let room = |at: &Place| at.space_id.and_then(|r| rooms.get(&r)).cloned();
        let mut by: Vec<String> = Vec::new();
        for n in theirs.iter().filter_map(|(_, s, _)| name(s)) {
            if !by.contains(&n) {
                by.push(n);
            }
        }
        let several_clubs = theirs.iter().any(|(c, ..)| c.club_id != first.club_id);
        // Of a change to a whole weekly class or program, all that is alike is one line.
        type Line<'a> = Vec<&'a (&'a Class, &'a Said, Place)>;
        let mut lines: Vec<Line> = Vec::new();
        for one in &theirs {
            let like = |(c, s, at): &(&Class, &Said, Place)| {
                (c.name.clone(), at.space_id, at.minutes(), c.club_id, clubs.get(&c.club_id).map(|club| club.clock(at.starts_at).time()), s.by, s.cancelled)
            };
            match lines.iter_mut().filter(|_| weekly).find(|l| l.first().is_some_and(|x| like(x) == like(one))) {
                Some(l) => l.push(one),
                None => lines.push(vec![one]),
            }
        }
        let every = |l: &Line, room: Option<String>| {
            let all: Vec<_> = l.iter().map(|(.., at)| at.starts_at).collect();
            l.first().and_then(|(c, ..)| clubs.get(&c.club_id).map(|club| every_week(club, &c.country, &all, room))).unwrap_or_default()
        };
        let line = |l: &Line| {
            let (c, s, at) = l.first()?;
            let club = clubs.get(&c.club_id).filter(|_| several_clubs).map(|club| tame(&club.name));
            let now = name(s).filter(|_| by.len() > 1 || kind.key == "cover_off").map(|n| format!("now {n}"));
            let gone = (s.cancelled && kind.key == "cover_off").then(|| "cancelled".to_string());
            let (on, many) = if l.len() > 1 { (every(l, None), Some(format!("{} classes", l.len()))) } else { (when(c, at), None) };
            let was = s.was.as_ref().filter(|_| moves);
            let long = (moves && was.is_none_or(|w| w.minutes() != at.minutes())).then(|| format!("{} minutes", at.minutes()));
            // Only what is different now.
            let before = was.map(|w| {
                [
                    (w.starts_at != at.starts_at).then(|| when(c, w)),
                    (w.minutes() != at.minutes()).then(|| format!("{} minutes", w.minutes())),
                    (w.space_id != at.space_id).then(|| room(w).unwrap_or_else(|| "without a room".into())),
                ]
            });
            let before = before.map(|b| format!("was {}", b.into_iter().flatten().collect::<Vec<_>>().join(", ")));
            let parts = [Some(tame(&c.name)), Some(on), many, long, room(at), club, now, gone, before];
            Some(format!("- {}", parts.into_iter().flatten().collect::<Vec<_>>().join(", ")))
        };
        let mut f = Facts::new(Some(first.club_id), To::Staff, Some(*staff));
        let what = match lines.as_slice() {
            [one] => one.first().map(|(c, _, at)| {
                let place = room(at).filter(|_| moves);
                if one.len() > 1 {
                    format!("{} {}", tame(&c.name), every(one, place))
                } else {
                    format!("{} on {}{}", tame(&c.name), when(c, at), place.map(|r| format!(" in {r}")).unwrap_or_default())
                }
            }),
            _ => Some(format!("{} classes", theirs.len())),
        };
        f.say("what", what);
        f.say("classes", lines.iter().filter_map(line).collect::<Vec<_>>().join("\n"));
        f.say("coach", names(by.clone()));
        let is = match kind.key.as_str() {
            "cover_asked" => "asked",
            "cover_given" => "teaches",
            "taught_moved" => "moved",
            "taught_cancelled" => "cancelled",
            _ => "teaches_not",
        };
        f.holds = Some(json!({
            "coach": coach, "is": is, "sessions": theirs.iter().map(|(c, ..)| c.id).collect::<Vec<_>>(), "covers": theirs.iter().filter_map(|(_, s, _)| s.request).collect::<Vec<_>>(),
            "at": theirs.iter().filter(|_| moves).map(|(c, _, at)| (c.id.to_string(), json!(at.mark()))).collect::<serde_json::Map<_, _>>(),
        }));
        let around = prepare::around(tx, f.club).await?;
        made += prepare::send(tx, kind, &f, &around, Some(&Happened { id: part, ..e.clone() })).await?;
    }
    Ok(made)
}
