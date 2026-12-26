//! A copy of each team every day, and putting one team back as it was. The others are never
//! touched: a restore goes into a database of its own, is proven there, and only then takes the
//! place of the one the team has. That one is kept for a month, so a restore can be taken back.
//!
//! Who may come in is not put back. It stays as it is now, or somebody who was sent away since
//! would be back in. So do the list of who did what, and the events, which were sent and are not sent again. No
//! message that waited then goes out now, and nobody who asked to be left alone since is written to.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::migrate::Migrator;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use super::ending::{has_begun, is_invented};
use super::{Team, Teams, newest};
use crate::app::{App, Work};
use crate::change::audit;
use crate::files::Files;
use crate::{copy, db, demo, routing};

/// Taken from the team as it is now.
const NOW: &[&str] = &[
    "messages.address_stop",
    "messages.reminded",
    "platform.api_key",
    "platform.audit_log",
    "platform.audit_seal",
    "platform.club_region",
    "platform.emergency_use",
    "platform.group_over",
    "platform.group_rule",
    "platform.help_grant",
    "platform.outbox_event",
    "platform.region",
    "platform.role",
    "platform.role_grant",
    "platform.role_over",
    "platform.sign_in_provider",
    "platform.sign_in_setting",
    "platform.staff_identity",
    "platform.staff_user",
];
/// A machine at a door keeps the key it has now, and one that was switched off since stays off. The rest of
/// its row is put back, because it stands beside a door that may not have been there yet.
const MACHINES: &str = "SELECT id, pair_hash, pair_expires_at, paired_at, key_hash, switched_off_at, switched_off_why, last_sequence FROM access.machine";
#[derive(FromRow)]
struct Machine {
    id: Uuid,
    pair_hash: Option<String>,
    pair_expires_at: Option<DateTime<Utc>>,
    paired_at: Option<DateTime<Utc>>,
    key_hash: Option<String>,
    switched_off_at: Option<DateTime<Utc>>,
    switched_off_why: Option<String>,
    last_sequence: i64,
}
/// Taken as well when the invented people come or go, so nobody has to sign in again.
const SESSIONS: &[&str] = &["platform.sign_in_link", "platform.staff_session"];
/// About how many people are invented for a team that looks around.
const INVENTED: usize = 600;
/// Restores that were cut off this often are given up.
const TRIES: i32 = 3;
/// Neither a copy nor a restore begins with less time than this.
const NEEDS: Duration = Duration::from_secs(300);

/// A copy that can be put back.
#[derive(Debug, Serialize, FromRow)]
pub struct Copied {
    pub id: Uuid,
    pub made_at: DateTime<Utc>,
    pub rows: i64,
    pub bytes: i64,
    /// When it was last put back to try it, and how long that took.
    pub proved_at: Option<DateTime<Utc>>,
    pub proved_seconds: Option<i32>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct Restored {
    pub id: Uuid,
    pub source: String,
    pub practice: bool,
    pub by: String,
    pub state: String,
    pub asked_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub problem: Option<String>,
}

#[derive(FromRow)]
struct Asked {
    id: Uuid,
    team_id: Uuid,
    source: String,
    practice: bool,
    by: String,
    tries: i32,
}

/// Where a restore comes from, as it is written down.
enum Source {
    Copy(Uuid),
    /// The database a restore before this one replaced.
    Kept(String),
    /// Another server, which AWS brought back as it was at some second.
    Server(String),
    /// Tidewater, to look around in.
    Invented,
    /// Nothing at all, to begin with a club of one's own.
    Empty,
}

fn source(text: &str) -> Source {
    match Uuid::parse_str(text) {
        _ if text == "invented" => Source::Invented,
        _ if text == "empty" => Source::Empty,
        Ok(id) => Source::Copy(id),
        Err(_) if text.starts_with("harbor_team_") => Source::Kept(text.into()),
        Err(_) => Source::Server(text.into()),
    }
}

fn folder(team: Uuid, copy: Uuid) -> String {
    format!("copies/data/{team}/{copy}")
}

/// Where a copy keeps a picture that the team knows as `key`.
fn kept(team: Uuid, key: &str) -> String {
    format!("copies/pictures/{team}/{key}")
}

/// Only these changes, to make the tables a copy was made from.
fn only(changes: &[i64]) -> Migrator {
    Migrator::with_migrations(db::MIGRATIONS.iter().filter(|m| changes.contains(&m.version)).cloned().collect())
}

impl Teams {
    /// Does the restores that were asked for, and then the copies that are due.
    pub async fn copy_all(self: &Arc<Self>, deadline: Option<Instant>) -> anyhow::Result<()> {
        let mut lock = self.main().acquire().await?.detach();
        let (mine,): (bool,) = sqlx::query_as("SELECT pg_try_advisory_lock($1)").bind(db::lock_key("team copies")).fetch_one(&mut lock).await?;
        if !mine {
            return Ok(sqlx::Connection::close(lock).await?);
        }
        let done = Box::pin(self.copy_held(deadline)).await;
        let free = db::let_go(lock, db::lock_key("team copies")).await;
        done?;
        Ok(free?)
    }

