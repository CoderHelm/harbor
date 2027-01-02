use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use harbor::address::Address;
use harbor::app::{App, Job, Work, openapi, router, router_with};
use harbor::asking::{Asking, ENDS_WITHIN};
use harbor::billing::put_back::{Home, right_folder};
use harbor::developer::sample::Sample;
use harbor::directory::{Accounts, Directory, Keep, Question};
use harbor::files::Files;
use harbor::hosted::front::{self, Demo};
use harbor::hosted::teams::address::Base;
use harbor::hosted::teams::front::Hostname;
use harbor::hosted::teams::operator::Ask;
use harbor::hosted::teams::{self, Login, Parts, Teams};
use harbor::hosted::{Limits, keeper};
use harbor::imports::{self, Counts};
use harbor::reader::outside::Outside;
use harbor::signin::Install;
use harbor::{auth, db, demo, export, seal};
use harbor_core::check::{self, Checked, Folder, Known, Severity};
use harbor_core::format;
use harbor_core::shares::billed;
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
        /// The address people open Harbor at, such as https://harbor.example.com. Links are built from it.
        #[arg(long, env = "HARBOR_URL")]
        url: Option<String>,
        /// Run as a public demo: every visitor gets a copy of Tidewater, thrown away after three hours.
        /// Refused when the database holds a real club.
        #[arg(long)]
        demo: bool,
        /// Give the clubs of the demo half a year of billing. Making them takes some minutes longer.
        #[arg(long, requires = "demo")]
        past: bool,
        /// Hold many teams, each with a database of its own, below this address: teams.localhost:4600.
        #[arg(long, value_name = "ADDRESS", conflicts_with = "demo")]
        teams: Option<String>,
        /// Let anybody make a team, who agrees to the terms at this address.
        #[arg(long, value_name = "TERMS", requires = "teams")]
        sign_up: Option<String>,
    },
    /// Look after a server that holds many teams. Never shows what is in one.
    Teams {
        #[command(flatten)]
        store: Store,
        #[arg(long, value_name = "ADDRESS", default_value = "teams.localhost:4600")]
        base: String,
        #[command(subcommand)]
        what: OfTeams,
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
        /// About how many people to invent. 1,200 unless you say otherwise, and a million with `--large`.
        #[arg(long)]
        people: Option<usize>,
        /// Fill an empty database with 250 clubs instead, to see how Harbor does at that size.
        #[arg(long, conflicts_with_all = ["write", "moving", "mistakes"])]
        large: bool,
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
    /// Make a key another program can use. It is shown once. One that can change something or see something sensitive works for a year.
    ApiKey {
        #[command(flatten)]
        store: Store,
        name: String,
        /// One or more of people.read, people.write, imports.run, export.read, audit.read, accounts.read, billing.read, billing.write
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
    /// Say that the database and the files were put back to an earlier state. Run it before Harbor starts again.
    Restored {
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
enum OfTeams {
    /// Which teams there are, their version, size and last use.
    List,
    /// Let nobody into a team any more. Nothing is thrown away.
    Close { team: String, by: String },
    /// Open a closed team again.
    Open { team: String, by: String },
    /// A link into a team that lets support in now.
    Help { team: String, by: String },
    /// Let somebody make a team while sign up is closed.
    Invite { email: String, by: String },
    /// The copies of a team, and the restores there were.
    Copies { team: String },
    /// Put one team back as it was. The others are not touched.
    Restore {
        team: String,
        by: String,
        /// The id of a copy, `before` to take back the last restore, or the address of a server AWS brought back.
        from: String,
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
        /// When the export was made, such as 2030-01-15T14:00:00Z. Leave it out when you do not know.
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

/// Reads other systems. `local` lets it reach a database on this machine or in its network.
fn reader_of(store: &Store, local: bool) -> Outside {
    Outside::new(Keep::Folder(store.files.join("secrets/connections")), store.files.join("reading/work"), local)
}

async fn open(store: &Store, work: Work) -> anyhow::Result<App> {
    let pool = db::connect(store.database_url.parse().context("DATABASE_URL is not a PostgreSQL address")?, 10).await?;
    // Secrets stay beside the files, and never among what can be downloaded.
    let directory = Directory::new(Keep::Folder(store.files.join("secrets")), Accounts::None, None, true)?;
    let sign_in = Install { links: true, ..Install::default() };
    let home = Home::from_env();
    // Only a server works here. Whoever types a command may have named another folder by mistake.
    let home = if matches!(work, Work::Here) { home } else { home.typed() };
    Ok(App {
        sign_in: Arc::new(sign_in),
        directory: Some(Arc::new(directory)),
        reader: Some(Arc::new(reader_of(store, true))),
        home: Arc::new(home),
        ..App::new(pool, Files::Folder(store.files.clone()), work)
    })
}

/// What every thread gets, the same as in the tests: .cargo/config.toml. The longest calls, such
/// as an answer about a payment that settles a debt, need more than the usual 2 MB in a debug build.
const STACK: usize = 8 * 1024 * 1024;

fn main() -> anyhow::Result<()> {
    std::thread::Builder::new().stack_size(STACK).spawn(start)?.join().map_err(|_| anyhow::anyhow!("Harbor stopped because of a fault"))?
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(STACK).build()
}

fn start() -> anyhow::Result<()> {
    let logs = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("HARBOR_LOG").unwrap_or_else(|_| "info,sqlx=warn".into()))
        .with_writer(std::io::stderr);
    if let Some(folder) = std::env::var_os("HARBOR_CONNECTORS") {
        harbor::connectors::add_from(folder.as_ref())?;
    }
    #[cfg(feature = "aws")]
    if std::env::var_os("AWS_LAMBDA_RUNTIME_API").is_some() {
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        let count =
            std::env::var("HARBOR_ALARMS").ok().filter(|name| !name.is_empty()).map(|install| harbor::watch::Count { install, say: |line| println!("{line}") });
        logs.json().without_time().finish().with(count).init();
        return runtime()?.block_on(harbor::aws::run());
    }
    logs.init();
    runtime()?.block_on(run(Cli::parse().command))
}

async fn run(command: Command) -> anyhow::Result<()> {
    match command {
        Command::Serve { store, listen, allow_private_webhooks, sample_parts, url, demo, past, teams, sign_up } => {
            harbor::outside::ALLOW_PRIVATE.store(allow_private_webhooks, std::sync::atomic::Ordering::Relaxed);
            let mut app = open(&store, Work::Here).await?;
            app.address = url.map(|u| Arc::from(u.trim_end_matches('/'))).filter(|u: &Arc<str>| !u.is_empty());
            db::migrate(&app.pool).await?;
            harbor::messages::setup::note_address(&app).await?;
            if demo {
                return serve_demo(app, &listen, past).await;
            }
            if let Some(base) = teams {
                return serve_teams(app, &store, &base, sign_up, &listen).await;
            }
            // Members' tokens are tied to an address. On a developer's machine it is this one, until staff save another.
            let here = format!("http://localhost:{}", listen.rsplit(':').next().unwrap_or("4600"));
            sqlx::query("UPDATE members.setting SET address = $1 WHERE address IS NULL").bind(here).execute(&app.pool).await?;
            // A load cut off by a stop carries on where it was.
            harbor::imports::take_up(&app, std::time::Duration::ZERO).await?;
            harbor::moves::again::take_up(&app, true).await?;
            tokio::spawn(app.clone().keep_sending());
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
            harbor::jobs::take_up(&app, true).await?;
            app.start(Job::Schedule).await?;
            app.start(Job::Remind).await?;
            let keep = app.clone();
            tokio::spawn(async move { keep.every_hour().await });
            let listener = tokio::net::TcpListener::bind(&listen).await.with_context(|| format!("could not listen on {listen}"))?;
            tracing::info!("Harbor is running at http://{}", listener.local_addr()?);
            let asking = app.asking.clone();
            let service = if sample_parts { router_with(app, Arc::new(Sample::default())) } else { router(app) };
            axum::serve(listener, service.into_make_service_with_connect_info::<std::net::SocketAddr>()).with_graceful_shutdown(told_to_stop()).await?;
            end(asking).await;
        }
        Command::Teams { store, base, what } => {
            let ask = match what {
                OfTeams::List => Ask::List,
                OfTeams::Close { team, by } => Ask::Close { team, by },
                OfTeams::Open { team, by } => Ask::Open { team, by },
                OfTeams::Help { team, by } => Ask::Help { team, by },
                OfTeams::Invite { email, by } => Ask::Invite { email, by },
                OfTeams::Copies { team } => Ask::Copies { team },
                OfTeams::Restore { team, by, from } => Ask::Restore { team, by, from },
            };
            let told = teams_of(open(&store, Work::Caller).await?, &store, &base, None)?.operate(ask).await?;
            println!("{}", serde_json::to_string_pretty(&told)?);
        }
        Command::Migrate { store } => {
            db::migrate(&open(&store, Work::Caller).await?.pool).await?;
            println!("The database is up to date.");
        }
        Command::Demo { store, people, large: true, .. } => {
            let app = open(&store, Work::Caller).await?;
            db::migrate(&app.pool).await?;
            println!("This takes about 20 minutes for a million people, and 6 GB.");
            right_folder(&app).await?;
            demo::large(&app.pool, people.unwrap_or(1_000_000)).await?;
            println!("Done. staff1@tidewater.example.com may do everything: harbor sign-in-link staff1@tidewater.example.com");
        }
        Command::Demo { store, write, people, moving, mistakes, large: false } => {
            let people = people.unwrap_or(1_200);
            if let Some(path) = write {
                write_folder(&path, &demo::tidewater_now(people, mistakes))?;
                println!("Wrote the files to {}.", path.display());
                return Ok(());
            }
            let app = open(&store, Work::Caller).await?;
            db::migrate(&app.pool).await?;
            right_folder(&app).await?;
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
        Command::Restored { store } => {
            let app = open(&store, Work::Caller).await?;
            db::migrate(&app.pool).await?;
            let new = harbor::billing::put_back::restored(&app).await?;
            println!(
                "{}",
                if new {
                    "Harbor charges nobody by itself until somebody has compared the payments and resumes under Billing."
                } else {
                    "That was said already. Harbor charges nobody by itself until somebody resumes under Billing."
                }
            );
        }
        Command::Tidy { store } => {
            let app = open(&store, Work::Caller).await?;
            right_folder(&app).await?;
            app.run(Job::Tidy, None).await?;
        }
    }
    Ok(())
}

/// Somebody presses Ctrl and C, or whatever looks after this program ends it.
async fn told_to_stop() {
    let pressed = async { tokio::signal::ctrl_c().await.unwrap_or_default() };
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut ends) = signal(SignalKind::terminate()) {
            return tokio::select! {
                () = pressed => (),
                _ = ends.recv() => (),
            };
        }
    }
    pressed.await;
}

/// Waits for what payment providers still have to say, so that it is written down before the program ends. What is cut off
/// here is asked about by the hourly work, which a server without teams does not start by itself. Whoever says stop once more does
/// not wait.
async fn end(asking: Asking) {
    if asking.open() > 0 {
        tracing::info!("Harbor waits for {} answers of payment providers, for {} seconds at most.", asking.open(), ENDS_WITHIN.as_secs());
    }
    tokio::select! {
        left = asking.end(ENDS_WITHIN) => if left > 0 {
            tracing::warn!(left, "stopped before a payment provider had answered. The next hourly work asks what became of it.");
        },
        () = told_to_stop() => (),
    }
}

async fn serve_demo(app: App, listen: &str, past: bool) -> anyhow::Result<()> {
    let limits = Limits { past, ..Limits::default() };
    keeper::keep(&app, &limits, true).await?;
    let asking = app.asking.clone();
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
    axum::serve(listener, service).with_graceful_shutdown(told_to_stop()).await?;
    end(asking).await;
    Ok(())
}

fn teams_of(mut app: App, store: &Store, base: &str, terms: Option<String>) -> anyhow::Result<Arc<Teams>> {
    // Whoever makes a team may not reach what is on this machine or in its network.
    app.reader = Some(Arc::new(reader_of(store, false)));
    // What the passwords of the teams' database users are worked out from. Only this server can read it.
    let (folder, kept) = (store.files.join("secrets"), store.files.join("secrets/team-logins"));
    if !kept.exists() {
        std::fs::create_dir_all(&folder)?;
        let mut how = std::fs::OpenOptions::new();
        how.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
        std::io::Write::write_all(&mut how.open(&kept)?, auth::secret().as_bytes())?;
    }
    let login = Login::Secret(std::fs::read_to_string(&kept)?);
    let directory = app.directory.clone();
    let files_of = teams::one_store(app.files.clone());
    Ok(Teams::new(Parts {
        main: app,
        base: Base::new(base)?,
        login,
        files_of,
        directory,
        connections: 4,
        most: 20,
        other_server: None,
        jobs: true,
        sign_up: terms.is_some(),
        terms,
    }))
}

async fn serve_teams(app: App, store: &Store, base: &str, terms: Option<String>, listen: &str) -> anyhow::Result<()> {
    reader_of(store, false).clean()?;
    let asking = app.asking.clone();
    let teams = teams_of(app, store, base, terms)?;
    teams.update_all(&db::MIGRATIONS, None, true).await?;
    teams.keep().await?;
    let keeper = teams.clone();
    tokio::spawn(async move {
        let mut tidied: Option<std::time::Instant> = None;
        loop {
            let done = async {
                keeper.keep().await?;
                keeper.copy_all(None).await?;
                if tidied.is_none_or(|t| t.elapsed().as_secs() >= 3600) {
                    tidied = Some(std::time::Instant::now());
                    keeper.tidy_all().await?;
                }
                anyhow::Ok(())
            };
            if let Err(e) = done.await {
                tracing::error!(error = %format!("{e:#}"), "the teams could not be looked after");
            }
            keeper.asked().await;
        }
    });
    let listener = tokio::net::TcpListener::bind(listen).await.with_context(|| format!("could not listen on {listen}"))?;
    tracing::info!("Teams come in at {}. Emails are written to {}.", teams.base().front(), store.files.join("mail").display());
    let routes = teams::front::router(teams).layer(axum::middleware::from_fn(
        |axum::extract::ConnectInfo(from): axum::extract::ConnectInfo<std::net::SocketAddr>,
         mut request: axum::extract::Request,
         next: axum::middleware::Next| async move {
            let host = request.headers().get("host").and_then(|h| h.to_str().ok()).unwrap_or_default().to_string();
            request.extensions_mut().insert(Hostname(host));
            request.extensions_mut().insert(Address::at(from.ip()));
            next.run(request).await
        },
    ));
    let service = routes.into_make_service_with_connect_info::<std::net::SocketAddr>();
    axum::serve(listener, service).with_graceful_shutdown(told_to_stop()).await?;
    end(asking).await;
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
            let mut known = Known::new();
            billed::made_on(&mut known, chrono::Local::now().date_naive());
            let checked = check::check(&files, &known)?;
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
            right_folder(&app).await?;
            let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "folder".into());
            load(&app, &imports::read_folder(&folder)?, &name, overwrite).await?;
        }
        Import::Deliver { store, folder, source, changes, taken_at } => {
            let app = open(&store, Work::Caller).await?;
            right_folder(&app).await?;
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
    if proof.files.iter().any(|f| f.refused > 0) {
        println!("Every row that came in is accounted for, and its money agrees. The refused rows are in no sum.");
    } else {
        println!("Every row is accounted for and all money agrees.");
    }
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
