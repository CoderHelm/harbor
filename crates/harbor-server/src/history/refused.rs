//! What someone tried and was not allowed to do.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, OnceLock};

use axum::extract::{MatchedPath, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Line, put};
use crate::app::App;
use crate::auth::Caller;
use crate::error::Result;

/// What is only read, and still matters when it is refused. Every change does.
pub const WATCHED: &[&str] = &[
    "readAuditLog",
    "askAuditLog",
    "downloadAuditLog",
    "readExport",
    "downloadExport",
    "importProblemsFile",
    "listStaff",
    "listRoles",
    "listKeys",
    "downloadJournal",
];

/// Travels with a request until it is known who sent it.
#[derive(Clone, Default)]
pub struct Sender(Arc<OnceLock<(Value, Uuid, &'static str)>>);

impl Sender {
    pub fn is(&self, caller: &Caller) {
        let kind = if matches!(caller, Caller::Key { .. }) { "api_key" } else { "staff_user" };
        self.0.get_or_init(|| (caller.actor(), caller.id(), kind));
    }
}

/// What a refusal was about, on its way out.
#[derive(Clone)]
pub struct Refusal(pub String);

/// The name of each route and what it does, by its method and path.
static ROUTES: LazyLock<HashMap<(String, String), (String, String)>> = LazyLock::new(|| {
    let spec = serde_json::to_value(crate::app::openapi()).unwrap_or_default();
    let mut all = HashMap::new();
    for (path, methods) in spec["paths"].as_object().into_iter().flatten() {
        for (method, route) in methods.as_object().into_iter().flatten() {
            let text = |k: &str| route[k].as_str().unwrap_or_default().to_string();
            let does = text("summary").split(". ").next().unwrap_or_default().trim_end_matches('.').to_string();
            all.insert((method.to_uppercase(), path.clone()), (text("operationId"), does));
        }
    }
    all
});

/// Stands before every route and writes down what was refused.
pub async fn watch(State(app): State<App>, path: MatchedPath, mut request: Request, next: Next) -> Response {
    let sender = Sender::default();
    request.extensions_mut().insert(sender.clone());
    let method = request.method().clone();
    let answer = next.run(request).await;
    let refused = answer.extensions().get::<Refusal>().is_some_and(|r| ["forbidden", "no_role"].contains(&r.0.as_str()));
    if answer.status() == StatusCode::FORBIDDEN && refused {
        let route = ROUTES.get(&(method.to_string(), path.as_str().to_string()));
        if let (Some((operation, does)), Some(who)) = (route, sender.0.get())
            && (!method.is_safe() || WATCHED.contains(&operation.as_str()))
            && let Err(e) = write(&app, who, operation, does).await
        {
            tracing::error!(error = ?e, operation, "a refusal was not written down");
        }
    }
    answer
}

/// The same refused again within the hour is counted on the line of the first time, so that a program that tries
/// thousands of times does not fill the log.
async fn write(app: &App, (actor, id, kind): &(Value, Uuid, &'static str), operation: &str, does: &str) -> Result<()> {
    let line = Uuid::now_v7();
    let mut tx = app.pool.begin().await?;
    let (times,): (i32,) = sqlx::query_as(
        "INSERT INTO platform.refusal AS r (caller_id, what, hour, line_id) VALUES ($1, $2, date_trunc('hour', now()), $3)
         ON CONFLICT (caller_id, what, hour) DO UPDATE SET times = r.times + 1, last_at = now() RETURNING times",
    )
    .bind(id)
    .bind(operation)
    .bind(line)
    .fetch_one(&mut *tx)
    .await?;
    if times == 1 {
        let after = Some(json!({ "operation": operation, "summary": does }));
        put(&mut tx, line, Line { actor, action: "access.refused", subject: (kind, *id), person: None, before: None, after }).await?;
    }
    tx.commit().await?;
    Ok(())
}
