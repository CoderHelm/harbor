//! As much of AWS as Harbor's functions touch: the service that hands them their events, a bucket
//! that tells queues of new files, a secret, and the gateway in front. The functions are the real
//! program, started the way Lambda starts it. Nothing here knows what a file is about.
//!
//! Each function may do with files only what the template of a release allows it.
//!
//! What it cannot show: the network, other permissions, and how long a queue really waits.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use serde_json::{Value, json};
use tokio::process::Child;
use tokio::sync::{Mutex as Turn, Notify, Semaphore, mpsc, oneshot, watch};

use crate::allowed::Allowed;
use crate::world::{Clock, NOTICE_KEY, listens, program, setting};

const BUCKET: &str = "files";
/// Where the storage itself refuses to change or delete anything.
const KEPT: &str = "kept";
const EDGE: &str = "edge";
/// Where a person's word stands that a payment must not be asked for any more.
const MARKS: &str = "/payments/stopped/";
/// How long a message stays hidden after a function failed on it. In a real install it is minutes.
const AGAIN: Duration = Duration::from_secs(2);

/// What a queue does with the next message it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Post {
    /// Two functions get it at the same time.
    Twice,
    /// It is handed over once more after the work was done.
    Repeated,
    /// It waits, and later ones go first.
    Late(Duration),
    /// The bucket never told the queue.
    Lost,
    /// Nobody gets it before `Cloud::arrives`, as when it lies in the holding queue. No story waits for it.
    Kept,
}

/// A file, and since when the bucket has it.
struct Stored {
    bytes: Bytes,
    at: DateTime<Utc>,
}

struct Event {
    id: String,
    payload: Vec<u8>,
    limit: Duration,
    said: oneshot::Sender<Result<Bytes, String>>,
}

/// What one running function sees.
struct Seat {
    events: Turn<mpsc::Receiver<Event>>,
    waits: Mutex<HashMap<String, oneshot::Sender<Result<Bytes, String>>>>,
    clock: Clock,
}

struct Running {
    child: Child,
    events: mpsc::Sender<Event>,
    /// Rings when it is to be stopped at what it just wants to save.
    falls: Arc<Notify>,
}

