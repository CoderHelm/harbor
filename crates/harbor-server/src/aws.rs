//! Harbor on AWS Lambda. One program, and `HARBOR_ROLE` says which part of it this function is.
//!
//! The functions that reach the database sit in a network with no way out but the bucket.
//! Longer work and events therefore travel as files, which start the next function.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use aws_sdk_eventbridge::types::PutEventsRequestEntry;
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::IntoResponse;
use lambda_http::request::RequestContext;
use lambda_runtime::{LambdaEvent, service_fn};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgSslMode};
use tokio::sync::Mutex;

use crate::address::{Address, COUNTED_AS};
use crate::app::{App, Job, Work, router};
use crate::db;
use crate::directory::{Accounts, Directory, Keep, Kept};
use crate::error::Error;
use crate::files::Files;
use crate::hosted::front::{self, Demo};
use crate::hosted::{Limits, keeper};
use crate::messages::setup::{MessageWord, look_up};
use crate::outside::{End, Outcome, Parcel, Way};
use crate::reader::outside::Outside;
use crate::routing::{Lookup, Word};

/// A pass for the database works for 15 minutes. It is renewed well before.
const PASS_LASTS: Duration = Duration::from_secs(600);
/// Kept back at the end of a run to save and hand over what is left.
const RESERVE: Duration = Duration::from_secs(90);

fn var(name: &str) -> anyhow::Result<String> {
    std::env::var(name).with_context(|| format!("{name} is not set"))
}

pub async fn run() -> anyhow::Result<()> {
    let ended = match var("HARBOR_ROLE")?.as_str() {
        "api" => api().await,
        "worker" => worker().await,
        "migrate" => migrate().await,
        "relay" => relay().await,
        "payments" => payments().await,
        "keeper" => keeper().await,
        "directory" => directory().await,
        "courier" => courier().await,
        "reader" => reader().await,
        other => bail!("HARBOR_ROLE {other} is not known"),
    };
    ended.map_err(|e| anyhow::anyhow!("{e}"))
}

/// Whether this install is the public demo.
fn is_demo() -> bool {
    std::env::var("HARBOR_DEMO").is_ok_and(|v| v == "on")
}

/// Signs in to the database with the function's own role, so there is no password anywhere.
struct Database {
    config: aws_config::SdkConfig,
    pool: PgPool,
    renewed: Mutex<Instant>,
}

impl Database {
    async fn options(config: &aws_config::SdkConfig) -> anyhow::Result<PgConnectOptions> {
        let (host, user) = (var("HARBOR_DB_HOST")?, var("HARBOR_DB_USER")?);
        let request = aws_sdk_rds::auth_token::Config::builder().hostname(&host).port(5432).username(&user).build().map_err(|e| anyhow::anyhow!("{e}"))?;
        let pass = aws_sdk_rds::auth_token::AuthTokenGenerator::new(request).auth_token(config).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        // A function put to sleep between requests cannot close its connections, and one left open
        // keeps the database awake. The demo's database closes them itself. A worker may be quiet
        // for as long as it runs.
        let quiet = match var("HARBOR_ROLE")?.as_str() {
            "api" if is_demo() => "60s",
            "worker" if is_demo() => "20min",
            _ => "0",
        };
        Ok(PgConnectOptions::new()
            .options([("idle_session_timeout", quiet)])
            .host(&host)
            .username(&user)
            .password(pass.as_str())
            .database("harbor")
            .ssl_mode(PgSslMode::VerifyFull)
            .ssl_root_cert(var("HARBOR_DB_CA")?)
            .application_name("harbor"))
    }

    async fn open(config: aws_config::SdkConfig, connections: u32) -> anyhow::Result<Self> {
        // Connects at the first query, so a sleeping database cannot hold up the start.
        let pool = db::options(connections).connect_lazy_with(Self::options(&config).await?);
        Ok(Self { config, pool, renewed: Mutex::new(Instant::now()) })
    }

