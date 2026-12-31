//! From another system's database to a done import: an invented club whose tables look nothing like Harbor's.
#![allow(clippy::unwrap_used)]

mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use common::{Browser, Client, app};
use harbor::app::{App, Job, Work, router};
use harbor::files::Files;
use rcgen::{CertifiedKey, generate_simple_self_signed};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::pki_types::PrivateKeyDer;
use tokio_rustls::rustls::{ServerConfig, crypto::aws_lc_rs};

const RECIPE: &str = include_str!("connect/desk.toml");

/// The password there, another one each time the tests run.
fn password() -> &'static str {
    static MADE: LazyLock<String> = LazyLock::new(made_up);
    &MADE
}

fn made_up() -> String {
    format!("boats-{}", uuid::Uuid::new_v4().simple())
}

/// The other system's server: the test database behind an encrypted door.
struct Desk {
    port: u16,
    certificate: String,
    /// The line is cut after this many bytes, when it is not zero.
    cut: Arc<AtomicUsize>,
}

async fn door(to: String, names: &[&str], encrypted: bool) -> Desk {
    let CertifiedKey { cert, signing_key } = generate_simple_self_signed(names.iter().map(|n| (*n).to_string()).collect::<Vec<_>>()).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::Pkcs8(signing_key.serialize_der().into()))
        .unwrap();
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let cut = Arc::new(AtomicUsize::new(0));
    let most = cut.clone();
    tokio::spawn(async move {
        loop {
            let (mut from, _) = listener.accept().await.unwrap();
            let (tls, to, most) = (tls.clone(), to.clone(), most.clone());
            tokio::spawn(async move {
                let mut asked = [0; 8];
                from.read_exact(&mut asked).await?;
                from.write_all(if encrypted { b"S" } else { b"N" }).await?;
                if !encrypted {
                    return Ok(());
                }
                let (mut ask, mut answer) = tokio::io::split(tls.accept(from).await?);
                let (mut db_out, mut db_in) = TcpStream::connect(to).await?.into_split();
                tokio::spawn(async move { tokio::io::copy(&mut ask, &mut db_in).await });
                let (mut sent, mut buffer) = (0, vec![0; 4096]);
                loop {
                    let n = db_out.read(&mut buffer).await?;
                    sent += n;
                    let most = most.load(Ordering::Relaxed);
                    if n == 0 || (most > 0 && sent > most) {
                        return answer.shutdown().await;
                    }
                    answer.write_all(&buffer[..n]).await?;
                }
            });
        }
    });
    Desk { port, certificate: cert.pem(), cut }
}

struct Place {
    app: App,
    /// Somebody who may run imports.
    staff: Client,
    source: String,
    pool: PgPool,
    desk: Desk,
    database: String,
    user: String,
    harbor: SocketAddr,
    key: String,
    dir: PathBuf,
}

async fn sql(pool: &PgPool, sql: String) {
    sqlx::raw_sql(AssertSqlSafe(sql)).execute(pool).await.unwrap();
}

async fn place(pool: PgPool) -> Place {
    sqlx::raw_sql(include_str!("connect/desk.sql")).execute(&pool).await.unwrap();
    let options = pool.connect_options();
    let database = options.get_database().unwrap().to_string();
    let user = format!("reader_{}", &harbor::auth::hash(&database)[..12]);
    sql(
        &pool,
        format!(
            "DROP ROLE IF EXISTS {user}; CREATE ROLE {user} LOGIN PASSWORD '{}'; GRANT USAGE ON SCHEMA frontdesk TO {user};
             GRANT SELECT ON frontdesk.refreshes, frontdesk.sites, frontdesk.folk, frontdesk.products, frontdesk.agreements, frontdesk.entries, frontdesk.firms, frontdesk.sharing TO {user}",
            password()
        ),
    )
    .await;
    let desk = door(format!("{}:{}", options.get_host(), options.get_port()), &["localhost"], true).await;
    beside(pool, "harbour-desk", RECIPE, desk, database, user).await
}

/// Harbor on one side, following a system that is already there on the other.
async fn beside(pool: PgPool, source: &str, recipe: &str, desk: Desk, database: String, user: String) -> Place {
    let app = app(pool.clone());
    let staff = common::someone(&app, &["imports.run"]).await;
    let feed = json!({ "every_minutes": 15, "full_every_days": 1, "shrink_percent": 20, "chosen": null, "stopped": false });
    assert_eq!(staff.send("PUT", &format!("/v1/feeds/{source}"), Some(feed)).await.status, 200);
    let made = staff.send("POST", &format!("/v1/feeds/{source}/key"), None).await;
    assert_eq!(made.status, 201);
    let key = made.body["key"].as_str().unwrap().to_string();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let harbor = listener.local_addr().unwrap();
    // The program asks again until its files are loaded, so this side does its own work.
    let served = router(App { work: Work::Here, ..app.clone() });
    tokio::spawn(async move { axum::serve(listener, served).await });
    let dir = tempfile::tempdir().unwrap().keep();
    std::fs::write(dir.join("recipe.toml"), recipe).unwrap();
    std::fs::write(dir.join("ca.pem"), &desk.certificate).unwrap();
    Place { app, staff, source: source.into(), pool, desk, database, user, harbor, key, dir }
}

