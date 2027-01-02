//! The way of a request to the other system. The invented one answers in the database, and a real one is called by
//! `reader::carry`, in this program or in a function of its own.

use std::collections::VecDeque;
use std::ops::RangeInclusive;
use std::time::Duration;

use chrono::{DateTime, Utc};
use harbor_core::acting::faults::{Fault, Faulty};
use harbor_core::acting::pretend::{self, System};
use harbor_core::acting::{Act, Ask, Call, Came, Ended, Lost, Place, Reply, Sight, SignedIn, Step, Word, talk, whose_sign_in};
use sqlx::PgPool;
use sqlx::types::Json;
use tokio::time::Instant;
use uuid::Uuid;

use super::Link;
use crate::app::App;
use crate::error::Result;
use crate::reader::carry::{self, Brought, Errand, MemberSignIn, WHOLE, What, member_host};
use crate::reader::outside::seal_sign_in;

/// The invented system with everything that is on its way to it.
pub type Pretend = Faulty<System>;

const NO_WAY: &str = "The demo calls no other system.";

/// How many calls go to one connection at once. A slow system then holds up only its own clubs.
const AT_ONCE: i32 = 12;
/// How many of them can be changes. The others are for doors.
const CHANGES_AT_ONCE: i32 = 8;
/// The places of members who come over with their sign-in. They are beside the others, so that whoever sends made up names
/// takes none from a door.
const COMING_OVER: RangeInclusive<i32> = 13..=15;
/// What is said of a request that found no place.
const BUSY: &str = "Too many requests were waiting for this system.";
/// How long a change waits for its turn before it ends as not done.
const TURN: Duration = Duration::from_secs(4);
/// The same for a question. A crowd at the doors gets its turn in this time, and with a slow system nobody stands waiting.
const TURN_TO_ASK: Duration = Duration::from_millis(300);

/// The same for a member who comes over. The request of their phone is held open meanwhile, and email is always there.
const TURN_TO_COME_OVER: Duration = Duration::from_secs(1);

fn is_invented(link: &Link) -> bool {
    link.connector.about().code == pretend::CODE
}

/// Until how many seconds after a request was marked as sent it can really have left.
pub fn may_leave_within(link: &Link) -> i64 {
    if is_invented(link) { 0 } else { WHOLE.as_secs().cast_signed() }
}

