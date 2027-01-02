//! Who may come in while another system decides. A door never waits long: an answer from a moment ago comes first, then
//! the other system itself, and then the desk, or the copy where the club chose that. No answer is never a no, and a yes
//! without one says so.

use std::time::{Duration, Instant};

use chrono::{DateTime, TimeDelta, Utc};
use harbor_core::access::{EntryDecision, is_code};
use harbor_core::acting::{Act, Ask, Counts, Ended, Kind, Word, find};
use harbor_core::phone_code::is_phone_code;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use super::command::{self, Command, New};
use super::{About, Link, Way, their_id, way, way_now, wire};
use crate::access::{Club, Found, blocked, who};
use crate::app::App;
use crate::change::audit;
use crate::error::{Error, Result};
use crate::stock;

/// After so many questions without an answer, nobody waits for one for a while.
const MISSED: i32 = 3;
const QUIET_SECONDS: f64 = 30.0;
/// Nobody stands at a door while a card is given out, so that question may take longer.
const CARD_WAIT: Duration = Duration::from_secs(3);
/// Where asking writes a visit, the same person at the door again this soon is not asked about twice.
const SAME_VISIT: TimeDelta = TimeDelta::seconds(60);
/// At a desk its yes waits so long for somebody who has not come in yet, because a photo is taken first.
const AT_THE_DESK: TimeDelta = TimeDelta::minutes(10);

/// Who said it, and when that was true.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct EntrySaid {
    /// `harbor`, `current_system`, or `copy` when that system did not answer and Harbor used its last imported data.
    pub by: String,
    pub as_of: DateTime<Utc>,
    /// The current system was not asked, because this desk or door has no id there.
    #[serde(default)]
    pub no_door_id: bool,
}

/// What was found out before anything is written.
#[derive(Default)]
pub struct Asked {
    /// Who it is, when that was asked here.
    pub found: Option<Found>,
    /// Empty when Harbor's own rules decide.
    pub decision: Option<EntryDecision>,
    pub said: Option<EntrySaid>,
    /// Harbor's own data decides because nobody answered: what is said when it lets somebody in.
    pub unanswered: Option<String>,
    /// The current system did not say whose code this is. A code that nobody has here may then be somebody's there.
    pub whose_unknown: Option<String>,
}

/// Why somebody was let in by Harbor's data alone.
pub const WITHOUT_ANSWER: &str = "without_answer";

impl Asked {
    fn no(decision: EntryDecision, by: &str, as_of: DateTime<Utc>) -> Self {
        Self { decision: Some(decision), said: Some(EntrySaid { by: by.into(), as_of, no_door_id: false }), ..Self::default() }
    }
    fn nobody(reason: &str, words: String) -> Self {
        Self { found: Some(Found::No(None, EntryDecision::no(reason, words))), ..Self::default() }
    }
    fn here(found: Option<Found>) -> Self {
        Self { found, said: Some(EntrySaid { by: "harbor".into(), as_of: Utc::now(), no_door_id: false }), ..Self::default() }
    }
    /// The decision of the current system, or else Harbor's own, which says so when it lets somebody in without an answer.
    pub fn or(&self, own: EntryDecision) -> EntryDecision {
        match (&self.decision, &self.unanswered) {
            (Some(theirs), _) => theirs.clone(),
            (None, Some(words)) if own.allowed => EntryDecision { reason: WITHOUT_ANSWER.into(), words: words.clone(), ..own },
            _ => own,
        }
    }
    /// The same about a code that nobody has here.
    pub fn or_nobody(&self, own: EntryDecision) -> EntryDecision {
        match &self.whose_unknown {
            Some(words) if own.reason == "unknown" => EntryDecision::no("ask_desk", words.clone()),
            _ => own,
        }
    }
    /// How old the data was that let somebody in without an answer.
    pub fn data_as_of(&self) -> Option<DateTime<Utc>> {
        self.said.as_ref().filter(|_| self.unanswered.is_some()).map(|s| s.as_of)
    }
}

/// Whose something is, by the other system.
enum Theirs {
    Person(Option<String>),
    /// A code of a phone that has ended.
    Old,
}