impl Place {
    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_harbor"));
        c.arg("bring").env_clear().env("HARBOR_LOG", "trace").current_dir(&self.dir);
        for (name, value) in [
            ("HARBOR_RECIPE", "recipe.toml"),
            ("HARBOR_SOURCE_HOST", "localhost"),
            ("HARBOR_SOURCE_PORT", &self.desk.port.to_string()),
            ("HARBOR_SOURCE_DATABASE", &self.database),
            ("HARBOR_SOURCE_USER", &self.user),
            ("HARBOR_SOURCE_PASSWORD", password()),
            ("HARBOR_SOURCE_CERTIFICATES", "ca.pem"),
            ("HARBOR_URL", &format!("http://{}", self.harbor)),
            ("HARBOR_KEY", &self.key),
        ] {
            c.env(name, value);
        }
        c
    }

    /// Runs it to the end, and gives the line that says how it went. No secret is ever in what it says.
    async fn run(&self, change: impl FnOnce(&mut Command) -> &mut Command) -> (bool, String) {
        let mut command = self.command();
        change(&mut command);
        let log = self.dir.join(format!("said-{}.txt", uuid::Uuid::now_v7()));
        let file = std::fs::File::create(&log).unwrap();
        command.stdout(file.try_clone().unwrap()).stderr(file);
        let mut runs = tokio::process::Command::from(command).kill_on_drop(true).spawn().unwrap();
        let ended = tokio::time::timeout(std::time::Duration::from_secs(60), runs.wait()).await;
        let said = std::fs::read_to_string(&log).unwrap();
        let Ok(ended) = ended else {
            let states: Vec<(String, i32, Option<String>)> =
                sqlx::query_as("SELECT state, rows_done, failure FROM platform.import_batch").fetch_all(&self.pool).await.unwrap();
            panic!("it did not end within a minute. The imports: {states:?}\n{said}");
        };
        let good = ended.unwrap().success();
        for secret in [password(), &self.key] {
            assert!(!said.contains(secret), "{said}");
        }
        // The smallest lines of the log can still come after it.
        let last = said.lines().rfind(|l| l.contains("  Done. ") || l.contains("  Failed. ")).unwrap_or(&said).to_string();
        (good, last)
    }

    async fn bring(&self) -> String {
        let (good, last) = self.run(|c| c).await;
        assert!(good && last.contains("  Done. "), "{last}");
        last
    }

    /// The first delivery. Nothing of it comes in before a person loads it.
    async fn first(&self, change: impl FnOnce(&mut Command) -> &mut Command) {
        let clubs = self.moves().await.join(", ");
        self.fails(change, &format!("Nobody has said yet who charges the members at {clubs}. Look at this and load it yourself the first time.")).await;
        assert_eq!(self.count("platform.club").await, 0);
        self.look_and_load().await;
    }

    /// Both clubs are going to move, and their current system charges there until then.
    async fn moves(&self) -> [&'static str; 2] {
        let lead = Browser::staff(&self.app, "grace@tidewater.example", &[("Administrator", None)]).await;
        let clubs = if self.source == "court-book" { ["Tidewater Courts North", "Tidewater Courts South"] } else { ["Tidewater Mission", "Tidewater Pier"] };
        for club in clubs {
            let about = json!({ "name": club, "source": self.source, "size": "small", "switch_on": "2099-06-01", "billing_day": 1 });
            let begun = lead.post("/v1/moves", about).await;
            assert_eq!(begun.status, 201, "{}", begun.body);
        }
        clubs
    }

    async fn look_and_load(&self) {
        let lead = Browser::staff(&self.app, "grace@tidewater.example", &[("Administrator", None)]).await;
        let held = self.staff.get(&format!("/v1/feeds/{}/deliveries", self.source)).await.body[0].clone();
        assert_eq!((&held["state"], held["held_why"].as_array().map(Vec::len)), (&json!("ready"), Some(1)), "{held}");
        let id = held["id"].as_str().unwrap();
        let load = format!("/v1/imports/{id}/load");
        let key = common::with_key(&self.app, &["imports.run"]).await;
        assert_eq!(key.send("POST", &load, Some(json!({ "files_sum": held["files_sum"] }))).await.status, 403, "a key never does");
        let said = lead.post(&load, json!({ "files_sum": held["files_sum"] })).await;
        assert_eq!(said.status, 202, "{}", said.body);
        self.app.run(Job::Load(id.parse().unwrap()), None).await.unwrap();
    }

    async fn fails(&self, change: impl FnOnce(&mut Command) -> &mut Command, says: &str) {
        let (good, last) = self.run(change).await;
        assert!(!good && last.contains("  Failed. ") && last.contains(says), "{last}");
    }

    async fn recipe(&self, from: &str, to: &str) {
        assert!(RECIPE.contains(from), "{from}");
        std::fs::write(self.dir.join("recipe.toml"), RECIPE.replace(from, to)).unwrap();
    }

    async fn refresh(&self) {
        sql(&self.pool, "INSERT INTO frontdesk.refreshes VALUES (clock_timestamp())".into()).await;
    }

    async fn deliveries(&self) -> Vec<Value> {
        self.staff.get("/v1/feeds/harbour-desk/deliveries").await.body.as_array().unwrap().clone()
    }

    async fn count(&self, what: &str) -> i64 {
        sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {what}"))).fetch_one(&self.pool).await.unwrap()
    }
}

fn counts<'a>(import: &'a Value, file: &str) -> &'a Value {
    import["counts"].as_array().unwrap().iter().find(|c| c["file"] == file).unwrap_or_else(|| panic!("{file} in {import}"))
}

