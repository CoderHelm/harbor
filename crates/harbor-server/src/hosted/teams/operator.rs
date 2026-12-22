//! What whoever runs the server can do from outside: see which teams there are, close one, open
//! it again, and go in to help when an administrator of the team lets them. It never reads
//! anything from a team's database. Everything done to a team is written down with who did it.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use super::{Teams, help};
use crate::change::audit;
use crate::error::{Error, Result};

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
        }
    }

    async fn turn_to(&self, team: String, by: String, from: &str, to: &'static str) -> Result<Told> {
        let mut tx = self.main().begin().await?;
        let id: Option<(Uuid,)> = sqlx::query_as(
            "UPDATE platform.team SET state = $3, closed_at = CASE WHEN $3 = 'closed' THEN now() END WHERE address = $1 AND state = $2 RETURNING id",
        )
        .bind(&team)
        .bind(from)
        .bind(to)
        .fetch_optional(&mut *tx)
        .await?;
        let (id,) = id.ok_or_else(|| Error::conflict(format!("There is no team {team} that is {from}.")))?;
        write_down(&mut tx, id, &by, to).await?;
        tx.commit().await?;
        Ok(Told::Done { team, state: to })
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

async fn write_down(db: &mut sqlx::PgConnection, team: Uuid, by: &str, did: &str) -> Result<()> {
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
