//! Harbor on AWS Lambda. One program, and `HARBOR_ROLE` says which part of it this function is.
//!
//! The functions that reach the database sit in a network with no way out but the bucket.
//! Longer work and events therefore travel as files, which start the next function.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use aws_sdk_eventbridge::types::PutEventsRequestEntry;
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::IntoResponse;
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use lambda_runtime::{LambdaEvent, service_fn};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgSslMode};
use tokio::sync::Mutex;

use crate::address::{Address, COUNTED_AS};
use crate::app::{App, Job, Work, router};
use crate::asking::Asking;
use crate::db;
use crate::directory::{Accounts, Directory, Keep, Kept};
use crate::error::Error;
use crate::events;
use crate::files::{Files, KEPT, OUTBOX, TEAM_KINDS};
use crate::hosted::front::{self, Demo};
use crate::hosted::teams::address::Base;
use crate::hosted::teams::front::Hostname;
use crate::hosted::teams::operator::Ask;
use crate::hosted::teams::pools::Pools;
use crate::hosted::teams::{self, FilesOf, Login, OtherServer, Parts, Teams};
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
        "reader" => reader().await,
        "courier" => courier().await,
        "operator" => operator().await,
        other => bail!("HARBOR_ROLE {other} is not known"),
    };
    ended.map_err(|e| anyhow::anyhow!("{e}"))
}

/// Whether this install is the public demo.
fn is_demo() -> bool {
    std::env::var("HARBOR_DEMO").is_ok_and(|v| v == "on")
}

/// The address all teams share, when this install holds many.
fn base() -> anyhow::Result<Option<Base>> {
    if std::env::var("HARBOR_HOSTING").is_ok_and(|v| v == "many") { Base::new(&var("HARBOR_HOSTNAME")?).map(Some) } else { Ok(None) }
}

/// Every team, for a function that opens so many at once with so many connections each.
fn teams(database: &Database, main: App, base: Base, connections: u32, most: usize, jobs: bool) -> anyhow::Result<Arc<Teams>> {
    let config = database.config.clone();
    let login = Login::Pass(Arc::new(move |user| {
        let config = config.clone();
        Box::pin(async move { Database::options_of(&config, &user).await })
    }));
    let (config, role, buckets) = (database.config.clone(), var("HARBOR_TEAM_FILES")?, [var("HARBOR_BUCKET")?, var("HARBOR_KEPT")?]);
    let files_of: FilesOf = Arc::new(move |team| {
        let (config, role, buckets) = (config.clone(), role.clone(), buckets.clone());
        Box::pin(async move { Ok(files_of(&config, &role, buckets, team).await) })
    });
    let config = database.config.clone();
    let other_server: OtherServer = Arc::new(move |host, database| {
        let config = config.clone();
        Box::pin(async move {
            // The rest of the address is the same for every server of this account in this region, and for no other.
            let own = var("HARBOR_DB_HOST")?;
            let split = |h: &str| h.split_once('.').map(|(name, rest)| (name.to_string(), rest.to_string()));
            let good = split(&host).zip(split(&own)).is_some_and(|(there, here)| there.1 == here.1 && there.0.starts_with(&format!("{}-", here.0)));
            anyhow::ensure!(good, "{host} is not a server that was brought back beside this one, with a name that begins like its own");
            Ok(Database::options_at(&config, &host, &var("HARBOR_DB_USER")?).await?.database(&database))
        })
    });
    let terms = std::env::var("HARBOR_TERMS").ok().filter(|t| !t.is_empty());
    // Nobody can agree to terms that are not there, so without them sign up stays closed.
    let sign_up = terms.is_some() && std::env::var("HARBOR_SIGN_UP").is_ok_and(|v| v == "on");
    Ok(Teams::new(Parts { main, base, login, files_of, directory: None, connections, most, other_server: Some(other_server), jobs, sign_up, terms }))
}

/// The files of one team, with credentials that reach no others.
async fn files_of(config: &aws_config::SdkConfig, role: &str, [bucket, kept]: [String; 2], team: uuid::Uuid) -> Files {
    let provider = aws_config::sts::AssumeRoleProvider::builder(role)
        .session_name(format!("team-{team}"))
        .policy(only_its_own(&bucket, &kept, team).to_string())
        .configure(config)
        .build()
        .await;
    let config = aws_sdk_s3::config::Builder::from(config).credentials_provider(provider).build();
    Files::Bucket { client: aws_sdk_s3::Client::from_conf(config), bucket, kept, lists: false }
}

