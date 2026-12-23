//! Tells the email that was on record before that there is another one now, and takes an objection to it.

use axum::extract::rejection::{FormRejection, QueryRejection};
use axum::extract::{Form, Query, State};
use axum::response::Response;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::limits::{self, count};
use super::proof::Own;
use super::{mail, page};
use crate::address::Address;
use crate::app::App;
use crate::auth::{hash, secret};
use crate::change::audit;
use crate::error::Result;

/// Not sent yet, and nobody is sending it. After one that failed or was never finished it waits five minutes, then
/// twice as long each time. After the eighth it is on the list for staff.
const DUE: &str = "told_at IS NULL AND tries < 8 AND (taken_at IS NULL OR taken_at < now() - make_interval(mins => 5 * (1 << greatest(tries - 1, 0))))";

/// Sends what has not been sent. Called after every change, so it goes out at once.
pub async fn tell(app: &App) -> Result<()> {
    if !mail::can_send(app) {
        return Ok(());
    }
    let left: Vec<Uuid> = sqlx::query_scalar(crate::db::fixed(format!("SELECT id FROM members.email_change WHERE {DUE} ORDER BY made_at LIMIT 100")))
        .fetch_all(&app.pool)
        .await?;
    if left.is_empty() {
        return Ok(());
    }
    let own = Own::read(&app.pool).await?;
    for id in left {
        // Taken first, so two copies of this program do not both send it.
        let take = format!(
            "UPDATE members.email_change c SET taken_at = now(), tries = tries + 1, object_token = coalesce(object_token, $2) FROM people.person p WHERE c.id = $1 AND {DUE} AND p.id = c.person_id
             RETURNING c.before, p.first_name, c.object_token"
        );
        let row: Option<(Vec<String>, String, String)> = sqlx::query_as(crate::db::fixed(take)).bind(id).bind(secret()).fetch_optional(&app.pool).await?;
        let Some((before, name, token)) = row else { continue };
        sqlx::query("UPDATE members.email_change SET object_hash = $2 WHERE id = $1").bind(id).bind(hash(&token)).execute(&app.pool).await?;
        let link = own.address.as_ref().map(|a| format!("{a}/v1/oauth/not-me?token={token}"));
        match mail::send_change(app, id, &before, &name, link.as_deref()).await {
            Ok(()) => {
                sqlx::query("UPDATE members.email_change SET told_at = now(), object_token = NULL WHERE id = $1").bind(id).execute(&app.pool).await?;
            }
            // The next one may still go out.
            Err(e) => tracing::error!(error = %e, change = %id, "could not tell an email that there is another one now"),
        }
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct Token {
    token: String,
}

fn gone() -> Response {
    page::sorry(400, "This link does not work any more", "If your email at the club is wrong, call the club or go to the desk.")
}

/// The page behind the link. Opening it changes nothing, since mail programs open links by themselves.
pub async fn ask(State(app): State<App>, from: Address, q: Result<Query<Token>, QueryRejection>) -> Result<Response> {
    if count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let Ok(Query(q)) = q else { return Ok(gone()) };
    let open: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members.email_change WHERE object_hash = $1 AND objected_at IS NULL AND settled_at IS NULL AND made_at > now() - interval '30 days')")
        .bind(hash(&q.token))
        .fetch_one(&app.pool)
        .await?;
    Ok(if open { page::not_me(&q.token) } else { gone() })
}

pub async fn object(State(app): State<App>, from: Address, form: Result<Form<Token>, FormRejection>) -> Result<Response> {
    if count(&app.pool, None, &limits::SIGN_IN, &from.counted()).await.is_err() {
        return Ok(page::sorry(429, "Too many tries", "Wait a minute, then try again."));
    }
    let Ok(Form(form)) = form else { return Ok(gone()) };
    let mut tx = app.pool.begin().await?;
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE members.email_change SET objected_at = now() WHERE object_hash = $1 AND objected_at IS NULL AND settled_at IS NULL AND made_at > now() - interval '30 days' RETURNING id, person_id",
    )
    .bind(hash(&form.token))
    .fetch_optional(&mut *tx)
    .await?;
    let Some((change, person)) = row else { return Ok(gone()) };
    // Waits for a sign-in that is being finished, so that one ends too.
    sqlx::query("SELECT 1 FROM people.person WHERE id = $1 FOR UPDATE").bind(person).execute(&mut *tx).await?;
    let ended: i64 = sqlx::query_scalar("SELECT members.end_sessions($1, 'email_objected')").bind(person).fetch_one(&mut *tx).await?;
    let actor = json!({ "kind": "harbor", "name": "Whoever has the old email" });
    audit(&mut tx, &actor, "person.email_objected", ("person", person), Some(person), None, Some(json!({ "count": ended, "with_id": change }))).await?;
    tx.commit().await?;
    Ok(page::sorry(200, "Thank you", "Nobody can sign in with the new email now. Go to the club or call them, so they can put the right one back."))
}