    async fn copy_held(self: &Arc<Self>, deadline: Option<Instant>) -> anyhow::Result<()> {
        let time = || deadline.is_none_or(|d| d.saturating_duration_since(Instant::now()) > NEEDS);
        // Nobody else fills one now, so one still being filled was cut off.
        sqlx::query("UPDATE platform.team_database SET state = 'ending' WHERE state = 'loading'").execute(self.main()).await?;
        while time() {
            // What somebody waits for goes before practice.
            let next: Option<Asked> = sqlx::query_as(
                "UPDATE platform.team_restore SET state = 'loading', tries = tries + 1 WHERE id =
                   (SELECT id FROM platform.team_restore WHERE state IN ('asked', 'loading') ORDER BY practice, asked_at LIMIT 1) RETURNING id, team_id, source, practice, by, tries",
            )
            .fetch_optional(self.main())
            .await?;
            let Some(asked) = next else { break };
            let began = Instant::now();
            // On the heap, because all that a restore does at its deepest is more than a thread's stack holds.
            let done = Box::pin(self.restore(&asked)).await;
            let problem = done.err().map(|e| format!("{e:#}"));
            if let Some(why) = &problem {
                tracing::error!(alarm = "team_restore", team = %asked.team_id, practice = asked.practice, error = why, "a team could not be put back");
            }
            sqlx::query("UPDATE platform.team_restore SET state = CASE WHEN $2::text IS NULL THEN 'done' ELSE 'failed' END, problem = $2, ended_at = now() WHERE id = $1 AND state = 'loading'")
                .bind(asked.id)
                .bind(&problem)
                .execute(self.main())
                .await?;
            if problem.is_none() && asked.practice {
                sqlx::query("UPDATE platform.team_copy SET proved_at = now(), proved_seconds = $2 WHERE id::text = $1")
                    .bind(&asked.source)
                    .bind(began.elapsed().as_secs() as i32)
                    .execute(self.main())
                    .await?;
            }
        }
        while time() {
            let next: Option<Uuid> = sqlx::query_scalar(
                "SELECT t.id FROM platform.team t JOIN platform.team_database d ON d.name = t.database
                 WHERE t.state = 'open' AND d.version >= $1 AND t.copy_after <= now() ORDER BY t.copy_after LIMIT 1",
            )
            .bind(newest())
            .fetch_optional(self.main())
            .await?;
            let Some(id) = next else { break };
            // Written down first, so that one that is cut off does not hold up the others either.
            sqlx::query("UPDATE platform.team SET copy_after = now() + interval '1 hour' WHERE id = $1").bind(id).execute(self.main()).await?;
            // One that fails does not hold up the others.
            let done = Box::pin(self.copy(id)).await;
            if let Err(e) = &done {
                tracing::error!(alarm = "team_copy", team = %id, error = %format!("{e:#}"), "a team could not be copied");
            }
            sqlx::query("UPDATE platform.team SET copy_after = now() + make_interval(hours => $2) WHERE id = $1")
                .bind(id)
                .bind(if done.is_ok() { 24 } else { 1 })
                .execute(self.main())
                .await?;
        }
        self.forget_copies().await
    }

