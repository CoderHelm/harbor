//! One action for the other system: saved, sent once, and looked up when nobody knows what came of it.

use std::collections::HashMap;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use harbor_core::acting::{Act, Ask, Came, Ended, Find, Kind, Made, Marked, Sight, Still, Word};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use tokio::task::JoinSet;
use tokio::time::Instant;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{About, Link, Way, apply, ends, link, way, wire};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change, event};
use crate::db::fixed;
use crate::error::{Error, Problem, Result, Sent};
use crate::messages::facts::money;

/// Days in which a bank can return a debit for no reason, and some more for the news to arrive.
const RETURNS_WITHIN: i32 = 70;
/// How long whoever asked waits before they hear that it is being checked. As long as one call may take, since a person would
/// rather wait and know.
const PATIENCE: Duration = Duration::from_secs(8);
/// After this long without an answer nobody is working on it any more.
const STOPPED_AFTER: i64 = 60;
/// What was saved this many seconds ago and never sent is not sent any more. Nobody expects it to happen now.
const TOO_LATE_TO_SEND: i64 = 120;
/// The same for what a switch held back.
const HELD_TOO_LONG: i64 = 600;
/// Seconds between one look and the next.
const LOOKS: [i64; 6] = [5, 30, 120, 600, 1800, 3600];
/// How often a visit is written again when the other system surely never got it. That is about a day.
const MOST_TRIES: i32 = 28;
/// How long one round spends on one connection. What is left is due at the next one.
const A_ROUND: Duration = Duration::from_secs(45);
const NOT_DONE: &str = "This was not done. Please try again.";
const LOOK_THERE: &str = "Check for it in the other system.";

#[derive(Clone, Debug, FromRow)]
pub struct Command {
    pub id: Uuid,
    pub club_id: Uuid,
    pub area: String,
    pub kind: String,
    pub person_id: Option<Uuid>,
    pub activity_id: Option<Uuid>,
    pub about: String,
    pub subject_id: Uuid,
    pub asked: Value,
    pub act: sqlx::types::Json<Act>,
    /// `held`, `saved`, `sent`, `not_known`, `done` or `refused`.
    pub state: String,
    pub here: bool,
    pub actor: Value,
    pub member_id: Option<Uuid>,
    pub asked_at: DateTime<Utc>,
    pub sent_at: Option<DateTime<Utc>>,
    pub decided_at: Option<DateTime<Utc>>,
    pub tries: i32,
    pub looked: i32,
    pub by_hand: Option<String>,
    /// What the other system shows of it while it has no end there, as in `Still`.
    pub still: Option<String>,
    pub reason: Option<String>,
    pub words: Option<String>,
    /// It is done there, and could not be written here yet.
    pub behind: bool,
    /// It was refused, and somebody has to end it in the other system.
    pub to_end_there: bool,
}

pub(super) const COLUMNS: &str =
    "id, club_id, area, kind, person_id, activity_id, about, subject_id, asked, act, state, here, actor, member_id, asked_at, sent_at, decided_at,
  tries, looked, by_hand, still, reason, words, copy_problem IS NOT NULL AS behind, to_end_there";

impl Command {
    pub fn is_open(&self) -> bool {
        !matches!(self.state.as_str(), "done" | "refused")
    }

    /// The refusal for the person who asked, when it was refused.
    pub fn refusal(&self) -> Option<Error> {
        (self.state == "refused").then(|| {
            let reason = self.reason.as_deref().unwrap_or("refused_there");
            Error::because(if reason == "not_reachable" { 503 } else { 409 }, reason, self.words.clone().unwrap_or_default())
        })
    }

    fn age(&self) -> i64 {
        (Utc::now() - self.asked_at).num_seconds()
    }
}

pub async fn read(db: &mut PgConnection, id: Uuid) -> Result<Command> {
    let found = sqlx::query_as(fixed(format!("SELECT {COLUMNS} FROM platform.command WHERE id = $1"))).bind(id).fetch_optional(db).await?;
    found.ok_or_else(|| Error::not_found("request"))
}

/// What a member asked for that is still open.
pub(super) async fn open_of(db: &mut PgConnection, member: Uuid) -> Result<Vec<Command>> {
    let sql = format!("SELECT {COLUMNS} FROM platform.command WHERE member_id = $1 AND state NOT IN ('done', 'refused') ORDER BY asked_at LIMIT 100");
    Ok(sqlx::query_as(fixed(sql)).bind(member).fetch_all(db).await?)
}

pub(super) async fn locked(db: &mut PgConnection, id: Uuid) -> Result<Command> {
    Ok(sqlx::query_as(fixed(format!("SELECT {COLUMNS} FROM platform.command WHERE id = $1 FOR UPDATE"))).bind(id).fetch_one(db).await?)
}

/// What to ask for there.
pub struct New<'a> {
    pub about: About,
    /// What it is about, such as `booking <class> <person>`. Two of these are never open at once.
    pub key: String,
    /// Who pays, when it decides what somebody pays.
    pub payer: Option<Uuid>,
    /// The id here of what it makes or changes.
    pub subject: Uuid,
    pub act: Act,
    /// The same in Harbor's ids, for when Harbor has to do it itself in the end.
    pub asked: Value,
    pub actor: &'a Value,
    pub member: Option<Uuid>,
}

/// What somebody hears who asks for something about money while an earlier one has no certain end.
const PAYING: &str = "We are checking whether something about money that was asked for a moment ago went through. Please do not do it again yet.";

