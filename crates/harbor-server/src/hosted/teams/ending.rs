//! How a team ends: when its administrator closes it, when nobody ever used it, or when it could
//! not be made. A closed team is kept for a month and can be opened again. After that everything
//! it had is thrown away, one part after another, and whatever stops that is carried on from there.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;

use super::{ROW, Teams, person};
use crate::billing::put_back;
use crate::change::audit;
use crate::directory::{self, Question};
use crate::error::{Error, Result};
use crate::files::{Files, TEAM_KINDS};
use crate::mail::{self, Mail};
use crate::{db, demo};

/// Days a closed team is kept.
pub const KEPT_DAYS: i32 = 30;
/// A team nobody used gets a warning after so many days, and is closed so many days after that.
const QUIET_DAYS: i32 = 23;
const WARNED_DAYS: i32 = 7;

fn day(at: DateTime<Utc>) -> String {
    at.format("%-d %B %Y").to_string()
}

#[derive(sqlx::FromRow)]
struct Quiet {
    id: Uuid,
    name: String,
    address: String,
    database: String,
    owner_email: String,
    last: DateTime<Utc>,
    warned_at: Option<DateTime<Utc>>,
    invented: bool,
}

#[derive(sqlx::FromRow)]
struct Last {
    name: String,
    address: String,
    looks_like: String,
    database: Option<String>,
    owner_email: String,
    created_at: DateTime<Utc>,
    opened_at: Option<DateTime<Utc>>,
    ended_by: Option<String>,
    asked: Option<Uuid>,
    asked_at: Option<DateTime<Utc>>,
}

impl Teams {
    async fn write_to(&self, to: &str, subject: String, text: String) -> Result<()> {
        Ok(mail::send(&self.parts.main.files, &Mail { to: to.into(), subject, text }).await?)
    }

    /// Lets nobody in from now on, and says when everything is thrown away.
    pub(super) async fn close_down(&self, id: Uuid, by: &str, tell: &str) -> Result<DateTime<Utc>> {
        let closed: Option<(String, DateTime<Utc>, String)> = sqlx::query_as(
            "UPDATE platform.team SET state = 'closed', closed_at = now(), ends_at = now() + make_interval(days => $3), ended_by = $2
             WHERE id = $1 AND state = 'open' RETURNING name, ends_at, owner_email",
        )
        .bind(id)
        .bind(by)
        .bind(KEPT_DAYS)
        .fetch_optional(self.main())
        .await?;
        let (name, ends_at, owner) = closed.ok_or_else(|| Error::conflict("This organization is closed already."))?;
        self.end_pages_or_later(id).await;
        let text = format!(
            "{name} is closed. Nobody can sign in any more.\n\nOn {} everything in it is deleted. Until then an administrator can open it again, here:\n{}\n",
            day(ends_at),
            self.base().front()
        );
        for to in if tell == owner { vec![tell] } else { vec![tell, owner.as_str()] } {
            self.write_to(to, format!("{name} is closed"), text.clone()).await?;
        }
        Ok(ends_at)
    }

