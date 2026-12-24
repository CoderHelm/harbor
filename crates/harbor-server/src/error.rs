//! Every failure a caller sees, as problem details (RFC 9457).

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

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
}

/// Said when somebody else held a row for too long.
pub const BUSY: &str = "Somebody is working on this right now. Nothing was changed. Try again in a moment.";
const NO_ROOM: &str = "Many people are using Harbor right now. Wait a moment, see whether it was done, and then try again.";
const BROKEN: &str = "Something went wrong in Harbor. See whether it was done before you try again.";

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
    Error::Told(Box::new(Problem { kind: kind.into(), status: status.as_u16(), detail: detail.into(), field: field.map(Into::into) }))
}

impl Error {
    /// A refusal the screens act on by its name.
    pub fn because(status: u16, kind: &str, detail: impl Into<String>) -> Self {
        Error::Told(Box::new(Problem { kind: kind.into(), status, detail: detail.into(), field: None }))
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
}

/// Marks the answer to a request that another connection may do.
#[derive(Clone, Copy)]
pub(crate) struct OldPlan;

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
            Some("55P03") => return Error::conflict(BUSY),
            _ => {}
        }
        // Limits a team can run into on a server that holds many.
        match e.as_database_error().and_then(|d| d.code()).as_deref() {
            Some("53300") => return Error::because(503, "busy", "Harbor is doing a lot at once. Try again in a moment."),
            Some("57014") => {
                return Error::because(503, "too_long", "That took too long, so Harbor stopped it. Nothing was changed. Try again, or ask for less at once.");
            }
            _ => {}
        }
        // This question never got to the database. One before it may have, so nobody is told that nothing was done.
        if matches!(e, sqlx::Error::PoolTimedOut) {
            tracing::warn!("no connection to the database came free in time");
            return Error::because(503, "busy", NO_ROOM);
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
        Error::Broken(e)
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
                Problem { kind: "broken".into(), status: 500, detail: BROKEN.into(), field: None }
            }
        };
        let status = StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut answer = (status, [(header::CONTENT_TYPE, "application/problem+json")], Json(problem)).into_response();
        if old {
            answer.extensions_mut().insert(OldPlan);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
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
}