/// Saves an action. When the same one is open already, that one is the answer. For anything about money the one open
/// request is the payer's, whatever the amount, the card, the bill or whoever asks.
pub async fn open(db: &mut PgConnection, link: &Link, new: New<'_>) -> Result<Command> {
    let kind = new.act.kind();
    if !link.connector.about().passes(kind) {
        let words = "Harbor cannot do this in your current system. Do it there, and it shows here after the next update.";
        return Err(Error::because(409, "not_possible_there", words));
    }
    if kind.is_money() {
        if new.payer.is_none() {
            return Err(anyhow::anyhow!("a request about money names no payer").into());
        }
        if link.holding {
            return Err(Error::because(503, "not_reachable", NOT_DONE));
        }
    }
    // Came and did not come are two requests, and so are two about money or about somebody's name that differ.
    let strict = kind.is_money() || matches!(kind, Kind::ShowUp | Kind::ChangePerson);
    for _ in 0..3 {
        let made: Option<Command> = sqlx::query_as(fixed(format!(
            "INSERT INTO platform.command (id, club_id, area, kind, person_id, activity_id, about, subject_id, asked, act, state, actor, member_id, payer_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
             ON CONFLICT DO NOTHING RETURNING {COLUMNS}"
        )))
        .bind(Uuid::now_v7())
        .bind(new.about.club)
        .bind(new.about.area)
        .bind(kind.text())
        .bind(new.about.person)
        .bind(new.about.activity)
        .bind(&new.key)
        .bind(new.subject)
        .bind(&new.asked)
        .bind(sqlx::types::Json(&new.act))
        .bind(if link.holding { "held" } else { "saved" })
        .bind(new.actor)
        .bind(new.member)
        .bind(new.payer)
        .fetch_optional(&mut *db)
        .await?;
        if let Some(made) = made {
            noted(db, &made, "asked", None).await?;
            return Ok(made);
        }
        let there: Option<Command> =
            sqlx::query_as(fixed(format!("SELECT {COLUMNS} FROM platform.command WHERE (about = $1 OR (club_id = $2 AND payer_id = $3)) AND state IN ('held', 'saved', 'sent', 'not_known') LIMIT 1")))
                .bind(&new.key)
                .bind(new.about.club)
                .bind(new.payer)
                .fetch_optional(&mut *db)
                .await?;
        match there {
            Some(there) if there.kind == kind.text() && there.about == new.key && (!strict || there.act.0 == new.act) => return Ok(there),
            Some(_) if new.payer.is_some() => return Err(Error::because(409, "still_checking", PAYING)),
            Some(_) => return Err(Error::because(409, "still_checking", "Something else was asked for this a moment ago and is still being checked.")),
            // It was decided in between.
            None => {}
        }
    }
    Err(Error::conflict("This is changing right now. Try again in a moment."))
}

/// Sends it while nobody waits for the answer.
pub async fn soon(app: &App, id: Uuid) -> Result<()> {
    // Should this program end before it is sent, another one goes on.
    app.wake(Utc::now() + TimeDelta::seconds(15)).await?;
    let app = app.clone();
    tokio::spawn(async move {
        if let Err(e) = send(&app, id).await {
            tracing::error!(command = %id, error = %e, "a request could not be sent");
        }
    });
    Ok(())
}

/// Sends it if nobody has, and waits a little for the answer. The sending goes on when the caller has gone.
pub async fn settled(app: &App, id: Uuid) -> Result<Command> {
    app.wake(Utc::now() + TimeDelta::seconds(STOPPED_AFTER)).await?;
    let going = tokio::spawn({
        let app = app.clone();
        async move { send(&app, id).await }
    });
    if let Ok(ended) = tokio::time::timeout(PATIENCE, going).await {
        ended.map_err(|e| anyhow::anyhow!("{e}"))??;
    }
    let mut db = app.pool.acquire().await?;
    let command = read(&mut db, id).await?;
    if !command.is_open() {
        seen(&mut db, id).await?;
    }
    Ok(command)
}

/// Whoever asked knows how it ended. Until then a refusal stays on the list of staff.
pub async fn seen(db: &mut PgConnection, id: Uuid) -> Result<()> {
    sqlx::query("UPDATE platform.command SET seen_at = now() WHERE id = $1 AND seen_at IS NULL AND decided_at IS NOT NULL").bind(id).execute(db).await?;
    Ok(())
}

async fn send(app: &App, id: Uuid) -> Result<()> {
    if !nothing_unknown_there(app, id).await? {
        return Ok(());
    }
    // Whoever writes this mark sends it, and nobody else ever does.
    let mine: Option<Command> = sqlx::query_as(fixed(format!(
        "UPDATE platform.command SET state = 'sent', sent_at = now(), look_at = now() + make_interval(secs => $2) WHERE id = $1 AND state = 'saved' RETURNING {COLUMNS}"
    )))
    .bind(id)
    .bind(STOPPED_AFTER as f64)
    .fetch_optional(&app.pool)
    .await?;
    let Some(command) = mine else { return Ok(()) };
    let Some(link) = link(&mut *app.pool.acquire().await?, command.club_id).await? else { return Ok(()) };
    let came = wire::act(app, &link, id, &command.act).await;
    took(app, &link, &command, came).await
}

/// Writes down what came back for something that was sent.
async fn took(app: &App, link: &Link, command: &Command, came: Ended<Came>) -> Result<()> {
    let id = command.id;
    let written = match came {
        Ended::Said(Came::Done(made)) => decide(app, id, End::Done(made)).await,
        Ended::Said(Came::Refused(no)) => {
            let reason = serde_json::to_value(no.reason)?.as_str().unwrap_or("refused_there").to_string();
            decide(app, id, End::Refused(reason, no.words)).await
        }
        // Nobody hears of a visit that was not written, so it goes on until the club has given Harbor the right.
        Ended::Said(Came::NoRight(why)) if !command.act.kind().is_news() => {
            tracing::warn!(command = %id, why, "Harbor has no right to do this in the other system");
            let (reason, words) = if command.act.kind() == Kind::CancelMembership {
                (ends::NO_RIGHT, ends::HAS_TO_END_THERE)
            } else {
                ("not_possible_there", "Harbor has no right to do this in the other system. Do it there, and it shows here after the next update.")
            };
            decide(app, id, End::Refused(reason.into(), words.into())).await
        }
        Ended::Said(Came::NotTaken(why) | Came::NoRight(why)) | Ended::NotReached(why) => {
            tracing::warn!(command = %id, why, "nothing was done in the other system");
            decide(app, id, not_done()).await
        }
        Ended::Said(Came::Open(still, why)) => not_known(app, link, command, Some((still, &why))).await,
        Ended::Said(Came::Unclear(why)) | Ended::NotKnown(why) => {
            tracing::warn!(command = %id, why, "nobody knows yet what came of it");
            not_known(app, link, command, None).await
        }
    };
    if written.is_ok() {
        wire::written(app, link, id).await;
    }
    written
}

