//! A bucket of S3 with its rules for a file that must be new.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{TimeDelta, Utc};
use harbor::files::Files;

#[derive(Default)]
pub struct Kept {
    pub files: HashMap<String, Bytes>,
    /// How long ago some of them were stored, in seconds.
    pub ago: HashMap<String, i64>,
    /// Whether two writes are said to be at work on every new file.
    pub conflict: bool,
    /// What goes wrong with files whose names begin like this.
    pub faults: Vec<(&'static str, Fault)>,
    /// Folders whose list never comes.
    pub hangs: Vec<&'static str>,
    /// Which folders were listed, page by page, and how many answers of providers were stored by then.
    pub listed: Vec<(String, usize)>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Fault {
    /// It may not be stored.
    Refused,
    /// It is stored, and the answer is an error.
    Hidden,
    /// Nothing is stored, and the answer is an error.
    Broken,
}

pub type Shared = Arc<Mutex<Kept>>;

fn refused(status: StatusCode, code: &str) -> (StatusCode, Bytes) {
    (status, format!("<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>x</Message></Error>").into())
}

async fn serve(State(kept): State<Shared>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let query = parts.uri.query().unwrap_or_default().to_string();
    if parts.method == Method::GET && query.contains("list-type=2") {
        let asked = |name: &str| query.split('&').find_map(|q| q.strip_prefix(name)).unwrap_or_default().replace("%2F", "/");
        let (prefix, after) = (asked("prefix="), asked("continuation-token="));
        let page = {
            let mut kept = kept.lock().unwrap();
            let answers = kept.files.keys().filter(|k| k.starts_with("payments/answers/")).count();
            kept.listed.push((prefix.clone(), answers));
            let mut found: Vec<&String> = kept.files.keys().filter(|k| k.starts_with(&prefix) && **k > after).collect();
            found.sort();
            let more = found.len() > 1000;
            found.truncate(1000);
            let next = found.last().filter(|_| more).map(|k| format!("<NextContinuationToken>{k}</NextContinuationToken>")).unwrap_or_default();
            let found: String = found.iter().map(|k| format!("<Contents><Key>{k}</Key></Contents>")).collect();
            (!kept.hangs.iter().any(|h| prefix.starts_with(h)))
                .then(|| format!("<?xml version=\"1.0\"?><ListBucketResult><IsTruncated>{more}</IsTruncated>{next}{found}</ListBucketResult>"))
        };
        let Some(page) = page else { return std::future::pending().await };
        return page.into_response();
    }
    if parts.method == Method::HEAD {
        let key = parts.uri.path().trim_start_matches("/files/");
        let kept = kept.lock().unwrap();
        if !kept.files.contains_key(key) {
            return StatusCode::NOT_FOUND.into_response();
        }
        let at = Utc::now() - TimeDelta::seconds(kept.ago.get(key).copied().unwrap_or_default());
        return [("last-modified", at.format("%a, %d %b %Y %H:%M:%S GMT").to_string())].into_response();
    }
    store(&kept, parts, body).await.into_response()
}

async fn store(kept: &Shared, parts: Parts, body: axum::body::Body) -> (StatusCode, Bytes) {
    let body = axum::body::to_bytes(body, 1_000_000).await.unwrap();
    let key = parts.uri.path().trim_start_matches("/files/").to_string();
    let mut kept = kept.lock().unwrap();
    match parts.method {
        Method::PUT => {
            let fault = kept.faults.iter().find(|(place, _)| key.starts_with(place)).map(|(_, fault)| *fault);
            match fault {
                Some(Fault::Refused) => return refused(StatusCode::FORBIDDEN, "AccessDenied"),
                Some(Fault::Broken) => return refused(StatusCode::INTERNAL_SERVER_ERROR, "InternalError"),
                _ => {}
            }
            let new = parts.headers.get("if-none-match").is_some_and(|v| v == "*");
            if new && kept.conflict {
                return refused(StatusCode::CONFLICT, "ConditionalRequestConflict");
            }
            if new && kept.files.contains_key(&key) {
                return refused(StatusCode::PRECONDITION_FAILED, "PreconditionFailed");
            }
            kept.files.insert(key, body);
            if fault.is_some() {
                return refused(StatusCode::INTERNAL_SERVER_ERROR, "InternalError");
            }
            (StatusCode::OK, Bytes::new())
        }
        Method::DELETE => {
            kept.files.remove(&key);
            (StatusCode::NO_CONTENT, Bytes::new())
        }
        _ => kept.files.get(&key).map_or_else(|| refused(StatusCode::NOT_FOUND, "NoSuchKey"), |b| (StatusCode::OK, b.clone())),
    }
}

pub async fn start() -> (Files, Shared) {
    let kept = Shared::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = aws_sdk_s3::Config::builder()
        .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
        .region(aws_sdk_s3::config::Region::new("us-east-1"))
        .endpoint_url(format!("http://{}", listener.local_addr().unwrap()))
        .force_path_style(true)
        .allow_no_auth()
        .build();
    let app = Router::new().fallback(serve).with_state(kept.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (Files::Bucket { client: aws_sdk_s3::Client::from_conf(config), bucket: "files".into(), kept: "files".into(), lists: true }, kept)
}