    async fn renew(&self) -> anyhow::Result<()> {
        let mut renewed = self.renewed.lock().await;
        if renewed.elapsed() > PASS_LASTS {
            self.pool.set_connect_options(Self::options(&self.config).await?);
            *renewed = Instant::now();
        }
        Ok(())
    }
}

fn store(config: &aws_config::SdkConfig) -> anyhow::Result<Files> {
    Ok(Files::Bucket { client: aws_sdk_s3::Client::new(config), bucket: var("HARBOR_BUCKET")?, kept: var("HARBOR_KEPT")? })
}

async fn open(connections: u32) -> anyhow::Result<(Arc<Database>, App)> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let files = store(&config)?;
    let database = Arc::new(Database::open(config, connections).await?);
    let app = app_of(&database, files)?;
    Ok((database, app))
}

fn app_of(database: &Database, files: Files) -> anyhow::Result<App> {
    Ok(App {
        pool: database.pool.clone(),
        files,
        work: Work::Queue,
        secure_cookie: true,
        sign_in: Arc::new(serde_json::from_str(&var("HARBOR_SIGN_IN").unwrap_or_else(|_| "{}".into())).context("HARBOR_SIGN_IN could not be read")?),
        // A function outside this network does it.
        directory: None,
        reader: None,
        reads_from: var("HARBOR_READER_ADDRESS").ok().filter(|a| !a.is_empty()),
        may_call: Arc::new(var("HARBOR_MAY_CALL").unwrap_or_default().split_whitespace().map(Into::into).collect()),
        place: None,
    })
}

async fn api() -> Result<(), lambda_http::Error> {
    let (database, app) = open(2).await?;
    let edge = var("HARBOR_EDGE_KEY")?;
    let routes = if is_demo() { front::router(Demo::new(app, Limits::default(), 2, 2)) } else { router(app) };
    let service = routes.layer(axum::middleware::from_fn(move |mut request: Request, next: Next| {
        let database = database.clone();
        let through_the_edge = request.headers().get("x-harbor-edge").is_some_and(|key| key.as_bytes() == edge.as_bytes());
        async move {
            if !through_the_edge {
                return Error::forbidden("Open Harbor at its own address.").into_response();
            }
            if let Err(e) = database.renew().await {
                tracing::error!(error = %format!("{e:#}"), "the database pass could not be renewed");
            }
            let gateway_saw = match request.extensions().get::<RequestContext>() {
                Some(RequestContext::ApiGatewayV2(call)) => call.http.source_ip.as_deref(),
                _ => None,
            };
            let from = Address::behind_the_edge(request.headers(), gateway_saw);
            let answer = from.is_it(request.headers());
            request.extensions_mut().insert(from);
            let mut response = next.run(request).await;
            if let Some(answer) = answer {
                response.headers_mut().insert(COUNTED_AS, answer);
            }
            response
        }
    }));
    lambda_http::run(service).await
}

/// Runs the jobs whose files woke it, or what a clock asked for. The hourly clock names no job and means the tidy.
async fn worker() -> Result<(), lambda_runtime::Error> {
    let (database, app) = open(4).await?;
    let demo = is_demo().then(|| Demo::new(app.clone(), Limits::default(), 4, 1));
    let (database, app, demo) = (&database, &app, &demo);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        database.renew().await?;
        let time = event.context.deadline().duration_since(std::time::SystemTime::now()).unwrap_or_default().saturating_sub(RESERVE);
        let keys = keys(&event.payload)?;
        if event.payload.get("Records").is_none() {
            let job = event.payload.get("job").cloned().map(serde_json::from_value).transpose()?.unwrap_or(Job::Tidy);
            app.run(job, Some(time)).await.map_err(anyhow::Error::from)?;
        }
        for key in keys {
            // No file means the job was already done, and this is a second notice of it.
            let Some(job) = app.files.get(&key).await? else { continue };
            let place = match demo {
                Some(demo) => demo.of_job(&key).await.map_err(anyhow::Error::from)?,
                None => Some(app.clone()),
            };
            // No place means the visitor's time was up and their copy is gone.
            if let Some(place) = place {
                place.run(serde_json::from_slice(&job)?, Some(time)).await.map_err(anyhow::Error::from)?;
            }
            app.files.remove(&key).await?;
        }
        Ok::<_, lambda_runtime::Error>(json!({}))
    }))
    .await
}

