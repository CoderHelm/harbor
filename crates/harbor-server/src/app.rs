use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::get;
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgPool};
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use utoipa::OpenApi;
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouterExt};
use utoipa_axum::routes;
use uuid::Uuid;

use crate::asking::{self, Asking};
use crate::db::{let_go, lock_key};
use crate::directory::{self, Directory, Question};
use crate::error::Result;
use crate::files::Files;
use crate::hosted::Place;
use crate::hosted::teams::{Team, help};
use crate::moves::{self, after, feeds, look, owner, proof, shares, sheet, steps, turn};
use crate::sign_in_rule;
use crate::signin::{self, Install};
use crate::{
    billing, blocks, change, club_find, companies, company_find, content, events, export, family, imports, keys, mapping, memberships, merge, moving_payments,
    overview, people, people_find, plan_find, plans, providers, ready, reports, schedule, staff, staff_find, updates, watch, web,
};

#[derive(Clone)]
pub struct App {
    pub pool: PgPool,
    pub files: Files,
    /// Where longer work runs.
    pub work: Work,
    pub secure_cookie: bool,
    pub sign_in: Arc<Install>,
    /// Speaks to the directories staff sign in with. None where a function outside the network does.
    pub directory: Option<Arc<Directory>>,
    /// Other addresses the back office may call: the upload bucket.
    pub may_call: Arc<Vec<String>>,
    /// Where people open this Harbor, when it was told. Links are built from it.
    pub address: Option<Arc<str>>,
    /// What payment providers are being asked at the moment.
    pub asking: Asking,
    /// Set when this is one visitor's copy of the demo. Nothing leaves it.
    pub place: Option<Arc<Place>>,
    /// Set when this is one team of many. Its database, its files and its secrets are its own.
    pub team: Option<Arc<Team>>,
}

/// The name of the lock that whoever does the hourly work of a database holds.
pub const HOURLY: &str = "hourly work";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// In this program.
    Here,
    /// Picked up by a worker from a file in the bucket.
    Queue,
    /// The caller runs it. Used by the command line and tests.
    Caller,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    Check(Uuid),
    Load(Uuid),
    Export(Uuid),
    /// A switch, or the way back.
    Turn(Uuid),
    /// Billing runs nobody is at, new deliveries from the systems that are followed, and pages payers have open.
    Follow,
    /// Changes to memberships whose day has come.
    Memberships,
    PriceIncrease(Uuid),
    Tidy,
    Schedule,
    /// Work out a billing run.
    Preview(Uuid),
    /// Bill and charge what is left of one.
    Bill(Uuid),
    /// An answer from a payment provider.
    Heard(Uuid),
    /// Look stored ways to pay up at their provider.
    Prove(Uuid),
}

impl App {
    pub(crate) fn team_id(&self) -> Option<Uuid> {
        self.team.as_ref().map(|t| t.id)
    }

    /// Hands saved events on. A failure is only logged: the next change, or the daily tidy, sends them.
    pub async fn publish(&self) {
        if let Err(e) = content::arrive(self).await {
            tracing::error!(error = %e, "versions whose day has come were not noted yet");
        }
        if self.place.is_some() {
            return;
        }
        if let Err(e) = events::publish(&self.pool, &self.files, self.team_id()).await {
            tracing::error!(error = %format!("{e:#}"), "events were saved but not handed on yet");
        }
    }

    /// Asks the directory something. The answer is found under this id.
    pub async fn ask(&self, id: Uuid, question: Question) -> Result<()> {
        change::something_left();
        let Some(directory) = self.directory.clone() else { return Ok(directory::send(&self.files, id, &question).await?) };
        if self.work == Work::Caller {
            return Ok(directory.act(&self.files, id, question).await?);
        }
        let files = self.files.clone();
        tokio::spawn(async move {
            if let Err(e) = directory.act(&files, id, question).await {
                tracing::error!(error = %format!("{e:#}"), "the directory's answer was lost");
            }
        });
        Ok(())
    }

