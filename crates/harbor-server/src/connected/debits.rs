//! Asks the system a club comes from whether a payer's last payment there has ended, where its connector can find out.
//! What it cannot say stays on the list for a person.

use std::time::Duration;

use chrono::{TimeDelta, Utc};
use harbor_core::acting::{Ask, Ended, Word};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Link, link, their_id, wire};
use crate::app::App;
use crate::change::audit;
use crate::error::Result;

const WITHIN: Duration = Duration::from_secs(10);
const AGAIN: TimeDelta = TimeDelta::hours(1);

/// Whether it has ended there. None when nobody can say.
async fn ended(app: &App, link: &Link, person: Uuid) -> Result<Option<bool>> {
    let theirs = their_id(&mut *app.pool.acquire().await?, &link.source, "people", person).await?;
    let Some(person) = theirs else { return Ok(None) };
    Ok(match wire::ask(app, link, &Ask::LastCharge { person }, WITHIN).await {
        Ended::Said(Word::LastCharge { ended }) => Some(ended),
        _ => None,
    })
}

fn system(link: &Link) -> Value {
    json!({ "kind": "former", "name": link.connector.about().name })
}

/// Keeps what the other system said, unless a person has said something else in between.
async fn keep(tx: &mut PgConnection, link: &Link, (turn, account, person): (Uuid, Uuid, Uuid), ended: bool) -> Result<()> {
    let actor = system(link);
    sqlx::query("SELECT id FROM billing.account WHERE id = $1 FOR UPDATE").bind(account).execute(&mut *tx).await?;
    let said: Option<(bool, bool)> = sqlx::query_as("SELECT said_by ->> 'kind' = 'former', settled FROM platform.last_charge_now WHERE account_id = $1")
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?;
    // A person's word stands, and the same again is no news.
    if said.is_some_and(|(former, settled)| !former || settled == ended) {
        return Ok(());
    }
    let reason = if ended { "Nothing is on its way there." } else { "A payment is still on its way there." };
    sqlx::query("UPDATE platform.last_charge SET ended_at = now() WHERE account_id = $1 AND ended_at IS NULL").bind(account).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO platform.last_charge (id, turn_id, account_id, settled, reason, said_by) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(Uuid::now_v7())
        .bind(turn)
        .bind(account)
        .bind(ended)
        .bind(reason)
        .bind(&actor)
        .execute(&mut *tx)
        .await?;
    let what = if ended { "last_charge.settled" } else { "last_charge.open" };
    audit(tx, &actor, what, ("person", person), Some(person), None, Some(json!({ "club_id": link.club, "reason": reason, "part_of": turn }))).await
}

/// Asks about everybody of a switch of whom nobody has said anything yet.
pub async fn ask(app: &App, club: Uuid, turn: Uuid, payers: &[(Uuid, Vec<Uuid>)]) -> Result<()> {
    let Some(link) = link(&mut *app.pool.acquire().await?, club).await? else { return Ok(()) };
    if !link.connector.about().knows_charges {
        return Ok(());
    }
    let mut open = false;
    for (person, accounts) in payers {
        let Some(over) = ended(app, &link, *person).await? else { continue };
        open |= !over;
        let mut tx = app.pool.begin().await?;
        for account in accounts {
            keep(&mut tx, &link, (turn, *account, *person), over).await?;
        }
        tx.commit().await?;
    }
    if open { app.wake(Utc::now() + AGAIN).await } else { Ok(()) }
}

/// Asks again about what was still on its way an hour ago.
pub async fn again(app: &App) -> Result<()> {
    let open: Vec<(Uuid, Uuid, Uuid, Uuid)> = sqlx::query_as(
        "UPDATE platform.last_charge l SET asked_at = now() FROM billing.account a
         WHERE a.id = l.account_id AND a.person_id IS NOT NULL AND l.id IN (SELECT id FROM platform.last_charge_now
           WHERE open AND said_by ->> 'kind' = 'former' AND coalesce(asked_at, said_at) <= now() - interval '1 hour' ORDER BY said_at LIMIT 200)
         RETURNING l.turn_id, l.account_id, a.person_id, a.club_id",
    )
    .fetch_all(&app.pool)
    .await?;
    for (turn, account, person, club) in &open {
        ask(app, *club, *turn, &[(*person, vec![*account])]).await?;
    }
    if open.is_empty() { Ok(()) } else { app.wake(Utc::now() + AGAIN).await }
}
