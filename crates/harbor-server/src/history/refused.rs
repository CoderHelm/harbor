//! What someone tried and was not allowed to do, and a change that was not written down.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};

use axum::extract::{MatchedPath, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app::App;
use crate::auth::Caller;
use crate::change::{audit, line};
use crate::error::{Error, Result};

/// What is only read, and still matters when it is refused. Every change does.
const WATCHED: &[&str] = &[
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

#[derive(Default)]
struct Marks {
    line: AtomicBool,
    event: AtomicBool,
}

tokio::task_local! {
    /// What this request has written down so far.
    static MARKS: Arc<Marks>;
}

pub(crate) fn line_written() {
    let _ = MARKS.try_with(|m| m.line.store(true, Ordering::Relaxed));
}

/// Something happened that others hear of, so a line has to say who did it. A check-in is a record of its own, and a
/// device that stops working is nobody's doing.
pub(crate) fn event_written(kind: &str) {
    if !["entry.let_in", "entry.refused", "machine.devices_changed"].contains(&kind) {
        let _ = MARKS.try_with(|m| m.event.store(true, Ordering::Relaxed));
    }
}

/// Nothing was saved, as when someone only looks at what a change would do.
pub(crate) fn event_undone() {
    let _ = MARKS.try_with(|m| m.event.store(false, Ordering::Relaxed));
}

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
            let operation = route["operationId"].as_str().unwrap_or_default().to_string();
            let does = route["summary"].as_str().and_then(|s| s.split(". ").next()).unwrap_or(&operation).trim_end_matches('.').to_string();
            all.insert((method.to_uppercase(), path.clone()), (operation, does));
        }
    }
    all
});

/// Stands before every route. It writes down what was refused, and a change that left no line.
pub async fn watch(State(app): State<App>, path: MatchedPath, mut request: Request, next: Next) -> Response {
    let (sender, marks) = (Sender::default(), Arc::new(Marks::default()));
    request.extensions_mut().insert(sender.clone());
    let method = request.method().clone();
    let answer = MARKS.scope(marks.clone(), next.run(request)).await;
    let route = format!("{method} {}", path.as_str());
    if answer.status().is_success() && marks.event.load(Ordering::Relaxed) && !marks.line.load(Ordering::Relaxed) {
        if cfg!(debug_assertions) {
            return Error::Broken(anyhow::anyhow!("{route} told others of a change and wrote no line in the audit log")).into_response();
        }
        if let Err(e) = gap(&app, &sender, &route).await {
            tracing::error!(error = ?e, route, "a change without a line was not written down");
        }
    }
    let refused = answer.extensions().get::<Refusal>().is_some_and(|r| ["forbidden", "no_role", "directory_needed"].contains(&r.0.as_str()));
    if answer.status() == StatusCode::FORBIDDEN
        && refused
        && let (Some((operation, does)), Some(who)) = (ROUTES.get(&(method.to_string(), path.as_str().to_string())), sender.0.get())
        && (!method.is_safe() || WATCHED.contains(&operation.as_str()))
        && let Err(e) = write(&app, who, operation, does).await
    {
        tracing::error!(error = ?e, operation, "a refusal was not written down");
    }
    answer
}

/// Settings shows it until it is a month old.
async fn gap(app: &App, sender: &Sender, route: &str) -> Result<()> {
    tracing::error!(route, "a change left no line in the audit log");
    let nobody = (json!({ "kind": "harbor", "name": "Harbor" }), Uuid::nil(), "route");
    let (actor, id, _) = sender.0.get().unwrap_or(&nobody);
    audit(&mut *app.pool.acquire().await?, actor, "change.unrecorded", ("route", *id), None, None, Some(json!({ "route": route }))).await
}

/// The same refused again within the hour is counted on the line of the first time, so that a program that tries
/// thousands of times does not fill the log.
async fn write(app: &App, (actor, id, kind): &(Value, Uuid, &'static str), operation: &str, does: &str) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let times: i32 = sqlx::query_scalar(
        "INSERT INTO platform.refusal AS r (caller_id, what, hour) VALUES ($1, $2, date_trunc('hour', now()))
         ON CONFLICT (caller_id, what, hour) DO UPDATE SET times = r.times + 1, last_at = now() RETURNING times",
    )
    .bind(id)
    .bind(operation)
    .fetch_one(&mut *tx)
    .await?;
    if times == 1 {
        let after = Some(json!({ "operation": operation, "summary": does }));
        let line = line(&mut tx, actor, "access.refused", (kind, *id), None, None, after).await?;
        sqlx::query("UPDATE platform.refusal SET line_id = $3 WHERE caller_id = $1 AND what = $2 AND hour = date_trunc('hour', now())")
            .bind(id)
            .bind(operation)
            .bind(line)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