    /// The type is written out because a job may start another one, and the compiler cannot work it out in a circle.
    pub fn start(&self, job: Job) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            match self.work {
                Work::Caller => {}
                Work::Here => {
                    let app = self.clone();
                    tokio::spawn(async move {
                        // No deadline here, so the job is always finished in one go.
                        if let Err(e) = app.run(job, None).await {
                            tracing::error!(error = %e, "a job failed");
                        }
                    });
                }
                Work::Queue => self.queue(job).await?,
            }
            Ok(())
        })
    }

    async fn queue(&self, job: Job) -> Result<()> {
        self.files.put(&format!("jobs/{}.json", Uuid::now_v7()), serde_json::to_vec(&job)?).await?;
        Ok(())
    }

    /// Does a job. When time runs short, what is left is queued as a new one.
    /// Each kind is boxed, so that a small one does not take the room of the largest.
    pub async fn run(&self, job: Job, time: Option<Duration>) -> Result<()> {
        let deadline = time.map(|t| Instant::now() + t);
        match job {
            Job::Check(id) => Box::pin(imports::check(self, id)).await?,
            Job::Load(id) => {
                if !Box::pin(imports::load(self, id, deadline)).await? {
                    self.queue(job).await?;
                }
            }
            Job::Export(id) => Box::pin(export::run(self, id)).await?,
            Job::Turn(id) => Box::pin(turn::run(self, id)).await?,
            Job::Follow => self.follow().await?,
            Job::Memberships => Box::pin(self.keep_memberships(deadline)).await?,
            Job::PriceIncrease(id) => {
                if !Box::pin(memberships::increases::run(self, id, deadline)).await? {
                    self.queue(job).await?;
                }
            }
            Job::Tidy => Box::pin(self.hourly(deadline)).await?,
            Job::Schedule => Box::pin(self.keep_schedule(deadline)).await?,
            Job::Preview(id) => Box::pin(billing::runs::preview(self, id)).await?,
            Job::Bill(id) => {
                if !Box::pin(billing::runs::bill(self, id, deadline)).await? {
                    self.queue(job).await?;
                }
            }
            Job::Heard(id) => Box::pin(billing::payments::heard_file(self, id)).await?,
            Job::Prove(id) => {
                if !moving_payments::proving::go_on(self, id, deadline).await? {
                    self.queue(job).await?;
                }
            }
        }
        self.publish().await;
        Ok(())
    }

    /// The hourly work. Only one server does it for a database at a time, and another one leaves it out.
    async fn hourly(&self, deadline: Option<Instant>) -> Result<()> {
        let key = lock_key(HOURLY);
        // Held by this connection, so a stop frees it. A server that lost its power says no goodbye, so the database has
        // to find out by itself. The connection is quiet for as long as the work takes.
        let mut held_by = self.pool.acquire().await?.detach();
        sqlx::raw_sql("SET idle_session_timeout = '2h'; SET tcp_keepalives_idle = 30; SET tcp_keepalives_interval = 10; SET tcp_keepalives_count = 3")
            .execute(&mut held_by)
            .await?;
        if !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)").bind(key).fetch_one(&mut held_by).await? {
            tracing::info!("the hourly work is being done by another server");
            return Ok(held_by.close().await?);
        }
        let done = Box::pin(self.hourly_parts(deadline)).await;
        let free = let_go(held_by, key).await;
        done?;
        Ok(free?)
    }

    /// Every part is done, also when something goes wrong in one before it. The first fault is given back.
    async fn hourly_parts(&self, deadline: Option<Instant>) -> Result<()> {
        let mut failed = None;
        let mut went = |what: &str, done: Result<()>| {
            if let Err(e) = done {
                tracing::error!(what, error = %e, "part of the hourly work failed");
                failed.get_or_insert(e);
            }
        };
        went("old files and records", Box::pin(tidy(self)).await);
        if self.team.is_some() {
            // A server with many teams has no shorter clock for this.
            went("what others are waited for", self.follow().await);
        }
        went("memberships", Box::pin(self.keep_memberships(deadline)).await);
        Box::pin(billing::daily(self)).await;
        went("cards that are looked up", Box::pin(moving_payments::proving::carry_on(self)).await);
        went("schedule", Box::pin(self.keep_schedule(deadline)).await);
        Box::pin(watch::look(self)).await;
        self.publish().await;
        failed.map_or(Ok(()), Err)
    }

    /// Does the hourly work for as long as this program runs. On AWS a clock starts it.
    pub async fn every_hour(&self) {
        // Soon after the start, for a server that never runs for an hour.
        let mut wait = Duration::from_secs(60);
        loop {
            tokio::time::sleep(wait).await;
            if let Err(e) = self.run(Job::Tidy, None).await {
                tracing::error!(error = %e, "the hourly work was not finished");
            }
            wait = Duration::from_secs(3600);
        }
    }

    /// Billing runs nobody is at, and what others are waited for: pages payers have open, deliveries of other systems, and card readers.
    async fn follow(&self) -> Result<()> {
        if let Err(e) = Box::pin(billing::runs::carry_on(self)).await {
            tracing::error!(error = %e, "billing runs could not be carried on");
        }
        if let Err(e) = Box::pin(billing::pay_links::follow(self)).await {
            tracing::error!(error = %e, "could not follow the pages payers have open");
        }
        if let Err(e) = Box::pin(billing::debts::refresh(self)).await {
            tracing::error!(error = %e, "could not look again at who needs somebody");
        }
        if let Err(e) = people_find::later(self).await {
            tracing::error!(error = %e, "some members are not up to date in the list");
        }
        if let Err(e) = plan_find::keep_counts(self).await {
            tracing::error!(error = %e, "could not count the members of each plan");
        }
        let fed = Box::pin(feeds::look(self)).await;
        if let Err(e) = Box::pin(billing::payments::follow_readers(self)).await {
            tracing::error!(error = %e, "could not ask the card readers");
        }
        fed
    }

    async fn keep_memberships(&self, deadline: Option<Instant>) -> Result<()> {
        if !memberships::settle::run(self, chrono::Utc::now(), deadline).await? {
            self.queue(Job::Memberships).await?;
        }
        Ok(())
    }

    async fn keep_schedule(&self, deadline: Option<Instant>) -> Result<()> {
        if !schedule::upkeep(self, deadline).await? {
            self.queue(Job::Schedule).await?;
        }
        Ok(())
    }
}