/// The files named in a queue's messages about the bucket.
fn keys(event: &Value) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    for message in event["Records"].as_array().into_iter().flatten() {
        let body: Value = serde_json::from_str(message["body"].as_str().unwrap_or("{}"))?;
        for record in body["Records"].as_array().into_iter().flatten() {
            if let Some(key) = record["s3"]["object"]["key"].as_str() {
                out.push(key.to_string());
            }
        }
    }
    Ok(out)
}

/// Applies database changes. Called once for each install and each update.
async fn migrate() -> Result<(), lambda_runtime::Error> {
    lambda_runtime::run(service_fn(|_: LambdaEvent<Value>| async {
        let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let database = Database::open(config, 1).await?;
        db::migrate(&database.pool).await?;
        db::grant(&database.pool).await?;
        if is_demo() {
            // Refuses when there is a real club here, and with it the change that turned the demo on.
            let app = app_of(&database, store(&database.config)?)?;
            let next = keeper::keep(&app, &Limits::default(), true).await.map_err(anyhow::Error::from)?;
            app.files.put(NEXT, serde_json::to_vec(&next)?).await?;
        }
        database.pool.close().await;
        Ok::<_, lambda_runtime::Error>(json!({ "version": env!("CARGO_PKG_VERSION") }))
    }))
    .await
}

/// When the demo has something to throw away or renew. Kept in the bucket, so looking does not wake the database.
const NEXT: &str = "demo/next.json";

/// Makes and throws away copies of the demo: when a visitor took one, and on the clock when one has ended.
async fn keeper() -> Result<(), lambda_runtime::Error> {
    lambda_runtime::run(service_fn(|event: LambdaEvent<Value>| async move {
        let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let files = store(&config)?;
        if event.payload.get("Records").is_none() {
            let next = files.get(NEXT).await?.and_then(|n| serde_json::from_slice::<keeper::Next>(&n).ok());
            if next.is_some_and(|n| !n.is_due(chrono::Utc::now())) {
                return Ok(json!({}));
            }
        }
        let database = Database::open(config, 4).await?;
        let app = app_of(&database, files)?;
        let next = keeper::keep(&app, &Limits::default(), false).await.map_err(anyhow::Error::from)?;
        app.files.put(NEXT, serde_json::to_vec(&next)?).await?;
        database.pool.close().await;
        Ok::<_, lambda_runtime::Error>(json!({}))
    }))
    .await
}

/// Speaks to the directories staff sign in with. Runs outside the database's network and cannot reach the database.
async fn directory() -> Result<(), lambda_runtime::Error> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let files = store(&config)?;
    let keep = Keep::Parameters { client: aws_sdk_ssm::Client::new(&config), prefix: var("HARBOR_SECRETS")? };
    let accounts = Accounts::Cognito { client: aws_sdk_cognitoidentityprovider::Client::new(&config), pool: var("HARBOR_POOL")? };
    let password: Kept = serde_json::from_str(&var("HARBOR_PASSWORD_PAGE")?).context("HARBOR_PASSWORD_PAGE could not be read")?;
    let directory = Directory::new(keep, accounts, Some(password), false)?;
    let (files, directory) = (&files, &directory);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        for key in keys(&event.payload)? {
            directory.act_on_file(files, &key).await?;
        }
        Ok::<_, lambda_runtime::Error>(json!({}))
    }))
    .await
}