/// Codes that phones show for the systems clubs are connected to. They are good for seconds, and nobody keeps them.
pub async fn is_their_code(db: &mut PgConnection, text: &str) -> Result<bool> {
    let codes: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT a.connector FROM platform.connected c JOIN platform.app_connection a ON a.id = c.connection_id")
            .fetch_all(db)
            .await?;
    Ok(codes.iter().filter_map(|c| find(c)).any(|c| begins(&c.about(), text)))
}

fn begins(about: &harbor_core::acting::About, text: &str) -> bool {
    about.codes_begin.is_some_and(|b| text.trim().starts_with(b))
}

/// The link, while doors of this club are passed on. A club that switched has none.
async fn door_link(db: &mut PgConnection, club: Uuid) -> Result<Option<Link>> {
    Ok(match way_now(db, About { club, area: "access", person: None, activity: None }).await {
        Ok(Way::There(link)) => Some(*link),
        _ => None,
    })
}

/// Whether another system says who comes in at this club.
pub async fn decides_there(db: &mut PgConnection, club: Uuid) -> Result<bool> {
    Ok(door_link(db, club).await?.is_some())
}

/// A reason that only comes from asking another system.
pub fn is_theirs(reason: &str) -> bool {
    ["refused_there", "ask_desk", "copy_old", "two_people", "not_here_yet"].contains(&reason)
}

/// Where somebody stands.
#[derive(Clone, Copy)]
pub struct At<'a> {
    /// What read the code.
    pub reader: Uuid,
    /// Its id in the current system, or empty.
    pub place: &'a str,
    /// Nobody of the club is there to look.
    pub gate: bool,
}

/// Finds out whose code or card this is and whether they may come in, at a club where another system decides. Anywhere
/// else it says nothing, and the rules here decide.
pub async fn scan(app: &App, club: &Club, at: At<'_>, text: &str) -> Result<Asked> {
    let mut db = app.pool.acquire().await?;
    let Some(link) = door_link(&mut db, club.id).await? else { return Ok(Asked::default()) };
    let until = Instant::now() + Duration::from_millis(u64::try_from(link.door_ms).unwrap_or(3000));
    let here = who(&mut db, text, club.id, Some(at.reader), Utc::now()).await?;
    let about = link.connector.about();
    let person = match &here {
        Some(Found::Person(person, _)) => Some(*person),
        // A card that ended there may be good again, and only that system can say so.
        Some(Found::No(Some(_), _)) if is_card(text) && is_copied(&mut db, text).await? => None,
        Some(_) => return Ok(Asked { found: here, ..Asked::default() }),
        // Something from the shelf, and no person.
        None if stock::by_barcode(&mut db, text, club.id).await?.is_some() => return Ok(Asked::default()),
        None => None,
    };
    // Whoever moved already, or is blocked here, needs nobody else's word.
    if let Some(person) = person
        && harbor_decides(&mut db, club, person).await?
    {
        return Ok(Asked::here(here));
    }
    let known_there = match person {
        Some(_) if is_card(text) => is_copied(&mut db, text).await? || was_given_there(&mut db, text).await?,
        _ => false,
    };
    let ask_whose = about.knows_codes && is_card(text) && !quiet(&mut db, &link).await?;
    let had_by = match person {
        Some(person) => their_id(&mut db, &link.source, "people", person).await?,
        None => None,
    };
    drop(db);

    let whose = async {
        if !ask_whose {
            return Ok(None);
        }
        match ask(app, &link, &Ask::WhoHas { text: text.into(), had_by }, until).await? {
            Some(Word::Person(id)) => Ok(Some(Theirs::Person(id))),
            Some(Word::Old) => Ok(Some(Theirs::Old)),
            _ => Ok::<_, crate::error::Error>(None),
        }
    };
    let Some(person) = person else {
        let theirs = match whose.await? {
            Some(Theirs::Person(Some(theirs))) => theirs,
            Some(Theirs::Old) => return Ok(Asked::nobody("code_old", "This code is old. Open the app again.".into())),
            // The code names a person, and everybody can write a name. So without a word from there it opens nothing.
            None if begins(&about, text) => return Ok(Asked::nobody("ask_desk", format!("{} is not responding. Check this person there.", about.name))),
            Some(Theirs::Person(None)) => return Ok(Asked::default()),
            None if is_card(text) => return Ok(Asked { whose_unknown: Some(cannot_say_whose(&about)), ..Asked::default() }),
            None => return Ok(Asked::default()),
        };
        let Some(person) = our_id(&mut *app.pool.acquire().await?, &link, &theirs).await? else {
            let words = format!("{} has this person, and Harbor does not yet. Check them there.", about.name);
            return Ok(Asked::nobody("not_here_yet", words));
        };
        let asked = decide(app, &link, club, at, person, until).await?;
        ended_there(&mut *app.pool.acquire().await?, &link, text, false).await?;
        return Ok(Asked { found: Some(Found::Person(person, "code")), ..asked });
    };
    // Both are asked at once, so knowing the card here costs nobody any time.
    let (whose, asked) = tokio::join!(whose, decide(app, &link, club, at, person, until));
    let theirs = match whose? {
        None => return Ok(Asked { found: here, ..asked? }),
        Some(Theirs::Old) => return Ok(Asked::nobody("code_old", "This code is old. Open the app again.".into())),
        Some(Theirs::Person(None)) if known_there => {
            // It stays so when that system is silent the next time.
            ended_there(&mut *app.pool.acquire().await?, &link, text, true).await?;
            let no = EntryDecision::no("card_ended", format!("This card is no longer valid in {}.", about.name));
            return Ok(Asked { found: Some(Found::No(Some(person), no)), ..Asked::default() });
        }
        // A card that Harbor gave out itself, and that system never got.
        Some(Theirs::Person(None)) => return Ok(Asked { found: here, ..asked? }),
        Some(Theirs::Person(Some(theirs))) => theirs,
    };
    if our_id(&mut *app.pool.acquire().await?, &link, &theirs).await? == Some(person) {
        return Ok(Asked { found: here, ..asked? });
    }
    tracing::warn!(club = %club.id, "a card belongs to different people here and there");
    let no = EntryDecision::no("two_people", "Harbor and the current system have different people for this code. Confirm the identity of this person.");
    Ok(Asked { found: Some(Found::No(None, no)), ..Asked::default() })
}