/// Clears what is no longer needed: uploaded files, old answers, dead links and sessions.
async fn tidy(app: &App) -> Result<()> {
    let old: Vec<(Uuid, Vec<String>)> = sqlx::query_as(
        "SELECT b.id, array_agg(f.object_key) FROM platform.import_batch b JOIN platform.import_file f ON f.batch_id = b.id
         WHERE b.files_removed_at IS NULL AND b.updated_at < now() - interval '7 days' GROUP BY b.id",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, keys) in old {
        for key in keys {
            app.files.remove(&key).await?;
        }
        sqlx::query("UPDATE platform.import_batch SET files_removed_at = now(), sketch = NULL WHERE id = $1").bind(id).execute(&app.pool).await?;
    }
    let old: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, object_key FROM platform.export WHERE file_removed_at IS NULL AND object_key IS NOT NULL AND created_at < now() - interval '1 day'",
    )
    .fetch_all(&app.pool)
    .await?;
    for (id, key) in old {
        app.files.remove(&key).await?;
        sqlx::query("UPDATE platform.export SET file_removed_at = now() WHERE id = $1").bind(id).execute(&app.pool).await?;
    }
    for sql in [
        "DELETE FROM platform.request_key WHERE expires_at < now()",
        "DELETE FROM platform.sign_in_link WHERE expires_at < now() - interval '7 days'",
        "DELETE FROM platform.staff_session WHERE expires_at < now() - interval '7 days'",
        "DELETE FROM platform.sign_in_attempt WHERE expires_at < now() - interval '1 day'",
        "DELETE FROM platform.outbox_event WHERE published_at < now() - interval '30 days'",
    ] {
        sqlx::query(sql).execute(&app.pool).await?;
    }
    reports::mend(app, chrono::Utc::now()).await?;
    reports::keep(app, chrono::Utc::now()).await?;
    Ok(())
}

