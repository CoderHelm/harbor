use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use harbor::app::{App, Job, Work, openapi, router, router_with};
use harbor::developer::sample::Sample;
use harbor::directory::{Accounts, Directory, Keep, Question};
use harbor::files::Files;
use harbor::hosted::front::{self, Demo};
use harbor::hosted::{Limits, keeper};
use harbor::imports::{self, Counts};
use harbor::reader::outside::Outside;
use harbor::signin::Install;
use harbor::{auth, db, demo, export, seal};
use harbor_core::check::{self, Checked, Folder, Known, Severity};
use harbor_core::format;
use serde_json::json;

#[derive(Parser)]
#[command(name = "harbor", version, about = "Runs clubs: members, plans, billing and doors.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Store {
    /// The PostgreSQL database, such as postgres://harbor@localhost/harbor
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: String,
    /// Where uploaded and exported files are kept.
    #[arg(long, env = "HARBOR_FILES", default_value = "data/files")]
    files: PathBuf,
}

#[derive(Subcommand)]
enum Command {
    /// Run Harbor on this machine. Applies database changes first.
    Serve {
        #[command(flatten)]
        store: Store,
        #[arg(long, env = "HARBOR_LISTEN", default_value = "127.0.0.1:4600")]
        listen: String,
        /// Let webhooks reach private addresses, such as a program you are building on this machine.
        #[arg(long)]
        allow_private_webhooks: bool,
        /// Answer a club's website with invented classes, prices and bills. For building a website, never for a club.
        #[arg(long, conflicts_with = "demo")]
        sample_parts: bool,
        /// Run as a public demo: every visitor gets a copy of Tidewater, thrown away after three hours.
        /// Refused when the database holds a real club.
        #[arg(long)]
        demo: bool,
    },
    /// Apply database changes.
    Migrate {
        #[command(flatten)]
        store: Store,
    },
    /// Load Tidewater, an invented group of clubs, to look around with.
    Demo {
        #[command(flatten)]
        store: Store,
        /// Write the files here instead of loading them.
        #[arg(long)]
        write: Option<PathBuf>,
        /// About how many people to invent.
        #[arg(long, default_value_t = 1200)]
        people: usize,
        /// Add an invented club that is on its way here from another system.
        #[arg(long)]
        moving: bool,
        /// Put mistakes in the files, to see how they are reported.
        #[arg(long)]
        mistakes: bool,
    },
    /// Print a link that signs a staff member in once.
    SignInLink {
        #[command(flatten)]
        store: Store,
        email: String,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long, env = "HARBOR_URL", default_value = "http://127.0.0.1:4600")]
        url: String,
    },
    /// Make a key another program can use. It is shown once.
    ApiKey {
        #[command(flatten)]
        store: Store,
        name: String,
        /// One or more of people.read, people.write, imports.run, export.read, audit.read, billing.read, billing.write, billing.refund
        #[arg(required = true)]
        permissions: Vec<String>,
    },
    /// Move data in from another system.
    #[command(subcommand)]
    Import(Import),
    /// Read another system's database and hand what is there to Harbor. Reads only.
    Bring(Box<harbor::reader::bring::Bring>),
    /// Look at the tables of another system's database and write a first recipe for it.
    Recipe(Box<harbor::reader::bring::Look>),
    /// Write everything out to a new folder, in the import format.
    Export {
        #[command(flatten)]
        store: Store,
        folder: PathBuf,
    },
    /// Print the API description.
    Openapi,
    /// Look at the whole audit log for a row that was changed, added late or taken away.
    CheckAudit {
        #[command(flatten)]
        store: Store,
    },
    /// Remove old uploads, answers and sessions.
    Tidy {
        #[command(flatten)]
        store: Store,
    },
}

