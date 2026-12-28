//! Makes, updates and throws away the databases of teams. Runs as their owner, apart from the
//! programs that answer requests, which can do none of it.

use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, bail};
use sqlx::migrate::Migrator;
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, PgPool};
use uuid::Uuid;

use super::{Login, Teams, allowance, jobs, newest};
use crate::app::{Job, Work};
use crate::db;
use crate::error::Result;

/// Databases kept ready, so that nobody waits for one to be made.
const READY: i64 = 3;

impl Teams {
    /// Asks for everything to be looked after now, and not in a minute.
    pub(crate) async fn ask_keeper(self: &Arc<Self>) -> Result<()> {
        match self.parts.main.work {
            Work::Caller => {}
            Work::Queue => self.parts.main.files.put(&format!("hosted/{}.json", Uuid::now_v7()), b"{}".to_vec()).await?,
            // The one that runs beside the server.
            Work::Here => self.asked.notify_one(),
        }
        Ok(())
    }

    /// Waits until somebody asks, for a minute at most.
    pub async fn asked(&self) {
        tokio::time::timeout(std::time::Duration::from_secs(60), self.asked.notified()).await.ok();
    }

    /// Looks after everything once. Safe to stop anywhere and to run again.
    pub async fn keep(self: &Arc<Self>) -> anyhow::Result<()> {
        let mut lock = self.main().acquire().await?.detach();
        // Held by this connection, so a stop frees it. Whoever is at it already does this too.
        let (mine,): (bool,) = sqlx::query_as("SELECT pg_try_advisory_lock($1)").bind(db::lock_key("team keeper")).fetch_one(&mut lock).await?;
        if !mine {
            return Ok(lock.close().await?);
        }
        let kept = Box::pin(self.keep_held()).await;
        let free = db::let_go(lock, db::lock_key("team keeper")).await;
        kept?;
        Ok(free?)
    }

    async fn keep_held(self: &Arc<Self>) -> anyhow::Result<()> {
        closed_to_others(self.main()).await?;
        // Nobody else is making one now, so one still being made was cut off.
        sqlx::query("UPDATE platform.team_database SET state = 'ending' WHERE state = 'making' OR (state IN ('ready', 'template') AND version < $1)")
            .bind(newest())
            .execute(self.main())
            .await?;
        self.clear().await?;
        let template: Option<String> =
            sqlx::query_scalar("SELECT name FROM platform.team_database WHERE state = 'template'").fetch_optional(self.main()).await?;
        let template = match template {
            Some(name) => name,
            None => self.template().await?,
        };
        loop {
            let (ready, waiting): (i64, i64) = sqlx::query_as(
                "SELECT (SELECT count(*) FROM platform.team_database WHERE state = 'ready'), (SELECT count(*) FROM platform.team WHERE state = 'making' AND database IS NULL)",
            )
            .fetch_one(self.main())
            .await?;
            if ready >= READY.max(waiting) {
                break;
            }
            self.make(&template).await?;
        }
        // A team that was made by the program before this one, while it was being replaced. What
        // failed in a release is left for the next one.
        Box::pin(self.update_all(&db::MIGRATIONS, None, false)).await.ok();
        let making: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM platform.team WHERE state = 'making' ORDER BY created_at LIMIT 50").fetch_all(self.main()).await?;
        for id in making {
            if let Err(e) = Box::pin(self.carry_on(id)).await {
                // One that cannot be made does not hold up the others.
                tracing::error!(team = %id, error = %e, "a team could not be carried on");
            }
        }
        Box::pin(self.end_what_is_over()).await?;
        jobs::wake(&self.parts.main).await?;
        self.measure().await?;
        for sql in
            ["DELETE FROM platform.front_link WHERE created_at < now() - interval '1 day'", "DELETE FROM platform.front_session WHERE expires_at < now()"]
        {
            sqlx::query(sql).execute(self.main()).await?;
        }
        Ok(())
    }

    /// The main database's own connection options, for another database of the same owner.
    pub(super) fn owner(&self, name: &str) -> PgConnectOptions {
        self.main().connect_options().as_ref().clone().database(name)
    }

