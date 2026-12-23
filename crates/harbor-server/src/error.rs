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
        if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("HB001") {
            return Error::conflict("Harbor always needs one administrator for every club. Make someone else one first.");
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

/// Goes with an error that came after a payment provider was asked. Then the question is saved, and money may have moved.
#[derive(Debug)]
pub struct Asked;

impl std::fmt::Display for Asked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("after the payment provider was asked")
    }
}

/// Two changes that waited for each other. The database ends one of them, and nothing of it is written.
fn ended_for_another(e: &anyhow::Error) -> bool {
    e.downcast_ref::<sqlx::Error>().and_then(|e| e.as_database_error()).and_then(|d| d.code()).as_deref() == Some("40P01")
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let problem = match self {
            Error::Told(p) => *p,
            Error::Broken(e) if e.is::<Asked>() => {
                tracing::error!(error = %format!("{e:#}"), "a request failed after a payment provider was asked");
                let detail = "Something went wrong in Harbor after the payment provider was asked. Look at how it stands before you try again.";
                Problem { kind: "broken".into(), status: 500, detail: detail.into(), field: None }
            }
            Error::Broken(e) if ended_for_another(&e) => Problem {
                kind: "conflict".into(),
                status: 409,
                detail: "Someone else was changing the same thing. Nothing of yours was saved. Try again.".into(),
                field: None,
            },
            Error::Broken(e) => {
                tracing::error!(error = %format!("{e:#}"), "a request failed");
                Problem { kind: "broken".into(), status: 500, detail: "Something went wrong in Harbor. Nothing was changed. Try again.".into(), field: None }
            }
        };
        let status = StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, [(header::CONTENT_TYPE, "application/problem+json")], Json(problem)).into_response()
    }
}