/// Reads the databases of other systems. Runs outside the database's network and cannot reach the database.
async fn reader() -> Result<(), lambda_runtime::Error> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")? };
    let keep = Keep::Parameters { client: aws_sdk_ssm::Client::new(&config), prefix: var("HARBOR_SECRETS")? };
    let reader = Outside::new(keep, std::env::temp_dir().join("reading"), false);
    let (files, reader) = (&files, &reader);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        // One that was cut off may have left files, and the next runs on the same disk.
        reader.clean()?;
        for key in keys(&event.payload)? {
            let left = event.context.deadline().duration_since(std::time::SystemTime::now()).unwrap_or_default();
            reader.act_on_file(files, &key, left.saturating_sub(Duration::from_secs(45))).await?;
        }
        Ok::<_, lambda_runtime::Error>(json!({}))
    }))
    .await
}

/// Puts saved events on the event bus. Runs outside the database's network and cannot reach the database.
async fn relay() -> Result<(), lambda_runtime::Error> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let files = store(&config)?;
    let (bus, name) = (aws_sdk_eventbridge::Client::new(&config), var("HARBOR_BUS")?);
    let (files, bus, name) = (&files, &bus, &name);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        for key in keys(&event.payload)? {
            let Some(file) = files.get(&key).await? else { continue };
            let text = String::from_utf8(file)?;
            let lines: Vec<&str> = text.lines().collect();
            for ten in lines.chunks(10) {
                let mut entries = Vec::with_capacity(ten.len());
                for line in ten {
                    let event: Value = serde_json::from_str(line)?;
                    let kind = event["type"].as_str().context("an event has no type")?;
                    entries.push(PutEventsRequestEntry::builder().source("harbor").detail_type(kind).detail(*line).event_bus_name(name).build());
                }
                let sent = bus.put_events().set_entries(Some(entries)).send().await?;
                if sent.failed_entry_count() > 0 {
                    // The queue tries the whole file again. Readers know an event by its id.
                    return Err(anyhow::anyhow!("{} events were not taken", sent.failed_entry_count()).into());
                }
            }
        }
        Ok::<_, lambda_runtime::Error>(json!({}))
    }))
    .await
}

/// Asks payment providers what the bucket says to ask, and hands back what they said. Runs outside
/// the database's network, and is the only function that reads the providers' keys.
async fn payments() -> Result<(), lambda_runtime::Error> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")?, kept: var("HARBOR_KEPT")? };
    let (secrets, name) = (aws_sdk_secretsmanager::Client::new(&config), var("HARBOR_PAYMENT_SECRET")?);
    let (files, secrets, name) = (&files, &secrets, &name);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        // Read each time, so a changed key counts at once.
        let secret = secrets.get_secret_value().secret_id(name).send().await?;
        let provider_keys = serde_json::from_str(secret.secret_string().unwrap_or("{}"))
            .map_err(|_| anyhow::anyhow!("the secret with the payment keys is not in the shape the docs show"))?;
        for key in keys(&event.payload)? {
            crate::billing::payments::tell(files, &provider_keys, &key).await?;
        }
        Ok::<_, lambda_runtime::Error>(json!({}))
    }))
    .await
}

/// SQS keeps a message out of sight for at most 12 hours. A longer wait is that, more than once.
const LONGEST_REST: i64 = 11 * 3600;