struct Function {
    limit: Duration,
    seats: Semaphore,
    idle: Mutex<Vec<Running>>,
    /// The next ones are stopped after this long, wherever they are.
    stops: Mutex<VecDeque<Duration>>,
    /// A story gives it less time than it has on AWS.
    shorter: Mutex<Option<Duration>>,
    env: Vec<(&'static str, String)>,
}

/// Stands in for the function outside that sends messages. It gives no word back about any of them.
#[derive(Default)]
struct Courier {
    /// It is told of each file, however often one is stored, and comes to them later.
    late: bool,
    told_of: Vec<String>,
    /// The messages it sent, one entry for each time.
    sent: Vec<String>,
}

pub struct Cloud {
    /// Where people reach Harbor.
    pub door: String,
    inside: String,
    clock: Clock,
    files: Mutex<BTreeMap<String, Stored>>,
    /// The bucket answers nothing about files whose names begin like this.
    broken: Mutex<&'static str>,
    /// The bucket stores files whose names begin like this, and answers that something went wrong.
    unclear: Mutex<&'static str>,
    courier: Mutex<Courier>,
    allowed: Allowed,
    /// What a function wanted to do with a file and may not do on AWS.
    refused: Mutex<Vec<String>>,
    secret: Mutex<String>,
    /// How often Harbor was installed anew around a copy of the database.
    installs: AtomicUsize,
    /// The key for notices that is in the secret now.
    notice_key: Mutex<String>,
    /// The functions that are still of the release from before.
    of_before: Mutex<&'static [&'static str]>,
    /// The only way out to Stripe, which leads to the stand-in.
    proxy: Mutex<Option<String>>,
    functions: HashMap<&'static str, Function>,
    post: Mutex<HashMap<&'static str, VecDeque<Post>>>,
    /// How to stop each function that runs, by the name it signs its requests with.
    fallible: Mutex<HashMap<String, Arc<Notify>>>,
    /// Where files are that the next functions do not save, because they stop right there, and how many more of them.
    falls: Mutex<(&'static str, usize)>,
    fell: AtomicUsize,
    /// What each job was that the bucket was given.
    asked: Mutex<Vec<String>>,
    /// How often the messages that were kept until then were handed over.
    arrives: watch::Sender<u32>,
    /// Messages a function failed on are not handed over again for now.
    kept_away: watch::Sender<bool>,
    /// How many wait because of that.
    away: AtomicUsize,
    /// Messages every try failed on, with the last reason. A real install raises an alarm.
    holding: Mutex<Vec<String>>,
    under_way: AtomicUsize,
    made: AtomicU64,
    /// The most seconds a function's clock was away from the story's.
    off_by: AtomicI64,
    on: watch::Sender<bool>,
    /// A bucket that stores a file that may only be new over one that is there. Only breaks.py asks for it.
    overwrites: bool,
}

fn hold<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The queue a new file is announced to, how often it tries, and who works on it.
fn queue(key: &str) -> Option<(&'static str, usize, &'static str)> {
    if key.starts_with("jobs/") {
        Some(("jobs", 3, "worker"))
    } else if key.starts_with("payments/asks/") {
        Some(("payments", 5, "payments"))
    } else {
        None
    }
}

fn not_there() -> Response {
    let said = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>NoSuchKey</Code><Message>The specified key does not exist.</Message></Error>";
    (StatusCode::NOT_FOUND, [("content-type", "application/xml")], said).into_response()
}

fn not_allowed(method: &Method) -> Response {
    let said = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>AccessDenied</Code><Message>Access Denied</Message></Error>";
    if method == Method::HEAD {
        StatusCode::FORBIDDEN.into_response()
    } else {
        (StatusCode::FORBIDDEN, [("content-type", "application/xml")], said).into_response()
    }
}

/// The name a function signs its requests with, which begins with its role.
fn signed_by(headers: &HeaderMap) -> &str {
    let signed = headers.get("authorization").and_then(|a| a.to_str().ok()).unwrap_or_default();
    signed.split_once("Credential=").and_then(|(_, rest)| rest.split('/').next()).unwrap_or_default()
}

fn there_already() -> Response {
    let said = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>PreconditionFailed</Code><Message>At least one of the pre-conditions you specified did not hold</Message><Condition>If-None-Match</Condition></Error>";
    (StatusCode::PRECONDITION_FAILED, [("content-type", "application/xml")], said).into_response()
}

/// Whether a file was stored. The bucket's lock is held throughout, so of several at once one is the first.
fn stored(files: &mut BTreeMap<String, Stored>, key: &str, file: Bytes, at: DateTime<Utc>, only_new: bool) -> bool {
    if only_new && files.contains_key(key) {
        return false;
    }
    files.insert(key.into(), Stored { bytes: file, at });
    true
}

/// A body as it was before it was cut into signed pieces, if it was.
fn whole(headers: &HeaderMap, body: Bytes) -> Bytes {
    let cut = headers.get("content-encoding").is_some_and(|v| v.as_bytes().windows(11).any(|w| w == b"aws-chunked"));
    if !cut {
        return body;
    }
    let (mut left, mut out) = (&body[..], Vec::new());
    while let Some(end) = left.windows(2).position(|w| w == b"\r\n") {
        let size = std::str::from_utf8(&left[..end]).ok().and_then(|s| usize::from_str_radix(s.split(';').next().unwrap_or_default(), 16).ok()).unwrap_or(0);
        let from = end + 2;
        if size == 0 || left.len() < from + size + 2 {
            break;
        }
        out.extend_from_slice(&left[from..from + size]);
        left = &left[from + size + 2..];
    }
    out.into()
}

async fn next(State(seat): State<Arc<Seat>>) -> Response {
    let Some(event) = seat.events.lock().await.recv().await else { return StatusCode::GONE.into_response() };
    let Ok(now) = seat.clock.now() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    let deadline = now + TimeDelta::from_std(event.limit).unwrap_or_default();
    hold(&seat.waits).insert(event.id.clone(), event.said);
    let headers = [
        ("lambda-runtime-aws-request-id", event.id),
        ("lambda-runtime-deadline-ms", deadline.timestamp_millis().to_string()),
        ("lambda-runtime-invoked-function-arn", "arn:aws:lambda:us-east-1:000000000000:function:proof".to_string()),
        ("lambda-runtime-trace-id", "Root=1-00000000-000000000000000000000000".to_string()),
        ("content-type", "application/json".to_string()),
    ];
    (headers, event.payload).into_response()
}

async fn ended(State(seat): State<Arc<Seat>>, Path((id, how)): Path<(String, String)>, body: Bytes) -> StatusCode {
    if let Some(waits) = hold(&seat.waits).remove(&id) {
        let _ = waits.send(if how == "response" { Ok(body) } else { Err(String::from_utf8_lossy(&body).into_owned()) });
    }
    StatusCode::ACCEPTED
}

async fn never_began(body: Bytes) -> StatusCode {
    eprintln!("a function did not begin: {}", String::from_utf8_lossy(&body));
    StatusCode::ACCEPTED
}

/// Every answer says the story's time, because a function takes the time from the service when the two differ.
async fn services(State(cloud): State<Arc<Cloud>>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let Ok(now) = cloud.clock.now() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    if cloud.falls_here(&method, uri.path(), &headers) {
        return std::future::pending().await;
    }
    let mut said = service(&cloud, method, uri, headers, body);
    if let Ok(date) = now.format("%a, %d %b %Y %H:%M:%S GMT").to_string().parse() {
        said.headers_mut().insert("date", date);
    }
    said
}

fn service(cloud: &Arc<Cloud>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    cloud.look_at_the_clock(&headers);
    if headers.get("x-amz-target").is_some_and(|t| t == "secretsmanager.GetSecretValue") {
        let said = json!({ "ARN": "arn:aws:secretsmanager:us-east-1:000000000000:secret:payments", "Name": "payments", "SecretString": *hold(&cloud.secret) });
        return ([("content-type", "application/x-amz-json-1.1")], said.to_string()).into_response();
    }
    let path = uri.path().trim_start_matches('/');
    let role = asks(&uri, &headers);
    if !cloud.may(&role, &method, path, &headers) {
        return not_allowed(&method);
    }
    let (bucket, key) = path.split_once('/').unwrap_or((path, ""));
    let key = match bucket {
        BUCKET => key.to_string(),
        KEPT if !key.is_empty() && method != Method::DELETE => format!("{KEPT}:{key}"),
        _ => return StatusCode::NOT_IMPLEMENTED.into_response(),
    };
    let asked = uri.query().unwrap_or_default();
    let prefix = asked.split('&').find_map(|p| p.strip_prefix("prefix=")).unwrap_or_default().replace("%2F", "/").replace("%2f", "/");
    let broken = *hold(&cloud.broken);
    if !broken.is_empty() && (key.starts_with(broken) || prefix.starts_with(broken)) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if method == Method::PUT {
        let only_new = bucket == KEPT || headers.get("if-none-match").is_some_and(|v| v == "*") && !cloud.overwrites;
        if !cloud.put(key, whole(&headers, body), only_new) {
            return there_already();
        }
        let unclear = *hold(&cloud.unclear);
        if !unclear.is_empty() && path.split_once('/').is_some_and(|(_, key)| key.starts_with(unclear)) {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        return ([("etag", "\"0\"")], "").into_response();
    }
    if method == Method::DELETE {
        hold(&cloud.files).remove(&key);
        return StatusCode::NO_CONTENT.into_response();
    }
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::NOT_IMPLEMENTED.into_response();
    }
    if !key.is_empty() {
        let file = hold(&cloud.files).get(&key).map(|f| (f.bytes.clone(), f.at));
        // Nothing is said beside a no to somebody who only asks whether a file is there.
        let Some((bytes, at)) = file else {
            // Whoever may not list the bucket is not told that a file is not there.
            if !cloud.allowed.may(&role, "s3:ListBucket", bucket) {
                return not_allowed(&method);
            }
            return if method == Method::HEAD { StatusCode::NOT_FOUND.into_response() } else { not_there() };
        };
        let since = [("etag", "\"0\"".to_string()), ("last-modified", at.format("%a, %d %b %Y %H:%M:%S GMT").to_string())];
        return if method == Method::HEAD { since.into_response() } else { (since, bytes).into_response() };
    }
    let found: String = hold(&cloud.files)
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(k, f)| format!("<Contents><Key>{k}</Key><Size>{}</Size></Contents>", f.bytes.len()))
        .collect();
    let said = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ListBucketResult><Name>{BUCKET}</Name><Prefix>{prefix}</Prefix><IsTruncated>false</IsTruncated>{found}</ListBucketResult>"
    );
    ([("content-type", "application/xml")], said).into_response()
}