    /// Copies one team now.
    pub async fn copy(self: &Arc<Self>, id: Uuid) -> anyhow::Result<Uuid> {
        let team = self.known(id).await?.context("there is no such team")?;
        let team = self.team(team)?.context("the team has no database")?;
        let files = &self.parts.main.files;
        let copy = Uuid::now_v7();
        let from = db::connect(self.owner(&team.database), 1).await?;
        let made = async {
            let made = copy::write(&from, files, &folder(id, copy)).await?;
            let ready: HashSet<String> =
                sqlx::query_scalar("SELECT id::text FROM catalog.image WHERE state = 'ready'").fetch_all(&from).await?.into_iter().collect();
            anyhow::Ok((made, ready))
        }
        .await;
        from.close().await;
        let (made, ready) = made?;
        // A picture is never changed under the same name, so each is copied once. The sizes of an image
        // may still change until it is ready, and until then nothing shows it.
        let own = self.app(team).await?.files;
        let there: HashSet<String> = files.list(&format!("copies/pictures/{id}")).await?.into_iter().collect();
        let mut pictures = Vec::new();
        for key in self.pictures(id).await? {
            if key.strip_prefix("images/").is_some_and(|k| !k.split('/').next().is_some_and(|image| ready.contains(image))) {
                continue;
            }
            if !there.contains(&kept(id, &key)) {
                let Some(picture) = own.get(&key).await? else { continue };
                files.put(&kept(id, &key), picture).await?;
            }
            pictures.push(key);
        }
        let mut tx = self.main().begin().await?;
        sqlx::query("INSERT INTO platform.team_copy (id, team_id, version, made_at, rows, bytes, pictures) VALUES ($1, $2, $3, $4, $5, $6, $7)")
            .bind(copy)
            .bind(id)
            .bind(made.changes.len() as i64)
            .bind(made.made_at)
            .bind(made.rows())
            .bind(made.bytes)
            .bind(&pictures)
            .execute(&mut *tx)
            .await?;
        // A copy nobody ever put back is only a hope. Each team's is tried once a month.
        sqlx::query(
            "INSERT INTO platform.team_restore (id, team_id, source, practice, by) SELECT $1, $2, $3, true, 'Harbor'
             WHERE NOT EXISTS (SELECT 1 FROM platform.team_restore WHERE team_id = $2 AND practice AND asked_at > now() - interval '30 days')",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(copy.to_string())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(copy)
    }

    /// Throws away copies older than 30 days, but never the last one of a team.
    async fn forget_copies(&self) -> anyhow::Result<()> {
        let files = &self.parts.main.files;
        let old: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT id, team_id FROM platform.team_copy c WHERE made_at < now() - interval '30 days'
               AND EXISTS (SELECT 1 FROM platform.team_copy WHERE team_id = c.team_id AND made_at > c.made_at)",
        )
        .fetch_all(self.main())
        .await?;
        for (id, team) in old {
            for key in files.list(&folder(team, id)).await? {
                files.remove(&key).await?;
            }
            sqlx::query("DELETE FROM platform.team_copy WHERE id = $1").bind(id).execute(self.main()).await?;
            let needed: Vec<String> =
                sqlx::query_scalar("SELECT DISTINCT unnest(pictures) FROM platform.team_copy WHERE team_id = $1").bind(team).fetch_all(self.main()).await?;
            let needed: HashSet<String> = needed.iter().map(|key| kept(team, key)).collect();
            for key in files.list(&format!("copies/pictures/{team}")).await?.iter().filter(|key| !needed.contains(*key)) {
                files.remove(key).await?;
            }
        }
        Ok(())
    }

    async fn restore(self: &Arc<Self>, asked: &Asked) -> anyhow::Result<()> {
        let row = self.known(asked.team_id).await?.context("there is no such team")?;
        let team = self.team(row)?.context("the team has no database")?;
        // A restore before this one may have been cut off while nobody could get in.
        self.may_enter(&team.database, true).await?;
        ensure!(asked.tries <= TRIES, "it was cut off {TRIES} times");
        let new = self.begin_database("loading").await?;
        let done = Box::pin(self.restore_into(asked, &team, &new)).await;
        if done.is_err() || asked.practice {
            sqlx::query("UPDATE platform.team_database SET state = 'ending' WHERE name = $1 AND state = 'loading'").bind(&new).execute(self.main()).await?;
        }
        if done.is_err() {
            self.may_enter(&team.database, true).await?;
        }
        done
    }

    async fn restore_into(self: &Arc<Self>, asked: &Asked, team: &Arc<Team>, new: &str) -> anyhow::Result<()> {
        self.set_up(new, None).await?;
        let into = db::connect(self.owner(new), 4).await?;
        let filled = Box::pin(self.filled(asked, team, &into)).await;
        let done = match filled {
            Ok(from) if !asked.practice => Box::pin(self.take_over(asked, team, new, &into, from)).await,
            other => other.map(|_| ()),
        };
        into.close().await;
        done
    }