/// Sends messages and webhooks, and wakes the worker when something is due. Runs outside the
/// database's network and cannot reach the database, so it writes down how each one ended.
async fn courier() -> Result<(), lambda_runtime::Error> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let (s3, bucket) = (aws_sdk_s3::Client::new(&config), var("HARBOR_BUCKET")?);
    let files = Files::Bucket { client: s3.clone(), bucket: bucket.clone(), kept: String::new() };
    let (ses, sqs, queue) = (aws_sdk_sesv2::Client::new(&config), aws_sdk_sqs::Client::new(&config), var("HARBOR_QUEUE")?);
    let set = var("HARBOR_MAIL")?;
    let set = &set;
    let (s3, bucket, files, ses, sqs, queue) = (&s3, &bucket, &files, &ses, &sqs, &queue);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        for word in came_back(&event.payload) {
            tell(files, &Word::Heard(word)).await?;
        }
        // The queue hands over one at a time.
        for key in keys(&event.payload)? {
            let Some(file) = files.get(&key).await? else { continue };
            if key.starts_with("outgoing/wake-") {
                let at: chrono::DateTime<chrono::Utc> = serde_json::from_slice(&file)?;
                let left = (at - chrono::Utc::now()).num_seconds();
                if left > 0 {
                    let record = &event.payload["Records"][0];
                    let handle = record["receiptHandle"].as_str().context("a message has no receipt")?;
                    sqs.change_message_visibility()
                        .queue_url(queue)
                        .receipt_handle(handle)
                        .visibility_timeout(left.clamp(1, LONGEST_REST) as i32)
                        .send()
                        .await?;
                    return Ok(json!({ "batchItemFailures": [{ "itemIdentifier": record["messageId"] }] }));
                }
                files.put(&format!("jobs/{}.json", uuid::Uuid::now_v7()), serde_json::to_vec(&Job::Send)?).await?;
                files.remove(&key).await?;
                continue;
            }
            if key.starts_with("outgoing/look-") {
                let l: Lookup = serde_json::from_slice(&file)?;
                let found = look_up(l.domain, l.dkim, l.ses).await;
                tell(files, &Word::Looked { adapter: l.adapter, found }).await?;
                files.remove(&key).await?;
                continue;
            }
            let parcel: Parcel = serde_json::from_slice(&file)?;
            // The queue may hand the same file over twice. The first to write this mark sends it.
            let mark = format!("sent/{}-{}.mark", parcel.id, parcel.number);
            if let Err(e) = s3.put_object().bucket(bucket).key(&mark).if_none_match("*").body(Vec::new().into()).send().await {
                if e.raw_response().is_some_and(|r| r.status().as_u16() == 412) {
                    files.remove(&key).await?;
                    continue;
                }
                return Err(anyhow::Error::from(e).into());
            }
            let outcome = match &parcel.way {
                Way::Email { .. } => email(ses, set, &parcel).await,
                Way::Http { .. } => parcel.send().await,
            };
            tell(files, &Word::Went(outcome)).await?;
            files.remove(&key).await?;
        }
        Ok::<_, lambda_runtime::Error>(json!({ "batchItemFailures": [] }))
    }))
    .await
}

/// Writes something down for the side that reaches the database, and wakes it.
async fn tell(files: &Files, says: &Word) -> anyhow::Result<()> {
    let word = uuid::Uuid::now_v7();
    files.put(&format!("sent/{word}.json"), serde_json::to_vec(says)?).await?;
    files.put(&format!("jobs/{word}.json"), serde_json::to_vec(&Job::Word(word))?).await?;
    Ok(())
}

/// What Amazon SES says about addresses. A full mailbox or a busy server is no reason to stop writing.
fn came_back(event: &Value) -> Vec<MessageWord> {
    let mut out = Vec::new();
    for message in event["Records"].as_array().into_iter().flatten() {
        let body: Value = message["body"].as_str().and_then(|b| serde_json::from_str(b).ok()).unwrap_or_default();
        if body["source"] != "aws.ses" {
            continue;
        }
        let d = &body["detail"];
        let (kind, who) = match d["eventType"].as_str() {
            Some("Bounce") if d["bounce"]["bounceType"] == "Permanent" => ("came_back", &d["bounce"]["bouncedRecipients"]),
            // Somebody who says it was no complaint after all is one too.
            Some("Complaint") if d["complaint"]["complaintFeedbackType"] != "not-spam" => ("complained", &d["complaint"]["complainedRecipients"]),
            _ => continue,
        };
        for r in who.as_array().into_iter().flatten() {
            let Some(address) = r["emailAddress"].as_str() else { continue };
            out.push(MessageWord {
                kind: kind.into(),
                address: address.into(),
                message_id: d["mail"]["tags"]["message"][0].as_str().and_then(|v| v.parse().ok()),
                reference: d["mail"]["messageId"].as_str().map(Into::into),
                said: r["diagnosticCode"].as_str().map(Into::into),
            });
        }
    }
    out
}