async fn run<T>(app: &App, link: &Link, mark: Uuid, next: impl Fn(Place<'_>, &[Reply]) -> Step<T>) -> Ended<T> {
    let mark = mark.to_string();
    let place = Place { settings: &link.settings, mark: &mark, time_zone: &link.time_zone };
    talk(|heard| next(place, heard), |call| invented_answer(app, link, call)).await
}

async fn invented_answer(app: &App, link: &Link, call: Call) -> Result<Reply, Lost> {
    answer(&app.pool, link.club, &call).await.map_err(|e| {
        tracing::error!(error = %e, "the invented system could not answer");
        Lost { left: true, words: NONE.into() }
    })?
}

/// A place among the calls to one connection. It is given back when the call has ended, also when nobody waits for it.
struct Turn {
    /// Gone once the place was given back.
    pool: Option<PgPool>,
    connection: Uuid,
    call: Uuid,
}

impl Turn {
    /// A free place, or nothing when none becomes free in time. A question leaves the places of changes for last.
    async fn wait(app: &App, connection: Uuid, (places, length): (RangeInclusive<i32>, Duration), within: Duration) -> Result<Option<Self>> {
        let (call, end) = (Uuid::now_v7(), Instant::now() + within);
        // Soon at first, since of many who come at once only one gets the place that all of them saw free.
        let mut wait = Duration::from_millis(5);
        loop {
            let mine: Option<i32> = sqlx::query_scalar(
                "INSERT INTO platform.connected_call (connection_id, place, call_id, until)
                 SELECT $1, n, $2, now() + make_interval(secs => $4) FROM generate_series($6, $3) n
                 WHERE NOT EXISTS (SELECT 1 FROM platform.connected_call c WHERE c.connection_id = $1 AND c.place = n AND c.until > now()) ORDER BY n <= $5, random() LIMIT 1
                 ON CONFLICT (connection_id, place) DO UPDATE SET call_id = excluded.call_id, until = excluded.until WHERE connected_call.until <= now()
                 RETURNING place",
            )
            .bind(connection)
            .bind(call)
            .bind(places.end())
            .bind((within + length + Duration::from_secs(2)).as_secs_f64())
            .bind(CHANGES_AT_ONCE)
            .bind(places.start())
            .fetch_optional(&app.pool)
            .await?;
            if mine.is_some() {
                return Ok(Some(Self { pool: Some(app.pool.clone()), connection, call }));
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_millis(60));
        }
    }

    async fn end(mut self) {
        if let Some(pool) = self.pool.take() {
            // On its own, since nobody may be left to wait for it in just this moment.
            let _ = tokio::spawn(Self::free(pool, self.connection, self.call)).await;
        }
    }

    async fn free(pool: PgPool, connection: Uuid, call: Uuid) {
        let ended = sqlx::query("UPDATE platform.connected_call SET until = now() WHERE connection_id = $1 AND call_id = $2")
            .bind(connection)
            .bind(call)
            .execute(&pool)
            .await;
        if let Err(e) = ended {
            // It is free again at its time.
            tracing::warn!(error = %e, "a place among the calls could not be given back");
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.take() {
            tokio::spawn(Self::free(pool, self.connection, self.call));
        }
    }
}

/// Nothing came back in time, or nothing was sent.
enum Silence {
    NotSent(&'static str),
    NoAnswer,
}

/// Has it carried to a real system, by this program or by the function that may call out.
async fn away(app: &App, link: &Link, mark: Uuid, what: What, within: Duration) -> Result<Brought, Silence> {
    // A copy of the demo has only the invented system, and no way out to any other.
    if app.place.is_some() {
        return Err(Silence::NotSent(NO_WAY));
    }
    let changes = matches!(what, What::Act(_));
    let (places, patience) = match what {
        What::Act(_) => ((1..=CHANGES_AT_ONCE, WHOLE), TURN),
        What::Find(..) => ((1..=AT_ONCE, within), TURN),
        What::Ask(_) => ((1..=AT_ONCE, within), TURN_TO_ASK.min(within)),
        What::SignIn(_) => ((COMING_OVER, within), TURN_TO_COME_OVER.min(within)),
    };
    let began = Instant::now();
    let (its, connection) = (app.clone(), link.connection);
    // On its own, so that a place that was just taken is given back when nobody waits for it any more.
    let waited = tokio::spawn(async move { Turn::wait(&its, connection, places, patience).await }).await;
    let turn = match waited.unwrap_or_else(|e| Err(anyhow::Error::from(e).into())) {
        Ok(Some(turn)) => turn,
        Ok(None) => return Err(Silence::NotSent(BUSY)),
        Err(e) => {
            tracing::error!(error = %e, "a request to another system found no place");
            return Err(Silence::NotSent("Harbor could not send it."));
        }
    };
    // Waiting for a turn is part of the time a door has. A change has its whole time from here on.
    let left = if changes { WHOLE.saturating_sub(began.elapsed()) } else { within.saturating_sub(began.elapsed()) };
    let now = Utc::now();
    let errand = Errand {
        // A request is carried under its own id, so that it is carried once.
        id: if changes { mark } else { Uuid::now_v7() },
        connection: link.connection,
        connector: link.connector.about().code.into(),
        settings: link.settings.clone(),
        time_zone: link.time_zone.clone(),
        mark,
        what,
        asked_at: now,
        until: now + left,
    };
    let brought = match &app.reader {
        Some(reader) => Ok(reader.carry(&errand).await),
        None => by_file(app, &errand, left).await,
    };
    turn.end().await;
    brought
}

/// Leaves a file for the function that may call out, and waits for its reply.
async fn by_file(app: &App, errand: &Errand, within: Duration) -> Result<Brought, Silence> {
    let end = Instant::now() + within;
    let lost = |e: anyhow::Error| {
        tracing::error!(error = %format!("{e:#}"), "a request could not be handed over, or its reply not read");
        // Its file may be there all the same.
        Silence::NoAnswer
    };
    carry::send(&app.files, errand).await.map_err(lost)?;
    let mut wait = Duration::from_millis(60);
    loop {
        tokio::time::sleep(wait).await;
        if let Some(brought) = carry::reply_to(&app.files, errand.id).await.map_err(lost)? {
            if !matches!(errand.what, What::Act(_)) {
                forget(app, errand.id).await;
            }
            return Ok(brought);
        }
        if Instant::now() >= end {
            return Err(Silence::NoAnswer);
        }
        wait = (wait * 5 / 4).min(Duration::from_millis(400));
    }
}

async fn forget(app: &App, id: Uuid) {
    if let Err(e) = carry::forget(&app.files, id).await {
        tracing::warn!(error = %format!("{e:#}"), "a reply that was read could not be removed");
    }
}

/// The reply to a request that came after whoever sent it had stopped waiting.
pub async fn late(app: &App, command: Uuid) -> Result<Option<Ended<Came>>> {
    Ok(match carry::reply_to(&app.files, command).await? {
        Some(Brought::Act(came)) => Some(came),
        _ => None,
    })
}

/// What came back for a request is written down, and its file is not needed any more.
pub async fn written(app: &App, link: &Link, command: Uuid) {
    if app.reader.is_none() && !is_invented(link) {
        forget(app, command).await;
    }
}

const NONE: &str = "No answer came.";

async fn answer(pool: &PgPool, club: Uuid, call: &Call) -> Result<Result<Reply, Lost>> {
    let said = invented(pool, club, |system| {
        let slow = if let Some(Fault::Slow(seconds)) = system.next.front() { *seconds } else { 0 };
        (slow, system.send(call, Utc::now()))
    });
    let said = match said.await? {
        Some((slow, said)) => {
            tokio::time::sleep(Duration::from_secs(slow.into())).await;
            Some(said)
        }
        None => None,
    };
    Ok(said.unwrap_or_else(|| Err(Lost { left: false, words: "This club has no sample system.".into() })))
}

/// Does something in the invented system of a club, or nothing where there is none.
pub async fn invented<T>(pool: &PgPool, club: Uuid, work: impl FnOnce(&mut Pretend) -> T) -> Result<Option<T>> {
    let mut tx = pool.begin().await?;
    let found: Option<Option<Json<Pretend>>> =
        sqlx::query_scalar("SELECT pretend FROM platform.connected WHERE club_id = $1 FOR UPDATE").bind(club).fetch_optional(&mut *tx).await?;
    let Some(Json(mut system)) = found.flatten() else {
        return Ok(None);
    };
    let said = work(&mut system);
    sqlx::query("UPDATE platform.connected SET pretend = $2 WHERE club_id = $1").bind(club).bind(Json(&system)).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(said))
}

pub async fn act(app: &App, link: &Link, command: Uuid, act: &Act) -> Ended<Came> {
    if is_invented(link) {
        return run(app, link, command, |place, heard| link.connector.act(place, act, heard)).await;
    }
    match away(app, link, command, What::Act(act.clone()), WHOLE).await {
        Ok(Brought::Act(came)) => came,
        Err(Silence::NotSent(why)) => Ended::NotReached(why.into()),
        // Whatever this was, it may have been sent.
        Ok(_) | Err(Silence::NoAnswer) => Ended::NotKnown(NONE.into()),
    }
}

pub async fn find(app: &App, link: &Link, command: Uuid, act: &Act, asked_at: DateTime<Utc>) -> Ended<Sight> {
    if is_invented(link) {
        return run(app, link, command, |place, heard| link.connector.find(place, act, asked_at, heard)).await;
    }
    match away(app, link, command, What::Find(act.clone(), asked_at), WHOLE).await {
        Ok(Brought::Find(sight)) => sight,
        Err(Silence::NotSent(why)) => Ended::NotReached(why.into()),
        Ok(_) | Err(Silence::NoAnswer) => Ended::NotReached(NONE.into()),
    }
}

/// No answer in `within` is no answer, and never a no.
pub async fn ask(app: &App, link: &Link, ask: &Ask, within: Duration) -> Ended<Word> {
    let mark = Uuid::now_v7();
    let asked = async {
        if is_invented(link) {
            return run(app, link, mark, |place, heard| link.connector.ask(place, ask, heard)).await;
        }
        match away(app, link, mark, What::Ask(ask.clone()), within).await {
            Ok(Brought::Ask(word)) => word,
            Err(Silence::NotSent(why)) => Ended::NotReached(why.into()),
            Ok(_) | Err(Silence::NoAnswer) => Ended::NotReached(NONE.into()),
        }
    };
    tokio::time::timeout(within, asked).await.unwrap_or_else(|_| Ended::NotReached("No answer came in time.".into()))
}

/// Whose sign-in in the members' own app there this is. Two different systems have to agree, and no answer is nobody.
pub async fn whose(app: &App, link: &Link, address: &str, name: &str, token: &str, within: Duration) -> Ended<SignedIn> {
    let asked = async {
        if is_invented(link) {
            if !member_host(address).is_some_and(|host| link.connector.members_hosts(&link.settings).contains(&host)) {
                return Ended::NotReached("That is not an address of this system.".into());
            }
            let place = Place { settings: &link.settings, mark: "", time_zone: &link.time_zone };
            let member = |mut call: Call| {
                call.headers.push(("authorization".into(), pretend::basic(name, token)));
                invented_answer(app, link, call)
            };
            return whose_sign_in(&*link.connector, place, name, member, |call| invented_answer(app, link, call)).await;
        }
        let sealed = match seal_sign_in(&app.files, app.team_id(), link.connection, address, (name, token)).await {
            Ok(Some(sealed)) => sealed,
            Ok(None) => return Ended::NotReached("Harbor has no key to seal a sign-in with yet.".into()),
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "a sign-in could not be sealed");
                return Ended::NotReached("Harbor could not send it.".into());
            }
        };
        let theirs = MemberSignIn { address: address.into(), sealed };
        match away(app, link, Uuid::now_v7(), What::SignIn(theirs), within).await {
            Ok(Brought::SignIn(said)) => said,
            Err(Silence::NotSent(why)) => Ended::NotReached(why.into()),
            Ok(_) | Err(Silence::NoAnswer) => Ended::NotReached(NONE.into()),
        }
    };
    tokio::time::timeout(within, asked).await.unwrap_or_else(|_| Ended::NotReached("No answer came in time.".into()))
}

/// Puts the invented system behind a club, for the demo and for tests.
pub async fn pretend(pool: &PgPool, club: Uuid, system: System, faults: &[Fault]) -> Result<()> {
    let system: Pretend = Faulty::new(system, faults.iter().copied().collect::<VecDeque<_>>());
    sqlx::query("UPDATE platform.connected SET pretend = $2 WHERE club_id = $1").bind(club).bind(Json(system)).execute(pool).await?;
    Ok(())
}
