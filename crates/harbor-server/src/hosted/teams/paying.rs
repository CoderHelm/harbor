//! What stands between a team and a payment provider. A question leaves only from the database the team
//! works with now, and only for an account that is claimed for this team in the main database. The keys
//! are found by the ids of the team and of its provider account, and by nothing that anybody types.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use serde_json::json;
use sqlx::PgPool;
use sqlx::types::Json;
use uuid::Uuid;

use super::address::Host;
use super::{Team, Teams};
use crate::app::{App, Job};
use crate::billing::pay_links;
use crate::billing::payments::Heard;
use crate::billing::provider::{Account, Ask, Keys, What};
use crate::billing::put_back;
use crate::change::audit;
use crate::error::Result;

const ANOTHER: &str = "This is not the database the organization works with now, so nothing is asked of a payment provider.";
const CLOSED: &str = "This organization is closed, so no payments are taken.";
pub(crate) const NOT_TRIED: &str = "Try the connection of this payment provider first. It is used after its keys were found to work.";
pub(crate) const TAKEN: &str = "This account at the payment provider is used by another organization on this server, so it cannot be used here.";
pub(crate) const TAKEN_READER: &str = "This card reader is used by another organization on this server.";
pub(crate) const NO_KEYS: &str = "No keys are stored for this account yet. Whoever runs this server puts them there.";

/// The part of the main database and the keys that payments of a team need.
pub struct Paying {
    main: PgPool,
    /// Where the keys are, on a server that asks providers itself.
    keys: Option<PathBuf>,
    tried: bool,
}

impl std::fmt::Debug for Paying {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Paying")
    }
}

impl Team {
    /// Only while Harbor itself is tested. A built release has no way to say so.
    pub(crate) fn tries_payments(&self) -> bool {
        cfg!(debug_assertions) && !self.invents && self.paying.tried
    }

    /// Why a question of this team must not leave, if it must not. Otherwise writes into it the account it is for.
    pub(crate) async fn stops(&self, pool: &PgPool, ask: &mut Ask) -> Result<Option<&'static str>> {
        ask.claimed = None;
        let main = &self.paying.main;
        let (here,): (String,) = sqlx::query_as("SELECT current_database()::text").fetch_one(pool).await?;
        let now: Option<(Option<String>, String)> =
            sqlx::query_as("SELECT database, state FROM platform.team WHERE id = $1").bind(self.id).fetch_optional(main).await?;
        let Some((_, state)) = now.filter(|(database, _)| database.as_deref() == Some(here.as_str())) else { return Ok(Some(ANOTHER)) };
        let only_looks = matches!(
            ask.what,
            What::FindCharge(_)
                | What::ByNumber(_)
                | What::FindRefund(_)
                | What::PayPageState(_)
                | What::PayPageClose(_)
                | What::DeskState(_)
                | What::Payouts { .. }
                | What::Notice { .. }
        );
        if state != "open" && !only_looks {
            return Ok(Some(CLOSED));
        }
        if matches!(ask.what, What::Works) {
            return Ok(None);
        }
        let claim: Option<Option<Json<Account>>> = sqlx::query_scalar("SELECT claim FROM billing.provider_account WHERE id = $1 AND provider = $2")
            .bind(ask.provider_account)
            .bind(&ask.provider)
            .fetch_optional(pool)
            .await?;
        let Some(Json(account)) = claim.flatten() else { return Ok(Some(NOT_TRIED)) };
        if !self.has_claim(&ask.provider, "account", &account).await? {
            return Ok(Some(TAKEN));
        }
        if let What::DeskCharge(desk) | What::DeskState(desk) = &ask.what
            && !self.has_claim(&ask.provider, "reader", &Account { reference: desk.device.clone(), live: account.live }).await?
        {
            return Ok(Some(TAKEN_READER));
        }
        if let What::Look(look) = &mut ask.what {
            let mut own = vec![];
            for reference in std::mem::take(&mut look.other_accounts) {
                if self.has_claim(&ask.provider, "account", &Account { reference: reference.clone(), live: account.live }).await? {
                    own.push(reference);
                }
            }
            look.other_accounts = own;
        }
        ask.claimed = Some(account);
        Ok(None)
    }

    async fn has_claim(&self, provider: &str, kind: &str, account: &Account) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM platform.provider_claim WHERE team_id = $1 AND provider = $2 AND live = $3 AND kind = $4 AND reference = $5 AND released_at IS NULL)",
        )
        .bind(self.id)
        .bind(provider)
        .bind(account.live)
        .bind(kind)
        .bind(&account.reference)
        .fetch_one(&self.paying.main)
        .await?)
    }

    /// Claims something at a provider for this team, and says whether it is its own now. When two ask at once the
    /// database lets one of them have it.
    pub(crate) async fn claim(&self, provider: &str, kind: &str, account: &Account, provider_account: Uuid) -> Result<bool> {
        sqlx::query(
            "INSERT INTO platform.provider_claim (id, provider, live, kind, reference, team_id, provider_account_id) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(provider)
        .bind(account.live)
        .bind(kind)
        .bind(&account.reference)
        .bind(self.id)
        .bind(provider_account)
        .execute(&self.paying.main)
        .await?;
        self.has_claim(provider, kind, account).await
    }

    /// Lets go of a card reader. Accounts are never let go of.
    pub(crate) async fn release_reader(&self, provider: &str, device: &str) -> Result<()> {
        sqlx::query("UPDATE platform.provider_claim SET released_at = now() WHERE team_id = $1 AND provider = $2 AND kind = 'reader' AND reference = $3 AND released_at IS NULL")
            .bind(self.id)
            .bind(provider)
            .bind(device)
            .execute(&self.paying.main)
            .await?;
        Ok(())
    }

    /// The keys of one provider account of this team, read each time, so a changed one counts at once.
    pub(crate) async fn keys(&self, provider_account: Uuid) -> anyhow::Result<Option<Keys>> {
        let Some(folder) = &self.paying.keys else { return Ok(None) };
        match tokio::fs::read(folder.join(self.id.to_string()).join(format!("{provider_account}.json"))).await {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).context("the keys of a team are not in the shape the docs show")?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).context("the keys of a team could not be read"),
        }
    }
}