/// The same for somebody who was found by name and comes in now.
pub async fn person(app: &App, club: &Club, place: &str, person: Uuid) -> Result<Asked> {
    match door_link(&mut *app.pool.acquire().await?, club.id).await? {
        Some(link) => {
            let until = Instant::now() + Duration::from_millis(u64::try_from(link.door_ms).unwrap_or(3000));
            decide(app, &link, club, At { reader: club.id, place, gate: false }, person, until).await
        }
        None => Ok(Asked::default()),
    }
}

/// The same before they come in: to show it, or so that the door has the answer when they come. Where a question would
/// write a visit nothing is asked, and nobody is told that they may come in.
pub async fn ahead(app: &App, club: &Club, place: &str, who: Uuid) -> Result<Asked> {
    let mut db = app.pool.acquire().await?;
    let Some(link) = door_link(&mut db, club.id).await? else { return Ok(Asked::default()) };
    let about = link.connector.about();
    if about.asking_is_a_visit == Counts::No {
        drop(db);
        return person(app, club, place, who).await;
    }
    if harbor_decides(&mut db, club, who).await? {
        return Ok(Asked::here(None));
    }
    let door = if about.needs_door { place } else { "" };
    if let Some(yes) = kept_yes(&mut db, &link, At { reader: club.id, place, gate: false }, who, door).await? {
        return Ok(yes);
    }
    let no = EntryDecision::no("not_asked", format!("{} is asked when they check in.", about.name));
    Ok(Asked { decision: Some(no), ..Asked::default() })
}

fn cannot_say_whose(about: &harbor_core::acting::About) -> String {
    if about.knows_codes {
        format!("{} is not responding. Check this person there.", about.name)
    } else {
        format!("{} cannot tell Harbor whose card this is. Check this person there.", about.name)
    }
}