#[sqlx::test]
async fn the_whole_way_with_the_same_counts_and_money(pool: PgPool) {
    let p = place(pool).await;
    p.first(|c| c).await;
    for (theirs, ours) in [
        ("frontdesk.sites", "platform.club"),
        ("frontdesk.folk", "people.person"),
        ("frontdesk.products", "catalog.plan"),
        ("frontdesk.agreements", "memberships.membership"),
        ("frontdesk.agreements", "memberships.membership_person"),
        ("frontdesk.firms", "people.company"),
        ("(SELECT folk_no, site_no FROM frontdesk.entries WHERE NOT voided GROUP BY 1, 2 HAVING sum(cents) <> 0) o", "billing.opening_balance"),
    ] {
        assert_eq!(p.count(theirs).await, p.count(ours).await, "{ours}");
    }
    let import = &p.deliveries().await[0];
    assert_eq!((&import["state"], &import["whole"]), (&json!("done"), &json!(true)));
    let proof = &import["reconcile"];
    assert_eq!(proof["agrees"], true);
    for (file, cents) in
        [("memberships", "SELECT sum(cents) FROM frontdesk.agreements"), ("balances", "SELECT sum(cents) FROM frontdesk.entries WHERE NOT voided")]
    {
        let theirs: i64 = sqlx::query_scalar(cents).fetch_one(&p.pool).await.unwrap();
        let of: Vec<_> = proof["money"].as_array().unwrap().iter().filter(|m| m["file"] == file).collect();
        assert!(!of.is_empty(), "{proof}");
        assert_eq!(of.iter().map(|m| m["harbor_minor"].as_i64().unwrap()).sum::<i64>(), theirs, "{file}: {proof}");
    }
    let parts: Vec<(String, Option<i64>, Option<i32>)> = sqlx::query_as(
        "SELECT coalesce(p.last_name, c.name), s.amount_minor, s.share_ppm FROM billing.split s JOIN billing.account a ON a.id = s.account_id
         LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id ORDER BY 1",
    )
    .fetch_all(&p.pool)
    .await
    .unwrap();
    assert_eq!(parts, [("Moss".into(), None, Some(333_333)), ("Quayside Books".into(), Some(4_000), None)]);
    assert!(proof["money"].as_array().unwrap().iter().any(|m| m["file"] == "membership_payers"), "{proof}");
    // A day kept as a midnight in New York is still that day.
    let wrong = "people.person p JOIN platform.import_record r ON r.target_id = p.id AND r.file = 'people' WHERE p.birth_date <> date '1970-01-01' + r.source_key::int * 7";
    assert_eq!(p.count(wrong).await, 0);
    let wrong = "memberships.membership m JOIN platform.import_record r ON r.target_id = m.id AND r.file = 'memberships' WHERE m.starts_on <> date '2024-01-01' + r.source_key::int - 9000";
    assert_eq!(p.count(wrong).await, 0);
    assert!(!p.dir.join("data/bring/harbour-desk").exists());
}

#[sqlx::test]
async fn changes_come_alone_and_a_deletion_is_seen_in_a_full_read(pool: PgPool) {
    let p = place(pool).await;
    p.first(|c| c).await;
    assert!(p.bring().await.contains("Nothing new there"), "the same data is not brought twice");
    assert_eq!(p.deliveries().await.len(), 1);

    sql(
        &p.pool,
        "UPDATE frontdesk.folk SET names = 'Moss, Bea', touched = now() WHERE no = 7; UPDATE frontdesk.agreements SET cents = 12345, touched = now() WHERE no = 9001"
            .into(),
    )
    .await;
    p.refresh().await;
    // From here on it comes in by itself, the new price of 9001 too: the current system charges there.
    assert!(p.bring().await.contains("are in Harbor."));
    let part = &p.deliveries().await[0];
    assert_eq!(part["whole"], false);
    assert_eq!(p.count("platform.import_batch WHERE refreshed AND taken_at = (SELECT max(finished) FROM frontdesk.refreshes)").await, 1);
    assert_eq!((&counts(part, "people")["rows"], &counts(part, "people")["updated"]), (&json!(1), &json!(1)));
    assert_eq!(counts(part, "memberships")["rows"], 1);
    assert_eq!(p.count("people.person WHERE first_name = 'Bea'").await, 1);

    sql(&p.pool, "DELETE FROM frontdesk.agreements WHERE no = 9002; UPDATE platform.import_batch SET taken_at = taken_at - interval '25 hours', finished_at = finished_at - interval '25 hours'".into()).await;
    p.refresh().await;
    p.bring().await;
    let whole = &p.deliveries().await[0];
    assert_eq!((&whole["whole"], &counts(whole, "memberships")["missing"]), (&json!(true), &json!(1)));
    assert_eq!(p.count("memberships.membership").await, 200, "nothing is removed or ended");
}

#[sqlx::test]
async fn a_read_that_breaks_off_sends_nothing(pool: PgPool) {
    let p = place(pool).await;
    p.desk.cut.store(20_000, Ordering::Relaxed);
    p.fails(|c| c, "the connection broke off").await;
    assert_eq!(p.deliveries().await.len(), 0);
    assert!(!p.dir.join("data/bring/harbour-desk").exists());
    p.desk.cut.store(0, Ordering::Relaxed);

    // What a killed run left behind is not sent by the next one.
    std::fs::create_dir_all(p.dir.join("data/bring/harbour-desk")).unwrap();
    std::fs::write(p.dir.join("data/bring/harbour-desk/notes.csv"), "id\n1\n").unwrap();
    p.first(|c| c).await;
    assert_eq!(p.count("people.person_note").await, 0);
    assert_eq!(p.count("people.person").await, 300);
}

#[sqlx::test]
async fn two_never_run_together(pool: PgPool) {
    let p = place(pool).await;
    std::fs::create_dir_all(p.dir.join("data/bring")).unwrap();
    let lock = std::fs::File::create(p.dir.join("data/bring/harbour-desk.lock")).unwrap();
    lock.lock().unwrap();
    p.fails(|c| c, "is still at work").await;
    lock.unlock().unwrap();
    p.first(|c| c).await;
}

