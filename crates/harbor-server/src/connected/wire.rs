//! Carries the calls of a connector to the other system. Only this knows how they get there.

use std::collections::VecDeque;

use chrono::{DateTime, Utc};
use harbor_core::acting::faults::{Fault, Faulty};
use harbor_core::acting::pretend::{self, System};
use harbor_core::acting::{Act, Ask, Call, Came, Ended, Lost, Place, Reply, Sight, Step, Word, talk};
use sqlx::PgPool;
use sqlx::types::Json;
use uuid::Uuid;

use super::Link;
use crate::app::App;
use crate::error::Result;

/// The invented system with everything that is on its way to it.
pub type Pretend = Faulty<System>;

/// Harbor cannot act in this system yet, because nothing carries its calls there.
const NO_WAY: &str = "Harbor cannot reach this system yet.";

async fn run<T>(app: &App, link: &Link, mark: Uuid, next: impl Fn(Place<'_>, &[Reply]) -> Step<T>) -> Ended<T> {
    let mark = mark.to_string();
    let place = Place { settings: &link.settings, mark: &mark };
    let invented = link.connector.about().code == pretend::CODE;
    talk(
        |heard| next(place, heard),
        |call| async move {
            // A visitor's copy of the demo has only the invented system, and no way out to any other.
            if !invented {
                return Err(Lost { left: false, words: NO_WAY.into() });
            }
            answer(&app.pool, link.club, &call).await.map_err(|e| {
                tracing::error!(error = %e, "the invented system could not answer");
                Lost { left: true, words: "No answer came.".into() }
            })?
        },
    )
    .await
}

async fn answer(pool: &PgPool, club: Uuid, call: &Call) -> Result<Result<Reply, Lost>> {
    let said = invented(pool, club, |system| {
        let slow = if let Some(Fault::Slow(seconds)) = system.next.front() { *seconds } else { 0 };
        (slow, system.send(call, Utc::now()))
    });
    let said = match said.await? {
        Some((slow, said)) => {
            tokio::time::sleep(std::time::Duration::from_secs(slow.into())).await;
            Some(said)
        }
        None => None,
    };
    Ok(said.unwrap_or_else(|| Err(Lost { left: false, words: NO_WAY.into() })))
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
    run(app, link, command, |place, heard| link.connector.act(place, act, heard)).await
}

pub async fn find(app: &App, link: &Link, command: Uuid, act: &Act, asked_at: DateTime<Utc>) -> Ended<Sight> {
    run(app, link, command, |place, heard| link.connector.find(place, act, asked_at, heard)).await
}

/// No answer in `within` is no answer, and never a no.
pub async fn ask(app: &App, link: &Link, ask: &Ask, within: std::time::Duration) -> Ended<Word> {
    let asked = run(app, link, Uuid::now_v7(), |place, heard| link.connector.ask(place, ask, heard));
    tokio::time::timeout(within, asked).await.unwrap_or_else(|_| Ended::NotReached("No answer came in time.".into()))
}

/// Puts the invented system behind a club, for the demo and for tests.
pub async fn pretend(pool: &PgPool, club: Uuid, system: System, faults: &[Fault]) -> Result<()> {
    let system: Pretend = Faulty::new(system, faults.iter().copied().collect::<VecDeque<_>>());
    sqlx::query("UPDATE platform.connected SET pretend = $2 WHERE club_id = $1").bind(club).bind(Json(system)).execute(pool).await?;
    Ok(())
}