#[derive(Subcommand)]
enum Import {
    /// Print the format reference.
    Format,
    /// Write blank files with the right headings.
    Template { folder: PathBuf },
    /// Write invented exports of an old system, dated today, to try a whole move with.
    Example { folder: PathBuf },
    /// List every problem. Needs no database.
    Check { folder: PathBuf },
    /// Say what a load would do. Writes nothing.
    Preview {
        #[command(flatten)]
        store: Store,
        folder: PathBuf,
        /// Count records changed in Harbor since as replaced.
        #[arg(long)]
        overwrite: bool,
    },
    /// Load a folder or a zip.
    Run {
        #[command(flatten)]
        store: Store,
        folder: PathBuf,
        /// Replace records that were changed in Harbor since they were loaded.
        #[arg(long)]
        overwrite: bool,
    },
    /// Hand over an export of a system Harbor follows. It is checked and loaded within a minute.
    Deliver {
        #[command(flatten)]
        store: Store,
        folder: PathBuf,
        /// The short name of the system, as under Move data.
        #[arg(long)]
        source: String,
        /// The folder holds only what changed since the delivery before.
        #[arg(long)]
        changes: bool,
        /// When the export was made, such as 2030-01-15T14:00:00Z. Now when left out.
        #[arg(long)]
        taken_at: Option<chrono::DateTime<chrono::Utc>>,
    },
    /// Prove that Harbor holds what the folder says.
    Reconcile {
        #[command(flatten)]
        store: Store,
        folder: PathBuf,
    },
}

async fn open(store: &Store, work: Work) -> anyhow::Result<App> {
    let pool = db::connect(store.database_url.parse().context("DATABASE_URL is not a PostgreSQL address")?, 10).await?;
    // Secrets stay beside the files, and never among what can be downloaded.
    let directory = Directory::new(Keep::Folder(store.files.join("secrets")), Accounts::None, None, true)?;
    let reader = Outside::new(Keep::Folder(store.files.join("secrets/connections")), store.files.join("reading/work"), true);
    let sign_in = Install { links: true, ..Install::default() };
    Ok(App {
        sign_in: Arc::new(sign_in),
        directory: Some(Arc::new(directory)),
        reader: Some(Arc::new(reader)),
        ..App::new(pool, Files::Folder(store.files.clone()), work)
    })
}

fn main() -> anyhow::Result<()> {
    let logs = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("HARBOR_LOG").unwrap_or_else(|_| "info,sqlx=warn".into()))
        .with_writer(std::io::stderr);
    #[cfg(feature = "aws")]
    if std::env::var_os("AWS_LAMBDA_RUNTIME_API").is_some() {
        logs.json().without_time().init();
        return tokio::runtime::Runtime::new()?.block_on(harbor::aws::run());
    }
    logs.init();
    tokio::runtime::Runtime::new()?.block_on(run(Cli::parse().command))
}