/// Takes a reply that came after whoever sent the request had stopped waiting. Says whether that settled it.
async fn came_late(app: &App, link: &Link, command: &Command) -> Result<bool> {
    let Some(came) = wire::late(app, command.id).await? else { return Ok(false) };
    took(app, link, command, came).await?;
    Ok(!read(&mut *app.pool.acquire().await?, command.id).await?.is_open())
}

/// There is a reply to a request that nobody waits for any more.
pub async fn answered(app: &App, id: Uuid) -> Result<()> {
    let mut db = app.pool.acquire().await?;
    let Ok(command) = read(&mut db, id).await else { return Ok(()) };
    let Some(link) = link(&mut db, command.club_id).await? else { return Ok(()) };
    drop(db);
    if ["sent", "not_known"].contains(&command.state.as_str()) {
        came_late(app, &link, &command).await?;
    }
    Ok(())
}

/// How long the other system may take to say what is there.
const SAYS_WITHIN: Duration = Duration::from_secs(10);

/// Before anything that could come twice, the other system says what is there with a mark of Harbor. A database that was
/// put back to an older day, or a copy of one, does not know what was asked for after that day, and would ask again.
/// What it does not know comes onto the list first, and this one is not sent.
async fn nothing_unknown_there(app: &App, id: Uuid) -> Result<bool> {
    let command = read(&mut *app.pool.acquire().await?, id).await?;
    let Some(person) = command.act.payer().filter(|_| command.state == "saved") else { return Ok(true) };
    let Some(link) = link(&mut *app.pool.acquire().await?, command.club_id).await? else { return Ok(true) };
    let Ended::Said(Word::Asked(there)) = wire::ask(app, &link, &Ask::Asked { person: person.into() }, SAYS_WITHIN).await else {
        // Who cannot see what is there does not add to it.
        decide(app, id, never_sent()).await?;
        return Ok(false);
    };
    let marks: Vec<Uuid> = there.iter().filter_map(|m| m.mark.parse().ok()).collect();
    let known: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.command WHERE id = ANY($1)").bind(&marks).fetch_all(&app.pool).await?;
    let new: Vec<(Uuid, &Marked)> = there.iter().filter_map(|m| Some((m.mark.parse().ok()?, m))).filter(|(mark, _)| !known.contains(mark)).collect();
    let Some((_, first)) = new.first() else { return Ok(true) };
    let words = match &first.act {
        Act::Pay { amount_minor, currency, .. } => {
            let sum = money(*amount_minor, currency);
            format!("A payment of {sum} was taken there through Harbor before, and Harbor had no record of it. It is on the list now. Check what is still owed before you ask again.")
        }
        _ => "A membership was sold there through Harbor before, and Harbor had no record of it. It is on the list now. Check the memberships of this person before you sell another one.".into(),
    };
    decide(app, id, End::NeverSent("changed_meanwhile".into(), words)).await?;
    for (mark, there) in new {
        // One request about money at a time. What does not fit now comes with the next one.
        if !found(app, &link, &command, mark, there).await? {
            break;
        }
        look(app, mark).await?;
    }
    Ok(false)
}

/// Takes something onto the list that only the other system knows. How it ended is looked up like everything else.
async fn found(app: &App, link: &Link, before: &Command, mark: Uuid, there: &Marked) -> Result<bool> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    let made: Option<Command> = sqlx::query_as(fixed(format!(
        "INSERT INTO platform.command (id, club_id, area, kind, person_id, about, subject_id, asked, act, state, actor, payer_id, asked_at, sent_at, look_at)
         SELECT $2, club_id, $3, $4, person_id, $5, $6, '{{}}', $7, 'not_known', $8, payer_id, $9, $9, now() FROM platform.command WHERE id = $1
         ON CONFLICT DO NOTHING RETURNING {COLUMNS}"
    )))
    .bind(before.id)
    .bind(mark)
    .bind(if there.act.kind() == Kind::Pay { "payments" } else { "memberships" })
    .bind(there.act.kind().text())
    .bind(format!("found {mark}"))
    .bind(Uuid::now_v7())
    .bind(sqlx::types::Json(&there.act))
    .bind(json!({ "kind": "former", "name": link.connector.about().name }))
    .bind(there.at)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(made) = &made {
        noted(&mut tx, made, "found", None).await?;
    }
    tx.commit().await?;
    Ok(made.is_some())
}

async fn not_known(app: &App, link: &Link, command: &Command, open: Option<(Still, &str)>) -> Result<()> {
    let (wait, by_hand) = match link.connector.about().can(command.act.kind()) {
        _ if open.is_some() => (LOOKS[5], open.map(|o| o.1)),
        Some(Find::After(_) | Find::WhenThere(_)) => (LOOKS[0], None),
        Some(Find::ByHand(what)) => (LOOKS[5], Some(what)),
        None => (LOOKS[5], Some(LOOK_THERE)),
    };
    let mut tx = app.pool.begin().await?;
    let now = sqlx::query(
        "UPDATE platform.command SET state = 'not_known', look_at = now() + make_interval(secs => $2), by_hand = $3, still = $4 WHERE id = $1 AND state = 'sent'",
    )
    .bind(command.id)
    .bind(wait as f64)
    .bind(by_hand)
    .bind(open.map(|o| o.0.text()))
    .execute(&mut *tx)
    .await?;
    if now.rows_affected() == 1 {
        noted(&mut tx, command, "not_known", None).await?;
    }
    tx.commit().await?;
    app.wake(Utc::now() + TimeDelta::seconds(wait)).await
}

