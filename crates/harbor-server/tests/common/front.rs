//! A club that works in Harbor while an invented system still decides.

use harbor::app::App;
use harbor::connected::{Link, link, wire};
use harbor::imports::run_folder;
use harbor_core::acting::faults::Fault;
use harbor_core::acting::pretend::{CODE, Person, System};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{Client, Reply, actor, folder, with_person};

pub struct Front {
    pub app: App,
    pub pool: PgPool,
    pub boss: Client,
    pub club: Uuid,
    pub ada: Uuid,
}

pub fn choice(areas: &[&str]) -> Value {
    json!({ "areas": areas, "doors": { "door_ms": 1200, "fresh_minutes": 10, "copy_hours": 48, "without_answer": "desk" } })
}

/// The club chose to let people in by the data in Harbor while the other system does not answer.
pub async fn by_the_data(f: &Front) {
    sqlx::query("UPDATE platform.connected SET without_answer = 'copy'").execute(&f.pool).await.unwrap();
}

/// Its files are loaded, the move has begun, and nothing is passed on yet.
pub async fn followed(pool: PgPool) -> Front {
    followed_with(pool, &[]).await
}

/// The same with more files in the export.
pub async fn followed_with(pool: PgPool, files: &[(&str, &str)]) -> Front {
    let _ = tracing_subscriber::fmt().with_test_writer().with_max_level(tracing::Level::ERROR).try_init();
    let app = super::app(pool.clone());
    let done = run_folder(&app, &folder(files), "export", false, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let boss = with_person(&app, &["imports.run", "desk.use", "people.read"]).await;
    sqlx::query("INSERT INTO platform.feed (id, source) VALUES (gen_random_uuid(), 'old') ON CONFLICT DO NOTHING").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO platform.app_connection (id, feed_id, connector) SELECT gen_random_uuid(), id, $1 FROM platform.feed WHERE source = 'old'")
        .bind(CODE)
        .execute(&pool)
        .await
        .unwrap();
    let id = |file: &'static str, key: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE source = 'old' AND file = $1 AND source_key = $2")
                .bind(file)
                .bind(key)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let (club, ada) = (id("clubs", "C1").await, id("people", "P1").await);
    // Without one the desk asks for it first, and few of these tests are about that.
    super::desk::has_photo(&pool, ada).await;
    let made = boss
        .send("POST", "/v1/moves", Some(json!({ "name": "Tidewater North", "club_id": club, "source": "old", "size": "small", "switch_on": super::day() + chrono::Days::new(20), "billing_day": 1, "lead": "Rosa" })))
        .await;
    assert_eq!(made.status, 201, "{}", made.body);
    Front { app, pool, boss, club, ada }
}

/// The same with these areas passed on to an invented system that knows Ada as `P1`.
pub async fn connected(pool: PgPool, areas: &[&str]) -> Front {
    let front = followed(pool).await;
    let saved = front.save(0, areas).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let mut system = System::default();
    system.people.insert("P1".into(), Person::default());
    front.faults(system, &[]).await;
    front
}

impl Front {
    /// From here on Harbor itself fails after a request was sent: it cannot write down what came of it.
    pub async fn fail_after_sending(&self) {
        sqlx::raw_sql(
            "CREATE FUNCTION platform.fails_now() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'the disk is full'; END $$;
             CREATE TRIGGER fails_now BEFORE UPDATE OF state ON platform.command FOR EACH ROW WHEN (OLD.state = 'sent') EXECUTE FUNCTION platform.fails_now();",
        )
        .execute(&self.pool)
        .await
        .unwrap();
    }
    pub async fn save(&self, version: i64, areas: &[&str]) -> Reply {
        let boss = Client { app: self.app.clone(), headers: self.boss.headers.clone() }.with("if-match", &format!("\"{version}\""));
        boss.send("PUT", &format!("/v1/clubs/{}/front", self.club), Some(choice(areas))).await
    }
    pub async fn faults(&self, system: System, faults: &[Fault]) {
        wire::pretend(&self.pool, self.club, system, faults).await.unwrap();
    }
    pub async fn system(&self) -> wire::Pretend {
        let sqlx::types::Json(system) =
            sqlx::query_scalar("SELECT pretend FROM platform.connected WHERE club_id = $1").bind(self.club).fetch_one(&self.pool).await.unwrap();
        system
    }
    pub async fn next(&self, faults: &[Fault]) {
        let system = self.system().await;
        self.faults(system.other, faults).await;
    }
    pub async fn link(&self) -> Link {
        link(&mut self.pool.acquire().await.unwrap(), self.club).await.unwrap().unwrap()
    }
    /// Makes everything that waits for a time happen now, as if this many seconds had passed.
    pub async fn pass(&self, seconds: i32) {
        // Harbor goes on working meanwhile, so this holds rows only, and never a table.
        let sql = format!(
            "SELECT 1 FROM platform.connected ORDER BY club_id FOR UPDATE;
             UPDATE platform.connected SET holding_until = holding_until - interval '{seconds} seconds';
             SET LOCAL session_replication_role = replica;
             UPDATE platform.command SET asked_at = asked_at - interval '{seconds} seconds', sent_at = sent_at - interval '{seconds} seconds', look_at = look_at - interval '{seconds} seconds';
             SET LOCAL session_replication_role = origin;
             UPDATE platform.connected SET pretend = jsonb_set(pretend, '{{waiting}}', (SELECT coalesce(jsonb_agg(jsonb_build_array(to_jsonb((w ->> 0)::timestamptz - interval '{seconds} seconds'), w -> 1)), '[]')
               FROM jsonb_array_elements(pretend -> 'waiting') w)) WHERE pretend IS NOT NULL;"
        );
        let mut tx = self.pool.begin().await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }
}

/// They hear that it is being checked and that they should wait, and never that nothing was done or that they should try again.
pub fn nobody_knows_yet(what: &str, reply: &super::Reply) {
    let words = reply.body["detail"].as_str().unwrap_or_default();
    assert_eq!((reply.status.as_u16(), reply.body["type"].as_str(), words), (503, Some("still_checking"), WAIT), "{what}: {}", reply.body);
}

const WAIT: &str = "We are checking whether this went through. Please do not do it again yet.";

/// Changes the copy, as an update from the other system does.
pub async fn follows(f: &Front, sql: &str) {
    let mut tx = f.pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *tx).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.replace("{ada}", &f.ada.to_string()).replace("{club}", &f.club.to_string()))).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

/// The copy says that Ada has a plan here as well.
pub async fn copied_plan(f: &Front) {
    follows(
        f,
        "INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ('20000000-0000-7000-8000-000000000001', 'Gold', 'monthly');
         INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ('50000000-0000-7000-8000-000000000001', '{ada}', '{club}', 'USD');
         INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on)
           VALUES ('60000000-0000-7000-8000-000000000001', '50000000-0000-7000-8000-000000000001', '20000000-0000-7000-8000-000000000001', '{club}', 'active', '2020-01-01');
         INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on)
           VALUES (gen_random_uuid(), '60000000-0000-7000-8000-000000000001', '{ada}', 'holder', '2020-01-01');",
    )
    .await;
}