#[derive(OpenApi)]
#[openapi(info(
    title = "Harbor",
    description = "The Harbor API. Every change takes an Idempotency-Key header, so a repeat never does it twice. What moves money or changes what is owed is refused without one.",
    license(name = "Apache-2.0", identifier = "Apache-2.0")
))]
struct Api;

fn api() -> OpenApiRouter<App> {
    OpenApiRouter::with_openapi(Api::openapi())
        .routes(routes!(health))
        .routes(routes!(ready::read))
        .routes(routes!(signin::options))
        .routes(routes!(signin::current, signin::sign_in, signin::sign_out))
        .routes(routes!(signin::begin))
        .routes(routes!(signin::come_back))
        .routes(routes!(signin::lock))
        .routes(routes!(signin::profile))
        .routes(routes!(signin::end))
        .routes(routes!(signin::settings, signin::save_settings))
        .routes(routes!(sign_in_rule::rule, sign_in_rule::save_rule))
        .routes(routes!(sign_in_rule::read))
        .routes(routes!(sign_in_rule::invite))
        .routes(routes!(providers::list, providers::add))
        .routes(routes!(providers::update, providers::remove))
        .routes(routes!(providers::on))
        .routes(routes!(providers::off))
        .routes(routes!(providers::add_group))
        .routes(routes!(providers::remove_group))
        .routes(routes!(people_find::page))
        .routes(routes!(people_find::marks))
        .routes(routes!(people_find::find))
        .routes(routes!(plan_find::find))
        .routes(routes!(plan_find::find_club))
        .routes(routes!(plan_find::find_company))
        .routes(routes!(people_find::unpaid))
        .routes(routes!(people_find::unpaid_marks))
        .routes(routes!(staff::list, staff::invite))
        .routes(routes!(club_find::page))
        .routes(routes!(club_find::marks))
        .routes(routes!(company_find::page))
        .routes(routes!(company_find::marks))
        .routes(routes!(memberships::find::page))
        .routes(routes!(memberships::find::marks))
        .routes(routes!(memberships::find::increases))
        .routes(routes!(memberships::find::increase_marks))
        .routes(routes!(staff_find::page))
        .routes(routes!(staff_find::marks))
        .routes(routes!(staff_find::find))
        .routes(routes!(staff::read, staff::update))
        .routes(routes!(staff::sign_out))
        .routes(routes!(staff::second_step))
        .routes(routes!(staff::roles, staff::add_role))
        .routes(routes!(staff::change_role, staff::remove_role))
        .routes(routes!(staff::role_directory))
        .routes(routes!(keys::list, keys::make))
        .routes(routes!(keys::revoke))
        .routes(routes!(overview::overview))
        .routes(routes!(reports::list))
        .routes(routes!(reports::report_overview))
        .routes(routes!(reports::report_unusual))
        .routes(routes!(reports::report_attendance))
        .routes(routes!(reports::report_members))
        .routes(routes!(reports::report_staying))
        .routes(routes!(reports::report_coaches))
        .routes(routes!(reports::report_rows))
        .routes(routes!(plans::clubs, plans::add_club))
        .routes(routes!(help::read, help::let_in, help::end))
        .routes(routes!(plans::plans))
        .routes(routes!(people::find, people::create))
        .routes(routes!(people::read, people::update))
        .routes(routes!(people::add_note))
        .routes(routes!(family::read))
        .routes(routes!(family::start))
        .routes(routes!(family::rename))
        .routes(routes!(family::add))
        .routes(routes!(family::change_role))
        .routes(routes!(family::leave))
        .routes(routes!(family::add_tie))
        .routes(routes!(family::change_tie))
        .routes(routes!(family::end_tie))
        .routes(routes!(blocks::add))
        .routes(routes!(blocks::lift))
        .routes(routes!(merge::compare))
        .routes(routes!(merge::merge))
        .routes(routes!(companies::list, companies::create))
        .routes(routes!(companies::read, companies::update))
        .routes(routes!(companies::offered))
        .routes(routes!(companies::agree))
        .routes(routes!(companies::change_agreement))
        .routes(routes!(companies::add_people))
        .routes(routes!(companies::remove_person))
        .routes(routes!(memberships::reading::person))
        .routes(routes!(memberships::reading::timeline))
        .routes(routes!(memberships::reading::upcoming))
        .routes(routes!(memberships::reading::choices))
        .routes(routes!(memberships::reading::endless))
        .routes(routes!(memberships::reading::one))
        .routes(routes!(memberships::join::join))
        .routes(routes!(memberships::join::preview))
        .routes(routes!(memberships::changes::make))
        .routes(routes!(memberships::changes::preview))
        .routes(routes!(memberships::changes::undo, memberships::changes::undoing))
        .routes(routes!(memberships::increases::list, memberships::increases::draft))
        .routes(routes!(memberships::increases::read))
        .routes(routes!(memberships::increases::items, memberships::increases::leave_out))
        .routes(routes!(memberships::increases::commit))
        .routes(routes!(memberships::increases::drop_draft))
        .routes(routes!(imports::list, imports::create))
        .routes(routes!(imports::template))
        .routes(routes!(imports::read))
        .routes(routes!(imports::start_check))
        .routes(routes!(imports::start_load))
        .routes(routes!(imports::twice::settle))
        .routes(routes!(mapping::read, mapping::save))
        .routes(routes!(mapping::attempt))
        .routes(routes!(mapping::file))
        .routes(routes!(imports::problems))
        .routes(routes!(imports::problems_file))
        .routes(routes!(owner::list))
        .routes(routes!(feeds::list))
        .routes(routes!(feeds::save))
        .routes(routes!(feeds::deliveries))
        .routes(routes!(moves::list, moves::create))
        .routes(routes!(moves::read, moves::update))
        .routes(routes!(moves::drop_move))
        .routes(routes!(moves::plan_file))
        .routes(routes!(moves::example_file))
        .routes(routes!(moves::asks))
        .routes(routes!(moves::save_ask))
        .routes(routes!(moves::add_reason))
        .routes(routes!(steps::refused))
        .routes(routes!(steps::payers))
        .routes(routes!(steps::pass, steps::unpass))
        .routes(routes!(steps::staff, steps::save_staff))
        .routes(routes!(look::read, look::pick))
        .routes(routes!(look::mark))
        .routes(routes!(proof::list, proof::create))
        .routes(routes!(sheet::read, sheet::add))
        .routes(routes!(sheet::file))
        .routes(routes!(sheet::update))
        .routes(routes!(turn::freeze))
        .routes(routes!(turn::who))
        .routes(routes!(turn::start))
        .routes(routes!(turn::stop))
        .routes(routes!(turn::back))
        .routes(routes!(turn::payers))
        .routes(routes!(turn::payers_file))
        .routes(routes!(turn::confirm))
        .routes(routes!(turn::unbilled_now, turn::who_billed))
        .routes(routes!(shares::list))
        .routes(routes!(shares::file))
        .routes(routes!(shares::parts))
        .routes(routes!(shares::bill))
        .routes(routes!(shares::waive))
        .routes(routes!(turn::billed))
        .routes(routes!(turn::billed_file))
        .routes(routes!(turn::changes))
        .routes(routes!(turn::changes_list))
        .routes(routes!(turn::changes_file))
        .routes(routes!(turn::settle))
        .routes(routes!(turn::classes))
        .routes(routes!(turn::incoming))
        .routes(routes!(turn::settle_incoming))
        .routes(routes!(after::days))
        .routes(routes!(after::look))
        .routes(routes!(after::close))
        .routes(routes!(export::create))
        .routes(routes!(export::read))
        .routes(routes!(export::download))
        .routes(routes!(overview::audit_log))
        .routes(routes!(updates::read, updates::start))
        .routes(routes!(content::list_kinds))
        .routes(routes!(content::list_items, content::add))
        .routes(routes!(content::page_records))
        .routes(routes!(content::mark_records))
        .routes(routes!(content::page_prices))
        .routes(routes!(content::mark_prices))
        .routes(routes!(content::product_prices))
        .routes(routes!(content::page_hours))
        .routes(routes!(content::mark_hours))
        .routes(routes!(content::read_item))
        .routes(routes!(content::begin_draft, content::save_draft, content::drop_draft))
        .routes(routes!(content::ask_review))
        .routes(routes!(content::answer_review))
        .routes(routes!(content::check_item))
        .routes(routes!(content::preview))
        .routes(routes!(content::publish_item))
        .routes(routes!(content::call_off))
        .routes(routes!(content::restore))
        .routes(routes!(content::history))
        .routes(routes!(content::reviews))
        .routes(routes!(content::calendar))
        .routes(routes!(content::releases, content::add_release))
        .routes(routes!(content::read_release, content::change_release))
        .routes(routes!(content::publish_release))
        .routes(routes!(content::images, content::add_image))
        .routes(routes!(content::change_image))
        .routes(routes!(content::finish_image))
        .routes(routes!(content::read_image))
        .routes(routes!(content::list_published))
        .routes(routes!(content::read_published))
        .routes(routes!(content::published_image))
        .merge(schedule::routes())
        .routes(routes!(billing::overview::read))
        .routes(routes!(billing::overview::clubs))
        .routes(routes!(billing::overview::page))
        .routes(routes!(billing::overview::marks))
        .routes(routes!(billing::runs::list, billing::runs::create))
        .routes(routes!(billing::runs::read, billing::runs::act))
        .routes(routes!(billing::runs::items))
        .routes(routes!(billing::check::read))
        .routes(routes!(billing::compare::list, billing::compare::create).layer(DefaultBodyLimit::max(billing::compare::MAX_BYTES)))
        .routes(routes!(billing::failures::list))
        .routes(routes!(billing::failures::unplaced))
        .routes(routes!(billing::failures::return_rates))
        .routes(routes!(billing::agreements::read))
        .routes(routes!(moving_payments::nobody::list))
        .routes(routes!(billing::failures::decide))
        .routes(routes!(billing::debts::find))
        .routes(routes!(billing::debts::promise))
        .routes(routes!(billing::debts::charge))
        .routes(routes!(billing::debts::write_off))
        .routes(routes!(billing::debts::decide))
        .routes(routes!(billing::invoices::find, billing::invoices::create))
        .routes(routes!(billing::invoice_find::page))
        .routes(routes!(billing::invoice_find::marks))
        .routes(routes!(billing::invoices::read))
        .routes(routes!(billing::invoices::credit))
        .routes(routes!(billing::invoices::installments))
        .routes(routes!(billing::payments::find, billing::payments::take))
        .routes(routes!(billing::payments::read))
        .routes(routes!(billing::payments::ask_again))
        .routes(routes!(billing::payments::looked))
        .routes(routes!(billing::payments::refund))
        .routes(routes!(billing::accounts::find, billing::accounts::create))
        .routes(routes!(billing::accounts::read, billing::accounts::update))
        .routes(routes!(billing::accounts::store))
        .routes(routes!(billing::accounts::setup))
        .routes(routes!(billing::accounts::pretend))
        .routes(routes!(billing::accounts::method))
        .routes(routes!(billing::pay_links::create))
        .routes(routes!(billing::pay_links::pretend))
        .routes(routes!(billing::pay_links::let_go))
        .routes(routes!(billing::pay_links::found))
        .routes(routes!(billing::accounts::credit))
        .routes(routes!(billing::corrections::about))
        .routes(routes!(billing::accounts::use_gift_card))
        .routes(routes!(billing::accounts::sell_gift_card))
        .routes(routes!(billing::accounts::companies))
        .routes(routes!(billing::accounts::company_billing))
        .routes(routes!(billing::shares::read))
        .routes(routes!(billing::shares::split))
        .routes(routes!(billing::shares::preview))
        .routes(routes!(billing::shares::change))
        .routes(routes!(billing::shares::end))
        .routes(routes!(billing::fees::waive))
        .routes(routes!(billing::fees::bill))
        .routes(routes!(billing::matching::read))
        .routes(routes!(billing::matching::payout))
        .routes(routes!(billing::matching::settle_line))
        .routes(routes!(billing::matching::deposit))
        .routes(routes!(billing::matching::whose))
        .routes(routes!(billing::ledger::read))
        .routes(routes!(billing::ledger::journal))
        .routes(routes!(billing::ledger::journal_file))
        .routes(routes!(billing::settings::read, billing::settings::update, billing::settings::set_part))
        .routes(routes!(billing::terminals::list, billing::terminals::add))
        .routes(routes!(billing::terminals::remove))
        .routes(routes!(billing::terminals::pay))
        .routes(routes!(billing::terminals::cancel))
        .routes(routes!(moving_payments::ready::read))
        .routes(routes!(moving_payments::ready::open))
        .routes(routes!(moving_payments::ready::pays_with))
        .routes(routes!(moving_payments::ready::exceptions, moving_payments::ready::accept))
        .routes(routes!(moving_payments::ready::withdraw))
        .routes(routes!(moving_payments::ready::unseen))
        .routes(routes!(moving_payments::ready::settle))
        .routes(routes!(moving_payments::last_run::read))
        .routes(routes!(moving_payments::proving::read, moving_payments::proving::act))
        .routes(routes!(moving_payments::proving::list))
        .routes(routes!(moving_payments::proving::download))
        .routes(routes!(moving_payments::proving::fix))
        .routes(routes!(moving_payments::proving::works))
        .routes(routes!(moving_payments::proving::test_result))
        .routes(routes!(moving_payments::history::list))
        .routes(routes!(moving_payments::history::invoices))
        .routes(routes!(moving_payments::history::take_on))
        .routes(routes!(moving_payments::history::paid_there))
        .routes(routes!(moving_payments::history::what_for))
        .routes(routes!(moving_payments::links::list, moving_payments::links::create))
        .routes(routes!(moving_payments::links::read))
        .routes(routes!(moving_payments::links::open))
        .routes(routes!(moving_payments::links::back))
        .routes(routes!(moving_payments::stored_file::to_send))
        .routes(routes!(moving_payments::stored_file::read).layer(DefaultBodyLimit::max(moving_payments::stored_file::MAX_BYTES)))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    described().1
}

