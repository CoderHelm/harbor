//! The program as a club starts it: by itself, with none of the settings that cargo gives to what it runs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use sqlx::PgPool;

struct Started {
    child: Child,
    url: String,
}

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Started {
    async fn new(pool: &PgPool, files: &std::path::Path, more: &[&str]) -> Self {
        let name: String = sqlx::query_scalar("SELECT current_database()").fetch_one(pool).await.unwrap();
        let mut database = url::Url::parse(&std::env::var("DATABASE_URL").unwrap()).unwrap();
        database.set_path(&name);
        let mut command = Command::new(env!("CARGO_BIN_EXE_harbor"));
        command.args(["serve", "--listen", "127.0.0.1:0", "--files"]).arg(files).args(more);
        for set_by_cargo in ["RUST_MIN_STACK", "HARBOR_LOG", "HARBOR_URL", "HARBOR_FILES", "HARBOR_LISTEN"] {
            command.env_remove(set_by_cargo);
        }
        let mut child = command.env("DATABASE_URL", database.as_str()).env("NO_COLOR", "1").stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let mut said = BufReader::new(child.stderr.take().unwrap()).lines().map_while(Result::ok);
        // It ends when the program stops, so a program that cannot start fails here at once.
        let url = said.find_map(|line| Some(line.split_once("running at ")?.1.trim().to_string())).expect("the program stopped before it was ready");
        // Whatever it says later has to go somewhere, or it would wait for a reader.
        std::thread::spawn(move || said.for_each(|line| eprintln!("{line}")));
        Self { child, url }
    }

    async fn get(&mut self, path: &str) -> (u16, String) {
        let answer = reqwest::get(format!("{}{path}", self.url)).await;
        let answer = answer.unwrap_or_else(|e| panic!("{path}: {e}, and the program ended with {:?}", self.child.try_wait()));
        (answer.status().as_u16(), answer.text().await.unwrap())
    }

    /// Every page of the reference, asked first as somebody would who comes from a link, and the description.
    async fn answers_for_its_api(&mut self) {
        let (status, first) = self.get("/v1/reference").await;
        assert_eq!(status, 200, "{first}");
        let parts: Vec<&str> = first.split("href=\"/v1/reference?part=").skip(1).map(|p| p.split('"').next().unwrap()).collect();
        assert!(parts.len() > 5, "{parts:?}");
        for part in parts {
            let (status, page) = self.get(&format!("/v1/reference?part={part}")).await;
            assert!(status == 200 && page.contains("<details"), "{part}: {status}");
        }
        let (status, spec) = self.get("/v1/openapi.json").await;
        let spec: serde_json::Value = serde_json::from_str(&spec).unwrap();
        assert_eq!((status, &spec), (200, &serde_json::to_value(harbor::app::openapi()).unwrap()));
        assert_eq!(self.child.try_wait().unwrap(), None, "it still runs");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_program_by_itself_answers_for_its_api(pool: PgPool) {
    let files = tempfile::tempdir().unwrap();
    Started::new(&pool, files.path(), &[]).await.answers_for_its_api().await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn so_does_the_public_demo(pool: PgPool) {
    let files = tempfile::tempdir().unwrap();
    Started::new(&pool, files.path(), &["--demo"]).await.answers_for_its_api().await;
    // The copies it made for visitors are databases of their own.
    let copies: Vec<String> = sqlx::query_scalar("SELECT name FROM platform.place").fetch_all(&pool).await.unwrap();
    assert!(!copies.is_empty());
    for name in copies {
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))).execute(&pool).await.unwrap();
    }
}
