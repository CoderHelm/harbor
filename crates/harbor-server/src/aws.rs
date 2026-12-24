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
use crate::billing::payments as billed;
use crate::billing::provider::Keys;
use crate::db;
use crate::directory::{Accounts, Directory, Keep, Kept};
use crate::error::Error;
use crate::events;
use crate::files::{Clients, Files, PAYMENTS, TEAM_KINDS};
use crate::hosted::front::{self, Address, Demo};
use crate::hosted::teams::address::Base;
use crate::hosted::teams::front::Hostname;
use crate::hosted::teams::operator::Ask;
use crate::hosted::teams::pools::Pools;
use crate::hosted::teams::{self, FilesOf, Login, OtherServer, Parts, Teams};
use crate::hosted::{Limits, keeper};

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
    let (config, bucket, role) = (database.config.clone(), var("HARBOR_BUCKET")?, var("HARBOR_TEAM_FILES")?);
    let files_of: FilesOf = Arc::new(move |team| {
        let (config, bucket, role) = (config.clone(), bucket.clone(), role.clone());
        Box::pin(async move { Ok(files_of(&config, &bucket, &role, team).await) })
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
    Ok(Teams::new(Parts {
        main,
        base,
        login,
        files_of,
        directory: None,
        connections,
        most,
        other_server: Some(other_server),
        jobs,
        sign_up,
        terms,
        payment_keys: None,
        try_payments: false,
    }))
}

/// The files of one team, with credentials that reach no others.
async fn files_of(config: &aws_config::SdkConfig, bucket: &str, role: &str, team: uuid::Uuid) -> Files {
    let client = async |policy: Value| {
        let provider =
            aws_config::sts::AssumeRoleProvider::builder(role).session_name(format!("team-{team}")).policy(policy.to_string()).configure(config).build().await;
        aws_sdk_s3::Client::from_conf(aws_sdk_s3::config::Builder::from(config).credentials_provider(provider).build())
    };
    // One policy has no room to name every place, so what is about payments has credentials of its own.
    let client = Clients { payments: client(only_its_payments(bucket, team)).await, rest: client(only_its_own(bucket, team)).await };
    Files::Bucket { client, bucket: bucket.into(), lists: false }
}

fn only_its_own(bucket: &str, team: uuid::Uuid) -> Value {
    let place = |kind: &str| match kind {
        "directory/public" => format!("arn:aws:s3:::{bucket}/{kind}/{team}.json"),
        _ => format!("arn:aws:s3:::{bucket}/{kind}/{team}/*"),
    };
    // The directory function writes the answers, and nobody else may answer for it. Each place stands here
    // once, because AWS takes no policy of more than 2,048 characters.
    let (answers, its): (Vec<&str>, Vec<&str>) =
        TEAM_KINDS.iter().copied().filter(|k| !k.starts_with(PAYMENTS)).partition(|k| matches!(*k, "directory/answers" | "directory/public"));
    let places = |kinds: Vec<&str>| kinds.into_iter().map(place).collect::<Vec<_>>();
    json!({ "Version": "2012-10-17", "Statement": [
        { "Effect": "Allow", "Action": ["s3:GetObject", "s3:DeleteObject"], "Resource": places(answers) },
        { "Effect": "Allow", "Action": ["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], "Resource": places(its) },
    ] })
}

/// The same for what is asked of its payment provider. Only the function that asks writes the answers, and that it is asking.
fn only_its_payments(bucket: &str, team: uuid::Uuid) -> Value {
    let places = |kinds: &[&str]| kinds.iter().map(|k| format!("arn:aws:s3:::{bucket}/{k}/{team}/*")).collect::<Vec<_>>();
    let (theirs, its): (Vec<&str>, Vec<&str>) =
        TEAM_KINDS.iter().copied().filter(|k| k.starts_with(PAYMENTS)).partition(|k| matches!(*k, "payments/answers" | "payments/asking"));
    let seen = ["asks", "answers", "asking", "stopped"].map(|kind| format!("payments/{kind}/{team}/*"));
    json!({ "Version": "2012-10-17", "Statement": [
        { "Effect": "Allow", "Action": ["s3:GetObject", "s3:DeleteObject"], "Resource": places(&theirs) },
        { "Effect": "Allow", "Action": ["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], "Resource": places(&its) },
        { "Effect": "Allow", "Action": "s3:ListBucket", "Resource": format!("arn:aws:s3:::{bucket}"), "Condition": { "StringLike": { "s3:prefix": seen } } },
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
        Ok(PgConnectOptions::new()
            .options([("idle_session_timeout", quiet)])
            .host(host)
            .username(user)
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
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config).into(), bucket: var("HARBOR_BUCKET")?, lists: true };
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
        may_call: Arc::new(var("HARBOR_MAY_CALL").unwrap_or_default().split_whitespace().map(Into::into).collect()),
        address: var("HARBOR_URL").ok().map(Into::into),
        place: None,
        team: None,
    })
}

async fn api() -> Result<(), lambda_http::Error> {
    let (database, app) = open(2).await?;
    let edge = var("HARBOR_EDGE_KEY")?;
    let routes = match base()? {
        Some(base) => teams::front::router(teams(&database, app, base, 2, 8, false)?),
        None if is_demo() => front::router(Demo::new(app, Limits::default(), 2, 2)),
        None => router(app),
    };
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
            let host = request.headers().get("x-harbor-host").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            request.extensions_mut().insert(Hostname(host));
            next.run(request).await
        }
    }));
    lambda_http::run(service).await
}

/// Runs the jobs whose files woke it, or what a clock asked for. The hourly clock names no job and means the tidy.
async fn worker() -> Result<(), lambda_runtime::Error> {
    let (database, app) = open(4).await?;
    let demo = is_demo().then(|| Demo::new(app.clone(), Limits::default(), 4, 1));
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
    lambda_runtime::run(service_fn(|event: LambdaEvent<Value>| async move {
        let time = event.context.deadline().duration_since(std::time::SystemTime::now()).unwrap_or_default().saturating_sub(RESERVE);
        let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let database = Database::open(config, 1).await?;
        db::migrate(&database.pool).await?;
        db::grant(&database.pool).await?;
        if is_demo() {
            // Refuses when there is a real club here, and with it the change that turned the demo on.
            let app =
                app_of(&database, Files::Bucket { client: aws_sdk_s3::Client::new(&database.config).into(), bucket: var("HARBOR_BUCKET")?, lists: true })?;
            let next = keeper::keep(&app, &Limits::default(), true).await.map_err(anyhow::Error::from)?;
            app.files.put(NEXT, serde_json::to_vec(&next)?).await?;
        }
        let mut more = false;
        if let Some(base) = base()? {
            let app =
                app_of(&database, Files::Bucket { client: aws_sdk_s3::Client::new(&database.config).into(), bucket: var("HARBOR_BUCKET")?, lists: true })?;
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
        let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config).into(), bucket: var("HARBOR_BUCKET")?, lists: true };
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
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config).into(), bucket: var("HARBOR_BUCKET")?, lists: true };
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
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config).into(), bucket: var("HARBOR_BUCKET")?, lists: true };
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