/// The routes and their description, which says where a key is needed.
fn described() -> (Router<App>, utoipa::openapi::OpenApi) {
    let (routes, mut spec) = api().split_for_parts();
    for (method, path) in change::NEEDS_KEY {
        let Some(item) = spec.paths.paths.get_mut(*path) else { continue };
        let of = match *method {
            "PATCH" => &mut item.patch,
            "PUT" => &mut item.put,
            _ => &mut item.post,
        };
        if let Some(of) = of {
            of.description = Some("Needs an `Idempotency-Key`. Without one nothing is done, and the answer is `400` with the type `key_needed`.".into());
        }
    }
    (routes, spec)
}

/// Whether Harbor and its database answer.
#[utoipa::path(get, path = "/v1/health", tag = "Health", responses((status = 200, body = Health)))]
async fn health(State(app): State<App>) -> Result<axum::Json<Health>> {
    sqlx::query("SELECT 1").execute(&app.pool).await?;
    Ok(axum::Json(Health { version: crate::version() }))
}

#[derive(Serialize, utoipa::ToSchema)]
struct Health {
    version: String,
}

pub fn router(app: App) -> Router {
    let calls = app.may_call.clone();
    dress(on(routes(), app).layer(axum::Extension(ready::Last::default())), &calls)
}

