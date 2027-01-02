//! Makes and throws away the copies of the demo. Runs as the database's owner, apart from
//! the program that answers visitors, which can do neither.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::{Limits, ROLES, Staff};
use crate::app::{App, Work};
use crate::auth;
use crate::billing::demo::past::Made;
use crate::error::Result;
use crate::files::{Files, KINDS};
use crate::{db, demo, moves};

/// Kept as they are in every copy. The program in front refuses to change them, and this holds if it is ever mistaken.
const CLOSED: &str = "
CREATE FUNCTION platform.closed_in_the_demo() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION '% cannot be changed in the demo', TG_TABLE_NAME;
END $$;
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['role', 'role_grant', 'role_over', 'group_rule', 'group_over', 'region', 'club_region', 'sign_in_provider', 'sign_in_setting', 'sign_in_link', 'sign_in_attempt', 'staff_identity', 'api_key'] LOOP
    EXECUTE format('CREATE TRIGGER closed_in_the_demo BEFORE INSERT OR UPDATE OR DELETE ON platform.%I FOR EACH ROW EXECUTE FUNCTION platform.closed_in_the_demo()', t);
  END LOOP;
  -- Signing in writes down when somebody was last here.
  CREATE TRIGGER closed_in_the_demo BEFORE INSERT OR DELETE OR UPDATE OF name, email, disabled_at, invited_to ON platform.staff_user
    FOR EACH ROW EXECUTE FUNCTION platform.closed_in_the_demo();
  -- Nor may messages get another way out.
  FOREACH t IN ARRAY ARRAY['adapter', 'setup'] LOOP
    EXECUTE format('CREATE TRIGGER closed_in_the_demo BEFORE INSERT OR UPDATE OR DELETE ON messages.%I FOR EACH ROW EXECUTE FUNCTION platform.closed_in_the_demo()', t);
  END LOOP;
  -- Nor may another website, or a member, come in.
  FOREACH t IN ARRAY ARRAY['app', 'attempt', 'session', 'token', 'setting', 'provider', 'own_sign_in', 'passkey', 'password', 'identity', 'consent', 'visit'] LOOP
    EXECUTE format('CREATE TRIGGER closed_in_the_demo BEFORE INSERT OR UPDATE OR DELETE ON members.%I FOR EACH ROW EXECUTE FUNCTION platform.closed_in_the_demo()', t);
  END LOOP;
  -- Only the provider that takes no real money.
  CREATE TRIGGER closed_in_the_demo BEFORE INSERT OR UPDATE ON billing.provider_account
    FOR EACH ROW WHEN (NEW.provider <> 'demo') EXECUTE FUNCTION platform.closed_in_the_demo();
END $$;";

/// When there is something to do again.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Next {
    /// The first copy in use ends.
    pub ends_at: Option<DateTime<Utc>>,
    /// The day the invented data is for, at the club where it begins last.
    pub day: NaiveDate,
}

impl Next {
    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.day != demo::day_at(now) || self.ends_at.is_some_and(|t| t <= now)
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
    let free = db::let_go(lock, db::lock_key("demo keeper")).await;
    let kept = kept?;
    free?;
    Ok(kept)
}

async fn keep_held(main: &App, limits: &Limits, afresh: bool) -> Result<Next> {
    let first: bool = sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM platform.place)").fetch_one(&main.pool).await?;
    let day = demo::day_at(Utc::now()) - chrono::Days::new(u64::from(first));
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
    let began = std::time::Instant::now();
    let name = begin(&main.pool, day).await?;
    sqlx::query(db::fixed(format!("CREATE DATABASE {name}"))).execute(&main.pool).await?;
    let pool = db::connect(main.pool.connect_options().as_ref().clone().database(&name), 12).await?;
    if limits.past {
        Made::mark(&pool).await?;
    }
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
    tracing::info!(seconds = began.elapsed().as_secs(), "the invented data for the day is made");
    Ok(name)
}

async fn fill(main: &App, pool: &PgPool, files: Files, limits: &Limits) -> Result<Vec<Staff>> {
    db::migrate(pool).await?;
    db::grant(pool).await?;
    let app = App { pool: pool.clone(), files, work: Work::Caller, place: None, team: None, ..main.clone() };
    demo::fill(&app, limits.people, false).await?;
    // Last, because from then on nothing of this club is changed in Harbor.
    moves::demo::begin(&app, demo::NOT_MOVED, demo::SOURCE, demo::day_at(Utc::now())).await?;
    demo::only_invented(pool).await?;
    let staff = staff(&app).await?;
    // A visitor cannot open a locked screen again, so it does not lock while the copy lasts.
    sqlx::query("UPDATE platform.sign_in_setting SET idle_minutes = 240, first_admin_at = now()").execute(pool).await?;
    // The invented staff look as they would after signing in with a password.
    sqlx::query(
        "INSERT INTO platform.staff_identity (id, staff_user_id, issuer, subject, email, last_sign_in_at)
         SELECT gen_random_uuid(), id, 'demo', id::text, email, coalesce(last_sign_in_at, now()) FROM platform.staff_user u
         WHERE invited_to IS NULL AND EXISTS (SELECT 1 FROM platform.staff_role WHERE staff_user_id = u.id)",
    )
    .execute(pool)
    .await?;
    if limits.past {
        // From here on no day in it can be moved. If anything was wrong before this line, it is never used.
        Made::finish(pool).await?;
        // Moving days left room behind that every copy would carry.
        sqlx::query("VACUUM (FULL)").execute(pool).await?;
    }
    sqlx::raw_sql(CLOSED).execute(pool).await?;
    // Every copy starts with what the planner needs to know.
    sqlx::query("VACUUM (FREEZE, ANALYZE)").execute(pool).await?;
    Ok(staff)
}

/// Everybody a visitor can be. The first runs everything, and the others come with the invented clubs.
async fn staff(app: &App) -> Result<Vec<Staff>> {
    let mut db = app.pool.acquire().await?;
    let first = auth::ensure_staff(&mut db, ROLES[0].1, "Grace Lin").await?;
    auth::first_administrator(&mut db, first).await?;
    let mut out = Vec::new();
    for (role, email) in ROLES {
        let (id, name): (Uuid, String) = sqlx::query_as("SELECT id, name FROM platform.staff_user WHERE email = $1").bind(email).fetch_one(&mut *db).await?;
        out.push(Staff { id, name, role: (*role).into() });
    }
    Ok(out)
}