/// Why this card cannot be given to this person now. Only the current system knows whom it gave the card to, so without its
/// clear word that nobody has it there, Harbor gives it to nobody.
pub async fn card_taken_there(app: &App, person: Uuid, text: &str) -> Result<Option<Error>> {
    if !is_card(text) {
        return Ok(None);
    }
    let mut db = app.pool.acquire().await?;
    // Clubs of one system share its cards, so one of them is asked.
    let clubs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT ON (c.connection_id) c.club_id FROM platform.connected c JOIN platform.run_by r ON r.club_id = c.club_id
         WHERE 'access' = ANY(c.areas) AND r.area = 'access' AND r.activity_id IS NULL AND r.runner = 'there' ORDER BY c.connection_id, c.club_id",
    )
    .fetch_all(&mut *db)
    .await?;
    let mut links = Vec::new();
    for club in clubs {
        if let Some(link) = door_link(&mut db, club).await? {
            links.push((their_id(&mut db, &link.source, "people", person).await?, link));
        }
    }
    drop(db);
    for (theirs, link) in links {
        let about = link.connector.about();
        if !about.knows_codes {
            return Ok(Some(Error::conflict(format!("{0} cannot tell Harbor whether somebody has this card there. Give out the card in {0}.", about.name))));
        }
        let question = Ask::WhoHas { text: text.into(), had_by: theirs.clone() };
        let no = match ask(app, &link, &question, Instant::now() + CARD_WAIT).await? {
            Some(Word::Person(None)) => continue,
            Some(Word::Person(Some(has))) if Some(&has) == theirs.as_ref() => {
                format!("They already have this card in {}. Harbor gets it with the next import.", about.name)
            }
            Some(Word::Person(Some(_))) => format!("Someone else has this card in {0}. Switch it off in {0} first.", about.name),
            Some(Word::Old) => "This is the code of a phone, and it is only good for a moment. Scan the card.".into(),
            _ => format!("{} is not responding, so Harbor cannot tell whether somebody has this card there. Try again in a moment.", about.name),
        };
        return Ok(Some(Error::conflict(no)));
    }
    Ok(None)
}

/// Somebody a gate let in at this moment.
pub struct AtGate<'a> {
    pub club: &'a Club,
    pub person: Uuid,
    /// The id of the gate in the current system, or empty.
    pub place: &'a str,
    pub at: DateTime<Utc>,
    /// The gate went by its list, because it had no connection.
    pub offline: bool,
}

/// When the data in Harbor was true that let them in, and what the entry log says. Empty where Harbor decides about them.
pub async fn let_in_by_data(db: &mut PgConnection, who: AtGate<'_>) -> Result<Option<(Option<DateTime<Utc>>, String)>> {
    let Some(link) = door_link(&mut *db, who.club.id).await? else { return Ok(None) };
    if harbor_decides(&mut *db, who.club, who.person).await? {
        return Ok(None);
    }
    let as_of: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT max(least(taken_at, finished_at)) FROM platform.import_batch WHERE source = $1 AND state = 'done' AND finished_at <= $2")
            .bind(&link.source)
            .bind(who.at)
            .fetch_one(db)
            .await?;
    let about = link.connector.about();
    let why = match who.offline {
        true => format!("The door had no connection, so {} was not asked.", about.name),
        false if about.needs_door && who.place.is_empty() => format!("This door is not linked to {} yet.", about.name),
        false => format!("{} did not answer.", about.name),
    };
    let old = as_of.map(|t| format!(" The data in Harbor was {} old.", age(who.at - t))).unwrap_or_default();
    Ok(Some((as_of, why + &old)))
}

/// The entry log keeps every visit. That somebody came in without an answer is one for whoever asks later why.
pub async fn note_without_answer(
    tx: &mut PgConnection,
    actor: &Value,
    entry: Uuid,
    club: Uuid,
    person: Option<Uuid>,
    as_of: Option<DateTime<Utc>>,
) -> Result<()> {
    audit(tx, actor, "entry.without_answer", ("entry", entry), person, None, Some(json!({ "club_id": club, "data_as_of": as_of }))).await
}