fn only_its_own(bucket: &str, kept: &str, team: uuid::Uuid) -> Value {
    let place = |kind: &str| match kind {
        "directory/public" | "reading/public" => format!("arn:aws:s3:::{bucket}/{kind}/{team}.json"),
        _ => format!("arn:aws:s3:::{bucket}/{kind}/{team}/*"),
    };
    // The directory and the reader write these, and nobody else may answer for them.
    let (answers, its): (Vec<&str>, Vec<&str>) = TEAM_KINDS
        .iter()
        .copied()
        .filter(|k| ![KEPT, OUTBOX].contains(k))
        .partition(|k| ["/answers", "/public", "incoming"].iter().any(|end| k.ends_with(end)));
    // AWS takes no policy of more than 2,048 characters, so names of one length share a place. A name is shorter than an id,
    // so no place reaches into another team's, and the role itself holds only these kinds.
    let mut own: Vec<String> = Vec::new();
    for k in &its {
        let shared = its.iter().filter(|o| o.len() == k.len()).count() > 1 && !answers.iter().any(|a| a.len() == k.len());
        let name = if shared { "?".repeat(k.len()) } else { k.to_string() };
        if !own.contains(&name) {
            own.push(name);
        }
    }
    let places = |kinds: &[&str]| kinds.iter().map(|k| place(k)).collect::<Vec<_>>();
    let own: Vec<&str> = own.iter().map(String::as_str).collect();
    json!({ "Version": "2012-10-17", "Statement": [
        { "Effect": "Allow", "Action": ["s3:GetObject", "s3:DeleteObject"], "Resource": places(&answers) },
        { "Effect": "Allow", "Action": ["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], "Resource": places(&own) },
        // What it signed. The storage lets nobody change one, and lets it go only after its day.
        { "Effect": "Allow", "Action": ["s3:GetObject", "s3:PutObject", "s3:PutObjectRetention", "s3:DeleteObjectVersion"], "Resource": format!("arn:aws:s3:::{kept}/{KEPT}/{team}/*") },
    ] })
}

/// Signs in to the database with the function's own role, so there is no password anywhere.
struct Database {
    config: aws_config::SdkConfig,
    pool: PgPool,
    renewed: Mutex<Instant>,
}

impl Database {
    async fn options(config: &aws_config::SdkConfig) -> anyhow::Result<PgConnectOptions> {
        Self::options_of(config, &var("HARBOR_DB_USER")?).await
    }

    async fn options_of(config: &aws_config::SdkConfig, user: &str) -> anyhow::Result<PgConnectOptions> {
        Self::options_at(config, &var("HARBOR_DB_HOST")?, user).await
    }

    async fn options_at(config: &aws_config::SdkConfig, host: &str, user: &str) -> anyhow::Result<PgConnectOptions> {
        let request = aws_sdk_rds::auth_token::Config::builder().hostname(host).port(5432).username(user).build().map_err(|e| anyhow::anyhow!("{e}"))?;
        let pass = aws_sdk_rds::auth_token::AuthTokenGenerator::new(request).auth_token(config).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        // A function put to sleep between requests cannot close its connections, and one left open
        // keeps the database awake. The demo's database closes them itself. A worker may be quiet
        // for as long as it runs.
        let quiet = match var("HARBOR_ROLE")?.as_str() {
            "api" if is_demo() => "60s",
            "worker" if is_demo() => "20min",
            // Functions that are gone or asleep would otherwise hold on to connections others need.
            "api" => "5min",
            _ => "0",
        };
        let options = PgConnectOptions::new()
            .options([("idle_session_timeout", quiet)])
            .host(host)
            .username(user)
            .password(pass.as_str())
            .database("harbor")
            .ssl_mode(PgSslMode::VerifyFull)
            .ssl_root_cert(var("HARBOR_DB_CA")?)
            .application_name("harbor");
        Ok(db::within(&var("HARBOR_ROLE")?, options))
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
    Ok(Files::Bucket { client: aws_sdk_s3::Client::new(config), bucket: var("HARBOR_BUCKET")?, kept: var("HARBOR_KEPT")?, lists: true })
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
        address: var("HARBOR_URL").ok().map(Into::into),
        asking: Asking::default(),
        place: None,
        team: None,
    })
}

async fn api() -> Result<(), lambda_http::Error> {
    let (database, app) = open(2).await?;
    let edge: Arc<str> = var("HARBOR_EDGE_KEY")?.into();
    // The name stands in one of the two, by whether many teams use this server.
    let install: Arc<str> = [var("HARBOR_ALARMS"), var("HARBOR_INSTALL")].into_iter().flatten().find(|name| !name.is_empty()).unwrap_or_default().into();
    let routes = match base()? {
        Some(base) => teams::front::router(teams(&database, app, base, 2, 8, false)?),
        None if is_demo() => front::router(Demo::new(app, Limits::public(), 2, 2)),
        None => router(app),
    };
    let service = routes.layer(axum::middleware::from_fn(move |mut request: Request, next: Next| {
        let (database, install, edge) = (database.clone(), install.clone(), edge.clone());
        let through_the_edge = request.headers().get("x-harbor-edge").is_some_and(|key| key.as_bytes() == edge.as_bytes());
        async move {
            if !through_the_edge {
                return Error::forbidden("Open Harbor at its own address.").into_response();
            }
            if let Err(e) = database.renew().await {
                tracing::error!(error = %format!("{e:#}"), "the database pass could not be renewed");
            }
            let from = Address::from_the_edge(request.headers(), &edge);
            // The edge writes the name over whatever the caller sent, and only the edge gets this far.
            let host = request.headers().get("x-harbor-host").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            request.extensions_mut().insert(Hostname(host));
            let answer = from.is_it(request.headers());
            request.extensions_mut().insert(from);
            let mut response = next.run(request).await;
            if let Some(answer) = answer {
                response.headers_mut().insert(COUNTED_AS, answer);
            }
            if let Some(line) = crate::watch::failed(&install, response.status()) {
                println!("{line}");
            }
            response
        }
    }));
    lambda_http::run(service).await
}

/// Runs the jobs whose files woke it, or what a clock asked for. The hourly clock names no job and means the tidy.
async fn worker() -> Result<(), lambda_runtime::Error> {
    let (database, app) = open(4).await?;
    let demo = is_demo().then(|| Demo::new(app.clone(), Limits::public(), 4, 1));
    let many = base()?.map(|base| teams(&database, app.clone(), base, 4, 2, true)).transpose()?;
    let (database, app, demo, many) = (&database, &app, &demo, &many);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        database.renew().await?;
        let time = event.context.deadline().duration_since(std::time::SystemTime::now()).unwrap_or_default().saturating_sub(RESERVE);
        let keys = keys(&event.payload)?;
        if let Some(teams) = many {
            if event.payload.get("Records").is_none() {
                teams.tidy_all().await?;
            }
            for key in keys {
                teams.work(&key, Some(time)).await.map_err(anyhow::Error::from)?;
            }
            return Ok(json!({}));
        }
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
                let job = serde_json::from_slice(&job)?;
                if let Err(e) = place.run(job, Some(time)).await {
                    // Harbor sends the answers of a provider back by itself, so that they fail calls for nobody yet.
                    if let Job::Heard(answer) = job {
                        tracing::error!(key, error = %e, "the answer of a provider could not be written down");
                        if key.starts_with("jobs/") && crate::billing::payments::name_anew(&app.files, &key, answer).await? {
                            continue;
                        }
                        return Ok(tried(&event.payload, JOB_TRIES));
                    }
                    return Err(anyhow::Error::from(e).into());
                }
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

/// How often a queue hands over a question to a provider, and a job. The template has the same numbers.
const QUESTION_TRIES: u64 = 5;
const JOB_TRIES: u64 = 3;

/// The queue tries once more, and after the last time it forgets the message. The file stays, and Harbor sends it back later.
/// So only what stops a function halfway comes to the holding queue.
fn tried(event: &Value, most: u64) -> Value {
    let message = &event["Records"][0];
    let times = message["attributes"]["ApproximateReceiveCount"].as_str().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
    if times >= most { json!({ "batchItemFailures": [] }) } else { json!({ "batchItemFailures": [{ "itemIdentifier": message["messageId"] }] }) }
}

/// Applies database changes. Called once for each install and each update.
async fn migrate() -> Result<(), lambda_runtime::Error> {
    lambda_runtime::run(service_fn(|event: LambdaEvent<Value>| async move {
        let time = event.context.deadline().duration_since(std::time::SystemTime::now()).unwrap_or_default().saturating_sub(RESERVE);
        let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let database = Database::open(config, 1).await?;
        db::update(&db::MIGRATIONS, &database.pool).await?;
        if is_demo() {
            // Refuses when there is a real club here, and with it the change that turned the demo on.
            let app = app_of(&database, store(&database.config)?)?;
            let next = keeper::keep(&app, &Limits::public(), true).await.map_err(anyhow::Error::from)?;
            app.files.put(NEXT, serde_json::to_vec(&next)?).await?;
        }
        let mut more = false;
        if let Some(base) = base()? {
            let app = app_of(&database, store(&database.config)?)?;
            let teams = teams(&database, app, base, 1, 1, true)?;
            // Every team before the new program takes over. The first that cannot be updated stops the release.
            more = !teams.update_all(&db::MIGRATIONS, Some(Instant::now() + time), true).await?;
            if !more {
                teams.keep().await?;
            }
        }
        database.pool.close().await;
        Ok::<_, lambda_runtime::Error>(json!({ "version": env!("CARGO_PKG_VERSION"), "more": more }))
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
        if base()?.is_none() && event.payload.get("Records").is_none() {
            let next = files.get(NEXT).await?.and_then(|n| serde_json::from_slice::<keeper::Next>(&n).ok());
            if next.is_some_and(|n| !n.is_due(chrono::Utc::now())) {
                return Ok(json!({}));
            }
        }
        let database = Database::open(config, 4).await?;
        let app = app_of(&database, files)?;
        if let Some(base) = base()? {
            let time = event.context.deadline().duration_since(std::time::SystemTime::now()).unwrap_or_default().saturating_sub(RESERVE);
            let end = Instant::now() + time;
            let teams = teams(&database, app, base, 1, 4, true)?;
            teams.keep().await?;
            teams.copy_all(Some(end)).await?;
            database.pool.close().await;
            return Ok(json!({}));
        }
        let next = keeper::keep(&app, &Limits::public(), false).await.map_err(anyhow::Error::from)?;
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
    let client = aws_sdk_cognitoidentityprovider::Client::new(&config);
    let directory = if base()?.is_some() {
        let pools =
            Pools { client, install: var("HARBOR_INSTALL")?, region: var("AWS_REGION")?, from: var("HARBOR_MAIL_FROM")?, from_arn: var("HARBOR_MAIL_ARN")? };
        Directory::new(keep, Accounts::Each(Arc::new(pools)), None, false)?
    } else {
        let password: Kept = serde_json::from_str(&var("HARBOR_PASSWORD_PAGE")?).context("HARBOR_PASSWORD_PAGE could not be read")?;
        Directory::new(keep, Accounts::Cognito { client, pool: var("HARBOR_POOL")? }, Some(password), false)?
    };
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
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")?, kept: String::new(), lists: true };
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

/// What whoever runs a server with many teams asks of it. Reached with an AWS sign in and in no other way.
async fn operator() -> Result<(), lambda_runtime::Error> {
    let (database, app) = open(1).await?;
    let teams = teams(&database, app, base()?.context("this install does not hold many teams")?, 1, 1, false)?;
    let (database, teams) = (&database, &teams);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        database.renew().await?;
        let ask: Ask = match serde_json::from_value(event.payload) {
            Ok(ask) => ask,
            Err(e) => return Ok(json!({ "problem": format!("That could not be read: {e}") })),
        };
        match teams.operate(ask).await {
            Ok(told) => Ok(serde_json::to_value(told)?),
            Err(Error::Told(problem)) => Ok(json!({ "problem": problem.detail })),
            Err(Error::Broken(e)) => Err(lambda_runtime::Error::from(e)),
        }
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
                    events::of_team(&key, &event)?;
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

/// How old a message about a later time gets, in seconds. The alarm about late work goes by the age of the oldest
/// message, whether or not it is only resting.
const LONGEST_REST: i64 = 25 * 60;

/// How long a message of this age still rests when there are so many seconds left. None when a new one takes its place.
fn rests(left: i64, age: i64) -> Option<i32> {
    let rest = left.min(LONGEST_REST - age);
    (rest > 0).then_some(rest as i32)
}

/// Sends messages and webhooks, and wakes the worker when something is due. Runs outside the
/// database's network and cannot reach the database, so it writes down how each one ended.
async fn courier() -> Result<(), lambda_runtime::Error> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")?, kept: String::new(), lists: true };
    let (ses, sqs, queue) = (aws_sdk_sesv2::Client::new(&config), aws_sdk_sqs::Client::new(&config), var("HARBOR_QUEUE")?);
    let set = var("HARBOR_MAIL")?;
    // The address that all teams send from. Only this server's own name is proved for them, and no team can send as another.
    let shared = std::env::var("HARBOR_MAIL_FROM").ok();
    let (set, shared) = (&set, shared.as_deref());
    let (files, ses, sqs, queue) = (&files, &ses, &sqs, &queue);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        for (team, word) in came_back(&event.payload) {
            tell(&its(files, team), &Word::Heard(word)).await?;
        }
        // The queue hands over one at a time.
        for key in keys(&event.payload)? {
            let Some(file) = files.get(&key).await? else { continue };
            let (team, name) = whose(&key);
            let its = &its(files, team);
            if name.starts_with("wake-") {
                let at: chrono::DateTime<chrono::Utc> = serde_json::from_slice(&file)?;
                let left = (at - chrono::Utc::now()).num_seconds();
                if left > 0 {
                    let record = &event.payload["Records"][0];
                    let since: i64 = record["attributes"]["SentTimestamp"].as_str().and_then(|t| t.parse().ok()).context("a message has no time")?;
                    let Some(rest) = rests(left, chrono::Utc::now().timestamp() - since / 1000) else {
                        // Stored again, the file is announced again.
                        files.put(&key, file).await?;
                        continue;
                    };
                    let handle = record["receiptHandle"].as_str().context("a message has no receipt")?;
                    sqs.change_message_visibility().queue_url(queue).receipt_handle(handle).visibility_timeout(rest).send().await?;
                    return Ok(json!({ "batchItemFailures": [{ "itemIdentifier": record["messageId"] }] }));
                }
                its.put(&format!("jobs/{}.json", uuid::Uuid::now_v7()), serde_json::to_vec(&Job::Send)?).await?;
                files.remove(&key).await?;
                continue;
            }
            if name.starts_with("look-") {
                let l: Lookup = serde_json::from_slice(&file)?;
                let found = look_up(l.domain, l.dkim, l.ses).await;
                tell(its, &Word::Looked { adapter: l.adapter, found }).await?;
                files.remove(&key).await?;
                continue;
            }
            let parcel: Parcel = serde_json::from_slice(&file)?;
            // The queue may hand the same file over twice, and Harbor may have taken it back. The first to write this mark decides.
            if !its.put_new(&parcel.mark(), Vec::new()).await? {
                files.remove(&key).await?;
                continue;
            }
            let outcome = match &parcel.way {
                Way::Email { .. } => email(ses, set, &parcel, team, shared).await,
                Way::Http { .. } => parcel.send().await,
            };
            tell(its, &Word::Went(outcome)).await?;
            files.remove(&key).await?;
        }
        Ok::<_, lambda_runtime::Error>(json!({ "batchItemFailures": [] }))
    }))
    .await
}

/// Asks payment providers what the bucket says to ask, and hands back what they said. Runs outside
/// the database's network, and is the only function that reads the providers' keys.
async fn payments() -> Result<(), lambda_runtime::Error> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config), bucket: var("HARBOR_BUCKET")?, kept: String::new(), lists: true };
    let (secrets, name) = (aws_sdk_secretsmanager::Client::new(&config), var("HARBOR_PAYMENT_SECRET")?);
    let (files, secrets, name) = (&files, &secrets, &name);
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        let left = event.context.deadline().duration_since(std::time::SystemTime::now()).unwrap_or_default();
        let until = tokio::time::Instant::now() + left;
        // Read each time, so a changed key counts at once.
        let secret = secrets.get_secret_value().secret_id(name).send().await?;
        // Without a shape it holds no key, and the clubs are told so where they look at billing.
        let provider_keys = serde_json::from_str(secret.secret_string().unwrap_or("{}")).unwrap_or_else(|_| {
            tracing::error!("the secret with the payment keys is not in the shape the docs show");
            HashMap::new()
        });
        for key in keys(&event.payload)? {
            if let Err(e) = crate::billing::payments::tell_announced(files, &provider_keys, &key, until).await {
                tracing::error!(key, error = %format!("{e:#}"), "a question to a payment provider did not get through");
                return Ok(tried(&event.payload, QUESTION_TRIES));
            }
        }
        Ok::<_, lambda_runtime::Error>(json!({}))
    }))
    .await
}