/// Asks payment providers what the bucket says to ask, and hands back what they said. Runs outside
/// the database's network, and is the only function that reads the providers' keys.
async fn payments() -> Result<(), lambda_runtime::Error> {
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let files = Files::Bucket { client: aws_sdk_s3::Client::new(&config).into(), bucket: var("HARBOR_BUCKET")?, lists: true };
    let (secrets, name) = (aws_sdk_secretsmanager::Client::new(&config), std::env::var("HARBOR_PAYMENT_SECRET").unwrap_or_default());
    let (files, secrets, name) = (&files, &secrets, &name);
    let of_teams = TeamSecrets {
        config: &config,
        role: std::env::var("HARBOR_TEAM_KEYS").ok().filter(|r| !r.is_empty()),
        name: std::env::var("HARBOR_TEAM_SECRETS").unwrap_or_default(),
    };
    let of_teams = &of_teams;
    lambda_runtime::run(service_fn(move |event: LambdaEvent<Value>| async move {
        let left = event.context.deadline().duration_since(std::time::SystemTime::now()).unwrap_or_default();
        let until = tokio::time::Instant::now() + left;
        for key in keys(&event.payload)? {
            // Read each time, so a changed key counts at once.
            let team = billed::team_of(&key)?;
            if let (Some(team), Some(account)) = (team, billed::to_forget(&key)) {
                of_teams.forget(team, account).await?;
                files.remove(&key).await?;
                continue;
            }
            let provider_keys: Option<Keys> = match team {
                Some(team) => match account_asked(files, &key).await? {
                    Some(account) => of_teams.keys(team, account).await?,
                    None => continue,
                },
                None => {
                    let secret = secrets.get_secret_value().secret_id(name).send().await?;
                    let mut all: std::collections::HashMap<String, Keys> = serde_json::from_str(secret.secret_string().unwrap_or("{}"))
                        .map_err(|_| anyhow::anyhow!("the secret with the payment keys is not in the shape the docs show"))?;
                    billed::name_of_keys(files, &key).await?.and_then(|name| all.remove(&name))
                }
            };
            billed::tell_until(files, provider_keys.as_ref(), &key, until).await?;
        }
        Ok::<_, lambda_runtime::Error>(json!({}))
    }))
    .await
}

/// The keys of teams: one secret for each provider account, `<name>/<team>/<provider account>`, read with
/// credentials that reach the secrets of that one team.
struct TeamSecrets<'a> {
    config: &'a aws_config::SdkConfig,
    role: Option<String>,
    name: String,
}

