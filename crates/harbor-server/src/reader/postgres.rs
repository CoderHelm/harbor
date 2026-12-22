//! PostgreSQL and the databases that speak its language, also old and unusual ones: only the simplest
//! part of the protocol is used, every value is text, and nothing is asked that only a new version knows.

use futures_util::TryStreamExt;
use tokio::task::JoinHandle;
use tokio_postgres::error::SqlState;
use tokio_postgres::tls::MakeTlsConnect;
use tokio_postgres::{Client, SimpleQueryMessage};
use tokio_postgres_rustls::MakeRustlsConnect;

use super::{ANSWER, Connection, Failure, REACH, Result, Take, certificate, reach, tls};

pub struct Source {
    client: Client,
    line: JoinHandle<()>,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.line.abort();
    }
}

impl Source {
    pub async fn open(to: &Connection) -> Result<Self> {
        let config = tls(to)?;
        let stream = reach(to).await?;
        let mut tls = MakeRustlsConnect::new(config);
        let tls = MakeTlsConnect::<tokio::net::TcpStream>::make_tls_connect(&mut tls, &to.host).map_err(|_| Failure::NoSuchHost(to.host.clone()))?;
        let mut session = tokio_postgres::Config::new();
        session.user(&to.user).password(to.password.open()).dbname(&to.database).ssl_mode(tokio_postgres::config::SslMode::Require);
        let made = tokio::time::timeout(REACH, session.connect_raw(stream, tls)).await.map_err(|_| Failure::NoAnswer(to.host.clone()))?;
        let (client, line) = made.map_err(|e| refused(to, &e))?;
        // How a line ends is told to whoever is waiting for an answer.
        let line = tokio::spawn(async move { drop(line.await) });
        let mut source = Self { client, line };
        // One at a time, because not every database takes several in one message.
        for sql in ["SET timezone TO 'UTC'", "SET DateStyle TO 'ISO'", &format!("SET statement_timeout TO {}", ANSWER.as_millis())] {
            source.tell(sql).await?;
        }
        // Every read says it for itself too. This is for whatever is asked outside of one, where the server knows how.
        match source.tell("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY").await {
            Ok(()) | Err(Failure::Said { .. } | Failure::NoRight { .. } | Failure::Lost { .. }) => {}
            Err(e) => return Err(e),
        }
        Ok(source)
    }

    async fn tell(&mut self, sql: &str) -> Result<()> {
        self.client.batch_execute(sql).await.map_err(|e| said("the connection", &e))
    }

    pub async fn begin(&mut self) -> Result<()> {
        self.tell("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY").await
    }

    pub async fn end(&mut self) -> Result<()> {
        self.tell("ROLLBACK").await
    }

    /// Whether this user could change data, by what the server says of its rights.
    pub const MAY_WRITE: &str = "SELECT count(*) FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        WHERE c.relkind IN ('r', 'p') AND n.nspname NOT IN ('information_schema', 'pg_catalog', 'pg_internal') AND n.nspname NOT LIKE 'pg_temp%' AND n.nspname NOT LIKE 'pg_toast%'
          AND (has_table_privilege(c.oid, 'INSERT') OR has_table_privilege(c.oid, 'UPDATE') OR has_table_privilege(c.oid, 'DELETE'))";

    pub async fn read(&mut self, at: &str, sql: &str, take: &mut dyn Take) -> Result<()> {
        let answer = self.client.simple_query_raw(sql).await.map_err(|e| said(at, &e))?;
        let mut answer = std::pin::pin!(answer);
        while let Some(message) = answer.try_next().await.map_err(|e| said(at, &e))? {
            match message {
                SimpleQueryMessage::RowDescription(columns) => take.headings(&columns.iter().map(|c| c.name().to_string()).collect::<Vec<_>>())?,
                SimpleQueryMessage::Row(row) => {
                    let cells: Result<Vec<_>, _> = (0..row.len()).map(|n| row.try_get(n)).collect();
                    take.row(&cells.map_err(|e| said(at, &e))?)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn refused(to: &Connection, e: &tokio_postgres::Error) -> Failure {
    if let Some(bad) = certificate(to, e) {
        return bad;
    }
    let Some(db) = e.as_db_error() else {
        // The driver has no code for these two, only words.
        let words = std::iter::successors(Some(e as &(dyn std::error::Error + 'static)), |e| e.source()).map(ToString::to_string).collect::<Vec<_>>().join(" ");
        if words.contains("does not support TLS") {
            return Failure::NotEncrypted(to.host.clone());
        }
        if words.contains("authentication method") || words.contains("authenticating") {
            return Failure::SignIn;
        }
        return Failure::Broke { at: "Signing in".into() };
    };
    match db.code() {
        &SqlState::INVALID_PASSWORD => Failure::Password,
        &SqlState::INVALID_AUTHORIZATION_SPECIFICATION => Failure::NotLetIn(to.user.clone()),
        &SqlState::INVALID_CATALOG_NAME => Failure::NoSuchDatabase(to.database.clone()),
        _ => said("Signing in", e),
    }
}

fn said(at: &str, e: &tokio_postgres::Error) -> Failure {
    let at = at.to_string();
    let Some(db) = e.as_db_error() else { return Failure::Broke { at } };
    // Its detail could hold a row, so only the sentence is passed on.
    let said = db.message().to_string();
    match db.code() {
        &SqlState::INSUFFICIENT_PRIVILEGE => Failure::NoRight { at, said },
        &SqlState::UNDEFINED_COLUMN | &SqlState::UNDEFINED_TABLE | &SqlState::INVALID_SCHEMA_NAME => Failure::Lost { at, said },
        _ => Failure::Said { at, said },
    }
}
