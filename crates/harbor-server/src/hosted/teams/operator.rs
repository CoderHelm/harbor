//! What whoever runs the server can do from outside: see which teams there are, close one, open
//! it again, and go in to help when an administrator of the team lets them. It never reads
//! anything from a team's database. Everything done to a team is written down with who did it.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

use super::copies::{Copied, Restored};
use super::{Teams, help, person};
use crate::change::audit;
use crate::error::{Error, Result};
use crate::mail;

#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Ask {
    List,
    /// Nobody gets in any more, and nothing is thrown away.
    Close {
        team: String,
        by: String,
    },
    Open {
        team: String,
        by: String,
    },
    /// A link in, for as long as the team lets us.
    Help {
        team: String,
        by: String,
    },
    /// Let somebody make a team while sign up is closed.
    Invite {
        email: String,
        by: String,
    },
    Copies {
        team: String,
    },
    /// Put one team back. `from` is the id of a copy, `before` to take back the last restore, or the
    /// address of another server that AWS brought back as it was at some second.
    Restore {
        team: String,
        by: String,
        from: String,
    },
}

#[derive(Debug, Serialize, FromRow)]
pub struct Listed {
    pub id: Uuid,
    pub name: String,
    pub country: String,
    pub address: String,
    pub state: String,
    /// The last database change it has.
    pub version: Option<i64>,
    pub bytes: Option<i64>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
    /// Why it could not be made or updated.
    pub problem: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Told {
    Teams { newest: i64, teams: Vec<Listed> },
    Done { team: String, state: &'static str },
    Link { url: String, until: DateTime<Utc> },
    Copies { copies: Vec<Copied>, restores: Vec<Restored> },
    Asked { restore: Uuid },
    Invited { invited: String, url: String },
}

impl Teams {
    pub async fn operate(self: &Arc<Self>, ask: Ask) -> Result<Told> {
        match ask {
            Ask::List => {
                let teams = sqlx::query_as(
                    "SELECT t.id, t.name, t.country::text, t.address, t.state, d.version, d.bytes, t.last_used_at, t.created_at, t.closed_at, COALESCE(d.problem, t.problem) AS problem
                     FROM platform.team t LEFT JOIN platform.team_database d ON d.name = t.database ORDER BY t.address",
                )
                .fetch_all(self.main())
                .await?;
                Ok(Told::Teams { newest: super::newest(), teams })
            }
            Ask::Close { team, by } => self.turn_to(team, by, "open", "closed").await,
            Ask::Open { team, by } => self.turn_to(team, by, "closed", "open").await,
            Ask::Help { team, by } => self.help_link(&team, &by).await,
            Ask::Invite { email, by } => {
                let email = email.trim().to_lowercase();
                if !mail::good_address(&email) {
                    return Err(Error::invalid("email", "That does not look like an email address."));
                }
                if by.trim().is_empty() {
                    return Err(Error::invalid("by", "Say who does this."));
                }
                sqlx::query("INSERT INTO platform.team_invite (email_hash, by) VALUES ($1, $2) ON CONFLICT (email_hash) DO NOTHING")
                    .bind(person(&email))
                    .bind(by.trim())
                    .execute(self.main())
                    .await?;
                Ok(Told::Invited { invited: email, url: self.base().front() })
            }
            Ask::Copies { team } => {
                let id = self.named(&team).await?;
                let copies = sqlx::query_as(
                    "SELECT id, made_at, rows, bytes, proved_at, proved_seconds FROM platform.team_copy WHERE team_id = $1 ORDER BY made_at DESC",
                )
                .bind(id)
                .fetch_all(self.main())
                .await?;
                let restores = sqlx::query_as(
                    "SELECT id, source, practice, by, state, asked_at, ended_at, problem FROM platform.team_restore WHERE team_id = $1 ORDER BY asked_at DESC LIMIT 50",
                )
                .bind(id)
                .fetch_all(self.main())
                .await?;
                Ok(Told::Copies { copies, restores })
            }
            Ask::Restore { team, by, from } => self.ask_restore(&team, &by, from.trim()).await,
        }
    }

    async fn named(&self, address: &str) -> Result<Uuid> {
        let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM platform.team WHERE address = $1").bind(address).fetch_optional(self.main()).await?;
        id.ok_or_else(|| Error::not_found("team"))
    }

    async fn ask_restore(self: &Arc<Self>, address: &str, by: &str, from: &str) -> Result<Told> {
        let team = self.named(address).await?;
        let mut tx = self.main().begin().await?;
        let source = if from == "before" {
            let kept: Option<String> = sqlx::query_scalar(
                "SELECT d.name FROM platform.team_restore r JOIN platform.team_database d ON d.name = r.replaced AND d.state = 'kept'
                 WHERE r.team_id = $1 ORDER BY r.ended_at DESC LIMIT 1",
            )
            .bind(team)
            .fetch_optional(&mut *tx)
            .await?;
            kept.ok_or_else(|| Error::conflict("There is no restore of that team to take back."))?
        } else if let Ok(copy) = Uuid::parse_str(from) {
            let theirs: Option<bool> =
                sqlx::query_scalar("SELECT true FROM platform.team_copy WHERE id = $1 AND team_id = $2").bind(copy).bind(team).fetch_optional(&mut *tx).await?;
            theirs.ok_or_else(|| Error::not_found("copy"))?;
            copy.to_string()
        } else if from.contains('.') {
            from.to_string()
        } else {
            return Err(Error::invalid("from", "Give the id of a copy, the word before, or the address of a server that was brought back."));
        };
        let restore = Uuid::now_v7();
        sqlx::query("INSERT INTO platform.team_restore (id, team_id, source, practice, by) VALUES ($1, $2, $3, false, $4)")
            .bind(restore)
            .bind(team)
            .bind(&source)
            .bind(by)
            .execute(&mut *tx)
            .await
            .map_err(|e| match e.as_database_error() {
                Some(d) if d.is_unique_violation() => Error::conflict("That team is being put back already."),
                _ => e.into(),
            })?;
        write_down(&mut tx, team, by, &format!("asked to put it back from {source}")).await?;
        tx.commit().await?;
        self.ask_keeper().await?;
        Ok(Told::Asked { restore })
    }

    async fn turn_to(self: &Arc<Self>, team: String, by: String, from: &str, to: &'static str) -> Result<Told> {
        let mut tx = self.main().begin().await?;
        let id: Option<(Uuid,)> = sqlx::query_as(
            "UPDATE platform.team SET state = $3, closed_at = CASE WHEN $3 = 'closed' THEN now() END, ends_at = NULL, ended_by = NULL,
               warned_at = NULL, quiet_after = now() + interval '23 days' WHERE address = $1 AND state = $2 RETURNING id",
        )
        .bind(&team)
        .bind(from)
        .bind(to)
        .fetch_optional(&mut *tx)
        .await?;
        let (id,) = id.ok_or_else(|| Error::conflict(format!("There is no team {team} that is {from}.")))?;
        write_down(&mut tx, id, &by, to).await?;
        // A team whose database does not answer can still be closed. Then only the list of this server says so.
        let line = self.line(id, &by, if to == "closed" { "team.closed" } else { "team.opened" }).await;
        tx.commit().await?;
        match line {
            Ok(line) => line.commit().await?,
            Err(e) => tracing::error!(team, error = %e, "the team cannot read who closed or opened it"),
        }
        Ok(Told::Done { team, state: to })
    }

    /// A line for the activity of the team, to be saved once the change is.
    async fn line(self: &Arc<Self>, id: Uuid, by: &str, action: &str) -> Result<Transaction<'static, Postgres>> {
        let team = self.known(id).await?.map(|row| self.team(row)).transpose()?.flatten().ok_or_else(|| Error::not_found("team"))?;
        let mut tx = self.app(team).await?.pool.begin().await?;
        audit(&mut tx, &json!({ "kind": "harbor", "name": help::NAME }), action, ("team", id), None, None, Some(json!({ "by": by }))).await?;
        Ok(tx)
    }

    async fn help_link(self: &Arc<Self>, address: &str, by: &str) -> Result<Told> {
        let id: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM platform.team WHERE address = $1").bind(address).fetch_optional(self.main()).await?;
        let (id,) = id.ok_or_else(|| Error::not_found("team"))?;
        let team = self.open(id).await?.ok_or_else(|| Error::conflict("That team is not open."))?;
        let origin = team.origin.clone();
        let app = self.app(team).await?;
        let mut tx = app.pool.begin().await?;
        let (token, until) = help::link(&mut tx).await?;
        // The team reads this in its own activity.
        audit(&mut tx, &json!({ "kind": "harbor", "name": help::NAME }), "help.used", ("team", id), None, None, Some(json!({ "by": by }))).await?;
        tx.commit().await?;
        let mut main = self.main().begin().await?;
        write_down(&mut main, id, by, "went in to help").await?;
        main.commit().await?;
        Ok(Told::Link { url: format!("{origin}/sign-in#{token}"), until })
    }
}

pub(super) async fn write_down(db: &mut sqlx::PgConnection, team: Uuid, by: &str, did: &str) -> Result<()> {
    if by.trim().is_empty() {
        return Err(Error::invalid("by", "Say who does this."));
    }
    sqlx::query("INSERT INTO platform.team_log (id, team_id, by, did) VALUES ($1, $2, $3, $4)")
        .bind(Uuid::now_v7())
        .bind(team)
        .bind(by)
        .bind(did)
        .execute(db)
        .await?;
    Ok(())
}