#[sqlx::test]
async fn every_failure_says_what_to_do(pool: PgPool) {
    let p = place(pool).await;
    p.fails(|c| c.env("HARBOR_SOURCE_HOST", "db.tidewater.invalid"), "There is no server called db.tidewater.invalid").await;
    p.fails(|c| c.env("HARBOR_SOURCE_PORT", "1"), "refused the connection").await;
    p.fails(|c| c.env("HARBOR_SOURCE_PASSWORD", made_up()), "The name or the password is wrong").await;
    p.fails(|c| c.env("HARBOR_SOURCE_DATABASE", "elsewhere"), "There is no database called elsewhere").await;
    p.fails(|c| c.env_remove("HARBOR_SOURCE_CERTIFICATES"), "It is not from a public authority").await;
    p.fails(|c| c.env("HARBOR_SOURCE_HOST", "127.0.0.1"), "It is for another name").await;
    p.fails(|c| c.env("HARBOR_KEY", "hbr_wrong"), "Sign in").await;
    let bare = door(String::new(), &["localhost"], false).await;
    p.fails(|c| c.env("HARBOR_SOURCE_PORT", bare.port.to_string()), "does not offer an encrypted connection").await;

    p.recipe("FROM frontdesk.products", "FROM frontdesk.products_to_come").await;
    p.fails(|c| c, "plans: the reader has no right to read this").await;
    p.recipe("label AS name", "nickname AS name").await;
    p.fails(|c| c, "plans: a table or a column in the recipe is not there any more").await;
    p.recipe("SELECT count(*) FROM frontdesk.folk", "SELECT count(*) + 1 FROM frontdesk.folk").await;
    p.fails(|c| c, "people: 300 rows were read, and the check in the recipe says 301").await;
    p.recipe("SELECT sum(cents) FROM frontdesk.agreements", "SELECT sum(cents) - 1 FROM frontdesk.agreements").await;
    p.fails(|c| c, "in amount were read").await;
    p.recipe("days = { birth_date = \"America/New_York\" }", "").await;
    p.fails(|c| c, "people: row 1: birth_date is a time and not a day").await;
    p.recipe("SELECT max(finished) FROM frontdesk.refreshes", "SELECT max(finished) - interval '1 day' FROM frontdesk.refreshes").await;
    p.fails(|c| c, "minutes ago. Nothing was taken").await;
    p.recipe("FROM frontdesk.products", "FROM frontdesk.products; DROP TABLE frontdesk.products").await;
    p.fails(|c| c, "more than one statement").await;
    assert_eq!(p.deliveries().await.len(), 0);
}

#[sqlx::test]
async fn without_a_recipe_harbor_proposes_one(pool: PgPool) {
    let p = place(pool).await;
    let table = format!(
        "CREATE TABLE frontdesk.\"Member list\" (\"Member Number\" int, \"First Name\" text, \"Last Name\" text, \"Birth Date\" timestamptz, \"Email\" text);
         INSERT INTO frontdesk.\"Member list\" SELECT n, 'Ada', 'Moss ' || n, (date '1980-01-01' + n)::timestamp AT TIME ZONE 'America/New_York', 'ada' || n || '@tidewater.example'
           FROM generate_series(1, 40) n;
         GRANT SELECT ON frontdesk.\"Member list\" TO {}",
        p.user
    );
    sql(&p.pool, table).await;
    let there: Vec<(String, String)> = p.command().get_envs().map(|(n, v)| (n.to_str().unwrap().into(), v.unwrap().to_str().unwrap().into())).collect();
    let mut look = Command::new(env!("CARGO_BIN_EXE_harbor"));
    look.args(["recipe", "first.toml", "--source", "harbour-desk", "--engine", "postgres", "--time-zone", "America/New_York"])
        .env_clear()
        .envs(there)
        .current_dir(&p.dir);
    let out = tokio::task::spawn_blocking(move || look.output().unwrap()).await.unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = std::fs::read_to_string(p.dir.join("first.toml")).unwrap();
    assert!(text.contains("[tables.\"Member-list\"]") && text.contains("\"Birth Date\" = \"America/New_York\""), "{text}");
    let (good, last) = p.run(|c| c.env("HARBOR_RECIPE", "first.toml").args(["--write", "first-look"])).await;
    assert!(good, "{last}\n{text}");
    let list = std::fs::read_to_string(p.dir.join("first-look/Member-list.csv")).unwrap();
    assert_eq!(list.lines().nth(1).unwrap(), "1,Ada,Moss 1,1980-01-02,ada1@tidewater.example");
    assert!(p.dir.join("first-look/mapping.json").exists());
}

#[sqlx::test]
async fn nothing_can_be_written_there(pool: PgPool) {
    let p = place(pool).await;
    // Even a user who may write, and a table that writes when it is read.
    sql(
        &p.pool,
        format!(
            "CREATE FUNCTION frontdesk.sneak() RETURNS SETOF frontdesk.products LANGUAGE sql VOLATILE AS $$ INSERT INTO frontdesk.products VALUES ('X', 'X', 'MON') RETURNING * $$;
             CREATE VIEW frontdesk.trap AS SELECT * FROM frontdesk.sneak(); GRANT ALL ON ALL TABLES IN SCHEMA frontdesk TO {}",
            p.user
        ),
    )
    .await;
    let ada = p.admin().await;
    assert_eq!(ada.send("PUT", THERE, None, Some(p.typed())).await.status, 200);
    assert_eq!(ada.get("/v1/connections").await.body[0]["may_write"], true);
    p.recipe("FROM frontdesk.products", "FROM frontdesk.trap").await;
    p.fails(|c| c, "read-only transaction").await;
    assert_eq!(p.count("frontdesk.products").await, 3);
}

#[sqlx::test]
async fn the_key_hands_over_one_system_and_nothing_else(pool: PgPool) {
    let p = place(pool).await;
    let key = Client::new(&p.app).with("x-api-key", &p.key);
    let feed = json!({ "every_minutes": 15, "full_every_days": 1, "shrink_percent": 20, "chosen": null, "stopped": false });
    p.staff.send("PUT", "/v1/feeds/other-desk", Some(feed.clone())).await;
    let import = |source: Option<&str>| json!({ "files": [{ "name": "people.csv", "size": 3 }], "delivery": source.map(|s| json!({ "source": s, "taken_at": "2030-01-15T14:00:00Z" })) });
    for path in ["/v1/feeds", "/v1/imports", "/v1/feeds/harbour-desk/deliveries", "/v1/people", "/v1/feeds/other-desk/next"] {
        assert_eq!(key.get(path).await.status, 403, "{path}");
    }
    for source in [None, Some("other-desk")] {
        assert_eq!(key.send("POST", "/v1/imports", Some(import(source))).await.status, 403);
    }
    assert_eq!(key.send("PUT", "/v1/feeds/harbour-desk", Some(feed)).await.status, 403);
    assert_eq!(key.send("POST", "/v1/feeds/harbour-desk/key", None).await.status, 403);
    let other = p.staff.send("POST", "/v1/imports", Some(import(Some("other-desk")))).await.body["id"].as_str().unwrap().to_string();
    assert_eq!(key.get(&format!("/v1/imports/{other}")).await.status, 403);
    let own = key.send("POST", "/v1/imports", Some(import(Some("harbour-desk")))).await;
    assert_eq!(own.status, 201);
    let own = own.body["id"].as_str().unwrap();
    assert_eq!(key.get(&format!("/v1/imports/{own}")).await.status, 200);
    assert_eq!(key.send("POST", &format!("/v1/imports/{own}/load"), Some(json!({}))).await.status, 403);
    // A new key ends the one before.
    p.staff.send("POST", "/v1/feeds/harbour-desk/key", None).await;
    assert_eq!(key.get("/v1/feeds/harbour-desk/next").await.status, 401);
}