    /// Fills the new database, and proves that it holds what was copied. Gives the time it was copied at, where that is known.
    async fn filled(&self, asked: &Asked, team: &Team, into: &PgPool) -> anyhow::Result<Option<DateTime<Utc>>> {
        let from = match source(&asked.source) {
            Source::Copy(copy) => {
                let (files, folder) = (&self.parts.main.files, folder(team.id, copy));
                let manifest = copy::manifest(files, &folder).await?;
                ensure_known(&manifest.changes)?;
                db::apply(&only(&manifest.changes), into).await?;
                copy::read(files, &folder, &manifest, into).await?;
                Some(manifest.made_at)
            }
            Source::Empty => {
                db::apply(&db::MIGRATIONS, into).await?;
                None
            }
            Source::Invented => {
                db::apply(&db::MIGRATIONS, into).await?;
                // What it writes beside the database stays here.
                let folder = std::env::temp_dir().join(format!("harbor-{}", asked.id));
                let team = Some(Arc::new(Team { invents: true, ..team.clone() }));
                let app = App { pool: into.clone(), files: Files::Folder(folder.clone()), work: Work::Caller, place: None, team, ..self.parts.main.clone() };
                let filled = Box::pin(demo::clubs(&app, INVENTED, false, false)).await;
                tokio::fs::remove_dir_all(&folder).await.ok();
                filled?;
                None
            }
            live => {
                let options = match &live {
                    Source::Server(server) => {
                        let ask = self.parts.other_server.as_ref().context("a restore from another server works on AWS only")?;
                        ask(server.clone(), team.database.clone()).await?
                    }
                    Source::Kept(name) => {
                        let theirs: Option<bool> = sqlx::query_scalar("SELECT true FROM platform.team_restore WHERE team_id = $1 AND replaced = $2 LIMIT 1")
                            .bind(team.id)
                            .bind(name)
                            .fetch_optional(self.main())
                            .await?;
                        ensure!(theirs.is_some(), "that database was never of this team");
                        self.owner(name)
                    }
                    _ => bail!("this comes from no other database"),
                };
                let from = db::connect(options, 2).await?;
                let done = async {
                    let changes = copy::changes(&mut *from.acquire().await?).await?;
                    ensure_known(&changes)?;
                    db::apply(&only(&changes), into).await?;
                    let mut tx = into.begin().await?;
                    copy::across(&from, &mut tx, None).await?;
                    tx.commit().await?;
                    anyhow::Ok(())
                }
                .await;
                from.close().await;
                done?;
                None
            }
        };
        db::apply(&db::MIGRATIONS, into).await?;
        // Rows are put back without what their tables check, so a provider that was on would be on again.
        sqlx::query("UPDATE billing.provider_account SET state = 'off', version = version + 1, updated_at = now() WHERE provider <> 'demo' AND state = 'on'")
            .execute(into)
            .await?;
        sqlx::query("ANALYZE").execute(into).await?;
        Ok(from)
    }