async fn email(ses: &aws_sdk_sesv2::Client, set: &str, parcel: &Parcel) -> Outcome {
    use aws_sdk_sesv2::types::{Body, Content, Destination, EmailContent, Message, MessageHeader, MessageTag};
    let started = Instant::now();
    let Way::Email { from, to, subject, text, html, headers } = &parcel.way else { return parcel.outcome(End::Never, None, None, None, started) };
    let content = |t: &str| Content::builder().data(t).charset("UTF-8").build();
    let message = (|| {
        let mut body = Body::builder().text(content(text)?);
        if let Some(html) = html {
            body = body.html(content(html)?);
        }
        let mut message = Message::builder().subject(content(subject)?).body(body.build());
        for (name, value) in headers {
            message = message.headers(MessageHeader::builder().name(name).value(value).build()?);
        }
        let tag = MessageTag::builder().name("message").value(parcel.id.to_string()).build()?;
        Ok::<_, aws_sdk_sesv2::error::BuildError>((EmailContent::builder().simple(message.build()).build(), tag))
    })();
    let (message, tag) = match message {
        Ok(made) => made,
        Err(e) => return parcel.outcome(End::Never, None, Some(e.to_string()), None, started),
    };
    let to = Destination::builder().to_addresses(to).build();
    let sent = ses.send_email().from_email_address(from).destination(to).content(message).configuration_set_name(set).email_tags(tag).send().await;
    match sent {
        Ok(answer) => parcel.outcome(End::Taken, None, None, answer.message_id().map(Into::into), started),
        Err(e) => {
            let status = e.raw_response().map(|r| i32::from(r.status().as_u16()));
            let said = e.as_service_error().map(|s| s.to_string());
            let end = match (&e, status) {
                // Too many at once, or SES is unwell and said so. It was not sent.
                (_, Some(429 | 503)) => End::Later,
                (_, Some(400..=499)) => End::Never,
                (aws_sdk_sesv2::error::SdkError::ConstructionFailure(_), _) => End::Never,
                _ => End::Unsure,
            };
            parcel.outcome(end, status, Some(said.unwrap_or_else(|| "Amazon SES could not be reached.".into())), None, started)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_came_back_for_good_stops_an_address() {
        let id = uuid::Uuid::now_v7();
        let note = |detail: Value| json!({ "Records": [{ "body": json!({ "source": "aws.ses", "detail": detail }).to_string() }] });
        let mail = json!({ "messageId": "r-1", "tags": { "message": [id] } });
        let bounce = |kind: &str| {
            let who = json!([{ "emailAddress": "ada@example.com", "diagnosticCode": "550 no such user" }]);
            came_back(&note(json!({ "eventType": "Bounce", "mail": mail, "bounce": { "bounceType": kind, "bouncedRecipients": who } })))
        };
        let gone = bounce("Permanent");
        assert_eq!((gone.len(), gone[0].kind.as_str(), gone[0].message_id, gone[0].reference.as_deref()), (1, "came_back", Some(id), Some("r-1")));
        assert!(bounce("Transient").is_empty() && bounce("Undetermined").is_empty());
        let complained =
            note(json!({ "eventType": "Complaint", "mail": mail, "complaint": { "complainedRecipients": [{ "emailAddress": "ada@example.com" }] } }));
        assert_eq!(came_back(&complained)[0].kind, "complained");
        assert!(came_back(&json!({ "Records": [{ "body": "{\"Records\":[]}" }] })).is_empty());
    }

    #[test]
    fn files_are_read_from_queue_messages_and_test_notices_ignored() {
        let note = |b: Value| json!({ "body": b.to_string() });
        let event = json!({ "Records": [
            note(json!({ "Event": "s3:TestEvent" })),
            note(json!({ "Records": [{ "s3": { "object": { "key": "jobs/1.json" } } }] })),
        ] });
        assert_eq!(keys(&event).unwrap(), ["jobs/1.json"]);
        assert!(keys(&json!({ "source": "aws.scheduler" })).unwrap().is_empty());
    }
}
