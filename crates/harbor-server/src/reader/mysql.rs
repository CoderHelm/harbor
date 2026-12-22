//! MySQL and MariaDB. Every value is taken as the text the database writes.

use std::path::PathBuf;

use futures_util::TryStreamExt;
use sqlx::mysql::{MySqlConnectOptions, MySqlDatabaseError, MySqlRow, MySqlSslMode};
use sqlx::{AssertSqlSafe, Column, ConnectOptions, Either, Executor, MySqlConnection, Row, SqlSafeStr, Statement};
use tokio::net::{TcpStream, UnixListener};
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::{ANSWER, Connection, Failure, REACH, Result, Take, certificate, clear, own_folder, reach, tls};

pub struct Source {
    session: MySqlConnection,
    line: JoinHandle<()>,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.line.abort();
    }
}

/// A door in a folder only this program can open, leading to a server that was already reached. The
/// driver would look the name up again, and could be told another address than the one that was checked.
fn door(mut stream: TcpStream) -> Result<(PathBuf, JoinHandle<()>)> {
    let folder = std::env::temp_dir().join(format!("hb-{}", Uuid::new_v4().simple()));
    own_folder(&folder)?;
    let path = folder.join("s");
    let door = match UnixListener::bind(&path) {
        Ok(door) => door,
        Err(e) => {
            clear(&folder)?;
            return Err(e.into());
        }
    };
    let line = tokio::spawn(async move {
        let come = tokio::time::timeout(REACH, door.accept()).await;
        drop(door);
        if let Err(e) = clear(&folder) {
            tracing::error!(error = %e, "a folder could not be removed");
        }
        if let Ok(Ok((mut driver, _))) = come {
            // How a line ends is told to whoever is waiting for an answer.
            drop(tokio::io::copy_bidirectional(&mut driver, &mut stream).await);
        }
    });
    Ok((path, line))
}

impl Source {
    pub async fn open(to: &Connection) -> Result<Self> {
        // The driver has one word for every way of not getting there, so both are tried by hand first.
        tls(to)?;
        let (path, line) = door(reach(to).await?)?;
        let mut session = MySqlConnectOptions::new()
            .socket(path)
            // The certificate still has to be for this name.
            .host(&to.host)
            .port(to.port)
            .username(&to.user)
            .password(to.password.open())
            .database(&to.database)
            .ssl_mode(MySqlSslMode::VerifyIdentity)
            .disable_statement_logging();
        if let Some(pem) = &to.trust {
            session = session.ssl_ca_from_pem(pem.clone());
        }
        let made = tokio::time::timeout(REACH, session.connect()).await.map_err(|_| Failure::NoAnswer(to.host.clone()))?;
        let mut source = Self { session: made.map_err(|e| refused(to, &e))?, line };
        source.tell("SET SESSION TRANSACTION READ ONLY").await?;
        Ok(source)
    }

    async fn tell(&mut self, sql: &'static str) -> Result<()> {
        self.session.execute(sqlx::raw_sql(sql)).await.map_err(|e| said("the connection", &e))?;
        Ok(())
    }

    pub async fn begin(&mut self) -> Result<()> {
        self.tell("SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ").await?;
        self.tell("START TRANSACTION WITH CONSISTENT SNAPSHOT").await
    }

    pub async fn end(&mut self) -> Result<()> {
        self.tell("ROLLBACK").await
    }

    /// Whether this user could change data, by what the server says of its rights. It does not say what a
    /// role may do, so with a role the answer is null.
    pub const MAY_WRITE: &str = "SELECT CASE
        WHEN EXISTS (SELECT 1 FROM (
            SELECT grantee, privilege_type FROM information_schema.user_privileges
            UNION ALL SELECT grantee, privilege_type FROM information_schema.schema_privileges
            UNION ALL SELECT grantee, privilege_type FROM information_schema.table_privileges) p
          WHERE p.grantee = concat('''', replace(current_user(), '@', '''@'''), '''')
            AND p.privilege_type IN ('INSERT', 'UPDATE', 'DELETE', 'CREATE', 'DROP', 'ALTER')) THEN 1
        WHEN EXISTS (SELECT 1 FROM information_schema.applicable_roles) THEN NULL
        ELSE 0 END";

    /// The SQL was written by `Select`, which lets one plain SELECT through and nothing else.
    pub async fn read(&mut self, at: &str, sql: &str, take: &mut dyn Take) -> Result<()> {
        let mut told = false;
        let mut answer = self.session.fetch_many(sqlx::raw_sql(AssertSqlSafe(sql.to_string())));
        while let Some(next) = tokio::time::timeout(ANSWER, answer.try_next()).await.map_err(|_| Failure::Broke { at: at.into() })?.map_err(|e| said(at, &e))? {
            let Either::Right(row) = next else { continue };
            if !told {
                take.headings(&row.columns().iter().map(|c| c.name().to_string()).collect::<Vec<_>>())?;
                told = true;
            }
            let cells: Result<Vec<Option<&str>>, _> = (0..row.len()).map(|n| cell(&row, n)).collect();
            take.row(&cells.map_err(|e| said(at, &e))?)?;
        }
        drop(answer);
        if !told {
            // An answer without rows does not say its columns here, so they are asked for.
            let asked = self.session.prepare(AssertSqlSafe(sql.to_string()).into_sql_str()).await.map_err(|e| said(at, &e))?;
            take.headings(&asked.columns().iter().map(|c| c.name().to_string()).collect::<Vec<_>>())?;
        }
        Ok(())
    }
}

fn cell(row: &MySqlRow, n: usize) -> Result<Option<&str>, sqlx::Error> {
    row.try_get_unchecked(n)
}

fn refused(to: &Connection, e: &sqlx::Error) -> Failure {
    if let Some(bad) = certificate(to, e) {
        return bad;
    }
    if let sqlx::Error::Tls(why) = e
        && why.to_string().contains("does not support TLS")
    {
        return Failure::NotEncrypted(to.host.clone());
    }
    match number(e) {
        Some(1045) => Failure::Password,
        Some(1130) => Failure::NotLetIn(to.user.clone()),
        Some(1044 | 1049) => Failure::NoSuchDatabase(to.database.clone()),
        Some(_) => said("Signing in", e),
        None if matches!(e, sqlx::Error::Protocol(_) | sqlx::Error::Configuration(_)) => Failure::SignIn,
        None => Failure::Broke { at: "Signing in".into() },
    }
}

fn number(e: &sqlx::Error) -> Option<u16> {
    e.as_database_error().and_then(|e| e.try_downcast_ref::<MySqlDatabaseError>()).map(MySqlDatabaseError::number)
}

fn said(at: &str, e: &sqlx::Error) -> Failure {
    let at = at.to_string();
    let Some(db) = e.as_database_error() else { return Failure::Broke { at } };
    let said = db.message().to_string();
    match number(e) {
        Some(1044 | 1142 | 1143) => Failure::NoRight { at, said },
        Some(1049 | 1054 | 1146) => Failure::Lost { at, said },
        _ => Failure::Said { at, said },
    }
}