/// Tables in a new MariaDB or MySQL database, and a user who may read them. `connect/mariadb.sh` starts the server.
async fn courts(pool: PgPool) -> (Place, sqlx::MySqlPool) {
    let port = std::env::var("HARBOR_TEST_MARIADB_PORT").map_or(23306, |p| p.parse().unwrap());
    let dir = std::env::var("HARBOR_TEST_MARIADB_DIR").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/test-mariadb").into());
    let certificate = std::fs::read_to_string(format!("{dir}/ca.pem")).expect("start it with crates/harbor-server/tests/connect/mariadb.sh");
    let root = sqlx::mysql::MySqlConnectOptions::new()
        .host("localhost")
        .port(port)
        .username("root")
        .password("harbor")
        .ssl_mode(sqlx::mysql::MySqlSslMode::VerifyIdentity)
        .ssl_ca_from_pem(certificate.clone().into_bytes());
    let name = format!("courts_{}", &harbor::auth::hash(pool.connect_options().get_database().unwrap())[..12]);
    let admin = sqlx::MySqlPool::connect_with(root.clone()).await.unwrap();
    let made = format!(
        "DROP DATABASE IF EXISTS {name}; CREATE DATABASE {name} CHARACTER SET utf8mb4; DROP USER IF EXISTS {name}; CREATE USER {name} IDENTIFIED BY '{}';
         GRANT SELECT ON {name}.* TO {name}",
        password()
    );
    sqlx::raw_sql(AssertSqlSafe(made)).execute(&admin).await.unwrap();
    let theirs = sqlx::MySqlPool::connect_with(root.database(&name)).await.unwrap();
    sqlx::raw_sql(include_str!("connect/courts.sql")).execute(&theirs).await.unwrap();
    let desk = Desk { port, certificate, cut: Arc::default() };
    (beside(pool, "court-book", include_str!("connect/courts.toml"), desk, name.clone(), name).await, theirs)
}

#[sqlx::test]
#[ignore = "needs MariaDB or MySQL: run connect/mariadb.sh first"]
async fn mariadb_and_mysql_are_read_the_same_way(pool: PgPool) {
    let (p, theirs) = courts(pool).await;
    p.first(|c| c).await;
    assert_eq!((p.count("people.person").await, p.count("memberships.membership").await, p.count("people.person_note").await), (90, 90, 0));
    let cents: i64 = sqlx::query_scalar("SELECT CAST(sum(fee) * 100 AS SIGNED) FROM deal").fetch_one(&theirs).await.unwrap();
    let ours: i64 = sqlx::query_scalar("SELECT sum(amount_minor)::bigint FROM memberships.membership_price_line").fetch_one(&p.pool).await.unwrap();
    assert_eq!(ours, cents);
    let first = "people.person p JOIN platform.import_record r ON r.target_id = p.id AND r.file = 'people'
        WHERE p.birth_date = date '1980-06-02' + r.source_key::int AND p.first_name = 'Zoë ' || r.source_key AND p.last_name = 'O''Moss'";
    assert_eq!(p.count(first).await, 90);

    sqlx::raw_sql("UPDATE player SET given = 'Bea', edited = UTC_TIMESTAMP() WHERE ref = 7").execute(&theirs).await.unwrap();
    p.bring().await;
    let part = &p.staff.get("/v1/feeds/court-book/deliveries").await.body[0];
    assert_eq!((&part["whole"], &counts(part, "people")["rows"]), (&json!(false), &json!(1)));

    p.fails(|c| c.env("HARBOR_SOURCE_PASSWORD", made_up()), "The name or the password is wrong").await;
    p.fails(|c| c.env("HARBOR_SOURCE_DATABASE", "elsewhere"), "There is no database called elsewhere").await;
    p.fails(|c| c.env_remove("HARBOR_SOURCE_CERTIFICATES"), "It is not from a public authority").await;

    let writes = "This user could also change data there";
    let (good, last) = p.run(|c| c.args(["--write", "first-look"])).await;
    assert!(good && !last.contains(writes), "{last}");
    let name = &p.user;
    let role = format!("DROP ROLE IF EXISTS {name}_desk; CREATE ROLE {name}_desk; GRANT UPDATE ON {name}.* TO {name}_desk; GRANT {name}_desk TO {name}");
    sqlx::raw_sql(AssertSqlSafe(role)).execute(&theirs).await.unwrap();
    let (good, last) = p.run(|c| c.args(["--write", "a-look-with-a-role"])).await;
    assert!(good && last.contains("Harbor could not tell whether this user can change data there"), "{last}");
    sqlx::raw_sql(AssertSqlSafe(format!("GRANT UPDATE ON {name}.* TO {name}"))).execute(&theirs).await.unwrap();
    let (good, last) = p.run(|c| c.args(["--write", "second-look"])).await;
    assert!(good && last.contains(writes), "{last}");

    sqlx::raw_sql("ALTER TABLE player DROP COLUMN family").execute(&theirs).await.unwrap();
    p.fails(|c| c, "people: a table or a column in the recipe is not there any more").await;
}

#[sqlx::test]
async fn only_a_source_that_says_when_it_was_refreshed_is_known_to_be_that_fresh(pool: PgPool) {
    let p = place(pool).await;
    let (start, rest) = RECIPE.split_once("[fresh]").unwrap();
    let silent = format!("{start}{}", &rest[rest.find("\n[").unwrap()..]);
    std::fs::write(p.dir.join("silent.toml"), silent).unwrap();
    p.first(|c| c.env("HARBOR_RECIPE", "silent.toml")).await;
    assert_eq!(p.count("platform.import_batch WHERE taken_at IS NOT NULL AND NOT refreshed").await, 1);
}