async fn run(command: Command) -> anyhow::Result<()> {
    match command {
        Command::Serve { store, listen, allow_private_webhooks, sample_parts, demo } => {
            harbor::outside::ALLOW_PRIVATE.store(allow_private_webhooks, std::sync::atomic::Ordering::Relaxed);
            let app = open(&store, Work::Here).await?;
            db::migrate(&app.pool).await?;
            if demo {
                return serve_demo(app, &listen).await;
            }
            // Members' tokens are tied to an address. On a developer's machine it is this one, until staff save another.
            let here = format!("http://localhost:{}", listen.rsplit(':').next().unwrap_or("4600"));
            sqlx::query("UPDATE members.setting SET address = $1 WHERE address IS NULL").bind(here).execute(&app.pool).await?;
            // A load cut off by a stop carries on where it was.
            let left: Vec<(uuid::Uuid, String)> =
                sqlx::query_as("SELECT id, state FROM platform.import_batch WHERE state IN ('checking', 'loading')").fetch_all(&app.pool).await?;
            for (id, state) in left {
                app.start(if state == "loading" { Job::Load(id) } else { Job::Check(id) }).await?;
            }
            tokio::spawn(app.clone().keep_sending());
            let turns: Vec<uuid::Uuid> =
                sqlx::query_scalar("SELECT id FROM platform.move_turn WHERE state IN ('switching', 'returning')").fetch_all(&app.pool).await?;
            for id in turns {
                app.start(Job::Turn(id)).await?;
            }
            if let Some(reader) = &app.reader {
                reader.clean()?;
            }
            let follow = app.clone();
            tokio::spawn(async move {
                let mut every = tokio::time::interval(std::time::Duration::from_secs(60));
                loop {
                    every.tick().await;
                    if let Err(e) = follow.run(Job::Follow, None).await {
                        tracing::error!(error = %e, "looking for deliveries failed");
                    }
                }
            });
            harbor::billing::runs::carry_on(&app).await?;
            // A version published for a later day starts at midnight at its club, whether or not anybody is working then.
            let clock = app.clone();
            tokio::spawn(async move {
                loop {
                    clock.publish().await;
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                }
            });
            app.ask(uuid::Uuid::now_v7(), Question::Ready).await?;
            // Changes to memberships take effect soon after midnight in each club. A day that was missed is caught up.
            let clock = app.clone();
            tokio::spawn(async move {
                let mut every = tokio::time::interval(std::time::Duration::from_secs(600));
                loop {
                    every.tick().await;
                    if let Err(e) = clock.run(Job::Memberships, None).await {
                        tracing::error!(error = %e, "changes to memberships could not take effect");
                    }
                }
            });
            let increases: Vec<(uuid::Uuid,)> =
                sqlx::query_as("SELECT id FROM memberships.price_increase WHERE state = 'scheduling'").fetch_all(&app.pool).await?;
            for (id,) in increases {
                app.start(Job::PriceIncrease(id)).await?;
            }
            // Weekly patterns keep making their sessions for as long as Harbor runs.
            let keep = app.clone();
            tokio::spawn(async move {
                loop {
                    if let Err(e) = keep.start(Job::Schedule).await {
                        tracing::error!(error = %e, "the schedule could not be carried on");
                    }
                    if let Err(e) = keep.start(Job::Remind).await {
                        tracing::error!(error = %e, "nobody was reminded");
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                }
            });
            let listener = tokio::net::TcpListener::bind(&listen).await.with_context(|| format!("could not listen on {listen}"))?;
            tracing::info!("Harbor is running at http://{}", listener.local_addr()?);
            let service = if sample_parts { router_with(app, Arc::new(Sample::default())) } else { router(app) };
            axum::serve(listener, service.into_make_service_with_connect_info::<std::net::SocketAddr>())
                .with_graceful_shutdown(async { tokio::signal::ctrl_c().await.unwrap_or_default() })
                .await?;
        }
        Command::Migrate { store } => {
            db::migrate(&open(&store, Work::Caller).await?.pool).await?;
            println!("The database is up to date.");
        }
        Command::Demo { store, write, people, moving, mistakes } => {
            if let Some(path) = write {
                write_folder(&path, &demo::tidewater(people, mistakes, chrono::Utc::now().date_naive()))?;
                println!("Wrote the files to {}.", path.display());
                return Ok(());
            }
            let app = open(&store, Work::Caller).await?;
            db::migrate(&app.pool).await?;
            show_done(demo::fill(&app, people, mistakes).await?)?;
            if moving {
                harbor::moves::demo::fill(&app).await?;
            }
        }
        Command::SignInLink { store, email, name, url } => {
            if !email.contains('@') {
                bail!("{email} is not an email address");
            }
            let app = open(&store, Work::Caller).await?;
            db::migrate(&app.pool).await?;
            let name = if name.is_empty() { email.split('@').next().unwrap_or_default().to_string() } else { name };
            let (token, _) = auth::sign_in_link(&app.pool, &email, &name).await?;
            // After the #, so the code never reaches a server log.
            println!("Open this within 15 minutes. It works once.\n{}/sign-in#{token}", url.trim_end_matches('/'));
        }
        Command::ApiKey { store, name, permissions } => {
            let app = open(&store, Work::Caller).await?;
            println!("Keep this key somewhere safe. It is not shown again.\n{}", auth::create_key(&app.pool, &name, &permissions).await?);
        }
        Command::Import(import) => run_import(import).await?,
        Command::Bring(args) => {
            if !harbor::reader::bring::run(*args).await {
                std::process::exit(1);
            }
        }
        Command::Recipe(args) => {
            if !harbor::reader::bring::look(*args).await {
                std::process::exit(1);
            }
        }
        Command::Export { store, folder } => {
            let app = open(&store, Work::Caller).await?;
            let (files, rows) = export::folder(&app.pool).await?;
            write_folder(&folder, &files)?;
            println!("Wrote {rows} rows to {}.", folder.display());
        }
        Command::Openapi => println!("{}", serde_json::to_string_pretty(&openapi())?),
        Command::CheckAudit { store } => {
            let broken = seal::check_all(&open(&store, Work::Caller).await?).await?;
            for s in &broken {
                println!("Something between {} and {} is not as it was written.", s.since, s.until);
            }
            anyhow::ensure!(broken.is_empty(), "the audit log does not fit {} of its seals", broken.len());
            println!("The audit log fits all its seals.");
        }
        Command::Tidy { store } => open(&store, Work::Caller).await?.run(Job::Tidy, None).await?,
    }
    Ok(())
}

async fn serve_demo(app: App, listen: &str) -> anyhow::Result<()> {
    let limits = Limits::default();
    keeper::keep(&app, &limits, true).await?;
    let demo = Demo::new(app.clone(), limits.clone(), 4, 8);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            if let Err(e) = keeper::keep(&app, &limits, false).await {
                tracing::error!(error = %e, "the demo could not be kept in order");
            }
        }
    });
    let listener = tokio::net::TcpListener::bind(listen).await.with_context(|| format!("could not listen on {listen}"))?;
    tracing::info!("The demo is running at http://{}", listener.local_addr()?);
    let service = front::router(demo).into_make_service_with_connect_info::<std::net::SocketAddr>();
    axum::serve(listener, service).with_graceful_shutdown(async { tokio::signal::ctrl_c().await.unwrap_or_default() }).await?;
    Ok(())
}