impl Teams {
    pub(super) fn paying(&self) -> Arc<Paying> {
        Arc::new(Paying { main: self.main().clone(), keys: self.parts.payment_keys.clone(), tried: self.parts.try_payments })
    }

    /// Harbor for a team that is closed, for what still comes from its payment provider.
    pub(super) async fn closed(&self, id: Uuid) -> Result<Option<Arc<Team>>> {
        match self.known(id).await? {
            Some(row) if row.state == "closed" && row.version >= Some(super::newest()) => self.team(row),
            _ => Ok(None),
        }
    }

    pub(super) async fn closed_at(&self, host: &str) -> Result<Option<Arc<Team>>> {
        let Host::Team(address) = self.base().read(host) else { return Ok(None) };
        let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM platform.team WHERE address = $1").bind(address).fetch_optional(self.main()).await?;
        match id {
            Some(id) => self.closed(id).await,
            None => Ok(None),
        }
    }

    /// The team of a job that is done although the team is closed: an answer from a payment provider.
    pub(super) async fn answer_while_closed(&self, key: &str, job: &[u8]) -> Result<Option<Arc<Team>>> {
        let id = key.strip_prefix("jobs/").and_then(|k| k.split_once('/')).and_then(|(team, _)| Uuid::parse_str(team).ok());
        match (id, serde_json::from_slice::<Job>(job)) {
            (Some(id), Ok(Job::Heard(_))) => self.closed(id).await,
            _ => Ok(None),
        }
    }

    /// Whether this job holds what a payment provider told by itself.
    pub(super) async fn is_notice(&self, key: &str) -> anyhow::Result<bool> {
        let files = &self.parts.main.files;
        let Some(Job::Heard(id)) = files.get(key).await?.and_then(|b| serde_json::from_slice(&b).ok()) else { return Ok(false) };
        let Some(team) = key.split('/').nth(1) else { return Ok(false) };
        let answer = files.get(&format!("payments/answers/{team}/{id}.json")).await?;
        Ok(answer.and_then(|b| serde_json::from_slice::<Heard>(&b).ok()).is_some_and(|h| matches!(h.ask.what, What::Notice { .. })))
    }

    /// Ends every page on which somebody could still pay a team that is closed.
    pub(super) async fn end_pages(&self, id: Uuid) -> Result<()> {
        let Some(team) = self.closed(id).await? else { return Ok(()) };
        let app = self.app(team).await?;
        for club in open_pages(&app).await? {
            pay_links::close_all(&app, club).await?;
        }
        Ok(())
    }

    /// Throws away the keys of a team. Its claims stay, so nobody else takes its accounts over.
    pub(super) async fn forget_keys(&self, app: &App, id: Uuid) -> anyhow::Result<()> {
        if let Some(folder) = &self.parts.payment_keys {
            return match tokio::fs::remove_dir_all(folder.join(id.to_string())).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("the keys of a team could not be thrown away"),
                _ => Ok(()),
            };
        }
        let accounts: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE provider <> 'demo'").fetch_all(&app.pool).await?;
        for account in accounts {
            // The function that holds the keys does it, since nobody else can. The name of the file says it all.
            app.files.put(&format!("payments/asks/forget-{account}.json"), b"{}".to_vec()).await?;
        }
        Ok(())
    }

    /// Writes into the team's own log what whoever runs the server did, together with the change in the main
    /// database: neither is saved without the other being ready.
    pub(super) async fn with_word(&self, id: Uuid, action: &str, by: &str, main: sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
        let row = self.known(id).await?;
        let Some(team) = row.map(|r| self.team(r)).transpose()?.flatten() else { return Ok(main.commit().await?) };
        let app = self.app(team).await?;
        let mut own = app.pool.begin().await?;
        audit(&mut own, &json!({ "kind": "harbor", "name": "Harbor" }), action, ("team", id), None, None, Some(json!({ "by": by }))).await?;
        if action == "team.opened" {
            put_back::wait(&mut own, "closed").await?;
        }
        main.commit().await?;
        Ok(own.commit().await?)
    }
}

async fn open_pages(app: &App) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar("SELECT DISTINCT club_id FROM billing.payment WHERE cause = 'link' AND state IN ('sent', 'pending')").fetch_all(&app.pool).await?)
}
