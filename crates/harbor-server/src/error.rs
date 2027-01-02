//! Every failure a caller sees, as problem details (RFC 9457).

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::history::refused::Refusal;

/// Seconds after which a refusal for lack of room is worth another try.
const RETRY_AFTER: &str = "3";

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct Problem {
    /// A stable name for the kind of problem.
    #[serde(rename = "type")]
    pub kind: String,
    pub status: u16,
    /// What happened and what to do, in a plain sentence.
    pub detail: String,
    /// The field at fault, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// What fills the space at that time. Only for someone who may read the schedule there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<BlockedBy>,
}

/// A class or a closure that stands in the way of something.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BlockedBy {
    /// `session` or `hold`.
    pub kind: String,
    pub id: Uuid,
    pub name: String,
    pub space_id: Uuid,
    /// The space it is in. That can be the whole of a part, or a part that overlaps it.
    pub space: String,
    pub starts_local: String,
    pub minutes: i32,
}

/// Said when somebody else held a row for too long.
pub const BUSY: &str = "Somebody is working on this right now. Nothing was changed. Try again in a moment.";
const NO_ROOM: &str = "Many people are using Harbor right now. Wait a moment, see whether it was done, and then try again.";
const BROKEN: &str = "Something went wrong in Harbor. See whether it was done before you try again.";

/// Its type. Unlike any other `409` it is worth another try.
const IN_USE: &str = "in_use";