    /// Written down before the database is made, so one is never left behind unknown.
    pub(super) async fn begin_database(&self, state: &str) -> anyhow::Result<String> {
        // billing.is_of_a_team() in the database knows a team by this name, and refuses payment providers by it.
        let name = format!("harbor_team_{:016x}", rand::random::<u64>());
        sqlx::query("INSERT INTO platform.team_database (name, state) VALUES ($1, $2)").bind(&name).bind(state).execute(self.main()).await?;
        Ok(name)
    }

    /// The empty database every team begins with.
    async fn template(&self) -> anyhow::Result<String> {
        let name = self.begin_database("making").await?;
        sqlx::query(db::fixed(format!("CREATE DATABASE {name}"))).execute(self.main()).await?;
        let pool = db::connect(self.owner(&name), 1).await?;
        let filled = async {
            db::migrate(&pool).await?;
            sqlx::query("VACUUM (FREEZE, ANALYZE)").execute(&pool).await?;
            anyhow::Ok(())
        }
        .await;
        pool.close().await;
        filled?;
        // Nobody may be connected to a database while it is copied.
        sqlx::query(db::fixed(format!("ALTER DATABASE {name} WITH ALLOW_CONNECTIONS false"))).execute(self.main()).await?;
        sqlx::query("UPDATE platform.team_database SET state = 'template', version = $2 WHERE name = $1")
            .bind(&name)
            .bind(newest())
            .execute(self.main())
            .await?;
        Ok(name)
    }

    /// One more database, with a user of its own that can enter it and no other.
    async fn make(&self, template: &str) -> anyhow::Result<()> {
        let name = self.begin_database("making").await?;
        self.set_up(&name, Some(template)).await?;
        let pool = db::connect(self.owner(&name), 1).await?;
        let granted = db::grant_to(&pool, &name).await;
        pool.close().await;
        granted?;
        sqlx::query("UPDATE platform.team_database SET state = 'ready', version = $2 WHERE name = $1").bind(&name).bind(newest()).execute(self.main()).await?;
        Ok(())
    }

    /// The user and the database of this name, closed to everybody else.
    pub(super) async fn set_up(&self, name: &str, template: Option<&str>) -> anyhow::Result<()> {
        let allowance = allowance::at_first();
        let proof = match &self.parts.login {
            // Hex letters only, so it cannot end the quotes.
            Login::Secret(secret) => format!("PASSWORD '{}'", Login::password(secret, name)),
            Login::Pass(_) => String::new(),
        };
        let mut all = vec![
            format!("CREATE ROLE {name} LOGIN NOINHERIT CONNECTION LIMIT {} {proof}", allowance.connections),
            // To end its connections when the database is thrown away.
            format!("GRANT {name} TO CURRENT_USER"),
            format!("CREATE DATABASE {name}{}", template.map(|t| format!(" TEMPLATE {t}")).unwrap_or_default()),
            format!("REVOKE ALL ON DATABASE {name} FROM PUBLIC"),
            format!("GRANT CONNECT ON DATABASE {name} TO {name}"),
            format!("ALTER ROLE {name} IN DATABASE {name} SET statement_timeout = '{}s'", allowance.job_seconds),
            format!("ALTER ROLE {name} IN DATABASE {name} SET idle_in_transaction_session_timeout = '60s'"),
            format!("ALTER ROLE {name} IN DATABASE {name} SET lock_timeout = '20s'"),
        ];
        if matches!(self.parts.login, Login::Pass(_)) {
            all.insert(1, format!("GRANT rds_iam TO {name}"));
        }
        for sql in all {
            sqlx::query(db::fixed(sql)).execute(self.main()).await?;
        }
        Ok(())
    }