/// Every route, before it is said which database they work on. Each request has to carry its [`App`] as an extension too.
pub(crate) fn routes() -> Router<App> {
    // Describing them all is slow, and each test asks for a router with every request.
    static ONCE: std::sync::LazyLock<Router<App>> = std::sync::LazyLock::new(all_routes);
    ONCE.clone()
}

fn all_routes() -> Router<App> {
    let (routes, spec) = described();
    routes
        // Only a local server takes files itself. With a bucket the browser sends them there.
        .route("/v1/imports/{id}/files/{n}", axum::routing::put(imports::receive).layer(DefaultBodyLimit::max(imports::MAX_BYTES)))
        .route("/v1/content/images/{id}/file", axum::routing::put(content::receive_image).layer(DefaultBodyLimit::max(content::MAX_IMAGE)))
        // Called by payment providers, who sign what they send.
        .route("/v1/payments/notices/{id}", axum::routing::post(billing::payments::notice).layer(DefaultBodyLimit::max(256 * 1024)))
        .route("/v1/openapi.json", get(move || async move { axum::Json(spec) }))
        .route("/v1/{*rest}", axum::routing::any(|| async { crate::error::Error::not_found("page") }))
        .fallback(web::page)
}

/// The routes on one database, with what stands before each of them.
pub(crate) fn on(routes: Router<App>, app: App) -> Router {
    routes
        .route_layer(axum::middleware::from_fn_with_state(app.clone(), change::needs_key))
        .route_layer(axum::middleware::from_fn(change::once_more))
        .route_layer(axum::middleware::from_fn_with_state(app.clone(), asking::in_time))
        .with_state(app)
}