/// How an action ended.
pub enum End {
    Done(Made),
    /// A stable name for the reason, and words for whoever asked.
    Refused(String, String),
    /// Nobody sent it, and nobody will: a reason and words. It holds only for what has no mark of a sender yet.
    NeverSent(String, String),
}

/// Certain only when nothing left, when it was turned away unread, or when it can no longer arrive and is not there.
fn not_done() -> End {
    End::Refused("not_reachable".into(), NOT_DONE.into())
}

fn never_sent() -> End {
    End::NeverSent("not_reachable".into(), NOT_DONE.into())
}

async fn decide(app: &App, id: Uuid, end: End) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    decided(&mut tx, id, end, None).await?;
    let to_end = locked(&mut tx, id).await?.to_end_there;
    tx.commit().await?;
    app.publish().await;
    if to_end { app.wake(Utc::now()).await } else { Ok(()) }
}

/// Writes into the activity log what was asked and how it ended, always with the name of whoever asked. The action is
/// such as `cancel_membership.asked` and then `cancel_membership.done`, `.refused` or `.not_known`. A visit has the entry log.
pub(super) async fn noted(tx: &mut PgConnection, command: &Command, how: &str, words: Option<&str>) -> Result<()> {
    let subject = match command.act.kind() {
        Kind::WriteVisit => return Ok(()),
        Kind::GiveCard | Kind::EndCard => "card",
        Kind::Book | Kind::CancelBooking | Kind::ShowUp => "booking",
        Kind::AddPerson | Kind::ChangePerson => "person",
        Kind::Join | Kind::Freeze | Kind::EndFreeze | Kind::CancelMembership => "membership",
        Kind::Pay => "payment",
    };
    let mut after = json!({ "club_id": command.club_id, "request_id": command.id });
    for (name, value) in [("reason", &command.asked["reason"]), ("with_id", &command.asked["session_id"])] {
        if !value.is_null() {
            after[name] = value.clone();
        }
    }
    if let Act::Join { price_minor: amount, currency, .. } | Act::Pay { amount_minor: amount, currency, .. } = &command.act.0 {
        after["amount_minor"] = json!(amount);
        after["currency"] = json!(currency);
    }
    if let Some(words) = words {
        after["words"] = json!(words);
    }
    audit(tx, &command.actor, &format!("{}.{how}", command.kind), (subject, command.subject_id), command.person_id, None, Some(after)).await
}

/// Tells everybody who waits for it. Ids only, as in every event.
pub(super) async fn tell(tx: &mut PgConnection, command: &Command, actor: &Value, state: &str, reason: Option<&str>) -> Result<()> {
    let data = json!({ "club_id": command.club_id, "person_id": command.person_id, "what": command.kind, "about_id": command.subject_id, "reason": reason });
    event(tx, actor, if state == "done" { "request.done" } else { "request.refused" }, ("request", command.id), 2, data).await
}

