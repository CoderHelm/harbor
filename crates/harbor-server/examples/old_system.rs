//! Puts an invented club system behind a club and makes it fail on purpose, over HTTP, for tests that run Harbor from
//! outside. It is a program of its own beside Harbor, on the same database, and no install has it.
//!
//! `DATABASE_URL=... cargo run -p harbor-server --example old_system` prints its address.

use std::collections::VecDeque;
use std::io::Write;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::Utc;
use harbor::connected::wire;
use harbor_core::acting::faults::{Fault, Other};
use harbor_core::acting::pretend::{CODE, System};
use harbor_core::acting::{Call, Reply};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

struct Broken(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Broken {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

impl IntoResponse for Broken {
    fn into_response(self) -> Response {
        (StatusCode::INTERNAL_SERVER_ERROR, format!("{:#}", self.0)).into_response()
    }
}

fn or_none<T: IntoResponse>(found: Option<T>) -> Response {
    found.map_or_else(|| (StatusCode::NOT_FOUND, "Nothing is passed on at this club yet.").into_response(), IntoResponse::into_response)
}

/// Says that the system this club moves from is the invented one. Harbor's own route then chooses what is passed on.
async fn known(State(pool): State<PgPool>, Path(club): Path<Uuid>) -> Result<Response, Broken> {
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO platform.feed (id, source) SELECT gen_random_uuid(), source FROM platform.move WHERE club_id = $1 ON CONFLICT DO NOTHING")
        .bind(club)
        .execute(&mut *tx)
        .await?;
    let done = sqlx::query(
        "INSERT INTO platform.app_connection (id, feed_id, connector) SELECT gen_random_uuid(), f.id, $2 FROM platform.feed f JOIN platform.move m ON m.source = f.source
         WHERE m.club_id = $1 ON CONFLICT (feed_id) DO UPDATE SET connector = excluded.connector",
    )
    .bind(club)
    .bind(CODE)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(if done.rows_affected() == 0 { (StatusCode::CONFLICT, "This club has no move yet.").into_response() } else { StatusCode::NO_CONTENT.into_response() })
}

/// What the system knows from now on, in its own ids. Whatever was on its way to it is gone.
async fn set(State(pool): State<PgPool>, Path(club): Path<Uuid>, Json(system): Json<System>) -> Result<StatusCode, Broken> {
    wire::pretend(&pool, club, system, &[]).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Everything in it, with what has arrived by now.
async fn show(State(pool): State<PgPool>, Path(club): Path<Uuid>) -> Result<Response, Broken> {
    let found = wire::invented(&pool, club, |system| {
        system.arrive(Utc::now());
        json!({ "system": system.other, "next": system.next })
    });
    Ok(or_none(found.await?.map(Json)))
}

/// What goes wrong with the next calls, one for each. A question at a door is a call too.
async fn next(State(pool): State<PgPool>, Path(club): Path<Uuid>, Json(faults): Json<VecDeque<Fault>>) -> Result<Response, Broken> {
    let found = wire::invented(&pool, club, |system| system.next = faults);
    Ok(or_none(found.await?.map(|()| StatusCode::NO_CONTENT)))
}

/// Its own staff do something there, such as take a payment, while Harbor knows nothing of it. No fault touches this.
async fn staff(State(pool): State<PgPool>, Path((club, what)): Path<(Uuid, String)>, Json(body): Json<Value>) -> Result<Response, Broken> {
    let call = Call::json(&format!("/{what}"), &body, true);
    let found = wire::invented(&pool, club, |system| {
        system.arrive(Utc::now());
        system.other.answer(&call, Utc::now())
    });
    Ok(or_none(found.await?.map(|Reply { status, body }| (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY), body))))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let pool = PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
    let app = Router::new()
        .route("/clubs/{club}/known", post(known))
        .route("/clubs/{club}/system", put(set))
        .route("/clubs/{club}/system", get(show))
        .route("/clubs/{club}/next", put(next))
        .route("/clubs/{club}/staff/{*what}", post(staff))
        .with_state(pool);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    println!("http://{}", listener.local_addr()?);
    std::io::stdout().flush()?;
    axum::serve(listener, app).await?;
    Ok(())
}