impl TeamSecrets<'_> {
    async fn client(&self, team: uuid::Uuid) -> anyhow::Result<aws_sdk_secretsmanager::Client> {
        let role = self.role.as_deref().context("this server holds one organization")?;
        let provider = aws_config::sts::AssumeRoleProvider::builder(role)
            .session_name(format!("team-{team}"))
            .policy(only_its_keys(&self.name, team).to_string())
            .configure(self.config)
            .build()
            .await;
        let config = aws_sdk_secretsmanager::config::Builder::from(self.config).credentials_provider(provider).build();
        Ok(aws_sdk_secretsmanager::Client::from_conf(config))
    }

    async fn keys(&self, team: uuid::Uuid, account: uuid::Uuid) -> anyhow::Result<Option<Keys>> {
        match self.client(team).await?.get_secret_value().secret_id(format!("{}/{team}/{account}", self.name)).send().await {
            Ok(secret) => Ok(Some(
                serde_json::from_str(secret.secret_string().unwrap_or("{}"))
                    .map_err(|_| anyhow::anyhow!("the keys of a team are not in the shape the docs show"))?,
            )),
            Err(e) if e.as_service_error().is_some_and(|s| s.is_resource_not_found_exception()) => Ok(None),
            Err(e) => Err(e).context("the keys of a team could not be read"),
        }
    }

    async fn forget(&self, team: uuid::Uuid, account: uuid::Uuid) -> anyhow::Result<()> {
        match self.client(team).await?.delete_secret().secret_id(format!("{}/{team}/{account}", self.name)).recovery_window_in_days(7).send().await {
            Ok(_) => Ok(()),
            Err(e) if e.as_service_error().is_some_and(|s| s.is_resource_not_found_exception()) => Ok(()),
            Err(e) => Err(e).context("the keys of a team could not be thrown away"),
        }
    }
}

fn only_its_keys(name: &str, team: uuid::Uuid) -> Value {
    json!({ "Version": "2012-10-17", "Statement": [
        { "Effect": "Allow", "Action": ["secretsmanager:GetSecretValue", "secretsmanager:DeleteSecret"], "Resource": format!("arn:aws:secretsmanager:*:*:secret:{name}/{team}/*") },
    ] })
}

async fn account_asked(files: &Files, key: &str) -> anyhow::Result<Option<uuid::Uuid>> {
    let Some(bytes) = files.get(key).await? else { return Ok(None) };
    Ok(Some(serde_json::from_slice::<crate::billing::provider::Ask>(&bytes)?.provider_account))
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

    #[test]
    fn the_credentials_of_a_team_name_only_its_own_files() {
        let team = uuid::Uuid::now_v7();
        // As long as the name of a bucket can be.
        let bucket = "h".repeat(63);
        let (rest, payments) = (only_its_own(&bucket, team), only_its_payments(&bucket, team));
        let places = |policy: &Value, n: usize| -> Vec<String> { serde_json::from_value(policy["Statement"][n]["Resource"].clone()).unwrap() };
        let kinds = |policy: &Value, n: usize| -> Vec<String> {
            let kind = |p: String| p.strip_prefix(&format!("arn:aws:s3:::{bucket}/")).unwrap().split(&format!("/{team}")).next().unwrap().to_string();
            places(policy, n).into_iter().map(kind).collect()
        };
        assert_eq!(kinds(&rest, 0), ["directory/answers", "directory/public"]);
        assert_eq!(kinds(&payments, 0), ["payments/answers", "payments/asking"]);
        assert_eq!(kinds(&payments, 1), ["payments/asks", "payments/begun", "payments/stopped"]);
        // Every kind is named, once, and none by a pattern.
        let mut all: Vec<String> = [(&rest, 0), (&rest, 1), (&payments, 0), (&payments, 1)].into_iter().flat_map(|(p, n)| kinds(p, n)).collect();
        all.sort();
        let mut known = TEAM_KINDS.to_vec();
        known.sort_unstable();
        assert_eq!(all, known);
        for policy in [&rest, &payments] {
            for place in places(policy, 0).into_iter().chain(places(policy, 1)) {
                assert_eq!(place.matches('*').count(), usize::from(place.ends_with(&format!("/{team}/*"))), "{place}");
            }
            assert!(!policy["Statement"][0]["Action"].to_string().contains("Put"));
            // What AWS accepts for a session policy.
            assert!(policy.to_string().len() < 2048);
        }
        let seen: Vec<String> = serde_json::from_value(payments["Statement"][2]["Condition"]["StringLike"]["s3:prefix"].clone()).unwrap();
        assert!(seen.len() == 4 && seen.iter().all(|p| p.starts_with("payments/") && p.ends_with(&format!("/{team}/*")) && p.matches('*').count() == 1));
        assert_eq!(rest["Statement"].as_array().unwrap().len(), 2, "only what is about payments is listed");
    }
}
