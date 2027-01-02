//! Makes a team. Its name and address are kept for it at once. The rest goes one step at a
//! time, each written down when it is done, so whatever stops it is carried on from there: by
//! the page that asks how far it is, and by the keeper every minute.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use uuid::Uuid;

use super::{Team, Teams, address, allowance, newest, person};
use crate::change::audit;
use crate::directory::{self, Act, PASSWORD, Question, TroubleKind};
use crate::error::{Error, Result};
use crate::mail::{self, Mail};
use crate::signin::Install;
use crate::{auth, db};

/// What somebody tells us about the team they want. Their email is proven before.
pub struct New<'a> {
    pub name: &'a str,
    pub country: &'a str,
    pub address: &'a str,
    pub owner_email: &'a str,
    pub owner_name: &'a str,
    /// The terms they agreed to.
    pub terms: Option<&'a str>,
    /// A hash of the address on the internet it is made from.
    pub made_from: &'a str,
}

/// How long making a team may take before we write to the owner that it is ready.
const SOON: Duration = Duration::seconds(60);
/// An answer about accounts that has not come by now never will.
const LOST_AFTER: Duration = Duration::minutes(2);

enum Step {
    Done,
    /// There may be more to do right away.
    More,
    /// Somebody else is at it, or an answer is still to come.
    Wait,
}

#[derive(sqlx::FromRow)]
struct Making {
    state: String,
    database: Option<String>,
    signs_in: bool,
    asked: Option<Uuid>,
    asked_at: Option<DateTime<Utc>>,
    try_after: DateTime<Utc>,
    owner_email: String,
    owner_name: String,
    created_at: DateTime<Utc>,
}

fn taken() -> Error {
    Error::invalid("address", "Another organization has that address, or one that looks like it. Choose another.")
}

impl Teams {
    /// Whether an address is free. Gives it as it would be kept.
    pub async fn free(&self, wanted: &str) -> Result<String> {
        let address = address::allowed(wanted)?;
        let there: Option<(bool,)> =
            sqlx::query_as("SELECT true FROM platform.team WHERE looks_like = $1 UNION ALL SELECT true FROM platform.team_gone WHERE looks_like = $1 LIMIT 1")
                .bind(address::looks_like(&address))
                .fetch_optional(self.main())
                .await?;
        if there.is_some() { Err(taken()) } else { Ok(address) }
    }