/// What every answer carries, whoever gives it.
pub(crate) fn dress<S: Clone + Send + Sync + 'static>(routes: Router<S>, may_call: &[String]) -> Router<S> {
    let calls = may_call.iter().map(|a| format!(" {a}")).collect::<String>();
    let policy = format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'{calls}; \
         manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    let policy = HeaderValue::from_str(&policy).unwrap_or(HeaderValue::from_static("default-src 'self'"));
    let version = HeaderValue::from_str(&crate::version()).ok();
    let fixed = |name, value| SetResponseHeaderLayer::overriding(name, HeaderValue::from_static(value));
    routes
        .layer(SetResponseHeaderLayer::if_not_present(header::CACHE_CONTROL, HeaderValue::from_static("no-store")))
        .layer(SetResponseHeaderLayer::overriding(header::CONTENT_SECURITY_POLICY, policy))
        .layer(fixed(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(fixed(header::REFERRER_POLICY, "same-origin"))
        .layer(fixed(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000"))
        .layer(fixed(header::HeaderName::from_static("cross-origin-opener-policy"), "same-origin"))
        .layer(axum::middleware::from_fn(move |request: Request, next: Next| says_version(version.clone(), request, next)))
        .layer(CompressionLayer::new())
}

/// Says to the app which release answers. Not where other websites and their caches read.
async fn says_version(version: Option<HeaderValue>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let ours = path.starts_with("/v1/") && !["public", "published", "me", "oauth"].contains(&path[4..].split('/').next().unwrap_or_default());
    let mut answer = next.run(request).await;
    if let Some(version) = version.filter(|_| ours) {
        answer.headers_mut().insert("x-harbor-version", version);
    }
    answer
}