async fn run_import(import: Import) -> anyhow::Result<()> {
    match import {
        Import::Format => print!("{}", format::reference()),
        Import::Template { folder } => {
            write_folder(&folder, &imports::blank())?;
            println!("Wrote blank files to {}.", folder.display());
        }
        Import::Example { folder } => {
            write_folder(&folder, &harbor_core::moving::example(chrono::Local::now().date_naive()))?;
            println!("Wrote the exports of an invented club to {}.", folder.display());
        }
        Import::Check { folder } => {
            let (files, told) = imports::read_own(&folder)?;
            let checked = check::check(&files, &Known::new())?;
            show_problems(&checked, &told);
            println!("{:<20}{:>10}{:>10}{:>10}{:>10}", "File", "Rows", "Good", "Refused", "Warnings");
            for f in checked.summary() {
                println!("{:<20}{:>10}{:>10}{:>10}{:>10}", f.file, f.rows, f.accepted, f.refused, f.warnings);
            }
            if checked.refused() > 0 {
                bail!("{} rows would be refused", checked.refused());
            }
        }
        Import::Preview { store, folder, overwrite } => {
            let app = open(&store, Work::Caller).await?;
            let (files, told) = imports::read_own(&folder)?;
            let (checked, counts) = imports::preview_folder(&app, &files, overwrite).await?;
            show_problems(&checked, &told);
            show_counts(&counts);
        }
        Import::Run { store, folder, overwrite } => {
            let app = open(&store, Work::Caller).await?;
            db::migrate(&app.pool).await?;
            let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "folder".into());
            load(&app, &imports::read_folder(&folder)?, &name, overwrite).await?;
        }
        Import::Deliver { store, folder, source, changes, taken_at } => {
            let app = open(&store, Work::Caller).await?;
            let taken_at = taken_at.unwrap_or_else(chrono::Utc::now);
            let name = harbor::moves::feeds::put(&app, &source, &imports::read_folder(&folder)?, !changes, taken_at).await?;
            println!("Delivered as {name}. Move data shows what became of it.");
        }
        Import::Reconcile { store, folder } => {
            let app = open(&store, Work::Caller).await?;
            show_proof(&imports::reconcile_folder(&app, &imports::read_own(&folder)?.0).await?)?;
        }
    }
    Ok(())
}