    /// Keeps the name and the address, and begins. Gives the team's id.
    pub async fn begin(&self, new: &New<'_>) -> Result<Uuid> {
        let (name, owner_name) = (new.name.trim(), new.owner_name.trim());
        if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
            return Err(Error::invalid("name", "Give the name of your club or group, up to 100 characters."));
        }
        if owner_name.is_empty() || owner_name.chars().count() > 200 || owner_name.chars().any(char::is_control) {
            return Err(Error::invalid("your_name", "Give your name."));
        }
        if new.country.len() != 2 || !new.country.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(Error::invalid("country", "Choose a country."));
        }
        let address = address::allowed(new.address)?;
        let owner = new.owner_email.trim().to_lowercase();
        let mut tx = self.main().begin().await?;
        // One at a time for each person, so the count holds.
        sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(db::lock_key(&format!("teams of {owner}"))).execute(&mut *tx).await?;
        // The answer to an earlier press may have been lost. Its team is the one they want, and not an address that somebody has taken.
        let there = "SELECT id FROM platform.team WHERE owner_email = $1 AND address = $2 AND name = $3 AND state IN ('making', 'open')";
        if let Some((id,)) = sqlx::query_as(there).bind(&owner).bind(&address).bind(name).fetch_optional(&mut *tx).await? {
            return Ok(id);
        }
        let (made,): (i64,) = sqlx::query_as("SELECT count(*) FROM platform.team WHERE owner_email = $1 AND state IN ('making', 'open')")
            .bind(&owner)
            .fetch_one(&mut *tx)
            .await?;
        allowance::one_more(made)?;
        let (near,): (i64,) = sqlx::query_as("SELECT count(*) FROM platform.team WHERE made_from = $1 AND created_at > now() - interval '1 day'")
            .bind(new.made_from)
            .fetch_one(&mut *tx)
            .await?;
        allowance::one_more_from(near)?;
        let (gone,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM platform.team_gone WHERE looks_like = $1)")
            .bind(address::looks_like(&address))
            .fetch_one(&mut *tx)
            .await?;
        if gone {
            return Err(taken());
        }
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO platform.team (id, name, country, address, looks_like, owner_email, owner_name, terms, made_from) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
            .bind(id)
            .bind(name)
            .bind(new.country)
            .bind(&address)
            .bind(address::looks_like(&address))
            .bind(&owner)
            .bind(owner_name)
            .bind(new.terms)
            .bind(new.made_from)
            .execute(&mut *tx)
            .await
            .map_err(|e| match e.as_database_error() {
                Some(d) if d.is_unique_violation() => taken(),
                _ => e.into(),
            })?;
        tx.commit().await?;
        Ok(id)
    }

    /// Does what is left to do for a new team, as far as it goes now. Says whether it is open.
    pub async fn carry_on(self: &Arc<Self>, id: Uuid) -> Result<bool> {
        loop {
            match self.step(id).await? {
                Step::Done => return Ok(true),
                Step::Wait => return Ok(false),
                Step::More => {}
            }
        }
    }

    async fn step(self: &Arc<Self>, id: Uuid) -> Result<Step> {
        let mut tx = self.main().begin().await?;
        let (mine,): (bool,) = sqlx::query_as("SELECT pg_try_advisory_xact_lock($1)").bind(db::lock_key(&format!("team {id}"))).fetch_one(&mut *tx).await?;
        if !mine {
            return Ok(Step::Wait);
        }
        let row: Making = sqlx::query_as(
            "SELECT state, database, sign_in IS NOT NULL AS signs_in, asked, asked_at, try_after, owner_email, owner_name, created_at FROM platform.team WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Error::not_found("team"))?;
        if row.state != "making" {
            return Ok(if row.state == "open" { Step::Done } else { Step::Wait });
        }

        if row.database.is_none() {
            let ready: Option<(String,)> = sqlx::query_as(
                "UPDATE platform.team_database SET state = 'taken' WHERE name = (SELECT name FROM platform.team_database
                   WHERE state = 'ready' AND version >= $1 ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING name",
            )
            .bind(newest())
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((name,)) = &ready {
                sqlx::query("UPDATE platform.team SET database = $2 WHERE id = $1").bind(id).bind(name).execute(&mut *tx).await?;
            }
            tx.commit().await?;
            self.ask_keeper().await?;
            return Ok(if ready.is_some() { Step::More } else { Step::Wait });
        }

        let row_of_team = sqlx::query_as(db::fixed(format!("{} WHERE t.id = $1", super::ROW))).bind(id).fetch_one(&mut *tx).await?;
        let team = self.team(row_of_team)?.ok_or_else(|| Error::Broken(anyhow::anyhow!("a team has no database")))?;
        let app = self.app(team.clone()).await?;

        if !row.signs_in {
            let Some(asked) = row.asked else {
                if row.try_after > Utc::now() {
                    return Ok(Step::Wait);
                }
                let asked = Uuid::now_v7();
                sqlx::query("UPDATE platform.team SET asked = $2, asked_at = now() WHERE id = $1").bind(id).bind(asked).execute(&mut *tx).await?;
                tx.commit().await?;
                app.ask(asked, Question::Open { origin: team.origin.clone(), name: team.name.clone() }).await?;
                return Ok(Step::More);
            };
            let Some(answer) = directory::answer_to(&app.files, asked).await? else {
                if row.asked_at.is_some_and(|t| t < Utc::now() - LOST_AFTER) {
                    sqlx::query("UPDATE platform.team SET asked = NULL WHERE id = $1").bind(id).execute(&mut *tx).await?;
                    tx.commit().await?;
                    return Ok(Step::More);
                }
                return Ok(Step::Wait);
            };
            let made = match answer.trouble {
                Some(trouble) => {
                    tracing::warn!(team = %team.address, why = trouble.text, "the accounts of a team are not made yet");
                    // Too many at once passes by itself. Anything else needs somebody to look.
                    let wait = if trouble.kind == TroubleKind::Unreachable { 20.0 } else { 300.0 };
                    sqlx::query("UPDATE platform.team SET asked = NULL, problem = $2, try_after = now() + make_interval(secs => $3) WHERE id = $1")
                        .bind(id)
                        .bind(trouble.text)
                        .bind(wait)
                        .execute(&mut *tx)
                        .await?;
                    false
                }
                None => {
                    let sign_in = Install { password: answer.page, links: self.parts.main.sign_in.links, first_admin: None };
                    sqlx::query("UPDATE platform.team SET asked = NULL, problem = NULL, sign_in = $2 WHERE id = $1")
                        .bind(id)
                        .bind(serde_json::to_value(sign_in)?)
                        .execute(&mut *tx)
                        .await?;
                    true
                }
            };
            tx.commit().await?;
            directory::forget_answer(&app.files, asked).await?;
            return Ok(if made { Step::More } else { Step::Wait });
        }

        let mut own = app.pool.begin().await?;
        let owner = auth::ensure_staff(&mut own, &row.owner_email, &row.owner_name).await?;
        if auth::first_administrator(&mut own, owner).await? {
            if team.sign_in.password.is_some() {
                let asked = Uuid::now_v7();
                sqlx::query("UPDATE platform.staff_user SET invited_to = $2, asked = $3, invitation_asked = $3 WHERE id = $1")
                    .bind(owner)
                    .bind(PASSWORD)
                    .bind(asked)
                    .execute(&mut *own)
                    .await?;
                // Asked before it is saved. Asked twice it finds the account it made, and sends no second email.
                app.ask(asked, Question::Account { act: Act::Invite, username: row.owner_email.clone(), name: row.owner_name.clone(), letter: None }).await?;
            }
            let actor = json!({ "kind": "harbor", "name": "Harbor" });
            audit(&mut own, &actor, "team.made", ("team", id), None, None, Some(json!({ "name": team.name, "address": team.origin }))).await?;
        }
        sqlx::query("UPDATE messages.setup SET address = $1").bind(&team.origin).execute(&mut *own).await?;
        own.commit().await?;
        sqlx::query("INSERT INTO platform.team_person (team_id, email_hash) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(id)
            .bind(person(&row.owner_email))
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE platform.team SET state = 'open', opened_at = now(), problem = NULL WHERE id = $1").bind(id).execute(&mut *tx).await?;
        tx.commit().await?;
        tracing::info!(team = %team.address, seconds = (Utc::now() - row.created_at).num_seconds(), "a team is open");
        if Utc::now() - row.created_at > SOON {
            let front = self.base().front();
            let text = format!("{} is ready.\n\nOpen it here:\n{front}\n\nIts own address is {}.\n", team.name, team.origin);
            mail::send(&self.parts.main.files, &Mail { to: row.owner_email, subject: format!("{} is ready", team.name), text }).await?;
        }
        Ok(Step::Done)
    }

    /// Where whoever is at the front door goes to be in this team. Its owner is let in once by a link.
    /// After that, and for everybody else, it is the sign-in page of the team.
    pub(crate) async fn way_in(&self, team: Arc<Team>, email: &str) -> Result<String> {
        let origin = team.origin.clone();
        let owner: Option<(String,)> = sqlx::query_as("SELECT owner_name FROM platform.team WHERE id = $1 AND owner_email = $2")
            .bind(team.id)
            .bind(email)
            .fetch_optional(self.main())
            .await?;
        let Some((name,)) = owner else { return Ok(origin) };
        let app = self.app(team).await?;
        let mut tx = app.pool.begin().await?;
        // Two at once make one link: the second finds the first one's and takes its place.
        let new: Option<(Uuid,)> = sqlx::query_as(
            "SELECT u.id FROM platform.staff_user u JOIN platform.administrator a ON a.id = u.id WHERE lower(u.email) = $1 AND u.last_sign_in_at IS NULL FOR UPDATE OF u",
        )
        .bind(email)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((id,)) = new else { return Ok(origin) };
        sqlx::query("DELETE FROM platform.sign_in_link WHERE staff_user_id = $1").bind(id).execute(&mut *tx).await?;
        tx.commit().await?;
        let (token, _) = auth::sign_in_link(&app.pool, email, &name).await?;
        Ok(format!("{origin}/sign-in#{token}"))
    }
}