    /// Opens a team again that its own administrator closed, or that was closed because nobody used it.
    pub(super) async fn open_again(self: &Arc<Self>, id: Uuid, email: &str) -> Result<()> {
        let row: Option<super::Row> = sqlx::query_as(db::fixed(format!("{ROW} WHERE t.id = $1 AND t.state = 'closed' AND t.ends_at > now()")))
            .bind(id)
            .fetch_optional(self.main())
            .await?;
        let team = row.map(|r| self.team(r)).transpose()?.flatten().ok_or_else(|| Error::conflict("This organization cannot be opened again."))?;
        let app = self.app(team).await?;
        let staff: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT u.id, u.name FROM platform.staff_user u JOIN platform.administrator a ON a.id = u.id WHERE lower(u.email) = $1 AND u.disabled_at IS NULL",
        )
        .bind(email)
        .fetch_optional(&app.pool)
        .await?;
        let (staff, name) = staff.ok_or_else(|| Error::forbidden("Only an administrator of the organization can open it again."))?;
        let opened = sqlx::query(
            "UPDATE platform.team SET state = 'open', closed_at = NULL, ends_at = NULL, ended_by = NULL, warned_at = NULL, last_used_at = now(),
               quiet_after = now() + make_interval(days => $2), copy_after = now() WHERE id = $1 AND state = 'closed' AND ends_at > now()",
        )
        .bind(id)
        .bind(QUIET_DAYS)
        .execute(self.main())
        .await?;
        if opened.rows_affected() == 1 {
            let mut db = app.pool.acquire().await?;
            audit(&mut db, &json!({ "kind": "staff", "id": staff, "name": name }), "team.opened", ("team", id), None, None, None).await?;
            put_back::wait(&mut db, "closed").await?;
        }
        Ok(())
    }

    /// Everything about ending that is due now. One team that fails does not hold up the others.
    pub(super) async fn end_what_is_over(self: &Arc<Self>) -> anyhow::Result<()> {
        let quiet: Vec<Quiet> = sqlx::query_as(
            "SELECT id, name, address, database, owner_email, COALESCE(last_used_at, opened_at) AS last, warned_at, invented
             FROM platform.team WHERE state = 'open' AND quiet_after <= now() ORDER BY quiet_after LIMIT 20",
        )
        .fetch_all(self.main())
        .await?;
        for team in quiet {
            if let Err(e) = self.look_at_quiet(&team).await {
                tracing::error!(team = %team.address, error = %e, "it is not known whether a team is used");
                sqlx::query("UPDATE platform.team SET quiet_after = now() + interval '1 day' WHERE id = $1").bind(team.id).execute(self.main()).await?;
            }
        }
        // One that could not be made in a day never will. Its address is free again after this.
        sqlx::query(
            "UPDATE platform.team SET state = 'ending', asked = NULL, asked_at = NULL, try_after = now(), ended_by = COALESCE(ended_by, 'Harbor')
             WHERE (state = 'closed' AND ends_at <= now()) OR (state = 'making' AND created_at < now() - interval '1 day')",
        )
        .execute(self.main())
        .await?;
        // What could not be ended when a team was closed.
        let paying: Vec<Uuid> = sqlx::query_scalar(
            "UPDATE platform.team SET try_after = now() + interval '1 hour' WHERE state = 'closed' AND try_after <= now()
               AND EXISTS (SELECT 1 FROM platform.provider_claim c WHERE c.team_id = team.id) RETURNING id",
        )
        .fetch_all(self.main())
        .await?;
        for id in paying {
            self.end_pages_or_later(id).await;
        }
        let ending: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.team WHERE state = 'ending' AND try_after <= now() ORDER BY try_after LIMIT 20")
            .fetch_all(self.main())
            .await?;
        for id in ending {
            loop {
                match self.throw_away(id).await {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        tracing::error!(alarm = "team_end", team = %id, error = %e, "a team could not be thrown away yet");
                        sqlx::query("UPDATE platform.team SET try_after = now() + interval '1 hour', asked = NULL WHERE id = $1")
                            .bind(id)
                            .execute(self.main())
                            .await?;
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// What cannot be asked now is tried again every hour.
    pub(super) async fn end_pages_or_later(&self, id: Uuid) {
        if let Err(e) = Box::pin(self.end_pages(id)).await {
            tracing::error!(team = %id, error = %e, "the pages to pay on of a closed team are not all ended yet");
        }
    }

    /// A team without a club of its own that nobody opened for weeks is told, and then closed.
    async fn look_at_quiet(&self, team: &Quiet) -> Result<()> {
        let pool = db::connect(self.owner(&team.database), 1).await?;
        let there = sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM platform.club)").fetch_one(&pool).await;
        pool.close().await;
        let next = |days: i32, warned: bool| {
            sqlx::query("UPDATE platform.team SET quiet_after = now() + make_interval(days => $2), warned_at = CASE WHEN $3 THEN now() END WHERE id = $1")
                .bind(team.id)
                .bind(days)
                .bind(warned)
        };
        let quiet = (Utc::now() - team.last).num_days() as i32;
        if there? && !team.invented {
            next(QUIET_DAYS, false).execute(self.main()).await?;
        } else if quiet < QUIET_DAYS {
            next((QUIET_DAYS - quiet).max(1), false).execute(self.main()).await?;
        } else if team.warned_at.is_none() {
            next(WARNED_DAYS, true).execute(self.main()).await?;
            let text = format!(
                "Nobody has used {} on Harbor for a while, and it has no club yet.\n\nTo keep it, open it in the next {WARNED_DAYS} days:\n{}\n\nOtherwise it is closed then, and deleted {KEPT_DAYS} days after that.\n",
                team.name,
                self.base().front()
            );
            self.write_to(&team.owner_email, format!("Do you still need {}?", team.name), text).await?;
        } else {
            self.close_down(team.id, "Harbor", &team.owner_email).await?;
            self.with_word(team.id, "team.closed", "Harbor", self.main().begin().await?).await?;
        }
        Ok(())
    }

    /// One step of throwing a team away. Says whether there may be more to do right now.
    async fn throw_away(self: &Arc<Self>, id: Uuid) -> Result<bool> {
        let mut tx = self.main().begin().await?;
        let (mine,): (bool,) = sqlx::query_as("SELECT pg_try_advisory_xact_lock($1)").bind(db::lock_key(&format!("team {id}"))).fetch_one(&mut *tx).await?;
        if !mine {
            return Ok(false);
        }
        let row: Option<Last> = sqlx::query_as(
            "SELECT name, address, looks_like, database, owner_email, created_at, opened_at, ended_by, asked, asked_at FROM platform.team WHERE id = $1 AND state = 'ending'",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else { return Ok(false) };

        // The accounts and the secrets first. Before it had a database a team had neither.
        if row.database.is_some() {
            let known: super::Row = sqlx::query_as(db::fixed(format!("{ROW} WHERE t.id = $1"))).bind(id).fetch_one(&mut *tx).await?;
            let team = self.team(known)?.ok_or_else(|| Error::Broken(anyhow::anyhow!("a team has no database")))?;
            let app = self.app(team).await?;
            self.forget_keys(&app, id).await?;
            let Some(asked) = row.asked else {
                let asked = Uuid::now_v7();
                sqlx::query("UPDATE platform.team SET asked = $2, asked_at = now() WHERE id = $1").bind(id).bind(asked).execute(&mut *tx).await?;
                tx.commit().await?;
                app.ask(asked, Question::Close).await?;
                return Ok(true);
            };
            let Some(answer) = directory::answer_to(&app.files, asked).await? else {
                if row.asked_at.is_some_and(|t| t < Utc::now() - chrono::Duration::minutes(5)) {
                    sqlx::query("UPDATE platform.team SET asked = NULL WHERE id = $1").bind(id).execute(&mut *tx).await?;
                    tx.commit().await?;
                }
                return Ok(false);
            };
            if let Some(trouble) = answer.trouble {
                return Err(Error::Broken(anyhow::anyhow!(trouble.text)));
            }
        }

        // Its files, with the rights of the team, which reach no other.
        let (main, own) = (&self.parts.main.files, (self.parts.files_of)(id).await?);
        for kind in TEAM_KINDS {
            clear(main, &own, &format!("{kind}/{id}")).await?;
        }
        own.remove(&format!("directory/public/{id}.json")).await?;
        for kind in ["data", "pictures"] {
            clear(main, main, &format!("copies/{kind}/{id}")).await?;
        }

        // And what is written down about it. Its databases go in the keeper's next round.
        sqlx::query(
            "UPDATE platform.team_database SET state = 'ending', ends_at = NULL WHERE name = $2
               OR name IN (SELECT replaced FROM platform.team_restore WHERE team_id = $1 AND replaced IS NOT NULL)",
        )
        .bind(id)
        .bind(&row.database)
        .execute(&mut *tx)
        .await?;
        if let Some(opened) = row.opened_at {
            // Nobody gets this address again: people and programs may still go there.
            sqlx::query("INSERT INTO platform.team_gone (id, name, address, looks_like, opened_at, ended_by) VALUES ($1, $2, $3, $4, $5, $6)")
                .bind(id)
                .bind(&row.name)
                .bind(&row.address)
                .bind(&row.looks_like)
                .bind(opened)
                .bind(row.ended_by.as_deref().unwrap_or("Harbor"))
                .execute(&mut *tx)
                .await?;
        }
        for table in ["team_person", "team_job", "team_copy", "team_restore", "team_log"] {
            sqlx::query(db::fixed(format!("DELETE FROM platform.{table} WHERE team_id = $1"))).bind(id).execute(&mut *tx).await?;
        }
        sqlx::query("DELETE FROM platform.team WHERE id = $1").bind(id).execute(&mut *tx).await?;
        tx.commit().await?;
        self.open.lock().await.retain(|o| o.team != id);
        tracing::info!(team = %row.address, "a team is thrown away");
        let (subject, text) = if row.opened_at.is_some() {
            let text = format!("Everything in {} is deleted. The server's own backups forget it 35 days from now.\n", row.name);
            (format!("{} is deleted", row.name), text)
        } else {
            let text = format!(
                "Harbor could not finish making {}, begun on {}. Nothing of it is left.\n\nYou can make it again, with the same address:\n{}\n",
                row.name,
                day(row.created_at),
                self.base().front()
            );
            (format!("{} could not be made", row.name), text)
        };
        self.write_to(&row.owner_email, subject, text).await?;
        Ok(false)
    }

    /// Whether somebody may make a team here: anybody while sign up is open, and otherwise who was invited.
    pub(super) async fn may_make(&self, email: &str) -> Result<bool> {
        if self.parts.sign_up {
            return Ok(true);
        }
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM platform.team_invite WHERE email_hash = $1)").bind(person(email)).fetch_one(self.main()).await?)
    }

    /// Puts invented people in a team that has none of its own, or takes them out again. The keeper does it.
    pub(super) async fn ask_for_invented(self: &Arc<Self>, id: Uuid, by: &str, want: bool) -> Result<()> {
        let (invented,): (bool,) = sqlx::query_as("SELECT invented FROM platform.team WHERE id = $1").bind(id).fetch_one(self.main()).await?;
        if invented == want {
            return Err(Error::conflict(if want { "The invented people are here already." } else { "There are no invented people here." }));
        }
        sqlx::query("INSERT INTO platform.team_restore (id, team_id, source, practice, by) VALUES ($1, $2, $3, false, $4)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(if want { "invented" } else { "empty" })
            .bind(by)
            .execute(self.main())
            .await
            .map_err(|e| match e.as_database_error() {
                Some(d) if d.is_unique_violation() => Error::conflict("Harbor is at it already."),
                _ => e.into(),
            })?;
        self.ask_keeper().await
    }
}

/// Removes every file below a place that `sees` can list, with the rights of `may`.
async fn clear(sees: &Files, may: &Files, place: &str) -> anyhow::Result<()> {
    if let Files::Folder(_) = sees {
        return sees.remove_under(place).await;
    }
    for key in sees.list(place).await? {
        may.remove(&key).await?;
    }
    Ok(())
}

/// Whether there is something here that somebody would miss: a club, a person, or what is written for the website.
pub(super) async fn has_begun(pool: &sqlx::PgPool) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM platform.club) OR EXISTS (SELECT 1 FROM people.person) OR EXISTS (SELECT 1 FROM catalog.item) OR EXISTS (SELECT 1 FROM catalog.image)";
    Ok(sqlx::query_scalar(sql).fetch_one(pool).await?)
}

/// Whether what is in this database was invented by Harbor.
pub(super) async fn is_invented(pool: &sqlx::PgPool) -> Result<bool> {
    demo::was_filled(pool).await
}