/// Writes down how it ended, once, and brings the copy here up to date.
async fn decided(tx: &mut PgConnection, id: Uuid, end: End, by: Option<(&Value, &str)>) -> Result<()> {
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    let command = locked(&mut *tx, id).await?;
    if !command.is_open() || (matches!(end, End::NeverSent(..)) && command.sent_at.is_some()) {
        return Ok(());
    }
    if command.act.kind() == Kind::CancelMembership {
        ends::hold(&mut *tx, &command).await?;
    }
    let (state, made, reason, words, copy_problem) = match end {
        End::Done(made) => {
            // It is done there, whatever becomes of the copy. The next update brings what could not be written now.
            sqlx::query("SAVEPOINT copy").execute(&mut *tx).await?;
            let problem = match apply::done(&mut *tx, &command, &made).await {
                Ok(()) => None,
                Err(e) => {
                    tracing::warn!(command = %id, error = %e, "a change made there could not be written here");
                    sqlx::query("ROLLBACK TO SAVEPOINT copy").execute(&mut *tx).await?;
                    Some(e.to_string())
                }
            };
            ("done", Some(serde_json::to_value(made)?), None, None, problem)
        }
        End::Refused(reason, words) | End::NeverSent(reason, words) => ("refused", None, Some(reason), Some(words), None),
    };
    sqlx::query(
        "UPDATE platform.command SET state = $2, decided_at = now(), look_at = NULL, by_hand = NULL, made = $3, reason = $4, words = $5, copy_problem = $6,
           settled_by = $7, note = $8 WHERE id = $1",
    )
    .bind(id)
    .bind(state)
    .bind(made)
    .bind(&reason)
    .bind(&words)
    .bind(copy_problem)
    .bind(by.map(|b| b.0))
    .bind(by.map(|b| b.1))
    .execute(&mut *tx)
    .await?;
    // Somebody looked and did not find it. Should it arrive later after all, beside the one that was asked for again, a person hears of it.
    if by.is_some() && state == "refused" && command.act.kind().could_come_twice() && command.still.as_deref() != Some("too_late") {
        sqlx::query("UPDATE platform.command SET look_at = now() + interval '1 minute', looked = 0, still = NULL WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    if command.act.kind() == Kind::CancelMembership {
        ends::after(&mut *tx, &command, state == "refused" && by.is_none(), reason.as_deref()).await?;
    }
    noted(tx, &command, state, words.as_deref()).await?;
    if reason.as_deref() == Some("not_reachable") && command.act.kind().is_news() && command.tries < MOST_TRIES {
        return again(tx, &command).await;
    }
    tell(tx, &command, by.map_or(&command.actor, |b| b.0), state, reason.as_deref()).await
}

/// Nobody stands there and asks again for a visit to be written or a card to be ended, so Harbor does. The one before surely did nothing, and
/// this is a new request with a mark of its own.
async fn again(tx: &mut PgConnection, before: &Command) -> Result<()> {
    seen(&mut *tx, before.id).await?;
    let wait = LOOKS[usize::try_from(before.tries).unwrap_or(0).min(LOOKS.len() - 1)];
    sqlx::query(
        "INSERT INTO platform.command (id, club_id, area, kind, person_id, activity_id, about, subject_id, asked, act, state, actor, member_id, tries, look_at)
         SELECT $1, c.club_id, c.area, c.kind, c.person_id, c.activity_id, c.about, c.subject_id, c.asked, c.act,
           CASE WHEN x.holding_until > now() THEN 'held' ELSE 'saved' END, c.actor, c.member_id, c.tries + 1, now() + make_interval(secs => $3)
         FROM platform.command c JOIN platform.connected x ON x.club_id = c.club_id WHERE c.id = $2",
    )
    .bind(Uuid::now_v7())
    .bind(before.id)
    .bind(wait as f64)
    .execute(tx)
    .await?;
    Ok(())
}

/// Goes on with everything that is due: what was never sent, what stopped halfway, what nobody knows, and what was held.
pub async fn due(app: &App) -> Result<()> {
    if let Err(e) = super::debits::again(app).await {
        tracing::error!(error = %e, "the other system could not be asked about payments");
    }
    let all: Vec<(Uuid, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, state, (SELECT x.connection_id FROM platform.connected x WHERE x.club_id = c.club_id) FROM platform.command c WHERE (state IN ('sent', 'not_known') AND look_at <= now())
           OR (state = 'saved' AND coalesce(look_at, asked_at + interval '10 seconds') <= now())
           OR (state = 'refused' AND look_at <= now() AND (to_end_there OR sent_at > now() - make_interval(days => $1)))
           OR (state = 'held' AND NOT EXISTS (SELECT 1 FROM platform.connected x WHERE x.club_id = c.club_id AND x.holding_until > now()))
         ORDER BY asked_at LIMIT 200",
    )
    .bind(RETURNS_WITHIN)
    .fetch_all(&app.pool)
    .await?;
    // A system that does not answer holds up only its own.
    let mut each: HashMap<Option<Uuid>, Vec<(Uuid, String)>> = HashMap::new();
    for (id, state, connection) in all {
        each.entry(connection).or_default().push((id, state));
    }
    let mut working = JoinSet::new();
    for its in each.into_values() {
        let (app, end) = (app.clone(), Instant::now() + A_ROUND);
        working.spawn(async move {
            for (id, state) in its {
                if Instant::now() >= end {
                    break;
                }
                // One that cannot go on must not stop the others.
                if let Err(e) = go_on(&app, id, &state).await {
                    tracing::error!(command = %id, error = %e, "a request could not go on");
                }
            }
        });
    }
    while let Some(ended) = working.join_next().await {
        ended.map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    let next: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT min(CASE WHEN c.state = 'held' THEN x.holding_until ELSE coalesce(c.look_at, c.asked_at + interval '10 seconds') END) FROM platform.command c LEFT JOIN platform.connected x ON x.club_id = c.club_id
         WHERE c.state IN ('held', 'saved', 'sent', 'not_known') OR (c.state = 'refused' AND c.look_at IS NOT NULL AND (c.to_end_there OR c.sent_at > now() - make_interval(days => $1)))",
    )
    .bind(RETURNS_WITHIN)
    .fetch_one(&app.pool)
    .await?;
    match next {
        Some(next) => app.wake(next).await,
        None => Ok(()),
    }
}

async fn go_on(app: &App, id: Uuid, state: &str) -> Result<()> {
    match state {
        "held" => release(app, id).await,
        "saved" => {
            let command = read(&mut *app.pool.acquire().await?, id).await?;
            // Whoever asked for something about money was there, and is told to try again.
            if command.act.kind().is_money() || (command.age() > TOO_LATE_TO_SEND && !command.act.kind().is_news()) {
                return decide(app, id, never_sent()).await;
            }
            send(app, id).await
        }
        "refused" if read(&mut *app.pool.acquire().await?, id).await?.to_end_there => ends::look(app, id).await.map(|_| ()),
        "refused" => came_after_all(app, id).await,
        _ => look(app, id).await,
    }
}

/// Looks once more for what a person said was not done: soon, then every hour of a day, then every day.
async fn came_after_all(app: &App, id: Uuid) -> Result<()> {
    let mine: Option<Command> = sqlx::query_as(fixed(format!(
        "UPDATE platform.command SET looked = looked + 1, look_at = now() + make_interval(secs => CASE WHEN looked < 6 THEN 300 WHEN looked < 30 THEN 3600 ELSE 86400 END)
         WHERE id = $1 AND state = 'refused' AND look_at <= now() RETURNING {COLUMNS}"
    )))
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    let Some(command) = mine else { return Ok(()) };
    let Some(sent_at) = command.sent_at else { return Ok(()) };
    let Some(link) = link(&mut *app.pool.acquire().await?, command.club_id).await? else { return Ok(()) };
    if !matches!(wire::find(app, &link, id, &command.act, sent_at).await, Ended::Said(Sight::There(_) | Sight::Open(Still::OnItsWay | Still::TooOften, _))) {
        return Ok(());
    }
    let mut tx = app.pool.begin().await?;
    // While another one of the same payer is open, that one is settled first.
    let open = sqlx::query(
        "UPDATE platform.command c SET state = 'not_known', still = 'too_late', decided_at = NULL, seen_at = NULL, reason = NULL, words = NULL, settled_by = NULL, note = NULL,
           look_at = now() + interval '1 hour', by_hand = $2
         WHERE id = $1 AND state = 'refused' AND NOT EXISTS (SELECT 1 FROM platform.command o WHERE o.id <> c.id AND (o.about = c.about OR (o.club_id = c.club_id AND o.payer_id = c.payer_id))
           AND o.state IN ('held', 'saved', 'sent', 'not_known'))",
    )
    .bind(id)
    .bind("It arrived in the other system after it was recorded as not done. Check there for a duplicate, and refund any excess. If this one stays, record it as completed.")
    .execute(&mut *tx)
    .await?;
    if open.rows_affected() == 1 {
        noted(&mut tx, &command, "came_after_all", None).await?;
    }
    tx.commit().await?;
    app.publish().await;
    Ok(())
}

/// Looks for it there. Only one at a time does.
async fn look(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let stopped: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.command WHERE id = $1 AND state = 'sent' FOR UPDATE)").bind(id).fetch_one(&mut *tx).await?;
    let mine: Option<Command> = sqlx::query_as(fixed(format!(
        "UPDATE platform.command SET state = 'not_known', look_at = now() + make_interval(secs => $2)
         WHERE id = $1 AND state IN ('sent', 'not_known') AND look_at <= now() RETURNING {COLUMNS}"
    )))
    .bind(id)
    .bind(STOPPED_AFTER as f64)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(command) = mine else { return Ok(()) };
    if stopped {
        noted(&mut tx, &command, "not_known", None).await?;
    }
    tx.commit().await?;
    // Harbor has seen it there. What becomes of it is up to a person.
    if command.still.as_deref() == Some("too_late") {
        return Ok(());
    }
    let Some(sent_at) = command.sent_at else { return Ok(()) };
    let Some(link) = link(&mut *app.pool.acquire().await?, command.club_id).await? else { return Ok(()) };
    if came_late(app, &link, &command).await? {
        return Ok(());
    }
    let late = match link.connector.about().can(command.act.kind()) {
        // It can have left as late as the last moment for sending it.
        Some(Find::After(late)) => Ok(i64::from(late) + wire::may_leave_within(&link)),
        Some(Find::WhenThere(what)) => Err(what),
        Some(Find::ByHand(what)) => return later(app, id, LOOKS[5], Some(what)).await,
        None => return later(app, id, LOOKS[5], Some(LOOK_THERE)).await,
    };
    let turn = usize::try_from(command.looked).unwrap_or(0).min(LOOKS.len() - 1);
    let by_hand = (turn == LOOKS.len() - 1).then_some("Harbor could not confirm the result. Check for it in the other system.");
    let begun = Utc::now();
    match wire::find(app, &link, id, &command.act, sent_at).await {
        Ended::Said(Sight::There(made)) => decide(app, id, End::Done(made)).await,
        Ended::Said(Sight::NotThere) => {
            // It may still be on its way. What counts is when this look began, not when it ended.
            let late = match late {
                Ok(late) => late,
                Err(what) => return later(app, id, LOOKS[turn], Some(what)).await,
            };
            let left = late - (begun - sent_at).num_seconds();
            if left > 0 {
                return later(app, id, left + 1, None).await;
            }
            if command.act.kind().is_money() {
                // By now no bank can return it any more, and their own record does not have it.
                sqlx::query(
                    "UPDATE platform.command SET still = NULL WHERE id = $1 AND (still <> 'on_its_way' OR sent_at < now() - make_interval(days => $2))",
                )
                .bind(id)
                .bind(RETURNS_WITHIN)
                .execute(&app.pool)
                .await?;
                return later(app, id, LOOKS[5], Some("Harbor did not find it in the other system. Check there, and record the result.")).await;
            }
            decide(app, id, not_done()).await
        }
        Ended::Said(Sight::Open(still, why)) => {
            sqlx::query("UPDATE platform.command SET still = $2 WHERE id = $1 AND state = 'not_known'").bind(id).bind(still.text()).execute(&app.pool).await?;
            later(app, id, LOOKS[5], Some(&why)).await
        }
        Ended::Said(Sight::Unclear(why)) | Ended::NotReached(why) | Ended::NotKnown(why) => {
            tracing::warn!(command = %id, why, "looking for it settled nothing");
            later(app, id, LOOKS[turn], by_hand).await
        }
    }
}