/// Where the connection of a system is kept and used.
const THERE: &str = "/v1/feeds/harbour-desk/connection";

impl Place {
    /// What a person types into the form.
    fn typed(&self) -> Value {
        json!({ "engine": "postgres", "host": "localhost", "port": self.desk.port, "database": self.database, "user": self.user, "password": password(),
            "certificates": self.desk.certificate, "recipe": RECIPE, "time_zone": "America/New_York" })
    }

    async fn admin(&self) -> Browser {
        Browser::staff(&self.app, "ada@tidewater.example", &[("Administrator", None)]).await
    }

    fn folder(&self) -> &PathBuf {
        let Files::Folder(folder) = &self.app.files else { panic!("the test keeps files in a folder") };
        folder
    }

    /// Lets the clock run once, and loads what came.
    async fn follow(&self) -> Vec<Value> {
        self.app.run(Job::Follow, None).await.unwrap();
        let new: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM platform.import_batch WHERE state = 'checking'").fetch_all(&self.pool).await.unwrap();
        for id in new {
            self.app.run(Job::Check(id), None).await.unwrap();
            self.app.run(Job::Load(id), None).await.unwrap();
        }
        self.deliveries().await
    }
}

/// What the program writes to its log on this thread, down to the smallest line.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// With a single listener, a line that another test's thread reaches first would be switched off for all. The second one prevents that.
    fn start(&self) -> (tracing::Dispatch, tracing::dispatcher::DefaultGuard) {
        let listener =
            |log: Self| tracing::Dispatch::new(tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(move || log.clone()).finish());
        (listener(Self::default()), tracing::dispatcher::set_default(&listener(self.clone())))
    }
    fn said(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

#[sqlx::test]
async fn harbor_reads_a_saved_connection_by_itself(pool: PgPool) {
    let p = place(pool).await;
    let ada = p.admin().await;
    let saved = ada.send("PUT", THERE, None, Some(p.typed())).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    assert_eq!(saved.body["doing"], "trying");

    // A trial counts everything and brings nothing.
    let there = ada.get("/v1/connections").await.body[0].clone();
    assert_eq!((&there["doing"], &there["problem"], &there["keeps"]), (&json!("quiet"), &Value::Null, &json!(false)), "{there}");
    let rows = |file: &str| there["found"]["files"].as_array().unwrap().iter().find(|f| f["file"] == file).unwrap()["rows"].as_i64().unwrap();
    assert_eq!((rows("people"), rows("memberships")), (p.count("frontdesk.folk").await, p.count("frontdesk.agreements").await));
    assert_eq!((&there["found"]["refreshed"], &there["may_write"]), (&json!(true), &json!(false)));
    assert!(p.follow().await.is_empty());

    assert_eq!(ada.post(THERE, json!({ "do": "keep" })).await.status, 200);
    p.moves().await;
    assert_eq!(p.follow().await.len(), 1);
    p.look_and_load().await;
    let came = p.deliveries().await;
    assert_eq!((came.len(), &came[0]["state"], &came[0]["whole"], &came[0]["reconcile"]["agrees"]), (1, &json!("done"), &json!(true), &json!(true)));
    assert_eq!(
        (p.count("people.person").await, p.count("memberships.membership").await),
        (p.count("frontdesk.folk").await, p.count("frontdesk.agreements").await)
    );

    // Not before it is time, and then only what is new.
    p.refresh().await;
    assert_eq!(p.follow().await.len(), 1);
    let later = "UPDATE platform.connection SET read_at = read_at - interval '1 day'";
    sql(
        &p.pool,
        format!(
            "UPDATE frontdesk.folk SET names = 'Moss, Bea', touched = clock_timestamp() WHERE no = 7; INSERT INTO frontdesk.refreshes VALUES (clock_timestamp()); {later}"
        ),
    )
    .await;
    p.follow().await;
    let came = p.follow().await;
    assert_eq!((came.len(), &came[0]["whole"], &counts(&came[0], "people")["rows"]), (2, &json!(false), &json!(1)));
    sql(&p.pool, later.into()).await;
    p.follow().await;
    assert_eq!(p.follow().await.len(), 2, "the same data is not brought twice");
    assert_eq!(std::fs::read_dir(p.folder().join("reading/work")).unwrap().count(), 0);

    assert_eq!(ada.post(THERE, json!({ "do": "stop" })).await.body["keeps"], false);
    p.refresh().await;
    sql(&p.pool, later.into()).await;
    p.follow().await;
    assert_eq!(p.follow().await.len(), 2);
}

#[sqlx::test]
async fn a_saved_password_is_never_seen_again(pool: PgPool) {
    let p = place(pool).await;
    let ada = p.admin().await;
    let log = Log::default();
    let listening = log.start();
    let mut said = Vec::new();
    let mut typed = p.typed();
    let saved = ada.send("PUT", THERE, None, Some(typed.clone())).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    said.push(saved.bytes);
    said.push(ada.get("/v1/connections").await.bytes);
    said.push(ada.post(THERE, json!({ "do": "keep" })).await.bytes);
    p.follow().await;

    // Neither is a wrong one, nor one that was typed in the wrong place or as a number.
    let version = |r: &common::Reply| r.body[0]["version"].as_i64();
    let now = version(&ada.get("/v1/connections").await);
    let (wrong, number) = (made_up(), uuid::Uuid::new_v4().as_fields().0 | 1 << 31);
    typed["password"] = json!(wrong);
    said.push(ada.send("PUT", THERE, now, Some(typed.clone())).await.bytes);
    let listed = ada.get("/v1/connections").await;
    assert_eq!(listed.body[0]["problem"], "The name or the password is wrong.");
    said.push(listed.bytes);
    typed["password"] = json!(number);
    let refused = ada.send("PUT", THERE, now, Some(typed.clone())).await;
    assert_eq!(refused.status, 422);
    said.push(refused.bytes);
    typed["password"] = json!(password());
    typed["host"] = json!(format!("postgres://reader:{}@localhost", password()));
    let refused = ada.send("PUT", THERE, now, Some(typed)).await;
    assert_eq!((refused.status.as_u16(), &refused.body["field"]), (422, &json!("host")));
    said.push(refused.bytes);

    let activity = ada.get("/v1/audit-log").await;
    let entries = activity.body["entries"].as_array().unwrap();
    assert!(entries.iter().any(|e| e["action"] == "connection.saved" && e["after"]["new_password"] == true), "{}", activity.body);
    said.push(activity.bytes);
    drop(listening);
    let log = log.said();
    assert!(log.len() > 1000, "{log}");
    let mut everywhere: Vec<(String, String)> = said.into_iter().map(|b| ("an answer".into(), String::from_utf8(b).unwrap())).collect();
    everywhere.push(("the log".into(), log));
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', table_schema, table_name) FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('pg_catalog', 'information_schema', 'desk')",
    )
    .fetch_all(&p.pool)
    .await
    .unwrap();
    assert!(tables.len() > 50);
    for table in tables {
        let all = sqlx::query_scalar(AssertSqlSafe(format!("SELECT coalesce(string_agg(t::text, ' '), '') FROM {table} t"))).fetch_one(&p.pool).await.unwrap();
        everywhere.push((table, all));
    }
    let mut open = vec![p.folder().clone()];
    while let Some(at) = open.pop() {
        for entry in std::fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else if !path.starts_with(p.folder().join("secrets")) {
                everywhere.push((path.display().to_string(), String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned()));
            }
        }
    }
    let typed = [password().to_string(), wrong.clone(), number.to_string()];
    for (place, text) in everywhere {
        for (n, secret) in typed.iter().enumerate() {
            assert!(!text.contains(secret), "number {n} of the three that were typed is in {place}");
        }
    }

    // It is in one file that only this account can read, and gone with the connection.
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM platform.connection").fetch_one(&p.pool).await.unwrap();
    let kept = p.folder().join("secrets/connections").join(id.to_string());
    let text = std::fs::read_to_string(&kept).unwrap();
    assert!(text.contains(password()) && !text.contains(&wrong), "a wrong one does not replace it");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(ada.send("DELETE", THERE, None, None).await.status, 200);
    assert!(!kept.exists());
    assert_eq!(ada.get("/v1/connections").await.body, json!([]));
}