/// Whose a parcel is, from its place in the bucket, and what it is called there. A team can write only in its own.
fn whose(key: &str) -> (Option<uuid::Uuid>, &str) {
    let name = key.strip_prefix("outgoing/").unwrap_or(key);
    match name.split_once('/').and_then(|(team, rest)| Some((uuid::Uuid::parse_str(team).ok()?, rest))) {
        Some((team, rest)) => (Some(team), rest),
        None => (None, name),
    }
}

/// Where whoever sent it is told about it.
fn its(files: &Files, team: Option<uuid::Uuid>) -> Files {
    match team {
        Some(team) => Files::Within { files: Box::new(files.clone()), place: team.to_string(), kinds: TEAM_KINDS },
        None => files.clone(),
    }
}

/// Writes something down for the side that reaches the database, and wakes it.
async fn tell(files: &Files, says: &Word) -> anyhow::Result<()> {
    let word = uuid::Uuid::now_v7();
    files.put(&format!("sent/{word}.json"), serde_json::to_vec(says)?).await?;
    files.put(&format!("jobs/{word}.json"), serde_json::to_vec(&Job::Word(word))?).await?;
    Ok(())
}

/// What Amazon SES says about addresses. A full mailbox or a busy server is no reason to stop writing.
fn came_back(event: &Value) -> Vec<(Option<uuid::Uuid>, MessageWord)> {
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
            let tag = |name: &str| d["mail"]["tags"][name][0].as_str().and_then(|v| v.parse().ok());
            let word = MessageWord {
                kind: kind.into(),
                address: address.into(),
                message_id: tag("message"),
                reference: d["mail"]["messageId"].as_str().map(Into::into),
                said: r["diagnosticCode"].as_str().map(Into::into),
            };
            out.push((tag("team"), word));
        }
    }
    out
}

