//! Makes and throws away the copies of the demo. Runs as the database's owner, apart from
//! the program that answers visitors, which can do neither.

use axum::http::{HeaderMap, Method, header};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Connection, PgPool};

use super::{Limits, Staff};
use crate::app::{App, Work};
use crate::auth::{self, PERMISSIONS};
use crate::error::Result;
use crate::files::{Files, KINDS};
use crate::{db, demo};

/// The invented staff. A visitor is offered each whose role can do something different.
const STAFF: &[(&str, &str, &str)] = &[
    ("Grace Lin", "grace@example.com", "General manager"),
    ("Ines Dahl", "ines@example.com", "Membership office"),
    ("Theo Marchetti", "theo@example.com", "Front desk"),
];

/// When there is something to do again.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Next {
    /// The first copy in use ends.
    pub ends_at: Option<DateTime<Utc>>,
    /// The day the invented data is for.
    pub day: NaiveDate,
}

impl Next {
    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.day != now.date_naive() || self.ends_at.is_some_and(|t| t <= now)
    }
}

/// Throws away what has ended, makes today's data when the day has changed, and fills up the
/// spare copies. Safe to stop anywhere and to run again. `afresh` is for a new release: its
/// program may not fit the copies made before, so all of them go.
pub async fn keep(main: &App, limits: &Limits, afresh: bool) -> Result<Next> {
    demo::only_invented(&main.pool).await?;
    // One at a time. Held by this connection, so a stop frees it.
    let mut lock = main.pool.acquire().await?.detach();
    sqlx::query("SELECT pg_advisory_lock($1)").bind(db::lock_key("demo keeper")).execute(&mut lock).await?;
    let kept = keep_held(main, limits, afresh).await;
    lock.close().await?;
    kept
}

async fn keep_held(main: &App, limits: &Limits, afresh: bool) -> Result<Next> {
    let day = Utc::now().date_naive();
    // Nobody else is making one now, so one still being made was cut off.
    sqlx::query("UPDATE platform.place SET state = 'ending' WHERE $1 OR state = 'making' OR state = 'taken' AND ends_at <= now()")
        .bind(afresh)
        .execute(&main.pool)
        .await?;
    clear(main).await?;
    let current: Option<(String, NaiveDate)> =
        sqlx::query_as("SELECT name, made_on FROM platform.place WHERE state = 'template'").fetch_optional(&main.pool).await?;
    let template = match current {
        Some((name, made_on)) if made_on == day => name,
        _ => {
            let name = template(main, limits, day).await?;
            clear(main).await?;
            name
        }
    };
    loop {
        let (taken, spare): (i64, i64) =
            sqlx::query_as("SELECT count(*) FILTER (WHERE state = 'taken'), count(*) FILTER (WHERE state = 'spare') FROM platform.place")
                .fetch_one(&main.pool)
                .await?;
        if spare >= limits.ready.min(limits.copies - taken) {
            break;
        }
        let name = begin(&main.pool, day).await?;
        sqlx::query(db::fixed(format!("CREATE DATABASE {name} TEMPLATE {template}"))).execute(&main.pool).await?;
        sqlx::query("UPDATE platform.place SET state = 'spare', staff = (SELECT staff FROM platform.place WHERE name = $2) WHERE name = $1")
            .bind(&name)
            .bind(&template)
            .execute(&main.pool)
            .await?;
    }
    let (ends_at,): (Option<DateTime<Utc>>,) = sqlx::query_as("SELECT min(ends_at) FROM platform.place WHERE state = 'taken'").fetch_one(&main.pool).await?;
    Ok(Next { ends_at, day })
}

/// Written down before the database is made, so one is never left behind unknown.
async fn begin(pool: &PgPool, day: NaiveDate) -> Result<String> {
    let name = format!("harbor_demo_{:016x}", rand::random::<u64>());
    sqlx::query("INSERT INTO platform.place (name, state, made_on) VALUES ($1, 'making', $2)").bind(&name).bind(day).execute(pool).await?;
    Ok(name)
}

/// Removes the files and the database of everything that has ended.
async fn clear(main: &App) -> Result<()> {
    let ended: Vec<String> = sqlx::query_scalar("SELECT name FROM platform.place WHERE state = 'ending' ORDER BY created_at").fetch_all(&main.pool).await?;
    for name in ended {
        for kind in KINDS {
            main.files.remove_under(&format!("{kind}/{name}/")).await?;
        }
        // Anyone still connected is cut off.
        sqlx::query(db::fixed(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))).execute(&main.pool).await?;
        sqlx::query("DELETE FROM platform.place WHERE name = $1").bind(&name).execute(&main.pool).await?;
    }
    Ok(())
}

/// Makes the database all copies are made from, and puts it in place of the one before.
async fn template(main: &App, limits: &Limits, day: NaiveDate) -> Result<String> {
    let name = begin(&main.pool, day).await?;
    sqlx::query(db::fixed(format!("CREATE DATABASE {name}"))).execute(&main.pool).await?;
    let pool = db::connect(main.pool.connect_options().as_ref().clone().database(&name), 4).await?;
    let folder = std::env::temp_dir().join(&name);
    let filled = fill(main, &pool, Files::Folder(folder.clone()), limits).await;
    pool.close().await;
    tokio::fs::remove_dir_all(&folder).await.ok();
    let staff = filled?;
    // Nobody may be connected to a database while it is copied.
    sqlx::query(db::fixed(format!("ALTER DATABASE {name} WITH ALLOW_CONNECTIONS false"))).execute(&main.pool).await?;
    let mut tx = main.pool.begin().await?;
    sqlx::query("UPDATE platform.place SET state = 'ending' WHERE state IN ('template', 'spare')").execute(&mut *tx).await?;
    sqlx::query("UPDATE platform.place SET state = 'template', staff = $2 WHERE name = $1").bind(&name).bind(json!(staff)).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(name)
}

async fn fill(main: &App, pool: &PgPool, files: Files, limits: &Limits) -> Result<Vec<Staff>> {
    db::migrate(pool).await?;
    db::grant(pool).await?;
    let app = App { pool: pool.clone(), files, work: Work::Caller, place: None, ..main.clone() };
    demo::fill(&app, limits.people, false).await?;
    demo::only_invented(pool).await?;
    let staff = staff(&app).await?;
    // Every copy starts with what the planner needs to know.
    sqlx::query("VACUUM (FREEZE, ANALYZE)").execute(pool).await?;
    Ok(staff)
}

/// The invented staff worth offering: the first, and each whose role lets them do something else.
async fn staff(app: &App) -> Result<Vec<Staff>> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for (name, email, job) in STAFF {
        let id = auth::ensure_staff(&app.pool, email, name).await?;
        let reply = auth::start(app, id).await?;
        let mut headers = HeaderMap::new();
        if let Some(cookie) = reply.headers().get(header::SET_COOKIE) {
            headers.insert(header::COOKIE, cookie.clone());
        }
        let caller = auth::identify(app, &Method::GET, &headers).await?;
        let may: Vec<_> = PERMISSIONS.iter().map(|p| caller.clubs(p).ok()).collect();
        if !seen.contains(&may) {
            seen.push(may);
            out.push(Staff { id, name: (*name).into(), job: (*job).into() });
        }
    }
    sqlx::query("DELETE FROM platform.staff_session").execute(&app.pool).await?;
    Ok(out)
}
