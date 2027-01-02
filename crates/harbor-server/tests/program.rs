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
    async fn new(pool: &PgPool, files: &std::path::Path) -> Self {
        let name: String = sqlx::query_scalar("SELECT current_database()").fetch_one(pool).await.unwrap();
        let mut database = url::Url::parse(&std::env::var("DATABASE_URL").unwrap()).unwrap();
        database.set_path(&name);
        let mut command = Command::new(env!("CARGO_BIN_EXE_harbor"));
        command.args(["serve", "--listen", "127.0.0.1:0", "--files"]).arg(files);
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
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_program_by_itself_answers_for_its_api(pool: PgPool) {
    let files = tempfile::tempdir().unwrap();
    let mut harbor = Started::new(&pool, files.path()).await;
    // Asked first, as by somebody who comes from a link.
    let (status, page) = harbor.get("/v1/reference").await;
    assert!(status == 200 && page.contains("Start here"), "{status}");
    let (status, page) = harbor.get("/v1/reference?part=clubs").await;
    assert!(status == 200 && page.contains("id=\"listClubs\""), "{status}");
    let (status, spec) = harbor.get("/v1/openapi.json").await;
    let spec: serde_json::Value = serde_json::from_str(&spec).unwrap();
    assert!(status == 200 && spec["paths"]["/v1/people"].is_object());
    assert_eq!(harbor.child.try_wait().unwrap(), None, "it still runs");
}