/// The address in `Tidewater <desk@example.com>`, or the text itself where it is nothing but an address.
fn address_in(from: &str) -> &str {
    from.rsplit_once('<').map_or(from, |(_, a)| a.trim_end().trim_end_matches('>')).trim()
}

/// Who an email comes from: the name in `from`, and its address or that of `shared`. SES takes only plain
/// letters here, so any other name is written the way mail does that.
fn sender(from: &str, shared: Option<&str>) -> String {
    let address = address_in(shared.unwrap_or(from));
    let name: String =
        from.rsplit_once('<').map_or("", |(n, _)| n).chars().filter(|c| !c.is_control() && !['"', '\\', '<', '>'].contains(c)).take(100).collect();
    let name = name.trim();
    if name.is_empty() {
        return address.into();
    }
    if name.is_ascii() {
        return format!("\"{name}\" <{address}>");
    }
    let letters: Vec<char> = name.chars().collect();
    let words: Vec<String> = letters.chunks(10).map(|c| format!("=?UTF-8?B?{}?=", BASE64_STANDARD.encode(c.iter().collect::<String>()))).collect();
    format!("{} <{address}>", words.join(" "))
}

async fn email(ses: &aws_sdk_sesv2::Client, set: &str, parcel: &Parcel, team: Option<uuid::Uuid>, shared: Option<&str>) -> Outcome {
    use aws_sdk_sesv2::types::{Body, Content, Destination, EmailContent, Message, MessageHeader, MessageTag};
    let started = Instant::now();
    let Way::Email { from, to, subject, text, html, headers } = &parcel.way else { return parcel.outcome(End::Never, None, None, None, started) };
    let (from, answers) = match (team, shared) {
        (None, _) => (sender(from, None), None),
        (Some(_), Some(shared)) => (sender(from, Some(shared)), Some(address_in(from).to_string())),
        (Some(_), None) => return parcel.outcome(End::Never, None, Some("This server has no address to send from.".into()), None, started),
    };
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
        let tag = |name: &str, id: uuid::Uuid| MessageTag::builder().name(name).value(id.to_string()).build();
        let mut tags = vec![tag("message", parcel.id)?];
        if let Some(team) = team {
            tags.push(tag("team", team)?);
        }
        Ok::<_, aws_sdk_sesv2::error::BuildError>((EmailContent::builder().simple(message.build()).build(), tags))
    })();
    let (message, tags) = match message {
        Ok(made) => made,
        Err(e) => return parcel.outcome(End::Never, None, Some(e.to_string()), None, started),
    };
    let to = Destination::builder().to_addresses(to).build();
    let mail = ses.send_email().from_email_address(from).set_reply_to_addresses(answers.map(|a| vec![a])).destination(to).content(message);
    let sent = mail.configuration_set_name(set).set_email_tags(Some(tags)).send().await;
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
    fn a_message_about_a_later_time_never_grows_old() {
        for left in [1, 90, 1_499, 1_500, 1_501, 40_000, 86_400] {
            assert_eq!(rests(left, 0), Some(left.min(1_500) as i32));
        }
        assert_eq!((rests(40_000, 1_500), rests(40_000, 39_600), rests(600, 1_000), rests(20, 1_490)), (None, None, Some(500), Some(10)));
    }

    #[test]
    fn only_what_came_back_for_good_stops_an_address() {
        let id = uuid::Uuid::now_v7();
        let note = |detail: Value| json!({ "Records": [{ "body": json!({ "source": "aws.ses", "detail": detail }).to_string() }] });
        let team = uuid::Uuid::now_v7();
        let mail = json!({ "messageId": "r-1", "tags": { "message": [id], "team": [team] } });
        let bounce = |kind: &str| {
            let who = json!([{ "emailAddress": "ada@example.com", "diagnosticCode": "550 no such user" }]);
            came_back(&note(json!({ "eventType": "Bounce", "mail": mail, "bounce": { "bounceType": kind, "bouncedRecipients": who } })))
        };
        let gone = bounce("Permanent");
        assert_eq!(gone.len(), 1);
        let (whose, word) = &gone[0];
        assert_eq!((*whose, word.kind.as_str(), word.message_id, word.reference.as_deref()), (Some(team), "came_back", Some(id), Some("r-1")));
        assert!(bounce("Transient").is_empty() && bounce("Undetermined").is_empty());
        let complained =
            note(json!({ "eventType": "Complaint", "mail": mail, "complaint": { "complainedRecipients": [{ "emailAddress": "ada@example.com" }] } }));
        assert_eq!(came_back(&complained)[0].1.kind, "complained");
        assert!(came_back(&json!({ "Records": [{ "body": "{\"Records\":[]}" }] })).is_empty());
    }

    #[test]
    fn a_team_writes_under_its_own_name_from_the_address_of_the_server() {
        let ours = Some("Harbor <no-reply@harbor.example.com>");
        assert_eq!(sender("Tidewater, North <desk@tidewater.example.com>", ours), "\"Tidewater, North\" <no-reply@harbor.example.com>");
        assert_eq!(sender("desk@tidewater.example.com", ours), "no-reply@harbor.example.com");
        assert_eq!(sender("\"A\\\" <x@example.com>\" <desk@tidewater.example.com>", ours), "\"A x@example.com\" <no-reply@harbor.example.com>");
        assert_eq!(sender("Tidewater <desk@tidewater.example.com>", None), "\"Tidewater\" <desk@tidewater.example.com>");
        assert_eq!(sender("Caf\u{e9} <desk@tidewater.example.com>", None), "=?UTF-8?B?Q2Fmw6k=?= <desk@tidewater.example.com>");
        assert_eq!(address_in("Tidewater <desk@tidewater.example.com>"), "desk@tidewater.example.com");
    }

    #[test]
    fn a_parcel_is_of_the_team_whose_place_it_lies_in() {
        let team = uuid::Uuid::now_v7();
        assert_eq!(whose(&format!("outgoing/{team}/wake-202601010000.json")), (Some(team), "wake-202601010000.json"));
        assert_eq!(whose("outgoing/look-1.json"), (None, "look-1.json"));
        assert_eq!(whose("outgoing/1-1.json"), (None, "1-1.json"));
    }

    #[test]
    fn the_last_try_is_no_failure_any_more() {
        let event = |times: &str| json!({ "Records": [{ "messageId": "m1", "attributes": { "ApproximateReceiveCount": times } }] });
        for times in ["1", "4"] {
            assert_eq!(tried(&event(times), QUESTION_TRIES)["batchItemFailures"][0]["itemIdentifier"], "m1");
        }
        for times in ["5", "6"] {
            assert_eq!(tried(&event(times), QUESTION_TRIES), json!({ "batchItemFailures": [] }));
        }
        let template = include_str!("../../../infra/lib/template.mjs");
        assert!(template.contains(&format!("queue(\"Payments\", \"payments\", 360, {QUESTION_TRIES},")));
        assert!(template.contains(&format!("queue(\"Jobs\", \"jobs\", 960, {JOB_TRIES})")));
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

    /// Kinds of one length share a place in the policy. A name as long as an id could fit where the id of another team stands.
    #[test]
    fn the_name_of_a_kind_is_shorter_than_the_id_of_a_team() {
        let id = uuid::Uuid::nil().to_string().len();
        for kind in TEAM_KINDS {
            assert!(kind.len() < id, "{kind}");
        }
    }

    #[test]
    fn the_credentials_of_a_team_name_only_its_own_files() {
        let team = uuid::Uuid::now_v7();
        // As long as the names that infra/lib gives can be.
        let (bucket, kept) = ("h".repeat(50), "k".repeat(50));
        let policy = only_its_own(&bucket, &kept, team);
        let places = |n: usize| policy["Statement"][n]["Resource"].as_array().unwrap().iter().map(|p| p.as_str().unwrap()).collect::<Vec<_>>();
        assert_eq!(places(0).len(), 5);
        assert!(places(0).iter().all(|p| p.contains("answers") || p.contains("public") || p.contains("incoming")));
        assert!(!policy["Statement"][0]["Action"].to_string().contains("Put"));
        // As AWS reads them: `?` is any one letter, and `*` at the end is the rest.
        let fits = |place: &str, key: &str| {
            let (place, open) = place.strip_suffix('*').map_or((place, false), |p| (p, true));
            let (p, k): (Vec<char>, Vec<char>) = (place.chars().collect(), key.chars().collect());
            (k.len() == p.len() || open && k.len() > p.len()) && p.iter().zip(&k).all(|(p, k)| *p == '?' || p == k)
        };
        let other = uuid::Uuid::now_v7();
        let key = |kind: &str, of: uuid::Uuid| format!("arn:aws:s3:::{bucket}/{kind}/{of}/1.json");
        for kind in TEAM_KINDS.iter().filter(|k| ![KEPT, OUTBOX].contains(k)) {
            let only_read = ["answers", "public", "incoming"].iter().any(|end| kind.ends_with(end));
            assert_eq!(places(1).iter().any(|p| fits(p, &key(kind, team))), !only_read, "{kind}");
            for theirs in
                [key(kind, other), format!("arn:aws:s3:::{bucket}/{kind}/{other}/{team}/1.json"), format!("arn:aws:s3:::{bucket}/{kind}/{other}.json")]
            {
                assert!(!places(0).into_iter().chain(places(1)).any(|p| fits(p, &theirs)), "{theirs}");
            }
        }
        for place in places(0).into_iter().chain(places(1)) {
            assert!(place.contains(&format!("/{team}")) && place.starts_with(&format!("arn:aws:s3:::{bucket}/")), "{place}");
            assert_eq!(place.matches('*').count(), usize::from(place.ends_with("/*")), "{place}");
        }
        assert_eq!(policy["Statement"][2]["Resource"], format!("arn:aws:s3:::{kept}/kept/{team}/*"));
        assert!(!policy.to_string().contains("Bypass"));
        // What AWS accepts for a session policy.
        assert!(policy.to_string().len() < 2048);
    }
}
