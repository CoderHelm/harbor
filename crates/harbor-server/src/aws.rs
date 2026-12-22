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
use lambda_runtime::{LambdaEvent, service_fn};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgSslMode};
use tokio::sync::Mutex;

use crate::app::{App, Job, Work, router};
use crate::db;
use crate::directory::{Accounts, Directory, Keep, Kept};
use crate::error::Error;
use crate::files::Files;
use crate::hosted::front::{self, Address, Demo};
use crate::hosted::{Limits, keeper};
use crate::reader::outside::Outside;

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
        "keeper" => keeper().await,
        "payments" => payments().await,
        "directory" => directory().await,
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

async fn open(connections: u32) -> anyhow::Result<(Arc<Database>, App)> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")? };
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
            // Written by the edge over whatever the caller sent, and only the edge gets this far.
            let from = request.headers().get("x-harbor-address").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            request.extensions_mut().insert(Address(from));
            next.run(request).await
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
            let app = app_of(&database, Files::Bucket { client: aws_sdk_s3::Client::new(&database.config), bucket: var("HARBOR_BUCKET")? })?;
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
        let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")? };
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
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")? };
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
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")? };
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
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")? };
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

#[cfg(test)]
mod tests {
    use super::*;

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