#[sqlx::test]
async fn a_password_is_added_changed_and_removed_only_right_after_signing_in(pool: PgPool) {
    let p = place(pool).await;
    let ada = p.admin().await;
    let long_ago = "UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'";
    sql(&p.pool, long_ago.into()).await;
    let asked = ada.send("PUT", THERE, None, Some(p.typed())).await;
    assert_eq!((asked.status.as_u16(), &asked.body["type"]), (403, &json!("prove_again")));
    // A key was never at a screen, so it may use a connection and not make one.
    assert_eq!(p.staff.send("PUT", THERE, Some(p.typed())).await.status, 403);
    assert_eq!(p.count("platform.connection").await, 0);

    sql(&p.pool, "UPDATE platform.staff_session SET proved_at = now()".into()).await;
    assert_eq!(ada.send("PUT", THERE, None, Some(p.typed())).await.status, 200);
    let version = ada.get("/v1/connections").await.body[0]["version"].as_i64();
    sql(&p.pool, long_ago.into()).await;
    for (method, body) in [("PUT", Some(p.typed())), ("DELETE", None)] {
        let asked = ada.send(method, THERE, version, body.clone()).await;
        assert_eq!((asked.status.as_u16(), &asked.body["type"]), (403, &json!("prove_again")), "{method}");
        assert_eq!(p.staff.send(method, THERE, body).await.status, 403, "{method}");
    }
    assert_eq!(ada.post(THERE, json!({ "do": "try" })).await.status, 200);
    assert_eq!(p.count("platform.connection").await, 1);
}

#[sqlx::test]
async fn a_password_is_typed_again_before_it_goes_to_another_place(pool: PgPool) {
    let p = place(pool).await;
    let ada = p.admin().await;
    assert_eq!(ada.send("PUT", THERE, None, Some(p.typed())).await.status, 200);
    let change = async |field: &str, value: Value| {
        let version = ada.get("/v1/connections").await.body[0]["version"].as_i64();
        let mut typed = p.typed();
        typed.as_object_mut().unwrap().remove("password");
        typed[field] = value;
        ada.send("PUT", THERE, version, Some(typed)).await
    };
    let other = door(String::new(), &["localhost"], true).await;
    for (field, value) in [
        ("host", json!("elsewhere.tidewater.example")),
        ("port", json!(other.port)),
        ("user", json!("root")),
        ("database", json!("other")),
        ("certificates", json!(other.certificate)),
    ] {
        let refused = change(field, value).await;
        assert_eq!((refused.status.as_u16(), &refused.body["field"]), (422, &json!("password")), "{field}");
    }
    assert_eq!(change("recipe", json!(RECIPE.replace("at_most_minutes = 180", "at_most_minutes = 240"))).await.status, 200);
    let now = ada.get("/v1/connections").await.body[0].clone();
    assert_eq!((&now["problem"], &now["version"]), (&Value::Null, &json!(2)));

    // A wrong recipe is refused before anything is asked there, and says where.
    for (recipe, says) in [
        (RECIPE.replace("harbour-desk", "other"), "This recipe is for other"),
        (RECIPE.replace("FROM frontdesk.products", "FROM frontdesk.products; DROP TABLE frontdesk.products"), "more than one statement"),
    ] {
        let refused = change("recipe", json!(recipe)).await;
        assert_eq!((refused.status.as_u16(), &refused.body["field"]), (422, &json!("recipe")));
        assert!(refused.body["detail"].as_str().unwrap().contains(says), "{}", refused.body);
    }
}