/// How old something is, as somebody would say it.
fn age(of: TimeDelta) -> String {
    let (n, what) = match (of.num_minutes(), of.num_hours()) {
        (m, _) if m < 1 => return "less than a minute".into(),
        (m, 0) => (m, "minute"),
        (_, h) if h < 48 => (h, "hour"),
        (_, h) => (h / 24, "day"),
    };
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

async fn decide(app: &App, link: &Link, club: &Club, at: At<'_>, person: Uuid, until: Instant) -> Result<Asked> {
    let (about, now) = (link.connector.about(), Utc::now());
    let mut db = app.pool.acquire().await?;
    if harbor_decides(&mut db, club, person).await? {
        return Ok(Asked::here(None));
    }
    let no_door_id = about.needs_door && at.place.is_empty();
    // Only the club can choose otherwise, and only for a gate where nobody could look.
    if no_door_id && !(at.gate && link.gates_without_id) {
        let what = if at.gate { "door" } else { "desk" };
        let no = EntryDecision::no("ask_desk", format!("This {what} is not linked to {0} yet. Check this person in {0}.", about.name));
        return Ok(Asked { decision: Some(no), said: Some(EntrySaid { by: "harbor".into(), as_of: now, no_door_id }), ..Asked::default() });
    }
    let door = if about.needs_door { at.place } else { "" };
    if !no_door_id && let Some(yes) = kept_yes(&mut db, link, at, person, door).await? {
        return Ok(yes);
    }
    let theirs = their_id(&mut db, &link.source, "people", person).await?;
    // While a switch waits for the last answers nothing new is written there, and a question that writes a visit would.
    if about.knows_entry
        && (!link.holding || about.asking_is_a_visit == Counts::No)
        && !no_door_id
        && let Some(theirs) = theirs
        && !quiet(&mut db, link).await?
    {
        drop(db);
        let word = ask(app, link, &Ask::MayEnter { person: theirs, place: at.place.into() }, until).await?;
        db = app.pool.acquire().await?;
        if let Some(Word::Enter { allowed, words }) = word {
            sqlx::query(
                "INSERT INTO access.asked (club_id, person_id, allowed, words, asked_at, door) VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (club_id, person_id, door) DO UPDATE SET allowed = excluded.allowed, words = excluded.words, asked_at = excluded.asked_at
                   WHERE access.asked.asked_at < excluded.asked_at",
            )
            .bind(club.id)
            .bind(person)
            .bind(allowed)
            .bind(&words)
            .bind(now)
            .bind(door)
            .execute(&mut *db)
            .await?;
            let reason = if allowed { "ok" } else { "refused_there" };
            return Ok(Asked::no(EntryDecision { allowed, reason: reason.into(), words, plan: None, until: None }, "current_system", now));
        }
    }
    let Some(as_of) = copy_as_of(&mut db, &link.source).await? else {
        return Ok(Asked::no(EntryDecision::no("ask_desk", format!("{} is not responding. Check this person there.", about.name)), "copy", now));
    };
    if link.without_answer == "desk" && !no_door_id {
        return Ok(Asked::no(EntryDecision::no("ask_desk", format!("{} is not responding. Check this person there.", about.name)), "copy", as_of));
    }
    if now - as_of > TimeDelta::hours(link.copy_hours.into()) {
        return Ok(Asked::no(
            EntryDecision::no(
                "copy_old",
                if no_door_id {
                    "The data in Harbor is out of date.".into()
                } else {
                    format!("{} is not responding, and the data in Harbor is out of date.", about.name)
                },
            ),
            "copy",
            as_of,
        ));
    }
    let why = if no_door_id { format!("This door is not linked to {} yet.", about.name) } else { format!("{} did not answer.", about.name) };
    let unanswered = format!("{why} The data in Harbor is {} old.", age(now - as_of));
    Ok(Asked { said: Some(EntrySaid { by: "copy".into(), as_of, no_door_id }), unanswered: Some(unanswered), ..Asked::default() })
}

/// A yes from a moment ago. Only a yes is remembered, because whoever was refused may have settled it a minute later.
/// Where asking writes a visit, a yes at a desk is good until they came in with it, so that a photo costs no second visit.
async fn kept_yes(db: &mut PgConnection, link: &Link, at: At<'_>, person: Uuid, door: &str) -> Result<Option<Asked>> {
    let visit = link.connector.about().asking_is_a_visit != Counts::No;
    let fresh = if visit { SAME_VISIT } else { TimeDelta::minutes(link.fresh_minutes.into()) };
    let waits = if visit && !at.gate { AT_THE_DESK } else { fresh };
    let now = Utc::now();
    let known: Option<(String, DateTime<Utc>)> = sqlx::query_as(crate::db::fixed(format!(
        "SELECT words, asked_at FROM access.asked a WHERE club_id = $1 AND person_id = $2 AND allowed AND door = $3
           AND (asked_at > $4 OR (asked_at > $5 AND NOT {CAME_IN_SINCE}))"
    )))
    .bind(link.club)
    .bind(person)
    .bind(door)
    .bind(now - fresh)
    .bind(now - waits)
    .fetch_optional(db)
    .await?;
    Ok(known.map(|(words, as_of)| {
        let yes = EntryDecision { allowed: true, reason: "ok".into(), words, plan: None, until: None };
        Asked { decision: Some(yes), said: Some(EntrySaid { by: "current_system".into(), as_of, no_door_id: false }), ..Asked::default() }
    }))
}

/// Whether the answer `a` was used to come in already.
const CAME_IN_SINCE: &str =
    "EXISTS (SELECT 1 FROM access.entry e WHERE e.club_id = a.club_id AND e.person_id = a.person_id AND e.let_in AND e.happened_at >= a.asked_at
  AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id))";