async fn load(app: &App, folder: &Folder, name: &str, overwrite: bool) -> anyhow::Result<()> {
    let actor = json!({ "kind": "command", "name": "Command line" });
    show_done(imports::run_folder(app, folder, name, overwrite, &actor).await?)
}

fn show_done(done: imports::Import) -> anyhow::Result<()> {
    if let Some(why) = done.failure {
        bail!(why);
    }
    show_counts(&done.counts);
    match done.reconcile {
        Some(proof) => show_proof(&proof),
        None => bail!("the load did not finish"),
    }
}

fn show_problems(checked: &Checked, told: &[String]) {
    const SHOWN: usize = 200;
    for p in checked.problems.iter().take(SHOWN) {
        let place = p.line.map(|l| format!(" line {l}")).unwrap_or_default();
        let how = if p.severity == Severity::Refused { "refused" } else { "warning" };
        println!("{}{place}: {how}: {}", p.file, p.message);
    }
    if checked.problems.len() > SHOWN {
        println!("and {} more", checked.problems.len() - SHOWN);
    }
    for why in told.iter().take(SHOWN) {
        println!("{why}");
    }
    if told.len() > SHOWN {
        println!("and {} more", told.len() - SHOWN);
    }
}

fn show_counts(counts: &[Counts]) {
    println!("{:<20}{:>9}{:>9}{:>9}{:>9}{:>9}{:>9}{:>9}", "File", "Rows", "New", "Changed", "Same", "Kept", "Refused", "Missing");
    for c in counts {
        println!("{:<20}{:>9}{:>9}{:>9}{:>9}{:>9}{:>9}{:>9}", c.file, c.rows, c.created, c.updated, c.same, c.kept, c.refused, c.missing);
    }
}

fn show_proof(proof: &imports::Reconcile) -> anyhow::Result<()> {
    for f in proof.files.iter().filter(|f| f.unaccounted > 0) {
        println!("{}: {} rows are neither loaded nor refused.", f.file, f.unaccounted);
    }
    for m in &proof.money {
        let write = |n| harbor_core::money::format(n, &m.currency);
        let agrees = if m.files_minor == m.harbor_minor { "agrees" } else { "DIFFERS" };
        let whose = m.payer.as_ref().unwrap_or(&m.club);
        println!("{:<18}{whose:<24}files {:>14}  Harbor {:>14} {}  {agrees}", m.file, write(m.files_minor), write(m.harbor_minor), m.currency);
    }
    if !proof.agrees {
        bail!("Harbor does not agree with the files");
    }
    println!("Every row is accounted for and all money agrees.");
    Ok(())
}

/// Writes into a new or empty folder only, so nothing is ever overwritten.
fn write_folder(path: &std::path::Path, folder: &Folder) -> anyhow::Result<()> {
    std::fs::create_dir_all(path)?;
    if std::fs::read_dir(path)?.next().is_some() {
        bail!("{} is not empty. Choose a new folder.", path.display());
    }
    for (name, bytes) in folder {
        let to = path.join(name);
        std::fs::create_dir_all(to.parent().unwrap_or(path))?;
        std::fs::write(to, bytes)?;
    }
    Ok(())
}