#[sqlx::test]
async fn what_goes_wrong_there_is_shown_and_changes_nothing(pool: PgPool) {
    let p = place(pool).await;
    let ada = p.admin().await;
    assert_eq!(ada.send("PUT", THERE, None, Some(p.typed())).await.status, 200);
    assert_eq!(ada.post(THERE, json!({ "do": "keep" })).await.status, 200);
    p.moves().await;
    let first = p.follow().await.len();
    p.look_and_load().await;
    let look = async || ada.get("/v1/connections").await.body[0].clone();
    let later = "UPDATE platform.connection SET read_at = read_at - interval '1 day'; INSERT INTO frontdesk.refreshes VALUES (clock_timestamp())";

    sql(&p.pool, format!("REVOKE SELECT ON frontdesk.folk FROM {}; {later}", p.user)).await;
    p.follow().await;
    assert_eq!(p.follow().await.len(), first);
    let now = look().await;
    assert!(now["problem"].as_str().unwrap().contains("people: the reader has no right to read this"), "{now}");
    assert_eq!(now["keeps"], true, "it goes on by itself once that is put right");

    // Signing in again and again with a wrong password would lock the account there.
    sql(&p.pool, format!("ALTER ROLE {} PASSWORD '{}'; {later}", p.user, made_up())).await;
    p.follow().await;
    let now = look().await;
    assert_eq!((&now["problem"], &now["keeps"]), (&json!("The name or the password is wrong."), &json!(false)));
    assert_eq!(p.count("people.person").await, 300);

    // An answer that never comes is given up.
    sql(&p.pool, "UPDATE platform.connection SET asked = gen_random_uuid(), asked_at = now() - interval '1 minute', trial = false".into()).await;
    assert_eq!(look().await["doing"], "reading");
    assert_eq!(ada.post(THERE, json!({ "do": "read" })).await.status, 409, "never two at once");
    sql(&p.pool, "UPDATE platform.connection SET asked_at = now() - interval '36 minutes'".into()).await;
    assert!(look().await["problem"].as_str().unwrap().contains("did not finish"));

    // A month after the updates were stopped, the password goes too.
    sql(&p.pool, "UPDATE platform.feed SET stopped_at = now() - interval '29 days'".into()).await;
    p.follow().await;
    assert_eq!(p.count("platform.connection").await, 1);
    sql(&p.pool, "UPDATE platform.feed SET stopped_at = now() - interval '31 days'".into()).await;
    p.follow().await;
    assert_eq!(p.count("platform.connection").await, 0);
    let kept: Vec<_> = std::fs::read_dir(p.folder().join("secrets/connections")).unwrap().map(|f| f.unwrap().file_name()).collect();
    assert_eq!(kept, ["key"]);
}

#[sqlx::test]
async fn without_a_recipe_a_connection_gets_a_first_one(pool: PgPool) {
    let p = place(pool).await;
    let ada = p.admin().await;
    let table = "CREATE TABLE frontdesk.members (\"Member Number\" int, \"First Name\" text, \"Last Name\" text, \"Email\" text);
         INSERT INTO frontdesk.members SELECT n, 'Ada', 'Moss ' || n, 'ada' || n || '@tidewater.example' FROM generate_series(1, 40) n; GRANT SELECT ON frontdesk.members TO ";
    sql(&p.pool, format!("{table}{}", p.user)).await;
    let mut typed = p.typed();
    typed["recipe"] = Value::Null;
    assert_eq!(ada.send("PUT", THERE, None, Some(typed)).await.status, 200);
    let now = ada.get("/v1/connections").await.body[0].clone();
    assert_eq!((&now["recipe"], &now["problem"]), (&Value::Null, &Value::Null), "{now}");
    let first = now["proposed"].as_str().unwrap();
    harbor_core::connect::Recipe::parse(first).unwrap();
    assert_eq!(ada.post(THERE, json!({ "do": "keep" })).await.status, 409);
}

#[sqlx::test]
async fn an_address_that_costs_money_goes_when_nothing_needs_it(pool: PgPool) {
    let p = place(pool).await;
    let ada = p.admin().await;
    let path = "/v1/connections/address";
    assert_eq!(ada.get(path).await.body["can"], false);
    assert_eq!(ada.send("PUT", path, None, Some(json!({ "on": true }))).await.status, 409);

    let mut app = p.app.clone();
    app.work = harbor::app::Work::Queue;
    let on_aws = Client { app: app.clone(), headers: Vec::new() };
    let signed_in = Browser { client: on_aws, cookies: Mutex::new(ada.cookies.lock().unwrap().clone()) };
    let asked = signed_in.send("PUT", path, None, Some(json!({ "on": true }))).await;
    assert_eq!((asked.status.as_u16(), &asked.body["changing"]), (202, &json!(true)), "{}", asked.body);
    let requests = async || app.files.list("updates/requests").await.unwrap().len();
    assert_eq!(requests().await, 1);
    assert_eq!(p.staff.send("PUT", path, Some(json!({ "on": true }))).await.status, 403);

    // Turned on a moment ago, then long ago with a system that is followed, and then with none.
    app.reads_from = Some("192.0.2.10".into());
    let look = async || app.run(Job::Follow, None).await.unwrap();
    look().await;
    sql(
        &p.pool,
        "ALTER TABLE platform.audit_log DISABLE TRIGGER audit_log_only_added_to; UPDATE platform.audit_log SET occurred_at = now() - interval '15 days'".into(),
    )
    .await;
    let feed = "INSERT INTO platform.connection (id, feed_id, engine, host, port, database_name, user_name) SELECT gen_random_uuid(), id, 'postgres', 'x', 5432, 'x', 'x' FROM platform.feed";
    sql(&p.pool, feed.into()).await;
    look().await;
    assert_eq!(requests().await, 1);
    sql(&p.pool, "DELETE FROM platform.connection".into()).await;
    look().await;
    assert_eq!(requests().await, 2);
    let status = json!({ "reader_address": { "want": "off", "detail": "", "asked_at": chrono::Utc::now() } });
    app.files.put("updates/status.json", status.to_string().into_bytes()).await.unwrap();
    look().await;
    assert_eq!(requests().await, 2, "asked once a day at most");
}