/// Whether Harbor's own rules are the ones that count for this person: they were blocked here, they moved already, or
/// they visit from a club that has.
async fn harbor_decides(db: &mut PgConnection, club: &Club, person: Uuid) -> Result<bool> {
    if !blocked(&mut *db, club.id, &[person], "enter", club.today()).await?.is_empty() {
        return Ok(true);
    }
    let moved = matches!(way_now(&mut *db, About { club: club.id, area: "access", person: Some(person), activity: None }).await, Ok(Way::Here));
    let visits: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
           WHERE mp.person_id = $1 AND m.club_id <> $2 AND m.state <> 'ended' AND platform.runner(m.club_id, 'memberships', $1) IS DISTINCT FROM 'there')",
    )
    .bind(person)
    .bind(club.id)
    .fetch_one(db)
    .await?;
    Ok(moved || visits)
}

/// Whether a code from Harbor can let this person in at their own club. Where another system decides who comes in, it has to know them.
pub async fn takes_codes_for(db: &mut PgConnection, person: Uuid) -> Result<bool> {
    let home: Option<Uuid> = sqlx::query_scalar("SELECT home_club_id FROM people.person WHERE id = $1").bind(person).fetch_optional(&mut *db).await?.flatten();
    let Some(home) = home else { return Ok(true) };
    let Some(link) = door_link(db, home).await? else { return Ok(true) };
    let club = Club::read(&mut *db, home).await?;
    Ok(harbor_decides(&mut *db, &club, person).await? || their_id(db, &link.source, "people", person).await?.is_some())
}

/// The number came from the current system and not from Harbor.
async fn is_copied(db: &mut PgConnection, text: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM access.entry_credential WHERE lower(value) = lower($1))").bind(text.trim()).fetch_one(db).await?)
}

pub fn is_card(text: &str) -> bool {
    !is_code(text) && !is_phone_code(text)
}

/// Harbor gave this card out, and the current system got it as well.
async fn was_given_there(db: &mut PgConnection, text: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM access.entry_credential e JOIN platform.command c ON c.subject_id = e.id AND c.kind = 'give_card' AND c.state = 'done'
           WHERE lower(e.value) = lower($1) AND e.ended_at IS NULL)",
    )
    .bind(text.trim())
    .fetch_one(db)
    .await?)
}

/// Keeps what the current system said about a card that came from there: that it ended, or that it is good again.
async fn ended_there(db: &mut PgConnection, link: &Link, text: &str, ended: bool) -> Result<()> {
    sqlx::query(
        "UPDATE platform.import_record r SET gone_at = CASE WHEN $3 THEN now() END FROM people.person_external_ref c
         WHERE r.source = $1 AND r.file = 'old_ids' AND r.target_id = c.id AND (r.gone_at IS NULL) = $3 AND lower(c.value) = lower($2)
           AND c.system IN (SELECT system FROM access.card_system)",
    )
    .bind(&link.source)
    .bind(text.trim())
    .bind(ended)
    .execute(db)
    .await?;
    Ok(())
}

async fn our_id(db: &mut PgConnection, link: &Link, theirs: &str) -> Result<Option<Uuid>> {
    let id: Option<Uuid> = sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source = $1 AND file = 'people' AND source_key = $2")
        .bind(&link.source)
        .bind(theirs)
        .fetch_optional(&mut *db)
        .await?;
    // Two records may have become one since.
    match id {
        Some(id) => crate::people::now(db, id).await.map(Some),
        None => Ok(None),
    }
}