    /// Removes the database and the user of everything that has ended.
    async fn clear(&self) -> anyhow::Result<()> {
        let ended: Vec<String> =
            sqlx::query_scalar("SELECT name FROM platform.team_database WHERE state = 'ending' OR (state = 'kept' AND ends_at < now()) ORDER BY created_at")
                .fetch_all(self.main())
                .await?;
        for name in ended {
            // Anyone still connected is cut off.
            sqlx::query(db::fixed(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))).execute(self.main()).await?;
            sqlx::query(db::fixed(format!("DROP ROLE IF EXISTS {name}"))).execute(self.main()).await?;
            sqlx::query("DELETE FROM platform.team_database WHERE name = $1").bind(&name).execute(self.main()).await?;
        }
        Ok(())
    }

    /// Brings every team's database to the newest version, one after another. The first that fails
    /// stops it, and is as it was: each change is applied whole or not at all. Says whether all
    /// are done, or time ran out. `again` also tries those that failed before.
    pub async fn update_all(&self, changes: &Migrator, deadline: Option<Instant>, again: bool) -> anyhow::Result<bool> {
        let newest = changes.iter().count() as i64;
        loop {
            let next: Option<(String, String)> = sqlx::query_as(
                "SELECT d.name, t.address FROM platform.team_database d JOIN platform.team t ON t.database = d.name
                 WHERE d.state = 'taken' AND d.version < $1 AND ($2 OR d.problem IS NULL) ORDER BY d.created_at LIMIT 1",
            )
            .bind(newest)
            .bind(again)
            .fetch_optional(self.main())
            .await?;
            let Some((name, address)) = next else { return Ok(true) };
            if deadline.is_some_and(|d| Instant::now() > d) {
                return Ok(false);
            }
            let began = Instant::now();
            let done = async {
                let pool = db::connect(self.owner(&name), 1).await?;
                let done = db::update_team(changes, &pool, &name).await;
                pool.close().await;
                done
            }
            .await;
            if let Err(e) = done {
                let why = format!("{e:#}");
                sqlx::query("UPDATE platform.team_database SET problem = $2 WHERE name = $1").bind(&name).bind(&why).execute(self.main()).await?;
                tracing::error!(alarm = "team_update", team = address, error = why, "a team could not be updated");
                bail!("The team {address} could not be updated, so the release stops here: {why}");
            }
            sqlx::query("UPDATE platform.team_database SET version = $2, problem = NULL WHERE name = $1").bind(&name).bind(newest).execute(self.main()).await?;
            tracing::info!(team = address, milliseconds = began.elapsed().as_millis() as u64, "a team is updated");
        }
    }

    async fn measure(&self) -> anyhow::Result<()> {
        let old: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM platform.team_database WHERE state = 'taken' AND (measured_at IS NULL OR measured_at < now() - interval '1 day') ORDER BY measured_at NULLS FIRST LIMIT 100",
        )
        .fetch_all(self.main())
        .await?;
        for name in old {
            sqlx::query("UPDATE platform.team_database SET bytes = pg_database_size($1::name), measured_at = now() WHERE name = $1")
                .bind(name)
                .execute(self.main())
                .await?;
        }
        Ok(())
    }

    /// The hourly work, as one job for each team, so that one with a lot to do holds up nobody.
    pub async fn tidy_all(&self) -> anyhow::Result<()> {
        if let Err(e) = self.parts.main.files.clear_unfinished().await {
            tracing::error!(error = %e, "unfinished files could not be cleared away");
        }
        let open: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.team WHERE state = 'open' ORDER BY id").fetch_all(self.main()).await?;
        for id in open {
            // What goes wrong at one team is no reason to leave the others out.
            if let Err(e) = Box::pin(self.tidy(id)).await {
                tracing::error!(team = %id, error = %e, "the regular work of a team did not end");
            }
        }
        Ok(())
    }

    async fn tidy(&self, id: Uuid) -> anyhow::Result<()> {
        if self.parts.main.work == Work::Queue {
            self.parts.main.files.put(&jobs::place(id), serde_json::to_vec(&Job::Tidy)?).await?;
        } else if let Some(team) = self.open(id).await? {
            self.app(team).await?.run(Job::Tidy, None).await?;
        }
        Ok(())
    }
}

/// The user of a team cannot connect to the main database, not even to be told that it may read nothing.
async fn closed_to_others(main: &PgPool) -> anyhow::Result<()> {
    let open = async || sqlx::query_scalar::<_, bool>("SELECT has_database_privilege('public', current_database(), 'CONNECT')").fetch_one(main).await;
    if !open().await? {
        return Ok(());
    }
    sqlx::raw_sql(
        "DO $$ BEGIN
           EXECUTE format('REVOKE ALL ON DATABASE %I FROM PUBLIC', current_database());
           IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'harbor_app') THEN EXECUTE format('GRANT CONNECT ON DATABASE %I TO harbor_app', current_database()); END IF;
         END $$",
    )
    .execute(main)
    .await
    .context("the main database could not be closed to teams")?;
    if open().await? {
        bail!("the main database is open to everybody, so no team is made on this server");
    }
    Ok(())
}