    /// Puts the new database in the place of the one the team has.
    async fn take_over(self: &Arc<Self>, asked: &Asked, team: &Arc<Team>, new: &str, into: &PgPool, from: Option<DateTime<Utc>>) -> anyhow::Result<()> {
        db::grant_to(into, new).await?;
        let pictures: Vec<String> =
            sqlx::query_scalar("SELECT unnest(pictures) FROM platform.team_copy WHERE id::text = $1").bind(&asked.source).fetch_all(self.main()).await?;
        self.bring_back(team, &pictures).await?;
        // From here on nothing is written to the old one, or it would be lost without a word.
        self.may_enter(&team.database, false).await?;
        let from_us = matches!(source(&asked.source), Source::Invented | Source::Empty);
        let invented = is_invented(into).await?;
        // Whom invented people were reminded of goes with them.
        let now = NOW.iter().filter(|t| !from_us || **t != "messages.reminded");
        let tables: Vec<&str> = now.chain(if from_us { SESSIONS } else { &[] }).copied().collect();
        let old = db::connect(self.owner(&team.database), 2).await?;
        let mut tx = into.begin().await?;
        let kept = async {
            if invented && from_us {
                ensure!(!has_begun(&old).await?, "the team has clubs, people or words of its own by now");
            }
            copy::across(&old, &mut tx, Some(&tables)).await
        }
        .await;
        let machines: Result<Vec<Machine>, _> = sqlx::query_as(MACHINES).fetch_all(&old).await;
        old.close().await;
        kept.context("who may come in could not be taken over")?;
        let over: &[&'static str] = &[
            "DELETE FROM members.token",
            "DELETE FROM members.session",
            "DELETE FROM members.attempt",
            "DELETE FROM members.visit",
            "DELETE FROM platform.sign_in_attempt",
            "DELETE FROM platform.sign_in_link",
            "DELETE FROM platform.staff_session",
            "UPDATE platform.help_grant SET ended_at = now() WHERE ended_at IS NULL",
        ];
        if !from_us {
            for sql in over {
                sqlx::query(*sql).execute(&mut *tx).await?;
            }
            routing::let_go(&mut tx).await?;
            let actor = json!({ "kind": "harbor", "name": "Harbor" });
            let what = json!({ "as_of": from, "from": asked.source, "by": asked.by });
            audit(&mut tx, &actor, "team.restored", ("team", team.id), None, None, Some(what)).await?;
        }
        for m in machines? {
            sqlx::query(
                "UPDATE access.machine SET pair_hash = $2, pair_expires_at = $3, paired_at = $4, key_hash = $5, switched_off_at = $6, switched_off_why = $7, last_sequence = greatest(last_sequence, $8) WHERE id = $1",
            )
            .bind(m.id)
            .bind(m.pair_hash)
            .bind(m.pair_expires_at)
            .bind(m.paired_at)
            .bind(m.key_hash)
            .bind(m.switched_off_at)
            .bind(m.switched_off_why)
            .bind(m.last_sequence)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("UPDATE messages.setup SET address = $1").bind(&team.origin).execute(&mut *tx).await?;
        tx.commit().await?;

        let mut main = self.main().begin().await?;
        // Work that was waiting was about what stood there before.
        let jobs: Vec<String> =
            sqlx::query_scalar("DELETE FROM platform.team_job WHERE team_id = $1 RETURNING key").bind(team.id).fetch_all(&mut *main).await?;
        sqlx::query("UPDATE platform.team_database SET state = 'taken', version = $2 WHERE name = $1").bind(new).bind(newest()).execute(&mut *main).await?;
        let moved = sqlx::query("UPDATE platform.team SET database = $2, invented = $4, copy_after = now() WHERE id = $1 AND database = $3")
            .bind(team.id)
            .bind(new)
            .bind(&team.database)
            .bind(invented)
            .execute(&mut *main)
            .await?;
        ensure!(moved.rows_affected() == 1, "the team got another database in the meantime");
        sqlx::query("UPDATE platform.team_database SET state = 'kept', ends_at = now() + interval '30 days' WHERE name = $1")
            .bind(&team.database)
            .execute(&mut *main)
            .await?;
        sqlx::query("UPDATE platform.team_restore SET replaced = $2, state = 'done', ended_at = now() WHERE id = $1")
            .bind(asked.id)
            .bind(&team.database)
            .execute(&mut *main)
            .await?;
        main.commit().await?;

        for key in jobs {
            self.parts.main.files.remove(&key).await?;
        }
        tracing::info!(team = %team.address, by = asked.by, "a team was put back");
        Ok(())
    }

    /// The keys of a team's pictures, as the team knows them.
    async fn pictures(&self, team: Uuid) -> anyhow::Result<Vec<String>> {
        let mut out = Vec::new();
        for (kind, part) in [("photos", ""), ("images", ""), ("documents", "photos/")] {
            let place = format!("{kind}/{team}/{part}");
            let found = self.parts.main.files.list(place.trim_end_matches('/')).await?;
            out.extend(found.iter().filter_map(|key| key.strip_prefix(&place)).map(|rest| format!("{kind}/{part}{rest}")));
        }
        Ok(out)
    }

    /// Pictures that were thrown away since.
    async fn bring_back(&self, team: &Arc<Team>, pictures: &[String]) -> anyhow::Result<()> {
        let own = self.app(team.clone()).await?.files;
        let there: HashSet<String> = self.pictures(team.id).await?.into_iter().collect();
        for key in pictures.iter().filter(|key| !there.contains(*key)) {
            if let Some(picture) = self.parts.main.files.get(&kept(team.id, key)).await? {
                own.put(key, picture).await?;
            }
        }
        Ok(())
    }

    /// Lets the program into a team's database, or shuts it out and ends what it was doing there.
    async fn may_enter(&self, database: &str, may: bool) -> anyhow::Result<()> {
        let word = if may { "LOGIN" } else { "NOLOGIN" };
        sqlx::query(db::fixed(format!("ALTER ROLE {database} {word}"))).execute(self.main()).await?;
        if may {
            return Ok(());
        }
        for _ in 0..50 {
            let (left,): (i64,) =
                sqlx::query_as("SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE usename = $1::name AND datname = $1::name")
                    .bind(database)
                    .fetch_one(self.main())
                    .await?;
            if left == 0 {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        bail!("somebody could not be cut off from the team's database")
    }
}

fn ensure_known(changes: &[i64]) -> anyhow::Result<()> {
    ensure!(changes.iter().all(|c| db::MIGRATIONS.iter().any(|m| m.version == *c)), "that was made by a newer Harbor than this one");
    Ok(())
}