async fn later(app: &App, id: Uuid, seconds: i64, by_hand: Option<&str>) -> Result<()> {
    sqlx::query(
        "UPDATE platform.command SET looked = looked + 1, look_at = now() + make_interval(secs => $2), by_hand = coalesce($3, by_hand) WHERE id = $1 AND state = 'not_known'",
    )
    .bind(id)
    .bind(seconds as f64)
    .bind(by_hand)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Goes on with what a switch held back: there, or in Harbor when it decides now.
async fn release(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT platform.steady()").execute(&mut *tx).await?;
    let command = locked(&mut tx, id).await?;
    if command.state != "held" {
        return Ok(());
    }
    let area = owner_area(&command.area);
    match way(&mut tx, About { club: command.club_id, area, person: command.person_id, activity: command.activity_id }).await? {
        Way::There(link) if link.holding => Ok(()),
        Way::There(_) if command.age() > HELD_TOO_LONG => {
            drop(tx);
            decide(app, id, never_sent()).await
        }
        Way::There(_) => {
            sqlx::query("UPDATE platform.command SET state = 'saved' WHERE id = $1").bind(id).execute(&mut *tx).await?;
            tx.commit().await?;
            send(app, id).await
        }
        Way::Here => {
            sqlx::query("SAVEPOINT work").execute(&mut *tx).await?;
            let (state, reason, words) = match Box::pin(apply::here(&mut tx, &command)).await {
                Ok(()) => ("done", None, None),
                Err(Error::Told(no)) => {
                    sqlx::query("ROLLBACK TO SAVEPOINT work").execute(&mut *tx).await?;
                    ("refused", Some(no.kind), Some(no.detail))
                }
                Err(broken) => return Err(broken),
            };
            sqlx::query("UPDATE platform.command SET state = $2, here = true, decided_at = now(), reason = $3, words = $4 WHERE id = $1")
                .bind(id)
                .bind(state)
                .bind(&reason)
                .bind(&words)
                .execute(&mut *tx)
                .await?;
            // Harbor's own code has written down what it did.
            if state == "refused" {
                noted(&mut tx, &command, state, words.as_deref()).await?;
            }
            tell(&mut tx, &command, &command.actor, state, reason.as_deref()).await?;
            crate::billing::payments::stop_what_is_wrong(app, &mut tx, None).await?;
            tx.commit().await?;
            app.publish().await;
            Ok(())
        }
    }
}

fn owner_area(area: &str) -> &'static str {
    crate::moves::owner::AREAS.iter().find(|a| a.0 == area).map_or("people", |a| a.0)
}