/// When what Harbor has from this system was true.
pub async fn copy_as_of(db: &mut PgConnection, source: &str) -> Result<Option<DateTime<Utc>>> {
    Ok(sqlx::query_scalar("SELECT max(least(taken_at, finished_at)) FROM platform.import_batch WHERE source = $1 AND state = 'done'")
        .bind(source)
        .fetch_one(db)
        .await?)
}

/// Harbor's own part of an answer, and the way to the door and back.
const ON_TOP_MS: u32 = 1000;

/// How long a door waits for Harbor while Harbor waits for the other system. Empty where Harbor decides.
pub async fn may_take(db: &mut PgConnection, club: Uuid) -> Result<Option<u32>> {
    Ok(door_link(db, club).await?.map(|link| u32::try_from(link.door_ms).unwrap_or(0) + ON_TOP_MS))
}

/// Until when this gate may open by the copy alone. Empty where Harbor decides.
pub async fn copy_ends(db: &mut PgConnection, club: Uuid, place: &str) -> Result<Option<DateTime<Utc>>> {
    let Some(link) = door_link(&mut *db, club).await? else { return Ok(None) };
    let nothing = DateTime::<Utc>::UNIX_EPOCH;
    let unknown_there = link.connector.about().needs_door && place.is_empty() && !link.gates_without_id;
    if link.without_answer == "desk" || unknown_there {
        return Ok(Some(nothing));
    }
    Ok(Some(copy_as_of(db, &link.source).await?.map_or(nothing, |t| t + TimeDelta::hours(link.copy_hours.into()))))
}

async fn quiet(db: &mut PgConnection, link: &Link) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT coalesce(quiet_until > now(), false) FROM platform.connected WHERE club_id = $1").bind(link.club).fetch_one(db).await?)
}

/// Asks, and remembers when nobody answers, so that the next in line does not wait for the same silence.
async fn ask(app: &App, link: &Link, question: &Ask, until: Instant) -> Result<Option<Word>> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Ok(None);
    }
    let answer = match wire::ask(app, link, question, left).await {
        Ended::Said(Word::Unclear(why)) | Ended::NotReached(why) | Ended::NotKnown(why) => {
            tracing::warn!(club = %link.club, why, "the other system did not answer a door");
            None
        }
        Ended::Said(word) => Some(word),
    };
    if answer.is_some() {
        sqlx::query("UPDATE platform.connected SET missed = 0, quiet_until = NULL WHERE club_id = $1 AND missed > 0")
            .bind(link.club)
            .execute(&app.pool)
            .await?;
        return Ok(answer);
    }
    sqlx::query(
        "UPDATE platform.connected SET missed = CASE WHEN missed + 1 >= $2 THEN 0 ELSE missed + 1 END,
           quiet_until = CASE WHEN missed + 1 >= $2 THEN now() + make_interval(secs => $3) ELSE quiet_until END WHERE club_id = $1",
    )
    .bind(link.club)
    .bind(MISSED)
    .bind(QUIET_SECONDS)
    .execute(&app.pool)
    .await?;
    Ok(answer)
}

/// Somebody who came in.
pub struct Visit<'a> {
    pub entry: Uuid,
    pub club: Uuid,
    pub person: Uuid,
    pub place: &'a str,
    pub at: DateTime<Utc>,
}