#[derive(Debug)]
pub enum Error {
    Told(Box<Problem>),
    /// Something broke here. The caller is told only that.
    Broken(anyhow::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What came with a request, for handlers that look at the caller's permission before they say what is wrong with it.
pub type Sent<T> = std::result::Result<Json<T>, JsonRejection>;

fn told(status: StatusCode, kind: &str, detail: impl Into<String>, field: Option<&str>) -> Error {
    Error::Told(Box::new(Problem { kind: kind.into(), status: status.as_u16(), detail: detail.into(), field: field.map(Into::into), blocked_by: None }))
}

impl Error {
    /// A refusal the screens act on by its name.
    pub fn because(status: u16, kind: &str, detail: impl Into<String>) -> Self {
        Error::Told(Box::new(Problem { kind: kind.into(), status, detail: detail.into(), field: None, blocked_by: None }))
    }
    /// Every connection is taken, or the database takes no more. This question never got there. One before it may have,
    /// so nobody is told that nothing was done.
    fn busy() -> Self {
        Error::because(503, "busy", NO_ROOM)
    }
    /// Harbor got no connection to the database, so nothing was done yet. A database that starts again or moves turns some away.
    pub(crate) fn no_connection(e: sqlx::Error) -> Self {
        if matches!(e, sqlx::Error::PoolTimedOut) {
            return e.into();
        }
        tracing::error!(error = %e, "could not connect to the database");
        Error::busy()
    }
    pub fn not_found(what: &str) -> Self {
        told(StatusCode::NOT_FOUND, "not_found", format!("There is no {what} with that id."), None)
    }
    pub fn invalid(field: &str, detail: impl Into<String>) -> Self {
        told(StatusCode::UNPROCESSABLE_ENTITY, "invalid", detail, Some(field))
    }
    pub fn conflict(detail: impl Into<String>) -> Self {
        told(StatusCode::CONFLICT, "conflict", detail, None)
    }
    /// The change belongs in the club's current system, which Harbor only follows.
    pub fn run_there(detail: impl Into<String>) -> Self {
        told(StatusCode::CONFLICT, "run_there", detail, None)
    }
    pub fn signed_out() -> Self {
        told(StatusCode::UNAUTHORIZED, "signed_out", "Sign in to continue.", None)
    }
    pub fn forbidden(detail: impl Into<String>) -> Self {
        told(StatusCode::FORBIDDEN, "forbidden", detail, None)
    }
    pub fn stale() -> Self {
        told(StatusCode::PRECONDITION_FAILED, "stale", "Someone changed this since you opened it. Load it again and repeat your change.", None)
    }
    pub fn needs_version() -> Self {
        told(StatusCode::PRECONDITION_REQUIRED, "version_needed", "Send the version you read in If-Match.", None)
    }
    pub fn needs_key() -> Self {
        told(
            StatusCode::BAD_REQUEST,
            "key_needed",
            "Send an Idempotency-Key of up to 200 characters. Use a new one for each thing you want done, and the same one when you repeat a request.",
            None,
        )
    }
    pub fn key_reused() -> Self {
        told(StatusCode::UNPROCESSABLE_ENTITY, "key_reused", "This Idempotency-Key was used for a different request.", None)
    }
}

impl Error {
    /// A statement was older than a change of the database. Its transaction was not saved, and another connection can do it.
    pub(crate) fn old_plan(&self) -> bool {
        matches!(self, Error::Broken(e) if e.chain().any(|e| e.downcast_ref::<sqlx::Error>().is_some_and(crate::db::old_plan)))
    }

    /// The transaction waited for somebody else, too long or in a circle, and was not saved. It can be done again.
    pub(crate) fn gave_way(&self) -> bool {
        match self {
            Error::Told(p) => p.kind == IN_USE,
            Error::Broken(e) => e.chain().any(|e| e.downcast_ref::<sqlx::Error>().is_some_and(crate::db::gave_way)),
        }
    }
}

/// Marks the answer to a request that another connection may do.
#[derive(Clone, Copy)]
pub(crate) struct OldPlan;

/// Marks an answer of 500 or more whose cause is the current system of a club, not Harbor.
#[derive(Clone, Copy)]
pub(crate) struct NotHere;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Told(p) => f.write_str(&p.detail),
            Error::Broken(e) => write!(f, "{e:#}"),
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        // The database's own guard, whichever change ran into it.
        match e.as_database_error().and_then(|d| d.code()).as_deref() {
            Some("HB001") => return Error::conflict("Harbor always needs one administrator for every club. Make someone else one first."),
            Some("HB002") => {
                return Error::conflict(
                    "This is the emergency administrator, who has to stay one while the company directory is needed. Name another under Sign-in first.",
                );
            }
            Some("HB003") => {
                return Error::conflict(
                    "Staff or one of the roles need the company directory, and no other one is on. Change that under Sign-in and Roles first.",
                );
            }
            Some("55P03") => return Error::because(409, IN_USE, BUSY),
            _ => {}
        }
        if matches!(e, sqlx::Error::PoolTimedOut) {
            tracing::warn!("no connection to the database was free in time");
            return Error::busy();
        }
        // The database is full, or a question took longer than a page or a team may ask.
        match e.as_database_error().and_then(|d| d.code()).as_deref() {
            Some("53300") => return Error::busy(),
            Some("57014") => {
                return Error::because(503, "too_long", "This took too long, so Harbor stopped it. Try again, or ask for less at once.");
            }
            _ => {}
        }
        match e.as_database_error().and_then(|d| d.constraint()) {
            Some("shared_one_way") => {
                Error::conflict("On some of these days a company's agreement and a shared bill would both pay for this membership. End one of them first.")
            }
            Some("company_share_by_agreement") => Error::conflict("A company pays a share by an agreement. Add the agreement to the membership instead."),
            _ => crate::moves::owner::refused(&e).unwrap_or_else(|| Error::Broken(e.into())),
        }
    }
}
impl From<JsonRejection> for Error {
    fn from(e: JsonRejection) -> Self {
        told(e.status(), "invalid", e.body_text(), None)
    }
}
impl From<anyhow::Error> for Error {
    fn from(e: anyhow::Error) -> Self {
        // It may have been told more on the way here.
        let waited = e.chain().any(|e| matches!(e.downcast_ref::<sqlx::Error>(), Some(sqlx::Error::PoolTimedOut)));
        if waited { sqlx::Error::PoolTimedOut.into() } else { Error::Broken(e) }
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Broken(e.into())
    }
}
impl From<Error> for anyhow::Error {
    fn from(e: Error) -> Self {
        match e {
            Error::Told(p) => anyhow::anyhow!(p.detail),
            Error::Broken(e) => e,
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let old = self.old_plan();
        let problem = match self {
            Error::Told(p) => *p,
            Error::Broken(e) => {
                tracing::error!(error = %format!("{e:#}"), "a request failed");
                Problem { kind: "broken".into(), status: 500, detail: BROKEN.into(), field: None, blocked_by: None }
            }
        };
        let not_here = matches!(problem.kind.as_str(), "not_reachable" | "still_checking");
        let refused = (problem.status == 403).then(|| problem.kind.clone());
        let status = StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let come_back = status == StatusCode::SERVICE_UNAVAILABLE || problem.kind == IN_USE;
        let mut answer = (status, [(header::CONTENT_TYPE, "application/problem+json")], Json(problem)).into_response();
        if come_back {
            answer.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static(RETRY_AFTER));
        }
        if not_here {
            answer.extensions_mut().insert(NotHere);
        }
        if let Some(kind) = refused {
            answer.extensions_mut().insert(Refusal(kind));
        }
        if old {
            answer.extensions_mut().insert(OldPlan);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context;

    use super::*;

    /// Whoever repeats a request may have sent it to somebody before. Harbor cannot say then that nothing was done.
    #[test]
    fn no_failure_claims_that_nothing_was_done() {
        let busy = Error::from(sqlx::Error::PoolTimedOut);
        assert_eq!(busy.into_response().status(), StatusCode::SERVICE_UNAVAILABLE);
        for words in [NO_ROOM, BROKEN] {
            assert!(words.contains("see whether it was done") || words.contains("See whether it was done"), "{words}");
            assert!(!words.to_lowercase().contains("nothing was"), "{words}");
        }
    }

    #[test]
    fn a_full_database_says_when_to_come_back() {
        let told: anyhow::Result<()> = Err(sqlx::Error::PoolTimedOut).context("the list could not be read");
        for e in [Error::from(sqlx::Error::PoolTimedOut), Error::from(told.unwrap_err())] {
            let answer = e.into_response();
            assert_eq!((answer.status().as_u16(), answer.headers()[header::RETRY_AFTER].to_str().ok()), (503, Some(RETRY_AFTER)));
        }
        let other = Error::from(anyhow::anyhow!("something else")).into_response();
        assert!(other.status() == 500 && !other.headers().contains_key(header::RETRY_AFTER));
    }
}