/// Something Harbor asked the club's current system to do.
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct SentRequest {
    pub id: Uuid,
    pub club_id: Uuid,
    /// Such as `book`, `cancel_booking` or `write_visit`.
    pub what: String,
    /// `checking` until it is known, then `done` or `refused`.
    pub state: String,
    /// It waits for a switch and was not sent.
    pub held: bool,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    /// The id here of what it made or changed, such as the booking.
    pub about_id: Uuid,
    pub asked_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    pub asked_by: Option<String>,
    /// Why it was refused: a stable name, as in the `type` of a problem.
    pub reason: Option<String>,
    /// What to tell the person who asked, in words. While it is being checked, that they should not do it again.
    pub detail: Option<String>,
    /// What staff have to check in the other system, because Harbor cannot confirm it.
    pub by_hand: Option<String>,
    /// It was done there and could not be written here yet.
    pub copy_problem: Option<String>,
    /// The person who asked has not been informed of the result. When it was refused, staff have to inform them.
    pub not_told: bool,
    /// The other system refused to end this membership, and it goes on there with its charges. Somebody has to end it
    /// there. Harbor checks every day, and this turns false when the membership has a last day there.
    pub to_end_there: bool,
    /// The next charge for that membership, as far as the other system says so.
    pub next_charge_on: Option<NaiveDate>,
    pub next_charge_minor: Option<i64>,
    pub currency: String,
}

const SENT: &str = "SELECT c.id, c.club_id, c.kind AS what, CASE WHEN c.state IN ('done', 'refused') THEN c.state ELSE 'checking' END AS state, c.state = 'held' AS held, c.person_id,
    p.first_name || ' ' || p.last_name AS person, c.subject_id AS about_id, c.asked_at, c.decided_at, c.actor ->> 'name' AS asked_by, c.reason,
    CASE c.state WHEN 'held' THEN 'Waiting to be processed. No action is needed.' WHEN 'saved' THEN 'Waiting to be processed. No action is needed.'
      WHEN 'sent' THEN 'We are checking whether this went through. Please do not do it again yet.'
      WHEN 'done' THEN CASE WHEN c.copy_problem IS NULL OR c.arrived_at IS NOT NULL THEN 'It is done in the other system.' ELSE 'It is done in the other system, and shows here after the next update.' END
      WHEN 'not_known' THEN 'We are checking whether this went through. Please do not do it again yet.' ELSE c.words END AS detail, c.by_hand,
    CASE WHEN c.arrived_at IS NULL THEN c.copy_problem END AS copy_problem, c.decided_at IS NOT NULL AND c.seen_at IS NULL AS not_told,
    c.to_end_there, c.next_charge_on, c.next_charge_minor, k.currency
  FROM platform.command c JOIN platform.club k ON k.id = c.club_id LEFT JOIN people.person p ON p.id = c.person_id";

pub async fn shown(db: &mut PgConnection, id: Uuid) -> Result<SentRequest> {
    let found = sqlx::query_as(fixed(format!("{SENT} WHERE c.id = $1"))).bind(id).fetch_optional(db).await?;
    found.ok_or_else(|| Error::not_found("request"))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SentFilter {
    pub club_id: Option<Uuid>,
    /// Only what needs attention: the result is not confirmed yet, it was refused and the person who asked has not been informed,
    /// or a membership still has to be ended in the other system.
    #[serde(default)]
    pub open: bool,
}

/// What Harbor asked a club's current system to do, newest first. At most 200. Payments that somebody else asked for take `accounts.read` as well.
#[utoipa::path(get, path = "/v1/requests", operation_id = "listRequests", tag = "Connected systems", params(SentFilter), responses((status = 200, body = [SentRequest])))]
pub async fn list(State(app): State<App>, caller: Caller, Query(q): Query<SentFilter>) -> Result<Json<Vec<SentRequest>>> {
    let clubs = caller.clubs("desk.use")?;
    let money = caller.clubs_or_none("accounts.read");
    let rows = sqlx::query_as(fixed(format!(
        "{SENT} WHERE ($1::uuid IS NULL OR c.club_id = $1) AND ($2::uuid[] IS NULL OR c.club_id = ANY($2))
           AND (c.kind <> 'pay' OR $4::uuid[] IS NULL OR c.club_id = ANY($4) OR c.actor ->> 'id' = $5)
           AND (NOT $3 OR c.state IN ('held', 'saved', 'sent', 'not_known') OR (c.state = 'refused' AND c.seen_at IS NULL) OR c.to_end_there OR (c.copy_problem IS NOT NULL AND c.arrived_at IS NULL))
         ORDER BY c.asked_at DESC LIMIT 200"
    )))
    .bind(q.club_id)
    .bind(clubs)
    .bind(q.open)
    .bind(&money)
    .bind(caller.id().to_string())
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(rows))
}

/// Whether the caller may see this request, as in the list. For anybody else there is none.
fn visible(caller: &Caller, command: &Command) -> Result<()> {
    caller.need_of("desk.use", command.club_id, "request")?;
    if command.act.kind() == Kind::Pay && command.actor["id"] != json!(caller.id()) {
        caller.need_of("accounts.read", command.club_id, "request")?;
    }
    Ok(())
}

/// The state of a request.
#[utoipa::path(get, path = "/v1/requests/{id}", operation_id = "readRequest", tag = "Connected systems", params(("id" = Uuid, Path)),
    responses((status = 200, body = SentRequest), (status = 404, body = Problem)))]