/// Lets the current system know that somebody came in. Where asking may have done it already Harbor sends nothing, since that
/// could be a second visit, and counts what may be missing there. The id is to be given to `command::soon` once the change
/// is safe.
pub async fn came_in(tx: &mut PgConnection, actor: &Value, visit: Visit<'_>) -> Result<Option<Uuid>> {
    let Some(link) = door_link(&mut *tx, visit.club).await? else { return Ok(None) };
    let about = link.connector.about();
    let whom = About { club: visit.club, area: "access", person: Some(visit.person), activity: None };
    let Way::There(link) = way(&mut *tx, whom).await? else { return Ok(None) };
    let why = match about.asking_is_a_visit {
        _ if about.needs_door && visit.place.is_empty() => Some("no_door_id"),
        Counts::No if about.can(Kind::WriteVisit).is_some() => None,
        Counts::No => Some("not_possible"),
        _ if !was_asked(&mut *tx, &visit).await? => Some("not_asked"),
        Counts::Yes => return Ok(None),
        Counts::NotKnown => Some("not_known"),
    };
    if let Some(why) = why {
        sqlx::query("INSERT INTO access.visit_not_sent (entry_id, club_id, why) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
            .bind(visit.entry)
            .bind(visit.club)
            .bind(why)
            .execute(&mut *tx)
            .await?;
        return Ok(None);
    }
    let Some(theirs) = their_id(&mut *tx, &link.source, "people", visit.person).await? else { return Ok(None) };
    let act = Act::WriteVisit { person: theirs, place: visit.place.into(), at: visit.at };
    let new = New {
        about: whom,
        key: format!("visit {}", visit.entry),
        subject: visit.entry,
        act,
        asked: json!({ "entry_id": visit.entry }),
        actor,
        payer: None,
        member: None,
    };
    Ok(Some(command::open(tx, &link, new).await?.id))
}

/// Whether the current system let this person in at that moment, and so has the visit.
async fn was_asked(db: &mut PgConnection, visit: &Visit<'_>) -> Result<bool> {
    // A yes is used again for a while, and then the person still has to walk in.
    let near = SAME_VISIT * 2;
    let sql = "SELECT EXISTS (SELECT 1 FROM access.asked a WHERE club_id = $1 AND person_id = $2 AND allowed AND (asked_at BETWEEN $3 AND $4
       OR (asked_at BETWEEN $5 AND $6 AND NOT EXISTS (SELECT 1 FROM access.entry e WHERE e.club_id = a.club_id AND e.person_id = a.person_id
         AND e.let_in AND e.id <> $7 AND e.happened_at >= a.asked_at AND NOT EXISTS (SELECT 1 FROM access.entry_undone u WHERE u.entry_id = e.id)))))";
    Ok(sqlx::query_scalar(sql)
        .bind(visit.club)
        .bind(visit.person)
        .bind(visit.at - near)
        .bind(visit.at + near)
        .bind(visit.at - AT_THE_DESK - near)
        .bind(visit.at)
        .bind(visit.entry)
        .fetch_one(db)
        .await?)
}

/// What happened to a card in Harbor. The current system hears of it, so that its own doors do the same.
#[derive(Clone, Copy)]
pub enum Card<'a> {
    Given {
        /// `card`, `band` or `barcode`.
        kind: &'a str,
    },
    Ended {
        reason: &'a str,
    },
}

/// Passes on a card that was given out or switched off here, when the club this person belongs to is connected. The id is
/// to be given to `command::soon` once the change is safe.
pub async fn card(tx: &mut PgConnection, actor: &Value, person: Uuid, (id, text): (Uuid, &str), what: Card<'_>) -> Result<Option<Uuid>> {
    let home: Option<Uuid> = sqlx::query_scalar("SELECT home_club_id FROM people.person WHERE id = $1").bind(person).fetch_one(&mut *tx).await?;
    let Some(club) = home else { return Ok(None) };
    if door_link(&mut *tx, club).await?.is_none() {
        return Ok(None);
    }
    let whom = About { club, area: "access", person: Some(person), activity: None };
    let Way::There(link) = way(&mut *tx, whom).await? else { return Ok(None) };
    let Some(theirs) = their_id(&mut *tx, &link.source, "people", person).await? else { return Ok(None) };
    let text = text.to_string();
    // A card can be lost while the other system is still being told that it exists. So the two do not wait for each other.
    let (act, key, asked) = match what {
        Card::Given { kind } => (Act::GiveCard { person: theirs, text, kind: kind.into() }, format!("card {id}"), json!({})),
        Card::Ended { reason } => (Act::EndCard { person: theirs, text }, format!("card {id} off"), json!({ "reason": reason })),
    };
    if link.connector.about().can(act.kind()).is_none() {
        return Ok(None);
    }
    let new = New { about: whom, key, subject: id, act, asked, actor, payer: None, member: None };
    Ok(Some(command::open(tx, &link, new).await?.id))
}

/// The card opens the doors there now. When Harbor switched it off in between, somebody has to do it there as well.
pub async fn card_given(tx: &mut PgConnection, command: &Command) -> Result<()> {
    let ended: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM access.entry_credential WHERE id = $1 AND ended_at IS NOT NULL)")
        .bind(command.subject_id)
        .fetch_one(tx)
        .await?;
    if ended { Err(Error::conflict("This card was switched off in Harbor. Switch it off in the current system too.")) } else { Ok(()) }
}
