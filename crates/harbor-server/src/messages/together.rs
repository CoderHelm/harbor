//! What a member is told when several of their classes change or are cancelled at once: one message about all of them.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::facts::{Facts, Happened, To, every_week, first_name, moment, names, tame, written};
use super::kinds;
use super::prepare::{self, Live};
use crate::access::Club;
use crate::error::Result;

/// The last event of what was done at once, one for each person.
pub const ENDED: &str = "booking.several_changed";
/// Events that say nothing by themselves when they carry `together`.
pub const HELD: [&str; 2] = ["booking.session_changed", "booking.cancelled"];

#[derive(FromRow)]
struct Class {
    booking: Uuid,
    session: Uuid,
    club_id: Uuid,
    pattern_id: Option<Uuid>,
    country: String,
    name: String,
    room: Option<String>,
    reason: Option<String>,
    starts_at: DateTime<Utc>,
    coaches: Vec<String>,
}

/// One class as a line says it.
struct Said<'a> {
    class: &'a Class,
    data: &'a Value,
    cancelled: bool,
    /// Where it stood before, in words. Empty when only something else changed.
    was: Vec<String>,
}
impl Said<'_> {
    fn new_coach(&self) -> bool {
        self.data["changed"].as_array().is_some_and(|c| c.iter().any(|w| w == "instructor"))
    }
    fn coach(&self) -> Option<String> {
        names(self.class.coaches.iter().map(|n| tame(n)).collect())
    }
}

/// Writes to the person of this event. A single change reads as if it had been made alone.
pub async fn tell(tx: &mut PgConnection, e: &Happened) -> Result<usize> {
    let ids: Vec<Uuid> = e.data["events"].as_array().into_iter().flatten().filter_map(|i| i.as_str()?.parse().ok()).collect();
    let all: Vec<(Uuid, String, Uuid, Value)> =
        sqlx::query_as("SELECT id, type, subject_id, data FROM platform.outbox_event WHERE id = ANY($1) AND type = ANY($2) ORDER BY id")
            .bind(&ids)
            .bind(&HELD[..])
            .fetch_all(&mut *tx)
            .await?;
    let live: Vec<Live> = prepare::live(tx).await?.into_iter().filter(|k| k.on).collect();
    let mut made = 0;
    let mut several: HashMap<Uuid, (Happened, &Live)> = HashMap::new();
    for (id, kind, subject_id, data) in all {
        let one = Happened { id, kind, subject_type: "booking".into(), subject_id, data, ..e.clone() };
        for k in live.iter().filter(|k| k.event == one.kind) {
            match kinds::find(&k.key) {
                // What a club wrote itself is about one class.
                None => made += Box::pin(prepare::one_event(tx, k, &one)).await?,
                Some(shipped) if (shipped.only)(&one.data) => {
                    several.insert(one.subject_id, (one.clone(), k));
                }
                Some(_) => {}
            }
        }
    }
    let classes: Vec<Class> = sqlx::query_as(
        "SELECT b.id AS booking, s.id AS session, s.club_id, s.pattern_id, c.country::text AS country, coalesce(s.title, o.name, a.name) AS name, sp.name AS room, s.cancel_reason AS reason, s.starts_at,
           ARRAY(SELECT i.name FROM bookings.session_staff st JOIN bookings.instructor i ON i.id = st.instructor_id WHERE st.session_id = s.id AND st.removed_at IS NULL AND st.role <> 'assistant' ORDER BY st.id) AS coaches
         FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id JOIN platform.club c ON c.id = s.club_id JOIN bookings.activity a ON a.id = s.activity_id
         LEFT JOIN bookings.offering o ON o.id = s.offering_id LEFT JOIN bookings.space sp ON sp.id = s.space_id WHERE b.id = ANY($1) AND s.starts_at > now() ORDER BY s.starts_at, s.id",
    )
    .bind(several.keys().copied().collect::<Vec<_>>())
    .fetch_all(&mut *tx)
    .await?;
    let old: Vec<Uuid> = several.values().filter_map(|(one, _)| one.data["was"]["space_id"].as_str()?.parse().ok()).collect();
    let rooms: Vec<(String, String)> = sqlx::query_as("SELECT id::text, name FROM bookings.space WHERE id = ANY($1)").bind(old).fetch_all(&mut *tx).await?;
    let rooms: HashMap<String, String> = rooms.into_iter().map(|(id, name)| (id, tame(&name))).collect();
    // Every club writes for itself.
    let mut clubs: BTreeMap<Uuid, Vec<&Class>> = BTreeMap::new();
    for c in &classes {
        clubs.entry(c.club_id).or_default().push(c);
    }
    let weekly = e.data["weekly"] == true;
    // Where the club switched this message off, each change is told by its own.
    let together = live.iter().any(|k| k.event == ENDED && kinds::find(&k.key).is_some());
    for (club, theirs) in clubs {
        if theirs.len() == 1 || !together {
            for (one, kind) in theirs.iter().filter_map(|c| several.get(&c.booking)) {
                made += Box::pin(prepare::one_event(tx, kind, one)).await?;
            }
        }
        if theirs.len() == 1 {
            continue;
        }
        let club = Club::read(&mut *tx, club).await?;
        let mut facts = words(&club, e.subject_id, &theirs, (&several, &rooms), weekly);
        facts.say("for_whom", first_name(tx, e.subject_id).await?);
        // The first of them stands for all, so that two clubs never take each other's place.
        let Some(id) = theirs.iter().filter_map(|c| several.get(&c.booking)).map(|one| one.0.id).min() else { continue };
        for kind in live.iter().filter(|k| k.event == ENDED) {
            made += Box::pin(prepare::begun(tx, kind, &facts, &Happened { id, ..e.clone() })).await?;
        }
    }
    Ok(made)
}