pub async fn one(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<SentRequest>> {
    caller.need_any(&["desk.use"])?;
    let mut db = app.pool.acquire().await?;
    let command = read(&mut db, id).await?;
    visible(&caller, &command)?;
    if command.actor["id"] == json!(caller.id()) {
        seen(&mut db, id).await?;
    }
    Ok(Json(shown(&mut db, id).await?))
}

/// Record that the person who asked was informed of the result.
#[utoipa::path(post, path = "/v1/requests/{id}/told", operation_id = "toldAboutRequest", tag = "Connected systems", params(("id" = Uuid, Path)),
    responses((status = 200, body = SentRequest), (status = 404, body = Problem), (status = 409, body = Problem)))]
pub async fn told(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap) -> Result<Answer> {
    caller.person()?;
    caller.need_any(&["desk.use"])?;
    let command = read(&mut *app.pool.acquire().await?, id).await?;
    visible(&caller, &command)?;
    let mut change = begin_change!(app, caller, headers, (), &format!("POST /v1/requests/{id}/told"));
    let tx = &mut change.tx;
    if locked(tx, id).await?.is_open() {
        return Err(Error::conflict("This request has no confirmed result yet."));
    }
    seen(tx, id).await?;
    audit(tx, &caller.actor(), "request.told", ("request", id), command.person_id, None, Some(json!({ "club_id": command.club_id }))).await?;
    let answer = Answer::unversioned(StatusCode::OK, &shown(tx, id).await?)?;
    change.finish(&app, answer).await
}

/// What it takes to ask for this. Whoever says how it ended needs the same, because that changes the same things here.
fn takes(kind: Kind) -> &'static str {
    match kind {
        Kind::Book | Kind::CancelBooking | Kind::ShowUp => "bookings.write",
        Kind::WriteVisit | Kind::GiveCard | Kind::EndCard => "desk.use",
        Kind::AddPerson | Kind::ChangePerson => "people.write",
        Kind::Join | Kind::Freeze | Kind::EndFreeze => "memberships.sell",
        Kind::CancelMembership => "memberships.write",
        Kind::Pay => "billing.write",
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SettleRequest {
    /// Whether it was completed there. For a membership that has to be ended there, false says that it goes on after all.
    pub done: bool,
    /// What the other system shows.
    pub note: String,
}

/// Record the result of a request after checking the other system. It takes `desk.use` and the permission to ask for the
/// same thing. For one about money it takes a person who signed in within the last 10 minutes, and it is refused while a
/// bank has not confirmed the payment.
#[utoipa::path(post, path = "/v1/requests/{id}/settle", operation_id = "settleRequest", tag = "Connected systems", params(("id" = Uuid, Path)), request_body = SettleRequest,
    responses((status = 200, body = SentRequest), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn settle(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Sent<SettleRequest>) -> Result<Answer> {
    // Somebody looked there.
    caller.person()?;
    caller.need_any(&["desk.use"])?;
    let before = read(&mut *app.pool.acquire().await?, id).await?;
    let club = before.club_id;
    visible(&caller, &before)?;
    caller.need_at(takes(before.act.kind()), club)?;
    let money = before.act.kind().is_money();
    if money {
        caller.just_proved()?;
    }
    let Json(body) = body?;
    let note = body.note.trim();
    if note.is_empty() {
        return Err(Error::invalid("note", "Enter what the other system shows."));
    }
    // What the other system shows right now comes first.
    if money && before.state == "not_known" {
        sqlx::query("UPDATE platform.command SET look_at = now() WHERE id = $1 AND state = 'not_known'").bind(id).execute(&app.pool).await?;
        look(&app, id).await?;
    }
    let shows = if before.to_end_there && body.done {
        sqlx::query("UPDATE platform.command SET look_at = now() WHERE id = $1 AND to_end_there").bind(id).execute(&app.pool).await?;
        Some(ends::look(&app, id).await?)
    } else {
        None
    };
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/requests/{id}/settle"));
    let tx = &mut change.tx;
    sqlx::query("SELECT platform.steady()").execute(&mut **tx).await?;
    let command = locked(tx, id).await?;
    if before.to_end_there {
        if command.to_end_there {
            if shows == Some(ends::Shows::GoesOn) {
                return Err(Error::conflict("This membership has no last day in the other system yet. End it there, and then record it."));
            }
            ends::said(tx, &command, body.done, &caller.actor(), note).await?;
        }
        let answer = Answer::unversioned(StatusCode::OK, &shown(tx, id).await?)?;
        return change.finish(&app, answer).await;
    }
    if command.state != "not_known" {
        return Err(Error::conflict("This request has a result already, or Harbor is still waiting for the response."));
    }
    match command.still.as_deref() {
        Some("on_its_way") => {
            return Err(Error::because(
                409,
                "still_checking",
                "The payment is there, and the bank has not confirmed the result yet. Harbor checks every hour and records the result automatically.",
            ));
        }
        Some("too_often") if !body.done => {
            return Err(Error::conflict("It is there more than once. Refund the excess, and then record it as completed."));
        }
        Some("taken_back") if body.done => return Err(Error::conflict("It was reversed there, so it cannot be recorded as completed.")),
        _ => {}
    }
    // Until then it can still arrive, and "it is not there" would be wrong a moment later.
    let late = match link(tx, club).await?.and_then(|l| l.connector.about().can(command.act.kind())) {
        Some(Find::After(seconds)) => i64::from(seconds),
        _ => STOPPED_AFTER,
    };
    if !body.done && command.sent_at.is_some_and(|t| (Utc::now() - t).num_seconds() < late) {
        return Err(Error::conflict("It may still arrive there. Check again in a minute."));
    }
    let actor = caller.actor();
    let end = if body.done {
        End::Done(Made::default())
    } else {
        End::Refused("refused_there".into(), "The club checked, and it was not done. Please try again.".into())
    };
    decided(tx, id, end, Some((&actor, note))).await?;
    audit(tx, &actor, "request.settled", ("request", id), command.person_id, None, Some(json!({ "club_id": club, "done": body.done, "reason": note }))).await?;
    let answer = Answer::unversioned(StatusCode::OK, &shown(tx, id).await?)?;
    change.finish(&app, answer).await
}