fn role_of(name: &str) -> &str {
    name.rsplit_once('-').map_or(name, |(role, _)| role)
}

/// The role whose rights count. An address to send a file to carries the signature of whoever made it, and a browser uses it.
fn asks(uri: &Uri, headers: &HeaderMap) -> String {
    let made_by = uri.query().and_then(|q| q.split('&').find_map(|p| p.strip_prefix("X-Amz-Credential="))).and_then(|c| c.split("%2F").next());
    role_of(made_by.unwrap_or_else(|| signed_by(headers))).to_string()
}

/// Turns a request into the event the gateway makes of it, and the function's answer back.
async fn gateway(State(cloud): State<Arc<Cloud>>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let Ok(now) = cloud.clock.now() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    let mut sent: HashMap<String, String> = headers.iter().filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_string()))).collect();
    sent.insert("x-harbor-edge".into(), EDGE.into());
    sent.insert("x-harbor-address".into(), "192.0.2.1".into());
    let event = json!({
        "version": "2.0", "routeKey": "$default", "rawPath": uri.path(), "rawQueryString": uri.query().unwrap_or_default(), "headers": sent,
        "requestContext": {
            "accountId": "000000000000", "apiId": "proof", "domainName": "harbor.invalid", "domainPrefix": "harbor", "requestId": cloud.number(),
            "routeKey": "$default", "stage": "$default", "time": now.format("%d/%b/%Y:%H:%M:%S +0000").to_string(), "timeEpoch": now.timestamp_millis(),
            "http": { "method": method.as_str(), "path": uri.path(), "protocol": "HTTP/1.1", "sourceIp": "192.0.2.1", "userAgent": "proof" },
        },
        "body": BASE64_STANDARD.encode(&body), "isBase64Encoded": true,
    });
    let said = match cloud.invoke("api", &event).await.and_then(|b| Ok(serde_json::from_slice::<Value>(&b)?)) {
        Ok(said) => said,
        Err(e) => {
            eprintln!("the gateway had no answer to {method} {}: {e:#}", uri.path());
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    let text = said["body"].as_str().unwrap_or_default();
    let body = if said["isBase64Encoded"] == true { BASE64_STANDARD.decode(text).unwrap_or_default() } else { text.as_bytes().to_vec() };
    let status = said["statusCode"].as_u64().and_then(|s| StatusCode::from_u16(u16::try_from(s).ok()?).ok()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut out = Response::builder().status(status);
    for (name, value) in said["headers"].as_object().into_iter().flatten() {
        if !name.eq_ignore_ascii_case("content-length") {
            out = out.header(name, value.as_str().unwrap_or_default());
        }
    }
    for cookie in said["cookies"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        out = out.header("set-cookie", cookie);
    }
    out.body(body.into()).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

async fn wait(on: &mut watch::Receiver<bool>, state: bool) {
    // The sender lives as long as the cloud.
    let _ = on.wait_for(|on| *on == state).await;
}

async fn listen(app: Router) -> Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?.to_string();
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(address)
}

impl Cloud {
    /// `port` is the database's, and `keys` what a person puts in the secret by hand.
    pub(crate) async fn open(port: &str, keys: &Value) -> Result<Arc<Self>> {
        let database = |user: &str| {
            Ok::<_, anyhow::Error>(vec![
                ("HARBOR_DB_HOST", "localhost".to_string()),
                ("PGPORT", port.to_string()),
                ("HARBOR_DB_USER", user.to_string()),
                ("HARBOR_DB_CA", setting("PROOF_CA")?),
                ("HARBOR_EDGE_KEY", EDGE.to_string()),
                ("HARBOR_URL", "https://harbor.invalid".to_string()),
                // Staff come in through their company's directory there. That has no stand-in, so links are on.
                ("HARBOR_SIGN_IN", json!({ "links": true }).to_string()),
            ])
        };
        let function = |seconds, seats, env| Function {
            limit: Duration::from_secs(seconds),
            seats: Semaphore::new(seats),
            idle: Mutex::default(),
            stops: Mutex::default(),
            shorter: Mutex::default(),
            env,
        };
        let functions = HashMap::from([
            ("migrate", function(890, 1, database("harbor_owner")?)),
            ("api", function(29, 4, database("harbor_app")?)),
            ("worker", function(900, 5, database("harbor_app")?)),
            // It has no way to the database, and nothing here tells it of one.
            ("payments", function(240, 10, vec![("HARBOR_PAYMENT_SECRET", "payments".to_string())])),
        ]);
        let inside = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let outside = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let cloud = Arc::new(Self {
            door: format!("http://{}", outside.local_addr()?),
            inside: format!("http://{}", inside.local_addr()?),
            clock: Clock::open()?,
            files: Mutex::default(),
            secret: Mutex::new(keys.to_string()),
            installs: AtomicUsize::new(0),
            notice_key: Mutex::new(NOTICE_KEY.into()),
            of_before: Mutex::default(),
            proxy: Mutex::default(),
            functions,
            post: Mutex::default(),
            fallible: Mutex::default(),
            falls: Mutex::default(),
            fell: AtomicUsize::new(0),
            asked: Mutex::default(),
            broken: Mutex::default(),
            unclear: Mutex::default(),
            courier: Mutex::default(),
            allowed: Allowed::read()?,
            refused: Mutex::default(),
            arrives: watch::Sender::new(0),
            kept_away: watch::Sender::new(false),
            away: AtomicUsize::new(0),
            holding: Mutex::default(),
            under_way: AtomicUsize::new(0),
            made: AtomicU64::new(0),
            off_by: AtomicI64::new(0),
            on: watch::Sender::new(true),
            overwrites: std::env::var("PROOF_BUCKET").is_ok_and(|b| b == "overwrites"),
        });
        for (listener, app) in [(inside, Router::new().fallback(services)), (outside, Router::new().fallback(gateway))] {
            let app = app.with_state(cloud.clone());
            tokio::spawn(async move { axum::serve(listener, app).await });
        }
        Ok(cloud)
    }

    /// Functions that start from now on reach Stripe through this.
    pub(crate) fn goes_out_by(&self, proxy: &str) {
        *hold(&self.proxy) = Some(proxy.into());
    }

    /// Only these functions are of the release from before, from the next event on. What works on one now ends it.
    pub(crate) fn of_before(&self, roles: &'static [&'static str]) {
        *hold(&self.of_before) = roles;
        for f in self.functions.values() {
            hold(&f.idle).clear();
        }
    }

    fn number(&self) -> String {
        format!("00000000-0000-4000-8000-{:012}", self.made.fetch_add(1, Ordering::Relaxed))
    }

    /// Whether this role may do it on AWS. `path` begins with the bucket.
    fn may(&self, role: &str, method: &Method, path: &str, headers: &HeaderMap) -> bool {
        let path = path.trim_end_matches('/');
        let mut actions = match *method {
            Method::PUT => vec!["s3:PutObject"],
            Method::DELETE => vec!["s3:DeleteObject"],
            _ if path.contains('/') => vec!["s3:GetObject"],
            _ => vec!["s3:ListBucket"],
        };
        if headers.contains_key("x-amz-object-lock-mode") {
            actions.push("s3:PutObjectRetention");
        }
        let refused: Vec<String> = actions.iter().filter(|a| !self.allowed.may(role, a, path)).map(|a| format!("{role} may not {a} on {path}")).collect();
        for no in &refused {
            eprintln!("AWS would refuse this: {no}");
        }
        let may = refused.is_empty();
        hold(&self.refused).extend(refused);
        may
    }

    /// What the functions wanted to do with files and may not do on AWS. Harbor can go on after it, and it is a fault all the same.
    pub fn refused(&self) -> Vec<String> {
        hold(&self.refused).clone()
    }

    /// Every request to a service carries the time its function believes it is.
    fn look_at_the_clock(&self, headers: &HeaderMap) {
        let said = headers.get("x-amz-date").and_then(|d| d.to_str().ok()).and_then(|d| NaiveDateTime::parse_from_str(d, "%Y%m%dT%H%M%SZ").ok());
        if let (Some(said), Ok(now)) = (said, self.clock.now()) {
            self.off_by.fetch_max((said.and_utc() - now).num_seconds().abs(), Ordering::Relaxed);
        }
    }

    /// Stores a file and tells its queue. One that may only be new is left alone when there is one already.
    fn put(self: &Arc<Self>, key: String, file: Bytes, only_new: bool) -> bool {
        let Ok(at) = self.clock.now() else { return false };
        let what = String::from_utf8_lossy(&file).into_owned();
        if !stored(&mut hold(&self.files), &key, file, at, only_new) {
            return false;
        }
        if key.starts_with("outgoing/") {
            let mut courier = hold(&self.courier);
            courier.told_of.push(key);
            if !courier.late {
                self.delivers(&mut courier, at);
            }
            return true;
        }
        if let Some((name, tries, role)) = queue(&key) {
            if name == "jobs" {
                hold(&self.asked).push(what);
            }
            let how = hold(&self.post).get_mut(name).and_then(VecDeque::pop_front);
            if how == Some(Post::Lost) {
                eprintln!("nobody was told of {key}");
                return true;
            }
            if how == Some(Post::Kept) {
                let (cloud, mut arrives) = (self.clone(), self.arrives.subscribe());
                let before = *arrives.borrow();
                tokio::spawn(async move {
                    let _ = arrives.wait_for(|n| *n > before).await;
                    cloud.under_way.fetch_add(1, Ordering::SeqCst);
                    cloud.work(&key, tries, role).await;
                    cloud.under_way.fetch_sub(1, Ordering::SeqCst);
                });
                return true;
            }
            let both = how == Some(Post::Twice);
            self.under_way.fetch_add(if both { 2 } else { 1 }, Ordering::SeqCst);
            let cloud = self.clone();
            tokio::spawn(async move {
                if let Some(Post::Late(by)) = how {
                    tokio::time::sleep(by).await;
                }
                if both {
                    let one = || async {
                        cloud.work(&key, tries, role).await;
                        cloud.under_way.fetch_sub(1, Ordering::SeqCst);
                    };
                    tokio::join!(one(), one());
                    return;
                }
                cloud.work(&key, tries, role).await;
                if how == Some(Post::Repeated) {
                    cloud.work(&key, tries, role).await;
                }
                cloud.under_way.fetch_sub(1, Ordering::SeqCst);
            });
        }
        true
    }

    /// Hands a message to a function until one of them is done with it.
    async fn work(&self, key: &str, tries: usize, role: &'static str) {
        let told = json!({ "Records": [{ "eventName": "ObjectCreated:Put", "s3": { "bucket": { "name": BUCKET }, "object": { "key": key } } }] });
        let event = json!({ "Records": [{ "messageId": self.number(), "eventSource": "aws:sqs", "body": told.to_string() }] });
        let mut why = String::new();
        for _ in 0..tries {
            match self.invoke(role, &event).await {
                Ok(_) => return,
                Err(e) => why = format!("{key}: {e:#}"),
            }
            let job = hold(&self.files).get(key).filter(|_| key.starts_with("jobs/")).map(|f| String::from_utf8_lossy(&f.bytes).into_owned());
            eprintln!("a function failed on {why} {}", job.unwrap_or_default());
            if *self.kept_away.borrow() {
                self.under_way.fetch_sub(1, Ordering::SeqCst);
                self.away.fetch_add(1, Ordering::SeqCst);
                wait(&mut self.kept_away.subscribe(), false).await;
                self.away.fetch_sub(1, Ordering::SeqCst);
                self.under_way.fetch_add(1, Ordering::SeqCst);
            } else {
                tokio::time::sleep(AGAIN).await;
            }
        }
        hold(&self.holding).push(why);
    }

    async fn begin(&self, role: &'static str) -> Result<Running> {
        let (events, receiver) = mpsc::channel(1);
        let seat = Arc::new(Seat { events: Turn::new(receiver), waits: Mutex::default(), clock: Clock::open()? });
        let app = Router::new()
            .route("/2018-06-01/runtime/invocation/next", get(next))
            .route("/2018-06-01/runtime/invocation/{id}/{how}", post(ended))
            .route("/2018-06-01/runtime/init/error", post(never_began))
            .with_state(seat);
        let (name, falls) = (format!("{role}-{}", self.made.fetch_add(1, Ordering::Relaxed)), Arc::new(Notify::new()));
        hold(&self.fallible).insert(name.clone(), falls.clone());
        let which = if hold(&self.of_before).contains(&role) { "PROOF_BEFORE" } else { "PROOF_HARBOR" };
        let mut c = program(&PathBuf::from(setting(which)?), &self.clock.path)?;
        c.env("AWS_LAMBDA_RUNTIME_API", listen(app).await?)
            .env("AWS_LAMBDA_FUNCTION_NAME", role)
            .env("AWS_LAMBDA_FUNCTION_MEMORY_SIZE", "1024")
            .env("AWS_LAMBDA_FUNCTION_VERSION", "$LATEST")
            .env("AWS_LAMBDA_LOG_GROUP_NAME", "proof")
            .env("AWS_LAMBDA_LOG_STREAM_NAME", "proof")
            .env("AWS_ENDPOINT_URL", &self.inside)
            .env("AWS_REGION", "us-east-1")
            .env("AWS_ACCESS_KEY_ID", name)
            .env("AWS_SECRET_ACCESS_KEY", "pretend")
            .env("AWS_EC2_METADATA_DISABLED", "true")
            .env("HARBOR_ROLE", role)
            .env("HARBOR_BUCKET", BUCKET)
            .env("HARBOR_KEPT", KEPT)
            .stdout(Stdio::null());
        // As the template sets them.
        let installs = self.installs.load(Ordering::SeqCst);
        c.env("HARBOR_INSTALL_ID", format!("install-{installs}"));
        c.env("HARBOR_FROM_SNAPSHOT", if installs == 0 { String::new() } else { format!("snapshot-{installs}") });
        for (name, value) in &self.functions[role].env {
            c.env(name, value);
        }
        if let Some(proxy) = &*hold(&self.proxy) {
            c.env("HTTPS_PROXY", proxy).env("NO_PROXY", "127.0.0.1,localhost").env("SSL_CERT_FILE", setting("PROOF_CA")?);
        }
        listens(&mut c)?;
        Ok(Running { child: c.spawn().with_context(|| format!("the function {role} did not start"))?, events, falls })
    }

    /// Runs a function with an event, as Lambda does. One that takes too long is stopped where it is.
    pub async fn invoke(&self, role: &'static str, event: &Value) -> Result<Bytes> {
        let f = &self.functions[role];
        let _seat = f.seats.acquire().await?;
        let limit = hold(&f.shorter).unwrap_or(f.limit);
        let mut on = self.on.subscribe();
        wait(&mut on, true).await;
        let idle = hold(&f.idle).pop();
        let mut running = match idle {
            Some(r) => r,
            None => self.begin(role).await?,
        };
        let (said, waits) = oneshot::channel();
        let sent = running.events.send(Event { id: self.number(), payload: serde_json::to_vec(event)?, limit, said }).await;
        ensure!(sent.is_ok(), "the function {role} was gone");
        let stop = hold(&f.stops).pop_front();
        let ended = tokio::select! {
            said = waits => Some(said),
            () = wait(&mut on, false) => None,
            () = running.falls.notified() => None,
            _ = running.child.wait() => None,
            () = tokio::time::sleep(stop.unwrap_or(limit)) => None,
        };
        match ended {
            Some(Ok(said)) => {
                hold(&f.idle).push(running);
                said.map_err(|e| anyhow::anyhow!("{role} said: {e}"))
            }
            _ => {
                let _ = running.child.kill().await;
                bail!("the function {role} was stopped before it ended")
            }
        }
    }

    /// Stops a function after some time, at the next event it gets.
    pub fn stop(&self, role: &'static str, after: Duration) {
        if let Some(f) = self.functions.get(role) {
            hold(&f.stops).push_back(after);
        }
    }

    /// Stops whatever works as this function right now. Each message it was at comes again.
    pub fn stops_now(&self, role: &str) {
        for (_, falls) in hold(&self.fallible).iter().filter(|(name, _)| name.rsplit_once('-').is_some_and(|(r, _)| r == role)) {
            // Nobody listens for it at one that waits for its next event.
            falls.notify_waiters();
        }
    }

    /// From now on this function has only so long, and with nothing as long as on AWS.
    pub fn has_only(&self, role: &str, time: Option<Duration>) {
        if let Some(f) = self.functions.get(role) {
            *hold(&f.shorter) = time;
        }
    }

    /// How many jobs the bucket was given that are about this.
    pub fn jobs_about(&self, what: &str) -> usize {
        hold(&self.asked).iter().filter(|job| job.contains(what)).count()
    }

    /// Stops the function when it wants to save what the provider answered, for so many of the next answers.
    /// With `keep_away` nobody gets its message until `hand_on`, as when a person takes it out of the holding
    /// queue later.
    pub fn stop_before_saving(&self, answers: usize, keep_away: bool) {
        *hold(&self.falls) = ("/payments/answers/", answers);
        self.kept_away.send_replace(keep_away);
    }

    /// Stops the function once it has saved a charge and is about to ask for it.
    pub fn stop_before_asking(&self) {
        *hold(&self.falls) = ("/payments/asks/", 1);
    }

    /// Stops the function that asks the provider, once it has written that it asks and before it looks whether it still
    /// may. Nobody gets its message until `hand_on`.
    pub fn stop_between_its_marks(&self) {
        *hold(&self.falls) = (MARKS, 1);
        self.kept_away.send_replace(true);
    }

    /// Whether a function failed on a message that nobody gets before `hand_on`.
    pub fn keeps_one_away(&self) -> bool {
        self.away.load(Ordering::SeqCst) > 0
    }

    pub fn hand_on(&self) {
        self.kept_away.send_replace(false);
    }

    /// The messages that were kept so far come now.
    pub fn arrives(&self) {
        self.arrives.send_modify(|n| *n += 1);
    }

    /// The bucket answers nothing any more about files whose names begin like this, and with an empty name it is whole again.
    pub fn breaks(&self, names: &'static str) {
        *hold(&self.broken) = names;
    }

    /// The bucket stores files whose names begin like this and says that it failed. With an empty name it says how it is again.
    pub(crate) fn is_unclear_about(&self, names: &'static str) {
        *hold(&self.unclear) = names;
    }

    /// It sends a parcel only when it is the first to store the parcel's mark, and takes the parcel away afterwards.
    fn delivers(&self, courier: &mut Courier, at: DateTime<Utc>) {
        for key in std::mem::take(&mut courier.told_of) {
            let file = hold(&self.files).get(&key).map(|f| f.bytes.clone());
            let Some(parcel) = file.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) else { continue };
            let (Some(id), Some(number)) = (parcel["id"].as_str(), parcel["number"].as_i64()) else { continue };
            // The release from before does not say when a try began.
            let began = parcel["began"].as_i64().map(|at| format!("-{at}")).unwrap_or_default();
            let mut files = hold(&self.files);
            if stored(&mut files, &format!("sent/{id}-{number}{began}.mark"), Bytes::new(), at, true) {
                courier.sent.push(id.into());
            }
            files.remove(&key);
        }
    }

    /// The function that sends messages comes late from now on, or comes now to all that it was told of.
    pub(crate) fn sends_late(&self, late: bool) -> Result<()> {
        let mut courier = hold(&self.courier);
        courier.late = late;
        if !late {
            self.delivers(&mut courier, self.clock.now()?);
        }
        Ok(())
    }

    /// How often this message was sent.
    pub(crate) fn times_sent(&self, message: &str) -> usize {
        hold(&self.courier).sent.iter().filter(|id| *id == message).count()
    }

    /// The names of the files that begin like this.
    pub fn files(&self, names: &str) -> Vec<String> {
        hold(&self.files).keys().filter(|k| k.starts_with(names)).cloned().collect()
    }

    /// Harbor is installed anew, and nothing is in its bucket yet.
    pub(crate) fn has_a_new_bucket(&self) {
        hold(&self.files).clear();
        self.installs.fetch_add(1, Ordering::SeqCst);
    }

    /// Somebody puts this in the secret as the key for the provider's notices. Functions that start from now on read it.
    pub fn notices_need(&self, key: &str) {
        let mut secret = hold(&self.secret);
        *secret = secret.replace(&std::mem::replace(&mut *hold(&self.notice_key), key.into()), key);
    }

    /// Files whose names begin like this get a later time. Gives how many they are.
    pub(crate) fn date_later(&self, names: &str, by: TimeDelta) -> usize {
        let mut files = hold(&self.files);
        files.iter_mut().filter(|(k, _)| k.starts_with(names)).map(|(_, f)| f.at += by).count()
    }

    /// How often a function was stopped right before it saved a file.
    pub fn stopped_before_saving(&self) -> usize {
        self.fell.load(Ordering::SeqCst)
    }

    /// Answers that were saved and not read yet.
    pub fn answers_saved(&self) -> usize {
        self.files("payments/answers/").len()
    }

    fn falls_here(&self, method: &Method, path: &str, headers: &HeaderMap) -> bool {
        // A function falls at what it wants to save. Only between its two marks it falls at what it wants to read.
        let place = hold(&self.falls).0;
        if method != if place == MARKS { Method::GET } else { Method::PUT } {
            return false;
        }
        let Some(falls) = hold(&self.fallible).get(signed_by(headers)).cloned() else { return false };
        {
            let mut left = hold(&self.falls);
            if left.1 == 0 || !path.contains(left.0) {
                return false;
            }
            left.1 -= 1;
        }
        self.fell.fetch_add(1, Ordering::SeqCst);
        falls.notify_one();
        true
    }

    /// What the queue `jobs` or `payments` does with its next messages.
    pub fn post(&self, queue: &'static str, how: &[Post]) {
        hold(&self.post).entry(queue).or_default().extend(how);
    }

    /// Stops every function at once. Messages stay in their queues.
    pub(crate) async fn off(&self) {
        self.on.send_replace(false);
        for f in self.functions.values() {
            let idle = std::mem::take(&mut *hold(&f.idle));
            for mut r in idle {
                let _ = r.child.kill().await;
            }
        }
    }

    pub(crate) fn on(&self) {
        self.on.send_replace(true);
    }

    /// Waits until no queue has anything left to hand over.
    pub(crate) async fn quiet(&self) -> Result<()> {
        for _ in 0..1800 {
            if self.under_way.load(Ordering::SeqCst) == 0 {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("the queues were not empty after three minutes")
    }

    /// Messages nobody could work on, and how far a function's clock was away.
    pub fn trouble(&self) -> (Vec<String>, i64) {
        (hold(&self.holding).clone(), self.off_by.load(Ordering::Relaxed))
    }
}

/// The cloud of one story. Its functions end with it.
pub(crate) struct Rented(pub(crate) Arc<Cloud>);

impl Drop for Rented {
    fn drop(&mut self) {
        self.0.on.send_replace(false);
        for f in self.0.functions.values() {
            hold(&f.idle).clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_that_was_cut_up_is_put_together() {
        let mut headers = HeaderMap::new();
        assert_eq!(whole(&headers, Bytes::from_static(b"abc")), "abc");
        headers.insert("content-encoding", "aws-chunked".parse().unwrap());
        let cut = Bytes::from_static(b"3;chunk-signature=x\r\nabc\r\n2\r\nde\r\n0\r\nx-amz-checksum-crc32:AA==\r\n\r\n");
        assert_eq!(whole(&headers, cut), "abcde");
    }

    #[test]
    fn a_browser_has_the_rights_of_whoever_made_the_address() {
        let mut headers = HeaderMap::new();
        let made: Uri = "/files/imports/1/0?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=api-3%2F20310303%2Fus-east-1%2Fs3%2Faws4_request&x-id=PutObject"
            .parse()
            .unwrap();
        assert_eq!(asks(&made, &headers), "api");
        headers.insert("authorization", "AWS4-HMAC-SHA256 Credential=worker-12/20310303/us-east-1/s3/aws4_request, SignedHeaders=host".parse().unwrap());
        assert_eq!(asks(&"/files/jobs/1.json".parse().unwrap(), &headers), "worker");
    }

    #[test]
    fn a_file_that_may_only_be_new_is_stored_once() {
        let (mut files, now) = (BTreeMap::new(), Utc::now());
        assert!(stored(&mut files, "a", Bytes::from_static(b"1"), now, true));
        assert!(!stored(&mut files, "a", Bytes::from_static(b"2"), now, true));
        assert_eq!(files["a"].bytes, "1");
        assert!(stored(&mut files, "a", Bytes::from_static(b"3"), now, false));
        assert_eq!(files["a"].bytes, "3");
        assert_eq!(there_already().status(), StatusCode::PRECONDITION_FAILED);
    }

    #[test]
    fn only_work_goes_to_a_queue() {
        assert_eq!(queue("jobs/1.json"), Some(("jobs", 3, "worker")));
        assert_eq!(queue("payments/asks/1.json"), Some(("payments", 5, "payments")));
        assert_eq!(queue("payments/answers/1.json"), None);
    }
}