/// What there is to say about several classes of one club. Weeks of the same class that are alike are one line.
fn words(
    club: &Club,
    person: Uuid,
    classes: &[&Class],
    (happened, rooms): (&HashMap<Uuid, (Happened, &Live)>, &HashMap<String, String>),
    weekly: bool,
) -> Facts {
    let mut lines: Vec<Vec<Said>> = Vec::new();
    for class in classes {
        let Some((one, _)) = happened.get(&class.booking) else { continue };
        let said = Said { class, data: &one.data, cancelled: one.kind == "booking.cancelled", was: before(club, class, &one.data, rooms) };
        let like =
            |s: &Said| (s.class.pattern_id, s.class.name.clone(), s.class.room.clone(), club.clock(s.class.starts_at).time(), s.cancelled, s.was.clone());
        let same = |s: &Said| s.class.coaches == said.class.coaches && s.data["waiting"] == said.data["waiting"] && s.new_coach() == said.new_coach();
        match lines.iter_mut().filter(|_| weekly && class.pattern_id.is_some()).find(|l| l.first().is_some_and(|x| like(x) == like(&said) && same(x))) {
            Some(l) => l.push(said),
            None => lines.push(vec![said]),
        }
    }
    let when = |l: &[Said], room: Option<String>| match l {
        [] => String::new(),
        [one] => format!("on {}", moment(club, &one.class.country, one.class.starts_at)),
        [first, ..] => every_week(club, &first.class.country, &l.iter().map(|s| s.class.starts_at).collect::<Vec<_>>(), room),
    };
    let line = |l: &Vec<Said>| {
        let one = l.first()?;
        let coach = (one.new_coach() && !one.cancelled).then(|| one.coach().map_or_else(|| "no coach yet".to_string(), |c| format!("now with {c}")));
        let parts = [
            Some(format!("{} {}", tame(&one.class.name), when(l, None))),
            (l.len() > 1).then(|| format!("{} classes", l.len())),
            one.class.room.as_deref().filter(|_| !one.cancelled).map(tame),
            (!one.was.is_empty()).then(|| format!("was {}", one.was.join(", "))),
            coach,
            one.cancelled.then(|| "cancelled".into()),
            (one.data["waiting"] == true && !one.cancelled).then(|| "you are on the waitlist".into()),
        ];
        Some(format!("- {}", parts.into_iter().flatten().collect::<Vec<_>>().join(", ")))
    };
    let all_cancelled = lines.iter().flatten().all(|s| s.cancelled);
    let what = match lines.as_slice() {
        [l] => l.first().map(|one| {
            let name = tame(&one.class.name);
            match one.coach() {
                _ if one.cancelled => format!("{name} {} is cancelled", when(l, None)),
                _ if !one.was.is_empty() => format!("{name} is now {}", when(l, one.class.room.as_deref().map(tame))),
                Some(coach) if one.new_coach() => format!("{coach} is teaching {name} {}", when(l, None)),
                _ => format!("{name} {} has changed", when(l, None)),
            }
        }),
        _ if all_cancelled => Some(format!("{} of your classes are cancelled", classes.len())),
        _ => Some(format!("{} of your classes have changed", classes.len())),
    };
    let mut reasons: Vec<&str> = lines.iter().flatten().filter(|s| s.cancelled).filter_map(|s| s.class.reason.as_deref()).collect();
    reasons.dedup();
    let mut f = Facts::new(Some(club.id), To::Person(person), Some(person));
    f.say("what", what);
    f.say("classes", lines.iter().filter_map(line).collect::<Vec<_>>().join("\n"));
    f.say("reason", if let [one] = reasons.as_slice() { Some(tame(one)) } else { None });
    f.holds = Some(json!({ "classes": classes.iter().map(|c| c.session).collect::<Vec<_>>() }));
    f
}

/// The old time and room, only where they are different.
fn before(club: &Club, class: &Class, data: &Value, rooms: &HashMap<String, String>) -> Vec<String> {
    let old = data["was"]["starts_at"].as_str().and_then(|t| t.parse::<DateTime<Utc>>().ok());
    let time = old.map(|at| {
        let clock = club.clock(at);
        if clock.date() == club.clock(class.starts_at).date() {
            format!("at {}", clock.format(written(&class.country).1))
        } else {
            moment(club, &class.country, at)
        }
    });
    let room = data["was"]["space_id"].as_str().and_then(|id| rooms.get(id)).map(|r| format!("in {r}"));
    time.into_iter().chain(room).collect()
}
